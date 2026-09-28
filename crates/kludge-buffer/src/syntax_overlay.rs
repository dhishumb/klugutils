//! Merge syntax spans with the buffer's overlays into what edtui renders.
//!
//! edtui applies a highlight by *replacing* a span's style, so a
//! diagnostic or bracket colour laid over a token used to wipe its
//! foreground. Here every overlay is `patch`ed onto the syntax style
//! instead, and the result is one disjoint set of highlights covering
//! every char of the window — the plain-text highlighter handed to edtui
//! then only selects its span-splitting path, and its own foreground is
//! never visible.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use edtui::syntect::highlighting::{Theme, ThemeSet};
use edtui::syntect::parsing::{SyntaxSet, SyntaxSetBuilder};
use edtui::{Highlight, Index2, Lines, RowIndex, SyntaxHighlighter};
use ratatui::style::Style;

use crate::syntax::SyntaxCache;

/// A highlighter whose only job is to put edtui on its span-splitting
/// render path (per-row `O(highlights on the row)`), rather than the
/// first-match path, which is `O(chars × highlights)`.
pub(crate) fn splitting_highlighter() -> SyntaxHighlighter {
    static SETS: OnceLock<(Arc<SyntaxSet>, Arc<ThemeSet>)> = OnceLock::new();
    let (ss, ts) = SETS.get_or_init(|| {
        let mut b = SyntaxSetBuilder::new();
        b.add_plain_text_syntax();
        (Arc::new(b.build()), Arc::new(ThemeSet::new()))
    });
    let plain = ss.find_syntax_plain_text().clone();
    SyntaxHighlighter::with_sets(Theme::default(), ts.clone(), plain, ss.clone())
}

/// The rows to style: last frame's padded window plus a screen around the
/// cursor, clamped to the document and merged when they touch.
pub(crate) fn syntax_windows(
    rows: &Range<usize>,
    cursor_row: usize,
    height: usize,
    total: usize,
) -> Vec<Range<usize>> {
    let clamp = |r: Range<usize>| r.start.min(total)..r.end.min(total);
    let a = clamp(rows.clone());
    let b = clamp(cursor_row.saturating_sub(height)..cursor_row.saturating_add(height + 1));
    let (first, second) = if a.start <= b.start { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(2);
    if second.start <= first.end {
        out.push(first.start..first.end.max(second.end));
    } else {
        out.push(first);
        out.push(second);
    }
    out.retain(|r| !r.is_empty());
    out
}

/// Flatten syntax spans + `existing` + `extra` overlays for `windows`.
///
/// Overlays are patched in order (`existing` first, then `extra`) over the
/// syntax style. `None` when the window has nothing to style at all, so
/// the caller can leave edtui on its plain path.
pub(crate) fn flatten(
    lines: &Lines,
    windows: &[Range<usize>],
    cache: &mut SyntaxCache,
    existing: &[Highlight],
    extra: &[Highlight],
) -> Option<Vec<Highlight>> {
    let upto = windows.iter().map(|w| w.end).max()?;
    let lo = windows.iter().map(|w| w.start).min()?;
    cache.ensure(lines, windows);
    let overlays: Vec<&Highlight> = existing
        .iter()
        .chain(extra.iter())
        .filter(|h| h.start().row < upto && h.end().row >= lo)
        .collect();

    let mut out = Vec::new();
    let mut styled = false;
    let mut bounds: Vec<usize> = Vec::new();
    let mut row_overlays: Vec<(usize, usize, Style)> = Vec::new();
    for row in windows.iter().flat_map(Clone::clone) {
        let len = lines.get(RowIndex::new(row)).map_or(0, Vec::len);
        if len == 0 {
            continue;
        }
        let syn = cache.spans(row).unwrap_or(&[]);
        row_overlays.clear();
        for h in overlays.iter().filter(|h| h.contains_row(row)) {
            if let Some((s, e)) = h.get_columns_in_row(row, len) {
                let e = (e + 1).min(len);
                if s < e {
                    row_overlays.push((s, e, h.style));
                }
            }
        }
        if syn.is_empty() && row_overlays.is_empty() {
            out.push(Highlight::new(
                Index2::new(row, 0),
                Index2::new(row, len - 1),
                Style::default(),
            ));
            continue;
        }
        styled = true;
        bounds.clear();
        bounds.extend([0, len]);
        for sp in syn {
            bounds.extend([sp.cols.start.min(len), sp.cols.end.min(len)]);
        }
        for &(s, e, _) in &row_overlays {
            bounds.extend([s, e]);
        }
        bounds.sort_unstable();
        bounds.dedup();
        let mut si = 0;
        let first = out.len();
        for seg in bounds.windows(2) {
            let (a, b) = (seg[0], seg[1]);
            while si < syn.len() && syn[si].cols.end <= a {
                si += 1;
            }
            let mut style = match syn.get(si) {
                Some(sp) if sp.cols.start <= a => sp.style,
                _ => Style::default(),
            };
            for &(s, e, st) in &row_overlays {
                if s <= a && a < e {
                    style = style.patch(st);
                }
            }
            let can_extend = out.len() > first;
            match out.last_mut() {
                Some(last) if can_extend && last.style == style && last.end.col + 1 == a => {
                    last.end.col = b - 1;
                }
                _ => out.push(Highlight::new(
                    Index2::new(row, a),
                    Index2::new(row, b - 1),
                    style,
                )),
            }
        }
    }
    styled.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_merge_when_touching_and_split_when_apart() {
        assert_eq!(syntax_windows(&(0..30), 5, 10, 1000), vec![0..30]);
        assert_eq!(
            syntax_windows(&(0..30), 500, 10, 1000),
            vec![0..30, 490..511]
        );
        assert_eq!(syntax_windows(&(0..30), 500, 10, 20), vec![0..20]);
    }
}
