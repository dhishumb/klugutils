//! Multi-agent chat layer. See `docs/AGENTS.md` for the full plan.
//!
//! Phase 0/1: in-process echo agent + a generic ACP transport. Both speak
//! the same internal `AgentEvent` / `UserMsg` protocol so the chat pane
//! doesn't care which kind of agent it's talking to.

use std::sync::{Arc, mpsc};

use tokio::runtime::Handle;

use kludge_config::{AgentConfig, Config};
use kludge_tab_api::{Attachment, ChatContext};

pub mod acp;
pub mod coder;
pub mod echo;
pub mod embeddings;
pub mod index;
pub mod ollama;
pub mod plan;
pub mod router;

/// Events streamed from an agent back to the chat pane.
pub enum AgentEvent {
    /// A streamed chunk of assistant text.
    Token(String),
    /// A neutral system note (e.g. "session started").
    System(String),
    /// The current turn is complete.
    Done { usage: Option<Usage> },
    /// Hard error from the agent or transport.
    Error(String),
}

/// Token accounting for a single completed turn.
#[derive(Clone, Copy, Default, Debug)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
}

impl Usage {
    pub fn total(&self) -> u32 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
    pub fn add(&mut self, other: Usage) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
    }
}

/// Messages from the chat pane to a running agent session.
#[allow(dead_code)]
pub enum UserMsg {
    Prompt {
        text: String,
        ctx: Option<ChatContext>,
        attachments: Vec<Attachment>,
        system_prompt: Option<String>,
    },
    Cancel,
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
    /// Auto-generated kludge help (keymap + tab descriptions). When set,
    /// it's prepended to the system prompt of any agent whose `roles`
    /// list includes `"help"` — so the user can ask "how do I make a
    /// PR?" and get the actual current keybindings answered back.
    help_text: Option<Arc<String>>,
}

impl AgentManager {
    pub fn new(config: Arc<Config>, rt: Handle) -> Self {
        Self {
            config,
            rt,
            sessions: Default::default(),
            help_text: None,
        }
    }

    /// Install the kludge-help system prompt. See `help_text` field doc.
    pub fn set_help_text(&mut self, text: Arc<String>) {
        self.help_text = Some(text);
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

    /// Send a cancel notification to the named agent's live session, if
    /// any. No-op when the session isn't cached.
    pub fn cancel(&self, agent_name: &str) -> bool {
        match self.sessions.get(agent_name) {
            Some(s) => s.user_tx.send(UserMsg::Cancel).is_ok(),
            None => false,
        }
    }

    /// Names of every agent with a live session.
    pub fn live_session_names(&self) -> Vec<String> {
        self.sessions.keys().cloned().collect()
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
        let cfg = self.config.agent(agent_name);
        let base_prompt = cfg.and_then(|a| a.system_prompt.clone());
        let wants_help = cfg
            .map(|a| a.roles.iter().any(|r| r == "help"))
            .unwrap_or(false);
        // Prepend the auto-generated kludge help (keymap + tab descriptions)
        // for agents that opt in via `roles = [..., "help", ...]`. Coding
        // agents don't need it muddying their context; the local ollama
        // `chat` agent does.
        let system_prompt = match (wants_help, self.help_text.as_deref()) {
            (true, Some(help)) => match base_prompt {
                Some(base) if !base.trim().is_empty() => {
                    Some(format!("{help}\n\n{base}"))
                }
                _ => Some(help.clone()),
            },
            _ => base_prompt,
        };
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
                system_prompt,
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

/// Spawn a fresh agent session from a config and runtime handle. Used
/// by [`AgentManager`] for cached chat sessions, and exposed for one-shot
/// off-the-record use (e.g. the Git tab's commit-message drafter, which
/// spawns a session, sends one prompt, drains the response, and drops
/// the session). Errors out for unknown agent kinds and for kind-specific
/// preconditions (empty `command` for ACP, missing `model` for ollama).
pub fn spawn_session(cfg: &AgentConfig, rt: &Handle) -> Result<Session, String> {
    match cfg.kind.as_str() {
        "echo" => Ok(echo::spawn(cfg, rt)),
        "acp" => acp::spawn(cfg, rt),
        "ollama" => ollama::spawn(cfg, rt),
        other => Err(format!("unknown agent kind: {other}")),
    }
}

/// Best-effort token count from a piece of text. Used as a fallback when
/// the agent doesn't report `usage` itself. Whitespace tokens, lightly
/// nudged toward the GPT-style ~1.3 tokens/word ratio.
pub fn estimate_tokens(text: &str) -> u32 {
    let words = text.split_whitespace().count();
    ((words as f32) * 1.3).ceil() as u32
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
