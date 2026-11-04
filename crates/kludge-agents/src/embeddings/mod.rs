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
//!
//! The bundled backend holds its model in a [`lazy::LazyModel`]: nothing
//! is loaded at construction, the first `embed()` loads it, and
//! [`EmbeddingClient::spawn_idle_reaper`] drops it again after
//! `[router.embeddings] idle_unload_minutes`. Callers that must never
//! wait on a load — anything under the chat lock, the help modal — use
//! [`EmbeddingClient::is_resident`] / [`EmbeddingClient::begin_load`] /
//! [`EmbeddingClient::embed_if_resident`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use kludge_config::{
    AgentConfig, Config, EmbeddingBackend, EmbeddingsConfig, NetworkConfig,
    OpenAiCompatEmbedConfig,
};

use super::router::{MatchInput, RoutingDecision};

#[cfg(feature = "bundled-embeddings")]
mod bundled;
pub mod lazy;

pub use lazy::{ModelState, NOT_RESIDENT};

/// Status line shown while an in-process model is loading.
pub const LOADING_STATUS: &str = "embeddings: loading model...";

/// How often the idle reaper checks the model.
pub const IDLE_REAPER_TICK: Duration = Duration::from_secs(30);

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
    /// An in-process model, loaded on first use: the bundled ONNX model,
    /// or the test double from [`EmbeddingClient::with_fake_model`].
    Local(Arc<lazy::LazyModel>),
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
                    // Only the cheap file check here — the model itself
                    // loads on the first embed.
                    match bundled::validate(&cfg.bundled, &cfg.model) {
                        Ok(dir) => Backend::Local(lazy::LazyModel::new(
                            format!("bundled model {}", cfg.model),
                            bundled::loader(dir, cfg.bundled.sha256.clone(), cfg.threads),
                            idle_from_minutes(cfg.idle_unload_minutes),
                        )),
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

    /// [`Self::with_fake_model`] whose load finishes only when the
    /// returned gate opens: a test holds the load in flight while it
    /// checks that nothing waits for it, instead of racing a delay.
    #[doc(hidden)]
    pub fn with_gated_fake_model(idle: Duration) -> (Self, lazy::LoadGate) {
        let gate = lazy::LoadGate::default();
        let client = Self {
            cfg: EmbeddingsConfig::default(),
            backend: Backend::Local(lazy::LazyModel::new(
                "fake model",
                lazy::gated_loader(gate.clone(), 16),
                idle,
            )),
        };
        (client, gate)
    }

    /// A client over a test-double model that "loads" in `load_delay`
    /// and unloads after `idle` (`ZERO` = never). For tests in any crate
    /// that need the lazy-load behaviour without the real ONNX files.
    #[doc(hidden)]
    pub fn with_fake_model(load_delay: Duration, idle: Duration) -> Self {
        Self {
            cfg: EmbeddingsConfig::default(),
            backend: Backend::Local(lazy::LazyModel::new(
                "fake model",
                lazy::fake_loader(load_delay, 16),
                idle,
            )),
        }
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

    /// Which vectors this client makes: `<backend>:<model>`. Two clients
    /// with the same id make comparable vectors (a cache key's half).
    pub fn model_id(&self) -> String {
        format!("{}:{}", self.backend_label(), self.cfg.model)
    }

    /// Short backend name for status output.
    pub fn backend_label(&self) -> &'static str {
        match &self.backend {
            Backend::Ollama(_) => "ollama",
            Backend::OpenAi(_) => "openai_compat",
            Backend::Local(_) => "bundled",
            Backend::Disabled(_) => "disabled",
        }
    }

    /// Where the in-process model is; `NoModel` for HTTP backends and
    /// for a disabled backend.
    pub fn model_state(&self) -> ModelState {
        match &self.backend {
            Backend::Local(m) => m.state(),
            _ => ModelState::NoModel,
        }
    }

    /// True when an embed would run without loading a model first: an
    /// HTTP backend, or an in-process model already in memory. False
    /// when disabled.
    pub fn is_resident(&self) -> bool {
        match &self.backend {
            Backend::Ollama(_) | Backend::OpenAi(_) => true,
            Backend::Local(m) => m.state() == ModelState::Resident,
            Backend::Disabled(_) => false,
        }
    }

    /// Why no embed can succeed right now: the disabled backend's
    /// message (missing model files name `kludge fetch-models`), or the
    /// in-process model's failed load. `None` when embeds can run.
    pub fn unavailable_reason(&self) -> Option<String> {
        match &self.backend {
            Backend::Disabled(msg) => Some(msg.clone()),
            Backend::Local(m) => m.failure(),
            _ => None,
        }
    }

    /// True while an in-process model is loading.
    pub fn is_loading(&self) -> bool {
        self.model_state() == ModelState::Loading
    }

    /// Time since the in-process model was last used; `None` without one.
    pub fn last_used_age(&self) -> Option<Duration> {
        match &self.backend {
            Backend::Local(m) => Some(m.last_used_age()),
            _ => None,
        }
    }

    /// Completed model loads so far (0 for HTTP backends). For tests.
    pub fn load_count(&self) -> u32 {
        match &self.backend {
            Backend::Local(m) => m.load_count(),
            _ => 0,
        }
    }

    /// Start loading the in-process model in the background if it isn't
    /// loaded or loading, and report where it stands. Never blocks —
    /// this is what code under the chat lock calls instead of `embed`.
    pub fn begin_load(&self) -> ModelState {
        match &self.backend {
            Backend::Local(m) => m.begin_load(),
            _ => ModelState::NoModel,
        }
    }

    /// Drop the in-process model if it has been idle past its limit as of
    /// `now`. Returns true when it unloaded. The reaper calls this; tests
    /// pass a future `now` instead of waiting.
    pub fn unload_if_idle(&self, now: Instant) -> bool {
        match &self.backend {
            Backend::Local(m) => m.unload_if_idle(now),
            _ => false,
        }
    }

    /// Check for an idle model every `tick` on `rt` and unload it. A no-op
    /// for backends without a model; stops once the client is dropped.
    pub fn spawn_idle_reaper(self: &Arc<Self>, rt: &tokio::runtime::Handle, tick: Duration) {
        if !matches!(self.backend, Backend::Local(_)) {
            return;
        }
        let weak = Arc::downgrade(self);
        rt.spawn(async move {
            let mut iv = tokio::time::interval(tick);
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                iv.tick().await;
                let Some(client) = weak.upgrade() else { return };
                client.unload_if_idle(Instant::now());
            }
        });
    }

    /// Embed `text`, loading the in-process model first if it isn't
    /// resident. Waits for that load — call it from a worker, never from
    /// code holding the chat lock.
    pub async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        match &self.backend {
            Backend::Ollama(b) => b.embed(text).await,
            Backend::OpenAi(b) => b.embed(text).await,
            Backend::Local(m) => m.embed(text).await,
            Backend::Disabled(msg) => Err(msg.clone()),
        }
    }

    /// Embed only if that needs no model load; otherwise
    /// `Err(NOT_RESIDENT)`. HTTP backends always embed.
    pub async fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        match &self.backend {
            Backend::Local(m) => m.embed_if_resident(text).await,
            _ => self.embed(text).await,
        }
    }
}

#[cfg(feature = "bundled-embeddings")]
fn idle_from_minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes.saturating_mul(60))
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

/// Cheap to clone: clones share the client and the agent-vector cache,
/// so a clone can route on a worker thread and warm the cache for all.
#[derive(Clone)]
pub struct EmbeddingsRouter {
    client: Arc<EmbeddingClient>,
    cache: Arc<Mutex<BTreeMap<String, Vec<f32>>>>,
    top_k: usize,
    /// The last prompt routed and its vector, so the turn's retrieval
    /// reuses it instead of embedding the same text again.
    last_prompt: Arc<Mutex<Option<(String, Vec<f32>)>>>,
}

impl EmbeddingsRouter {
    pub fn new(cfg: EmbeddingsConfig) -> Self {
        let top_k = cfg.top_k.max(1);
        let client = Arc::new(EmbeddingClient::new(cfg));
        Self {
            client,
            cache: Arc::new(Mutex::new(BTreeMap::new())),
            top_k,
            last_prompt: Arc::new(Mutex::new(None)),
        }
    }

    /// Build a router around an existing client, so several consumers
    /// can share one loaded model instead of each loading their own.
    pub fn from_client(client: Arc<EmbeddingClient>, top_k: usize) -> Self {
        Self {
            client,
            cache: Arc::new(Mutex::new(BTreeMap::new())),
            top_k: top_k.max(1),
            last_prompt: Arc::new(Mutex::new(None)),
        }
    }

    /// The vector [`Self::route`] made for `text`, when it was the last
    /// prompt routed (`None` otherwise).
    pub fn prompt_vector(&self, text: &str) -> Option<Vec<f32>> {
        let last = self.last_prompt.lock().unwrap_or_else(|e| e.into_inner());
        last.as_ref().filter(|(t, _)| t == text).map(|(_, v)| v.clone())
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
        *self.last_prompt.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((input.prompt.to_string(), prompt_embed.clone()));

        for agent in &config.agents {
            let needs = !self
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&agent.name);
            if needs {
                // Never hold the cache lock across the await.
                let text = agent_text(agent);
                let emb = self.client.embed(&text).await.ok()?;
                self.cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(agent.name.clone(), emb);
            }
        }

        let mut scored: Vec<(String, f32)> = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            config
                .agents
                .iter()
                .filter_map(|a| {
                    cache
                        .get(&a.name)
                        .map(|e| (a.name.clone(), cosine(&prompt_embed, e) * a.weight))
                })
                .collect()
        };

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

/// The code index's view of an [`EmbeddingClient`]: blocking embeds on
/// `rt` (the index runs on workers, never on a runtime thread).
pub struct KgEmbedder {
    client: Arc<EmbeddingClient>,
    rt: tokio::runtime::Handle,
}

impl KgEmbedder {
    /// `client`, blocking through `rt`.
    pub fn new(client: Arc<EmbeddingClient>, rt: tokio::runtime::Handle) -> Self {
        Self { client, rt }
    }

    /// [`KgEmbedder::new`] as the trait object `kludge_kg::Index::new`
    /// takes.
    pub fn shared(
        client: Arc<EmbeddingClient>,
        rt: tokio::runtime::Handle,
    ) -> Arc<dyn kludge_kg::Embedder> {
        Arc::new(Self::new(client, rt))
    }

    /// The client underneath.
    pub fn client(&self) -> &Arc<EmbeddingClient> {
        &self.client
    }
}

impl kludge_kg::Embedder for KgEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let client = self.client.clone();
        let text = text.to_string();
        self.rt.block_on(async move { client.embed(&text).await })
    }

    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        let client = self.client.clone();
        let text = text.to_string();
        self.rt
            .block_on(async move { client.embed_if_resident(&text).await })
    }

    fn is_resident(&self) -> bool {
        self.client.is_resident()
    }

    fn unavailable_reason(&self) -> Option<String> {
        self.client.unavailable_reason()
    }
}
