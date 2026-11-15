//! `kludge debug vscode [dir]` - a project's `.vscode/launch.json` as
//! `[[launch]]` TOML for the `debug` document (`kludge config edit
//! debug`), the configurations it leaves out as `#` comments. The
//! conversion is `kludge_dap::vscode`, the same the editor's `F5` picker
//! runs; this prints it so a user can paste and edit. Reads only.
//!
//! `kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...`
//! (8.0, `docs/plans/debug-sets.md`; the contract Pluck builds on): a new
//! session with the Editor in front and the debug set opened in it - one
//! workspace and one attached debugger per app. Parsed here (pure,
//! [`parse_set`]); carried as `ClientMsg::OpenTab { name: "editor",
//! targets: ["debug-set:<json>"] }` (protocol 22) to the editor's
//! `Tab::open_target`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use color_eyre::eyre::eyre;
use kludge_dap::{LaunchConfig, LaunchRequest};
use kludge_tab_editor::debug_set::{AppAdapter, DebugAppArg, DebugSetOpen};
use serde::Serialize;

/// `kludge debug --set`'s usage, named in its errors.
pub(crate) const SET_USAGE: &str =
    "kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...";

/// Run `kludge debug <args>`.
pub fn run(args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        Some(a) if is_set_flag(a) => run_set(args),
        Some("vscode") => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let text = vscode_text(&dir).map_err(|e| eyre!("debug vscode: {e}"))?;
            print!("{text}");
            Ok(())
        }
        Some(other) => {
            print_help();
            Err(eyre!("debug: unknown subcommand `{other}` - see above"))
        }
    }
}

fn print_help() {
    eprintln!(
        "kludge debug vscode [dir]   Print <dir>/.vscode/launch.json (default: .) as [[launch]]\n\
         \x20                           TOML for the `debug` document (kludge config edit debug).\n\
         kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...\n\
         \x20                           A new session on the Editor with the debug set <name>: one\n\
         \x20                           workspace and one attached debugger per app (<adapter>:\n\
         \x20                           debugpy, node; the app already listens on 127.0.0.1:<port>).\n\
         \x20                           No --app: the set's remembered apps. A stop switches to\n\
         \x20                           its app; <leader> w N switches, <leader> d d turns one off."
    );
}

/// `--set` / `--app` (also `--set=x`): the debug-set form.
fn is_set_flag(a: &str) -> bool {
    ["--set", "--app"]
        .iter()
        .any(|f| a == *f || a.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
}

/// What `kludge debug --set` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetArgs {
    pub name: String,
    pub apps: Vec<DebugAppArg>,
}

/// The words after `kludge debug` (`--set <name> --app ...`), roots
/// resolved against `cwd` and checked by `is_dir` / `canonical`. An error
/// is the line after `kludge: debug: ` (exit 2).
pub(crate) fn parse_set(
    args: &[String],
    cwd: &Path,
    canonical: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Result<SetArgs, String> {
    let mut name: Option<String> = None;
    let mut specs: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut value = || inline.clone().or_else(|| it.next().cloned());
        match flag {
            "--set" => {
                let v = value().ok_or_else(|| format!("--set needs a name - {SET_USAGE}"))?;
                if name.is_some() {
                    return Err("--set given twice".into());
                }
                name = Some(v);
            }
            "--app" => specs.push(value().ok_or_else(|| {
                format!("--app needs <app>=<root>:<port>:<adapter> - {SET_USAGE}")
            })?),
            f if f.starts_with('-') => return Err(format!("unknown flag `{f}` - {SET_USAGE}")),
            other => return Err(format!("unexpected `{other}` - {SET_USAGE}")),
        }
    }
    let name = name.ok_or_else(|| format!("--set <name> is needed - {SET_USAGE}"))?;
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(format!("--set needs a name - {SET_USAGE}"));
    }
    if name.contains('/') {
        return Err(format!("set name `{name}` cannot hold `/`"));
    }
    let mut apps: Vec<DebugAppArg> = Vec::new();
    for spec in &specs {
        let app = parse_app(spec, cwd, canonical)?;
        if apps.iter().any(|a| a.app == app.app) {
            return Err(format!("app `{}` given twice", app.app));
        }
        apps.push(app);
    }
    Ok(SetArgs { name, apps })
}

/// One `--app <app>=<root>:<port>:<adapter>`, parsed from the right: the
/// adapter after the last `:`, the port before it, the rest the root
/// (which may hold `:`).
pub(crate) fn parse_app(
    spec: &str,
    cwd: &Path,
    canonical: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Result<DebugAppArg, String> {
    let shape = || format!("--app `{spec}`: expected <app>=<root>:<port>:<adapter>");
    let (app, rest) = spec.split_once('=').ok_or_else(shape)?;
    let (rest, adapter) = rest.rsplit_once(':').ok_or_else(shape)?;
    let (root, port) = rest.rsplit_once(':').ok_or_else(shape)?;
    let app = app.trim();
    if app.is_empty()
        || !app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "app name `{app}`: letters, digits, `_` and `-` only"
        ));
    }
    let app = app.to_ascii_lowercase();
    let adapter = AppAdapter::parse(adapter)
        .ok_or_else(|| format!("app `{app}`: adapter `{adapter}` - one of debugpy, node"))?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("app `{app}`: port `{port}` - a number 1..65535"))?;
    if root.is_empty() {
        return Err(format!("app `{app}`: no root - {}", shape()));
    }
    let given = Path::new(root);
    let joined = if given.is_absolute() {
        given.to_path_buf()
    } else {
        cwd.join(given)
    };
    let root = canonical(&joined)
        .ok_or_else(|| format!("app `{app}`: root `{root}` is not a directory"))?;
    Ok(DebugAppArg {
        app,
        root: root.display().to_string(),
        port,
        adapter,
    })
}

/// The canonical path of a directory, `None` for anything else.
fn canonical_dir(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().filter(|c| c.is_dir())
}

/// The remembered debug sets' names (the store opened read-only; none
/// without a store).
fn remembered_sets() -> color_eyre::Result<Vec<String>> {
    let path = kludge_storage::default_db_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let store = kludge_storage::SqliteStore::open_read_only(&path)
        .map_err(|e| eyre!("debug: the store: {e}"))?;
    Ok(kludge_tab_editor::debug_set::set_names(&store))
}

/// The `debug-set:` target the editor opens.
pub(crate) fn set_target(set: &SetArgs) -> String {
    let open = DebugSetOpen {
        name: set.name.clone(),
        apps: set.apps.clone(),
    };
    format!(
        "{}{}",
        kludge_tab_api::TARGET_DEBUG_SET,
        serde_json::to_string(&open).unwrap_or_default()
    )
}

/// `kludge debug --set ...`: a usage error is one line, exit 2; then a
/// new attached session on the Editor with the set open (its exit code
/// is the session's; a failure to start is 1).
fn run_set(args: &[String]) -> color_eyre::Result<()> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let set = match parse_set(args, &cwd, &canonical_dir) {
        Ok(s) => s,
        Err(why) => {
            eprintln!("kludge: debug: {why}");
            return crate::cli_out::exit(crate::cli_out::EXIT_USAGE);
        }
    };
    if set.apps.is_empty() {
        let names = remembered_sets()?;
        if !names.contains(&set.name) {
            let there = if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            };
            eprintln!(
                "kludge: debug: no debug set `{}` (there are: {there})",
                set.name
            );
            return crate::cli_out::exit(crate::cli_out::EXIT_USAGE);
        }
    }
    crate::exit_with(crate::client::run(crate::client::ClientMode::NewWithTab(
        "editor".into(),
        vec![set_target(&set)],
    )))
}

/// One `[[launch]]` entry as printed: the document's field order, maps
/// sorted, empty optional fields left out.
#[derive(Serialize)]
struct Printed<'a> {
    name: &'a str,
    adapter: &'a str,
    /// Written for an attach only (`launch` is the default).
    #[serde(skip_serializing_if = "LaunchRequest::is_launch")]
    request: LaunchRequest,
    /// An attach has none: left out then (a launch keeps `program = ""`).
    #[serde(skip_serializing_if = "Option::is_none")]
    program: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    args: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_launch: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    extra: BTreeMap<&'a str, &'a toml::Value>,
}

#[derive(Serialize)]
struct Doc<'a> {
    launch: [Printed<'a>; 1],
}

fn launch_toml(c: &LaunchConfig) -> Result<String, String> {
    let printed = Printed {
        name: &c.name,
        adapter: &c.adapter,
        request: c.request,
        program: (c.request.is_launch() || !c.program.is_empty()).then_some(c.program.as_str()),
        args: &c.args,
        cwd: c.cwd.as_deref(),
        pre_launch: c.pre_launch.as_deref(),
        env: c
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect(),
        extra: c.extra.iter().map(|(k, v)| (k.as_str(), v)).collect(),
    };
    toml::to_string(&Doc { launch: [printed] }).map_err(|e| format!("{}: {e}", c.name))
}

/// `<dir>/.vscode/launch.json` as `[[launch]]` TOML: a header, a `#`
/// line per skipped configuration, then each entry with its notes (and,
/// for debugpy, where its adapter is) as comments above it. `Err` when
/// the file is missing or does not parse.
pub fn vscode_text(dir: &Path) -> Result<String, String> {
    let root = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let file = root.join(".vscode").join("launch.json");
    let imported = kludge_dap::vscode::import_launch_json(&root)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .ok_or_else(|| format!("no {}", file.display()))?;
    let mut out = format!(
        "# From {} - paste into the `debug` document (kludge config edit debug).\n",
        file.display()
    );
    for (name, why) in &imported.skipped {
        out.push_str(&format!("# skipped {name:?}: {why}\n"));
    }
    for c in &imported.configs {
        out.push('\n');
        for (_, note) in imported.notes.iter().filter(|(n, _)| *n == c.name) {
            out.push_str(&format!("# {note}\n"));
        }
        if c.adapter == "debugpy" {
            out.push_str(&format!("# debugpy: {}\n", kludge_dap::debugpy_note(c)));
        }
        out.push_str(&launch_toml(c)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Every path given is a directory, `/c` + the path.
    fn any_dir(p: &Path) -> Option<PathBuf> {
        Some(Path::new("/c").join(p.strip_prefix("/").unwrap_or(p)))
    }

    fn no_dir(_: &Path) -> Option<PathBuf> {
        None
    }

    fn parse(v: &[&str]) -> Result<SetArgs, String> {
        parse_set(&s(v), Path::new("/home/u/w"), &any_dir)
    }

    /// Parsed from the right: a root may hold `:`; a relative root joins
    /// the cwd; the app name is lowercased; `--x=v` works too.
    #[test]
    fn apps_parse_from_the_right() {
        let set = parse(&[
            "--set",
            "demo",
            "--app",
            "API=/srv/a:b/api:5678:debugpy",
            "--app=web=web:9229:NODE",
        ])
        .unwrap();
        assert_eq!(set.name, "demo");
        assert_eq!(set.apps.len(), 2);
        assert_eq!(set.apps[0].app, "api");
        assert_eq!(set.apps[0].root, "/c/srv/a:b/api");
        assert_eq!(set.apps[0].port, 5678);
        assert_eq!(set.apps[0].adapter, AppAdapter::Debugpy);
        assert_eq!(set.apps[1].root, "/c/home/u/w/web");
        assert_eq!(set.apps[1].adapter, AppAdapter::Node);
        // No --app: the remembered set (checked by `run_set`).
        assert_eq!(parse(&["--set=demo"]).unwrap().apps, []);
        let t = set_target(&set);
        assert!(
            t.starts_with("debug-set:{\"name\":\"demo\",\"apps\":[{\"app\":\"api\""),
            "{t}"
        );
    }

    /// Every usage error is one line.
    #[test]
    fn usage_errors_name_the_problem() {
        let e = |v: &[&str]| parse(v).unwrap_err();
        assert_eq!(e(&["--set"]), format!("--set needs a name - {SET_USAGE}"));
        assert_eq!(
            e(&["--app", "a=/r:1:debugpy"]),
            format!("--set <name> is needed - {SET_USAGE}")
        );
        assert_eq!(e(&["--set", "x", "--set", "y"]), "--set given twice");
        assert_eq!(e(&["--set", "a/b"]), "set name `a/b` cannot hold `/`");
        assert_eq!(
            e(&["--set", "x", "--nope"]),
            format!("unknown flag `--nope` - {SET_USAGE}")
        );
        assert_eq!(
            e(&["--set", "x", "stray"]),
            format!("unexpected `stray` - {SET_USAGE}")
        );
        assert_eq!(
            e(&["--set", "x", "--app"]),
            format!("--app needs <app>=<root>:<port>:<adapter> - {SET_USAGE}")
        );
        assert_eq!(
            e(&["--set", "x", "--app", "api"]),
            "--app `api`: expected <app>=<root>:<port>:<adapter>"
        );
        assert_eq!(
            e(&["--set", "x", "--app", "api=/r:debugpy"]),
            "--app `api=/r:debugpy`: expected <app>=<root>:<port>:<adapter>"
        );
        assert_eq!(
            e(&["--set", "x", "--app", "a.b=/r:1:debugpy"]),
            "app name `a.b`: letters, digits, `_` and `-` only"
        );
        assert_eq!(
            e(&["--set", "x", "--app", "a=/r:1:gdb"]),
            "app `a`: adapter `gdb` - one of debugpy, node"
        );
        for port in ["0", "70000", "x"] {
            assert_eq!(
                e(&["--set", "x", "--app", &format!("a=/r:{port}:node")]),
                format!("app `a`: port `{port}` - a number 1..65535")
            );
        }
        assert_eq!(
            e(&["--set", "x", "--app", "a=/r:1:node", "--app", "A=/s:2:node"]),
            "app `a` given twice"
        );
        let no = parse_set(
            &s(&["--set", "x", "--app", "a=/nope:1:node"]),
            Path::new("/"),
            &no_dir,
        )
        .unwrap_err();
        assert_eq!(no, "app `a`: root `/nope` is not a directory");
    }

    /// `--set` / `--app` route to the set form; `vscode` stays a verb.
    #[test]
    fn the_set_flags_are_recognised() {
        assert!(is_set_flag("--set") && is_set_flag("--set=x") && is_set_flag("--app"));
        assert!(!is_set_flag("vscode") && !is_set_flag("--settle"));
    }

    #[test]
    fn vscode_text_prints_launch_toml() {
        let dir = std::env::temp_dir().join(format!("kludge-debug-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(vscode_text(&dir).unwrap_err().starts_with("no "));
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        std::fs::write(
            dir.join(".vscode/launch.json"),
            r#"{
                // comments are fine
                "configurations": [
                    { "name": "py", "type": "debugpy", "request": "launch", "program": "${file}",
                      "python": "/usr/bin/python3", "args": ["-v", "x y"], "justMyCode": false,
                      "env": { "A": "1" }, "preLaunchTask": "build" },
                    { "name": "rust", "type": "lldb", "request": "launch",
                      "cargo": { "args": ["build", "--bin", "x"] },
                      "sourceMap": { "/rustc/abc": "/src" },
                      "initCommands": ["settings set target.x 1"] },
                    { "name": "node", "type": "node", "request": "launch", "program": "${workspaceFolder}/index.js",
                      "skipFiles": ["<node_internals>/**"], "timeout": 2.5, "port": 9229 },
                    { "name": "att", "type": "debugpy", "request": "attach",
                      "connect": { "host": "localhost", "port": 5678 } },
                    { "name": "pick", "type": "debugpy", "request": "attach",
                      "processId": "${command:pickProcess}" },
                ]
            }"#,
        )
        .unwrap();
        let text = vscode_text(&dir).unwrap();
        // The skipped one is a comment, and so is a note.
        let skipped = text
            .lines()
            .find(|l| l.contains("\"pick\""))
            .expect("skipped line");
        assert!(
            skipped.starts_with("# skipped") && skipped.contains("pickProcess"),
            "{text}"
        );
        // The attach entry says so (and has no program); a launch entry
        // has no `request` line.
        assert_eq!(text.matches("request = \"attach\"").count(), 1, "{text}");
        assert_eq!(text.matches("request =").count(), 1, "{text}");
        let att = &text[text.find("name = \"att\"").unwrap()..];
        assert!(!att.contains("program"), "{text}");
        assert!(
            text.lines()
                .any(|l| l.starts_with('#') && l.contains("preLaunchTask")),
            "{text}"
        );
        // The Python entry says where its adapter comes from.
        assert!(text.lines().any(|l| l.starts_with("# debugpy: ")), "{text}");
        // Round trip: the printed TOML parses to the converted configs.
        let parsed =
            kludge_dap::DebugConfig::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let root = std::fs::canonicalize(&dir).unwrap();
        let want = kludge_dap::vscode::import_launch_json(&root)
            .unwrap()
            .unwrap()
            .configs;
        assert_eq!(parsed.launch.len(), 4, "{text}");
        for (got, want) in parsed.launch.iter().zip(&want) {
            assert_eq!(got.name, want.name);
            assert_eq!(got.adapter, want.adapter);
            assert_eq!(got.request, want.request);
            assert_eq!(got.program, want.program);
            assert_eq!(got.args, want.args);
            assert_eq!(got.cwd, want.cwd);
            assert_eq!(got.env, want.env);
            assert_eq!(got.pre_launch, want.pre_launch);
            assert_eq!(got.extra, want.extra, "{text}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
