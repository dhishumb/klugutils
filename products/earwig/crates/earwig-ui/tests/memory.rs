//! What the window's views hold over a long session. The `soak_*` tests
//! are ignored: they print the allocator's bytes in use per stage and are
//! run by hand, alone:
//!
//! ```sh
//! cargo test --release -p earwig-ui --test memory soak_ -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `SOAK_HOURS` (default 24), `SOAK_RPS` (default 5) and `SOAK_LPS`
//! (default 10) set the live stage's load. Everything is headless: egui
//! frames are run without a renderer.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use earwig_core::{
    ConnState, Connection, Direction, Event, Flow, FlowKind, HttpMessage, Level, LineFormat,
    LogRecord, LogSource, Protocol, Session, SessionExport,
};
use earwig_ui::{SessionView, Tab, flows_table, logs_table};

const HOUR_MS: u64 = 3_600_000;

/// The allocator's bytes in use: macOS's malloc zones.
#[cfg(target_os = "macos")]
fn heap_in_use() -> usize {
    #[repr(C)]
    #[derive(Default)]
    struct MallocStats {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut MallocStats);
    }
    let mut m = MallocStats::default();
    // SAFETY: a null zone sums every zone into `m`, which outlives the call.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut m) };
    m.size_in_use
}

/// The allocator's bytes in use: glibc's `mallinfo2` (2.33 and later),
/// small blocks plus mapped ones.
#[cfg(not(target_os = "macos"))]
fn heap_in_use() -> usize {
    // struct mallinfo2: ten size_t, in this order: arena, ordblks,
    // smblks, hblks, hblkhd, usmblks, fsmblks, uordblks, fordblks,
    // keepcost.
    const HBLKHD: usize = 4;
    const UORDBLKS: usize = 7;
    #[repr(C)]
    struct MallInfo2([usize; 10]);
    unsafe extern "C" {
        fn mallinfo2() -> MallInfo2;
    }
    // SAFETY: mallinfo2 takes nothing and returns ten size_t by value.
    let m = unsafe { mallinfo2() }.0;
    m[UORDBLKS] + m[HBLKHD]
}

fn report(stage: &str, what: &str, base: usize) {
    let d = heap_in_use() as i64 - base as i64;
    println!(
        "SOAK {stage:<14} {what:<40} in use {:>9.1} MB",
        d as f64 / 1e6
    );
}

fn env_f(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn json_body(i: u64, n: usize) -> String {
    let mut s = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{i},\"method\":\"items.update\",\"params\":{{\"items\":["
    );
    let mut k = 0;
    while s.len() + 64 < n {
        s.push_str(&format!(
            "{{\"id\":{},\"name\":\"item-{i}-{k}\",\"qty\":{k}}},",
            i * 100 + k
        ));
        k += 1;
    }
    s.push_str("{}]}}");
    s
}

/// An HTTP exchange as the proxy reports it: 1.5 KB of JSON up, 4 KB
/// down.
fn flow(i: u64, ts: u64) -> Flow {
    let req = json_body(i, 1536);
    let resp = json_body(i + 7, 4096);
    Flow {
        id: i,
        ts_ms: ts,
        end_ms: Some(ts + 12),
        kind: FlowKind::Http,
        local: SocketAddr::from(([127, 0, 0, 1], 50_000)),
        remote: SocketAddr::from(([10, 0, 0, 7], 443)),
        host: Some("api.internal.example".into()),
        bytes_out: req.len() as u64 + 120,
        bytes_in: resp.len() as u64 + 90,
        http: Some(HttpMessage {
            is_request: true,
            method: Some("POST".into()),
            path: Some(format!("/api/items/{i}")),
            version: "HTTP/1.1".into(),
            headers: vec![
                ("host".into(), "api.internal.example".into()),
                ("content-type".into(), "application/json".into()),
                ("user-agent".into(), "soak/1.0".into()),
            ],
            body_len: Some(req.len() as u64),
            ts_ms: ts,
            body_preview: Some(req),
            complete: true,
            ..HttpMessage::default()
        }),
        response: Some(HttpMessage {
            status: Some(200),
            version: "HTTP/1.1".into(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-request-id".into(), format!("req-{i}")),
            ],
            body_len: Some(resp.len() as u64),
            ts_ms: ts + 12,
            body_preview: Some(resp),
            complete: true,
            ..HttpMessage::default()
        }),
        proxied: true,
        decrypted: true,
        ..Flow::default()
    }
}

fn log(i: u64, ts: u64) -> LogRecord {
    let raw = format!(
        "{{\"ts\":\"2026-12-19T10:00:00Z\",\"level\":\"info\",\"target\":\"app::http\",\"msg\":\"handled request {i}\",\"method\":\"POST\",\"path\":\"/api/items/{i}\",\"status\":200,\"ms\":{}}}",
        i % 97
    );
    let mut fields = BTreeMap::new();
    fields.insert("method".to_string(), "POST".to_string());
    fields.insert("path".to_string(), format!("/api/items/{i}"));
    fields.insert("status".to_string(), "200".to_string());
    fields.insert("ms".to_string(), (i % 97).to_string());
    LogRecord {
        id: i,
        pid: 4242,
        ts_ms: ts,
        level: Level::Info,
        source: LogSource::Stdout,
        target: Some("app::http".into()),
        message: format!("handled request {i}"),
        fields,
        format: LineFormat::Json,
        raw,
        access: None,
    }
}

fn conn(i: u64, ts: u64) -> Connection {
    Connection {
        id: i,
        pid: 4242,
        process: "server".into(),
        protocol: Protocol::Tcp,
        local: SocketAddr::from(([127, 0, 0, 1], 40_000 + (i % 20_000) as u16)),
        remote: SocketAddr::from(([10, 0, (i / 256 % 256) as u8, (i % 256) as u8], 443)),
        host: Some(format!("svc-{}.example", i % 500)),
        host_source: None,
        service: None,
        state: ConnState::Closed,
        direction: Direction::Outbound,
        bytes_in: Some(5000),
        bytes_out: Some(2000),
        first_seen_ms: ts,
        last_seen_ms: ts,
        closed_ms: Some(ts),
    }
}

fn export(flows: u64, logs: u64, conns: u64) -> SessionExport {
    SessionExport {
        format: earwig_core::EXPORT_FORMAT.into(),
        schema: earwig_core::SCHEMA_VERSION,
        exported_ms: 1,
        info: earwig_core::SessionInfo {
            session: "soak".into(),
            process: earwig_core::ProcessInfo {
                pid: 4242,
                name: "server".into(),
                command: "server --port 8000".into(),
                path: None,
            },
            launched: false,
            capabilities: earwig_core::capabilities(),
            earwig_version: "soak".into(),
        },
        connections: (1..=conns).map(|i| conn(i, i * 1000)).collect(),
        flows: (1..=flows).map(|i| flow(i, i * 200)).collect(),
        logs: (1..=logs).map(|i| log(i, i * 100)).collect(),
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

fn frames(ctx: &egui::Context, n: usize, mut f: impl FnMut(&mut egui::Ui)) {
    for _ in 0..n {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| f(ui));
        });
        out.textures_delta.clear();
    }
}

fn drain(view: &mut SessionView) {
    // `pump` takes at most 20 000 events a call.
    for _ in 0..200 {
        view.pump();
    }
}

/// A session at its row caps, as the window holds it: the session's own
/// tables, the view's copies, and what drawing each tab keeps.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_ui_view_at_caps() {
    let base = heap_in_use();
    let s = Session::open_demo(export(20_000, 50_000, 10_000));
    report("view_at_caps", "session tables (20k/50k/10k rows)", base);
    let mut view = SessionView::new(s);
    drain(&mut view);
    report("view_at_caps", "plus the view's copies", base);
    let ctx = egui::Context::default();
    for tab in [Tab::Traffic, Tab::Logs, Tab::Connections, Tab::Aws] {
        view.tab = tab;
        frames(&ctx, 30, |ui| view.show(ui));
        report("view_at_caps", &format!("after 30 frames of {tab:?}"), base);
    }
    drop(view);
    drop(ctx);
    report("view_at_caps", "after closing the tab", base);
}

/// A live session for a day: events every simulated second, a frame of
/// the shown tab every simulated ten minutes.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_ui_live() {
    let hours = env_f("SOAK_HOURS", 24.0);
    let rps = env_f("SOAK_RPS", 5.0) as u64;
    let lps = env_f("SOAK_LPS", 10.0) as u64;
    let base = heap_in_use();
    let s = Session::open_demo(export(0, 0, 0));
    let mut view = SessionView::new(s);
    let ctx = egui::Context::default();
    let tabs = [Tab::Traffic, Tab::Logs, Tab::Connections, Tab::Aws];
    let end = (hours * HOUR_MS as f64) as u64;
    let (mut nf, mut nl, mut nc) = (0u64, 0u64, 0u64);
    let mut t = 0;
    while t < end {
        for _ in 0..rps {
            nf += 1;
            view.session().demo_emit(Event::Flow(Box::new(flow(nf, t))));
        }
        for _ in 0..lps {
            nl += 1;
            view.session().demo_emit(Event::Log(log(nl, t)));
        }
        nc += 1;
        view.session().demo_emit(Event::Connection(conn(nc, t)));
        view.pump();
        t += 1000;
        if t % 600_000 == 0 {
            view.tab = tabs[(t / 600_000) as usize % tabs.len()];
            frames(&ctx, 1, |ui| view.show(ui));
        }
        if t % (6 * HOUR_MS) == 0 {
            report("ui_live", &format!("hour {}", t / HOUR_MS), base);
        }
    }
}

/// A paused table while rows keep arriving (the user paused Traffic and
/// went home): what the waiting rows cost.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_ui_paused() {
    let mut t = flows_table();
    t.set_paused(true);
    let base = heap_in_use();
    // 1000 open exchanges, each updated as it progresses.
    for i in 0..60_000u64 {
        t.push(flow(i % 1000, i));
        if (i + 1) % 20_000 == 0 {
            report(
                "ui_paused",
                &format!("{} updates of 1000 rows", i + 1),
                base,
            );
        }
    }
}

/// Clear pressed now and then while rows stream through a table at its
/// cap: what the hidden ids cost.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_ui_cleared() {
    let mut t = logs_table();
    let base = heap_in_use();
    for i in 0..2_000_000u64 {
        t.push(LogRecord {
            raw: String::new(),
            fields: BTreeMap::new(),
            ..log(i, i)
        });
        if (i + 1) % 50_000 == 0 {
            t.clear_view();
        }
        if (i + 1) % 500_000 == 0 {
            report(
                "ui_cleared",
                &format!("{} rows, Clear every 50k", i + 1),
                base,
            );
        }
    }
}
