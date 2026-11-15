//! `notes/code_links`: which notes link which code, the contract between
//! the Notes tab (the writer: rebuilt whole whenever it rebuilds its
//! backlinks), the Editor (the reader: `<leader> t n`, the end-of-line
//! `N notes`), `kludge kg links` and the neighbourhood builder
//! ([`crate::neighbourhood`]). Lives here since 5.2 so the index can read
//! it; `kludge_tab_api::code_links` re-exports it. Pure: the key / value encoding and the lookup; each side does
//! its own store I/O.
//!
//! Key: `repo \0 path \0 symbol` (`repo` as the link wrote it, or empty;
//! `path` as written; `symbol` empty for a file link). Value: JSON
//! `[{"id": "<note id>", "title": "...", "line": n}]` (`line` 1-based in
//! the note's body). The row `_gen` holds a counter bumped on each
//! rebuild, so a reader polls one row, never the table.
//!
//! The cross-tab targets live here too: `new:decision:<repo>:<path>#<symbol>`
//! and `note:<id>:<line>` (`TabAction::OpenTabAt` to the Notes tab).

/// The KV table.
pub const TABLE: &str = "notes/code_links";
/// The generation row (bumped on each rebuild).
pub const GEN_KEY: &[u8] = b"_gen";

/// One note line linking a piece of code.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LinkRef {
    pub id: String,
    pub title: String,
    /// 1-based line in the note's body.
    pub line: u32,
}

/// One row of the table: a link target and the notes linking it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLinkRow {
    pub repo: String,
    pub path: String,
    pub symbol: String,
    pub refs: Vec<LinkRef>,
}

/// The key of `(repo, path, symbol)`.
pub fn key(repo: &str, path: &str, symbol: &str) -> Vec<u8> {
    format!("{repo}\0{path}\0{symbol}").into_bytes()
}

/// `(repo, path, symbol)` of a key; `None` for `_gen` or a malformed one.
pub fn parse_key(k: &[u8]) -> Option<(String, String, String)> {
    let s = std::str::from_utf8(k).ok()?;
    let mut it = s.split('\0');
    let (r, p, y) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() {
        return None;
    }
    Some((r.to_string(), p.to_string(), y.to_string()))
}

/// A row's value.
pub fn encode_refs(refs: &[LinkRef]) -> Vec<u8> {
    let v: Vec<serde_json::Value> = refs
        .iter()
        .map(|r| serde_json::json!({ "id": r.id, "title": r.title, "line": r.line }))
        .collect();
    serde_json::to_vec(&v).unwrap_or_default()
}

/// A row's value read back (entries that don't parse are skipped).
pub fn decode_refs(v: &[u8]) -> Vec<LinkRef> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_slice::<serde_json::Value>(v) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|i| {
            Some(LinkRef {
                id: i.get("id")?.as_str()?.to_string(),
                title: i.get("title")?.as_str().unwrap_or("").to_string(),
                line: i.get("line").and_then(|l| l.as_u64()).unwrap_or(1) as u32,
            })
        })
        .collect()
}

/// The generation a `_gen` value holds (0 when absent or unreadable).
pub fn decode_gen(v: Option<&[u8]>) -> u64 {
    v.and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// The rows of a table scan (`(key, value)` pairs), `_gen` left out.
pub fn rows_from(pairs: Vec<(Vec<u8>, Vec<u8>)>) -> Vec<CodeLinkRow> {
    pairs
        .into_iter()
        .filter_map(|(k, v)| {
            let (repo, path, symbol) = parse_key(&k)?;
            Some(CodeLinkRow {
                repo,
                path,
                symbol,
                refs: decode_refs(&v),
            })
        })
        .collect()
}

/// Whether a link's written `path` names the repo-relative file `rel`:
/// equal, or a suffix of it at a `/` boundary (`lib.rs` names
/// `src/lib.rs`). `./` and leading `/` are ignored on the written side.
pub fn path_matches(written: &str, rel: &str) -> bool {
    let w = written.trim().trim_start_matches("./");
    let rel = rel.trim_start_matches("./");
    if w.is_empty() {
        return false;
    }
    if w == rel {
        return true;
    }
    let w = w.trim_start_matches('/');
    !w.is_empty()
        && rel.len() > w.len()
        && rel.ends_with(w)
        && rel.as_bytes()[rel.len() - w.len() - 1] == b'/'
}

/// The notes linking code at `rel` (repo-relative, `/`-separated) in the
/// repo named `repo` (empty: none known): links to `symbol` first (its
/// name or qualname, as written), then links to the file itself. A row
/// written with a repo must name this one; a row written without one
/// matches by path. One entry per (note, line), in that order.
pub fn lookup(
    rows: &[CodeLinkRow],
    repo: &str,
    rel: &str,
    symbol: Option<(&str, &str)>,
) -> Vec<LinkRef> {
    let here = |r: &CodeLinkRow| {
        (r.repo.is_empty() || r.repo.eq_ignore_ascii_case(repo)) && path_matches(&r.path, rel)
    };
    let mut out: Vec<LinkRef> = Vec::new();
    let push = |refs: &[LinkRef], out: &mut Vec<LinkRef>| {
        for r in refs {
            if !out.iter().any(|o| o.id == r.id && o.line == r.line) {
                out.push(r.clone());
            }
        }
    };
    if let Some((name, qual)) = symbol {
        // Exact repo rows before repo-less ones.
        for exact in [true, false] {
            for r in rows.iter().filter(|r| {
                here(r)
                    && !r.symbol.is_empty()
                    && (r.symbol == name || r.symbol == qual)
                    && (!r.repo.is_empty()) == exact
            }) {
                push(&r.refs, &mut out);
            }
        }
    }
    for exact in [true, false] {
        for r in rows
            .iter()
            .filter(|r| here(r) && r.symbol.is_empty() && (!r.repo.is_empty()) == exact)
        {
            push(&r.refs, &mut out);
        }
    }
    out
}

/// The link text for code: `repo:path#symbol` (`repo:` and `#symbol`
/// only when given).
pub fn link_text(repo: &str, path: &str, symbol: &str) -> String {
    let mut s = String::new();
    if !repo.is_empty() {
        s.push_str(repo);
        s.push(':');
    }
    s.push_str(path);
    if !symbol.is_empty() {
        s.push('#');
        s.push_str(symbol);
    }
    s
}

/// The Notes target that starts a decision note for code:
/// `new:decision:<repo>:<path>#<symbol>` (`repo` / `symbol` may be empty).
pub fn decision_target(repo: &str, path: &str, symbol: &str) -> String {
    format!("new:decision:{repo}:{path}#{symbol}")
}

/// `(repo, path, symbol)` of a [`decision_target`].
pub fn parse_decision_target(t: &str) -> Option<(String, String, String)> {
    let rest = t.strip_prefix("new:decision:")?;
    let (repo, rest) = rest.split_once(':')?;
    let (path, symbol) = rest.rsplit_once('#').unwrap_or((rest, ""));
    Some((repo.to_string(), path.to_string(), symbol.to_string()))
}

/// The Notes target that opens note `id` at body line `line`.
pub fn note_target(id: &str, line: u32) -> String {
    format!("note:{id}:{line}")
}

/// `(id, line)` of a [`note_target`] (`note:<id>` alone is line 1).
pub fn parse_note_target(t: &str) -> Option<(String, u32)> {
    let rest = t.strip_prefix("note:")?;
    match rest.rsplit_once(':') {
        Some((id, l)) if !id.is_empty() && l.parse::<u32>().is_ok() => {
            Some((id.to_string(), l.parse().unwrap_or(1)))
        }
        _ if !rest.is_empty() => Some((rest.to_string(), 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, line: u32) -> LinkRef {
        LinkRef {
            id: id.into(),
            title: format!("T {id}"),
            line,
        }
    }

    #[test]
    fn keys_values_and_targets_round_trip() {
        let k = key("kludge", "crates/a.rs", "run");
        assert_eq!(
            parse_key(&k),
            Some(("kludge".into(), "crates/a.rs".into(), "run".into()))
        );
        assert_eq!(parse_key(GEN_KEY), None);
        let refs = vec![r("n1", 3), r("n2", 1)];
        assert_eq!(decode_refs(&encode_refs(&refs)), refs);
        assert_eq!(decode_gen(Some(b"7")), 7);
        assert_eq!(decode_gen(None), 0);
        let t = decision_target("kludge", "src/a.py", "UserRepo.find");
        assert_eq!(t, "new:decision:kludge:src/a.py#UserRepo.find");
        assert_eq!(
            parse_decision_target(&t),
            Some(("kludge".into(), "src/a.py".into(), "UserRepo.find".into()))
        );
        assert_eq!(
            parse_decision_target("new:decision::/abs/x.rs#"),
            Some((String::new(), "/abs/x.rs".into(), String::new()))
        );
        assert_eq!(parse_note_target("note:abc:12"), Some(("abc".into(), 12)));
        assert_eq!(parse_note_target("note:abc"), Some(("abc".into(), 1)));
        assert_eq!(parse_note_target("profile:x"), None);
        assert_eq!(link_text("kludge", "a.rs", "f"), "kludge:a.rs#f");
        assert_eq!(link_text("", "a.rs", ""), "a.rs");
    }

    #[test]
    fn lookup_orders_symbol_then_file_and_matches_suffixes() {
        let rows = vec![
            CodeLinkRow {
                repo: "kludge".into(),
                path: "src/users.py".into(),
                symbol: "UserRepo.find".into(),
                refs: vec![r("a", 4)],
            },
            CodeLinkRow {
                repo: String::new(),
                path: "users.py".into(),
                symbol: "find".into(),
                refs: vec![r("b", 2), r("a", 4)],
            },
            CodeLinkRow {
                repo: "kludge".into(),
                path: "src/users.py".into(),
                symbol: String::new(),
                refs: vec![r("c", 1)],
            },
            CodeLinkRow {
                repo: "other".into(),
                path: "src/users.py".into(),
                symbol: "find".into(),
                refs: vec![r("z", 1)],
            },
        ];
        let got = lookup(
            &rows,
            "kludge",
            "src/users.py",
            Some(("find", "UserRepo.find")),
        );
        let ids: Vec<&str> = got.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        // No symbol at the cursor: the file links only.
        let got = lookup(&rows, "kludge", "src/users.py", None);
        assert_eq!(got.len(), 1);
        assert!(path_matches("users.py", "src/users.py"));
        assert!(!path_matches("ers.py", "src/users.py"));
        assert!(path_matches("./src/users.py", "src/users.py"));
    }
}
