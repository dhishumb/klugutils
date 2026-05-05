//! Phase-0 in-process echo agent. Streams the user's prompt back word by
//! word with a small delay so we exercise the streaming path end-to-end.

use std::sync::mpsc;
use std::time::Duration;

use tokio::runtime::Handle;

use crate::config::AgentConfig;

use super::{AgentEvent, Session, UserMsg, render_context_block};

pub fn spawn(cfg: &AgentConfig, rt: &Handle) -> Session {
    let (event_tx, event_rx) = mpsc::channel::<AgentEvent>();
    let (user_tx, mut user_rx) = tokio::sync::mpsc::unbounded_channel::<UserMsg>();
    let name = cfg.name.clone();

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
                UserMsg::Prompt {
                    text,
                    ctx,
                    attachments,
                } => {
                    let ctx_block = render_context_block(&ctx, &attachments);
                    let mut reply = String::new();
                    if !ctx_block.is_empty() {
                        reply.push_str("(context I would forward to a real agent:)\n");
                        reply.push_str(&ctx_block);
                        reply.push('\n');
                    }
                    reply.push_str("you said: ");
                    reply.push_str(&text);

                    for word in reply.split_inclusive(' ') {
                        if event_tx.send(AgentEvent::Token(word.to_string())).is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(15)).await;
                    }
                    let _ = event_tx.send(AgentEvent::Done);
                }
            }
        }
    });

    Session {
        agent_name: cfg.name.clone(),
        user_tx,
        event_rx,
    }
}
