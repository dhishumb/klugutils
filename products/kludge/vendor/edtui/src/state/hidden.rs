//! KLUDGE-PATCH: folding — this whole file is a kludge addition.
//!
//! Document rows the view must not draw (the body of a closed fold).
//! The host (kludge) owns fold state; edtui only needs to know which
//! rows to skip when rendering, scrolling and stepping vertically.
use std::ops::Range;

/// A sorted, disjoint set of hidden document-row ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HiddenRows {
    ranges: Vec<Range<usize>>,
}

impl HiddenRows {
    /// Builds the set from any ranges: empty ones are dropped, the rest
    /// sorted and merged so lookups can binary-search.
    #[must_use]
    pub fn new(ranges: impl IntoIterator<Item = Range<usize>>) -> Self {
        let mut v: Vec<Range<usize>> = ranges.into_iter().filter(|r| r.start < r.end).collect();
        v.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(v.len());
        for r in v {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        Self { ranges: merged }
    }

    /// The hidden ranges, sorted and disjoint.
    #[must_use]
    pub fn ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }

    /// True when nothing is hidden — the fast path everywhere.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// The hidden range containing `row`, if any.
    #[must_use]
    pub fn containing(&self, row: usize) -> Option<Range<usize>> {
        if self.ranges.is_empty() {
            return None;
        }
        let i = self.ranges.partition_point(|r| r.end <= row);
        self.ranges.get(i).filter(|r| r.start <= row).cloned()
    }

    /// Whether `row` is hidden.
    #[must_use]
    pub fn is_hidden(&self, row: usize) -> bool {
        self.containing(row).is_some()
    }

    /// The nearest visible row strictly below (`up = false`) or above
    /// (`up = true`) `row`, skipping hidden ranges. `None` at the edge;
    /// `len` is the document's row count.
    #[must_use]
    pub fn next_visible(&self, row: usize, up: bool, len: usize) -> Option<usize> {
        if up {
            let mut r = row.checked_sub(1)?;
            if let Some(h) = self.containing(r) {
                r = h.start.checked_sub(1)?;
            }
            Some(r)
        } else {
            let mut r = row + 1;
            if let Some(h) = self.containing(r) {
                r = h.end;
            }
            (r < len).then_some(r)
        }
    }

    /// `row` if visible, else the visible row the view shows it as: the
    /// row just above its hidden range (a fold's header), or the first
    /// row after it when the range starts at row 0.
    #[must_use]
    pub fn snap(&self, row: usize) -> usize {
        match self.containing(row) {
            Some(h) if h.start > 0 => h.start - 1,
            Some(h) => h.end,
            None => row,
        }
    }

    /// Visible rows in `[from, to)`.
    #[must_use]
    pub fn visible_between(&self, from: usize, to: usize) -> usize {
        if to <= from {
            return 0;
        }
        let hidden: usize = self
            .ranges
            .iter()
            .map(|r| r.end.min(to).saturating_sub(r.start.max(from)))
            .sum();
        (to - from) - hidden
    }

    /// Walk `steps` visible rows from `row` (up or down), stopping at
    /// the document edge.
    #[must_use]
    pub fn step(&self, row: usize, steps: usize, up: bool, len: usize) -> usize {
        let mut r = row;
        for _ in 0..steps {
            match self.next_visible(r, up, len) {
                Some(n) => r = n,
                None => break,
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_and_looks_up() {
        let h = HiddenRows::new([5..8, 2..3, 7..10, 4..4]);
        assert_eq!(h.ranges(), &[2..3, 5..10]);
        assert!(h.is_hidden(2));
        assert!(!h.is_hidden(3));
        assert!(h.is_hidden(9));
        assert!(!h.is_hidden(10));
    }

    #[test]
    fn next_visible_skips_ranges() {
        let h = HiddenRows::new(std::iter::once(3..8));
        assert_eq!(h.next_visible(2, false, 20), Some(8));
        assert_eq!(h.next_visible(8, true, 20), Some(2));
        assert_eq!(h.next_visible(19, false, 20), None);
        assert_eq!(h.next_visible(0, true, 20), None);
        assert_eq!(h.snap(5), 2);
        assert_eq!(h.visible_between(0, 10), 5);
        assert_eq!(h.step(0, 4, false, 20), 9);
    }

    // ---- rendering / viewport / motion through the real widget ----

    use crate::{
        actions::{Execute, MoveDown, MoveUp},
        EditorEventHandler, EditorState, EditorView, LineNumbers, Lines,
    };
    use ratatui_core::{buffer::Buffer, layout::Rect, widgets::Widget};

    fn numbered(n: usize) -> Lines {
        let text: Vec<String> = (0..n).map(|i| format!("row{i}")).collect();
        Lines::from(text.join("\n").as_str())
    }

    fn row_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    /// Plan test 3: hidden rows take no screen space and the gutter
    /// numbers follow the document rows that are drawn.
    #[test]
    fn render_skips_hidden_rows_and_numbers_follow() {
        let mut st = EditorState::new(numbered(12));
        st.hidden = HiddenRows::new(std::iter::once(3..8));
        let area = Rect::new(0, 0, 20, 6);
        let mut buf = Buffer::empty(area);
        EditorView::new(&mut st)
            .line_numbers(LineNumbers::Absolute)
            .render(area, &mut buf);
        assert_eq!(row_text(&buf, 2), " 3 row2");
        assert_eq!(row_text(&buf, 3), " 9 row8", "row 8 follows row 2");
        assert_eq!(row_text(&buf, 4), "10 row9");
    }

    fn key(c: char) -> crossterm::event::KeyEvent {
        let m = if c.is_ascii_uppercase() {
            crossterm::event::KeyModifiers::SHIFT
        } else {
            crossterm::event::KeyModifiers::NONE
        };
        crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Char(c), m)
    }

    fn cursor_row_on_screen(st: &mut EditorState, area: Rect, wrap: bool) -> String {
        let mut buf = Buffer::empty(area);
        EditorView::new(st).wrap(wrap).render(area, &mut buf);
        let pos = st.cursor_screen_position().expect("rendered");
        assert!(area.contains(pos), "cursor {pos:?} inside {area:?}");
        row_text(&buf, pos.y)
    }

    /// Plan test 4: `G` then `gg` over a 50-row closed fold keeps the
    /// cursor on screen, with and without wrap.
    #[test]
    fn viewport_follows_cursor_across_a_fold() {
        for wrap in [true, false] {
            let mut st = EditorState::new(numbered(100));
            st.hidden = HiddenRows::new(std::iter::once(21..71));
            let area = Rect::new(0, 0, 30, 10);
            let mut h = EditorEventHandler::default();
            cursor_row_on_screen(&mut st, area, wrap);
            h.on_key_event(key('G'), &mut st);
            assert_eq!(
                cursor_row_on_screen(&mut st, area, wrap),
                "row99",
                "wrap={wrap}"
            );
            h.on_key_event(key('g'), &mut st);
            h.on_key_event(key('g'), &mut st);
            assert_eq!(
                cursor_row_on_screen(&mut st, area, wrap),
                "row0",
                "wrap={wrap}"
            );
            // And a row just past the fold is reachable and visible.
            st.cursor.row = 71;
            assert_eq!(
                cursor_row_on_screen(&mut st, area, wrap),
                "row71",
                "wrap={wrap}"
            );
        }
    }

    /// Plan test 5: `j` on a closed header lands past the fold, `k` back.
    #[test]
    fn vertical_motion_steps_over_a_fold() {
        let mut st = EditorState::new(numbered(20));
        st.hidden = HiddenRows::new(std::iter::once(4..9));
        st.cursor.row = 3;
        MoveDown(1).execute(&mut st);
        assert_eq!(st.cursor.row, 9);
        MoveUp(1).execute(&mut st);
        assert_eq!(st.cursor.row, 3);
        MoveDown(2).execute(&mut st);
        assert_eq!(st.cursor.row, 10, "a counted j counts the fold as one line");
    }
}
