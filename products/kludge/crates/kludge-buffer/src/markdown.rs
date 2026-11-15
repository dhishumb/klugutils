//! Rendered markdown: a small block parser and a width-aware layout,
//! shown through the read-only vim viewer ([`ViewerPane`]) so motions,
//! `/` and `V y` work on the rendered text. Shared by the Files preview,
//! the Editor's `:preview` split and the Notes detail pane.
//!
//! No dependency beyond what the crate has: ATX and setext headings,
//! paragraphs (soft-wrapped to the width), bullet / numbered lists with
//! nesting and task boxes, block quotes, fenced code (syntect, by the
//! fence language) and indented code, tables as aligned columns,
//! horizontal rules; inline code, `**bold**`, `*italic*`, `~~strike~~`,
//! links as `text (url)`, images as `[image: alt]`, `[[wiki links]]`
//! kept as written. What the renderer adds is ASCII (`-` bullets, `[x]`
//! boxes, `---` rules, `| ` quote bars) or box drawing (table borders),
//! the glyph rule's allowed set.
//!
//! [`layout`] is pure: `(source, width) -> Rendered` (the rows' text,
//! each row's styled byte ranges, the source line each row came from,
//! the heading rows). [`MarkdownView`] is the pane: it re-lays out only
//! when the `(revision, width)` key changes, keeps the cursor on the same
//! source line across a re-layout, and caches highlighted code blocks so
//! an edit outside a fence doesn't re-run syntect over it.
//!
//! [`open_external`] shows a file in `[ui] markdown_viewer`: a terminal
//! viewer as a `TabAction::SuspendAndRun` (it runs on the user's
//! terminal, kludge comes back when it exits); the OS opener (an empty
//! viewer, or the fallback when the viewer isn't on `PATH`) detached on a
//! worker thread. Both with the session's child env.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use crossterm::event::KeyEvent;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use crate::json_view::{JsonDoc, PaneKey, RowSegs, ViewerPane};
use crate::registers::Registers;

/// A styled byte range of one rendered row.
pub type Seg = (usize, usize, Style);

/// Inline markdown parsed into styled text runs.
type Runs = Vec<(String, Style)>;

/// Code blocks bigger than this are shown unhighlighted.
const HIGHLIGHT_BLOCK_MAX: usize = 256 * 1024;
/// At most this many bytes of code are highlighted per layout.
const HIGHLIGHT_TOTAL_MAX: usize = 1024 * 1024;
/// Narrowest layout width (a tiny pane still gets readable rows).
const MIN_WIDTH: usize = 10;

/// A laid-out document.
#[derive(Clone, Debug, Default)]
pub struct Rendered {
    /// The rows joined with `\n` (what the viewer shows and yanks).
    pub text: String,
    /// Each row's styled byte ranges, covering the row.
    pub segs: Vec<Vec<Seg>>,
    /// The 0-based source line each row came from (non-decreasing).
    pub src: Vec<usize>,
    /// Rows that are headings (sorted).
    pub headings: Vec<usize>,
    /// The width it was laid out for.
    pub width: usize,
}

impl Rendered {
    /// Number of rows.
    pub fn rows(&self) -> usize {
        self.src.len()
    }

    /// Row `i`'s text.
    pub fn row_text(&self, i: usize) -> &str {
        self.text.split('\n').nth(i).unwrap_or("")
    }

    /// The first row showing source line `line` or later (the last row
    /// when the line is past the end).
    pub fn row_of_source(&self, line: usize) -> usize {
        self.src
            .partition_point(|&s| s < line)
            .min(self.rows().saturating_sub(1))
    }

    /// The source line row `row` came from.
    pub fn source_of_row(&self, row: usize) -> usize {
        self.src.get(row).or(self.src.last()).copied().unwrap_or(0)
    }

    /// The last heading row at or above `row`.
    pub fn heading_at_or_before(&self, row: usize) -> Option<usize> {
        let i = self.headings.partition_point(|&h| h <= row);
        i.checked_sub(1).map(|i| self.headings[i])
    }

    /// The rows as styled lines (no viewer: tests and simple hosts).
    pub fn lines(&self) -> Vec<Line<'static>> {
        self.text
            .split('\n')
            .zip(self.segs.iter())
            .map(|(t, segs)| {
                Line::from(
                    segs.iter()
                        .map(|&(s, e, st)| Span::styled(t[s..e].to_string(), st))
                        .collect::<Vec<_>>(),
                )
            })
            .collect()
    }
}

/// Lay `src` out for `width` columns and return the styled lines.
pub fn render(src: &str, width: usize) -> Vec<Line<'static>> {
    layout(src, width).lines()
}

/// Lay `src` out for `width` columns.
pub fn layout(src: &str, width: usize) -> Rendered {
    layout_with(src, width, &mut CodeCache::default())
}

/// [`layout`] reusing (and filling) `cache`'s highlighted code blocks.
pub fn layout_with(src: &str, width: usize, cache: &mut CodeCache) -> Rendered {
    let width = width.max(MIN_WIDTH);
    let lines: Vec<Ln<'_>> = src
        .split('\n')
        .enumerate()
        .map(|(i, t)| Ln {
            src: i,
            text: t.strip_suffix('\r').unwrap_or(t),
        })
        .collect();
    // A trailing newline is not a row.
    let lines = match lines.split_last() {
        Some((last, rest)) if last.text.is_empty() => rest,
        _ => &lines[..],
    };
    let mut cx = Cx {
        cache,
        budget: HIGHLIGHT_TOTAL_MAX,
    };
    let mut rows = Vec::with_capacity(lines.len() + lines.len() / 4);
    blocks(lines, width, &mut rows, &mut cx);
    let mut out = Rendered {
        width,
        ..Rendered::default()
    };
    out.text.reserve(src.len() + rows.len());
    let mut last_src = 0;
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            out.text.push('\n');
        }
        out.text.push_str(&r.text);
        let mut segs = r.segs;
        if segs.is_empty() || segs.last().is_some_and(|l| l.1 < r.text.len()) {
            let from = segs.last().map_or(0, |l| l.1);
            segs.push((from, r.text.len(), Style::default()));
        }
        out.segs.push(segs);
        // Keep the mapping monotonic (a quote / list row never maps back).
        last_src = last_src.max(r.src);
        out.src.push(last_src);
        if r.heading {
            out.headings.push(i);
        }
    }
    out
}

/// Highlighted code blocks keyed by `(language, code)`.
#[derive(Default)]
pub struct CodeCache {
    map: HashMap<u64, Vec<Vec<Seg>>>,
    /// Blocks highlighted (not served from the cache). Test hook.
    pub misses: usize,
}

impl CodeCache {
    fn key(lang: &str, code: &str) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        lang.hash(&mut h);
        code.hash(&mut h);
        h.finish()
    }
}

/// One source line.
#[derive(Clone, Copy)]
struct Ln<'a> {
    src: usize,
    text: &'a str,
}

/// One rendered row being built.
#[derive(Default)]
struct Row {
    text: String,
    segs: Vec<Seg>,
    src: usize,
    heading: bool,
}

impl Row {
    fn new(src: usize) -> Self {
        Self {
            src,
            ..Self::default()
        }
    }

    fn push(&mut self, s: &str, style: Style) {
        if s.is_empty() {
            return;
        }
        let from = self.text.len();
        self.text.push_str(s);
        self.extend(from, style);
    }

    fn push_char(&mut self, c: char, style: Style) {
        let from = self.text.len();
        self.text.push(c);
        self.extend(from, style);
    }

    fn extend(&mut self, from: usize, style: Style) {
        let to = self.text.len();
        match self.segs.last_mut() {
            Some(l) if l.2 == style && l.1 == from => l.1 = to,
            _ => self.segs.push((from, to, style)),
        }
    }

    /// `prefix` in front of this row (segments shifted).
    fn prefixed(mut self, prefix: &str, style: Style) -> Self {
        let n = prefix.len();
        for s in self.segs.iter_mut() {
            s.0 += n;
            s.1 += n;
        }
        if n > 0 {
            self.segs.insert(0, (0, n, style));
        }
        self.text.insert_str(0, prefix);
        self
    }
}

struct Cx<'c> {
    cache: &'c mut CodeCache,
    /// Code bytes left to highlight in this layout.
    budget: usize,
}

fn st_h(level: usize) -> Style {
    let s = Style::default().add_modifier(Modifier::BOLD);
    match level {
        1 => s.fg(Color::LightMagenta),
        2 => s.fg(Color::LightCyan),
        3 => s.fg(Color::LightYellow),
        _ => s,
    }
}
fn st_dim() -> Style {
    Style::default().fg(Color::DarkGray)
}
fn st_code() -> Style {
    Style::default().fg(Color::LightYellow)
}
fn st_link() -> Style {
    Style::default()
        .fg(Color::LightBlue)
        .add_modifier(Modifier::UNDERLINED)
}
fn st_wiki() -> Style {
    Style::default()
        .fg(Color::LightCyan)
        .add_modifier(Modifier::UNDERLINED)
}
fn st_image() -> Style {
    Style::default().fg(Color::LightMagenta)
}
fn st_marker() -> Style {
    Style::default().fg(Color::LightBlue)
}

/// Columns of leading whitespace (a tab is 4) and its byte length.
fn indent(t: &str) -> (usize, usize) {
    let mut cols = 0;
    for (i, b) in t.bytes().enumerate() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4 - cols % 4,
            _ => return (cols, i),
        }
    }
    (cols, t.len())
}

/// `t` without up to `n` columns of leading whitespace.
fn strip_cols(t: &str, n: usize) -> &str {
    let mut cols = 0;
    for (i, b) in t.bytes().enumerate() {
        if cols >= n {
            return &t[i..];
        }
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4 - cols % 4,
            _ => return &t[i..],
        }
    }
    ""
}

fn is_blank(t: &str) -> bool {
    t.trim().is_empty()
}

fn is_hr(s: &str) -> bool {
    let s = s.trim();
    let Some(c) = s.chars().next() else {
        return false;
    };
    matches!(c, '-' | '*' | '_')
        && s.chars().filter(|&x| x == c).count() >= 3
        && s.chars().all(|x| x == c || x == ' ' || x == '\t')
}

/// `(fence char, run length, info)` for a fence opener.
fn fence_open(s: &str) -> Option<(u8, usize, &str)> {
    let c = *s.as_bytes().first()?;
    if c != b'`' && c != b'~' {
        return None;
    }
    let n = s.bytes().take_while(|&b| b == c).count();
    if n < 3 {
        return None;
    }
    let info = s[n..].trim();
    if c == b'`' && info.contains('`') {
        return None;
    }
    Some((c, n, info))
}

/// `(level, text)` of an ATX heading.
fn atx(s: &str) -> Option<(usize, &str)> {
    let n = s.bytes().take_while(|&b| b == b'#').count();
    if n == 0 || n > 6 {
        return None;
    }
    let rest = &s[n..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = rest.trim();
    // A closing run of `#`s (preceded by a space) is not text.
    let trimmed = text.trim_end_matches('#');
    if trimmed.len() < text.len() && (trimmed.is_empty() || trimmed.ends_with([' ', '\t'])) {
        text = trimmed.trim_end();
    }
    Some((n, text))
}

/// A list item's marker: indent, the marker as written (`-`, `3.`), the
/// column its content starts at, and the content.
struct Marker<'a> {
    indent: usize,
    ordered: Option<&'a str>,
    content_col: usize,
    content: &'a str,
}

fn list_marker(t: &str) -> Option<Marker<'_>> {
    let (ind, ib) = indent(t);
    if ind >= 4 {
        return None;
    }
    let s = &t[ib..];
    let b = s.as_bytes();
    let (mlen, ordered) = match b.first()? {
        b'-' | b'*' | b'+' => (1, None),
        b'0'..=b'9' => {
            let d = b.iter().take_while(|c| c.is_ascii_digit()).count();
            if d > 9 || !matches!(b.get(d), Some(b'.' | b')')) {
                return None;
            }
            (d + 1, Some(&s[..d + 1]))
        }
        _ => return None,
    };
    let after = &s[mlen..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let (sp, spb) = indent(after);
    let content = &after[spb..];
    let pad = if content.is_empty() || sp > 4 { 1 } else { sp };
    let content = if sp > 4 {
        &after[1.min(after.len())..]
    } else {
        content
    };
    Some(Marker {
        indent: ind,
        ordered,
        content_col: ind + mlen + pad,
        content,
    })
}

/// Cells of a table row (outer pipes optional, `\|` kept as `|`).
fn table_cells(s: &str) -> Vec<String> {
    let s = s.trim();
    let s = s.strip_prefix('|').unwrap_or(s);
    let s = if s.ends_with('|') && !s.ends_with("\\|") {
        &s[..s.len() - 1]
    } else {
        s
    };
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut code = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '`' => {
                code = !code;
                cur.push(c);
            }
            '|' if !code => cells.push(std::mem::take(&mut cur).trim().to_string()),
            c => cur.push(c),
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

/// The alignments of a delimiter row (`|---|:--:|--:|`), if it is one.
fn table_delims(s: &str) -> Option<Vec<Align>> {
    if !s.contains('-') {
        return None;
    }
    let cells = table_cells(s);
    let mut out = Vec::with_capacity(cells.len());
    for c in cells {
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let core = c.trim_matches(':');
        if core.is_empty() || !core.bytes().all(|b| b == b'-') {
            return None;
        }
        out.push(match (left, right) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        });
    }
    Some(out)
}

/// A line that starts a block other than a paragraph (so it ends one).
fn interrupts(t: &str) -> bool {
    let (ind, ib) = indent(t);
    if ind >= 4 {
        return false;
    }
    let s = &t[ib..];
    fence_open(s).is_some()
        || atx(s).is_some()
        || is_hr(s)
        || s.starts_with('>')
        || list_marker(t).is_some_and(|m| !m.content.is_empty())
}

/// Lay out a run of lines as blocks into `out`.
fn blocks(lines: &[Ln<'_>], width: usize, out: &mut Vec<Row>, cx: &mut Cx<'_>) {
    let width = width.max(4);
    let mut i = 0;
    let mut blank: Option<usize> = None;
    let mut first = true;
    while i < lines.len() {
        let ln = lines[i];
        if is_blank(ln.text) {
            blank.get_or_insert(ln.src);
            i += 1;
            continue;
        }
        // One blank row between blocks the source separated, mapped to
        // the blank source line (so a block's own line finds the block).
        if let Some(b) = blank.take()
            && !first
        {
            out.push(Row::new(b));
        }
        first = false;
        let (ind, ib) = indent(ln.text);
        let s = &ln.text[ib..];

        // Indented code (4+ columns).
        if ind >= 4 {
            let mut j = i;
            let mut code: Vec<Ln<'_>> = Vec::new();
            while j < lines.len() && (indent(lines[j].text).0 >= 4 || is_blank(lines[j].text)) {
                code.push(Ln {
                    src: lines[j].src,
                    text: strip_cols(lines[j].text, 4),
                });
                j += 1;
            }
            while code.last().is_some_and(|l| is_blank(l.text)) {
                code.pop();
                j -= 1;
            }
            code_block(&code, "", out, cx);
            i = j;
            continue;
        }
        // Fenced code.
        if let Some((c, n, info)) = fence_open(s) {
            let lang = info.split_whitespace().next().unwrap_or("");
            let mut j = i + 1;
            let mut code: Vec<Ln<'_>> = Vec::new();
            while j < lines.len() {
                let t = lines[j].text;
                let (cind, cib) = indent(t);
                let cs = &t[cib..];
                if cind < 4
                    && cs.bytes().take_while(|&b| b == c).count() >= n
                    && cs.trim_start_matches(c as char).trim().is_empty()
                {
                    break;
                }
                code.push(Ln {
                    src: lines[j].src,
                    text: strip_cols(t, ind),
                });
                j += 1;
            }
            code_block(&code, lang, out, cx);
            i = (j + 1).min(lines.len());
            continue;
        }
        // ATX heading.
        if let Some((level, text)) = atx(s) {
            heading(level, text, ln.src, width, out);
            i += 1;
            continue;
        }
        // Horizontal rule.
        if is_hr(s) {
            let mut r = Row::new(ln.src);
            r.push(&"-".repeat(width.min(80)), st_dim());
            out.push(r);
            i += 1;
            continue;
        }
        // Block quote.
        if s.starts_with('>') {
            let mut j = i;
            let mut inner: Vec<Ln<'_>> = Vec::new();
            while j < lines.len() {
                let t = lines[j].text;
                let (qind, qib) = indent(t);
                let qs = &t[qib..];
                if qind < 4 && qs.starts_with('>') {
                    let rest = &qs[1..];
                    let rest = rest.strip_prefix(' ').unwrap_or(rest);
                    inner.push(Ln {
                        src: lines[j].src,
                        text: rest,
                    });
                } else if !is_blank(t)
                    && !interrupts(t)
                    && inner.last().is_some_and(|l| !is_blank(l.text))
                {
                    // Lazy continuation of the quoted paragraph.
                    inner.push(lines[j]);
                } else {
                    break;
                }
                j += 1;
            }
            let mut rows = Vec::new();
            blocks(&inner, width.saturating_sub(2), &mut rows, cx);
            out.extend(rows.into_iter().map(|r| r.prefixed("| ", st_dim())));
            i = j;
            continue;
        }
        // List.
        if let Some(m) = list_marker(ln.text) {
            i = list(lines, i, m.indent, width, out, cx);
            continue;
        }
        // Table: a row with a pipe over a delimiter row.
        if s.contains('|')
            && let Some(next) = lines.get(i + 1)
            && let Some(aligns) = table_delims(next.text)
            && table_cells(s).len() == aligns.len()
        {
            let mut j = i + 2;
            let mut body: Vec<(usize, Vec<String>)> = Vec::new();
            while j < lines.len() && !is_blank(lines[j].text) && lines[j].text.contains('|') {
                body.push((lines[j].src, table_cells(lines[j].text)));
                j += 1;
            }
            table(ln.src, table_cells(s), next.src, &aligns, &body, out);
            i = j;
            continue;
        }
        // Paragraph (or a setext heading).
        let mut j = i + 1;
        while j < lines.len() {
            let t = lines[j].text;
            if is_blank(t) || interrupts(t) {
                break;
            }
            let ts = t.trim();
            if !ts.is_empty() && (ts.bytes().all(|b| b == b'=') || ts.bytes().all(|b| b == b'-')) {
                break;
            }
            j += 1;
        }
        let setext = lines.get(j).and_then(|l| {
            let ts = l.text.trim();
            if ts.is_empty() || indent(l.text).0 >= 4 {
                None
            } else if ts.bytes().all(|b| b == b'=') {
                Some(1)
            } else if ts.bytes().all(|b| b == b'-') {
                Some(2)
            } else {
                None
            }
        });
        match setext {
            Some(level) => {
                let text: Vec<&str> = lines[i..j].iter().map(|l| l.text.trim()).collect();
                heading(level, &text.join(" "), ln.src, width, out);
                i = j + 1;
            }
            None => {
                paragraph(&lines[i..j], width, out);
                i = j;
            }
        }
    }
}

fn heading(level: usize, text: &str, src: usize, width: usize, out: &mut Vec<Row>) {
    let mut runs = Vec::new();
    inline(text, st_h(level), &mut runs);
    let rows = wrap(&runs, width, src);
    let longest = rows
        .iter()
        .map(|r| r.text.chars().count())
        .max()
        .unwrap_or(0);
    for mut r in rows {
        r.heading = true;
        out.push(r);
    }
    if level <= 2 {
        let mut r = Row::new(src);
        let c = if level == 1 { "=" } else { "-" };
        r.push(
            &c.repeat(longest.clamp(3, width)),
            st_h(level).remove_modifier(Modifier::BOLD),
        );
        out.push(r);
    }
}

fn paragraph(lines: &[Ln<'_>], width: usize, out: &mut Vec<Row>) {
    // Hard breaks (two trailing spaces or a backslash) split the
    // paragraph into rows of their own.
    let mut start = 0;
    for (k, l) in lines.iter().enumerate() {
        let hard = l.text.ends_with("  ") || l.text.trim_end().ends_with('\\');
        if hard || k + 1 == lines.len() {
            let part = &lines[start..=k];
            let mut joined = String::new();
            for (n, p) in part.iter().enumerate() {
                if n > 0 {
                    joined.push(' ');
                }
                let mut t = p.text.trim();
                if n + 1 == part.len() && hard {
                    t = t.strip_suffix('\\').unwrap_or(t).trim_end();
                }
                joined.push_str(t);
            }
            let mut runs = Vec::new();
            inline(&joined, Style::default(), &mut runs);
            let first = part[0].src;
            let span = part.len();
            let rows = wrap(&runs, width, first);
            let n = rows.len().max(1);
            for (ri, mut r) in rows.into_iter().enumerate() {
                // Spread the rows over the paragraph's source lines.
                r.src = first + (ri * span / n).min(span - 1);
                out.push(r);
            }
            start = k + 1;
        }
    }
}

fn code_block(code: &[Ln<'_>], lang: &str, out: &mut Vec<Row>, cx: &mut Cx<'_>) {
    let src_of = |k: usize| code.get(k).map(|l| l.src).unwrap_or(0);
    let text: String = code.iter().map(|l| l.text).collect::<Vec<_>>().join("\n");
    let syntax = (!lang.is_empty())
        .then(|| crate::syntax::syntax_set().find_syntax_by_token(lang))
        .flatten();
    let segs: Option<Vec<Vec<Seg>>> = match syntax {
        Some(syn) if text.len() <= HIGHLIGHT_BLOCK_MAX => {
            let key = CodeCache::key(lang, &text);
            if let Some(hit) = cx.cache.map.get(&key) {
                Some(hit.clone())
            } else if text.len() <= cx.budget {
                cx.budget -= text.len();
                cx.cache.misses += 1;
                let hl: Vec<Vec<Seg>> = crate::syntax::highlight_text(&text, Some(syn))
                    .into_iter()
                    .map(|runs| {
                        let mut at = 0;
                        runs.into_iter()
                            .map(|(t, st)| {
                                let r = (at, at + t.len(), st);
                                at += t.len();
                                r
                            })
                            .collect()
                    })
                    .collect();
                if cx.cache.map.len() > 256 {
                    cx.cache.map.clear();
                }
                cx.cache.map.insert(key, hl.clone());
                Some(hl)
            } else {
                None
            }
        }
        _ => None,
    };
    let plain = Style::default().fg(Color::Gray);
    for (k, l) in code.iter().enumerate() {
        let mut r = Row::new(src_of(k));
        r.push("  ", Style::default());
        let line = l.text;
        match segs.as_ref().and_then(|s| s.get(k)) {
            Some(ss) if ss.last().is_none_or(|x| x.1 <= line.len()) => {
                let mut at = 0;
                for &(s, e, st) in ss {
                    if s > at {
                        r.push(&line[at..s], plain);
                    }
                    r.push(&line[s..e], st);
                    at = e;
                }
                if at < line.len() {
                    r.push(&line[at..], plain);
                }
            }
            _ => r.push(line, plain),
        }
        out.push(r);
    }
}

/// Lay out the list starting at `lines[i]` (marker indent `base`);
/// returns the index after it.
fn list(
    lines: &[Ln<'_>],
    mut i: usize,
    base: usize,
    width: usize,
    out: &mut Vec<Row>,
    cx: &mut Cx<'_>,
) -> usize {
    let mut first_item = true;
    while i < lines.len() {
        let Some(m) = list_marker(lines[i].text) else {
            break;
        };
        if m.indent + 4 <= base || (!first_item && m.indent >= base + 4) {
            break;
        }
        let item_src = lines[i].src;
        let mut item: Vec<Ln<'_>> = vec![Ln {
            src: item_src,
            text: m.content,
        }];
        let mut j = i + 1;
        let mut end_list = false;
        let mut blank_after = false;
        while j < lines.len() {
            let t = lines[j].text;
            if is_blank(t) {
                // Continue past blanks only into indented content or a
                // sibling item.
                let next = lines[j..]
                    .iter()
                    .position(|l| !is_blank(l.text))
                    .map(|p| j + p);
                match next {
                    Some(nx) if indent(lines[nx].text).0 >= m.content_col => {
                        while j < nx {
                            item.push(Ln {
                                src: lines[j].src,
                                text: "",
                            });
                            j += 1;
                        }
                        continue;
                    }
                    Some(nx)
                        if list_marker(lines[nx].text)
                            .is_some_and(|n| n.indent < m.content_col) =>
                    {
                        blank_after = true;
                        j = nx;
                        break;
                    }
                    _ => {
                        end_list = true;
                        break;
                    }
                }
            }
            let (ti, _) = indent(t);
            if ti >= m.content_col {
                item.push(Ln {
                    src: lines[j].src,
                    text: strip_cols(t, m.content_col),
                });
            } else if list_marker(t).is_some() {
                break;
            } else if !interrupts(t) && item.last().is_some_and(|l| !is_blank(l.text)) {
                item.push(Ln {
                    src: lines[j].src,
                    text: t.trim_start(),
                });
            } else {
                end_list = true;
                break;
            }
            j += 1;
        }
        // The marker, and a task box when the content opens with one.
        let mut prefix = match m.ordered {
            Some(n) => format!("{n} "),
            None => "- ".to_string(),
        };
        let mut box_style = None;
        if let Some(first) = item.first_mut() {
            let c = first.text;
            let done = c.starts_with("[x] ") || c.starts_with("[X] ") || c == "[x]" || c == "[X]";
            let open = c.starts_with("[ ] ") || c == "[ ]";
            if done || open {
                first.text = c.get(4..).unwrap_or("");
                box_style = Some(if done {
                    Style::default().fg(Color::LightGreen)
                } else {
                    Style::default().fg(Color::Yellow)
                });
                prefix.push_str(if done { "[x] " } else { "[ ] " });
            }
        }
        let pw = prefix.chars().count();
        let mut rows = Vec::new();
        blocks(&item, width.saturating_sub(pw), &mut rows, cx);
        if rows.is_empty() {
            rows.push(Row::new(item_src));
        }
        let pad = " ".repeat(pw);
        for (k, r) in rows.into_iter().enumerate() {
            if k == 0 {
                let marker_w = prefix.len() - box_style.map_or(0, |_| 4);
                let mut r = r.prefixed(&prefix[marker_w..], box_style.unwrap_or_default());
                r = r.prefixed(&prefix[..marker_w], st_marker());
                out.push(r);
            } else if r.text.is_empty() {
                out.push(r);
            } else {
                out.push(r.prefixed(&pad, Style::default()));
            }
        }
        first_item = false;
        i = j;
        if end_list {
            break;
        }
        if blank_after {
            out.push(Row::new(lines[i].src.saturating_sub(1)));
        }
    }
    i
}

fn table(
    head_src: usize,
    head: Vec<String>,
    delim_src: usize,
    aligns: &[Align],
    body: &[(usize, Vec<String>)],
    out: &mut Vec<Row>,
) {
    let cols = aligns.len();
    let cell_runs = |cells: &[String], base: Style| -> Vec<Runs> {
        (0..cols)
            .map(|c| {
                let mut runs = Vec::new();
                inline(cells.get(c).map_or("", |s| s.as_str()), base, &mut runs);
                runs
            })
            .collect()
    };
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let head = cell_runs(&head, bold);
    let body: Vec<(usize, Vec<Runs>)> = body
        .iter()
        .map(|(s, cells)| (*s, cell_runs(cells, Style::default())))
        .collect();
    let w = |runs: &Runs| runs.iter().map(|(t, _)| str_width(t)).sum::<usize>();
    let mut widths = vec![1usize; cols];
    for row in std::iter::once(&head).chain(body.iter().map(|(_, r)| r)) {
        for (c, cell) in row.iter().enumerate() {
            widths[c] = widths[c].max(w(cell));
        }
    }
    let line = |src: usize, row: &[Runs]| {
        let mut r = Row::new(src);
        for (c, cell) in row.iter().enumerate() {
            if c > 0 {
                r.push(" \u{2502} ", st_dim());
            }
            let gap = widths[c] - w(cell);
            let (l, rt) = match aligns[c] {
                Align::Left => (0, gap),
                Align::Right => (gap, 0),
                Align::Center => (gap / 2, gap - gap / 2),
            };
            r.push(&" ".repeat(l), Style::default());
            for (t, st) in cell {
                r.push(t, *st);
            }
            if c + 1 < cols {
                r.push(&" ".repeat(rt), Style::default());
            }
        }
        r
    };
    out.push(line(head_src, &head));
    let mut sep = Row::new(delim_src);
    for (c, &cw) in widths.iter().enumerate() {
        if c > 0 {
            sep.push("\u{2500}\u{253c}\u{2500}", st_dim());
        }
        sep.push(&"\u{2500}".repeat(cw), st_dim());
    }
    out.push(sep);
    for (src, row) in &body {
        out.push(line(*src, row));
    }
}

fn str_width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Greedy word wrap of styled runs to `width` columns.
fn wrap(runs: &[(String, Style)], width: usize, src: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut row = Row::new(src);
    let mut col = 0usize;
    // The current word: (char, style) plus its width.
    let mut word: Vec<(char, Style)> = Vec::new();
    let mut word_w = 0usize;
    let mut space: Option<Style> = None;
    let flush = |word: &mut Vec<(char, Style)>,
                 word_w: &mut usize,
                 space: &mut Option<Style>,
                 row: &mut Row,
                 col: &mut usize,
                 rows: &mut Vec<Row>| {
        if word.is_empty() {
            return;
        }
        if *col > 0 && *col + 1 + *word_w > width {
            rows.push(std::mem::replace(row, Row::new(src)));
            *col = 0;
        }
        if *col > 0 {
            row.push_char(' ', space.unwrap_or_default());
            *col += 1;
        }
        for &(c, st) in word.iter() {
            let cw = c.width().unwrap_or(0);
            if *col > 0 && *col + cw > width {
                rows.push(std::mem::replace(row, Row::new(src)));
                *col = 0;
            }
            row.push_char(c, st);
            *col += cw;
        }
        word.clear();
        *word_w = 0;
        *space = None;
    };
    for (t, st) in runs {
        for c in t.chars() {
            if c == ' ' || c == '\t' {
                flush(
                    &mut word,
                    &mut word_w,
                    &mut space,
                    &mut row,
                    &mut col,
                    &mut rows,
                );
                if space.is_none() {
                    space = Some(*st);
                }
                continue;
            }
            if c.is_control() {
                continue;
            }
            word.push((c, *st));
            word_w += c.width().unwrap_or(0);
        }
    }
    flush(
        &mut word,
        &mut word_w,
        &mut space,
        &mut row,
        &mut col,
        &mut rows,
    );
    if !row.text.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

/// `s[i] == '['`: a `[text](url)` there -> (text, url, end).
fn link_at(s: &str, i: usize) -> Option<(&str, &str, usize)> {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut j = i;
    let close = loop {
        match b.get(j)? {
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    if b.get(close + 1) != Some(&b'(') {
        return None;
    }
    let mut k = close + 2;
    let mut paren = 0usize;
    let end = loop {
        match b.get(k)? {
            b'(' => paren += 1,
            b')' if paren == 0 => break k,
            b')' => paren -= 1,
            _ => {}
        }
        k += 1;
    };
    let dest = s[close + 2..end].trim();
    let url = dest.split_whitespace().next().unwrap_or("");
    let url = url
        .strip_prefix('<')
        .and_then(|u| u.strip_suffix('>'))
        .unwrap_or(url);
    Some((&s[i + 1..close], url, end + 1))
}

/// Find a closing `delim` for an opener ending at `from`.
fn closer(s: &str, from: usize, delim: &str) -> Option<usize> {
    let b = s.as_bytes();
    let single = delim.len() == 1;
    let d0 = delim.as_bytes()[0];
    let mut k = from;
    while k + delim.len() <= b.len() {
        if b[k] == b'\\' {
            k += 2;
            continue;
        }
        if b[k] == b'`' {
            // Skip a code span.
            let n = b[k..].iter().take_while(|&&c| c == b'`').count();
            let tick = &s[k..k + n];
            match s[k + n..].find(tick) {
                Some(p) => k = k + n + p + n,
                None => k += n,
            }
            continue;
        }
        if single && b[k] == d0 && b.get(k + 1) == Some(&d0) {
            // A double delimiter inside a single-delimited span.
            k += 2;
            while k < b.len() && b[k] == d0 {
                k += 1;
            }
            continue;
        }
        if s[k..].starts_with(delim) && k > from {
            let prev = s[..k].chars().next_back();
            let next = s[k + delim.len()..].chars().next();
            let left_ok = prev.is_some_and(|c| !c.is_whitespace());
            let right_ok = d0 != b'_' || !next.is_some_and(|c| c.is_alphanumeric());
            if left_ok && right_ok {
                return Some(k);
            }
        }
        k += s[k..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Inline markdown of `s` as styled runs over `base`.
fn inline(s: &str, base: Style, out: &mut Vec<(String, Style)>) {
    let b = s.as_bytes();
    let mut lit = String::new();
    let flush = |lit: &mut String, out: &mut Vec<(String, Style)>| {
        if !lit.is_empty() {
            out.push((std::mem::take(lit), base));
        }
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'\\' if b.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) => {
                lit.push(b[i + 1] as char);
                i += 2;
                continue;
            }
            b'`' => {
                let n = b[i..].iter().take_while(|&&x| x == b'`').count();
                let tick = &s[i..i + n];
                let mut search = i + n;
                let mut found = None;
                while let Some(p) = s[search..].find(tick) {
                    let at = search + p;
                    let run = b[at..].iter().take_while(|&&x| x == b'`').count();
                    if run == n {
                        found = Some(at);
                        break;
                    }
                    search = at + run;
                }
                match found {
                    Some(j) => {
                        flush(&mut lit, out);
                        let mut code = &s[i + n..j];
                        if code.len() >= 2
                            && code.starts_with(' ')
                            && code.ends_with(' ')
                            && !code.trim().is_empty()
                        {
                            code = &code[1..code.len() - 1];
                        }
                        out.push((code.to_string(), base.patch(st_code())));
                        i = j + n;
                    }
                    None => {
                        lit.push_str(tick);
                        i += n;
                    }
                }
                continue;
            }
            b'!' if b.get(i + 1) == Some(&b'[') => {
                if let Some((alt, _url, end)) = link_at(s, i + 1) {
                    flush(&mut lit, out);
                    let mut alt_runs = Vec::new();
                    inline(alt, Style::default(), &mut alt_runs);
                    let alt: String = alt_runs.into_iter().map(|(t, _)| t).collect();
                    out.push((format!("[image: {alt}]"), base.patch(st_image())));
                    i = end;
                    continue;
                }
            }
            b'[' => {
                if b.get(i + 1) == Some(&b'[')
                    && let Some(p) = s[i + 2..].find("]]")
                {
                    flush(&mut lit, out);
                    let end = i + 2 + p + 2;
                    out.push((s[i..end].to_string(), base.patch(st_wiki())));
                    i = end;
                    continue;
                }
                if let Some((text, url, end)) = link_at(s, i) {
                    flush(&mut lit, out);
                    let before = out.len();
                    inline(text, base.patch(st_link()), out);
                    let shown: String = out[before..].iter().map(|(t, _)| t.as_str()).collect();
                    if !url.is_empty() && shown != url {
                        out.push((format!(" ({url})"), base.patch(st_dim())));
                    }
                    i = end;
                    continue;
                }
            }
            b'<' => {
                let rest = &s[i + 1..];
                if (rest.starts_with("http://")
                    || rest.starts_with("https://")
                    || rest.starts_with("mailto:"))
                    && let Some(p) = rest.find('>')
                    && !rest[..p].contains(' ')
                {
                    flush(&mut lit, out);
                    out.push((rest[..p].to_string(), base.patch(st_link())));
                    i = i + 1 + p + 1;
                    continue;
                }
            }
            b'*' | b'_' | b'~' => {
                let double = b.get(i + 1) == Some(&c);
                let prev = s[..i].chars().next_back();
                let intraword_ok = c != b'_' || !prev.is_some_and(|p| p.is_alphanumeric());
                let (dlen, style) = if double {
                    (
                        2,
                        if c == b'~' {
                            Modifier::CROSSED_OUT
                        } else {
                            Modifier::BOLD
                        },
                    )
                } else {
                    (1, Modifier::ITALIC)
                };
                let opens = s[i + dlen..]
                    .chars()
                    .next()
                    .is_some_and(|n| !n.is_whitespace());
                if intraword_ok && opens && (c != b'~' || double) {
                    let delim = &s[i..i + dlen];
                    if let Some(j) = closer(s, i + dlen, delim) {
                        flush(&mut lit, out);
                        inline(&s[i + dlen..j], base.add_modifier(style), out);
                        i = j + dlen;
                        continue;
                    }
                }
                // Not a span: the run is literal.
                let n = b[i..].iter().take_while(|&&x| x == c).count();
                lit.push_str(&s[i..i + n]);
                i += n;
                continue;
            }
            _ => {}
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        lit.push(ch);
        i += ch.len_utf8().max(1);
    }
    flush(&mut lit, out);
}

/// A markdown file by name: `.md` / `.markdown` / `.mdown` / `.mkd`, or
/// a bare `README`.
pub fn is_markdown_path(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) => matches!(
            e.to_ascii_lowercase().as_str(),
            "md" | "markdown" | "mdown" | "mkd"
        ),
        None => path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("readme")),
    }
}

/// A rendered-markdown pane: the source, its layout for the last width
/// and a [`ViewerPane`] over the rendered rows. Re-laid out only when the
/// `(revision, width)` key changes.
pub struct MarkdownView {
    source: String,
    rev: u64,
    laid: Option<(u64, usize)>,
    rendered: Rendered,
    pane: ViewerPane,
    cache: CodeCache,
    /// Put the cursor on this source line at the next layout.
    follow: Option<usize>,
    layouts: usize,
}

impl MarkdownView {
    /// A view over `source` (laid out at its first render).
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            rev: 0,
            laid: None,
            rendered: Rendered::default(),
            pane: ViewerPane::new(JsonDoc::plain(String::new(), "md")),
            cache: CodeCache::default(),
            follow: None,
            layouts: 0,
        }
    }

    /// Replace the source at revision `rev` (no-op when `rev` is the
    /// current one); the next [`MarkdownView::ensure`] re-lays it out.
    pub fn set_source(&mut self, source: String, rev: u64) {
        if rev == self.rev && self.laid.is_some() {
            return;
        }
        self.source = source;
        self.rev = rev;
    }

    /// The source text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The source revision last set.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// The current layout.
    pub fn rendered(&self) -> &Rendered {
        &self.rendered
    }

    /// The viewer over the rendered rows.
    pub fn pane(&self) -> &ViewerPane {
        &self.pane
    }

    /// Mutable access to the viewer.
    pub fn pane_mut(&mut self) -> &mut ViewerPane {
        &mut self.pane
    }

    /// How many layouts ran (cache check for tests and probes).
    pub fn layouts(&self) -> usize {
        self.layouts
    }

    /// Code blocks highlighted so far (not served from the cache).
    pub fn code_highlights(&self) -> usize {
        self.cache.misses
    }

    /// Move the cursor to the row of source line `line` (the view's top
    /// to that line's heading when it fits) at the next layout - or now,
    /// when the layout is current.
    pub fn follow_source_line(&mut self, line: usize) {
        self.follow = Some(line);
        if self.laid == Some((self.rev, self.rendered.width)) {
            self.apply_follow();
        }
    }

    fn apply_follow(&mut self) {
        let Some(line) = self.follow.take() else {
            return;
        };
        let row = self.rendered.row_of_source(line);
        let view = &mut self.pane.view;
        view.cursor = row;
        view.keys.col = 0;
        // Before the first frame the height is unknown: assume a pane.
        let h = if view.height == 0 { 20 } else { view.height };
        match self.rendered.heading_at_or_before(row) {
            Some(hr) if row - hr < h => view.top = hr,
            _ => view.top = row.saturating_sub(h / 3),
        }
    }

    /// Lay out for `width` if the source or the width changed. The cursor
    /// stays on the source line it was on.
    pub fn ensure(&mut self, width: usize) {
        let width = width.max(MIN_WIDTH);
        if self.laid == Some((self.rev, width)) {
            return;
        }
        let had = self.laid.is_some();
        let keep_line = self.rendered.source_of_row(self.pane.view.cursor);
        let keep_top = self.rendered.source_of_row(self.pane.view.top);
        let rendered = layout_with(&self.source, width, &mut self.cache);
        self.layouts += 1;
        let mut pane = ViewerPane::new(JsonDoc::plain(rendered.text.clone(), "md"));
        let old = std::mem::replace(&mut self.pane, ViewerPane::new(JsonDoc::empty("md")));
        pane.view.input = old.view.input;
        pane.view.input_back = old.view.input_back;
        pane.view.height = old.view.height;
        if had {
            pane.view.cursor = rendered.row_of_source(keep_line);
            pane.view.top = rendered.row_of_source(keep_top).min(pane.view.cursor);
        }
        self.pane = pane;
        self.rendered = rendered;
        self.laid = Some((self.rev, width));
        self.apply_follow();
    }

    /// Draw into `area` (no border: the host's), laid out to its width.
    /// `extra` colours on top of the markdown's own (the Notes tab's
    /// known / unknown wiki links); its default-styled ranges are ignored.
    pub fn render(
        &mut self,
        frame: &mut ratatui::Frame,
        area: ratatui::layout::Rect,
        focused: bool,
        extra: Option<RowSegs<'_>>,
    ) {
        self.ensure(area.width as usize);
        let rendered = &self.rendered;
        let segs = |row: usize, text: &str| -> Vec<Seg> {
            let mut s = match rendered.segs.get(row) {
                Some(s) if s.last().is_some_and(|l| l.1 == text.len()) => s.clone(),
                _ => vec![(0, text.len(), Style::default())],
            };
            if let Some(f) = extra {
                for (a, b, st) in f(row, text) {
                    if st != Style::default() {
                        s = crate::json_view::overlay(s, a, b, st);
                    }
                }
            }
            s
        };
        self.pane.render(frame, area, focused, false, Some(&segs));
    }

    /// One key: the viewer vocabulary; yanks go to `regs`.
    pub fn key(&mut self, key: &KeyEvent, regs: &Registers) -> PaneKey {
        self.pane.key(key, regs)
    }
}

/// An opener launch in flight: the worker's one-line report.
pub struct Launch {
    rx: mpsc::Receiver<Result<String, String>>,
}

impl Launch {
    /// The report, once the worker has spawned (or failed to).
    pub fn poll(&self) -> Option<Result<String, String>> {
        self.rx.try_recv().ok()
    }

    /// Block up to `timeout` for the report (tests).
    pub fn wait(&self, timeout: std::time::Duration) -> Option<Result<String, String>> {
        self.rx.recv_timeout(timeout).ok()
    }
}

/// The OS opener: `open` on macOS, `xdg-open` elsewhere.
pub fn os_opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// `prog` resolved against `PATH` (the child env's when it sets one);
/// a path with a `/` is taken as is when it exists.
fn find_program(prog: &str, env: &[(String, String)]) -> Option<PathBuf> {
    if prog.contains('/') {
        let p = PathBuf::from(prog);
        return p.is_file().then_some(p);
    }
    let path = env
        .iter()
        .rev()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| std::ffi::OsString::from(v))
        .or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&path)
        .map(|d| d.join(prog))
        .find(|p| p.is_file())
}

/// How `[ui] markdown_viewer` resolves ([`resolve_viewer`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// A terminal program (`mdx`, `glow -p`): the host runs it on the
    /// user's terminal (`TabAction::SuspendAndRun`) with `args`, then the
    /// path. `program` is the resolved path.
    Tty { program: String, args: Vec<String> },
    /// The OS opener, a GUI hand-off spawned detached: an empty viewer, a
    /// viewer whose first word is the opener (`open -a Typora`), or the
    /// fallback for a configured viewer not on `PATH` (`instead_of`).
    Opener {
        program: PathBuf,
        args: Vec<String>,
        instead_of: Option<String>,
    },
    /// Nothing to run: the error line.
    Missing { message: String },
}

/// Resolve `viewer` (words split on spaces; empty: the OS opener) against
/// `PATH` (the child env's when it sets one). A configured viewer not on
/// `PATH` falls back to the OS opener.
pub fn resolve_viewer(viewer: &str, env: &[(String, String)]) -> Resolved {
    let words: Vec<&str> = viewer.split_whitespace().collect();
    let opener = os_opener();
    let Some((&first, rest)) = words.split_first() else {
        return match find_program(opener, env) {
            Some(program) => Resolved::Opener {
                program,
                args: Vec::new(),
                instead_of: None,
            },
            None => Resolved::Missing {
                message: format!("markdown viewer not found on PATH: {opener}"),
            },
        };
    };
    let args: Vec<String> = rest.iter().map(|w| w.to_string()).collect();
    let is_opener = Path::new(first)
        .file_name()
        .is_some_and(|n| n == std::ffi::OsStr::new(opener));
    match find_program(first, env) {
        Some(program) if is_opener => Resolved::Opener {
            program,
            args,
            instead_of: None,
        },
        Some(program) => Resolved::Tty {
            program: program.display().to_string(),
            args,
        },
        None if is_opener => Resolved::Missing {
            message: format!("markdown viewer not found on PATH: {first}"),
        },
        // The default `mdx` is optional: the OS opener instead, and the
        // report says so.
        None => match find_program(opener, env) {
            Some(program) => Resolved::Opener {
                program,
                args: Vec::new(),
                instead_of: Some(first.to_string()),
            },
            None => Resolved::Missing {
                message: format!("markdown viewer not found on PATH: {first} (nor {opener})"),
            },
        },
    }
}

/// What a host does to show a file in the markdown viewer ([`open_external`]).
pub enum External {
    /// Post `action` (a `TabAction::SuspendAndRun`): the shell runs the
    /// viewer on the user's terminal and comes back when it exits. `name`
    /// is the program's, for the line after `after_resume(false)`.
    Terminal {
        action: kludge_tab_api::TabAction,
        name: String,
    },
    /// The OS opener on a worker, detached - or why nothing runs: the
    /// one-line report lands in [`Launch::poll`].
    Detached(Launch),
}

/// Show `path` in `viewer` ([`resolve_viewer`]) with `env` (the session's
/// child env): a terminal viewer as a `SuspendAndRun` (cwd: the file's
/// directory, else `cwd`), the OS opener detached on a worker.
pub fn open_external(
    viewer: &str,
    path: &Path,
    cwd: &Path,
    env: Vec<(String, String)>,
) -> External {
    match resolve_viewer(viewer, &env) {
        Resolved::Tty { program, mut args } => {
            let name = Path::new(&program)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| program.clone());
            args.push(path.display().to_string());
            let dir = path
                .parent()
                .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
                .unwrap_or(cwd)
                .to_path_buf();
            External::Terminal {
                action: kludge_tab_api::TabAction::SuspendAndRun {
                    program,
                    args,
                    cwd: dir,
                },
                name,
            }
        }
        Resolved::Opener {
            program,
            args,
            instead_of,
        } => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            External::Detached(launch_detached(
                program,
                args,
                instead_of,
                path.as_os_str(),
                name,
                env,
            ))
        }
        Resolved::Missing { message } => {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(Err(message));
            External::Detached(Launch { rx })
        }
    }
}

/// `gx`: `url` in the OS opener (`open` / `xdg-open`), detached on a
/// worker with `env` (the session's child env, so its `PATH` finds the
/// opener). The report - `opened <url> in <opener>`, or why not - lands
/// in [`Launch::poll`].
pub fn open_url(url: &str, env: Vec<(String, String)>) -> Launch {
    let opener = os_opener();
    match find_program(opener, &env) {
        Some(program) => launch_detached(
            program,
            Vec::new(),
            None,
            std::ffi::OsStr::new(url),
            url.to_string(),
            env,
        ),
        None => {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(Err(format!("gx: {opener} not found on PATH")));
            Launch { rx }
        }
    }
}

/// Spawn the opener on `target` (a path or a URL) on a worker thread,
/// detached from the terminal (null stdio, its own process group), with
/// `env` applied. The report: `opened <name> in <opener>`, `<viewer> not
/// found: opened with <opener>`, or the spawn error.
fn launch_detached(
    program: PathBuf,
    args: Vec<String>,
    instead_of: Option<String>,
    target: &std::ffi::OsStr,
    name: String,
    env: Vec<(String, String)>,
) -> Launch {
    let (tx, rx) = mpsc::channel();
    let path = target.to_os_string();
    std::thread::spawn(move || {
        let prog = program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| program.display().to_string());
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&args)
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        kludge_tab_api::apply_env(&mut cmd, &env);
        match cmd.spawn() {
            Ok(mut child) => {
                let _ = tx.send(Ok(match instead_of {
                    Some(m) => format!("{m} not found: opened with {prog}"),
                    None => format!("opened {name} in {prog}"),
                }));
                // Reap it when it exits (no zombie under the daemon).
                let _ = child.wait();
            }
            Err(e) => {
                let _ = tx.send(Err(format!("{prog}: {e}")));
            }
        }
    });
    Launch { rx }
}

#[cfg(test)]
mod tests;
