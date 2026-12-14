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
//!
//! `kludge debug --project <slug>` / `--profile <name>` (8.19,
//! `docs/plans/kludge-debug-one-tab.md`; the contract Pluck's Kludge route
//! builds on): a new session with the Editor in front that starts `issei
//! launch` itself and debugs the apps in one tab. Parsed here (pure,
//! [`parse_project`]); Issei found on `PATH` and its version checked
//! (5.0.0 or newer) here, so a missing or old one is one line offering
//! the `--set --app` attach; carried as `ClientMsg::OpenTab { name:
//! "editor", targets: ["debug-project:<json>"] }` (no protocol change).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use color_eyre::eyre::eyre;
use kludge_dap::{LaunchConfig, LaunchRequest};
use kludge_tab_editor::debug_set::{AppAdapter, DebugAppArg, DebugSetOpen};
use serde::Serialize;

/// `kludge debug --set`'s usage, named in its errors.
pub(crate) const SET_USAGE: &str =
    "kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]... [--entry <app>=<file>]...";

/// `kludge debug --set ... --ended`'s usage (8.15), named in its errors.
pub(crate) const ENDED_USAGE: &str =
    "kludge debug --set <name> --ended <app> [--reason <text> | --reason -]";

/// `kludge debug --set ... --relaunch`'s usage (8.15).
pub(crate) const RELAUNCH_USAGE: &str = "kludge debug --set <name> --relaunch --app <app>=<root>:<port>:<adapter>... [--entry <app>=<file>]...";

/// `kludge debug --set ... --close`'s usage (8.15).
pub(crate) const CLOSE_USAGE: &str = "kludge debug --set <name> --close";

/// `kludge debug --set ... --join`'s usage (8.15).
pub(crate) const JOIN_USAGE: &str = "kludge debug --set <name> --join [--app <app>=<root>:<port>:<adapter>]... [--entry <app>=<file>]...";

/// `kludge debug --project` / `--profile`'s usage (8.19).
pub(crate) const PROJECT_USAGE: &str = "kludge debug (--project <slug> [--apps a,b] | --profile <name>) [--env <env>] [--debug-apps a,b] [--env-policy <policy>]";

/// `kludge debug --project ... --stop`'s usage (8.19.1).
pub(crate) const PROJECT_STOP_USAGE: &str =
    "kludge debug (--project <slug> | --profile <name>) [--env <env>] --stop";

/// The most of stdin `--reason -` reads; the reason itself is cut to
/// `debug_set::REASON_MAX` after.
const REASON_READ_MAX: u64 = 64 * 1024;

/// Run `kludge debug <args>`.
pub fn run(args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        Some(a) if is_set_flag(a) => run_set(args),
        Some(a) if is_project_flag(a) => run_project(args),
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
         \x20                           its app; <leader> w N switches, <leader> d d turns one off.\n\
         \x20                           --entry <app>=<file>: the file the app starts in (absolute\n\
         \x20                           or under its root), opened in the Editor.\n\
         kludge debug --set <name> --ended <app> [--reason <text> | --reason -]\n\
         \x20                           Tell the running session that has the set open that <app>\n\
         \x20                           ended (and why; - reads the reason from stdin): it stops\n\
         \x20                           attaching to it. Exit 0 told, 1 no session has the set\n\
         \x20                           open, 2 usage, 3 the running server is another version.\n\
         \x20                           Never starts a server or a session.\n\
         kludge debug --set <name> --relaunch --app <app>=<root>:<port>:<adapter>... [--entry <app>=<file>]...\n\
         \x20                           The running session with the set attaches to these apps'\n\
         \x20                           new runs (ports may differ; ended / failed cleared; waits\n\
         \x20                           until the port listens). Exits as --ended.\n\
         kludge debug --set <name> --close\n\
         \x20                           End every session that has the set open (debuggers\n\
         \x20                           disconnected first; their clients exit). Exits as --ended.\n\
         kludge debug --set <name> --join [--app ...]... [--entry ...]...\n\
         \x20                           This terminal attaches to the session holding the set when\n\
         \x20                           no client has it (its debuggers and breakpoints as they\n\
         \x20                           are); no session holds it: opens it as --set does. One\n\
         \x20                           attached elsewhere: exit 1, named.\n\
         kludge debug --project <slug> [--apps a,b] [--env <env>] [--debug-apps a,b] [--env-policy <p>]\n\
         kludge debug --profile <name> [--env <env>] [--debug-apps a,b] [--env-policy <p>]\n\
         \x20                           A new session on the Editor that starts the apps itself\n\
         \x20                           (issei launch, no pane) and debugs them in one tab: every\n\
         \x20                           app's output from its first line, a debugger attached as\n\
         \x20                           each one listens. --apps: which apps run (default: the\n\
         \x20                           enabled ones); --debug-apps: these under the debugger, the\n\
         \x20                           rest run (default: all). <leader> d q stops the apps,\n\
         \x20                           <leader> d l leaves them running; closing the pane (or\n\
         \x20                           the client going away) stops them. Issei gets this\n\
         \x20                           shell's PATH, UV_PROJECT_ENVIRONMENT, ISSEI_HOME and\n\
         \x20                           KLUG_HOME. Needs Issei 5.0.0+ on PATH; without it,\n\
         \x20                           attach with --set --app instead.\n\
         kludge debug (--project <slug> | --profile <name>) [--env <env>] --stop\n\
         \x20                           Stop that launch (every env of it without --env) from\n\
         \x20                           anywhere, from the moment it starts: one SIGTERM to\n\
         \x20                           issei, then wait for its down (apps stopped, .env files\n\
         \x20                           restored). Exit 0 stopped, 1 nothing running for it (or\n\
         \x20                           no server, or not down in 30 s), 2 usage, 3 the running\n\
         \x20                           server is another version. Never starts a server."
    );
}

/// The `--project` forms' flags (also `--project=x`).
fn is_project_flag(a: &str) -> bool {
    a == "--stop"
        || PROJECT_FLAGS
            .iter()
            .any(|f| a == *f || a.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
}

/// The two forms of `kludge debug --project` / `--profile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectCmd {
    /// Launch and debug it in a new session (8.19).
    Open(kludge_tab_editor::debug_launch::DebugProjectOpen),
    /// `--stop` (8.19.1): stop the launch this server started for it.
    Stop(kludge_tab_editor::debug_set::LaunchTarget),
}

/// `kludge debug --project ...` / `--profile ...` with or without
/// `--stop` (pure).
pub(crate) fn parse_project_cmd(args: &[String]) -> Result<ProjectCmd, String> {
    let stops = args.iter().filter(|a| *a == "--stop").count();
    if stops > 1 {
        return Err("--stop given twice".into());
    }
    let rest: Vec<String> = args.iter().filter(|a| *a != "--stop").cloned().collect();
    let open = parse_project(&rest)?;
    if stops == 0 {
        return Ok(ProjectCmd::Open(open));
    }
    if !open.apps.is_empty() || !open.debug_apps.is_empty() || open.env_policy.is_some() {
        return Err(format!(
            "--stop takes --project or --profile and --env only - {PROJECT_STOP_USAGE}"
        ));
    }
    Ok(ProjectCmd::Stop(
        kludge_tab_editor::debug_set::LaunchTarget {
            profile: open.profile.is_some(),
            name: open.name(),
            env: open.env,
        },
    ))
}

const PROJECT_FLAGS: [&str; 6] = [
    "--project",
    "--profile",
    "--env",
    "--apps",
    "--debug-apps",
    "--env-policy",
];

/// A flag's value: one word, not empty, not a flag, no control
/// characters.
fn project_value(flag: &str, v: Option<&str>) -> Result<String, String> {
    let v = v.ok_or_else(|| format!("{flag} needs a value - {PROJECT_USAGE}"))?;
    if v.trim().is_empty() {
        return Err(format!("{flag}: an empty value - {PROJECT_USAGE}"));
    }
    if v.starts_with('-') {
        return Err(format!("{flag}: `{v}` is not a value - {PROJECT_USAGE}"));
    }
    if v.chars().any(char::is_control) {
        return Err(format!("{flag}: a control character in the value"));
    }
    Ok(v.to_string())
}

/// `a,b` -> `[a, b]` (no empty name).
fn project_list(flag: &str, v: &str) -> Result<Vec<String>, String> {
    let names: Vec<String> = v.split(',').map(|n| n.trim().to_string()).collect();
    if names.iter().any(String::is_empty) {
        return Err(format!("{flag}: an empty app name in `{v}`"));
    }
    Ok(names)
}

/// `kludge debug --project ...` / `--profile ...` (pure): what the editor
/// gets, without the Issei path (the caller adds it).
pub(crate) fn parse_project(
    args: &[String],
) -> Result<kludge_tab_editor::debug_launch::DebugProjectOpen, String> {
    let mut open = kludge_tab_editor::debug_launch::DebugProjectOpen::default();
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if a.starts_with("--") => (f, Some(v)),
            _ => (a, None),
        };
        let Some(&flag) = PROJECT_FLAGS.iter().find(|f| **f == flag) else {
            return Err(format!("unknown argument `{a}` - {PROJECT_USAGE}"));
        };
        if seen.contains(&flag) {
            return Err(format!("{flag} given twice"));
        }
        seen.push(flag);
        let v = match inline {
            Some(v) => project_value(flag, Some(v))?,
            None => {
                i += 1;
                project_value(flag, args.get(i).map(String::as_str))?
            }
        };
        match flag {
            "--project" => open.project = Some(v),
            "--profile" => open.profile = Some(v),
            "--env" => open.env = Some(v),
            "--apps" => open.apps = project_list(flag, &v)?,
            "--debug-apps" => open.debug_apps = project_list(flag, &v)?,
            _ => open.env_policy = Some(v),
        }
        i += 1;
    }
    match (&open.project, &open.profile) {
        (None, None) => {
            return Err(format!(
                "--project or --profile is needed - {PROJECT_USAGE}"
            ));
        }
        (Some(_), Some(_)) => {
            return Err(format!(
                "--project and --profile go alone (a profile names its projects) - {PROJECT_USAGE}"
            ));
        }
        _ => {}
    }
    if !open.apps.is_empty() && open.project.is_none() {
        return Err("--apps goes with --project (a profile names its apps)".into());
    }
    Ok(open)
}

/// What a missing or old Issei says (one line), and the attach to use
/// instead.
fn issei_missing(why: &str) -> String {
    format!(
        "{why}; kludge debug --project needs Issei 5.0.0 or newer - to attach to apps already running: kludge debug --set <name> --app <app>=<root>:<port>:<adapter>"
    )
}

/// Issei on this `PATH`, 5.0.0 or newer: its path.
fn issei_checked() -> Result<PathBuf, String> {
    use kludge_tab_editor::debug_launch::{ISSEI_MIN, find_program, parse_version};
    let path = find_program("issei", &[]).ok_or_else(|| issei_missing("issei is not on PATH"))?;
    let out = std::process::Command::new(&path)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| issei_missing(&format!("{}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&out.stdout);
    match parse_version(&text) {
        Some(v) if v >= ISSEI_MIN => Ok(path),
        Some((a, b, c)) => Err(issei_missing(&format!("issei {a}.{b}.{c} is too old"))),
        None => Err(issei_missing(&format!(
            "{} --version said `{}`",
            path.display(),
            text.trim()
        ))),
    }
}

fn run_project(args: &[String]) -> color_eyre::Result<()> {
    let mut open = match parse_project_cmd(args) {
        Ok(ProjectCmd::Open(o)) => o,
        Ok(ProjectCmd::Stop(target)) => return run_project_stop(&target),
        Err(why) => {
            eprintln!("kludge: debug: {why}");
            return crate::cli_out::exit(crate::cli_out::EXIT_USAGE);
        }
    };
    // What Issei sees is what this shell has (8.19.1): the server starts
    // it with its own environment otherwise.
    open.client_env = kludge_tab_editor::debug_launch::ClientEnv::capture();
    match issei_checked() {
        Ok(p) => open.issei = Some(p.display().to_string()),
        Err(why) => {
            eprintln!("kludge: debug: {why}");
            return crate::cli_out::exit(crate::cli_out::EXIT_FAILED);
        }
    }
    let json = serde_json::to_string(&open).map_err(|e| eyre!("debug: {e}"))?;
    let target = format!("{}{json}", kludge_tab_api::TARGET_DEBUG_PROJECT);
    crate::exit_with(crate::client::run(crate::client::ClientMode::NewWithTab(
        "editor".into(),
        vec![target],
    )))
}

/// `kludge debug --project <slug> [--env e] --stop` (8.19.1): the
/// running server stops the launch it started for the target and waits
/// for Issei's `down`. Exit 0 `debug project <slug>: stopped - every app
/// down, .env files restored`, 1 nothing running for it / no server / not
/// down in time, 3 a protocol mismatch. Never starts a server.
fn run_project_stop(target: &kludge_tab_editor::debug_set::LaunchTarget) -> color_eyre::Result<()> {
    if !crate::server::server_running() {
        eprintln!(
            "kludge: debug: nothing is running for {} (no kludge server)",
            target.label()
        );
        return crate::cli_out::exit(crate::cli_out::EXIT_FAILED);
    }
    match crate::client::debug_project_stop(target.profile, &target.name, target.env.as_deref()) {
        Ok(n) => {
            println!("{}", stopped_line(target, n));
            Ok(())
        }
        Err(e) => control_failed(&e),
    }
}

/// `--stop`'s stdout line.
fn stopped_line(target: &kludge_tab_editor::debug_set::LaunchTarget, n: u32) -> String {
    let what = if n > 1 {
        format!(" ({n} launches)")
    } else {
        String::new()
    };
    format!(
        "debug {}: stopped{what} - every app down, .env files restored",
        target.label()
    )
}

/// `--set` / `--app` / `--entry` / `--ended` / `--reason` (also
/// `--set=x`): the debug-set forms.
fn is_set_flag(a: &str) -> bool {
    [
        "--set",
        "--app",
        "--entry",
        "--ended",
        "--reason",
        "--relaunch",
        "--close",
        "--join",
    ]
    .iter()
    .any(|f| a == *f || a.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
}

/// What `kludge debug --set` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetArgs {
    pub name: String,
    pub apps: Vec<DebugAppArg>,
}

/// Where `--ended`'s reason comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReasonArg {
    /// No `--reason`.
    None,
    /// `--reason <text>`.
    Text(String),
    /// `--reason -`: stdin.
    Stdin,
}

/// The two forms of `kludge debug --set`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SetCmd {
    /// Open the set (8.0; `--entry` 8.15).
    Open(SetArgs),
    /// `--ended <app>` (8.15): tell the session that has the set open.
    Ended {
        set: String,
        app: String,
        reason: ReasonArg,
    },
    /// `--relaunch --app ...` (8.15): the session holding the set attaches
    /// to these apps' new runs.
    Relaunch(SetArgs),
    /// `--close` (8.15): end every session holding the set.
    Close { set: String },
    /// `--join` (8.15, E-1): attach this terminal to the detached session
    /// holding the set; none holds it: open it as `Open` would.
    Join(SetArgs),
}

/// The words after `kludge debug` (`--set <name> --app ...` or `--set
/// <name> --ended <app> ...`), roots resolved against `cwd` and checked by
/// `canonical`. An error is the line after `kludge: debug: ` (exit 2).
pub(crate) fn parse_set(
    args: &[String],
    cwd: &Path,
    canonical: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Result<SetCmd, String> {
    let mut name: Option<String> = None;
    let mut specs: Vec<String> = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    let mut ended: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut relaunch = false;
    let mut close = false;
    let mut join = false;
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
            "--entry" => entries
                .push(value().ok_or_else(|| format!("--entry needs <app>=<file> - {SET_USAGE}"))?),
            "--ended" => {
                let v = value().ok_or_else(|| format!("--ended needs an app - {ENDED_USAGE}"))?;
                if ended.is_some() {
                    return Err("--ended given twice".into());
                }
                ended = Some(v);
            }
            "--reason" => {
                let v =
                    value().ok_or_else(|| format!("--reason needs a text or - - {ENDED_USAGE}"))?;
                if reason.is_some() {
                    return Err("--reason given twice".into());
                }
                reason = Some(v);
            }
            "--relaunch" if inline.is_none() => relaunch = true,
            "--close" if inline.is_none() => close = true,
            "--join" if inline.is_none() => join = true,
            f if f.starts_with('-') && f != "-" => {
                return Err(format!("unknown flag `{f}` - {SET_USAGE}"));
            }
            other => return Err(format!("unexpected `{other}` - {SET_USAGE}")),
        }
    }
    let usage = if close {
        CLOSE_USAGE
    } else if join {
        JOIN_USAGE
    } else if relaunch {
        RELAUNCH_USAGE
    } else if ended.is_some() {
        ENDED_USAGE
    } else {
        SET_USAGE
    };
    let name = name.ok_or_else(|| format!("--set <name> is needed - {usage}"))?;
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(format!("--set needs a name - {usage}"));
    }
    if name.contains('/') {
        return Err(format!("set name `{name}` cannot hold `/`"));
    }
    if [close, relaunch, ended.is_some(), join]
        .iter()
        .filter(|b| **b)
        .count()
        > 1
    {
        return Err(format!(
            "--close, --relaunch, --ended and --join go alone - {}",
            if close {
                CLOSE_USAGE
            } else if join {
                JOIN_USAGE
            } else {
                RELAUNCH_USAGE
            }
        ));
    }
    if close {
        if !specs.is_empty() || !entries.is_empty() || reason.is_some() {
            return Err(format!(
                "--close takes no --app, --entry or --reason - {CLOSE_USAGE}"
            ));
        }
        return Ok(SetCmd::Close { set: name });
    }
    if relaunch && specs.is_empty() {
        return Err(format!("--relaunch needs an --app - {RELAUNCH_USAGE}"));
    }
    if let Some(app) = ended {
        if !specs.is_empty() || !entries.is_empty() {
            return Err(format!("--ended takes no --app or --entry - {ENDED_USAGE}"));
        }
        let app = app_name(&app)?;
        let reason = match reason.as_deref() {
            None => ReasonArg::None,
            Some("-") => ReasonArg::Stdin,
            Some(t) => ReasonArg::Text(t.to_string()),
        };
        return Ok(SetCmd::Ended {
            set: name,
            app,
            reason,
        });
    }
    if reason.is_some() {
        return Err(format!("--reason goes with --ended - {ENDED_USAGE}"));
    }
    let usage = if relaunch { RELAUNCH_USAGE } else { SET_USAGE };
    let mut apps: Vec<DebugAppArg> = Vec::new();
    for spec in &specs {
        let app = parse_app(spec, cwd, canonical)?;
        if apps.iter().any(|a| a.app == app.app) {
            return Err(format!("app `{}` given twice", app.app));
        }
        apps.push(app);
    }
    for spec in &entries {
        let (app, file) = spec
            .split_once('=')
            .ok_or_else(|| format!("--entry `{spec}`: expected <app>=<file>"))?;
        let app = app_name(app)?;
        let file = file.trim();
        if file.is_empty() {
            return Err(format!("--entry `{spec}`: no file"));
        }
        let Some(target) = apps.iter_mut().find(|a| a.app == app) else {
            return Err(format!(
                "--entry for `{app}`, which no --app names - {usage}"
            ));
        };
        if target.entry.is_some() {
            return Err(format!("--entry for `{app}` given twice"));
        }
        target.entry = Some(entry_path(&target.root, file));
    }
    let args = SetArgs { name, apps };
    Ok(if relaunch {
        SetCmd::Relaunch(args)
    } else if join {
        SetCmd::Join(args)
    } else {
        SetCmd::Open(args)
    })
}

/// An app name: `[A-Za-z0-9_-]+`, lowercased.
fn app_name(app: &str) -> Result<String, String> {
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
    Ok(app.to_ascii_lowercase())
}

/// `--entry`'s file: absolute as given, else under the app's root;
/// canonical when it is there (a missing file is no error: the set opens
/// without it and says so).
fn entry_path(root: &str, file: &str) -> String {
    let given = Path::new(file);
    let joined = if given.is_absolute() {
        given.to_path_buf()
    } else {
        Path::new(root).join(given)
    };
    std::fs::canonicalize(&joined)
        .unwrap_or(joined)
        .display()
        .to_string()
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
    let app = app_name(app)?;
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
        entry: None,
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
        Ok(SetCmd::Open(s)) => s,
        Ok(SetCmd::Ended { set, app, reason }) => return run_ended(&set, &app, reason),
        Ok(SetCmd::Relaunch(s)) => return run_relaunch(&s),
        Ok(SetCmd::Close { set }) => return run_close(&set),
        Ok(SetCmd::Join(s)) => {
            // A server answers: the set's detached session, else open.
            if crate::server::server_running() {
                let holders = match crate::client::debug_set_holders(&s.name) {
                    Ok(h) => h,
                    Err(e) => return control_failed(&e),
                };
                match join_choice(&holders.0, &holders.1) {
                    Joined::Attach(id) => {
                        return crate::exit_with(crate::client::run(
                            crate::client::ClientMode::Attach(id),
                        ));
                    }
                    Joined::Elsewhere(id) => {
                        eprintln!(
                            "kludge: debug: debug set `{}` is open in session {id}, which another client has (kludge --attach {id} once it leaves)",
                            s.name
                        );
                        return crate::cli_out::exit(crate::cli_out::EXIT_FAILED);
                    }
                    Joined::Open => {}
                }
            }
            s
        }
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

/// What `--join` does with the sessions holding the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Joined {
    /// The first one no client has: `--attach` it.
    Attach(u32),
    /// Only ones another client has: refused, naming the first.
    Elsewhere(u32),
    /// None: open the set as `--set` does.
    Open,
}

/// `--join`'s choice over the holders `(detached, attached)` (pure).
pub(crate) fn join_choice(detached: &[u32], attached: &[u32]) -> Joined {
    match (detached.first(), attached.first()) {
        (Some(id), _) => Joined::Attach(*id),
        (None, Some(id)) => Joined::Elsewhere(*id),
        (None, None) => Joined::Open,
    }
}

/// `--reason`'s text: given, or read from stdin (`-`; a terminal is
/// refused, never waited on), then one ASCII line cut to
/// `debug_set::REASON_MAX`. `Err` is the usage line (exit 2).
pub(crate) fn reason_text(
    reason: ReasonArg,
    stdin_tty: bool,
    read: &mut dyn std::io::Read,
) -> Result<Option<String>, String> {
    let raw = match reason {
        ReasonArg::None => return Ok(None),
        ReasonArg::Text(t) => t,
        ReasonArg::Stdin if stdin_tty => {
            return Err("--reason - reads the reason from stdin, which is a terminal".into());
        }
        ReasonArg::Stdin => {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(read, REASON_READ_MAX), &mut bytes)
                .map_err(|e| format!("--reason -: stdin: {e}"))?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
    };
    Ok(kludge_tab_editor::debug_set::clean_reason(&raw))
}

/// `kludge debug --set <s> --ended <app> [--reason ...]` (8.15): hand it
/// to the running session that has the set open. Exit 0 told, 1 no
/// server / no session has the set / no such app (one stderr line), 2
/// usage. Never starts a server or a session.
fn run_ended(set: &str, app: &str, reason: ReasonArg) -> color_eyre::Result<()> {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    let reason = match reason_text(reason, tty, &mut stdin.lock()) {
        Ok(r) => r,
        Err(why) => {
            eprintln!("kludge: debug: {why}");
            return crate::cli_out::exit(crate::cli_out::EXIT_USAGE);
        }
    };
    if !crate::server::server_running() {
        return no_server(set);
    }
    match crate::client::debug_set_ended(set, app, reason) {
        Ok(sessions) => {
            println!(
                "debug set {set}: {app} ended - told session {}",
                ids_text(&sessions)
            );
            Ok(())
        }
        Err(e) => control_failed(&e),
    }
}

/// Exit 3 (8.15, K4): a control call met a server speaking another
/// protocol - `--ended`, `--relaunch` and `--close` say it apart from "no
/// session has the set" (1).
pub(crate) const EXIT_MISMATCH: i32 = 3;

/// A control call's failure: the mismatch line and exit 3, else `kludge:
/// debug: <why>` and exit 1.
fn control_failed(e: &color_eyre::Report) -> color_eyre::Result<()> {
    match crate::client::mismatch_of(e) {
        Some(m) => {
            eprintln!("kludge: {m}");
            crate::cli_out::exit(EXIT_MISMATCH)
        }
        None => {
            eprintln!("kludge: debug: {e}");
            crate::cli_out::exit(crate::cli_out::EXIT_FAILED)
        }
    }
}

/// No server running for a control call: one line, exit 1 (nothing
/// started).
fn no_server(set: &str) -> color_eyre::Result<()> {
    eprintln!("kludge: debug: no running session has debug set `{set}` open (no kludge server)");
    crate::cli_out::exit(crate::cli_out::EXIT_FAILED)
}

/// `kludge debug --set <s> --relaunch --app ... [--entry ...]` (8.15):
/// the apps' new specs to the running session(s) holding the set. Exit 0
/// `debug set <s>: relaunched in session N`, 1 none holds it / no such app
/// / no server, 3 a protocol mismatch. Never starts a server or a session.
fn run_relaunch(set: &SetArgs) -> color_eyre::Result<()> {
    if !crate::server::server_running() {
        return no_server(&set.name);
    }
    let open = DebugSetOpen {
        name: set.name.clone(),
        apps: set.apps.clone(),
    };
    let json = serde_json::to_string(&open).map_err(|e| eyre!("debug: {e}"))?;
    match crate::client::debug_set_relaunch(&set.name, json) {
        Ok(sessions) => {
            println!(
                "debug set {}: relaunched in session {}",
                set.name,
                ids_text(&sessions)
            );
            Ok(())
        }
        Err(e) => control_failed(&e),
    }
}

/// `kludge debug --set <s> --close` (8.15): end every session holding the
/// set, its debuggers disconnected first. Exit 0 `debug set <s>: ended
/// session N[, M]`, 1 none holds it / no server, 3 a protocol mismatch.
fn run_close(set: &str) -> color_eyre::Result<()> {
    if !crate::server::server_running() {
        return no_server(set);
    }
    match crate::client::debug_set_close(set) {
        Ok(sessions) => {
            println!("debug set {set}: ended session {}", ids_text(&sessions));
            Ok(())
        }
        Err(e) => control_failed(&e),
    }
}

fn ids_text(ids: &[u32]) -> String {
    ids.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ")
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
    #[test]
    fn project_forms_parse_and_refuse() {
        let a = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        let open = super::parse_project(&a(&[
            "--project",
            "acme",
            "--env=dit",
            "--apps",
            "api,web",
            "--debug-apps",
            "api",
        ]))
        .unwrap();
        assert_eq!(open.project.as_deref(), Some("acme"));
        assert_eq!(open.env.as_deref(), Some("dit"));
        assert_eq!(open.apps, ["api", "web"]);
        assert_eq!(open.debug_apps, ["api"]);
        assert!(open.issei.is_none());
        let open =
            super::parse_project(&a(&["--profile", "both", "--env-policy", "issei-wins"])).unwrap();
        assert_eq!(open.profile.as_deref(), Some("both"));
        assert_eq!(open.env_policy.as_deref(), Some("issei-wins"));
        for (bad, why) in [
            (vec!["--env", "dit"], "--project or --profile is needed"),
            (vec!["--project", "a", "--profile", "b"], "go alone"),
            (
                vec!["--profile", "b", "--apps", "x"],
                "--apps goes with --project",
            ),
            (vec!["--project"], "needs a value"),
            (vec!["--project", "--env"], "is not a value"),
            (vec!["--project="], "an empty value"),
            (vec!["--project", "a", "--project", "b"], "given twice"),
            (
                vec!["--project", "a", "--apps", "x,,y"],
                "an empty app name",
            ),
            (vec!["--project", "a", "extra"], "unknown argument"),
            (vec!["--project", "a\u{7}"], "control character"),
        ] {
            let err = super::parse_project(&a(&bad)).unwrap_err();
            assert!(err.contains(why), "{bad:?}: {err}");
        }
        assert!(super::is_project_flag("--project=x"));
        assert!(super::is_project_flag("--profile"));
        assert!(!super::is_project_flag("--set"));
    }

    /// 8.19.1: `--stop` (anywhere on the line) names the target - a
    /// profile apart from a project of the same name, the env when given;
    /// the launch flags and a second `--stop` are usage errors.
    #[test]
    fn stop_parses_its_target_and_refuses_launch_flags() {
        use kludge_tab_editor::debug_set::LaunchTarget;
        let stop = |v: &[&str]| super::parse_project_cmd(&s(v));
        assert_eq!(
            stop(&["--stop", "--project", "acme"]),
            Ok(ProjectCmd::Stop(LaunchTarget {
                profile: false,
                name: "acme".into(),
                env: None,
            }))
        );
        assert_eq!(
            stop(&["--profile", "acme", "--env=dit", "--stop"]),
            Ok(ProjectCmd::Stop(LaunchTarget {
                profile: true,
                name: "acme".into(),
                env: Some("dit".into()),
            }))
        );
        assert!(matches!(
            stop(&["--project", "acme"]),
            Ok(ProjectCmd::Open(o)) if o.client_env.is_empty()
        ));
        for (bad, why) in [
            (
                vec!["--project", "a", "--apps", "x", "--stop"],
                "--stop takes",
            ),
            (
                vec!["--project", "a", "--debug-apps", "x", "--stop"],
                "--stop takes",
            ),
            (
                vec!["--project", "a", "--env-policy", "p", "--stop"],
                "--stop takes",
            ),
            (
                vec!["--project", "a", "--stop", "--stop"],
                "--stop given twice",
            ),
            (vec!["--stop"], "--project or --profile is needed"),
            (vec!["--project", "a", "--stop=1"], "unknown argument"),
        ] {
            let err = stop(&bad).unwrap_err();
            assert!(err.contains(why), "{bad:?}: {err}");
        }
        assert!(super::is_project_flag("--stop"));
        let t = LaunchTarget {
            profile: false,
            name: "acme".into(),
            env: None,
        };
        assert_eq!(
            super::stopped_line(&t, 1),
            "debug project acme: stopped - every app down, .env files restored"
        );
    }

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
        match parse_set(&s(v), Path::new("/home/u/w"), &any_dir)? {
            SetCmd::Open(set) => Ok(set),
            other => panic!("not an open: {other:?}"),
        }
    }

    /// `--entry` (8.15) rides with its app: absolute as given, relative
    /// under the app's root; an 8.14 argv parses as before and its target
    /// carries no `entry` key.
    #[test]
    fn entry_files_ride_with_their_app() {
        let old = parse(&["--set", "demo", "--app", "api=/r/api:5678:debugpy"]).unwrap();
        assert_eq!(old.apps[0].entry, None);
        assert!(!set_target(&old).contains("entry"), "{}", set_target(&old));
        let set = parse(&[
            "--set",
            "demo",
            "--app",
            "api=/r/api:5678:debugpy",
            "--app",
            "web=/r/web:9229:node",
            "--entry",
            "API=src/main.py",
            "--entry=web=/abs/web/index.js",
        ])
        .unwrap();
        assert_eq!(set.apps[0].entry.as_deref(), Some("/c/r/api/src/main.py"));
        assert_eq!(set.apps[1].entry.as_deref(), Some("/abs/web/index.js"));
        let t = set_target(&set);
        assert!(t.contains("\"entry\":\"/c/r/api/src/main.py\""), "{t}");
        // The order of --entry and --app does not matter.
        let late = parse(&[
            "--set",
            "demo",
            "--entry",
            "api=a.py",
            "--app",
            "api=/r/api:1:debugpy",
        ])
        .unwrap();
        assert_eq!(late.apps[0].entry.as_deref(), Some("/c/r/api/a.py"));
    }

    /// A bad `--entry` is one line, exit 2: an app no `--app` names (also
    /// with no `--app` at all), twice, no file, no `=`.
    #[test]
    fn entry_usage_errors() {
        let e = |v: &[&str]| parse(v).unwrap_err();
        let app = ["--set", "x", "--app", "a=/r:1:node"];
        let with = |more: &[&'static str]| {
            let mut v = app.to_vec();
            v.extend_from_slice(more);
            e(&v)
        };
        assert_eq!(
            with(&["--entry", "b=f.py"]),
            format!("--entry for `b`, which no --app names - {SET_USAGE}")
        );
        assert_eq!(
            e(&["--set", "x", "--entry", "a=f.py"]),
            format!("--entry for `a`, which no --app names - {SET_USAGE}")
        );
        assert_eq!(
            with(&["--entry", "a=f.py", "--entry", "a=g.py"]),
            "--entry for `a` given twice"
        );
        assert_eq!(with(&["--entry", "a="]), "--entry `a=`: no file");
        assert_eq!(
            with(&["--entry", "f.py"]),
            "--entry `f.py`: expected <app>=<file>"
        );
        assert_eq!(
            with(&["--entry"]),
            format!("--entry needs <app>=<file> - {SET_USAGE}")
        );
        for line in [with(&["--entry", "b=f.py"]), with(&["--entry", "a="])] {
            assert!(!line.contains('\n'), "{line}");
        }
    }

    /// `--relaunch --app ... [--entry ...]` and `--close` (8.15): parsed;
    /// every mix that makes no sense is one usage line.
    #[test]
    fn relaunch_and_close_parse() {
        let p = |v: &[&str]| parse_set(&s(v), Path::new("/home/u/w"), &any_dir);
        let SetCmd::Relaunch(set) = p(&[
            "--set",
            "demo",
            "--relaunch",
            "--app",
            "api=svc:5701:debugpy",
            "--entry",
            "api=/x/app.py",
        ])
        .unwrap() else {
            panic!("not a relaunch")
        };
        assert_eq!(set.name, "demo");
        assert_eq!(set.apps[0].port, 5701);
        assert_eq!(set.apps[0].root, "/c/home/u/w/svc");
        assert_eq!(set.apps[0].entry.as_deref(), Some("/x/app.py"));
        assert_eq!(
            p(&["--close", "--set", "demo"]).unwrap(),
            SetCmd::Close { set: "demo".into() }
        );
        let e = |v: &[&str]| p(v).unwrap_err();
        assert_eq!(
            e(&["--set", "demo", "--relaunch"]),
            format!("--relaunch needs an --app - {RELAUNCH_USAGE}")
        );
        assert_eq!(
            e(&["--relaunch", "--app", "api=svc:1:node"]),
            format!("--set <name> is needed - {RELAUNCH_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--close", "--app", "api=svc:1:node"]),
            format!("--close takes no --app, --entry or --reason - {CLOSE_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--close", "--relaunch", "--app", "a=s:1:node"]),
            format!("--close, --relaunch, --ended and --join go alone - {CLOSE_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--relaunch", "--ended", "a"]),
            format!("--close, --relaunch, --ended and --join go alone - {RELAUNCH_USAGE}")
        );
        assert_eq!(
            e(&[
                "--set",
                "d",
                "--relaunch",
                "--app",
                "a=s:1:node",
                "--entry",
                "b=x.py"
            ]),
            format!("--entry for `b`, which no --app names - {RELAUNCH_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--close=yes"]),
            format!("unknown flag `--close` - {SET_USAGE}")
        );
        assert!(is_set_flag("--relaunch") && is_set_flag("--close"));
    }

    /// E-1 (8.15): `--join` parses with or without apps, goes alone, and
    /// picks a detached holder, refuses an attached one, else opens.
    #[test]
    fn join_parses_and_chooses() {
        let p = |v: &[&str]| parse_set(&s(v), Path::new("/home/u/w"), &any_dir);
        let SetCmd::Join(set) = p(&["--set", "demo", "--join"]).unwrap() else {
            panic!("not a join")
        };
        assert_eq!((set.name.as_str(), set.apps.len()), ("demo", 0));
        let SetCmd::Join(set) = p(&[
            "--join",
            "--set",
            "demo",
            "--app",
            "api=svc:5701:debugpy",
            "--entry",
            "api=/x/app.py",
        ])
        .unwrap() else {
            panic!("not a join")
        };
        assert_eq!(set.apps[0].entry.as_deref(), Some("/x/app.py"));
        assert_eq!(
            p(&["--set", "d", "--join", "--close"]).unwrap_err(),
            format!("--close, --relaunch, --ended and --join go alone - {CLOSE_USAGE}")
        );
        assert_eq!(
            p(&["--set", "d", "--join", "--ended", "a"]).unwrap_err(),
            format!("--close, --relaunch, --ended and --join go alone - {JOIN_USAGE}")
        );
        assert!(is_set_flag("--join"));
        assert_eq!(join_choice(&[5, 9], &[3]), Joined::Attach(5));
        assert_eq!(join_choice(&[], &[3, 4]), Joined::Elsewhere(3));
        assert_eq!(join_choice(&[], &[]), Joined::Open);
    }

    /// K4: a server's mismatch refusal is one plain line naming both
    /// versions; an older wording says what it can; anything else is not
    /// a mismatch.
    #[test]
    fn a_protocol_mismatch_is_one_plain_line() {
        use crate::client::mismatch_line;
        let now = "protocol mismatch: server speaks v26 (kludge 8.14.0), client speaks v27 \
                   (kludge 8.15.0). Run `kludge server restart`.";
        assert_eq!(
            mismatch_line(now, "8.15.0").as_deref(),
            Some("the running server is 8.14.0 and this is 8.15.0; run: kludge server restart")
        );
        let old = "protocol mismatch: server speaks v12, client speaks v27 (kludge 8.15.0).";
        assert_eq!(
            mismatch_line(old, "8.15.0").unwrap(),
            format!(
                "the running server speaks protocol v12 and this is 8.15.0 (v{}); run: kludge \
                 server restart",
                kludge_ipc::PROTOCOL_VERSION
            )
        );
        assert_eq!(
            mismatch_line("protocol mismatch", "8.15.0").as_deref(),
            Some(
                "the running server does not speak this kludge's protocol (this is 8.15.0); \
                 run: kludge server restart"
            )
        );
        assert_eq!(mismatch_line("no session 4", "8.15.0"), None);
        // Interactive: `main` finds it in the chain (exit 1); control
        // calls: `control_failed` (exit 3). Both by `mismatch_of`.
        let line = mismatch_line(now, "8.15.0").unwrap();
        let report = color_eyre::eyre::Report::new(crate::client::Mismatch(line.clone()))
            .wrap_err("attaching");
        assert_eq!(
            crate::client::mismatch_of(&report).map(|m| m.0.clone()),
            Some(line)
        );
        assert!(crate::client::mismatch_of(&eyre!("refused")).is_none());
        assert_eq!(EXIT_MISMATCH, 3);
    }

    /// `--ended <app>` with or without a reason; `-` is stdin.
    #[test]
    fn ended_parses_with_its_reason() {
        let p = |v: &[&str]| parse_set(&s(v), Path::new("/"), &no_dir);
        assert_eq!(
            p(&["--set", "demo", "--ended", "API"]).unwrap(),
            SetCmd::Ended {
                set: "demo".into(),
                app: "api".into(),
                reason: ReasonArg::None,
            }
        );
        assert_eq!(
            p(&["--set=demo", "--ended=api", "--reason", "-"]).unwrap(),
            SetCmd::Ended {
                set: "demo".into(),
                app: "api".into(),
                reason: ReasonArg::Stdin,
            }
        );
        assert_eq!(
            p(&["--ended", "api", "--reason", "exited 1", "--set", "demo"]).unwrap(),
            SetCmd::Ended {
                set: "demo".into(),
                app: "api".into(),
                reason: ReasonArg::Text("exited 1".into()),
            }
        );
        let e = |v: &[&str]| p(v).unwrap_err();
        assert_eq!(
            e(&["--ended", "api"]),
            format!("--set <name> is needed - {ENDED_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--ended"]),
            format!("--ended needs an app - {ENDED_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--ended", "a", "--ended", "b"]),
            "--ended given twice"
        );
        assert_eq!(
            e(&["--set", "d", "--ended", "a.b"]),
            "app name `a.b`: letters, digits, `_` and `-` only"
        );
        assert_eq!(
            e(&["--set", "d", "--ended", "a", "--app", "a=/r:1:node"]),
            format!("--ended takes no --app or --entry - {ENDED_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--reason", "x"]),
            format!("--reason goes with --ended - {ENDED_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--ended", "a", "--reason"]),
            format!("--reason needs a text or - - {ENDED_USAGE}")
        );
        assert_eq!(
            e(&["--set", "d", "--ended", "a", "-"]),
            format!("unexpected `-` - {SET_USAGE}")
        );
    }

    /// `--reason -` reads stdin (never a terminal), one ASCII line, cut.
    #[test]
    fn the_reason_comes_from_stdin_or_argv() {
        let mut none: &[u8] = b"";
        assert_eq!(reason_text(ReasonArg::None, true, &mut none), Ok(None));
        let mut piped: &[u8] = b"api: exited 1\nTraceback ...\n";
        assert_eq!(
            reason_text(ReasonArg::Stdin, false, &mut piped),
            Ok(Some("api: exited 1 Traceback ...".into()))
        );
        let mut never: &[u8] = b"not read";
        assert_eq!(
            reason_text(ReasonArg::Stdin, true, &mut never),
            Err("--reason - reads the reason from stdin, which is a terminal".into())
        );
        let mut empty: &[u8] = b" \n";
        assert_eq!(reason_text(ReasonArg::Stdin, false, &mut empty), Ok(None));
        let big = "y".repeat(200_000);
        let mut long: &[u8] = big.as_bytes();
        let got = reason_text(ReasonArg::Stdin, false, &mut long)
            .unwrap()
            .unwrap();
        assert_eq!(got.len(), kludge_tab_editor::debug_set::REASON_MAX);
        assert_eq!(
            reason_text(ReasonArg::Text("port\u{2192}5678".into()), false, &mut none),
            Ok(Some("port->5678".into()))
        );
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
        assert!(is_set_flag("--ended") && is_set_flag("--entry=a=b") && is_set_flag("--reason"));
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
