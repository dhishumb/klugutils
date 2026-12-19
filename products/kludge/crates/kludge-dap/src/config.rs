//! The `debug` config document — user-defined launch configurations.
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

/// Top-level shape of the `debug` document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebugConfig {
    /// Whether to write every outbound + inbound DAP message and the
    /// adapter's stderr to the trace file. Default true — debugger
    /// behaviour is opaque enough that the trace is almost always
    /// what you reach for first. Set `trace = false` in the `debug`
    /// document if the log churn is unwanted.
    #[serde(default = "default_trace")]
    pub trace: bool,
    /// Trace destination. Default: the path `main` installed
    /// ([`set_default_trace_path`], `~/.kludge/dap.log`); none in a test.
    #[serde(default)]
    pub trace_path: Option<String>,
    #[serde(default)]
    pub launch: Vec<LaunchConfig>,
    /// 8.21: `[native]` - the native (Rust / C) debugger attached to a
    /// Python app beside debugpy (`crate::native`).
    #[serde(default)]
    pub native: crate::native::NativeConfig,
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
            native: crate::native::NativeConfig::default(),
        }
    }
}

/// Where a trace goes when the `debug` document names no `trace_path`:
/// unset until the binary's `main` calls [`set_default_trace_path`], so a
/// test binary's `DapManager` (built on the default document) keeps its
/// trace in memory - never the real `~/.kludge/dap.log` (8.2).
static DEFAULT_TRACE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The trace file a `debug` document without `trace_path` writes
/// (kludge's `~/.kludge/dap.log`). The first call wins; `main` makes it,
/// a test never does.
pub fn set_default_trace_path(path: PathBuf) {
    let _ = DEFAULT_TRACE.set(path);
}

/// The path [`set_default_trace_path`] installed, `None` before that (a
/// test).
pub fn default_trace_path() -> Option<PathBuf> {
    DEFAULT_TRACE.get().cloned()
}

impl DebugConfig {
    /// Resolve the trace file path: `trace_path` when set, else the
    /// default `main` installed ([`set_default_trace_path`]). `None` when
    /// tracing is off, or with neither (a test: the trace stays in
    /// memory).
    pub fn resolved_trace_path(&self) -> Option<PathBuf> {
        if !self.trace {
            return None;
        }
        if let Some(p) = &self.trace_path {
            return Some(expand_tilde(p));
        }
        default_trace_path()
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
    /// Empty for a launch that runs something else (debugpy's `module`)
    /// and for an attach; left out of the request then.
    #[serde(default)]
    pub program: String,
    /// `launch` (the default, not written out) or `attach`: the request
    /// the actor sends after `initialize`. An attach session's stop
    /// disconnects without killing the program.
    #[serde(default, skip_serializing_if = "LaunchRequest::is_launch")]
    pub request: LaunchRequest,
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
    /// Shell command run before spawning the adapter (e.g. `cargo
    /// build` for Rust, `npm run build` for a TS project). Executed
    /// via `sh -c` after variable expansion, with cwd = the launch's
    /// `cwd`. Non-zero exit aborts the launch with the command's
    /// stdout/stderr surfaced as Output events. Empty / unset = no
    /// pre-launch step.
    #[serde(default)]
    pub pre_launch: Option<String>,
    /// The launching session's child environment (its active profile's
    /// `env` part), set by the caller - never read from the `debug`
    /// document. The adapter process and the `pre_launch` command get
    /// it (a value overrides, an empty value unsets); the `launch`
    /// request's `env` gets its non-empty values, under `env` above
    /// (the launch config is more specific and wins a conflict).
    #[serde(skip)]
    pub extra_env: Vec<(String, String)>,
    /// Where the entry came from: the `debug` document, or a project's
    /// `.vscode/launch.json` ([`crate::vscode`]). Only the launch picker
    /// reads it (to tag the row); never serialized.
    #[serde(skip)]
    pub source: LaunchSource,
}

impl LaunchConfig {
    /// An attach to a program on this machine already listening for a
    /// debugger on `port` (a debug set's app, 8.0): `node = false` is
    /// `python -m debugpy --listen <port>` - a direct connect to the
    /// port (`connect = { host, port }`; kludge-dap spawns nothing) -,
    /// `node = true` is `node --inspect=<port>` through vscode-js-debug
    /// (a `pwa-node` attach on 127.0.0.1). `cwd` is the app's root.
    ///
    /// The debugpy attach asks for `redirectOutput`: without it debugpy
    /// sends none of the program's output, only telemetry (debugpy
    /// 1.8.22, observed). With it pydevd wraps `sys.stdout` / `sys.stderr`
    /// in a tee (`IORedirector`): the original stream still gets every
    /// write, so the launcher's pipe (Issei's pane) loses nothing. A
    /// logging handler built before the attach holds the original
    /// stream object and stays out of the console.
    pub fn attach_to_port(name: String, node: bool, port: u16, cwd: String) -> Self {
        let mut extra: HashMap<String, toml::Value> = HashMap::new();
        let adapter = if node {
            extra.insert("type".into(), toml::Value::String("pwa-node".into()));
            extra.insert("address".into(), toml::Value::String("127.0.0.1".into()));
            extra.insert("port".into(), toml::Value::Integer(port.into()));
            "js-debug"
        } else {
            extra.insert(
                "connect".into(),
                toml::Value::Table(toml::map::Map::from_iter([
                    ("host".to_string(), toml::Value::String("127.0.0.1".into())),
                    ("port".to_string(), toml::Value::Integer(port.into())),
                ])),
            );
            extra.insert("redirectOutput".into(), toml::Value::Boolean(true));
            "debugpy"
        };
        Self {
            name,
            adapter: adapter.into(),
            program: String::new(),
            request: LaunchRequest::Attach,
            args: Vec::new(),
            cwd: Some(cwd),
            env: HashMap::new(),
            extra,
            adapter_command: None,
            adapter_args: None,
            pre_launch: None,
            extra_env: Vec::new(),
            source: LaunchSource::Document,
        }
    }
}

/// The DAP request a [`LaunchConfig`] starts its session with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchRequest {
    /// Start the program under the debugger.
    #[default]
    Launch,
    /// Connect to a program that is already running.
    Attach,
}

impl LaunchRequest {
    /// True for `Launch` (serde leaves the default out).
    pub fn is_launch(&self) -> bool {
        *self == LaunchRequest::Launch
    }

    /// The DAP command name: `launch` / `attach`.
    pub fn command(self) -> &'static str {
        match self {
            LaunchRequest::Launch => "launch",
            LaunchRequest::Attach => "attach",
        }
    }
}

/// Where a [`LaunchConfig`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaunchSource {
    /// A `[[launch]]` entry of the `debug` document.
    #[default]
    Document,
    /// Converted from `<root>/.vscode/launch.json`.
    VsCode,
}

/// The built-in `debug` document: no launch entries, the
/// shape documented in comments.
pub const DEFAULT_DEBUG_TOML: &str = r#"# kludge debug launch configurations (the `debug` config document).
# Edit with `kludge config edit debug`; applies on !reload.
#
# trace      = true                 # DAP message trace (default true)
# trace_path = "~/.kludge/dap.log"
#
# [[launch]]
# name       = "rust: current file"
# adapter    = "lldb-dap"           # lldb-dap | codelldb | delve | debugpy | js-debug
# pre_launch = "cargo build --package ${cargoPackageName} 2>&1"
# program    = "${cargoPackageDir}/target/debug/${cargoPackageName}"
# cwd        = "${cargoPackageDir}"
#
# [launch.extra]
# stopOnEntry = false
#
# Attach to a running program (here: started with
# `python -m debugpy --listen 5678 app.py`). Stopping the session
# disconnects; the program keeps running.
#
# [[launch]]
# name    = "uvicorn (attach)"
# adapter = "debugpy"
# request = "attach"             # default "launch"
# [launch.extra]
# connect = { host = "localhost", port = 5678 }
# justMyCode = false
#
# Rust (pyo3 / maturin) or C code inside a Python app: lldb-dap attaches
# to the same process beside debugpy (a breakpoint in a .rs file stops
# there; <leader> d m turns it on / off for the front app).
#
# [native]
# mode    = "auto"   # auto: attach to an app Issei marks native | off: only <leader> d m
# install = "auto"   # no lldb-dap found: auto (brew install lldb, once) | ask (<leader> d m installs) | off
# adapter = ""       # lldb-dap / lldb-vscode / codelldb path, or connect://127.0.0.1:4711; empty: look
"#;

impl DebugConfig {
    /// Parse the `debug` document's text.
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// `$KLUDGE_DEBUG_CONFIG`, when set: an explicit file that wins over
    /// the store. For tests and isolated daemons only.
    pub fn override_path() -> Option<PathBuf> {
        std::env::var_os("KLUDGE_DEBUG_CONFIG")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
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
    /// `[package].name` from the closest `Cargo.toml` to the current
    /// file (walks up from `file`'s parent dir, falling back to
    /// `workspaceFolder`). Lets a single rust template debug
    /// "whichever package the current file is in" — e.g.
    /// `${workspaceFolder}/target/debug/${cargoPackageName}`. None
    /// when no Cargo.toml is found or it has no `[package]` section
    /// (pure workspaces).
    pub cargo_package_name: Option<String>,
    /// Directory containing the closest `Cargo.toml`. Useful as the
    /// launch's `cwd` so `cargo build` runs in the right package.
    pub cargo_package_dir: Option<String>,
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
        // `pre_launch` runs through `sh -c`: a variable whose value holds a
        // shell character (a crafted file or package name) must not become
        // shell syntax, so such a command is refused, not run.
        out.pre_launch = cfg.pre_launch.as_deref().map(|p| match self.substitute_for_shell(p) {
            Ok(v) => v,
            Err(name) => format!(
                "echo 'pre_launch refused: ${{{name}}} expands to a value with a shell character' >&2; exit 1"
            ),
        });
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

    /// [`Self::substitute`] for a shell command: `Err(name)` when a
    /// variable it uses resolves to a value holding a shell character
    /// (`` ` `` `$` `;` `|` `&` `<` `>` `(` `)` `\` `"` `'`, a newline).
    fn substitute_for_shell(&self, raw: &str) -> Result<String, String> {
        let mut rest = raw;
        while let Some(start) = rest.find("${") {
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else { break };
            let name = &after[..end];
            if let Some(v) = self.resolve(name)
                && v.chars().any(|c| "`$;|&<>()\\\"'\n\r".contains(c))
            {
                return Err(name.to_string());
            }
            rest = &after[end + 1..];
        }
        Ok(self.substitute(raw))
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
            "workspaceFolderBasename" => self
                .workspace_folder
                .as_deref()
                .and_then(|w| std::path::Path::new(w).file_name())
                .and_then(|s| s.to_str())
                .map(String::from),
            "relativeFile" => self.relative_file(),
            "relativeFileDirname" => self.relative_file().map(|r| {
                match std::path::Path::new(&r)
                    .parent()
                    .map(|p| p.display().to_string())
                {
                    Some(d) if !d.is_empty() => d,
                    _ => ".".to_string(),
                }
            }),
            "fileExtname" => self.file.as_deref().map(|f| {
                std::path::Path::new(f)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{e}"))
                    .unwrap_or_default()
            }),
            "cargoPackageName" => self.cargo_package_name.clone(),
            "cargoPackageDir" => self.cargo_package_dir.clone(),
            _ => None,
        }
    }

    /// `file` relative to `workspace_folder` (the whole path when it is
    /// not under it).
    fn relative_file(&self) -> Option<String> {
        let file = self.file.as_deref()?;
        let rel = self
            .workspace_folder
            .as_deref()
            .and_then(|w| std::path::Path::new(file).strip_prefix(w).ok())
            .map(|r| r.display().to_string());
        Some(rel.unwrap_or_else(|| file.to_string()))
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
        // Cargo lookup: walk up from the file's dir if available,
        // else from the workspace folder. The first Cargo.toml with
        // a `[package].name` wins.
        let start = file
            .and_then(|p| p.parent())
            .or(cwd)
            .map(|p| p.to_path_buf());
        if let Some(dir) = start {
            if let Some((name, pkg_dir)) = find_cargo_package(&dir) {
                v.cargo_package_name = Some(name);
                v.cargo_package_dir = Some(pkg_dir.display().to_string());
            }
        }
        v
    }
}

/// Walk up from `start` looking for a `Cargo.toml` whose top-level
/// table has `[package].name`. Returns the resolved `(name, dir)`.
/// Pure workspaces (no `[package]` in the root Cargo.toml) are
/// skipped — caller falls back to None. Reads at most ~5 levels up
/// to bound the work.
fn find_cargo_package(start: &std::path::Path) -> Option<(String, PathBuf)> {
    let mut dir = start.to_path_buf();
    for _ in 0..16 {
        let cargo = dir.join("Cargo.toml");
        if cargo.is_file() {
            if let Ok(text) = std::fs::read_to_string(&cargo) {
                if let Ok(v) = text.parse::<toml::Value>() {
                    if let Some(name) = v
                        .get("package")
                        .and_then(|p| p.get("name"))
                        .and_then(|n| n.as_str())
                    {
                        return Some((name.to_string(), dir));
                    }
                }
            }
        }
        if !dir.pop() {
            break;
        }
    }
    None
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
    fn default_document_parses_to_the_default_config() {
        let c = DebugConfig::parse(DEFAULT_DEBUG_TOML).unwrap();
        assert!(c.trace && c.launch.is_empty() && c.trace_path.is_none());
        let c = DebugConfig::parse(
            "[[launch]]\nname = \"a\"\nadapter = \"lldb-dap\"\nprogram = \"p\"\n",
        )
        .unwrap();
        assert_eq!(c.launch.len(), 1);
        assert!(DebugConfig::parse("[[launch]]\nname = 1\n").is_err());
    }

    /// The default document's commented attach example, uncommented,
    /// is an attach with no program; a launch entry serializes without
    /// a `request` key (so `kludge debug vscode` output is unchanged),
    /// an attach with `request = "attach"`.
    #[test]
    fn the_attach_example_parses_and_launch_is_not_written() {
        let start = DEFAULT_DEBUG_TOML
            .find("# [[launch]]\n# name    = \"uvicorn")
            .unwrap();
        // Up to the `[native]` part (8.21), which has a test of its own.
        let end = DEFAULT_DEBUG_TOML
            .find("#\n# Rust (pyo3")
            .unwrap_or(DEFAULT_DEBUG_TOML.len());
        let example: String = DEFAULT_DEBUG_TOML[start..end]
            .lines()
            .map(|l| l.strip_prefix("# ").unwrap_or(l))
            .collect::<Vec<_>>()
            .join("\n");
        let c = DebugConfig::parse(&example).unwrap_or_else(|e| panic!("{e}\n{example}"));
        let a = &c.launch[0];
        assert_eq!(a.request, LaunchRequest::Attach);
        assert_eq!(a.program, "");
        assert_eq!(a.extra["connect"]["port"], toml::Value::Integer(5678));
        let text = toml::to_string(a).unwrap();
        assert!(text.contains("request = \"attach\""), "{text}");
        let mut l = a.clone();
        l.request = LaunchRequest::Launch;
        assert!(!toml::to_string(&l).unwrap().contains("request"));
        assert!(
            DebugConfig::parse("[[launch]]\nname = \"x\"\nadapter = \"a\"\nrequest = \"bogus\"\n")
                .is_err()
        );
    }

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
            pre_launch: None,
            extra_env: Vec::new(),
            request: Default::default(),
            source: LaunchSource::Document,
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
    fn cargo_package_resolves_from_nested_file() {
        // Build a temp cargo-ish layout: <tmp>/proj/Cargo.toml +
        // <tmp>/proj/src/main.rs. The resolver should walk up from
        // src/ to find the package.
        let tmp = std::env::temp_dir().join(format!(
            "kludge-cargo-test-{}",
            std::process::id()
        ));
        let src = tmp.join("proj").join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            tmp.join("proj").join("Cargo.toml"),
            "[package]\nname = \"sample-proj\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(src.join("main.rs"), "fn main() {}").unwrap();
        let v = LaunchVars::from_file_and_cwd(
            Some(&src.join("main.rs")),
            Some(&tmp.join("proj")),
        );
        assert_eq!(v.cargo_package_name.as_deref(), Some("sample-proj"));
        assert_eq!(
            v.cargo_package_dir.as_deref(),
            Some(tmp.join("proj").display().to_string().as_str()),
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn cargo_package_none_for_pure_workspace() {
        // Workspace root without a [package] section should not be
        // mistaken for the package — but a nested member should
        // still resolve. We just verify the no-package case.
        let tmp = std::env::temp_dir().join(format!(
            "kludge-ws-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(
            tmp.join("Cargo.toml"),
            "[workspace]\nmembers = []\n",
        )
        .unwrap();
        let v = LaunchVars::from_file_and_cwd(None, Some(&tmp));
        assert!(v.cargo_package_name.is_none(), "{:?}", v.cargo_package_name);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn launch_vars_expand_substitutes_pre_launch() {
        let cfg = LaunchConfig {
            name: "x".into(),
            adapter: "lldb-dap".into(),
            program: String::new(),
            args: vec![],
            cwd: None,
            env: HashMap::new(),
            extra: HashMap::new(),
            adapter_command: None,
            adapter_args: None,
            pre_launch: Some("cargo build --package ${cargoPackageName}".into()),
            extra_env: Vec::new(),
            request: Default::default(),
            source: LaunchSource::Document,
        };
        let mut vars = LaunchVars::default();
        vars.cargo_package_name = Some("fib-debug".into());
        let out = vars.expand(&cfg);
        assert_eq!(
            out.pre_launch.as_deref(),
            Some("cargo build --package fib-debug"),
        );
        // A crafted name is never shell syntax: the command is refused
        // (it prints why and fails), and the payload is not in it.
        vars.cargo_package_name = Some("x; touch /tmp/pwned".into());
        let out = vars.expand(&cfg);
        let p = out.pre_launch.unwrap();
        assert!(p.starts_with("echo 'pre_launch refused: ${cargoPackageName}"), "{p}");
        assert!(!p.contains("pwned") && p.ends_with("exit 1"), "{p}");
        // The program / args are not run through a shell: substituted as is.
        assert!(out.program.is_empty());
    }

    #[test]
    fn relative_file_and_ext_variables() {
        let vars = LaunchVars::from_file_and_cwd(
            Some(std::path::Path::new("/proj/src/app/main.py")),
            Some(std::path::Path::new("/proj")),
        );
        assert_eq!(vars.substitute("${relativeFile}"), "src/app/main.py");
        assert_eq!(vars.substitute("${relativeFileDirname}"), "src/app");
        assert_eq!(vars.substitute("${fileExtname}"), ".py");
        assert_eq!(vars.substitute("${workspaceFolderBasename}"), "proj");
        // Still verbatim: no editor selection / line reaches LaunchVars.
        assert_eq!(vars.substitute("${lineNumber} ${selectedText}"), "${lineNumber} ${selectedText}");
        // A file at the root: its dir is `.`; outside the root, the whole path.
        let top = LaunchVars::from_file_and_cwd(
            Some(std::path::Path::new("/proj/Makefile")),
            Some(std::path::Path::new("/proj")),
        );
        assert_eq!(top.substitute("${relativeFileDirname}"), ".");
        assert_eq!(top.substitute("${fileExtname}"), "");
        let out = LaunchVars::from_file_and_cwd(
            Some(std::path::Path::new("/elsewhere/x.go")),
            Some(std::path::Path::new("/proj")),
        );
        assert_eq!(out.substitute("${relativeFile}"), "/elsewhere/x.go");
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
            pre_launch: None,
            extra_env: Vec::new(),
            request: Default::default(),
            source: LaunchSource::Document,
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

/// 8.2: a test never writes the real `~/.kludge`. Every App and editor
/// test built a `DapManager` on the default `debug` document, whose trace
/// went to `~/.kludge/dap.log` ("kludge-dap manager init" lines) until
/// the default path became one only `main` installs.
#[cfg(test)]
mod default_trace_tests {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                out.push((p, text));
            }
        }
    }

    #[test]
    fn a_test_binary_traces_to_no_file_and_only_main_installs_one() {
        assert_eq!(
            super::default_trace_path(),
            None,
            "nothing installs it in a test"
        );
        assert_eq!(super::DebugConfig::default().resolved_trace_path(), None);
        let doc = super::DebugConfig::parse(super::DEFAULT_DEBUG_TOML).unwrap();
        assert_eq!(doc.resolved_trace_path(), None, "the built-in document");
        // A document's own path still wins.
        let own = super::DebugConfig::parse("trace_path = \"/x/t.log\"").unwrap();
        assert_eq!(own.resolved_trace_path(), Some(PathBuf::from("/x/t.log")));

        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = Vec::new();
        for c in std::fs::read_dir(crates).unwrap().flatten() {
            let src = c.path().join("src");
            if src.is_dir() {
                sources(&src, &mut files);
            }
        }
        // Split so this file's own text does not match itself.
        let call = ["set_default", "_trace_path("].concat();
        let mut callers: Vec<String> = files
            .iter()
            .filter(|(p, text)| {
                !p.ends_with("kludge-dap/src/config.rs")
                    && text
                        .lines()
                        .any(|l| l.contains(&call) && !l.trim_start().starts_with("//"))
            })
            .map(|(p, _)| p.strip_prefix(crates).unwrap().display().to_string())
            .collect();
        callers.sort();
        assert_eq!(callers, vec!["kludge-core/src/main.rs".to_string()]);
    }
}
