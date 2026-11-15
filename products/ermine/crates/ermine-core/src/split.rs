//! Shell-like argument splitting (port of qutebrowser's `misc/split.py`, itself a cleaned-up
//! fork of Python's `shlex`).

/// Split `s` like a POSIX shell would, minus comments and with qutebrowser's quirks.
/// With `keep`, quotes, escapes and whitespace are preserved so `concat(split(s)) == s`.
pub fn split(s: &str, keep: bool) -> Vec<String> {
    let tokens = ShellLexer::new(s, keep).run();
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut spaces = String::new();
    for t in tokens {
        if !t.is_empty() && t.chars().all(char::is_whitespace) {
            spaces.push_str(&t);
        } else {
            out.push(format!("{spaces}{t}"));
            spaces.clear();
        }
    }
    if !spaces.is_empty() {
        out.push(spaces);
    }
    out
}

struct ShellLexer<'a> {
    input: &'a str,
    keep: bool,
    quoted: bool,
    escaped_state: char,
    token: String,
    state: char,
    tokens: Vec<String>,
}

const WHITESPACE: &[char] = &[' ', '\t', '\r'];
const QUOTES: &[char] = &['\'', '"'];
const ESCAPE: char = '\\';
const ESCAPED_QUOTES: &[char] = &['"'];

impl<'a> ShellLexer<'a> {
    fn new(input: &'a str, keep: bool) -> Self {
        Self {
            input,
            keep,
            quoted: false,
            escaped_state: ' ',
            token: String::new(),
            state: ' ',
            tokens: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.quoted = false;
        self.escaped_state = ' ';
        self.token.clear();
        self.state = ' ';
    }

    fn emit(&mut self) {
        let t = std::mem::take(&mut self.token);
        self.tokens.push(t);
    }

    fn run(mut self) -> Vec<String> {
        self.reset();
        for c in self.input.chars() {
            match self.state {
                ' ' => {
                    if self.keep {
                        self.token.push(c);
                    }
                    if WHITESPACE.contains(&c) {
                        if !self.token.is_empty() || self.quoted {
                            self.emit();
                            self.reset();
                        }
                    } else if c == ESCAPE {
                        self.escaped_state = 'a';
                        self.state = c;
                    } else if QUOTES.contains(&c) {
                        self.state = c;
                    } else {
                        self.token = c.to_string();
                        self.state = 'a';
                    }
                }
                q if QUOTES.contains(&q) => {
                    self.quoted = true;
                    if c == q {
                        if self.keep {
                            self.token.push(c);
                        }
                        self.state = 'a';
                    } else if c == ESCAPE && ESCAPED_QUOTES.contains(&q) {
                        if self.keep {
                            self.token.push(c);
                        }
                        self.escaped_state = q;
                        self.state = c;
                    } else {
                        self.token.push(c);
                    }
                }
                ESCAPE => {
                    // In POSIX shells, only the quote itself or the escape character may be
                    // escaped within quotes.
                    if QUOTES.contains(&self.escaped_state)
                        && c != ESCAPE
                        && c != self.escaped_state
                        && !self.keep
                    {
                        self.token.push(ESCAPE);
                    }
                    self.token.push(c);
                    self.state = self.escaped_state;
                }
                'a' => {
                    if WHITESPACE.contains(&c) {
                        self.state = ' ';
                        debug_assert!(!self.token.is_empty() || self.quoted);
                        self.emit();
                        self.reset();
                        if self.keep {
                            self.tokens.push(c.to_string());
                        }
                    } else if QUOTES.contains(&c) {
                        if self.keep {
                            self.token.push(c);
                        }
                        self.state = c;
                    } else if c == ESCAPE {
                        if self.keep {
                            self.token.push(c);
                        }
                        self.escaped_state = 'a';
                        self.state = c;
                    } else {
                        self.token.push(c);
                    }
                }
                other => unreachable!("invalid lexer state {other:?}"),
            }
        }
        if self.state == ESCAPE && !self.keep {
            self.token.push(ESCAPE);
        }
        if !self.token.is_empty() || self.quoted {
            self.emit();
        }
        self.tokens
    }
}

const SIMPLE_WS: &[char] = &['\n', '\t', ' '];

/// Split on whitespace, optionally keeping it attached to the following part, with an optional
/// maximum number of splits (`None` = unlimited, `Some(0)` = no split).
pub fn simple_split(s: &str, keep: bool, maxsplit: Option<usize>) -> Vec<String> {
    if maxsplit == Some(0) {
        return vec![if keep {
            s.to_string()
        } else {
            s.trim_matches(SIMPLE_WS).to_string()
        }];
    }
    let maxsplit = maxsplit.unwrap_or(usize::MAX);

    // keep=false follows Python's `str.split(maxsplit=...)`: runs of whitespace are one split
    // point. keep=true mirrors `re.split` with a capture group: [part, ws, part, ws, ...].
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut splits = 0;
    let mut in_ws_run = false;
    for c in s.chars() {
        let is_ws = SIMPLE_WS.contains(&c);
        if is_ws && (splits < maxsplit || (!keep && in_ws_run)) {
            if keep {
                parts.push(std::mem::take(&mut current));
                parts.push(c.to_string());
                splits += 1;
            } else if !in_ws_run {
                parts.push(std::mem::take(&mut current));
                parts.push(c.to_string());
                splits += 1;
                in_ws_run = true;
            }
            continue;
        }
        in_ws_run = false;
        current.push(c);
    }
    parts.push(current);

    if keep {
        // Combine whitespace with the element following it.
        let mut out = Vec::new();
        let mut ws = String::new();
        for part in parts {
            if part.is_empty() {
                continue;
            } else if part.chars().all(|c| SIMPLE_WS.contains(&c)) {
                ws.push_str(&part);
            } else {
                out.push(format!("{ws}{part}"));
                ws.clear();
            }
        }
        if !ws.is_empty() {
            out.push(ws);
        }
        out
    } else {
        let mut words: Vec<String> = parts.into_iter().step_by(2).collect();
        if let Some(last) = words.last_mut() {
            *last = last.trim_end().to_string();
        }
        words.into_iter().filter(|p| !p.is_empty()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Format: input/split|output|without|keep/split|output|with|keep/
    const TEST_DATA: &str = r#"one two/one|two/one| two/
one "two three" four/one|two three|four/one| "two three"| four/
one 'two three' four/one|two three|four/one| 'two three'| four/
one "two\" three" four/one|two" three|four/one| "two\" three"| four/
one 'two'\'' three' four/one|two' three|four/one| 'two'\'' three'| four/
one "two three/one|two three/one| "two three/
one 'two three/one|two three/one| 'two three/
one\/one\/one\/
one "two\/one|two\/one| "two\/
one /one/one| /
open -t i/open|-t|i/open| -t| i/
foo bar/foo|bar/foo| bar/
 foo bar/foo|bar/ foo| bar/
 foo bar /foo|bar/ foo| bar| /
foo   bar    bla     fasel/foo|bar|bla|fasel/foo|   bar|    bla|     fasel/
x y  z              xxxx/x|y|z|xxxx/x| y|  z|              xxxx/
\x bar/x|bar/\x| bar/
\ x bar/ x|bar/\ x| bar/
\ bar/ bar/\ bar/
foo \x bar/foo|x|bar/foo| \x| bar/
foo \ x bar/foo| x|bar/foo| \ x| bar/
foo \ bar/foo| bar/foo| \ bar/
foo "bar" bla/foo|bar|bla/foo| "bar"| bla/
"foo" "bar" "bla"/foo|bar|bla/"foo"| "bar"| "bla"/
"foo" bar "bla"/foo|bar|bla/"foo"| bar| "bla"/
"foo" bar bla/foo|bar|bla/"foo"| bar| bla/
foo 'bar' bla/foo|bar|bla/foo| 'bar'| bla/
'foo' 'bar' 'bla'/foo|bar|bla/'foo'| 'bar'| 'bla'/
'foo' bar 'bla'/foo|bar|bla/'foo'| bar| 'bla'/
'foo' bar bla/foo|bar|bla/'foo'| bar| bla/
blurb foo"bar"bar"fasel" baz/blurb|foobarbarfasel|baz/blurb| foo"bar"bar"fasel"| baz/
blurb foo'bar'bar'fasel' baz/blurb|foobarbarfasel|baz/blurb| foo'bar'bar'fasel'| baz/
""//""/
''//''/
foo "" bar/foo||bar/foo| ""| bar/
foo '' bar/foo||bar/foo| ''| bar/
foo "" "" "" bar/foo||||bar/foo| ""| ""| ""| bar/
foo '' '' '' bar/foo||||bar/foo| ''| ''| ''| bar/
\"/"/\"/
"\""/"/"\""/
"foo\ bar"/foo\ bar/"foo\ bar"/
"foo\\ bar"/foo\ bar/"foo\\ bar"/
"foo\\ bar\""/foo\ bar"/"foo\\ bar\""/
"foo\\" bar\"/foo\|bar"/"foo\\"| bar\"/
"foo\\ bar\" dfadf"/foo\ bar" dfadf/"foo\\ bar\" dfadf"/
"foo\\\ bar\" dfadf"/foo\\ bar" dfadf/"foo\\\ bar\" dfadf"/
"foo\\\x bar\" dfadf"/foo\\x bar" dfadf/"foo\\\x bar\" dfadf"/
"foo\x bar\" dfadf"/foo\x bar" dfadf/"foo\x bar\" dfadf"/
\'/'/\'/
'foo\ bar'/foo\ bar/'foo\ bar'/
'foo\\ bar'/foo\\ bar/'foo\\ bar'/
"foo\\\x bar\" df'a\ 'df"/foo\\x bar" df'a\ 'df/"foo\\\x bar\" df'a\ 'df"/
\"foo/"foo/\"foo/
\"foo\x/"foox/\"foo\x/
"foo\x"/foo\x/"foo\x"/
"foo\ "/foo\ /"foo\ "/
foo\ xx/foo xx/foo\ xx/
foo\ x\x/foo xx/foo\ x\x/
foo\ x\x\"/foo xx"/foo\ x\x\"/
"foo\ x\x"/foo\ x\x/"foo\ x\x"/
"foo\ x\x\\"/foo\ x\x\/"foo\ x\x\\"/
"foo\ x\x\\""foobar"/foo\ x\x\foobar/"foo\ x\x\\""foobar"/
"foo\ x\x\\"\'"foobar"/foo\ x\x\'foobar/"foo\ x\x\\"\'"foobar"/
"foo\ x\x\\"\'"fo'obar"/foo\ x\x\'fo'obar/"foo\ x\x\\"\'"fo'obar"/
"foo\ x\x\\"\'"fo'obar" 'don'\''t'/foo\ x\x\'fo'obar|don't/"foo\ x\x\\"\'"fo'obar"| 'don'\''t'/
"foo\ x\x\\"\'"fo'obar" 'don'\''t' \\/foo\ x\x\'fo'obar|don't|\/"foo\ x\x\\"\'"fo'obar"| 'don'\''t'| \\/
foo\ bar/foo bar/foo\ bar/
:-) ;-)/:-)|;-)/:-)| ;-)/
áéíóú/áéíóú/áéíóú/
"#;

    fn cases() -> Vec<(String, Vec<String>, Vec<String>)> {
        let mut out: Vec<_> = TEST_DATA
            .lines()
            .filter(|l| !l.is_empty())
            .map(|line| {
                let data: Vec<&str> = line.split('/').collect();
                let split_list = |s: &str| s.split('|').map(str::to_string).collect::<Vec<_>>();
                (
                    data[0].to_string(),
                    split_list(data[1]),
                    split_list(data[2]),
                )
            })
            .collect();
        out.push((String::new(), vec![], vec![]));
        out
    }

    #[test]
    fn split_without_keep() {
        for (inp, expected, _) in cases() {
            let expected: Vec<String> = if inp.is_empty() { vec![] } else { expected };
            assert_eq!(split(&inp, false), expected, "{inp:?}");
        }
    }

    #[test]
    fn split_keep_matches_expected_and_rejoins() {
        for (inp, _, expected) in cases() {
            let items = split(&inp, true);
            assert_eq!(items.concat(), inp, "{inp:?}");
            let expected: Vec<String> = if inp.is_empty() { vec![] } else { expected };
            assert_eq!(items, expected, "{inp:?}");
        }
    }

    #[test]
    fn simple_split_matches_str_split() {
        let tests: &[(&str, &[&str])] = &[
            (" foo bar", &[" foo", " bar"]),
            ("foobar", &["foobar"]),
            ("   foo  bar baz  ", &["   foo", "  bar", " baz", "  "]),
            ("f\ti\ts\th", &["f", "\ti", "\ts", "\th"]),
            ("foo\nbar", &["foo", "\nbar"]),
        ];
        for (input, keep_expected) in tests {
            let expected: Vec<String> = input.split_whitespace().map(str::to_string).collect();
            assert_eq!(simple_split(input, false, None), expected, "{input:?}");
            assert_eq!(
                simple_split(input, true, None),
                *keep_expected,
                "{input:?} keep"
            );
        }
        assert_eq!(
            simple_split("foo bar baz", false, Some(1)),
            vec!["foo", "bar baz"]
        );
        assert_eq!(
            simple_split("  foo bar baz  ", false, Some(0)),
            vec!["foo bar baz"]
        );
        assert_eq!(simple_split("foo  bar", true, Some(0)), vec!["foo  bar"]);
        assert_eq!(
            simple_split("--foo -v bar baz", false, Some(2)),
            vec!["--foo", "-v", "bar baz"]
        );
        assert_eq!(
            simple_split("-t   foo bar", false, Some(1)),
            vec!["-t", "foo bar"]
        );
        assert_eq!(
            simple_split("a b  c d", false, Some(1)),
            vec!["a", "b  c d"]
        );
        assert_eq!(simple_split("  a   b ", false, None), vec!["a", "b"]);
    }
}
