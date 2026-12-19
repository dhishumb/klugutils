//! `yoink serve`: the master hands its vault, read-only, to the replicas
//! the owner listed, over Tailscale only.
//!
//! - **Where it listens:** this machine's Tailscale IPv4 address and
//!   `[serve] port`, nothing else (never 0.0.0.0, never the LAN). With no
//!   Tailscale address (no Tailscale, stopped, logged out) it says so in
//!   one line and exits 0, serving nothing.
//! - **Whom it serves:** each caller's address is looked up with
//!   `tailscaled` (`tailscale whois`), and only a device named in `[serve]
//!   devices` (its MagicDNS machine name, or its 100.x address) is served;
//!   an empty list serves nobody. `config.toml` is read again on every
//!   request, so taking a device off the list stops its next pull without
//!   a restart.
//! - **What it serves:** three fixed routes, `GET` only: `/v1/state` (the
//!   current snapshot's counter, sha256 and size), `/v1/snapshot` (the
//!   vault's two encrypted files, `yoink_core::replica`) and `/v1/vault.key`
//!   (the key wrapped with the transfer password). No other path, no
//!   folder listing. It holds no key, opens no keystore and decrypts
//!   nothing: a bug here leaks only what a stolen disk would.
//! - **Bounded:** at most [`MAX_CONNECTIONS`] at once (more get a 503 and
//!   are closed), a request head of at most 8 KiB read within
//!   [`HEAD_TIMEOUT`], writes within [`WRITE_TIMEOUT`] each and a whole
//!   answer within [`ANSWER_DEADLINE`]; one snapshot file (0600, in the
//!   data folder) and its few facts in memory, the file replaced when the
//!   vault changes and deleted after [`SNAPSHOT_IDLE`] unused, at
//!   SIGTERM / SIGINT, and at the next start.

use crate::clock::{Clock, Since};
use crate::config::AppConfig;
use crate::storage::Layout;
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use yoink_core::replica::{self, Snapshot};
use yoink_core::{Error, Result};

/// Connections served at once; more are answered 503 and closed.
pub const MAX_CONNECTIONS: usize = 4;
/// The request head, read within this.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(5);
/// Each write of an answer.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// A whole answer (the snapshot is a few MiB at most).
pub const ANSWER_DEADLINE: Duration = Duration::from_secs(120);
/// The largest request head read.
pub const MAX_HEAD: usize = 8 * 1024;
/// A snapshot unused this long is deleted (nothing held over a day).
pub const SNAPSHOT_IDLE: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a snapshot may wait for the vault to be still.
pub const SNAPSHOT_DEADLINE: Duration = Duration::from_secs(5);
/// The largest `vault.key` served.
pub const MAX_KEY_FILE: u64 = 64 * 1024;
/// `tailscale` gets this long per call.
pub const TAILSCALE_TIMEOUT: Duration = Duration::from_secs(3);
/// The snapshot file in the data folder.
pub const SNAPSHOT_FILE: &str = "serve-snapshot";

/// A device on the tailnet, as `tailscaled` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The MagicDNS machine name, lowercase (`laptop`).
    pub name: String,
}

/// This machine's place on the tailnet: the real one asks `tailscale`; a
/// test brings a stand-in.
pub trait Tailnet: Send + Sync {
    /// This machine's Tailscale IPv4 address; `Err(why)` when there is none.
    fn address(&self) -> std::result::Result<IpAddr, String>;
    /// The device at `peer`; `None` when `tailscaled` does not know it.
    fn whois(&self, peer: IpAddr) -> Option<Device>;
}

/// Whether `device` at `peer` is on the `allowed` list: its machine name
/// (any case) or its address. An empty list allows nobody.
pub fn allowed(allowed: &[String], device: Option<&Device>, peer: IpAddr) -> bool {
    let peer = peer.to_string();
    allowed.iter().map(|a| a.trim()).any(|a| {
        !a.is_empty()
            && (a == peer
                || device.is_some_and(|d| {
                    a.eq_ignore_ascii_case(&d.name)
                        || a.split('.')
                            .next()
                            .is_some_and(|first| first.eq_ignore_ascii_case(&d.name))
                }))
    })
}

/// The real tailnet: the `tailscale` CLI, each call bounded by
/// [`TAILSCALE_TIMEOUT`] and killed after it. (The CLI rather than
/// `tailscaled`'s local API: the API's socket is in a different place on
/// macOS's app, the standalone macOS daemon and Linux, and the CLI finds
/// it on each.)
pub struct TailscaleCli {
    bin: Option<PathBuf>,
}

/// Where `tailscale` is looked for besides `$PATH` (a systemd user unit's
/// `PATH` is short).
const TAILSCALE_PATHS: [&str; 5] = [
    "/usr/bin/tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
    "/usr/sbin/tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

impl TailscaleCli {
    pub fn find() -> TailscaleCli {
        let on_path = std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("tailscale"))
                .find(|c| c.is_file())
        });
        TailscaleCli {
            bin: on_path.or_else(|| {
                TAILSCALE_PATHS
                    .iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file())
            }),
        }
    }

    fn run(&self, args: &[&str]) -> std::result::Result<String, String> {
        let bin = self.bin.as_ref().ok_or("Tailscale is not installed")?;
        run_bounded(bin, args, TAILSCALE_TIMEOUT, 64 * 1024)
    }
}

impl Tailnet for TailscaleCli {
    fn address(&self) -> std::result::Result<IpAddr, String> {
        let out = self.run(&["ip", "-4"])?;
        out.lines()
            .find_map(|l| l.trim().parse::<IpAddr>().ok())
            .ok_or_else(|| "tailscale ip -4 gave no address".to_string())
    }

    fn whois(&self, peer: IpAddr) -> Option<Device> {
        let out = self.run(&["whois", "--json", &peer.to_string()]).ok()?;
        whois_device(&out)
    }
}

/// The device in `tailscale whois --json`'s answer: `Node.ComputedName`,
/// else the first label of `Node.Name` (`laptop.tail1234.ts.net.`). Both
/// are given by the tailnet's control server; the name a device reports
/// for itself (`Hostinfo.Hostname`) is not trusted.
pub fn whois_device(json: &str) -> Option<Device> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let node = v.get("Node")?;
    let name = node
        .get("ComputedName")
        .and_then(|n| n.as_str())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| {
            node.get("Name")
                .and_then(|n| n.as_str())
                .and_then(|n| n.split('.').next())
                .filter(|n| !n.is_empty())
                .map(str::to_string)
        })?;
    Some(Device {
        name: name.to_ascii_lowercase(),
    })
}

/// Run `bin args` with no stdin, at most `limit` bytes of stdout, killed
/// after `timeout`. Its stdout when it exits 0.
pub fn run_bounded(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
    limit: u64,
) -> std::result::Result<String, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = (&mut stdout).take(limit).read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} did not answer within {}s",
                    bin.display(),
                    timeout.as_secs()
                ));
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else {
        Err(format!(
            "{} {} failed ({status})",
            bin.display(),
            args.join(" ")
        ))
    }
}

/// Debug builds only: `YOINK_TEST_TAILNET=<dir>` stands in for Tailscale.
/// `<dir>/ip` is this machine's address (no file: no tailnet) and
/// `<dir>/whois` the machine name every caller has (no file: unknown),
/// both read on every call so a test can change them between requests.
pub struct TestTailnet {
    pub dir: PathBuf,
}

pub const TEST_TAILNET_VAR: &str = "YOINK_TEST_TAILNET";

impl Tailnet for TestTailnet {
    fn address(&self) -> std::result::Result<IpAddr, String> {
        let raw = std::fs::read_to_string(self.dir.join("ip"))
            .map_err(|_| "no tailnet (test stand-in)".to_string())?;
        raw.trim().parse().map_err(|e| format!("test ip: {e}"))
    }

    fn whois(&self, _peer: IpAddr) -> Option<Device> {
        let raw = std::fs::read_to_string(self.dir.join("whois")).ok()?;
        let name = raw.trim();
        (!name.is_empty()).then(|| Device {
            name: name.to_ascii_lowercase(),
        })
    }
}

/// The tailnet this process uses: the test stand-in in a debug build with
/// [`TEST_TAILNET_VAR`] set, else `tailscale`.
pub fn tailnet() -> Arc<dyn Tailnet> {
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os(TEST_TAILNET_VAR).filter(|v| !v.is_empty())
    {
        return Arc::new(TestTailnet { dir: d.into() });
    }
    Arc::new(TailscaleCli::find())
}

/// What a running server serves and whom: `devices` is asked on every
/// request (the CLI reads `config.toml` again).
pub struct Served {
    pub dir: PathBuf,
    pub db: PathBuf,
    pub key_file: PathBuf,
    pub devices: Box<dyn Fn() -> Vec<String> + Send + Sync>,
}

/// The snapshot on disk and what is known of it.
struct Current {
    snap: Snapshot,
    counter: u64,
    used: Since,
}

struct Shared {
    served: Served,
    tailnet: Arc<dyn Tailnet>,
    current: Mutex<Option<Current>>,
    counter: Mutex<u64>,
    active: AtomicUsize,
    last_log: Mutex<Option<Instant>>,
}

impl Shared {
    fn snapshot_path(&self) -> PathBuf {
        self.served.dir.join(SNAPSHOT_FILE)
    }

    /// One line to stderr (the journal), at most one a second so a caller
    /// that keeps knocking cannot fill the log.
    fn log(&self, line: &str) {
        let mut last = self.last_log.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
        eprintln!("yoink serve: {line}");
    }

    /// The snapshot of the vault as it is now: the one there when the
    /// files have not changed since it was taken, else a new one (the old
    /// file replaced). Its hash, length, counter and an open handle.
    fn fresh(&self) -> Result<(String, u64, u64, std::fs::File)> {
        let mut cur = self.current.lock().unwrap_or_else(|p| p.into_inner());
        let now = replica::stamp(&self.served.db)?;
        if now.db.is_none() {
            *cur = None;
            let _ = std::fs::remove_file(self.snapshot_path());
            return Err(Error::Missing("no vault here yet (yoink init)".into()));
        }
        let reuse = cur
            .as_ref()
            .is_some_and(|c| c.snap.source == now && c.snap.path.exists());
        if !reuse {
            let snap =
                replica::take_snapshot(&self.served.db, &self.snapshot_path(), SNAPSHOT_DEADLINE)?;
            let mut counter = self.counter.lock().unwrap_or_else(|p| p.into_inner());
            if cur.as_ref().map(|c| &c.snap.hash) != Some(&snap.hash) {
                *counter += 1;
            }
            *cur = Some(Current {
                snap,
                counter: *counter,
                used: Since::now(),
            });
        }
        let c = cur.as_mut().ok_or(Error::NotFound)?;
        c.used = Since::now();
        let f = std::fs::File::open(&c.snap.path)?;
        Ok((c.snap.hash.clone(), c.snap.len, c.counter, f))
    }

    /// Delete the snapshot when unused for `idle` (or at once with zero).
    fn sweep(&self, idle: Duration, clock_of: impl Fn(&Since) -> Duration) {
        let mut cur = self.current.lock().unwrap_or_else(|p| p.into_inner());
        if cur.as_ref().is_some_and(|c| clock_of(&c.used) >= idle) {
            *cur = None;
            let _ = std::fs::remove_file(self.snapshot_path());
        }
    }
}

/// Remove what a server leaves: the snapshot and its temp file.
pub fn remove_snapshots(dir: &Path) {
    for f in [SNAPSHOT_FILE.to_string(), format!("{SNAPSHOT_FILE}.tmp")] {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

/// Serve `served` on `addr` until `stop` is set: the accept loop, at most
/// [`MAX_CONNECTIONS`] handlers, the 24 h sweep, and the snapshot removed
/// on the way out. `bound` hears the address once listening.
pub fn run(
    served: Served,
    tailnet: Arc<dyn Tailnet>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    bound: Option<std::sync::mpsc::Sender<SocketAddr>>,
) -> Result<()> {
    let listener = TcpListener::bind(addr)
        .map_err(|e| Error::Msg(format!("serve: cannot listen on {addr}: {e}")))?;
    listener.set_nonblocking(true)?;
    let local = listener.local_addr()?;
    remove_snapshots(&served.dir);
    let shared = Arc::new(Shared {
        served,
        tailnet,
        current: Mutex::new(None),
        counter: Mutex::new(0),
        active: AtomicUsize::new(0),
        last_log: Mutex::new(None),
    });
    if let Some(tx) = bound {
        let _ = tx.send(local);
    }
    let mut last_sweep = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let _ = stream.set_nonblocking(false);
                if shared.active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    answer_text(&stream, 503, "busy: too many pulls at once; try again");
                    continue;
                }
                shared.active.fetch_add(1, Ordering::SeqCst);
                let sh = shared.clone();
                let spawned = std::thread::Builder::new()
                    .name("yoink-serve-conn".into())
                    .spawn(move || {
                        handle(&sh, stream, peer);
                        sh.active.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    shared.active.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                shared.log(&format!("accept: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        if last_sweep.elapsed() >= Duration::from_secs(60) {
            last_sweep = Instant::now();
            shared.sweep(SNAPSHOT_IDLE, |s| s.elapsed());
        }
    }
    // Let answers under way finish (each is bounded), then clean up.
    let start = Instant::now();
    while shared.active.load(Ordering::SeqCst) > 0 && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    *shared.current.lock().unwrap_or_else(|p| p.into_inner()) = None;
    remove_snapshots(&shared.served.dir);
    Ok(())
}

/// The request line's method and path, from at most [`MAX_HEAD`] bytes
/// read within [`HEAD_TIMEOUT`].
fn read_request(stream: &mut TcpStream) -> std::result::Result<(String, String), u16> {
    let start = Instant::now();
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.windows(2).any(|w| w == b"\n\n") {
            break;
        }
        if buf.len() >= MAX_HEAD {
            return Err(431);
        }
        if start.elapsed() >= HEAD_TIMEOUT {
            return Err(408);
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err(400),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Err(400),
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let line = head.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(m), Some(p), Some(v)) if v.starts_with("HTTP/1.") => {
            Ok((m.to_string(), p.to_string()))
        }
        _ => Err(400),
    }
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "Service Unavailable",
    }
}

fn head(code: u16, kind: &str, len: u64, extra: &str) -> String {
    format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra}\r\n",
        reason(code)
    )
}

/// A one-line plain-text answer, and the connection closed.
fn answer_text(mut stream: &TcpStream, code: u16, line: &str) {
    let body = format!("{line}\n");
    let _ =
        stream.write_all(head(code, "text/plain; charset=utf-8", body.len() as u64, "").as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

fn handle(sh: &Shared, mut stream: TcpStream, peer: SocketAddr) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let (method, path) = match read_request(&mut stream) {
        Ok(r) => r,
        Err(code) => return answer_text(&stream, code, reason(code)),
    };
    // Who it is, before anything else is looked at.
    let devices = (sh.served.devices)();
    let device = sh.tailnet.whois(peer.ip());
    if !allowed(&devices, device.as_ref(), peer.ip()) {
        let who = device
            .as_ref()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| format!("{} (unknown to tailscaled)", peer.ip()));
        let line = if devices.is_empty() {
            format!("{who} refused: [serve] devices is empty here, so this machine serves nobody")
        } else {
            format!("{who} refused: it is not in [serve] devices here")
        };
        sh.log(&line);
        return answer_text(&stream, 403, &line);
    }
    if method != "GET" {
        return answer_text(&stream, 405, "GET only");
    }
    match path.as_str() {
        "/v1/state" => match sh.fresh() {
            Ok((hash, len, counter, _)) => {
                let body = serde_json::json!({
                    "v": 1, "counter": counter, "hash": hash, "bytes": len,
                })
                .to_string();
                let _ = stream
                    .write_all(head(200, "application/json", body.len() as u64, "").as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
            Err(e) => snapshot_failed(sh, &stream, e),
        },
        "/v1/snapshot" => match sh.fresh() {
            Ok((hash, len, _, file)) => {
                let extra = format!("X-Yoink-Hash: {hash}\r\n");
                if stream
                    .write_all(head(200, "application/octet-stream", len, &extra).as_bytes())
                    .is_ok()
                {
                    send_file(file, &mut stream, len);
                }
            }
            Err(e) => snapshot_failed(sh, &stream, e),
        },
        "/v1/vault.key" => match read_small(&sh.served.key_file, MAX_KEY_FILE) {
            Some(bytes) => {
                let _ = stream.write_all(
                    head(200, "application/octet-stream", bytes.len() as u64, "").as_bytes(),
                );
                let _ = stream.write_all(&bytes);
            }
            None => answer_text(&stream, 404, "no vault.key here"),
        },
        _ => return answer_text(&stream, 404, "no such route"),
    }
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

fn snapshot_failed(sh: &Shared, stream: &TcpStream, e: Error) {
    match e {
        Error::Missing(line) => answer_text(stream, 404, &line),
        e => {
            sh.log(&format!("no snapshot: {e}"));
            answer_text(stream, 503, &format!("busy: {e}; try again"));
        }
    }
}

/// Stream `len` bytes of `file`, within [`ANSWER_DEADLINE`].
fn send_file(file: std::fs::File, stream: &mut TcpStream, len: u64) {
    let start = Instant::now();
    let mut from = file.take(len);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if start.elapsed() > ANSWER_DEADLINE {
            return;
        }
        match from.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if stream.write_all(&buf[..n]).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn read_small(p: &Path, limit: u64) -> Option<Vec<u8>> {
    let f = std::fs::File::open(p).ok()?;
    if f.metadata().ok()?.len() > limit {
        return None;
    }
    let mut v = Vec::new();
    f.take(limit).read_to_end(&mut v).ok()?;
    Some(v)
}

/// `yoink serve`: the vault at `layout`, to the devices `config.toml`
/// lists, on this machine's Tailscale address. One line and exit 0 when
/// there is no Tailscale address or no vault; exit 1 when the port is
/// taken.
pub fn serve(layout: &Layout, tailnet: Arc<dyn Tailnet>) -> Result<()> {
    if let Some(host) = layout.replica_of() {
        return Err(Error::Usage(format!(
            "serve refused: this machine is a replica of {host}; only the master serves"
        )));
    }
    let ip = match tailnet.address() {
        Ok(ip) => ip,
        Err(why) => {
            eprintln!("yoink serve: no Tailscale address here ({why}); serving nothing");
            return Ok(());
        }
    };
    if !layout.db.exists() {
        eprintln!(
            "yoink serve: no vault at {} (yoink init makes one); serving nothing",
            layout.db.display()
        );
        return Ok(());
    }
    let dir = layout.dir.clone();
    let config_dir = dir.clone();
    let devices = Box::new(move || {
        AppConfig::load(&config_dir)
            .map(|c| c.serve.devices)
            .unwrap_or_default()
    });
    let listed = (devices)();
    let addr = SocketAddr::new(ip, layout.config.serve.port());
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(sig, stop.clone())
            .map_err(|e| Error::Msg(format!("serve: signal: {e}")))?;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let served = Served {
        dir,
        db: layout.db.clone(),
        key_file: layout.key_file.clone(),
        devices,
    };
    let stop2 = stop.clone();
    let worker = std::thread::spawn(move || run(served, tailnet, addr, stop2, Some(tx)));
    if let Ok(at) = rx.recv() {
        eprintln!(
            "yoink serve: serving {} read-only on {at} to {}",
            layout.db.display(),
            if listed.is_empty() {
                "nobody yet ([serve] devices is empty)".to_string()
            } else {
                listed.join(", ")
            }
        );
    }
    worker
        .join()
        .unwrap_or_else(|_| Err(Error::Msg("serve: the server stopped".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_devices_are_allowed_and_an_empty_list_allows_nobody() {
        let ip: IpAddr = "100.64.0.7".parse().unwrap();
        let laptop = Device {
            name: "laptop".into(),
        };
        let list = vec!["Laptop".to_string()];
        assert!(allowed(&list, Some(&laptop), ip));
        assert!(allowed(
            &["laptop.tail1234.ts.net".into()],
            Some(&laptop),
            ip
        ));
        assert!(allowed(&["100.64.0.7".into()], None, ip));
        assert!(!allowed(
            &list,
            Some(&Device {
                name: "work".into()
            }),
            ip
        ));
        assert!(!allowed(&list, None, ip), "unknown to tailscaled");
        assert!(!allowed(&[], Some(&laptop), ip), "empty serves nobody");
        assert!(!allowed(&["  ".into()], Some(&laptop), ip));
        assert!(
            !allowed(&["lap".into()], Some(&laptop), ip),
            "whole names only"
        );
    }

    #[test]
    fn whois_names_the_device_by_its_control_given_name_only() {
        let j = r#"{"Node":{"Name":"laptop.tail1234.ts.net.","ComputedName":"Laptop","Hostinfo":{"Hostname":"megabox"}},"UserProfile":{}}"#;
        assert_eq!(whois_device(j).unwrap().name, "laptop");
        let j = r#"{"Node":{"Name":"phone.tail1234.ts.net.","Hostinfo":{"Hostname":"megabox"}}}"#;
        assert_eq!(whois_device(j).unwrap().name, "phone");
        assert_eq!(
            whois_device(r#"{"Node":{"Hostinfo":{"Hostname":"megabox"}}}"#),
            None
        );
        assert_eq!(whois_device("not json"), None);
    }

    #[test]
    fn the_snapshot_is_replaced_when_the_vault_changes_and_deleted_after_a_day_unused() {
        use yoink_core::key::Key;
        use yoink_core::model::{Category, Entry};
        use yoink_core::store::Store;
        let t = tempfile::tempdir().unwrap();
        let db = t.path().join("vault.db");
        let k = Key::generate();
        let s = Store::create(&db, &k).unwrap();
        s.put(&Entry::new(Category::Login, "one")).unwrap();
        let sh = Shared {
            served: Served {
                dir: t.path().to_path_buf(),
                db: db.clone(),
                key_file: t.path().join("vault.key"),
                devices: Box::new(Vec::new),
            },
            tailnet: Arc::new(TestTailnet {
                dir: t.path().join("none"),
            }),
            current: Mutex::new(None),
            counter: Mutex::new(0),
            active: AtomicUsize::new(0),
            last_log: Mutex::new(None),
        };
        let (h1, _, c1, _) = sh.fresh().unwrap();
        let (h1b, _, c1b, _) = sh.fresh().unwrap();
        assert_eq!(
            (h1b, c1b),
            (h1.clone(), c1),
            "unchanged files: the same snapshot"
        );
        s.put(&Entry::new(Category::Login, "two")).unwrap();
        let (h2, _, c2, _) = sh.fresh().unwrap();
        assert_ne!(h2, h1);
        assert_eq!(c2, c1 + 1);
        let snap = t.path().join(SNAPSHOT_FILE);
        let names = || {
            std::fs::read_dir(t.path())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(SNAPSHOT_FILE))
                .count()
        };
        assert_eq!(names(), 1, "the old snapshot was replaced, not kept");
        // An hour unused: kept. A day: deleted, and nothing held for it.
        sh.sweep(SNAPSHOT_IDLE, |_| Duration::from_secs(3600));
        assert!(snap.exists());
        sh.sweep(SNAPSHOT_IDLE, |_| SNAPSHOT_IDLE);
        assert!(!snap.exists());
        assert!(sh.current.lock().unwrap().is_none());
        drop(s);
    }

    #[test]
    fn a_hung_tailscale_is_killed_within_its_time() {
        let start = Instant::now();
        let r = run_bounded(
            Path::new("/bin/sleep"),
            &["30"],
            Duration::from_millis(300),
            1024,
        );
        assert!(r.is_err());
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        let missing = TailscaleCli { bin: None };
        assert_eq!(missing.address().unwrap_err(), "Tailscale is not installed");
        assert_eq!(missing.whois("100.64.0.1".parse().unwrap()), None);
    }
}
