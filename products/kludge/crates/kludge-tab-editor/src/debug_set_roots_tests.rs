//! Debug sets whose apps share a root (8.14): one folder run two ways -
//! an app found from the folder and one made from a VS Code launch
//! config - each its own process on its own debug port. Every app whose
//! root is the longest one holding a file owns it, so each tied debugger
//! gets its breakpoints; a stop still belongs to the app whose debugger
//! sent it. The programs are in-process fakes listening on 127.0.0.1
//! (threads of this test, no python3): each records what kludge sent it.
//! The tests wait on what the editor shows or the fake received, never on
//! the clock (60 s is a hang catcher); the set's clock is injected.
use super::*;
use std::io::{BufRead, BufReader, Read as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// What one fake program holds: its connection, the frame a `stackTrace`
/// answers, and every request kludge sent.
#[derive(Default)]
struct Shared {
    listener: Option<TcpListener>,
    conn: Option<TcpStream>,
    /// Bumped per accepted connection: a served one that ends clears
    /// `conn` only while it is still the current one.
    conn_id: u64,
    frame: (String, u32),
    seq: i64,
    commands: Vec<String>,
    /// Every `setBreakpoints`: the file and its lines.
    bps: Vec<(PathBuf, Vec<u32>)>,
    /// Connections kludge closed (the fake read EOF on a connection it
    /// had not dropped itself) - 8.15, D1.
    closed: usize,
    /// Every `attach` request's arguments, in order.
    attach_args: Vec<serde_json::Value>,
    /// 8.21: the pid a `process` event names after `attach` (debugpy's
    /// `systemProcessId`); none sent when `None`.
    process_pid: Option<u32>,
    /// 8.21: when its `disconnect` came, on [`DISCONNECTS`] (one order
    /// across every fake of a test: which debugger let go first).
    disconnect_seq: Option<u64>,
    /// 8.21: the last `disconnect`'s arguments.
    disconnect_args: Option<serde_json::Value>,
}

/// The order every fake's `disconnect` arrived in.
static DISCONNECTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Shared {
    fn send(&mut self, mut msg: serde_json::Value) {
        self.seq += 1;
        msg["seq"] = self.seq.into();
        let body = msg.to_string();
        if let Some(c) = self.conn.as_mut() {
            let _ = c.write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            let _ = c.flush();
        }
    }

    fn respond(&mut self, req: &serde_json::Value, body: serde_json::Value) {
        self.send(serde_json::json!({
            "type": "response", "request_seq": req["seq"], "success": true,
            "command": req["command"], "body": body,
        }));
    }

    fn event(&mut self, name: &str, body: serde_json::Value) {
        self.send(serde_json::json!({"type": "event", "event": name, "body": body}));
    }
}

/// A program listening for a debugger, as `python -m debugpy --listen`
/// is: DAP on `port`, one connection at a time; a `disconnect` is
/// answered and the connection kept until kludge closes it (`closed`
/// counts those), then it listens on.
struct DapFake {
    port: u16,
    shared: Arc<Mutex<Shared>>,
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn bind(port: u16) -> TcpListener {
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
    l.set_nonblocking(true).unwrap();
    l
}

fn read_msg(r: &mut BufReader<TcpStream>) -> Option<serde_json::Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; len?];
    r.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn serve(shared: &Mutex<Shared>, stream: TcpStream, id: u64) {
    let mut r = BufReader::new(stream);
    while let Some(req) = read_msg(&mut r) {
        if req["type"] != "request" {
            break;
        }
        let cmd = req["command"].as_str().unwrap_or_default().to_string();
        let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
        s.commands.push(cmd.clone());
        match cmd.as_str() {
            "initialize" => s.respond(
                &req,
                serde_json::json!({"supportsConfigurationDoneRequest": true}),
            ),
            "attach" => {
                s.attach_args.push(req["arguments"].clone());
                s.respond(&req, serde_json::json!({}));
                if let Some(pid) = s.process_pid {
                    s.event(
                        "process",
                        serde_json::json!({"name": "python", "systemProcessId": pid}),
                    );
                }
                s.event("initialized", serde_json::json!({}));
            }
            "setBreakpoints" => {
                let args = &req["arguments"];
                let path = PathBuf::from(args["source"]["path"].as_str().unwrap_or_default());
                let lines: Vec<u32> = args["breakpoints"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|b| b["line"].as_u64())
                            .map(|l| l as u32)
                            .collect()
                    })
                    .unwrap_or_default();
                let verified: Vec<_> = lines
                    .iter()
                    .map(|l| serde_json::json!({"verified": true, "line": l}))
                    .collect();
                s.bps.push((path, lines));
                s.respond(&req, serde_json::json!({"breakpoints": verified}));
            }
            "threads" => s.respond(
                &req,
                serde_json::json!({"threads": [{"id": 1, "name": "main"}]}),
            ),
            "stackTrace" => {
                let (path, line) = s.frame.clone();
                s.respond(
                    &req,
                    serde_json::json!({"stackFrames": [{"id": 7, "name": "main", "line": line,
                        "column": 1, "source": {"path": path}}], "totalFrames": 1}),
                );
            }
            "scopes" => s.respond(&req, serde_json::json!({"scopes": []})),
            "continue" => {
                s.respond(&req, serde_json::json!({"allThreadsContinued": true}));
                s.event("continued", serde_json::json!({"threadId": 1}));
            }
            // As debugpy: the answer, then the connection stays until the
            // client closes it (8.15: so a test sees kludge close it).
            "disconnect" => {
                s.disconnect_seq = Some(DISCONNECTS.fetch_add(1, Ordering::SeqCst));
                s.disconnect_args = req.get("arguments").cloned();
                s.respond(&req, serde_json::json!({}));
            }
            _ => s.respond(&req, serde_json::json!({})),
        }
    }
    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
    if s.conn_id == id
        && let Some(c) = s.conn.take()
    {
        s.closed += 1;
        let _ = c.shutdown(Shutdown::Both);
    }
}

impl DapFake {
    fn start() -> Self {
        let listener = bind(0);
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Mutex::new(Shared {
            listener: Some(listener),
            ..Shared::default()
        }));
        let done = Arc::new(AtomicBool::new(false));
        let (sh, dn) = (shared.clone(), done.clone());
        let thread = std::thread::spawn(move || {
            while !dn.load(Ordering::SeqCst) {
                let l = {
                    let s = sh.lock().unwrap_or_else(|e| e.into_inner());
                    s.listener.as_ref().and_then(|l| l.try_clone().ok())
                };
                let accepted = l.as_ref().map(|l| l.accept());
                drop(l);
                match accepted {
                    Some(Ok((stream, _))) => {
                        stream.set_nonblocking(false).unwrap();
                        let id = {
                            let mut s = sh.lock().unwrap_or_else(|e| e.into_inner());
                            s.conn_id += 1;
                            s.conn = stream.try_clone().ok();
                            s.conn_id
                        };
                        serve(&sh, stream, id);
                    }
                    _ => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self {
            port,
            shared,
            done,
            thread: Some(thread),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The program hits a breakpoint at `path:line` (the stack's top frame).
    fn stop(&self, path: &Path, line: u32) {
        let mut s = self.lock();
        s.frame = (path.display().to_string(), line);
        s.event(
            "stopped",
            serde_json::json!({"reason": "breakpoint", "threadId": 1}),
        );
    }

    /// The program restarts: the connection drops and the port closes.
    fn restart_down(&self) {
        let mut s = self.lock();
        s.listener = None;
        if let Some(c) = s.conn.take() {
            let _ = c.shutdown(Shutdown::Both);
        }
    }

    /// It listens again on the same port.
    fn restart_up(&self) {
        let port = self.port;
        self.lock().listener = Some(bind(port));
    }

    /// The program's process ended: debugpy's adapter sends `terminated`
    /// and keeps the connection (and its port) until the client closes.
    fn terminated(&self) {
        self.lock().event("terminated", serde_json::json!({}));
    }

    /// The program writes `text` to `category` (`stdout` / `stderr`), as
    /// debugpy forwards it under `redirectOutput`.
    fn output(&self, category: &str, text: &str) {
        self.lock().event(
            "output",
            serde_json::json!({"category": category, "output": text}),
        );
    }

    /// The last `attach` request's arguments.
    fn last_attach(&self) -> Option<serde_json::Value> {
        self.lock().attach_args.last().cloned()
    }

    /// Connections kludge closed.
    fn closed(&self) -> usize {
        self.lock().closed
    }

    /// Whether a connection is open now.
    fn connected(&self) -> bool {
        self.lock().conn.is_some()
    }

    /// The lines of every `setBreakpoints` for `path`, in order.
    fn bps_for(&self, path: &Path) -> Vec<Vec<u32>> {
        self.lock()
            .bps
            .iter()
            .filter(|(p, _)| p == path)
            .map(|(_, l)| l.clone())
            .collect()
    }

    /// The last lines sent for `path`.
    fn last_bps(&self, path: &Path) -> Option<Vec<u32>> {
        self.bps_for(path).pop()
    }

    fn count(&self, command: &str) -> usize {
        self.lock()
            .commands
            .iter()
            .filter(|c| *c == command)
            .count()
    }
}

impl Drop for DapFake {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        self.restart_down();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// `--app <app>=<dir>/<folder>:<port>:debugpy`.
fn at(dir: &Path, app: &str, folder: &str, port: u16) -> DebugAppArg {
    DebugAppArg {
        app: app.into(),
        root: dir.join(folder).display().to_string(),
        port,
        adapter: AppAdapter::Debugpy,
        entry: None,
        native: None,
    }
}

/// Every app of the set attached and configured (its breakpoints sent).
fn attach_all(tab: &mut EditorTab, fakes: &[&DapFake]) {
    let n = fakes.len();
    wait(tab, "every app attached", |t| {
        (0..n).all(|i| link(t, i) == Link::Attached)
    });
    for f in fakes {
        wait(tab, "configured", |_| f.count("configurationDone") == 1);
    }
}

/// [`wait`] with the set's clock moving 10 s on per poll, from an hour
/// ahead. An attach attempt still in flight when the test moved the
/// clock fails after it and schedules its retry past the clock it saw; a
/// clock set once and frozen never reaches that retry (8.15: the flake of
/// `waiting_attached_then_ended_with_its_reason_and_no_retry` under a
/// loaded parallel run, and the same race here). A moving clock does.
fn wait_ticking(tab: &mut EditorTab, what: &str, done: impl Fn(&EditorTab) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut clock = Instant::now() + Duration::from_secs(3600);
    loop {
        clock += Duration::from_secs(10);
        tab.debug_set.as_mut().unwrap().clock = Some(clock);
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

/// The rehearsal's set: `acme-api` and `api-vscode` both rooted at
/// `api/`. A breakpoint in `server.py` (set before the set opened, then
/// one added and both removed) reaches both debuggers each time; the two
/// stay two apps, two header entries, two workspaces.
#[test]
fn two_apps_with_one_root_both_get_the_breakpoint_and_its_removal() {
    let mut fx = fixture("tied");
    let dir = fx.dir.clone();
    let server = dir.join("api/server.py");
    fs::write(&server, "a = 1\nb = 2\nc = 3\nd = 4\n").unwrap();
    let (a, b) = (DapFake::start(), DapFake::start());
    fx.tab.toggle_breakpoint(&server, 2);
    open_set(
        &mut fx.tab,
        "tied",
        vec![
            at(&dir, "acme-api", "api", a.port),
            at(&dir, "api-vscode", "api", b.port),
        ],
    );
    attach_all(&mut fx.tab, &[&a, &b]);
    assert_eq!(a.last_bps(&server), Some(vec![2]), "acme-api on attach");
    assert_eq!(b.last_bps(&server), Some(vec![2]), "api-vscode on attach");
    assert_eq!(
        header(&fx.tab),
        "1 acme-api [attached]  2 api-vscode [attached]"
    );

    // A second line, toggled with acme-api in front: both get [2, 3].
    fx.tab.toggle_breakpoint(&server, 3);
    fx.tab.push_breakpoints_for(&server);
    wait(&mut fx.tab, "both have line 3", |_| {
        a.last_bps(&server) == Some(vec![2, 3]) && b.last_bps(&server) == Some(vec![2, 3])
    });
    // Removed with api-vscode in front: both are cleared.
    feed(&mut fx.tab, " w2");
    assert_eq!(front(&fx.tab), 1);
    fx.tab.toggle_breakpoint(&server, 2);
    fx.tab.toggle_breakpoint(&server, 3);
    fx.tab.push_breakpoints_for(&server);
    wait(&mut fx.tab, "both cleared", |_| {
        a.last_bps(&server) == Some(vec![]) && b.last_bps(&server) == Some(vec![])
    });
    // Two apps, two workspaces: nothing merged.
    let set = fx.tab.debug_set.as_ref().unwrap();
    assert_eq!(set.apps.len(), 2);
    assert!(fx.tab.workspace_exists("tied/acme-api"));
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("tied/api-vscode"));
    // The stored row keeps both apps with their one root.
    let row = debug_set::load_set(&*fx.kv, "tied").unwrap();
    let apps: Vec<(&str, &str)> = row
        .apps
        .iter()
        .map(|x| (x.app.as_str(), x.root.as_str()))
        .collect();
    let root = dir.join("api").display().to_string();
    assert_eq!(
        apps,
        [("acme-api", root.as_str()), ("api-vscode", root.as_str())]
    );
}

/// A stop comes from one app's debugger: api-vscode's brings its
/// workspace forward (not acme-api's, whose root is the same), then
/// acme-api's brings acme-api's. Both stopped at one line: the second
/// stays, is named, and `<leader> d g` goes to it.
#[test]
fn a_stop_brings_its_own_apps_workspace_forward() {
    let mut fx = fixture("tied-stop");
    let dir = fx.dir.clone();
    let server = dir.join("api/server.py");
    fs::write(&server, "a = 1\nb = 2\nc = 3\nd = 4\n").unwrap();
    let (a, b) = (DapFake::start(), DapFake::start());
    fx.tab.toggle_breakpoint(&server, 2);
    open_set(
        &mut fx.tab,
        "tied",
        vec![
            at(&dir, "acme-api", "api", a.port),
            at(&dir, "api-vscode", "api", b.port),
        ],
    );
    attach_all(&mut fx.tab, &[&a, &b]);
    let t0 = Instant::now();
    fx.tab.debug_set.as_mut().unwrap().clock = Some(t0);

    // api-vscode stops while acme-api is in front: api-vscode's workspace.
    b.stop(&server, 2);
    wait(&mut fx.tab, "api-vscode in front at the stop", |t| {
        front(t) == 1 && active_path_row(t) == Some((server.clone(), 1))
    });
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("tied/api-vscode"));
    assert_eq!(
        header(&fx.tab),
        "1 acme-api [attached]  2 api-vscode [stopped]"
    );
    assert!(matches!(
        fx.tab.take_pending_action(),
        Some(TabAction::ActivateTab(t)) if t == "Editor"
    ));

    // api-vscode runs on; acme-api stops later: acme-api's workspace.
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::NONE,
    )));
    wait(&mut fx.tab, "api-vscode running", |t| {
        matches!(t.dap_state, DapState::Running)
    });
    fx.tab.debug_set.as_mut().unwrap().clock = Some(t0 + Duration::from_secs(1));
    a.stop(&server, 2);
    wait(&mut fx.tab, "acme-api in front at the stop", |t| {
        front(t) == 0 && active_path_row(t) == Some((server.clone(), 1))
    });
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("tied/acme-api"));
    assert_eq!(
        header(&fx.tab),
        "1 acme-api [stopped]  2 api-vscode [attached]"
    );

    // api-vscode stops at the same line while acme-api (front) is
    // stopped: it stays, named; `<leader> d g` goes there.
    fx.tab.debug_set.as_mut().unwrap().clock = Some(t0 + Duration::from_secs(2));
    b.stop(&server, 2);
    wait(&mut fx.tab, "the also-stopped line", |t| {
        status(t).starts_with("also stopped:")
    });
    assert_eq!(
        status(&fx.tab),
        "also stopped: api-vscode at server.py:2 - <leader> d g goes there"
    );
    assert_eq!(front(&fx.tab), 0);
    assert_eq!(
        header(&fx.tab),
        "1 acme-api [stopped]  2 api-vscode [stopped]"
    );
    feed(&mut fx.tab, " dg");
    assert_eq!(front(&fx.tab), 1);
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("tied/api-vscode"));
    assert_eq!(active_path_row(&fx.tab), Some((server.clone(), 1)));
    feed(&mut fx.tab, " dg");
    assert_eq!(status(&fx.tab), "debug set: no other app is stopped");
}

/// A nested root still wins alone: `api/plugins`'s files go to `plugins`
/// only, the rest of `api/` to `api` only.
#[test]
fn a_nested_root_wins_alone_over_a_shorter_one() {
    let mut fx = fixture("nested");
    let dir = fx.dir.clone();
    fs::create_dir_all(dir.join("api/plugins")).unwrap();
    let plugin = dir.join("api/plugins/x.py");
    fs::write(&plugin, "p = 1\nq = 2\n").unwrap();
    let app = dir.join("api/app.py");
    let (outer, inner) = (DapFake::start(), DapFake::start());
    fx.tab.toggle_breakpoint(&plugin, 1);
    fx.tab.toggle_breakpoint(&app, 2);
    open_set(
        &mut fx.tab,
        "nest",
        vec![
            at(&dir, "api", "api", outer.port),
            at(&dir, "plugins", "api/plugins", inner.port),
        ],
    );
    attach_all(&mut fx.tab, &[&outer, &inner]);
    assert_eq!(inner.bps_for(&plugin), [vec![1]]);
    assert_eq!(outer.bps_for(&app), [vec![2]]);
    assert!(outer.bps_for(&plugin).is_empty());
    assert!(inner.bps_for(&app).is_empty());
    // A toggle follows the same rule.
    fx.tab.toggle_breakpoint(&plugin, 2);
    fx.tab.push_breakpoints_for(&plugin);
    wait(&mut fx.tab, "plugins has line 2", |_| {
        inner.last_bps(&plugin) == Some(vec![1, 2])
    });
    assert!(outer.bps_for(&plugin).is_empty());
}

/// Three apps, two tied at `api/` and `web` elsewhere: `api/server.py`
/// goes to both tied apps and not to web, `web/app.py` to web alone, and
/// a file under no root is kept and said.
#[test]
fn three_apps_two_tied_route_each_file() {
    let mut fx = fixture("three");
    let dir = fx.dir.clone();
    let server = dir.join("api/server.py");
    fs::write(&server, "a = 1\nb = 2\n").unwrap();
    let web_py = dir.join("web/app.py");
    let other = dir.join("other.py");
    let (a, b, w) = (DapFake::start(), DapFake::start(), DapFake::start());
    open_set(
        &mut fx.tab,
        "trio",
        vec![
            at(&dir, "acme-api", "api", a.port),
            at(&dir, "web", "web", w.port),
            at(&dir, "api-vscode", "api", b.port),
        ],
    );
    attach_all(&mut fx.tab, &[&a, &w, &b]);
    fx.tab.toggle_breakpoint(&server, 1);
    fx.tab.push_breakpoints_for(&server);
    fx.tab.toggle_breakpoint(&web_py, 3);
    fx.tab.push_breakpoints_for(&web_py);
    wait(&mut fx.tab, "every owner has its file", |_| {
        a.last_bps(&server) == Some(vec![1])
            && b.last_bps(&server) == Some(vec![1])
            && w.last_bps(&web_py) == Some(vec![3])
    });
    assert!(w.bps_for(&server).is_empty());
    assert!(a.bps_for(&web_py).is_empty() && b.bps_for(&web_py).is_empty());
    fx.tab.toggle_breakpoint(&other, 1);
    fx.tab.push_breakpoints_for(&other);
    assert_eq!(
        status(&fx.tab),
        format!(
            "breakpoint kept: {} is under no app of set trio",
            other.display()
        )
    );
    assert!([&a, &b, &w].iter().all(|f| f.bps_for(&other).is_empty()));
    assert_eq!(
        header(&fx.tab),
        "1 acme-api [attached]  2 web [attached]  3 api-vscode [attached]"
    );
}

/// Both tied programs restart (connection dropped, port closed, then
/// open again): each reattaches and gets the shared file's breakpoints
/// again - the front through the editor's `Initialized`, the other
/// through the set's.
#[test]
fn reattach_resends_to_both_tied_apps() {
    let mut fx = fixture("tied-reattach");
    let dir = fx.dir.clone();
    let server = dir.join("api/server.py");
    fs::write(&server, "a = 1\nb = 2\n").unwrap();
    let (a, b) = (DapFake::start(), DapFake::start());
    fx.tab.toggle_breakpoint(&server, 2);
    open_set(
        &mut fx.tab,
        "tied",
        vec![
            at(&dir, "acme-api", "api", a.port),
            at(&dir, "api-vscode", "api", b.port),
        ],
    );
    attach_all(&mut fx.tab, &[&a, &b]);
    assert_eq!((a.bps_for(&server).len(), b.bps_for(&server).len()), (1, 1));

    a.restart_down();
    b.restart_down();
    wait(&mut fx.tab, "both waiting", |t| {
        header(t) == "1 acme-api [waiting]  2 api-vscode [waiting]"
    });
    a.restart_up();
    b.restart_up();
    wait_ticking(&mut fx.tab, "both reattached and configured", |t| {
        link(t, 0) == Link::Attached
            && link(t, 1) == Link::Attached
            && a.count("configurationDone") == 2
            && b.count("configurationDone") == 2
    });
    assert_eq!(a.bps_for(&server), [vec![2], vec![2]]);
    assert_eq!(b.bps_for(&server), [vec![2], vec![2]]);
    assert_eq!(
        header(&fx.tab),
        "1 acme-api [attached]  2 api-vscode [attached]"
    );
}

/// `<leader> d u` continues the front app to the cursor: its one-shot
/// line goes to the front's debugger only, never to the app sharing its
/// root (which would stop there too).
#[test]
fn run_to_cursor_goes_to_the_front_app_only() {
    let mut fx = fixture("tied-oneshot");
    let dir = fx.dir.clone();
    let server = dir.join("api/server.py");
    fs::write(&server, "a = 1\nb = 2\nc = 3\nd = 4\n").unwrap();
    let (a, b) = (DapFake::start(), DapFake::start());
    fx.tab.toggle_breakpoint(&server, 1);
    open_set(
        &mut fx.tab,
        "tied",
        vec![
            at(&dir, "acme-api", "api", a.port),
            at(&dir, "api-vscode", "api", b.port),
        ],
    );
    attach_all(&mut fx.tab, &[&a, &b]);
    a.stop(&server, 1);
    wait(&mut fx.tab, "acme-api stopped at the line", |t| {
        matches!(t.dap_state, DapState::Stopped { .. })
            && active_path_row(t) == Some((server.clone(), 0))
    });
    fx.tab.active_buffer_mut().unwrap().jump_to(3, 0);
    feed(&mut fx.tab, " du");
    wait(&mut fx.tab, "the one-shot at acme-api", |_| {
        a.last_bps(&server) == Some(vec![1, 4])
    });
    assert!(
        b.bps_for(&server).iter().all(|l| !l.contains(&4)),
        "{:?}",
        b.bps_for(&server)
    );
}

#[path = "debug_set_ended_tests.rs"]
mod ended_tests;

#[path = "debug_set_close_tests.rs"]
mod close_tests;

#[path = "debug_set_output_tests.rs"]
mod output_tests;

#[path = "debug_project_tests.rs"]
mod project_tests;

#[path = "debug_native_tests.rs"]
mod native_tests;
