//! Profile for one call, against real programs: a Python API started
//! under earwig that calls a second Python process (its "service") for
//! each request, beside a Node process and a native one. With profiling
//! on, the samples taken while one call was in flight are cut out of the
//! windows per process (`profile::timeline::slice_call`): the API's own
//! work first, then the API waiting on its socket while the service
//! works.
//!
//! Each test prints why and passes when it cannot run here: no
//! interposer in this build, no Python 3.8+, or an interpreter macOS
//! keeps DYLD_INSERT_LIBRARIES from.
//!
//! `EARWIG_CALL_PROFILE_EXPORT=<file>` also writes the session to that
//! file (how `earwig-ui`'s recorded fixture was made).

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

fn port_from_logs(seen: &[Event]) -> Option<u16> {
    seen.iter().find_map(|e| match e {
        Event::Log(l) => l
            .message
            .split("listening on ")
            .nth(1)
            .and_then(|p| p.trim().parse().ok()),
        _ => None,
    })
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

fn start_app(name: &str, py: &Path, extra: &[Vec<String>]) -> App {
    let dir = tmp_dir(name);
    std::fs::write(dir.join("api.py"), API).unwrap();
    std::fs::write(dir.join("service.py"), SERVICE).unwrap();
    let opts = SessionOptions {
        in_process: InProcessOptions {
            helpers_dir: Some(dir.join("helpers")),
            ..InProcessOptions::ON
        },
        capture: false,
        ..SessionOptions::default()
    };
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("api.py").to_string_lossy().into_owned(),
        serde_json::to_string(extra).unwrap(),
    ];
    // Started in its folder, as an app is: earwig's agent names the app's
    // own files relative to it. (One test of this file runs at a time;
    // the other is ignored by default.)
    let back = std::env::current_dir().unwrap();
    std::env::set_current_dir(&dir).unwrap();
    let s = Session::launch_with(&cmd, opts);
    std::env::set_current_dir(back).unwrap();
    let s = s.expect("launch");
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
    // Both Python processes' agents.
    let ok = collect(&rx, Duration::from_secs(20), &mut seen, |e| {
        e.iter().any(|e| {
            matches!(e, Event::InProcess(st) if st.python.active() && st.python.pids.len() >= 2)
        })
    });
    assert!(ok, "two Python agents did not connect");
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
    let mut a = start_app("two", &py, &extra);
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
    let mut a = start_app("cost", &py, &[]);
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
