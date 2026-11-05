use std::fs;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::UnixListener;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

mod connection;
mod handoff;
mod mux;
mod pty_adopt;
mod shell_integration;
mod sock;
mod storage;

use connection::handle_client;
use mux::{Mux, SelfImage};
use storage::Storage;

// Multi-threaded so one client's PTY write or redb commit can't stall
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

/// Persist every session and drop the socket before exiting.
async fn shutdown(mux: &Arc<Mutex<Mux>>, sock: &std::path::Path) {
    tracing::info!("plyd: shutting down, saving every session");
    mux.lock().await.persist_all().await;
    let _ = fs::remove_file(sock);
}

/// The AI sidecar's hand-offs in `~/.ply/run`: `ctx-<pane>.txt` (a pane's
/// last screenful) and `ai-diff-*.patch`. Nothing removed them, so every
/// pane the AI was ever shown stayed on disk. Only on a cold start, when
/// no pane, and so no sidecar reading one, has survived; a hot-swap keeps
/// them for the panes it adopts.
fn clear_ai_scratch() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let Ok(entries) = fs::read_dir(std::path::Path::new(&home).join(".ply/run")) else {
        return;
    };
    let mut n = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let ours = (name.starts_with("ctx-") && name.ends_with(".txt"))
            || (name.starts_with("ai-diff-") && name.ends_with(".patch"));
        if ours && fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    if n > 0 {
        tracing::info!(
            n,
            "removed the AI sidecar's leftover context and diff files"
        );
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    // Cheap pre-runtime flag handling so `--version` / `--help` can
    // smoke-test cleanly without spinning up the listener (and so
    // packaging scripts can sanity-check the binary).
    let mut adopt: Option<std::path::PathBuf> = None;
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
            _ => {}
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tokio=warn")),
        )
        .init();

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
            clear_ai_scratch();
            (listener, None)
        }
    };

    // Older builds left ~/.ply 0755 and its files 0644; the state file
    // holds every pane's scrollback.
    ply_config::private::tighten_all();
    if let Some(dir) = shell_integration::ensure_files() {
        tracing::info!(?dir, "shell integration files ready");
    }
    let state_path = storage::default_path();
    let storage = Arc::new(Storage::open(&state_path)?);
    tracing::info!(?state_path, "state at");
    let image = SelfImage::capture(Some(listener.as_raw_fd()));
    let mux = Arc::new(Mutex::new(Mux::new(storage, image)));
    if let Some(m) = manifest {
        let (panes, sessions) = mux.lock().await.adopt_from_manifest(m);
        tracing::info!("adopted {panes} panes in {sessions} sessions");
        handoff::write_status(&format!("ok {}", env!("CARGO_PKG_VERSION")));
    }

    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => accepted?.0,
            _ = sigterm.recv() => {
                shutdown(&mux, &path).await;
                return Ok(());
            }
            _ = sigint.recv() => {
                shutdown(&mux, &path).await;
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
