// Daemon connection task that runs on a dedicated tokio thread and bridges to
// the winit event loop via EventLoopProxy<UserEvent>.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use pyre_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::mpsc::UnboundedReceiver;
use winit::event_loop::EventLoopProxy;

use crate::app::UserEvent;

const DAEMON_SOCK_REL: &str = "pyre/sock";

pub fn daemon_socket_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(xdg).join(DAEMON_SOCK_REL)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".pyre/run/sock")
    } else {
        PathBuf::from("/tmp").join(format!(
            "pyre-{}/sock",
            std::env::var("USER").unwrap_or_else(|_| "anon".into())
        ))
    }
}

/// Connect and complete the `Hello` exchange. A daemon from a different
/// release replies `VersionMismatch` and exits; a daemon too old to know
/// that variant refuses with `Error`. Either way we replace it with the
/// `pyred` that ships next to this binary and try once more.
pub async fn connect_and_handshake() -> Result<UnixStream> {
    for attempt in 0..2 {
        let stream = ensure_connection().await?;
        let (mut reader, mut writer) = stream.into_split();
        write_frame(
            &mut writer,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await?;
        let server_hello: ServerMsg = read_frame(&mut reader).await?;
        match server_hello {
            ServerMsg::Hello(_) => return Ok(reader.reunite(writer)?),
            ServerMsg::VersionMismatch { daemon, client } if attempt == 0 => {
                tracing::info!(%daemon, %client, "restarting pyred to match this build");
                drop(writer);
                drop(reader);
                wait_for_daemon_exit().await;
            }
            ServerMsg::Error(e) if attempt == 0 => {
                // Pre-1.1 daemons can't say VersionMismatch; they refuse
                // the newer protocol number instead. They also don't exit
                // on their own, so ask the OS to stop them.
                tracing::warn!(%e, "stale pyred refused handshake; replacing it");
                drop(writer);
                drop(reader);
                stop_stale_daemon();
                wait_for_daemon_exit().await;
            }
            ServerMsg::VersionMismatch { daemon, client } => {
                anyhow::bail!("pyred {daemon} keeps refusing pyre {client}")
            }
            ServerMsg::Error(e) => anyhow::bail!("daemon refused handshake: {e}"),
            _ => anyhow::bail!("unexpected first frame from daemon"),
        }
    }
    anyhow::bail!("could not complete handshake with pyred")
}

/// Wait (bounded) for the old daemon's socket to stop accepting, so the
/// next `ensure_connection` spawns a fresh one instead of reconnecting.
async fn wait_for_daemon_exit() {
    let path = daemon_socket_path();
    for _ in 0..50 {
        if UnixStream::connect(&path).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    tracing::warn!("old pyred still listening after 2s; spawning anyway");
}

/// Last resort for daemons older than the version handshake: terminate
/// any `pyred` owned by this user.
fn stop_stale_daemon() {
    let _ = std::process::Command::new("pkill")
        .args(["-x", "pyred"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Try to connect; on first failure, spawn pyred next to current_exe and retry.
pub async fn ensure_connection() -> Result<UnixStream> {
    let path = daemon_socket_path();

    if let Ok(stream) = UnixStream::connect(&path).await {
        return Ok(stream);
    }

    // Spawn pyred. Look first next to the current executable, then on PATH.
    let candidate = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("pyred")));
    let cmd_path = candidate
        .as_ref()
        .filter(|p| p.exists())
        .map(|p| p.as_path())
        .unwrap_or_else(|| std::path::Path::new("pyred"));

    tracing::info!(?cmd_path, "spawning daemon");
    let _child = std::process::Command::new(cmd_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("spawn pyred via {cmd_path:?}"))?;

    // Poll the socket until it appears.
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Ok(stream) = UnixStream::connect(&path).await {
            return Ok(stream);
        }
    }
    anyhow::bail!("daemon did not become reachable at {path:?}")
}

pub async fn run(
    proxy: EventLoopProxy<UserEvent>,
    mut commands: UnboundedReceiver<ClientMsg>,
    initial_cols: u16,
    initial_rows: u16,
    session: String,
    auto_attach: bool,
) -> Result<()> {
    let stream = connect_and_handshake().await?;
    let (mut reader, mut writer) = stream.into_split();

    if auto_attach {
        // Attach (or create) the named session immediately.
        write_frame(
            &mut writer,
            &ClientMsg::Attach {
                session,
                cols: initial_cols,
                rows: initial_rows,
            },
        )
        .await?;
    } else {
        // Defer attach to the user's pick. Send ListSessions so the app's
        // picker overlay can populate the moment it's shown. The app
        // sends `ClientMsg::Attach` itself once the user confirms.
        let _ = session;
        let _ = initial_cols;
        let _ = initial_rows;
        write_frame(&mut writer, &ClientMsg::ListSessions).await?;
    }

    // Reader task: server -> proxy.
    let proxy_for_reader = proxy.clone();
    let read_task = tokio::spawn(async move {
        loop {
            match read_frame::<_, ServerMsg>(&mut reader).await {
                Ok(msg) => {
                    if proxy_for_reader.send_event(UserEvent::Server(msg)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = proxy_for_reader.send_event(UserEvent::Disconnected(e.to_string()));
                    break;
                }
            }
        }
    });

    // Writer loop: commands -> server.
    while let Some(msg) = commands.recv().await {
        if let Err(e) = write_frame(&mut writer, &msg).await {
            tracing::warn!(error = ?e, "client write failed");
            break;
        }
    }
    let _ = writer.shutdown().await;
    read_task.abort();
    Ok(())
}
