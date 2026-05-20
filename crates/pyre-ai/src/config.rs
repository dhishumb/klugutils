// Config loading for pyre-ai.
//
// Lives at the same path as the GUI's config (`~/.pyre/config.toml`)
// under an `[ai]` section. We read it directly rather than going
// through `pyre-config` so the AI binary doesn't transitively pull in
// wgpu / glyphon — keeping the standalone binary small.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::Provider;

/// Top-level `[ai]` config block. Both fields are optional — without
/// a config file we fall back to a single ollama provider at the
/// stock localhost endpoint.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AiConfig {
    /// Name of the provider to use when the user doesn't specify one
    /// on the command line. Resolves to a key in `providers`.
    pub default: Option<String>,
    /// Named providers — `default` selects one of these.
    #[serde(default)]
    pub providers: HashMap<String, ProviderConfig>,
}

/// One provider definition. `kind` picks the back-end; the other fields
/// are interpreted per-kind. Missing fields fall back to sensible
/// defaults (Ollama → localhost; Anthropic → official API URL; OpenAI
/// → `api.openai.com/v1`).
#[derive(Debug, Clone, Deserialize)]
pub struct ProviderConfig {
    pub kind: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

impl ProviderConfig {
    /// Resolve the on-disk config into a runtime `Provider`. Looks up
    /// the API key from the configured env var when present, applies
    /// per-kind URL/model defaults, and rejects unknown kinds.
    pub fn build(&self) -> Result<Provider> {
        let kind = self.kind.to_ascii_lowercase();
        let url = self.url.clone();
        let model = self.model.clone();
        match kind.as_str() {
            "ollama" => Ok(Provider::Ollama {
                url: url.unwrap_or_else(|| "http://localhost:11434".into()),
                // Empty string = "auto-detect at startup via /api/tags".
                // We don't hardcode `llama3.2` because most users won't
                // have that specific model — picking from what they
                // actually pulled is friendlier than a "model not
                // found" on first launch.
                model: model.unwrap_or_default(),
            }),
            "anthropic" | "claude" => {
                let api_key = self.resolve_key("ANTHROPIC_API_KEY")?;
                Ok(Provider::Anthropic {
                    url: url.unwrap_or_else(|| "https://api.anthropic.com".into()),
                    api_key,
                    model: model.unwrap_or_else(|| "claude-sonnet-4-6".into()),
                    max_tokens: self.max_tokens.unwrap_or(4096),
                })
            }
            "openai" | "openai-compat" | "openai_compat" => {
                let api_key = self.resolve_key("OPENAI_API_KEY")?;
                Ok(Provider::Openai {
                    url: url.unwrap_or_else(|| "https://api.openai.com/v1".into()),
                    api_key,
                    model: model.unwrap_or_else(|| "gpt-4o".into()),
                })
            }
            other => bail!("unknown ai provider kind: {other:?}"),
        }
    }

    /// Find the API key: explicit `api_key` wins, then `api_key_env`,
    /// then the per-kind default env var. Empty string when nothing
    /// is set — providers that require a key fail at request time
    /// with a clearer message than "empty header".
    fn resolve_key(&self, default_env: &str) -> Result<String> {
        if let Some(k) = &self.api_key {
            return Ok(k.clone());
        }
        let env = self
            .api_key_env
            .clone()
            .unwrap_or_else(|| default_env.to_string());
        match std::env::var(&env) {
            Ok(v) => Ok(v),
            Err(_) => Ok(String::new()),
        }
    }
}

impl AiConfig {
    /// Standard config path with a tilde-expanded `~` for nicer error
    /// messages. Honours `$XDG_CONFIG_HOME/pyre/config.toml` first to
    /// match `pyre-config`'s search order.
    pub fn default_path() -> PathBuf {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
            let p = PathBuf::from(x).join("pyre/config.toml");
            if p.exists() {
                return p;
            }
        }
        let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
        PathBuf::from(home).join(".pyre/config.toml")
    }

    /// Load and parse the `[ai]` block. Returns the default config (a
    /// single Ollama localhost provider) when the file is missing or
    /// has no `[ai]` section.
    pub fn load(path: &std::path::Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::with_default_ollama());
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("read config {}", path.display()))?;
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default)]
            ai: AiConfig,
        }
        let parsed: Wrapper = toml::from_str(&text)
            .with_context(|| format!("parse {}", path.display()))?;
        let mut ai = parsed.ai;
        if ai.providers.is_empty() {
            ai = Self::with_default_ollama();
        }
        Ok(ai)
    }

    /// Hardcoded fallback for the "no config file, no [ai] section"
    /// case. Single provider `ollama` pointing at the stock endpoint —
    /// works out of the box if the user has Ollama running.
    pub fn with_default_ollama() -> Self {
        let mut providers = HashMap::new();
        providers.insert(
            "ollama".to_string(),
            ProviderConfig {
                kind: "ollama".into(),
                url: None,
                model: None,
                api_key: None,
                api_key_env: None,
                max_tokens: None,
            },
        );
        Self { default: Some("ollama".into()), providers }
    }

    /// Resolve a provider name (or the configured default) into a
    /// runtime `Provider`. `override_name` comes from the CLI flag.
    pub fn pick(&self, override_name: Option<&str>) -> Result<(String, Provider)> {
        let name = override_name
            .map(|s| s.to_string())
            .or_else(|| self.default.clone())
            .or_else(|| self.providers.keys().next().cloned())
            .context("no providers configured under [ai]")?;
        let cfg = self
            .providers
            .get(&name)
            .with_context(|| format!("provider {name:?} not found under [ai.providers]"))?;
        Ok((name, cfg.build()?))
    }
}

