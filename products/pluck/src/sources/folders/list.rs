//! The folders of your terminal tabs (Unreleased): every distinct `cwd`
//! of a pane in your Ply sessions (`ply ls --json`), skipping Pluck's own
//! `pluck-*` sessions and 3.48.0's `debug` (`issei::debug::ours`), then
//! grouped by the git repository each is in (`git rev-parse
//! --show-toplevel`, a worktree its own top), the folders outside any
//! repository listed after the repositories. Pure but for `resolve`'s
//! closure, so it is tested on a fixture.

use std::path::{Path, PathBuf};

use crate::ply::Session;

/// Where a folder is open: a pane of a tab of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub session: String,
    /// From 0 (the tab bar shows it plus one).
    pub tab: u32,
    pub tab_name: String,
    pub pane: u64,
    /// The pane had the focus in its tab.
    pub focused: bool,
}

/// Each distinct working directory of a live pane of a session Pluck may
/// look at, in Ply's order, with every place it is open.
pub fn cwds(sessions: &[Session]) -> Vec<(String, Vec<Place>)> {
    let mut out: Vec<(String, Vec<Place>)> = Vec::new();
    for s in sessions
        .iter()
        .filter(|s| crate::sources::issei::debug::ours(s))
    {
        for t in &s.tabs {
            for p in &t.panes {
                let cwd = p.cwd.trim();
                if cwd.is_empty() {
                    continue;
                }
                let place = Place {
                    session: s.name.clone(),
                    tab: t.index,
                    tab_name: t.name.clone(),
                    pane: p.id,
                    focused: p.focused,
                };
                match out.iter_mut().find(|(c, _)| c == cwd) {
                    Some((_, v)) => v.push(place),
                    None => out.push((cwd.to_string(), vec![place])),
                }
            }
        }
    }
    out
}

/// What `git rev-parse --show-toplevel` said of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// Inside a work tree whose top is this.
    Repo(PathBuf),
    /// Not in a git work tree (or not there any more).
    Plain,
    /// git could not say (it hung, the folder is unreadable): shown on
    /// the row, listed with the plain folders.
    Unknown(String),
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    /// The repository's top, or the folder itself.
    pub root: PathBuf,
    pub repo: bool,
    /// Why git could not say (`Resolved::Unknown`).
    pub note: Option<String>,
    pub places: Vec<Place>,
}

impl Folder {
    /// Its last component (`/` for the root).
    pub fn name(&self) -> String {
        self.root.file_name().map_or_else(
            || self.root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// The place to go to: a focused pane first, else the first.
    pub fn best_place(&self) -> Option<&Place> {
        self.places
            .iter()
            .find(|p| p.focused)
            .or_else(|| self.places.first())
    }

    /// `work 2, issei 1`: each session's tabs (numbered as the tab bar
    /// shows them), at most `most` named, `+N` for the rest.
    pub fn tabs_words(&self, most: usize) -> String {
        let mut seen: Vec<(String, u32)> = Vec::new();
        for p in &self.places {
            if !seen.iter().any(|(s, t)| *s == p.session && *t == p.tab) {
                seen.push((p.session.clone(), p.tab));
            }
        }
        let mut v: Vec<String> = seen
            .iter()
            .take(most)
            .map(|(s, t)| format!("{s} {}", t + 1))
            .collect();
        if seen.len() > most {
            v.push(format!("+{}", seen.len() - most));
        }
        v.join(", ")
    }
}

/// The rows: panes in one repository (or one worktree) become one row at
/// its top, the repositories first by name, then the folders outside any
/// repository by path. `resolve` answers for one `cwd`.
pub fn group(cwds: Vec<(String, Vec<Place>)>, resolve: impl Fn(&str) -> Resolved) -> Vec<Folder> {
    let mut out: Vec<Folder> = Vec::new();
    for (cwd, places) in cwds {
        let (root, repo, note) = match resolve(&cwd) {
            Resolved::Repo(top) => (top, true, None),
            Resolved::Plain => (PathBuf::from(&cwd), false, None),
            Resolved::Unknown(e) => (PathBuf::from(&cwd), false, Some(e)),
        };
        match out.iter_mut().find(|f| f.root == root) {
            Some(f) => f.places.extend(places),
            None => out.push(Folder {
                root,
                repo,
                note,
                places,
            }),
        }
    }
    out.sort_by(|a, b| {
        b.repo.cmp(&a.repo).then_with(|| {
            if a.repo {
                a.name()
                    .to_lowercase()
                    .cmp(&b.name().to_lowercase())
                    .then_with(|| a.root.cmp(&b.root))
            } else {
                a.root.cmp(&b.root)
            }
        })
    });
    out
}

/// `path` with the home directory as `~` (Ply's cwds are realpath'd:
/// the home is compared realpath'd too).
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    let Some(h) = home else {
        return path.display().to_string();
    };
    for h in [h.to_path_buf(), crate::ply::real(h)] {
        if let Ok(rest) = path.strip_prefix(&h) {
            return if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}

/// The folder above `root`, as `~/…`: what tells two folders of one name
/// apart.
pub fn parent_words(root: &Path, home: Option<&Path>) -> String {
    root.parent().map_or_else(String::new, |p| tilde(p, home))
}
