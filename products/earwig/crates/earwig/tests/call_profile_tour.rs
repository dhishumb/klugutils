//! A request's Profile pane, driven headlessly (egui_kittest; snapshots
//! with wgpu), from a recorded session of a real app:
//! `tests/fixtures/call-profile-real.json` holds what earwig saw of a
//! Python API it started (its agent in each Python process) that calls a
//! second Python process for each request, beside a Node process and a
//! native one, with "Profile the next calls" on. It was recorded by
//! `earwig-core`'s `call_profile` test and trimmed by the ignored
//! `record_call_profile_session` below:
//!
//! ```sh
//! EARWIG_CALL_PROFILE_EXPORT=/tmp/call.json cargo test -p earwig-core \
//!     --features interpose --test call_profile -- --nocapture
//! EARWIG_CALL_PROFILE_EXPORT=/tmp/call.json cargo test -p earwig \
//!     --test call_profile_tour -- --ignored record_call
//! cargo test -p earwig --test call_profile_tour -- --nocapture
//! ```
//!
//! Snapshots go to `$EARWIG_SHOTS_DIR`, else `target/call-profile-tour`.

mod support;

use std::path::{Path, PathBuf};

use earwig::app::tour::Shell;
use earwig_core::{Flow, RuntimeKind, Session, SessionExport};
use earwig_ui::detail::DetailTab;
use earwig_ui::detail::profile::{self, AppProcess, CallAsk, CallBuilt, CallContext};
use earwig_ui::{ListenerPicker, SessionView, Tab};
use egui::{Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

type H = Harness<'static, Shell>;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/call-profile-real.json"
);

/// The query value the recorded calls carried: never shown.
const SECRET: &str = "s3cret";

fn shots() -> PathBuf {
    let dir = std::env::var_os("EARWIG_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/call-profile-tour")
        });
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

// ------------------------------------------------------------- recording

/// Trim `earwig-core`'s export of the real run into the fixture: the
/// flows, the profiles (with their per-sample times), the agents' status
/// and the process tree by name; no paths, environment, logs or
/// connections.
#[test]
#[ignore = "trims a fresh recording into the fixture"]
fn record_call_profile_session() {
    let from = std::env::var_os("EARWIG_CALL_PROFILE_EXPORT").expect("EARWIG_CALL_PROFILE_EXPORT");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&from).unwrap()).unwrap();
    let base = |p: &serde_json::Value| -> serde_json::Value {
        p.as_str()
            .map(|s| s.rsplit('/').next().unwrap_or(s).into())
            .unwrap_or(serde_json::Value::Null)
    };
    let o = &v["overview"];
    let p = &o["process"];
    let children: Vec<serde_json::Value> = p["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            serde_json::json!({
                "pid": c["pid"], "ppid": c["ppid"], "name": c["name"],
                "command": c["name"], "executable": base(&c["executable"]),
            })
        })
        .collect();
    v["overview"] = serde_json::json!({
        "ts_ms": o["ts_ms"],
        "process": {
            "pid": p["pid"], "name": p["name"], "executable": base(&p["executable"]),
            "started_ms": p["started_ms"], "state": p["state"], "children": children,
        },
    });
    v["info"]["process"]["command"] = "python3 api.py".into();
    v["info"]["process"]["path"] = serde_json::Value::Null;
    for k in ["connections", "logs", "notices", "resources", "heap"] {
        v[k] = serde_json::json!([]);
    }
    for k in ["leaks", "alloc_sites", "exit", "proxy"] {
        v[k] = serde_json::Value::Null;
    }
    let text = serde_json::to_string_pretty(&v).unwrap();
    // Readable as an export, with nothing from the machine in it.
    let e: SessionExport = serde_json::from_str(&text).unwrap();
    assert!(!e.profiles.is_empty() && !e.profiles[0].timelines.is_empty());
    for bad in [SECRET, "/Users/", "/var/folders", "/private/"] {
        assert!(!text.contains(bad), "{bad} in the fixture");
    }
    std::fs::write(FIXTURE, text).unwrap();
    println!("recorded {FIXTURE}");
}

// ------------------------------------------------------------- the window

fn session() -> SessionExport {
    serde_json::from_str(&std::fs::read_to_string(FIXTURE).expect("the recorded fixture")).unwrap()
}

fn path_of(f: &Flow) -> &str {
    f.http
        .as_ref()
        .and_then(|m| m.path.as_deref())
        .unwrap_or("")
}

fn harness(e: SessionExport) -> H {
    let mut v = SessionView::new(Session::open_export(e));
    v.tab = Tab::Traffic;
    let shell = Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::full_caps(),
        vec![v],
        0,
    );
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1100.0))
        .with_theme(Theme::Dark)
        .with_max_steps(16)
        .wgpu()
        .build_eframe(move |_| shell);
    h.run_ok();
    h
}

fn settle<S>(h: &mut Harness<'_, S>) {
    h.run_ok();
    h.run_steps(2);
}

fn sv(h: &mut H) -> &mut SessionView {
    let a = h.state().active();
    &mut h.state_mut().sessions_mut()[a]
}

fn open(h: &mut H, pick: impl Fn(&Flow) -> bool) -> Flow {
    let s = sv(h);
    let f = s
        .traffic_table_mut()
        .visible()
        .into_iter()
        .find(|f| pick(f))
        .cloned()
        .expect("the row");
    s.traffic_table_mut().select(Some(f.id));
    s.set_detail_tab(DetailTab::Profile);
    settle(h);
    f
}

fn shot<S>(h: &mut Harness<'_, S>, name: &str) -> PathBuf {
    settle(h);
    let img = h.render().expect("render with wgpu");
    let p = shots().join(format!("{name}.png"));
    img.save(&p).unwrap();
    println!("snapshot {}", p.display());
    p
}

fn has<S>(h: &Harness<'_, S>, part: &str) -> bool {
    h.query_all_by_label_contains(part).next().is_some()
}

#[test]
fn the_profile_pane_of_real_calls_pictured() {
    let e = session();
    let api = e.info.process.pid;
    let mut h = harness(e);

    // A call to the API: its own work, then its wait on the service.
    open(&mut h, |f| {
        path_of(f).starts_with("/chain") && f.pid == Some(api)
    });
    for want in [
        "GET /chain?token=[redacted, 8 chars]",
        profile::NOT_RUNNING,
        "served this call",
        "samples in the call over",
        "api_crunch_for_earwig",
        "service_crunch_for_earwig",
        profile::PYTHON_CAN,
        profile::NODE_CAN,
        profile::NATIVE_CAN,
    ] {
        assert!(has(&h, want), "{want}");
    }
    assert!(!has(&h, SECRET));
    // No button to profile a recording.
    assert!(!has(&h, "Profile the next calls"));
    shot(&mut h, "call-profile-01-api-call");

    // The same call, the API's flame graph open.
    h.get_all_by_label("Flame graph").next().unwrap().click();
    settle(&mut h);
    shot(&mut h, "call-profile-02-api-call-flame");

    // The call the API made, as the service saw it: the service served
    // it, and it is the busy one.
    let f = open(&mut h, |f| {
        path_of(f) == "/work"
            && f.pid != Some(api)
            && f.direction == earwig_core::model::Direction::Inbound
    });
    assert!(has(&h, "served this call"));
    assert!(has(&h, "service_crunch_for_earwig"));
    assert_ne!(f.pid, Some(api));
    h.get_all_by_label("Flame graph").next().unwrap().click();
    settle(&mut h);
    shot(&mut h, "call-profile-03-service-call-flame");

    // h/l reach it after Timing, and round to Headers.
    sv(&mut h).set_detail_tab(DetailTab::Timing);
    let key = |h: &mut H, c: &str| {
        h.event(egui::Event::Text(c.into()));
        settle(h);
        sv(h).detail_tab()
    };
    assert_eq!(key(&mut h, "l"), DetailTab::Profile);
    assert_eq!(key(&mut h, "l"), DetailTab::Headers);
    assert_eq!(key(&mut h, "h"), DetailTab::Profile);
    // `:profile on` against a recording says why not.
    let ctx = h.ctx.clone();
    h.state_mut().run_command(&ctx, "profile on");
    settle(&mut h);
    let said = format!("{:?} {:?}", h.state().message(), h.state().error());
    assert!(said.contains("not running"), "{said}");
}

/// Release with the row: the pane holds nothing once the details close.
#[test]
fn the_profile_pane_is_let_go_with_its_row() {
    let e = session();
    let mut h = harness(e);
    let f = open(&mut h, |f| path_of(f).starts_with("/chain"));
    let (id, bytes) = sv(&mut h).detail_held();
    assert_eq!(id, Some(f.id));
    assert!(bytes > 0 && bytes < 512 * 1024, "{bytes}");
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert_eq!(sv(&mut h).detail_held(), (None, 0));
}

// ------------------------------------------------- the pane, live states

struct Pane {
    built: CallBuilt,
    profiles: Vec<earwig_core::ProfileSample>,
    processes: Vec<AppProcess>,
    sampling: bool,
    live: bool,
    timed: bool,
    asked: Option<CallAsk>,
}

impl Pane {
    fn cx(&self) -> CallContext<'_> {
        CallContext {
            profiles: &self.profiles,
            heap: &[],
            processes: self.processes.clone(),
            sampling: self.sampling,
            live: self.live,
            timed: self.timed,
            now_ms: earwig_core::now_ms(),
        }
    }
}

fn pane(p: Pane) -> Harness<'static, Pane> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1000.0, 700.0))
        .with_theme(Theme::Dark)
        .with_max_steps(16)
        .wgpu()
        .build_ui_state(
            |ui, p: &mut Pane| {
                // The window's background, as in the details panel.
                let fill = ui.visuals().panel_fill;
                ui.ctx()
                    .layer_painter(egui::LayerId::background())
                    .rect_filled(ui.ctx().content_rect(), 0.0, fill);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let cx = CallContext {
                        profiles: &p.profiles,
                        heap: &[],
                        processes: p.processes.clone(),
                        sampling: p.sampling,
                        live: p.live,
                        timed: p.timed,
                        now_ms: earwig_core::now_ms(),
                    };
                    if let Some(a) = profile::show(ui, &mut p.built, &cx) {
                        p.asked = Some(a);
                    }
                });
            },
            p,
        );
    h.run_ok();
    h
}

fn overview_processes(e: &SessionExport) -> Vec<AppProcess> {
    let agents = e
        .in_process
        .as_ref()
        .map(|s| s.python.pids.clone())
        .unwrap_or_default();
    profile::app_processes(
        (e.info.process.pid, &e.info.process.name),
        e.overview.as_ref(),
        &agents,
    )
}

#[test]
fn the_pane_before_profiling_and_without_a_timed_profiler() {
    let e = session();
    let f = e
        .flows
        .iter()
        .find(|f| path_of(f).starts_with("/chain"))
        .cloned()
        .unwrap();
    let processes = overview_processes(&e);

    // The same app, live, profiling off: no samples, no numbers, and the
    // button that turns it on.
    let mut p = Pane {
        built: CallBuilt::new(&f, &empty_cx()),
        profiles: Vec::new(),
        processes,
        sampling: false,
        live: true,
        timed: true,
        asked: None,
    };
    p.built = CallBuilt::new(&f, &p.cx());
    let text = p.built.text();
    println!("--- profiling off ---\n{text}");
    assert!(text.contains(profile::SAMPLING_OFF));
    assert!(text.contains(profile::NOT_SAMPLED_OFF));
    assert!(!text.contains("samples in the call"));
    assert!(!text.contains(SECRET));
    let mut h = pane(p);
    shot(&mut h, "call-profile-04-profiling-off");
    h.get_by_label("Profile the next calls").click();
    settle(&mut h);
    assert_eq!(h.state().asked, Some(CallAsk::ProfileCalls(true)));

    // A program with no timed profiler: a Rust server under a shell,
    // with a Node worker. Each block says what earwig can see.
    let rust = AppProcess {
        pid: 501,
        name: "orders-api".into(),
        runtime: RuntimeKind::Rust,
        agent: false,
        launcher: false,
    };
    let node = AppProcess {
        pid: 502,
        name: "node".into(),
        runtime: RuntimeKind::Node,
        agent: false,
        launcher: false,
    };
    let sh = AppProcess {
        pid: 500,
        name: "sh".into(),
        runtime: RuntimeKind::Unknown,
        agent: false,
        launcher: true,
    };
    let mut g = f.clone();
    g.pid = Some(501);
    let mut p = Pane {
        built: CallBuilt::new(&g, &empty_cx()),
        profiles: Vec::new(),
        processes: vec![sh, rust, node],
        sampling: false,
        live: true,
        timed: false,
        asked: None,
    };
    p.built = CallBuilt::new(&g, &p.cx());
    let text = p.built.text();
    println!("--- no timed profiler ---\n{text}");
    assert!(text.contains(profile::NO_TIMED_PROFILER));
    assert!(text.contains(profile::NATIVE_CAN));
    assert!(text.contains(profile::NODE_CAN));
    assert!(text.contains("Not shown: sh (pid 500)"));
    // The served process first.
    assert!(p.built.blocks[0].served && p.built.blocks[0].pid == 501);
    let mut h = pane(p);
    assert!(!has(&h, "Profile the next calls"));
    shot(&mut h, "call-profile-05-no-timed-profiler");
}

fn empty_cx() -> CallContext<'static> {
    CallContext {
        profiles: &[],
        heap: &[],
        processes: Vec::new(),
        sampling: false,
        live: false,
        timed: false,
        now_ms: 0,
    }
}

/// The recorded pane as text, for the record (and its wording pinned).
#[test]
fn the_recorded_panes_as_text() {
    let e = session();
    let processes = overview_processes(&e);
    let cx = CallContext {
        profiles: &e.profiles,
        heap: &[],
        processes,
        sampling: false,
        live: false,
        timed: true,
        now_ms: earwig_core::now_ms(),
    };
    let api = e.info.process.pid;
    let chain = e
        .flows
        .iter()
        .filter(|f| path_of(f).starts_with("/chain"))
        .max_by_key(|f| {
            CallBuilt::new(f, &cx)
                .blocks
                .iter()
                .filter_map(|b| b.slice.as_ref())
                .map(|s| s.covered_us)
                .sum::<u64>()
        })
        .unwrap();
    let b = CallBuilt::new(chain, &cx);
    let text = b.text();
    println!("--- recorded /chain ---\n{text}");
    assert!(!text.contains(SECRET));
    // Two Python blocks with samples, then Node, then native (sleep).
    let titles: Vec<&str> = b.blocks.iter().map(|b| b.title.as_str()).collect();
    assert!(b.blocks.len() >= 3, "{titles:?}");
    assert!(
        b.blocks[0].slice.is_some() && b.blocks[1].slice.is_some(),
        "{titles:?}"
    );
    // The process that served the call first.
    assert!(b.blocks[0].pid == api && b.blocks[0].served, "{titles:?}");
    assert!(text.contains(profile::NATIVE_CAN), "{text}");
    assert!(!b.read.is_empty());

    // The same call once its window let the per-sample times go (the
    // budget, or a day unread): no numbers, and it says why.
    let mut shed = e.profiles.clone();
    for p in &mut shed {
        assert!(p.shed_timelines());
    }
    let cx = CallContext {
        profiles: &shed,
        ..cx
    };
    let text = CallBuilt::new(chain, &cx).text();
    println!("--- shed ---\n{text}");
    assert!(text.contains(profile::SHED), "{text}");
    assert!(!text.contains("samples in the call"));
}
