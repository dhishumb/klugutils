// Scripting commands that talk to plyd without a window: `ply ls --json`,
// `ply run`, `ply close-pane`, `ply daemon stop`, `ply store`, and `ply __keep`, the wrapper `ply run
// --keep` puts around a command. Launchers (Pluck) drive these to start a
// long-running job in a pane the user picked, instead of typing into
// whatever pane happens to have focus.

use anyhow::{Context, Result, bail};
use ply_protocol::{
    ClientMsg, PaneId, RunPlace, RunSplit, Secret, ServerMsg, SessionInfo, SplitDir, StoreOp,
    StoreReply, StoreStatus,
};
use ply_protocol::{read_frame, write_frame};
use serde_json::json;
use std::time::Duration;

use crate::client;

/// The commands that take `--host`: a session's plain business, asked of
/// another computer's plyd through the same `ssh <host> ply __bridge` and
/// gate a remote window uses. Nothing here starts, stops, swaps, deletes
/// or unlocks a daemon there.
pub const HOST_COMMANDS: [&str; 6] = ["ls", "list", "send", "run", "rename", "close-pane"];

/// `--host <host>` (or `--host=<host>`) taken out of a command's words:
/// for `send` only among the flags before the session (the text after it
/// is the text), for the rest only before `--` (a command's own words).
pub fn take_host(cmd: &str, args: &[String]) -> Result<(Option<String>, Vec<String>)> {
    let mut host = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut it = args.iter();
    let mut set = |h: String| match host.replace(h) {
        Some(_) => bail!("ply {cmd}: --host given twice"),
        None => Ok(()),
    };
    while let Some(a) = it.next() {
        let flags_over = if cmd == "send" {
            !a.starts_with('-')
        } else {
            a == "--"
        };
        if flags_over {
            rest.push(a.clone());
            rest.extend(it.by_ref().cloned());
            break;
        }
        if a == "--host" {
            let h = it
                .next()
                .with_context(|| format!("ply {cmd}: --host needs a host"))?;
            set(h.clone())?;
        } else if let Some(h) = a.strip_prefix("--host=") {
            set(h.to_string())?;
        } else {
            rest.push(a.clone());
        }
    }
    Ok((host, rest))
}

/// `--host <name>`: a name from `[remote] hosts`, else an ssh destination.
pub fn ssh_to(name: &str) -> Result<client::Ssh> {
    let cfg = ply_config::load(&ply_config::default_path());
    let host = crate::remote::resolve(name, &cfg.remote).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(client::Ssh::new(host))
}

/// How long a request to a remote plyd may take once it is through the
/// gate: past it, the link or the host is gone.
const REMOTE_WITHIN: Duration = Duration::from_secs(30);

/// One ssh to another computer's plyd, through its gate, for a few
/// requests; closed (ssh stopped and reaped) when dropped. Never more
/// than the one try: a script asking is told at once what stopped it.
pub struct Remote {
    rt: tokio::runtime::Runtime,
    conn: Option<client::Conn>,
    label: String,
}

impl Remote {
    pub fn open(ssh: &client::Ssh) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("build runtime")?;
        let label = ssh.host.label.clone();
        match rt.block_on(client::ssh_hello(ssh)) {
            Ok((conn, _)) => Ok(Self {
                rt,
                conn: Some(conn),
                label,
            }),
            Err(client::Refused::Final(why) | client::Refused::Retry(why)) => {
                bail!("can't reach {label}: {why}")
            }
        }
    }

    pub fn ask(&mut self, msg: &ClientMsg) -> Result<ServerMsg> {
        let label = &self.label;
        let conn = self.conn.as_mut().context("connection closed")?;
        // The timer is made inside the runtime: it needs its clock.
        match self
            .rt
            .block_on(async { tokio::time::timeout(REMOTE_WITHIN, conn.ask(msg)).await })
        {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(e)) => bail!("{label}: the connection ended ({e})"),
            Err(_) => bail!("{label}: no answer within {} s", REMOTE_WITHIN.as_secs()),
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.rt.block_on(conn.close());
        }
    }
}

/// Where a command's requests go: this computer's plyd, a fresh
/// connection each, exactly as before `--host`; or one remote plyd over
/// one ssh.
pub enum Asker {
    Here,
    There(Box<Remote>),
}

impl Asker {
    pub fn new(host: Option<&client::Ssh>) -> Result<Self> {
        Ok(match host {
            None => Asker::Here,
            Some(ssh) => Asker::There(Box::new(Remote::open(ssh)?)),
        })
    }

    pub fn ask(&mut self, msg: ClientMsg) -> Result<ServerMsg> {
        match self {
            Asker::Here => request(msg),
            Asker::There(r) => r.ask(&msg),
        }
    }
}

/// The sessions of another computer's plyd (`ply ls --host`).
pub fn remote_sessions(ssh: &client::Ssh) -> Result<Vec<SessionInfo>> {
    match Remote::open(ssh)?.ask(&ClientMsg::ListSessions)? {
        ServerMsg::Sessions(list) => Ok(list),
        ServerMsg::Error(e) => bail!("daemon error: {e}"),
        other => bail!("unexpected reply: {other:?}"),
    }
}

/// One request to another computer's plyd: `ply send`, `ply rename`.
pub fn remote_request(ssh: &client::Ssh, msg: ClientMsg) -> Result<ServerMsg> {
    Remote::open(ssh)?.ask(&msg)
}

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

/// How long a window's `unlock` waits for plyd's answer, which waits on
/// the keychain's dialog: the installer's bound for the same read. Past
/// it the window stops waiting, and a dialog answered later still opens
/// the state (the window's band notices within a poll).
pub const UNLOCK_WITHIN: Duration = Duration::from_secs(120);

/// One request, one reply, from a plyd that is already running, within
/// `within`: connect only, never start one (a second daemon on the same
/// state is worse than no answer), and give up rather than hang.
pub fn request_existing(msg: ClientMsg, within: Duration) -> Result<ServerMsg> {
    request_existing_at(&client::daemon_socket_path(), msg, within)
}

fn request_existing_at(
    path: &std::path::Path,
    msg: ClientMsg,
    within: Duration,
) -> Result<ServerMsg> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    rt.block_on(async {
        let ask = async {
            let stream = tokio::net::UnixStream::connect(path)
                .await
                .with_context(|| format!("plyd isn't running at {}", path.display()))?;
            let (stream, reply) = client::hello(stream).await?;
            match reply {
                ServerMsg::Hello(_) => {}
                ServerMsg::Error(e) => bail!("plyd refused: {e}"),
                other => bail!("plyd answered {other:?}"),
            }
            let (mut r, mut w) = stream.into_split();
            write_frame(&mut w, &msg).await?;
            Ok(read_frame::<_, ServerMsg>(&mut r).await?)
        };
        match tokio::time::timeout(within, ask).await {
            Ok(r) => r,
            Err(_) => bail!("no answer within {} s", within.as_secs()),
        }
    })
}

/// The palette's `unlock`: `ply store unlock`, from a window. Blocks up to
/// `within`; call it off the UI thread.
pub fn unlock_within(within: Duration) -> Result<String> {
    match request_existing(ClientMsg::Store(StoreOp::Unlock), within) {
        Ok(ServerMsg::Store(StoreReply::Done(line))) => Ok(line),
        Ok(ServerMsg::Error(e)) => bail!("{e}"),
        Ok(other) => bail!("unexpected reply: {other:?}"),
        Err(e) if e.to_string().starts_with("no answer within") => bail!(
            "{e:#}; if a keychain or keyring prompt is up, answer it: the saved sessions open when it is allowed"
        ),
        Err(e) => Err(e),
    }
}

/// Whether a plyd already running says its saved sessions are locked;
/// `None` when there is none to ask (none is started for it) or it
/// doesn't answer within `within`.
pub fn locked_if_running(within: Duration) -> Option<bool> {
    match request_existing(ClientMsg::Store(StoreOp::Status), within) {
        Ok(ServerMsg::Store(StoreReply::Status(s))) => Some(s.state != "open"),
        _ => None,
    }
}

/// One line of `ply ls`: `*` for a session running in the daemon (vs
/// only saved on disk), its name, and the windows open on it in words.
/// With more than one, the session is sized to the smallest of them
/// (tmux's rule), which leaves empty space in the bigger ones; the line
/// says so, since nothing on screen does.
pub fn ls_line(s: &SessionInfo) -> String {
    let mark = if s.attached { "* " } else { "  " };
    let windows = match s.clients {
        0 => String::new(),
        1 => "  (1 window)".into(),
        n => format!(
            "  ({n} clients, sized to the smallest ({}×{}))",
            s.cols, s.rows
        ),
    };
    format!("{mark}{}{windows}", s.name)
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
                                "floating": p.floating,
                                "started": p.started,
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
                "focused_at": s.focused_at,
                "tabs": tabs,
            })
        })
        .collect();
    serde_json::Value::Array(sessions)
}

const RUN_USAGE: &str = "usage: ply run <session> [--tab [--tiling master|manual] [--tab-title T] | \
--split right|down|left|up [--size N%] [--at <pane id> [--at-title T]]] [--cwd DIR] [--title T] \
[--keep] [--new] [--no-window] [--json] [--host H] -- <cmd> [args…]";

/// `ply run`, parsed.
#[derive(Debug, PartialEq)]
struct RunArgs {
    session: String,
    place: RunPlace,
    /// As typed: made absolute here for this computer's plyd, and given
    /// as it is to another's.
    cwd: Option<String>,
    title: Option<String>,
    /// 3.23.0: the new tab's name (the tab bar's label, `name` of the
    /// tab in `ls --json`); a tab only. `--title` names the pane.
    tab_title: Option<String>,
    keep: bool,
    create: bool,
    window: bool,
    json: bool,
    cmd: Vec<String>,
}

fn parse_run(args: &[String]) -> Result<RunArgs> {
    let mut it = args.iter();
    let mut session = None;
    let (mut at, mut at_title) = (None, None);
    let (mut split, mut size, mut tiling) = (None, None, None);
    let mut out = RunArgs {
        session: String::new(),
        place: RunPlace::Tab { master: None },
        cwd: None,
        title: None,
        tab_title: None,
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
            "--tab" => split = None,
            // left / up put the new pane first: Pluck starts the program
            // a debugger attaches to, then adds the debugger to its left.
            "--split" => {
                let (dir, before) = match it.next().map(String::as_str) {
                    Some("right") => (SplitDir::Vertical, false),
                    Some("down") => (SplitDir::Horizontal, false),
                    Some("left") => (SplitDir::Vertical, true),
                    Some("up") => (SplitDir::Horizontal, true),
                    _ => bail!("--split takes right, down, left or up\n{RUN_USAGE}"),
                };
                split = Some(RunSplit {
                    dir,
                    before,
                    size: None,
                });
            }
            "--size" => {
                let n = it.next().context(RUN_USAGE)?;
                size = Some(
                    n.strip_suffix('%')
                        .unwrap_or(n)
                        .parse::<u8>()
                        .ok()
                        .filter(|p| (1..=99).contains(p))
                        .with_context(|| {
                            format!("--size takes a share from 1% to 99%, not {n}\n{RUN_USAGE}")
                        })?,
                );
            }
            // The new tab's tiling, whatever `[layout] tiling` says: a
            // manual tab keeps later splits where `--split` puts them.
            "--tiling" => {
                tiling = Some(match it.next().map(String::as_str) {
                    Some("master") => true,
                    Some("manual") => false,
                    _ => bail!("--tiling takes master or manual\n{RUN_USAGE}"),
                })
            }
            // Split beside this pane instead of the session's focused one;
            // `--at-title` is the label it must carry (`name` in `ls --json`).
            "--at" => {
                let id = it.next().context(RUN_USAGE)?;
                at = Some(
                    id.trim_start_matches("pane#")
                        .parse::<u64>()
                        .ok()
                        .with_context(|| format!("--at takes a pane id, not {id}\n{RUN_USAGE}"))?,
                );
            }
            "--at-title" => at_title = Some(it.next().context(RUN_USAGE)?.clone()),
            "--cwd" => out.cwd = Some(it.next().context(RUN_USAGE)?.clone()),
            "--title" => out.title = Some(it.next().context(RUN_USAGE)?.clone()),
            "--tab-title" => {
                let t = it.next().context(RUN_USAGE)?.trim().to_string();
                // `--` or a flag is a name left out, not a name.
                if t.is_empty() || t.starts_with("--") {
                    bail!("--tab-title takes a name\n{RUN_USAGE}");
                }
                out.tab_title = Some(t);
            }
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
    out.place = match (split, at) {
        (Some(mut split), at) => {
            if tiling.is_some() {
                bail!("--tiling is for a new tab, not --split\n{RUN_USAGE}");
            }
            if out.tab_title.is_some() {
                bail!("--tab-title is for a new tab, not --split\n{RUN_USAGE}");
            }
            split.size = size;
            match at {
                Some(pane) => RunPlace::SplitAt {
                    split,
                    pane: PaneId(pane),
                    name: at_title,
                },
                None if at_title.is_some() => bail!("--at-title needs --at\n{RUN_USAGE}"),
                None => RunPlace::Split(split),
            }
        }
        (None, Some(_)) => bail!("--at needs --split\n{RUN_USAGE}"),
        (None, None) if size.is_some() => bail!("--size needs --split\n{RUN_USAGE}"),
        (None, None) if at_title.is_some() => bail!("--at-title needs --at\n{RUN_USAGE}"),
        (None, None) => RunPlace::Tab { master: tiling },
    };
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
    let (host, args) = take_host("run", args)?;
    let a = parse_run(&args)?;
    match host {
        None => run_here(a),
        Some(name) => run_there(a, &ssh_to(&name)?, true),
    }
}

/// `ply run` on this computer's plyd.
fn run_here(a: RunArgs) -> Result<()> {
    let mut cmd = a.cmd.clone();
    cmd[0] = resolve_program(&cmd[0])?;
    let cwd = match &a.cwd {
        Some(dir) => Some(
            std::path::absolute(dir)
                .context("--cwd")?
                .to_string_lossy()
                .into_owned(),
        ),
        None => None,
    };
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
        place: a.place.clone(),
        cwd,
        title: a.title.clone(),
        cmd,
        env,
    })?;
    ran(a, reply, &mut Asker::Here, None)
}

/// `ply run --host`: the same request of another computer's plyd. What
/// `run` resolves on this computer is left to that one: a bare command
/// is found on its plyd's PATH (none of this computer's is sent), and
/// `--cwd` must be a full path there. `--keep`'s wrapper is this
/// computer's `ply`, so it is refused. `window`: open a remote window on
/// the session when none is on it, as a local `run` does.
fn run_there(a: RunArgs, ssh: &client::Ssh, window: bool) -> Result<()> {
    if a.keep {
        bail!(
            "ply run: --keep with --host is not available (its wrapper is this computer's ply); leave it out, or run `ply run --keep` on {}",
            ssh.host.label
        );
    }
    if let Some(dir) = &a.cwd
        && !dir.starts_with('/')
    {
        bail!("ply run: with --host, --cwd takes a full path on that computer, not {dir}");
    }
    let mut asker = Asker::new(Some(ssh))?;
    let reply = asker.ask(ClientMsg::RunIn {
        session: a.session.clone(),
        create: a.create,
        place: a.place.clone(),
        cwd: a.cwd.clone(),
        title: a.title.clone(),
        cmd: a.cmd.clone(),
        env: Vec::new(),
    })?;
    let opens = window.then_some(ssh.host.label.as_str());
    ran(a, reply, &mut asker, Some(opens))
}

/// What `ply run` does with plyd's answer: name the tab, open a window
/// when nobody is looking at the session, print the pane. `remote`:
/// `None` here; `Some(Some(host))` there, a window opened on that host
/// when one is wanted; `Some(None)` there, never a window (tests).
fn ran(
    a: RunArgs,
    reply: ServerMsg,
    asker: &mut Asker,
    remote: Option<Option<&str>>,
) -> Result<()> {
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
    // 3.23.0: the new tab named (Pluck's `debug: <name>` tabs). Through
    // the existing `RenameWindowIn`, so no protocol change; the pane is
    // already running, so a refusal is said and the run still succeeds.
    if let Some(name) = a.tab_title {
        match asker.ask(ClientMsg::RenameWindowIn {
            session: session.clone(),
            index: window as usize,
            name,
        }) {
            Ok(ServerMsg::Ack) => {}
            Ok(ServerMsg::Error(e)) => eprintln!("ply: the new tab was not named: {e}"),
            Ok(other) => eprintln!("ply: the new tab was not named: unexpected reply {other:?}"),
            Err(e) => eprintln!("ply: the new tab was not named: {e}"),
        }
    }
    // Nobody is looking at the session: open a window on it, where the
    // new pane already has the focus.
    if clients == 0 && a.window {
        match remote {
            None => crate::launch_window(&["attach".into(), session.clone()])?,
            Some(Some(host)) => crate::launch_window(&[
                "attach".into(),
                "--host".into(),
                host.into(),
                session.clone(),
            ])?,
            Some(None) => {}
        }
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

const CLOSE_USAGE: &str = "usage: ply close-pane <pane id> [--session S] [--title T] [--host H]";

pub fn close_pane(args: &[String]) -> Result<()> {
    let (host, args) = take_host("close-pane", args)?;
    let ssh = host.as_deref().map(ssh_to).transpose()?;
    close_pane_on(&args, ssh.as_ref())
}

fn close_pane_on(args: &[String], ssh: Option<&client::Ssh>) -> Result<()> {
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
    match Asker::new(ssh)?.ask(ClientMsg::ClosePaneById {
        pane,
        session,
        name,
    })? {
        ServerMsg::Ack => Ok(()),
        ServerMsg::Error(e) => bail!("{e}"),
        other => bail!("unexpected reply: {other:?}"),
    }
}

const FOCUS_USAGE: &str =
    "usage: ply focus-pane <pane id> [--session S] [--title T] [--no-window] [--json]";

/// `ply focus-pane`: go to a pane that is already running — its tab, the
/// focus, the window raised — rather than start the command again. The
/// same checks as `close-pane`; a mismatch changes nothing. Opens a window
/// when none is on the pane's session, as `ply run` does.
pub fn focus_pane(args: &[String]) -> Result<()> {
    let mut it = args.iter();
    let (mut pane, mut session, mut name) = (None, None, None);
    let (mut window, mut json) = (true, false);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--session" => session = Some(it.next().context(FOCUS_USAGE)?.clone()),
            "--title" => name = Some(it.next().context(FOCUS_USAGE)?.clone()),
            "--no-window" => window = false,
            "--json" => json = true,
            id if pane.is_none() && !id.starts_with('-') => {
                pane = Some(
                    id.trim_start_matches("pane#")
                        .parse::<u64>()
                        .ok()
                        .context(FOCUS_USAGE)?,
                )
            }
            _ => bail!("{FOCUS_USAGE}"),
        }
    }
    let pane = PaneId(pane.context(FOCUS_USAGE)?);
    let (session, window_ix, clients) = match request(ClientMsg::FocusPaneById {
        pane,
        session,
        name,
    })? {
        ServerMsg::Spawned {
            session,
            window,
            clients,
            ..
        } => (session, window, clients),
        ServerMsg::Error(e) => bail!("{e}"),
        other => bail!("unexpected reply: {other:?}"),
    };
    if clients == 0 && window {
        crate::launch_window(&["attach".into(), session.clone()])?;
    }
    if json {
        println!(
            "{}",
            json!({ "session": session, "pane": pane.0, "tab": window_ix })
        );
    }
    Ok(())
}

const INSPECT_USAGE: &str = "usage: ply inspect [<pane id>] [--session S]";

/// How long `ply inspect` waits for plyd, which itself waits up to 1.5 s
/// for the windows.
const INSPECT_WITHIN: Duration = Duration::from_secs(5);

/// The report behind `ply inspect` and the palette's `inspect`: from a
/// plyd already running (none is started for it), within a few seconds.
pub fn inspect_report(
    pane: Option<PaneId>,
    session: Option<String>,
) -> Result<ply_protocol::PaneStateReport> {
    match request_existing(ClientMsg::InspectPane { pane, session }, INSPECT_WITHIN)? {
        ServerMsg::PaneState(r) => Ok(r),
        ServerMsg::Error(e) => bail!("{e}"),
        other => bail!("unexpected reply: {other:?}"),
    }
}

/// `ply inspect [<pane id>] [--session S]`: print a pane's terminal state
/// from plyd and every window, differences flagged. Changes nothing, in
/// the pane or anywhere: run it from another tab or terminal while the
/// pane still shows the problem.
pub fn inspect(args: &[String]) -> Result<()> {
    let mut it = args.iter();
    let (mut pane, mut session) = (None, None);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--session" => session = Some(it.next().context(INSPECT_USAGE)?.clone()),
            id if pane.is_none() && !id.starts_with('-') => {
                pane = Some(PaneId(
                    id.trim_start_matches("pane#")
                        .parse::<u64>()
                        .ok()
                        .context(INSPECT_USAGE)?,
                ))
            }
            _ => bail!("{INSPECT_USAGE}"),
        }
    }
    let (text, _) = crate::inspect::format_report(&inspect_report(pane, session)?);
    print!("{text}");
    Ok(())
}

/// `ply daemon stop [--force]`: stop the plyd on this environment's socket
/// (XDG_RUNTIME_DIR, else HOME), the way SIGTERM does, so a script that
/// started one under a scratch HOME can end it without signalling pids.
/// Never starts a daemon, and never looks at any other socket.
const DAEMON_USAGE: &str =
    "usage: ply daemon stop [--force] | shells [--before <unix secs>] [--json]";

pub fn daemon(args: &[String]) -> Result<()> {
    let force = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["stop"] => false,
        ["stop", "--force"] => true,
        ["shells", ..] => return shells(&args[1..]),
        _ => bail!("{DAEMON_USAGE}"),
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

/// `ply daemon shells [--before <unix secs>] [--json]`: the panes whose
/// process (a shell, or what `ply run` started) is alive, with when it
/// started; with `--before`, only those that started before then, or
/// whose start isn't known. `klug migrate` leaves `~/.ply` as a symlink
/// for shells started before it, which may hold `~/.ply` paths, and asks
/// this, with the time of the migrate, before it removes the link.
///
/// Read-only, and never starts a daemon: with none running there are no
/// shells. Like every ply command it says `Hello` once; a daemon of
/// another build takes that as its cue to switch to the installed plyd.
fn shells(args: &[String]) -> Result<()> {
    let mut before: Option<u64> = None;
    let mut json_out = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--before" => {
                let v = it.next().context(DAEMON_USAGE)?;
                before = Some(
                    v.parse()
                        .map_err(|_| anyhow::anyhow!("--before takes Unix seconds, not {v:?}"))?,
                );
            }
            "--json" => json_out = true,
            _ => bail!("{DAEMON_USAGE}"),
        }
    }
    let path = client::daemon_socket_path();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    let list: Option<Vec<SessionInfo>> = rt.block_on(async {
        let Ok(stream) = tokio::net::UnixStream::connect(&path).await else {
            return Ok::<_, anyhow::Error>(None);
        };
        match client::hello(stream).await? {
            (stream, ServerMsg::Hello(_)) => {
                let (mut r, mut w) = stream.into_split();
                write_frame(&mut w, &ClientMsg::ListSessions).await?;
                match read_frame::<_, ServerMsg>(&mut r).await? {
                    ServerMsg::Sessions(list) => Ok(Some(list)),
                    ServerMsg::Error(e) => bail!("{e}"),
                    other => bail!("unexpected reply: {other:?}"),
                }
            }
            (_, ServerMsg::VersionMismatch { daemon, client }) => {
                bail!("plyd is {daemon} and this ply is {client}; ask again once it has switched")
            }
            (_, other) => bail!("plyd refused: {other:?}"),
        }
    })?;
    let running = list.is_some();
    let found = live_shells(&list.unwrap_or_default(), before);
    if json_out {
        let rows: Vec<serde_json::Value> = found
            .iter()
            .map(|(session, p)| {
                json!({
                    "session": session,
                    "pane": p.id.0,
                    "process": p.process,
                    "started": p.started,
                })
            })
            .collect();
        println!(
            "{}",
            json!({
                "running": running,
                "socket": path.display().to_string(),
                "before": before,
                "count": rows.len(),
                "shells": rows,
            })
        );
        return Ok(());
    }
    if !running {
        println!("plyd isn't running ({}): no shells", path.display());
        return Ok(());
    }
    for (session, p) in &found {
        let when = if p.started == 0 {
            "start unknown".to_string()
        } else {
            format!("started {}", p.started)
        };
        println!("{session}\tpane {}\t{}\t{when}", p.id.0, p.process);
    }
    match before {
        Some(t) => println!("{} shells started before {t}", found.len()),
        None => println!("{} shells", found.len()),
    }
    Ok(())
}

/// The panes of `list` with a process alive in them (sessions only on
/// disk have none, and neither has a pane whose program has exited) that
/// started before `before`, or whose start isn't known: an unknown age
/// might be an old one.
fn live_shells(
    list: &[SessionInfo],
    before: Option<u64>,
) -> Vec<(String, ply_protocol::PaneSummary)> {
    list.iter()
        .filter(|s| s.attached)
        .flat_map(|s| s.panes.iter().map(move |p| (s.name.clone(), p.clone())))
        .filter(|(_, p)| p.started != 0 || !p.process.is_empty())
        .filter(|(_, p)| before.is_none_or(|t| p.started == 0 || p.started < t))
        .collect()
}

const STORE_USAGE: &str = "usage: ply store status [--json] | unlock | seal | export <file> \
| import <file> [--replace] | recover";

fn store_request(op: StoreOp) -> Result<StoreReply> {
    match request(ClientMsg::Store(op))? {
        ServerMsg::Store(r) => Ok(r),
        ServerMsg::Error(e) => bail!("{e}"),
        other => bail!("unexpected reply: {other:?}"),
    }
}

fn store_done(op: StoreOp) -> Result<()> {
    match store_request(op)? {
        StoreReply::Done(line) => {
            println!("{line}");
            Ok(())
        }
        other => bail!("unexpected reply: {other:?}"),
    }
}

pub fn store_status() -> Result<StoreStatus> {
    match store_request(StoreOp::Status)? {
        StoreReply::Status(s) => Ok(s),
        other => bail!("unexpected reply: {other:?}"),
    }
}

/// `ply checkpoint`'s copy of the state, made by the daemon.
pub fn store_snapshot(path: &std::path::Path) -> Result<()> {
    let path = std::path::absolute(path)?;
    match store_request(StoreOp::Snapshot {
        path: path.to_string_lossy().into_owned(),
    })? {
        StoreReply::Done(_) => Ok(()),
        other => bail!("unexpected reply: {other:?}"),
    }
}

/// `ply store …`: the encrypted state and its key. Every verb is carried
/// out by the daemon, the one process that holds the key; secrets go to
/// it over the owner-only socket, never through argv or the environment.
pub fn store(args: &[String]) -> Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["status"] => {
            let s = store_status()?;
            match &s.reason {
                None => println!("state: open, {} sessions ({})", s.sessions, s.db),
                Some(why) => println!("state: locked: {why}"),
            }
            println!("key: {}, account {}", s.keystore, s.account);
            match (s.recovery.as_str(), &s.sealed_to) {
                ("sealed", Some(r)) => println!("recovery: sealed to {r}"),
                ("stale", Some(r)) => println!("recovery: stale, sealed to {r} (ply store seal)"),
                ("stale", None) => println!("recovery: stale (ply store seal)"),
                _ => println!("recovery: none"),
            }
            Ok(())
        }
        ["status", "--json"] => {
            let s = store_status()?;
            println!(
                "{}",
                json!({
                    "state": s.state,
                    "reason": s.reason,
                    "db": s.db,
                    "keystore": s.keystore,
                    "account": s.account,
                    "sessions": s.sessions,
                    "recovery": s.recovery,
                    "recipient": s.recipient,
                    "sealed_to": s.sealed_to,
                    "blob": s.blob,
                })
            );
            Ok(())
        }
        ["unlock"] => store_done(StoreOp::Unlock),
        ["seal"] => store_done(StoreOp::Seal),
        ["export", file] => {
            let path = std::path::absolute(file)?;
            let pass = read_secret("passphrase for the export (12+ characters): ")?;
            if pass.chars().count() < 12 {
                bail!("the passphrase must be at least 12 characters");
            }
            if is_tty() && read_secret("again: ")? != pass {
                bail!("the passphrases don't match");
            }
            store_done(StoreOp::Export {
                path: path.to_string_lossy().into_owned(),
                passphrase: Secret(pass.into_bytes()),
            })
        }
        ["import", file] | ["import", file, "--replace"] | ["import", "--replace", file] => {
            let path = std::path::absolute(file)?;
            if !path.is_file() {
                bail!("{} doesn't exist", path.display());
            }
            let pass = read_secret("passphrase of the export: ")?;
            store_done(StoreOp::Import {
                path: path.to_string_lossy().into_owned(),
                passphrase: Secret(pass.into_bytes()),
                replace: words.contains(&"--replace"),
            })
        }
        ["recover"] => {
            let status = store_status()?;
            if status.state == "open" {
                println!("the state is already open; nothing to recover");
                return Ok(());
            }
            let Some(blob) = status.blob else {
                bail!(
                    "there is no db-key.age beside {}; nothing to recover from",
                    status.db
                );
            };
            let sealed = std::fs::read(&blob).with_context(|| format!("read {blob}"))?;
            let secret = read_secret("recovery key (AGE-SECRET-KEY-…): ")?;
            let identity: age::x25519::Identity = secret
                .trim()
                .parse()
                .map_err(|_| anyhow::anyhow!("that isn't an age secret key (AGE-SECRET-KEY-…)"))?;
            let key = age::decrypt(&identity, &sealed)
                .map_err(|_| anyhow::anyhow!("that recovery key doesn't open {blob}"))?;
            store_done(StoreOp::Recover { key: Secret(key) })
        }
        _ => bail!("{STORE_USAGE}"),
    }
}

fn is_tty() -> bool {
    unsafe { libc::isatty(0) == 1 }
}

/// One line: typed on the terminal with echo off, or the first line of
/// stdin when it isn't one (so a launcher can pipe it in).
fn read_secret(prompt: &str) -> Result<String> {
    let mut line = String::new();
    if is_tty() {
        eprint!("{prompt}");
        unsafe {
            let mut saved: libc::termios = std::mem::zeroed();
            libc::tcgetattr(0, &mut saved);
            let mut quiet = saved;
            quiet.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &quiet);
            let read = std::io::stdin().read_line(&mut line);
            libc::tcsetattr(0, libc::TCSANOW, &saved);
            eprintln!();
            read?;
        }
    } else {
        std::io::stdin().read_line(&mut line)?;
    }
    let line = line.trim_end_matches(['\r', '\n']).to_string();
    if line.is_empty() {
        bail!("nothing was entered");
    }
    Ok(line)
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

    fn strs(s: &[&str]) -> Vec<String> {
        s.iter().map(|w| w.to_string()).collect()
    }

    /// `--host` is taken from a command's flags, never from its own words:
    /// `send`'s text, or what follows `--`.
    #[test]
    fn host_is_taken_from_the_flags_only() {
        let take = |cmd: &str, a: &[&str]| take_host(cmd, &strs(a));
        assert_eq!(
            take("ls", &["--json", "--host", "mini"]).unwrap(),
            (Some("mini".into()), strs(&["--json"]))
        );
        assert_eq!(
            take("send", &["-n", "--host=mini", "main", "--host", "x"]).unwrap(),
            (Some("mini".into()), strs(&["-n", "main", "--host", "x"]))
        );
        assert_eq!(
            take(
                "run",
                &["main", "--host", "mini", "--", "ssh", "--host", "x"]
            )
            .unwrap(),
            (
                Some("mini".into()),
                strs(&["main", "--", "ssh", "--host", "x"])
            )
        );
        assert_eq!(
            take("rename", &["a", "b"]).unwrap(),
            (None, strs(&["a", "b"]))
        );
        let e = take("rename", &["a", "b", "--host"]).unwrap_err();
        assert_eq!(e.to_string(), "ply rename: --host needs a host");
        let e = take("ls", &["--host", "a", "--host=b"]).unwrap_err();
        assert_eq!(e.to_string(), "ply ls: --host given twice");
    }

    /// A scratch dir for a stand-in ssh, removed on drop.
    struct At(std::path::PathBuf);

    impl Drop for At {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl At {
        fn new(tag: &str) -> Self {
            let dir = std::path::PathBuf::from(format!("/tmp/p{:x}g{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn runs(&self) -> usize {
            std::fs::read_to_string(self.0.join("count"))
                .map(|s| s.lines().count())
                .unwrap_or(0)
        }
    }

    /// `ply <args…>`, this build's, as a script runs it: its ssh is the
    /// stand-in in `at` (first on PATH), and everything it could touch
    /// of this computer — home, ply's folder, runtime dir, config — is a
    /// scratch dir. Its exit status and stdout, and its stderr.
    fn ply_here(at: &At, args: &[&str]) -> (bool, String, String) {
        let home = at.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let path = format!("{}:/usr/bin:/bin", at.0.display());
        let out = std::process::Command::new(crate::scratch::workspace_bin("ply"))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", &home)
            .env("KLUG_HOME", home.join(".klugutils"))
            .env("XDG_RUNTIME_DIR", &home)
            .env("PLY_STATE_DIR", &home)
            .env("PLY_CONFIG", home.join("config.toml"))
            .env("ZDOTDIR", &home)
            .env("PLY_NO_FOCUS", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// `--host` on the plain commands, end to end: this build's `ply`
    /// with a stand-in ssh first on PATH, which runs this build's own
    /// `ply __bridge` against a scratch plyd. `run` starts a pane there,
    /// `ls` lists it, `send` types into it, `rename` renames its session
    /// and `close-pane` closes it — one ssh each, none left running, the
    /// daemon the same one throughout. No window is opened (`--no-window`),
    /// and this computer's plyd is never asked.
    #[test]
    fn the_plain_commands_reach_another_computers_plyd() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut d = rt.block_on(crate::scratch::Daemon::start("ch"));
        let at = At::new("ci");
        let ssh = crate::scratch::fake_ssh(&at.0, &d.dir);
        let ok = |args: &[&str]| {
            let (ok, out, err) = ply_here(&at, args);
            assert!(ok, "ply {args:?}: {err}");
            out
        };

        // run: a new session there, a pane running a command there.
        let pane = ok(&[
            "run",
            "work",
            "--new",
            "--no-window",
            "--host",
            "box",
            "--",
            "/bin/sh",
            "-c",
            "sleep 60",
        ]);
        let pane = pane.trim().to_string();
        assert!(pane.parse::<u64>().is_ok(), "{pane:?}");
        assert_eq!(at.runs(), 1);
        // The ssh it ran: the destination as given, then the bridge.
        let argv = std::fs::read_to_string(at.0.join("argv")).unwrap();
        assert!(argv.ends_with("box\nply\n__bridge\n"), "{argv}");

        // ls, as here.
        assert_eq!(ok(&["ls", "--host", "box"]), "* work\n");
        let json: serde_json::Value =
            serde_json::from_str(&ok(&["ls", "--json", "--host=box"])).unwrap();
        assert_eq!(json[0]["name"], "work");
        assert_eq!(json[0]["tabs"][0]["panes"][0]["id"].to_string(), pane);

        // send, then rename.
        ok(&["send", "--host", "box", "work", "true"]);
        assert_eq!(
            ok(&["rename", "--host", "box", "work", "job"]),
            "renamed work -> job\n"
        );
        assert_eq!(ok(&["ls", "--host", "box"]), "* job\n");

        // close-pane, by the id `run` printed: its only pane, so the
        // session ends with it.
        ok(&["close-pane", &pane, "--session", "job", "--host", "box"]);
        let t0 = std::time::Instant::now();
        while ok(&["ls", "--host", "box"]).contains("* job") {
            assert!(t0.elapsed().as_secs() < 10, "the pane never closed");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        // A command that doesn't take --host says so, and runs no ssh.
        let runs = at.runs();
        let (ok_delete, _, err) = ply_here(&at, &["delete", "job", "--host", "box"]);
        assert!(!ok_delete);
        assert!(
            err.contains("--host is for attach, ls, send, run, rename and close-pane"),
            "{err}"
        );
        assert_eq!(at.runs(), runs);

        // --cwd must be a path there; --keep is this computer's.
        let rel = parse_run(&strs(&["job", "--cwd", "src", "--", "true"])).unwrap();
        let e = run_there(rel, &ssh, false).unwrap_err().to_string();
        assert!(
            e.contains("--cwd takes a full path on that computer"),
            "{e}"
        );
        let keep = parse_run(&strs(&["job", "--keep", "--", "true"])).unwrap();
        let e = run_there(keep, &ssh, false).unwrap_err().to_string();
        assert!(e.contains("--keep with --host is not available"), "{e}");

        // No plyd there: said at once, after one ssh.
        let before = at.runs();
        std::fs::write(at.0.join("away"), "").unwrap();
        let (ok_ls, _, err) = ply_here(&at, &["ls", "--host", "box"]);
        assert!(!ok_ls);
        assert!(
            err.contains("can't reach box: no plyd running on "),
            "{err}"
        );
        assert_eq!(at.runs(), before + 1);

        assert!(d.alive(), "{}", d.log());
        // Every ssh ended with its command.
        let pid: i32 = std::fs::read_to_string(at.0.join("ssh.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "ssh left behind");
        // Nothing of this computer's was started: no plyd socket in the
        // scratch runtime dir the commands were given.
        assert!(
            !at.0.join("home/ply/sock").exists(),
            "a plyd was started here"
        );
    }

    /// A stand-in plyd on `sock`: says hello, reads one request, and
    /// answers it with `reply` (or never, with `None`).
    fn fake_daemon(
        sock: &std::path::Path,
        reply: Option<ServerMsg>,
    ) -> std::thread::JoinHandle<()> {
        let listener = std::os::unix::net::UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                listener.set_nonblocking(true).unwrap();
                let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                let (s, _) = listener.accept().await.unwrap();
                let (mut r, mut w) = s.into_split();
                let _ = read_frame::<_, ClientMsg>(&mut r).await.unwrap();
                write_frame(
                    &mut w,
                    &ServerMsg::Hello(ply_protocol::Hello {
                        version: env!("CARGO_PKG_VERSION").into(),
                        protocol_version: ply_protocol::PROTOCOL_VERSION,
                    }),
                )
                .await
                .unwrap();
                let asked = read_frame::<_, ClientMsg>(&mut r).await.unwrap();
                assert!(
                    matches!(asked, ClientMsg::Store(StoreOp::Unlock)),
                    "{asked:?}"
                );
                match reply {
                    Some(m) => write_frame(&mut w, &m).await.unwrap(),
                    // A keychain dialog nobody answers: hold the line.
                    None => tokio::time::sleep(Duration::from_secs(5)).await,
                }
            });
        })
    }

    /// A window's `unlock` talks only to a plyd already running (none is
    /// started for it), and never waits past its bound, whatever the
    /// daemon is waiting on.
    #[test]
    fn a_windows_unlock_is_bounded_and_never_starts_a_daemon() {
        let dir = std::path::PathBuf::from(format!("/tmp/p{:x}ul", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("sock");
        let unlock = || ClientMsg::Store(StoreOp::Unlock);

        let e = request_existing_at(&sock, unlock(), Duration::from_secs(5)).unwrap_err();
        assert!(format!("{e:#}").contains("isn't running"), "{e:#}");
        assert!(!sock.exists(), "something started a daemon");

        let t = fake_daemon(
            &sock,
            Some(ServerMsg::Store(StoreReply::Done(
                "open, 2 sessions".into(),
            ))),
        );
        match request_existing_at(&sock, unlock(), Duration::from_secs(5)).unwrap() {
            ServerMsg::Store(StoreReply::Done(line)) => assert_eq!(line, "open, 2 sessions"),
            other => panic!("{other:?}"),
        }
        t.join().unwrap();
        std::fs::remove_file(&sock).unwrap();

        let _t = fake_daemon(&sock, None);
        let started = std::time::Instant::now();
        let e = request_existing_at(&sock, unlock(), Duration::from_millis(300)).unwrap_err();
        assert!(e.to_string().starts_with("no answer within"), "{e:#}");
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ls_names_the_smallest_window_only_when_there_are_several() {
        let session = |clients, attached| SessionInfo {
            name: "work".into(),
            pane_count: 1,
            attached,
            panes: Vec::new(),
            windows: Vec::new(),
            clients,
            last_used: 0,
            cols: 120,
            rows: 40,
            focused_at: 0,
        };
        assert_eq!(ls_line(&session(0, false)), "  work");
        assert_eq!(ls_line(&session(0, true)), "* work");
        assert_eq!(ls_line(&session(1, true)), "* work  (1 window)");
        assert_eq!(
            ls_line(&session(2, true)),
            "* work  (2 clients, sized to the smallest (120×40))"
        );
        assert_eq!(
            ls_line(&session(3, true)),
            "* work  (3 clients, sized to the smallest (120×40))"
        );
    }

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
        assert_eq!(
            a.place,
            RunPlace::Split(RunSplit::new(SplitDir::Horizontal))
        );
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
        assert!(parse_run(&args("work --split sideways -- ls")).is_err());
    }

    #[test]
    fn run_split_left_or_up_at_a_size() {
        // Pluck's debug tab: Kludge to the left of the app's output, 65%.
        let a = parse_run(&args(
            "debug --split left --size 65% --at 7 --title kludge -- kludge",
        ))
        .unwrap();
        assert_eq!(
            a.place,
            RunPlace::SplitAt {
                split: RunSplit {
                    dir: SplitDir::Vertical,
                    before: true,
                    size: Some(65),
                },
                pane: PaneId(7),
                name: None,
            }
        );
        let a = parse_run(&args("work --size 30 --split up -- ls")).unwrap();
        assert_eq!(
            a.place,
            RunPlace::Split(RunSplit {
                dir: SplitDir::Horizontal,
                before: true,
                size: Some(30),
            })
        );
        for bad in ["0%", "100", "-5", "half", "65.5%"] {
            let line = format!("work --split up --size {bad} -- ls");
            assert!(parse_run(&args(&line)).is_err(), "{bad}");
        }
        assert!(
            parse_run(&args("work --size 50% -- ls")).is_err(),
            "no --split"
        );
        assert!(parse_run(&args("work --tab --size 50% -- ls")).is_err());
    }

    #[test]
    fn run_tab_title_names_a_new_tab_only() {
        let a = parse_run(&args(
            "debug --new --tab --tab-title shop --title p -- issei",
        ))
        .unwrap();
        assert_eq!(a.tab_title.as_deref(), Some("shop"));
        assert_eq!(
            a.title.as_deref(),
            Some("p"),
            "--title still names the pane"
        );
        let a = parse_run(&args("debug --tab-title shop -- issei")).unwrap();
        assert_eq!(
            a.place,
            RunPlace::Tab { master: None },
            "a tab is the default"
        );
        assert!(
            parse_run(&args("debug --split left --tab-title shop -- k")).is_err(),
            "a split goes into a tab that has its name"
        );
        assert!(parse_run(&args("debug --tab --tab-title -- issei")).is_err());
        assert!(parse_run(&args("debug --tab --tab-title")).is_err());
    }

    #[test]
    fn run_tab_tiling() {
        let a = parse_run(&args("debug --new --tab --tiling manual -- issei")).unwrap();
        assert_eq!(
            a.place,
            RunPlace::Tab {
                master: Some(false)
            }
        );
        let a = parse_run(&args("debug --tiling master -- issei")).unwrap();
        assert_eq!(a.place, RunPlace::Tab { master: Some(true) });
        assert_eq!(
            parse_run(&args("debug -- issei")).unwrap().place,
            RunPlace::Tab { master: None }
        );
        assert!(parse_run(&args("w --tiling manual --split right -- ls")).is_err());
        assert!(parse_run(&args("w --tiling grid -- ls")).is_err());
    }

    #[test]
    fn ls_json_says_which_panes_float() {
        let pane = |id, floating| ply_protocol::PaneSummary {
            id: PaneId(id),
            title: String::new(),
            index: id as u32,
            cwd: String::new(),
            process: String::new(),
            idle: false,
            focused: false,
            name: String::new(),
            floating,
            started: 0,
        };
        let panes = vec![pane(1, false), pane(2, true)];
        let list = [SessionInfo {
            name: "work".into(),
            pane_count: 2,
            attached: true,
            panes: panes.clone(),
            windows: vec![ply_protocol::WindowSummary {
                index: 0,
                name: "1".into(),
                active: true,
                panes,
            }],
            clients: 0,
            last_used: 0,
            cols: 0,
            rows: 0,
            focused_at: 0,
        }];
        let v = ls_json(&list);
        let floats: Vec<_> = v[0]["tabs"][0]["panes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].as_u64().unwrap(), p["floating"].as_bool().unwrap()))
            .collect();
        assert_eq!(floats, [(1, false), (2, true)]);
        assert_eq!(v[0]["tabs"][0]["panes"][0]["started"], 0);
    }

    #[test]
    fn shells_before_a_time_are_the_older_live_ones() {
        let pane = |id, process: &str, started| ply_protocol::PaneSummary {
            id: PaneId(id),
            title: String::new(),
            index: id as u32,
            cwd: String::new(),
            process: process.into(),
            idle: true,
            focused: false,
            name: String::new(),
            floating: false,
            started,
        };
        let session = |name: &str, attached, panes: Vec<ply_protocol::PaneSummary>| SessionInfo {
            name: name.into(),
            pane_count: panes.len() as u32,
            attached,
            panes,
            windows: Vec::new(),
            clients: 0,
            last_used: 0,
            cols: 0,
            rows: 0,
            focused_at: 0,
        };
        let list = [
            session(
                "work",
                true,
                vec![
                    pane(1, "zsh", 100), // before the migrate
                    pane(2, "zsh", 200), // after it
                    pane(3, "zsh", 0),   // alive, age unknown: counts
                    pane(4, "", 0),      // its program has exited
                ],
            ),
            // Only on disk: no process, whatever the layout says.
            session("saved", false, vec![pane(9, "zsh", 50)]),
        ];
        let ids = |before| -> Vec<u64> {
            live_shells(&list, before)
                .iter()
                .map(|(_, p)| p.id.0)
                .collect()
        };
        assert_eq!(ids(None), [1, 2, 3]);
        assert_eq!(ids(Some(150)), [1, 3]);
        assert_eq!(ids(Some(100)), [3]);
        assert_eq!(live_shells(&list, Some(150))[0].0, "work");
    }

    #[test]
    fn run_at_names_the_pane_to_split_beside() {
        let a = parse_run(&args(
            "work --split right --at pane#7 --at-title build -- ls",
        ))
        .unwrap();
        assert_eq!(
            a.place,
            RunPlace::SplitAt {
                split: RunSplit::new(SplitDir::Vertical),
                pane: PaneId(7),
                name: Some("build".into()),
            }
        );
        // Order doesn't matter, and the label is optional.
        let a = parse_run(&args("work --at 7 --split down -- ls")).unwrap();
        assert_eq!(
            a.place,
            RunPlace::SplitAt {
                split: RunSplit::new(SplitDir::Horizontal),
                pane: PaneId(7),
                name: None,
            }
        );
        assert!(parse_run(&args("work --at 7 -- ls")).is_err(), "no --split");
        assert!(parse_run(&args("work --tab --at 7 -- ls")).is_err());
        assert!(parse_run(&args("work --split down --at x -- ls")).is_err());
        assert!(parse_run(&args("work --split down --at-title b -- ls")).is_err());
    }
}
