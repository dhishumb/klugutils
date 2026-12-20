//! Programs started under earwig, seen from inside (`earwig_core::inproc`):
//! a request to the app's real port becomes a decoded flow and a
//! connection row, its printed lines become logs, and a Python program's
//! functions and memory come from earwig's agent.
//!
//! Each test prints why and passes when it cannot run here: no
//! interposer in this build, no Python 3.8+, or an interpreter macOS
//! keeps DYLD_INSERT_LIBRARIES from (a protected or hardened binary).

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use earwig_core::inproc::{self, DyldPolicy, InProcessOptions};
use earwig_core::model::CodeOrigin;
use earwig_core::{
    Envelope, Event, Flow, ProbeState, ProfileRequest, ProfileSource, Session, SessionOptions,
};

/// One launched program at a time: they share the machine's ports and
/// CPU, and profiling windows must not starve each other.
static ONE: Mutex<()> = Mutex::new(());

fn skip(why: &str) {
    println!("SKIPPED: {why}");
    eprintln!("SKIPPED: {why}");
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("earwig-inproc-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn options(helpers: &Path) -> SessionOptions {
    SessionOptions {
        in_process: InProcessOptions {
            helpers_dir: Some(helpers.to_path_buf()),
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    }
}

/// A Python 3.8+ interpreter's real executable (not a shim): from
/// `EARWIG_TEST_PYTHON`, `uv python find`, or `python3` on PATH.
fn python() -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("EARWIG_TEST_PYTHON") {
        candidates.push(p.into());
    }
    if let Ok(out) = Command::new("uv")
        .args(["python", "find"])
        .env("UV_OFFLINE", "1")
        .output()
        && out.status.success()
    {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() {
            candidates.push(p.into());
        }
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
            && !exe.is_empty()
        {
            return Ok(exe.into());
        }
    }
    Err("no Python 3.8+ found (set EARWIG_TEST_PYTHON, or install python3 or uv)".into())
}

const APP: &str = r#"
import json, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

CACHE = []

def crunch_for_earwig(n):
    total = 0
    for i in range(n):
        total += (i * i) % 7
    return total

def remember_for_earwig(body):
    CACHE.append(bytearray(256 * 1024))
    return len(CACHE)

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        out = json.dumps({"crunch": crunch_for_earwig(150000)}).encode()
        print("handled GET " + self.path, flush=True)
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(out)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(out)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        n = remember_for_earwig(body)
        out = json.dumps({"stored": n}).encode()
        print("stored item %d" % n, flush=True)
        self.send_response(201)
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

/// Events until `done` says so, or the deadline.
fn collect(
    rx: &Receiver<Envelope>,
    within: Duration,
    seen: &mut Vec<Event>,
    mut done: impl FnMut(&[Event]) -> bool,
) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if done(seen) {
            return true;
        }
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(100)) {
            seen.push(env.event);
        }
    }
    done(seen)
}

fn port_from_logs(seen: &[Event]) -> Option<u16> {
    seen.iter().find_map(|e| match e {
        // Anywhere in the line: libtest prints its "test ... " first.
        Event::Log(l) => l
            .message
            .split("listening on ")
            .nth(1)
            .and_then(|p| p.trim().parse().ok()),
        _ => None,
    })
}

fn request(port: u16, raw: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn flow_for<'a>(seen: &'a [Event], method: &str, path_prefix: &str) -> Option<&'a Flow> {
    seen.iter().find_map(|e| match e {
        Event::Flow(f)
            if f.in_process
                && f.response.is_some()
                && f.http.as_ref().is_some_and(|h| {
                    h.method.as_deref() == Some(method)
                        && h.path
                            .as_deref()
                            .is_some_and(|p| p.starts_with(path_prefix))
                }) =>
        {
            Some(&**f)
        }
        _ => None,
    })
}

#[test]
fn python_app_requests_logs_functions_and_memory() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !inproc::interposer_built() {
        return skip("this build has no interposer (feature `interpose`)");
    }
    let py = match python() {
        Ok(p) => p,
        Err(e) => return skip(&e),
    };
    let traffic = match inproc::dyld_policy(&py) {
        DyldPolicy::Allowed => true,
        DyldPolicy::Ignored(why) | DyldPolicy::Unknown(why) => {
            skip(&format!(
                "{}: requests are not checked: {why}",
                py.display()
            ));
            false
        }
    };
    let dir = tmp_dir("py");
    std::fs::write(dir.join("app.py"), APP).unwrap();
    let mut opts = options(&dir.join("helpers"));
    opts.capture = false;
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("app.py").to_string_lossy().into_owned(),
    ];
    let s = Session::launch_with(&cmd, opts).expect("launch");
    let rx = s.subscribe();
    let mut seen = Vec::new();
    assert!(
        collect(&rx, Duration::from_secs(30), &mut seen, |e| port_from_logs(
            e
        )
        .is_some()),
        "the app did not print its port: {seen:?}"
    );
    let port = port_from_logs(&seen).unwrap();

    // A request to the app's real port.
    let reply = request(
        port,
        "GET /work?token=s3cret HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer abc\r\nConnection: close\r\n\r\n",
    );
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    let reply = request(
        port,
        "POST /items HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
    );
    assert!(reply.starts_with("HTTP/1.1 201"), "{reply}");

    // Its output: log lines.
    assert!(
        collect(&rx, Duration::from_secs(10), &mut seen, |e| {
            e.iter()
                .any(|e| matches!(e, Event::Log(l) if l.message.contains("handled GET /work")))
        }),
        "no log line for the request"
    );

    if traffic {
        let ok = collect(&rx, Duration::from_secs(10), &mut seen, |e| {
            flow_for(e, "GET", "/work").is_some() && flow_for(e, "POST", "/items").is_some()
        });
        assert!(
            ok,
            "no in-process flows: {:?}",
            s.flows(&Default::default())
        );
        let get = flow_for(&seen, "GET", "/work").unwrap();
        let req = get.http.as_ref().unwrap();
        let resp = get.response.as_ref().unwrap();
        assert_eq!(resp.status, Some(200));
        assert_eq!(get.local.port(), port, "the app's own port");
        assert!(
            resp.body_preview
                .as_deref()
                .unwrap_or("")
                .contains("crunch"),
            "{resp:?}"
        );
        // Secrets redacted by default.
        assert!(!req.path.as_deref().unwrap().contains("s3cret"), "{req:?}");
        assert!(req.headers.iter().all(|(_, v)| !v.contains("Bearer abc")));
        let post = flow_for(&seen, "POST", "/items").unwrap();
        assert_eq!(post.response.as_ref().unwrap().status, Some(201));
        assert_eq!(
            post.http.as_ref().unwrap().body_preview.as_deref(),
            Some("hello")
        );
        // Each flow has its connection row.
        let conn = get.connection_id.expect("connection id");
        assert!(
            s.connections(&Default::default())
                .iter()
                .any(|c| c.id == conn && c.local.port() == port),
            "no connection row {conn}: {:?}",
            s.connections(&Default::default())
        );
        assert!(seen.iter().any(|e| matches!(
            e,
            Event::InProcess(st) if st.traffic.state == ProbeState::Active
        )));
    }

    // Python functions: profile while the app works.
    let busy = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            let _ = request(
                port,
                "GET /busy HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
        }
    });
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(2),
        ..Default::default()
    })
    .unwrap();
    let ok = collect(&rx, Duration::from_secs(30), &mut seen, |e| {
        e.iter()
            .any(|e| matches!(e, Event::ProfileSample(p) if p.source == ProfileSource::PythonAgent))
    });
    busy.join().unwrap();
    assert!(ok, "no Python profile");
    let p = seen
        .iter()
        .find_map(|e| match e {
            Event::ProfileSample(p) if p.source == ProfileSource::PythonAgent => Some(p),
            _ => None,
        })
        .unwrap();
    let crunch = p
        .functions
        .iter()
        .find(|f| f.function == "crunch_for_earwig")
        .unwrap_or_else(|| panic!("crunch not sampled: {:?}", p.functions));
    assert_eq!(crunch.origin, Some(CodeOrigin::App));
    assert!(crunch.self_samples > 0);
    assert!(crunch.source.as_deref().unwrap_or("").contains("app.py"));

    // Python memory: tracemalloc sites, growth between snapshots.
    s.start_heap_polling(Duration::from_secs(1)).unwrap();
    let mut posted = 0;
    let ok = collect(&rx, Duration::from_secs(40), &mut seen, |e| {
        // Keep storing items while snapshots come.
        if posted < 30 {
            posted += 1;
            let _ = request(
                port,
                "POST /items HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx",
            );
        }
        e.iter()
            .filter_map(|e| match e {
                Event::HeapSnapshot(h) => h.python.as_ref(),
                _ => None,
            })
            .filter(|py| py.sites.iter().any(|s| s.function == "remember_for_earwig"))
            .count()
            >= 2
    });
    s.stop_heap_polling();
    assert!(ok, "no Python heap with the app's allocation site");
    let last = seen
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::HeapSnapshot(h) => h.python.as_ref(),
            _ => None,
        })
        .unwrap();
    let site = last
        .sites
        .iter()
        .find(|s| s.function == "remember_for_earwig")
        .unwrap();
    assert_eq!(site.origin, Some(CodeOrigin::App));
    assert!(site.bytes >= 256 * 1024, "{site:?}");
    assert!(site.file.ends_with("app.py"), "{site:?}");
    // Nothing of earwig's own agent shows as the app's memory.
    assert!(
        last.sites
            .iter()
            .all(|s| !s.file.contains("earwig_agent") && s.module != "linecache"),
        "{:?}",
        last.sites
    );

    let pid = s.pid();
    s.stop();
    drop(s);
    let t = Instant::now();
    while earwig_core::platform::is_alive(pid) && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run by [`rust_server_requests_and_connection_rows`] as the launched
/// program (it is this test binary): a plain `std::net` HTTP server. In a
/// normal test run it returns at once.
#[test]
fn serve_helper_for_in_process_tests() {
    if std::env::var_os(inproc::ENV_SOCKET).is_none() {
        return;
    }
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    println!("listening on {}", l.local_addr().unwrap().port());
    for s in l.incoming() {
        let Ok(mut s) = s else { continue };
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        let _ = r.read_line(&mut line);
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                break;
            }
        }
        println!("served {}", line.trim());
        let _ = s.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello rust\n",
        );
    }
}

#[test]
fn rust_server_requests_and_connection_rows() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !inproc::interposer_built() {
        return skip("this build has no interposer (feature `interpose`)");
    }
    let exe = std::env::current_exe().unwrap();
    if let DyldPolicy::Ignored(why) = inproc::dyld_policy(&exe) {
        return skip(&format!("the test binary ignores the interposer: {why}"));
    }
    let dir = tmp_dir("rs");
    let mut opts = options(&dir.join("helpers"));
    opts.capture = false;
    let cmd = [
        exe.to_string_lossy().into_owned(),
        "serve_helper_for_in_process_tests".into(),
        "--exact".into(),
        "--nocapture".into(),
        "--test-threads=1".into(),
    ];
    let s = Session::launch_with(&cmd, opts).expect("launch");
    let rx = s.subscribe();
    let mut seen = Vec::new();
    assert!(
        collect(&rx, Duration::from_secs(20), &mut seen, |e| port_from_logs(
            e
        )
        .is_some()),
        "the server did not print its port: {seen:?}"
    );
    let port = port_from_logs(&seen).unwrap();
    let reply = request(
        port,
        "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(reply.ends_with("hello rust\n"), "{reply}");
    let ok = collect(&rx, Duration::from_secs(10), &mut seen, |e| {
        flow_for(e, "GET", "/health").is_some()
            && e.iter()
                .any(|e| matches!(e, Event::Log(l) if l.message.contains("served GET /health")))
    });
    assert!(
        ok,
        "no flow or log line: {:?}",
        s.flows(&Default::default())
    );
    let f = flow_for(&seen, "GET", "/health").unwrap();
    assert_eq!(f.response.as_ref().unwrap().status, Some(200));
    assert_eq!(
        f.response.as_ref().unwrap().body_preview.as_deref(),
        Some("hello rust\n")
    );
    assert_eq!(f.pid, Some(s.pid()));
    let conn = f.connection_id.expect("connection id");
    // The connection row closes with the exchange's byte counts.
    let ok = collect(&rx, Duration::from_secs(10), &mut seen, |_| {
        s.connections(&Default::default()).iter().any(|c| {
            c.id == conn
                && c.state == earwig_core::ConnState::Closed
                && c.bytes_out.unwrap_or(0) > 0
        })
    });
    assert!(ok, "{:?}", s.connections(&Default::default()));
    // Not Python: the agent never connects; the status says so.
    s.stop();
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Python app that, for each request it serves, calls a local "model
/// server" over plain HTTP twice: with urllib (a blocking socket) and with
/// asyncio streams (a non-blocking connect, as httpx and aiohttp do).
const CALLER: &str = r#"
import asyncio, json, sys, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODEL = int(sys.argv[1])
# No proxy, whatever the environment says.
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))

def ask_blocking(q):
    req = urllib.request.Request(
        "http://127.0.0.1:%d/invocations" % MODEL,
        data=json.dumps({"method": "generate", "prompt": q}).encode(),
        headers={"content-type": "application/json"},
        method="POST",
    )
    with OPENER.open(req, timeout=10) as r:
        return r.read()

async def ask_async(q):
    r, w = await asyncio.open_connection("127.0.0.1", MODEL)
    body = json.dumps({"method": "embed", "text": q}).encode()
    w.write(
        b"POST /invocations HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n"
        + b"Content-Length: %d\r\nConnection: close\r\n\r\n" % len(body)
        + body
    )
    await w.drain()
    data = await r.read()
    w.close()
    return data

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        a = ask_blocking("hi")
        b = asyncio.run(ask_async("hi"))
        out = json.dumps({"blocking": len(a), "async": len(b)}).encode()
        print("asked the model", flush=True)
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

/// A stand-in for a local model server, not started by earwig: answers
/// every `POST /invocations` with JSON.
fn model_server() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; len];
            let _ = r.read_exact(&mut body);
            let out = br#"{"answer":"42","tokens":3}"#;
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    out.len()
                )
                .as_bytes(),
            );
            let _ = s.write_all(out);
        }
    });
    port
}

/// The open item "a server calling a local model shows only byte
/// counts": an app started under earwig makes plain-HTTP calls to another
/// local server, and each call is a decoded outbound flow (method, path,
/// status, both bodies) with its connection row, without capture or a
/// proxy.
#[test]
fn python_app_outgoing_calls_to_a_local_server() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !inproc::interposer_built() {
        return skip("this build has no interposer (feature `interpose`)");
    }
    let py = match python() {
        Ok(p) => p,
        Err(e) => return skip(&e),
    };
    if let DyldPolicy::Ignored(why) | DyldPolicy::Unknown(why) = inproc::dyld_policy(&py) {
        return skip(&format!("{}: {why}", py.display()));
    }
    let model = model_server();
    let dir = tmp_dir("out");
    std::fs::write(dir.join("caller.py"), CALLER).unwrap();
    let mut opts = options(&dir.join("helpers"));
    opts.capture = false;
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("caller.py").to_string_lossy().into_owned(),
        model.to_string(),
    ];
    let s = Session::launch_with(&cmd, opts).expect("launch");
    let rx = s.subscribe();
    let mut seen = Vec::new();
    assert!(
        collect(&rx, Duration::from_secs(30), &mut seen, |e| port_from_logs(
            e
        )
        .is_some()),
        "the app did not print its port: {seen:?}"
    );
    let port = port_from_logs(&seen).unwrap();
    let reply = request(
        port,
        "GET /ask HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");

    let outgoing = |e: &[Event], marker: &str| -> Option<Flow> {
        e.iter().rev().find_map(|e| match e {
            Event::Flow(f)
                if f.in_process
                    && f.direction == earwig_core::model::Direction::Outbound
                    && f.remote.port() == model
                    && f.response.is_some()
                    && f.http.as_ref().is_some_and(|h| {
                        h.body_preview
                            .as_deref()
                            .is_some_and(|b| b.contains(marker))
                    }) =>
            {
                Some((**f).clone())
            }
            _ => None,
        })
    };
    let ok = collect(&rx, Duration::from_secs(15), &mut seen, |e| {
        outgoing(e, "generate").is_some()
            && outgoing(e, "embed").is_some()
            && flow_for(e, "GET", "/ask").is_some()
    });
    assert!(
        ok,
        "outgoing calls not decoded: {:#?}",
        s.flows(&Default::default())
    );
    for marker in ["generate", "embed"] {
        let f = outgoing(&seen, marker).unwrap();
        let req = f.http.as_ref().unwrap();
        let resp = f.response.as_ref().unwrap();
        assert_eq!(req.method.as_deref(), Some("POST"), "{marker}");
        assert_eq!(req.path.as_deref(), Some("/invocations"), "{marker}");
        assert_eq!(resp.status, Some(200), "{marker}");
        assert!(
            resp.body_preview
                .as_deref()
                .is_some_and(|b| b.contains("\"answer\"")),
            "{marker}: {resp:?}"
        );
        assert!(f.remote.ip().is_loopback());
        assert_eq!(f.pid, Some(s.pid()));
        // Its connection row: outbound to the model's port.
        let conn = f.connection_id.expect("connection id");
        let ok = collect(&rx, Duration::from_secs(10), &mut seen, |_| {
            s.connections(&Default::default())
                .iter()
                .any(|c| c.id == conn && c.remote.port() == model)
        });
        assert!(ok, "{:?}", s.connections(&Default::default()));
    }
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Log(l) if l.message.contains("asked the model")))
    );
    let pid = s.pid();
    s.stop();
    drop(s);
    let t = Instant::now();
    while earwig_core::platform::is_alive(pid) && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
