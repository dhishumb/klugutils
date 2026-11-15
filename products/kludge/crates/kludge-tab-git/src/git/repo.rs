use std::{
    fs,
    path::{Path, PathBuf},
};

/// Decide whether `dir` is a real, *usable* git repo. Returns true
/// when:
///   * we can resolve a `gitdir` for `dir` — either `<dir>/.git` is a
///     directory with `HEAD`, or `<dir>/.git` is a gitlink file
///     pointing at one (submodule / linked-worktree case), or `<dir>`
///     itself is a bare repo (HEAD + objects/ at the top), AND
///   * the repo has at least one commit (anything under `refs/`, or
///     a `packed-refs` file). This drops the `git init`/`uv init`
///     "scaffolded but never used" case — those have a HEAD but no
///     refs, and they were cluttering the repo dropdown.
fn is_real_repo(dir: &Path) -> bool {
    match resolve_gitdir(dir) {
        Some(gitdir) => has_any_commits(&gitdir),
        None => false,
    }
}

/// If `workdir` looks like a git working tree (or bare repo itself),
/// return its actual `.git` directory. Handles three shapes:
/// regular repos (`<workdir>/.git/`), gitlinked workdirs
/// (`<workdir>/.git` is a text file `gitdir: <path>`), and bare
/// repos (`workdir` itself contains HEAD + objects/). Returns None
/// for everything else.
pub(crate) fn resolve_gitdir(workdir: &Path) -> Option<PathBuf> {
    let g = workdir.join(".git");
    if g.is_dir() {
        return g.join("HEAD").is_file().then_some(g);
    }
    if g.is_file() {
        let s = fs::read_to_string(&g).ok()?;
        let rest = s.trim().strip_prefix("gitdir:")?.trim();
        let resolved = if Path::new(rest).is_absolute() {
            PathBuf::from(rest)
        } else {
            workdir.join(rest)
        };
        return resolved.join("HEAD").is_file().then_some(resolved);
    }
    // Bare repo: HEAD + objects/ live directly under workdir.
    if workdir.join("HEAD").is_file() && workdir.join("objects").is_dir() {
        return Some(workdir.to_path_buf());
    }
    None
}

/// True when the repo at `gitdir` has at least one commit reachable
/// from any ref. We don't need to *resolve* HEAD — we just want a
/// cheap signal that something has been committed. A fresh
/// `git init` leaves `refs/heads/` empty and no `packed-refs`, so
/// it returns false.
fn has_any_commits(gitdir: &Path) -> bool {
    if gitdir.join("packed-refs").is_file() {
        return true;
    }
    // Walk `refs/` looking for any file. Branches under
    // `refs/heads/<slashed/path>` show up as nested directories, so
    // a recursive walk is needed; we bound depth to keep cost low
    // even on weird ref layouts.
    has_any_file(&gitdir.join("refs"), 4)
}

fn has_any_file(dir: &Path, depth: usize) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return false };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_file() {
            return true;
        }
        if ft.is_dir() && depth > 0 && has_any_file(&entry.path(), depth - 1) {
            return true;
        }
    }
    false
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

/// The git work-tree root containing `path` (a file or directory):
/// the nearest ancestor with a `.git` directory or gitlink file. Only
/// stats the ancestors — no `git` process. `None` outside a repo.
pub fn repo_root_for(path: &Path) -> Option<PathBuf> {
    let start = if path.is_dir() { path } else { path.parent()? };
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists() && resolve_gitdir(dir).is_some())
        .map(Path::to_path_buf)
}

/// The session's default repo: the work tree containing `cwd` (walking
/// up to the nearest `.git` dir or gitlink file - a linked worktree or a
/// submodule resolves to that checkout). Already in `repos` -> its
/// index; else inserted first and `0`. `None` when `cwd` is in no repo.
/// The second value says whether it was inserted.
pub fn place_cwd_repo(repos: &mut Vec<Repo>, cwd: &Path) -> Option<(usize, bool)> {
    let top = repo_root_for(cwd)?;
    if let Some(i) = repos.iter().position(|r| same_dir(&r.path, &top)) {
        return Some((i, false));
    }
    repos.insert(0, repo_at(top));
    Some((0, true))
}

/// True when `a` and `b` name the same directory, allowing for
/// symlinked spellings (`/var` vs `/private/var` on macOS).
pub fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

/// A `Repo` for `path`, named after its last component.
pub fn repo_at(path: PathBuf) -> Repo {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    Repo { path, name }
}

fn push_repo(out: &mut Vec<Repo>, path: PathBuf) {
    out.push(repo_at(path));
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

    /// Make a normal working-tree repo. `committed=true` writes a
    /// fake `refs/heads/main` so the "has commits" check passes;
    /// `false` mirrors the `uv init` / `git init` empty-scaffold case.
    fn make_normal_repo(at: &Path, committed: bool) {
        let g = at.join(".git");
        fs::create_dir_all(&g).unwrap();
        fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(g.join("refs").join("heads")).unwrap();
        if committed {
            fs::write(g.join("refs").join("heads").join("main"), "abc1234\n").unwrap();
        }
    }

    fn make_bare_repo(at: &Path) {
        fs::create_dir_all(at).unwrap();
        fs::write(at.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(at.join("objects")).unwrap();
        fs::create_dir_all(at.join("refs").join("heads")).unwrap();
        fs::write(at.join("refs").join("heads").join("main"), "abc1234\n").unwrap();
    }

    fn make_gitlink(at: &Path, target: &Path) {
        fs::create_dir_all(at).unwrap();
        let mut f = fs::File::create(at.join(".git")).unwrap();
        write!(f, "gitdir: {}\n", target.display()).unwrap();
        // The target is itself a `.git` dir with HEAD + a committed ref.
        fs::create_dir_all(target).unwrap();
        fs::write(target.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(target.join("refs").join("heads")).unwrap();
        fs::write(target.join("refs").join("heads").join("main"), "abc1234\n").unwrap();
    }

    #[test]
    fn detects_normal_repo() {
        let t = Tmp::new("normal");
        make_normal_repo(t.path(), true);
        assert!(is_real_repo(t.path()));
    }

    /// Regression for the `uv init` / `git init` scaffolded-but-never-
    /// committed case the user hit: HEAD exists but there are no
    /// refs and no packed-refs, so we should *not* count it as a
    /// usable repo.
    #[test]
    fn rejects_init_only_repo() {
        let t = Tmp::new("init-only");
        make_normal_repo(t.path(), false);
        assert!(!is_real_repo(t.path()));
    }

    /// Packed-refs repos count even when `refs/heads/` is empty
    /// (post-`git gc` shape).
    #[test]
    fn accepts_packed_refs_repo() {
        let t = Tmp::new("packed");
        let g = t.path().join(".git");
        fs::create_dir_all(g.join("refs").join("heads")).unwrap();
        fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(g.join("packed-refs"), "# pack-refs with: peeled fully-peeled\nabc1234 refs/heads/main\n").unwrap();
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
        make_normal_repo(&root.join("real"), true);
        fs::create_dir_all(root.join("plain")).unwrap();
        fs::create_dir_all(root.join("stale").join(".git")).unwrap();
        let found = discover_repos(&[root.display().to_string()]);
        let names: Vec<&str> = found.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["real"], "found {found:?}");
    }

    #[test]
    fn repo_root_for_walks_up_to_the_work_tree() {
        let t = Tmp::new("rootfor");
        let repo = t.path().join("proj");
        make_normal_repo(&repo, false);
        let deep = repo.join("src").join("nested");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("main.rs"), "fn main() {}\n").unwrap();
        assert_eq!(repo_root_for(&repo), Some(repo.clone()));
        assert_eq!(repo_root_for(&deep), Some(repo.clone()));
        assert_eq!(repo_root_for(&deep.join("main.rs")), Some(repo.clone()));
        // A gitlink file (linked worktree / submodule) counts too.
        let wt = t.path().join("wt");
        fs::create_dir_all(&wt).unwrap();
        fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.join(".git").display()),
        )
        .unwrap();
        assert_eq!(repo_root_for(&wt), Some(wt.clone()));
        // Outside any repo (the temp dir itself has no .git above it
        // in a sane environment, so use a stale `.git` to prove the
        // HEAD check): an empty `.git` dir is not a repo.
        let stale = t.path().join("stale");
        fs::create_dir_all(stale.join(".git")).unwrap();
        assert_ne!(repo_root_for(&stale), Some(stale.clone()));
    }

    #[test]
    fn same_dir_sees_through_symlinked_spellings() {
        let t = Tmp::new("samedir");
        let real = t.path().join("real");
        fs::create_dir_all(&real).unwrap();
        fs::create_dir_all(t.path().join("x")).unwrap();
        assert!(same_dir(&real, &real));
        assert!(same_dir(&real, &t.path().join("x").join("..").join("real")));
        assert!(!same_dir(&real, t.path()));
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
