//! Application-layer decoding of one plaintext TCP conversation into
//! Traffic flows: HTTP/1.x exchanges, HTTP/2 streams (prior knowledge,
//! `Upgrade: h2c`, joined mid-stream, or decrypted by the proxy) and gRPC
//! calls. Shared by packet capture ([`crate::capture`]) and the HTTPS
//! proxy, which differ only in where the bytes come from.
//!
//! Every table is bounded: open exchanges and streams per connection,
//! body previews, gRPC messages kept. Credentials are redacted here,
//! before anything leaves the decoder, unless the session reveals them.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::model::{Flow, FlowKind, GrpcCall, HttpMessage, Millis};
use crate::net::grpc::{self, Splitter};
use crate::net::h2::{self, H2Conn, H2Event, HeadersKind};
use crate::net::hpack::HeaderBlock;
use crate::net::http::{self, HttpEvent, HttpHalf, PREVIEW_MAX};
use crate::net::reasm::Chunk;
use crate::redact;

/// HTTP/1 requests awaiting responses, and HTTP/2 streams open, per
/// connection.
pub(crate) const MAX_OPEN: usize = 256;

/// Where new flows come from: the caller fills in ids, endpoints, the
/// host and service it knows.
pub(crate) trait Flows {
    fn new_flow(&mut self, kind: FlowKind, ts: Millis) -> Flow;
    /// A request named its host (HTTP `Host`, HTTP/2 `:authority`): set
    /// the flow's host and service from it.
    fn named(&mut self, flow: &mut Flow, host: &str);
}

/// What decoding produced.
#[derive(Debug)]
pub(crate) enum Out {
    /// A new or updated flow (upsert by id).
    Flow(Box<Flow>),
    /// The first host an outbound request named on this connection.
    Host(String),
    /// Decoding stopped for good (bytes lost, not HTTP, switched to an
    /// unknown protocol); open exchanges were sent with a note.
    Stopped(String),
}

/// How the conversation is observed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Settings {
    /// The watched process is the client.
    pub client_is_local: bool,
    /// Requests name the remote host (outbound connections).
    pub outbound: bool,
    /// Keep credentials as sent instead of redacting them.
    pub reveal: bool,
    /// Stamped on every flow.
    pub proxied: bool,
    pub decrypted: bool,
}

#[derive(Debug, Default)]
struct Body {
    len: u64,
    preview: Vec<u8>,
    truncated: bool,
}

impl Body {
    fn add(&mut self, d: &[u8]) {
        self.len += d.len() as u64;
        let room = PREVIEW_MAX.saturating_sub(self.preview.len());
        self.preview.extend_from_slice(&d[..room.min(d.len())]);
        if d.len() > room {
            self.truncated = true;
        }
    }
}

#[derive(Debug)]
struct Http1 {
    requests: HttpHalf,
    responses: HttpHalf,
    /// Flow ids of requests awaiting responses, oldest first.
    pending: VecDeque<u64>,
    cur_req: Option<u64>,
    cur_resp: Option<u64>,
    /// Requests that asked to upgrade to h2c.
    h2c_asked: HashSet<u64>,
    /// The request whose `101` to h2c is being received.
    upgrading: Option<u64>,
}

#[derive(Debug)]
struct Stream {
    flow: u64,
    req: Body,
    resp: Body,
    grpc: Option<(Splitter, Splitter)>,
    client_done: bool,
    server_done: bool,
}

#[derive(Debug)]
struct H2 {
    conn: H2Conn,
    streams: BTreeMap<u32, Stream>,
}

#[derive(Debug)]
enum Mode {
    Http1(Box<Http1>),
    H2(Box<H2>),
    Off,
}

/// One conversation's decoder.
#[derive(Debug)]
pub(crate) struct AppDecoder {
    s: Settings,
    mode: Mode,
    /// Exchanges in progress, by flow id.
    exchanges: HashMap<u64, Flow>,
    host_reported: bool,
}

impl AppDecoder {
    pub(crate) fn http1(s: Settings) -> AppDecoder {
        AppDecoder {
            s,
            mode: Mode::Http1(Box::new(Http1 {
                requests: HttpHalf::requests(),
                responses: HttpHalf::responses(),
                pending: VecDeque::new(),
                cur_req: None,
                cur_resp: None,
                h2c_asked: HashSet::new(),
                upgrading: None,
            })),
            exchanges: HashMap::new(),
            host_reported: false,
        }
    }

    /// HTTP/2 from the connection's start (`mid_stream: false`: the
    /// client's preface is expected) or joined part-way.
    pub(crate) fn h2(s: Settings, mid_stream: bool) -> AppDecoder {
        AppDecoder {
            s,
            mode: Mode::H2(Box::new(H2 {
                conn: if mid_stream {
                    H2Conn::mid_stream()
                } else {
                    H2Conn::new()
                },
                streams: BTreeMap::new(),
            })),
            exchanges: HashMap::new(),
            host_reported: false,
        }
    }

    /// Pick a decoder from a conversation's first bytes, or `None` when
    /// it is not HTTP. `mid_stream`: the connection's start was not seen.
    pub(crate) fn detect(
        s: Settings,
        from_client: bool,
        d: &[u8],
        mid_stream: bool,
    ) -> Option<AppDecoder> {
        if (from_client && http::looks_like_request(d))
            || (!from_client && http::looks_like_response(d))
        {
            return Some(AppDecoder::http1(s));
        }
        if from_client && h2::looks_like_preface(d) {
            return Some(AppDecoder::h2(s, false));
        }
        if h2::looks_like_frames(d) && (mid_stream || !from_client) {
            // A server may send its SETTINGS before the client's preface
            // arrives; otherwise frames without a preface mean the
            // capture joined late.
            return Some(AppDecoder::h2(s, mid_stream));
        }
        None
    }

    /// Feed the next in-order piece of one direction.
    pub(crate) fn feed(
        &mut self,
        from_client: bool,
        chunk: &Chunk,
        ts: Millis,
        fm: &mut dyn Flows,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        match &mut self.mode {
            Mode::Off => {}
            Mode::Http1(h) => {
                let events = if from_client {
                    h.requests.feed(chunk, ts)
                } else {
                    h.responses.feed(chunk, ts)
                };
                for ev in events {
                    self.http1_event(from_client, ev, ts, fm, &mut out);
                }
            }
            Mode::H2(h) => {
                let events = match chunk {
                    Chunk::Data(d) => h.conn.feed(from_client, d),
                    Chunk::Gap(_) => h.conn.gap(from_client),
                };
                for ev in events {
                    self.h2_event(ev, ts, fm, &mut out);
                }
            }
        }
        out
    }

    /// The connection ended: flush what is open.
    pub(crate) fn close(&mut self, ts: Millis, fm: &mut dyn Flows) -> Vec<Out> {
        let mut out = Vec::new();
        match &mut self.mode {
            Mode::Http1(h) => {
                let (req_ev, resp_ev) = (h.requests.close(ts), h.responses.close(ts));
                for ev in req_ev {
                    self.http1_event(true, ev, ts, fm, &mut out);
                }
                for ev in resp_ev {
                    self.http1_event(false, ev, ts, fm, &mut out);
                }
                if let Mode::Http1(h) = &mut self.mode {
                    let mut ids: Vec<u64> = h.pending.drain(..).collect();
                    ids.extend(h.cur_resp.take());
                    ids.sort_unstable();
                    ids.dedup();
                    for id in ids {
                        if let Some(mut f) = self.exchanges.remove(&id) {
                            if f.response.is_none() {
                                f.note.get_or_insert_with(|| {
                                    "no response before the connection ended".into()
                                });
                            }
                            f.end_ms.get_or_insert(ts);
                            out.push(Out::Flow(Box::new(f)));
                        }
                    }
                }
            }
            Mode::H2(h) => {
                let ids: Vec<u32> = h.streams.keys().copied().collect();
                for id in ids {
                    self.finish_stream(
                        id,
                        ts,
                        Some("connection ended before the stream finished"),
                        &mut out,
                    );
                }
            }
            Mode::Off => {}
        }
        self.mode = Mode::Off;
        out
    }

    fn add(&self, f: &mut Flow, n: u64, client_side: bool) {
        if client_side == self.s.client_is_local {
            f.bytes_out += n;
        } else {
            f.bytes_in += n;
        }
        f.bytes = f.bytes_in + f.bytes_out;
    }

    fn make(&self, fm: &mut dyn Flows, kind: FlowKind, ts: Millis) -> Flow {
        let mut f = fm.new_flow(kind, ts);
        f.proxied = self.s.proxied;
        f.decrypted = self.s.decrypted;
        f
    }

    /// Redact a message's credentials (unless revealing).
    fn protect(&self, m: &mut HttpMessage) {
        if self.s.reveal {
            return;
        }
        let mut any = redact::redact_headers(&mut m.headers);
        any |= redact::redact_headers(&mut m.trailers);
        if let Some(p) = m.path.as_ref().and_then(|p| redact::redact_target(p)) {
            m.path = Some(p);
            any = true;
        }
        if let Some(b) = m.body_preview.as_ref().and_then(|b| redact::redact_body(b)) {
            m.body_preview = Some(b);
            any = true;
        }
        m.redacted |= any;
    }

    /// An outbound request named `host`: label the flow, and report the
    /// first one for the connection.
    fn name_host(
        &mut self,
        f: &mut Flow,
        host: Option<&str>,
        fm: &mut dyn Flows,
        out: &mut Vec<Out>,
    ) {
        if !self.s.outbound {
            return;
        }
        let Some(raw) = host else { return };
        // Drop the port: `example.com:8080` → `example.com`.
        let name = match raw.rsplit_once(':') {
            Some((name, port))
                if port.chars().all(|c| c.is_ascii_digit()) && !name.contains(']') =>
            {
                name
            }
            _ => raw,
        };
        if name.is_empty() || name.parse::<std::net::IpAddr>().is_ok() {
            return;
        }
        fm.named(f, name);
        if !self.host_reported {
            self.host_reported = true;
            out.push(Out::Host(name.to_string()));
        }
    }

    // ---- HTTP/1.x ------------------------------------------------------

    fn http1_event(
        &mut self,
        from_client: bool,
        ev: HttpEvent,
        ts: Millis,
        fm: &mut dyn Flows,
        out: &mut Vec<Out>,
    ) {
        match ev {
            HttpEvent::Head(mut msg) if from_client => {
                let mut f = self.make(fm, FlowKind::Http, ts);
                f.ts_ms = msg.ts_ms;
                self.add(&mut f, msg.head_bytes, true);
                let host = msg.header("host").map(str::to_string);
                self.name_host(&mut f, host.as_deref(), fm, out);
                let asks_h2c = msg
                    .header("upgrade")
                    .is_some_and(|u| u.to_ascii_lowercase().split(',').any(|p| p.trim() == "h2c"));
                self.protect(&mut msg);
                let Mode::Http1(h) = &mut self.mode else {
                    return;
                };
                if let Some(m) = &msg.method {
                    h.responses.expect_response_to(m);
                }
                f.http = Some(msg);
                if h.pending.len() >= MAX_OPEN
                    && let Some(old) = h.pending.pop_front()
                {
                    self.exchanges.remove(&old);
                    h.h2c_asked.remove(&old);
                }
                if asks_h2c {
                    h.h2c_asked.insert(f.id);
                }
                h.pending.push_back(f.id);
                h.cur_req = Some(f.id);
                out.push(Out::Flow(Box::new(f.clone())));
                self.exchanges.insert(f.id, f);
            }
            HttpEvent::Head(mut msg) => {
                let Mode::Http1(h) = &mut self.mode else {
                    return;
                };
                let id = match h.pending.pop_front() {
                    Some(id) if self.exchanges.contains_key(&id) => id,
                    _ => {
                        // A response with no request seen (capture
                        // started mid-exchange).
                        let mut f = self.make(fm, FlowKind::Http, ts);
                        f.ts_ms = msg.ts_ms;
                        f.note = Some("request not captured".into());
                        let id = f.id;
                        self.exchanges.insert(id, f);
                        id
                    }
                };
                let Mode::Http1(h) = &mut self.mode else {
                    return;
                };
                let to_h2c = msg.status == Some(101)
                    && h.h2c_asked.remove(&id)
                    && msg
                        .header("upgrade")
                        .is_some_and(|u| u.trim().eq_ignore_ascii_case("h2c"));
                if to_h2c {
                    // The response comes as HTTP/2 on stream 1.
                    h.upgrading = Some(id);
                    let head = msg.head_bytes;
                    if let Some(mut f) = self.exchanges.remove(&id) {
                        self.add(&mut f, head, false);
                        self.exchanges.insert(id, f);
                    }
                    return;
                }
                h.cur_resp = Some(id);
                self.protect(&mut msg);
                if let Some(mut f) = self.exchanges.remove(&id) {
                    self.add(&mut f, msg.head_bytes, false);
                    f.response = Some(msg);
                    self.exchanges.insert(id, f);
                }
            }
            HttpEvent::End {
                body_len,
                preview,
                truncated,
                ts_ms,
            } => {
                let Mode::Http1(h) = &mut self.mode else {
                    return;
                };
                if !from_client && h.upgrading.is_some() {
                    return;
                }
                let id = if from_client { h.cur_req } else { h.cur_resp };
                let Some(id) = id else { return };
                if from_client {
                    h.cur_req = None;
                } else {
                    h.cur_resp = None;
                }
                let Some(mut f) = self.exchanges.remove(&id) else {
                    return;
                };
                self.add(&mut f, body_len, from_client);
                let reveal = self.s.reveal;
                let msg = if from_client {
                    f.http.as_mut()
                } else {
                    f.response.as_mut()
                };
                if let Some(m) = msg {
                    m.body_len = Some(body_len);
                    m.body_preview = preview;
                    m.body_truncated = truncated;
                    m.complete = true;
                    if !reveal
                        && let Some(b) =
                            m.body_preview.as_ref().and_then(|b| redact::redact_body(b))
                    {
                        m.body_preview = Some(b);
                        m.redacted = true;
                    }
                }
                if from_client {
                    self.exchanges.insert(id, f);
                } else {
                    f.end_ms = Some(ts_ms);
                    out.push(Out::Flow(Box::new(f)));
                }
            }
            HttpEvent::Lost(why) => self.stop(why, out),
            HttpEvent::Switched => {
                let Mode::Http1(h) = &mut self.mode else {
                    return;
                };
                match h.upgrading {
                    Some(id) => {
                        let rest = h.responses.take_leftover();
                        self.switch_to_h2c(id, ts, rest, fm, out);
                    }
                    None => self.stop(
                        "switched protocols (e.g. WebSocket); not decoded further".into(),
                        out,
                    ),
                }
            }
        }
    }

    /// `101 Switching Protocols` to h2c: the upgrade request becomes
    /// stream 1, and decoding continues as HTTP/2.
    fn switch_to_h2c(
        &mut self,
        id: u64,
        ts: Millis,
        rest: Vec<u8>,
        fm: &mut dyn Flows,
        out: &mut Vec<Out>,
    ) {
        let Mode::Http1(old) = std::mem::replace(
            &mut self.mode,
            Mode::H2(Box::new(H2 {
                conn: H2Conn::upgraded(),
                streams: BTreeMap::new(),
            })),
        ) else {
            return;
        };
        // Requests still waiting (pipelined before the upgrade) will not
        // be answered over HTTP/1.
        for other in old.pending.iter().filter(|p| **p != id) {
            if let Some(mut f) = self.exchanges.remove(other) {
                f.note = Some("connection upgraded to HTTP/2 before a response".into());
                f.end_ms = Some(ts);
                out.push(Out::Flow(Box::new(f)));
            }
        }
        let mut req = Body::default();
        if let Some(f) = self.exchanges.get_mut(&id) {
            f.kind = FlowKind::Http2;
            f.stream_id = Some(1);
            f.note = Some("upgraded from HTTP/1.1 (Upgrade: h2c)".into());
            // The request (and its body) went as HTTP/1.1.
            req.len = f.http.as_ref().and_then(|r| r.body_len).unwrap_or(0);
        }
        if let Mode::H2(h) = &mut self.mode {
            h.streams.insert(
                1,
                Stream {
                    flow: id,
                    req,
                    resp: Body::default(),
                    grpc: None,
                    client_done: true,
                    server_done: false,
                },
            );
        }
        if !rest.is_empty() {
            out.extend(self.feed(false, &Chunk::Data(rest), ts, fm));
        }
    }

    /// Stop decoding: open exchanges are sent with a note.
    fn stop(&mut self, why: String, out: &mut Vec<Out>) {
        let mut ids: Vec<u64> = match &mut self.mode {
            Mode::Http1(h) => {
                let mut ids: Vec<u64> = h.pending.drain(..).collect();
                ids.extend(h.cur_resp.take());
                ids.extend(h.cur_req.take());
                ids
            }
            Mode::H2(h) => {
                let ids = h.streams.values().map(|s| s.flow).collect();
                h.streams.clear();
                ids
            }
            Mode::Off => Vec::new(),
        };
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            if let Some(mut f) = self.exchanges.remove(&id) {
                f.note.get_or_insert_with(|| why.clone());
                out.push(Out::Flow(Box::new(f)));
            }
        }
        self.exchanges.clear();
        self.mode = Mode::Off;
        out.push(Out::Stopped(why));
    }

    // ---- HTTP/2 --------------------------------------------------------

    fn h2_message(
        &self,
        block: &HeaderBlock,
        is_request: bool,
        ts: Millis,
        wire: usize,
    ) -> HttpMessage {
        let mut m = HttpMessage {
            is_request,
            version: "HTTP/2".into(),
            ts_ms: ts,
            head_bytes: wire as u64,
            undecoded_headers: block.unknown as u32,
            ..HttpMessage::default()
        };
        for (k, v) in &block.fields {
            match k.as_str() {
                ":method" if is_request => m.method = Some(v.clone()),
                ":path" if is_request => m.path = Some(v.clone()),
                ":status" if !is_request => m.status = v.parse().ok(),
                _ => m.headers.push((k.clone(), v.clone())),
            }
        }
        m
    }

    fn stream_for(
        &mut self,
        stream: u32,
        ts: Millis,
        fm: &mut dyn Flows,
        note: Option<&str>,
        out: &mut Vec<Out>,
    ) -> Option<u64> {
        if let Mode::H2(h) = &self.mode
            && let Some(s) = h.streams.get(&stream)
        {
            return Some(s.flow);
        }
        // Bound open streams: give up on the oldest.
        let full = matches!(&self.mode, Mode::H2(h) if h.streams.len() >= MAX_OPEN);
        if full {
            let oldest = match &self.mode {
                Mode::H2(h) => h.streams.keys().next().copied(),
                _ => None,
            };
            if let Some(o) = oldest {
                self.finish_stream(
                    o,
                    ts,
                    Some("too many open streams; stopped following this one"),
                    out,
                );
            }
        }
        let mut f = self.make(fm, FlowKind::Http2, ts);
        f.stream_id = Some(stream);
        f.note = note.map(str::to_string);
        let id = f.id;
        self.exchanges.insert(id, f);
        let Mode::H2(h) = &mut self.mode else {
            return None;
        };
        h.streams.insert(
            stream,
            Stream {
                flow: id,
                req: Body::default(),
                resp: Body::default(),
                grpc: None,
                client_done: false,
                server_done: false,
            },
        );
        Some(id)
    }

    fn h2_event(&mut self, ev: H2Event, ts: Millis, fm: &mut dyn Flows, out: &mut Vec<Out>) {
        match ev {
            H2Event::Headers {
                stream,
                from_client,
                kind,
                block,
                end_stream,
                wire_len,
            } => self.h2_headers(
                stream,
                from_client,
                kind,
                &block,
                end_stream,
                wire_len,
                ts,
                fm,
                out,
            ),
            H2Event::Data {
                stream,
                from_client,
                data,
                end_stream,
                wire_len,
            } => {
                let Some(id) = self.stream_for(
                    stream,
                    ts,
                    fm,
                    Some("joined mid-stream: headers not seen"),
                    out,
                ) else {
                    return;
                };
                if let Some(mut f) = self.exchanges.remove(&id) {
                    self.add(&mut f, wire_len as u64, from_client);
                    self.exchanges.insert(id, f);
                }
                let Mode::H2(h) = &mut self.mode else { return };
                let Some(s) = h.streams.get_mut(&stream) else {
                    return;
                };
                let body = if from_client { &mut s.req } else { &mut s.resp };
                match &mut s.grpc {
                    Some((rq, rs)) => {
                        body.len += data.len() as u64;
                        if from_client {
                            rq.feed(&data, ts);
                        } else {
                            rs.feed(&data, ts);
                        }
                    }
                    None => body.add(&data),
                }
                if end_stream {
                    self.side_done(stream, from_client, ts, out);
                }
            }
            H2Event::Reset {
                stream,
                from_client,
                code,
            } => {
                let note = format!(
                    "reset by the {}: {}",
                    if from_client { "client" } else { "server" },
                    h2::error_name(code)
                );
                self.finish_stream(stream, ts, Some(&note), out);
            }
            H2Event::GoAway {
                from_client,
                last_stream,
                code,
                debug,
            } => {
                let Mode::H2(h) = &self.mode else { return };
                // Streams the sender never processed (initiated by the
                // other side, above `last_stream`).
                let ids: Vec<u32> = h
                    .streams
                    .keys()
                    .copied()
                    .filter(|id| *id > last_stream && (id % 2 == 1) != from_client)
                    .collect();
                let note = format!(
                    "not processed: {} sent GOAWAY ({}{})",
                    if from_client { "client" } else { "server" },
                    h2::error_name(code),
                    if debug.is_empty() {
                        String::new()
                    } else {
                        format!(": {debug}")
                    }
                );
                for id in ids {
                    self.finish_stream(id, ts, Some(&note), out);
                }
            }
            H2Event::Lost { from_client, why } => self.stop(
                format!(
                    "HTTP/2 decoding stopped ({} side): {why}",
                    if from_client { "client" } else { "server" }
                ),
                out,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn h2_headers(
        &mut self,
        stream: u32,
        from_client: bool,
        kind: HeadersKind,
        block: &HeaderBlock,
        end_stream: bool,
        wire_len: usize,
        ts: Millis,
        fm: &mut dyn Flows,
        out: &mut Vec<Out>,
    ) {
        let note = match kind {
            HeadersKind::Promise => Some("server push"),
            HeadersKind::Response | HeadersKind::Informational | HeadersKind::Trailers
                if !self.has_stream(stream) =>
            {
                Some("request not captured")
            }
            _ => None,
        };
        let Some(id) = self.stream_for(stream, ts, fm, note, out) else {
            return;
        };
        let Some(mut f) = self.exchanges.remove(&id) else {
            return;
        };
        self.add(&mut f, wire_len as u64, from_client);
        if let Some(err) = &block.error {
            f.note
                .get_or_insert_with(|| format!("header block not decodable: {err}"));
        } else if block.unknown > 0 {
            f.note.get_or_insert_with(|| {
                "some headers not decodable (joined mid-stream: HPACK table unknown)".into()
            });
        }
        let mut emit = false;
        match kind {
            HeadersKind::Request | HeadersKind::Promise => {
                let mut m = self.h2_message(block, true, ts, wire_len);
                f.ts_ms = ts;
                let authority = m
                    .header(":authority")
                    .or_else(|| m.header("host"))
                    .map(str::to_string);
                self.name_host(&mut f, authority.as_deref(), fm, out);
                if let Some(ct) = m.header("content-type")
                    && grpc::is_grpc(ct)
                {
                    let (service, method) = m
                        .path
                        .as_deref()
                        .and_then(grpc::split_path)
                        .unwrap_or_default();
                    let enc = m.header("grpc-encoding").map(str::to_string);
                    f.kind = FlowKind::Grpc;
                    f.grpc = Some(GrpcCall {
                        service,
                        method,
                        ..GrpcCall::default()
                    });
                    self.start_grpc(stream, enc.as_deref(), None);
                }
                if kind == HeadersKind::Promise {
                    m.complete = true;
                }
                self.protect(&mut m);
                f.http = Some(m);
                emit = true;
            }
            HeadersKind::Response => {
                let mut m = self.h2_message(block, false, ts, wire_len);
                if let Some(ct) = m.header("content-type")
                    && grpc::is_grpc(ct)
                {
                    let enc = m.header("grpc-encoding").map(str::to_string);
                    if f.grpc.is_none() {
                        f.kind = FlowKind::Grpc;
                        f.grpc = Some(GrpcCall::default());
                    }
                    self.start_grpc(stream, None, Some(enc.as_deref()));
                    if end_stream {
                        // Trailers-only response: the status is here.
                        grpc_status(&mut f, &m.headers);
                    }
                }
                self.protect(&mut m);
                f.response = Some(m);
                emit = true;
            }
            HeadersKind::Informational => {}
            HeadersKind::Trailers => {
                let t = self.h2_message(block, !from_client, ts, wire_len);
                let mut fields = t.headers;
                if !self.s.reveal && redact::redact_headers(&mut fields) {
                    let m = if from_client {
                        f.http.as_mut()
                    } else {
                        f.response.as_mut()
                    };
                    if let Some(m) = m {
                        m.redacted = true;
                    }
                }
                if !from_client {
                    grpc_status(&mut f, &fields);
                }
                let m = if from_client {
                    f.http.as_mut()
                } else {
                    f.response.as_mut()
                };
                if let Some(m) = m {
                    m.trailers.extend(fields);
                    m.undecoded_headers += block.unknown as u32;
                }
            }
        }
        if emit {
            out.push(Out::Flow(Box::new(f.clone())));
        }
        self.exchanges.insert(id, f);
        if end_stream {
            self.side_done(stream, from_client, ts, out);
        }
        if kind == HeadersKind::Promise {
            // A pushed request has no body.
            self.side_done(stream, true, ts, out);
        }
    }

    fn has_stream(&self, stream: u32) -> bool {
        matches!(&self.mode, Mode::H2(h) if h.streams.contains_key(&stream))
    }

    fn start_grpc(&mut self, stream: u32, req_enc: Option<&str>, resp_enc: Option<Option<&str>>) {
        let Mode::H2(h) = &mut self.mode else { return };
        let Some(s) = h.streams.get_mut(&stream) else {
            return;
        };
        let g = s
            .grpc
            .get_or_insert_with(|| (Splitter::new(req_enc), Splitter::new(None)));
        if let Some(enc) = resp_enc {
            g.1.set_encoding(enc);
        }
    }

    fn side_done(&mut self, stream: u32, from_client: bool, ts: Millis, out: &mut Vec<Out>) {
        let Mode::H2(h) = &mut self.mode else { return };
        let Some(s) = h.streams.get_mut(&stream) else {
            return;
        };
        if from_client {
            s.client_done = true;
        } else {
            s.server_done = true;
        }
        if s.client_done && s.server_done {
            self.finish_stream(stream, ts, None, out);
        }
    }

    /// A stream is over (both sides ended, reset, or given up on): fill
    /// in bodies and the gRPC call, send the final flow.
    fn finish_stream(&mut self, stream: u32, ts: Millis, note: Option<&str>, out: &mut Vec<Out>) {
        let Mode::H2(h) = &mut self.mode else { return };
        let Some(mut s) = h.streams.remove(&stream) else {
            return;
        };
        let Some(mut f) = self.exchanges.remove(&s.flow) else {
            return;
        };
        if let Some(n) = note {
            f.note.get_or_insert_with(|| n.to_string());
        }
        let is_grpc = s.grpc.is_some();
        for (body, done, is_req) in [
            (&s.req, s.client_done, true),
            (&s.resp, s.server_done, false),
        ] {
            let m = if is_req {
                f.http.as_mut()
            } else {
                f.response.as_mut()
            };
            let Some(m) = m else { continue };
            m.body_len = Some(body.len);
            m.body_truncated = body.truncated || !done;
            m.complete = done;
            if !is_grpc && !body.preview.is_empty() {
                m.body_preview = Some(crate::body::preview_text(&body.preview));
            }
        }
        if let Some((rq, rs)) = &mut s.grpc {
            let notes: Vec<String> = [rq.finish(ts), rs.finish(ts)]
                .into_iter()
                .flatten()
                .collect();
            if let Some(n) = notes.first() {
                f.note.get_or_insert_with(|| n.clone());
            }
            let call = f.grpc.get_or_insert_with(GrpcCall::default);
            call.request_count = rq.count;
            call.response_count = rs.count;
            call.request_bytes = rq.bytes;
            call.response_bytes = rs.bytes;
            call.requests = std::mem::take(&mut rq.messages);
            call.responses = std::mem::take(&mut rs.messages);
            if call.encoding.is_none() {
                call.encoding = f
                    .http
                    .as_ref()
                    .and_then(|m| m.header("grpc-encoding"))
                    .or_else(|| f.response.as_ref().and_then(|m| m.header("grpc-encoding")))
                    .map(str::to_string);
            }
        }
        if !self.s.reveal {
            for m in [f.http.as_mut(), f.response.as_mut()].into_iter().flatten() {
                if let Some(b) = m.body_preview.as_ref().and_then(|b| redact::redact_body(b)) {
                    m.body_preview = Some(b);
                    m.redacted = true;
                }
            }
        }
        f.end_ms = Some(ts);
        out.push(Out::Flow(Box::new(f)));
    }
}

/// `grpc-status` and `grpc-message` from trailers (or a trailers-only
/// response's headers).
fn grpc_status(f: &mut Flow, fields: &[(String, String)]) {
    let get = |n: &str| {
        fields
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v.as_str())
    };
    let status = get("grpc-status").and_then(|v| v.trim().parse::<u32>().ok());
    let message = get("grpc-message").map(grpc::percent_decode);
    if status.is_none() && message.is_none() {
        return;
    }
    if f.grpc.is_none() {
        f.kind = FlowKind::Grpc;
    }
    let call = f.grpc.get_or_insert_with(GrpcCall::default);
    call.status = status.or(call.status);
    if message.is_some() {
        call.message = message;
    }
}
