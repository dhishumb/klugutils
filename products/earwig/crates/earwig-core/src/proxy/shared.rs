//! The shared proxy: one HTTPS proxy per user that shells can follow.
//!
//! While a shared proxy runs (`earwig proxy`, the window's "HTTPS proxy
//! for my shells" toggle, or `Session::shared_proxy` (feature `proxy`)), its
//! owner keeps a small **state file** in [`state_dir`]: the proxy's
//! address, the owner's pid, the CA paths, the start time and a schema
//! version. Shells set up with `earwig shell-init` ([`super::shell`])
//! read it at each prompt and export the proxy variables while it is
//! valid. The file is removed when the proxy stops; a file left by a
//! crashed owner is **stale** (its pid is gone or its port does not
//! accept) and every reader treats it as "not running".
//!
//! The file is line-oriented `key=value` text, so shells can read it with
//! builtins and never have to source or `eval` it:
//!
//! ```text
//! # earwig shared proxy state: data only, never sourced.
//! schema=1
//! address=127.0.0.1:52344
//! pid=4242
//! ca_cert=/Users/me/.klugutils/data/earwig/ca/earwig-ca.pem
//! ca_bundle=/Users/me/.klugutils/data/earwig/ca/earwig-ca-bundle.pem
//! started_ms=1734567890123
//! owner=earwig proxy
//! ```
//!
//! Readers ignore unknown keys and lines (fields are only added). Every
//! value is validated before use ([`SharedProxyState::validate`]): the
//! address must be a loopback `IP:port`, the paths absolute and free of
//! shell metacharacters. The directory is mode 0700 and the file 0600,
//! owned by the user; a file owned by someone else, or a symlink, is
//! refused.
//!
//! Only one shared proxy runs at a time: its owner holds an exclusive
//! `flock` on [`LOCK_FILE`] for as long as it runs (the kernel releases it
//! if the owner dies), and a second start fails with
//! [`crate::Error::SharedProxyRunning`].

use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::model::Millis;

/// Environment variable that overrides [`state_dir`].
pub const STATE_DIR_ENV: &str = "EARWIG_STATE_DIR";
/// The state file's name in [`state_dir`].
pub const STATE_FILE: &str = "shared-proxy.state";
/// The lock its owner holds while the proxy runs.
pub const LOCK_FILE: &str = "shared-proxy.lock";
/// A request to the owner to stop ([`request_stop`]).
pub const STOP_FILE: &str = "shared-proxy.stop";
/// The state file's format version.
pub const STATE_SCHEMA: u32 = 1;
/// State files larger than this are refused.
const MAX_STATE_BYTES: u64 = 4096;
/// How long readers wait for the proxy's port to accept.
const PORT_CHECK: Duration = Duration::from_millis(300);

/// Where the shared proxy's state lives: `$EARWIG_STATE_DIR`, else
/// earwig's data directory (`~/.klugutils/data/earwig`, next to the `ca`
/// directory; [`crate::datadir`]).
pub fn state_dir() -> PathBuf {
    match std::env::var_os(STATE_DIR_ENV).filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => super::data_dir(),
    }
}

/// The state file's path in `dir`.
pub fn state_path(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}

/// How to run the shared proxy (`Session::shared_proxy` (feature `proxy`)).
#[derive(Clone, Debug, Default)]
pub struct SharedProxyOptions {
    /// The proxy itself (port, passthrough, CA directory, ...).
    pub proxy: super::ProxyOptions,
    /// Keep credentials in decoded traffic instead of redacting them.
    pub reveal_secrets: bool,
    /// Where the state file goes; `None` uses [`state_dir`].
    pub state_dir: Option<PathBuf>,
    /// Who runs it, shown to other readers (`earwig proxy`, `earwig
    /// window`, an app's name). At most 64 characters.
    pub owner: String,
}

/// What the state file says about a running shared proxy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SharedProxyState {
    /// [`STATE_SCHEMA`].
    pub schema: u32,
    /// Where the proxy listens (loopback).
    pub address: SocketAddr,
    /// The process that runs the proxy.
    pub pid: u32,
    /// earwig's CA certificate (for `NODE_EXTRA_CA_CERTS`).
    pub ca_cert: PathBuf,
    /// System roots plus the CA (for `SSL_CERT_FILE` and similar).
    pub ca_bundle: PathBuf,
    /// When the proxy started.
    pub started_ms: Millis,
    /// Who runs it, for people: `earwig proxy`, `earwig window`, an SDK
    /// consumer's name. Informational only.
    #[serde(default)]
    pub owner: String,
}

/// A character a path in the state file may contain. Shells export the
/// paths quoted and never evaluate them; this list is a second line of
/// defence, and keeps out everything a shell would treat specially.
fn path_char_ok(c: char) -> bool {
    c.is_alphanumeric() || " ._/+@,:%=-".contains(c)
}

/// Whether `p` may appear in the state file: absolute, valid UTF-8, and
/// only letters, digits, space and `._/+@,:%=-` (no shell
/// metacharacters, quotes or control characters).
pub fn path_is_safe(p: &Path) -> bool {
    match p.to_str() {
        Some(s) => s.starts_with('/') && s.chars().all(path_char_ok),
        None => false,
    }
}

/// Whether `a` is an address the shared proxy may have: a loopback IP
/// (`127.0.0.0/8` or `::1`) and a non-zero port.
pub fn address_is_loopback(a: SocketAddr) -> bool {
    a.port() != 0
        && match a.ip() {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => v6.is_loopback(),
        }
}

impl SharedProxyState {
    /// A state for a proxy on `address` run by process `pid`, started now.
    pub fn new(
        address: SocketAddr,
        pid: u32,
        ca_cert: impl Into<PathBuf>,
        ca_bundle: impl Into<PathBuf>,
        owner: impl Into<String>,
    ) -> SharedProxyState {
        SharedProxyState {
            schema: STATE_SCHEMA,
            address,
            pid,
            ca_cert: ca_cert.into(),
            ca_bundle: ca_bundle.into(),
            started_ms: crate::model::now_ms(),
            owner: owner.into(),
        }
    }

    /// Check every field as a reader must before using it.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != STATE_SCHEMA {
            return Err(format!("unknown schema {}", self.schema));
        }
        if !address_is_loopback(self.address) {
            return Err(format!(
                "address {} is not a loopback IP:port",
                self.address
            ));
        }
        if self.pid <= 1 {
            return Err(format!("bad pid {}", self.pid));
        }
        for (what, p) in [("ca_cert", &self.ca_cert), ("ca_bundle", &self.ca_bundle)] {
            if !path_is_safe(p) {
                return Err(format!(
                    "{what} {:?} is not an absolute path of plain characters",
                    p.display()
                ));
            }
        }
        if self.owner.chars().count() > 64 || self.owner.chars().any(char::is_control) {
            return Err("bad owner label".into());
        }
        Ok(())
    }

    /// The file's text (see the module docs). Validates first.
    pub fn to_text(&self) -> Result<String, String> {
        self.validate()?;
        Ok(format!(
            "# earwig shared proxy state: data only, never sourced.\n\
             schema={}\naddress={}\npid={}\nca_cert={}\nca_bundle={}\nstarted_ms={}\nowner={}\n",
            self.schema,
            self.address,
            self.pid,
            self.ca_cert.display(),
            self.ca_bundle.display(),
            self.started_ms,
            self.owner
        ))
    }

    /// Parse and validate the file's text. Unknown keys are ignored;
    /// missing or malformed known ones are errors.
    pub fn parse(text: &str) -> Result<SharedProxyState, String> {
        let mut schema = None;
        let mut address = None;
        let mut pid = None;
        let mut ca_cert = None;
        let mut ca_bundle = None;
        let mut started_ms = None;
        let mut owner = String::new();
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!("not key=value: {line:?}"));
            };
            let num = |v: &str| -> Result<u64, String> {
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("{k}: not a number"));
                }
                v.parse().map_err(|_| format!("{k}: not a number"))
            };
            match k {
                "schema" => schema = Some(num(v)?),
                "address" => {
                    address = Some(
                        v.parse::<SocketAddr>()
                            .map_err(|_| format!("address {v:?} is not IP:port"))?,
                    )
                }
                "pid" => pid = Some(num(v)?),
                "ca_cert" => ca_cert = Some(PathBuf::from(v)),
                "ca_bundle" => ca_bundle = Some(PathBuf::from(v)),
                "started_ms" => started_ms = Some(num(v)?),
                "owner" => owner = v.to_string(),
                _ => {}
            }
        }
        let missing = |k: &str| format!("no {k}");
        let s = SharedProxyState {
            schema: u32::try_from(schema.ok_or_else(|| missing("schema"))?)
                .map_err(|_| "schema out of range")?,
            address: address.ok_or_else(|| missing("address"))?,
            pid: u32::try_from(pid.ok_or_else(|| missing("pid"))?)
                .map_err(|_| "pid out of range")?,
            ca_cert: ca_cert.ok_or_else(|| missing("ca_cert"))?,
            ca_bundle: ca_bundle.ok_or_else(|| missing("ca_bundle"))?,
            started_ms: started_ms.ok_or_else(|| missing("started_ms"))?,
            owner,
        };
        s.validate()?;
        Ok(s)
    }

    /// The proxy variables for this proxy ([`super::env_vars`]).
    pub fn env_vars(&self) -> Vec<(String, String)> {
        super::env_vars(self.address, &self.ca_cert, &self.ca_bundle)
    }
}

/// Whether a shared proxy runs, as a reader sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SharedProxyStatus {
    /// No state file.
    NotRunning,
    /// A valid state file whose owner is alive and whose port accepts.
    Running(SharedProxyState),
    /// A valid state file left behind: the owner is gone, or its port
    /// does not accept. Treated as not running.
    Stale {
        state: SharedProxyState,
        reason: String,
    },
    /// A state file that is unreadable, malformed, or fails validation
    /// (tampered). Treated as not running.
    Invalid { reason: String },
}

impl SharedProxyStatus {
    /// The running proxy, if there is one.
    pub fn running(&self) -> Option<&SharedProxyState> {
        match self {
            SharedProxyStatus::Running(s) => Some(s),
            _ => None,
        }
    }

    /// `running`, `not_running`, `stale` or `invalid`.
    pub fn as_str(&self) -> &'static str {
        match self {
            SharedProxyStatus::NotRunning => "not_running",
            SharedProxyStatus::Running(_) => "running",
            SharedProxyStatus::Stale { .. } => "stale",
            SharedProxyStatus::Invalid { .. } => "invalid",
        }
    }

    /// One line for people.
    pub fn describe(&self) -> String {
        match self {
            SharedProxyStatus::NotRunning => "no shared earwig proxy is running".into(),
            SharedProxyStatus::Running(s) => format!(
                "shared earwig proxy running on {} (pid {}{})",
                s.address,
                s.pid,
                if s.owner.is_empty() {
                    String::new()
                } else {
                    format!(", {}", s.owner)
                }
            ),
            SharedProxyStatus::Stale { state, reason } => format!(
                "not running: stale state file from pid {} ({reason})",
                state.pid
            ),
            SharedProxyStatus::Invalid { reason } => {
                format!("not running: the state file is not valid ({reason})")
            }
        }
    }
}

/// Does process `pid` exist and belong to this user? (`kill(pid, 0)`;
/// another user's process counts as gone, as it does for the shells.)
pub(crate) fn owner_alive(pid: u32) -> bool {
    let Ok(p) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks for existence and permission.
    unsafe { libc::kill(p, 0) == 0 }
}

/// This process's effective user id.
fn euid() -> u32 {
    // SAFETY: no preconditions.
    unsafe { libc::geteuid() }
}

/// Read and parse the state file, refusing symlinks, other users' files
/// and oversized files. `Ok(None)` when there is none.
fn read_state(dir: &Path) -> Result<Option<SharedProxyState>, String> {
    let path = state_path(dir);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.file_type().is_file() {
        return Err("not a regular file".into());
    }
    if meta.uid() != euid() {
        return Err("owned by another user".into());
    }
    if meta.len() > MAX_STATE_BYTES {
        return Err("too large".into());
    }
    let mut text = String::new();
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .and_then(|f| f.take(MAX_STATE_BYTES).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    SharedProxyState::parse(&text).map(Some)
}

/// Whether something accepts TCP connections on `addr` now.
fn port_accepts(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, PORT_CHECK).is_ok()
}

/// Read the state file in `dir` and check it: owner alive, port
/// accepting, paths present.
pub fn shared_status(dir: &Path) -> SharedProxyStatus {
    let state = match read_state(dir) {
        Ok(None) => return SharedProxyStatus::NotRunning,
        Ok(Some(s)) => s,
        Err(reason) => return SharedProxyStatus::Invalid { reason },
    };
    let stale = |reason: String| SharedProxyStatus::Stale {
        state: state.clone(),
        reason,
    };
    if !owner_alive(state.pid) {
        return stale(format!("process {} is gone", state.pid));
    }
    if !state.ca_cert.is_file() || !state.ca_bundle.is_file() {
        return stale("the CA files are missing".into());
    }
    if !port_accepts(state.address) {
        return stale(format!("nothing accepts on {}", state.address));
    }
    SharedProxyStatus::Running(state)
}

/// Whether a shared proxy runs (see [`shared_status`]).
pub fn is_running(dir: &Path) -> bool {
    shared_status(dir).running().is_some()
}

/// Create `dir` with mode 0700 (and tighten it to 0700 when it exists
/// and is ours).
pub fn ensure_state_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        return Err(std::io::Error::other(format!(
            "{} is not a directory",
            dir.display()
        )));
    }
    if meta.uid() == euid() && meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Write `state` to the state file in `dir` atomically (a private temp
/// file, then rename), mode 0600. Low level: `Session::shared_proxy` (feature `proxy`)
/// does this (holding the lock); use it directly only for tests and
/// tools.
pub fn write_state_file(dir: &Path, state: &SharedProxyState) -> std::io::Result<()> {
    let text = state.to_text().map_err(std::io::Error::other)?;
    ensure_state_dir(dir)?;
    let tmp = dir.join(format!(
        ".{STATE_FILE}.{}.{}.tmp",
        std::process::id(),
        crate::model::now_ms()
    ));
    let write = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, state_path(dir))
    };
    let r = write();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Remove the state file in `dir` if it still describes `state` (another
/// owner may have replaced it). Returns whether it was removed.
pub(crate) fn remove_state_if(dir: &Path, state: &SharedProxyState) -> bool {
    match read_state(dir) {
        Ok(Some(s)) if s.pid == state.pid && s.started_ms == state.started_ms => {
            fs::remove_file(state_path(dir)).is_ok()
        }
        _ => false,
    }
}

/// Remove a stale or invalid state file (never a running proxy's).
/// Returns whether a file was removed.
pub fn remove_stale_state(dir: &Path) -> bool {
    match shared_status(dir) {
        SharedProxyStatus::Stale { state, .. } => remove_state_if(dir, &state),
        SharedProxyStatus::Invalid { .. } => {
            // Only a regular file of ours; never follow a symlink.
            let p = state_path(dir);
            match fs::symlink_metadata(&p) {
                Ok(m) if m.uid() == euid() => fs::remove_file(&p).is_ok(),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Ask the owner of the running proxy `state` to stop: writes
/// [`STOP_FILE`] naming it (pid and start time, so a request can never
/// stop a later proxy). Every `Session::shared_proxy` (feature `proxy`)
/// checks for it a few times a second and stops itself, which removes the
/// state file; shells then let go at their next prompt. This is how
/// `earwig proxy off` turns off a proxy the window runs, and the window
/// one that `earwig proxy on` started.
pub fn request_stop(dir: &Path, state: &SharedProxyState) -> std::io::Result<()> {
    ensure_state_dir(dir)?;
    let tmp = dir.join(format!(".{STOP_FILE}.{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        write!(f, "pid={}\nstarted_ms={}\n", state.pid, state.started_ms)?;
        f.sync_all()?;
        fs::rename(&tmp, dir.join(STOP_FILE))
    };
    let r = write();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Whether a stop request ([`request_stop`]) names `state`.
pub fn stop_requested(dir: &Path, state: &SharedProxyState) -> bool {
    let p = dir.join(STOP_FILE);
    let Ok(meta) = fs::symlink_metadata(&p) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.uid() != euid() || meta.len() > 256 {
        return false;
    }
    let Ok(text) = fs::read_to_string(&p) else {
        return false;
    };
    let want = format!("pid={}\nstarted_ms={}\n", state.pid, state.started_ms);
    text == want
}

/// Remove a stop request (the owner does when it stops).
#[cfg_attr(not(feature = "proxy"), allow(dead_code))]
pub(crate) fn clear_stop_request(dir: &Path) {
    let p = dir.join(STOP_FILE);
    if fs::symlink_metadata(&p).is_ok_and(|m| m.uid() == euid()) {
        let _ = fs::remove_file(p);
    }
}

/// What [`stop`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopOutcome {
    /// Nothing was running.
    NotRunning,
    /// Nothing was running; a stale or invalid state file was removed.
    RemovedStale,
    /// The proxy stopped (its state file is gone).
    Stopped(SharedProxyState),
    /// The request was written but the owner has not stopped within the
    /// wait (it may be busy, or an older earwig that does not read
    /// requests).
    Requested(SharedProxyState),
}

/// Turn the shared proxy off, whoever runs it: a stop request
/// ([`request_stop`]), then wait up to `wait` for its state file to go.
/// Stale and invalid state files are removed instead. Never signals a
/// process.
pub fn stop(dir: &Path, wait: Duration) -> std::io::Result<StopOutcome> {
    match shared_status(dir) {
        SharedProxyStatus::NotRunning => Ok(StopOutcome::NotRunning),
        SharedProxyStatus::Stale { .. } | SharedProxyStatus::Invalid { .. } => {
            Ok(if remove_stale_state(dir) {
                StopOutcome::RemovedStale
            } else {
                StopOutcome::NotRunning
            })
        }
        SharedProxyStatus::Running(s) => {
            request_stop(dir, &s)?;
            let deadline = std::time::Instant::now() + wait;
            loop {
                let same = matches!(read_state(dir), Ok(Some(ref now)) if now.pid == s.pid && now.started_ms == s.started_ms);
                if !same {
                    return Ok(StopOutcome::Stopped(s));
                }
                if std::time::Instant::now() >= deadline {
                    return Ok(StopOutcome::Requested(s));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

/// The owner's exclusive hold on the shared proxy: an `flock` on
/// [`LOCK_FILE`], released when dropped (or by the kernel when the owner
/// dies).
#[derive(Debug)]
#[cfg_attr(not(feature = "proxy"), allow(dead_code))]
pub(crate) struct OwnerLock {
    _file: fs::File,
}

#[cfg_attr(not(feature = "proxy"), allow(dead_code))]
impl OwnerLock {
    /// Take the lock without waiting. `Ok(None)` when another process (or
    /// another shared proxy in this one) holds it.
    pub(crate) fn try_acquire(dir: &Path) -> std::io::Result<Option<OwnerLock>> {
        use std::os::fd::AsRawFd;
        ensure_state_dir(dir)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.join(LOCK_FILE))?;
        // SAFETY: a valid descriptor we own.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(Some(OwnerLock { _file: file }));
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            Ok(None)
        } else {
            Err(e)
        }
    }

    /// [`OwnerLock::try_acquire`], waiting up to `wait` while the holder
    /// is on its way out: it holds the lock until just after it removed
    /// its state file, so "no state file but the lock is held" right
    /// after `earwig proxy off` is a proxy still stopping, not one
    /// running. A holder with a state file (running, or starting with one
    /// written) is not waited for.
    pub(crate) fn acquire_soon(dir: &Path, wait: Duration) -> std::io::Result<Option<OwnerLock>> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            if let Some(l) = Self::try_acquire(dir)? {
                return Ok(Some(l));
            }
            let stopping = matches!(read_state(dir), Ok(None));
            if !stopping || std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Tmp {
            static N: AtomicU64 = AtomicU64::new(0);
            let p = std::env::temp_dir().join(format!(
                "earwig-shared-test-{}-{name}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn files(t: &Tmp) -> (PathBuf, PathBuf) {
        let ca = t.0.join("ca dir/earwig-ca.pem");
        let bundle = t.0.join("ca dir/earwig-ca-bundle.pem");
        fs::create_dir_all(ca.parent().unwrap()).unwrap();
        fs::write(&ca, "cert").unwrap();
        fs::write(&bundle, "bundle").unwrap();
        (ca, bundle)
    }

    #[test]
    fn a_state_round_trips_through_the_file_with_private_permissions() {
        let t = Tmp::new("roundtrip");
        let dir = t.0.join("state");
        let (ca, bundle) = files(&t);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = SharedProxyState::new(
            l.local_addr().unwrap(),
            std::process::id(),
            &ca,
            &bundle,
            "test",
        );
        write_state_file(&dir, &s).unwrap();
        let meta = fs::metadata(state_path(&dir)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // No temp file left behind (atomic rename).
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(STATE_FILE)]);
        assert_eq!(shared_status(&dir), SharedProxyStatus::Running(s.clone()));
        assert!(is_running(&dir));
        // The text is what the module docs show, and parses back.
        let text = fs::read_to_string(state_path(&dir)).unwrap();
        assert!(text.contains("\nschema=1\n") && text.contains(&format!("\npid={}\n", s.pid)));
        assert_eq!(SharedProxyState::parse(&text).unwrap(), s);
        // Unknown keys and comments are ignored (fields are only added).
        let more = format!("{text}# later\nnew_field=whatever\n");
        assert_eq!(SharedProxyState::parse(&more).unwrap(), s);
        // A replacement is atomic too: readers see the old or the new.
        let s2 = SharedProxyState::new(s.address, s.pid, &ca, &bundle, "second");
        write_state_file(&dir, &s2).unwrap();
        assert_eq!(shared_status(&dir).running().unwrap().owner, "second");
        assert!(!remove_state_if(
            &dir,
            &SharedProxyState {
                pid: 77,
                ..s2.clone()
            }
        ));
        assert!(remove_state_if(&dir, &s2));
        assert_eq!(shared_status(&dir), SharedProxyStatus::NotRunning);
    }

    #[test]
    fn a_dead_owner_or_a_closed_port_is_stale() {
        let t = Tmp::new("stale");
        let dir = t.0.join("state");
        let (ca, bundle) = files(&t);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        // A pid that exited.
        let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let dead = c.id();
        c.wait().unwrap();
        write_state_file(&dir, &SharedProxyState::new(addr, dead, &ca, &bundle, "")).unwrap();
        let st = shared_status(&dir);
        assert!(
            matches!(&st, SharedProxyStatus::Stale { reason, .. } if reason.contains("gone")),
            "{st:?}"
        );
        assert!(!is_running(&dir));
        // Alive owner, nothing listening.
        drop(l);
        write_state_file(
            &dir,
            &SharedProxyState::new(addr, std::process::id(), &ca, &bundle, ""),
        )
        .unwrap();
        let st = shared_status(&dir);
        assert!(
            matches!(&st, SharedProxyStatus::Stale { reason, .. } if reason.contains("accepts")),
            "{st:?}"
        );
        // Stale files can be cleaned up; running ones cannot.
        assert!(remove_stale_state(&dir));
        assert_eq!(shared_status(&dir), SharedProxyStatus::NotRunning);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let live = SharedProxyState::new(
            l.local_addr().unwrap(),
            std::process::id(),
            &ca,
            &bundle,
            "",
        );
        write_state_file(&dir, &live).unwrap();
        assert!(!remove_stale_state(&dir));
        assert!(is_running(&dir));
    }

    #[test]
    fn tampered_files_are_refused() {
        let t = Tmp::new("tamper");
        let (ca, bundle) = files(&t);
        let good =
            SharedProxyState::new("127.0.0.1:4000".parse().unwrap(), 4242, &ca, &bundle, "x");
        let text = good.to_text().unwrap();
        assert!(SharedProxyState::parse(&text).is_ok());
        let ca_s = ca.display().to_string();
        for (from, to) in [
            ("address=127.0.0.1:4000", "address=10.0.0.1:4000"),
            ("address=127.0.0.1:4000", "address=0.0.0.0:4000"),
            ("address=127.0.0.1:4000", "address=127.0.0.1:0"),
            (
                "address=127.0.0.1:4000",
                "address=127.0.0.1:4000;touch /tmp/x",
            ),
            ("address=127.0.0.1:4000", "address=$(touch /tmp/x)"),
            ("address=127.0.0.1:4000", "address=example.com:4000"),
            ("pid=4242", "pid=1"),
            ("pid=4242", "pid=-5"),
            ("pid=4242", "pid=42 42"),
            ("schema=1", "schema=2"),
            (&format!("ca_cert={ca_s}"), "ca_cert=relative/earwig-ca.pem"),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}$(id)")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}`id`")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s};id")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}\"")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}'")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}\\n")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}|x")),
            (&format!("ca_cert={ca_s}"), &format!("ca_cert={ca_s}\u{7}")),
            ("started_ms=", "started_ms=x"),
        ] {
            let bad = text.replacen(from, to, 1);
            assert_ne!(bad, text, "{from} not in {text}");
            assert!(SharedProxyState::parse(&bad).is_err(), "accepted {to:?}");
        }
        assert!(SharedProxyState::parse("schema=1\n").is_err());
        assert!(SharedProxyState::parse("garbage").is_err());
        // [::1] is loopback too.
        let v6 = text.replacen("address=127.0.0.1:4000", "address=[::1]:4000", 1);
        assert!(SharedProxyState::parse(&v6).is_ok());

        // A tampered file on disk reads as invalid, not running.
        let dir = t.0.join("state");
        ensure_state_dir(&dir).unwrap();
        fs::write(state_path(&dir), text.replace("127.0.0.1", "10.1.2.3")).unwrap();
        assert!(matches!(
            shared_status(&dir),
            SharedProxyStatus::Invalid { .. }
        ));
        // A symlink is refused.
        fs::remove_file(state_path(&dir)).unwrap();
        let elsewhere = t.0.join("elsewhere.state");
        fs::write(&elsewhere, &text).unwrap();
        std::os::unix::fs::symlink(&elsewhere, state_path(&dir)).unwrap();
        assert!(matches!(
            shared_status(&dir),
            SharedProxyStatus::Invalid { .. }
        ));
        // Writing refuses an invalid state.
        let bad = SharedProxyState::new("10.0.0.1:80".parse().unwrap(), 4242, &ca, &bundle, "");
        assert!(write_state_file(&t.0.join("w"), &bad).is_err());
    }

    #[test]
    fn only_one_owner_holds_the_lock() {
        let t = Tmp::new("lock");
        let dir = t.0.join("state");
        let a = OwnerLock::try_acquire(&dir).unwrap();
        assert!(a.is_some());
        // A second hold fails, also from the same process.
        assert!(OwnerLock::try_acquire(&dir).unwrap().is_none());
        drop(a);
        // Free again once released. (Other tests here fork children; one
        // can hold a copy of the descriptor for the instant before its
        // exec closes it, so allow a moment.)
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut again = None;
        while again.is_none() && std::time::Instant::now() < deadline {
            again = OwnerLock::try_acquire(&dir).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(again.is_some());
        let mode = fs::metadata(dir.join(LOCK_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// `earwig proxy off` then `on` at once: the old owner has removed
    /// its state file but holds the lock a moment longer. The new start
    /// waits for it rather than failing; a running owner (state file
    /// there) is not waited for.
    #[test]
    fn a_start_waits_for_an_owner_that_is_stopping_only() {
        let t = Tmp::new("soon");
        let dir = t.0.join("state");
        let held = OwnerLock::try_acquire(&dir).unwrap().unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let started = std::time::Instant::now();
        let got = OwnerLock::acquire_soon(&dir, Duration::from_secs(5)).unwrap();
        assert!(got.is_some(), "the stopping owner's lock was waited for");
        assert!(started.elapsed() >= Duration::from_millis(250));
        release.join().unwrap();
        // A running owner: its state file names it. No wait.
        let (ca, bundle) = files(&t);
        let addr = "127.0.0.1:9".parse().unwrap();
        write_state_file(
            &dir,
            &SharedProxyState::new(addr, std::process::id(), &ca, &bundle, ""),
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert!(
            OwnerLock::acquire_soon(&dir, Duration::from_secs(5))
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(got);
    }
}
