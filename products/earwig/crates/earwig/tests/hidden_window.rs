//! A hidden window (minimized, on another Space, the screen locked) still
//! takes in what its sessions send. eframe then runs `App::logic` and not
//! `App::ui`; were sessions read only while drawing, their events would
//! pile up unread for as long as the window stayed hidden. Headless: no
//! window, no thread or process started.

use earwig::app::tour::Shell;
use earwig_core::{Event, Flow, FlowKind, Session, SessionExport};
use earwig_ui::{ListenerPicker, SessionView};

fn export() -> SessionExport {
    SessionExport {
        format: earwig_core::EXPORT_FORMAT.into(),
        schema: earwig_core::SCHEMA_VERSION,
        exported_ms: 1,
        info: earwig_core::SessionInfo {
            session: "hidden".into(),
            process: earwig_core::ProcessInfo {
                pid: 4242,
                name: "server".into(),
                command: "server".into(),
                path: None,
            },
            launched: false,
            capabilities: earwig_core::capabilities(),
            earwig_version: "test".into(),
        },
        connections: vec![],
        flows: vec![],
        logs: vec![],
        notices: vec![],
        profiles: vec![],
        heap: vec![],
        leaks: None,
        alloc_sites: None,
        exit: None,
        proxy: None,
        overview: None,
        tap: None,
        resources: vec![],
        in_process: None,
    }
}

#[test]
fn a_hidden_window_keeps_reading_its_sessions() {
    let mut shell = Shell::new(
        ListenerPicker::with_listeners(vec![]),
        earwig_core::capabilities(),
        vec![
            SessionView::new(Session::open_demo(export())),
            SessionView::new(Session::open_demo(export())),
        ],
        0,
    );
    let n = 500;
    for s in shell.sessions() {
        for id in 1..=n {
            s.session().demo_emit(Event::Flow(Box::new(Flow {
                id,
                ts_ms: id,
                end_ms: Some(id + 1),
                kind: FlowKind::Tcp,
                ..Flow::default()
            })));
        }
    }
    let ctx = egui::Context::default();
    let mut frame = eframe::Frame::_new_kittest();
    // Only `logic`, as eframe calls it while the window is hidden.
    for _ in 0..20 {
        eframe::App::logic(&mut shell, &ctx, &mut frame);
    }
    for (i, s) in shell.sessions().iter().enumerate() {
        assert_eq!(
            s.traffic_table().len(),
            n as usize,
            "session {i} was read while hidden"
        );
    }
}
