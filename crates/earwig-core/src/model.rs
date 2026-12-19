//! Data types shared by the SDK, the UI and the JSON event stream.
//!
//! Every type here is plain data with serde derives. New fields are added
//! with `#[serde(default)]` so older streams still deserialize; removing or
//! renaming a field bumps [`crate::SCHEMA_VERSION`].

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use serde::{Deserialize, Serialize};

/// Milliseconds since the Unix epoch.
pub type Millis = u64;

/// A process, as much as earwig could learn about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Short name (the executable's name).
    pub name: String,
    /// Full command line, arguments joined by spaces. Empty when the
    /// process belongs to another user and its arguments are not readable.
    #[serde(default)]
    pub command: String,
    /// Path of the executable, when known.
    #[serde(default)]
    pub path: Option<String>,
}

/// A process listening on a local TCP port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listener {
    pub port: u16,
    pub pid: u32,
    pub name: String,
    pub command: String,
    /// Addresses the port is bound on (`0.0.0.0`, `::`, `127.0.0.1`, ...).
    pub addresses: Vec<IpAddr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Tcp => "TCP",
            Protocol::Udp => "UDP",
        }
    }
}

/// Socket state. TCP states follow the kernel's names; UDP sockets that
/// have a peer are [`ConnState::Open`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnState {
    Listen,
    SynSent,
    SynReceived,
    Established,
    CloseWait,
    FinWait1,
    FinWait2,
    Closing,
    LastAck,
    TimeWait,
    /// The socket is gone: earwig no longer sees it on the process.
    Closed,
    /// A UDP socket with a peer.
    Open,
    Unknown,
}

impl ConnState {
    pub fn as_str(self) -> &'static str {
        match self {
            ConnState::Listen => "listen",
            ConnState::SynSent => "syn-sent",
            ConnState::SynReceived => "syn-received",
            ConnState::Established => "established",
            ConnState::CloseWait => "close-wait",
            ConnState::FinWait1 => "fin-wait-1",
            ConnState::FinWait2 => "fin-wait-2",
            ConnState::Closing => "closing",
            ConnState::LastAck => "last-ack",
            ConnState::TimeWait => "time-wait",
            ConnState::Closed => "closed",
            ConnState::Open => "open",
            ConnState::Unknown => "unknown",
        }
    }

    /// Parse the state names `nettop` and `lsof` print (`Established`,
    /// `CloseWait`, `ESTABLISHED`, `CLOSE_WAIT`, ...).
    pub fn parse(s: &str) -> ConnState {
        let k: String = s
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match k.as_str() {
            "listen" => ConnState::Listen,
            "synsent" => ConnState::SynSent,
            "synreceived" | "synrcvd" | "synrecv" => ConnState::SynReceived,
            "established" => ConnState::Established,
            "closewait" => ConnState::CloseWait,
            "finwait1" => ConnState::FinWait1,
            "finwait2" => ConnState::FinWait2,
            "closing" => ConnState::Closing,
            "lastack" => ConnState::LastAck,
            "timewait" => ConnState::TimeWait,
            "closed" => ConnState::Closed,
            _ => ConnState::Unknown,
        }
    }
}

/// Who opened the connection, relative to the watched process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The process connected out.
    Outbound,
    /// A client connected to one of the process's listening ports.
    Inbound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceCategory {
    Aws,
    Cloud,
    Database,
    Cache,
    Queue,
    Search,
    Observability,
    Web,
    Infra,
    Other,
}

/// What a remote endpoint is: "AWS S3", "Postgres", "HTTPS", ...
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    pub category: ServiceCategory,
    /// Cloud region, when the hostname names one (`us-east-1`).
    #[serde(default)]
    pub region: Option<String>,
}

impl Service {
    /// "AWS S3 (us-east-1)" or "Postgres".
    pub fn label(&self) -> String {
        match &self.region {
            Some(r) => format!("{} ({r})", self.name),
            None => self.name.clone(),
        }
    }
}

/// One socket of the watched process (or one of its children).
///
/// Connection events are upserts: the same `id` is sent again whenever the
/// state, byte counts or hostname change, and a final time with
/// `state: closed` and `closed_ms` set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// Stable within a session.
    pub id: u64,
    pub pid: u32,
    /// Name of the process that owns the socket.
    pub process: String,
    pub protocol: Protocol,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    /// Hostname of the remote end (reverse DNS in reduced mode).
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub service: Option<Service>,
    pub state: ConnState,
    pub direction: Direction,
    /// Bytes received; `None` when the source cannot count them.
    #[serde(default)]
    pub bytes_in: Option<u64>,
    /// Bytes sent; `None` when the source cannot count them.
    #[serde(default)]
    pub bytes_out: Option<u64>,
    pub first_seen_ms: Millis,
    pub last_seen_ms: Millis,
    #[serde(default)]
    pub closed_ms: Option<Millis>,
}

impl Connection {
    /// How long the connection has been seen, up to `now_ms` while open.
    pub fn duration_ms(&self, now_ms: Millis) -> u64 {
        self.closed_ms
            .unwrap_or(now_ms)
            .saturating_sub(self.first_seen_ms)
    }

    /// The port that identifies the service: the remote port for outbound
    /// connections, the process's own port for inbound ones.
    pub fn service_port(&self) -> u16 {
        match self.direction {
            Direction::Outbound => self.remote.port(),
            Direction::Inbound => self.local.port(),
        }
    }

    /// Host name if known, else the remote IP.
    pub fn host_or_ip(&self) -> String {
        self.host
            .clone()
            .unwrap_or_else(|| self.remote.ip().to_string())
    }
}

/// Log severity, ordered from least to most severe ([`Level::Unknown`]
/// sorts lowest).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Unknown,
    Trace,
    Debug,
    Info,
    Notice,
    Warn,
    Error,
    Fatal,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Unknown => "-",
            Level::Trace => "TRACE",
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Notice => "NOTICE",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
            Level::Fatal => "FATAL",
        }
    }

    /// Recognise a level word: `info`, `WARNING`, `err`, `E`, `crit`, ...
    /// Single letters are accepted only when `allow_letter` is set.
    pub fn parse_word(word: &str, allow_letter: bool) -> Option<Level> {
        let w = word.trim().to_ascii_lowercase();
        let level = match w.as_str() {
            "trace" | "trc" | "verbose" | "finest" | "finer" => Level::Trace,
            "debug" | "dbg" | "debg" | "fine" => Level::Debug,
            "info" | "inf" | "information" | "informational" | "default" => Level::Info,
            "notice" | "note" => Level::Notice,
            "warn" | "warning" | "wrn" => Level::Warn,
            "error" | "err" | "eror" | "severe" => Level::Error,
            "fatal" | "crit" | "critical" | "panic" | "emerg" | "emergency" | "alert" | "fault" => {
                Level::Fatal
            }
            "t" if allow_letter => Level::Trace,
            "d" if allow_letter => Level::Debug,
            "i" if allow_letter => Level::Info,
            "w" if allow_letter => Level::Warn,
            "e" if allow_letter => Level::Error,
            "f" if allow_letter => Level::Fatal,
            _ => return None,
        };
        Some(level)
    }

    /// Map a numeric level: syslog severities (0-7) or bunyan/pino
    /// levels (10-60).
    pub fn from_number(n: i64) -> Option<Level> {
        Some(match n {
            10 => Level::Trace,
            20 => Level::Debug,
            30 => Level::Info,
            40 => Level::Warn,
            50 => Level::Error,
            60 => Level::Fatal,
            0..=2 => Level::Fatal,
            3 => Level::Error,
            4 => Level::Warn,
            5 => Level::Notice,
            6 => Level::Info,
            7 => Level::Debug,
            _ => return None,
        })
    }
}

/// Where a log line came from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogSource {
    /// Standard output of a process launched with `Session::launch`.
    Stdout,
    /// Standard error of a process launched with `Session::launch`.
    Stderr,
    /// A log file the process has open.
    File { path: String },
    /// The macOS unified log (`log stream --process`).
    UnifiedLog,
}

impl LogSource {
    /// Short label: `stdout`, `stderr`, `app.log`, `oslog`.
    pub fn short(&self) -> String {
        match self {
            LogSource::Stdout => "stdout".into(),
            LogSource::Stderr => "stderr".into(),
            LogSource::UnifiedLog => "oslog".into(),
            LogSource::File { path } => path.rsplit('/').next().unwrap_or(path).to_string(),
        }
    }
}

/// How a log line was understood.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineFormat {
    Json,
    Logfmt,
    /// A text line with a recognised level word (`INFO msg`, `[WARN] msg`).
    Text,
    /// A unified log entry.
    OsLog,
    /// Not understood; `message` is the raw line.
    #[default]
    Raw,
}

/// One log line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRecord {
    /// Stable within a session.
    pub id: u64,
    pub pid: u32,
    /// Time from the line itself when it has one, else when earwig read it.
    pub ts_ms: Millis,
    pub level: Level,
    pub source: LogSource,
    /// Logger, module or subsystem named by the line.
    #[serde(default)]
    pub target: Option<String>,
    pub message: String,
    /// Remaining structured fields (JSON keys, logfmt pairs).
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub format: LineFormat,
    /// The line as read, with terminal colour codes removed.
    pub raw: String,
}

impl LogRecord {
    /// The "source" column: the logger/module when the line names one,
    /// otherwise where the line came from.
    pub fn source_label(&self) -> String {
        match &self.target {
            Some(t) => t.clone(),
            None => self.source.short(),
        }
    }
}

/// HTTP/1.x request or response head decoded from a flow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpMessage {
    pub is_request: bool,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub status: Option<u16>,
    pub version: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body_len: Option<u64>,
}

/// A chunk of captured traffic. Produced only in full mode (packet
/// capture); not emitted yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub id: u64,
    /// The [`Connection`] this flow belongs to, when matched.
    #[serde(default)]
    pub connection_id: Option<u64>,
    pub ts_ms: Millis,
    pub protocol: Protocol,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub direction: Direction,
    pub bytes: u64,
    pub packets: u64,
    /// TLS ClientHello server name.
    #[serde(default)]
    pub sni: Option<String>,
    #[serde(default)]
    pub http: Option<HttpMessage>,
    /// Printable prefix of the payload.
    #[serde(default)]
    pub preview: Option<String>,
}

/// Time attributed to one function over a sampling window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionTime {
    pub module: String,
    pub function: String,
    /// Samples where this function was on top of the stack.
    pub self_samples: u64,
    /// Samples where this function was anywhere on the stack.
    pub total_samples: u64,
    pub self_us: u64,
    pub total_us: u64,
}

/// A node of a sampled call tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallNode {
    pub module: String,
    pub function: String,
    pub samples: u64,
    #[serde(default)]
    pub children: Vec<CallNode>,
}

/// The result of one sampling window. Not emitted yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSample {
    pub pid: u32,
    pub ts_ms: Millis,
    pub duration_ms: u64,
    pub interval_us: u64,
    pub sample_count: u64,
    #[serde(default)]
    pub functions: Vec<FunctionTime>,
    #[serde(default)]
    pub call_tree: Option<CallNode>,
}

/// Live heap by type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeapTypeStat {
    pub name: String,
    #[serde(default)]
    pub module: Option<String>,
    pub count: u64,
    pub bytes: u64,
}

/// One heap measurement. Not emitted yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeapSnapshot {
    pub pid: u32,
    pub ts_ms: Millis,
    #[serde(default)]
    pub physical_footprint: Option<u64>,
    #[serde(default)]
    pub malloc_bytes: Option<u64>,
    #[serde(default)]
    pub malloc_count: Option<u64>,
    #[serde(default)]
    pub by_type: Vec<HeapTypeStat>,
}

/// Current time in milliseconds since the Unix epoch.
pub fn now_ms() -> Millis {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
