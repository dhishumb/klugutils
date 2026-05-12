//! `~/.kludge/debug.toml` — user-defined launch configurations.
//!
//! ```toml
//! [[launch]]
//! name = "rust-bin"
//! adapter = "codelldb"
//! program = "target/debug/kludge"
//! args = []
//! cwd = "."
//! ```
//!
//! Adapter discovery (binary path + how to spawn it) is keyed off the
//! `adapter` field. v1 ships with codelldb; later commits register
//! `delve` (Go), `debugpy` (Python), `js-debug` (Node/JS/TS).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Top-level `~/.kludge/debug.toml` shape.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DebugConfig {
    #[serde(default)]
    pub launch: Vec<LaunchConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchConfig {
    pub name: String,
    pub adapter: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Free-form pass-through for adapter-specific launch keys
    /// (e.g. codelldb's `sourceMap`, debugpy's `console`). Set under
    /// the nested `[launch.extra]` table — keys are merged verbatim
    /// into the DAP `launch` request's arguments.
    #[serde(default)]
    pub extra: HashMap<String, toml::Value>,
}

/// Load `~/.kludge/debug.toml` or its sibling at `$KLUDGE_DEBUG_CONFIG`.
/// Missing file → empty config (not an error — most users won't have
/// one until they actually want to debug something).
pub fn load_config() -> (DebugConfig, Option<String>) {
    let path = if let Ok(p) = std::env::var("KLUDGE_DEBUG_CONFIG") {
        PathBuf::from(p)
    } else {
        match dirs::home_dir() {
            Some(h) => h.join(".kludge").join("debug.toml"),
            None => return (DebugConfig::default(), None),
        }
    };
    if !path.exists() {
        return (DebugConfig::default(), None);
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<DebugConfig>(&text) {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                DebugConfig::default(),
                Some(format!("debug.toml: parse: {e}")),
            ),
        },
        Err(e) => (
            DebugConfig::default(),
            Some(format!("debug.toml: read: {e}")),
        ),
    }
}

/// Map a file extension to a default adapter name. The Editor tab's
/// "F5 with no explicit config" path consults this to pick what
/// adapter to drive when the user just wants to debug whatever's
/// open. Users with a `debug.toml` config skip this entirely.
pub fn lang_for_ext(ext: &str) -> Option<&'static str> {
    match ext {
        "rs" => Some("codelldb"),
        "go" => Some("delve"),
        "py" => Some("debugpy"),
        "js" | "ts" | "jsx" | "tsx" => Some("js-debug"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_config() {
        let raw = r#"
            [[launch]]
            name = "rust-bin"
            adapter = "codelldb"
            program = "target/debug/kludge"
            args = []
        "#;
        let cfg: DebugConfig = toml::from_str(raw).unwrap();
        assert_eq!(cfg.launch.len(), 1);
        assert_eq!(cfg.launch[0].name, "rust-bin");
        assert_eq!(cfg.launch[0].adapter, "codelldb");
    }

    #[test]
    fn parses_extra_passthrough() {
        let raw = r#"
            [[launch]]
            name = "rust-bin"
            adapter = "codelldb"
            program = "x"

            [launch.extra]
            sourceMap = { "/src" = "/build" }
            stopOnEntry = true
        "#;
        let cfg: DebugConfig = toml::from_str(raw).unwrap();
        assert!(cfg.launch[0].extra.contains_key("sourceMap"));
        assert!(cfg.launch[0].extra.contains_key("stopOnEntry"));
    }

    #[test]
    fn lang_for_ext_known() {
        assert_eq!(lang_for_ext("rs"), Some("codelldb"));
        assert_eq!(lang_for_ext("py"), Some("debugpy"));
        assert_eq!(lang_for_ext("zig"), None);
    }
}
