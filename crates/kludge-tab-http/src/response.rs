//! The response view: a windowed, foldable, searchable body.
//!
//! `RespDoc` is built once per response, on the send worker (never on
//! the render path): the display text (JSON pretty-printed at 2 spaces,
//! key order kept - `json::pretty`), the byte offset of every line, and
//! the JSON fold ranges. Nothing materialises the body as lines: a frame
//! walks `rows(top, n)` - the visible rows from `top`, skipping closed
//! folds through `HiddenRows` - the way the Git review view's
//! `Document::rows` does, and `RespView::built` counts the rows made.
//!
//! `RespView` is per request tab (it rides in the slot next to the
//! response): the cursor, top row, horizontal scroll, the fold state (the
//! editor's `kludge_buffer::folds::FoldState`, so `za` / `zM` / `zR` mean
//! the same), the `V` anchor, the search and whether the view is full
//! size (`f`).

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::folds::{FoldSource, FoldState, HiddenRows};
use kludge_tab_api::{Form, FormOutcome, TabAction};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::{HttpTab, Pane, RESPONSE_TABS, ResponseState, StatusKind, json, pane_colors};

/// At most this many search hits are kept (the count says `10000+`).
const MAX_HITS: usize = 10_000;

/// A response body laid out for the view.
#[derive(Clone)]
pub(crate) struct RespDoc {
    /// What is shown: the pretty JSON, or the body as received.
    pub text: String,
    /// Byte offset of each line's start in `text`.
    pub starts: Vec<u32>,
    /// JSON object / array folds, sorted by header row.
    pub folds: Vec<kludge_buffer::folds::FoldRange>,
    /// The body is JSON (pretty-printed, coloured, foldable).
    pub json: bool,
    /// The grammar / file extension for `o` and `s`.
    pub ext: &'static str,
}

impl RespDoc {
    /// Lay out `body`: pretty JSON when the content type says JSON or
    /// the body looks like it (and parses), else the text as it came.
    pub(crate) fn build(body: &str, headers: &[(String, String)]) -> Self {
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
        Self {
            text: body.to_string(),
            starts: json::line_starts(body),
            folds: Vec::new(),
            json: false,
            ext,
        }
    }

    /// An empty body that a stream appends to (`ext` for `o` / `s`).
    pub(crate) fn empty(ext: &'static str) -> Self {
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
    pub(crate) fn append(&mut self, text: &str) -> usize {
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

    /// Number of lines.
    pub(crate) fn lines(&self) -> usize {
        self.starts.len()
    }

    /// Line `i` without its `\n` / `\r\n`.
    pub(crate) fn line(&self, i: usize) -> &str {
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
    pub(crate) fn line_of(&self, off: usize) -> usize {
        self.starts
            .partition_point(|&s| s as usize <= off)
            .saturating_sub(1)
    }

    /// Lines `from..=to` joined with `\n`.
    pub(crate) fn span_text(&self, from: usize, to: usize) -> String {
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

/// A `/` search over the whole body.
#[derive(Clone, Default)]
pub(crate) struct Search {
    pub query: String,
    /// Byte offsets of the hits in `RespDoc::text`, ascending.
    pub hits: Vec<u32>,
    pub current: usize,
}

/// What a `RespView` shows and where, per request tab.
#[derive(Default)]
pub(crate) struct RespView {
    pub cursor: usize,
    pub top: usize,
    pub hscroll: usize,
    pub folds: FoldState,
    hidden: HiddenRows,
    pub anchor: Option<usize>,
    pub search: Option<Search>,
    /// A `/` query being typed.
    pub input: Option<String>,
    /// `f`: the response takes the whole tab.
    pub full: bool,
    /// `z` (folds) or `y` (`yh` = headers) waiting for its second key.
    pub pending: Option<char>,
    /// Text rows the last frame had.
    pub height: usize,
    /// Rows the last frame built (test hook: never more than the window).
    pub built: Cell<usize>,
    /// `.`: a JSON path being typed.
    pub filter_input: Option<String>,
    /// The `.` filter in force (its body replaces the response's).
    pub filter: Option<crate::resp_tools::Filter>,
    /// `D`: the diff against an example, in the body's place.
    pub diff: Option<crate::resp_tools::DiffView>,
}

impl RespView {
    /// A fresh view over `doc`, keeping `full` (a re-send stays full size).
    pub(crate) fn for_doc(doc: &RespDoc, full: bool) -> Self {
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
        if let Some(a) = self.anchor {
            self.anchor = Some(self.hidden.snap(a));
        }
    }

    /// Up to `n` visible rows from `top`: `(line, rows hidden under it)`.
    pub(crate) fn rows(&self, doc: &RespDoc, n: usize) -> Vec<(usize, usize)> {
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
    pub(crate) fn step(&mut self, doc: &RespDoc, n: usize, up: bool) {
        self.cursor = self.hidden.step(self.cursor, n, up, doc.lines());
    }

    /// Keep the cursor inside a `h`-row window.
    pub(crate) fn scroll_to_cursor(&mut self, doc: &RespDoc, h: usize) {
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
    pub(crate) fn fold(&mut self, how: char) {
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
    /// at or after it. Smart case: a query with a capital is exact.
    pub(crate) fn search(&mut self, doc: &RespDoc, query: &str) -> Option<(usize, usize)> {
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
        let from = doc.starts.get(self.cursor).copied().unwrap_or(0);
        let current = hits.partition_point(|&h| h < from) % hits.len().max(1);
        self.search = Some(Search {
            query: query.to_string(),
            hits,
            current,
        });
        self.jump_to_hit(doc);
        self.search_count()
    }

    /// `n` / `N`.
    pub(crate) fn next_hit(&mut self, doc: &RespDoc, back: bool) -> Option<(usize, usize)> {
        let s = self.search.as_mut()?;
        if s.hits.is_empty() {
            return self.search_count();
        }
        let n = s.hits.len();
        s.current = if back {
            (s.current + n - 1) % n
        } else {
            (s.current + 1) % n
        };
        self.jump_to_hit(doc);
        self.search_count()
    }

    fn jump_to_hit(&mut self, doc: &RespDoc) {
        let Some(s) = &self.search else { return };
        let Some(&off) = s.hits.get(s.current) else {
            return;
        };
        let line = doc.line_of(off as usize);
        self.folds.open_containing(line);
        self.cursor = line;
        self.rehide();
        self.cursor = line;
    }

    /// `(current, total)`, 1-based, while a search is set.
    pub(crate) fn search_count(&self) -> Option<(usize, usize)> {
        let s = self.search.as_ref()?;
        Some(((s.current + 1).min(s.hits.len()), s.hits.len()))
    }

    /// The lines `y` copies: the `V` range, else the cursor row (the whole
    /// block when it heads a closed fold).
    pub(crate) fn yank_range(&self) -> (usize, usize) {
        if let Some(a) = self.anchor {
            let (lo, hi) = (a.min(self.cursor), a.max(self.cursor));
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
}

/// The spans of one JSON display line, coloured by token.
fn json_segments(line: &str) -> Vec<(usize, usize, Style)> {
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
/// `skip` characters. Tabs show as one space.
fn cut(
    line: &str,
    segs: &[(usize, usize, Style)],
    skip: usize,
    width: usize,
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
            buf.push(if ch == '\t' { ' ' } else { ch });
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

impl HttpTab {
    /// The finished response's laid-out body, if any.
    pub(crate) fn resp_doc(&self) -> Option<Arc<RespDoc>> {
        if let Some(f) = self.resp_view.filter.as_ref().and_then(|f| f.doc.clone()) {
            return Some(f);
        }
        self.base_doc()
    }

    /// The response's own laid-out body (a stream's so far), unfiltered.
    pub(crate) fn base_doc(&self) -> Option<Arc<RespDoc>> {
        match &self.response {
            ResponseState::Done(d) => Some(d.doc.clone()),
            ResponseState::Streaming(s) => Some(s.doc.clone()),
            _ => None,
        }
    }

    /// Whether the response view is taking keys it would otherwise not
    /// see (full size - `q` closes it - or a `/` query being typed).
    pub(crate) fn resp_captures(&self) -> bool {
        self.resp_view.full
            || self.resp_view.input.is_some()
            || self.resp_view.filter_input.is_some()
            || self.resp_view.diff.is_some()
            || self.resp_form.is_some()
    }

    /// A key for the response pane (not WS). Returns whether it was used.
    pub(crate) fn resp_key(&mut self, key: KeyEvent) -> bool {
        let code = key.code;
        if self.resp_view.filter_input.is_some() {
            self.filter_input_key(key);
            return true;
        }
        // A streamed body: `Esc` stops it.
        if code == KeyCode::Esc && self.stop_stream() {
            return true;
        }
        if self.resp_view.diff.is_some() && self.diff_key(code) {
            return true;
        }
        let view = &mut self.resp_view;
        // A `/` query being typed owns every key.
        if let Some(q) = view.input.as_mut() {
            match code {
                KeyCode::Esc => view.input = None,
                KeyCode::Enter => {
                    let q = view.input.take().unwrap_or_default();
                    if let Some(doc) = self.resp_doc() {
                        let n = self.resp_view.search(&doc, &q);
                        self.note_hits(&q, n);
                    }
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => q.push(c),
                _ => {}
            }
            return true;
        }
        if let Some(p) = view.pending.take() {
            match (p, code) {
                ('z', KeyCode::Char(c @ ('a' | 'o' | 'c' | 'M' | 'R'))) => {
                    view.fold(c);
                    return true;
                }
                ('z', KeyCode::Char('h')) => {
                    view.hscroll = view.hscroll.saturating_sub(8);
                    return true;
                }
                ('z', KeyCode::Char('l')) => {
                    view.hscroll += 8;
                    return true;
                }
                ('z', _) => return true,
                ('y', KeyCode::Char('h')) => {
                    self.copy_headers();
                    return true;
                }
                ('y', KeyCode::Char('c')) => {
                    self.copy_as_curl();
                    return true;
                }
                _ => {}
            }
        }
        let view = &mut self.resp_view;
        match code {
            KeyCode::Char('f') => {
                view.full = !view.full;
                if view.full {
                    self.focused = Pane::Response;
                }
                return true;
            }
            KeyCode::Char('q') | KeyCode::Esc if view.full && view.anchor.is_none() => {
                view.full = false;
                return true;
            }
            KeyCode::Char('H') | KeyCode::BackTab => {
                self.response_tab =
                    (self.response_tab + RESPONSE_TABS.len() - 1) % RESPONSE_TABS.len();
                return true;
            }
            KeyCode::Char('L') | KeyCode::Tab => {
                self.response_tab = (self.response_tab + 1) % RESPONSE_TABS.len();
                return true;
            }
            KeyCode::Char('Y') => {
                self.copy_body();
                return true;
            }
            KeyCode::Char('D') if matches!(self.response, ResponseState::Done(_)) => {
                self.start_diff();
                return true;
            }
            KeyCode::Char('e') if matches!(self.response, ResponseState::Done(_)) => {
                self.start_save_example();
                return true;
            }
            KeyCode::Char('y')
                if view.anchor.is_none() && RESPONSE_TABS[self.response_tab] != "Body" =>
            {
                // Only `yh` means something off the Body sub-tab.
                view.pending = Some('y');
                return true;
            }
            _ => {}
        }
        if RESPONSE_TABS[self.response_tab] != "Body" {
            return false;
        }
        let Some(doc) = self.resp_doc() else {
            return false;
        };
        let view = &mut self.resp_view;
        let page = view.height.max(2) - 1;
        match code {
            KeyCode::Char('j') | KeyCode::Down => view.step(&doc, 1, false),
            KeyCode::Char('k') | KeyCode::Up => view.step(&doc, 1, true),
            KeyCode::PageDown => view.step(&doc, page, false),
            KeyCode::PageUp => view.step(&doc, page, true),
            KeyCode::Char('g') | KeyCode::Home => {
                view.cursor = 0;
                view.top = 0;
            }
            KeyCode::Char('G') | KeyCode::End => {
                view.cursor = view.hidden.snap(doc.lines().saturating_sub(1));
            }
            KeyCode::Char('z') => view.pending = Some('z'),
            // Sideways, like `zh` / `zl` (only `]` / `[` leave the pane).
            KeyCode::Char('h') | KeyCode::Left => view.hscroll = view.hscroll.saturating_sub(8),
            KeyCode::Char('l') | KeyCode::Right => view.hscroll += 8,
            KeyCode::Char('/') => view.input = Some(String::new()),
            KeyCode::Char('n') | KeyCode::Char('N') => {
                let back = code == KeyCode::Char('N');
                let q = view.search.as_ref().map(|s| s.query.clone());
                match q {
                    Some(q) => {
                        let n = self.resp_view.next_hit(&doc, back);
                        self.note_hits(&q, n);
                    }
                    None => self.set_status("no search: / first".into(), StatusKind::Info),
                }
            }
            KeyCode::Char('V') => {
                view.anchor = match view.anchor {
                    Some(_) => None,
                    None => Some(view.cursor),
                }
            }
            KeyCode::Esc => {
                if view.anchor.take().is_none() && view.search.take().is_none() {
                    self.clear_filter();
                }
            }
            KeyCode::Char('.') if doc.json => self.start_filter(),
            KeyCode::Char('x') if doc.json => self.start_extract(&doc),
            KeyCode::Char('y') => {
                let (a, b) = view.yank_range();
                let had_range = view.anchor.take().is_some();
                let text = doc.span_text(a, b);
                let n = b - a + 1;
                self.clip_set(&text, &format!("{n} line(s)"));
                if !had_range {
                    // `yh` right after copies the headers instead.
                    self.resp_view.pending = Some('y');
                }
            }
            KeyCode::Char('o') => self.open_response_scratch(&doc),
            KeyCode::Char('s') => self.start_save_response(&doc),
            _ => return false,
        }
        true
    }

    fn note_hits(&mut self, q: &str, n: Option<(usize, usize)>) {
        match n {
            Some((_, 0)) | None => self.set_status(format!("/{q}: no match"), StatusKind::Error),
            Some((i, total)) => {
                let plus = if total >= MAX_HITS { "+" } else { "" };
                self.set_status(format!("/{q}: {i}/{total}{plus}"), StatusKind::Info)
            }
        }
    }

    /// Put `text` on the clipboard and say what went there.
    pub(crate) fn clip_set(&mut self, text: &str, what: &str) {
        match self.clip.set(text) {
            Ok(()) => self.set_status(format!("yanked {what}"), StatusKind::Info),
            Err(e) => self.set_status(format!("yank {what}: {e}"), StatusKind::Error),
        }
    }

    fn copy_headers(&mut self) {
        let ResponseState::Done(d) = &self.response else {
            self.set_status("no response yet".into(), StatusKind::Info);
            return;
        };
        let text: String = d
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}\n"))
            .collect();
        let n = d.headers.len();
        self.clip_set(&text, &format!("{n} header(s)"));
    }

    fn copy_body(&mut self) {
        let Some(doc) = self.resp_doc() else {
            self.set_status("no response yet".into(), StatusKind::Info);
            return;
        };
        let size = crate::format_size(doc.text.len());
        self.clip_set(&doc.text, &format!("body ({size})"));
    }

    /// `o`: the body in the Editor tab, as a scratch buffer.
    fn open_response_scratch(&mut self, doc: &RespDoc) {
        let name = match &self.response {
            ResponseState::Done(d) => {
                let path = crate::split_url_parts(&d.url).path;
                format!("response {} {} {}", d.status, d.method, path)
            }
            _ => "response".into(),
        };
        self.pending = Some(TabAction::OpenScratch {
            name: name.trim().to_string(),
            text: doc.text.clone(),
            ext: doc.ext.to_string(),
        });
    }

    /// `s`: ask for a path (the compact form), then write off the key path.
    fn start_save_response(&mut self, doc: &RespDoc) {
        let default = format!("response.{}", doc.ext);
        self.resp_form = Some(Form::new("save response body", "save").field("path", &default));
        self.resp_form_kind = crate::resp_tools::RespFormKind::Save;
    }

    /// A key while the save form is open.
    pub(crate) fn resp_form_key(&mut self, key: KeyEvent) {
        let Some(mut form) = self.resp_form.take() else {
            return;
        };
        match form.handle_key(&key) {
            FormOutcome::Continue => self.resp_form = Some(form),
            FormOutcome::Cancel => {}
            FormOutcome::Submit => self.submit_resp_form(form),
        }
    }

    /// `s`'s form: write the body to a new file, off the key path.
    pub(crate) fn submit_save_form(&mut self, form: &Form) {
        let raw = form.value(0).trim().to_string();
        if raw.is_empty() {
            self.set_status("a path, please".into(), StatusKind::Error);
            self.resp_form = Some(form.clone());
            return;
        }
        let Some(doc) = self.resp_doc() else { return };
        let path = self.ctx.cwd().join(&raw);
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-http-save".into())
            .spawn(move || {
                let _ = tx.send(write_new(&path, &doc.text));
            });
        match started {
            Ok(_) => self.resp_io = Some(rx),
            Err(e) => self.set_status(format!("save: {e}"), StatusKind::Error),
        }
    }

    /// A finished `s` write, merged in `poll`.
    pub(crate) fn drain_resp_io(&mut self) -> bool {
        let Some(rx) = self.resp_io.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(msg)) => self.set_status(msg, StatusKind::Info),
            Ok(Err(msg)) => self.set_status(msg, StatusKind::Error),
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
        self.resp_io = None;
        true
    }

    /// The Body sub-tab: the windowed rows, the search count in the title
    /// and the `/` prompt on the last row.
    pub(crate) fn render_resp_body(&mut self, frame: &mut Frame, area: Rect, doc: &RespDoc) {
        let focused = self.focused == Pane::Response;
        let (border, _) = pane_colors(focused);
        let v = &self.resp_view;
        let mut title = format!(" L{}/{} ", v.cursor + 1, doc.lines());
        if doc.json {
            title.push_str("json ");
        }
        if let (Some(s), Some((i, n))) = (&v.search, v.search_count()) {
            title.push_str(&format!("| /{} {i}/{n} ", s.query));
        }
        if let Some(f) = &v.filter {
            title.push_str(&format!("| filter {} ", f.path));
        }
        if v.full {
            title.push_str("| full size: f/q back ");
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let prompt = self.resp_view.input.is_some() || self.resp_view.filter_input.is_some();
        let h = (inner.height as usize).saturating_sub(prompt as usize);
        self.resp_view.scroll_to_cursor(doc, h);
        let v = &self.resp_view;
        let width = inner.width as usize;
        let sel = v.anchor.map(|a| (a.min(v.cursor), a.max(v.cursor)));
        let (hits, cur_hit, qlen) = match &v.search {
            Some(s) => (
                s.hits.as_slice(),
                s.hits.get(s.current).copied(),
                s.query.len(),
            ),
            None => (&[][..], None, 0),
        };
        let mut lines: Vec<Line<'static>> = Vec::with_capacity(h);
        for (row, hidden) in v.rows(doc, h) {
            let text = doc.line(row);
            let base = doc.starts[row] as usize;
            let first = hits.partition_point(|&o| (o as usize) < base);
            let in_line: Vec<u32> = hits[first..]
                .iter()
                .take_while(|&&o| (o as usize) < base + text.len())
                .copied()
                .collect();
            let segs: Vec<(usize, usize, Style)> = if !in_line.is_empty() {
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
            } else if doc.json {
                json_segments(text)
            } else {
                vec![(0, text.len(), Style::default())]
            };
            let mut spans = cut(text, &segs, v.hscroll, width);
            if hidden > 0 {
                spans.push(Span::styled(
                    format!("  ... {hidden} lines"),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            let mut line = Line::from(spans);
            let selected = sel.is_some_and(|(a, b)| a <= row && row <= b);
            if selected {
                line = line.style(Style::default().bg(Color::Blue));
            } else if row == v.cursor && focused {
                line = line.style(Style::default().add_modifier(Modifier::REVERSED));
            }
            lines.push(line);
        }
        if doc.text.is_empty() {
            lines.push(Line::styled(
                "(empty body)",
                Style::default().fg(Color::DarkGray).italic(),
            ));
        }
        let body_area = Rect {
            height: h as u16,
            ..inner
        };
        frame.render_widget(Paragraph::new(lines), body_area);
        if let Some(q) = &v.filter_input {
            let r = Rect {
                y: inner.y + h as u16,
                height: 1,
                ..inner
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("filter ", Style::default().fg(Color::LightMagenta)),
                    Span::raw(q.clone()),
                    Span::styled("_", Style::default().fg(Color::LightMagenta)),
                    Span::styled(
                        "  Enter apply (. = all) | Esc cancel",
                        Style::default().fg(Color::DarkGray),
                    ),
                ])),
                r,
            );
        }
        if let Some(q) = &v.input {
            let r = Rect {
                y: inner.y + h as u16,
                height: 1,
                ..inner
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("/", Style::default().fg(Color::LightMagenta)),
                    Span::raw(q.clone()),
                    Span::styled("_", Style::default().fg(Color::LightMagenta)),
                    Span::styled(
                        "  Enter search | Esc cancel",
                        Style::default().fg(Color::DarkGray),
                    ),
                ])),
                r,
            );
        }
    }

    /// The save form, centred on the tab.
    pub(crate) fn render_resp_form(&self, frame: &mut Frame, area: Rect) {
        if let Some(f) = &self.resp_form {
            f.render(frame, area);
        }
    }
}

/// Write `text` to a new file at `path` (never over an existing one).
fn write_new(path: &std::path::Path, text: &str) -> Result<String, String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    Ok(format!(
        "saved {} ({})",
        path.display(),
        crate::format_size(text.len())
    ))
}

/// Plan test 7: the response view.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossterm::event::KeyCode;
    use kludge_storage::KvStore;
    use kludge_tab_api::Tab;

    use super::*;
    use crate::test_support::{MemClip, MemKv, keys, screen, tab_with_requests};

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// A JSON body of `items` objects, 8 pretty lines each.
    pub(crate) fn big_json(items: usize) -> String {
        let mut s = String::from("{\"items\":[");
        for i in 0..items {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "{{\"id\":\"id-{i}\",\"n\":{i},\"tags\":[\"a\",\"b\"]}}"
            ));
        }
        s.push_str("]}");
        s
    }

    fn json_headers() -> Vec<(String, String)> {
        vec![("content-type".into(), "application/json".into())]
    }

    fn cursor_line(t: &HttpTab) -> String {
        t.resp_doc().unwrap().line(t.resp_view.cursor).to_string()
    }

    #[test]
    fn full_size_folds_windows_searches_copies_and_opens() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv, 1);
        let clip = MemClip::default();
        t.clip = Box::new(clip.clone());
        keys(&mut t, "j\n]]");
        assert_eq!(t.focused, Pane::Response);
        t.show_response(200, json_headers(), &big_json(700));
        let doc = t.resp_doc().unwrap();
        assert!(doc.json && doc.lines() > 5000, "{} lines", doc.lines());
        assert_eq!(doc.line(0), "{");
        assert_eq!(doc.line(1), "  \"items\": [");

        // `f` fills the tab: no sidebar, no request pane.
        keys(&mut t, "f");
        assert!(t.resp_view.full && t.captures_input());
        let s = screen(&mut t, 120, 40);
        assert!(
            s.contains("full size: f/q back") && !s.contains("Collections"),
            "{s}"
        );
        // Windowed: the frame built exactly the rows it shows.
        let h = t.resp_view.height;
        assert!(h > 30 && h < 40, "{h}");
        assert_eq!(t.resp_view.built.get(), h);

        // Folds: `za` on `"items": [` hides the array.
        keys(&mut t, "jza");
        screen(&mut t, 120, 40);
        let rows = t.resp_view.rows(&doc, 100);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[1], (1, doc.lines() - 3));
        assert!(
            screen(&mut t, 120, 40)
                .contains(&format!("\"items\": [  ... {} lines", doc.lines() - 3))
        );
        keys(&mut t, "zR");
        assert_eq!(t.resp_view.rows(&doc, 100).len(), 100);
        keys(&mut t, "zM");
        assert_eq!(
            t.resp_view.rows(&doc, 100).len(),
            1,
            "the root fold closes too"
        );
        keys(&mut t, "zR");

        // `/` searches the whole body (past the window), `n` / `N` step.
        keys(&mut t, "/id-50\n");
        assert!(cursor_line(&t).contains("\"id-50\""), "{}", cursor_line(&t));
        assert_eq!(t.resp_view.search_count(), Some((1, 11)));
        keys(&mut t, "n");
        assert!(cursor_line(&t).contains("\"id-500\""));
        assert_eq!(t.resp_view.search_count(), Some((2, 11)));
        keys(&mut t, "N");
        assert!(cursor_line(&t).contains("\"id-50\""));
        let s = screen(&mut t, 120, 40);
        assert!(s.contains("/id-50 1/11"), "{s}");
        // A hit inside a closed fold opens it.
        keys(&mut t, "zM/id-600\n");
        assert!(cursor_line(&t).contains("\"id-600\""));
        assert!(
            !t.resp_view
                .folds
                .hidden_rows()
                .is_hidden(t.resp_view.cursor)
        );

        // y / Y / yh.
        keys(&mut t, "y");
        assert_eq!(*clip.0.lock().unwrap(), cursor_line(&t));
        keys(&mut t, "Y");
        assert_eq!(*clip.0.lock().unwrap(), doc.text);
        keys(&mut t, "yh");
        assert_eq!(*clip.0.lock().unwrap(), "content-type: application/json\n");
        // `V` + `j` + `y`: the lines.
        keys(&mut t, "Vjy");
        let c = t.resp_view.cursor;
        assert_eq!(
            *clip.0.lock().unwrap(),
            format!("{}\n{}", doc.line(c - 1), doc.line(c))
        );

        // `o`: a scratch buffer in the Editor.
        keys(&mut t, "o");
        match t.take_pending_action() {
            Some(TabAction::OpenScratch { name, text, ext }) => {
                assert!(name.starts_with("response 200 GET"), "{name}");
                assert_eq!((text.as_str(), ext.as_str()), (doc.text.as_str(), "json"));
            }
            _ => panic!("no OpenScratch"),
        }

        // `q` leaves full size.
        keys(&mut t, "q");
        assert!(!t.resp_view.full && !t.captures_input());
    }

    #[test]
    fn s_saves_the_body_through_the_path_form() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let dir = std::env::temp_dir().join(format!("kludge-http-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = kludge_tab_api::SessionCtx::new(dir.clone(), "sh".into());
        let mut t = HttpTab::new(kv, rt.handle().clone(), &ctx);
        keys(&mut t, "]]");
        t.show_response(200, json_headers(), r#"{"ok":true}"#);
        keys(&mut t, "s");
        assert!(t.resp_form.is_some() && t.captures_input());
        assert!(screen(&mut t, 100, 30).contains("save response body"));
        keys(&mut t, "\n");
        assert!(crate::test_support::settle(&mut t, |t| t.resp_io.is_none()));
        let saved = std::fs::read_to_string(dir.join("response.json")).unwrap();
        assert_eq!(saved, "{\n  \"ok\": true\n}");
        // Never over an existing file.
        keys(&mut t, "s\n");
        assert!(crate::test_support::settle(&mut t, |t| t.resp_io.is_none()));
        assert!(
            t.status.as_ref().is_some_and(|s| s.0.contains("exists")),
            "{:?}",
            t.status.as_ref().map(|s| &s.0)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The plan's response numbers, in release:
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-tab-http
    /// probe_two_mb_response -- --ignored --nocapture`.
    /// Gates: open full size < 50 ms, a scroll frame <= 1 ms, `/` < 30 ms.
    #[test]
    #[ignore]
    fn probe_two_mb_response() {
        use std::time::Instant;
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv, 1);
        keys(&mut t, "j\n]]");
        let mut body = big_json(1);
        let mut n = 1;
        while body.len() < 2 * 1024 * 1024 {
            n *= 2;
            body = big_json(n);
        }
        // Trim to just over 2 MB.
        while body.len() > 2 * 1024 * 1024 + 64 * 1024 {
            n = n * 97 / 100;
            body = big_json(n);
        }
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
        let mut draw = |t: &mut HttpTab| {
            term.draw(|f| t.render(f, f.area())).unwrap();
        };
        draw(&mut t);

        let t0 = Instant::now();
        let doc = RespDoc::build(&body, &json_headers());
        let build = t0.elapsed();
        let lines = doc.lines();
        drop(doc);

        // Open full size: the send result lands (layout included, which the
        // worker does), `f`, first frame.
        let t0 = Instant::now();
        t.show_response(200, json_headers(), &body);
        keys(&mut t, "f");
        draw(&mut t);
        let open = t0.elapsed();
        let t0 = Instant::now();
        keys(&mut t, "f");
        draw(&mut t);
        keys(&mut t, "f");
        draw(&mut t);
        let toggle = t0.elapsed() / 2;
        assert!(t.resp_view.built.get() <= t.resp_view.height);

        // Scroll: a key and a frame, 500 times each way; then pages.
        let frames = 500u32;
        let t0 = Instant::now();
        for _ in 0..frames {
            keys(&mut t, "j");
            draw(&mut t);
        }
        let per_j = t0.elapsed() / frames;
        let t0 = Instant::now();
        for _ in 0..frames {
            crate::test_support::press(&mut t, KeyCode::PageDown);
            draw(&mut t);
        }
        let per_page = t0.elapsed() / frames;
        keys(&mut t, "G");
        let t0 = Instant::now();
        for _ in 0..frames {
            keys(&mut t, "k");
            draw(&mut t);
        }
        let per_k_end = t0.elapsed() / frames;
        assert!(t.resp_view.built.get() <= t.resp_view.height);

        // Search the whole body: a hit near the end, and a miss.
        let q = format!("/id-{}\n", n - 3);
        let t0 = Instant::now();
        keys(&mut t, &q);
        let search_hit = t0.elapsed();
        assert!(cursor_line(&t).contains(&format!("id-{}", n - 3)));
        let t0 = Instant::now();
        keys(&mut t, "/no-such-thing\n");
        let search_miss = t0.elapsed();
        let t0 = Instant::now();
        keys(&mut t, "/Id-1\n");
        let search_exact = t0.elapsed();
        let t0 = Instant::now();
        keys(&mut t, "/tags\n");
        let search_many = t0.elapsed();
        let hits = t.resp_view.search_count().map(|c| c.1).unwrap_or(0);
        keys(&mut t, "zM");
        let t0 = Instant::now();
        keys(&mut t, "zR");
        draw(&mut t);
        let unfold_all = t0.elapsed();

        println!(
            "probe 2 MB JSON: {} bytes, {n} items, {lines} pretty lines\n\
             layout (worker)            {build:?}\n\
             open full size (lands+f+1st frame) {open:?}  [gate < 50 ms]\n\
             f toggle + frame           {toggle:?}\n\
             scroll j + frame           {per_j:?}  [gate <= 1 ms]\n\
             scroll PageDown + frame    {per_page:?}\n\
             scroll k + frame at end    {per_k_end:?}\n\
             / hit near the end         {search_hit:?}  [gate < 30 ms]\n\
             / miss                     {search_miss:?}\n\
             / exact-case               {search_exact:?}\n\
             / {hits} hits (capped)       {search_many:?}\n\
             zR + frame                 {unfold_all:?}",
            body.len()
        );
        assert!(open.as_millis() < 50, "open {open:?}");
        assert!(per_j.as_micros() <= 1000, "scroll {per_j:?}");
        assert!(search_hit.as_millis() < 30, "search {search_hit:?}");
    }

    #[test]
    fn plain_text_is_windowed_too() {
        let body: String = (0..3000).map(|i| format!("line {i}\r\n")).collect();
        let doc = RespDoc::build(&body, &[("content-type".into(), "text/plain".into())]);
        assert!(!doc.json && doc.ext == "txt");
        assert_eq!(doc.line(2999), "line 2999");
        let mut v = RespView::for_doc(&doc, false);
        v.scroll_to_cursor(&doc, 20);
        v.step(&doc, 2000, false);
        v.scroll_to_cursor(&doc, 20);
        let rows = v.rows(&doc, 20);
        assert_eq!(rows.len(), 20);
        assert_eq!(rows.last().unwrap().0, 2000);
        assert_eq!(v.built.get(), 20);
    }
}
