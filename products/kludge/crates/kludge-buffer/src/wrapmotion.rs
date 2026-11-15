//! Display-row motions for soft-wrapped buffers: `j` / `k` / `Down` /
//! `Up` (and `gj` / `gk`) step one *screen* row, like vim's `gj` / `gk`,
//! so every row of a wrapped paragraph can be reached.
//!
//! [`display_segments`] is edtui's wrap rule (`LineWrapper::
//! wrap_line_indent` with `break_indent_width`); `ScreenMap::build_full`
//! lays its rows out from the same function, so the motion and the
//! drawing cannot drift. [`step`] is the pure motion.

use edtui::{HiddenRows, Lines, RowIndex};

use crate::decorations::char_width;

/// The wrap inputs of a buffer's last render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewGeom {
    /// Text cells per row (the `EditorView` area width).
    pub width: usize,
    pub tab_width: usize,
    pub wrap: bool,
    /// Continuation rows start at the line's indent (only with `wrap`).
    pub break_indent: bool,
}

/// One display row of a logical line: columns `start_col..end_col`,
/// drawn from cell `x0` (a break-indented continuation row's shift).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub start_col: usize,
    pub end_col: usize,
    pub x0: usize,
}

/// The display rows `line` wraps into at `width` cells: edtui's greedy
/// rule, rows after the first `break_indent_width` narrower and shifted
/// right by it. Always at least one segment (an empty line takes a row).
#[must_use]
pub fn display_segments(
    line: &[char],
    width: usize,
    tab_width: usize,
    break_indent: bool,
) -> Vec<Segment> {
    if width == 0 {
        return vec![Segment {
            start_col: 0,
            end_col: line.len(),
            x0: 0,
        }];
    }
    let indent = if break_indent {
        edtui::break_indent_width(line, width, tab_width)
    } else {
        0
    };
    let mut out = Vec::new();
    let mut limit = width;
    let mut x0 = 0usize;
    let mut start = 0usize;
    let mut seg_width = 0usize;
    for (col, &ch) in line.iter().enumerate() {
        let cw = char_width(ch, tab_width);
        if seg_width + cw > limit {
            out.push(Segment {
                start_col: start,
                end_col: col,
                x0,
            });
            start = col;
            seg_width = 0;
            limit = width.saturating_sub(indent).max(1);
            x0 = indent;
        }
        seg_width += cw;
    }
    // edtui drops a trailing empty chunk, but an empty line still takes
    // a row.
    if start < line.len() || line.is_empty() {
        out.push(Segment {
            start_col: start,
            end_col: line.len(),
            x0,
        });
    }
    out
}

/// The segment `col` is drawn on and its screen x (the shift included).
/// A column past the text (insert mode's `len`) sits after the last.
#[must_use]
pub fn locate(line: &[char], segs: &[Segment], col: usize, tab_width: usize) -> (usize, usize) {
    let col = col.min(line.len());
    let si = segs
        .iter()
        .position(|s| col >= s.start_col && col < s.end_col)
        .unwrap_or(segs.len().saturating_sub(1));
    let seg = segs[si];
    let x = seg.x0
        + line[seg.start_col..col.max(seg.start_col)]
            .iter()
            .map(|c| char_width(*c, tab_width))
            .sum::<usize>();
    (si, x)
}

/// The column of `seg` under screen x `want`: the character whose cells
/// cover it, else the row's last character (`len` on a line's last row
/// in insert mode).
#[must_use]
pub fn col_at_x(
    line: &[char],
    seg: Segment,
    want: usize,
    last: bool,
    insert: bool,
    tab_width: usize,
) -> usize {
    if seg.start_col >= seg.end_col {
        return seg.start_col;
    }
    let mut x = seg.x0;
    for (i, &ch) in line[seg.start_col..seg.end_col].iter().enumerate() {
        let w = char_width(ch, tab_width);
        if want < x + w.max(1) {
            return seg.start_col + i;
        }
        x += w;
    }
    if last && insert {
        seg.end_col
    } else {
        seg.end_col - 1
    }
}

/// Where `count` display-row steps (`down` or up) take the cursor at
/// `(row, col)`, and the sticky x to keep for the next step. `want` is
/// the sticky x of a previous step (vim's `curswant`), `None` to take
/// the cursor's own. Rows `hidden` holds (closed folds) are skipped the
/// way edtui's `MoveDown` / `MoveUp` skip them. `None`: no display-row
/// motion applies (the cursor sits in a hidden row) - use the logical one.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn step(
    lines: &Lines,
    hidden: &HiddenRows,
    geom: ViewGeom,
    (row, col): (usize, usize),
    want: Option<usize>,
    down: bool,
    count: usize,
    insert: bool,
) -> Option<(usize, usize, usize)> {
    let n = lines.len();
    if n == 0 || row >= n || hidden.is_hidden(row) {
        return None;
    }
    let get = |r: usize| -> &[char] { lines.get(RowIndex::new(r)).map_or(&[], |l| l.as_slice()) };
    let segs_of =
        |r: usize| display_segments(get(r), geom.width, geom.tab_width, geom.break_indent);
    let len = get(row).len();
    let col = col.min(if insert { len } else { len.saturating_sub(1) });
    let mut row = row;
    let mut segs = segs_of(row);
    let (mut si, x) = locate(get(row), &segs, col, geom.tab_width);
    let want = want.unwrap_or(x);
    for _ in 0..count.max(1) {
        if down {
            if si + 1 < segs.len() {
                si += 1;
            } else if row + 1 < n
                && let Some(r) = hidden.next_visible(row, false, n)
            {
                row = r;
                segs = segs_of(row);
                si = 0;
            } else {
                break;
            }
        } else if si > 0 {
            si -= 1;
        } else if let Some(r) = hidden.next_visible(row, true, n) {
            row = r;
            segs = segs_of(row);
            si = segs.len() - 1;
        } else {
            break;
        }
    }
    let last = si + 1 == segs.len();
    let col = col_at_x(get(row), segs[si], want, last, insert, geom.tab_width);
    Some((row, col, want))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decorations::ScreenMap;
    use ratatui::layout::Rect;

    fn lines(text: &str) -> Lines {
        Lines::from(text)
    }

    fn geom(width: usize, break_indent: bool) -> ViewGeom {
        ViewGeom {
            width,
            tab_width: 4,
            wrap: true,
            break_indent,
        }
    }

    #[test]
    fn segments_split_greedily_and_keep_an_empty_line() {
        let line: Vec<char> = "abcdefghij".chars().collect();
        let s = display_segments(&line, 4, 4, false);
        let cols: Vec<(usize, usize)> = s.iter().map(|s| (s.start_col, s.end_col)).collect();
        assert_eq!(cols, vec![(0, 4), (4, 8), (8, 10)]);
        assert_eq!(display_segments(&[], 4, 4, false).len(), 1);
    }

    #[test]
    fn segments_agree_with_the_screen_map_on_tabs_wide_chars_and_break_indent() {
        // Indented (break indent applies at width 30: 4 + 20 <= 30), a
        // tab, wide chars straddling a row edge.
        let text = "    alpha\tbeta \u{4e16}\u{754c} gamma delta epsilon \u{4e16}\u{754c}\u{4e16} zeta eta theta iota";
        let l = lines(text);
        let line: Vec<char> = text.chars().collect();
        for (width, bi) in [(30usize, true), (30, false), (13, false), (25, true)] {
            let segs = display_segments(&line, width, 4, bi);
            let map = ScreenMap::build_full(
                &l,
                (0, 0),
                Rect::new(0, 0, width as u16, 40),
                true,
                4,
                &HiddenRows::default(),
                bi,
            );
            assert_eq!(map.len(), segs.len(), "width {width} bi {bi}");
            for (y, seg) in segs.iter().enumerate() {
                let row = map.row(y).unwrap();
                let first = row.cells.iter().position(|c| c.is_some()).unwrap();
                assert_eq!(first, seg.x0, "row {y}");
                let cols: Vec<usize> = row
                    .cells
                    .iter()
                    .flatten()
                    .filter(|(_, f)| *f)
                    .map(|(c, _)| *c)
                    .collect();
                assert_eq!(cols, (seg.start_col..seg.end_col).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn step_walks_rows_then_the_next_line_and_back() {
        let l = lines(&format!("{}\nshort", "x".repeat(25)));
        let h = HiddenRows::default();
        let g = geom(10, false);
        assert_eq!(
            step(&l, &h, g, (0, 3), None, true, 1, false),
            Some((0, 13, 3))
        );
        assert_eq!(
            step(&l, &h, g, (0, 13), Some(3), true, 2, false),
            Some((1, 3, 3))
        );
        // Up from the next line lands on the wrapped line's last row.
        assert_eq!(
            step(&l, &h, g, (1, 3), None, false, 1, false),
            Some((0, 23, 3))
        );
        // Past the end: stays on the last row.
        assert_eq!(
            step(&l, &h, g, (1, 3), None, true, 5, false),
            Some((1, 3, 3))
        );
    }

    #[test]
    fn a_short_row_clamps_but_keeps_the_sticky_x() {
        let l = lines(&format!("{}\nab", "x".repeat(15)));
        let h = HiddenRows::default();
        let g = geom(10, false);
        let (r, c, w) = step(&l, &h, g, (0, 8), None, true, 1, false).unwrap();
        assert_eq!((r, c, w), (0, 14, 8));
        assert_eq!(
            step(&l, &h, g, (0, 14), Some(8), true, 1, false),
            Some((1, 1, 8))
        );
        // Insert mode may sit on `len`.
        assert_eq!(
            step(&l, &h, g, (0, 14), Some(8), true, 1, true),
            Some((1, 2, 8))
        );
    }
}
