//! `uses` edges between symbols, in KV table `kg/edges`.
//!
//! Two rows per edge so both directions prefix-scan:
//! `out \0 src \0 kind \0 dst` and `in \0 dst \0 kind \0 src`, value
//! JSON `{ "w": count, "repo": the far end's repo }`. `src` / `dst` are
//! symbol ids `repo \0 path \0 qualname`; a file itself (code no symbol
//! covers) is `repo \0 path \0` with an empty qualname.
//!
//! After a run's files are cut, each changed file's identifiers are
//! mapped to the symbols of that name: in the same repo when the name
//! has one definition there (an ambiguous name makes no edge), across
//! repos only for a name unique in the whole index and at least six
//! characters long. The enclosing symbol at the identifier's line (or
//! the file) `uses` it, counted; 200 targets at most per source. A name
//! a run defined anew (or stopped defining) re-runs the pass over the
//! unchanged files of the repo that mention it (K2: their full-text
//! rows; every file past [`NEW_NAMES_ALL`] names).
//!
//! The repo hub's edges (K2): `dep` from a repo's node (`repo \0 \0`,
//! [`SymbolId::repo_node`]) to a dependency's (`dep \0 <name> \0`,
//! [`SymbolId::dep`]), and `depends` repo -> repo when a dependency is
//! another indexed repo's package.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use kludge_storage::KG_CHUNKS_TEXT;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::hub::RepoHub;
use crate::index::{EDGES_TABLE, Index, NAMES_TABLE, file_prefix, is_target_kind, qualkeys};
use crate::manifests::normalize;
use crate::symbols::{Lang, Symbol, lang_of, scan};

/// The edge kind K1 computes: a symbol's code names another symbol.
pub const USES: &str = "uses";
/// A repo's node -> a dependency its manifests declare.
pub const DEP: &str = "dep";
/// A repo's node -> another indexed repo whose package it depends on.
pub const DEPENDS: &str = "depends";

/// Cap on the targets one source keeps (the most-used first).
const MAX_TARGETS: usize = 200;
/// A name may link across repos only when at least this long.
const CROSS_REPO_MIN_LEN: usize = 6;
/// More names new in one run than this: every file of the root gets
/// the edge pass (a first index does anyway).
pub(crate) const NEW_NAMES_ALL: usize = 50;
/// Full-text rows read per new name.
const NEW_NAME_ROWS: usize = 200;

/// A symbol's id: its repo (canonical root), path and qualname (empty
/// for the file itself).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolId {
    pub repo: String,
    pub path: String,
    pub qualname: String,
}

impl SymbolId {
    /// The id of `sym`.
    pub fn of(sym: &Symbol) -> Self {
        Self {
            repo: sym.repo.clone(),
            path: sym.path.clone(),
            qualname: sym.qualname.clone(),
        }
    }

    /// The id of the file `path` itself.
    pub fn file(repo: &str, path: &str) -> Self {
        Self {
            repo: repo.to_string(),
            path: path.to_string(),
            qualname: String::new(),
        }
    }

    /// A repo's own node (`repo \0 \0`, a file with no path): where its
    /// `dep` and `depends` edges start.
    pub fn repo_node(repo: &str) -> Self {
        Self::file(repo, "")
    }

    /// A dependency's node (`dep \0 <name> \0`): `edges_in` on it lists
    /// the repos declaring it.
    pub fn dep(name: &str) -> Self {
        Self::file("dep", name)
    }

    fn key(&self) -> String {
        format!("{}\0{}\0{}", self.repo, self.path, self.qualname)
    }
}

/// One edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub src: SymbolId,
    pub kind: String,
    pub dst: SymbolId,
    /// How many times `src` names `dst`.
    pub w: u32,
}

#[derive(Serialize, Deserialize)]
struct EdgeValue {
    w: u32,
    repo: String,
}

fn out_key(src: &SymbolId, kind: &str, dst: &SymbolId) -> Vec<u8> {
    format!("out\0{}\0{kind}\0{}", src.key(), dst.key()).into_bytes()
}

fn in_key(src: &SymbolId, kind: &str, dst: &SymbolId) -> Vec<u8> {
    format!("in\0{}\0{kind}\0{}", dst.key(), src.key()).into_bytes()
}

fn edge_value(w: u32, repo: &str) -> Vec<u8> {
    serde_json::to_vec(&EdgeValue {
        w,
        repo: repo.to_string(),
    })
    .unwrap_or_default()
}

/// `(dir, first, kind, second)` of an edge row's key.
fn parse_key(k: &[u8]) -> Option<(String, SymbolId, String, SymbolId)> {
    let s = std::str::from_utf8(k).ok()?;
    let p: Vec<&str> = s.split('\0').collect();
    if p.len() != 8 {
        return None;
    }
    let id = |a: &str, b: &str, c: &str| SymbolId {
        repo: a.into(),
        path: b.into(),
        qualname: c.into(),
    };
    Some((
        p[0].to_string(),
        id(p[1], p[2], p[3]),
        p[4].to_string(),
        id(p[5], p[6], p[7]),
    ))
}

impl Index {
    /// The `kind` edges leaving `sym`, heaviest first.
    pub fn edges_out(&self, sym: &SymbolId, kind: &str) -> Vec<Edge> {
        self.edges(&format!("out\0{}\0{kind}\0", sym.key()))
    }

    /// The `kind` edges arriving at `sym`, heaviest first.
    pub fn edges_in(&self, sym: &SymbolId, kind: &str) -> Vec<Edge> {
        self.edges(&format!("in\0{}\0{kind}\0", sym.key()))
    }

    fn edges(&self, prefix: &str) -> Vec<Edge> {
        let mut out: Vec<Edge> = self
            .kv
            .iter_prefix(EDGES_TABLE, prefix.as_bytes())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| {
                let (dir, a, kind, b) = parse_key(&k)?;
                let w = serde_json::from_slice::<EdgeValue>(&v)
                    .map(|e| e.w)
                    .unwrap_or(1);
                let (src, dst) = if dir == "out" { (a, b) } else { (b, a) };
                Some(Edge { src, kind, dst, w })
            })
            .collect();
        out.sort_by(|x, y| y.w.cmp(&x.w).then_with(|| x.dst.cmp(&y.dst)));
        out
    }

    /// Delete every edge leaving or arriving at a symbol of `path` (both
    /// rows of each).
    pub fn clear_edges_for_file(&self, repo: &str, path: &str) -> Result<(), String> {
        let fp = file_prefix(repo, path);
        let mut keys = Vec::new();
        for dir in ["out", "in"] {
            let mut prefix = format!("{dir}\0").into_bytes();
            prefix.extend_from_slice(&fp);
            for k in self
                .kv
                .iter_prefix(EDGES_TABLE, &prefix)?
                .into_iter()
                .map(|(k, _)| k)
            {
                if let Some((d, a, kind, b)) = parse_key(&k) {
                    keys.push(if d == "out" {
                        in_key(&a, &kind, &b)
                    } else {
                        out_key(&b, &kind, &a)
                    });
                }
                keys.push(k);
            }
        }
        self.kv.delete_many(EDGES_TABLE, &keys)?;
        Ok(())
    }

    /// The edges of `changed` files (`(abs, rel)` under `repo`): each
    /// file's old out-edges go, an in-edge to a symbol the file no
    /// longer has goes, then the new ones are written. Then the names in
    /// `touched` (defined anew this run, or no longer defined where they
    /// were) that now name one definition in the repo: the unchanged
    /// files mentioning one (its full-text rows; every file of `files`
    /// past [`NEW_NAMES_ALL`] names) get the same pass, so their edges
    /// into a new symbol appear without them changing. Returns how many
    /// edges were written.
    pub(crate) fn update_edges(
        &self,
        repo: &str,
        changed: &[(PathBuf, String)],
        touched: &HashSet<String>,
        files: &dyn Fn() -> Vec<String>,
    ) -> Result<usize, String> {
        if changed.is_empty() && touched.is_empty() {
            return Ok(0);
        }
        let names = self.name_map()?;
        let mut written = 0;
        for (abs, rel) in changed {
            written += self.file_edge_pass(repo, abs, rel, &names)?;
        }
        let fresh: Vec<&String> = touched
            .iter()
            .filter(|n| n.len() >= 3 && !is_noise(n))
            .filter(|n| {
                names
                    .get(n.as_str())
                    .is_some_and(|d| d.iter().filter(|x| x.repo == repo).count() == 1)
            })
            .collect();
        if fresh.is_empty() {
            return Ok(written);
        }
        let done: HashSet<&str> = changed.iter().map(|(_, r)| r.as_str()).collect();
        let mut again: BTreeSet<String> = BTreeSet::new();
        match self.text() {
            Some(ts) if fresh.len() <= NEW_NAMES_ALL => {
                for name in fresh {
                    for t in ts
                        .search_any(KG_CHUNKS_TEXT, name, NEW_NAME_ROWS)
                        .unwrap_or_default()
                    {
                        if let Some((_, h)) = self.chunk_hit(&t.id)
                            && h.repo_root == repo
                            && !done.contains(h.path.as_str())
                        {
                            again.insert(h.path);
                        }
                    }
                }
            }
            _ => again.extend(files().into_iter().filter(|f| !done.contains(f.as_str()))),
        }
        let root = Path::new(repo);
        for rel in again {
            written += self.file_edge_pass(repo, &root.join(&rel), &rel, &names)?;
        }
        Ok(written)
    }

    /// One file's edge pass: read it, scan it, replace its edges.
    fn file_edge_pass(
        &self,
        repo: &str,
        abs: &Path,
        rel: &str,
        names: &HashMap<String, Vec<SymbolId>>,
    ) -> Result<usize, String> {
        let Ok(text) = std::fs::read_to_string(abs) else {
            return Ok(0);
        };
        let lang = lang_of(Path::new(rel));
        let symbols = lang.map(|l| scan(repo, rel, &text, l)).unwrap_or_default();
        let ids: Vec<SymbolId> = qualkeys(&symbols)
            .into_iter()
            .map(|q| SymbolId {
                repo: repo.to_string(),
                path: rel.to_string(),
                qualname: q,
            })
            .collect();
        self.drop_old_edges(repo, rel, &ids)?;
        let edges = file_edges(repo, rel, &text, lang, &symbols, &ids, names);
        let mut rows = Vec::with_capacity(edges.len() * 2);
        for (src, dst, w) in &edges {
            rows.push((out_key(src, USES, dst), edge_value(*w, &dst.repo)));
            rows.push((in_key(src, USES, dst), edge_value(*w, &src.repo)));
        }
        self.kv.put_many(EDGES_TABLE, &rows)?;
        Ok(edges.len())
    }

    /// Replace a repo's hub edges: `dep` to each dependency its
    /// manifests declare, `depends` to (and from) every other indexed
    /// repo whose package a dependency names (names compared
    /// normalised: case, `_` / `.` as `-`).
    pub(crate) fn write_repo_edges(&self, hub: &RepoHub) -> Result<(), String> {
        self.clear_edges_for_file(&hub.root, "")?;
        let me = SymbolId::repo_node(&hub.root);
        let mut rows = Vec::new();
        let mut edge = |src: &SymbolId, kind: &str, dst: &SymbolId| {
            rows.push((out_key(src, kind, dst), edge_value(1, &dst.repo)));
            rows.push((in_key(src, kind, dst), edge_value(1, &src.repo)));
        };
        let mut seen = HashSet::new();
        for d in &hub.deps {
            if seen.insert(d.name.as_str()) {
                edge(&me, DEP, &SymbolId::dep(&d.name));
            }
        }
        let mine: HashSet<String> = hub.deps.iter().map(|d| normalize(&d.name)).collect();
        let my_pkg = hub.package.as_deref().map(normalize);
        for other in self.hubs() {
            if other.root == hub.root {
                continue;
            }
            let them = SymbolId::repo_node(&other.root);
            if other
                .package
                .as_deref()
                .is_some_and(|p| mine.contains(&normalize(p)))
            {
                edge(&me, DEPENDS, &them);
            }
            if my_pkg
                .as_ref()
                .is_some_and(|p| other.deps.iter().any(|d| normalize(&d.name) == *p))
            {
                edge(&them, DEPENDS, &me);
            }
        }
        self.kv.put_many(EDGES_TABLE, &rows)?;
        Ok(())
    }

    /// Every `depends` edge between indexed repos, by source root.
    pub fn depends_edges(&self) -> Vec<Edge> {
        let mut out: Vec<Edge> = self
            .hubs()
            .iter()
            .flat_map(|h| self.edges_out(&SymbolId::repo_node(&h.root), DEPENDS))
            .collect();
        out.sort_by(|a, b| a.src.cmp(&b.src).then_with(|| a.dst.cmp(&b.dst)));
        out
    }

    /// Before a changed file's new edges: its out-edges (both rows) and
    /// the in-edges to symbols it no longer has.
    fn drop_old_edges(&self, repo: &str, path: &str, live: &[SymbolId]) -> Result<(), String> {
        let fp = file_prefix(repo, path);
        let live: HashSet<&SymbolId> = live.iter().collect();
        let mut keys = Vec::new();
        let mut prefix = b"out\0".to_vec();
        prefix.extend_from_slice(&fp);
        for (k, _) in self.kv.iter_prefix(EDGES_TABLE, &prefix)? {
            if let Some((_, a, kind, b)) = parse_key(&k) {
                keys.push(in_key(&a, &kind, &b));
            }
            keys.push(k);
        }
        let mut prefix = b"in\0".to_vec();
        prefix.extend_from_slice(&fp);
        for (k, _) in self.kv.iter_prefix(EDGES_TABLE, &prefix)? {
            if let Some((_, dst, kind, src)) = parse_key(&k)
                && !live.contains(&dst)
            {
                keys.push(out_key(&src, &kind, &dst));
                keys.push(k);
            }
        }
        self.kv.delete_many(EDGES_TABLE, &keys)?;
        Ok(())
    }

    /// Every definition by name: `name -> [(repo, path, qualkey)]`
    /// (impl blocks left out: they name a type, not define one).
    fn name_map(&self) -> Result<HashMap<String, Vec<SymbolId>>, String> {
        let mut map: HashMap<String, Vec<SymbolId>> = HashMap::new();
        for (k, v) in self.kv.iter_prefix(NAMES_TABLE, b"n\0")? {
            if !is_target_kind(&String::from_utf8_lossy(&v)) {
                continue;
            }
            let Ok(s) = std::str::from_utf8(&k) else {
                continue;
            };
            let p: Vec<&str> = s.split('\0').collect();
            if p.len() != 5 {
                continue;
            }
            map.entry(p[1].to_string()).or_default().push(SymbolId {
                repo: p[2].to_string(),
                path: p[3].to_string(),
                qualname: p[4].to_string(),
            });
        }
        Ok(map)
    }
}

fn ident_re() -> &'static Regex {
    static R: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| Regex::new(r"\b[A-Za-z_][A-Za-z0-9_]*\b").expect("ident pattern"))
}

/// `(src, dst, count)` for one file: each identifier at line L names a
/// target; the innermost symbol of the file covering L (or the file) is
/// the source.
fn file_edges(
    repo: &str,
    path: &str,
    text: &str,
    lang: Option<Lang>,
    symbols: &[Symbol],
    ids: &[SymbolId],
    names: &HashMap<String, Vec<SymbolId>>,
) -> Vec<(SymbolId, SymbolId, u32)> {
    let file = SymbolId::file(repo, path);
    let mut counts: HashMap<(usize, SymbolId), u32> = HashMap::new();
    let mut target_of: HashMap<&str, Option<&SymbolId>> = HashMap::new();
    for (ln, line) in text.lines().enumerate() {
        let ln = ln as u32 + 1;
        let mut src: Option<usize> = None;
        for (i, s) in symbols.iter().enumerate() {
            if s.start <= ln && ln <= s.end && src.is_none_or(|j| symbols[j].depth < s.depth) {
                src = Some(i);
            }
        }
        for m in ident_re().find_iter(line) {
            let tok = m.as_str();
            if tok.len() < 3 || is_keyword(lang, tok) || is_noise(tok) {
                continue;
            }
            let dst = *target_of
                .entry(tok)
                .or_insert_with(|| resolve(tok, repo, names));
            let Some(dst) = dst else { continue };
            let src_id = src.map(|i| &ids[i]).unwrap_or(&file);
            if src_id == dst {
                continue;
            }
            *counts
                .entry((src.map(|i| i + 1).unwrap_or(0), dst.clone()))
                .or_default() += 1;
        }
    }
    let mut by_src: HashMap<usize, Vec<(SymbolId, u32)>> = HashMap::new();
    for ((s, dst), w) in counts {
        by_src.entry(s).or_default().push((dst, w));
    }
    let mut out = Vec::new();
    let mut srcs: Vec<usize> = by_src.keys().copied().collect();
    srcs.sort_unstable();
    for s in srcs {
        let mut targets = by_src.remove(&s).unwrap_or_default();
        targets.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        targets.truncate(MAX_TARGETS);
        let src_id = if s == 0 {
            file.clone()
        } else {
            ids[s - 1].clone()
        };
        for (dst, w) in targets {
            out.push((src_id.clone(), dst, w));
        }
    }
    out
}

/// The one definition `tok` names from `repo`, if there is exactly one.
fn resolve<'a>(
    tok: &str,
    repo: &str,
    names: &'a HashMap<String, Vec<SymbolId>>,
) -> Option<&'a SymbolId> {
    let defs = names.get(tok)?;
    let mut here = defs.iter().filter(|d| d.repo == repo);
    match (here.next(), here.next()) {
        (Some(one), None) => Some(one),
        (Some(_), Some(_)) => None,
        (None, _) => (tok.len() >= CROSS_REPO_MIN_LEN && defs.len() == 1).then(|| &defs[0]),
    }
}

/// Generic names that pivot to "any code", not to a definition.
fn is_noise(tok: &str) -> bool {
    matches!(
        tok,
        "Self"
            | "self"
            | "String"
            | "Vec"
            | "Option"
            | "Some"
            | "None"
            | "Result"
            | "Box"
            | "Arc"
            | "Cow"
            | "Path"
            | "PathBuf"
            | "HashMap"
            | "BTreeMap"
            | "HashSet"
            | "BTreeSet"
            | "Iterator"
            | "Default"
            | "Clone"
            | "Copy"
            | "Debug"
            | "Display"
            | "Send"
            | "Sync"
            | "Drop"
            | "From"
            | "Into"
            | "AsRef"
            | "Deref"
            | "Hash"
            | "Sized"
            | "true"
            | "false"
            | "new"
            | "get"
            | "set"
            | "len"
            | "map"
            | "put"
            | "add"
            | "run"
            | "str"
            | "int"
            | "log"
            | "err"
            | "end"
            | "key"
            | "val"
            | "obj"
            | "res"
            | "req"
            | "ctx"
            | "args"
            | "kwargs"
            | "init"
            | "main"
            | "data"
            | "value"
            | "item"
            | "items"
            | "keys"
            | "values"
            | "list"
            | "dict"
            | "push"
            | "pop"
            | "next"
            | "iter"
            | "open"
            | "read"
            | "write"
            | "close"
            | "send"
            | "format"
            | "join"
            | "split"
            | "append"
            | "extend"
            | "update"
            | "clear"
            | "copy"
            | "print"
            | "console"
            | "error"
            | "result"
            | "options"
            | "props"
            | "state"
    )
}

/// A keyword of the file's language (no edge to a symbol so named).
fn is_keyword(lang: Option<Lang>, tok: &str) -> bool {
    let list: &[&str] = match lang {
        Some(Lang::Python) => &[
            "def", "class", "return", "import", "from", "elif", "else", "for", "while", "try",
            "except", "finally", "with", "lambda", "yield", "pass", "break", "continue", "and",
            "not", "None", "True", "False", "async", "await", "global", "nonlocal", "raise",
            "assert", "del",
        ],
        Some(Lang::TypeScript) => &[
            "function",
            "const",
            "let",
            "var",
            "return",
            "import",
            "export",
            "from",
            "default",
            "class",
            "extends",
            "new",
            "this",
            "super",
            "else",
            "for",
            "while",
            "switch",
            "case",
            "break",
            "continue",
            "try",
            "catch",
            "finally",
            "throw",
            "typeof",
            "instanceof",
            "void",
            "delete",
            "await",
            "async",
            "yield",
            "interface",
            "type",
            "enum",
            "implements",
            "public",
            "private",
            "protected",
            "static",
            "readonly",
            "null",
            "undefined",
            "true",
            "false",
            "string",
            "number",
            "boolean",
            "any",
            "unknown",
            "never",
            "object",
        ],
        Some(Lang::Rust) => &[
            "let", "mut", "pub", "crate", "super", "use", "mod", "struct", "enum", "trait", "impl",
            "for", "where", "match", "else", "loop", "while", "return", "break", "continue", "dyn",
            "ref", "move", "async", "await", "const", "static", "type", "unsafe", "extern", "u8",
            "u16", "u32", "u64", "usize", "i32", "i64", "f32", "f64", "bool",
        ],
        Some(Lang::Go) => &[
            "func",
            "package",
            "import",
            "var",
            "const",
            "type",
            "struct",
            "interface",
            "map",
            "chan",
            "defer",
            "return",
            "else",
            "for",
            "range",
            "switch",
            "case",
            "default",
            "select",
            "break",
            "continue",
            "fallthrough",
            "nil",
            "true",
            "false",
            "string",
            "int",
            "int64",
            "error",
            "bool",
            "byte",
        ],
        Some(Lang::Groovy) => &[
            "def",
            "class",
            "return",
            "else",
            "for",
            "while",
            "new",
            "this",
            "stage",
            "steps",
            "echo",
            "script",
            "pipeline",
            "agent",
            "any",
            "stages",
            "environment",
            "post",
            "always",
            "true",
            "false",
            "null",
        ],
        Some(Lang::Shell) => &[
            "then", "else", "elif", "for", "while", "done", "case", "esac", "function", "local",
            "export", "echo", "return",
        ],
        Some(Lang::Sql) => &[
            "select", "from", "where", "insert", "update", "delete", "create", "table", "view",
            "index", "join", "and", "not", "null", "into", "values", "set", "group", "order",
            "having", "limit", "SELECT", "FROM", "WHERE", "INSERT", "UPDATE", "DELETE", "CREATE",
            "TABLE", "VIEW", "INDEX", "JOIN", "AND", "NOT", "NULL", "INTO", "VALUES", "SET",
            "GROUP", "ORDER", "HAVING", "LIMIT",
        ],
        None => &[],
    };
    list.contains(&tok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::canonical_root;
    use crate::index::test_support::{bump_mtime, index, repo, write};

    const B_PY: &str = "def load_user(uid):\n    return uid\n\n\ndef unused():\n    pass\n";
    const A_PY: &str =
        "from b import load_user\n\n\ndef main():\n    u = load_user(1)\n    return load_user(u)\n";

    #[test]
    fn a_call_makes_one_uses_edge_readable_both_ways() {
        let (ix, _db) = index();
        let r = repo("edges", &[("a.py", A_PY), ("b.py", B_PY)]);
        let stats = ix.index_repo(&r).unwrap();
        let root = canonical_root(&r).display().to_string();
        let main = SymbolId {
            repo: root.clone(),
            path: "a.py".into(),
            qualname: "main".into(),
        };
        let load = SymbolId {
            repo: root.clone(),
            path: "b.py".into(),
            qualname: "load_user".into(),
        };
        let out = ix.edges_out(&main, USES);
        assert_eq!(
            out,
            vec![Edge {
                src: main.clone(),
                kind: USES.into(),
                dst: load.clone(),
                w: 2
            }]
        );
        let incoming = ix.edges_in(&load, USES);
        let srcs: Vec<&SymbolId> = incoming.iter().map(|e| &e.src).collect();
        // `main` calls it twice; the import line is the file's.
        assert!(srcs.contains(&&main), "{incoming:?}");
        assert!(
            srcs.contains(&&SymbolId::file(&root, "a.py")),
            "{incoming:?}"
        );
        assert_eq!(stats.edges, 2, "{stats:?}");
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn an_ambiguous_name_makes_no_edge() {
        let (ix, _db) = index();
        let r = repo(
            "ambig",
            &[
                ("a.py", A_PY),
                ("b.py", B_PY),
                ("c.py", "def load_user(name):\n    return name\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        let root = canonical_root(&r).display().to_string();
        let main = SymbolId {
            repo: root,
            path: "a.py".into(),
            qualname: "main".into(),
        };
        assert!(ix.edges_out(&main, USES).is_empty());
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn a_file_re_index_replaces_its_edges() {
        let (ix, _db) = index();
        let r = repo("reidx", &[("a.py", A_PY), ("b.py", B_PY)]);
        ix.index_repo(&r).unwrap();
        let root = canonical_root(&r).display().to_string();
        let main = SymbolId {
            repo: root.clone(),
            path: "a.py".into(),
            qualname: "main".into(),
        };
        let unused = SymbolId {
            repo: root.clone(),
            path: "b.py".into(),
            qualname: "unused".into(),
        };
        let load = SymbolId {
            repo: root.clone(),
            path: "b.py".into(),
            qualname: "load_user".into(),
        };
        write(&r, &[("a.py", "def main():\n    return unused()\n")]);
        bump_mtime(&r.join("a.py"));
        ix.index_repo(&r).unwrap();
        let out = ix.edges_out(&main, USES);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].dst, unused);
        assert!(
            ix.edges_in(&load, USES).is_empty(),
            "the old edge's in-row went too"
        );
        // A deleted file's edges go with it, both rows.
        std::fs::remove_file(r.join("a.py")).unwrap();
        ix.index_repo(&r).unwrap();
        assert!(ix.edges_out(&main, USES).is_empty());
        assert!(ix.edges_in(&unused, USES).is_empty());
        let _ = std::fs::remove_dir_all(r);
    }

    /// K2 1b: `a.py` calls `load_user` before anything defines it; a
    /// later run adds `b.py` with the definition, and the edge from the
    /// unchanged `a.py` appears. Removing the definition again drops it.
    #[test]
    fn a_new_symbol_gets_edges_from_unchanged_files() {
        let (ix, _db) = index();
        let r = repo(
            "newname",
            &[
                ("a.py", "def main():\n    return load_user(1)\n"),
                ("c.py", "def other():\n    return 2\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        let root = canonical_root(&r).display().to_string();
        let main = SymbolId {
            repo: root.clone(),
            path: "a.py".into(),
            qualname: "main".into(),
        };
        assert!(
            ix.edges_out(&main, USES).is_empty(),
            "nothing defines it yet"
        );
        write(&r, &[("b.py", "def load_user(uid):\n    return uid\n")]);
        let s = ix.index_repo(&r).unwrap();
        assert_eq!(s.files_indexed, 1, "only b.py was cut: {s:?}");
        let out = ix.edges_out(&main, USES);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(
            out[0].dst,
            SymbolId {
                repo: root.clone(),
                path: "b.py".into(),
                qualname: "load_user".into(),
            }
        );
        assert_eq!(s.edges, 1, "{s:?}");
        // The definition goes: so does the edge into it.
        std::fs::remove_file(r.join("b.py")).unwrap();
        ix.index_repo(&r).unwrap();
        assert!(ix.edges_out(&main, USES).is_empty());
        let _ = std::fs::remove_dir_all(r);
    }

    /// More new names than the full-text lookup is worth: every file of
    /// the root gets the pass.
    #[test]
    fn many_new_names_re_run_every_file() {
        let (ix, _db) = index();
        let calls: String = (0..60).map(|i| format!("    fn_{i:02}_x()\n")).collect();
        let r = repo("manynames", &[("a.py", &format!("def main():\n{calls}"))]);
        ix.index_repo(&r).unwrap();
        let defs: String = (0..60)
            .map(|i| format!("def fn_{i:02}_x():\n    pass\n\n"))
            .collect();
        write(&r, &[("b.py", &defs)]);
        ix.index_repo(&r).unwrap();
        let main = SymbolId {
            repo: canonical_root(&r).display().to_string(),
            path: "a.py".into(),
            qualname: "main".into(),
        };
        assert_eq!(ix.edges_out(&main, USES).len(), 60);
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn cross_repo_edges_need_a_unique_long_name() {
        let (ix, _db) = index();
        let lib = repo(
            "xlib",
            &[(
                "lib.py",
                "def fetch_profile(uid):\n    return uid\n\ndef ab_x():\n    pass\n",
            )],
        );
        let app = repo(
            "xapp",
            &[(
                "app.py",
                "def handler():\n    fetch_profile(1)\n    ab_x()\n",
            )],
        );
        ix.index_repo(&lib).unwrap();
        ix.index_repo(&app).unwrap();
        let h = SymbolId {
            repo: canonical_root(&app).display().to_string(),
            path: "app.py".into(),
            qualname: "handler".into(),
        };
        let out = ix.edges_out(&h, USES);
        assert_eq!(out.len(), 1, "only the long name crosses: {out:?}");
        assert_eq!(out[0].dst.qualname, "fetch_profile");
        let _ = (std::fs::remove_dir_all(lib), std::fs::remove_dir_all(app));
    }
}
