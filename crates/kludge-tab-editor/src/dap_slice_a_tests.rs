//! Debugger slice A (`docs/plans/debugger-slice-a.md`): evaluate at the
//! cursor, the Output pane's REPL line, pause / restart, the exception
//! text, run to cursor. The session tests run a real adapter process - a
//! Python 3 fake DAP adapter over stdio, written to the test's temp dir
//! (each prints `skipped: no python3` and returns without one) - and
//! wait on what the editor shows, never on the clock (60 s is a hang
//! catcher only).
use super::*;
use std::time::{Duration, Instant};

/// The fake adapter: every request answered with success. `launch`'s
/// `fakeStop` picks what `configurationDone` does - `breakpoint` stops,
/// `exception` stops on an exception (text + description), `run` keeps
/// running. `continue` stops again (the next breakpoint), `pause` stops
/// with reason pause; `evaluate` answers `<expr|context|frameId>` (type
/// `str`), `boom` fails; `exceptionInfo` answers with a two-line stack.
const FAKE_DAP: &str = r#"
import json, sys

inp = sys.stdin.buffer
out = sys.stdout.buffer
seq = [0]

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

def stop(reason, **extra):
    body = {"reason": reason, "threadId": 1, "allThreadsStopped": True}
    body.update(extra)
    event("stopped", body)

mode = "breakpoint"
program = None
while True:
    req = read()
    if req is None:
        break
    if req.get("type") != "request":
        continue
    cmd = req.get("command")
    args = req.get("arguments") or {}
    if cmd == "initialize":
        respond(req, {"supportsExceptionInfoRequest": True})
        event("initialized")
    elif cmd == "launch":
        mode = args.get("fakeStop", "breakpoint")
        program = args.get("program")
        respond(req)
    elif cmd == "setBreakpoints":
        lines = [b.get("line") for b in args.get("breakpoints", [])]
        respond(req, {"breakpoints": [{"verified": True, "line": l} for l in lines]})
    elif cmd == "configurationDone":
        respond(req)
        if mode == "exception":
            stop("exception", description="Exception raised", text="ValueError: bad value")
        elif mode == "breakpoint":
            stop("breakpoint")
    elif cmd == "continue":
        respond(req, {"allThreadsContinued": True})
        stop("breakpoint")
    elif cmd == "pause":
        respond(req)
        stop("pause")
    elif cmd == "threads":
        respond(req, {"threads": [{"id": 1, "name": "main"}]})
    elif cmd == "stackTrace":
        respond(req, {"stackFrames": [{"id": 7, "name": "main", "line": 1, "column": 1,
                                        "source": {"path": program}}], "totalFrames": 1})
    elif cmd == "scopes":
        respond(req, {"scopes": [{"name": "Locals", "variablesReference": 1,
                                  "expensive": False}]})
    elif cmd == "variables":
        respond(req, {"variables": [{"name": "x", "value": "42", "variablesReference": 0}]})
    elif cmd == "evaluate":
        expr = args.get("expression")
        if expr == "boom":
            respond(req, success=False, message="name 'boom' is not defined")
        else:
            value = "<%s|%s|%s>" % (expr, args.get("context"), args.get("frameId"))
            respond(req, {"result": value, "type": "str", "variablesReference": 0})
    elif cmd == "exceptionInfo":
        respond(req, {"exceptionId": "ValueError", "description": "bad value",
                      "breakMode": "always",
                      "details": {"stackTrace": "  File \"app.py\", line 3, in <module>\n"
                                                "    raise ValueError('bad value')"}})
    elif cmd in ("disconnect", "terminate"):
        respond(req)
        break
    else:
        respond(req)
"#;

/// The scratch buffer's text: a chain, an index, a name that fails.
const SOURCE: &str = "self.user.name = a[0].b\nprint(self.user)\nboom()\n";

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

/// An editor with a debugger whose `debug` document launches the fake
/// adapter three ways (`fake`, `fake-exc`, `fake-run`), a Python scratch
/// buffer open, the trace in memory only.
fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-slice-a-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let adapter = dir.join("fake_dap.py");
    fs::write(&adapter, FAKE_DAP).unwrap();
    let mut doc = String::from("trace = false\n");
    for (launch, stop) in [
        ("fake", "breakpoint"),
        ("fake-exc", "exception"),
        ("fake-run", "run"),
    ] {
        doc.push_str(&format!(
            "\n[[launch]]\nname = \"{launch}\"\nadapter = \"fake\"\n\
             program = \"/nonexistent/kludge-slice-a/app.py\"\nadapter_command = \"python3\"\n\
             adapter_args = [{adapter:?}]\n\n[launch.extra]\nfakeStop = \"{stop}\"\n",
            adapter = adapter.display().to_string(),
        ));
    }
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
    tab.open_scratch_text("app", SOURCE, "py");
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
                "never saw {what}; status {:?}\n{}",
                status(&self.tab),
                self.output()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Stopped with the stack in (the top frame's id known).
    fn wait_stopped(&mut self) {
        self.wait("a stop with its stack", |f| {
            matches!(f.tab.dap_state, DapState::Stopped { .. }) && !f.tab.dap_stack.is_empty()
        });
    }

    fn output(&self) -> String {
        self.tab.dap_output.doc.text.clone()
    }

    /// The requests kludge sent, in order (the trace's `>>` lines).
    fn sent(&self, command: &str) -> Vec<String> {
        let want = format!("\"command\":\"{command}\"");
        self.dap
            .trace()
            .recent_lines(500)
            .into_iter()
            .filter(|l| l.contains(">>") && l.contains(&want))
            .collect()
    }

    fn cursor_to(&mut self, row: usize, col: usize) {
        self.tab.active_buffer_mut().unwrap().jump_to(row, col);
    }
}

/// `self.user.name` from its middle; `a[0].b` stops at `[` (and at the
/// `.` after `]`); `->` joins too; a cursor past the last word finds
/// nothing.
#[test]
fn dotted_chain_under_cursor() {
    let at =
        |s: &str, col: usize| dap_actions::dotted_chain_at(&s.chars().collect::<Vec<_>>(), col);
    let line = "    x = self.user.name(1)";
    for col in [8, 12, 13, 15, 19, 21] {
        assert_eq!(at(line, col), "self.user.name", "col {col}");
    }
    assert_eq!(at(line, 4), "x");
    // Before a word (the spaces): the next one, as `word_under_cursor`.
    assert_eq!(at(line, 0), "x");
    assert_eq!(at("a[0].b", 0), "a");
    assert_eq!(at("a[0].b", 5), "b");
    assert_eq!(at("n = obj->next->val;", 6), "obj->next->val");
    assert_eq!(at("x.", 0), "x");
    assert_eq!(at("f(x)  ", 4), "");
    assert_eq!(dap_actions::title_text("a\nb   c", 40), "a b c");
    assert_eq!(dap_actions::title_text("abcdefghij", 8), "abcde...");
    assert_eq!(
        dap_actions::status_text("a = {\n  1\n}  (dict)", 80),
        "a = {   1 }  (dict)"
    );
}

/// `<leader> d e`: the dotted name (then a visual selection) evaluated
/// in the top frame (`hover`), the value and type on the status line and
/// a note in the Output; a second press on the same pending expression
/// sends nothing; an error is the adapter's message. `d a` adds it as a
/// saved watch.
#[test]
fn evaluate_at_cursor_shows_the_value() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("eval");
    feed(&mut fx.tab, " de");
    assert_eq!(status(&fx.tab), "dap: evaluate needs a stopped program");

    fx.launch("fake");
    fx.wait_stopped();
    assert!(
        fx.tab
            .dap_panel_title(false)
            .contains("stopped (Breakpoint")
    );
    fx.cursor_to(0, 6);
    // Twice before the answer: one request.
    feed(&mut fx.tab, " de");
    assert_eq!(status(&fx.tab), "dap: evaluating self.user.name...");
    feed(&mut fx.tab, " de");
    let want = "self.user.name = <self.user.name|hover|7>  (str)";
    fx.wait("the hover value", |f| status(&f.tab) == want);
    assert_eq!(fx.sent("evaluate").len(), 1, "{:?}", fx.sent("evaluate"));
    assert!(matches!(fx.tab.status, Some((_, StatusKind::Info))));
    fx.wait("the note", |f| {
        f.tab
            .dap_output
            .doc
            .text
            .contains("!! note    = self.user.name -> <self.user.name|hover|7>")
    });

    // A visual selection is the expression (and visual mode ends).
    fx.cursor_to(0, 17);
    feed(&mut fx.tab, "vlll de");
    fx.wait("the selection's value", |f| {
        status(&f.tab).starts_with("a[0] = <a[0]|hover|7>")
    });
    assert!(fx.tab.is_normal_mode());

    // The adapter's error, in the error colour's prefix.
    fx.cursor_to(2, 0);
    feed(&mut fx.tab, " de");
    fx.wait("the error", |f| {
        status(&f.tab) == "boom: name 'boom' is not defined"
    });
    assert!(matches!(fx.tab.status, Some((_, StatusKind::Error))));
    fx.wait("the error note", |f| {
        f.tab
            .dap_output
            .doc
            .text
            .contains("!! error   = boom -> name 'boom' is not defined")
    });

    // `d a`: a watch, saved, evaluated now.
    fx.cursor_to(1, 8);
    feed(&mut fx.tab, " da");
    assert_eq!(status(&fx.tab), "dap: watching self.user");
    assert_eq!(
        fx.tab.dap_watches.last().map(|w| w.expr.as_str()),
        Some("self.user")
    );
    assert_eq!(load_watches(&*fx.kv), vec!["self.user".to_string()]);
    fx.wait("the watch value", |f| {
        f.tab.dap_watches.last().and_then(|w| w.value.as_deref()) == Some("<self.user|watch|7>")
    });
    feed(&mut fx.tab, " da");
    assert_eq!(status(&fx.tab), "dap: already watching self.user");
    assert_eq!(fx.tab.dap_watches.len(), 1);
}

/// `:` in the Output pane: `> expr` and the value append (`repl`
/// context, the top frame), an error too; `Up` / `Down` walk the
/// history; `q`, the leader and `j` / `k` are text; `Esc` closes the
/// line and leaves the pane focused; 50 lines are kept.
#[test]
fn repl_line_evaluates_and_keeps_history() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("repl");
    fx.launch("fake");
    fx.wait_stopped();
    feed(&mut fx.tab, " dt");
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    feed(&mut fx.tab, ":");
    assert!(fx.tab.dap_repl.is_some());
    assert_eq!(
        fx.tab.dap_panel_title(true),
        "debug | stopped (Breakpoint :1) | repl | Enter eval | Up Down history | Esc"
    );
    feed(&mut fx.tab, "x.y");
    press(&mut fx.tab, KeyCode::Enter);
    assert_eq!(fx.tab.dap_repl.as_ref().map(|p| p.buf.as_str()), Some(""));
    fx.wait("the repl value", |f| {
        let text = &f.tab.dap_output.doc.text;
        text.contains("!! note    > x.y") && text.contains("!! note    <x.y|repl|7>")
    });
    feed(&mut fx.tab, "boom");
    press(&mut fx.tab, KeyCode::Enter);
    fx.wait("the repl error", |f| {
        f.tab
            .dap_output
            .doc
            .text
            .contains("!! error   name 'boom' is not defined")
    });
    feed(&mut fx.tab, "jk");
    press(&mut fx.tab, KeyCode::Enter);
    fx.wait("jk", |f| f.tab.dap_output.doc.text.contains("<jk|repl|7>"));

    let buf = |fx: &Fx| fx.tab.dap_repl.as_ref().unwrap().buf.clone();
    feed(&mut fx.tab, "dra");
    for want in ["jk", "boom", "x.y", "x.y"] {
        press(&mut fx.tab, KeyCode::Up);
        assert_eq!(buf(&fx), want);
    }
    for want in ["boom", "jk", "dra"] {
        press(&mut fx.tab, KeyCode::Down);
        assert_eq!(buf(&fx), want);
    }
    // Text, not keys: `q` does not leave, the leader is a space.
    feed(&mut fx.tab, "q 1");
    assert_eq!(buf(&fx), "draq 1");
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    assert!(!fx.tab.leader_pending && !fx.tab.leader_d_pending);
    press(&mut fx.tab, KeyCode::Esc);
    assert!(fx.tab.dap_repl.is_none());
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);

    // 50 lines kept, the oldest go.
    feed(&mut fx.tab, ":");
    for i in 0..52 {
        feed(&mut fx.tab, &format!("e{i}"));
        press(&mut fx.tab, KeyCode::Enter);
    }
    assert_eq!(fx.tab.dap_repl_history.len(), 50);
    assert_eq!(fx.tab.dap_repl_history[0], "e2");
}

/// `<leader> d h` pauses only a running program; the stop arrives as
/// any stop does (reason pause).
#[test]
fn pause_is_a_no_op_unless_running() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("pause");
    feed(&mut fx.tab, " dh");
    assert_eq!(status(&fx.tab), "dap: nothing to pause");
    assert!(fx.sent("pause").is_empty());

    fx.launch("fake-run");
    fx.wait("running", |f| matches!(f.tab.dap_state, DapState::Running));
    feed(&mut fx.tab, " dh");
    assert_eq!(status(&fx.tab), "dap: pausing...");
    fx.wait("the pause stop", |f| {
        matches!(
            &f.tab.dap_state,
            DapState::Stopped {
                reason: StoppedReason::Pause,
                ..
            }
        )
    });
    assert_eq!(fx.sent("pause").len(), 1);
    feed(&mut fx.tab, " dh");
    assert_eq!(status(&fx.tab), "dap: nothing to pause");
    assert_eq!(fx.sent("pause").len(), 1);
}

/// `<leader> d r`: nothing remembered - says F5; with a session, it ends
/// and the same config launches again once the Terminated is in (the
/// panel stays open, the Output marks it).
#[test]
fn restart_relaunches_the_last_config() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("restart");
    feed(&mut fx.tab, " dr");
    assert_eq!(
        status(&fx.tab),
        "dap: nothing to restart - F5 picks a launch"
    );

    fx.launch("fake");
    fx.wait_stopped();
    assert_eq!(fx.sent("launch").len(), 1);
    let generation = fx.tab.dap_session_gen;
    feed(&mut fx.tab, " dr");
    assert_eq!(status(&fx.tab), "dap: restarting fake...");
    assert!(fx.tab.dap_restart_pending);
    fx.wait("the relaunch", |f| f.tab.dap_session_gen == generation + 1);
    assert!(!fx.tab.dap_restart_pending);
    assert!(
        status(&fx.tab).starts_with("dap: launching fake"),
        "{}",
        status(&fx.tab)
    );
    fx.wait_stopped();
    let launches = fx.sent("launch");
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(
        launches.iter().all(|l| l.contains("\"name\":\"fake\"")),
        "{launches:?}"
    );
    assert!(fx.sent("disconnect").len() == 1);
    assert!(fx.tab.dap_panel_open);
    assert!(fx.output().contains("!! note    --- restart ---"));

    // With the session gone, `d r` launches at once.
    fx.tab.dap_terminate();
    feed(&mut fx.tab, " dr");
    assert!(fx.tab.dap_session.is_some());
    fx.wait_stopped();
    assert_eq!(fx.sent("launch").len(), 3);
}

/// An exception stop: the event's text in the title and in the Output
/// (the error prefix), then `exceptionInfo`'s id, description and stack
/// lines; another reason keeps the plain title.
#[test]
fn an_exception_stop_names_the_exception() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("exception");
    fx.launch("fake-exc");
    fx.wait_stopped();
    let title = fx.tab.dap_panel_title(false);
    assert!(
        title.starts_with("debug | stopped (exception: ValueError: bad value - Exception raised"),
        "{title}"
    );
    fx.wait("the exception info", |f| {
        f.tab
            .dap_output
            .doc
            .text
            .contains("raise ValueError('bad value')")
    });
    let errors: Vec<String> = fx
        .output()
        .lines()
        .filter(|l| l.contains("!! error   "))
        .map(|l| l.split("!! error   ").nth(1).unwrap_or("").to_string())
        .collect();
    assert_eq!(
        errors,
        [
            "exception: ValueError: bad value - Exception raised",
            "exception info: ValueError: bad value",
            "  File \"app.py\", line 3, in <module>",
            "    raise ValueError('bad value')",
        ],
        "{}",
        fx.output()
    );
    assert_eq!(fx.sent("exceptionInfo").len(), 1);

    // A breakpoint stop's text is not an exception.
    fx.tab.apply_dap_event(DapEvent::Stopped {
        reason: StoppedReason::Breakpoint,
        thread_id: 1,
        file: None,
        line: None,
        description: Some("Paused on breakpoint".into()),
        text: None,
    });
    assert!(
        fx.tab
            .dap_panel_title(false)
            .starts_with("debug | stopped (Breakpoint")
    );
    // An exception stop without text takes `exceptionInfo`'s.
    fx.tab.apply_dap_event(DapEvent::Stopped {
        reason: StoppedReason::Exception,
        thread_id: 1,
        file: None,
        line: None,
        description: None,
        text: None,
    });
    assert!(
        fx.tab
            .dap_panel_title(false)
            .starts_with("debug | stopped (Exception")
    );
    fx.tab.apply_dap_event(DapEvent::ExceptionInfo {
        id: "KeyError".into(),
        description: Some("'k'".into()),
        stack: None,
    });
    assert!(
        fx.tab
            .dap_panel_title(false)
            .starts_with("debug | stopped (exception: KeyError: 'k'")
    );
}

/// `<leader> d u`: a one-shot breakpoint on the cursor line goes to the
/// adapter with the file's breakpoints (not persisted, not in the gutter),
/// then continue; the next stop removes it. On a line with a breakpoint
/// it just continues.
#[test]
fn run_to_cursor_sets_a_one_shot_breakpoint_and_clears_it() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut fx = fixture("run-to");
    feed(&mut fx.tab, " du");
    assert_eq!(
        status(&fx.tab),
        "dap: run to cursor needs a stopped program"
    );

    fx.launch("fake");
    fx.wait_stopped();
    let path = fx.tab.active_buffer().unwrap().path.clone();
    let continues = fx.sent("continue").len();
    fx.cursor_to(2, 0);
    feed(&mut fx.tab, " du");
    assert_eq!(fx.tab.dap_oneshot, Some((path.clone(), 3)));
    assert_eq!(status(&fx.tab), "dap: running to [app]:3");
    assert!(
        !fx.tab.breakpoints.contains_key(&path),
        "not a user breakpoint"
    );
    assert!(
        !load_breakpoints(&*fx.kv).contains_key(&path),
        "not persisted"
    );
    assert!(
        fx.tab.active_buffer().unwrap().dap_breakpoints.is_empty(),
        "not in the gutter"
    );
    fx.wait("the one-shot sent, then continue", |f| {
        f.sent("continue").len() == continues + 1
    });
    // The one-shot went out before the continue.
    let sent = fx.dap.trace().recent_lines(500);
    let at = |pred: &dyn Fn(&str) -> bool| sent.iter().rposition(|l| l.contains(">>") && pred(l));
    let set = at(&|l| l.contains("\"command\":\"setBreakpoints\"") && l.contains("\"lines\":[3]"));
    let cont = at(&|l| l.contains("\"command\":\"continue\""));
    assert!(set.is_some() && set < cont, "{sent:#?}");

    // The next stop spends it: flushed again without the line.
    fx.wait("the one-shot gone", |f| f.tab.dap_oneshot.is_none());
    fx.wait_stopped();
    let sent = fx.dap.trace().recent_lines(500);
    let last_set = sent
        .iter()
        .rev()
        .find(|l| l.contains(">>") && l.contains("\"command\":\"setBreakpoints\""))
        .unwrap();
    assert!(last_set.contains("\"lines\":[]"), "{last_set}");

    // A breakpoint already on the line: continue only.
    fx.cursor_to(1, 0);
    press(&mut fx.tab, KeyCode::F(9));
    assert!(fx.tab.breakpoints[&path].contains_key(&2));
    fx.wait("F9's breakpoint sent", |f| {
        f.sent("setBreakpoints")
            .last()
            .is_some_and(|l| l.contains("\"lines\":[2]"))
    });
    let sets = fx.sent("setBreakpoints").len();
    let continues = fx.sent("continue").len();
    feed(&mut fx.tab, " du");
    assert_eq!(fx.tab.dap_oneshot, None);
    fx.wait("continue", |f| f.sent("continue").len() == continues + 1);
    assert_eq!(fx.sent("setBreakpoints").len(), sets);
}

/// The five chords are on the tree (and so the `<leader> d` sheet), all
/// lowercase, with the status hint and `?` naming them.
#[test]
fn the_leader_tree_lists_the_new_keys() {
    let tree: Vec<(&str, &str)> = LEADER_TREE.to_vec();
    for (chord, desc) in [
        ("d e", "evaluate at cursor"),
        ("d a", "watch expression at cursor"),
        ("d h", "pause (halt)"),
        ("d r", "restart session"),
        ("d u", "run to cursor"),
    ] {
        assert!(tree.contains(&(chord, desc)), "{chord} missing");
        assert!(!chord.chars().any(|c| c.is_ascii_uppercase()));
    }
    let sheet = leader_sheet(' ', false, &["d"]);
    for key in ["e", "a", "h", "r", "u"] {
        assert!(
            sheet.entries.iter().any(|e| e.key == key),
            "{key} not on the sheet"
        );
    }
    let mut fx = fixture("tree");
    feed(&mut fx.tab, " d");
    let hint = status(&fx.tab);
    for part in ["e eval", "a watch", "h pause", "r restart", "u run to"] {
        assert!(hint.contains(part), "{part}: {hint}");
    }
    press(&mut fx.tab, KeyCode::Esc);
    let help: Vec<&str> = fx
        .tab
        .help_sections()
        .into_iter()
        .flat_map(|s| s.bindings.into_iter().map(|(k, _)| k))
        .collect();
    for k in [
        "<leader> d e",
        "<leader> d a",
        "<leader> d h",
        "<leader> d r",
        "<leader> d u",
        ": (output)",
    ] {
        assert!(help.contains(&k), "{k} missing from ? help");
    }
}

/// `?` in the Output pane lists `:`; with the line open it is its own
/// Here state.
#[test]
fn help_here_lists_repl() {
    let mut fx = fixture("here-repl");
    let tab = &mut fx.tab;
    tab.dap_panel_open = true;
    feed(tab, " dt");
    let here = tab.help_here();
    assert_eq!(here.title, "Here: debug output");
    assert!(
        here.bindings.iter().any(|(k, _)| *k == ":"),
        "{:?}",
        here.bindings
    );
    feed(tab, ":");
    let here = tab.help_here();
    assert_eq!(here.title, "Here: debug repl");
    let keys: Vec<&str> = here.bindings.iter().map(|(k, _)| *k).collect();
    for k in ["Enter", "Up / Down", "Esc"] {
        assert!(keys.contains(&k), "{k} missing: {keys:?}");
    }
    // The line is the pane's bottom row and holds the terminal cursor.
    feed(tab, "x");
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
    assert!(row.contains(" >  x"), "{row}");
    assert_eq!(buf[(cursor.x - 1, cursor.y)].symbol(), "x");
    // No session: the line says so in the Output.
    press(tab, KeyCode::Enter);
    tab.poll();
    assert!(tab.dap_output.doc.text.contains("!! note    > x"));
    assert!(
        tab.dap_output
            .doc
            .text
            .contains("!! error   repl: no debug session - F5 launches one")
    );
    press(tab, KeyCode::Esc);
    assert_eq!(tab.help_here().title, "Here: debug output");
}
