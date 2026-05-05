//! Phase-5 embeddings router. Talks to a local Ollama HTTP endpoint to
//! embed (1) the user prompt and (2) each configured agent's description,
//! then ranks agents by cosine similarity. Cached per-agent so the
//! per-turn cost is one prompt embedding call.
//!
//! Any error or per-call timeout returns `None` so the caller falls back
//! to the rules router. Behind a config flag (`router.mode = "embeddings"`).

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use crate::config::{AgentConfig, Config, EmbeddingsConfig};

use super::router::{MatchInput, RoutingDecision};

pub struct EmbeddingsRouter {
    cfg: EmbeddingsConfig,
    client: reqwest::Client,
    cache: BTreeMap<String, Vec<f32>>,
}

#[derive(Deserialize)]
struct EmbedResp {
    #[serde(default)]
    embedding: Vec<f32>,
}

impl EmbeddingsRouter {
    pub fn new(cfg: EmbeddingsConfig) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(cfg.timeout_ms.max(100)))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            cfg,
            client,
            cache: BTreeMap::new(),
        }
    }

    /// Run a single routing decision. Returns `None` on any error so the
    /// caller falls back to rules.
    pub async fn route(
        &mut self,
        input: &MatchInput<'_>,
        config: &Config,
    ) -> Option<RoutingDecision> {
        if config.agents.is_empty() {
            return None;
        }
        let prompt_embed = self.embed(input.prompt).await.ok()?;

        // Ensure each agent has a cached embedding for its description.
        for agent in &config.agents {
            let text = agent_text(agent);
            let needs = self
                .cache
                .get(&agent.name)
                .map(|_| false)
                .unwrap_or(true);
            if needs {
                let emb = self.embed(&text).await.ok()?;
                self.cache.insert(agent.name.clone(), emb);
            }
        }

        let mut scored: Vec<(String, f32)> = config
            .agents
            .iter()
            .filter_map(|a| {
                self.cache
                    .get(&a.name)
                    .map(|e| (a.name.clone(), cosine(&prompt_embed, e) * a.weight))
            })
            .collect();

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let top_k = self.cfg.top_k.max(1);
        let primaries: Vec<String> = scored
            .iter()
            .take(top_k)
            .map(|(n, _)| n.clone())
            .collect();

        if primaries.is_empty() {
            return None;
        }

        let detail = scored
            .iter()
            .take(top_k)
            .map(|(n, s)| format!("{n}={s:.2}"))
            .collect::<Vec<_>>()
            .join(", ");
        Some(RoutingDecision {
            primaries,
            explanation: format!("embeddings · {detail}"),
        })
    }

    async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let url = format!(
            "{}/api/embeddings",
            self.cfg.endpoint.trim_end_matches('/')
        );
        let body = serde_json::json!({
            "model": self.cfg.model,
            "prompt": text,
        });
        let resp = self
            .client
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("embed status {}", resp.status()));
        }
        let parsed: EmbedResp = resp.json().await.map_err(|e| e.to_string())?;
        if parsed.embedding.is_empty() {
            return Err("empty embedding".into());
        }
        Ok(parsed.embedding)
    }
}

fn agent_text(a: &AgentConfig) -> String {
    let roles = a.roles.join(", ");
    if a.description.is_empty() {
        if roles.is_empty() {
            format!("agent {}", a.name)
        } else {
            format!("agent {} · roles: {roles}", a.name)
        }
    } else {
        format!("agent {} · {} · roles: {roles}", a.name, a.description)
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0f32;
    let mut na = 0f32;
    let mut nb = 0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let na = na.sqrt();
    let nb = nb.sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}
