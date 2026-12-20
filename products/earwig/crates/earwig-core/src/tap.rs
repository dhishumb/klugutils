//! The inbound tap: a plain TCP relay on `127.0.0.1:<port>` that forwards
//! to the app's own port and decodes both directions (HTTP/1.x, h2c,
//! gRPC, with the usual redaction). Requests sent to the tap's address
//! show up in Traffic in full, with headers and bodies, without packet
//! capture, root or any change to the app.
//!
//! Only requests sent to the tap are seen: earwig does not swap ports or
//! redirect anything, so clients that keep using the app's own port go
//! around it. Nothing listens beyond loopback.
//!
//! Plain TCP only (no TLS termination), so it works in every build,
//! without the `proxy` feature. A blocking relay: one accept thread and
//! two threads per connection, at most [`MAX_CONNECTIONS`] at once.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::aging::RecentIds;
use crate::decode::{AppDecoder, Flows, Out, Settings};
use crate::event::TapStatus;
use crate::model::{Direction, Flow, FlowKind, Millis, Protocol, now_ms};
use crate::net::reasm::Chunk;

/// Connections relayed at once; more wait in the listen backlog.
pub const MAX_CONNECTIONS: usize = 256;
/// Exchange ids a connection remembers: well above the exchanges a
/// decoder holds open at once ([`crate::decode::MAX_OPEN`]).
const OPEN_IDS: usize = 4 * crate::decode::MAX_OPEN;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How often blocked threads look at the stop flag.
const TICK: Duration = Duration::from_millis(100);

/// Where the tap's output goes (the session's hub, or a test).
pub(crate) trait TapSink: Send + Sync {
    /// A flow id shared with the session's other sources.
    fn next_id(&self) -> u64;
    fn flow(&self, f: Flow);
    fn status(&self, s: TapStatus);
    /// The tap's own connection to the app, by its local address: the
    /// app sees (and logs) the request as coming from there.
    fn upstream_client(&self, addr: SocketAddr);
}

/// What to tap.
#[derive(Clone, Debug)]
pub(crate) struct TapConfig {
    /// Port to listen on (on 127.0.0.1); 0 picks a free one.
    pub listen_port: u16,
    /// The app's address (on loopback).
    pub upstream: SocketAddr,
    /// The app's pid, stamped on flows.
    pub pid: Option<u32>,
    pub reveal: bool,
}

/// A running tap; [`Tap::stop`] (or drop) ends it and its connections.
pub(crate) struct Tap {
    stop: Arc<AtomicBool>,
    addr: SocketAddr,
    accept: Option<JoinHandle<()>>,
}

struct Shared {
    cfg: TapConfig,
    sink: Arc<dyn TapSink>,
    stop: Arc<AtomicBool>,
    addr: SocketAddr,
    open: AtomicUsize,
    connections: AtomicU64,
    requests: AtomicU64,
    last_status: Mutex<Instant>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Shared {
    fn status(&self, running: bool, error: Option<String>) -> TapStatus {
        TapStatus {
            running,
            listen: Some(self.addr.to_string()),
            upstream: Some(self.cfg.upstream.to_string()),
            connections: self.connections.load(Ordering::Relaxed),
            requests: self.requests.load(Ordering::Relaxed),
            error,
        }
    }

    /// Report progress, at most a few times a second.
    fn report(&self, force: bool) {
        let mut last = self.last_status.lock().unwrap_or_else(|e| e.into_inner());
        if force || last.elapsed() >= Duration::from_millis(300) {
            *last = Instant::now();
            drop(last);
            self.sink.status(self.status(true, None));
        }
    }
}

impl Tap {
    /// Listen and start relaying. Fails when the port is taken.
    pub(crate) fn start(cfg: TapConfig, sink: Arc<dyn TapSink>) -> std::io::Result<Tap> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], cfg.listen_port)))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            cfg,
            sink,
            stop: Arc::clone(&stop),
            addr,
            open: AtomicUsize::new(0),
            connections: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            last_status: Mutex::new(Instant::now()),
            threads: Mutex::new(Vec::new()),
        });
        shared.report(true);
        let accept = thread::Builder::new()
            .name("earwig-tap".into())
            .spawn(move || accept_loop(listener, shared))?;
        Ok(Tap {
            stop,
            addr,
            accept: Some(accept),
        })
    }

    pub(crate) fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stop listening, close every relayed connection (their open
    /// exchanges are reported), and wait for the threads.
    pub(crate) fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.halt();
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((client, peer)) => {
                if shared.open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    // Leave it in the kernel backlog's place: close it so
                    // the client sees a reset instead of hanging.
                    drop(client);
                    continue;
                }
                shared.open.fetch_add(1, Ordering::SeqCst);
                shared.connections.fetch_add(1, Ordering::Relaxed);
                let s = Arc::clone(&shared);
                let h = thread::Builder::new()
                    .name("earwig-tap-conn".into())
                    .spawn(move || {
                        relay(&s, client, peer);
                        s.open.fetch_sub(1, Ordering::SeqCst);
                        s.report(true);
                    });
                match h {
                    Ok(h) => {
                        let mut t = shared.threads.lock().unwrap_or_else(|e| e.into_inner());
                        t.retain(|h| !h.is_finished());
                        t.push(h);
                    }
                    Err(_) => {
                        shared.open.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(25)),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => thread::sleep(TICK),
        }
    }
    drop(listener);
    let threads: Vec<JoinHandle<()>> = shared
        .threads
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain(..)
        .collect();
    for t in threads {
        let _ = t.join();
    }
    shared.sink.status(shared.status(false, None));
}

/// Builds flows for one relayed connection.
struct ConnFlows<'a> {
    shared: &'a Shared,
    client: SocketAddr,
}

impl Flows for ConnFlows<'_> {
    fn new_flow(&mut self, kind: FlowKind, ts: Millis) -> Flow {
        Flow {
            id: self.shared.sink.next_id(),
            ts_ms: ts,
            protocol: Protocol::Tcp,
            // The app's side is local, the tap's client remote, as if
            // the app had been reached directly.
            local: self.shared.cfg.upstream,
            remote: self.client,
            direction: Direction::Inbound,
            kind,
            pid: self.shared.cfg.pid,
            tapped: true,
            ..Flow::default()
        }
    }

    fn named(&mut self, flow: &mut Flow, host: &str) {
        flow.host = Some(host.to_string());
    }
}

/// Decoding state of one connection, shared by its two directions.
struct Decoding {
    dec: Option<AppDecoder>,
    /// Not HTTP, or decoding gave up: relayed only.
    opaque: Option<String>,
    /// The connection carried a flow (it is HTTP, not opaque).
    any_flow: bool,
    /// Exchanges reported, to tell a new one: the last [`OPEN_IDS`]
    /// (a keep-alive connection carries requests for days).
    seen: RecentIds,
    /// Exchanges reported complete (counted once), likewise bounded.
    done: RecentIds,
    bytes_out: u64,
    bytes_in: u64,
    first: Millis,
}

impl Decoding {
    fn new() -> Decoding {
        Decoding {
            dec: None,
            opaque: None,
            any_flow: false,
            seen: RecentIds::new(OPEN_IDS),
            done: RecentIds::new(OPEN_IDS),
            bytes_out: 0,
            bytes_in: 0,
            first: now_ms(),
        }
    }

    fn outputs(&mut self, shared: &Shared, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Flow(f) => {
                    self.any_flow = true;
                    let new = self.seen.insert(f.id);
                    let finished = f.end_ms.is_some() && self.done.insert(f.id);
                    if finished {
                        shared.requests.fetch_add(1, Ordering::Relaxed);
                    }
                    shared.sink.flow(*f);
                    if new || finished {
                        shared.report(finished);
                    }
                }
                Out::Host(_) => {}
                Out::Stopped(why) => {
                    self.opaque = Some(format!("decoding stopped: {why}"));
                    self.dec = None;
                }
            }
        }
    }

    fn feed(&mut self, shared: &Shared, client: SocketAddr, from_client: bool, data: &[u8]) {
        if from_client {
            self.bytes_out += data.len() as u64;
        } else {
            self.bytes_in += data.len() as u64;
        }
        if self.opaque.is_some() {
            return;
        }
        let settings = Settings {
            client_is_local: false,
            outbound: false,
            reveal: shared.cfg.reveal,
            proxied: false,
            decrypted: false,
        };
        if self.dec.is_none() {
            match AppDecoder::detect(settings, from_client, data, false) {
                Some(d) => self.dec = Some(d),
                None => {
                    self.opaque = Some("not HTTP: relayed without decoding".into());
                    return;
                }
            }
        }
        let Some(dec) = self.dec.as_mut() else { return };
        let mut fm = ConnFlows { shared, client };
        let outs = dec.feed(from_client, &Chunk::Data(data.to_vec()), now_ms(), &mut fm);
        self.outputs(shared, outs);
    }

    fn close(&mut self, shared: &Shared, client: SocketAddr) {
        let ts = now_ms();
        if let Some(mut dec) = self.dec.take() {
            let mut fm = ConnFlows { shared, client };
            let outs = dec.close(ts, &mut fm);
            self.outputs(shared, outs);
        }
        if let Some(why) = self.opaque.take()
            && !self.any_flow
            && self.bytes_in + self.bytes_out > 0
        {
            let mut fm = ConnFlows { shared, client };
            let mut f = fm.new_flow(FlowKind::Tcp, self.first);
            f.bytes_out = self.bytes_out;
            f.bytes_in = self.bytes_in;
            f.bytes = self.bytes_in + self.bytes_out;
            f.end_ms = Some(ts);
            f.note = Some(why);
            shared.sink.flow(f);
        }
    }
}

fn connect_upstream(addr: SocketAddr) -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
}

/// Copy one direction, feeding the decoder before forwarding (so a
/// request is always decoded before its response can arrive). Returns on
/// end of stream, an error or stop.
fn pump(
    shared: &Shared,
    dec: &Mutex<Decoding>,
    client: SocketAddr,
    from_client: bool,
    mut src: TcpStream,
    mut dst: TcpStream,
) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                dec.lock().unwrap_or_else(|e| e.into_inner()).feed(
                    shared,
                    client,
                    from_client,
                    &buf[..n],
                );
                if dst.write_all(&buf[..n]).is_err() {
                    // The other side is gone: stop reading this one too.
                    let _ = src.shutdown(Shutdown::Both);
                    break;
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // Pass the end of stream on (half-close), as a direct connection
    // would.
    let _ = dst.shutdown(Shutdown::Write);
}

fn relay(shared: &Shared, client: TcpStream, peer: SocketAddr) {
    let upstream = match connect_upstream(shared.cfg.upstream) {
        Ok(u) => u,
        Err(e) => {
            // Say so in the client's terms: a 502 when it speaks HTTP/1.
            let mut client = client;
            let _ = client.set_read_timeout(Some(Duration::from_millis(500)));
            let msg = format!(
                "earwig tap: cannot reach the app at {}: {e}\n",
                shared.cfg.upstream
            );
            let _ = client.write_all(
                format!(
                    "HTTP/1.1 502 Bad Gateway\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{msg}",
                    msg.len()
                )
                .as_bytes(),
            );
            shared
                .sink
                .status(shared.status(true, Some(msg.trim().to_string())));
            return;
        }
    };
    if let Ok(local) = upstream.local_addr() {
        shared.sink.upstream_client(local);
    }
    let _ = client.set_nodelay(true);
    let _ = upstream.set_nodelay(true);
    for s in [&client, &upstream] {
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(TICK));
    }
    let dec = Mutex::new(Decoding::new());
    let (Ok(c2), Ok(u2)) = (client.try_clone(), upstream.try_clone()) else {
        return;
    };
    thread::scope(|scope| {
        let dec = &dec;
        scope.spawn(move || pump(shared, dec, peer, true, client, upstream));
        pump(shared, dec, peer, false, u2, c2);
    });
    dec.into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .close(shared, peer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[derive(Default)]
    struct Collect {
        ids: AtomicU64,
        flows: Mutex<Vec<Flow>>,
        statuses: Mutex<Vec<TapStatus>>,
        clients: Mutex<Vec<SocketAddr>>,
    }

    impl TapSink for Collect {
        fn next_id(&self) -> u64 {
            self.ids.fetch_add(1, Ordering::Relaxed) + 1
        }
        fn flow(&self, f: Flow) {
            self.flows.lock().unwrap().push(f);
        }
        fn status(&self, s: TapStatus) {
            self.statuses.lock().unwrap().push(s);
        }
        fn upstream_client(&self, addr: SocketAddr) {
            self.clients.lock().unwrap().push(addr);
        }
    }

    impl Collect {
        /// The last version of each flow, by id, in id order.
        fn latest(&self) -> Vec<Flow> {
            let mut by: std::collections::BTreeMap<u64, Flow> = Default::default();
            for f in self.flows.lock().unwrap().iter() {
                by.insert(f.id, f.clone());
            }
            by.into_values().collect()
        }

        fn wait_for(&self, what: impl Fn(&[Flow]) -> bool) -> Vec<Flow> {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let l = self.latest();
                if what(&l) || Instant::now() > deadline {
                    return l;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// A tiny HTTP/1.1 server: keep-alive, answers each request with its
    /// path and the request body's length; `/big` answers 300 KB.
    fn http_server() -> (SocketAddr, mpsc::Sender<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<()>();
        l.set_nonblocking(true).unwrap();
        thread::spawn(move || {
            loop {
                if rx.try_recv().is_ok() {
                    return;
                }
                match l.accept() {
                    Ok((s, _)) => {
                        thread::spawn(move || serve(s));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        (addr, tx)
    }

    fn serve(mut s: TcpStream) {
        s.set_nonblocking(false).unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 65536];
        loop {
            // One request: head, then content-length bytes.
            let head_end = loop {
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                match s.read(&mut tmp) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())?
                })
                .unwrap_or(0);
            while buf.len() < head_end + len {
                match s.read(&mut tmp) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            buf.drain(..head_end + len);
            let path = head.split(' ').nth(1).unwrap_or("/").to_string();
            let body = if path == "/big" {
                "x".repeat(300_000)
            } else if path == "/hangup" {
                return;
            } else {
                format!("{path} got {len}")
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            );
            if s.write_all(resp.as_bytes()).is_err() {
                return;
            }
        }
    }

    fn start(upstream: SocketAddr) -> (Tap, Arc<Collect>) {
        let sink = Arc::new(Collect::default());
        let tap = Tap::start(
            TapConfig {
                listen_port: 0,
                upstream,
                pid: Some(42),
                reveal: false,
            },
            Arc::clone(&sink) as Arc<dyn TapSink>,
        )
        .unwrap();
        (tap, sink)
    }

    /// Read one HTTP/1.1 response with a content-length.
    fn read_response(s: &mut TcpStream) -> (String, Vec<u8>) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 65536];
        let head_end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            let n = s.read(&mut tmp).unwrap();
            assert!(n > 0, "closed early");
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let len: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .map(|v| v.trim().parse().unwrap())
            .unwrap_or(0);
        while buf.len() < head_end + len {
            let n = s.read(&mut tmp).unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
        }
        (head, buf[head_end..head_end + len].to_vec())
    }

    #[test]
    fn a_keep_alive_connection_remembers_a_bounded_number_of_requests() {
        let sink = Arc::new(Collect::default());
        let shared = Shared {
            cfg: TapConfig {
                listen_port: 0,
                upstream: "127.0.0.1:9".parse().unwrap(),
                pid: Some(42),
                reveal: false,
            },
            sink: Arc::clone(&sink) as Arc<dyn TapSink>,
            stop: Arc::default(),
            addr: "127.0.0.1:9".parse().unwrap(),
            open: AtomicUsize::new(0),
            connections: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            last_status: Mutex::new(Instant::now()),
            threads: Mutex::default(),
        };
        let client: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let mut d = Decoding::new();
        // Days of requests on one connection.
        let n = 3 * OPEN_IDS as u64;
        for i in 0..n {
            let req = format!("GET /r{i} HTTP/1.1\r\nhost: localhost\r\n\r\n");
            d.feed(&shared, client, true, req.as_bytes());
            d.feed(
                &shared,
                client,
                false,
                b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok",
            );
            assert!(d.seen.len() <= OPEN_IDS && d.done.len() <= OPEN_IDS);
        }
        assert_eq!(
            shared.requests.load(Ordering::Relaxed),
            n,
            "each counted once"
        );
        assert!(d.any_flow);
        sink.flows.lock().unwrap().clear();
    }

    #[test]
    fn keep_alive_and_large_bodies_are_relayed_and_decoded() {
        let (app, stop_app) = http_server();
        let (tap, sink) = start(app);
        let mut c = TcpStream::connect(tap.addr()).unwrap();
        c.write_all(b"GET /items?id=3 HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer abcdefgh\r\n\r\n")
            .unwrap();
        let (head, body) = read_response(&mut c);
        assert!(head.starts_with("HTTP/1.1 200"));
        assert_eq!(body, b"/items?id=3 got 0");
        // Same connection: a large upload, then a large download.
        let upload = vec![b'u'; 1_000_000];
        c.write_all(
            format!(
                "POST /upload HTTP/1.1\r\nhost: localhost\r\ncontent-length: {}\r\n\r\n",
                upload.len()
            )
            .as_bytes(),
        )
        .unwrap();
        c.write_all(&upload).unwrap();
        let (_, body) = read_response(&mut c);
        assert_eq!(body, b"/upload got 1000000");
        c.write_all(b"GET /big HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .unwrap();
        let (_, body) = read_response(&mut c);
        assert_eq!(body.len(), 300_000);
        drop(c);
        let flows = sink.wait_for(|f| f.len() >= 3 && f.iter().all(|f| f.end_ms.is_some()));
        assert_eq!(flows.len(), 3, "{flows:#?}");
        let get = &flows[0];
        assert!(get.tapped && get.direction == Direction::Inbound);
        assert_eq!(get.local, app);
        assert_eq!(get.pid, Some(42));
        let req = get.http.as_ref().unwrap();
        assert_eq!(req.method.as_deref(), Some("GET"));
        assert_eq!(req.path.as_deref(), Some("/items?id=3"));
        // Redacted, as everywhere.
        let auth = req
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .unwrap();
        assert!(auth.1.contains("redacted"), "{auth:?}");
        assert_eq!(get.response.as_ref().unwrap().status, Some(200));
        let post = &flows[1];
        assert_eq!(post.http.as_ref().unwrap().body_len, Some(1_000_000));
        let big = &flows[2];
        assert_eq!(big.response.as_ref().unwrap().body_len, Some(300_000));
        // The tap's own connection to the app was reported (for dedupe).
        assert_eq!(sink.clients.lock().unwrap().len(), 1);
        tap.stop();
        let st = sink.statuses.lock().unwrap().last().cloned().unwrap();
        assert!(!st.running);
        assert_eq!((st.connections, st.requests), (1, 3));
        let _ = stop_app.send(());
    }

    #[test]
    fn h2c_prior_knowledge_is_decoded() {
        // An echo upstream that answers an h2c client with a SETTINGS
        // frame and one HEADERS response for stream 1.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let app = l.local_addr().unwrap();
        thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut tmp = [0u8; 4096];
            let mut got = Vec::new();
            // Preface (24) + SETTINGS (9) + HEADERS frame.
            while got.len() < 24 + 9 + 9 {
                let n = s.read(&mut tmp).unwrap();
                if n == 0 {
                    return;
                }
                got.extend_from_slice(&tmp[..n]);
            }
            thread::sleep(Duration::from_millis(100));
            // SETTINGS (empty), HEADERS :status 200 (HPACK static 8),
            // END_STREAM | END_HEADERS.
            let mut out = vec![0, 0, 0, 4, 0, 0, 0, 0, 0];
            out.extend_from_slice(&[0, 0, 1, 1, 0x05, 0, 0, 0, 1, 0x88]);
            s.write_all(&out).unwrap();
            let _ = s.read(&mut tmp);
        });
        let (tap, sink) = start(app);
        let mut c = TcpStream::connect(tap.addr()).unwrap();
        let mut req = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        req.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        // HEADERS stream 1: :method GET (2), :scheme http (6), :path / (4),
        // :authority literal "x".
        let block = [0x82, 0x86, 0x84, 0x41, 0x01, b'x'];
        req.extend_from_slice(&[0, 0, block.len() as u8, 1, 0x05, 0, 0, 0, 1]);
        req.extend_from_slice(&block);
        c.write_all(&req).unwrap();
        let mut tmp = [0u8; 64];
        let mut got = 0;
        while got < 19 {
            let n = c.read(&mut tmp).unwrap();
            assert!(n > 0);
            got += n;
        }
        drop(c);
        let flows = sink.wait_for(|f| f.iter().any(|f| f.response.is_some()));
        let f = flows
            .iter()
            .find(|f| f.response.is_some())
            .expect("h2 flow");
        assert_eq!(f.kind, FlowKind::Http2);
        assert_eq!(f.http.as_ref().unwrap().method.as_deref(), Some("GET"));
        assert_eq!(f.response.as_ref().unwrap().status, Some(200));
        assert!(f.tapped);
        tap.stop();
    }

    #[test]
    fn server_disconnect_and_unreachable_app() {
        let (app, stop_app) = http_server();
        let (tap, sink) = start(app);
        // The app hangs up mid-exchange: the client sees end of stream and
        // the flow says no response came.
        let mut c = TcpStream::connect(tap.addr()).unwrap();
        c.write_all(b"GET /hangup HTTP/1.1\r\nhost: x\r\n\r\n")
            .unwrap();
        let mut tmp = [0u8; 16];
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(c.read(&mut tmp).unwrap(), 0);
        drop(c);
        let flows = sink.wait_for(|f| f.iter().any(|f| f.end_ms.is_some()));
        assert!(
            flows[0]
                .note
                .as_deref()
                .is_some_and(|n| n.contains("no response")),
            "{flows:#?}"
        );
        tap.stop();
        let _ = stop_app.send(());

        // Nothing listens upstream: a 502 explains.
        let dead = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let (tap, sink) = start(dead);
        let mut c = TcpStream::connect(tap.addr()).unwrap();
        c.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 502"), "{out}");
        assert!(out.contains("cannot reach the app"));
        assert!(
            sink.statuses
                .lock()
                .unwrap()
                .iter()
                .any(|s| s.error.is_some())
        );
        tap.stop();
    }

    #[test]
    fn client_disconnect_and_clean_shutdown_with_open_connections() {
        let (app, stop_app) = http_server();
        let (tap, sink) = start(app);
        // A client that sends half a request and leaves.
        let mut c = TcpStream::connect(tap.addr()).unwrap();
        c.write_all(b"POST /x HTTP/1.1\r\nhost: x\r\ncontent-length: 100\r\n\r\nabc")
            .unwrap();
        thread::sleep(Duration::from_millis(100));
        drop(c);
        // Idle keep-alive connections stay open while the tap stops.
        let mut idle = TcpStream::connect(tap.addr()).unwrap();
        idle.write_all(b"GET /a HTTP/1.1\r\nhost: x\r\n\r\n")
            .unwrap();
        let _ = read_response(&mut idle);
        let t = Instant::now();
        let addr = tap.addr();
        tap.stop();
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        // The idle connection was closed, and the port is free.
        idle.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut tmp = [0u8; 8];
        assert!(matches!(idle.read(&mut tmp), Ok(0) | Err(_)));
        assert!(TcpListener::bind(addr).is_ok());
        let flows = sink.latest();
        assert!(flows.iter().all(|f| f.end_ms.is_some()), "{flows:#?}");
        assert!(
            flows
                .iter()
                .any(|f| f.http.as_ref().and_then(|h| h.path.as_deref()) == Some("/x"))
        );
        let _ = stop_app.send(());
    }

    #[test]
    fn non_http_is_relayed_opaque() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let app = l.local_addr().unwrap();
        thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut tmp = [0u8; 64];
            let n = s.read(&mut tmp).unwrap();
            s.write_all(&tmp[..n]).unwrap();
        });
        let (tap, sink) = start(app);
        let mut c = TcpStream::connect(tap.addr()).unwrap();
        c.write_all(b"\x00\x01binary").unwrap();
        let mut back = [0u8; 8];
        c.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"\x00\x01binary");
        drop(c);
        let flows = sink.wait_for(|f| !f.is_empty());
        assert_eq!(flows[0].kind, FlowKind::Tcp);
        assert_eq!(flows[0].bytes, 16);
        assert!(flows[0].note.as_deref().unwrap().contains("not HTTP"));
        tap.stop();
    }

    #[test]
    fn port_in_use_is_an_error() {
        let held = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let r = Tap::start(
            TapConfig {
                listen_port: port,
                upstream: "127.0.0.1:9".parse().unwrap(),
                pid: None,
                reveal: false,
            },
            Arc::new(Collect::default()),
        );
        assert!(r.is_err());
    }
}
