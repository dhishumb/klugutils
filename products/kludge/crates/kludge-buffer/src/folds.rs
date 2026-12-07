//! Code folding: where folds are, which are closed, and which rows that
//! hides.
//!
//! Fold state is per view (like the cursor): the text is shared between
//! sessions through `SharedDocs`, but which blocks one terminal has
//! folded is its own business. edtui only learns the hidden rows
//! (`EditorState::hidden`); everything else lives here.

use std::collections::BTreeSet;
use std::hash::Hash;

/// The hidden-row set a [`FoldState`] yields, for hosts that walk visible
/// rows themselves (the HTTP tab's response view).
pub use edtui::HiddenRows;
use edtui::{Lines, RowIndex};

/// One foldable block. `start` is the header row, which stays visible
/// when the fold is closed; `end` is inclusive. Both 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FoldRange {
    pub start: usize,
    pub end: usize,
}

impl FoldRange {
    /// Whether `row` is inside the block (header included).
    #[must_use]
    pub fn contains(&self, row: usize) -> bool {
        self.start <= row && row <= self.end
    }

    /// Rows hidden when closed.
    #[must_use]
    pub fn hidden_len(&self) -> usize {
        self.end - self.start
    }
}

/// Where the current fold ranges came from — shown in the modeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FoldSource {
    #[default]
    Indent,
    Markdown,
    Lsp,
}

impl FoldSource {
    /// The modeline label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Indent => "fold:indent",
            Self::Markdown => "fold:md",
            Self::Lsp => "fold:lsp",
        }
    }
}

/// Fold ranges plus the set of closed ones, keyed by header row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldState {
    /// Sorted by `start`; at most one range per header row.
    pub ranges: Vec<FoldRange>,
    pub closed: BTreeSet<usize>,
    pub source: FoldSource,
}

impl FoldState {
    /// Replace the ranges, keeping a closed header only if a range still
    /// starts there.
    pub fn set_ranges(&mut self, mut ranges: Vec<FoldRange>, source: FoldSource) {
        ranges.retain(|r| r.end > r.start);
        // One range per header: the longest wins (LSP servers sometimes
        // report a region and a block starting on one line).
        ranges.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        ranges.dedup_by_key(|r| r.start);
        self.ranges = ranges;
        self.source = source;
        let starts: BTreeSet<usize> = self.ranges.iter().map(|r| r.start).collect();
        self.closed.retain(|h| starts.contains(h));
    }

    /// The range whose header is `row`.
    #[must_use]
    pub fn at_header(&self, row: usize) -> Option<FoldRange> {
        self.ranges
            .binary_search_by_key(&row, |r| r.start)
            .ok()
            .map(|i| self.ranges[i])
    }

    /// The innermost (shortest) range containing `row`.
    #[must_use]
    pub fn innermost_containing(&self, row: usize) -> Option<FoldRange> {
        // Ranges starting after `row` can't contain it.
        let upto = self.ranges.partition_point(|r| r.start <= row);
        self.ranges[..upto]
            .iter()
            .filter(|r| r.contains(row))
            .min_by_key(|r| r.end - r.start)
            .copied()
    }

    /// Whether the fold headed at `start` is closed.
    #[must_use]
    pub fn is_closed(&self, start: usize) -> bool {
        self.closed.contains(&start)
    }

    /// The innermost *closed* fold containing `row`, if any.
    #[must_use]
    pub fn innermost_closed_containing(&self, row: usize) -> Option<FoldRange> {
        let upto = self.ranges.partition_point(|r| r.start <= row);
        self.ranges[..upto]
            .iter()
            .filter(|r| r.contains(row) && self.closed.contains(&r.start))
            .min_by_key(|r| r.end - r.start)
            .copied()
    }

    /// The innermost *open* fold containing `row`, if any.
    #[must_use]
    pub fn innermost_open_containing(&self, row: usize) -> Option<FoldRange> {
        let upto = self.ranges.partition_point(|r| r.start <= row);
        self.ranges[..upto]
            .iter()
            .filter(|r| r.contains(row) && !self.closed.contains(&r.start))
            .min_by_key(|r| r.end - r.start)
            .copied()
    }

    /// Open every closed fold that hides `row`. Returns whether any did.
    pub fn open_containing(&mut self, row: usize) -> bool {
        let hiding: Vec<usize> = self
            .ranges
            .iter()
            .filter(|r| r.start < row && row <= r.end && self.closed.contains(&r.start))
            .map(|r| r.start)
            .collect();
        for h in &hiding {
            self.closed.remove(h);
        }
        !hiding.is_empty()
    }

    /// Open every closed fold whose rows (header included) intersect
    /// `from..=to` — what an edit touching those rows must do first.
    pub fn open_touching(&mut self, from: usize, to: usize) -> bool {
        let hit: Vec<usize> = self
            .ranges
            .iter()
            .filter(|r| r.start <= to && from <= r.end && self.closed.contains(&r.start))
            .map(|r| r.start)
            .collect();
        for h in &hit {
            self.closed.remove(h);
        }
        !hit.is_empty()
    }

    /// Close every fold.
    pub fn close_all(&mut self) {
        self.closed = self.ranges.iter().map(|r| r.start).collect();
    }

    /// Open every fold.
    pub fn open_all(&mut self) {
        self.closed.clear();
    }

    /// Adjust for an edit that changed the line count by `delta`,
    /// starting at `first_row`: headers at or below it move with the
    /// text, headers inside a deleted span are dropped. The ranges move
    /// the same way until the next recompute replaces them.
    pub fn shift_for_edit(&mut self, first_row: usize, delta: isize) {
        if delta == 0 {
            return;
        }
        let shift = |row: usize| -> Option<usize> {
            if row < first_row {
                return Some(row);
            }
            if delta > 0 {
                return Some(row + delta as usize);
            }
            let d = delta.unsigned_abs();
            if row < first_row + d {
                None
            } else {
                Some(row - d)
            }
        };
        self.closed = self.closed.iter().filter_map(|h| shift(*h)).collect();
        self.ranges = self
            .ranges
            .iter()
            .filter_map(|r| {
                let start = shift(r.start)?;
                let end = shift(r.end)
                    .unwrap_or(first_row.saturating_sub(1))
                    .max(start);
                Some(FoldRange { start, end })
            })
            .filter(|r| r.end > r.start)
            .collect();
    }

    /// The rows edtui must skip: `start+1..=end` of each *outermost*
    /// closed fold (a closed fold inside a closed fold is already hidden).
    #[must_use]
    pub fn hidden_rows(&self) -> HiddenRows {
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        let mut covered_to: Option<usize> = None;
        for r in &self.ranges {
            if !self.closed.contains(&r.start) {
                continue;
            }
            if covered_to.is_some_and(|end| r.start <= end) {
                continue;
            }
            out.push(r.start + 1..r.end + 1);
            covered_to = Some(r.end);
        }
        HiddenRows::new(out)
    }

    /// Whether the header row `start` is drawn: no closed fold hides it.
    #[must_use]
    pub fn header_visible(&self, start: usize) -> bool {
        !self
            .ranges
            .iter()
            .take_while(|r| r.start < start)
            .any(|r| start <= r.end && self.closed.contains(&r.start))
    }

    /// The next visible fold header after `row` (`zj`; `closed_only`
    /// for `zJ`). Headers inside a closed fold are skipped — they aren't
    /// on screen, and landing there would only snap back.
    #[must_use]
    pub fn next_header(&self, row: usize, closed_only: bool) -> Option<usize> {
        let from = self.ranges.partition_point(|r| r.start <= row);
        self.ranges[from..]
            .iter()
            .map(|r| r.start)
            .find(|&s| (!closed_only || self.is_closed(s)) && self.header_visible(s))
    }

    /// The previous visible fold header before `row` (`zk`; `closed_only`
    /// for `zK`).
    #[must_use]
    pub fn prev_header(&self, row: usize, closed_only: bool) -> Option<usize> {
        let upto = self.ranges.partition_point(|r| r.start < row);
        self.ranges[..upto]
            .iter()
            .rev()
            .map(|r| r.start)
            .find(|&s| (!closed_only || self.is_closed(s)) && self.header_visible(s))
    }

    /// `]z`: the last line of the innermost *open* fold containing `row`
    /// that ends below it (so a repeat from the end walks outwards).
    #[must_use]
    pub fn open_fold_end(&self, row: usize) -> Option<usize> {
        let upto = self.ranges.partition_point(|r| r.start <= row);
        self.ranges[..upto]
            .iter()
            .filter(|r| r.contains(row) && r.end > row && !self.is_closed(r.start))
            .min_by_key(|r| r.end - r.start)
            .map(|r| r.end)
    }

    /// `[z`: the header of the innermost *open* fold containing `row`
    /// that starts above it.
    #[must_use]
    pub fn open_fold_start(&self, row: usize) -> Option<usize> {
        let upto = self.ranges.partition_point(|r| r.start < row);
        self.ranges[..upto]
            .iter()
            .filter(|r| r.contains(row) && !self.is_closed(r.start))
            .min_by_key(|r| r.end - r.start)
            .map(|r| r.start)
    }
}

/// Per-view fold bookkeeping owned by `Buffer`.
#[derive(Debug, Default)]
pub struct FoldView {
    /// Only the Editor tab folds; host editors (commit box, notes) don't.
    pub(crate) enabled: bool,
    pub(crate) state: FoldState,
    /// Recomputes so far — test hook, like `syntax_parses`.
    pub(crate) computes: usize,
    /// The text revision `state` was computed for.
    pub(crate) computed_rev: Option<u64>,
    /// Line hashes at the last compute, to find the first changed row.
    pub(crate) hashes: Vec<u64>,
    /// The latest LSP `foldingRange` answer, shifted across edits until
    /// the next one lands. `None` = no LSP ranges; use the fallbacks.
    pub(crate) lsp_ranges: Option<Vec<FoldRange>>,
    /// When to (re)request LSP ranges — on open, and 500 ms after edits.
    pub(crate) lsp_due: Option<std::time::Instant>,
    /// Tab width the indent fallback measured with.
    pub(crate) tab_width: usize,
    /// The indent / Markdown fallback's row signatures and ranges at the
    /// last compute (only while a fallback was the source).
    pub(crate) fallback_cache: Option<FoldCache>,
}

fn row_chars(lines: &Lines, r: usize) -> &[char] {
    lines.get(RowIndex::new(r)).map_or(&[][..], Vec::as_slice)
}

/// vim `foldmethod=indent`. A line starts a fold when the next non-blank
/// line is indented deeper; the fold runs to the last non-blank line
/// before indentation returns to its level or shallower. Blank lines in
/// between belong to the block; trailing blank lines to the enclosing
/// one. Tabs count as `tab_width` columns.
#[must_use]
pub fn indent_folds(lines: &Lines, tab_width: usize) -> Vec<FoldRange> {
    let tw = tab_width.max(1);
    let indents: Vec<Option<usize>> = (0..lines.len())
        .map(|r| indent_of(row_chars(lines, r), tw))
        .collect();
    indent_folds_from(&indents)
}

/// A row's indent in columns for [`indent_folds`] (tabs `tw` wide);
/// `None` for a blank row.
pub(crate) fn indent_of(chars: &[char], tw: usize) -> Option<usize> {
    let mut w = 0;
    for &c in chars {
        match c {
            ' ' => w += 1,
            '\t' => w += tw,
            c if c.is_whitespace() => w += 1,
            _ => return Some(w),
        }
    }
    None // blank
}

/// Which fallback fold ranges a [`FoldCache`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FallbackKind {
    /// [`indent_folds`] at this tab width.
    Indent(usize),
    /// [`markdown_folds`].
    Markdown,
}

impl FallbackKind {
    /// What the fallback reads of one row, packed into a `u32`: the
    /// ranges are a function of these alone.
    pub(crate) fn sig(self, chars: &[char]) -> u32 {
        match self {
            // `u32::MAX`: blank.
            Self::Indent(tw) => {
                indent_of(chars, tw).map_or(u32::MAX, |w| w.min(u32::MAX as usize - 1) as u32)
            }
            Self::Markdown => md_sig(chars),
        }
    }

    /// The ranges over every row's [`FallbackKind::sig`].
    pub(crate) fn ranges(self, sigs: &[u32]) -> Vec<FoldRange> {
        match self {
            Self::Indent(_) => {
                let indents: Vec<Option<usize>> = sigs
                    .iter()
                    .map(|&s| (s != u32::MAX).then_some(s as usize))
                    .collect();
                indent_folds_from(&indents)
            }
            Self::Markdown => markdown_folds_from(sigs),
        }
    }
}

/// A fallback's row signatures and the ranges they gave, kept so a key
/// that changes no row's signature and no row count (typing inside a
/// line) reuses the ranges, and one that does measures only its rows.
#[derive(Debug, Clone)]
pub(crate) struct FoldCache {
    pub(crate) kind: FallbackKind,
    pub(crate) sigs: Vec<u32>,
    pub(crate) ranges: Vec<FoldRange>,
}

/// [`indent_folds`] over each row's [`indent_of`].
pub(crate) fn indent_folds_from(indents: &[Option<usize>]) -> Vec<FoldRange> {
    let n = indents.len();
    let mut out: Vec<FoldRange> = Vec::new();
    // (header row, header indent)
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut last_nonblank: Option<usize> = None;
    let mut rows = (0..n).filter_map(|r| indents[r].map(|d| (r, d))).peekable();
    while let Some((r, d)) = rows.next() {
        while let Some(&(h, hd)) = stack.last() {
            if hd < d {
                break;
            }
            stack.pop();
            if let Some(end) = last_nonblank
                && end > h
            {
                out.push(FoldRange { start: h, end });
            }
        }
        if let Some(&(_, nd)) = rows.peek()
            && nd > d
        {
            stack.push((r, d));
        }
        last_nonblank = Some(r);
    }
    while let Some((h, _)) = stack.pop() {
        if let Some(end) = last_nonblank
            && end > h
        {
            out.push(FoldRange { start: h, end });
        }
    }
    out.sort();
    out
}

fn heading_level(chars: &[char]) -> Option<usize> {
    let lead = chars.iter().take_while(|c| **c == ' ').count();
    if lead > 3 {
        return None;
    }
    let hashes = chars[lead..].iter().take_while(|c| **c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    match chars.get(lead + hashes) {
        None => Some(hashes),
        Some(c) if c.is_whitespace() => Some(hashes),
        _ => None,
    }
}

fn is_fence(chars: &[char]) -> bool {
    let lead = chars.iter().take_while(|c| **c == ' ').count();
    let t = &chars[lead..];
    t.starts_with(&['`', '`', '`']) || t.starts_with(&['~', '~', '~'])
}

/// What [`markdown_folds`] reads of a row: bit 0 a fence, bit 1 blank
/// (whitespace only), bits 2.. the heading level (0: not a heading).
fn md_sig(chars: &[char]) -> u32 {
    u32::from(is_fence(chars))
        | (u32::from(chars.iter().all(|c| c.is_whitespace())) << 1)
        | ((heading_level(chars).unwrap_or(0) as u32) << 2)
}

/// Markdown: a heading folds everything up to the next heading of the
/// same or a higher level. `#` lines inside fenced code are not headings.
#[must_use]
pub fn markdown_folds(lines: &Lines) -> Vec<FoldRange> {
    let sigs: Vec<u32> = (0..lines.len())
        .map(|r| md_sig(row_chars(lines, r)))
        .collect();
    markdown_folds_from(&sigs)
}

/// [`markdown_folds`] over every row's [`md_sig`].
fn markdown_folds_from(sigs: &[u32]) -> Vec<FoldRange> {
    let n = sigs.len();
    let mut headings: Vec<(usize, usize)> = Vec::new();
    let mut in_fence = false;
    for (r, &sig) in sigs.iter().enumerate() {
        if sig & 1 == 1 {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let level = (sig >> 2) as usize;
        if level > 0 {
            headings.push((r, level));
        }
    }
    let mut out = Vec::new();
    for (i, &(r, level)) in headings.iter().enumerate() {
        let next = headings[i + 1..]
            .iter()
            .find(|(_, l)| *l <= level)
            .map_or(n, |(nr, _)| *nr);
        let mut end = next.saturating_sub(1);
        // Blank lines before the next heading read as separation.
        while end > r && sigs[end] & 2 == 2 {
            end -= 1;
        }
        if end > r {
            out.push(FoldRange { start: r, end });
        }
    }
    out
}

/// Convert an LSP `foldingRange` answer. LSP lines are 0-based like
/// ours. Ranges that hide nothing are dropped, and `comment` / `imports`
/// ranges must hide at least two lines to be worth a fold.
#[must_use]
pub fn from_lsp(ranges: &[lsp_types::FoldingRange]) -> Vec<FoldRange> {
    use lsp_types::FoldingRangeKind;
    ranges
        .iter()
        .filter_map(|r| {
            let start = r.start_line as usize;
            let end = r.end_line as usize;
            if end <= start {
                return None;
            }
            let minor = matches!(
                r.kind,
                Some(FoldingRangeKind::Comment | FoldingRangeKind::Imports)
            );
            if minor && end - start < 2 {
                return None;
            }
            Some(FoldRange { start, end })
        })
        .collect()
}

/// One hash per line — how a recompute finds the first changed row
/// without keeping a copy of the old text.
#[must_use]
pub fn line_hashes(lines: &Lines) -> Vec<u64> {
    lines
        .iter_row()
        .map(|r| crate::syntax::hash_chars(r))
        .collect()
}

/// First row that differs between two hash lists, and the change in
/// line count.
#[must_use]
pub fn first_change(old: &[u64], new: &[u64]) -> (usize, isize) {
    let first = old
        .iter()
        .zip(new)
        .position(|(a, b)| a != b)
        .unwrap_or(old.len().min(new.len()));
    (first, new.len() as isize - old.len() as isize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fr(start: usize, end: usize) -> FoldRange {
        FoldRange { start, end }
    }

    /// Plan test 1.
    #[test]
    fn indent_folds_nest_and_keep_inner_blanks() {
        let py = Lines::from(
            "class A:\n    def f(self):\n        x = 1\n\n        y = 2\n    z = 3\nprint()\n",
        );
        assert_eq!(indent_folds(&py, 4), vec![fr(0, 5), fr(1, 4)]);

        let flat = Lines::from("a\nb\n\nc\n");
        assert!(indent_folds(&flat, 4).is_empty());

        // A tab counts as `tab_width`: one tab (4) is deeper than 2 spaces.
        let tabs = Lines::from("a:\n  b:\n\tc\nd\n");
        assert_eq!(indent_folds(&tabs, 4), vec![fr(0, 2), fr(1, 2)]);
        // At width 2 the tab is level with the spaces: no inner fold.
        assert_eq!(indent_folds(&tabs, 2), vec![fr(0, 2)]);
    }

    /// Plan test 2.
    #[test]
    fn markdown_folds_nest_and_skip_fences() {
        let md = Lines::from("# A\na\n## B\nb\n## C\nc\n# D\nd\n");
        assert_eq!(
            markdown_folds(&md),
            vec![fr(0, 5), fr(2, 3), fr(4, 5), fr(6, 7)]
        );

        let fenced = Lines::from("# A\n```\n# not a heading\n```\ntail\n");
        assert_eq!(markdown_folds(&fenced), vec![fr(0, 4)]);
    }

    #[test]
    fn hidden_rows_are_outermost_closed_bodies() {
        let mut s = FoldState::default();
        s.set_ranges(vec![fr(0, 9), fr(2, 4), fr(12, 15)], FoldSource::Indent);
        s.closed.extend([0, 2, 12]);
        assert_eq!(s.hidden_rows().ranges(), &[1..10, 13..16]);
        s.closed.remove(&0);
        assert_eq!(s.hidden_rows().ranges(), &[3..5, 13..16]);
    }

    #[test]
    fn shift_moves_headers_below_the_edit() {
        let mut s = FoldState::default();
        s.set_ranges(vec![fr(5, 8)], FoldSource::Indent);
        s.closed.insert(5);
        s.shift_for_edit(2, 3);
        assert_eq!(s.closed.iter().copied().collect::<Vec<_>>(), vec![8]);
        assert_eq!(s.ranges, vec![fr(8, 11)]);
        s.shift_for_edit(8, -1);
        assert!(s.closed.is_empty(), "a deleted header forgets its fold");
    }

    /// Plan test 11 (conversion half).
    #[test]
    fn lsp_ranges_convert_and_filter() {
        use lsp_types::{FoldingRange, FoldingRangeKind};
        let r = |s, e, kind| FoldingRange {
            start_line: s,
            end_line: e,
            kind,
            ..FoldingRange::default()
        };
        let got = from_lsp(&[
            r(0, 5, None),
            r(7, 8, Some(FoldingRangeKind::Comment)),
            r(9, 12, Some(FoldingRangeKind::Comment)),
            r(13, 13, None),
            r(20, 21, Some(FoldingRangeKind::Imports)),
        ]);
        // LSP lines and FoldRange rows are both 0-based: line 0 is the
        // file's first line (1 in the gutter), so the numbers pass
        // through unchanged.
        assert_eq!(got, vec![fr(0, 5), fr(9, 12)]);
    }
}
