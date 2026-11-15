//! KLUDGE-PATCH: motions — this whole file is a kludge addition.
//!
//! The everyday vim keys edtui lacks: WORD motions, `ge`, `H`/`M`/`L`,
//! find-char, operator + motion, text objects, `r`, `~`, `P`, `J`/`gJ`,
//! `>>`/`<<`, `*`/`#`, plus undo groups so a counted command or a `.`
//! replay undoes in one step.
//!
//! Everything here goes through edtui's own undo capture and yank
//! register (`state.clip`), which is why it lives inside the crate
//! rather than in kludge: edtui's `Action` enum has no hook for a
//! foreign action. Key *parsing* for the parameterised forms (counts,
//! operator-pending, `f{c}`, `r{c}`, `.`) lives in kludge-buffer —
//! edtui's keymap is exact-sequence lookup with no "any char" slot.
//!
//! Positions follow vim: a row has positions `0..=len`, where `len` is
//! the end-of-line (vim's NUL). An empty row's only position is its
//! end-of-line.
use jagged::index::RowIndex;

use super::Execute;
use crate::{
    clipboard::ClipboardTrait, state::selection::set_selection_with_lines,
    state::selection::Selection, EditorMode, EditorState, Index2, Lines,
};

// ---------------------------------------------------------------------
// Undo groups
// ---------------------------------------------------------------------

impl EditorState {
    /// Open an undo group: until [`EditorState::end_undo_group`], only
    /// the first change takes an undo snapshot. Returns false when a
    /// group was already open (the caller must then not end it).
    pub fn begin_undo_group(&mut self) -> bool {
        if self.undo_group.is_some() {
            return false;
        }
        self.undo_group = Some(false);
        true
    }

    /// Close the undo group opened by [`EditorState::begin_undo_group`].
    pub fn end_undo_group(&mut self) {
        self.undo_group = None;
    }

    /// Number of undo snapshots. Test hook for undo grouping.
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.undo.depth()
    }

    /// Visible document rows the last render drew.
    #[must_use]
    pub fn rendered_rows(&self) -> usize {
        self.view.num_rows
    }
}

// ---------------------------------------------------------------------
// Character classes and position stepping (vim's `cls` / `inc` / `dec`)
// ---------------------------------------------------------------------

/// vim's `iskeyword` default: letters, digits, `_`, and non-ASCII
/// alphabetics.
#[must_use]
pub fn is_keyword(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Blank,
    Punct,
    Word,
}

fn class_of(c: Option<char>, big: bool) -> Class {
    match c {
        None => Class::Blank,
        Some(c) if c.is_whitespace() => Class::Blank,
        Some(_) if big => Class::Word,
        Some(c) if is_keyword(c) => Class::Word,
        Some(_) => Class::Punct,
    }
}

fn row(lines: &Lines, r: usize) -> &[char] {
    lines.get(RowIndex::new(r)).map_or(&[][..], Vec::as_slice)
}

fn row_len(lines: &Lines, r: usize) -> usize {
    lines.len_col(r).unwrap_or(0)
}

fn char_at(lines: &Lines, p: Index2) -> Option<char> {
    row(lines, p.row).get(p.col).copied()
}

fn cls(lines: &Lines, p: Index2, big: bool) -> Class {
    class_of(char_at(lines, p), big)
}

fn line_empty(lines: &Lines, r: usize) -> bool {
    row_len(lines, r) == 0
}

/// vim `inc`: 0 = moved within the row, 2 = moved onto end-of-line,
/// 1 = moved to the next row, -1 = at end of buffer.
fn inc(lines: &Lines, p: &mut Index2) -> i8 {
    let len = row_len(lines, p.row);
    if p.col < len {
        p.col += 1;
        return if p.col < len { 0 } else { 2 };
    }
    if p.row + 1 < lines.len() {
        p.row += 1;
        p.col = 0;
        return 1;
    }
    -1
}

/// vim `dec`: 0 = moved within the row, 1 = moved to the previous row's
/// end-of-line, -1 = at start of buffer.
fn dec(lines: &Lines, p: &mut Index2) -> i8 {
    if p.col > 0 {
        p.col = p.col.min(row_len(lines, p.row)) - 1;
        return 0;
    }
    if p.row > 0 {
        p.row -= 1;
        p.col = row_len(lines, p.row);
        return 1;
    }
    -1
}

fn skip_class(lines: &Lines, p: &mut Index2, c: Class, big: bool, forward: bool) -> bool {
    while cls(lines, *p, big) == c {
        let r = if forward {
            inc(lines, p)
        } else {
            dec(lines, p)
        };
        if r == -1 {
            return true;
        }
    }
    false
}

/// vim `fwd_word`. `eol` is set when an operator is pending: then the
/// last word of a line stops at its end-of-line instead of wrapping.
fn fwd_word(lines: &Lines, p: &mut Index2, count: usize, big: bool, eol: bool) {
    for n in (0..count).rev() {
        let last_count = n == 0;
        let sclass = cls(lines, *p, big);
        let last_line = p.row + 1 >= lines.len();
        let i = inc(lines, p);
        if i == -1 || (i >= 1 && last_line) {
            return;
        }
        if i >= 1 && eol && last_count {
            return;
        }
        if sclass != Class::Blank {
            while cls(lines, *p, big) == sclass {
                let i = inc(lines, p);
                if i == -1 || (i >= 1 && eol && last_count) {
                    return;
                }
            }
        }
        while cls(lines, *p, big) == Class::Blank {
            if p.col == 0 && line_empty(lines, p.row) {
                break;
            }
            let i = inc(lines, p);
            if i == -1 || (i >= 1 && eol && last_count) {
                return;
            }
        }
    }
}

/// vim `bck_word`.
fn bck_word(lines: &Lines, p: &mut Index2, count: usize, big: bool) {
    'outer: for _ in 0..count {
        if dec(lines, p) == -1 {
            return;
        }
        while cls(lines, *p, big) == Class::Blank {
            if p.col == 0 && line_empty(lines, p.row) {
                continue 'outer;
            }
            if dec(lines, p) == -1 {
                return;
            }
        }
        let c = cls(lines, *p, big);
        if skip_class(lines, p, c, big, false) {
            return;
        }
        inc(lines, p);
    }
}

/// vim `end_word` (`stop = false`, `empty = false`).
fn end_word(lines: &Lines, p: &mut Index2, count: usize, big: bool) {
    for _ in 0..count {
        let sclass = cls(lines, *p, big);
        if inc(lines, p) == -1 {
            return;
        }
        if cls(lines, *p, big) == sclass && sclass != Class::Blank {
            if skip_class(lines, p, sclass, big, true) {
                return;
            }
        } else {
            while cls(lines, *p, big) == Class::Blank {
                if inc(lines, p) == -1 {
                    return;
                }
            }
            let c = cls(lines, *p, big);
            if skip_class(lines, p, c, big, true) {
                return;
            }
        }
        dec(lines, p);
    }
}

/// vim `bckend_word` (`eol = false`).
fn bckend_word(lines: &Lines, p: &mut Index2, count: usize, big: bool) {
    for _ in 0..count {
        let sclass = cls(lines, *p, big);
        if dec(lines, p) == -1 {
            return;
        }
        if sclass != Class::Blank {
            while cls(lines, *p, big) == sclass {
                if dec(lines, p) == -1 {
                    return;
                }
            }
        }
        while cls(lines, *p, big) == Class::Blank {
            if p.col == 0 && line_empty(lines, p.row) {
                break;
            }
            if dec(lines, p) == -1 {
                return;
            }
        }
    }
}

fn first_non_blank(lines: &Lines, r: usize) -> usize {
    let chars = row(lines, r);
    chars
        .iter()
        .position(|c| !c.is_whitespace())
        .unwrap_or(chars.len().saturating_sub(1))
}

fn clamp_normal(lines: &Lines, p: Index2) -> Index2 {
    let last_row = lines.len().saturating_sub(1);
    let r = p.row.min(last_row);
    Index2::new(r, p.col.min(row_len(lines, r).saturating_sub(1)))
}

// ---------------------------------------------------------------------
// Motions
// ---------------------------------------------------------------------

/// A find-char motion: `f` / `t` forward, `F` / `T` backward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Find {
    pub ch: char,
    pub forward: bool,
    /// `t` / `T`: stop one short of the character.
    pub till: bool,
}

impl Find {
    /// The same find in the other direction (`,`).
    #[must_use]
    pub fn reversed(self) -> Self {
        Self {
            forward: !self.forward,
            ..self
        }
    }
}

/// Every motion an operator can take, and that `MoveBy` can perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordForward {
        big: bool,
    },
    WordBackward {
        big: bool,
    },
    WordEnd {
        big: bool,
    },
    WordEndBackward {
        big: bool,
    },
    LineStart,
    FirstNonBlank,
    LineEnd,
    FirstRow,
    LastRow,
    /// `{n}G` / `{n}gg`: 1-based line.
    GotoLine(usize),
    ScreenTop,
    ScreenMiddle,
    ScreenBottom,
    ParagraphForward,
    ParagraphBackward,
    MatchingBracket,
    Find(Find),
    /// `;` / `,` repeat of a find: `t` skips the adjacent match.
    RepeatFind(Find),
    SearchNext,
    SearchPrevious,
}

/// How an operator treats the span a motion covers (`:h exclusive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    Exclusive,
    Inclusive,
    Linewise,
}

impl Motion {
    fn kind(self) -> MotionKind {
        use Motion::*;
        match self {
            Up | Down | FirstRow | LastRow | GotoLine(_) | ScreenTop | ScreenMiddle
            | ScreenBottom => MotionKind::Linewise,
            WordEnd { .. } | WordEndBackward { .. } | LineEnd | MatchingBracket => {
                MotionKind::Inclusive
            }
            Find(f) | RepeatFind(f) if f.forward => MotionKind::Inclusive,
            _ => MotionKind::Exclusive,
        }
    }
}

fn find_in_line(
    lines: &Lines,
    from: Index2,
    f: Find,
    count: usize,
    repeat: bool,
) -> Option<Index2> {
    let chars = row(lines, from.row);
    let mut col = from.col;
    for n in 0..count {
        // A repeated `t` would otherwise stop dead on the match it's
        // already next to.
        let skip = usize::from(f.till && (repeat || n > 0));
        if f.forward {
            let start = col + 1 + skip;
            let hit = chars
                .iter()
                .enumerate()
                .skip(start)
                .find(|(_, c)| **c == f.ch)?;
            col = hit.0;
        } else {
            let end = col.checked_sub(skip)?;
            let hit = chars[..end.min(chars.len())]
                .iter()
                .rposition(|c| *c == f.ch)?;
            col = hit;
        }
    }
    let col = match (f.till, f.forward) {
        (true, true) => col - 1,
        (true, false) => col + 1,
        _ => col,
    };
    Some(Index2::new(from.row, col))
}

fn screen_row(state: &EditorState, which: Motion, count: usize) -> usize {
    let len = state.lines.len();
    let top = state
        .hidden
        .snap(state.view.viewport.y.min(len.saturating_sub(1)));
    let shown = state.view.num_rows.max(1);
    let bottom = state.hidden.step(top, shown - 1, false, len);
    match which {
        Motion::ScreenTop => state
            .hidden
            .step(top, count.saturating_sub(1), false, len)
            .min(bottom),
        Motion::ScreenBottom => state
            .hidden
            .step(bottom, count.saturating_sub(1), true, len)
            .max(top),
        _ => state.hidden.step(
            top,
            (state
                .hidden
                .visible_between(top, bottom + 1)
                .saturating_sub(1))
                / 2,
            false,
            len,
        ),
    }
}

/// Where `motion` (repeated `count` times) takes the cursor, and how an
/// operator should treat the span. `op_pending` selects vim's
/// operator-pending variants (`dw` on a line's last word stops at its
/// end). `None` when the motion fails (no match, buffer edge).
pub fn resolve_motion(
    state: &mut EditorState,
    motion: Motion,
    count: usize,
    op_pending: bool,
) -> Option<(Index2, MotionKind)> {
    use super::{Execute, FindNext, FindPrevious, MoveParagraphBackward, MoveParagraphForward};
    let count = count.max(1);
    let lines = &state.lines;
    let len = lines.len();
    if len == 0 {
        return None;
    }
    let cur = state.cursor;
    let cur = Index2::new(
        cur.row.min(len - 1),
        cur.col.min(row_len(lines, cur.row.min(len - 1))),
    );
    let kind = motion.kind();
    let target = match motion {
        Motion::Left => {
            if cur.col == 0 {
                return None;
            }
            Index2::new(cur.row, cur.col.saturating_sub(count))
        }
        Motion::Right => {
            let rl = row_len(lines, cur.row);
            let limit = if op_pending { rl } else { rl.saturating_sub(1) };
            if cur.col >= limit {
                return op_pending.then_some((cur, MotionKind::Exclusive));
            }
            Index2::new(cur.row, (cur.col + count).min(limit))
        }
        Motion::Up => {
            let r = state.hidden.step(cur.row, count, true, len);
            if r == cur.row {
                return None;
            }
            Index2::new(r, cur.col)
        }
        Motion::Down => {
            let r = state.hidden.step(cur.row, count, false, len);
            if r == cur.row {
                return None;
            }
            Index2::new(r, cur.col)
        }
        Motion::WordForward { big } => {
            let mut p = cur;
            // `cw` on a non-blank is `ce` (`:h cw`).
            fwd_word(lines, &mut p, count, big, op_pending);
            p
        }
        Motion::WordBackward { big } => {
            let mut p = cur;
            bck_word(lines, &mut p, count, big);
            p
        }
        Motion::WordEnd { big } => {
            let mut p = cur;
            end_word(lines, &mut p, count, big);
            p
        }
        Motion::WordEndBackward { big } => {
            let mut p = cur;
            bckend_word(lines, &mut p, count, big);
            p
        }
        Motion::LineStart => Index2::new(cur.row, 0),
        Motion::FirstNonBlank => Index2::new(cur.row, first_non_blank(lines, cur.row)),
        Motion::LineEnd => {
            let r = (cur.row + count - 1).min(len - 1);
            Index2::new(r, row_len(lines, r).saturating_sub(1))
        }
        Motion::FirstRow => Index2::new(0, first_non_blank(lines, 0)),
        Motion::LastRow => Index2::new(len - 1, first_non_blank(lines, len - 1)),
        Motion::GotoLine(n) => {
            let r = n.saturating_sub(1).min(len - 1);
            Index2::new(r, first_non_blank(lines, r))
        }
        Motion::ScreenTop | Motion::ScreenMiddle | Motion::ScreenBottom => {
            let r = screen_row(state, motion, count);
            Index2::new(r, first_non_blank(&state.lines, r))
        }
        Motion::Find(f) => find_in_line(lines, cur, f, count, false)?,
        Motion::RepeatFind(f) => find_in_line(lines, cur, f, count, true)?,
        Motion::ParagraphForward
        | Motion::ParagraphBackward
        | Motion::MatchingBracket
        | Motion::SearchNext
        | Motion::SearchPrevious => {
            // Reuse edtui's own implementations on the live state, then
            // put the cursor back: these only move the cursor.
            let saved_cursor = state.cursor;
            let saved_mode = state.mode;
            let saved_sel = state.selection.take();
            state.mode = EditorMode::Normal;
            for _ in 0..count {
                match motion {
                    Motion::ParagraphForward => MoveParagraphForward().execute(state),
                    Motion::ParagraphBackward => MoveParagraphBackward().execute(state),
                    Motion::MatchingBracket => super::MoveToMatchinBracket().execute(state),
                    Motion::SearchNext => FindNext.execute(state),
                    _ => FindPrevious.execute(state),
                }
            }
            let p = state.cursor;
            state.cursor = saved_cursor;
            state.mode = saved_mode;
            state.selection = saved_sel;
            if p == saved_cursor && motion == Motion::MatchingBracket {
                return None;
            }
            p
        }
    };
    Some((target, kind))
}

/// Move the cursor by a motion (`count` times).
#[derive(Clone, Copy, Debug)]
pub struct MoveBy(pub Motion, pub usize);

impl Execute for MoveBy {
    fn execute(&mut self, state: &mut EditorState) {
        let Some((target, _)) = resolve_motion(state, self.0, self.1, false) else {
            return;
        };
        let target = match state.mode {
            EditorMode::Visual => {
                let r = target.row.min(state.lines.len().saturating_sub(1));
                Index2::new(r, target.col.min(row_len(&state.lines, r)))
            }
            _ => clamp_normal(&state.lines, target),
        };
        // Vertical motions keep the column where they can, like edtui's.
        state.cursor = target;
        if state.mode == EditorMode::Visual {
            set_selection_with_lines(&mut state.selection, state.cursor, &state.lines);
        }
    }
}

/// KLUDGE-PATCH: motions — put the cursor on a position the host
/// resolved itself (kludge's display-row `j` / `k` in a wrapped buffer);
/// in visual mode the selection follows, as every edtui motion's does.
#[derive(Clone, Copy, Debug)]
pub struct MoveTo(pub Index2);

impl Execute for MoveTo {
    fn execute(&mut self, state: &mut EditorState) {
        state.cursor = self.0;
        if state.mode == EditorMode::Visual {
            set_selection_with_lines(&mut state.selection, state.cursor, &state.lines);
        }
    }
}

// ---------------------------------------------------------------------
// Text objects
// ---------------------------------------------------------------------

/// What `i…` / `a…` select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextObject {
    Word { big: bool },
    Quote(char),
    Block { open: char, close: char },
}

impl TextObject {
    /// The object a key after `i` / `a` names, if any.
    #[must_use]
    pub fn from_key(c: char) -> Option<Self> {
        Some(match c {
            'w' => Self::Word { big: false },
            'W' => Self::Word { big: true },
            '"' | '\'' | '`' => Self::Quote(c),
            '(' | ')' | 'b' => Self::Block {
                open: '(',
                close: ')',
            },
            '{' | '}' | 'B' => Self::Block {
                open: '{',
                close: '}',
            },
            '[' | ']' => Self::Block {
                open: '[',
                close: ']',
            },
            '<' | '>' => Self::Block {
                open: '<',
                close: '>',
            },
            _ => return None,
        })
    }
}

/// A resolved span. `end` is inclusive; `end.col == row len` means the
/// span takes the line break too. `empty` is an object with nothing
/// inside (`i(` on `()`), which `c` still turns into an insert point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: Index2,
    pub end: Index2,
    pub linewise: bool,
    pub empty: bool,
}

impl Span {
    /// Rows the span touches, inclusive.
    #[must_use]
    pub fn rows(&self) -> (usize, usize) {
        (self.start.row, self.end.row)
    }
}

fn word_object(lines: &Lines, cur: Index2, big: bool, around: bool, count: usize) -> Option<Span> {
    let chars = row(lines, cur.row);
    if chars.is_empty() {
        return None;
    }
    let col = cur.col.min(chars.len() - 1);
    let class = |i: usize| class_of(chars.get(i).copied(), big);
    let run_end = |from: usize| {
        let c = class(from);
        let mut e = from;
        while e + 1 < chars.len() && class(e + 1) == c {
            e += 1;
        }
        e
    };
    let mut start = col;
    let c0 = class(col);
    while start > 0 && class(start - 1) == c0 {
        start -= 1;
    }
    let mut end = run_end(col);
    let on_blank = c0 == Class::Blank;
    for _ in 1..count {
        if end + 1 >= chars.len() {
            break;
        }
        end = run_end(end + 1);
    }
    if around {
        if on_blank {
            // Blank run plus the word after it.
            if end + 1 < chars.len() {
                end = run_end(end + 1);
            }
        } else if end + 1 < chars.len() && class(end + 1) == Class::Blank {
            end = run_end(end + 1);
        } else {
            // No trailing blanks: take the leading ones instead.
            while start > 0 && class(start - 1) == Class::Blank {
                start -= 1;
            }
        }
    }
    Some(Span {
        start: Index2::new(cur.row, start),
        end: Index2::new(cur.row, end),
        linewise: false,
        empty: false,
    })
}

fn quote_object(lines: &Lines, cur: Index2, q: char, around: bool) -> Option<Span> {
    let chars = row(lines, cur.row);
    let quotes: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter(|(i, c)| **c == q && (*i == 0 || chars[i - 1] != '\\'))
        .map(|(i, _)| i)
        .collect();
    let col = cur.col;
    let (open, close) = if let Some(idx) = quotes.iter().position(|&i| i == col) {
        // On a quote: pairs are counted from the start of the line.
        if idx % 2 == 0 {
            (quotes[idx], *quotes.get(idx + 1)?)
        } else {
            (quotes[idx - 1], quotes[idx])
        }
    } else {
        let before = quotes.iter().rev().find(|&&i| i < col).copied();
        let after = quotes.iter().find(|&&i| i > col).copied();
        match (before, after) {
            (Some(b), Some(a)) => (b, a),
            (None, Some(a)) => {
                // Before the first quote: the first string after the cursor.
                let next = quotes.iter().find(|&&i| i > a).copied()?;
                (a, next)
            }
            _ => return None,
        }
    };
    let r = cur.row;
    if around {
        let mut s = open;
        let mut e = close;
        if e + 1 < chars.len() && chars[e + 1].is_whitespace() {
            while e + 1 < chars.len() && chars[e + 1].is_whitespace() {
                e += 1;
            }
        } else {
            while s > 0 && chars[s - 1].is_whitespace() {
                s -= 1;
            }
        }
        return Some(Span {
            start: Index2::new(r, s),
            end: Index2::new(r, e),
            linewise: false,
            empty: false,
        });
    }
    Some(Span {
        start: Index2::new(r, open + 1),
        end: Index2::new(r, close.saturating_sub(1)),
        linewise: false,
        empty: close == open + 1,
    })
}

fn find_open(lines: &Lines, cur: Index2, open: char, close: char) -> Option<Index2> {
    if char_at(lines, cur) == Some(open) {
        return Some(cur);
    }
    let mut depth = 0usize;
    let mut p = cur;
    if char_at(lines, cur) == Some(close) {
        // Start the backward scan left of the closer, owning it.
        depth = 0;
        if dec(lines, &mut p) == -1 {
            return None;
        }
    }
    loop {
        match char_at(lines, p) {
            Some(c) if c == close => depth += 1,
            Some(c) if c == open => {
                if depth == 0 {
                    return Some(p);
                }
                depth -= 1;
            }
            _ => {}
        }
        if dec(lines, &mut p) == -1 {
            return None;
        }
    }
}

fn find_close(lines: &Lines, open_at: Index2, open: char, close: char) -> Option<Index2> {
    let mut depth = 0usize;
    let mut p = open_at;
    loop {
        if inc(lines, &mut p) == -1 {
            return None;
        }
        match char_at(lines, p) {
            Some(c) if c == open => depth += 1,
            Some(c) if c == close => {
                if depth == 0 {
                    return Some(p);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
}

fn block_object(
    lines: &Lines,
    cur: Index2,
    open: char,
    close: char,
    around: bool,
    count: usize,
) -> Option<Span> {
    let mut o = find_open(lines, cur, open, close)?;
    let mut c = find_close(lines, o, open, close)?;
    for _ in 1..count {
        let mut before = o;
        if dec(lines, &mut before) == -1 {
            break;
        }
        let Some(o2) = find_open(lines, before, open, close) else {
            break;
        };
        let Some(c2) = find_close(lines, o2, open, close) else {
            break;
        };
        o = o2;
        c = c2;
    }
    if around {
        return Some(Span {
            start: o,
            end: c,
            linewise: false,
            empty: false,
        });
    }
    // vim: `{` ending its line and `}` preceded only by blanks select
    // the lines in between, whole.
    let open_ends_line = o.col + 1 >= row_len(lines, o.row);
    let close_starts_line = row(lines, c.row)[..c.col]
        .iter()
        .all(|ch| ch.is_whitespace());
    if open_ends_line && close_starts_line && c.row > o.row {
        if c.row == o.row + 1 {
            return Some(Span {
                start: Index2::new(c.row, 0),
                end: Index2::new(c.row, 0),
                linewise: false,
                empty: true,
            });
        }
        return Some(Span {
            start: Index2::new(o.row + 1, 0),
            end: Index2::new(c.row - 1, row_len(lines, c.row - 1).saturating_sub(1)),
            linewise: true,
            empty: false,
        });
    }
    let mut start = o;
    inc(lines, &mut start);
    if start == c {
        return Some(Span {
            start,
            end: start,
            linewise: false,
            empty: true,
        });
    }
    let mut end = c;
    dec(lines, &mut end);
    Some(Span {
        start,
        end,
        linewise: false,
        empty: false,
    })
}

/// The span `i…` / `a…` selects at the cursor, `count` levels out.
#[must_use]
pub fn text_object_span(
    state: &EditorState,
    obj: TextObject,
    around: bool,
    count: usize,
) -> Option<Span> {
    let lines = &state.lines;
    if lines.is_empty() {
        return None;
    }
    let count = count.max(1);
    match obj {
        TextObject::Word { big } => word_object(lines, state.cursor, big, around, count),
        TextObject::Quote(q) => quote_object(lines, state.cursor, q, around),
        TextObject::Block { open, close } => {
            block_object(lines, state.cursor, open, close, around, count)
        }
    }
}

/// Visual-mode `a…` / `i…`: select the object.
#[derive(Clone, Copy, Debug)]
pub struct SelectObject {
    pub object: TextObject,
    pub around: bool,
}

impl Execute for SelectObject {
    fn execute(&mut self, state: &mut EditorState) {
        let Some(span) = text_object_span(state, self.object, self.around, 1) else {
            return;
        };
        if span.empty {
            return;
        }
        let end = Index2::new(
            span.end.row,
            span.end
                .col
                .min(row_len(&state.lines, span.end.row).saturating_sub(1)),
        );
        let mut sel = Selection::new(span.start, end);
        if span.linewise {
            sel = sel.line_mode();
        }
        state.selection = Some(sel);
        state.cursor = end;
        state.mode = EditorMode::Visual;
    }
}

// ---------------------------------------------------------------------
// Operators
// ---------------------------------------------------------------------

/// A vim operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
}

impl Operator {
    /// The operator a key names (`d c y > <`).
    #[must_use]
    pub fn from_key(c: char) -> Option<Self> {
        Some(match c {
            'd' => Self::Delete,
            'c' => Self::Change,
            'y' => Self::Yank,
            '>' => Self::Indent,
            '<' => Self::Outdent,
            _ => return None,
        })
    }

    /// The key that doubles this operator into its linewise form.
    #[must_use]
    pub fn key(self) -> char {
        match self {
            Self::Delete => 'd',
            Self::Change => 'c',
            Self::Yank => 'y',
            Self::Indent => '>',
            Self::Outdent => '<',
        }
    }
}

/// What an operator acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Motion(Motion),
    /// The doubled form (`dd`, `cc`, `>>`) and `_`: `count` lines.
    Lines,
    Object {
        object: TextObject,
        around: bool,
    },
    // KLUDGE-PATCH: daily-driver — a span the host resolved itself (the
    // paragraph / tag / argument objects in kludge-buffer's textobj.rs).
    /// A span resolved by the caller.
    Span(Span),
}

/// Resolve the span `op` + `target` would act on, without changing
/// anything. Public so the host can open folds the span touches first.
pub fn operator_span(
    state: &mut EditorState,
    op: Operator,
    target: Target,
    count: usize,
) -> Option<Span> {
    let count = count.max(1);
    let lines_len = state.lines.len();
    if lines_len == 0 {
        return None;
    }
    let cur = clamp_normal(&state.lines, state.cursor);
    match target {
        // KLUDGE-PATCH: daily-driver
        Target::Span(span) => {
            if matches!(op, Operator::Indent | Operator::Outdent) {
                return Some(Span {
                    linewise: true,
                    ..span
                });
            }
            Some(span)
        }
        Target::Lines => {
            let end = (cur.row + count - 1).min(lines_len - 1);
            Some(Span {
                start: Index2::new(cur.row, 0),
                end: Index2::new(end, row_len(&state.lines, end)),
                linewise: true,
                empty: false,
            })
        }
        Target::Object { object, around } => {
            let span = text_object_span(state, object, around, count)?;
            if matches!(op, Operator::Indent | Operator::Outdent) {
                return Some(Span {
                    linewise: true,
                    ..span
                });
            }
            Some(span)
        }
        Target::Motion(m) => {
            // `cw` / `cW` on a non-blank change to the end of the word.
            let m = match (op, m) {
                (Operator::Change, Motion::WordForward { big })
                    if cls(&state.lines, cur, big) != Class::Blank =>
                {
                    Motion::WordEnd { big }
                }
                _ => m,
            };
            let saved = state.cursor;
            state.cursor = cur;
            let resolved = resolve_motion(state, m, count, true);
            state.cursor = saved;
            let (target, kind) = resolved?;
            let (mut start, mut end) = if target < cur {
                (target, cur)
            } else {
                (cur, target)
            };
            let kind = if matches!(op, Operator::Indent | Operator::Outdent) {
                MotionKind::Linewise
            } else {
                kind
            };
            match kind {
                MotionKind::Linewise => Some(Span {
                    start: Index2::new(start.row, 0),
                    end: Index2::new(end.row, row_len(&state.lines, end.row)),
                    linewise: true,
                    empty: false,
                }),
                MotionKind::Inclusive => {
                    if start.row == end.row && row_len(&state.lines, end.row) == 0 {
                        // Nothing on an empty line (`C`, `d$` there).
                        return Some(Span {
                            start,
                            end: start,
                            linewise: false,
                            empty: true,
                        });
                    }
                    end.col = end
                        .col
                        .min(row_len(&state.lines, end.row).saturating_sub(1));
                    Some(Span {
                        start,
                        end,
                        linewise: false,
                        empty: false,
                    })
                }
                MotionKind::Exclusive => {
                    if start == end {
                        // `c` still gets its insert point (`s` on an
                        // empty line); `d` / `y` have nothing to do.
                        return (op == Operator::Change).then_some(Span {
                            start,
                            end,
                            linewise: false,
                            empty: true,
                        });
                    }
                    // `:h exclusive`: an end in column 0 moves back to the
                    // previous line's end and the motion becomes
                    // inclusive; if the start is at or before the first
                    // non-blank, it becomes linewise.
                    if end.col == 0 && end.row > start.row {
                        let before_text = start.col <= first_non_blank(&state.lines, start.row);
                        let prev = end.row - 1;
                        if before_text {
                            return Some(Span {
                                start: Index2::new(start.row, 0),
                                end: Index2::new(prev, row_len(&state.lines, prev)),
                                linewise: true,
                                empty: false,
                            });
                        }
                        end = Index2::new(prev, row_len(&state.lines, prev).saturating_sub(1));
                        return Some(Span {
                            start,
                            end,
                            linewise: false,
                            empty: false,
                        });
                    }
                    // Exclusive: step the end back one position.
                    if end.col == 0 {
                        // Same row, col 0: nothing between.
                        return None;
                    }
                    end.col -= 1;
                    start.col = start.col.min(row_len(&state.lines, start.row));
                    Some(Span {
                        start,
                        end,
                        linewise: false,
                        empty: false,
                    })
                }
            }
        }
    }
}

/// The text a span covers, in edtui's register format: linewise text
/// starts with `\n` (what `Paste` reads as "put below").
fn span_text(lines: &Lines, span: &Span) -> String {
    let mut out = String::new();
    if span.linewise {
        for r in span.start.row..=span.end.row {
            out.push('\n');
            out.extend(row(lines, r).iter());
        }
        return out;
    }
    let mut p = span.start;
    loop {
        match char_at(lines, p) {
            Some(c) => out.push(c),
            // End-of-line inside the span is the line break.
            None if p.row + 1 < lines.len() => out.push('\n'),
            None => {}
        }
        if p == span.end {
            break;
        }
        if inc(lines, &mut p) == -1 || p > span.end {
            break;
        }
    }
    out
}

/// Remove a charwise span: `end` inclusive, `end.col == len` joins.
fn remove_chars(lines: &mut Lines, span: &Span) {
    let (s, e) = (span.start, span.end);
    let end_len = row_len(lines, e.row);
    let (tail_row, tail_col) = if e.col < end_len {
        (e.row, e.col + 1)
    } else if e.row + 1 < lines.len() {
        (e.row + 1, 0)
    } else {
        (e.row, end_len)
    };
    let tail: Vec<char> = row(lines, tail_row)[tail_col.min(row_len(lines, tail_row))..].to_vec();
    let head: Vec<char> = row(lines, s.row)[..s.col.min(row_len(lines, s.row))].to_vec();
    for r in (s.row + 1..=tail_row).rev() {
        lines.remove(RowIndex::new(r));
    }
    if let Some(r) = lines.get_mut(RowIndex::new(s.row)) {
        *r = head;
        r.extend(tail);
    }
}

fn remove_rows(lines: &mut Lines, from: usize, to: usize) {
    for r in (from..=to.min(lines.len().saturating_sub(1))).rev() {
        lines.remove(RowIndex::new(r));
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
}

/// The indent unit: a tab when the file indents with tabs, else
/// `tab_width` spaces.
fn indent_unit(state: &EditorState) -> Vec<char> {
    let uses_tabs = state
        .lines
        .iter_row()
        .find(|r| r.first().is_some_and(|c| *c == ' ' || *c == '\t'))
        .is_some_and(|r| r[0] == '\t');
    if uses_tabs {
        vec!['\t']
    } else {
        vec![' '; state.view.tab_width.max(1)]
    }
}

fn shift_rows(state: &mut EditorState, from: usize, to: usize, outdent: bool, times: usize) {
    let unit = indent_unit(state);
    let width = state.view.tab_width.max(1);
    for r in from..=to.min(state.lines.len().saturating_sub(1)) {
        let Some(chars) = state.lines.get_mut(RowIndex::new(r)) else {
            continue;
        };
        for _ in 0..times.max(1) {
            if outdent {
                let n = match chars.first() {
                    Some('\t') => 1,
                    _ => chars.iter().take(width).take_while(|c| **c == ' ').count(),
                };
                chars.drain(..n);
            } else if !chars.is_empty() {
                let mut v = unit.clone();
                v.extend(chars.iter());
                *chars = v;
            }
        }
    }
    let row = from.min(state.lines.len().saturating_sub(1));
    state.cursor = Index2::new(row, first_non_blank(&state.lines, row));
}

/// Apply operator `op` to `target`, `count` times over (`3dd`, `d2w`).
#[derive(Clone, Copy, Debug)]
pub struct Operate {
    pub op: Operator,
    pub target: Target,
    pub count: usize,
}

impl Execute for Operate {
    fn execute(&mut self, state: &mut EditorState) {
        let Some(span) = operator_span(state, self.op, self.target, self.count) else {
            return;
        };
        match self.op {
            Operator::Yank => {
                if !span.empty {
                    let text = span_text(&state.lines, &span);
                    state.clip.set_text(text);
                }
                if span.linewise {
                    state.cursor.row = span.start.row;
                } else {
                    state.cursor = span.start;
                }
            }
            Operator::Indent | Operator::Outdent => {
                state.capture();
                shift_rows(
                    state,
                    span.start.row,
                    span.end.row,
                    self.op == Operator::Outdent,
                    1,
                );
            }
            Operator::Delete | Operator::Change => {
                state.capture();
                if span.empty {
                    state.cursor = span.start;
                } else {
                    let text = span_text(&state.lines, &span);
                    state.clip.set_text(text);
                    if span.linewise {
                        if self.op == Operator::Change {
                            // `cc` keeps the first line's indent.
                            let indent: Vec<char> = row(&state.lines, span.start.row)
                                .iter()
                                .take_while(|c| c.is_whitespace())
                                .copied()
                                .collect();
                            let n = indent.len();
                            if span.end.row > span.start.row {
                                remove_rows(&mut state.lines, span.start.row + 1, span.end.row);
                            }
                            if let Some(r) = state.lines.get_mut(RowIndex::new(span.start.row)) {
                                *r = indent;
                            }
                            state.cursor = Index2::new(span.start.row, n);
                        } else {
                            remove_rows(&mut state.lines, span.start.row, span.end.row);
                            let r = span.start.row.min(state.lines.len().saturating_sub(1));
                            state.cursor = Index2::new(r, first_non_blank(&state.lines, r));
                        }
                    } else {
                        remove_chars(&mut state.lines, &span);
                        state.cursor = span.start;
                    }
                }
                if self.op == Operator::Change {
                    state.selection = None;
                    state.mode = EditorMode::Insert;
                    return;
                }
                state.cursor = clamp_normal(&state.lines, state.cursor);
            }
        }
    }
}

// ---------------------------------------------------------------------
// Small edits
// ---------------------------------------------------------------------

/// `r{c}` with a count: replace `count` characters.
#[derive(Clone, Copy, Debug)]
pub struct ReplaceChars {
    pub ch: char,
    pub count: usize,
}

impl Execute for ReplaceChars {
    fn execute(&mut self, state: &mut EditorState) {
        let count = self.count.max(1);
        let cur = state.cursor;
        let len = row_len(&state.lines, cur.row);
        if cur.col + count > len {
            return;
        }
        state.capture();
        if let Some(r) = state.lines.get_mut(RowIndex::new(cur.row)) {
            for c in &mut r[cur.col..cur.col + count] {
                *c = self.ch;
            }
        }
        state.cursor.col = cur.col + count - 1;
    }
}

/// `~`: toggle the case of `count` characters and step past them.
#[derive(Clone, Copy, Debug)]
pub struct ToggleCase(pub usize);

impl Execute for ToggleCase {
    fn execute(&mut self, state: &mut EditorState) {
        let cur = state.cursor;
        let len = row_len(&state.lines, cur.row);
        if cur.col >= len {
            return;
        }
        state.capture();
        let end = (cur.col + self.0.max(1)).min(len);
        if let Some(r) = state.lines.get_mut(RowIndex::new(cur.row)) {
            for c in &mut r[cur.col..end] {
                *c = if c.is_uppercase() {
                    c.to_lowercase().next().unwrap_or(*c)
                } else {
                    c.to_uppercase().next().unwrap_or(*c)
                };
            }
        }
        state.cursor.col = end.min(len.saturating_sub(1));
    }
}

/// `P`: put the register before the cursor (above, for a linewise one).
#[derive(Clone, Copy, Debug)]
pub struct PasteBefore;

impl Execute for PasteBefore {
    fn execute(&mut self, state: &mut EditorState) {
        let text = state.clip.get_text();
        if text.is_empty() {
            return;
        }
        state.capture();
        let text = if state.view.single_line {
            text.replace('\n', " ")
        } else {
            text
        };
        if state.lines.is_empty() {
            state.lines.push(Vec::new());
        }
        let cur = clamp_normal(&state.lines, state.cursor);
        if let Some(body) = text.strip_prefix('\n') {
            for (i, line) in body.split('\n').enumerate() {
                state.lines.insert(
                    RowIndex::new(cur.row + i),
                    line.chars().collect::<Vec<char>>(),
                );
            }
            state.cursor = Index2::new(cur.row, first_non_blank(&state.lines, cur.row));
            return;
        }
        let rowv = row(&state.lines, cur.row).to_vec();
        let at = cur.col.min(rowv.len());
        let (head, tail) = rowv.split_at(at);
        let pieces: Vec<&str> = text.split('\n').collect();
        let mut new_rows: Vec<Vec<char>> = Vec::with_capacity(pieces.len());
        for (i, p) in pieces.iter().enumerate() {
            let mut v: Vec<char> = if i == 0 { head.to_vec() } else { Vec::new() };
            v.extend(p.chars());
            new_rows.push(v);
        }
        let last = new_rows.len() - 1;
        let end_col = new_rows[last].len().saturating_sub(1);
        new_rows[last].extend(tail.iter());
        if let Some(r) = state.lines.get_mut(RowIndex::new(cur.row)) {
            *r = new_rows[0].clone();
        }
        for (i, v) in new_rows.into_iter().enumerate().skip(1) {
            state.lines.insert(RowIndex::new(cur.row + i), v);
        }
        state.cursor = Index2::new(cur.row + last, end_col);
    }
}

/// `J` (`spaces`) / `gJ`: join `count` lines (at least two).
#[derive(Clone, Copy, Debug)]
pub struct JoinLines {
    pub spaces: bool,
    pub count: usize,
}

impl Execute for JoinLines {
    fn execute(&mut self, state: &mut EditorState) {
        let joins = self.count.max(2) - 1;
        let r = state.cursor.row;
        if r + 1 >= state.lines.len() {
            return;
        }
        state.capture();
        let mut col = state.cursor.col;
        for _ in 0..joins {
            if r + 1 >= state.lines.len() {
                break;
            }
            let next: Vec<char> = row(&state.lines, r + 1).to_vec();
            state.lines.remove(RowIndex::new(r + 1));
            let Some(cur) = state.lines.get_mut(RowIndex::new(r)) else {
                break;
            };
            if self.spaces {
                // vim: drop the next line's indent and the current
                // line's trailing blanks, then one space (none before
                // a `)` or onto an empty line).
                while cur.last().is_some_and(|c| c.is_whitespace()) {
                    cur.pop();
                }
                let rest: Vec<char> = next
                    .iter()
                    .skip_while(|c| c.is_whitespace())
                    .copied()
                    .collect();
                col = cur.len();
                if !cur.is_empty() && !rest.is_empty() && rest[0] != ')' {
                    cur.push(' ');
                }
                cur.extend(rest);
            } else {
                col = cur.len();
                cur.extend(next);
            }
        }
        let len = row_len(&state.lines, r);
        state.cursor = Index2::new(r, col.min(len.saturating_sub(1)));
    }
}

/// Visual `>` / `<`: shift the selected lines, back to normal mode.
#[derive(Clone, Copy, Debug)]
pub struct ShiftSelection {
    pub outdent: bool,
}

impl Execute for ShiftSelection {
    fn execute(&mut self, state: &mut EditorState) {
        let Some(sel) = state.selection.take() else {
            return;
        };
        state.capture();
        shift_rows(state, sel.start().row, sel.end().row, self.outdent, 1);
        state.mode = EditorMode::Normal;
    }
}

/// `*` / `#`: search the word under the cursor as a whole word.
#[derive(Clone, Copy, Debug)]
pub struct SearchWord {
    pub forward: bool,
}

impl Execute for SearchWord {
    fn execute(&mut self, state: &mut EditorState) {
        let cur = clamp_normal(&state.lines, state.cursor);
        let chars = row(&state.lines, cur.row);
        // The keyword under or after the cursor on this line.
        let Some(at) = (cur.col..chars.len()).find(|&i| is_keyword(chars[i])) else {
            return;
        };
        let mut s = at;
        while s > 0 && is_keyword(chars[s - 1]) {
            s -= 1;
        }
        let mut e = at;
        while e + 1 < chars.len() && is_keyword(chars[e + 1]) {
            e += 1;
        }
        let word: Vec<char> = chars[s..=e].to_vec();
        let n = word.len();
        // KLUDGE-PATCH: motions — exact case (vim's smartcase leaves `*`
        // alone; jagged's `match_indices` folds case).
        let matches: Vec<Index2> = crate::state::search::find_all(&state.lines, &word, false)
            .into_iter()
            .filter(|i| {
                let r = row(&state.lines, i.row);
                let before_ok = i.col == 0 || !is_keyword(r[i.col - 1]);
                let after_ok = r.get(i.col + n).is_none_or(|c| !is_keyword(*c));
                before_ok && after_ok
            })
            .collect();
        if matches.is_empty() {
            return;
        }
        let here = Index2::new(cur.row, s);
        let idx = if self.forward {
            matches.iter().position(|m| *m > here).unwrap_or(0)
        } else {
            matches
                .iter()
                .rposition(|m| *m < here)
                .unwrap_or(matches.len() - 1)
        };
        state.search.start(here);
        state.search.pattern = word.iter().collect();
        state.search.matches = matches;
        state.search.selected_index = Some(idx);
        state.search.reverse = !self.forward;
        state.cursor = state.search.matches[idx];
    }
}

// KLUDGE-PATCH: motions — `?`: a search typed after `/` runs backward.
/// `?` on `Enter`: the match before where the search started, and `n` /
/// `N` keep going up / down (as after `#`).
#[derive(Clone, Copy, Debug)]
pub struct ReverseSearch;

impl Execute for ReverseSearch {
    fn execute(&mut self, state: &mut EditorState) {
        let start = state.search.start_cursor;
        let matches = &state.search.matches;
        if matches.is_empty() {
            return;
        }
        let idx = matches
            .iter()
            .rposition(|m| *m < start)
            .unwrap_or(matches.len() - 1);
        state.search.selected_index = Some(idx);
        state.search.reverse = true;
        state.cursor = state.search.matches[idx];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::InternalClipboard;

    fn st(text: &str) -> EditorState {
        let mut s = EditorState::new(Lines::from(text));
        s.set_clipboard(InternalClipboard::default());
        s
    }

    fn text(s: &EditorState) -> String {
        String::from(s.lines.clone())
    }

    #[test]
    fn word_motions_follow_vim_classes() {
        let mut s = st("foo_bar.baz  qux\n\nend");
        MoveBy(Motion::WordForward { big: false }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(0, 7), "`_` is a word char");
        MoveBy(Motion::WordForward { big: true }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(0, 13));
        MoveBy(Motion::WordForward { big: false }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(1, 0), "w stops on an empty line");
        MoveBy(Motion::WordEndBackward { big: false }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(0, 15));
        MoveBy(Motion::WordBackward { big: true }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(0, 13));
        MoveBy(Motion::WordBackward { big: true }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(0, 0));
        MoveBy(Motion::WordEnd { big: true }, 1).execute(&mut s);
        assert_eq!(s.cursor, Index2::new(0, 10));
    }

    #[test]
    fn undo_group_keeps_one_snapshot() {
        let mut s = st("a\nb\nc\nd");
        assert!(s.begin_undo_group());
        assert!(!s.begin_undo_group(), "nested begin is a no-op");
        for _ in 0..3 {
            Operate {
                op: Operator::Delete,
                target: Target::Lines,
                count: 1,
            }
            .execute(&mut s);
        }
        s.end_undo_group();
        assert_eq!(text(&s), "d");
        assert_eq!(s.undo_depth(), 1);
        s.undo();
        assert_eq!(text(&s), "a\nb\nc\nd");
    }

    #[test]
    fn join_with_and_without_space() {
        let mut s = st("foo  \n    bar\nbaz");
        JoinLines {
            spaces: true,
            count: 3,
        }
        .execute(&mut s);
        assert_eq!(text(&s), "foo bar baz");
        let mut s = st("foo\n  bar");
        JoinLines {
            spaces: false,
            count: 1,
        }
        .execute(&mut s);
        assert_eq!(text(&s), "foo  bar");
    }
}
