//! JSON as a tree for the Payload and Preview tabs: keys kept in the
//! order they were sent, and a body cut at earwig's capture size still
//! read as far as it goes (the tree says where it ends).
//!
//! Bounded: at most [`MAX_NODES`] values and [`MAX_DEPTH`] levels (a
//! deeper value is one summary line); the input is already cut to the
//! pane's own limit. The tree is a flat list in reading order, so drawing
//! it needs no recursion.

/// The most values a tree holds; past this the tree stops and says so.
pub const MAX_NODES: usize = 5_000;
/// The deepest level shown as a tree; a value nested deeper is one line.
pub const MAX_DEPTH: usize = 64;
/// The most of a string or number a tree line shows (the Response tab
/// has all of it).
pub const MAX_SCALAR: usize = 500;

/// Where a value sits in its parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A top-level value (several for NDJSON).
    Root,
    Name(String),
    Index(usize),
}

/// A value: containers say how many members they hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    Object(usize),
    Array(usize),
    Str(String),
    /// A number, a boolean or null, as written.
    Lit(String),
    /// A container nested past [`MAX_DEPTH`]: `{…}` or `[…]`.
    Deep(&'static str),
}

/// One value of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub depth: usize,
    pub key: Key,
    pub val: Val,
    /// The index after this value's last member (itself + 1 for a
    /// scalar): where reading continues when it is folded.
    pub end: usize,
    /// The string or number was longer than [`MAX_SCALAR`] and is cut.
    pub cut: bool,
}

/// A parsed body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// The text ended inside a value (cut at the capture size): the last
    /// containers are closed where the text ends.
    pub ended_early: bool,
    /// The tree stopped at [`MAX_NODES`].
    pub capped: bool,
}

impl Tree {
    /// Bytes the tree holds (for the pane's bound).
    pub fn weight(&self) -> usize {
        self.nodes
            .iter()
            .map(|n| {
                std::mem::size_of::<Node>()
                    + match &n.key {
                        Key::Name(s) => s.len(),
                        _ => 0,
                    }
                    + match &n.val {
                        Val::Str(s) | Val::Lit(s) => s.len(),
                        _ => 0,
                    }
            })
            .sum()
    }

    /// The tree as lines of text, every level open: `key: value`, two
    /// spaces a level (for copying and for tests).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for n in &self.nodes {
            out.push_str(&"  ".repeat(n.depth));
            out.push_str(&line(n));
            out.push('\n');
        }
        if self.capped {
            out.push_str(&format!(
                "(the tree stops at {MAX_NODES} values; Response has the whole text)\n"
            ));
        }
        out
    }
}

/// One node as its tree line reads: `name: "text"`, `items: [3]`,
/// `0: {2}`.
pub fn line(n: &Node) -> String {
    let key = match &n.key {
        Key::Root => String::new(),
        Key::Name(k) => format!("{k}: "),
        Key::Index(i) => format!("{i}: "),
    };
    format!("{key}{}", value_text(n))
}

/// A node's value as its line shows it.
pub fn value_text(n: &Node) -> String {
    let more = if n.cut { "…" } else { "" };
    match &n.val {
        Val::Object(k) => format!("{{{k}}}"),
        Val::Array(k) => format!("[{k}]"),
        Val::Str(s) => format!("\"{s}{more}\""),
        Val::Lit(s) => format!("{s}{more}"),
        Val::Deep(s) => (*s).to_string(),
    }
}

/// Parse `text` as JSON (or NDJSON: one value a line). `None` when it is
/// not JSON; a text cut inside a value gives the tree up to the cut.
pub fn parse(text: &str) -> Option<Tree> {
    let mut p = Parser {
        b: text.as_bytes(),
        s: text,
        i: 0,
        tree: Tree::default(),
    };
    p.ws();
    if !matches!(p.peek(), Some(b'{' | b'[')) {
        return None;
    }
    loop {
        match p.value(0, Key::Root) {
            Step::Done => {}
            Step::Ended => {
                p.tree.ended_early = true;
                break;
            }
            Step::Capped => {
                p.tree.capped = true;
                break;
            }
            Step::Bad => return None,
        }
        let after = p.i;
        p.ws();
        if p.i >= p.b.len() {
            break;
        }
        // NDJSON: another value on a later line; anything else is not
        // JSON.
        if !text[after..p.i].contains('\n') || !matches!(p.peek(), Some(b'{' | b'[')) {
            return None;
        }
    }
    Some(p.tree)
}

enum Step {
    Done,
    /// The text ended inside the value.
    Ended,
    /// [`MAX_NODES`] reached.
    Capped,
    /// Not JSON.
    Bad,
}

struct Parser<'a> {
    b: &'a [u8],
    s: &'a str,
    i: usize,
    tree: Tree,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn ws(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn push(&mut self, depth: usize, key: Key, val: Val, cut: bool) -> Option<usize> {
        if self.tree.nodes.len() >= MAX_NODES {
            return None;
        }
        let at = self.tree.nodes.len();
        self.tree.nodes.push(Node {
            depth,
            key,
            val,
            end: at + 1,
            cut,
        });
        Some(at)
    }

    fn value(&mut self, depth: usize, key: Key) -> Step {
        self.ws();
        match self.peek() {
            None => Step::Ended,
            Some(b'{') | Some(b'[') if depth >= MAX_DEPTH => {
                let open = self.b[self.i];
                if self
                    .push(
                        depth,
                        key,
                        Val::Deep(if open == b'{' { "{…}" } else { "[…]" }),
                        false,
                    )
                    .is_none()
                {
                    return Step::Capped;
                }
                if self.skip_container() {
                    Step::Done
                } else {
                    Step::Ended
                }
            }
            Some(b'{') => self.container(depth, key, true),
            Some(b'[') => self.container(depth, key, false),
            Some(b'"') => match self.string() {
                Some((s, whole)) => {
                    let (s, cut) = clip(s);
                    if self.push(depth, key, Val::Str(s), cut).is_none() {
                        return Step::Capped;
                    }
                    if whole { Step::Done } else { Step::Ended }
                }
                None => Step::Bad,
            },
            Some(_) => {
                let start = self.i;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))
                {
                    self.i += 1;
                }
                let lit = &self.s[start..self.i];
                let ok = matches!(lit, "true" | "false" | "null")
                    || (!lit.is_empty()
                        && lit.bytes().all(|c| {
                            c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E')
                        }));
                let at_end = self.i >= self.b.len();
                if !ok && !at_end {
                    return Step::Bad;
                }
                if lit.is_empty() {
                    return if at_end { Step::Ended } else { Step::Bad };
                }
                let (s, cut) = clip(lit.to_string());
                if self.push(depth, key, Val::Lit(s), cut).is_none() {
                    return Step::Capped;
                }
                // A literal running to the end of the text may be cut.
                if at_end { Step::Ended } else { Step::Done }
            }
        }
    }

    fn container(&mut self, depth: usize, key: Key, object: bool) -> Step {
        let close = if object { b'}' } else { b']' };
        let Some(at) = self.push(
            depth,
            key,
            if object {
                Val::Object(0)
            } else {
                Val::Array(0)
            },
            false,
        ) else {
            return Step::Capped;
        };
        self.i += 1;
        let mut count = 0usize;
        let step = loop {
            self.ws();
            match self.peek() {
                None => break Step::Ended,
                Some(c) if c == close => {
                    self.i += 1;
                    break Step::Done;
                }
                _ => {}
            }
            if count > 0 {
                if self.peek() != Some(b',') {
                    break Step::Bad;
                }
                self.i += 1;
                self.ws();
                if self.peek().is_none() {
                    break Step::Ended;
                }
            }
            let key = if object {
                if self.peek() != Some(b'"') {
                    break Step::Bad;
                }
                let Some((k, whole)) = self.string() else {
                    break Step::Bad;
                };
                if !whole {
                    break Step::Ended;
                }
                self.ws();
                match self.peek() {
                    None => break Step::Ended,
                    Some(b':') => self.i += 1,
                    Some(_) => break Step::Bad,
                }
                Key::Name(k)
            } else {
                Key::Index(count)
            };
            count += 1;
            match self.value(depth + 1, key) {
                Step::Done => {}
                other => break other,
            }
        };
        let end = self.tree.nodes.len();
        let n = &mut self.tree.nodes[at];
        n.end = end;
        n.val = if object {
            Val::Object(count)
        } else {
            Val::Array(count)
        };
        step
    }

    /// The character of a `\uXXXX` escape whose value is `v` (`i` just
    /// after it): a high surrogate takes the `\uXXXX` low surrogate that
    /// follows, as JSON writes characters past U+FFFF. A surrogate without
    /// its pair reads as `?` (egui's fonts have no replacement character).
    fn unit(&mut self, v: u32) -> char {
        if (0xD800..0xDC00).contains(&v)
            && self.s.get(self.i..self.i + 2) == Some("\\u")
            && let Some(lo) = self
                .s
                .get(self.i + 2..self.i + 6)
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .filter(|lo| (0xDC00..0xE000).contains(lo))
        {
            self.i += 6;
            return char::from_u32(0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00)).unwrap_or('?');
        }
        char::from_u32(v).unwrap_or('?')
    }

    /// A string at `i` (on its quote), unescaped; whether it was closed.
    fn string(&mut self) -> Option<(String, bool)> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Some((out, false));
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Some((out, true));
                }
                b'\\' => {
                    let Some(e) = self.b.get(self.i + 1).copied() else {
                        self.i += 1;
                        return Some((out, false));
                    };
                    self.i += 2;
                    match e {
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'b' | b'f' => out.push(' '),
                        b'u' => {
                            let hex = self.s.get(self.i..self.i + 4);
                            match hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
                                Some(v) => {
                                    self.i += 4;
                                    out.push(self.unit(v));
                                }
                                None if self.i + 4 > self.b.len() => {
                                    self.i = self.b.len();
                                    return Some((out, false));
                                }
                                None => return None,
                            }
                        }
                        other if other.is_ascii() => out.push(other as char),
                        // `\` before a non-ASCII character: not JSON.
                        _ => return None,
                    }
                }
                c if c < 0x20 && c != b'\t' => return None,
                _ => {
                    // A whole UTF-8 character.
                    let ch = self.s[self.i..].chars().next()?;
                    out.push(ch);
                    self.i += ch.len_utf8();
                }
            }
        }
    }

    /// Skip a container at `i` without building it (past [`MAX_DEPTH`]);
    /// false when the text ends first.
    fn skip_container(&mut self) -> bool {
        let mut depth = 0usize;
        let mut in_str = false;
        while let Some(c) = self.peek() {
            self.i += 1;
            if in_str {
                match c {
                    b'\\' => self.i += 1,
                    b'"' => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                b'"' => in_str = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
        self.i = self.b.len();
        false
    }
}

/// At most [`MAX_SCALAR`] characters; whether it was cut.
fn clip(s: String) -> (String, bool) {
    match s.char_indices().nth(MAX_SCALAR) {
        Some((at, _)) => (s[..at].to_string(), true),
        None => (s, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: &Tree) -> Vec<String> {
        t.text().lines().map(str::to_string).collect()
    }

    #[test]
    fn keys_keep_their_order_and_members_are_counted() {
        let t = parse(r#"{"zeta":1,"alpha":{"b":true,"a":null},"list":["x",2.5e3]}"#).unwrap();
        assert_eq!(
            lines(&t),
            [
                "{3}",
                "  zeta: 1",
                "  alpha: {2}",
                "    b: true",
                "    a: null",
                "  list: [2]",
                "    0: \"x\"",
                "    1: 2.5e3",
            ]
        );
        assert!(!t.ended_early && !t.capped);
        // Folding `alpha` skips its two members.
        assert_eq!(t.nodes[2].end, 5);
        assert_eq!(t.nodes[0].end, t.nodes.len());
    }

    #[test]
    fn a_body_cut_at_the_capture_size_reads_up_to_the_cut() {
        let t = parse(r#"{"orders":[{"id":1,"note":"first"},{"id":2,"note":"sec"#).unwrap();
        assert!(t.ended_early);
        assert_eq!(
            lines(&t),
            [
                "{1}",
                "  orders: [2]",
                "    0: {2}",
                "      id: 1",
                "      note: \"first\"",
                "    1: {2}",
                "      id: 2",
                "      note: \"sec\"",
            ]
        );
        // Cut in a key, after a colon, after a comma, in an escape.
        for t in [
            r#"{"a":1,"b"#,
            r#"{"a":"#,
            r#"[1,"#,
            r#"["x\"#,
            r#"["\u00"#,
            "[12",
        ] {
            let tree = parse(t).unwrap_or_else(|| panic!("{t}"));
            assert!(tree.ended_early, "{t}");
        }
    }

    #[test]
    fn not_json_is_none() {
        for t in [
            "hello",
            "{oops}",
            "[1 2]",
            "{\"a\" 1}",
            "<html>",
            "",
            "[1]x",
        ] {
            assert!(parse(t).is_none(), "{t}");
        }
    }

    #[test]
    fn ndjson_is_one_value_a_line() {
        let t = parse("{\"a\":1}\n{\"a\":2}\n").unwrap();
        assert_eq!(lines(&t), ["{1}", "  a: 1", "{1}", "  a: 2"]);
    }

    #[test]
    fn escapes_and_unicode_read_as_text() {
        // `\u` escapes are spelled with `B` so the source holds escapes,
        // not the characters they stand for.
        let esc = |t: &str| t.replace('B', "\\");
        let t = parse(&esc(r#"["tabBthere","Bu00e9tBu00e9","ü"]"#)).unwrap();
        assert_eq!(t.nodes[1].val, Val::Str("tab\there".into()));
        assert_eq!(t.nodes[2].val, Val::Str("été".into()));
        assert_eq!(t.nodes[3].val, Val::Str("ü".into()));
        // A character past U+FFFF is written as a surrogate pair; one
        // without its pair reads as `?`.
        let t = parse(&esc(r#"["Bu00e9Bud83dBude00!","Bud83d","Bude00x"]"#)).unwrap();
        assert_eq!(t.nodes[1].val, Val::Str("é\u{1F600}!".into()));
        assert_eq!(t.nodes[2].val, Val::Str("?".into()));
        assert_eq!(t.nodes[3].val, Val::Str("?x".into()));
    }

    #[test]
    fn bounded_in_values_depth_and_length() {
        // Many values: the tree stops at MAX_NODES.
        let big = format!("[{}]", vec!["1"; MAX_NODES * 2].join(","));
        let t = parse(&big).unwrap();
        assert!(t.capped);
        assert_eq!(t.nodes.len(), MAX_NODES);
        assert!(t.text().ends_with("Response has the whole text)\n"));
        // Deep nesting: one line past MAX_DEPTH, no recursion past it.
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        let t = parse(&deep).unwrap();
        assert_eq!(t.nodes.len(), MAX_DEPTH + 1);
        assert_eq!(t.nodes[MAX_DEPTH].val, Val::Deep("[…]"));
        assert!(!t.ended_early);
        // A long string: cut for its line.
        let long = format!("[\"{}\"]", "x".repeat(10_000));
        let t = parse(&long).unwrap();
        assert!(t.nodes[1].cut);
        assert!(line(&t.nodes[1]).len() < MAX_SCALAR + 10);
        // What it holds stays near the size of the text it read.
        let t = parse(&big).unwrap();
        assert!(t.weight() < MAX_NODES * (std::mem::size_of::<Node>() + 8));
    }
}
