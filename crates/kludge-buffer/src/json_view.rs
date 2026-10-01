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
//! [`DocView`] is the per-view state: the cursor, top row, horizontal
//! scroll, the fold state (the editor's [`FoldState`], so `za` / `zM` /
//! `zR` mean the same), the `V` anchor, the search, a `/` query being
//! typed and whether the view is full size (`f`). Key dispatch stays in
//! the host (each has its own extra keys); the model and the row painter
//! ([`DocView::body_lines`]) are shared.

use std::cell::Cell;

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::folds::{FoldRange, FoldSource, FoldState, HiddenRows};
use crate::json;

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

/// A `/` search over the whole body.
#[derive(Clone, Debug, Default)]
pub struct Search {
    pub query: String,
    /// Byte offsets of the hits in `JsonDoc::text`, ascending.
    pub hits: Vec<u32>,
    pub current: usize,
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
    pub anchor: Option<usize>,
    pub search: Option<Search>,
    /// A `/` query being typed.
    pub input: Option<String>,
    /// `f`: the view takes the whole tab.
    pub full: bool,
    /// A chord's first key (`z` folds, `y` ...) waiting for its second.
    pub pending: Option<char>,
    /// Text rows the last frame had.
    pub height: usize,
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
        if let Some(a) = self.anchor {
            self.anchor = Some(self.hidden.snap(a));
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
    }

    /// `G`: the last visible row.
    pub fn to_end(&mut self, doc: &JsonDoc) {
        self.cursor = self.hidden.snap(doc.lines().saturating_sub(1));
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
    /// at or after it. Smart case: a query with a capital is exact.
    pub fn search(&mut self, doc: &JsonDoc, query: &str) -> Option<(usize, usize)> {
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
    pub fn next_hit(&mut self, doc: &JsonDoc, back: bool) -> Option<(usize, usize)> {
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
    }

    /// `(current, total)`, 1-based, while a search is set.
    pub fn search_count(&self) -> Option<(usize, usize)> {
        let s = self.search.as_ref()?;
        Some(((s.current + 1).min(s.hits.len()), s.hits.len()))
    }

    /// The lines `y` copies: the `V` range, else the cursor row (the whole
    /// block when it heads a closed fold).
    pub fn yank_range(&self) -> (usize, usize) {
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

    /// The `h` visible rows from `top`, cut to `width` columns after
    /// `hscroll`: JSON tokens coloured (or the search hits of the row),
    /// a closed fold's `... N lines`, the `V` range and the cursor row
    /// (when `focused`) highlighted. `ascii` maps every character outside
    /// printable ASCII (`?`, control `.`) for hosts that keep the screen
    /// ASCII (the Cloud tab's data is the user's). Call
    /// [`DocView::scroll_to_cursor`] first.
    pub fn body_lines(
        &self,
        doc: &JsonDoc,
        h: usize,
        width: usize,
        focused: bool,
        ascii: bool,
    ) -> Vec<Line<'static>> {
        let sel = self
            .anchor
            .map(|a| (a.min(self.cursor), a.max(self.cursor)));
        let (hits, cur_hit, qlen) = match &self.search {
            Some(s) => (
                s.hits.as_slice(),
                s.hits.get(s.current).copied(),
                s.query.len(),
            ),
            None => (&[][..], None, 0),
        };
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
            let mut spans = cut(text, &segs, self.hscroll, width, ascii);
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
            } else if row == self.cursor && focused {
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
        lines
    }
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
