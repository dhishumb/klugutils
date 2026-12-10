//! The project's own VS Code debug configs, read at onboarding so the
//! user can take them as apps: `<root>/.vscode/launch.json`, each app
//! folder's `.vscode/launch.json`, and `launch.configurations` in a
//! `*.code-workspace` file at the root.
//!
//! Read only: these files are opened for reading and nothing is ever
//! written, created or renamed next to them. Every `"request":
//! "launch"` entry becomes a [`Candidate`]; one issei cannot run (an
//! attach, a `${file}`, a type it does not know) carries the reason and
//! cannot be chosen. issei's own attach entries (`debug::launch_json`)
//! are not listed. A broken or huge file is one note, never an error.
//!
//! `${workspaceFolder}` becomes the `{root}` placeholder (plus the
//! folder, for an app folder's file), so the stored command follows the
//! checkout like every other; `${env:X}` is left as it is.
//!
//! One program is one app (6.0.0): a config that runs the same program
//! as a detected app ([`crate::runnables::same_program`]) is marked as
//! that app's debug setup ([`mark_debug_setups`]) and stored on it
//! (`crate::fold`), not as a second app. A config that runs debugpy
//! itself (`"module": "debugpy"`) is read as the program it debugs, so
//! issei's own wrapper is not doubled.

use std::{
    fmt,
    path::{Component, Path, PathBuf},
};

use serde::Serialize;
use serde_json::Value;

use super::{ports, rel};
use crate::{
    debug::launch_json,
    model::{App, AppKind, AppRole, DebugKind, shell_join, shell_split, slugify},
};

/// A file bigger than this is not read (one note says so).
pub const MAX_BYTES: u64 = 1 << 20;

/// The `env` of a config: values kept for the store, never shown. Its
/// `Debug` prints the keys only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EnvPairs(pub Vec<(String, String)>);

impl fmt::Debug for EnvPairs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(k, _)| k))
            .finish()
    }
}

impl EnvPairs {
    pub fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(k, _)| k.clone()).collect()
    }
}

/// One launch config found, and what issei would make of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// The config's `name`.
    pub name: String,
    /// Its `type` (`python`, `node`, `lldb`, …).
    pub type_: String,
    /// The file it is in, relative to the root.
    pub file: PathBuf,
    /// The app it would be: unique within the project.
    pub app_id: String,
    /// Its working folder, relative to the root.
    pub dir: PathBuf,
    pub kind: AppKind,
    pub role: AppRole,
    pub run: Vec<String>,
    pub debug: Vec<String>,
    pub debug_pre: Vec<String>,
    pub debug_kind: DebugKind,
    pub debug_program: Option<String>,
    pub env: EnvPairs,
    /// Its `envFile`, relative to the root.
    pub env_file: Option<PathBuf>,
    pub port_key: Option<String>,
    pub port: Option<u16>,
    /// Why it cannot be chosen; `None` = it can.
    pub reason: Option<String>,
    /// Chosen: stored as an app at onboarding, or (with `debugs`) taken
    /// as that app's debug setup.
    pub checked: bool,
    /// The detected app (by id) that runs the same program
    /// ([`crate::runnables::same_program`]): the config is that app's
    /// debug setup, not an app of its own (6.0.0).
    pub debugs: Option<String>,
    /// The run and debug commands an issei before 6.0.0 made of it, when
    /// they differ (a config that runs debugpy itself): how an app
    /// stored then is still known as this config's.
    pub legacy: Option<(Vec<String>, Vec<String>)>,
}

impl Candidate {
    pub fn selectable(&self) -> bool {
        self.reason.is_none()
    }

    /// The app this config is stored as.
    pub fn to_app(&self) -> App {
        let mut app = App::new(self.app_id.clone(), self.dir.clone(), self.kind);
        app.name = self.name.clone();
        app.role = self.role;
        app.run = self.run.clone();
        app.debug = self.debug.clone();
        app.debug_pre = self.debug_pre.clone();
        app.debug_kind = self.debug_kind;
        app.debug_program = self.debug_program.clone();
        if let Some(f) = &self.env_file {
            app.env_target = f.clone();
        }
        app.port_key = self.port_key.clone();
        app.default_port = self.port;
        app
    }

    /// Keys and the command, never a value.
    pub fn summary(&self, library: bool) -> Summary {
        Summary {
            name: self.name.clone(),
            type_: self.type_.clone(),
            file: self.file.display().to_string(),
            dir: self.dir.display().to_string(),
            command: shell_join(&self.run),
            app_id: (self.selectable() && self.debugs.is_none()).then(|| self.app_id.clone()),
            onboarded: self.checked && self.selectable() && self.debugs.is_none() && !library,
            reason: self.reason.clone(),
            env_keys: self.env.keys(),
            debug_of: (self.checked && self.selectable() && !library)
                .then(|| self.debugs.clone())
                .flatten(),
        }
    }
}

/// Mark each config that runs the same program as one of the detected
/// `apps` as that app's debug setup ([`Candidate::debugs`], checked):
/// one program is one app. Run on a fresh scan, before anything is
/// stored.
pub fn mark_debug_setups(cands: &mut [Candidate], apps: &[App]) {
    for c in cands.iter_mut().filter(|c| c.selectable()) {
        let as_app = c.to_app();
        if let Some(a) = apps
            .iter()
            .find(|a| crate::runnables::same_program(a, &as_app))
        {
            c.debugs = Some(a.app_id.clone());
            c.checked = true;
        }
    }
}

/// The chosen configs that are a detected app's debug setup: `(app id,
/// config)`, the first one per app first.
pub fn debug_setups(cands: &[Candidate]) -> Vec<(String, &Candidate)> {
    cands
        .iter()
        .filter(|c| c.checked && c.selectable())
        .filter_map(|c| c.debugs.clone().map(|a| (a, c)))
        .collect()
}

/// A candidate as reports and `--json` show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub file: String,
    pub dir: String,
    pub command: String,
    pub app_id: Option<String>,
    pub onboarded: bool,
    pub reason: Option<String>,
    pub env_keys: Vec<String>,
    /// The app this config is the debug setup of (6.0.0), when chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_of: Option<String>,
}

/// The chosen candidates that become apps (not a detected app's debug
/// setup), with the env values each brings.
pub fn chosen(cands: &[Candidate]) -> Vec<(App, EnvPairs)> {
    cands
        .iter()
        .filter(|c| c.checked && c.selectable() && c.debugs.is_none())
        .map(|c| (c.to_app(), c.env.clone()))
        .collect()
}

/// A folder a `${workspaceFolder:name}` can name.
#[derive(Clone, Debug)]
struct Folder {
    name: String,
    /// Relative to the root (`.` = the root).
    rel: PathBuf,
}

/// Where a file's `${workspaceFolder}` points, and the named folders.
struct Ctx<'a> {
    root: &'a Path,
    /// The workspace folder, relative to the root.
    folder: PathBuf,
    named: &'a [Folder],
}

/// Read every launch config of the project at `root` (canonical) with
/// detected `apps`. Never fails: what cannot be read is a note.
pub fn read(root: &Path, apps: &[App]) -> (Vec<Candidate>, Vec<String>) {
    let mut notes = Vec::new();
    let mut cands = Vec::new();
    // The code-workspace files first: their folders name places.
    let mut named: Vec<Folder> = vec![Folder {
        name: root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string(),
        rel: PathBuf::from("."),
    }];
    // Each workspace file, its text and its first folder.
    let mut workspaces: Vec<(PathBuf, Value, PathBuf)> = Vec::new();
    let mut ws_files: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.ends_with(".code-workspace"))
                })
                .collect()
        })
        .unwrap_or_default();
    ws_files.sort();
    for path in ws_files {
        if let Some(v) = read_json(root, &path, &mut notes) {
            let mut first: Option<PathBuf> = None;
            for f in v
                .get("folders")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(p) = f.get("path").and_then(Value::as_str) else {
                    continue;
                };
                let abs = normalize(&root.join(p));
                if !abs.starts_with(root) {
                    continue;
                }
                let rel_p = rel(root, &abs);
                let name = f
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| abs.file_name().and_then(|s| s.to_str()).map(String::from))
                    .unwrap_or_default();
                first.get_or_insert_with(|| rel_p.clone());
                named.push(Folder { name, rel: rel_p });
            }
            workspaces.push((path, v, first.unwrap_or_else(|| PathBuf::from("."))));
        }
    }
    for a in apps {
        if a.dir.as_os_str() != "." {
            named.push(Folder {
                name: a
                    .dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string(),
                rel: a.dir.clone(),
            });
        }
    }

    // launch.json at the root, then in each app folder.
    let mut places: Vec<PathBuf> = vec![PathBuf::from(".")];
    for a in apps {
        if a.dir.as_os_str() != "." && !places.contains(&a.dir) {
            places.push(a.dir.clone());
        }
    }
    for place in places {
        let path = root.join(&place).join(".vscode/launch.json");
        if !path.is_file() {
            continue;
        }
        let Some(v) = read_json(root, &path, &mut notes) else {
            continue;
        };
        let ctx = Ctx {
            root,
            folder: place.clone(),
            named: &named,
        };
        let file = rel(root, &path);
        from_list(v.get("configurations"), &file, &ctx, &mut cands);
    }
    for (path, v, first) in &workspaces {
        // A workspace's own `${workspaceFolder}`: its first folder.
        let ctx = Ctx {
            root,
            folder: first.clone(),
            named: &named,
        };
        let file = rel(root, path);
        let list = v.get("launch").and_then(|l| l.get("configurations"));
        from_list(list, &file, &ctx, &mut cands);
    }

    // Ids unique within the project; checked unless a detected app sits
    // in the same folder.
    let mut taken: Vec<String> = apps.iter().map(|a| a.app_id.clone()).collect();
    for c in &mut cands {
        let base = slugify(&c.name);
        let mut id = base.clone();
        let mut n = 2;
        while taken.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        taken.push(id.clone());
        c.app_id = id;
        c.checked = c.selectable() && !apps.iter().any(|a| a.dir == c.dir);
    }
    (cands, notes)
}

/// Read one JSONC file, or say in one note why not.
fn read_json(root: &Path, path: &Path, notes: &mut Vec<String>) -> Option<Value> {
    let shown = rel(root, path).display().to_string();
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_BYTES => {
            notes.push(format!(
                "{shown}: too big to read ({} KiB); its debug configs are skipped",
                m.len() / 1024
            ));
            return None;
        }
        Ok(_) => {}
        Err(e) => {
            notes.push(format!(
                "{shown}: not read ({e}); its debug configs are skipped"
            ));
            return None;
        }
    }
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            notes.push(format!(
                "{shown}: not read ({e}); its debug configs are skipped"
            ));
            return None;
        }
    };
    if text.trim().is_empty() {
        return None;
    }
    match launch_json::parse_jsonc(&text) {
        Ok(v) if v.is_object() => Some(v),
        Ok(_) => {
            notes.push(format!(
                "{shown}: not an object; its debug configs are skipped"
            ));
            None
        }
        Err(e) => {
            notes.push(format!(
                "{shown}: not read ({e}); its debug configs are skipped"
            ));
            None
        }
    }
}

fn from_list(list: Option<&Value>, file: &Path, ctx: &Ctx, out: &mut Vec<Candidate>) {
    for cfg in list.and_then(Value::as_array).into_iter().flatten() {
        if let Some(c) = candidate(cfg, file, ctx) {
            out.push(c);
        }
    }
}

/// One config; `None` = not listed (issei's own, or not an object).
fn candidate(cfg: &Value, file: &Path, ctx: &Ctx) -> Option<Candidate> {
    let obj = cfg.as_object()?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("(unnamed)")
        .to_string();
    if launch_json::ours(&name) {
        return None;
    }
    let type_ = obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let mut c = Candidate {
        name,
        type_: type_.clone(),
        file: file.to_path_buf(),
        app_id: String::new(),
        dir: ctx.folder.clone(),
        kind: AppKind::Custom,
        role: AppRole::Task,
        run: Vec::new(),
        debug: Vec::new(),
        debug_pre: Vec::new(),
        debug_kind: DebugKind::None,
        debug_program: None,
        env: EnvPairs::default(),
        env_file: None,
        port_key: None,
        port: None,
        reason: None,
        checked: false,
        debugs: None,
        legacy: None,
    };
    if let Err(reason) = fill(cfg, &mut c, ctx) {
        c.reason = Some(reason);
        c.run.clear();
        c.debug.clear();
        c.debug_pre.clear();
        c.debug_program = None;
        c.env = EnvPairs::default();
        c.legacy = None;
    }
    Some(c)
}

/// What the config runs, or why issei cannot run it.
fn fill(cfg: &Value, c: &mut Candidate, ctx: &Ctx) -> Result<(), String> {
    match cfg.get("request").and_then(Value::as_str) {
        Some("launch") => {}
        Some("attach") => return Err("attach only, nothing to run".into()),
        Some(r) => return Err(format!("request {r} is not a launch")),
        None => return Err("no request: not a launch".into()),
    }
    let family = match c.type_.as_str() {
        "python" | "debugpy" => Family::Python,
        "node" | "pwa-node" => Family::Node,
        "lldb" | "codelldb" => Family::Lldb,
        "" => return Err("no type".into()),
        t => return Err(format!("type {t} is not handled yet")),
    };
    // The working folder.
    let cwd = match cfg.get("cwd").and_then(Value::as_str) {
        Some(s) => subst(s, ctx)?,
        None => folder_text(&ctx.folder),
    };
    c.dir = dir_of(&cwd, ctx)?;
    let args = list(cfg, "args", ctx)?;
    match family {
        Family::Python => python(cfg, c, ctx, &args)?,
        Family::Node => node(cfg, c, ctx, &args)?,
        Family::Lldb => lldb(cfg, c, ctx, &args)?,
    }
    // Relative to the app's folder where that reads better (never the
    // program itself: a relative argv[0] is ambiguous to exec).
    let dir = c.dir.clone();
    let legacy = c.legacy.as_mut().map(|(r, d)| [r, d]);
    for argv in [&mut c.run, &mut c.debug]
        .into_iter()
        .chain(legacy.into_iter().flatten())
    {
        for t in argv.iter_mut().skip(1) {
            *t = shorten(t, &dir);
        }
    }
    // env and envFile.
    if let Some(env) = cfg.get("env").and_then(Value::as_object) {
        for (k, v) in env {
            let v = match v {
                Value::Null => continue,
                Value::String(s) => subst(s, ctx)?,
                other => other.to_string(),
            };
            c.env.0.push((k.clone(), v));
        }
    }
    if let Some(f) = cfg.get("envFile").and_then(Value::as_str) {
        let f = subst(f, ctx)?;
        c.env_file = Some(match f.strip_prefix("{root}/") {
            Some(r) => normalize(Path::new(r)),
            None if f.starts_with('/') => PathBuf::from(&f),
            None => normalize(&c.dir.join(&f)),
        });
    }
    // A port when one is plain to see.
    let mut scanned = args.clone();
    scanned.extend(list(cfg, "runtimeArgs", ctx).unwrap_or_default());
    if let Some(p) = port_in_args(&scanned) {
        c.port = Some(p);
    } else {
        let keys: Vec<&str> = c.env.0.iter().map(|(k, _)| k.as_str()).collect();
        if let Some(k) = ports::port_key_from_keys(&keys)
            && let Some(p) = c
                .env
                .0
                .iter()
                .find(|(key, _)| *key == k)
                .and_then(|(_, v)| v.trim().parse::<u16>().ok())
                .filter(|p| *p > 0)
        {
            c.port_key = Some(k);
            c.port = Some(p);
        }
    }
    c.role = if c.port.is_some() {
        AppRole::Service
    } else {
        AppRole::Task
    };
    Ok(())
}

#[derive(Clone, Copy)]
enum Family {
    Python,
    Node,
    Lldb,
}

const INSPECT: &str = "--inspect=127.0.0.1:{debug_port}";

fn python(cfg: &Value, c: &mut Candidate, ctx: &Ctx, args: &[String]) -> Result<(), String> {
    c.kind = AppKind::Python;
    c.debug_kind = DebugKind::Debugpy;
    // The interpreter the editor picked is the venv's: issei finds that
    // venv itself, so plain `python` is the same thing.
    let py = match cfg.get("python").and_then(Value::as_str) {
        Some(p) if !p.trim().is_empty() && !p.contains("${command:") => subst(p, ctx)?,
        _ => "python".to_string(),
    };
    let py_args = list(cfg, "pythonArgs", ctx)?;
    let target: Vec<String> = if let Some(p) = cfg.get("program").and_then(Value::as_str) {
        vec![subst(p, ctx)?]
    } else if let Some(m) = cfg.get("module").and_then(Value::as_str) {
        vec!["-m".into(), subst(m, ctx)?]
    } else {
        return Err("no program or module to run".into());
    };
    let build = |target: &[String], args: &[String]| -> (Vec<String>, Vec<String>) {
        let mut run = vec![py.clone()];
        run.extend(py_args.iter().cloned());
        run.extend(target.iter().cloned());
        run.extend(args.iter().cloned());
        let mut debug = vec![py.clone()];
        debug.extend(py_args.iter().cloned());
        debug.extend(
            ["-m", "debugpy", "--listen", "127.0.0.1:{debug_port}"]
                .iter()
                .map(|s| s.to_string()),
        );
        debug.extend(target.iter().cloned());
        debug.extend(args.iter().cloned());
        (run, debug)
    };
    // A config that runs debugpy itself (`"module": "debugpy"`, `args:
    // ["--listen", "5678", "--wait-for-client", "-m", "app"]`): what it
    // debugs is the program, and issei's own debugpy wrapper is the one
    // the debug command gets (6.0.0; before, the wrapper was doubled).
    if target.len() == 2 && target[0] == "-m" && target[1] == "debugpy" {
        let (inner, rest) = unwrap_debugpy(args)?;
        let (run, debug) = build(&inner, &rest);
        c.legacy = Some(build(&target, args));
        c.run = run;
        c.debug = debug;
        return Ok(());
    }
    let (run, debug) = build(&target, args);
    c.run = run;
    c.debug = debug;
    Ok(())
}

/// The args of `python -m debugpy <args>` split into what it runs
/// (`-m mod`, `-c code` or a file) and that program's own args; its
/// own flags (`--listen`, `--wait-for-client`, `--log-to`, …) dropped.
pub(crate) fn unwrap_debugpy(args: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--listen" | "--connect" | "--log-to" | "--adapter-access-token" => i += 2,
            "--pid" => return Err("debugpy attaches to a running process: nothing to run".into()),
            f if f.starts_with("--configure-") => i += 2,
            f if f.starts_with("--") => i += 1,
            "-m" | "-c" => {
                let Some(what) = args.get(i + 1) else {
                    return Err(format!("debugpy {} names nothing", args[i]));
                };
                return Ok((vec![args[i].clone(), what.clone()], args[i + 2..].to_vec()));
            }
            _ => return Ok((vec![args[i].clone()], args[i + 1..].to_vec())),
        }
    }
    Err("runs debugpy with nothing to debug".into())
}

fn node(cfg: &Value, c: &mut Candidate, ctx: &Ctx, args: &[String]) -> Result<(), String> {
    c.kind = AppKind::Node;
    c.debug_kind = DebugKind::Node;
    let rt = match cfg.get("runtimeExecutable").and_then(Value::as_str) {
        Some(r) if !r.trim().is_empty() => Some(subst(r, ctx)?),
        _ => None,
    };
    let rt_args = list(cfg, "runtimeArgs", ctx)?;
    let program = match cfg.get("program").and_then(Value::as_str) {
        Some(p) => Some(subst(p, ctx)?),
        None => None,
    };
    if program.is_none() && rt.is_none() && rt_args.is_empty() {
        return Err("no program to run".into());
    }
    let rt = rt.unwrap_or_else(|| "node".into());
    let mut rest: Vec<String> = rt_args;
    rest.extend(program);
    rest.extend(args.iter().cloned());
    let mut run = vec![rt.clone()];
    run.extend(rest.iter().cloned());
    let is_node = Path::new(&rt).file_name().and_then(|s| s.to_str()) == Some("node");
    c.debug = if is_node {
        let mut d = vec![rt, INSPECT.to_string()];
        d.extend(rest);
        d
    } else {
        let mut d = vec![format!("NODE_OPTIONS={INSPECT}")];
        d.extend(run.iter().cloned());
        d
    };
    c.run = run;
    Ok(())
}

fn lldb(cfg: &Value, c: &mut Candidate, ctx: &Ctx, args: &[String]) -> Result<(), String> {
    c.debug_kind = DebugKind::Lldb;
    if let Some(cargo) = cfg.get("cargo") {
        c.kind = AppKind::Rust;
        let cargo_args: Vec<String> = match cargo.get("args") {
            Some(v) => strings(v, ctx)?,
            None => Vec::new(),
        };
        let mut it = cargo_args.iter();
        let sub = it.next().map(String::as_str).unwrap_or("build");
        if sub == "test" {
            return Err("a cargo test build: its test binary is only known after the build".into());
        }
        if sub != "build" && sub != "run" {
            return Err(format!("cargo {sub} is not a build"));
        }
        let rest: Vec<String> = it
            .filter(|a| !a.starts_with("--message-format"))
            .cloned()
            .collect();
        let flag = |names: &[&str]| -> Option<String> {
            let mut i = rest.iter();
            while let Some(a) = i.next() {
                for n in names {
                    if a == n {
                        return i.next().cloned();
                    }
                    if let Some(v) = a.strip_prefix(&format!("{n}=")) {
                        return Some(v.to_string());
                    }
                }
            }
            None
        };
        let filter_name = cargo
            .get("filter")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .map(String::from);
        let example = flag(&["--example"]);
        let bin = flag(&["--bin"])
            .or_else(|| example.clone())
            .or(filter_name)
            .or_else(|| flag(&["--package", "-p"]));
        let Some(bin) = bin else {
            return Err("the cargo build names no binary".into());
        };
        let profile = if rest.iter().any(|a| a == "--release" || a == "-r") {
            "release"
        } else {
            "debug"
        };
        let program = if example.is_some() {
            format!("{{target_dir}}/{profile}/examples/{bin}")
        } else {
            format!("{{target_dir}}/{profile}/{bin}")
        };
        let mut run = vec!["cargo".to_string(), "run".into()];
        run.extend(rest.iter().cloned());
        if !args.is_empty() {
            run.push("--".into());
            run.extend(args.iter().cloned());
        }
        let mut pre = vec!["cargo".to_string(), "build".into()];
        pre.extend(rest);
        let mut debug = vec![program.clone()];
        debug.extend(args.iter().cloned());
        c.run = run;
        c.debug_pre = pre;
        c.debug = debug;
        c.debug_program = Some(program);
        return Ok(());
    }
    let Some(p) = cfg.get("program").and_then(Value::as_str) else {
        return Err("no program or cargo build to run".into());
    };
    let p = subst(p, ctx)?;
    c.kind = if p.contains("target/debug/") || p.contains("target/release/") {
        AppKind::Rust
    } else {
        AppKind::Custom
    };
    let mut run = vec![p.clone()];
    run.extend(args.iter().cloned());
    c.debug = run.clone();
    c.run = run;
    c.debug_program = Some(p);
    Ok(())
}

/// A list field (an array, or one string split like a shell would).
fn list(cfg: &Value, key: &str, ctx: &Ctx) -> Result<Vec<String>, String> {
    match cfg.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(v) => strings(v, ctx),
    }
}

fn strings(v: &Value, ctx: &Ctx) -> Result<Vec<String>, String> {
    match v {
        Value::String(s) => shell_split(s).iter().map(|t| subst(t, ctx)).collect(),
        Value::Array(a) => a
            .iter()
            .map(|t| match t {
                Value::String(s) => subst(s, ctx),
                other => Ok(other.to_string()),
            })
            .collect(),
        other => Ok(vec![other.to_string()]),
    }
}

/// `{root}`, `{root}/sub` for a folder relative to the root.
fn folder_text(rel: &Path) -> String {
    if rel.as_os_str().is_empty() || rel == Path::new(".") {
        "{root}".into()
    } else {
        format!("{{root}}/{}", rel.display())
    }
}

/// Replace VS Code's variables; an error is why the config cannot run.
fn subst(s: &str, ctx: &Ctx) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[i..]);
            return Ok(out);
        };
        let var = &after[..end];
        let whole = &rest[i..i + 2 + end + 1];
        match var {
            "workspaceFolder" | "workspaceRoot" => out.push_str(&folder_text(&ctx.folder)),
            "workspaceFolderBasename" => {
                let abs = normalize(&ctx.root.join(&ctx.folder));
                out.push_str(abs.file_name().and_then(|n| n.to_str()).unwrap_or_default());
            }
            "userHome" => match std::env::var("HOME") {
                Ok(h) => out.push_str(&h),
                Err(_) => out.push_str(whole),
            },
            "pathSeparator" | "/" => out.push('/'),
            v if v.starts_with("env:") => out.push_str(whole),
            v if v.starts_with("workspaceFolder:") => {
                let name = &v["workspaceFolder:".len()..];
                match ctx.named.iter().find(|f| f.name == name) {
                    Some(f) => out.push_str(&folder_text(&f.rel)),
                    None => return Err(format!("names workspace folder {name}, not found")),
                }
            }
            "file"
            | "fileBasename"
            | "fileBasenameNoExtension"
            | "fileDirname"
            | "fileDirnameBasename"
            | "fileExtname"
            | "fileWorkspaceFolder"
            | "fileWorkspaceFolderBasename"
            | "relativeFile"
            | "relativeFileDirname"
            | "lineNumber"
            | "columnNumber"
            | "selectedText" => {
                return Err(format!("needs the open file (${{{var}}})"));
            }
            v if v.starts_with("input:") => {
                return Err(format!("asks for input when started (${{{v}}})"));
            }
            v if v.starts_with("command:") => {
                return Err(format!("runs an editor command (${{{v}}})"));
            }
            v if v.starts_with("config:") => {
                return Err(format!("reads an editor setting (${{{v}}})"));
            }
            v => return Err(format!("uses ${{{v}}}")),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The working folder (resolved text) as a folder relative to the root.
fn dir_of(cwd: &str, ctx: &Ctx) -> Result<PathBuf, String> {
    let abs = if let Some(r) = cwd.strip_prefix("{root}") {
        ctx.root.join(r.trim_start_matches('/'))
    } else if cwd.starts_with('/') {
        PathBuf::from(cwd)
    } else if cwd.contains("${env:") {
        return Err(format!("runs in a folder from the environment ({cwd})"));
    } else {
        ctx.root.join(&ctx.folder).join(cwd)
    };
    let abs = normalize(&abs);
    if !abs.starts_with(ctx.root) {
        return Err("runs in a folder outside the project".into());
    }
    Ok(rel(ctx.root, &abs))
}

/// `{root}/<dir>/x` → `x` when the app runs in `<dir>`.
fn shorten(t: &str, dir: &Path) -> String {
    let prefix = if dir == Path::new(".") {
        "{root}/".to_string()
    } else {
        format!("{{root}}/{}/", dir.display())
    };
    match t.strip_prefix(&prefix) {
        Some(r) if !r.is_empty() => r.to_string(),
        _ => t.to_string(),
    }
}

/// `.` and `..` folded away, without touching the disk.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// `--port N`, `--port=N`, `-p N`.
pub(crate) fn port_in_args(args: &[String]) -> Option<u16> {
    let ok = |s: &str| s.parse::<u16>().ok().filter(|p| *p > 0);
    let mut i = args.iter();
    while let Some(a) = i.next() {
        if a == "--port" || a == "-p" {
            if let Some(p) = i.next().and_then(|n| ok(n)) {
                return Some(p);
            }
        } else if let Some(v) = a.strip_prefix("--port=")
            && let Some(p) = ok(v)
        {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temp project with `files` (path, text), canonical.
    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        for (p, text) in files {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        (t, root)
    }

    fn by<'a>(c: &'a [Candidate], name: &str) -> &'a Candidate {
        c.iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no {name} in {c:?}"))
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    const LAUNCH: &str = r#"{
  // invented configs for the reader's tests
  "version": "0.2.0",
  "configurations": [
    {
      "name": "Widget API",
      "type": "debugpy",
      "request": "launch",
      "program": "${workspaceFolder}/widget/main.py",
      "cwd": "${workspaceFolder}/widget",
      "args": ["--port", "8123", "--reload"],
      "env": { "WIDGET_MODE": "dev", "WIDGET_TOKEN": "fake-tok" },
      "envFile": "${workspaceFolder}/widget/.env.local",
    },
    {
      "name": "Gadget worker",
      "type": "python",
      "request": "launch",
      "module": "gadget.worker",
      "python": "${command:python.interpreterPath}",
      "args": "--queue fast",
    },
    {
      "name": "Sprocket web",
      "type": "pwa-node",
      "request": "launch",
      "program": "${workspaceFolder}/sprocket/server.js",
      "cwd": "${workspaceFolder}/sprocket",
      "env": { "SPROCKET_PORT": "4010" },
    },
    {
      "name": "Sprocket dev",
      "type": "node",
      "request": "launch",
      "runtimeExecutable": "pnpm",
      "runtimeArgs": ["run", "dev"],
      "cwd": "${workspaceFolder}/sprocket",
    },
    {
      "name": "Gizmo",
      "type": "lldb",
      "request": "launch",
      "cargo": {
        "args": ["build", "--bin=gizmo", "--package=gizmo", "--message-format=json"],
        "filter": { "name": "gizmo", "kind": "bin" }
      },
      "args": ["--verbose"],
    },
    {
      "name": "Gizmo tests",
      "type": "lldb",
      "request": "launch",
      "cargo": { "args": ["test", "--no-run", "--lib"] },
    },
    {
      "name": "Gizmo binary",
      "type": "codelldb",
      "request": "launch",
      "program": "${workspaceFolder}/target/debug/gizmo",
      "args": ["-p", "9001"],
    },
    { "name": "Attach widget", "type": "debugpy", "request": "attach",
      "connect": { "host": "localhost", "port": 5678 } },
    { "name": "Current file", "type": "debugpy", "request": "launch", "program": "${file}" },
    { "name": "Pick a script", "type": "node", "request": "launch", "program": "${input:script}" },
    { "name": "Go thing", "type": "go", "request": "launch", "program": "." },
    { "name": "issei: widget (local)", "type": "debugpy", "request": "attach" },
    { "name": "pr: old (local)", "type": "node", "request": "attach" },
  ],
  "compounds": [ { "name": "All", "configurations": ["Widget API", "Sprocket web"] } ]
}"#;

    #[test]
    fn launch_json_configs_become_candidates_or_reasons() {
        let (_t, root) = project(&[(".vscode/launch.json", LAUNCH)]);
        let apps = vec![App::new("widget", "widget", AppKind::Python)];
        let (c, notes) = read(&root, &apps);
        assert!(notes.is_empty(), "{notes:?}");
        let names: Vec<&str> = c.iter().map(|c| c.name.as_str()).collect();
        assert!(
            !names
                .iter()
                .any(|n| n.starts_with("issei: ") || n.starts_with("pr: "))
        );
        assert!(!names.contains(&"All"), "compounds are not read");
        assert_eq!(c.len(), 11, "{names:?}");

        // python program: cwd, args, port, env, envFile.
        let w = by(&c, "Widget API");
        assert_eq!(w.file, PathBuf::from(".vscode/launch.json"));
        assert_eq!(w.dir, PathBuf::from("widget"));
        assert_eq!(
            w.run,
            s(&["python", "main.py", "--port", "8123", "--reload"])
        );
        assert_eq!(
            w.debug,
            s(&[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}",
                "main.py",
                "--port",
                "8123",
                "--reload"
            ])
        );
        assert_eq!(w.debug_kind, DebugKind::Debugpy);
        assert_eq!(w.kind, AppKind::Python);
        assert_eq!(w.port, Some(8123));
        assert_eq!(w.role, AppRole::Service);
        assert_eq!(w.env.keys(), s(&["WIDGET_MODE", "WIDGET_TOKEN"]));
        assert_eq!(w.env_file, Some(PathBuf::from("widget/.env.local")));
        assert!(!w.checked, "a detected app sits in widget/");
        assert!(!format!("{w:?}").contains("fake-"), "Debug shows keys only");
        let app = w.to_app();
        assert_eq!(app.app_id, "widget-api");
        assert_eq!(app.name, "Widget API");
        assert_eq!(app.env_target, PathBuf::from("widget/.env.local"));
        assert_eq!(app.default_port, Some(8123));

        // python module, the editor's interpreter, args as one string.
        let g = by(&c, "Gadget worker");
        assert_eq!(g.dir, PathBuf::from("."));
        assert_eq!(
            g.run,
            s(&["python", "-m", "gadget.worker", "--queue", "fast"])
        );
        assert_eq!(
            &g.debug[..5],
            &s(&[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}"
            ])[..]
        );
        assert_eq!(
            &g.debug[5..],
            &s(&["-m", "gadget.worker", "--queue", "fast"])[..]
        );
        assert_eq!(g.role, AppRole::Task, "no port: a task");
        assert!(g.checked);

        // node program, port from env.
        let n = by(&c, "Sprocket web");
        assert_eq!(n.dir, PathBuf::from("sprocket"));
        assert_eq!(n.run, s(&["node", "server.js"]));
        assert_eq!(n.debug, s(&["node", INSPECT, "server.js"]));
        assert_eq!(n.debug_kind, DebugKind::Node);
        assert_eq!(n.port_key.as_deref(), Some("SPROCKET_PORT"));
        assert_eq!(n.port, Some(4010));

        // node through a runtime.
        let d = by(&c, "Sprocket dev");
        assert_eq!(d.run, s(&["pnpm", "run", "dev"]));
        assert_eq!(
            d.debug,
            s(&[
                "NODE_OPTIONS=--inspect=127.0.0.1:{debug_port}",
                "pnpm",
                "run",
                "dev"
            ])
        );

        // lldb through cargo.
        let z = by(&c, "Gizmo");
        assert_eq!(z.kind, AppKind::Rust);
        assert_eq!(
            z.run,
            s(&[
                "cargo",
                "run",
                "--bin=gizmo",
                "--package=gizmo",
                "--",
                "--verbose"
            ])
        );
        assert_eq!(
            z.debug_pre,
            s(&["cargo", "build", "--bin=gizmo", "--package=gizmo"])
        );
        assert_eq!(z.debug, s(&["{target_dir}/debug/gizmo", "--verbose"]));
        assert_eq!(z.debug_program.as_deref(), Some("{target_dir}/debug/gizmo"));
        assert_eq!(z.debug_kind, DebugKind::Lldb);

        // lldb program: argv[0] stays under {root}; -p N is a port.
        let b = by(&c, "Gizmo binary");
        assert_eq!(b.run, s(&["{root}/target/debug/gizmo", "-p", "9001"]));
        assert_eq!(b.port, Some(9001));

        // The ones that cannot run, with their reasons.
        let reason = |n: &str| by(&c, n).reason.clone().unwrap_or_default();
        assert_eq!(
            reason("Gizmo tests"),
            "a cargo test build: its test binary is only known after the build"
        );
        assert_eq!(reason("Attach widget"), "attach only, nothing to run");
        assert_eq!(reason("Current file"), "needs the open file (${file})");
        assert_eq!(
            reason("Pick a script"),
            "asks for input when started (${input:script})"
        );
        assert_eq!(reason("Go thing"), "type go is not handled yet");
        for n in [
            "Gizmo tests",
            "Attach widget",
            "Current file",
            "Pick a script",
            "Go thing",
        ] {
            let x = by(&c, n);
            assert!(!x.checked && !x.selectable() && x.run.is_empty(), "{n}");
        }
        // Ids are unique and the chosen ones become apps.
        let mut ids: Vec<&str> = c.iter().map(|c| c.app_id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), c.len());
        let chosen = chosen(&c);
        assert!(chosen.iter().all(|(a, _)| a.app_id != "widget-api"));
        assert_eq!(
            chosen.len(),
            5,
            "{:?}",
            chosen.iter().map(|(a, _)| &a.app_id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_broken_or_huge_file_is_one_note() {
        let (_t, root) = project(&[(
            ".vscode/launch.json",
            "{ \"configurations\": [ { \"name\": ",
        )]);
        let (c, notes) = read(&root, &[]);
        assert!(c.is_empty());
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with(".vscode/launch.json: not read (line "),
            "{notes:?}"
        );

        let big = format!(
            "{{\"configurations\": [], \"pad\": \"{}\"}}",
            "x".repeat(MAX_BYTES as usize)
        );
        let (_t, root) = project(&[(".vscode/launch.json", &big)]);
        let (c, notes) = read(&root, &[]);
        assert!(c.is_empty());
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("too big to read"), "{notes:?}");

        // Odd shapes are skipped quietly, never a panic.
        for text in [
            "[]",
            "{\"configurations\": 3}",
            "{\"configurations\": [1, null, {}]}",
            "",
        ] {
            let (_t, root) = project(&[(".vscode/launch.json", text)]);
            let (c, _) = read(&root, &[]);
            assert!(c.iter().all(|c| !c.selectable()), "{text}");
        }
    }

    #[test]
    fn app_folders_and_code_workspace_files_are_read() {
        let app_launch = r#"{ "configurations": [
            { "name": "Api", "type": "node", "request": "launch",
              "program": "${workspaceFolder}/index.js", "args": ["--port=7001"] },
            { "name": "Api basename", "type": "node", "request": "launch",
              "program": "${workspaceFolderBasename}.js" }
        ] }"#;
        let ws = r#"{
          "folders": [ { "path": "services/api", "name": "api-folder" }, { "path": "tools" } ],
          "launch": { "configurations": [
            { "name": "Tool", "type": "debugpy", "request": "launch",
              "program": "${workspaceFolder:tools}/run.py", "cwd": "${workspaceFolder:tools}" },
            { "name": "Api again", "type": "node", "request": "launch",
              "program": "${workspaceFolder:api-folder}/index.js", "cwd": "${workspaceFolder:api-folder}" },
            { "name": "Elsewhere", "type": "node", "request": "launch",
              "program": "${workspaceFolder:nope}/x.js" },
            { "name": "Outside", "type": "node", "request": "launch", "program": "x.js", "cwd": "/" },
          ] }
        }"#;
        let (_t, root) = project(&[
            ("services/api/.vscode/launch.json", app_launch),
            ("demo.code-workspace", ws),
        ]);
        let apps = vec![App::new("api", "services/api", AppKind::Node)];
        let (c, notes) = read(&root, &apps);
        assert!(notes.is_empty(), "{notes:?}");
        let a = by(&c, "Api");
        assert_eq!(a.file, PathBuf::from("services/api/.vscode/launch.json"));
        assert_eq!(a.dir, PathBuf::from("services/api"));
        assert_eq!(a.run, s(&["node", "index.js", "--port=7001"]));
        assert_eq!(a.port, Some(7001));
        assert_eq!(a.app_id, "api-2", "unique against the detected app");
        assert!(!a.checked, "the detected app sits there");
        assert_eq!(by(&c, "Api basename").run, s(&["node", "api.js"]));
        let t = by(&c, "Tool");
        assert_eq!(t.file, PathBuf::from("demo.code-workspace"));
        assert_eq!(t.dir, PathBuf::from("tools"));
        assert_eq!(t.run, s(&["python", "run.py"]));
        assert!(t.checked);
        assert_eq!(by(&c, "Api again").dir, PathBuf::from("services/api"));
        assert_eq!(
            by(&c, "Elsewhere").reason.as_deref(),
            Some("names workspace folder nope, not found")
        );
        assert_eq!(
            by(&c, "Outside").reason.as_deref(),
            Some("runs in a folder outside the project")
        );
    }

    #[test]
    fn a_config_that_runs_debugpy_itself_is_read_as_its_program() {
        let (_t, root) = project(&[
            ("svc/server.py", ""),
            (
                ".vscode/launch.json",
                r#"{ "configurations": [
                    { "name": "debug-server-py", "type": "debugpy", "request": "launch",
                      "module": "debugpy",
                      "args": ["--listen", "5678", "--wait-for-client", "svc/server.py", "--port", "8500"] },
                    { "name": "attach-by-pid", "type": "debugpy", "request": "launch",
                      "module": "debugpy", "args": ["--listen", "5678", "--pid", "42"] }
                ] }"#,
            ),
        ]);
        let (c, _) = read(&root, &[]);
        let d = by(&c, "debug-server-py");
        assert_eq!(d.run, s(&["python", "svc/server.py", "--port", "8500"]));
        assert_eq!(
            d.debug,
            s(&[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}",
                "svc/server.py",
                "--port",
                "8500"
            ]),
            "one debugpy: issei's"
        );
        assert_eq!(d.port, Some(8500));
        // What 5.0 stored, so a store from then still knows the app.
        let (run, debug) = d.legacy.clone().unwrap();
        assert_eq!(run[..3], s(&["python", "-m", "debugpy"]));
        assert_eq!(debug.iter().filter(|t| *t == "debugpy").count(), 2);
        assert!(
            by(&c, "attach-by-pid")
                .reason
                .as_deref()
                .unwrap()
                .contains("attaches")
        );
    }

    #[test]
    fn a_config_that_runs_a_detected_apps_program_is_its_debug_setup() {
        let (_t, root) = project(&[
            ("svc/server.py", ""),
            (
                ".vscode/launch.json",
                r#"{ "configurations": [
                    { "name": "debug-server-py", "type": "debugpy", "request": "launch",
                      "program": "${workspaceFolder}/svc/server.py" },
                    { "name": "migrate", "type": "debugpy", "request": "launch",
                      "program": "${workspaceFolder}/svc/migrate.py" }
                ] }"#,
            ),
        ]);
        let mut web = App::new("adaptcli", "svc", AppKind::Python);
        web.run = s(&["uv", "run", "python", "server.py"]);
        let apps = [web];
        let (mut c, _) = read(&root, &apps);
        mark_debug_setups(&mut c, &apps);
        let d = by(&c, "debug-server-py");
        assert_eq!(d.debugs.as_deref(), Some("adaptcli"));
        assert!(d.checked);
        assert!(by(&c, "migrate").debugs.is_none(), "another program");
        // Not an app: only the other config would be one.
        let as_apps: Vec<String> = chosen(&c).iter().map(|(a, _)| a.name.clone()).collect();
        assert!(
            !as_apps.contains(&"debug-server-py".to_string()),
            "{as_apps:?}"
        );
        assert_eq!(debug_setups(&c).len(), 1);
        let sum = d.summary(false);
        assert_eq!(
            (sum.onboarded, sum.debug_of.as_deref()),
            (false, Some("adaptcli"))
        );
    }

    #[test]
    fn variables_resolve_or_say_why_not() {
        let named = vec![Folder {
            name: "proj".into(),
            rel: ".".into(),
        }];
        let root = Path::new("/r/proj");
        let ctx = Ctx {
            root,
            folder: PathBuf::from("sub"),
            named: &named,
        };
        assert_eq!(subst("${workspaceFolder}/a", &ctx).unwrap(), "{root}/sub/a");
        assert_eq!(subst("${workspaceRoot}", &ctx).unwrap(), "{root}/sub");
        assert_eq!(
            subst("${workspaceFolder:proj}/a", &ctx).unwrap(),
            "{root}/a"
        );
        assert_eq!(subst("${workspaceFolderBasename}", &ctx).unwrap(), "sub");
        assert_eq!(subst("${env:HOME}/x", &ctx).unwrap(), "${env:HOME}/x");
        assert_eq!(subst("plain ${", &ctx).unwrap(), "plain ${");
        assert!(
            subst("${relativeFile}", &ctx)
                .unwrap_err()
                .contains("open file")
        );
        assert!(
            subst("${command:pickProcess}", &ctx)
                .unwrap_err()
                .contains("editor command")
        );
        assert!(
            subst("${config:x.y}", &ctx)
                .unwrap_err()
                .contains("editor setting")
        );
        assert_eq!(
            subst("${defaultBuildTask}", &ctx).unwrap_err(),
            "uses ${defaultBuildTask}"
        );
        assert_eq!(port_in_args(&s(&["-p", "pkg"])), None);
        assert_eq!(port_in_args(&s(&["--port", "0"])), None);
    }

    #[test]
    fn reading_writes_nothing() {
        let (_t, root) = project(&[(".vscode/launch.json", LAUNCH)]);
        let path = root.join(".vscode/launch.json");
        let before = (
            std::fs::read(&path).unwrap(),
            std::fs::metadata(&path).unwrap().modified().unwrap(),
        );
        let _ = read(&root, &[]);
        let after = (
            std::fs::read(&path).unwrap(),
            std::fs::metadata(&path).unwrap().modified().unwrap(),
        );
        assert_eq!(before, after);
        let entries: Vec<_> = std::fs::read_dir(root.join(".vscode"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1, "nothing created beside it");
        let (_t, root) = project(&[("main.py", "")]);
        let _ = read(&root, &[]);
        assert!(!root.join(".vscode").exists());
    }

    /// Real data, by hand: `ISSEI_VSCODE_ROOTS` = project folders, one
    /// per line. Prints counts per outcome only (no names, no values) and
    /// checks the files are left as they were.
    #[test]
    #[ignore]
    fn real_launch_files_counts() {
        let Ok(list) = std::env::var("ISSEI_VSCODE_ROOTS") else {
            return;
        };
        for (n, line) in list.lines().filter(|l| !l.trim().is_empty()).enumerate() {
            let root = Path::new(line.trim()).canonicalize().unwrap();
            let launch = root.join(".vscode/launch.json");
            let before = std::fs::read(&launch).ok();
            let draft = crate::detect::scan(&root, &crate::config::Config::default()).unwrap();
            assert_eq!(std::fs::read(&launch).ok(), before, "read only");
            let mut tally: std::collections::BTreeMap<String, usize> = Default::default();
            for c in &draft.vscode {
                let key = match &c.reason {
                    None if c.checked => "selectable, checked".to_string(),
                    None => "selectable, unchecked (app in folder)".to_string(),
                    // The reason without the variable it names.
                    Some(r) => r.split(" (").next().unwrap_or(r).to_string(),
                };
                *tally.entry(key).or_default() += 1;
            }
            let notes = draft
                .notes
                .iter()
                .filter(|n| n.contains("debug configs are skipped"))
                .count();
            println!(
                "file {}: {} config(s) {tally:?}, {notes} note(s)",
                n + 1,
                draft.vscode.len()
            );
            for c in draft.vscode.iter().filter(|c| c.selectable()) {
                println!(
                    "  {:?} {:?} dir-depth {} argv-len {} debug-len {} port {} env-keys {}",
                    c.kind,
                    c.debug_kind,
                    c.dir.components().count(),
                    c.run.len(),
                    c.debug.len(),
                    c.port.is_some(),
                    c.env.0.len()
                );
            }
        }
    }
}
