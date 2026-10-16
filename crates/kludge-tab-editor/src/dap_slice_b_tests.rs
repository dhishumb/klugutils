//! Debugger slice B (`docs/plans/debugger-slice-b.md`): the Variables
//! pane as a tree, `a` watch, `c` set a value, attach configs. The
//! session tests run a real adapter process - a Python 3 fake DAP adapter
//! over stdio, written to the test's temp dir (each prints `skipped: no
//! python3` and returns without one) - and wait on what the editor shows,
//! never on the clock (60 s is a hang catcher only).
use super::*;
use std::time::{Duration, Instant};

/// The fake adapter. `initialize` says `supportsSetVariable` unless the
/// script runs with `--no-set`; `launch` and `attach` are answered alike;
/// `configurationDone` and `continue` stop at a breakpoint. Scopes:
/// Locals (100), Globals (200). `variables` 100 -> `x = 42` (a leaf), `d`
/// (101, evaluateName `d`), `big` (102); 101 -> `k1`, `k2` (103); 102 ->
/// 300 items; 103 -> `deep`; 200 -> `g`. `setVariable` echoes the value
/// (type `int`, no children; the value `boom` fails) and `evaluate`
/// answers a set name's value, else `<expr|context|frameId>`.
const FAKE_DAP: &str = r#"
import json, sys

inp = sys.stdin.buffer
out = sys.stdout.buffer
seq = [0]
can_set = "--no-set" not in sys.argv

def send(msg):
    seq[0] += 1
    msg["seq"] = seq[0]
    body = json.dumps(msg).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body))
    out.write(body)
    out.flush()

def respond(req, body=None, success=True, message=None):
    msg = {"type": "response", "request_seq": req["seq"], "success": success,
           "command": req["command"], "body": body if body is not None else {}}
    if message is not None:
        msg["message"] = message
    send(msg)

def event(name, body=None):
    send({"type": "event", "event": name, "body": body if body is not None else {}})

def read():
    length = None
    while True:
        line = inp.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1])
    if length is None:
        return None
    return json.loads(inp.read(length))

def stop():
    event("stopped", {"reason": "breakpoint", "threadId": 1, "allThreadsStopped": True})

def var(name, value, ty, ref=0, ev=None):
    v = {"name": name, "value": value, "type": ty, "variablesReference": ref}
    if ev is not None:
        v["evaluateName"] = ev
    return v

values = {"x": "42"}
VARS = {
    100: lambda: [var("x", values["x"], "int"), var("d", "{...}", "dict", 101, "d"),
                  var("big", "[...]", "list", 102, "big")],
    101: lambda: [var("k1", "1", "int", 0, "d['k1']"), var("k2", "{...}", "dict", 103, "d['k2']")],
    102: lambda: [var(str(i), str(i), "int") for i in range(300)],
    103: lambda: [var("deep", "[1, 2]", "list")],
    200: lambda: [var("g", "1", "int")],
}

while True:
    req = read()
    if req is None:
        break
    if req.get("type") != "request":
        continue
    cmd = req.get("command")
    args = req.get("arguments") or {}
    if cmd == "initialize":
        respond(req, {"supportsSetVariable": can_set})
        event("initialized")
    elif cmd in ("launch", "attach"):
        respond(req)
    elif cmd == "setBreakpoints":
        respond(req, {"breakpoints": []})
    elif cmd == "configurationDone":
        respond(req)
        stop()
    elif cmd == "continue":
        respond(req, {"allThreadsContinued": True})
        stop()
    elif cmd == "threads":
        respond(req, {"threads": [{"id": 1, "name": "main"}]})
    elif cmd == "stackTrace":
        respond(req, {"stackFrames": [{"id": 7, "name": "main", "line": 1, "column": 1}],
                      "totalFrames": 1})
    elif cmd == "scopes":
        respond(req, {"scopes": [{"name": "Locals", "variablesReference": 100, "expensive": False},
                                 {"name": "Globals", "variablesReference": 200, "expensive": False}]})
    elif cmd == "variables":
        respond(req, {"variables": VARS.get(args.get("variablesReference"), lambda: [])()})
    elif cmd == "setVariable":
        if args.get("value") == "boom":
            respond(req, success=False, message="cannot set to boom")
        else:
            values[args.get("name")] = args.get("value")
            respond(req, {"value": args.get("value"), "type": "int", "variablesReference": 0})
    elif cmd == "evaluate":
        expr = args.get("expression")
        value = values.get(expr, "<%s|%s|%s>" % (expr, args.get("context"), args.get("frameId")))
        respond(req, {"result": value, "type": "str", "variablesReference": 0})
    elif cmd in ("disconnect", "terminate"):
        respond(req)
        break
    else:
        respond(req)
"#;

struct Fx {
    tab: EditorTab,
    dap: Arc<DapManager>,
    kv: Arc<kludge_storage::SqliteStore>,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        // The adapter goes with its session.
        self.tab.dap_terminate();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn have_python() -> bool {
    std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
}

/// An editor whose `debug` document launches the fake adapter three
/// ways: `fake` (a launch), `fake-noset` (an adapter without
/// `setVariable`), `fake-attach` (`request = "attach"`, no program); a
/// Python scratch buffer open, the trace in memory only.
fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-slice-b-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let adapter = dir.join("fake_dap.py");
    fs::write(&adapter, FAKE_DAP).unwrap();
    let adapter = format!("{:?}", adapter.display().to_string());
    let doc = format!(
        "trace = false\n\
         \n[[launch]]\nname = \"fake\"\nadapter = \"fake\"\n\
         program = \"/nonexistent/kludge-slice-b/app.py\"\nadapter_command = \"python3\"\n\
         adapter_args = [{adapter}]\n\
         \n[[launch]]\nname = \"fake-noset\"\nadapter = \"fake\"\n\
         program = \"/nonexistent/kludge-slice-b/app.py\"\nadapter_command = \"python3\"\n\
         adapter_args = [{adapter}, \"--no-set\"]\n\
         \n[[launch]]\nname = \"fake-attach\"\nadapter = \"fake\"\nrequest = \"attach\"\n\
         adapter_command = \"python3\"\nadapter_args = [{adapter}]\n\
         [launch.extra]\nconnect = {{ host = \"localhost\", port = 5678 }}\n"
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dap = Arc::new(DapManager::new(
        rt.handle().clone(),
        kludge_dap::DebugConfig::parse(&doc).unwrap(),
    ));
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv.clone(),
        Some(dap.clone()),
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    tab.registers = Registers::in_memory();
    tab.open_scratch_text("app", "x = 42\n", "py");
    tab.poll();
    tab.dap_output = ViewerPane::new(JsonDoc::empty("log"));
    Fx {
        tab,
        dap,
        kv,
        dir,
        _rt: rt,
    }
}

fn key_of(c: char) -> KeyEvent {
    if c.is_ascii_uppercase() {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT)
    } else {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
}

fn feed(tab: &mut EditorTab, keys: &str) {
    for c in keys.chars() {
        tab.handle_event(&Event::Key(key_of(c)));
    }
}

fn press(tab: &mut EditorTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn status(tab: &EditorTab) -> String {
    tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

/// The screen as text, one line per row.
fn screen(tab: &mut EditorTab, w: u16, h: u16) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    let buf = term
        .draw(|f| tab.render(f, f.area()))
        .unwrap()
        .buffer
        .clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Fx {
    /// `F5`, the named entry, `Enter`.
    fn launch(&mut self, name: &str) {
        press(&mut self.tab, KeyCode::F(5));
        let picker = self.tab.dap_picker.as_mut().expect("the launch picker");
        picker.cursor = picker
            .configs
            .iter()
            .position(|c| c.name == name)
            .expect("the launch entry");
        press(&mut self.tab, KeyCode::Enter);
        assert!(self.tab.dap_session.is_some(), "{}", status(&self.tab));
    }

    /// Poll until `done`; 60 s catches a hang, it is not the assertion.
    fn wait(&mut self, what: &str, done: impl Fn(&Fx) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            self.tab.poll();
            if done(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {what}; status {:?}; rows {:?}\n{}",
                status(&self.tab),
                self.names(),
                self.tab.dap_output.doc.text
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Stopped, the Locals in, the Variables pane focused.
    fn stopped_in_variables(&mut self, launch: &str) {
        self.launch(launch);
        self.wait("a stop with its locals", |f| {
            matches!(f.tab.dap_state, DapState::Stopped { .. }) && f.tab.dap_var_rows.len() == 3
        });
        feed(&mut self.tab, " dv");
        assert_eq!(self.tab.dap_pane_focus, DapPaneFocus::Variables);
        // Zoomed, so the whole title fits on a screen.
        feed(&mut self.tab, "z");
        assert!(self.tab.dap_pane_max);
    }

    /// The rows as `depth:name` (`depth:...N` for a tail).
    fn names(&self) -> Vec<String> {
        self.tab
            .dap_var_rows
            .iter()
            .map(|r| match r.more {
                Some(n) => format!("{}:...{n}", r.depth),
                None => format!("{}:{}", r.depth, r.var.name),
            })
            .collect()
    }

    fn cursor_name(&self) -> String {
        self.tab.dap_var_rows[self.tab.dap_var_cursor]
            .var
            .name
            .clone()
    }

    /// The requests kludge sent for `command` (the trace's `>>` lines).
    fn sent(&self, command: &str) -> Vec<String> {
        let want = format!("\"command\":\"{command}\"");
        self.dap
            .trace()
            .recent_lines(500)
            .into_iter()
            .filter(|l| l.contains(">>") && l.contains(&want))
            .collect()
    }
}

/// `l` on `d`: one `variables` request (a second `l` while it is out
/// sends nothing), `k1` / `k2` at depth 1 drawn under `- d` with their
/// markers; `l` on `k2` nests `deep`; `h` on `k1` goes to `d`; `h` on
/// `d` drops both levels; `Enter` expands and collapses.
#[test]
fn expand_a_variable_fetches_its_children_and_h_collapses() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("expand");
    fx.stopped_in_variables("fake");
    assert_eq!(fx.names(), ["0:x", "0:d", "0:big"]);
    let before = fx.sent("variables").len();
    // `l` on a leaf does nothing.
    feed(&mut fx.tab, "l");
    feed(&mut fx.tab, "jll");
    assert_eq!(fx.cursor_name(), "d");
    fx.wait("d's children", |f| f.tab.dap_var_rows.len() == 5);
    assert_eq!(fx.sent("variables").len(), before + 1);
    assert_eq!(fx.names(), ["0:x", "0:d", "1:k1", "1:k2", "0:big"]);
    let d = &fx.tab.dap_var_rows[1];
    assert!(d.expanded);
    assert_eq!(fx.tab.dap_var_rows[2].container, 101);
    assert_eq!(d.container, 100);
    let text = screen(&mut fx.tab, 200, 40);
    for want in [
        "- d :dict = {...}",
        "    k1 :int = 1",
        "  + k2 :dict = {...}",
        "+ big :list = [...]",
        "  x :int = 42",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    assert!(
        text.contains("| l expand | h collapse | c set | a watch | y copy"),
        "{text}"
    );

    // `l` on k2 nests a level deeper.
    feed(&mut fx.tab, "jjl");
    assert_eq!(fx.cursor_name(), "k2");
    fx.wait("k2's children", |f| f.tab.dap_var_rows.len() == 6);
    assert_eq!(
        fx.names(),
        ["0:x", "0:d", "1:k1", "1:k2", "2:deep", "0:big"]
    );
    assert!(screen(&mut fx.tab, 200, 40).contains("      deep :list = [1, 2]"));

    // `h` on k1: to its parent. `h` on d: d's whole subtree goes.
    feed(&mut fx.tab, "kh");
    assert_eq!(fx.cursor_name(), "d");
    feed(&mut fx.tab, "h");
    assert_eq!(fx.names(), ["0:x", "0:d", "0:big"]);
    assert!(!fx.tab.dap_var_rows[1].expanded);
    assert_eq!(fx.cursor_name(), "d");
    // `h` at depth 0 on a closed row: nothing.
    feed(&mut fx.tab, "h");
    assert_eq!(fx.cursor_name(), "d");

    // A collapse with the cursor below the subtree keeps it on its row.
    press(&mut fx.tab, KeyCode::Enter);
    fx.wait("d's children again", |f| f.tab.dap_var_rows.len() == 5);
    feed(&mut fx.tab, "G");
    assert_eq!(fx.cursor_name(), "big");
    feed(&mut fx.tab, "kkk");
    press(&mut fx.tab, KeyCode::Enter);
    assert_eq!(fx.names(), ["0:x", "0:d", "0:big"]);
    feed(&mut fx.tab, "G");
    assert_eq!(fx.cursor_name(), "big");
}

/// Past 200 children the rest are one `... N more` row, which `l`, `a`
/// and `c` ignore.
#[test]
fn a_large_child_list_is_capped() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("cap");
    fx.stopped_in_variables("fake");
    feed(&mut fx.tab, "Gl");
    fx.wait("big's children", |f| f.tab.dap_var_rows.len() == 3 + 201);
    let tail = &fx.tab.dap_var_rows[3 + 200];
    assert_eq!((tail.more, tail.depth), (Some(100), 1));
    assert_eq!(fx.tab.dap_var_rows[3 + 199].var.name, "199");
    feed(&mut fx.tab, "G");
    let rows = fx.tab.dap_var_rows.len();
    let watches = fx.tab.dap_watches.len();
    feed(&mut fx.tab, "lac");
    assert_eq!(fx.tab.dap_var_rows.len(), rows);
    assert_eq!(fx.tab.dap_watches.len(), watches);
    assert!(fx.tab.dap_var_edit.is_none());
    assert!(screen(&mut fx.tab, 200, 40).contains("    ... 100 more"));
}

/// `s` (another scope), a new stop and a frame change each rebuild the
/// list flat; the cursor is clamped.
#[test]
fn a_scope_switch_rebuilds_the_list_flat() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("scope");
    fx.stopped_in_variables("fake");
    feed(&mut fx.tab, "jl");
    fx.wait("d's children", |f| f.tab.dap_var_rows.len() == 5);
    feed(&mut fx.tab, "s");
    fx.wait("the globals", |f| f.tab.dap_var_rows.len() == 1);
    assert_eq!(fx.names(), ["0:g"]);
    assert_eq!(fx.tab.dap_var_rows[0].container, 200);
    feed(&mut fx.tab, "s");
    fx.wait("the locals, flat", |f| f.tab.dap_var_rows.len() == 3);
    assert!(fx.tab.dap_var_rows.iter().all(|r| !r.expanded));

    // A new stop: flat again, the cursor clamped to the last row.
    feed(&mut fx.tab, "jl");
    fx.wait("d's children", |f| f.tab.dap_var_rows.len() == 5);
    feed(&mut fx.tab, "G");
    assert_eq!(fx.tab.dap_var_cursor, 4);
    press(&mut fx.tab, KeyCode::F(5));
    fx.wait("the next stop's locals", |f| {
        matches!(f.tab.dap_state, DapState::Stopped { .. })
            && f.tab.dap_var_rows.len() == 3
            && !f.tab.dap_var_rows[1].expanded
    });
    assert_eq!(fx.tab.dap_var_cursor, 2);

    // A frame change (Enter in the Stack pane) does too.
    feed(&mut fx.tab, "kl");
    fx.wait("d's children", |f| f.tab.dap_var_rows.len() == 5);
    feed(&mut fx.tab, " df");
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Stack);
    press(&mut fx.tab, KeyCode::Enter);
    assert!(fx.tab.dap_var_rows.is_empty());
    fx.wait("the frame's locals", |f| f.tab.dap_var_rows.len() == 3);
}

/// `c` on `x`: the prompt holds the value, typing (`q`, the leader and
/// digits are text) and `Enter` send `setVariable` in the row's container;
/// the row reads the new value and type, a watch on `x` is evaluated
/// again; an expanded row collapses; an error is the status line (Error)
/// and an `!! error` line in the Output; `Esc` cancels.
#[test]
fn set_value_updates_the_row_and_the_watches() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("set");
    fx.stopped_in_variables("fake");
    feed(&mut fx.tab, "a");
    assert_eq!(status(&fx.tab), "watch added: x");
    fx.wait("the watch on x", |f| {
        f.tab.dap_watches.last().and_then(|w| w.value.as_deref()) == Some("42")
    });

    feed(&mut fx.tab, "c");
    let p = fx.tab.dap_var_edit.as_ref().expect("the prompt");
    assert_eq!((p.buf.as_str(), p.cursor, p.row), ("42", 2, 0));
    let text = screen(&mut fx.tab, 200, 40);
    assert!(text.contains(" set x  42"), "{text}");
    assert!(
        text.contains("| type value | Enter set | Esc cancel"),
        "{text}"
    );
    // `Esc`: nothing sent.
    press(&mut fx.tab, KeyCode::Esc);
    assert!(fx.tab.dap_var_edit.is_none());
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Variables);
    assert!(fx.sent("setVariable").is_empty());

    feed(&mut fx.tab, "c");
    press(&mut fx.tab, KeyCode::Backspace);
    press(&mut fx.tab, KeyCode::Backspace);
    feed(&mut fx.tab, "q 1");
    assert_eq!(fx.tab.dap_var_edit.as_ref().unwrap().buf, "q 1");
    assert!(!fx.tab.leader_pending && !fx.tab.leader_d_pending);
    press(&mut fx.tab, KeyCode::Home);
    press(&mut fx.tab, KeyCode::Delete);
    press(&mut fx.tab, KeyCode::Delete);
    press(&mut fx.tab, KeyCode::End);
    feed(&mut fx.tab, "7");
    assert_eq!(fx.tab.dap_var_edit.as_ref().unwrap().buf, "17");
    press(&mut fx.tab, KeyCode::Enter);
    assert!(fx.tab.dap_var_edit.is_none());
    fx.wait("the new value", |f| f.tab.dap_var_rows[0].var.value == "17");
    assert_eq!(status(&fx.tab), "x = 17");
    assert_eq!(fx.tab.dap_var_rows[0].var.ty.as_deref(), Some("int"));
    let sent = fx.sent("setVariable");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].contains("\"variablesReference\":100")
            && sent[0].contains("\"name\":\"x\"")
            && sent[0].contains("\"value\":\"17\""),
        "{sent:?}"
    );
    fx.wait("the watch refreshed", |f| {
        f.tab.dap_watches.last().and_then(|w| w.value.as_deref()) == Some("17")
    });

    // An expanded row collapses: its children are stale.
    feed(&mut fx.tab, "jl");
    fx.wait("d's children", |f| f.tab.dap_var_rows.len() == 5);
    feed(&mut fx.tab, "c");
    for _ in 0..5 {
        press(&mut fx.tab, KeyCode::Backspace);
    }
    feed(&mut fx.tab, "3");
    press(&mut fx.tab, KeyCode::Enter);
    fx.wait("d set", |f| f.tab.dap_var_rows.len() == 3);
    assert_eq!(fx.tab.dap_var_rows[1].var.value, "3");
    assert!(!fx.tab.dap_var_rows[1].expandable());

    // The adapter's error.
    feed(&mut fx.tab, "c");
    press(&mut fx.tab, KeyCode::Backspace);
    feed(&mut fx.tab, "boom");
    press(&mut fx.tab, KeyCode::Enter);
    fx.wait("the error", |f| status(&f.tab) == "d: cannot set to boom");
    assert!(matches!(fx.tab.status, Some((_, StatusKind::Error))));
    fx.wait("the error line", |f| {
        f.tab
            .dap_output
            .doc
            .text
            .contains("!! error   set d -> cannot set to boom")
    });
    assert_eq!(fx.tab.dap_var_rows[1].var.value, "3");
}

/// An adapter without `supportsSetVariable`: `c` is one status line, no
/// prompt and no request; the title has no `c set`.
#[test]
fn set_value_needs_adapter_support() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("noset");
    fx.stopped_in_variables("fake-noset");
    assert!(!fx.tab.dap_caps.set_variable);
    feed(&mut fx.tab, "c");
    assert_eq!(status(&fx.tab), "dap: this adapter cannot set variables");
    assert!(fx.tab.dap_var_edit.is_none());
    assert!(fx.sent("setVariable").is_empty());
    let text = screen(&mut fx.tab, 200, 40);
    assert!(
        text.contains("| l expand | h collapse | a watch |"),
        "{text}"
    );
    assert!(!text.contains("c set"), "{text}");
}

/// `a` on `d` watches its evaluateName `d`, on `k1` `d['k1']`; again on
/// `d`: already watching. Saved like any watch.
#[test]
fn a_variable_row_becomes_a_watch() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("watch");
    fx.stopped_in_variables("fake");
    feed(&mut fx.tab, "ja");
    assert_eq!(status(&fx.tab), "watch added: d");
    feed(&mut fx.tab, "l");
    fx.wait("d's children", |f| f.tab.dap_var_rows.len() == 5);
    feed(&mut fx.tab, "ja");
    assert_eq!(status(&fx.tab), "watch added: d['k1']");
    feed(&mut fx.tab, "ka");
    assert_eq!(status(&fx.tab), "dap: already watching d");
    let exprs: Vec<&str> = fx.tab.dap_watches.iter().map(|w| w.expr.as_str()).collect();
    assert_eq!(exprs, ["d", "d['k1']"]);
    assert_eq!(
        load_watches(&*fx.kv),
        vec!["d".to_string(), "d['k1']".to_string()]
    );
    fx.wait("the watch values", |f| {
        f.tab.dap_watches[1].value.as_deref() == Some("<d['k1']|watch|7>")
    });
}

/// A `request = "attach"` entry: ` attach` on its picker row, the panel
/// reads `attaching...` until the adapter is up, the adapter gets
/// `attach` (not `launch`), and S-F5 disconnects with `terminateDebuggee:
/// false`; `<leader> d r` attaches again. A launch's stop still kills.
#[test]
fn an_attach_config_sends_attach_and_stop_disconnects_without_killing() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("attach");
    press(&mut fx.tab, KeyCode::F(5));
    let text = screen(&mut fx.tab, 120, 40);
    assert!(text.contains("fake-attach attach"), "{text}");
    assert!(!text.contains("fake attach"), "{text}");
    press(&mut fx.tab, KeyCode::Esc);

    fx.launch("fake-attach");
    assert!(matches!(fx.tab.dap_state, DapState::Initializing));
    assert_eq!(
        fx.tab.dap_panel_title(false),
        "debug | attaching... | console | <leader> d t focus | <leader> o hide"
    );
    press(&mut fx.tab, KeyCode::F(5));
    assert_eq!(
        status(&fx.tab),
        "dap: still attaching - S-F5 (or <leader> d s) stops it"
    );
    fx.wait("the stop", |f| {
        matches!(f.tab.dap_state, DapState::Stopped { .. }) && f.tab.dap_var_rows.len() == 3
    });
    let attach = fx.sent("attach");
    assert_eq!(attach.len(), 1, "{attach:?}");
    assert!(
        attach[0].contains("\"request\":\"attach\"") && !attach[0].contains("\"program\""),
        "{attach:?}"
    );
    assert!(attach[0].contains("\"connect\":{"), "{attach:?}");
    assert!(fx.sent("launch").is_empty());

    // `<leader> d r`: disconnect (the program lives on), attach again.
    feed(&mut fx.tab, " dr");
    fx.wait("the second attach", |f| {
        f.sent("attach").len() == 2 && matches!(f.tab.dap_state, DapState::Stopped { .. })
    });
    tab_stop(&mut fx);
    fx.wait("the disconnects", |f| f.sent("disconnect").len() == 2);
    for d in fx.sent("disconnect") {
        assert!(d.contains("\"terminateDebuggee\":false"), "{d}");
    }

    // A launch's stop still ends the program.
    fx.launch("fake");
    fx.wait("the launch's stop", |f| {
        matches!(f.tab.dap_state, DapState::Stopped { .. })
    });
    assert_eq!(fx.sent("launch").len(), 1);
    tab_stop(&mut fx);
    fx.wait("the third disconnect", |f| f.sent("disconnect").len() == 3);
    let last = fx.sent("disconnect").pop().unwrap();
    assert!(last.contains("\"terminateDebuggee\":true"), "{last}");
}

/// S-F5.
fn tab_stop(fx: &mut Fx) {
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::SHIFT,
    )));
    assert!(matches!(fx.tab.dap_state, DapState::Idle));
}

/// `?` in the Variables pane lists expand, collapse, set and watch, and
/// so does the debug help section; the prompt draws on the pane's bottom
/// row with the terminal cursor after the value.
#[test]
fn help_here_lists_expand_set_and_watch() {
    let mut fx = fixture("here-vars");
    let tab = &mut fx.tab;
    tab.dap_panel_open = true;
    feed(tab, " dv");
    let here = tab.help_here();
    assert_eq!(here.title, "Here: debug variables");
    let keys: Vec<&str> = here.bindings.iter().map(|(k, _)| *k).collect();
    for k in ["l / Enter", "h", "c", "a", "y / Y", "s"] {
        assert!(keys.contains(&k), "{k} missing: {keys:?}");
    }
    let help: Vec<&str> = tab
        .help_sections()
        .into_iter()
        .flat_map(|s| s.bindings.into_iter().map(|(k, _)| k))
        .collect();
    for k in [
        "l / Enter (variables)",
        "h (variables)",
        "c (variables)",
        "a (variables)",
    ] {
        assert!(help.contains(&k), "{k} missing from ? help");
    }
    // No capital key but the list's `G` and the copy-all `Y`.
    for k in &keys {
        assert!(
            !k.split([' ', '/']).any(|w| w.len() == 1
                && w.chars().all(|c| c.is_ascii_uppercase())
                && w != "G"
                && w != "Y"),
            "a capital key: {k}"
        );
    }

    tab.show_sample_debug_variables();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
    let buf = term
        .draw(|f| tab.render(f, f.area()))
        .unwrap()
        .buffer
        .clone();
    let cursor = term.get_cursor_position().unwrap();
    let row: String = (0..buf.area.width)
        .map(|x| buf[(x, cursor.y)].symbol().to_string())
        .collect();
    assert!(row.contains(" set x  7"), "{row}");
    assert_eq!(buf[(cursor.x - 1, cursor.y)].symbol(), "7");
    assert_eq!(tab.help_here().title, "Here: debug variables");
    // A paste goes into the prompt at the cursor.
    tab.handle_event(&Event::Paste("0\nignored".into()));
    assert_eq!(tab.dap_var_edit.as_ref().unwrap().buf, "70");
    press(tab, KeyCode::Esc);
    assert!(tab.dap_var_edit.is_none());
}
