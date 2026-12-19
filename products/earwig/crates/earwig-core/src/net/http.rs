//! Streaming HTTP/1.x decoding of one direction of a TCP connection.
//!
//! Feed reassembled [`Chunk`]s in order; get [`HttpEvent`]s back: a
//! message head as soon as it is complete, and the end of its body
//! (Content-Length, chunked, or until the connection closes) with a
//! bounded preview. Pipelined and keep-alive messages follow each other.
//! Heads are parsed with `httparse`; everything is bounded, and a stream
//! that stops making sense (or loses bytes where they cannot be skipped)
//! is reported once as lost and then ignored.

use std::collections::VecDeque;

use super::reasm::Chunk;
use crate::model::{HttpMessage, Millis};

/// Longest head accepted before giving up.
pub const MAX_HEAD: usize = 64 * 1024;
/// Headers per message.
const MAX_HEADERS: usize = 128;
/// Body bytes kept for the preview: enough for most API and agent
/// payloads (LLM requests and answers, AWS calls) to be seen whole.
pub const PREVIEW_MAX: usize = 16 * 1024;
/// Longest chunk-size or trailer line.
const MAX_LINE: usize = 4 * 1024;
/// Request methods remembered for matching responses.
const MAX_PENDING: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpEvent {
    /// A message head was decoded (no body information yet).
    Head(HttpMessage),
    /// The body of the last head on this side ended.
    End {
        body_len: u64,
        preview: Option<String>,
        truncated: bool,
        ts_ms: Millis,
    },
    /// Decoding stopped on this side for good.
    Lost(String),
    /// The connection switched protocols (101, CONNECT): not HTTP any more.
    Switched,
}

const METHODS: [&[u8]; 9] = [
    b"GET ",
    b"POST ",
    b"PUT ",
    b"DELETE ",
    b"HEAD ",
    b"OPTIONS ",
    b"PATCH ",
    b"CONNECT ",
    b"TRACE ",
];

/// Does a client's first data look like an HTTP/1.x request?
pub fn looks_like_request(b: &[u8]) -> bool {
    let b = trim_leading_crlf(b);
    METHODS
        .iter()
        .any(|m| b.len() >= m.len() && b[..m.len()] == **m)
}

/// Does a server's first data look like an HTTP/1.x response?
pub fn looks_like_response(b: &[u8]) -> bool {
    b.starts_with(b"HTTP/1.")
}

fn trim_leading_crlf(b: &[u8]) -> &[u8] {
    let n = b
        .iter()
        .take_while(|c| **c == b'\r' || **c == b'\n')
        .count();
    &b[n..]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChunkStep {
    Size,
    Data(u64),
    DataEnd,
    Trailers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Head,
    Length(u64),
    Chunked(ChunkStep),
    UntilClose,
    /// Done with this direction (lost sync or switched protocols).
    Off,
}

/// Turn body bytes into a readable preview: UTF-8 (lossy) with control
/// characters other than newline and tab shown as `·`.
pub fn printable(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .chars()
        .map(|c| {
            if c == '\n' || c == '\t' || !c.is_control() {
                c
            } else if c == '\r' {
                '\r'
            } else {
                '·'
            }
        })
        .collect()
}

/// One direction: requests (client → server) or responses.
#[derive(Debug)]
pub struct HttpHalf {
    is_request: bool,
    state: State,
    buf: Vec<u8>,
    body_len: u64,
    preview: Vec<u8>,
    truncated: bool,
    /// Responses only: for each request seen, whether its response has
    /// no body (HEAD) or switches protocols (CONNECT).
    expect: VecDeque<&'static str>,
    /// The current response answers a HEAD request.
    no_body: bool,
    /// Bytes that followed a protocol switch in the same read (the start
    /// of the new protocol), at most [`MAX_HEAD`].
    leftover: Vec<u8>,
    switched: bool,
}

impl HttpHalf {
    pub fn requests() -> Self {
        Self::new(true)
    }

    pub fn responses() -> Self {
        Self::new(false)
    }

    fn new(is_request: bool) -> Self {
        HttpHalf {
            is_request,
            state: State::Head,
            buf: Vec::new(),
            body_len: 0,
            preview: Vec::new(),
            truncated: false,
            expect: VecDeque::new(),
            no_body: false,
            leftover: Vec::new(),
            switched: false,
        }
    }

    /// After [`HttpEvent::Switched`]: the bytes of the new protocol that
    /// arrived with the switch (e.g. HTTP/2 frames after `101`).
    pub fn take_leftover(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.leftover)
    }

    /// Responses: a request with this method was sent, so the matching
    /// response is shaped by it.
    pub fn expect_response_to(&mut self, method: &str) {
        if self.expect.len() >= MAX_PENDING {
            self.expect.pop_front();
        }
        self.expect.push_back(match method {
            "HEAD" => "HEAD",
            "CONNECT" => "CONNECT",
            _ => "",
        });
    }

    pub fn is_off(&self) -> bool {
        self.state == State::Off
    }

    /// Feed the next in-order piece of the stream.
    pub fn feed(&mut self, chunk: &Chunk, ts: Millis) -> Vec<HttpEvent> {
        let mut out = Vec::new();
        match chunk {
            Chunk::Gap(n) => self.gap(u64::from(*n), ts, &mut out),
            Chunk::Data(d) => self.data(d, ts, &mut out),
        }
        out
    }

    /// The connection closed: a body that runs until close ends here; a
    /// half-received message is reported as ended where it stopped.
    pub fn close(&mut self, ts: Millis) -> Vec<HttpEvent> {
        let mut out = Vec::new();
        match self.state {
            State::UntilClose => self.end(ts, &mut out),
            State::Length(_) | State::Chunked(_) => {
                self.truncated = true;
                self.end(ts, &mut out);
            }
            _ => {}
        }
        self.state = State::Off;
        out
    }

    fn lose(&mut self, why: &str, out: &mut Vec<HttpEvent>) {
        if self.state != State::Off {
            self.state = State::Off;
            self.buf = Vec::new();
            out.push(HttpEvent::Lost(why.to_string()));
        }
    }

    fn gap(&mut self, n: u64, ts: Millis, out: &mut Vec<HttpEvent>) {
        match self.state {
            State::Length(rem) if n <= rem => {
                // Lost bytes inside a body of known length can be skipped.
                self.body_len += n;
                self.truncated = true;
                self.state = State::Length(rem - n);
                if rem == n {
                    self.end(ts, out);
                }
            }
            State::UntilClose => {
                self.body_len += n;
                self.truncated = true;
            }
            State::Off => {}
            // The head buffer at a message boundary with nothing in it:
            // the lost bytes could have been anything. Give up.
            _ => self.lose("bytes missing from the capture", out),
        }
    }

    fn body_bytes(&mut self, b: &[u8]) {
        self.body_len += b.len() as u64;
        let room = PREVIEW_MAX.saturating_sub(self.preview.len());
        self.preview.extend_from_slice(&b[..room.min(b.len())]);
        if b.len() > room {
            self.truncated = true;
        }
    }

    fn end(&mut self, ts: Millis, out: &mut Vec<HttpEvent>) {
        let preview = (!self.preview.is_empty()).then(|| crate::body::preview_text(&self.preview));
        out.push(HttpEvent::End {
            body_len: self.body_len,
            preview,
            truncated: self.truncated,
            ts_ms: ts,
        });
        self.body_len = 0;
        self.preview.clear();
        self.truncated = false;
        self.state = State::Head;
    }

    fn data(&mut self, d: &[u8], ts: Millis, out: &mut Vec<HttpEvent>) {
        // Buffered partial line/head first, then the new bytes. Iterative:
        // every pass consumes input or returns.
        let mut input = std::mem::take(&mut self.buf);
        input.extend_from_slice(d);
        let mut pos = 0;
        while pos < input.len() {
            let rest = &input[pos..];
            match self.state {
                State::Off => return,
                State::UntilClose => {
                    self.body_bytes(rest);
                    return;
                }
                State::Length(rem) => {
                    let take = (rem.min(rest.len() as u64)) as usize;
                    self.body_bytes(&rest[..take]);
                    pos += take;
                    let rem = rem - take as u64;
                    self.state = State::Length(rem);
                    if rem == 0 {
                        self.end(ts, out);
                    }
                }
                State::Chunked(ChunkStep::Data(rem)) => {
                    let take = (rem.min(rest.len() as u64)) as usize;
                    self.body_bytes(&rest[..take]);
                    pos += take;
                    let rem = rem - take as u64;
                    self.state = State::Chunked(if rem == 0 {
                        ChunkStep::DataEnd
                    } else {
                        ChunkStep::Data(rem)
                    });
                }
                State::Head | State::Chunked(_) => {
                    let used = self.parse_line_state(rest, ts, out);
                    if self.state == State::Off {
                        if self.switched {
                            let after = &rest[used.min(rest.len())..];
                            self.leftover = after[..after.len().min(MAX_HEAD)].to_vec();
                        }
                        return;
                    }
                    if used == 0 {
                        let limit = if self.state == State::Head {
                            MAX_HEAD
                        } else {
                            MAX_LINE
                        };
                        if rest.len() >= limit {
                            self.lose("message head too long or not HTTP", out);
                        } else {
                            self.buf = rest.to_vec();
                        }
                        return;
                    }
                    pos += used;
                }
            }
        }
    }

    /// Parse a line-oriented state from `buf`. Returns bytes used (0 =
    /// need more).
    fn parse_line_state(&mut self, buf: &[u8], ts: Millis, out: &mut Vec<HttpEvent>) -> usize {
        match self.state {
            State::Head => self.parse_head(buf, ts, out),
            State::Chunked(ChunkStep::Size) => match httparse::parse_chunk_size(buf) {
                Ok(httparse::Status::Complete((used, size))) => {
                    self.state = State::Chunked(if size == 0 {
                        ChunkStep::Trailers
                    } else {
                        ChunkStep::Data(size)
                    });
                    used
                }
                Ok(httparse::Status::Partial) => 0,
                Err(_) => {
                    self.lose("bad chunk size", out);
                    0
                }
            },
            State::Chunked(ChunkStep::DataEnd) => {
                if buf.len() < 2 {
                    return 0;
                }
                if &buf[..2] != b"\r\n" {
                    self.lose("bad chunk terminator", out);
                    return 0;
                }
                self.state = State::Chunked(ChunkStep::Size);
                2
            }
            State::Chunked(ChunkStep::Trailers) => {
                // Trailer lines until an empty line.
                let Some(nl) = buf.iter().position(|b| *b == b'\n') else {
                    return 0;
                };
                let line = &buf[..nl];
                if line.is_empty() || line == b"\r" {
                    self.end(ts, out);
                }
                nl + 1
            }
            _ => 0,
        }
    }

    fn parse_head(&mut self, buf: &[u8], ts: Millis, out: &mut Vec<HttpEvent>) -> usize {
        let parsed = match parse_message(self.is_request, buf, ts) {
            Ok(p) => p,
            // Obsolete line folding (RFC 9112 5.2: a header value continued
            // on a line that starts with a space or tab) is refused by
            // httparse. Old clients and servers still send it; read the
            // head with each fold replaced by one space, as the RFC
            // allows a recipient to do.
            Err(e) => match unfold_head(buf) {
                Unfold::Done(unfolded, head_len) => {
                    match parse_message(self.is_request, &unfolded, ts) {
                        Ok(Some((_, mut msg))) => {
                            msg.head_bytes = head_len as u64;
                            Some((head_len, msg))
                        }
                        _ => {
                            self.lose(&not_http(self.is_request, &e), out);
                            return 0;
                        }
                    }
                }
                // A fold in a head that has not fully arrived: wait for
                // the rest (bounded by MAX_HEAD in `data`).
                Unfold::NeedMore => None,
                Unfold::NoFold => {
                    self.lose(&not_http(self.is_request, &e), out);
                    return 0;
                }
            },
        };
        let Some((used, mut msg)) = parsed else {
            return 0;
        };
        let te_chunked = header(&msg, "transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let length = header(&msg, "content-length").and_then(|v| v.trim().parse::<u64>().ok());
        msg.chunked = te_chunked;

        if self.is_request {
            self.state = if te_chunked {
                State::Chunked(ChunkStep::Size)
            } else {
                match length {
                    Some(0) | None => State::Head,
                    Some(n) => State::Length(n),
                }
            };
            out.push(HttpEvent::Head(msg));
            if self.state == State::Head {
                self.end(ts, out);
            }
            return used;
        }

        let status = msg.status.unwrap_or(0);
        if (100..200).contains(&status) && status != 101 {
            // Interim response: the final one follows; the request stays
            // pending.
            return used;
        }
        let asked = self.expect.pop_front().unwrap_or("");
        let switched = status == 101 || (asked == "CONNECT" && (200..300).contains(&status));
        self.no_body = asked == "HEAD" || status == 204 || status == 304;
        out.push(HttpEvent::Head(msg));
        if switched {
            self.end(ts, out);
            self.state = State::Off;
            self.switched = true;
            out.push(HttpEvent::Switched);
            return used;
        }
        self.state = if self.no_body {
            State::Head
        } else if te_chunked {
            State::Chunked(ChunkStep::Size)
        } else {
            match length {
                Some(0) => State::Head,
                Some(n) => State::Length(n),
                None => State::UntilClose,
            }
        };
        if self.state == State::Head {
            self.end(ts, out);
        }
        used
    }
}

/// Parse one message head from `buf`: `Ok(None)` when it is not complete
/// yet.
fn parse_message(
    is_request: bool,
    buf: &[u8],
    ts: Millis,
) -> Result<Option<(usize, HttpMessage)>, httparse::Error> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    if is_request {
        let mut req = httparse::Request::new(&mut headers);
        Ok(match req.parse(buf)? {
            httparse::Status::Complete(n) => Some((
                n,
                HttpMessage {
                    is_request: true,
                    method: req.method.map(str::to_string),
                    path: req.path.map(str::to_string),
                    status: None,
                    version: format!("HTTP/1.{}", req.version.unwrap_or(1)),
                    headers: collect_headers(req.headers),
                    body_len: None,
                    ts_ms: ts,
                    head_bytes: n as u64,
                    chunked: false,
                    body_preview: None,
                    body_truncated: false,
                    complete: false,
                    ..HttpMessage::default()
                },
            )),
            httparse::Status::Partial => None,
        })
    } else {
        let mut res = httparse::Response::new(&mut headers);
        Ok(match res.parse(buf)? {
            httparse::Status::Complete(n) => Some((
                n,
                HttpMessage {
                    is_request: false,
                    method: None,
                    path: None,
                    status: res.code,
                    version: format!("HTTP/1.{}", res.version.unwrap_or(1)),
                    headers: collect_headers(res.headers),
                    body_len: None,
                    ts_ms: ts,
                    head_bytes: n as u64,
                    chunked: false,
                    body_preview: None,
                    body_truncated: false,
                    complete: false,
                    ..HttpMessage::default()
                },
            )),
            httparse::Status::Partial => None,
        })
    }
}

fn not_http(is_request: bool, e: &httparse::Error) -> String {
    format!(
        "not an HTTP {} ({e})",
        if is_request { "request" } else { "response" }
    )
}

/// What [`unfold_head`] found.
enum Unfold {
    /// The complete head with its folds replaced by one space each, and
    /// the original head's length.
    Done(Vec<u8>, usize),
    /// A fold in a head whose end (the blank line) has not arrived yet.
    NeedMore,
    /// No obsolete line folding after the first line.
    NoFold,
}

/// Obsolete line folding in a message head: a header line that starts
/// with a space or tab continues the previous one. Returns the head with
/// every fold (the line break plus the whitespace around it) replaced by
/// one space, so httparse can read it.
fn unfold_head(buf: &[u8]) -> Unfold {
    let Some(first) = buf.iter().position(|b| *b == b'\n') else {
        return Unfold::NoFold;
    };
    // The head ends after the first empty line (CRLF CRLF, or bare LF LF).
    let mut end = None;
    let mut fold = false;
    let mut j = first;
    while j < buf.len() {
        if buf[j] == b'\n' {
            match buf.get(j + 1) {
                Some(b'\n') => {
                    end = Some(j + 2);
                    break;
                }
                Some(b'\r') if buf.get(j + 2) == Some(&b'\n') => {
                    end = Some(j + 3);
                    break;
                }
                Some(b' ' | b'\t') => fold = true,
                _ => {}
            }
        }
        j += 1;
    }
    if !fold {
        return Unfold::NoFold;
    }
    let Some(end) = end else {
        return Unfold::NeedMore;
    };
    let head = &buf[..end];
    let folded_at = |lf: usize| lf + 1 < end && matches!(head[lf + 1], b' ' | b'\t');
    let mut out = Vec::with_capacity(end);
    out.extend_from_slice(&head[..=first]);
    let mut j = first + 1;
    while j < end {
        let b = head[j];
        let lf = match b {
            b'\r' if head.get(j + 1) == Some(&b'\n') => Some(j + 1),
            b'\n' => Some(j),
            _ => None,
        };
        if let Some(lf) = lf
            && folded_at(lf)
        {
            let mut k = lf + 1;
            while k < end && matches!(head[k], b' ' | b'\t') {
                k += 1;
            }
            while out.last().is_some_and(|c| matches!(c, b' ' | b'\t')) {
                out.pop();
            }
            out.push(b' ');
            j = k;
            continue;
        }
        out.push(b);
        j += 1;
    }
    Unfold::Done(out, end)
}

fn collect_headers(h: &[httparse::Header<'_>]) -> Vec<(String, String)> {
    h.iter()
        .filter(|h| !h.name.is_empty())
        .map(|h| {
            (
                h.name.to_string(),
                String::from_utf8_lossy(h.value).into_owned(),
            )
        })
        .collect()
}

/// First value of a header, case-insensitive.
pub fn header<'a>(m: &'a HttpMessage, name: &str) -> Option<&'a str> {
    m.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(h: &mut HttpHalf, parts: &[&[u8]]) -> Vec<HttpEvent> {
        let mut out = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            out.extend(h.feed(&Chunk::Data(p.to_vec()), i as u64));
        }
        out
    }

    fn heads(ev: &[HttpEvent]) -> Vec<&HttpMessage> {
        ev.iter()
            .filter_map(|e| match e {
                HttpEvent::Head(m) => Some(m),
                _ => None,
            })
            .collect()
    }

    fn ends(ev: &[HttpEvent]) -> Vec<(u64, Option<String>, bool)> {
        ev.iter()
            .filter_map(|e| match e {
                HttpEvent::End {
                    body_len,
                    preview,
                    truncated,
                    ..
                } => Some((*body_len, preview.clone(), *truncated)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn request_with_body_split_across_segments() {
        let mut h = HttpHalf::requests();
        let ev = feed_all(
            &mut h,
            &[
                b"POST /api/items?x=1 HTT",
                b"P/1.1\r\nHost: localhost:8000\r\nContent-Le",
                b"ngth: 11\r\n\r\nhello",
                b" world",
            ],
        );
        let hs = heads(&ev);
        assert_eq!(hs.len(), 1);
        assert_eq!(hs[0].method.as_deref(), Some("POST"));
        assert_eq!(hs[0].path.as_deref(), Some("/api/items?x=1"));
        assert_eq!(hs[0].version, "HTTP/1.1");
        assert_eq!(header(hs[0], "host"), Some("localhost:8000"));
        assert_eq!(hs[0].ts_ms, 2, "head completes in the third part");
        assert_eq!(
            ends(&ev),
            vec![(11, Some("hello world".to_string()), false)]
        );
    }

    #[test]
    fn pipelined_keep_alive_requests_in_one_segment() {
        let mut h = HttpHalf::requests();
        let ev = feed_all(
            &mut h,
            &[b"GET /a HTTP/1.1\r\nHost: x\r\n\r\nGET /b HTTP/1.1\r\nHost: x\r\n\r\nPOST /c HTTP/1.1\r\nContent-Length: 2\r\n\r\nok"],
        );
        let paths: Vec<_> = heads(&ev).iter().map(|m| m.path.clone().unwrap()).collect();
        assert_eq!(paths, vec!["/a", "/b", "/c"]);
        assert_eq!(ends(&ev).len(), 3);
        assert_eq!(ends(&ev)[2].0, 2);
    }

    #[test]
    fn chunked_response_split_everywhere() {
        let body: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nX-Trailer: t\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n";
        // Byte by byte, and in one piece: same result.
        for split in [1usize, body.len()] {
            let mut h = HttpHalf::responses();
            h.expect_response_to("GET");
            h.expect_response_to("GET");
            let parts: Vec<&[u8]> = body.chunks(split).collect();
            let ev = feed_all(&mut h, &parts);
            let hs = heads(&ev);
            assert_eq!(hs.len(), 2, "split {split}: {ev:?}");
            assert_eq!(hs[0].status, Some(200));
            assert!(hs[0].chunked);
            assert_eq!(hs[1].status, Some(204));
            let e = ends(&ev);
            assert_eq!(e[0], (11, Some("hello world".to_string()), false));
            assert_eq!(e[1].0, 0);
        }
    }

    #[test]
    fn head_and_304_responses_have_no_body_and_interim_is_skipped() {
        let mut h = HttpHalf::responses();
        h.expect_response_to("HEAD");
        h.expect_response_to("GET");
        let ev = feed_all(
            &mut h,
            &[b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nHTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 304 Not Modified\r\nContent-Length: 9\r\n\r\n"],
        );
        let st: Vec<_> = heads(&ev).iter().map(|m| m.status.unwrap()).collect();
        assert_eq!(st, vec![200, 304]);
        assert_eq!(ends(&ev).len(), 2);
    }

    #[test]
    fn body_until_close() {
        let mut h = HttpHalf::responses();
        h.expect_response_to("GET");
        let mut ev = feed_all(&mut h, &[b"HTTP/1.0 200 OK\r\n\r\nsome ", b"data"]);
        assert!(ends(&ev).is_empty());
        ev.extend(h.close(9));
        assert_eq!(ends(&ev), vec![(9, Some("some data".to_string()), false)]);
    }

    #[test]
    fn upgrade_switches_off() {
        let mut h = HttpHalf::responses();
        h.expect_response_to("GET");
        let ev = feed_all(
            &mut h,
            &[b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n\x81\x05hello"],
        );
        assert!(ev.contains(&HttpEvent::Switched));
        assert!(h.is_off());
        assert_eq!(h.take_leftover(), b"\x81\x05hello");
        assert!(h.take_leftover().is_empty());
    }

    #[test]
    fn gap_inside_known_length_body_is_skipped() {
        let mut h = HttpHalf::requests();
        let mut ev = feed_all(
            &mut h,
            &[b"PUT /f HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc"],
        );
        ev.extend(h.feed(&Chunk::Gap(4), 5));
        ev.extend(h.feed(&Chunk::Data(b"xyz".to_vec()), 6));
        ev.extend(h.feed(&Chunk::Data(b"GET / HTTP/1.1\r\n\r\n".to_vec()), 7));
        let e = ends(&ev);
        assert_eq!(e[0], (10, Some("abcxyz".to_string()), true));
        assert_eq!(heads(&ev).len(), 2, "next request still decoded");
    }

    #[test]
    fn gap_in_a_head_loses_sync_once() {
        let mut h = HttpHalf::requests();
        let mut ev = feed_all(&mut h, &[b"GET /a HTTP/1.1\r\nHo"]);
        ev.extend(h.feed(&Chunk::Gap(10), 1));
        ev.extend(h.feed(&Chunk::Gap(10), 2));
        ev.extend(h.feed(&Chunk::Data(b"GET /b HTTP/1.1\r\n\r\n".to_vec()), 3));
        let lost = ev
            .iter()
            .filter(|e| matches!(e, HttpEvent::Lost(_)))
            .count();
        assert_eq!(lost, 1);
        assert!(heads(&ev).is_empty());
    }

    #[test]
    fn large_body_preview_is_bounded() {
        let mut h = HttpHalf::responses();
        h.expect_response_to("GET");
        let mut ev = feed_all(
            &mut h,
            &[b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n"],
        );
        for _ in 0..100 {
            ev.extend(h.feed(&Chunk::Data(vec![b'a'; 1000]), 1));
        }
        let e = ends(&ev);
        assert_eq!(e[0].0, 100_000);
        assert_eq!(e[0].1.as_ref().unwrap().len(), PREVIEW_MAX);
        assert!(e[0].2);
    }

    #[test]
    fn malformed_input_never_panics_and_is_bounded() {
        let samples: [&[u8]; 7] = [
            b"GET / HTTP/1.1\r\nContent-Length: banana\r\n\r\n",
            b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffffffff\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabcXX",
            b"\r\n\r\n\r\n",
            b"GET / HTTP/1.1\r\n\0\0\0\r\n\r\n",
        ];
        for s in samples {
            for is_req in [true, false] {
                let mut h = HttpHalf::new(is_req);
                let _ = feed_all(&mut h, &[s]);
                let _ = h.close(1);
                // Every prefix too.
                for n in 0..s.len() {
                    let mut h = HttpHalf::new(is_req);
                    let _ = feed_all(&mut h, &[&s[..n]]);
                }
            }
        }
        // An endless head is dropped at the bound, not buffered forever.
        let mut h = HttpHalf::requests();
        let mut lost = false;
        let _ = h.feed(&Chunk::Data(b"GET / HTTP/1.1\r\n".to_vec()), 0);
        for _ in 0..100 {
            let ev = h.feed(
                &Chunk::Data(b"X-Long: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n".repeat(50)),
                0,
            );
            lost |= ev.iter().any(|e| matches!(e, HttpEvent::Lost(_)));
            assert!(h.buf.len() <= MAX_HEAD);
        }
        assert!(lost);
        assert!(looks_like_request(b"\r\nGET / HTTP/1.1"));
        assert!(!looks_like_request(b"\x16\x03\x01"));
        assert!(looks_like_response(b"HTTP/1.1 200 OK"));
    }

    #[test]
    fn obsolete_line_folding_is_unfolded_in_requests_and_responses() {
        // A request with folded headers, its body, then a plain request on
        // the same connection: both read, the body counted, no loss.
        let req: &[u8] = b"POST /submit HTTP/1.1\r\nHost: a\r\nX-Folded: one\r\n  two\r\n\tthree\r\nContent-Length: 3\r\n\r\nabcGET /next HTTP/1.1\r\nHost: a\r\n\r\n";
        // Fed whole, and split at every byte (the fold may arrive before
        // the end of the head).
        for split in 0..=req.len() {
            let mut h = HttpHalf::requests();
            let ev = feed_all(&mut h, &[&req[..split], &req[split..]]);
            assert!(
                !ev.iter().any(|e| matches!(e, HttpEvent::Lost(_))),
                "split {split}: {ev:?}"
            );
            let hs = heads(&ev);
            assert_eq!(hs.len(), 2, "split {split}");
            assert_eq!(hs[0].path.as_deref(), Some("/submit"));
            assert_eq!(header(hs[0], "x-folded"), Some("one two three"));
            assert_eq!(header(hs[0], "content-length"), Some("3"));
            assert_eq!(
                Some(hs[0].head_bytes as usize),
                req.windows(3).position(|w| w == b"abc")
            );
            assert_eq!(hs[1].path.as_deref(), Some("/next"));
            let e = ends(&ev);
            assert_eq!(e[0].0, 3);
            assert_eq!(e[0].1.as_deref(), Some("abc"));
        }
        // A response, bare-LF line endings.
        let mut h = HttpHalf::responses();
        h.expect_response_to("GET");
        let ev = feed_all(
            &mut h,
            &[b"HTTP/1.1 400 Bad\nx-amzn-ErrorMessage: The conditional\n request failed\nContent-Length: 2\n\nok"],
        );
        let hs = heads(&ev);
        assert_eq!(hs.len(), 1, "{ev:?}");
        assert_eq!(hs[0].status, Some(400));
        assert_eq!(
            header(hs[0], "x-amzn-errormessage"),
            Some("The conditional request failed")
        );
        assert_eq!(ends(&ev)[0].0, 2);
        // Other garbage after the first line still loses sync.
        let mut h = HttpHalf::requests();
        let ev = feed_all(&mut h, &[b"GET / HTTP/1.1\r\nbad header\r\n\r\n"]);
        assert!(ev.iter().any(|e| matches!(e, HttpEvent::Lost(_))));
    }
}
