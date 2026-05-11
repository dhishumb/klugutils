use std::{
    fs,
    path::{Path, PathBuf},
};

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
        if root.join(".git").exists() {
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
        if path.join(".git").exists() {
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
