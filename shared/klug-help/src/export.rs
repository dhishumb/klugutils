//! The help as data, for one search over every product's keys (Pluck's
//! Keys source). Each product prints it from the same [`Help`] its help
//! view shows, as `<product> keys [--json|--tsv] [query]`: `--json` is
//! [`Help::to_json`], `--tsv` is [`Help::to_tsv`], and a query narrows the
//! rows first with [`Help::filter`].

use crate::nav::topic_of;
use crate::{Help, Section};

/// The version of [`Help::to_json`]'s shape; a change to the fields bumps
/// it.
pub const SCHEMA: u32 = 1;

impl Section {
    /// The section as the export names it: `type`, `shared`, `product`.
    pub fn id(self) -> &'static str {
        match self {
            Section::Type => "type",
            Section::Shared => "shared",
            Section::Product => "product",
        }
    }
}

/// `s` as a JSON string, quotes included: `"` and `\` escaped, control
/// characters as `\n` `\r` `\t` `\b` `\f` or `\u00XX`, everything else
/// (non-ASCII included) as it is.
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `s` as one TSV field: tabs, newlines and other control characters
/// become spaces.
fn tsv_field(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl Help {
    /// The help as one line of JSON, rows in table order:
    /// `{"schema":1,"product":"…","keys":[{"keys":"…","what":"…",
    /// "topic":"…","section":"type|shared|product"}]}`. `product` is the
    /// command's name (`pluck`), `topic` the row's topic
    /// ([`crate::topic_of`]).
    pub fn to_json(&self, product: &str) -> String {
        let rows: Vec<String> = self
            .rows()
            .into_iter()
            .map(|r| {
                format!(
                    "{{\"keys\":{},\"what\":{},\"topic\":{},\"section\":{}}}",
                    json_string(&r.keys),
                    json_string(&r.what),
                    json_string(topic_of(r)),
                    json_string(r.section.id())
                )
            })
            .collect();
        format!(
            "{{\"schema\":{SCHEMA},\"product\":{},\"keys\":[{}]}}",
            json_string(product),
            rows.join(",")
        )
    }

    /// The help as TSV, rows in table order after a header line
    /// `keys<TAB>what<TAB>topic<TAB>section`; no field holds a tab or a
    /// newline. Every line ends with `\n`.
    pub fn to_tsv(&self) -> String {
        let mut out = String::from("keys\twhat\ttopic\tsection\n");
        for r in self.rows() {
            let fields = [
                tsv_field(&r.keys),
                tsv_field(&r.what),
                tsv_field(topic_of(r)),
                r.section.id().to_string(),
            ];
            out.push_str(&fields.join("\t"));
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Common;

    /// A JSON value, enough for the round trip.
    #[derive(Debug, PartialEq)]
    enum J {
        Num(f64),
        Str(String),
        Arr(Vec<J>),
        Obj(Vec<(String, J)>),
    }

    impl J {
        fn get(&self, k: &str) -> &J {
            match self {
                J::Obj(kv) => &kv.iter().find(|(x, _)| x == k).expect(k).1,
                _ => panic!("not an object"),
            }
        }
        fn str(&self) -> &str {
            match self {
                J::Str(s) => s,
                _ => panic!("not a string: {self:?}"),
            }
        }
    }

    /// A strict little parser: objects, arrays, strings (every escape),
    /// integers; anything else, or trailing text, panics.
    struct P<'a> {
        s: &'a [u8],
        i: usize,
    }

    impl P<'_> {
        fn parse(text: &str) -> J {
            let mut p = P {
                s: text.as_bytes(),
                i: 0,
            };
            let v = p.value();
            assert_eq!(p.i, p.s.len(), "trailing text");
            v
        }
        fn peek(&self) -> u8 {
            self.s[self.i]
        }
        fn eat(&mut self, b: u8) {
            assert_eq!(self.peek() as char, b as char, "at {}", self.i);
            self.i += 1;
        }
        fn value(&mut self) -> J {
            match self.peek() {
                b'{' => {
                    self.eat(b'{');
                    let mut kv = Vec::new();
                    if self.peek() == b'}' {
                        self.eat(b'}');
                        return J::Obj(kv);
                    }
                    loop {
                        let k = self.string();
                        self.eat(b':');
                        kv.push((k, self.value()));
                        if self.peek() == b',' {
                            self.eat(b',');
                        } else {
                            self.eat(b'}');
                            return J::Obj(kv);
                        }
                    }
                }
                b'[' => {
                    self.eat(b'[');
                    let mut v = Vec::new();
                    if self.peek() == b']' {
                        self.eat(b']');
                        return J::Arr(v);
                    }
                    loop {
                        v.push(self.value());
                        if self.peek() == b',' {
                            self.eat(b',');
                        } else {
                            self.eat(b']');
                            return J::Arr(v);
                        }
                    }
                }
                b'"' => J::Str(self.string()),
                _ => {
                    let start = self.i;
                    while self.i < self.s.len() && self.peek().is_ascii_digit() {
                        self.i += 1;
                    }
                    assert!(self.i > start, "unexpected byte at {start}");
                    J::Num(
                        std::str::from_utf8(&self.s[start..self.i])
                            .unwrap()
                            .parse()
                            .unwrap(),
                    )
                }
            }
        }
        fn string(&mut self) -> String {
            self.eat(b'"');
            let mut out: Vec<u8> = Vec::new();
            loop {
                let b = self.peek();
                self.i += 1;
                match b {
                    b'"' => return String::from_utf8(out).unwrap(),
                    b'\\' => {
                        let e = self.peek();
                        self.i += 1;
                        let c = match e {
                            b'"' => '"',
                            b'\\' => '\\',
                            b'/' => '/',
                            b'n' => '\n',
                            b'r' => '\r',
                            b't' => '\t',
                            b'b' => '\u{8}',
                            b'f' => '\u{c}',
                            b'u' => {
                                let hex = std::str::from_utf8(&self.s[self.i..self.i + 4]).unwrap();
                                self.i += 4;
                                char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()
                            }
                            _ => panic!("bad escape {}", e as char),
                        };
                        let mut buf = [0; 4];
                        out.extend(c.encode_utf8(&mut buf).as_bytes());
                    }
                    b if b < 0x20 => panic!("raw control byte {b} in a string"),
                    b => out.push(b),
                }
            }
        }
    }

    fn awkward() -> Help {
        let mut h = Help::new("Demo", "cmd");
        h.typed("⌘;", "type a \"command\": split, tab\tnew");
        h.shared(Common::Help, "", &["⌘?", "F1"]);
        h.product(
            "panes  ⌘p",
            "\\",
            "back\\slash\nand a new line\r\u{1}\u{1f}",
        );
        h.product("", "←/→", "héllo — ünïcode 日本");
        h
    }

    #[test]
    fn json_escapes_and_reads_back() {
        let h = awkward();
        let text = h.to_json("demo");
        assert!(!text.contains('\n') && !text.contains('\t'), "{text}");
        assert!(
            text.contains("\\u0001") && text.contains("\\u001f"),
            "{text}"
        );
        assert!(text.contains("日本"), "non-ASCII stays as it is: {text}");
        let v = P::parse(&text);
        assert_eq!(v.get("schema"), &J::Num(1.0));
        assert_eq!(v.get("product").str(), "demo");
        let J::Arr(keys) = v.get("keys") else {
            panic!("keys is not an array")
        };
        let rows = h.rows();
        assert_eq!(keys.len(), rows.len());
        for (k, r) in keys.iter().zip(rows) {
            assert_eq!(k.get("keys").str(), r.keys);
            assert_eq!(k.get("what").str(), r.what);
            assert_eq!(k.get("topic").str(), topic_of(r));
            assert_eq!(k.get("section").str(), r.section.id());
        }
        let sections: Vec<&str> = keys.iter().map(|k| k.get("section").str()).collect();
        assert_eq!(sections, vec!["type", "shared", "product", "product"]);
        let topics: Vec<&str> = keys.iter().map(|k| k.get("topic").str()).collect();
        assert_eq!(topics, vec!["Type", "Shared", "panes  ⌘p", "other"]);
        assert_eq!(
            P::parse(&Help::new("X", "").to_json("x\"y")),
            J::Obj(vec![
                ("schema".into(), J::Num(1.0)),
                ("product".into(), J::Str("x\"y".into())),
                ("keys".into(), J::Arr(vec![])),
            ])
        );
    }

    #[test]
    fn every_char_survives_the_json_string() {
        let all: String = (0u32..0x250).filter_map(char::from_u32).collect();
        let back = P::parse(&json_string(&all));
        assert_eq!(back, J::Str(all));
    }

    #[test]
    fn tsv_fields_hold_no_tabs_or_newlines() {
        let h = awkward();
        let text = h.to_tsv();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "keys\twhat\ttopic\tsection");
        assert_eq!(lines.len(), 1 + h.rows().len());
        for l in &lines {
            let fields: Vec<&str> = l.split('\t').collect();
            assert_eq!(fields.len(), 4, "{l:?}");
            for f in fields {
                assert!(!f.chars().any(|c| c.is_control()), "{f:?} in {l:?}");
            }
        }
        assert_eq!(
            lines[1],
            "⌘;\ttype a \"command\": split, tab new\tType\ttype"
        );
        assert_eq!(lines[4], "←/→\théllo — ünïcode 日本\tother\tproduct");
        assert!(text.ends_with('\n'));
    }
}
