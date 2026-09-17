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

use kludge_ipc::{Attach, ClientMsg, PROTOCOL_VERSION, ServerMsg, SessionId, SessionInfo};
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
            .unwrap()
            .values()
            .map(|h| h.info())
            .collect();
        out.sort_by_key(|s| s.id);
        out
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
