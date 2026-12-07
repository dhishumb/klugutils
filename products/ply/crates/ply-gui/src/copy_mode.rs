//! Copy mode (`⌘g [`): a vim-style cursor over the focused pane's
//! scrollback and screen, a selection that follows it, and a yank.
//!
//! The keys are the same before and after `v`: every motion moves the
//! cursor, and with a selection up the cursor is the end that moves. The
//! keys are interpreted here and nowhere else (`copy_key`, then
//! `CopyState::key`), so the app only acts on the outcome: copy the text,
//! stage a diff, leave. `help::COPY_MODE` lists the same keys, and a test
//! holds the two together.
//!
//! Rows are absolute (`Term::abs_rows`), not screen rows, so the cursor
//! and the selection's anchor stay put while the view scrolls under them.

use ply_term::{Cell, Term};
use winit::keyboard::{Key as WKey, NamedKey};

use crate::selection::{CellPos, Selection, SelectionMode};

/// An absolute row and a column.
type AbsPos = (u64, u16);

/// What a selection covers: characters (`v`), whole lines (`V`) or a
/// rectangle (`Ctrl-v`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Char,
    Line,
    Block,
}

#[derive(Debug, Clone, Copy)]
pub struct CopyState {
    /// Cursor position: an absolute row and a column. Absolute, so the
    /// cursor walks up into the scrollback and the view follows it there.
    pub cur_row: u64,
    pub cur_col: u16,
    /// The selection's other end, absolute like the cursor, so it holds
    /// while the view scrolls away. `None` until `v` / `V` / `Ctrl-v`.
    pub anchor: Option<(u64, u16)>,
    pub shape: Shape,
    /// A count typed ahead of a motion (`3j`, `2w`); 0 is none.
    count: u32,
}

/// One cursor move. Rows are counts, so a page is `Up(rows - 1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMotion {
    Left,
    Right,
    Up(u64),
    Down(u64),
    /// `0`: the line's first column. Lines are logical: a soft-wrapped
    /// line's rows are one line.
    LineStart,
    /// `^`: the line's first non-blank.
    FirstNonBlank,
    /// `$`: the line's last non-blank.
    LineEnd,
    /// `w` / `W`: the next word's start; `big` splits on blanks only.
    WordNext {
        big: bool,
    },
    /// `b` / `B`: back to a word's start.
    WordBack {
        big: bool,
    },
    /// `e` / `E`: on to a word's end.
    WordEnd {
        big: bool,
    },
    /// The oldest line of the scrollback.
    Top,
    /// The screen's last line.
    Bottom,
    /// `H` / `M` / `L`: the top, middle and bottom lines of the view.
    ViewTop,
    ViewMiddle,
    ViewBottom,
    /// `{` / `}`: the blank line before / after the paragraph.
    ParaBack,
    ParaNext,
}

/// What a copy-mode key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyKey {
    Move(CopyMotion),
    /// A digit: part of a count, or `0` (line start) when none is typed.
    Digit(u32),
    /// Start a selection of this shape; the same shape again drops it,
    /// another reshapes it.
    Select(Shape),
    /// `o`: swap the cursor with the selection's other end.
    Swap,
    /// `y` / Enter: copy the selection and leave.
    Yank,
    /// Esc: drop the selection, or leave when there is none.
    Escape,
    /// `q`: leave.
    Quit,
    /// `d`: stage the selection (or the path at the cursor) for a diff.
    StageDiff,
    /// `c`: forget a staged diff file.
    CancelDiff,
    /// `t`: `gtrash put` the path at the cursor (or the selection).
    Trash,
}

/// What the app does after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// Hand this to the clipboard, then leave.
    Yank(String),
    StageDiff,
    CancelDiff,
    Trash,
}

/// The key a copy-mode press is, if it is one. `key` is the bare key
/// when Ctrl is held (`KeyEvent::key_without_modifiers`), the typed one
/// otherwise, so `V` and `W` arrive shifted. `rows` is the pane's height,
/// for the page keys. Arrows, Home / End and PgUp / PgDn mirror the vim
/// keys for users who don't live in vim.
pub fn copy_key(key: &WKey, ctrl: bool, rows: u16) -> Option<CopyKey> {
    use CopyMotion as M;
    let page = (rows as u64).saturating_sub(1).max(1);
    let half = (rows as u64 / 2).max(1);
    let mv = |m| Some(CopyKey::Move(m));
    let c = match key {
        WKey::Named(NamedKey::ArrowLeft) => return mv(M::Left),
        WKey::Named(NamedKey::ArrowRight) => return mv(M::Right),
        WKey::Named(NamedKey::ArrowUp) => return mv(M::Up(1)),
        WKey::Named(NamedKey::ArrowDown) => return mv(M::Down(1)),
        WKey::Named(NamedKey::PageUp) => return mv(M::Up(page)),
        WKey::Named(NamedKey::PageDown) => return mv(M::Down(page)),
        WKey::Named(NamedKey::Home) => return mv(M::LineStart),
        WKey::Named(NamedKey::End) => return mv(M::LineEnd),
        WKey::Named(NamedKey::Escape) => return Some(CopyKey::Escape),
        WKey::Named(NamedKey::Enter) => return Some(CopyKey::Yank),
        WKey::Character(s) => s.chars().next()?,
        _ => return None,
    };
    if ctrl {
        return match c.to_ascii_lowercase() {
            'b' => mv(M::Up(page)),
            'f' => mv(M::Down(page)),
            'u' => mv(M::Up(half)),
            'd' => mv(M::Down(half)),
            'v' => Some(CopyKey::Select(Shape::Block)),
            _ => None,
        };
    }
    let big = c.is_ascii_uppercase();
    match c {
        'h' => mv(M::Left),
        'l' => mv(M::Right),
        // `K` / `J` too: before vim's case-sensitive keys, copy mode took
        // any case, and Caps Lock shouldn't strand the up / down keys.
        'k' | 'K' => mv(M::Up(1)),
        'j' | 'J' => mv(M::Down(1)),
        '0'..='9' => c.to_digit(10).map(CopyKey::Digit),
        '^' => mv(M::FirstNonBlank),
        '$' => mv(M::LineEnd),
        'w' | 'W' => mv(M::WordNext { big }),
        'b' | 'B' => mv(M::WordBack { big }),
        'e' | 'E' => mv(M::WordEnd { big }),
        // `g` alone has always gone to the top; `gg` is that twice.
        'g' => mv(M::Top),
        'G' => mv(M::Bottom),
        'H' => mv(M::ViewTop),
        'M' => mv(M::ViewMiddle),
        'L' => mv(M::ViewBottom),
        '{' => mv(M::ParaBack),
        '}' => mv(M::ParaNext),
        'v' => Some(CopyKey::Select(Shape::Char)),
        'V' => Some(CopyKey::Select(Shape::Line)),
        'o' => Some(CopyKey::Swap),
        'y' => Some(CopyKey::Yank),
        'q' => Some(CopyKey::Quit),
        'd' => Some(CopyKey::StageDiff),
        'c' => Some(CopyKey::CancelDiff),
        't' => Some(CopyKey::Trash),
        _ => None,
    }
}

impl CopyState {
    /// Start at the shell's cursor, or at the bottom of the view when the
    /// pane is already scrolled back and the shell's cursor is out of it.
    pub fn enter(t: &Term) -> Self {
        let (rows, _) = t.size();
        let (cur, col) = t.cursor();
        let top = view_top(t);
        let live = t.abs_rows().1 + 1 - rows as u64 + cur as u64;
        let (cur_row, cur_col) = if live < top + rows as u64 {
            (live, col)
        } else {
            (top + rows.saturating_sub(1) as u64, 0)
        };
        CopyState {
            cur_row,
            cur_col,
            anchor: None,
            shape: Shape::Char,
            count: 0,
        }
    }

    /// One key: move, select, or say what the app should do.
    pub fn key(&mut self, t: &mut Term, k: CopyKey) -> Outcome {
        let count = std::mem::take(&mut self.count);
        match k {
            CopyKey::Digit(0) if count == 0 => self.apply(t, CopyMotion::LineStart),
            CopyKey::Digit(d) => self.count = count.saturating_mul(10).saturating_add(d).min(9999),
            CopyKey::Move(m) => {
                for _ in 0..count.max(1) {
                    self.apply(t, m);
                }
            }
            CopyKey::Select(s) => {
                self.anchor = match self.anchor {
                    Some(_) if self.shape == s => None,
                    // vim's `v` after `V`: the same ends, a new shape.
                    Some(a) => Some(a),
                    None => Some((self.cur_row, self.cur_col)),
                };
                self.shape = s;
            }
            CopyKey::Swap => {
                if let Some(a) = self.anchor {
                    self.anchor = Some((self.cur_row, self.cur_col));
                    (self.cur_row, self.cur_col) = a;
                    self.apply(t, CopyMotion::Up(0));
                }
            }
            CopyKey::Yank => {
                if let Some(text) = self.selection_text(t) {
                    return Outcome::Yank(text);
                }
            }
            CopyKey::Escape if self.anchor.is_some() => self.anchor = None,
            CopyKey::Escape | CopyKey::Quit => return Outcome::Leave,
            CopyKey::StageDiff => return Outcome::StageDiff,
            CopyKey::CancelDiff => return Outcome::CancelDiff,
            CopyKey::Trash => return Outcome::Trash,
        }
        Outcome::Stay
    }

    /// Move the cursor, then scroll the view just far enough to keep it on
    /// screen — up into the scrollback, or back down toward the prompt.
    pub fn apply(&mut self, t: &mut Term, m: CopyMotion) {
        let g = Grid::new(t);
        let (row, col) = g.motion(self.cur_row, self.cur_col, m);
        // History rolls off the far end while copy mode is open; clamp
        // after the move so the cursor never points at a gone row.
        let row = row.clamp(g.lo, g.hi);
        let col = g.snap(row, col.min(g.cols.saturating_sub(1)));
        (self.cur_row, self.cur_col) = (row, col);
        let rows = (t.size().0 as u64).max(1);
        let top = view_top(t);
        if self.cur_row < top {
            t.scroll_to_abs_row(self.cur_row);
        } else if self.cur_row >= top + rows {
            t.scroll_to_abs_row(self.cur_row + 1 - rows);
        }
    }

    /// The cursor as a (col, row) on the view, if it is on it.
    pub fn view_cursor(&self, t: &Term) -> Option<(u16, u16)> {
        let top = view_top(t);
        let row = self.cur_row.checked_sub(top)?;
        (row < t.size().0 as u64).then_some((self.cur_col, row as u16))
    }

    /// The selection's ends as absolute (row, col): reading order for
    /// characters and lines (a line selection runs from its first line's
    /// start to its last line's end), the corners for a block.
    fn span(&self, t: &Term) -> Option<(SelectionMode, AbsPos, AbsPos)> {
        let a = self.anchor?;
        let b = (self.cur_row, self.cur_col);
        let g = Grid::new(t);
        let last = g.cols.saturating_sub(1);
        Some(match self.shape {
            Shape::Char => {
                let (s, e) = (a.min(b), a.max(b));
                // A wide character ends on its second cell.
                let e_col = if g.cell(e.0, e.1).is_some_and(Cell::is_wide) {
                    (e.1 + 1).min(last)
                } else {
                    e.1
                };
                (SelectionMode::Linear, s, (e.0, e_col))
            }
            Shape::Line => {
                let s = g.line_first(a.0.min(b.0));
                let e = g.line_last(a.0.max(b.0));
                (SelectionMode::Linear, (s, 0), (e, last))
            }
            Shape::Block => (
                SelectionMode::Block,
                (a.0.min(b.0), a.1.min(b.1)),
                (a.0.max(b.0), a.1.max(b.1)),
            ),
        })
    }

    /// The selection as the view shows it. An end scrolled off the top
    /// starts the highlight at the view's first line, one off the bottom
    /// runs it to the last; the yank still reads the whole of it.
    pub fn view_selection(&self, t: &Term) -> Option<Selection> {
        let (mode, start, end) = self.span(t)?;
        let top = view_top(t);
        let (rows, cols) = t.size();
        let last = rows.saturating_sub(1);
        let block = mode == SelectionMode::Block;
        let place = |row: u64, col: u16| -> CellPos {
            if row < top {
                CellPos::new(if block { col } else { 0 }, 0)
            } else if row - top > last as u64 {
                CellPos::new(if block { col } else { cols.saturating_sub(1) }, last)
            } else {
                CellPos::new(col, (row - top) as u16)
            }
        };
        let mut sel = Selection::new(place(start.0, start.1));
        sel.set_mode(mode);
        sel.extend(place(end.0, end.1));
        Some(sel)
    }

    /// The selected text, read by absolute row, so the parts scrolled out
    /// of view come along.
    pub fn selection_text(&self, t: &Term) -> Option<String> {
        let (mode, start, end) = self.span(t)?;
        Some(crate::selection::text_between(
            mode,
            start,
            end,
            t.size().1,
            |row, col| t.abs_cell(row, col),
            |row| t.abs_wrapped(row),
        ))
    }
}

/// The absolute row on the view's top line. On the alt screen
/// `viewport_top_abs` can sit above what `cell` shows (the screen has no
/// history); the floor of `abs_rows` is the screen's top there.
fn view_top(t: &Term) -> u64 {
    t.viewport_top_abs().max(t.abs_rows().0)
}

/// A character's kind, for the word motions: a word is a run of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Blank,
    /// Letters, digits, `_` (any script: `中文` is a word).
    Word,
    Punct,
}

/// A place in the text a word motion walks: a cell, or the line break
/// after a row that doesn't soft-wrap (a blank between words, so `w`
/// crosses it and `e` doesn't end a word there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spot {
    row: u64,
    col: u16,
    newline: bool,
}

/// The pane's text as copy mode walks it: the rows a cursor can visit.
struct Grid<'a> {
    t: &'a Term,
    lo: u64,
    hi: u64,
    cols: u16,
    /// The view's top row and height, for `H` / `M` / `L`.
    top: u64,
    rows: u64,
}

impl<'a> Grid<'a> {
    fn new(t: &'a Term) -> Self {
        let (lo, hi) = t.abs_rows();
        let (rows, cols) = t.size();
        Grid {
            t,
            lo,
            hi,
            cols: cols.max(1),
            top: view_top(t),
            rows: rows.max(1) as u64,
        }
    }

    fn cell(&self, row: u64, col: u16) -> Option<&'a Cell> {
        self.t.abs_cell(row, col)
    }

    fn continuation(&self, row: u64, col: u16) -> bool {
        self.cell(row, col).is_some_and(Cell::is_wide_continuation)
    }

    fn blank(&self, row: u64, col: u16) -> bool {
        self.cell(row, col)
            .is_none_or(|c| c.contents().chars().all(char::is_whitespace))
    }

    /// The cursor never sits on a wide character's second cell.
    fn snap(&self, row: u64, col: u16) -> u16 {
        if col > 0 && self.continuation(row, col) {
            col - 1
        } else {
            col
        }
    }

    fn wrapped(&self, row: u64) -> bool {
        row < self.hi && self.t.abs_wrapped(row)
    }

    /// The first and last rows of the logical line `row` is on.
    fn line_first(&self, mut row: u64) -> u64 {
        while row > self.lo && self.wrapped(row - 1) {
            row -= 1;
        }
        row
    }

    fn line_last(&self, mut row: u64) -> u64 {
        while self.wrapped(row) {
            row += 1;
        }
        row
    }

    fn row_blank(&self, row: u64) -> bool {
        !self.wrapped(row) && (0..self.cols).all(|c| self.blank(row, c))
    }

    fn class(&self, s: Spot, big: bool) -> Class {
        if s.newline || self.blank(s.row, s.col) {
            return Class::Blank;
        }
        if big {
            return Class::Word;
        }
        let ch = self
            .cell(s.row, s.col)
            .and_then(|c| c.contents().chars().next())
            .unwrap_or(' ');
        if ch.is_alphanumeric() || ch == '_' {
            Class::Word
        } else {
            Class::Punct
        }
    }

    fn spot(row: u64, col: u16) -> Spot {
        Spot {
            row,
            col,
            newline: false,
        }
    }

    /// The next place in reading order, skipping wide characters' second
    /// cells; a row that ends a line is followed by its line break.
    fn next(&self, s: Spot) -> Option<Spot> {
        if s.newline {
            return (s.row < self.hi).then(|| Self::spot(s.row + 1, 0));
        }
        let mut col = s.col + 1;
        while col < self.cols && self.continuation(s.row, col) {
            col += 1;
        }
        if col < self.cols {
            Some(Self::spot(s.row, col))
        } else if self.wrapped(s.row) {
            Some(Self::spot(s.row + 1, 0))
        } else if s.row < self.hi {
            Some(Spot { newline: true, ..s })
        } else {
            None
        }
    }

    fn prev(&self, s: Spot) -> Option<Spot> {
        if s.newline {
            let last = self.cols - 1;
            return Some(Self::spot(s.row, self.snap(s.row, last)));
        }
        if s.col > 0 {
            return Some(Self::spot(s.row, self.snap(s.row, s.col - 1)));
        }
        if s.row <= self.lo {
            return None;
        }
        let up = s.row - 1;
        if self.wrapped(up) {
            Some(Self::spot(up, self.snap(up, self.cols - 1)))
        } else {
            Some(Spot {
                row: up,
                col: self.cols - 1,
                newline: true,
            })
        }
    }

    /// `w`: past this word (or these blanks), then past the blanks after.
    /// With no word after, it stays on the last one.
    fn word_next(&self, from: Spot, big: bool) -> Spot {
        let start = self.class(from, big);
        let mut s = from;
        loop {
            match self.next(s) {
                Some(n) => s = n,
                None => return s,
            }
            if self.class(s, big) != start {
                break;
            }
        }
        while self.class(s, big) == Class::Blank {
            match self.next(s) {
                Some(n) => s = n,
                None => return from,
            }
        }
        s
    }

    /// `e`: one on, past any blanks, then to the end of that word.
    fn word_end(&self, s: Spot, big: bool) -> Spot {
        let Some(mut s) = self.next(s) else {
            return s;
        };
        while self.class(s, big) == Class::Blank {
            match self.next(s) {
                Some(n) => s = n,
                None => return s,
            }
        }
        let class = self.class(s, big);
        while let Some(n) = self.next(s).filter(|n| self.class(*n, big) == class) {
            s = n;
        }
        s
    }

    /// `b`: one back, past any blanks, then to the start of that word.
    fn word_back(&self, s: Spot, big: bool) -> Spot {
        let Some(mut s) = self.prev(s) else {
            return s;
        };
        while self.class(s, big) == Class::Blank {
            match self.prev(s) {
                Some(n) => s = n,
                None => return s,
            }
        }
        let class = self.class(s, big);
        while let Some(n) = self.prev(s).filter(|n| self.class(*n, big) == class) {
            s = n;
        }
        s
    }

    /// The first non-blank of `row`'s line, or its start when it has none.
    fn first_non_blank(&self, row: u64) -> (u64, u16) {
        let first = self.line_first(row);
        for r in first..=self.line_last(row) {
            if let Some(c) = (0..self.cols).find(|&c| !self.blank(r, c)) {
                return (r, c);
            }
        }
        (first, 0)
    }

    /// Where motion `m` takes the cursor from (row, col), unclamped.
    fn motion(&self, row: u64, col: u16, m: CopyMotion) -> (u64, u16) {
        use CopyMotion as M;
        let max_col = self.cols - 1;
        let word = |s: Spot| (s.row, s.col);
        let here = Self::spot(row, col);
        match m {
            M::Left => (row, self.snap(row, col.saturating_sub(1))),
            M::Right => {
                let mut c = col.saturating_add(1);
                while c < max_col && self.continuation(row, c) {
                    c += 1;
                }
                (row, c.min(max_col))
            }
            M::Up(n) => (row.saturating_sub(n), col),
            M::Down(n) => (row.saturating_add(n), col),
            M::LineStart => (self.line_first(row), 0),
            M::FirstNonBlank => self.first_non_blank(row),
            M::LineEnd => {
                let first = self.line_first(row);
                let mut r = self.line_last(row);
                loop {
                    if let Some(c) = (0..self.cols).rev().find(|&c| !self.blank(r, c)) {
                        return (r, c);
                    }
                    if r == first {
                        return (r, 0);
                    }
                    r -= 1;
                }
            }
            M::WordNext { big } => word(self.word_next(here, big)),
            M::WordBack { big } => word(self.word_back(here, big)),
            M::WordEnd { big } => word(self.word_end(here, big)),
            M::Top => (self.lo, col),
            M::Bottom => (self.hi, col),
            M::ViewTop | M::ViewMiddle | M::ViewBottom => {
                let bottom = (self.top + self.rows - 1).min(self.hi);
                let r = match m {
                    M::ViewTop => self.top,
                    M::ViewMiddle => self.top + (bottom - self.top) / 2,
                    _ => bottom,
                };
                self.first_non_blank(r)
            }
            M::ParaNext => {
                let mut r = row;
                while r < self.hi && self.row_blank(r) {
                    r += 1;
                }
                while r < self.hi && !self.row_blank(r) {
                    r += 1;
                }
                (r, 0)
            }
            M::ParaBack => {
                let mut r = row;
                while r > self.lo && self.row_blank(r) {
                    r -= 1;
                }
                while r > self.lo && !self.row_blank(r) {
                    r -= 1;
                }
                (r, 0)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::SmolStr;

    /// A 4-row pane with `n` numbered lines fed through it: line `i`
    /// reads `L{i}`, the last few on screen and the rest in history.
    fn copy_pane(n: usize) -> Term {
        let mut t = Term::new(4, 10);
        let lines: Vec<String> = (0..n).map(|i| format!("L{i}")).collect();
        t.feed(lines.join("\r\n").as_bytes());
        t
    }

    fn view_line(t: &Term, row: u16) -> String {
        (0..t.size().1)
            .filter_map(|c| t.cell(row, c).map(|c| c.contents().to_string()))
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    /// Six rows, twenty columns, every case the motions care about:
    ///
    /// ```text
    /// 0  foo bar-baz  qux
    /// 1
    /// 2  中文 abc              (two wide characters)
    /// 3  aaaa bbbb cccc dddd   (soft-wraps onto row 4)
    /// 4  eeee
    /// 5  $ _                   (the shell's cursor)
    /// ```
    fn grid() -> Term {
        let mut t = Term::new(6, 20);
        t.feed("foo bar-baz  qux\r\n\r\n中文 abc\r\naaaa bbbb cccc dddd eeee\r\n$ ".as_bytes());
        t
    }

    /// The cursor, its row counted from the oldest.
    fn at(cs: &CopyState, t: &Term) -> (u64, u16) {
        (cs.cur_row - t.abs_rows().0, cs.cur_col)
    }

    fn put(cs: &mut CopyState, t: &Term, row: u64, col: u16) {
        cs.cur_row = t.abs_rows().0 + row;
        cs.cur_col = col;
    }

    fn ch(c: &str) -> WKey {
        WKey::Character(SmolStr::new(c))
    }

    /// Type `keys` as plain characters; the last outcome.
    fn typ(cs: &mut CopyState, t: &mut Term, keys: &str) -> Outcome {
        let rows = t.size().0;
        let mut out = Outcome::Stay;
        for c in keys.chars() {
            let k = copy_key(&ch(&c.to_string()), false, rows)
                .unwrap_or_else(|| panic!("`{c}` is not a copy-mode key"));
            out = cs.key(t, k);
        }
        out
    }

    fn ctrl(cs: &mut CopyState, t: &mut Term, c: &str) -> Outcome {
        let rows = t.size().0;
        let k = copy_key(&ch(c), true, rows).unwrap();
        cs.key(t, k)
    }

    fn named(cs: &mut CopyState, t: &mut Term, n: NamedKey) -> Outcome {
        let rows = t.size().0;
        let k = copy_key(&WKey::Named(n), false, rows).unwrap();
        cs.key(t, k)
    }

    /// From (row, col), type the keys; where each key leaves the cursor.
    type Walk = ((u64, u16), &'static str, &'static [(u64, u16)]);

    const WALKS: &[Walk] = &[
        // Words: punctuation is its own word, a blank line and a line
        // break are blanks, `中文` is one word, a soft wrap is not a
        // break, and `w` with no word after stays put.
        (
            (0, 0),
            "wwwwwwwwwwwww",
            &[
                (0, 4),
                (0, 7),
                (0, 8),
                (0, 13),
                (2, 0),
                (2, 5),
                (3, 0),
                (3, 5),
                (3, 10),
                (3, 15),
                (4, 0),
                (5, 0),
                (5, 0),
            ],
        ),
        ((0, 0), "WW", &[(0, 4), (0, 13)]),
        (
            (0, 0),
            "eeeeee",
            &[(0, 2), (0, 6), (0, 7), (0, 10), (0, 15), (2, 2)],
        ),
        ((0, 0), "EE", &[(0, 2), (0, 10)]),
        ((0, 13), "bbbb", &[(0, 8), (0, 7), (0, 4), (0, 0)]),
        ((0, 13), "B", &[(0, 4)]),
        ((2, 5), "bb", &[(2, 0), (0, 13)]),
        // Back across a soft wrap, and on to a word's end across it.
        ((4, 0), "b", &[(3, 15)]),
        ((3, 15), "ee", &[(3, 18), (4, 3)]),
        // Lines are logical: 0 ^ $ see rows 3-4 as one line.
        ((4, 2), "0", &[(3, 0)]),
        ((4, 2), "^", &[(3, 0)]),
        ((3, 2), "$", &[(4, 3)]),
        ((0, 5), "$^", &[(0, 15), (0, 0)]),
        // Wide characters: one step each, never on the second cell.
        ((2, 0), "lllh", &[(2, 2), (2, 4), (2, 5), (2, 4)]),
        ((0, 1), "jjk", &[(1, 1), (2, 0), (1, 0)]),
        // Paragraphs, the view, the ends.
        ((0, 5), "}}{{", &[(1, 0), (5, 0), (1, 0), (0, 0)]),
        ((3, 7), "HML", &[(0, 0), (2, 0), (5, 0)]),
        ((2, 5), "Ggg", &[(5, 5), (0, 5), (0, 5)]),
        // Counts.
        ((0, 0), "3w", &[(0, 0), (0, 8)]),
        ((0, 0), "2j", &[(0, 0), (2, 0)]),
        ((0, 0), "10l", &[(0, 0), (0, 0), (0, 10)]),
    ];

    /// Every walk, once bare and once after `v`: a selection changes
    /// none of it, and its anchor stays where `v` put it.
    #[test]
    fn every_motion_moves_the_same_with_or_without_a_selection() {
        for select in [false, true] {
            for (start, keys, want) in WALKS {
                let mut t = grid();
                let mut cs = CopyState::enter(&t);
                put(&mut cs, &t, start.0, start.1);
                if select {
                    typ(&mut cs, &mut t, "v");
                }
                let anchor = cs.anchor;
                assert_eq!(keys.chars().count(), want.len(), "{keys}");
                for (c, want) in keys.chars().zip(want.iter()) {
                    typ(&mut cs, &mut t, &c.to_string());
                    assert_eq!(
                        at(&cs, &t),
                        *want,
                        "select={select} from {start:?} `{keys}` at `{c}`"
                    );
                }
                assert_eq!(cs.anchor, anchor, "the anchor holds: `{keys}`");
                assert_eq!(cs.anchor.is_some(), select);
            }
        }
    }

    #[test]
    fn arrows_and_ctrl_keys_move_with_a_selection_up() {
        let mut t = copy_pane(40);
        let mut cs = CopyState::enter(&t);
        typ(&mut cs, &mut t, "v");
        let start = cs.cur_row;
        named(&mut cs, &mut t, NamedKey::ArrowUp);
        assert_eq!(cs.cur_row, start - 1);
        ctrl(&mut cs, &mut t, "u");
        assert_eq!(cs.cur_row, start - 3, "half of 4 rows");
        ctrl(&mut cs, &mut t, "b");
        assert_eq!(cs.cur_row, start - 6, "a page is rows - 1");
        named(&mut cs, &mut t, NamedKey::PageUp);
        assert_eq!(cs.cur_row, start - 9);
        ctrl(&mut cs, &mut t, "f");
        ctrl(&mut cs, &mut t, "d");
        named(&mut cs, &mut t, NamedKey::PageDown);
        assert_eq!(cs.cur_row, start - 1);
        named(&mut cs, &mut t, NamedKey::ArrowDown);
        named(&mut cs, &mut t, NamedKey::Home);
        assert_eq!((cs.cur_row, cs.cur_col), (start, 0));
        named(&mut cs, &mut t, NamedKey::ArrowRight);
        named(&mut cs, &mut t, NamedKey::ArrowLeft);
        assert_eq!(cs.cur_col, 0);
        named(&mut cs, &mut t, NamedKey::End);
        assert_eq!(cs.cur_col, 2, "L39's last character");
        assert_eq!(cs.anchor.map(|a| a.0), Some(start));
    }

    #[test]
    fn v_selects_characters_and_y_yanks_exactly_them() {
        let mut t = grid();
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 0, 4);
        assert_eq!(typ(&mut cs, &mut t, "veee"), Outcome::Stay);
        assert_eq!(cs.selection_text(&t).as_deref(), Some("bar-baz"));
        assert_eq!(typ(&mut cs, &mut t, "y"), Outcome::Yank("bar-baz".into()));
        // Enter yanks too.
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 0, 0);
        typ(&mut cs, &mut t, "vw");
        assert_eq!(
            named(&mut cs, &mut t, NamedKey::Enter),
            Outcome::Yank("foo b".into())
        );
        // Backwards, over a line break and a blank line.
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 2, 7);
        typ(&mut cs, &mut t, "vbbb");
        assert_eq!(cs.selection_text(&t).as_deref(), Some("qux\n\n中文 abc"));
    }

    #[test]
    fn wide_characters_and_soft_wraps_yank_as_typed() {
        let mut t = grid();
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 2, 0);
        typ(&mut cs, &mut t, "vl");
        assert_eq!(cs.selection_text(&t).as_deref(), Some("中文"));
        // The highlight covers 文's second cell too.
        assert_eq!(
            cs.view_selection(&t).unwrap().ordered().1,
            CellPos::new(3, 2)
        );
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 3, 0);
        typ(&mut cs, &mut t, "v$");
        assert_eq!(
            cs.selection_text(&t).as_deref(),
            Some("aaaa bbbb cccc dddd eeee")
        );
    }

    #[test]
    fn capital_v_selects_whole_lines() {
        let mut t = grid();
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 0, 9);
        typ(&mut cs, &mut t, "Vjj");
        assert_eq!(
            cs.selection_text(&t).as_deref(),
            Some("foo bar-baz  qux\n\n中文 abc")
        );
        // One row of a soft-wrapped line is the whole line.
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 4, 1);
        assert_eq!(
            typ(&mut cs, &mut t, "Vy"),
            Outcome::Yank("aaaa bbbb cccc dddd eeee".into())
        );
        // Shown from the first line's start to the last line's end.
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 2, 5);
        typ(&mut cs, &mut t, "Vk");
        let sel = cs.view_selection(&t).unwrap();
        assert_eq!(sel.ordered(), (CellPos::new(0, 1), CellPos::new(19, 2)));
    }

    #[test]
    fn ctrl_v_selects_a_block() {
        let mut t = grid();
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 0, 4);
        ctrl(&mut cs, &mut t, "v");
        typ(&mut cs, &mut t, "jjll");
        assert_eq!(cs.shape, Shape::Block);
        assert_eq!(cs.selection_text(&t).as_deref(), Some("bar\n\n ab"));
    }

    #[test]
    fn selection_keys_toggle_reshape_and_swap() {
        let mut t = grid();
        let mut cs = CopyState::enter(&t);
        put(&mut cs, &t, 0, 4);
        // `v` again drops it; Esc drops it without leaving.
        typ(&mut cs, &mut t, "vv");
        assert_eq!(cs.anchor, None);
        typ(&mut cs, &mut t, "ve");
        assert_eq!(named(&mut cs, &mut t, NamedKey::Escape), Outcome::Stay);
        assert_eq!(cs.anchor, None);
        // `V` after `v` keeps the ends and takes whole lines.
        put(&mut cs, &t, 0, 4);
        typ(&mut cs, &mut t, "veV");
        assert_eq!(cs.selection_text(&t).as_deref(), Some("foo bar-baz  qux"));
        typ(&mut cs, &mut t, "v");
        assert_eq!(cs.selection_text(&t).as_deref(), Some("bar"));
        // `o` swaps the ends: now `b` grows it at the front.
        typ(&mut cs, &mut t, "o");
        assert_eq!(at(&cs, &t), (0, 4));
        typ(&mut cs, &mut t, "b");
        assert_eq!(cs.selection_text(&t).as_deref(), Some("foo bar"));
        // `y` with nothing selected does nothing; Esc and `q` leave.
        let mut cs = CopyState::enter(&t);
        assert_eq!(typ(&mut cs, &mut t, "y"), Outcome::Stay);
        assert_eq!(named(&mut cs, &mut t, NamedKey::Escape), Outcome::Leave);
        typ(&mut cs, &mut t, "v");
        assert_eq!(typ(&mut cs, &mut t, "q"), Outcome::Leave);
        // The app's own keys are outcomes, not moves.
        assert_eq!(typ(&mut cs, &mut t, "d"), Outcome::StageDiff);
        assert_eq!(typ(&mut cs, &mut t, "c"), Outcome::CancelDiff);
        assert_eq!(typ(&mut cs, &mut t, "t"), Outcome::Trash);
    }

    #[test]
    fn the_view_follows_the_cursor_and_the_selection() {
        let mut t = copy_pane(40);
        let mut cs = CopyState::enter(&t);
        assert_eq!(cs.view_cursor(&t), Some((3, 3)), "starts on the prompt");
        typ(&mut cs, &mut t, "$v");
        for _ in 0..5 {
            typ(&mut cs, &mut t, "k");
        }
        assert_eq!(cs.view_cursor(&t), Some((2, 0)));
        assert_eq!(view_line(&t, 0), "L34");
        // The selection runs from the scrolled-off prompt; its highlight
        // stops at the view's last line, the yank reads all of it.
        let sel = cs.view_selection(&t).unwrap();
        assert_eq!(sel.ordered(), (CellPos::new(2, 0), CellPos::new(9, 3)));
        assert_eq!(
            cs.selection_text(&t).as_deref(),
            Some("4\nL35\nL36\nL37\nL38\nL39")
        );
        // Words cross into the history too, and `H` / `L` are the view's.
        typ(&mut cs, &mut t, "bb");
        assert_eq!(view_line(&t, 0), "L33");
        assert_eq!(cs.view_cursor(&t), Some((0, 0)));
        typ(&mut cs, &mut t, "L");
        assert_eq!(cs.view_cursor(&t), Some((0, 3)));
        assert_eq!(view_line(&t, 3), "L36");
        typ(&mut cs, &mut t, "gg");
        assert_eq!(view_line(&t, 0), "L0");
        let all: Vec<String> = (0..40).map(|i| format!("L{i}")).collect();
        assert_eq!(cs.selection_text(&t).unwrap(), all.join("\n"));
        // `o` jumps to the other end and the view goes with it.
        typ(&mut cs, &mut t, "o");
        assert_eq!(view_line(&t, 3), "L39");
        assert_eq!(cs.view_cursor(&t), Some((2, 3)));
        typ(&mut cs, &mut t, "o");
        assert_eq!(view_line(&t, 0), "L0");
        // No blank line below: `}` goes to the last row.
        typ(&mut cs, &mut t, "}");
        assert_eq!(view_line(&t, 3), "L39");
        assert_eq!(cs.view_cursor(&t), Some((0, 3)));
        assert_eq!(cs.selection_text(&t).as_deref(), Some("L39"));
    }

    #[test]
    fn walks_the_whole_scrollback_and_no_further() {
        let mut t = copy_pane(40);
        let mut cs = CopyState::enter(&t);
        typ(&mut cs, &mut t, "g");
        assert_eq!(view_line(&t, 0), "L0");
        assert_eq!(cs.view_cursor(&t), Some((3, 0)));
        typ(&mut cs, &mut t, "jjjjjj");
        assert_eq!(view_line(&t, 3), "L6");
        typ(&mut cs, &mut t, "G");
        assert_eq!(t.scrollback_offset(), 0);
        assert_eq!(cs.view_cursor(&t), Some((3, 3)));
        typ(&mut cs, &mut t, "99j");
        assert_eq!(cs.view_cursor(&t), Some((3, 3)));
        typ(&mut cs, &mut t, "999k");
        assert_eq!(view_line(&t, 0), "L0");
    }

    /// Leaving drops everything: the app snaps the view back and the next
    /// `⌘g [` starts fresh on the prompt, a half-typed count included.
    #[test]
    fn leaving_and_coming_back_starts_fresh() {
        let mut t = copy_pane(40);
        let mut cs = CopyState::enter(&t);
        typ(&mut cs, &mut t, "kkkkkVk3");
        assert_eq!(typ(&mut cs, &mut t, "q"), Outcome::Leave);
        t.snap_to_bottom();
        let mut cs = CopyState::enter(&t);
        assert_eq!(cs.anchor, None);
        assert_eq!(cs.shape, Shape::Char);
        assert_eq!(cs.view_cursor(&t), Some((3, 3)));
        typ(&mut cs, &mut t, "k");
        assert_eq!(cs.view_cursor(&t), Some((3, 2)), "one row, no count");
        assert_eq!(cs.selection_text(&t), None);
    }

    /// The help lists every key the handler takes, and every key it lists
    /// is one the handler takes.
    #[test]
    fn the_help_table_and_the_keys_agree() {
        let listed: Vec<String> = crate::help::COPY_MODE
            .keys
            .iter()
            .flat_map(|(k, _)| klug_help::expand_keys(k))
            .collect();
        let named = [
            ("left", NamedKey::ArrowLeft),
            ("right", NamedKey::ArrowRight),
            ("up", NamedKey::ArrowUp),
            ("down", NamedKey::ArrowDown),
            ("pageup", NamedKey::PageUp),
            ("pagedown", NamedKey::PageDown),
            ("home", NamedKey::Home),
            ("end", NamedKey::End),
            ("esc", NamedKey::Escape),
            ("enter", NamedKey::Enter),
        ];
        let parse = |k: &str| -> Option<CopyKey> {
            if let Some((_, n)) = named.iter().find(|(name, _)| *name == k) {
                return copy_key(&WKey::Named(*n), false, 24);
            }
            match k.strip_prefix("ctrl+") {
                Some(c) => copy_key(&ch(c), true, 24),
                // `gg` is `g` twice.
                None if k == "gg" => copy_key(&ch("g"), false, 24),
                None if k.chars().count() == 1 => copy_key(&ch(k), false, 24),
                None => None,
            }
        };
        for k in &listed {
            assert!(parse(k).is_some(), "listed but not handled: {k}");
        }
        let mut handled: Vec<String> = Vec::new();
        for (name, n) in &named {
            if copy_key(&WKey::Named(*n), false, 24).is_some() {
                handled.push(name.to_string());
            }
        }
        for c in ' '..='~' {
            if copy_key(&ch(&c.to_string()), false, 24).is_some() {
                handled.push(c.to_string());
            }
            if copy_key(&ch(&c.to_string()), true, 24).is_some() {
                handled.push(format!("ctrl+{}", c.to_ascii_lowercase()));
            }
        }
        assert!(handled.len() > 40, "{handled:?}");
        for k in &handled {
            assert!(listed.contains(k), "handled but not in the help: {k}");
        }
    }
}
