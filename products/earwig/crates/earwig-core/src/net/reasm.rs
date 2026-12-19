//! TCP reassembly for one direction of a connection: in-order bytes out,
//! duplicates and overlaps trimmed, out-of-order segments held (bounded),
//! and holes reported as [`Chunk::Gap`] so a decoder can skip or give up
//! instead of waiting forever.

/// What the stream delivers, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    Data(Vec<u8>),
    /// This many bytes were never seen (lost, or not captured).
    Gap(u32),
}

/// Out-of-order bytes held per direction before giving up on a hole.
pub const MAX_HELD_BYTES: usize = 256 * 1024;
/// Out-of-order segments held per direction.
pub const MAX_HELD_SEGMENTS: usize = 128;
/// A segment this far ahead of the expected sequence number is treated
/// as garbage rather than buffered.
const MAX_AHEAD: u32 = 16 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Reassembler {
    /// Next expected sequence number; `None` until the first segment.
    next: Option<u32>,
    held: Vec<(u32, Vec<u8>)>,
    held_bytes: usize,
    /// Bytes delivered so far (not counting gaps).
    pub delivered: u64,
    /// Bytes skipped over as gaps.
    pub lost: u64,
}

/// Signed distance from `b` to `a` in sequence space.
fn diff(a: u32, b: u32) -> i64 {
    i64::from(a.wrapping_sub(b) as i32)
}

impl Reassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// A SYN: data starts at `isn + 1`.
    pub fn syn(&mut self, isn: u32) {
        if self.next.is_none() {
            self.next = Some(isn.wrapping_add(1));
        }
    }

    /// Bytes waiting for a hole to fill.
    pub fn held_bytes(&self) -> usize {
        self.held_bytes
    }

    /// Add a segment. `data` is what was captured; `wire_len` is its
    /// length on the wire (more when the capture was truncated). Returns
    /// whatever can now be delivered in order.
    pub fn push(&mut self, seq: u32, data: &[u8], wire_len: usize) -> Vec<Chunk> {
        let mut out = Vec::new();
        if wire_len == 0 {
            return out;
        }
        let next = *self.next.get_or_insert(seq);
        let d = diff(seq, next);
        if d > i64::from(MAX_AHEAD) || d < -i64::from(MAX_AHEAD) {
            return out;
        }
        if d > 0 {
            // Ahead of a hole: hold it.
            if self.held.iter().any(|(s, _)| *s == seq) {
                return out;
            }
            let mut seg = data.to_vec();
            // A truncated capture (snaplen): keep the bytes we have; the
            // missing tail becomes a hole, reported as a gap.
            seg.truncate(wire_len);
            self.held_bytes += seg.len();
            self.held.push((seq, seg));
            if self.held.len() > MAX_HELD_SEGMENTS || self.held_bytes > MAX_HELD_BYTES {
                self.skip_to_held(&mut out);
            }
            return out;
        }
        // At or behind `next`: trim what was already delivered.
        let behind = (-d) as usize;
        if behind >= wire_len {
            return out; // pure retransmission
        }
        self.deliver(&data[behind.min(data.len())..], wire_len - behind, &mut out);
        self.drain_held(&mut out);
        out
    }

    fn deliver(&mut self, data: &[u8], wire_len: usize, out: &mut Vec<Chunk>) {
        let Some(next) = self.next else { return };
        if !data.is_empty() {
            self.delivered += data.len() as u64;
            out.push(Chunk::Data(data.to_vec()));
        }
        let missing = wire_len.saturating_sub(data.len());
        if missing > 0 {
            self.lost += missing as u64;
            out.push(Chunk::Gap(missing as u32));
        }
        self.next = Some(next.wrapping_add(wire_len as u32));
    }

    /// Deliver held segments that are now contiguous.
    fn drain_held(&mut self, out: &mut Vec<Chunk>) {
        loop {
            let Some(next) = self.next else { return };
            let Some(i) = self.held.iter().position(|(s, _)| diff(*s, next) <= 0) else {
                return;
            };
            let (seq, seg) = self.held.swap_remove(i);
            self.held_bytes -= seg.len();
            let behind = (-diff(seq, next)) as usize;
            if behind < seg.len() {
                let len = seg.len() - behind;
                self.deliver(&seg[behind..], len, out);
            }
        }
    }

    /// Give up on the hole before the earliest held segment.
    fn skip_to_held(&mut self, out: &mut Vec<Chunk>) {
        let Some(next) = self.next else { return };
        let Some(first) = self
            .held
            .iter()
            .map(|(s, _)| *s)
            .min_by_key(|s| diff(*s, next))
        else {
            return;
        };
        let gap = diff(first, next);
        if gap > 0 {
            self.lost += gap as u64;
            out.push(Chunk::Gap(gap as u32));
            self.next = Some(first);
        }
        self.drain_held(out);
    }

    /// The connection ended (FIN, RST or idle): flush held data, reporting
    /// the holes before it.
    pub fn finish(&mut self) -> Vec<Chunk> {
        let mut out = Vec::new();
        while !self.held.is_empty() {
            self.skip_to_held(&mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(chunks: &[Chunk]) -> Vec<u8> {
        chunks
            .iter()
            .flat_map(|c| match c {
                Chunk::Data(d) => d.clone(),
                Chunk::Gap(n) => vec![b'?'; *n as usize],
            })
            .collect()
    }

    #[test]
    fn in_order() {
        let mut r = Reassembler::new();
        r.syn(99);
        let mut got = r.push(100, b"hello ", 6);
        got.extend(r.push(106, b"world", 5));
        assert_eq!(data(&got), b"hello world");
        assert_eq!(r.delivered, 11);
    }

    #[test]
    fn out_of_order_and_duplicates() {
        let mut r = Reassembler::new();
        r.syn(0);
        let mut got = r.push(7, b"world", 5);
        assert!(got.is_empty());
        got.extend(r.push(7, b"world", 5)); // duplicate of a held one
        got.extend(r.push(1, b"hello ", 6));
        got.extend(r.push(1, b"hello ", 6)); // retransmission
        got.extend(r.push(4, b"lo wo", 5)); // overlap
        got.extend(r.push(12, b"!", 1));
        assert_eq!(data(&got), b"hello world!");
        assert_eq!(r.held_bytes(), 0);
    }

    #[test]
    fn partial_overlap_is_trimmed() {
        let mut r = Reassembler::new();
        let mut got = r.push(1000, b"abcd", 4);
        got.extend(r.push(1002, b"cdef", 4));
        assert_eq!(data(&got), b"abcdef");
    }

    #[test]
    fn missing_segment_is_a_gap_at_finish() {
        let mut r = Reassembler::new();
        r.syn(0);
        let mut got = r.push(1, b"aaa", 3);
        got.extend(r.push(7, b"ccc", 3)); // 4..7 lost
        assert_eq!(data(&got), b"aaa");
        got.extend(r.finish());
        assert_eq!(got.last(), Some(&Chunk::Data(b"ccc".to_vec())));
        assert_eq!(data(&got), b"aaa???ccc");
        assert_eq!(r.lost, 3);
    }

    #[test]
    fn hole_is_skipped_when_buffer_bound_is_hit() {
        let mut r = Reassembler::new();
        r.syn(0);
        r.push(1, b"x", 1);
        // 1 byte lost at seq 2; then far more than the bound arrives.
        let seg = vec![b'y'; 1000];
        let mut got = Vec::new();
        let mut seq = 3u32;
        for _ in 0..300 {
            got.extend(r.push(seq, &seg, seg.len()));
            seq += 1000;
            assert!(r.held_bytes() <= MAX_HELD_BYTES);
        }
        assert_eq!(got.first(), Some(&Chunk::Gap(1)));
        assert_eq!(r.delivered, 1 + 300 * 1000);
    }

    #[test]
    fn sequence_wraparound() {
        let mut r = Reassembler::new();
        r.syn(u32::MAX - 2);
        let mut got = r.push(u32::MAX - 1, b"ab", 2);
        got.extend(r.push(0, b"cd", 2));
        assert_eq!(data(&got), b"abcd");
    }

    #[test]
    fn truncated_capture_reports_the_missing_tail() {
        let mut r = Reassembler::new();
        let got = r.push(10, b"abc", 10);
        assert_eq!(got, vec![Chunk::Data(b"abc".to_vec()), Chunk::Gap(7)]);
        let got = r.push(20, b"z", 1);
        assert_eq!(got, vec![Chunk::Data(b"z".to_vec())]);
    }

    #[test]
    fn garbage_sequence_numbers_are_ignored() {
        let mut r = Reassembler::new();
        r.push(0, b"a", 1);
        assert!(r.push(0x4000_0000, b"far", 3).is_empty());
        assert_eq!(r.held_bytes(), 0);
        assert!(r.push(1, b"", 0).is_empty());
    }
}
