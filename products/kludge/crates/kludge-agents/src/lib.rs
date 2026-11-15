//! Multi-agent chat layer. See `docs/AGENTS.md` for the full plan.
//!
//! Phase 0/1: in-process echo agent + a generic ACP transport. Both speak
//! the same internal `AgentEvent` / `UserMsg` protocol so the chat pane
//! doesn't care which kind of agent it's talking to.

use std::sync::{Arc, mpsc};

use tokio::runtime::Handle;

use kludge_config::{AgentConfig, Config};
use kludge_tab_api::{Attachment, ChatContext, SessionCtx};

pub mod acp;
pub mod coder;
pub mod echo;
pub mod embeddings;
pub mod local;
pub mod ollama;
pub mod plan;
pub mod router;

// The code index moved to `kludge-kg` (5.0); its old paths stay valid.
pub use kludge_kg::index;
pub use kludge_kg::index::Index;
pub use kludge_kg::walk;

/// The vendored in-process LLM (`vendor/aalpaca-lite`), for callers that
/// drive a model directly (`kludge slm bench`).
#[cfg(feature = "bundled-llm")]
pub use aalpaca_lite;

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

/// Spawns a `Session` for a given `kind`. Each built-in (echo / acp /
/// ollama) provides an impl in its own module; addon crates can
/// implement this for new kinds (e.g. `azure-oauth`) and register the
/// factory with `AgentRegistry::register` at App startup.
pub trait AgentFactory: Send + Sync {
    fn kind(&self) -> &str;
    /// `ctx` carries the working directory the agent should run in.
    /// It's the *session's* directory, not the process's — under the
    /// daemon the server process's cwd is wherever the daemon happened
    /// to be started and means nothing to the user.
    fn spawn(
        &self,
        cfg: &AgentConfig,
        rt: &Handle,
        ctx: &SessionCtx,
    ) -> Result<Session, String>;
}

/// Indexed collection of `AgentFactory`s, keyed by `kind()`. Used by
/// `AgentManager` to dispatch agent spawns through plug-in factories.
/// `with_builtins()` is the typical entry point; addon crates call
/// `register` to add their kinds before the manager starts.
pub struct AgentRegistry {
    factories: Vec<Box<dyn AgentFactory>>,
}

impl AgentRegistry {
    pub fn empty() -> Self {
        Self {
            factories: Vec::new(),
        }
    }

    /// Registry seeded with every kind that ships in `kludge-agents`
    /// itself: echo, acp, ollama, and local (the in-process LLM) under
    /// `bundled-llm`.
    pub fn with_builtins() -> Self {
        let mut r = Self::empty();
        r.register(Box::new(echo::EchoFactory));
        r.register(Box::new(acp::AcpFactory));
        r.register(Box::new(ollama::OllamaFactory));
        #[cfg(feature = "bundled-llm")]
        r.register(Box::new(local::LocalFactory));
        r
    }

    /// Insert (or replace) the factory for `kind()`. Last writer wins —
    /// addons can override a built-in by registering after `with_builtins`.
    pub fn register(&mut self, f: Box<dyn AgentFactory>) {
        let k = f.kind().to_string();
        self.factories.retain(|x| x.kind() != k);
        self.factories.push(f);
    }

    /// Dispatch on `cfg.kind`. Returns an "unknown agent kind" error
    /// when no factory is registered — symmetrical with the legacy
    /// `spawn_session` shape so call sites need no error-handling tweaks.
    pub fn spawn(
        &self,
        cfg: &AgentConfig,
        rt: &Handle,
        ctx: &SessionCtx,
    ) -> Result<Session, String> {
        for f in &self.factories {
            if f.kind() == cfg.kind {
                return f.spawn(cfg, rt, ctx);
            }
        }
        Err(format!("unknown agent kind: {}", cfg.kind))
    }

    /// All registered kinds, in registration order. Useful for `!agents`
    /// listings and diagnostic dumps.
    pub fn kinds(&self) -> Vec<&str> {
        self.factories.iter().map(|f| f.kind()).collect()
    }
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::with_builtins()
    }
}

/// Owns the configuration and currently-live sessions. Sessions are spawned
/// lazily on first use and cached per-agent.
pub struct AgentManager {
    config: Arc<Config>,
    rt: Handle,
    sessions: std::collections::BTreeMap<String, Session>,
    /// Tracks the model each cached session was spawned with so
    /// `prompt_with_model` can decide whether to reuse or respawn.
    /// Parallel to `sessions` — same keys, same lifetimes.
    session_models: std::collections::BTreeMap<String, Option<String>>,
    registry: Arc<AgentRegistry>,
    /// Working directory / shell of the session that owns this
    /// manager. Handed to every factory at spawn so agents run where
    /// the user is, not where the daemon was started.
    ctx: SessionCtx,
    /// Auto-generated kludge help (keymap + tab descriptions). When set,
    /// it's prepended to the system prompt of any agent whose `roles`
    /// list includes `"help"` — so the user can ask "how do I make a
    /// PR?" and get the actual current keybindings answered back.
    help_text: Option<Arc<String>>,
    /// The compact fixed help prompt a `help = "retrieved"` agent gets in
    /// place of `help_text` (the excerpts come per turn, as an
    /// attachment). Fixed for the process, so prefix reuse covers it.
    help_compact: Option<Arc<String>>,
}

impl AgentManager {
    pub fn new(config: Arc<Config>, rt: Handle, ctx: SessionCtx) -> Self {
        Self::with_registry(
            config,
            rt,
            Arc::new(AgentRegistry::with_builtins()),
            ctx,
        )
    }

    /// Point newly-spawned agents at a different working directory.
    ///
    /// The manager is shared by every session on a server, but "where
    /// should this agent run" belongs to the terminal that sent the
    /// turn — so the chat pane sets this from the composing session
    /// just before dispatch. Sessions already spawned keep the
    /// directory they started in.
    pub fn set_ctx(&mut self, ctx: SessionCtx) {
        self.ctx = ctx;
    }

    /// Like `new`, but the caller picks the registry — used by the app
    /// shell to install addon factories (e.g. `agent-azure-oauth`)
    /// behind feature flags before any session is spawned.
    pub fn with_registry(
        config: Arc<Config>,
        rt: Handle,
        registry: Arc<AgentRegistry>,
        ctx: SessionCtx,
    ) -> Self {
        Self {
            config,
            rt,
            sessions: Default::default(),
            session_models: Default::default(),
            registry,
            help_text: None,
            help_compact: None,
            ctx,
        }
    }

    /// Install the kludge-help system prompt. See `help_text` field doc.
    pub fn set_help_text(&mut self, text: Arc<String>) {
        self.help_text = Some(text);
    }

    /// Install the compact fixed help prompt `retrieved` agents get. See
    /// the `help_compact` field doc.
    pub fn set_help_compact(&mut self, text: Arc<String>) {
        self.help_compact = Some(text);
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
        self.session_models.clear();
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
        self.session_models.remove(agent_name);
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
        self.session_models.clear();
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
        self.prompt_with_model(agent_name, None, text, ctx, attachments)
    }

    /// Like `prompt`, but transiently overrides the agent's model for
    /// this and subsequent sends until the override changes again.
    ///
    /// When `model_override` differs from the model the cached session
    /// was spawned with, the cached session is dropped and a fresh one
    /// is spawned with `cfg.model = Some(model_override)`. The kind-
    /// specific spawn closure (ollama / azure-oauth / etc.) bakes the
    /// model into its hot loop, so respawn is the only correct way to
    /// switch. For agents whose model is structural (ACP via `command`),
    /// the override is silently ignored — the agent kind's spawn
    /// function is free to interpret `cfg.model` however it wants.
    pub fn prompt_with_model(
        &mut self,
        agent_name: &str,
        model_override: Option<&str>,
        text: String,
        ctx: Option<ChatContext>,
        attachments: Vec<Attachment>,
    ) -> Result<&Session, String> {
        self.prompt_framed(agent_name, model_override, text, ctx, attachments, None)
    }

    /// Like `prompt_with_model`, with `framing` appended to the system
    /// prompt for this one send (the chat's `!design` / `!why --explain`).
    pub fn prompt_framed(
        &mut self,
        agent_name: &str,
        model_override: Option<&str>,
        text: String,
        ctx: Option<ChatContext>,
        attachments: Vec<Attachment>,
        framing: Option<&str>,
    ) -> Result<&Session, String> {
        let cfg_ref = self.config.agent(agent_name);
        let base_prompt = cfg_ref.and_then(|a| a.system_prompt.clone());
        let wants_help = cfg_ref
            .map(|a| a.roles.iter().any(|r| r == "help"))
            .unwrap_or(false);
        // A `retrieved` agent's help is the compact fixed text (its
        // excerpts ride the turn as an attachment); so is a `search` one's
        // (only its turns that are not help questions reach the model); a
        // `full` one keeps 6.0's whole reference, byte for byte.
        let retrieved = cfg_ref
            .is_some_and(|a| a.help_mode() != kludge_config::HelpMode::Full);
        let help = if retrieved {
            self.help_compact.as_deref()
        } else {
            self.help_text.as_deref()
        };
        let system_prompt = match (wants_help, help) {
            (true, Some(help)) => match base_prompt {
                Some(base) if !base.trim().is_empty() => {
                    Some(format!("{help}\n\n{base}"))
                }
                _ => Some(help.clone()),
            },
            _ => base_prompt,
        };
        let system_prompt = match (system_prompt, framing) {
            (Some(base), Some(f)) if !base.trim().is_empty() => Some(format!("{base}\n\n{f}")),
            (_, Some(f)) => Some(f.to_string()),
            (base, None) => base,
        };

        // Decide whether the cached session can serve this prompt or
        // needs respawning. Only `Some(override)` triggers a check; a
        // None override means "use whatever the session was built with".
        if let Some(want) = model_override {
            let cached = self
                .session_models
                .get(agent_name)
                .and_then(|m| m.as_deref());
            let switching = cached != Some(want);
            if switching {
                self.sessions.remove(agent_name);
                self.session_models.remove(agent_name);
            }
        }

        if !self.sessions.contains_key(agent_name) {
            let mut cfg = self
                .config
                .agent(agent_name)
                .cloned()
                .ok_or_else(|| format!("unknown agent: {agent_name}"))?;
            if let Some(m) = model_override {
                cfg.model = Some(m.to_string());
            }
            let session = self.registry.spawn(&cfg, &self.rt, &self.ctx)?;
            self.sessions.insert(agent_name.to_string(), session);
            self.session_models
                .insert(agent_name.to_string(), cfg.model.clone());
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

    /// Model the cached session for `agent_name` was spawned with, if
    /// any. Used by the chat hint bar to display "next: <agent> · <model>".
    pub fn cached_model(&self, agent_name: &str) -> Option<&str> {
        self.session_models
            .get(agent_name)
            .and_then(|m| m.as_deref())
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
///
/// Only the built-in kinds (echo / acp / ollama) resolve through this
/// shim; addon kinds are reached via `AgentRegistry::spawn` (call sites
/// holding the manager-installed registry). The one-shot Git path
/// today only uses ollama / acp, so it stays correct without plumbing
/// a registry into the Git tab.
pub fn spawn_session(
    cfg: &AgentConfig,
    rt: &Handle,
    ctx: &SessionCtx,
) -> Result<Session, String> {
    AgentRegistry::with_builtins().spawn(cfg, rt, ctx)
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
        out.push_str("[context | ");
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
            out.push_str(&format!("[text | {label}]\n{body}\n"));
        }
        Attachment::Json { label, value } => {
            out.push_str(&format!("[json | {label}]\n"));
            out.push_str(&serde_json::to_string_pretty(value).unwrap_or_default());
            out.push('\n');
        }
    }
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod prompt_tests;
