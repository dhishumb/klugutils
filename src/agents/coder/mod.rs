//! Phase-C scaffolding for the coding-agent loop.
//!
//! Today this is mostly state holders + role/test-command resolution.
//! The actual loop (decompose → generate → apply → test → review)
//! lands in Phases D and E.
//!
//! See [`docs/CODER.md`](../../../docs/CODER.md).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::Config;

/// Shared scaffolding for the coding-agent loop. Holds a config handle
/// and exposes resolution helpers (roles, test command). Per-run state
/// will live on a `CoderRun` once Phase D lands.
pub struct Coder {
    config: Arc<Config>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoderRole {
    Planner,
    Coder,
    Reviewer,
}

impl CoderRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Planner => "planner",
            Self::Coder => "coder",
            Self::Reviewer => "reviewer",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedRole {
    pub role: CoderRole,
    pub agent: Option<String>,
    /// `true` when the resolution fell back to the chat default
    /// (i.e. `[coder.roles].<role>` wasn't set).
    pub fallback: bool,
}

#[derive(Clone, Debug)]
pub struct ResolvedTest {
    pub command: Vec<String>,
    /// Where the command came from: `"explicit"`, the marker file
    /// (`"Cargo.toml"`, `"package.json"`, …), or `"none"`.
    pub source: &'static str,
}

impl Coder {
    pub fn new(config: Arc<Config>) -> Self {
        Self { config }
    }

    pub fn replace_config(&mut self, config: Arc<Config>) {
        self.config = config;
    }

    #[allow(dead_code)]
    pub fn config(&self) -> &Arc<Config> {
        &self.config
    }

    /// Resolve the agent name for a given role: prefer
    /// `[coder.roles].<role>`, otherwise the chat-level default.
    pub fn resolve_role(&self, role: CoderRole) -> ResolvedRole {
        let explicit = match role {
            CoderRole::Planner => self.config.coder.roles.planner.clone(),
            CoderRole::Coder => self.config.coder.roles.coder.clone(),
            CoderRole::Reviewer => self.config.coder.roles.reviewer.clone(),
        };
        match explicit {
            Some(name) if !name.is_empty() => ResolvedRole {
                role,
                agent: Some(name),
                fallback: false,
            },
            _ => ResolvedRole {
                role,
                agent: self.config.default_agent(),
                fallback: true,
            },
        }
    }

    /// Resolve the test/check command. Honours
    /// `[coder.test].command` when set, otherwise sniffs the project
    /// root for marker files.
    pub fn resolve_test_command(&self, repo_root: &Path) -> ResolvedTest {
        let explicit = &self.config.coder.test.command;
        if !explicit.is_empty() {
            return ResolvedTest {
                command: explicit.clone(),
                source: "explicit",
            };
        }
        for (marker, cmd) in MARKER_TABLE {
            if repo_root.join(marker).exists() {
                return ResolvedTest {
                    command: cmd.iter().map(|s| (*s).to_string()).collect(),
                    source: marker,
                };
            }
        }
        ResolvedTest {
            command: Vec::new(),
            source: "none",
        }
    }
}

/// Walk up from `start` looking for the first directory containing a
/// known project marker. Falls back to the start path. Used by Phase
/// D/E and `!agent`'s placeholder snapshot.
pub fn find_repo_root(start: &Path) -> PathBuf {
    let mut cur = start.to_path_buf();
    loop {
        for (marker, _) in MARKER_TABLE {
            if cur.join(marker).is_file() {
                return cur;
            }
        }
        if cur.join(".git").exists() {
            return cur;
        }
        match cur.parent() {
            Some(p) => cur = p.to_path_buf(),
            None => return start.to_path_buf(),
        }
    }
}

const MARKER_TABLE: &[(&str, &[&str])] = &[
    ("Cargo.toml", &["cargo", "check"]),
    ("package.json", &["npm", "test"]),
    ("pyproject.toml", &["pytest"]),
    ("go.mod", &["go", "test", "./..."]),
];
