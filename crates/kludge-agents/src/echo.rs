//! Phase-0 in-process echo agent. Streams the user's prompt back word by
//! word with a small delay so we exercise the streaming path end-to-end.

use std::sync::mpsc;
use std::time::Duration;

use kludge_tab_api::SessionCtx;
use tokio::runtime::Handle;

use kludge_config::AgentConfig;

use std::sync::atomic::{AtomicBool, Ordering};

use super::{AgentEvent, AgentFactory, Session, Usage, UserMsg, estimate_tokens, render_context_block};

pub struct EchoFactory;
impl AgentFactory for EchoFactory {
    fn kind(&self) -> &str {
        "echo"
    }
    fn spawn(&self, cfg: &AgentConfig, rt: &Handle, _ctx: &SessionCtx) -> Result<Session, String> {
        Ok(spawn(cfg, rt))
    }
}

/// The pause between streamed words: 15 ms, or the agent's
/// `env.KLUDGE_ECHO_DELAY_MS` (tests that echo long prompts set 0).
fn word_delay(cfg: &AgentConfig) -> Duration {
    let ms = cfg
        .env
        .get("KLUDGE_ECHO_DELAY_MS")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(15);
    Duration::from_millis(ms)
}

pub fn spawn(cfg: &AgentConfig, rt: &Handle) -> Session {
    let delay = word_delay(cfg);
    let (event_tx, event_rx) = mpsc::channel::<AgentEvent>();
    let (user_tx, mut user_rx) = tokio::sync::mpsc::unbounded_channel::<UserMsg>();
    let name = cfg.name.clone();

    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let cancel_for_pump = cancel.clone();

    rt.spawn(async move {
        let _ = event_tx.send(AgentEvent::System(format!(
            "echo agent '{}' ready",
            name
        )));
        while let Some(msg) = user_rx.recv().await {
            match msg {
                UserMsg::Reset => {
                    let _ = event_tx.send(AgentEvent::System("echo: reset".into()));
                }
                UserMsg::Cancel => {
                    cancel_for_pump.store(true, Ordering::Relaxed);
                    let _ = event_tx.send(AgentEvent::System("echo: cancel requested".into()));
                }
                UserMsg::Prompt {
                    text,
                    ctx,
                    attachments,
                    system_prompt,
                } => {
                    cancel_for_pump.store(false, Ordering::Relaxed);
                    let ctx_block = render_context_block(&ctx, &attachments);
                    let mut input_text = String::new();
                    if let Some(sp) = system_prompt.as_deref() {
                        input_text.push_str("[system] ");
                        input_text.push_str(sp);
                        input_text.push('\n');
                    }
                    input_text.push_str(&ctx_block);
                    input_text.push_str(&text);
                    let input_tokens = estimate_tokens(&input_text);

                    let mut reply = String::new();
                    if let Some(sp) = system_prompt.as_deref() {
                        reply.push_str("(system prompt) ");
                        reply.push_str(sp);
                        reply.push('\n');
                    }
                    if !ctx_block.is_empty() {
                        reply.push_str("(context I would forward to a real agent:)\n");
                        reply.push_str(&ctx_block);
                        reply.push('\n');
                    }
                    reply.push_str("you said: ");
                    reply.push_str(&text);
                    let output_tokens = estimate_tokens(&reply);

                    let mut sent: usize = 0;
                    for word in reply.split_inclusive(' ') {
                        if cancel_for_pump.load(Ordering::Relaxed) {
                            let _ = event_tx
                                .send(AgentEvent::System("echo: stream cancelled".into()));
                            break;
                        }
                        sent += 1;
                        if event_tx.send(AgentEvent::Token(word.to_string())).is_err() {
                            return;
                        }
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                    }
                    let usage = if cancel_for_pump.load(Ordering::Relaxed) {
                        let est = (output_tokens as f32
                            * (sent as f32
                                / reply.split_inclusive(' ').count().max(1) as f32))
                        .ceil() as u32;
                        Some(Usage {
                            input_tokens,
                            output_tokens: est,
                        })
                    } else {
                        Some(Usage {
                            input_tokens,
                            output_tokens,
                        })
                    };
                    let _ = event_tx.send(AgentEvent::Done { usage });
                }
            }
        }
    });
    let _ = cancel;

    Session {
        agent_name: cfg.name.clone(),
        user_tx,
        event_rx,
    }
}
