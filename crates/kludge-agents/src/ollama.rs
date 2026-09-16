//! Native ollama agent — POSTs to a local ollama server's `/api/chat`
//! endpoint and streams the response back as `Token` events. No external
//! shim required; the only dependency is `reqwest`, which kludge already
//! pulls in for the embeddings + HTTP-client tabs.
//!
//! Wire format reference: <https://github.com/ollama/ollama/blob/main/docs/api.md#generate-a-chat-completion>.
//! The endpoint returns NDJSON (one JSON object per line); each chunk
//! either carries an incremental `message.content` fragment or sets
//! `done: true` and reports `prompt_eval_count` / `eval_count` for usage.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

use serde::Deserialize;
use serde_json::json;
use kludge_tab_api::SessionCtx;
use tokio::runtime::Handle;

use kludge_config::AgentConfig;

use super::{AgentEvent, AgentFactory, Session, Usage, UserMsg, estimate_tokens, render_context_block};

pub struct OllamaFactory;
impl AgentFactory for OllamaFactory {
    fn kind(&self) -> &str {
        "ollama"
    }
    fn spawn(&self, cfg: &AgentConfig, rt: &Handle, _ctx: &SessionCtx) -> Result<Session, String> {
        spawn(cfg, rt)
    }
}

/// One NDJSON line off `/api/chat`. Both shapes — the per-token chunks
/// and the terminal `done: true` summary — fit here; missing fields
/// default via `#[serde(default)]` so neither shape errors out.
#[derive(Debug, Deserialize)]
struct ChatResponse {
    #[serde(default)]
    message: Option<ChatMessage>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    prompt_eval_count: Option<u32>,
    #[serde(default)]
    eval_count: Option<u32>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    #[serde(default)]
    content: String,
}

pub fn spawn(cfg: &AgentConfig, rt: &Handle) -> Result<Session, String> {
    let model = cfg.model.clone().filter(|s| !s.trim().is_empty()).ok_or_else(|| {
        format!(
            "agent '{}': kind=\"ollama\" requires `model` (e.g. \"llama3.1:8b\")",
            cfg.name
        )
    })?;
    let endpoint = cfg
        .endpoint
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "http://localhost:11434".into());
    let url = format!("{}/api/chat", endpoint.trim_end_matches('/'));
    let name = cfg.name.clone();

    let (event_tx, event_rx) = mpsc::channel::<AgentEvent>();
    let (user_tx, mut user_rx) = tokio::sync::mpsc::unbounded_channel::<UserMsg>();

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_loop = cancel.clone();

    rt.spawn(async move {
        let _ = event_tx.send(AgentEvent::System(format!(
            "ollama '{name}' ready (model {model})"
        )));
        let client = reqwest::Client::new();

        while let Some(msg) = user_rx.recv().await {
            match msg {
                UserMsg::Reset => {
                    let _ = event_tx.send(AgentEvent::System("ollama: reset".into()));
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
                    let ctx_block = render_context_block(&ctx, &attachments);
                    let mut user_content = String::new();
                    if !ctx_block.is_empty() {
                        user_content.push_str(&ctx_block);
                        user_content.push('\n');
                    }
                    user_content.push_str(&text);

                    // Build the messages array. ollama supports a leading
                    // `system` message exactly like OpenAI's chat API, so
                    // the kludge-help system prompt drops in cleanly.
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

                    let body = json!({
                        "model": model.clone(),
                        "messages": messages,
                        "stream": true,
                    });

                    let resp = match client.post(&url).json(&body).send().await {
                        Ok(r) => r,
                        Err(e) => {
                            let _ = event_tx.send(AgentEvent::Error(format!(
                                "ollama POST {url}: {e}"
                            )));
                            let _ = event_tx.send(AgentEvent::Done { usage: None });
                            continue;
                        }
                    };
                    if !resp.status().is_success() {
                        let status = resp.status();
                        let body = resp.text().await.unwrap_or_default();
                        let _ = event_tx.send(AgentEvent::Error(format!(
                            "ollama HTTP {status}: {body}"
                        )));
                        let _ = event_tx.send(AgentEvent::Done { usage: None });
                        continue;
                    }

                    // NDJSON parser. Buffer chunks across `\n` boundaries
                    // since `chunk()` returns whatever's currently in the
                    // OS receive buffer — half a JSON object is normal.
                    let mut tail = String::new();
                    let mut output_text = String::new();
                    let mut input_tokens_final = input_tokens_est;
                    let mut output_tokens: u32 = 0;
                    let mut stream = resp;
                    'recv: loop {
                        if cancel_for_loop.load(Ordering::Relaxed) {
                            let _ = event_tx
                                .send(AgentEvent::System("ollama: stream cancelled".into()));
                            break 'recv;
                        }
                        let chunk = match stream.chunk().await {
                            Ok(Some(b)) => b,
                            Ok(None) => break 'recv,
                            Err(e) => {
                                let _ = event_tx
                                    .send(AgentEvent::Error(format!("ollama read: {e}")));
                                break 'recv;
                            }
                        };
                        let Ok(s) = std::str::from_utf8(&chunk) else {
                            continue;
                        };
                        tail.push_str(s);
                        while let Some(nl) = tail.find('\n') {
                            let line: String = tail.drain(..=nl).collect();
                            let line = line.trim_end_matches(['\r', '\n']);
                            if line.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<ChatResponse>(line) {
                                Ok(r) => {
                                    if let Some(err) = r.error {
                                        let _ = event_tx
                                            .send(AgentEvent::Error(format!("ollama: {err}")));
                                        break 'recv;
                                    }
                                    if let Some(m) = r.message {
                                        if !m.content.is_empty() {
                                            output_text.push_str(&m.content);
                                            if event_tx
                                                .send(AgentEvent::Token(m.content))
                                                .is_err()
                                            {
                                                return;
                                            }
                                        }
                                    }
                                    if r.done {
                                        if let Some(p) = r.prompt_eval_count {
                                            input_tokens_final = p;
                                        }
                                        if let Some(o) = r.eval_count {
                                            output_tokens = o;
                                        }
                                        break 'recv;
                                    }
                                }
                                Err(_) => {
                                    // Skip malformed lines — keep
                                    // streaming the rest.
                                }
                            }
                        }
                    }
                    let usage = if output_tokens > 0 {
                        Some(Usage {
                            input_tokens: input_tokens_final,
                            output_tokens,
                        })
                    } else if !output_text.is_empty() {
                        Some(Usage {
                            input_tokens: input_tokens_final,
                            output_tokens: estimate_tokens(&output_text),
                        })
                    } else {
                        None
                    };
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
