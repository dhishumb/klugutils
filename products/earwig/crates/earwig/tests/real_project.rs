//! A real-data check of the This call pane on a project of yours, started
//! as the Run box starts one (the "prove against real data" rule). Ignored:
//! it runs only when asked, with the project named by the environment.
//!
//! ```sh
//! EARWIG_REAL_DIR=~/src/apiserver \
//! EARWIG_REAL_LINE='PORT=8077 PYTHONDONTWRITEBYTECODE=1 uv run --no-sync server.py' \
//! EARWIG_REAL_PORT=8077 EARWIG_REAL_REQUEST='POST /flow/outer' \
//! EARWIG_REAL_BODY='{"utterance": "what is 2 + 3"}' \
//! cargo test -p earwig --test real_project -- --ignored --nocapture
//! ```
//!
//! It starts the line in the folder from a scratch state folder (every
//! `profile_*` setting empty), presses `p` (what the key does), makes the
//! request `EARWIG_REAL_CALLS` times (2), prints each call's pane as text
//! and draws every sub-tab of the last into `$EARWIG_TABS_PICTURES` as
//! `real-*.png`. Then it closes the session, which stops the program,
//! and checks the program is gone and the port free. It writes nothing
//! into the folder itself; what the program writes is the program's
//! (`PYTHONDONTWRITEBYTECODE=1` keeps Python's bytecode out).
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use earwig::app::tour::Shell;
use earwig_core::Flow;
use earwig_ui::detail::profile::{self, CallBuilt, CallContext, CallTab, CallView};
use earwig_ui::{ListenerPicker, SessionView};
use egui::{Theme, Vec2};
use egui_kittest::Harness;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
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

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok()
}

/// `METHOD path` with `body` (JSON): when it started and the status line.
fn call(port: u16, method: &str, path: &str, body: &str) -> (u64, String) {
    let at = earwig_core::now_ms();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    (at, out.lines().next().unwrap_or("").to_string())
}

/// The inbound row for `path` that began at or after `at_ms`.
fn row(v: &SessionView, path: &str, at_ms: u64) -> Option<Flow> {
    v.session()
        .flows(&Default::default())
        .into_iter()
        .filter(|f| {
            f.direction == earwig_core::model::Direction::Inbound
                && f.response.is_some()
                && f.ts_ms + 5 >= at_ms
                && f.http
                    .as_ref()
                    .and_then(|h| h.path.as_deref())
                    .is_some_and(|p| p == path)
        })
        .min_by_key(|f| f.ts_ms)
}

fn pictures() -> PathBuf {
    let dir = var("EARWIG_TABS_PICTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/real"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn picture(name: &str, built: CallBuilt, tab: CallTab, help: bool) {
    struct S {
        built: CallBuilt,
        view: CallView,
    }
    let mut view = CallView::default();
    view.tab = tab;
    view.help_open = help;
    let mut h = Harness::builder()
        .with_size(Vec2::new(1200.0, 1000.0))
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
                    sampling: true,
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
            S { built, view },
        );
    h.run_ok();
    match h.render() {
        Ok(img) => {
            let p = pictures().join(format!("{name}.png"));
            img.save(&p).unwrap();
            println!("picture {}", p.display());
        }
        Err(e) => println!("no picture ({e})"),
    }
}

fn gone(pid: u32) -> bool {
    !Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
#[ignore = "a real project of yours: EARWIG_REAL_DIR, _LINE, _PORT, _REQUEST, _BODY"]
fn a_real_project_started_from_the_run_box_profiles_its_calls() {
    let (Some(dir), Some(line), Some(port), Some(request)) = (
        var("EARWIG_REAL_DIR"),
        var("EARWIG_REAL_LINE"),
        var("EARWIG_REAL_PORT").and_then(|p| p.parse::<u16>().ok()),
        var("EARWIG_REAL_REQUEST"),
    ) else {
        println!(
            "SKIPPED: EARWIG_REAL_DIR, EARWIG_REAL_LINE, EARWIG_REAL_PORT, EARWIG_REAL_REQUEST"
        );
        return;
    };
    let body = var("EARWIG_REAL_BODY").unwrap_or_default();
    let calls: usize = var("EARWIG_REAL_CALLS")
        .and_then(|n| n.parse().ok())
        .unwrap_or(2);
    let (method, path) = request.split_once(' ').expect("METHOD /path");
    assert!(
        !listening(port),
        "port {port} is in use: not starting there"
    );
    let state = std::env::temp_dir().join(format!("earwig-real-{}", std::process::id()));
    std::fs::create_dir_all(state.join("helpers")).unwrap();

    let mut sh = Shell::new(
        ListenerPicker::with_listeners(Vec::new()),
        earwig_core::capabilities(),
        Vec::new(),
        0,
    )
    .with_state_dir(&state)
    .with_helpers_dir(state.join("helpers"))
    .with_start_dir(state.to_str().unwrap());
    sh.launch(&dir, &line);
    assert_eq!(sh.error(), None);
    let v = &mut sh.sessions_mut()[0];
    assert!(
        pump_until(v, Duration::from_secs(90), |_| listening(port)),
        "nothing listened on {port}:\n{}",
        v.session()
            .logs(&Default::default())
            .iter()
            .map(|l| l.message.clone())
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        pump_until(v, Duration::from_secs(20), |v| v
            .in_process()
            .is_some_and(|s| s.python.active() && s.traffic.active())),
        "the agent and the interposer: {:?}",
        v.in_process()
    );
    let ip = v.in_process().unwrap().clone();
    println!(
        "in the program: python {:?} {:?}; traffic {:?} {:?}",
        ip.python.state, ip.python.pids, ip.traffic.state, ip.traffic.pids
    );
    let pids: Vec<u32> = ip.python.pids.clone();
    println!("own packages found: {:?}", v.owned_packages());

    let said = v.toggle_profile_calls().expect("profiling starts");
    println!("p said: {said}");
    pump_until(v, Duration::from_millis(1500), |_| false);
    let mut last: Option<Flow> = None;
    for n in 1..=calls {
        let (at, status) = call(port, method, path, &body);
        println!("call {n}: {status}");
        assert!(pump_until(v, Duration::from_secs(10), |v| row(v, path, at).is_some()));
        // The window that covered it has replied.
        pump_until(v, Duration::from_secs(8), |v| {
            row(v, path, at).is_some_and(|f| v.call_pane(&f).profiled())
        });
        pump_until(v, Duration::from_millis(800), |_| false);
        let f = row(v, path, at).unwrap();
        for w in v.session().profiles() {
            println!(
                "window pid {} {:?}: {} ms .. {} ms from the call's start, {} samples, {:?}",
                w.pid,
                w.source,
                w.ts_ms as i64 - f.ts_ms as i64,
                w.ts_ms as i64 + w.duration_ms as i64 - f.ts_ms as i64,
                w.sample_count,
                w.warnings
            );
        }
        println!("own packages: {:?}", v.owned_packages());
        println!("--- call {n} ---\n{}", v.call_pane(&f).text());
        last = Some(f);
    }
    let f = last.unwrap();
    for (tab, name) in [
        (CallTab::Summary, "real-1-summary"),
        (CallTab::Path, "real-2-call-path"),
        (CallTab::Functions, "real-3-busiest-functions"),
        (CallTab::Flame, "real-4-flame-graph"),
        (CallTab::Memory, "real-5-memory-gc"),
    ] {
        picture(name, v.call_pane(&f), tab, false);
    }
    picture("real-help-open", v.call_pane(&f), CallTab::Summary, true);
    let _ = v.toggle_profile_calls();

    // Closing the session stops the program.
    let pid = v.session().pid();
    sh.sessions_mut().clear();
    drop(sh);
    let until = Instant::now() + Duration::from_secs(15);
    while (!gone(pid) || pids.iter().any(|p| !gone(*p)) || listening(port))
        && Instant::now() < until
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(gone(pid), "the program (pid {pid}) is still running");
    assert!(pids.iter().all(|p| gone(*p)), "{pids:?} still running");
    assert!(!listening(port), "port {port} still in use");
    let _ = std::fs::remove_dir_all(&state);
}
