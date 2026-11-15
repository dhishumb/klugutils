//! Declarations in source text: a regex per language, line-oriented,
//! one pass, nested one level (a method under its class / impl / trait /
//! module, a stage under its stage).
//!
//! Ends: brace languages match braces from the declaration (strings and
//! comments skipped, naively), Python by indentation, shell functions by
//! the closing `}` at the function's indent, SQL statements by `;`. A
//! symbol's `end` never passes the next declaration at the same depth,
//! and a child's never passes its parent's. Doc: the contiguous comment
//! lines right above (attributes / decorators in between are part of
//! the symbol), or a Python docstring.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// A language the scanner reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Python,
    /// TypeScript and JavaScript (`ts tsx js jsx mjs cjs`).
    TypeScript,
    Rust,
    Go,
    /// Groovy, `Jenkinsfile` included.
    Groovy,
    /// `sh`, `bash`, `zsh`.
    Shell,
    Sql,
}

/// The scanner's language for `path`, by extension (or the name
/// `Jenkinsfile`).
pub fn lang_of(path: &Path) -> Option<Lang> {
    let name = path.file_name()?.to_str()?;
    if name == "Jenkinsfile" || name.starts_with("Jenkinsfile.") || name.ends_with(".jenkinsfile") {
        return Some(Lang::Groovy);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "py" => Lang::Python,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Lang::TypeScript,
        "rs" => Lang::Rust,
        "go" => Lang::Go,
        "groovy" => Lang::Groovy,
        "sh" | "bash" | "zsh" => Lang::Shell,
        "sql" => Lang::Sql,
        _ => return None,
    })
}

/// What a symbol declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Trait,
    Impl,
    Type,
    Const,
    Module,
    Interface,
    Stage,
    Table,
    Other,
}

impl SymbolKind {
    /// The lowercase name (`function`, `method`, ...), as stored.
    pub fn as_str(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Method => "method",
            SymbolKind::Class => "class",
            SymbolKind::Struct => "struct",
            SymbolKind::Enum => "enum",
            SymbolKind::Trait => "trait",
            SymbolKind::Impl => "impl",
            SymbolKind::Type => "type",
            SymbolKind::Const => "const",
            SymbolKind::Module => "module",
            SymbolKind::Interface => "interface",
            SymbolKind::Stage => "stage",
            SymbolKind::Table => "table",
            SymbolKind::Other => "other",
        }
    }
}

impl std::fmt::Display for SymbolKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    /// The canonical root.
    pub repo: String,
    /// Repo-relative.
    pub path: String,
    /// `find`.
    pub name: String,
    /// `UserRepo.find` (parent.name, depth <= 2); `impl X for Y` for an
    /// impl block.
    pub qualname: String,
    pub kind: SymbolKind,
    /// 1-based, inclusive; the doc lines are included in `start`.
    pub start: u32,
    pub end: u32,
    /// The declaration line(s) up to `:` / `{` / `=`, whitespace
    /// collapsed, <= 200 chars.
    pub signature: String,
    /// The doc comment / docstring, <= 400 chars.
    pub doc: String,
    /// 1 at the top of the file, 2 under a parent.
    #[serde(default = "one")]
    pub depth: u8,
}

fn one() -> u8 {
    1
}

const MAX_SIGNATURE: usize = 200;
const MAX_DOC: usize = 400;

/// How a declaration's end is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndBy {
    /// A `{ }` block (or a `;` before any brace); gives up after a few
    /// lines with neither.
    Block,
    /// An expression: ends at the line where brackets balance and the
    /// text does not continue.
    Expr,
    /// Python: the first later line at the same or a lower indent.
    Indent,
    /// Shell: the `}` at the function's indent.
    ShellBrace,
    /// SQL: the `;`.
    Semicolon,
}

struct Decl {
    kind: SymbolKind,
    name: String,
    /// Set when the qualname is not `parent.name` / `name`.
    qualname: Option<String>,
    /// What children are qualified by (an impl's self type).
    child_prefix: Option<String>,
    end_by: EndBy,
    container: bool,
}

impl Decl {
    fn new(kind: SymbolKind, name: &str, end_by: EndBy) -> Self {
        Self {
            kind,
            name: name.to_string(),
            qualname: None,
            child_prefix: None,
            end_by,
            container: false,
        }
    }
    fn container(mut self) -> Self {
        self.container = true;
        self
    }
}

struct Raw {
    kind: SymbolKind,
    name: String,
    qualname: String,
    child_prefix: String,
    depth: u8,
    decl: usize,
    start: usize,
    end: usize,
    indent: usize,
    container: bool,
    parent: Option<usize>,
    signature: String,
    doc: String,
}

/// Every declaration in `text` (`path` relative to `repo`), in order of
/// their declaration line.
pub fn scan(repo: &str, path: &str, text: &str, lang: Lang) -> Vec<Symbol> {
    let raw: Vec<&str> = text.lines().collect();
    if raw.is_empty() {
        return Vec::new();
    }
    let (masked, in_code) = mask(&raw, lang);
    let mut out: Vec<Raw> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();

    for i in 0..raw.len() {
        if !in_code[i] || raw[i].trim().is_empty() {
            continue;
        }
        while let Some(&top) = stack.last() {
            if out[top].end < i {
                stack.pop();
            } else {
                break;
            }
        }
        let ind = indent(raw[i]);
        // A declaration at or left of an open symbol's indent cannot be
        // inside it: that symbol ended (its brace match ran over).
        if lang != Lang::Sql && lang != Lang::Shell {
            let parent_ctx = stack.last().map(|&t| &out[t]);
            if parent_ctx.is_some_and(|p| ind <= p.indent) && decl_at(lang, raw[i], None).is_some()
            {
                while let Some(&top) = stack.last() {
                    if out[top].indent >= ind {
                        out[top].end = out[top].end.min(i.saturating_sub(1)).max(out[top].decl);
                        stack.pop();
                    } else {
                        break;
                    }
                }
            }
        }
        let parent = stack.last().copied();
        let Some(d) = decl_at(lang, raw[i], parent.map(|p| &out[p])) else {
            continue;
        };
        let depth = match parent {
            None => 1,
            Some(p) if out[p].depth == 1 && out[p].container && ind > out[p].indent => 2,
            // Nested in a function, or deeper than two levels.
            Some(_) => continue,
        };
        let kind = match (parent.map(|p| out[p].kind), d.kind) {
            (
                Some(SymbolKind::Class | SymbolKind::Impl | SymbolKind::Trait),
                SymbolKind::Function,
            ) => SymbolKind::Method,
            (_, k) => k,
        };
        let qualname = match (&d.qualname, parent) {
            (Some(q), _) => q.clone(),
            (None, Some(p)) => format!("{}.{}", out[p].child_prefix, d.name),
            (None, None) => d.name.clone(),
        };
        let (end, header_end) = end_of(d.end_by, &raw, &masked, &in_code, i);
        let floor = parent.map(|p| out[p].decl + 1).unwrap_or(0);
        let (start, mut doc) = doc_above(lang, &raw, i, floor);
        if lang == Lang::Python
            && let Some(ds) = docstring(&raw, header_end, end)
        {
            doc = ds;
        }
        let signature = signature(lang, kind, d.end_by, &raw, &masked, i, header_end);
        let child_prefix = d.child_prefix.clone().unwrap_or_else(|| qualname.clone());
        out.push(Raw {
            kind,
            name: d.name,
            qualname,
            child_prefix,
            depth,
            decl: i,
            start,
            end: end.max(i),
            indent: ind,
            container: d.container,
            parent,
            signature,
            doc,
        });
        stack.push(out.len() - 1);
    }

    clamp(&mut out, &raw);
    out.into_iter()
        .map(|r| Symbol {
            repo: repo.to_string(),
            path: path.to_string(),
            name: r.name,
            qualname: r.qualname,
            kind: r.kind,
            start: r.start as u32 + 1,
            end: r.end as u32 + 1,
            signature: r.signature,
            doc: r.doc,
            depth: r.depth,
        })
        .collect()
}

/// End never passes the next declaration at the same depth (its doc
/// included), a child's never passes its parent's, and trailing blank
/// lines are not part of a symbol.
fn clamp(out: &mut [Raw], raw: &[&str]) {
    let n = out.len();
    for i in 0..n {
        let next =
            (i + 1..n).find(|&j| out[j].depth == out[i].depth && out[j].parent == out[i].parent);
        let mut end = out[i].end;
        if let Some(j) = next {
            end = end.min(out[j].start.saturating_sub(1));
        }
        if out[i].depth == 2
            && let Some(p) = out[i].parent
        {
            end = end.min(out[p].end);
        }
        // A depth-1 symbol's next sibling may come after children whose
        // parent it is not: never let it pass any later depth-1 start.
        if out[i].depth == 1
            && let Some(j) = (i + 1..n).find(|&j| out[j].depth == 1)
        {
            end = end.min(out[j].start.saturating_sub(1));
        }
        let decl = out[i].decl;
        let mut end = end.max(decl);
        while end > decl && raw[end].trim().is_empty() {
            end -= 1;
        }
        out[i].end = end;
    }
    // A child its (clamped) parent no longer covers stands alone.
    for i in 0..n {
        if let Some(p) = out[i].parent
            && out[i].decl > out[p].end
        {
            out[i].depth = 1;
            out[i].parent = None;
            out[i].qualname = out[i].name.clone();
        }
    }
}

fn indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

// -- masking ---------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Code,
    Block,
    Backtick,
    Triple(char),
    Dollar,
}

/// Each line with strings and comments blanked (same char count), and
/// whether the line starts outside a multi-line string or comment.
fn mask(raw: &[&str], lang: Lang) -> (Vec<String>, Vec<bool>) {
    let mut st = State::Code;
    let mut out = Vec::with_capacity(raw.len());
    let mut starts = Vec::with_capacity(raw.len());
    let line_comment: &[&str] = match lang {
        Lang::Python | Lang::Shell => &["#"],
        Lang::Sql => &["--"],
        _ => &["//"],
    };
    let block_comments = !matches!(lang, Lang::Python | Lang::Shell);
    for line in raw {
        starts.push(st == State::Code);
        let cs: Vec<char> = line.chars().collect();
        let mut m = String::with_capacity(line.len());
        let mut i = 0;
        let at = |i: usize, s: &str| {
            let mut k = i;
            for c in s.chars() {
                if cs.get(k) != Some(&c) {
                    return false;
                }
                k += 1;
            }
            true
        };
        while i < cs.len() {
            let c = cs[i];
            match st {
                State::Block => {
                    if at(i, "*/") {
                        st = State::Code;
                        m.push_str("  ");
                        i += 2;
                    } else {
                        m.push(' ');
                        i += 1;
                    }
                    continue;
                }
                State::Backtick => {
                    if c == '\\' {
                        m.push_str(if i + 1 < cs.len() { "  " } else { " " });
                        i += 2;
                        continue;
                    }
                    if c == '`' {
                        st = State::Code;
                    }
                    m.push(' ');
                    i += 1;
                    continue;
                }
                State::Triple(q) => {
                    let close: String = [q, q, q].iter().collect();
                    if at(i, &close) {
                        st = State::Code;
                        m.push_str("   ");
                        i += 3;
                    } else {
                        m.push(' ');
                        i += 1;
                    }
                    continue;
                }
                State::Dollar => {
                    if at(i, "$$") {
                        st = State::Code;
                        m.push_str("  ");
                        i += 2;
                    } else {
                        m.push(' ');
                        i += 1;
                    }
                    continue;
                }
                State::Code => {}
            }
            if line_comment.iter().any(|lc| at(i, lc))
                && (lang != Lang::Shell || i == 0 || cs[i - 1].is_whitespace())
            {
                break;
            }
            if block_comments && at(i, "/*") {
                st = State::Block;
                m.push_str("  ");
                i += 2;
                continue;
            }
            if matches!(lang, Lang::Python | Lang::Groovy) && (at(i, "\"\"\"") || at(i, "'''")) {
                st = State::Triple(c);
                m.push_str("   ");
                i += 3;
                continue;
            }
            if lang == Lang::Sql && at(i, "$$") {
                st = State::Dollar;
                m.push_str("  ");
                i += 2;
                continue;
            }
            if c == '`' && matches!(lang, Lang::TypeScript | Lang::Go) {
                st = State::Backtick;
                m.push(' ');
                i += 1;
                continue;
            }
            let quote =
                c == '"' || (c == '\'' && !(lang == Lang::Rust && !rust_char_literal(&cs, i)));
            if quote {
                // A line-local string.
                m.push(' ');
                i += 1;
                while i < cs.len() && cs[i] != c {
                    let skip = if cs[i] == '\\' && lang != Lang::Sql {
                        2
                    } else {
                        1
                    };
                    for _ in 0..skip.min(cs.len() - i) {
                        m.push(' ');
                    }
                    i += skip;
                }
                if i < cs.len() {
                    m.push(' ');
                    i += 1;
                }
                continue;
            }
            m.push(c);
            i += 1;
        }
        // Keep the char count (a comment's tail blanked).
        let have = m.chars().count();
        for _ in have..cs.len() {
            m.push(' ');
        }
        out.push(m);
    }
    (out, starts)
}

/// `'x'` / `'\n'` / `'\u{..}'`, not a lifetime `'a`.
fn rust_char_literal(cs: &[char], i: usize) -> bool {
    match cs.get(i + 1) {
        Some('\\') => (i + 3..(i + 12).min(cs.len())).any(|k| cs[k] == '\''),
        Some(_) => cs.get(i + 2) == Some(&'\''),
        None => false,
    }
}

// -- ends ------------------------------------------------------------

/// `(end, header_end)`, 0-based: where the symbol ends, and where its
/// declaration (the signature) does.
fn end_of(
    by: EndBy,
    raw: &[&str],
    masked: &[String],
    in_code: &[bool],
    from: usize,
) -> (usize, usize) {
    let n = raw.len();
    let (end, header) = match by {
        EndBy::Block | EndBy::Expr => {
            let e = brace_end(masked, from, by == EndBy::Expr);
            (e, header_line(masked, from).min(e))
        }
        EndBy::Indent => {
            let base = indent(raw[from]);
            let mut depth = 0i32;
            let mut hdr = n - 1;
            for (j, line) in masked.iter().enumerate().skip(from) {
                for c in line.chars() {
                    match c {
                        '(' | '[' | '{' => depth += 1,
                        ')' | ']' | '}' => depth -= 1,
                        _ => {}
                    }
                }
                if depth <= 0 {
                    hdr = j;
                    break;
                }
            }
            let mut last = hdr;
            for j in hdr + 1..n {
                let t = raw[j].trim();
                if t.is_empty() {
                    continue;
                }
                if !in_code[j] {
                    last = j;
                    continue;
                }
                if t.starts_with('#') {
                    continue;
                }
                if indent(raw[j]) <= base {
                    break;
                }
                last = j;
            }
            (last, hdr)
        }
        EndBy::ShellBrace => {
            let m = &masked[from];
            if let Some(o) = m.find('{')
                && m[o..].contains('}')
            {
                return (from, from);
            }
            let base = indent(raw[from]);
            for j in from + 1..n {
                if raw[j].trim_start().starts_with('}') && indent(raw[j]) <= base {
                    return (j, from);
                }
            }
            (brace_end(masked, from, false), from)
        }
        EndBy::Semicolon => {
            for (j, line) in masked.iter().enumerate().skip(from) {
                if line.contains(';') {
                    return (j, from);
                }
            }
            (n - 1, from)
        }
    };
    (end, header.min(end))
}

/// Brace match from `from`: the line where the first `{` closes, or a
/// `;` at depth 0 before any brace. An expression with neither ends
/// where its brackets balance and the text does not continue; a block
/// with neither gives up after eight lines (the declaration line).
fn brace_end(masked: &[String], from: usize, expr: bool) -> usize {
    let mut depth = 0i32;
    let mut paren = 0i32;
    let mut opened = false;
    for j in from..masked.len() {
        for c in masked[j].chars() {
            match c {
                '(' | '[' => paren += 1,
                ')' | ']' => paren = (paren - 1).max(0),
                '{' => {
                    depth += 1;
                    opened = true;
                }
                '}' => {
                    depth -= 1;
                    if depth <= 0 {
                        return j;
                    }
                }
                ';' if depth == 0 && paren == 0 => return j,
                _ => {}
            }
        }
        if !opened && paren == 0 {
            if expr {
                let t = masked[j].trim_end();
                let next_continues = masked
                    .iter()
                    .skip(j + 1)
                    .find(|l| !l.trim().is_empty())
                    .is_some_and(|l| {
                        let l = l.trim_start();
                        [".", "?", ":", "|", "&", "+", "=>"]
                            .iter()
                            .any(|p| l.starts_with(p))
                    });
                if !continues(t) && !next_continues {
                    return j;
                }
            } else if j - from >= 8 {
                return from;
            }
        }
    }
    masked.len() - 1
}

fn continues(t: &str) -> bool {
    t.ends_with("=>")
        || t.chars()
            .last()
            .is_some_and(|c| "=,([{|&+-*/?:.<".contains(c))
}

/// The line where a brace declaration's header ends (its `{` or `;`).
fn header_line(masked: &[String], from: usize) -> usize {
    let mut paren = 0i32;
    for (j, line) in masked.iter().enumerate().skip(from).take(6) {
        for c in line.chars() {
            match c {
                '(' | '[' => paren += 1,
                ')' | ']' => paren = (paren - 1).max(0),
                '{' | ';' if paren == 0 => return j,
                _ => {}
            }
        }
    }
    from
}

// -- doc and signature -------------------------------------------------

/// `(start, doc)`: the first line of the contiguous comment /
/// attribute block right above `decl` (not above `floor`), and the
/// comment text.
fn doc_above(lang: Lang, raw: &[&str], decl: usize, floor: usize) -> (usize, String) {
    let mut start = decl;
    let mut docs: Vec<String> = Vec::new();
    let mut j = decl;
    while j > floor {
        let t = raw[j - 1].trim();
        if t.is_empty() {
            break;
        }
        if let Some(text) = comment_text(lang, t) {
            docs.push(text);
        } else if !is_attribute(lang, t) {
            break;
        }
        start = j - 1;
        j -= 1;
    }
    docs.reverse();
    (start, cap(&collapse(&docs.join(" ")), MAX_DOC))
}

fn comment_text(lang: Lang, t: &str) -> Option<String> {
    let markers: &[&str] = match lang {
        Lang::Python | Lang::Shell => {
            if t.starts_with("#!") {
                return None;
            }
            &["#"]
        }
        Lang::Sql => &["--"],
        _ => &["///", "//!", "//", "/**", "/*", "*/", "*"],
    };
    let m = markers.iter().find(|m| t.starts_with(**m))?;
    let body = t[m.len()..].trim();
    let body = body.strip_suffix("*/").unwrap_or(body).trim();
    Some(body.trim_start_matches('*').trim().to_string())
}

fn is_attribute(lang: Lang, t: &str) -> bool {
    match lang {
        Lang::Rust => t.starts_with("#["),
        Lang::Python | Lang::TypeScript | Lang::Groovy => t.starts_with('@'),
        _ => false,
    }
}

/// A Python docstring: the first statement after the header.
fn docstring(raw: &[&str], header_end: usize, end: usize) -> Option<String> {
    let first = (header_end + 1..=end).find(|&j| !raw[j].trim().is_empty())?;
    let t = raw[first].trim();
    let t = t
        .strip_prefix('r')
        .or_else(|| t.strip_prefix('u'))
        .unwrap_or(t);
    let q = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| t.starts_with(q))?;
    let mut body = String::from(&t[q.len()..]);
    if let Some(k) = body.find(q) {
        body.truncate(k);
        return Some(cap(&collapse(&body), MAX_DOC));
    }
    for line in raw.iter().take(end + 1).skip(first + 1) {
        if let Some(k) = line.find(q) {
            body.push(' ');
            body.push_str(&line[..k]);
            break;
        }
        body.push(' ');
        body.push_str(line);
        if body.len() > MAX_DOC * 2 {
            break;
        }
    }
    Some(cap(&collapse(&body), MAX_DOC))
}

/// The declaration text up to its block (`:` in Python, `{` in brace
/// languages), or up to `=` for a type / constant.
fn signature(
    lang: Lang,
    kind: SymbolKind,
    by: EndBy,
    raw: &[&str],
    masked: &[String],
    decl: usize,
    header_end: usize,
) -> String {
    let last = header_end.max(decl).min(decl + 5).min(raw.len() - 1);
    let cut_eq = matches!(kind, SymbolKind::Type | SymbolKind::Const);
    let mut out = String::new();
    let mut paren = 0i32;
    'lines: for j in decl..=last {
        let rc: Vec<char> = raw[j].chars().collect();
        let mc: Vec<char> = masked[j].chars().collect();
        if j > decl {
            out.push(' ');
        }
        for (k, &c) in mc.iter().enumerate() {
            if paren == 0 {
                let prev = if k > 0 { mc[k - 1] } else { ' ' };
                let next = mc.get(k + 1).copied().unwrap_or(' ');
                let stop = match (lang, c) {
                    (Lang::Python, ':') => by == EndBy::Indent && !cut_eq,
                    (Lang::Python, '=') => cut_eq && next != '=' && !"=!<>".contains(prev),
                    (_, '{') => true,
                    (_, ';') => true,
                    (_, '=') => cut_eq && next != '>' && next != '=' && !"=!<>".contains(prev),
                    (Lang::Sql, '(') => true,
                    _ => false,
                };
                if stop {
                    break 'lines;
                }
            }
            match c {
                '(' | '[' => paren += 1,
                ')' | ']' => paren = (paren - 1).max(0),
                _ => {}
            }
            if let Some(&r) = rc.get(k) {
                out.push(r);
            }
        }
        if lang == Lang::Sql {
            break;
        }
    }
    cap(&collapse(&out), MAX_SIGNATURE)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cap(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

// -- declarations ------------------------------------------------------

struct Patterns {
    py_def: Regex,
    py_class: Regex,
    py_const: Regex,
    ts_function: Regex,
    ts_class: Regex,
    ts_interface: Regex,
    ts_type: Regex,
    ts_enum: Regex,
    ts_var: Regex,
    ts_exports: Regex,
    ts_method: Regex,
    ts_prop_arrow: Regex,
    rs_fn: Regex,
    rs_struct: Regex,
    rs_enum: Regex,
    rs_trait: Regex,
    rs_impl: Regex,
    rs_type: Regex,
    rs_const: Regex,
    rs_mod: Regex,
    rs_macro: Regex,
    go_method: Regex,
    go_func: Regex,
    go_type: Regex,
    gv_stage: Regex,
    gv_class: Regex,
    gv_def: Regex,
    sh_function: Regex,
    sh_paren: Regex,
    sql_create: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let r = |s: &str| Regex::new(s).expect("symbol pattern");
        let vis = r"(?:pub(?:\s*\([^)]*\))?\s+)?";
        Patterns {
            py_def: r(r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)"),
            py_class: r(r"^\s*class\s+([A-Za-z_]\w*)"),
            py_const: r(r"^([A-Z][A-Z0-9_]*)\s*(?::[^=]*)?=(?:[^=]|$)"),
            ts_function: r(
                r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)",
            ),
            ts_class: r(
                r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)",
            ),
            ts_interface: r(r"^\s*(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][\w$]*)"),
            ts_type: r(r"^\s*(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][\w$]*)\s*(?:<.*>)?\s*="),
            ts_enum: r(r"^\s*(?:export\s+)?(?:declare\s+)?(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)"),
            ts_var: r(
                r"^\s*(?:export\s+)?(?:default\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(.*)$",
            ),
            ts_exports: r(r"^\s*(?:module\.)?exports\.([A-Za-z_$][\w$]*)\s*=\s*(.*)$"),
            ts_method: r(
                r"^\s+(?:(?:public|private|protected|static|readonly|async|override|abstract|declare|get|set)\s+)*\*?\s*(#?[A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*\(",
            ),
            ts_prop_arrow: r(
                r"^\s+(?:(?:public|private|protected|static|readonly|override)\s+)*(#?[A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*(?::[^=]+)?=>",
            ),
            rs_fn: r(&format!(
                r#"^\s*{vis}(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+(?:"[^"]*"\s+)?)?fn\s+([A-Za-z_]\w*)"#
            )),
            rs_struct: r(&format!(r"^\s*{vis}(?:struct|union)\s+([A-Za-z_]\w*)")),
            rs_enum: r(&format!(r"^\s*{vis}enum\s+([A-Za-z_]\w*)")),
            rs_trait: r(&format!(r"^\s*{vis}(?:unsafe\s+)?(?:auto\s+)?trait\s+([A-Za-z_]\w*)")),
            rs_impl: r(r"^\s*(?:unsafe\s+)?impl\b(.*)$"),
            rs_type: r(&format!(r"^\s*{vis}type\s+([A-Za-z_]\w*)")),
            rs_const: r(&format!(r"^\s*{vis}(?:const|static)\s+(?:mut\s+)?([A-Za-z_]\w*)\s*:")),
            rs_mod: r(&format!(r"^\s*{vis}mod\s+([A-Za-z_]\w*)")),
            rs_macro: r(r"^\s*macro_rules!\s*([A-Za-z_]\w*)"),
            go_method: r(
                r"^func\s*\(\s*(?:[A-Za-z_]\w*\s+)?\*?\s*([A-Za-z_]\w*)(?:\[[^\]]*\])?\s*\)\s*([A-Za-z_]\w*)",
            ),
            go_func: r(r"^func\s+([A-Za-z_]\w*)"),
            go_type: r(r"^type\s+([A-Za-z_]\w*)(?:\[[^\]]*\])?\s+(\w+)?"),
            gv_stage: r(r#"^\s*stage\s*\(\s*['"]([^'"]+)['"]\s*\)"#),
            gv_class: r(
                r"^\s*(?:(?:public|private|protected|static|final|abstract)\s+)*class\s+([A-Za-z_]\w*)",
            ),
            gv_def: r(
                r"^\s*(?:(?:public|private|protected|static|final)\s+)*def\s+([A-Za-z_]\w*)\s*\(",
            ),
            sh_function: r(r"^\s*function\s+([A-Za-z_][\w:.-]*)"),
            sh_paren: r(r"^\s*([A-Za-z_][\w:.-]*)\s*\(\s*\)"),
            sql_create: r(
                r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?:(?:global\s+|local\s+)?(?:temp|temporary)\s+)?(?:unique\s+)?(?:materialized\s+)?(table|view|function|procedure|index)\s+(?:if\s+not\s+exists\s+)?([A-Za-z0-9_."`\[\]]+)"#,
            ),
        }
    })
}

const TS_NOT_METHODS: &[&str] = &[
    "if", "for", "while", "switch", "catch", "return", "function", "new", "typeof", "await",
    "yield", "super", "this", "else", "do", "try", "with", "throw", "delete", "void",
];

fn cap1(re: &Regex, line: &str) -> Option<String> {
    re.captures(line)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

/// The declaration on `line`, if any. `parent` is the open symbol the
/// line sits in (members of a TS class have their own patterns; only a
/// stage nests under a stage).
fn decl_at(lang: Lang, line: &str, parent: Option<&Raw>) -> Option<Decl> {
    let p = patterns();
    use EndBy::*;
    use SymbolKind as K;
    match lang {
        Lang::Python => {
            if let Some(n) = cap1(&p.py_def, line) {
                return Some(Decl::new(K::Function, &n, Indent));
            }
            if let Some(n) = cap1(&p.py_class, line) {
                return Some(Decl::new(K::Class, &n, Indent).container());
            }
            cap1(&p.py_const, line).map(|n| Decl::new(K::Const, &n, Indent))
        }
        Lang::TypeScript => {
            if parent.is_some_and(|p| p.kind == K::Class) {
                if let Some(n) = cap1(&p.ts_prop_arrow, line) {
                    return Some(Decl::new(K::Method, &n, Expr));
                }
                return cap1(&p.ts_method, line)
                    .filter(|n| !TS_NOT_METHODS.contains(&n.as_str()))
                    .map(|n| Decl::new(K::Method, &n, Block));
            }
            if let Some(n) = cap1(&p.ts_function, line) {
                return Some(Decl::new(K::Function, &n, Block));
            }
            if let Some(n) = cap1(&p.ts_class, line) {
                return Some(Decl::new(K::Class, &n, Block).container());
            }
            if let Some(n) = cap1(&p.ts_interface, line) {
                return Some(Decl::new(K::Interface, &n, Block));
            }
            if let Some(n) = cap1(&p.ts_type, line) {
                return Some(Decl::new(K::Type, &n, Expr));
            }
            if let Some(n) = cap1(&p.ts_enum, line) {
                return Some(Decl::new(K::Enum, &n, Block));
            }
            if let Some(c) = p.ts_var.captures(line) {
                let rest = c.get(2).map_or("", |m| m.as_str()).trim();
                let rest = rest.strip_prefix("async").map_or(rest, str::trim_start);
                let fnish = rest.starts_with("function")
                    || ((rest.starts_with('(') || rest.chars().next().is_some_and(is_ident))
                        && (line.contains("=>") || line.trim_end().ends_with('(')));
                if fnish {
                    return Some(Decl::new(K::Function, &c[1], Expr));
                }
                return None;
            }
            if let Some(c) = p.ts_exports.captures(line) {
                let rest = c.get(2).map_or("", |m| m.as_str());
                let kind = if rest.contains("function") || rest.contains("=>") {
                    K::Function
                } else {
                    K::Const
                };
                return Some(Decl::new(kind, &c[1], Expr));
            }
            None
        }
        Lang::Rust => {
            if let Some(n) = cap1(&p.rs_fn, line) {
                return Some(Decl::new(K::Function, &n, Block));
            }
            if let Some(n) = cap1(&p.rs_struct, line) {
                return Some(Decl::new(K::Struct, &n, Block));
            }
            if let Some(n) = cap1(&p.rs_enum, line) {
                return Some(Decl::new(K::Enum, &n, Block));
            }
            if let Some(n) = cap1(&p.rs_trait, line) {
                return Some(Decl::new(K::Trait, &n, Block).container());
            }
            if let Some(rest) = cap1(&p.rs_impl, line) {
                let (qual, self_ty) = impl_header(&rest)?;
                let mut d = Decl::new(K::Impl, &self_ty, Block).container();
                d.qualname = Some(qual);
                d.child_prefix = Some(self_ty);
                return Some(d);
            }
            if let Some(n) = cap1(&p.rs_type, line) {
                return Some(Decl::new(K::Type, &n, Expr));
            }
            if let Some(n) = cap1(&p.rs_const, line).filter(|n| n != "_") {
                return Some(Decl::new(K::Const, &n, Expr));
            }
            if let Some(n) = cap1(&p.rs_mod, line) {
                return Some(Decl::new(K::Module, &n, Block).container());
            }
            cap1(&p.rs_macro, line).map(|n| Decl::new(K::Other, &n, Block))
        }
        Lang::Go => {
            if let Some(c) = p.go_method.captures(line) {
                let mut d = Decl::new(K::Method, &c[2], Block);
                d.qualname = Some(format!("{}.{}", &c[1], &c[2]));
                return Some(d);
            }
            if let Some(n) = cap1(&p.go_func, line) {
                return Some(Decl::new(K::Function, &n, Block));
            }
            let c = p.go_type.captures(line)?;
            Some(match c.get(2).map(|m| m.as_str()) {
                Some("struct") => Decl::new(K::Struct, &c[1], Block),
                Some("interface") => Decl::new(K::Interface, &c[1], Block),
                _ => Decl::new(K::Type, &c[1], Expr),
            })
        }
        Lang::Groovy => {
            if let Some(n) = cap1(&p.gv_stage, line) {
                return Some(Decl::new(K::Stage, &n, Block).container());
            }
            if parent.is_some_and(|p| p.kind == K::Stage) {
                return None;
            }
            if let Some(n) = cap1(&p.gv_class, line) {
                return Some(Decl::new(K::Class, &n, Block).container());
            }
            cap1(&p.gv_def, line).map(|n| Decl::new(K::Function, &n, Block))
        }
        Lang::Shell => cap1(&p.sh_function, line)
            .or_else(|| cap1(&p.sh_paren, line))
            .filter(|n| !matches!(n.as_str(), "if" | "while" | "for" | "case" | "until"))
            .map(|n| Decl::new(K::Function, &n, ShellBrace)),
        Lang::Sql => {
            let c = p.sql_create.captures(line)?;
            let kind = match c[1].to_ascii_lowercase().as_str() {
                "table" | "view" => K::Table,
                "function" | "procedure" => K::Function,
                _ => K::Other,
            };
            let full: String = c[2]
                .chars()
                .filter(|ch| !matches!(ch, '"' | '`' | '[' | ']'))
                .collect();
            let name = full.rsplit('.').next().unwrap_or(&full).to_string();
            let mut d = Decl::new(kind, &name, Semicolon);
            if full != name {
                d.qualname = Some(full);
            }
            Some(d)
        }
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// `impl<T> Tr<T> for Ty<T> where ..` -> (`impl Tr for Ty`, `Ty`);
/// `impl Ty` -> (`impl Ty`, `Ty`).
fn impl_header(rest: &str) -> Option<(String, String)> {
    let mut s = rest.trim_start();
    if s.starts_with('<') {
        let mut depth = 0;
        let mut cut = s.len();
        for (i, c) in s.char_indices() {
            match c {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        cut = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        s = s[cut..].trim_start();
    }
    let s = s.split('{').next().unwrap_or(s);
    let s = s.split(" where ").next().unwrap_or(s).trim();
    let base = |t: &str| -> String {
        let t = t
            .trim()
            .trim_start_matches('&')
            .trim_start_matches("dyn ")
            .trim();
        let t = t.split('<').next().unwrap_or(t);
        t.rsplit("::").next().unwrap_or(t).trim().to_string()
    };
    let (tr, ty) = match s.split_once(" for ") {
        Some((tr, ty)) => (Some(base(tr)), base(ty)),
        None => (None, base(s)),
    };
    if ty.is_empty() || !ty.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(match tr {
        Some(tr) => (format!("impl {tr} for {ty}"), ty),
        None => (format!("impl {ty}"), ty),
    })
}

#[cfg(test)]
mod tests;
