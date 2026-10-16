//! Item-shaped chunks: one per top-level symbol, a long one split into a
//! header chunk and one chunk per member; what no symbol covers
//! (imports, module code, config files, prose, unknown languages) is cut
//! into overlapping windows as before.

use kludge_config::CoderIndexConfig;

use crate::symbols::{Symbol, SymbolKind};

/// One piece of a file to embed and store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    /// 1-based, inclusive.
    pub start: u32,
    pub end: u32,
    /// The lines, verbatim (newlines kept). Stored as is: no header.
    pub content: String,
    /// The qualname of the symbol the chunk is (part of).
    pub symbol: Option<String>,
    pub kind: Option<SymbolKind>,
    /// That symbol's signature (empty for a window).
    pub signature: String,
}

/// Overlapping windows of `max_lines` lines over `text`, `overlap` lines
/// shared by neighbours: `(start, end, content)`, 1-based. The cut every
/// file got before symbols (still the one for text no symbol covers).
pub fn chunk_lines(text: &str, max_lines: usize, overlap: usize) -> Vec<(u32, u32, String)> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    windows(&lines, 0, lines.len().saturating_sub(1), max_lines, overlap)
        .into_iter()
        .map(|(a, b)| (a as u32 + 1, b as u32 + 1, lines[a..=b].concat()))
        .collect()
}

/// `[a, b]` (0-based, inclusive) as windows of `max` lines overlapping
/// by `overlap`.
fn windows(lines: &[&str], a: usize, b: usize, max: usize, overlap: usize) -> Vec<(usize, usize)> {
    if lines.is_empty() || a > b {
        return Vec::new();
    }
    let max = max.max(1);
    let overlap = overlap.min(max - 1);
    let mut out = Vec::new();
    let mut i = a;
    loop {
        let end = (i + max - 1).min(b);
        out.push((i, end));
        if end == b {
            break;
        }
        i = end + 1 - overlap;
    }
    out
}

/// Nothing worth a chunk: blank lines and closing brackets.
fn trivial(lines: &[&str]) -> bool {
    lines
        .iter()
        .all(|l| l.trim().chars().all(|c| "})];,".contains(c)))
}

/// Cut `text` by its `symbols` (from [`crate::symbols::scan`]).
pub fn chunk_file(text: &str, symbols: &[Symbol], cfg: &CoderIndexConfig) -> Vec<Chunk> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let n = lines.len();
    if n == 0 {
        return Vec::new();
    }
    let max = cfg.chunk_lines.max(1);
    let overlap = cfg.chunk_overlap;
    let mut covered = vec![false; n];
    let mut out: Vec<Chunk> = Vec::new();
    let span = |s: &Symbol| -> Option<(usize, usize)> {
        let a = (s.start as usize).checked_sub(1)?;
        let b = (s.end as usize).min(n).checked_sub(1)?;
        (a <= b && a < n).then_some((a, b))
    };
    let push = |a: usize, b: usize, tag: Option<&Symbol>, out: &mut Vec<Chunk>| {
        for (x, y) in windows(&lines, a, b, max, overlap) {
            out.push(Chunk {
                start: x as u32 + 1,
                end: y as u32 + 1,
                content: lines[x..=y].concat(),
                symbol: tag.map(|s| s.qualname.clone()),
                kind: tag.map(|s| s.kind),
                signature: tag.map(|s| s.signature.clone()).unwrap_or_default(),
            });
        }
    };

    for top in symbols.iter().filter(|s| s.depth <= 1) {
        let Some((a, b)) = span(top) else { continue };
        if covered[a..=b].iter().all(|c| *c) {
            continue;
        }
        covered[a..=b].iter_mut().for_each(|c| *c = true);
        if b - a < max {
            push(a, b, Some(top), &mut out);
            continue;
        }
        let mut kids: Vec<(&Symbol, usize, usize)> = symbols
            .iter()
            .filter(|s| s.depth == 2)
            .filter_map(|s| span(s).map(|(x, y)| (s, x, y)))
            .filter(|(_, x, y)| *x > a && *y <= b)
            .collect();
        kids.sort_by_key(|k| k.1);
        if kids.is_empty() {
            push(a, b, Some(top), &mut out);
            continue;
        }
        // The header: the declaration, its doc and whatever comes
        // before the first member.
        push(a, kids[0].1 - 1, Some(top), &mut out);
        let mut next = kids[0].1;
        for (kid, x, y) in kids {
            if x < next {
                continue;
            }
            if x > next && !trivial(&lines[next..x]) {
                push(next, x - 1, Some(top), &mut out);
            }
            push(x, y, Some(kid), &mut out);
            next = y + 1;
        }
        if next <= b && !trivial(&lines[next..=b]) {
            push(next, b, Some(top), &mut out);
        }
    }

    let mut i = 0;
    while i < n {
        if covered[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < n && !covered[j + 1] {
            j += 1;
        }
        let next = j + 1;
        // Blank lines at either edge belong to no chunk.
        let (mut a, mut b) = (i, j);
        while a < b && lines[a].trim().is_empty() {
            a += 1;
        }
        while b > a && lines[b].trim().is_empty() {
            b -= 1;
        }
        if !trivial(&lines[a..=b]) {
            push(a, b, None, &mut out);
        }
        i = next;
    }
    out.sort_by_key(|c| (c.start, c.end));
    out
}

/// The text embedded for `chunk` of `path` under a root named
/// `repo_name`: a header line naming where it is (and, for a symbol
/// chunk, what), then the content. The stored content has no header.
pub fn embed_text(repo_name: &str, path: &str, chunk: &Chunk) -> String {
    let head = match (&chunk.symbol, chunk.kind) {
        (Some(q), Some(k)) => format!("{repo_name}/{path} | {k} {q} {}", chunk.signature),
        _ => format!("{repo_name}/{path} | lines {}-{}", chunk.start, chunk.end),
    };
    format!("{}\n{}", head.trim_end(), chunk.content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::{Lang, scan};

    fn cfg() -> CoderIndexConfig {
        CoderIndexConfig::default()
    }

    /// A 300-line class: a header chunk, then one chunk per method; the
    /// imports above it are a window of their own.
    #[test]
    fn a_long_class_is_a_header_and_one_chunk_per_method() {
        let mut py = String::from("import os\nimport sys\n\n");
        py.push_str("class Big:\n    \"\"\"A big one.\"\"\"\n    LIMIT = 3\n\n");
        for m in 0..6 {
            py.push_str(&format!("    def m{m}(self):\n"));
            for k in 0..48 {
                py.push_str(&format!("        x{k} = {k}\n"));
            }
            py.push('\n');
        }
        let syms = scan("/r", "big.py", &py, Lang::Python);
        let chunks = chunk_file(&py, &syms, &cfg());
        let tags: Vec<(Option<&str>, u32, u32)> = chunks
            .iter()
            .map(|c| (c.symbol.as_deref(), c.start, c.end))
            .collect();
        assert_eq!(tags[0], (None, 1, 2), "the imports: {tags:?}");
        assert_eq!(tags[1], (Some("Big"), 4, 7), "the header: {tags:?}");
        for m in 0..6u32 {
            let start = 8 + m * 50;
            assert_eq!(
                tags[2 + m as usize],
                (Some(format!("Big.m{m}").as_str()), start, start + 48),
                "{tags:?}"
            );
        }
        assert_eq!(chunks.len(), 8);
        assert_eq!(chunks[1].kind, Some(SymbolKind::Class));
        assert_eq!(chunks[2].kind, Some(SymbolKind::Method));
        // Three hundred lines the old way: windows of 80.
        assert_eq!(chunk_lines(&py, 80, 16).len(), 5);
    }

    #[test]
    fn leftover_lines_are_windows_and_a_short_symbol_is_one_chunk() {
        // Constants are symbols, but lowercase module code is not.
        let lower: String = (0..100).map(|k| format!("x{k} = {k}\n")).collect();
        let syms = scan("/r", "m.py", &lower, Lang::Python);
        assert!(syms.is_empty());
        let chunks = chunk_file(&lower, &syms, &cfg());
        assert_eq!(
            chunks.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(),
            vec![(1, 80), (65, 100)]
        );
        assert!(chunks.iter().all(|c| c.symbol.is_none()));
        let f = "def f():\n    return 1\n";
        let syms = scan("/r", "f.py", f, Lang::Python);
        let chunks = chunk_file(f, &syms, &cfg());
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].symbol.as_deref(), Some("f"));
        assert_eq!(chunks[0].content, f);
    }

    #[test]
    fn the_embedded_text_carries_the_header_and_the_stored_content_does_not() {
        let f = "def load_user(uid):\n    return uid\n";
        let syms = scan("/r", "a.py", f, Lang::Python);
        let chunks = chunk_file(f, &syms, &cfg());
        let e = embed_text("repo", "src/a.py", &chunks[0]);
        assert_eq!(
            e,
            format!("repo/src/a.py | function load_user def load_user(uid)\n{f}")
        );
        assert_eq!(chunks[0].content, f);
        let w = chunk_file("a: 1\n", &[], &cfg());
        assert_eq!(
            embed_text("repo", "c.yaml", &w[0]),
            "repo/c.yaml | lines 1-1\na: 1\n"
        );
        assert!(e.is_ascii());
    }

    #[test]
    fn a_long_member_splits_into_windows_tagged_with_it() {
        let mut rs = String::from("impl Big {\n");
        rs.push_str("    fn long(&self) {\n");
        for k in 0..150 {
            rs.push_str(&format!("        let x{k} = {k};\n"));
        }
        rs.push_str("    }\n}\n");
        let syms = scan("/r", "b.rs", &rs, Lang::Rust);
        let chunks = chunk_file(&rs, &syms, &cfg());
        let tags: Vec<(Option<&str>, u32, u32)> = chunks
            .iter()
            .map(|c| (c.symbol.as_deref(), c.start, c.end))
            .collect();
        assert_eq!(
            tags,
            vec![
                (Some("impl Big"), 1, 1),
                (Some("Big.long"), 2, 81),
                (Some("Big.long"), 66, 145),
                (Some("Big.long"), 130, 153),
            ]
        );
    }
}
