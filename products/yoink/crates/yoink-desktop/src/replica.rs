//! A replica: this machine reads the vault another one (the master, on
//! the tailnet) keeps, and never edits it.
//!
//! - `yoink replica join <host>` pulls the master's `vault.key` and a
//!   snapshot, asks the transfer password once, checks the key opens the
//!   snapshot, then keeps the key in this machine's keystore, puts the copy
//!   in place and sets `replica_of` in `config.toml`. A vault of this
//!   machine's own is replaced only with `--replace`, and its files are
//!   kept aside in `before-replica-<time>/`, never deleted.
//! - `yoink replica pull` asks the master for its state and fetches the
//!   snapshot only when it changed; the copy is checked with the key and
//!   renamed into place (`yoink_core::replica::install`), and anything that
//!   fails leaves the old copy. Each network step is bounded: [`TIMEOUT`]
//!   to connect and for every read, [`DEADLINE`] for the whole pull.
//! - The TUI pulls in the background ([`Puller`]), at start and at most
//!   every [`PULL_EVERY`], never waiting on it, and shows "as of".
//! - `replica.json` in the data folder remembers the last snapshot taken in
//!   (its hash), when it was taken in and when the master was last asked.

use crate::config::DEFAULT_PORT;
use crate::ops;
use crate::session::{self, Via};
use crate::storage::{DB_FILE, KEY_FILE, LEGACY_FILE, Layout, State};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};
use yoink_core::crypto::KdfParams;
use yoink_core::key::{self, Key};
use yoink_core::replica::{self, MAX_SNAPSHOT};
use yoink_core::{Error, Result, fsutil, recovery};
use zeroize::Zeroizing;

/// Connecting, and each read: a master that does not answer within this
/// is reported, and the copy here is kept.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// A whole pull.
pub const DEADLINE: Duration = Duration::from_secs(60);
/// The TUI pulls at most this often.
pub const PULL_EVERY: Duration = Duration::from_secs(5 * 60);
/// What this machine remembers of its master.
pub const STATE_FILE: &str = "replica.json";
/// The download, beside the copy.
pub const DOWNLOAD_FILE: &str = "replica-download";

/// The master: a tailnet host name (or address) and `yoink serve`'s port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Master {
    pub host: String,
    pub port: u16,
}

impl Master {
    /// `host` or `host:port` (a URL's scheme and path are not taken).
    pub fn parse(s: &str) -> Result<Master> {
        let s = s.trim();
        if s.is_empty() || s.contains('/') || s.contains(char::is_whitespace) {
            return Err(Error::Usage(format!(
                "{s:?} is not a host: give the master's tailnet name, e.g. megabox (or megabox:{DEFAULT_PORT})"
            )));
        }
        Ok(match s.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && !h.contains(':') => Master {
                host: h.to_string(),
                port: p
                    .parse()
                    .map_err(|_| Error::Usage(format!("{p:?} is not a port")))?,
            },
            _ => Master {
                host: s.to_string(),
                port: DEFAULT_PORT,
            },
        })
    }

    fn addr(&self) -> Result<SocketAddr> {
        let (host, port, name) = (self.host.clone(), self.port, self.host.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        // getaddrinfo has no timeout of its own: bound it from outside (a
        // stuck lookup thread ends on its own and holds nothing).
        std::thread::spawn(move || {
            let _ = tx.send(
                (host.as_str(), port)
                    .to_socket_addrs()
                    .map(|mut a| a.next()),
            );
        });
        match rx.recv_timeout(TIMEOUT) {
            Ok(Ok(Some(a))) => Ok(a),
            Ok(_) => Err(Error::Msg(format!(
                "{name} is not a host this machine can find (is Tailscale up here?)"
            ))),
            Err(_) => Err(Error::Msg(format!(
                "{name} could not be looked up within {}s",
                TIMEOUT.as_secs()
            ))),
        }
    }
}

/// An answer: its status, the `X-Yoink-Hash` header, and the body (in
/// `sink` when 200, else at most 1 KiB of text).
struct Answer {
    status: u16,
    hash: Option<String>,
    text: String,
    len: u64,
}

/// `GET path` from the master, the body (when 200) into `sink`, at most
/// `limit` bytes; every step bounded ([`TIMEOUT`], [`DEADLINE`]).
fn get(m: &Master, path: &str, limit: u64, sink: &mut dyn Write) -> Result<Answer> {
    let start = Instant::now();
    let name = &m.host;
    let addr = m.addr()?;
    let mut s = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| {
        Error::Msg(if e.kind() == std::io::ErrorKind::TimedOut {
            format!("{name} did not answer within {}s", TIMEOUT.as_secs())
        } else {
            format!("{name} is not serving the vault ({e}; is yoink serve running there?)")
        })
    })?;
    s.set_read_timeout(Some(TIMEOUT))?;
    s.set_write_timeout(Some(TIMEOUT))?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {name}\r\nUser-Agent: yoink\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| Error::Msg(format!("{name} did not take the request ({e})")))?;
    let stalled = |e: std::io::Error| {
        if matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ) {
            Error::Msg(format!(
                "{name} did not answer within {}s",
                TIMEOUT.as_secs()
            ))
        } else {
            Error::Msg(format!("{name} broke off the answer ({e})"))
        }
    };
    // The head.
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let body_at = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 16 * 1024 || start.elapsed() > DEADLINE {
            return Err(Error::Msg(format!(
                "{name} sent something that is not yoink serve"
            )));
        }
        match s.read(&mut chunk).map_err(stalled)? {
            0 => {
                return Err(Error::Msg(format!(
                    "{name} closed the connection without answering"
                )));
            }
            n => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..body_at]).into_owned();
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| Error::Msg(format!("{name} sent something that is not yoink serve")))?;
    let mut len = None;
    let mut hash = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse::<u64>().ok(),
                "x-yoink-hash" => hash = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    let rest = &buf[body_at..];
    if status != 200 {
        let mut text = rest.to_vec();
        let _ = (&mut s).take(1024).read_to_end(&mut text);
        text.truncate(1024);
        return Ok(Answer {
            status,
            hash,
            text: String::from_utf8_lossy(&text).trim().to_string(),
            len: 0,
        });
    }
    let len = len.ok_or_else(|| Error::Msg(format!("{name} sent no length")))?;
    if len > limit {
        return Err(Error::Msg(format!(
            "{name} offered {len} bytes, more than the {limit} a pull takes"
        )));
    }
    let first = (rest.len() as u64).min(len) as usize;
    sink.write_all(&rest[..first])?;
    let mut got = first as u64;
    while got < len {
        if start.elapsed() > DEADLINE {
            return Err(Error::Msg(format!(
                "the pull from {name} took over {}s",
                DEADLINE.as_secs()
            )));
        }
        let want = ((len - got) as usize).min(chunk.len());
        match s.read(&mut chunk[..want]).map_err(stalled)? {
            0 => {
                return Err(Error::Msg(format!(
                    "the copy from {name} was cut off mid-pull ({got} of {len} bytes)"
                )));
            }
            n => {
                sink.write_all(&chunk[..n])?;
                got += n as u64;
            }
        }
    }
    Ok(Answer {
        status,
        hash,
        text: String::new(),
        len,
    })
}

/// A non-200 answer in words.
fn refused(m: &Master, a: &Answer) -> Error {
    let name = &m.host;
    let said = if a.text.is_empty() {
        String::new()
    } else {
        format!(" ({name} said: {})", a.text)
    };
    match a.status {
        403 => Error::Locked(format!(
            "{name} does not serve this device: add this machine's tailnet name to [serve] devices in {name}'s yoink config.toml{said}"
        )),
        404 => Error::Missing(format!("{name} has no vault to serve{said}")),
        503 => Error::Msg(format!("{name} is busy; try again in a moment{said}")),
        s => Error::Msg(format!("{name} answered {s}{said}")),
    }
}

/// The master's state: its snapshot's hash.
fn state(m: &Master) -> Result<String> {
    let mut body = Vec::new();
    let a = get(m, "/v1/state", 64 * 1024, &mut body)?;
    if a.status != 200 {
        return Err(refused(m, &a));
    }
    let v: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| Error::Msg(format!("{} sent a state that is not yoink serve's", m.host)))?;
    v["hash"]
        .as_str()
        .filter(|h| h.len() == 64)
        .map(str::to_string)
        .ok_or_else(|| Error::Msg(format!("{} sent a state with no hash", m.host)))
}

/// A file that is removed when dropped (the download, a temp copy).
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        fsutil::remove_db_files(&self.0);
    }
}

/// The snapshot into `to` (0600); its hash, checked against the header.
fn download(m: &Master, to: &Path) -> Result<String> {
    let _ = std::fs::remove_file(to);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(to)?;
    let a = get(m, "/v1/snapshot", MAX_SNAPSHOT, &mut f)?;
    if a.status != 200 {
        return Err(refused(m, &a));
    }
    f.sync_all()?;
    let got = replica::hash_file(to)?;
    if a.hash.as_deref() != Some(got.as_str()) || a.len == 0 {
        return Err(Error::Msg(format!(
            "the copy from {} arrived changed (its hash does not match); nothing was changed",
            m.host
        )));
    }
    Ok(got)
}

/// What this machine remembers of its master (`replica.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remembered {
    /// The snapshot taken in last.
    pub hash: String,
    /// When it was taken in.
    pub pulled_at: Option<DateTime<Utc>>,
    /// When the master last answered (the copy was current then): "as of".
    pub checked_at: Option<DateTime<Utc>>,
    pub entries: Option<usize>,
}

impl Remembered {
    pub fn load(dir: &Path) -> Remembered {
        std::fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) -> Result<()> {
        fsutil::write_private(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(self)?)
    }
}

/// A time as the lines show it (local).
pub fn shown(t: Option<DateTime<Utc>>) -> String {
    t.map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "never".into())
}

/// One pull at a time per data folder (the TUI's and a command's): a
/// `flock` on the folder itself, so no lock file is ever left behind.
struct PullLock(#[allow(dead_code)] std::fs::File);

fn pull_lock(dir: &Path) -> Result<PullLock> {
    let f = std::fs::File::open(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::Msg("another pull is running here".into()));
        }
    }
    Ok(PullLock(f))
}

/// What a pull did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pulled {
    /// The master's vault had not changed.
    Current,
    /// A new copy is in place.
    Updated { entries: usize },
}

/// `yoink replica pull`: the master's vault when it changed, checked with
/// `key`, renamed into place. On any failure the copy here is kept and the
/// error says so, with its "as of".
pub fn pull(layout: &Layout, key: &Key) -> Result<Pulled> {
    let host = layout.replica_of().ok_or_else(|| {
        Error::Usage("this machine is not a replica (yoink replica join <host>)".into())
    })?;
    let m = Master::parse(host)?;
    let dir = &layout.dir;
    let mut mem = Remembered::load(dir);
    let kept = |e: Error| -> Error {
        let as_of = shown(mem_checked(dir));
        let line = format!("{e}; the copy here is kept (as of {as_of})");
        match e {
            Error::Locked(_) => Error::Locked(line),
            Error::Usage(_) => Error::Usage(line),
            _ => Error::Msg(line),
        }
    };
    let _lock = pull_lock(dir).map_err(kept)?;
    let hash = state(&m).map_err(kept)?;
    if hash == mem.hash && layout.db.exists() {
        mem.checked_at = Some(Utc::now());
        mem.save(dir)?;
        return Ok(Pulled::Current);
    }
    let dl = TempFile(dir.join(DOWNLOAD_FILE));
    let got = download(&m, &dl.0).map_err(kept)?;
    let installed = replica::install(&dl.0, key, &layout.db).map_err(|e| match e {
        Error::WrongKey => kept(Error::Locked(format!(
            "the vault on {} no longer opens with this machine's key (it was rekeyed there); join again: yoink replica join {host}",
            m.host
        ))),
        e => kept(e),
    })?;
    mem = Remembered {
        hash: got,
        pulled_at: Some(Utc::now()),
        checked_at: Some(Utc::now()),
        entries: Some(installed.entries),
    };
    mem.save(dir)?;
    Ok(Pulled::Updated {
        entries: installed.entries,
    })
}

fn mem_checked(dir: &Path) -> Option<DateTime<Utc>> {
    Remembered::load(dir).checked_at
}

/// What `replica join` found and did.
#[derive(Debug)]
pub struct Joined {
    pub host: String,
    pub entries: usize,
    pub via: Via,
    /// Where this machine's own vault was put aside.
    pub kept_aside: Option<PathBuf>,
    /// An in-place vault (`db_path`) left where it is.
    pub left_in_place: Option<PathBuf>,
    /// This machine was a replica already (of `host` or another).
    pub was_replica: bool,
}

/// The line `replica join` refuses with when this machine has a vault of
/// its own and `--replace` was not given.
pub fn own_vault_line(layout: &Layout, host: &str) -> String {
    let what = match layout.state() {
        State::Legacy(p) => format!("a Yoink 1.x vault at {}", p.display()),
        _ => format!("a vault of its own at {}", layout.db.display()),
    };
    format!(
        "this machine has {what}. Joining {host} replaces it: its vault.db and vault.key are kept aside in {}/before-replica-<time>/ (never deleted), and the key in this machine's {} (account {}) is replaced by {host}'s; the old vault opens again with its own transfer password (yoink adopt <that folder>/vault.db). Run again with --replace to go ahead; nothing was changed.",
        layout.dir.display(),
        layout.keyring.store.noun(),
        layout.keyring.account
    )
}

/// `yoink replica join <host>`. Everything is fetched and checked (the
/// transfer password opens `vault.key`, its key opens the snapshot)
/// before anything here changes; a wrong password leaves nothing behind.
pub fn join(
    layout: &Layout,
    target: &str,
    replace: bool,
    ask: &mut dyn FnMut(&str) -> Result<Zeroizing<String>>,
) -> Result<Joined> {
    let m = Master::parse(target)?;
    let was_replica = layout.replica_of().is_some();
    let own = !was_replica && layout.state() != State::Empty;
    if own && !replace {
        return Err(Error::Usage(own_vault_line(layout, &m.host)));
    }
    let in_place = layout.config.db_path.clone().filter(|_| !was_replica);
    if own && in_place.is_none() && layout.state() == State::Ready && !layout.key_file.exists() {
        return Err(Error::Msg(format!(
            "this machine's vault at {} has no vault.key beside it, so its key is only in this machine's {}; joining would lose it. Move that vault elsewhere yourself first; nothing was changed",
            layout.db.display(),
            layout.keyring.store.noun()
        )));
    }
    let dir = layout.dir.clone();
    fsutil::private_dir(&dir)?;
    let _lock = pull_lock(&dir)?;

    // Fetch: the state (is this device served?), the wrapped key, the copy.
    state(&m)?;
    let mut wrapped = Vec::new();
    let a = get(&m, "/v1/vault.key", 64 * 1024, &mut wrapped)?;
    if a.status != 200 {
        return Err(refused(&m, &a));
    }
    if !key::is_wrapped_key(&wrapped) {
        return Err(Error::Msg(format!(
            "{} sent a vault.key that is not one",
            m.host
        )));
    }
    let dl = TempFile(dir.join(DOWNLOAD_FILE));
    let hash = download(&m, &dl.0)?;

    // The password, then the checks.
    let pw = ask(&format!("Transfer password of the vault on {}: ", m.host))?;
    let k = key::unwrap(&wrapped, pw.as_bytes()).map_err(|e| match e {
        Error::BadPassword => Error::Msg("wrong transfer password; nothing was changed".into()),
        e => e,
    })?;
    drop(pw);
    let staged = TempFile(dir.join(format!("{DB_FILE}.joining")));
    let installed = replica::install(&dl.0, &k, &staged.0).map_err(|e| match e {
        Error::WrongKey => Error::Msg(format!(
            "{}'s vault.key does not open its vault; nothing was changed",
            m.host
        )),
        e => e,
    })?;

    // Change things: this machine's own vault aside, the key kept, the
    // copy and vault.key in place, then config.toml and replica.json.
    let kept_aside = if own && in_place.is_none() {
        Some(keep_aside(&dir)?)
    } else {
        None
    };
    let target_layout = Layout {
        db: dir.join(DB_FILE),
        key_file: dir.join(KEY_FILE),
        ..layout.clone()
    };
    let via = ops::keep_in_keystore(&target_layout, &k)?;
    std::fs::rename(&staged.0, &target_layout.db)?;
    fsutil::sync_dir(&target_layout.db);
    fsutil::write_private(&target_layout.key_file, &wrapped)?;
    // The master's recovery copy is not this machine's: seal this one.
    for f in [recovery::BLOB_FILE, recovery::RECIPIENT_FILE] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let mut config = layout.config.clone();
    config.replica_of = Some(target.trim().to_string());
    config.db_path = None;
    config.vault_path = None;
    config.save(&dir)?;
    Remembered {
        hash,
        pulled_at: Some(Utc::now()),
        checked_at: Some(Utc::now()),
        entries: Some(installed.entries),
    }
    .save(&dir)?;
    let fresh = Layout::at_in(&klug_paths::System, dir.clone())?;
    session::after_open(&fresh, &k);
    Ok(Joined {
        host: m.host,
        entries: installed.entries,
        via,
        kept_aside,
        left_in_place: in_place,
        was_replica,
    })
}

/// This machine's own vault files into `<dir>/before-replica-<time>/`
/// (0700): moved, never deleted.
fn keep_aside(dir: &Path) -> Result<PathBuf> {
    let aside = dir.join(format!(
        "before-replica-{}",
        Local::now().format("%Y%m%d-%H%M%S")
    ));
    fsutil::private_dir(&aside)?;
    let names = [
        DB_FILE.to_string(),
        format!("{DB_FILE}-wal"),
        format!("{DB_FILE}-shm"),
        KEY_FILE.to_string(),
        LEGACY_FILE.to_string(),
        format!("{LEGACY_FILE}.bak"),
        recovery::BLOB_FILE.to_string(),
        recovery::RECIPIENT_FILE.to_string(),
    ];
    for n in names {
        let from = dir.join(&n);
        if from.exists() {
            std::fs::rename(&from, aside.join(&n))?;
        }
    }
    fsutil::sync_dir(&aside.join(DB_FILE));
    Ok(aside)
}

/// `yoink replica leave`: this machine stops being a replica. Its copy,
/// `vault.key`, the recovery copy and `replica.json` are deleted (a copy
/// of the master's, nothing of this machine's own) and `replica_of` is
/// dropped; the key stays in the keystore until `yoink init` or `yoink
/// replica join` replaces it.
pub fn leave(layout: &Layout) -> Result<String> {
    let host = layout
        .replica_of()
        .ok_or_else(|| Error::Usage("this machine is not a replica; nothing to leave".into()))?
        .to_string();
    let dir = &layout.dir;
    let _lock = pull_lock(dir)?;
    fsutil::remove_db_files(&layout.db);
    for f in [
        KEY_FILE,
        STATE_FILE,
        DOWNLOAD_FILE,
        recovery::BLOB_FILE,
        recovery::RECIPIENT_FILE,
    ] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let mut c = layout.config.clone();
    c.replica_of = None;
    c.save(dir)?;
    Ok(host)
}

/// `replica status --json`, also merged into `store status --json`:
/// `{replica_of, as_of, pulled_at, entries_pulled}` (all null on a
/// machine whose vault is its own).
pub fn status_json(layout: &Layout) -> serde_json::Value {
    let mem = layout.replica_of().map(|_| Remembered::load(&layout.dir));
    let t =
        |t: Option<DateTime<Utc>>| t.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    serde_json::json!({
        "replica_of": layout.replica_of(),
        "as_of": mem.as_ref().and_then(|m| t(m.checked_at)),
        "pulled_at": mem.as_ref().and_then(|m| t(m.pulled_at)),
        "entries_pulled": mem.as_ref().and_then(|m| m.entries),
    })
}

/// The "as of" line a replica shows (TUI, `replica status`).
pub fn as_of_line(layout: &Layout) -> Option<String> {
    let host = layout.replica_of()?;
    let name = host.split(':').next().unwrap_or(host);
    let mem = Remembered::load(&layout.dir);
    Some(format!(
        "replica of {name} · as of {}",
        shown(mem.checked_at)
    ))
}

/// `yoink rekey` (the master): a new database key. The transfer password
/// must open `vault.key` to this vault's key; then the database is
/// re-encrypted in place (refused while another yoink has it open),
/// `vault.key` re-wrapped with the same password, the keystore and the
/// recovery copy updated. Every replica must join again.
pub fn rekey(layout: &Layout, s: &session::Session, password: &str) -> Result<Via> {
    layout.refuse_if_replica("rekey")?;
    let blob = std::fs::read(&layout.key_file)
        .map_err(|_| Error::Missing(format!("no {} to re-wrap", layout.key_file.display())))?;
    let current = key::unwrap(&blob, password.as_bytes()).map_err(|e| match e {
        Error::BadPassword => Error::Msg("wrong transfer password; nothing was changed".into()),
        e => e,
    })?;
    if current != s.key {
        return Err(Error::Msg(
            "vault.key does not hold this vault's key; nothing was changed".into(),
        ));
    }
    let new = Key::generate();
    let params = KdfParams::DEFAULT.max(key::wrap_params(&blob)?);
    let wrapped = key::wrap(&new, password.as_bytes(), params)?;
    // The new key is on disk, wrapped, before the database needs it: a
    // crash after the rekey leaves it in vault.key.rekeying, which the
    // transfer password opens.
    let staged = layout.key_file.with_extension("key.rekeying");
    fsutil::write_private(&staged, &wrapped)?;
    if let Err(e) = s.store.rekey(&new) {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    std::fs::rename(&staged, &layout.key_file).map_err(|e| {
        Error::Msg(format!(
            "the vault has its new key, but {} could not replace {} ({e}); move it there yourself, then run yoink store unlock",
            staged.display(),
            layout.key_file.display()
        ))
    })?;
    let via = ops::keep_in_keystore(layout, &new)?;
    let _ = recovery::seal(&layout.store_dir(), &new);
    Ok(via)
}

/// The TUI's background pull: started at unlock and at most every
/// [`PULL_EVERY`], on its own thread; the TUI only ever looks at whether
/// it is done ([`Puller::poll`]) and never waits on it.
#[derive(Default)]
pub struct Puller {
    rx: Option<Receiver<Result<Pulled>>>,
    started: Option<Instant>,
    /// The last pull's failure, for the "as of" line.
    pub failed: Option<String>,
}

impl Puller {
    /// Whether a pull is due at `now` (none running, none in the last
    /// [`PULL_EVERY`]).
    pub fn due(&self, now: Instant) -> bool {
        self.rx.is_none()
            && self
                .started
                .is_none_or(|s| now.saturating_duration_since(s) >= PULL_EVERY)
    }

    pub fn start(&mut self, layout: &Layout, key: &Key) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (layout, key) = (layout.clone(), key.clone());
        let spawned = std::thread::Builder::new()
            .name("yoink-pull".into())
            .spawn(move || {
                let _ = tx.send(pull(&layout, &key));
            });
        self.started = Some(Instant::now());
        self.rx = spawned.ok().map(|_| rx);
    }

    /// The pull's result once it is done.
    pub fn poll(&mut self) -> Option<Result<Pulled>> {
        let r = match self.rx.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(Error::Msg("the pull stopped".into())),
        };
        self.rx = None;
        self.failed = r.as_ref().err().map(|e| e.to_string());
        Some(r)
    }

    /// Forget a pull under way (the vault locked): its result is dropped.
    pub fn forget(&mut self) {
        self.rx = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::serve::{self, Device, Served, Tailnet};
    use std::net::{IpAddr, TcpListener};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use yoink_core::key::Keystore;
    use yoink_core::model::{Category, Entry};
    use yoink_core::store::Store;

    const PW: &str = "test-transfer-pw";

    /// Ports for this file's tests: 47400 + 10 × test number + i.
    fn port(test: u16, i: u16) -> u16 {
        47_400 + 10 * test + i
    }

    /// A stand-in tailnet: 127.0.0.1, and every caller is `who`.
    struct Fake {
        who: Mutex<Option<String>>,
    }

    impl Tailnet for Fake {
        fn address(&self) -> std::result::Result<IpAddr, String> {
            Ok("127.0.0.1".parse().unwrap())
        }
        fn whois(&self, _peer: IpAddr) -> Option<Device> {
            self.who.lock().unwrap().clone().map(|name| Device { name })
        }
    }

    struct TestMaster {
        root: tempfile::TempDir,
        layout: Layout,
        key: Key,
        devices: Arc<Mutex<Vec<String>>>,
        fake: Arc<Fake>,
        stop: Arc<AtomicBool>,
        server: Option<std::thread::JoinHandle<Result<()>>>,
        port: u16,
    }

    impl TestMaster {
        /// Stop the server and wait for it (its folder stays).
        fn stop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(h) = self.server.take() {
                let _ = h.join();
            }
        }
    }

    impl Drop for TestMaster {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn scratch(root: &Path, name: &str) -> Layout {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join(format!("{name}-keys"))).unwrap();
        let mut l = Layout::at_in(&klug_paths::System, dir).unwrap();
        l.keyring.store = Keystore::TestDir(root.join(format!("{name}-keys")));
        l
    }

    /// A master with `n` entries serving on 127.0.0.1:`port`.
    fn master(port: u16, n: usize) -> TestMaster {
        let root = tempfile::tempdir().unwrap();
        let layout = scratch(root.path(), "master");
        let s = ops::init(&layout, PW).unwrap();
        for i in 0..n {
            let mut e = Entry::new(Category::Login, format!("site-{i}"));
            e.password = format!("pw-{i}");
            s.store.put(&e).unwrap();
        }
        let key = s.key.clone();
        drop(s);
        let devices = Arc::new(Mutex::new(vec!["laptop".to_string()]));
        let fake = Arc::new(Fake {
            who: Mutex::new(Some("laptop".into())),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let d = devices.clone();
        let served = Served {
            dir: layout.dir.clone(),
            db: layout.db.clone(),
            key_file: layout.key_file.clone(),
            devices: Box::new(move || d.lock().unwrap().clone()),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (f, st) = (fake.clone() as Arc<dyn Tailnet>, stop.clone());
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let server = std::thread::spawn(move || serve::run(served, f, addr, st, Some(tx)));
        rx.recv_timeout(Duration::from_secs(5)).expect("listening");
        TestMaster {
            root,
            layout,
            key,
            devices,
            fake,
            stop,
            server: Some(server),
            port,
        }
    }

    fn answers(pw: &'static str) -> impl FnMut(&str) -> Result<Zeroizing<String>> {
        move |_| Ok(Zeroizing::new(pw.to_string()))
    }

    fn listing(d: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_listed_device_joins_and_pulls_an_unlisted_one_gets_403_and_an_empty_list_serves_nobody() {
        let m = master(port(0, 0), 3);
        let target = format!("127.0.0.1:{}", m.port);
        let r = scratch(m.root.path(), "replica");

        let j = join(&r, &target, false, &mut answers(PW)).unwrap();
        assert_eq!(j.entries, 3);
        assert_eq!(j.via, Via::Keystore);
        let r = Layout::at_in(&klug_paths::System, r.dir.clone())
            .map(|mut l| {
                l.keyring.store = Keystore::TestDir(m.root.path().join("replica-keys"));
                l
            })
            .unwrap();
        assert_eq!(r.replica_of(), Some(target.as_str()));
        let s = session::from_keystore(&r, false).unwrap();
        assert_eq!(s.store.count().unwrap(), 3);
        assert_eq!(pull(&r, &s.key).unwrap(), Pulled::Current);

        // The master changes: the next pull takes it in.
        let ms = Store::open(&m.layout.db, &m.key).unwrap();
        ms.put(&Entry::new(Category::Login, "new one")).unwrap();
        assert_eq!(pull(&r, &s.key).unwrap(), Pulled::Updated { entries: 4 });
        drop(ms);

        // Off the list: 403, and the copy is kept.
        *m.devices.lock().unwrap() = vec!["phone".into()];
        let before = std::fs::read(&r.db).unwrap();
        let e = pull(&r, &s.key).unwrap_err();
        assert_eq!(e.exit_code(), 3, "{e}");
        assert!(e.to_string().contains("does not serve this device"), "{e}");
        assert!(
            e.to_string().contains("the copy here is kept (as of"),
            "{e}"
        );
        assert_eq!(std::fs::read(&r.db).unwrap(), before);
        // An unknown caller, with the device listed again: still 403.
        *m.devices.lock().unwrap() = vec!["laptop".into()];
        *m.fake.who.lock().unwrap() = None;
        assert!(
            pull(&r, &s.key)
                .unwrap_err()
                .to_string()
                .contains("does not serve")
        );
        // An empty list serves nobody.
        *m.fake.who.lock().unwrap() = Some("laptop".into());
        m.devices.lock().unwrap().clear();
        let e = pull(&r, &s.key).unwrap_err().to_string();
        assert!(e.contains("serves nobody"), "{e}");
        let mut body = Vec::new();
        let mm = Master::parse(&target).unwrap();
        for path in ["/v1/state", "/v1/snapshot", "/v1/vault.key"] {
            assert_eq!(
                get(&mm, path, MAX_SNAPSHOT, &mut body).unwrap().status,
                403,
                "{path}"
            );
        }
        assert!(body.is_empty(), "nothing served");
    }

    #[test]
    fn only_the_three_routes_are_served() {
        let mut m = master(port(1, 0), 1);
        let mm = Master::parse(&format!("127.0.0.1:{}", m.port)).unwrap();
        for path in [
            "/",
            "/v1/",
            "/v1/vault.db",
            "/v1/../vault.db",
            "/v1/state/x",
            "/config.toml",
        ] {
            let mut body = Vec::new();
            assert_eq!(
                get(&mm, path, 1024, &mut body).unwrap().status,
                404,
                "{path}"
            );
        }
        let mut body = Vec::new();
        assert_eq!(get(&mm, "/v1/state", 1024, &mut body).unwrap().status, 200);
        let snap = m.layout.dir.join(serve::SNAPSHOT_FILE);
        assert!(snap.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&snap).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        m.stop();
        assert!(m.layout.dir.is_dir());
        assert!(!snap.exists(), "removed at stop");
    }

    #[test]
    fn a_wrong_transfer_password_leaves_nothing_behind() {
        let m = master(port(2, 0), 2);
        let r = scratch(m.root.path(), "replica");
        let before = listing(&r.dir);
        let e = join(
            &r,
            &format!("127.0.0.1:{}", m.port),
            false,
            &mut answers("not-the-pw"),
        )
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            "wrong transfer password; nothing was changed"
        );
        assert_eq!(listing(&r.dir), before, "nothing in the data folder");
        assert!(
            listing(&m.root.path().join("replica-keys")).is_empty(),
            "no key kept"
        );
    }

    #[test]
    fn a_trial_vault_is_replaced_only_with_replace_and_kept_aside() {
        let m = master(port(3, 0), 2);
        let target = format!("127.0.0.1:{}", m.port);
        let r = scratch(m.root.path(), "replica");
        let trial = ops::init(&r, "trial-password").unwrap();
        trial
            .store
            .put(&Entry::new(Category::Login, "trial entry"))
            .unwrap();
        drop(trial);
        let db_before = std::fs::read(&r.db).unwrap();
        let key_before = std::fs::read(&r.key_file).unwrap();
        let r = Layout::at_in(&klug_paths::System, r.dir.clone())
            .map(|mut l| {
                l.keyring.store = Keystore::TestDir(m.root.path().join("replica-keys"));
                l
            })
            .unwrap();

        let e = join(&r, &target, false, &mut answers(PW)).unwrap_err();
        assert_eq!(e.exit_code(), 2);
        assert!(e.to_string().contains("Run again with --replace"), "{e}");
        assert_eq!(std::fs::read(&r.db).unwrap(), db_before, "nothing changed");

        let j = join(&r, &target, true, &mut answers(PW)).unwrap();
        let aside = j.kept_aside.unwrap();
        assert!(
            aside
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("before-replica-")
        );
        assert_eq!(std::fs::read(aside.join("vault.db")).unwrap(), db_before);
        assert_eq!(std::fs::read(aside.join("vault.key")).unwrap(), key_before);
        // The kept vault still opens with its own transfer password.
        let old = key::unwrap(&key_before, b"trial-password").unwrap();
        assert_eq!(
            Store::open(&aside.join("vault.db"), &old)
                .unwrap()
                .count()
                .unwrap(),
            1
        );
        assert_eq!(j.entries, 2);
    }

    #[test]
    fn after_rekey_an_old_replica_pull_fails_cleanly_and_says_to_join_again() {
        let m = master(port(4, 0), 2);
        let target = format!("127.0.0.1:{}", m.port);
        let r = scratch(m.root.path(), "replica");
        join(&r, &target, false, &mut answers(PW)).unwrap();
        let r = Layout::at_in(&klug_paths::System, r.dir.clone())
            .map(|mut l| {
                l.keyring.store = Keystore::TestDir(m.root.path().join("replica-keys"));
                l
            })
            .unwrap();
        let old_key = session::from_keystore(&r, false).unwrap().key;
        let before = std::fs::read(&r.db).unwrap();

        let ms = session::from_keystore(&m.layout, false).unwrap();
        rekey(&m.layout, &ms, PW).unwrap();
        ms.store
            .put(&Entry::new(Category::Login, "after rekey"))
            .unwrap();
        drop(ms);
        // vault.key holds the new key, and nothing staged is left.
        let new = key::unwrap(&std::fs::read(&m.layout.key_file).unwrap(), PW.as_bytes()).unwrap();
        assert!(new != old_key);
        assert_eq!(Store::open(&m.layout.db, &new).unwrap().count().unwrap(), 3);
        let left: Vec<_> = std::fs::read_dir(&m.layout.dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("rekeying"))
            .collect();
        assert!(left.is_empty(), "{left:?}");

        let e = pull(&r, &old_key).unwrap_err().to_string();
        assert!(
            e.contains("(it was rekeyed there); join again: yoink replica join"),
            "{e}"
        );
        assert!(e.contains("the copy here is kept"), "{e}");
        assert_eq!(std::fs::read(&r.db).unwrap(), before);
        assert!(!r.dir.join(DOWNLOAD_FILE).exists());
        // Joining again takes the new key.
        let j = join(&r, &target, false, &mut answers(PW)).unwrap();
        assert!(j.was_replica);
        assert_eq!(j.entries, 3);
    }

    /// A stand-in master on `port` that answers each connection with `f`.
    fn fake_master(port: u16, f: fn(TcpStream)) -> Arc<AtomicBool> {
        let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
        l.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                match l.accept() {
                    Ok((s, _)) => {
                        s.set_nonblocking(false).unwrap();
                        std::thread::spawn(move || f(s));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        stop
    }

    fn read_head(s: &mut TcpStream) {
        let mut buf = [0u8; 1024];
        let _ = s.read(&mut buf);
    }

    /// A replica joined to a real master, whose `replica_of` is then
    /// pointed at a stand-in on `bad_port`.
    fn replica_pointed_at(test: u16, bad_port: u16) -> (TestMaster, Layout, Key) {
        let m = master(port(test, 0), 2);
        let r = scratch(m.root.path(), "replica");
        join(
            &r,
            &format!("127.0.0.1:{}", m.port),
            false,
            &mut answers(PW),
        )
        .unwrap();
        let mut c = AppConfig::load(&r.dir).unwrap();
        c.replica_of = Some(format!("127.0.0.1:{bad_port}"));
        c.save(&r.dir).unwrap();
        let mut r = Layout::at_in(&klug_paths::System, r.dir.clone()).unwrap();
        r.keyring.store = Keystore::TestDir(m.root.path().join("replica-keys"));
        let k = session::from_keystore(&r, false).unwrap().key;
        // Make the stand-in's state differ from what was pulled.
        let mut mem = Remembered::load(&r.dir);
        mem.hash = "0".repeat(64);
        mem.save(&r.dir).unwrap();
        (m, r, k)
    }

    #[test]
    fn a_server_that_hangs_is_reported_within_the_time_bound_and_the_copy_kept() {
        let bad = port(5, 1);
        let stop = fake_master(bad, |mut s| {
            read_head(&mut s);
            std::thread::sleep(Duration::from_secs(8));
        });
        let (_m, r, k) = replica_pointed_at(5, bad);
        let before = std::fs::read(&r.db).unwrap();
        let start = Instant::now();
        let e = pull(&r, &k).unwrap_err().to_string();
        let took = start.elapsed();
        stop.store(true, Ordering::SeqCst);
        assert!(e.contains("did not answer within 2s"), "{e}");
        assert!(e.contains("the copy here is kept (as of"), "{e}");
        assert!(took < TIMEOUT + Duration::from_secs(2), "{took:?}");
        assert_eq!(std::fs::read(&r.db).unwrap(), before);
    }

    #[test]
    fn a_pull_cut_off_mid_file_keeps_the_old_copy() {
        let bad = port(6, 1);
        let stop = fake_master(bad, |mut s| {
            let mut buf = [0u8; 1024];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            if req.starts_with("GET /v1/state") {
                let body = format!(
                    "{{\"v\":1,\"counter\":9,\"hash\":\"{}\",\"bytes\":100000}}",
                    "a".repeat(64)
                );
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            } else {
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nX-Yoink-Hash: {}\r\n\r\n",
                    "a".repeat(64)
                );
                let _ = s.write_all(&[7u8; 30_000]);
            }
        });
        let (_m, r, k) = replica_pointed_at(6, bad);
        let before = std::fs::read(&r.db).unwrap();
        let e = pull(&r, &k).unwrap_err().to_string();
        stop.store(true, Ordering::SeqCst);
        assert!(
            e.contains("cut off mid-pull (30000 of 100000 bytes)"),
            "{e}"
        );
        assert_eq!(std::fs::read(&r.db).unwrap(), before);
        assert!(!r.dir.join(DOWNLOAD_FILE).exists(), "no download left");
        assert!(!r.dir.join("vault.db.pulling").exists());
    }

    #[test]
    fn a_copy_that_does_not_open_with_the_key_keeps_the_old_one() {
        // Two masters: the replica joined the first, then is pointed at
        // the second, whose vault has another key.
        let other = master(port(7, 5), 5);
        let (_m, r, k) = replica_pointed_at(7, other.port);
        let before = std::fs::read(&r.db).unwrap();
        let e = pull(&r, &k).unwrap_err().to_string();
        assert!(e.contains("no longer opens with this machine's key"), "{e}");
        assert_eq!(std::fs::read(&r.db).unwrap(), before);
        assert!(!r.dir.join("vault.db.pulling").exists());
    }

    #[test]
    fn master_parses_host_and_port() {
        assert_eq!(
            Master::parse("megabox").unwrap(),
            Master {
                host: "megabox".into(),
                port: DEFAULT_PORT
            }
        );
        assert_eq!(
            Master::parse("megabox:4000").unwrap(),
            Master {
                host: "megabox".into(),
                port: 4000
            }
        );
        assert!(Master::parse("http://megabox").is_err());
        assert!(Master::parse("").is_err());
        assert!(Master::parse("megabox:x").is_err());
    }

    #[test]
    fn the_puller_is_due_at_start_then_every_five_minutes() {
        let p = Puller::default();
        let now = Instant::now();
        assert!(p.due(now));
        let p = Puller {
            started: Some(now),
            ..Puller::default()
        };
        assert!(!p.due(now + Duration::from_secs(60)));
        assert!(p.due(now + PULL_EVERY));
    }
}
