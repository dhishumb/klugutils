//! The read-only vim vocabulary every text viewer answers (root
//! `CLAUDE.md`, Code conventions: "every pane that shows text answers the
//! same vim vocabulary").
//!
//! [`ViewerKeys`] is a pure key state machine over anything that is a
//! list of lines ([`ViewLines`]): counts, the motions `h j k l w b e W B
//! E 0 ^ $ gg G { } %`, `PgUp` / `PgDn`, `v` / `V` selections, `y` (a
//! selection, `yy`, `y` + a motion, a `"x` register), `Y`, `/` `?` `n`
//! `N` and `Esc`. It
//! never edits: the edit keys (`i a o d c x p u` ...) are
//! [`ViewerAct::Pass`], so a host may give them a non-editing meaning of
//! its own (HTTP `o` opens a scratch buffer, Git `s` stages) or leave them
//! inert. Searching, folds (`z` chords) and the clipboard stay with the
//! host: the machine says what was asked ([`ViewerAct`]).
//!
//! [`crate::json_view::DocView`] is the stock host (the Cloud detail, the
//! HTTP response, the DB detail, the Notes detail, the Files preview);
//! the Git Preview and review views drive the machine over their own rows.
//! A read-only [`crate::Buffer`] answers the same keys through edtui.
//!
//! Columns are in characters. Nothing here allocates per frame; a motion
//! reads only the lines it walks.

use std::borrow::Cow;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The keys a viewer answers, for help tables and the vocabulary test.
pub const VOCABULARY: &[&str] = &[
    "h", "j", "k", "l", "w", "b", "e", "W", "B", "E", "0", "^", "$", "gg", "G", "{", "}", "%",
    "<count>", "PgUp", "PgDn", "zz", "/", "?", "n", "N", "v", "V", "y", "yy", "Y", "Esc",
];

/// The keys that edit in vim and do nothing to a viewer's text.
pub const EDIT_KEYS: &[char] = &['i', 'a', 'o', 'd', 'c', 'x', 'p', 'u'];

/// Count digits stop growing here (a fat-fingered `99999999j` is a
/// long walk, not an overflow).
const MAX_COUNT: usize = 100_000;

/// A document a viewer walks: lines, plus how folds hide them.
pub trait ViewLines {
    /// Number of lines (a document is never shorter than one).
    fn line_count(&self) -> usize;
    /// Line `row` as shown, without its newline.
    fn line_text(&self, row: usize) -> Cow<'_, str>;
    /// The visible row `n` rows below (or above) `row`. The default
    /// has no folds.
    fn step_row(&self, row: usize, n: usize, up: bool) -> usize {
        let last = self.line_count().saturating_sub(1);
        if up {
            row.saturating_sub(n)
        } else {
            (row + n).min(last)
        }
    }
    /// `row` if visible, else the visible row standing for it.
    fn snap_row(&self, row: usize) -> usize {
        row.min(self.line_count().saturating_sub(1))
    }
    /// The last row a linewise yank of `row` copies (a closed fold's end).
    fn block_end(&self, row: usize) -> usize {
        row
    }
    /// A fast answer for `%` from `p` when the host knows it (a JSON
    /// fold's brackets), so the outermost `{` of a 100k-line body is not
    /// a scan of the whole text. `None`: scan.
    fn bracket_hint(&self, _p: Pos) -> Option<Pos> {
        None
    }
}

/// Plain lines (tests, small hosts).
impl ViewLines for Vec<String> {
    fn line_count(&self) -> usize {
        self.len().max(1)
    }
    fn line_text(&self, row: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.get(row).map(String::as_str).unwrap_or(""))
    }
}

/// A position: row, and column in characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }
}

/// `v` (characters) or `V` (whole lines).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelKind {
    Char,
    Line,
}

/// A selection: where `v` / `V` was pressed, and its kind (the other end
/// is the cursor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub kind: SelKind,
}

/// What a key asks the host for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerAct {
    /// Not a viewer key (an edit key is one): the host's, or inert.
    Pass,
    /// Taken: the cursor, the selection or a pending count / chord moved.
    Moved,
    /// Copy `text` (`lines` lines of it) to the clipboard.
    Yank { text: String, lines: usize },
    /// `Y`: copy the whole text (the host has it in one piece).
    YankAll,
    /// `/` (forward) or `?` (`back`): open the search prompt.
    Search { back: bool },
    /// `n` (`back` false) / `N`: the next hit of the last search, in its
    /// direction (`N` the other way).
    Next { back: bool },
    /// A two-key chord the machine does not own: `z` + key (folds, `zz`),
    /// `g` + key (other than `gg`), `y` + a non-motion key (HTTP `yh`).
    Chord(char, char),
}

/// The viewer's key state: the cursor column (the row is the host's),
/// a pending count / chord, and the selection.
#[derive(Clone, Debug, Default)]
pub struct ViewerKeys {
    /// Cursor column, in characters.
    pub col: usize,
    /// The column `j` / `k` aim for (`usize::MAX` after `$`).
    want: Option<usize>,
    /// `v` / `V`.
    pub sel: Option<Selection>,
    count: Option<usize>,
    /// `g`, `y` or `z`, waiting for its second key.
    pending: Option<char>,
    /// The count typed before a `y` (for `3yy`).
    op_count: Option<usize>,
    /// `"x`: the register the next yank goes to (the host's to take).
    register: Option<char>,
}

fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn chars(lines: &dyn ViewLines, row: usize) -> Vec<char> {
    lines.line_text(row).chars().collect()
}

fn blank(lines: &dyn ViewLines, row: usize) -> bool {
    lines.line_text(row).trim().is_empty()
}

fn last_col(lines: &dyn ViewLines, row: usize) -> usize {
    lines.line_text(row).chars().count().saturating_sub(1)
}

fn first_non_blank(lines: &dyn ViewLines, row: usize) -> usize {
    lines
        .line_text(row)
        .chars()
        .position(|c| !c.is_whitespace())
        .unwrap_or(0)
}

/// `w` / `W` from `p`.
pub fn word_forward(lines: &dyn ViewLines, p: Pos, big: bool) -> Pos {
    let n = lines.line_count();
    let (mut r, mut c) = (p.row, p.col);
    let mut cur = chars(lines, r);
    if c < cur.len() {
        let cls = class(cur[c], big);
        if cls != 0 {
            while c < cur.len() && class(cur[c], big) == cls {
                c += 1;
            }
        }
    }
    loop {
        while c < cur.len() && class(cur[c], big) == 0 {
            c += 1;
        }
        if c < cur.len() {
            return Pos::new(r, c);
        }
        let next = lines.step_row(r, 1, false);
        if next == r || next >= n {
            return Pos::new(r, cur.len().saturating_sub(1));
        }
        r = next;
        c = 0;
        cur = chars(lines, r);
        if cur.is_empty() {
            return Pos::new(r, 0);
        }
    }
}

/// `e` / `E` from `p`.
pub fn word_end(lines: &dyn ViewLines, p: Pos, big: bool) -> Pos {
    let (mut r, mut c) = (p.row, p.col + 1);
    let mut cur = chars(lines, r);
    loop {
        while c < cur.len() && class(cur[c], big) == 0 {
            c += 1;
        }
        if c < cur.len() {
            break;
        }
        let next = lines.step_row(r, 1, false);
        if next == r {
            return Pos::new(r, cur.len().saturating_sub(1));
        }
        r = next;
        c = 0;
        cur = chars(lines, r);
    }
    let cls = class(cur[c], big);
    while c + 1 < cur.len() && class(cur[c + 1], big) == cls {
        c += 1;
    }
    Pos::new(r, c)
}

/// `b` / `B` from `p`.
pub fn word_backward(lines: &dyn ViewLines, p: Pos, big: bool) -> Pos {
    let mut r = p.row;
    let mut cur = chars(lines, r);
    let mut c = p.col.min(cur.len());
    loop {
        if c == 0 {
            let prev = lines.step_row(r, 1, true);
            if prev == r {
                return Pos::new(r, 0);
            }
            r = prev;
            cur = chars(lines, r);
            if cur.is_empty() {
                return Pos::new(r, 0);
            }
            c = cur.len();
        }
        c -= 1;
        if class(cur[c], big) != 0 {
            break;
        }
    }
    let cls = class(cur[c], big);
    while c > 0 && class(cur[c - 1], big) == cls {
        c -= 1;
    }
    Pos::new(r, c)
}

/// `}` (or `{` when `up`): the next blank line past this paragraph.
pub fn paragraph(lines: &dyn ViewLines, row: usize, up: bool) -> usize {
    let mut r = row;
    let step = |r: usize| lines.step_row(r, 1, up);
    // Leave the blank lines we're on, then the paragraph.
    loop {
        let n = step(r);
        if n == r {
            return r;
        }
        r = n;
        if !blank(lines, r) {
            break;
        }
    }
    loop {
        let n = step(r);
        if n == r {
            return r;
        }
        r = n;
        if blank(lines, r) {
            return r;
        }
    }
}

/// `%`: the bracket matching the first one at or after `p` on its line.
pub fn match_bracket(lines: &dyn ViewLines, p: Pos) -> Option<Pos> {
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
    if let Some(q) = lines.bracket_hint(p) {
        return Some(q);
    }
    let cur = chars(lines, p.row);
    let (at, ch) = cur
        .iter()
        .enumerate()
        .skip(p.col)
        .find(|(_, c)| PAIRS.iter().any(|(o, e)| o == *c || e == *c))
        .map(|(i, c)| (i, *c))?;
    let (open, close, fwd) = PAIRS.iter().find_map(|&(o, e)| {
        if o == ch {
            Some((o, e, true))
        } else if e == ch {
            Some((o, e, false))
        } else {
            None
        }
    })?;
    let n = lines.line_count();
    let mut depth = 0usize;
    let (mut r, mut c) = (p.row, at);
    let mut line = cur;
    loop {
        let x = line.get(c).copied();
        if x == Some(open) {
            if fwd {
                depth += 1;
            } else {
                depth -= 1;
                if depth == 0 {
                    return Some(Pos::new(r, c));
                }
            }
        } else if x == Some(close) {
            if fwd {
                depth -= 1;
                if depth == 0 {
                    return Some(Pos::new(r, c));
                }
            } else {
                depth += 1;
            }
        }
        // Step one character, raw rows (a match may sit in a fold).
        if fwd {
            c += 1;
            while c >= line.len() {
                r += 1;
                if r >= n {
                    return None;
                }
                line = chars(lines, r);
                c = 0;
                if !line.is_empty() {
                    break;
                }
            }
        } else {
            while c == 0 {
                if r == 0 {
                    return None;
                }
                r -= 1;
                line = chars(lines, r);
                c = line.len();
            }
            c -= 1;
        }
    }
}

/// The text from `a` to `b` (inclusive, either order) as `kind` selects
/// it, and how many lines that is.
pub fn span_text(lines: &dyn ViewLines, a: Pos, b: Pos, kind: SelKind) -> (String, usize) {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let mut out = String::new();
    match kind {
        SelKind::Line => {
            let end = lines.block_end(hi.row).max(hi.row);
            for r in lo.row..=end {
                if r > lo.row {
                    out.push('\n');
                }
                out.push_str(&lines.line_text(r));
            }
            (out, end - lo.row + 1)
        }
        SelKind::Char => {
            for r in lo.row..=hi.row {
                let line = lines.line_text(r);
                let from = if r == lo.row { lo.col } else { 0 };
                let take = if r == hi.row {
                    hi.col.saturating_add(1).saturating_sub(from)
                } else {
                    usize::MAX
                };
                if r > lo.row {
                    out.push('\n');
                }
                out.extend(line.chars().skip(from).take(take));
            }
            (out, hi.row - lo.row + 1)
        }
    }
}

/// A motion's target, and whether `y` + it copies whole lines.
enum Target {
    To(Pos, bool),
    /// `y` + it copies through the target (`e`, `$`, `%`).
    Inclusive(Pos),
    None,
}

impl ViewerKeys {
    /// The chord prefix waiting for its second key (`g`, `y`, `z`).
    pub fn pending(&self) -> Option<char> {
        self.pending
    }

    /// Something is half typed (a count or a chord).
    pub fn is_pending(&self) -> bool {
        self.pending.is_some() || self.count.is_some()
    }

    /// Drop the pending count / chord (the selection stays).
    pub fn clear_pending(&mut self) {
        self.pending = None;
        self.count = None;
        self.op_count = None;
    }

    /// The register a `"x` prefix named for the yank just answered.
    pub fn take_register(&mut self) -> Option<char> {
        self.register.take()
    }

    /// A fresh document: column 0, nothing selected or pending.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The selection, ordered, with its kind.
    pub fn range(&self, row: usize) -> Option<(Pos, Pos, SelKind)> {
        let s = self.sel?;
        let cur = Pos::new(row, self.col);
        let (lo, hi) = if s.anchor <= cur {
            (s.anchor, cur)
        } else {
            (cur, s.anchor)
        };
        Some((lo, hi, s.kind))
    }

    /// The selected rows, ordered (either kind).
    pub fn row_range(&self, row: usize) -> Option<(usize, usize)> {
        self.range(row).map(|(a, b, _)| (a.row, b.row))
    }

    /// Put the cursor at `col` of `row` (a search hit), clamped.
    pub fn set_col(&mut self, lines: &dyn ViewLines, row: usize, col: usize) {
        self.col = col.min(last_col(lines, row));
        self.want = None;
    }

    /// Keep the column inside `row` (after the host moved the row).
    pub fn clamp(&mut self, lines: &dyn ViewLines, row: usize) {
        let want = self.want.unwrap_or(self.col);
        self.col = want.min(last_col(lines, row));
    }

    fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1).max(1)
    }

    #[allow(clippy::too_many_arguments)]
    fn motion(
        &mut self,
        code: KeyCode,
        c: Option<char>,
        row: usize,
        lines: &dyn ViewLines,
        page: usize,
        count: usize,
        explicit: bool,
    ) -> Target {
        let p = Pos::new(row, self.col);
        let last = lines.line_count().saturating_sub(1);
        let rep = |f: &dyn Fn(Pos) -> Pos| {
            let mut q = p;
            for _ in 0..count {
                let n = f(q);
                if n == q {
                    break;
                }
                q = n;
            }
            q
        };
        match (code, c) {
            (KeyCode::Left, _) | (_, Some('h')) => {
                Target::To(Pos::new(row, self.col.saturating_sub(count)), false)
            }
            (KeyCode::Right, _) | (_, Some('l')) => Target::To(
                Pos::new(row, (self.col + count).min(last_col(lines, row))),
                false,
            ),
            (KeyCode::Down, _) | (_, Some('j')) => {
                Target::To(Pos::new(lines.step_row(row, count, false), self.col), true)
            }
            (KeyCode::Up, _) | (_, Some('k')) => {
                Target::To(Pos::new(lines.step_row(row, count, true), self.col), true)
            }
            (KeyCode::PageDown, _) => Target::To(
                Pos::new(lines.step_row(row, page.max(1) * count, false), self.col),
                true,
            ),
            (KeyCode::PageUp, _) => Target::To(
                Pos::new(lines.step_row(row, page.max(1) * count, true), self.col),
                true,
            ),
            (_, Some(w @ ('w' | 'W'))) => {
                Target::To(rep(&|q| word_forward(lines, q, w == 'W')), false)
            }
            (_, Some(w @ ('b' | 'B'))) => {
                Target::To(rep(&|q| word_backward(lines, q, w == 'B')), false)
            }
            (_, Some(w @ ('e' | 'E'))) => Target::Inclusive(rep(&|q| word_end(lines, q, w == 'E'))),
            (KeyCode::Home, _) | (_, Some('0')) => Target::To(Pos::new(row, 0), false),
            (_, Some('^')) => Target::To(Pos::new(row, first_non_blank(lines, row)), false),
            (KeyCode::End, _) | (_, Some('$')) => {
                let r = lines.step_row(row, count - 1, false);
                Target::Inclusive(Pos::new(r, usize::MAX))
            }
            (_, Some('G')) => {
                let r = if explicit {
                    lines.snap_row((count - 1).min(last))
                } else {
                    lines.snap_row(last)
                };
                Target::To(Pos::new(r, first_non_blank(lines, r)), true)
            }
            (_, Some('}')) => {
                let mut r = row;
                for _ in 0..count {
                    r = paragraph(lines, r, false);
                }
                Target::To(Pos::new(r, 0), true)
            }
            (_, Some('{')) => {
                let mut r = row;
                for _ in 0..count {
                    r = paragraph(lines, r, true);
                }
                Target::To(Pos::new(r, 0), true)
            }
            (_, Some('%')) => match match_bracket(lines, p) {
                Some(q) => Target::Inclusive(Pos::new(lines.snap_row(q.row), q.col)),
                None => Target::To(p, false),
            },
            _ => Target::None,
        }
    }

    fn goto(&mut self, to: Pos, lines: &dyn ViewLines, row: &mut usize, vertical: bool) {
        *row = to.row;
        if vertical && to.col == self.col {
            // `j` / `k`: aim for the remembered column.
            let want = self.want.unwrap_or(self.col);
            self.want = Some(want);
            self.col = if want == usize::MAX {
                last_col(lines, *row)
            } else {
                want.min(last_col(lines, *row))
            };
        } else {
            self.want = (to.col == usize::MAX).then_some(usize::MAX);
            self.col = to.col.min(last_col(lines, *row));
        }
    }

    /// One key. `row` is the host's cursor row (moved in place); `page`
    /// is the window height for `PgUp` / `PgDn`.
    pub fn key(
        &mut self,
        key: &KeyEvent,
        row: &mut usize,
        lines: &dyn ViewLines,
        page: usize,
    ) -> ViewerAct {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.clear_pending();
            return ViewerAct::Pass;
        }
        let code = key.code;
        let c = match code {
            KeyCode::Char(c) => Some(c),
            _ => None,
        };
        // A count: `0` only continues one.
        if let Some(d @ '0'..='9') = c
            && (d != '0' || self.count.is_some())
            && self.pending != Some('z')
        {
            let n = self.count.unwrap_or(0) * 10 + (d as usize - '0' as usize);
            self.count = Some(n.min(MAX_COUNT));
            return ViewerAct::Moved;
        }
        if code == KeyCode::Esc {
            let had = self.sel.take().is_some() || self.is_pending();
            self.clear_pending();
            self.register = None;
            return if had {
                ViewerAct::Moved
            } else {
                ViewerAct::Pass
            };
        }
        match self.pending.take() {
            Some('"') => {
                self.register = c.filter(|&r| crate::registers::is_register(r));
                return ViewerAct::Moved;
            }
            Some('z') => {
                self.count = None;
                return match c {
                    Some(c) => ViewerAct::Chord('z', c),
                    None => ViewerAct::Moved,
                };
            }
            Some('g') => {
                if c == Some('g') {
                    let explicit = self.count.is_some();
                    let n = self.take_count();
                    let last = lines.line_count().saturating_sub(1);
                    let r = if explicit {
                        lines.snap_row((n - 1).min(last))
                    } else {
                        lines.snap_row(0)
                    };
                    if self.op_count.is_some() {
                        // `ygg`.
                        self.op_count = None;
                        return self.yank_lines(lines, *row, r);
                    }
                    let to = Pos::new(r, first_non_blank(lines, r));
                    self.goto(to, lines, row, false);
                    return ViewerAct::Moved;
                }
                self.count = None;
                self.op_count = None;
                return match c {
                    Some(c) => ViewerAct::Chord('g', c),
                    None => ViewerAct::Moved,
                };
            }
            Some('y') => {
                let op = self.op_count.take().unwrap_or(1);
                let explicit = self.count.is_some();
                let n = op * self.take_count();
                if c == Some('y') {
                    let end = lines.step_row(*row, n - 1, false);
                    return self.yank_lines(lines, *row, end);
                }
                if c == Some('g') {
                    self.pending = Some('g');
                    self.op_count = Some(1);
                    return ViewerAct::Moved;
                }
                return match self.motion(code, c, *row, lines, page, n, explicit) {
                    Target::To(to, true) => self.yank_lines(lines, *row, to.row),
                    Target::To(to, false) => {
                        let here = Pos::new(*row, self.col);
                        if to == here {
                            return ViewerAct::Moved;
                        }
                        // Exclusive: up to the character before the far end;
                        // a forward motion onto a later line stops at this
                        // line's end (`yw` on the last word).
                        let (a, b) = if to < here {
                            match here.col.checked_sub(1) {
                                Some(c) => (to, Pos::new(here.row, c)),
                                None => (to, Pos::new(to.row, usize::MAX)),
                            }
                        } else if to.row > here.row || to.col == 0 {
                            (here, Pos::new(here.row, usize::MAX))
                        } else {
                            (here, Pos::new(to.row, to.col - 1))
                        };
                        self.yank_span(lines, a, b, SelKind::Char)
                    }
                    Target::Inclusive(to) => {
                        let here = Pos::new(*row, self.col);
                        self.yank_span(lines, here, to, SelKind::Char)
                    }
                    Target::None => match c {
                        Some(c) => ViewerAct::Chord('y', c),
                        None => ViewerAct::Moved,
                    },
                };
            }
            _ => {}
        }
        let explicit = self.count.is_some();
        let count = self.count.unwrap_or(1).max(1);
        let vertical = matches!(
            (code, c),
            (
                KeyCode::Down | KeyCode::Up | KeyCode::PageDown | KeyCode::PageUp,
                _
            ) | (_, Some('j' | 'k'))
        );
        match self.motion(code, c, *row, lines, page, count, explicit) {
            Target::To(to, _) => {
                self.count = None;
                self.goto(to, lines, row, vertical);
                return ViewerAct::Moved;
            }
            Target::Inclusive(to) => {
                self.count = None;
                self.goto(to, lines, row, false);
                return ViewerAct::Moved;
            }
            Target::None => {}
        }
        let act = match c {
            Some('g') => {
                self.pending = Some('g');
                return ViewerAct::Moved;
            }
            Some('z') => {
                self.pending = Some('z');
                return ViewerAct::Moved;
            }
            Some('"') => {
                self.pending = Some('"');
                return ViewerAct::Moved;
            }
            Some(k @ ('v' | 'V')) => {
                let kind = if k == 'v' {
                    SelKind::Char
                } else {
                    SelKind::Line
                };
                self.sel = match self.sel {
                    Some(s) if s.kind == kind => None,
                    Some(s) => Some(Selection { kind, ..s }),
                    None => Some(Selection {
                        anchor: Pos::new(*row, self.col),
                        kind,
                    }),
                };
                ViewerAct::Moved
            }
            Some('y') => {
                if let Some((a, b, kind)) = self.range(*row) {
                    self.sel = None;
                    // The cursor goes to the start, as in vim.
                    *row = a.row;
                    self.col = if kind == SelKind::Line {
                        self.col
                    } else {
                        a.col
                    };
                    self.clamp(lines, *row);
                    self.count = None;
                    return self.yank_span(lines, a, b, kind);
                }
                self.op_count = self.count.take();
                self.pending = Some('y');
                return ViewerAct::Moved;
            }
            Some('Y') => ViewerAct::YankAll,
            Some('/') => ViewerAct::Search { back: false },
            Some('?') => ViewerAct::Search { back: true },
            Some('n') => ViewerAct::Next { back: false },
            Some('N') => ViewerAct::Next { back: true },
            _ => ViewerAct::Pass,
        };
        self.count = None;
        act
    }

    fn yank_lines(&mut self, lines: &dyn ViewLines, a: usize, b: usize) -> ViewerAct {
        let (text, n) = span_text(lines, Pos::new(a, 0), Pos::new(b, 0), SelKind::Line);
        ViewerAct::Yank { text, lines: n }
    }

    fn yank_span(&mut self, lines: &dyn ViewLines, a: Pos, b: Pos, kind: SelKind) -> ViewerAct {
        let (text, n) = span_text(lines, a, b, kind);
        ViewerAct::Yank { text, lines: n }
    }

    /// The mode word for a title / modeline: `read-only`, or the
    /// selection's kind with it.
    pub fn mode_label(&self) -> &'static str {
        match self.sel.map(|s| s.kind) {
            None => "read-only",
            Some(SelKind::Char) => "VISUAL read-only",
            Some(SelKind::Line) => "V-LINE read-only",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.split('\n').map(str::to_string).collect()
    }

    struct T {
        l: Vec<String>,
        row: usize,
        k: ViewerKeys,
    }

    impl T {
        fn new(s: &str) -> Self {
            Self {
                l: lines(s),
                row: 0,
                k: ViewerKeys::default(),
            }
        }
        fn feed(&mut self, keys: &str) -> ViewerAct {
            let mut last = ViewerAct::Pass;
            for ch in keys.chars() {
                let ev = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
                last = self.k.key(&ev, &mut self.row, &self.l, 10);
            }
            last
        }
        fn code(&mut self, c: KeyCode) -> ViewerAct {
            let ev = KeyEvent::new(c, KeyModifiers::NONE);
            self.k.key(&ev, &mut self.row, &self.l, 2)
        }
        fn at(&self) -> (usize, usize) {
            (self.row, self.k.col)
        }
    }

    #[test]
    fn word_motions_cross_lines_and_punctuation() {
        let mut t = T::new("foo.bar baz\n\n  qux(1)");
        t.feed("w");
        assert_eq!(t.at(), (0, 3));
        t.feed("w");
        assert_eq!(t.at(), (0, 4));
        t.feed("w");
        assert_eq!(t.at(), (0, 8));
        t.feed("w");
        assert_eq!(t.at(), (1, 0), "an empty line is a stop");
        t.feed("w");
        assert_eq!(t.at(), (2, 2));
        t.feed("b");
        assert_eq!(t.at(), (1, 0));
        t.feed("b");
        assert_eq!(t.at(), (0, 8));
        t.feed("0W");
        assert_eq!(t.at(), (0, 8), "W skips punctuation");
        t.feed("B");
        assert_eq!(t.at(), (0, 0));
        t.feed("e");
        assert_eq!(t.at(), (0, 2));
        t.feed("E");
        assert_eq!(t.at(), (0, 6));
        t.feed("2e");
        assert_eq!(t.at(), (2, 4), "e skips the empty line");
    }

    #[test]
    fn line_motions_counts_and_paragraphs() {
        let mut t = T::new("a\n  bb\nccc\n\nd\ne\n\nf");
        t.feed("j$");
        assert_eq!(t.at(), (1, 3));
        t.feed("^");
        assert_eq!(t.at(), (1, 2));
        t.feed("0");
        assert_eq!(t.at(), (1, 0));
        t.feed("j$k");
        assert_eq!(t.at(), (1, 3), "$ sticks to the end");
        t.feed("G");
        assert_eq!(t.at(), (7, 0));
        t.feed("gg");
        assert_eq!(t.at(), (0, 0));
        t.feed("3G");
        assert_eq!(t.row, 2);
        t.feed("5gg");
        assert_eq!(t.row, 4);
        t.feed("gg}");
        assert_eq!(t.row, 3);
        t.feed("}");
        assert_eq!(t.row, 6);
        t.feed("{");
        assert_eq!(t.row, 3);
        t.feed("gg3j");
        assert_eq!(t.row, 3);
        t.feed("10k");
        assert_eq!(t.row, 0);
        t.code(KeyCode::PageDown);
        assert_eq!(t.row, 2);
        t.code(KeyCode::PageUp);
        assert_eq!(t.row, 0);
        t.feed("l");
        assert_eq!(t.at(), (0, 0), "l stops at the end");
    }

    #[test]
    fn percent_matches_across_lines() {
        let mut t = T::new("x = {\n  [1, (2)]\n}");
        t.feed("%");
        assert_eq!(t.at(), (2, 0));
        t.feed("%");
        assert_eq!(t.at(), (0, 4));
        t.feed("j0%");
        assert_eq!(t.at(), (1, 9));
    }

    #[test]
    fn selections_yank_and_esc() {
        let mut t = T::new("one two\nthree\nfour");
        t.feed("wv");
        assert_eq!(t.k.mode_label(), "VISUAL read-only");
        assert_eq!(
            t.feed("jy"),
            ViewerAct::Yank {
                text: "two\nthree".into(),
                lines: 2
            }
        );
        assert!(t.k.sel.is_none());
        assert_eq!(t.at(), (0, 4), "y leaves the cursor at the start");
        assert_eq!(
            t.feed("Vjy"),
            ViewerAct::Yank {
                text: "one two\nthree".into(),
                lines: 2
            }
        );
        assert_eq!(
            t.feed("yy"),
            ViewerAct::Yank {
                text: "one two".into(),
                lines: 1
            }
        );
        assert_eq!(
            t.feed("2yy"),
            ViewerAct::Yank {
                text: "one two\nthree".into(),
                lines: 2
            }
        );
        assert_eq!(
            t.feed("0yw"),
            ViewerAct::Yank {
                text: "one ".into(),
                lines: 1
            }
        );
        assert_eq!(
            t.feed("y$"),
            ViewerAct::Yank {
                text: "one two".into(),
                lines: 1
            }
        );
        assert_eq!(
            t.feed("yj"),
            ViewerAct::Yank {
                text: "one two\nthree".into(),
                lines: 2
            }
        );
        assert_eq!(t.feed("Y"), ViewerAct::YankAll);
        t.feed("\"a");
        assert!(matches!(t.feed("yy"), ViewerAct::Yank { .. }));
        assert_eq!(t.k.take_register(), Some('a'));
        assert_eq!(t.k.take_register(), None);
        t.feed("V");
        assert_eq!(t.code(KeyCode::Esc), ViewerAct::Moved);
        assert!(t.k.sel.is_none());
        assert_eq!(t.code(KeyCode::Esc), ViewerAct::Pass, "nothing to drop");
        t.feed("vV");
        assert_eq!(t.k.sel.unwrap().kind, SelKind::Line, "v then V switches");
        t.feed("V");
        assert!(t.k.sel.is_none());
    }

    #[test]
    fn search_chords_and_edit_keys_go_to_the_host() {
        let mut t = T::new("abc");
        assert_eq!(t.feed("/"), ViewerAct::Search { back: false });
        assert_eq!(t.feed("?"), ViewerAct::Search { back: true });
        assert_eq!(t.feed("n"), ViewerAct::Next { back: false });
        assert_eq!(t.feed("N"), ViewerAct::Next { back: true });
        assert_eq!(t.feed("za"), ViewerAct::Chord('z', 'a'));
        assert_eq!(t.feed("zz"), ViewerAct::Chord('z', 'z'));
        assert_eq!(t.feed("gb"), ViewerAct::Chord('g', 'b'));
        assert_eq!(t.feed("yh"), ViewerAct::Moved, "yh at col 0 copies nothing");
        assert_eq!(t.feed("yc"), ViewerAct::Chord('y', 'c'));
        for &k in EDIT_KEYS {
            assert_eq!(t.feed(&k.to_string()), ViewerAct::Pass, "{k}");
        }
        assert_eq!(t.at(), (0, 0));
        let ctrl = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL);
        assert_eq!(t.k.key(&ctrl, &mut t.row, &t.l, 1), ViewerAct::Pass);
    }
}
