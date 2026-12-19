//! HPACK (RFC 7541) header decoding for a passive observer.
//!
//! An observer may join a connection after its dynamic table was filled,
//! or lose a header block. Decoding then degrades instead of guessing:
//! entries whose contents are not known are placeholders, a field that
//! refers to one is reported as not decodable, and nothing is ever
//! attributed to the wrong header. Indices count from the newest entry,
//! so entries added after the gap are still decoded correctly.
//!
//! Every input is bounded: strings, fields per block and the modelled
//! table size; malformed input yields an error value, never a panic.

use std::collections::VecDeque;

/// The table size both sides start with (RFC 7540 §6.5.2).
pub const DEFAULT_TABLE_SIZE: usize = 4096;
/// Largest dynamic table modelled; larger size updates are clamped (later
/// references beyond it are reported as not decodable).
pub const MAX_TABLE_SIZE: usize = 64 * 1024;
/// Longest string literal accepted.
pub const MAX_STRING: usize = 64 * 1024;
/// Fields decoded per header block; the rest are counted as unknown.
pub const MAX_FIELDS: usize = 512;

/// One header block, decoded as far as possible.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderBlock {
    /// Fields in order. Names are lower case as sent.
    pub fields: Vec<(String, String)>,
    /// Fields that could not be decoded (they referred to table entries
    /// earwig never saw, or their string was malformed). They are left
    /// out of `fields`.
    pub unknown: usize,
    /// Why decoding stopped early, when it did (the block was malformed).
    pub error: Option<String>,
}

impl HeaderBlock {
    /// Every field was decoded.
    pub fn complete(&self) -> bool {
        self.unknown == 0 && self.error.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// `None`: an entry whose contents are not known.
    field: Option<(String, String)>,
    size: usize,
}

/// The decoding side of one direction of an HTTP/2 connection.
#[derive(Clone, Debug)]
pub struct Decoder {
    /// Newest first.
    entries: VecDeque<Entry>,
    size: usize,
    max: usize,
    /// Older entries exist that earwig never saw (joined mid-stream, or
    /// a header block was lost).
    unknown_tail: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

/// Static table, RFC 7541 Appendix A (index 1 is element 0).
const STATIC: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

/// What a table lookup found.
enum Lookup {
    Field(String, String),
    /// A dynamic entry earwig does not know.
    Unknown,
    /// Index 0 or past every possible entry: the block is corrupt.
    Invalid,
}

/// A structural problem: decoding of the block cannot continue.
#[derive(Debug)]
struct Broken(String);

impl Decoder {
    /// A decoder that saw the connection from its start.
    pub fn new() -> Decoder {
        Decoder {
            entries: VecDeque::new(),
            size: 0,
            max: DEFAULT_TABLE_SIZE,
            unknown_tail: false,
        }
    }

    /// A decoder for a connection joined mid-stream: the dynamic table's
    /// earlier contents are unknown.
    pub fn mid_stream() -> Decoder {
        Decoder {
            unknown_tail: true,
            ..Decoder::new()
        }
    }

    /// Set the table's maximum size as if negotiated (tests, and RFC 7541
    /// examples that start at 256).
    pub fn set_max_size(&mut self, max: usize) {
        self.max = max.min(MAX_TABLE_SIZE);
        self.evict(0);
    }

    /// Entries currently modelled (known or placeholders).
    pub fn dynamic_len(&self) -> usize {
        self.entries.len()
    }

    /// The modelled table size in bytes (RFC 7541 §4.1).
    pub fn dynamic_size(&self) -> usize {
        self.size
    }

    /// The table's known contents, newest first (placeholders as `None`).
    pub fn entries(&self) -> Vec<Option<(String, String)>> {
        self.entries.iter().map(|e| e.field.clone()).collect()
    }

    /// Every entry is known: decoding is exact.
    pub fn in_sync(&self) -> bool {
        !self.unknown_tail && self.entries.iter().all(|e| e.field.is_some())
    }

    /// A header block was not decoded (lost, or too large to keep): its
    /// insertions are unknown, so every entry seen so far may have moved.
    pub fn lose_sync(&mut self) {
        self.entries.clear();
        self.size = 0;
        self.unknown_tail = true;
    }

    fn evict(&mut self, extra: usize) {
        while self.size + extra > self.max {
            match self.entries.pop_back() {
                Some(e) => self.size -= e.size,
                None => break,
            }
        }
    }

    fn insert(&mut self, field: Option<(String, String)>) {
        // Placeholders count the minimum size: an entry that really is
        // larger is evicted later than in the peer's table, which only
        // means a reference the peer can no longer make.
        let size = field.as_ref().map_or(32, |(n, v)| n.len() + v.len() + 32);
        if size > self.max {
            // An entry larger than the table empties it (§4.4).
            self.entries.clear();
            self.size = 0;
            return;
        }
        self.evict(size);
        self.entries.push_front(Entry { field, size });
        self.size += size;
    }

    fn lookup(&self, index: usize) -> Lookup {
        if index == 0 {
            return Lookup::Invalid;
        }
        if index <= STATIC.len() {
            let (n, v) = STATIC[index - 1];
            return Lookup::Field(n.to_string(), v.to_string());
        }
        match self.entries.get(index - STATIC.len() - 1) {
            Some(Entry {
                field: Some((n, v)),
                ..
            }) => Lookup::Field(n.clone(), v.clone()),
            Some(Entry { field: None, .. }) => Lookup::Unknown,
            None if self.unknown_tail => Lookup::Unknown,
            None => Lookup::Invalid,
        }
    }

    /// Decode one complete header block (the HEADERS or PUSH_PROMISE
    /// fragment plus its CONTINUATIONs).
    pub fn decode(&mut self, block: &[u8]) -> HeaderBlock {
        let mut out = HeaderBlock::default();
        let mut pos = 0;
        while pos < block.len() {
            match self.field(block, &mut pos, &mut out) {
                Ok(()) => {}
                Err(Broken(why)) => {
                    // The rest of the block (and its insertions) is lost.
                    out.error = Some(why);
                    self.lose_sync();
                    break;
                }
            }
        }
        out
    }

    fn push(out: &mut HeaderBlock, field: Option<(String, String)>) {
        match field {
            Some(f) if out.fields.len() < MAX_FIELDS => out.fields.push(f),
            _ => out.unknown += 1,
        }
    }

    fn field(&mut self, b: &[u8], pos: &mut usize, out: &mut HeaderBlock) -> Result<(), Broken> {
        let first = b[*pos];
        if first & 0x80 != 0 {
            // Indexed field (§6.1).
            let idx = integer(b, pos, 7)?;
            match self.lookup(idx) {
                Lookup::Field(n, v) => Self::push(out, Some((n, v))),
                Lookup::Unknown => Self::push(out, None),
                Lookup::Invalid => return Err(Broken(format!("index {idx} out of range"))),
            }
            return Ok(());
        }
        if first & 0xe0 == 0x20 {
            // Dynamic table size update (§6.3).
            let size = integer(b, pos, 5)?;
            self.max = size.min(MAX_TABLE_SIZE);
            self.evict(0);
            if size < 32 {
                // No entry fits: everything, known or not, is gone, so
                // decoding is exact again.
                self.unknown_tail = false;
            }
            return Ok(());
        }
        // Literal fields (§6.2): with incremental indexing (01), without
        // (0000) or never indexed (0001).
        let (prefix, index_it) = if first & 0xc0 == 0x40 {
            (6, true)
        } else {
            (4, false)
        };
        let name_idx = integer(b, pos, prefix)?;
        let name = if name_idx == 0 {
            string(b, pos)?
        } else {
            match self.lookup(name_idx) {
                Lookup::Field(n, _) => Some(n),
                Lookup::Unknown => None,
                Lookup::Invalid => {
                    return Err(Broken(format!("name index {name_idx} out of range")));
                }
            }
        };
        let value = string(b, pos)?;
        let field = match (name, value) {
            (Some(n), Some(v)) => Some((n, v)),
            _ => None,
        };
        if index_it {
            self.insert(field.clone());
        }
        Self::push(out, field);
        Ok(())
    }
}

/// An integer with an `n`-bit prefix (§5.1), at most 2^28.
fn integer(b: &[u8], pos: &mut usize, n: u8) -> Result<usize, Broken> {
    let mask = (1u16 << n) as u8 - 1;
    let Some(first) = b.get(*pos) else {
        return Err(Broken("truncated integer".into()));
    };
    *pos += 1;
    let mut v = usize::from(first & mask);
    if v < usize::from(mask) {
        return Ok(v);
    }
    let mut shift = 0u32;
    loop {
        let Some(byte) = b.get(*pos) else {
            return Err(Broken("truncated integer".into()));
        };
        *pos += 1;
        v += usize::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
        if shift > 21 {
            return Err(Broken("integer too large".into()));
        }
    }
}

/// A string literal (§5.2). `Ok(None)`: well-formed framing but contents
/// that do not decode (bad Huffman code); the block can continue.
fn string(b: &[u8], pos: &mut usize) -> Result<Option<String>, Broken> {
    let Some(first) = b.get(*pos) else {
        return Err(Broken("truncated string".into()));
    };
    let huffman = first & 0x80 != 0;
    let len = integer(b, pos, 7)?;
    if len > MAX_STRING {
        return Err(Broken(format!("string of {len} bytes")));
    }
    let Some(raw) = b.get(*pos..*pos + len) else {
        return Err(Broken("truncated string".into()));
    };
    *pos += len;
    if huffman {
        Ok(huffman_decode(raw).map(|v| String::from_utf8_lossy(&v).into_owned()))
    } else {
        Ok(Some(String::from_utf8_lossy(raw).into_owned()))
    }
}

/// RFC 7541 Appendix B: (code, bit length) for symbols 0..=255 and EOS.
const HUFFMAN: [(u32, u8); 257] = [
    (0x1ff8, 13),
    (0x7fffd8, 23),
    (0xfffffe2, 28),
    (0xfffffe3, 28),
    (0xfffffe4, 28),
    (0xfffffe5, 28),
    (0xfffffe6, 28),
    (0xfffffe7, 28),
    (0xfffffe8, 28),
    (0xffffea, 24),
    (0x3ffffffc, 30),
    (0xfffffe9, 28),
    (0xfffffea, 28),
    (0x3ffffffd, 30),
    (0xfffffeb, 28),
    (0xfffffec, 28),
    (0xfffffed, 28),
    (0xfffffee, 28),
    (0xfffffef, 28),
    (0xffffff0, 28),
    (0xffffff1, 28),
    (0xffffff2, 28),
    (0x3ffffffe, 30),
    (0xffffff3, 28),
    (0xffffff4, 28),
    (0xffffff5, 28),
    (0xffffff6, 28),
    (0xffffff7, 28),
    (0xffffff8, 28),
    (0xffffff9, 28),
    (0xffffffa, 28),
    (0xffffffb, 28),
    (0x14, 6),
    (0x3f8, 10),
    (0x3f9, 10),
    (0xffa, 12),
    (0x1ff9, 13),
    (0x15, 6),
    (0xf8, 8),
    (0x7fa, 11),
    (0x3fa, 10),
    (0x3fb, 10),
    (0xf9, 8),
    (0x7fb, 11),
    (0xfa, 8),
    (0x16, 6),
    (0x17, 6),
    (0x18, 6),
    (0x0, 5),
    (0x1, 5),
    (0x2, 5),
    (0x19, 6),
    (0x1a, 6),
    (0x1b, 6),
    (0x1c, 6),
    (0x1d, 6),
    (0x1e, 6),
    (0x1f, 6),
    (0x5c, 7),
    (0xfb, 8),
    (0x7ffc, 15),
    (0x20, 6),
    (0xffb, 12),
    (0x3fc, 10),
    (0x1ffa, 13),
    (0x21, 6),
    (0x5d, 7),
    (0x5e, 7),
    (0x5f, 7),
    (0x60, 7),
    (0x61, 7),
    (0x62, 7),
    (0x63, 7),
    (0x64, 7),
    (0x65, 7),
    (0x66, 7),
    (0x67, 7),
    (0x68, 7),
    (0x69, 7),
    (0x6a, 7),
    (0x6b, 7),
    (0x6c, 7),
    (0x6d, 7),
    (0x6e, 7),
    (0x6f, 7),
    (0x70, 7),
    (0x71, 7),
    (0x72, 7),
    (0xfc, 8),
    (0x73, 7),
    (0xfd, 8),
    (0x1ffb, 13),
    (0x7fff0, 19),
    (0x1ffc, 13),
    (0x3ffc, 14),
    (0x22, 6),
    (0x7ffd, 15),
    (0x3, 5),
    (0x23, 6),
    (0x4, 5),
    (0x24, 6),
    (0x5, 5),
    (0x25, 6),
    (0x26, 6),
    (0x27, 6),
    (0x6, 5),
    (0x74, 7),
    (0x75, 7),
    (0x28, 6),
    (0x29, 6),
    (0x2a, 6),
    (0x7, 5),
    (0x2b, 6),
    (0x76, 7),
    (0x2c, 6),
    (0x8, 5),
    (0x9, 5),
    (0x2d, 6),
    (0x77, 7),
    (0x78, 7),
    (0x79, 7),
    (0x7a, 7),
    (0x7b, 7),
    (0x7ffe, 15),
    (0x7fc, 11),
    (0x3ffd, 14),
    (0x1ffd, 13),
    (0xffffffc, 28),
    (0xfffe6, 20),
    (0x3fffd2, 22),
    (0xfffe7, 20),
    (0xfffe8, 20),
    (0x3fffd3, 22),
    (0x3fffd4, 22),
    (0x3fffd5, 22),
    (0x7fffd9, 23),
    (0x3fffd6, 22),
    (0x7fffda, 23),
    (0x7fffdb, 23),
    (0x7fffdc, 23),
    (0x7fffdd, 23),
    (0x7fffde, 23),
    (0xffffeb, 24),
    (0x7fffdf, 23),
    (0xffffec, 24),
    (0xffffed, 24),
    (0x3fffd7, 22),
    (0x7fffe0, 23),
    (0xffffee, 24),
    (0x7fffe1, 23),
    (0x7fffe2, 23),
    (0x7fffe3, 23),
    (0x7fffe4, 23),
    (0x1fffdc, 21),
    (0x3fffd8, 22),
    (0x7fffe5, 23),
    (0x3fffd9, 22),
    (0x7fffe6, 23),
    (0x7fffe7, 23),
    (0xffffef, 24),
    (0x3fffda, 22),
    (0x1fffdd, 21),
    (0xfffe9, 20),
    (0x3fffdb, 22),
    (0x3fffdc, 22),
    (0x7fffe8, 23),
    (0x7fffe9, 23),
    (0x1fffde, 21),
    (0x7fffea, 23),
    (0x3fffdd, 22),
    (0x3fffde, 22),
    (0xfffff0, 24),
    (0x1fffdf, 21),
    (0x3fffdf, 22),
    (0x7fffeb, 23),
    (0x7fffec, 23),
    (0x1fffe0, 21),
    (0x1fffe1, 21),
    (0x3fffe0, 22),
    (0x1fffe2, 21),
    (0x7fffed, 23),
    (0x3fffe1, 22),
    (0x7fffee, 23),
    (0x7fffef, 23),
    (0xfffea, 20),
    (0x3fffe2, 22),
    (0x3fffe3, 22),
    (0x3fffe4, 22),
    (0x7ffff0, 23),
    (0x3fffe5, 22),
    (0x3fffe6, 22),
    (0x7ffff1, 23),
    (0x3ffffe0, 26),
    (0x3ffffe1, 26),
    (0xfffeb, 20),
    (0x7fff1, 19),
    (0x3fffe7, 22),
    (0x7ffff2, 23),
    (0x3fffe8, 22),
    (0x1ffffec, 25),
    (0x3ffffe2, 26),
    (0x3ffffe3, 26),
    (0x3ffffe4, 26),
    (0x7ffffde, 27),
    (0x7ffffdf, 27),
    (0x3ffffe5, 26),
    (0xfffff1, 24),
    (0x1ffffed, 25),
    (0x7fff2, 19),
    (0x1fffe3, 21),
    (0x3ffffe6, 26),
    (0x7ffffe0, 27),
    (0x7ffffe1, 27),
    (0x3ffffe7, 26),
    (0x7ffffe2, 27),
    (0xfffff2, 24),
    (0x1fffe4, 21),
    (0x1fffe5, 21),
    (0x3ffffe8, 26),
    (0x3ffffe9, 26),
    (0xffffffd, 28),
    (0x7ffffe3, 27),
    (0x7ffffe4, 27),
    (0x7ffffe5, 27),
    (0xfffec, 20),
    (0xfffff3, 24),
    (0xfffed, 20),
    (0x1fffe6, 21),
    (0x3fffe9, 22),
    (0x1fffe7, 21),
    (0x1fffe8, 21),
    (0x7ffff3, 23),
    (0x3fffea, 22),
    (0x3fffeb, 22),
    (0x1ffffee, 25),
    (0x1ffffef, 25),
    (0xfffff4, 24),
    (0xfffff5, 24),
    (0x3ffffea, 26),
    (0x7ffff4, 23),
    (0x3ffffeb, 26),
    (0x7ffffe6, 27),
    (0x3ffffec, 26),
    (0x3ffffed, 26),
    (0x7ffffe7, 27),
    (0x7ffffe8, 27),
    (0x7ffffe9, 27),
    (0x7ffffea, 27),
    (0x7ffffeb, 27),
    (0xffffffe, 28),
    (0x7ffffec, 27),
    (0x7ffffed, 27),
    (0x7ffffee, 27),
    (0x7ffffef, 27),
    (0x7fffff0, 27),
    (0x3ffffee, 26),
    (0x3fffffff, 30),
];

/// Canonical decoding tables built from [`HUFFMAN`] at compile time: for
/// each code length, the first code, how many symbols have that length,
/// and where they start in `SYMS`.
struct Canon {
    first: [u32; 31],
    count: [u16; 31],
    offset: [u16; 31],
    syms: [u16; 257],
}

const CANON: Canon = build_canon();

const fn build_canon() -> Canon {
    let mut c = Canon {
        first: [0; 31],
        count: [0; 31],
        offset: [0; 31],
        syms: [0; 257],
    };
    let mut next = 0usize;
    let mut len = 1usize;
    while len <= 30 {
        c.offset[len] = next as u16;
        let mut min = u32::MAX;
        let mut s = 0;
        while s < 257 {
            if HUFFMAN[s].1 as usize == len {
                if HUFFMAN[s].0 < min {
                    min = HUFFMAN[s].0;
                }
                // Within one length, canonical codes follow symbol order.
                c.syms[next] = s as u16;
                next += 1;
                c.count[len] += 1;
            }
            s += 1;
        }
        c.first[len] = if min == u32::MAX { 0 } else { min };
        len += 1;
    }
    c
}

/// Decode a Huffman-coded string; `None` when it is not valid (EOS in the
/// data, padding longer than 7 bits or not all ones).
pub fn huffman_decode(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(src.len() * 8 / 5 + 1);
    let mut code: u32 = 0;
    let mut len: usize = 0;
    for byte in src {
        for i in (0..8).rev() {
            code = (code << 1) | u32::from((byte >> i) & 1);
            len += 1;
            if len > 30 {
                return None;
            }
            let n = u32::from(CANON.count[len]);
            if n > 0 && code >= CANON.first[len] && code - CANON.first[len] < n {
                let sym =
                    CANON.syms[usize::from(CANON.offset[len]) + (code - CANON.first[len]) as usize];
                if sym == 256 {
                    return None;
                }
                out.push(sym as u8);
                code = 0;
                len = 0;
            }
        }
    }
    // Padding: fewer than 8 bits, all ones (the start of EOS).
    if len > 7 || code != (1u32 << len) - 1 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod encode {
    //! Minimal HPACK encoding for building test traffic.

    use super::HUFFMAN;

    pub(crate) fn integer(out: &mut Vec<u8>, first_bits: u8, n: u8, mut v: usize) {
        let max = (1usize << n) - 1;
        if v < max {
            out.push(first_bits | v as u8);
            return;
        }
        out.push(first_bits | max as u8);
        v -= max;
        while v >= 128 {
            out.push((v % 128) as u8 | 0x80);
            v /= 128;
        }
        out.push(v as u8);
    }

    pub(crate) fn huffman(s: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut acc: u64 = 0;
        let mut bits = 0u32;
        for b in s {
            let (code, len) = HUFFMAN[usize::from(*b)];
            acc = (acc << len) | u64::from(code);
            bits += u32::from(len);
            while bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        if bits > 0 {
            out.push(((acc << (8 - bits)) as u8) | ((1u8 << (8 - bits)) - 1));
        }
        out
    }

    pub(crate) fn string(out: &mut Vec<u8>, s: &str, huff: bool) {
        if huff {
            let h = huffman(s.as_bytes());
            integer(out, 0x80, 7, h.len());
            out.extend_from_slice(&h);
        } else {
            integer(out, 0, 7, s.len());
            out.extend_from_slice(s.as_bytes());
        }
    }

    /// A literal with incremental indexing and a new name.
    pub(crate) fn literal_indexed(out: &mut Vec<u8>, name: &str, value: &str, huff: bool) {
        out.push(0x40);
        string(out, name, huff);
        string(out, value, huff);
    }

    /// A literal without indexing and a new name.
    pub(crate) fn literal(out: &mut Vec<u8>, name: &str, value: &str) {
        out.push(0x00);
        string(out, name, false);
        string(out, value, false);
    }

    /// An indexed field.
    pub(crate) fn indexed(out: &mut Vec<u8>, index: usize) {
        integer(out, 0x80, 7, index);
    }

    /// A header list as literals with incremental indexing, Huffman-coded.
    pub(crate) fn block(fields: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (n, v) in fields {
            literal_indexed(&mut out, n, v, true);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn fields(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn table(d: &Decoder) -> Vec<(String, String)> {
        d.entries().into_iter().map(Option::unwrap).collect()
    }

    #[test]
    fn huffman_table_is_canonical() {
        // Codes of each length are consecutive in symbol order, so the
        // compact decoding tables are exact.
        for len in 5..=30u8 {
            let codes: Vec<u32> = HUFFMAN
                .iter()
                .filter(|(_, l)| *l == len)
                .map(|(c, _)| *c)
                .collect();
            for w in codes.windows(2) {
                assert_eq!(w[1], w[0] + 1, "length {len}");
            }
        }
        // Every byte round-trips.
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(huffman_decode(&encode::huffman(&all)).unwrap(), all);
    }

    #[test]
    fn appendix_c2_single_fields() {
        let mut d = Decoder::new();
        let b = d.decode(&hex(
            "400a 6375 7374 6f6d 2d6b 6579 0d63 7573 746f 6d2d 6865 6164 6572",
        ));
        assert_eq!(b.fields, fields(&[("custom-key", "custom-header")]));
        assert_eq!(d.dynamic_size(), 55);
        let mut d = Decoder::new();
        let b = d.decode(&hex("040c 2f73 616d 706c 652f 7061 7468"));
        assert_eq!(b.fields, fields(&[(":path", "/sample/path")]));
        assert_eq!(d.dynamic_len(), 0);
        let b = d.decode(&hex("1008 7061 7373 776f 7264 0673 6563 7265 74"));
        assert_eq!(b.fields, fields(&[("password", "secret")]));
        assert_eq!(d.dynamic_len(), 0);
        let b = d.decode(&hex("82"));
        assert_eq!(b.fields, fields(&[(":method", "GET")]));
        assert!(b.complete());
    }

    fn requests(blocks: [&str; 3]) {
        let mut d = Decoder::new();
        let b = d.decode(&hex(blocks[0]));
        assert_eq!(
            b.fields,
            fields(&[
                (":method", "GET"),
                (":scheme", "http"),
                (":path", "/"),
                (":authority", "www.example.com")
            ])
        );
        assert_eq!(d.dynamic_size(), 57);
        let b = d.decode(&hex(blocks[1]));
        assert_eq!(
            b.fields,
            fields(&[
                (":method", "GET"),
                (":scheme", "http"),
                (":path", "/"),
                (":authority", "www.example.com"),
                ("cache-control", "no-cache")
            ])
        );
        assert_eq!(d.dynamic_size(), 110);
        let b = d.decode(&hex(blocks[2]));
        assert_eq!(
            b.fields,
            fields(&[
                (":method", "GET"),
                (":scheme", "https"),
                (":path", "/index.html"),
                (":authority", "www.example.com"),
                ("custom-key", "custom-value")
            ])
        );
        assert_eq!(d.dynamic_size(), 164);
        assert_eq!(
            table(&d),
            fields(&[
                ("custom-key", "custom-value"),
                ("cache-control", "no-cache"),
                (":authority", "www.example.com")
            ])
        );
        assert!(d.in_sync());
    }

    #[test]
    fn appendix_c3_requests_without_huffman() {
        requests([
            "8286 8441 0f77 7777 2e65 7861 6d70 6c65 2e63 6f6d",
            "8286 84be 5808 6e6f 2d63 6163 6865",
            "8287 85bf 400a 6375 7374 6f6d 2d6b 6579 0c63 7573 746f 6d2d 7661 6c75 65",
        ]);
    }

    #[test]
    fn appendix_c4_requests_with_huffman() {
        requests([
            "8286 8441 8cf1 e3c2 e5f2 3a6b a0ab 90f4 ff",
            "8286 84be 5886 a8eb 1064 9cbf",
            "8287 85bf 4088 25a8 49e9 5ba9 7d7f 8925 a849 e95b b8e8 b4bf",
        ]);
    }

    fn responses(blocks: [&str; 3]) {
        let mut d = Decoder::new();
        d.set_max_size(256);
        let b = d.decode(&hex(blocks[0]));
        assert_eq!(
            b.fields,
            fields(&[
                (":status", "302"),
                ("cache-control", "private"),
                ("date", "Mon, 21 Oct 2013 20:13:21 GMT"),
                ("location", "https://www.example.com")
            ])
        );
        assert_eq!(d.dynamic_size(), 222);
        let b = d.decode(&hex(blocks[1]));
        assert_eq!(b.fields[0], (":status".into(), "307".into()));
        assert_eq!(b.fields.len(), 4);
        assert_eq!(d.dynamic_size(), 222);
        let b = d.decode(&hex(blocks[2]));
        assert_eq!(
            b.fields,
            fields(&[
                (":status", "200"),
                ("cache-control", "private"),
                ("date", "Mon, 21 Oct 2013 20:13:22 GMT"),
                ("location", "https://www.example.com"),
                ("content-encoding", "gzip"),
                (
                    "set-cookie",
                    "foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; max-age=3600; version=1"
                )
            ])
        );
        assert_eq!(d.dynamic_size(), 215);
        assert_eq!(
            table(&d),
            fields(&[
                (
                    "set-cookie",
                    "foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; max-age=3600; version=1"
                ),
                ("content-encoding", "gzip"),
                ("date", "Mon, 21 Oct 2013 20:13:22 GMT")
            ])
        );
    }

    #[test]
    fn appendix_c5_responses_without_huffman() {
        responses([
            "4803 3330 3258 0770 7269 7661 7465 611d 4d6f 6e2c 2032 3120 4f63 7420 3230 3133 2032 303a 3133 3a32 3120 474d 546e 1768 7474 7073 3a2f 2f77 7777 2e65 7861 6d70 6c65 2e63 6f6d",
            "4803 3330 37c1 c0bf",
            "88c1 611d 4d6f 6e2c 2032 3120 4f63 7420 3230 3133 2032 303a 3133 3a32 3220 474d 54c0 5a04 677a 6970 7738 666f 6f3d 4153 444a 4b48 514b 425a 584f 5157 454f 5049 5541 5851 5745 4f49 553b 206d 6178 2d61 6765 3d33 3630 303b 2076 6572 7369 6f6e 3d31",
        ]);
    }

    #[test]
    fn appendix_c6_responses_with_huffman() {
        responses([
            "4882 6402 5885 aec3 771a 4b61 96d0 7abe 9410 54d4 44a8 2005 9504 0b81 66e0 82a6 2d1b ff6e 919d 29ad 1718 63c7 8f0b 97c8 e9ae 82ae 43d3",
            "4883 640e ffc1 c0bf",
            "88c1 6196 d07a be94 1054 d444 a820 0595 040b 8166 e084 a62d 1bff c05a 839b d9ab 77ad 94e7 821d d7f2 e6c7 b335 dfdf cd5b 3960 d5af 2708 7f36 72c1 ab27 0fb5 291f 9587 3160 65c0 03ed 4ee5 b106 3d50 07",
        ]);
    }

    #[test]
    fn mid_stream_join_never_guesses() {
        // The peer's table holds entries earwig never saw. A reference to
        // one is unknown; static fields and new entries still decode, and
        // a new entry's index is right.
        let mut d = Decoder::mid_stream();
        let mut b = Vec::new();
        encode::indexed(&mut b, 2); // :method GET
        encode::indexed(&mut b, 62); // unknown dynamic entry
        encode::literal_indexed(&mut b, "x-new", "1", false);
        let r = d.decode(&b);
        assert_eq!(r.fields, fields(&[(":method", "GET"), ("x-new", "1")]));
        assert_eq!(r.unknown, 1);
        assert!(r.error.is_none());
        // Next block: index 62 is now x-new (the newest), 63 unknown.
        let mut b = Vec::new();
        encode::indexed(&mut b, 62);
        encode::indexed(&mut b, 63);
        let r = d.decode(&b);
        assert_eq!(r.fields, fields(&[("x-new", "1")]));
        assert_eq!(r.unknown, 1);
        // A literal whose name is an unknown entry inserts a placeholder,
        // which keeps later indices right.
        let mut b = vec![0x40 | 0x3f];
        b.push(70 - 63); // name index 70
        encode::string(&mut b, "v", false);
        let r = d.decode(&b);
        assert_eq!((r.fields.len(), r.unknown), (0, 1));
        let mut b = Vec::new();
        encode::indexed(&mut b, 63); // x-new moved down by one
        let r = d.decode(&b);
        assert_eq!(r.fields, fields(&[("x-new", "1")]));
        assert!(!d.in_sync());
        // A size update to zero empties the table: exact again.
        let r = d.decode(&[0x20]);
        assert!(r.complete());
        assert!(d.in_sync());
        let mut b = Vec::new();
        encode::indexed(&mut b, 62);
        assert!(d.decode(&b).error.is_some(), "nothing at 62 any more");
    }

    #[test]
    fn a_broken_block_loses_sync_instead_of_shifting_indices() {
        let mut d = Decoder::new();
        d.decode(&encode::block(&[("a", "1"), ("b", "2")]));
        assert_eq!(d.dynamic_len(), 2);
        // Truncated literal: the block's later insertions are unknown.
        let mut b = encode::block(&[("c", "3")]);
        b.truncate(b.len() - 1);
        let r = d.decode(&b);
        assert!(r.error.is_some());
        let mut b = Vec::new();
        encode::indexed(&mut b, 62);
        let r = d.decode(&b);
        assert_eq!((r.fields.len(), r.unknown), (0, 1), "not `c`, not `b`");
        assert!(r.error.is_none());
    }

    #[test]
    fn malformed_blocks_never_panic_and_stay_bounded() {
        let samples: Vec<Vec<u8>> = vec![
            vec![0x80],                                                 // index 0
            vec![0xff, 0xff, 0xff, 0xff, 0xff, 0xff],                   // endless integer
            vec![0x40, 0x7f, 0xff, 0xff, 0x7f],                         // huge string
            vec![0x40, 0x85, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01, b'v'], // EOS in Huffman
            vec![0x3f, 0xff, 0xff, 0xff, 0x0f],                         // giant size update
            vec![0x00, 0x03, b'a'],                                     // truncated
            (0..=255).collect(),
        ];
        for s in &samples {
            for n in 0..=s.len() {
                let mut d = Decoder::new();
                let _ = d.decode(&s[..n]);
                let mut d = Decoder::mid_stream();
                let _ = d.decode(&s[..n]);
                assert!(d.dynamic_size() <= MAX_TABLE_SIZE);
            }
        }
        // Many insertions never grow the table past its maximum.
        let mut d = Decoder::new();
        for i in 0..2000 {
            d.decode(&encode::block(&[("x-k", &format!("value-{i}"))]));
            assert!(d.dynamic_size() <= DEFAULT_TABLE_SIZE);
        }
        // An oversized size update is clamped.
        let mut b = Vec::new();
        encode::integer(&mut b, 0x20, 5, 10 << 20);
        d.decode(&b);
        for i in 0..5000 {
            d.decode(&encode::block(&[("x-k", &format!("value-{i:0100}"))]));
        }
        assert!(d.dynamic_size() <= MAX_TABLE_SIZE);
        // Too many fields: counted, not stored.
        let many: Vec<(&str, &str)> = (0..MAX_FIELDS + 10).map(|_| ("a", "b")).collect();
        let mut b = Vec::new();
        for (n, v) in &many {
            encode::literal(&mut b, n, v);
        }
        let r = Decoder::new().decode(&b);
        assert_eq!((r.fields.len(), r.unknown), (MAX_FIELDS, 10));
        // Bad Huffman: framing is fine, the field is unknown, decoding goes on.
        let mut b = vec![0x00, 0x01, b'a', 0x81, 0x00];
        encode::indexed(&mut b, 2);
        let r = Decoder::new().decode(&b);
        assert_eq!(r.fields, fields(&[(":method", "GET")]));
        assert_eq!(r.unknown, 1);
        assert!(huffman_decode(&[0x00]).is_none(), "padding must be ones");
        assert!(huffman_decode(&[0xff, 0xff, 0xff, 0xff]).is_none(), "EOS");
    }
}
