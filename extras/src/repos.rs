//! Local clones: a scan of `repos.roots` for `.git` directories whose `origin` remote names
//! a repository, read from `.git/config` without running git.

use crate::github::parse_remote;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How deep below a root a clone may sit (`~/source/rust/ermine` is depth 2).
const MAX_DEPTH: usize = 4;
/// Directories visited per scan at most, so a root like `~` stays bounded.
const MAX_DIRS: usize = 20_000;
const SKIP: &[&str] = &[
    "node_modules",
    "target",
    "vendor",
    "build",
    "dist",
    "Library",
];

/// `(host, owner, repo)` lowercase, the key clones are found by.
pub type Key = (String, String, String);

pub fn key(host: &str, owner: &str, repo: &str) -> Key {
    (
        host.to_ascii_lowercase(),
        owner.to_ascii_lowercase(),
        repo.to_ascii_lowercase(),
    )
}

/// The `url` of `[remote "origin"]` in a git config file.
pub fn origin_url(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let section: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            in_origin = section == "[remote\"origin\"]";
            continue;
        }
        if in_origin
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "url"
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// Every clone under `roots` by the repository its origin names. The first one found wins
/// (roots in order, then directory order).
pub fn scan(roots: &[PathBuf]) -> HashMap<Key, PathBuf> {
    let mut found = HashMap::new();
    let mut visited = 0;
    for root in roots {
        let mut stack = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            visited += 1;
            if visited > MAX_DIRS {
                return found;
            }
            let git = dir.join(".git");
            if git.is_dir() {
                if let Some((h, o, r)) = std::fs::read_to_string(git.join("config"))
                    .ok()
                    .as_deref()
                    .and_then(origin_url)
                    .and_then(|u| parse_remote(&u))
                {
                    found.entry(key(&h, &o, &r)).or_insert(dir);
                }
                continue;
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| {
                    let name = e.file_name();
                    let name = name.to_string_lossy();
                    !name.starts_with('.') && !SKIP.contains(&name.as_ref())
                })
                .map(|e| e.path())
                .collect();
            // Popped from the end: reverse so directories are visited in name order.
            subdirs.sort();
            subdirs.reverse();
            stack.extend(subdirs.into_iter().map(|d| (d, depth + 1)));
        }
    }
    found
}

/// Whether `dir` is a clone of `key` (for a directory that exists before cloning into it).
pub fn is_clone_of(dir: &Path, want: &Key) -> bool {
    std::fs::read_to_string(dir.join(".git").join("config"))
        .ok()
        .as_deref()
        .and_then(origin_url)
        .and_then(|u| parse_remote(&u))
        .is_some_and(|(h, o, r)| key(&h, &o, &r) == *want)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_from_config() {
        let cfg = r#"[core]
	repositoryformatversion = 0
[remote "upstream"]
	url = git@github.com:up/r.git
[remote "origin"]
	url = git@github.com:o/r.git
	fetch = +refs/heads/*:refs/remotes/origin/*
[branch "main"]
	remote = origin
"#;
        assert_eq!(origin_url(cfg).as_deref(), Some("git@github.com:o/r.git"));
        assert_eq!(origin_url("[remote \"upstream\"]\nurl = x\n"), None);
        assert_eq!(origin_url(""), None);
    }

    #[test]
    fn scan_finds_clones() {
        let base = std::env::temp_dir().join(format!("ermine-extras-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let write = |rel: &str, remote: &str| {
            let git = base.join(rel).join(".git");
            std::fs::create_dir_all(&git).unwrap();
            std::fs::write(
                git.join("config"),
                format!("[remote \"origin\"]\n\turl = {remote}\n"),
            )
            .unwrap();
        };
        write("rust/ermine", "git@github.com:Dhishumb/Ermine.git");
        write("go/svc", "https://git.corp.example/team/svc");
        write("a/b/c/d/too-deep", "git@github.com:o/deep.git");
        write("node_modules/x", "git@github.com:o/x.git");
        write(".hidden/y", "git@github.com:o/y.git");
        // A clone inside a clone is not looked for.
        write("rust/ermine/inner", "git@github.com:o/inner.git");
        let found = scan(std::slice::from_ref(&base));
        assert_eq!(
            found.get(&key("github.com", "dhishumb", "ermine")),
            Some(&base.join("rust/ermine"))
        );
        assert_eq!(
            found.get(&key("git.corp.example", "team", "svc")),
            Some(&base.join("go/svc"))
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(is_clone_of(
            &base.join("go/svc"),
            &key("git.corp.example", "team", "svc")
        ));
        assert!(!is_clone_of(
            &base.join("go/svc"),
            &key("github.com", "team", "svc")
        ));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
