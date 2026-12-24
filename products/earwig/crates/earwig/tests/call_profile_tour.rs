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
//! `tests/fixtures/call-profile-node.json` is the same API calling a Node
//! service instead, its inspector open (`earwig run --node-inspect`):
//! recorded by `one_calls_profile_across_python_and_node`
//! (`EARWIG_CALL_PROFILE_NODE_EXPORT`) and trimmed by
//! `record_node_call_profile_session`.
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

/// The Python API calling a Node service.
const NODE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/call-profile-node.json"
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
    trim_recording("EARWIG_CALL_PROFILE_EXPORT", FIXTURE);
}

/// The same for the Python and Node recording.
#[test]
#[ignore = "trims a fresh recording into the fixture"]
fn record_node_call_profile_session() {
    trim_recording("EARWIG_CALL_PROFILE_NODE_EXPORT", NODE_FIXTURE);
}

fn trim_recording(var: &str, to: &str) {
    let from = std::env::var_os(var).unwrap_or_else(|| panic!("{var}"));
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&from).unwrap()).unwrap();
    let base = |p: &serde_json::Value| -> serde_json::Value {
        p.as_str()
            .map(|s| s.rsplit('/').next().unwrap_or(s).into())
            .unwrap_or(serde_json::Value::Null)
    };
    // A command line by its words' last parts: `node service.js`.
    let words = |p: &serde_json::Value| -> serde_json::Value {
        p.as_str()
            .map(|s| {
                s.split_whitespace()
                    .map(|w| w.rsplit('/').next().unwrap_or(w))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into()
            })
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
                "command": words(&c["command"]), "executable": base(&c["executable"]),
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
    std::fs::write(to, text).unwrap();
    println!("recorded {to}");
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
    let chain = open(&mut h, |f| {
        path_of(f).starts_with("/chain") && f.pid == Some(api)
    });
    // The pane opens on Summary: the API's slowest functions, by name.
    for want in [
        "GET /chain?token=[redacted, 8 chars]",
        profile::NOT_RUNNING,
        "served this call",
        "Slowest in your code",
        "api_crunch_for_earwig",
        // Why the node has no samples, in one sentence (the rest on hover).
        "Node's inspector is not open in this process, so its JavaScript cannot be sampled. \u{2026}",
    ] {
        assert!(has(&h, want), "{want}");
    }
    // What earwig sees of the processes not sampled is on their titles'
    // hover, not a wall of text: that recording's node ran without its
    // inspector, in a program earwig started (`earwig run`).
    assert!(!has(&h, profile::NODE_STARTED_NO_INSPECTOR));
    let built = sv(&mut h).call_pane(&chain);
    let cans: Vec<&str> = built.blocks.iter().map(|b| b.can.as_str()).collect();
    assert!(
        cans.iter()
            .any(|c| c.contains(profile::NODE_STARTED_NO_INSPECTOR)),
        "{cans:?}"
    );
    assert!(
        cans.iter().any(|c| c.contains(profile::NATIVE_CAN)),
        "{cans:?}"
    );
    assert!(!has(&h, SECRET));
    // No button to profile a recording, nor to restart one.
    assert!(!has(&h, "Profile the next calls"));
    assert!(!has(&h, "Restart under earwig"));
    shot(&mut h, "call-profile-01-api-call");

    // The Call path sub-tab, by a click: the functions show (and it stays
    // chosen for the next call: remembered).
    h.get_all_by_label("Call path").next().unwrap().click();
    settle(&mut h);
    assert_eq!(sv(&mut h).call_tab(), profile::CallTab::Path);
    assert!(has(&h, "api_crunch_for_earwig"));
    assert!(has(&h, "service_crunch_for_earwig"));

    // The same call, the API's flame graph open.
    // The flame graph, as a click on its heading (below the harness's
    // fold, where a click does not land).
    sv(&mut h).choose_call_tab(profile::CallTab::Flame);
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
    assert_ne!(f.pid, Some(api));
    // The flame graph stays chosen from the call before (remembered).
    assert_eq!(sv(&mut h).call_tab(), profile::CallTab::Flame);
    shot(&mut h, "call-profile-03-service-call-flame");
    // Its Summary names the busy function (the flame graph paints names).
    sv(&mut h).choose_call_tab(profile::CallTab::Summary);
    settle(&mut h);
    assert!(has(&h, "service_crunch_for_earwig"));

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
    /// earwig started the program.
    launched: bool,
    asked: Option<CallAsk>,
    view: profile::CallView,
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
            launched: self.launched,
            now_ms: earwig_core::now_ms(),
            resources: None,
            outbound: Vec::new(),
            own_packages: &[],
            called_from: None,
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
                        launched: p.launched,
                        now_ms: earwig_core::now_ms(),
                        resources: None,
                        outbound: Vec::new(),
                        own_packages: &[],
                        called_from: None,
                    };
                    if let Some(a) = profile::show(ui, &mut p.built, &cx, &mut p.view) {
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
        false,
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
        launched: false,
        asked: None,
        view: profile::CallView::default(),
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
        inspector: false,
    };
    let node = AppProcess {
        pid: 502,
        name: "node".into(),
        runtime: RuntimeKind::Node,
        agent: false,
        launcher: false,
        inspector: false,
    };
    let sh = AppProcess {
        pid: 500,
        name: "sh".into(),
        runtime: RuntimeKind::Unknown,
        agent: false,
        launcher: true,
        inspector: false,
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
        launched: false,
        asked: None,
        view: profile::CallView::default(),
    };
    p.built = CallBuilt::new(&g, &p.cx());
    let text = p.built.text();
    println!("--- no timed profiler ---\n{text}");
    assert!(text.contains(profile::NO_TIMED_PROFILER));
    assert!(text.contains(profile::NATIVE_CAN));
    assert!(text.contains(profile::NODE_NO_INSPECTOR));
    assert!(!text.contains(profile::NODE_CAN));
    assert!(text.contains("Not shown: sh (pid 500)"));
    // The served process first.
    assert!(p.built.blocks[0].served && p.built.blocks[0].pid == 501);
    let mut h = pane(p);
    assert!(!has(&h, "Profile the next calls"));
    shot(&mut h, "call-profile-05-no-timed-profiler");
    // Attached (earwig did not start it): why, and the restart that
    // makes it work, as a button (the Node needs its inspector).
    assert!(text.contains("earwig did not start this program"), "{text}");
    assert!(text.contains(":restart inspect"), "{text}");
    h.get_by_label("Restart under earwig with Node's inspector")
        .click();
    settle(&mut h);
    assert_eq!(h.state().asked, Some(CallAsk::Restart { inspect: true }));

    // The same program started by earwig: no restart offered (`:restart`
    // refuses one), and the command that would work instead.
    let mut p = Pane {
        built: CallBuilt::new(&g, &empty_cx()),
        profiles: Vec::new(),
        processes: h.state().processes.clone(),
        sampling: false,
        live: true,
        timed: false,
        launched: true,
        asked: None,
        view: profile::CallView::default(),
    };
    p.built = CallBuilt::new(&g, &p.cx());
    let text = p.built.text();
    println!("--- no timed profiler, started by earwig ---\n{text}");
    assert!(text.contains(profile::NODE_STARTED_NO_INSPECTOR), "{text}");
    assert!(text.contains("earwig run --node-inspect"), "{text}");
    assert!(!text.contains("did not start"), "{text}");
    let h = pane(p);
    assert!(!has(&h, "Restart under earwig"));
}

fn empty_cx() -> CallContext<'static> {
    CallContext {
        profiles: &[],
        heap: &[],
        processes: Vec::new(),
        sampling: false,
        live: false,
        timed: false,
        launched: false,
        now_ms: 0,
        resources: None,
        outbound: Vec::new(),
        own_packages: &[],
        called_from: None,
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
        launched: false,
        now_ms: earwig_core::now_ms(),
        resources: None,
        outbound: Vec::new(),
        own_packages: &[],
        called_from: None,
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

// ------------------------------------------------- Python calling Node

fn node_session() -> SessionExport {
    serde_json::from_str(&std::fs::read_to_string(NODE_FIXTURE).expect("the Node fixture")).unwrap()
}

/// The `/chain` call with both the API's and the service's work by name
/// (V8 names the handler only in some windows: see `earwig-core`'s
/// `one_calls_profile_in_a_node_app`).
fn named_chain(e: &SessionExport, cx: &CallContext<'_>) -> Flow {
    let api = e.info.process.pid;
    e.flows
        .iter()
        .filter(|f| path_of(f).starts_with("/chain") && f.pid == Some(api))
        .find(|f| {
            let t = CallBuilt::new(f, cx).text();
            t.contains("node_crunch_for_earwig") && t.contains("api_crunch_for_earwig")
        })
        .cloned()
        .expect("a call with the handler named")
}

fn recorded_cx<'a>(
    e: &'a SessionExport,
    profiles: &'a [earwig_core::ProfileSample],
) -> CallContext<'a> {
    CallContext {
        profiles,
        heap: &[],
        processes: overview_processes(e),
        sampling: false,
        live: false,
        timed: true,
        launched: false,
        now_ms: earwig_core::now_ms(),
        resources: None,
        outbound: Vec::new(),
        own_packages: &[],
        called_from: None,
    }
}

/// A call through a Python API to a Node service, both profiled: one
/// block each on the call's time axis, Node's from its inspector.
#[test]
fn the_profile_pane_of_a_python_and_node_call_pictured() {
    let e = node_session();
    let api = e.info.process.pid;
    let chain = named_chain(&e, &recorded_cx(&e, &e.profiles));
    let b = CallBuilt::new(&chain, &recorded_cx(&e, &e.profiles));
    let text = b.text();
    println!("--- Python calling Node ---\n{text}");
    assert!(!text.contains(SECRET));
    // The API first (it served the call), then the Node service, both
    // with samples.
    assert!(b.blocks[0].pid == api && b.blocks[0].served);
    let node = b
        .blocks
        .iter()
        .find(|b| b.title.contains("· Node"))
        .expect("a Node block");
    let js = node.slice.as_ref().expect("Node's samples in the call");
    assert!(js.clock_error_us > 0 && js.clock_error_us <= 10_000);
    // Its tooltip: what the runtime's profiler sees, then busy / waiting.
    assert!(node.can.starts_with(profile::NODE_CAN), "{}", node.can);
    assert!(node.can.contains(profile::NODE_BUSY), "{}", node.can);
    assert!(
        text.contains("Times placed on earwig's clock to within ±"),
        "{text}"
    );
    assert!(text.contains("service.js:"), "{text}");

    let mut h = harness(e);
    open(&mut h, |f| f.id == chain.id);
    // Summary: each process's slowest functions under its title, and the
    // clock Node's times were placed on.
    for want in [
        "api_crunch_for_earwig",
        "node_crunch_for_earwig",
        "Times placed on earwig's clock to within ±",
    ] {
        assert!(has(&h, want), "{want}");
    }
    shot(&mut h, "call-profile-05b-python-and-node-summary");
    // The Call path sub-tab (one click shows it for every block); what
    // each profiler sees is the blocks' tooltip.
    h.get_all_by_label("Call path").next().unwrap().click();
    settle(&mut h);
    for want in ["api_crunch_for_earwig", "node_crunch_for_earwig"] {
        assert!(has(&h, want), "{want}");
    }
    assert!(!has(&h, SECRET));
    shot(&mut h, "call-profile-06-python-and-node");

    // Node's flame graph (the second block's).
    // The flame graph, as a click on its heading (below the harness's
    // fold, where a click does not land).
    sv(&mut h).choose_call_tab(profile::CallTab::Flame);
    settle(&mut h);
    shot(&mut h, "call-profile-07-python-and-node-flame");

    // The service's side of the call: Node served it.
    let f = open(&mut h, |f| {
        path_of(f) == "/work"
            && f.pid != Some(api)
            && f.direction == earwig_core::model::Direction::Inbound
            && f.ts_ms >= chain.ts_ms
    });
    assert_ne!(f.pid, Some(api));
    assert!(has(&h, "served this call"));
    // Still chosen (remembered across rows).
    assert_eq!(sv(&mut h).call_tab(), profile::CallTab::Flame);
    shot(&mut h, "call-profile-08-node-call-flame");
    sv(&mut h).choose_call_tab(profile::CallTab::Summary);
    settle(&mut h);
    assert!(has(&h, "node_crunch_for_earwig"));
}

/// Node blocks that cannot show samples say why: the inspector closed,
/// open but profiling off, or a window whose clock could not be matched.
#[test]
fn node_blocks_say_why_they_have_no_samples() {
    let e = node_session();
    let chain = named_chain(&e, &recorded_cx(&e, &e.profiles));
    let node_pid = e
        .profiles
        .iter()
        .find(|p| p.source == earwig_core::ProfileSource::NodeInspector)
        .unwrap()
        .pid;

    // A window that overlapped the call but whose clock was not matched.
    let why = "Node's inspector answered slowly (its clock could be matched to earwig's only \
               to within ±20 ms), so this window's JavaScript samples are not placed on calls \
               (the Whole program tab has its totals)";
    let mut unplaced = e.profiles.clone();
    for p in &mut unplaced {
        if p.pid == node_pid {
            p.timelines.clear();
            p.untimed_reason = Some(why.into());
        }
    }
    let b = CallBuilt::new(&chain, &recorded_cx(&e, &unplaced));
    let text = b.text();
    println!("--- unplaced ---\n{text}");
    let node = b.blocks.iter().find(|b| b.pid == node_pid).unwrap();
    assert!(node.slice.is_none());
    assert_eq!(node.can, profile::NODE_CAN);
    assert!(
        text.contains(&format!("overlapped this call, but {why}.")),
        "{text}"
    );
    // Its own reason, not "no window covered this call".
    assert!(!text.contains(profile::NOT_SAMPLED_GAP), "{text}");
    let mut h = pane(Pane {
        built: b,
        profiles: unplaced,
        processes: overview_processes(&e),
        sampling: false,
        live: false,
        timed: true,
        launched: false,
        asked: None,
        view: profile::CallView::default(),
    });
    assert!(has(&h, "are not placed on calls"));
    shot(&mut h, "call-profile-09-node-window-not-placed");

    // Live, the inspector open, profiling off: what it would show, and
    // the button.
    let node = AppProcess {
        pid: 502,
        name: "node".into(),
        runtime: RuntimeKind::Node,
        agent: false,
        launcher: false,
        inspector: true,
    };
    let mut g = chain.clone();
    g.pid = Some(502);
    let mut p = Pane {
        built: CallBuilt::new(&g, &empty_cx()),
        profiles: Vec::new(),
        processes: vec![node.clone()],
        sampling: false,
        live: true,
        timed: true,
        launched: false,
        asked: None,
        view: profile::CallView::default(),
    };
    p.built = CallBuilt::new(&g, &p.cx());
    let text = p.built.text();
    println!("--- inspector open, profiling off ---\n{text}");
    assert!(text.contains(profile::NODE_CAN));
    assert!(text.contains(profile::NOT_SAMPLED_OFF));
    let mut h = pane(p);
    assert!(has(&h, "Profile the next calls"));
    // Reported 2026-12-21 (a grey wall of text): profiling off, the state
    // line and its button say it all. What Node's inspector shows is on
    // hover, and there are no sub-tabs with nothing in them.
    assert!(has(&h, profile::SAMPLING_OFF));
    assert!(!has(&h, profile::NODE_CAN));
    assert!(!has(&h, profile::NOT_SAMPLED_OFF));
    assert!(!has(&h, "Busiest functions"));
    assert!(!has(&h, "How to read this"));
    shot(&mut h, "call-profile-10-node-profiling-off");

    // The inspector closed: how to open it, and no button (nothing to
    // profile one call at a time).
    let closed = AppProcess {
        inspector: false,
        ..node
    };
    let mut p = Pane {
        built: CallBuilt::new(&g, &empty_cx()),
        profiles: Vec::new(),
        processes: vec![closed],
        sampling: false,
        live: true,
        timed: false,
        launched: false,
        asked: None,
        view: profile::CallView::default(),
    };
    p.built = CallBuilt::new(&g, &p.cx());
    let text = p.built.text();
    println!("--- inspector closed ---\n{text}");
    assert!(text.contains(profile::NODE_NO_INSPECTOR));
    assert!(text.contains(profile::NO_TIMED_PROFILER));
    assert!(!text.contains(profile::NOT_SAMPLED_OFF));
    let mut h = pane(p);
    assert!(!has(&h, "Profile the next calls"));
    assert!(has(&h, "Restart under earwig with Node's inspector"));
    shot(&mut h, "call-profile-11-node-inspector-closed");
}
