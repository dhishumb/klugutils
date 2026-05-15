use std::{
    fs,
    path::{Path, PathBuf},
};

/// Decide whether `dir` is a real, usable git repo. Returns true when:
///   * `<dir>/.git` is a directory with a `HEAD` file (normal repos),
///     OR
///   * `<dir>/.git` is a file containing `gitdir: <path>` whose target
///     resolves to a directory with `HEAD` (submodules + linked
///     worktrees), OR
///   * `<dir>` is itself a bare repo (no `.git`, but `HEAD` + `objects`
///     directly under it).
///
/// The plain "`<dir>/.git` exists" check we used previously was loose
/// — a stale or aborted `git init` could leave a directory that
/// fails every `git` invocation, but still passed the test and
/// cluttered the dropdown. `HEAD` is the canonical "this is a real
/// repo" marker (no subprocess required).
fn is_real_repo(dir: &Path) -> bool {
    let g = dir.join(".git");
    if g.is_dir() {
        return g.join("HEAD").is_file();
    }
    if g.is_file() {
        // Submodule / worktree: .git is a gitlink file like
        //   `gitdir: ../.git/modules/foo`
        if let Ok(s) = fs::read_to_string(&g) {
            if let Some(rest) = s.trim().strip_prefix("gitdir:") {
                let target = rest.trim();
                let resolved = if Path::new(target).is_absolute() {
                    PathBuf::from(target)
                } else {
                    dir.join(target)
                };
                return resolved.join("HEAD").is_file();
            }
        }
        return false;
    }
    // Bare repo: HEAD + objects/ sit directly under the directory.
    dir.join("HEAD").is_file() && dir.join("objects").is_dir()
}

/// One git repository discovered under a configured root directory.
#[derive(Clone, Debug)]
pub struct Repo {
    pub path: PathBuf,
    pub name: String,
}

/// Maximum depth to descend under each configured root looking for a
/// `.git`. The root itself is depth 0; immediate children are depth 1.
/// Once a `.git` is found in a directory we stop descending into it
/// (so we don't walk into the repo's own subtree).
const MAX_DEPTH: usize = 4;

/// For each configured path, treat it as either:
///   * a repo itself, if `<path>/.git` exists, or
///   * a container whose subtree (up to `MAX_DEPTH`) is scanned for `.git`.
///
/// Tilde-prefixed paths are expanded against `$HOME`. Symlinks aren't
/// followed beyond the configured root to avoid loops. Result is sorted
/// by display name and deduped by absolute path.
pub fn discover_repos(roots: &[String]) -> Vec<Repo> {
    let mut out: Vec<Repo> = Vec::new();
    for raw in roots {
        let root = expand_tilde(raw);
        if !root.is_dir() {
            continue;
        }
        // Configured path *is* a repo? Include it directly.
        if is_real_repo(&root) {
            push_repo(&mut out, root);
            continue;
        }
        // Otherwise walk down looking for repos.
        walk(&root, 0, &mut out);
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Repo>) {
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        // Skip files, symlinks, and "noise" directories that almost never
        // hold useful repos but blow up depth budgets.
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() {
            continue;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        if let Some(n) = name.as_deref()
            && (n.starts_with('.') || matches!(n, "node_modules" | "target" | "build"))
        {
            continue;
        }
        if is_real_repo(&path) {
            push_repo(out, path);
            continue; // don't descend into the repo's own tree
        }
        walk(&path, depth + 1, out);
    }
}

fn push_repo(out: &mut Vec<Repo>, path: PathBuf) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    out.push(Repo { path, name });
}

fn expand_tilde(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    if s == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    /// A scratch directory that wipes itself on drop. We don't use
    /// `tempfile` to keep the dep graph slim — `std::env::temp_dir()`
    /// + a unique name + `fs::remove_dir_all` is enough.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let p = std::env::temp_dir().join(format!("kludge-repo-test-{label}-{nanos}"));
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_normal_repo(at: &Path) {
        let g = at.join(".git");
        fs::create_dir_all(&g).unwrap();
        fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    fn make_bare_repo(at: &Path) {
        fs::create_dir_all(at).unwrap();
        fs::write(at.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(at.join("objects")).unwrap();
    }

    fn make_gitlink(at: &Path, target: &Path) {
        fs::create_dir_all(at).unwrap();
        let mut f = fs::File::create(at.join(".git")).unwrap();
        write!(f, "gitdir: {}\n", target.display()).unwrap();
        // The target is itself a `.git` dir with HEAD.
        fs::create_dir_all(target).unwrap();
        fs::write(target.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    #[test]
    fn detects_normal_repo() {
        let t = Tmp::new("normal");
        make_normal_repo(t.path());
        assert!(is_real_repo(t.path()));
    }

    #[test]
    fn detects_bare_repo() {
        let t = Tmp::new("bare");
        make_bare_repo(t.path());
        assert!(is_real_repo(t.path()));
    }

    #[test]
    fn detects_gitlink_repo() {
        let t = Tmp::new("gitlink");
        let work = t.path().join("work");
        let gitdir = t.path().join("modules").join("foo");
        make_gitlink(&work, &gitdir);
        assert!(is_real_repo(&work));
    }

    #[test]
    fn rejects_empty_dotgit_dir() {
        // The pre-tightening bug: an empty `.git/` directory passed the
        // old `exists()` check but isn't a real repo.
        let t = Tmp::new("empty-dotgit");
        fs::create_dir_all(t.path().join(".git")).unwrap();
        assert!(!is_real_repo(t.path()));
    }

    #[test]
    fn rejects_plain_folder() {
        let t = Tmp::new("plain");
        assert!(!is_real_repo(t.path()));
    }

    #[test]
    fn rejects_dotgit_file_with_bogus_gitlink() {
        let t = Tmp::new("bogus-gitlink");
        fs::create_dir_all(t.path()).unwrap();
        fs::write(t.path().join(".git"), "gitdir: /no/such/path\n").unwrap();
        assert!(!is_real_repo(t.path()));
    }

    /// One-off, machine-specific diagnostic. Run with
    ///   `cargo test -p kludge-tab-git --lib live_user_source -- \
    ///        --ignored --nocapture`
    /// to print whatever `discover_repos(&["~/source"])` actually
    /// returns on this machine. Useful when reproducing user reports
    /// of unexpected folders in the repo dropdown.
    #[test]
    #[ignore]
    fn live_user_source() {
        let repos = discover_repos(&["~/source".to_string()]);
        println!("\n--- discover_repos(~/source) returned {} entries ---", repos.len());
        for r in &repos {
            println!("  {} -> {}", r.name, r.path.display());
        }
        println!("--- end ---\n");
    }

    #[test]
    fn discover_skips_non_repo_children() {
        let t = Tmp::new("walk");
        let root = t.path();
        // One real repo, one plain folder, one with an empty .git dir.
        make_normal_repo(&root.join("real"));
        fs::create_dir_all(root.join("plain")).unwrap();
        fs::create_dir_all(root.join("stale").join(".git")).unwrap();
        let found = discover_repos(&[root.display().to_string()]);
        let names: Vec<&str> = found.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["real"], "found {found:?}");
    }
}

/// Display label combining the repo name and its short path. Used by the
/// dropdown so two repos with the same basename are still distinguishable.
pub fn display_label(repo: &Repo) -> String {
    let parent = repo
        .path
        .parent()
        .map(Path::display)
        .map(|d| d.to_string())
        .unwrap_or_default();
    if parent.is_empty() {
        repo.name.clone()
    } else {
        format!("{}  ({})", repo.name, parent)
    }
}
