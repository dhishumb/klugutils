//! Embedding client + Phase-5 router.
//!
//! `EmbeddingClient` is a thin facade over a backend (Ollama, OpenAI-compat,
//! bundled ONNX, or disabled), chosen at construction time from
//! `EmbeddingsConfig.backend`. Consumers hold an `Arc<EmbeddingClient>` and
//! see a single async `embed(text)` method — backend differences stay
//! internal so call sites (chat / index / notes) don't need to change when
//! we add or swap providers.
//!
//! Failure modes degrade rather than crash: missing model files / unset API
//! keys / unreachable endpoints select `Backend::Disabled` with a message
//! the next `embed()` call returns. Callers that want to short-circuit
//! before issuing a query can check `is_enabled()`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use kludge_config::{
    AgentConfig, Config, EmbeddingBackend, EmbeddingsConfig, NetworkConfig,
    OpenAiCompatEmbedConfig,
};

use super::router::{MatchInput, RoutingDecision};

#[cfg(feature = "bundled-embeddings")]
mod bundled;

/// Pluggable embedder. Cheap to clone — backends either hold an
/// `Arc`-wrapped `reqwest::Client` (its connection pool is internally
/// shared) or an `Arc`-wrapped local model handle.
#[derive(Clone)]
pub struct EmbeddingClient {
    cfg: EmbeddingsConfig,
    backend: Backend,
}

#[derive(Clone)]
enum Backend {
    Ollama(OllamaBackend),
    OpenAi(OpenAiCompatBackend),
    #[cfg(feature = "bundled-embeddings")]
    Bundled(bundled::BundledBackend),
    /// Backend deliberately off, or initialization failed (e.g. missing
    /// model files / unknown auth header / `bundled` selected without
    /// the feature). String is surfaced verbatim from `embed()`.
    Disabled(String),
}

impl EmbeddingClient {
    pub fn new(cfg: EmbeddingsConfig) -> Self {
        Self::new_with_network(cfg, &NetworkConfig::default())
    }

    /// Construct with an explicit top-level network config so per-embedder
    /// overrides can be applied on top. App-shell glue uses this when
    /// `Config.network` is non-default; today's call sites use
    /// `EmbeddingClient::new` which passes an empty `NetworkConfig`.
    pub fn new_with_network(cfg: EmbeddingsConfig, top_network: &NetworkConfig) -> Self {
        let effective_net = top_network.overlay(&cfg.network);
        let backend = match cfg.backend {
            EmbeddingBackend::Ollama => match build_http(&effective_net, cfg.timeout_ms) {
                Ok(client) => Backend::Ollama(OllamaBackend {
                    endpoint: cfg.endpoint.clone(),
                    model: cfg.model.clone(),
                    client,
                    extra_headers: effective_net.resolved_headers(),
                }),
                Err(e) => Backend::Disabled(format!("ollama embedder init: {e}")),
            },
            EmbeddingBackend::OpenaiCompat => match OpenAiCompatBackend::build(
                &cfg.openai_compat,
                &cfg.model,
                &effective_net,
                cfg.timeout_ms,
            ) {
                Ok(b) => Backend::OpenAi(b),
                Err(e) => Backend::Disabled(format!("openai-compat embedder init: {e}")),
            },
            EmbeddingBackend::Bundled => {
                #[cfg(feature = "bundled-embeddings")]
                {
                    match bundled::BundledBackend::build(&cfg.bundled, &cfg.model) {
                        Ok(b) => Backend::Bundled(b),
                        Err(e) => Backend::Disabled(format!("bundled embedder init: {e}")),
                    }
                }
                #[cfg(not(feature = "bundled-embeddings"))]
                {
                    Backend::Disabled(
                        "bundled embedder selected but the `bundled-embeddings` feature is not compiled in"
                            .into(),
                    )
                }
            }
            EmbeddingBackend::Disabled => Backend::Disabled("embeddings disabled by config".into()),
        };
        Self { cfg, backend }
    }

    #[allow(dead_code)]
    pub fn config(&self) -> &EmbeddingsConfig {
        &self.cfg
    }

    /// `false` when the backend is intentionally off or failed to
    /// initialize. Callers may use this to skip work (e.g. skip RAG
    /// augmentation) instead of issuing a query that's known to fail.
    pub fn is_enabled(&self) -> bool {
        !matches!(self.backend, Backend::Disabled(_))
    }

    pub async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        match &self.backend {
            Backend::Ollama(b) => b.embed(text).await,
            Backend::OpenAi(b) => b.embed(text).await,
            #[cfg(feature = "bundled-embeddings")]
            Backend::Bundled(b) => b.embed(text).await,
            Backend::Disabled(msg) => Err(msg.clone()),
        }
    }
}

/// Apply NetworkConfig knobs to a reqwest builder: timeout (per-embedder
/// overrides the request-level cfg), proxy, and corp CA bundle.
fn build_http(net: &NetworkConfig, default_timeout_ms: u64) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder();
    let timeout_ms = if net.timeout_ms != 0 {
        net.timeout_ms
    } else {
        default_timeout_ms.max(100)
    };
    b = b.timeout(Duration::from_millis(timeout_ms));
    if !net.proxy.is_empty() {
        let p = reqwest::Proxy::all(&net.proxy).map_err(|e| format!("proxy: {e}"))?;
        b = b.proxy(p);
    }
    if !net.ca_bundle.is_empty() {
        let pem = std::fs::read(&net.ca_bundle)
            .map_err(|e| format!("ca_bundle {}: {e}", net.ca_bundle))?;
        let cert =
            reqwest::Certificate::from_pem(&pem).map_err(|e| format!("ca_bundle parse: {e}"))?;
        b = b.add_root_certificate(cert);
    }
    b.build().map_err(|e| e.to_string())
}

#[derive(Clone)]
struct OllamaBackend {
    endpoint: String,
    model: String,
    client: reqwest::Client,
    extra_headers: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct OllamaEmbedResp {
    #[serde(default)]
    embedding: Vec<f32>,
}

impl OllamaBackend {
    async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let url = format!("{}/api/embeddings", self.endpoint.trim_end_matches('/'));
        let body = serde_json::json!({ "model": self.model, "prompt": text });
        let mut req = self.client.post(url).json(&body);
        for (k, v) in &self.extra_headers {
            req = req.header(k, v);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("embed status {}", resp.status()));
        }
        let parsed: OllamaEmbedResp = resp.json().await.map_err(|e| e.to_string())?;
        if parsed.embedding.is_empty() {
            return Err("empty embedding".into());
        }
        Ok(parsed.embedding)
    }
}

/// OpenAI-compatible HTTP embedder. Covers vanilla OpenAI, Azure OpenAI
/// (via APIM), Voyage, vLLM — anything that speaks `POST /embeddings`
/// (or `POST /deployments/<dep>/embeddings?api-version=...` for Azure)
/// with `{ "input": ..., "model": ... }` and replies with
/// `{ "data": [{ "embedding": [...] }] }`.
#[derive(Clone)]
struct OpenAiCompatBackend {
    /// Pre-built request URL — endpoint + (deployment path) + (api-version).
    url: String,
    model: String,
    auth_header_name: String,
    auth_header_value: String,
    extra_headers: BTreeMap<String, String>,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct OpenAiEmbedResp {
    #[serde(default)]
    data: Vec<OpenAiEmbedDatum>,
}

#[derive(Deserialize)]
struct OpenAiEmbedDatum {
    #[serde(default)]
    embedding: Vec<f32>,
}

impl OpenAiCompatBackend {
    fn build(
        cfg: &OpenAiCompatEmbedConfig,
        model: &str,
        net: &NetworkConfig,
        timeout_ms: u64,
    ) -> Result<Self, String> {
        if cfg.endpoint.is_empty() {
            return Err("openai_compat.endpoint is empty".into());
        }
        if model.is_empty() {
            return Err("embeddings.model is empty".into());
        }
        let base = cfg.endpoint.trim_end_matches('/');
        let mut url = if cfg.deployment.is_empty() {
            format!("{base}/embeddings")
        } else {
            format!("{base}/deployments/{}/embeddings", cfg.deployment)
        };
        if !cfg.api_version.is_empty() {
            url.push_str(&format!("?api-version={}", cfg.api_version));
        }

        let (auth_header_name, auth_header_value) = resolve_auth(cfg)?;
        let client = build_http(net, timeout_ms)?;

        Ok(Self {
            url,
            model: model.to_string(),
            auth_header_name,
            auth_header_value,
            extra_headers: net.resolved_headers(),
            client,
        })
    }

    async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let body = serde_json::json!({ "input": text, "model": self.model });
        let mut req = self.client.post(&self.url).json(&body);
        if !self.auth_header_name.is_empty() {
            req = req.header(&self.auth_header_name, &self.auth_header_value);
        }
        for (k, v) in &self.extra_headers {
            req = req.header(k, v);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("embed status {}", resp.status()));
        }
        let parsed: OpenAiEmbedResp = resp.json().await.map_err(|e| e.to_string())?;
        let v = parsed
            .data
            .into_iter()
            .next()
            .map(|d| d.embedding)
            .unwrap_or_default();
        if v.is_empty() {
            return Err("empty embedding".into());
        }
        Ok(v)
    }
}

fn resolve_auth(cfg: &OpenAiCompatEmbedConfig) -> Result<(String, String), String> {
    let key = if !cfg.api_key_env.is_empty() {
        std::env::var(&cfg.api_key_env).unwrap_or_default()
    } else {
        cfg.api_key.clone()
    };
    if key.is_empty() {
        // No auth configured — still legal (e.g. local vLLM, internal
        // gateway with mTLS), but emit empty header values so the request
        // path skips the header insert.
        return Ok((String::new(), String::new()));
    }
    let (name, value) = match cfg.auth_header.as_str() {
        "" | "bearer" | "Bearer" => ("Authorization".into(), format!("Bearer {key}")),
        "api_key" | "api-key" => ("api-key".into(), key),
        other => return Err(format!("unknown auth_header `{other}`")),
    };
    Ok((name, value))
}

pub struct EmbeddingsRouter {
    client: Arc<EmbeddingClient>,
    cache: BTreeMap<String, Vec<f32>>,
    top_k: usize,
}

impl EmbeddingsRouter {
    pub fn new(cfg: EmbeddingsConfig) -> Self {
        let top_k = cfg.top_k.max(1);
        let client = Arc::new(EmbeddingClient::new(cfg));
        Self {
            client,
            cache: BTreeMap::new(),
            top_k,
        }
    }

    /// Build a router around an existing client, so several consumers
    /// can share one loaded model instead of each loading their own.
    pub fn from_client(client: Arc<EmbeddingClient>, top_k: usize) -> Self {
        Self {
            client,
            cache: BTreeMap::new(),
            top_k: top_k.max(1),
        }
    }

    #[allow(dead_code)]
    pub fn client(&self) -> Arc<EmbeddingClient> {
        self.client.clone()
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
        let prompt_embed = self.client.embed(input.prompt).await.ok()?;

        for agent in &config.agents {
            let needs = !self.cache.contains_key(&agent.name);
            if needs {
                let text = agent_text(agent);
                let emb = self.client.embed(&text).await.ok()?;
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
        let top_k = self.top_k;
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
            explanation: format!("embeddings | {detail}"),
        })
    }
}

fn agent_text(a: &AgentConfig) -> String {
    let roles = a.roles.join(", ");
    if a.description.is_empty() {
        if roles.is_empty() {
            format!("agent {}", a.name)
        } else {
            format!("agent {} | roles: {roles}", a.name)
        }
    } else {
        format!("agent {} | {} | roles: {roles}", a.name, a.description)
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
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
