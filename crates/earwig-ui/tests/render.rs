//! Headless smoke tests: draw the widgets for a few frames with real data
//! and make sure nothing panics (index, borrow or layout bugs).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use earwig_core::{
    ConnColumn, ConnState, Connection, Direction, Level, LineFormat, LogColumn, LogRecord,
    LogSource, Protocol, Session, SessionOptions, now_ms, services,
};
use earwig_ui::{ListenerPicker, SessionView, Tab, connections_table, logs_table};

fn frames(ctx: &egui::Context, n: usize, mut f: impl FnMut(&mut egui::Ui)) {
    for _ in 0..n {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| f(ui));
        });
        // No renderer here: drop the font texture uploads on purpose.
        out.textures_delta.clear();
    }
}

fn log(id: u64, level: Level, msg: &str) -> LogRecord {
    LogRecord {
        id,
        pid: 1,
        ts_ms: now_ms(),
        level,
        source: LogSource::Stdout,
        target: Some("app::db".into()),
        message: msg.into(),
        fields: BTreeMap::new(),
        format: LineFormat::Text,
        raw: msg.into(),
    }
}

#[test]
fn tables_draw_with_rows_sorting_filtering_and_pause() {
    let ctx = egui::Context::default();
    let mut logs = logs_table();
    for i in 0..500 {
        let level = [Level::Info, Level::Warn, Level::Error, Level::Unknown][i % 4];
        logs.push(log(i as u64, level, &format!("message {i}")));
    }
    frames(&ctx, 3, |ui| logs.show(ui, "logs"));
    logs.query_mut().toggle_sort(LogColumn::Level);
    logs.query_mut().set_filter(LogColumn::Message, "message 1");
    frames(&ctx, 2, |ui| logs.show(ui, "logs"));
    let shown = logs.visible();
    assert!(shown.iter().all(|l| l.message.contains("message 1")));
    assert!(shown.windows(2).all(|w| w[0].level <= w[1].level));

    logs.set_paused(true);
    logs.push(log(10_000, Level::Fatal, "while paused"));
    assert_eq!(logs.len(), 500);
    frames(&ctx, 1, |ui| logs.show(ui, "logs"));
    logs.set_paused(false);
    assert_eq!(logs.len(), 501);
    logs.clear();
    frames(&ctx, 1, |ui| logs.show(ui, "logs"));
    assert!(logs.is_empty());

    let mut conns = connections_table();
    for i in 0..50u64 {
        conns.push(Connection {
            id: i,
            pid: 1,
            process: "app".into(),
            protocol: Protocol::Tcp,
            local: "10.0.0.2:50000".parse().unwrap(),
            remote: format!("52.216.0.{i}:443").parse().unwrap(),
            host: Some("s3.us-east-1.amazonaws.com".into()),
            service: services::classify(Some("s3.us-east-1.amazonaws.com"), 443, Protocol::Tcp),
            state: if i % 3 == 0 {
                ConnState::Closed
            } else {
                ConnState::Established
            },
            direction: Direction::Outbound,
            bytes_in: Some(i * 1000),
            bytes_out: None,
            first_seen_ms: now_ms() - i * 1000,
            last_seen_ms: now_ms(),
            closed_ms: None,
        });
    }
    conns.query_mut().toggle_sort(ConnColumn::BytesIn);
    conns.query_mut().toggle_sort(ConnColumn::BytesIn);
    frames(&ctx, 3, |ui| conns.show(ui, "conns"));
    assert_eq!(conns.visible()[0].id, 49);
}

#[test]
#[cfg(target_os = "macos")]
fn session_view_draws_every_tab_for_a_launched_process() {
    let opts = SessionOptions {
        connections: false,
        ..Default::default()
    };
    let s = Session::launch_with(
        &["/bin/sh", "-c", "echo 'INFO hello'; echo 'ERROR oops' >&2"],
        opts,
    )
    .unwrap();
    let ctx = egui::Context::default();
    let mut view = SessionView::new(s);
    let deadline = Instant::now() + Duration::from_secs(10);
    while view.is_running() && Instant::now() < deadline {
        frames(&ctx, 1, |ui| view.show(ui));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!view.is_running(), "process should have exited");
    for tab in [Tab::Traffic, Tab::Connections, Tab::Logs, Tab::Profile] {
        view.tab = tab;
        frames(&ctx, 2, |ui| view.show(ui));
    }
    assert_eq!(view.session().log_count(), 2);
}

#[test]
#[cfg(target_os = "macos")]
fn listener_picker_lists_own_listener() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let ctx = egui::Context::default();
    let mut picker = ListenerPicker::new(&ctx, Duration::from_millis(200));
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !picker.listeners().iter().any(|x| x.port == port) {
        frames(&ctx, 1, |ui| {
            let _ = picker.show(ui);
        });
        std::thread::sleep(Duration::from_millis(50));
    }
    let me = picker
        .listeners()
        .iter()
        .find(|x| x.port == port)
        .expect("own listener shown");
    assert_eq!(me.pid, std::process::id());
}
