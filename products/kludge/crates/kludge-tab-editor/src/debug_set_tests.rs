//! Debug sets (8.0, `docs/plans/debug-sets.md`) through the tab: real
//! sessions against Python fake debuggers listening on 127.0.0.1 (the
//! test's own listeners, as `python -m debugpy --listen` would be; each
//! test prints `skipped: no python3` without one), driven by a control
//! port the test writes to. The tests wait on what the editor shows,
//! never on the clock (60 s is a hang catcher only); the set's retry
//! clock is injected (`DebugSetState::clock`).
use super::*;
use debug_set::{AppAdapter, DebugAppArg, DebugSetOpen, Link};
use std::io::{BufRead, BufReader, Write as _};
use std::time::{Duration, Instant};

/// A program listening for a debugger: DAP on one port, commands on
/// another (`stop <path> <line>` sends `stopped`, the stack's top frame
/// at that line; `drop` closes the connection and stops listening;
/// `listen` listens again on the same port; `refuse on|off` answers
/// `attach` as debugpy does when another client holds it), both written to argv[1] as
/// `<dap> <ctl>` once bound. A `disconnect` closes the connection and
/// keeps listening - the program runs on.
const FAKE_LISTENER: &str = r#"
import json, socket, sys, threading, os

lock = threading.Lock()
state = {"conn": None, "frame": ("", 1), "seq": 0, "lsock": None, "port": 0}

def listen(port, poll=True):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind(("127.0.0.1", port))
    s.listen(4)
    if poll:
        # `accept` wakes up to see a `drop` (a close does not wake it).
        s.settimeout(0.05)
    return s

def send(conn, msg):
    with lock:
        state["seq"] += 1
        msg["seq"] = state["seq"]
        body = json.dumps(msg).encode()
        try:
            conn.sendall(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        except OSError:
            pass

def respond(conn, req, body=None):
    send(conn, {"type": "response", "request_seq": req["seq"], "success": True,
                "command": req["command"], "body": body if body is not None else {}})

def event(conn, name, body=None):
    send(conn, {"type": "event", "event": name, "body": body if body is not None else {}})

def read(f):
    length = None
    while True:
        line = f.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1])
    if length is None:
        return None
    return json.loads(f.read(length))

def serve(conn):
    f = conn.makefile("rb")
    while True:
        try:
            req = read(f)
        except (OSError, ValueError):
            req = None
        if req is None or req.get("type") != "request":
            break
        cmd = req.get("command")
        if cmd == "initialize":
            respond(conn, req, {"supportsConfigurationDoneRequest": True})
        elif cmd == "attach" and state.get("refuse"):
            send(conn, {"type": "response", "request_seq": req["seq"], "success": False,
                        "command": "attach", "message": "Server[pid=1] is already being debugged."})
        elif cmd == "attach":
            respond(conn, req)
            event(conn, "initialized")
        elif cmd == "setBreakpoints":
            bps = (req.get("arguments") or {}).get("breakpoints") or []
            respond(conn, req, {"breakpoints": [{"verified": True, "line": b["line"]} for b in bps]})
        elif cmd == "threads":
            respond(conn, req, {"threads": [{"id": 1, "name": "main"}]})
        elif cmd == "stackTrace":
            path, line = state["frame"]
            respond(conn, req, {"stackFrames": [{"id": 7, "name": "main", "line": line,
                                                 "column": 1, "source": {"path": path}}],
                                "totalFrames": 1})
        elif cmd == "scopes":
            respond(conn, req, {"scopes": []})
        elif cmd == "continue":
            respond(conn, req, {"allThreadsContinued": True})
            event(conn, "continued", {"threadId": 1})
        elif cmd == "disconnect":
            respond(conn, req)
            break
        else:
            respond(conn, req)
    with lock:
        if state["conn"] is conn:
            state["conn"] = None
    try:
        conn.close()
    except OSError:
        pass

def dap_loop():
    while True:
        lsock = state["lsock"]
        if lsock is None:
            threading.Event().wait(0.01)
            continue
        try:
            conn, _ = lsock.accept()
        except OSError:
            continue
        conn.settimeout(None)
        with lock:
            state["conn"] = conn
        serve(conn)

def ctl(c):
    f = c.makefile("rb")
    for line in f:
        words = line.decode().split()
        if not words:
            continue
        if words[0] == "stop":
            state["frame"] = (words[1], int(words[2]))
            conn = state["conn"]
            if conn is not None:
                event(conn, "stopped", {"reason": "breakpoint", "threadId": 1})
        elif words[0] == "drop":
            lsock, state["lsock"] = state["lsock"], None
            lsock.close()
            conn = state["conn"]
            if conn is not None:
                try:
                    conn.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
        elif words[0] == "listen":
            state["lsock"] = listen(state["port"])
        elif words[0] == "refuse":
            state["refuse"] = words[1] == "on"
        c.sendall(b"ok\n")

state["lsock"] = listen(0)
state["port"] = state["lsock"].getsockname()[1]
cs = listen(0, False)
tmp = sys.argv[1] + ".tmp"
with open(tmp, "w") as out:
    out.write("%d %d" % (state["port"], cs.getsockname()[1]))
os.rename(tmp, sys.argv[1])
threading.Thread(target=dap_loop, daemon=True).start()
while True:
    c, _ = cs.accept()
    threading.Thread(target=ctl, args=(c,), daemon=True).start()
"#;

fn have_python() -> bool {
    std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
}

/// One fake listener process.
struct Fake {
    child: std::process::Child,
    port: u16,
    ctl: std::net::TcpStream,
}

impl Fake {
    fn start(dir: &Path, name: &str) -> Self {
        let script = dir.join("fake_listener.py");
        if !script.exists() {
            fs::write(&script, FAKE_LISTENER).unwrap();
        }
        let ports = dir.join(format!("{name}.ports"));
        let child = std::process::Command::new("python3")
            .arg(&script)
            .arg(&ports)
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        let text = loop {
            if let Ok(t) = fs::read_to_string(&ports) {
                break t;
            }
            assert!(Instant::now() < deadline, "the fake never listened");
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut words = text.split_whitespace().map(|w| w.parse::<u16>().unwrap());
        let (port, ctl) = (words.next().unwrap(), words.next().unwrap());
        let ctl = std::net::TcpStream::connect(("127.0.0.1", ctl)).unwrap();
        ctl.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        Self { child, port, ctl }
    }

    /// Send a command and wait for its `ok`.
    fn cmd(&mut self, line: &str) {
        self.ctl.write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut ok = String::new();
        BufReader::new(&self.ctl).read_line(&mut ok).unwrap();
        assert_eq!(ok.trim(), "ok", "{line}");
    }

    fn alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct Fx {
    pub(crate) tab: EditorTab,
    pub(crate) kv: Arc<kludge_storage::SqliteStore>,
    pub(crate) dir: PathBuf,
    pub(crate) rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if self.tab.debug_set.is_some() {
            self.tab.debug_set_close();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// An editor with a debugger (trace in memory) over a temp dir holding
/// `api/app.py`, `web/app.py`, `worker/app.py` and `other.py`.
pub(crate) fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-dset-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    for app in ["api", "web", "worker"] {
        fs::create_dir_all(dir.join(app)).unwrap();
        fs::write(dir.join(app).join("app.py"), "a = 1\nb = 2\nc = 3\nd = 4\n").unwrap();
    }
    fs::write(dir.join("other.py"), "x = 1\n").unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let tab = tab_over(&rt, kv.clone(), &dir);
    Fx { tab, kv, dir, rt }
}

pub(crate) fn tab_over(
    rt: &tokio::runtime::Runtime,
    kv: Arc<kludge_storage::SqliteStore>,
    dir: &Path,
) -> EditorTab {
    tab_sharing(rt, kv, dir, kludge_buffer::new_shared_docs())
}

/// [`tab_over`] with `docs` as its shared document text (two sessions of
/// one server share it).
pub(crate) fn tab_sharing(
    rt: &tokio::runtime::Runtime,
    kv: Arc<kludge_storage::SqliteStore>,
    dir: &Path,
    docs: SharedDocs,
) -> EditorTab {
    let dap = Arc::new(DapManager::new(
        rt.handle().clone(),
        kludge_dap::DebugConfig::parse("trace = false").unwrap(),
    ));
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv,
        Some(dap),
        SessionCtx::new(dir.to_path_buf(), "sh".into()),
        docs,
    );
    tab.registers = Registers::in_memory();
    tab
}

pub(crate) fn arg(dir: &Path, app: &str, port: u16) -> DebugAppArg {
    DebugAppArg {
        app: app.into(),
        root: dir.join(app).display().to_string(),
        port,
        adapter: AppAdapter::Debugpy,
        entry: None,
        native: None,
    }
}

pub(crate) fn open_set(tab: &mut EditorTab, name: &str, apps: Vec<DebugAppArg>) {
    let open = DebugSetOpen {
        name: name.into(),
        apps,
    };
    let target = format!(
        "{}{}",
        kludge_tab_api::TARGET_DEBUG_SET,
        serde_json::to_string(&open).unwrap()
    );
    tab.open_target(&target);
    assert!(tab.debug_set.is_some(), "{}", status(tab));
}

pub(crate) fn status(tab: &EditorTab) -> String {
    tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

pub(crate) fn feed(tab: &mut EditorTab, keys: &str) {
    for c in keys.chars() {
        tab.handle_event(&Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            KeyModifiers::NONE,
        )));
    }
}

/// The header row as text.
pub(crate) fn header(tab: &EditorTab) -> String {
    tab.debug_set_header()
        .unwrap_or_default()
        .iter()
        .map(|s| s.content.to_string())
        .collect()
}

pub(crate) fn front(tab: &EditorTab) -> usize {
    tab.debug_set.as_ref().unwrap().front
}

fn link(tab: &EditorTab, i: usize) -> Link {
    tab.debug_set.as_ref().unwrap().apps[i].link.clone()
}

/// App `i`'s trace (the front app's manager is the tab's).
fn trace_of(tab: &EditorTab, i: usize) -> kludge_dap::DapTrace {
    let set = tab.debug_set.as_ref().unwrap();
    if i == set.front {
        tab.dap.as_ref().unwrap().trace()
    } else {
        set.apps[i].slot.dap.as_ref().unwrap().trace()
    }
}

/// The requests kludge sent app `i` for `command` (the trace's `>>`).
fn sent(tab: &EditorTab, i: usize, command: &str) -> Vec<String> {
    let want = format!("\"command\":\"{command}\"");
    trace_of(tab, i)
        .recent_lines(2000)
        .into_iter()
        .filter(|l| l.contains(">>") && l.contains(&want))
        .collect()
}

/// Poll until `done`; 60 s catches a hang, it is not the assertion.
fn wait(tab: &mut EditorTab, what: &str, done: impl Fn(&EditorTab) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        tab.poll();
        if done(tab) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "never saw {what}; status {:?}; header {:?}",
            status(tab),
            header(tab)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn active_path_row(tab: &EditorTab) -> Option<(PathBuf, usize)> {
    let b = tab.active_buffer()?;
    Some((b.path.clone(), b.editor.cursor.row))
}

/// A set of two attaches both; a breakpoint goes only to its own app's
/// debugger (also one toggled while the other app is in front); a file
/// under no app is kept; web stopping while api is in front brings web's
/// workspace forward at the line; api stopping while web is stopped
/// stays and names it; `<leader> d g` goes there.
#[test]
fn a_set_attaches_both_routes_breakpoints_and_follows_stops() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("both");
    let mut api = Fake::start(&fx.dir, "api");
    let mut web = Fake::start(&fx.dir, "web");
    let api_py = fx.dir.join("api/app.py");
    let web_py = fx.dir.join("web/app.py");
    let other = fx.dir.join("other.py");
    fx.tab.toggle_breakpoint(&api_py, 1);
    fx.tab.toggle_breakpoint(&web_py, 2);
    fx.tab.toggle_breakpoint(&other, 1);
    let (dir, api_port, web_port) = (fx.dir.clone(), api.port, web.port);
    open_set(
        &mut fx.tab,
        "demo",
        vec![arg(&dir, "api", api_port), arg(&dir, "web", web_port)],
    );
    wait(&mut fx.tab, "both attached", |t| {
        link(t, 0) == Link::Attached && link(t, 1) == Link::Attached
    });
    // `configurationDone` follows the breakpoints on the same queue.
    wait(&mut fx.tab, "the breakpoints", |t| {
        sent(t, 0, "configurationDone").len() == 1 && sent(t, 1, "configurationDone").len() == 1
    });
    assert_eq!(header(&fx.tab), "1 api [attached]  2 web [attached]");
    let has =
        |lines: &[String], p: &Path| lines.iter().any(|l| l.contains(&p.display().to_string()));
    let api_bps = sent(&fx.tab, 0, "setBreakpoints");
    let web_bps = sent(&fx.tab, 1, "setBreakpoints");
    assert!(
        has(&api_bps, &api_py) && !has(&api_bps, &web_py),
        "{api_bps:?}"
    );
    assert!(
        has(&web_bps, &web_py) && !has(&web_bps, &api_py),
        "{web_bps:?}"
    );
    assert!(!has(&api_bps, &other) && !has(&web_bps, &other));
    assert_eq!(sent(&fx.tab, 0, "configurationDone").len(), 1);
    assert_eq!(sent(&fx.tab, 1, "configurationDone").len(), 1);

    // A toggle in web's file while api is in front goes to web alone.
    assert_eq!(front(&fx.tab), 0);
    fx.tab.toggle_breakpoint(&web_py, 3);
    fx.tab.push_breakpoints_for(&web_py);
    wait(&mut fx.tab, "web's second setBreakpoints", |t| {
        sent(t, 1, "setBreakpoints").len() == 2
    });
    assert!(!has(&sent(&fx.tab, 0, "setBreakpoints"), &web_py));
    // A file under no app: kept, said.
    fx.tab.toggle_breakpoint(&other, 1);
    fx.tab.toggle_breakpoint(&other, 1);
    fx.tab.push_breakpoints_for(&other);
    assert_eq!(
        status(&fx.tab),
        format!(
            "breakpoint kept: {} is under no app of set demo",
            other.display()
        )
    );

    // web stops while api is in front: web's workspace, at the line.
    web.cmd(&format!("stop {} 2", web_py.display()));
    wait(&mut fx.tab, "web in front at the stop", |t| {
        front(t) == 1 && active_path_row(t) == Some((web_py.clone(), 1))
    });
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("demo/web"));
    assert!(matches!(fx.tab.dap_state, DapState::Stopped { .. }));
    wait(&mut fx.tab, "web's stack in the panel", |t| {
        !t.dap_stack.is_empty()
    });
    assert_eq!(header(&fx.tab), "1 api [attached]  2 web [stopped]");
    assert!(matches!(
        fx.tab.take_pending_action(),
        Some(TabAction::ActivateTab(t)) if t == "Editor"
    ));

    // api stops while web (in front) is stopped: stay, named.
    api.cmd(&format!("stop {} 1", api_py.display()));
    wait(&mut fx.tab, "the also-stopped line", |t| {
        status(t).starts_with("also stopped:")
    });
    assert_eq!(
        status(&fx.tab),
        "also stopped: api at app.py:1 - <leader> d g goes there"
    );
    assert_eq!(front(&fx.tab), 1);
    assert_eq!(header(&fx.tab), "1 api [stopped]  2 web [stopped]");

    // `<leader> d g`: api's workspace at its line; the line is cleared.
    feed(&mut fx.tab, " dg");
    assert_eq!(front(&fx.tab), 0);
    assert_eq!(active_path_row(&fx.tab), Some((api_py.clone(), 0)));
    assert_eq!(fx.tab.debug_set.as_ref().unwrap().also_stopped, None);
    feed(&mut fx.tab, " dg");
    assert_eq!(status(&fx.tab), "debug set: no other app is stopped");
    // `<leader> w 2` back to web: its workspace kept its buffer.
    feed(&mut fx.tab, " w2");
    assert_eq!(front(&fx.tab), 1);
    assert_eq!(active_path_row(&fx.tab).map(|p| p.0), Some(web_py.clone()));
    assert!(api.alive() && web.alive());
}

/// `<leader> d d` disconnects with `terminateDebuggee: false` (the
/// program keeps running) and attaches again; the program restarting
/// (its port closed, then open again) goes `waiting`, retries on the
/// injected clock, and reattaches with the breakpoints re-sent.
#[test]
fn off_on_and_reattach_after_a_restart() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("reattach");
    let mut api = Fake::start(&fx.dir, "api");
    let api_py = fx.dir.join("api/app.py");
    fx.tab.toggle_breakpoint(&api_py, 2);
    let (dir, port) = (fx.dir.clone(), api.port);
    open_set(&mut fx.tab, "solo", vec![arg(&dir, "api", port)]);
    wait(&mut fx.tab, "attached", |t| link(t, 0) == Link::Attached);
    wait(&mut fx.tab, "configured", |t| {
        sent(t, 0, "configurationDone").len() == 1
    });

    feed(&mut fx.tab, " dd");
    assert_eq!(header(&fx.tab), "1 api [off]");
    assert!(fx.tab.dap_session.is_none());
    wait(&mut fx.tab, "the disconnect", |t| {
        sent(t, 0, "disconnect").len() == 1
    });
    let d = sent(&fx.tab, 0, "disconnect").pop().unwrap();
    assert!(d.contains("\"terminateDebuggee\":false"), "{d}");
    assert!(api.alive(), "the program keeps running");
    // Off never retries, whatever the clock says.
    fx.tab.debug_set.as_mut().unwrap().clock = Some(Instant::now() + Duration::from_secs(3600));
    fx.tab.poll();
    assert_eq!(link(&fx.tab, 0), Link::Off);
    assert_eq!(sent(&fx.tab, 0, "attach").len(), 1);

    feed(&mut fx.tab, " dd");
    wait(&mut fx.tab, "attached again", |t| {
        link(t, 0) == Link::Attached && sent(t, 0, "attach").len() == 2
    });
    wait(&mut fx.tab, "configured again", |t| {
        sent(t, 0, "configurationDone").len() == 2
    });
    let bps = sent(&fx.tab, 0, "setBreakpoints").len();

    // The program restarts: the connection drops, the port is closed.
    api.cmd("drop");
    wait(&mut fx.tab, "waiting", |t| header(t) == "1 api [waiting]");
    // A retry while nothing listens stays waiting (the protocol view says
    // why); the clock moves only when the test moves it.
    let clock = Instant::now() + Duration::from_secs(7200);
    fx.tab.debug_set.as_mut().unwrap().clock = Some(clock);
    let refused = format!("dap: connect 127.0.0.1:{port}:");
    wait(&mut fx.tab, "a refused retry", |t| {
        matches!(link(t, 0), Link::Waiting { .. })
            && trace_of(t, 0)
                .recent_lines(2000)
                .iter()
                .any(|l| l.contains(&refused))
    });
    assert_eq!(header(&fx.tab), "1 api [waiting]");
    // It listens again: the next retry attaches and re-sends.
    api.cmd("listen");
    fx.tab.debug_set.as_mut().unwrap().clock = Some(clock + Duration::from_secs(3600));
    wait(&mut fx.tab, "reattached with breakpoints", |t| {
        link(t, 0) == Link::Attached
            && sent(t, 0, "configurationDone").len() == 3
            && sent(t, 0, "setBreakpoints").len() > bps
    });
    assert_eq!(header(&fx.tab), "1 api [attached]");
}

/// Two stops within `STOP_COALESCE`: the first switches, the second
/// (with the front running again) stays and is named.
#[test]
fn a_second_stop_within_the_coalesce_window_stays() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("coalesce");
    let mut web = Fake::start(&fx.dir, "web");
    let mut worker = Fake::start(&fx.dir, "worker");
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = fx.dir.clone();
    open_set(
        &mut fx.tab,
        "trio",
        vec![
            arg(&dir, "api", closed),
            arg(&dir, "web", web.port),
            arg(&dir, "worker", worker.port),
        ],
    );
    wait(&mut fx.tab, "web and worker attached", |t| {
        link(t, 1) == Link::Attached && link(t, 2) == Link::Attached
    });
    let now = Instant::now();
    fx.tab.debug_set.as_mut().unwrap().clock = Some(now);
    web.cmd(&format!("stop {} 3", dir.join("web/app.py").display()));
    wait(&mut fx.tab, "web in front", |t| front(t) == 1);
    // web runs on (F5 continues); worker stops at the same instant.
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::NONE,
    )));
    wait(&mut fx.tab, "web running", |t| {
        matches!(t.dap_state, DapState::Running)
    });
    worker.cmd(&format!("stop {} 4", dir.join("worker/app.py").display()));
    wait(&mut fx.tab, "the also-stopped line", |t| {
        status(t).starts_with("also stopped:")
    });
    assert_eq!(
        status(&fx.tab),
        "also stopped: worker at app.py:4 - <leader> d g goes there"
    );
    assert_eq!(front(&fx.tab), 1);
    feed(&mut fx.tab, " dg");
    assert_eq!(front(&fx.tab), 2);
    assert_eq!(
        active_path_row(&fx.tab),
        Some((dir.join("worker/app.py"), 3))
    );
}

/// The set is remembered by name: reopened with no apps it has the same
/// apps, enabled flags, front and workspaces (buffers, splits, cursors).
/// No program listens: every app waits.
#[test]
fn a_set_is_remembered_by_name() {
    let mut fx = fixture("remember");
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = fx.dir.clone();
    open_set(
        &mut fx.tab,
        "demo",
        vec![arg(&dir, "api", closed), arg(&dir, "web", closed)],
    );
    // A new app's workspace is its explorer at its root.
    assert_eq!(
        fx.tab.explorer.as_ref().map(|e| e.root.clone()),
        Some(dir.join("api"))
    );
    assert_eq!(header(&fx.tab), "1 api [waiting]  2 web [waiting]");
    // api: two panes, the cursor on line 3 of app.py.
    fx.tab.open_path(&dir.join("api/app.py"));
    fx.tab.handle_command(":vsp");
    assert!(matches!(fx.tab.layout, Some(SplitTree::Split(_))));
    fx.tab.active_buffer_mut().unwrap().jump_to(2, 0);
    // web: its file; its debugger off.
    feed(&mut fx.tab, " w2");
    assert_eq!(front(&fx.tab), 1);
    assert!(fx.tab.buffers.is_empty(), "web's workspace is its own");
    fx.tab.open_path(&dir.join("web/app.py"));
    feed(&mut fx.tab, " dd");
    assert_eq!(header(&fx.tab), "1 api [waiting]  2 web [off]");
    fx.tab.checkpoint();
    fx.tab.debug_set_close();

    // A new session: `kludge debug --set demo` (no --app).
    let mut tab = tab_over(&fx.rt, fx.kv.clone(), &dir);
    open_set(&mut tab, "demo", Vec::new());
    assert_eq!(front(&tab), 1, "the front is remembered");
    assert_eq!(header(&tab), "1 api [waiting]  2 web [off]");
    assert_eq!(
        active_path_row(&tab).map(|p| p.0),
        Some(dir.join("web/app.py"))
    );
    feed(&mut tab, " w1");
    assert_eq!(active_path_row(&tab), Some((dir.join("api/app.py"), 2)));
    assert!(
        matches!(tab.layout, Some(SplitTree::Split(_))),
        "the split is back"
    );
    // `--app` values drop web from this run; its workspace row stays.
    tab.debug_set_close();
    open_set(&mut tab, "demo", vec![arg(&dir, "api", closed)]);
    assert_eq!(header(&tab), "1 api [waiting]");
    assert!(tab.workspace_exists("demo/web"));
    tab.debug_set_close();
    // An unknown set says so and opens nothing.
    tab.open_target(&format!(
        "{}{}",
        kludge_tab_api::TARGET_DEBUG_SET,
        r#"{"name":"nope","apps":[]}"#
    ));
    assert!(tab.debug_set.is_none());
    assert_eq!(status(&tab), "debug: no debug set `nope`");
}

/// Two sessions each with a set: every app has its own manager, none
/// shared between the sessions (the `DapManager`-per-session rule).
#[test]
fn two_sessions_do_not_share_debuggers() {
    let fx = fixture("two");
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = fx.dir.clone();
    let mut a = tab_over(&fx.rt, fx.kv.clone(), &dir);
    let mut b = tab_over(&fx.rt, fx.kv.clone(), &dir);
    open_set(
        &mut a,
        "one",
        vec![arg(&dir, "api", closed), arg(&dir, "web", closed)],
    );
    open_set(
        &mut b,
        "two",
        vec![arg(&dir, "api", closed), arg(&dir, "web", closed)],
    );
    let managers = |t: &EditorTab| -> Vec<Arc<DapManager>> {
        let set = t.debug_set.as_ref().unwrap();
        (0..set.apps.len())
            .map(|i| {
                if i == set.front {
                    t.dap.clone().unwrap()
                } else {
                    set.apps[i].slot.dap.clone().unwrap()
                }
            })
            .collect()
    };
    let (ma, mb) = (managers(&a), managers(&b));
    for x in &ma {
        assert!(mb.iter().all(|y| !Arc::ptr_eq(x, y)));
    }
    assert!(!Arc::ptr_eq(&ma[0], &ma[1]));
    // Closing a set gives the editor its own debugger back.
    let own = {
        let set = a.debug_set.as_ref().unwrap();
        set.apps.len()
    };
    assert_eq!(own, 2);
    a.debug_set_close();
    assert!(
        a.dap
            .as_ref()
            .is_some_and(|d| ma.iter().all(|m| !Arc::ptr_eq(d, m)))
    );
    b.debug_set_close();
}

/// The keys: `<leader> w 1..9` outside a set is the Nth saved workspace
/// by name; with no set `d d` / `d g` say so; the sheets list them.
#[test]
fn the_keys_outside_a_set() {
    let mut fx = fixture("keys");
    let dir = fx.dir.clone();
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.workspace_save("beta");
    fx.tab.workspace_save("alpha");
    feed(&mut fx.tab, " w2");
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("beta"));
    feed(&mut fx.tab, " w9");
    assert!(
        status(&fx.tab).starts_with("no workspace 9 ("),
        "{}",
        status(&fx.tab)
    );
    feed(&mut fx.tab, " dd");
    assert_eq!(
        status(&fx.tab),
        "no debug set open - kludge debug --set <name> opens one"
    );
    feed(&mut fx.tab, " dg");
    assert_eq!(
        status(&fx.tab),
        "no debug set open - kludge debug --set <name> opens one"
    );
    let sheet = leader_sheet(' ', false, &["d"]);
    let rows: Vec<&str> = sheet.entries.iter().map(|e| e.key.as_str()).collect();
    assert!(rows.contains(&"d") && rows.contains(&"g"), "{rows:?}");
    let sheet = leader_sheet(' ', false, &["w"]);
    assert!(sheet.entries.iter().any(|e| e.key == "1-9"));
    let help = fx.tab.help_sections();
    let set = help
        .iter()
        .find(|s| s.title.starts_with("Editor - debug sets"))
        .expect("the debug sets section");
    for key in ["<leader> d d", "<leader> d g"] {
        assert!(set.bindings.iter().any(|(k, _)| *k == key), "{key}");
    }
    let ws = help
        .iter()
        .find(|s| s.title == "Editor - workspaces")
        .expect("the workspaces section");
    assert!(
        ws.bindings
            .iter()
            .any(|(k, d)| *k == "<leader> w 1..9" && d.contains("debug set"))
    );
}

/// The header, drawn: one row over the buffers (or the empty state), the
/// front app highlighted, only ASCII inside it.
#[test]
fn the_header_is_one_ascii_row() {
    let mut fx = fixture("header");
    fx.tab.show_sample_debug_set(true);
    assert_eq!(
        header(&fx.tab),
        "1 api [attached]  2 web [stopped]  3 worker [off]"
    );
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
    let buf = term
        .draw(|f| fx.tab.render(f, f.area()))
        .unwrap()
        .buffer
        .clone();
    let row: String = (0..buf.area.width)
        .map(|x| buf[(x, 0)].symbol().to_string())
        .collect();
    assert!(
        row.starts_with("1 api [attached]  2 web [stopped]  3 worker [off]"),
        "{row}"
    );
    assert!(row.is_ascii(), "{row}");
    assert_eq!(
        buf[(0, 0)].bg,
        Color::LightCyan,
        "the front app is highlighted"
    );
}

/// The program refuses the attach (debugpy: another client holds it):
/// `failed`, its connection closed, no retry; `<leader> d d` twice
/// attaches again once it accepts.
#[test]
fn a_refused_attach_is_failed() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("refused");
    let mut api = Fake::start(&fx.dir, "api");
    api.cmd("refuse on");
    let (dir, port) = (fx.dir.clone(), api.port);
    open_set(&mut fx.tab, "solo", vec![arg(&dir, "api", port)]);
    wait(&mut fx.tab, "failed", |t| header(t) == "1 api [failed]");
    assert_eq!(
        status(&fx.tab),
        "debug set: api: dap: attach failed: Server[pid=1] is already being debugged. \
         - <leader> d d twice tries again"
    );
    assert!(fx.tab.dap_session.is_none());
    wait(&mut fx.tab, "the disconnect", |t| {
        sent(t, 0, "disconnect").len() == 1
    });
    fx.tab.debug_set.as_mut().unwrap().clock = Some(Instant::now() + Duration::from_secs(3600));
    fx.tab.poll();
    assert_eq!(sent(&fx.tab, 0, "attach").len(), 1, "failed never retries");
    api.cmd("refuse off");
    feed(&mut fx.tab, " dd");
    assert_eq!(header(&fx.tab), "1 api [off]");
    feed(&mut fx.tab, " dd");
    wait(&mut fx.tab, "attached", |t| link(t, 0) == Link::Attached);
    assert_eq!(header(&fx.tab), "1 api [attached]");
}

/// Opening a set queues every app's project for indexing - the front
/// one's and the others', each once - and an app root that is no project
/// (no marker) queues nothing. No debugger is needed (nothing listens).
#[test]
fn a_sets_app_roots_are_queued_for_indexing() {
    let mut fx = fixture("index");
    let dir = fx.dir.clone();
    fs::create_dir_all(dir.join("api/.git")).unwrap();
    fs::create_dir_all(dir.join("web/.git")).unwrap();
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    open_set(
        &mut fx.tab,
        "idx",
        vec![
            arg(&dir, "api", closed),
            arg(&dir, "web", closed),
            arg(&dir, "worker", closed),
        ],
    );
    let roots: Vec<PathBuf> = std::iter::from_fn(|| fx.tab.take_pending_action())
        .filter_map(|a| match a {
            TabAction::IndexProject(r) => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(roots, vec![dir.join("api"), dir.join("web")]);
}

/// A port nothing listens on (the set's apps stay `waiting`).
pub(crate) fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The buffers a saved workspace row holds.
pub(crate) fn row_buffers(kv: &kludge_storage::SqliteStore, name: &str) -> Vec<String> {
    let bytes = kv
        .get(WORKSPACES_TREE, name.as_bytes())
        .unwrap()
        .unwrap_or_else(|| panic!("no row {name}"));
    let data: WorkspaceData = serde_json::from_slice(&bytes).unwrap();
    data.buffers
}

/// K1b, the first hazard: with a set open, `:wload` of a workspace that
/// is none of the set's apps must not land - else the next flush writes
/// its buffers into the front app's row `<set>/<app>`.
#[test]
fn a_set_refuses_loading_a_workspace_outside_it() {
    let mut fx = fixture("k1b-load");
    let dir = fx.dir.clone();
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.workspace_save("other");
    let closed = closed_port();
    open_set(
        &mut fx.tab,
        "demo",
        vec![arg(&dir, "api", closed), arg(&dir, "web", closed)],
    );
    fx.tab.open_path(&dir.join("api/app.py"));
    fx.tab.poll();
    let api = dir.join("api/app.py").display().to_string();
    assert_eq!(row_buffers(&fx.kv, "demo/api"), vec![api.clone()]);
    fx.tab.handle_command(":wload other");
    fx.tab.poll();
    fx.tab.checkpoint();
    assert_eq!(
        row_buffers(&fx.kv, "demo/api"),
        vec![api.clone()],
        "the set app's row keeps its own buffers; status {:?}",
        status(&fx.tab)
    );
    assert_eq!(
        active_path_row(&fx.tab).map(|p| p.0),
        Some(dir.join("api/app.py")),
        "the front app's workspace stays in front"
    );
}

/// K1b, the second hazard: outside a set, `<leader> w n / p` and `w N`
/// never land on a set app's row `<set>/<app>` (it is only valid inside
/// its set, with its debugger).
#[test]
fn outside_a_set_the_keys_skip_set_rows() {
    let fx = fixture("k1b-cycle");
    let dir = fx.dir.clone();
    let closed = closed_port();
    // Another session ran set `demo`: its rows `demo/api`, `demo/web`.
    let mut s = tab_over(&fx.rt, fx.kv.clone(), &dir);
    open_set(
        &mut s,
        "demo",
        vec![arg(&dir, "api", closed), arg(&dir, "web", closed)],
    );
    s.open_path(&dir.join("api/app.py"));
    feed(&mut s, " w2");
    s.open_path(&dir.join("web/app.py"));
    s.checkpoint();
    s.debug_set_close();
    assert!(s.workspace_exists("demo/api") && s.workspace_exists("demo/web"));
    // This session: no set.
    let mut tab = tab_over(&fx.rt, fx.kv.clone(), &dir);
    tab.open_path(&dir.join("other.py"));
    tab.workspace_save("alpha");
    let mut seen = Vec::new();
    for _ in 0..4 {
        feed(&mut tab, " wn");
        seen.push(tab.current_workspace.clone().unwrap_or_default());
    }
    for _ in 0..4 {
        feed(&mut tab, " wp");
        seen.push(tab.current_workspace.clone().unwrap_or_default());
    }
    for n in 1..=4 {
        feed(&mut tab, &format!(" w{n}"));
        seen.push(tab.current_workspace.clone().unwrap_or_default());
    }
    assert!(
        seen.iter().all(|w| !w.starts_with("demo/")),
        "a set row was loaded outside its set: {seen:?}"
    );
}

#[path = "debug_set_roots_tests.rs"]
mod roots_tests;
