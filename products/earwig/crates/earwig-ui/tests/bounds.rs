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

/// A window with per-sample times for pid 7, a second long, from `ts_ms`.
fn timed_window(id: u64, ts_ms: u64, samples: u32) -> earwig_core::ProfileSample {
    let mut p =
        earwig_core::ProfileSample::empty(7, ts_ms, earwig_core::model::ProfileSource::PythonAgent);
    p.id = id;
    p.duration_ms = 1000;
    let mut t = earwig_core::model::SampleTimeline::default();
    t.pid = 7;
    t.start_us = ts_ms * 1000;
    t.span_us = 1_000_000;
    t.interval_us = 5000;
    let mut s = earwig_core::model::TimedStack::default();
    s.thread = "MainThread".into();
    t.stacks = vec![s];
    t.at_us = (0..samples).map(|i| i * 2).collect();
    t.stack = vec![0; samples as usize];
    p.timelines = vec![t];
    p
}

/// Per-sample times (a call's Profile pane) are let go after a day
/// unread, in every live session; a pane reading them keeps them; the
/// windows' totals stay.
#[test]
fn per_sample_times_go_after_a_day_unread_and_stay_while_read() {
    let mut view = SessionView::new(Session::open_demo(export(4242)));
    let now = earwig_core::now_ms();
    let day = earwig_core::aging::UNUSED_MS;
    let s = view.session();
    for (id, ts) in [(1, now - 2 * day), (2, now - 2 * day), (3, now - day / 2)] {
        s.demo_emit(Event::ProfileSample(Box::new(timed_window(id, ts, 100))));
    }
    for _ in 0..5 {
        view.pump();
    }
    assert_eq!(view.profile().profiles().len(), 3);
    // Window 2 was read by a call's pane an hour ago.
    view.profile_mut()
        .mark_timelines_read(&[2], now - 3_600_000);
    view.expire_unused(now);
    let kept: Vec<(u64, bool, bool)> = view
        .profile()
        .profiles()
        .iter()
        .map(|p| (p.id, !p.timelines.is_empty(), p.timelines_shed))
        .collect();
    assert_eq!(kept, [(1, false, true), (2, true, false), (3, true, false)]);
    // A day after that read, it goes too.
    view.expire_unused(now + day);
    assert!(view.profile().profiles()[1].timelines.is_empty());
}

/// The window's copy of per-sample times stays within its byte budget:
/// the oldest windows let theirs go first, and say so.
#[test]
fn per_sample_times_stay_within_their_budget_in_the_window() {
    let mut pv = earwig_ui::ProfileView::new();
    let now = earwig_core::now_ms();
    // About 3.2 MB each (8 bytes a sample): six do not fit in 16 MB.
    for id in 1..=6u64 {
        pv.add_profile(timed_window(id, now + id * 1000, 400_000));
    }
    let bytes: usize = pv.profiles().iter().map(|p| p.timeline_bytes()).sum();
    assert!(
        bytes <= earwig_core::profile::timeline::TIMELINE_BYTES,
        "{bytes}"
    );
    let shed: Vec<u64> = pv
        .profiles()
        .iter()
        .filter(|p| p.timelines_shed)
        .map(|p| p.id)
        .collect();
    assert!(
        !shed.is_empty() && shed.iter().all(|id| *id <= 2),
        "{shed:?}"
    );
    assert!(!pv.profiles().last().unwrap().timelines.is_empty());
}
