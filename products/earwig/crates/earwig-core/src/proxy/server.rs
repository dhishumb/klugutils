//! The proxy server: one accept thread and one thread per client
//! connection, no async runtime.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::server::{Acceptor, ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ClientConfig, RootCertStore, ServerConfig};

use super::ProxyOptions;
use super::ca::LocalCa;
use super::relay::{Endpoint, relay};
use crate::aging::AgedSet;
use crate::decode::{AppDecoder, Flows, Out, Settings};
use crate::event::{NoticeLevel, ProxyStatus};
use crate::model::{Direction, Flow, FlowKind, Millis, Protocol, now_ms};
use crate::net::reasm::Chunk;
use crate::services;

/// Longest request head (CONNECT or plain HTTP) read from a client.
const MAX_HEAD: usize = 64 * 1024;
/// Time allowed for a client's first request, a TLS handshake, or an
/// upstream connect.
const STEP_TIMEOUT: Duration = Duration::from_secs(15);
/// Socket reads block at most this long, so stop is noticed.
const POLL: Duration = Duration::from_millis(200);
/// Hosts remembered as refusing earwig's certificate.
const MAX_REJECTED: usize = 256;

/// What the proxy reports.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProxyEvent {
    /// A new or updated flow (upsert by id). `local` is the client's end
    /// of its connection to the proxy, `remote` the upstream server.
    Flow(Box<Flow>),
    Notice(NoticeLevel, String),
    /// Counters or state changed.
    Status(ProxyStatus),
}

struct Shared {
    opts: ProxyOptions,
    /// Name each client connection's process (standalone proxies, whose
    /// clients are arbitrary programs).
    attribute: bool,
    addr: SocketAddr,
    ca: LocalCa,
    upstream: Arc<ClientConfig>,
    ids: Arc<AtomicU64>,
    events: Mutex<Sender<ProxyEvent>>,
    stop: AtomicBool,
    active: AtomicUsize,
    status: Mutex<ProxyStatus>,
    /// Hosts whose client refused earwig's certificate (warned once).
    /// Bounded, and each goes a day after it was last refused.
    rejected: Mutex<AgedSet<String>>,
}

impl Shared {
    fn send(&self, e: ProxyEvent) {
        let _ = self
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(e);
    }

    fn notice(&self, level: NoticeLevel, msg: String) {
        self.send(ProxyEvent::Notice(level, msg));
    }

    fn status(&self) -> MutexGuard<'_, ProxyStatus> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bump(&self, f: impl FnOnce(&mut ProxyStatus)) {
        let s = {
            let mut s = self.status();
            f(&mut s);
            s.clone()
        };
        self.send(ProxyEvent::Status(s));
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn next_id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    /// Let go of refused hosts not refused again for a day, from the set
    /// and from the status (which says so with a new status).
    fn forget_rejected(&self, now: Millis) {
        let mut r = self.rejected.lock().unwrap_or_else(|e| e.into_inner());
        if r.sweep(now) == 0 {
            return;
        }
        // Lock order: refused hosts, then the status (as nowhere else
        // holds the status while taking the refused hosts).
        self.bump(|s| s.rejected_hosts.retain(|h| r.peek(h).is_some()));
    }
}

/// A running proxy. Dropping it (or [`Proxy::stop`]) closes the listener
/// and every relayed connection, and joins their threads.
pub struct Proxy {
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    workers: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy")
            .field("addr", &self.shared.addr)
            .finish_non_exhaustive()
    }
}

/// Serves the CA's leaf certificate for whatever name the client asked.
#[derive(Debug)]
struct Leaf(Arc<CertifiedKey>);

impl ResolvesServerCert for Leaf {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

/// rustls with *ring*. rustls 0.23.48 deprecated this provider because
/// it lacks post-quantum key exchange; the alternative (aws-lc-rs) needs
/// cmake and a much heavier C build for every consumer of earwig-core.
/// For a local debugging proxy classical X25519/P-256 is acceptable;
/// revisit when ring gains ML-KEM.
#[allow(deprecated)]
pub(super) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The system's root certificates (DER), as rustls-native-certs finds
/// them; empty on failure.
pub(crate) fn system_roots() -> Vec<CertificateDer<'static>> {
    rustls_native_certs::load_native_certs().certs
}

impl Proxy {
    /// Load or create the CA, write the CA bundle, and listen on
    /// `127.0.0.1:opts.port`. Flow ids come from `ids`, so they can share
    /// a numbering with packet capture.
    pub fn start(
        opts: ProxyOptions,
        ids: Arc<AtomicU64>,
    ) -> Result<(Proxy, Receiver<ProxyEvent>), String> {
        Proxy::start_with(opts, ids, false)
    }

    /// [`Proxy::start`], optionally naming each client's process on its
    /// flows ([`Flow::pid`], [`Flow::process`]) with a socket lookup per
    /// client connection.
    pub(crate) fn start_with(
        opts: ProxyOptions,
        ids: Arc<AtomicU64>,
        attribute: bool,
    ) -> Result<(Proxy, Receiver<ProxyEvent>), String> {
        let dir = opts.ca_dir();
        let ca = LocalCa::load_or_create(&dir)?;
        let native = if opts.system_roots {
            system_roots()
        } else {
            Vec::new()
        };
        let mut roots = RootCertStore::empty();
        let (added, _) = roots.add_parsable_certificates(native.iter().cloned());
        if opts.system_roots && added == 0 {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let extra: Vec<CertificateDer<'static>> = opts
            .extra_roots
            .iter()
            .map(|d| CertificateDer::from(d.clone()))
            .collect();
        roots.add_parsable_certificates(extra.iter().cloned());
        let mut bundle_roots = native;
        bundle_roots.extend(extra);
        let bundle = ca.write_bundle(&bundle_roots)?;
        let upstream = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();

        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, opts.port)))
            .map_err(|e| format!("cannot listen on 127.0.0.1:{}: {e}", opts.port))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let status = ProxyStatus {
            running: true,
            address: Some(addr.to_string()),
            ca_cert: Some(ca.cert_path().display().to_string()),
            ca_bundle: Some(bundle.display().to_string()),
            ca_name: Some(ca.common_name().to_string()),
            ca_created: ca.created,
            passthrough: opts.passthrough.clone(),
            ..ProxyStatus::default()
        };
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            opts,
            attribute,
            addr,
            ca,
            upstream: Arc::new(upstream),
            ids,
            events: Mutex::new(tx),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            status: Mutex::new(status.clone()),
            rejected: Mutex::new(AgedSet::new(MAX_REJECTED)),
        });
        shared.send(ProxyEvent::Status(status));
        let workers: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
        let (s, w) = (Arc::clone(&shared), Arc::clone(&workers));
        let accept = thread::Builder::new()
            .name("earwig-proxy".into())
            .spawn(move || accept_loop(listener, s, w))
            .map_err(|e| e.to_string())?;
        Ok((
            Proxy {
                shared,
                accept: Some(accept),
                workers,
            },
            rx,
        ))
    }

    /// The listening address (always on 127.0.0.1).
    pub fn addr(&self) -> SocketAddr {
        self.shared.addr
    }

    pub fn status(&self) -> ProxyStatus {
        self.shared.status().clone()
    }

    /// The accept loop's ten-minute sweep of refused hosts, at `now`.
    #[cfg(test)]
    pub(crate) fn forget_rejected_at(&self, now: Millis) {
        self.shared.forget_rejected(now);
    }

    pub fn ca(&self) -> &LocalCa {
        &self.shared.ca
    }

    /// Per-process variables that route an app through this proxy (see
    /// [`super::env_vars`]).
    pub fn env_vars(&self) -> Vec<(String, String)> {
        super::env_vars(
            self.shared.addr,
            &self.shared.ca.cert_path(),
            &self.shared.ca.bundle_path(),
        )
    }

    /// Client connections being relayed now.
    pub fn active_connections(&self) -> usize {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Stop listening, end every relayed connection and join the threads
    /// (each notices within a fraction of a second).
    pub fn stop(&mut self) {
        if self.accept.is_none() {
            return;
        }
        self.shared.stop.store(true, Ordering::Release);
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
        let handles: Vec<_> = self
            .workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for h in handles {
            let _ = h.join();
        }
        self.shared.bump(|s| s.running = false);
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    workers: Arc<Mutex<Vec<JoinHandle<()>>>>,
) {
    // Idle leaves are let go now and then, so a proxy nobody uses holds
    // none after a day (LocalCa::forget_unused).
    let mut swept = Instant::now();
    while !shared.stopping() {
        if swept.elapsed() >= Duration::from_secs(600) {
            shared.ca.forget_unused();
            shared.forget_rejected(now_ms());
            swept = Instant::now();
        }
        match listener.accept() {
            Ok((sock, peer)) => {
                // Loopback only (the listener is too, but be explicit).
                if !peer.ip().is_loopback() {
                    continue;
                }
                let _ = sock.set_nonblocking(false);
                if shared.active.load(Ordering::Acquire) >= shared.opts.max_connections {
                    let mut sock = sock;
                    let _ = sock.write_all(
                        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                shared.active.fetch_add(1, Ordering::AcqRel);
                let s = Arc::clone(&shared);
                let spawned = thread::Builder::new()
                    .name("earwig-proxy-conn".into())
                    .spawn(move || {
                        handle(sock, peer, &s);
                        s.active.fetch_sub(1, Ordering::AcqRel);
                    });
                match spawned {
                    Ok(h) => {
                        let mut w = workers.lock().unwrap_or_else(|e| e.into_inner());
                        w.retain(|h| !h.is_finished());
                        w.push(h);
                    }
                    Err(_) => {
                        shared.active.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// A parsed request head.
struct Head {
    method: String,
    target: String,
    version: String,
    headers: Vec<(String, String)>,
    /// Bytes read after the head.
    rest: Vec<u8>,
}

impl Head {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn find_end(b: &[u8]) -> Option<usize> {
    b.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Read until `\r\n\r\n` (bounded, timed, stoppable).
fn read_head(sock: &mut TcpStream, shared: &Shared) -> Result<Option<Head>, String> {
    let deadline = Instant::now() + STEP_TIMEOUT;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let end = loop {
        if let Some(e) = find_end(&buf) {
            break e;
        }
        if buf.len() > MAX_HEAD {
            return Err("request head too large".into());
        }
        if shared.stopping() || Instant::now() > deadline {
            return Ok(None);
        }
        match sock.read(&mut tmp) {
            Ok(0) => return Ok(None),
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if timed_out(&e) => {}
            Err(e) => return Err(e.to_string()),
        }
    };
    let text = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("bad request line {first:?}"));
    };
    let headers = lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_string(), v.trim().to_string()))
        .collect();
    Ok(Some(Head {
        method: method.to_string(),
        target: target.to_string(),
        version: version.to_string(),
        headers,
        rest: buf[end..].to_vec(),
    }))
}

fn timed_out(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

/// `host:port` (with `[v6]:port`), with a default port.
fn split_host_port(s: &str, default: u16) -> Option<(String, u16)> {
    if let Some(r) = s.strip_prefix('[') {
        let (h, rest) = r.split_once(']')?;
        let port = match rest.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None => default,
        };
        return Some((h.to_string(), port));
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => Some((h.to_string(), p.parse().ok()?)),
        _ if !s.is_empty() => Some((s.to_string(), default)),
        _ => None,
    }
}

fn respond(sock: &mut TcpStream, status: &str, body: &str) {
    let _ = sock.write_all(
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

/// Connect to `host:port`, refusing the proxy itself.
fn connect(shared: &Shared, host: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .collect();
    let mut last = format!("no address for {host}");
    for a in addrs {
        if a.port() == shared.addr.port() && (a.ip().is_loopback() || a.ip().is_unspecified()) {
            return Err("refusing to connect the proxy to itself".into());
        }
        match TcpStream::connect_timeout(&a, STEP_TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("cannot connect to {host}:{port} ({a}): {e}"),
        }
    }
    Err(last)
}

/// The process on the other end of a client connection: its pid and
/// name, from a socket lookup (about 5 ms: every process's sockets are
/// walked), done once per connection after its first request arrives.
type Client = Option<(u32, String)>;

fn client_process(shared: &Shared, peer: SocketAddr) -> Client {
    if !shared.attribute {
        return None;
    }
    let pid = crate::platform::tcp_socket_owner(peer, shared.addr)?;
    let name = crate::platform::process_info(pid)
        .map(|p| p.name)
        .unwrap_or_default();
    Some((pid, name))
}

/// Flow making for one relayed connection.
struct ConnFlows<'a> {
    shared: &'a Shared,
    local: SocketAddr,
    remote: SocketAddr,
    host: String,
    port: u16,
    tls: bool,
    client: Client,
}

impl ConnFlows<'_> {
    fn base(&self, kind: FlowKind, ts: Millis) -> Flow {
        Flow {
            id: self.shared.next_id(),
            ts_ms: ts,
            protocol: Protocol::Tcp,
            local: self.local,
            remote: self.remote,
            direction: Direction::Outbound,
            kind,
            host: Some(self.host.clone()),
            service: services::classify(Some(&self.host), self.port, Protocol::Tcp),
            proxied: true,
            decrypted: self.tls,
            pid: self.client.as_ref().map(|c| c.0),
            process: self
                .client
                .as_ref()
                .map(|c| c.1.clone())
                .filter(|n| !n.is_empty()),
            ..Flow::default()
        }
    }
}

impl Flows for ConnFlows<'_> {
    fn new_flow(&mut self, kind: FlowKind, ts: Millis) -> Flow {
        self.base(kind, ts)
    }

    fn named(&mut self, f: &mut Flow, host: &str) {
        // The CONNECT target is what the app asked for; a different Host
        // or :authority inside is noted by the decoder's request.
        let h = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
        if h.eq_ignore_ascii_case(&self.host) || f.host.is_none() {
            f.host = Some(self.host.clone());
        } else {
            f.host = Some(h.to_string());
            f.service = services::classify(Some(h), self.port, Protocol::Tcp);
        }
    }
}

/// A note for how a relay ended; none for an ordinary close or reset.
fn relay_note(r: Result<(), String>) -> Option<String> {
    r.err()
        .filter(|e| e != super::relay::PEER_GONE)
        .map(|e| format!("relay ended: {e}"))
}

/// A connection's decoding state while it is relayed.
struct Tap<'a> {
    flows: ConnFlows<'a>,
    dec: Option<AppDecoder>,
    settings: Settings,
    /// Decoding gave up or never started: report the connection as one
    /// opaque flow at the end.
    opaque: Option<String>,
    /// The tunnel carries TLS (decrypted or passed through).
    tls_wire: bool,
    emitted: usize,
    bytes_out: u64,
    bytes_in: u64,
    first: Millis,
}

impl<'a> Tap<'a> {
    fn new(flows: ConnFlows<'a>, dec: Option<AppDecoder>, reveal: bool) -> Tap<'a> {
        let tls_wire = flows.tls;
        let settings = Settings {
            client_is_local: true,
            outbound: true,
            reveal,
            proxied: true,
            decrypted: flows.tls,
        };
        Tap {
            flows,
            dec,
            settings,
            opaque: None,
            tls_wire,
            emitted: 0,
            bytes_out: 0,
            bytes_in: 0,
            first: now_ms(),
        }
    }

    fn outputs(&mut self, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Flow(f) => {
                    self.emitted += 1;
                    self.flows.shared.send(ProxyEvent::Flow(f));
                }
                Out::Host(_) => {}
                Out::Stopped(why) => {
                    self.opaque = Some(format!("decoding stopped: {why}"));
                    self.dec = None;
                }
            }
        }
    }

    fn feed(&mut self, from_client: bool, data: &[u8]) {
        if from_client {
            self.bytes_out += data.len() as u64;
        } else {
            self.bytes_in += data.len() as u64;
        }
        if self.opaque.is_some() {
            return;
        }
        if self.dec.is_none() {
            match AppDecoder::detect(self.settings, from_client, data, false) {
                Some(d) => self.dec = Some(d),
                None => {
                    self.opaque = Some("not HTTP: relayed without decoding".into());
                    return;
                }
            }
        }
        let ts = now_ms();
        let Some(dec) = self.dec.as_mut() else { return };
        let outs = dec.feed(
            from_client,
            &Chunk::Data(data.to_vec()),
            ts,
            &mut self.flows,
        );
        self.outputs(outs);
    }

    fn finish(mut self, note: Option<String>) {
        let ts = now_ms();
        if let Some(mut dec) = self.dec.take() {
            let outs = dec.close(ts, &mut self.flows);
            self.outputs(outs);
        }
        // One row for the connection itself when nothing else shows it:
        // no exchange decoded, or decoding stopped part way.
        let opaque = self.opaque.take();
        let summary = self.emitted == 0 || opaque.is_some();
        let note = opaque.or(note);
        if summary {
            let kind = if self.tls_wire {
                FlowKind::Tls
            } else {
                FlowKind::Tcp
            };
            let mut f = self.flows.base(kind, self.first);
            f.end_ms = Some(ts);
            f.bytes_out = self.bytes_out;
            f.bytes_in = self.bytes_in;
            f.bytes = self.bytes_in + self.bytes_out;
            f.sni = self.tls_wire.then(|| self.flows.host.clone());
            f.note = note;
            self.flows.shared.send(ProxyEvent::Flow(Box::new(f)));
        }
    }
}

fn handle(mut sock: TcpStream, peer: SocketAddr, shared: &Shared) {
    let _ = sock.set_read_timeout(Some(POLL));
    let _ = sock.set_write_timeout(Some(STEP_TIMEOUT));
    let _ = sock.set_nodelay(true);
    let head = match read_head(&mut sock, shared) {
        Ok(Some(h)) => h,
        Ok(None) => return,
        Err(e) => {
            respond(
                &mut sock,
                "400 Bad Request",
                &format!("earwig proxy: {e}\n"),
            );
            return;
        }
    };
    shared.bump(|s| s.connections += 1);
    let client = client_process(shared, peer);
    if head.method.eq_ignore_ascii_case("CONNECT") {
        connect_tunnel(sock, peer, head, shared, client);
    } else {
        plain_http(sock, peer, head, shared, client);
    }
}

/// `CONNECT host:port`: decrypt, or tunnel a passthrough host.
fn connect_tunnel(
    mut sock: TcpStream,
    peer: SocketAddr,
    head: Head,
    shared: &Shared,
    client: Client,
) {
    let Some((host, port)) = split_host_port(&head.target, 443) else {
        respond(
            &mut sock,
            "400 Bad Request",
            "earwig proxy: bad CONNECT target\n",
        );
        return;
    };
    let upstream = match connect(shared, &host, port) {
        Ok(u) => u,
        Err(e) => {
            respond(
                &mut sock,
                "502 Bad Gateway",
                &format!("earwig proxy: {e}\n"),
            );
            shared.bump(|s| s.upstream_failures += 1);
            shared.notice(NoticeLevel::Warn, format!("proxy: {e}"));
            return;
        }
    };
    let remote = upstream
        .peer_addr()
        .unwrap_or(SocketAddr::from(([0, 0, 0, 0], port)));
    if sock
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .is_err()
    {
        return;
    }
    let mut first = head.rest;
    // What does the client speak inside the tunnel?
    let deadline = Instant::now() + STEP_TIMEOUT;
    while first.is_empty() {
        if shared.stopping() || Instant::now() > deadline {
            return;
        }
        let mut tmp = [0u8; 4096];
        match sock.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => first.extend_from_slice(&tmp[..n]),
            Err(e) if timed_out(&e) => {}
            Err(_) => return,
        }
    }
    let tls = first[0] == 0x16;
    let passthrough = shared.opts.is_passthrough(&host);
    let flows = ConnFlows {
        shared,
        local: peer,
        remote,
        host: host.clone(),
        port,
        tls: tls && !passthrough,
        client,
    };
    if passthrough || !tls {
        let mut tap = Tap::new(flows, None, shared.opts.reveal_secrets);
        tap.tls_wire = tls;
        if passthrough {
            shared.bump(|s| s.tunnelled += 1);
            tap.opaque = Some("passthrough: tunnelled without decryption".into());
        }
        let r = relay_plain(sock, upstream, first, shared, &mut tap);
        tap.finish(relay_note(r));
        return;
    }
    mitm(sock, upstream, first, flows, shared);
}

fn relay_plain(
    client: TcpStream,
    server: TcpStream,
    first: Vec<u8>,
    shared: &Shared,
    tap: &mut Tap<'_>,
) -> Result<(), String> {
    let mut c = Endpoint::plain(client).map_err(|e| e.to_string())?;
    let mut s = Endpoint::plain(server).map_err(|e| e.to_string())?;
    if !first.is_empty() {
        tap.feed(true, &first);
        s.send(&first)?;
    }
    relay(&mut c, &mut s, &|| shared.stopping(), &mut |fc, d| {
        tap.feed(fc, d)
    })
}

/// Drive a TLS handshake on a blocking socket with a short read timeout.
fn handshake(
    conn: &mut rustls::Connection,
    sock: &mut TcpStream,
    shared: &Shared,
) -> Result<(), String> {
    let deadline = Instant::now() + STEP_TIMEOUT;
    loop {
        while conn.wants_write() {
            conn.write_tls(sock).map_err(|e| e.to_string())?;
        }
        if !conn.is_handshaking() {
            return Ok(());
        }
        if shared.stopping() {
            return Err("proxy stopping".into());
        }
        if Instant::now() > deadline {
            return Err("TLS handshake timed out".into());
        }
        match conn.read_tls(sock) {
            Ok(0) => return Err("connection closed during the TLS handshake".into()),
            Ok(_) => {
                if let Err(e) = conn.process_new_packets() {
                    // Send our alert, then fail.
                    let _ = conn.write_tls(sock);
                    return Err(e.to_string());
                }
            }
            Err(e) if timed_out(&e) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// A client-side failure that means "the client does not trust this
/// certificate" (pinning, or the CA not given to it).
fn client_rejected(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "bad certificate",
        "badcertificate",
        "unknown ca",
        "unknownca",
        "certificate unknown",
        "certificateunknown",
        "decrypt error",
        "access denied",
        "unsupported certificate",
        "handshake failure",
    ]
    .iter()
    .any(|k| e.contains(k))
        || e.contains("closed during the tls handshake")
}

fn mitm(
    mut sock: TcpStream,
    mut upstream: TcpStream,
    first: Vec<u8>,
    flows: ConnFlows<'_>,
    shared: &Shared,
) {
    let host = flows.host.clone();
    let mut acceptor = Acceptor::default();
    let mut pending: &[u8] = &first;
    let deadline = Instant::now() + STEP_TIMEOUT;
    let accepted = loop {
        if !pending.is_empty() {
            let _ = acceptor.read_tls(&mut pending);
        } else {
            if shared.stopping() || Instant::now() > deadline {
                return;
            }
            match acceptor.read_tls(&mut sock) {
                Ok(0) => return,
                Ok(_) => {}
                Err(e) if timed_out(&e) => continue,
                Err(_) => return,
            }
        }
        match acceptor.accept() {
            Ok(Some(a)) => break a,
            Ok(None) => {}
            Err((e, mut alert)) => {
                let _ = alert.write_all(&mut sock);
                shared.notice(
                    NoticeLevel::Warn,
                    format!("proxy: bad TLS ClientHello for {host}: {e}"),
                );
                return;
            }
        }
    };
    let hello = accepted.client_hello();
    let sni = hello
        .server_name()
        .map(str::to_string)
        .unwrap_or(host.clone());
    let offered: Vec<Vec<u8>> = hello
        .alpn()
        .map(|it| it.map(<[u8]>::to_vec).collect())
        .unwrap_or_default();
    // Offer upstream only what earwig can decode (and relay) faithfully.
    let alpn: Vec<Vec<u8>> = offered
        .iter()
        .filter(|p| p.as_slice() == b"h2" || p.as_slice() == b"http/1.1")
        .cloned()
        .collect();

    // Upstream first: its result decides what the client is offered.
    let _ = upstream.set_read_timeout(Some(POLL));
    let _ = upstream.set_write_timeout(Some(STEP_TIMEOUT));
    let _ = upstream.set_nodelay(true);
    let mut cfg = (*shared.upstream).clone();
    cfg.alpn_protocols = alpn.clone();
    let name = match ServerName::try_from(sni.clone()) {
        Ok(n) => n,
        Err(_) => ServerName::IpAddress(
            sni.parse::<IpAddr>()
                .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
                .into(),
        ),
    };
    let up_result = rustls::ClientConnection::new(Arc::new(cfg), name)
        .map_err(|e| e.to_string())
        .map(rustls::Connection::from)
        .and_then(|mut c| handshake(&mut c, &mut upstream, shared).map(|()| c));

    let leaf = match shared.ca.leaf(&sni) {
        Ok(l) => l,
        Err(e) => {
            shared.notice(
                NoticeLevel::Error,
                format!("proxy: cannot make a certificate for {sni}: {e}"),
            );
            return;
        }
    };
    let negotiated: Option<Vec<u8>> = up_result
        .as_ref()
        .ok()
        .and_then(|c| c.alpn_protocol().map(<[u8]>::to_vec));
    let mut server_cfg = match ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
    {
        Ok(b) => b
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Leaf(leaf))),
        Err(_) => return,
    };
    server_cfg.alpn_protocols = match (&up_result, &negotiated) {
        (Ok(_), Some(p)) => vec![p.clone()],
        (Ok(_), None) => Vec::new(),
        // To explain the failure in a response the client can read.
        (Err(_), _) if offered.iter().any(|p| p.as_slice() == b"http/1.1") => {
            vec![b"http/1.1".to_vec()]
        }
        (Err(_), _) => Vec::new(),
    };
    let mut client = match accepted.into_connection(Arc::new(server_cfg)) {
        Ok(c) => rustls::Connection::from(c),
        Err((e, mut alert)) => {
            let _ = alert.write_all(&mut sock);
            shared.notice(
                NoticeLevel::Warn,
                format!("proxy: TLS with the client for {sni} failed: {e}"),
            );
            return;
        }
    };
    let client_hs = handshake(&mut client, &mut sock, shared);

    let mut up = match up_result {
        Ok(c) => c,
        Err(e) => {
            // Never bypass verification: tell the client and stop.
            let msg = format!(
                "earwig proxy: the TLS connection to {sni}:{} failed: {e}\nearwig verifies servers' certificates and does not bypass failures.\n",
                flows.port
            );
            if client_hs.is_ok() {
                let body = format!(
                    "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nX-Earwig-Error: upstream-tls\r\n\r\n{msg}",
                    msg.len()
                );
                if client.writer().write_all(body.as_bytes()).is_ok() {
                    client.send_close_notify();
                    while client.wants_write() {
                        if client.write_tls(&mut sock).is_err() {
                            break;
                        }
                    }
                }
            }
            shared.bump(|s| s.upstream_failures += 1);
            shared.notice(
                NoticeLevel::Warn,
                format!(
                    "proxy: upstream TLS to {sni}:{} failed, request refused (not bypassed): {e}",
                    flows.port
                ),
            );
            let mut f = flows.base(FlowKind::Tls, now_ms());
            f.sni = Some(sni);
            f.decrypted = false;
            f.end_ms = Some(now_ms());
            f.note = Some(format!("upstream TLS failed: {e}"));
            shared.send(ProxyEvent::Flow(Box::new(f)));
            return;
        }
    };
    if let Err(e) = client_hs {
        let first_time = shared
            .rejected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sni.clone(), (), now_ms())
            .is_none();
        if client_rejected(&e) {
            if first_time {
                shared.bump(|s| {
                    if !s.rejected_hosts.contains(&sni) && s.rejected_hosts.len() < MAX_REJECTED {
                        s.rejected_hosts.push(sni.clone());
                    }
                });
                shared.notice(
                    NoticeLevel::Warn,
                    format!(
                        "proxy: the app refused earwig's certificate for {sni} ({e}). It may pin certificates or ignore the CA variables; tunnel it undecrypted with --proxy-passthrough {sni}"
                    ),
                );
            }
        } else if first_time {
            shared.notice(
                NoticeLevel::Warn,
                format!("proxy: TLS with the app for {sni} failed: {e}"),
            );
        }
        let mut f = flows.base(FlowKind::Tls, now_ms());
        f.sni = Some(sni);
        f.decrypted = false;
        f.end_ms = Some(now_ms());
        f.note = Some(format!("the app refused earwig's certificate: {e}"));
        shared.send(ProxyEvent::Flow(Box::new(f)));
        up.send_close_notify();
        let _ = up.write_tls(&mut upstream);
        return;
    }
    shared.bump(|s| s.decrypted += 1);

    let mut tap = Tap::new(flows, None, shared.opts.reveal_secrets);
    tap.dec = match negotiated.as_deref() {
        Some(b"h2") => Some(AppDecoder::h2(tap.settings, false)),
        Some(b"http/1.1") => Some(AppDecoder::http1(tap.settings)),
        // No ALPN: detected from the first bytes.
        _ => None,
    };
    let (mut c, mut s) = match (Endpoint::tls(sock, client), Endpoint::tls(upstream, up)) {
        (Ok(c), Ok(s)) => (c, s),
        _ => return,
    };
    let r = relay(&mut c, &mut s, &|| shared.stopping(), &mut |fc, d| {
        tap.feed(fc, d)
    });
    tap.finish(relay_note(r));
}

/// A plain `http://` request: forward it in origin form, one request per
/// client connection (the response says `Connection: close`), or relay
/// an upgrade (WebSocket) opaquely after the handshake.
fn plain_http(mut sock: TcpStream, peer: SocketAddr, head: Head, shared: &Shared, client: Client) {
    let Some(rest) = head.target.strip_prefix("http://") else {
        respond(
            &mut sock,
            "400 Bad Request",
            "earwig proxy: expected an absolute http:// URL or CONNECT\n",
        );
        return;
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let authority = authority
        .rsplit_once('@')
        .map(|(_, a)| a)
        .unwrap_or(authority);
    let Some((host, port)) = split_host_port(authority, 80) else {
        respond(&mut sock, "400 Bad Request", "earwig proxy: bad URL\n");
        return;
    };
    let upstream = match connect(shared, &host, port) {
        Ok(u) => u,
        Err(e) => {
            respond(
                &mut sock,
                "502 Bad Gateway",
                &format!("earwig proxy: {e}\n"),
            );
            shared.bump(|s| s.upstream_failures += 1);
            return;
        }
    };
    let remote = upstream
        .peer_addr()
        .unwrap_or(SocketAddr::from(([0, 0, 0, 0], port)));
    let upgrade = head.header("upgrade").is_some();
    let mut out = format!("{} {} {}\r\n", head.method, path, head.version);
    let mut has_host = false;
    for (n, v) in &head.headers {
        let l = n.to_ascii_lowercase();
        if l.starts_with("proxy-") || (l == "connection" && !upgrade) || l == "keep-alive" {
            continue;
        }
        has_host |= l == "host";
        out.push_str(&format!("{n}: {v}\r\n"));
    }
    if !has_host {
        out.push_str(&format!("Host: {authority}\r\n"));
    }
    if !upgrade {
        out.push_str("Connection: close\r\n");
    }
    out.push_str("\r\n");
    let mut first = out.into_bytes();
    first.extend_from_slice(&head.rest);
    let flows = ConnFlows {
        shared,
        local: peer,
        remote,
        host,
        port,
        tls: false,
        client,
    };
    let reveal = shared.opts.reveal_secrets;
    let mut tap = Tap::new(flows, None, reveal);
    tap.dec = Some(AppDecoder::http1(tap.settings));
    let r = relay_plain(sock, upstream, first, shared, &mut tap);
    tap.finish(relay_note(r));
}
