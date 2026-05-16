//! Coder layer scaffolding (Phase C) + decomposer entry points
//! (Phase D). Per-step iteration lands in Phase E.
//!
//! See [`docs/CODER.md`](../../../docs/CODER.md).

pub mod decomposer;
pub mod profile;
pub mod step_dag;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kludge_config::Config;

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

/// Project-marker → test-command lookup. Walked top-to-bottom by
/// `resolve_test_command`; the first match wins. Bias toward
/// fast feedback commands (typecheck / "test smoke") rather than
/// the full suite — the user can override per-project via
/// `[coder.test].command` in `~/.kludge/config.toml`.
const MARKER_TABLE: &[(&str, &[&str])] = &[
    // Cargo: `cargo check` is the fast typecheck. `cargo test`
    // is the next thing the user'd run.
    ("Cargo.toml", &["cargo", "check"]),
    // JS / TS / Node.
    ("package.json", &["npm", "test"]),
    // Deno (single-file projects often just use `deno test`).
    ("deno.json", &["deno", "test", "-A"]),
    ("deno.jsonc", &["deno", "test", "-A"]),
    // Python.
    ("pyproject.toml", &["pytest"]),
    ("setup.py", &["pytest"]),
    ("setup.cfg", &["pytest"]),
    ("Pipfile", &["pytest"]),
    // Go.
    ("go.mod", &["go", "test", "./..."]),
    // JVM.
    ("build.gradle", &["gradle", "test"]),
    ("build.gradle.kts", &["gradle", "test"]),
    ("pom.xml", &["mvn", "test"]),
    // .NET (a project file ending in .csproj/.fsproj/.sln; we
    // don't enumerate those — the user can override via config).
    ("global.json", &["dotnet", "test"]),
    // Bazel.
    ("WORKSPACE", &["bazel", "test", "//..."]),
    ("MODULE.bazel", &["bazel", "test", "//..."]),
    // Elixir.
    ("mix.exs", &["mix", "test"]),
    // Ruby.
    ("Gemfile", &["bundle", "exec", "rspec"]),
    // Make as a last-resort fallback when nothing else matches —
    // many older projects expose `make test`.
    ("Makefile", &["make", "test"]),
];
