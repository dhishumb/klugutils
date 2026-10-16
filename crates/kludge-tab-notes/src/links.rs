//! `[[links]]`: the forms, resolving them, the one under the cursor, and
//! the `[[` autocomplete.
//!
//! Forms: `[[Title]]`, `[[Title#Heading]]`, `[[Title|alias]]` (and
//! `[[Title#Heading|alias]]`) reach a note; `[[path/to/file.rs]]` and
//! `[[file.rs#symbol]]` reach code - a note title wins when one matches,
//! otherwise a target that looks like a file name is a code link,
//! resolved through the [`CodeLookup`] (the indexed / workspace files,
//! then the symbol's declaration line).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kludge_storage::VectorStore;

/// The parts of one `[[...]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkParts {
    /// The note title or file path (trimmed).
    pub target: String,
    /// After `#`: a heading (note) or a symbol (code).
    pub anchor: Option<String>,
    /// After `|`: the text shown instead.
    pub alias: Option<String>,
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
    LinkParts {
        target: target.trim().to_string(),
        anchor,
        alias,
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
    if looks_like_file(&parts.target) {
        let Some(code) = code else {
            return Resolved::Unresolved(format!("no workspace to find {}", parts.target));
        };
        let Some(path) = code.resolve_file(&parts.target) else {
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
}

/// The default [`CodeLookup`]: files under the session's workspace root
/// (walked once, on a thread, on first use), symbols found by reading the
/// file, Related from the coder index's chunk table.
pub struct WorkspaceCode {
    root: PathBuf,
    vec: Arc<dyn VectorStore>,
    files: Arc<Mutex<Option<Vec<String>>>>,
    walking: Mutex<bool>,
}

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
        }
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

    #[test]
    fn symbols_prefer_declarations() {
        let t = "call(foo);\nfn foo() {}\n";
        assert_eq!(find_symbol(t, "foo"), Some(2));
        assert_eq!(find_symbol("x foo y", "foo"), Some(1));
        assert_eq!(find_symbol("bar", "foo"), None);
    }
}
