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
        }
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            mode: "rules".into(),
            fallback: "echo".into(),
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
fallback = "echo"

# Used only when router.mode = "embeddings". Calls a local Ollama instance
# to embed the prompt + each agent's description; picks top_k by cosine
# similarity. Falls back to rules on any error or timeout.
[router.embeddings]
endpoint   = "http://localhost:11434"
model      = "nomic-embed-text"
timeout_ms = 1500
top_k      = 1

# In-process echo agent — handy for testing the chat plumbing without a
# real backend. Always present; remove only if you really mean it.
[[agents]]
name    = "echo"
kind    = "echo"
roles   = ["debug", "fallback"]
weight  = 0.1

# Uncomment and adjust to taste once each agent's ACP binary is on $PATH.
#
# [[agents]]
# name    = "claude"
# kind    = "acp"
# command = ["claude-code-acp"]
# roles   = ["plan", "review", "long-context"]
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
#
# [[agents]]
# name    = "copilot"
# kind    = "acp"
# command = ["gh-copilot-acp"]
# roles   = ["snippet", "completion"]
#
# [[agents]]
# name    = "ollama-local"
# kind    = "acp"
# command = ["ollama-acp", "--model", "qwen2.5-coder:14b"]
# roles   = ["fast", "offline", "snippet"]

# [routes]
# "tab:files,ext:rs" = ["aider", "claude"]
# "tab:http"         = ["claude"]
# "contains:explain" = ["claude"]
# "contains:fix"     = ["aider", "ollama-local"]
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
