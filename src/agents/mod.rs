//! Multi-agent chat layer. See `docs/AGENTS.md` for the full plan.
//!
//! Phase 0/1: in-process echo agent + a generic ACP transport. Both speak
//! the same internal `AgentEvent` / `UserMsg` protocol so the chat pane
//! doesn't care which kind of agent it's talking to.

use std::sync::{Arc, mpsc};

use tokio::runtime::Handle;

use crate::config::{AgentConfig, Config};
use crate::tabs::{Attachment, ChatContext};

pub mod acp;
pub mod echo;
pub mod embeddings;
pub mod plan;
pub mod router;

/// Events streamed from an agent back to the chat pane.
pub enum AgentEvent {
    /// A streamed chunk of assistant text.
    Token(String),
    /// A neutral system note (e.g. "session started").
    System(String),
    /// The current turn is complete.
    Done,
    /// Hard error from the agent or transport.
    Error(String),
}

/// Messages from the chat pane to a running agent session.
#[allow(dead_code)]
pub enum UserMsg {
    Prompt {
        text: String,
        ctx: Option<ChatContext>,
        attachments: Vec<Attachment>,
    },
    Reset,
}

/// Live handle on a running agent session. Drop kills the underlying child
/// (when the agent kind has one).
pub struct Session {
    #[allow(dead_code)]
    pub agent_name: String,
    pub user_tx: tokio::sync::mpsc::UnboundedSender<UserMsg>,
    pub event_rx: mpsc::Receiver<AgentEvent>,
}

/// Owns the configuration and currently-live sessions. Sessions are spawned
/// lazily on first use and cached per-agent.
pub struct AgentManager {
    config: Arc<Config>,
    rt: Handle,
    sessions: std::collections::BTreeMap<String, Session>,
}

impl AgentManager {
    pub fn new(config: Arc<Config>, rt: Handle) -> Self {
        Self {
            config,
            rt,
            sessions: Default::default(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn rt(&self) -> &Handle {
        &self.rt
    }

    pub fn replace_config(&mut self, config: Arc<Config>) {
        // Killing every cached session is the simplest correct thing — the
        // agent list / commands / shims may all have changed.
        self.sessions.clear();
        self.config = config;
    }

    /// List `(name, kind, has_session)` for the configured agents. Used by
    /// the `!agents` chat command.
    pub fn list(&self) -> Vec<(String, String, bool)> {
        self.config
            .agents
            .iter()
            .map(|a| (a.name.clone(), a.kind.clone(), self.sessions.contains_key(&a.name)))
            .collect()
    }

    /// Drop the cached session for `agent_name`, if any.
    pub fn reset(&mut self, agent_name: &str) -> bool {
        self.sessions.remove(agent_name).is_some()
    }

    /// Drop every cached session.
    pub fn reset_all(&mut self) -> usize {
        let n = self.sessions.len();
        self.sessions.clear();
        n
    }

    /// Send a prompt to `agent_name`, spawning the session if needed.
    /// Returns a reference to the cached session so the caller can drain
    /// events on subsequent ticks.
    pub fn prompt(
        &mut self,
        agent_name: &str,
        text: String,
        ctx: Option<ChatContext>,
        attachments: Vec<Attachment>,
    ) -> Result<&Session, String> {
        if !self.sessions.contains_key(agent_name) {
            let cfg = self
                .config
                .agent(agent_name)
                .cloned()
                .ok_or_else(|| format!("unknown agent: {agent_name}"))?;
            let session = spawn_session(&cfg, &self.rt)?;
            self.sessions.insert(agent_name.to_string(), session);
        }
        let session = self.sessions.get(agent_name).unwrap();
        session
            .user_tx
            .send(UserMsg::Prompt {
                text,
                ctx,
                attachments,
            })
            .map_err(|e| format!("agent unreachable: {e}"))?;
        Ok(session)
    }

    /// Drain pending events from every cached session. Returns
    /// `(agent_name, event)` pairs, oldest first per agent.
    pub fn drain_events(&mut self) -> Vec<(String, AgentEvent)> {
        let mut out = Vec::new();
        let mut dead = Vec::new();
        for (name, session) in self.sessions.iter() {
            loop {
                match session.event_rx.try_recv() {
                    Ok(ev) => out.push((name.clone(), ev)),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        dead.push(name.clone());
                        break;
                    }
                }
            }
        }
        for name in dead {
            self.sessions.remove(&name);
        }
        out
    }
}

fn spawn_session(cfg: &AgentConfig, rt: &Handle) -> Result<Session, String> {
    match cfg.kind.as_str() {
        "echo" => Ok(echo::spawn(cfg, rt)),
        "acp" => acp::spawn(cfg, rt),
        other => Err(format!("unknown agent kind: {other}")),
    }
}

/// Render a context block as a single string, suitable for prepending to a
/// prompt sent to an agent. Used by both phase-0 echo and phase-1 ACP.
pub fn render_context_block(ctx: &Option<ChatContext>, attachments: &[Attachment]) -> String {
    let mut out = String::new();
    if let Some(c) = ctx {
        out.push_str("[context · ");
        out.push_str(c.kind);
        out.push_str("] ");
        out.push_str(&c.summary);
        out.push('\n');
        for a in &c.attachments {
            push_attachment(&mut out, a);
        }
    }
    for a in attachments {
        push_attachment(&mut out, a);
    }
    out
}

fn push_attachment(out: &mut String, a: &Attachment) {
    match a {
        Attachment::File { path, range } => match range {
            Some((s, e)) => {
                out.push_str(&format!("[file] {} (lines {s}..{e})\n", path.display()));
            }
            None => {
                out.push_str(&format!("[file] {}\n", path.display()));
            }
        },
        Attachment::Text { label, body } => {
            out.push_str(&format!("[text · {label}]\n{body}\n"));
        }
        Attachment::Json { label, value } => {
            out.push_str(&format!("[json · {label}]\n"));
            out.push_str(&serde_json::to_string_pretty(value).unwrap_or_default());
            out.push('\n');
        }
    }
}
