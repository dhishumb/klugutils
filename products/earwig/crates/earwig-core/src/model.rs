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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listener {
    pub port: u16,
    pub pid: u32,
    pub name: String,
    pub command: String,
    /// Addresses the port is bound on (`0.0.0.0`, `::`, `127.0.0.1`, ...).
    pub addresses: Vec<IpAddr>,
    /// What app the process is (project, runtime, category), when known.
    #[serde(default)]
    pub app: Option<crate::listeners::AppInfo>,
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

/// Where a connection's hostname came from, weakest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HostSource {
    /// Reverse DNS of the remote address (often a CDN or EC2 name).
    ReverseDns,
    /// A sniffed DNS answer: the name the app (or its resolver) asked for.
    Dns,
    /// The `Host` header of a plaintext HTTP request.
    HttpHost,
    /// The TLS ClientHello server name.
    Sni,
    /// The target of a `CONNECT` (or absolute URL) the app sent to
    /// earwig's HTTPS proxy.
    Proxy,
}

impl HostSource {
    pub fn as_str(self) -> &'static str {
        match self {
            HostSource::ReverseDns => "reverse DNS",
            HostSource::Dns => "DNS answer",
            HostSource::HttpHost => "HTTP Host header",
            HostSource::Sni => "TLS SNI",
            HostSource::Proxy => "earwig proxy",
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
    /// Hostname of the remote end: TLS SNI, HTTP `Host` or a sniffed DNS
    /// answer with packet capture; reverse DNS otherwise.
    #[serde(default)]
    pub host: Option<String>,
    /// Where `host` came from.
    #[serde(default)]
    pub host_source: Option<HostSource>,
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
    /// The line is a web server's access-log entry (uvicorn, gunicorn,
    /// werkzeug, morgan, tower-http, actix, common/combined log format):
    /// the request it describes. Added within schema 1; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<AccessLog>,
}

/// One request as a web server's access log describes it (see
/// [`crate::logparse::parse_access`]). No headers or bodies: only what the
/// line says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct AccessLog {
    /// Client address as the server saw it (`127.0.0.1:53012`, or an IP).
    pub client: Option<String>,
    pub method: String,
    /// Path and query as logged.
    pub path: String,
    /// `HTTP/1.1`, when logged.
    pub version: Option<String>,
    pub status: Option<u16>,
    /// Response size in bytes, when logged.
    pub bytes: Option<u64>,
    /// Time the server took, when logged.
    pub duration_us: Option<u64>,
    /// Which format matched: `uvicorn`, `gunicorn`, `werkzeug`, `morgan`,
    /// `tower_http`, `actix`, `clf` (common/combined log format).
    pub format: String,
}

impl AccessLog {
    /// `GET /items` (method and path).
    pub fn request(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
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

/// An HTTP request or response (HTTP/1.x or one HTTP/2 stream's side),
/// decoded from captured or proxied traffic.
///
/// Credential-bearing headers (`Authorization`, `Cookie`, ...) are
/// redacted unless the session reveals secrets; see [`crate::redact`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Body length (decoded, for chunked bodies) once the body has ended.
    #[serde(default)]
    pub body_len: Option<u64>,
    /// When the head was complete.
    #[serde(default)]
    pub ts_ms: Millis,
    /// Size of the head (request/status line and headers).
    #[serde(default)]
    pub head_bytes: u64,
    #[serde(default)]
    pub chunked: bool,
    /// The start of the body (at most 16 KiB), as text; control
    /// characters are shown as `·`. An AWS event stream
    /// (`application/vnd.amazon.eventstream`) is decoded to one line per
    /// event ([`crate::body::event_stream_text`]).
    #[serde(default)]
    pub body_preview: Option<String>,
    /// The preview is not the whole body, or some of it was not captured.
    #[serde(default)]
    pub body_truncated: bool,
    /// The whole message (head and body) has been seen.
    #[serde(default)]
    pub complete: bool,
    /// HTTP/2 trailers (headers after the body; gRPC's status). HTTP/1.1
    /// chunked trailers are not decoded and stay empty.
    #[serde(default)]
    pub trailers: Vec<(String, String)>,
    /// Header fields that could not be decoded (HTTP/2 joined mid-stream:
    /// they refer to HPACK table entries earwig never saw). They are left
    /// out of `headers` rather than guessed.
    #[serde(default)]
    pub undecoded_headers: u32,
    /// Some header values (or body fields) were replaced by
    /// `[redacted ...]` placeholders.
    #[serde(default)]
    pub redacted: bool,
}

impl HttpMessage {
    /// First value of a header, case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// What a [`Flow`] row is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FlowKind {
    /// A TCP connection whose payload is not decoded.
    #[default]
    Tcp,
    /// A UDP socket's datagrams.
    Udp,
    /// One HTTP/1.x request and its response.
    Http,
    /// A TLS connection (named by its SNI; contents encrypted).
    Tls,
    /// Byte counts from socket polling, without packet capture (reduced
    /// mode; made by [`Flow::from_connection`], never emitted).
    Socket,
    /// One HTTP/2 stream: a request and its response (`stream_id` set).
    Http2,
    /// One gRPC call (an HTTP/2 stream with `content-type:
    /// application/grpc*`); `grpc` holds the call.
    Grpc,
    /// A request the app's own access log described (no packet capture):
    /// method, path, status and client only, no headers or bodies.
    /// `http` and `response` carry what the line said.
    AccessLog,
    /// A kind this version of earwig-core does not know.
    #[serde(other)]
    Unknown,
}

impl FlowKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FlowKind::Tcp => "TCP",
            FlowKind::Udp => "UDP",
            FlowKind::Http => "HTTP",
            FlowKind::Tls => "TLS",
            FlowKind::Socket => "socket",
            FlowKind::Http2 => "HTTP/2",
            FlowKind::Grpc => "gRPC",
            FlowKind::AccessLog => "log",
            FlowKind::Unknown => "?",
        }
    }

    /// An HTTP exchange of any version (HTTP/1.x, HTTP/2, gRPC), decoded
    /// or described by an access log.
    pub fn is_http(self) -> bool {
        matches!(
            self,
            FlowKind::Http | FlowKind::Http2 | FlowKind::Grpc | FlowKind::AccessLog
        )
    }
}

/// Captured traffic, one row per HTTP exchange or per (non-HTTP)
/// connection. Produced in full mode (packet capture).
///
/// Flow events are upserts by `id`: an HTTP flow is sent when its
/// request head arrives and again when the response completes; a TCP,
/// TLS or UDP flow is re-sent (at most about once a second) as its byte
/// counts grow, and a final time when the connection ends (`end_ms` set).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub id: u64,
    /// The [`Connection`] this flow belongs to, when matched.
    #[serde(default)]
    pub connection_id: Option<u64>,
    /// First packet.
    pub ts_ms: Millis,
    pub protocol: Protocol,
    /// The watched process's end.
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub direction: Direction,
    /// Payload bytes, both ways.
    pub bytes: u64,
    pub packets: u64,
    /// TLS ClientHello server name.
    #[serde(default)]
    pub sni: Option<String>,
    /// The HTTP request (for [`FlowKind::Http`]).
    #[serde(default)]
    pub http: Option<HttpMessage>,
    /// Printable prefix of the payload (undecoded TCP and UDP flows).
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub kind: FlowKind,
    /// Process that owns the socket.
    #[serde(default)]
    pub pid: Option<u32>,
    /// Remote hostname: SNI, HTTP `Host`, a sniffed DNS answer, or the
    /// connection's host.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub service: Option<Service>,
    /// Payload bytes received by the watched process.
    #[serde(default)]
    pub bytes_in: u64,
    /// Payload bytes sent by the watched process.
    #[serde(default)]
    pub bytes_out: u64,
    /// When the exchange completed or the connection ended.
    #[serde(default)]
    pub end_ms: Option<Millis>,
    /// The HTTP response (for [`FlowKind::Http`]).
    #[serde(default)]
    pub response: Option<HttpMessage>,
    /// TLS ALPN protocols the client offered (`h2`, `http/1.1`).
    #[serde(default)]
    pub alpn: Vec<String>,
    /// Why decoding stopped, when it did (bytes lost, not HTTP, ...).
    #[serde(default)]
    pub note: Option<String>,
    /// The HTTP/2 stream within the connection ([`FlowKind::Http2`] and
    /// [`FlowKind::Grpc`]).
    #[serde(default)]
    pub stream_id: Option<u32>,
    /// The gRPC call ([`FlowKind::Grpc`]).
    #[serde(default)]
    pub grpc: Option<GrpcCall>,
    /// Seen through earwig's HTTPS proxy rather than captured packets.
    /// `local` is then the app's end of its connection to the proxy and
    /// `remote` the server the proxy connected to.
    #[serde(default)]
    pub proxied: bool,
    /// HTTPS contents decrypted by earwig's proxy (the app trusted its
    /// local CA). A proxied TLS flow without it was tunnelled as is.
    #[serde(default)]
    pub decrypted: bool,
    /// Name of the process that owns the socket ([`Flow::pid`]), when
    /// known: set for flows through a standalone or shared proxy, whose
    /// clients are arbitrary programs (`curl`, `git`, ...).
    #[serde(default)]
    pub process: Option<String>,
    /// Seen through earwig's inbound tap (a local port that forwards to
    /// the app's; see [`crate::Session::start_tap`]): `remote` is the client, `local`
    /// the app's listening address.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tapped: bool,
    /// Read inside the program by earwig's interposer (programs started or
    /// restarted under earwig; see [`crate::inproc`]): the app's own
    /// connections on its real ports, no capture or proxy involved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_process: bool,
    /// The process at the other end of the call, when earwig watches it
    /// too: a call between two processes of the program is one row, seen
    /// from the server's side ([`Flow::pid`]), and this is the caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_pid: Option<u32>,
    /// Name of [`Flow::peer_pid`]'s process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_process: Option<String>,
    /// The AWS API call this flow is, when it is one: service, operation,
    /// region, resources, request id, error, throttling, retry attempt
    /// ([`crate::aws::analyze`], filled in by the session for every flow).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws: Option<Box<crate::aws::AwsCall>>,
    /// A short reading of the request body that tells apart rows with
    /// the same method and path (`POST /invocations`): a JSON-RPC
    /// method, a GraphQL operation, a top-level `action`/`type`-like key,
    /// the gRPC method, ... ([`crate::summary::body_summary`], filled in
    /// by the session for every flow; credentials are never shown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_summary: Option<String>,
    /// The table holding this flow dropped its bodies and gRPC messages
    /// to stay within its memory budget (it was among the oldest rows);
    /// the headers, sizes and summary remain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detail_dropped: bool,
    /// The OS's id of the thread that wrote this outbound call's request
    /// (earwig's interposer, macOS: `pthread_threadid_np`, the same as
    /// Python's `threading.get_native_id()`). `None` where it is not
    /// known (capture, the proxy, Linux, an inbound call).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<u64>,
    /// For a call between two watched processes (one row, the server's):
    /// the caller's thread that wrote the request ([`Flow::thread`] of the
    /// client's end, whose own row is not shown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_thread: Option<u64>,
}

impl Default for Flow {
    fn default() -> Self {
        let any = SocketAddr::from(([0, 0, 0, 0], 0));
        Flow {
            id: 0,
            connection_id: None,
            ts_ms: 0,
            protocol: Protocol::Tcp,
            local: any,
            remote: any,
            direction: Direction::Outbound,
            bytes: 0,
            packets: 0,
            sni: None,
            http: None,
            preview: None,
            kind: FlowKind::Tcp,
            pid: None,
            host: None,
            service: None,
            bytes_in: 0,
            bytes_out: 0,
            end_ms: None,
            response: None,
            alpn: Vec::new(),
            note: None,
            stream_id: None,
            grpc: None,
            proxied: false,
            decrypted: false,
            process: None,
            tapped: false,
            in_process: false,
            peer_pid: None,
            peer_process: None,
            aws: None,
            body_summary: None,
            detail_dropped: false,
            thread: None,
            peer_thread: None,
        }
    }
}

/// Wire type of a protobuf field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireType {
    Varint,
    I64,
    /// Length-delimited: a string, bytes, a nested message or a packed
    /// repeated field.
    Len,
    I32,
    #[serde(other)]
    Unknown,
}

impl WireType {
    pub fn as_str(self) -> &'static str {
        match self {
            WireType::Varint => "varint",
            WireType::I64 => "i64",
            WireType::Len => "len",
            WireType::I32 => "i32",
            WireType::Unknown => "?",
        }
    }
}

/// One field of a protobuf message decoded without its schema: the field
/// number and wire type are certain, the reading of the value is a guess
/// (see [`crate::net::protobuf`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtoField {
    pub number: u64,
    pub wire: WireType,
    /// The value as text: a number (`150`), a quoted string, `bytes[n]
    /// 0a1b…`, or `message` when `fields` holds its contents.
    pub value: String,
    /// The value parsed as a nested message.
    #[serde(default)]
    pub fields: Vec<ProtoField>,
}

/// One length-prefixed gRPC message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrpcMessage {
    /// Position within its direction, from 0.
    pub index: u64,
    /// When its last byte was seen.
    pub ts_ms: Millis,
    /// Length from the message prefix (compressed size when compressed).
    pub length: u64,
    /// The compressed flag of the prefix.
    #[serde(default)]
    pub compressed: bool,
    /// Schema-less protobuf decode (field numbers and wire types; string,
    /// number and nested-message readings are guesses). Empty when not
    /// decoded; `note` says why.
    #[serde(default)]
    pub fields: Vec<ProtoField>,
    /// Why there is no decode, or what is partial about it.
    #[serde(default)]
    pub note: Option<String>,
    /// The first bytes in hex, when the message did not decode.
    #[serde(default)]
    pub hex: Option<String>,
}

/// A gRPC call: one HTTP/2 stream with `content-type: application/grpc*`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrpcCall {
    /// `pkg.Service` from `:path`.
    pub service: String,
    pub method: String,
    /// `grpc-status` from the trailers (or a trailers-only response).
    #[serde(default)]
    pub status: Option<u32>,
    /// `grpc-message`, percent-decoded.
    #[serde(default)]
    pub message: Option<String>,
    /// `grpc-encoding` of the messages (`gzip`, ...).
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub request_count: u64,
    #[serde(default)]
    pub response_count: u64,
    /// Message bytes (lengths from the prefixes), each way.
    #[serde(default)]
    pub request_bytes: u64,
    #[serde(default)]
    pub response_bytes: u64,
    /// The first messages each way (at most
    /// [`crate::net::grpc::MAX_MESSAGES`]), decoded without a schema.
    #[serde(default)]
    pub requests: Vec<GrpcMessage>,
    #[serde(default)]
    pub responses: Vec<GrpcMessage>,
}

impl GrpcCall {
    /// `OK`, `NOT_FOUND`, ... for `status`.
    pub fn status_name(&self) -> Option<&'static str> {
        self.status.map(crate::net::grpc::status_name)
    }
}

impl Flow {
    /// Time from the first packet to the end, or to `now_ms` while open.
    pub fn duration_ms(&self, now_ms: Millis) -> u64 {
        self.end_ms.unwrap_or(now_ms).saturating_sub(self.ts_ms)
    }

    /// Host if known, else the remote IP.
    pub fn host_or_ip(&self) -> String {
        self.host
            .clone()
            .unwrap_or_else(|| self.remote.ip().to_string())
    }

    /// A row for the Traffic table from a polled connection, for reduced
    /// mode (no packet capture): byte counts only.
    pub fn from_connection(c: &Connection) -> Flow {
        let bytes_in = c.bytes_in.unwrap_or(0);
        let bytes_out = c.bytes_out.unwrap_or(0);
        Flow {
            id: c.id,
            connection_id: Some(c.id),
            ts_ms: c.first_seen_ms,
            protocol: c.protocol,
            local: c.local,
            remote: c.remote,
            direction: c.direction,
            bytes: bytes_in + bytes_out,
            packets: 0,
            sni: None,
            http: None,
            preview: None,
            kind: FlowKind::Socket,
            pid: Some(c.pid),
            host: c.host.clone(),
            service: c.service.clone(),
            bytes_in,
            bytes_out,
            end_ms: c.closed_ms,
            response: None,
            alpn: Vec::new(),
            note: None,
            ..Flow::default()
        }
    }
}

/// Where a profile, heap or allocation measurement came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileSource {
    /// macOS `/usr/bin/sample`: snapshots of every thread's stack.
    #[default]
    Sample,
    /// macOS `heap`, `vmmap`, `leaks` and `malloc_history`.
    MallocTools,
    /// Node's inspector protocol (V8 CPU profiler, JS heap usage).
    NodeInspector,
    /// earwig's Python agent in the program (Python stacks sampled with
    /// `sys._current_frames`, heap with `tracemalloc`); programs started
    /// or restarted under earwig.
    PythonAgent,
    /// A source this version of earwig-core does not know.
    #[serde(other)]
    Unknown,
}

impl ProfileSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ProfileSource::Sample => "sample",
            ProfileSource::MallocTools => "heap/vmmap/leaks",
            ProfileSource::NodeInspector => "node inspector",
            ProfileSource::PythonAgent => "python agent",
            ProfileSource::Unknown => "unknown",
        }
    }
}

/// Time attributed to one function over a sampling window.
///
/// Sampled, not traced: `self_samples` counts the stack snapshots that had
/// this function on top, `total_samples` those that had it anywhere on the
/// stack (recursion counted once). The `_us` times are estimates, samples
/// times the sampling interval; functions shorter than the interval can
/// be missed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionTime {
    /// Binary image the code is in (`myapp`, `libsystem_kernel.dylib`), or
    /// the script for interpreted code.
    pub module: String,
    /// Demangled function name (`myapp::db::query`, `malloc`). `???`
    /// with an offset when the image has no symbols.
    pub function: String,
    /// Samples where this function was on top of the stack.
    pub self_samples: u64,
    /// Samples where this function was anywhere on the stack.
    pub total_samples: u64,
    pub self_us: u64,
    pub total_us: u64,
    /// The language-level module path from the symbol (`myapp::db` for
    /// Rust, the namespace or class for C++), when it has one.
    #[serde(default)]
    pub namespace: Option<String>,
    /// `file:line` of the most sampled line, when debug info has it.
    #[serde(default)]
    pub source: Option<String>,
    /// Samples in the whole window (all threads): the denominator for
    /// percentages.
    #[serde(default)]
    pub sample_count: u64,
    /// The thread was blocked in the kernel here (sleep, wait, accept,
    /// read...) rather than running.
    #[serde(default)]
    pub waiting: bool,
    /// The image had no symbol for this address.
    #[serde(default)]
    pub missing_symbols: bool,
    /// Whose code this is, when the profiler knows (Python): the app's
    /// own, a library, the standard library or the runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CodeOrigin>,
}

/// Whose code a function is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeOrigin {
    /// The app's own code (its project's files).
    App,
    /// An installed package (`site-packages`).
    Library,
    /// The language's standard library.
    Stdlib,
    /// The interpreter or generated code (`<frozen ...>`, `<string>`).
    Runtime,
    #[serde(other)]
    Unknown,
}

impl CodeOrigin {
    pub fn label(self) -> &'static str {
        match self {
            CodeOrigin::App => "your code",
            CodeOrigin::Library => "library",
            CodeOrigin::Stdlib => "stdlib",
            CodeOrigin::Runtime => "runtime",
            CodeOrigin::Unknown => "unknown",
        }
    }

    /// From the agent's word for it.
    pub fn parse(s: &str) -> CodeOrigin {
        match s {
            "app" => CodeOrigin::App,
            "library" => CodeOrigin::Library,
            "stdlib" => CodeOrigin::Stdlib,
            "runtime" => CodeOrigin::Runtime,
            _ => CodeOrigin::Unknown,
        }
    }
}

impl FunctionTime {
    /// Self time as a percentage of all samples.
    pub fn self_pct(&self) -> f64 {
        pct(self.self_samples, self.sample_count)
    }

    /// Total time as a percentage of all samples.
    pub fn total_pct(&self) -> f64 {
        pct(self.total_samples, self.sample_count)
    }
}

/// `part` as a percentage of `whole` (0 when `whole` is 0).
pub fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

/// What a [`ModuleTime`] groups by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleKind {
    /// A binary image: the executable or a library.
    #[default]
    Image,
    /// A module path from symbols (`myapp::db`), or the image when a
    /// symbol has no path.
    Namespace,
    #[serde(other)]
    Unknown,
}

/// Sampled time rolled up per module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleTime {
    pub name: String,
    #[serde(default)]
    pub kind: ModuleKind,
    /// Samples with this module's code on top of the stack.
    pub self_samples: u64,
    /// Samples with this module anywhere on the stack.
    pub total_samples: u64,
    pub self_us: u64,
    pub total_us: u64,
    /// Distinct functions sampled in it.
    #[serde(default)]
    pub functions: u64,
    #[serde(default)]
    pub sample_count: u64,
}

impl ModuleTime {
    pub fn self_pct(&self) -> f64 {
        pct(self.self_samples, self.sample_count)
    }

    pub fn total_pct(&self) -> f64 {
        pct(self.total_samples, self.sample_count)
    }
}

/// A node of a sampled call tree. The root is synthetic ("all threads"),
/// its children are threads (`thread: true`), and below them are frames,
/// callers above callees. Same-function siblings are merged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallNode {
    pub module: String,
    pub function: String,
    /// Samples with this frame on the stack at this position.
    pub samples: u64,
    #[serde(default)]
    pub children: Vec<CallNode>,
    /// Samples with this frame on top (`samples` minus the children's,
    /// before small children were pruned).
    #[serde(default)]
    pub self_samples: u64,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// A thread root rather than a frame.
    #[serde(default)]
    pub thread: bool,
    #[serde(default)]
    pub waiting: bool,
    #[serde(default)]
    pub missing_symbols: bool,
    /// Whose code this is, when known (see [`FunctionTime::origin`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CodeOrigin>,
}

impl CallNode {
    /// A frame or thread node with no children.
    pub fn leaf(module: &str, function: &str, samples: u64) -> CallNode {
        CallNode {
            module: module.to_string(),
            function: function.to_string(),
            samples,
            children: Vec::new(),
            self_samples: samples,
            namespace: None,
            source: None,
            thread: false,
            waiting: false,
            missing_symbols: false,
            origin: None,
        }
    }

    /// Number of nodes in this subtree.
    pub fn node_count(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(CallNode::node_count)
            .sum::<usize>()
    }
}

/// One sampling window: per-function and per-module time, the call tree.
///
/// These are statistics from stack snapshots taken every `interval_us`,
/// not a trace: times are `samples × interval_us` estimates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSample {
    pub pid: u32,
    pub ts_ms: Millis,
    /// Length of the window.
    pub duration_ms: u64,
    /// Time between samples (requested, or measured for Node).
    pub interval_us: u64,
    /// Samples over all threads (each thread is sampled each interval).
    pub sample_count: u64,
    /// Every sampled function, most self time first.
    #[serde(default)]
    pub functions: Vec<FunctionTime>,
    #[serde(default)]
    pub call_tree: Option<CallNode>,
    /// Stable within a session; upsert by it.
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub source: ProfileSource,
    /// Process name.
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default)]
    pub threads: u32,
    /// Samples where the thread was blocked in the kernel rather than
    /// running (see [`FunctionTime::waiting`]).
    #[serde(default)]
    pub waiting_samples: u64,
    /// Samples whose top frame had no symbol.
    #[serde(default)]
    pub missing_symbol_samples: u64,
    /// Time per module path (`myapp::db`), most self time first.
    #[serde(default)]
    pub modules: Vec<ModuleTime>,
    /// Time per binary image, most self time first.
    #[serde(default)]
    pub images: Vec<ModuleTime>,
    /// Problems with the result: missing symbols, the process ended
    /// early, an adapter that could not be used.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// The window ended early (the process exited).
    #[serde(default)]
    pub partial: bool,
    /// Each sample with its time, one timeline per process, when the
    /// profiler gives times (earwig's Python agent, Node's inspector):
    /// what lets one call's stretch be cut out of the window
    /// ([`crate::profile::timeline`]). Empty for `sample`, whose reports
    /// have totals only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timelines: Vec<SampleTimeline>,
    /// The timelines were let go to keep memory bounded (an old window of
    /// a busy session, or one unused for a day); the totals remain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timelines_shed: bool,
    /// Why a window whose profiler times its samples has no timeline: the
    /// Node inspector's clock could not be matched to earwig's for it
    /// ([`crate::profile::node::match_clock`]). In plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untimed_reason: Option<String>,
}

impl ProfileSample {
    /// A window with nothing in it yet.
    pub fn empty(pid: u32, ts_ms: Millis, source: ProfileSource) -> ProfileSample {
        ProfileSample {
            pid,
            ts_ms,
            duration_ms: 0,
            interval_us: 0,
            sample_count: 0,
            functions: Vec::new(),
            call_tree: None,
            id: 0,
            source,
            process: None,
            threads: 0,
            waiting_samples: 0,
            missing_symbol_samples: 0,
            modules: Vec::new(),
            images: Vec::new(),
            warnings: Vec::new(),
            partial: false,
            timelines: Vec::new(),
            timelines_shed: false,
            untimed_reason: None,
        }
    }

    /// Samples where a thread was running.
    pub fn busy_samples(&self) -> u64 {
        self.sample_count.saturating_sub(self.waiting_samples)
    }

    /// Roughly the bytes the timelines hold.
    pub fn timeline_bytes(&self) -> usize {
        self.timelines.iter().map(SampleTimeline::heap_bytes).sum()
    }

    /// Let go of the timelines (the totals stay). Returns false when
    /// there were none.
    pub fn shed_timelines(&mut self) -> bool {
        if self.timelines.is_empty() {
            return false;
        }
        self.timelines = Vec::new();
        self.timelines_shed = true;
        true
    }
}

/// One process's samples in a window, each with its time: the frames,
/// the distinct stacks, and for every sample when it was taken and which
/// stack it saw. Only code locations (function, module, `file:line`):
/// never an argument or a variable's value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct SampleTimeline {
    pub pid: u32,
    /// `python3.13 (pid 4242)`.
    pub process: String,
    pub source: ProfileSource,
    /// Wall-clock time of offset 0, microseconds since the epoch.
    pub start_us: u64,
    /// How far the sample times may be off earwig's clock, either way:
    /// 0 when the profiler read the wall clock itself (earwig's agent);
    /// for Node's inspector, what matching its clock to earwig's left
    /// open ([`crate::profile::node::match_clock`]).
    pub clock_error_us: u64,
    /// How long sampling ran (microseconds from `start_us`).
    pub span_us: u64,
    /// Time between samples of one thread.
    pub interval_us: u64,
    pub frames: Vec<TimedFrame>,
    pub stacks: Vec<TimedStack>,
    /// Sample `i` was taken at `start_us + at_us[i]`...
    pub at_us: Vec<u32>,
    /// ...and saw stack `stack[i]` (an index into `stacks`).
    pub stack: Vec<u32>,
    /// The profiler stopped recording times part way through the window
    /// (its bound); later samples are in the totals only.
    pub cut: bool,
    /// Per sample (parallel to `at_us`), the depth of the outermost frame
    /// that was not on that thread's stack at its sample before, the
    /// same frame object (earwig's Python agent since 0.9.2; `u16::MAX`:
    /// the thread's first sample in the window). Tells a new call of a
    /// function from the same call still running. Empty when the
    /// profiler cannot tell (Node's inspector, older agents).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fresh: Vec<u16>,
    /// Garbage collections the profiler saw during the window (earwig's
    /// Python agent, from `gc.callbacks`), oldest first, at most
    /// [`crate::profile::timeline::MAX_GC_EVENTS`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gc: Vec<GcEvent>,
    /// Locals the user named (`profile_step_labels`), read by earwig's
    /// Python agent when a function was newly called: which sample, the
    /// frame's depth in its stack, and `name=value`. At most
    /// [`crate::profile::timeline::MAX_STEP_LABELS`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<StepLabel>,
    /// The OS's id of each thread the window saw (its name as in
    /// `stacks`): what the interposer reports with an outbound call
    /// ([`Flow::thread`]). earwig's Python agent since 0.11.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<(String, u64)>,
    /// Calls of the user's step functions timed exactly, at their start
    /// and end (earwig's Python agent on Python 3.12+, with
    /// `profile_step_labels` or `profile_step_functions` set): those that
    /// ended since the window before, so one can start before this
    /// window. At most [`crate::profile::timeline::MAX_EXACT_CALLS`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<ExactCall>,
    /// Whether step calls were timed exactly in this window, and if not
    /// why (`None`: not asked, no step labels).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact: Option<ExactState>,
}

/// One call of a step function, timed at its start and end
/// ([`SampleTimeline::calls`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ExactCall {
    /// Per process, in the order the calls began.
    pub seq: u64,
    /// The timed call it ran inside (its `seq`), 0 for none.
    pub parent: u64,
    /// Start and end, microseconds since the epoch.
    pub start_us: u64,
    pub end_us: u64,
    /// The thread, named as in the timeline's stacks, and the OS's id of
    /// it (0: unknown).
    pub thread: String,
    pub native: u64,
    /// `node_id=agentExecutor_react0001`; empty for a step function named
    /// up front whose call had no label.
    pub label: String,
    /// `call_node.<locals>.run`, its module and `file:line`.
    pub function: String,
    pub module: String,
    pub source: String,
    pub origin: Option<CodeOrigin>,
    /// The exception it raised (`ValueError`), `None` when it returned.
    pub raised: Option<String>,
}

impl ExactCall {
    /// Roughly the bytes held.
    pub fn heap_bytes(&self) -> usize {
        std::mem::size_of::<ExactCall>()
            + self.thread.len()
            + self.label.len()
            + self.function.len()
            + self.module.len()
            + self.source.len()
            + crate::table::opt_len(&self.raised)
    }

    pub fn us(&self) -> u64 {
        self.end_us.saturating_sub(self.start_us)
    }

    /// What names it: the label's value (`agentExecutor_react0001`), else
    /// the function.
    pub fn name(&self) -> &str {
        match self.label.split_once('=') {
            Some((_, v)) if !self.label.contains(", ") => v,
            _ if !self.label.is_empty() => &self.label,
            _ => &self.function,
        }
    }
}

/// Exact timing in a window ([`SampleTimeline::exact`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ExactState {
    /// Step calls were timed exactly.
    pub on: bool,
    /// Functions timed.
    pub functions: u32,
    /// Calls not kept (a bound).
    pub lost: u64,
    /// Functions are found from samples (only step labels set): a
    /// function's calls before it was first seen are not timed exactly.
    pub first_seen: bool,
    /// Why not (`Python 3.11 has no sys.monitoring ...`).
    pub why: Option<String>,
}

/// A named local of a newly called frame ([`SampleTimeline::labels`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct StepLabel {
    /// The sample (an index into `at_us`).
    pub sample: u32,
    /// The frame's depth in that sample's stack (0: the outermost).
    pub depth: u16,
    /// `node_id=agentExecutor_react0001` (a value cut at 80 characters).
    pub text: String,
}

/// One garbage collection in a [`SampleTimeline`]'s window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct GcEvent {
    /// Its start and end, microseconds from the timeline's `start_us`.
    pub at_us: u32,
    pub end_us: u32,
    /// The generation collected (Python: 0, 1 or 2).
    pub generation: u8,
    /// Objects it freed.
    pub collected: u32,
}

impl SampleTimeline {
    /// Roughly the bytes held.
    pub fn heap_bytes(&self) -> usize {
        let frames: usize = self
            .frames
            .iter()
            .map(|f| {
                f.function.len()
                    + f.module.len()
                    + crate::table::opt_len(&f.namespace)
                    + crate::table::opt_len(&f.source)
                    + std::mem::size_of::<TimedFrame>()
            })
            .sum();
        let stacks: usize = self
            .stacks
            .iter()
            .map(|s| s.thread.len() + s.frames.len() * 4 + std::mem::size_of::<TimedStack>())
            .sum();
        self.process.len()
            + frames
            + stacks
            + (self.at_us.len() + self.stack.len()) * 4
            + self.fresh.len() * 2
            + self.gc.len() * std::mem::size_of::<GcEvent>()
            + self
                .labels
                .iter()
                .map(|l| l.text.len() + std::mem::size_of::<StepLabel>())
                .sum::<usize>()
            + self
                .threads
                .iter()
                .map(|(n, _)| n.len() + 32)
                .sum::<usize>()
            + self.calls.iter().map(ExactCall::heap_bytes).sum::<usize>()
    }

    /// Samples kept with their time.
    pub fn len(&self) -> usize {
        self.at_us.len().min(self.stack.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A frame of a [`SampleTimeline`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct TimedFrame {
    pub function: String,
    pub module: String,
    pub namespace: Option<String>,
    pub source: Option<String>,
    pub origin: Option<CodeOrigin>,
    /// A stack ending here means the thread was waiting.
    pub waiting: bool,
}

/// A distinct stack of a [`SampleTimeline`]: its thread and its frames,
/// outermost first (indices into `frames`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct TimedStack {
    pub thread: String,
    pub frames: Vec<u32>,
}

/// Live heap by type (`heap`'s class names; without MallocStackLogging
/// most Rust and C allocations are one `non-object` row).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeapTypeStat {
    pub name: String,
    /// Binary that defines the type.
    #[serde(default)]
    pub module: Option<String>,
    pub count: u64,
    pub bytes: u64,
    /// `C`, `ObjC`, `C++`, `Swift`, ... as `heap` reports it.
    #[serde(default)]
    pub kind: Option<String>,
}

/// Live allocations of one malloc size class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeClass {
    pub size: u64,
    pub count: u64,
}

/// One malloc zone, from `vmmap --summary`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MallocZone {
    pub name: String,
    pub virtual_bytes: u64,
    pub resident_bytes: u64,
    pub dirty_bytes: u64,
    pub allocations: u64,
    pub allocated_bytes: u64,
    /// Fragmentation, percent.
    #[serde(default)]
    pub frag_percent: u32,
}

/// One kind of virtual memory region, from `vmmap --summary`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmRegion {
    pub name: String,
    pub virtual_bytes: u64,
    pub resident_bytes: u64,
    pub dirty_bytes: u64,
    pub regions: u64,
}

/// The JavaScript heap of a Node process (inspector `Runtime.getHeapUsage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsHeap {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

/// One heap measurement; a series of them charts growth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeapSnapshot {
    pub pid: u32,
    pub ts_ms: Millis,
    /// Memory the OS charges to the process (dirty + compressed +
    /// swapped), as Activity Monitor shows it.
    #[serde(default)]
    pub physical_footprint: Option<u64>,
    /// Bytes in live malloc blocks.
    #[serde(default)]
    pub malloc_bytes: Option<u64>,
    /// Live malloc blocks.
    #[serde(default)]
    pub malloc_count: Option<u64>,
    /// Live heap by type, most bytes first.
    #[serde(default)]
    pub by_type: Vec<HeapTypeStat>,
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub source: ProfileSource,
    #[serde(default)]
    pub footprint_peak: Option<u64>,
    /// Live blocks per malloc size class, largest size first.
    #[serde(default)]
    pub size_classes: Vec<SizeClass>,
    #[serde(default)]
    pub zones: Vec<MallocZone>,
    #[serde(default)]
    pub regions: Vec<VmRegion>,
    /// Node only.
    #[serde(default)]
    pub js_heap: Option<JsHeap>,
    /// Python only (earwig's agent, `tracemalloc`): memory the program's
    /// Python code allocated since tracing started, by allocating line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python: Option<PyHeap>,
    /// What the tools said about the result (no stack logs, ...).
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Heap snapshots that keep their breakdown (types, size classes,
/// regions, Python sites): the newest this many, plus the first (the
/// baseline). Older ones keep their totals, which is all the growth
/// chart reads.
pub const HEAP_DETAIL_KEPT: usize = 20;

impl HeapSnapshot {
    /// Drop the breakdown, keeping the totals. Returns false when there
    /// was none.
    pub fn shed_detail(&mut self) -> bool {
        let had = !self.by_type.is_empty()
            || !self.size_classes.is_empty()
            || !self.zones.is_empty()
            || !self.regions.is_empty()
            || self.python.as_ref().is_some_and(|p| !p.sites.is_empty());
        self.by_type = Vec::new();
        self.size_classes = Vec::new();
        self.zones = Vec::new();
        self.regions = Vec::new();
        if let Some(p) = &mut self.python {
            p.sites = Vec::new();
        }
        had
    }
}

/// Keep the breakdown of the first snapshot and of the newest
/// [`HEAP_DETAIL_KEPT`] (`snaps` oldest first, one just added). Returns
/// true when a breakdown was dropped.
pub fn shed_old_heap_detail(snaps: &mut [HeapSnapshot]) -> bool {
    let n = snaps.len();
    if n <= HEAP_DETAIL_KEPT + 1 {
        return false;
    }
    snaps[n - HEAP_DETAIL_KEPT - 1].shed_detail()
}

/// Python memory from `tracemalloc` (earwig's agent): what Python code
/// allocated and still holds, by the line that allocated it. Tracing
/// starts on the first heap request, so allocations from before then are
/// not counted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct PyHeap {
    pub pid: u32,
    /// When tracing started.
    pub since_ms: Option<Millis>,
    /// Tracing started with this snapshot (sites cover only a moment).
    pub started_now: bool,
    /// Bytes in live traced blocks.
    pub traced_bytes: u64,
    /// Most bytes traced at once since tracing started.
    pub peak_bytes: u64,
    pub traced_count: u64,
    /// Memory tracemalloc itself uses.
    pub overhead_bytes: u64,
    /// Most bytes first.
    pub sites: Vec<PyAllocSite>,
}

/// One allocating line of Python code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct PyAllocSite {
    /// The function around the line (`Cache.put`, `<module>`).
    pub function: String,
    /// Dotted module (`app.services.item_store`).
    pub module: String,
    /// Path relative to the project, `site-packages` or the stdlib.
    pub file: String,
    pub line: u32,
    pub origin: Option<CodeOrigin>,
    pub bytes: u64,
    pub count: u64,
    /// Change since the previous snapshot (absent on the first).
    pub bytes_diff: Option<i64>,
    pub count_diff: Option<i64>,
    /// The largest allocation path to this line, outermost caller first.
    pub stack: Vec<Frame>,
}

impl PyAllocSite {
    /// `file:line`.
    pub fn source(&self) -> String {
        format!("{}:{}", self.file, self.line)
    }
}

/// One stack frame, for allocation and leak stacks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub function: String,
    pub module: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub missing_symbols: bool,
}

/// Leaked blocks of one type and size, from `leaks`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeakGroup {
    /// Type `leaks` names (`malloc`, `malloc in myapp::f`, a class).
    pub name: String,
    /// Block size.
    pub size: u64,
    pub count: u64,
    pub bytes: u64,
    /// Where the blocks were allocated, outermost caller first (needs
    /// MallocStackLogging).
    #[serde(default)]
    pub stack: Vec<Frame>,
}

/// The result of one `leaks` run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeakReport {
    #[serde(default)]
    pub id: u64,
    pub pid: u32,
    pub ts_ms: Millis,
    pub leak_count: u64,
    pub leaked_bytes: u64,
    #[serde(default)]
    pub malloc_count: Option<u64>,
    #[serde(default)]
    pub malloc_bytes: Option<u64>,
    /// Most bytes first.
    #[serde(default)]
    pub groups: Vec<LeakGroup>,
    /// Allocation stacks were available (MallocStackLogging).
    #[serde(default)]
    pub has_stacks: bool,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Live allocations attributed to the code that made them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllocSite {
    /// The first frame above the allocator (`myapp::cache::insert`),
    /// skipping malloc and Rust's `alloc`/`core` internals.
    pub function: String,
    pub module: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Live blocks allocated here.
    pub count: u64,
    pub bytes: u64,
    /// The heaviest path to this site, outermost caller first.
    #[serde(default)]
    pub stack: Vec<Frame>,
}

/// Allocation call sites of live memory (`malloc_history -callTree`,
/// needs MallocStackLogging in the target).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllocSites {
    #[serde(default)]
    pub id: u64,
    pub pid: u32,
    pub ts_ms: Millis,
    #[serde(default)]
    pub source: ProfileSource,
    pub total_count: u64,
    pub total_bytes: u64,
    /// Most bytes first.
    pub sites: Vec<AllocSite>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Current time in milliseconds since the Unix epoch.
pub fn now_ms() -> Millis {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
