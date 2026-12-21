//! A request's Profile pane with real programs, no window: when it shows
//! samples, and what it says when it cannot (the owner's report of
//! 0.8.0: "profiling still does not show"). For each case the pane is
//! built as the window builds it ([`SessionView::call_pane_text`]) and
//! printed, so a run shows exactly what the owner would read:
//!
//! - Python started under earwig (its agent loaded): profiling the next
//!   calls (`p`, the pane's button, `:profile on`) gives the next call
//!   its Python functions; before that the pane says how to turn it on;
//! - Python earwig did not start (attached): the pane says why it cannot
//!   and what makes it work, and turning profiling on says so too;
//! - Node with its inspector open (`--inspect`), attached: samples;
//! - Node without it, attached: why not, and what makes it work.
//!
//! ```sh
//! cargo test -p earwig --test profile_pane_live -- --nocapture --test-threads=1
//! ```
//!
//! Each test prints why and passes when it cannot run here (no Python
//! 3.8+, no node). Every process a test starts is ended by the test.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use earwig_core::inproc::InProcessOptions;
use earwig_core::{Flow, FlowKind, Session, SessionOptions};
use earwig_ui::SessionView;

/// One program at a time: they share ports and CPU, and a profile
/// window must not starve another.
static ONE: Mutex<()> = Mutex::new(());

fn skip(why: &str) {
    println!("SKIPPED: {why}");
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("earwig-pane-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A Python 3.8+ interpreter's real executable.
fn python() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("EARWIG_TEST_PYTHON") {
        candidates.push(p.into());
    }
    candidates.push("python3".into());
    for c in candidates {
        let Ok(out) = Command::new(&c)
            .args([
                "-c",
                "import sys; print(sys.version_info >= (3, 8)); print(sys.executable)",
            ])
            .output()
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut lines = text.lines();
        if lines.next() == Some("True")
            && let Some(exe) = lines.next()
        {
            return Some(exe.into());
        }
    }
    None
}

fn node() -> Option<PathBuf> {
    let out = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !p.is_empty()).then(|| p.into())
}

/// A small API: `/health`, and `/work` that spends about 300 ms in
/// Python functions of its own.
const PY_APP: &str = r#"
import json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

def fib_for_earwig(n):
    return n if n < 2 else fib_for_earwig(n - 1) + fib_for_earwig(n - 2)

def work_for_earwig():
    end = time.time() + 0.3
    value = 0
    while time.time() < end:
        value += fib_for_earwig(15)
    return value

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        value = work_for_earwig() if self.path.startswith("/work") else 0
        out = json.dumps({"value": value}).encode()
        self.send_response(200)
        self.send_header("content-length", str(len(out)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(out)
    def log_message(self, *a):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("listening on %d" % server.server_address[1], flush=True)
server.serve_forever()
"#;

/// The same for Node: `/work` spends about 300 ms in JavaScript.
const NODE_APP: &str = r#"
const http = require("http");
function node_work_for_earwig(req, res) {
  let t = 0;
  if (req.url.startsWith("/work")) {
    const end = performance.now() + 300;
    while (performance.now() < end) { for (let i = 0; i < 500; i++) t += (i * i) % 7; }
  }
  const out = String(t);
  res.writeHead(200, { "content-length": Buffer.byteLength(out), connection: "close" });
  res.end(out);
}
const server = http.createServer(node_work_for_earwig);
server.listen(0, "127.0.0.1", () => console.log(`listening on ${server.address().port}`));
"#;

/// A program the test started itself, not under earwig and not a child
/// of the test (as a program started in a terminal: a restart plan
/// refuses a chain that runs earwig, and the test binary is earwig's
/// SDK). Ended on drop, with whatever a restart started in its place
/// ended by its session.
struct Started {
    pid: u32,
    port: u16,
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .arg(self.pid.to_string())
            .stderr(Stdio::null())
            .status();
    }
}

/// Start `cmd` in the background of a shell that exits at once, and
/// read its pid and its port (its output goes to `dir/out`).
fn start(dir: &std::path::Path, cmd: &[&std::ffi::OsStr]) -> Started {
    let out = dir.join("out");
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg("out=$1; shift; \"$@\" >\"$out\" 2>&1 </dev/null & echo $!")
        .arg("sh")
        .arg(&out)
        .args(cmd)
        .stdout(Stdio::piped())
        .output()
        .expect("start the app");
    let pid: u32 = String::from_utf8_lossy(&child.stdout)
        .trim()
        .parse()
        .expect("its pid");
    let until = Instant::now() + Duration::from_secs(20);
    let mut text = String::new();
    while Instant::now() < until {
        text = std::fs::read_to_string(&out).unwrap_or_default();
        if text.contains('\n') {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Owned from here: ended on drop even when its port is not found.
    let mut started = Started { pid, port: 0 };
    started.port = text
        .lines()
        .find_map(|l| l.strip_prefix("listening on ")?.trim().parse().ok())
        .unwrap_or_else(|| panic!("no port in {text:?}"));
    started
}

fn get(port: u16, path: &str) -> Instant {
    let t = Instant::now();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    t
}

/// Pump the view for `d`.
fn pump_for(v: &mut SessionView, d: Duration) {
    let until = Instant::now() + d;
    while Instant::now() < until {
        v.pump();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Pump until `done`, or `within` passes.
fn pump_until(
    v: &mut SessionView,
    within: Duration,
    mut done: impl FnMut(&SessionView) -> bool,
) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        v.pump();
        if done(v) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done(v)
}

/// The row of the last `GET path` the session saw; made up from the
/// app's pid and the request's times when the session shows no traffic
/// (no packet capture on this machine, and earwig did not start it):
/// the pane's words about a process do not depend on the row.
fn row(v: &SessionView, path: &str, pid: u32, at: Instant) -> Flow {
    let real = v
        .session()
        .flows(&Default::default())
        .into_iter()
        .filter(|f| {
            f.response.is_some()
                && f.http
                    .as_ref()
                    .is_some_and(|h| h.path.as_deref() == Some(path))
        })
        .max_by_key(|f| f.ts_ms);
    real.unwrap_or_else(|| {
        let now = earwig_core::now_ms();
        let ago = at.elapsed().as_millis() as u64;
        Flow {
            id: 1,
            kind: FlowKind::Http,
            pid: Some(pid),
            ts_ms: now - ago,
            end_ms: Some(now - ago + 300),
            http: Some(earwig_core::model::HttpMessage {
                is_request: true,
                method: Some("GET".into()),
                path: Some(path.into()),
                ..Default::default()
            }),
            ..Flow::default()
        }
    })
}

fn print_pane(case: &str, text: &str) {
    println!("\n===== {case} =====\n{text}===== end {case} =====\n");
}

#[test]
fn python_started_under_earwig_profiles_the_next_call() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(py) = python() else {
        return skip("no Python 3.8+");
    };
    let dir = tmp_dir("py-run");
    std::fs::write(dir.join("app.py"), PY_APP).unwrap();
    let opts = SessionOptions {
        in_process: InProcessOptions {
            helpers_dir: Some(dir.join("helpers")),
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    };
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("app.py").to_string_lossy().into_owned(),
    ];
    let s = Session::launch_with(&cmd, opts).expect("launch");
    let mut v = SessionView::new(s);
    let port = {
        let mut port = None;
        let ok = pump_until(&mut v, Duration::from_secs(30), |v| {
            port = v
                .session()
                .logs(&Default::default())
                .iter()
                .find_map(|l| l.message.split("listening on ").nth(1)?.trim().parse().ok());
            port.is_some()
        });
        assert!(ok, "the app did not print its port");
        port.unwrap()
    };
    assert!(
        pump_until(&mut v, Duration::from_secs(20), |v| v
            .in_process()
            .is_some_and(|s| s.python.active())),
        "earwig's agent did not connect"
    );
    let pid = v.in_process().unwrap().python.pids[0];

    // Before profiling: the pane says it is off and how to turn it on.
    let at = get(port, "/work");
    pump_for(&mut v, Duration::from_millis(500));
    let before = v.call_pane_text(&row(&v, "/work", pid, at));
    print_pane("python under earwig, profiling off", &before);
    assert!(before.contains("Profiling is off"), "{before}");
    assert!(before.contains("Press p"), "the key is named: {before}");

    press_p_and_call(&mut v, port, pid, "fib_for_earwig", "python under earwig");
    v.session().stop();
    drop(v);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `p` (what the key does: the pane's button and `:profile on` do the
/// same), then a call: its pane gets `function`'s samples. `p` again
/// stops.
fn press_p_and_call(v: &mut SessionView, port: u16, pid: u32, function: &str, case: &str) {
    let said = v.toggle_profile_calls().expect("profiling starts");
    println!("p said: {said}");
    assert!(v.session().profile_status().sampling);
    // As a user would: press p, then go and make the call (a second and
    // a half later); once more only if it fell in the short gap between
    // two windows. The first window starts within a second of p (it
    // waited 8 s for a Python agent in a Node program earwig started,
    // before 0.8.1). Its samples arrive when its window ends.
    pump_for(v, Duration::from_millis(1500));
    let mut ok = false;
    let mut after = String::new();
    for attempt in 1..=2 {
        let at = get(port, "/work");
        ok = pump_until(v, Duration::from_secs(5), |v| {
            v.call_pane_text(&row(v, "/work", pid, at))
                .contains("samples in the call")
        });
        after = v.call_pane_text(&row(v, "/work", pid, at));
        if ok {
            println!("call {attempt} after p had samples");
            break;
        }
        print_pane(
            &format!("{case}, after p, call {attempt} (no samples)"),
            &after,
        );
        let f = row(v, "/work", pid, at);
        println!("the call: {}..{:?} (pid {:?})", f.ts_ms, f.end_ms, f.pid);
        for w in v.session().profiles() {
            println!(
                "  window pid {} {:?} {}..{} ({} ms), {} timelines, warnings {:?}",
                w.pid,
                w.source,
                w.ts_ms,
                w.ts_ms + w.duration_ms,
                w.duration_ms,
                w.timelines.len(),
                w.warnings
            );
        }
    }
    print_pane(&format!("{case}, after p, a call"), &after);
    assert!(ok, "no samples for the calls made after p: {after}");
    assert!(after.contains(function), "{after}");
    assert!(after.contains("Profiling is on"), "{after}");
    let said = v.toggle_profile_calls().expect("p again stops");
    println!("p again said: {said}");
    assert!(!v.session().profile_status().sampling);
}

/// What the pane's Restart button does once confirmed: stop the
/// attached program and start it again under earwig (with Node's
/// inspector when `inspect`), as the window does it.
fn restart(v: &SessionView, dir: &std::path::Path, inspect: bool) -> (SessionView, u16) {
    let plan = v.session().restart_plan().expect("a restart plan");
    println!("restart runs: {}", plan.command_line());
    let opts = earwig_core::RestartOptions {
        node_inspect: inspect,
        ..Default::default()
    };
    let session_opts = SessionOptions {
        in_process: InProcessOptions {
            helpers_dir: Some(dir.join("helpers")),
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    };
    let s = earwig_core::restart_process(&plan, &opts, session_opts).expect("restart");
    let mut v = SessionView::new(s);
    let mut port = None;
    let ok = pump_until(&mut v, Duration::from_secs(30), |v| {
        port = v
            .session()
            .logs(&Default::default())
            .iter()
            .find_map(|l| l.message.split("listening on ").nth(1)?.trim().parse().ok());
        port.is_some()
    });
    assert!(ok, "the restarted program did not print its port");
    (v, port.unwrap())
}

#[test]
fn python_earwig_did_not_start_says_why_and_how() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(py) = python() else {
        return skip("no Python 3.8+");
    };
    let dir = tmp_dir("py-attach");
    std::fs::write(dir.join("app.py"), PY_APP).unwrap();
    let app = start(&dir, &[py.as_os_str(), dir.join("app.py").as_os_str()]);
    let pid = app.pid;
    let s = Session::attach_with(pid, SessionOptions::default()).expect("attach");
    let mut v = SessionView::new(s);
    pump_for(&mut v, Duration::from_millis(1500));
    let at = get(app.port, "/work");
    pump_for(&mut v, Duration::from_millis(800));
    let err = v
        .toggle_profile_calls()
        .expect_err("nothing to profile per call");
    println!("p said: {err}");
    assert!(!v.session().profile_status().sampling, "nothing started");
    let text = v.call_pane_text(&row(&v, "/work", pid, at));
    print_pane("python attached", &text);
    for want in [":restart", "earwig did not start this program"] {
        assert!(text.contains(want), "{want:?} missing: {text}");
        assert!(
            err.contains(want),
            "{want:?} missing from what p says: {err}"
        );
    }
    assert!(!text.contains("samples in the call"), "{text}");

    // What the pane offers: restart under earwig, then p.
    let (mut v, port) = restart(&v, &dir, false);
    assert!(
        pump_until(&mut v, Duration::from_secs(20), |v| v
            .in_process()
            .is_some_and(|s| s.python.active())),
        "earwig's agent did not connect after the restart"
    );
    let pid = v.in_process().unwrap().python.pids[0];
    let at = get(port, "/work");
    pump_for(&mut v, Duration::from_millis(500));
    let text = v.call_pane_text(&row(&v, "/work", pid, at));
    print_pane("python attached, after Restart under earwig", &text);
    assert!(text.contains("Profiling is off"), "{text}");
    press_p_and_call(
        &mut v,
        port,
        pid,
        "fib_for_earwig",
        "python restarted under earwig",
    );
    v.session().stop();
    drop(v);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

fn node_case(inspect: bool) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(node) = node() else {
        return skip("no node");
    };
    let dir = tmp_dir(if inspect { "node-inspect" } else { "node" });
    std::fs::write(dir.join("app.js"), NODE_APP).unwrap();
    let flag = std::ffi::OsString::from("--inspect=127.0.0.1:0");
    let mut cmd = vec![node.as_os_str()];
    if inspect {
        cmd.push(&flag);
    }
    let script = dir.join("app.js");
    cmd.push(script.as_os_str());
    let app = start(&dir, &cmd);
    let pid = app.pid;
    let s = Session::attach_with(pid, SessionOptions::default()).expect("attach");
    let mut v = SessionView::new(s);
    // The overview names the runtime and the command line.
    assert!(
        pump_until(&mut v, Duration::from_secs(10), |v| v
            .session()
            .overview()
            .is_some()),
        "no overview"
    );
    let case = if inspect {
        "node --inspect, attached"
    } else {
        "node without --inspect, attached"
    };
    if !inspect {
        let at = get(app.port, "/work");
        pump_for(&mut v, Duration::from_millis(800));
        let err = v.toggle_profile_calls().expect_err("no inspector");
        println!("p said: {err}");
        assert!(!v.session().profile_status().sampling, "nothing started");
        let text = v.call_pane_text(&row(&v, "/work", pid, at));
        print_pane(case, &text);
        assert!(text.contains("--inspect"), "{text}");
        assert!(text.contains(":restart inspect"), "{text}");
        assert!(err.contains(":restart inspect"), "{err}");

        // What the pane offers: restart with the inspector, then p.
        let (mut r, port) = restart(&v, &dir, true);
        drop(v);
        // The restarted node: the session's own process.
        let pid = r.session().pid();
        assert!(
            pump_until(&mut r, Duration::from_secs(10), |v| v
                .session()
                .overview()
                .is_some()),
            "no overview"
        );
        press_p_and_call(
            &mut r,
            port,
            pid,
            "node_work_for_earwig",
            "node restarted with the inspector",
        );
        r.session().stop();
        drop(r);
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        return;
    } else {
        press_p_and_call(&mut v, app.port, pid, "node_work_for_earwig", case);
    }
    v.session().stop();
    drop(v);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn node_with_its_inspector_profiles_the_next_call() {
    node_case(true);
}

#[test]
fn node_without_its_inspector_says_why_and_how() {
    node_case(false);
}
