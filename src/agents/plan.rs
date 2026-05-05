//! Phase 3 — plan extraction.
//!
//! Agents are encouraged to emit a `<plan>{...}</plan>` JSON block at the
//! end of their response. We parse that strictly first; if missing, we
//! fall back to a tiny heuristic that recognises numbered/bulleted lists
//! so plain prose answers can still surface a card.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<PlanStep>,
    #[serde(default)]
    pub touches: Vec<PathBuf>,
    #[serde(default)]
    pub risks: Vec<String>,
    #[serde(default)]
    pub confidence: f32,
    #[serde(skip)]
    pub author: String,
    #[serde(skip)]
    pub source: PlanSource,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanSource {
    #[default]
    Json,
    Heuristic,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanStep {
    #[serde(default)]
    pub kind: StepKind,
    #[serde(default)]
    pub target: Option<PathBuf>,
    #[serde(default)]
    pub description: String,
    /// For [`StepKind::Run`] / [`StepKind::Test`] — the shell command to
    /// execute via `sh -c`.
    #[serde(default)]
    pub command: Option<String>,
    /// For [`StepKind::Edit`] — the new full content of the target file.
    /// (Patch / range support deferred.)
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    Read,
    Edit,
    Run,
    Test,
    Question,
    Other,
}

impl Default for StepKind {
    fn default() -> Self {
        Self::Other
    }
}

impl StepKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Run => "run",
            Self::Test => "test",
            Self::Question => "question",
            Self::Other => "other",
        }
    }

    fn parse(token: &str) -> Self {
        match token.to_ascii_lowercase().as_str() {
            "read" => Self::Read,
            "edit" | "patch" | "write" => Self::Edit,
            "run" | "exec" | "shell" => Self::Run,
            "test" => Self::Test,
            "question" | "ask" | "?" => Self::Question,
            _ => Self::Other,
        }
    }
}

/// Try to pull a `Plan` out of an agent's accumulated response.
pub fn extract_plan(body: &str, author: &str) -> Option<Plan> {
    if let Some(plan) = extract_json_block(body, author) {
        return Some(plan);
    }
    extract_heuristic(body, author)
}

fn extract_json_block(body: &str, author: &str) -> Option<Plan> {
    let lower = body.to_ascii_lowercase();
    let start_tag = "<plan>";
    let end_tag = "</plan>";
    let start = lower.find(start_tag)?;
    let end = lower[start + start_tag.len()..].find(end_tag)?;
    let inner_start = start + start_tag.len();
    let inner_end = inner_start + end;
    let raw = body.get(inner_start..inner_end)?.trim();
    let mut plan: Plan = serde_json::from_str(raw).ok()?;
    plan.author = author.to_string();
    plan.source = PlanSource::Json;
    Some(plan)
}

fn extract_heuristic(body: &str, author: &str) -> Option<Plan> {
    let mut steps: Vec<PlanStep> = Vec::new();
    let mut summary: Option<String> = None;
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = strip_step_marker(line) {
            let (kind, target, description) = parse_step_body(rest);
            steps.push(PlanStep {
                kind,
                target,
                description,
                command: None,
                content: None,
            });
        } else if summary.is_none() {
            // First non-bullet, non-empty line becomes the summary.
            summary = Some(line.to_string());
        }
    }
    if steps.is_empty() {
        return None;
    }
    let touches = collect_touches(&steps);
    Some(Plan {
        summary: summary.unwrap_or_default(),
        steps,
        touches,
        risks: Vec::new(),
        confidence: 0.0,
        author: author.to_string(),
        source: PlanSource::Heuristic,
    })
}

fn strip_step_marker(line: &str) -> Option<&str> {
    let s = line.trim_start();
    if let Some(rest) = s.strip_prefix("- ") {
        return Some(rest);
    }
    if let Some(rest) = s.strip_prefix("* ") {
        return Some(rest);
    }
    if let Some(rest) = s.strip_prefix("• ") {
        return Some(rest);
    }
    // numbered: "1." or "12)" etc.
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    if i >= bytes.len() {
        return None;
    }
    let sep = bytes[i];
    if sep != b'.' && sep != b')' {
        return None;
    }
    let rest = &s[i + 1..];
    if !rest.starts_with(' ') {
        return None;
    }
    Some(rest.trim_start())
}

fn parse_step_body(rest: &str) -> (StepKind, Option<PathBuf>, String) {
    // Optional leading `[kind]` or `[kind path]` tag.
    if let Some(end) = rest.strip_prefix('[').and_then(|r| r.find(']').map(|e| e + 1)) {
        let tag = &rest[1..end - 1];
        let after = rest[end..].trim_start();
        let mut tag_parts = tag.splitn(2, char::is_whitespace);
        let kind_token = tag_parts.next().unwrap_or("");
        let kind = StepKind::parse(kind_token);
        let target = tag_parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        return (kind, target, after.to_string());
    }
    (StepKind::Other, None, rest.to_string())
}

fn collect_touches(steps: &[PlanStep]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for s in steps {
        if let Some(t) = &s.target
            && !out.iter().any(|p| p == t)
        {
            out.push(t.clone());
        }
    }
    out
}
