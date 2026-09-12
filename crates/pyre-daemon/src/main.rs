use std::fs;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::UnixListener;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

mod connection;
mod mux;
mod sock;
mod storage;

use connection::handle_client;
use mux::Mux;
use storage::Storage;

// Multi-threaded so one client's PTY write or redb commit can't stall
// every other session's output pump. Two workers is plenty: the daemon's
// work is I/O fan-out, not compute.
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    // Cheap pre-runtime flag handling so `--version` / `--help` can
    // smoke-test cleanly without spinning up the listener (and so
    // packaging scripts can sanity-check the binary).
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--version" | "-V" | "version" => {
                println!("pyred {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!("pyred — pyre's session daemon");
                println!();
                println!("pyred has no user-facing flags. Launch it indirectly via");
                println!("the `pyre` GUI, which auto-spawns the daemon on first attach.");
                return Ok(());
            }
            _ => {}
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tokio=warn")),
        )
        .init();

    let path = sock::socket_path()?;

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
    tracing::info!(?path, "pyred listening");

    let state_path = storage::default_path();
    let storage = Arc::new(Storage::open(&state_path)?);
    tracing::info!(?state_path, "state at");
    let mux = Arc::new(Mutex::new(Mux::new(storage)));

    loop {
        let (stream, _addr) = listener.accept().await?;
        let mux = mux.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, mux).await {
                tracing::warn!(error = ?e, "client task error");
            }
        });
    }
}
