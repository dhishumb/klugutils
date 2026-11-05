// Scripting commands that talk to plyd without a window: `ply ls --json`,
// `ply run`, `ply close-pane`, `ply daemon stop`, and `ply __keep`, the wrapper `ply run
// --keep` puts around a command. Launchers (Pluck) drive these to start a
// long-running job in a pane the user picked, instead of typing into
// whatever pane happens to have focus.

use anyhow::{Context, Result, bail};
use ply_protocol::{ClientMsg, PaneId, RunPlace, ServerMsg, SessionInfo, SplitDir};
use ply_protocol::{read_frame, write_frame};
use serde_json::json;

use crate::client;

/// One request, one reply, over a fresh connection.
fn request(msg: ClientMsg) -> Result<ServerMsg> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let stream = client::connect_and_handshake().await?;
        let (mut r, mut w) = stream.into_split();
        write_frame(&mut w, &msg).await?;
        Ok(read_frame::<_, ServerMsg>(&mut r).await?)
    })
}

/// `ply ls --json`: every session with its tabs and panes.
pub fn ls_json(list: &[SessionInfo]) -> serde_json::Value {
    let sessions: Vec<serde_json::Value> = list
        .iter()
        .map(|s| {
            let tabs: Vec<serde_json::Value> = s
                .windows
                .iter()
                .map(|w| {
                    let panes: Vec<serde_json::Value> = w
                        .panes
                        .iter()
                        .map(|p| {
                            json!({
                                "id": p.id.0,
                                "index": p.index,
                                "cwd": p.cwd,
                                "process": p.process,
                                "idle": p.idle,
                                "title": p.title,
                                "name": p.name,
                                "focused": p.focused,
                            })
                        })
                        .collect();
                    json!({
                        "index": w.index,
                        "name": w.name,
                        "active": w.active,
                        "panes": panes,
                    })
                })
                .collect();
            json!({
                "name": s.name,
                "live": s.attached,
                "windows_open": s.clients,
                "last_used": s.last_used,
                "tabs": tabs,
            })
        })
        .collect();
    serde_json::Value::Array(sessions)
}

const RUN_USAGE: &str = "usage: ply run <session> [--tab | --split right|down] [--cwd DIR] \
[--title T] [--keep] [--new] [--no-window] [--json] -- <cmd> [args…]";

/// `ply run`, parsed.
#[derive(Debug, PartialEq)]
struct RunArgs {
    session: String,
    place: RunPlace,
    cwd: Option<std::path::PathBuf>,
    title: Option<String>,
    keep: bool,
    create: bool,
    window: bool,
    json: bool,
    cmd: Vec<String>,
}

fn parse_run(args: &[String]) -> Result<RunArgs> {
    let mut it = args.iter();
    let mut session = None;
    let mut out = RunArgs {
        session: String::new(),
        place: RunPlace::Tab,
        cwd: None,
        title: None,
        keep: false,
        create: false,
        window: true,
        json: false,
        cmd: Vec::new(),
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => {
                out.cmd = it.by_ref().cloned().collect();
                break;
            }
            "--tab" => out.place = RunPlace::Tab,
            "--split" => {
                out.place = match it.next().map(String::as_str) {
                    Some("right") => RunPlace::Split(SplitDir::Vertical),
                    Some("down") => RunPlace::Split(SplitDir::Horizontal),
                    _ => bail!("--split takes right or down\n{RUN_USAGE}"),
                }
            }
            "--cwd" => {
                let dir = it.next().context(RUN_USAGE)?;
                out.cwd = Some(std::path::absolute(dir).context("--cwd")?);
            }
            "--title" => out.title = Some(it.next().context(RUN_USAGE)?.clone()),
            "--keep" => out.keep = true,
            "--new" => out.create = true,
            "--no-window" => out.window = false,
            "--json" => out.json = true,
            flag if flag.starts_with('-') => bail!("unknown flag {flag}\n{RUN_USAGE}"),
            // The session, then (without `--`) the command and its args.
            word if session.is_none() => session = Some(word.to_string()),
            word => {
                out.cmd.push(word.to_string());
                out.cmd.extend(it.by_ref().cloned());
                break;
            }
        }
    }
    out.session = session.context(RUN_USAGE)?;
    if out.cmd.is_empty() {
        bail!("nothing to run\n{RUN_USAGE}");
    }
    Ok(out)
}

/// `cmd` as the daemon should exec it: a bare name looked up on *our*
/// PATH, because the daemon's is whatever launchd gave the app.
fn resolve_program(cmd: &str) -> Result<String> {
    if cmd.contains('/') {
        return Ok(cmd.to_string());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(cmd);
        if is_executable(&candidate) {
            return Ok(candidate.to_string_lossy().into_owned());
        }
    }
    bail!("{cmd}: command not found")
}

fn is_executable(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn run(args: &[String]) -> Result<()> {
    let a = parse_run(args)?;
    let mut cmd = a.cmd.clone();
    cmd[0] = resolve_program(&cmd[0])?;
    if a.keep {
        let exe = std::env::current_exe().context("current exe")?;
        let mut wrapped = vec![
            exe.to_string_lossy().into_owned(),
            "__keep".into(),
            "--".into(),
        ];
        wrapped.extend(cmd);
        cmd = wrapped;
    }
    let env: Vec<(String, String)> = std::env::var("PATH")
        .map(|p| vec![("PATH".to_string(), p)])
        .unwrap_or_default();
    let reply = request(ClientMsg::RunIn {
        session: a.session.clone(),
        create: a.create,
        place: a.place,
        cwd: a.cwd.map(|c| c.to_string_lossy().into_owned()),
        title: a.title,
        cmd,
        env,
    })?;
    let (session, pane, window, clients) = match reply {
        ServerMsg::Spawned {
            session,
            pane,
            window,
            clients,
        } => (session, pane, window, clients),
        ServerMsg::Error(e) => bail!("{e}"),
        other => bail!("unexpected reply: {other:?}"),
    };
    // Nobody is looking at the session: open a window on it, where the
    // new pane already has the focus.
    if clients == 0 && a.window {
        crate::launch_window(&["attach".into(), session.clone()])?;
    }
    if a.json {
        println!(
            "{}",
            json!({ "session": session, "pane": pane.0, "tab": window })
        );
    } else {
        println!("{}", pane.0);
    }
    Ok(())
}

const CLOSE_USAGE: &str = "usage: ply close-pane <pane id> [--session S] [--title T]";

pub fn close_pane(args: &[String]) -> Result<()> {
    let mut it = args.iter();
    let (mut pane, mut session, mut name) = (None, None, None);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--session" => session = Some(it.next().context(CLOSE_USAGE)?.clone()),
            // What `ply run --title` labelled it: `name` in `ls --json`.
            "--title" => name = Some(it.next().context(CLOSE_USAGE)?.clone()),
            id if pane.is_none() => {
                pane = Some(
                    id.trim_start_matches("pane#")
                        .parse::<u64>()
                        .ok()
                        .context(CLOSE_USAGE)?,
                )
            }
            _ => bail!("{CLOSE_USAGE}"),
        }
    }
    let pane = PaneId(pane.context(CLOSE_USAGE)?);
    match request(ClientMsg::ClosePaneById {
        pane,
        session,
        name,
    })? {
        ServerMsg::Ack => Ok(()),
        ServerMsg::Error(e) => bail!("{e}"),
        other => bail!("unexpected reply: {other:?}"),
    }
}

/// `ply daemon stop [--force]`: stop the plyd on this environment's socket
/// (XDG_RUNTIME_DIR, else HOME), the way SIGTERM does, so a script that
/// started one under a scratch HOME can end it without signalling pids.
/// Never starts a daemon, and never looks at any other socket.
pub fn daemon(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: ply daemon stop [--force]";
    let force = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["stop"] => false,
        ["stop", "--force"] => true,
        _ => bail!("{USAGE}"),
    };
    let path = client::daemon_socket_path();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let Ok(stream) = tokio::net::UnixStream::connect(&path).await else {
                eprintln!("plyd isn't running ({})", path.display());
                return Ok(());
            };
            // A different build swaps onto the installed plyd (or exits)
            // on our Hello; then ask the one that answers next.
            if let Ok((stream, ServerMsg::Hello(_))) = client::hello(stream).await {
                let (mut r, mut w) = stream.into_split();
                write_frame(&mut w, &ClientMsg::StopDaemon { force }).await?;
                match read_frame::<_, ServerMsg>(&mut r).await? {
                    ServerMsg::Ack => break,
                    ServerMsg::Error(e) => bail!("{e}"),
                    other => bail!("unexpected reply: {other:?}"),
                }
            }
            if tokio::time::Instant::now() > deadline {
                bail!("plyd at {} never answered", path.display());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        // Done when it has saved and taken its socket away.
        while tokio::net::UnixStream::connect(&path).await.is_ok() {
            if tokio::time::Instant::now() > deadline {
                bail!(
                    "plyd at {} agreed to stop but is still there",
                    path.display()
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        Ok(())
    })
}

static HUNG_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_hangup(_: libc::c_int) {
    HUNG_UP.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// `ply __keep -- <cmd>`: what `ply run --keep` runs in the pane. Starts
/// the command as the terminal's foreground job (so `ply ls` names it, and
/// ^C reaches it rather than us), waits for it, and then holds the pane
/// open on a "press any key" line so its last output can be read. If the
/// pane is being closed (SIGHUP) it just exits with the command.
pub fn keep(args: &[String]) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    let cmd = match args.first().map(String::as_str) {
        Some("--") => &args[1..],
        _ => args,
    };
    let Some(program) = cmd.first() else {
        bail!("usage: ply __keep -- <cmd> [args…]");
    };
    unsafe {
        // No SA_RESTART: a hangup while we wait for the key must end the
        // read, not resume it.
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_hangup as *const () as usize;
        libc::sigaction(libc::SIGHUP, &sa, std::ptr::null_mut());
        // We take the terminal back from the background once the job is
        // done; without this that tcsetpgrp would stop us.
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
    }
    let mut child = std::process::Command::new(program);
    child.args(&cmd[1..]);
    unsafe {
        child.pre_exec(|| {
            // Its own process group, and the terminal's foreground one,
            // the way a shell starts a job.
            libc::setpgid(0, 0);
            libc::tcsetpgrp(0, libc::getpid());
            libc::signal(libc::SIGTTOU, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut child = child
        .spawn()
        .with_context(|| format!("{program}: could not start"))?;
    let status = child.wait()?;
    unsafe { libc::tcsetpgrp(0, libc::getpgrp()) };
    let code = {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
    };
    if HUNG_UP.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(code);
    }
    let name = std::path::Path::new(program)
        .file_name()
        .map_or(program.as_str(), |n| n.to_str().unwrap_or(program));
    print!("\r\n\x1b[2m[{name} exited {code} — press any key to close]\x1b[0m");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    wait_for_key();
    Ok(code)
}

/// One keypress on stdin, unbuffered and unechoed. Returns early on a
/// hangup or an error.
fn wait_for_key() {
    unsafe {
        let mut saved: libc::termios = std::mem::zeroed();
        let tty = libc::tcgetattr(0, &mut saved) == 0;
        if tty {
            let mut raw = saved;
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            libc::tcsetattr(0, libc::TCSANOW, &raw);
        }
        let mut b = 0u8;
        libc::read(0, &mut b as *mut u8 as *mut libc::c_void, 1);
        if tty {
            libc::tcsetattr(0, libc::TCSANOW, &saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn run_flags_and_the_command_after_them() {
        let a = parse_run(&args(
            "work --split down --keep --title logs -- tail -f x.log",
        ))
        .unwrap();
        assert_eq!(a.session, "work");
        assert_eq!(a.place, RunPlace::Split(SplitDir::Horizontal));
        assert!(a.keep && !a.create && a.window);
        assert_eq!(a.title.as_deref(), Some("logs"));
        assert_eq!(a.cmd, ["tail", "-f", "x.log"]);
        // Without `--`, the first word after the session starts the
        // command, and the command's own flags stay its own.
        let a = parse_run(&args("work --new nvim +42 -R f.py")).unwrap();
        assert!(a.create);
        assert_eq!(a.cmd, ["nvim", "+42", "-R", "f.py"]);
        assert!(parse_run(&args("work --")).is_err(), "nothing to run");
        assert!(parse_run(&args("--tab -- ls")).is_err(), "no session");
        assert!(parse_run(&args("work --split left -- ls")).is_err());
    }
}
