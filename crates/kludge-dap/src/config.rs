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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebugConfig {
    /// Whether to write every outbound + inbound DAP message and the
    /// adapter's stderr to the trace file. Default true — debugger
    /// behaviour is opaque enough that the trace is almost always
    /// what you reach for first. Set `trace = false` in
    /// `~/.kludge/debug.toml` if the log churn is unwanted.
    #[serde(default = "default_trace")]
    pub trace: bool,
    /// Trace destination. Default `~/.kludge/dap.log`.
    #[serde(default)]
    pub trace_path: Option<String>,
    #[serde(default)]
    pub launch: Vec<LaunchConfig>,
}

fn default_trace() -> bool {
    true
}

impl Default for DebugConfig {
    fn default() -> Self {
        Self {
            trace: default_trace(),
            trace_path: None,
            launch: Vec::new(),
        }
    }
}

impl DebugConfig {
    /// Resolve the trace file path. Defaults to `~/.kludge/dap.log`
    /// when `trace_path` isn't set. Returns `None` if tracing is
    /// disabled OR the home directory is unavailable.
    pub fn resolved_trace_path(&self) -> Option<PathBuf> {
        if !self.trace {
            return None;
        }
        if let Some(p) = &self.trace_path {
            return Some(expand_tilde(p));
        }
        let home = dirs::home_dir()?;
        Some(home.join(".kludge").join("dap.log"))
    }
}

fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(p)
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
    /// Optional override for the adapter spawn command. If set,
    /// kludge spawns this exact binary instead of resolving from
    /// the `adapter` name. Use for adapters that ship as Node
    /// scripts (`adapter_command = "node"`, `adapter_args = ["/path/
    /// to/dapDebugServer.js"]`), pinned codelldb paths, or custom
    /// wrapper scripts.
    #[serde(default)]
    pub adapter_command: Option<String>,
    #[serde(default)]
    pub adapter_args: Option<Vec<String>>,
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

/// One placeholder substitution applied to every string field in a
/// [`LaunchConfig`] before it's sent to the adapter. Modelled on the
/// VSCode launch.json variable conventions so existing user
/// muscle memory carries over.
#[derive(Clone, Debug, Default)]
pub struct LaunchVars {
    /// Absolute path of the file currently focused in the editor.
    pub file: Option<String>,
    /// Directory containing `file`.
    pub file_dirname: Option<String>,
    /// Filename portion of `file` (no directory).
    pub file_basename: Option<String>,
    /// File basename without its extension.
    pub file_basename_no_ext: Option<String>,
    /// Workspace root — defaults to the current working directory at
    /// kludge startup. Users can override per-config via `cwd`.
    pub workspace_folder: Option<String>,
}

impl LaunchVars {
    /// Apply substitutions to every string field in `cfg`. Unknown
    /// `${...}` references are left in place verbatim so the user
    /// can see what didn't resolve.
    pub fn expand(&self, cfg: &LaunchConfig) -> LaunchConfig {
        let s = |v: &str| -> String { self.substitute(v) };
        let mut out = cfg.clone();
        out.program = s(&cfg.program);
        out.args = cfg.args.iter().map(|a| s(a)).collect();
        out.cwd = cfg.cwd.as_deref().map(s);
        out.env = cfg
            .env
            .iter()
            .map(|(k, v)| (k.clone(), self.substitute(v)))
            .collect();
        out.extra = cfg
            .extra
            .iter()
            .map(|(k, v)| (k.clone(), self.substitute_toml(v.clone())))
            .collect();
        out
    }

    fn substitute(&self, raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            if let Some(end) = after.find('}') {
                let name = &after[..end];
                match self.resolve(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        // Leave unresolved tokens verbatim so the
                        // user can see what was missing in the
                        // resulting status message.
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            } else {
                out.push_str("${");
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }

    fn substitute_toml(&self, v: toml::Value) -> toml::Value {
        match v {
            toml::Value::String(s) => toml::Value::String(self.substitute(&s)),
            toml::Value::Array(a) => {
                toml::Value::Array(a.into_iter().map(|v| self.substitute_toml(v)).collect())
            }
            toml::Value::Table(t) => {
                let mut out = toml::value::Table::new();
                for (k, v) in t {
                    out.insert(k, self.substitute_toml(v));
                }
                toml::Value::Table(out)
            }
            other => other,
        }
    }

    fn resolve(&self, name: &str) -> Option<String> {
        match name {
            "file" => self.file.clone(),
            "fileDirname" => self.file_dirname.clone(),
            "fileBasename" => self.file_basename.clone(),
            "fileBasenameNoExtension" => self.file_basename_no_ext.clone(),
            "workspaceFolder" => self.workspace_folder.clone(),
            _ => None,
        }
    }

    /// Convenience: populate from a current editor file path + cwd.
    pub fn from_file_and_cwd(file: Option<&std::path::Path>, cwd: Option<&std::path::Path>) -> Self {
        let mut v = Self::default();
        if let Some(p) = file {
            v.file = Some(p.display().to_string());
            v.file_dirname = p.parent().map(|d| d.display().to_string());
            v.file_basename = p
                .file_name()
                .and_then(|s| s.to_str())
                .map(String::from);
            v.file_basename_no_ext = p
                .file_stem()
                .and_then(|s| s.to_str())
                .map(String::from);
        }
        v.workspace_folder = cwd.map(|p| p.display().to_string());
        v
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

    #[test]
    fn launch_vars_expand_substitutes_program_and_args() {
        let cfg = LaunchConfig {
            name: "x".into(),
            adapter: "debugpy".into(),
            program: "${file}".into(),
            args: vec!["--cwd".into(), "${fileDirname}".into()],
            cwd: Some("${workspaceFolder}".into()),
            env: HashMap::new(),
            extra: HashMap::new(),
            adapter_command: None,
            adapter_args: None,
        };
        let vars = LaunchVars::from_file_and_cwd(
            Some(std::path::Path::new("/proj/src/main.py")),
            Some(std::path::Path::new("/proj")),
        );
        let out = vars.expand(&cfg);
        assert_eq!(out.program, "/proj/src/main.py");
        assert_eq!(out.args, vec!["--cwd".to_string(), "/proj/src".into()]);
        assert_eq!(out.cwd, Some("/proj".into()));
    }

    #[test]
    fn launch_vars_unknown_token_kept_verbatim() {
        let vars = LaunchVars::default();
        assert_eq!(vars.substitute("hello ${nope} world"), "hello ${nope} world");
    }

    #[test]
    fn launch_vars_substitutes_inside_extra() {
        let mut extra = HashMap::new();
        extra.insert("program".into(), toml::Value::String("${file}".into()));
        let cfg = LaunchConfig {
            name: "x".into(),
            adapter: "debugpy".into(),
            program: String::new(),
            args: vec![],
            cwd: None,
            env: HashMap::new(),
            extra,
            adapter_command: None,
            adapter_args: None,
        };
        let vars = LaunchVars::from_file_and_cwd(
            Some(std::path::Path::new("/proj/main.py")),
            None,
        );
        let out = vars.expand(&cfg);
        assert_eq!(
            out.extra.get("program"),
            Some(&toml::Value::String("/proj/main.py".into()))
        );
    }
}
