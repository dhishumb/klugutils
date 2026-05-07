//! Project + user rules layer (Phase B of the coder plan).
//!
//! Two on-disk files, both optional:
//! - `~/.kludge/rules.toml` (or `$KLUDGE_RULES_PATH`) — user defaults.
//! - `<repo>/.kludge/rules.toml` — per-project, walked up from cwd.
//!
//! Project wins on conflicts. Free-form text rules become a system
//! prompt block; `[[lints]]` entries fire as advisory annotations
//! against generated code (regex-based for v1; AST-based later).
//!
//! Per the coder plan: enforcement is **advisory** — the loop never
//! aborts on lint findings; the user re-prompts based on observation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::Deserialize;

/// Fully merged rules state. Cheap to hand around (small).
#[derive(Default, Debug)]
pub struct Rules {
    /// Section name → lines of free-form rules. Section names follow
    /// the source TOML — `[code.style]` becomes `"code.style"`,
    /// `[agent_use]` becomes `"agent_use"`, etc.
    pub sections: BTreeMap<String, Vec<String>>,
    pub lints: Vec<LintRule>,
    /// Where rules were loaded from. Surfaced by `!rules`.
    pub sources: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct LintRule {
    pub name: String,
    pub message: String,
    pub severity: Severity,
    pub paths: GlobSet,
    pub exclude: GlobSet,
    pub deny: Option<Regex>,
    pub require: Option<Regex>,
    pub preceding: Option<Regex>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warn,
    Block,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Block => "block",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub path: String,
    pub line: usize,
    pub message: String,
}

// ───────────────────────── on-disk shape ─────────────────────────────

#[derive(Default, Deserialize)]
struct RulesFile {
    #[serde(default)]
    code: Option<BTreeMap<String, RuleSection>>,
    #[serde(default)]
    agent_use: Option<RuleSection>,
    #[serde(default)]
    lints: Vec<LintFile>,
}

#[derive(Clone, Default, Deserialize)]
struct RuleSection {
    #[serde(default)]
    rules: Vec<String>,
}

#[derive(Deserialize)]
struct LintFile {
    name: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    deny: Option<String>,
    #[serde(default)]
    require: Option<String>,
    #[serde(default)]
    preceding: Option<String>,
}

// ───────────────────────── loading ───────────────────────────────────

impl Rules {
    /// Load rules.toml from both the user and project paths. Missing
    /// files are silently treated as empty. Parse errors return them
    /// alongside the (possibly partial) merged rules so the chat can
    /// surface them as warnings.
    pub fn load() -> (Self, Vec<String>) {
        let mut warnings: Vec<String> = Vec::new();
        let mut user = RulesFile::default();
        let mut user_path: Option<PathBuf> = None;
        let mut project = RulesFile::default();
        let mut project_path: Option<PathBuf> = None;

        if let Some(p) = user_rules_path()
            && p.exists()
        {
            match std::fs::read_to_string(&p) {
                Ok(text) => match toml::from_str::<RulesFile>(&text) {
                    Ok(f) => {
                        user = f;
                        user_path = Some(p);
                    }
                    Err(e) => warnings.push(format!("user rules.toml: {e}")),
                },
                Err(e) => warnings.push(format!("user rules.toml: {e}")),
            }
        }

        if let Some(p) = find_project_rules() {
            match std::fs::read_to_string(&p) {
                Ok(text) => match toml::from_str::<RulesFile>(&text) {
                    Ok(f) => {
                        project = f;
                        project_path = Some(p);
                    }
                    Err(e) => warnings.push(format!("project rules.toml: {e}")),
                },
                Err(e) => warnings.push(format!("project rules.toml: {e}")),
            }
        }

        let mut rules = Rules::default();

        // Merge sections — concat user → project, dedup case-sensitive.
        push_section(&mut rules.sections, "agent_use", user.agent_use.clone());
        push_section(&mut rules.sections, "agent_use", project.agent_use.clone());
        if let Some(map) = user.code.as_ref() {
            for (k, v) in map {
                let key = format!("code.{k}");
                push_section(&mut rules.sections, &key, Some(v.clone()));
            }
        }
        if let Some(map) = project.code.as_ref() {
            for (k, v) in map {
                let key = format!("code.{k}");
                push_section(&mut rules.sections, &key, Some(v.clone()));
            }
        }
        for entries in rules.sections.values_mut() {
            dedup_in_place(entries);
        }

        // Compile lints — user first, then project. Bad regexes are
        // skipped with a warning so one broken rule doesn't disable
        // the rest.
        for raw in user.lints.into_iter().chain(project.lints.into_iter()) {
            match LintRule::compile(raw) {
                Ok(l) => rules.lints.push(l),
                Err(e) => warnings.push(e),
            }
        }

        if let Some(p) = user_path {
            rules.sources.push(p);
        }
        if let Some(p) = project_path {
            rules.sources.push(p);
        }
        (rules, warnings)
    }

    /// Render every text rule as a single string suitable for
    /// prepending to an agent's system prompt. Used by Phase D/E
    /// when the coder loop dispatches to the planner / coder /
    /// reviewer roles.
    #[allow(dead_code)]
    pub fn system_prompt(&self) -> String {
        if self.sections.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        out.push_str("[kludge rules — observe these for every change]\n");
        for (section, rules) in &self.sections {
            if rules.is_empty() {
                continue;
            }
            out.push_str(&format!("\n## {section}\n"));
            for rule in rules {
                out.push_str(&format!("- {rule}\n"));
            }
        }
        out
    }

    /// Number of distinct text-rule entries across every section.
    pub fn rule_count(&self) -> usize {
        self.sections.values().map(|v| v.len()).sum()
    }

    /// Run every applicable lint over a single file. `path` is treated
    /// as repo-relative for glob matching.
    pub fn lint_file(&self, path: &str, content: &str) -> Vec<Finding> {
        let mut findings = Vec::new();
        let lines: Vec<&str> = content.lines().collect();
        for lint in &self.lints {
            if !lint.matches_path(path) {
                continue;
            }
            for (idx, line) in lines.iter().enumerate() {
                if let Some(re) = lint.deny.as_ref()
                    && re.is_match(line)
                {
                    findings.push(Finding {
                        rule: lint.name.clone(),
                        severity: lint.severity,
                        path: path.to_string(),
                        line: idx + 1,
                        message: lint.message.clone(),
                    });
                }
                if let Some(re) = lint.require.as_ref()
                    && re.is_match(line)
                {
                    let prev_ok = match (&lint.preceding, idx) {
                        (None, _) => true,
                        (Some(_), 0) => false,
                        (Some(prec), _) => prec.is_match(lines[idx - 1]),
                    };
                    if !prev_ok {
                        findings.push(Finding {
                            rule: lint.name.clone(),
                            severity: lint.severity,
                            path: path.to_string(),
                            line: idx + 1,
                            message: lint.message.clone(),
                        });
                    }
                }
            }
        }
        findings
    }
}

impl LintRule {
    fn compile(raw: LintFile) -> Result<Self, String> {
        let severity = match raw.severity.as_deref() {
            Some("info") => Severity::Info,
            Some("warn") | Some("warning") | None => Severity::Warn,
            Some("block") | Some("error") => Severity::Block,
            Some(other) => {
                return Err(format!(
                    "lint `{}`: unknown severity {other:?} (info/warn/block)",
                    raw.name
                ));
            }
        };
        let mut paths = GlobSetBuilder::new();
        let mut exclude = GlobSetBuilder::new();
        for p in &raw.paths {
            paths.add(Glob::new(p).map_err(|e| format!("lint `{}`: {}", raw.name, e))?);
        }
        for p in &raw.exclude {
            exclude.add(Glob::new(p).map_err(|e| format!("lint `{}`: {}", raw.name, e))?);
        }
        let paths = paths.build().map_err(|e| format!("lint `{}`: {e}", raw.name))?;
        let exclude = exclude
            .build()
            .map_err(|e| format!("lint `{}`: {e}", raw.name))?;
        let deny = raw
            .deny
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| format!("lint `{}` deny: {e}", raw.name))?;
        let require = raw
            .require
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| format!("lint `{}` require: {e}", raw.name))?;
        let preceding = raw
            .preceding
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| format!("lint `{}` preceding: {e}", raw.name))?;
        Ok(LintRule {
            name: raw.name,
            message: raw.message,
            severity,
            paths,
            exclude,
            deny,
            require,
            preceding,
        })
    }

    fn matches_path(&self, path: &str) -> bool {
        if !self.paths.is_empty() && !self.paths.is_match(path) {
            return false;
        }
        if !self.exclude.is_empty() && self.exclude.is_match(path) {
            return false;
        }
        true
    }
}

// ───────────────────────── helpers ───────────────────────────────────

fn user_rules_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("KLUDGE_RULES_PATH") {
        return Some(PathBuf::from(p));
    }
    Some(dirs::home_dir()?.join(".kludge").join("rules.toml"))
}

fn find_project_rules() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let mut dir: &Path = cwd.as_path();
    loop {
        let candidate = dir.join(".kludge").join("rules.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => return None,
        }
    }
}

fn push_section(
    out: &mut BTreeMap<String, Vec<String>>,
    key: &str,
    section: Option<RuleSection>,
) {
    let Some(section) = section else { return };
    if section.rules.is_empty() {
        return;
    }
    out.entry(key.to_string())
        .or_insert_with(Vec::new)
        .extend(section.rules.into_iter());
}

fn dedup_in_place(v: &mut Vec<String>) {
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    v.retain(|s| seen.insert(s.clone()));
}
