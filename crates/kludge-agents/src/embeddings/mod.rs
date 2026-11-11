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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use kludge_config::{
    AgentConfig, Config, EmbeddingBackend, EmbeddingsConfig, NetworkConfig,
    OpenAiCompatEmbedConfig,
};
use kludge_storage::vec_meta::{ActiveIdentity, VecIdentity};

use super::router::{MatchInput, RoutingDecision};

#[cfg(feature = "bundled-embeddings")]
mod bundled;
pub mod lazy;

pub use lazy::{Clock, ModelState, NOT_RESIDENT, system_clock};

/// Status line shown while an in-process model is loading.
pub const LOADING_STATUS: &str = "embeddings: loading model...";

/// How often the idle reaper checks the model.
pub const IDLE_REAPER_TICK: Duration = Duration::from_secs(30);

/// How often a client disabled for missing bundled model files looks for
/// them again (on use), so `kludge fetch-models` needs no restart.
pub const REVALIDATE_EVERY: Duration = Duration::from_secs(30);

/// Pluggable embedder: one per process, every consumer holding the same
/// `Arc`. The backend sits behind a lock so it can change under them -
/// [`EmbeddingClient::reconfigure`] on a config reload that changed
/// `[router.embeddings]`, and a bundled backend disabled for missing
/// files turning live once they appear - and every holder (tabs, the
/// chat, the index, the help corpus) reaches the current one. Methods
/// clone the backend out (an `Arc` / a `reqwest::Client`) and release the
/// lock before any wait.
pub struct EmbeddingClient {
    slot: Mutex<Slot>,
    clock: Clock,
    /// Bumped on every backend swap: a cache keyed to one backend (the
    /// router's agent vectors, a learned dimension) compares it.
    generation: AtomicU64,
}

struct Slot {
    cfg: EmbeddingsConfig,
    /// The top-level `[network]` the backend was built over.
    top_network: NetworkConfig,
    backend: Backend,
    /// The vectors' dimension: from the bundled model's `config.json` or
    /// the fake's, else learned from the first embed of this backend.
    dim: Option<usize>,
    /// A bundled backend disabled because its files were missing: when
    /// to look again.
    revalidate_at: Option<Instant>,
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

/// A built backend, its known dimension, and whether a failure is worth
/// looking at again (missing bundled files).
struct Built {
    backend: Backend,
    dim: Option<usize>,
    revalidate: bool,
}

fn build_backend(cfg: &EmbeddingsConfig, top_network: &NetworkConfig, clock: &Clock) -> Built {
    let effective_net = top_network.overlay(&cfg.network);
    let plain = |backend| Built {
        backend,
        dim: None,
        revalidate: false,
    };
    match cfg.backend {
        EmbeddingBackend::Ollama => plain(match build_http(&effective_net, cfg.timeout_ms) {
            Ok(client) => Backend::Ollama(OllamaBackend {
                endpoint: cfg.endpoint.clone(),
                model: cfg.model.clone(),
                client,
                extra_headers: effective_net.resolved_headers(),
            }),
            Err(e) => Backend::Disabled(format!("ollama embedder init: {e}")),
        }),
        EmbeddingBackend::OpenaiCompat => plain(
            match OpenAiCompatBackend::build(
                &cfg.openai_compat,
                &cfg.model,
                &effective_net,
                cfg.timeout_ms,
            ) {
                Ok(b) => Backend::OpenAi(b),
                Err(e) => Backend::Disabled(format!("openai-compat embedder init: {e}")),
            },
        ),
        EmbeddingBackend::Bundled => {
            #[cfg(feature = "bundled-embeddings")]
            {
                // Only the cheap file check here — the model itself
                // loads on the first embed.
                match bundled::validate(&cfg.bundled, &cfg.model) {
                    Ok(dir) => Built {
                        dim: bundled::model_dim(&dir),
                        backend: Backend::Local(lazy::LazyModel::with_clock(
                            format!("bundled model {}", cfg.model),
                            bundled::loader(dir, cfg.bundled.sha256.clone(), cfg.threads),
                            idle_from_minutes(cfg.idle_unload_minutes),
                            clock.clone(),
                        )),
                        revalidate: false,
                    },
                    Err(e) => Built {
                        backend: Backend::Disabled(format!("bundled embedder init: {e}")),
                        dim: None,
                        revalidate: true,
                    },
                }
            }
            #[cfg(not(feature = "bundled-embeddings"))]
            {
                let _ = clock;
                plain(Backend::Disabled(
                    "bundled embedder selected but the `bundled-embeddings` feature is not compiled in"
                        .into(),
                ))
            }
        }
        EmbeddingBackend::Disabled => {
            plain(Backend::Disabled("embeddings disabled by config".into()))
        }
    }
}

/// A config's identity for "did `[router.embeddings]` change": its JSON.
fn cfg_key(cfg: &EmbeddingsConfig, top: &NetworkConfig) -> String {
    format!(
        "{}\n{}",
        serde_json::to_string(cfg).unwrap_or_default(),
        serde_json::to_string(top).unwrap_or_default()
    )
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
        Self::new_with_clock(cfg, top_network, system_clock())
    }

    /// [`Self::new_with_network`] reading time from `clock` (tests move
    /// it instead of waiting out the revalidate / retry intervals).
    pub fn new_with_clock(
        cfg: EmbeddingsConfig,
        top_network: &NetworkConfig,
        clock: Clock,
    ) -> Self {
        let built = build_backend(&cfg, top_network, &clock);
        let revalidate_at = built.revalidate.then(|| clock() + REVALIDATE_EVERY);
        Self {
            slot: Mutex::new(Slot {
                cfg,
                top_network: top_network.clone(),
                backend: built.backend,
                dim: built.dim,
                revalidate_at,
            }),
            clock,
            generation: AtomicU64::new(0),
        }
    }

    fn over(cfg: EmbeddingsConfig, backend: Backend, dim: Option<usize>) -> Self {
        Self {
            slot: Mutex::new(Slot {
                cfg,
                top_network: NetworkConfig::default(),
                backend,
                dim,
                revalidate_at: None,
            }),
            clock: system_clock(),
            generation: AtomicU64::new(0),
        }
    }

    /// [`Self::with_fake_model`] whose load finishes only when the
    /// returned gate opens: a test holds the load in flight while it
    /// checks that nothing waits for it, instead of racing a delay.
    #[doc(hidden)]
    pub fn with_gated_fake_model(idle: Duration) -> (Self, lazy::LoadGate) {
        let gate = lazy::LoadGate::default();
        let client = Self::over(
            EmbeddingsConfig::default(),
            Backend::Local(lazy::LazyModel::new(
                "fake model",
                lazy::gated_loader(gate.clone(), 16),
                idle,
            )),
            Some(16),
        );
        (client, gate)
    }

    /// A client over a test-double model that "loads" in `load_delay`
    /// and unloads after `idle` (`ZERO` = never). For tests in any crate
    /// that need the lazy-load behaviour without the real ONNX files.
    #[doc(hidden)]
    pub fn with_fake_model(load_delay: Duration, idle: Duration) -> Self {
        Self::over(
            EmbeddingsConfig::default(),
            Backend::Local(lazy::LazyModel::new(
                "fake model",
                lazy::fake_loader(load_delay, 16),
                idle,
            )),
            Some(16),
        )
    }

    /// A fake model named `model` making `dims`-dim vectors (identity
    /// `bundled <model> (<dims>-dim)`): tests of the re-embed conversion.
    #[doc(hidden)]
    pub fn with_fake_model_named(model: &str, dims: usize) -> Self {
        let cfg = EmbeddingsConfig {
            model: model.to_string(),
            ..EmbeddingsConfig::default()
        };
        Self::over(
            cfg,
            Backend::Local(lazy::LazyModel::new(
                format!("fake model {model}"),
                lazy::fake_loader(Duration::ZERO, dims),
                Duration::ZERO,
            )),
            Some(dims),
        )
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The backend now (and its generation): a bundled backend disabled
    /// for missing files first looks for them again, at most every
    /// [`REVALIDATE_EVERY`] - a `stat` (and the model's small
    /// `config.json` once they are there).
    fn current(&self) -> (Backend, u64) {
        let mut s = self.lock();
        if let Some(at) = s.revalidate_at
            && (self.clock)() >= at
        {
            let built = build_backend(&s.cfg, &s.top_network, &self.clock);
            if built.revalidate {
                s.revalidate_at = Some((self.clock)() + REVALIDATE_EVERY);
                s.backend = built.backend;
            } else {
                s.revalidate_at = None;
                s.backend = built.backend;
                s.dim = built.dim;
                self.generation.fetch_add(1, Ordering::SeqCst);
                lazy::log("embeddings: the bundled model's files are there now");
            }
        }
        (s.backend.clone(), self.generation.load(Ordering::SeqCst))
    }

    /// Swap in a backend built from `cfg` when it differs from the one in
    /// use (a config reload changed `[router.embeddings]`). Returns
    /// whether it swapped. Cheap: a model-file `stat` or an HTTP client
    /// build, never a load; the old model is dropped once the embeds in
    /// flight on it finish.
    pub fn reconfigure(&self, cfg: &EmbeddingsConfig) -> bool {
        let mut s = self.lock();
        if cfg_key(cfg, &s.top_network) == cfg_key(&s.cfg, &s.top_network) {
            return false;
        }
        let built = build_backend(cfg, &s.top_network, &self.clock);
        s.cfg = cfg.clone();
        s.backend = built.backend;
        s.dim = built.dim;
        s.revalidate_at = built.revalidate.then(|| (self.clock)() + REVALIDATE_EVERY);
        self.generation.fetch_add(1, Ordering::SeqCst);
        lazy::log(&format!(
            "embeddings: reconfigured to {} {}",
            label_of(&s.backend),
            s.cfg.model
        ));
        true
    }

    /// Bumped on every backend swap ([`Self::reconfigure`], missing files
    /// turning up).
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// The `[router.embeddings]` this client was built from.
    pub fn config(&self) -> EmbeddingsConfig {
        self.lock().cfg.clone()
    }

    /// The configured model name.
    pub fn model(&self) -> String {
        self.lock().cfg.model.clone()
    }

    /// What this client's vectors are: backend, model and, once known,
    /// dimension. Never embeds.
    ///
    /// A disabled client names the backend it is configured for (bundled
    /// with its files missing is still `bundled`), so a store written by
    /// another model reads as a mismatch while the model is missing too.
    pub fn identity(&self) -> ActiveIdentity {
        let (backend, _) = self.current();
        let s = self.lock();
        let label = match (&backend, &s.cfg.backend) {
            (Backend::Disabled(_), EmbeddingBackend::Ollama) => "ollama",
            (Backend::Disabled(_), EmbeddingBackend::OpenaiCompat) => "openai_compat",
            (Backend::Disabled(_), EmbeddingBackend::Bundled) => "bundled",
            (b, _) => label_of(b),
        };
        ActiveIdentity {
            backend: label.to_string(),
            model: s.cfg.model.clone(),
            dim: s.dim,
        }
    }

    /// The `kludge server status` state word: `resident` / `unloaded` /
    /// `loading` / `failed: <why>` for an in-process model, `remote` for
    /// an HTTP backend, `disabled: <why>`.
    pub fn state_text(&self) -> String {
        match &self.current().0 {
            Backend::Disabled(why) => format!("disabled: {why}"),
            Backend::Ollama(_) | Backend::OpenAi(_) => "remote".to_string(),
            Backend::Local(m) => match m.state() {
                ModelState::Failed => {
                    format!("failed: {}", m.failure().unwrap_or_default())
                }
                ModelState::Resident => "resident".to_string(),
                ModelState::Loading => "loading".to_string(),
                ModelState::Unloaded | ModelState::NoModel => "unloaded".to_string(),
            },
        }
    }

    /// The identity to record beside vectors of `dim` this client just
    /// wrote.
    pub fn written(&self, dim: usize) -> VecIdentity {
        let id = self.identity();
        VecIdentity::new(id.backend, id.model, dim)
    }

    /// Learn the dimension from an embed of generation `generation`
    /// (ignored when the backend changed meanwhile).
    fn learn(&self, generation: u64, dim: usize) {
        let mut s = self.lock();
        if self.generation.load(Ordering::SeqCst) == generation && dim > 0 {
            s.dim = Some(dim);
        }
    }

    /// `false` when the backend is intentionally off or failed to
    /// initialize. Callers may use this to skip work (e.g. skip RAG
    /// augmentation) instead of issuing a query that's known to fail.
    pub fn is_enabled(&self) -> bool {
        !matches!(self.current().0, Backend::Disabled(_))
    }

    /// Which vectors this client makes: `<backend>:<model>`. Two clients
    /// with the same id make comparable vectors (a cache key's half).
    pub fn model_id(&self) -> String {
        let id = self.identity();
        format!("{}:{}", id.backend, id.model)
    }

    /// Short backend name for status output.
    pub fn backend_label(&self) -> &'static str {
        label_of(&self.current().0)
    }

    /// Where the in-process model is; `NoModel` for HTTP backends and
    /// for a disabled backend.
    pub fn model_state(&self) -> ModelState {
        match &self.current().0 {
            Backend::Local(m) => m.state(),
            _ => ModelState::NoModel,
        }
    }

    /// True when an embed would run without loading a model first: an
    /// HTTP backend, or an in-process model already in memory. False
    /// when disabled.
    pub fn is_resident(&self) -> bool {
        match &self.current().0 {
            Backend::Ollama(_) | Backend::OpenAi(_) => true,
            Backend::Local(m) => m.state() == ModelState::Resident,
            Backend::Disabled(_) => false,
        }
    }

    /// Why no embed can succeed right now: the disabled backend's
    /// message (missing model files name `kludge fetch-models`), or the
    /// in-process model's failed load. `None` when embeds can run.
    pub fn unavailable_reason(&self) -> Option<String> {
        match &self.current().0 {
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
        match &self.current().0 {
            Backend::Local(m) => Some(m.last_used_age()),
            _ => None,
        }
    }

    /// Completed model loads so far (0 for HTTP backends). For tests.
    pub fn load_count(&self) -> u32 {
        match &self.current().0 {
            Backend::Local(m) => m.load_count(),
            _ => 0,
        }
    }

    /// Start loading the in-process model in the background if it isn't
    /// loaded or loading, and report where it stands. Never blocks —
    /// this is what code under the chat lock calls instead of `embed`.
    pub fn begin_load(&self) -> ModelState {
        match &self.current().0 {
            Backend::Local(m) => m.begin_load(),
            _ => ModelState::NoModel,
        }
    }

    /// Drop the in-process model if it has been idle past its limit as of
    /// `now`. Returns true when it unloaded. The reaper calls this; tests
    /// pass a future `now` instead of waiting.
    pub fn unload_if_idle(&self, now: Instant) -> bool {
        match &self.lock().backend {
            Backend::Local(m) => m.unload_if_idle(now),
            _ => false,
        }
    }

    /// Check for an idle model every `tick` on `rt` and unload it (a
    /// no-op while the backend holds no model: it may swap to one);
    /// stops once the client is dropped.
    pub fn spawn_idle_reaper(self: &Arc<Self>, rt: &tokio::runtime::Handle, tick: Duration) {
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
        let (backend, generation) = self.current();
        let v = match &backend {
            Backend::Ollama(b) => b.embed(text).await,
            Backend::OpenAi(b) => b.embed(text).await,
            Backend::Local(m) => m.embed(text).await,
            Backend::Disabled(msg) => Err(msg.clone()),
        }?;
        self.learn(generation, v.len());
        Ok(v)
    }

    /// Embed only if that needs no model load; otherwise
    /// `Err(NOT_RESIDENT)`. HTTP backends always embed.
    pub async fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        let (backend, generation) = self.current();
        match &backend {
            Backend::Local(m) => {
                let v = m.embed_if_resident(text).await?;
                self.learn(generation, v.len());
                Ok(v)
            }
            _ => self.embed(text).await,
        }
    }
}

fn label_of(b: &Backend) -> &'static str {
    match b {
        Backend::Ollama(_) => "ollama",
        Backend::OpenAi(_) => "openai_compat",
        Backend::Local(_) => "bundled",
        Backend::Disabled(_) => "disabled",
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

/// `e` and each error in its `source` chain, joined by `: ` (a source
/// whose text the line already holds is skipped): `error sending request
/// for url (..): operation timed out` - reqwest's top line alone never
/// says why.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        let t = s.to_string();
        if !t.is_empty() && !out.contains(&t) {
            out.push_str(": ");
            out.push_str(&t);
        }
        src = s.source();
    }
    out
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
        let resp = req.send().await.map_err(|e| error_chain(&e))?;
        if !resp.status().is_success() {
            return Err(format!("embed status {}", resp.status()));
        }
        let parsed: OllamaEmbedResp = resp.json().await.map_err(|e| error_chain(&e))?;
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
        let resp = req.send().await.map_err(|e| error_chain(&e))?;
        if !resp.status().is_success() {
            return Err(format!("embed status {}", resp.status()));
        }
        let parsed: OpenAiEmbedResp = resp.json().await.map_err(|e| error_chain(&e))?;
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
        // The agents' vectors are the backend's: keyed by its generation,
        // so a reconfigured embedder never scores against old vectors.
        let generation = self.client.generation();
        let key = |name: &str| format!("{generation}\0{name}");
        let prompt_embed = self.client.embed(input.prompt).await.ok()?;
        *self.last_prompt.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((input.prompt.to_string(), prompt_embed.clone()));

        for agent in &config.agents {
            let needs = !self
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&key(&agent.name));
            if needs {
                // Never hold the cache lock across the await.
                let text = agent_text(agent);
                let emb = self.client.embed(&text).await.ok()?;
                let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.retain(|k, _| k.starts_with(&format!("{generation}\0")));
                cache.insert(key(&agent.name), emb);
            }
        }

        let mut scored: Vec<(String, f32)> = {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            config
                .agents
                .iter()
                .filter_map(|a| {
                    cache
                        .get(&key(&a.name))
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
    fn name(&self) -> Option<(String, String)> {
        let id = self.client.identity();
        Some((id.backend, id.model))
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    /// An error chain joins every source; one a line already holds is
    /// not repeated.
    #[test]
    fn the_error_chain_names_every_source() {
        #[derive(Debug)]
        struct E(&'static str, Option<Box<E>>);
        impl std::fmt::Display for E {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for E {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.1.as_deref().map(|e| e as _)
            }
        }
        let e = E(
            "error sending request for url (http://x/api/embeddings)",
            Some(Box::new(E(
                "client error (SendRequest)",
                Some(Box::new(E("operation timed out", None))),
            ))),
        );
        assert_eq!(
            error_chain(&e),
            "error sending request for url (http://x/api/embeddings): client error \
(SendRequest): operation timed out"
        );
        let e = E("a: b", Some(Box::new(E("b", None))));
        assert_eq!(error_chain(&e), "a: b");
    }

    /// A failed ollama send says why, not only `error sending request`:
    /// a loopback listener that closes every connection unanswered.
    #[test]
    fn a_failed_send_carries_its_cause() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                drop(conn);
            }
        });
        let mut c = cfg(EmbeddingBackend::Ollama, "nomic-embed-text");
        c.endpoint = format!("http://127.0.0.1:{port}");
        c.timeout_ms = 60_000;
        let client = EmbeddingClient::new(c);
        let err = rt().block_on(client.embed("x")).unwrap_err();
        assert!(err.starts_with("error sending request for url"), "{err}");
        assert!(err.contains("/api/embeddings): "), "a cause follows: {err}");
    }

    fn cfg(backend: EmbeddingBackend, model: &str) -> EmbeddingsConfig {
        EmbeddingsConfig {
            backend,
            model: model.into(),
            endpoint: "http://127.0.0.1:9".into(),
            ..EmbeddingsConfig::default()
        }
    }

    /// The identity names the backend and model; the dimension is the
    /// fake's (known before any embed) and an embed confirms it.
    #[test]
    fn identity_names_backend_model_and_dimension() {
        let c = EmbeddingClient::with_fake_model_named("bge-small-en-v1.5", 384);
        let id = c.identity();
        assert_eq!(
            (id.backend.as_str(), id.model.as_str(), id.dim),
            ("bundled", "bge-small-en-v1.5", Some(384))
        );
        assert_eq!(id.label(), "bundled bge-small-en-v1.5 (384-dim)");
        assert_eq!(rt().block_on(c.embed("x")).unwrap().len(), 384);
        assert_eq!(
            c.written(384).label(),
            "bundled bge-small-en-v1.5 (384-dim)"
        );
        // An HTTP backend's dimension is unknown until it embeds.
        let h = EmbeddingClient::new(cfg(EmbeddingBackend::Ollama, "nomic-embed-text"));
        assert_eq!(h.identity().dim, None);
        assert_eq!(
            h.identity().label(),
            "ollama nomic-embed-text (dim unknown)"
        );
    }

    /// A changed `[router.embeddings]` swaps the backend under every
    /// holder of the `Arc` and bumps the generation; the same config is a
    /// no-op.
    #[test]
    fn reconfigure_swaps_in_place() {
        let c = Arc::new(EmbeddingClient::new(cfg(EmbeddingBackend::Disabled, "x")));
        let holder = c.clone();
        assert!(!holder.is_enabled());
        assert!(!c.reconfigure(&cfg(EmbeddingBackend::Disabled, "x")));
        assert_eq!(c.generation(), 0);
        assert!(c.reconfigure(&cfg(EmbeddingBackend::Ollama, "nomic-embed-text")));
        assert_eq!(holder.generation(), 1);
        assert!(holder.is_enabled());
        assert_eq!(holder.model_id(), "ollama:nomic-embed-text");
        assert!(!c.reconfigure(&cfg(EmbeddingBackend::Ollama, "nomic-embed-text")));
        assert!(c.reconfigure(&cfg(EmbeddingBackend::Ollama, "mxbai-embed-large")));
        assert_eq!(holder.model(), "mxbai-embed-large");
        assert_eq!(holder.generation(), 2);
    }

    /// Bundled with no model files is disabled; once `kludge
    /// fetch-models` puts them there, the next use after 30 s finds them
    /// (the clock is the test's) - no restart - and the dimension comes
    /// from the model's `config.json`.
    #[cfg(feature = "bundled-embeddings")]
    #[test]
    fn a_disabled_bundled_client_finds_the_files_after_they_appear() {
        let dir = std::env::temp_dir().join(format!(
            "kludge-embed-revalidate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut c = cfg(EmbeddingBackend::Bundled, "bge-small-en-v1.5");
        c.bundled.model_dir = dir.display().to_string();
        let t0 = Instant::now();
        let now = Arc::new(Mutex::new(t0));
        let n = now.clone();
        let clock: Clock = Arc::new(move || *n.lock().unwrap());
        let client = EmbeddingClient::new_with_clock(c, &NetworkConfig::default(), clock);
        let why = client.unavailable_reason().unwrap();
        assert!(why.contains("kludge fetch-models"), "{why}");
        // The files land.
        let model = dir.join("bge-small-en-v1.5");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("model.onnx"), b"onnx").unwrap();
        std::fs::write(model.join("config.json"), br#"{"hidden_size": 384}"#).unwrap();
        // Not looked at again within 30 s.
        *now.lock().unwrap() = t0 + Duration::from_secs(29);
        assert!(!client.is_enabled());
        assert_eq!(client.generation(), 0);
        *now.lock().unwrap() = t0 + REVALIDATE_EVERY;
        assert!(client.is_enabled());
        assert_eq!(client.unavailable_reason(), None);
        assert_eq!(client.generation(), 1);
        assert_eq!(
            client.model_state(),
            ModelState::Unloaded,
            "found, not loaded"
        );
        assert_eq!(client.identity().dim, Some(384));
        let _ = std::fs::remove_dir_all(dir);
    }
}
