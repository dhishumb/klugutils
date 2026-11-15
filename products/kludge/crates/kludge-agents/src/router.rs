//! Phase 2 — rules-based router.
//!
//! Each entry in `config.routes` is `<rule key> = [<agent>, ...]`. The
//! rule key is a comma-separated list of `<kind>:<value>` conditions; all
//! conditions must hold for the rule to match. Supported kinds:
//!
//! - `tab:<name>`       — matches `ChatContext.kind`.
//! - `ext:<ext>`        — matches any attachment file's extension.
//! - `contains:<word>`  — case-insensitive substring of the prompt.
//! - `role:<name>`      — matches if any agent in the rule's list has the
//!                        named role (placeholder; reserved for tighter
//!                        scoring once embeddings land).
//!
//! Rules are evaluated in `BTreeMap` order (i.e. lexicographic by key).
//! The first matching rule whose agent list contains any known agent
//! wins. If no rule matches, the router falls back to a role-based
//! heuristic; if that also misses, to `router.fallback` / the first
//! configured agent.

use tokio::runtime::Handle;

use kludge_config::{AgentConfig, Config};

use super::embeddings::EmbeddingsRouter;

#[derive(Clone, Debug)]
pub struct RoutingDecision {
    pub primaries: Vec<String>,
    pub explanation: String,
}

pub struct MatchInput<'a> {
    pub prompt: &'a str,
    pub tab_kind: Option<&'a str>,
    pub extensions: Vec<String>,
}

pub fn route(
    config: &Config,
    input: &MatchInput<'_>,
    embedder: Option<&mut EmbeddingsRouter>,
    rt: &Handle,
) -> RoutingDecision {
    if config.router.mode == "embeddings"
        && let Some(emb) = embedder
    {
        let fut = emb.route(input, config);
        if let Some(d) = rt.block_on(fut) {
            return d;
        }
        // Embeddings call failed or timed out — fall through to rules
        // with a hint in the explanation.
        let mut d = route_rules(config, input);
        d.explanation = format!("embeddings unavailable -> {}", d.explanation);
        return d;
    }
    if !matches!(config.router.mode.as_str(), "rules") {
        return fallback_decision(
            config,
            format!("router mode '{}' not implemented yet", config.router.mode),
        );
    }
    route_rules(config, input)
}

fn route_rules(config: &Config, input: &MatchInput<'_>) -> RoutingDecision {
    let prompt_lower = input.prompt.to_ascii_lowercase();

    for (rule, agents) in &config.routes {
        if !rule_matches(rule, &prompt_lower, input) {
            continue;
        }
        let valid: Vec<String> = agents
            .iter()
            .filter(|n| config.agent(n).is_some())
            .cloned()
            .collect();
        if !valid.is_empty() {
            return RoutingDecision {
                primaries: valid,
                explanation: format!("rule `{rule}`"),
            };
        }
    }

    if let Some(d) = role_tiebreak(config, &prompt_lower) {
        return d;
    }
    fallback_decision(config, "fallback".into())
}

fn rule_matches(key: &str, prompt_lower: &str, input: &MatchInput<'_>) -> bool {
    if key.trim().is_empty() {
        return false;
    }
    for cond in key.split(',') {
        let cond = cond.trim();
        if cond.is_empty() {
            return false;
        }
        let Some((k, v)) = cond.split_once(':') else {
            return false;
        };
        let v = v.trim();
        let ok = match k.trim() {
            "tab" => input.tab_kind.map(|t| t == v).unwrap_or(false),
            "ext" => input.extensions.iter().any(|e| e == v),
            "contains" => prompt_lower.contains(&v.to_ascii_lowercase()),
            "role" => true, // tag-only; agents are filtered later
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn role_tiebreak(config: &Config, prompt_lower: &str) -> Option<RoutingDecision> {
    let wants: &[&str] = if any_word(prompt_lower, &["fix", "bug", "refactor", "patch", "diff"]) {
        &["edit"]
    } else if any_word(
        prompt_lower,
        &["explain", "review", "design", "plan", "why", "how does"],
    ) {
        &["review", "plan", "long-context"]
    } else if any_word(prompt_lower, &["complete", "snippet", "autocomplete"]) {
        &["snippet", "completion"]
    } else if any_word(prompt_lower, &["test", "lint", "format", "rename"]) {
        &["edit", "fast"]
    } else {
        &[]
    };
    if wants.is_empty() {
        return None;
    }
    let mut matched: Vec<&AgentConfig> = config
        .agents
        .iter()
        .filter(|a| a.roles.iter().any(|r| wants.iter().any(|w| r == w)))
        .collect();
    if matched.is_empty() {
        return None;
    }
    matched.sort_by(|a, b| {
        b.weight
            .partial_cmp(&a.weight)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Some(RoutingDecision {
        primaries: matched.into_iter().map(|a| a.name.clone()).collect(),
        explanation: format!("role match {wants:?}"),
    })
}

fn fallback_decision(config: &Config, why: String) -> RoutingDecision {
    if let Some(name) = config.default_agent() {
        return RoutingDecision {
            primaries: vec![name],
            explanation: why,
        };
    }
    RoutingDecision {
        primaries: Vec::new(),
        explanation: format!("{why}; no agent available"),
    }
}

fn any_word(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}
