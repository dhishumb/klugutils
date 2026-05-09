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

/// Walk each configured root one level deep, looking for entries that
/// contain a `.git` directory or file. Tilde-prefixed paths are expanded
/// against `$HOME`. Repos are sorted by display name.
pub fn discover_repos(roots: &[String]) -> Vec<Repo> {
    let mut out: Vec<Repo> = Vec::new();
    for raw in roots {
        let root = expand_tilde(raw);
        let Ok(rd) = fs::read_dir(&root) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let dotgit = path.join(".git");
            if !dotgit.exists() {
                continue;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            out.push(Repo { path, name });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.dedup_by(|a, b| a.path == b.path);
    out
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
