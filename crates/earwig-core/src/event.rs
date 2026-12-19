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
}

/// Every `type` tag this version knows.
const KNOWN_TYPES: [&str; 11] = [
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
