//! Data for the screenshot tour: sessions as reopened exports, built from
//! the real fixtures in `earwig-core/tests/fixtures` (lsof, nettop, HTTP,
//! TLS, DNS bytes, `sample`, `heap`, `vmmap`, `leaks`, `malloc_history`,
//! a V8 CPU profile) run through earwig's own parsers, plus generated rows
//! so the tables have dozens to hundreds of entries. Fixed timestamps and
//! a fixed pseudo-random sequence: the same data every run.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use earwig_core::aws_ranges::AwsRanges;
use earwig_core::caps::{self, CaptureCheck, ProfileTools};
use earwig_core::net::http::{HttpEvent, HttpHalf};
use earwig_core::net::reasm::Chunk;
use earwig_core::net::{dns, tls};
use earwig_core::platform::BpfProbe;
use earwig_core::profile::{heap, node, sample};
use earwig_core::{
    Capabilities, ConnState, Connection, Direction, EXPORT_FORMAT, ExitInfo, Flow, FlowKind,
    HostSource, HttpMessage, Listener, LogRecord, LogSource, Notice, NoticeLevel, ProcessInfo,
    Protocol, SCHEMA_VERSION, SessionExport, SessionInfo, logparse, parse, services,
};

/// 2026-12-18 09:41:00 UTC. Every timestamp is an offset from this.
pub const BASE: u64 = 1_797_586_860_000;

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../earwig-core/tests/fixtures/",
            $name
        ))
    };
}
macro_rules! fixture_bytes {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../earwig-core/tests/fixtures/",
            $name
        ))
    };
}

/// A small fixed pseudo-random sequence (LCG), so generated rows vary but
/// never change between runs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

// ---------------------------------------------------------------- caps

fn tools() -> ProfileTools {
    ProfileTools {
        sample: true,
        heap: true,
        vmmap: true,
        leaks: true,
        malloc_history: true,
        py_spy: None,
        root: false,
    }
}

/// Reduced mode as on a machine where `earwig install` has not been run.
pub fn reduced_caps() -> Capabilities {
    caps::build(
        true,
        true,
        &CaptureCheck {
            built: true,
            probe: BpfProbe::Denied,
            install: None,
        },
        &tools(),
    )
}

/// Full mode: packet capture works.
pub fn full_caps() -> Capabilities {
    caps::build(
        true,
        true,
        &CaptureCheck {
            built: true,
            probe: BpfProbe::Readable("/dev/bpf3".into()),
            install: None,
        },
        &tools(),
    )
}

// ----------------------------------------------------------- listeners

/// The `lsof` fixture's listeners (python on 8000, node on 3000, postgres
/// on 5432), grouped per (pid, port) as `list_listeners` does, plus a few
/// more so the list has a realistic length, a long command line and one
/// whose command line is unreadable.
pub fn listeners() -> Vec<Listener> {
    let procs = parse::parse_lsof(fixture!("lsof_listen.txt"));
    let mut by_key: BTreeMap<(u16, u32), Listener> = BTreeMap::new();
    let command_of = |name: &str| match name {
        "python3.12" => "python3.12 -m uvicorn shop.main:app --host 0.0.0.0 --port 8000 --reload",
        "node" => "node --inspect=127.0.0.1:9229 server.js",
        "postgres" => {
            "/opt/homebrew/opt/postgresql@16/bin/postgres -D /opt/homebrew/var/postgresql@16"
        }
        _ => "",
    };
    for l in parse::lsof_listeners(&procs) {
        let e = by_key.entry((l.port, l.pid)).or_insert_with(|| Listener {
            port: l.port,
            pid: l.pid,
            name: l.command.clone(),
            command: command_of(&l.command).to_string(),
            addresses: Vec::new(),
        });
        if !e.addresses.contains(&l.addr) {
            e.addresses.push(l.addr);
        }
    }
    let any4: IpAddr = "0.0.0.0".parse().unwrap();
    let lo4: IpAddr = "127.0.0.1".parse().unwrap();
    let any6: IpAddr = "::".parse().unwrap();
    for (port, pid, name, command, addrs) in [
        (
            8080,
            81189,
            "orders-api",
            "target/debug/orders-api --config config/dev.toml --listen 0.0.0.0:8080 --log-format json --metrics-listen 127.0.0.1:9100 --otlp-endpoint http://localhost:4317",
            vec![any4],
        ),
        (
            9100,
            81189,
            "orders-api",
            "target/debug/orders-api --config config/dev.toml --listen 0.0.0.0:8080 --log-format json --metrics-listen 127.0.0.1:9100 --otlp-endpoint http://localhost:4317",
            vec![lo4],
        ),
        (
            6379,
            7311,
            "redis-server",
            "redis-server *:6379",
            vec![any4, any6],
        ),
        (
            5173,
            9020,
            "node",
            "node /Users/dev/shop/web/node_modules/.bin/vite --port 5173",
            vec![lo4],
        ),
        (
            7000,
            611,
            "ControlCenter",
            "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
            vec![any4, any6],
        ),
        (49152, 588, "rapportd", "", vec![any4, any6]),
        (
            4317,
            12001,
            "otelcol-contrib",
            "otelcol-contrib --config otel.yaml",
            vec![lo4],
        ),
    ] {
        by_key.insert(
            (port, pid),
            Listener {
                port,
                pid,
                name: name.into(),
                command: command.into(),
                addresses: addrs,
            },
        );
    }
    by_key.into_values().collect()
}

// --------------------------------------------------------- connections

struct Remote {
    host: Option<&'static str>,
    source: Option<HostSource>,
    ip: &'static str,
    port: u16,
    proto: Protocol,
}

const REMOTES: &[Remote] = &[
    Remote {
        host: Some("s3.us-east-1.amazonaws.com"),
        source: Some(HostSource::Sni),
        ip: "52.216.1.2",
        port: 443,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("dynamodb.us-west-2.amazonaws.com"),
        source: Some(HostSource::Sni),
        ip: "35.71.102.17",
        port: 443,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("sqs.eu-west-1.amazonaws.com"),
        source: Some(HostSource::Dns),
        ip: "54.239.36.20",
        port: 443,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("api.stripe.com"),
        source: Some(HostSource::Sni),
        ip: "54.187.174.169",
        port: 443,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("db.internal"),
        source: Some(HostSource::Dns),
        ip: "10.1.2.3",
        port: 5432,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("cache.internal"),
        source: Some(HostSource::Dns),
        ip: "10.1.2.4",
        port: 6379,
        proto: Protocol::Tcp,
    },
    Remote {
        host: None,
        source: None,
        ip: "142.251.150.120",
        port: 443,
        proto: Protocol::Udp,
    },
    Remote {
        host: Some("ec2-54-210-167-204.compute-1.amazonaws.com"),
        source: Some(HostSource::ReverseDns),
        ip: "54.210.167.204",
        port: 443,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("oauth2.googleapis.com"),
        source: Some(HostSource::Sni),
        ip: "142.250.72.106",
        port: 443,
        proto: Protocol::Tcp,
    },
    Remote {
        host: Some("inventory.internal"),
        source: Some(HostSource::HttpHost),
        ip: "10.1.4.12",
        port: 8081,
        proto: Protocol::Tcp,
    },
    Remote {
        host: None,
        source: None,
        ip: "169.254.169.254",
        port: 80,
        proto: Protocol::Tcp,
    },
];

/// The nettop fixture's sockets (as connections of `pid`) followed by
/// `n` generated ones: a mix of AWS, other APIs, databases, inbound
/// clients, open, closing and closed.
pub fn connections(pid: u32, process: &str, n: usize, seed: u64) -> Vec<Connection> {
    let mut out = Vec::new();
    let mut id = 1;
    let aws = AwsRanges::embedded();
    for s in parse::parse_nettop(fixture!("nettop.csv")) {
        if s.state == ConnState::Listen || s.remote.port() == 0 {
            continue;
        }
        let inbound = s.local.port() == 8000;
        out.push(Connection {
            id,
            pid,
            process: process.into(),
            protocol: s.protocol,
            local: s.local,
            remote: s.remote,
            host: None,
            host_source: None,
            service: services::classify_addr(
                None,
                s.remote.ip(),
                s.remote.port(),
                s.protocol,
                Some(&aws),
            ),
            state: s.state,
            direction: if inbound {
                Direction::Inbound
            } else {
                Direction::Outbound
            },
            bytes_in: s.bytes_in,
            bytes_out: s.bytes_out,
            first_seen_ms: BASE + id * 250,
            last_seen_ms: BASE + 600_000,
            // See below: every row has an end, so durations are fixed.
            closed_ms: Some(BASE + 600_000),
        });
        id += 1;
    }
    let mut rng = Rng(seed);
    for i in 0..n as u64 {
        let t = BASE + 2_000 + i * 3_700 + rng.below(900);
        let inbound = rng.below(5) == 0;
        let (remote, local, host, source, proto, port) = if inbound {
            (
                SocketAddr::new(
                    "127.0.0.1".parse().unwrap(),
                    52_000 + rng.below(9000) as u16,
                ),
                addr("127.0.0.1:8080"),
                Some("localhost"),
                None,
                Protocol::Tcp,
                8080,
            )
        } else {
            let r = rng.pick(REMOTES);
            (
                SocketAddr::new(r.ip.parse().unwrap(), r.port),
                SocketAddr::new(
                    "10.0.0.2".parse().unwrap(),
                    50_000 + rng.below(15_000) as u16,
                ),
                r.host,
                r.source,
                r.proto,
                r.port,
            )
        };
        let state = match rng.below(10) {
            0..=3 => ConnState::Closed,
            4..=6 if proto == Protocol::Udp => ConnState::Open,
            4..=6 => ConnState::Established,
            7 => ConnState::TimeWait,
            8 => ConnState::CloseWait,
            _ => ConnState::FinWait2,
        };
        let bytes_in =
            [120, 4_800, 31_034, 512_000, 7_340_032, 0][rng.below(6) as usize] + rng.below(5_000);
        let dur = 40 + rng.below(90_000);
        out.push(Connection {
            id,
            pid,
            process: process.into(),
            protocol: proto,
            local,
            remote,
            host: host.map(str::to_string),
            host_source: source,
            service: services::classify(host, port, proto),
            state,
            direction: if inbound {
                Direction::Inbound
            } else {
                Direction::Outbound
            },
            bytes_in: Some(bytes_in),
            bytes_out: Some(200 + rng.below(40_000)),
            first_seen_ms: t,
            last_seen_ms: t + dur,
            // Open rows get an end time too (their last poll): a duration
            // that ran up to "now" would change every run, and so would
            // the pictures.
            closed_ms: Some(t + dur),
        });
        id += 1;
    }
    out
}

// ---------------------------------------------------------------- traffic

/// Decode raw HTTP/1.x bytes with earwig's own decoder, as capture does.
fn decode(raw: &[u8], is_request: bool, ts: u64, request_method: Option<&str>) -> HttpMessage {
    let mut half = if is_request {
        HttpHalf::requests()
    } else {
        HttpHalf::responses()
    };
    if let Some(m) = request_method {
        half.expect_response_to(m);
    }
    let mut events = half.feed(&Chunk::Data(raw.to_vec()), ts);
    events.extend(half.close(ts));
    let mut msg: Option<HttpMessage> = None;
    for e in events {
        match e {
            HttpEvent::Head(m) => msg = Some(m),
            HttpEvent::End {
                body_len,
                preview,
                truncated,
                ..
            } => {
                if let Some(m) = msg.as_mut() {
                    m.body_len = Some(body_len);
                    m.body_preview = preview;
                    m.body_truncated = truncated;
                    m.complete = true;
                }
            }
            _ => {}
        }
    }
    msg.unwrap_or_else(|| panic!("not HTTP: {}", String::from_utf8_lossy(raw)))
}

const ROUTES: &[(&str, &str, u16, &str)] = &[
    (
        "GET",
        "/api/orders?status=open&limit=50",
        200,
        r#"{"orders":[{"id":1042,"status":"open","total":"129.00","currency":"EUR","items":3},{"id":1043,"status":"open","total":"18.50","currency":"EUR","items":1}],"next":"b64:MTA0NA=="}"#,
    ),
    (
        "GET",
        "/api/orders/1042",
        200,
        r#"{"id":1042,"status":"open","customer":{"id":"cus_9Q2","email":"a.lovelace@example.com"},"lines":[{"sku":"TEA-GREEN-250","qty":2},{"sku":"MUG-STONE","qty":1}]}"#,
    ),
    (
        "POST",
        "/api/orders",
        201,
        r#"{"id":1044,"status":"pending_payment"}"#,
    ),
    (
        "POST",
        "/api/payments/confirm",
        402,
        r#"{"error":"card_declined","decline_code":"insufficient_funds"}"#,
    ),
    ("GET", "/api/orders/99999", 404, r#"{"error":"not found"}"#),
    (
        "PATCH",
        "/api/orders/1042/shipping-address",
        409,
        r#"{"error":"order already shipped"}"#,
    ),
    ("DELETE", "/api/carts/c_7f3a/items/MUG-STONE", 204, ""),
    ("GET", "/healthz", 200, "ok"),
    (
        "GET",
        "/metrics",
        200,
        "# HELP http_requests_total Requests.\n# TYPE http_requests_total counter\nhttp_requests_total{route=\"/api/orders\",status=\"200\"} 1027\n",
    ),
    (
        "GET",
        "/api/search?q=green%20tea%20with%20a%20very%20long%20query%20string%20that%20keeps%20going%20and%20going&page=3&sort=price_desc",
        200,
        r#"{"hits":[],"total":0}"#,
    ),
    (
        "POST",
        "/api/reports/export",
        500,
        r#"{"error":"internal","trace_id":"4bf92f3577b34da6a3ce929d0e0e4736"}"#,
    ),
    ("GET", "/static/app.3f9c2b.js", 304, ""),
    (
        "GET",
        "/api/inventory/TEA-GREEN-250",
        502,
        "<html><body><h1>502 Bad Gateway</h1></body></html>",
    ),
];

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        402 => "Payment Required",
        404 => "Not Found",
        409 => "Conflict",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "",
    }
}

/// Flows of a full-mode session: the fixture HTTP exchange, the fixture
/// TLS ClientHello and DNS answer, then `n` generated HTTP, TLS, TCP and
/// UDP flows, all decoded through earwig's parsers.
pub fn flows(pid: u32, n: usize, seed: u64) -> Vec<Flow> {
    let mut out = Vec::new();
    let flow = |id: u64, ts: u64, kind: FlowKind, remote: SocketAddr, local: SocketAddr| Flow {
        id,
        connection_id: Some(id),
        ts_ms: ts,
        protocol: if kind == FlowKind::Udp {
            Protocol::Udp
        } else {
            Protocol::Tcp
        },
        local,
        remote,
        direction: Direction::Outbound,
        bytes: 0,
        packets: 0,
        sni: None,
        http: None,
        preview: None,
        kind,
        pid: Some(pid),
        host: None,
        service: None,
        bytes_in: 0,
        bytes_out: 0,
        end_ms: None,
        response: None,
        alpn: vec![],
        note: None,
        ..Default::default()
    };

    // The fixture exchange (curl to python's http.server).
    let req = decode(fixture_bytes!("http_request.bin"), true, BASE + 1_000, None);
    let resp = decode(
        fixture_bytes!("http_response.bin"),
        false,
        BASE + 1_004,
        Some("GET"),
    );
    let mut f = flow(
        1,
        BASE + 1_000,
        FlowKind::Http,
        addr("127.0.0.1:61759"),
        addr("127.0.0.1:8080"),
    );
    f.direction = Direction::Inbound;
    f.host = Some("127.0.0.1".into());
    f.bytes_in = fixture_bytes!("http_request.bin").len() as u64;
    f.bytes_out = fixture_bytes!("http_response.bin").len() as u64;
    f.bytes = f.bytes_in + f.bytes_out;
    f.packets = 6;
    f.end_ms = Some(BASE + 1_004);
    f.http = Some(req);
    f.response = Some(resp);
    out.push(f);

    // The fixture ClientHello.
    if let tls::Hello::Found { sni, alpn } =
        tls::client_hello(fixture_bytes!("tls_clienthello.bin"))
    {
        let mut f = flow(
            2,
            BASE + 1_500,
            FlowKind::Tls,
            addr("52.216.1.2:443"),
            addr("10.0.0.2:50001"),
        );
        f.service = services::classify(sni.as_deref(), 443, Protocol::Tcp);
        f.host = sni.clone();
        f.sni = sni;
        f.alpn = alpn;
        f.bytes_in = 31_034;
        f.bytes_out = 1_493;
        f.bytes = 32_527;
        f.end_ms = Some(BASE + 2_900);
        out.push(f);
    }

    // The fixture DNS answer, as a UDP flow named by its question.
    if let Some(answers) = dns::parse_response(&fixture_bytes!("dns_sts_a.bin")[..]) {
        let mut f = flow(
            3,
            BASE + 1_200,
            FlowKind::Udp,
            addr("10.0.0.1:53"),
            addr("10.0.0.2:60125"),
        );
        f.preview = Some(format!(
            "DNS answer: {}",
            answers
                .iter()
                .map(|a| format!("{} → {} (ttl {})", a.name, a.ip, a.ttl))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        f.bytes_in = fixture_bytes!("dns_sts_a.bin").len() as u64;
        f.bytes_out = 35;
        f.bytes = f.bytes_in + f.bytes_out;
        f.end_ms = Some(BASE + 1_221);
        out.push(f);
    }

    let mut rng = Rng(seed);
    for (id, i) in (4..).zip(0..n as u64) {
        let ts = BASE + 3_000 + i * 2_300 + rng.below(700);
        let k = rng.below(10);
        let f = if k < 6 {
            // Inbound HTTP to the API.
            let (method, path, status, body) = *rng.pick(ROUTES);
            let req_body = if method == "POST" || method == "PATCH" {
                r#"{"sku":"TEA-GREEN-250","qty":2}"#
            } else {
                ""
            };
            let raw_req = format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost:8080\r\nUser-Agent: Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15\r\nAccept: application/json\r\nAuthorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyXzQyIn0.sig\r\nContent-Length: {}\r\n\r\n{req_body}",
                req_body.len()
            );
            let raw_resp = format!(
                "HTTP/1.1 {status} {}\r\ncontent-type: {}\r\ncontent-length: {}\r\nx-request-id: req_{:08x}\r\nserver: uvicorn\r\n\r\n{body}",
                reason(status),
                if body.starts_with('{') {
                    "application/json"
                } else {
                    "text/plain; charset=utf-8"
                },
                body.len(),
                rng.next()
            );
            let lat = 1 + rng.below(if status >= 500 { 2_500 } else { 180 });
            let mut f = flow(
                id,
                ts,
                FlowKind::Http,
                SocketAddr::new(
                    "127.0.0.1".parse().unwrap(),
                    52_000 + rng.below(9000) as u16,
                ),
                addr("127.0.0.1:8080"),
            );
            f.direction = Direction::Inbound;
            f.host = Some("localhost".into());
            f.http = Some(decode(raw_req.as_bytes(), true, ts, None));
            f.bytes_in = raw_req.len() as u64;
            match i {
                // One still waiting for its response, one cut off.
                7 => {}
                11 => {
                    f.note = Some(
                        "response not seen: 1.2 KB of the server's stream were not captured".into(),
                    );
                    f.end_ms = Some(ts + lat);
                }
                _ => {
                    f.response = Some(decode(raw_resp.as_bytes(), false, ts + lat, Some(method)));
                    f.bytes_out = raw_resp.len() as u64;
                    f.end_ms = Some(ts + lat);
                }
            }
            f.bytes = f.bytes_in + f.bytes_out;
            f.packets = 4 + rng.below(6);
            f
        } else if k < 8 {
            // Outbound TLS.
            let r = loop {
                let r = rng.pick(REMOTES);
                if r.port == 443 && r.proto == Protocol::Tcp {
                    break r;
                }
            };
            let mut f = flow(
                id,
                ts,
                FlowKind::Tls,
                SocketAddr::new(r.ip.parse().unwrap(), 443),
                SocketAddr::new(
                    "10.0.0.2".parse().unwrap(),
                    50_000 + rng.below(15_000) as u16,
                ),
            );
            f.sni = r.host.map(str::to_string);
            f.host = f.sni.clone();
            f.alpn = vec!["h2".into(), "http/1.1".into()];
            f.service = services::classify(r.host, 443, Protocol::Tcp);
            f.bytes_in = 2_000 + rng.below(900_000);
            f.bytes_out = 600 + rng.below(20_000);
            f.bytes = f.bytes_in + f.bytes_out;
            f.end_ms = Some(ts + 30 + rng.below(30_000));
            f
        } else if k < 9 {
            // Postgres: not decoded, first bytes shown.
            let mut f = flow(
                id,
                ts,
                FlowKind::Tcp,
                addr("10.1.2.3:5432"),
                SocketAddr::new(
                    "10.0.0.2".parse().unwrap(),
                    50_000 + rng.below(15_000) as u16,
                ),
            );
            f.host = Some("db.internal".into());
            f.service = services::classify(Some("db.internal"), 5432, Protocol::Tcp);
            f.preview = Some("····user·orders·database·shop·application_name·orders-api··".into());
            f.bytes_in = 300 + rng.below(80_000);
            f.bytes_out = 100 + rng.below(9_000);
            f.bytes = f.bytes_in + f.bytes_out;
            f.end_ms = Some(ts + 5 + rng.below(8_000));
            f
        } else {
            // QUIC.
            let mut f = flow(
                id,
                ts,
                FlowKind::Udp,
                addr("142.251.150.120:443"),
                SocketAddr::new(
                    "10.0.0.2".parse().unwrap(),
                    60_000 + rng.below(5_000) as u16,
                ),
            );
            f.preview = Some("·····QUIC long header (Initial)···".into());
            f.bytes_in = 5_821 + rng.below(1000);
            f.bytes_out = 5_031 + rng.below(1000);
            f.bytes = f.bytes_in + f.bytes_out;
            f.end_ms = Some(ts + 2_000 + rng.below(4_000));
            f
        };
        out.push(f);
    }
    out
}

// ------------------------------------------------------------------- logs

fn log_lines(rng: &mut Rng, i: u64) -> String {
    let t = |off: u64| {
        let ms = BASE + off;
        let s = (ms / 1000) % 60;
        let m = (ms / 60_000) % 60;
        let h = (ms / 3_600_000) % 24;
        format!("2026-12-18T{h:02}:{m:02}:{s:02}.{:03}Z", ms % 1000)
    };
    let ts = t(i * 1_900 + rng.below(800));
    match i % 17 {
        0 => format!(
            r#"{{"timestamp":"{ts}","level":"INFO","target":"orders_api::http","fields":{{"message":"request completed","method":"GET","path":"/api/orders/{}","status":200,"latency_ms":{}}}}}"#,
            1000 + rng.below(80),
            rng.below(40)
        ),
        1 => format!(
            r#"time={ts} level=debug msg="pool checkout" pool=postgres idle=3 in_use={} wait_ms=0"#,
            rng.below(10)
        ),
        2 => format!(
            r#"time={ts} level=warn msg="slow query" duration_ms={} table=orders query="SELECT * FROM orders WHERE status = $1 ORDER BY created_at DESC LIMIT 50""#,
            500 + rng.below(1500)
        ),
        3 => format!(
            r#"{{"timestamp":"{ts}","level":"ERROR","target":"orders_api::payments","fields":{{"message":"stripe charge failed: card_declined (insufficient_funds)","order_id":1044,"attempt":{}}}}}"#,
            1 + rng.below(3)
        ),
        4 => format!(
            "{ts}  INFO orders_api::jobs: reconciled {} orders in {} ms",
            rng.below(400),
            rng.below(900)
        ),
        5 => format!(
            "{ts} TRACE hyper::proto::h1::conn: flushed {} bytes",
            rng.below(4000)
        ),
        6 => format!(
            r#"{{"timestamp":"{ts}","level":"WARN","target":"orders_api::inventory","fields":{{"message":"inventory service answered 502 Bad Gateway; retrying in 250 ms (attempt 2 of 5) for SKU TEA-GREEN-250 on behalf of order 1042 placed by customer cus_9Q2 via the web checkout flow with coupon WINTER25 applied and gift wrapping requested, so the reservation window is extended by 15 minutes","sku":"TEA-GREEN-250"}}}}"#
        ),
        7 => format!(
            r#"{{"timestamp":"{ts}","level":"ERROR","target":"orders_api::reports","fields":{{"message":"export failed: thread 'tokio-runtime-worker' panicked at src/reports/export.rs:212:31:\ncalled `Option::unwrap()` on a `None` value\nstack backtrace:\n   0: orders_api::reports::export::render_csv\n   1: orders_api::reports::export::run\n   2: tokio::runtime::task::harness::poll_future","trace_id":"4bf92f3577b34da6a3ce929d0e0e4736"}}}}"#
        ),
        8 => format!(
            "{ts} DEBUG aws_config::meta::region: resolved region us-east-1 from environment"
        ),
        9 => {
            "    at processTicksAndRejections (node:internal/process/task_queues:95:5)".to_string()
        }
        10 => format!(
            r#"{{"timestamp":"{ts}","level":"INFO","target":"orders_api::http","fields":{{"message":"request completed","method":"POST","path":"/api/orders","status":201,"latency_ms":{}}}}}"#,
            rng.below(90)
        ),
        11 => format!(
            "2026-12-18 09:{:02}:{:02},{:03} - shop.worker - ERROR - could not serialize access due to concurrent update",
            (41 + i / 30) % 60,
            (i * 2) % 60,
            rng.below(1000)
        ),
        12 => format!(
            "[{ts} INFO  orders_api::cache] hit ratio {:.1}% over the last minute",
            60.0 + (rng.below(400) as f64) / 10.0
        ),
        13 => format!(
            r#"time={ts} level=info msg="sqs batch received" queue=orders-events messages={} receive_ms={}"#,
            rng.below(10),
            rng.below(300)
        ),
        14 => "WARNING:root:deprecated config key `listen_addr`, use `listen`".to_string(),
        15 => format!(
            r#"{{"timestamp":"{ts}","level":"FATAL","target":"orders_api","fields":{{"message":"database connection lost, shutting down worker 3"}}}}"#
        ),
        _ => format!(
            "{ts}  INFO orders_api::http: GET /healthz 200 {}µs",
            rng.below(900)
        ),
    }
}

/// `n` log lines in the formats earwig reads (tracing JSON, logfmt, text,
/// env_logger, Python logging, raw), parsed by earwig's own parser. Some
/// are very long and one kind spans several lines.
pub fn logs(pid: u32, n: usize, seed: u64, source: LogSource) -> Vec<LogRecord> {
    let mut rng = Rng(seed);
    (0..n as u64)
        .map(|i| {
            let line = log_lines(&mut rng, i);
            let p = logparse::parse_line(&line);
            LogRecord {
                id: i + 1,
                pid,
                ts_ms: p.ts_ms.unwrap_or(BASE + i * 1_900),
                level: p.level,
                source: if i % 9 == 4 {
                    LogSource::UnifiedLog
                } else {
                    source.clone()
                },
                target: p.target,
                message: p.message,
                fields: p.fields,
                format: p.format,
                raw: p.raw,
            }
        })
        .collect()
}

/// stdout/stderr of a launched command that panicked.
fn worker_logs(pid: u32) -> Vec<LogRecord> {
    let lines: [(&str, bool); 9] = [
        ("   Compiling worker v0.3.1 (/Users/dev/shop/worker)", true),
        (
            "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.21s",
            true,
        ),
        (
            "     Running `target/debug/worker --queue orders-events`",
            true,
        ),
        (
            "2026-12-18T09:41:02.118Z  INFO worker: connected to sqs queue orders-events",
            false,
        ),
        (
            "2026-12-18T09:41:02.240Z  INFO worker: processing batch of 10 messages",
            false,
        ),
        (
            "2026-12-18T09:41:02.611Z  WARN worker::handler: message 7f3a has no order_id; skipping",
            false,
        ),
        ("thread 'main' panicked at src/handler.rs:88:14:", true),
        (
            "called `Result::unwrap()` on an `Err` value: Json(Error(\"missing field `total`\", line: 1, column: 212))",
            true,
        ),
        (
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            true,
        ),
    ];
    lines
        .iter()
        .enumerate()
        .map(|(i, (line, stderr))| {
            let p = logparse::parse_line(line);
            LogRecord {
                id: i as u64 + 1,
                pid,
                ts_ms: p.ts_ms.unwrap_or(BASE + 1_000 + i as u64 * 150),
                level: p.level,
                source: if *stderr {
                    LogSource::Stderr
                } else {
                    LogSource::Stdout
                },
                target: p.target,
                message: p.message,
                fields: p.fields,
                format: p.format,
                raw: p.raw,
            }
        })
        .collect()
}

// --------------------------------------------------------------- sessions

fn export(
    pid: u32,
    name: &str,
    command: &str,
    launched: bool,
    capabilities: Capabilities,
) -> SessionExport {
    SessionExport {
        format: EXPORT_FORMAT.into(),
        schema: SCHEMA_VERSION,
        exported_ms: BASE + 900_000,
        info: SessionInfo {
            session: format!("{pid}-{BASE}"),
            process: ProcessInfo {
                pid,
                name: name.into(),
                command: command.into(),
                path: None,
            },
            launched,
            capabilities,
            earwig_version: "0.1.0".into(),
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
    }
}

/// A full-mode session of a Rust API: traffic, connections, logs, a
/// `sample` profile, 20 heap snapshots growing, leaks and allocation
/// sites. Still running when exported (no exit).
pub fn api_session() -> SessionExport {
    let pid = 81189;
    let mut e = export(
        pid,
        "orders-api",
        "target/debug/orders-api --config config/dev.toml --listen 0.0.0.0:8080 --log-format json",
        false,
        full_caps(),
    );
    e.connections = connections(pid, "orders-api", 140, 7);
    e.flows = flows(pid, 220, 11);
    e.logs = logs(
        pid,
        320,
        13,
        LogSource::File {
            path: "/Users/dev/shop/logs/orders-api.log".into(),
        },
    );
    e.notices = vec![
        Notice {
            level: NoticeLevel::Info,
            message: "packet capture on lo0 and en0".into(),
        },
        Notice {
            level: NoticeLevel::Info,
            message: "reading logs from /Users/dev/shop/logs/orders-api.log".into(),
        },
    ];
    let mut native = sample::profile_from_sample(
        fixture!("profile/sample_rust.txt"),
        pid,
        1000,
        BASE + 60_000,
        2000,
    )
    .unwrap();
    native.id = 1;
    let mut nosym = sample::profile_from_sample(
        fixture!("profile/sample_nosymbols.txt"),
        pid,
        1000,
        BASE + 30_000,
        2000,
    )
    .unwrap();
    nosym.id = 2;
    e.profiles = vec![nosym, native];
    let report = heap::parse_heap(fixture!("profile/heap_msl.txt"));
    let vmmap = heap::parse_vmmap(fixture!("profile/vmmap_summary.txt"));
    e.heap = (0..20u64)
        .map(|i| {
            let mut h =
                heap::snapshot_from_reports(pid, BASE + 10_000 * i, Some(&report), Some(&vmmap));
            h.malloc_bytes = h
                .malloc_bytes
                .map(|b| b + i * 1_048_576 + (i % 3) * 200_000);
            h.physical_footprint = h.physical_footprint.map(|b| b + i * 1_310_720);
            h.id = 10 + i;
            h
        })
        .collect();
    e.leaks = Some(heap::parse_leaks(
        fixture!("profile/leaks_msl.txt"),
        pid,
        BASE + 200_000,
    ));
    e.alloc_sites = Some(
        heap::alloc_sites_from_malloc_history(
            fixture!("profile/malloc_history_calltree.txt"),
            pid,
            BASE + 201_000,
        )
        .unwrap(),
    );
    e
}

/// A reduced-mode session of a Node server: polled connections (shown as
/// Traffic rows too), JSON logs from stdout, a V8 CPU profile and a heap
/// series with a JS heap.
pub fn node_session() -> SessionExport {
    let pid = 5151;
    let mut e = export(
        pid,
        "node",
        "node --inspect=127.0.0.1:9229 server.js",
        false,
        reduced_caps(),
    );
    e.connections = connections(pid, "node", 60, 23);
    e.logs = logs(pid, 80, 29, LogSource::UnifiedLog);
    e.notices = vec![Notice {
        level: NoticeLevel::Warn,
        message: "no log files open; following the unified log (log stream --process 5151)".into(),
    }];
    let cpu: serde_json::Value =
        serde_json::from_str(fixture!("profile/node_cpuprofile.json")).unwrap();
    let mut js = node::profile_from_cpuprofile(&cpu, pid, BASE + 40_000).unwrap();
    js.id = 1;
    e.profiles = vec![js];
    let report = heap::parse_heap(fixture!("profile/heap.txt"));
    e.heap = (0..6u64)
        .map(|i| {
            let mut h = heap::snapshot_from_reports(pid, BASE + 5_000 * i, Some(&report), None);
            h.id = 1 + i;
            h
        })
        .collect();
    e
}

/// A launched command that exited with code 101 after a panic.
pub fn exited_session() -> SessionExport {
    let pid = 90411;
    let mut e = export(
        pid,
        "worker",
        "cargo run --bin worker -- --queue orders-events",
        true,
        reduced_caps(),
    );
    e.logs = worker_logs(pid);
    e.exit = Some(ExitInfo {
        code: Some(101),
        signal: None,
    });
    e
}

/// A session that has received nothing yet.
pub fn empty_session() -> SessionExport {
    export(
        6262,
        "postgres",
        "/opt/homebrew/opt/postgresql@16/bin/postgres -D /opt/homebrew/var/postgresql@16",
        false,
        reduced_caps(),
    )
}
