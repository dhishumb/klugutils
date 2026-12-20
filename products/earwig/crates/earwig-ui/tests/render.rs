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
    ListenerPicker, ProfileTab, SessionView, Tab, connections_table, flow_details, flows_table,
    logs_table,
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

/// Frames with the pointer at `pos` (hover tooltips, hit testing).
fn frames_at(ctx: &egui::Context, n: usize, pos: egui::Pos2, mut f: impl FnMut(&mut egui::Ui)) {
    for _ in 0..n {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events: vec![egui::Event::PointerMoved(pos)],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| f(ui));
        });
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
        access: None,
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
        ..HttpMessage::default()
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
        ..Flow::default()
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
#[cfg(any(target_os = "macos", target_os = "linux"))]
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

const FIX: &str = "../earwig-core/tests/fixtures/profile";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/{FIX}/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// A finished session with a real profile, heap series, leaks and
/// allocation sites, as an export reopened.
fn profiled_session() -> Session {
    use earwig_core::profile::{heap, node, sample};
    let mut native =
        sample::profile_from_sample(&fixture("sample_rust.txt"), 81189, 1000, 10, 2000).unwrap();
    native.id = 1;
    let cpu: serde_json::Value = serde_json::from_str(&fixture("node_cpuprofile.json")).unwrap();
    let mut js = node::profile_from_cpuprofile(&cpu, 81189, 20).unwrap();
    js.id = 2;
    let heap_report = heap::parse_heap(&fixture("heap_msl.txt"));
    let vmmap = heap::parse_vmmap(&fixture("vmmap_summary.txt"));
    let snaps = (0..20u64)
        .map(|i| {
            let mut h =
                heap::snapshot_from_reports(81189, 1000 * i, Some(&heap_report), Some(&vmmap));
            h.malloc_bytes = h.malloc_bytes.map(|b| b + i * 1_000_000);
            h.id = 10 + i;
            h
        })
        .collect();
    Session::open_export(earwig_core::SessionExport {
        format: earwig_core::EXPORT_FORMAT.into(),
        schema: earwig_core::SCHEMA_VERSION,
        exported_ms: 1,
        info: earwig_core::SessionInfo {
            session: "s".into(),
            process: earwig_core::ProcessInfo {
                pid: 81189,
                name: "profile_target".into(),
                command: "profile_target".into(),
                path: None,
            },
            launched: true,
            capabilities: earwig_core::capabilities(),
            earwig_version: "0.1.0".into(),
        },
        connections: vec![],
        flows: vec![],
        logs: vec![log(1, Level::Info, "hello")],
        notices: vec![],
        profiles: vec![native, js],
        heap: snaps,
        leaks: Some(heap::parse_leaks(&fixture("leaks_msl.txt"), 81189, 30)),
        alloc_sites: Some(
            heap::alloc_sites_from_malloc_history(
                &fixture("malloc_history_calltree.txt"),
                81189,
                31,
            )
            .unwrap(),
        ),
        exit: None,
        proxy: None,
        overview: None,
        tap: None,
        in_process: None,
        resources: Vec::new(),
    })
}

#[test]
fn profile_tab_draws_every_view_with_real_data() {
    let ctx = egui::Context::default();
    let mut view = SessionView::new(profiled_session());
    view.tab = Tab::Profile;
    frames(&ctx, 2, |ui| view.show(ui));
    assert_eq!(view.profile().profile_count(), 2);
    assert_eq!(view.profile().heap_count(), 20);
    // The latest window (the Node one) is shown.
    assert_eq!(
        view.profile().current().unwrap().source,
        earwig_core::ProfileSource::NodeInspector
    );
    assert!(!view.is_running());
    for tab in [
        ProfileTab::Functions,
        ProfileTab::Modules,
        ProfileTab::CallTree,
        ProfileTab::Flame,
        ProfileTab::Heap,
    ] {
        view.profile_mut().tab = tab;
        frames(&ctx, 2, |ui| view.show(ui));
        // Hover over the body: flame boxes, chart and rows draw tooltips.
        for y in [200.0, 260.0, 320.0] {
            frames_at(&ctx, 1, egui::pos2(300.0, y), |ui| view.show(ui));
        }
    }
    // Export from the view and reopen.
    let path = std::env::temp_dir().join(format!("earwig-ui-export-{}.json", std::process::id()));
    view.export_to(path.to_str().unwrap()).unwrap();
    let again = Session::load(&path).unwrap();
    assert_eq!(again.profiles().len(), 2);
    assert_eq!(again.heap_snapshots().len(), 20);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn flame_graph_handles_empty_and_deep_trees() {
    use earwig_core::CallNode;
    let ctx = egui::Context::default();
    let mut flame = earwig_ui::FlameGraph::default();
    let empty = CallNode::leaf("", "all threads", 0);
    frames(&ctx, 1, |ui| flame.show(ui, &empty, 1));
    // 300 levels deep, plus a wide fan-out of tiny children.
    let mut deep = CallNode::leaf("app", "leaf", 10);
    for i in 0..300 {
        let mut parent = CallNode::leaf("app", &format!("f{i}"), 10);
        parent.self_samples = 0;
        parent.children = vec![deep];
        deep = parent;
    }
    let mut root = CallNode::leaf("", "all threads", 10_010);
    root.self_samples = 0;
    root.children = (0..10_000)
        .map(|i| CallNode::leaf("lib", &format!("tiny{i}"), 1))
        .collect();
    root.children.insert(0, deep);
    frames(&ctx, 2, |ui| flame.show(ui, &root, 2));
    flame.hide_waiting = true;
    frames_at(&ctx, 2, egui::pos2(10.0, 40.0), |ui| {
        flame.show(ui, &root, 2)
    });
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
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

fn grpc_flow(id: u64) -> Flow {
    use earwig_core::{GrpcCall, GrpcMessage, ProtoField, WireType};
    let msg = GrpcMessage {
        index: 0,
        ts_ms: now_ms(),
        length: 8,
        compressed: false,
        fields: vec![ProtoField {
            number: 1,
            wire: WireType::Len,
            value: "\"ping\"".into(),
            fields: vec![],
        }],
        note: None,
        hex: Some("0a 04 70 69 6e 67".into()),
    };
    Flow {
        id,
        ts_ms: now_ms() - 5,
        end_ms: Some(now_ms()),
        protocol: Protocol::Tcp,
        local: "127.0.0.1:50100".parse().unwrap(),
        remote: "54.239.0.1:443".parse().unwrap(),
        direction: Direction::Outbound,
        kind: FlowKind::Grpc,
        stream_id: Some(3),
        proxied: true,
        decrypted: true,
        host: Some("api.example.com".into()),
        http: Some(HttpMessage {
            is_request: true,
            method: Some("POST".into()),
            path: Some("/demo.Echo/Ping".into()),
            version: "HTTP/2".into(),
            headers: vec![("authorization".into(), "Bearer [redacted, 12 chars]".into())],
            redacted: true,
            complete: true,
            ..HttpMessage::default()
        }),
        response: Some(HttpMessage {
            status: Some(200),
            version: "HTTP/2".into(),
            trailers: vec![("grpc-status".into(), "5".into())],
            complete: true,
            ..HttpMessage::default()
        }),
        grpc: Some(GrpcCall {
            service: "demo.Echo".into(),
            method: "Ping".into(),
            status: Some(5),
            message: Some("no such echo".into()),
            request_count: 1,
            response_count: 1,
            request_bytes: 8,
            response_bytes: 8,
            requests: vec![msg.clone()],
            responses: vec![msg],
            ..GrpcCall::default()
        }),
        ..Flow::default()
    }
}

#[test]
fn traffic_details_show_http2_grpc_and_decryption() {
    let g = grpc_flow(1);
    let d = flow_details(&g);
    for want in [
        "HTTP/2 stream 3",
        "decrypted by earwig's HTTPS proxy",
        "POST /demo.Echo/Ping HTTP/2",
        "Bearer [redacted, 12 chars]",
        "credentials redacted",
        "trailers:",
        "grpc-status: 5",
        "gRPC demo.Echo/Ping",
        "5 NOT_FOUND",
        "no such echo",
        "schema-less protobuf",
        "\"ping\"",
    ] {
        assert!(d.contains(want), "missing {want:?} in\n{d}");
    }
    // An HTTP/2 stream joined mid-stream, and an encrypted TLS flow.
    let mut h2 = http_flow(2, 200);
    h2.kind = FlowKind::Http2;
    h2.stream_id = Some(5);
    if let Some(r) = h2.http.as_mut() {
        r.undecoded_headers = 2;
    }
    let d = flow_details(&h2);
    assert!(d.contains("2 header field(s) not decodable"), "{d}");
    let tls = Flow {
        id: 3,
        kind: FlowKind::Tls,
        sni: Some("example.com".into()),
        ..Flow::default()
    };
    assert!(flow_details(&tls).contains("contents encrypted"));
    // Rows: kind cells carry the lock markers, gRPC its status.
    use earwig_core::Tabular;
    assert!(g.cell(FlowColumn::Kind, now_ms()).contains('\u{1F513}'));
    assert!(tls.cell(FlowColumn::Kind, now_ms()).contains('\u{1F512}'));
    assert_eq!(g.cell(FlowColumn::Status, now_ms()), "NOT_FOUND");
    assert_eq!(g.cell(FlowColumn::Request, now_ms()), "gRPC demo.Echo/Ping");
    assert_eq!(h2.cell(FlowColumn::Request, now_ms()), "GET /items/2");

    // Drawn in a table and in a session's Traffic tab.
    let ctx = egui::Context::default();
    let mut t = flows_table();
    for i in 0..50 {
        t.push(grpc_flow(100 + i));
    }
    t.push(h2);
    t.push(tls);
    frames(&ctx, 3, |ui| t.show(ui, "traffic"));
    t.query_mut().set_filter(FlowColumn::Request, "demo.echo");
    frames(&ctx, 2, |ui| t.show(ui, "traffic"));
    assert_eq!(t.visible().len(), 50);

    let s = Session::open_export(earwig_core::SessionExport {
        format: earwig_core::EXPORT_FORMAT.into(),
        schema: earwig_core::SCHEMA_VERSION,
        exported_ms: 1,
        info: earwig_core::SessionInfo {
            session: "s".into(),
            process: earwig_core::ProcessInfo {
                pid: 1,
                name: "app".into(),
                command: "app".into(),
                path: None,
            },
            launched: true,
            capabilities: earwig_core::capabilities(),
            earwig_version: "0.1.0".into(),
        },
        connections: vec![],
        flows: vec![grpc_flow(1)],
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
        in_process: None,
        resources: Vec::new(),
    });
    let mut view = SessionView::new(s);
    view.tab = Tab::Traffic;
    frames(&ctx, 3, |ui| view.show(ui));
}

#[test]
fn proxy_line_and_picker_option() {
    let mut p = earwig_core::ProxyStatus::default();
    p.running = true;
    p.address = Some("127.0.0.1:18080".into());
    p.decrypted = 3;
    p.rejected_hosts = vec!["pinned.example.com".into()];
    let line = earwig_ui::proxy_line(&p);
    assert!(line.contains("127.0.0.1:18080") && line.contains("3 decrypted"));
    assert!(line.contains("refused by pinned.example.com"));
    p.running = false;
    assert!(earwig_ui::proxy_line(&p).contains("stopped"));
    let ctx = egui::Context::default();
    let mut picker = ListenerPicker::new(&ctx, Duration::from_secs(60));
    assert!(!picker.decrypt_https(), "off by default");
    picker.set_decrypt_https(true);
    frames(&ctx, 2, |ui| {
        picker.show(ui);
    });
    assert!(picker.decrypt_https());
}

/// Frames at a given window width.
fn frames_w(ctx: &egui::Context, w: f32, n: usize, mut f: impl FnMut(&mut egui::Ui)) {
    for _ in 0..n {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w, 600.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| f(ui));
        });
        out.textures_delta.clear();
    }
}

#[test]
fn narrow_tables_hide_low_priority_columns_and_keep_the_essentials() {
    let ctx = egui::Context::default();
    let mut t = flows_table();
    for i in 0..300u64 {
        t.push(http_flow(i, 200));
    }
    frames_w(&ctx, 2400.0, 3, |ui| t.show(ui, "traffic"));
    assert!(t.auto_hidden().is_empty(), "{:?}", t.auto_hidden());
    frames_w(&ctx, 640.0, 3, |ui| t.show(ui, "traffic"));
    let hidden = t.auto_hidden().to_vec();
    // The byte counts give way first; Request and Status never do.
    assert!(hidden.contains(&FlowColumn::BytesIn), "{hidden:?}");
    assert!(
        !hidden.contains(&FlowColumn::Request) && !hidden.contains(&FlowColumn::Status),
        "{hidden:?}"
    );
    assert!(t.pinned_scrollbar().is_none(), "fits: no sideways scroll");
    // Turning every hidden column back on: more than fits, so the table
    // scrolls sideways and the vertical bar is drawn at the visible edge.
    // (Showing one hides the next in line, as the Columns menu does.)
    t.set_column_shown(hidden[0], true);
    frames_w(&ctx, 640.0, 2, |ui| t.show(ui, "traffic"));
    assert!(!t.auto_hidden().contains(&hidden[0]));
    for c in <Flow as earwig_core::Tabular>::columns() {
        t.set_column_shown(*c, true);
    }
    frames_w(&ctx, 640.0, 3, |ui| t.show(ui, "traffic"));
    assert!(t.auto_hidden().is_empty());
    let bar = t.pinned_scrollbar().expect("a pinned scroll bar");
    assert!(bar.right() <= 640.0 && bar.right() > 600.0, "{bar:?}");
    // Hidden by the user: stays hidden at any width.
    t.set_column_shown(FlowColumn::Kind, false);
    frames_w(&ctx, 2400.0, 2, |ui| t.show(ui, "traffic"));
    assert!(t.auto_hidden().is_empty());
}

#[test]
fn selecting_a_row_stops_follow_and_recorded_tables_do_not_follow() {
    let ctx = egui::Context::default();
    let mut t = logs_table();
    for i in 0..100 {
        t.push(log(i, Level::Info, &format!("line {i}")));
    }
    frames(&ctx, 2, |ui| t.show(ui, "logs"));
    assert!(t.is_following());
    t.select(Some(40));
    assert!(!t.is_following(), "a selected row stays in view");
    frames(&ctx, 2, |ui| t.show(ui, "logs"));
    t.select(None);
    assert!(t.is_following(), "deselecting resumes Follow");
    // Paused, then the recording ends: nothing waits, nothing follows.
    t.set_paused(true);
    t.push(log(500, Level::Warn, "late"));
    t.set_recorded(true);
    assert!(!t.is_paused() && !t.is_following());
    assert_eq!(t.len(), 101);
}

#[test]
fn the_summary_column_reads_request_bodies() {
    let ctx = egui::Context::default();
    let mut t = flows_table();
    for (i, body) in [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        r#"{"utterance":"what is 2 + 3","context":true}"#,
    ]
    .iter()
    .enumerate()
    {
        let mut f = http_flow(i as u64, 200);
        f.http.as_mut().unwrap().body_preview = Some(body.to_string());
        // The session fills it in; a table fed directly needs it set.
        f.body_summary = earwig_core::summary::body_summary(&f);
        t.push(f);
    }
    t.query_mut().search = "tools/list".into();
    frames(&ctx, 2, |ui| t.show(ui, "traffic"));
    assert_eq!(t.visible().len(), 1);
    t.query_mut().search.clear();
    t.query_mut().toggle_sort(FlowColumn::Summary);
    let order: Vec<_> = t.visible().iter().map(|f| f.id).collect();
    assert_eq!(order, vec![0, 1]);
}
