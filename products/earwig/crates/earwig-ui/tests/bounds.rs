//! The window's tables of a long-running proxy let go of rows nobody has
//! updated for a day; a session on a process keeps its rows (within the
//! tables' caps). Headless: no window.

use earwig_core::{Event, Flow, FlowKind, Session, SessionExport};
use earwig_ui::SessionView;

fn export(pid: u32) -> SessionExport {
    SessionExport {
        format: earwig_core::EXPORT_FORMAT.into(),
        schema: earwig_core::SCHEMA_VERSION,
        exported_ms: 1,
        info: earwig_core::SessionInfo {
            session: "bounds".into(),
            process: earwig_core::ProcessInfo {
                pid,
                name: "proxy".into(),
                command: "earwig proxy".into(),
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

fn flow(id: u64, ts_ms: u64) -> Event {
    Event::Flow(Box::new(Flow {
        id,
        ts_ms,
        end_ms: Some(ts_ms + 1),
        kind: FlowKind::Tcp,
        ..Flow::default()
    }))
}

fn rows_after_a_day(pid: u32) -> usize {
    let mut view = SessionView::new(Session::open_demo(export(pid)));
    let now = earwig_core::now_ms();
    let s = view.session();
    s.demo_emit(flow(1, now - 2 * earwig_core::aging::UNUSED_MS));
    s.demo_emit(flow(2, now - earwig_core::aging::UNUSED_MS / 2));
    s.demo_emit(flow(3, now));
    for _ in 0..5 {
        view.pump();
    }
    view.expire_unused(now);
    view.traffic_table().len()
}

#[test]
fn a_proxys_window_lets_go_of_rows_untouched_for_a_day() {
    assert_eq!(rows_after_a_day(0), 2);
}

#[test]
fn a_process_session_keeps_its_rows() {
    assert_eq!(rows_after_a_day(4242), 3);
}
