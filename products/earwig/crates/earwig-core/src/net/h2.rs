//! HTTP/2 (RFC 9113) decoding of both directions of one connection, for
//! a passive observer: the connection preface, frames, HPACK header
//! blocks with their CONTINUATIONs, padding and priority, DATA, trailers,
//! RST_STREAM, GOAWAY and server push.
//!
//! Feed each direction's bytes in order with [`H2Conn::feed`]; get
//! [`H2Event`]s back, one per header block, DATA frame, reset or GOAWAY.
//! Everything is bounded: frames other than DATA larger than
//! [`MAX_FRAME`] and header blocks larger than [`MAX_HEADER_BLOCK`] are
//! not buffered (large DATA frames are passed through in pieces), and at
//! most [`MAX_STREAMS`] streams are tracked. A direction that stops
//! making sense is reported once with [`H2Event::Lost`] and then ignored.
//!
//! An observer that joins a connection mid-stream ([`H2Conn::mid_stream`])
//! does not know the HPACK dynamic tables: header fields that refer to
//! entries it never saw are counted as unknown, never guessed (see
//! [`super::hpack`]).

use std::collections::BTreeMap;

use super::hpack::{self, HeaderBlock};

/// What a client sends first on a prior-knowledge or upgraded connection.
pub const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// Largest non-DATA frame buffered; larger ones end decoding of that
/// direction. DATA frames of any size are passed through in pieces.
pub const MAX_FRAME: usize = 256 * 1024;
/// Largest header block (HEADERS + CONTINUATIONs) kept for decoding;
/// a larger one is skipped and the HPACK table marked out of sync.
pub const MAX_HEADER_BLOCK: usize = 256 * 1024;
/// Streams tracked at once; the oldest is forgotten first.
pub const MAX_STREAMS: usize = 1024;

const DATA: u8 = 0;
const HEADERS: u8 = 1;
const PRIORITY: u8 = 2;
const RST_STREAM: u8 = 3;
const SETTINGS: u8 = 4;
const PUSH_PROMISE: u8 = 5;
const PING: u8 = 6;
const GOAWAY: u8 = 7;
const WINDOW_UPDATE: u8 = 8;
const CONTINUATION: u8 = 9;

const END_STREAM: u8 = 0x1;
const ACK: u8 = 0x1;
const END_HEADERS: u8 = 0x4;
const PADDED: u8 = 0x8;
const PRIORITY_FLAG: u8 = 0x20;

/// Does a client's first data start with the HTTP/2 connection preface?
pub fn looks_like_preface(b: &[u8]) -> bool {
    let n = b.len().min(PREFACE.len());
    n >= 14 && b[..n] == PREFACE[..n]
}

/// A frame header (9 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub len: usize,
    pub kind: u8,
    pub flags: u8,
    pub stream: u32,
}

/// Parse a frame header from the first 9 bytes.
pub fn frame_header(b: &[u8]) -> Option<FrameHeader> {
    let h = b.get(..9)?;
    Some(FrameHeader {
        len: (usize::from(h[0]) << 16) | (usize::from(h[1]) << 8) | usize::from(h[2]),
        kind: h[3],
        flags: h[4],
        stream: u32::from_be_bytes([h[5], h[6], h[7], h[8]]) & 0x7fff_ffff,
    })
}

/// Is this a frame header a real peer could plausibly send (default
/// maximum frame size, known type, stream id rules)?
fn plausible(h: &FrameHeader) -> bool {
    if h.len > 16_384 {
        return false;
    }
    match h.kind {
        DATA | HEADERS | CONTINUATION | PUSH_PROMISE => h.stream != 0,
        PRIORITY => h.stream != 0 && h.len == 5,
        RST_STREAM => h.stream != 0 && h.len == 4,
        SETTINGS => {
            h.stream == 0
                && h.len.is_multiple_of(6)
                && h.flags & !ACK == 0
                && (h.flags != ACK || h.len == 0)
        }
        PING => h.stream == 0 && h.len == 8,
        GOAWAY => h.stream == 0 && h.len >= 8,
        WINDOW_UPDATE => h.len == 4,
        _ => false,
    }
}

/// Do these bytes (the first seen on a connection joined mid-stream) look
/// like a sequence of HTTP/2 frames? Every complete frame and a trailing
/// partial header must be plausible, and there must be at least one.
pub fn looks_like_frames(b: &[u8]) -> bool {
    let mut pos = 0;
    let mut seen = 0;
    while let Some(h) = frame_header(&b[pos..]) {
        if !plausible(&h) {
            return false;
        }
        seen += 1;
        pos += 9 + h.len;
        if pos >= b.len() {
            break;
        }
    }
    seen > 0
}

/// What a header block is, from where it falls in its stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadersKind {
    /// A client's request headers.
    Request,
    /// A server's final response headers.
    Response,
    /// A 1xx response before the final one.
    Informational,
    /// Headers after the body, from either side (gRPC status lives here).
    Trailers,
    /// The request of a server push (PUSH_PROMISE); `stream` is the
    /// promised stream.
    Promise,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum H2Event {
    Headers {
        stream: u32,
        from_client: bool,
        kind: HeadersKind,
        block: HeaderBlock,
        end_stream: bool,
        /// Frame bytes of the block, headers included.
        wire_len: usize,
    },
    /// DATA, padding removed. A large frame may arrive as several pieces;
    /// `end_stream` is set on the last.
    Data {
        stream: u32,
        from_client: bool,
        data: Vec<u8>,
        end_stream: bool,
        wire_len: usize,
    },
    Reset {
        stream: u32,
        from_client: bool,
        code: u32,
    },
    GoAway {
        from_client: bool,
        last_stream: u32,
        code: u32,
        debug: String,
    },
    /// Decoding of this direction stopped for good.
    Lost { from_client: bool, why: String },
}

/// RFC 9113 §7 error code names.
pub fn error_name(code: u32) -> &'static str {
    match code {
        0x0 => "NO_ERROR",
        0x1 => "PROTOCOL_ERROR",
        0x2 => "INTERNAL_ERROR",
        0x3 => "FLOW_CONTROL_ERROR",
        0x4 => "SETTINGS_TIMEOUT",
        0x5 => "STREAM_CLOSED",
        0x6 => "FRAME_SIZE_ERROR",
        0x7 => "REFUSED_STREAM",
        0x8 => "CANCEL",
        0x9 => "COMPRESSION_ERROR",
        0xa => "CONNECT_ERROR",
        0xb => "ENHANCE_YOUR_CALM",
        0xc => "INADEQUATE_SECURITY",
        0xd => "HTTP_1_1_REQUIRED",
        _ => "unknown error",
    }
}

#[derive(Debug)]
struct Pending {
    stream: u32,
    /// For PUSH_PROMISE: the promised stream.
    promised: Option<u32>,
    block: Vec<u8>,
    /// The block grew past [`MAX_HEADER_BLOCK`] and was dropped.
    too_large: bool,
    end_stream: bool,
    wire_len: usize,
}

/// A DATA frame too large to buffer, passed through as it arrives.
#[derive(Debug)]
struct BigData {
    stream: u32,
    /// Payload bytes of the frame still to come (data and padding).
    left: usize,
    /// Of those, padding at the end.
    pad: usize,
    end_stream: bool,
}

#[derive(Debug)]
struct Side {
    from_client: bool,
    buf: Vec<u8>,
    /// Client only: bytes of the preface still expected.
    preface: usize,
    hpack: hpack::Decoder,
    pending: Option<Pending>,
    big: Option<BigData>,
    off: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct StreamState {
    request_seen: bool,
    final_response: bool,
    client_done: bool,
    server_done: bool,
}

/// Both directions of one HTTP/2 connection.
#[derive(Debug)]
pub struct H2Conn {
    client: Side,
    server: Side,
    streams: BTreeMap<u32, StreamState>,
}

impl H2Conn {
    /// A connection seen from its start: the client's bytes begin with
    /// the preface.
    pub fn new() -> H2Conn {
        H2Conn::with(PREFACE.len(), false)
    }

    /// After an HTTP/1.1 `Upgrade: h2c` (101): the server speaks HTTP/2
    /// at once and the client sends the preface next. Stream 1 is the
    /// upgraded request, already sent; its response comes on stream 1.
    pub fn upgraded() -> H2Conn {
        let mut c = H2Conn::new();
        c.streams.insert(
            1,
            StreamState {
                request_seen: true,
                client_done: true,
                ..Default::default()
            },
        );
        c
    }

    /// A connection joined mid-stream at a frame boundary: no preface,
    /// unknown HPACK tables.
    pub fn mid_stream() -> H2Conn {
        H2Conn::with(0, true)
    }

    fn with(preface: usize, mid: bool) -> H2Conn {
        let hp = || {
            if mid {
                hpack::Decoder::mid_stream()
            } else {
                hpack::Decoder::new()
            }
        };
        let side = |from_client: bool, preface: usize| Side {
            from_client,
            buf: Vec::new(),
            preface,
            hpack: hp(),
            pending: None,
            big: None,
            off: false,
        };
        H2Conn {
            client: side(true, preface),
            server: side(false, 0),
            streams: BTreeMap::new(),
        }
    }

    /// Both directions have stopped decoding.
    pub fn is_off(&self) -> bool {
        self.client.off && self.server.off
    }

    /// Streams currently tracked.
    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    /// Bytes buffered for incomplete frames, both directions.
    pub fn buffered(&self) -> usize {
        self.client.buf.len()
            + self.server.buf.len()
            + [&self.client.pending, &self.server.pending]
                .iter()
                .filter_map(|p| p.as_ref().map(|p| p.block.len()))
                .sum::<usize>()
    }

    /// Bytes were lost from one direction (a capture gap): it cannot be
    /// resynchronised.
    pub fn gap(&mut self, from_client: bool) -> Vec<H2Event> {
        let mut out = Vec::new();
        let side = if from_client {
            &mut self.client
        } else {
            &mut self.server
        };
        lose(side, "bytes missing from the capture", &mut out);
        out
    }

    /// Feed the next in-order bytes of one direction.
    pub fn feed(&mut self, from_client: bool, data: &[u8]) -> Vec<H2Event> {
        let mut out = Vec::new();
        let (side, streams) = if from_client {
            (&mut self.client, &mut self.streams)
        } else {
            (&mut self.server, &mut self.streams)
        };
        if side.off {
            return out;
        }
        side.buf.extend_from_slice(data);
        let buf = std::mem::take(&mut side.buf);
        let mut pos = 0;
        while pos < buf.len() && !side.off {
            let used = step(side, streams, &buf[pos..], &mut out);
            if used == 0 {
                break;
            }
            pos += used;
        }
        if !side.off {
            side.buf = buf[pos..].to_vec();
        }
        // Bound the stream table: forget the oldest streams.
        while streams.len() > MAX_STREAMS {
            if let Some((&k, _)) = streams.iter().next() {
                streams.remove(&k);
            }
        }
        out
    }
}

impl Default for H2Conn {
    fn default() -> Self {
        H2Conn::new()
    }
}

fn lose(side: &mut Side, why: &str, out: &mut Vec<H2Event>) {
    if !side.off {
        side.off = true;
        side.buf = Vec::new();
        side.pending = None;
        side.big = None;
        out.push(H2Event::Lost {
            from_client: side.from_client,
            why: why.to_string(),
        });
    }
}

/// Consume what can be consumed from the front of `b`; 0 = need more.
fn step(
    side: &mut Side,
    streams: &mut BTreeMap<u32, StreamState>,
    b: &[u8],
    out: &mut Vec<H2Event>,
) -> usize {
    if side.preface > 0 {
        let start = PREFACE.len() - side.preface;
        let n = side.preface.min(b.len());
        if b[..n] != PREFACE[start..start + n] {
            lose(side, "no HTTP/2 connection preface", out);
            return 0;
        }
        side.preface -= n;
        return n;
    }
    if let Some(big) = &mut side.big {
        let take = big.left.min(b.len());
        let data_left = big.left.saturating_sub(big.pad);
        let data_n = take.min(data_left);
        big.left -= take;
        let done = big.left == 0;
        let ev = H2Event::Data {
            stream: big.stream,
            from_client: side.from_client,
            data: b[..data_n].to_vec(),
            end_stream: done && big.end_stream,
            wire_len: take,
        };
        let (stream, end) = (big.stream, done && big.end_stream);
        if data_n > 0 || done {
            out.push(ev);
        }
        if done {
            side.big = None;
            if end {
                end_of(streams, stream, side.from_client);
            }
        }
        return take;
    }
    let Some(h) = frame_header(b) else {
        return 0;
    };
    if h.kind == DATA && h.len > MAX_FRAME && side.pending.is_none() {
        // Too large to buffer: pass it through as it arrives.
        let padded = h.flags & PADDED != 0;
        let Some(pad) = (if padded { b.get(9).copied() } else { Some(0) }) else {
            return 0;
        };
        let header = 9 + usize::from(padded);
        let payload = h.len - usize::from(padded);
        if usize::from(pad) > payload {
            lose(side, "DATA padding longer than the frame", out);
            return 0;
        }
        if h.stream == 0 {
            lose(side, "DATA on stream 0", out);
            return 0;
        }
        side.big = Some(BigData {
            stream: h.stream,
            left: payload,
            pad: usize::from(pad),
            end_stream: h.flags & END_STREAM != 0,
        });
        return header;
    }
    if h.len > MAX_FRAME {
        lose(side, &format!("frame of {} bytes", h.len), out);
        return 0;
    }
    if b.len() < 9 + h.len {
        return 0;
    }
    on_frame(side, streams, &h, &b[9..9 + h.len], out);
    9 + h.len
}

fn end_of(streams: &mut BTreeMap<u32, StreamState>, stream: u32, from_client: bool) {
    if let Some(st) = streams.get_mut(&stream) {
        if from_client {
            st.client_done = true;
        } else {
            st.server_done = true;
        }
        if st.client_done && st.server_done {
            streams.remove(&stream);
        }
    }
}

/// Remove padding (and HEADERS priority fields) from a payload.
fn unpad(h: &FrameHeader, p: &[u8], priority: bool) -> Option<Vec<u8>> {
    let mut start = 0;
    let mut pad = 0;
    if h.flags & PADDED != 0 {
        pad = usize::from(*p.first()?);
        start = 1;
    }
    if priority && h.flags & PRIORITY_FLAG != 0 {
        start += 5;
    }
    let end = p.len().checked_sub(pad)?;
    if start > end {
        return None;
    }
    Some(p[start..end].to_vec())
}

fn on_frame(
    side: &mut Side,
    streams: &mut BTreeMap<u32, StreamState>,
    h: &FrameHeader,
    p: &[u8],
    out: &mut Vec<H2Event>,
) {
    let from_client = side.from_client;
    if side.pending.is_some()
        && (h.kind != CONTINUATION || side.pending.as_ref().map(|x| x.stream) != Some(h.stream))
    {
        lose(
            side,
            "header block interrupted (expected CONTINUATION)",
            out,
        );
        return;
    }
    match h.kind {
        DATA => {
            if h.stream == 0 {
                lose(side, "DATA on stream 0", out);
                return;
            }
            let Some(data) = unpad(h, p, false) else {
                lose(side, "DATA padding longer than the frame", out);
                return;
            };
            let end_stream = h.flags & END_STREAM != 0;
            out.push(H2Event::Data {
                stream: h.stream,
                from_client,
                data,
                end_stream,
                wire_len: 9 + h.len,
            });
            if end_stream {
                end_of(streams, h.stream, from_client);
            }
        }
        HEADERS | PUSH_PROMISE => {
            if h.stream == 0 {
                lose(side, "header block on stream 0", out);
                return;
            }
            let Some(mut frag) = unpad(h, p, h.kind == HEADERS) else {
                lose(side, "bad padding in a header block", out);
                return;
            };
            let mut promised = None;
            if h.kind == PUSH_PROMISE {
                if from_client || frag.len() < 4 {
                    lose(side, "bad PUSH_PROMISE", out);
                    return;
                }
                promised =
                    Some(u32::from_be_bytes([frag[0], frag[1], frag[2], frag[3]]) & 0x7fff_ffff);
                frag.drain(..4);
            }
            let pending = Pending {
                stream: h.stream,
                promised,
                too_large: frag.len() > MAX_HEADER_BLOCK,
                block: if frag.len() > MAX_HEADER_BLOCK {
                    Vec::new()
                } else {
                    frag
                },
                end_stream: h.kind == HEADERS && h.flags & END_STREAM != 0,
                wire_len: 9 + h.len,
            };
            if h.flags & END_HEADERS != 0 {
                header_block(side, streams, pending, out);
            } else {
                side.pending = Some(pending);
            }
        }
        CONTINUATION => {
            let Some(mut pending) = side.pending.take() else {
                lose(side, "CONTINUATION without a header block", out);
                return;
            };
            pending.wire_len += 9 + h.len;
            if !pending.too_large && pending.block.len() + p.len() <= MAX_HEADER_BLOCK {
                pending.block.extend_from_slice(p);
            } else {
                pending.too_large = true;
                pending.block = Vec::new();
            }
            if h.flags & END_HEADERS != 0 {
                header_block(side, streams, pending, out);
            } else {
                side.pending = Some(pending);
            }
        }
        RST_STREAM if p.len() == 4 => {
            let code = u32::from_be_bytes([p[0], p[1], p[2], p[3]]);
            out.push(H2Event::Reset {
                stream: h.stream,
                from_client,
                code,
            });
            streams.remove(&h.stream);
        }
        GOAWAY if p.len() >= 8 => {
            let last_stream = u32::from_be_bytes([p[0], p[1], p[2], p[3]]) & 0x7fff_ffff;
            let code = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
            let debug = super::http::printable(&p[8..p.len().min(8 + 256)]);
            out.push(H2Event::GoAway {
                from_client,
                last_stream,
                code,
                debug,
            });
        }
        RST_STREAM | GOAWAY => lose(side, "malformed RST_STREAM or GOAWAY", out),
        // Flow control, settings, liveness and unknown extension frames
        // carry nothing to show. (HEADER_TABLE_SIZE in SETTINGS only
        // bounds the peer's table; the size the encoder uses arrives as an
        // HPACK size update, which the decoder follows.)
        SETTINGS | PING | WINDOW_UPDATE | PRIORITY => {}
        _ => {}
    }
}

fn status_of(block: &HeaderBlock) -> Option<u16> {
    block
        .fields
        .iter()
        .find(|(k, _)| k == ":status")
        .and_then(|(_, v)| v.parse().ok())
}

fn header_block(
    side: &mut Side,
    streams: &mut BTreeMap<u32, StreamState>,
    p: Pending,
    out: &mut Vec<H2Event>,
) {
    let block = if p.too_large {
        // Its insertions into the table are unknown now.
        side.hpack.lose_sync();
        HeaderBlock {
            fields: Vec::new(),
            unknown: 1,
            error: Some(format!("header block larger than {MAX_HEADER_BLOCK} bytes")),
        }
    } else {
        side.hpack.decode(&p.block)
    };
    let from_client = side.from_client;
    if let Some(promised) = p.promised {
        streams.insert(
            promised,
            StreamState {
                request_seen: true,
                client_done: true,
                ..Default::default()
            },
        );
        out.push(H2Event::Headers {
            stream: promised,
            from_client: false,
            kind: HeadersKind::Promise,
            block,
            end_stream: false,
            wire_len: p.wire_len,
        });
        return;
    }
    let st = streams.entry(p.stream).or_default();
    let kind = if from_client {
        if st.request_seen {
            HeadersKind::Trailers
        } else {
            st.request_seen = true;
            HeadersKind::Request
        }
    } else if st.final_response {
        HeadersKind::Trailers
    } else {
        match status_of(&block) {
            Some(s) if (100..200).contains(&s) => HeadersKind::Informational,
            _ => {
                st.final_response = true;
                HeadersKind::Response
            }
        }
    };
    out.push(H2Event::Headers {
        stream: p.stream,
        from_client,
        kind,
        block,
        end_stream: p.end_stream,
        wire_len: p.wire_len,
    });
    if p.end_stream {
        end_of(streams, p.stream, from_client);
    }
}

#[cfg(test)]
pub(crate) mod build {
    //! Building HTTP/2 frames for tests (here, in capture and the proxy).

    pub(crate) use super::PREFACE;
    use crate::net::hpack::encode;

    pub(crate) fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
        let len = payload.len();
        let mut f = vec![(len >> 16) as u8, (len >> 8) as u8, len as u8, kind, flags];
        f.extend_from_slice(&stream.to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    pub(crate) fn settings() -> Vec<u8> {
        frame(4, 0, 0, &[])
    }

    pub(crate) fn settings_ack() -> Vec<u8> {
        frame(4, 1, 0, &[])
    }

    /// HEADERS with END_HEADERS (and END_STREAM when `end`), fields as
    /// Huffman literals with incremental indexing.
    pub(crate) fn headers(stream: u32, fields: &[(&str, &str)], end: bool) -> Vec<u8> {
        frame(1, 0x4 | u8::from(end), stream, &encode::block(fields))
    }

    pub(crate) fn data(stream: u32, d: &[u8], end: bool) -> Vec<u8> {
        frame(0, u8::from(end), stream, d)
    }

    pub(crate) fn rst(stream: u32, code: u32) -> Vec<u8> {
        frame(3, 0, stream, &code.to_be_bytes())
    }

    pub(crate) fn goaway(last: u32, code: u32) -> Vec<u8> {
        let mut p = last.to_be_bytes().to_vec();
        p.extend_from_slice(&code.to_be_bytes());
        frame(7, 0, 0, &p)
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;
    use crate::net::hpack::encode;

    fn get<'a>(b: &'a HeaderBlock, name: &str) -> Option<&'a str> {
        b.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn headers_of(ev: &[H2Event]) -> Vec<(u32, bool, HeadersKind, HeaderBlock, bool)> {
        ev.iter()
            .filter_map(|e| match e {
                H2Event::Headers {
                    stream,
                    from_client,
                    kind,
                    block,
                    end_stream,
                    ..
                } => Some((*stream, *from_client, *kind, block.clone(), *end_stream)),
                _ => None,
            })
            .collect()
    }

    fn data_of(ev: &[H2Event], stream: u32, client: bool) -> Vec<u8> {
        ev.iter()
            .filter_map(|e| match e {
                H2Event::Data {
                    stream: s,
                    from_client,
                    data,
                    ..
                } if *s == stream && *from_client == client => Some(data.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn req(path: &str) -> Vec<(&'static str, String)> {
        vec![
            (":method", "POST".into()),
            (":scheme", "http".into()),
            (":authority", "localhost:50051".into()),
            (":path", path.into()),
        ]
    }

    fn as_refs<'a>(v: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
        v.iter().map(|(a, b)| (*a, b.as_str())).collect()
    }

    /// Feed in pieces of `split` bytes.
    fn feed_split(c: &mut H2Conn, client: bool, bytes: &[u8], split: usize) -> Vec<H2Event> {
        bytes
            .chunks(split.max(1))
            .flat_map(|p| c.feed(client, p))
            .collect()
    }

    #[test]
    fn multiplexed_streams_with_bodies_and_trailers_any_split() {
        let mut client = PREFACE.to_vec();
        client.extend(settings());
        client.extend(headers(1, &as_refs(&req("/a")), false));
        client.extend(headers(3, &as_refs(&req("/b")), true));
        client.extend(data(1, b"hello ", false));
        client.extend(data(1, b"world", true));
        let mut server = settings();
        server.extend(settings_ack());
        server.extend(headers(3, &[(":status", "404")], true));
        server.extend(headers(
            1,
            &[(":status", "200"), ("content-type", "text/plain")],
            false,
        ));
        server.extend(data(1, b"ok", false));
        server.extend(headers(1, &[("x-trailer", "done")], true));
        for split in [1usize, 7, 100_000] {
            let mut c = H2Conn::new();
            let mut ev = feed_split(&mut c, true, &client, split);
            ev.extend(feed_split(&mut c, false, &server, split));
            let hs = headers_of(&ev);
            assert_eq!(hs.len(), 5, "split {split}: {ev:?}");
            assert_eq!((hs[0].0, hs[0].2), (1, HeadersKind::Request));
            assert_eq!(get(&hs[0].3, ":path"), Some("/a"));
            assert_eq!((hs[1].0, hs[1].2, hs[1].4), (3, HeadersKind::Request, true));
            assert_eq!((hs[2].0, hs[2].2), (3, HeadersKind::Response));
            assert_eq!(get(&hs[2].3, ":status"), Some("404"));
            assert_eq!((hs[3].0, hs[3].2), (1, HeadersKind::Response));
            assert_eq!(
                (hs[4].0, hs[4].2, hs[4].4),
                (1, HeadersKind::Trailers, true)
            );
            assert_eq!(get(&hs[4].3, "x-trailer"), Some("done"));
            assert_eq!(data_of(&ev, 1, true), b"hello world");
            assert_eq!(data_of(&ev, 1, false), b"ok");
            // Dynamic table entries are reused by later blocks.
            assert!(hs.iter().all(|h| h.3.complete()));
            assert_eq!(c.stream_count(), 0, "both streams ended");
            assert_eq!(c.buffered(), 0);
        }
    }

    #[test]
    fn continuation_padding_and_priority() {
        let block = encode::block(&as_refs(&req("/continued")));
        let (a, b) = block.split_at(block.len() / 2);
        // HEADERS: padded (3 bytes of padding) with priority, no END_HEADERS.
        let mut p = vec![3u8];
        p.extend_from_slice(&[0, 0, 0, 0, 16]);
        p.extend_from_slice(a);
        p.extend_from_slice(&[0, 0, 0]);
        let mut client = PREFACE.to_vec();
        client.extend(frame(1, 0x8 | 0x20, 1, &p));
        client.extend(frame(9, 0x4, 1, b));
        // Padded DATA.
        let mut d = vec![2u8];
        d.extend_from_slice(b"body");
        d.extend_from_slice(&[0, 0]);
        client.extend(frame(0, 0x8 | 0x1, 1, &d));
        let mut c = H2Conn::new();
        let ev = c.feed(true, &client);
        let hs = headers_of(&ev);
        assert_eq!(hs.len(), 1, "{ev:?}");
        assert_eq!(get(&hs[0].3, ":path"), Some("/continued"));
        assert_eq!(data_of(&ev, 1, true), b"body");
        // Something other than CONTINUATION in the middle of a block.
        let mut c = H2Conn::new();
        let mut bad = PREFACE.to_vec();
        bad.extend(frame(1, 0, 1, a));
        bad.extend(data(1, b"x", false));
        let ev = c.feed(true, &bad);
        assert!(matches!(ev.last(), Some(H2Event::Lost { .. })));
    }

    #[test]
    fn reset_goaway_informational_and_push() {
        let mut c = H2Conn::new();
        let mut client = PREFACE.to_vec();
        client.extend(headers(1, &as_refs(&req("/x")), true));
        client.extend(headers(3, &as_refs(&req("/y")), true));
        client.extend(rst(3, 8));
        let ev = c.feed(true, &client);
        assert!(ev.contains(&H2Event::Reset {
            stream: 3,
            from_client: true,
            code: 8
        }));
        let mut server = headers(1, &[(":status", "103"), ("link", "</s.css>")], false);
        let mut promise = 2u32.to_be_bytes().to_vec();
        promise.extend(encode::block(&[
            (":method", "GET"),
            (":path", "/pushed.css"),
        ]));
        server.extend(frame(5, 0x4, 1, &promise));
        server.extend(headers(1, &[(":status", "200")], true));
        server.extend(headers(2, &[(":status", "200")], true));
        server.extend(goaway(3, 0));
        let ev = c.feed(false, &server);
        let hs = headers_of(&ev);
        let kinds: Vec<_> = hs.iter().map(|h| (h.0, h.2)).collect();
        assert_eq!(
            kinds,
            vec![
                (1, HeadersKind::Informational),
                (2, HeadersKind::Promise),
                (1, HeadersKind::Response),
                (2, HeadersKind::Response)
            ]
        );
        assert_eq!(get(&hs[1].3, ":path"), Some("/pushed.css"));
        assert!(matches!(
            ev.last(),
            Some(H2Event::GoAway {
                last_stream: 3,
                code: 0,
                ..
            })
        ));
        assert_eq!(error_name(8), "CANCEL");
    }

    #[test]
    fn mid_stream_join_degrades_instead_of_guessing() {
        // Frames from the middle of a connection: the server's first
        // HEADERS refers to dynamic entries earwig never saw.
        let mut blk = Vec::new();
        encode::indexed(&mut blk, 8); // :status 200
        encode::indexed(&mut blk, 63); // unknown dynamic entry
        encode::literal_indexed(&mut blk, "content-type", "application/grpc", false);
        let mut server = frame(1, 0x4, 5, &blk);
        server.extend(data(5, b"\x00\x00\x00\x00\x00", false));
        assert!(looks_like_frames(&server));
        assert!(!looks_like_frames(b"GET / HTTP/1.1\r\n\r\n"));
        assert!(!looks_like_frames(b"\x16\x03\x01\x02\x00"));
        assert!(!looks_like_frames(b""));
        let mut c = H2Conn::mid_stream();
        let ev = c.feed(false, &server);
        let hs = headers_of(&ev);
        assert_eq!(hs.len(), 1);
        assert_eq!(hs[0].2, HeadersKind::Response);
        assert_eq!(hs[0].3.unknown, 1);
        assert_eq!(get(&hs[0].3, ":status"), Some("200"));
        assert_eq!(get(&hs[0].3, "content-type"), Some("application/grpc"));
        // The entry just added is known; older ones are not.
        let mut blk = Vec::new();
        encode::indexed(&mut blk, 62);
        encode::indexed(&mut blk, 64);
        let ev = c.feed(false, &frame(1, 0x5, 5, &blk));
        let hs = headers_of(&ev);
        assert_eq!(hs[0].2, HeadersKind::Trailers);
        assert_eq!(hs[0].3.fields.len(), 1);
        assert_eq!(hs[0].3.unknown, 1);
    }

    #[test]
    fn large_data_frames_stream_through_and_big_blocks_are_skipped() {
        let mut c = H2Conn::new();
        let body = vec![b'z'; MAX_FRAME + 10_000];
        let mut client = PREFACE.to_vec();
        client.extend(headers(1, &as_refs(&req("/upload")), false));
        // Padded, end-stream, larger than MAX_FRAME.
        let mut p = vec![4u8];
        p.extend_from_slice(&body);
        p.extend_from_slice(&[0; 4]);
        client.extend(frame(0, 0x9, 1, &p));
        let mut ev = Vec::new();
        for piece in client.chunks(1000) {
            ev.extend(c.feed(true, piece));
            assert!(c.buffered() < 2 * MAX_FRAME);
        }
        assert_eq!(data_of(&ev, 1, true).len(), body.len());
        assert!(ev.iter().any(|e| matches!(
            e,
            H2Event::Data {
                end_stream: true,
                ..
            }
        )));
        // A header block over the limit is skipped; the table is out of
        // sync but decoding goes on.
        let mut c = H2Conn::new();
        let huge = "v".repeat(40_000);
        let fields: Vec<(&str, &str)> = (0..8).map(|_| ("x-big", huge.as_str())).collect();
        let blk = encode::block(&fields);
        let mut client = PREFACE.to_vec();
        let chunks: Vec<&[u8]> = blk.chunks(16_000).collect();
        for (i, ch) in chunks.iter().enumerate() {
            let last = i + 1 == chunks.len();
            let kind = if i == 0 { 1 } else { 9 };
            client.extend(frame(kind, if last { 0x4 } else { 0 }, 1, ch));
        }
        client.extend(headers(3, &as_refs(&req("/after")), true));
        let ev = c.feed(true, &client);
        let hs = headers_of(&ev);
        assert_eq!(
            hs.len(),
            2,
            "{:?}",
            hs.iter().map(|h| h.0).collect::<Vec<_>>()
        );
        assert!(hs[0].3.error.is_some());
        assert_eq!(get(&hs[1].3, ":path"), Some("/after"));
    }

    #[test]
    fn malformed_truncated_and_oversized_input_never_panics() {
        let mut good = PREFACE.to_vec();
        good.extend(headers(1, &as_refs(&req("/a")), false));
        good.extend(data(1, b"abc", true));
        let samples: Vec<Vec<u8>> = vec![
            good.clone(),
            b"PRI * HTTP/1.1\r\n\r\n".to_vec(),
            [PREFACE, &frame(0, 0x8, 1, &[200, 1, 2])].concat(), // pad > len
            [PREFACE, &frame(1, 0x8, 1, &[])].concat(),          // pad byte missing
            [PREFACE, &frame(9, 0x4, 1, b"zz")].concat(),        // stray CONTINUATION
            [PREFACE, &frame(5, 0x4, 1, b"\x00")].concat(),      // client PUSH_PROMISE
            [PREFACE, &frame(3, 0, 1, b"\x00")].concat(),        // short RST
            [PREFACE, &frame(7, 0, 0, b"\x00")].concat(),        // short GOAWAY
            [PREFACE, &frame(1, 0x4, 0, b"\x82")].concat(),      // HEADERS on 0
            [PREFACE, &[0xff, 0xff, 0xff, 1, 0, 0, 0, 0, 1][..]].concat(), // 16 MiB HEADERS
            [PREFACE, &frame(1, 0x4, 1, &[0xff; 40])].concat(),  // garbage HPACK
            (0..=255).collect(),
        ];
        for s in &samples {
            for n in 0..=s.len() {
                for client in [true, false] {
                    let mut c = H2Conn::new();
                    let _ = c.feed(client, &s[..n]);
                    let _ = c.feed(client, &s[n..]);
                    assert!(c.buffered() <= MAX_FRAME + 9 + s.len());
                    let mut c = H2Conn::mid_stream();
                    let _ = c.feed(client, &s[..n]);
                }
            }
        }
        // A frame header announcing 16 MiB of HEADERS is refused, not buffered.
        let mut c = H2Conn::new();
        let ev = c.feed(true, &samples[9]);
        assert!(matches!(ev.last(), Some(H2Event::Lost { .. })));
        assert!(
            c.feed(true, &[0u8; 1000]).is_empty(),
            "lost once, then quiet"
        );
        // Many streams opened and never finished stay bounded.
        let mut c = H2Conn::new();
        let mut all = PREFACE.to_vec();
        for i in 0..(MAX_STREAMS as u32 + 500) {
            all.extend(headers(2 * i + 1, &as_refs(&req("/s")), false));
        }
        let _ = c.feed(true, &all);
        assert!(c.stream_count() <= MAX_STREAMS);
        // A gap ends a direction.
        let ev = c.gap(false);
        assert!(matches!(
            ev[0],
            H2Event::Lost {
                from_client: false,
                ..
            }
        ));
        assert!(looks_like_preface(PREFACE));
        assert!(!looks_like_preface(b"GET / HTTP/1.1"));
    }
}
