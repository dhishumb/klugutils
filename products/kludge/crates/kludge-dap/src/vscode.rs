//! `<root>/.vscode/launch.json` read as kludge launch configurations.
//!
//! A VS Code user arriving with a project that already has a
//! `launch.json` gets its configurations in the `F5` picker, after the
//! `debug` document's own `[[launch]]` entries, and `kludge debug vscode`
//! prints them as `[[launch]]` TOML to paste into that document.
//!
//! The conversion is pure ([`convert`]); [`import_launch_json`] adds the
//! one file read. The file is JSONC (comments, trailing commas), parsed
//! by an in-crate stripper in front of `serde_json`. `request: "launch"`
//! and `"attach"` configurations convert (the config's
//! [`crate::LaunchRequest`] is the request the actor sends); the VS Code
//! `type` picks the adapter ([`adapter_for`]). Keys kludge does not map
//! pass through `extra` to the DAP `launch` / `attach` request verbatim,
//! which is what VS Code sends too.
//!
//! Variables only the import can know (`${workspaceFolder}` = the root,
//! `${userHome}`, `${env:NAME}`, `${command:python.interpreterPath}`)
//! resolve here; the per-file ones (`${file}`, `${relativeFile}`, ...)
//! stay for [`crate::LaunchVars`] at launch time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::config::{LaunchConfig, LaunchRequest, LaunchSource};

/// What a `launch.json` converted to.
#[derive(Debug, Clone, Default)]
pub struct Imported {
    /// The converted configurations, in file order.
    pub configs: Vec<LaunchConfig>,
    /// `(name, why)` for every configuration left out.
    pub skipped: Vec<(String, String)>,
    /// `(name, note)`: what a converted configuration lost or had
    /// guessed (a `preLaunchTask`, dropped gdb settings, a cargo
    /// program default). Not shown by the picker; `kludge debug vscode`
    /// prints them as comments.
    pub notes: Vec<(String, String)>,
}

/// The adapters a VS Code `type` can map to, for the skip message.
const ADAPTERS: &str = "debugpy, js-debug, delve, codelldb, lldb-dap";

/// The interpreter variable VS Code's Python extension answers.
const PY_INTERPRETER_VAR: &str = "${command:python.interpreterPath}";

/// The kludge adapter for a VS Code launch `type`, if any.
pub fn adapter_for(ty: &str) -> Option<&'static str> {
    match ty {
        "debugpy" | "python" => Some("debugpy"),
        "node" | "pwa-node" | "node-terminal" => Some("js-debug"),
        "go" => Some("delve"),
        "lldb" => Some("codelldb"),
        "lldb-dap" | "lldb-vscode" | "cppdbg" | "cppvsdbg" => Some("lldb-dap"),
        _ => None,
    }
}

/// `<root>/.vscode/launch.json` converted to kludge launch configs, with
/// `${env:..}` read from the process environment. `Ok(None)` when there
/// is no such file; `Err` names a parse error with its line.
pub fn import_launch_json(root: &Path) -> Result<Option<Imported>, String> {
    import_launch_json_with(root, &|k| std::env::var(k).ok())
}

/// [`import_launch_json`] with `${env:..}` / `$VIRTUAL_ENV` read through
/// `env` (the editor passes the session's child env over the process's).
pub fn import_launch_json_with(
    root: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Imported>, String> {
    let path = root.join(".vscode").join("launch.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let settings = std::fs::read_to_string(root.join(".vscode").join("settings.json")).ok();
    convert(&text, root, settings.as_deref(), env).map(Some)
}

/// The pure half: the file's text (JSONC) + the root + the
/// `settings.json` text, if any, with `${env:..}` read through `env`.
pub fn convert(
    text: &str,
    root: &Path,
    settings: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Imported, String> {
    let doc = parse_jsonc(text)?;
    let mut out = Imported::default();
    let Some(doc) = doc.as_object() else {
        return Err("line 1: expected an object with `configurations`".into());
    };
    let settings = settings.and_then(|s| parse_jsonc(s).ok());
    let configs = doc
        .get("configurations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for c in configs {
        let Some(obj) = c.as_object() else { continue };
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("(unnamed)")
            .to_string();
        let ctx = Ctx {
            root,
            env,
            settings: settings.as_ref(),
        };
        match convert_one(obj.clone(), &name, &ctx) {
            Ok((cfg, notes)) => {
                out.notes
                    .extend(notes.into_iter().map(|n| (name.clone(), n)));
                out.configs.push(cfg);
            }
            Err(why) => out.skipped.push((name, why)),
        }
    }
    for c in doc
        .get("compounds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = c
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("(unnamed compound)")
            .to_string();
        out.skipped
            .push((name, "compound: start its parts one by one".into()));
    }
    Ok(out)
}

/// The picker's list: the `debug` document's entries, then the imported
/// ones whose name no document entry has. Returns the list and every
/// skipped `(name, why)` - the import's own and the duplicates.
pub fn merge(
    document: Vec<LaunchConfig>,
    imported: Imported,
) -> (Vec<LaunchConfig>, Vec<(String, String)>) {
    let mut skipped = imported.skipped;
    let mut out = document;
    let taken: std::collections::HashSet<String> = out.iter().map(|c| c.name.clone()).collect();
    for c in imported.configs {
        if taken.contains(&c.name) {
            skipped.push((c.name, "same name as a [[launch]] entry".into()));
        } else {
            out.push(c);
        }
    }
    (out, skipped)
}

struct Ctx<'a> {
    root: &'a Path,
    env: &'a dyn Fn(&str) -> Option<String>,
    settings: Option<&'a Value>,
}

/// One configuration: `Ok((config, notes))` or `Err(why it is skipped)`.
fn convert_one(
    mut obj: Map<String, Value>,
    name: &str,
    ctx: &Ctx,
) -> Result<(LaunchConfig, Vec<String>), String> {
    let request = obj
        .get("request")
        .and_then(Value::as_str)
        .unwrap_or("launch");
    let request = match request {
        "launch" => LaunchRequest::Launch,
        "attach" => LaunchRequest::Attach,
        other => return Err(format!("request `{other}` is not supported")),
    };
    // VS Code asks for the process in a list; kludge has none.
    let picks = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .is_some_and(|v| v.starts_with("${command:") && v.to_lowercase().contains("pick"))
    };
    if request == LaunchRequest::Attach && (picks("processId") || picks("pid")) {
        return Err("pickProcess is not supported; set processId to a pid".into());
    }
    let launch = request == LaunchRequest::Launch;
    let ty = obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let Some(adapter) = adapter_for(&ty) else {
        return Err(format!("type `{ty}` has no kludge adapter ({ADAPTERS})"));
    };
    merge_platform(&mut obj);
    let mut notes = Vec::new();

    // Python: the interpreter that runs the program (the request's
    // `python`), resolved before the variables so
    // `${command:python.interpreterPath}` can use it.
    let mut python: Option<String> = None;
    if adapter == "debugpy" {
        let given = obj.remove("python");
        let path_key = obj.remove("pythonPath");
        let is_cmd = |v: &Value| v.as_str() == Some(PY_INTERPRETER_VAR);
        let explicit = given
            .filter(|v| !is_cmd(v) && !v.is_null())
            .or(path_key.filter(|v| !is_cmd(v) && !v.is_null()));
        match explicit {
            Some(v) => {
                let v = subst_value(v, ctx, None);
                python = match &v {
                    Value::String(s) => Some(s.clone()),
                    Value::Array(a) => a.first().and_then(Value::as_str).map(String::from),
                    _ => None,
                };
                obj.insert("python".into(), v);
            }
            None => {
                python = resolve_python(ctx);
                if let Some(p) = &python {
                    obj.insert("python".into(), Value::String(p.clone()));
                }
            }
        }
    }

    // Every string, at any depth: the import-time variables.
    let obj = match subst_value(Value::Object(obj), ctx, python.as_deref()) {
        Value::Object(o) => o,
        _ => unreachable!("an object substitutes to an object"),
    };
    let mut obj = obj;
    for k in [
        "name",
        "type",
        "request",
        "presentation",
        "internalConsoleOptions",
    ] {
        obj.remove(k);
    }
    for k in ["preLaunchTask", "postDebugTask"] {
        if let Some(t) = obj.remove(k).as_ref().and_then(Value::as_str) {
            notes.push(format!(
                "{k} `{t}` not run: tasks live in tasks.json (use pre_launch)"
            ));
        }
    }

    let mut program = take_string(&mut obj, "program");
    let args = match obj.remove("args") {
        Some(Value::Array(a)) => a.iter().map(value_string).collect(),
        Some(Value::String(s)) => s.split_whitespace().map(String::from).collect(),
        _ => Vec::new(),
    };
    let mut cwd = take_string(&mut obj, "cwd");

    // `envFile` under `env`: the config's own `env` wins.
    let mut env: HashMap<String, String> = HashMap::new();
    if let Some(file) = take_string(&mut obj, "envFile") {
        let path = abs_under(ctx.root, &file);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let parsed = kludge_profiles::parse_dotenv(&text);
                if !parsed.errors.is_empty() {
                    notes.push(format!("envFile {file}: {}", parsed.error_summary()));
                }
                env.extend(parsed.pairs);
            }
            // VS Code's Python default is `${workspaceFolder}/.env`;
            // a missing one is no error there either.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => notes.push(format!("envFile {file}: {e}")),
        }
    }
    if let Some(Value::Object(m)) = obj.remove("env") {
        for (k, v) in m {
            if !v.is_null() {
                env.insert(k, value_string(&v));
            }
        }
    }
    // kludge answers `runInTerminal` with `success: false`, so the
    // debuggee's output goes to the debug console.
    if let Some(c) = obj.get("console").and_then(Value::as_str)
        && matches!(c, "integratedTerminal" | "externalTerminal")
    {
        obj.insert("console".into(), Value::String("internalConsole".into()));
    }

    let mut pre_launch = None;
    match adapter {
        "debugpy" => {
            let runs_other = obj.contains_key("module") || obj.contains_key("code");
            if program.is_none() && !runs_other && launch {
                program = Some("${file}".into());
            }
        }
        "js-debug" => {
            // js-debug picks its launcher by the request's `type`.
            let t = if ty == "node-terminal" {
                notes
                    .push("node-terminal runs in a terminal, which kludge does not provide".into());
                "node-terminal"
            } else {
                "pwa-node"
            };
            obj.insert("type".into(), Value::String(t.into()));
            if cwd.is_none() {
                cwd = Some(ctx.root.display().to_string());
            }
        }
        "delve" => {
            if obj.get("mode").and_then(Value::as_str) == Some("auto") {
                obj.insert("mode".into(), Value::String("debug".into()));
            }
            if program.is_none() && launch {
                program = Some("${fileDirname}".into());
            }
            if obj.remove("dlvFlags").is_some() {
                notes.push("dlvFlags dropped: kludge spawns `dlv dap` itself".into());
            }
        }
        "codelldb" => {
            if let Some(cargo) = obj.remove("cargo") {
                let cargs: Vec<String> = cargo
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(value_string).collect())
                    .unwrap_or_default();
                if !cargs.is_empty() {
                    let words: Vec<String> = cargs.iter().map(|a| shell_quote(a)).collect();
                    pre_launch = Some(format!("cargo {}", words.join(" ")));
                }
                let builds = cargs.iter().any(|a| a == "build" || a == "test");
                if builds && program.is_none() {
                    program = Some("${cargoPackageDir}/target/debug/${cargoPackageName}".into());
                    notes.push(
                        "cargo: program guessed as the package binary; a test binary lives \
                         under target/debug/deps"
                            .into(),
                    );
                }
            }
            if let Some(t) = obj.get("terminal").and_then(Value::as_str)
                && matches!(t, "integrated" | "external")
            {
                obj.insert("terminal".into(), Value::String("console".into()));
            }
        }
        "lldb-dap" => {
            if let Some(Value::Array(vars)) = obj.remove("environment") {
                for v in vars {
                    let k = v.get("name").and_then(Value::as_str);
                    let val = v.get("value").map(value_string);
                    if let (Some(k), Some(val)) = (k, val) {
                        env.entry(k.to_string()).or_insert(val);
                    }
                }
            }
            if let Some(v) = obj.remove("stopAtEntry") {
                obj.insert("stopOnEntry".into(), v);
            }
            let gdb: Vec<&str> = [
                "MIMode",
                "miDebuggerPath",
                "miDebuggerArgs",
                "setupCommands",
                "externalConsole",
            ]
            .into_iter()
            .filter(|k| obj.remove(*k).is_some())
            .collect();
            if !gdb.is_empty() {
                notes.push(format!("dropped gdb settings: {}", gdb.join(", ")));
            }
        }
        _ => {}
    }

    let extra = obj
        .into_iter()
        .filter_map(|(k, v)| json_to_toml(v).map(|v| (k, v)))
        .collect();
    let cfg = LaunchConfig {
        name: name.to_string(),
        adapter: adapter.to_string(),
        program: program.unwrap_or_default(),
        request,
        args,
        cwd,
        env,
        extra,
        adapter_command: None,
        adapter_args: None,
        pre_launch,
        extra_env: Vec::new(),
        source: LaunchSource::VsCode,
    };
    Ok((cfg, notes))
}

/// VS Code's per-platform blocks (`osx` / `linux` / `windows`): this
/// platform's keys over the base, the others dropped.
fn merge_platform(obj: &mut Map<String, Value>) {
    let here = if cfg!(target_os = "macos") {
        "osx"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    let mine = obj.remove(here);
    for k in ["osx", "linux", "windows"] {
        obj.remove(k);
    }
    if let Some(Value::Object(m)) = mine {
        obj.extend(m);
    }
}

/// The interpreter for a debugpy launch with none given: the workspace
/// setting, the active virtualenv, a `.venv` / `venv` in the root, a
/// pyenv `.python-version`; `None` leaves debugpy on its adapter's.
fn resolve_python(ctx: &Ctx) -> Option<String> {
    let setting = ctx.settings.and_then(|s| {
        ["python.defaultInterpreterPath", "python.pythonPath"]
            .iter()
            .find_map(|k| s.get(*k).and_then(Value::as_str))
    });
    if let Some(p) = setting.filter(|p| !p.trim().is_empty()) {
        let p = subst(p, ctx, None);
        let path = if p.contains('/') {
            abs_under(ctx.root, &p).display().to_string()
        } else {
            p
        };
        return Some(path);
    }
    let candidates = [
        (ctx.env)("VIRTUAL_ENV")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("bin").join("python")),
        Some(ctx.root.join(".venv").join("bin").join("python")),
        Some(ctx.root.join("venv").join("bin").join("python")),
        pyenv_python(ctx),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.exists())
        .map(|p| p.display().to_string())
}

fn pyenv_python(ctx: &Ctx) -> Option<PathBuf> {
    let text = std::fs::read_to_string(ctx.root.join(".python-version")).ok()?;
    let version = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let pyenv_root = (ctx.env)("PYENV_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".pyenv")))?;
    Some(
        pyenv_root
            .join("versions")
            .join(version)
            .join("bin")
            .join("python"),
    )
}

/// `p` as an absolute path: `~/` from home, a relative one under `root`.
fn abs_under(root: &Path, p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    let path = Path::new(p);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn take_string(obj: &mut Map<String, Value>, key: &str) -> Option<String> {
    match obj.remove(key) {
        Some(Value::Null) | None => None,
        Some(v) => Some(value_string(&v)),
    }
}

/// A JSON value as the string a command line / environment wants.
fn value_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn shell_quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./=:,+@%".contains(c));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// JSON -> TOML for `extra`; `null` (which TOML cannot hold) is dropped,
/// at any depth.
fn json_to_toml(v: Value) -> Option<toml::Value> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => toml::Value::Boolean(b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        Value::String(s) => toml::Value::String(s),
        Value::Array(a) => toml::Value::Array(a.into_iter().filter_map(json_to_toml).collect()),
        Value::Object(m) => toml::Value::Table(
            m.into_iter()
                .filter_map(|(k, v)| json_to_toml(v).map(|v| (k, v)))
                .collect(),
        ),
    })
}

fn subst_value(v: Value, ctx: &Ctx, python: Option<&str>) -> Value {
    match v {
        Value::String(s) => Value::String(subst(&s, ctx, python)),
        Value::Array(a) => {
            Value::Array(a.into_iter().map(|v| subst_value(v, ctx, python)).collect())
        }
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| (k, subst_value(v, ctx, python)))
                .collect(),
        ),
        other => other,
    }
}

/// The import-time variables in `raw`; any other `${..}` stays verbatim
/// (the per-file ones resolve at launch, `${input:..}` never).
fn subst(raw: &str, ctx: &Ctx, python: Option<&str>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str("${");
            rest = after;
            continue;
        };
        let name = &after[..end];
        match resolve_import_var(name, ctx, python) {
            Some(v) => out.push_str(&v),
            None => {
                out.push_str("${");
                out.push_str(name);
                out.push('}');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn resolve_import_var(name: &str, ctx: &Ctx, python: Option<&str>) -> Option<String> {
    if let Some(var) = name.strip_prefix("env:") {
        return Some((ctx.env)(var).unwrap_or_default());
    }
    match name {
        "workspaceFolder" | "cwd" => Some(ctx.root.display().to_string()),
        n if n.starts_with("workspaceFolder:") => Some(ctx.root.display().to_string()),
        "workspaceFolderBasename" => ctx
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .map(String::from),
        "userHome" => dirs::home_dir().map(|h| h.display().to_string()),
        "pathSeparator" | "/" => Some("/".into()),
        "command:python.interpreterPath" => python.map(String::from),
        _ => None,
    }
}

/// Parse JSONC text; an error names its line.
fn parse_jsonc(text: &str) -> Result<Value, String> {
    serde_json::from_str(&jsonc_to_json(text)).map_err(|e| {
        let msg = e.to_string();
        let msg = match msg.rfind(" at line ") {
            Some(i) => msg[..i].to_string(),
            None => msg,
        };
        format!("line {}: {msg}", e.line())
    })
}

/// JSONC -> JSON: `//` and `/* */` comments become spaces (newlines
/// kept, so error lines still match the file) and a comma before `]` /
/// `}` goes; nothing inside a string is touched.
fn jsonc_to_json(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut no_comments = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            no_comments.push(c);
            if c == '\\' && i + 1 < chars.len() {
                no_comments.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match (c, chars.get(i + 1)) {
            ('"', _) => {
                in_str = true;
                no_comments.push(c);
                i += 1;
            }
            ('/', Some('/')) => {
                while i < chars.len() && chars[i] != '\n' {
                    no_comments.push(' ');
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                no_comments.push_str("  ");
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    no_comments.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
                if i < chars.len() {
                    no_comments.push_str("  ");
                    i += 2;
                }
            }
            _ => {
                no_comments.push(c);
                i += 1;
            }
        }
    }
    // Trailing commas: a `,` whose next non-space char closes.
    let chars: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(chars.len());
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some(']') | Some('}')) {
                out.push(' ');
            } else {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kludge-vscode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn one(text: &str, root: &Path, settings: Option<&str>) -> LaunchConfig {
        let imp = convert(text, root, settings, &no_env).unwrap();
        assert_eq!(imp.configs.len(), 1, "{:?}", imp.skipped);
        imp.configs.into_iter().next().unwrap()
    }

    fn s(v: &str) -> toml::Value {
        toml::Value::String(v.into())
    }

    #[test]
    fn jsonc_strips_comments_and_trailing_commas_but_not_inside_strings() {
        let text = r#"{
            // a line comment
            "a": "http://x // not a comment",
            /* a block
               comment */ "b": "/* kept */",
            "c": [1, 2, 3,],
            "d": { "e": "x, }", },
        }"#;
        let v = parse_jsonc(text).unwrap();
        assert_eq!(v["a"], "http://x // not a comment");
        assert_eq!(v["b"], "/* kept */");
        assert_eq!(v["c"], serde_json::json!([1, 2, 3]));
        assert_eq!(v["d"]["e"], "x, }");
        // An escaped quote doesn't end the string.
        let v = parse_jsonc(r#"{"q": "a \" // b", }"#).unwrap();
        assert_eq!(v["q"], "a \" // b");
        // A bad file reports the line.
        let err = parse_jsonc("{\n  // ok\n  \"a\": 1\n  \"b\": 2\n}").unwrap_err();
        assert!(err.starts_with("line 4:"), "{err}");
        let err = convert(
            "{\n\n  \"configurations\": [ oops ]\n}",
            Path::new("/r"),
            None,
            &no_env,
        )
        .unwrap_err();
        assert!(err.starts_with("line 3:"), "{err}");
    }

    #[test]
    fn python_config_gets_the_venv_interpreter() {
        let root = tmp("py");
        let venv_py = root.join(".venv/bin/python");
        std::fs::create_dir_all(venv_py.parent().unwrap()).unwrap();
        std::fs::write(&venv_py, "").unwrap();
        std::fs::write(
            root.join(".env"),
            "FROM_FILE=1\nSHARED=file\nexport Q=\"q v\"\n",
        )
        .unwrap();
        let text = r#"{ "version": "0.2.0", "configurations": [ {
            "name": "py: current file",
            "type": "debugpy",
            "request": "launch",
            "program": "${file}",
            "console": "integratedTerminal",
            "envFile": "${workspaceFolder}/.env",
            "env": { "SHARED": "env", "N": 3 },
            "justMyCode": false,
        } ] }"#;
        // No `python`: the root's .venv.
        let c = one(text, &root, None);
        assert_eq!(c.adapter, "debugpy");
        assert_eq!(c.source, LaunchSource::VsCode);
        assert_eq!(
            c.extra.get("python"),
            Some(&s(&venv_py.display().to_string()))
        );
        assert_eq!(c.program, "${file}");
        assert_eq!(c.extra.get("console"), Some(&s("internalConsole")));
        assert_eq!(
            c.extra.get("justMyCode"),
            Some(&toml::Value::Boolean(false))
        );
        // envFile under env: env wins.
        assert_eq!(c.env.get("FROM_FILE").map(String::as_str), Some("1"));
        assert_eq!(c.env.get("SHARED").map(String::as_str), Some("env"));
        assert_eq!(c.env.get("Q").map(String::as_str), Some("q v"));
        assert_eq!(c.env.get("N").map(String::as_str), Some("3"));

        // settings.json names one: it wins over the venv.
        let settings = r#"{
            // JSONC too
            "python.defaultInterpreterPath": "${workspaceFolder}/tools/py",
        }"#;
        let c = one(text, &root, Some(settings));
        let want = root.join("tools/py").display().to_string();
        assert_eq!(c.extra.get("python"), Some(&s(&want)));

        // `python` in the config wins over both; the command var is "none".
        let explicit = text.replace("\"justMyCode\"", "\"python\": \"/opt/py3\", \"justMyCode\"");
        let c = one(&explicit, &root, Some(settings));
        assert_eq!(c.extra.get("python"), Some(&s("/opt/py3")));
        let cmd = text.replace(
            "\"justMyCode\"",
            "\"python\": \"${command:python.interpreterPath}\", \"justMyCode\"",
        );
        let c = one(&cmd, &root, None);
        assert_eq!(
            c.extra.get("python"),
            Some(&s(&venv_py.display().to_string()))
        );

        // Nothing to find: no `python` key at all.
        let bare = tmp("py-bare");
        let c = one(text, &bare, None);
        assert!(!c.extra.contains_key("python"), "{:?}", c.extra);

        // `module`: no program, `module` passes through.
        let module = r#"{ "configurations": [ {
            "name": "m", "type": "python", "request": "launch", "module": "pkg.cli"
        } ] }"#;
        let c = one(module, &bare, None);
        assert_eq!(c.program, "");
        assert_eq!(c.extra.get("module"), Some(&s("pkg.cli")));
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bare).ok();
    }

    #[test]
    fn node_config_maps_to_js_debug() {
        let root = Path::new("/proj");
        let text = r#"{ "configurations": [ {
            "name": "api: dev",
            "type": "pwa-node",
            "request": "launch",
            "runtimeExecutable": "npm",
            "runtimeArgs": ["run", "dev"],
            "skipFiles": ["<node_internals>/**"],
            "cwd": "${workspaceFolder}/api",
            "outFiles": ["${workspaceFolder}/dist/**/*.js"],
        } ] }"#;
        let c = one(text, root, None);
        assert_eq!(c.adapter, "js-debug");
        assert_eq!(c.cwd.as_deref(), Some("/proj/api"));
        assert_eq!(c.program, "");
        assert_eq!(c.extra.get("type"), Some(&s("pwa-node")));
        assert_eq!(c.extra.get("runtimeExecutable"), Some(&s("npm")));
        assert_eq!(
            c.extra.get("runtimeArgs"),
            Some(&toml::Value::Array(vec![s("run"), s("dev")]))
        );
        assert_eq!(
            c.extra.get("skipFiles"),
            Some(&toml::Value::Array(vec![s("<node_internals>/**")]))
        );
        assert_eq!(
            c.extra.get("outFiles"),
            Some(&toml::Value::Array(vec![s("/proj/dist/**/*.js")]))
        );
        // No cwd: the root.
        let c = one(
            r#"{"configurations":[{"name":"n","type":"node","request":"launch","program":"${file}"}]}"#,
            root,
            None,
        );
        assert_eq!(c.cwd.as_deref(), Some("/proj"));
        assert_eq!(c.extra.get("type"), Some(&s("pwa-node")));
    }

    #[test]
    fn go_lldb_and_cppdbg_configs() {
        let root = Path::new("/proj");
        let text = r#"{ "configurations": [
            { "name": "go test", "type": "go", "request": "launch", "mode": "test",
              "program": "${workspaceFolder}/pkg", "dlvFlags": ["--check-go-version=false"],
              "buildFlags": "-tags=integration" },
            { "name": "rust", "type": "lldb", "request": "launch",
              "cargo": { "args": ["build", "--bin", "x"] }, "args": ["--flag"],
              "sourceLanguages": ["rust"] },
            { "name": "c", "type": "cppdbg", "request": "launch",
              "program": "${workspaceFolder}/a.out", "stopAtEntry": true, "MIMode": "gdb",
              "environment": [ { "name": "K", "value": "v" } ],
              "setupCommands": [ { "text": "-enable-pretty-printing" } ] },
        ] }"#;
        let imp = convert(text, root, None, &no_env).unwrap();
        assert!(imp.skipped.is_empty(), "{:?}", imp.skipped);
        let [go, rust, c] = &imp.configs[..] else {
            panic!("{:?}", imp.configs)
        };
        assert_eq!(go.adapter, "delve");
        assert_eq!(go.program, "/proj/pkg");
        assert_eq!(go.extra.get("mode"), Some(&s("test")));
        assert_eq!(go.extra.get("buildFlags"), Some(&s("-tags=integration")));
        assert!(!go.extra.contains_key("dlvFlags"));

        assert_eq!(rust.adapter, "codelldb");
        assert_eq!(rust.pre_launch.as_deref(), Some("cargo build --bin x"));
        assert_eq!(
            rust.program,
            "${cargoPackageDir}/target/debug/${cargoPackageName}"
        );
        assert_eq!(rust.args, vec!["--flag".to_string()]);
        assert!(!rust.extra.contains_key("cargo"));
        assert!(rust.extra.contains_key("sourceLanguages"));

        assert_eq!(c.adapter, "lldb-dap");
        assert_eq!(c.program, "/proj/a.out");
        assert_eq!(c.env.get("K").map(String::as_str), Some("v"));
        assert_eq!(
            c.extra.get("stopOnEntry"),
            Some(&toml::Value::Boolean(true))
        );
        for gone in ["stopAtEntry", "MIMode", "setupCommands", "environment"] {
            assert!(!c.extra.contains_key(gone), "{gone}");
        }
        assert!(
            imp.notes
                .iter()
                .any(|(n, t)| n == "c" && t.contains("MIMode"))
        );
        assert!(
            imp.notes
                .iter()
                .any(|(n, t)| n == "go test" && t.contains("dlvFlags"))
        );
        // `auto` mode becomes `debug`; a missing program is the file's dir.
        let auto = one(
            r#"{"configurations":[{"name":"g","type":"go","request":"launch","mode":"auto"}]}"#,
            root,
            None,
        );
        assert_eq!(auto.extra.get("mode"), Some(&s("debug")));
        assert_eq!(auto.program, "${fileDirname}");
    }

    #[test]
    fn pick_process_compounds_and_unknown_types_are_skipped_with_a_reason() {
        let text = r#"{ "configurations": [
            { "name": "attach", "type": "debugpy", "request": "attach", "processId": "${command:pickProcess}" },
            { "name": "browser", "type": "chrome", "request": "launch", "url": "http://localhost" },
            { "name": "ok", "type": "go", "request": "launch", "program": "." },
        ], "compounds": [ { "name": "both", "configurations": ["ok", "attach"] } ] }"#;
        let imp = convert(text, Path::new("/r"), None, &no_env).unwrap();
        assert_eq!(imp.configs.len(), 1);
        let why = |n: &str| {
            imp.skipped
                .iter()
                .find(|(name, _)| name == n)
                .map(|(_, w)| w.clone())
                .unwrap_or_else(|| panic!("{n} not skipped: {:?}", imp.skipped))
        };
        assert_eq!(
            why("attach"),
            "pickProcess is not supported; set processId to a pid"
        );
        let b = why("browser");
        assert!(
            b.contains("type `chrome` has no kludge adapter") && b.contains("codelldb"),
            "{b}"
        );
        assert!(why("both").starts_with("compound"));
    }

    /// `request: "attach"` converts with `request = Attach`: debugpy
    /// `connect` and `listen` pass through `extra`, no `program` default
    /// (the launch default `${file}` is launch only); node's `port` too;
    /// a `${command:pickProcess}` pid is skipped with the reason.
    #[test]
    fn attach_configs_convert() {
        let text = r#"{ "configurations": [
            { "name": "connect", "type": "debugpy", "request": "attach",
              "connect": { "host": "localhost", "port": 5678 }, "justMyCode": false,
              "pathMappings": [ { "localRoot": "${workspaceFolder}", "remoteRoot": "/app" } ] },
            { "name": "listen", "type": "python", "request": "attach",
              "listen": { "host": "0.0.0.0", "port": 5679 } },
            { "name": "node", "type": "node", "request": "attach", "port": 9229 },
            { "name": "go", "type": "go", "request": "attach", "mode": "local", "processId": 4242 },
            { "name": "pick", "type": "node", "request": "attach", "pid": "${command:PickProcess}" },
        ] }"#;
        let imp = convert(text, Path::new("/r"), None, &no_env).unwrap();
        let by = |n: &str| imp.configs.iter().find(|c| c.name == n).unwrap();
        assert_eq!(imp.configs.len(), 4, "{:?}", imp.skipped);
        for c in &imp.configs {
            assert_eq!(c.request, LaunchRequest::Attach, "{}", c.name);
        }
        let connect = by("connect");
        assert_eq!(connect.adapter, "debugpy");
        assert_eq!(connect.program, "", "no ${{file}} default for an attach");
        let conn = connect.extra["connect"].as_table().unwrap();
        assert_eq!(conn["host"], s("localhost"));
        assert_eq!(conn["port"], toml::Value::Integer(5678));
        assert_eq!(connect.extra["justMyCode"], toml::Value::Boolean(false));
        let maps = connect.extra["pathMappings"].as_array().unwrap();
        assert_eq!(maps[0]["localRoot"], s("/r"));
        assert_eq!(maps[0]["remoteRoot"], s("/app"));
        let listen = by("listen");
        assert_eq!(listen.program, "");
        assert_eq!(listen.extra["listen"]["port"], toml::Value::Integer(5679));
        let node = by("node");
        assert_eq!(node.adapter, "js-debug");
        assert_eq!(node.extra["port"], toml::Value::Integer(9229));
        assert_eq!(node.extra["type"], s("pwa-node"));
        let go = by("go");
        assert_eq!(go.program, "", "no ${{fileDirname}} default for an attach");
        assert_eq!(go.extra["processId"], toml::Value::Integer(4242));
        assert_eq!(
            imp.skipped,
            vec![(
                "pick".to_string(),
                "pickProcess is not supported; set processId to a pid".to_string()
            )]
        );
        // A launch keeps its default and its request.
        let launch = one(
            r#"{"configurations":[{"name":"l","type":"debugpy","request":"launch"}]}"#,
            Path::new("/r"),
            None,
        );
        assert_eq!(launch.request, LaunchRequest::Launch);
        assert_eq!(launch.program, "${file}");
    }

    #[test]
    fn a_duplicate_name_defers_to_the_document() {
        let doc = crate::DebugConfig::parse(
            "trace = false\n[[launch]]\nname = \"run\"\nadapter = \"debugpy\"\nprogram = \"a.py\"\n",
        )
        .unwrap()
        .launch;
        let imp = convert(
            r#"{"configurations":[
                {"name":"run","type":"debugpy","request":"launch","program":"b.py"},
                {"name":"other","type":"debugpy","request":"launch","program":"c.py"},
                {"name":"att","type":"debugpy","request":"attach","processId":"${command:pickProcess}"}
            ]}"#,
            Path::new("/r"),
            None,
            &no_env,
        )
        .unwrap();
        let (all, skipped) = merge(doc, imp);
        let names: Vec<_> = all.iter().map(|c| (c.name.as_str(), c.source)).collect();
        assert_eq!(
            names,
            vec![
                ("run", LaunchSource::Document),
                ("other", LaunchSource::VsCode)
            ]
        );
        assert_eq!(all[0].program, "a.py");
        assert_eq!(skipped.len(), 2);
        assert!(
            skipped
                .iter()
                .any(|(n, w)| n == "run" && w.contains("[[launch]]"))
        );
    }

    #[test]
    fn import_variables_resolve_at_import_and_file_ones_at_launch() {
        let env = |k: &str| (k == "FOO").then(|| "bar".to_string());
        let text = r#"{"configurations":[{
            "name": "v", "type": "debugpy", "request": "launch",
            "program": "${file}",
            "args": ["${workspaceFolder}", "${workspaceFolderBasename}", "${env:FOO}",
                     "${env:NOPE}", "${userHome}", "${relativeFile}", "${input:pick}"],
            "python": "/usr/bin/python3"
        }]}"#;
        let imp = convert(text, Path::new("/src/proj"), None, &env).unwrap();
        let c = &imp.configs[0];
        let home = dirs::home_dir().unwrap().display().to_string();
        assert_eq!(
            c.args,
            vec![
                "/src/proj".to_string(),
                "proj".into(),
                "bar".into(),
                String::new(),
                home,
                "${relativeFile}".into(),
                "${input:pick}".into(),
            ]
        );
        assert_eq!(c.program, "${file}");
        // ...and LaunchVars resolves the per-file ones at launch.
        let vars = crate::LaunchVars::from_file_and_cwd(
            Some(Path::new("/src/proj/pkg/m.py")),
            Some(Path::new("/src/proj")),
        );
        let out = vars.expand(c);
        assert_eq!(out.program, "/src/proj/pkg/m.py");
        assert_eq!(out.args[5], "pkg/m.py");
        assert_eq!(out.args[6], "${input:pick}");
    }

    #[test]
    fn import_launch_json_reads_the_file_or_says_none() {
        let root = tmp("read");
        assert!(import_launch_json(&root).unwrap().is_none());
        std::fs::create_dir_all(root.join(".vscode")).unwrap();
        std::fs::write(
            root.join(".vscode/launch.json"),
            "{\n  // c\n  \"configurations\": [\n    {\"name\": \"x\", \"type\": \"go\", \"request\": \"launch\"},\n  ],\n}\n",
        )
        .unwrap();
        let imp = import_launch_json(&root).unwrap().unwrap();
        assert_eq!(imp.configs.len(), 1);
        assert_eq!(imp.configs[0].name, "x");
        std::fs::write(
            root.join(".vscode/launch.json"),
            "{\n  \"configurations\": [\n    {\"name\" \"x\"},\n  ]\n}\n",
        )
        .unwrap();
        let err = import_launch_json(&root).unwrap_err();
        assert!(err.starts_with("line 3:"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }
}
