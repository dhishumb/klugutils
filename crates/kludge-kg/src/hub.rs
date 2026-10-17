//! The repo hub (K2, `docs/plans/kg-slice-2.md` section 3): one
//! [`RepoHub`] per indexed root in `kg/repos`, written at the end of a
//! root's run (the manifests, languages, layout and entry points the run
//! already saw) and read by the Notes tab's generated `repo: <name>`
//! note, `kludge kg hub` and the dependency edges. This file holds the
//! shape and the readers; the writer side lives in `index.rs`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::index::Index;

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
    /// Unix seconds of the run that wrote this hub.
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
