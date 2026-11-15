//! `[[links]]`: the forms, resolving them, the one under the cursor, and
//! the `[[` autocomplete.
//!
//! Forms: `[[Title]]`, `[[Title#Heading]]`, `[[Title|alias]]` (and
//! `[[Title#Heading|alias]]`) reach a note; `[[path/to/file.rs]]` and
//! `[[file.rs#symbol]]` reach code - a note title wins when one matches,
//! otherwise a target that looks like a file name is a code link,
//! resolved through the [`CodeLookup`] (the indexed / workspace files,
//! then the symbol's declaration line).
//!
//! A code link may name its repo: `[[kludge:crates/x/src/lib.rs#run]]`
//! (K2). The prefix before the first `:` is the repo when it comes before
//! any `/`, holds no `.` or space and the text after the `:` doesn't
//! start with a space (so a note titled `Decision: x` is still a title).
//! A note title still wins; then the code index's symbol table
//! ([`CodeLookup::symbol_in_index`]); the workspace walk is the fallback
//! for an unindexed file.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kludge_agents::index::Index;
use kludge_storage::VectorStore;

/// The parts of one `[[...]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkParts {
    /// The note title or file path (trimmed), the repo prefix included.
    pub target: String,
    /// After `#`: a heading (note) or a symbol (code).
    pub anchor: Option<String>,
    /// After `|`: the text shown instead.
    pub alias: Option<String>,
    /// The `repo:` prefix of a code link (`kludge` in `kludge:src/a.rs`).
    pub repo: Option<String>,
    /// The code target without its repo prefix (`target` when none).
    pub path: String,
}

/// `(repo, rest)` of a link target: the repo prefix when the text before
/// the first `:` comes before any `/`, is non-empty, holds no `.` or
/// whitespace, and the text after it is non-empty and doesn't start with
/// whitespace.
pub(crate) fn split_repo(target: &str) -> (Option<String>, &str) {
    let Some(colon) = target.find(':') else {
        return (None, target);
    };
    let (head, rest) = (&target[..colon], &target[colon + 1..]);
    let ok = !head.is_empty()
        && !head.contains(['/', '.', '\\'])
        && !head.chars().any(char::is_whitespace)
        && !rest.is_empty()
        && !rest.starts_with(char::is_whitespace)
        && target.find('/').is_none_or(|slash| colon < slash);
    if ok {
        (Some(head.to_string()), rest)
    } else {
        (None, target)
    }
}

/// Split the inside of `[[...]]` into target, `#anchor`, `|alias`.
pub(crate) fn parse_link(inner: &str) -> LinkParts {
    let (main, alias) = match inner.split_once('|') {
        Some((m, a)) => (m, Some(a.trim().to_string()).filter(|a| !a.is_empty())),
        None => (inner, None),
    };
    let (target, anchor) = match main.split_once('#') {
        Some((t, a)) => (t, Some(a.trim().to_string()).filter(|a| !a.is_empty())),
        None => (main, None),
    };
    let target = target.trim().to_string();
    let (repo, path) = split_repo(&target);
    let path = path.to_string();
    LinkParts {
        target,
        anchor,
        alias,
        repo,
        path,
    }
}

/// The lowercased note title a link points at (backlinks and the graph
/// key on it): the target without `#heading` / `|alias`.
pub(crate) fn link_key(inner: &str) -> String {
    parse_link(inner).target.to_lowercase()
}

/// Whether `target` reads as a file name: its last segment has a
/// 1-6 character alphanumeric extension (`lib.rs`, `a/b.tsx`).
pub(crate) fn looks_like_file(target: &str) -> bool {
    let last = target.rsplit('/').next().unwrap_or(target);
    match last.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty()
                && !ext.is_empty()
                && ext.len() <= 6
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && !target.contains(' ')
        }
        None => false,
    }
}

/// Every `[[...]]` on `line`: `(start, end, inner)` byte offsets, `end`
/// past the closing `]]`.
pub(crate) fn links_in_line(line: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(open) = line[at..].find("[[") {
        let s = at + open;
        let Some(close) = line[s + 2..].find("]]") else {
            break;
        };
        let e = s + 2 + close + 2;
        out.push((s, e, &line[s + 2..e - 2]));
        at = e;
    }
    out
}

/// The link under character column `col` of `line`; failing that, the
/// first one after it, then the last one before it (the cursor sits on
/// the line, near a link).
pub(crate) fn link_at(line: &str, col: usize) -> Option<String> {
    let links = links_in_line(line);
    if links.is_empty() {
        return None;
    }
    let byte = line
        .char_indices()
        .nth(col)
        .map(|(i, _)| i)
        .unwrap_or(line.len());
    if let Some((_, _, inner)) = links.iter().find(|(s, e, _)| *s <= byte && byte < *e) {
        return Some(inner.to_string());
    }
    if let Some((_, _, inner)) = links.iter().find(|(s, _, _)| *s > byte) {
        return Some(inner.to_string());
    }
    links.last().map(|(_, _, inner)| inner.to_string())
}

/// Where a link goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Resolved {
    /// A note (its id), and the heading to jump to.
    Note { id: String, heading: Option<String> },
    /// A file, at a line (1-based) when a symbol was found.
    Code { path: PathBuf, line: Option<u32> },
    /// Nothing matched; the message says what was tried.
    Unresolved(String),
}

/// Resolve the inside of a `[[...]]` against the notes (`(id, title)`)
/// and the code.
pub(crate) fn resolve(
    inner: &str,
    notes: &[(String, String)],
    code: Option<&dyn CodeLookup>,
) -> Resolved {
    let parts = parse_link(inner);
    let key = parts.target.to_lowercase();
    if key.is_empty() {
        return Resolved::Unresolved("empty link".into());
    }
    if let Some((id, _)) = notes.iter().find(|(_, t)| t.to_lowercase() == key) {
        return Resolved::Note {
            id: id.clone(),
            heading: parts.anchor,
        };
    }
    if looks_like_file(&parts.path) {
        let Some(code) = code else {
            return Resolved::Unresolved(format!("no workspace to find {}", parts.target));
        };
        // The symbol table first (repo-qualified or not), then the file
        // itself in a named repo's indexed root.
        let sym = parts.anchor.as_deref().unwrap_or("");
        if let Some((path, line)) = code.symbol_in_index(parts.repo.as_deref(), &parts.path, sym) {
            return Resolved::Code {
                path,
                line: (line > 0).then_some(line),
            };
        }
        // The workspace walk: an unindexed file.
        let Some(path) = code.resolve_file(&parts.path) else {
            return Resolved::Unresolved(format!("no file {}", parts.target));
        };
        let line = parts
            .anchor
            .as_deref()
            .and_then(|sym| code.symbol_line(&path, sym));
        return Resolved::Code { path, line };
    }
    Resolved::Unresolved(format!("no note titled {}", parts.target))
}

/// A code link's `(repo, path, symbol)` as written (`repo` / `symbol`
/// empty when absent), or `None` when `inner` isn't one: it names a
/// note in `titles` (lowercased) or doesn't look like a file.
pub(crate) fn code_link(
    inner: &str,
    titles: &std::collections::HashSet<String>,
) -> Option<(String, String, String)> {
    let p = parse_link(inner);
    if p.target.is_empty() || titles.contains(&p.target.to_lowercase()) {
        return None;
    }
    if !looks_like_file(&p.path) {
        return None;
    }
    Some((
        p.repo.unwrap_or_default(),
        p.path,
        p.anchor.unwrap_or_default(),
    ))
}

/// One code symbol a graph row stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeNode {
    /// The repo's name (its root's last segment).
    pub repo: String,
    /// Repo-relative.
    pub path: String,
    /// The qualname; empty for the file itself.
    pub symbol: String,
    /// The file, absolute.
    pub abs: PathBuf,
    /// 1-based declaration line (1 for a file).
    pub line: u32,
}

impl CodeNode {
    /// `repo:path#symbol`, as a link writes it.
    pub fn label(&self) -> String {
        kludge_tab_api::code_links::link_text(&self.repo, &self.path, &self.symbol)
    }
}

/// One related code chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeHit {
    pub path: PathBuf,
    /// For display: the path relative to its repo.
    pub label: String,
    pub start_line: u32,
    pub end_line: u32,
    pub score: f32,
    /// The qualname of the symbol the chunk is (part of), when it is.
    pub symbol: Option<String>,
    /// That symbol's kind (`function`, `method`, ...).
    pub kind: Option<String>,
}

/// The code side of links and Related: which files exist, where a
/// symbol is declared, and the chunks nearest an embedding.
pub trait CodeLookup: Send + Sync {
    /// Workspace-relative paths, for resolving a bare file name and for
    /// the `[[` autocomplete. May be empty until a background walk lands.
    fn files(&self) -> Vec<String>;
    /// The absolute path a link target names, if the file exists.
    fn resolve_file(&self, target: &str) -> Option<PathBuf>;
    /// The 1-based line declaring `symbol` in `path`.
    fn symbol_line(&self, path: &Path, symbol: &str) -> Option<u32>;
    /// The coder index's chunks nearest `embedding`, best first.
    fn related(&self, embedding: &[f32], k: usize) -> Vec<CodeHit>;
    /// Where `symbol` of `path` (matched by suffix) is declared, from the
    /// code index's symbol table: the absolute file and the 1-based line.
    /// `repo` narrows to the root of that name (or canonical path). An
    /// empty `symbol` asks for the file in `repo`'s root (line 0).
    fn symbol_in_index(
        &self,
        _repo: Option<&str>,
        _path: &str,
        _symbol: &str,
    ) -> Option<(PathBuf, u32)> {
        None
    }
    /// The qualnames the index knows in `path` (the `[[file#` autocomplete).
    fn file_symbols(&self, _repo: Option<&str>, _path: &str) -> Vec<String> {
        Vec::new()
    }
    /// The symbol a code link names, as a graph node.
    fn code_node(&self, _repo: Option<&str>, _path: &str, _symbol: &str) -> Option<CodeNode> {
        None
    }
    /// The `uses` neighbours of `node`: `(what it uses, what uses it)`, at
    /// most `cap` each, heaviest first.
    fn uses(&self, _node: &CodeNode, _cap: usize) -> (Vec<CodeNode>, Vec<CodeNode>) {
        (Vec::new(), Vec::new())
    }
}

/// Whether the canonical `root` is the repo a link names: its last
/// segment, or the path itself.
pub(crate) fn repo_matches(root: &str, repo: &str) -> bool {
    root == repo
        || Path::new(root)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(repo))
}

/// The last segment of a canonical root.
pub(crate) fn repo_name(root: &str) -> String {
    Path::new(root)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(root)
        .to_string()
}

/// The default [`CodeLookup`]: files under the session's workspace root
/// (walked once, on a thread, on first use), symbols found by reading the
/// file, Related from the coder index's chunk table.
pub struct WorkspaceCode {
    root: PathBuf,
    vec: Arc<dyn VectorStore>,
    files: Arc<Mutex<Option<Vec<String>>>>,
    walking: Mutex<bool>,
    /// The shared code index (symbols, `uses` edges); `None` in a build
    /// or test without one.
    index: Option<Arc<Index>>,
    /// The last `file_symbols` answer, by `(repo, path)`: typing after
    /// `[[file#` narrows in memory.
    sym_cache: SymCache,
}

type SymCache = Mutex<Option<((Option<String>, String), Vec<String>)>>;

/// Most files the workspace walk keeps.
const WALK_CAP: usize = 20_000;

impl WorkspaceCode {
    /// Over `root` (the session's cwd) and the shared vector store.
    pub fn new(root: PathBuf, vec: Arc<dyn VectorStore>) -> Self {
        Self {
            root,
            vec,
            files: Arc::new(Mutex::new(None)),
            walking: Mutex::new(false),
            index: None,
            sym_cache: Mutex::new(None),
        }
    }

    /// With the code index (symbols for code links, `uses` edges).
    pub fn with_index(mut self, index: Option<Arc<Index>>) -> Self {
        self.index = index;
        self
    }

    /// The indexed root a link's `repo` (or, without one, the file at
    /// `path`) points into, and `path` relative to it.
    fn root_for(&self, index: &Index, repo: Option<&str>, path: &str) -> Option<(String, String)> {
        let roots = index.indexed_roots();
        let rel = path.trim_start_matches("./");
        for r in &roots {
            let rs = r.display().to_string();
            if repo.is_some_and(|name| !repo_matches(&rs, name)) {
                continue;
            }
            if Path::new(rel).is_absolute() {
                if let Ok(x) = Path::new(rel).strip_prefix(r) {
                    return Some((rs, x.to_string_lossy().replace('\\', "/")));
                }
                continue;
            }
            if r.join(rel).is_file() {
                return Some((rs, rel.to_string()));
            }
        }
        // A bare file name: the workspace walk's answer, if it sits in a root.
        let abs = self.resolve_file(rel)?;
        let abs = kludge_agents::index::canonical_root(&abs);
        roots.iter().find_map(|r| {
            let rs = r.display().to_string();
            if repo.is_some_and(|name| !repo_matches(&rs, name)) {
                return None;
            }
            let x = abs.strip_prefix(r).ok()?;
            Some((rs, x.to_string_lossy().replace('\\', "/")))
        })
    }

    fn best_symbol(
        index: &Index,
        repo: Option<&str>,
        path: &str,
        symbol: &str,
    ) -> Option<kludge_kg::Symbol> {
        index
            .symbol(None, &format!("{path}#{symbol}"))
            .into_iter()
            .filter(|s| repo.is_none_or(|r| repo_matches(&s.repo, r)))
            .filter(|s| kludge_tab_api::code_links::path_matches(path, &s.path))
            .min_by_key(|s| (s.qualname != symbol, s.path.len(), s.start))
    }

    fn start_walk(&self) {
        let mut walking = self.walking.lock().unwrap_or_else(|e| e.into_inner());
        if *walking {
            return;
        }
        *walking = true;
        let root = self.root.clone();
        let slot = self.files.clone();
        let _ = std::thread::Builder::new()
            .name("kludge-notes-walk".into())
            .spawn(move || {
                let mut out = Vec::new();
                walk(&root, &root, &mut out);
                out.sort();
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(out);
            });
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        if out.len() >= WALK_CAP {
            return;
        }
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.')
            || matches!(name.as_ref(), "target" | "node_modules" | "dist" | "build")
        {
            continue;
        }
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(root, &p, out),
            Ok(t) if t.is_file() => {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            _ => {}
        }
    }
}

impl CodeLookup for WorkspaceCode {
    fn files(&self) -> Vec<String> {
        let got = self.files.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match got {
            Some(f) => f,
            None => {
                self.start_walk();
                Vec::new()
            }
        }
    }

    fn resolve_file(&self, target: &str) -> Option<PathBuf> {
        resolve_file_in(&self.root, &self.files(), target)
    }

    fn symbol_line(&self, path: &Path, symbol: &str) -> Option<u32> {
        let meta = std::fs::metadata(path).ok()?;
        if meta.len() > 4 * 1024 * 1024 {
            return None;
        }
        let text = std::fs::read_to_string(path).ok()?;
        find_symbol(&text, symbol)
    }

    fn symbol_in_index(
        &self,
        repo: Option<&str>,
        path: &str,
        symbol: &str,
    ) -> Option<(PathBuf, u32)> {
        let index = self.index.as_ref()?;
        if symbol.is_empty() {
            // The file in a named repo's root.
            repo?;
            let (root, rel) = self.root_for(index, repo, path)?;
            let abs = Path::new(&root).join(rel);
            return abs.is_file().then_some((abs, 0));
        }
        let s = Self::best_symbol(index, repo, path, symbol)?;
        Some((Path::new(&s.repo).join(&s.path), s.start))
    }

    fn file_symbols(&self, repo: Option<&str>, path: &str) -> Vec<String> {
        let Some(index) = self.index.as_ref() else {
            return Vec::new();
        };
        let key = (repo.map(str::to_string), path.to_string());
        let mut cache = self.sym_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, v)) = cache.as_ref()
            && *k == key
        {
            return v.clone();
        }
        let syms: Vec<String> = match self.root_for(index, repo, path) {
            Some((root, rel)) => index
                .symbols_in(&root, &rel)
                .into_iter()
                .map(|s| s.qualname)
                .collect(),
            None => Vec::new(),
        };
        *cache = Some((key, syms.clone()));
        syms
    }

    fn code_node(&self, repo: Option<&str>, path: &str, symbol: &str) -> Option<CodeNode> {
        let index = self.index.as_ref()?;
        if symbol.is_empty() {
            let (root, rel) = self.root_for(index, repo, path)?;
            return Some(CodeNode {
                repo: repo_name(&root),
                abs: Path::new(&root).join(&rel),
                path: rel,
                symbol: String::new(),
                line: 1,
            });
        }
        let s = Self::best_symbol(index, repo, path, symbol)?;
        Some(CodeNode {
            repo: repo_name(&s.repo),
            abs: Path::new(&s.repo).join(&s.path),
            path: s.path,
            symbol: s.qualname,
            line: s.start,
        })
    }

    fn uses(&self, node: &CodeNode, cap: usize) -> (Vec<CodeNode>, Vec<CodeNode>) {
        match self.index.as_ref() {
            Some(index) => index_uses(index, node, cap),
            None => (Vec::new(), Vec::new()),
        }
    }

    fn related(&self, embedding: &[f32], k: usize) -> Vec<CodeHit> {
        let table = kludge_agents::index::INDEX_TABLES[0];
        self.vec
            .search(table, embedding, k)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|h| {
                let p = &h.payload;
                let path = p.get("path")?.as_str()?.to_string();
                let root = p.get("repo_root").and_then(|v| v.as_str()).unwrap_or("");
                Some(CodeHit {
                    path: Path::new(root).join(&path),
                    label: path,
                    start_line: p.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
                    end_line: p.get("end_line").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
                    score: 1.0 - h.distance,
                    symbol: p.get("symbol").and_then(|v| v.as_str()).map(str::to_string),
                    kind: p.get("kind").and_then(|v| v.as_str()).map(str::to_string),
                })
            })
            .collect()
    }
}

/// The `uses` neighbours of `node` in `index` (see [`CodeLookup::uses`]).
pub(crate) fn index_uses(
    index: &Index,
    node: &CodeNode,
    cap: usize,
) -> (Vec<CodeNode>, Vec<CodeNode>) {
    // The node's canonical root: its absolute file minus its path.
    let abs = node.abs.to_string_lossy();
    let root = abs
        .strip_suffix(node.path.as_str())
        .map(|r| r.trim_end_matches('/').to_string())
        .unwrap_or_default();
    let id = kludge_kg::SymbolId {
        repo: root,
        path: node.path.clone(),
        qualname: node.symbol.clone(),
    };
    let to_node = |sid: &kludge_kg::SymbolId| -> CodeNode {
        let line = if sid.qualname.is_empty() {
            1
        } else {
            index
                .symbol(Some(&sid.repo), &format!("{}#{}", sid.path, sid.qualname))
                .into_iter()
                .find(|s| s.path == sid.path && s.qualname == sid.qualname)
                .map_or(1, |s| s.start)
        };
        CodeNode {
            repo: repo_name(&sid.repo),
            path: sid.path.clone(),
            symbol: sid.qualname.clone(),
            abs: Path::new(&sid.repo).join(&sid.path),
            line,
        }
    };
    let out = index
        .edges_out(&id, kludge_kg::USES)
        .iter()
        .take(cap)
        .map(|e| to_node(&e.dst))
        .collect();
    let inn = index
        .edges_in(&id, kludge_kg::USES)
        .iter()
        .take(cap)
        .map(|e| to_node(&e.src))
        .collect();
    (out, inn)
}

/// `target` under `root`: the exact relative (or absolute) path when it
/// exists, else the one listed file ending in `/<target>` (shortest first).
pub(crate) fn resolve_file_in(root: &Path, files: &[String], target: &str) -> Option<PathBuf> {
    let t = target.trim_start_matches("./");
    let direct = if Path::new(t).is_absolute() {
        PathBuf::from(t)
    } else {
        root.join(t)
    };
    if direct.is_file() {
        return Some(direct);
    }
    let suffix = format!("/{t}");
    files
        .iter()
        .filter(|f| f.as_str() == t || f.ends_with(&suffix))
        .min_by_key(|f| f.len())
        .map(|f| root.join(f))
}

/// The 1-based line declaring `symbol` in `text`: a `fn` / `struct` /
/// `enum` / `trait` / `type` / `const` / `static` / `mod` / `impl` /
/// `class` / `def` / `function` / `interface` / `let` / `var` line naming
/// it; failing that, the first line holding it as a whole word.
pub(crate) fn find_symbol(text: &str, symbol: &str) -> Option<u32> {
    const KW: &[&str] = &[
        "fn",
        "struct",
        "enum",
        "trait",
        "type",
        "const",
        "static",
        "mod",
        "impl",
        "class",
        "def",
        "function",
        "interface",
        "let",
        "var",
        "macro_rules!",
    ];
    let sym = symbol.trim().trim_end_matches("()");
    if sym.is_empty() {
        return None;
    }
    let mut word_hit = None;
    for (i, line) in text.lines().enumerate() {
        let words: Vec<&str> = line
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '!'))
            .filter(|w| !w.is_empty())
            .collect();
        for pair in words.windows(2) {
            if KW.contains(&pair[0]) && pair[1] == sym {
                return Some(i as u32 + 1);
            }
        }
        if word_hit.is_none() && words.contains(&sym) {
            word_hit = Some(i as u32 + 1);
        }
    }
    word_hit
}

/// The `[[` being typed before the cursor: the text after the last
/// unclosed `[[` on `line` up to char column `col`, and the char column
/// it starts at. `None` when the cursor isn't inside an open `[[`.
pub(crate) fn open_link_prefix(line: &str, col: usize) -> Option<(usize, String)> {
    let before: String = line.chars().take(col).collect();
    let open = before.rfind("[[")?;
    let after = &before[open + 2..];
    if after.contains("]]") || after.contains('[') {
        return None;
    }
    let start_col = before[..open + 2].chars().count();
    Some((start_col, after.to_string()))
}

/// Up to `limit` completions after `[[<target>#<query>`: the symbols
/// (`syms`) starting with `query` (the qualname or its last part), then
/// those holding it, each as `<target>#<symbol>`.
pub(crate) fn complete_symbols(
    target: &str,
    query: &str,
    syms: &[String],
    limit: usize,
) -> Vec<String> {
    let q = query.to_lowercase();
    let mut ranked: Vec<(u8, &String)> = syms
        .iter()
        .filter_map(|s| {
            let l = s.to_lowercase();
            let short = l.rsplit('.').next().unwrap_or(&l);
            if q.is_empty() || l.starts_with(&q) || short.starts_with(&q) {
                Some((0, s))
            } else if l.contains(&q) {
                Some((1, s))
            } else {
                None
            }
        })
        .collect();
    ranked.sort_by_key(|(r, _)| *r);
    let mut seen = std::collections::BTreeSet::new();
    ranked
        .into_iter()
        .filter(|(_, s)| seen.insert((*s).clone()))
        .take(limit)
        .map(|(_, s)| format!("{target}#{s}"))
        .collect()
}

/// Up to `limit` completions for `query`: note titles first, then file
/// paths, prefix matches before substring matches, case-insensitive.
pub(crate) fn complete(
    query: &str,
    titles: &[String],
    files: &[String],
    limit: usize,
) -> Vec<String> {
    let q = query.to_lowercase();
    let rank = |s: &str| -> Option<u8> {
        let l = s.to_lowercase();
        if q.is_empty() || l.starts_with(&q) {
            Some(0)
        } else if l.contains(&q) {
            Some(1)
        } else {
            None
        }
    };
    let mut out: Vec<(u8, u8, String)> = Vec::new();
    for t in titles {
        if let Some(r) = rank(t) {
            out.push((0, r, t.clone()));
        }
    }
    for f in files {
        let name = f.rsplit('/').next().unwrap_or(f);
        let r = match (rank(name), rank(f)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if let Some(r) = r {
            out.push((1, r, f.clone()));
        }
    }
    out.sort_by(|a, b| (a.1, a.0, a.2.len(), &a.2).cmp(&(b.1, b.0, b.2.len(), &b.2)));
    let mut seen = std::collections::BTreeSet::new();
    out.into_iter()
        .filter(|(_, _, s)| seen.insert(s.to_lowercase()))
        .take(limit)
        .map(|(_, _, s)| s)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeCode {
        root: PathBuf,
        files: Vec<String>,
        texts: Vec<(String, String)>,
    }

    impl CodeLookup for FakeCode {
        fn files(&self) -> Vec<String> {
            self.files.clone()
        }
        fn resolve_file(&self, target: &str) -> Option<PathBuf> {
            let suffix = format!("/{target}");
            self.files
                .iter()
                .find(|f| f.as_str() == target || f.ends_with(&suffix))
                .map(|f| self.root.join(f))
        }
        fn symbol_line(&self, path: &Path, symbol: &str) -> Option<u32> {
            let rel = path
                .strip_prefix(&self.root)
                .ok()?
                .to_string_lossy()
                .into_owned();
            let (_, text) = self.texts.iter().find(|(p, _)| *p == rel)?;
            find_symbol(text, symbol)
        }
        fn related(&self, _: &[f32], _: usize) -> Vec<CodeHit> {
            Vec::new()
        }
    }

    fn fake() -> FakeCode {
        FakeCode {
            root: PathBuf::from("/ws"),
            files: vec!["src/lib.rs".into(), "src/app/main.rs".into()],
            texts: vec![(
                "src/lib.rs".into(),
                "use x;\n\n/// docs\npub fn render_list() {}\nfn other() { render_list() }\n"
                    .into(),
            )],
        }
    }

    /// Plan test 4: every form resolves - note, heading, alias, file,
    /// symbol through a fake index.
    #[test]
    fn each_link_form_resolves() {
        let notes = vec![
            ("n1".to_string(), "Alpha".to_string()),
            ("n2".to_string(), "Beta Note".to_string()),
        ];
        let code = fake();
        let code: Option<&dyn CodeLookup> = Some(&code);
        assert_eq!(
            resolve("alpha", &notes, code),
            Resolved::Note {
                id: "n1".into(),
                heading: None
            }
        );
        assert_eq!(
            resolve("Beta Note#Plan", &notes, code),
            Resolved::Note {
                id: "n2".into(),
                heading: Some("Plan".into())
            }
        );
        assert_eq!(
            resolve("Alpha|the first", &notes, code),
            Resolved::Note {
                id: "n1".into(),
                heading: None
            }
        );
        assert_eq!(
            resolve("Alpha#Intro|see intro", &notes, code),
            Resolved::Note {
                id: "n1".into(),
                heading: Some("Intro".into())
            }
        );
        assert_eq!(
            resolve("src/app/main.rs", &notes, code),
            Resolved::Code {
                path: PathBuf::from("/ws/src/app/main.rs"),
                line: None
            }
        );
        assert_eq!(
            resolve("lib.rs#render_list", &notes, code),
            Resolved::Code {
                path: PathBuf::from("/ws/src/lib.rs"),
                line: Some(4)
            }
        );
        assert!(matches!(
            resolve("nope.rs", &notes, code),
            Resolved::Unresolved(_)
        ));
        assert!(matches!(
            resolve("Gamma", &notes, code),
            Resolved::Unresolved(_)
        ));
        assert_eq!(link_key("Alpha#H|a"), "alpha");
    }

    #[test]
    fn the_link_under_the_cursor() {
        let line = "see [[Alpha]] and [[Beta|b]] end";
        assert_eq!(link_at(line, 0).as_deref(), Some("Alpha"));
        assert_eq!(link_at(line, 6).as_deref(), Some("Alpha"));
        assert_eq!(link_at(line, 20).as_deref(), Some("Beta|b"));
        assert_eq!(link_at(line, 30).as_deref(), Some("Beta|b"));
        assert_eq!(link_at("no links", 2), None);
    }

    #[test]
    fn files_look_like_files() {
        assert!(looks_like_file("src/lib.rs"));
        assert!(looks_like_file("main.tsx"));
        assert!(!looks_like_file("Alpha"));
        assert!(!looks_like_file("v1.2 notes"));
        assert!(!looks_like_file(".env"));
    }

    #[test]
    fn autocomplete_finds_titles_then_files() {
        let titles = vec![
            "Alpha".to_string(),
            "Alphabet soup".to_string(),
            "Beta".to_string(),
        ];
        let files = vec!["src/alpha.rs".to_string(), "README.md".to_string()];
        assert_eq!(
            complete("alp", &titles, &files, 10),
            vec!["Alpha", "Alphabet soup", "src/alpha.rs"]
        );
        assert_eq!(complete("read", &titles, &files, 10), vec!["README.md"]);
        assert_eq!(open_link_prefix("a [[Al", 6), Some((4, "Al".into())));
        assert_eq!(open_link_prefix("a [[Al]] b", 10), None);
        assert_eq!(open_link_prefix("plain", 5), None);
    }

    /// A fake symbol table: `kludge:crates/dap/src/manager.rs#run_actor`
    /// at line 40, on top of the workspace fake.
    struct FakeIndexed(FakeCode);

    impl CodeLookup for FakeIndexed {
        fn files(&self) -> Vec<String> {
            self.0.files()
        }
        fn resolve_file(&self, target: &str) -> Option<PathBuf> {
            self.0.resolve_file(target)
        }
        fn symbol_line(&self, path: &Path, symbol: &str) -> Option<u32> {
            self.0.symbol_line(path, symbol)
        }
        fn related(&self, _: &[f32], _: usize) -> Vec<CodeHit> {
            Vec::new()
        }
        fn symbol_in_index(
            &self,
            repo: Option<&str>,
            path: &str,
            symbol: &str,
        ) -> Option<(PathBuf, u32)> {
            let file = "crates/dap/src/manager.rs";
            let here = repo.is_none_or(|r| r == "kludge")
                && kludge_tab_api::code_links::path_matches(path, file);
            match symbol {
                "run_actor" if here => Some((PathBuf::from("/src/kludge").join(file), 40)),
                "" if here && repo.is_some() => Some((PathBuf::from("/src/kludge").join(file), 0)),
                _ => None,
            }
        }
    }

    /// K2: repo-qualified links resolve through the symbol table; a note
    /// title still wins; an unindexed file falls back to the workspace.
    #[test]
    fn repo_qualified_links_resolve_through_the_index() {
        assert_eq!(
            split_repo("kludge:crates/a.rs"),
            (Some("kludge".into()), "crates/a.rs")
        );
        assert_eq!(split_repo("kludge:a.rs"), (Some("kludge".into()), "a.rs"));
        assert_eq!(split_repo("Decision: x"), (None, "Decision: x"));
        assert_eq!(split_repo("a/b:c.rs"), (None, "a/b:c.rs"));
        assert_eq!(split_repo("v1.2:x.rs"), (None, "v1.2:x.rs"));
        let p = parse_link("kludge:crates/dap/src/manager.rs#run_actor|the loop");
        assert_eq!(p.repo.as_deref(), Some("kludge"));
        assert_eq!(p.path, "crates/dap/src/manager.rs");
        assert_eq!(p.target, "kludge:crates/dap/src/manager.rs");
        let code = FakeIndexed(fake());
        let code: Option<&dyn CodeLookup> = Some(&code);
        let notes = vec![("n1".to_string(), "kludge:notes.md".to_string())];
        let at = |line| Resolved::Code {
            path: PathBuf::from("/src/kludge/crates/dap/src/manager.rs"),
            line,
        };
        assert_eq!(
            resolve("kludge:crates/dap/src/manager.rs#run_actor", &notes, code),
            at(Some(40))
        );
        // Without the repo, by a path suffix.
        assert_eq!(resolve("manager.rs#run_actor", &notes, code), at(Some(40)));
        // The file itself in the named repo.
        assert_eq!(
            resolve("kludge:crates/dap/src/manager.rs", &notes, code),
            at(None)
        );
        // Another repo: not in the index, not in the workspace.
        assert!(matches!(
            resolve("web:crates/dap/src/manager.rs#run_actor", &notes, code),
            Resolved::Unresolved(_)
        ));
        // The workspace fallback for an unindexed file.
        assert_eq!(
            resolve("lib.rs#render_list", &notes, code),
            Resolved::Code {
                path: PathBuf::from("/ws/src/lib.rs"),
                line: Some(4)
            }
        );
        // A note titled like a repo link is a note link.
        assert_eq!(
            resolve("kludge:notes.md", &notes, code),
            Resolved::Note {
                id: "n1".into(),
                heading: None
            }
        );
        let titles: std::collections::HashSet<String> = ["kludge:notes.md".to_string()].into();
        assert_eq!(code_link("kludge:notes.md", &titles), None);
        assert_eq!(
            code_link("kludge:src/a.rs#f|x", &titles),
            Some(("kludge".into(), "src/a.rs".into(), "f".into()))
        );
        assert_eq!(code_link("Alpha", &titles), None);
    }

    #[test]
    fn symbols_complete_after_the_hash() {
        let syms = vec![
            "UserRepo".to_string(),
            "UserRepo.find".to_string(),
            "load_user".to_string(),
        ];
        assert_eq!(
            complete_symbols("app/users.py", "fi", &syms, 10),
            vec!["app/users.py#UserRepo.find"]
        );
        assert_eq!(
            complete_symbols("k:a.py", "user", &syms, 10),
            vec![
                "k:a.py#UserRepo",
                "k:a.py#UserRepo.find",
                "k:a.py#load_user"
            ]
        );
    }

    /// `WorkspaceCode` over a real index: the symbol table, a file's
    /// symbols, the `uses` edges.
    #[test]
    fn workspace_code_reads_a_real_index() {
        let base = std::env::temp_dir().join(format!("kludge-notes-kg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("myrepo");
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(
            root.join("app/users.py"),
            "def load_user(id):\n    return id\n\n\nclass UserRepo:\n    def find(self, id):\n        return load_user(id)\n",
        )
        .unwrap();
        let db = Arc::new(kludge_storage::SqliteStore::open(base.join("kludge.db")).unwrap());
        let index = Arc::new(Index::new(
            db.clone(),
            db.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            kludge_config::CoderIndexConfig::default(),
        ));
        index.index_repo(&root).unwrap();
        let code = WorkspaceCode::new(root.clone(), db.clone()).with_index(Some(index));
        let canon = kludge_agents::index::canonical_root(&root);
        let (path, line) = code
            .symbol_in_index(Some("myrepo"), "app/users.py", "UserRepo.find")
            .expect("in the index");
        assert_eq!(path, canon.join("app/users.py"));
        assert_eq!(line, 6);
        assert_eq!(
            code.symbol_in_index(None, "users.py", "load_user")
                .map(|x| x.1),
            Some(1)
        );
        assert_eq!(
            code.symbol_in_index(Some("other"), "app/users.py", "load_user"),
            None
        );
        assert!(
            code.file_symbols(Some("myrepo"), "app/users.py")
                .contains(&"UserRepo.find".to_string())
        );
        let find = code
            .code_node(Some("myrepo"), "app/users.py", "UserRepo.find")
            .unwrap();
        assert_eq!(find.label(), "myrepo:app/users.py#UserRepo.find");
        let (uses, used_by) = code.uses(&find, 10);
        assert_eq!(
            uses.iter().map(|n| n.symbol.as_str()).collect::<Vec<_>>(),
            vec!["load_user"]
        );
        assert_eq!(uses[0].line, 1);
        assert!(used_by.is_empty());
        let load = code.code_node(None, "app/users.py", "load_user").unwrap();
        let (_, used_by) = code.uses(&load, 10);
        assert_eq!(used_by[0].symbol, "UserRepo.find");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn symbols_prefer_declarations() {
        let t = "call(foo);\nfn foo() {}\n";
        assert_eq!(find_symbol(t, "foo"), Some(2));
        assert_eq!(find_symbol("x foo y", "foo"), Some(1));
        assert_eq!(find_symbol("bar", "foo"), None);
    }
}
