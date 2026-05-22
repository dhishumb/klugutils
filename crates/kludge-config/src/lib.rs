//! User config for kludge. Loaded from `~/.kludge/config.toml` once
//! at startup, then handed around as `Arc<Config>` to every consumer:
//! the app shell, the chat / agent layer, and the tab crates that
//! need sub-config sections (`EditorConfig`, `GitConfig`, …).
//!
//! Phase 1.7 lifted this module verbatim from `kludge-core/src/config.rs`.
//! Living in its own crate (instead of inside the binary) lets the
//! per-tab crates depend on `kludge-config` directly and keeps the
//! dependency graph acyclic.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub chat: ChatConfig,
    pub router: RouterConfig,
    pub agents: Vec<AgentConfig>,
    pub routes: BTreeMap<String, Vec<String>>,
    pub coder: CoderConfig,
    pub git: GitConfig,
    pub editor: EditorConfig,
    pub explorer: ExplorerConfig,
    pub toonsmith: ToonsmithConfig,
    pub yoink: YoinkConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    /// Leader key for pane navigation in the Editor tab. `"space"` (default)
    /// or any single-char string. Leader is only intercepted in NORMAL mode
    /// when followed by a leader-aware key (`h/j/k/l`/`z`).
    pub leader: String,
    /// `"absolute"` (default), `"relative"`, or `"off"`. Controls the
    /// gutter shown next to each buffer.
    pub line_numbers: String,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            leader: "space".into(),
            line_numbers: "absolute".into(),
        }
    }
}

impl EditorConfig {
    pub fn leader_char(&self) -> char {
        match self.leader.as_str() {
            "space" | "Space" | " " => ' ',
            s => s.chars().next().unwrap_or(' '),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ExplorerConfig {
    /// Image protocol override for the Files-tab preview pane.
    /// `"auto"` (default) — query the terminal via ratatui-image. The
    /// query is fragile inside multiplexers like Zellij that don't
    /// passthrough kitty/sixel capability probes, in which case
    /// detection falls back to halfblocks (colored unicode-block
    /// rendering, like yazi's chafa). Set explicitly when you know
    /// your terminal supports a particular protocol and detection
    /// is misfiring: `"kitty"`, `"sixel"`, `"iterm2"`, or
    /// `"halfblocks"` to force the universal cell-based fallback.
    pub image_protocol: String,
}

impl Default for ExplorerConfig {
    fn default() -> Self {
        Self {
            image_protocol: "auto".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GitConfig {
    /// Root dirs to scan one level down for `.git` repos. Tilde-prefixed
    /// paths are expanded against `$HOME` at load time. Empty list means
    /// the Git tab will render an error directing the user here.
    pub repos: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderConfig {
    pub enabled: bool,
    pub auto_index: bool,
    pub top_k: usize,
    pub step_top_k: usize,
    /// Multi-hop retrieval: after the first vector search, extract
    /// symbol names from the top hits, re-embed `<query> <symbol …>`,
    /// search again, and merge. Cost is one extra embed + search per
    /// retrieval (~100–300ms locally with nomic-embed-text). Wins
    /// most on oblique questions ("fix the dispatcher bug" → finds
    /// `Dispatcher`, then its call sites).
    pub multihop_retrieval: bool,
    pub roles: CoderRoles,
    pub index: CoderIndexConfig,
    pub test: CoderTestConfig,
    pub iteration: CoderIterationConfig,
    /// Configuration for the `<leader> t s` test+ship workflow.
    /// See `crates/kludge-agents/src/coder/profile.rs` for how the
    /// fields are consumed.
    pub ship: CoderShipConfig,
}

/// `[coder.ship]` — per-repo overrides + cost/latency knobs for
/// the `!ship` command (Phase 2 of the test+ship plan).
///
/// Field semantics:
///
/// - `test` / `format` / `pre_commit`: when `Some`, the field
///   short-circuits the derivation pipeline. An explicit empty Vec
///   disables that step.
/// - `mode`: routes prompt + retrieval cost. `"fast"` (default)
///   skips multi-hop and the reviewer pass — sized for cheap
///   copilot / ollama models. `"balanced"` runs the full coder
///   loop with single-hop retrieval. `"thorough"` enables LLM
///   profile derivation and multi-hop. v1 reads the value but
///   only the `fast` branch differentiates; other modes inherit
///   today's defaults.
/// - `llm_derive_profile`: opt-in LLM fallback for the
///   `ProjectProfile` derivation when heuristics don't cover it.
///   Off by default so the routine path never spends a token.
/// - `llm_derive_timeout_ms`: hard timeout on the derivation
///   call; on expiry we log to dap.log and fall back to the
///   marker table.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderShipConfig {
    pub test: Option<Vec<String>>,
    pub format: Option<Vec<String>>,
    pub pre_commit: Option<Vec<String>>,
    pub mode: Option<String>,
    pub llm_derive_profile: bool,
    pub llm_derive_timeout_ms: u64,
    pub prompt_template: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CoderRoles {
    pub planner: Option<String>,
    pub coder: Option<String>,
    pub reviewer: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderIndexConfig {
    pub chunk_lines: usize,
    pub chunk_overlap: usize,
    pub exclude: Vec<String>,
    pub respect_gitignore: bool,
    pub max_file_bytes: u64,
    /// Cap on the number of directory-tree lines included in the
    /// planner's prompt. `0` means "no cap" — send the whole tree, no
    /// matter how large the repo is. Mostly relevant when you have a
    /// model with a tight context window; large frontier models can
    /// take the full tree fine.
    pub max_dir_map_lines: usize,
    /// Cap on the number of directory-tree lines printed in response
    /// to `!tree` in chat. `0` means no cap. Independent from the
    /// planner cap above.
    pub max_dir_map_chat_lines: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderTestConfig {
    pub command: Vec<String>,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderIterationConfig {
    pub max_steps_total: usize,
    pub max_retries_per_step: usize,
    pub fail_open: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatConfig {
    pub default_routing: String,
    pub attach_active_tab: bool,
    pub max_tokens: u32,
    pub plan_temperature: f32,
    pub broadcast_strategy: String,
    pub broadcast_threshold: f32,
    /// Number of RAG chunks to inject as an `Attachment::Text`
    /// for `help`-role agents (today: ollama). 0 disables RAG
    /// augmentation entirely. Tune higher for more grounded
    /// answers at the cost of context-budget burn.
    pub rag_top_k: usize,
    /// Multiplier applied to a chunk's recency score (0..=1)
    /// when blending with cosine similarity. `0.0` = pure
    /// cosine; `1.0` = recency dominates ties. Recency is
    /// `decay(now − mtime)` over `rag_recency_half_life_days`.
    pub rag_recency_weight: f32,
    /// Half-life (days) for recency decay. After this many days
    /// a file's recency score is 0.5; after 2× it's 0.25; etc.
    /// 0 disables the recency boost regardless of `rag_recency_weight`.
    pub rag_recency_half_life_days: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RouterConfig {
    pub mode: String,
    pub fallback: String,
    pub embeddings: EmbeddingsConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EmbeddingsConfig {
    pub endpoint: String,
    pub model: String,
    pub timeout_ms: u64,
    pub top_k: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub name: String,
    pub kind: String,
    pub command: Vec<String>,
    pub roles: Vec<String>,
    pub weight: f32,
    pub shim: Option<String>,
    pub env: BTreeMap<String, String>,
    /// Free-form description used by the embeddings router to score
    /// prompt-vs-agent fit. Falls back to `roles` when empty.
    pub description: String,
    /// Per-turn timeout in milliseconds. 0 disables. On expiry the chat
    /// re-routes the prompt to `router.fallback`.
    #[serde(default)]
    pub timeout_ms: u64,
    /// Optional system prompt prepended to every user turn before send.
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// HTTP endpoint for `kind = "ollama"`. Ignored otherwise. Defaults
    /// to `http://localhost:11434` when missing.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Model tag for `kind = "ollama"` (e.g. `llama3.1:8b`). Ignored
    /// otherwise. Required when `kind = "ollama"`.
    #[serde(default)]
    pub model: Option<String>,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            default_routing: "auto".into(),
            attach_active_tab: true,
            max_tokens: 4096,
            plan_temperature: 0.2,
            broadcast_strategy: "first-good".into(),
            broadcast_threshold: 0.5,
            rag_top_k: 5,
            rag_recency_weight: 0.25,
            rag_recency_half_life_days: 14.0,
        }
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            mode: "rules".into(),
            fallback: "ollama".into(),
            embeddings: EmbeddingsConfig::default(),
        }
    }
}

impl Default for EmbeddingsConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://localhost:11434".into(),
            model: "nomic-embed-text".into(),
            timeout_ms: 1500,
            top_k: 1,
        }
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: "echo".into(),
            command: Vec::new(),
            roles: Vec::new(),
            weight: 1.0,
            shim: None,
            env: BTreeMap::new(),
            description: String::new(),
            timeout_ms: 0,
            system_prompt: None,
            endpoint: None,
            model: None,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            chat: ChatConfig::default(),
            router: RouterConfig::default(),
            agents: vec![AgentConfig {
                name: "echo".into(),
                kind: "echo".into(),
                roles: vec!["debug".into(), "fallback".into()],
                weight: 0.1,
                ..Default::default()
            }],
            routes: BTreeMap::new(),
            coder: CoderConfig::default(),
            git: GitConfig::default(),
            editor: EditorConfig::default(),
            explorer: ExplorerConfig::default(),
            toonsmith: ToonsmithConfig::default(),
            yoink: YoinkConfig::default(),
        }
    }
}

/// Configuration for the optional Yoink tab. Compile in by enabling
/// the `tab-yoink` feature on `kludge-core`; once compiled, users who
/// don't keep a yoink vault on this machine can set `enabled = false`
/// to hide the tab without rebuilding. Tab is read-only — edits go
/// through the yoink desktop binary, not kludge.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct YoinkConfig {
    /// Show the tab. Defaults to true when the feature is compiled in.
    pub enabled: bool,
    /// Path to the yoink vault. Tilde-prefixed paths are expanded
    /// against `$HOME`. Default matches yoink's own default location.
    pub vault_path: String,
    /// Seconds before the clipboard auto-clears after copy. yoink's
    /// own vault carries this too; the tab can't read it pre-unlock,
    /// so this duplicates the value for the locked path.
    pub clipboard_clear_secs: u64,
}

impl Default for YoinkConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            vault_path: "~/.yoink/vault.yoink".into(),
            clipboard_clear_secs: 15,
        }
    }
}

impl YoinkConfig {
    /// Resolve `vault_path` against `$HOME` (handles `~/...`).
    pub fn resolved_vault_path(&self) -> PathBuf {
        let p = self.vault_path.trim();
        if let Some(rest) = p.strip_prefix("~/") {
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        PathBuf::from(p)
    }
}

/// Configuration for the optional Toonsmith tab. Compile in by enabling
/// the `tab-toonsmith` feature on `kludge-core`; once compiled, users
/// who don't actually run toonsmith can set `enabled = false` to hide
/// the tab without rebuilding. Tab is read + execute only — it never
/// writes the toonsmith store; the toonsmith desktop app stays the
/// canonical writer + scheduler + API host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ToonsmithConfig {
    /// Show the tab. Defaults to true when the feature is compiled in.
    pub enabled: bool,
    /// Path to the toonsmith redb store (created by the desktop app on
    /// first launch). Tilde-prefixed paths are expanded against `$HOME`.
    pub store_path: String,
    /// Base URL of the running toonsmith desktop API (`/health`,
    /// `/agents`, `/agents/<n>/run`, `/runs/<id>/resume`). Used by the
    /// "run" affordance in the tab. If the URL isn't reachable the tab
    /// falls back to showing an equivalent curl command.
    pub api_url: String,
}

impl Default for ToonsmithConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            store_path: "~/.toonsmith/store.redb".into(),
            api_url: "http://127.0.0.1:7878".into(),
        }
    }
}

impl ToonsmithConfig {
    /// Resolve `store_path` against `$HOME` (handles `~/...`).
    pub fn resolved_store_path(&self) -> PathBuf {
        let p = self.store_path.trim();
        if let Some(rest) = p.strip_prefix("~/") {
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        PathBuf::from(p)
    }
}

impl Default for CoderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_index: true,
            top_k: 8,
            step_top_k: 4,
            multihop_retrieval: true,
            roles: CoderRoles::default(),
            index: CoderIndexConfig::default(),
            test: CoderTestConfig::default(),
            iteration: CoderIterationConfig::default(),
            ship: CoderShipConfig {
                llm_derive_timeout_ms: 8000,
                ..Default::default()
            },
        }
    }
}

impl Default for CoderIndexConfig {
    fn default() -> Self {
        Self {
            chunk_lines: 80,
            chunk_overlap: 16,
            exclude: vec![
                "target/".into(),
                "node_modules/".into(),
                ".git/".into(),
                "dist/".into(),
                "build/".into(),
                ".kludge/".into(),
            ],
            respect_gitignore: true,
            max_file_bytes: 1_000_000,
            // 0 = no cap. Default to "send everything" so big repos
            // don't get a silently-truncated tree in the planner prompt.
            max_dir_map_lines: 0,
            // For !tree we still want a sensible default cap so we
            // don't carpet-bomb the transcript on a 50k-file repo.
            max_dir_map_chat_lines: 1000,
        }
    }
}

impl Default for CoderTestConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            timeout_ms: 120_000,
        }
    }
}

impl Default for CoderIterationConfig {
    fn default() -> Self {
        Self {
            max_steps_total: 12,
            max_retries_per_step: 3,
            fail_open: true,
        }
    }
}

const DEFAULT_TOML: &str = r#"# kludge config — see docs/AGENTS.md for details.
# Lives at ~/.kludge/config.toml. Reload at runtime with !reload.

[chat]
default_routing  = "auto"     # "auto" | "broadcast" | "<agent name>"
attach_active_tab = true
max_tokens       = 4096
plan_temperature = 0.2
# broadcast picks a winner from N parallel responses:
#   "first-good" — accept first plan whose confidence ≥ broadcast_threshold
#   "vote"       — wait for all, score them, pick highest
#   "none"       — show every response side by side (no merge)
broadcast_strategy = "first-good"
broadcast_threshold = 0.5

[router]
mode     = "rules"            # "rules" | "embeddings"  (llm: tbd)
fallback = "ollama"           # local 8B catches anything the rules miss

# Used only when router.mode = "embeddings". Calls a local Ollama instance
# to embed the prompt + each agent's description; picks top_k by cosine
# similarity. Falls back to rules on any error or timeout.
[router.embeddings]
endpoint   = "http://localhost:11434"
model      = "nomic-embed-text"
timeout_ms = 1500
top_k      = 1

# Local Ollama 8B — general-purpose chat + answers kludge usage questions.
# `roles = [..., "help", ...]` opts this agent into the auto-generated
# kludge-help system prompt (current keymap + tab descriptions are
# stitched in at startup). The `"commit"` role makes this the default
# drafter for the Git tab's `c` (commit message) flow — move that role
# to another agent in `[[agents]]` if you'd rather claude / aider write
# commits.
[[agents]]
name        = "ollama"
kind        = "ollama"
endpoint    = "http://localhost:11434"
model       = "llama3.1:8b"
roles       = ["chat", "help", "explain", "commit", "pr_comment", "fallback"]
weight      = 1.0
description = "Local Ollama 8B model — general questions, kludge usage help, quick explanations."

# Anthropic Claude over the ACP shim. Heavyweight; preferred for
# planning, design review, and long-context analysis.
[[agents]]
name        = "claude"
kind        = "acp"
command     = ["claude-code-acp"]
roles       = ["plan", "review", "explain", "long-context", "edit"]
weight      = 1.0
description = "Anthropic Claude Code via ACP — planning, code review, long-context reasoning."

# GitHub Copilot over the ACP shim. Best for short snippets and
# completion-style edits.
[[agents]]
name        = "copilot"
kind        = "acp"
command     = ["gh-copilot-acp"]
roles       = ["snippet", "completion", "edit"]
weight      = 0.8
description = "GitHub Copilot via ACP — snippets, completions, fast edits."

# In-process echo agent — kept for debug; never routed to by default.
[[agents]]
name    = "echo"
kind    = "echo"
roles   = ["debug"]
weight  = 0.1

# Uncomment as you install more ACP-backed agents.
#
# [[agents]]
# name    = "aider"
# kind    = "acp"
# command = ["aider", "--acp"]
# roles   = ["edit", "rust", "python", "multi-file"]
#
# [[agents]]
# name    = "opencode"
# kind    = "acp"
# command = ["opencode", "serve", "--acp"]
# roles   = ["edit", "node", "ts"]

# Routing rules — first match wins. The router silently drops agents you
# haven't configured yet, so a rule like ["aider", "claude", "ollama"]
# falls through to ollama until you add aider. Order is alphabetical
# (BTreeMap), so prefix keys with `00-`/`10-`/etc. if you want a stricter
# evaluation order; the names below sort sensibly as-is.
[routes]
# Code edit / refactor / fix → aider (when configured) → claude → ollama.
"contains:fix"      = ["aider", "claude", "ollama"]
"contains:refactor" = ["aider", "claude", "ollama"]
"contains:patch"    = ["aider", "claude", "ollama"]
"contains:bug"      = ["aider", "claude", "ollama"]
# Explanation / planning / review → claude → ollama.
"contains:explain"  = ["claude", "ollama"]
"contains:why"      = ["claude", "ollama"]
"contains:review"   = ["claude", "ollama"]
"contains:plan"     = ["claude", "ollama"]
"contains:design"   = ["claude", "ollama"]
# Snippet / completion → copilot → ollama.
"contains:complete" = ["copilot", "ollama"]
"contains:snippet"  = ["copilot", "ollama"]
"contains:autocomplete" = ["copilot", "ollama"]
# kludge usage questions → ollama (it has the keymap as system prompt).
"contains:how do"   = ["ollama"]
"contains:how to"   = ["ollama"]
"contains:help"     = ["ollama"]
"contains:keybind"  = ["ollama"]
"contains:shortcut" = ["ollama"]
"contains:kludge"   = ["ollama"]
# Tab-scoped fallbacks: editor + Rust files lean on the coding stack.
"tab:editor"        = ["claude", "aider", "ollama"]
"tab:files,ext:rs"  = ["claude", "aider", "ollama"]

# Coder layer — `!agent` decompose → generate → apply → test → review.
# See docs/guides/coder.md for the full walkthrough.
[coder]
enabled    = true
auto_index = true
top_k      = 8
step_top_k = 4

[coder.roles]
# Each role falls back to the chat default if unset.
# planner  = "claude"   # decomposes utterances
# coder    = "aider"    # writes code
# reviewer = "claude"   # advisory pass

[coder.index]
chunk_lines       = 80
chunk_overlap     = 16
respect_gitignore = true
max_file_bytes    = 1000000
exclude = ["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]

[coder.test]
# Auto-detected from project markers when empty:
#   Cargo.toml      → ["cargo", "check"]
#   package.json    → ["npm", "test"]
#   pyproject.toml  → ["pytest"]
#   go.mod          → ["go", "test", "./..."]
command    = []
timeout_ms = 120000

[coder.iteration]
max_steps_total      = 12
max_retries_per_step = 3
fail_open            = true

# Git tab — lazygit-style browser. Each entry is either a repo itself
# (if it has a `.git`) or a container whose subtree is walked up to 4
# levels for `.git` directories. Tilde expands to $HOME. node_modules /
# target / build / hidden dirs are skipped during the scan.
[git]
# repos = ["~/source", "~/work", "~/projects/specific-repo"]
repos = []

# Editor tab — vim-modal multi-buffer editor with recursive splits.
[editor]
# Pane navigation leader. `<leader> h/j/k/l` moves focus, `<leader> z`
# maximizes. "space" or any single character.
leader        = "space"
# "absolute" (default), "relative", "off".
line_numbers  = "absolute"

# Files tab — three-pane yazi-style explorer.
[explorer]
# Image preview protocol. `"auto"` queries the terminal at startup;
# falls back to halfblocks (colored unicode-block rendering, like
# yazi's chafa) when detection fails. Set explicitly to bypass the
# probe — useful inside multiplexers like Zellij/tmux that block
# capability queries even when the outer terminal supports a real
# graphics protocol:
#   "auto"       — detect at startup (default)
#   "kitty"      — kitty graphics protocol (Kitty, Ghostty, WezTerm)
#   "iterm2"     — iTerm2 inline images (iTerm2, WezTerm)
#   "sixel"      — sixel (xterm, foot, WezTerm, Konsole)
#   "halfblocks" — universal colored-block fallback
image_protocol = "auto"

# Yoink tab — read-only viewer for a yoink password vault. Edits live
# in the standalone yoink TUI; the tab here just decrypts and copies.
# Set `enabled = false` if you don't run yoink on this machine.
[yoink]
enabled               = true
vault_path            = "~/.yoink/vault.yoink"
clipboard_clear_secs  = 15
"#;

impl Config {
    pub fn path() -> PathBuf {
        if let Ok(p) = std::env::var("KLUDGE_CONFIG_PATH") {
            return PathBuf::from(p);
        }
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        home.join(".kludge").join("config.toml")
    }

    pub fn load_or_default() -> (Self, Option<String>) {
        let path = Self::path();
        match Self::read(&path) {
            Ok(cfg) => (cfg, None),
            Err(LoadError::Missing) => match Self::write_default(&path) {
                Ok(()) => (Self::default(), None),
                Err(e) => (
                    Self::default(),
                    Some(format!("could not write default config: {e}")),
                ),
            },
            Err(LoadError::Io(e)) => (
                Self::default(),
                Some(format!("could not read {}: {e}", path.display())),
            ),
            Err(LoadError::Parse(e)) => (
                Self::default(),
                Some(format!("invalid config {}: {e}", path.display())),
            ),
        }
    }

    fn read(path: &Path) -> Result<Self, LoadError> {
        if !path.exists() {
            return Err(LoadError::Missing);
        }
        let text = fs::read_to_string(path).map_err(|e| LoadError::Io(e.to_string()))?;
        let cfg: Self = toml::from_str(&text).map_err(|e| LoadError::Parse(e.to_string()))?;
        Ok(cfg)
    }

    fn write_default(path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, DEFAULT_TOML)?;
        Ok(())
    }

    pub fn agent(&self, name: &str) -> Option<&AgentConfig> {
        self.agents.iter().find(|a| a.name == name)
    }

    /// First agent (in config order) whose `roles` list contains `role`.
    /// Used by features that delegate to a role-tagged agent — e.g. the
    /// Git tab asks for the agent with role `"commit"` to draft commit
    /// messages, falling back to whichever the user assigned the role
    /// to (defaults to ollama).
    pub fn agent_with_role(&self, role: &str) -> Option<&AgentConfig> {
        self.agents
            .iter()
            .find(|a| a.roles.iter().any(|r| r == role))
    }

    /// Return the name of the agent the chat should default to when no
    /// explicit `!route` override is set. Phase 1: pick the configured
    /// `default_routing` if it names an agent, otherwise fall back to the
    /// router's fallback, otherwise the first agent in the list.
    pub fn default_agent(&self) -> Option<String> {
        let preferred = self.chat.default_routing.as_str();
        if preferred != "auto" && preferred != "broadcast" && self.agent(preferred).is_some() {
            return Some(preferred.to_string());
        }
        if self.agent(&self.router.fallback).is_some() {
            return Some(self.router.fallback.clone());
        }
        self.agents.first().map(|a| a.name.clone())
    }
}

enum LoadError {
    Missing,
    Io(String),
    Parse(String),
}
