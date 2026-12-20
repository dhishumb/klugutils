//! Memory soak: drives the core with generated input, days of events
//! compressed into a minute or two, and prints the allocator's bytes in
//! use per subsystem. Nothing here needs the network, privileges or a
//! window; the tap stage relays over loopback only.
//!
//! ```sh
//! cargo test -p earwig-core --lib soak_ -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `SOAK_DAYS` (default 2), `SOAK_RPS` (requests a second, default 5) and
//! `SOAK_LPS` (log lines a second, default 10) set the load. Each stage
//! is its own test so they can be run one at a time; run them with one
//! test thread so no other test's allocations count.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::decode::{AppDecoder, Flows, Out, Settings};
use crate::event::{Event, NoticeLevel};
use crate::model::*;
use crate::net::reasm::Chunk;
use crate::session::hub::Hub;
use crate::session::logs::LineSink;

const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// Bytes the allocator has handed out and not had back (every zone).
#[cfg(target_os = "macos")]
pub(crate) fn heap_in_use() -> usize {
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

/// Bytes the allocator has handed out and not had back: glibc's
/// `mallinfo2` (2.33 and later), small blocks plus mapped ones.
#[cfg(not(target_os = "macos"))]
pub(crate) fn heap_in_use() -> usize {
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

fn mb(b: i64) -> String {
    format!("{:.1} MB", b as f64 / 1e6)
}

fn env_f(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub(crate) struct Load {
    pub days: f64,
    pub rps: u64,
    pub lps: u64,
}

pub(crate) fn load() -> Load {
    Load {
        days: env_f("SOAK_DAYS", 2.0),
        rps: env_f("SOAK_RPS", 5.0) as u64,
        lps: env_f("SOAK_LPS", 10.0) as u64,
    }
}

fn report(stage: &str, what: &str, base: usize) {
    let now = heap_in_use();
    println!(
        "SOAK {stage:<16} {what:<34} in use {:>9}",
        mb(now as i64 - base as i64)
    );
}

pub(crate) fn hub() -> Arc<Hub> {
    let info = crate::event::SessionInfo {
        session: "soak".into(),
        process: ProcessInfo {
            pid: 4242,
            name: "server".into(),
            command: "server --port 8000".into(),
            path: None,
        },
        launched: false,
        capabilities: crate::caps::capabilities(),
        earwig_version: "soak".into(),
    };
    let o = crate::SessionOptions::default();
    Arc::new(Hub::new(info, o.max_connections, o.max_flows, o.max_logs))
}

/// Flow ids and endpoints for decoded flows, as the proxy's are.
pub(crate) struct Ids<'a>(&'a AtomicU64, SocketAddr);

impl Flows for Ids<'_> {
    fn new_flow(&mut self, kind: FlowKind, ts: Millis) -> Flow {
        Flow {
            id: self.0.fetch_add(1, Ordering::Relaxed),
            kind,
            ts_ms: ts,
            local: SocketAddr::from(([127, 0, 0, 1], 50_000)),
            remote: self.1,
            proxied: true,
            decrypted: true,
            ..Flow::default()
        }
    }
    fn named(&mut self, f: &mut Flow, host: &str) {
        f.host = Some(host.to_string());
    }
}

/// A JSON body of about `n` bytes that changes with `i`.
pub(crate) fn json_body(i: u64, n: usize) -> String {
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

pub(crate) fn request(i: u64) -> Vec<u8> {
    let body = json_body(i, 1536);
    format!(
        "POST /api/items/{i} HTTP/1.1\r\nHost: api.internal.example\r\nContent-Type: application/json\r\nUser-Agent: soak/1.0\r\nAccept: */*\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

pub(crate) fn response(i: u64) -> Vec<u8> {
    let body = json_body(i + 7, 4096);
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Request-Id: req-{i}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

pub(crate) fn log_line(i: u64) -> String {
    format!(
        "{{\"ts\":\"2026-12-19T10:00:00Z\",\"level\":\"info\",\"target\":\"app::http\",\"msg\":\"handled request {i}\",\"method\":\"POST\",\"path\":\"/api/items/{i}\",\"status\":200,\"ms\":{},\"user\":\"u{}\"}}",
        i % 97,
        i % 1000
    )
}

/// One simulated second of a busy app: `rps` exchanges over keep-alive
/// connections (one per `conns`), `lps` log lines, a connection row.
pub(crate) struct Day {
    ids: AtomicU64,
    decs: Vec<Option<AppDecoder>>,
    sink: LineSink,
    n: u64,
    lines: u64,
    conn: u64,
}

impl Day {
    pub(crate) fn new() -> Day {
        Day {
            ids: AtomicU64::new(1),
            decs: (0..8).map(|_| None).collect(),
            sink: LineSink::new(LogSource::Stdout),
            n: 0,
            lines: 0,
            conn: 0,
        }
    }

    pub(crate) fn second(&mut self, hub: &Hub, t: Millis, l: &Load) {
        let remote = SocketAddr::from(([10, 0, 0, 7], 443));
        let settings = Settings {
            client_is_local: true,
            outbound: true,
            reveal: false,
            proxied: true,
            decrypted: true,
        };
        for _ in 0..l.rps {
            self.n += 1;
            let slot = (self.n % self.decs.len() as u64) as usize;
            // A connection lasts an hour, then the client opens another.
            if self.n.is_multiple_of(l.rps.max(1) * 3600) {
                self.decs[slot] = None;
            }
            let dec = self.decs[slot].get_or_insert_with(|| AppDecoder::http1(settings));
            let mut fm = Ids(&self.ids, remote);
            let mut outs = dec.feed(true, &Chunk::Data(request(self.n)), t, &mut fm);
            outs.extend(dec.feed(false, &Chunk::Data(response(self.n)), t + 12, &mut fm));
            for o in outs {
                if let Out::Flow(f) = o {
                    hub.emit(Event::Flow(f));
                }
            }
        }
        for _ in 0..l.lps {
            self.lines += 1;
            self.sink.line(hub, 4242, &log_line(self.lines));
        }
        self.conn += 1;
        hub.emit(Event::Connection(Connection {
            id: self.conn,
            pid: 4242,
            process: "server".into(),
            protocol: Protocol::Tcp,
            local: SocketAddr::from(([127, 0, 0, 1], 40_000 + (self.conn % 20_000) as u16)),
            remote: SocketAddr::new(
                IpAddr::V4(Ipv4Addr::from(0x0a00_0000 + (self.conn % 50_000) as u32)),
                443,
            ),
            host: Some(format!("svc-{}.example", self.conn % 500)),
            host_source: Some(HostSource::Dns),
            service: None,
            state: ConnState::Closed,
            direction: Direction::Outbound,
            bytes_in: Some(5000),
            bytes_out: Some(2000),
            first_seen_ms: t,
            last_seen_ms: t,
            closed_ms: Some(t),
        }));
        if t.is_multiple_of(HOUR_MS) {
            hub.notice(NoticeLevel::Info, format!("hourly notice at {t}"));
        }
    }
}

/// Hub tables with a subscriber that keeps up (a shown window): what a
/// session holds after days of a busy app.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_hub_tables() {
    let l = load();
    let base = heap_in_use();
    let hub = hub();
    let rx = hub.subscribe();
    let mut day = Day::new();
    let end = (l.days * DAY_MS as f64) as u64;
    let mut t = 0;
    while t < end {
        day.second(&hub, t, &l);
        while rx.try_recv().is_ok() {}
        t += 1000;
        if t % (6 * HOUR_MS) == 0 {
            let g = hub.lock();
            let (c, f, lg) = (g.connections.len(), g.flows.len(), g.logs.len());
            drop(g);
            report(
                "hub_tables",
                &format!("day {:.2} c={c} f={f} l={lg}", t as f64 / DAY_MS as f64),
                base,
            );
        }
    }
    hub.sweep_for_soak(t);
    report("hub_tables", "after sweep", base);
}

/// A subscriber nobody drains (a hidden window before the fix): what an
/// hour of a busy app adds to its channel.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_hub_backlog() {
    let l = load();
    let hub = hub();
    let rx = hub.subscribe();
    let mut day = Day::new();
    // Fill the tables first so the backlog is what an hour adds.
    let mut t = 0;
    while t < HOUR_MS {
        day.second(&hub, t, &l);
        while rx.try_recv().is_ok() {}
        t += 1000;
    }
    let base = heap_in_use();
    while t < 2 * HOUR_MS {
        day.second(&hub, t, &l);
        t += 1000;
    }
    report("hub_backlog", "one hour not drained", base);
    let mut n = 0u64;
    while rx.try_recv().is_ok() {
        n += 1;
    }
    report("hub_backlog", &format!("after draining {n} events"), base);
}

/// Heap snapshots and profiles at their caps.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_profiles() {
    let hub = hub();
    let base = heap_in_use();
    for i in 0..1000u64 {
        hub.emit(Event::HeapSnapshot(Box::new(heap_snapshot(i))));
    }
    report("profiles", "1000 heap snapshots (400 types)", base);
    let base = heap_in_use();
    for i in 0..50u64 {
        hub.emit(Event::ProfileSample(Box::new(profile(i))));
    }
    report("profiles", "50 profiles (2000 fns, 6000 nodes)", base);
}

pub(crate) fn heap_snapshot(i: u64) -> HeapSnapshot {
    HeapSnapshot {
        pid: 4242,
        ts_ms: i * 30_000,
        physical_footprint: Some(100 << 20),
        malloc_bytes: Some(60 << 20),
        malloc_count: Some(400_000),
        by_type: (0..400)
            .map(|k| HeapTypeStat {
                name: format!("malloc in server::module{k}::Type{k}::alloc"),
                module: Some("server".into()),
                count: 100 + k,
                bytes: 6400 + k * 64,
                kind: Some("Rust".into()),
            })
            .collect(),
        id: i + 1,
        source: ProfileSource::MallocTools,
        footprint_peak: Some(120 << 20),
        size_classes: (0..32)
            .map(|k| SizeClass {
                size: 16 << (k % 12),
                count: 1000,
            })
            .collect(),
        zones: Vec::new(),
        regions: (0..40)
            .map(|k| VmRegion {
                name: format!("Region {k}"),
                virtual_bytes: 1 << 20,
                resident_bytes: 1 << 19,
                dirty_bytes: 1 << 19,
                regions: 2,
            })
            .collect(),
        js_heap: None,
        python: None,
        notes: Vec::new(),
    }
}

pub(crate) fn profile(i: u64) -> ProfileSample {
    fn tree(depth: u32, fan: u32, n: &mut u32) -> CallNode {
        *n += 1;
        let mut c = CallNode::leaf(
            "server",
            &format!("server::module{}::function_{}", *n % 300, *n),
            100,
        );
        c.namespace = Some(format!("server::module{}", *n % 300));
        if depth > 0 {
            c.children = (0..fan).map(|_| tree(depth - 1, fan, n)).collect();
        }
        c
    }
    let mut n = 0;
    // 1 + 3 + 9 + ... (depth 8, fan 3): about 9800 nodes.
    let root = tree(7, 3, &mut n);
    ProfileSample {
        pid: 4242,
        ts_ms: i * 10_000,
        duration_ms: 10_000,
        interval_us: 1000,
        sample_count: 10_000,
        functions: (0..2000)
            .map(|k| FunctionTime {
                module: "server".into(),
                function: format!("server::module{}::function_{k}", k % 300),
                self_samples: 5,
                total_samples: 10,
                self_us: 5000,
                total_us: 10_000,
                namespace: Some(format!("server::module{}", k % 300)),
                source: Some(format!("module{}.rs:{k}", k % 300)),
                sample_count: 10_000,
                waiting: false,
                missing_symbols: false,
                origin: None,
            })
            .collect(),
        call_tree: Some(root),
        id: i + 1,
        source: ProfileSource::Sample,
        process: Some("server".into()),
        threads: 8,
        waiting_samples: 0,
        missing_symbol_samples: 0,
        modules: Vec::new(),
        images: Vec::new(),
        warnings: Vec::new(),
        partial: false,
        timelines: Vec::new(),
        timelines_shed: false,
        untimed_reason: None,
    }
}

/// The connection tracker over two days: a short-lived child process
/// every 10 s (a build watcher, a worker pool), a sniffed DNS name a
/// minute.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_tracker() {
    use crate::parse::NettopSocket;
    use crate::session::conns::Tracker;
    let l = load();
    let base = heap_in_use();
    let mut tr = Tracker::new(None);
    let end = (l.days * DAY_MS as f64) as u64;
    let mut t = 0;
    let mut pid = 10_000u32;
    while t < end {
        if t.is_multiple_of(10_000) {
            pid += 1;
        }
        let s = NettopSocket {
            pid,
            protocol: Protocol::Tcp,
            local: SocketAddr::from(([127, 0, 0, 1], 50_000)),
            remote: SocketAddr::from(([10, 1, 2, 3], 443)),
            state: ConnState::Established,
            bytes_in: Some(1),
            bytes_out: Some(1),
        };
        let _ = tr.update(&[s], t, |_| None, |p| format!("worker process {p}"));
        if t.is_multiple_of(60_000) {
            let ip = IpAddr::V4(Ipv4Addr::from(0x0b00_0000 + (t / 60_000) as u32));
            let _ = tr.set_dns_name(ip, &format!("host-{}.cdn.example.com", t / 60_000), t);
        }
        t += 500;
    }
    report(
        "tracker",
        &format!("{} pids, {} names", pid - 10_000, tr.soak_sizes()),
        base,
    );
    tr.sweep_for_soak(t);
    report("tracker", "after sweep", base);
}

/// What one long-lived keep-alive connection keeps per request it
/// carried: the in-process decoder (interposer messages).
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_inproc_keepalive() {
    use crate::inproc::proto::{encode, encode_open, parse};
    use crate::inproc::receiver::{Decoder, Sink};
    struct Count(AtomicU64);
    impl Sink for Count {
        fn next_flow_id(&self) -> u64 {
            self.0.fetch_add(1, Ordering::Relaxed) + 1
        }
        fn skip(&self, _: SocketAddr, _: SocketAddr) -> bool {
            false
        }
        fn opened(
            &self,
            _: u32,
            _: SocketAddr,
            _: SocketAddr,
            _: Direction,
            _: Millis,
        ) -> Option<u64> {
            Some(1)
        }
        fn closed(&self, _: u64, _: u64, _: u64, _: Millis) {}
        fn named(&self, _: u64, _: &str, _: HostSource) {}
        fn flow(&self, _: Flow) {}
        fn hello(&self, _: u32, _: u32, _: &str) {}
        fn drops(&self, _: u32, _: u64, _: u64) {}
        fn service(&self, _: Option<&str>, _: SocketAddr) -> Option<Service> {
            None
        }
    }
    let mut d = Decoder::new(Arc::new(Count(AtomicU64::new(0))), false);
    let p = encode_open(
        1,
        "127.0.0.1:8000".parse().unwrap(),
        "127.0.0.1:50000".parse().unwrap(),
    );
    d.handle(parse(&encode(2, 7, 1, 0, 0, 0, p.len() as u32, &p)).unwrap());
    let req = b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n";
    let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let (mut o_in, mut o_out) = (0u64, 0u64);
    let base = heap_in_use();
    let n = 200_000u64;
    for i in 1..=n {
        d.handle(parse(&encode(3, 7, 1, 0, 0, o_in, req.len() as u32, req)).unwrap());
        o_in += req.len() as u64;
        d.handle(parse(&encode(3, 7, 1, 1, 0, o_out, resp.len() as u32, resp)).unwrap());
        o_out += resp.len() as u64;
        if i % 50_000 == 0 {
            report("inproc_conn", &format!("{i} requests, still open"), base);
        }
    }
}

/// The same through the tap, over loopback: one keep-alive client.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_tap_keepalive() {
    use crate::tap::{Tap, TapConfig, TapSink};
    struct Count(AtomicU64);
    impl TapSink for Count {
        fn next_id(&self) -> u64 {
            self.0.fetch_add(1, Ordering::Relaxed) + 1
        }
        fn flow(&self, _: Flow) {}
        fn status(&self, _: crate::event::TapStatus) {}
        fn upstream_client(&self, _: SocketAddr) {}
    }
    // The app: answers every request on a keep-alive connection.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let app = l.local_addr().unwrap();
    std::thread::spawn(move || {
        let Ok((mut s, _)) = l.accept() else { return };
        let mut buf = [0u8; 65536];
        let mut pending = Vec::new();
        loop {
            let n = match s.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            pending.extend_from_slice(&buf[..n]);
            while let Some(i) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                pending.drain(..i + 4);
                if s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .is_err()
                {
                    return;
                }
            }
        }
    });
    let tap = Tap::start(
        TapConfig {
            listen_port: 0,
            upstream: app,
            pid: None,
            reveal: false,
        },
        Arc::new(Count(AtomicU64::new(0))),
    )
    .unwrap();
    let mut c = TcpStream::connect(tap.addr()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let base = heap_in_use();
    let n = 100_000u64;
    let batch = 50;
    let mut tmp = [0u8; 65536];
    let one = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".len();
    let mut i = 0;
    while i < n {
        let mut out = Vec::new();
        for _ in 0..batch {
            out.extend_from_slice(b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n");
        }
        c.write_all(&out).unwrap();
        let mut got = 0;
        while got < one * batch {
            let k = c.read(&mut tmp).unwrap();
            assert!(k > 0);
            got += k;
        }
        i += batch as u64;
        if i % 50_000 == 0 {
            report("tap_conn", &format!("{i} requests, still open"), base);
        }
    }
    drop(c);
    tap.stop();
}

/// A launched program that prints a progress bar (`\r`, no newline) for
/// a long time: what the stdout reader holds.
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_pipe_without_newline() {
    struct Progress {
        left: usize,
        peak: Arc<Mutex<usize>>,
        base: usize,
    }
    impl Read for Progress {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let now = heap_in_use().saturating_sub(self.base);
            let mut p = self.peak.lock().unwrap();
            *p = (*p).max(now);
            drop(p);
            if self.left == 0 {
                return Ok(0);
            }
            let line = b"downloading  42% [=========>          ] 1.2 MB/s\r";
            let n = buf.len().min(self.left).min(line.len());
            buf[..n].copy_from_slice(&line[..n]);
            self.left -= n;
            Ok(n)
        }
    }
    let hub = hub();
    let peak = Arc::new(Mutex::new(0));
    let base = heap_in_use();
    let r = Progress {
        left: 64 << 20,
        peak: Arc::clone(&peak),
        base,
    };
    crate::session::logs::run_pipe(Arc::clone(&hub), 4242, LogSource::Stdout, r);
    println!(
        "SOAK {:<16} {:<34} peak    {:>9}",
        "pipe_line",
        "64 MB of \\r progress, no \\n",
        mb(*peak.lock().unwrap() as i64)
    );
    report("pipe_line", "after EOF (one line stored)", base);
}

/// How much a set of request ids costs per id (the shape of the tap's,
/// the in-process decoder's and the CLI's "seen" sets).
#[test]
#[ignore = "soak: run by hand (see the module docs)"]
fn soak_id_sets() {
    let base = heap_in_use();
    let mut s = std::collections::HashSet::new();
    for i in 0..864_000u64 {
        s.insert(i);
    }
    report("id_set", "864k ids in a set (before)", base);
    drop(s);
    // What the CLI and the tap keep now: the last 16 384.
    let base = heap_in_use();
    let mut s = crate::aging::RecentIds::new(16_384);
    for i in 0..864_000u64 {
        s.insert(i);
    }
    report("id_set", "864k ids, last 16384 kept", base);
    drop(s);
}
