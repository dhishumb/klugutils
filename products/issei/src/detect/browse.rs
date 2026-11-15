//! The directory browser behind `a` in the TUI: what sits in a
//! directory, what each entry looks like to issei, and a bounded walk
//! that lists every repo under a tree. Pure filesystem, no store.

use std::path::{Path, PathBuf};

use super::SKIP_DIRS;

/// What a quick look at a directory says about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub git: bool,
    pub node: bool,
    pub python: bool,
    pub rust: bool,
    pub locust: bool,
}

impl Tags {
    /// `.git` or any manifest issei understands.
    pub fn looks_like_repo(self) -> bool {
        self.git || self.has_manifest()
    }

    pub fn has_manifest(self) -> bool {
        self.node || self.python || self.rust || self.locust
    }

    /// Short labels in a fixed order, e.g. `git node`.
    pub fn labels(self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.git {
            v.push("git");
        }
        if self.node {
            v.push("node");
        }
        if self.python {
            v.push("py");
        }
        if self.rust {
            v.push("rust");
        }
        if self.locust {
            v.push("locust");
        }
        v
    }
}

/// Five stats, no reads.
pub fn probe(dir: &Path) -> Tags {
    Tags {
        git: dir.join(".git").exists(),
        node: dir.join("package.json").is_file(),
        python: dir.join("pyproject.toml").is_file(),
        rust: dir.join("Cargo.toml").is_file(),
        locust: dir.join("locustfile.py").is_file(),
    }
}

/// One subdirectory as the browser shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub tags: Tags,
    /// `false` only for the files `list_files` adds.
    pub is_dir: bool,
}

/// The subdirectories of `dir`, sorted case-insensitively. Hidden ones
/// and build output (`SKIP_DIRS`) are left out unless `show_hidden`.
pub fn list_dir(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !show_hidden && (name.starts_with('.') || SKIP_DIRS.contains(&name.as_str())) {
            continue;
        }
        let tags = probe(&path);
        out.push(Entry {
            name,
            path,
            tags,
            is_dir: true,
        });
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    Ok(out)
}

/// `list_dir` plus the plain files of `dir` (for picking a file to
/// import): directories first, then files, each sorted. Hidden files
/// are included when `show_hidden`; `.env*` files always are, since
/// they are what this is for.
pub fn list_files(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = list_dir(dir, show_hidden)?;
    let mut files = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let path = e.path();
        if !path.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') && !name.starts_with(".env") {
            continue;
        }
        files.push(Entry {
            name,
            path,
            tags: Tags::default(),
            is_dir: false,
        });
    }
    files.sort_by_key(|e| e.name.to_lowercase());
    out.extend(files);
    Ok(out)
}

/// How deep `find_repos` looks below its root.
pub const SCAN_DEPTH: usize = 4;
/// `find_repos` stops after this many hits.
pub const SCAN_CAP: usize = 500;

/// Every repo under `root`: a directory with `.git` or a manifest. The
/// walk does not descend into a hit (a git monorepo is one project),
/// into hidden directories, or into `SKIP_DIRS`. `root` itself is never
/// a hit. Sorted by path.
pub fn find_repos(root: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<Entry>) {
    if depth >= SCAN_DEPTH || out.len() >= SCAN_CAP {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            (path.is_dir() && !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()))
                .then_some((name, path))
        })
        .collect();
    subdirs.sort_by_key(|(n, _)| n.to_lowercase());
    for (_, path) in subdirs {
        if out.len() >= SCAN_CAP {
            return;
        }
        let tags = probe(&path);
        if tags.looks_like_repo() {
            let name = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            out.push(Entry {
                name,
                path,
                tags,
                is_dir: true,
            });
        } else {
            walk(root, &path, depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn list_dir_tags_fixtures_and_hides_dot_dirs() {
        let entries = list_dir(&fixtures(), false).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"node-single"), "{names:?}");
        assert!(names.contains(&"rust-ws"), "{names:?}");
        let node = entries.iter().find(|e| e.name == "node-single").unwrap();
        assert!(node.tags.node && !node.tags.rust, "{:?}", node.tags);
        assert_eq!(node.tags.labels(), vec!["node"]);
        let rust = entries.iter().find(|e| e.name == "rust-ws").unwrap();
        assert!(rust.tags.rust, "{:?}", rust.tags);
        let locust = entries.iter().find(|e| e.name == "locust").unwrap();
        assert!(locust.tags.locust, "{:?}", locust.tags);

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".hidden")).unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules")).unwrap();
        std::fs::create_dir_all(dir.path().join("B")).unwrap();
        std::fs::create_dir_all(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("file.txt"), "x").unwrap();
        let shown: Vec<String> = list_dir(dir.path(), false)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(shown, vec!["a", "B"]);
        let all: Vec<String> = list_dir(dir.path(), true)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(all, vec![".hidden", "a", "B", "node_modules"]);
    }

    #[test]
    fn find_repos_lists_repos_and_stops_at_repo_roots() {
        let hits = find_repos(&fixtures());
        let names: Vec<&str> = hits.iter().map(|e| e.name.as_str()).collect();
        // mixed-mono has neither .git nor a root manifest: its apps are
        // listed one by one.
        assert!(names.contains(&"mixed-mono/backend"), "{names:?}");
        assert!(!names.contains(&"mixed-mono"), "{names:?}");
        assert!(names.contains(&"py-django"), "{names:?}");
        assert!(names.contains(&"node-pnpm-mono"), "{names:?}");

        // A tree with a repo two levels down, a git monorepo (one hit,
        // not its members) and build output in between.
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("org/team/svc");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("package.json"), "{}").unwrap();
        let mono = dir.path().join("org/mono");
        std::fs::create_dir_all(mono.join(".git")).unwrap();
        std::fs::create_dir_all(mono.join("backend")).unwrap();
        std::fs::write(mono.join("backend/pyproject.toml"), "").unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        std::fs::write(dir.path().join("node_modules/pkg/package.json"), "{}").unwrap();
        let hits = find_repos(dir.path());
        let names: Vec<&str> = hits.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["org/mono", "org/team/svc"], "{hits:?}");
        assert!(hits[0].tags.git && !hits[0].tags.python);
        assert!(hits[1].tags.node);
    }
}
