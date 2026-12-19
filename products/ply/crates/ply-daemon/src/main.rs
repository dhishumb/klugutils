use std::fs;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::UnixListener;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

mod connection;
mod handoff;
mod keystore;
mod mux;
mod notices;
mod pty_adopt;
mod secret_service;
mod shell_integration;
mod sock;
mod storage;

use connection::handle_client;
use mux::{Mux, SelfImage};
use storage::Storage;

// Multi-threaded so one client's PTY write or state commit can't stall
// every other session's output pump. Two workers is plenty: the daemon's
// work is I/O fan-out, not compute.
/// Effective uid of the process on the other end of a Unix socket.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn peer_uid(stream: &tokio::net::UnixStream) -> Option<libc::uid_t> {
    use std::os::unix::io::AsRawFd;
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: plain syscall on a valid fd with out-params we own.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &tokio::net::UnixStream) -> Option<libc::uid_t> {
    stream.peer_cred().ok().map(|c| c.uid())
}

#[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "linux")))]
fn peer_uid(_stream: &tokio::net::UnixStream) -> Option<libc::uid_t> {
    None
}

/// Persist every session, hang up the panes' jobs and drop the socket
/// before exiting.
async fn shutdown(mux: &Arc<Mutex<Mux>>, sock: &std::path::Path) {
    tracing::info!("plyd: shutting down, saving every session");
    mux.lock().await.persist_all().await;
    mux::hang_up_jobs(mux).await;
    let _ = fs::remove_file(sock);
    sock::withdraw_version(sock);
}

/// How long SIGTERM or SIGINT may take to end plyd, counted to the
/// process's exit. The clean-shutdown save normally takes well under a
/// second; one stuck behind a lock or a wedged disk, or a `ply store` call
/// waiting on a keychain dialog (a blocking task, which holds the
/// runtime's own exit), must not keep alive a daemon that was asked to go
/// (a logout, a reboot, `kill`). Before, nothing bounded it.
const SHUTDOWN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Call `expire` on a thread of its own once `after` has passed, unless
/// the returned sender is dropped first. A thread, not a task: blocking
/// work on the runtime can't hold it up.
fn deadline(
    after: std::time::Duration,
    expire: impl FnOnce() + Send + 'static,
) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("shutdown-deadline".into())
        .spawn(move || {
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(after) {
                expire();
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "plyd: no thread for the shutdown deadline");
    }
    tx
}

/// SIGTERM / SIGINT: the clean-shutdown save, and the process gone within
/// [`SHUTDOWN_DEADLINE`] either way. No new signal handler: this runs on
/// the ones `main` installs (`mux::lifecycle_sigset`).
async fn stop(mux: &Arc<Mutex<Mux>>, sock: &std::path::Path) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // First: a session whose shells died in the same sweep as this signal
    // stays on disk (`mux::end_session`).
    mux::STOPPING.store(true, Ordering::Release);
    let saved = Arc::new(AtomicBool::new(false));
    let (done, sock_path) = (saved.clone(), sock.to_path_buf());
    let armed = deadline(SHUTDOWN_DEADLINE, move || {
        let secs = SHUTDOWN_DEADLINE.as_secs();
        if done.load(Ordering::SeqCst) {
            tracing::warn!("plyd: saved, but still running {secs}s after the signal; exiting");
            // SAFETY: ends the process; nothing after it runs.
            unsafe { libc::_exit(0) };
        }
        tracing::warn!("plyd: the shutdown save took over {secs}s; exiting without it");
        let _ = fs::remove_file(&sock_path);
        sock::withdraw_version(&sock_path);
        // SAFETY: as above.
        unsafe { libc::_exit(1) };
    });
    // Armed until the process exits: the runtime's exit after `main`
    // returns is covered too.
    std::mem::forget(armed);
    shutdown(mux, sock).await;
    saved.store(true, Ordering::SeqCst);
}

/// The AI sidecar's hand-offs in `run/` in ply's folder
/// (`~/.klugutils/data/ply/run`): `ctx-<pane>.txt` (a pane's
/// last screenful) and `ai-diff-*.patch`. They used to stay forever; now
/// nothing older than `max_age` does. A cold start clears them all (no
/// sidecar that reads one survived); a running daemon sweeps every few
/// minutes with an hour's grace, and the GUI writes a pane's context
/// afresh each time the pane is back at a prompt.
fn sweep_ai_scratch(max_age: std::time::Duration) {
    if let Some(home) = ply_config::paths::home() {
        sweep_ai_scratch_in(&home.join("run"), max_age);
    }
}

fn sweep_ai_scratch_in(dir: &std::path::Path, max_age: std::time::Duration) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut n = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let ours = (name.starts_with("ctx-") && name.ends_with(".txt"))
            || (name.starts_with("ai-diff-") && name.ends_with(".patch"));
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= max_age);
        if ours && old && fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    if n > 0 {
        tracing::info!(n, "removed old AI context and diff files");
    }
}

/// The 32 bytes the previous image wrote into the pipe at `fd`, which is
/// then closed: nothing this image spawns may inherit it.
fn read_key_fd(fd: i32) -> Option<keystore::Key> {
    use std::io::Read;
    // SAFETY: the previous image cleared FD_CLOEXEC on exactly this pipe's
    // read end for us and named it on our command line; nothing else here
    // owns it, and the File closes it.
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut buf = [0u8; 32];
    let ok = f.read_exact(&mut buf).is_ok();
    let key = keystore::Key(buf);
    ok.then_some(key)
}

const AI_SCRATCH_RETENTION: std::time::Duration = std::time::Duration::from_secs(60 * 60);

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    // Cheap pre-runtime flag handling so `--version` / `--help` can
    // smoke-test cleanly without spinning up the listener (and so
    // packaging scripts can sanity-check the binary).
    let mut adopt: Option<std::path::PathBuf> = None;
    let mut handed_key: Option<keystore::Key> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" | "version" => {
                println!("plyd {}", env!("CARGO_PKG_VERSION"));
                // The handoff manifest format this build reads. A daemon
                // swapping onto this binary checks for it first: a plyd
                // without the line predates hot-swap, and exec'ing one
                // would end every shell.
                println!("handoff {}", handoff::HANDOFF_FORMAT);
                // Takes the state key over a pipe across the exec
                // (`--key-fd`), so a swap never asks the keychain.
                println!("keyfd 1");
                return Ok(());
            }
            // The installer, before a swap, and a window's `restart now`:
            // can this build read the state key? May bring up the
            // keychain's one prompt for it, unless `PLY_CHECK_KEY_QUIET`
            // (an environment variable, not a flag: a plyd too old to know
            // a flag would ignore it and start serving instead).
            "--check-key" => {
                let may_ask = std::env::var_os("PLY_CHECK_KEY_QUIET").is_none();
                return match storage::check_key(&storage::default_dir(), may_ask) {
                    Ok(line) => {
                        println!("{line}");
                        Ok(())
                    }
                    Err(e) => {
                        eprintln!("plyd: {e:#}");
                        std::process::exit(1);
                    }
                };
            }
            // The installer's migrate, before it moves a folder: which
            // Keychain account (and which store) the key for `dir` (else
            // the state folder) is filed under. Reads nothing, creates
            // nothing. `account <name>`, then `keystore <kind> [<dir>]`.
            "--key-account" => {
                let dir = args
                    .next()
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(storage::default_dir);
                println!("account {}", keystore::account_for(&dir));
                match keystore::store_kind(&dir) {
                    (kind, Some(at)) => println!("keystore {kind} {}", at.display()),
                    (kind, None) => println!("keystore {kind}"),
                }
                return Ok(());
            }
            "--help" | "-h" => {
                println!("plyd — ply's session daemon");
                println!();
                println!("plyd has no user-facing flags. Launch it indirectly via");
                println!("the `ply` GUI, which auto-spawns the daemon on first attach.");
                return Ok(());
            }
            // Internal: the running plyd exec'd us to take over its panes.
            "--adopt" => adopt = args.next().map(std::path::PathBuf::from),
            // Internal: the state key from the image we replaced, in a
            // pipe. Read and closed before anything is spawned.
            "--key-fd" => {
                handed_key = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .and_then(read_key_fd)
            }
            _ => {}
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tokio=warn")),
        )
        .init();
    // Files never moved to ~/.klugutils/data/ply: say where they are, and
    // carry on with the new folder (nothing is moved here).
    if let Some(line) = ply_config::paths::unmigrated_line() {
        tracing::warn!("{line}");
    }

    // A reboot, `ply checkpoint --stop` or a plain `pkill plyd` all
    // arrive as SIGTERM: save every session's layout first so nothing
    // from the last few seconds (the periodic flush interval) is lost.
    // SIGUSR1 is the installer asking for a hot-swap onto the plyd it
    // just installed.
    //
    // Installed before anything else, then unblocked: a hot-swap execs
    // us with these blocked so one that lands mid-exec waits for a
    // handler instead of killing the daemon (see `freeze_and_exec`).
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("install SIGTERM handler")?;
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .context("install SIGINT handler")?;
    let mut sigusr1 = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1())
        .context("install SIGUSR1 handler")?;
    unsafe {
        let set = mux::lifecycle_sigset();
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }

    let path = sock::socket_path()?;

    let (listener, manifest) = match &adopt {
        Some(manifest_path) => {
            // The socket file and its listening fd are the previous
            // image's, still open: clients that connected during the exec
            // are waiting in its backlog. No probe, no unlink, no bind.
            let m = handoff::read_and_remove(manifest_path)
                .with_context(|| format!("read handoff manifest {manifest_path:?}"))?;
            pty_adopt::set_cloexec(m.listen_fd).context("listener fd from the manifest")?;
            // SAFETY: the previous image cleared FD_CLOEXEC on exactly
            // this fd for us; nothing else here owns it.
            let std_listener =
                unsafe { std::os::unix::net::UnixListener::from_raw_fd(m.listen_fd) };
            std_listener.set_nonblocking(true)?;
            let listener = UnixListener::from_std(std_listener)?;
            tracing::info!(?path, from = %m.version, "plyd took over the listening socket");
            (listener, Some(m))
        }
        None => {
            // Best-effort: probe whether a daemon is already running. If we can
            // connect, abort; otherwise the socket is stale, clean it up.
            if path.exists() {
                match tokio::net::UnixStream::connect(&path).await {
                    Ok(_) => anyhow::bail!("daemon already running at {path:?}"),
                    Err(_) => {
                        let _ = fs::remove_file(&path);
                    }
                }
            }

            let listener = UnixListener::bind(&path).with_context(|| format!("bind {path:?}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                    .with_context(|| format!("chmod 600 {path:?}"))?;
            }
            tracing::info!(?path, "plyd listening");
            sweep_ai_scratch(std::time::Duration::ZERO);
            (listener, None)
        }
    };

    // Older builds left ~/.ply 0755 and its files 0644; the state file
    // holds every pane's scrollback.
    ply_config::private::tighten_all();
    if let Some(dir) = shell_integration::ensure_files() {
        tracing::info!(?dir, "shell integration files ready");
    }
    // Never fails: a state that can't be opened leaves persistence off
    // for this run (and on a hot-swap, every adopted shell still alive).
    let state_dir = storage::default_dir();
    tracing::info!(?state_dir, "state at");
    let storage = Arc::new(Storage::open_dir(&state_dir, handed_key));
    let image = SelfImage::capture(Some(listener.as_raw_fd()));
    let mux = Mux::shared(storage, image);
    if let Some(m) = manifest {
        let (panes, sessions) = mux.lock().await.adopt_from_manifest(m);
        tracing::info!("adopted {panes} panes in {sessions} sessions");
        handoff::write_status(&format!("ok {}", env!("CARGO_PKG_VERSION")));
    }
    // Which release answers on the socket, for `ply __bridge`: this
    // image's, whether it bound the socket or adopted it from the image
    // it replaced.
    sock::publish_version(&path);

    // The slow sweep (`mux::sweep`) rides this tick rather than a timer
    // of its own: an idle plyd wakes no more often than it did.
    let swept = mux.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(5 * 60));
        let mut last_sweep = std::time::Instant::now();
        loop {
            tick.tick().await;
            sweep_ai_scratch(AI_SCRATCH_RETENTION);
            let now = std::time::Instant::now();
            if now.saturating_duration_since(last_sweep) >= mux::SWEEP_EVERY {
                last_sweep = now;
                mux::sweep(&swept, now).await;
            }
        }
    });

    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => accepted?.0,
            _ = sigterm.recv() => {
                stop(&mux, &path).await;
                return Ok(());
            }
            _ = sigint.recv() => {
                stop(&mux, &path).await;
                return Ok(());
            }
            _ = sigusr1.recv() => {
                // Swap even if the file on disk is unchanged: a plain
                // in-place restart is useful too. Off the accept loop, so
                // clients are served right up to the exec.
                let mux = mux.clone();
                tokio::spawn(async move {
                    let path = mux.lock().await.image().path;
                    let _ = mux::hot_swap(&mux, &path).await;
                });
                continue;
            }
        };
        // Belt and braces on top of the 0600 socket: only our own uid
        // may drive the daemon.
        if let Some(uid) = peer_uid(&stream)
            && uid != unsafe { libc::getuid() }
        {
            tracing::warn!(uid, "rejecting connection from another user");
            continue;
        }
        let mux = mux.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, mux).await {
                tracing::warn!(error = ?e, "client task error");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shutdown deadline fires once its time is up, even while the
    /// caller is blocked, and never when it is dropped first.
    #[test]
    fn the_shutdown_deadline_fires_unless_dropped_first() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        let fired = Arc::new(AtomicBool::new(false));
        let f = fired.clone();
        let t = Instant::now();
        let armed = deadline(Duration::from_millis(100), move || {
            f.store(true, Ordering::SeqCst)
        });
        // A save stuck in blocking work.
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            fired.load(Ordering::SeqCst),
            "not fired after {:?}",
            t.elapsed()
        );
        drop(armed);

        let fired = Arc::new(AtomicBool::new(false));
        let f = fired.clone();
        let armed = deadline(Duration::from_millis(200), move || {
            f.store(true, Ordering::SeqCst)
        });
        drop(armed);
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            !fired.load(Ordering::SeqCst),
            "fired after a clean shutdown"
        );
    }

    #[test]
    fn ai_scratch_older_than_an_hour_goes_and_nothing_else_does() {
        let dir = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
        for (name, aged) in [
            ("ctx-1.txt", true),
            ("ctx-2.txt", false),
            ("ai-diff-9-1.patch", true),
            ("keymap.txt", true),
            ("sock-notes.txt", true),
        ] {
            let p = dir.path().join(name);
            fs::write(&p, "fake").unwrap();
            if aged {
                fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        }
        sweep_ai_scratch_in(dir.path(), AI_SCRATCH_RETENTION);
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["ctx-2.txt", "keymap.txt", "sock-notes.txt"]);
        // A cold start takes the fresh one too.
        sweep_ai_scratch_in(dir.path(), std::time::Duration::ZERO);
        assert!(!dir.path().join("ctx-2.txt").exists());
    }
}
