/// A cell coordinate in the visible grid (col, row), zero-indexed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellPos {
    pub col: u16,
    pub row: u16,
}

impl CellPos {
    pub fn new(col: u16, row: u16) -> Self {
        Self { col, row }
    }

    fn as_tuple(self) -> (u16, u16) {
        (self.row, self.col)
    }
}

/// Shape of the selection. `Linear` walks the grid like text flow; `Block`
/// treats anchor/head as opposite corners of a rectangle (vim's `Ctrl-V`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    Linear,
    Block,
}

/// Selection from anchor → head.
#[derive(Debug, Clone, Copy)]
pub struct Selection {
    pub anchor: CellPos,
    pub head: CellPos,
    pub mode: SelectionMode,
}

impl Selection {
    pub fn new(anchor: CellPos) -> Self {
        Self {
            anchor,
            head: anchor,
            mode: SelectionMode::Linear,
        }
    }

    #[cfg(test)]
    pub fn new_block(anchor: CellPos) -> Self {
        Self {
            anchor,
            head: anchor,
            mode: SelectionMode::Block,
        }
    }

    pub fn extend(&mut self, head: CellPos) {
        self.head = head;
    }

    pub fn set_mode(&mut self, mode: SelectionMode) {
        self.mode = mode;
    }

    /// Return (start, end) in reading order.
    pub fn ordered(&self) -> (CellPos, CellPos) {
        if self.anchor.as_tuple() <= self.head.as_tuple() {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Return the block-mode rectangle as (top-left, bottom-right).
    pub fn ordered_block(&self) -> (CellPos, CellPos) {
        let r0 = self.anchor.row.min(self.head.row);
        let r1 = self.anchor.row.max(self.head.row);
        let c0 = self.anchor.col.min(self.head.col);
        let c1 = self.anchor.col.max(self.head.col);
        (CellPos::new(c0, r0), CellPos::new(c1, r1))
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Test whether a cell is covered by the linear selection.
    pub fn contains(&self, col: u16, row: u16) -> bool {
        match self.mode {
            SelectionMode::Block => {
                let (a, b) = self.ordered_block();
                row >= a.row && row <= b.row && col >= a.col && col <= b.col
            }
            SelectionMode::Linear => {
                let (start, end) = self.ordered();
                if row < start.row || row > end.row {
                    return false;
                }
                if start.row == end.row {
                    col >= start.col && col <= end.col
                } else if row == start.row {
                    col >= start.col
                } else if row == end.row {
                    col <= end.col
                } else {
                    true
                }
            }
        }
    }

    /// Extract selected text from the terminal, with trailing whitespace
    /// trimmed per line and newlines between rows.
    pub fn to_text(self, term: &ply_term::Term) -> String {
        let (start, end) = match self.mode {
            SelectionMode::Block => self.ordered_block(),
            SelectionMode::Linear => self.ordered(),
        };
        let (_rows, cols) = term.size();
        // The view's rows as absolute ones, for the wrap flags (the alt
        // screen's view top can sit above what `cell` shows).
        let top = term.viewport_top_abs().max(term.abs_rows().0);
        text_between(
            self.mode,
            (start.row as u64, start.col),
            (end.row as u64, end.col),
            cols,
            |row, col| term.cell(row as u16, col),
            |row| term.abs_wrapped(top + row),
        )
    }
}

/// The text from `start` to `end` (row, col; in reading order, or the
/// rectangle's corners for a block), with `cell` reading a row and
/// `wrapped` saying whether a row soft-wraps onto the next. Rows are u64
/// so copy mode can pass absolute rows, which reach past the screen.
///
/// A wide character is its first cell; the second adds nothing (it used
/// to add a space: `中文` came out `中 文`). A soft-wrapped row runs on into
/// the next with no newline, so a long command line pastes back as the
/// one line it was.
pub fn text_between<'a>(
    mode: SelectionMode,
    start: (u64, u16),
    end: (u64, u16),
    cols: u16,
    cell: impl Fn(u64, u16) -> Option<&'a ply_term::Cell>,
    wrapped: impl Fn(u64) -> bool,
) -> String {
    let mut out = String::new();
    for row in start.0..=end.0 {
        let (c_start, c_end) = match mode {
            SelectionMode::Block => (start.1, end.1),
            SelectionMode::Linear => {
                let s = if row == start.0 { start.1 } else { 0 };
                let e = if row == end.0 {
                    end.1
                } else {
                    cols.saturating_sub(1)
                };
                (s, e)
            }
        };
        // Never-written cells are "", so a wrapped row can drop the gap a
        // wide character left at the edge while keeping typed spaces.
        let mut cells: Vec<&str> = Vec::new();
        for col in c_start..=c_end {
            match cell(row, col) {
                Some(c) if c.is_wide_continuation() => {}
                Some(c) => cells.push(c.contents()),
                None => cells.push(""),
            }
        }
        let joins = mode == SelectionMode::Linear && row != end.0 && wrapped(row);
        if joins {
            while cells.last() == Some(&"") {
                cells.pop();
            }
        }
        let line: String = cells
            .iter()
            .map(|c| if c.is_empty() { " " } else { c })
            .collect();
        if joins {
            out.push_str(&line);
        } else {
            out.push_str(line.trim_end_matches(' '));
            if row != end.0 {
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_cell_selection() {
        let mut s = Selection::new(CellPos::new(3, 1));
        s.extend(CellPos::new(3, 1));
        assert!(s.is_empty());
        assert!(s.contains(3, 1));
        assert!(!s.contains(4, 1));
    }

    #[test]
    fn multi_row_selection_includes_middle_rows() {
        // anchor=(col=5,row=2), head=(col=2,row=4) → start row 2 col≥5, end row 4 col≤2
        let mut s = Selection::new(CellPos::new(5, 2));
        s.extend(CellPos::new(2, 4));
        assert!(s.contains(5, 2));
        assert!(s.contains(6, 2));
        assert!(s.contains(99, 3)); // middle row fully covered
        assert!(s.contains(2, 4));
        assert!(s.contains(1, 4)); // ≤ end.col on end row
        assert!(!s.contains(3, 4)); // past end.col on end row
        assert!(!s.contains(4, 2)); // before start.col on start row
        assert!(!s.contains(0, 1)); // above start row
        assert!(!s.contains(0, 5)); // below end row
    }

    #[test]
    fn ordered_reverses_when_anchor_below_head() {
        let mut s = Selection::new(CellPos::new(8, 5));
        s.extend(CellPos::new(2, 1));
        let (start, end) = s.ordered();
        assert_eq!(start.row, 1);
        assert_eq!(end.row, 5);
    }

    #[test]
    fn block_selection_is_rectangular() {
        // anchor (col=1, row=1) → head (col=4, row=3): rectangle 1..=4 × 1..=3
        let mut s = Selection::new_block(CellPos::new(1, 1));
        s.extend(CellPos::new(4, 3));
        assert_eq!(s.mode, SelectionMode::Block);
        for r in 0..6 {
            for c in 0..6 {
                let in_rect = (1..=3).contains(&r) && (1..=4).contains(&c);
                assert_eq!(s.contains(c, r), in_rect, "cell ({c},{r})");
            }
        }
    }

    #[test]
    fn block_ordered_normalizes_corners() {
        // anchor at bottom-right, head at top-left.
        let mut s = Selection::new_block(CellPos::new(5, 9));
        s.extend(CellPos::new(2, 3));
        let (a, b) = s.ordered_block();
        assert_eq!((a.col, a.row), (2, 3));
        assert_eq!((b.col, b.row), (5, 9));
    }
}
