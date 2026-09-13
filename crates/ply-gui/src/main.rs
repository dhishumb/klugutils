use anyhow::{Context, Result, bail};
use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;
use winit::event_loop::{ControlFlow, EventLoop};

mod app;
mod client;
mod image_pipeline;
mod input_map;
mod keymap;
mod macos;
mod osc52;
mod palette;
mod quad;
mod render;
mod selection;

use app::{App, INITIAL_COLS, INITIAL_ROWS, UserEvent};
use std::sync::Arc;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // Silence wgpu/winit lifecycle chatter by default; opt in with
            // RUST_LOG=debug or RUST_LOG=wgpu_core=trace etc.
            EnvFilter::new(
                "info,wgpu_core=warn,wgpu_hal=warn,wgpu=warn,naga=warn,winit=warn,\
                 cosmic_text=error,fontdb=error",
            )
        }))
        .init();

    let args: Vec<String> = std::env::args().collect();
    // After flag handling so `--version` / `--help` never touch $HOME.
    if !matches!(
        args.get(1).map(|s| s.as_str()),
        Some("--version" | "-V" | "--help" | "-h")
    ) {
        ply_config::migrate_legacy_home();
    }
    match args.get(1).map(|s| s.as_str()) {
        Some("ls") | Some("list") => run_ls(),
        Some("attach") => {
            let name = args.get(2).cloned().unwrap_or_else(|| "default".into());
            run_gui_with_mode(name, StartupMode::AutoAttach)
        }
        Some("rename") => {
            let old = args
                .get(2)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("usage: ply rename <old> <new>"))?;
            let new = args
                .get(3)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("usage: ply rename <old> <new>"))?;
            run_rename(old, new)
        }
        Some("send") => {
            // ply send [-n] <session> <text…>
            let mut rest: Vec<String> = args[2..].to_vec();
            let newline = if rest.first().map(|s| s.as_str()) == Some("-n") {
                rest.remove(0);
                false
            } else {
                true
            };
            if rest.len() < 2 {
                bail!("usage: ply send [-n] <session> <text…>");
            }
            let session = rest.remove(0);
            let mut text = rest.join(" ");
            if newline {
                text.push('\n');
            }
            run_send(session, text.into_bytes())
        }
        Some("delete") | Some("rm") => {
            let name = args
                .get(2)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("usage: ply delete <name>"))?;
            run_delete(name)
        }
        Some("keymaps") => {
            // Built-ins plus whatever the user dropped in ~/.ply/keymaps/.
            for name in ply_config::BUILTIN_KEYMAPS {
                println!("{name:<12} built-in");
            }
            let dir = ply_config::keymaps_dir();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                let mut names: Vec<String> = rd
                    .flatten()
                    .filter_map(|e| {
                        let p = e.path();
                        (p.extension()? == "toml")
                            .then(|| p.file_stem()?.to_str().map(String::from))?
                    })
                    .collect();
                names.sort();
                for n in names {
                    println!("{n:<12} {}", dir.join(format!("{n}.toml")).display());
                }
            }
            Ok(())
        }
        Some("keymap") => {
            // Print a preset's TOML so it can be copied and edited:
            //   ply keymap ply > ~/.ply/keymaps/mine.toml
            let name = args.get(2).map(String::as_str).unwrap_or("ply");
            match ply_config::resolve_keymap(name) {
                Some((source, text)) => {
                    eprintln!("# {source}");
                    print!("{text}");
                    Ok(())
                }
                None => bail!("no keymap named {name}. Try `ply keymaps`."),
            }
        }
        Some("help") | Some("--help") | Some("-h") => {
            print_help();
            Ok(())
        }
        Some("--version") | Some("-V") | Some("version") => {
            println!("ply {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) if !other.is_empty() && !other.starts_with('-') => {
            bail!("unknown subcommand: {other}. Try `ply help`.")
        }
        _ => {
            // No explicit session — resume the last-used session (or
            // "default" if no `~/.ply/last_session` exists, or whatever
            // $PLY_SESSION says). The interactive picker is reachable
            // anytime from the running terminal via the normal chord —
            // a launch-time picker was attempted but the hidden /
            // transparent / maximised combination on macOS never showed
            // the window cleanly enough to ship, so we land directly in
            // the user's last session and let them switch from there.
            let session = std::env::var("PLY_SESSION")
                .ok()
                .or_else(load_last_session)
                .unwrap_or_else(|| "default".into());
            run_gui_with_mode(session, StartupMode::AutoAttach)
        }
    }
}

fn print_help() {
    println!("ply — modern GPU terminal + multiplexer");
    println!();
    println!("USAGE:");
    println!("    ply                       attach to the `default` session (or $PLY_SESSION)");
    println!("    ply attach <name>         attach to / create a named session");
    println!("    ply ls                    list sessions on the daemon");
    println!("    ply rename <old> <new>    rename a session (in-memory + on-disk state)");
    println!("    ply delete <name>         remove a session (kills shells, drops on-disk state)");
    println!(
        "    ply send [-n] <name> <text> type text into a session's focused pane (-n: no newline)"
    );
    println!("    ply keymaps               list key presets (built-in + ~/.ply/keymaps/)");
    println!(
        "    ply keymap [name]         print a preset's TOML (copy it to ~/.ply/keymaps/ to edit)"
    );
    println!("    ply help                  show this help");
}

fn run_send(session: String, bytes: Vec<u8>) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let stream = client::connect_and_handshake().await?;
        let (mut r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::SendInputTo {
                session,
                pane: None,
                bytes,
            },
        )
        .await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::Ack => Ok(()),
            ServerMsg::Error(e) => bail!("send failed: {e}"),
            other => bail!("unexpected response: {other:?}"),
        }
    })
}

fn run_delete(name: String) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let stream = client::ensure_connection().await?;
        let (mut r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::Hello(_) => {}
            ServerMsg::Error(e) => bail!("daemon refused handshake: {e}"),
            other => bail!("unexpected first frame: {other:?}"),
        }
        write_frame(&mut w, &ClientMsg::DeleteSession { name: name.clone() }).await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::SessionDeleted { name: n } => {
                println!("deleted {n}");
                Ok(())
            }
            ServerMsg::Error(e) => bail!("delete failed: {e}"),
            other => bail!("unexpected response: {other:?}"),
        }
    })
}

fn run_rename(old: String, new: String) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let stream = client::ensure_connection().await?;
        let (mut r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::Hello(_) => {}
            ServerMsg::Error(e) => bail!("daemon refused handshake: {e}"),
            other => bail!("unexpected first frame: {other:?}"),
        }
        write_frame(
            &mut w,
            &ClientMsg::RenameSession {
                old: old.clone(),
                new: new.clone(),
            },
        )
        .await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::SessionRenamed { old: o, new: n } => {
                println!("renamed {o} -> {n}");
                Ok(())
            }
            ServerMsg::Error(e) => bail!("rename failed: {e}"),
            other => bail!("unexpected response: {other:?}"),
        }
    })
}

fn run_ls() -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let stream = client::ensure_connection().await?;
        let (mut r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::Hello(_) => {}
            ServerMsg::Error(e) => bail!("daemon refused handshake: {e}"),
            other => bail!("unexpected first frame: {other:?}"),
        }
        write_frame(&mut w, &ClientMsg::ListSessions).await?;
        match read_frame::<_, ServerMsg>(&mut r).await? {
            ServerMsg::Sessions(list) => {
                if list.is_empty() {
                    println!("(no sessions)");
                } else {
                    for s in list {
                        let marker = if s.attached { "* " } else { "  " };
                        println!("{marker}{}", s.name);
                    }
                }
            }
            other => bail!("expected Sessions response, got {other:?}"),
        }
        Ok(())
    })
}

/// File ply writes after a successful Attach so the next launch can pick
/// up where the user left off. Lives next to the daemon's socket / state in
/// `~/.ply/`.
pub fn last_session_path() -> std::path::PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
    std::path::PathBuf::from(home).join(".ply/last_session")
}

fn load_last_session() -> Option<String> {
    let path = last_session_path();
    let raw = std::fs::read_to_string(&path).ok()?;
    let name = raw.trim().to_string();
    if name.is_empty() { None } else { Some(name) }
}

/// How ply attaches on launch. Currently only one variant — the launch-
/// time picker was attempted but didn't render reliably on macOS with the
/// hide-then-reveal flow, so we always auto-attach. Keeping the enum
/// (rather than collapsing back to a bool) leaves the door open for an
/// in-window picker once we have a working visibility path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    AutoAttach,
}

fn run_gui_with_mode(session: String, _mode: StartupMode) -> Result<()> {
    let config = Arc::new(ply_config::load(&ply_config::default_path()));

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    // Wait by default — the app re-schedules WaitUntil(next_blink) inside
    // about_to_wait so we don't spin the CPU when idle.
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let proxy_for_app = proxy.clone();
    let (commands_tx, commands_rx) = mpsc::unbounded_channel();

    std::thread::Builder::new()
        .name("ply-client".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!(error = %e, "build tokio runtime");
                    return;
                }
            };
            if let Err(e) = rt.block_on(client::run(
                proxy,
                commands_rx,
                INITIAL_COLS,
                INITIAL_ROWS,
                session,
                true, // always auto-attach
            )) {
                tracing::error!(error = ?e, "client task exited");
            }
        })?;

    let mut app = App::new(commands_tx, config, proxy_for_app);
    event_loop.run_app(&mut app)?;
    Ok(())
}
