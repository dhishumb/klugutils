//! Profile for one call, against real programs: a Python API started
//! under earwig that calls a second Python process (its "service") for
//! each request, beside a Node process and a native one. With profiling
//! on, the samples taken while one call was in flight are cut out of the
//! windows per process (`profile::timeline::slice_call`): the API's own
//! work first, then the API waiting on its socket while the service
//! works. Then the same with JavaScript: a Node service on its own, and
//! the Python API calling a Node service, its inspector open as under
//! `earwig run --node-inspect`; V8's sample times placed on earwig's
//! clock (`profile::node::match_clock`) and checked against the times the
//! service itself marks around its work.
//!
//! Each test prints why and passes when it cannot run here: no
//! interposer in this build, no Python 3.8+, an interpreter macOS keeps
//! DYLD_INSERT_LIBRARIES from, or no `node`.
//!
//! `EARWIG_CALL_PROFILE_EXPORT=<file>` also writes the session to that
//! file (how `earwig-ui`'s recorded fixture was made), and
//! `EARWIG_CALL_PROFILE_NODE_EXPORT=<file>` the mixed Python and Node one.

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use earwig_core::inproc::{self, DyldPolicy, InProcessOptions};
use earwig_core::profile::timeline::{ProcessSlice, slice_call};
use earwig_core::{Envelope, Event, Flow, ProfileRequest, ProfileSample, Session, SessionOptions};

fn skip(why: &str) {
    println!("SKIPPED: {why}");
    eprintln!("SKIPPED: {why}");
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("earwig-call-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A Python 3.8+ interpreter's real executable (as `in_process.rs`).
fn python() -> Result<PathBuf, String> {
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
            && !exe.is_empty()
        {
            return Ok(exe.into());
        }
    }
    Err("no Python 3.8+ found (set EARWIG_TEST_PYTHON, or install python3)".into())
}

/// The API: its own work, then a call to the service, for `/chain`;
/// `/fixed` is a fixed amount of work (for the overhead measurement).
const API: &str = include_str!("fixtures/call_profile/api.py");

/// The service the API calls: 200 ms of work per request.
const SERVICE: &str = include_str!("fixtures/call_profile/service.py");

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

fn get(port: u16, path: &str) -> (String, Duration) {
    let t = Instant::now();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    (out, t.elapsed())
}

/// Inbound `/chain` flows with their response, from the app's own pid.
fn chain_flows(seen: &[Event], pid: u32) -> Vec<Flow> {
    let mut out: Vec<Flow> = Vec::new();
    for e in seen {
        if let Event::Flow(f) = e
            && f.in_process
            && f.pid == Some(pid)
            && f.end_ms.is_some()
            && f.direction == earwig_core::model::Direction::Inbound
            && f.http
                .as_ref()
                .is_some_and(|h| h.path.as_deref().is_some_and(|p| p.starts_with("/chain")))
        {
            out.retain(|x| x.id != f.id);
            out.push((**f).clone());
        }
    }
    out
}

fn profiles(seen: &[Event]) -> Vec<ProfileSample> {
    seen.iter()
        .filter_map(|e| match e {
            Event::ProfileSample(p) => Some((**p).clone()),
            _ => None,
        })
        .collect()
}

/// Where in the call a process was busy: the mean stretch of its busy
/// samples (0 the start, 1 the end).
fn busy_center(s: &ProcessSlice) -> f64 {
    let (mut sum, mut n) = (0.0, 0.0);
    for (i, b) in s.lane.iter().enumerate() {
        sum += i as f64 * f64::from(b.busy);
        n += f64::from(b.busy);
    }
    sum / n.max(1.0) / s.lane.len() as f64
}

struct App {
    s: Session,
    port: u16,
    dir: PathBuf,
    seen: Vec<Event>,
    rx: Receiver<Envelope>,
}

/// The Node service (`service.js`): JavaScript work per request, each
/// marked on stderr with its own wall-clock times.
const NODE_SERVICE: &str = include_str!("fixtures/call_profile/service.js");

/// `node`, when installed.
fn node() -> Option<PathBuf> {
    let out = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !p.is_empty()).then(|| p.into())
}

/// Launches change the working directory for a moment: one at a time.
static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Launch `cmd` in `dir` (as an app is started in its folder: earwig's
/// agent names the app's own files relative to it), with the Node
/// inspector open in every node process when `node_inspect` (as
/// `earwig run --node-inspect`), and wait for `port_line` in its output.
fn launch(
    dir: &Path,
    cmd: &[String],
    in_process: bool,
    node_inspect: bool,
    port_line: &str,
) -> (Session, Receiver<Envelope>, Vec<Event>, u16) {
    let opts = SessionOptions {
        in_process: if in_process {
            InProcessOptions {
                helpers_dir: Some(dir.join("helpers")),
                ..InProcessOptions::ON
            }
        } else {
            InProcessOptions::OFF
        },
        capture: false,
        profile: earwig_core::ProfileOptions {
            node_inspect,
            ..Default::default()
        },
        ..SessionOptions::default()
    };
    let s = {
        let _one = LAUNCH.lock().unwrap_or_else(|e| e.into_inner());
        let back = std::env::current_dir().unwrap();
        std::env::set_current_dir(dir).unwrap();
        let s = Session::launch_with(cmd, opts);
        std::env::set_current_dir(back).unwrap();
        s.expect("launch")
    };
    let rx = s.subscribe();
    let mut seen = Vec::new();
    let port = |e: &[Event]| -> Option<u16> {
        e.iter().find_map(|e| match e {
            Event::Log(l) => l
                .message
                .split(port_line)
                .nth(1)
                .and_then(|p| p.trim().parse().ok()),
            _ => None,
        })
    };
    assert!(
        collect(&rx, Duration::from_secs(30), &mut seen, |e| port(e)
            .is_some()),
        "the app did not print its port: {seen:?}"
    );
    let p = port(&seen).unwrap();
    (s, rx, seen, p)
}

/// The Python API and its service: `service.py`, or `service.js` under
/// `node` (the inspector open, as `earwig run --node-inspect`).
fn start_app(name: &str, py: &Path, extra: &[Vec<String>], node: Option<&Path>) -> App {
    let dir = tmp_dir(name);
    std::fs::write(dir.join("api.py"), API).unwrap();
    std::fs::write(dir.join("service.py"), SERVICE).unwrap();
    std::fs::write(dir.join("service.js"), NODE_SERVICE).unwrap();
    let mut cmd = vec![
        py.to_string_lossy().into_owned(),
        dir.join("api.py").to_string_lossy().into_owned(),
        serde_json::to_string(extra).unwrap(),
    ];
    if let Some(node) = node {
        cmd.push(
            serde_json::to_string(&[
                node.to_string_lossy().into_owned(),
                dir.join("service.js").to_string_lossy().into_owned(),
            ])
            .unwrap(),
        );
    }
    let (s, rx, mut seen, port) = launch(&dir, &cmd, true, node.is_some(), "listening on ");
    // The Python processes' agents: the API's, and the service's when it
    // is Python.
    let agents = if node.is_some() { 1 } else { 2 };
    let ok = collect(&rx, Duration::from_secs(20), &mut seen, |e| {
        e.iter().any(|e| {
            matches!(e, Event::InProcess(st) if st.python.active() && st.python.pids.len() >= agents)
        })
    });
    assert!(ok, "{agents} Python agents did not connect");
    App {
        s,
        port,
        dir,
        seen,
        rx,
    }
}

fn stop_app(a: App) {
    let pid = a.s.pid();
    a.s.stop();
    drop(a.s);
    let t = Instant::now();
    while earwig_core::platform::is_alive(pid) && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&a.dir);
}

fn ready() -> Option<PathBuf> {
    if !inproc::interposer_built() {
        skip("this build has no interposer (feature `interpose`)");
        return None;
    }
    let py = match python() {
        Ok(p) => p,
        Err(e) => {
            skip(&e);
            return None;
        }
    };
    if let DyldPolicy::Ignored(why) | DyldPolicy::Unknown(why) = inproc::dyld_policy(&py) {
        skip(&format!("{}: {why}", py.display()));
        return None;
    }
    Some(py)
}

#[test]
fn one_calls_profile_across_two_python_processes() {
    let Some(py) = ready() else { return };
    let mut extra = vec![vec!["/bin/sleep".to_string(), "600".to_string()]];
    if let Ok(out) = Command::new("node").arg("--version").output()
        && out.status.success()
    {
        extra.push(vec![
            "node".into(),
            "-e".into(),
            "setInterval(() => {}, 1000)".into(),
        ]);
    }
    let mut a = start_app("two", &py, &extra, None);
    let api_pid = a.s.pid();
    // As "Profile the next calls" does: windows one after another.
    a.s.start_profile(ProfileRequest {
        duration: Duration::from_secs(2),
        interval: Duration::from_millis(5),
        repeat: true,
        ..Default::default()
    })
    .unwrap();
    // Let the first window start, then make calls (one with a secret in
    // its query: it must not reach any frame).
    std::thread::sleep(Duration::from_millis(400));
    for i in 0..3 {
        let (reply, took) = get(a.port, &format!("/chain?token=s3cret-{i}"));
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(took >= Duration::from_millis(250), "{took:?}");
        std::thread::sleep(Duration::from_millis(150));
    }
    // Windows covering every call.
    let ok = collect(&a.rx, Duration::from_secs(30), &mut a.seen, |e| {
        let flows = chain_flows(e, api_pid);
        let ps = profiles(e);
        flows.len() >= 3
            && ps.iter().any(|p| {
                p.timelines
                    .iter()
                    .any(|t| t.start_us / 1000 + t.span_us / 1000 >= flows[2].end_ms.unwrap())
            })
    });
    assert!(
        ok,
        "no windows covering the calls: {:#?}",
        profiles(&a.seen).len()
    );
    // The overview names the app's children (service, node, sleep).
    let _ = collect(&a.rx, Duration::from_secs(15), &mut a.seen, |e| {
        e.iter()
            .any(|e| matches!(e, Event::Overview(o) if o.process.children.len() > extra.len()))
    });
    a.s.stop_profile();
    let ps = profiles(&a.seen);
    let flows = chain_flows(&a.seen, api_pid);
    // The call best covered by sampling (one may straddle two windows).
    let (f, slice) = flows
        .iter()
        .map(|f| (f, slice_call(&ps, f.ts_ms, f.end_ms.unwrap())))
        .max_by_key(|(_, s)| s.processes.iter().map(|p| p.covered_us).sum::<u64>())
        .unwrap();
    let span = slice.span_us();
    println!(
        "call {} ms: {:#?}",
        span / 1000,
        slice
            .processes
            .iter()
            .map(|p| (
                p.pid,
                &p.process,
                p.samples,
                p.busy(),
                p.waiting,
                p.covered_us
            ))
            .collect::<Vec<_>>()
    );
    let api = slice
        .processes
        .iter()
        .find(|p| p.pid == api_pid)
        .expect("the API's samples");
    let service = slice
        .processes
        .iter()
        .find(|p| p.pid != api_pid)
        .expect("the service's samples");
    assert!(
        api.covered_us * 10 >= span * 8,
        "{} of {span}",
        api.covered_us
    );
    // The API's own work, by name, from the app's file.
    let mine = api
        .functions
        .iter()
        .find(|x| x.function == "api_crunch_for_earwig")
        .expect("api_crunch_for_earwig sampled");
    assert!(mine.self_samples >= 4, "{mine:?}");
    assert!(mine.source.as_deref().unwrap_or("").contains("api.py"));
    // ... and its waiting on the service (http.client reading the reply).
    assert!(api.waiting > 0);
    let theirs = service
        .functions
        .iter()
        .find(|x| x.function == "service_crunch_for_earwig")
        .expect("service_crunch_for_earwig sampled");
    assert!(theirs.self_samples >= 15, "{theirs:?}");
    assert!(!service.few());
    // The service's work was not counted in the API's process.
    assert!(
        !api.functions
            .iter()
            .any(|x| x.function == "service_crunch_for_earwig")
    );
    // On the call's time axis: the API worked first, the service after.
    assert!(
        busy_center(api) < busy_center(service),
        "api {} service {}",
        busy_center(api),
        busy_center(service)
    );
    // Only what was sampled while the call was in flight: the service's
    // 200 ms of work is about 40 samples at 5 ms, not a window's worth.
    assert!(theirs.self_samples <= (span / service.interval_us) + 5);
    // Each request's thread by its own name, though it had ended (and its
    // id was reused) before the window replied.
    let handlers: std::collections::BTreeSet<&str> = ps
        .iter()
        .flat_map(|p| &p.timelines)
        .filter(|t| t.pid == api_pid)
        .flat_map(|t| &t.stacks)
        .map(|s| s.thread.as_str())
        .filter(|n| n.contains("process_request_thread"))
        .collect();
    assert!(handlers.len() >= 3, "{handlers:?}");
    // No secret anywhere in what profiling kept.
    let text = serde_json::to_string(&ps).unwrap();
    assert!(!text.contains("s3cret"), "a query value reached a profile");
    assert!(f.http.as_ref().unwrap().path.as_deref().is_some());
    if let Some(path) = std::env::var_os("EARWIG_CALL_PROFILE_EXPORT") {
        a.s.export_to(&path).unwrap();
        println!("exported to {}", PathBuf::from(path).display());
    }
    stop_app(a);
}

/// What profiling costs the app: `/fixed` (a fixed amount of Python
/// work) timed 200 times with profiling off, then on ("Profile the next
/// calls"). Prints the numbers; asserts only a loose bound. Run with
/// `--ignored --nocapture`.
#[test]
#[ignore]
fn call_profiling_overhead_on_a_real_python_app() {
    let Some(py) = ready() else { return };
    let mut a = start_app("cost", &py, &[], None);
    let run = |a: &App| -> Vec<f64> {
        let mut v: Vec<f64> = (0..200)
            .map(|_| get(a.port, "/fixed").1.as_secs_f64() * 1000.0)
            .collect();
        v.sort_by(|x, y| x.partial_cmp(y).unwrap());
        v
    };
    let stats = |v: &[f64]| {
        (
            v.iter().sum::<f64>() / v.len() as f64,
            v[v.len() / 2],
            v[v.len() * 95 / 100],
        )
    };
    let _ = run(&a); // warm up
    let off = run(&a);
    a.s.start_profile(ProfileRequest {
        duration: Duration::from_secs(3),
        interval: Duration::from_millis(5),
        repeat: true,
        ..Default::default()
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let on = run(&a);
    a.s.stop_profile();
    std::thread::sleep(Duration::from_millis(3500));
    let off2 = run(&a);
    let _ = collect(&a.rx, Duration::from_secs(1), &mut a.seen, |_| false);
    let (mo, po, p95o) = stats(&off);
    let (mn, pn, p95n) = stats(&on);
    let (m2, p2, p952) = stats(&off2);
    let samples: u64 = profiles(&a.seen).iter().map(|p| p.sample_count).sum();
    let times: usize = profiles(&a.seen).iter().map(|p| p.timeline_bytes()).sum();
    println!(
        "OVERHEAD /fixed ms (mean, median, p95): off {mo:.2} {po:.2} {p95o:.2} | on {mn:.2} {pn:.2} {p95n:.2} | off again {m2:.2} {p2:.2} {p952:.2} | +{:.1}% mean, +{:.1}% median | {} windows, {samples} samples, {times} bytes of per-sample times",
        (mn / mo - 1.0) * 100.0,
        (pn / po - 1.0) * 100.0,
        profiles(&a.seen).len()
    );
    assert!(pn < po * 2.0, "profiling more than doubled a call");
    stop_app(a);
}

// ------------------------------------------------------------------ Node

fn node_ready() -> Option<PathBuf> {
    let n = node();
    if n.is_none() {
        skip("node is not installed");
    }
    n
}

fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64
}

/// The service's own marks around each `/work`: start and end, µs on
/// the wall clock (`performance.timeOrigin + performance.now()`).
fn crunch_marks(seen: &[Event]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = seen
        .iter()
        .filter_map(|e| match e {
            Event::Log(l) => {
                let mut w = l.message.split_whitespace();
                if w.next() != Some("crunch") {
                    return None;
                }
                Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?))
            }
            _ => None,
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Every Node sample in `ps` in `node_crunch_for_earwig`'s marked loop, at its
/// placed time (µs since the epoch).
fn crunch_samples(ps: &[ProfileSample]) -> Vec<u64> {
    let mut out = Vec::new();
    for t in ps.iter().flat_map(|p| &p.timelines) {
        if t.source != earwig_core::ProfileSource::NodeInspector {
            continue;
        }
        for i in 0..t.len() {
            let names: Vec<&str> = t.stacks[t.stack[i] as usize]
                .frames
                .iter()
                .map(|f| t.frames[*f as usize].function.as_str())
                .collect();
            // In the marked loop: the handler itself, or the clock it
            // reads; not what it calls after the end mark (the mark's
            // own `console.error`, the reply).
            let Some(at) = names.iter().position(|n| *n == "node_crunch_for_earwig") else {
                continue;
            };
            if names[at + 1..].iter().all(|n| *n == "now") {
                out.push(t.start_us + u64::from(t.at_us[i]));
            }
        }
    }
    out.sort();
    out
}

/// How far earwig placed the service's work from where the service says
/// it was, per marked call that one Node window covered from 20 ms before
/// to 20 ms after. Sampling puts the first crunch sample up to one
/// interval after the start and the last up to one before the end; an
/// offset `d` between the clocks moves both the same way, so
/// `((first - start) - (end - last)) / 2` estimates `d` with the
/// sampling's part mostly cancelled (µs).
fn placement(ps: &[ProfileSample], marks: &[(u64, u64)]) -> Vec<f64> {
    let samples = crunch_samples(ps);
    let covered = |a: u64, b: u64| {
        ps.iter()
            .flat_map(|p| &p.timelines)
            .filter(|t| t.source == earwig_core::ProfileSource::NodeInspector)
            .any(|t| t.start_us + 20_000 <= a && t.start_us + t.span_us >= b + 20_000)
    };
    marks
        .iter()
        .filter(|&&(a, b)| covered(a, b))
        .filter_map(|&(a, b)| {
            let inside: Vec<u64> = samples
                .iter()
                .copied()
                .filter(|s| *s + 50_000 >= a && *s <= b + 50_000)
                .collect();
            let (f, l) = (*inside.first()?, *inside.last()?);
            Some(((f as f64 - a as f64) - (b as f64 - l as f64)) / 2.0)
        })
        .collect()
}

fn service_cmd(node: &Path, dir: &Path) -> Vec<String> {
    std::fs::write(dir.join("service.js"), NODE_SERVICE).unwrap();
    vec![
        node.to_string_lossy().into_owned(),
        dir.join("service.js").to_string_lossy().into_owned(),
    ]
}

fn end_session(s: Session, dir: &Path) {
    let pid = s.pid();
    s.stop();
    drop(s);
    let t = Instant::now();
    while earwig_core::platform::is_alive(pid) && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn one_calls_profile_in_a_node_app() {
    let Some(node) = node_ready() else { return };
    let dir = tmp_dir("node");
    let cmd = service_cmd(&node, &dir);
    let (s, rx, mut seen, port) = launch(&dir, &cmd, false, true, "service on ");
    assert!(s.profile_status().node_inspect);
    // As "Profile the next calls" does.
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(2),
        interval: Duration::from_millis(5),
        repeat: true,
        ..Default::default()
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let mut calls = Vec::new();
    for i in 0..8 {
        let t0 = now_us();
        let (reply, _) = get(port, &format!("/work?token=s3cret-{i}"));
        let t1 = now_us();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        calls.push((t0, t1));
        std::thread::sleep(Duration::from_millis(150));
    }
    let last = calls.last().unwrap().1;
    let ok = collect(&rx, Duration::from_secs(30), &mut seen, |e| {
        profiles(e)
            .iter()
            .flat_map(|p| &p.timelines)
            .any(|t| t.start_us + t.span_us >= last)
    });
    assert!(ok, "no Node window covering the calls");
    s.stop_profile();
    let ps = profiles(&seen);
    let node_windows: Vec<&ProfileSample> = ps
        .iter()
        .filter(|p| p.source == earwig_core::ProfileSource::NodeInspector)
        .collect();
    assert!(!node_windows.is_empty(), "{ps:#?}");
    for p in &node_windows {
        assert!(p.untimed_reason.is_none(), "{:?}", p.untimed_reason);
        let t = &p.timelines[0];
        assert!(t.clock_error_us <= earwig_core::profile::node::MAX_CLOCK_ERROR_US);
        assert!(
            t.process.ends_with(&format!("(pid {})", t.pid)),
            "{}",
            t.process
        );
    }
    let errors: Vec<u64> = node_windows
        .iter()
        .map(|p| p.timelines[0].clock_error_us)
        .collect();
    // Measured: where the samples were placed against the service's own
    // marks around its work.
    let marks = crunch_marks(&seen);
    assert!(marks.len() >= 8, "{marks:?}");
    let d = placement(&ps, &marks);
    let mean = d.iter().sum::<f64>() / d.len().max(1) as f64;
    let interval = node_windows[0].timelines[0].interval_us as f64;
    println!(
        "CLOCK node: stated error per window (µs) {errors:?}; sampling interval {interval} µs; \
         measured offset per call (µs) {d:?}, mean {mean:.0}"
    );
    assert!(d.len() >= 3, "too few calls covered end to end: {d:?}");
    let worst = errors.iter().copied().max().unwrap_or(0) as f64;
    // End to end this measures more than the clock (that is
    // `profile::node`'s `the_inspector_clock_is_placed_within_its_stated_error`):
    // V8 also takes a sample of its own just after the loop at times,
    // inside the handler, which pulls the estimate late by up to half an
    // interval. So: within the stated error plus one interval per call,
    // and plus half an interval on average.
    for x in &d {
        assert!(
            x.abs() <= worst + interval + 1000.0,
            "{x} µs off (stated ±{worst})"
        );
    }
    assert!(
        mean.abs() <= worst + interval / 2.0 + 1000.0,
        "{mean} µs off on average (stated ±{worst})"
    );
    // Each call's own slice: the service's JavaScript, by name and line.
    // V8 itself names the handler only in some windows: code it optimized
    // with the handler inlined while no profile was running comes back as
    // the caller (`emit`), so the call is one from a window that names it.
    let crunch_in = |s: &earwig_core::profile::timeline::CallSlice| {
        s.processes
            .first()
            .and_then(|p| {
                p.functions
                    .iter()
                    .find(|f| f.function == "node_crunch_for_earwig")
            })
            .map_or(0, |f| f.self_samples)
    };
    let (call, slice) = calls
        .iter()
        .map(|&(a, b)| ((a, b), slice_call(&ps, a / 1000, b / 1000 + 1)))
        .max_by_key(|(_, s)| crunch_in(s))
        .unwrap();
    println!(
        "call {call:?}: {:#?}",
        slice
            .processes
            .iter()
            .map(|p| (
                p.pid,
                &p.process,
                p.samples,
                p.busy(),
                p.waiting,
                p.covered_us,
                p.clock_error_us
            ))
            .collect::<Vec<_>>()
    );
    let js = &slice.processes[0];
    assert_eq!(js.source, earwig_core::ProfileSource::NodeInspector);
    assert!(
        js.covered_us * 10 >= slice.span_us() * 8,
        "{}",
        js.covered_us
    );
    let crunch = js
        .functions
        .iter()
        .find(|f| f.function == "node_crunch_for_earwig")
        .unwrap_or_else(|| panic!("node_crunch_for_earwig not sampled: {:#?}", js.functions));
    assert!(crunch.self_samples >= 15, "{crunch:?}");
    assert!(
        crunch
            .source
            .as_deref()
            .unwrap_or("")
            .starts_with("service.js:"),
        "{crunch:?}"
    );
    assert!(!js.few());
    // Only the call's samples: 200 ms at 5 ms is about 40, not a window's.
    assert!(crunch.self_samples <= slice.span_us() / js.interval_us + 5);
    // The flame graph's tree: the JavaScript thread, then the frames.
    assert_eq!(
        js.call_tree.children[0].function,
        earwig_core::profile::node::JS_THREAD
    );
    // No secret in what profiling kept.
    let text = serde_json::to_string(&ps).unwrap();
    assert!(!text.contains("s3cret"), "a query value reached a profile");
    end_session(s, &dir);
}

/// A node whose inspector is closed is left closed: asking for Node
/// profiling says how to open it, and earwig opens nothing in the
/// process (no `SIGUSR1`: it still listens only on its own port).
#[test]
fn a_node_without_its_inspector_is_left_closed() {
    let Some(node) = node_ready() else { return };
    let dir = tmp_dir("node-closed");
    let cmd = service_cmd(&node, &dir);
    let (s, rx, mut seen, port) = launch(&dir, &cmd, false, false, "service on ");
    assert!(!s.profile_status().node_inspect);
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(1),
        interval: Duration::from_millis(5),
        repeat: true,
        runtime: earwig_core::Runtime::Node,
    })
    .unwrap();
    let said = collect(&rx, Duration::from_secs(15), &mut seen, |e| {
        e.iter()
            .any(|e| matches!(e, Event::Notice(n) if n.message.contains("--inspect")))
    });
    assert!(said, "no notice saying how to open the inspector: {seen:?}");
    let own: Vec<u16> = earwig_core::platform::listen_sockets()
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.pid == s.pid())
        .map(|l| l.port)
        .collect();
    assert_eq!(
        own,
        vec![port],
        "the node process listens on more than its port"
    );
    assert!(profiles(&seen).is_empty());
    end_session(s, &dir);
}

#[test]
fn one_calls_profile_across_python_and_node() {
    let Some(py) = ready() else { return };
    let Some(node) = node_ready() else { return };
    let mut a = start_app("mixed", &py, &[], Some(&node));
    let api_pid = a.s.pid();
    a.s.start_profile(ProfileRequest {
        duration: Duration::from_secs(2),
        interval: Duration::from_millis(5),
        repeat: true,
        ..Default::default()
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(600));
    for i in 0..3 {
        let (reply, took) = get(a.port, &format!("/chain?token=s3cret-{i}"));
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(took >= Duration::from_millis(250), "{took:?}");
        std::thread::sleep(Duration::from_millis(150));
    }
    // Windows of both runtimes covering every call.
    let ok = collect(&a.rx, Duration::from_secs(30), &mut a.seen, |e| {
        let flows = chain_flows(e, api_pid);
        if flows.len() < 3 {
            return false;
        }
        let ps = profiles(e);
        let covers = |src: earwig_core::ProfileSource| {
            ps.iter().flat_map(|p| &p.timelines).any(|t| {
                t.source == src && t.start_us / 1000 + t.span_us / 1000 >= flows[2].end_ms.unwrap()
            })
        };
        covers(earwig_core::ProfileSource::PythonAgent)
            && covers(earwig_core::ProfileSource::NodeInspector)
    });
    assert!(ok, "no windows of both runtimes covering the calls");
    let _ = collect(&a.rx, Duration::from_secs(15), &mut a.seen, |e| {
        e.iter()
            .any(|e| matches!(e, Event::Overview(o) if !o.process.children.is_empty()))
    });
    a.s.stop_profile();
    let ps = profiles(&a.seen);
    let flows = chain_flows(&a.seen, api_pid);
    // A call from a window where V8 named the service's handler (see
    // `one_calls_profile_in_a_node_app`).
    let named = |s: &earwig_core::profile::timeline::CallSlice| {
        s.processes
            .iter()
            .flat_map(|p| &p.functions)
            .find(|f| f.function == "node_crunch_for_earwig")
            .map_or(0, |f| f.self_samples)
    };
    let (_, slice) = flows
        .iter()
        .map(|f| (f, slice_call(&ps, f.ts_ms, f.end_ms.unwrap())))
        .max_by_key(|(_, s)| named(s))
        .unwrap();
    let span = slice.span_us();
    println!(
        "mixed call {} ms: {:#?}",
        span / 1000,
        slice
            .processes
            .iter()
            .map(|p| (
                p.pid,
                &p.process,
                p.source,
                p.samples,
                p.busy(),
                p.waiting,
                p.covered_us,
                p.clock_error_us
            ))
            .collect::<Vec<_>>()
    );
    let api = slice
        .processes
        .iter()
        .find(|p| p.pid == api_pid)
        .expect("the API's samples");
    let js = slice
        .processes
        .iter()
        .find(|p| p.source == earwig_core::ProfileSource::NodeInspector)
        .expect("the Node service's samples");
    assert!(
        api.functions
            .iter()
            .any(|x| x.function == "api_crunch_for_earwig")
    );
    assert!(api.waiting > 0);
    let theirs = js
        .functions
        .iter()
        .find(|x| x.function == "node_crunch_for_earwig")
        .expect("node_crunch_for_earwig sampled");
    assert!(theirs.self_samples >= 15, "{theirs:?}");
    assert!(
        js.covered_us * 10 >= span * 8,
        "{} of {span}",
        js.covered_us
    );
    // One axis: the API worked first, the Node service after.
    assert!(
        busy_center(api) < busy_center(js),
        "api {} node {}",
        busy_center(api),
        busy_center(js)
    );
    let text = serde_json::to_string(&ps).unwrap();
    assert!(!text.contains("s3cret"), "a query value reached a profile");
    // earwig's own talk with the inspector is not the service's traffic
    // (the interposer in node sees it arrive): only the API's calls.
    let node_pid = js.pid;
    let theirs: Vec<String> = a
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Flow(f) if f.pid == Some(node_pid) => {
                f.http.as_ref().and_then(|h| h.path.clone())
            }
            _ => None,
        })
        .collect();
    assert!(!theirs.is_empty());
    assert!(theirs.iter().all(|p| p == "/work"), "{theirs:?}");
    if let Some(path) = std::env::var_os("EARWIG_CALL_PROFILE_NODE_EXPORT") {
        a.s.export_to(&path).unwrap();
        println!("exported to {}", PathBuf::from(path).display());
    }
    stop_app(a);
}

/// What profiling costs a Node app: `/fixed` (a fixed amount of
/// JavaScript) timed 200 times with the inspector closed, open but
/// unused (profiling off: earwig is not connected), and profiling on
/// ("Profile the next calls", 5 ms). Prints the numbers; asserts only a
/// loose bound. Run with `--ignored --nocapture`.
#[test]
#[ignore]
fn call_profiling_overhead_on_a_real_node_app() {
    let Some(node) = node_ready() else { return };
    let dir = tmp_dir("node-cost");
    let cmd = service_cmd(&node, &dir);
    let run = |port: u16| -> Vec<f64> {
        let mut v: Vec<f64> = (0..200)
            .map(|_| get(port, "/fixed").1.as_secs_f64() * 1000.0)
            .collect();
        v.sort_by(|x, y| x.partial_cmp(y).unwrap());
        v
    };
    let stats = |v: &[f64]| {
        (
            v.iter().sum::<f64>() / v.len() as f64,
            v[v.len() / 2],
            v[v.len() * 95 / 100],
        )
    };
    // The inspector closed.
    let (s0, _rx0, _, port0) = launch(&dir, &cmd, false, false, "service on ");
    let _ = run(port0);
    let closed = run(port0);
    s0.stop();
    drop(s0);
    // Open, earwig not connected; then profiling; then off again.
    let (s, rx, mut seen, port) = launch(&dir, &cmd, false, true, "service on ");
    let _ = run(port);
    let off = run(port);
    s.start_profile(ProfileRequest {
        duration: Duration::from_secs(3),
        interval: Duration::from_millis(5),
        repeat: true,
        ..Default::default()
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let on = run(port);
    s.stop_profile();
    std::thread::sleep(Duration::from_millis(3500));
    let off2 = run(port);
    let _ = collect(&rx, Duration::from_secs(1), &mut seen, |_| false);
    let ps = profiles(&seen);
    let (mc, pc, p95c) = stats(&closed);
    let (mo, po, p95o) = stats(&off);
    let (mn, pn, p95n) = stats(&on);
    let (m2, p2, p952) = stats(&off2);
    let samples: u64 = ps.iter().map(|p| p.sample_count).sum();
    let times: usize = ps.iter().map(|p| p.timeline_bytes()).sum();
    println!(
        "OVERHEAD node /fixed ms (mean, median, p95): inspector closed {mc:.2} {pc:.2} {p95c:.2} | open, off {mo:.2} {po:.2} {p95o:.2} | on {mn:.2} {pn:.2} {p95n:.2} | off again {m2:.2} {p2:.2} {p952:.2} | on vs off +{:.1}% mean, +{:.1}% median | {} windows, {samples} samples, {times} bytes of per-sample times",
        (mn / mo - 1.0) * 100.0,
        (pn / po - 1.0) * 100.0,
        ps.len()
    );
    assert!(pn < po * 2.0, "profiling more than doubled a call");
    end_session(s, &dir);
}
