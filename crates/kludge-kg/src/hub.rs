//! The repo hub (K2, `docs/plans/kg-slice-2.md` section 3): one
//! [`RepoHub`] per indexed root in `kg/repos`, written at the end of a
//! root's run (the manifests, languages, layout and entry points the run
//! already saw) and read by the Notes tab's generated `repo: <name>`
//! note, `kludge kg hub` and the dependency edges. This file holds the
//! shape, the readers, the entry-point table and the writer
//! ([`Index::write_hub`], called at the end of `index_repo`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::index::Index;
use crate::manifests;

/// The KV table of hubs: canonical root -> [`RepoHub`] JSON.
pub const REPOS_TABLE: &str = "kg/repos";

/// A direct dependency a manifest declares.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dep {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    /// `runtime` or `dev`.
    #[serde(default)]
    pub kind: String,
    /// The manifest the dependency came from, repo-relative.
    #[serde(default)]
    pub manifest: String,
}

/// One indexed repo, as its hub note and `kludge kg hub` show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoHub {
    /// The root's last path segment.
    pub name: String,
    /// The canonical root.
    pub root: String,
    /// The manifest's own package name, when one names it.
    #[serde(default)]
    pub package: Option<String>,
    /// `(lang, files, lines)`, most lines first.
    #[serde(default)]
    pub languages: Vec<(String, usize, usize)>,
    /// The top-level entries with their file counts (<= 30 lines).
    #[serde(default)]
    pub layout: Vec<String>,
    /// `(repo-relative path, label)`.
    #[serde(default)]
    pub entry_points: Vec<(String, String)>,
    #[serde(default)]
    pub deps: Vec<Dep>,
    #[serde(default)]
    pub symbols: usize,
    #[serde(default)]
    pub chunks: usize,
    /// Unix seconds of the run that last changed this hub (a run that
    /// changes nothing in it leaves the row, and this, as they were).
    #[serde(default)]
    pub indexed_at: i64,
}

impl Index {
    /// The hub of `root` (canonical), when a run has written one.
    pub fn hub(&self, root: &Path) -> Option<RepoHub> {
        let key = crate::index::canonical_root(root).display().to_string();
        let b = self.kv.get(REPOS_TABLE, key.as_bytes()).ok().flatten()?;
        serde_json::from_slice(&b).ok()
    }

    /// Every hub, in root order.
    pub fn hubs(&self) -> Vec<RepoHub> {
        self.kv
            .iter_prefix(REPOS_TABLE, b"")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice(&v).ok())
            .collect()
    }
}

/// Most entry points one hub lists, and one file gives.
const MAX_ENTRIES: usize = 50;
const MAX_FILE_ENTRIES: usize = 4;
/// Longest entry-point label.
const MAX_LABEL: usize = 80;
/// Layout lines, the last one a `... N more` when cut.
const MAX_LAYOUT: usize = 30;
/// Manifests one run reads, at most (a monorepo's, two levels down).
const MAX_MANIFESTS: usize = 100;

/// What a run remembers of a file for its hub, so an unchanged file is
/// not read again: its line count, its symbols and its entry points.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileHub {
    pub lines: u32,
    pub symbols: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<String>,
}

impl FileHub {
    /// The hub facts of `path` with `text` (`symbols` of them scanned).
    pub(crate) fn of(path: &str, text: &str, symbols: usize) -> Self {
        Self {
            lines: text.lines().count() as u32,
            symbols: symbols as u32,
            entries: entry_points(path, text),
        }
    }
}

/// `(language, needle, pattern)`: a line holding the needle and
/// matching the pattern is an entry point (the needle keeps the regex
/// off almost every line).
fn entry_table() -> &'static [(&'static str, &'static str, Regex)] {
    static T: OnceLock<Vec<(&'static str, &'static str, Regex)>> = OnceLock::new();
    T.get_or_init(|| {
        let r = |s: &str| Regex::new(s).expect("entry pattern");
        vec![
            (
                "py",
                "__main__",
                r(r#"^if\s+__name__\s*==\s*['"]__main__['"]"#),
            ),
            ("py", "FastAPI(", r(r"^\s*\w+\s*=\s*FastAPI\(")),
            ("py", "Flask(", r(r"^\s*\w+\s*=\s*Flask\(")),
            ("py", "main", r(r"^(async\s+)?def\s+main\s*\(")),
            ("js", "express(", r(r"\bexpress\(\s*\)")),
            ("js", "createServer(", r(r"\bcreateServer\(")),
            ("rs", "main", r(r"^(pub\s+)?(async\s+)?fn\s+main\s*\(")),
            ("go", "main", r(r"^func\s+main\s*\(")),
            ("docker", "CMD", r(r"^\s*CMD\b")),
            ("docker", "ENTRYPOINT", r(r"^\s*ENTRYPOINT\b")),
        ]
    })
}

/// The entry-point table's language of `path`.
fn entry_lang(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name == "Dockerfile" || name.starts_with("Dockerfile.") || name.ends_with(".Dockerfile") {
        return Some("docker");
    }
    if name == "Jenkinsfile" || name.starts_with("Jenkinsfile.") {
        return Some("jenkins");
    }
    let ext = name.rsplit_once('.')?.1;
    Some(match ext {
        "py" => "py",
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => "js",
        "rs" => "rs",
        "go" => "go",
        _ => return None,
    })
}

/// A label: the line, whitespace collapsed, at most [`MAX_LABEL`]
/// characters.
fn label(line: &str) -> String {
    let t = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= MAX_LABEL {
        return t;
    }
    let mut s: String = t.chars().take(MAX_LABEL - 3).collect();
    s.push_str("...");
    s
}

/// The entry points of one file: the lines the table matches (a
/// `Jenkinsfile` is one by its name), at most a few per file.
pub fn entry_points(path: &str, text: &str) -> Vec<String> {
    let Some(lang) = entry_lang(path) else {
        return Vec::new();
    };
    if lang == "jenkins" {
        return vec!["Jenkinsfile pipeline".to_string()];
    }
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if entry_table()
            .iter()
            .any(|(l, needle, re)| *l == lang && line.contains(needle) && re.is_match(line))
        {
            let l = label(line);
            if !out.contains(&l) {
                out.push(l);
            }
            if out.len() >= MAX_FILE_ENTRIES {
                break;
            }
        }
    }
    out
}

/// The language a hub counts `path` under: the scanner's languages and
/// the common text formats; `None` for the rest.
pub fn lang_label(path: &str) -> Option<&'static str> {
    if let Some(l) = crate::symbols::lang_of(Path::new(path)) {
        use crate::symbols::Lang;
        return Some(match l {
            Lang::Python => "python",
            Lang::TypeScript => {
                if path.ends_with(".ts") || path.ends_with(".tsx") {
                    "typescript"
                } else {
                    "javascript"
                }
            }
            Lang::Rust => "rust",
            Lang::Go => "go",
            Lang::Groovy => "groovy",
            Lang::Shell => "shell",
            Lang::Sql => "sql",
        });
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if name == "Dockerfile" || name.starts_with("Dockerfile.") {
        return Some("docker");
    }
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "md" | "markdown" => "markdown",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "json" => "json",
        "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" => "cpp",
        "rb" => "ruby",
        "swift" => "swift",
        "cs" => "csharp",
        "php" => "php",
        "lua" => "lua",
        "tf" => "terraform",
        _ => return None,
    })
}

/// The top-level entries of `files` (repo-relative, sorted): each
/// directory with its file count, then the files; at most
/// [`MAX_LAYOUT`] lines. Hidden entries (`.git/`, `.venv/`,
/// `.gitignore`) are left out: the walk reaches them, a reader does
/// not want them.
pub fn layout(files: &[String]) -> Vec<String> {
    let mut dirs: BTreeMap<&str, usize> = BTreeMap::new();
    let mut top: Vec<&str> = Vec::new();
    for f in files {
        if f.starts_with('.') {
            continue;
        }
        match f.split_once('/') {
            Some((d, _)) => *dirs.entry(d).or_default() += 1,
            None => top.push(f),
        }
    }
    let mut out: Vec<String> = dirs
        .iter()
        .map(|(d, n)| format!("{d}/  ({n} file{})", if *n == 1 { "" } else { "s" }))
        .collect();
    out.extend(top.iter().map(|f| f.to_string()));
    if out.len() > MAX_LAYOUT {
        let more = out.len() - (MAX_LAYOUT - 1);
        out.truncate(MAX_LAYOUT - 1);
        out.push(format!("... {more} more"));
    }
    out
}

/// Whether `rel` is a manifest a run reads: the root's, or one at most
/// two directories down.
fn manifest_candidate(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    manifests::is_manifest(name) && rel.matches('/').count() <= 2
}

impl Index {
    /// Build and store `root`'s hub from what the run saw: `files` (each
    /// indexed file's path, chunk count and [`FileHub`]), `walked` (every
    /// file the walk found, sorted) and the manifests read now; then its
    /// `dep` / `depends` edges. Returns the hub.
    pub(crate) fn write_hub(
        &self,
        root: &Path,
        files: &[(&str, usize, &FileHub)],
        walked: &[String],
        now: i64,
    ) -> Result<RepoHub, String> {
        let repo = root.display().to_string();
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| repo.clone());
        let mut langs: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let mut entries: Vec<(String, String)> = Vec::new();
        let (mut symbols, mut chunks) = (0usize, 0usize);
        for (path, n_chunks, h) in files {
            chunks += n_chunks;
            symbols += h.symbols as usize;
            if let Some(l) = lang_label(path) {
                let e = langs.entry(l).or_default();
                e.0 += 1;
                e.1 += h.lines as usize;
            }
            for e in &h.entries {
                entries.push((path.to_string(), e.clone()));
            }
        }
        let mut languages: Vec<(String, usize, usize)> = langs
            .into_iter()
            .map(|(l, (f, n))| (l.to_string(), f, n))
            .collect();
        languages.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

        let mut package = None;
        let mut deps = Vec::new();
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        // Root manifests first (by depth), so the root's package wins.
        let mut cands: Vec<&String> = walked.iter().filter(|r| manifest_candidate(r)).collect();
        cands.sort_by_key(|r| (r.matches('/').count(), r.as_str()));
        cands.truncate(MAX_MANIFESTS);
        for rel in cands {
            let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
                continue;
            };
            let Some(m) = manifests::parse(rel, &text) else {
                continue;
            };
            if package.is_none() && !rel.contains('/') {
                package = m.package.clone();
            }
            for d in m.deps {
                if seen.insert((d.name.clone(), d.kind.clone(), d.manifest.clone())) {
                    deps.push(d);
                }
            }
            entries.extend(m.entries);
        }
        entries.sort();
        entries.dedup();
        entries.truncate(MAX_ENTRIES);

        let hub = RepoHub {
            name,
            root: repo.clone(),
            package,
            languages,
            layout: layout(walked),
            entry_points: entries,
            deps,
            symbols,
            chunks,
            indexed_at: now,
        };
        // Nothing moved: the stored hub (its `indexed_at`) and its edges
        // stand, so a hub note keyed on `indexed_at` is not rebuilt for
        // every save the chat's watcher re-indexes.
        if let Some(old) = self
            .kv
            .get(REPOS_TABLE, repo.as_bytes())
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<RepoHub>(&b).ok())
            && (RepoHub {
                indexed_at: old.indexed_at,
                ..hub.clone()
            }) == old
        {
            return Ok(old);
        }
        let v = serde_json::to_vec(&hub).map_err(|e| e.to_string())?;
        self.kv.put(REPOS_TABLE, repo.as_bytes(), &v)?;
        self.write_repo_edges(&hub)?;
        Ok(hub)
    }

    /// The files whose change means the checked-out branch moved:
    /// `.git/HEAD`, the ref file `HEAD` names, `.git/packed-refs` - the
    /// ones that exist (a worktree's `.git` file is followed).
    pub fn watch_targets(&self, root: &Path) -> Vec<PathBuf> {
        watch_targets(root)
    }
}

/// [`Index::watch_targets`], without an index.
pub fn watch_targets(root: &Path) -> Vec<PathBuf> {
    let Some((git, common)) = git_dirs(root) else {
        return Vec::new();
    };
    let head = git.join("HEAD");
    let mut out = Vec::new();
    if head.is_file() {
        let named = std::fs::read_to_string(&head)
            .ok()
            .and_then(|t| t.trim().strip_prefix("ref:").map(|r| r.trim().to_string()));
        out.push(head);
        if let Some(r) = named {
            if git.join(&r).is_file() {
                out.push(git.join(&r));
            } else if common.join(&r).is_file() {
                out.push(common.join(&r));
            }
        }
    }
    let packed = common.join("packed-refs");
    if packed.is_file() {
        out.push(packed);
    }
    out
}

/// The commit `root`'s work tree has checked out, read from the git
/// files (`HEAD`, the ref it names, `packed-refs`; a worktree's `.git`
/// file followed) - no process spawned. `None` for a root that is no
/// git work tree, or a branch with no commit yet.
pub fn git_head(root: &Path) -> Option<String> {
    let (git, common) = git_dirs(root)?;
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(r) = head.strip_prefix("ref:").map(str::trim) else {
        return is_sha(head).then(|| head.to_string());
    };
    for dir in [&git, &common] {
        if let Ok(t) = std::fs::read_to_string(dir.join(r)) {
            let t = t.trim();
            return is_sha(t).then(|| t.to_string());
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        let (sha, name) = l.split_once(' ')?;
        (name.trim() == r && is_sha(sha)).then(|| sha.to_string())
    })
}

fn is_sha(s: &str) -> bool {
    s.len() >= 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `root`'s git directory and its common one (a worktree's branch refs
/// live in the main repo's, its `commondir`); `None` without a `.git`.
fn git_dirs(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let dot = root.join(".git");
    let git = if dot.is_file() {
        let dir = std::fs::read_to_string(&dot).ok().and_then(|t| {
            t.trim()
                .strip_prefix("gitdir:")
                .map(|d| d.trim().to_string())
        })?;
        let p = PathBuf::from(dir);
        if p.is_absolute() { p } else { root.join(p) }
    } else if dot.is_dir() {
        dot
    } else {
        return None;
    };
    let common = std::fs::read_to_string(git.join("commondir"))
        .ok()
        .map(|c| git.join(c.trim()))
        .unwrap_or_else(|| git.clone());
    Some((git, common))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_points_per_language() {
        let py = "import uvicorn\nfrom fastapi import FastAPI\n\napp = FastAPI(title='x')\n\n\ndef main():\n    pass\n\n\nif __name__ == \"__main__\":\n    main()\n";
        assert_eq!(
            entry_points("api/app.py", py),
            [
                "app = FastAPI(title='x')",
                "def main():",
                "if __name__ == \"__main__\":"
            ]
        );
        assert_eq!(
            entry_points(
                "srv.ts",
                "const app = express();\nhttp.createServer(app);\n"
            ),
            ["const app = express();", "http.createServer(app);"]
        );
        assert_eq!(
            entry_points(
                "src/main.rs",
                "#[tokio::main]\nasync fn main() {\n}\nfn main_loop() {}\n"
            ),
            ["async fn main() {"]
        );
        assert_eq!(
            entry_points("cmd/x/main.go", "package main\n\nfunc main() {\n}\n"),
            ["func main() {"]
        );
        assert_eq!(
            entry_points("ci/Jenkinsfile", "pipeline {}\n"),
            ["Jenkinsfile pipeline"]
        );
        assert_eq!(
            entry_points(
                "Dockerfile",
                "FROM python:3\nCMD [\"uvicorn\", \"app:app\"]\n"
            ),
            ["CMD [\"uvicorn\", \"app:app\"]"]
        );
        // A method named main is not an entry point; nor is a README.
        assert!(entry_points("x.py", "class A:\n    def main(self):\n        pass\n").is_empty());
        assert!(entry_points("README.md", "fn main() {}\n").is_empty());
        let long = format!("app = FastAPI({})", "x".repeat(200));
        let l = &entry_points("a.py", &long)[0];
        assert_eq!(l.chars().count(), MAX_LABEL);
        assert!(l.ends_with("..."));
    }

    #[test]
    fn layout_counts_directories_and_caps() {
        let files: Vec<String> = [
            ".git/HEAD",
            ".git/objects/ab",
            ".gitignore",
            "README.md",
            "src/a.rs",
            "src/b/c.rs",
            "tests/t.rs",
        ]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            layout(&files),
            ["src/  (2 files)", "tests/  (1 file)", "README.md"]
        );
        let many: Vec<String> = (0..40).map(|i| format!("d{i:02}/f")).collect();
        let l = layout(&many);
        assert_eq!(l.len(), MAX_LAYOUT);
        assert_eq!(l.last().unwrap(), "... 11 more");
    }

    #[test]
    fn watch_targets_follow_head() {
        let d = crate::index::test_support::tmp("watch");
        assert!(watch_targets(&d).is_empty(), "no .git, nothing to watch");
        std::fs::create_dir_all(d.join(".git/refs/heads")).unwrap();
        std::fs::write(d.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(d.join(".git/refs/heads/main"), "abc\n").unwrap();
        assert_eq!(
            watch_targets(&d),
            [d.join(".git/HEAD"), d.join(".git/refs/heads/main")]
        );
        std::fs::write(d.join(".git/packed-refs"), "x\n").unwrap();
        std::fs::write(d.join(".git/HEAD"), "0123abcd\n").unwrap();
        assert_eq!(
            watch_targets(&d),
            [d.join(".git/HEAD"), d.join(".git/packed-refs")]
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn git_head_reads_the_loose_ref_the_packed_one_or_a_detached_head() {
        let d = crate::index::test_support::tmp("head");
        assert_eq!(git_head(&d), None, "no .git");
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        std::fs::create_dir_all(d.join(".git/refs/heads")).unwrap();
        std::fs::write(d.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_head(&d), None, "a branch with no commit");
        std::fs::write(
            d.join(".git/packed-refs"),
            format!("# pack\n{b} refs/heads/main\n"),
        )
        .unwrap();
        assert_eq!(git_head(&d), Some(b.clone()));
        std::fs::write(d.join(".git/refs/heads/main"), format!("{a}\n")).unwrap();
        assert_eq!(git_head(&d), Some(a.clone()), "the loose ref wins");
        std::fs::write(d.join(".git/HEAD"), format!("{b}\n")).unwrap();
        assert_eq!(git_head(&d), Some(b), "detached");
        let _ = std::fs::remove_dir_all(d);
    }
}
