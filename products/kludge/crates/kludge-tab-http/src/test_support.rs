//! Test helpers shared by the crate's test modules.

use std::collections::BTreeMap;
use std::sync::Mutex;

use kludge_storage::{KvStore, StorageResult};

type Rows = BTreeMap<(String, Vec<u8>), Vec<u8>>;

/// An in-memory `KvStore`.
#[derive(Default)]
pub(crate) struct MemKv(Mutex<Rows>);

impl KvStore for MemKv {
    fn get(&self, t: &str, k: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(&(t.to_string(), k.to_vec()))
            .cloned())
    }
    fn put(&self, t: &str, k: &[u8], v: &[u8]) -> StorageResult<()> {
        self.0
            .lock()
            .unwrap()
            .insert((t.to_string(), k.to_vec()), v.to_vec());
        Ok(())
    }
    fn delete(&self, t: &str, k: &[u8]) -> StorageResult<()> {
        self.0.lock().unwrap().remove(&(t.to_string(), k.to_vec()));
        Ok(())
    }
    fn iter(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|((tt, _), _)| tt == t)
            .skip(skip)
            .take(limit)
            .map(|((_, k), v)| (k.clone(), v.clone()))
            .collect())
    }
    fn iter_keys(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
        Ok(self
            .iter(t, skip, limit)?
            .into_iter()
            .map(|(k, _)| k)
            .collect())
    }
    fn len(&self, t: &str) -> StorageResult<usize> {
        Ok(self.iter(t, 0, usize::MAX)?.len())
    }
    fn clear(&self, _: &str) -> StorageResult<()> {
        Ok(())
    }
    fn tables(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }
    fn flush(&self) -> StorageResult<()> {
        Ok(())
    }
}

impl MemKv {
    /// Whether `needle` is in any row (table, key or value) - a test that
    /// a secret was never written.
    pub(crate) fn holds(&self, needle: &str) -> bool {
        let n = needle.as_bytes();
        let has = |b: &[u8]| b.windows(n.len()).any(|w| w == n);
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|((t, k), v)| has(t.as_bytes()) || has(k) || has(v))
    }
}

/// Copy `src` (a fixture folder) to `dst`, recursively.
pub(crate) fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap().flatten() {
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), &to).unwrap();
        }
    }
}

/// A fixture under `tests/fixtures`.
pub(crate) fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Draw `t` into a `w` x `h` test terminal; the screen as text.
pub(crate) fn screen(t: &mut crate::HttpTab, w: u16, h: u16) -> String {
    use kludge_tab_api::Tab;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    term.draw(|f| t.render(f, f.area())).unwrap();
    let b = term.backend().buffer();
    (0..b.area.height)
        .map(|y| {
            (0..b.area.width)
                .map(|x| b[(x, y)].symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// Type `s`: `\n` Enter, `\t` Tab, `\x1b` Esc, `\x08` Backspace.
pub(crate) fn keys(t: &mut crate::HttpTab, s: &str) {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use kludge_tab_api::Tab;
    for c in s.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\t' => KeyCode::Tab,
            '\x1b' => KeyCode::Esc,
            '\x08' => KeyCode::Backspace,
            c => KeyCode::Char(c),
        };
        t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }
}

/// Poll `t` until `done` holds (60 s at most); whether it did.
///
/// The bound only catches a hang: every caller waits for a state that
/// must come, so a loaded machine (load 20-60 during release builds)
/// costs time, never a failure. Don't use it to prove something *doesn't*
/// happen - that would wait the full minute.
pub(crate) fn settle(t: &mut crate::HttpTab, done: impl Fn(&crate::HttpTab) -> bool) -> bool {
    use kludge_tab_api::Tab;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        t.poll();
        if done(t) {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A clipboard in memory; clones share the text.
#[derive(Clone, Default)]
pub(crate) struct MemClip(pub std::sync::Arc<Mutex<String>>);

impl kludge_tab_api::Clip for MemClip {
    fn get(&mut self) -> Result<String, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&mut self, t: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = t.to_string();
        Ok(())
    }
}

/// Press `code` (no modifiers).
pub(crate) fn press(t: &mut crate::HttpTab, code: crossterm::event::KeyCode) {
    use crossterm::event::{Event, KeyEvent, KeyModifiers};
    use kludge_tab_api::Tab;
    t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// A tab over `kv` whose collection `api` holds requests `r1`..`rN`.
pub(crate) fn tab_with_requests(
    rt: &tokio::runtime::Runtime,
    kv: std::sync::Arc<dyn KvStore>,
    n: usize,
) -> crate::HttpTab {
    let mut c = crate::Collection {
        name: "api".into(),
        ..crate::Collection::default()
    };
    for i in 1..=n {
        let mut r = crate::import::blank_request(&format!("r{i}"), "GET");
        r.url = format!("https://example.invalid/r{i}");
        c.requests.push(r);
    }
    crate::import::save_row(&*kv, &c).unwrap();
    let mut t = crate::HttpTab::new(
        kv,
        rt.handle().clone(),
        &kludge_tab_api::SessionCtx::default(),
    );
    // These tests walk the tree: start it open (`[http] tree_start`).
    t.apply_tree_start(kludge_config::TreeStart::Open);
    t
}

/// A request the test server read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Req {
    #[allow(dead_code)]
    pub method: String,
    pub path: String,
    /// Header names lowercased.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Req {
    /// The first header named `name` (any case).
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A plain HTTP/1.1 response with `Connection: close`.
pub(crate) fn respond(s: &mut std::net::TcpStream, status: u16, ct: &str, body: &str) {
    use std::io::Write;
    let _ = write!(
        s,
        "HTTP/1.1 {status} X\r\ncontent-type: {ct}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = s.flush();
}

/// A local HTTP server on `127.0.0.1:0` (a thread per connection), each
/// request handed to `handler` with the stream to answer on. Returns
/// `http://127.0.0.1:<port>`. No network: loopback only.
pub(crate) fn serve(
    handler: impl Fn(Req, &mut std::net::TcpStream) + Send + Sync + 'static,
) -> String {
    use std::io::{BufRead, BufReader, Read};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = std::sync::Arc::new(handler);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { break };
            let handler = handler.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let path = parts.next().unwrap_or("").to_string();
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                    }
                }
                let len: usize = headers
                    .iter()
                    .find(|(k, _)| k == "content-length")
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                let req = Req {
                    method,
                    path,
                    headers,
                    body: String::from_utf8_lossy(&body).into_owned(),
                };
                handler(req, &mut stream);
            });
        }
    });
    format!("http://{addr}")
}

/// A loopback HTTPS server with the `tests/fixtures/tls` server
/// certificate (signed by its test CA); with `require_client` it asks for
/// a client certificate signed by the same CA and refuses a handshake
/// without one. Every request is answered `200 mtls ok`. Returns
/// `https://127.0.0.1:<port>`.
pub(crate) fn serve_tls(require_client: bool) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls::{
        self, RootCertStore,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
        server::WebPkiClientVerifier,
    };
    let dir = fixture("tls");
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(dir.join("server.pem"))
        .unwrap()
        .map(|c| c.unwrap())
        .collect();
    let key = PrivateKeyDer::from_pem_file(dir.join("server.key")).unwrap();
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap();
    let config = if require_client {
        let mut roots = RootCertStore::empty();
        for c in CertificateDer::pem_file_iter(dir.join("ca.pem")).unwrap() {
            roots.add(c.unwrap()).unwrap();
        }
        let verifier =
            WebPkiClientVerifier::builder_with_provider(std::sync::Arc::new(roots), provider)
                .build()
                .unwrap();
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .unwrap()
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap()
    };
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = vec![0u8; 8192];
                    let mut got = Vec::new();
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tls.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    let body = "mtls ok";
                    let _ = tls
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                    let _ = tls.shutdown().await;
                });
            }
        });
    });
    format!("https://127.0.0.1:{}", addr.port())
}

/// A multi-thread runtime for tests that really send (to `serve`).
pub(crate) fn net_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}
