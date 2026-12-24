//! The user's journey, end to end, in the real window's app (`Shell`,
//! headless: egui_kittest, pictures with wgpu), with real programs:
//! what the owner did on 2026-12-23 with 0.12.0, step by step, each
//! step's state asserted. Every bug reported that day is a step here:
//!
//! - a program started from the Run box through a launcher (`uv run
//!   server.py`; here `wrap.py`, which starts the server as its child and
//!   waits, as uv does) is shown as the server: the tab names the
//!   server's pid, its Overview has no "earwig did not start this" box;
//! - clicking the server in the left panel (or `:attach PID`) shows the
//!   launched session's tab; it is marked open there; no second tab;
//! - a program earwig did not start says so truthfully, and "Restart under
//!   earwig" replaces its tab in place (no "ended" tab left behind); the
//!   restarted server then belongs to that tab;
//! - with the bars hidden (the default) the bottom row says which program
//!   the window shows; after `xx` the session tabs and the view tabs
//!   answer clicks, and `J`/`K`, `gt`/`gT` change them too;
//! - `p`, calls, the row's This call pane by click and by `[`/`]`, `dd`,
//!   `dD` and `q`.
//!
//! Needs Python 3.12 or later (`$EARWIG_TEST_PYTHON`, else `python3`);
//! says why and passes without one. Ports are free ones the system gives
//! (never 8000, 5005 or 5006). Every process it starts it ends, and checks
//! gone. Pictures go to `$EARWIG_JOURNEY_PICTURES` (default
//! `target/journey`).
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use earwig::app::tour::Shell;
use earwig_core::Session;
use earwig_ui::detail::DetailTab;
use earwig_ui::detail::profile::CallTab;
use earwig_ui::{ListenerPicker, SessionView, Tab};
use egui::accesskit::Role;
use egui::{Event, Key, Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

type H = Harness<'static, Shell>;

/// The project's server: `/order` spends its time in `load_customer`.
const SERVER: &str = r#"
import http.server, sys, time

def spin(ms):
    end = time.perf_counter() + ms / 1000.0
    x = 0
    while time.perf_counter() < end:
        x += sum(i * i for i in range(200))
    return x

def load_customer(customer_id):
    return spin(60)

def handle_order():
    load_customer("c-42")

class Shop(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith("/order"):
            handle_order()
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

/// A launcher like `uv run`: starts the server as its child, stays its
/// parent, passes a SIGTERM on, exits with it.
const WRAP: &str = r#"
import signal, subprocess, sys
child = subprocess.Popen([sys.executable] + sys.argv[1:])
signal.signal(signal.SIGTERM, lambda *a: child.terminate())
sys.exit(child.wait())
"#;

/// Python 3.12 or later, by its full path.
fn python() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("EARWIG_TEST_PYTHON") {
        candidates.push(p.into());
    }
    candidates.extend(["python3", "python3.13", "python3.12"].map(PathBuf::from));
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
        let d = std::env::temp_dir().join(format!("earwig-journey-{name}-{}", std::process::id()));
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
/// A program started in a job of its own (`process_group(0)`): its whole
/// job ends with the guard, the launcher's server child too, even when
/// a step fails.
struct Own(Child);

impl Drop for Own {
    fn drop(&mut self) {
        if let Ok(pgid) = i32::try_from(self.0.id()) {
            // SAFETY: a signal to the job this test started.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn pictures() -> PathBuf {
    let dir = std::env::var_os("EARWIG_JOURNEY_PICTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/journey"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn picture(h: &mut H, name: &str) {
    frames(h, 3);
    match h.render() {
        Ok(img) => {
            let p = pictures().join(format!("{name}.png"));
            img.save(&p).unwrap();
            println!("picture {}", p.display());
        }
        Err(e) => println!("no picture ({e})"),
    }
}

/// Run `n` frames, a little time between them (the sessions' threads
/// work meanwhile).
fn frames(h: &mut H, n: usize) {
    for _ in 0..n {
        h.run_steps(1);
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Run frames until `done` (or `within` passed): whether it came true.
fn until(h: &mut H, within: Duration, mut done: impl FnMut(&mut H) -> bool) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        h.run_steps(1);
        if done(h) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    done(h)
}

/// Type `s` as the keyboard does (text events), a frame after each key.
fn typ(h: &mut H, s: &str) {
    for c in s.chars() {
        h.event(Event::Text(c.to_string()));
        h.run_steps(1);
    }
    frames(h, 2);
}

fn press(h: &mut H, k: Key) {
    h.key_press(k);
    frames(h, 2);
}

fn has_label_containing(h: &H, part: &str) -> bool {
    h.query_all_by_label_contains(part).next().is_some()
}

/// Click the first widget whose label is `label` exactly.
fn click(h: &mut H, label: &str) {
    h.query_all_by_label(label)
        .next()
        .unwrap_or_else(|| panic!("no widget {label:?}"))
        .click();
    frames(h, 3);
}

/// Click the listener card of `title` on `port` in the left panel.
fn click_card(h: &mut H, title: &str, port: u16) {
    let want = format!(":{port}");
    h.query_all_by_role(Role::Button)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(title) && l.contains(&want))
        })
        .unwrap_or_else(|| panic!("no card {title} {want}"))
        .click();
    frames(h, 3);
}

fn titles(h: &H) -> Vec<String> {
    h.state()
        .sessions()
        .iter()
        .map(|s| s.title().to_string())
        .collect()
}

fn active(h: &H) -> &SessionView {
    &h.state().sessions()[h.state().active()]
}

/// The real listener list, only this test's processes.
fn show_listeners(h: &mut H, pids: &[u32]) {
    let all = earwig_core::list_listeners().unwrap_or_default();
    let ours: Vec<_> = all.into_iter().filter(|l| pids.contains(&l.pid)).collect();
    h.state_mut().picker_mut().set_listeners(ours);
    frames(h, 3);
}

/// `GET path`: whether it answered 200.
fn get(port: u16, path: &str) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    );
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out.starts_with("HTTP/1.") && out.contains(" 200 ")
}

fn gone(pid: u32) -> bool {
    !earwig_core::platform::is_alive(pid)
        || earwig_core::platform::proc_status(pid).is_none_or(|s| s.state == "zombie")
}

/// The process the session's Overview describes (the server under a
/// launcher, once it listens).
fn server_pid(v: &SessionView) -> u32 {
    v.session()
        .overview()
        .map_or(v.session().pid(), |o| o.process.pid)
}

fn port_in_logs(v: &SessionView) -> Option<u16> {
    v.session()
        .logs(&Default::default())
        .iter()
        .find_map(|l| l.message.split("listening on ").nth(1)?.trim().parse().ok())
}

#[test]
fn the_owners_journey_through_a_launcher() {
    let Some(py) = python() else {
        println!("SKIPPED: no Python 3.12 or later");
        return;
    };
    let t = Tmp::new("shop");
    let shop = t.dir("projects/shop");
    std::fs::write(shop.join("server.py"), SERVER).unwrap();
    std::fs::write(shop.join("wrap.py"), WRAP).unwrap();
    std::fs::write(shop.join("pyproject.toml"), "[project]\nname = \"shop\"\n").unwrap();
    let up = t.dir("projects/upstream");
    std::fs::write(up.join("server.py"), SERVER).unwrap();
    std::fs::write(up.join("wrap.py"), WRAP).unwrap();
    std::fs::write(
        up.join("pyproject.toml"),
        "[project]\nname = \"upstream\"\n",
    )
    .unwrap();

    // A program started outside earwig, through the same launcher, in a
    // job of its own (as a terminal starts it).
    let mut outside = {
        use std::os::unix::process::CommandExt;
        Command::new(&py)
            .args(["wrap.py", "server.py"])
            .current_dir(&up)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut line = String::new();
    BufReader::new(outside.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let up_port: u16 = line
        .trim()
        .strip_prefix("listening on ")
        .unwrap()
        .parse()
        .unwrap();
    let up_wrapper = outside.id();
    let up_child = earwig_core::platform::descendants(up_wrapper)[0];
    let outside = Own(outside);

    // 1. The window as it starts with no saved choice: bars hidden.
    let shell = Shell::new(
        ListenerPicker::with_listeners(Vec::new()),
        earwig_core::capabilities(),
        Vec::new(),
        0,
    )
    .with_config(t.0.join("config.toml"))
    .with_state_dir(&t.dir("state"))
    .with_helpers_dir(t.dir("helpers"))
    .with_start_dir(t.dir("started-here").to_str().unwrap());
    let mut h: H = Harness::builder()
        .with_size(Vec2::new(1400.0, 900.0))
        .with_theme(Theme::Dark)
        .with_max_steps(4)
        .wgpu()
        .build_eframe(move |_| shell);
    frames(&mut h, 3);
    assert!(h.state().config().hide_bars, "bars hidden at first");
    println!("step 1: bars hidden by default");

    // 2. The Run box's Run: `python wrap.py server.py` in the project.
    let ctx = h.ctx.clone();
    h.state_mut().launch(
        shop.to_str().unwrap(),
        &format!("'{}' wrap.py server.py", py.display()),
    );
    assert_eq!(h.state().error(), None);
    assert_eq!(h.state().sessions().len(), 1);
    let wrapper = h.state().sessions()[0].session().pid();
    assert!(
        until(&mut h, Duration::from_secs(40), |h| {
            let v = &h.state().sessions()[0];
            server_pid(v) != wrapper
                && v.in_process()
                    .is_some_and(|s| s.python.active() && s.traffic.active())
                && port_in_logs(v).is_some()
        }),
        "the server under the launcher, with earwig's helpers: {:?}",
        h.state().sessions()[0].in_process()
    );
    let child = server_pid(&h.state().sessions()[0]);
    let port = port_in_logs(&h.state().sessions()[0]).unwrap();
    assert_eq!(
        earwig_core::platform::proc_status(child).unwrap().ppid,
        wrapper,
        "the server is the launcher's child"
    );
    assert!(
        until(&mut h, Duration::from_secs(10), |h| titles(h)[0]
            .ends_with(&format!("({child})"))),
        "the tab names the server, not the launcher: {:?} (launcher {wrapper}, server {child})",
        titles(&h)
    );
    println!("step 2: started through the launcher: {}", titles(&h)[0]);

    // 3. With the bars hidden, the bottom row says which program this is.
    let title0 = titles(&h)[0].clone();
    assert!(
        has_label_containing(&h, &format!("{title0} · started here")),
        "the bottom row names the program"
    );
    picture(&mut h, "journey-01-bars-hidden-says-which-program");

    // 4. Its Overview: no "did not start" box, no restart offered.
    typ(&mut h, "1");
    assert_eq!(active(&h).tab, Tab::Overview);
    frames(&mut h, 3);
    assert!(
        !has_label_containing(&h, "did not start"),
        "the launched server's Overview says earwig did not start it"
    );
    assert!(
        h.query_all_by_label("Restart under earwig")
            .next()
            .is_none()
    );
    picture(&mut h, "journey-02-launched-overview-no-warning");
    println!("step 4: the launched Overview has no warning");

    // 5. The left panel lists the server (its pid, not the launcher's)
    // and marks it open.
    show_listeners(&mut h, &[wrapper, child, up_wrapper, up_child]);
    assert!(
        h.state().picker().open_marker(child).is_some(),
        "the server is marked as open"
    );
    assert!(h.state().picker().open_marker(up_child).is_none());
    picture(&mut h, "journey-03-list-marks-the-server-open");

    // 6. Clicking it, or :attach PID, shows the launched tab: no second.
    click_card(&mut h, "shop", port);
    assert_eq!(
        titles(&h).len(),
        1,
        "a click on the server opened another tab: {:?}",
        titles(&h)
    );
    assert_eq!(h.state().active(), 0);
    assert!(
        h.state()
            .message()
            .is_some_and(|m| m.contains("runs under")),
        "{:?}",
        h.state().message()
    );
    h.state_mut().run_command(&ctx, &format!("attach {child}"));
    frames(&mut h, 2);
    assert_eq!(titles(&h).len(), 1, ":attach opened another tab");
    println!("step 6: the server's card shows the launched tab");

    // 7. A program earwig did not start: its own tab, said truthfully.
    click_card(&mut h, "upstream", up_port);
    assert_eq!(titles(&h).len(), 2);
    assert_eq!(h.state().active(), 1);
    typ(&mut h, "1");
    assert!(
        until(&mut h, Duration::from_secs(10), |h| has_label_containing(
            h,
            "did not start"
        )),
        "a program earwig did not start says so"
    );
    assert!(
        has_label_containing(&h, " · 2/2"),
        "the bottom row counts tabs"
    );

    // 8. Restart under earwig: the tab is replaced in place.
    click(&mut h, "Restart under earwig");
    click(&mut h, "Stop and restart");
    assert!(
        until(&mut h, Duration::from_secs(60), |h| h.state().sessions()[1]
            .session()
            .info()
            .launched),
        "the restart did not finish"
    );
    assert_eq!(titles(&h).len(), 2, "no tab left behind: {:?}", titles(&h));
    assert_eq!(h.state().active(), 1, "the same tab");
    assert!(
        h.state().sessions().iter().all(|s| s.is_running()),
        "no ended tab"
    );
    assert!(
        h.state()
            .message()
            .is_some_and(|m| m.contains("restarted under earwig in this tab")),
        "{:?}",
        h.state().message()
    );
    let up_wrapper2 = h.state().sessions()[1].session().pid();
    assert!(
        until(&mut h, Duration::from_secs(40), |h| {
            let v = &h.state().sessions()[1];
            server_pid(v) != up_wrapper2 && port_in_logs(v).is_some()
        }),
        "the restarted server"
    );
    let up_child2 = server_pid(&h.state().sessions()[1]);
    let up_port2 = port_in_logs(&h.state().sessions()[1]).unwrap();
    assert!(gone(up_wrapper) && gone(up_child), "the old copy stopped");
    assert!(until(&mut h, Duration::from_secs(10), |h| titles(h)[1]
        .ends_with(&format!("({up_child2})"))));
    show_listeners(&mut h, &[wrapper, child, up_wrapper2, up_child2]);
    assert!(h.state().picker().open_marker(up_child2).is_some());
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 0);
    click_card(&mut h, "upstream", up_port2);
    assert_eq!(titles(&h).len(), 2, "the restarted server has its tab");
    assert_eq!(h.state().active(), 1);
    assert!(
        until(&mut h, Duration::from_secs(10), |h| !has_label_containing(
            h,
            "did not start"
        )),
        "after the restart nothing says earwig did not start it"
    );
    picture(&mut h, "journey-04-restarted-in-place");
    drop(outside);
    println!("step 8: restarted in place: {:?}", titles(&h));

    // 9. Session tabs and views by key.
    typ(&mut h, "J");
    assert_eq!(h.state().active(), 0, "J");
    typ(&mut h, "J");
    assert_eq!(h.state().active(), 1, "J again");
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 0, "K");
    typ(&mut h, "1");
    typ(&mut h, "gt");
    assert_eq!(active(&h).tab, Tab::Traffic, "gt");
    typ(&mut h, "gT");
    assert_eq!(active(&h).tab, Tab::Overview, "gT");

    // 10. xx: the bars; tabs and views answer clicks.
    typ(&mut h, "xx");
    assert!(!h.state().config().hide_bars);
    let ts = titles(&h);
    click(&mut h, &ts[1]);
    assert_eq!(h.state().active(), 1, "a click on the second session tab");
    click(&mut h, &ts[0]);
    assert_eq!(h.state().active(), 0, "a click on the first session tab");
    let logs = h
        .query_all_by_label_contains("Logs (")
        .next()
        .and_then(|n| n.accesskit_node().label())
        .expect("a Logs view tab");
    click(&mut h, &logs);
    assert_eq!(active(&h).tab, Tab::Logs, "a click on a view tab");
    let traffic = h
        .query_all_by_label_contains("Traffic (")
        .next()
        .and_then(|n| n.accesskit_node().label())
        .expect("a Traffic view tab");
    click(&mut h, &traffic);
    assert_eq!(active(&h).tab, Tab::Traffic);
    picture(&mut h, "journey-05-bars-shown");
    println!("step 10: tabs answer clicks and keys");

    // 11. p, then calls: a profiled call, in this session only.
    typ(&mut h, "p");
    assert!(
        h.state()
            .message()
            .is_some_and(|m| m.contains("profiling the next calls")),
        "{:?}",
        h.state().message()
    );
    assert!(until(&mut h, Duration::from_secs(10), |h| !h
        .state()
        .sessions()[0]
        .session()
        .profiles()
        .is_empty()));
    let mut profiled = None;
    for _ in 0..6 {
        assert!(get(port, "/order"));
        let ok = until(&mut h, Duration::from_secs(6), |h| {
            let v = &h.state().sessions()[0];
            v.session()
                .flows(&Default::default())
                .into_iter()
                .filter(|f| {
                    f.http
                        .as_ref()
                        .and_then(|x| x.path.as_deref())
                        .is_some_and(|p| p.starts_with("/order"))
                })
                .any(|f| v.call_pane(&f).profiled())
        });
        if ok {
            let v = &h.state().sessions()[0];
            profiled = v
                .session()
                .flows(&Default::default())
                .into_iter()
                .filter(|f| {
                    f.http
                        .as_ref()
                        .and_then(|x| x.path.as_deref())
                        .is_some_and(|p| p.starts_with("/order"))
                })
                .find(|f| v.call_pane(f).profiled());
            break;
        }
    }
    let row = profiled.expect("a profiled /order call after p, with no restart");
    assert_eq!(row.pid, Some(child), "the call is the server's");
    assert!(
        h.state().sessions()[1]
            .session()
            .flows(&Default::default())
            .iter()
            .all(|f| f.id != row.id || f.pid != Some(child)),
        "the call is not in the other session"
    );
    assert_eq!(titles(&h).len(), 2);
    println!("step 11: a profiled call through the launcher");

    // 12. Open the row and its This call pane; its sub-tabs by click and
    // by ] and [.
    {
        let v = &mut h.state_mut().sessions_mut()[0];
        v.traffic_table_mut().select(Some(row.id));
    }
    frames(&mut h, 2);
    press(&mut h, Key::Enter);
    assert!(
        active(&h).traffic_table().details_open(),
        "Enter opens the row"
    );
    for _ in 0..8 {
        if active(&h).detail_tab() == DetailTab::Profile {
            break;
        }
        typ(&mut h, "l");
    }
    assert_eq!(active(&h).detail_tab(), DetailTab::Profile);
    click(&mut h, CallTab::Path.label());
    assert_eq!(active(&h).call_tab(), CallTab::Path, "a click on a sub-tab");
    typ(&mut h, "]");
    assert_eq!(active(&h).call_tab(), CallTab::Functions, "]");
    typ(&mut h, "[");
    assert_eq!(active(&h).call_tab(), CallTab::Path, "[");
    picture(&mut h, "journey-06-this-call");

    // 13. dd removes the row, dD every row.
    let before = active(&h).traffic_table().len();
    typ(&mut h, "dd");
    assert_eq!(active(&h).traffic_table().len(), before - 1, "dd");
    typ(&mut h, "dD");
    assert_eq!(active(&h).traffic_table().len(), 0, "dD");
    assert!(active(&h).session().flows(&Default::default()).is_empty());

    // 14. q: asks again while programs started here run, then quits.
    typ(&mut h, "q");
    assert!(
        h.state()
            .message()
            .is_some_and(|m| m.starts_with("q again to quit")),
        "{:?}",
        h.state().message()
    );
    assert!(!h.state().quitting());
    typ(&mut h, "q");
    assert!(h.state().quitting());
    println!("step 14: q, q quits");

    // Closing ends what was started here.
    let started = [wrapper, child, up_wrapper2, up_child2];
    drop(h);
    let end = Instant::now() + Duration::from_secs(10);
    while started.iter().any(|p| !gone(*p)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in started {
        assert!(gone(p), "pid {p} still runs");
    }
}

/// The tab strips with the user's state of 2026-12-23 and no program:
/// bars hidden at start, then `xx`; several tabs, one ended, one
/// recorded. A click on a session tab shows it, a click on a view tab
/// shows that view, `J`/`K` and `gt`/`gT` too; a click into a text box
/// does not leave the keys dead once the tabs are clicked.
#[test]
fn tabs_answer_clicks_and_keys_after_xx() {
    let dir = Tmp::new("tabs");
    // A program started here that ended (exits at once).
    let mut ended = SessionView::new(Session::launch(&["/bin/sh", "-c", "exit 0"]).unwrap());
    let end = Instant::now() + Duration::from_secs(10);
    while ended.is_running() && Instant::now() < end {
        ended.pump();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!ended.is_running());
    let sessions = vec![
        SessionView::new(Session::open_export(support::exited_session())),
        SessionView::new(Session::open_demo(support::api_session())),
        ended,
        SessionView::new(Session::open_demo(support::aws_session())),
    ];
    let shell = Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::full_caps(),
        sessions,
        3,
    )
    .with_config(dir.0.join("config.toml"));
    let mut h: H = Harness::builder()
        .with_size(Vec2::new(1400.0, 900.0))
        .with_theme(Theme::Dark)
        .with_max_steps(4)
        .build_eframe(move |_| shell);
    frames(&mut h, 3);
    assert!(h.state().config().hide_bars);
    typ(&mut h, "xx");
    assert!(!h.state().config().hide_bars);
    let ts = titles(&h);
    click(&mut h, &ts[1]);
    assert_eq!(h.state().active(), 1);
    let conn = h
        .query_all_by_label_contains("Connections (")
        .next()
        .and_then(|n| n.accesskit_node().label())
        .unwrap();
    click(&mut h, &conn);
    assert_eq!(active(&h).tab, Tab::Connections);
    // A click into the export box takes the keyboard (J is typed there),
    // a click on a session tab gives it back.
    h.query_all_by_role(Role::TextInput)
        .find(|n| {
            n.accesskit_node()
                .value()
                .is_some_and(|v| v.ends_with(".json"))
        })
        .expect("the export box")
        .click();
    frames(&mut h, 2);
    typ(&mut h, "J");
    assert_eq!(h.state().active(), 1, "J went into the text box");
    click(&mut h, &ts[3]);
    assert_eq!(h.state().active(), 3, "a click on a tab, from a text box");
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 2, "K works after the click");
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 1);
    typ(&mut h, "gt");
    assert_ne!(active(&h).tab, Tab::Connections, "gt");
    // The ended tab is still a tab.
    click(&mut h, &format!("{} · ended", ts[2]));
    assert_eq!(h.state().active(), 2);
}

/// `name`'s full path on `$PATH`, if there.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A Node server like `SERVER`: `/order` spins 60 ms.
const NODE_SERVER: &str = r#"
const http = require('http');
function spin(ms) { const end = Date.now() + ms; let x = 0; while (Date.now() < end) { x += 1; } return x; }
const srv = http.createServer((req, res) => {
  if (req.url.startsWith('/order')) spin(60);
  res.writeHead(200, { 'Content-Length': 3, 'Connection': 'close' });
  res.end('ok\n');
});
srv.listen(0, '127.0.0.1', () => console.log('listening on ' + srv.address().port));
"#;

/// The owner's real case with a real launcher: the Run box starts `line`
/// in project `name` (its files written first); the launcher's server
/// child is what the tab is about, it is marked open, a click on it
/// shows the same tab, the Overview never says "did not start", and
/// (`profile`) `p` profiles its calls with no restart. Everything started
/// is gone afterwards.
fn through_real_launcher(name: &str, files: &[(&str, &str)], line: &str, profile: bool) {
    let t = Tmp::new(name);
    let proj = t.dir(&format!("projects/{name}"));
    for (f, text) in files {
        std::fs::write(proj.join(f), text).unwrap();
    }
    let shell = Shell::new(
        ListenerPicker::with_listeners(Vec::new()),
        earwig_core::capabilities(),
        Vec::new(),
        0,
    )
    .with_config(t.0.join("config.toml"))
    .with_state_dir(&t.dir("state"))
    .with_helpers_dir(t.dir("helpers"))
    .with_start_dir(proj.to_str().unwrap());
    let mut h: H = Harness::builder()
        .with_size(Vec2::new(1400.0, 900.0))
        .with_theme(Theme::Dark)
        .with_max_steps(4)
        .build_eframe(move |_| shell);
    frames(&mut h, 3);
    let line = line.replace("@DIR@", t.0.to_str().unwrap());
    h.state_mut().launch(proj.to_str().unwrap(), &line);
    assert_eq!(h.state().error(), None, "{line}");
    let launcher = h.state().sessions()[0].session().pid();
    let ok = until(&mut h, Duration::from_secs(60), |h| {
        let v = &h.state().sessions()[0];
        server_pid(v) != launcher && port_in_logs(v).is_some()
    });
    let v = &h.state().sessions()[0];
    assert!(
        ok,
        "{name}: no server under the launcher: running {}, logs {:?}",
        v.is_running(),
        v.session()
            .logs(&Default::default())
            .iter()
            .map(|l| l.message.clone())
            .collect::<Vec<_>>()
    );
    let child = server_pid(v);
    let port = port_in_logs(v).unwrap();
    let tree = v.session().member_pids();
    let chain: Vec<String> = tree
        .iter()
        .map(|p| {
            let n = earwig_core::platform::proc_status(*p).map_or("?".into(), |s| s.name);
            format!("{n} ({p})")
        })
        .collect();
    println!("{name}: launcher {launcher}, server {child} on :{port}; tree {chain:?}");
    assert!(
        until(&mut h, Duration::from_secs(10), |h| h.state().sessions()[0]
            .title()
            .ends_with(&format!("({child})"))),
        "{name}: the tab names the server: {}",
        h.state().sessions()[0].title()
    );
    typ(&mut h, "1");
    frames(&mut h, 5);
    assert!(
        !has_label_containing(&h, "did not start"),
        "{name}: the launched Overview says did not start"
    );
    assert!(
        h.query_all_by_label("Restart under earwig")
            .next()
            .is_none()
    );
    show_listeners(&mut h, &tree);
    assert!(
        h.state().picker().open_marker(child).is_some(),
        "{name}: the server is marked open"
    );
    click_card(&mut h, name, port);
    assert_eq!(titles(&h).len(), 1, "{name}: a click opened another tab");
    let ins = h.state().sessions()[0].in_process().map(|s| {
        format!(
            "python agent {:?}, requests in-process {:?}",
            s.python.state, s.traffic.state
        )
    });
    println!("{name}: {ins:?}");
    if profile {
        typ(&mut h, "p");
        assert!(until(&mut h, Duration::from_secs(10), |h| !h
            .state()
            .sessions()[0]
            .session()
            .profiles()
            .is_empty()));
        let mut found = None;
        for _ in 0..6 {
            assert!(get(port, "/order"));
            if until(&mut h, Duration::from_secs(6), |h| {
                let v = &h.state().sessions()[0];
                v.session()
                    .flows(&Default::default())
                    .iter()
                    .any(|f| v.call_pane(f).profiled())
            }) {
                let v = &h.state().sessions()[0];
                found = v
                    .session()
                    .flows(&Default::default())
                    .into_iter()
                    .find(|f| v.call_pane(f).profiled());
                break;
            }
        }
        let row = found.unwrap_or_else(|| panic!("{name}: no profiled call after p"));
        assert_eq!(row.pid, Some(child), "{name}: the call is the server's");
        println!("{name}: p profiled a call of pid {child}, no restart");
    }
    drop(h);
    let end = Instant::now() + Duration::from_secs(10);
    while tree.iter().any(|p| !gone(*p)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in &tree {
        assert!(gone(*p), "{name}: pid {p} still runs");
    }
}

/// `uv run server.py`, the owner's real case (skipped without `uv`):
/// offline, with the test's Python and a cache of its own.
#[test]
fn uv_run_is_its_server() {
    let (Some(py), Some(uv)) = (python(), on_path("uv")) else {
        println!("SKIPPED: needs uv and Python 3.12 or later");
        return;
    };
    through_real_launcher(
        "uvshop",
        &[
            (
                "pyproject.toml",
                "[project]\nname = \"uvshop\"\nversion = \"0.1.0\"\nrequires-python = \">=3.12\"\ndependencies = []\n",
            ),
            ("server.py", SERVER),
        ],
        &format!(
            "UV_OFFLINE=1 UV_NO_PROGRESS=1 UV_CACHE_DIR=@DIR@/uv-cache UV_PYTHON='{}' '{}' run server.py",
            py.display(),
            uv.display()
        ),
        true,
    );
}

/// `sh -c` (a line with `&&` goes through `/bin/sh -c`): the server
/// under the shell is the tab's.
#[test]
fn sh_c_is_its_server() {
    let Some(py) = python() else {
        println!("SKIPPED: no Python 3.12 or later");
        return;
    };
    through_real_launcher(
        "shshop",
        &[
            ("pyproject.toml", "[project]\nname = \"shshop\"\n"),
            ("server.py", SERVER),
        ],
        &format!("true && '{}' server.py", py.display()),
        false,
    );
}

/// `npm run start` and `npx node` (skipped without node and npm): the
/// Node server under npm (and its shell) is the tab's.
#[test]
fn npm_run_and_npx_are_their_server() {
    let (Some(node), Some(npm), Some(npx)) = (on_path("node"), on_path("npm"), on_path("npx"))
    else {
        println!("SKIPPED: needs node, npm and npx");
        return;
    };
    let bin = node.parent().unwrap().display().to_string();
    let pkg = |name: &str| {
        format!(
            "{{\"name\": \"{name}\", \"version\": \"0.1.0\", \"private\": true, \"scripts\": {{\"start\": \"node server.js\"}}}}\n"
        )
    };
    through_real_launcher(
        "npmshop",
        &[
            ("package.json", &pkg("npmshop")),
            ("server.js", NODE_SERVER),
        ],
        &format!(
            "PATH={bin}:/usr/bin:/bin npm_config_cache=@DIR@/npm-cache npm_config_update_notifier=false '{}' run start",
            npm.display()
        ),
        false,
    );
    through_real_launcher(
        "npxshop",
        &[
            ("package.json", &pkg("npxshop")),
            ("server.js", NODE_SERVER),
        ],
        &format!(
            "PATH={bin}:/usr/bin:/bin npm_config_cache=@DIR@/npm-cache npm_config_update_notifier=false '{}' --no-install node server.js",
            npx.display()
        ),
        false,
    );
}

/// A sleeping Python program in a job of its own (as a terminal starts
/// it): earwig can restart it (it is not a system program).
fn sleeper(py: &Path, dir: &Path) -> Own {
    use std::os::unix::process::CommandExt;
    Own(Command::new(py)
        .args(["-c", "import time; time.sleep(300)"])
        .current_dir(dir)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap())
}

/// The view the active session shows.
fn view(h: &H) -> Tab {
    active(h).tab
}

/// One surface (a dialog, a window, the command line, a text box, the
/// details): opened from session `from`, then a click on another session
/// tab, `J` and `gt`. Each either acts, or the surface is shown (never an
/// unseen thing eating input) and Esc closes it; afterwards a click on a
/// tab and `J` act. Returns what happened, for the test's output.
fn probe(
    h: &mut H,
    surface: &str,
    from: usize,
    open: &dyn Fn(&mut H),
    is_open: &dyn Fn(&H) -> bool,
    shown: &dyn Fn(&H) -> bool,
) -> String {
    let ts = titles(h);
    h.state_mut().set_active(from);
    frames(h, 3);
    open(h);
    frames(h, 3);
    assert!(is_open(h), "{surface}: did not open");
    assert!(shown(h), "{surface}: open but not shown");
    let mut said = Vec::new();
    let mut eaten = false;
    // A click on another session's tab.
    let other = if from == 0 { 1 } else { 0 };
    click(h, &ts[other]);
    if h.state().active() == other {
        said.push("click acts");
    } else {
        said.push("click held");
        eaten = true;
    }
    if is_open(h) {
        assert!(shown(h), "{surface}: open after the click, not shown");
    }
    let at = h.state().active();
    typ(h, "J");
    if h.state().active() != at {
        said.push("J acts");
    } else {
        said.push("J held");
        eaten = true;
    }
    if is_open(h) {
        assert!(shown(h), "{surface}: open after J, not shown");
    }
    let v = view(h);
    typ(h, "gt");
    if view(h) != v {
        said.push("gt acts");
    } else {
        said.push("gt held");
        eaten = true;
    }
    if is_open(h) {
        assert!(shown(h), "{surface}: open after gt, not shown");
        for _ in 0..2 {
            if is_open(h) {
                press(h, Key::Escape);
            }
        }
        assert!(!is_open(h), "{surface}: Esc does not close it");
        said.push("Esc closes it");
    } else if eaten {
        said.push("closed by then");
    }
    // Afterwards: nothing left holding the keyboard or the pointer.
    let at = h.state().active();
    typ(h, "J");
    assert_ne!(h.state().active(), at, "{surface}: J dead after it closed");
    let target = if h.state().active() == 0 { 1 } else { 0 };
    click(h, &ts[target]);
    assert_eq!(
        h.state().active(),
        target,
        "{surface}: tab click dead after it closed"
    );
    let line = format!("{surface}: {}", said.join(", "));
    println!("{line}");
    line
}

/// The coordinator's theory of "can't change the tabs" (0.12.0): a
/// surface open, perhaps unseen, swallowing clicks and keys. Every
/// surface the window has, opened, then a tab click, `J` and `gt`: each
/// acts or the surface is in front and Esc closes it. Also: `:` and `?`
/// over the restart dialog, the restart dialog when its target died
/// before the restart, a restart finishing while another tab is shown,
/// and `q`'s question.
#[test]
fn no_surface_eats_input_unseen() {
    let Some(py) = python() else {
        println!("SKIPPED: no Python 3.12 or later");
        return;
    };
    let t = Tmp::new("surfaces");
    let proj = t.dir("projects/nap");
    std::fs::write(proj.join("pyproject.toml"), "[project]\nname = \"nap\"\n").unwrap();
    let sessions = vec![
        SessionView::new(Session::open_demo(support::api_session())),
        SessionView::new(Session::open_demo(support::aws_session())),
    ];
    let shell = Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::full_caps(),
        sessions,
        0,
    )
    .with_config(t.0.join("config.toml"))
    .with_state_dir(&t.dir("state"))
    .with_helpers_dir(t.dir("helpers"))
    .with_start_dir(proj.to_str().unwrap());
    let mut h: H = Harness::builder()
        .with_size(Vec2::new(1400.0, 900.0))
        .with_theme(Theme::Dark)
        .with_max_steps(4)
        .build_eframe(move |_| shell);
    let ctx = h.ctx.clone();
    frames(&mut h, 3);
    // Programs earwig did not start (2, 4), one it started (3).
    let a = sleeper(&py, &proj);
    h.state_mut()
        .run_command(&ctx, &format!("attach {}", a.0.id()));
    h.state_mut().launch(
        proj.to_str().unwrap(),
        &format!("'{}' -c 'import time; time.sleep(300)'", py.display()),
    );
    let b = sleeper(&py, &proj);
    h.state_mut()
        .run_command(&ctx, &format!("attach {}", b.0.id()));
    frames(&mut h, 5);
    assert_eq!(titles(&h).len(), 5, "{:?}", titles(&h));
    typ(&mut h, "xx");
    assert!(!h.state().config().hide_bars);

    let restart_shown = |h: &H| {
        has_label_containing(h, "Stop and restart")
            || has_label_containing(h, "Restart failed")
            || has_label_containing(h, "Cannot restart it")
            || has_label_containing(h, "and starting it again")
    };
    let mut report = vec![
        probe(
            &mut h,
            "restart plan (Confirm)",
            2,
            &|h| {
                let ctx = h.ctx.clone();
                h.state_mut().run_command(&ctx, "restart");
            },
            &|h| active(h).dialog_open(),
            &restart_shown,
        ),
        probe(
            &mut h,
            "enable-capture dialog",
            0,
            &|h| {
                let i = h.state().active();
                h.state_mut().sessions_mut()[i].open_capture_dialog();
            },
            &|h| active(h).dialog_open(),
            &|h| has_label_containing(h, "Enable full capture"),
        ),
        probe(
            &mut h,
            "Settings",
            0,
            &|h| {
                let ctx = h.ctx.clone();
                h.state_mut().run_command(&ctx, "settings");
            },
            &|h| h.state().settings_open(),
            &|h| h.query_all_by_label("Settings").next().is_some(),
        ),
        probe(
            &mut h,
            "help (?)",
            0,
            &|h| typ(h, "?"),
            &|h| h.state().help().is_some(),
            &|h| h.query_all_by_label("Help").next().is_some(),
        ),
        probe(
            &mut h,
            "command line (:)",
            0,
            &|h| typ(h, ":"),
            &|h| h.state().command_line().is_some(),
            &|h| h.query_all_by_label(":").next().is_some(),
        ),
        probe(
            &mut h,
            ": over the restart plan",
            2,
            &|h| {
                let ctx = h.ctx.clone();
                h.state_mut().run_command(&ctx, "restart");
                frames(h, 3);
                typ(h, ":");
            },
            &|h| h.state().command_line().is_some() || active(h).dialog_open(),
            &|h| restart_shown(h) || h.query_all_by_label(":").next().is_some(),
        ),
        probe(
            &mut h,
            "? over the restart plan",
            2,
            &|h| {
                let ctx = h.ctx.clone();
                h.state_mut().run_command(&ctx, "restart");
                frames(h, 3);
                typ(h, "?");
            },
            &|h| h.state().help().is_some() || active(h).dialog_open(),
            &|h| restart_shown(h) || h.query_all_by_label("Help").next().is_some(),
        ),
        probe(
            &mut h,
            "the list's filter box",
            0,
            &|h| {
                h.query_all_by_role(Role::TextInput)
                    .find(|n| {
                        n.accesskit_node()
                            .placeholder()
                            .is_some_and(|p| p.starts_with("filter: project"))
                    })
                    .expect("the filter box")
                    .click();
                frames(h, 2);
            },
            &|h| h.ctx.text_edit_focused(),
            &|_| true,
        ),
        probe(
            &mut h,
            "a row's details",
            0,
            &|h| {
                h.state_mut().sessions_mut()[0].tab = Tab::Traffic;
                frames(h, 2);
                typ(h, "gg");
                press(h, Key::Enter);
            },
            &|h| has_label_containing(h, "Headers"),
            &|h| has_label_containing(h, "Headers"),
        ),
    ];

    // q's question (a program started here runs): the next key acts.
    h.state_mut().set_active(3);
    frames(&mut h, 2);
    typ(&mut h, "q");
    assert!(
        h.state()
            .message()
            .is_some_and(|m| m.starts_with("q again")),
        "{:?}",
        h.state().message()
    );
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 2, "K after q's question");
    typ(&mut h, "q");
    assert!(!h.state().quitting(), "q after another key asks again");
    let line = "q's question: K acts, q asks again".to_string();
    println!("{line}");
    report.push(line);

    // A restart whose target died before it ran: the dialog says so (or
    // the program starts again), Esc closes it, the tabs act.
    h.state_mut().set_active(4);
    frames(&mut h, 3);
    h.state_mut().run_command(&ctx, "restart");
    frames(&mut h, 3);
    assert!(has_label_containing(&h, "Stop and restart"));
    drop(b);
    frames(&mut h, 3);
    click(&mut h, "Stop and restart");
    let settled = until(&mut h, Duration::from_secs(30), |h| {
        !h.state().sessions()[4].dialog_open() || has_label_containing(h, "Restart failed")
    });
    assert!(settled, "the restart of a dead target never settled");
    let outcome = if has_label_containing(&h, "Restart failed") {
        "Restart failed shown"
    } else {
        "started again"
    };
    report.push(probe(
        &mut h,
        &format!("restart of a dead target ({outcome})"),
        4,
        &|_| {},
        &|h| active(h).dialog_open() || h.state().active() == 4,
        &|h| restart_shown(h) || !active(h).dialog_open(),
    ));

    // A restart that finishes while another tab is shown: collected when
    // its tab is back, replaced in place, the tabs act.
    h.state_mut().set_active(2);
    frames(&mut h, 3);
    h.state_mut().run_command(&ctx, "restart");
    frames(&mut h, 3);
    click(&mut h, "Stop and restart");
    typ(&mut h, "J");
    assert_eq!(h.state().active(), 3, "J while a restart runs");
    frames(&mut h, 40);
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 2);
    assert!(
        until(&mut h, Duration::from_secs(60), |h| h.state().sessions()[2]
            .session()
            .info()
            .launched),
        "the restart never landed in its tab"
    );
    assert_eq!(titles(&h).len(), 5, "replaced in place: {:?}", titles(&h));
    let ts = titles(&h);
    click(&mut h, &ts[0]);
    assert_eq!(h.state().active(), 0, "a tab click after the restart");
    typ(&mut h, "J");
    assert_eq!(h.state().active(), 1, "J after the restart");
    let line = "a restart landing while another tab is shown: replaced in place, tabs act";
    println!("{line}");
    report.push(line.to_string());

    let started: Vec<u32> = h
        .state()
        .sessions()
        .iter()
        .filter(|s| s.session().info().launched)
        .map(|s| s.session().pid())
        .collect();
    drop(a);
    drop(h);
    let end = Instant::now() + Duration::from_secs(10);
    while started.iter().any(|p| !gone(*p)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in started {
        assert!(gone(p), "pid {p} still runs");
    }
    println!("surfaces checked:\n{}", report.join("\n"));
}
