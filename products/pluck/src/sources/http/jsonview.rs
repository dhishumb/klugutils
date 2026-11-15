//! JSON in a detail view, to browse (3.19.0): "does pluck json have some
//! coloring way to minimize things search copy paste, browse" (the user).
//! 3.18.0 coloured a body (`json::pretty`); this folds it, moves a cursor
//! line through it, finds in it and copies a value or its jq path.
//!
//! Generic: it reads the `Span`s any detail renders, not HTTP's types. A
//! JSON block is a run of lines in `json::pretty`'s exact format (two
//! spaces of indent, `"k": v`, one entry per line), from a line that is
//! only `{` or `[` to the next unindented `}` or `]`, checked by
//! formatting it again (`json::pretty(joined).text() == joined`). Kludge's
//! `http history show` and serde_json's `to_string_pretty` write the same
//! format, so the history entry's body is found too; its `********` masks
//! sit inside strings and keep it JSON. Compact one-line JSON is not a
//! block (nothing to fold). The lines around blocks (a status line, the
//! headers, notes) are `Kind::Plain`.
//!
//! Built once per body (`Doc::from_spans`); the view keeps a `Folds` (the
//! folded lines and the cursor).
//!
//! 3.20.0: code too (`Doc::code`, a code hit's lines, coloured by
//! `kludge::code`): the same cursor, find and fold model, a block being
//! the lines indented below a line (and the `}` that closes them). Masking: a piece marked secret is shown
//! as `mask` until the view is revealed, and every copy (`value`,
//! `block_text`) is masked whether revealed or not.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::sources::{Span, mask};

/// A body longer than this (lines) opens with its big arrays folded.
pub const LARGE: usize = 2_000;
/// An array with more items than this is a big one.
pub const BIG_ARRAY: usize = 50;

/// A detail's text as lines, with the JSON blocks' structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    pub lines: Vec<Line>,
    /// The JSON blocks, as ranges of line indices.
    blocks: Vec<Range<usize>>,
    /// How many of the first lines are code (`Doc::code`; 0: JSON).
    pub code: usize,
}

/// One line: its pieces (no newline), and where it sits in its block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub pieces: Vec<Span>,
    /// 0 for a block's root (and every plain line).
    pub depth: usize,
    pub kind: Kind,
    /// The object or array it is in; a closing line's is its opening
    /// line. None for a root and a plain line.
    pub parent: Option<usize>,
    /// Its key in an object, its index in an array (None for a root).
    pub seg: Option<Seg>,
    /// Where its value starts (bytes, after the indent and the key).
    at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Not JSON (or JSON that is not a block).
    Plain,
    /// `{` or `[` ends the line: `close` is its closing line, `count` its
    /// entries.
    Open {
        close: usize,
        count: usize,
        array: bool,
    },
    /// `}` or `]` starts the line.
    Close,
    /// A string, number, literal, `{}` or `[]`.
    Leaf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seg {
    /// Unescaped.
    Key(String),
    Index(usize),
}

impl Doc {
    /// `spans` as a document, or None when their text is over
    /// `PRETTY_CAP` or holds no pretty JSON block.
    pub fn from_spans(spans: &[Span]) -> Option<Doc> {
        let total: usize = spans.iter().map(|s| s.text.len()).sum();
        if total > super::PRETTY_CAP {
            return None;
        }
        let mut doc = Doc::plain(lines_of(spans));
        let texts: Vec<String> = (0..doc.lines.len()).map(|i| doc.real(i)).collect();
        let mut i = 0;
        while i < texts.len() {
            if (texts[i] == "{" || texts[i] == "[")
                && let Some(j) = (i + 1..texts.len()).find(|&j| texts[j] == "}" || texts[j] == "]")
            {
                let joined = texts[i..=j].join("\n");
                if super::json::pretty(&joined).is_some_and(|p| p.text() == joined) {
                    doc.structure(i..j + 1, &texts);
                    doc.blocks.push(i..j + 1);
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
        (!doc.blocks.is_empty()).then_some(doc)
    }

    /// Every line plain, none structured.
    fn plain(lines: Vec<Vec<Span>>) -> Doc {
        Doc {
            lines: lines
                .into_iter()
                .map(|pieces| Line {
                    pieces,
                    depth: 0,
                    kind: Kind::Plain,
                    parent: None,
                    seg: None,
                    at: 0,
                })
                .collect(),
            blocks: Vec::new(),
            code: 0,
        }
    }

    /// Code (3.20.0): `lines`, the first `code` of them code, folded by
    /// indentation. A line the next non-blank line is indented under
    /// opens a block: it holds the lines indented deeper, and a line at
    /// its own indent that closes it (`}`, `)`, `]`, `end`, `fi`, `done`,
    /// `esac`) unless that line opens one too (`} else {`). Blank lines
    /// belong to the block around them. The rest are plain.
    pub fn code(lines: Vec<Vec<Span>>, code: usize) -> Doc {
        let mut doc = Doc::plain(lines);
        doc.code = code.min(doc.len());
        let texts: Vec<String> = (0..doc.code).map(|i| doc.real(i)).collect();
        doc.indent_blocks(&texts);
        doc
    }

    fn indent_blocks(&mut self, texts: &[String]) {
        let n = texts.len();
        let ind: Vec<Option<usize>> = texts.iter().map(|t| indent(t)).collect();
        // The next non-blank line after each.
        let mut next = vec![None; n];
        let mut after = None;
        for k in (0..n).rev() {
            next[k] = after;
            if ind[k].is_some() {
                after = Some(k);
            }
        }
        let mut stack: Vec<(usize, usize)> = Vec::new();
        let mut last: Option<usize> = None;
        let mut blanks: Vec<usize> = Vec::new();
        for k in 0..n {
            let Some(i) = ind[k] else {
                blanks.push(k);
                continue;
            };
            let opens = next[k].and_then(|j| ind[j]).is_some_and(|j| j > i);
            // Close the blocks this line is not in; one at its indent it
            // may close itself.
            let mut closes = None;
            while let Some(&(o, oi)) = stack.last() {
                if i > oi {
                    break;
                }
                stack.pop();
                if i == oi && !opens && is_closer(&texts[k]) {
                    self.close_at(o, k);
                    closes = Some(o);
                    break;
                }
                self.close_at(o, last.unwrap_or(o));
            }
            let around = closes.or(stack.last().map(|&(o, _)| o));
            for b in blanks.drain(..) {
                self.lines[b].parent = around;
                self.lines[b].depth = stack.len() + usize::from(closes.is_some());
            }
            let line = &mut self.lines[k];
            if let Some(o) = closes {
                line.kind = Kind::Close;
                line.parent = Some(o);
                line.depth = stack.len();
            } else {
                line.parent = stack.last().map(|&(o, _)| o);
                line.depth = stack.len();
                if opens {
                    line.kind = Kind::Open {
                        close: k,
                        count: 0,
                        array: false,
                    };
                    stack.push((k, i));
                }
            }
            last = Some(k);
        }
        while let Some((o, _)) = stack.pop() {
            self.close_at(o, last.unwrap_or(o));
        }
    }

    /// Code block `o` ends at line `c` (`count`: the lines it hides).
    fn close_at(&mut self, o: usize, c: usize) {
        if let Kind::Open { close, count, .. } = &mut self.lines[o].kind {
            *close = c;
            *count = c - o;
        }
    }

    /// Kinds, depths, parents and keys of the lines of one (valid) block.
    fn structure(&mut self, block: Range<usize>, texts: &[String]) {
        let mut stack: Vec<usize> = Vec::new();
        for k in block {
            let t = &texts[k];
            let indent = t.len() - t.trim_start_matches(' ').len();
            let rest = &t[indent..];
            if rest.starts_with('}') || rest.starts_with(']') {
                let open = stack.pop();
                let line = &mut self.lines[k];
                line.kind = Kind::Close;
                line.parent = open;
                line.depth = stack.len();
                if let Some(o) = open
                    && let Kind::Open { close, .. } = &mut self.lines[o].kind
                {
                    *close = k;
                }
                continue;
            }
            let parent = stack.last().copied();
            let in_array = parent
                .is_some_and(|p| matches!(self.lines[p].kind, Kind::Open { array: true, .. }));
            let mut at = indent;
            let mut seg = None;
            if let Some(p) = parent {
                let n = match &mut self.lines[p].kind {
                    Kind::Open { count, .. } => {
                        *count += 1;
                        *count - 1
                    }
                    _ => 0,
                };
                if in_array {
                    seg = Some(Seg::Index(n));
                } else if let Some(end) = string_end(rest) {
                    let key = serde_json::from_str::<String>(&rest[..end])
                        .unwrap_or_else(|_| rest[1..end - 1].to_string());
                    seg = Some(Seg::Key(key));
                    // `"k": ` then the value.
                    at = indent + end + 2;
                }
            }
            let value = t[at.min(t.len())..].trim_end_matches(',');
            let kind = match value {
                "{" | "[" => Kind::Open {
                    close: k,
                    count: 0,
                    array: value == "[",
                },
                _ => Kind::Leaf,
            };
            let line = &mut self.lines[k];
            line.kind = kind;
            line.parent = parent;
            line.seg = seg;
            line.depth = stack.len();
            line.at = at;
            if matches!(kind, Kind::Open { .. }) {
                stack.push(k);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Line `i`'s real text (secrets as they are).
    fn real(&self, i: usize) -> String {
        self.lines[i]
            .pieces
            .iter()
            .map(|p| p.text.as_str())
            .collect()
    }

    /// Line `i` as shown: a secret piece masked unless `revealed`.
    pub fn shown(&self, i: usize, revealed: bool) -> String {
        let Some(line) = self.lines.get(i) else {
            return String::new();
        };
        line.pieces
            .iter()
            .map(|p| {
                if p.secret && !revealed {
                    mask(&p.text)
                } else {
                    p.text.clone()
                }
            })
            .collect()
    }

    /// Line `i` from byte `from` of its real text, every secret piece
    /// masked (one that starts before `from` masked whole).
    fn masked_from(&self, i: usize, from: usize) -> String {
        let mut out = String::new();
        let mut off = 0;
        for p in &self.lines[i].pieces {
            let (s, e) = (off, off + p.text.len());
            off = e;
            if e <= from {
                continue;
            }
            if p.secret {
                out.push_str(&mask(&p.text));
            } else if s >= from {
                out.push_str(&p.text);
            } else {
                out.push_str(&p.text[from - s..]);
            }
        }
        out
    }

    /// Line `i`'s jq path: `.` for a block's root, `.data.items[3].id`,
    /// `.["a b"]`. None on a plain or closing line.
    pub fn path(&self, i: usize) -> Option<String> {
        let line = self.lines.get(i)?;
        if matches!(line.kind, Kind::Plain | Kind::Close) {
            return None;
        }
        let mut segs = Vec::new();
        let mut at = i;
        while let Some(s) = &self.lines[at].seg {
            segs.push(s);
            at = self.lines[at].parent?;
        }
        if segs.is_empty() {
            return Some(".".into());
        }
        let mut out = String::new();
        for (n, s) in segs.iter().rev().enumerate() {
            match s {
                Seg::Key(k) if is_ident(k) => {
                    out.push('.');
                    out.push_str(k);
                }
                Seg::Key(k) => {
                    if n == 0 {
                        out.push('.');
                    }
                    out.push('[');
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push(']');
                }
                Seg::Index(x) => {
                    if n == 0 {
                        out.push('.');
                    }
                    out.push_str(&format!("[{x}]"));
                }
            }
        }
        Some(out)
    }

    /// The value on line `i`, secrets always masked: a string unquoted, a
    /// number or literal as written, an object or array as its pretty
    /// text at column 0 (no trailing comma). None on a plain or closing
    /// line.
    pub fn value(&self, i: usize) -> Option<String> {
        let line = self.lines.get(i)?;
        match line.kind {
            Kind::Plain | Kind::Close => None,
            Kind::Leaf => {
                let v = self.masked_from(i, line.at);
                let v = v.strip_suffix(',').unwrap_or(&v);
                if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
                    Some(
                        serde_json::from_str::<String>(v)
                            .unwrap_or_else(|_| v[1..v.len() - 1].to_string()),
                    )
                } else {
                    Some(v.to_string())
                }
            }
            Kind::Open { close, .. } => {
                let indent = line.depth * 2;
                let mut out = self.masked_from(i, line.at);
                for k in i + 1..=close {
                    out.push('\n');
                    out.push_str(&self.masked_from(k, indent));
                }
                if out.ends_with(',') {
                    out.pop();
                }
                Some(out)
            }
        }
    }

    /// The JSON block holding line `near` (else the first), every secret
    /// masked, without a final newline.
    pub fn block_text(&self, near: usize) -> Option<String> {
        let b = self
            .blocks
            .iter()
            .find(|b| b.contains(&near))
            .or_else(|| self.blocks.first())?;
        Some(
            b.clone()
                .map(|k| self.masked_from(k, 0))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}

/// `spans` cut into lines (no newlines; a last empty line dropped), each
/// piece keeping its look.
pub fn lines_of(spans: &[Span]) -> Vec<Vec<Span>> {
    let mut lines: Vec<Vec<Span>> = vec![Vec::new()];
    for s in spans {
        for (k, part) in s.text.split('\n').enumerate() {
            if k > 0 {
                lines.push(Vec::new());
            }
            if !part.is_empty()
                && let Some(l) = lines.last_mut()
            {
                l.push(Span {
                    text: part.to_string(),
                    ..s.clone()
                });
            }
        }
    }
    if lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

/// A code line's indent (a tab is four), None for a blank line.
fn indent(t: &str) -> Option<usize> {
    let mut n = 0;
    for c in t.chars() {
        match c {
            ' ' => n += 1,
            '\t' => n += 4,
            c if c.is_whitespace() => n += 1,
            _ => return Some(n),
        }
    }
    None
}

/// A line that closes the block above it at its own indent.
fn is_closer(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with(['}', ')', ']'])
        || ["end", "fi", "done", "esac"].iter().any(|w| {
            t.strip_prefix(w)
                .is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
}

/// The end (exclusive, past the closing quote) of the JSON string `s`
/// starts with.
fn string_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// A key jq takes after a dot: `[A-Za-z_][A-Za-z0-9_]*`.
fn is_ident(k: &str) -> bool {
    let mut c = k.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

/// Which lines are folded, and the cursor line (the view keeps one per
/// open detail).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folds {
    pub folded: BTreeSet<usize>,
    pub cursor: usize,
}

impl Folds {
    /// A large body's big arrays folded; the cursor on the first block.
    pub fn initial(doc: &Doc) -> Folds {
        let mut f = Folds {
            cursor: doc.blocks.first().map_or(0, |b| b.start),
            ..Folds::default()
        };
        if doc.len() > LARGE {
            for (i, l) in doc.lines.iter().enumerate() {
                if let Kind::Open {
                    array: true, count, ..
                } = l.kind
                    && count > BIG_ARRAY
                {
                    f.folded.insert(i);
                }
            }
            f.fix_cursor(doc);
        }
        f
    }

    /// The lines shown: a folded line hides everything through its close.
    pub fn visible(&self, doc: &Doc) -> Vec<usize> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < doc.len() {
            out.push(i);
            match doc.lines[i].kind {
                Kind::Open { close, .. } if self.folded.contains(&i) => i = close + 1,
                _ => i += 1,
            }
        }
        out
    }

    /// Fold line `i` (an opening one), or unfold it.
    pub fn toggle(&mut self, doc: &Doc, i: usize) {
        if !matches!(doc.lines.get(i).map(|l| l.kind), Some(Kind::Open { .. })) {
            return;
        }
        if !self.folded.remove(&i) {
            self.folded.insert(i);
            self.fix_cursor(doc);
        }
    }

    pub fn fold_all(&mut self, doc: &Doc) {
        self.folded = opens(doc).collect();
        self.fix_cursor(doc);
    }

    pub fn unfold_all(&mut self) {
        self.folded.clear();
    }

    /// Everything at depth `n` and deeper folded, the rest open.
    pub fn fold_depth(&mut self, doc: &Doc, n: usize) {
        self.folded = opens(doc).filter(|&i| doc.lines[i].depth >= n).collect();
        self.fix_cursor(doc);
    }

    /// The cursor's place among the visible lines (the last one at or
    /// before it).
    fn place(&self, vis: &[usize]) -> usize {
        vis.iter().rposition(|&v| v <= self.cursor).unwrap_or(0)
    }

    /// A move by key: 0 up, 1 down, 2 a page up, 3 a page down
    /// (`page` lines), 4 the first line, 5 the last.
    pub fn go(&mut self, doc: &Doc, f: u8, page: usize) {
        match f {
            0 => self.up(doc, 1),
            1 => self.down(doc, 1),
            2 => self.up(doc, page),
            3 => self.down(doc, page),
            4 => self.home(doc),
            _ => self.end(doc),
        }
    }

    pub fn up(&mut self, doc: &Doc, n: usize) {
        let vis = self.visible(doc);
        if let Some(&v) = vis.get(self.place(&vis).saturating_sub(n)) {
            self.cursor = v;
        }
    }

    pub fn down(&mut self, doc: &Doc, n: usize) {
        let vis = self.visible(doc);
        let at = (self.place(&vis) + n).min(vis.len().saturating_sub(1));
        if let Some(&v) = vis.get(at) {
            self.cursor = v;
        }
    }

    pub fn home(&mut self, doc: &Doc) {
        if let Some(&v) = self.visible(doc).first() {
            self.cursor = v;
        }
    }

    pub fn end(&mut self, doc: &Doc) {
        if let Some(&v) = self.visible(doc).last() {
            self.cursor = v;
        }
    }

    /// Left: an open object or array folds; else up to its parent. False
    /// when there is nothing to do (the view then goes back).
    pub fn left(&mut self, doc: &Doc) -> bool {
        let Some(line) = doc.lines.get(self.cursor) else {
            return false;
        };
        if matches!(line.kind, Kind::Open { .. }) && !self.folded.contains(&self.cursor) {
            self.folded.insert(self.cursor);
            return true;
        }
        match line.parent {
            Some(p) => {
                self.cursor = p;
                true
            }
            None => false,
        }
    }

    /// Right: a folded object or array unfolds; an open one moves to its
    /// first entry. False when there is nothing to do.
    pub fn right(&mut self, doc: &Doc) -> bool {
        match doc.lines.get(self.cursor).map(|l| l.kind) {
            Some(Kind::Open { .. }) => {
                if !self.folded.remove(&self.cursor) {
                    self.cursor += 1;
                }
                true
            }
            _ => false,
        }
    }

    /// Unfold what holds line `i` (a search hit) and put the cursor there.
    pub fn reveal(&mut self, doc: &Doc, i: usize) {
        let mut at = doc.lines.get(i).and_then(|l| l.parent);
        while let Some(p) = at {
            self.folded.remove(&p);
            at = doc.lines[p].parent;
        }
        self.cursor = i.min(doc.len().saturating_sub(1));
    }

    /// A cursor inside a fold goes to the outermost folded line holding it.
    fn fix_cursor(&mut self, doc: &Doc) {
        let mut at = doc.lines.get(self.cursor).and_then(|l| l.parent);
        let mut outer = None;
        while let Some(p) = at {
            if self.folded.contains(&p) {
                outer = Some(p);
            }
            at = doc.lines[p].parent;
        }
        if let Some(o) = outer {
            self.cursor = o;
        }
    }
}

fn opens(doc: &Doc) -> impl Iterator<Item = usize> + '_ {
    doc.lines
        .iter()
        .enumerate()
        .filter(|(_, l)| matches!(l.kind, Kind::Open { .. }))
        .map(|(i, _)| i)
}

/// Case-insensitive matches of `query` in every line as shown (folded
/// ones too): the line and the byte range in `Doc::shown(line,
/// revealed)`, in order. An empty query matches nothing.
pub fn find(doc: &Doc, query: &str, revealed: bool) -> Vec<(usize, Range<usize>)> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0..doc.len() {
        let text = doc.shown(i, revealed);
        // The lowered text, and for each of its bytes the original char
        // (start, length) it came from.
        let mut low = String::with_capacity(text.len());
        let mut from: Vec<(usize, usize)> = Vec::with_capacity(text.len());
        for (b, ch) in text.char_indices() {
            for lc in ch.to_lowercase() {
                low.push(lc);
                from.extend(std::iter::repeat_n((b, ch.len_utf8()), lc.len_utf8()));
            }
        }
        for (s, m) in low.match_indices(q.as_str()) {
            let start = from[s].0;
            let (b, n) = from[s + m.len() - 1];
            out.push((i, start..b + n));
        }
    }
    out
}

/// What a folded line shows after its text: `…}` or `…]` (with the
/// closing line's comma), and its count (`  12 keys`, `  1 item`).
pub fn folded_tail(doc: &Doc, i: usize) -> Option<(String, String)> {
    let Kind::Open {
        close,
        count,
        array,
    } = doc.lines.get(i)?.kind
    else {
        return None;
    };
    // Code: `…` and the line that closes it (`…}`), `  12 lines`.
    if i < doc.code {
        let shut = match doc.lines[close].kind {
            Kind::Close => format!("…{}", doc.real(close).trim()),
            _ => "…".into(),
        };
        let noun = if count == 1 { "line" } else { "lines" };
        return Some((shut, format!("  {count} {noun}")));
    }
    let comma = if doc.real(close).ends_with(',') {
        ","
    } else {
        ""
    };
    let shut = if array { "…]" } else { "…}" };
    let noun = match (array, count) {
        (true, 1) => "item",
        (true, _) => "items",
        (false, 1) => "key",
        (false, _) => "keys",
    };
    Some((format!("{shut}{comma}"), format!("  {count} {noun}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::Tone;

    const BODY: &str = r#"{
  "data": {
    "items": [
      {
        "id": 7
      },
      2,
      3,
      {
        "id": 9,
        "name": "x\"yé"
      }
    ],
    "a b": "spaced",
    "empty": {}
  },
  "ok": true
}"#;

    /// A send view: status, headers, a blank line, the body, a dim note.
    fn send_view(body: &str) -> Vec<Span> {
        vec![
            Span::plain("HTTP 200 OK  12 ms  64 B\n"),
            Span::plain("content-type: application/json\n"),
            Span::plain("\n"),
            Span::toned(format!("{body}\n"), Tone::Text),
            Span::dim("\nchecks passed\n"),
        ]
    }

    fn doc() -> Doc {
        Doc::from_spans(&[Span::plain(BODY)]).expect("a block")
    }

    /// The first line whose real text, trimmed, is `t`.
    fn at(d: &Doc, t: &str) -> usize {
        (0..d.len()).find(|&i| d.real(i).trim() == t).unwrap()
    }

    #[test]
    fn a_block_is_found_between_plain_lines() {
        let d = Doc::from_spans(&send_view(BODY)).unwrap();
        let n = BODY.lines().count();
        assert_eq!(d.blocks.len(), 1);
        assert_eq!(d.blocks[0], 3..3 + n);
        assert_eq!(d.len(), 3 + n + 2, "blank line and the note kept");
        for i in [0, 1, 2, 3 + n, 4 + n] {
            assert_eq!(d.lines[i].kind, Kind::Plain, "line {i}");
        }
        assert_eq!(d.shown(0, false), "HTTP 200 OK  12 ms  64 B");
        assert_eq!(d.shown(2, false), "");
        assert!(d.lines[4 + n].pieces[0].dim, "the note stays dim");
        assert_eq!(
            d.lines[3].kind,
            Kind::Open {
                close: 3 + n - 1,
                count: 2,
                array: false
            }
        );
        assert_eq!(d.path(3).as_deref(), Some("."));
        assert_eq!(Folds::initial(&d).cursor, 3, "on the body's root");
    }

    #[test]
    fn compact_or_over_the_cap_or_broken_is_not_a_doc() {
        assert_eq!(
            Doc::from_spans(&[Span::plain(r#"{"a":1,"b":[1,2]}"#)]),
            None
        );
        assert_eq!(Doc::from_spans(&[Span::plain("{\n\"a\":1\n}")]), None);
        assert_eq!(Doc::from_spans(&[Span::plain("{\n  \"a\": 1,\n}")]), None);
        assert_eq!(Doc::from_spans(&[Span::plain("hello\nworld\n")]), None);
        let big = format!(
            "[\n{}\n]",
            vec!["  1"; super::super::PRETTY_CAP / 4].join(",\n")
        );
        assert!(big.len() > super::super::PRETTY_CAP);
        assert_eq!(Doc::from_spans(&[Span::plain(big)]), None);
    }

    #[test]
    fn secret_pieces_inside_a_line_are_masked_until_revealed() {
        // As `line_spans` cuts it: the value inside the quotes is secret.
        let spans = vec![
            Span::toned("{\n  ", Tone::Text),
            Span::toned("\"access_token\"", Tone::Key),
            Span::toned(": \"", Tone::Punct),
            Span::secret("abcdefghijklmnop"),
            Span::toned("\",\n  \"n\": 1\n}\n", Tone::Text),
        ];
        let d = Doc::from_spans(&spans).unwrap();
        assert_eq!(d.len(), 4);
        assert_eq!(
            d.shown(1, true),
            "  \"access_token\": \"abcdefghijklmnop\","
        );
        assert_eq!(d.shown(1, false), "  \"access_token\": \"••••••••mnop\",");
        assert_eq!(d.lines[1].seg, Some(Seg::Key("access_token".into())));
        // Copies are masked whether revealed or not.
        assert_eq!(d.value(1).as_deref(), Some("••••••••mnop"));
        assert_eq!(
            d.value(0).as_deref(),
            Some("{\n  \"access_token\": \"••••••••mnop\",\n  \"n\": 1\n}")
        );
        assert_eq!(
            d.block_text(0).as_deref(),
            Some("{\n  \"access_token\": \"••••••••mnop\",\n  \"n\": 1\n}")
        );
    }

    #[test]
    fn kludge_masked_history_is_a_block() {
        let text = "POST http://x/login\n\n{\n  \"password\": \"********\",\n  \"ok\": true\n}\n";
        let mut spans = Vec::new();
        for (i, piece) in text.split("********").enumerate() {
            if i > 0 {
                spans.push(Span::secret("********"));
            }
            spans.push(Span::plain(piece));
        }
        let d = Doc::from_spans(&spans).unwrap();
        assert_eq!(d.blocks.len(), 1);
        assert_eq!(d.blocks[0], 2..6);
        assert_eq!(d.value(3).as_deref(), Some("••••••••"));
    }

    #[test]
    fn paths_in_jq_form() {
        let d = doc();
        assert_eq!(d.path(0).as_deref(), Some("."));
        assert_eq!(d.path(1).as_deref(), Some(".data"));
        assert_eq!(d.path(2).as_deref(), Some(".data.items"));
        assert_eq!(d.path(3).as_deref(), Some(".data.items[0]"));
        assert_eq!(d.path(4).as_deref(), Some(".data.items[0].id"));
        assert_eq!(
            d.path(at(&d, "\"id\": 9,")).as_deref(),
            Some(".data.items[3].id")
        );
        assert_eq!(
            d.path(at(&d, "\"a b\": \"spaced\",")).as_deref(),
            Some(".data[\"a b\"]")
        );
        assert_eq!(d.path(at(&d, "}")), None, "a closing line");
        let top = Doc::from_spans(&[Span::plain("[\n  {\n    \"a b\": 1\n  }\n]")]).unwrap();
        assert_eq!(top.path(1).as_deref(), Some(".[0]"));
        assert_eq!(top.path(2).as_deref(), Some(".[0][\"a b\"]"));
        let keyed = Doc::from_spans(&[Span::plain("{\n  \"a b\": 1\n}")]).unwrap();
        assert_eq!(keyed.path(1).as_deref(), Some(".[\"a b\"]"));
    }

    #[test]
    fn values_copy_unquoted_or_as_written_or_dedented() {
        let d = doc();
        let name = at(&d, r#""name": "x\"yé""#);
        assert_eq!(d.value(name).as_deref(), Some("x\"yé"));
        assert_eq!(d.lines[name].seg, Some(Seg::Key("name".into())));
        assert_eq!(d.value(at(&d, "\"id\": 9,")).as_deref(), Some("9"));
        assert_eq!(d.value(at(&d, "2,")).as_deref(), Some("2"));
        assert_eq!(d.value(at(&d, "\"ok\": true")).as_deref(), Some("true"));
        assert_eq!(d.value(at(&d, "\"empty\": {}")).as_deref(), Some("{}"));
        assert_eq!(d.lines[at(&d, "\"empty\": {}")].kind, Kind::Leaf);
        // `items[0]`: dedented, no trailing comma.
        assert_eq!(d.value(3).as_deref(), Some("{\n  \"id\": 7\n}"));
        assert_eq!(d.value(0).as_deref(), Some(BODY));
        assert_eq!(d.value(at(&d, "],")), None);
    }

    #[test]
    fn folding_hides_through_the_close() {
        let d = doc();
        let mut f = Folds::default();
        assert_eq!(f.visible(&d).len(), d.len());
        f.toggle(&d, 2); // items
        let vis = f.visible(&d);
        assert_eq!(&vis[..4], [0, 1, 2, at(&d, "\"a b\": \"spaced\",")]);
        assert_eq!(
            folded_tail(&d, 2),
            Some(("…],".to_string(), "  4 items".to_string()))
        );
        assert_eq!(
            folded_tail(&d, 3),
            Some(("…},".to_string(), "  1 key".to_string()))
        );
        assert_eq!(
            folded_tail(&d, 0),
            Some(("…}".to_string(), "  2 keys".to_string()))
        );
        assert_eq!(folded_tail(&d, 4), None);
        f.toggle(&d, 2);
        assert_eq!(f.visible(&d).len(), d.len());
        f.toggle(&d, 4); // a leaf: nothing
        assert!(f.folded.is_empty());
        f.cursor = 4;
        f.fold_all(&d);
        assert_eq!(f.visible(&d), [0]);
        assert_eq!(f.cursor, 0, "the cursor leaves the fold");
        f.unfold_all();
        assert_eq!(f.visible(&d).len(), d.len());
        f.fold_depth(&d, 2);
        // Root and data open; items folded.
        let second = at(&d, "\"id\": 9,") - 1;
        assert_eq!(f.folded, BTreeSet::from([2, 3, second]));
        f.fold_depth(&d, 1);
        assert_eq!(f.visible(&d), [0, 1, at(&d, "\"ok\": true"), d.len() - 1]);
    }

    #[test]
    fn keys_move_fold_and_climb() {
        let d = doc();
        let mut f = Folds::initial(&d);
        assert_eq!(f.cursor, 0);
        f.down(&d, 2);
        assert_eq!(f.cursor, 2, "items");
        assert!(f.left(&d), "an open array folds");
        assert!(f.folded.contains(&2));
        f.down(&d, 1);
        assert_eq!(f.cursor, at(&d, "\"a b\": \"spaced\","), "over the fold");
        f.up(&d, 1);
        assert_eq!(f.cursor, 2);
        assert!(f.right(&d), "unfolds");
        assert!(!f.folded.contains(&2));
        assert!(f.right(&d), "then to the first entry");
        assert_eq!(f.cursor, 3);
        f.down(&d, 1);
        assert_eq!(f.cursor, 4);
        assert!(!f.right(&d), "a leaf: nothing");
        assert!(f.left(&d), "a leaf: up to its parent");
        assert_eq!(f.cursor, 3);
        f.end(&d);
        assert_eq!(f.cursor, d.len() - 1);
        assert!(f.left(&d), "a closing line: to its opening");
        assert_eq!(f.cursor, 0);
        assert!(f.left(&d), "the root folds");
        assert!(!f.left(&d), "a folded root: nothing (the view goes back)");
        f.up(&d, 5);
        assert_eq!(f.cursor, 0);
        f.down(&d, 99);
        assert_eq!(f.cursor, 0, "only the root shows");
        f.home(&d);
        assert_eq!(f.cursor, 0);
        // A plain line has nowhere to go.
        let s = Doc::from_spans(&send_view(BODY)).unwrap();
        let mut g = Folds::default();
        assert!(!g.left(&s) && !g.right(&s));
    }

    #[test]
    fn find_is_case_insensitive_and_sees_folded_lines() {
        let d = doc();
        let hits = find(&d, "ID", false);
        assert_eq!(hits, [(4, 9..11), (at(&d, "\"id\": 9,"), 9..11)]);
        let mut f = Folds::default();
        f.fold_all(&d);
        // Folded lines are searched; a hit unfolds its path.
        let (line, _) = hits[1].clone();
        f.reveal(&d, line);
        assert_eq!(f.cursor, line);
        assert!(f.visible(&d).contains(&line));
        assert!(!f.folded.contains(&0) && !f.folded.contains(&1) && !f.folded.contains(&2));
        assert!(f.folded.contains(&3), "a sibling stays folded");
        assert!(find(&d, "", false).is_empty());
        // Non-ASCII: the byte range is in the shown text.
        let u = Doc::from_spans(&[Span::plain("{\n  \"café\": \"ÉCLAIR é\"\n}")]).unwrap();
        let hits = find(&u, "éclair", false);
        assert_eq!(hits.len(), 1);
        let (l, r) = hits[0].clone();
        assert_eq!(&u.shown(l, false)[r], "ÉCLAIR");
        assert_eq!(find(&u, "É", false).len(), 3);
    }

    #[test]
    fn find_sees_masks_until_revealed() {
        let spans = vec![
            Span::plain("{\n  \"token\": \""),
            Span::secret("abcdefghijklmnop"),
            Span::plain("\"\n}"),
        ];
        let d = Doc::from_spans(&spans).unwrap();
        assert!(find(&d, "abcdef", false).is_empty(), "masked: not found");
        assert_eq!(find(&d, "MNOP", false), [(1, 36..40)], "the mask's tail");
        assert_eq!(find(&d, "abcdef", true), [(1, 12..18)]);
    }

    #[test]
    fn a_large_doc_opens_with_big_arrays_folded() {
        let small: Vec<String> = (0..3).map(|i| format!("    {i}")).collect();
        let big: Vec<String> = (0..LARGE).map(|i| format!("    {i}")).collect();
        let body = format!(
            "{{\n  \"small\": [\n{}\n  ],\n  \"big\": [\n{}\n  ]\n}}",
            small.join(",\n"),
            big.join(",\n")
        );
        let d = Doc::from_spans(&[Span::plain(body)]).unwrap();
        assert!(d.len() > LARGE);
        let f = Folds::initial(&d);
        let bigl = at(&d, "\"big\": [");
        assert_eq!(f.folded, BTreeSet::from([bigl]));
        assert_eq!(f.visible(&d).len(), 1 + 1 + 3 + 1 + 1 + 1);
        // Small docs open unfolded, whatever their arrays.
        let few: Vec<String> = (0..60).map(|i| format!("  {i}")).collect();
        let d = Doc::from_spans(&[Span::plain(format!("[\n{}\n]", few.join(",\n")))]).unwrap();
        assert!(Folds::initial(&d).folded.is_empty());
    }

    // ───────── 3.20.0: code ─────────

    /// `src` as a code doc, a dim note below it.
    fn code_doc(src: &str) -> Doc {
        let mut lines = lines_of(&[Span::plain(src)]);
        let n = lines.len();
        lines.push(vec![Span::dim("-- notes linking x:")]);
        Doc::code(lines, n)
    }

    fn open(close: usize, count: usize) -> Kind {
        Kind::Open {
            close,
            count,
            array: false,
        }
    }

    #[test]
    fn code_blocks_by_indent_with_the_line_that_closes_them() {
        let d = code_doc(
            "fn a() {\n    if x {\n        y();\n    } else {\n        z();\n    }\n\n    w();\n}\n\nfn b() {}\n",
        );
        assert_eq!(d.code, 11);
        assert_eq!(d.len(), 12);
        assert_eq!(d.lines[0].kind, open(8, 8), "through its closing line");
        assert_eq!(d.lines[1].kind, open(2, 1), "an else line opens its own");
        assert_eq!(d.lines[3].kind, open(5, 2));
        assert_eq!((d.lines[5].kind, d.lines[5].parent), (Kind::Close, Some(3)));
        assert_eq!(d.lines[6].parent, Some(0), "a blank line inside");
        assert_eq!(d.lines[7].parent, Some(0));
        assert_eq!((d.lines[8].kind, d.lines[8].parent), (Kind::Close, Some(0)));
        assert_eq!(d.lines[9].parent, None, "a blank line between");
        assert_eq!(d.lines[10].kind, Kind::Plain);
        assert_eq!(d.lines[11].kind, Kind::Plain, "the note is no code");
        assert_eq!((d.lines[2].depth, d.lines[4].depth), (2, 2));
        assert_eq!(
            folded_tail(&d, 0),
            Some(("…}".to_string(), "  8 lines".to_string()))
        );
        assert_eq!(
            folded_tail(&d, 1),
            Some(("…".to_string(), "  1 line".to_string()))
        );
        // The same folding keys as JSON.
        let mut f = Folds::default();
        f.toggle(&d, 0);
        assert_eq!(f.visible(&d), [0, 9, 10, 11]);
        f.unfold_all();
        f.fold_depth(&d, 1);
        assert_eq!(f.folded, BTreeSet::from([1, 3]));
        f.unfold_all();
        f.cursor = 4;
        assert!(f.left(&d), "up to its block");
        assert_eq!(f.cursor, 3);
        assert!(f.left(&d), "which folds");
        assert!(f.folded.contains(&3));
        f.cursor = 10;
        assert!(!f.left(&d), "nothing to do: back");
        // Find sees the code and the note.
        assert_eq!(find(&d, "notes", false), [(11, 3..8)]);
        assert_eq!(find(&d, "();", false).len(), 3);
        assert_eq!(d.path(10), None, "no jq path in code");
    }

    #[test]
    fn python_blocks_end_where_the_indent_does() {
        let d = code_doc(
            "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n\t\tpass\nx = 1\n",
        );
        assert_eq!(d.lines[0].kind, open(5, 5));
        assert_eq!(d.lines[1].kind, open(2, 1));
        assert_eq!(d.lines[3].parent, Some(0), "between methods: the class's");
        assert_eq!(d.lines[4].kind, open(5, 1), "a tab is four");
        assert_eq!(d.lines[5].parent, Some(4));
        assert_eq!((d.lines[6].kind, d.lines[6].parent), (Kind::Plain, None));
        // `end`, `fi`, `done` close as `}` does; `endless` does not.
        let d = code_doc("if a; then\n  b\nfi\nwhile c; do\n  d\ndone\n");
        assert_eq!(d.lines[0].kind, open(2, 2));
        assert_eq!(d.lines[2].kind, Kind::Close);
        assert_eq!(d.lines[3].kind, open(5, 2));
        let d = code_doc("x:\n  y\nendless\n");
        assert_eq!(d.lines[0].kind, open(1, 1));
        assert_eq!(d.lines[2].kind, Kind::Plain);
        // Nothing indented: nothing to fold; an empty body is no trouble.
        let d = code_doc("a\nb\n");
        assert!(d.lines.iter().all(|l| l.kind == Kind::Plain));
        let d = Doc::code(Vec::new(), 3);
        assert_eq!((d.len(), d.code), (0, 0));
    }
}
