//! A reader for the YAML a helm values file is written in, enough to
//! find one mapping and read its scalar children: block mappings and
//! sequences (a sequence may sit at its key's indent), plain, single-
//! and double-quoted scalars (a quoted one may run over several lines),
//! literal and folded block scalars (`|`, `>`, with `-` / `+`), flow
//! collections (`{a: 1}`, `[a, b]`), comments, tags (dropped), anchors,
//! aliases and `<<` merges, and several documents (`---`).
//!
//! Scalars are kept as the text written (`'3017'` and `3017` are both
//! `3017`); env values are strings. `~` / `null` is [`Value::Null`].
//! No dependency: the YAML crates in reach are unmaintained (cargo
//! audit refuses them), and this subset is all the gitops files need.

use std::collections::HashMap;

/// A parsed node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Null,
    Scalar(String),
    /// Entries in file order; a key given twice keeps the last value.
    Map(Vec<(String, Value)>),
    Seq(Vec<Value>),
}

/// Why a file could not be read, and on which line (1-based).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YamlError {
    pub line: usize,
    pub msg: String,
}

impl std::fmt::Display for YamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for YamlError {}

type R<T> = Result<T, YamlError>;

#[derive(Clone, Debug)]
struct Line {
    /// 1-based line number in the file.
    no: usize,
    indent: usize,
    /// The content after the indent, comment cut, trailing space cut.
    text: String,
    /// The line as written (block scalars read this).
    raw: String,
    /// Blank or comment only.
    empty: bool,
}

/// Every document in `text`, in order.
pub fn parse(text: &str) -> R<Vec<Value>> {
    let mut docs: Vec<Vec<Line>> = vec![Vec::new()];
    for (i, raw) in text.lines().enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let t = raw.trim_end();
        if t == "---" || t.starts_with("--- ") || t == "..." {
            docs.push(Vec::new());
            // `--- value` on the marker line: rare in values files.
            if let Some(rest) = t.strip_prefix("--- ") {
                docs.last_mut().unwrap().push(line(i + 1, rest)?);
            }
            continue;
        }
        docs.last_mut().unwrap().push(line(i + 1, raw)?);
    }
    let mut out = Vec::new();
    for lines in docs {
        if lines.iter().all(|l| l.empty) {
            continue;
        }
        let mut p = Parser {
            lines,
            i: 0,
            anchors: HashMap::new(),
        };
        let v = p.block(0)?;
        p.skip();
        if let Some(l) = p.cur() {
            return Err(YamlError {
                line: l.no,
                msg: format!("unexpected `{}` (indentation?)", clip(&l.text)),
            });
        }
        out.push(v);
    }
    Ok(out)
}

fn line(no: usize, raw: &str) -> R<Line> {
    let indent = raw.len() - raw.trim_start_matches(' ').len();
    let rest = &raw[indent..];
    if rest.starts_with('\t') && !rest.trim().is_empty() {
        return Err(YamlError {
            line: no,
            msg: "a tab in the indentation (YAML indents with spaces)".into(),
        });
    }
    let text = strip_comment(rest).trim_end().to_string();
    Ok(Line {
        no,
        indent,
        empty: text.trim().is_empty(),
        text,
        raw: raw.to_string(),
    })
}

/// `s` without a trailing `# comment` (a `#` at the start or after a
/// space, outside quotes). A quote only opens a quoted scalar where one
/// can start, so `it's` in a plain value is not a quote.
fn strip_comment(s: &str) -> &str {
    let b = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(q) => {
                if c == b'\\' && q == b'"' {
                    i += 1;
                } else if c == q {
                    if q == b'\'' && b.get(i + 1) == Some(&b'\'') {
                        i += 1;
                    } else {
                        quote = None;
                    }
                }
            }
            None => {
                if c == b'#' && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') {
                    return &s[..i];
                }
                if (c == b'"' || c == b'\'') && token_start(b, i) {
                    quote = Some(c);
                }
            }
        }
        i += 1;
    }
    s
}

/// Whether a scalar may start at `i`: the first non-space before it is
/// nothing, `:`, `-`, `,`, `[`, `{` or `?`.
fn token_start(b: &[u8], i: usize) -> bool {
    let before = b[..i].iter().rev().find(|c| **c != b' ' && **c != b'\t');
    matches!(
        before,
        None | Some(b':') | Some(b'-') | Some(b',') | Some(b'[') | Some(b'{') | Some(b'?')
    )
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() > 40 {
        format!("{}…", s.chars().take(40).collect::<String>())
    } else {
        s.to_string()
    }
}

/// A sequence entry: `-` alone or `- ` and more.
fn is_seq_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// `key: rest` → `(key, rest)`, the key unquoted; `None` when the text
/// is not a mapping entry. The separator is the first `:` outside
/// quotes followed by a space or the end.
fn split_key(text: &str) -> Option<(String, &str)> {
    let b = text.as_bytes();
    if b.is_empty() || matches!(b[0], b'[' | b'{' | b'|' | b'>' | b'*' | b'&' | b'!') {
        return None;
    }
    if b[0] == b'"' || b[0] == b'\'' {
        let q = b[0];
        let mut i = 1;
        while i < b.len() {
            if b[i] == b'\\' && q == b'"' {
                i += 2;
                continue;
            }
            if b[i] == q {
                if q == b'\'' && b.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                break;
            }
            i += 1;
        }
        let after = text.get(i + 1..)?.trim_start();
        let rest = after.strip_prefix(':')?;
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        let key = unquote(&text[..=i.min(text.len() - 1)]);
        return Some((key, rest.trim()));
    }
    let mut from = 0;
    while let Some(off) = text[from..].find(':') {
        let at = from + off;
        let next = b.get(at + 1);
        if next.is_none() || next == Some(&b' ') {
            let key = text[..at].trim_end().to_string();
            if key.is_empty() {
                return None;
            }
            return Some((key, text[at + 1..].trim()));
        }
        from = at + 1;
    }
    None
}

/// `&anchor` and `!tag` taken off the front of a value.
fn take_props(mut rest: &str) -> (Option<String>, &str) {
    let mut anchor = None;
    loop {
        rest = rest.trim_start();
        if let Some(a) = rest.strip_prefix('&') {
            let end = a.find(' ').unwrap_or(a.len());
            anchor = Some(a[..end].to_string());
            rest = &a[end..];
        } else if rest.starts_with('!') {
            let end = rest.find(' ').unwrap_or(rest.len());
            rest = &rest[end..];
        } else {
            return (anchor, rest.trim());
        }
    }
}

/// A quoted scalar's text (`"…"` escapes, `'…'` with `''`); anything
/// else as it is.
fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return s[1..s.len() - 1].replace("''", "'");
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('0') => out.push('\0'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some(' ') => out.push(' '),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        Some(ch) => out.push(ch),
                        None => {
                            out.push_str("\\u");
                            out.push_str(&hex);
                        }
                    }
                }
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            }
        }
        return out;
    }
    s.to_string()
}

/// Whether a quoted scalar starting at `s[0]` is closed within `s`.
fn quote_closed(s: &str) -> bool {
    let b = s.as_bytes();
    let q = b[0];
    let mut i = 1;
    while i < b.len() {
        if b[i] == b'\\' && q == b'"' {
            i += 2;
            continue;
        }
        if b[i] == q {
            if q == b'\'' && b.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return true;
        }
        i += 1;
    }
    false
}

/// `[` / `{` minus `]` / `}` outside quotes.
fn depth(s: &str) -> i64 {
    let mut d = 0i64;
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '[' | '{' => d += 1,
                ']' | '}' => d -= 1,
                _ => {}
            },
        }
    }
    d
}

fn plain(s: &str) -> Value {
    match s.trim() {
        "~" | "null" | "Null" | "NULL" | "" => Value::Null,
        t => Value::Scalar(t.to_string()),
    }
}

struct Parser {
    lines: Vec<Line>,
    i: usize,
    anchors: HashMap<String, Value>,
}

impl Parser {
    fn skip(&mut self) {
        while self.i < self.lines.len() && self.lines[self.i].empty {
            self.i += 1;
        }
    }

    fn cur(&self) -> Option<&Line> {
        self.lines.get(self.i)
    }

    fn err(&self, msg: impl Into<String>) -> YamlError {
        YamlError {
            line: self.cur().or(self.lines.last()).map(|l| l.no).unwrap_or(1),
            msg: msg.into(),
        }
    }

    /// The node starting at the next significant line, which must be
    /// indented at least `min`; `Null` when there is none.
    fn block(&mut self, min: usize) -> R<Value> {
        self.skip();
        let Some(l) = self.cur() else {
            return Ok(Value::Null);
        };
        if l.indent < min {
            return Ok(Value::Null);
        }
        let (indent, text) = (l.indent, l.text.clone());
        if is_seq_item(&text) {
            self.seq(indent)
        } else if split_key(&text).is_some() {
            self.map(indent)
        } else {
            self.i += 1;
            // A scalar on its own line; continuation lines are deeper.
            self.inline(&text, indent + 1)
        }
    }

    fn map(&mut self, n: usize) -> R<Value> {
        let mut entries: Vec<(String, Value)> = Vec::new();
        loop {
            self.skip();
            let Some(l) = self.cur() else { break };
            if l.indent < n {
                break;
            }
            if l.indent > n {
                return Err(self.err(format!("unexpected indentation at `{}`", clip(&l.text))));
            }
            if is_seq_item(&l.text) {
                return Err(self.err("a list item where a `key:` was expected"));
            }
            let text = l.text.clone();
            let Some((key, rest)) = split_key(&text) else {
                return Err(self.err(format!("expected `key: value`, got `{}`", clip(&text))));
            };
            self.i += 1;
            let (anchor, rest) = take_props(rest);
            let value = if rest.is_empty() {
                self.skip();
                match self.cur() {
                    Some(nl) if nl.indent > n => self.block(n + 1)?,
                    Some(nl) if nl.indent == n && is_seq_item(&nl.text) => self.seq(n)?,
                    _ => Value::Null,
                }
            } else if rest.starts_with('|') || rest.starts_with('>') {
                self.block_scalar(n, rest)?
            } else {
                self.inline(rest, n + 1)?
            };
            if let Some(a) = anchor {
                self.anchors.insert(a, value.clone());
            }
            if key == "<<" {
                merge_into(&mut entries, &value);
            } else if let Some(e) = entries.iter_mut().find(|(k, _)| *k == key) {
                e.1 = value;
            } else {
                entries.push((key, value));
            }
        }
        Ok(Value::Map(entries))
    }

    fn seq(&mut self, n: usize) -> R<Value> {
        let mut items = Vec::new();
        loop {
            self.skip();
            let Some(l) = self.cur() else { break };
            if l.indent != n || !is_seq_item(&l.text) {
                if l.indent > n {
                    return Err(self.err(format!("unexpected indentation at `{}`", clip(&l.text))));
                }
                break;
            }
            let after = &l.text[1..];
            let content = after.trim_start();
            if content.is_empty() {
                self.i += 1;
                items.push(self.block(n + 1)?);
                continue;
            }
            // `- key: v` / `- scalar`: the content becomes a line of its
            // own at the column it starts in.
            let offset = 1 + (after.len() - content.len());
            let content = content.to_string();
            let line = &mut self.lines[self.i];
            line.indent = n + offset;
            line.text = content;
            items.push(self.block(n + 1)?);
        }
        Ok(Value::Seq(items))
    }

    /// A value written after `key:` (or alone): alias, quoted (maybe
    /// over several lines), flow, or plain (deeper lines continue it).
    fn inline(&mut self, rest: &str, cont_min: usize) -> R<Value> {
        let (anchor, rest) = take_props(rest);
        let v = if let Some(name) = rest.strip_prefix('*') {
            match self.anchors.get(name.trim()) {
                Some(v) => v.clone(),
                None => return Err(self.err(format!("alias `*{}` has no anchor", name.trim()))),
            }
        } else if rest.starts_with('"') || rest.starts_with('\'') {
            let mut text = rest.to_string();
            while !quote_closed(&text) {
                let Some(next) = self.lines.get(self.i) else {
                    return Err(self.err("a quoted value is never closed"));
                };
                let t = next.raw.trim();
                text.push(' ');
                text.push_str(t);
                self.i += 1;
            }
            Value::Scalar(unquote(&text))
        } else if rest.starts_with('{') || rest.starts_with('[') {
            let mut text = rest.to_string();
            while depth(&text) > 0 {
                let Some(next) = self.lines.get(self.i) else {
                    return Err(self.err("a `{` or `[` is never closed"));
                };
                text.push(' ');
                text.push_str(next.text.trim());
                self.i += 1;
            }
            let mut f = Flow {
                c: text.chars().collect(),
                i: 0,
            };
            let v = f.value().map_err(|m| self.err(m))?;
            f.ws();
            if f.i < f.c.len() {
                return Err(self.err(format!(
                    "unexpected `{}` after a flow value",
                    clip(&f.rest())
                )));
            }
            v
        } else {
            let mut text = rest.to_string();
            // Plain scalars fold over deeper lines that are not entries.
            loop {
                self.skip();
                let Some(next) = self.cur() else { break };
                if next.indent < cont_min
                    || split_key(&next.text).is_some()
                    || is_seq_item(&next.text)
                {
                    break;
                }
                text.push(' ');
                text.push_str(next.text.trim());
                self.i += 1;
            }
            plain(&text)
        };
        if let Some(a) = anchor {
            self.anchors.insert(a, v.clone());
        }
        Ok(v)
    }

    /// `|` / `>` with optional chomping (`-` / `+`) and indent digit;
    /// the lines below indented deeper than `n` (raw, comments kept).
    fn block_scalar(&mut self, n: usize, header: &str) -> R<Value> {
        let folded = header.starts_with('>');
        let chomp = if header.contains('-') {
            '-'
        } else if header.contains('+') {
            '+'
        } else {
            ' '
        };
        let explicit = header
            .chars()
            .find(|c| c.is_ascii_digit())
            .and_then(|c| c.to_digit(10))
            .map(|d| n + d as usize);
        let mut body: Vec<String> = Vec::new();
        let mut ind: Option<usize> = explicit;
        while let Some(l) = self.lines.get(self.i) {
            let raw = l.raw.as_str();
            if raw.trim().is_empty() {
                body.push(String::new());
                self.i += 1;
                continue;
            }
            let li = raw.len() - raw.trim_start_matches(' ').len();
            let want = *ind.get_or_insert(li);
            if li <= n || li < want {
                break;
            }
            body.push(raw[want..].to_string());
            self.i += 1;
        }
        // Trailing blank lines belong to the chomping, not the text.
        let mut trailing = 0;
        while body.last().is_some_and(|s| s.is_empty()) {
            body.pop();
            trailing += 1;
        }
        let mut text = if folded {
            let mut out = String::new();
            for (k, s) in body.iter().enumerate() {
                // A blank line is a line break; between two text lines
                // the break folds to a space.
                if k > 0 {
                    if s.is_empty() {
                        out.push('\n');
                    } else if !body[k - 1].is_empty() {
                        out.push(' ');
                    }
                }
                out.push_str(s);
            }
            out
        } else {
            body.join("\n")
        };
        match chomp {
            '-' => {}
            '+' => {
                text.push('\n');
                text.push_str(&"\n".repeat(trailing));
            }
            _ => {
                if !text.is_empty() {
                    text.push('\n');
                }
            }
        }
        Ok(Value::Scalar(text))
    }
}

/// A `<<` merge: the merged map's keys that the map does not have yet.
fn merge_into(entries: &mut Vec<(String, Value)>, v: &Value) {
    match v {
        Value::Map(m) => {
            for (k, val) in m {
                if !entries.iter().any(|(e, _)| e == k) {
                    entries.push((k.clone(), val.clone()));
                }
            }
        }
        Value::Seq(s) => s.iter().for_each(|x| merge_into(entries, x)),
        _ => {}
    }
}

/// The flow style: `{a: 1, b: [x, y]}`.
struct Flow {
    c: Vec<char>,
    i: usize,
}

impl Flow {
    fn ws(&mut self) {
        while self.i < self.c.len() && self.c[self.i].is_whitespace() {
            self.i += 1;
        }
    }

    fn rest(&self) -> String {
        self.c[self.i..].iter().collect()
    }

    fn value(&mut self) -> Result<Value, String> {
        self.ws();
        match self.c.get(self.i) {
            Some('{') => {
                self.i += 1;
                let mut m: Vec<(String, Value)> = Vec::new();
                loop {
                    self.ws();
                    if self.c.get(self.i) == Some(&'}') {
                        self.i += 1;
                        return Ok(Value::Map(m));
                    }
                    let key = match self.scalar(true)? {
                        Value::Scalar(s) => s,
                        _ => String::new(),
                    };
                    self.ws();
                    let v = if self.c.get(self.i) == Some(&':') {
                        self.i += 1;
                        self.value()?
                    } else {
                        Value::Null
                    };
                    m.push((key, v));
                    self.ws();
                    match self.c.get(self.i) {
                        Some(',') => self.i += 1,
                        Some('}') => {}
                        _ => return Err("a flow mapping needs `,` or `}`".into()),
                    }
                }
            }
            Some('[') => {
                self.i += 1;
                let mut s = Vec::new();
                loop {
                    self.ws();
                    if self.c.get(self.i) == Some(&']') {
                        self.i += 1;
                        return Ok(Value::Seq(s));
                    }
                    s.push(self.value()?);
                    self.ws();
                    match self.c.get(self.i) {
                        Some(',') => self.i += 1,
                        Some(']') => {}
                        _ => return Err("a flow sequence needs `,` or `]`".into()),
                    }
                }
            }
            _ => self.scalar(false),
        }
    }

    fn scalar(&mut self, key: bool) -> Result<Value, String> {
        self.ws();
        match self.c.get(self.i).copied() {
            Some(q @ ('"' | '\'')) => {
                let start = self.i;
                self.i += 1;
                while self.i < self.c.len() {
                    let ch = self.c[self.i];
                    if ch == '\\' && q == '"' {
                        self.i += 2;
                        continue;
                    }
                    if ch == q {
                        if q == '\'' && self.c.get(self.i + 1) == Some(&'\'') {
                            self.i += 2;
                            continue;
                        }
                        self.i += 1;
                        let s: String = self.c[start..self.i].iter().collect();
                        return Ok(Value::Scalar(unquote(&s)));
                    }
                    self.i += 1;
                }
                Err("a quoted value is never closed".into())
            }
            None => Err("a flow value ends early".into()),
            _ => {
                let start = self.i;
                while self.i < self.c.len() {
                    let ch = self.c[self.i];
                    if matches!(ch, ',' | ']' | '}') {
                        break;
                    }
                    if key
                        && ch == ':'
                        && self
                            .c
                            .get(self.i + 1)
                            .is_none_or(|n| n.is_whitespace() || matches!(n, ',' | '}'))
                    {
                        break;
                    }
                    self.i += 1;
                }
                let s: String = self.c[start..self.i].iter().collect();
                Ok(plain(&s))
            }
        }
    }
}

/// Every node under a mapping key named `name` (any case), with its
/// dotted path (`pike.config.environmentVars`, a list item as `[i]`).
/// A match is not searched further.
pub fn find_key<'a>(v: &'a Value, name: &str) -> Vec<(String, &'a Value)> {
    let mut out = Vec::new();
    walk(v, name, String::new(), &mut out);
    out
}

fn walk<'a>(v: &'a Value, name: &str, path: String, out: &mut Vec<(String, &'a Value)>) {
    match v {
        Value::Map(m) => {
            for (k, child) in m {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                if k.eq_ignore_ascii_case(name) {
                    out.push((p, child));
                } else {
                    walk(child, name, p, out);
                }
            }
        }
        Value::Seq(s) => {
            for (i, child) in s.iter().enumerate() {
                walk(child, name, format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// The node at a dotted path, each step matched in any case; `[i]`
/// picks a list item (`a.b[0].c`).
pub fn at_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        let (name, idx) = match part.find('[') {
            Some(b) => (&part[..b], Some(&part[b..])),
            None => (part, None),
        };
        if !name.is_empty() {
            cur = match cur {
                Value::Map(m) => &m.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))?.1,
                _ => return None,
            };
        }
        if let Some(mut idx) = idx {
            while let Some(r) = idx.strip_prefix('[') {
                let end = r.find(']')?;
                let n: usize = r[..end].trim().parse().ok()?;
                cur = match cur {
                    Value::Seq(s) => s.get(n)?,
                    _ => return None,
                };
                idx = &r[end + 1..];
            }
        }
    }
    Some(cur)
}

/// An env mapping's pairs: `KEY: value` entries (a null value is
/// `None`, an unset), or a Kubernetes-style list of `{name, value}`.
/// Entries that are not plain values come back by key in the second
/// list (skipped).
pub fn env_pairs(v: &Value) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let mut pairs = Vec::new();
    let mut skipped = Vec::new();
    match v {
        Value::Map(m) => {
            for (k, val) in m {
                match val {
                    Value::Scalar(s) => pairs.push((k.clone(), Some(s.clone()))),
                    Value::Null => pairs.push((k.clone(), None)),
                    _ => skipped.push(k.clone()),
                }
            }
        }
        Value::Seq(s) => {
            for item in s {
                let name = at_path(item, "name").and_then(|n| match n {
                    Value::Scalar(s) => Some(s.clone()),
                    _ => None,
                });
                match (name, at_path(item, "value")) {
                    (Some(n), Some(Value::Scalar(s))) => pairs.push((n, Some(s.clone()))),
                    (Some(n), Some(Value::Null)) => pairs.push((n, None)),
                    (Some(n), _) => skipped.push(n),
                    (None, _) => skipped.push("(a list item without `name`)".into()),
                }
            }
        }
        _ => {}
    }
    (pairs, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Value {
        let mut d = parse(text).unwrap();
        assert_eq!(d.len(), 1, "{d:?}");
        d.remove(0)
    }

    fn s(v: &str) -> Value {
        Value::Scalar(v.into())
    }

    #[test]
    fn nested_maps_quotes_and_comments() {
        let v = one(
            "# top\nwidget:\n  config:\n    environmentVars:\n      SVC_PORT: '3017'   # the port\n      SVC_BASE_URL: https://svc.example.test/a#b\n      SVC_RETRY_ON: \"502,503,504\"\n      SVC_DEBUG: false\n      SVC_EMPTY: ''\n      SVC_NOTE: it's fine # comment\n      SVC_NULL: ~\n",
        );
        let found = find_key(&v, "ENVIRONMENTVARS");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "widget.config.environmentVars");
        let (pairs, skipped) = env_pairs(found[0].1);
        assert!(skipped.is_empty());
        assert_eq!(
            pairs,
            vec![
                ("SVC_PORT".into(), Some("3017".into())),
                (
                    "SVC_BASE_URL".into(),
                    Some("https://svc.example.test/a#b".into())
                ),
                ("SVC_RETRY_ON".into(), Some("502,503,504".into())),
                ("SVC_DEBUG".into(), Some("false".into())),
                ("SVC_EMPTY".into(), Some(String::new())),
                ("SVC_NOTE".into(), Some("it's fine".into())),
                ("SVC_NULL".into(), None),
            ]
        );
    }

    #[test]
    fn sequences_at_and_below_their_key_and_items_with_maps() {
        let v = one(
            "a:\n- x\n- y: 1\n  z: 2\nb:\n  - [1, 2]\n  - {k: v, 'q': \"w\"}\n  -\n    deep: 3\n",
        );
        assert_eq!(
            at_path(&v, "a").unwrap(),
            &Value::Seq(vec![
                s("x"),
                Value::Map(vec![("y".into(), s("1")), ("z".into(), s("2"))])
            ])
        );
        assert_eq!(
            at_path(&v, "b[0]").unwrap(),
            &Value::Seq(vec![s("1"), s("2")])
        );
        assert_eq!(at_path(&v, "b[1].q").unwrap(), &s("w"));
        assert_eq!(at_path(&v, "B[2].DEEP").unwrap(), &s("3"));
    }

    #[test]
    fn block_scalars_multiline_quotes_and_plain_folding() {
        let v = one(
            "lit: |\n  one\n  # not a comment\n\n  two\nfold: >-\n  a\n  b\n\n  c\nq: \"x\n  y\"\nplain: first\n  second\nnext: 1\n",
        );
        assert_eq!(
            at_path(&v, "lit").unwrap(),
            &s("one\n# not a comment\n\ntwo\n")
        );
        assert_eq!(at_path(&v, "fold").unwrap(), &s("a b\nc"));
        assert_eq!(at_path(&v, "q").unwrap(), &s("x y"));
        assert_eq!(at_path(&v, "plain").unwrap(), &s("first second"));
        assert_eq!(at_path(&v, "next").unwrap(), &s("1"));
    }

    #[test]
    fn anchors_aliases_merges_tags_and_documents() {
        let docs = parse(
            "base: &b\n  A: '1'\n  B: two\nother:\n  <<: *b\n  B: three\n  C: !!str 4\n  D: *x\n",
        );
        assert!(docs.is_err(), "an alias without an anchor is named");
        let v = one("base: &b\n  A: '1'\n  B: two\nother:\n  <<: *b\n  B: three\n  C: !!str 4\n");
        assert_eq!(
            at_path(&v, "other").unwrap(),
            &Value::Map(vec![
                ("A".into(), s("1")),
                ("B".into(), s("three")),
                ("C".into(), s("4")),
            ])
        );
        let docs = parse("a: 1\n---\nb: 2\n...\n").unwrap();
        assert_eq!(docs.len(), 2);
    }

    #[test]
    fn flow_maps_and_kubernetes_style_lists_give_pairs() {
        let v = one(
            "env: {A: '1', B: \"x,y\", C: plain}\nlist:\n  - name: K\n    value: v\n  - name: S\n    valueFrom:\n      secretKeyRef: {name: s, key: k}\n",
        );
        let (pairs, _) = env_pairs(at_path(&v, "env").unwrap());
        assert_eq!(
            pairs,
            vec![
                ("A".into(), Some("1".into())),
                ("B".into(), Some("x,y".into())),
                ("C".into(), Some("plain".into())),
            ]
        );
        let (pairs, skipped) = env_pairs(at_path(&v, "list").unwrap());
        assert_eq!(pairs, vec![("K".into(), Some("v".into()))]);
        assert_eq!(skipped, vec!["S".to_string()]);
    }

    #[test]
    fn errors_name_the_line() {
        let e = parse("a:\n  b: 1\n   c: 2\n").unwrap_err();
        assert_eq!(e.line, 3, "{e}");
        let e = parse("a:\n\tb: 1\n").unwrap_err();
        assert!(e.msg.contains("tab"), "{e}");
        let e = parse("a: \"open\n").unwrap_err();
        assert!(e.msg.contains("never closed"), "{e}");
        // An empty file is no documents, not an error.
        assert!(parse("# only a comment\n\n").unwrap().is_empty());
    }

    #[test]
    fn quoted_keys_and_colons_in_values() {
        let v = one("\"a.b\": 1\n'c': x:y\nurl: http://h:8080/p\n");
        assert_eq!(at_path(&v, "url").unwrap(), &s("http://h:8080/p"));
        assert_eq!(at_path(&v, "c").unwrap(), &s("x:y"));
        match &v {
            Value::Map(m) => assert_eq!(m[0].0, "a.b"),
            _ => panic!(),
        }
    }
}
