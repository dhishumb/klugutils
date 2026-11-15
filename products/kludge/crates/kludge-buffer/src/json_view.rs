//! A windowed, foldable, searchable read-only text view - the HTTP tab's
//! response body and the Cloud tab's detail pane. Moved here from
//! `kludge-tab-http` (tab crates can't depend on each other, and
//! `kludge-tab-api` can't hold it: the fold model is this crate's).
//!
//! [`JsonDoc`] is built once per body, off the render path: the display
//! text (JSON pretty-printed at 2 spaces, key order kept -
//! [`crate::json::pretty`]), the byte offset of every line, and the JSON
//! fold ranges. Nothing materialises the body as lines: a frame walks
//! [`DocView::rows`] - the visible rows from `top`, skipping closed folds
//! through `HiddenRows` - and `DocView::built` counts the rows made.
//!
//! [`DocView`] is the per-view state: the cursor (row + the column in
//! [`DocView::keys`]), top row, horizontal scroll, the fold state (the
//! editor's [`FoldState`], so `za` / `zM` / `zR` mean the same), the `v` /
//! `V` selection, the search, a `/` / `?` query being typed and whether
//! the view is full size (`f`). [`DocView::handle_key`] answers the shared
//! read-only vim vocabulary ([`crate::viewer`]); the host takes its own
//! extra keys first and acts on what comes back ([`DocKey`]: copy this,
//! a search ran, a chord it owns). The model and the row painter
//! ([`DocView::body_lines`]) are shared.

use std::borrow::Cow;
use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::folds::{FoldRange, FoldSource, FoldState, HiddenRows};
use crate::json;
use crate::viewer::{SelKind, ViewLines, ViewerAct, ViewerKeys};

/// A host's row colours: `(row, text) -> [(from byte, to byte, style)]`.
pub type RowSegs<'a> = &'a dyn Fn(usize, &str) -> Vec<(usize, usize, Style)>;

/// At most this many search hits are kept (the count says `10000+`).
pub const MAX_HITS: usize = 10_000;

/// A body laid out for the view.
#[derive(Clone, Debug)]
pub struct JsonDoc {
    /// What is shown: the pretty JSON, or the body as received.
    pub text: String,
    /// Byte offset of each line's start in `text`.
    pub starts: Vec<u32>,
    /// JSON object / array folds, sorted by header row.
    pub folds: Vec<FoldRange>,
    /// The body is JSON (pretty-printed, coloured, foldable).
    pub json: bool,
    /// The grammar / file extension (for saving or opening the text).
    pub ext: &'static str,
}

impl JsonDoc {
    /// Lay out `body`: pretty JSON when the content type says JSON or
    /// the body looks like it (and parses), else the text as it came.
    pub fn build(body: &str, headers: &[(String, String)]) -> Self {
        let ct = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.to_ascii_lowercase())
            .unwrap_or_default();
        let looks_json = matches!(body.trim_start().as_bytes().first(), Some(b'{' | b'['));
        if (ct.contains("json") || looks_json)
            && let Some(p) = json::pretty(body)
        {
            return Self {
                text: p.text,
                starts: p.starts,
                folds: p.folds,
                json: true,
                ext: "json",
            };
        }
        let ext = if ct.contains("json") {
            "json"
        } else if ct.contains("xml") {
            "xml"
        } else if ct.contains("html") {
            "html"
        } else if ct.contains("javascript") {
            "js"
        } else if ct.contains("yaml") {
            "yaml"
        } else {
            "txt"
        };
        Self::plain(body.to_string(), ext)
    }

    /// `text` as it is (not JSON), shown as `ext`.
    pub fn plain(text: String, ext: &'static str) -> Self {
        Self {
            starts: json::line_starts(&text),
            text,
            folds: Vec::new(),
            json: false,
            ext,
        }
    }

    /// An empty body that a stream appends to (`ext` for `o` / `s`).
    pub fn empty(ext: &'static str) -> Self {
        Self {
            text: String::new(),
            starts: vec![0],
            folds: Vec::new(),
            json: false,
            ext,
        }
    }

    /// Append streamed `text` (no re-layout). Returns how many lines it
    /// completed that start with `data:` (SSE events).
    pub fn append(&mut self, text: &str) -> usize {
        let base = self.text.len();
        self.text.push_str(text);
        let mut events = 0;
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                let start = self.starts.last().copied().unwrap_or(0) as usize;
                if self.text[start..].starts_with("data:") {
                    events += 1;
                }
                self.starts.push((base + i + 1) as u32);
            }
        }
        events
    }

    /// Keep the first `n` lines (at least one, possibly empty: a doc is
    /// never without a line); the newline before line `n` goes too, so an
    /// `append` after it starts a line as it would have. Folds past the
    /// end are dropped.
    pub fn truncate_lines(&mut self, n: usize) {
        if n >= self.starts.len() {
            return;
        }
        if n == 0 {
            self.text.clear();
            self.starts = vec![0];
        } else {
            let cut = (self.starts[n] as usize).saturating_sub(1);
            self.text.truncate(cut);
            self.starts.truncate(n);
        }
        let last = self.starts.len();
        self.folds.retain(|f| f.end < last);
    }

    /// Number of lines.
    pub fn lines(&self) -> usize {
        self.starts.len()
    }

    /// Line `i` without its `\n` / `\r\n`.
    pub fn line(&self, i: usize) -> &str {
        let Some(&s) = self.starts.get(i) else {
            return "";
        };
        let e = self
            .starts
            .get(i + 1)
            .map(|&e| e as usize - 1)
            .unwrap_or(self.text.len());
        let l = &self.text[s as usize..e.max(s as usize)];
        l.strip_suffix('\r').unwrap_or(l)
    }

    /// The line holding byte `off`.
    pub fn line_of(&self, off: usize) -> usize {
        self.starts
            .partition_point(|&s| s as usize <= off)
            .saturating_sub(1)
    }

    /// Lines `from..=to` joined with `\n`.
    pub fn span_text(&self, from: usize, to: usize) -> String {
        let to = to.min(self.lines().saturating_sub(1));
        let s = self.starts.get(from).copied().unwrap_or(0) as usize;
        let e = self
            .starts
            .get(to + 1)
            .map(|&e| e as usize - 1)
            .unwrap_or(self.text.len());
        self.text[s..e.max(s)].replace("\r\n", "\n")
    }
}

/// A `/` (or `?`) search over the whole body.
#[derive(Clone, Debug, Default)]
pub struct Search {
    pub query: String,
    /// Byte offsets of the hits in `JsonDoc::text`, ascending.
    pub hits: Vec<u32>,
    pub current: usize,
    /// `?`: `n` goes up, `N` down.
    pub back: bool,
}

/// What a key in a [`DocView`] asks its host for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocKey {
    /// Not a viewer key: the host's (or inert - an edit key).
    Pass,
    /// Taken; nothing for the host to do.
    Done,
    /// Put `text` (`lines` lines) on the clipboard.
    Copy { text: String, lines: usize },
    /// `Y`: put the whole shown text on the clipboard.
    CopyAll,
    /// A search ran (`Enter` in the prompt, `n`, `N`): `(current, total)`.
    Hits {
        query: String,
        count: Option<(usize, usize)>,
    },
    /// `n` / `N` with no search yet.
    NoSearch,
    /// A chord the view does not own (`gb`, `yh`, `yc`, ...).
    Chord(char, char),
}

/// The status line for a search: `Ok("/q: 1/3")`, or `Err("/q: no match")`.
pub fn hits_message(query: &str, count: Option<(usize, usize)>) -> Result<String, String> {
    match count {
        Some((_, 0)) | None => Err(format!("/{query}: no match")),
        Some((i, total)) => {
            let plus = if total >= MAX_HITS { "+" } else { "" };
            Ok(format!("/{query}: {i}/{total}{plus}"))
        }
    }
}

/// A [`JsonDoc`] as the viewer walks it: visible rows skip closed folds,
/// and a closed fold's header yanks its whole block.
pub struct DocLines<'a> {
    pub doc: &'a JsonDoc,
    pub hidden: &'a HiddenRows,
    pub folds: &'a FoldState,
}

impl ViewLines for DocLines<'_> {
    fn line_count(&self) -> usize {
        self.doc.lines()
    }
    fn line_text(&self, row: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.doc.line(row))
    }
    fn step_row(&self, row: usize, n: usize, up: bool) -> usize {
        self.hidden.step(row, n, up, self.doc.lines())
    }
    fn snap_row(&self, row: usize) -> usize {
        self.hidden
            .snap(row.min(self.doc.lines().saturating_sub(1)))
    }
    fn block_end(&self, row: usize) -> usize {
        match self.folds.at_header(row) {
            Some(f) if self.folds.is_closed(row) => f.end,
            _ => row,
        }
    }
    fn bracket_hint(&self, p: crate::viewer::Pos) -> Option<crate::viewer::Pos> {
        use crate::viewer::Pos;
        let line = self.doc.line(p.row);
        let (i, ch) = line
            .chars()
            .enumerate()
            .skip(p.col)
            .find(|(_, c)| matches!(c, '{' | '}' | '[' | ']'))?;
        let first = line.chars().position(|c| !c.is_whitespace())?;
        let last = line.trim_end().chars().count().checked_sub(1)?;
        match ch {
            // A fold's header ends with its opener; the closer leads its
            // last line.
            '{' | '[' if i == last => {
                let f = self.folds.at_header(p.row)?;
                let end = self.doc.line(f.end);
                let c = end.chars().position(|c| !c.is_whitespace())?;
                let close = end.chars().nth(c)?;
                let pair = (ch == '{' && close == '}') || (ch == '[' && close == ']');
                pair.then_some(Pos::new(f.end, c))
            }
            '}' | ']' if i == first => {
                let f = self.folds.innermost_containing(p.row)?;
                if f.end != p.row {
                    return None;
                }
                let head = self.doc.line(f.start);
                let c = head.trim_end().chars().count().checked_sub(1)?;
                let open = head.chars().nth(c)?;
                let pair = (ch == '}' && open == '{') || (ch == ']' && open == '[');
                pair.then_some(Pos::new(f.start, c))
            }
            _ => None,
        }
    }
}

/// What a view of one [`JsonDoc`] shows and where.
#[derive(Debug, Default)]
pub struct DocView {
    pub cursor: usize,
    pub top: usize,
    pub hscroll: usize,
    pub folds: FoldState,
    /// The rows the closed folds hide (rebuilt on every fold change).
    pub hidden: HiddenRows,
    /// The column, the `v` / `V` selection, a pending count / chord.
    pub keys: ViewerKeys,
    pub search: Option<Search>,
    /// A `/` (or `?`, `input_back`) query being typed.
    pub input: Option<String>,
    pub input_back: bool,
    /// `f`: the view takes the whole tab.
    pub full: bool,
    /// Long lines wrap onto more screen rows instead of scrolling
    /// sideways (`hscroll` stays 0, `zh` / `zl` do nothing). Off by
    /// default; the debug panel's panes turn it on.
    pub wrap: bool,
    /// With `wrap`: the screen rows of the `top` line scrolled past (a
    /// line taller than the window).
    pub wrap_skip: usize,
    /// With `wrap`: the width the last frame wrapped at.
    pub wrap_width: usize,
    /// Text rows the last frame had.
    pub height: usize,
    /// The cursor the last frame followed sideways (`zh` / `zl` scroll
    /// freely until the cursor moves).
    followed: Option<(usize, usize)>,
    /// Rows the last frame built (test hook: never more than the window).
    pub built: Cell<usize>,
}

impl DocView {
    /// A fresh view over `doc`, keeping `full` (a re-read stays full size).
    pub fn for_doc(doc: &JsonDoc, full: bool) -> Self {
        let mut folds = FoldState::default();
        folds.set_ranges(doc.folds.clone(), FoldSource::Indent);
        Self {
            folds,
            full,
            ..Self::default()
        }
    }

    fn rehide(&mut self) {
        self.hidden = self.folds.hidden_rows();
        self.cursor = self.hidden.snap(self.cursor);
        self.top = self.hidden.snap(self.top);
        if let Some(s) = self.keys.sel.as_mut() {
            s.anchor.row = self.hidden.snap(s.anchor.row);
        }
    }

    /// The doc as the viewer walks it (folds applied).
    pub fn lines<'a>(&'a self, doc: &'a JsonDoc) -> DocLines<'a> {
        DocLines {
            doc,
            hidden: &self.hidden,
            folds: &self.folds,
        }
    }

    /// The `v` / `V` selection is open.
    pub fn selecting(&self) -> bool {
        self.keys.sel.is_some()
    }

    /// Drop the selection; whether there was one.
    pub fn clear_selection(&mut self) -> bool {
        self.keys.sel.take().is_some()
    }

    /// `read-only`, or the selection's kind with it (the title's mode).
    pub fn mode_label(&self) -> &'static str {
        self.keys.mode_label()
    }

    /// One key of the read-only vocabulary ([`crate::viewer`]), the `/` /
    /// `?` prompt, the `z` chords (`za zo zc zM zR`, `zz`, `zh` / `zl`).
    /// The host takes its own keys first and acts on the answer.
    pub fn handle_key(&mut self, doc: &JsonDoc, key: &KeyEvent) -> DocKey {
        if let Some(q) = self.input.as_mut() {
            match key.code {
                KeyCode::Esc => self.input = None,
                KeyCode::Enter => {
                    let q = self.input.take().unwrap_or_default();
                    let count = self.search_dir(doc, &q, self.input_back);
                    return DocKey::Hits { query: q, count };
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    q.push(c)
                }
                _ => {}
            }
            return DocKey::Done;
        }
        let page = self.height.max(2) - 1;
        let lines = DocLines {
            doc,
            hidden: &self.hidden,
            folds: &self.folds,
        };
        let act = self.keys.key(key, &mut self.cursor, &lines, page);
        match act {
            ViewerAct::Pass => DocKey::Pass,
            ViewerAct::Moved => DocKey::Done,
            ViewerAct::Yank { text, lines } => DocKey::Copy { text, lines },
            ViewerAct::YankAll => DocKey::CopyAll,
            ViewerAct::Search { back } => {
                self.input = Some(String::new());
                self.input_back = back;
                DocKey::Done
            }
            ViewerAct::Next { back } => match self.search.as_ref().map(|s| s.query.clone()) {
                None => DocKey::NoSearch,
                Some(query) => {
                    let count = self.next_hit(doc, back);
                    DocKey::Hits { query, count }
                }
            },
            ViewerAct::Chord('z', c) => {
                match c {
                    'a' | 'o' | 'c' | 'M' | 'R' => self.fold(c),
                    'z' => self.center(doc),
                    'h' if !self.wrap => self.hscroll = self.hscroll.saturating_sub(8),
                    'l' if !self.wrap => self.hscroll += 8,
                    _ => {}
                }
                DocKey::Done
            }
            ViewerAct::Chord(p, c) => DocKey::Chord(p, c),
        }
    }

    /// `zz`: the cursor row in the middle of the window (screen rows,
    /// with `wrap`).
    pub fn center(&mut self, doc: &JsonDoc) {
        let half = self.height.max(1) / 2;
        if !self.wrap {
            self.top = self.hidden.step(self.cursor, half, true, doc.lines());
            return;
        }
        let w = self.wrap_width.max(1);
        let seg = self.cursor_seg(doc, w);
        if seg >= half {
            self.top = self.cursor;
            self.wrap_skip = seg - half;
            return;
        }
        let (mut acc, mut r) = (seg, self.cursor);
        while let Some(prev) = self.hidden.next_visible(r, true, doc.lines()) {
            let rows = wrapped_rows(doc.line(prev), w);
            if acc + rows > half {
                break;
            }
            acc += rows;
            r = prev;
        }
        self.top = r;
        self.wrap_skip = 0;
    }

    /// With `wrap` at `w`: the screen row of the cursor inside its line.
    fn cursor_seg(&self, doc: &JsonDoc, w: usize) -> usize {
        let rows = wrapped_rows(doc.line(self.cursor), w);
        (self.keys.col / w.max(1)).min(rows - 1)
    }

    /// [`DocView::scroll_to_cursor_in`] with `wrap`: the rows `top ..=
    /// cursor` fit in `h` screen rows, the cursor's line whole when it
    /// fits; a line taller than the window scrolls by `wrap_skip` so the
    /// cursor's screen row shows.
    fn scroll_wrapped(&mut self, doc: &JsonDoc, h: usize, w: usize) {
        let h = h.max(1);
        self.height = h;
        self.hscroll = 0;
        self.wrap_width = w;
        let len = doc.lines();
        self.cursor = self.cursor.min(len.saturating_sub(1));
        let seg = self.cursor_seg(doc, w);
        let cur_rows = wrapped_rows(doc.line(self.cursor), w);
        if self.cursor < self.top {
            self.top = self.cursor;
            self.wrap_skip = 0;
        }
        // Far below: every visible line takes a screen row at least.
        if self.hidden.visible_between(self.top, self.cursor + 1) > h {
            self.top = self.hidden.step(self.cursor, h - 1, true, len);
            self.wrap_skip = 0;
        }
        if cur_rows >= h {
            if self.top != self.cursor {
                self.top = self.cursor;
                self.wrap_skip = 0;
            }
            let lo = (seg + 1).saturating_sub(h);
            self.wrap_skip = self.wrap_skip.clamp(lo, seg);
            return;
        }
        if self.top == self.cursor {
            self.wrap_skip = 0;
            return;
        }
        let mut used = 0;
        let mut r = self.top;
        loop {
            used += wrapped_rows(doc.line(r), w);
            if r >= self.cursor {
                break;
            }
            match self.hidden.next_visible(r, false, len) {
                Some(n) => r = n,
                None => break,
            }
        }
        used -= self.wrap_skip.min(used);
        while used > h && self.top < self.cursor {
            let top_rows = wrapped_rows(doc.line(self.top), w);
            used -= top_rows - self.wrap_skip.min(top_rows);
            self.wrap_skip = 0;
            match self.hidden.next_visible(self.top, false, len) {
                Some(n) => self.top = n,
                None => break,
            }
        }
    }

    /// Up to `n` visible rows from `top`: `(line, rows hidden under it)`.
    pub fn rows(&self, doc: &JsonDoc, n: usize) -> Vec<(usize, usize)> {
        let len = doc.lines();
        let mut out = Vec::with_capacity(n.min(len));
        let mut r = self.top.min(len.saturating_sub(1));
        while out.len() < n && r < len {
            let hidden = if self.folds.is_closed(r) {
                self.folds.at_header(r).map_or(0, |f| f.hidden_len())
            } else {
                0
            };
            out.push((r, hidden));
            match self.hidden.next_visible(r, false, len) {
                Some(next) => r = next,
                None => break,
            }
        }
        self.built.set(out.len());
        out
    }

    /// Move the cursor `n` visible rows.
    pub fn step(&mut self, doc: &JsonDoc, n: usize, up: bool) {
        self.cursor = self.hidden.step(self.cursor, n, up, doc.lines());
        let mut keys = std::mem::take(&mut self.keys);
        keys.clamp(&self.lines(doc), self.cursor);
        self.keys = keys;
    }

    /// `G`: the last visible row.
    pub fn to_end(&mut self, doc: &JsonDoc) {
        self.cursor = self.hidden.snap(doc.lines().saturating_sub(1));
        self.keys.col = 0;
    }

    /// Keep the cursor inside an `h` x `w` window: rows as
    /// [`DocView::scroll_to_cursor`], and sideways when the cursor moved
    /// since the last frame (so `zh` / `zl` scroll freely).
    pub fn scroll_to_cursor_in(&mut self, doc: &JsonDoc, h: usize, w: usize) {
        if self.wrap && w > 0 {
            self.scroll_wrapped(doc, h, w);
            return;
        }
        self.scroll_to_cursor(doc, h);
        let at = (self.cursor, self.keys.col);
        if self.followed != Some(at) && w > 0 {
            let col = self.keys.col;
            if col < self.hscroll {
                self.hscroll = col;
            } else if col >= self.hscroll + w {
                self.hscroll = col + 1 - w;
            }
            self.followed = Some(at);
        }
    }

    /// Keep the cursor inside a `h`-row window.
    pub fn scroll_to_cursor(&mut self, doc: &JsonDoc, h: usize) {
        let h = h.max(1);
        self.height = h;
        let len = doc.lines();
        self.cursor = self.cursor.min(len.saturating_sub(1));
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.hidden.visible_between(self.top, self.cursor + 1) > h {
            self.top = self.hidden.step(self.cursor, h - 1, true, len);
        }
    }

    /// `za` / `zo` / `zc` on the cursor row, `zM`, `zR`.
    pub fn fold(&mut self, how: char) {
        let at = self.folds.at_header(self.cursor);
        let inner = at.or_else(|| self.folds.innermost_containing(self.cursor));
        match how {
            'M' => self.folds.close_all(),
            'R' => self.folds.open_all(),
            'o' => {
                if let Some(f) = inner {
                    self.folds.closed.remove(&f.start);
                }
            }
            'c' => {
                if let Some(f) = self.folds.innermost_open_containing(self.cursor) {
                    self.folds.closed.insert(f.start);
                    self.cursor = f.start;
                }
            }
            _ => {
                if let Some(f) = inner
                    && !self.folds.closed.remove(&f.start)
                {
                    self.folds.closed.insert(f.start);
                    self.cursor = f.start;
                }
            }
        }
        self.rehide();
    }

    /// Run `query` over the whole body; the cursor goes to the first hit
    /// after it. Smart case: a query with a capital is exact.
    pub fn search(&mut self, doc: &JsonDoc, query: &str) -> Option<(usize, usize)> {
        self.search_dir(doc, query, false)
    }

    /// The cursor's byte offset in `doc.text`.
    fn cursor_offset(&self, doc: &JsonDoc) -> usize {
        let base = doc.starts.get(self.cursor).copied().unwrap_or(0) as usize;
        let line = doc.line(self.cursor);
        base + line
            .char_indices()
            .nth(self.keys.col)
            .map_or(line.len(), |(i, _)| i)
    }

    /// `/` (or `?` when `back`): run `query`, the cursor to the nearest
    /// hit after (before) it, wrapping.
    pub fn search_dir(&mut self, doc: &JsonDoc, query: &str, back: bool) -> Option<(usize, usize)> {
        self.search = None;
        if query.is_empty() {
            return None;
        }
        let exact = query.chars().any(|c| c.is_uppercase());
        let hits: Vec<u32> = if exact {
            doc.text
                .match_indices(query)
                .take(MAX_HITS)
                .map(|(i, _)| i as u32)
                .collect()
        } else {
            // ASCII lowering keeps every byte offset where it was.
            let hay = doc.text.to_ascii_lowercase();
            let q = query.to_ascii_lowercase();
            hay.match_indices(&q)
                .take(MAX_HITS)
                .map(|(i, _)| i as u32)
                .collect()
        };
        let at = self.cursor_offset(doc) as u32;
        let n = hits.len().max(1);
        let current = if back {
            (hits.partition_point(|&h| h < at) + n - 1) % n
        } else {
            hits.partition_point(|&h| h <= at) % n
        };
        self.search = Some(Search {
            query: query.to_string(),
            hits,
            current,
            back,
        });
        self.jump_to_hit(doc);
        self.search_count()
    }

    /// `n` / `N` (`back`): the next hit in the search's direction, or
    /// against it.
    pub fn next_hit(&mut self, doc: &JsonDoc, back: bool) -> Option<(usize, usize)> {
        let s = self.search.as_mut()?;
        if s.hits.is_empty() {
            return self.search_count();
        }
        let n = s.hits.len();
        s.current = if back != s.back {
            (s.current + n - 1) % n
        } else {
            (s.current + 1) % n
        };
        self.jump_to_hit(doc);
        self.search_count()
    }

    fn jump_to_hit(&mut self, doc: &JsonDoc) {
        let Some(s) = &self.search else { return };
        let Some(&off) = s.hits.get(s.current) else {
            return;
        };
        let line = doc.line_of(off as usize);
        self.folds.open_containing(line);
        self.cursor = line;
        self.rehide();
        self.cursor = line;
        let base = doc.starts[line] as usize;
        self.keys.col = doc.text[base..off as usize].chars().count();
    }

    /// `(current, total)`, 1-based, while a search is set.
    pub fn search_count(&self) -> Option<(usize, usize)> {
        let s = self.search.as_ref()?;
        Some(((s.current + 1).min(s.hits.len()), s.hits.len()))
    }

    /// The lines a linewise yank copies: the selection's rows, else the
    /// cursor row (the whole block when it heads a closed fold).
    pub fn yank_range(&self) -> (usize, usize) {
        if let Some((lo, hi)) = self.keys.row_range(self.cursor) {
            let hi = match self.folds.at_header(hi) {
                Some(f) if self.folds.is_closed(hi) => f.end,
                _ => hi,
            };
            return (lo, hi);
        }
        match self.folds.at_header(self.cursor) {
            Some(f) if self.folds.is_closed(self.cursor) => (f.start, f.end),
            _ => (self.cursor, self.cursor),
        }
    }

    /// The `h` visible rows from `top`, cut to `width` columns after
    /// `hscroll`: JSON tokens coloured (or the search hits of the row),
    /// a closed fold's `... N lines`, the selection and the cursor cell
    /// (when `focused`) highlighted. `ascii` maps every character outside
    /// printable ASCII (`?`, control `.`) for hosts that keep the screen
    /// ASCII (the Cloud tab's data is the user's). Call
    /// [`DocView::scroll_to_cursor_in`] first.
    pub fn body_lines(
        &self,
        doc: &JsonDoc,
        h: usize,
        width: usize,
        focused: bool,
        ascii: bool,
    ) -> Vec<Line<'static>> {
        let json = doc.json;
        self.body_lines_with(doc, h, width, focused, ascii, &|_, text| {
            if json {
                json_segments(text)
            } else {
                vec![(0, text.len(), Style::default())]
            }
        })
    }

    /// [`DocView::body_lines`] with the host's colours: `segs(row, text)`
    /// gives a row's styled byte ranges (diff kinds, syntax, wiki links);
    /// search hits, the selection and the cursor go on top.
    pub fn body_lines_with(
        &self,
        doc: &JsonDoc,
        h: usize,
        width: usize,
        focused: bool,
        ascii: bool,
        segs_of: RowSegs<'_>,
    ) -> Vec<Line<'static>> {
        let sel = self.keys.range(self.cursor);
        let (hits, cur_hit, qlen) = match &self.search {
            Some(s) => (
                s.hits.as_slice(),
                s.hits.get(s.current).copied(),
                s.query.len(),
            ),
            None => (&[][..], None, 0),
        };
        let sel_style = Style::default().bg(Color::Blue).fg(Color::White);
        let mut lines: Vec<Line<'static>> = Vec::with_capacity(h);
        for (row, hidden) in self.rows(doc, h) {
            let text = doc.line(row);
            let base = doc.starts[row] as usize;
            let first = hits.partition_point(|&o| (o as usize) < base);
            let in_line: Vec<u32> = hits[first..]
                .iter()
                .take_while(|&&o| (o as usize) < base + text.len())
                .copied()
                .collect();
            let mut segs: Vec<(usize, usize, Style)> = if !in_line.is_empty() {
                let mut segs = Vec::new();
                let mut at = 0;
                for o in in_line {
                    let s = o as usize - base;
                    let e = (s + qlen).min(text.len());
                    if s < at || !text.is_char_boundary(s) || !text.is_char_boundary(e) {
                        continue;
                    }
                    if s > at {
                        segs.push((at, s, Style::default()));
                    }
                    let hl = if Some(o) == cur_hit {
                        Style::default().fg(Color::Black).bg(Color::LightYellow)
                    } else {
                        Style::default().fg(Color::Black).bg(Color::Yellow)
                    };
                    segs.push((s, e, hl));
                    at = e;
                }
                if at < text.len() {
                    segs.push((at, text.len(), Style::default()));
                }
                segs
            } else {
                segs_of(row, text)
            };
            let mut whole_line = false;
            if let Some((lo, hi, kind)) = sel
                && lo.row <= row
                && row <= hi.row
            {
                match kind {
                    SelKind::Line => whole_line = true,
                    SelKind::Char => {
                        let from = if row == lo.row {
                            byte_at(text, lo.col)
                        } else {
                            0
                        };
                        let to = if row == hi.row {
                            byte_at(text, hi.col.saturating_add(1))
                        } else {
                            text.len()
                        };
                        segs = overlay(segs, from, to, sel_style);
                    }
                }
            }
            let cursor_here = focused && row == self.cursor;
            let col = self.keys.col;
            if cursor_here {
                let from = byte_at(text, col);
                let to = byte_at(text, col + 1);
                segs = overlay(
                    segs,
                    from,
                    to,
                    Style::default().add_modifier(Modifier::REVERSED),
                );
            }
            if self.wrap && width > 0 {
                // One screen row per `width` characters; the window ends
                // when `h` rows are filled (a last line may show part).
                let n = wrapped_rows(text, width);
                let from = if row == self.top {
                    self.wrap_skip.min(n - 1)
                } else {
                    0
                };
                let at_end = cursor_here && byte_at(text, col) >= text.len();
                for k in from..n {
                    if lines.len() >= h {
                        break;
                    }
                    let mut spans = cut(text, &segs, k * width, width, ascii);
                    if at_end && k == n - 1 && col >= k * width && col < (k + 1) * width {
                        spans.push(Span::styled(
                            " ",
                            Style::default().add_modifier(Modifier::REVERSED),
                        ));
                    }
                    if hidden > 0 && k == n - 1 {
                        spans.push(Span::styled(
                            format!("  ... {hidden} lines"),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                    let mut line = Line::from(spans);
                    if whole_line {
                        line = line.style(sel_style);
                    }
                    lines.push(line);
                }
                if lines.len() >= h {
                    break;
                }
                continue;
            }
            let mut spans = cut(text, &segs, self.hscroll, width, ascii);
            // An empty line (or the end of one): the cursor still shows.
            if cursor_here
                && byte_at(text, col) >= text.len()
                && col >= self.hscroll
                && col < self.hscroll + width
            {
                spans.push(Span::styled(
                    " ",
                    Style::default().add_modifier(Modifier::REVERSED),
                ));
            }
            if hidden > 0 {
                spans.push(Span::styled(
                    format!("  ... {hidden} lines"),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            let mut line = Line::from(spans);
            if whole_line {
                line = line.style(sel_style);
            }
            lines.push(line);
        }
        if doc.text.is_empty() {
            lines.push(Line::styled(
                "(empty body)",
                Style::default().fg(Color::DarkGray).italic(),
            ));
        }
        lines
    }
}

/// The screen rows `line` takes wrapped at `width` characters (at least 1).
pub fn wrapped_rows(line: &str, width: usize) -> usize {
    line.chars().count().div_ceil(width.max(1)).max(1)
}

/// The byte offset of character `col` in `text` (its length past the end).
pub fn byte_at(text: &str, col: usize) -> usize {
    text.char_indices().nth(col).map_or(text.len(), |(i, _)| i)
}

/// `segs` with `patch` laid over the bytes `from..to` (segments split at
/// the edges).
pub fn overlay(
    segs: Vec<(usize, usize, Style)>,
    from: usize,
    to: usize,
    patch: Style,
) -> Vec<(usize, usize, Style)> {
    if from >= to {
        return segs;
    }
    let mut out = Vec::with_capacity(segs.len() + 2);
    for (s, e, st) in segs {
        if e <= from || s >= to {
            out.push((s, e, st));
            continue;
        }
        if s < from {
            out.push((s, from, st));
        }
        out.push((s.max(from), e.min(to), st.patch(patch)));
        if e > to {
            out.push((to, e, st));
        }
    }
    out
}

/// The spans of one JSON display line, coloured by token.
pub fn json_segments(line: &str) -> Vec<(usize, usize, Style)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        let style = match c {
            b'"' => {
                i += 1;
                while i < b.len() {
                    match b[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                i = i.min(b.len());
                let key = line[i..].trim_start().starts_with(':');
                if key {
                    Style::default().fg(Color::LightBlue)
                } else {
                    Style::default().fg(Color::LightGreen)
                }
            }
            b'-' | b'0'..=b'9' => {
                while i < b.len() && matches!(b[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    i += 1;
                }
                Style::default().fg(Color::LightYellow)
            }
            b't' | b'f' | b'n' => {
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                Style::default().fg(Color::LightMagenta)
            }
            _ => {
                i += 1;
                Style::default().fg(Color::Gray)
            }
        };
        out.push((start, i, style));
    }
    out
}

/// `line`'s segments cut to `width` display columns after skipping
/// `skip` characters. Tabs show as one space; with `ascii`, anything
/// outside printable ASCII shows as `?` (control characters `.`).
pub fn cut(
    line: &str,
    segs: &[(usize, usize, Style)],
    skip: usize,
    width: usize,
    ascii: bool,
) -> Vec<Span<'static>> {
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;
    let mut shown = 0usize;
    for &(s, e, style) in segs {
        let mut buf = String::new();
        for ch in line[s..e].chars() {
            if col < skip {
                col += 1;
                continue;
            }
            if shown >= width {
                break;
            }
            buf.push(match ch {
                '\t' => ' ',
                ' '..='~' => ch,
                c if ascii && c.is_control() => '.',
                _ if ascii => '?',
                c => c,
            });
            col += 1;
            shown += 1;
        }
        if !buf.is_empty() {
            out.push(Span::styled(buf, style));
        }
        if shown >= width {
            break;
        }
    }
    out
}

/// What a key in a [`ViewerPane`] asks its host for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneKey {
    /// Not a viewer key: the host's (or inert - an edit key).
    Pass,
    /// Taken; nothing to say.
    Done,
    /// Taken; a line for the host's status row (a yank, a search count).
    Note(String),
    /// Taken; an error for the status row (`/q: no match`).
    Error(String),
}

/// A read-only text pane with the whole viewer vocabulary: a laid-out
/// doc, its [`DocView`], the `/` / `?` prompt row and yanks into the
/// editor's [`Registers`] (unnamed = the system clipboard, `"a` a named
/// register). The DB detail, the Notes detail and the Files preview are
/// one each; the host keeps its own keys and draws the frame around it.
pub struct ViewerPane {
    pub doc: std::sync::Arc<JsonDoc>,
    pub view: DocView,
}

impl ViewerPane {
    /// A pane over `doc`, cursor at the top.
    pub fn new(doc: JsonDoc) -> Self {
        let view = DocView::for_doc(&doc, false);
        Self {
            doc: std::sync::Arc::new(doc),
            view,
        }
    }

    /// Plain text (pretty-printed when it is JSON).
    pub fn text(text: &str) -> Self {
        Self::new(JsonDoc::build(text, &[]))
    }

    /// A `/` / `?` query is being typed (the pane takes every key).
    pub fn typing(&self) -> bool {
        self.view.input.is_some()
    }

    /// A count, chord or query is half typed: the next key is the pane's.
    pub fn busy(&self) -> bool {
        self.typing() || self.view.keys.is_pending()
    }

    /// The cursor is at column 0 with nothing selected (where a host's
    /// `h` steps back out of the pane).
    pub fn at_left_edge(&self) -> bool {
        self.view.keys.col == 0 && !self.view.selecting() && !self.busy()
    }

    /// One key: the vocabulary; yanks go to `regs`.
    pub fn key(&mut self, key: &KeyEvent, regs: &crate::registers::Registers) -> PaneKey {
        let doc = self.doc.clone();
        match self.view.handle_key(&doc, key) {
            DocKey::Pass => PaneKey::Pass,
            DocKey::Done | DocKey::Chord(..) => PaneKey::Done,
            DocKey::Copy { text, lines } => {
                let reg = self.view.keys.take_register();
                regs.set(reg, text, true);
                PaneKey::Note(format!("yanked {lines} line(s)"))
            }
            DocKey::CopyAll => {
                let reg = self.view.keys.take_register();
                regs.set(reg, doc.text.clone(), true);
                PaneKey::Note(format!("yanked the whole text ({} lines)", doc.lines()))
            }
            DocKey::Hits { query, count } => match hits_message(&query, count) {
                Ok(m) => PaneKey::Note(m),
                Err(m) => PaneKey::Error(m),
            },
            DocKey::NoSearch => PaneKey::Note("no search: / first".into()),
        }
    }

    /// Draw the text into `area` (no border: the host's), the `/` prompt
    /// on the last row while typing. `segs` colours a row (`None`: JSON
    /// tokens, else plain); `ascii` maps non-ASCII to `?`.
    pub fn render(
        &mut self,
        frame: &mut ratatui::Frame,
        area: ratatui::layout::Rect,
        focused: bool,
        ascii: bool,
        segs: Option<RowSegs<'_>>,
    ) {
        use ratatui::widgets::Paragraph;
        let prompt = self.typing() as usize;
        let h = (area.height as usize).saturating_sub(prompt);
        let width = area.width as usize;
        let doc = self.doc.clone();
        self.view.scroll_to_cursor_in(&doc, h, width);
        let lines = match segs {
            Some(f) => self.view.body_lines_with(&doc, h, width, focused, ascii, f),
            None => self.view.body_lines(&doc, h, width, focused, ascii),
        };
        frame.render_widget(
            Paragraph::new(lines),
            ratatui::layout::Rect {
                height: h as u16,
                ..area
            },
        );
        let Some(q) = &self.view.input else { return };
        let row = ratatui::layout::Rect {
            y: area.y + h as u16,
            height: 1,
            ..area
        };
        let lead = if self.view.input_back { "?" } else { "/" };
        let q: String = q
            .chars()
            .map(|c| if c.is_ascii() { c } else { '?' })
            .collect();
        let col = 1 + q.chars().count();
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(lead, Style::default().fg(Color::LightMagenta)),
                Span::raw(q),
                Span::raw(" "),
                Span::styled(
                    "Enter search  Esc cancel",
                    Style::default().fg(Color::DarkGray),
                ),
            ])),
            row,
        );
        kludge_tab_api::place_cursor_at_col(frame, row, col);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn doc(src: &str) -> JsonDoc {
        JsonDoc::build(src, &[])
    }

    #[test]
    fn json_is_laid_out_folded_and_searched() {
        let d = doc(r#"{"a":{"b":1,"c":[1,2]},"z":"x"}"#);
        assert!(d.json && d.folds.len() == 3, "{:?}", d.folds);
        let mut v = DocView::for_doc(&d, false);
        assert_eq!(v.rows(&d, 100).len(), d.lines());
        v.cursor = 1;
        v.fold('a');
        // `"a": {` folded: the 6 lines under it hidden.
        let rows = v.rows(&d, 100);
        assert_eq!(rows[1], (1, 6), "{rows:?}");
        assert_eq!(v.search(&d, "c"), Some((1, 1)));
        // The hit opened the fold.
        assert_eq!(d.line(v.cursor).trim(), "\"c\": [");
        assert_eq!(v.rows(&d, 100).len(), d.lines());
        v.fold('M');
        assert_eq!(v.rows(&d, 100).len(), 1);
        assert_eq!(v.yank_range(), (0, d.lines() - 1));
    }

    #[test]
    fn plain_text_and_ascii_cut() {
        let d = doc("caf\u{e9}\tx\u{1}");
        assert!(!d.json);
        let segs = [(0, d.line(0).len(), Style::default())];
        let s: String = cut(d.line(0), &segs, 0, 80, true)
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(s, "caf? x.");
        let s: String = cut(d.line(0), &segs, 0, 80, false)
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(s, "caf\u{e9} x\u{1}");
    }

    /// `%` through the fold hint lands where the plain scan does, from
    /// every bracket of a JSON body.
    #[test]
    fn percent_hint_agrees_with_the_scan() {
        use crate::viewer::{Pos, ViewLines, match_bracket};
        let d = doc(r#"{"a":{"b":[1,{"c":[]}],"d":{}},"e":[[1],[2,3]]}"#);
        let v = DocView::for_doc(&d, false);
        let lines = v.lines(&d);
        let plain: Vec<String> = (0..d.lines()).map(|i| d.line(i).to_string()).collect();
        let mut hinted = 0;
        for row in 0..d.lines() {
            for (col, ch) in d.line(row).chars().enumerate() {
                if !"{}[]".contains(ch) {
                    continue;
                }
                let p = Pos::new(row, col);
                if lines.bracket_hint(p).is_some() {
                    hinted += 1;
                }
                assert_eq!(
                    match_bracket(&lines, p),
                    match_bracket(&plain, p),
                    "{row}:{col} {:?}",
                    d.line(row)
                );
            }
        }
        assert!(hinted >= 8, "the hint answered {hinted}");
    }
    /// The plan's viewer number, in release:
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-buffer
    /// probe_viewer_motions -- --ignored --nocapture`. Gate: one motion in
    /// a 100k-line `DocView` under 1 ms.
    #[test]
    #[ignore]
    fn probe_viewer_motions() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::time::Instant;
        let body = format!(
            "[{}]",
            (0..25_000)
                .map(|i| format!("{{\"id\":\"id-{i}\",\"n\":{i}}}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        let d = doc(&body);
        assert!(d.lines() >= 100_000, "{} lines", d.lines());
        let mut v = DocView::for_doc(&d, false);
        v.height = 50;
        let k = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let mut worst = Vec::new();
        for (name, keys) in [
            ("j", "j"),
            ("w", "w"),
            ("e", "e"),
            ("b", "b"),
            ("$", "$"),
            ("}", "}"),
            ("{", "{"),
            ("G", "G"),
            ("gg", "gg"),
            ("50000G", "50000G"),
            ("%", "%"),
            ("Vjy", "Vjy"),
            ("yy", "yy"),
        ] {
            let n = 200u32;
            let t0 = Instant::now();
            for _ in 0..n {
                for c in keys.chars() {
                    let _ = v.handle_key(&d, &k(c));
                }
                v.scroll_to_cursor_in(&d, 50, 120);
            }
            let per = t0.elapsed() / n;
            println!("motion {name:<8} {per:?}");
            worst.push((name, per));
        }
        // `%` on the outermost bracket: the far end of the whole doc.
        v.cursor = 0;
        v.keys.col = 0;
        let t0 = Instant::now();
        let _ = v.handle_key(&d, &k('%'));
        let pct_outer = t0.elapsed();
        println!("motion %(outer) {pct_outer:?} -> line {}", v.cursor + 1);
        assert!(pct_outer.as_micros() < 1000, "%: {pct_outer:?}");
        let t0 = Instant::now();
        let lines = v.body_lines(&d, 50, 120, true, true);
        println!("frame (50 rows)  {:?} ({} rows)", t0.elapsed(), lines.len());
        for (name, per) in worst {
            assert!(per.as_micros() < 1000, "{name}: {per:?}");
        }
    }

    /// The rendered rows of a frame as text.
    fn shown(v: &DocView, d: &JsonDoc, h: usize, w: usize) -> Vec<String> {
        v.body_lines(d, h, w, true, true)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.to_string()).collect())
            .collect()
    }

    /// `wrap`: a 200-column line in a 40-column pane is 5 rows; the
    /// cursor at column 150 is on the 4th; `$` / `End` keep it on
    /// screen; `G` shows a wrapped last line whole; `j` / `k` go line by
    /// line; `zh` / `zl` do nothing.
    #[test]
    fn wrap_lays_long_lines_out_on_screen_rows() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let long: String = (0..200).map(|i| (b'a' + (i % 26) as u8) as char).collect();
        let text = format!("{long}\nshort\n{long}\nlast {long}");
        let d = JsonDoc::plain(text, "log");
        let mut v = DocView::for_doc(&d, false);
        v.wrap = true;
        v.scroll_to_cursor_in(&d, 10, 40);
        let rows = shown(&v, &d, 10, 40);
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0], long[..40]);
        assert_eq!(rows[4], long[160..]);
        assert_eq!(rows[5], "short");
        // The cursor at column 150: the 4th screen row, under `REVERSED`.
        v.keys.col = 150;
        let lines = v.body_lines(&d, 10, 40, true, true);
        let rev = |l: &Line| {
            l.spans
                .iter()
                .any(|s| s.style.add_modifier.contains(Modifier::REVERSED))
        };
        assert!(rev(&lines[3]) && !rev(&lines[0]) && !rev(&lines[4]));
        let k = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        // `zl` scrolls nothing.
        v.handle_key(&d, &k('z'));
        v.handle_key(&d, &k('l'));
        v.scroll_to_cursor_in(&d, 10, 40);
        assert_eq!(v.hscroll, 0);
        // `j j`: line 2 (the second long one); its 5 rows fit after the top.
        v.handle_key(&d, &k('j'));
        v.handle_key(&d, &k('j'));
        assert_eq!(v.cursor, 2);
        v.scroll_to_cursor_in(&d, 10, 40);
        assert_eq!(v.top, 1, "rows 1..=2 are 1 + 5 screen rows");
        // `End` on the last line: its 6 rows (205 chars) show whole.
        v.handle_key(&d, &k('G'));
        v.handle_key(&d, &KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        v.scroll_to_cursor_in(&d, 10, 40);
        assert_eq!(v.cursor, 3);
        let rows = shown(&v, &d, 10, 40);
        assert_eq!(rows.last().map(String::as_str), Some(&long[195..]));
        assert!(rows.iter().any(|r| r.starts_with("last ")));
        let lines = v.body_lines(&d, 10, 40, true, true);
        assert!(rev(&lines[lines.len() - 1]), "the cursor is on screen");
        // `k`: back a line, the view scrolls up to it.
        v.handle_key(&d, &k('k'));
        v.handle_key(&d, &k('g'));
        v.handle_key(&d, &k('g'));
        v.scroll_to_cursor_in(&d, 10, 40);
        assert_eq!((v.cursor, v.top), (0, 0));
    }

    /// A line taller than the window: the rows around the cursor show.
    #[test]
    fn wrap_scrolls_inside_a_line_taller_than_the_window() {
        let long: String = (0..400).map(|i| (b'a' + (i % 26) as u8) as char).collect();
        let d = JsonDoc::plain(long.clone(), "log");
        let mut v = DocView::for_doc(&d, false);
        v.wrap = true;
        v.keys.col = 399;
        v.scroll_to_cursor_in(&d, 4, 40);
        assert_eq!(v.wrap_skip, 6);
        let rows = shown(&v, &d, 4, 40);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3], long[360..]);
        v.keys.col = 0;
        v.scroll_to_cursor_in(&d, 4, 40);
        assert_eq!(v.wrap_skip, 0);
    }

    /// `truncate_lines` keeps the first lines and their text exactly, so
    /// an append after it reads as if the dropped lines never came.
    #[test]
    fn truncate_lines_drops_the_tail() {
        let mut d = JsonDoc::plain("a\nbb\r\nccc".into(), "log");
        d.truncate_lines(2);
        assert_eq!((d.lines(), d.line(0), d.line(1)), (2, "a", "bb"));
        d.append("\nzz");
        assert_eq!(d.text, "a\nbb\r\nzz");
        assert_eq!(d.lines(), 3);
        assert_eq!(d.line(2), "zz");
        d.truncate_lines(9);
        assert_eq!(d.lines(), 3, "past the end: nothing");
        d.truncate_lines(0);
        assert_eq!((d.lines(), d.text.as_str()), (1, ""));
        d.append("x");
        assert_eq!(d.line(0), "x");
        let mut j = JsonDoc::build("{\"a\": {\"b\": 1}, \"c\": [1, 2]}", &[]);
        assert!(!j.folds.is_empty());
        j.truncate_lines(1);
        assert!(j.folds.is_empty(), "{:?}", j.folds);
    }

    /// Off (the default), the same view scrolls sideways as before.
    #[test]
    fn no_wrap_is_the_default() {
        let long: String = "x".repeat(200);
        let d = JsonDoc::plain(long, "log");
        let mut v = DocView::for_doc(&d, false);
        assert!(!v.wrap);
        v.keys.col = 150;
        v.scroll_to_cursor_in(&d, 10, 40);
        assert_eq!(v.hscroll, 111);
        assert_eq!(shown(&v, &d, 10, 40).len(), 1);
    }

    #[test]
    fn only_the_window_is_built() {
        let body = format!("[{}]", vec!["1"; 5000].join(","));
        let d = doc(&body);
        let mut v = DocView::for_doc(&d, false);
        v.scroll_to_cursor(&d, 20);
        let lines = v.body_lines(&d, 20, 40, true, true);
        assert_eq!((lines.len(), v.built.get()), (20, 20));
        v.to_end(&d);
        v.scroll_to_cursor(&d, 20);
        assert_eq!(v.top, d.lines() - 20);
    }
}
