use anyhow::{Context, Result, bail};
use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;
use winit::event_loop::{ControlFlow, EventLoop};

mod age;
mod app;
mod app_bundle;
mod bridge;
mod cli;
mod client;
mod copy_mode;
mod follow;
mod from_script;
mod heal;
mod help;
mod hint;
mod image_pipeline;
mod input_map;
mod inspect;
mod key_probe;
mod keymap;
mod keys;
mod locked;
mod macos;
mod marks;
mod notify;
#[cfg(target_os = "macos")]
mod notify_macos;
mod open_windows;
mod osc52;
mod palette;
mod peek;
mod quad;
mod remote;
mod render;
mod restart;
#[cfg(test)]
mod scratch;
mod selection;
mod sidebar;
mod spawn_plyd;
mod tabflash;
mod toast;
mod whichkey;
mod wm_state;

use app::{App, INITIAL_COLS, INITIAL_ROWS, UserEvent};
use std::sync::Arc;

fn main() -> Result<()> {
    // Before anything else, while there is one thread: a window started
    // through `~/.local/bin/ply` becomes Plyterm.app's own (its icon, its
    // bundle id), carrying the follow hand-over in the environment.
    app_bundle::reexec_through_bundle();
    follow::note_startup();
    let started_by_wm = from_script::take_launch_mark();
    // `ply keys` prints for a reader (or a program) on stdout; its stderr
    // is for problems, not the keymap's "loaded preset".
    let quiet = std::env::args().nth(1).as_deref() == Some("keys");
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            if quiet {
                return EnvFilter::new("warn");
            }
            // Silence wgpu/winit lifecycle chatter by default; opt in with
            // RUST_LOG=debug or RUST_LOG=wgpu_core=trace etc.
            EnvFilter::new(
                "info,wgpu_core=warn,wgpu_hal=warn,wgpu=warn,naga=warn,winit=warn,\
                 cosmic_text=error,fontdb=error",
            )
        }))
        // stdout is for what a command prints (`ply ls --json`); a log
        // line there corrupts it.
        .with_writer(std::io::stderr)
        .init();

    let mut args: Vec<String> = std::env::args().collect();
    // `ply -f` / `--foreground` keeps the GUI attached to this terminal
    // (logs on stderr); otherwise a GUI launch from a shell hands off.
    let foreground = args
        .get(1)
        .map(|s| s == "-f" || s == "--foreground")
        .unwrap_or(false);
    if foreground {
        args.remove(1);
    }
    // After flag handling so `--version` / `--help` never touch $HOME.
    // Nor does `config-template`: the installer runs it to write a config.
    // Nor `__bridge`: a remote window's way in, whose stderr is what that
    // window shows when it can't get through.
    if !matches!(
        args.get(1).map(|s| s.as_str()),
        Some("--version" | "-V" | "--help" | "-h" | "config-template" | "__bridge")
    ) {
        // Files never moved to ~/.klugutils/data/ply: say where they are,
        // once, and carry on with the new folder (nothing is moved here).
        if let Some(line) = ply_config::paths::unmigrated_line() {
            eprintln!("{line}");
        }
        ply_config::private::tighten_all();
    }
    // Only a person, the Dock or a window manager's key wants a window
    // from a bare `ply`; a script or an agent's shell gets the help.
    if args.len() == 1 && !foreground && from_script::bare_ply_is_from_a_script(started_by_wm) {
        print_help();
        eprintln!("ply: no window opened from a script; `ply attach <name>` opens one");
        std::process::exit(2);
    }
    refuse_host_elsewhere(&args)?;
    let attach = match args.get(1).map(String::as_str) {
        Some("attach") => Some(AttachArgs::parse(&args[2..])?),
        _ => None,
    };
    // A remote window's host, resolved before anything is opened: a bad
    // one is said here, not in a window.
    let remote = match attach.as_ref().and_then(|a| a.host.as_deref()) {
        Some(name) => {
            let cfg = ply_config::load(&ply_config::default_path());
            Some(
                remote::resolve(name, &cfg.remote)
                    .map_err(|e| anyhow::anyhow!("ply attach: {e}"))?,
            )
        }
        None => None,
    };
    let is_gui_launch = matches!(args.get(1).map(|s| s.as_str()), None | Some("attach"));
    if is_gui_launch && !foreground {
        // Typed in a terminal, a remote attach is tried here first, so
        // that what stops it (another release, no plyd there, ssh's own
        // error) is said in the terminal, not only in a window.
        if let Some(host) = &remote
            && typed_in_a_shell()
        {
            check_remote(host)?;
        }
        if detach_from_shell(&args[1..])? {
            // Typed in a terminal: say it there too, when a running plyd
            // has its saved sessions locked (none is started to find out;
            // the window says it either way). This machine's plyd: not a
            // remote window's business.
            if remote.is_none()
                && cli::locked_if_running(std::time::Duration::from_secs(2)) == Some(true)
            {
                eprintln!("{}", locked::CLI_LINE);
            }
            return Ok(());
        }
    }
    match args.get(1).map(|s| s.as_str()) {
        Some(cmd @ ("ls" | "list")) => {
            let (host, rest) = cli::take_host(cmd, &args[2..])?;
            let json = rest.iter().any(|a| a == "--json");
            match host {
                // Another computer's: its sessions, the same lines.
                Some(name) => {
                    let list = cli::remote_sessions(&cli::ssh_to(&name)?)?;
                    if json {
                        println!("{}", cli::ls_json(&list));
                    } else {
                        for s in &list {
                            println!("{}", cli::ls_line(s));
                        }
                    }
                    Ok(())
                }
                None if json => {
                    println!("{}", cli::ls_json(&fetch_sessions()?));
                    Ok(())
                }
                None => run_ls(),
            }
        }
        Some("run") => cli::run(&args[2..]),
        Some("close-pane") => cli::close_pane(&args[2..]),
        Some("focus-pane") => cli::focus_pane(&args[2..]),
        Some("inspect") => cli::inspect(&args[2..]),
        Some("daemon") => cli::daemon(&args[2..]),
        Some("store") => cli::store(&args[2..]),
        Some("window") => heal::window(&args[2..]),
        // `ply run --keep`'s wrapper, run inside the pane; not for people.
        Some("__keep") => std::process::exit(cli::keep(&args[2..])?),
        // A remote window's far end, run by its ssh; not for people.
        Some("__bridge") => std::process::exit(bridge::main()),
        Some("attach") => {
            let name = attach
                .and_then(|a| a.session)
                .unwrap_or_else(|| "default".into());
            run_gui_with_mode(client::Launch::Named(name), StartupMode::AutoAttach, remote)
        }
        Some("rename") => {
            const USAGE: &str = "usage: ply rename [--host H] <old> <new>";
            let (host, rest) = cli::take_host("rename", &args[2..])?;
            let mut words = rest.into_iter();
            let (Some(old), Some(new)) = (words.next(), words.next()) else {
                bail!("{USAGE}");
            };
            match host {
                None => run_rename(old, new),
                Some(name) => {
                    match cli::remote_request(
                        &cli::ssh_to(&name)?,
                        ClientMsg::RenameSession { old, new },
                    )? {
                        ServerMsg::SessionRenamed { old: o, new: n } => {
                            println!("renamed {o} -> {n}");
                            Ok(())
                        }
                        ServerMsg::Error(e) => bail!("rename failed: {e}"),
                        other => bail!("unexpected response: {other:?}"),
                    }
                }
            }
        }
        Some("send") => {
            // ply send [-n] [--host H] <session> <text…>
            let (host, mut rest) = cli::take_host("send", &args[2..])?;
            let newline = if rest.first().map(|s| s.as_str()) == Some("-n") {
                rest.remove(0);
                false
            } else {
                true
            };
            if rest.len() < 2 {
                bail!("usage: ply send [-n] [--host H] <session> <text…>");
            }
            let session = rest.remove(0);
            let mut text = rest.join(" ");
            if newline {
                text.push('\n');
            }
            match host {
                None => run_send(session, text.into_bytes()),
                Some(name) => {
                    match cli::remote_request(
                        &cli::ssh_to(&name)?,
                        ClientMsg::SendInputTo {
                            session,
                            pane: None,
                            bytes: text.into_bytes(),
                        },
                    )? {
                        ServerMsg::Ack => Ok(()),
                        ServerMsg::Error(e) => bail!("send failed: {e}"),
                        other => bail!("unexpected response: {other:?}"),
                    }
                }
            }
        }
        Some("delete") | Some("rm") => {
            let name = args
                .get(2)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("usage: ply delete <name>"))?;
            run_delete(name)
        }
        Some("checkpoint") => {
            let mut rest: Vec<String> = args[2..].to_vec();
            let stop = rest.iter().any(|a| a == "--stop");
            rest.retain(|a| a != "--stop");
            run_checkpoint(stop, rest.first().cloned())
        }
        Some("checkpoints") => run_checkpoints(),
        Some("restore") => {
            let name = args
                .get(2)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("usage: ply restore <name>"))?;
            run_restore(name)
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
        Some("hint") => hint::run(&args[2..]),
        // Prints and touches nothing: no window, no plyd, no file.
        Some("config-template") => match args.get(2).map(String::as_str) {
            None => {
                print!("{}", ply_config::template::starter());
                Ok(())
            }
            Some("--example") if args.len() == 3 => {
                print!("{}", ply_config::template::CONFIG_EXAMPLE);
                Ok(())
            }
            Some(other) => {
                eprintln!("ply config-template: unknown argument `{other}` (only --example)");
                std::process::exit(2);
            }
        },
        // Reads the config and prints: no window, no plyd.
        Some("keys") => std::process::exit(keys::run(&args[2..])),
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
            //
            // $PLY_SESSION is a session asked for, attached whoever is on
            // it. Otherwise the last session only when no window is on it:
            // macOS relaunches every window after a restart, each a bare
            // `ply`, and they must not all land on one session
            // (`open_windows`).
            let launch = match std::env::var("PLY_SESSION") {
                Ok(session) => client::Launch::Named(session),
                Err(_) => {
                    client::Launch::Bare(load_last_session().unwrap_or_else(|| "default".into()))
                }
            };
            run_gui_with_mode(launch, StartupMode::AutoAttach, None)
        }
    }
}

/// A GUI launch typed into a shell shouldn't pin that shell: re-launch
/// through Plyterm.app when it's installed (so the Dock shows the real
/// icon and the window is a proper app), else spawn ourselves detached.
/// Returns true when the caller should exit — the launched process owns
/// the window from here. Not taken when stdin isn't a terminal (that's
/// the .app shim or a script calling us) or under `PLY_FOREGROUND=1`.
fn detach_from_shell(gui_args: &[String]) -> Result<bool> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || std::env::var_os("PLY_FOREGROUND").is_some() {
        return Ok(false);
    }
    // `open` doesn't forward our environment, so turn $PLY_SESSION into
    // an explicit `attach <name>` first.
    let mut forward: Vec<String> = gui_args.to_vec();
    if forward.is_empty()
        && let Ok(s) = std::env::var("PLY_SESSION")
        && !s.is_empty()
    {
        forward = vec!["attach".into(), s];
    }
    launch_window(&forward)?;
    Ok(true)
}

/// Open a window running `ply <forward…>`, detached from the caller:
/// through Plyterm.app when it's installed, so it is a proper app with
/// the real Dock icon, else a copy of ourselves in its own process group.
pub(crate) fn launch_window(forward: &[String]) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let candidates = [
            Some(std::path::PathBuf::from("/Applications/Plyterm.app")),
            home.map(|h| h.join("Applications").join("Plyterm.app")),
        ];
        if let Some(app) = candidates.into_iter().flatten().find(|p| p.is_dir()) {
            let mut cmd = std::process::Command::new("/usr/bin/open");
            cmd.arg("-na").arg(&app);
            if !forward.is_empty() {
                cmd.arg("--args").args(forward);
            }
            let status = cmd.status().context("open Plyterm.app")?;
            if status.success() {
                return Ok(());
            }
            eprintln!("ply: `open {}` failed; launching directly", app.display());
        }
    }
    // No bundle: run a detached copy of ourselves in its own process
    // group with stdio closed, so the shell prompt comes straight back.
    let exe = std::env::current_exe().context("current exe")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(forward)
        .env("PLY_FOREGROUND", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().context("spawn detached ply")?;
    Ok(())
}

fn print_help() {
    println!("ply — modern GPU terminal + multiplexer");
    println!();
    println!("USAGE:");
    println!(
        "    ply                       open the last-used session (or $PLY_SESSION) in a new window; another window on it: one with none"
    );
    println!("    ply attach <name>         attach to / create a named session");
    println!(
        "    ply attach --host <host> [name]  a window on another computer's session, over ssh (its plyd already running, a ply of the same protocol on both); <host>: a name in [remote] hosts or an ssh destination"
    );
    println!(
        "                              --host <host> on ls, rename, send, run and close-pane: the same, on that computer's plyd"
    );
    println!(
        "    ply -f | --foreground …   run the window attached to this terminal (logs on stderr)"
    );
    println!(
        "    ply ls [--json] [--host H]  list sessions: * running, (N windows) open on it; several share the smallest one's size (--json: tabs, panes, cwd, process; focused_at: the window you were in last)"
    );
    println!("    ply rename [--host H] <old> <new>  rename a session (in-memory + on-disk state)");
    println!("    ply delete <name>         remove a session (kills shells, drops on-disk state)");
    println!(
        "    ply send [-n] [--host H] <name> <text>  type text into a session's focused pane (-n: no newline)"
    );
    println!(
        "    ply checkpoint [--stop] [name]  save state + config to ~/.ply/checkpoints/<name>/ (before a reboot / OS upgrade)"
    );
    println!(
        "    ply run <name> [--tab | --split right|down [--at <pane id> [--at-title T]]] [--cwd DIR] [--title T] [--keep] [--new] [--no-window] [--json] [--host H] -- <cmd…>"
    );
    println!(
        "                              run a command in a new tab or split of a session, and show it; a --tab that closes takes its window back to the tab it was on; with --host the command is found on that computer, --cwd is a full path there, no --keep"
    );
    println!(
        "    ply close-pane <id> [--session S] [--title T] [--host H]  close a pane (SIGHUP, then SIGKILL after 5 s); refuses if it isn't in S or labelled T"
    );
    println!("    ply focus-pane <id> [--session S] [--title T] [--no-window] [--json]");
    println!(
        "                              go to a running pane: its tab, the focus, the window raised"
    );
    println!(
        "    ply daemon stop [--force] save every session and stop plyd; refuses while shells run unless --force"
    );
    println!(
        "    ply daemon shells [--before <unix secs>] [--json]  live shells and when they started (--before: only older ones)"
    );
    println!(
        "    ply store status [--json] | unlock | seal | export <file> | import <file> [--replace] | recover"
    );
    println!(
        "                              the encrypted state: its key, moving it to a new Mac, recovery"
    );
    println!(
        "    ply window heal [--reopen] [session]  a window at the wrong size or deaf to keys: set it right from another terminal, ssh or a console (every window without a session); --reopen closes it and prints the `ply attach` that reopens it. Never touches plyd: shells keep running. A window older than this command closes on heal"
    );
    println!(
        "    ply inspect [<pane id>] [--session S]  a pane's terminal state from plyd and each window: cursor, wrap, modes, kitty keys, the cursor and prompt rows' cells; differences flagged (no pane id: the focused pane of S or of the only session). Reads only"
    );
    println!("    ply checkpoints           list checkpoints");
    println!(
        "    ply restore <name>        put a checkpoint back (stops the daemon; keeps a copy of what it replaced)"
    );
    println!("    ply keymaps               list key presets (built-in + ~/.ply/keymaps/)");
    println!(
        "    ply keymap [name]         print a preset's TOML (copy it to ~/.ply/keymaps/ to edit)"
    );
    println!(
        "    ply hint [--width N] [--pinned] [chord…]  the key hint after those keys (`ply hint cmd+g '['`: copy mode), every page, N cells wide"
    );
    println!(
        "    ply keys [--json|--tsv] [query]  every key of your keymap ([keys] applied) and the built-in modes, as cmd+? lists them; a query keeps rows holding every word (none: exit 1)"
    );
    println!(
        "    ply config-template [--example]  print the config.toml a fresh install writes: every option, commented at its default (--example: config.example.toml, which ply keeps beside your config)"
    );
    println!("    ply help                 show this help");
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

fn fetch_sessions() -> Result<Vec<ply_protocol::SessionInfo>> {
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
            ServerMsg::Sessions(list) => Ok(list),
            ServerMsg::Error(e) => bail!("daemon error: {e}"),
            other => bail!("unexpected reply: {other:?}"),
        }
    })
}

fn run_ls() -> Result<()> {
    for s in fetch_sessions()? {
        println!("{}", cli::ls_line(&s));
    }
    // On stderr: stdout stays one session per line.
    if let Ok(st) = cli::store_status()
        && st.state != "open"
    {
        eprintln!("{}", locked::CLI_LINE);
    }
    Ok(())
}

/// `~/.ply` (beside config.toml), where checkpoints live too.
fn ply_dir() -> Result<std::path::PathBuf> {
    ply_config::default_path()
        .parent()
        .map(|p| p.to_path_buf())
        .context("config path has no parent")
}

/// Stop plyd and wait for it to go. The daemon saves every session on
/// SIGTERM, so this is the consistent way to get at state.db. Every
/// shell in every session ends; layouts come back on the next launch.
fn stop_daemon_blocking() -> Result<()> {
    let _ = std::process::Command::new("pkill")
        .args(["-x", "plyd"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    for _ in 0..100 {
        let alive = std::process::Command::new("pgrep")
            .args(["-x", "plyd"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    bail!("plyd is still running after 5s")
}

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) -> Result<()> {
    ply_config::private::create_dir(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

/// What a checkpoint carries: everything under ~/.ply that isn't
/// regenerated at start (the socket dir, the shell shim) or a checkpoint.
/// The state itself (`state.db`) is copied by the daemon, which holds its
/// key; `db-key.age` is that key sealed for recovery.
const CHECKPOINT_FILES: &[&str] = &[
    "config.toml",
    "last_session",
    "db-key.age",
    "db-key.age.recipient",
];
/// The encrypted state, and the plaintext one builds before 3.0 kept
/// (a checkpoint older than that; plyd migrates it on start).
const STATE_DB: &str = "state.db";
const STATE_LEGACY: &str = "state.redb";

/// `path`, `path-wal`, `path-shm`: SQLite's files for one database. A
/// stale -wal beside a restored db would be replayed into it.
fn db_files(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    ["", "-wal", "-shm"]
        .iter()
        .map(|s| {
            let mut p = path.as_os_str().to_owned();
            p.push(s);
            std::path::PathBuf::from(p)
        })
        .collect()
}
const CHECKPOINT_DIRS: &[&str] = &["keymaps", "ai"];

fn timestamp() -> String {
    std::process::Command::new("date")
        .arg("+%Y%m%d-%H%M%S")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "now".into())
}

/// `ply checkpoint [--stop] [name]`: copy the daemon's state and your
/// config into ~/.ply/checkpoints/<name>/ with a README that says how
/// to get back — meant for right before an OS upgrade or a reboot.
fn run_checkpoint(stop: bool, name: Option<String>) -> Result<()> {
    let name = name.unwrap_or_else(timestamp);
    if name.is_empty() || name.contains('/') {
        bail!("checkpoint name must be a plain name, got {name:?}");
    }
    let root = ply_dir()?;
    let dir = root.join("checkpoints").join(&name);
    if dir.exists() {
        bail!("checkpoint {name} already exists at {}", dir.display());
    }
    // Ask the daemon what it has before (maybe) stopping it.
    let sessions = fetch_sessions().unwrap_or_default();
    ply_config::private::create_dir(&dir)?;
    // A consistent copy, still encrypted under this Mac's key, made by the
    // daemon while it runs. Without one (no daemon, or its state locked),
    // the file as it is on disk.
    let snapshot = cli::store_snapshot(&dir.join(STATE_DB));
    if stop {
        println!("stopping plyd (every shell ends; layouts persist)…");
        stop_daemon_blocking()?;
    }
    if let Err(e) = snapshot {
        let src = root.join(STATE_DB);
        if src.exists() {
            eprintln!("note: the daemon didn't copy the state ({e:#}); copying the file");
            for (from, to) in db_files(&src).iter().zip(db_files(&dir.join(STATE_DB))) {
                if from.exists() {
                    std::fs::copy(from, to)?;
                }
            }
        }
    }
    for f in CHECKPOINT_FILES {
        let src = root.join(f);
        if src.exists() {
            std::fs::copy(&src, dir.join(f))?;
        }
    }
    for d in CHECKPOINT_DIRS {
        let src = root.join(d);
        if src.is_dir() {
            copy_dir(&src, &dir.join(d))?;
        }
    }
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "~".into());
    let mut readme = String::new();
    readme.push_str(&format!("plyterm checkpoint {name}\n"));
    readme.push_str(&format!("taken from: {cwd}\n"));
    readme.push_str(&format!(
        "daemon: {}\n\n",
        if stop {
            "stopped first (consistent copy)"
        } else {
            "left running (the daemon's own copy)"
        }
    ));
    readme.push_str("sessions at the time:\n");
    if sessions.is_empty() {
        readme.push_str("  (daemon not reachable)\n");
    }
    for s in &sessions {
        let tabs = s.windows.len().max(1);
        readme.push_str(&format!(
            "  {}{}  ({tabs} tab{}, {} pane{})\n",
            if s.attached { "* " } else { "  " },
            s.name,
            if tabs == 1 { "" } else { "s" },
            s.pane_count,
            if s.pane_count == 1 { "" } else { "s" }
        ));
    }
    readme.push_str(&format!(
        "\nafter the reboot / OS upgrade:\n  \
         1. launch plyterm (Spotlight, Dock, or `ply`) — sessions, tabs and panes\n     \
            come back from ~/.ply/state.db with fresh shells in their directories\n  \
         2. only if that state is missing or broken:  ply restore {name}\n  \
         3. resume Claude Code where you were:  cd {cwd} && claude --continue\n"
    ));
    ply_config::private::write(&dir.join("README.txt"), &readme)?;
    // `fs::copy` keeps the source's mode; a checkpoint holds the state
    // file's scrollback either way.
    ply_config::private::tighten(&dir);
    println!("checkpoint {name} written to {}\n", dir.display());
    print!("{readme}");
    if stop {
        println!("\nplyd is stopped; the next `ply` starts it again.");
    }
    Ok(())
}

fn run_checkpoints() -> Result<()> {
    let dir = ply_dir()?.join("checkpoints");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        println!("no checkpoints yet (ply checkpoint [name])");
        return Ok(());
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .collect();
    names.sort();
    if names.is_empty() {
        println!("no checkpoints yet (ply checkpoint [name])");
    }
    for n in names {
        // Count the lines of the "sessions at the time:" block.
        let sessions = std::fs::read_to_string(dir.join(&n).join("README.txt"))
            .ok()
            .map(|r| {
                r.lines()
                    .skip_while(|l| !l.starts_with("sessions at the time:"))
                    .skip(1)
                    .take_while(|l| !l.trim().is_empty())
                    .filter(|l| !l.contains("not reachable"))
                    .count()
            })
            .unwrap_or(0);
        println!("{n:<24} {sessions} session(s)   {}", dir.join(&n).display());
    }
    Ok(())
}

/// `ply restore <name>`: stop the daemon and put a checkpoint's files
/// back under ~/.ply. The current state is saved to
/// checkpoints/<name>.replaced-<time> first so this is reversible.
fn run_restore(name: String) -> Result<()> {
    let root = ply_dir()?;
    let dir = root.join("checkpoints").join(&name);
    if !dir.is_dir() {
        bail!("no checkpoint named {name}; see `ply checkpoints`");
    }
    println!("stopping plyd (every shell ends)…");
    stop_daemon_blocking()?;
    let backup = root
        .join("checkpoints")
        .join(format!("{name}.replaced-{}", timestamp()));
    ply_config::private::create_dir(&backup)?;
    for f in CHECKPOINT_FILES {
        let cur = root.join(f);
        if cur.exists() {
            std::fs::copy(&cur, backup.join(f))?;
        }
        let src = dir.join(f);
        if src.exists() {
            std::fs::copy(&src, &cur)?;
        }
    }
    // The state: whichever form the checkpoint has replaces both forms
    // here, so plyd opens (or migrates) exactly what was restored.
    let (db, legacy) = (dir.join(STATE_DB), dir.join(STATE_LEGACY));
    if db.exists() || legacy.exists() {
        let mut current = db_files(&root.join(STATE_DB));
        current.push(root.join(STATE_LEGACY));
        for cur in current {
            if cur.exists() {
                std::fs::copy(&cur, backup.join(cur.file_name().unwrap()))?;
                std::fs::remove_file(&cur)?;
            }
        }
        let from = if db.exists() { db } else { legacy };
        std::fs::copy(&from, root.join(from.file_name().unwrap()))?;
    }
    for d in CHECKPOINT_DIRS {
        let cur = root.join(d);
        if cur.is_dir() {
            copy_dir(&cur, &backup.join(d))?;
        }
        let src = dir.join(d);
        if src.is_dir() {
            copy_dir(&src, &cur)?;
        }
    }
    ply_config::private::tighten(&root);
    println!(
        "restored {name}; previous state kept at {}\nlaunch plyterm to reattach",
        backup.display()
    );
    Ok(())
}

/// File ply writes after a successful Attach so the next launch can pick
/// up where the user left off. Lives next to the daemon's socket / state in
/// `~/.ply/`.
pub fn last_session_path() -> std::path::PathBuf {
    ply_config::paths::in_home("last_session")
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

/// `ply attach [--host <host>] [name]`.
#[derive(Debug, Default, PartialEq, Eq)]
struct AttachArgs {
    host: Option<String>,
    session: Option<String>,
}

impl AttachArgs {
    fn parse(args: &[String]) -> Result<Self> {
        const USAGE: &str = "usage: ply attach [--host <host>] [name]";
        let mut out = Self::default();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let host = if a == "--host" {
                Some(it.next().cloned().ok_or_else(|| anyhow::anyhow!(USAGE))?)
            } else {
                a.strip_prefix("--host=").map(String::from)
            };
            match host {
                Some(_) if out.host.is_some() => bail!("ply attach: --host given twice"),
                Some(h) => out.host = Some(h),
                None if out.session.is_none() => out.session = Some(a.clone()),
                None => bail!("ply attach: one session name only ({USAGE})"),
            }
        }
        Ok(out)
    }
}

/// `--host` is for `ply attach` and the plain session commands
/// ([`cli::HOST_COMMANDS`]); any other command that talks to plyd would
/// otherwise talk to this machine's, quietly. Words after `--` are a
/// command's own (`ply run -- ssh --host …`), and so is `ply send`'s text
/// after the session.
fn refuse_host_elsewhere(args: &[String]) -> Result<()> {
    let Some(cmd) = args.get(1).map(String::as_str) else {
        return Ok(());
    };
    if matches!(cmd, "attach" | "__bridge" | "__keep") || cli::HOST_COMMANDS.contains(&cmd) {
        return Ok(());
    }
    let is_host = |a: &String| a == "--host" || a.starts_with("--host=");
    let has_host = if cmd == "send" {
        args[2..]
            .iter()
            .take_while(|a| a.starts_with('-'))
            .any(is_host)
    } else {
        args[2..].iter().take_while(|a| *a != "--").any(is_host)
    };
    if has_host {
        bail!(
            "ply {cmd}: --host is for attach, ls, send, run, rename and close-pane; run `ply {cmd}` on that host (ssh <host> ply {cmd} …)"
        );
    }
    Ok(())
}

/// A person at a terminal typed this (not the app shim, a script or the
/// window manager): what `detach_from_shell` hands off from.
fn typed_in_a_shell() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::env::var_os("PLY_FOREGROUND").is_none()
}

/// Try the remote host once from the terminal; refuse there, with why.
fn check_remote(host: &remote::Host) -> Result<()> {
    if let Err(why) = client::preflight(host) {
        eprintln!("ply: can't attach to {}: {why}", host.label);
        std::process::exit(1);
    }
    Ok(())
}

fn run_gui_with_mode(
    launch: client::Launch,
    _mode: StartupMode,
    remote: Option<remote::Host>,
) -> Result<()> {
    let config_path = ply_config::default_path();
    let config = Arc::new(ply_config::load(&config_path));
    // config.example.toml beside the config, when this build's template
    // differs from it: once per window process, on a thread of its own so
    // the first frame never waits on the disk. A failure is a log line.
    if let Err(e) = std::thread::Builder::new()
        .name("ply-config-example".into())
        .spawn(move || ply_config::template::refresh_example(&config_path))
    {
        tracing::warn!(error = %e, "config.example.toml not refreshed");
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        followed = follow::inherited().is_follow(),
        "window"
    );

    let mut event_loop = EventLoop::<UserEvent>::with_user_event();
    // `PLY_NO_FOCUS=1`: a window that does not take focus or a Dock
    // icon, for looking at a change in a scratch window while the real
    // one keeps the keyboard.
    #[cfg(target_os = "macos")]
    if std::env::var_os("PLY_NO_FOCUS").is_some() {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        event_loop
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false);
    } else if follow::inherited().active == Some(false) {
        // Following the daemon from a window that didn't have the
        // keyboard: don't take it now.
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        event_loop.with_activate_ignoring_other_apps(false);
    }
    let event_loop = event_loop.build()?;
    // Wait by default — the app re-schedules WaitUntil(next_blink) inside
    // about_to_wait so we don't spin the CPU when idle.
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let proxy_for_app = proxy.clone();
    // `ply window heal` from another terminal: caught from here on, before
    // this window is in the open-windows record that command reads.
    let proxy_for_heal = proxy.clone();
    if let Err(e) = heal::start(move || proxy_for_heal.send_event(UserEvent::Heal).is_ok()) {
        tracing::warn!(error = ?e, "no `ply window heal` for this window");
    }
    let (commands_tx, commands_rx) = mpsc::unbounded_channel();
    // This machine's plyd, or another's over ssh: a remote window never
    // starts, stops, swaps or follows a daemon.
    let (transport, label) = match remote {
        Some(host) => {
            let label = host.label.clone();
            let ssh = client::Ssh::new(host);
            let poke = ssh.poke();
            (client::Transport::Ssh(ssh), Some((label, poke)))
        }
        None => (client::Transport::Unix(client::daemon_socket_path()), None),
    };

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
                launch,
                true, // always auto-attach
                transport,
            )) {
                tracing::error!(error = ?e, "client task exited");
            }
        })?;

    let mut app = App::new(commands_tx, config, proxy_for_app, label);
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn attach_takes_a_host_and_a_session_in_either_order() {
        let parse = |s: &str| AttachArgs::parse(&words(s));
        assert_eq!(parse("").unwrap(), AttachArgs::default());
        assert_eq!(parse("work").unwrap().session.as_deref(), Some("work"));
        for s in ["--host mini work", "work --host mini", "--host=mini work"] {
            let a = parse(s).unwrap();
            assert_eq!(
                (a.host.as_deref(), a.session.as_deref()),
                (Some("mini"), Some("work")),
                "{s}"
            );
        }
        assert!(parse("--host").is_err());
        assert!(parse("--host a --host b").is_err());
        assert!(parse("one two").is_err());
    }

    /// `--host` on a command that doesn't take it is refused, never
    /// quietly sent to this machine's plyd; a command's own words are
    /// left alone.
    #[test]
    fn host_is_for_attach_and_the_plain_commands() {
        let check = |s: &str| refuse_host_elsewhere(&words(&format!("ply {s}")));
        for s in [
            "delete main --host mini",
            "daemon stop --host mini",
            "focus-pane 3 --host mini",
            "inspect --host=mini",
            "store status --host mini",
        ] {
            let e = check(s).expect_err(s).to_string();
            assert!(
                e.contains("--host is for attach, ls, send, run, rename and close-pane"),
                "{e}"
            );
        }
        for s in [
            "attach --host mini",
            "ls --host mini",
            "list --json --host=mini",
            "rename a b --host=mini",
            "send --host mini main hi",
            "run main --host mini -- top",
            "close-pane 3 --host mini",
            "send main ssh --host mini",
            "run main -- ssh --host mini",
            "delete main -- --host",
            "ls",
        ] {
            assert!(check(s).is_ok(), "{s}");
        }
    }
}
