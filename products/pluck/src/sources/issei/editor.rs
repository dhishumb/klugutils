//! The editor route of Debug (3.47.0): "kludge is my prime case but
//! vscode should also be supported". debugpy takes ONE debug client, so
//! when the owner attaches from VS Code (or any editor that is not
//! Kludge), a Kludge attached first makes VS Code's attach fail
//! ("already being debugged"). Pluck then opens no Kludge: it says where
//! each debugger listens and how to attach to it.
//!
//! The route is decided once per debug start, before the launch, from
//! Issei's own Settings (`issei settings get <key> --json`, the keys of
//! Issei's Settings tab, `key_of`):
//!
//! ```text
//! editor-command            empty, unreadable, or kludge / kl (any path)
//!                           -> the Kludge route, as before
//!                           anything else -> the editor route
//! editor-args               {root} / {files}; --wait / -w dropped for a GUI
//! open-editor-on-debug      open a GUI editor at each project's root once
//! editor-is-a-terminal-app  3.48.0: opened in Ply session issei (3.50.0:
//!                           a tab of its own, `editor - <name>`)
//!                           (before: never started by Pluck); Issei 6.0.0
//!                           decides it from the command until it is set
//!                           (`auto` in its JSON), an older Issei's stored
//!                           `false` is not trusted (`terminal_by_name`)
//! ```
//!
//! Config `debug_editor` (`kludge`, the default; `auto`; `editor`)
//! overrides the rule. On the editor route, once the debugged apps are
//! settled, Pluck asks `issei debug attach-config <slug> --json` (Issei
//! 4.2.0) once per project for the ready-to-paste VS Code attach
//! configurations and the name of the project's own matching attach
//! config; an older Issei (no such verb) leaves the ports from the
//! `debug_ready` events. The editor is opened the way Issei's TUI opens
//! it (`Config::editor_open_argv`): detached, in the project's root,
//! through `apps::spawn_window_in`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use super::debug::Ready;
use crate::sources::cli::Runner;

/// Config `debug_editor`'s values: `auto` (Issei's editor decides),
/// `kludge` (always Kludge, no Issei call), `editor` (never Kludge).
pub const CONFIG_VALUES: [&str; 3] = ["auto", "kludge", "editor"];

/// Issei's settings, as `issei settings get` names them (Issei's
/// `tui/views/settings.rs`, `key_of` of each label).
pub const KEY_COMMAND: &str = "editor-command";
pub const KEY_ARGS: &str = "editor-args";
pub const KEY_OPEN: &str = "open-editor-on-debug";
pub const KEY_TERMINAL: &str = "editor-is-a-terminal-app";

/// Issei 6.0.0 decides `editor-is-a-terminal-app` itself (its
/// `config::terminal_by_name`, the one rule) and says so with `auto` in
/// the setting's JSON; Pluck takes its value as it is. This copy of the
/// rule is only for an older Issei, whose stored value was written from
/// the editor it first started with and never chosen: there a stored
/// `true` wins and anything else is decided here (3.48.0, F-1).
const GUI_EDITORS: &[&str] = &[
    "code",
    "code-insiders",
    "codium",
    "vscodium",
    "cursor",
    "windsurf",
    "zed",
    "zeditor",
    "subl",
    "sublime_text",
    "mate",
    "bbedit",
    "gvim",
    "mvim",
    "gedit",
    "kate",
    "xed",
    "idea",
    "pycharm",
    "charm",
    "webstorm",
    "goland",
    "clion",
    "rider",
    "rustrover",
    "phpstorm",
    "rubymine",
    "datagrip",
    "fleet",
    "studio",
    "open",
];

/// Whether `command` (with the *editor args*) draws in a terminal, by
/// Issei 6.0.0's rule (the fallback for an older Issei): a known GUI
/// editor is not, `emacs` / `emacsclient` only with `-c` (a frame), and
/// anything else is: a terminal editor opened detached is useless, a GUI
/// launcher in a pane opens its window and returns, and its pane (run
/// without `--keep`) leaves the tab.
pub fn terminal_by_name(command: &str, args: &[String]) -> bool {
    let words = split(command);
    let Some(first) = words.first() else {
        return true;
    };
    let base = first.rsplit('/').next().unwrap_or(first);
    let base = base
        .strip_suffix(".sh")
        .or_else(|| base.strip_suffix(".app"))
        .unwrap_or(base)
        .to_ascii_lowercase();
    let mut flags = words[1..].iter().chain(args.iter()).map(String::as_str);
    match base.as_str() {
        "emacs" | "emacsclient" => {
            !flags.any(|a| matches!(a, "-c" | "--create-frame" | "--display" | "-d"))
        }
        b => !GUI_EDITORS.contains(&b),
    }
}

/// `editor-is-a-terminal-app`'s JSON: its value and, from Issei 6.0.0,
/// `auto` (decided from the command, not set); `None` from an older one.
pub fn terminal_setting(json: &str) -> Result<(bool, Option<bool>), String> {
    #[derive(Deserialize)]
    struct One {
        #[serde(default)]
        value: String,
        #[serde(default)]
        auto: Option<bool>,
    }
    let o: One = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    Ok((bool_of(&o.value), o.auto))
}

/// Where the row's details are: the end of every editor-route footer.
pub const DETAILS: &str = "(details: Ctrl+o on its Run row)";

/// `settings get <key> --json`.
pub fn settings_args(key: &str) -> Vec<String> {
    ["settings", "get", key, "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// What an Issei before 4.2.0 is said to answer `debug attach-config`
/// (clap's unknown verb).
pub const NO_ATTACH_VERB: &str = "this Issei has no such verb (Issei 4.2.0 has it)";

/// `debug attach-config <slug> --json`.
pub fn attach_args(slug: &str) -> Vec<String> {
    ["debug", "attach-config", slug, "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// One setting's value from `settings get <key> --json`
/// (`{"key","label","kind","secret","value"}`); a secret is never taken.
pub fn setting_value(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct One {
        #[serde(default)]
        secret: bool,
        #[serde(default)]
        value: String,
    }
    let o: One = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    if o.secret {
        return Err("a secret setting".into());
    }
    Ok(o.value)
}

fn bool_of(v: &str) -> bool {
    matches!(v.trim(), "true" | "yes" | "1" | "on")
}

/// A command's program as Issei runs it: its first word's last path
/// part (`/usr/local/bin/code` is `code`).
pub fn program(command: &str) -> String {
    let first = split(command).into_iter().next().unwrap_or_default();
    first.rsplit('/').next().unwrap_or("").to_string()
}

/// The command is Kludge (`kludge` or `kl`, at any path).
pub fn is_kludge(command: &str) -> bool {
    matches!(program(command).as_str(), "kludge" | "kl")
}

/// Split a command line as Issei's `shell_split` does (whitespace
/// separates, `'...'` is literal, `"..."` takes `\"` and `\\`, a
/// backslash escapes outside quotes; no expansion): `editor-args` comes
/// back from `settings get` as Issei's `shell_join`.
pub fn split(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_tok = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_tok = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                in_tok = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                if n != '"' && n != '\\' {
                                    cur.push('\\');
                                }
                                cur.push(n);
                            }
                        }
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                in_tok = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if in_tok {
                    out.push(std::mem::take(&mut cur));
                    in_tok = false;
                }
            }
            c => {
                in_tok = true;
                cur.push(c);
            }
        }
    }
    if in_tok {
        out.push(cur);
    }
    out
}

/// Issei's editor, as its Settings have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    /// `editor-command`, trimmed (empty: none; only with `debug_editor`
    /// set to `editor`).
    pub command: String,
    /// `editor-args`, split.
    pub args: Vec<String>,
    /// `open-editor-on-debug`.
    pub open: bool,
    /// `editor-is-a-terminal-app`.
    pub terminal: bool,
}

impl Editor {
    /// The editor's name for the owner: `VS Code` for `code`, the
    /// program otherwise; `your editor` with none.
    pub fn name(&self) -> String {
        match program(&self.command).as_str() {
            "" => "your editor".into(),
            "code" | "code-insiders" => "VS Code".into(),
            "codium" => "VSCodium".into(),
            "cursor" => "Cursor".into(),
            "windsurf" => "Windsurf".into(),
            "zed" => "Zed".into(),
            p => p.into(),
        }
    }

    /// Pluck starts it: open on debug is on, it is a GUI app, and it is
    /// an editor (not Kludge, not none).
    pub fn opens(&self) -> bool {
        self.open && !self.terminal && !self.command.is_empty() && !is_kludge(&self.command)
    }

    /// It goes in Ply where Kludge would (3.50.0: a tab of its own)
    /// (3.48.0, the user's rule: "Kludge or any terminal editor: the Ply
    /// terminal"): a terminal app (Issei's `editor-is-a-terminal-app`,
    /// else [`terminal_by_name`]) that is an editor and not Kludge. Not
    /// gated on `open-editor-on-debug`: the tab holds the editor.
    pub fn in_pane(&self) -> bool {
        self.terminal && !self.command.is_empty() && !is_kludge(&self.command)
    }
}

/// A terminal editor's pane (3.48.0, `Editor::in_pane`; 3.50.0 in a tab
/// of its own; 3.52.0 left of Issei in the debug tab).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InPane {
    /// Opened left of Issei, with this argv.
    Opened(Vec<String>),
    /// Opened in a tab of its own, with this argv: Ply refused the split
    /// beside Issei, and why (3.52.0).
    OpenedTab(Vec<String>, String),
    /// Its pane from the target's last run kept (Issei split in beside
    /// it).
    Kept,
    /// Ply did not open it: why.
    Failed(String),
}

impl Editor {
    /// The argv that opens it at `root`, Issei's rule
    /// (`Config::editor_open_argv`): the editor args with `{root}` the
    /// folder, `{files}` / `{file}` the folder too unless `{root}` is
    /// already there (no args: `{files}`), and a GUI editor's `--wait` /
    /// `-w` left out (it runs detached, nobody waits for it).
    pub fn open_argv(&self, root: &Path) -> Vec<String> {
        let args = if self.args.is_empty() {
            vec!["{files}".to_string()]
        } else {
            self.args.clone()
        };
        let names_root = args.iter().any(|a| a.contains("{root}"));
        let folder = root.display().to_string();
        let mut argv = vec![self.command.clone()];
        for a in args {
            match a.as_str() {
                "--wait" | "-w" if !self.terminal => {}
                "{files}" | "{file}" => {
                    if !names_root {
                        argv.push(folder.clone());
                    }
                }
                _ => argv.push(a.replace("{root}", &folder)),
            }
        }
        argv
    }
}

/// What the route was decided on: the Kludge route (and why, for the
/// log), or the editor route with Issei's editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decided {
    Kludge(String),
    Editor(Editor),
}

/// The route for one debug start: config `debug_editor` (`over`), then
/// Issei's `editor-command` through `get` (one `settings get` call;
/// Err: the call failed, as on an Issei without the verb or the key).
/// No editor, a failed call, or Kludge as the editor is the Kludge route,
/// exactly as before; anything else is the editor route, its args, open
/// and terminal settings read then (a failed read of one: no args, not
/// opened, [`terminal_by_name`]). The terminal flag is Issei's when it
/// says `auto` (6.0.0: an explicit true / false or its own decision);
/// from an older Issei a stored `true` wins, else [`terminal_by_name`].
pub fn decide(over: &str, get: &dyn Fn(&str) -> Result<String, String>) -> Decided {
    if over == "kludge" {
        return Decided::Kludge("Pluck's debug_editor is kludge".into());
    }
    let forced = over == "editor";
    let command = match get(KEY_COMMAND).and_then(|t| setting_value(&t)) {
        Ok(c) => c.trim().to_string(),
        Err(e) if !forced => {
            let line = e.lines().next().unwrap_or("").to_string();
            return Decided::Kludge(format!("Issei's editor-command could not be read: {line}"));
        }
        Err(_) => String::new(),
    };
    if !forced {
        if command.is_empty() {
            return Decided::Kludge("no editor-command set in Issei".into());
        }
        if is_kludge(&command) {
            return Decided::Kludge(format!("Issei's editor is {command}"));
        }
    }
    if command.is_empty() {
        return Decided::Editor(Editor {
            command,
            args: Vec::new(),
            open: false,
            terminal: false,
        });
    }
    let read = |k: &str| get(k).and_then(|t| setting_value(&t)).ok();
    let args = read(KEY_ARGS).map(|a| split(&a)).unwrap_or_default();
    let open = read(KEY_OPEN).is_some_and(|v| bool_of(&v));
    let by_name = || terminal_by_name(&command, &args);
    let terminal = match get(KEY_TERMINAL).and_then(|t| terminal_setting(&t)) {
        // Issei 6.0.0: its answer, set by the owner or decided by name.
        Ok((v, Some(_))) => v,
        // An older Issei: a stored `false` was never chosen.
        Ok((v, None)) => v || by_name(),
        Err(_) => by_name(),
    };
    Decided::Editor(Editor {
        command,
        args,
        open,
        terminal,
    })
}

/// One app of `debug attach-config --json`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AttachApp {
    pub app: String,
    #[serde(default)]
    pub adapter: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default = "yes")]
    pub listening: bool,
    /// The launch.json entry to paste (None: none for this app).
    #[serde(default)]
    pub config: Option<serde_json::Value>,
    /// The project's own attach config that already matches, by name.
    #[serde(default)]
    pub vscode: Option<String>,
}

fn yes() -> bool {
    true
}

/// `debug attach-config --json`: one entry per app.
pub fn attach_configs(json: &str) -> Result<Vec<AttachApp>, String> {
    serde_json::from_str(json.trim()).map_err(|e| e.to_string())
}

/// What the editor route needs beside Issei's editor: Issei, to ask
/// `debug attach-config`; each app's project; the projects' roots; and
/// how a command is started detached.
#[derive(Clone)]
pub struct EditorJob {
    pub editor: Editor,
    pub issei: Arc<dyn Runner>,
    /// The project of a bare app id (a project, or a profile in one
    /// project); a profile across projects names apps `slug/app`.
    pub single: Option<String>,
    /// Each project's root, by slug (where the editor opens).
    pub roots: BTreeMap<String, PathBuf>,
    /// The env the launch runs in (3.56.0: Issei names its launch.json
    /// entries by it, `issei: <app> python + rust (<env>)`).
    pub env: String,
    /// Start `argv` detached in a folder (`spawn`, or a test's).
    pub open: Opener,
}

/// Starts an editor's argv detached in a folder.
pub type Opener = Arc<dyn Fn(&[String], &Path) -> Result<(), String> + Send + Sync>;

impl std::fmt::Debug for EditorJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorJob")
            .field("editor", &self.editor)
            .field("single", &self.single)
            .field("roots", &self.roots)
            .finish_non_exhaustive()
    }
}

impl EditorJob {
    /// The project an app id is in.
    pub fn slug_of(&self, app: &str) -> Option<String> {
        match (&self.single, app.split_once('/')) {
            (Some(s), _) => Some(s.clone()),
            (None, Some((slug, _))) => Some(slug.to_string()),
            (None, None) => None,
        }
    }
}

/// The editor started detached at `root` through the panel's own way of
/// starting an app (`apps::spawn_window_in`), found on `path` (the PATH
/// a launch gets: launchd gives the daemon only the system's). A test
/// build starts nothing outside the temp directory: the real VS Code is
/// never opened by a test.
pub fn spawn(argv: &[String], root: &Path, path: &str) -> Result<(), String> {
    #[cfg(test)]
    if !argv
        .first()
        .is_some_and(|p| Path::new(p).starts_with(std::env::temp_dir()))
    {
        return Err("a test starts only an editor under the temp dir".into());
    }
    crate::sources::apps::spawn_window_in(argv, Some(root), Some(path))
}

/// What the editor route tells the owner once the apps settled: the
/// footer (after the tab's title), the row's tag and detail, and the
/// configurations Ctrl+c copies in the detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attach {
    pub said: String,
    pub tag: String,
    pub detail: String,
    pub paste: Option<String>,
}

/// One project's answer to `debug attach-config`: its apps, or the
/// line Issei said (an Issei before 4.2.0, no debug run up).
pub type Asked = Result<Vec<AttachApp>, String>;

/// A configuration as launch.json has it: pretty, `name`, `type` and
/// `request` first (serde_json keeps an object's keys sorted), the rest
/// after.
pub fn pretty(c: &serde_json::Value) -> String {
    let Some(o) = c.as_object() else {
        return serde_json::to_string_pretty(c).unwrap_or_default();
    };
    let first = ["name", "type", "request"];
    let keys = first
        .iter()
        .copied()
        .filter(|k| o.contains_key(*k))
        .chain(o.keys().map(String::as_str).filter(|k| !first.contains(k)));
    let parts: Vec<String> = keys
        .map(|k| {
            let v = serde_json::to_string_pretty(&o[k])
                .unwrap_or_default()
                .replace('\n', "\n  ");
            format!("  {}: {v}", serde_json::Value::from(k))
        })
        .collect();
    format!("{{\n{}\n}}", parts.join(",\n"))
}

/// `api` of `shop/api`, as Issei's attach-config names an app.
fn bare(app: &str) -> &str {
    app.rsplit_once('/').map_or(app, |(_, a)| a)
}

/// 3.56.0: a native app's detail line (Issei 7.4.0's `debug_ready.native`):
/// the compound Issei wrote to the project's launch.json, which attaches
/// debugpy and lldb together, `issei: <app> python + rust (<env>)`; empty
/// for a plain app. Pluck names it, never picks or writes a config.
pub fn native_line(r: &Ready, env: &str, editor: &str) -> String {
    if r.native.is_none() {
        return String::new();
    }
    let env = if env.is_empty() { "local" } else { env };
    format!(
        "  Python and Rust together: run \"issei: {} python + rust ({env})\" in {editor}\n",
        bare(&r.app)
    )
}

/// The owner's words (module docs): for the `ready` apps, with what
/// `debug attach-config` said by project (`asked`; an app's project from
/// `slug_of`), the debugged apps not ready (`missing`, with why), and
/// the editors opened (`opened`: what each start said), and a terminal
/// editor's pane in the tab (`pane`, 3.48.0).
pub fn tell(
    job: &EditorJob,
    ready: &[Ready],
    asked: &BTreeMap<String, Asked>,
    missing: &[(String, String)],
    opened: &[(PathBuf, Result<Vec<String>, String>)],
    pane: Option<&InPane>,
) -> Attach {
    let ed = &job.editor;
    let name = ed.name();
    let n = ready.len();
    let miss = if missing.is_empty() {
        String::new()
    } else {
        let apps: Vec<&str> = missing.iter().map(|(a, _)| a.as_str()).collect();
        format!(", not ready: {}", apps.join(", "))
    };
    let ports: Vec<String> = ready
        .iter()
        .map(|r| format!("{} 127.0.0.1:{}", r.app, r.port))
        .collect();
    let terminal = ed.terminal && !ed.command.is_empty();
    let prog = program(&ed.command);
    let said = if terminal {
        match pane {
            Some(InPane::Opened(_)) => format!(
                "{prog} opened left of Issei; attach from it: debuggers listening on {}{miss} {DETAILS}",
                ports.join(", ")
            ),
            Some(InPane::OpenedTab(_, why)) => format!(
                "{prog} opened in a tab of its own, {why}; attach from it: debuggers listening on {}{miss} {DETAILS}",
                ports.join(", ")
            ),
            Some(InPane::Kept) => format!(
                "{prog} kept left of Issei; attach from it: debuggers listening on {}{miss} {DETAILS}",
                ports.join(", ")
            ),
            _ => format!(
                "open {prog} yourself; debuggers listening on {}{miss} {DETAILS}",
                ports.join(", ")
            ),
        }
    } else {
        format!(
            "{n} debugger{} listening{miss}; attach from {name} {DETAILS}",
            if n == 1 { "" } else { "s" }
        )
    };
    let tag = if missing.is_empty() {
        "running, attach from your editor".to_string()
    } else {
        let apps: Vec<&str> = missing.iter().map(|(a, _)| a.as_str()).collect();
        format!(
            "running, attach from your editor (not ready: {})",
            apps.join(", ")
        )
    };
    let mut d = format!(
        "Attach from {name}: Pluck does not open Kludge (a debugger takes one client, and \
         {name} is Issei's editor).\n"
    );
    let mut paste = Vec::new();
    let mut unasked: Vec<(String, String)> = Vec::new();
    for r in ready {
        d.push_str(&format!(
            "\n{}: {} on 127.0.0.1:{}",
            r.app, r.adapter, r.port
        ));
        let slug = job.slug_of(&r.app);
        let got = slug.as_ref().and_then(|s| asked.get(s));
        let one = match got {
            Some(Ok(list)) => list
                .iter()
                .find(|a| a.app == r.app || a.app == bare(&r.app)),
            _ => None,
        };
        match (one, got) {
            (Some(a), _) => {
                if !a.listening {
                    d.push_str(" (not listening now)");
                }
                d.push('\n');
                match (&a.vscode, &a.config) {
                    (Some(v), _) => d.push_str(&format!("  run \"{v}\" in {name}\n")),
                    (None, Some(c)) => {
                        let pretty = pretty(c);
                        d.push_str(
                            "  paste this into .vscode/launch.json \"configurations\" \
                             (Ctrl+c copies it):\n",
                        );
                        for l in pretty.lines() {
                            d.push_str(&format!("    {l}\n"));
                        }
                        paste.push(pretty);
                    }
                    (None, None) => d.push_str("  Issei has no attach configuration for it\n"),
                }
                d.push_str(&native_line(r, &job.env, &name));
            }
            (None, Some(Err(e))) => {
                d.push_str(&format!(" (in {})\n", r.cwd));
                let s = slug.clone().unwrap_or_default();
                if !unasked.iter().any(|(x, _)| *x == s) {
                    unasked.push((s, e.lines().next().unwrap_or("").to_string()));
                }
            }
            (None, _) => d.push_str(&format!(" (in {})\n", r.cwd)),
        }
        if one.is_none() {
            d.push_str(&native_line(r, &job.env, &name));
        }
    }
    for (slug, line) in &unasked {
        d.push_str(&format!(
            "\nNo attach configuration from Issei for {slug} (issei debug attach-config: \
             {line}): attach to the ports above from {name}.\n"
        ));
    }
    if !missing.is_empty() {
        d.push_str("\nNot ready:\n");
        for (a, why) in missing {
            d.push_str(&format!("  {a}: {why}\n"));
        }
    }
    if terminal {
        d.push_str(&match pane {
            Some(InPane::Opened(argv)) => format!(
                "\n{prog} is a terminal app (Issei's editor-is-a-terminal-app): Pluck opened it \
                 left of Issei: {}\n",
                crate::terminal::shell_line(argv)
            ),
            Some(InPane::OpenedTab(argv, why)) => format!(
                "\n{prog} is a terminal app (Issei's editor-is-a-terminal-app): Pluck opened it \
                 in a tab of its own, {why}: {}\n",
                crate::terminal::shell_line(argv)
            ),
            Some(InPane::Kept) => format!(
                "\n{prog} is a terminal app (Issei's editor-is-a-terminal-app): its pane from \
                 the last run is kept, left of Issei.\n"
            ),
            Some(InPane::Failed(e)) => format!(
                "\n{prog} is a terminal app (Issei's editor-is-a-terminal-app): Ply did not open \
                 it ({e}); open it yourself and attach from it.\n"
            ),
            None => format!(
                "\n{prog} is a terminal app (Issei's editor-is-a-terminal-app): Pluck starts \
                 none; open it yourself and attach from it.\n"
            ),
        });
    }
    for (root, how) in opened {
        match how {
            Ok(argv) => d.push_str(&format!(
                "\nOpened {name} at {}: {}\n",
                root.display(),
                crate::terminal::shell_line(argv)
            )),
            Err(e) => d.push_str(&format!("\n{name} not opened at {}: {e}\n", root.display())),
        }
    }
    Attach {
        said,
        tag,
        detail: d,
        paste: (!paste.is_empty()).then(|| paste.join(",\n")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(map: &[(&str, &str)]) -> impl Fn(&str) -> Result<String, String> + use<> {
        let map: Vec<(String, String)> = map
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| {
            map.iter()
                .find(|(x, _)| x == k)
                .map(|(_, v)| {
                    serde_json::json!({"key": k, "label": k, "kind": "text", "secret": false, "value": v})
                        .to_string()
                })
                .ok_or_else(|| format!("issei: no setting `{k}`"))
        }
    }

    #[test]
    fn kludge_no_editor_or_an_unreadable_one_is_the_kludge_route() {
        for cmd in ["kludge", "/x/kl", "/opt/bin/kludge", "  ", ""] {
            let g = got(&[(KEY_COMMAND, cmd)]);
            assert!(matches!(decide("auto", &g), Decided::Kludge(_)), "{cmd:?}");
        }
        let none = |_: &str| -> Result<String, String> { Err("unrecognized subcommand".into()) };
        assert_eq!(
            decide("auto", &none),
            Decided::Kludge(
                "Issei's editor-command could not be read: unrecognized subcommand".into()
            )
        );
        let asked = std::sync::Mutex::new(0);
        let count = |_: &str| -> Result<String, String> {
            *asked.lock().unwrap() += 1;
            Err("x".into())
        };
        assert!(matches!(decide("kludge", &count), Decided::Kludge(_)));
        assert_eq!(*asked.lock().unwrap(), 0, "kludge asks Issei nothing");
        // A secret is never taken (none of these keys is one).
        assert!(setting_value(r#"{"secret":true,"value":"********"}"#).is_err());
    }

    #[test]
    fn any_other_editor_is_the_editor_route_with_its_settings() {
        let g = got(&[
            (KEY_COMMAND, "code"),
            (KEY_ARGS, "--wait {files}"),
            (KEY_OPEN, "true"),
            (KEY_TERMINAL, "false"),
        ]);
        let Decided::Editor(ed) = decide("auto", &g) else {
            panic!()
        };
        assert_eq!(ed.name(), "VS Code");
        assert!(ed.opens());
        assert_eq!(
            ed.open_argv(Path::new("/r/shop")),
            ["code", "/r/shop"],
            "--wait dropped for a GUI editor, {{files}} the folder"
        );
        // Unreadable args, open, terminal: none, off, Issei's guess.
        let g = got(&[(KEY_COMMAND, "nvim")]);
        let Decided::Editor(ed) = decide("auto", &g) else {
            panic!()
        };
        assert!(ed.terminal && !ed.open && !ed.opens());
        assert_eq!(ed.name(), "nvim");
        let g = got(&[(KEY_COMMAND, "/usr/local/bin/cursor")]);
        let Decided::Editor(ed) = decide("auto", &g) else {
            panic!()
        };
        assert!(!ed.terminal);
        // Forced: kludge as Issei's editor is still no Kludge, never opened.
        let g = got(&[(KEY_COMMAND, "kludge"), (KEY_OPEN, "true")]);
        let Decided::Editor(ed) = decide("editor", &g) else {
            panic!()
        };
        assert!(!ed.opens());
        let none = |_: &str| -> Result<String, String> { Err("x".into()) };
        let Decided::Editor(ed) = decide("editor", &none) else {
            panic!()
        };
        assert_eq!(ed.name(), "your editor");
    }

    /// F-1: a terminal editor gets the pane though an older Issei stored
    /// `false` (written from its first editor); Issei 6.0.0's answer
    /// (with `auto`) is taken as it is, an explicit `false` included.
    #[test]
    fn a_terminal_editor_is_one_unless_issei_6_says_otherwise() {
        let terminal = |cmd: &str, setting: Option<serde_json::Value>| {
            let cmd = cmd.to_string();
            let g = move |k: &str| -> Result<String, String> {
                match k {
                    KEY_COMMAND => {
                        Ok(serde_json::json!({"secret": false, "value": cmd}).to_string())
                    }
                    KEY_TERMINAL => setting
                        .clone()
                        .map(|v| v.to_string())
                        .ok_or_else(|| "issei: no setting".to_string()),
                    _ => Err("x".into()),
                }
            };
            match decide("auto", &g) {
                Decided::Editor(ed) => ed.terminal,
                Decided::Kludge(why) => panic!("{why}"),
            }
        };
        let old = |v: &str| Some(serde_json::json!({"secret": false, "value": v}));
        let new = |v: &str, auto: bool| {
            Some(serde_json::json!({"secret": false, "value": v, "auto": auto}))
        };
        // Older Issei: its stored `false` is not a choice.
        assert!(terminal("nvim", old("false")), "the rehearsal's case");
        assert!(terminal("hx", old("false")));
        assert!(terminal("my-editor", old("false")), "unknown: terminal");
        assert!(!terminal("code", old("false")));
        assert!(terminal("code", old("true")), "a stored true wins");
        // No answer at all: the rule.
        assert!(terminal("nvim", None) && !terminal("subl", None));
        assert!(terminal("emacs -nw", None) && !terminal("emacsclient -c", None));
        // Issei 6.0.0: as it says.
        assert!(
            !terminal("nvim", new("false", false)),
            "an explicit false wins"
        );
        assert!(
            terminal("code", new("true", false)),
            "an explicit true wins"
        );
        assert!(terminal("nvim", new("true", true)));
        assert!(!terminal("code", new("false", true)));
    }

    #[test]
    fn the_open_argv_is_issei_s_rule() {
        let ed = |args: &str, terminal: bool| Editor {
            command: "code".into(),
            args: split(args),
            open: true,
            terminal,
        };
        let root = Path::new("/Users/me/src/my shop");
        assert_eq!(
            ed("", false).open_argv(root),
            ["code", "/Users/me/src/my shop"]
        );
        assert_eq!(
            ed("-n {root} {files}", false).open_argv(root),
            ["code", "-n", "/Users/me/src/my shop"],
            "{{files}} is dropped when {{root}} is there"
        );
        assert_eq!(
            ed("-w --goto \"{root}/a b.py\"", false).open_argv(root),
            ["code", "--goto", "/Users/me/src/my shop/a b.py"]
        );
        assert_eq!(
            ed("--wait {files}", true).open_argv(root),
            ["code", "--wait", "/Users/me/src/my shop"],
            "a terminal editor keeps --wait"
        );
        assert_eq!(
            split(r#"a 'b c' "d \"e\"" f\ g"#),
            ["a", "b c", "d \"e\"", "f g"]
        );
    }

    #[test]
    fn a_configuration_reads_as_launch_json_has_it() {
        let c = serde_json::json!({"type": "debugpy", "name": "Attach api (issei)",
            "request": "attach", "connect": {"host": "127.0.0.1", "port": 5678},
            "justMyCode": false});
        let p = pretty(&c);
        assert_eq!(
            p,
            "{\n  \"name\": \"Attach api (issei)\",\n  \"type\": \"debugpy\",\n  \"request\": \"attach\",\n  \"connect\": {\n    \"host\": \"127.0.0.1\",\n    \"port\": 5678\n  },\n  \"justMyCode\": false\n}"
        );
        let back: serde_json::Value = serde_json::from_str(&p).unwrap();
        assert_eq!(back, c, "the same configuration");
    }
}
