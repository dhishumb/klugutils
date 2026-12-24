//! What the details panes show for one Traffic row, laid out as the
//! browser's developer tools lay out a request: Headers (General, the
//! response's headers, the request's), Payload (query string and request
//! body), Preview (the response rendered), Response (its text as kept)
//! and Timing (the times earwig really has). Profile, the sixth pane, is
//! built from the session's profiles, not the row ([`super::profile`]).
//!
//! Built for the open row only ([`Built::new`]) and dropped when it
//! closes. Every body is cut to [`SHOW_MAX`] first and a JSON tree holds
//! at most [`json::MAX_NODES`] values, so what one row builds stays under
//! about 2 MB whatever was captured. Nothing here un-redacts: every
//! value comes from the row as earwig decoded it, so a credential that
//! shows as `[redacted, N chars]` in the row does so in every pane.
//!
//! A part earwig does not have says why, in plain words (the constants
//! below), never as an empty pane.

use std::hash::{Hash, Hasher};

use earwig_core::body::EVENT_STREAM;
use earwig_core::net::protobuf;
use earwig_core::table::{clock, human_bytes, human_duration};
use earwig_core::{Direction, Flow, FlowKind, GrpcCall, GrpcMessage, HttpMessage};

use super::json::{self, Tree};

/// The most of one body the panes work on (text as earwig kept it: its
/// capture keeps 16 KB of a body, which can read as up to three times
/// that once its bytes are text).
pub const SHOW_MAX: usize = 64 * 1024;

/// The panes, in the order developer tools show them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DetailTab {
    #[default]
    Headers,
    Payload,
    Preview,
    Response,
    Timing,
    /// Where the app's processes spent the call's time ([`super::profile`]).
    Profile,
}

impl DetailTab {
    pub const ALL: [DetailTab; 6] = [
        DetailTab::Headers,
        DetailTab::Payload,
        DetailTab::Preview,
        DetailTab::Response,
        DetailTab::Timing,
        DetailTab::Profile,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DetailTab::Headers => "Headers",
            DetailTab::Payload => "Payload",
            DetailTab::Preview => "Preview",
            DetailTab::Response => "Response",
            DetailTab::Timing => "Timing",
            DetailTab::Profile => "This call",
        }
    }

    /// The pane to the right (`l`), round to the first.
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// The pane to the left (`h`), round to the last.
    pub fn prev(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

// ------------------------------------------------------------ the wording

/// The table dropped the row's bodies (`Flow::detail_dropped`).
pub const DROPPED: &str = "earwig let go of this body to keep its memory bounded: this is one of \
     the oldest rows of a busy session (its headers and sizes remain).";
/// A TLS connection earwig could not read.
pub const ENCRYPTED: &str = "Encrypted: earwig sees this TLS connection's server name and sizes, \
     not its requests. To read them, restart the program under earwig with HTTPS decryption \
     (:restart decrypt).";
/// A TLS connection the proxy passed through as it was.
pub const TUNNELLED: &str = "Passed through earwig's HTTPS proxy without decrypting it (the \
     program did not trust earwig's certificate, or the host is one the proxy does not \
     decrypt), so its requests are not readable.";
/// A row from the app's access log.
pub const ACCESS_LOG: &str = "From the app's access log, which gives the method, path, status and \
     client only: no headers and no bodies. Restart the program under earwig (:restart) to see \
     whole requests.";
/// A polled socket (reduced mode).
pub const POLLED: &str = "Socket polling sees addresses and byte counts only, not requests. \
     Packet capture, or restarting the program under earwig (:restart), shows them.";
/// Capture began after the request.
pub const REQUEST_NOT_CAPTURED: &str =
    "The request was not captured: earwig began watching after it was sent.";
pub const NO_REQUEST_BODY: &str = "No request body.";
pub const NO_RESPONSE_BODY: &str = "No response body.";
pub const NO_RESPONSE_YET: &str = "No response yet.";
pub const NO_QUERY: &str = "No query string.";
/// Values redacted by earwig.
pub const REDACTED: &str = "Credentials show as [redacted, N chars]. To see them, untick Settings > \
     Secrets in traffic > Redacted; sessions opened after that keep them.";
pub const HTML_AS_TEXT: &str =
    "HTML, shown as text: earwig never runs it or loads what it links to.";
pub const JSON_ENDS_EARLY: &str = "The body was cut at earwig's capture size, so this tree ends \
     where earwig's copy ends.";
pub const GRPC_SCHEMALESS: &str = "Decoded without the .proto: field numbers and wire types are \
     certain; names are not known and the readings of values are guesses.";
/// Timing: what the numbers are.
pub const TIMING_WHAT: &str = "Times are when earwig saw the bytes, to the millisecond. Looking \
     up the name and connecting happen before a request's first byte, so they are not here.";
pub const TLS_NOT_TIMED: &str = "earwig does not time the TLS handshake.";

/// The body is `total` (or not known) and earwig kept `kept` of it.
fn cut_note(total: Option<u64>, kept: usize) -> String {
    match total {
        Some(t) if t > kept as u64 => format!(
            "The body is {}; earwig kept its first {} (bodies are kept up to 16 KB).",
            human_bytes(t),
            human_bytes(kept as u64)
        ),
        _ => format!(
            "earwig kept the first {} of this body (bodies are kept up to 16 KB); the rest was \
             not captured.",
            human_bytes(kept as u64)
        ),
    }
}

/// The pane shows the start of what earwig kept.
fn pane_cut_note(kept: usize) -> String {
    format!(
        "Showing the first {} of the {} earwig kept.",
        human_bytes(SHOW_MAX as u64),
        human_bytes(kept as u64)
    )
}

// ------------------------------------------------------------- the model

/// A table of names and values (headers, query string, form fields).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<(String, String)>,
    /// Lines under the title (why the rows are missing or partial).
    pub notes: Vec<String>,
}

/// A body as a pane shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// Nothing to show; the notes say why.
    Missing,
    Text(String),
    /// JSON: a tree, and the text as sent (`view source`).
    Json {
        tree: Tree,
        source: String,
    },
    /// Form fields: a table, and the text as sent.
    Form {
        rows: Vec<(String, String)>,
        source: String,
    },
}

/// A body and the lines above it (its size, cut, redacted, why missing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyPart {
    pub title: String,
    pub notes: Vec<String>,
    pub body: Body,
}

impl BodyPart {
    fn missing(title: &str, why: impl Into<String>) -> Self {
        BodyPart {
            title: title.into(),
            notes: vec![why.into()],
            body: Body::Missing,
        }
    }
}

/// One row's panes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Built {
    /// The row (`Flow::id`) and what it held when built.
    pub id: u64,
    pub stamp: u64,
    /// Lines over every pane: what kind of row this is when it is not a
    /// whole HTTP exchange (encrypted, from a log, polled).
    pub notes: Vec<String>,
    pub general: Vec<(String, String)>,
    pub response_headers: Section,
    pub response_trailers: Section,
    pub request_headers: Section,
    /// The AWS call this is, as text.
    pub aws: Option<String>,
    pub query: Section,
    /// The query string as sent (`view source`).
    pub query_source: String,
    pub request_body: BodyPart,
    pub preview: BodyPart,
    pub response: BodyPart,
    pub timing: Vec<(String, String, String)>,
    pub timing_notes: Vec<String>,
}

/// What changes in a row as it is updated (the response arrives, the
/// bodies are dropped): the panes are rebuilt when it does.
pub fn stamp(f: &Flow) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f.id.hash(&mut h);
    f.end_ms.hash(&mut h);
    f.detail_dropped.hash(&mut h);
    f.note.hash(&mut h);
    f.host.hash(&mut h);
    f.bytes.hash(&mut h);
    for m in [&f.http, &f.response].into_iter().flatten() {
        m.status.hash(&mut h);
        m.body_len.hash(&mut h);
        m.complete.hash(&mut h);
        m.headers.len().hash(&mut h);
        m.trailers.len().hash(&mut h);
        m.body_preview.as_ref().map(String::len).hash(&mut h);
    }
    if let Some(g) = &f.grpc {
        g.status.hash(&mut h);
        g.requests.len().hash(&mut h);
        g.responses.len().hash(&mut h);
    }
    f.preview.as_ref().map(String::len).hash(&mut h);
    h.finish()
}

/// `200 OK`: the code and its standard reason.
pub fn status_text(code: u16) -> String {
    let reason = match code {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        425 => "Too Early",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    };
    if reason.is_empty() {
        code.to_string()
    } else {
        format!("{code} {reason}")
    }
}

/// Where earwig saw the row.
fn seen_by(f: &Flow) -> &'static str {
    if f.kind == FlowKind::AccessLog {
        "the app's access log"
    } else if f.kind == FlowKind::Socket {
        "socket polling (byte counts only)"
    } else if f.in_process {
        "inside the program (earwig started it)"
    } else if f.tapped {
        "earwig's inbound tap"
    } else if f.proxied && f.decrypted {
        "earwig's HTTPS proxy (decrypted)"
    } else if f.proxied {
        "earwig's HTTPS proxy (not decrypted)"
    } else {
        "packet capture"
    }
}

/// The first `SHOW_MAX` bytes of `s`, cut at a character.
fn clip(s: &str) -> (&str, bool) {
    if s.len() <= SHOW_MAX {
        return (s, false);
    }
    let mut at = SHOW_MAX;
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    (&s[..at], true)
}

/// `%41b+c` as `Ab c` (`+` is a space in a query string and a form).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => match s.get(i + 1..i + 3).map(|h| u8::from_str_radix(h, 16)) {
                Some(Ok(v)) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a=1&b=two` as name and value pairs, decoded.
pub fn form_fields(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(p), String::new()),
        })
        .collect()
}

fn headers(
    title: &str,
    m: Option<&HttpMessage>,
    pairs: impl Fn(&HttpMessage) -> &Vec<(String, String)>,
) -> Section {
    let Some(m) = m else {
        return Section {
            title: title.into(),
            ..Default::default()
        };
    };
    let rows: Vec<(String, String)> = pairs(m).clone();
    let mut notes = Vec::new();
    if m.undecoded_headers > 0 && title.contains("Headers") {
        notes.push(format!(
            "{} header field{} could not be decoded: earwig joined this HTTP/2 connection after \
             it started.",
            m.undecoded_headers,
            if m.undecoded_headers == 1 { "" } else { "s" }
        ));
    }
    Section {
        title: format!("{title} ({})", rows.len()),
        rows,
        notes,
    }
}

fn content_type(m: &HttpMessage) -> String {
    m.header("content-type")
        .map(|c| {
            c.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}

fn is_binary_type(ct: &str) -> bool {
    ct.starts_with("audio/")
        || ct.starts_with("video/")
        || ct.starts_with("font/")
        || matches!(
            ct,
            "application/octet-stream"
                | "application/pdf"
                | "application/zip"
                | "application/gzip"
                | "application/x-protobuf"
                | "application/protobuf"
                | "application/wasm"
        )
}

/// Why a message's body cannot be shown, or `None` when there is one.
fn body_missing(f: &Flow, m: &HttpMessage, none: &str) -> Option<String> {
    let has_text = m.body_preview.as_deref().is_some_and(|p| !p.is_empty());
    if has_text {
        return None;
    }
    if f.detail_dropped && m.body_len.is_some_and(|n| n > 0) {
        return Some(DROPPED.into());
    }
    match m.body_len {
        Some(0) => Some(none.into()),
        Some(n) => Some(format!(
            "The body was {}, but earwig kept none of it.",
            human_bytes(n)
        )),
        None if !m.complete && f.end_ms.is_none() => Some("The body is still arriving.".into()),
        None if !m.complete => Some(format!("{none} (the message did not finish).")),
        None => Some(none.into()),
    }
}

/// A message's body as the Payload or Preview pane reads it.
fn read_body(f: &Flow, m: &HttpMessage, title: &str, none: &str, render: bool) -> BodyPart {
    if let Some(why) = body_missing(f, m, none) {
        return BodyPart::missing(title, why);
    }
    let text = m.body_preview.as_deref().unwrap_or("");
    let mut notes = Vec::new();
    let ct = content_type(m);
    let size = m
        .body_len
        .map(human_bytes)
        .unwrap_or_else(|| "size not known".into());
    if render && ct.starts_with("image/") {
        notes.push(format!(
            "An image ({ct}, {size}). earwig keeps the start of a body as text, not its bytes, \
             so it cannot draw it here."
        ));
        return BodyPart {
            title: title.into(),
            notes,
            body: Body::Missing,
        };
    }
    if render && is_binary_type(&ct) {
        notes.push(format!(
            "Binary content ({ct}, {size}): nothing to preview. Response shows the bytes earwig \
             kept, as text (control characters as ·)."
        ));
        return BodyPart {
            title: title.into(),
            notes,
            body: Body::Missing,
        };
    }
    if m.body_truncated {
        notes.push(cut_note(m.body_len, text.len()));
    }
    let (shown, pane_cut) = clip(text);
    if pane_cut {
        notes.push(pane_cut_note(text.len()));
    }
    if m.redacted {
        notes.push(REDACTED.into());
    }
    let body = if ct == "application/x-www-form-urlencoded" {
        Body::Form {
            rows: form_fields(shown.trim()),
            source: shown.to_string(),
        }
    } else if let Some(tree) =
        (ct.contains("json") || ct.is_empty() || ct.starts_with("text/plain"))
            .then(|| json::parse(shown))
            .flatten()
    {
        if tree.ended_early {
            notes.push(JSON_ENDS_EARLY.into());
        }
        Body::Json {
            tree,
            source: shown.to_string(),
        }
    } else {
        if render && ct.contains("html") {
            notes.push(HTML_AS_TEXT.into());
        }
        if render && ct == EVENT_STREAM {
            notes.push("An AWS event stream: one line per event.".into());
        }
        Body::Text(shown.to_string())
    };
    BodyPart {
        title: title.into(),
        notes,
        body,
    }
}

fn grpc_messages(dir: &str, msgs: &[GrpcMessage]) -> String {
    let mut out = String::new();
    for m in msgs {
        out.push_str(&format!(
            "{dir} #{} at {}: {}{}\n",
            m.index,
            clock(m.ts_ms),
            human_bytes(m.length),
            if m.compressed { ", compressed" } else { "" }
        ));
        if let Some(n) = &m.note {
            out.push_str(&format!("  ({n})\n"));
        }
        if !m.fields.is_empty() {
            protobuf::render(&m.fields, 1, &mut out);
        } else if let Some(h) = &m.hex {
            out.push_str(&format!("  hex: {h}\n"));
        }
    }
    let (shown, _) = clip(&out);
    shown.to_string()
}

fn grpc_part(f: &Flow, c: &GrpcCall, request: bool) -> BodyPart {
    let (msgs, count, bytes, title) = if request {
        (
            &c.requests,
            c.request_count,
            c.request_bytes,
            "Request messages",
        )
    } else {
        (
            &c.responses,
            c.response_count,
            c.response_bytes,
            "Response messages",
        )
    };
    if msgs.is_empty() {
        let why = if f.detail_dropped && count > 0 {
            DROPPED.to_string()
        } else if count == 0 {
            if request {
                "No request messages.".to_string()
            } else if f.end_ms.is_none() {
                NO_RESPONSE_YET.to_string()
            } else {
                "No response messages.".to_string()
            }
        } else {
            format!(
                "{count} message{} ({}), none kept.",
                if count == 1 { "" } else { "s" },
                human_bytes(bytes)
            )
        };
        return BodyPart::missing(title, why);
    }
    let mut notes = vec![GRPC_SCHEMALESS.to_string()];
    if (msgs.len() as u64) < count {
        notes.push(format!(
            "The first {} of {count} messages ({} in all).",
            msgs.len(),
            human_bytes(bytes)
        ));
    }
    BodyPart {
        title: title.into(),
        notes,
        body: Body::Text(grpc_messages(
            if request {
                "→ request"
            } else {
                "← response"
            },
            msgs,
        )),
    }
}

impl Built {
    /// Build the panes for `f`.
    pub fn new(f: &Flow) -> Built {
        let req = f.http.as_ref().filter(|m| m.is_request);
        let resp = f.response.as_ref();
        let mut notes = Vec::new();
        let http = f.kind.is_http() && (req.is_some() || resp.is_some());
        match f.kind {
            FlowKind::AccessLog => notes.push(ACCESS_LOG.to_string()),
            FlowKind::Socket => notes.push(POLLED.to_string()),
            FlowKind::Tls if f.proxied => notes.push(TUNNELLED.to_string()),
            FlowKind::Tls => notes.push(ENCRYPTED.to_string()),
            FlowKind::Tcp | FlowKind::Udp | FlowKind::Unknown if !http => notes.push(format!(
                "Not decoded as HTTP{}. The first bytes earwig saw are under Response.",
                f.note
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default()
            )),
            _ => {}
        }
        if f.detail_dropped {
            notes.push(DROPPED.to_string());
        }

        // General.
        let mut general: Vec<(String, String)> = Vec::new();
        let mut g = |k: &str, v: String| general.push((k.to_string(), v));
        if let Some(u) = crate::copy::flow_url(f) {
            g("Request URL", u);
        } else if let Some(p) = req.and_then(|m| m.path.clone()) {
            g("Request path", p);
        }
        if let Some(m) = req.and_then(|m| m.method.clone()) {
            g("Request Method", m);
        }
        match (&f.grpc, resp.and_then(|r| r.status)) {
            (Some(c), http_status) => {
                if let Some(s) = http_status {
                    g("Status Code", status_text(s));
                }
                g(
                    "gRPC Status",
                    match (c.status, c.status_name()) {
                        (Some(n), Some(name)) => match &c.message {
                            Some(m) => format!("{n} {name}: {m}"),
                            None => format!("{n} {name}"),
                        },
                        _ => "none yet".into(),
                    },
                );
            }
            (None, Some(s)) => g("Status Code", status_text(s)),
            (None, None) if http => g(
                "Status Code",
                if f.end_ms.is_some() {
                    "none (no response)".into()
                } else {
                    "none yet".into()
                },
            ),
            _ => {}
        }
        if f.direction == Direction::Inbound {
            g("Client Address", f.remote.to_string());
            g("Server Address", format!("{} (the app)", f.local));
        } else {
            g("Remote Address", f.remote.to_string());
        }
        if let Some(h) = &f.host
            && crate::copy::flow_url(f).is_none_or(|u| !u.contains(h.as_str()))
        {
            g("Host", h.clone());
        }
        match (&f.process, f.pid) {
            (Some(n), Some(p)) => g("Process", format!("{n} (pid {p})")),
            (None, Some(p)) => g("Process", format!("pid {p}")),
            (Some(n), None) => g("Process", n.clone()),
            (None, None) => {}
        }
        // A call between two watched processes: one row, the server's;
        // this is who called.
        match (&f.peer_process, f.peer_pid) {
            (Some(n), Some(p)) => g("Caller", format!("{n} (pid {p}), also watched")),
            (None, Some(p)) => g("Caller", format!("pid {p}, also watched")),
            _ => {}
        }
        let proto = match (f.kind, req.or(resp), f.stream_id) {
            (_, Some(m), Some(s)) => format!("{} stream {s}", m.version),
            (_, Some(m), None) => m.version.clone(),
            (k, None, _) => format!("{} {}", f.protocol.as_str(), k.as_str()),
        };
        g("Protocol", proto);
        if let Some(sni) = &f.sni {
            let mut t = format!("server name {sni}");
            if !f.alpn.is_empty() {
                t.push_str(&format!(", offered {}", f.alpn.join(", ")));
            }
            g("TLS", t);
        }
        g("Seen by", seen_by(f).to_string());
        if let Some(c) = f.connection_id {
            g("Connection", format!("#{c}"));
        }
        if let Some(s) = &f.service {
            g("Service", s.label());
        }
        if let Some(s) = &f.body_summary {
            g("Summary", s.clone());
        }
        if let Some(n) = &f.note
            && http
        {
            g("Note", n.clone());
        }

        // Headers.
        let mut response_headers = headers("Response Headers", resp, |m| &m.headers);
        let response_trailers = headers("Response Trailers", resp, |m| &m.trailers);
        let mut request_headers = headers("Request Headers", req, |m| &m.headers);
        if http && req.is_none() {
            request_headers.notes.push(REQUEST_NOT_CAPTURED.into());
        }
        if http && resp.is_none() {
            response_headers.notes.push(if f.end_ms.is_some() {
                match &f.note {
                    Some(n) => format!("No response ({n})."),
                    None => "No response.".into(),
                }
            } else {
                NO_RESPONSE_YET.into()
            });
        }
        if req.is_some_and(|m| m.redacted) || resp.is_some_and(|m| m.redacted) {
            general.push(("Redacted".into(), REDACTED.into()));
        }

        // Payload: the query string and the request body.
        let query_source = req
            .and_then(|m| m.path.as_deref())
            .and_then(|p| p.split_once('?'))
            .map(|(_, q)| q.split('#').next().unwrap_or("").to_string())
            .unwrap_or_default();
        let query = Section {
            title: format!(
                "Query String Parameters ({})",
                form_fields(&query_source).len()
            ),
            rows: form_fields(&query_source),
            notes: if query_source.is_empty() {
                vec![NO_QUERY.into()]
            } else {
                Vec::new()
            },
        };
        let request_body = match (&f.grpc, req) {
            (Some(c), _) => grpc_part(f, c, true),
            (None, Some(m)) => {
                let title = if content_type(m) == "application/x-www-form-urlencoded" {
                    "Form Data"
                } else {
                    "Request Payload"
                };
                read_body(f, m, title, NO_REQUEST_BODY, false)
            }
            (None, None) if http => BodyPart::missing("Request Payload", REQUEST_NOT_CAPTURED),
            (None, None) => BodyPart::missing("Request Payload", no_http(f)),
        };

        // Preview and Response.
        let (preview, response) = match (&f.grpc, resp) {
            (Some(c), _) => {
                let mut status = BodyPart::missing("gRPC status", grpc_status_line(c, f));
                status.notes.push(
                    "The responses' messages are under Response, the requests' under Payload."
                        .into(),
                );
                (status, grpc_part(f, c, false))
            }
            (None, Some(m)) => (
                read_body(f, m, "Preview", NO_RESPONSE_BODY, true),
                raw_body(f, m),
            ),
            (None, None) if http => {
                let why = if f.end_ms.is_some() {
                    "No response.".to_string()
                } else {
                    NO_RESPONSE_YET.to_string()
                };
                (
                    BodyPart::missing("Preview", why.clone()),
                    BodyPart::missing("Response", why),
                )
            }
            (None, None) => (BodyPart::missing("Preview", no_http(f)), first_bytes(f)),
        };

        let (timing, timing_notes) = timing(f, req, resp);
        let mut b = Built {
            id: f.id,
            stamp: stamp(f),
            notes,
            general,
            response_headers,
            response_trailers,
            request_headers,
            aws: f.aws.as_ref().map(|a| earwig_core::aws::call_text(a)),
            query,
            query_source,
            request_body,
            preview,
            response,
            timing,
            timing_notes,
        };
        // A row with no HTTP has no query string to speak of.
        if !http {
            b.query.notes = vec![no_http(f)];
        }
        b
    }

    /// Roughly the bytes this holds (for the bound's test).
    pub fn weight(&self) -> usize {
        let pairs =
            |v: &[(String, String)]| v.iter().map(|(a, b)| a.len() + b.len() + 48).sum::<usize>();
        let lines = |v: &[String]| v.iter().map(|s| s.len() + 24).sum::<usize>();
        let section = |s: &Section| s.title.len() + pairs(&s.rows) + lines(&s.notes);
        let part = |p: &BodyPart| {
            p.title.len()
                + lines(&p.notes)
                + match &p.body {
                    Body::Missing => 0,
                    Body::Text(t) => t.len(),
                    Body::Json { tree, source } => tree.weight() + source.len(),
                    Body::Form { rows, source } => pairs(rows) + source.len(),
                }
        };
        std::mem::size_of::<Built>()
            + lines(&self.notes)
            + pairs(&self.general)
            + section(&self.response_headers)
            + section(&self.response_trailers)
            + section(&self.request_headers)
            + self.aws.as_ref().map_or(0, String::len)
            + section(&self.query)
            + self.query_source.len()
            + part(&self.request_body)
            + part(&self.preview)
            + part(&self.response)
            + self
                .timing
                .iter()
                .map(|(a, b, c)| a.len() + b.len() + c.len() + 72)
                .sum::<usize>()
            + lines(&self.timing_notes)
    }

    /// The text a pane shows, every tree level open (for copying, `earwig
    /// keys`-style printing and tests).
    pub fn tab_text(&self, tab: DetailTab) -> String {
        let mut out = String::new();
        for n in &self.notes {
            out.push_str(n);
            out.push('\n');
        }
        let section = |out: &mut String, s: &Section| {
            out.push_str(&format!("\n{}\n", s.title));
            for n in &s.notes {
                out.push_str(&format!("  {n}\n"));
            }
            for (k, v) in &s.rows {
                out.push_str(&format!("  {k}: {v}\n"));
            }
        };
        let part = |out: &mut String, p: &BodyPart, source: bool| {
            out.push_str(&format!("\n{}\n", p.title));
            for n in &p.notes {
                out.push_str(&format!("  {n}\n"));
            }
            match &p.body {
                Body::Missing => {}
                Body::Text(t) => out.push_str(t),
                Body::Json { tree, source: s } => {
                    out.push_str(&if source { s.clone() } else { tree.text() })
                }
                Body::Form { rows, source: s } => {
                    if source {
                        out.push_str(s);
                    } else {
                        for (k, v) in rows {
                            out.push_str(&format!("  {k}: {v}\n"));
                        }
                    }
                }
            }
            if !out.ends_with('\n') {
                out.push('\n');
            }
        };
        match tab {
            DetailTab::Headers => {
                out.push_str("\nGeneral\n");
                for (k, v) in &self.general {
                    out.push_str(&format!("  {k}: {v}\n"));
                }
                for s in self.header_sections() {
                    section(&mut out, s);
                }
                if let Some(a) = &self.aws {
                    out.push_str("\nAWS call\n");
                    out.push_str(a);
                    if !a.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            DetailTab::Payload => {
                section(&mut out, &self.query);
                part(&mut out, &self.request_body, false);
            }
            DetailTab::Preview => part(&mut out, &self.preview, false),
            DetailTab::Response => part(&mut out, &self.response, true),
            DetailTab::Timing => {
                out.push('\n');
                for (k, v, what) in &self.timing {
                    if what.is_empty() {
                        out.push_str(&format!("  {k}: {v}\n"));
                    } else {
                        out.push_str(&format!("  {k}: {v}  ({what})\n"));
                    }
                }
                for n in &self.timing_notes {
                    out.push_str(&format!("  {n}\n"));
                }
            }
            // Built from the session's profiles, not the row:
            // `profile::CallBuilt::text`.
            DetailTab::Profile => {}
        }
        out
    }

    /// The Headers pane's tables after General, in developer tools'
    /// order: the response's headers and trailers, then the request's.
    /// A table with nothing in it and nothing to say is left out.
    pub fn header_sections(&self) -> impl Iterator<Item = &Section> {
        [
            &self.response_headers,
            &self.response_trailers,
            &self.request_headers,
        ]
        .into_iter()
        .filter(|s| !s.rows.is_empty() || !s.notes.is_empty())
    }

    /// What `yr` copies: the response body as earwig kept it (redacted
    /// values stay redacted), or why there is none.
    pub fn response_text(&self) -> Result<String, String> {
        match &self.response.body {
            Body::Text(t) => Ok(t.clone()),
            Body::Json { source, .. } => Ok(source.clone()),
            Body::Form { source, .. } => Ok(source.clone()),
            Body::Missing => Err(self
                .response
                .notes
                .first()
                .cloned()
                .unwrap_or_else(|| NO_RESPONSE_BODY.into())),
        }
    }
}

/// Why a row that is not an HTTP exchange has no request to show.
fn no_http(f: &Flow) -> String {
    match f.kind {
        FlowKind::AccessLog => ACCESS_LOG.into(),
        FlowKind::Socket => POLLED.into(),
        FlowKind::Tls if f.proxied => TUNNELLED.into(),
        FlowKind::Tls => ENCRYPTED.into(),
        _ => "Not an HTTP exchange: earwig did not decode requests on this connection.".into(),
    }
}

fn grpc_status_line(c: &GrpcCall, f: &Flow) -> String {
    match (c.status, c.status_name()) {
        (Some(n), Some(name)) => match &c.message {
            Some(m) => format!("gRPC status {n} {name}: {m}"),
            None => format!("gRPC status {n} {name}"),
        },
        _ if f.end_ms.is_none() => "No gRPC status yet.".into(),
        _ => "The call ended without a gRPC status.".into(),
    }
}

/// The Response pane: the body's text as earwig kept it.
fn raw_body(f: &Flow, m: &HttpMessage) -> BodyPart {
    if let Some(why) = body_missing(f, m, NO_RESPONSE_BODY) {
        return BodyPart::missing("Response", why);
    }
    let text = m.body_preview.as_deref().unwrap_or("");
    let mut notes = Vec::new();
    let size = match m.body_len {
        Some(n) => human_bytes(n),
        None => "size not known".into(),
    };
    notes.push(format!(
        "{size}{}{}",
        if m.chunked { ", chunked" } else { "" },
        if m.body_truncated {
            ""
        } else {
            ", all of it kept"
        }
    ));
    if m.body_truncated {
        notes.push(cut_note(m.body_len, text.len()));
    }
    let (shown, pane_cut) = clip(text);
    if pane_cut {
        notes.push(pane_cut_note(text.len()));
    }
    if m.redacted {
        notes.push(REDACTED.into());
    }
    BodyPart {
        title: "Response".into(),
        notes,
        body: Body::Text(shown.to_string()),
    }
}

/// A connection earwig did not decode: the first bytes it saw.
fn first_bytes(f: &Flow) -> BodyPart {
    match f.preview.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => BodyPart {
            title: "First bytes".into(),
            notes: vec!["The first bytes earwig saw, as text (not decoded).".into()],
            body: Body::Text(clip(p).0.to_string()),
        },
        None => BodyPart::missing("Response", no_http(f)),
    }
}

/// A time between two of earwig's timestamps (milliseconds): `<1ms`
/// when both fell in the same millisecond.
fn took(ms: u64) -> String {
    if ms == 0 {
        "<1ms".into()
    } else {
        human_duration(ms)
    }
}

/// The Timing pane: the times earwig has, as differences between them.
fn timing(
    f: &Flow,
    req: Option<&HttpMessage>,
    resp: Option<&HttpMessage>,
) -> (Vec<(String, String, String)>, Vec<String>) {
    let mut rows: Vec<(String, String, String)> = Vec::new();
    let mut row = |k: &str, v: String, what: &str| rows.push((k.into(), v, what.into()));
    let mut notes = Vec::new();
    let tls = f.sni.is_some() || f.decrypted || f.kind == FlowKind::Tls;
    match f.kind {
        FlowKind::AccessLog => {
            row("Logged", clock(f.ts_ms), "the time on the log line");
            if let Some(e) = f.end_ms {
                row(
                    "Took",
                    took(e.saturating_sub(f.ts_ms)),
                    "as the log line says",
                );
            }
            notes.push(
                "The access log gives these times; earwig saw none of this request's bytes.".into(),
            );
            return (rows, notes);
        }
        FlowKind::Socket => {
            row("First seen", clock(f.ts_ms), "by socket polling");
            match f.end_ms {
                Some(e) => row("Gone", clock(e), "the poll that no longer saw it"),
                None => row("Gone", "still open".into(), ""),
            }
            notes.push(
                "Polling sees a socket every half second or so; these times are that coarse."
                    .into(),
            );
            return (rows, notes);
        }
        _ => {}
    }
    if f.kind.is_http() && (req.is_some() || resp.is_some()) {
        let start = req.map(|m| m.ts_ms).unwrap_or(f.ts_ms);
        row("Started", clock(f.ts_ms), "its first bytes seen");
        if let Some(q) = req.filter(|q| q.ts_ms > f.ts_ms) {
            row(
                "Request sent",
                format!("+{}", took(q.ts_ms.saturating_sub(f.ts_ms))),
                "its head seen",
            );
        }
        match (resp, f.end_ms) {
            (Some(r), _) if req.is_some() => row(
                "Waiting for the response",
                took(r.ts_ms.saturating_sub(start)),
                "request head seen to response head seen",
            ),
            (Some(_), _) => row(
                "Waiting for the response",
                "not known".into(),
                "the request was not captured",
            ),
            (None, None) => row("Waiting for the response", "still waiting".into(), ""),
            (None, Some(_)) => row("Waiting for the response", "no response came".into(), ""),
        }
        if let (Some(r), Some(e)) = (resp, f.end_ms) {
            row(
                "Content download",
                took(e.saturating_sub(r.ts_ms)),
                "response head to its last byte",
            );
        }
        match f.end_ms {
            Some(e) => row(
                "Total",
                took(e.saturating_sub(f.ts_ms)),
                "first byte seen to last",
            ),
            None => row("Total", "not finished".into(), ""),
        }
    } else {
        row("Opened", clock(f.ts_ms), "its first packet seen");
        match f.end_ms {
            Some(e) => {
                row("Closed", clock(e), "");
                row("Open for", took(e.saturating_sub(f.ts_ms)), "");
            }
            None => row("Closed", "still open".into(), ""),
        }
    }
    if tls {
        row("TLS handshake", "not measured".into(), "");
        notes.push(TLS_NOT_TIMED.into());
    }
    notes.push(format!(
        "{TIMING_WHAT} Where earwig saw them: {}.",
        seen_by(f)
    ));
    (rows, notes)
}
