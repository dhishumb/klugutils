//! Where a gitops repo's files are read from: a folder on disk
//! ([`Local`]) or a GitHub repo read through `gh` ([`super::remote`]).
//! [`super::read_files`] reads a project's values through this, and
//! [`find_folder`] finds the project's folder in a repo with it, so both
//! work the same on either.
//!
//! Paths are relative to the source's top, `/`-separated, `""` = the
//! top itself.

use std::path::{Path, PathBuf};

use super::Layout;

/// A tree of folders and files that can be listed and read.
pub trait Files {
    /// How `rel` is shown in a message (a path on disk, or a URL).
    fn label(&self, rel: &str) -> String;
    fn is_file(&self, rel: &str) -> bool;
    fn is_dir(&self, rel: &str) -> bool;
    /// The names of the folders directly in `rel`, sorted.
    fn dirs(&self, rel: &str) -> anyhow::Result<Vec<String>>;
    /// A file's text.
    fn read(&self, rel: &str) -> anyhow::Result<String>;
}

/// `a/b` (either may be empty).
pub fn join(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("{}/{}", a.trim_end_matches('/'), b),
    }
}

/// A folder on disk.
pub struct Local {
    root: PathBuf,
}

impl Local {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }
}

impl Files for Local {
    fn label(&self, rel: &str) -> String {
        self.path(rel).display().to_string()
    }

    fn is_file(&self, rel: &str) -> bool {
        self.path(rel).is_file()
    }

    fn is_dir(&self, rel: &str) -> bool {
        self.path(rel).is_dir()
    }

    fn dirs(&self, rel: &str) -> anyhow::Result<Vec<String>> {
        let p = self.path(rel);
        let mut out: Vec<String> = std::fs::read_dir(&p)
            .map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))?
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        out.sort();
        Ok(out)
    }

    fn read(&self, rel: &str) -> anyhow::Result<String> {
        let p = self.path(rel);
        std::fs::read_to_string(&p).map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))
    }
}

/// The first values file present in folder `rel`, as a path from the top.
pub fn values_file(files: &dyn Files, rel: &str, layout: &Layout) -> Option<String> {
    layout
        .values_files
        .iter()
        .map(|f| join(rel, f))
        .find(|p| files.is_file(p))
}

/// Whether folder `rel` looks like a project's gitops folder: a values
/// file in it, or an envs folder.
pub fn is_project_folder(files: &dyn Files, rel: &str, layout: &Layout) -> bool {
    values_file(files, rel, layout).is_some() || files.is_dir(&join(rel, &layout.envs_dir))
}

/// How deep [`find_folder`] looks below where it starts.
pub const SEARCH_DEPTH: usize = 4;
/// How many folders it lists at most (a typed `~` must not walk a disk).
pub const SEARCH_BUDGET: usize = 3000;

/// Folders never looked into.
fn skipped(name: &str) -> bool {
    name.starts_with('.') || crate::detect::SKIP_DIRS.contains(&name)
}

/// Every folder below `start` (itself included) holding a values file,
/// shallow first, never inside an envs folder (those are environments).
pub fn values_folders(files: &dyn Files, start: &str, layout: &Layout) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([(start.to_string(), 0usize)]);
    let mut listed = 0;
    while let Some((dir, depth)) = queue.pop_front() {
        if values_file(files, &dir, layout).is_some() {
            out.push(dir.clone());
        }
        if depth >= SEARCH_DEPTH || listed >= SEARCH_BUDGET {
            continue;
        }
        listed += 1;
        let Ok(children) = files.dirs(&dir) else {
            continue;
        };
        for c in children {
            if skipped(&c) || c.eq_ignore_ascii_case(&layout.envs_dir) {
                continue;
            }
            queue.push_back((join(&dir, &c), depth + 1));
        }
    }
    out
}

/// A name as folders are compared: any case, `-` and `_` the same.
pub fn norm_name(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('_', "-")
}

/// What [`find_folder`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// This folder (from the top).
    Folder(String),
    /// Several could be it (or none is named like the project): these
    /// hold a values file, the likely ones first.
    Choose(Vec<String>),
    /// No folder below `start` holds a values file.
    Nothing,
}

/// The project's folder at or below `start`: `start` itself when it
/// holds the values (or an envs folder); else the one folder named like
/// the project (`names`: its slug, name, repo name; any case, `-` = `_`)
/// that holds a values file; else the folders that hold one, to pick
/// from.
pub fn find_folder(files: &dyn Files, start: &str, names: &[String], layout: &Layout) -> Found {
    if is_project_folder(files, start, layout) {
        return Found::Folder(start.to_string());
    }
    let all = values_folders(files, start, layout);
    if all.is_empty() {
        return Found::Nothing;
    }
    let wanted: Vec<String> = names
        .iter()
        .map(|n| norm_name(n))
        .filter(|n| !n.is_empty())
        .collect();
    let last = |p: &str| norm_name(p.rsplit('/').next().unwrap_or(p));
    let by_last: Vec<&String> = all.iter().filter(|p| wanted.contains(&last(p))).collect();
    if by_last.len() == 1 {
        return Found::Folder(by_last[0].clone());
    }
    let by_any: Vec<&String> = all
        .iter()
        .filter(|p| p.split('/').any(|s| wanted.contains(&norm_name(s))))
        .collect();
    if by_last.is_empty() && by_any.len() == 1 {
        return Found::Folder(by_any[0].clone());
    }
    // The likely ones first, then the rest in walk order.
    let mut out: Vec<String> = by_any.iter().map(|s| (*s).clone()).collect();
    for p in &all {
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    Found::Choose(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GitopsConfig;
    use crate::gitops::LayoutOverride;

    fn layout() -> Layout {
        Layout::new(&GitopsConfig::default(), &LayoutOverride::default())
    }

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "environmentVars: {A: 1}\n").unwrap();
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_folder_named_like_the_project_is_found_any_case_dash_or_underscore() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        touch(r, "apps/svc_a/values.yaml");
        touch(r, "apps/svc_a/envs/dit/values.yaml");
        touch(r, "apps/svc-b/values.yaml");
        touch(r, "README.md");
        let f = Local::new(r);
        assert_eq!(
            find_folder(&f, "", &names(&["SVC-A"]), &layout()),
            Found::Folder("apps/svc_a".into())
        );
        // Named like nothing: the folders with a values file to pick
        // from, never an environment folder.
        assert_eq!(
            find_folder(&f, "", &names(&["other"]), &layout()),
            Found::Choose(vec!["apps/svc-b".into(), "apps/svc_a".into()])
        );
        // Started at the project folder itself.
        assert_eq!(
            find_folder(&f, "apps/svc-b", &names(&[]), &layout()),
            Found::Folder("apps/svc-b".into())
        );
        assert_eq!(
            find_folder(&f, "apps/svc-b/envs", &names(&[]), &layout()),
            Found::Nothing
        );
    }

    #[test]
    fn a_name_matching_a_parent_folder_counts_when_alone() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        touch(r, "svc-a/helm/values.yaml");
        touch(r, "svc-b/helm/values.yaml");
        let f = Local::new(r);
        assert_eq!(
            find_folder(&f, "", &names(&["svc-a"]), &layout()),
            Found::Folder("svc-a/helm".into())
        );
        // Two named alike: asked, the likely ones first.
        touch(r, "svc-a/chart/values.yaml");
        assert_eq!(
            find_folder(&f, "", &names(&["svc-a"]), &layout()),
            Found::Choose(vec![
                "svc-a/chart".into(),
                "svc-a/helm".into(),
                "svc-b/helm".into()
            ])
        );
    }
}
