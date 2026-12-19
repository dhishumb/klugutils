//! The event stream: what a [`crate::Session`] emits and what
//! `earwig stream` prints, one JSON object per line.
//!
//! Each line is an [`Envelope`]:
//!
//! ```json
//! {"schema":1,"session":"4242-1734567890123","seq":7,"pid":4242,"ts_ms":1734567890456,
//!  "event":{"type":"connection","data":{ ... }}}
//! ```
//!
//! `schema` is [`SCHEMA_VERSION`]. Within one schema version fields are only
//! added (with defaults), never removed or renamed, and new event types may
//! appear: consumers should skip `type`s they do not know, which
//! [`Event::Unknown`] does for Rust consumers.

use serde::{Deserialize, Deserializer, Serialize};

use crate::caps::Capabilities;
use crate::model::{
    AllocSites, Connection, Flow, HeapSnapshot, LeakReport, LogRecord, Millis, ProcessInfo,
    ProfileSample,
};
use crate::overview::ProcessOverview;

/// Version of the JSON event schema. Bumped on any breaking change.
pub const SCHEMA_VERSION: u32 = 1;

/// Sent first on every subscription: who is being watched and in which
/// mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session: String,
    pub process: ProcessInfo,
    /// True when earwig started the process (`earwig run`), so its
    /// stdout/stderr are captured.
    pub launched: bool,
    pub capabilities: Capabilities,
    pub earwig_version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warn,
    Error,
}

/// Something about the session itself: a log source opened or failed, a
/// fallback was taken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub level: NoticeLevel,
    pub message: String,
}

/// State of the session's HTTPS-decrypting proxy (see
/// [`crate::proxy`]): sent when it starts, when its counters change and
/// when it stops. Only for sessions started with a proxy.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ProxyStatus {
    pub running: bool,
    /// Listening address, always on 127.0.0.1 (`127.0.0.1:PORT`).
    pub address: Option<String>,
    /// The local CA's certificate (public). The private key is never
    /// part of any event or export.
    pub ca_cert: Option<String>,
    /// System roots plus the CA, for `SSL_CERT_FILE` and similar.
    pub ca_bundle: Option<String>,
    pub ca_name: Option<String>,
    /// The CA was created when this proxy started.
    pub ca_created: bool,
    /// Hosts tunnelled without decryption.
    pub passthrough: Vec<String>,
    /// Client connections accepted.
    pub connections: u64,
    /// TLS connections decrypted.
    pub decrypted: u64,
    /// Connections tunnelled without decryption (passthrough).
    pub tunnelled: u64,
    /// Upstream connections or TLS handshakes that failed (never
    /// bypassed).
    pub upstream_failures: u64,
    /// Hosts whose client refused earwig's certificate (pinning, or a
    /// client that ignores the CA variables).
    pub rejected_hosts: Vec<String>,
    /// Why the proxy is not running, when it failed.
    pub error: Option<String>,
}

/// The watched process ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitInfo {
    /// Exit code, when known (launched processes only).
    #[serde(default)]
    pub code: Option<i32>,
    /// Terminating signal, when known.
    #[serde(default)]
    pub signal: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    Started(SessionInfo),
    /// New or changed connection; upsert by `id`.
    Connection(Connection),
    Log(LogRecord),
    /// Captured traffic: an HTTP exchange or a connection's flow (full
    /// mode only); upsert by `id`. Boxed: flows are large and rarer than
    /// log lines.
    Flow(Box<Flow>),
    /// One sampling window (per-function and per-module time, call
    /// tree); upsert by `id`. Emitted while profiling is on (see
    /// [`crate::Session::start_profile`]).
    ProfileSample(Box<ProfileSample>),
    /// One heap measurement, emitted while heap polling is on; a series
    /// of them charts growth.
    HeapSnapshot(Box<HeapSnapshot>),
    Notice(Notice),
    Exited(ExitInfo),
    /// An event type this version of earwig-core does not know (from a
    /// newer producer). Its data is dropped.
    Unknown,
    /// Result of a `leaks` check (on demand); replaces the previous one.
    Leaks(Box<LeakReport>),
    /// Allocation call sites of live memory; replaces the previous one.
    /// Needs MallocStackLogging (`earwig run --malloc-stacks`).
    AllocSites(Box<AllocSites>),
    /// The HTTPS proxy's state; replaces the previous one.
    Proxy(ProxyStatus),
    /// What the process is: executable, arguments, working directory,
    /// where its output goes, resources, listening ports, runtime and
    /// project. Sent at start, when something other than the resource
    /// figures changes, and about every 10 s; replaces the previous one.
    /// Environment values are never included (names only).
    Overview(Box<ProcessOverview>),
    /// The inbound tap's state (see [`crate::Session::start_tap`]); replaces the
    /// previous one.
    Tap(TapStatus),
    /// What earwig sees from inside a program it started (traffic through
    /// the interposer, Python functions and memory through the agent; see
    /// [`crate::inproc`]); replaces the previous one. Launched sessions
    /// only.
    InProcess(InProcessStatus),
}

/// Whether one in-process probe is working (see [`InProcessStatus`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeState {
    /// Not asked for (attached session, opted out, or not this kind of
    /// program).
    #[default]
    Off,
    /// Set up; the program has not reported yet.
    Waiting,
    /// Working: `pids` report.
    Active,
    /// Cannot work for this program; `detail` says why.
    Unavailable,
    #[serde(other)]
    Unknown,
}

/// One in-process probe.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ProbeStatus {
    pub state: ProbeState,
    /// Processes reporting (the program and its children).
    pub pids: Vec<u32>,
    /// One line: what is seen, or why not and what to do.
    pub detail: Option<String>,
    /// Traffic only: messages the program dropped because earwig could
    /// not keep up (their bytes show as gaps).
    pub dropped: u64,
}

impl ProbeStatus {
    pub fn active(&self) -> bool {
        self.state == ProbeState::Active
    }
}

/// What earwig sees from inside a program it started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct InProcessStatus {
    /// Requests and responses on the app's own connections, read inside
    /// the program (`DYLD_INSERT_LIBRARIES`).
    pub traffic: ProbeStatus,
    /// Python functions and memory (earwig's agent on `PYTHONPATH`).
    pub python: ProbeStatus,
}

/// State of a session's inbound tap: a port on 127.0.0.1 that forwards
/// to the app's listening port and decodes what passes (see
/// [`crate::Session::start_tap`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct TapStatus {
    pub running: bool,
    /// Where clients should send requests: `127.0.0.1:PORT`.
    pub listen: Option<String>,
    /// The app's address the tap forwards to: `127.0.0.1:8000`.
    pub upstream: Option<String>,
    /// Client connections accepted.
    pub connections: u64,
    /// Requests decoded.
    pub requests: u64,
    /// Why it is not running, when it failed or stopped.
    pub error: Option<String>,
}

impl TapStatus {
    /// `http://127.0.0.1:PORT`, while running.
    pub fn url(&self) -> Option<String> {
        self.listen
            .as_ref()
            .filter(|_| self.running)
            .map(|a| format!("http://{a}"))
    }
}

/// Every `type` tag this version knows.
const KNOWN_TYPES: [&str; 15] = [
    "started",
    "connection",
    "log",
    "flow",
    "profile_sample",
    "heap_snapshot",
    "notice",
    "exited",
    "unknown",
    "leaks",
    "alloc_sites",
    "proxy",
    "overview",
    "tap",
    "in_process",
];

/// Deserialize an event, mapping a `type` this version does not know to
/// [`Event::Unknown`] instead of failing the whole line.
fn lenient_event<'de, D: Deserializer<'de>>(d: D) -> Result<Event, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let known = v
        .get("type")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|t| KNOWN_TYPES.contains(&t));
    if !known {
        return Ok(Event::Unknown);
    }
    Event::deserialize(v).map_err(serde::de::Error::custom)
}

impl Event {
    /// The `type` tag as it appears in JSON.
    pub fn kind(&self) -> &'static str {
        match self {
            Event::Started(_) => "started",
            Event::Connection(_) => "connection",
            Event::Log(_) => "log",
            Event::Flow(_) => "flow",
            Event::ProfileSample(_) => "profile_sample",
            Event::HeapSnapshot(_) => "heap_snapshot",
            Event::Notice(_) => "notice",
            Event::Exited(_) => "exited",
            Event::Unknown => "unknown",
            Event::Leaks(_) => "leaks",
            Event::AllocSites(_) => "alloc_sites",
            Event::Proxy(_) => "proxy",
            Event::Overview(_) => "overview",
            Event::Tap(_) => "tap",
            Event::InProcess(_) => "in_process",
        }
    }
}

/// One line of the stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub schema: u32,
    /// Session id, unique per attach/launch; lets one consumer multiplex
    /// several sessions.
    pub session: String,
    /// Position of this line in the subscriber's stream: 0, 1, 2, ... with
    /// no gaps. Each subscription (and each `earwig stream`) counts
    /// separately.
    pub seq: u64,
    /// The pid the session watches.
    pub pid: u32,
    pub ts_ms: Millis,
    #[serde(deserialize_with = "lenient_event")]
    pub event: Event,
}

impl Envelope {
    /// Serialize as one line of newline-delimited JSON (no trailing newline).
    pub fn to_json_line(&self) -> String {
        // Serialising these plain data types cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Parse one line of the stream.
    pub fn from_json_line(line: &str) -> Result<Envelope, serde_json::Error> {
        serde_json::from_str(line)
    }
}
