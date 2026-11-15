//! A response body as readable JSON (3.18.0, plan
//! `docs/plans/pluck-http.md`): "can the response have some basic json
//! formatting. it is hard to read." Two-space indent, keys in the order
//! they came, each piece tagged with what it is (`Tone`) so the detail
//! view colours it.
//!
//! Hand-written rather than `serde_json` with `preserve_order`: that
//! feature would change the order of every `serde_json::Map` in Pluck,
//! and a `Value` round trip rewrites numbers (`1.0` → `1`, a 20-digit id
//! loses digits). Here every string and number is kept byte for byte as
//! the server sent it; only whitespace changes. Anything that is not
//! JSON (or nests past `DEPTH`) gives None, and the body is shown as it
//! came.

use crate::sources::Tone;

/// Deeper than this is shown as it came (no stack to blow).
const DEPTH: usize = 256;

/// A formatted body: its lines, each a run of pieces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pretty {
    pub lines: Vec<Vec<(Tone, String)>>,
}

impl Pretty {
    /// The formatted text (what `Ctrl+j` copies).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for (_, t) in line {
                out.push_str(t);
            }
        }
        out
    }
}

/// `src` pretty-printed, or None when it is not one JSON value (with
/// whitespace around it).
pub fn pretty(src: &str) -> Option<Pretty> {
    let mut p = Parser {
        s: src.as_bytes(),
        src,
        at: 0,
        out: Pretty {
            lines: vec![Vec::new()],
        },
    };
    p.ws();
    p.value(0)?;
    p.ws();
    (p.at == p.s.len()).then_some(p.out)
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    at: usize,
    out: Pretty,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self
            .s
            .get(self.at)
            .is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.at += 1;
        }
    }

    fn put(&mut self, tone: Tone, t: &str) {
        if let Some(line) = self.out.lines.last_mut() {
            line.push((tone, t.to_string()));
        }
    }

    fn newline(&mut self, depth: usize) {
        let mut line = Vec::new();
        if depth > 0 {
            line.push((Tone::Text, "  ".repeat(depth)));
        }
        self.out.lines.push(line);
    }

    fn value(&mut self, depth: usize) -> Option<()> {
        if depth > DEPTH {
            return None;
        }
        match *self.s.get(self.at)? {
            b'{' => self.container(depth, b'}', true),
            b'[' => self.container(depth, b']', false),
            b'"' => {
                let t = self.string()?;
                self.put(Tone::Str, t);
                Some(())
            }
            b't' => self.word("true"),
            b'f' => self.word("false"),
            b'n' => self.word("null"),
            b'-' | b'0'..=b'9' => {
                let t = self.number()?;
                self.put(Tone::Num, t);
                Some(())
            }
            _ => None,
        }
    }

    fn word(&mut self, w: &'static str) -> Option<()> {
        if self.s[self.at..].starts_with(w.as_bytes()) {
            self.at += w.len();
            self.put(Tone::Lit, w);
            Some(())
        } else {
            None
        }
    }

    /// An object (`keyed`) or an array: `{}` / `[]` when empty, else one
    /// entry per line, indented.
    fn container(&mut self, depth: usize, close: u8, keyed: bool) -> Option<()> {
        let (open, shut) = if keyed { ("{", "}") } else { ("[", "]") };
        self.at += 1;
        self.ws();
        if self.s.get(self.at) == Some(&close) {
            self.at += 1;
            self.put(Tone::Punct, &format!("{open}{shut}"));
            return Some(());
        }
        self.put(Tone::Punct, open);
        loop {
            self.newline(depth + 1);
            if keyed {
                if self.s.get(self.at) != Some(&b'"') {
                    return None;
                }
                let k = self.string()?;
                self.put(Tone::Key, k);
                self.ws();
                if self.s.get(self.at) != Some(&b':') {
                    return None;
                }
                self.at += 1;
                self.put(Tone::Punct, ":");
                self.put(Tone::Text, " ");
                self.ws();
            }
            self.value(depth + 1)?;
            self.ws();
            match *self.s.get(self.at)? {
                b',' => {
                    self.at += 1;
                    self.put(Tone::Punct, ",");
                    self.ws();
                }
                c if c == close => {
                    self.at += 1;
                    self.newline(depth);
                    self.put(Tone::Punct, shut);
                    return Some(());
                }
                _ => return None,
            }
        }
    }

    /// A string, quotes and escapes as written.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.at;
        self.at += 1;
        loop {
            match *self.s.get(self.at)? {
                b'"' => {
                    self.at += 1;
                    return Some(&self.src[start..self.at]);
                }
                b'\\' => match *self.s.get(self.at + 1)? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.at += 2,
                    b'u' => {
                        let hex = self.s.get(self.at + 2..self.at + 6)?;
                        if !hex.iter().all(u8::is_ascii_hexdigit) {
                            return None;
                        }
                        self.at += 6;
                    }
                    _ => return None,
                },
                c if c < 0x20 => return None,
                _ => self.at += 1,
            }
        }
    }

    /// A number as JSON writes one: `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`.
    fn number(&mut self) -> Option<&'a str> {
        let start = self.at;
        let digits = |p: &mut Self| {
            let from = p.at;
            while p.s.get(p.at).is_some_and(u8::is_ascii_digit) {
                p.at += 1;
            }
            p.at > from
        };
        if self.s.get(self.at) == Some(&b'-') {
            self.at += 1;
        }
        if self.s.get(self.at) == Some(&b'0') {
            self.at += 1;
        } else if !digits(self) {
            return None;
        }
        if self.s.get(self.at) == Some(&b'.') {
            self.at += 1;
            if !digits(self) {
                return None;
            }
        }
        if matches!(self.s.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.s.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !digits(self) {
                return None;
            }
        }
        Some(&self.src[start..self.at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_and_arrays_indent_by_two_keeping_key_order_and_lexemes() {
        let p = pretty(
            r#"{"zeta":1,"alpha":[true,null,{"n":-1.50e+3}],"e":{},"a":[], "s":"x\"y\u00e9"}"#,
        )
        .expect("JSON");
        assert_eq!(
            p.text(),
            "{\n  \"zeta\": 1,\n  \"alpha\": [\n    true,\n    null,\n    {\n      \"n\": -1.50e+3\n    }\n  ],\n  \"e\": {},\n  \"a\": [],\n  \"s\": \"x\\\"y\\u00e9\"\n}"
        );
        // A big id keeps every digit (a serde_json Value would not).
        assert_eq!(
            pretty("[12345678901234567890123]").unwrap().text(),
            "[\n  12345678901234567890123\n]"
        );
        // Tones: the key, the punctuation, a string, a number, a literal.
        let p = pretty(r#"{"k":"v","n":2,"b":false}"#).unwrap();
        let tones: Vec<Tone> = p.lines[1].iter().map(|(t, _)| *t).collect();
        assert_eq!(
            tones,
            [
                Tone::Text,
                Tone::Key,
                Tone::Punct,
                Tone::Text,
                Tone::Str,
                Tone::Punct
            ]
        );
        assert_eq!(p.lines[2][4], (Tone::Num, "2".to_string()));
        assert_eq!(p.lines[3][4], (Tone::Lit, "false".to_string()));
    }

    #[test]
    fn what_is_not_json_gives_none() {
        for bad in [
            "",
            "hello",
            "{\"a\":1",
            "{\"a\" 1}",
            "[1,]",
            "{a:1}",
            "[01]",
            "[1.]",
            "\"tab\tinside\"",
            "\"bad \\x escape\"",
            "{} trailing",
            "<html></html>",
        ] {
            assert_eq!(pretty(bad), None, "{bad:?}");
        }
        // Whitespace around one value is fine; scalars are JSON too.
        assert_eq!(pretty("  \n 42 \n").unwrap().text(), "42");
        // Past the depth limit: shown as it came.
        let deep = format!("{}{}", "[".repeat(DEPTH + 2), "]".repeat(DEPTH + 2));
        assert_eq!(pretty(&deep), None);
    }
}
