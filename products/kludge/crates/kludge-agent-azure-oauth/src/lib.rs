//! Azure OpenAI (via APIM) chat agent — addon crate.
//!
//! Implements the `AgentFactory` trait from `kludge-agents` for
//! `kind = "azure-oauth"`. Speaks OpenAI-compatible chat (Azure URL
//! shape: `{endpoint}/deployments/{deployment}/chat/completions?api-version={v}`)
//! and pulls credentials via a pluggable token source. Today only the
//! `env` source (read a bearer token from `$AZURE_GW_TOKEN` or a
//! configurable env var) is wired — that's the Stage-2 skeleton. The
//! real OAuth flows (device code, interactive, client credentials,
//! managed identity) land in Stage 3 behind a sub-feature on this
//! crate so the work-only OAuth crates only show up at work.
//!
//! # Config carriers
//!
//! Stage-2 reads everything from the existing `AgentConfig` fields:
//!
//! | Field            | Meaning for `azure-oauth`                              |
//! | ---------------- | ------------------------------------------------------ |
//! | `endpoint`       | APIM base URL (e.g. `https://apim.corp.example.com/openai`) |
//! | `model`          | Default Azure deployment name                          |
//! | `env["AZURE_API_VERSION"]` | API version query param (e.g. `2024-10-21`)   |
//! | `env["AZURE_AUTH_METHOD"]` | `env_token` (default) — Stage-3 adds more     |
//! | `env["AZURE_TOKEN_ENV"]`   | Env var holding the bearer token (default `AZURE_GW_TOKEN`) |
//! | `env["AZURE_AUTH_HEADER"]` | `bearer` (default) or `api_key`               |
//! | `timeout_ms`     | Per-request timeout. 0 → 60 s default                  |
//!
//! Stage 3 promotes these to first-class config (`[agents.<n>.auth]`,
//! `[agents.<n>.deployments]`, `[agents.<n>.network]`) once
//! `AgentConfig` grows the rich model-selection extensions.

use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kludge_tab_api::SessionCtx;
use serde::Deserialize;
use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::mpsc as tmpsc;

use kludge_agents::{
    AgentEvent, AgentFactory, Session, Usage, UserMsg, estimate_tokens, render_context_block,
};
use kludge_config::AgentConfig;

pub struct AzureOAuthFactory;

impl AgentFactory for AzureOAuthFactory {
    fn kind(&self) -> &str {
        "azure-oauth"
    }

    fn spawn(&self, cfg: &AgentConfig, rt: &Handle, _ctx: &SessionCtx) -> Result<Session, String> {
        spawn(cfg, rt)
    }
}

fn spawn(cfg: &AgentConfig, rt: &Handle) -> Result<Session, String> {
    let endpoint = cfg
        .endpoint
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("agent '{}': kind=\"azure-oauth\" requires `endpoint`", cfg.name))?;
    let deployment = cfg
        .model
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "agent '{}': kind=\"azure-oauth\" requires `model` (Azure deployment name)",
                cfg.name
            )
        })?;
    let api_version = cfg
        .env
        .get("AZURE_API_VERSION")
        .cloned()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "2024-10-21".into());
    let auth_method = cfg
        .env
        .get("AZURE_AUTH_METHOD")
        .cloned()
        .unwrap_or_else(|| "env_token".into());
    let token_env = cfg
        .env
        .get("AZURE_TOKEN_ENV")
        .cloned()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "AZURE_GW_TOKEN".into());
    let auth_header_kind = cfg
        .env
        .get("AZURE_AUTH_HEADER")
        .cloned()
        .unwrap_or_else(|| "bearer".into());
    let timeout = Duration::from_millis(if cfg.timeout_ms != 0 {
        cfg.timeout_ms
    } else {
        60_000
    });

    // Stage 2 only wires the env-var token source. Anything else is a
    // clear error at construction so a misconfigured agent surfaces
    // immediately rather than at first prompt.
    if auth_method != "env_token" {
        return Err(format!(
            "agent '{}': AZURE_AUTH_METHOD=\"{auth_method}\" is not supported by the Stage-2 skeleton (use \"env_token\")",
            cfg.name
        ));
    }

    let url = format!(
        "{}/deployments/{}/chat/completions?api-version={}",
        endpoint.trim_end_matches('/'),
        deployment,
        api_version
    );
    // The bearer token goes on every request: never in the clear.
    if let Some(why) = kludge_config::token_over_plain_http(&url) {
        return Err(format!("agent '{}': {why}", cfg.name));
    }
    let env_snapshot: BTreeMap<String, String> = cfg.env.clone();
    let name = cfg.name.clone();

    let (event_tx, event_rx) = mpsc::channel::<AgentEvent>();
    let (user_tx, mut user_rx) = tmpsc::unbounded_channel::<UserMsg>();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_loop = cancel.clone();

    let client = match reqwest::Client::builder().timeout(timeout).build() {
        Ok(c) => c,
        Err(e) => return Err(format!("azure-oauth http client: {e}")),
    };

    rt.spawn(async move {
        let _ = event_tx.send(AgentEvent::System(format!(
            "azure-oauth '{name}' ready (deployment {deployment})"
        )));

        while let Some(msg) = user_rx.recv().await {
            match msg {
                UserMsg::Reset => {
                    let _ = event_tx.send(AgentEvent::System("azure-oauth: reset".into()));
                }
                UserMsg::Cancel => {
                    cancel_for_loop.store(true, Ordering::Relaxed);
                }
                UserMsg::Prompt {
                    text,
                    ctx,
                    attachments,
                    system_prompt,
                } => {
                    cancel_for_loop.store(false, Ordering::Relaxed);

                    // Resolve the bearer token afresh each prompt — env
                    // vars may change between requests (Stage 3 OAuth
                    // refresh path piggybacks on this).
                    let token = std::env::var(&token_env).unwrap_or_default();
                    if token.is_empty() {
                        let _ = event_tx.send(AgentEvent::Error(format!(
                            "azure-oauth: ${token_env} unset - set it or pick a different AZURE_TOKEN_ENV"
                        )));
                        let _ = event_tx.send(AgentEvent::Done { usage: None });
                        continue;
                    }
                    let (auth_name, auth_value) = match auth_header_kind.as_str() {
                        "api_key" | "api-key" => ("api-key".to_string(), token),
                        _ => ("Authorization".to_string(), format!("Bearer {token}")),
                    };

                    let ctx_block = render_context_block(&ctx, &attachments);
                    let mut user_content = String::new();
                    if !ctx_block.is_empty() {
                        user_content.push_str(&ctx_block);
                        user_content.push('\n');
                    }
                    user_content.push_str(&text);

                    let mut messages: Vec<serde_json::Value> = Vec::new();
                    if let Some(sp) = system_prompt
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                    {
                        messages.push(json!({"role": "system", "content": sp}));
                    }
                    messages.push(json!({"role": "user", "content": user_content}));

                    let input_tokens_est = estimate_tokens(&format!(
                        "{}{user_content}",
                        system_prompt.as_deref().unwrap_or("")
                    ));

                    // Stage-2 skeleton: non-streaming. SSE streaming
                    // lands when the real OAuth integration does.
                    let body = json!({
                        "messages": messages,
                        "stream": false,
                    });

                    let mut req = client.post(&url).json(&body);
                    req = req.header(&auth_name, &auth_value);
                    for (k, v) in &env_snapshot {
                        // Convention: any env entry prefixed with
                        // `AZURE_HEADER_` is sent as a literal HTTP header
                        // (e.g. AZURE_HEADER_X_USER_EMAIL → X-User-Email).
                        if let Some(name) = k.strip_prefix("AZURE_HEADER_") {
                            let header_name = name.replace('_', "-");
                            req = req.header(header_name, v);
                        }
                    }

                    let resp = match req.send().await {
                        Ok(r) => r,
                        Err(e) => {
                            let _ = event_tx
                                .send(AgentEvent::Error(format!("azure-oauth POST {url}: {e}")));
                            let _ = event_tx.send(AgentEvent::Done { usage: None });
                            continue;
                        }
                    };
                    if !resp.status().is_success() {
                        let status = resp.status();
                        let body_text = resp.text().await.unwrap_or_default();
                        let _ = event_tx.send(AgentEvent::Error(format!(
                            "azure-oauth HTTP {status}: {body_text}"
                        )));
                        let _ = event_tx.send(AgentEvent::Done { usage: None });
                        continue;
                    }

                    let parsed: ChatResponse = match resp.json().await {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = event_tx
                                .send(AgentEvent::Error(format!("azure-oauth decode: {e}")));
                            let _ = event_tx.send(AgentEvent::Done { usage: None });
                            continue;
                        }
                    };

                    let content = parsed
                        .choices
                        .into_iter()
                        .next()
                        .and_then(|c| c.message)
                        .map(|m| m.content)
                        .unwrap_or_default();

                    if !content.is_empty() {
                        // Skeleton emits the whole response as one Token
                        // event. SSE streaming is a Stage-3 enhancement.
                        if event_tx.send(AgentEvent::Token(content.clone())).is_err() {
                            return;
                        }
                    }

                    let usage = parsed.usage.map(|u| Usage {
                        input_tokens: u.prompt_tokens.unwrap_or(input_tokens_est),
                        output_tokens: u
                            .completion_tokens
                            .unwrap_or_else(|| estimate_tokens(&content)),
                    });
                    let _ = event_tx.send(AgentEvent::Done { usage });
                }
            }
        }
    });

    let _ = cancel;

    Ok(Session {
        agent_name: cfg.name.clone(),
        user_tx,
        event_rx,
    })
}

/// Subset of OpenAI's chat-completions response shape — only the
/// fields we surface as `Token` / `Usage` events.
#[derive(Debug, Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<UsageResp>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    #[serde(default)]
    message: Option<ChoiceMessage>,
}

#[derive(Debug, Deserialize)]
struct ChoiceMessage {
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct UsageResp {
    #[serde(default)]
    prompt_tokens: Option<u32>,
    #[serde(default)]
    completion_tokens: Option<u32>,
}
