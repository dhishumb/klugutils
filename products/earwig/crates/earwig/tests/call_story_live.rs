//! A call's story in its Profile pane, with real programs and no window:
//! the steps in the order they ran, the call path under the handler, the
//! outbound call made inside a step, garbage collection and the sentence
//! at the top (the owner's "trace the path of a call and show how the
//! flow went"). Each case builds the pane as the window builds it
//! ([`SessionView::call_pane`]), checks it, prints it, and pictures it
//! (`$EARWIG_SHOTS_DIR`, else `target/call-story`).
//!
//! - Python's `ThreadingHTTPServer` under earwig (its agent loaded): the
//!   handler runs `step_a()` (~100 ms) then `step_b()` (~200 ms), which
//!   calls a local server with `urllib.request` and forces `gc.collect()`;
//! - Node with its inspector open: `step_a()` then `step_b()`;
//! - FastAPI (uvicorn) sync and async routes, when `$EARWIG_TEST_VENV`
//!   names a venv with fastapi and uvicorn: the sync route's body runs in
//!   a worker thread, and the steps follow it there.
//!
//! ```sh
//! cargo test -p earwig --test call_story_live -- --nocapture --test-threads=1
//! ```
//!
//! Each test prints why and passes when it cannot run here (no Python
//! 3.8+, no node, no venv). Every process a test starts is ended by it.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use earwig_core::inproc::InProcessOptions;
use earwig_core::profile::callpath::{self, PathKind, PathNode, StepWhat};
use earwig_core::{Flow, FlowKind, Session, SessionOptions};
use earwig_ui::SessionView;
use earwig_ui::detail::profile::{self, CallBuilt, CallContext, CallView};
use egui::{Theme, Vec2};
use egui_kittest::Harness;

static ONE: Mutex<()> = Mutex::new(());

fn skip(why: &str) {
    println!("SKIPPED: {why}");
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("earwig-story-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn shots() -> PathBuf {
    let dir = std::env::var_os("EARWIG_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/call-story"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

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

/// The steps, shared by the Python apps: `step_a` ~100 ms busy;
/// `step_b` ~60 ms busy, a call to the upstream server (which answers
/// after 40 ms), garbage made and collected, ~80 ms busy.
const PY_STEPS: &str = r#"
import gc, sys, time, urllib.request

UPSTREAM = int(sys.argv[1])

def spin(ms):
    end = time.perf_counter() + ms / 1000.0
    x = 0
    while time.perf_counter() < end:
        x += sum(i * i for i in range(200))
    return x

def step_a():
    return spin(100)

def call_upstream():
    with urllib.request.urlopen("http://127.0.0.1:%d/upstream" % UPSTREAM, timeout=5) as r:
        return r.read()

def make_garbage():
    for _ in range(5000):
        a = []
        b = [a]
        a.append(b)
    return gc.collect()

def step_b():
    spin(60)
    call_upstream()
    make_garbage()
    return spin(80)

def handle_steps():
    step_a()
    step_b()
"#;

const PY_SERVER: &str = r#"
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        if self.path.startswith("/steps"):
            step_a()
            step_b()
        out = b"ok"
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

/// FastAPI: `/steps` a sync route (its body runs in anyio's worker
/// threads), `/steps_async` an async one (on the event loop).
const PY_FASTAPI: &str = r#"
import socket
import uvicorn
from fastapi import FastAPI

app = FastAPI()

@app.get("/steps")
def steps_sync():
    step_a()
    step_b()
    return {"ok": True}

@app.get("/steps_async")
async def steps_async():
    step_a()
    step_b()
    return {"ok": True}

# One route, two calls in flight: /flow/outer calls /flow/inner on this
# same process, which runs on another of the pool's same-named threads.
@app.get("/flow/{name}")
def run_flow(name: str):
    step_a()
    if name == "outer":
        with urllib.request.urlopen("http://127.0.0.1:%d/flow/inner" % port, timeout=10) as r:
            r.read()
    step_b()
    return {"ok": True}

s = socket.socket()
s.bind(("127.0.0.1", 0))
port = s.getsockname()[1]
s.close()
print("listening on %d" % port, flush=True)
uvicorn.run(app, host="127.0.0.1", port=port, log_level="warning")
"#;

/// A workflow app shaped like the owner's: a route reads its definition
/// (an "S3" GET to the upstream), runs its nodes through
/// `call_node(node_id, work)(state)` (the node id in the closure, as in
/// the owner's `flow_graph.py`), whose `run` calls a library package's
/// `dispatch.execute_node` (installed under a `site-packages` folder, so
/// the agent sees a library), then records the run (a "DynamoDB" POST).
/// `/flow/inner` runs `agentExecutor_fix0001` (60 ms, an "LLM" call,
/// 20 ms) then `flowResponse_fix0001` (30 ms); `/flow/outer` runs
/// `callFlow_fix0001`, which calls `/flow/inner` on this same app.
const PY_FLOW: &str = r#"
import os, sys, time, urllib.request
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "lib", "site-packages"))
from flowlib import dispatch

UPSTREAM = int(sys.argv[1])
PORT = [0]

def spin(ms):
    end = time.perf_counter() + ms / 1000.0
    x = 0
    while time.perf_counter() < end:
        x += sum(i * i for i in range(200))
    return x

def upstream(path, data=None):
    req = urllib.request.Request("http://127.0.0.1:%d%s" % (UPSTREAM, path), data=data)
    with urllib.request.urlopen(req, timeout=5) as r:
        return r.read()

def fetch_definition(name):
    upstream("/bucket/flows/%s.json" % name)
    spin(15)

def record_run(name):
    upstream("/table/runs", data=b"{}")

def call_node(node_id, work):
    def run(state):
        return dispatch.execute_node(node_id, work, state)
    return run

def agent_executor(state):
    spin(60)
    upstream("/model/converse")
    spin(20)
    return state

def flow_response(state):
    spin(30)
    return state

def call_flow(state):
    with urllib.request.urlopen("http://127.0.0.1:%d/flow/inner" % PORT[0], timeout=20) as r:
        r.read()
    return state

GRAPHS = {
    "inner": [("agentExecutor_fix0001", agent_executor), ("flowResponse_fix0001", flow_response)],
    "outer": [("callFlow_fix0001", call_flow)],
}

def run_flow(name):
    fetch_definition(name)
    state = {}
    for node_id, work in GRAPHS[name]:
        state = call_node(node_id, work)(state)
    record_run(name)
    return state
"#;

/// The library the nodes run through (`flowlib.dispatch`).
const PY_FLOWLIB: &str = r#"
def execute_node(node_id, work, state):
    return work(state)
"#;

/// The flow app served one thread per request.
const PY_FLOW_THREADS: &str = r#"
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        if self.path.startswith("/flow/"):
            run_flow(self.path.split("/")[2])
        out = b"ok"
        self.send_response(200)
        self.send_header("content-length", str(len(out)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(out)
    def log_message(self, *a):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
PORT[0] = server.server_address[1]
print("listening on %d" % PORT[0], flush=True)
server.serve_forever()
"#;

/// The flow app under FastAPI: a sync route, so its body runs in anyio's
/// worker threads (as the owner's `run_flow`).
const PY_FLOW_FASTAPI: &str = r#"
import socket
import uvicorn
from fastapi import FastAPI

app = FastAPI()

@app.get("/flow/{name}")
def flow(name: str):
    run_flow(name)
    return {"ok": True}

s = socket.socket()
s.bind(("127.0.0.1", 0))
PORT[0] = s.getsockname()[1]
s.close()
print("listening on %d" % PORT[0], flush=True)
uvicorn.run(app, host="127.0.0.1", port=PORT[0], log_level="warning")
"#;

const NODE_APP: &str = r#"
const http = require("http");
function spin(ms) {
  const end = performance.now() + ms;
  let t = 0;
  while (performance.now() < end) { for (let i = 0; i < 500; i++) t += (i * i) % 7; }
  return t;
}
function step_a() { return spin(100); }
function step_b() { return spin(200); }
function handle_steps(req, res) {
  if (req.url.startsWith("/steps")) { step_a(); step_b(); }
  res.writeHead(200, { "content-length": 2, connection: "close" });
  res.end("ok");
}
const server = http.createServer(handle_steps);
server.listen(0, "127.0.0.1", () => console.log(`listening on ${server.address().port}`));
"#;

/// A local server that answers every request after `delay`: the app's
/// outbound call goes here. Stopped on drop.
struct Upstream {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Upstream {
    fn start(delay: Duration) -> Upstream {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let port = l.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((mut s, _)) => {
                        let _ = s.set_nonblocking(false);
                        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 1024];
                        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            match s.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                        std::thread::sleep(delay);
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nup",
                        );
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Upstream {
            port,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A program the test started itself (Node, attached by pid). Ended on
/// drop.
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

fn start(dir: &Path, cmd: &[&std::ffi::OsStr]) -> Started {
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

fn pump_for(v: &mut SessionView, d: Duration) {
    let until = Instant::now() + d;
    while Instant::now() < until {
        v.pump();
        std::thread::sleep(Duration::from_millis(50));
    }
}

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

/// The inbound row of the last `GET path`; made up from the app's pid and
/// the request's times when the session shows no traffic.
fn row(v: &SessionView, path: &str, pid: u32, at: Instant, took: Duration) -> Flow {
    let real = v
        .session()
        .flows(&Default::default())
        .into_iter()
        .filter(|f| {
            f.direction == earwig_core::model::Direction::Inbound
                && f.response.is_some()
                && f.http.as_ref().is_some_and(|h| {
                    let bare = |p: &str| p.split('?').next().unwrap_or("").to_string();
                    h.path.as_deref().map(bare) == Some(bare(path))
                })
        })
        .max_by_key(|f| f.ts_ms);
    real.unwrap_or_else(|| {
        let now = earwig_core::now_ms();
        let ago = at.elapsed().as_millis() as u64;
        Flow {
            id: u64::MAX - 1,
            kind: FlowKind::Http,
            pid: Some(pid),
            ts_ms: now - ago,
            end_ms: Some(now - ago + took.as_millis() as u64),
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

/// The pane pictured as the window draws it, with the session's state
/// now (profiling on or off: the line and the button come from it, as in
/// the window).
fn picture(name: &str, v: &mut SessionView, f: &Flow) {
    let sampling = v.session().profile_status().sampling;
    picture_built(name, v.call_pane(f), sampling, 0);
}

/// [`picture`] with the call path and the other sections open.
fn picture_open(name: &str, v: &mut SessionView, f: &Flow) {
    let sampling = v.session().profile_status().sampling;
    picture_built(
        name,
        v.call_pane(f),
        sampling,
        profile::SECTION_PATH | profile::SECTION_FUNCTIONS,
    );
}

fn picture_built(name: &str, built: CallBuilt, sampling: bool, sections: u8) {
    struct S {
        built: CallBuilt,
        view: CallView,
        sampling: bool,
    }
    let mut h = Harness::builder()
        .with_size(Vec2::new(1100.0, 1500.0))
        .with_theme(Theme::Dark)
        .with_max_steps(16)
        .wgpu()
        .build_ui_state(
            |ui, s: &mut S| {
                let fill = ui.visuals().panel_fill;
                ui.ctx()
                    .layer_painter(egui::LayerId::background())
                    .rect_filled(ui.ctx().content_rect(), 0.0, fill);
                let cx = CallContext {
                    profiles: &[],
                    heap: &[],
                    processes: Vec::new(),
                    sampling: s.sampling,
                    live: true,
                    timed: true,
                    launched: true,
                    now_ms: earwig_core::now_ms(),
                    resources: None,
                    outbound: Vec::new(),
                    own_packages: &[],
                    called_from: None,
                };
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let _ = profile::show(ui, &mut s.built, &cx, &mut s.view);
                });
            },
            S {
                built,
                view: {
                    let mut view = CallView::default();
                    view.sections = sections;
                    view
                },
                sampling,
            },
        );
    h.run_ok();
    match h.render() {
        Ok(img) => {
            let p = shots().join(format!("{name}.png"));
            img.save(&p).unwrap();
            println!("picture {}", p.display());
        }
        Err(e) => println!("no picture ({e})"),
    }
}

fn find<'a>(nodes: &'a [PathNode], name: &str) -> Option<&'a PathNode> {
    for n in nodes {
        if matches!(&n.kind, PathKind::Frame(f) if f.function == name) {
            return Some(n);
        }
        if let Some(x) = find(&n.children, name) {
            return Some(x);
        }
    }
    None
}

fn child_names(n: &PathNode) -> Vec<String> {
    n.children
        .iter()
        .filter_map(|c| c.frame().map(|f| f.function.clone()))
        .collect()
}

/// The checks every case makes: `step_a` before `step_b`, each about its
/// time, both under `handler` in the call path. Returns the served
/// block's index.
fn check_steps(built: &CallBuilt, pid: u32, handler: &str, b_ms: (u64, u64)) -> usize {
    let (i, block) = built
        .blocks
        .iter()
        .enumerate()
        .find(|(_, b)| b.pid == pid && b.slice.is_some())
        .unwrap_or_else(|| panic!("no samples for pid {pid}:\n{}", built.text()));
    let path = &block.slice.as_ref().unwrap().path;
    let labels: Vec<String> = path.steps.iter().map(|s| s.what.label()).collect();
    let a = labels.iter().position(|l| l == "step_a");
    let b = labels.iter().position(|l| l == "step_b");
    assert!(
        a.is_some() && b.is_some() && a < b,
        "steps {labels:?}:\n{}",
        built.text()
    );
    let ms = |l: &str| path.steps.iter().find(|s| s.what.label() == l).unwrap().us / 1000;
    let (a_ms, b_ms_got) = (ms("step_a"), ms("step_b"));
    assert!((60..=170).contains(&a_ms), "step_a took {a_ms} ms");
    assert!(
        (b_ms.0..=b_ms.1).contains(&b_ms_got),
        "step_b took {b_ms_got} ms"
    );
    // In time order: step_a's first sample before step_b's.
    let first = |l: &str| {
        path.steps
            .iter()
            .find(|s| s.what.label() == l)
            .unwrap()
            .first_us
    };
    assert!(first("step_a") < first("step_b"));
    let flow = profile::flow_line(path);
    assert!(
        flow.find("step_a").unwrap() < flow.find("step_b").unwrap(),
        "{flow}"
    );
    // The tree: both under the handler.
    let h = path
        .threads
        .iter()
        .find_map(|t| find(&t.top, handler))
        .unwrap_or_else(|| panic!("no {handler} in the call path:\n{}", built.text()));
    let kids = child_names(h);
    assert!(
        kids.iter().any(|k| k == "step_a") && kids.iter().any(|k| k == "step_b"),
        "{handler}'s callees {kids:?}"
    );
    println!("flow: {flow}");
    i
}

fn print_pane(case: &str, text: &str) {
    println!("\n===== {case} =====\n{text}===== end {case} =====\n");
}

/// Launch `cmd` under earwig with its Python agent; the view and the
/// app's port and pid once the agent is connected.
fn launch_python(cmd: &[String], dir: &Path) -> (SessionView, u16, u32) {
    let opts = SessionOptions {
        in_process: InProcessOptions {
            helpers_dir: Some(dir.join("helpers")),
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    };
    let s = Session::launch_with(cmd, opts).expect("launch");
    let mut v = SessionView::new(s);
    let mut port = None;
    let ok = pump_until(&mut v, Duration::from_secs(40), |v| {
        port = v
            .session()
            .logs(&Default::default())
            .iter()
            .find_map(|l| l.message.split("listening on ").nth(1)?.trim().parse().ok());
        port.is_some()
    });
    assert!(ok, "the app did not print its port");
    assert!(
        pump_until(&mut v, Duration::from_secs(20), |v| v
            .in_process()
            .is_some_and(|s| s.python.active())),
        "earwig's agent did not connect"
    );
    let pid = v.in_process().unwrap().python.pids[0];
    (v, port.unwrap(), pid)
}

/// `p`, then calls to `path` until one's pane has samples; that call's
/// pane, built.
fn profile_a_call(
    v: &mut SessionView,
    port: u16,
    pid: u32,
    path: &str,
    took: Duration,
) -> (Flow, CallBuilt) {
    profile_calls_of(v, pid, path, took, &|| get(port, path))
}

/// `p`, then `call()` until the pane of its row (`path`) has samples.
fn profile_calls_of(
    v: &mut SessionView,
    pid: u32,
    path: &str,
    took: Duration,
    call: &dyn Fn() -> Instant,
) -> (Flow, CallBuilt) {
    let said = v.toggle_profile_calls().expect("profiling starts");
    println!("p said: {said}");
    pump_for(v, Duration::from_millis(1500));
    let mut last = None;
    for attempt in 1..=3 {
        let at = call();
        let ok = pump_until(v, Duration::from_secs(6), |v| {
            let f = row(v, path, pid, at, took);
            v.call_pane(&f).blocks.iter().any(|b| {
                b.pid == pid
                    && b.slice.as_ref().is_some_and(|s| {
                        // Sampled through: a window's edge (or a pause in
                        // sampling) inside the call leaves part of it
                        // unseen, and the story is then of that part only.
                        let unseen: u64 = s
                            .path
                            .flow
                            .iter()
                            .filter(|x| x.what == StepWhat::NotSampled)
                            .map(|x| x.to_us - x.from_us)
                            .sum();
                        let span: u64 = s.path.flow.last().map_or(0, |x| x.to_us);
                        s.path.steps.iter().filter(|x| x.what.is_app()).count() >= 2
                            && unseen * 5 < span
                    })
            })
        });
        // Outbound rows land a moment after the call.
        pump_for(v, Duration::from_millis(600));
        let f = row(v, path, pid, at, took);
        let built = v.call_pane(&f);
        if ok {
            println!("call {attempt} had samples");
            last = Some((f, built));
            break;
        }
        println!("call {attempt}: no samples yet\n{}", built.text());
        last = Some((f, built));
    }
    let _ = v.toggle_profile_calls();
    last.unwrap()
}

#[test]
fn python_threading_server_tells_the_calls_story() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(py) = python() else {
        return skip("no Python 3.8+");
    };
    let up = Upstream::start(Duration::from_millis(40));
    let dir = tmp_dir("py");
    std::fs::write(dir.join("app.py"), format!("{PY_STEPS}\n{PY_SERVER}")).unwrap();
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("app.py").to_string_lossy().into_owned(),
        up.port.to_string(),
    ];
    let (mut v, port, pid) = launch_python(&cmd, &dir);
    // The resource readings that give memory start with the overview.
    pump_for(&mut v, Duration::from_millis(1200));
    let (f, built) = profile_a_call(&mut v, port, pid, "/steps", Duration::from_millis(320));
    let text = built.text();
    print_pane("python ThreadingHTTPServer, step_a then step_b", &text);
    picture("python-threading-story", &mut v, &f);
    let i = check_steps(&built, pid, "Handler.do_GET", (150, 300));
    let block = &built.blocks[i];
    let path = &block.slice.as_ref().unwrap().path;

    // Garbage collection: the forced gc.collect() inside step_b.
    assert!(path.gc.collections >= 1, "{:?}", path.gc);
    assert!(
        text.contains("Garbage collection during this call"),
        "{text}"
    );

    // The sentence.
    assert!(built.summary.contains("step_b"), "{}", built.summary);
    assert!(built.summary.contains("step_a"), "{}", built.summary);
    assert!(
        built.summary.contains("garbage collection"),
        "{}",
        built.summary
    );

    // The guide, with this call's interval (in the pane, not repeated in
    // each section).
    assert!(
        built.guide()[0].starts_with("How to read this: earwig looked at each process every "),
        "{:?}",
        built.guide()
    );
    assert!(!text.contains("How to read this"), "{text}");

    // The outbound call, inside step_b, after step_a.
    let traffic = v.session().flows(&Default::default());
    println!(
        "traffic: {:?}",
        traffic
            .iter()
            .map(|f| (
                f.direction,
                f.pid,
                f.http.as_ref().and_then(|h| h.path.clone())
            ))
            .collect::<Vec<_>>()
    );
    let up_out = block
        .outbound
        .iter()
        .find(|o| o.request.contains("/upstream"))
        .unwrap_or_else(|| panic!("no outbound /upstream (row {}):\n{text}", f.id));
    let step_b = path
        .steps
        .iter()
        .find(|s| s.what.label() == "step_b")
        .unwrap();
    assert!(
        matches!(step_b.what, StepWhat::Step(..)),
        "{:?}",
        step_b.what
    );
    let inside = callpath::outbound_in(&path.flow, &step_b.what, &block.outbound);
    assert!(
        inside.iter().any(|o| o.id == up_out.id),
        "the outbound call at +{} ms is not inside step_b ({}–{} ms):\n{text}",
        up_out.from_us / 1000,
        step_b.first_us / 1000,
        step_b.last_us / 1000
    );
    let at = up_out.from_us / 1000;
    assert!((120..=280).contains(&at), "outbound at +{at} ms");
    assert!(!text.contains(profile::OUTBOUND_HOW), "{text}");
    // Its thread wrote it: tied for sure, not by time.
    assert_eq!(up_out.link, callpath::Link::Made, "{text}");
    assert!(text.contains("made by this call"), "{text}");
    assert!(built.summary.contains("outbound"), "{}", built.summary);
    v.session().stop();
    drop(v);
    drop(up);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn node_with_its_inspector_tells_the_calls_story() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(node) = node() else {
        return skip("no node");
    };
    let dir = tmp_dir("node");
    std::fs::write(dir.join("app.js"), NODE_APP).unwrap();
    let flag = std::ffi::OsString::from("--inspect=127.0.0.1:0");
    let script = dir.join("app.js");
    let app = start(&dir, &[node.as_os_str(), &flag, script.as_os_str()]);
    let pid = app.pid;
    let s = Session::attach_with(pid, SessionOptions::default()).expect("attach");
    let mut v = SessionView::new(s);
    assert!(
        pump_until(&mut v, Duration::from_secs(10), |v| v
            .session()
            .overview()
            .is_some()),
        "no overview"
    );
    let (f, built) = profile_a_call(&mut v, app.port, pid, "/steps", Duration::from_millis(310));
    let text = built.text();
    print_pane("node --inspect, step_a then step_b", &text);
    picture("node-inspect-story", &mut v, &f);
    check_steps(&built, pid, "handle_steps", (150, 260));
    assert!(text.contains(profile::NODE_SAME_CALL), "{text}");
    assert!(built.summary.contains("step_b"), "{}", built.summary);
    v.session().stop();
    drop(v);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// FastAPI under uvicorn: the sync route's body runs in a worker thread
/// (anyio's), the async one on the event loop; both read as step_a then
/// step_b, with the outbound call inside step_b.
#[test]
fn fastapi_sync_and_async_routes_tell_the_calls_story() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(venv) = std::env::var_os("EARWIG_TEST_VENV").map(PathBuf::from) else {
        return skip("no $EARWIG_TEST_VENV (a venv with fastapi and uvicorn)");
    };
    let py = venv.join("bin/python");
    let has = Command::new(&py)
        .args(["-c", "import fastapi, uvicorn"])
        .status()
        .is_ok_and(|s| s.success());
    if !has {
        return skip("the venv has no fastapi/uvicorn");
    }
    let up = Upstream::start(Duration::from_millis(40));
    let dir = tmp_dir("fastapi");
    std::fs::write(dir.join("app.py"), format!("{PY_STEPS}\n{PY_FASTAPI}")).unwrap();
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("app.py").to_string_lossy().into_owned(),
        up.port.to_string(),
    ];
    let (mut v, port, pid) = launch_python(&cmd, &dir);
    pump_for(&mut v, Duration::from_millis(1200));
    for (route, handler, name) in [
        ("/steps", "steps_sync", "fastapi-sync-story"),
        ("/steps_async", "steps_async", "fastapi-async-story"),
    ] {
        let (f, built) = profile_a_call(&mut v, port, pid, route, Duration::from_millis(330));
        let text = built.text();
        print_pane(&format!("fastapi {route}"), &text);
        picture(name, &mut v, &f);
        let i = check_steps(&built, pid, handler, (120, 320));
        let block = &built.blocks[i];
        let path = &block.slice.as_ref().unwrap().path;
        let threads: Vec<&str> = path.threads.iter().map(|t| t.thread.as_str()).collect();
        println!("{route}: threads busiest first {threads:?}");
        if let Some(o) = block
            .outbound
            .iter()
            .find(|o| o.request.contains("/upstream"))
        {
            let step_b = path
                .steps
                .iter()
                .find(|s| s.what.label() == "step_b")
                .unwrap();
            let inside = callpath::outbound_in(&path.flow, &step_b.what, &block.outbound);
            assert!(inside.iter().any(|x| x.id == o.id), "{text}");
        } else {
            panic!("no outbound /upstream for {route}:\n{text}");
        }
    }
    // The nested call: the outer's story is its own thread's (step_a, its
    // call into the app, step_b), not the inner's steps on another of
    // the pool's "AnyIO worker thread"s; the inner knows who made it.
    let (outer, built) =
        profile_a_call(&mut v, port, pid, "/flow/outer", Duration::from_millis(800));
    let text = built.text();
    print_pane("fastapi /flow/outer", &text);
    picture("fastapi-nested-outer", &mut v, &outer);
    let i = check_steps(&built, pid, "run_flow", (120, 320));
    let block = &built.blocks[i];
    let labels: Vec<String> = block
        .slice
        .as_ref()
        .unwrap()
        .path
        .steps
        .iter()
        .map(|s| s.what.label())
        .filter(|l| l.starts_with("step_"))
        .collect();
    assert_eq!(labels, ["step_a", "step_b"], "{text}");
    assert!(
        block
            .outbound
            .iter()
            .any(|o| o.request.contains("/flow/inner") && o.to_app),
        "{text}"
    );
    let inner = row(&v, "/flow/inner", pid, Instant::now(), Duration::ZERO);
    let built = v.call_pane(&inner);
    let text = built.text();
    print_pane("fastapi /flow/inner (made by /flow/outer)", &text);
    picture("fastapi-nested-inner", &mut v, &inner);
    assert_eq!(
        built.called_from.as_ref().map(|c| c.0),
        Some(outer.id),
        "{text}"
    );
    // Its own steps, in order (not timed: the inner call is not retried,
    // and a gap between windows can fall inside it).
    let inner_steps: Vec<String> = built
        .blocks
        .iter()
        .find(|b| b.pid == pid)
        .and_then(|b| b.slice.as_ref())
        .map(|s| {
            s.path
                .steps
                .iter()
                .map(|x| x.what.label())
                .filter(|l| l.starts_with("step_"))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(inner_steps, ["step_a", "step_b"], "{text}");
    v.session().stop();
    drop(v);
    drop(up);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The step functions the flow apps (the fixture and the owner's) run
/// their nodes through.
const STEP_FUNCTION: &str = "call_node.<locals>.run";

/// `p`, then `call()` until `done` holds for the pane of its row
/// (`path`), up to three calls; the last call's row and pane.
fn profile_until(
    v: &mut SessionView,
    path: &str,
    pid: u32,
    call: &dyn Fn() -> Instant,
    done: &dyn Fn(&CallBuilt) -> bool,
) -> (Flow, CallBuilt) {
    let said = v.toggle_profile_calls().expect("profiling starts");
    println!("p said: {said}");
    pump_for(v, Duration::from_millis(1500));
    let mut last = None;
    for attempt in 1..=3 {
        let at = call();
        let ok = pump_until(v, Duration::from_secs(8), |v| {
            done(&v.call_pane(&row(v, path, pid, at, Duration::ZERO)))
        });
        // Outbound rows and the agent's timed calls land a moment after.
        pump_for(v, Duration::from_millis(800));
        let f = row(v, path, pid, at, Duration::ZERO);
        let built = v.call_pane(&f);
        let ok = ok && done(&built);
        if !ok {
            println!("call {attempt} not yet\n{}", built.text());
        }
        last = Some((f, built));
        if ok {
            break;
        }
    }
    let _ = v.toggle_profile_calls();
    pump_for(v, Duration::from_millis(300));
    last.unwrap()
}

/// The served block of `pid` with steps timed exactly.
fn exact_block(built: &CallBuilt, pid: u32) -> Option<&profile::Block> {
    built
        .blocks
        .iter()
        .find(|b| b.pid == pid && !b.step_rows.is_empty())
}

/// The names of the steps (not the time between), in order.
fn step_names(b: &profile::Block) -> Vec<String> {
    b.step_rows
        .iter()
        .filter(|r| !r.gap)
        .map(|r| r.name.clone())
        .collect()
}

fn has_steps(built: &CallBuilt, pid: u32, want: &[&str]) -> bool {
    exact_block(built, pid).is_some_and(|b| {
        let names = step_names(b);
        want.iter().all(|w| names.iter().any(|n| n == w))
    })
}

/// The flow app's two calls, checked as the owner reads them: the inner
/// flow's nodes timed exactly, in order, with the "LLM" call inside the
/// first, the "S3" read before the first and the "DynamoDB" write after
/// the last; the outer flow's node with the call into the app made by
/// it, and the inner call's own outbound calls folded under that call.
fn check_flow_app(v: &mut SessionView, port: u16, pid: u32, case: &str) {
    v.set_step_labels(&["node_id".to_string()]);
    v.set_step_functions(&[STEP_FUNCTION.to_string()]);
    let nodes = ["agentExecutor_fix0001", "flowResponse_fix0001"];
    let (f, built) = profile_until(v, "/flow/inner", pid, &|| get(port, "/flow/inner"), &|b| {
        has_steps(b, pid, &nodes)
    });
    let text = built.text();
    print_pane(&format!("{case} /flow/inner"), &text);
    picture(&format!("{case}-flow-inner"), v, &f);
    let b = exact_block(&built, pid).unwrap_or_else(|| panic!("no exact steps:\n{text}"));
    assert_eq!(step_names(b), nodes, "{text}");
    assert!(b.steps_caption.contains(profile::TIMED_EXACTLY), "{text}");
    assert!(!text.contains("named calls"), "{text}");
    let step = |n: &str| b.step_rows.iter().find(|r| r.name == n).unwrap();
    let (agent, resp) = (step(nodes[0]), step(nodes[1]));
    // The function beside the label, and each node's time: 60 ms busy,
    // the 40 ms upstream call, 20 ms busy; then 30 ms.
    assert_eq!(agent.function.as_deref(), Some(STEP_FUNCTION), "{text}");
    let ms = |r: &profile::StepRow| r.us() / 1000;
    assert!((100..=400).contains(&ms(agent)), "{} ms\n{text}", ms(agent));
    assert!((25..=200).contains(&ms(resp)), "{} ms\n{text}", ms(resp));
    assert!(agent.to_us <= resp.from_us, "{text}");
    assert_eq!(agent.status, "ok");
    assert_eq!(resp.status, "ok");
    // The "LLM" call inside the first node, made by this call.
    let model = b
        .outbound
        .iter()
        .find(|o| o.request.contains("/model/converse"))
        .unwrap_or_else(|| panic!("no /model/converse:\n{text}"));
    assert_eq!(model.link, callpath::Link::Made, "{text}");
    assert!(
        agent.outbound.iter().any(|(id, _)| *id == model.id),
        "{text}"
    );
    // The definition read before the first node, the run written after
    // the last, both with rows for the time outside the nodes.
    let s3 = b
        .outbound
        .iter()
        .find(|o| o.request.contains("/bucket/flows"))
        .unwrap_or_else(|| panic!("no definition read:\n{text}"));
    let ddb = b
        .outbound
        .iter()
        .find(|o| o.request.contains("/table/runs"))
        .unwrap_or_else(|| panic!("no run written:\n{text}"));
    // Flows are timed to the millisecond: the write may read as begun in
    // the millisecond the last node ended.
    assert!(s3.from_us < agent.from_us, "{text}");
    assert!(ddb.from_us + 1000 > resp.to_us, "{text}");
    assert_eq!(
        (s3.link, ddb.link),
        (callpath::Link::Made, callpath::Link::Made)
    );
    let first = b.step_rows.first().unwrap();
    let last = b.step_rows.last().unwrap();
    assert!(first.gap && first.name == "before the first step", "{text}");
    assert!(last.gap && last.name == "after the last step", "{text}");
    assert!(built.summary.contains(nodes[0]), "{}", built.summary);
    assert!(text.contains("Took most: agentExecutor_fix0001"), "{text}");

    // The outer flow: its node makes the call into the app.
    let (outer, built) = profile_until(v, "/flow/outer", pid, &|| get(port, "/flow/outer"), &|b| {
        has_steps(b, pid, &["callFlow_fix0001"])
            && b.blocks.iter().any(|x| {
                x.outbound
                    .iter()
                    .any(|o| matches!(o.link, callpath::Link::Inner(_)))
            })
    });
    let text = built.text();
    print_pane(&format!("{case} /flow/outer"), &text);
    picture(&format!("{case}-flow-outer"), v, &outer);
    let b = exact_block(&built, pid).unwrap_or_else(|| panic!("no exact steps:\n{text}"));
    assert_eq!(step_names(b), ["callFlow_fix0001"], "{text}");
    let into = b
        .outbound
        .iter()
        .find(|o| o.request.contains("/flow/inner") && o.to_app)
        .unwrap_or_else(|| panic!("no call into the app:\n{text}"));
    assert_eq!(into.link, callpath::Link::Made, "{text}");
    let node = b.step_rows.iter().find(|r| !r.gap).unwrap();
    // Only the call into the app: the run written just after the node
    // ended is not the node's.
    assert_eq!(
        node.outbound.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [into.id],
        "{text}"
    );
    // The inner call's S3 and DynamoDB calls: under the inner call, not
    // the outer's own.
    let inner_ids: Vec<u64> = b
        .outbound
        .iter()
        .filter(|o| o.link == callpath::Link::Inner(into.id))
        .map(|o| o.id)
        .collect();
    assert!(inner_ids.len() >= 3, "{text}");
    assert!(
        text.contains(&format!(
            "… and {} calls the inner call made",
            inner_ids.len()
        )),
        "{text}"
    );
    for o in &b.outbound {
        if o.request.contains("/model/converse") {
            assert_eq!(o.link, callpath::Link::Inner(into.id), "{text}");
        }
    }
    // The outer's own definition read and run write are its own.
    let own: Vec<&str> = b
        .outbound
        .iter()
        .filter(|o| o.link == callpath::Link::Made)
        .map(|o| o.request.as_str())
        .collect();
    assert!(
        own.iter().any(|r| r.contains("/bucket/flows/outer.json")),
        "{own:?}\n{text}"
    );
    assert!(
        !own.iter().any(|r| r.contains("/bucket/flows/inner.json")),
        "{own:?}\n{text}"
    );
}

/// Writes the flow app and its library; the app's path.
fn write_flow_app(dir: &Path, server: &str) -> PathBuf {
    let lib = dir.join("lib/site-packages/flowlib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(lib.join("__init__.py"), "").unwrap();
    std::fs::write(lib.join("dispatch.py"), PY_FLOWLIB).unwrap();
    let app = dir.join("app.py");
    std::fs::write(&app, format!("{PY_FLOW}\n{server}")).unwrap();
    app
}

/// Is `py` 3.12 or later (sys.monitoring)?
fn has_monitoring(py: &Path) -> bool {
    Command::new(py)
        .args([
            "-c",
            "import sys; sys.exit(0 if sys.version_info >= (3, 12) else 1)",
        ])
        .status()
        .is_ok_and(|s| s.success())
}

/// The owner's shape, one thread per request: each node timed exactly,
/// the outbound calls tied by the thread that wrote them.
#[test]
fn a_flow_apps_nodes_are_timed_exactly_with_their_calls() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(py) = python() else {
        return skip("no Python 3.8+");
    };
    if !has_monitoring(&py) {
        return skip("Python before 3.12: no sys.monitoring");
    }
    let up = Upstream::start(Duration::from_millis(40));
    let dir = tmp_dir("flow");
    let app = write_flow_app(&dir, PY_FLOW_THREADS);
    let cmd = [
        py.to_string_lossy().into_owned(),
        "-B".into(),
        app.to_string_lossy().into_owned(),
        up.port.to_string(),
    ];
    let (mut v, port, pid) = launch_python(&cmd, &dir);
    pump_for(&mut v, Duration::from_millis(1200));
    check_flow_app(&mut v, port, pid, "threads");
    v.session().stop();
    drop(v);
    drop(up);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same under FastAPI (a sync route: its body in anyio's worker
/// threads, the inner call on another of them), when `$EARWIG_TEST_VENV`
/// has fastapi and uvicorn.
#[test]
fn a_fastapi_flow_apps_nodes_are_timed_exactly_with_their_calls() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(venv) = std::env::var_os("EARWIG_TEST_VENV").map(PathBuf::from) else {
        return skip("no $EARWIG_TEST_VENV (a venv with fastapi and uvicorn)");
    };
    let py = venv.join("bin/python");
    let has = Command::new(&py)
        .args(["-B", "-c", "import fastapi, uvicorn"])
        .status()
        .is_ok_and(|s| s.success());
    if !has {
        return skip("the venv has no fastapi/uvicorn");
    }
    if !has_monitoring(&py) {
        return skip("the venv's Python is before 3.12: no sys.monitoring");
    }
    let up = Upstream::start(Duration::from_millis(40));
    let dir = tmp_dir("flow-fastapi");
    let app = write_flow_app(&dir, PY_FLOW_FASTAPI);
    // -B: no bytecode written into the venv.
    let cmd = [
        py.to_string_lossy().into_owned(),
        "-B".into(),
        app.to_string_lossy().into_owned(),
        up.port.to_string(),
    ];
    let (mut v, port, pid) = launch_python(&cmd, &dir);
    pump_for(&mut v, Duration::from_millis(1200));
    check_flow_app(&mut v, port, pid, "fastapi");
    v.session().stop();
    drop(v);
    drop(up);
    let _ = std::fs::remove_dir_all(&dir);
}

fn post(port: u16, path: &str, body: &str) -> (Instant, String) {
    let t = Instant::now();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    (t, out)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A process the test started as its child, ended (and waited for) on
/// drop.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .arg(self.0.id().to_string())
            .stderr(Stdio::null())
            .status();
        let _ = self.0.wait();
    }
}

/// The owner's test app (`$EARWIG_REAL_APP`: a FastAPI server whose
/// `POST /flow/{name}` runs Flowsmith flows, with its fakes of S3,
/// DynamoDB and Bedrock), run as it is, on free ports: `/flow/react-agent`
/// and `/flow/outer` calls, their panes printed and pictured. Read-only
/// on the app's folder (no bytecode written; the fakes run in the
/// foreground, with no state file).
#[test]
#[ignore = "needs $EARWIG_REAL_APP (the owner's test app)"]
fn the_owners_flow_app_tells_its_calls_story() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(app) = std::env::var_os("EARWIG_REAL_APP").map(PathBuf::from) else {
        return skip("no $EARWIG_REAL_APP");
    };
    let py = app.join(".venv/bin/python");
    let scratch = tmp_dir("real");
    let (moto, bedrock, port) = (free_port(), free_port(), free_port());
    let fakes_out = scratch.join("fakes.out");
    let fakes = Child(
        Command::new(&py)
            .current_dir(&app)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .args(["scripts/fake_aws.py", "serve", "--idle-hours", "1"])
            .args(["--port", &moto.to_string()])
            .args(["--bedrock-port", &bedrock.to_string()])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&fakes_out).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .expect("the fakes"),
    );
    let until = Instant::now() + Duration::from_secs(90);
    while !std::fs::read_to_string(&fakes_out)
        .unwrap_or_default()
        .lines()
        .any(|l| l == "ready")
    {
        assert!(Instant::now() < until, "the fakes did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("fakes: moto :{moto}, bedrock :{bedrock}; server :{port}");
    let script = format!(
        "cd '{}' && PYTHONDONTWRITEBYTECODE=1 PORT={port} ACCESS_LOG=0 \
         AWS_ENDPOINT_URL=http://127.0.0.1:{moto} \
         AWS_ENDPOINT_URL_BEDROCK_RUNTIME=http://127.0.0.1:{bedrock} \
         exec .venv/bin/python server.py",
        app.display()
    );
    let cmd = ["/bin/sh".to_string(), "-c".to_string(), script];
    let opts = SessionOptions {
        in_process: InProcessOptions {
            helpers_dir: Some(scratch.join("helpers")),
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    };
    let s = Session::launch_with(&cmd, opts).expect("launch");
    let mut v = SessionView::new(s);
    v.set_step_labels(&["node_id".to_string()]);
    v.set_step_functions(&[STEP_FUNCTION.to_string()]);
    v.set_own_packages(&["cfaas_engine", "cfaas_llm", "node_*"].map(String::from));
    let until = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < until, "the server did not listen");
        pump_for(&mut v, Duration::from_millis(200));
    }
    assert!(
        pump_until(&mut v, Duration::from_secs(20), |v| v
            .in_process()
            .is_some_and(|s| s.python.active())),
        "earwig's agent did not connect"
    );
    let pid = v.in_process().unwrap().python.pids[0];
    let body = r#"{"utterance": "what is 2 + 3"}"#;
    // Warm up (imports, the first S3 read), then the calls.
    let (_, warm) = post(port, "/flow/react-agent", body);
    println!("warm-up answer: {}", warm.lines().last().unwrap_or(""));
    pump_for(&mut v, Duration::from_millis(1500));
    let call = |path: &'static str| {
        move || {
            let (t, out) = post(port, path, body);
            assert!(out.starts_with("HTTP/1.1 200"), "{out}");
            t
        }
    };
    let aws = |o: &callpath::Outbound, what: &str| o.service.contains(what);

    // The react agent: its two nodes timed exactly, S3 before, DynamoDB
    // after.
    let nodes = ["agentExecutor_react0001", "flowResponse_react0001"];
    let (f, built) = profile_until(
        &mut v,
        "/flow/react-agent",
        pid,
        &call("/flow/react-agent"),
        &|b| has_steps(b, pid, &nodes),
    );
    let text = built.text();
    print_pane("/flow/react-agent", &text);
    picture("real-react-agent", &mut v, &f);
    picture_open("real-react-agent-open", &mut v, &f);
    let b = exact_block(&built, pid).unwrap_or_else(|| panic!("no exact steps:\n{text}"));
    let names = step_names(b);
    println!("react-agent runs: {names:?}");
    let at = |n: &str| names.iter().position(|x| x == n);
    assert!(
        at(nodes[0]).is_some() && at(nodes[0]) < at(nodes[1]),
        "{text}"
    );
    let step = |n: &str| b.step_rows.iter().find(|r| r.name == n).unwrap();
    let (first, last) = (step(nodes[0]), step(nodes[1]));
    assert_eq!(first.function.as_deref(), Some(STEP_FUNCTION), "{text}");
    assert!(b.steps_caption.contains(profile::TIMED_EXACTLY), "{text}");
    assert!(!text.contains("named calls"), "{text}");
    let get = b
        .outbound
        .iter()
        .find(|o| aws(o, "S3 GetObject"))
        .unwrap_or_else(|| panic!("no S3 GetObject:\n{text}"));
    let put = b
        .outbound
        .iter()
        .find(|o| aws(o, "DynamoDB PutItem"))
        .unwrap_or_else(|| panic!("no DynamoDB PutItem:\n{text}"));
    assert!(get.from_us < first.from_us, "{text}");
    assert!(put.from_us + 1000 > last.to_us, "{text}");
    assert_eq!(
        (get.link, put.link),
        (callpath::Link::Made, callpath::Link::Made)
    );
    assert!(
        built.summary.contains("agentExecutor_react0001"),
        "{}",
        built.summary
    );

    // The outer flow: its node calls the react agent on this same app.
    let (outer, built) = profile_until(&mut v, "/flow/outer", pid, &call("/flow/outer"), &|b| {
        has_steps(b, pid, &["callFlow_outer0001"])
            && b.blocks.iter().any(|x| {
                x.outbound
                    .iter()
                    .any(|o| matches!(o.link, callpath::Link::Inner(_)))
            })
    });
    let text = built.text();
    print_pane("/flow/outer", &text);
    picture("real-outer", &mut v, &outer);
    let b = exact_block(&built, pid).unwrap_or_else(|| panic!("no exact steps:\n{text}"));
    println!("outer runs: {:?}", step_names(b));
    let into = b
        .outbound
        .iter()
        .find(|o| o.to_app && o.request.contains("/flow/react-agent"))
        .unwrap_or_else(|| panic!("no call into the app:\n{text}"));
    assert_eq!(into.link, callpath::Link::Made, "{text}");
    let node = b
        .step_rows
        .iter()
        .find(|r| r.name == "callFlow_outer0001")
        .unwrap();
    assert!(node.outbound.iter().any(|(id, _)| *id == into.id), "{text}");
    let inner: Vec<&callpath::Outbound> = b
        .outbound
        .iter()
        .filter(|o| o.link == callpath::Link::Inner(into.id))
        .collect();
    assert!(inner.iter().any(|o| aws(o, "S3 GetObject")), "{text}");
    assert!(inner.iter().any(|o| aws(o, "DynamoDB PutItem")), "{text}");
    assert!(text.contains("calls the inner call made"), "{text}");
    // The inner call itself.
    let inner_row = row(&v, "/flow/react-agent", pid, Instant::now(), Duration::ZERO);
    if inner_row.ts_ms >= outer.ts_ms {
        let built = v.call_pane(&inner_row);
        print_pane("/flow/react-agent called by /flow/outer", &built.text());
        picture("real-outer-inner", &mut v, &inner_row);
        assert_eq!(built.called_from.as_ref().map(|c| c.0), Some(outer.id));
    }

    // Bedrock: its calls' times read (under a millisecond: "<1ms").
    let (f, built) = profile_until(
        &mut v,
        "/flow/react-agent",
        pid,
        &call("/flow/react-agent?bedrock=true"),
        &|b| has_steps(b, pid, &nodes[..1]),
    );
    let text = built.text();
    print_pane("/flow/react-agent?bedrock=true", &text);
    picture("real-react-agent-bedrock", &mut v, &f);
    let bedrock = text
        .lines()
        .find(|l| l.contains("· Bedrock"))
        .unwrap_or_else(|| panic!("no Bedrock call:\n{text}"));
    assert!(!bedrock.contains(" 0µs "), "{bedrock}");
    println!("\ntraffic the session saw:");
    for f in v.session().flows(&Default::default()) {
        use earwig_core::Tabular;
        println!(
            "  {:?} pid {:?} {} {} | service {} | status {}",
            f.direction,
            f.pid,
            f.cell(earwig_core::FlowColumn::Request, 0),
            f.cell(earwig_core::FlowColumn::Host, 0),
            f.cell(earwig_core::FlowColumn::Service, 0),
            f.cell(earwig_core::FlowColumn::Status, 0)
        );
    }
    v.session().stop();
    drop(v);
    drop(fakes);
    let _ = std::fs::remove_dir_all(&scratch);
}
