//! The kludge daemon: one process owning the shared state, serving N
//! thin terminal clients over a Unix socket.
//!
//! Shape:
//!
//! - [`serve`] binds the socket, builds [`Services`] once, then accepts
//!   connections forever.
//! - Each accepted connection is handshaked, then either starts a new
//!   session (its own thread, its own [`App`]) or re-attaches to an
//!   existing one.
//! - A session outlives its client. Closing a terminal detaches; the
//!   session keeps running and `kludge --attach <id>` picks it back up
//!   with tab state intact.
//!
//! Sessions are isolated from each other: each runs on its own thread
//! under `catch_unwind`, so one tab panicking takes down that client's
//! session rather than everybody else's.

pub mod session;

use std::collections::HashMap;
use std::io;
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use kludge_ipc::{
    Attach, ClientMsg, ModelStatus, PROTOCOL_VERSION, ServerMsg, ServerStatus, SessionId,
    SessionInfo,
};
use kludge_lsp::LspManager;
use kludge_storage::{KvStore, LanceStore, VectorStore};

use crate::app::Services;
use crate::keymaps;
use crate::paths;
use crate::runtime::Runtime;
use session::{SessionHandle, spawn_session};

/// Registry of live sessions, shared between the accept loop and the
/// session threads.
pub struct Registry {
    sessions: Mutex<HashMap<SessionId, Arc<SessionHandle>>>,
    next_id: AtomicU32,
}

impl Registry {
    fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
        }
    }

    fn allocate_id(&self) -> SessionId {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn insert(&self, handle: Arc<SessionHandle>) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(handle.id, handle);
    }

    /// Called by a session thread as it exits.
    pub fn remove(&self, id: SessionId) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }

    fn get(&self, id: SessionId) -> Option<Arc<SessionHandle>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
    }

    fn len(&self) -> usize {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Snapshot for `kludge --list`.
    fn list(&self) -> Vec<SessionInfo> {
        let mut out: Vec<SessionInfo> = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|h| h.info())
            .collect();
        out.sort_by_key(|s| s.id);
        out
    }

    /// Sessions with no client attached right now.
    fn detached(&self) -> Vec<Arc<SessionHandle>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|h| !h.attached())
            .cloned()
            .collect()
    }

    /// Wait until none of `ids` is registered, or `timeout` elapses.
    /// Returns the ids that did leave.
    fn wait_gone(&self, ids: &[SessionId], timeout: std::time::Duration) -> Vec<SessionId> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let live: Vec<SessionId> = ids
                .iter()
                .copied()
                .filter(|id| self.get(*id).is_some())
                .collect();
            if live.is_empty() || std::time::Instant::now() >= deadline {
                return ids
                    .iter()
                    .copied()
                    .filter(|id| !live.contains(id))
                    .collect();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// How long `--end` waits for a session to checkpoint and leave.
const END_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Answer one control request (`Attach::Control`).
///
/// Ending waits for the session's loop to exit — it checkpoints, drops
/// its `App` (buffers close their LSP documents on drop; the LSP servers
/// themselves are shared per root and stay) and its `DapManager` — so
/// the reply means "gone from the registry", not merely "asked".
fn handle_control(msg: ClientMsg, services: &Services, registry: &Registry) -> ServerMsg {
    match msg {
        ClientMsg::EndSession { id } => {
            let Some(handle) = registry.get(id) else {
                return ServerMsg::Refused {
                    reason: format!("no session {id}"),
                };
            };
            handle.end();
            let ids = registry.wait_gone(&[id], END_TIMEOUT);
            eprintln!("kludge server: session {id} ended by request");
            ServerMsg::Ended { ids }
        }
        ClientMsg::EndDetached => {
            let handles = registry.detached();
            let ids: Vec<SessionId> = handles.iter().map(|h| h.id).collect();
            for h in &handles {
                h.end();
            }
            let ids = registry.wait_gone(&ids, END_TIMEOUT);
            eprintln!("kludge server: ended {} detached session(s)", ids.len());
            ServerMsg::Ended { ids }
        }
        ClientMsg::Status => ServerMsg::Status(server_status(services, registry)),
        _ => ServerMsg::Refused {
            reason: "expected a control request (EndSession / EndDetached / Status)".into(),
        },
    }
}

/// Snapshot for `kludge server status`.
fn server_status(services: &Services, registry: &Registry) -> ServerStatus {
    use kludge_agents::embeddings::ModelState;
    let embed = &services.embed;
    let state = match embed.model_state() {
        ModelState::NoModel => "none",
        ModelState::Unloaded => "unloaded",
        ModelState::Loading => "loading",
        ModelState::Resident => "resident",
        ModelState::Failed => "failed",
    };
    ServerStatus {
        sessions: registry.list(),
        model: ModelStatus {
            backend: embed.backend_label().to_string(),
            state: state.to_string(),
            // Never loaded means never used: report no age at all.
            last_used_secs: embed
                .last_used_age()
                .filter(|_| embed.load_count() > 0)
                .map(|d| d.as_secs()),
        },
        threads: process_thread_count(),
    }
}

/// Threads in this process, or 0 when the platform won't say.
pub fn process_thread_count() -> u32 {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        // SAFETY: `info` is a correctly sized, writable `proc_taskinfo`.
        let n = unsafe {
            libc::proc_pidinfo(
                std::process::id() as libc::c_int,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast(),
                size,
            )
        };
        if n == size {
            return info.pti_threadnum.max(0) as u32;
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("Threads:"))
                    .and_then(|v| v.trim().parse().ok())
            })
            .unwrap_or(0)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

/// Names of this process's threads (empty string for an unnamed one),
/// or an empty list when the platform won't say. Test hook for the
/// thread audit; `kludge server status` only reports the count.
#[cfg(test)]
pub fn process_thread_names() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        // <sys/proc_info.h>: PROC_PIDLISTTHREADS lists thread handles,
        // PROC_PIDTHREADINFO reads one (including `pth_name`).
        const PROC_PIDLISTTHREADS: libc::c_int = 6;
        let pid = std::process::id() as libc::c_int;
        let mut ids = vec![0u64; 512];
        let bytes = (ids.len() * std::mem::size_of::<u64>()) as libc::c_int;
        // SAFETY: `ids` is a writable buffer of `bytes` bytes.
        let n = unsafe {
            libc::proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, ids.as_mut_ptr().cast(), bytes)
        };
        if n <= 0 {
            return Vec::new();
        }
        ids.truncate(n as usize / std::mem::size_of::<u64>());
        ids.iter()
            .filter_map(|&id| {
                let mut info: libc::proc_threadinfo = unsafe { std::mem::zeroed() };
                let size = std::mem::size_of::<libc::proc_threadinfo>() as libc::c_int;
                // SAFETY: `info` is a correctly sized, writable `proc_threadinfo`.
                let got = unsafe {
                    libc::proc_pidinfo(
                        pid,
                        libc::PROC_PIDTHREADINFO,
                        id,
                        (&mut info as *mut libc::proc_threadinfo).cast(),
                        size,
                    )
                };
                (got == size).then(|| {
                    let raw: Vec<u8> = info
                        .pth_name
                        .iter()
                        .take_while(|c| **c != 0)
                        .map(|c| *c as u8)
                        .collect();
                    String::from_utf8_lossy(&raw).into_owned()
                })
            })
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task")
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| {
                        std::fs::read_to_string(e.path().join("comm"))
                            .unwrap_or_default()
                            .trim()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

/// Set by the SIGTERM handler. Only ever written from a signal
/// context, so it is a bare atomic — nothing else is async-signal-safe.
static SHUTDOWN_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_terminate(_sig: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
}

/// Install a SIGTERM/SIGINT handler that asks for a graceful stop.
///
/// Deliberately *without* `SA_RESTART`: the accept loop is parked in
/// `accept()`, and we want that call to fail with `EINTR` so the loop
/// gets a chance to notice the flag. With restart semantics the server
/// would sit there until the next client connected.
#[cfg(unix)]
fn install_shutdown_handler() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_terminate as *const () as usize;
        action.sa_flags = 0;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn install_shutdown_handler() {}

/// Wake the accept loop once a shutdown has been requested.
///
/// The handler sets a flag, but the loop is parked in `accept()`, and
/// std's `UnixListener::accept` retries `EINTR` internally — so the
/// signal alone never returns control to us and the flag would only be
/// noticed when the next client happened to connect. A signal handler
/// can't connect to a socket itself (not async-signal-safe), so this
/// thread watches the flag and makes the one wake-up connection on its
/// behalf. That's the same nudge `kludge server stop` gives via its
/// liveness probe, made deliberate.
fn spawn_shutdown_waker(sock_path: std::path::PathBuf) {
    std::thread::Builder::new()
        .name("kludge-shutdown-waker".into())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
                    let _ = UnixStream::connect(&sock_path);
                    return;
                }
            }
        })
        .ok();
}

/// Metadata written next to the socket so a client can tell a live
/// server from a stale socket left by a crash.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ServerMeta {
    pub pid: u32,
    pub version: String,
    pub protocol: u32,
}

/// Run the daemon. Blocks until the last session exits.
pub fn serve() -> color_eyre::Result<()> {
    let sock_path = paths::socket_path()?;

    // A socket file left behind by a crashed server would make `bind`
    // fail with EADDRINUSE forever. Probe it: if something answers, a
    // server really is running and we should not start a second one.
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            return Err(color_eyre::eyre::eyre!(
                "a kludge server is already listening on {}",
                sock_path.display()
            ));
        }
        let _ = std::fs::remove_file(&sock_path);
        // A stale socket means a stale metadata file too. Leaving it
        // would let `server stop` SIGTERM whatever process now owns
        // that pid.
        if let Ok(meta) = paths::server_meta_path() {
            let _ = std::fs::remove_file(meta);
        }
    }

    let listener = UnixListener::bind(&sock_path)?;
    restrict_socket(&sock_path)?;

    let (config, config_warning) = kludge_config::Config::load_or_default();
    let runtime = Runtime::spawn();
    let rt = runtime.handle().clone();
    let lsp = Arc::new(LspManager::new(rt.clone()));
    let lance = Arc::new(
        LanceStore::open_default(rt.clone())
            .map_err(|e| color_eyre::eyre::eyre!("lance open: {e}"))?,
    );
    let kv: Arc<dyn KvStore> = lance.clone();
    let vec: Arc<dyn VectorStore> = lance;
    let (keymap, keymap_warnings) = keymaps::load();

    let services = Arc::new(Services::new(
        lsp,
        kv,
        vec,
        rt,
        Arc::new(config),
        config_warning,
        keymap,
        keymap_warnings,
    )?);
    let registry = Arc::new(Registry::new());

    std::fs::write(
        paths::server_meta_path()?,
        serde_json::to_vec(&ServerMeta {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            protocol: PROTOCOL_VERSION,
        })?,
    )?;

    eprintln!(
        "kludge server {} listening on {} (pid {})",
        env!("CARGO_PKG_VERSION"),
        sock_path.display(),
        std::process::id()
    );

    install_shutdown_handler();
    spawn_shutdown_waker(sock_path.clone());
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for stream in listener.incoming() {
        if SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
            break;
        }
        let stream = match stream {
            Ok(s) => s,
            // A signal landing while we were parked in `accept`.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                eprintln!("kludge server: accept failed: {e}");
                continue;
            }
        };
        let services = services.clone();
        let registry = registry.clone();
        let shutdown = shutdown.clone();
        // Handshake on its own thread: a client that connects and then
        // stalls must not block everybody else's attach.
        std::thread::Builder::new()
            .name("kludge-accept".into())
            .spawn(move || {
                match handle_connection(stream, services, registry, shutdown) {
                    Ok(()) => {}
                    // `server_running()` probes by connecting and
                    // dropping straight away, so an EOF before the
                    // handshake is the normal liveness check, not a
                    // fault worth logging.
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
                    Err(e) => eprintln!("kludge server: connection ended: {e}"),
                }
            })
            .ok();
    }

    // Tell every session to wind down, then give them a moment to run
    // `checkpoint_session` — that's what makes the next launch come
    // back where the user left off, so it's worth waiting for.
    eprintln!("kludge server: shutting down {} session(s)", registry.len());
    shutdown.store(true, Ordering::Relaxed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while registry.len() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    let _ = std::fs::remove_file(&sock_path);
    let _ = std::fs::remove_file(paths::server_meta_path()?);
    eprintln!("kludge server: stopped");
    Ok(())
}

/// Handshake one client and hand it to a session.
fn handle_connection(
    stream: UnixStream,
    services: Arc<Services>,
    registry: Arc<Registry>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;

    let hello: ClientMsg = kludge_ipc::read_msg(&mut reader)?;
    let ClientMsg::Hello {
        protocol,
        binary_version,
        term,
        cwd,
        shell,
        attach,
    } = hello
    else {
        refuse(&mut writer, "expected Hello as the first message")?;
        return Ok(());
    };

    // Client and server come from the same binary, so a mismatch means
    // a stale daemon is still running after a rebuild. Say so plainly —
    // this is the single most common snag while developing.
    if protocol != PROTOCOL_VERSION {
        refuse(
            &mut writer,
            &format!(
                "protocol mismatch: server speaks v{PROTOCOL_VERSION} (kludge {}), \
                 client speaks v{protocol} (kludge {binary_version}). \
                 Run `kludge server restart`.",
                env!("CARGO_PKG_VERSION"),
            ),
        )?;
        return Ok(());
    }

    match attach {
        Attach::Control => {
            kludge_ipc::write_msg(
                &mut writer,
                &ServerMsg::Welcome {
                    session_id: 0,
                    sessions: registry.list(),
                },
            )?;
            writer.flush()?;
            let request: ClientMsg = kludge_ipc::read_msg(&mut reader)?;
            let reply = handle_control(request, &services, &registry);
            kludge_ipc::write_msg(&mut writer, &reply)?;
            writer.flush()
        }
        Attach::ListOnly => {
            kludge_ipc::write_msg(
                &mut writer,
                &ServerMsg::Welcome {
                    session_id: 0,
                    sessions: registry.list(),
                },
            )?;
            writer.flush()
        }
        Attach::Resume(id) => {
            let Some(handle) = registry.get(id) else {
                refuse(&mut writer, &format!("no session {id}"))?;
                return Ok(());
            };
            if handle.attached() {
                refuse(
                    &mut writer,
                    &format!("session {id} is already attached to another client"),
                )?;
                return Ok(());
            }
            kludge_ipc::write_msg(
                &mut writer,
                &ServerMsg::Welcome {
                    session_id: id,
                    sessions: registry.list(),
                },
            )?;
            handle.attach_client(reader, writer, term);
            Ok(())
        }
        Attach::New => {
            let id = registry.allocate_id();
            // Spawn and register *before* writing Welcome. Until
            // `attach_client` runs the session has no writer, so it
            // can't emit a frame ahead of the Welcome — and if spawning
            // panics, the client gets a closed socket (an error it can
            // report) rather than a Welcome followed by silence.
            let ctx = kludge_tab_api::SessionCtx::new(cwd.clone(), shell);
            let handle = spawn_session(
                id,
                cwd,
                ctx,
                term.clone(),
                services,
                registry.clone(),
                shutdown,
            );
            registry.insert(handle.clone());
            kludge_ipc::write_msg(
                &mut writer,
                &ServerMsg::Welcome {
                    session_id: id,
                    sessions: registry.list(),
                },
            )?;
            handle.attach_client(reader, writer, term);
            Ok(())
        }
    }
}

fn refuse(writer: &mut UnixStream, reason: &str) -> io::Result<()> {
    kludge_ipc::write_msg(
        writer,
        &ServerMsg::Refused {
            reason: reason.to_string(),
        },
    )?;
    writer.flush()
}

/// True when a server is listening right now.
pub fn server_running() -> bool {
    match paths::socket_path() {
        Ok(p) => p.exists() && UnixStream::connect(&p).is_ok(),
        Err(_) => false,
    }
}

/// Read the running server's metadata, if any.
pub fn server_meta() -> Option<ServerMeta> {
    let path = paths::server_meta_path().ok()?;
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(unix)]
fn restrict_socket(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // Anyone who can open this socket gets a kludge session: the
    // filesystem via the explorer, agent credentials, the vault viewer.
    // Owner-only, always.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use kludge_ipc::TermCaps;

    use super::*;
    use crate::app::test_support::test_services;

    fn caps() -> TermCaps {
        TermCaps {
            cols: 80,
            rows: 24,
            image_protocol: "halfblocks".into(),
            font_size: (0, 0),
            bracketed_paste: false,
            glyph_widths: Default::default(),
        }
    }

    fn spawn(registry: &Arc<Registry>, services: &Arc<Services>) -> Arc<SessionHandle> {
        let dir = crate::search::test_dir("end-session");
        let id = registry.allocate_id();
        let ctx = kludge_tab_api::SessionCtx::new(dir.clone(), "sh".into());
        let handle = spawn_session(
            id,
            dir,
            ctx,
            caps(),
            services.clone(),
            registry.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        registry.insert(handle.clone());
        handle
    }

    /// Bind a fake client to `handle`. Returns a receiver that sees
    /// every message the server sends it, so the socket never fills.
    fn attach(handle: &SessionHandle) -> std::sync::mpsc::Receiver<ServerMsg> {
        let (server_end, client_end) = UnixStream::pair().expect("socketpair");
        handle.attach_client(server_end.try_clone().expect("clone"), server_end, caps());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = client_end;
            while let Ok(msg) = kludge_ipc::read_msg::<_, ServerMsg>(&mut r) {
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        rx
    }

    #[test]
    fn ending_a_session_removes_it_from_the_registry_and_the_list() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let a = spawn(&registry, &services);
        let b = spawn(&registry, &services);
        assert_eq!(registry.list().len(), 2);

        let reply = handle_control(ClientMsg::EndSession { id: a.id }, &services, &registry);
        assert_eq!(reply, ServerMsg::Ended { ids: vec![a.id] });
        let listed: Vec<SessionId> = registry.list().iter().map(|s| s.id).collect();
        assert_eq!(listed, vec![b.id], "only the other session is left");
        assert!(registry.get(a.id).is_none());

        let again = handle_control(ClientMsg::EndSession { id: a.id }, &services, &registry);
        assert!(
            matches!(again, ServerMsg::Refused { .. }),
            "an ended id is unknown"
        );
        handle_control(ClientMsg::EndSession { id: b.id }, &services, &registry);
    }

    #[test]
    fn end_detached_leaves_attached_sessions() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let attached = spawn(&registry, &services);
        let d1 = spawn(&registry, &services);
        let d2 = spawn(&registry, &services);
        let client = attach(&attached);
        assert!(attached.attached());

        let reply = handle_control(ClientMsg::EndDetached, &services, &registry);
        let ServerMsg::Ended { mut ids } = reply else {
            panic!("expected Ended, got {reply:?}");
        };
        ids.sort();
        assert_eq!(ids, vec![d1.id, d2.id]);
        let listed: Vec<SessionInfo> = registry.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, attached.id);
        assert!(listed[0].attached);

        // Ending an attached session tells its client to quit.
        handle_control(
            ClientMsg::EndSession { id: attached.id },
            &services,
            &registry,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut saw_quit = false;
        while std::time::Instant::now() < deadline {
            match client.recv_timeout(Duration::from_millis(100)) {
                Ok(ServerMsg::Quit) => {
                    saw_quit = true;
                    break;
                }
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
        assert!(saw_quit, "the attached client is told to quit");
        assert!(registry.list().is_empty());
    }

    /// Measurement driver, not a check: attach to the daemon at
    /// `paths::socket_path()` over the real protocol, run one `!search`
    /// (a semantic query) and detach. No pty, so no phantom keys. Run
    /// against an *isolated* daemon only:
    /// `XDG_RUNTIME_DIR=/tmp/kx/run HOME=/tmp/kx/home cargo test -p
    /// kludge-core -- --ignored drive_one_semantic_search`.
    #[test]
    #[ignore]
    fn drive_one_semantic_search() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let path = paths::socket_path().expect("socket path");
        assert!(
            path.starts_with("/tmp") || path.starts_with("/private/tmp"),
            "refusing to drive a non-isolated daemon at {}",
            path.display()
        );
        let mut stream = UnixStream::connect(&path).expect("connect");
        kludge_ipc::write_msg(
            &mut stream,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                binary_version: env!("CARGO_PKG_VERSION").into(),
                term: caps(),
                cwd: std::env::temp_dir(),
                shell: "sh".into(),
                attach: Attach::New,
            },
        )
        .unwrap();
        let mut reader = stream.try_clone().unwrap();
        std::thread::spawn(
            move || while kludge_ipc::read_msg::<_, ServerMsg>(&mut reader).is_ok() {},
        );
        let key = |s: &mut UnixStream, code: KeyCode| {
            let ev = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
            kludge_ipc::write_msg(s, &ClientMsg::Input(ev)).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        };
        std::thread::sleep(Duration::from_millis(500));
        key(&mut stream, KeyCode::Char('i'));
        for c in "!search lazy model loading".chars() {
            key(&mut stream, KeyCode::Char(c));
        }
        key(&mut stream, KeyCode::Enter);
        std::thread::sleep(Duration::from_secs(10));
        let _ = kludge_ipc::write_msg(&mut stream, &ClientMsg::Detach);
    }

    #[test]
    fn status_reports_sessions_model_and_threads() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let s = spawn(&registry, &services);
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        assert_eq!(st.sessions.len(), 1);
        assert!(!st.sessions[0].attached);
        // The default config embeds through ollama: no in-process model.
        assert_eq!(st.model.backend, "ollama");
        assert_eq!(st.model.state, "none");
        assert_eq!(st.model.last_used_secs, None);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(st.threads > 1, "a live process has threads: {}", st.threads);
        handle_control(ClientMsg::EndSession { id: s.id }, &services, &registry);
    }
}
