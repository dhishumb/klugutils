//! A Traffic row's details panes (Headers, Payload, Preview, Response,
//! Timing; Profile has its own tour, `call_profile_tour.rs`), driven
//! headlessly (egui_kittest; snapshots with wgpu), from
//! a recorded session of real requests: `tests/fixtures/detail-real.json`
//! holds the flows earwig decoded from a real Python server it started
//! (in-process, redaction on), recorded by the ignored
//! `record_real_detail_session` below. The gRPC call and the TLS-only
//! row come from `support` (earwig's own HTTP/2 and TLS parsers on
//! bytes); a row whose bodies the memory budget dropped is a real row
//! put through the table's own `shed_detail`.
//!
//! ```sh
//! cargo test -p earwig --test detail_tour -- --nocapture
//! cargo test -p earwig --test detail_tour -- --ignored record_real   # re-record
//! ```
//!
//! Snapshots go to `$EARWIG_SHOTS_DIR`, else `target/detail-tour`.

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use earwig::app::tour::Shell;
use earwig_core::inproc::{self, DyldPolicy, InProcessOptions};
use earwig_core::table::Tabular;
use earwig_core::{Event, Flow, FlowKind, Session, SessionExport, SessionOptions};
use earwig_ui::detail::{Built, DetailTab};
use earwig_ui::keys;
use earwig_ui::{ListenerPicker, SessionView, Tab};
use egui::{Event as Ev, Key, Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

type H = Harness<'static, Shell>;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/detail-real.json"
);

/// What the recorded requests carried that must never show.
const SECRETS: &[&str] = &[
    "tok-QUERY-5f2c",
    "tok-BEARER-91aa",
    "pw-hunter2-77",
    "tok-JSON-3b9e",
    "sid-COOKIE-0d1f",
];

fn shots() -> PathBuf {
    let dir = std::env::var_os("EARWIG_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/detail-tour"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

// ------------------------------------------------------------- recording

/// The server the recording starts under earwig: a JSON API, a form
/// login, a PNG, a chunked list bigger than earwig keeps, an HTML page.
const APP: &str = r#"
import json, struct, zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

def png(w, h):
    rows = b"".join(b"\x00" + b"".join(bytes(((x * 255) // w, (y * 255) // h, 140)) for x in range(w)) for y in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")

LOGO = png(32, 32)

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, status, ctype, body, extra=()):
        self.send_response(status)
        if ctype:
            self.send_header("Content-Type", ctype)
        for k, v in extra:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith("/api/orders"):
            out = {"orders": [{"id": 1042, "status": "open", "total": "129.00", "lines": [{"sku": "TEA-GREEN-250", "qty": 2}]},
                              {"id": 1043, "status": "open", "total": "18.50", "lines": []}],
                   "token": "tok-JSON-3b9e", "next": None}
            self.reply(200, "application/json", json.dumps(out).encode(), [("Cache-Control", "no-store")])
        elif self.path == "/logo.png":
            self.reply(200, "image/png", LOGO)
        elif self.path == "/api/items":
            items = [{"id": i, "sku": "TEA-%04d" % i, "name": "green tea, loose leaf", "price": "7.50"} for i in range(600)]
            body = json.dumps({"items": items}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Transfer-Encoding", "chunked")
            self.send_header("Connection", "close")
            self.end_headers()
            for i in range(0, len(body), 4096):
                part = body[i:i + 4096]
                self.wfile.write(b"%x\r\n" % len(part) + part + b"\r\n")
            self.wfile.write(b"0\r\n\r\n")
        else:
            self.reply(200, "text/html; charset=utf-8", b"<!doctype html><html><head><title>Shop</title></head><body><h1>Shop</h1><script>alert(1)</script></body></html>")

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        self.reply(303, None, b"", [("Location", "/home"), ("Set-Cookie", "sid=sid-COOKIE-0d1f; Path=/; HttpOnly")])

    def log_message(self, *a):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("listening on %d" % server.server_address[1], flush=True)
server.serve_forever()
"#;

/// A Python 3.8+ interpreter's real executable.
fn python() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("EARWIG_TEST_PYTHON") {
        candidates.push(p.into());
    }
    if let Ok(out) = Command::new("uv")
        .args(["python", "find"])
        .env("UV_OFFLINE", "1")
        .output()
        && out.status.success()
    {
        candidates.push(String::from_utf8_lossy(&out.stdout).trim().into());
    }
    candidates.push("python3".into());
    candidates.into_iter().find_map(|c| {
        let out = Command::new(&c)
            .args([
                "-c",
                "import sys; print(sys.version_info >= (3, 8)); print(sys.executable)",
            ])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut lines = text.lines();
        (lines.next() == Some("True"))
            .then(|| lines.next().map(PathBuf::from))
            .flatten()
    })
}

fn request(port: u16, raw: &[u8]) -> Vec<u8> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(raw).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    out
}

/// Re-record `tests/fixtures/detail-real.json`: start the server above
/// under earwig (in-process, secrets redacted as by default), send it
/// real requests, and keep the flows earwig decoded. Only the flows and
/// a plain session header are kept (no paths, no environment).
#[test]
#[ignore = "re-records the fixture; needs Python and the interposer"]
fn record_real_detail_session() {
    assert!(inproc::interposer_built(), "no interposer in this build");
    let py = python().expect("Python 3.8+");
    assert!(
        matches!(inproc::dyld_policy(&py), DyldPolicy::Allowed),
        "{} ignores DYLD_INSERT_LIBRARIES",
        py.display()
    );
    let dir = std::env::temp_dir().join(format!("earwig-detail-rec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("app.py"), APP).unwrap();
    let opts = SessionOptions {
        capture: false,
        in_process: InProcessOptions {
            helpers_dir: Some(dir.join("helpers")),
            ..InProcessOptions::ON
        },
        ..SessionOptions::default()
    };
    let cmd = [
        py.to_string_lossy().into_owned(),
        dir.join("app.py").to_string_lossy().into_owned(),
    ];
    let s = Session::launch_with(&cmd, opts).expect("launch");
    let rx = s.subscribe();
    let until = Instant::now() + Duration::from_secs(30);
    let mut port = None;
    while port.is_none() && Instant::now() < until {
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(100))
            && let Event::Log(l) = env.event
        {
            port = l
                .message
                .split("listening on ")
                .nth(1)
                .and_then(|p| p.trim().parse::<u16>().ok());
        }
    }
    let port = port.expect("the server's port");
    let sends: [&[u8]; 5] = [
        b"GET /api/orders?status=open&access_token=tok-QUERY-5f2c&limit=50 HTTP/1.1\r\n\
          Host: localhost\r\nAuthorization: Bearer tok-BEARER-91aa\r\n\
          Accept: application/json\r\nUser-Agent: shop-web/2.3\r\nConnection: close\r\n\r\n",
        b"POST /login?next=%2Faccount HTTP/1.1\r\nHost: localhost\r\n\
          Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 51\r\n\
          Connection: close\r\n\r\nuser=ada+lovelace&password=pw-hunter2-77&remember=1",
        b"GET /logo.png HTTP/1.1\r\nHost: localhost\r\nAccept: image/*\r\n\
          Cookie: sid=sid-COOKIE-0d1f\r\nConnection: close\r\n\r\n",
        b"GET /api/items HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\n\
          Connection: close\r\n\r\n",
        b"GET /home HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\nConnection: close\r\n\r\n",
    ];
    for raw in sends {
        let reply = request(port, raw);
        assert!(
            reply.starts_with(b"HTTP/1.1 "),
            "{}",
            String::from_utf8_lossy(&reply)
        );
    }
    let mut flows: Vec<Flow> = Vec::new();
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until
        && flows.iter().filter(|f| f.end_ms.is_some()).count() < sends.len()
    {
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(100))
            && let Event::Flow(f) = env.event
            && f.in_process
        {
            flows.retain(|g| g.id != f.id);
            flows.push(*f);
        }
    }
    let mut e: SessionExport = s.export();
    s.stop();
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        flows.iter().filter(|f| f.end_ms.is_some()).count(),
        sends.len(),
        "{flows:#?}"
    );
    flows.sort_by_key(|f| f.ts_ms);
    // The session header, without the interpreter's path.
    e.info.process.command = "python3 app.py".into();
    e.info.process.path = None;
    e.flows = flows;
    e.connections = Vec::new();
    e.logs = Vec::new();
    e.notices = Vec::new();
    e.profiles = Vec::new();
    e.heap = Vec::new();
    e.leaks = None;
    e.alloc_sites = None;
    e.exit = None;
    e.overview = None;
    e.in_process = None;
    e.resources = Vec::new();
    let text = serde_json::to_string_pretty(&e).unwrap();
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret} recorded");
    }
    std::fs::create_dir_all(Path::new(FIXTURE).parent().unwrap()).unwrap();
    std::fs::write(FIXTURE, text).unwrap();
    println!("recorded {FIXTURE}");
}

// -------------------------------------------------------------- the panes

/// The recorded session, plus a gRPC call and a TLS-only row from
/// `support` and a real row whose bodies the budget dropped.
fn session() -> SessionExport {
    let mut e: SessionExport =
        serde_json::from_str(&std::fs::read_to_string(FIXTURE).expect("the recorded fixture"))
            .unwrap();
    // Replayed as a full-mode session, so the Traffic view is the table
    // alone (the recording was made in-process, without capture).
    e.info.capabilities = support::full_caps();
    let pid = e.info.process.pid;
    let last = e.flows.iter().map(|f| f.ts_ms).max().unwrap_or(0);
    let api = support::api_session();
    let mut grpc = api
        .flows
        .iter()
        .find(|f| f.kind == FlowKind::Grpc && f.grpc.as_ref().is_some_and(|g| g.status == Some(0)))
        .cloned()
        .expect("a gRPC call");
    let mut tls = api
        .flows
        .iter()
        .find(|f| f.kind == FlowKind::Tls && f.sni.is_some())
        .cloned()
        .expect("a TLS row");
    let mut dropped = e
        .flows
        .iter()
        .find(|f| path_of(f).starts_with("/api/orders"))
        .cloned()
        .expect("the orders call");
    assert!(
        dropped.shed_detail(),
        "the bodies go, as the budget sheds them"
    );
    let next = e.flows.iter().map(|f| f.id).max().unwrap_or(0) + 1;
    for (i, f) in [&mut grpc, &mut tls, &mut dropped].into_iter().enumerate() {
        f.id = next + i as u64;
        f.pid = Some(pid);
        // Every time of the row moves together, after the recording's.
        let to = last + 1000 * (i as u64 + 1) + (f.ts_ms % 1000);
        let by = |t: &mut u64, from: u64| *t = to + t.saturating_sub(from);
        let from = f.ts_ms;
        by(&mut f.ts_ms, from);
        if let Some(end) = f.end_ms.as_mut() {
            by(end, from);
        }
        for m in [f.http.as_mut(), f.response.as_mut()].into_iter().flatten() {
            by(&mut m.ts_ms, from);
        }
        if let Some(g) = f.grpc.as_mut() {
            for m in g.requests.iter_mut().chain(g.responses.iter_mut()) {
                by(&mut m.ts_ms, from);
            }
        }
    }
    e.flows.extend([grpc, tls, dropped]);
    e
}

fn path_of(f: &Flow) -> &str {
    f.http
        .as_ref()
        .and_then(|m| m.path.as_deref())
        .unwrap_or("")
}

fn view(e: SessionExport) -> SessionView {
    let mut v = SessionView::new(Session::open_export(e));
    v.tab = Tab::Traffic;
    v
}

fn harness(e: SessionExport, wgpu: bool) -> H {
    let shell = Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::full_caps(),
        vec![view(e)],
        0,
    );
    let b = Harness::builder()
        .with_size(Vec2::new(1400.0, 900.0))
        .with_theme(Theme::Dark)
        .with_max_steps(16);
    let mut h = if wgpu {
        b.wgpu().build_eframe(move |_| shell)
    } else {
        b.build_eframe(move |_| shell)
    };
    h.run_ok();
    h
}

fn settle(h: &mut H) {
    h.run_ok();
    h.run_steps(2);
}

fn sv(h: &mut H) -> &mut SessionView {
    let a = h.state().active();
    &mut h.state_mut().sessions_mut()[a]
}

/// Select the row `pick` finds and open its details on `tab`.
fn open(h: &mut H, pick: impl Fn(&Flow) -> bool, tab: DetailTab) -> Flow {
    let s = sv(h);
    let f = s
        .traffic_table_mut()
        .visible()
        .into_iter()
        .find(|f| pick(f))
        .cloned()
        .expect("the row");
    s.traffic_table_mut().select(Some(f.id));
    s.set_detail_tab(tab);
    settle(h);
    f
}

fn shot(h: &mut H, name: &str) -> PathBuf {
    settle(h);
    let img = h.render().expect("render with wgpu");
    let p = shots().join(format!("{name}.png"));
    img.save(&p).unwrap();
    println!("snapshot {}", p.display());
    p
}

fn has_label(h: &H, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

fn has_label_containing(h: &H, part: &str) -> bool {
    h.query_all_by_label_contains(part).next().is_some()
}

/// No secret in any label the window shows now.
fn no_secret_drawn(h: &H) {
    for s in SECRETS {
        assert!(!has_label_containing(h, s), "{s} drawn");
    }
}

fn is(path: &'static str) -> impl Fn(&Flow) -> bool {
    move |f: &Flow| path_of(f).starts_with(path)
}

#[test]
fn each_pane_of_real_requests_pictured() {
    let mut h = harness(session(), true);
    let mut pictures = Vec::new();
    let mut take = |h: &mut H, name: &str| {
        no_secret_drawn(h);
        pictures.push(shot(h, name));
    };

    // A JSON API call: every pane.
    open(&mut h, is("/api/orders"), DetailTab::Headers);
    // A request to the app: its client and its own address.
    for want in [
        "General",
        "Request URL",
        "Status Code",
        "200 OK",
        "Client Address",
        "Server Address",
    ] {
        assert!(has_label_containing(&h, want), "{want}");
    }
    assert!(has_label_containing(&h, "Response Headers ("));
    assert!(has_label_containing(&h, "Request Headers ("));
    assert!(has_label_containing(&h, "Bearer [redacted, 15 chars]"));
    take(&mut h, "detail-01-json-headers");
    sv(&mut h).set_detail_tab(DetailTab::Payload);
    settle(&mut h);
    assert!(has_label(&h, "Query String Parameters (3)"));
    assert!(has_label_containing(&h, "[redacted, 14 chars]"));
    take(&mut h, "detail-02-json-payload");
    sv(&mut h).set_detail_tab(DetailTab::Preview);
    settle(&mut h);
    assert!(has_label(&h, "orders:"));
    assert!(has_label_containing(&h, "\"[redacted, 13 chars]\""));
    take(&mut h, "detail-03-json-preview");
    sv(&mut h).set_detail_tab(DetailTab::Response);
    settle(&mut h);
    assert!(has_label_containing(&h, "all of it kept"));
    take(&mut h, "detail-04-json-response");
    sv(&mut h).set_detail_tab(DetailTab::Timing);
    settle(&mut h);
    assert!(has_label(&h, "Waiting for the response"));
    assert!(has_label(&h, "Content download"));
    take(&mut h, "detail-05-json-timing");

    // A form post: its fields, parsed.
    open(&mut h, is("/login"), DetailTab::Payload);
    assert!(has_label(&h, "Form Data"));
    assert!(has_label(&h, "ada lovelace"));
    assert!(has_label_containing(&h, "[redacted, 13 chars]"));
    take(&mut h, "detail-06-form-payload");

    // An image: named and sized, not drawn.
    open(&mut h, is("/logo.png"), DetailTab::Preview);
    assert!(has_label_containing(&h, "An image (image/png,"));
    take(&mut h, "detail-07-image-preview");

    // A chunked list cut at the capture size.
    open(&mut h, is("/api/items"), DetailTab::Preview);
    assert!(has_label_containing(
        &h,
        "this tree ends where earwig's copy ends"
    ));
    take(&mut h, "detail-08-chunked-preview");
    sv(&mut h).set_detail_tab(DetailTab::Response);
    settle(&mut h);
    assert!(has_label_containing(&h, ", chunked"));
    assert!(has_label_containing(&h, "earwig kept its first 16.0 KB"));
    take(&mut h, "detail-09-chunked-response");

    // HTML: text, never run.
    open(&mut h, is("/home"), DetailTab::Preview);
    assert!(has_label_containing(&h, "never runs it"));
    take(&mut h, "detail-10-html-preview");

    // A gRPC call: its messages.
    open(&mut h, |f| f.kind == FlowKind::Grpc, DetailTab::Payload);
    assert!(has_label(&h, "Request messages"));
    take(&mut h, "detail-11-grpc-payload");
    sv(&mut h).set_detail_tab(DetailTab::Response);
    settle(&mut h);
    assert!(has_label(&h, "Response messages"));
    take(&mut h, "detail-12-grpc-response");

    // A TLS row earwig could not read.
    open(&mut h, |f| f.kind == FlowKind::Tls, DetailTab::Headers);
    assert!(has_label_containing(
        &h,
        "Encrypted: earwig sees this TLS connection"
    ));
    take(&mut h, "detail-13-tls-headers");
    sv(&mut h).set_detail_tab(DetailTab::Timing);
    settle(&mut h);
    assert!(has_label(&h, "TLS handshake"));
    take(&mut h, "detail-14-tls-timing");

    // Bodies the memory budget dropped.
    open(&mut h, |f| f.detail_dropped, DetailTab::Preview);
    assert!(has_label_containing(&h, "to keep its memory bounded"));
    take(&mut h, "detail-15-dropped-preview");

    assert_eq!(pictures.len(), 15);
}

#[test]
fn h_and_l_move_panes_esc_closes_one_thing_and_yr_copies_the_body() {
    let mut h = harness(session(), false);
    let typ = |h: &mut H, s: &str| {
        for c in s.chars() {
            h.event(Ev::Text(c.to_string()));
            h.run_steps(1);
        }
        settle(h);
    };
    // `l` with nothing open: opens the first row's details, next pane.
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Headers);
    typ(&mut h, "l");
    assert!(sv(&mut h).traffic_table().details_open());
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Payload);
    typ(&mut h, "ll");
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Response);
    typ(&mut h, "h");
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Preview);
    // Round from the first to the last (Profile, after Timing).
    typ(&mut h, "hhh");
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Profile);
    typ(&mut h, "h");
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Timing);
    // A click on a pane shows it.
    h.get_by_label("Headers").click();
    settle(&mut h);
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Headers);
    // The help opens on the request's topic while details are open.
    typ(&mut h, "?");
    assert_eq!(
        h.state().help().unwrap().topic(),
        Some(format!("Here: {}", keys::TOPIC_REQUEST))
    );
    h.key_press(Key::Escape);
    settle(&mut h);

    // The pane stays as the selection moves; what is held follows the
    // open row only.
    let first = open(&mut h, is("/api/orders"), DetailTab::Preview);
    assert_eq!(sv(&mut h).detail_held().0, Some(first.id));
    typ(&mut h, "j");
    let second = sv(&mut h).traffic_table().selected_row().unwrap().id;
    assert_ne!(second, first.id);
    assert_eq!(sv(&mut h).detail_tab(), DetailTab::Preview);
    assert_eq!(sv(&mut h).detail_held().0, Some(second));

    // yr: the response body as kept, redacted.
    open(&mut h, is("/api/orders"), DetailTab::Headers);
    typ(&mut h, "yr");
    assert_eq!(h.state().message(), Some("copied the response body"));
    let a = h.state().active();
    let Some(earwig_ui::keys::Outcome::Copy(body, _)) =
        Some(h.state_mut().sessions_mut()[a].table_key(earwig_ui::keys::Action::CopyResponse))
    else {
        panic!("no copy");
    };
    assert!(
        body.contains("\"orders\"") && body.contains("[redacted, 13 chars]"),
        "{body}"
    );
    // A row with no body says why instead.
    open(&mut h, |f| f.detail_dropped, DetailTab::Headers);
    typ(&mut h, "yr");
    assert!(
        h.state()
            .message()
            .is_some_and(|m| m.contains("memory bounded")),
        "{:?}",
        h.state().message()
    );

    // Esc: one thing per press. The details close (and what they held
    // goes), then the selection.
    press(&mut h, Key::Escape);
    assert!(!sv(&mut h).traffic_table().details_open());
    assert_eq!(sv(&mut h).detail_held(), (None, 0));
    assert!(sv(&mut h).traffic_table().selected_row().is_some());
    press(&mut h, Key::Escape);
    assert!(sv(&mut h).traffic_table().selected_row().is_none());

    // Keys typed into the filter box are text, not panes.
    open(&mut h, is("/api/orders"), DetailTab::Headers);
    typ(&mut h, "/");
    typ(&mut h, "l");
    assert_eq!(
        sv(&mut h).detail_tab(),
        DetailTab::Headers,
        "l went to the box"
    );
}

fn press(h: &mut H, k: Key) {
    h.key_press(k);
    settle(h);
}

#[test]
fn no_secret_in_any_pane_or_copy_of_the_recording() {
    let mut e = session();
    let flows = std::mem::take(&mut e.flows);
    assert!(flows.len() >= 8);
    for f in &flows {
        let b = Built::new(f);
        let mut texts: Vec<String> = DetailTab::ALL.iter().map(|t| b.tab_text(*t)).collect();
        texts.push(b.query_source.clone());
        texts.extend(b.response_text().ok());
        texts.extend(earwig_ui::copy::flow_curl(f));
        texts.extend(earwig_ui::copy::flow_url(f));
        for t in &texts {
            for s in SECRETS {
                assert!(!t.contains(s), "{s} in row {}:\n{t}", f.id);
            }
        }
    }
    // The recording did carry them, redacted: the shapes are there.
    let all: String = flows
        .iter()
        .map(|f| {
            DetailTab::ALL
                .iter()
                .map(|t| Built::new(f).tab_text(*t))
                .collect::<String>()
        })
        .collect();
    for shape in [
        "access_token: [redacted, 14 chars]",
        "Authorization: Bearer [redacted, 15 chars]",
        "password: [redacted, 13 chars]",
        "token: \"[redacted, 13 chars]\"",
        "Cookie: sid=[redacted, 15 chars]",
    ] {
        assert!(all.contains(shape), "{shape} not in the panes");
    }
}
