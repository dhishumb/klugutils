//! End-to-end tests of the proxy, in-process: local TLS test servers with
//! their own test CA, clients built on rustls, no network. Every CA lives
//! in a temporary directory removed at the end.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};

use super::ca::cert_der_from_pem;
use super::server::provider;
use super::*;
use crate::event::NoticeLevel;
use crate::model::{Flow, FlowKind};
use crate::net::grpc::build as gb;
use crate::net::h2::build as h2b;
use crate::net::protobuf::encode as pb;

/// A temporary directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "earwig-proxy-test-{}-{name}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The upstream servers' own CA and a certificate for localhost.
struct TestPki {
    ca_der: CertificateDer<'static>,
    leaf_der: CertificateDer<'static>,
    leaf_key: Vec<u8>,
}

fn test_pki() -> TestPki {
    let ca_key = KeyPair::generate().unwrap();
    let mut p = CertificateParams::new(Vec::<String>::new()).unwrap();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    p.distinguished_name
        .push(rcgen::DnType::CommonName, "earwig test upstream CA");
    let ca = p.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(p, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])
        .unwrap()
        .signed_by(&leaf_key, &issuer)
        .unwrap();
    TestPki {
        ca_der: ca.der().clone(),
        leaf_der: leaf.der().clone(),
        leaf_key: leaf_key.serialize_der(),
    }
}

/// What a test server saw.
type Seen = Arc<Mutex<Vec<String>>>;

struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    seen: Seen,
    handle: Option<JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// A response body larger than every buffer on the way.
const BIG: usize = 3 * 1024 * 1024 + 17;

const H1_RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nSet-Cookie: session=supersecretvalue; HttpOnly\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";

fn read_head(r: &mut impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    let deadline = Instant::now() + Duration::from_secs(5);
    while !buf.ends_with(b"\r\n\r\n") && Instant::now() < deadline {
        match r.read(&mut b) {
            Ok(0) => break,
            Ok(_) => buf.push(b[0]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
    buf
}

/// Streams that ended (END_STREAM on HEADERS or DATA) in a run of frames.
fn ended(b: &[u8]) -> HashSet<u32> {
    streams(b).1
}

/// Streams that started (HEADERS) and ended in a run of frames.
fn streams(mut b: &[u8]) -> (HashSet<u32>, HashSet<u32>) {
    let mut started = HashSet::new();
    let mut out = HashSet::new();
    if b.starts_with(crate::net::h2::PREFACE) {
        b = &b[crate::net::h2::PREFACE.len()..];
    }
    while b.len() >= 9 {
        let len = (usize::from(b[0]) << 16) | (usize::from(b[1]) << 8) | usize::from(b[2]);
        if b.len() < 9 + len {
            break;
        }
        let (kind, flags) = (b[3], b[4]);
        let stream = u32::from_be_bytes([b[5], b[6], b[7], b[8]]) & 0x7fff_ffff;
        if kind == 1 {
            started.insert(stream);
        }
        if (kind == 0 || kind == 1) && flags & 1 != 0 {
            out.insert(stream);
        }
        b = &b[9 + len..];
    }
    (started, out)
}

fn read_until(r: &mut impl Read, buf: &mut Vec<u8>, done: impl Fn(&[u8]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut tmp = [0u8; 4096];
    while !done(buf) && Instant::now() < deadline {
        match r.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
}

fn grpc_reply() -> Vec<u8> {
    let mut m = Vec::new();
    pb::bytes(&mut m, 1, b"pong");
    gb::message(&m, false)
}

/// One connection of the test TLS server: HTTP/1.1 or HTTP/2 by ALPN.
fn serve_tls(sock: TcpStream, cfg: &Arc<ServerConfig>, seen: &Seen) {
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let conn = ServerConnection::new(Arc::clone(cfg)).unwrap();
    let mut s = StreamOwned::new(conn, sock);
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.conn.is_handshaking() {
        match s.conn.complete_io(&mut s.sock) {
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) && Instant::now() < deadline => {}
            Err(e) => {
                seen.lock().unwrap().push(format!("handshake failed: {e}"));
                return;
            }
        }
    }
    if s.conn.alpn_protocol() == Some(b"h2") {
        let mut buf = Vec::new();
        // Clients here send stream 1 last: once it has ended, every
        // stream started is known.
        read_until(&mut s, &mut buf, |b| {
            let (started, ended) = streams(b);
            ended.contains(&1) && started.is_subset(&ended)
        });
        seen.lock().unwrap().push(format!("h2 {} bytes", buf.len()));
        let grpc = streams(&buf).0.contains(&3);
        let mut out = h2b::settings();
        out.extend(h2b::settings_ack());
        out.extend(h2b::headers(
            1,
            &[
                (":status", "200"),
                ("content-type", "text/plain"),
                ("set-cookie", "sid=abc123"),
            ],
            false,
        ));
        out.extend(h2b::data(1, b"h2 hello", true));
        if grpc {
            out.extend(h2b::headers(
                3,
                &[(":status", "200"), ("content-type", "application/grpc")],
                false,
            ));
            out.extend(h2b::data(3, &grpc_reply(), false));
            out.extend(h2b::headers(3, &[("grpc-status", "0")], true));
        }
        let _ = s.write_all(&out);
        let _ = s.flush();
        // Wait for the client to finish.
        let mut rest = Vec::new();
        read_until(&mut s, &mut rest, |_| false);
    } else {
        let head = read_head(&mut s);
        let text = String::from_utf8_lossy(&head).into_owned();
        seen.lock().unwrap().push(text.clone());
        if text.starts_with("GET /big ") {
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {BIG}\r\nConnection: close\r\n\r\n"
            );
            let chunk = vec![b'x'; 64 * 1024];
            let mut left = BIG;
            while left > 0 {
                let n = left.min(chunk.len());
                if s.write_all(&chunk[..n]).is_err() {
                    break;
                }
                left -= n;
            }
        } else {
            let _ = s.write_all(H1_RESPONSE);
        }
        s.conn.send_close_notify();
        let _ = s.flush();
    }
}

fn tls_server(pki: &TestPki) -> Server {
    let mut cfg = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![pki.leaf_der.clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.leaf_key.clone())),
        )
        .unwrap();
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    spawn_server(move |sock, seen| serve_tls(sock, &Arc::new(cfg.clone()), seen))
}

/// A plain HTTP server that echoes the request head it got as the body.
fn plain_server() -> Server {
    spawn_server(|mut sock, seen| {
        let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
        let head = read_head(&mut sock);
        let text = String::from_utf8_lossy(&head).into_owned();
        seen.lock().unwrap().push(text.clone());
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{text}",
            text.len()
        );
        // Honour the `Connection: close` the proxy adds.
        let _ = sock.write_all(resp.as_bytes());
    })
}

fn spawn_server(f: impl Fn(TcpStream, &Seen) + Send + 'static) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let addr = l.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let seen: Seen = Arc::default();
    let (st, sn) = (Arc::clone(&stop), Arc::clone(&seen));
    let handle = thread::spawn(move || {
        while !st.load(Ordering::Acquire) {
            match l.accept() {
                Ok((s, _)) => {
                    let _ = s.set_nonblocking(false);
                    f(s, &sn);
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    });
    Server {
        addr,
        stop,
        seen,
        handle: Some(handle),
    }
}

fn proxy_opts(dir: &TempDir, pki: &TestPki) -> ProxyOptions {
    ProxyOptions {
        ca_dir: Some(dir.0.clone()),
        system_roots: false,
        extra_roots: vec![pki.ca_der.to_vec()],
        ..ProxyOptions::default()
    }
}

fn start(opts: ProxyOptions) -> (Proxy, Receiver<ProxyEvent>) {
    Proxy::start(opts, Arc::new(AtomicU64::new(1))).unwrap()
}

/// CONNECT through the proxy and start TLS trusting `roots`.
fn connect_tls(
    proxy: SocketAddr,
    port: u16,
    roots: &[CertificateDer<'static>],
    alpn: &[&[u8]],
) -> Result<StreamOwned<ClientConnection, TcpStream>, String> {
    let mut sock = TcpStream::connect(proxy).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        sock,
        "CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
    )
    .unwrap();
    let head = read_head(&mut sock);
    if !head.starts_with(b"HTTP/1.1 200") {
        return Err(String::from_utf8_lossy(&head).into_owned());
    }
    let mut store = RootCertStore::empty();
    store.add_parsable_certificates(roots.iter().cloned());
    let mut cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(store)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    let conn = ClientConnection::new(Arc::new(cfg), ServerName::try_from("localhost").unwrap())
        .map_err(|e| e.to_string())?;
    let mut s = StreamOwned::new(conn, sock);
    while s.conn.is_handshaking() {
        s.conn.complete_io(&mut s.sock).map_err(|e| e.to_string())?;
    }
    Ok(s)
}

fn earwig_ca(dir: &TempDir) -> CertificateDer<'static> {
    let pem = std::fs::read_to_string(dir.0.join(CA_CERT_FILE)).unwrap();
    cert_der_from_pem(&pem).unwrap()
}

/// Whether the proxy whose CA is in `dir` answers at `addr`: it takes a
/// CONNECT to `server` and shows a certificate that CA signed.
fn is_this_proxy(addr: SocketAddr, dir: &TempDir, server: &Server) -> bool {
    connect_tls(addr, server.addr.port(), &[earwig_ca(dir)], &[b"http/1.1"]).is_ok()
}

/// The stopped proxy that listened at `addr` (its CA in `dir`) is gone:
/// it no longer answers there, and its socket is closed, not just left
/// unserved.
///
/// "Nothing accepts a connection at `addr`" said the same only while the
/// port stayed free, and under load it does not: the kernel hands a freed
/// port to the next listener that asks for any port (macOS gives TCP
/// ports out in turn: `net.inet.tcp.randomize_ports` is 0), and with
/// thirty test runs at once another run's listener took it between the
/// stop and the check (2 runs in 120). So: only this proxy can show this
/// test's CA; and the port can be bound again, or what holds it is not
/// this process (another test here may hold it for a moment: waited
/// for, up to 10 s).
fn assert_proxy_gone(addr: SocketAddr, dir: &TempDir, server: &Server) {
    assert!(
        !is_this_proxy(addr, dir, server),
        "the stopped proxy still answers at {addr}"
    );
    let me = std::process::id();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if TcpListener::bind(addr).is_ok() {
            return;
        }
        let mine = crate::platform::listen_sockets()
            .unwrap_or_default()
            .iter()
            .any(|l| l.pid == me && l.port == addr.port());
        if !mine {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "this process still listens at {addr} after the proxy stopped"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// Events until `done` holds for them (or 5 s pass); flows deduplicated
/// to their last version.
struct Got {
    flows: BTreeMap<u64, Flow>,
    notices: Vec<(NoticeLevel, String)>,
    status: Option<crate::event::ProxyStatus>,
    all_text: String,
}

fn collect(rx: &Receiver<ProxyEvent>, done: impl Fn(&Got) -> bool) -> Got {
    let mut g = Got {
        flows: BTreeMap::new(),
        notices: Vec::new(),
        status: None,
        all_text: String::new(),
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(&g) && Instant::now() < deadline {
        let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        g.all_text.push_str(&format!("{e:?}\n"));
        match e {
            ProxyEvent::Flow(f) => {
                g.all_text.push_str(&serde_json::to_string(&f).unwrap());
                g.flows.insert(f.id, *f);
            }
            ProxyEvent::Notice(l, m) => g.notices.push((l, m)),
            ProxyEvent::Status(s) => g.status = Some(s),
        }
    }
    g
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn http_flow(g: &Got) -> Option<&Flow> {
    g.flows
        .values()
        .find(|f| f.kind.is_http() && f.response.as_ref().is_some_and(|r| r.complete))
}

#[test]
fn connect_http1_is_decrypted_with_credentials_redacted_and_the_ca_key_private() {
    let dir = TempDir::new("h1");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (mut proxy, rx) = start(proxy_opts(&dir, &pki));
    assert!(proxy.addr().ip().is_loopback(), "{}", proxy.addr());
    assert_eq!(proxy.addr().ip(), std::net::Ipv4Addr::LOCALHOST);

    let mut s = connect_tls(
        proxy.addr(),
        server.addr.port(),
        &[earwig_ca(&dir)],
        &[b"http/1.1"],
    )
    .unwrap();
    assert_eq!(s.conn.alpn_protocol(), Some(&b"http/1.1"[..]));
    write!(
        s,
        "GET /v1/items?token=abcdef&page=2 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer my-secret-token\r\nX-Api-Key: k-123456\r\n\r\n"
    )
    .unwrap();
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body);
    assert!(
        body.ends_with(b"hello"),
        "{}",
        String::from_utf8_lossy(&body)
    );

    let g = collect(&rx, |g| http_flow(g).is_some());
    let f = http_flow(&g).expect("decrypted HTTP flow");
    assert_eq!(f.kind, FlowKind::Http);
    assert!(f.decrypted && f.proxied);
    assert_eq!(f.host.as_deref(), Some("localhost"));
    let req = f.http.as_ref().unwrap();
    assert_eq!(req.method.as_deref(), Some("GET"));
    assert!(req.path.as_deref().unwrap().contains("page=2"));
    assert!(
        !req.path.as_deref().unwrap().contains("abcdef"),
        "{:?}",
        req.path
    );
    let auth = header(&req.headers, "authorization").unwrap();
    assert!(
        auth.starts_with("Bearer ") && !auth.contains("my-secret-token"),
        "{auth}"
    );
    assert!(
        !header(&req.headers, "x-api-key")
            .unwrap()
            .contains("k-123456")
    );
    let resp = f.response.as_ref().unwrap();
    assert_eq!(resp.status, Some(200));
    assert!(
        !header(&resp.headers, "set-cookie")
            .unwrap()
            .contains("supersecretvalue")
    );
    assert!(resp.redacted && req.redacted);
    for secret in ["my-secret-token", "supersecretvalue", "k-123456"] {
        assert!(!g.all_text.contains(secret), "{secret} leaked");
    }
    // The server saw the real request.
    assert!(server.seen.lock().unwrap()[0].contains("my-secret-token"));

    // The CA key: mode 0600, in its own directory, never in events.
    let key = dir.0.join(CA_KEY_FILE);
    let mode = std::fs::metadata(&key).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let key_pem = std::fs::read_to_string(&key).unwrap();
    let key_body: String = key_pem.lines().nth(1).unwrap().to_string();
    assert!(!g.all_text.contains("PRIVATE KEY") && !g.all_text.contains(&key_body));
    assert!(!format!("{:?}", proxy.ca()).contains(&key_body));
    let st = proxy.status();
    assert!(st.ca_created && st.decrypted == 1 && st.running);
    assert!(st.ca_name.unwrap().starts_with("earwig local CA ("));
    proxy.stop();
}

#[test]
fn reveal_is_opt_in() {
    let dir = TempDir::new("reveal");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (_proxy, rx) = start(ProxyOptions {
        reveal_secrets: true,
        ..proxy_opts(&dir, &pki)
    });
    let mut s = connect_tls(_proxy.addr(), server.addr.port(), &[earwig_ca(&dir)], &[]).unwrap();
    // No ALPN: detected from the bytes.
    write!(
        s,
        "GET / HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer my-secret-token\r\n\r\n"
    )
    .unwrap();
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body);
    let g = collect(&rx, |g| http_flow(g).is_some());
    let f = http_flow(&g).unwrap();
    let req = f.http.as_ref().unwrap();
    assert_eq!(
        header(&req.headers, "authorization"),
        Some("Bearer my-secret-token")
    );
    assert!(!req.redacted);
}

#[test]
fn connect_h2_streams_and_grpc_are_decoded() {
    let dir = TempDir::new("h2");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (proxy, rx) = start(proxy_opts(&dir, &pki));
    let port = server.addr.port();
    let mut s = connect_tls(
        proxy.addr(),
        port,
        &[earwig_ca(&dir)],
        &[b"h2", b"http/1.1"],
    )
    .unwrap();
    assert_eq!(
        s.conn.alpn_protocol(),
        Some(&b"h2"[..]),
        "ALPN h2 end to end"
    );
    let authority = format!("localhost:{port}");
    let mut msg = Vec::new();
    pb::bytes(&mut msg, 1, b"ping");
    let mut out = crate::net::h2::PREFACE.to_vec();
    out.extend(h2b::settings());
    // Stream 3 first: the test server answers once stream 1 has ended.
    out.extend(h2b::headers(
        3,
        &[
            (":method", "POST"),
            (":scheme", "https"),
            (":path", "/demo.Echo/Ping"),
            (":authority", &authority),
            ("content-type", "application/grpc"),
            ("authorization", "Bearer grpc-secret"),
        ],
        false,
    ));
    out.extend(h2b::data(3, &gb::message(&msg, false), true));
    out.extend(h2b::headers(
        1,
        &[
            (":method", "GET"),
            (":scheme", "https"),
            (":path", "/h2"),
            (":authority", &authority),
        ],
        true,
    ));
    s.write_all(&out).unwrap();
    s.flush().unwrap();
    let mut got = Vec::new();
    read_until(&mut s, &mut got, |b| ended(b).contains(&3));
    assert!(ended(&got).contains(&1) && ended(&got).contains(&3));
    drop(s);

    let g = collect(&rx, |g| {
        g.flows.values().any(|f| {
            f.kind == FlowKind::Grpc && f.grpc.as_ref().is_some_and(|c| c.status.is_some())
        }) && g
            .flows
            .values()
            .any(|f| f.kind == FlowKind::Http2 && f.response.as_ref().is_some_and(|r| r.complete))
    });
    let h = g
        .flows
        .values()
        .find(|f| f.kind == FlowKind::Http2)
        .expect("h2 flow");
    assert_eq!(h.stream_id, Some(1));
    assert!(h.decrypted && h.proxied);
    assert_eq!(
        h.response.as_ref().unwrap().body_preview.as_deref(),
        Some("h2 hello")
    );
    assert!(
        !header(&h.response.as_ref().unwrap().headers, "set-cookie")
            .unwrap()
            .contains("abc123")
    );
    let c = g
        .flows
        .values()
        .find(|f| f.kind == FlowKind::Grpc)
        .expect("gRPC flow");
    let call = c.grpc.as_ref().unwrap();
    assert_eq!(
        (call.service.as_str(), call.method.as_str(), call.status),
        ("demo.Echo", "Ping", Some(0))
    );
    assert_eq!(call.requests[0].fields[0].value, "\"ping\"");
    assert_eq!(call.responses[0].fields[0].value, "\"pong\"");
    assert!(!g.all_text.contains("grpc-secret"));
}

#[test]
fn plain_http_is_forwarded_in_origin_form_without_proxy_headers() {
    let dir = TempDir::new("plain");
    let pki = test_pki();
    let server = plain_server();
    let (proxy, rx) = start(proxy_opts(&dir, &pki));
    let mut sock = TcpStream::connect(proxy.addr()).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        sock,
        "GET http://127.0.0.1:{}/plain?x=1 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nProxy-Authorization: Basic c2VjcmV0\r\nProxy-Connection: keep-alive\r\n\r\n",
        server.addr.port(),
        server.addr.port()
    )
    .unwrap();
    let mut resp = Vec::new();
    let _ = sock.read_to_end(&mut resp);
    let text = String::from_utf8_lossy(&resp);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    let seen = server.seen.lock().unwrap()[0].clone();
    assert!(seen.starts_with("GET /plain?x=1 HTTP/1.1\r\n"), "{seen}");
    assert!(!seen.to_ascii_lowercase().contains("proxy-"), "{seen}");
    assert!(seen.contains("Connection: close"));
    let g = collect(&rx, |g| http_flow(g).is_some());
    let f = http_flow(&g).unwrap();
    assert!(f.proxied && !f.decrypted);
    assert_eq!(f.kind, FlowKind::Http);
    assert_eq!(f.http.as_ref().unwrap().path.as_deref(), Some("/plain?x=1"));
}

#[test]
fn an_upstream_certificate_failure_is_reported_and_not_bypassed() {
    let dir = TempDir::new("upstream-fail");
    let pki = test_pki();
    let server = tls_server(&pki);
    // The proxy does not trust the test server's CA.
    let (proxy, rx) = start(ProxyOptions {
        extra_roots: Vec::new(),
        ..proxy_opts(&dir, &pki)
    });
    let mut s = connect_tls(
        proxy.addr(),
        server.addr.port(),
        &[earwig_ca(&dir)],
        &[b"http/1.1"],
    )
    .unwrap();
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body);
    let text = String::from_utf8_lossy(&body);
    assert!(text.starts_with("HTTP/1.1 502"), "{text}");
    assert!(text.contains("does not bypass"), "{text}");
    let g = collect(&rx, |g| !g.notices.is_empty() && !g.flows.is_empty());
    assert!(
        g.notices
            .iter()
            .any(|(_, m)| m.contains("not bypassed") && m.contains("localhost")),
        "{:?}",
        g.notices
    );
    let f = g.flows.values().next().unwrap();
    assert!(!f.decrypted && f.note.as_deref().unwrap().contains("upstream TLS failed"));
    // No request ever reached the server.
    thread::sleep(Duration::from_millis(200));
    assert!(
        server
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.starts_with("handshake failed"))
    );
    assert_eq!(proxy.status().upstream_failures, 1);
}

#[test]
fn a_client_that_rejects_the_certificate_gets_a_notice_and_the_proxy_carries_on() {
    let dir = TempDir::new("reject");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (proxy, rx) = start(proxy_opts(&dir, &pki));
    // This client trusts only the upstream's real CA: like a pinned app.
    let err = connect_tls(
        proxy.addr(),
        server.addr.port(),
        std::slice::from_ref(&pki.ca_der),
        &[b"http/1.1"],
    )
    .unwrap_err();
    assert!(
        err.to_lowercase().contains("certificate") || err.contains("UnknownIssuer"),
        "{err}"
    );
    let g = collect(&rx, |g| {
        g.notices.iter().any(|(_, m)| m.contains("refused"))
    });
    let (lvl, msg) = g
        .notices
        .iter()
        .find(|(_, m)| m.contains("refused"))
        .unwrap();
    assert_eq!(*lvl, NoticeLevel::Warn);
    assert!(
        msg.contains("localhost") && msg.contains("--proxy-passthrough localhost"),
        "{msg}"
    );
    assert_eq!(proxy.status().rejected_hosts, vec!["localhost".to_string()]);
    // Refused hosts are let go a day after the last refusal.
    let now = crate::model::now_ms();
    proxy.forget_rejected_at(now + 1000);
    assert_eq!(proxy.status().rejected_hosts.len(), 1, "refused just now");
    proxy.forget_rejected_at(now + crate::aging::UNUSED_MS + 1000);
    assert!(proxy.status().rejected_hosts.is_empty());
    // Still serving.
    let mut s = connect_tls(proxy.addr(), server.addr.port(), &[earwig_ca(&dir)], &[]).unwrap();
    write!(s, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body);
    assert!(body.ends_with(b"hello"));
}

#[test]
fn a_passthrough_host_is_tunnelled_without_decryption() {
    let dir = TempDir::new("passthrough");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (proxy, rx) = start(ProxyOptions {
        passthrough: vec!["localhost".into()],
        ..proxy_opts(&dir, &pki)
    });
    // Trusting only the real server's CA works: the certificate is the
    // server's own, not earwig's.
    let mut s = connect_tls(
        proxy.addr(),
        server.addr.port(),
        std::slice::from_ref(&pki.ca_der),
        &[b"http/1.1"],
    )
    .unwrap();
    assert_eq!(
        s.conn.peer_certificates().unwrap()[0].as_ref(),
        pki.leaf_der.as_ref()
    );
    write!(
        s,
        "GET / HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer my-secret-token\r\n\r\n"
    )
    .unwrap();
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body);
    assert!(body.ends_with(b"hello"));
    drop(s);
    let g = collect(&rx, |g| g.flows.values().any(|f| f.note.is_some()));
    assert_eq!(g.flows.len(), 1, "{:#?}", g.flows);
    let f = g.flows.values().next().unwrap();
    assert!(f.proxied && !f.decrypted && f.http.is_none());
    assert_eq!(f.kind, FlowKind::Tls);
    assert_eq!(f.sni.as_deref(), Some("localhost"));
    assert!(f.note.as_deref().unwrap().contains("passthrough"));
    assert!(f.bytes_in > 0 && f.bytes_out > 0);
    assert_eq!(proxy.status().tunnelled, 1);
}

#[test]
fn stop_ends_open_connections_and_joins_every_thread() {
    let dir = TempDir::new("stop");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (mut proxy, _rx) = start(proxy_opts(&dir, &pki));
    let addr = proxy.addr();
    // One idle decrypted connection, one idle client that never speaks.
    let _open = connect_tls(addr, server.addr.port(), &[earwig_ca(&dir)], &[b"http/1.1"]).unwrap();
    let _idle = TcpStream::connect(addr).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while proxy.active_connections() < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(proxy.active_connections(), 2);
    let t = Instant::now();
    proxy.stop();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert_eq!(proxy.active_connections(), 0);
    assert!(!proxy.status().running);
    // The listener is closed.
    assert_proxy_gone(addr, &dir, &server);
}

#[test]
fn ca_is_reused_and_removable() {
    let dir = TempDir::new("reuse");
    let a = LocalCa::load_or_create(&dir.0).unwrap();
    assert!(a.created);
    let b = LocalCa::load_or_create(&dir.0).unwrap();
    assert!(!b.created);
    assert_eq!(a.cert_der(), b.cert_der());
    // Leaves are cached and chain to the CA.
    let l1 = b.leaf("api.example.com").unwrap();
    let l2 = b.leaf("API.example.com.").unwrap();
    assert!(Arc::ptr_eq(&l1, &l2));
    assert_eq!(l1.cert[1].as_ref(), b.cert_der().as_ref());
    assert!(b.leaf("10.0.0.1").is_ok());
    let removed = remove_ca(&dir.0).unwrap();
    assert_eq!(removed.len(), 3, "{removed:?}");
    assert!(!dir.0.join(CA_KEY_FILE).exists());
}

fn wait_for(mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn a_standalone_proxy_session_records_flows_and_its_export_holds_no_ca() {
    use crate::table::{FlowColumn, Query};
    let dir = TempDir::new("session");
    let pki = test_pki();
    let server = tls_server(&pki);
    let s = crate::Session::proxy(proxy_opts(&dir, &pki), false).unwrap();
    let addr = s.proxy_addr().expect("proxy address");
    assert!(addr.ip().is_loopback());
    let st = s.proxy_status().unwrap();
    assert!(st.running && st.ca_cert.is_some());

    let mut c = connect_tls(addr, server.addr.port(), &[earwig_ca(&dir)], &[b"http/1.1"]).unwrap();
    write!(
        c,
        "GET /session HTTP/1.1\r\nHost: localhost\r\nCookie: sid=cookie-secret-1\r\n\r\n"
    )
    .unwrap();
    let mut body = Vec::new();
    let _ = c.read_to_end(&mut body);
    assert!(wait_for(|| s
        .flows(&Query::<FlowColumn>::default())
        .iter()
        .any(|f| f.decrypted && f.response.is_some())));

    let export = s.export().to_json();
    let ca_pem = std::fs::read_to_string(dir.0.join(CA_CERT_FILE)).unwrap();
    let key_pem = std::fs::read_to_string(dir.0.join(CA_KEY_FILE)).unwrap();
    for secret_line in key_pem
        .lines()
        .chain(ca_pem.lines())
        .filter(|l| !l.starts_with("-----"))
    {
        assert!(!export.contains(secret_line), "CA material in the export");
    }
    assert!(!export.contains("PRIVATE KEY") && !export.contains("BEGIN CERTIFICATE"));
    assert!(!export.contains("cookie-secret-1"));
    assert!(export.contains("\"decrypted\":true"));
    // The status event is replayed to new subscribers.
    let rx = s.subscribe();
    let mut saw = false;
    while let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
        saw |= matches!(e.event, crate::Event::Proxy(_));
    }
    assert!(saw);
    s.stop();
    assert!(wait_for(|| s.proxy_status().is_some_and(|p| !p.running)));
    assert!(s.proxy_addr().is_none());
    assert_proxy_gone(addr, &dir, &server);
}

#[test]
fn a_launched_program_gets_only_per_process_proxy_and_ca_variables() {
    use crate::table::{FlowColumn, LogColumn, Query};
    let dir = TempDir::new("launch");
    let pki = test_pki();
    let server = tls_server(&pki);
    let opts = crate::SessionOptions {
        capture: false,
        proxy: Some(proxy_opts(&dir, &pki)),
        ..crate::SessionOptions::default()
    };
    let url = format!("https://localhost:{}/launched", server.addr.port());
    let curl = std::path::Path::new("/usr/bin/curl").exists();
    // Print only the variables under test (never the whole environment).
    let mut script: String = [
        "HTTPS_PROXY",
        "https_proxy",
        "SSL_CERT_FILE",
        "AWS_CA_BUNDLE",
        "NODE_EXTRA_CA_CERTS",
    ]
    .iter()
    .map(|k| format!("printf '{k}=%s\\n' \"${k}\"; "))
    .collect();
    if curl {
        // The test server is on localhost, which NO_PROXY exempts: clear
        // it for curl alone.
        script.push_str(&format!(
            "NO_PROXY= no_proxy= /usr/bin/curl -sS -H 'Authorization: Bearer launch-secret' {url}; echo; echo curl_exit=$?"
        ));
    }
    let s = crate::Session::launch_with(&["/bin/sh", "-c", &script], opts).unwrap();
    let addr = s.proxy_addr().expect("proxy address");
    assert!(wait_for(|| !s.is_running()));
    let logs: Vec<String> = s
        .logs(&Query::<LogColumn>::default())
        .into_iter()
        .map(|l| l.message)
        .collect();
    let has = |k: &str, v: &str| logs.iter().any(|l| l == &format!("{k}={v}"));
    assert!(has("HTTPS_PROXY", &format!("http://{addr}")), "{logs:?}");
    assert!(has("https_proxy", &format!("http://{addr}")));
    let bundle = dir.0.join(CA_BUNDLE_FILE).display().to_string();
    assert!(has("SSL_CERT_FILE", &bundle) && has("AWS_CA_BUNDLE", &bundle));
    assert!(has(
        "NODE_EXTRA_CA_CERTS",
        &dir.0.join(CA_CERT_FILE).display().to_string()
    ));
    // This process was not changed.
    assert!(std::env::var_os("SSL_CERT_FILE").is_none_or(|v| v.to_string_lossy() != bundle));
    if curl {
        // macOS's curl reads CURL_CA_BUNDLE / SSL_CERT_FILE.
        // curl negotiates HTTP/2 when it can ("h2 hello"), else HTTP/1.1.
        assert!(
            logs.iter().any(|l| l == "hello" || l == "h2 hello"),
            "{logs:?}"
        );
        let flows = s.flows(&Query::<FlowColumn>::default());
        let f = flows.iter().find(|f| f.decrypted).expect("decrypted flow");
        assert_eq!(f.http.as_ref().unwrap().path.as_deref(), Some("/launched"));
        assert!(!format!("{flows:?}").contains("launch-secret"));
    }
    // The proxy stopped with the program.
    assert!(s.proxy_status().is_some_and(|p| !p.running));
}

#[test]
fn a_large_download_is_relayed_whole_with_a_bounded_preview() {
    let dir = TempDir::new("big");
    let pki = test_pki();
    let server = tls_server(&pki);
    let (proxy, rx) = start(proxy_opts(&dir, &pki));
    let mut s = connect_tls(
        proxy.addr(),
        server.addr.port(),
        &[earwig_ca(&dir)],
        &[b"http/1.1"],
    )
    .unwrap();
    write!(s, "GET /big HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut got = Vec::new();
    let _ = s.read_to_end(&mut got);
    let body = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert_eq!(got.len() - body, BIG);
    let g = collect(&rx, |g| http_flow(g).is_some());
    let f = http_flow(&g).unwrap();
    let r = f.response.as_ref().unwrap();
    assert_eq!(r.body_len, Some(BIG as u64));
    assert!(r.body_preview.as_ref().is_none_or(|p| p.len() <= 64 * 1024));
    assert!(f.bytes_in as usize >= BIG);
}

fn shared_opts(dir: &TempDir, state: &TempDir, pki: &TestPki) -> crate::SharedProxyOptions {
    crate::SharedProxyOptions {
        proxy: proxy_opts(dir, pki),
        state_dir: Some(state.0.clone()),
        owner: "test".into(),
        ..Default::default()
    }
}

#[test]
fn a_shared_proxy_publishes_its_state_once_and_removes_it_when_stopped() {
    use super::shared::{SharedProxyStatus, shared_status, state_path};
    let dir = TempDir::new("shared-ca");
    let state = TempDir::new("shared-state");
    let pki = test_pki();
    let server = tls_server(&pki);
    let s = crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)).unwrap();
    let addr = s.proxy_addr().unwrap();
    assert!(is_this_proxy(addr, &dir, &server));
    let st = shared_status(&state.0);
    let running = st.running().expect("running").clone();
    assert_eq!(running.address, addr);
    assert_eq!(running.pid, std::process::id());
    assert_eq!(running.owner, "test");
    assert_eq!(running.ca_bundle, dir.0.join(CA_BUNDLE_FILE));
    assert_eq!(s.shared_proxy_state(), Some(running.clone()));
    let meta = std::fs::metadata(state_path(&state.0)).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        std::fs::metadata(&state.0).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // Only one at a time, also within one process.
    match crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)) {
        Err(crate::Error::SharedProxyRunning(Some(other))) => assert_eq!(*other, running),
        other => panic!("second start: {:?}", other.map(|s| s.id().to_string())),
    }
    let rx = s.subscribe();
    // The state file is gone when `stop` returns.
    s.stop();
    assert_eq!(shared_status(&state.0), SharedProxyStatus::NotRunning);
    let mut exited = false;
    while let Ok(e) = rx.recv_timeout(Duration::from_secs(5)) {
        if matches!(e.event, crate::Event::Exited(_)) {
            exited = true;
            break;
        }
    }
    assert!(exited, "a stopped proxy session ends with `exited`");
    assert_proxy_gone(addr, &dir, &server);
    // And the next one can start.
    let s2 = crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)).unwrap();
    assert!(shared_status(&state.0).running().is_some());
    drop(s2);
    assert_eq!(shared_status(&state.0), SharedProxyStatus::NotRunning);
}

#[test]
fn a_stop_request_turns_off_whoever_runs_the_shared_proxy() {
    use super::shared::{
        STOP_FILE, StopOutcome, request_stop, shared_status, stop, stop_requested,
    };
    let dir = TempDir::new("stopreq-ca");
    let state = TempDir::new("stopreq-state");
    let pki = test_pki();
    let s = crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)).unwrap();
    let running = shared_status(&state.0).running().unwrap().clone();
    // A request for another proxy (an older start) is ignored.
    let older = super::shared::SharedProxyState {
        started_ms: running.started_ms - 1,
        ..running.clone()
    };
    request_stop(&state.0, &older).unwrap();
    assert!(!stop_requested(&state.0, &running));
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        s.is_running(),
        "a request naming another proxy stops nothing"
    );
    // `stop` asks, and the session stops itself (no signal).
    match stop(&state.0, Duration::from_secs(5)).unwrap() {
        StopOutcome::Stopped(st) => assert_eq!(st, running),
        other => panic!("{other:?}"),
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while s.is_running() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!s.is_running());
    assert!(shared_status(&state.0).running().is_none());
    assert!(!state.0.join(STOP_FILE).exists(), "the request is cleared");
    assert_eq!(
        stop(&state.0, Duration::from_secs(1)).unwrap(),
        StopOutcome::NotRunning
    );
    // A later proxy is not stopped by the earlier request.
    let s2 = crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert!(s2.is_running());
}

#[test]
fn a_crashed_owner_leaves_a_stale_file_that_the_next_owner_replaces() {
    use super::shared::{SharedProxyState, SharedProxyStatus, shared_status, write_state_file};
    let dir = TempDir::new("crash-ca");
    let state = TempDir::new("crash-state");
    let pki = test_pki();
    // An owner that died without cleaning up: its pid is gone.
    let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let dead = c.id();
    c.wait().unwrap();
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::write(dir.0.join(CA_CERT_FILE), "x").unwrap();
    std::fs::write(dir.0.join(CA_BUNDLE_FILE), "x").unwrap();
    let old = SharedProxyState::new(
        "127.0.0.1:9".parse().unwrap(),
        dead,
        dir.0.join(CA_CERT_FILE),
        dir.0.join(CA_BUNDLE_FILE),
        "crashed",
    );
    write_state_file(&state.0, &old).unwrap();
    assert!(matches!(
        shared_status(&state.0),
        SharedProxyStatus::Stale { .. }
    ));
    let s = crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)).unwrap();
    let now = shared_status(&state.0);
    assert_eq!(now.running().map(|r| r.pid), Some(std::process::id()));
    drop(s);
}

#[test]
fn flows_through_a_standalone_proxy_name_their_client_process() {
    use crate::table::{FlowColumn, Query};
    let dir = TempDir::new("attr");
    let pki = test_pki();
    let server = tls_server(&pki);
    let s = crate::Session::proxy(proxy_opts(&dir, &pki), false).unwrap();
    let addr = s.proxy_addr().unwrap();
    let mut c = connect_tls(addr, server.addr.port(), &[earwig_ca(&dir)], &[b"http/1.1"]).unwrap();
    write!(c, "GET /who HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut body = Vec::new();
    let _ = c.read_to_end(&mut body);
    assert!(wait_for(|| s
        .flows(&Query::<FlowColumn>::default())
        .iter()
        .any(|f| f.response.is_some())));
    let flows = s.flows(&Query::<FlowColumn>::default());
    let f = flows.iter().find(|f| f.response.is_some()).unwrap();
    // This test process is the client.
    assert_eq!(f.pid, Some(std::process::id()));
    let me = crate::platform::process_info(std::process::id())
        .unwrap()
        .name;
    assert_eq!(f.process.as_deref(), Some(me.as_str()));
    assert!(crate::Tabular::cell(f, FlowColumn::Process, 0).contains(&me));
}

/// End to end: a zsh with the integration on runs curl through the
/// shared proxy; the flow is decrypted and labelled `curl`; after the
/// proxy stops, the same zsh's next prompt has a clean environment.
#[test]
fn a_zsh_that_opted_in_sends_curl_through_the_shared_proxy_and_lets_go() {
    use super::shell::{Shell, ShellInitOptions, shell_init};
    use crate::table::{FlowColumn, Query};
    if !std::path::Path::new("/bin/zsh").exists() || !std::path::Path::new("/usr/bin/curl").exists()
    {
        return;
    }
    let dir = TempDir::new("e2e-ca");
    let state = TempDir::new("e2e-state");
    let home = TempDir::new("e2e-home");
    std::fs::create_dir_all(&home.0).unwrap();
    let pki = test_pki();
    let server = tls_server(&pki);
    let s = crate::Session::shared_proxy(shared_opts(&dir, &state, &pki)).unwrap();
    let init = shell_init(
        Shell::Zsh,
        &ShellInitOptions {
            state_dir: Some(state.0.clone()),
            ..Default::default()
        },
    );
    let script = r#"
eval "$EARWIG_TEST_INIT" || exit 9
earwig-proxy on
# The test server is on localhost, which NO_PROXY exempts: clear it for
# curl alone (the shell's own NO_PROXY stays earwig's).
NO_PROXY= no_proxy= /usr/bin/curl -sS "https://localhost:$PORT/e2e" -o "$H/body"
echo "curl_exit=$?"
: > "$H/curl-done"
i=0
while [[ ! -e "$H/stopped" ]] && (( i++ < 400 )); do sleep 0.05; done
_earwig_precmd
for n in HTTPS_PROXY SSL_CERT_FILE NODE_EXTRA_CA_CERTS EARWIG_PROXY_ACTIVE; do
  if (( ${+parameters[$n]} )); then print -r -- "after $n=${(P)n}"; else print -r -- "after $n unset"; fi
done
"#;
    let child = std::process::Command::new("/bin/zsh")
        .args(["-f", "-c", script])
        .env_clear()
        .env("HOME", &home.0)
        .env("ZDOTDIR", &home.0)
        .env("PATH", "/usr/bin:/bin")
        .env("H", &home.0)
        .env("PORT", server.addr.port().to_string())
        .env("EARWIG_TEST_INIT", &init)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    assert!(
        wait_for(|| home.0.join("curl-done").exists()),
        "curl did not finish"
    );
    assert!(wait_for(|| s
        .flows(&Query::<FlowColumn>::default())
        .iter()
        .any(|f| f.decrypted && f.response.is_some())));
    let flows = s.flows(&Query::<FlowColumn>::default());
    let f = flows
        .iter()
        .find(|f| f.decrypted && f.response.is_some())
        .unwrap();
    assert_eq!(f.http.as_ref().unwrap().path.as_deref(), Some("/e2e"));
    assert_eq!(f.process.as_deref(), Some("curl"), "{f:?}");
    assert!(f.pid.is_some());
    let body = std::fs::read_to_string(home.0.join("body")).unwrap_or_default();
    assert!(body == "hello" || body == "h2 hello", "{body:?}");

    s.stop();
    assert!(!state.0.join(super::shared::STATE_FILE).exists());
    std::fs::write(home.0.join("stopped"), "").unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("earwig-proxy: on. Commands started"),
        "{stdout}"
    );
    assert!(stdout.contains("curl_exit=0"), "{stdout}");
    for n in [
        "HTTPS_PROXY",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
        "EARWIG_PROXY_ACTIVE",
    ] {
        assert!(
            stdout.contains(&format!("after {n} unset")),
            "{n}: {stdout}"
        );
    }
}
