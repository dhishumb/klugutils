//! Per-repo project profile: the actual format / test / pre-commit
//! commands kludge should run during `!ship` (Phase 2 of the
//! test+ship workflow).
//!
//! The profile is derived in a priority chain:
//!
//! 1. **Cache hit** — `coder/project_profiles` KV table, keyed by
//!    sha256 of the absolute repo_root. Returned as-is if every
//!    `watched_files` mtime still matches.
//! 2. **`[coder.ship]` overrides** — `test`, `format`, `pre_commit`
//!    in the user's config. Wins outright when set; an empty Vec
//!    explicitly disables that step.
//! 3. **Heuristic scan** — parse Justfile / Makefile / package.json
//!    scripts / `.pre-commit-config.yaml` for recipe names.
//!    Deterministic, no LLM.
//! 4. **LLM-derived fallback** — opt-in via
//!    `[coder.ship] llm_derive_profile = true`. Drives a short
//!    prompt against the `profile_derive` role agent (falls back to
//!    chat default) with a hard timeout. Off by default so the
//!    routine path never spends a token on derivation. **Wired by
//!    the chat layer** — this module exposes the seam but doesn't
//!    own LLM dispatch.
//! 5. **Marker table** — last-resort defaults parallel to the
//!    existing `MARKER_TABLE` for test commands.
//!
//! The cache is invalidated by `Index::index_repo` (Phase 3) when
//! any of the watched files' mtimes change. Until Phase 3 lands the
//! cache effectively re-derives every session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use kludge_config::CoderShipConfig;

pub(crate) const PROFILES_TREE: &str = "coder/project_profiles";

/// Files the heuristic scan reads. Mtimes feed `watched_files` so a
/// downstream cache invalidator can know what changed.
const PROFILE_FILES: &[&str] = &[
    "Justfile",
    "justfile",
    "Makefile",
    "package.json",
    "pyproject.toml",
    ".pre-commit-config.yaml",
    "CONTRIBUTING.md",
    "README.md",
];

/// One resolved command + where it came from.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResolvedCommand {
    pub argv: Vec<String>,
    /// `heuristic:Justfile` / `marker:Cargo.toml` / `config` /
    /// `llm-derived`. Stable for UI display in the ship report.
    pub origin: String,
}

impl ResolvedCommand {
    pub fn new(argv: Vec<String>, origin: impl Into<String>) -> Self {
        Self {
            argv,
            origin: origin.into(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.argv.is_empty()
    }
}

/// Cached project profile. One row per repo_root in
/// `coder/project_profiles`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectProfile {
    pub repo_root: PathBuf,
    pub test: ResolvedCommand,
    pub format: Option<ResolvedCommand>,
    pub pre_commit: Option<ResolvedCommand>,
    /// Mtime of every file that fed the derivation. Invalidate the
    /// cache when any of these no longer match.
    pub watched_files: BTreeMap<PathBuf, u64>,
    pub derived_at: i64,
}

impl ProjectProfile {
    /// Render a one-line summary suitable for the chat transcript.
    pub fn summary_line(&self) -> String {
        let fmt_part = match &self.format {
            Some(f) if !f.is_empty() => format!("fmt: {} ({})", f.argv.join(" "), f.origin),
            _ => "fmt: -".to_string(),
        };
        let pc_part = match &self.pre_commit {
            Some(p) if !p.is_empty() => format!("pre-commit: {} ({})", p.argv.join(" "), p.origin),
            _ => "pre-commit: -".to_string(),
        };
        let test_part = if self.test.is_empty() {
            "test: -".to_string()
        } else {
            format!("test: {} ({})", self.test.argv.join(" "), self.test.origin)
        };
        format!("{} | {} | {}", test_part, fmt_part, pc_part)
    }
}

/// Resolve the cache key for a given repo root.
pub fn cache_key(repo_root: &Path) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(repo_root.as_os_str().as_encoded_bytes());
    h.finalize().to_vec()
}

/// Try the cache. Returns None if missing or stale.
pub fn load_cached_profile(
    kv: &dyn kludge_storage::KvStore,
    repo_root: &Path,
) -> Option<ProjectProfile> {
    let bytes = kv.get(PROFILES_TREE, &cache_key(repo_root)).ok().flatten()?;
    let profile: ProjectProfile = serde_json::from_slice(&bytes).ok()?;
    // Stale check: every watched file's current mtime must match.
    for (path, expected) in &profile.watched_files {
        let current = file_mtime_secs(path).unwrap_or(0);
        if current != *expected {
            return None;
        }
    }
    Some(profile)
}

/// Persist a derived profile. Best-effort; serialisation or storage
/// errors are silent.
pub fn save_profile(kv: &dyn kludge_storage::KvStore, profile: &ProjectProfile) {
    if let Ok(bytes) = serde_json::to_vec(profile) {
        let _ = kv.put(PROFILES_TREE, &cache_key(&profile.repo_root), &bytes);
    }
}

/// Invalidate the cache entry for `repo_root`. Phase 3 calls this
/// when a watched file changes. Silent on missing entries.
pub fn invalidate(kv: &dyn kludge_storage::KvStore, repo_root: &Path) {
    let _ = kv.delete(PROFILES_TREE, &cache_key(repo_root));
}

/// Derive a fresh profile via the priority chain (overrides →
/// heuristic → marker fallback). The caller layers in LLM
/// derivation between heuristic and marker fallback when configured
/// (the chat layer owns LLM dispatch).
pub fn derive_profile(
    repo_root: &Path,
    ship_cfg: &CoderShipConfig,
    fallback_test_command: &[String],
) -> ProjectProfile {
    let mut profile = ProjectProfile {
        repo_root: repo_root.to_path_buf(),
        test: ResolvedCommand::default(),
        format: None,
        pre_commit: None,
        watched_files: collect_watched_mtimes(repo_root),
        derived_at: now_secs(),
    };

    // 1. Config overrides win outright. An empty Vec on `format` or
    //    `pre_commit` *explicitly disables* that step.
    if let Some(argv) = ship_cfg.test.clone() {
        if !argv.is_empty() {
            profile.test = ResolvedCommand::new(argv, "config");
        }
    }
    if let Some(argv) = ship_cfg.format.clone() {
        if argv.is_empty() {
            // Explicit skip.
            profile.format = Some(ResolvedCommand::new(Vec::new(), "config:disabled"));
        } else {
            profile.format = Some(ResolvedCommand::new(argv, "config"));
        }
    }
    if let Some(argv) = ship_cfg.pre_commit.clone() {
        if argv.is_empty() {
            profile.pre_commit = Some(ResolvedCommand::new(Vec::new(), "config:disabled"));
        } else {
            profile.pre_commit = Some(ResolvedCommand::new(argv, "config"));
        }
    }

    // 2. Heuristic scan for the fields config didn't override.
    let scan = heuristic_scan(repo_root);
    if profile.test.is_empty() {
        if let Some(cmd) = scan.test {
            profile.test = cmd;
        }
    }
    if profile.format.is_none() {
        profile.format = scan.format;
    }
    if profile.pre_commit.is_none() {
        profile.pre_commit = scan.pre_commit;
    }

    // 3. Marker fallback for whatever's still empty.
    if profile.test.is_empty() && !fallback_test_command.is_empty() {
        profile.test = ResolvedCommand::new(
            fallback_test_command.to_vec(),
            "marker",
        );
    }
    if profile.format.is_none() {
        if let Some(cmd) = formatter_marker_fallback(repo_root) {
            profile.format = Some(cmd);
        }
    }
    // pre_commit has no marker fallback — either the heuristic
    // picked it up or it stays None.

    profile
}

/// Result of the heuristic scan — each field is Some when a
/// candidate was found by parsing one of the `PROFILE_FILES`.
#[derive(Default)]
struct HeuristicHits {
    test: Option<ResolvedCommand>,
    format: Option<ResolvedCommand>,
    pre_commit: Option<ResolvedCommand>,
}

fn heuristic_scan(repo_root: &Path) -> HeuristicHits {
    let mut hits = HeuristicHits::default();

    // Justfile / justfile recipes.
    for name in ["Justfile", "justfile"] {
        let path = repo_root.join(name);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let recipes = parse_justfile_recipes(&text);
            absorb_recipe_hits(&mut hits, &recipes, "just", name);
        }
    }

    // Makefile targets.
    let mk = repo_root.join("Makefile");
    if let Ok(text) = std::fs::read_to_string(&mk) {
        let recipes = parse_makefile_targets(&text);
        absorb_recipe_hits(&mut hits, &recipes, "make", "Makefile");
    }

    // package.json scripts.
    let pj = repo_root.join("package.json");
    if let Ok(text) = std::fs::read_to_string(&pj) {
        let recipes = parse_package_json_scripts(&text);
        absorb_recipe_hits(&mut hits, &recipes, "npm run", "package.json");
    }

    // .pre-commit-config.yaml presence ⇒ `pre-commit run --all-files`.
    if hits.pre_commit.is_none() {
        let pc = repo_root.join(".pre-commit-config.yaml");
        if pc.is_file() {
            hits.pre_commit = Some(ResolvedCommand::new(
                vec![
                    "pre-commit".to_string(),
                    "run".to_string(),
                    "--all-files".to_string(),
                ],
                "heuristic:.pre-commit-config.yaml",
            ));
        }
    }

    hits
}

/// Map "named recipes that match our keyword set" into the slot
/// they fit. First match wins per slot — Justfile beats Makefile
/// beats package.json (by the call order in `heuristic_scan`).
fn absorb_recipe_hits(
    hits: &mut HeuristicHits,
    recipes: &[String],
    invoker: &str,
    source_file: &str,
) {
    let origin = format!("heuristic:{source_file}");
    let argv_for = |recipe: &str| {
        let mut argv: Vec<String> =
            invoker.split_whitespace().map(|s| s.to_string()).collect();
        argv.push(recipe.to_string());
        argv
    };
    if hits.test.is_none() {
        if let Some(r) = recipes
            .iter()
            .find(|r| r.eq_ignore_ascii_case("test") || r.eq_ignore_ascii_case("tests"))
        {
            hits.test = Some(ResolvedCommand::new(argv_for(r), origin.clone()));
        }
    }
    if hits.format.is_none() {
        if let Some(r) = recipes.iter().find(|r| {
            let lower = r.to_ascii_lowercase();
            lower == "fmt" || lower == "format"
        }) {
            hits.format = Some(ResolvedCommand::new(argv_for(r), origin.clone()));
        }
    }
    if hits.pre_commit.is_none() {
        if let Some(r) = recipes.iter().find(|r| {
            let lower = r.to_ascii_lowercase();
            lower == "precommit" || lower == "pre-commit" || lower == "pre_commit"
        }) {
            hits.pre_commit = Some(ResolvedCommand::new(argv_for(r), origin));
        }
    }
}

/// Extract recipe names from a Justfile body. Recipes are lines
/// shaped like `name:` or `name args:` at column 0. We ignore
/// indented continuation lines and lines that start with `#`.
fn parse_justfile_recipes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') || line.starts_with(char::is_whitespace) {
            continue;
        }
        // Recipe line: identifier (optionally followed by args) then `:`.
        // We don't try to parse args — just the leading identifier.
        if let Some(colon) = line.find(':') {
            let head = &line[..colon];
            let name = head.split_whitespace().next().unwrap_or("").trim();
            if is_recipe_name(name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Extract target names from a Makefile. Same shape as Justfile —
/// `target:` at column 0 — but Makefiles can have pseudo-targets
/// (`.PHONY`, `.SUFFIXES`) we don't want. Filter to recipe-shaped
/// names.
fn parse_makefile_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') || line.starts_with(char::is_whitespace) {
            continue;
        }
        if line.starts_with('.') {
            continue;
        }
        if let Some(colon) = line.find(':') {
            let head = &line[..colon];
            // Multi-target lines (`a b c:`) — take all of them.
            for name in head.split_whitespace() {
                let name = name.trim();
                if is_recipe_name(name) {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

/// Extract `scripts` field keys from a package.json. Lightweight
/// parse: we don't pull in serde_json's full machinery here for
/// what's effectively a flat lookup. Falls back to an empty list
/// on any parse error.
fn parse_package_json_scripts(text: &str) -> Vec<String> {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let Some(scripts) = value.get("scripts").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    scripts
        .keys()
        .filter(|k| is_recipe_name(k))
        .cloned()
        .collect()
}

fn is_recipe_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Last-resort formatter detection from project markers. Mirrors
/// `MARKER_TABLE` in `mod.rs` but for formatters. Returns None when
/// nothing matches — pre-commit and tests have similar tables but
/// the test table already lives in `MARKER_TABLE` so we stay
/// scoped to formatters here.
fn formatter_marker_fallback(repo_root: &Path) -> Option<ResolvedCommand> {
    const FORMATTER_TABLE: &[(&str, &[&str])] = &[
        ("Cargo.toml", &["cargo", "fmt"]),
        ("package.json", &["npx", "prettier", "--write", "."]),
        ("pyproject.toml", &["ruff", "format", "."]),
        ("go.mod", &["gofmt", "-w", "."]),
    ];
    for (marker, argv) in FORMATTER_TABLE {
        if repo_root.join(marker).is_file() {
            return Some(ResolvedCommand::new(
                argv.iter().map(|s| s.to_string()).collect(),
                format!("marker:{marker}"),
            ));
        }
    }
    None
}

/// Capture current mtimes for every profile-relevant file that
/// exists. Files that don't exist are skipped (they'd add noise to
/// the invalidation check).
pub fn collect_watched_mtimes(repo_root: &Path) -> BTreeMap<PathBuf, u64> {
    let mut out = BTreeMap::new();
    for name in PROFILE_FILES {
        let path = repo_root.join(name);
        if let Some(ts) = file_mtime_secs(&path) {
            out.insert(path, ts);
        }
    }
    out
}

fn file_mtime_secs(path: &Path) -> Option<u64> {
    let meta = std::fs::metadata(path).ok()?;
    meta.modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_justfile_recipes() {
        let body = "\
# header comment
fmt:
    cargo fmt

test:
    cargo test

precommit: fmt test
    just lint
";
        let recipes = parse_justfile_recipes(body);
        assert_eq!(recipes, vec!["fmt", "test", "precommit"]);
    }

    #[test]
    fn parses_makefile_targets() {
        let body = "\
.PHONY: fmt test

fmt:
\tcargo fmt

test smoke:
\tcargo test
";
        let recipes = parse_makefile_targets(body);
        assert_eq!(recipes, vec!["fmt", "test", "smoke"]);
    }

    #[test]
    fn parses_package_json_scripts() {
        let body = r#"
        {
            "name": "x",
            "scripts": {
                "format": "prettier --write .",
                "test": "jest",
                "lint": "eslint ."
            }
        }
        "#;
        let mut keys = parse_package_json_scripts(body);
        keys.sort();
        assert_eq!(keys, vec!["format", "lint", "test"]);
    }

    #[test]
    fn absorb_picks_format_test_pre_commit() {
        let mut hits = HeuristicHits::default();
        let recipes = vec![
            "fmt".to_string(),
            "test".to_string(),
            "pre-commit".to_string(),
            "deploy".to_string(),
        ];
        absorb_recipe_hits(&mut hits, &recipes, "just", "Justfile");
        let fmt = hits.format.unwrap();
        let test = hits.test.unwrap();
        let pc = hits.pre_commit.unwrap();
        assert_eq!(fmt.argv, vec!["just", "fmt"]);
        assert_eq!(test.argv, vec!["just", "test"]);
        assert_eq!(pc.argv, vec!["just", "pre-commit"]);
        assert_eq!(fmt.origin, "heuristic:Justfile");
    }

    #[test]
    fn heuristic_first_match_wins() {
        let mut hits = HeuristicHits {
            test: Some(ResolvedCommand::new(
                vec!["existing".to_string()],
                "heuristic:Justfile",
            )),
            ..Default::default()
        };
        let recipes = vec!["test".to_string(), "fmt".to_string()];
        absorb_recipe_hits(&mut hits, &recipes, "make", "Makefile");
        // test slot is already filled — Makefile shouldn't overwrite.
        assert_eq!(hits.test.unwrap().argv, vec!["existing"]);
        // fmt was empty — Makefile populates it.
        assert_eq!(hits.format.unwrap().argv, vec!["make", "fmt"]);
    }

    #[test]
    fn config_override_wins_outright() {
        // Synthesize a profile manually via the derive entry — we
        // can't easily run a full heuristic scan against a real
        // tempdir without more scaffolding, but we can verify the
        // override path in isolation.
        let tmp = std::env::temp_dir().join(format!(
            "kludge-profile-test-{}",
            now_secs()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let cfg = CoderShipConfig {
            test: Some(vec!["custom-test".into()]),
            format: Some(vec![]), // explicit skip
            pre_commit: Some(vec!["custom-pre".into()]),
            ..Default::default()
        };
        let profile = derive_profile(&tmp, &cfg, &[]);
        assert_eq!(profile.test.argv, vec!["custom-test"]);
        assert_eq!(profile.test.origin, "config");
        let fmt = profile.format.unwrap();
        assert!(fmt.is_empty());
        assert_eq!(fmt.origin, "config:disabled");
        let pc = profile.pre_commit.unwrap();
        assert_eq!(pc.argv, vec!["custom-pre"]);
        assert_eq!(pc.origin, "config");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
