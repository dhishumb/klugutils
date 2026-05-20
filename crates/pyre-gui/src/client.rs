// Daemon connection task that runs on a dedicated tokio thread and bridges to
// the winit event loop via EventLoopProxy<UserEvent>.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use pyre_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame,
};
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
    let stream = ensure_connection().await?;
    let (mut reader, mut writer) = stream.into_split();

    // Handshake.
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
        ServerMsg::Hello(_) => {}
        ServerMsg::Error(e) => anyhow::bail!("daemon refused handshake: {e}"),
        _ => anyhow::bail!("unexpected first frame from daemon"),
    }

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
