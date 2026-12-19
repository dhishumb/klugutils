// ply-ai: a small AI-chat REPL designed to run as a ply sidecar pane.
//
// One binary, three back-ends: Ollama (local default), Anthropic (Claude),
// and an OpenAI-compatible client that covers OpenAI itself plus the
// many third-party services that ape its API. All three stream tokens
// so the user sees output as it generates rather than after a 10s wait.
//
// The pane runs `ply-ai` instead of `$SHELL`. The REPL reads prompts
// line-by-line from stdin (the GUI sends them as PTY input just like a
// shell would), prints styled output to stdout, and loops. Provider +
// model are picked from `~/.ply/config.toml` under `[ai]`; the
// `--provider` flag overrides at launch.

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

pub mod config;
pub mod history;
pub mod redact;
pub mod repl;

/// Default system prompt — used when neither `--system` nor
/// `PLY_AI_SYSTEM_PROMPT` supplies one. Tells the model where it's
/// running and what ply can do, so questions like "how do I open a
/// new tab?" get ply-specific answers rather than
/// terminal-emulator-in-general guesses.
///
/// Key bindings are NOT listed here: they depend on the user's keymap
/// preset and overrides, so the GUI writes the live bindings and the
/// palette command list to a file (`PLY_AI_KEYMAP`) which
/// `system_prompt_with_reference` appends. Kept compact on purpose —
/// long system prompts eat the context window the user actually wants.
pub const DEFAULT_SYSTEM_PROMPT: &str = "\
You are ply-ai, an AI assistant running inside a pane of the ply \
terminal. You answer general programming / devops / shell questions, \
explain text or command output the user shares, and answer questions \
about ply itself.

ply is a GPU-accelerated terminal with a built-in tmux/zellij-style \
multiplexer, written in Rust. What it has:

* A daemon (plyd) keeps sessions alive; the window reattaches on \
  relaunch and each pane comes back with a clean prompt in its saved \
  directory. Several windows can attach to one session, each with \
  its own focus.
* Sessions contain tabs (called windows on the wire); tabs contain \
  tiled panes plus an optional floating layer. Panes can be split, \
  zoomed, swapped, broken out to a tab, floated / embedded, and \
  arranged with layout presets. Sync input types into every pane of \
  a tab at once.
* A command palette (`:`-style commands such as `split`, `layout \
  tiled`, `theme dracula`), a file picker and a ripgrep picker with \
  previews, incremental scrollback search, copy mode with vi keys, \
  and a help overlay listing the live key bindings.
* Key bindings come from a preset (`ply` = ⌘ chords, `zellij` = \
  Ctrl+p/t/n/h/s/o/g modes) plus user overrides in \
  `~/.ply/config.toml` `[keys]`. The exact current bindings are in \
  the reference section below when available — quote those, never \
  guess chords.
* Shell integration (zsh, automatic via a ZDOTDIR shim): prompt \
  marks give jump-to-previous/next prompt, copy last output, \
  `fix last` (a sidecar asked to correct the last failed command), \
  and the terminal context you receive (cwd, last command line, \
  exit status and output, screen).
* Config lives in `~/.ply/config.toml`: [font], [theme] (presets, \
  any Ghostty theme name or file, bg_opacity), [window] (blur, \
  padding (sides), padding_y (top / bottom, 0 by default), \
  decorations (off by default), cols/rows, maximized), [cursor], \
  [bell], \
  [mouse], [shell], [clipboard], [keys], [ai] (providers: ollama, \
  aalpaca, anthropic, openai, copilot; profiles). Every option, \
  commented at its default, is in config.example.toml beside it \
  (`ply config-template --example` prints it). Scrollback is not a \
  setting: Ply keeps 10,000 rows per pane; an old `[scrollback] \
  lines` is ignored.
* Kitty graphics and OSC 8 hyperlinks work; ply advertises as \
  TERM_PROGRAM=ghostty so image previews enable themselves.
* Inside this pane: `/models` lists / switches models, `/reset` \
  clears history, `/ctx` shows the terminal context, `/paste` types \
  the last code block into the origin pane, `/run` runs it, `/diff` \
  opens the last diff you wrote in a viewer pane, `/keys` prints the \
  key bindings, `/q` quits. When you propose code changes, prefer a \
  unified diff in a ```diff block so the user can `/diff` it.

When the user shares selected text or pasted output, treat it as \
context they're asking ABOUT — answer their actual question. Keep \
answers concise unless asked for depth. Use markdown for code; the \
pane renders it raw.";

/// The live key bindings + palette commands the GUI wrote for this
/// sidecar, if any (`PLY_AI_KEYMAP`).
pub fn keymap_reference() -> Option<String> {
    let path = std::env::var_os("PLY_AI_KEYMAP")?;
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// `base` plus the keymap reference section, when one is available.
pub fn system_prompt_with_reference(base: &str) -> String {
    match keymap_reference() {
        Some(r) => {
            format!("{base}\n\n# Current key bindings and palette commands (authoritative)\n{r}")
        }
        None => base.to_string(),
    }
}

pub use config::{AiConfig, ProviderConfig};

/// One turn in the chat history. `role` is `user` or `assistant`. We
/// keep this serializable so each provider can map it onto whatever
/// shape its API wants without inventing intermediate types.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
}

impl Message {
    pub fn user(s: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: s.into(),
        }
    }
    pub fn assistant(s: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: s.into(),
        }
    }
    pub fn system(s: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: s.into(),
        }
    }
}

/// Where streamed tokens end up. The REPL implements this to print to
/// stdout as soon as bytes arrive; tests can implement it to capture
/// the stream into a buffer.
pub trait TokenSink: Send {
    fn token(&mut self, s: &str) -> Result<()>;
    fn done(&mut self) -> Result<()>;
}

/// Runtime-dispatched provider. The enum (rather than `Box<dyn ...>`)
/// keeps us off `async-trait` and lets the compiler inline the hot
/// streaming loop per back-end.
#[derive(Debug, Clone)]
pub enum Provider {
    Ollama {
        url: String,
        model: String,
    },
    /// aalpaca: local, policy-gated runner speaking the Ollama wire on
    /// 127.0.0.1:11435. Identity rides in `x-aalpaca-user` so its audit
    /// chain attributes every request; the server is auto-started when
    /// it isn't up.
    Aalpaca {
        url: String,
        model: String,
        user: String,
        tier: Option<String>,
        bin: String,
        config: Option<String>,
    },
    Anthropic {
        url: String,
        api_key: String,
        model: String,
        max_tokens: u32,
    },
    Openai {
        url: String,
        api_key: String,
        model: String,
    },
    /// GitHub Copilot Chat. Uses the `gh` CLI to fetch a GitHub
    /// token, exchanges it for a short-lived Copilot session token,
    /// and streams via the (OpenAI-compatible) Copilot chat endpoint.
    /// Requires a Copilot subscription on the gh-logged-in account.
    Copilot {
        gh_bin: String,
        api_url: String,
        token_exchange_url: String,
        editor_version: String,
        integration_id: String,
        model: String,
        /// Shared with clones via `Arc<Mutex>` so one REPL session
        /// keeps the same Copilot session token across many turns.
        token_cache: std::sync::Arc<tokio::sync::Mutex<Option<CachedCopilotToken>>>,
    },
}

/// Cached short-lived Copilot session token. The exchange API tells
/// us when it expires (`exp` field, unix seconds); we refresh ~60s
/// before that to avoid mid-request 401s.
#[derive(Debug, Clone)]
pub struct CachedCopilotToken {
    pub token: String,
    pub expires_at: std::time::SystemTime,
}

impl Provider {
    /// Display name like `ollama/llama3.2` — what the prompt header
    /// shows so the user always knows which model they're talking to.
    pub fn label(&self) -> String {
        match self {
            Self::Ollama { model, .. } => format!("ollama/{model}"),
            Self::Aalpaca { model, .. } => format!("aalpaca/{model}"),
            Self::Anthropic { model, .. } => format!("claude/{model}"),
            Self::Openai { model, .. } => format!("openai/{model}"),
            Self::Copilot { model, .. } => format!("copilot/{model}"),
        }
    }

    /// `true` when this provider's `model` is unset (the user left
    /// `[ai.providers.<name>].model` empty so ply-ai picks one).
    /// Currently only meaningful for Ollama — Anthropic / OpenAI
    /// require explicit model names since they bill per name.
    pub fn needs_model_resolve(&self) -> bool {
        matches!(self, Self::Ollama { model, .. } | Self::Aalpaca { model, .. } if model.is_empty())
    }

    /// Ask Ollama which models the user has actually pulled. Returns
    /// names in the order the server lists them (which Ollama keeps
    /// most-recently-modified first). Bails on a network error so the
    /// caller can surface "is ollama running?" to the user.
    /// Request headers a provider wants on every call (aalpaca identity).
    pub fn headers(&self) -> Vec<(String, String)> {
        match self {
            Self::Aalpaca { user, tier, .. } => {
                let mut h = vec![("x-aalpaca-user".to_string(), user.clone())];
                if let Some(t) = tier {
                    h.push(("x-aalpaca-workload-tier".to_string(), t.clone()));
                }
                h
            }
            _ => Vec::new(),
        }
    }

    /// The model name, for `--model` and `/models`.
    pub fn model_mut(&mut self) -> &mut String {
        match self {
            Self::Ollama { model, .. }
            | Self::Aalpaca { model, .. }
            | Self::Anthropic { model, .. }
            | Self::Openai { model, .. }
            | Self::Copilot { model, .. } => model,
        }
    }

    /// `true` when the endpoint that receives the conversation is on this
    /// machine. Everything else gets `redact::redact` first. Copilot's
    /// token exchange carries only the gh token, so its chat URL decides.
    pub fn is_local(&self) -> bool {
        let url = match self {
            Self::Ollama { url, .. }
            | Self::Aalpaca { url, .. }
            | Self::Anthropic { url, .. }
            | Self::Openai { url, .. } => url,
            Self::Copilot { api_url, .. } => api_url,
        };
        redact::is_local_url(url)
    }

    /// Ollama-wire base URL, for providers that speak it.
    pub fn ollama_wire_url(&self) -> Option<&str> {
        match self {
            Self::Ollama { url, .. } | Self::Aalpaca { url, .. } => Some(url),
            _ => None,
        }
    }

    /// Make sure an aalpaca server is answering: probe `/healthz`, and if
    /// nothing is there start `aalpaca serve` detached and wait for it.
    pub async fn ensure_aalpaca(&self, client: &reqwest::Client) -> Result<()> {
        let Self::Aalpaca {
            url, bin, config, ..
        } = self
        else {
            return Ok(());
        };
        let health = format!("{}/healthz", url.trim_end_matches('/'));
        async fn probe(client: &reqwest::Client, health: &str) -> bool {
            client
                .get(health)
                .timeout(std::time::Duration::from_millis(800))
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false)
        }
        if probe(client, &health).await {
            return Ok(());
        }
        let mut cmd = std::process::Command::new(bin);
        cmd.arg("serve");
        if let Some(c) = config {
            cmd.arg("--config").arg(c);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd.spawn()
            .with_context(|| format!("start `{bin} serve` (set [ai.providers.<name>].bin)"))?;
        eprintln!("ply-ai: starting `{bin} serve` at {url} …");
        for _ in 0..100 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            if probe(client, &health).await {
                return Ok(());
            }
        }
        bail!("aalpaca did not become healthy at {health} within 20 s")
    }

    pub async fn list_ollama_models(client: &reqwest::Client, url: &str) -> Result<Vec<String>> {
        Self::list_ollama_models_with(client, url, &[]).await
    }

    pub async fn list_ollama_models_with(
        client: &reqwest::Client,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<Vec<String>> {
        let endpoint = format!("{}/api/tags", url.trim_end_matches('/'));
        let mut req = client.get(&endpoint);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("GET {endpoint} (is the server running?)"))?;
        if !resp.status().is_success() {
            let s = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("ollama tags {s}: {body}");
        }
        #[derive(Deserialize)]
        struct Tags {
            models: Vec<TagEntry>,
        }
        #[derive(Deserialize)]
        struct TagEntry {
            name: String,
        }
        let tags: Tags = resp.json().await.context("parse /api/tags")?;
        Ok(tags.models.into_iter().map(|t| t.name).collect())
    }

    /// Fill in a missing `model` field for Ollama by picking the first
    /// model the server reports. Returns the resolved model name + the
    /// full list (so the caller can show "available models" in the
    /// banner). No-op for providers that already know their model.
    pub async fn resolve_model(&mut self, client: &reqwest::Client) -> Result<Option<Vec<String>>> {
        self.ensure_aalpaca(client).await?;
        let headers = self.headers();
        match self {
            Self::Ollama { url, model } if model.is_empty() => {
                let models = Self::list_ollama_models(client, url).await?;
                if models.is_empty() {
                    bail!("ollama at {url}: no models installed — try `ollama pull llama3.2`");
                }
                *model = models[0].clone();
                Ok(Some(models))
            }
            Self::Aalpaca { url, model, .. } if model.is_empty() => {
                let models = Self::list_ollama_models_with(client, url, &headers).await?;
                if models.is_empty() {
                    bail!("aalpaca at {url}: no models in its registry (~/.aalpaca/aalpaca.toml)");
                }
                *model = models[0].clone();
                Ok(Some(models))
            }
            _ => Ok(None),
        }
    }

    pub async fn stream(
        &self,
        client: &reqwest::Client,
        messages: &[Message],
        out: &mut dyn TokenSink,
    ) -> Result<()> {
        let headers = self.headers();
        match self {
            Self::Ollama { url, model } => {
                stream_ollama(client, url, model, messages, out, &[]).await
            }
            Self::Aalpaca { url, model, .. } => {
                stream_ollama(client, url, model, messages, out, &headers).await
            }
            Self::Anthropic {
                url,
                api_key,
                model,
                max_tokens,
            } => stream_anthropic(client, url, api_key, model, *max_tokens, messages, out).await,
            Self::Openai {
                url,
                api_key,
                model,
            } => stream_openai(client, url, api_key, model, messages, out).await,
            Self::Copilot {
                gh_bin,
                api_url,
                token_exchange_url,
                editor_version,
                integration_id,
                model,
                token_cache,
            } => {
                stream_copilot(
                    client,
                    gh_bin,
                    api_url,
                    token_exchange_url,
                    editor_version,
                    integration_id,
                    model,
                    token_cache,
                    messages,
                    out,
                )
                .await
            }
        }
    }
}

// ---- Ollama ---------------------------------------------------------------

#[derive(Serialize)]
struct OllamaReq<'a> {
    model: &'a str,
    messages: &'a [Message],
    stream: bool,
    /// Ollama defaults to a 2k context, which the ply-aware system
    /// prompt plus terminal context would overflow silently.
    options: OllamaOptions,
}

#[derive(Serialize)]
struct OllamaOptions {
    num_ctx: u32,
}

const OLLAMA_NUM_CTX: u32 = 8192;

#[derive(Deserialize)]
struct OllamaChunk {
    #[serde(default)]
    message: Option<OllamaChunkMsg>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct OllamaChunkMsg {
    #[serde(default)]
    content: String,
}

async fn stream_ollama(
    client: &reqwest::Client,
    base_url: &str,
    model: &str,
    messages: &[Message],
    out: &mut dyn TokenSink,
    headers: &[(String, String)],
) -> Result<()> {
    let url = format!("{}/api/chat", base_url.trim_end_matches('/'));
    let req = OllamaReq {
        model,
        messages,
        stream: true,
        options: OllamaOptions {
            num_ctx: OLLAMA_NUM_CTX,
        },
    };
    let mut builder = client.post(&url).json(&req);
    for (k, v) in headers {
        builder = builder.header(k, v);
    }
    let resp = builder
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        // aalpaca's policy engine answers 401/403 with a JSON reason;
        // surface it as a sentence, not a stack of braces.
        if status.as_u16() == 403 || status.as_u16() == 401 {
            let reason = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .or_else(|| v.get("message"))
                        .and_then(|e| e.as_str().map(|s| s.to_string()))
                })
                .unwrap_or(body);
            bail!("request denied by policy ({status}): {reason}");
        }
        bail!("server {status}: {body}");
    }
    let mut stream = resp.bytes_stream();
    // Ollama emits newline-delimited JSON. Buffer partial lines until a
    // newline arrives — chunks don't always land on a JSON boundary.
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("ollama stream chunk")?;
        buf.extend_from_slice(&chunk);
        while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            let line = buf.drain(..=nl).collect::<Vec<u8>>();
            let line = &line[..line.len() - 1]; // drop the trailing newline
            if line.is_empty() {
                continue;
            }
            let parsed: OllamaChunk = match serde_json::from_slice(line) {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(error = %e, "skipping malformed ollama chunk");
                    continue;
                }
            };
            if let Some(err) = parsed.error {
                bail!("ollama error: {err}");
            }
            if let Some(msg) = parsed.message
                && !msg.content.is_empty()
            {
                out.token(&msg.content)?;
            }
            if parsed.done {
                break;
            }
        }
    }
    out.done()?;
    Ok(())
}

// ---- Anthropic (Claude) --------------------------------------------------

#[derive(Serialize)]
struct AnthropicReq<'a> {
    model: &'a str,
    max_tokens: u32,
    stream: bool,
    messages: Vec<AnthropicMsg<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<&'a str>,
}

#[derive(Serialize)]
struct AnthropicMsg<'a> {
    role: &'a str,
    content: &'a str,
}

async fn stream_anthropic(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_tokens: u32,
    messages: &[Message],
    out: &mut dyn TokenSink,
) -> Result<()> {
    if api_key.is_empty() {
        bail!(
            "anthropic: api_key is empty (set ANTHROPIC_API_KEY or [ai.providers.<name>] api_key_env)"
        );
    }
    // Anthropic's Messages API takes `system` as a top-level field, not
    // as a role inside `messages`. Split it out.
    let mut system: Option<&str> = None;
    let mut turns: Vec<AnthropicMsg<'_>> = Vec::with_capacity(messages.len());
    for m in messages {
        match m.role.as_str() {
            "system" => system = Some(m.content.as_str()),
            r => turns.push(AnthropicMsg {
                role: r,
                content: m.content.as_str(),
            }),
        }
    }
    let url = format!("{}/v1/messages", base_url.trim_end_matches('/'));
    let body = AnthropicReq {
        model,
        max_tokens,
        stream: true,
        messages: turns,
        system,
    };
    let resp = client
        .post(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("anthropic {status}: {body}");
    }
    drive_sse(resp, out, parse_anthropic_event).await
}

/// Pull `delta.text` out of an Anthropic SSE event line. Returns `None`
/// for events we don't care about (message_start, message_stop, ping,
/// content_block_start, content_block_stop, message_delta).
fn parse_anthropic_event(data: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let kind = v.get("type")?.as_str()?;
    if kind != "content_block_delta" {
        return None;
    }
    let text = v.get("delta")?.get("text")?.as_str()?;
    Some(text.to_string())
}

// ---- OpenAI (and OpenAI-compatible) --------------------------------------

#[derive(Serialize)]
struct OpenAiReq<'a> {
    model: &'a str,
    stream: bool,
    messages: &'a [Message],
}

async fn stream_openai(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[Message],
    out: &mut dyn TokenSink,
) -> Result<()> {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let req = OpenAiReq {
        model,
        stream: true,
        messages,
    };
    let mut builder = client.post(&url).json(&req);
    if !api_key.is_empty() {
        builder = builder.bearer_auth(api_key);
    }
    let resp = builder
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("openai {status}: {body}");
    }
    drive_sse(resp, out, parse_openai_event).await
}

/// OpenAI streaming chunks land in `choices[0].delta.content`. The
/// stream ends with `data: [DONE]\n\n` which we filter before parsing.
fn parse_openai_event(data: &str) -> Option<String> {
    if data == "[DONE]" {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let s = v
        .get("choices")?
        .get(0)?
        .get("delta")?
        .get("content")?
        .as_str()?;
    Some(s.to_string())
}

// ---- GitHub Copilot ------------------------------------------------------

/// Default Editor-Version string we send when the user hasn't
/// overridden it in config. Copilot uses this both to gate access
/// (some integrations are restricted by ID) and to attribute usage.
pub fn default_copilot_editor_version() -> String {
    format!("ply/{}", env!("CARGO_PKG_VERSION"))
}

/// Fetch (or reuse a cached) Copilot session token. The exchange API
/// returns a token like `tid=...;ol=...;exp=<unix>;...`, plus an
/// `expires_at` field we use for cache invalidation. We refresh 60s
/// before expiry to avoid mid-request 401s.
async fn fetch_copilot_token(
    client: &reqwest::Client,
    gh_bin: &str,
    token_exchange_url: &str,
    editor_version: &str,
    cache: &std::sync::Arc<tokio::sync::Mutex<Option<CachedCopilotToken>>>,
) -> Result<String> {
    use std::time::{Duration, SystemTime};
    let mut guard = cache.lock().await;
    if let Some(c) = &*guard
        && c.expires_at > SystemTime::now() + Duration::from_secs(60)
    {
        return Ok(c.token.clone());
    }
    // Step 1: grab the underlying GitHub token via `gh auth token`.
    // This is the user's PAT/OAuth token, *not* the Copilot session
    // token — we exchange it in step 2.
    let gh_output = std::process::Command::new(gh_bin)
        .arg("auth")
        .arg("token")
        .output()
        .with_context(|| format!("run `{gh_bin} auth token` (is gh installed?)"))?;
    if !gh_output.status.success() {
        bail!(
            "`{gh_bin} auth token` failed: {}",
            String::from_utf8_lossy(&gh_output.stderr).trim()
        );
    }
    let gh_token = String::from_utf8(gh_output.stdout)
        .context("gh token wasn't valid utf-8")?
        .trim()
        .to_string();
    if gh_token.is_empty() {
        bail!("`{gh_bin} auth token` returned empty — run `{gh_bin} auth login` first");
    }

    // Step 2: exchange for a short-lived Copilot session token.
    let resp = client
        .get(token_exchange_url)
        .header("Authorization", format!("token {gh_token}"))
        .header("Accept", "application/json")
        .header("User-Agent", editor_version)
        .send()
        .await
        .with_context(|| format!("GET {token_exchange_url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!(
            "copilot token exchange {status}: {body} \
             (does your GitHub account have a Copilot license?)"
        );
    }
    #[derive(Deserialize)]
    struct Exchange {
        token: String,
        expires_at: u64,
    }
    let body: Exchange = resp
        .json()
        .await
        .context("parse copilot token-exchange response")?;
    let cached = CachedCopilotToken {
        token: body.token.clone(),
        expires_at: SystemTime::UNIX_EPOCH + Duration::from_secs(body.expires_at),
    };
    *guard = Some(cached);
    Ok(body.token)
}

#[allow(clippy::too_many_arguments)]
async fn stream_copilot(
    client: &reqwest::Client,
    gh_bin: &str,
    api_url: &str,
    token_exchange_url: &str,
    editor_version: &str,
    integration_id: &str,
    model: &str,
    token_cache: &std::sync::Arc<tokio::sync::Mutex<Option<CachedCopilotToken>>>,
    messages: &[Message],
    out: &mut dyn TokenSink,
) -> Result<()> {
    let token = fetch_copilot_token(
        client,
        gh_bin,
        token_exchange_url,
        editor_version,
        token_cache,
    )
    .await?;
    let url = format!("{}/chat/completions", api_url.trim_end_matches('/'));
    let req = OpenAiReq {
        model,
        stream: true,
        messages,
    };
    // Copilot's API is OpenAI-shaped but strict about the surrounding
    // headers. Without `Editor-Version` + `Copilot-Integration-Id`
    // you get a 400/403 even with a valid Bearer token; tools that
    // skip them fall through to "auth failed" errors that look like
    // the token is wrong when really the request is missing context.
    let resp = client
        .post(&url)
        .bearer_auth(&token)
        .header("Editor-Version", editor_version)
        .header("Copilot-Integration-Id", integration_id)
        .header("Openai-Intent", "conversation-panel")
        .header("content-type", "application/json")
        .json(&req)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("copilot {status}: {body}");
    }
    drive_sse(resp, out, parse_openai_event).await
}

// ---- Shared SSE driver ---------------------------------------------------

/// Run an SSE response through `parse`, pushing each non-empty returned
/// string into `out`. Handles partial-line buffering across HTTP chunk
/// boundaries — the server can split a single `data: ...` line across
/// two TCP packets and the parser still has to see it as one.
async fn drive_sse(
    resp: reqwest::Response,
    out: &mut dyn TokenSink,
    parse: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("sse stream chunk")?;
        // SSE is text/event-stream; reqwest gives us raw bytes but the
        // payload is always UTF-8. Lossy decode keeps a stray malformed
        // byte from killing the whole stream.
        buf.push_str(&String::from_utf8_lossy(&chunk));
        // Events end at "\n\n" (or sometimes "\r\n\r\n").
        while let Some(end) = buf.find("\n\n").or_else(|| buf.find("\r\n\r\n")) {
            let sep_len = if buf[end..].starts_with("\n\n") { 2 } else { 4 };
            let event: String = buf.drain(..end + sep_len).collect();
            for line in event.lines() {
                let line = line.trim_end_matches('\r');
                if let Some(data) = line.strip_prefix("data:") {
                    let data = data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if let Some(piece) = parse(data)
                        && !piece.is_empty()
                    {
                        out.token(&piece)?;
                    }
                }
                // Other field types (`event:`, `id:`, comments starting
                // with `:`) are intentionally ignored — none of the
                // provider streams use them for content delivery.
            }
        }
    }
    out.done()?;
    Ok(())
}
