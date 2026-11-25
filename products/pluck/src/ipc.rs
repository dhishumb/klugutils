//! Daemon ⇄ CLI protocol: a Unix domain socket at `~/.pluck/pluck.sock`
//! (mode 0600), newline-delimited JSON, one request and one response per
//! connection. Image bytes travel base64-encoded.
//!
//! The daemon runs `serve` on a thread; requests act on `store` directly,
//! `Show`/`ShowMenu`/`ShowSettings` go through `main::dispatch_external`
//! (Settings is spawned as its own process), `Reload` through
//! `main::reload_config`. `Menu` is the one request answered only when a
//! person acts: its connection thread waits for the pick, with no timeout.
//! Clients call `request`. Windows: not implemented yet (named pipes are a follow-up);
//! both sides return "unsupported".

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::store::{self, Item, Kind};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Show,
    /// Open the launcher's root (`pluck menu` from a terminal).
    ShowMenu,
    /// Open the note editor on a blank note (`pluck note`).
    NewNote,
    /// Open the Import curl form (`pluck import-curl`, 3.11.0).
    ImportCurl,
    /// `pluck menu` with piped stdin: show `lines` and answer `Pick` with
    /// the chosen one, or `Cancelled`. Never stored or logged.
    Menu {
        lines: Vec<String>,
        #[serde(default)]
        prompt: Option<String>,
    },
    ShowSettings,
    /// Store `kind` (as `pluck copy` does) and put it on the clipboard.
    Copy {
        kind: WireKind,
    },
    /// Item `index` (0 = newest), full content.
    Get {
        index: usize,
    },
    /// Up to `limit` items, newest first, as previews.
    List {
        limit: Option<usize>,
    },
    Remove {
        index: usize,
    },
    /// Toggle pinned.
    Pin {
        index: usize,
    },
    /// Remove every unpinned item.
    Clear,
    Status,
    /// Re-read config.json and apply it (theme, panel size, capture
    /// settings; hotkeys are re-registered when they changed).
    Reload,
    /// Move every Secret value still under the pre-3.0 keychain service
    /// (`store::migrate_secrets`); may raise a Keychain prompt per value.
    MigrateSecrets,
    /// `pluck doctor kludge` (3.11.1): Kludge's calls run from the daemon,
    /// with its environment; answered `Text`.
    DoctorKludge,
    /// `pluck doctor` (3.17.0): the daemon's store key and counts, as
    /// `Text`; never key material or data.
    Doctor,
    /// Seal the daemon's store key to `recovery.pub` now (3.17.4: a
    /// recovery key was just made or rotated), with the key it holds;
    /// `Text` says how it went, `Error` why not. Nothing secret crosses.
    Seal,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Ok,
    /// `MigrateSecrets`: values moved now, values still under an old service.
    Secrets {
        moved: usize,
        remaining: usize,
    },
    Item(WireItem),
    Items(Vec<WireItem>),
    /// `Menu`: the line picked.
    Pick(String),
    /// `Menu`: closed without a pick (Esc, clicked away, replaced by
    /// another menu).
    Cancelled,
    Status {
        pid: u32,
        uptime_s: u64,
        items: usize,
        pinned: usize,
        secrets: usize,
        hotkeys_ok: bool,
        version: String,
        /// macOS: whether the daemon holds the Accessibility grant, asked
        /// now (3.38.1, for `klug privacy`). None elsewhere, and from an
        /// older daemon.
        #[serde(default)]
        accessibility: Option<bool>,
    },
    /// A report to print (`DoctorKludge`).
    Text(String),
    Error(String),
}

impl Response {
    /// The variant's name: what a log or an error may say about an
    /// unexpected answer (never its contents: an item's text, a pick).
    pub fn kind(&self) -> &'static str {
        match self {
            Response::Ok => "Ok",
            Response::Secrets { .. } => "Secrets",
            Response::Item(_) => "Item",
            Response::Items(_) => "Items",
            Response::Pick(_) => "Pick",
            Response::Cancelled => "Cancelled",
            Response::Status { .. } => "Status",
            Response::Text(_) => "Text",
            Response::Error(_) => "Error",
        }
    }
}

/// An item as it crosses the socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireItem {
    /// Position in the list (0 = newest), as `pluck ls` numbers it.
    pub index: usize,
    pub id: u64,
    /// Seconds since the Unix epoch.
    pub captured_at: u64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub slot: Option<u8>,
    #[serde(default)]
    pub pinned: bool,
    pub kind: WireKind,
    /// The content was cut short (a `List` preview, or an image sent
    /// without its bytes).
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireKind {
    Text(String),
    Image {
        #[serde(default)]
        w: u32,
        #[serde(default)]
        h: u32,
        /// Byte length of the PNG (also when `png` is left out).
        #[serde(default)]
        len: u64,
        #[serde(default, with = "b64", skip_serializing_if = "Vec::is_empty")]
        png: Vec<u8>,
    },
    Files(Vec<PathBuf>),
}

/// `Vec<u8>` as a base64 string.
mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

/// Characters of text kept in a `List` preview.
const PREVIEW_CHARS: usize = 200;

/// Daemon start time, for `Status`.
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

pub fn socket_path() -> Option<PathBuf> {
    crate::paths::file(crate::paths::SOCKET_FILE)
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `item` for the wire. `full` sends the whole text / the image bytes;
/// otherwise a preview.
fn wire_item(index: usize, item: &Item, full: bool) -> Result<WireItem, String> {
    let mut truncated = false;
    let kind = match &item.kind {
        Kind::Text(t) => {
            if full || t.chars().count() <= PREVIEW_CHARS {
                WireKind::Text(t.to_string())
            } else {
                truncated = true;
                WireKind::Text(t.chars().take(PREVIEW_CHARS).collect())
            }
        }
        Kind::Image { w, h, len, .. } => {
            let png = if full {
                store::read_blob(&item.kind)?
            } else {
                truncated = true;
                Vec::new()
            };
            WireKind::Image {
                w: *w,
                h: *h,
                len: *len,
                png,
            }
        }
        Kind::Files(f) => WireKind::Files(f.clone()),
    };
    Ok(WireItem {
        index,
        id: item.id,
        captured_at: unix_secs(item.captured_at),
        label: item.label.clone(),
        slot: item.slot,
        pinned: item.pinned,
        kind,
        truncated,
    })
}

fn index_of(id: u64) -> usize {
    store::snapshot()
        .items
        .iter()
        .position(|i| i.id == id)
        .unwrap_or(0)
}

/// Daemon side: answer one request.
fn handle(req: Request) -> Response {
    match req {
        Request::Show => crate::dispatch_external(crate::Event::Show),
        Request::ShowMenu => crate::dispatch_external(crate::Event::ShowMenu),
        Request::NewNote => crate::dispatch_external(crate::Event::NewNote),
        Request::ImportCurl => crate::dispatch_external(crate::Event::ImportCurl),
        Request::Menu { lines, prompt } => menu(lines, prompt),
        Request::ShowSettings => crate::dispatch_external(crate::Event::ShowSettings),
        Request::Copy { kind } => {
            let payload = match kind {
                WireKind::Text(t) => store::Payload::Text(t),
                WireKind::Image { png, .. } => store::Payload::Image(png),
                WireKind::Files(f) => store::Payload::Files(f),
            };
            let id = match store::push(payload, true) {
                Ok(id) => id,
                Err(e) => return Response::Error(e),
            };
            let snap = store::snapshot();
            let Some((index, item)) = snap.items.iter().enumerate().find(|(_, i)| i.id == id)
            else {
                return Response::Error("item vanished after copy".into());
            };
            if let Err(e) = crate::paste::put_on_clipboard(item) {
                say!("copy: stored #{id}, but {e}");
                return Response::Error(format!("stored, but {e}"));
            }
            say!("ipc copy → #{id}");
            match wire_item(index, item, false) {
                Ok(w) => Response::Item(w),
                Err(e) => Response::Error(e),
            }
        }
        Request::Get { index } => match store::by_index(index) {
            Some(item) => match wire_item(index, &item, true) {
                Ok(w) => Response::Item(w),
                Err(e) => Response::Error(e),
            },
            None => Response::Error(format!("no item {index}")),
        },
        Request::List { limit } => {
            let snap = store::snapshot();
            let n = limit.unwrap_or(usize::MAX);
            let mut out = Vec::new();
            for (i, item) in snap.items.iter().enumerate().take(n) {
                match wire_item(i, item, false) {
                    Ok(w) => out.push(w),
                    Err(e) => return Response::Error(e),
                }
            }
            Response::Items(out)
        }
        Request::Remove { index } => match store::by_index(index) {
            Some(item) if store::delete_entry(item.id) => Response::Ok,
            _ => Response::Error(format!("no item {index}")),
        },
        Request::Pin { index } => {
            let Some(item) = store::by_index(index) else {
                return Response::Error(format!("no item {index}"));
            };
            if store::toggle_pin(item.id).is_none() {
                return Response::Error(format!("no item {index}"));
            }
            match store::snapshot().items.iter().find(|i| i.id == item.id) {
                Some(now) => match wire_item(index_of(item.id), now, false) {
                    Ok(w) => Response::Item(w),
                    Err(e) => Response::Error(e),
                },
                // Unpinning the oldest item past the cap evicts it.
                None => Response::Error(format!("item {index} was unpinned and evicted")),
            }
        }
        Request::Clear => {
            store::clear_unpinned();
            Response::Ok
        }
        Request::Status => {
            let store::Counts {
                items,
                pinned,
                secrets,
                ..
            } = store::counts();
            Response::Status {
                pid: std::process::id(),
                uptime_s: STARTED.get().map_or(0, |t| t.elapsed().as_secs()),
                items,
                pinned,
                secrets,
                hotkeys_ok: crate::hotkeys_ok(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                // Only a check: never the system prompt.
                accessibility: cfg!(target_os = "macos")
                    .then(|| crate::platform::accessibility_trusted(false)),
            }
        }
        Request::Reload => {
            crate::reload_config();
            Response::Ok
        }
        Request::MigrateSecrets => {
            let (moved, remaining) = store::migrate_secrets();
            Response::Secrets { moved, remaining }
        }
        Request::DoctorKludge => Response::Text(crate::sources::kludge::doctor::daemon_report()),
        Request::Doctor => Response::Text(crate::storecli::daemon_doctor()),
        // The key resolved at start (`crypto::init`): no Keychain read.
        Request::Seal => match crate::recovery::seal_held(crate::crypto::state().key().as_ref()) {
            Ok(line) => Response::Text(line),
            Err(e) => Response::Error(e),
        },
        // Answered (and flushed) by the connection handler before exiting.
        Request::Quit => Response::Ok,
    }
}

/// `Menu`: hand the lines to the panel and wait (as long as it takes)
/// for the pick. A newer `Menu` answers this one `Cancelled`.
fn menu(lines: Vec<String>, prompt: Option<String>) -> Response {
    let n = lines.len();
    let (seq, rx) = crate::sources::menu::submit(lines, prompt);
    match crate::dispatch_external(crate::Event::Menu) {
        Response::Ok => {}
        other => {
            crate::sources::menu::answer(seq, None);
            return other;
        }
    }
    let resp = match rx.recv() {
        Ok(Some(line)) => Response::Pick(line),
        Ok(None) | Err(_) => Response::Cancelled,
    };
    // The count and the outcome only: never the lines.
    say!(
        "ipc menu ({n} lines): {}",
        if matches!(resp, Response::Pick(_)) {
            "picked"
        } else {
            "cancelled"
        }
    );
    resp
}

/// The longest request line accepted: a base64 image at the size cap,
/// with room for JSON escaping of text.
fn max_request_bytes() -> u64 {
    request_cap(&crate::config::get())
}

/// `max_request_bytes` for `cfg`; `pluck menu` checks its input against
/// it before sending.
pub fn request_cap(cfg: &crate::config::Config) -> u64 {
    (cfg.max_image_bytes.max(cfg.max_entry_bytes) as u64) * 4 + (1 << 20)
}

const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// `DoctorKludge`: five calls, one of which may load a model (30 s).
pub const DOCTOR_TIMEOUT: Duration = Duration::from_secs(120);

/// Temporary name the daemon binds before renaming to `SOCKET_FILE`.
#[cfg_attr(not(unix), allow(dead_code))]
const TMP_SOCKET_FILE: &str = ".sock.tmp";

/// macOS `sun_path` holds 104 bytes including the terminating NUL.
#[cfg_attr(not(unix), allow(dead_code))]
const MAX_SOCKET_PATH: usize = 103;

/// Explains the cryptic "shorter than SUN_LEN" error for a deep
/// `$PLUCK_HOME`.
#[cfg_attr(not(unix), allow(dead_code))]
fn too_long_hint(path: &std::path::Path) -> String {
    let n = path.as_os_str().len();
    if n > MAX_SOCKET_PATH {
        format!(
            " (the socket path is {n} bytes; Unix sockets allow {MAX_SOCKET_PATH}: \
             use a shorter {})",
            crate::paths::HOME_ENV
        )
    } else {
        String::new()
    }
}

#[cfg(unix)]
mod imp {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    use super::*;

    /// Daemon side: bind the socket and answer requests on a background
    /// thread for the life of the process. Call while holding the instance
    /// lock, so any socket file already there is stale.
    pub fn serve() {
        let _ = STARTED.set(Instant::now());
        let Some(path) = socket_path() else {
            say!("ipc: no data directory; CLI disabled");
            return;
        };
        match std::fs::remove_file(&path) {
            Ok(()) => say!("ipc: removed stale socket {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => say!("ipc: could not remove {}: {e}", path.display()),
        }
        // Bind under a temporary name, restrict it to the owner, then
        // rename into place: the socket is never reachable with wider
        // permissions. The name is shorter than the real one, so it fits
        // in sun_path whenever the real path does. (We hold the instance
        // lock, so no other daemon is binding it.)
        let tmp = path.with_file_name(TMP_SOCKET_FILE);
        let _ = std::fs::remove_file(&tmp);
        let listener = match UnixListener::bind(&tmp) {
            Ok(l) => l,
            Err(e) => {
                say!(
                    "ipc: bind {} failed: {e}{}; CLI disabled",
                    tmp.display(),
                    too_long_hint(&path)
                );
                return;
            }
        };
        if let Err(e) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .and_then(|()| std::fs::rename(&tmp, &path))
        {
            say!(
                "ipc: could not publish {}: {e}; CLI disabled",
                path.display()
            );
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        say!("ipc: listening on {}", path.display());
        std::thread::Builder::new()
            .name("ipc".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    match conn {
                        Ok(stream) => {
                            let _ = std::thread::Builder::new()
                                .name("ipc-conn".into())
                                .spawn(move || connection(stream));
                        }
                        Err(e) => {
                            say!("ipc: accept failed: {e}");
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            })
            .expect("spawn ipc thread");
    }

    /// The peer runs as this user (the socket is 0600 in a 0700 dir, so
    /// this is a second check). Off macOS: true (no `getpeereid` wired).
    fn peer_is_us(stream: &UnixStream) -> bool {
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (0, 0);
            // SAFETY: getpeereid writes two integers for a valid socket fd.
            let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
            // SAFETY: getuid has no preconditions.
            rc == 0 && uid == unsafe { libc::getuid() }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = stream;
            true
        }
    }

    fn connection(stream: UnixStream) {
        if !peer_is_us(&stream) {
            say!("ipc: refused a connection from another user");
            return;
        }
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let mut line = Vec::new();
        let limit = max_request_bytes();
        let read = BufReader::new((&stream).take(limit)).read_until(b'\n', &mut line);
        let (resp, quit) = match read {
            Err(e) => (Response::Error(format!("read request: {e}")), false),
            Ok(_) if !line.ends_with(b"\n") && line.len() as u64 >= limit => (
                Response::Error(format!("request larger than {limit} bytes")),
                false,
            ),
            Ok(_) => match serde_json::from_slice::<Request>(&line) {
                Ok(req) => {
                    let quit = req == Request::Quit;
                    if matches!(req, Request::DoctorKludge) {
                        // Its calls take up to a minute (a model loading).
                        let _ = stream.set_write_timeout(Some(DOCTOR_TIMEOUT));
                    }
                    if matches!(req, Request::Menu { .. }) {
                        // Answered when a person picks: minutes, maybe.
                        let _ = stream.set_read_timeout(None);
                        let _ = stream.set_write_timeout(None);
                    }
                    if !matches!(
                        req,
                        Request::Status | Request::List { .. } | Request::Get { .. }
                    ) {
                        say!("ipc {}", request_name(&req));
                    }
                    (handle(req), quit)
                }
                Err(e) => (Response::Error(format!("bad request: {e}")), false),
            },
        };
        let mut out = match serde_json::to_vec(&resp) {
            Ok(v) => v,
            Err(e) => {
                say!("ipc: serialize response: {e}");
                return;
            }
        };
        out.push(b'\n');
        let mut w = &stream;
        let _ = w.write_all(&out).and_then(|()| w.flush());
        if quit {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            crate::quit_now();
        }
    }

    /// Client side: send `req` to the running daemon and wait for its answer.
    pub fn request(req: &Request) -> Result<Response, String> {
        request_timeout(req, Some(IO_TIMEOUT))
    }

    /// `request` with its own wait for the answer, for a request the
    /// daemon may answer only after a person acts (`MigrateSecrets` waits
    /// on Keychain prompts; `Menu` on a pick, with `None`: no limit).
    pub fn request_timeout(req: &Request, timeout: Option<Duration>) -> Result<Response, String> {
        let path = socket_path().ok_or("no data directory")?;
        let stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(DAEMON_NOT_RUNNING.into());
            }
            Err(e) => {
                return Err(format!(
                    "connect {}: {e}{}",
                    path.display(),
                    too_long_hint(&path)
                ));
            }
        };
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_read_timeout(timeout);
        let mut body = serde_json::to_vec(req).map_err(|e| format!("encode request: {e}"))?;
        body.push(b'\n');
        let mut w = &stream;
        w.write_all(&body)
            .and_then(|()| w.flush())
            .map_err(|e| format!("send request: {e}"))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut line = Vec::new();
        BufReader::new(&stream)
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("read response: {e}"))?;
        if line.is_empty() {
            return Err("the daemon closed the connection without answering".into());
        }
        serde_json::from_slice(&line).map_err(|e| format!("bad response: {e}"))
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;

    pub fn serve() {
        let _ = STARTED.set(Instant::now());
        let _ = handle; // keeps the daemon-side dispatcher compiled
        let _ = max_request_bytes;
        let _ = IO_TIMEOUT;
        say!("ipc: the command line is unsupported on this platform");
    }

    pub fn request(req: &Request) -> Result<Response, String> {
        request_timeout(req, Some(IO_TIMEOUT))
    }

    pub fn request_timeout(_req: &Request, _timeout: Option<Duration>) -> Result<Response, String> {
        Err(format!(
            "the {} command line is unsupported on this platform",
            crate::brand::CLI
        ))
    }
}

pub use imp::{request, request_timeout, serve};

#[cfg_attr(not(unix), allow(dead_code))]
pub const DAEMON_NOT_RUNNING: &str = concat!(
    "daemon not running; start it with `",
    cli_name!(),
    " daemon`"
);

#[cfg_attr(not(unix), allow(dead_code))]
fn request_name(req: &Request) -> &'static str {
    match req {
        Request::Show => "show",
        Request::ShowMenu => "show menu",
        Request::NewNote => "new note",
        Request::ImportCurl => "import curl",
        Request::Menu { .. } => "menu",
        Request::ShowSettings => "show settings",
        Request::Copy { .. } => "copy",
        Request::Get { .. } => "get",
        Request::List { .. } => "list",
        Request::Remove { .. } => "remove",
        Request::Pin { .. } => "pin",
        Request::Clear => "clear",
        Request::Status => "status",
        Request::Reload => "reload",
        Request::MigrateSecrets => "migrate secrets",
        Request::DoctorKludge => "doctor kludge",
        Request::Doctor => "doctor",
        Request::Seal => "seal",
        Request::Quit => "quit",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T>(v: &T)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        let json = serde_json::to_string(v).unwrap();
        assert!(!json.contains('\n'), "must stay one line: {json}");
        let back: T = serde_json::from_str(&json).unwrap();
        assert_eq!(&back, v, "via {json}");
    }

    fn item(kind: WireKind) -> WireItem {
        WireItem {
            index: 2,
            id: 7,
            captured_at: 1_700_000_000,
            label: Some("name".into()),
            slot: Some(3),
            pinned: true,
            kind,
            truncated: false,
        }
    }

    #[test]
    fn every_request_round_trips() {
        for req in [
            Request::Show,
            Request::ShowMenu,
            Request::NewNote,
            Request::ImportCurl,
            Request::Menu {
                lines: vec!["alpha".into(), String::new(), "a \"quoted\"\tline".into()],
                prompt: Some("Pick a host".into()),
            },
            Request::Menu {
                lines: Vec::new(),
                prompt: None,
            },
            Request::ShowSettings,
            Request::Copy {
                kind: WireKind::Text("hi\nthere".into()),
            },
            Request::Copy {
                kind: WireKind::Image {
                    w: 0,
                    h: 0,
                    len: 3,
                    png: vec![0, 1, 255],
                },
            },
            Request::Copy {
                kind: WireKind::Files(vec!["/tmp/a b".into(), "/tmp/c".into()]),
            },
            Request::Get { index: 4 },
            Request::List { limit: None },
            Request::List { limit: Some(5) },
            Request::Remove { index: 1 },
            Request::Pin { index: 0 },
            Request::Clear,
            Request::Status,
            Request::Reload,
            Request::MigrateSecrets,
            Request::DoctorKludge,
            Request::Doctor,
            Request::Seal,
            Request::Quit,
        ] {
            round_trip(&req);
        }
    }

    #[test]
    fn every_response_round_trips() {
        for resp in [
            Response::Ok,
            Response::Item(item(WireKind::Text("t".into()))),
            Response::Items(vec![
                item(WireKind::Files(vec!["/x".into()])),
                item(WireKind::Image {
                    w: 4,
                    h: 5,
                    len: 99,
                    png: Vec::new(),
                }),
            ]),
            Response::Status {
                pid: 42,
                uptime_s: 3,
                items: 10,
                pinned: 2,
                secrets: 1,
                hotkeys_ok: true,
                version: "2.7.0".into(),
                accessibility: Some(false),
            },
            Response::Pick("beta".into()),
            Response::Text("a\nreport".into()),
            Response::Cancelled,
            Response::Error("nope".into()),
        ] {
            round_trip(&resp);
        }
    }

    #[test]
    fn an_older_daemons_status_has_no_accessibility() {
        // 3.38.0 and before: no `accessibility` field. It reads as None, so
        // `pluck status` prints no line and klug says it can't tell.
        let old = r#"{"Status":{"pid":7,"uptime_s":1,"items":0,"pinned":0,"secrets":0,"hotkeys_ok":true,"version":"3.37.0"}}"#;
        match serde_json::from_str::<Response>(old).unwrap() {
            Response::Status { accessibility, .. } => assert_eq!(accessibility, None),
            other => panic!("{}", other.kind()),
        }
    }

    #[test]
    fn a_one_mib_image_survives_base64_both_ways() {
        let png: Vec<u8> = (0..(1 << 20)).map(|i: u32| (i * 31 % 251) as u8).collect();
        let req = Request::Copy {
            kind: WireKind::Image {
                w: 0,
                h: 0,
                len: png.len() as u64,
                png: png.clone(),
            },
        };
        let json = serde_json::to_vec(&req).unwrap();
        // base64 is 4/3 the size, not a JSON array of numbers.
        assert!(json.len() < png.len() * 4 / 3 + 200, "{} bytes", json.len());
        let back: Request = serde_json::from_slice(&json).unwrap();
        let Request::Copy {
            kind: WireKind::Image { png: got, .. },
        } = back
        else {
            panic!("wrong variant");
        };
        assert_eq!(got, png);
        // And the response direction.
        let resp = Response::Item(item(WireKind::Image {
            w: 1,
            h: 1,
            len: png.len() as u64,
            png: png.clone(),
        }));
        let back: Response = serde_json::from_slice(&serde_json::to_vec(&resp).unwrap()).unwrap();
        assert_eq!(back, resp);
    }

    #[test]
    fn bad_base64_is_an_error_not_a_panic() {
        let json = r#"{"Copy":{"kind":{"Image":{"png":"!!!"}}}}"#;
        assert!(serde_json::from_str::<Request>(json).is_err());
    }
}
