//! Source-scan glyph guard. The render guard
//! (`app::glyph_guard_tests`) only sees the screens it drives; this
//! one reads every string and char literal in `crates/*/src` and fails
//! on any character outside ASCII + box-drawing / block elements
//! (U+2500..U+259F), so a glyph in a state no test renders (a loading
//! title, an overlay footer, a status message) is caught too.
//!
//! Skipped: comments (`//`, `///`, `//!`, `/* */`), `#[cfg(test)]`
//! items and the files of `#[cfg(test)] mod x;` declarations,
//! literals inside a `dlog(..)` call (a debug log file, never drawn),
//! and the `ALLOW` list below. `vendor/` is outside `crates/` and
//! never walked. `\u{..}` escapes are decoded, so an escape can't
//! smuggle a glyph past the scan.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// `(file suffix, text on the line, why)`. Keyed by line text rather
/// than line number so an edit above an entry doesn't break the guard.
const ALLOW: &[(&str, &str, &str)] = &[
    (
        "kludge-buffer/src/decorations.rs",
        "const SPACE_GLYPH_UNICODE: &str",
        "opt-in `[editor] unicode_whitespace_glyphs`; ASCII is the default",
    ),
    (
        "kludge-buffer/src/decorations.rs",
        "const TAB_GLYPH_UNICODE: &str",
        "opt-in `[editor] unicode_whitespace_glyphs`; ASCII is the default",
    ),
    (
        "kludge-config/src/lib.rs",
        "# Whitespace as `",
        "DEFAULT_TOML comment naming the opt-in glyphs; written to config.toml, not drawn",
    ),
    (
        "kludge-agents/src/plan.rs",
        "strip_prefix(\"\u{2022} \")",
        "parses a bullet in model output; never drawn",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "\"-\" | \"*\" | \"\u{2022}\"",
        "parses a bullet in model output; never drawn",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "strip_prefix(\"\u{2022} \")",
        "parses a bullet in model output; never drawn",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "starts_with(\"\u{2022} \")",
        "parses a bullet in model output; never drawn",
    ),
];

fn allowed(c: char) -> bool {
    c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)
}

/// One offending character: 1-based line and the char.
#[derive(Debug, PartialEq)]
struct Hit {
    line: usize,
    ch: char,
}

#[derive(Default)]
struct Scan {
    hits: Vec<Hit>,
    /// Names from `#[cfg(test)] mod name;` — whole files to skip.
    test_mods: Vec<String>,
}

struct Lexer<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    line: usize,
    out: Scan,
}

impl Lexer<'_> {
    fn peek(&self, k: usize) -> u8 {
        *self.s.get(self.i + k).unwrap_or(&0)
    }

    fn starts(&self, pat: &str) -> bool {
        self.s[self.i..].starts_with(pat.as_bytes())
    }

    /// Advance one byte, counting newlines.
    fn bump(&mut self) {
        if self.peek(0) == b'\n' {
            self.line += 1;
        }
        self.i += 1;
    }

    fn record(&mut self, c: char, line: usize, skip: bool) {
        if !skip && !allowed(c) {
            self.out.hits.push(Hit { line, ch: c });
        }
    }

    /// The UTF-8 char at `i` (the source is a `&str`, so boundaries hold
    /// wherever a literal's content starts).
    fn char_here(&self) -> char {
        self.src[self.i..].chars().next().unwrap_or('\0')
    }

    /// A `"..."` body, `i` just past the opening quote.
    fn string(&mut self, skip: bool) {
        while self.i < self.s.len() && self.peek(0) != b'"' {
            if self.peek(0) == b'\\' {
                if self.peek(1) == b'u' && self.peek(2) == b'{' {
                    let start = self.i + 3;
                    let end = self.src[start..].find('}').map_or(start, |e| start + e);
                    if let Some(c) = u32::from_str_radix(&self.src[start..end], 16)
                        .ok()
                        .and_then(char::from_u32)
                    {
                        self.record(c, self.line, skip);
                    }
                    self.i = end + 1;
                } else {
                    self.i += 1;
                    self.bump();
                }
                continue;
            }
            if self.peek(0) >= 0x80 {
                let c = self.char_here();
                self.record(c, self.line, skip);
                self.i += c.len_utf8();
                continue;
            }
            self.bump();
        }
        self.i += 1;
    }

    /// A raw string body, `i` just past `r##"`.
    fn raw(&mut self, hashes: usize, skip: bool) {
        let close: String = std::iter::once('"')
            .chain(std::iter::repeat_n('#', hashes))
            .collect();
        while self.i < self.s.len() && !self.starts(&close) {
            if self.peek(0) >= 0x80 {
                let c = self.char_here();
                self.record(c, self.line, skip);
                self.i += c.len_utf8();
                continue;
            }
            self.bump();
        }
        self.i += close.len();
    }

    fn run(&mut self) {
        // Brace depth; `Some(d)` while inside a `#[cfg(test)]` block
        // opened at depth `d`.
        let mut depth = 0usize;
        let mut test_block: Option<usize> = None;
        // Paren depth an unattached `#[cfg(test)]` was seen at.
        let mut pending_test: Option<usize> = None;
        // Paren depth, and the depth a `dlog(` opened at.
        let mut paren = 0usize;
        let mut dlog: Option<usize> = None;
        while self.i < self.s.len() {
            let skip = test_block.is_some() || pending_test.is_some() || dlog.is_some();
            let b = self.peek(0);
            if self.starts("//") {
                while self.i < self.s.len() && self.peek(0) != b'\n' {
                    self.i += 1;
                }
                continue;
            }
            if self.starts("/*") {
                let mut d = 0;
                loop {
                    if self.i >= self.s.len() {
                        break;
                    }
                    if self.starts("/*") {
                        d += 1;
                        self.i += 2;
                    } else if self.starts("*/") {
                        d -= 1;
                        self.i += 2;
                        if d == 0 {
                            break;
                        }
                    } else {
                        self.bump();
                    }
                }
                continue;
            }
            if self.starts("#[cfg(test)]") {
                pending_test = Some(paren);
                self.i += "#[cfg(test)]".len();
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = self.i;
                while self.peek(0).is_ascii_alphanumeric() || self.peek(0) == b'_' {
                    self.i += 1;
                }
                let word = &self.src[start..self.i];
                if matches!(word, "r" | "br") && matches!(self.peek(0), b'"' | b'#') {
                    let mut hashes = 0;
                    while self.peek(hashes) == b'#' {
                        hashes += 1;
                    }
                    if self.peek(hashes) == b'"' {
                        self.i += hashes + 1;
                        self.raw(hashes, skip);
                    }
                    continue;
                }
                if word == "dlog" && dlog.is_none() {
                    let rest = self.src[self.i..].trim_start_matches(['!', ' ']);
                    if rest.starts_with('(') {
                        dlog = Some(paren);
                    }
                }
                if word == "mod" && pending_test.is_some() {
                    let rest = self.src[self.i..].trim_start();
                    let name: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if rest[name.len()..].trim_start().starts_with(';') {
                        self.out.test_mods.push(name);
                    }
                }
                continue;
            }
            match b {
                b'"' => {
                    self.i += 1;
                    self.string(skip);
                    continue;
                }
                b'\'' => {
                    // Char literal, or a lifetime / label.
                    let line = self.line;
                    if self.peek(1) == b'\\' {
                        if self.peek(2) == b'u' && self.peek(3) == b'{' {
                            let start = self.i + 4;
                            if let Some(end) = self.src[start..].find('}').map(|e| start + e)
                                && let Some(c) = u32::from_str_radix(&self.src[start..end], 16)
                                    .ok()
                                    .and_then(char::from_u32)
                            {
                                self.record(c, line, skip);
                                self.i = end + 1;
                            } else {
                                self.i += 1;
                            }
                        } else {
                            self.i += 3;
                        }
                        // Past the closing quote.
                        if self.peek(0) == b'\'' {
                            self.i += 1;
                        }
                        continue;
                    }
                    self.i += 1;
                    let c = self.char_here();
                    if c != '\0' && self.s.get(self.i + c.len_utf8()) == Some(&b'\'') {
                        self.record(c, line, skip);
                        self.i += c.len_utf8() + 1;
                    }
                    continue;
                }
                b'(' => paren += 1,
                b')' => {
                    paren = paren.saturating_sub(1);
                    if dlog == Some(paren) {
                        dlog = None;
                    }
                }
                b'{' => {
                    depth += 1;
                    if pending_test.is_some() && test_block.is_none() {
                        test_block = Some(depth);
                    }
                    pending_test = None;
                }
                b'}' => {
                    if test_block == Some(depth) {
                        test_block = None;
                    }
                    depth = depth.saturating_sub(1);
                    pending_test = None;
                }
                // `#[cfg(test)] use x;` / `#[cfg(test)] field: T,` end
                // without a block.
                b';' => pending_test = None,
                b',' if pending_test == Some(paren) => pending_test = None,
                _ => {}
            }
            self.bump();
        }
    }
}

fn scan(src: &str) -> Scan {
    let mut lx = Lexer {
        s: src.as_bytes(),
        src,
        i: 0,
        line: 1,
        out: Scan::default(),
    };
    lx.run();
    lx.out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Every flagged literal char in `crates/*/src`, as
/// `file:line: <chars> | <line>`.
fn offenders(crates: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(crates).expect("crates/ dir").flatten() {
        rust_files(&e.path().join("src"), &mut files);
    }
    files.sort();
    let sources: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|p| {
            let s = std::fs::read_to_string(&p).unwrap_or_default();
            (p, s)
        })
        .collect();
    let scans: Vec<Scan> = sources.iter().map(|(_, s)| scan(s)).collect();
    // `#[cfg(test)] mod x;` in `dir/foo.rs` → `dir/x.rs`, `dir/foo/x.rs`
    // and `dir/x/mod.rs` are test-only.
    let mut test_files = HashSet::new();
    for ((p, _), sc) in sources.iter().zip(&scans) {
        let dir = p.parent().unwrap();
        let stem = p.file_stem().unwrap();
        for m in &sc.test_mods {
            test_files.insert(dir.join(format!("{m}.rs")));
            test_files.insert(dir.join(stem).join(format!("{m}.rs")));
            test_files.insert(dir.join(m).join("mod.rs"));
        }
    }
    let mut bad = Vec::new();
    for ((p, src), sc) in sources.iter().zip(&scans) {
        if test_files.contains(p) || sc.hits.is_empty() {
            continue;
        }
        let rel = p.strip_prefix(crates).unwrap_or(p).to_string_lossy();
        let lines: Vec<&str> = src.lines().collect();
        let mut by_line: Vec<(usize, String)> = Vec::new();
        for h in &sc.hits {
            match by_line.last_mut() {
                Some((l, chars)) if *l == h.line => {
                    if !chars.contains(h.ch) {
                        chars.push(h.ch);
                    }
                }
                _ => by_line.push((h.line, h.ch.to_string())),
            }
        }
        for (line, chars) in by_line {
            let text = lines.get(line - 1).copied().unwrap_or("").trim();
            if ALLOW
                .iter()
                .any(|(f, needle, _)| rel.ends_with(f) && text.contains(needle))
            {
                continue;
            }
            bad.push(format!("{rel}:{line}: {chars} | {text}"));
        }
    }
    bad
}

#[test]
fn every_literal_is_ascii_or_box_drawing() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let t = std::time::Instant::now();
    let bad = offenders(&crates);
    let took = t.elapsed();
    assert!(
        bad.is_empty(),
        "{} literal line(s) with a glyph outside ASCII + U+2500..U+259F \
         (convert it, or add a justified ALLOW entry in glyph_scan.rs):\n{}",
        bad.len(),
        bad.join("\n")
    );
    eprintln!("glyph scan: {took:?}");
}

#[test]
fn every_allow_entry_still_matches_a_line() {
    // A stale entry would silently allow a future glyph on a line that
    // happens to contain the same text.
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for (file, needle, why) in ALLOW {
        let src = std::fs::read_to_string(crates.join(file)).expect(file);
        assert!(
            src.lines().any(|l| l.contains(needle)),
            "stale ALLOW entry {file} `{needle}` ({why})"
        );
    }
}

#[test]
fn lexer_sees_literals_not_comments_or_tests() {
    let src = concat!(
        "// \u{2026} line comment\n",
        "/// \u{2026} doc\n",
        "/* \u{2026} /* nested \u{2026} */ */\n",
        "fn f<'a>(x: &'a str) -> &'a str { \"ok \u{b7} bad\" }\n",
        "const C: char = '\u{25b8}';\n",
        "const E: &str = \"\\u{2192}\";\n",
        "const R: &str = r#\"raw \u{2014} \"quote\"#;\n",
        "fn g() { dlog(\"x\", format!(\"{}\", \"\u{2026}\")); }\n",
        "#[cfg(test)]\nmod tests { const T: &str = \"\u{2026}\"; }\n",
        "#[cfg(test)]\nmod more;\n",
        "const B: &str = \"\u{2502}\u{2588} fine\";\n",
        "const L: char = '\\'';\n",
        "const M: &str = \"multi\\\nline \u{2026}\";\n",
    );
    let sc = scan(src);
    let hits: Vec<(usize, char)> = sc.hits.iter().map(|h| (h.line, h.ch)).collect();
    assert_eq!(
        hits,
        vec![
            (4, '\u{b7}'),
            (5, '\u{25b8}'),
            (6, '\u{2192}'),
            (7, '\u{2014}'),
            (16, '\u{2026}'),
        ]
    );
    assert_eq!(sc.test_mods, vec!["more".to_string()]);
}
