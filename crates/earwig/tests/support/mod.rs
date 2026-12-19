//! Data for the screenshot tour: sessions as reopened exports, built from
//! the real fixtures in `earwig-core/tests/fixtures` (lsof, nettop, HTTP,
//! TLS, DNS bytes, `sample`, `heap`, `vmmap`, `leaks`, `malloc_history`,
//! a V8 CPU profile) run through earwig's own parsers, plus generated rows
//! so the tables have dozens to hundreds of entries. Fixed timestamps and
//! a fixed pseudo-random sequence: the same data every run.

#![allow(dead_code)]

use std::net::{IpAddr, SocketAddr};

use earwig_core::aws_ranges::AwsRanges;
use earwig_core::caps::{self, CaptureCheck, ProfileTools};
use earwig_core::net::http::{HttpEvent, HttpHalf};
use earwig_core::net::reasm::Chunk;
use earwig_core::net::{dns, grpc, tls};
use earwig_core::platform::BpfProbe;
use earwig_core::profile::{heap, node, sample};
use earwig_core::{
    AppInfo, Capabilities, ConnState, Connection, Direction, EXPORT_FORMAT, ExitInfo, Flow,
    FlowKind, GrpcCall, HostSource, HttpMessage, Listener, LogRecord, LogSource, Notice,
    NoticeLevel, ProcessFacts, ProcessInfo, Protocol, ProxyStatus, SCHEMA_VERSION, SessionExport,
    SessionInfo, logparse, parse, redact, services,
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

/// Listeners shaped like a real developer's Mac: a few of your own apps
/// (a Python venv server, Rust binaries under `target/`, a vite dev server,
/// one with a very long project name) among developer tools (ollama,
/// podman's gvproxy and vfkit with long command lines, four identical
/// `claude` processes, databases), apps and macOS services. Each one's
/// [`AppInfo`] comes from earwig's own classifier over a fake home folder
/// (see [`listener_specs`]).
pub fn listeners() -> Vec<Listener> {
    listener_specs().iter().flat_map(Spec::listeners).collect()
}

/// One fixture process.
#[derive(Clone, Debug)]
pub struct Spec {
    pub pid: u32,
    pub ports: Vec<u16>,
    pub name: &'static str,
    pub command: String,
    pub exe: Option<String>,
    pub cwd: Option<String>,
    /// Minutes before [`BASE`] it started.
    pub started_min_ago: Option<u64>,
    pub addresses: Vec<IpAddr>,
}

/// The fake home folder of the fixtures.
pub const HOME: &str = "/Users/dev";

/// Project markers in the fake home folder.
const MARKERS: &[&str] = &[
    "/Users/dev/source/python/apiserver/pyproject.toml",
    "/Users/dev/source/poc/signalsreport/Cargo.toml",
    "/Users/dev/source/poc/signalsreport/.git",
    "/Users/dev/source/poc/stocks/Cargo.toml",
    "/Users/dev/shop/orders-api/Cargo.toml",
    "/Users/dev/shop/web/package.json",
    "/Users/dev/source/rust/klugutils/Cargo.toml",
    "/Users/dev/work/customer-onboarding-workflow-orchestration-service/package.json",
    "/Users/dev/shop/worker/Cargo.toml",
];

impl Spec {
    pub fn new(pid: u32, ports: &[u16], name: &'static str, command: &str) -> Spec {
        Spec {
            pid,
            ports: ports.to_vec(),
            name,
            command: command.to_string(),
            exe: None,
            cwd: None,
            started_min_ago: None,
            addresses: vec!["127.0.0.1".parse().unwrap()],
        }
    }

    pub fn exe(mut self, e: &str) -> Spec {
        self.exe = Some(e.to_string());
        self
    }

    pub fn cwd(mut self, c: &str) -> Spec {
        self.cwd = Some(c.to_string());
        self
    }

    pub fn started(mut self, min_ago: u64) -> Spec {
        self.started_min_ago = Some(min_ago);
        self
    }

    pub fn on(mut self, addrs: &[&str]) -> Spec {
        self.addresses = addrs.iter().map(|a| a.parse().unwrap()).collect();
        self
    }

    /// What earwig's classifier makes of it.
    pub fn app(&self) -> AppInfo {
        let exists = |p: &std::path::Path| MARKERS.iter().any(|m| std::path::Path::new(m) == p);
        let mut app = AppInfo::classify(
            &ProcessFacts {
                name: self.name,
                command: &self.command,
                exe: self.exe.as_deref(),
                cwd: self.cwd.as_deref(),
                home: Some(HOME),
            },
            &exists,
        );
        app.started_ms = self.started_min_ago.map(|m| BASE - m * 60_000);
        // What their manifests name them (`Names: Package`).
        app.package = match app.project_root.as_deref() {
            Some("/Users/dev/source/python/apiserver") => Some("api-server".into()),
            Some("/Users/dev/shop/web") => Some("@shop/storefront".into()),
            Some("/Users/dev/shop/orders-api") => Some("orders-api".into()),
            _ => None,
        };
        app
    }

    pub fn listeners(&self) -> Vec<Listener> {
        let app = self.app();
        self.ports
            .iter()
            .map(|&port| Listener {
                port,
                pid: self.pid,
                name: self.name.into(),
                command: self.command.clone(),
                addresses: self.addresses.clone(),
                app: Some(app.clone()),
            })
            .collect()
    }
}

/// The processes of [`listeners`].
pub fn listener_specs() -> Vec<Spec> {
    let any = ["0.0.0.0", "::"];
    let podman = "/opt/homebrew/Cellar/podman/6.1.4/libexec/podman";
    let mut v = vec![
        // Your projects.
        Spec::new(
            75435,
            &[8000],
            "python3.13",
            "/Users/dev/source/python/apiserver/.venv/bin/python3 server.py",
        )
        .exe("/opt/homebrew/Cellar/python@3.13/3.13.5/Frameworks/Python.framework/Versions/3.13/Resources/Python.app/Contents/MacOS/Python")
        .cwd("/Users/dev/source/python/apiserver")
        .started(12),
        Spec::new(
            81189,
            &[8080, 9100],
            "orders-api",
            "target/debug/orders-api --config config/dev.toml --listen 0.0.0.0:8080 --log-format json --metrics-listen 127.0.0.1:9100 --otlp-endpoint http://localhost:4317",
        )
        .exe("/Users/dev/shop/orders-api/target/debug/orders-api")
        .cwd("/Users/dev/shop/orders-api")
        .started(45)
        .on(&["0.0.0.0"]),
        Spec::new(
            9020,
            &[5173],
            "node",
            "node /Users/dev/shop/web/node_modules/.bin/vite --port 5173",
        )
        .cwd("/Users/dev/shop/web")
        .started(40),
        Spec::new(92655, &[7890], "stock-portal", "./target/release/stock-portal")
            .exe("/Users/dev/source/poc/stocks/target/release/stock-portal")
            .cwd("/Users/dev/source/poc/stocks")
            .started(180),
        Spec::new(
            44120,
            &[3001],
            "node",
            "node --enable-source-maps dist/server.js",
        )
        .cwd("/Users/dev/work/customer-onboarding-workflow-orchestration-service")
        .started(600),
        Spec::new(
            1269,
            &[7880],
            "signals-portal",
            "/Users/dev/source/poc/signalsreport/target/release/signals-portal",
        )
        .exe("/Users/dev/source/poc/signalsreport/target/release/signals-portal")
        .cwd("/")
        .started(4_000),
        // Developer tools and services.
        Spec::new(1266, &[11434], "ollama", "/opt/homebrew/opt/ollama/bin/ollama serve")
            .exe("/opt/homebrew/Cellar/ollama/0.13.0/bin/ollama")
            .cwd("/opt/homebrew/var"),
        Spec::new(1276, &[11435], "aalpaca", "/Users/dev/.aalpaca/bin/aalpaca serve")
            .exe("/Users/dev/.aalpaca/bin/aalpaca")
            .cwd("/Users/dev/.aalpaca"),
        Spec::new(
            1519,
            &[8888, 59401],
            "gvproxy",
            &format!("{podman}/gvproxy -mtu 1500 -ssh-port 59401 -listen-vfkit unixgram:///var/folders/fq/zpkg70ld3wzcy3qx5tr11cmw0000gn/T/podman/podman-machine-default-gvproxy.sock -forward-sock /Users/dev/.local/share/containers/podman/machine/podman.sock -forward-dest /run/podman/podman.sock -forward-user root -forward-identity /Users/dev/.local/share/containers/podman/machine/machine -pid-file /var/folders/fq/zpkg70ld3wzcy3qx5tr11cmw0000gn/T/podman/gvproxy.pid"),
        )
        .exe(&format!("{podman}/gvproxy"))
        .on(&any),
        Spec::new(
            1648,
            &[62541],
            "vfkit",
            &format!("{podman}/vfkit --cpus 4 --memory 8192 --bootloader efi,variable-store=/Users/dev/.local/share/containers/podman/machine/applehv/efi-bl-podman-machine-default,create --device virtio-blk,path=/Users/dev/.local/share/containers/podman/machine/applehv/podman-machine-default-arm64.raw --device virtio-rng --device virtio-vsock,port=1025,socketURL=/var/folders/fq/T/podman/podman-machine-default.sock,listen --restful-uri tcp://localhost:62541"),
        )
        .exe(&format!("{podman}/vfkit")),
        Spec::new(
            7917,
            &[44000],
            "Podman Desktop",
            "/Applications/Podman Desktop.app/Contents/MacOS/Podman Desktop",
        )
        .exe("/Applications/Podman Desktop.app/Contents/MacOS/Podman Desktop")
        .cwd("/"),
        Spec::new(
            6262,
            &[5432],
            "postgres",
            "/opt/homebrew/opt/postgresql@16/bin/postgres -D /opt/homebrew/var/postgresql@16",
        )
        .on(&any),
        Spec::new(7311, &[6379], "redis-server", "redis-server *:6379").on(&any),
        // Apps.
        Spec::new(
            36530,
            &[7679],
            "Google Drive",
            "/Applications/Google Drive.app/Contents/MacOS/Google Drive --auto_restart_count=1 --first_auto_restart_timestamp=1997680 --single_process --parent_version=135.0.1.0",
        )
        .exe("/Applications/Google Drive.app/Contents/MacOS/Google Drive")
        .cwd("/"),
        Spec::new(4410, &[57621], "Spotify", "/Applications/Spotify.app/Contents/MacOS/Spotify")
            .exe("/Applications/Spotify.app/Contents/MacOS/Spotify")
            .on(&any),
        // macOS.
        Spec::new(
            710,
            &[5000, 7000],
            "ControlCenter",
            "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
        )
        .exe("/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter")
        .on(&any),
        Spec::new(588, &[49152], "rapportd", "").on(&any),
    ];
    // Four identical AI CLI sessions, each working in another project.
    for (pid, port, cwd) in [
        (3002, 49483, "/Users/dev/source/poc/signalsreport"),
        (82500, 51461, "/Users/dev/source/poc/stocks"),
        (73408, 54818, "/Users/dev/source/rust/klugutils"),
        (54068, 65192, "/Users/dev/source/rust"),
    ] {
        v.push(
            Spec::new(pid, &[port], "claude", "claude")
                .exe("/Users/dev/.local/share/claude/versions/2.1.3")
                .cwd(cwd),
        );
    }
    v
}

/// Only macOS and an app listen: none of your projects.
pub fn system_only_listeners() -> Vec<Listener> {
    listener_specs()
        .iter()
        .filter(|s| matches!(s.name, "ControlCenter" | "rapportd" | "Google Drive"))
        .flat_map(Spec::listeners)
        .collect()
}

/// The fixture plus `n` more of your projects (a long list that
/// scrolls).
pub fn many_listeners(n: u32) -> Vec<Listener> {
    let mut v = listeners();
    for i in 0..n {
        let s = Spec::new(
            20_000 + i,
            &[(10_000 + i) as u16],
            "node",
            &format!("node /Users/dev/svc/svc-{i:02}/server.js"),
        )
        .cwd(&format!("/Users/dev/svc/svc-{i:02}"))
        .started(u64::from(1000 + i));
        v.extend(s.listeners());
    }
    v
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

// ---------------------------------------------------- HTTP/2 and gRPC

fn pb_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A protobuf field: varint (wire type 0).
fn pb_num(field: u64, v: u64, out: &mut Vec<u8>) {
    pb_varint(field << 3, out);
    pb_varint(v, out);
}

/// A protobuf field: length-delimited (wire type 2).
fn pb_len(field: u64, b: &[u8], out: &mut Vec<u8>) {
    pb_varint((field << 3) | 2, out);
    pb_varint(b.len() as u64, out);
    out.extend_from_slice(b);
}

/// An HTTP/2 header block as earwig's decoder turns it into a message:
/// pseudo-headers into method, path and status, the rest as headers,
/// credentials redacted.
fn h2_message(is_request: bool, ts: u64, fields: &[(&str, &str)], body: &str) -> HttpMessage {
    let mut m = HttpMessage {
        is_request,
        version: "HTTP/2".into(),
        ts_ms: ts,
        complete: true,
        body_len: Some(body.len() as u64),
        body_preview: (!body.is_empty()).then(|| body.to_string()),
        ..HttpMessage::default()
    };
    for (k, v) in fields {
        match *k {
            ":method" if is_request => m.method = Some(v.to_string()),
            ":path" if is_request => m.path = Some(v.to_string()),
            ":status" if !is_request => m.status = v.parse().ok(),
            _ => m.headers.push((k.to_string(), v.to_string())),
        }
    }
    m.head_bytes = fields
        .iter()
        .map(|(k, v)| (k.len() + v.len()) as u64 / 2)
        .sum();
    m.redacted = redact::redact_headers(&mut m.headers);
    m
}

/// A gRPC call: messages split and decoded without a schema by earwig's
/// own gRPC code, status from the trailers.
#[allow(clippy::too_many_arguments)]
fn grpc_call(
    path: &str,
    authority: &str,
    auth: Option<&str>,
    ts: u64,
    took: u64,
    request: &[u8],
    response: &[u8],
    status: u32,
    message: Option<&str>,
) -> (HttpMessage, HttpMessage, GrpcCall) {
    let frame = |b: &[u8]| {
        let mut f = vec![0u8];
        f.extend_from_slice(&(b.len() as u32).to_be_bytes());
        f.extend_from_slice(b);
        f
    };
    let mut up = grpc::Splitter::new(None);
    up.feed(&frame(request), ts);
    let mut down = grpc::Splitter::new(None);
    if !response.is_empty() {
        down.feed(&frame(response), ts + took);
    }
    let mut req_fields = vec![
        (":method", "POST"),
        (":scheme", "http"),
        (":path", path),
        (":authority", authority),
        ("content-type", "application/grpc"),
        ("te", "trailers"),
        ("grpc-timeout", "5S"),
        ("user-agent", "grpc-rust/0.12 tonic"),
    ];
    if let Some(a) = auth {
        req_fields.push(("authorization", a));
    }
    let req = h2_message(true, ts, &req_fields, "");
    let mut resp = h2_message(
        false,
        ts + took,
        &[(":status", "200"), ("content-type", "application/grpc")],
        "",
    );
    let status_s = status.to_string();
    resp.trailers.push(("grpc-status".into(), status_s));
    if let Some(m) = message {
        resp.trailers
            .push(("grpc-message".into(), m.replace(' ', "%20")));
    }
    let (service, method) = grpc::split_path(path).unwrap();
    let call = GrpcCall {
        service,
        method,
        status: Some(status),
        message: message.map(str::to_string),
        request_count: up.count,
        response_count: down.count,
        request_bytes: up.bytes,
        response_bytes: down.bytes,
        requests: up.messages,
        responses: down.messages,
        ..GrpcCall::default()
    };
    (req, resp, call)
}

fn h2_flow(id: u64, ts: u64, kind: FlowKind, remote: &str, local: &str, pid: u32) -> Flow {
    Flow {
        id,
        connection_id: Some(id),
        ts_ms: ts,
        protocol: Protocol::Tcp,
        local: addr(local),
        remote: addr(remote),
        direction: Direction::Outbound,
        kind,
        pid: Some(pid),
        ..Flow::default()
    }
}

/// Cleartext HTTP/2 (h2c) the orders API sends to its inventory service:
/// two gRPC calls (one fails) and a plain HTTP/2 request on the same
/// connection, as packet capture decodes them.
pub fn h2c_flows(pid: u32, first_id: u64, ts: u64) -> Vec<Flow> {
    let mut out = Vec::new();
    let remote = "10.1.2.7:50051";
    let local = "10.0.0.2:61022";
    let host = "inventory.internal";

    // Reserve(sku, qty, order{id}) -> {reserved, reservation_id, expires}
    let mut order = Vec::new();
    pb_len(1, b"ord_1042", &mut order);
    pb_num(2, 1_797_587_366, &mut order);
    let mut req = Vec::new();
    pb_len(1, b"TEA-GREEN-250", &mut req);
    pb_num(2, 2, &mut req);
    pb_len(3, &order, &mut req);
    let mut resp = Vec::new();
    pb_num(1, 2, &mut resp);
    pb_len(2, b"res_7781", &mut resp);
    resp.push((3 << 3) | 1); // fixed64
    resp.extend_from_slice(&1_797_587_666_000u64.to_le_bytes());
    let (q, r, call) = grpc_call(
        "/inventory.v1.Inventory/Reserve",
        "inventory.internal:50051",
        None,
        ts,
        14,
        &req,
        &resp,
        0,
        None,
    );
    let mut f = h2_flow(first_id, ts, FlowKind::Grpc, remote, local, pid);
    f.stream_id = Some(1);
    f.host = Some(host.into());
    f.bytes_out = q.head_bytes + req.len() as u64 + 5;
    f.bytes_in = r.head_bytes + resp.len() as u64 + 5;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 14);
    (f.http, f.response, f.grpc) = (Some(q), Some(r), Some(call));
    out.push(f);

    // A failing lookup: NOT_FOUND with a message.
    let mut req = Vec::new();
    pb_len(1, b"MUG-STONE-XL", &mut req);
    let (q, r, call) = grpc_call(
        "/inventory.v1.Inventory/GetItem",
        "inventory.internal:50051",
        None,
        ts + 900,
        3,
        &req,
        &[],
        5,
        Some("sku MUG-STONE-XL not found"),
    );
    let mut f = h2_flow(first_id + 1, ts + 900, FlowKind::Grpc, remote, local, pid);
    f.stream_id = Some(3);
    f.host = Some(host.into());
    f.bytes_out = q.head_bytes + req.len() as u64 + 5;
    f.bytes_in = r.head_bytes + 40;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 903);
    (f.http, f.response, f.grpc) = (Some(q), Some(r), Some(call));
    out.push(f);

    // Plain HTTP/2 on the same connection (the service's health check).
    let q = h2_message(
        true,
        ts + 1_800,
        &[
            (":method", "GET"),
            (":scheme", "http"),
            (":path", "/healthz?verbose=1"),
            (":authority", "inventory.internal:50051"),
            ("accept", "application/json"),
        ],
        "",
    );
    let body = r#"{"status":"serving","checks":{"db":"ok","cache":"ok"}}"#;
    let r = h2_message(
        false,
        ts + 1_806,
        &[
            (":status", "200"),
            ("content-type", "application/json"),
            ("content-length", "54"),
        ],
        body,
    );
    let mut f = h2_flow(
        first_id + 2,
        ts + 1_800,
        FlowKind::Http2,
        remote,
        local,
        pid,
    );
    f.stream_id = Some(5);
    f.host = Some(host.into());
    f.bytes_out = q.head_bytes;
    f.bytes_in = r.head_bytes + body.len() as u64;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 1_806);
    (f.http, f.response) = (Some(q), Some(r));
    out.push(f);
    out
}

/// HTTPS of a program launched with "Decrypt HTTPS", as earwig's proxy
/// decodes it: AWS STS over HTTP/1.1, GitHub over HTTP/2, a Pub/Sub gRPC
/// call, a host that refused earwig's certificate (tunnelled), and a plain
/// `http://` request through the proxy. Credentials redacted.
pub fn proxied_flows(pid: u32, ts: u64) -> Vec<Flow> {
    let mut out = Vec::new();
    let local = |port: u16| format!("127.0.0.1:{port}");
    let proxied = |mut f: Flow, host: &str, decrypted: bool| {
        f.proxied = true;
        f.decrypted = decrypted;
        f.host = Some(host.into());
        f.service = services::classify(Some(host), f.remote.port(), Protocol::Tcp);
        f
    };

    // AWS STS, HTTP/1.1 (the AWS CLI's `sts get-caller-identity`).
    let req_body = "Action=GetCallerIdentity&Version=2011-06-15";
    let raw_req = format!(
        "POST / HTTP/1.1\r\nHost: sts.us-east-1.amazonaws.com\r\nUser-Agent: aws-cli/2.22.4 md/Botocore#1.35.70\r\nContent-Type: application/x-www-form-urlencoded; charset=utf-8\r\nX-Amz-Date: 20261218T094120Z\r\nX-Amz-Security-Token: IQoJb3JpZ2luX2VjEJr//////////wEaCXVzLWVhc3QtMSJHMEUCIQD3exampleexampleexampleexampleexampleexample\r\nAuthorization: AWS4-HMAC-SHA256 Credential=ASIAEXAMPLEEXAMPLE/20261218/us-east-1/sts/aws4_request, SignedHeaders=content-type;host;x-amz-date;x-amz-security-token, Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7\r\nContent-Length: {}\r\n\r\n{req_body}",
        req_body.len()
    );
    let resp_body = "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><GetCallerIdentityResult><Arn>arn:aws:sts::123456789012:assumed-role/dev/sync</Arn><UserId>AROAEXAMPLE:sync</UserId><Account>123456789012</Account></GetCallerIdentityResult></GetCallerIdentityResponse>";
    let raw_resp = format!(
        "HTTP/1.1 200 OK\r\nx-amzn-RequestId: 6f1d4c2e-9a8b-4c7d-8e6f-5a4b3c2d1e0f\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{resp_body}",
        resp_body.len()
    );
    let mut q = decode(raw_req.as_bytes(), true, ts, None);
    q.redacted = redact::redact_headers(&mut q.headers);
    let r = decode(raw_resp.as_bytes(), false, ts + 212, Some("POST"));
    let mut f = h2_flow(
        1,
        ts,
        FlowKind::Http,
        "52.94.236.248:443",
        &local(52_110),
        pid,
    );
    f.bytes_out = raw_req.len() as u64;
    f.bytes_in = raw_resp.len() as u64;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 212);
    (f.http, f.response) = (Some(q), Some(r));
    out.push(proxied(f, "sts.us-east-1.amazonaws.com", true));

    // GitHub REST over HTTP/2.
    let q = h2_message(
        true,
        ts + 1_400,
        &[
            (":method", "GET"),
            (":scheme", "https"),
            (":path", "/repos/acme/shop/releases/latest"),
            (":authority", "api.github.com"),
            ("accept", "application/vnd.github+json"),
            (
                "authorization",
                "Bearer ghp_exampleexampleexampleexampleexample01",
            ),
            ("x-github-api-version", "2022-11-28"),
            ("user-agent", "sync/0.4 node"),
        ],
        "",
    );
    let body = r#"{"tag_name":"v2.14.0","name":"Winter release","published_at":"2026-12-17T16:02:11Z","assets":[{"name":"shop-v2.14.0.tar.gz","size":48213377}]}"#;
    let r = h2_message(
        false,
        ts + 1_590,
        &[
            (":status", "200"),
            ("content-type", "application/json; charset=utf-8"),
            ("etag", "W/\"9a1f0c\""),
            (
                "set-cookie",
                "_octo=GH1.1.1234567890.1797586880; Path=/; Secure",
            ),
            ("x-ratelimit-remaining", "4987"),
        ],
        body,
    );
    let mut f = h2_flow(
        2,
        ts + 1_400,
        FlowKind::Http2,
        "140.82.121.6:443",
        &local(52_114),
        pid,
    );
    f.stream_id = Some(1);
    f.bytes_out = q.head_bytes;
    f.bytes_in = r.head_bytes + body.len() as u64;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 1_590);
    (f.http, f.response) = (Some(q), Some(r));
    out.push(proxied(f, "api.github.com", true));

    // Google Pub/Sub Publish over gRPC.
    let mut msg = Vec::new();
    pb_len(1, br#"{"order":1042,"event":"reserved"}"#, &mut msg);
    let mut attrs = Vec::new();
    pb_len(1, b"source", &mut attrs);
    pb_len(2, b"sync", &mut attrs);
    pb_len(2, &attrs, &mut msg);
    let mut req = Vec::new();
    pb_len(1, b"projects/acme-shop/topics/orders", &mut req);
    pb_len(2, &msg, &mut req);
    let mut resp = Vec::new();
    pb_len(1, b"11223344556677", &mut resp);
    let (mut q, r, call) = grpc_call(
        "/google.pubsub.v1.Publisher/Publish",
        "pubsub.googleapis.com",
        Some("Bearer ya29.a0AfB_byExampleExampleExampleExampleExample"),
        ts + 2_700,
        88,
        &req,
        &resp,
        0,
        None,
    );
    for (k, v) in &mut q.headers {
        if k == ":scheme" {
            *v = "https".into();
        }
    }
    let mut f = h2_flow(
        3,
        ts + 2_700,
        FlowKind::Grpc,
        "142.250.74.170:443",
        &local(52_120),
        pid,
    );
    f.stream_id = Some(1);
    f.bytes_out = q.head_bytes + req.len() as u64 + 5;
    f.bytes_in = r.head_bytes + resp.len() as u64 + 5;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 2_788);
    (f.http, f.response, f.grpc) = (Some(q), Some(r), Some(call));
    out.push(proxied(f, "pubsub.googleapis.com", true));

    // A client that pins its certificate: tunnelled, not decrypted.
    let mut f = h2_flow(
        4,
        ts + 3_900,
        FlowKind::Tls,
        "93.184.215.14:443",
        &local(52_131),
        pid,
    );
    f.sni = Some("pinned.example.com".into());
    f.alpn = vec!["h2".into()];
    f.bytes_out = 1_204;
    f.bytes_in = 5_380;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 4_310);
    f.note = Some(
        "the client refused earwig's certificate (it may pin certificates); \
         tunnelled without decryption"
            .into(),
    );
    out.push(proxied(f, "pinned.example.com", false));

    // Plain http:// through the proxy.
    let raw_req = "GET /feeds/rates.json?api_key=k_live_example1234567890 HTTP/1.1\r\nHost: rates.example.net\r\nAccept: */*\r\n\r\n";
    let body = r#"{"base":"EUR","rates":{"USD":1.0842,"GBP":0.8571}}"#;
    let raw_resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut q = decode(raw_req.as_bytes(), true, ts + 5_000, None);
    if let Some(p) = q.path.as_deref().and_then(redact::redact_target) {
        q.path = Some(p);
        q.redacted = true;
    }
    let r = decode(raw_resp.as_bytes(), false, ts + 5_061, Some("GET"));
    let mut f = h2_flow(
        5,
        ts + 5_000,
        FlowKind::Http,
        "203.0.113.40:80",
        &local(52_140),
        pid,
    );
    f.bytes_out = raw_req.len() as u64;
    f.bytes_in = raw_resp.len() as u64;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + 5_061);
    (f.http, f.response) = (Some(q), Some(r));
    out.push(proxied(f, "rates.example.net", false));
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
                access: None,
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
    // Each stream in order, as a session reads it: the panic's
    // continuation lines take its level.
    let mut out_p = logparse::LineParser::new();
    let mut err_p = logparse::LineParser::new();
    lines
        .iter()
        .enumerate()
        .map(|(i, (line, stderr))| {
            let p = if *stderr {
                err_p.parse(line)
            } else {
                out_p.parse(line)
            };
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
                access: None,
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
        proxy: None,
        overview: None,
        tap: None,
        in_process: None,
        resources: Vec::new(),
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
    let after = e.flows.iter().map(|f| f.ts_ms).max().unwrap_or(BASE) + 800;
    e.flows.extend(h2c_flows(pid, 1_000, after));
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

/// A command launched with "Decrypt HTTPS" (reduced mode): its traffic
/// through earwig's proxy, and the proxy's status. Exported while running.
pub fn proxied_session() -> SessionExport {
    let pid = 7070;
    let mut e = export(pid, "sync", "node sync.js --once", true, reduced_caps());
    e.flows = proxied_flows(pid, BASE + 20_000);
    e.connections = connections(pid, "sync", 6, 31);
    e.notices = vec![Notice {
        level: NoticeLevel::Warn,
        message: "pinned.example.com refused earwig's certificate: tunnelled without decryption \
                  (add --proxy-passthrough pinned.example.com to stop trying)"
            .into(),
    }];
    let mut proxy = ProxyStatus::default();
    proxy.running = true;
    proxy.address = Some("127.0.0.1:18443".into());
    proxy.ca_cert = Some("~/Library/Application Support/earwig/ca/ca.pem".into());
    proxy.ca_name = Some("earwig local CA (dev-mac)".into());
    proxy.connections = 5;
    proxy.decrypted = 3;
    proxy.tunnelled = 1;
    proxy.rejected_hosts = vec!["pinned.example.com".into()];
    e.proxy = Some(proxy);
    e
}

/// One AWS API call through earwig's proxy, decoded and redacted as the
/// proxy does it. `target`: the `X-Amz-Target` header (JSON protocol).
#[allow(clippy::too_many_arguments)]
fn aws_call(
    pid: u32,
    id: u64,
    ts: u64,
    ms: u64,
    host: &str,
    remote: &str,
    (method, path, target, attempt): (&str, &str, Option<&str>, &str),
    body: &str,
    (status, resp_headers, resp_body): (u16, &[(&str, &str)], &str),
) -> Flow {
    let service = host.split('.').next().unwrap_or("");
    let signing = match service {
        "bedrock-runtime" => "bedrock",
        s if s.ends_with("-s3") || host.contains(".s3.") => "s3",
        s => s,
    };
    let region = host
        .split('.')
        .find(|p| p.matches('-').count() == 2)
        .unwrap_or("us-east-1");
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Boto3/1.35.70 md/Botocore#1.35.70 ua/2.0 os/macos#24.1.0 lang/python#3.12.7\r\nX-Amz-Date: 20261218T094120Z\r\namz-sdk-invocation-id: 4c0ffee0-{id:04}-4c7d-8e6f-5a4b3c2d1e0f\r\namz-sdk-request: {attempt}\r\nAuthorization: AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20261218/{region}/{signing}/aws4_request, SignedHeaders=host;x-amz-date, Signature=fe5f80f77d5fa3beca038a248ff027d0445342fe2855ddc963176630326f1024\r\n"
    );
    if let Some(t) = target {
        head.push_str(&format!(
            "X-Amz-Target: {t}\r\nContent-Type: application/x-amz-json-1.0\r\n"
        ));
    } else if body.starts_with('{') {
        head.push_str("Content-Type: application/json\r\n");
    }
    let raw_req = format!("{head}Content-Length: {}\r\n\r\n{body}", body.len());
    let mut rh = String::new();
    for (k, v) in resp_headers {
        rh.push_str(&format!("{k}: {v}\r\n"));
    }
    let raw_resp = format!(
        "HTTP/1.1 {status} X\r\nx-amzn-RequestId: {id:08x}-1d4c-4e9a-8b7c-{:012x}\r\n{rh}Content-Length: {}\r\n\r\n{resp_body}",
        id * 7919,
        resp_body.len()
    );
    let mut q = decode(raw_req.as_bytes(), true, ts, None);
    q.redacted = redact::redact_headers(&mut q.headers);
    let r = decode(raw_resp.as_bytes(), false, ts + ms, Some(method));
    let mut f = h2_flow(
        id,
        ts,
        FlowKind::Http,
        remote,
        &format!("127.0.0.1:{}", 53_000 + id),
        pid,
    );
    f.bytes_out = raw_req.len() as u64;
    f.bytes_in = raw_resp.len() as u64;
    f.bytes = f.bytes_in + f.bytes_out;
    f.end_ms = Some(ts + ms);
    (f.http, f.response) = (Some(q), Some(r));
    f.proxied = true;
    f.decrypted = true;
    f.host = Some(host.into());
    f.service = services::classify(Some(host), 443, Protocol::Tcp);
    f
}

/// An agent worker's AWS calls through earwig's proxy: Bedrock Converse,
/// DynamoDB (a query, a throttled write and its retry, a failed
/// condition), S3 (a miss and a write), SQS, a Lambda that raised, and
/// STS. Shapes follow the AWS API references; ids are made up.
pub fn aws_flows(pid: u32, ts: u64) -> Vec<Flow> {
    let ddb = "dynamodb.us-east-1.amazonaws.com";
    let ddb_ip = "52.94.0.10:443";
    let bedrock = "bedrock-runtime.us-east-1.amazonaws.com";
    let model = "/model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/converse";
    vec![
        aws_call(
            pid,
            1,
            ts,
            212,
            "sts.amazonaws.com",
            "52.94.236.248:443",
            ("POST", "/", None, "attempt=1; max=3"),
            "Action=GetCallerIdentity&Version=2011-06-15",
            (
                200,
                &[("Content-Type", "text/xml")],
                "<GetCallerIdentityResponse><GetCallerIdentityResult><Arn>arn:aws:iam::123456789012:user/agent</Arn><Account>123456789012</Account></GetCallerIdentityResult><ResponseMetadata><RequestId>01234567-89ab-cdef-0123-456789abcdef</RequestId></ResponseMetadata></GetCallerIdentityResponse>",
            ),
        ),
        aws_call(
            pid,
            2,
            ts + 400,
            38,
            ddb,
            ddb_ip,
            (
                "POST",
                "/",
                Some("DynamoDB_20120810.Query"),
                "attempt=1; max=3",
            ),
            r##"{"TableName":"Runs","IndexName":"by-flow","KeyConditionExpression":"#f = :f AND startedAt > :t","ExpressionAttributeNames":{"#f":"flowId"},"ExpressionAttributeValues":{":f":{"S":"react-agent"},":t":{"N":"1797586000"}},"Limit":25,"ReturnConsumedCapacity":"TOTAL"}"##,
            (
                200,
                &[("Content-Type", "application/x-amz-json-1.0")],
                r#"{"ConsumedCapacity":{"CapacityUnits":2.5,"TableName":"Runs"},"Count":12,"Items":[],"ScannedCount":12}"#,
            ),
        ),
        aws_call(
            pid,
            3,
            ts + 900,
            1_840,
            bedrock,
            "52.95.120.4:443",
            ("POST", model, None, "attempt=1; max=3"),
            r#"{"messages":[{"role":"user","content":[{"text":"Plan the next step for run r-1042."}]}],"inferenceConfig":{"maxTokens":512}}"#,
            (
                200,
                &[("Content-Type", "application/json")],
                r#"{"metrics":{"latencyMs":1790},"output":{"message":{"content":[{"text":"Fetch the order, then call the pricing tool."}],"role":"assistant"}},"stopReason":"end_turn","usage":{"inputTokens":412,"outputTokens":96,"totalTokens":508}}"#,
            ),
        ),
        aws_call(
            pid,
            4,
            ts + 2_800,
            24,
            ddb,
            ddb_ip,
            (
                "POST",
                "/",
                Some("DynamoDB_20120810.PutItem"),
                "attempt=1; max=3",
            ),
            r#"{"TableName":"Steps","Item":{"runId":{"S":"r-1042"},"step":{"N":"3"}},"ConditionExpression":"attribute_not_exists(step)"}"#,
            (
                400,
                &[("Content-Type", "application/x-amz-json-1.0")],
                r#"{"__type":"com.amazonaws.dynamodb.v20120810#ProvisionedThroughputExceededException","message":"The level of configured provisioned throughput for the table was exceeded."}"#,
            ),
        ),
        aws_call(
            pid,
            5,
            ts + 2_890,
            31,
            ddb,
            ddb_ip,
            (
                "POST",
                "/",
                Some("DynamoDB_20120810.PutItem"),
                "attempt=2; max=3",
            ),
            r#"{"TableName":"Steps","Item":{"runId":{"S":"r-1042"},"step":{"N":"3"}},"ConditionExpression":"attribute_not_exists(step)"}"#,
            (200, &[("Content-Type", "application/x-amz-json-1.0")], "{}"),
        ),
        aws_call(
            pid,
            6,
            ts + 3_000,
            22,
            ddb,
            ddb_ip,
            (
                "POST",
                "/",
                Some("DynamoDB_20120810.UpdateItem"),
                "attempt=1; max=3",
            ),
            r##"{"TableName":"Runs","Key":{"runId":{"S":"r-1042"}},"UpdateExpression":"SET #s = :s","ConditionExpression":"#s = :running","ExpressionAttributeNames":{"#s":"status"},"ExpressionAttributeValues":{":s":{"S":"done"},":running":{"S":"running"}}}"##,
            (
                400,
                &[("Content-Type", "application/x-amz-json-1.0")],
                r#"{"__type":"com.amazonaws.dynamodb.v20120810#ConditionalCheckFailedException","message":"The conditional request failed"}"#,
            ),
        ),
        aws_call(
            pid,
            7,
            ts + 3_200,
            61,
            "agent-artifacts.s3.us-east-1.amazonaws.com",
            "16.182.40.1:443",
            ("GET", "/runs/r-1042/plan.json", None, "attempt=1; max=3"),
            "",
            (
                404,
                &[("Content-Type", "application/xml")],
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>NoSuchKey</Code><Message>The specified key does not exist.</Message><Key>runs/r-1042/plan.json</Key><RequestId>4442587FB7D0A2F9</RequestId></Error>",
            ),
        ),
        aws_call(
            pid,
            8,
            ts + 3_300,
            95,
            "agent-artifacts.s3.us-east-1.amazonaws.com",
            "16.182.40.1:443",
            ("PUT", "/runs/r-1042/plan.json", None, "attempt=1; max=3"),
            r#"{"steps":["fetch order","price"]}"#,
            (200, &[("ETag", "\"9b2cf535f27731c974343645a3985328\"")], ""),
        ),
        aws_call(
            pid,
            9,
            ts + 3_500,
            18,
            "sqs.us-east-1.amazonaws.com",
            "52.46.130.2:443",
            (
                "POST",
                "/",
                Some("AmazonSQS.SendMessage"),
                "attempt=1; max=3",
            ),
            r#"{"QueueUrl":"https://sqs.us-east-1.amazonaws.com/123456789012/agent-events","MessageBody":"{\"run\":\"r-1042\",\"step\":3}"}"#,
            (
                200,
                &[("Content-Type", "application/x-amz-json-1.0")],
                r#"{"MD5OfMessageBody":"51b0a325...","MessageId":"5fea7756-0ea4-451a-a703-a558b933e274"}"#,
            ),
        ),
        aws_call(
            pid,
            10,
            ts + 3_700,
            870,
            "lambda.us-east-1.amazonaws.com",
            "3.5.10.1:443",
            (
                "POST",
                "/2015-03-31/functions/price-quote/invocations",
                None,
                "attempt=1; max=3",
            ),
            r#"{"sku":"A-1042","qty":2}"#,
            (
                200,
                &[
                    ("X-Amz-Function-Error", "Unhandled"),
                    ("X-Amz-Executed-Version", "$LATEST"),
                ],
                r#"{"errorMessage":"KeyError: 'currency'","errorType":"KeyError"}"#,
            ),
        ),
    ]
}

/// A Python agent worker launched with "Decrypt HTTPS": its AWS calls.
pub fn aws_session() -> SessionExport {
    let pid = 4242;
    let mut e = export(
        pid,
        "python3.12",
        "python3 -m agent.worker --queue agent-events",
        true,
        reduced_caps(),
    );
    e.flows = aws_flows(pid, BASE + 30_000);
    let mut proxy = ProxyStatus::default();
    proxy.running = true;
    proxy.address = Some("127.0.0.1:18443".into());
    proxy.connections = e.flows.len() as u64;
    proxy.decrypted = e.flows.len() as u64;
    e.proxy = Some(proxy);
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
