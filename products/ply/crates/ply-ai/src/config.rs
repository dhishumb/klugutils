// Config loading for ply-ai.
//
// Lives at the same path as the GUI's config (`~/.ply/config.toml`)
// under an `[ai]` section. We read it directly rather than going
// through `ply-config` so the AI binary doesn't transitively pull in
// wgpu / glyphon — keeping the standalone binary small.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::Provider;

/// The config file as ply-ai sees it: the `[ai]` table, the rest ignored.
#[derive(Deserialize)]
struct ConfigFile {
    #[serde(default)]
    ai: AiConfig,
}

/// Top-level `[ai]` config block. Every field is optional — without
/// a config file we fall back to a single ollama provider at the
/// stock localhost endpoint.
///
/// Resolution order for "which provider is active now":
///   1. `--provider <name>` on the CLI (or `PLY_AI_PROVIDER` env)
///   2. The active profile's `default` (profile picked by `--profile`,
///      `PLY_AI_PROFILE`, or `[ai].default_profile`)
///   3. `[ai].default` (legacy: works without any profile)
///   4. The first key in `[ai.providers]` if anything's defined
///
/// Profiles let one config serve multiple environments — at home you
/// might default to `claude` or `ollama`; at work where outbound
/// traffic is firewalled you swap to `copilot` or a corporate gateway,
/// without editing the providers themselves.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AiConfig {
    /// Legacy single-pick default — still honoured if no profile is
    /// active. Resolves to a key in `providers`.
    pub default: Option<String>,
    /// Name of the profile to activate when `--profile` and
    /// `PLY_AI_PROFILE` are both unset.
    pub default_profile: Option<String>,
    /// Named profiles — each picks a provider via its own `default`.
    #[serde(default)]
    pub profiles: HashMap<String, ProfileConfig>,
    /// Named providers — `default` or a profile's `default` selects
    /// one of these.
    #[serde(default)]
    pub providers: HashMap<String, ProviderConfig>,
}

/// `[ai.profiles.<name>]` block. Currently just routes to a default
/// provider; future fields could add per-profile system-prompt
/// overrides, per-profile env-var allowlists, etc.
#[derive(Debug, Clone, Deserialize)]
pub struct ProfileConfig {
    /// Provider name (must exist in `[ai.providers]`) this profile
    /// uses when no explicit `--provider` is given.
    pub default: Option<String>,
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
    // ---- Copilot-specific knobs (ignored by other kinds) ----
    /// Path to the `gh` CLI binary; default `"gh"` (PATH lookup).
    #[serde(default)]
    pub gh_bin: Option<String>,
    /// Token-exchange URL; default
    /// `https://api.github.com/copilot_internal/v2/token`. Override
    /// only if you're routing Copilot through a corporate proxy that
    /// rewrites GitHub's hostnames.
    #[serde(default)]
    pub token_exchange_url: Option<String>,
    /// `Editor-Version` header Copilot requires. Defaults to
    /// `ply/<version>`. Pretending to be `vscode/1.x` works too if
    /// your corp policy whitelists specific integrations.
    #[serde(default)]
    pub editor_version: Option<String>,
    /// `Copilot-Integration-Id` header — Copilot uses this to gate
    /// which set of features the request can touch. `"vscode-chat"`
    /// works for normal chat completions.
    #[serde(default)]
    pub integration_id: Option<String>,
    /// aalpaca: path to the `aalpaca` binary to auto-start when the server
    /// isn't up (default: `aalpaca` on PATH).
    #[serde(default)]
    pub bin: Option<String>,
    /// aalpaca: `--config` for the auto-started server.
    #[serde(default)]
    pub config: Option<String>,
    /// aalpaca: `x-aalpaca-workload-tier` header, if the policy uses tiers.
    #[serde(default)]
    pub tier: Option<String>,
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
            "aalpaca" => Ok(Provider::Aalpaca {
                url: url.unwrap_or_else(|| "http://127.0.0.1:11435".into()),
                model: model.unwrap_or_default(),
                user: std::env::var("USER").unwrap_or_else(|_| "ply".into()),
                tier: self.tier.clone(),
                bin: self.bin.clone().unwrap_or_else(|| "aalpaca".into()),
                config: self.config.clone(),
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
            "copilot" | "github-copilot" => {
                // Copilot's free model tier is the typical reason a user
                // chooses this kind — default to `gpt-4o-mini` since
                // it's universally available on a Copilot license and
                // doesn't burn paid-tier credits.
                Ok(Provider::Copilot {
                    gh_bin: self.gh_bin.clone().unwrap_or_else(|| "gh".into()),
                    api_url: url.unwrap_or_else(|| "https://api.githubcopilot.com".into()),
                    token_exchange_url: self.token_exchange_url.clone().unwrap_or_else(|| {
                        "https://api.github.com/copilot_internal/v2/token".into()
                    }),
                    editor_version: self
                        .editor_version
                        .clone()
                        .unwrap_or_else(crate::default_copilot_editor_version),
                    integration_id: self
                        .integration_id
                        .clone()
                        .unwrap_or_else(|| "vscode-chat".into()),
                    model: model.unwrap_or_else(|| "gpt-4o-mini".into()),
                    token_cache: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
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
    /// messages. Honours `$XDG_CONFIG_HOME/ply/config.toml` first to
    /// match `ply-config`'s search order.
    pub fn default_path() -> PathBuf {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
            let p = PathBuf::from(x).join("ply/config.toml");
            if p.exists() {
                return p;
            }
        }
        // Ply's folder: ~/.klugutils/data/ply.
        ply_config::paths::in_home("config.toml")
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
        Self::parse(&text).with_context(|| format!("parse {}", path.display()))
    }

    /// The `[ai]` block of a config file's text, as [`AiConfig::load`]
    /// reads it: no provider means the stock ollama one.
    pub fn parse(text: &str) -> Result<Self> {
        let parsed: ConfigFile = toml::from_str(text)?;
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
                gh_bin: None,
                token_exchange_url: None,
                editor_version: None,
                integration_id: None,
                bin: None,
                config: None,
                tier: None,
            },
        );
        Self {
            default: Some("ollama".into()),
            default_profile: None,
            profiles: HashMap::new(),
            providers,
        }
    }

    /// Hardcoded fallback for tests + the "no config file" path.
    /// Same shape as `with_default_ollama` but factored separately so
    /// tests can override fields without touching the production
    /// default.
    #[cfg(test)]
    pub fn with_providers(providers: HashMap<String, ProviderConfig>) -> Self {
        Self {
            default: None,
            default_profile: None,
            profiles: HashMap::new(),
            providers,
        }
    }

    /// Active profile name: `override_profile` (CLI) wins, then
    /// `PLY_AI_PROFILE` env, then `[ai].default_profile`. `None`
    /// means "no profile in effect" — fall through to the legacy
    /// `[ai].default` resolution.
    pub fn active_profile(&self, override_profile: Option<&str>) -> Option<String> {
        if let Some(p) = override_profile
            && !p.is_empty()
        {
            return Some(p.to_string());
        }
        if let Ok(p) = std::env::var("PLY_AI_PROFILE")
            && !p.trim().is_empty()
        {
            return Some(p.trim().to_string());
        }
        self.default_profile.clone()
    }

    /// Resolve a provider into a runtime `Provider`. Honours
    /// (in order):
    ///   1. `override_provider` (the CLI's `--provider` flag).
    ///   2. The active profile's `default` (profile chosen via
    ///      `override_profile` / `PLY_AI_PROFILE` / `default_profile`).
    ///   3. `[ai].default`.
    ///   4. The first provider key in `providers`.
    ///
    /// Returns the resolved provider name + a tuple including the
    /// active profile (if any) so the REPL banner can show
    /// `ply-ai — copilot/gpt-4o-mini (work · copilot)`.
    pub fn pick(
        &self,
        override_provider: Option<&str>,
        override_profile: Option<&str>,
    ) -> Result<(String, Option<String>, Provider)> {
        let profile_name = self.active_profile(override_profile);
        // Validate the named profile exists when one was requested — a
        // typo'd `--profile work` shouldn't silently fall through to
        // a `[ai].default` that might not be the right machine.
        if let Some(name) = profile_name.as_ref()
            && !self.profiles.contains_key(name)
            && override_profile.map(|s| !s.is_empty()).unwrap_or(false)
        {
            bail!(
                "profile {name:?} not found under [ai.profiles]; \
                     known: {:?}",
                self.profiles.keys().collect::<Vec<_>>()
            );
        }

        let provider_name = override_provider
            .map(|s| s.to_string())
            .or_else(|| {
                profile_name
                    .as_ref()
                    .and_then(|p| self.profiles.get(p))
                    .and_then(|p| p.default.clone())
            })
            .or_else(|| self.default.clone())
            .or_else(|| self.providers.keys().next().cloned())
            .context("no providers configured under [ai]")?;
        let cfg = self.providers.get(&provider_name).with_context(|| {
            format!("provider {provider_name:?} not found under [ai.providers]")
        })?;
        Ok((provider_name, profile_name, cfg.build()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_provider(kind: &str) -> ProviderConfig {
        ProviderConfig {
            kind: kind.into(),
            url: None,
            model: None,
            api_key: None,
            api_key_env: None,
            max_tokens: None,
            gh_bin: None,
            token_exchange_url: None,
            editor_version: None,
            integration_id: None,
            bin: None,
            config: None,
            tier: None,
        }
    }

    #[test]
    fn pick_uses_profile_default() {
        let mut providers = HashMap::new();
        providers.insert("ollama".into(), empty_provider("ollama"));
        providers.insert("claude".into(), empty_provider("anthropic"));
        let mut cfg = AiConfig::with_providers(providers);
        cfg.profiles.insert(
            "home".into(),
            ProfileConfig {
                default: Some("claude".into()),
            },
        );
        cfg.default_profile = Some("home".into());
        let (name, profile, _provider) = cfg.pick(None, None).unwrap();
        assert_eq!(name, "claude");
        assert_eq!(profile.as_deref(), Some("home"));
    }

    #[test]
    fn pick_provider_override_beats_profile() {
        let mut providers = HashMap::new();
        providers.insert("ollama".into(), empty_provider("ollama"));
        providers.insert("claude".into(), empty_provider("anthropic"));
        let mut cfg = AiConfig::with_providers(providers);
        cfg.profiles.insert(
            "home".into(),
            ProfileConfig {
                default: Some("claude".into()),
            },
        );
        cfg.default_profile = Some("home".into());
        let (name, _, _) = cfg.pick(Some("ollama"), None).unwrap();
        assert_eq!(name, "ollama");
    }

    #[test]
    fn pick_unknown_profile_errors() {
        let mut providers = HashMap::new();
        providers.insert("ollama".into(), empty_provider("ollama"));
        let cfg = AiConfig::with_providers(providers);
        // Empty-profile sentinel doesn't trip the lookup; a real name does.
        assert!(cfg.pick(None, Some("nope")).is_err());
    }

    use ply_config::template::{
        CONFIG_TEMPLATE, Mentions, serde_fields, starter, uncomment_defaults,
    };

    /// What a config does: the picks, the profiles, and each provider as
    /// it is built (URL, model and key defaults applied).
    type Effect = (
        Option<String>,
        Option<String>,
        Vec<String>,
        Vec<(String, String)>,
    );

    fn effect(ai: &AiConfig) -> Effect {
        let mut profiles: Vec<String> = ai.profiles.keys().cloned().collect();
        profiles.sort();
        let mut providers: Vec<(String, String)> = ai
            .providers
            .iter()
            .map(|(n, p)| (n.clone(), format!("{:?}", p.build().unwrap())))
            .collect();
        providers.sort();
        (
            ai.default.clone(),
            ai.default_profile.clone(),
            profiles,
            providers,
        )
    }

    #[test]
    fn every_ai_key_is_in_the_template() {
        let m = Mentions::of(CONFIG_TEMPLATE);
        assert_eq!(serde_fields::<ConfigFile>(), ["ai"]);
        assert!(
            m.headers.iter().any(|h| h == "ai"),
            "no [ai] in config.toml"
        );
        let top = serde_fields::<AiConfig>();
        let profile = serde_fields::<ProfileConfig>();
        let provider = serde_fields::<ProviderConfig>();
        assert!(!top.is_empty() && !profile.is_empty() && !provider.is_empty());
        // `profiles` and `providers` are tables of tables, named by a
        // profile's or provider's header; their fields are named in one.
        let in_some = |prefix: &str, key: &str| {
            m.keys
                .iter()
                .any(|(s, k)| s.starts_with(prefix) && k == key)
        };
        let mut missing: Vec<String> = top
            .iter()
            .filter(|k| !m.names("ai", k))
            .map(|k| format!("ai.{k}"))
            .collect();
        missing.extend(
            profile
                .iter()
                .filter(|k| !in_some("ai.profiles.", k))
                .map(|k| format!("ai.profiles.<name>.{k}")),
        );
        missing.extend(
            provider
                .iter()
                .filter(|k| !in_some("ai.providers.", k))
                .map(|k| format!("ai.providers.<name>.{k}")),
        );
        assert!(
            missing.is_empty(),
            "accepted by ply-ai but not a line in config.toml: {missing:?}"
        );
        // The other way: nothing under [ai] the parser would ignore.
        for (section, key) in m.keys.iter().filter(|(s, _)| s.starts_with("ai")) {
            let fields = if section == "ai" {
                top
            } else if section.starts_with("ai.profiles.") {
                profile
            } else if section.starts_with("ai.providers.") {
                provider
            } else {
                panic!("config.toml has a table [{section}] ply-ai doesn't read");
            };
            assert!(
                fields.contains(&key.as_str()),
                "config.toml names {section}.{key}, which ply-ai ignores"
            );
        }
        // Every kind `build` takes has an example.
        for kind in ["ollama", "anthropic", "openai", "copilot", "aalpaca"] {
            assert!(
                CONFIG_TEMPLATE.contains(&format!("kind = \"{kind}\"")),
                "no provider of kind {kind} in config.toml"
            );
        }
    }

    #[test]
    fn the_template_s_ai_lines_are_the_built_in_defaults() {
        let stock = effect(&AiConfig::with_default_ollama());
        // As written, and with every default line made live: the stock
        // ollama provider.
        assert_eq!(effect(&AiConfig::parse(CONFIG_TEMPLATE).unwrap()), stock);
        let live = uncomment_defaults(CONFIG_TEMPLATE);
        let ai = AiConfig::parse(&live).unwrap();
        assert_eq!(ai.providers.len(), 1, "the ollama table is a default line");
        assert_eq!(effect(&ai), stock);

        // Each example provider states its kind's defaults: built from the
        // template's lines, it is the provider built from its kind alone.
        // Placeholders (`<…>`) and settings with no default are left out.
        let ai_part = &CONFIG_TEMPLATE[CONFIG_TEMPLATE.find("\n[ai]\n").unwrap()..];
        let mut examples = String::new();
        for line in ai_part.lines() {
            let t = line.trim_start_matches(['#', ' ']);
            let key: String = t
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let assignment = !key.is_empty() && t[key.len()..].trim_start().starts_with('=');
            if t.starts_with("[ai.providers.") || (assignment && !t.contains('<')) {
                if ["config", "default", "default_profile"].contains(&key.as_str()) {
                    continue;
                }
                examples.push_str(t);
                examples.push('\n');
            }
        }
        let parsed: HashMap<String, ProviderConfig> =
            toml::from_str::<HashMap<String, HashMap<String, ProviderConfig>>>(
                &examples.replace("[ai.providers.", "[providers."),
            )
            .unwrap_or_else(|e| panic!("{e}\n{examples}"))
            .remove("providers")
            .unwrap();
        assert_eq!(parsed.len(), 5, "{examples}");
        for (name, p) in &parsed {
            assert_eq!(
                format!("{:?}", p.build().unwrap()),
                format!("{:?}", empty_provider(&p.kind).build().unwrap()),
                "[ai.providers.{name}] in config.toml says another default than ply-ai's"
            );
        }
    }

    #[test]
    fn a_fresh_install_s_ai_config_is_what_it_was() {
        // The installer's starter up to 3.27.0 spelled the ollama provider
        // out; the template leaves it to the default. Same effect.
        let old = include_str!("../../ply-config/testdata/starter-3.27.toml");
        let was = AiConfig::parse(old).unwrap();
        assert_eq!(was.providers.len(), 1);
        assert_eq!(effect(&AiConfig::parse(&starter()).unwrap()), effect(&was));
    }

    #[test]
    fn pick_legacy_default_without_profile_still_works() {
        let mut providers = HashMap::new();
        providers.insert("ollama".into(), empty_provider("ollama"));
        let mut cfg = AiConfig::with_providers(providers);
        cfg.default = Some("ollama".into());
        let (name, profile, _) = cfg.pick(None, None).unwrap();
        assert_eq!(name, "ollama");
        assert!(profile.is_none());
    }
}
