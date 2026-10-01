//! JSON text helpers shared by the HTTP tab (body editor `=` / `:w`,
//! response view, asserts) and the Cloud tab's detail viewer: an
//! order-preserving 2-space pretty printer that also yields the line
//! index and the fold ranges in the same pass, the position of the first
//! syntax error, and path lookups (`.a.b[0]`) that find a value's byte
//! range without building a tree. Moved here from `kludge-tab-http`
//! (tab crates can't depend on each other; `kludge-tab-api` can't hold
//! it because the fold model lives in this crate).
//!
//! Not `serde_json::to_string_pretty`: without the `preserve_order`
//! feature a `Value` re-sorts object keys, and a 2 MB response would be
//! parsed into a tree only to be printed again. The re-indenter copies
//! strings and numbers byte for byte (`1.5e3` stays `1.5e3`), so for
//! input whose keys are already in order, with plain numbers, the output
//! is exactly serde_json's pretty form
//! (`matches_serde_pretty_for_ordered_input` pins it).

use crate::folds::FoldRange;

/// Pretty-printed JSON: the text, the byte offset each line starts at,
/// and one fold per multi-line object / array (header = the opener's
/// line, end = the closer's).
pub struct Pretty {
    pub text: String,
    pub starts: Vec<u32>,
    pub folds: Vec<FoldRange>,
}

/// One segment of a JSON path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// Parse a path like `.data.items[0]["a b"]` (a leading `.` optional).
pub fn parse_path(p: &str) -> Result<Vec<Seg>, String> {
    let b = p.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        match b[i] {
            b'.' => {
                i += 1;
                let start = i;
                while i < b.len() && b[i] != b'.' && b[i] != b'[' {
                    i += 1;
                }
                if i > start {
                    out.push(Seg::Key(p[start..i].to_string()));
                } else if i < b.len() && b[i] != b'[' {
                    return Err(format!("empty key at {start}"));
                }
            }
            b'[' => {
                i += 1;
                if i < b.len() && b[i] == b'"' {
                    let mut key = String::new();
                    i += 1;
                    loop {
                        match b.get(i) {
                            None => return Err("unclosed \" in [\"...\"]".into()),
                            Some(b'\\') if i + 1 < b.len() => {
                                key.push(b[i + 1] as char);
                                i += 2;
                            }
                            Some(b'"') => {
                                i += 1;
                                break;
                            }
                            Some(_) => {
                                let ch = p[i..].chars().next().unwrap_or(' ');
                                key.push(ch);
                                i += ch.len_utf8();
                            }
                        }
                    }
                    if b.get(i) != Some(&b']') {
                        return Err("expected ] after the key".into());
                    }
                    i += 1;
                    out.push(Seg::Key(key));
                } else {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == start || b.get(i) != Some(&b']') {
                        return Err(format!("expected [N] at {}", start - 1));
                    }
                    let n = p[start..i]
                        .parse()
                        .map_err(|_| "index too big".to_string())?;
                    i += 1;
                    out.push(Seg::Index(n));
                }
            }
            _ if i == 0 => {
                // `items[0]` without the leading dot.
                let start = i;
                while i < b.len() && b[i] != b'.' && b[i] != b'[' {
                    i += 1;
                }
                out.push(Seg::Key(p[start..i].to_string()));
            }
            c => return Err(format!("unexpected `{}` at {i}", c as char)),
        }
    }
    Ok(out)
}

/// The first syntax error in `src` as `line L col C: message`, or `None`
/// when `src` is one valid JSON value.
pub fn error_at(src: &str) -> Option<String> {
    match serde_json::from_str::<serde::de::IgnoredAny>(src) {
        Ok(_) => None,
        Err(e) => {
            let msg = e.to_string();
            // serde_json appends " at line L column C"; say it once.
            let msg = msg
                .rsplit_once(" at line ")
                .map(|(m, _)| m.to_string())
                .unwrap_or(msg);
            Some(format!("line {} col {}: {msg}", e.line(), e.column()))
        }
    }
}

/// `src` re-indented at 2 spaces, or `None` if it isn't valid JSON.
pub fn pretty(src: &str) -> Option<Pretty> {
    if error_at(src).is_some() {
        return None;
    }
    Some(reindent(src))
}

/// The 2-space form of `src`, assumed valid (checked by [`pretty`]).
fn reindent(src: &str) -> Pretty {
    let b = src.as_bytes();
    let n = b.len();
    let mut out: Vec<u8> = Vec::with_capacity(n + n / 2);
    let mut starts: Vec<u32> = vec![0];
    let mut folds: Vec<FoldRange> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let newline = |out: &mut Vec<u8>, starts: &mut Vec<u32>, depth: usize| {
        out.push(b'\n');
        starts.push(out.len() as u32);
        out.extend(std::iter::repeat_n(b' ', depth * 2));
    };
    let mut i = 0;
    while i < n {
        let c = b[i];
        match c {
            b'"' => {
                let mut j = i + 1;
                while j < n {
                    match b[j] {
                        b'\\' => j += 2,
                        b'"' => break,
                        _ => j += 1,
                    }
                }
                let end = j.min(n - 1);
                out.extend_from_slice(&b[i..=end]);
                i = end + 1;
                continue;
            }
            b' ' | b'\t' | b'\n' | b'\r' => {}
            b'{' | b'[' => {
                let close = if c == b'{' { b'}' } else { b']' };
                let mut k = i + 1;
                while k < n && matches!(b[k], b' ' | b'\t' | b'\n' | b'\r') {
                    k += 1;
                }
                if k < n && b[k] == close {
                    out.push(c);
                    out.push(close);
                    i = k + 1;
                    continue;
                }
                out.push(c);
                open.push(starts.len() - 1);
                depth += 1;
                newline(&mut out, &mut starts, depth);
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, &mut starts, depth);
                out.push(c);
                if let Some(start) = open.pop() {
                    folds.push(FoldRange {
                        start,
                        end: starts.len() - 1,
                    });
                }
            }
            b',' => {
                out.push(b',');
                newline(&mut out, &mut starts, depth);
            }
            b':' => out.extend_from_slice(b": "),
            _ => out.push(c),
        }
        i += 1;
    }
    folds.sort_by_key(|f| f.start);
    // Only whole strings and ASCII structure were copied, so this is
    // still UTF-8.
    let text = String::from_utf8(out).unwrap_or_default();
    Pretty {
        text,
        starts,
        folds,
    }
}

/// The byte range of the value at `path` in `src` (valid JSON), found by
/// skipping over everything else - no tree is built, so key order and
/// number spelling survive (the response filter line).
pub fn value_range(src: &str, path: &[Seg]) -> Option<(usize, usize)> {
    let b = src.as_bytes();
    let mut i = skip_ws(b, 0);
    for seg in path {
        match (seg, b.get(i)?) {
            (Seg::Key(want), b'{') => {
                i = skip_ws(b, i + 1);
                loop {
                    if b.get(i)? == &b'}' {
                        return None;
                    }
                    let kend = skip_value(b, i)?;
                    let key = &src[i..kend];
                    let key_matches = if key.contains('\\') {
                        serde_json::from_str::<String>(key).ok().as_deref() == Some(want.as_str())
                    } else {
                        key.len() >= 2 && &key[1..key.len() - 1] == want
                    };
                    i = skip_ws(b, kend);
                    if b.get(i)? != &b':' {
                        return None;
                    }
                    i = skip_ws(b, i + 1);
                    if key_matches {
                        break;
                    }
                    i = skip_ws(b, skip_value(b, i)?);
                    match b.get(i)? {
                        b',' => i = skip_ws(b, i + 1),
                        _ => return None,
                    }
                }
            }
            (Seg::Index(n), b'[') => {
                i = skip_ws(b, i + 1);
                let mut k = 0;
                loop {
                    if b.get(i)? == &b']' {
                        return None;
                    }
                    if k == *n {
                        break;
                    }
                    i = skip_ws(b, skip_value(b, i)?);
                    match b.get(i)? {
                        b',' => i = skip_ws(b, i + 1),
                        _ => return None,
                    }
                    k += 1;
                }
            }
            _ => return None,
        }
    }
    Some((i, skip_value(b, i)?))
}

/// Path lookups over one JSON text without a tree: each container's
/// direct children are found by one scan, the first time a path goes
/// through it, and kept - so twenty checks into one body scan it about
/// once (the Assert sub-tab; a `serde_json::Value` of a 100 KB body alone
/// costs most of the 1 ms budget).
pub struct Index<'a> {
    src: &'a str,
    /// The root value's range, scanned once.
    root: std::cell::OnceCell<Option<(usize, usize)>>,
    /// Container start -> its children.
    kids: std::cell::RefCell<std::collections::HashMap<usize, Vec<Kid>>>,
}

/// A container's child: its key (objects) and byte range.
type Kid = (Option<String>, usize, usize);

impl<'a> Index<'a> {
    /// An index over `src` (nothing is scanned yet).
    pub fn new(src: &'a str) -> Self {
        Index {
            src,
            root: Default::default(),
            kids: Default::default(),
        }
    }

    /// The byte range of the value at `path`.
    pub fn get(&self, path: &[Seg]) -> Option<(usize, usize)> {
        let b = self.src.as_bytes();
        let mut cur = (*self.root.get_or_init(|| {
            let start = skip_ws(b, 0);
            Some((start, skip_value(b, start)?))
        }))?;
        for seg in path {
            let open = *b.get(cur.0)?;
            self.scan(cur.0)?;
            let kids = self.kids.borrow();
            let list = kids.get(&cur.0)?;
            cur = match (seg, open) {
                (Seg::Key(k), b'{') => list
                    .iter()
                    .find(|(key, _, _)| key.as_deref() == Some(k.as_str()))
                    .map(|&(_, s, e)| (s, e))?,
                (Seg::Index(n), b'[') => list.get(*n).map(|&(_, s, e)| (s, e))?,
                _ => return None,
            };
        }
        Some(cur)
    }

    /// The text at `range`.
    pub fn text(&self, range: (usize, usize)) -> &'a str {
        &self.src[range.0..range.1]
    }

    fn scan(&self, at: usize) -> Option<()> {
        if self.kids.borrow().contains_key(&at) {
            return Some(());
        }
        let b = self.src.as_bytes();
        let object = match b.get(at)? {
            b'{' => true,
            b'[' => false,
            _ => return None,
        };
        let close = if object { b'}' } else { b']' };
        let mut out = Vec::new();
        let mut i = skip_ws(b, at + 1);
        while b.get(i)? != &close {
            let key = if object {
                let kend = skip_value(b, i)?;
                let raw = &self.src[i..kend];
                let key = if raw.contains('\\') {
                    serde_json::from_str::<String>(raw).ok()?
                } else {
                    raw.get(1..raw.len().saturating_sub(1))?.to_string()
                };
                i = skip_ws(b, kend);
                if b.get(i)? != &b':' {
                    return None;
                }
                i = skip_ws(b, i + 1);
                Some(key)
            } else {
                None
            };
            let end = skip_value(b, i)?;
            out.push((key, i, end));
            i = skip_ws(b, end);
            match b.get(i)? {
                b',' => i = skip_ws(b, i + 1),
                c if *c == close => {}
                _ => return None,
            }
        }
        self.kids.borrow_mut().insert(at, out);
        Some(())
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

/// The end of the value starting at `i`.
fn skip_value(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => {
            let mut j = i + 1;
            while j < b.len() {
                match b[j] {
                    b'\\' => j += 2,
                    b'"' => return Some(j + 1),
                    _ => j += 1,
                }
            }
            None
        }
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = skip_value(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            None
        }
        _ => {
            let mut j = i;
            while j < b.len() && !matches!(b[j], b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r')
            {
                j += 1;
            }
            (j > i).then_some(j)
        }
    }
}

/// Byte offsets of each line start in `text` (split on `\n`).
pub fn line_starts(text: &str) -> Vec<u32> {
    let mut v = vec![0u32];
    v.extend(
        text.bytes()
            .enumerate()
            .filter(|(_, b)| *b == b'\n')
            .map(|(i, _)| i as u32 + 1),
    );
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_range_finds_the_path_without_a_tree() {
        let src = r#"{ "z": 1, "data": {"items": [ {"id": 1.5e3, "b": "x,]"}, [2, 3] ], "k\"q": true } }"#;
        let at = |p: &str| value_range(src, &parse_path(p).unwrap()).map(|(a, b)| &src[a..b]);
        assert_eq!(at(".data.items[0].id"), Some("1.5e3"));
        assert_eq!(at(".data.items[0].b"), Some("\"x,]\""));
        assert_eq!(at(".data.items[1]"), Some("[2, 3]"));
        assert_eq!(at(".data.items[1][1]"), Some("3"));
        assert_eq!(at(".z"), Some("1"));
        assert_eq!(at(r#".data["k\"q"]"#), Some("true"));
        assert_eq!(at(""), Some(src));
        assert_eq!(at(".data.items[2]"), None);
        assert_eq!(at(".nope"), None);
        assert_eq!(at(".z.x"), None);
        // The index agrees with the scan, path by path.
        let idx = Index::new(src);
        for p in [
            ".data.items[0].id",
            ".data.items[0].b",
            ".data.items[1][1]",
            ".z",
            r#".data["k\"q"]"#,
            "",
            ".data.items[2]",
            ".nope",
            ".z.x",
        ] {
            let segs = parse_path(p).unwrap();
            assert_eq!(idx.get(&segs), value_range(src, &segs), "{p}");
        }
    }

    #[test]
    fn matches_serde_pretty_for_ordered_input() {
        for src in [
            r#"{"a":1,"b":[1,2]}"#,
            r#"[]"#,
            r#"{"a":{},"b":[],"c":[{"d":null,"e":true}],"f":"x,y:{z}"}"#,
            r#"  { "k" : "esc \" quote" , "n" : -1.5 }  "#,
            r#""just a string""#,
        ] {
            let ours = pretty(src).unwrap().text;
            let v: serde_json::Value = serde_json::from_str(src).unwrap();
            assert_eq!(ours, serde_json::to_string_pretty(&v).unwrap(), "{src}");
        }
    }

    #[test]
    fn keeps_key_order_and_yields_lines_and_folds() {
        let p = pretty(r#"{"z":1,"a":[1,2]}"#).unwrap();
        assert_eq!(p.text, "{\n  \"z\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}");
        assert_eq!(p.starts, line_starts(&p.text));
        assert_eq!(
            p.folds,
            vec![
                FoldRange { start: 0, end: 6 },
                FoldRange { start: 2, end: 5 }
            ]
        );
    }

    #[test]
    fn numbers_are_copied_as_written() {
        // serde_json would print -1500.0.
        assert_eq!(pretty("[-1.5e3]").unwrap().text, "[\n  -1.5e3\n]");
    }

    #[test]
    fn errors_name_the_position() {
        assert_eq!(error_at(r#"{"a":1}"#), None);
        let e = error_at("{\n  \"a\": 1,\n  \"b\" 2\n}").unwrap();
        assert!(e.starts_with("line 3 col 7: "), "{e}");
        assert!(pretty("{nope}").is_none());
    }
}
