//! Headless smoke tests: draw the widgets for a few frames with real data
//! and make sure nothing panics (index, borrow or layout bugs).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use earwig_core::{
    ConnColumn, ConnState, Connection, Direction, Flow, FlowColumn, FlowKind, HttpMessage, Level,
    LineFormat, LogColumn, LogRecord, LogSource, Protocol, Session, SessionOptions, now_ms,
    services,
};
use earwig_ui::{
    ListenerPicker, SessionView, Tab, connections_table, flow_details, flows_table, logs_table,
};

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
            host_source: None,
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

fn http_flow(id: u64, status: u16) -> Flow {
    let msg = |is_request: bool| HttpMessage {
        is_request,
        method: is_request.then(|| "GET".to_string()),
        path: is_request.then(|| format!("/items/{id}")),
        status: (!is_request).then_some(status),
        version: "HTTP/1.1".into(),
        headers: vec![("Host".into(), "localhost:8000".into())],
        body_len: Some(5),
        ts_ms: now_ms(),
        head_bytes: 40,
        chunked: false,
        body_preview: Some("hello".into()),
        body_truncated: false,
        complete: true,
    };
    Flow {
        id,
        connection_id: Some(id),
        ts_ms: now_ms() - id,
        protocol: Protocol::Tcp,
        local: "127.0.0.1:8000".parse().unwrap(),
        remote: "127.0.0.1:61000".parse().unwrap(),
        direction: Direction::Inbound,
        bytes: 90,
        packets: 4,
        sni: None,
        http: Some(msg(true)),
        preview: None,
        kind: FlowKind::Http,
        pid: Some(1),
        host: Some("localhost".into()),
        service: None,
        bytes_in: 45,
        bytes_out: 45 + id,
        end_ms: Some(now_ms()),
        response: Some(msg(false)),
        alpn: vec![],
        note: None,
    }
}

#[test]
fn traffic_table_draws_sorts_and_details_show_http() {
    let ctx = egui::Context::default();
    let mut t = flows_table();
    for i in 0..200u64 {
        t.push(http_flow(i, [200, 404, 500, 302][i as usize % 4]));
    }
    frames(&ctx, 3, |ui| t.show(ui, "traffic"));
    t.query_mut().toggle_sort(FlowColumn::Status);
    t.query_mut().set_filter(FlowColumn::Request, "/items/1");
    frames(&ctx, 2, |ui| t.show(ui, "traffic"));
    let shown = t.visible();
    assert!(!shown.is_empty());
    assert!(shown.windows(2).all(|w| {
        w[0].response.as_ref().unwrap().status <= w[1].response.as_ref().unwrap().status
    }));
    let d = flow_details(&http_flow(3, 404));
    assert!(d.contains("GET /items/3 HTTP/1.1"), "{d}");
    assert!(d.contains("HTTP/1.1 404"), "{d}");
    assert!(d.contains("Host: localhost:8000"));
    assert!(d.contains("hello"));
    // A polled connection as a reduced-mode traffic row.
    let c = Connection {
        id: 9,
        pid: 1,
        process: "app".into(),
        protocol: Protocol::Tcp,
        local: "10.0.0.2:50000".parse().unwrap(),
        remote: "52.216.0.1:443".parse().unwrap(),
        host: None,
        host_source: None,
        service: None,
        state: ConnState::Established,
        direction: Direction::Outbound,
        bytes_in: Some(100),
        bytes_out: Some(20),
        first_seen_ms: now_ms(),
        last_seen_ms: now_ms(),
        closed_ms: None,
    };
    let f = Flow::from_connection(&c);
    assert_eq!(
        (f.kind, f.bytes_in, f.bytes_out),
        (FlowKind::Socket, 100, 20)
    );
    t.push(f);
    frames(&ctx, 1, |ui| t.show(ui, "traffic"));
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
