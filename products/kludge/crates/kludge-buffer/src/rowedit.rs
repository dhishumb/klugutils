//! What a key changed, in rows: the one diff a text change takes, handed
//! to everything derived from the text (the syntax and bracket caches, the
//! fold hashes, the LSP edit, `last_sent_text`) so each updates the rows
//! the edit touched instead of walking the whole file again.

use edtui::{Lines, RowIndex};

/// Rows `first..old_end` of the old text became rows `first..new_end` of
/// the new one; every row before `first` and every row from `old_end` on
/// (`new_end` on, in the new text) is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowEdit {
    pub first: usize,
    pub old_end: usize,
    pub new_end: usize,
}

impl RowEdit {
    /// The change in the number of rows.
    #[must_use]
    pub fn delta(&self) -> isize {
        self.new_end as isize - self.old_end as isize
    }

    /// `self` (old -> mid) followed by `next` (mid -> new), as one edit
    /// old -> new. It may cover rows that came out equal; never fewer.
    #[must_use]
    pub fn then(self, next: RowEdit) -> RowEdit {
        let first = self.first.min(next.first);
        // The changed rows of both, in the middle text's rows.
        let end_mid = self.new_end.max(next.old_end);
        RowEdit {
            first,
            old_end: (end_mid as isize - self.delta()) as usize,
            new_end: (end_mid as isize + next.delta()) as usize,
        }
    }
}

/// What changed in the text since a consumer last took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing noted.
    Clean,
    /// Exactly these rows (one edit, or several composed).
    Rows(RowEdit),
    /// Something, somewhere: start over.
    Unknown,
}

/// The changes one consumer has not seen yet, tied to the buffer's
/// `text_rev`: a row edit is only trusted when every revision bump since
/// the consumer last looked was noted with its rows. A text change made
/// anywhere without its rows (or a bump nobody noted) therefore reads as
/// [`Change::Unknown`], never as a smaller edit than really happened.
#[derive(Clone, Copy, Debug)]
pub struct ChangeLog {
    change: Change,
    rev: u64,
}

impl Default for ChangeLog {
    fn default() -> Self {
        Self {
            change: Change::Unknown,
            rev: 0,
        }
    }
}

impl ChangeLog {
    /// A change whose rows are not known.
    pub fn unknown(&mut self) {
        self.change = Change::Unknown;
    }

    /// The text went from revision `rev - 1` to `rev` by `e`.
    pub fn rows(&mut self, e: RowEdit, rev: u64) {
        self.change = match self.change {
            _ if self.rev.wrapping_add(1) != rev => Change::Unknown,
            Change::Clean => Change::Rows(e),
            Change::Rows(p) => Change::Rows(p.then(e)),
            Change::Unknown => Change::Unknown,
        };
        self.rev = rev;
    }

    /// Anything noted (without consuming it).
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.change != Change::Clean
    }

    /// What changed, as seen at revision `rev`, and start over from there.
    /// Rows noted against an older revision than `rev` read as `Unknown`.
    pub fn take(&mut self, rev: u64) -> Change {
        let c = match self.change {
            Change::Rows(_) if self.rev != rev => Change::Unknown,
            c => c,
        };
        self.change = Change::Clean;
        self.rev = rev;
        c
    }

    /// [`ChangeLog::take`] for a consumer keyed on `text_rev` itself: a
    /// revision that moved with nothing noted is `Unknown` too.
    pub fn take_strict(&mut self, rev: u64) -> Change {
        let c = match self.change {
            _ if self.rev != rev => Change::Unknown,
            c => c,
        };
        self.change = Change::Clean;
        self.rev = rev;
        c
    }
}

fn row(lines: &Lines, r: usize) -> &[char] {
    lines.get(RowIndex::new(r)).map_or(&[][..], Vec::as_slice)
}

/// The rows that differ between `old` and `new`: the longest common run
/// of rows from the top, then from the bottom (never overlapping it).
/// `None` when they are equal.
#[must_use]
pub fn row_diff(old: &[Vec<char>], new: &Lines) -> Option<RowEdit> {
    let (a, b) = (old.len(), new.len());
    let first = (0..a.min(b))
        .find(|&r| old[r].as_slice() != row(new, r))
        .unwrap_or(a.min(b));
    if first == a && a == b {
        return None;
    }
    let room = a.min(b) - first;
    let tail = (0..room)
        .take_while(|&k| old[a - 1 - k].as_slice() == row(new, b - 1 - k))
        .count();
    Some(RowEdit {
        first,
        old_end: a - tail,
        new_end: b - tail,
    })
}

/// Replace rows `e.first..e.old_end` of `rows` with `new`'s rows
/// `e.first..e.new_end`: `rows` becomes a copy of `new`, copying only the
/// rows that changed.
pub fn splice_rows(rows: &mut Vec<Vec<char>>, new: &Lines, e: RowEdit) {
    let fresh = (e.first..e.new_end).map(|r| row(new, r).to_vec());
    rows.splice(e.first..e.old_end, fresh);
}

/// Byte offset where row `n` starts in `text` (rows separated by `\n`):
/// `None` past the last row. Counts newlines a chunk at a time, so the
/// scan runs at memory speed rather than a char at a time.
#[must_use]
pub fn row_start(text: &str, n: usize) -> Option<usize> {
    if n == 0 {
        return Some(0);
    }
    let bytes = text.as_bytes();
    let mut seen = 0usize;
    let mut i = 0usize;
    const CHUNK: usize = 64;
    while i + CHUNK <= bytes.len() {
        let c = bytes[i..i + CHUNK].iter().filter(|&&b| b == b'\n').count();
        if seen + c >= n {
            break;
        }
        seen += c;
        i += CHUNK;
    }
    for (j, &b) in bytes[i..].iter().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen == n {
                return Some(i + j + 1);
            }
        }
    }
    None
}

/// The text change [`RowEdit`] `e` made, in bytes of the old text: the
/// range `lo..old_hi` it replaced and the replacement `rep` (from `new`'s
/// rows). The old text is `old_rows` rows of `text`.
#[derive(Debug, PartialEq, Eq)]
pub struct TextSplice {
    pub lo: usize,
    pub old_hi: usize,
    pub rep: String,
    /// Row and UTF-16 column (the LSP's) of `lo` in the old text.
    pub lo_row: usize,
    pub lo_utf16: usize,
}

/// Where `e` lands in `text` (`old_rows` rows) and what replaces it.
/// `None` when `text` does not have the rows `e` speaks of.
#[must_use]
pub fn text_splice(text: &str, old_rows: usize, new: &Lines, e: RowEdit) -> Option<TextSplice> {
    let push_row = |s: &mut String, r: usize| s.extend(row(new, r).iter());
    if e.old_end < old_rows {
        // Rows `first..old_end`, each with its newline, become the new
        // rows, each with its newline.
        let lo = row_start(text, e.first)?;
        let old_hi = if e.old_end == e.first {
            lo
        } else {
            lo + row_start(&text[lo..], e.old_end - e.first)?
        };
        let mut rep = String::new();
        for r in e.first..e.new_end {
            push_row(&mut rep, r);
            rep.push('\n');
        }
        return Some(TextSplice {
            lo,
            old_hi,
            rep,
            lo_row: e.first,
            lo_utf16: 0,
        });
    }
    // The edit reaches the last row: the newline before it goes with it.
    if e.first == 0 {
        let mut rep = String::new();
        for r in 0..e.new_end {
            if r > 0 {
                rep.push('\n');
            }
            push_row(&mut rep, r);
        }
        return Some(TextSplice {
            lo: 0,
            old_hi: text.len(),
            rep,
            lo_row: 0,
            lo_utf16: 0,
        });
    }
    let prev = row_start(text, e.first - 1)?;
    let lo = match text[prev..].find('\n') {
        Some(k) => prev + k,
        None => text.len(),
    };
    let mut rep = String::new();
    for r in e.first..e.new_end {
        rep.push('\n');
        push_row(&mut rep, r);
    }
    Some(TextSplice {
        lo,
        old_hi: text.len(),
        rep,
        lo_row: e.first - 1,
        lo_utf16: text[prev..lo].chars().map(char::len_utf16).sum(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn rows_of(text: &str) -> Vec<Vec<char>> {
        text.split('\n').map(|r| r.chars().collect()).collect()
    }

    fn join(rows: &[Vec<char>]) -> String {
        rows.iter()
            .map(|r| r.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A small deterministic generator (no new crate).
    pub(crate) struct Rng(pub(crate) u64);
    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        pub(crate) fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// One random edit of `rows`: a char typed or deleted, a row split,
    /// joined, inserted or deleted, a block replaced.
    pub(crate) fn random_edit(rows: &mut Vec<Vec<char>>, rng: &mut Rng) {
        let alphabet = ['a', 'b', ' ', '{', '}', '"', '/', '*', 'é', '\t', '('];
        let r = rng.below(rows.len());
        match rng.below(7) {
            0 => {
                let c = alphabet[rng.below(alphabet.len())];
                let col = rng.below(rows[r].len() + 1);
                rows[r].insert(col, c);
            }
            1 if !rows[r].is_empty() => {
                let col = rng.below(rows[r].len());
                rows[r].remove(col);
            }
            2 => {
                let col = rng.below(rows[r].len() + 1);
                let rest = rows[r].split_off(col);
                rows.insert(r + 1, rest);
            }
            3 if r + 1 < rows.len() => {
                let next = rows.remove(r + 1);
                rows[r].extend(next);
            }
            4 => rows.insert(r, "new row".chars().collect()),
            5 if rows.len() > 1 => {
                rows.remove(r);
            }
            _ => {
                let n = rng.below(3);
                let end = (r + n).min(rows.len());
                let fresh: Vec<Vec<char>> = (0..rng.below(4))
                    .map(|k| format!("block {k} */ \"").chars().collect())
                    .collect();
                rows.splice(r..end, fresh);
                if rows.is_empty() {
                    rows.push(Vec::new());
                }
            }
        }
    }

    #[test]
    fn row_diff_finds_the_changed_rows() {
        let old = rows_of("a\nb\nc\nd");
        let new = Lines::from("a\nb\nX\nY\nd");
        assert_eq!(
            row_diff(&old, &new),
            Some(RowEdit {
                first: 2,
                old_end: 3,
                new_end: 4
            })
        );
        assert_eq!(row_diff(&old, &Lines::from("a\nb\nc\nd")), None);
        // Appended at the end, removed at the end.
        assert_eq!(
            row_diff(&old, &Lines::from("a\nb\nc\nd\ne")),
            Some(RowEdit {
                first: 4,
                old_end: 4,
                new_end: 5
            })
        );
        assert_eq!(
            row_diff(&old, &Lines::from("a\nb\nc")),
            Some(RowEdit {
                first: 3,
                old_end: 4,
                new_end: 3
            })
        );
        // Repeated rows: the top run wins, the bottom never overlaps it.
        assert_eq!(
            row_diff(&rows_of("x\nx"), &Lines::from("x\nx\nx")),
            Some(RowEdit {
                first: 2,
                old_end: 2,
                new_end: 3
            })
        );
    }

    /// Splicing the diff's rows and its text gives exactly the new rows
    /// and the new text, for random edits; composing two edits covers both.
    #[test]
    fn splices_match_a_rebuild_under_random_edits() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..400 {
            let mut rows = rows_of("fn main() {\n    let x = \"é\";\n}\n\n/* c */\nend");
            let mut text = join(&rows);
            let mut kept = rows.clone();
            for _ in 0..25 {
                let before = rows.clone();
                random_edit(&mut rows, &mut rng);
                let new = Lines::new(rows.clone());
                assert_eq!(new.len(), rows.len());
                let Some(e) = row_diff(&before, &new) else {
                    assert_eq!(before, rows);
                    continue;
                };
                let sp = text_splice(&text, before.len(), &new, e).expect("splice");
                // Position of `lo` in the old text.
                let head = &text[..sp.lo];
                assert_eq!(head.matches('\n').count(), sp.lo_row);
                assert_eq!(
                    head.rsplit('\n')
                        .next()
                        .unwrap_or("")
                        .chars()
                        .map(char::len_utf16)
                        .sum::<usize>(),
                    sp.lo_utf16
                );
                text.replace_range(sp.lo..sp.old_hi, &sp.rep);
                assert_eq!(text, join(&rows), "{e:?}");
                splice_rows(&mut kept, &new, e);
                assert_eq!(kept, rows);
            }
        }
    }

    #[test]
    fn then_covers_both_edits() {
        let mut rng = Rng(7);
        for _ in 0..2000 {
            let mut rows = rows_of("a\nb\nc\nd\ne\nf\ng");
            let a = rows.clone();
            random_edit(&mut rows, &mut rng);
            let b = rows.clone();
            random_edit(&mut rows, &mut rng);
            let lb = Lines::new(b.clone());
            let lc = Lines::new(rows.clone());
            let (Some(e1), Some(e2)) = (row_diff(&a, &lb), row_diff(&b, &lc)) else {
                continue;
            };
            let e = e1.then(e2);
            // Outside the composed edit, old and new rows are equal.
            assert!(e.first <= e.old_end && e.first <= e.new_end);
            assert_eq!(a.len() as isize + e.delta(), rows.len() as isize);
            assert_eq!(a[..e.first], rows[..e.first]);
            assert_eq!(a[e.old_end..], rows[e.new_end..]);
        }
    }

    #[test]
    fn row_start_counts_rows() {
        let t = "ab\n\ncd\n".repeat(40);
        let rows: Vec<&str> = t.split('\n').collect();
        let mut at = 0;
        for (n, r) in rows.iter().enumerate() {
            assert_eq!(row_start(&t, n), Some(at), "row {n}");
            at += r.len() + 1;
        }
        assert_eq!(row_start(&t, rows.len()), None);
        assert_eq!(row_start("", 0), Some(0));
        assert_eq!(row_start("", 1), None);
    }
}
