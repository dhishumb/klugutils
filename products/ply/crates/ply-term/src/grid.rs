use std::sync::atomic::{AtomicU64, Ordering};

use crate::cell::Cell;

/// Process-wide revision counter. Every row mutation stamps the row with a
/// fresh value, so two rows (in any grid, main or alt) never share a
/// revision by accident and a renderer can cache per-row work keyed on it.
static NEXT_REV: AtomicU64 = AtomicU64::new(1);

fn next_rev() -> u64 {
    NEXT_REV.fetch_add(1, Ordering::Relaxed)
}

/// Row-major 2D grid of cells.
#[derive(Debug, Clone)]
pub struct Grid {
    rows: u16,
    cols: u16,
    cells: Vec<Cell>,
    /// Per-row revision; bumped whenever anything in the row changes.
    revs: Vec<u64>,
    /// `wrapped[r]` = row r continues onto row r+1 because autowrap broke
    /// a long line there (as opposed to a hard newline). Reflow on resize
    /// joins such rows back into one logical line.
    wrapped: Vec<bool>,
}

impl Grid {
    pub fn new(rows: u16, cols: u16) -> Self {
        let size = rows as usize * cols as usize;
        let cells = vec![Cell::blank(); size.max(1)];
        let revs = (0..rows.max(1)).map(|_| next_rev()).collect();
        Self {
            rows,
            cols,
            cells,
            revs,
            wrapped: vec![false; rows.max(1) as usize],
        }
    }

    /// Build a grid of `rows`×`cols` from physical rows (cells + wrapped
    /// flag). Short rows are padded with blanks, extra rows dropped.
    pub fn from_rows(rows: u16, cols: u16, src: &[(Vec<Cell>, bool)]) -> Self {
        let mut g = Grid::new(rows, cols);
        for (r, (cells, wrapped)) in src.iter().enumerate().take(rows as usize) {
            for (c, cell) in cells.iter().enumerate().take(cols as usize) {
                g.cells[r * cols as usize + c] = cell.clone();
            }
            g.wrapped[r] = *wrapped;
        }
        g
    }

    pub fn wrapped(&self, row: u16) -> bool {
        self.wrapped.get(row as usize).copied().unwrap_or(false)
    }

    pub fn set_wrapped(&mut self, row: u16, wrapped: bool) {
        if let Some(w) = self.wrapped.get_mut(row as usize) {
            *w = wrapped;
        }
    }

    /// One row's cells.
    pub fn row_cells(&self, row: u16) -> &[Cell] {
        let start = (row as usize) * (self.cols as usize);
        let end = (start + self.cols as usize).min(self.cells.len());
        &self.cells[start.min(end)..end]
    }

    /// Every cell's hyperlink index, for the link table's collection
    /// (`Term`'s `gc_links`). Renumbering an index changes no row's
    /// content (each cell still names the same target), so no revision
    /// moves.
    pub(crate) fn links_mut(&mut self) -> impl Iterator<Item = &mut Option<u32>> {
        self.cells.iter_mut().map(|c| &mut c.link)
    }

    /// Revision of `row`: changes every time the row's content changes.
    pub fn row_rev(&self, row: u16) -> u64 {
        self.revs.get(row as usize).copied().unwrap_or(0)
    }

    fn touch(&mut self, row: usize) {
        if let Some(r) = self.revs.get_mut(row) {
            *r = next_rev();
        }
    }

    fn touch_range(&mut self, rows: std::ops::Range<usize>) {
        for r in rows {
            self.touch(r);
        }
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn cell(&self, row: u16, col: u16) -> Option<&Cell> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let idx = (row as usize) * (self.cols as usize) + (col as usize);
        self.cells.get(idx)
    }

    pub fn cell_mut(&mut self, row: u16, col: u16) -> Option<&mut Cell> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let idx = (row as usize) * (self.cols as usize) + (col as usize);
        self.touch(row as usize);
        self.cells.get_mut(idx)
    }

    pub fn clear(&mut self) {
        for c in &mut self.cells {
            c.reset();
        }
        self.wrapped.fill(false);
        self.touch_range(0..self.rows as usize);
    }

    pub fn clear_row(&mut self, row: u16) {
        if row >= self.rows {
            return;
        }
        let start = (row as usize) * (self.cols as usize);
        let end = start + self.cols as usize;
        for c in &mut self.cells[start..end] {
            c.reset();
        }
        self.set_wrapped(row, false);
        self.touch(row as usize);
    }

    pub fn clear_range(&mut self, row: u16, col_start: u16, col_end_exclusive: u16) {
        if row >= self.rows {
            return;
        }
        let lo = col_start.min(self.cols) as usize;
        let hi = col_end_exclusive.min(self.cols) as usize;
        if hi <= lo {
            return;
        }
        let base = (row as usize) * (self.cols as usize);
        for c in &mut self.cells[base + lo..base + hi] {
            c.reset();
        }
        self.touch(row as usize);
    }

    /// Move every row up by `n` (oldest rows are discarded, blank rows fill the bottom).
    pub fn scroll_up(&mut self, n: u16) {
        if n == 0 {
            return;
        }
        let n = n.min(self.rows) as usize;
        let cols = self.cols as usize;
        let total_rows = self.rows as usize;
        if n >= total_rows {
            self.clear();
            return;
        }
        for r in 0..total_rows - n {
            for c in 0..cols {
                let src = (r + n) * cols + c;
                let dst = r * cols + c;
                self.cells[dst] = self.cells[src].clone();
            }
        }
        for r in total_rows - n..total_rows {
            let base = r * cols;
            for c in &mut self.cells[base..base + cols] {
                c.reset();
            }
        }
        self.wrapped.rotate_left(n);
        for w in &mut self.wrapped[total_rows - n..] {
            *w = false;
        }
        self.touch_range(0..total_rows);
    }

    /// Move every row down by `n` (newest rows are discarded, blank rows fill the top).
    pub fn scroll_down(&mut self, n: u16) {
        if n == 0 {
            return;
        }
        let n = n.min(self.rows) as usize;
        let cols = self.cols as usize;
        let total_rows = self.rows as usize;
        if n >= total_rows {
            self.clear();
            return;
        }
        for r in (n..total_rows).rev() {
            for c in 0..cols {
                let src = (r - n) * cols + c;
                let dst = r * cols + c;
                self.cells[dst] = self.cells[src].clone();
            }
        }
        for r in 0..n {
            let base = r * cols;
            for c in &mut self.cells[base..base + cols] {
                c.reset();
            }
        }
        self.wrapped.rotate_right(n);
        for w in &mut self.wrapped[..n] {
            *w = false;
        }
        self.touch_range(0..total_rows);
    }

    /// Resize the grid in place, preserving content where possible (top-left
    /// anchored). Content beyond the new bounds is discarded; new cells are blank.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        if rows == self.rows && cols == self.cols {
            return;
        }
        let mut next = Grid::new(rows, cols);
        let copy_rows = rows.min(self.rows);
        let copy_cols = cols.min(self.cols);
        for r in 0..copy_rows {
            for c in 0..copy_cols {
                if let (Some(src), Some(dst)) = (self.cell(r, c), next.cell_mut(r, c)) {
                    *dst = src.clone();
                }
            }
        }
        *self = next;
    }

    /// Scroll only the rows in `[top, bottom]` (inclusive) up by `n`. Rows
    /// outside the region are untouched. Used by DECSTBM so neovim/less/etc.
    /// keep their floating windows, status lines, and dashboards intact.
    pub fn scroll_up_region(&mut self, top: u16, bottom: u16, n: u16) {
        if n == 0 || top > bottom || bottom >= self.rows {
            return;
        }
        let region_rows = (bottom - top + 1) as usize;
        let n = (n as usize).min(region_rows);
        let cols = self.cols as usize;
        for r in 0..region_rows - n {
            for c in 0..cols {
                let src = (top as usize + r + n) * cols + c;
                let dst = (top as usize + r) * cols + c;
                self.cells[dst] = self.cells[src].clone();
            }
        }
        for r in region_rows - n..region_rows {
            let base = (top as usize + r) * cols;
            for c in &mut self.cells[base..base + cols] {
                c.reset();
            }
        }
        let (t, b) = (top as usize, bottom as usize + 1);
        self.wrapped[t..b].rotate_left(n);
        for w in &mut self.wrapped[b - n..b] {
            *w = false;
        }
        self.touch_range(top as usize..bottom as usize + 1);
    }

    /// Scroll only the rows in `[top, bottom]` (inclusive) down by `n`.
    pub fn scroll_down_region(&mut self, top: u16, bottom: u16, n: u16) {
        if n == 0 || top > bottom || bottom >= self.rows {
            return;
        }
        let region_rows = (bottom - top + 1) as usize;
        let n = (n as usize).min(region_rows);
        let cols = self.cols as usize;
        for r in (n..region_rows).rev() {
            for c in 0..cols {
                let src = (top as usize + r - n) * cols + c;
                let dst = (top as usize + r) * cols + c;
                self.cells[dst] = self.cells[src].clone();
            }
        }
        for r in 0..n {
            let base = (top as usize + r) * cols;
            for c in &mut self.cells[base..base + cols] {
                c.reset();
            }
        }
        let (t, b) = (top as usize, bottom as usize + 1);
        self.wrapped[t..b].rotate_right(n);
        for w in &mut self.wrapped[t..t + n] {
            *w = false;
        }
        self.touch_range(top as usize..bottom as usize + 1);
    }

    /// Insert `n` blank lines at `row`, pushing rows below down (off-screen rows lost).
    pub fn insert_lines(&mut self, row: u16, n: u16) {
        if row >= self.rows || n == 0 {
            return;
        }
        let n = n.min(self.rows - row) as usize;
        let cols = self.cols as usize;
        let total = self.rows as usize;
        for r in (row as usize + n..total).rev() {
            for c in 0..cols {
                let src = (r - n) * cols + c;
                let dst = r * cols + c;
                self.cells[dst] = self.cells[src].clone();
            }
        }
        for r in row as usize..(row as usize + n).min(total) {
            let base = r * cols;
            for c in &mut self.cells[base..base + cols] {
                c.reset();
            }
        }
        let t = row as usize;
        self.wrapped[t..total].rotate_right(n);
        for w in &mut self.wrapped[t..(t + n).min(total)] {
            *w = false;
        }
        self.touch_range(row as usize..total);
    }

    /// Delete `n` lines starting at `row`, pulling subsequent rows up.
    pub fn delete_lines(&mut self, row: u16, n: u16) {
        if row >= self.rows || n == 0 {
            return;
        }
        let n = n.min(self.rows - row) as usize;
        let cols = self.cols as usize;
        let total = self.rows as usize;
        for r in row as usize..total - n {
            for c in 0..cols {
                let src = (r + n) * cols + c;
                let dst = r * cols + c;
                self.cells[dst] = self.cells[src].clone();
            }
        }
        for r in total - n..total {
            let base = r * cols;
            for c in &mut self.cells[base..base + cols] {
                c.reset();
            }
        }
        let t = row as usize;
        self.wrapped[t..total].rotate_left(n);
        for w in &mut self.wrapped[total - n..total] {
            *w = false;
        }
        self.touch_range(row as usize..total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;

    fn put(g: &mut Grid, row: u16, col: u16, ch: &str) {
        g.cell_mut(row, col).unwrap().ch = ch.to_string();
    }

    #[test]
    fn wrapped_flags_follow_rows() {
        let mut g = Grid::new(4, 2);
        g.set_wrapped(1, true);
        g.scroll_up(1);
        assert!(g.wrapped(0));
        assert!(!g.wrapped(1));
        g.scroll_down(2);
        assert!(g.wrapped(2));
        assert!(!g.wrapped(0));
        g.clear_row(2);
        assert!(!g.wrapped(2));
        let rows = vec![
            (vec![Cell::blank(); 2], true),
            (vec![Cell::blank(); 2], false),
        ];
        let h = Grid::from_rows(3, 2, &rows);
        assert!(h.wrapped(0) && !h.wrapped(1) && !h.wrapped(2));
    }

    #[test]
    fn row_revisions_change_only_for_touched_rows() {
        let mut g = Grid::new(3, 3);
        let r0 = g.row_rev(0);
        let r1 = g.row_rev(1);
        let r2 = g.row_rev(2);
        assert!(r0 != r1 && r1 != r2);
        put(&mut g, 1, 1, "x");
        assert_eq!(g.row_rev(0), r0);
        assert_ne!(g.row_rev(1), r1);
        assert_eq!(g.row_rev(2), r2);
        let r1b = g.row_rev(1);
        g.scroll_up(1);
        assert_ne!(g.row_rev(0), r0);
        assert_ne!(g.row_rev(1), r1b);
        // Two grids never share a revision.
        let h = Grid::new(1, 1);
        assert_ne!(h.row_rev(0), g.row_rev(0));
    }

    #[test]
    fn cell_indexing() {
        let mut g = Grid::new(2, 3);
        put(&mut g, 1, 2, "X");
        assert_eq!(g.cell(1, 2).unwrap().contents(), "X");
        assert_eq!(g.cell(0, 0).unwrap().contents(), "");
        assert!(g.cell(2, 0).is_none());
        assert!(g.cell(0, 3).is_none());
    }

    #[test]
    fn scroll_up_drops_top_row() {
        let mut g = Grid::new(3, 2);
        put(&mut g, 0, 0, "a");
        put(&mut g, 1, 0, "b");
        put(&mut g, 2, 0, "c");
        g.scroll_up(1);
        assert_eq!(g.cell(0, 0).unwrap().contents(), "b");
        assert_eq!(g.cell(1, 0).unwrap().contents(), "c");
        assert_eq!(g.cell(2, 0).unwrap().contents(), "");
    }

    #[test]
    fn resize_preserves_topleft() {
        let mut g = Grid::new(3, 3);
        put(&mut g, 0, 0, "a");
        put(&mut g, 2, 2, "z");
        g.resize(2, 2);
        assert_eq!(g.cell(0, 0).unwrap().contents(), "a");
        assert!(g.cell(2, 2).is_none());
    }

    #[test]
    fn clear_range_only_touches_target_cells() {
        let mut g = Grid::new(2, 5);
        for c in 0..5 {
            put(&mut g, 0, c, "x");
            put(&mut g, 1, c, "y");
        }
        g.clear_range(0, 1, 4);
        assert_eq!(g.cell(0, 0).unwrap().contents(), "x");
        assert_eq!(g.cell(0, 1).unwrap().contents(), "");
        assert_eq!(g.cell(0, 3).unwrap().contents(), "");
        assert_eq!(g.cell(0, 4).unwrap().contents(), "x");
        // row 1 untouched
        assert_eq!(g.cell(1, 2).unwrap().contents(), "y");
        let _ = Color::Default;
    }
}
