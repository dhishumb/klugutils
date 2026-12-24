//! The Run box end to end with a real Python program (reported
//! 2026-12-21: prove a program started there has earwig's helpers inside
//! it, and that `p` then a call gives a profiled call with no restart).
//!
//! A scratch "shop": `server.py` in `projects/shop` (its `pyproject.toml`
//! names `../engine` as a path dependency), an `engine` package beside it,
//! and an upstream price service this test starts on its own (not under
//! earwig). `GET /order` runs `load_customer` (~90 ms busy, the slow own
//! function), asks the upstream for prices (~60 ms waiting), runs
//! `engine.price_rules` (~40 ms busy, own by the path dependency only) and
//! three `run_step(step=...)` calls. Every request goes through
//! `route(name=path)`, as a web app's handler is named by its route or a
//! flow by its name: called with two values (`/ping`, `/order`), it must
//! not become a step that holds the real ones (reported 2026-12-21 on the
//! real app: `run_flow(name="outer")` led the steps).
//!
//! The test times `/order` bare (no earwig), started from the Run box with
//! profiling off, and with profiling on, and prints the three medians.
//! Pictures of the This call sub-tabs, the call made before `p`, the `?`
//! text, the window at its default start (bars hidden) and the Whole
//! program tab go to `$EARWIG_TABS_PICTURES` (default
//! `target/run-box-profile`), rendered headlessly with wgpu.
//!
//! Needs Python 3.12 or later (`$EARWIG_TEST_PYTHON`, else `python3`);
//! prints why and passes without one. Ports are the system's free ones
//! (never 8000). Every process it starts it ends, and checks gone.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use earwig::app::tour::Shell;
use earwig_core::Flow;
use earwig_core::profile::callpath::Link;
use earwig_ui::detail::DetailTab;
use earwig_ui::detail::profile::{self, CallBuilt, CallContext, CallTab, CallView};
use earwig_ui::{ListenerPicker, SessionView, Tab};
use egui::{Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const SHOP: &str = r#"
import http.server, os, sys, time, urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "engine"))
import engine

UPSTREAM = os.environ["SHOP_UPSTREAM"]

def spin(ms):
    end = time.perf_counter() + ms / 1000.0
    x = 0
    while time.perf_counter() < end:
        x += sum(i * i for i in range(200))
    return x

def load_customer(customer_id):
    return spin(90)

def fetch_prices(sku):
    with urllib.request.urlopen("%s/prices/%s" % (UPSTREAM, sku), timeout=5) as r:
        return r.read()

def run_step(step):
    return spin(15)

def audit(name):
    return spin(8)

def handle_order():
    audit(name="order")
    load_customer("c-42")
    fetch_prices("sku-7")
    engine.price_rules("sku-7")
    for step in ("check", "pack", "ship"):
        run_step(step=step)

def route(name):
    if name == "/ping":
        return spin(25)
    if name == "/order":
        return handle_order()

class Shop(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        route(name=self.path.split("?")[0])
        body = b"ok\n"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Shop)
print("listening on %d" % srv.server_address[1], flush=True)
srv.serve_forever()
"#;

const ENGINE: &str = r#"
import time

def price_rules(sku):
    end = time.perf_counter() + 0.04
    x = 0
    while time.perf_counter() < end:
        x += sum(i * i for i in range(200))
    return x
"#;

const PYPROJECT: &str = r#"[project]
name = "shop"
version = "0.1.0"
dependencies = ["engine"]

[tool.uv.sources]
engine = { path = "../engine", editable = true }
"#;

const UPSTREAM: &str = r#"
import http.server, time

class Prices(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        time.sleep(0.06)
        body = b'{"price": 12}'
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Prices)
print("listening on %d" % srv.server_address[1], flush=True)
srv.serve_forever()
"#;

/// Python 3.12 or later, by its full path.
fn python() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("EARWIG_TEST_PYTHON") {
        candidates.push(p.into());
    }
    candidates.push("python3".into());
    candidates.push("python3.13".into());
    candidates.push("python3.12".into());
    for c in candidates {
        let Ok(out) = Command::new(&c)
            .args([
                "-c",
                "import sys; print(sys.version_info >= (3, 12)); print(sys.executable)",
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

/// A scratch folder for the test, removed at the end.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("earwig-run-box-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(std::fs::canonicalize(&d).unwrap())
    }

    fn dir(&self, sub: &str) -> PathBuf {
        let p = self.0.join(sub);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program this test started itself (not under earwig): ended on drop.
struct Own(Child);

impl Drop for Own {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start `script` with `py`, `env` set; it and the port it printed.
fn start_own(py: &Path, script: &Path, env: &[(&str, String)]) -> (Own, u16) {
    let mut c = Command::new(py);
    c.arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().expect("start");
    let out = child.stdout.take().unwrap();
    let mut line = String::new();
    BufReader::new(out).read_line(&mut line).unwrap();
    let port = line
        .trim()
        .strip_prefix("listening on ")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no port in {line:?}"));
    (Own(child), port)
}

/// `GET path`: when it started (wall clock, ms) and how long it took.
fn get(port: u16, path: &str) -> (u64, Duration) {
    let at = earwig_core::now_ms();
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
    let took = t.elapsed();
    assert!(
        out.starts_with("HTTP/1.") && out.contains(" 200 "),
        "{out:?}"
    );
    (at, took)
}

/// The median time of `n` calls to `/order` (after one to warm up).
fn median_order(port: u16, n: usize, between: &mut dyn FnMut()) -> Duration {
    let _ = get(port, "/order");
    between();
    let mut times: Vec<Duration> = (0..n)
        .map(|_| {
            let t = get(port, "/order").1;
            between();
            t
        })
        .collect();
    times.sort();
    times[n / 2]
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

fn pump_for(v: &mut SessionView, d: Duration) {
    let _ = pump_until(v, d, |_| false);
}

/// The inbound `/order` row that began at or after `at_ms`.
fn order_row(v: &SessionView, at_ms: u64) -> Option<Flow> {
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
                    .is_some_and(|p| p.starts_with("/order"))
        })
        .min_by_key(|f| f.ts_ms)
}

fn pictures() -> PathBuf {
    let dir = std::env::var_os("EARWIG_TABS_PICTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/run-box-profile")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// The pane alone, as the window draws it, on `tab` (`?` open or not).
fn picture_pane(name: &str, built: CallBuilt, sampling: bool, tab: CallTab, help: bool) {
    struct S {
        built: CallBuilt,
        view: CallView,
        sampling: bool,
    }
    let mut view = CallView::default();
    view.tab = tab;
    view.help_open = help;
    let mut h = Harness::builder()
        .with_size(Vec2::new(1100.0, 900.0))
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
                view,
                sampling,
            },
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

/// Whether a process is gone (`kill -0` fails).
fn gone(pid: u32) -> bool {
    !Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_program_started_from_the_run_box_profiles_with_p_and_no_restart() {
    let Some(py) = python() else {
        println!("SKIPPED: no Python 3.12 or later");
        return;
    };
    let t = Tmp::new("shop");
    let shop = t.dir("projects/shop");
    let engine = t.dir("projects/engine/engine");
    std::fs::write(shop.join("server.py"), SHOP).unwrap();
    std::fs::write(shop.join("pyproject.toml"), PYPROJECT).unwrap();
    std::fs::write(engine.join("__init__.py"), ENGINE).unwrap();
    std::fs::write(t.0.join("upstream.py"), UPSTREAM).unwrap();
    let (_up, up_port) = start_own(&py, &t.0.join("upstream.py"), &[]);
    let upstream = format!("http://127.0.0.1:{up_port}");

    // Bare: the same program with no earwig.
    let bare = {
        let (own, port) = start_own(
            &py,
            &shop.join("server.py"),
            &[("SHOP_UPSTREAM", upstream.clone())],
        );
        let m = median_order(port, 7, &mut || {});
        drop(own);
        m
    };

    // The Run box: a folder and a line, a non-secret setting in front.
    let mut sh = Shell::new(
        ListenerPicker::with_listeners(Vec::new()),
        earwig_core::capabilities(),
        Vec::new(),
        0,
    )
    .with_state_dir(&t.dir("state"))
    .with_helpers_dir(t.dir("helpers"))
    .with_start_dir(t.dir("started-here").to_str().unwrap());
    let line = format!("SHOP_UPSTREAM={upstream} '{}' server.py", py.display());
    sh.launch(shop.to_str().unwrap(), &line);
    assert_eq!(sh.error(), None);
    assert_eq!(sh.sessions().len(), 1);
    let saved = std::fs::read_to_string(t.0.join("state/projects.json")).unwrap();
    assert!(
        saved.contains(&format!("SHOP_UPSTREAM={upstream}")),
        "a setting whose name is not a secret's is remembered: {saved}"
    );

    let v = &mut sh.sessions_mut()[0];
    let pid0 = v.session().pid();
    let mut port = None;
    assert!(
        pump_until(v, Duration::from_secs(40), |v| {
            port = v
                .session()
                .logs(&Default::default())
                .iter()
                .find_map(|l| l.message.split("listening on ").nth(1)?.trim().parse().ok());
            port.is_some()
        }),
        "the shop did not print its port"
    );
    let port: u16 = port.unwrap();
    // Both helpers are inside it: the agent (Python functions) and the
    // interposer (its requests and responses, read in the program).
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
    let pid = ip.python.pids[0];

    // Profiling off: the call has no profile, says why in one line, and
    // lists what it sent out.
    let off = median_order(port, 7, &mut || pump_for(v, Duration::from_millis(20)));
    let (at, _) = get(port, "/order");
    assert!(pump_until(v, Duration::from_secs(5), |v| order_row(v, at).is_some()));
    pump_for(v, Duration::from_millis(600));
    let unprofiled = order_row(v, at).unwrap();
    let built = v.call_pane(&unprofiled);
    println!("--- profiling off ---\n{}", built.text());
    assert!(!built.profiled());
    assert!(
        built
            .blocks
            .iter()
            .flat_map(|b| b.outbound.iter())
            .any(|o| o.request.contains("/prices/sku-7")),
        "{}",
        built.text()
    );
    picture_pane(
        "this-call-unprofiled",
        built,
        false,
        CallTab::Summary,
        false,
    );

    // p (what the key does), then calls: a profiled call, no restart.
    let p_ms = earwig_core::now_ms();
    let said = v.toggle_profile_calls().expect("profiling starts");
    println!("p said: {said}");
    // The first window starts at once (reported 2026-12-21 on the real
    // app: the Run box opens Node's inspector for every program, and the
    // sampler waited 5 s for a Node port a Python program never prints,
    // so the first call after p had no profile).
    assert!(
        pump_until(v, Duration::from_secs(10), |v| !v
            .session()
            .profiles()
            .is_empty()),
        "no window within 10 s"
    );
    let first_window = v.session().profiles()[0].ts_ms;
    println!(
        "first window began {} ms after p",
        first_window as i64 - p_ms as i64
    );
    assert!(
        first_window < p_ms + 2000,
        "the first window began {} ms after p",
        first_window - p_ms
    );
    let mut got: Option<(Flow, CallBuilt)> = None;
    for attempt in 1..=5 {
        let (at, _) = get(port, "/order");
        let ok = pump_until(v, Duration::from_secs(6), |v| {
            order_row(v, at).is_some_and(|f| {
                v.call_pane(&f)
                    .blocks
                    .iter()
                    .any(|b| b.pid == pid && b.costs.len() >= 2)
            })
        });
        pump_for(v, Duration::from_millis(600));
        if let Some(f) = order_row(v, at) {
            let b = v.call_pane(&f);
            println!("call {attempt}: profiled {ok}");
            if ok {
                got = Some((f, b));
                break;
            }
        }
    }
    let (first_call, first_built) = got.expect("a profiled call after p");
    println!("--- profiling on, first ---\n{}", first_built.text());
    // The call the steps were found in: a run seen only by samples has
    // the samples' time, never "0µs" (seen live 2026-12-21: "Took most:
    // ... pack 0µs (0%)").
    for x in first_built.blocks.iter().filter(|x| x.pid == pid) {
        for r in x.step_rows.iter().filter(|r| !r.gap) {
            assert!(
                r.to_us > r.from_us,
                "{} has no time:\n{}",
                r.name,
                first_built.text()
            );
        }
    }
    assert!(
        !first_built.text().contains(" 0µs (0%)"),
        "{}",
        first_built.text()
    );
    drop(first_call);
    // Steps found by themselves (no profile_step_labels): run_step ran
    // with three values of its `step` argument, so from a later call on
    // each run is a step, labelled by its value and timed exactly.
    let mut exact: Option<(Flow, CallBuilt)> = None;
    for attempt in 1..=6 {
        let _ = get(port, "/ping");
        let (at, _) = get(port, "/order");
        let ok = pump_until(v, Duration::from_secs(6), |v| {
            order_row(v, at).is_some_and(|f| auto_steps(&v.call_pane(&f), pid))
        });
        pump_for(v, Duration::from_millis(400));
        if ok && let Some(f) = order_row(v, at) {
            println!("call {attempt} after the first: steps timed exactly");
            let b = v.call_pane(&f);
            exact = Some((f, b));
            break;
        }
    }
    let (call, built) = exact.unwrap_or_else(|| {
        panic!(
            "no steps found by themselves:\n{}",
            v.call_pane(&order_row(v, 0).unwrap()).text()
        )
    });
    let text = built.text();
    println!("--- profiling on ---\n{text}");
    // Only those: audit(name="order") ran once, with one value, so it is
    // not a step; route(name=...) ran with two, but `name` names a thing,
    // not a step (a route, a flow), so it is not one either.
    let steps: Vec<&str> = built
        .blocks
        .iter()
        .filter(|x| x.pid == pid)
        .flat_map(|x| x.step_rows.iter().filter(|r| !r.gap))
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(steps, ["check", "pack", "ship"], "{text}");
    let on = median_order(port, 7, &mut || pump_for(v, Duration::from_millis(20)));

    // No restart: the same session, the same program.
    assert_eq!(v.session().pid(), pid0);
    assert!(v.session().is_running());
    let b = built.blocks.iter().find(|b| b.pid == pid).unwrap();
    let s = b.slice.as_ref().unwrap();
    let names: Vec<&str> = b.costs.iter().map(|c| c.frame.function.as_str()).collect();
    // The busy helper first (its generator expression is a line of it),
    // saying who called it; the engine counts as the app's by the path
    // dependency alone (profile_own_packages is empty).
    let first = &b.costs[0];
    assert_eq!(first.frame.function, "spin", "{names:?}\n{text}");
    assert!(first.from.contains(&"load_customer".to_string()), "{text}");
    assert!(!names.iter().any(|n| n.contains("<genexpr>")), "{names:?}");
    assert!(names.contains(&"price_rules"), "{names:?}\n{text}");
    assert!(names.contains(&"fetch_prices"), "{names:?}\n{text}");
    // Its outbound call, made by this call's own thread.
    let prices = b
        .outbound
        .iter()
        .find(|o| o.request.contains("/prices/sku-7"))
        .unwrap_or_else(|| panic!("no outbound call:\n{text}"));
    assert_eq!(prices.link, Link::Made, "{text}");
    // Steps from samples: the handler's own functions in order.
    assert!(
        s.path.steps.iter().filter(|x| x.what.is_app()).count() >= 2,
        "{text}"
    );

    println!(
        "overhead per call (median of 7 GET /order): bare {bare:?}, under earwig profiling off \
         {off:?}, profiling on {on:?}"
    );

    for (tab, name) in [
        (CallTab::Summary, "this-call-1-summary"),
        (CallTab::Path, "this-call-2-call-path"),
        (CallTab::Functions, "this-call-3-busiest-functions"),
        (CallTab::Flame, "this-call-4-flame-graph"),
        (CallTab::Memory, "this-call-5-memory-gc"),
    ] {
        picture_pane(name, v.call_pane(&call), true, tab, false);
    }
    picture_pane(
        "this-call-help-open",
        v.call_pane(&call),
        true,
        CallTab::Summary,
        true,
    );
    // A click on a slow function's name shows it in Call path, the way to
    // it open.
    {
        let built = v.call_pane(&call);
        struct S {
            built: CallBuilt,
            view: CallView,
        }
        // As a click on the name in Summary does, the row already shown.
        let mut view = CallView::default();
        view.for_row(built.id);
        view.jump_to(&first_module(&built, pid, "price_rules"), "price_rules");
        assert_eq!(view.tab, CallTab::Path);
        let mut h = Harness::builder()
            .with_size(Vec2::new(1100.0, 900.0))
            .with_theme(Theme::Dark)
            .with_max_steps(16)
            .wgpu()
            .build_ui_state(
                |ui, s: &mut S| {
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
        assert!(
            h.query_all_by_label_contains("price_rules")
                .next()
                .is_some(),
            "the jumped-to line shows in Call path"
        );
        if let Ok(img) = h.render() {
            let p = pictures().join("this-call-jump-to-call-path.png");
            img.save(&p).unwrap();
            println!("picture {}", p.display());
        }
    }
    let _ = v.toggle_profile_calls();

    // The window at its default start (title bar and tab strips hidden),
    // the call open on This call; then the Whole program tab.
    let id = call.id;
    let sh = sh.with_config(t.0.join("state/never-written.toml"));
    assert!(sh.config().hide_bars, "the default: bars hidden");
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .with_theme(Theme::Dark)
        .with_max_steps(16)
        .wgpu()
        .build_eframe(move |_| sh);
    {
        let v = &mut h.state_mut().sessions_mut()[0];
        v.tab = Tab::Traffic;
        v.traffic_table_mut().select(Some(id));
        v.set_detail_tab(DetailTab::Profile);
    }
    h.run_ok();
    h.run_steps(3);
    if let Ok(img) = h.render() {
        let p = pictures().join("window-default-start-this-call.png");
        img.save(&p).unwrap();
        println!("picture {}", p.display());
    }
    h.state_mut().sessions_mut()[0].tab = Tab::Profile;
    h.run_ok();
    h.run_steps(3);
    assert!(
        h.query_all_by_label_contains("Memory: native (the Python runtime's")
            .next()
            .is_some(),
        "the memory tools say they measure native memory, folded"
    );
    if let Ok(img) = h.render() {
        let p = pictures().join("whole-program-python.png");
        img.save(&p).unwrap();
        println!("picture {}", p.display());
    }
    // Opened: when to use each tool, in one line.
    h.query_all_by_label_contains("Memory: native (the Python runtime's")
        .next()
        .unwrap()
        .click();
    h.run_ok();
    h.run_steps(3);
    assert!(
        h.query_all_by_label_contains("Memory growing? Poll heap")
            .next()
            .is_some()
    );
    if let Ok(img) = h.render() {
        let p = pictures().join("whole-program-python-memory-open.png");
        img.save(&p).unwrap();
        println!("picture {}", p.display());
    }
    // Closing the tab stops the program; nothing is left running.
    h.state_mut().sessions_mut().clear();
    drop(h);
    let until = Instant::now() + Duration::from_secs(10);
    while !gone(pid) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(gone(pid), "the shop (pid {pid}) is still running");
    // The project folder got nothing from earwig.
    let mut left: Vec<String> = std::fs::read_dir(&shop)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["pyproject.toml", "server.py"]);
}

const NODE_SHOP: &str = r#"
const http = require("http");

function spin(ms) {
  const end = Date.now() + ms;
  let x = 0;
  while (Date.now() < end) {
    for (let i = 0; i < 200; i++) x += i * i;
  }
  return x;
}
function loadCustomer(id) { return spin(90) + id.length; }
function priceRules(sku) { return spin(40) + sku.length; }
function runStep(step) { return spin(15) + step.length; }
function handleOrder() {
  let n = loadCustomer("c-42") + priceRules("sku-7");
  for (const s of ["check", "pack", "ship"]) n += runStep(s);
  return n;
}
const srv = http.createServer((req, res) => {
  if (req.url.startsWith("/order")) handleOrder();
  res.writeHead(200, { "Content-Length": 3, Connection: "close" });
  res.end("ok\n");
});
srv.listen(0, "127.0.0.1", () => console.log("listening on " + srv.address().port));
"#;

/// Node, by its full path (`$EARWIG_TEST_NODE`, else `node` on PATH).
fn node() -> Option<PathBuf> {
    let c = std::env::var_os("EARWIG_TEST_NODE").unwrap_or_else(|| "node".into());
    let out = Command::new(&c)
        .args(["-e", "console.log(process.execPath)"])
        .output()
        .ok()?;
    let exe = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !exe.is_empty()).then(|| exe.into())
}

/// The Run box with a Node program: it starts with its inspector open
/// (on 127.0.0.1, a port of the system's choosing), so `p` samples its
/// JavaScript per call with no restart.
#[test]
fn a_node_program_started_from_the_run_box_profiles_with_p_and_no_restart() {
    let Some(node) = node() else {
        println!("SKIPPED: no node");
        return;
    };
    let t = Tmp::new("node-shop");
    let shop = t.dir("projects/node-shop");
    std::fs::write(shop.join("server.js"), NODE_SHOP).unwrap();
    std::fs::write(
        shop.join("package.json"),
        r#"{"name": "node-shop", "version": "0.1.0", "private": true}"#,
    )
    .unwrap();
    let mut sh = Shell::new(
        ListenerPicker::with_listeners(Vec::new()),
        earwig_core::capabilities(),
        Vec::new(),
        0,
    )
    .with_state_dir(&t.dir("state"))
    .with_helpers_dir(t.dir("helpers"))
    .with_start_dir(t.dir("started-here").to_str().unwrap());
    sh.launch(
        shop.to_str().unwrap(),
        &format!("'{}' server.js", node.display()),
    );
    assert_eq!(sh.error(), None);
    let v = &mut sh.sessions_mut()[0];
    let pid0 = v.session().pid();
    let mut port = None;
    assert!(
        pump_until(v, Duration::from_secs(30), |v| {
            port = v
                .session()
                .logs(&Default::default())
                .iter()
                .find_map(|l| l.message.split("listening on ").nth(1)?.trim().parse().ok());
            port.is_some()
        }),
        "the node shop did not print its port"
    );
    let port: u16 = port.unwrap();
    // Its inspector was opened by the Run box (NODE_OPTIONS): p starts.
    let mut said = Err(String::new());
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        v.pump();
        said = v.profile_calls(true);
        if said.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("p said: {said:?}");
    said.expect("p profiles a node program started from the Run box");
    let mut got: Option<(Flow, CallBuilt)> = None;
    for attempt in 1..=6 {
        let (at, _) = get(port, "/order");
        let ok = pump_until(v, Duration::from_secs(8), |v| {
            order_row(v, at).is_some_and(|f| {
                v.call_pane(&f)
                    .blocks
                    .iter()
                    .any(|b| b.pid == pid0 && !b.costs.is_empty())
            })
        });
        pump_for(v, Duration::from_millis(400));
        println!("call {attempt}: profiled {ok}");
        if ok && let Some(f) = order_row(v, at) {
            let b = v.call_pane(&f);
            got = Some((f, b));
            break;
        }
    }
    let (call, built) = got.unwrap_or_else(|| {
        panic!(
            "no profiled call:\n{}",
            order_row(v, 0)
                .map(|f| v.call_pane(&f).text())
                .unwrap_or_default()
        )
    });
    let text = built.text();
    println!("--- node, profiling on ---\n{text}");
    let b = built.blocks.iter().find(|b| b.pid == pid0).unwrap();
    let names: Vec<&str> = b.costs.iter().map(|c| c.frame.function.as_str()).collect();
    // The busy JavaScript, by name (V8 may inline the small helpers into
    // their caller: any of them names the app's code).
    assert!(
        names.iter().any(|n| [
            "spin",
            "loadCustomer",
            "priceRules",
            "runStep",
            "handleOrder"
        ]
        .contains(n)),
        "{names:?}\n{text}"
    );
    // Steps from samples: the handler's own functions in order.
    let steps = &b.slice.as_ref().unwrap().path.steps;
    assert!(steps.iter().any(|x| x.what.is_app()), "{text}");
    // No restart: the same program.
    assert_eq!(v.session().pid(), pid0);
    assert!(v.session().is_running());
    for (tab, name) in [
        (CallTab::Summary, "node-this-call-1-summary"),
        (CallTab::Path, "node-this-call-2-call-path"),
        (CallTab::Flame, "node-this-call-4-flame-graph"),
    ] {
        picture_pane(name, v.call_pane(&call), true, tab, false);
    }
    let _ = v.toggle_profile_calls();
    sh.sessions_mut().clear();
    drop(sh);
    let until = Instant::now() + Duration::from_secs(10);
    while !gone(pid0) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(gone(pid0), "the node shop (pid {pid0}) is still running");
    let mut left: Vec<String> = std::fs::read_dir(&shop)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["package.json", "server.js"]);
}

/// Whether the call's steps are run_step's three runs, by their labels.
fn auto_steps(b: &CallBuilt, pid: u32) -> bool {
    b.blocks.iter().any(|x| {
        let names: Vec<&str> = x
            .step_rows
            .iter()
            .filter(|r| !r.gap)
            .map(|r| r.name.as_str())
            .collect();
        x.pid == pid
            && ["check", "pack", "ship"]
                .iter()
                .all(|w| names.iter().any(|n| n.contains(w)))
    })
}

/// The module of the first own function named `function` in the call.
fn first_module(b: &CallBuilt, pid: u32, function: &str) -> String {
    b.blocks
        .iter()
        .filter(|x| x.pid == pid)
        .flat_map(|x| x.costs.iter())
        .find(|c| c.frame.function == function)
        .map(|c| c.frame.module.clone())
        .unwrap_or_default()
}
