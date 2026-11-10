//! Code in a detail (3.20.0): "can the kg search also get the same
//! treatment for coloring and shortcuts" (the user). The same treatment
//! is 3.19.0's JSON viewer: colour, find, copy, browse, open in Kludge.
//!
//! The pure part, here: a light syntax colouring per language family
//! (`colour`, a small hand-written tokenizer, no syntect or tree-sitter),
//! picked by the file's extension (`lang_of`), coloured a line at a time
//! with a `State` carried from line to line (a block comment, a string
//! that goes on: Python's triple quotes, Rust's raw strings, JS's
//! template strings); and the colours of a search's rows (`hit_row`,
//! `hub_row`, `dep_row`) and of a hub's or a dependency's detail
//! (`hub_detail`, `dep_detail`), in 3.18.0's tones (`Span::tone`).
//!
//! The view (`app/jsonui.rs`) builds its document once per body, never
//! per frame, and colours at most `COLOUR_CAP` lines: past that the code
//! is plain monospace.

use crate::sources::{Span, Tone};

/// Code longer than this (lines) is shown plain.
pub const COLOUR_CAP: usize = 5_000;

/// A language family: one tokenizer each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Python,
    /// JavaScript and TypeScript.
    Js,
    Go,
    /// Java, Kotlin, C#.
    Java,
    Shell,
    Toml,
    Yaml,
    Json,
}

/// The language of `path` by its extension; None: no colouring.
pub fn lang_of(path: &str) -> Option<Lang> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (_, ext) = name.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "rs" => Lang::Rust,
        "py" | "pyi" | "pyw" => Lang::Python,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => Lang::Js,
        "go" => Lang::Go,
        "java" | "kt" | "kts" | "cs" => Lang::Java,
        "sh" | "bash" | "zsh" | "ksh" => Lang::Shell,
        "toml" => Lang::Toml,
        "yaml" | "yml" => Lang::Yaml,
        "json" | "jsonc" => Lang::Json,
        _ => return None,
    })
}

/// What a line ended inside, carried to the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Code,
    /// A block comment, this deep (Rust's nest).
    Block(u8),
    /// A string that goes on past the line's end.
    Str(Delim),
}

/// How a string closes: `count` of `quote` (1, or 3 for `"""`), then
/// `hashes` of `#` (a Rust raw string); `escapes`: a backslash escapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delim {
    quote: char,
    count: u8,
    hashes: u8,
    escapes: bool,
}

/// What a language's tokenizer knows.
struct Syntax {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    nests: bool,
    keywords: &'static [&'static str],
    literals: &'static [&'static str],
    types: &'static [&'static str],
    /// A capitalised identifier is a type.
    caps: bool,
    quotes: &'static [char],
    /// Quotes whose one-quote strings go on past the line's end.
    multiline: &'static [char],
    /// Quotes in which a backslash is only a backslash.
    raw: &'static [char],
    /// `"""` and `'''` (of the quotes above) open strings that go on.
    triple: bool,
    /// Rust: raw strings (`r#"…"#`), byte strings, lifetimes, chars.
    rust: bool,
    /// Shell: `$VAR`, `${…}`.
    shell: bool,
    /// `#` starts a comment only at the start or after a space (shell,
    /// YAML: `a#b` is a word).
    spaced_hash: bool,
    /// A key at the line's start before this (`=` TOML, `:` YAML, JSON).
    key: Option<char>,
}

const NONE: &[&str] = &[];

const RUST: Syntax = Syntax {
    line: &["//"],
    block: Some(("/*", "*/")),
    nests: true,
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "type",
        "union", "unsafe", "use", "where", "while", "yield",
    ],
    literals: &["true", "false"],
    types: &[
        "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32",
        "u64", "u128", "usize", "f32", "f64",
    ],
    caps: true,
    quotes: &['"'],
    multiline: &['"'],
    raw: &[],
    triple: false,
    rust: true,
    shell: false,
    spaced_hash: false,
    key: None,
};

const PYTHON: Syntax = Syntax {
    line: &["#"],
    block: None,
    nests: false,
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def",
        "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in",
        "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "try",
        "while", "with", "yield",
    ],
    literals: &["True", "False", "None"],
    types: &[
        "int", "float", "str", "bool", "bytes", "list", "dict", "set", "tuple", "object",
    ],
    caps: true,
    quotes: &['"', '\''],
    multiline: &[],
    raw: &[],
    triple: true,
    rust: false,
    shell: false,
    spaced_hash: false,
    key: None,
};

const JS: Syntax = Syntax {
    line: &["//"],
    block: Some(("/*", "*/")),
    nests: false,
    keywords: &[
        "abstract",
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "keyof",
        "let",
        "namespace",
        "new",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ],
    literals: &["true", "false", "null", "undefined", "NaN", "Infinity"],
    types: &[
        "string", "number", "boolean", "any", "unknown", "never", "object", "bigint", "symbol",
    ],
    caps: true,
    quotes: &['"', '\'', '`'],
    multiline: &['`'],
    raw: &[],
    triple: false,
    rust: false,
    shell: false,
    spaced_hash: false,
    key: None,
};

const GO: Syntax = Syntax {
    line: &["//"],
    block: Some(("/*", "*/")),
    nests: false,
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ],
    literals: &["true", "false", "nil", "iota"],
    types: &[
        "any",
        "bool",
        "byte",
        "complex64",
        "complex128",
        "error",
        "float32",
        "float64",
        "int",
        "int8",
        "int16",
        "int32",
        "int64",
        "rune",
        "string",
        "uint",
        "uint8",
        "uint16",
        "uint32",
        "uint64",
        "uintptr",
    ],
    // Go capitalises every exported name, functions too.
    caps: false,
    quotes: &['"', '\'', '`'],
    multiline: &['`'],
    raw: &['`'],
    triple: false,
    rust: false,
    shell: false,
    spaced_hash: false,
    key: None,
};

const JAVA: Syntax = Syntax {
    line: &["//"],
    block: Some(("/*", "*/")),
    nests: false,
    keywords: &[
        "abstract",
        "as",
        "assert",
        "async",
        "await",
        "break",
        "by",
        "case",
        "catch",
        "class",
        "companion",
        "const",
        "continue",
        "data",
        "default",
        "do",
        "else",
        "enum",
        "extends",
        "final",
        "finally",
        "for",
        "fun",
        "get",
        "if",
        "implements",
        "import",
        "in",
        "init",
        "instanceof",
        "interface",
        "internal",
        "is",
        "lateinit",
        "namespace",
        "native",
        "new",
        "object",
        "open",
        "out",
        "override",
        "package",
        "permits",
        "private",
        "protected",
        "public",
        "readonly",
        "record",
        "return",
        "sealed",
        "set",
        "static",
        "struct",
        "super",
        "switch",
        "synchronized",
        "this",
        "throw",
        "throws",
        "transient",
        "try",
        "using",
        "val",
        "var",
        "void",
        "volatile",
        "when",
        "where",
        "while",
        "yield",
    ],
    literals: &["true", "false", "null"],
    types: &[
        "boolean", "byte", "char", "short", "int", "long", "float", "double", "string", "decimal",
        "bool", "uint", "ulong",
    ],
    caps: true,
    quotes: &['"', '\''],
    multiline: &[],
    raw: &[],
    triple: true,
    rust: false,
    shell: false,
    spaced_hash: false,
    key: None,
};

const SHELL: Syntax = Syntax {
    line: &["#"],
    block: None,
    nests: false,
    keywords: &[
        "alias", "break", "case", "continue", "declare", "do", "done", "elif", "else", "esac",
        "exit", "export", "fi", "for", "function", "if", "in", "local", "readonly", "return",
        "select", "shift", "source", "then", "time", "unset", "until", "while",
    ],
    literals: NONE,
    types: NONE,
    caps: false,
    quotes: &['"', '\''],
    multiline: &['"', '\''],
    raw: &['\''],
    triple: false,
    rust: false,
    shell: true,
    spaced_hash: true,
    key: None,
};

const TOML: Syntax = Syntax {
    line: &["#"],
    block: None,
    nests: false,
    keywords: NONE,
    literals: &["true", "false", "inf", "nan"],
    types: NONE,
    caps: false,
    quotes: &['"', '\''],
    multiline: &[],
    raw: &['\''],
    triple: true,
    rust: false,
    shell: false,
    spaced_hash: false,
    key: Some('='),
};

const YAML: Syntax = Syntax {
    line: &["#"],
    block: None,
    nests: false,
    keywords: NONE,
    literals: &[
        "true", "false", "null", "yes", "no", "on", "off", "True", "False", "Null", "TRUE",
        "FALSE", "NULL",
    ],
    types: NONE,
    caps: false,
    quotes: &['"', '\''],
    multiline: &[],
    raw: &['\''],
    triple: false,
    rust: false,
    shell: false,
    spaced_hash: true,
    key: Some(':'),
};

const JSON: Syntax = Syntax {
    line: NONE,
    block: None,
    nests: false,
    keywords: NONE,
    literals: &["true", "false", "null"],
    types: NONE,
    caps: false,
    quotes: &['"'],
    multiline: &[],
    raw: &[],
    triple: false,
    rust: false,
    shell: false,
    spaced_hash: false,
    key: Some(':'),
};

fn syntax(lang: Lang) -> &'static Syntax {
    match lang {
        Lang::Rust => &RUST,
        Lang::Python => &PYTHON,
        Lang::Js => &JS,
        Lang::Go => &GO,
        Lang::Java => &JAVA,
        Lang::Shell => &SHELL,
        Lang::Toml => &TOML,
        Lang::Yaml => &YAML,
        Lang::Json => &JSON,
    }
}

/// `lines` coloured, the state carried from each to the next; over
/// `COLOUR_CAP` lines (or with no language) each line one plain piece.
pub fn colour(lang: Option<Lang>, lines: &[&str]) -> Vec<Vec<Span>> {
    let Some(lang) = lang.filter(|_| lines.len() <= COLOUR_CAP) else {
        return lines.iter().map(|l| plain_line(l)).collect();
    };
    let mut state = State::Code;
    lines
        .iter()
        .map(|l| colour_line(lang, l, &mut state))
        .collect()
}

fn plain_line(l: &str) -> Vec<Span> {
    if l.is_empty() {
        Vec::new()
    } else {
        vec![Span::plain(l)]
    }
}

/// The pieces of one line, from what the line before ended in (`state`,
/// updated to what this one ends in).
pub fn colour_line(lang: Lang, text: &str, state: &mut State) -> Vec<Span> {
    let mut lx = Lexer {
        sx: syntax(lang),
        text,
        cs: text.char_indices().collect(),
        out: Vec::new(),
    };
    *state = lx.run(*state);
    lx.out
}

struct Lexer<'a> {
    sx: &'static Syntax,
    text: &'a str,
    /// The line's chars and their byte offsets.
    cs: Vec<(usize, char)>,
    out: Vec<Span>,
}

impl Lexer<'_> {
    fn n(&self) -> usize {
        self.cs.len()
    }

    fn at(&self, p: usize) -> Option<char> {
        self.cs.get(p).map(|&(_, c)| c)
    }

    /// The byte offset of char `p` (the line's length past its end).
    fn byte(&self, p: usize) -> usize {
        self.cs.get(p).map_or(self.text.len(), |&(b, _)| b)
    }

    /// Whether the chars from `p` are `s`.
    fn starts(&self, p: usize, s: &str) -> bool {
        (p..).zip(s.chars()).all(|(q, c)| self.at(q) == Some(c))
    }

    /// Chars `from..to` as one piece (merged into the last of its tone).
    fn push(&mut self, from: usize, to: usize, tone: Tone) {
        if to <= from {
            return;
        }
        let t = &self.text[self.byte(from)..self.byte(to)];
        match self.out.last_mut() {
            Some(last) if last.tone == tone => last.text.push_str(t),
            _ => self.out.push(Span::toned(t, tone)),
        }
    }

    fn run(&mut self, state: State) -> State {
        let n = self.n();
        let mut p = 0;
        // What the line before left open.
        match state {
            State::Code => {}
            State::Block(depth) => match self.block_end(0, depth) {
                (end, None) => {
                    self.push(0, end, Tone::Comment);
                    p = end;
                }
                (end, Some(d)) => {
                    self.push(0, end, Tone::Comment);
                    return State::Block(d);
                }
            },
            State::Str(d) => match self.string_end(0, d) {
                Some(end) => {
                    self.push(0, end, Tone::Str);
                    p = end;
                }
                None => {
                    self.push(0, n, Tone::Str);
                    return state;
                }
            },
        }
        if p == 0 {
            p = self.line_start();
        }
        let mut word_before = false;
        while p < n {
            let c = self.at(p).unwrap_or(' ');
            // Comments.
            if self.sx.line.iter().any(|lc| self.starts(p, lc))
                && (!self.sx.spaced_hash
                    || p == 0
                    || self.at(p - 1).is_some_and(char::is_whitespace))
            {
                self.push(p, n, Tone::Comment);
                return State::Code;
            }
            if let Some((open, _)) = self.sx.block
                && self.starts(p, open)
            {
                let from = p;
                match self.block_end(p + open.chars().count(), 1) {
                    (end, None) => {
                        self.push(from, end, Tone::Comment);
                        p = end;
                        word_before = false;
                        continue;
                    }
                    (_, Some(d)) => {
                        self.push(from, n, Tone::Comment);
                        return State::Block(d);
                    }
                }
            }
            // Rust's raw and byte strings, chars and lifetimes.
            if self.sx.rust && !word_before {
                if let Some((open, d)) = self.rust_string(p) {
                    match self.string_end(open, d) {
                        Some(end) => {
                            self.push(p, end, Tone::Str);
                            p = end;
                            continue;
                        }
                        None => {
                            self.push(p, n, Tone::Str);
                            return State::Str(d);
                        }
                    }
                }
                if c == '\'' {
                    p = self.rust_quote(p);
                    continue;
                }
            }
            // Strings.
            if self.sx.quotes.contains(&c) {
                let triple =
                    self.sx.triple && self.at(p + 1) == Some(c) && self.at(p + 2) == Some(c);
                let d = Delim {
                    quote: c,
                    count: if triple { 3 } else { 1 },
                    hashes: 0,
                    escapes: !self.sx.raw.contains(&c),
                };
                let open = p + d.count as usize;
                match self.string_end(open, d) {
                    Some(end) => {
                        let tone = self.key_after(end).unwrap_or(Tone::Str);
                        self.push(p, end, tone);
                        p = end;
                    }
                    None => {
                        self.push(p, n, Tone::Str);
                        let goes_on =
                            triple || self.sx.multiline.contains(&c) || self.escaped_eol();
                        return if goes_on { State::Str(d) } else { State::Code };
                    }
                }
                word_before = false;
                continue;
            }
            // Shell variables.
            if self.sx.shell && c == '$' {
                let end = self.shell_var(p);
                if end > p + 1 {
                    self.push(p, end, Tone::Key);
                    p = end;
                    continue;
                }
            }
            // Numbers.
            if c.is_ascii_digit() && !word_before {
                let mut q = p + 1;
                while let Some(x) = self.at(q) {
                    let more = x.is_alphanumeric()
                        || x == '_'
                        || (x == '.' && self.at(q + 1).is_some_and(|y| y.is_ascii_digit()));
                    if !more {
                        break;
                    }
                    q += 1;
                }
                self.push(p, q, Tone::Num);
                p = q;
                continue;
            }
            // Words.
            if c.is_alphabetic() || c == '_' {
                let mut q = p + 1;
                while self.at(q).is_some_and(|x| x.is_alphanumeric() || x == '_') {
                    q += 1;
                }
                let w = &self.text[self.byte(p)..self.byte(q)];
                let tone = self.word_tone(w);
                self.push(p, q, tone);
                p = q;
                word_before = true;
                continue;
            }
            self.push(p, p + 1, Tone::Text);
            word_before = false;
            p += 1;
        }
        State::Code
    }

    fn word_tone(&self, w: &str) -> Tone {
        let sx = self.sx;
        if sx.keywords.contains(&w) {
            Tone::Kw
        } else if sx.literals.contains(&w) {
            Tone::Lit
        } else if sx.types.contains(&w)
            || (sx.caps && w.chars().next().is_some_and(char::is_uppercase))
        {
            Tone::Type
        } else {
            Tone::Text
        }
    }

    /// A config line's key (TOML `a.b =`, YAML `- name:`, JSON `"k":`)
    /// or TOML's `[table]`, pushed; where the rest starts.
    fn line_start(&mut self) -> usize {
        let Some(sep) = self.sx.key else {
            return 0;
        };
        let n = self.n();
        let mut p = 0;
        while self.at(p).is_some_and(char::is_whitespace) {
            p += 1;
        }
        if sep == ':' && self.starts(p, "- ") {
            p += 2;
            while self.at(p).is_some_and(char::is_whitespace) {
                p += 1;
            }
        }
        self.push(0, p, Tone::Text);
        if sep == '=' && self.at(p) == Some('[') {
            // `[table]`, `[[array.of.tables]]`: through its `]`s.
            let mut end = (p..n)
                .find(|&q| self.at(q) == Some(']'))
                .map_or(n, |q| q + 1);
            while end < n && self.at(end) == Some(']') {
                end += 1;
            }
            self.push(p, end, Tone::Kw);
            return end;
        }
        // A bare key (a quoted one is found as a string, `key_after`).
        let mut q = p;
        while self
            .at(q)
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            q += 1;
        }
        if q > p && self.key_after(q).is_some() {
            self.push(p, q, Tone::Key);
            return q;
        }
        p
    }

    /// A config language's key ends at `p`: spaces, then its separator
    /// (`:` then a space or the end for YAML).
    fn key_after(&self, p: usize) -> Option<Tone> {
        let sep = self.sx.key?;
        let mut q = p;
        while self.at(q).is_some_and(|c| c == ' ' || c == '\t') {
            q += 1;
        }
        let ok = self.at(q) == Some(sep)
            && (sep != ':' || self.at(q + 1).is_none_or(char::is_whitespace));
        ok.then_some(Tone::Key)
    }

    /// The end (past the closer) of a string opened before `p`; None:
    /// it goes on past the line.
    fn string_end(&self, mut p: usize, d: Delim) -> Option<usize> {
        let n = self.n();
        while p < n {
            let c = self.at(p)?;
            if d.escapes && c == '\\' {
                p += 2;
                continue;
            }
            if c == d.quote
                && (0..d.count as usize).all(|k| self.at(p + k) == Some(d.quote))
                && (0..d.hashes as usize).all(|k| self.at(p + d.count as usize + k) == Some('#'))
            {
                return Some(p + d.count as usize + d.hashes as usize);
            }
            p += 1;
        }
        None
    }

    /// The end of a block comment `depth` deep from `p`, and the depth
    /// still open at the line's end (None: it closed).
    fn block_end(&self, mut p: usize, mut depth: u8) -> (usize, Option<u8>) {
        let Some((open, close)) = self.sx.block else {
            return (self.n(), None);
        };
        let n = self.n();
        while p < n {
            if self.starts(p, close) {
                p += close.chars().count();
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (p, None);
                }
                continue;
            }
            if self.sx.nests && self.starts(p, open) {
                p += open.chars().count();
                depth = depth.saturating_add(1);
                continue;
            }
            p += 1;
        }
        (n, Some(depth.max(1)))
    }

    /// A line ending in a backslash inside a string goes on (C-style).
    fn escaped_eol(&self) -> bool {
        let n = self.n();
        let mut k = 0;
        while k < n && self.at(n - 1 - k) == Some('\\') {
            k += 1;
        }
        k % 2 == 1
    }

    /// Rust's `r"…"`, `r#"…"#`, `b"…"`, `br#"…"#` at `p`: where its
    /// text starts, and how it closes.
    fn rust_string(&self, p: usize) -> Option<(usize, Delim)> {
        let mut q = p;
        if self.at(q) == Some('b') {
            q += 1;
        }
        let raw = self.at(q) == Some('r');
        if raw {
            q += 1;
        }
        if q == p {
            return None;
        }
        let mut hashes = 0u8;
        while raw && self.at(q) == Some('#') {
            hashes = hashes.saturating_add(1);
            q += 1;
        }
        (self.at(q) == Some('"')).then_some((
            q + 1,
            Delim {
                quote: '"',
                count: 1,
                hashes,
                escapes: !raw,
            },
        ))
    }

    /// Rust's `'`: a char (`'a'`, `'\n'`, `'\u{1F600}'`), a lifetime
    /// (`'a`, `'static`), or a lone quote. Pushed; where the rest starts.
    fn rust_quote(&mut self, p: usize) -> usize {
        let n = self.n();
        if self.at(p + 1) == Some('\\') {
            let end = (p + 2..n)
                .find(|&q| self.at(q) == Some('\'') && q > p + 2)
                .map_or(n, |q| q + 1);
            self.push(p, end, Tone::Str);
            return end;
        }
        if self.at(p + 1).is_some() && self.at(p + 2) == Some('\'') {
            self.push(p, p + 3, Tone::Str);
            return p + 3;
        }
        if self
            .at(p + 1)
            .is_some_and(|c| c.is_alphabetic() || c == '_')
        {
            let mut q = p + 2;
            while self.at(q).is_some_and(|c| c.is_alphanumeric() || c == '_') {
                q += 1;
            }
            self.push(p, q, Tone::Lit);
            return q;
        }
        self.push(p, p + 1, Tone::Text);
        p + 1
    }

    /// The end of a shell variable at `p` (`$`): `$NAME`, `${…}`, `$1`,
    /// `$?`; `p + 1` when none.
    fn shell_var(&self, p: usize) -> usize {
        match self.at(p + 1) {
            Some('{') => (p + 2..self.n())
                .find(|&q| self.at(q) == Some('}'))
                .map_or(p + 1, |q| q + 1),
            Some(c) if c.is_ascii_digit() || "?#@*!$-".contains(c) => p + 2,
            Some(c) if c.is_alphabetic() || c == '_' => {
                let mut q = p + 2;
                while self.at(q).is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    q += 1;
                }
                q
            }
            _ => p + 1,
        }
    }
}

// ───────────────────────── rows and details ─────────────────────────

/// The word a kind is shown as (`function` is `fn`).
fn kind_word(kind: &str) -> &str {
    match kind {
        "function" => "fn",
        k => k,
    }
}

/// `repo/dir/file.rs:20-28` as pieces: the directories dim, the file's
/// name as text, `:20-28` a number.
fn location(at: &str, out: &mut Vec<Span>) -> bool {
    let Some((file, lines)) = at.rsplit_once(':') else {
        return false;
    };
    if lines.is_empty() || !lines.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return false;
    }
    let (dir, name) = match file.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n),
        None => (String::new(), file),
    };
    if !dir.is_empty() {
        out.push(Span::dim(dir));
    }
    out.push(Span::plain(name));
    out.push(Span::toned(format!(":{lines}"), Tone::Num));
    true
}

/// A code hit's row (`kg search`, `kg symbol`): its text (the symbol) in
/// the accent, its hint `kind  repo/path:start-end  score` as a dim
/// `[fn]`, the path dim with the file's name as text, the lines a
/// number and the score faint. None when the hint is not that shape.
pub fn hit_row(text: &str, hint: &str) -> Option<(Vec<Span>, Vec<Span>)> {
    let mut parts = hint.split("  ");
    let kind = parts.next().filter(|k| !k.is_empty() && !k.contains(' '))?;
    let at = parts.next()?;
    let score = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let mut h = vec![
        Span::dim(format!("[{}]", kind_word(kind))),
        Span::plain("  "),
    ];
    if !location(at, &mut h) {
        return None;
    }
    if let Some(s) = score {
        h.push(Span::toned(format!("  {s}"), Tone::Faint));
    }
    Some((vec![Span::toned(text, Tone::Key)], h))
}

/// A hub's row (`kg hub --all`): its name in the accent, its hint
/// `package  N symbols  /root`, the count a number, the root dim.
pub fn hub_row(text: &str, hint: &str) -> Option<(Vec<Span>, Vec<Span>)> {
    let mut h = Vec::new();
    for (i, part) in hint.split("  ").enumerate() {
        if i > 0 {
            h.push(Span::plain("  "));
        }
        match part.split_once(' ') {
            Some((n, "symbols")) if n.chars().all(|c| c.is_ascii_digit()) => {
                h.push(Span::toned(n, Tone::Num));
                h.push(Span::dim(" symbols"));
            }
            _ if part.starts_with('/') || part.starts_with('~') => h.push(Span::dim(part)),
            _ => h.push(Span::plain(part)),
        }
    }
    Some((vec![Span::toned(text, Tone::Key)], h))
}

/// `from -> to` (a dependency's row, its detail's lines): the names in
/// the accent, the arrow dim; or the paths, dim.
fn arrow(line: &str, tone: Tone, out: &mut Vec<Span>) {
    match line.split_once(" -> ") {
        Some((a, b)) => {
            out.push(Span::toned(a, tone));
            out.push(Span::dim(" -> "));
            out.push(Span::toned(b, tone));
        }
        None => out.push(Span::toned(line, tone)),
    }
}

/// A dependency's row (`kg deps`): `api -> web`, the paths dim.
pub fn dep_row(text: &str, hint: &str) -> Option<(Vec<Span>, Vec<Span>)> {
    let mut t = Vec::new();
    arrow(text, Tone::Key, &mut t);
    let mut h = Vec::new();
    arrow(hint, Tone::Text, &mut h);
    for s in &mut h {
        s.dim = true;
    }
    Some((t, h))
}

/// A dependency's detail: `api -> web` then its paths.
pub fn dep_detail(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if i == 0 {
            arrow(line, Tone::Key, &mut out);
        } else {
            out.push(Span::dim(line));
        }
        out.push(Span::plain("\n"));
    }
    out
}

/// `kg hub <root>`'s text: the header's name in the accent and its root
/// dim, the section names dim, numbers as numbers, an entry point's
/// path as a location (its directories dim).
pub fn hub_detail(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut section = "";
    for (i, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        if i == 0 || (indent.is_empty() && !line.ends_with(':') && line.contains("  ")) {
            // `name  /root`.
            match line.split_once("  ") {
                Some((name, root)) => {
                    out.push(Span::toned(name, Tone::Key));
                    out.push(Span::dim(format!("  {root}")));
                }
                None => out.push(Span::toned(line, Tone::Key)),
            }
        } else if indent.is_empty() {
            // `languages:`, `depends on: a, b`.
            match line.split_once(':') {
                Some((head, rest)) => {
                    section = if rest.is_empty() { head } else { "" };
                    out.push(Span::dim(format!("{head}:")));
                    if !rest.is_empty() {
                        out.push(Span::toned(rest, Tone::Key));
                    }
                }
                None => out.push(Span::plain(line)),
            }
        } else if section == "entry points" {
            out.push(Span::plain(indent));
            let (path, rest) = trimmed.split_once("  ").unwrap_or((trimmed, ""));
            match path.rsplit_once('/') {
                Some((d, n)) => {
                    out.push(Span::dim(format!("{d}/")));
                    out.push(Span::plain(n));
                }
                None => out.push(Span::plain(path)),
            }
            if !rest.is_empty() {
                out.push(Span::dim(format!("  {rest}")));
            }
        } else {
            numbers(line, &mut out);
        }
        out.push(Span::plain("\n"));
    }
    out
}

/// `line` with its numbers (runs of digits standing alone) as numbers.
fn numbers(line: &str, out: &mut Vec<Span>) {
    let mut start = 0;
    let mut plain = 0;
    let b = line.as_bytes();
    while start < b.len() {
        if b[start].is_ascii_digit() && (start == 0 || !b[start - 1].is_ascii_alphanumeric()) {
            let mut end = start;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            if end == b.len() || !b[end].is_ascii_alphanumeric() {
                if plain < start {
                    out.push(Span::plain(&line[plain..start]));
                }
                out.push(Span::toned(&line[start..end], Tone::Num));
                plain = end;
            }
            start = end;
        } else {
            start += 1;
        }
    }
    if plain < line.len() {
        out.push(Span::plain(&line[plain..]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line's pieces as (text, tone), merged.
    fn toks(lang: Lang, line: &str, state: &mut State) -> Vec<(String, Tone)> {
        colour_line(lang, line, state)
            .into_iter()
            .map(|s| (s.text, s.tone))
            .collect()
    }

    /// The tone of the first piece that is `t` exactly.
    fn tone_of(lang: Lang, line: &str, t: &str) -> Option<Tone> {
        toks(lang, line, &mut State::Code)
            .into_iter()
            .find(|(x, _)| x == t)
            .map(|(_, tone)| tone)
    }

    /// The lines' text back from their pieces.
    fn text(lines: &[Vec<Span>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn languages_by_extension() {
        assert_eq!(lang_of("/a/b/main.rs"), Some(Lang::Rust));
        assert_eq!(lang_of("x.PY"), Some(Lang::Python));
        assert_eq!(lang_of("web/app.tsx"), Some(Lang::Js));
        assert_eq!(lang_of("a.go"), Some(Lang::Go));
        assert_eq!(lang_of("A.kt"), Some(Lang::Java));
        assert_eq!(lang_of("P.cs"), Some(Lang::Java));
        assert_eq!(lang_of("install.sh"), Some(Lang::Shell));
        assert_eq!(lang_of("Cargo.toml"), Some(Lang::Toml));
        assert_eq!(lang_of("ci.yml"), Some(Lang::Yaml));
        assert_eq!(lang_of("x.json"), Some(Lang::Json));
        assert_eq!(lang_of("README.md"), None);
        assert_eq!(lang_of("Makefile"), None);
        assert_eq!(lang_of("dir.rs/file"), None);
    }

    #[test]
    fn rust_keywords_types_strings_numbers_and_comments() {
        let l = "pub fn add(a: i32, b: Vec<u8>) -> Self { let s = \"a\\\"b\"; 0x1F + 3.5 } // done";
        let t = toks(Lang::Rust, l, &mut State::Code);
        let tone = |x: &str| t.iter().find(|(s, _)| s == x).map(|(_, k)| *k);
        assert_eq!(tone("pub"), Some(Tone::Kw));
        assert_eq!(tone("fn"), Some(Tone::Kw));
        assert_eq!(tone("i32"), Some(Tone::Type));
        assert_eq!(tone("Vec"), Some(Tone::Type));
        assert_eq!(tone("Self"), Some(Tone::Kw), "a keyword before a type");
        assert_eq!(
            tone("\"a\\\"b\""),
            Some(Tone::Str),
            "an escaped quote stays in"
        );
        assert_eq!(tone("0x1F"), Some(Tone::Num));
        assert_eq!(tone("3.5"), Some(Tone::Num));
        assert_eq!(tone("// done"), Some(Tone::Comment));
        assert_eq!(tone("add"), None, "merged into the text around it");
        // The pieces put back are the line.
        assert_eq!(t.iter().map(|(s, _)| s.as_str()).collect::<String>(), l);
        // A range is no float; an identifier's digits are no number.
        assert_eq!(tone_of(Lang::Rust, "0..10", "0"), Some(Tone::Num));
        assert_eq!(tone_of(Lang::Rust, "x1 + 2", "2"), Some(Tone::Num));
        assert_eq!(tone_of(Lang::Rust, "x1 + 2", "1"), None);
    }

    #[test]
    fn rust_raw_strings_lifetimes_and_chars() {
        assert_eq!(
            tone_of(
                Lang::Rust,
                r####"let r = r#"a "quoted" b"#;"####,
                r###"r#"a "quoted" b"#"###
            ),
            Some(Tone::Str)
        );
        assert_eq!(
            tone_of(Lang::Rust, r#"f(br"\d+")"#, r#"br"\d+""#),
            Some(Tone::Str)
        );
        assert_eq!(
            tone_of(Lang::Rust, "fn f<'a>(x: &'a str)", "'a"),
            Some(Tone::Lit)
        );
        assert_eq!(
            tone_of(Lang::Rust, "&'static str", "'static"),
            Some(Tone::Lit)
        );
        assert_eq!(tone_of(Lang::Rust, "let c = 'x';", "'x'"), Some(Tone::Str));
        assert_eq!(
            tone_of(Lang::Rust, r"let c = '\n';", r"'\n'"),
            Some(Tone::Str)
        );
        assert_eq!(
            tone_of(Lang::Rust, r"'\u{1F600}'", r"'\u{1F600}'"),
            Some(Tone::Str)
        );
        assert_eq!(tone_of(Lang::Rust, "let c = 'é';", "'é'"), Some(Tone::Str));
        // A raw string over three lines, its hashes needed to close it.
        let src = ["let s = r##\"one", "two \"# still", "three\"##; let x = 1;"];
        let out = colour(Some(Lang::Rust), &src);
        assert_eq!(text(&out), src);
        assert_eq!(out[1].len(), 1);
        assert_eq!(out[1][0].tone, Tone::Str);
        assert_eq!(out[2][0].text, "three\"##");
        assert_eq!(out[2][0].tone, Tone::Str);
        assert!(out[2].iter().any(|s| s.text == "let" && s.tone == Tone::Kw));
        // A plain string goes on too (Rust's do).
        let out = colour(Some(Lang::Rust), &["let s = \"a", "b\";"]);
        assert_eq!(out[1][0].text, "b\"");
        assert_eq!(out[1][0].tone, Tone::Str);
    }

    #[test]
    fn block_comments_across_lines_and_nested_in_rust() {
        let src = ["a /* one", "/* two */ still", "end */ fn"];
        let out = colour(Some(Lang::Rust), &src);
        assert_eq!(out[1].len(), 1, "nested: all comment");
        assert_eq!(out[1][0].tone, Tone::Comment);
        assert_eq!(out[2][0].text, "end */");
        assert!(out[2].iter().any(|s| s.text == "fn" && s.tone == Tone::Kw));
        // JS does not nest: the first `*/` closes.
        let out = colour(Some(Lang::Js), &src);
        assert_eq!(out[1][0].text, "/* two */");
        assert_eq!(out[1][0].tone, Tone::Comment);
        assert!(
            out[1]
                .iter()
                .any(|s| s.text == " still" && s.tone == Tone::Text)
        );
        assert_eq!(out[2][0].tone, Tone::Text, "closed already");
        // A comment closing and another opening on one line.
        let mut st = State::Block(1);
        let t = toks(Lang::Go, "x */ y /* z", &mut st);
        assert_eq!(t[0], ("x */".into(), Tone::Comment));
        assert_eq!(st, State::Block(1));
    }

    #[test]
    fn python_triple_quotes_comments_and_literals() {
        let src = [
            "def f(x):",
            "    \"\"\"Doc with 'quotes' and \"one\"",
            "    # not a comment here",
            "    \"\"\"  # a comment",
            "    return None if x else 'a#b'",
        ];
        let out = colour(Some(Lang::Python), &src);
        assert_eq!(text(&out), src);
        assert!(out[0].iter().any(|s| s.text == "def" && s.tone == Tone::Kw));
        assert_eq!(out[2][0].tone, Tone::Str, "still in the docstring");
        assert_eq!(out[2].len(), 1);
        assert_eq!(out[3][0].text, "    \"\"\"");
        assert_eq!(out[3].last().unwrap().text, "# a comment");
        assert_eq!(out[3].last().unwrap().tone, Tone::Comment);
        assert!(
            out[4]
                .iter()
                .any(|s| s.text == "None" && s.tone == Tone::Lit)
        );
        assert!(
            out[4]
                .iter()
                .any(|s| s.text == "'a#b'" && s.tone == Tone::Str)
        );
        // A one-quote string that does not close ends with its line.
        let out = colour(Some(Lang::Python), &["x = 'open", "y = 1"]);
        assert_eq!(out[1][0].tone, Tone::Text);
        assert!(out[1].iter().any(|s| s.text == "1" && s.tone == Tone::Num));
    }

    #[test]
    fn js_go_java_shell_and_config_files() {
        let out = colour(Some(Lang::Js), &["const s = `a ${x}", "b`; // c"]);
        assert_eq!(out[1][0].text, "b`");
        assert_eq!(out[1][0].tone, Tone::Str);
        assert_eq!(out[1].last().unwrap().tone, Tone::Comment);
        assert_eq!(
            tone_of(Lang::Js, "if (x === null) return", "null"),
            Some(Tone::Lit)
        );
        assert_eq!(
            tone_of(Lang::Go, "func (s *Server) Run() error {", "func"),
            Some(Tone::Kw)
        );
        assert_eq!(
            tone_of(Lang::Go, "func (s *Server) Run() error {", "error"),
            Some(Tone::Type)
        );
        assert_eq!(
            tone_of(Lang::Go, "x := `a\\`", "`a\\`"),
            Some(Tone::Str),
            "raw: no escapes"
        );
        assert_eq!(
            tone_of(Lang::Java, "public final class Foo {", "Foo"),
            Some(Tone::Type)
        );
        assert_eq!(tone_of(Lang::Java, "val x: Int = 0", "val"), Some(Tone::Kw));
        let out = colour(
            Some(Lang::Java),
            &["String s = \"\"\"", "  text", "  \"\"\";"],
        );
        assert_eq!(out[1][0].tone, Tone::Str);
        let sh = "if [ \"$HOME\" ]; then echo ${PATH} $1 # note";
        assert_eq!(tone_of(Lang::Shell, sh, "if"), Some(Tone::Kw));
        assert_eq!(tone_of(Lang::Shell, sh, "${PATH}"), Some(Tone::Key));
        assert_eq!(tone_of(Lang::Shell, sh, "$1"), Some(Tone::Key));
        assert_eq!(tone_of(Lang::Shell, sh, "# note"), Some(Tone::Comment));
        assert_eq!(
            tone_of(Lang::Shell, "echo a#b", "#"),
            None,
            "no comment mid-word"
        );
        assert_eq!(tone_of(Lang::Shell, "echo 'a\\'", "'a\\'"), Some(Tone::Str));
        assert_eq!(
            tone_of(Lang::Toml, "[package]", "[package]"),
            Some(Tone::Kw)
        );
        assert_eq!(
            tone_of(Lang::Toml, "[[bin]] # x ]", "[[bin]]"),
            Some(Tone::Kw)
        );
        assert_eq!(
            tone_of(Lang::Toml, "name = \"pluck\"", "name"),
            Some(Tone::Key)
        );
        assert_eq!(
            tone_of(Lang::Toml, "name = \"pluck\"", "\"pluck\""),
            Some(Tone::Str)
        );
        assert_eq!(
            tone_of(Lang::Toml, "a.b-c = true", "a.b-c"),
            Some(Tone::Key)
        );
        let out = colour(Some(Lang::Toml), &["s = '''", "raw \\ text", "'''"]);
        assert_eq!(out[1][0].tone, Tone::Str);
        assert_eq!(out[2][0].tone, Tone::Str);
        assert_eq!(
            tone_of(Lang::Yaml, "  - name: build", "name"),
            Some(Tone::Key)
        );
        assert_eq!(tone_of(Lang::Yaml, "on: [push]", "on"), Some(Tone::Key));
        assert_eq!(
            tone_of(Lang::Yaml, "enabled: true # yes", "true"),
            Some(Tone::Lit)
        );
        assert_eq!(
            tone_of(Lang::Yaml, "url: http://x", "http"),
            None,
            "no key mid-value"
        );
        assert_eq!(
            tone_of(Lang::Json, "  \"a\": [1, null]", "\"a\""),
            Some(Tone::Key)
        );
        assert_eq!(
            tone_of(Lang::Json, "  \"a\": \"b\"", "\"b\""),
            Some(Tone::Str)
        );
        assert_eq!(
            tone_of(Lang::Json, "  \"a\": [1, null]", "null"),
            Some(Tone::Lit)
        );
    }

    #[test]
    fn over_the_cap_or_unknown_is_plain() {
        let many = vec!["fn x() {}"; COLOUR_CAP + 1];
        let out = colour(Some(Lang::Rust), &many);
        assert!(out.iter().all(|l| l.len() == 1 && l[0].tone == Tone::Text));
        let out = colour(None, &["fn x() {}", ""]);
        assert_eq!(out[0], vec![Span::plain("fn x() {}")]);
        assert!(out[1].is_empty());
        let few = vec!["fn x() {}"; 3];
        assert!(colour(Some(Lang::Rust), &few)[0].len() > 1);
    }

    /// Odd text in every language: the pieces always put the line back,
    /// and nothing panics (multi-byte chars next to quotes, escapes and
    /// openers at the line's end, lone surrogates' replacement chars).
    #[test]
    fn never_panics_and_always_puts_the_line_back() {
        let alphabet: Vec<char> = "ab_Z09 .'\"`\\#$/*{}[]:=-\n\té😀\u{301}\u{FFFD}rbx"
            .chars()
            .filter(|c| *c != '\n')
            .collect();
        let langs = [
            Lang::Rust,
            Lang::Python,
            Lang::Js,
            Lang::Go,
            Lang::Java,
            Lang::Shell,
            Lang::Toml,
            Lang::Yaml,
            Lang::Json,
        ];
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for &lang in &langs {
            let mut state = State::Code;
            for _ in 0..400 {
                let len = (next() % 24) as usize;
                let line: String = (0..len)
                    .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                    .collect();
                let out = colour_line(lang, &line, &mut state);
                let back: String = out.iter().map(|s| s.text.as_str()).collect();
                assert_eq!(back, line, "{lang:?}");
            }
        }
        for line in [
            "'", "r#", "r#\"", "b'", "'\\", "\"\\", "$", "${", "/*", "'é", "\"\"\"",
        ] {
            for &lang in &langs {
                let out = colour_line(lang, line, &mut State::Code);
                assert_eq!(
                    out.iter().map(|s| s.text.as_str()).collect::<String>(),
                    line
                );
            }
        }
    }

    fn shown(spans: &[Span]) -> Vec<(String, Tone, bool)> {
        spans
            .iter()
            .map(|s| (s.text.clone(), s.tone, s.dim))
            .collect()
    }

    #[test]
    fn hit_rows_are_coloured_by_part() {
        let (t, h) = hit_row("main", "function  python/src/main.py:20-28  0.62").unwrap();
        assert_eq!(shown(&t), [("main".into(), Tone::Key, false)]);
        assert_eq!(
            shown(&h),
            [
                ("[fn]".into(), Tone::Text, true),
                ("  ".into(), Tone::Text, false),
                ("python/src/".into(), Tone::Text, true),
                ("main.py".into(), Tone::Text, false),
                (":20-28".into(), Tone::Num, false),
                ("  0.62".into(), Tone::Faint, false),
            ]
        );
        // A symbol's row: no score; a fallback's `text`.
        let (_, h) = hit_row("UserRepo.find", "method  python/users.py:4-5").unwrap();
        assert_eq!(h.last().unwrap().text, ":4-5");
        assert_eq!(h[0].text, "[method]");
        let (_, h) = hit_row("main.py", "chunk  python/main.py:31-32  text").unwrap();
        assert_eq!(h.last().unwrap().text, "  text");
        assert_eq!(h.last().unwrap().tone, Tone::Faint);
        // Not that shape: drawn as before.
        assert_eq!(hit_row("x", ""), None);
        assert_eq!(hit_row("x", "function  nowhere  0.5"), None);
        assert_eq!(hit_row("x", "a b  python/main.py:1-2"), None);
        assert_eq!(hit_row("x", "fn  a/b.rs:1-2  0.5  more"), None);
    }

    #[test]
    fn hub_and_dep_rows_and_details() {
        let (t, h) = hub_row("python", "fakepkg  12 symbols  /Users/me/source/python").unwrap();
        assert_eq!(t[0].tone, Tone::Key);
        assert!(h.iter().any(|s| s.text == "12" && s.tone == Tone::Num));
        assert!(
            h.iter()
                .any(|s| s.text == "/Users/me/source/python" && s.dim)
        );
        let (t, h) = dep_row("api -> web", "/src/api -> /src/web").unwrap();
        assert_eq!(
            shown(&t),
            [
                ("api".into(), Tone::Key, false),
                (" -> ".into(), Tone::Text, true),
                ("web".into(), Tone::Key, false)
            ]
        );
        assert!(h.iter().all(|s| s.dim));
        let d = dep_detail("api -> web\n/src/api -> /src/web");
        assert_eq!(
            d.iter().map(|s| s.text.as_str()).collect::<String>(),
            "api -> web\n/src/api -> /src/web\n"
        );
        let hub = "python  /Users/me/source/python\n  package: fakepkg\n  12 symbol(s), 30 chunk(s), indexed 2h ago\nlanguages:\n  python           3 file(s)       90 line(s)\nentry points:\n  src/main.py  main\ndepends on: web\n";
        let d = hub_detail(hub);
        assert_eq!(d.iter().map(|s| s.text.as_str()).collect::<String>(), hub);
        assert_eq!(d[0].text, "python");
        assert_eq!(d[0].tone, Tone::Key);
        assert!(d.iter().any(|s| s.text == "languages:" && s.dim));
        assert!(d.iter().any(|s| s.text == "90" && s.tone == Tone::Num));
        assert!(d.iter().any(|s| s.text == "src/" && s.dim));
        assert!(d.iter().any(|s| s.text == "main.py" && !s.dim));
        assert!(d.iter().any(|s| s.text == " web" && s.tone == Tone::Key));
    }
}
