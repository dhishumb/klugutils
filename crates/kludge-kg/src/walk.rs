//! Search exclusions shared by every workspace walker: the search
//! modal's Files walk and in-process grep (`kludge-core`), `rg`'s
//! arguments, and the coder index's `!index` walk.
//!
//! Two sources, both gitignore syntax: `[search] exclude` from the
//! config (patterns relative to the root being walked) and the
//! per-repo [`SEARCH_IGNORE_FILE`]. They compile into one
//! [`ignore::gitignore::Gitignore`] rooted at the walk root, so
//! `target/` means "a directory named target anywhere", `/build` means
//! "the root's build", and `!keep.lock` re-includes — exactly as in a
//! `.gitignore`.

use std::path::{Path, PathBuf};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// Per-repo exclusions file, relative to the root being searched.
pub const SEARCH_IGNORE_FILE: &str = ".kludge/search-ignore";

/// The compiled exclusions for one root.
#[derive(Clone, Debug)]
pub struct Excludes {
    root: PathBuf,
    matcher: Option<Gitignore>,
    /// The per-repo file, when it exists (for `rg --ignore-file`).
    ignore_file: Option<PathBuf>,
}

impl Excludes {
    /// No exclusions at all.
    pub fn none(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            matcher: None,
            ignore_file: None,
        }
    }

    /// Compile `patterns` (`[search] exclude`) plus `root`'s
    /// [`SEARCH_IGNORE_FILE`], if present. Reads one small file — call
    /// it on a worker. A bad pattern is skipped, not fatal.
    pub fn load(root: &Path, patterns: &[String]) -> Self {
        let mut b = GitignoreBuilder::new(root);
        let mut any = false;
        for p in patterns {
            let p = p.trim();
            if p.is_empty() || p.starts_with('#') {
                continue;
            }
            if b.add_line(None, p).is_ok() {
                any = true;
            }
        }
        let file = root.join(SEARCH_IGNORE_FILE);
        let ignore_file = file.is_file().then_some(file);
        if let Some(f) = &ignore_file
            && b.add(f).is_none()
        {
            any = true;
        }
        let matcher = if any { b.build().ok() } else { None };
        Self {
            root: root.to_path_buf(),
            matcher,
            ignore_file,
        }
    }

    /// Whether nothing is excluded.
    pub fn is_empty(&self) -> bool {
        self.matcher.as_ref().is_none_or(|m| m.is_empty())
    }

    /// The per-repo ignore file, when it exists.
    pub fn ignore_file(&self) -> Option<&Path> {
        self.ignore_file.as_deref()
    }

    /// Whether `path` (absolute under the root, or root-relative) is
    /// excluded — itself or any parent directory. Paths outside the root
    /// are never excluded.
    pub fn is_excluded(&self, path: &Path, is_dir: bool) -> bool {
        let Some(m) = &self.matcher else { return false };
        let rel = if path.is_absolute() {
            match path.strip_prefix(&self.root) {
                Ok(r) => r,
                Err(_) => return false,
            }
        } else {
            path
        };
        if rel.as_os_str().is_empty() {
            return false;
        }
        m.matched_path_or_any_parents(rel, is_dir).is_ignore()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-walk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn config_patterns_and_the_repo_file_both_apply() {
        let root = tmp("both");
        std::fs::create_dir_all(root.join(".kludge")).unwrap();
        std::fs::write(root.join(SEARCH_IGNORE_FILE), "# comment\ngenerated/\n").unwrap();
        let ex = Excludes::load(
            &root,
            &["target/".into(), "*.lock".into(), "node_modules/".into()],
        );
        assert!(!ex.is_empty());
        assert!(ex.ignore_file().is_some());
        assert!(ex.is_excluded(&root.join("target"), true));
        assert!(ex.is_excluded(&root.join("target/debug/x.o"), false));
        assert!(ex.is_excluded(Path::new("a/node_modules/p/i.js"), false));
        assert!(ex.is_excluded(&root.join("Cargo.lock"), false));
        assert!(ex.is_excluded(&root.join("generated/a.rs"), false));
        assert!(!ex.is_excluded(&root.join("src/main.rs"), false));
        // `target/` is directory-only, like gitignore.
        assert!(!ex.is_excluded(&root.join("target"), false));
        // Outside the root: never.
        assert!(!ex.is_excluded(Path::new("/elsewhere/target/x"), false));
        assert!(Excludes::load(&root.join("nope"), &[]).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
