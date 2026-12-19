//! gRPC over HTTP/2: recognising calls, splitting the length-prefixed
//! messages out of a stream's DATA, the status from the trailers, and a
//! schema-less look at each message ([`super::protobuf`]).
//!
//! A message is a 1-byte compressed flag, a 4-byte big-endian length and
//! the bytes; messages span DATA frames freely. Only the first
//! [`MAX_MESSAGES`] messages each way are kept (all are counted), and of
//! each only [`MAX_KEEP`] bytes, so a long stream costs bounded memory.
//! gzip-compressed messages are inflated (to at most [`MAX_INFLATE`]
//! bytes) when the whole message was kept; other encodings are shown as
//! compressed with their sizes.

use std::io::Read;

use super::protobuf;
use crate::model::{GrpcMessage, Millis};

/// Messages kept per direction of a call.
pub const MAX_MESSAGES: usize = 16;
/// Bytes of one message kept for decoding.
pub const MAX_KEEP: usize = 16 * 1024;
/// Largest inflated size of a gzip-compressed message.
pub const MAX_INFLATE: usize = 64 * 1024;
/// Hex bytes shown for a message that does not decode.
const HEX_BYTES: usize = 48;

/// Is this `content-type` a gRPC one (`application/grpc`,
/// `application/grpc+proto`, ...)?
pub fn is_grpc(content_type: &str) -> bool {
    let ct = content_type.trim().to_ascii_lowercase();
    ct == "application/grpc"
        || ct.starts_with("application/grpc+")
        || ct.starts_with("application/grpc;")
}

/// `/pkg.Service/Method` → (`pkg.Service`, `Method`).
pub fn split_path(path: &str) -> Option<(String, String)> {
    let p = path.strip_prefix('/')?;
    let (svc, method) = p.split_once('/')?;
    if svc.is_empty() || method.is_empty() || method.contains('/') {
        return None;
    }
    Some((svc.to_string(), method.to_string()))
}

/// gRPC status code names.
pub fn status_name(code: u32) -> &'static str {
    match code {
        0 => "OK",
        1 => "CANCELLED",
        2 => "UNKNOWN",
        3 => "INVALID_ARGUMENT",
        4 => "DEADLINE_EXCEEDED",
        5 => "NOT_FOUND",
        6 => "ALREADY_EXISTS",
        7 => "PERMISSION_DENIED",
        8 => "RESOURCE_EXHAUSTED",
        9 => "FAILED_PRECONDITION",
        10 => "ABORTED",
        11 => "OUT_OF_RANGE",
        12 => "UNIMPLEMENTED",
        13 => "INTERNAL",
        14 => "UNAVAILABLE",
        15 => "DATA_LOSS",
        16 => "UNAUTHENTICATED",
        _ => "unknown status",
    }
}

/// `grpc-message` values are percent-encoded.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hexval = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hexval(b[i + 1]), hexval(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug)]
struct Current {
    compressed: bool,
    len: u64,
    got: u64,
    keep: Vec<u8>,
}

/// One direction of a call: bytes in, messages out.
#[derive(Debug, Default)]
pub struct Splitter {
    head: [u8; 5],
    head_n: usize,
    cur: Option<Current>,
    /// Messages completed.
    pub count: u64,
    /// Their lengths, summed.
    pub bytes: u64,
    /// The first [`MAX_MESSAGES`], described.
    pub messages: Vec<GrpcMessage>,
    encoding: Option<String>,
}

impl Splitter {
    pub fn new(encoding: Option<&str>) -> Splitter {
        Splitter {
            encoding: encoding.map(str::to_string),
            ..Default::default()
        }
    }

    /// The `grpc-encoding` that compressed messages use.
    pub fn set_encoding(&mut self, encoding: Option<&str>) {
        self.encoding = encoding.map(str::to_string);
    }

    /// Feed DATA payload bytes in order; returns how many messages they
    /// completed.
    pub fn feed(&mut self, mut data: &[u8], ts: Millis) -> usize {
        let mut done = 0;
        while !data.is_empty() {
            match &mut self.cur {
                None => {
                    let n = (5 - self.head_n).min(data.len());
                    self.head[self.head_n..self.head_n + n].copy_from_slice(&data[..n]);
                    self.head_n += n;
                    data = &data[n..];
                    if self.head_n == 5 {
                        self.head_n = 0;
                        let len = u64::from(u32::from_be_bytes([
                            self.head[1],
                            self.head[2],
                            self.head[3],
                            self.head[4],
                        ]));
                        self.cur = Some(Current {
                            compressed: self.head[0] & 1 != 0,
                            len,
                            got: 0,
                            keep: Vec::new(),
                        });
                        if len == 0 {
                            self.complete(ts);
                            done += 1;
                        }
                    }
                }
                Some(c) => {
                    let n = (c.len - c.got).min(data.len() as u64) as usize;
                    let room = MAX_KEEP.saturating_sub(c.keep.len()).min(n);
                    if self.messages.len() < MAX_MESSAGES {
                        c.keep.extend_from_slice(&data[..room]);
                    }
                    c.got += n as u64;
                    data = &data[n..];
                    if c.got == c.len {
                        self.complete(ts);
                        done += 1;
                    }
                }
            }
        }
        done
    }

    fn complete(&mut self, ts: Millis) {
        let Some(c) = self.cur.take() else { return };
        let index = self.count;
        self.count += 1;
        self.bytes += c.len;
        if self.messages.len() < MAX_MESSAGES {
            let whole = c.keep.len() as u64 == c.len;
            self.messages.push(describe(
                index,
                ts,
                c.compressed,
                c.len,
                &c.keep,
                whole,
                self.encoding.as_deref(),
            ));
        }
    }

    /// The stream ended: a message cut short is described as far as it
    /// came. Returns a note when the stream ended mid-message.
    pub fn finish(&mut self, ts: Millis) -> Option<String> {
        if let Some(c) = self.cur.take() {
            let note = format!("stream ended {} bytes into a {}-byte message", c.got, c.len);
            if self.messages.len() < MAX_MESSAGES {
                let mut m = describe(self.count, ts, c.compressed, c.len, &c.keep, false, None);
                m.note = Some(note.clone());
                self.messages.push(m);
            }
            return Some(note);
        }
        if self.head_n > 0 {
            self.head_n = 0;
            return Some("stream ended inside a message prefix".into());
        }
        None
    }
}

fn inflate_gzip(b: &[u8]) -> Result<(Vec<u8>, bool), String> {
    let mut out = Vec::new();
    let mut r = flate2::read::GzDecoder::new(b).take(MAX_INFLATE as u64 + 1);
    r.read_to_end(&mut out).map_err(|e| e.to_string())?;
    let cut = out.len() > MAX_INFLATE;
    out.truncate(MAX_INFLATE);
    Ok((out, cut))
}

/// Describe one message: decode it without a schema when possible.
pub fn describe(
    index: u64,
    ts: Millis,
    compressed: bool,
    len: u64,
    kept: &[u8],
    whole: bool,
    encoding: Option<&str>,
) -> GrpcMessage {
    let mut m = GrpcMessage {
        index,
        ts_ms: ts,
        length: len,
        compressed,
        ..Default::default()
    };
    let (bytes, mut prefix_note): (std::borrow::Cow<'_, [u8]>, Option<String>) = if compressed {
        match encoding {
            Some(e) if e.eq_ignore_ascii_case("gzip") && whole => match inflate_gzip(kept) {
                Ok((plain, cut)) => (
                    plain.into(),
                    Some(if cut {
                        format!("gzip-compressed; first {MAX_INFLATE} bytes inflated")
                    } else {
                        "gzip-compressed; inflated".to_string()
                    }),
                ),
                Err(e) => {
                    m.note = Some(format!("gzip-compressed but does not inflate: {e}"));
                    m.hex = Some(protobuf::hex(kept, HEX_BYTES));
                    return m;
                }
            },
            Some(e) if e.eq_ignore_ascii_case("gzip") => {
                m.note = Some(format!(
                    "gzip-compressed, {len} bytes; larger than {MAX_KEEP} bytes, not inflated"
                ));
                return m;
            }
            other => {
                m.note = Some(format!(
                    "compressed ({}), {len} bytes; not decoded",
                    other.unwrap_or("encoding not known")
                ));
                return m;
            }
        }
    } else {
        (
            kept.into(),
            (!whole).then(|| format!("first {} of {len} bytes", kept.len())),
        )
    };
    match protobuf::decode(&bytes) {
        Ok(d) => {
            m.fields = d.fields;
            if d.truncated {
                prefix_note = Some(match prefix_note {
                    Some(n) => format!(
                        "{n}; more than {} fields, the rest not shown",
                        protobuf::MAX_FIELDS
                    ),
                    None => format!(
                        "more than {} fields, the rest not shown",
                        protobuf::MAX_FIELDS
                    ),
                });
            }
            m.note = prefix_note;
        }
        Err(why) => {
            m.note = Some(match prefix_note {
                Some(n) => format!("{n}; not decoded as protobuf: {why}"),
                None => format!("not decoded as protobuf: {why}"),
            });
            m.hex = Some(protobuf::hex(&bytes, HEX_BYTES));
        }
    }
    m
}

#[cfg(test)]
pub(crate) mod build {
    //! gRPC message framing for tests.

    pub(crate) fn message(payload: &[u8], compressed: bool) -> Vec<u8> {
        let mut m = vec![u8::from(compressed)];
        m.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        m.extend_from_slice(payload);
        m
    }

    pub(crate) fn gzip(b: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;
    use crate::net::protobuf::encode;

    fn hello(name: &str) -> Vec<u8> {
        let mut m = Vec::new();
        encode::bytes(&mut m, 1, name.as_bytes());
        m
    }

    #[test]
    fn messages_split_across_data_frames_any_way() {
        let mut stream = message(&hello("alice"), false);
        stream.extend(message(&hello("bob"), false));
        stream.extend(message(&[], false));
        for split in 1..stream.len() {
            let mut s = Splitter::new(None);
            let mut n = 0;
            for piece in stream.chunks(split) {
                n += s.feed(piece, 1);
            }
            assert_eq!(n, 3, "split {split}");
            assert_eq!(s.count, 3);
            assert_eq!(s.bytes, (hello("alice").len() + hello("bob").len()) as u64);
            assert_eq!(s.messages[0].fields[0].value, "\"alice\"");
            assert_eq!(s.messages[1].fields[0].value, "\"bob\"");
            assert!(s.messages[2].fields.is_empty() && s.messages[2].note.is_none());
            assert!(s.finish(2).is_none());
        }
    }

    #[test]
    fn compressed_flag_gzip_and_other_encodings() {
        let gz = gzip(&hello("zipped"));
        let mut s = Splitter::new(Some("gzip"));
        s.feed(&message(&gz, true), 1);
        let m = &s.messages[0];
        assert!(m.compressed);
        assert_eq!(m.length, gz.len() as u64);
        assert_eq!(m.fields[0].value, "\"zipped\"");
        assert_eq!(m.note.as_deref(), Some("gzip-compressed; inflated"));
        let mut s = Splitter::new(Some("snappy"));
        s.feed(&message(b"\x01\x02\x03", true), 1);
        assert!(s.messages[0].fields.is_empty());
        assert!(s.messages[0].note.as_deref().unwrap().contains("snappy"));
        // Flag set, but not gzip at all: says so, does not panic.
        let mut s = Splitter::new(Some("gzip"));
        s.feed(&message(b"not gzip", true), 1);
        assert!(
            s.messages[0]
                .note
                .as_deref()
                .unwrap()
                .contains("does not inflate")
        );
        assert!(s.messages[0].hex.is_some());
    }

    #[test]
    fn bounded_and_garbage_tolerant() {
        // Garbage that is not protobuf: a note and hex.
        let mut s = Splitter::new(None);
        s.feed(&message(b"\xff\xff\xff\xff", false), 1);
        assert!(
            s.messages[0]
                .note
                .as_deref()
                .unwrap()
                .starts_with("not decoded")
        );
        assert_eq!(s.messages[0].hex.as_deref(), Some("ffffffff"));
        // Many messages: all counted, the first few kept.
        let mut s = Splitter::new(None);
        for i in 0..100 {
            s.feed(&message(&hello(&format!("m{i}")), false), i);
        }
        assert_eq!((s.count, s.messages.len()), (100, MAX_MESSAGES));
        // A huge message: only MAX_KEEP bytes are held.
        let mut s = Splitter::new(None);
        let mut big = Vec::new();
        encode::bytes(&mut big, 1, &vec![b'x'; 200_000]);
        let framed = message(&big, false);
        for piece in framed.chunks(10_000) {
            s.feed(piece, 1);
            assert!(s.cur.as_ref().is_none_or(|c| c.keep.len() <= MAX_KEEP));
        }
        assert_eq!(s.count, 1);
        assert!(
            s.messages[0]
                .note
                .as_deref()
                .unwrap()
                .contains("first 16384 of")
        );
        // Cut off mid-message and mid-prefix.
        let mut s = Splitter::new(None);
        s.feed(&framed[..100], 1);
        assert!(s.finish(2).unwrap().contains("stream ended 95 bytes into"));
        let mut s = Splitter::new(None);
        s.feed(&[0, 0], 1);
        assert!(s.finish(2).is_some());
        // Random bytes as a stream never panic.
        for seed in 0u32..500 {
            let b: Vec<u8> = (0..300u32)
                .map(|i| (seed.wrapping_mul(2654435761).wrapping_add(i * 7919) >> 11) as u8)
                .collect();
            let mut s = Splitter::new(Some("gzip"));
            s.feed(&b, 1);
            let _ = s.finish(2);
        }
    }

    #[test]
    fn paths_statuses_and_messages() {
        assert_eq!(
            split_path("/helloworld.Greeter/SayHello"),
            Some(("helloworld.Greeter".into(), "SayHello".into()))
        );
        assert_eq!(split_path("/nope"), None);
        assert_eq!(split_path("/a/b/c"), None);
        assert!(is_grpc("application/grpc") && is_grpc("application/grpc+proto"));
        assert!(!is_grpc("application/grpc-web") && !is_grpc("application/json"));
        assert_eq!(status_name(5), "NOT_FOUND");
        assert_eq!(percent_decode("no%20such%20user%"), "no such user%");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
    }
}
