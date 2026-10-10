//! LSP snippet syntax (`insertTextFormat = 2`): `$1`, `${1}`,
//! `${1:placeholder}` (nested), `${1|a,b|}` choices, `$0`, variables
//! (`$TM_FILENAME`, `${VAR:default}` - the default, or nothing), and `\`
//! escapes (`\$`, `\}`, `\\`, `\,` / `\|` inside a choice).
//!
//! Pure: [`parse`] turns a snippet into the plain text it inserts plus the
//! tab stops as char ranges into that text. The buffer's snippet session
//! (`Buffer::accept_completion`) walks them with `Tab` / `S-Tab`.

/// One tab stop: every place its index appears (a mirror is the same
/// index twice). Ranges are char offsets into [`Snippet::text`], end
/// exclusive; the first one is the primary (the one typing goes into).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub index: u32,
    pub ranges: Vec<(usize, usize)>,
    /// `${1|a,b|}`: the choices, the first of which is inserted.
    pub choices: Option<Vec<String>>,
}

/// A parsed snippet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    /// What goes into the buffer.
    pub text: String,
    /// The stops in visiting order: `$1`, `$2`, ... then `$0` last (an
    /// implicit `$0` at the end of the text when the snippet has none).
    pub stops: Vec<Stop>,
}

impl Snippet {
    /// True when there is nothing to visit but the final position.
    #[must_use]
    pub fn is_trivial(&self) -> bool {
        self.stops.iter().all(|s| s.index == 0)
    }
}

struct Parser<'a> {
    src: Vec<char>,
    pos: usize,
    out: String,
    out_len: usize,
    stops: Vec<Stop>,
    _p: std::marker::PhantomData<&'a ()>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.src.get(self.pos).copied()
    }

    fn push(&mut self, c: char) {
        self.out.push(c);
        self.out_len += 1;
    }

    fn record(&mut self, index: u32, range: (usize, usize), choices: Option<Vec<String>>) {
        match self.stops.iter_mut().find(|s| s.index == index) {
            Some(s) => {
                s.ranges.push(range);
                if s.choices.is_none() {
                    s.choices = choices;
                }
            }
            None => self.stops.push(Stop {
                index,
                ranges: vec![range],
                choices,
            }),
        }
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        self.src[start..self.pos]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }

    fn name(&mut self) -> Option<String> {
        let start = self.pos;
        if !self
            .peek()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        {
            return None;
        }
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            self.pos += 1;
        }
        Some(self.src[start..self.pos].iter().collect())
    }

    /// Text up to an unescaped char in `stop` (not consumed); `}` nesting
    /// is handled by the caller through recursion.
    fn body(&mut self, in_placeholder: bool) {
        while let Some(c) = self.peek() {
            match c {
                '\\' => {
                    let next = self.src.get(self.pos + 1).copied();
                    match next {
                        Some(n @ ('$' | '}' | '\\')) => {
                            self.pos += 2;
                            self.push(n);
                        }
                        _ => {
                            self.pos += 1;
                            self.push('\\');
                        }
                    }
                }
                '}' if in_placeholder => return,
                '$' => self.dollar(),
                _ => {
                    self.pos += 1;
                    self.push(c);
                }
            }
        }
    }

    fn dollar(&mut self) {
        let save = self.pos;
        self.pos += 1;
        if let Some(n) = self.number() {
            let at = self.out_len;
            self.record(n, (at, at), None);
            return;
        }
        if self.peek() == Some('{') {
            self.pos += 1;
            if let Some(n) = self.number() {
                match self.peek() {
                    Some('}') => {
                        self.pos += 1;
                        let at = self.out_len;
                        self.record(n, (at, at), None);
                        return;
                    }
                    Some(':') => {
                        self.pos += 1;
                        let start = self.out_len;
                        self.body(true);
                        if self.peek() == Some('}') {
                            self.pos += 1;
                        }
                        let end = self.out_len;
                        self.record(n, (start, end), None);
                        return;
                    }
                    Some('|') => {
                        self.pos += 1;
                        if let Some(choices) = self.choices() {
                            let start = self.out_len;
                            let first = choices.first().cloned().unwrap_or_default();
                            for c in first.chars() {
                                self.push(c);
                            }
                            let end = self.out_len;
                            self.record(n, (start, end), Some(choices));
                            return;
                        }
                    }
                    _ => {}
                }
            } else if let Some(_var) = self.name() {
                // Variables: the default when given, else nothing (kludge
                // resolves none of them).
                match self.peek() {
                    Some('}') => {
                        self.pos += 1;
                        return;
                    }
                    Some(':') => {
                        self.pos += 1;
                        self.body(true);
                        if self.peek() == Some('}') {
                            self.pos += 1;
                        }
                        return;
                    }
                    _ => {}
                }
            }
        } else if self.name().is_some() {
            return;
        }
        // Not a snippet construct: a literal `$`.
        self.pos = save + 1;
        self.push('$');
    }

    /// `a,b|}` after `${n|`: the comma-separated choices.
    fn choices(&mut self) -> Option<Vec<String>> {
        let save = self.pos;
        let mut out = Vec::new();
        let mut cur = String::new();
        while let Some(c) = self.peek() {
            self.pos += 1;
            match c {
                '\\' => {
                    if let Some(n) = self.peek() {
                        self.pos += 1;
                        cur.push(n);
                    }
                }
                ',' => out.push(std::mem::take(&mut cur)),
                '|' if self.peek() == Some('}') => {
                    self.pos += 1;
                    out.push(cur);
                    return Some(out);
                }
                _ => cur.push(c),
            }
        }
        self.pos = save;
        None
    }
}

/// Parse an LSP snippet.
#[must_use]
pub fn parse(src: &str) -> Snippet {
    let mut p = Parser {
        src: src.chars().collect(),
        pos: 0,
        out: String::new(),
        out_len: 0,
        stops: Vec::new(),
        _p: std::marker::PhantomData,
    };
    p.body(false);
    let end = p.out_len;
    let mut stops = p.stops;
    stops.sort_by_key(|s| if s.index == 0 { u32::MAX } else { s.index });
    if !stops.iter().any(|s| s.index == 0) {
        stops.push(Stop {
            index: 0,
            ranges: vec![(end, end)],
            choices: None,
        });
    }
    Snippet { text: p.out, stops }
}

/// Char offset `n` of `text` as `(row, col)` (rows split on `\n`).
#[must_use]
pub fn offset_to_row_col(text: &str, n: usize) -> (usize, usize) {
    let (mut row, mut col) = (0, 0);
    for c in text.chars().take(n) {
        if c == '\n' {
            row += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    (row, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(s: &Snippet, i: u32) -> &Stop {
        s.stops.iter().find(|x| x.index == i).unwrap()
    }

    fn texts(s: &Snippet, i: u32) -> Vec<String> {
        stop(s, i)
            .ranges
            .iter()
            .map(|(a, b)| s.text.chars().skip(*a).take(b - a).collect())
            .collect()
    }

    #[test]
    fn plain_text_gets_an_implicit_final_stop() {
        let s = parse("println");
        assert_eq!(s.text, "println");
        assert_eq!(s.stops.len(), 1);
        assert_eq!(s.stops[0].index, 0);
        assert_eq!(s.stops[0].ranges, vec![(7, 7)]);
        assert!(s.is_trivial());
    }

    #[test]
    fn placeholders_and_order() {
        let s = parse("fn ${1:name}(${2:arg}) {\n    $0\n}");
        assert_eq!(s.text, "fn name(arg) {\n    \n}");
        let order: Vec<u32> = s.stops.iter().map(|x| x.index).collect();
        assert_eq!(order, vec![1, 2, 0]);
        assert_eq!(texts(&s, 1), vec!["name"]);
        assert_eq!(texts(&s, 2), vec!["arg"]);
        assert_eq!(offset_to_row_col(&s.text, stop(&s, 0).ranges[0].0), (1, 4));
    }

    #[test]
    fn bare_and_braced_stops() {
        let s = parse("foo($1, ${2})$0");
        assert_eq!(s.text, "foo(, )");
        assert_eq!(stop(&s, 1).ranges, vec![(4, 4)]);
        assert_eq!(stop(&s, 2).ranges, vec![(6, 6)]);
        assert_eq!(stop(&s, 0).ranges, vec![(7, 7)]);
    }

    #[test]
    fn choices_insert_the_first() {
        let s = parse("let x = ${1|true,false|};");
        assert_eq!(s.text, "let x = true;");
        assert_eq!(
            stop(&s, 1).choices,
            Some(vec!["true".to_string(), "false".to_string()])
        );
        assert_eq!(texts(&s, 1), vec!["true"]);
    }

    #[test]
    fn nested_placeholders() {
        let s = parse("${1:outer ${2:inner} tail}");
        assert_eq!(s.text, "outer inner tail");
        assert_eq!(texts(&s, 1), vec!["outer inner tail"]);
        assert_eq!(texts(&s, 2), vec!["inner"]);
    }

    #[test]
    fn escapes_and_literal_dollars() {
        let s = parse("cost \\$5 \\} \\\\ $ end ${1:a\\}b}");
        assert_eq!(s.text, "cost $5 } \\ $ end a}b");
        assert_eq!(texts(&s, 1), vec!["a}b"]);
    }

    #[test]
    fn mirrors_share_an_index() {
        let s = parse("${1:i} = ${1:i} + 1; $1");
        assert_eq!(s.text, "i = i + 1; ");
        assert_eq!(texts(&s, 1), vec!["i", "i", ""]);
    }

    #[test]
    fn variables_use_their_default() {
        let s = parse("$TM_FILENAME ${TM_SELECTED_TEXT:sel} ${UNKNOWN}x");
        assert_eq!(s.text, " sel x");
    }
}
