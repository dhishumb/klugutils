//! The Debug tab (3.25.0, plan `docs/plans/pluck-run-debug-http.md`):
//! "since debugger usually requres a terminal and an editor for it to be
//! useful. issei starts debugger but how should editors or debuggers be
//! handled". Shift+Enter on a Run row opens a new tab in the Ply session
//! `issei` (made when missing; 3.49.0, it was `debug`) with Issei in it,
//! then Kludge, attached to each app's debugger, in a tab of its own.
//! 3.50.0, the user's "the ply window is launched as split. which is kind
//! of annoying": no call split a pane; Kludge had a tab of its own.
//! 3.52.0, the user's "the debug launches two tabs one for kl and one for
//! terminal where logs are running. they should be panes": a Debug is one
//! new tab of two panes, Kludge left (65 %) and Issei's logs right, as
//! 3.25.0 to 3.49.0 had it. Pluck still never splits a tab the user works
//! in: only the debug tab it just opened (`--at` its Issei pane, which Ply
//! checks by `--at-title`), or, for a Debug again, the tab of the Kludge
//! pane it kept from the target's last run (`split_beside`).
//!
//! ```text
//! ply run issei --new --tab --tiling manual --cwd <root>
//!     --title "debug - <name>" [--tab-title "debug - <name>"] --keep --json --
//!     issei launch <slug | --profile p> [--env e]
//!         (--mode debug | --debug-apps a,b) --force --events <file>
//! ply run issei --split left --size 65% --at <Issei pane> --at-title "debug - <name>"
//!     --cwd <root> --title "kludge: <name>" --json --
//!     kludge debug --set <name> --app <app>=<cwd>:<port>:<adapter>…
//! ```
//!
//! The Issei pane is the one the first call's JSON names. When Ply
//! refuses the split (that pane gone, floating or changed), Kludge (or the editor) opens in a tab of its own as in 3.50.0
//! (`Side::Tab`, `kludge - <name>`), and the footer says why
//! (`open_side`). `--tiling manual` keeps the split where Ply puts it
//! (`[layout] tiling = master` would lay the tab out again).
//!
//! 3.49.0, the user's "maybe we just follow what debug does. we can change
//! session from debug to issei and name tabs as debug - appname/profilename,
//! run- appname/profile name": Run (`run - <name>`, its test `test -
//! <name>`) and Sync dependencies (`sync - <slug>/<app>`) land in the same
//! session the same way (`land`): gone to when it runs, else a new tab
//! (`new_tab_args`), and a pane of the name whose run ended closed once
//! that tab is open (3.49.0 split the new run into the old tab beside it
//! until it went); every pane kept when its command ends. 3.50.0: a
//! project's make targets too (`make - <slug>: <target>`, `make <target>`
//! in its root). A
//! profile named like a project is `<name> (profile)` (`target_name`). A
//! 3.48.0 session `debug` is left alone.
//!
//! Issei 3.0.0 writes its JSON events to `--events <file>` and shows text
//! in its pane. The file is Pluck's: a new 0600 file in the private
//! `outside` directory (0700), one per debug launch, no secrets in it
//! (Issei's events carry none), removed when the launch ends (`down`, or
//! its pane gone from `ply ls`), once read to the end, or at the next
//! daemon start (`outside::sweep`). A worker thread reads what was appended every
//! `TAIL`, never per frame. From `planned` it learns which apps are
//! debugged (`mode` `debug`, an adapter Kludge takes: debugpy or node);
//! on each `debug_ready` it keeps `{app, cwd, port, adapter}`; once every
//! debugged app has a `debug_ready` or a `debug_fail`, Kludge opens on
//! the left with the ready ones, once (Issei 3.0.0 sends `all_up` only
//! after every `debug_ready`; Kludge does not wait for it). A task that
//! exits before its debugger listens gets `debug_fail` and nothing else:
//! it counts as resolved, not as a failed launch. An lldb app (its port
//! null) is said, "no debugger Kludge can attach", and left out of
//! `--app`. Pluck never connects to a debug port (debugpy takes one
//! client; Issei reads readiness with lsof). Only the fields Issei's
//! contract lists are read; `launch_json` and `config` are not used. The ids Ply gives are
//! read from `ply ls` when needed, never kept (they restart with a cold
//! plyd), and a tab is found by its pane's `name`, `debug - <name>`.
//!
//! 3.47.0: the owner is told when the flow cannot go on. While Kludge
//! waits the footer, the Run row (3.49.0; its Running in Ply row before)
//! and the log say for
//! what (`waiting for acme-worker (2 of 3 ready)`). After `QUIET` with
//! nothing new, the apps that never reported are named and Kludge opens
//! with the ready ones; none ready is a failure. A failure (Issei's
//! `fail`, with 4.2.0's optional `tail` of the app's last lines, masked
//! by Issei; Kludge not opened; the launch ended before its apps were
//! ready, or its tab went with nothing said) is the footer, the row's
//! hint and detail (the lines there) and the log; an end with nothing
//! said gives the command to run it by hand (`Job::by_hand`). A pane of
//! that name whose process is a shell (Ply keeps a session's last pane
//! slot with a shell in it when Issei ends) is not the launch
//! (`is_launch`): the tab is over then, and a new Debug starts a launch
//! (`Found::Leftover`). Once its tab is open, every other pane of the
//! name with no launch in it is closed (`leftovers`): that shell, or the
//! tab 0 Ply revives under the old name when the session was saved (its
//! last pane closed), which `ply ls` lists as not live before the run.
//!
//! 3.47.0, the editor route (`super::editor`): "kludge is my prime case
//! but vscode should also be supported". Before the launch the worker
//! asks Issei for its editor (`settings get editor-command --json`). No
//! editor, a failed call, or Kludge (`kludge`, `kl`) is the Kludge route
//! above, the same calls as before. Any other editor is the editor
//! route: the same launch, tab, tailing and reporting, but once the apps
//! settle no Kludge is opened (debugpy takes one client; a Kludge
//! attached first makes VS Code's attach fail). Instead the worker asks
//! `debug attach-config <slug> --json` once per project, opens Issei's
//! editor at each project's root once when Issei's "open editor on debug"
//! is on and it is no terminal app, and says where to attach (`Said::
//! Attach`): the footer, the row's tag and detail, the log.
//!
//! 3.48.0, the user's rule for where a Debug lands: "Kludge or any
//! terminal editor: the Ply terminal", one session (`issei` since 3.49.0), one tab per
//! target named for it (`target_name`: a project's slug, a profile's name (3.48.0: `profile
//! <name>`); the tab itself named with Ply 3.23.0's `--tab-title`). 3.52.0:
//! Kludge or a terminal editor left of Issei in that tab (3.50.0 gave each
//! a tab of its own, `kludge - <name>`, `editor - <name>`, which is now
//! only the fallback). The target's Kludge (or editor) pane is kept when
//! its last run ended (`reusable_left`: Kludge 8.15.0 is told to
//! `--relaunch`, and focused): the ended Issei pane beside it is closed
//! first, then the new Issei goes right of the kept pane, 35 %
//! (`split_beside`), so the tab ends as a fresh one does. A kept pane in
//! a 3.50.0 tab of its own (`kludge - <name>`) is not reused: it is closed
//! once the new tab is open, and a new one opens beside Issei. A terminal
//! editor (`Editor::in_pane`) is opened as Kludge would be
//! (`editor_args`); a GUI editor gets no pane.
//!
//! A Debug of a target that runs goes to it (to its Kludge or editor
//! pane when there is one, where the debugging is); when that pane was
//! closed by hand (`left_closed`) it is put back first, left of Issei
//! again (`reopen_left`, then focused; a tab of its own when Ply refuses
//! the split): Kludge 8.15.0 as `kludge debug --set <set> --join`
//! (`join_args`: it attaches to the session holding the set, which kept
//! its debuggers when its client left), a terminal editor with its own
//! argv. A kept Kludge pane whose new launch never reached a debugger
//! (refused at pre-flight, or failed first) is told each debugged app
//! ended (`Tail::tell_kept`, `Job::debugged` when Issei planned nothing).
//! Stopping a Debug (`Ctrl+k`) closes its Issei pane; Kludge stays, kept
//! for the next Debug, and a new Debug closes what it does not keep of
//! the old tab (`leftovers_with_kludge`, `stray_kludges`). The footers'
//! tab number counts a tab whose panes Ply is still closing as gone
//! (`tab_after_closing`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use std::sync::atomic::Ordering;

use serde::Deserialize;

use super::editor::{self, Decided, EditorJob};
use super::inply::Note;
use super::{Built, DebugGo, Done, Item, Nav, Payload, TOOL, Target, parse};
use crate::ply;
use crate::sources::Waker;
use crate::sources::cli::Runner;

/// The first Issei with `--debug-apps`, `--events` and `debug_ready`.
pub const ISSEI_DEBUG: (u32, u32, u32) = (3, 0, 0);
/// The first Kludge with `kludge debug --set`.
pub const KLUDGE_DEBUG: (u32, u32, u32) = (8, 0, 0);
/// The first Kludge whose `debug --set` takes `--entry <app>=<file>` (the
/// file opened for the front app) and `--ended <app> --reason -` (a
/// running set told its app is down, and why; 3.48.0).
pub const KLUDGE_ENTRY: (u32, u32, u32) = (8, 15, 0);
/// How long `kludge debug --set … --ended` may take (it only hands a line
/// to a running session).
const ENDED_TIMEOUT: Duration = Duration::from_secs(5);
/// A reason handed to Kludge is one line of at most this many characters.
const ENDED_MAX: usize = 300;
/// The Ply session Run, Debug and Sync tabs open in (3.49.0: one session
/// for all; 3.48.0's `debug` session is left as it is, never touched).
pub const SESSION: &str = "issei";
/// Kludge's (or a terminal editor's) share of the debug tab, left of
/// Issei (3.52.0; 3.25.0 to 3.49.0 too).
pub const KLUDGE_SIZE: &str = "65%";
/// Issei's share when it goes into the tab of a Kludge (or editor) pane
/// kept from the target's last run (`split_beside`): that pane keeps its
/// 65 %.
pub const ISSEI_SIZE: &str = "35%";
/// How long after Ply opened it a Kludge pane that is gone counts as
/// Kludge having exited at once (3.48.0): said, with how to see why.
pub const KLUDGE_EARLY: Duration = Duration::from_secs(10);
/// How long after Kludge's or an editor's pane is put back for a running
/// launch
/// (E-1(a)) it must still run, else it exited at once and that is said.
pub const REOPEN_CHECK: Duration = Duration::from_millis(1500);
/// How often the worker reads what Issei appended.
const TAIL: Duration = Duration::from_millis(150);
/// How often it asks `ply ls` whether the Issei pane is still there.
pub const ALIVE: Duration = Duration::from_secs(5);
/// A debug launch nobody ended (a lost `down`) is let go here: the outer
/// bound for a flow that is making progress (`QUIET` ends one that is
/// not).
const LONGEST: Duration = Duration::from_secs(12 * 3600);
/// How long Pluck waits, with debugged apps not all ready, for anything
/// new from Issei before it stops waiting (3.47.0): it names the apps
/// that never reported and opens Kludge with the ready ones, or reports
/// the launch failed when none is. Two minutes covers a cold `uv run`
/// (making the venv and installing a project's dependencies takes 30 to
/// 90 s) plus debugpy's start and Issei's readiness check. Any event but
/// output counts as news, and so does output from an app still waited
/// for (a slow `uv sync` printing as it goes is not given up on); output
/// from apps already ready does not, so a chatty app cannot keep Pluck
/// waiting for one that never starts.
pub const QUIET: Duration = Duration::from_secs(120);
/// At most this many of `fail`'s `tail` lines are kept (Issei 4.2.0
/// sends up to 20).
const TAIL_MAX: usize = 20;
/// With several apps failed, each reason in the footer and the row's
/// hint is cut to this many characters (its app's name never is); the
/// whole reasons are in the row's detail.
const REASON_SHORT: usize = 48;
/// Kludge's adapters: an app whose `debug_kind` is one of these can be
/// debugged in Kludge; any other (`none`, `lldb`) runs.
pub const ADAPTERS: [&str; 2] = ["debugpy", "node"];

/// The debug tab's title (its Issei pane's `name`): `debug - <name>`
/// (3.49.0; it was `debug: <name>` in session `debug`).
pub fn tab_title(name: &str) -> String {
    kind_title("debug", name)
}

/// A tab of session `issei` (3.49.0): `<kind> - <name>`, `kind` one of
/// `run`, `test`, `debug`, `sync`; the tab and the pane in it carry it.
pub fn kind_title(kind: &str, name: &str) -> String {
    format!("{kind} - {name}")
}

/// The Kludge pane's title.
pub fn kludge_title(name: &str) -> String {
    format!("kludge: {name}")
}

/// A terminal editor's pane, where Kludge would be (3.48.0,
/// `editor_args`).
pub fn editor_title(name: &str) -> String {
    format!("editor: {name}")
}

/// Kludge's own tab (3.50.0): `kludge - <name>`; its pane keeps the title
/// `kludge: <name>` (what finds it).
pub fn kludge_tab(name: &str) -> String {
    kind_title("kludge", name)
}

/// A terminal editor's own tab (3.50.0): `editor - <name>`.
pub fn editor_tab(name: &str) -> String {
    kind_title("editor", name)
}

/// What a Run row's tabs are named for (3.49.0, the user's words: "name
/// tabs as debug - appname/profilename, run- appname/profile name"): a
/// project row by its slug, a profile row by its name. Issei keeps
/// profile names unique only among profiles, so a profile may share its
/// name with a project (one of `slugs`): then it is `<name> (profile)`,
/// so the two targets keep different tabs (and Kludge sets).
pub fn target_name(project: Option<&str>, profile: Option<&str>, slugs: &[&str]) -> String {
    match (project, profile) {
        (_, Some(p)) if slugs.contains(&p) => format!("{p} (profile)"),
        (_, Some(p)) => p.to_string(),
        (Some(s), None) => s.to_string(),
        (None, None) => String::new(),
    }
}

/// An app's adapter as Kludge takes it, from Issei's `debug_kind`.
pub fn adapter(kind: Option<&str>) -> Option<String> {
    kind.filter(|k| ADAPTERS.contains(k)).map(str::to_string)
}

/// One app of the chooser: its id as `planned.apps[].app` has it (bare in
/// one project, `slug/app` across projects) and its adapter (None: it
/// runs, `run (no debugger)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugApp {
    pub id: String,
    pub adapter: Option<String>,
}

/// The apps debugged: what config `debug_apps` keeps for the row, else
/// every app with an adapter (the first time).
pub fn debugged(apps: &[DebugApp], kept: Option<&Vec<String>>) -> BTreeSet<String> {
    apps.iter()
        .filter(|a| a.adapter.is_some())
        .filter(|a| kept.is_none_or(|k| k.contains(&a.id)))
        .map(|a| a.id.clone())
        .collect()
}

/// What decides the debug flags: every app debugged is `--mode debug`,
/// some are `--debug-apps a,b` (in the apps' order), none is nothing to
/// debug (None).
pub fn debug_flags(apps: &[DebugApp], on: &BTreeSet<String>) -> Option<Vec<String>> {
    let ids: Vec<&str> = apps
        .iter()
        .filter(|a| on.contains(&a.id))
        .map(|a| a.id.as_str())
        .collect();
    if ids.is_empty() {
        return None;
    }
    Some(if ids.len() == apps.len() {
        vec!["--mode".into(), "debug".into()]
    } else {
        vec!["--debug-apps".into(), ids.join(",")]
    })
}

/// What an app's debug command (else its run command) starts, for
/// `twins`: `file:<path>` (a script or JS file, relative to the project
/// root: the app's `dir` joined, `{root}/` and `{app_dir}/` read) or
/// `module:<name>` (a `-m` that is not debugpy). debugpy's own options
/// (`--listen <addr>`, `--wait-for-client`, `--log-to <dir>`, `--configure-
/// <k> <v>`) and node's `--inspect…` are skipped. None: nothing plain.
pub fn entry_of(app: &parse::App) -> Option<String> {
    let argv = if app.debug.is_empty() {
        &app.run
    } else {
        &app.debug
    };
    let file = |t: &str| {
        [".py", ".js", ".mjs", ".cjs", ".ts", ".mts"]
            .iter()
            .any(|e| t.ends_with(e))
    };
    let mut it = argv.iter().map(|s| s.trim()).peekable();
    while let Some(t) = it.next() {
        match t {
            "-m" => {
                let m = it.next()?;
                if m == "debugpy" {
                    continue;
                }
                return Some(format!("module:{m}"));
            }
            "-c" => return None,
            "--listen" | "--log-to" | "--connect" => {
                it.next();
            }
            t if t.starts_with("--configure-") => {
                it.next();
            }
            t if t.starts_with('-') || (t.contains('=') && !t.contains('/')) => {}
            t if file(t) => {
                let path = if let Some(r) = t.strip_prefix("{root}/") {
                    r.to_string()
                } else {
                    let rest = t
                        .strip_prefix("{app_dir}/")
                        .or_else(|| t.strip_prefix("./"))
                        .unwrap_or(t);
                    if rest.starts_with('/') {
                        rest.to_string()
                    } else {
                        let dir = norm_dir(&app.dir);
                        if dir.is_empty() {
                            rest.to_string()
                        } else {
                            format!("{dir}/{rest}")
                        }
                    }
                };
                return Some(format!("file:{}", norm_dir(&path)));
            }
            _ => {}
        }
    }
    None
}

/// `./a/./b/` and `a/b` alike; `.` and empty are the root (empty).
fn norm_dir(d: &str) -> String {
    d.split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Debuggable apps of one project that run one program (3.48.0): "a
/// launch.json configuration that debugs an existing app is that app's
/// debug setup, not a second app". Issei 6.0.0 folds such a config into
/// its app, so its list has one; an older store may still list two, and
/// two would fight over one port (the second dies on `address in use`
/// and takes the launch down). Two apps are twins when they start the
/// same file (`entry_of`, relative to the root), or sit in the same
/// folder and run the same command, start the same module, or use the
/// same port in `env`. `apps`: (the id the chooser shows, the app), in
/// the project's order; the first of a pair is kept. Pairs (kept, left
/// out).
pub fn twins(apps: &[(String, &parse::App)], env: &str) -> Vec<(String, String)> {
    let debuggable = |a: &parse::App| adapter(a.debug_kind.as_deref()).is_some();
    let mut out: Vec<(String, String)> = Vec::new();
    for (i, (id_b, b)) in apps.iter().enumerate() {
        if !debuggable(b) || out.iter().any(|(_, o)| o == id_b) {
            continue;
        }
        for (id_a, a) in &apps[..i] {
            if !debuggable(a) || out.iter().any(|(_, o)| o == id_a) {
                continue;
            }
            let same_dir = norm_dir(&a.dir) == norm_dir(&b.dir);
            let (ea, eb) = (entry_of(a), entry_of(b));
            let same_file =
                ea.is_some() && ea == eb && ea.as_deref().is_some_and(|e| e.starts_with("file:"));
            let same_module = same_dir && ea.is_some() && ea == eb;
            let same_run = same_dir && !a.run.is_empty() && a.run == b.run;
            let port = a.port(env);
            let same_port = same_dir && port != "-" && port == b.port(env);
            if same_file || same_module || same_run || same_port {
                out.push((id_a.clone(), id_b.clone()));
                break;
            }
        }
    }
    out
}

/// The footer line for a project's twin left out of a debug launch.
pub fn twins_left_out(name: &str, twins: &[(String, String)]) -> String {
    let each: Vec<String> = twins
        .iter()
        .map(|(k, o)| format!("{o} runs the same program as {k}"))
        .collect();
    let out: Vec<&str> = twins.iter().map(|(_, o)| o.as_str()).collect();
    format!(
        "{}: {}; debugging it once, {} left out (Issei 6 keeps one app per program)",
        tab_title(name),
        each.join("; "),
        out.join(", ")
    )
}

/// What a profile with twins says: it is not started (its apps are its
/// own; Pluck does not pick among them).
pub fn twins_refused(row: &str, twins: &[(String, String)]) -> String {
    let each: Vec<String> = twins
        .iter()
        .map(|(k, o)| format!("{o} runs the same program as {k}"))
        .collect();
    format!(
        "debug - {row}: not started: {}; take one out of the profile in Issei",
        each.join("; ")
    )
}

/// A debug launch for the worker.
#[derive(Clone, Debug)]
pub struct Job {
    /// The project's slug or the profile's name (`--set`, the titles).
    pub name: String,
    /// Where the tab opens (the project's root).
    pub cwd: PathBuf,
    /// `issei launch …` (the binary first), `--events` added here.
    pub issei: Vec<String>,
    pub kludge: PathBuf,
    /// Set on `ply` (PATH: the one variable Ply hands on to the pane).
    pub env: Vec<(String, String)>,
    /// The 0600 events file.
    pub events: PathBuf,
    /// The launch as one runs it in a terminal (`cd <root> && issei
    /// launch …`, no `--events`, no `env` in front; no secret is in it):
    /// what the owner is told when the launch ended without saying why.
    pub by_hand: String,
    /// Kludge is `KLUDGE_ENTRY` or later (3.48.0): `--entry` goes with
    /// `--app`, and a running set is told an app ended (`--ended`).
    pub kludge_new: bool,
    /// Ply is `ply::TAB_TITLE` or later (3.48.0): a new debug tab is
    /// named `debug - <name>` (`--tab-title`), not `Tab N`.
    pub tab_named: bool,
    /// The apps this Debug debugs (their ids, Kludge's adapters only):
    /// the apps a kept Kludge pane is told ended when this run never
    /// reached a debugger and Issei planned nothing (`Tail::tell_kept`).
    pub debugged: Vec<String>,
}

/// What happens once the debugged apps settle (3.47.0, module docs):
/// Kludge in its tab, or the owner told how to attach from Issei's
/// editor.
#[derive(Clone, Debug)]
pub enum Route {
    Kludge,
    Editor(Box<EditorJob>),
}

/// `cd <cwd> && <issei argv>`: the launch as typed in a terminal.
pub fn by_hand(cwd: &Path, issei: &[String]) -> String {
    format!(
        "cd {} && {}",
        crate::terminal::shell_quote(&cwd.to_string_lossy()),
        crate::terminal::shell_line(issei)
    )
}

/// `ply run issei --new --tab --tiling manual …`: the debug tab, Issei
/// in it (3.52.0: Kludge or a terminal editor then goes left of it,
/// `side_args`; `manual` keeps that split as Ply makes it, whatever
/// `[layout] tiling` says; 3.50.0 had no split and no `--tiling`).
pub fn tab_args(job: &Job) -> Vec<String> {
    let mut a = new_tab_args(&job.cwd, &tab_title(&job.name), job.tab_named);
    a.splice(4..4, ["--tiling".to_string(), "manual".to_string()]);
    a.extend(job.issei.iter().cloned());
    a.extend(["--events".into(), job.events.to_string_lossy().into_owned()]);
    a
}

/// `ply run issei --split right --size 35% --at <kept> --at-title <its
/// title> --cwd <root> --title "debug - <name>" --keep [--no-window]
/// --json -- issei launch … --events <file>` (3.52.0; 3.48.0 to 3.49.0
/// too): a new launch of a target whose Kludge (or terminal editor) pane
/// `kept`, titled `kept_title`, is kept from its last run goes into that
/// pane's tab, right of it, so the tab is Kludge left and Issei right as
/// a fresh Debug's is; Kludge is then told the new run (`relaunch_args`).
/// The tab is Pluck's: the pane carries the title Pluck gave it, which
/// Ply checks (`--at-title`).
pub fn split_beside(job: &Job, kept: u64, kept_title: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "run", SESSION, "--split", "right", "--size", ISSEI_SIZE, "--at",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.extend([
        kept.to_string(),
        "--at-title".into(),
        kept_title.to_string(),
        "--cwd".into(),
        job.cwd.to_string_lossy().into_owned(),
        "--title".into(),
        tab_title(&job.name),
        "--keep".into(),
    ]);
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
    a.extend(job.issei.iter().cloned());
    a.extend(["--events".into(), job.events.to_string_lossy().into_owned()]);
    a
}

/// `ply run issei --new --tab --cwd <cwd> --title <title> [--tab-title
/// <title>] --keep [--no-window] --json --`: a new tab of session `issei`
/// (made when missing) whose one pane, and the tab, are named `title`;
/// the command comes after. 3.50.0: every Run, Test, Debug, Sync and make
/// tab is one of these, its one pane full size: Pluck never splits a tab
/// of session `issei` (the user: "the ply window is launched as split.
/// which is kind of annoying").
pub fn new_tab_args(cwd: &Path, title: &str, tab_named: bool) -> Vec<String> {
    let mut a: Vec<String> = ["run", SESSION, "--new", "--tab"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    a.extend([
        "--cwd".into(),
        cwd.to_string_lossy().into_owned(),
        "--title".into(),
        title.to_string(),
    ]);
    // 3.48.0: the tab itself named as its pane is (Ply 3.23.0).
    if tab_named {
        a.extend(["--tab-title".into(), title.to_string()]);
    }
    // 3.48.0: the pane stays when the command ends, its last lines (the
    // reason) on screen; `ply ls` then names `ply` as its process
    // (`is_launch`).
    a.push("--keep".into());
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
    a
}

/// Where a Run (or Sync) went (3.49.0, `land`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Landed {
    /// Its tab runs it already (this pane): go to it, start nothing.
    Running(u64),
    /// Started (in its tab, reused, or a new one).
    Started(ply::Started),
    /// Ply did not start it: what it said.
    Failed(String),
}

/// Run `argv` in session `issei`, tab `title` (3.49.0): Run, Test, Sync
/// dependencies (3.50.0: and make targets) land as Debug does. Its tab
/// running it already is `Landed::Running` (nothing started: one copy).
/// Else a new tab (`new_tab_args`), its one pane full size; then every
/// other pane of that title with nothing running in it (the ended run's
/// pane held by `--keep`, or a shell Ply left in the slot) is closed, so
/// no dead panes pile up. 3.50.0: the new run no longer goes into the
/// ended run's tab beside its old pane (`--split right --at`), which
/// showed as a split until the old pane closed. Blocking; run it on a
/// thread.
pub fn land(
    ply: &dyn Runner,
    log: &str,
    title: &str,
    cwd: &Path,
    argv: &[String],
    env: &[(String, String)],
    tab_named: bool,
) -> Landed {
    match ply::list(ply, log)
        .ok()
        .map(|all| found_titled(&all, title))
    {
        Some(Found::Running(p)) => {
            say!("issei: {title}: running already (pane {p}); going to it");
            return Landed::Running(p);
        }
        Some(Found::Leftover(p)) => say!(
            "issei: {title}: pane {p} holds its last run, which ended; a new tab, then that pane goes"
        ),
        _ => {}
    }
    let mut a = new_tab_args(cwd, title, tab_named);
    a.extend(argv.iter().cloned());
    let mut started = match ply::run_given(ply, log, &a, env, "a new tab") {
        Ok(s) => s,
        Err(e) => return Landed::Failed(e),
    };
    if let Ok(all) = ply::list(ply, log) {
        let closed = leftovers(&all, title, started.pane);
        for &p in &closed {
            say!("issei: {title}: pane {p} has this tab's name but nothing runs in it; closing it");
            ply::close(ply, log, SESSION, p, title, true);
        }
        if !closed.is_empty()
            && let ply::PaneState::Running { tab } | ply::PaneState::Held { tab } =
                ply::pane_state(&all, &started.session, started.pane, title)
        {
            started.tab = tab_after_closing(&all, &started.session, tab, &closed);
        }
    }
    Landed::Started(started)
}

/// A name Kludge 8.0 takes for a set or an app: `[a-z0-9_-]` (any case;
/// it names the workspaces `<set>/<app>`), anything else a `-`. Always,
/// not only on a clash: the name keys what Kludge remembers, so Issei's
/// `shop/api` is `shop-api` in every run.
pub fn set_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// What `debug_ready` says of an app (the contract's fields Pluck uses).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub app: String,
    pub cwd: String,
    pub port: u16,
    pub adapter: String,
    /// Issei 6.0.0's optional `entry`: the absolute path of the file the
    /// debugged program starts in (Kludge 8.15.0 opens it, `--entry`).
    pub entry: Option<String>,
}

impl Ready {
    /// Kludge's `--app <app>=<root>:<port>:<adapter>` (read from the
    /// right, so a root holding `:` is passed as it is).
    pub fn spec(&self) -> String {
        let app = set_name(&self.app);
        format!("{app}={}:{}:{}", self.cwd, self.port, self.adapter)
    }
}

/// Where Kludge's or a terminal editor's pane opens (3.52.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Left of this Issei pane, in its tab, 65 % (`--split left --size
    /// 65% --at <pane> --at-title "debug - <name>"`).
    Beside(u64),
    /// A tab of its own, `kludge - <name>` (`editor - <name>`): Ply
    /// refused the split (3.50.0's layout, now the fallback).
    Tab,
}

/// `ply run issei --split left --size 65% --at <Issei pane> … --title
/// "kludge: <name>" …` (3.52.0): Kludge left of Issei in the debug tab
/// (`Side::Tab`: a tab of its own), attached to the ready apps.
pub fn kludge_args(job: &Job, side: Side, ready: &[Ready]) -> Vec<String> {
    let mut a = side_args(job, side, &kludge_title(&job.name), &kludge_tab(&job.name));
    a.push(job.kludge.to_string_lossy().into_owned());
    a.extend(["debug".into(), "--set".into(), set_name(&job.name)]);
    for r in ready {
        a.extend(["--app".into(), r.spec()]);
    }
    if job.kludge_new {
        for r in ready {
            if let Some(e) = r.entry.as_ref().filter(|e| !e.trim().is_empty()) {
                a.extend(["--entry".into(), format!("{}={e}", set_name(&r.app))]);
            }
        }
    }
    a
}

/// Kludge's or a terminal editor's pane, the command to come after the
/// `--`. `Side::Beside(p)` (3.52.0): `ply run issei --split left --size
/// 65% --at <p> --at-title "debug - <name>" --cwd <root> --title <title>
/// [--no-window] --json --`, left of Issei in the tab Pluck just opened
/// (Ply refuses, and opens nothing, when pane `p` is not that). `Side::
/// Tab`: `ply run issei --new --tab --cwd <root> --title <title>
/// [--tab-title <tab>] [--no-window] --json --`, a tab of its own (3.50.0).
/// Never `--keep`: the pane goes when Kludge (or the editor) exits.
fn side_args(job: &Job, side: Side, title: &str, tab: &str) -> Vec<String> {
    let mut a: Vec<String> = match side {
        Side::Beside(pane) => [
            "run",
            SESSION,
            "--split",
            "left",
            "--size",
            KLUDGE_SIZE,
            "--at",
            &pane.to_string(),
            "--at-title",
            &tab_title(&job.name),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        Side::Tab => ["run", SESSION, "--new", "--tab"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    a.extend([
        "--cwd".into(),
        job.cwd.to_string_lossy().into_owned(),
        "--title".into(),
        title.to_string(),
    ]);
    if side == Side::Tab && job.tab_named {
        a.extend(["--tab-title".into(), tab.to_string()]);
    }
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
    a
}

/// A terminal editor where Kludge would be (3.48.0, the user's rule:
/// "Kludge or any terminal editor: the Ply terminal"): 3.52.0 left of
/// Issei, 65 % (`Side::Tab`: a tab of its own, `editor - <name>`), in the
/// project's root, opened with Issei's own argv for it
/// (`Editor::open_argv`). It attaches to nothing itself; the owner
/// attaches from it with Issei's attach configuration (`editor::tell`).
pub fn editor_args(job: &Job, side: Side, argv: &[String]) -> Vec<String> {
    let mut a = side_args(job, side, &editor_title(&job.name), &editor_tab(&job.name));
    a.extend(argv.iter().cloned());
    a
}

/// Open a Kludge or editor pane for Issei pane `issei` (3.52.0): `args`
/// for `Side::Beside(issei)` first; when Ply refuses that split (it
/// exited non-zero: the pane gone, floating or changed), `args` for `Side::Tab`, and why it is not beside Issei (for
/// the footer). Anything else (a timeout, which may have started it) is
/// not tried again. Blocking.
pub fn open_side(
    ply: &dyn Runner,
    log: &str,
    job: &Job,
    issei: u64,
    args: &dyn Fn(Side) -> Vec<String>,
    how: &str,
) -> Result<(ply::Started, Option<String>), String> {
    match ply::run_given_or_refused(ply, log, &args(Side::Beside(issei)), &job.env, how) {
        Ok(st) => Ok((st, None)),
        Err((true, e)) => {
            say!(
                "issei: {}: {how}: Ply refused the split beside Issei (pane {issei}): {}; a tab of its own instead",
                tab_title(&job.name),
                crate::sources::cli::log_line(&e)
            );
            ply::run_given(ply, log, &args(Side::Tab), &job.env, how)
                .map(|st| (st, Some(format!("not beside Issei ({e})"))))
        }
        Err((false, e)) => Err(e),
    }
}

/// `kludge debug --set <set> --ended <app> --reason -` (Kludge 8.15.0):
/// a running set told `app` is down; the reason goes on its stdin
/// (`ended_reason`), never in argv.
pub fn ended_args(name: &str, app: &str) -> Vec<String> {
    [
        "debug",
        "--set",
        &set_name(name),
        "--ended",
        &set_name(app),
        "--reason",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// The reason as Kludge is handed it: its first non-empty line, ANSI
/// gone, cut to `ENDED_MAX` characters, a newline after it.
pub fn ended_reason(reason: &str) -> String {
    let clean = crate::sources::cli::strip_ansi(reason);
    let line = clean
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out: String = line.chars().take(ENDED_MAX).collect();
    if line.chars().count() > ENDED_MAX {
        out.push_str("...");
    }
    out.push('\n');
    out
}

/// `kludge debug --set <set> --relaunch --app … [--entry …]` (Kludge
/// 8.15.0): the set's running session attaches to the new run (its
/// ports, its entry files). Only apps, folders, ports, adapters and
/// files: never a value, never a reason.
pub fn relaunch_args(name: &str, ready: &[Ready]) -> Vec<String> {
    let mut a: Vec<String> = ["debug", "--set", &set_name(name), "--relaunch"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for r in ready {
        a.extend(["--app".into(), r.spec()]);
    }
    for r in ready {
        if let Some(e) = r.entry.as_ref().filter(|e| !e.trim().is_empty()) {
            a.extend(["--entry".into(), format!("{}={e}", set_name(&r.app))]);
        }
    }
    a
}

/// `kludge debug --set <set> --close` (Kludge 8.15.0): ends any session
/// still holding the set (one left detached when its pane went), before
/// a new Kludge pane opens with it.
pub fn close_set_args(name: &str) -> Vec<String> {
    ["debug", "--set", &set_name(name), "--close"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Kludge's exit for "the running server speaks another protocol" (its
/// one stderr line says what to run).
pub const KLUDGE_MISMATCH: i32 = 3;

/// The one line Kludge said on stderr (ANSI gone, cut to `ENDED_MAX`).
pub fn kludge_said(f: &crate::command::Failure) -> String {
    let line = match f {
        crate::command::Failure::Exit(e) => crate::sources::cli::strip_ansi(e)
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string(),
        f => f.to_string(),
    };
    line.chars().take(ENDED_MAX).collect()
}

/// A footer's text with each long absolute path cut to its last two
/// parts (`…/acme-worker/.venv`): the reason stays readable in one line;
/// the whole text is in the row's detail and the log.
pub fn short_paths(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let lead: String = word.chars().take_while(|c| "(`'\"[".contains(*c)).collect();
        let rest = &word[lead.len()..];
        let body = rest.trim_end_matches(|c: char| ")`'\"],;:.".contains(c));
        let tail = &rest[body.len()..];
        let parts: Vec<&str> = body.split('/').filter(|p| !p.is_empty()).collect();
        if (body.starts_with('/') || body.starts_with("~/")) && parts.len() > 3 {
            out.push_str(&lead);
            out.push_str("…/");
            out.push_str(&parts[parts.len() - 2..].join("/"));
            out.push_str(tail);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in s.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// One event line, as far as Pluck reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The apps debugged (`planned.apps[]` with `mode` `debug` and an
    /// adapter Kludge takes), and those debugged with another (lldb).
    Planned {
        wanted: Vec<String>,
        other: Vec<(String, String)>,
    },
    Ready(Ready),
    /// `debug_fail`: the app and Issei's reason.
    Fail {
        app: String,
        reason: String,
    },
    /// A `debug_ready` without a port: Kludge cannot attach to it.
    NoPort(String),
    /// A `debug_ready` whose adapter Kludge does not take (lldb).
    NoKludge {
        app: String,
        adapter: String,
    },
    /// `fail` (the launch could not go on): one per app that failed.
    LaunchFail(AppFail),
    /// `down`: the launch is over (`.env` files back).
    Down,
    /// `output`: a line an app printed (only its app is read).
    Output(Option<String>),
    Other,
}

/// One `fail`: the app (when Issei names one), Issei's reason, and (Issei
/// 4.2.0, optional) `tail`, the app's own last lines, masked by Issei.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppFail {
    pub app: Option<String>,
    pub reason: String,
    pub tail: Vec<String>,
}

impl AppFail {
    /// `acme-api: no venv at .venv`; the reason alone without an app.
    pub fn why(&self) -> String {
        match &self.app {
            Some(a) => format!("{a}: {}", self.reason),
            None => self.reason.clone(),
        }
    }

    /// `why` with the reason's first line cut to `REASON_SHORT` (at a
    /// word ending in its last 16 bytes when there is one, `...` marking
    /// the cut; a long path is cut where it reaches the bound).
    fn short(&self) -> String {
        let line = self.reason.lines().next().unwrap_or("").trim_end();
        let r = if line.chars().count() > REASON_SHORT {
            let keep = REASON_SHORT - 3;
            let mut cut: String = line.chars().take(keep).collect();
            if line.chars().nth(keep).is_some_and(|c| !c.is_whitespace())
                && let Some(i) = cut.rfind(char::is_whitespace)
                && i + 16 >= cut.len()
            {
                cut.truncate(i);
            }
            let cut = cut.trim_end_matches(|c: char| c.is_whitespace() || ",;:".contains(c));
            format!("{cut}...")
        } else {
            line.to_string()
        };
        match &self.app {
            Some(a) => format!("{a}: {r}"),
            None => r,
        }
    }
}

/// Why the launch failed, for the footer, the row's hint and the log:
/// one `fail` as Issei said it (`the launch failed: api: <reason>`);
/// several, each with its app, its reason cut (`2 apps failed: acme-api:
/// <reason>; api-vscode: <reason>`). The whole reasons and each app's
/// lines are in the row's detail.
pub fn launch_failed(fails: &[AppFail]) -> String {
    if let [one] = fails {
        return format!("the launch failed: {}", one.why());
    }
    let each: Vec<String> = fails.iter().map(AppFail::short).collect();
    if fails.iter().all(|f| f.app.is_some()) {
        format!("{} apps failed: {}", fails.len(), each.join("; "))
    } else {
        format!("the launch failed: {}", each.join("; "))
    }
}

/// `fail`'s `tail` as Pluck keeps it: the strings of the array (anything
/// else in it, or a `tail` that is no array, is left out), ANSI removed,
/// at most `TAIL_MAX`. Shown as they are: Issei masked them.
fn tail_lines(v: Option<serde_json::Value>) -> Vec<String> {
    let Some(serde_json::Value::Array(a)) = v else {
        return Vec::new();
    };
    let lines: Vec<String> = a
        .iter()
        .filter_map(|l| l.as_str())
        .map(|l| crate::sources::cli::strip_ansi(l).trim_end().to_string())
        .collect();
    let skip = lines.len().saturating_sub(TAIL_MAX);
    lines.into_iter().skip(skip).collect()
}

/// One line of the events file (Issei 3.0.0's contract fields only).
pub fn event(line: &str) -> Option<Event> {
    #[derive(Deserialize)]
    struct PlannedApp {
        app: String,
        #[serde(default)]
        mode: String,
        #[serde(default)]
        adapter: Option<String>,
    }
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        apps: Option<Vec<PlannedApp>>,
        #[serde(default)]
        adapter: Option<String>,
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        reason: Option<String>,
        /// Issei 6.0.0's `debug_ready.entry`.
        #[serde(default)]
        entry: Option<String>,
        /// Issei 4.2.0's `fail.tail`; read loosely, so a `tail` of
        /// another shape never loses the `fail` itself.
        #[serde(default)]
        tail: Option<serde_json::Value>,
    }
    let r: Raw = serde_json::from_str(line.trim()).ok()?;
    Some(match r.kind.as_str() {
        "planned" => {
            let (mut wanted, mut other) = (Vec::new(), Vec::new());
            for a in r.apps.unwrap_or_default() {
                match a.adapter {
                    Some(k) if a.mode == "debug" && ADAPTERS.contains(&k.as_str()) => {
                        wanted.push(a.app)
                    }
                    Some(k) if a.mode == "debug" => other.push((a.app, k)),
                    _ => {}
                }
            }
            Event::Planned { wanted, other }
        }
        "debug_ready" => {
            let app = r.app?;
            let kind = r.adapter.clone().unwrap_or_default();
            if !ADAPTERS.contains(&kind.as_str()) {
                return Some(Event::NoKludge { app, adapter: kind });
            }
            match r.port {
                Some(port) => Event::Ready(Ready {
                    app,
                    cwd: r.cwd.unwrap_or_default(),
                    port,
                    adapter: r.adapter.unwrap_or_default(),
                    entry: r.entry.filter(|e| !e.trim().is_empty()),
                }),
                None => Event::NoPort(app),
            }
        }
        "debug_fail" => Event::Fail {
            app: r.app.unwrap_or_default(),
            reason: r.reason.unwrap_or_default(),
        },
        "fail" => Event::LaunchFail(AppFail {
            app: r.app,
            reason: r.reason.unwrap_or_else(|| "failed".into()),
            tail: tail_lines(r.tail),
        }),
        "down" => Event::Down,
        "output" => Event::Output(r.app),
        _ => Event::Other,
    })
}

/// What the debug launch has heard: the apps to wait for, the ready ones,
/// the failed ones, and whether Kludge went (on the editor route: whether
/// the owner was told where to attach).
#[derive(Debug, Default)]
pub struct Heard {
    /// The apps debugged, in the order planned.
    pub wanted: Option<Vec<String>>,
    pub ready: BTreeMap<String, Ready>,
    pub failed: BTreeMap<String, String>,
    pub kludge: bool,
    /// The editor route (3.47.0): an lldb app is not said as Kludge's.
    pub editor: bool,
}

impl Heard {
    /// An app debugged with an adapter Pluck does not wait for (lldb).
    fn other(&self, app: &str, adapter: &str) -> String {
        if self.editor {
            format!("{app}: {adapter} debugger, not waited for (attach to it by its pid)")
        } else {
            format!("{app}: no debugger Kludge can attach ({adapter})")
        }
    }

    /// Take in one event; the footer line it makes, if any.
    pub fn take(&mut self, name: &str, ev: Event) -> Option<String> {
        match ev {
            Event::Planned { wanted, other } => {
                let n = wanted.len();
                self.wanted = Some(wanted);
                let mut said: Vec<String> = other.iter().map(|(a, k)| self.other(a, k)).collect();
                if n == 0 {
                    said.push(if self.editor {
                        "no app has a debugpy or node debugger".into()
                    } else {
                        "no app has a debugger Kludge attaches to".into()
                    });
                }
                (!said.is_empty()).then(|| format!("{}: {}", tab_title(name), said.join(" · ")))
            }
            Event::NoKludge { app, adapter } => Some(format!(
                "{}: {}",
                tab_title(name),
                self.other(&app, &adapter)
            )),
            Event::Ready(r) => {
                let line = format!(
                    "{}: {} ready ({} :{})",
                    tab_title(name),
                    r.app,
                    r.adapter,
                    r.port
                );
                self.ready.insert(r.app.clone(), r);
                Some(line)
            }
            Event::NoPort(app) => {
                self.failed
                    .insert(app.clone(), "its debugger has no port".into());
                Some(format!(
                    "{}: {app}: its debugger has no port",
                    tab_title(name)
                ))
            }
            Event::Fail { app, reason } => {
                let line = format!("{}: {app}: {reason}", tab_title(name));
                self.failed.insert(app, reason);
                Some(line)
            }
            Event::LaunchFail(f) => Some(format!("{}: {}", tab_title(name), f.why())),
            Event::Down | Event::Output(_) | Event::Other => None,
        }
    }

    /// The debugged apps neither ready nor failed, in the order planned
    /// (empty before `planned`).
    pub fn pending(&self) -> Vec<String> {
        self.wanted
            .iter()
            .flatten()
            .filter(|a| !self.ready.contains_key(*a) && !self.failed.contains_key(*a))
            .cloned()
            .collect()
    }

    /// `waiting for acme-worker (2 of 3 ready)`, while Kludge waits for
    /// an app; None when it waits for none.
    pub fn waiting(&self) -> Option<String> {
        let pending = self.pending();
        if self.kludge || pending.is_empty() {
            return None;
        }
        let all = self.wanted.as_ref().map_or(0, Vec::len);
        Some(format!(
            "waiting for {} ({} of {all} ready)",
            pending.join(", "),
            self.ready_list().len()
        ))
    }

    /// Whether `ev` is news for `QUIET`: anything but output, and output
    /// from an app still waited for.
    pub fn news(&self, ev: &Event) -> bool {
        match ev {
            Event::Output(app) => app.as_ref().is_some_and(|a| self.pending().contains(a)),
            _ => true,
        }
    }

    /// Every app waited for is ready or failed, and Kludge has not gone.
    pub fn settled(&self) -> bool {
        !self.kludge
            && self.wanted.as_ref().is_some_and(|w| {
                !w.is_empty()
                    && w.iter()
                        .all(|a| self.ready.contains_key(a) || self.failed.contains_key(a))
            })
    }

    /// The ready apps Kludge attaches to, in the order they were planned.
    pub fn ready_list(&self) -> Vec<Ready> {
        let Some(w) = &self.wanted else {
            return Vec::new();
        };
        w.iter()
            .filter_map(|a| self.ready.get(a).cloned())
            .collect()
    }
}

/// What the worker tells the source, as it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// The debug tab is open: its Issei pane.
    Started(ply::Started),
    /// Kludge opened (3.52.0: left of Issei; or a kept one told the new
    /// run), and, when it is not beside Issei, why (Ply refused the
    /// split: a tab of its own).
    Kludge(ply::Started, Option<String>),
    /// The editor route was taken (3.47.0): Issei's editor, by name.
    Route(String),
    /// The editor route's word once the apps settled: where to attach.
    Attach(editor::Attach),
    /// A footer line.
    Line(String),
    /// What the tab's row says while it runs (`waiting for acme-worker (2
    /// of 3 ready)`), said when it changes; None: nothing any more.
    Note(Option<String>),
    /// The launch is over (`down`, or its pane gone or a shell).
    Over,
    /// The flow ended, or stopped waiting, without Kludge (or the launch
    /// failed): why, each `fail` with its app's last lines (none when
    /// Issei said none), and whether the launch is over too.
    Failed {
        why: String,
        fails: Vec<AppFail>,
        over: bool,
    },
}

/// Lines appended to `path` since `at` (whole lines only; `partial`
/// carries the rest to the next read).
fn read_new(path: &Path, at: &mut u64, partial: &mut String) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    if f.seek(SeekFrom::Start(*at)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    *at += buf.len() as u64;
    partial.push_str(&String::from_utf8_lossy(&buf));
    let mut out = Vec::new();
    while let Some(i) = partial.find('\n') {
        let line: String = partial.drain(..=i).collect();
        if !line.trim().is_empty() {
            out.push(line);
        }
    }
    out
}

/// How the tailing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// `down` was read.
    Down,
    /// `ply ls` no longer shows the launch in its tab.
    Gone,
    /// `LONGEST` passed.
    Longest,
}

/// `120 s`, or `300 ms` under a second (a test's).
fn span(d: Duration) -> String {
    if d >= Duration::from_secs(1) {
        format!("{} s", d.as_secs())
    } else {
        format!("{} ms", d.as_millis())
    }
}

/// What a pane of `ply ls` runs is the launch: not a shell at its prompt
/// (a shell Ply put in the slot of a tab's last pane when Issei ended, or
/// any shell, `ply::is_shell`), not `ply` holding an ended pane, and not
/// idle. A process Ply could not name counts as the launch: unknown is
/// never taken for ended.
pub fn is_launch(p: &ply::Pane) -> bool {
    !(p.idle || p.process == "ply" || ply::is_shell(&p.process))
}

/// The panes of live session `issei` named `title`, as `ls` lists them.
fn debug_panes<'a>(
    sessions: &'a [ply::Session],
    title: &'a str,
) -> impl Iterator<Item = &'a ply::Pane> + 'a {
    sessions
        .iter()
        .filter(|s| s.live && s.name == SESSION)
        .flat_map(|s| s.tabs.iter().flat_map(|t| &t.panes))
        .filter(move |p| p.name == title)
}

/// The worker's state while it tails the events.
struct Tail<'a> {
    ply: &'a dyn Runner,
    log: &'a str,
    job: &'a Job,
    /// The Issei pane the debug tab's `ply run` answered with (3.52.0:
    /// Kludge or the editor goes left of it).
    pane: u64,
    /// Kludge, or Issei's editor (3.47.0).
    route: &'a Route,
    said: &'a dyn Fn(Said),
    heard: Heard,
    /// Each `fail`, in the order said (one per app: a second for an app
    /// replaces its first).
    fails: Vec<AppFail>,
    down: bool,
    /// When Issei last said something new (`Heard::news`).
    news: Instant,
    /// The waiting line said last.
    waiting: Option<String>,
    /// A failure was said.
    told: bool,
    /// Nothing planned after `QUIET` was said.
    hushed: bool,
    /// The last read, after the launch ended.
    ending: bool,
    /// Kludge 8.15.0 (3.48.0): what tells a running set an app ended
    /// (`ended_args`), a new run (`relaunch_args`), or ends a session
    /// left with the set (`close_set_args`); None for an older Kludge.
    ended_r: Option<&'a dyn Runner>,
    /// Ply opened the Kludge pane (or a kept one was told the new run).
    kludge_open: bool,
    /// The apps Kludge was told ended, once each.
    ended: BTreeSet<String>,
    /// The set's Kludge pane kept from its last run (3.48.0; 3.52.0: the
    /// new Issei split right of it, in its tab): told the new run instead
    /// of a second Kludge.
    reuse: Option<Reuse>,
    /// The Kludge pane just opened and when (its session): watched for
    /// `KLUDGE_EARLY`, so a Kludge that exits at once is said.
    watch: Option<(String, u64, Instant)>,
    /// Kludge's protocol mismatch was said (once).
    mismatch: bool,
}

impl Tail<'_> {
    /// Tell the Kludge pane's set that `app` is down, and why (3.48.0):
    /// once per app, only for an app Kludge attached to, only once its
    /// pane is open, only with Kludge 8.15.0. The reason on stdin, never
    /// in argv; the log names the app and Kludge's answer, not the reason.
    fn tell_ended(&mut self, app: &str, reason: &str) {
        let Some(r) = self.ended_r else { return };
        if !self.kludge_open
            || !self.heard.ready.contains_key(app)
            || !self.ended.insert(app.to_string())
        {
            return;
        }
        self.send_ended(r, app, reason);
    }

    /// `kludge debug --set <set> --ended <app> --reason -`, the reason on
    /// stdin; Kludge's answer logged (the app, never the reason).
    fn send_ended(&mut self, r: &dyn Runner, app: &str, reason: &str) {
        let args = ended_args(&self.job.name, app);
        let input = ended_reason(reason);
        let (code, got) = r.run_in(&args, Some(input.as_bytes()), ENDED_TIMEOUT, None);
        let title = self.title();
        match (code, got) {
            (Some(0), Ok(_)) => say!("issei: {title}: Kludge told {app} ended"),
            (Some(KLUDGE_MISMATCH), Err(f)) => self.mismatched(&kludge_said(&f)),
            (Some(1), _) => say!(
                "issei: {title}: Kludge not told {app} ended: no Kludge session has set {} open",
                set_name(&self.job.name)
            ),
            (c, Err(f)) => say!(
                "issei: {title}: Kludge not told {app} ended (exit {}): {}",
                c.map_or("-".into(), |c| c.to_string()),
                crate::sources::cli::log_line(&f.to_string())
            ),
            (c, Ok(_)) => say!(
                "issei: {title}: Kludge not told {app} ended (exit {})",
                c.map_or("-".into(), |c| c.to_string())
            ),
        }
    }

    /// I-1: the launch is over and the Kludge pane kept from the set's
    /// last run was never told this one (no debugger listened: Issei
    /// refused it at pre-flight, or it failed first). Each debugged app -
    /// the ones Issei planned, else the ones this Debug asked for - is
    /// told it ended with this run's reason (its own `fail`, else the
    /// launch's), so the pane does not show the last run as current.
    fn tell_kept(&mut self) {
        let Some(r) = self.ended_r else { return };
        // Taken when Kludge was told the new run (`relaunch`).
        let Some(re) = self.reuse.take() else { return };
        let apps: Vec<String> = match &self.heard.wanted {
            Some(w) if !w.is_empty() => w.clone(),
            _ => self.job.debugged.clone(),
        };
        let general = if self.fails.is_empty() {
            "this launch ended before its debugger listened".to_string()
        } else {
            launch_failed(&self.fails)
        };
        say!(
            "issei: {}: Kludge pane {} kept from the last run; telling its set this launch ended",
            self.title(),
            re.kludge
        );
        for app in apps {
            let reason = self
                .fails
                .iter()
                .find(|f| f.app.as_deref() == Some(app.as_str()))
                .map_or_else(|| general.clone(), |f| f.reason.clone());
            if self.ended.insert(app.clone()) {
                self.send_ended(r, &app, &reason);
            }
        }
    }

    /// Each `fail` heard so far for an app Kludge has, handed to it.
    fn tell_fails(&mut self) {
        let fails: Vec<(String, String)> = self
            .fails
            .iter()
            .filter_map(|f| f.app.clone().map(|a| (a, f.reason.clone())))
            .collect();
        for (app, reason) in fails {
            self.tell_ended(&app, &reason);
        }
    }

    /// The launch is over: every app Kludge has and was not told about
    /// is told now, its own `fail` if it had one, else that the launch
    /// ended (naming what failed, when something did).
    fn tell_rest(&mut self) {
        if !self.kludge_open || self.ended_r.is_none() {
            return;
        }
        self.tell_fails();
        let others = if self.fails.is_empty() {
            "the launch ended".to_string()
        } else {
            let each: Vec<String> = self.fails.iter().map(AppFail::why).collect();
            format!("the launch ended: {}", each.join("; "))
        };
        let rest: Vec<String> = self
            .heard
            .ready_list()
            .into_iter()
            .map(|r| r.app)
            .filter(|a| !self.ended.contains(a))
            .collect();
        for app in rest {
            self.tell_ended(&app, &others);
        }
    }
    fn title(&self) -> String {
        tab_title(&self.job.name)
    }

    /// Kludge's running server speaks another protocol (exit 3): its one
    /// line in the footer and the log, once (`kludge server restart`).
    fn mismatched(&mut self, line: &str) {
        let title = self.title();
        say!("issei: {title}: Kludge: {line}");
        if !self.mismatch {
            self.mismatch = true;
            (self.said)(Said::Line(format!("{title}: {line}")));
        }
    }

    /// Pane `pane`'s tab now (closing a tab shifts the others), else
    /// `was`: one tab number for every footer of a run.
    fn tab_now(&self, session: &str, pane: u64, ptitle: &str, was: u32) -> u32 {
        match ply::list(self.ply, self.log).map(|all| ply::pane_state(&all, session, pane, ptitle))
        {
            Ok(ply::PaneState::Running { tab } | ply::PaneState::Held { tab }) => tab,
            _ => was,
        }
    }

    /// The Kludge pane opened `KLUDGE_EARLY` ago or less is gone (or held
    /// ended): Kludge exited at once. Said once, with how to see why;
    /// the launch runs on.
    fn watch_kludge(&mut self, all: &[ply::Session]) {
        let Some((session, pane, at)) = self.watch.clone() else {
            return;
        };
        let ktitle = kludge_title(&self.job.name);
        match ply::pane_state(all, &session, pane, &ktitle) {
            ply::PaneState::Running { .. } => {
                if at.elapsed() > KLUDGE_EARLY {
                    self.watch = None;
                }
            }
            _ => {
                self.watch = None;
                self.kludge_open = false;
                let by_hand = format!(
                    "cd {} && {} debug --set {}",
                    crate::terminal::shell_quote(&self.job.cwd.to_string_lossy()),
                    crate::terminal::shell_quote(&self.job.kludge.to_string_lossy()),
                    set_name(&self.job.name)
                );
                let line = format!(
                    "{}: kludge exited at once (its pane closed {} after it opened); to see why, run in a terminal: {by_hand}",
                    self.title(),
                    span(at.elapsed())
                );
                say!("issei: {line}");
                (self.said)(Said::Line(line));
            }
        }
    }

    /// The kept Kludge pane told the new run (`relaunch_args`): true when
    /// it took it; false when a new Kludge pane is to open instead (its
    /// pane stale: closed first). A protocol mismatch is said and true
    /// returned: no Kludge pane opens.
    fn relaunch(&mut self, re: Reuse, r: &dyn Runner, ready: &[Ready]) -> bool {
        let title = self.title();
        let ktitle = kludge_title(&self.job.name);
        let set = set_name(&self.job.name);
        let (code, got) = r.run_in(
            &relaunch_args(&self.job.name, ready),
            None,
            ENDED_TIMEOUT,
            None,
        );
        let why = match (code, got) {
            (Some(0), Ok(_)) => {
                say!(
                    "issei: {title}: Kludge pane {} kept; its set {set} told the new run",
                    re.kludge
                );
                self.kludge_open = true;
                // The new Issei pane beside it took the focus: Kludge's
                // pane is gone to (where the debugging is; 3.50.0: its own
                // tab). A refusal (an older Ply) is logged only
                // (`ply::focus` logs it).
                let _ = ply::focus(self.ply, self.log, SESSION, re.kludge, &ktitle);
                let tab = self.tab_now(SESSION, re.kludge, &ktitle, re.tab);
                (self.said)(Said::Kludge(
                    ply::Started {
                        pane: re.kludge,
                        session: SESSION.into(),
                        tab,
                    },
                    None,
                ));
                self.tell_fails();
                return true;
            }
            (Some(KLUDGE_MISMATCH), Err(f)) => {
                self.mismatched(&kludge_said(&f));
                return true;
            }
            (Some(1), _) => format!("no Kludge session has set {set} open"),
            (c, Err(f)) => format!(
                "exit {}: {}",
                c.map_or("-".into(), |c| c.to_string()),
                crate::sources::cli::log_line(&f.to_string())
            ),
            (c, Ok(_)) => format!("exit {}", c.map_or("-".into(), |c| c.to_string())),
        };
        say!(
            "issei: {title}: Kludge pane {} not told the new run ({why}); closing it and opening Kludge again",
            re.kludge
        );
        ply::close(self.ply, self.log, SESSION, re.kludge, &ktitle, true);
        false
    }

    /// Before a new Kludge pane opens with the set (Kludge 8.15.0): any
    /// session still holding it (left detached when its pane went) is
    /// ended. False when Kludge's server speaks another protocol (said;
    /// no Kludge pane opens).
    fn close_set(&mut self, r: &dyn Runner) -> bool {
        let title = self.title();
        let set = set_name(&self.job.name);
        let (code, got) = r.run_in(&close_set_args(&self.job.name), None, ENDED_TIMEOUT, None);
        match (code, got) {
            (Some(0), Ok(_)) => {
                say!("issei: {title}: ended the Kludge session left with set {set}")
            }
            (Some(1), _) => {}
            (Some(KLUDGE_MISMATCH), Err(f)) => {
                self.mismatched(&kludge_said(&f));
                return false;
            }
            (c, got) => say!(
                "issei: {title}: kludge debug --set {set} --close: exit {}{}",
                c.map_or("-".into(), |c| c.to_string()),
                got.err()
                    .map(|f| format!(": {}", crate::sources::cli::log_line(&f.to_string())))
                    .unwrap_or_default()
            ),
        }
        true
    }

    /// Take in the lines read.
    fn lines(&mut self, lines: Vec<String>) {
        for line in lines {
            let Some(ev) = event(&line) else { continue };
            if self.heard.news(&ev) {
                self.news = Instant::now();
            }
            // A `fail` once Kludge is attached: its set is told (3.48.0).
            let told = match &ev {
                Event::LaunchFail(AppFail {
                    app: Some(a),
                    reason,
                    ..
                }) => Some((a.clone(), reason.clone())),
                _ => None,
            };
            match &ev {
                Event::Down => self.down = true,
                Event::LaunchFail(f) => {
                    match self
                        .fails
                        .iter_mut()
                        .find(|g| g.app.is_some() && g.app == f.app)
                    {
                        Some(g) => *g = f.clone(),
                        None => self.fails.push(f.clone()),
                    }
                }
                _ => {}
            }
            // The footer's line: a long path cut, the log has it whole.
            if let Some(l) = self.heard.take(&self.job.name, ev) {
                let short = short_paths(&l);
                if short != l {
                    say!("issei: {l}");
                }
                (self.said)(Said::Line(short));
            }
            if let Some((app, reason)) = told {
                self.tell_ended(&app, &reason);
            }
            // Not once the launch is gone: Kludge for no launch.
            if self.heard.settled() && !self.ending {
                self.went();
            }
        }
        let w = self.heard.waiting();
        if !self.down && !self.ending && w != self.waiting {
            if let Some(w) = &w {
                say!("issei: {}: {w}", self.title());
            }
            (self.said)(Said::Note(w.clone()));
            self.waiting = w;
        }
    }

    /// The apps settled (or `QUIET` gave up on some): the route's step,
    /// once.
    fn went(&mut self) {
        let route = self.route;
        match route {
            Route::Kludge => self.kludge(),
            Route::Editor(ed) => self.attach(ed),
        }
    }

    /// The editor route (3.47.0, module docs): no Kludge; Issei's attach
    /// configurations by project, the editor opened at each project's
    /// root once (when Issei's settings say so), and the owner told where
    /// each debugger listens. None ready is a failure, as for Kludge.
    fn attach(&mut self, ed: &EditorJob) {
        self.heard.kludge = true;
        let ready = self.heard.ready_list();
        let missing: Vec<(String, String)> = self
            .heard
            .wanted
            .iter()
            .flatten()
            .filter(|a| !self.heard.ready.contains_key(*a))
            .map(|a| {
                let why = self.heard.failed.get(a).cloned();
                (a.clone(), why.unwrap_or_else(|| "not ready".into()))
            })
            .collect();
        if ready.is_empty() {
            let why: Vec<String> = missing.iter().map(|(a, r)| format!("{a}: {r}")).collect();
            let why = if why.is_empty() {
                "nothing to attach to: no debugger is listening".to_string()
            } else {
                format!(
                    "nothing to attach to: no debugger is listening ({})",
                    why.join("; ")
                )
            };
            self.failed(why, Vec::new(), false);
            return;
        }
        let title = self.title();
        // The projects, in the order their apps were planned.
        let mut slugs: Vec<String> = Vec::new();
        for r in &ready {
            if let Some(s) = ed.slug_of(&r.app)
                && !slugs.contains(&s)
            {
                slugs.push(s);
            }
        }
        let mut asked = BTreeMap::new();
        for slug in &slugs {
            let args = editor::attach_args(slug);
            let got = super::call(&*ed.issei, &args, super::LIST_TIMEOUT)
                .map_err(|e| {
                    if e == parse::NEEDS_NEWER || crate::sources::cli::needs_newer(&e) {
                        editor::NO_ATTACH_VERB.to_string()
                    } else {
                        e
                    }
                })
                .and_then(|t| editor::attach_configs(&t));
            match &got {
                Ok(list) => say!(
                    "issei: {title}: attach configurations of {slug}: {}",
                    list.len()
                ),
                Err(e) => say!(
                    "issei: {title}: no attach configurations of {slug} ({}); the ports from its events",
                    e.lines().next().unwrap_or("")
                ),
            }
            asked.insert(slug.clone(), got);
        }
        let mut opened = Vec::new();
        // 3.48.0: a terminal editor goes where Kludge would (3.50.0: a
        // tab of its own); its pane from the last run is kept.
        let pane = ed.editor.in_pane().then(|| self.editor_pane(ed));
        if ed.editor.opens() {
            for slug in &slugs {
                let Some(root) = ed.roots.get(slug) else {
                    say!("issei: {title}: {slug} has no root to open the editor at");
                    continue;
                };
                if opened.iter().any(|(r, _)| r == root) {
                    continue;
                }
                let argv = ed.editor.open_argv(root);
                let how = match (ed.open)(&argv, root) {
                    Ok(()) => {
                        say!(
                            "issei: {title}: opened {} in {}",
                            crate::terminal::shell_line(&argv),
                            root.display()
                        );
                        Ok(argv)
                    }
                    Err(e) => {
                        say!("issei: {title}: {} not opened: {e}", argv[0]);
                        Err(e)
                    }
                };
                opened.push((root.clone(), how));
            }
        }
        let told = editor::tell(ed, &ready, &asked, &missing, &opened, pane.as_ref());
        say!("issei: {title}: {}", told.said);
        (self.said)(Said::Attach(told));
    }

    /// The terminal editor's pane (3.48.0): the last run's kept
    /// (`reuse`), else opened at the root left of Issei (3.52.0; a tab of
    /// its own when Ply refuses the split).
    fn editor_pane(&mut self, ed: &EditorJob) -> editor::InPane {
        let title = self.title();
        if let Some(re) = self.reuse.take() {
            say!("issei: {title}: editor pane {} kept", re.kludge);
            return editor::InPane::Kept;
        }
        let argv = ed.editor.open_argv(&self.job.cwd);
        let job = self.job;
        let args = |side| editor_args(job, side, &argv);
        match open_side(
            self.ply,
            self.log,
            job,
            self.pane,
            &args,
            "the editor beside Issei",
        ) {
            Ok((st, None)) => {
                say!(
                    "issei: {title}: {} opened left of Issei (pane {})",
                    crate::terminal::shell_line(&argv),
                    st.pane
                );
                editor::InPane::Opened(argv)
            }
            Ok((st, Some(why))) => {
                say!(
                    "issei: {title}: {} opened in a tab of its own (pane {}): {why}",
                    crate::terminal::shell_line(&argv),
                    st.pane
                );
                editor::InPane::OpenedTab(argv, why)
            }
            Err(e) => {
                say!("issei: {title}: {} not opened: {e}", argv[0]);
                editor::InPane::Failed(e)
            }
        }
    }

    /// Kludge, once, with the ready apps; none ready is a failure.
    fn kludge(&mut self) {
        self.heard.kludge = true;
        let ready = self.heard.ready_list();
        if ready.is_empty() {
            let why: Vec<String> = self
                .heard
                .failed
                .iter()
                .map(|(a, r)| format!("{a}: {r}"))
                .collect();
            let why = if why.is_empty() {
                "Kludge not opened: no debugger is listening".to_string()
            } else {
                format!(
                    "Kludge not opened: no debugger is listening ({})",
                    why.join("; ")
                )
            };
            self.failed(why, Vec::new(), false);
            return;
        }
        // 3.48.0: one Kludge pane per set. A kept one is told the new
        // run; a session left holding the set is ended before a new pane.
        if let Some(r) = self.ended_r {
            if let Some(re) = self.reuse.take()
                && self.relaunch(re, r, &ready)
            {
                return;
            }
            if !self.close_set(r) {
                return;
            }
        }
        let job = self.job;
        let args = |side| kludge_args(job, side, &ready);
        match open_side(
            self.ply,
            self.log,
            job,
            self.pane,
            &args,
            "Kludge beside Issei",
        ) {
            Ok((k, instead)) => {
                self.kludge_open = true;
                self.watch = Some((k.session.clone(), k.pane, Instant::now()));
                (self.said)(Said::Kludge(k, instead));
                // An app that failed in the same read, before Kludge went.
                self.tell_fails();
            }
            Err(e) => self.failed(
                format!("Kludge not opened: Ply did not open it: {e}"),
                Vec::new(),
                false,
            ),
        }
    }

    /// `QUIET` passed with nothing new: the apps still waited for are
    /// named and resolved as never reported, and Kludge goes with the
    /// ready ones (or none ready is said as a failure).
    fn give_up(&mut self, quiet: Duration) {
        let after = span(quiet);
        // Nothing planned yet (Issei's pre-flight, or a question in its
        // pane): said once, and the tailing goes on.
        if self.heard.wanted.is_none() && !self.down && !self.hushed {
            self.hushed = true;
            let w = format!("nothing from Issei in {after}; look at its tab");
            say!("issei: {}: {w}", self.title());
            (self.said)(Said::Note(Some(w.clone())));
            self.waiting = Some(w);
            return;
        }
        let pending = self.heard.pending();
        if self.heard.kludge || self.down || pending.is_empty() {
            return;
        }
        for a in &pending {
            self.heard
                .failed
                .insert(a.clone(), format!("never reported in {after}"));
        }
        let names = pending.join(", ");
        let line = format!(
            "{}: stopped waiting: {names} never reported in {after}",
            self.title()
        );
        say!("issei: {line}");
        (self.said)(Said::Line(line));
        self.waiting = None;
        let some = !self.heard.ready_list().is_empty();
        self.went();
        // The editor route said the apps not ready in its own words.
        if some && !self.told && matches!(self.route, Route::Kludge) {
            (self.said)(Said::Note(Some(format!(
                "Kludge without {names} (never reported)"
            ))));
        }
    }

    /// Say why the flow failed: the footer, the row, the log (the
    /// number of lines, never the lines).
    fn failed(&mut self, why: String, fails: Vec<AppFail>, over: bool) {
        self.told = true;
        let n: usize = fails.iter().map(|f| f.tail.len()).sum();
        let lines = match (fails.len(), n) {
            (_, 0) => String::new(),
            (1, 1) => " (its last line is in the row's details)".into(),
            (1, n) => format!(" (its last {n} lines are in the row's details)"),
            _ => format!(" ({n} lines of theirs are in the row's details)"),
        };
        say!("issei: {}: {why}{lines}", self.title());
        (self.said)(Said::Failed { why, fails, over });
    }

    /// The launch is over (or let go): what is left to say. A `fail` is
    /// always said; an end with Kludge never opened and nothing said
    /// why tells the owner how to see it (the command, run by hand).
    fn end(&mut self, how: End) {
        let how = if self.down { End::Down } else { how };
        let title = self.title();
        match how {
            End::Down => say!("issei: {title}: the launch is over"),
            End::Gone => say!("issei: {title}: its tab is gone"),
            End::Longest => say!(
                "issei: {title}: let go after {} h",
                LONGEST.as_secs() / 3600
            ),
        }
        if how != End::Longest {
            (self.said)(Said::Over);
            // Kludge stops waiting for apps that will not come back.
            self.tell_rest();
            self.tell_kept();
        }
        if !self.fails.is_empty() {
            let fails = std::mem::take(&mut self.fails);
            self.failed(launch_failed(&fails), fails, true);
            return;
        }
        if self.heard.kludge || self.told || how == End::Longest {
            return;
        }
        let pending = self.heard.pending();
        let before = if how == End::Down && !pending.is_empty() {
            format!(" before {} reported ready,", pending.join(", "))
        } else {
            String::new()
        };
        self.failed(
            format!(
                "the launch ended{before} without saying why; run it in a terminal: {}",
                self.job.by_hand
            ),
            Vec::new(),
            true,
        );
    }
}

/// The worker (module docs): opens the tab, closes the panes of its
/// name with no launch in them (`leftovers`), tails the events, opens
/// Kludge once, says what it waits for and stops waiting after `quiet` with nothing
/// new, says why when the flow ends without Kludge, and removes the
/// events file when the launch ends, once read to the end. `alive`: how
/// often `ply ls` is asked whether the launch is still in its tab.
/// `said` reports each step. Blocking for the launch's life; its own
/// thread. The Kludge route; the source runs `run_routed`.
#[cfg(test)]
pub fn run(
    ply: &dyn Runner,
    log: &str,
    job: &Job,
    alive: Duration,
    quiet: Duration,
    said: &dyn Fn(Said),
) {
    run_routed(ply, log, job, &Route::Kludge, None, alive, quiet, said);
}

/// [`run`] on `route` (3.47.0): on the editor route, `Said::Route` once
/// the tab is open, and `Said::Attach` where Kludge would open. `ended`
/// (3.48.0, Kludge 8.15.0): Kludge, to tell its open set which apps
/// ended and why (`Tail::tell_ended`); None: it is not told.
#[allow(clippy::too_many_arguments)]
pub fn run_routed(
    ply: &dyn Runner,
    log: &str,
    job: &Job,
    route: &Route,
    ended: Option<&dyn Runner>,
    alive: Duration,
    quiet: Duration,
    said: &dyn Fn(Said),
) {
    let title = tab_title(&job.name);
    let ktitle = kludge_title(&job.name);
    let ended_r = ended.filter(|_| job.kludge_new && matches!(route, Route::Kludge));
    // 3.48.0: a set has one Kludge pane. Kludge 8.15.0 keeps the one of
    // the set's last run: Issei opens in a new tab (its kept Issei pane
    // closed once it is open) and Kludge is told the new run once the
    // apps are ready (`Tail::relaunch`).
    // The pane a new run may keep: Kludge's (Kludge 8.15.0
    // is told the new run) or a terminal editor's (3.48.0: it attaches to
    // nothing, so it simply stays).
    let left = match route {
        Route::Kludge => ended_r.map(|_| ktitle.clone()),
        Route::Editor(ed) if ed.editor.in_pane() => Some(editor_title(&job.name)),
        Route::Editor(_) => None,
    };
    let listed = ply::list(ply, log).ok();
    let mut reuse = left
        .as_deref()
        .zip(listed.as_ref())
        .and_then(|(lt, all)| reusable_left(all, &job.name, lt));
    let lt = left.clone().unwrap_or_else(|| ktitle.clone());
    let kind = lt.split(':').next().unwrap_or("left").to_string();
    // 3.52.0 (as 3.48.0): the kept pane's tab takes the new launch, right
    // of it, so the tab is Kludge left and Issei right again. Its ended
    // Issei pane (held by `--keep`) is closed first, so the tab holds the
    // kept pane alone when Issei goes in.
    let mut closed: Vec<u64> = Vec::new();
    if let Some(Reuse {
        kludge,
        kept: Some(p),
        ..
    }) = reuse
    {
        say!(
            "issei: {title}: closing the ended run's pane {p}; Issei goes right of its {kind} pane {kludge}"
        );
        ply::close(ply, log, SESSION, p, &title, true);
        closed.push(p);
    }
    // A kept pane Ply would not split (gone meanwhile, floating): closed
    // once the new tab is open, a new one opens beside the new Issei.
    let mut drop_kept: Option<u64> = None;
    let opened = match reuse {
        Some(re) => {
            say!(
                "issei: {title}: keeping the {kind} pane {} of the last run; Issei goes right of it",
                re.kludge
            );
            match ply::run_given_or_refused(
                ply,
                log,
                &split_beside(job, re.kludge, &lt),
                &job.env,
                "the debug tab, beside the kept pane",
            ) {
                Ok(s) => Ok(s),
                Err((true, e)) => {
                    say!(
                        "issei: {title}: Issei not opened beside pane {} ({}); a new tab, and a new {kind} pane beside it",
                        re.kludge,
                        crate::sources::cli::log_line(&e)
                    );
                    reuse = None;
                    drop_kept = Some(re.kludge);
                    ply::run_given(ply, log, &tab_args(job), &job.env, "the debug tab")
                }
                Err((false, e)) => Err(e),
            }
        }
        None => ply::run_given(ply, log, &tab_args(job), &job.env, "the debug tab"),
    };
    let mut started = match opened {
        Ok(s) => s,
        Err(e) => {
            crate::outside::remove(&job.events);
            said(Said::Line(format!("{title}: Ply did not open it: {e}")));
            return;
        }
    };
    // The new tab is open: any other pane of its name with no launch in
    // it goes, so one tab is left. Read now, not before the run: a saved
    // session is listed not live until `ply run` revives it, its tab 0 a
    // shell under this name. Closed after, never before: a leftover may
    // be its session's last pane. Then any other Kludge pane of the set
    // (3.48.0): one not reused (an older Kludge, or not running Kludge)
    // goes before the new one opens. 3.52.0: and a Kludge or editor pane
    // of the name in a 3.50.0 tab of its own (`old_side_tabs`): the new
    // one opens beside Issei.
    let keep = reuse.map(|r| r.kludge);
    if let Some(k) = drop_kept {
        say!("issei: {title}: closing the kept {kind} pane {k}; a new one opens beside Issei");
        ply::close(ply, log, SESSION, k, &lt, true);
        closed.push(k);
    }
    if let Ok(all) = ply::list(ply, log) {
        // The reused pane is never closed, nor named a stray.
        let mut paired: Vec<u64> = keep.into_iter().chain(closed.clone()).collect();
        let gone_first = closed.clone();
        for (p, side) in leftovers_with_kludge(&all, &job.name, started.pane, keep)
            .into_iter()
            .filter(|(p, _)| !gone_first.contains(p))
        {
            match side {
                Some((k, kt)) => {
                    say!(
                        "issei: {title}: pane {p} has this tab's name but no launch in it; closing it and the {kt} pane beside it (pane {k})"
                    );
                    paired.push(k);
                    ply::close(ply, log, SESSION, k, &kt, true);
                    closed.push(k);
                }
                None => say!(
                    "issei: {title}: pane {p} has this tab's name but no launch in it; closing it"
                ),
            }
            ply::close(ply, log, SESSION, p, &title, true);
            closed.push(p);
        }
        for (k, kt) in old_side_tabs(&all, &job.name, started.pane) {
            if paired.contains(&k) {
                continue;
            }
            say!(
                "issei: {title}: pane {k} ({kt}) is in a tab of its own (Pluck 3.50); closing it, a new one opens beside Issei"
            );
            ply::close(ply, log, SESSION, k, &kt, true);
            paired.push(k);
            closed.push(k);
        }
        for k in stray_kludges(&all, &job.name, started.pane, &paired) {
            say!("issei: {title}: Kludge pane {k} of this set is no one's; closing it");
            ply::close(ply, log, SESSION, k, &ktitle, true);
            closed.push(k);
        }
    }
    // One tab number for every footer of the run: where the tab is now
    // that the old ones are closed (closing a tab shifts the later ones).
    // G-1: a listing that still holds a closed pane (Ply not done closing
    // it yet) is counted as it will be: each tab before ours left with
    // nothing but closed panes goes. Else Kludge, opened later, named
    // another tab than this footer.
    if !closed.is_empty()
        && let Ok(all) = ply::list(ply, log)
        && let ply::PaneState::Running { tab } | ply::PaneState::Held { tab } =
            ply::pane_state(&all, &started.session, started.pane, &title)
    {
        started.tab = tab_after_closing(&all, &started.session, tab, &closed);
    }
    said(Said::Started(started.clone()));
    if let Route::Editor(ed) = route {
        said(Said::Route(ed.editor.name()));
    }
    let mut t = Tail {
        ply,
        log,
        job,
        pane: started.pane,
        route,
        said,
        heard: Heard {
            editor: matches!(route, Route::Editor(_)),
            ..Heard::default()
        },
        fails: Vec::new(),
        down: false,
        news: Instant::now(),
        waiting: None,
        told: false,
        hushed: false,
        ending: false,
        ended_r,
        kludge_open: false,
        ended: BTreeSet::new(),
        reuse,
        watch: None,
        mismatch: false,
    };
    let (mut at, mut partial) = (0u64, String::new());
    let since = Instant::now();
    let mut asked = Instant::now();
    let how = loop {
        t.lines(read_new(&job.events, &mut at, &mut partial));
        if t.down {
            break End::Down;
        }
        if t.news.elapsed() >= quiet {
            t.give_up(quiet);
        }
        if since.elapsed() > LONGEST {
            break End::Longest;
        }
        if asked.elapsed() >= alive {
            asked = Instant::now();
            // The launch, by its pane's name in the debug session (its id
            // is read again each time, never kept), and only while that
            // pane runs it: a shell in its slot means it ended.
            if let Ok(all) = ply::list(ply, log) {
                if !debug_panes(&all, &title).any(is_launch) {
                    break End::Gone;
                }
                t.watch_kludge(&all);
            }
        }
        std::thread::sleep(TAIL);
    };
    // Read to the end before the file goes: a `fail` or `down` written
    // just before Issei exited.
    t.ending = true;
    t.lines(read_new(&job.events, &mut at, &mut partial));
    t.end(how);
    crate::outside::remove(&job.events);
}

/// What `ply ls` has of the debug tab for a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// Its launch runs in this pane: go to it.
    Running(u64),
    /// A pane of that name whose launch has ended (a shell Ply left in
    /// the slot): a new launch starts, and this pane is closed.
    Leftover(u64),
    None,
}

/// The debug tab for `name` in `ply ls` (its Issei pane, `is_launch`).
pub fn found(sessions: &[ply::Session], name: &str) -> Found {
    found_titled(sessions, &tab_title(name))
}

/// The tab titled `title` in session `issei` (3.49.0: a Run's, a Sync's
/// too), by the pane of that name: running it, or ended.
pub fn found_titled(sessions: &[ply::Session], title: &str) -> Found {
    let mut left = None;
    for p in debug_panes(sessions, title) {
        if is_launch(p) {
            return Found::Running(p.id);
        }
        left.get_or_insert(p.id);
    }
    left.map_or(Found::None, Found::Leftover)
}

/// How many tabs live session `issei` has (E-1(b): a new one is appended
/// after them).
#[cfg(test)]
pub fn debug_tabs(sessions: &[ply::Session]) -> usize {
    sessions
        .iter()
        .filter(|s| s.live && s.name == SESSION)
        .map(|s| s.tabs.len())
        .sum()
}

/// Tab `tab` of `session` once the panes `closed` are gone (G-1): every
/// tab before it whose panes are all in `closed` goes, shifting it left.
/// A listing taken after Ply finished closing has no such tab, and `tab`
/// is kept as it is.
pub fn tab_after_closing(
    sessions: &[ply::Session],
    session: &str,
    tab: u32,
    closed: &[u64],
) -> u32 {
    let gone = sessions
        .iter()
        .filter(|s| s.live && s.name == session)
        .flat_map(|s| &s.tabs)
        .filter(|t| {
            t.index < tab && !t.panes.is_empty() && t.panes.iter().all(|p| closed.contains(&p.id))
        })
        .count() as u32;
    tab.saturating_sub(gone)
}

/// Whether Issei pane `issei` (listed in live session `issei`) runs with
/// no Kludge or editor pane of `name` (`kludge: <name>`, `editor:
/// <name>`) anywhere in the session: it was closed by hand while the run
/// goes on (E-1(a)). 3.50.0: that pane has a tab of its own, so the whole
/// session is looked at, not Issei's tab. False when the pane is not
/// listed.
pub fn left_closed(sessions: &[ply::Session], name: &str, issei: u64) -> bool {
    let lefts = [kludge_title(name), editor_title(name)];
    let mut panes = sessions
        .iter()
        .filter(|s| s.live && s.name == SESSION)
        .flat_map(|s| &s.tabs)
        .flat_map(|t| &t.panes);
    let listed = panes.clone().any(|p| p.id == issei);
    listed && !panes.any(|p| lefts.contains(&p.name))
}

/// The Kludge or editor pane of a running `name` (3.50.0, in its own
/// tab): what a Debug of a target that runs goes to, the debugging being
/// there. None when there is none running.
pub fn side_pane(sessions: &[ply::Session], name: &str) -> Option<(u64, String)> {
    let lefts = [kludge_title(name), editor_title(name)];
    sessions
        .iter()
        .filter(|s| s.live && s.name == SESSION)
        .flat_map(|s| &s.tabs)
        .flat_map(|t| &t.panes)
        .find(|p| lefts.contains(&p.name) && is_launch(p))
        .map(|p| (p.id, p.name.clone()))
}

/// `ply run issei --split left --size 65% --at <Issei pane> … --title
/// "kludge: <name>" -- kludge debug --set <set> --join` (E-1(a), Kludge
/// 8.15.0): the Kludge pane of a running set put back after it was closed
/// by hand, left of Issei again (3.52.0; `Side::Tab`, a tab of its own as
/// in 3.50.0, when Ply refuses the split). `--join` attaches to the set's
/// session (its debuggers and breakpoints as they are), or opens the set
/// when no session holds it.
pub fn join_args(job: &Job, side: Side) -> Vec<String> {
    let mut a = side_args(job, side, &kludge_title(&job.name), &kludge_tab(&job.name));
    a.push(job.kludge.to_string_lossy().into_owned());
    a.extend([
        "debug".into(),
        "--set".into(),
        set_name(&job.name),
        "--join".into(),
    ]);
    a
}

/// What E-1(a) put back beside a running launch: the pane and its
/// title (focused), and the footer's line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reopened {
    pub pane: Option<(u64, String)>,
    pub line: Option<String>,
}

/// The running launch in Issei pane `pane` lost its Kludge or editor
/// pane (closed by hand, `left_closed`): put it back on `route`, left of
/// Issei, 65 % (3.52.0; a tab of its own, as 3.50.0 did, when Ply refuses
/// the split).
/// Kludge: `join_args` (Kludge 8.15.0; an older one cannot join a
/// session and is said so). A terminal editor: `editor_args` in the
/// project's root. A GUI editor: no pane (it never had one). `check`:
/// how long after Ply opened it the pane must still run, else it exited
/// at once (Kludge refused the join) and that is said instead.
pub fn reopen_left(
    ply: &dyn Runner,
    log: &str,
    job: &Job,
    pane: u64,
    route: &Route,
    check: Duration,
) -> Reopened {
    let title = tab_title(&job.name);
    let argv = match route {
        Route::Editor(ed) if ed.editor.in_pane() => ed.editor.open_argv(&job.cwd),
        _ => Vec::new(),
    };
    let kludge = |side| join_args(job, side);
    let editor = |side| editor_args(job, side, &argv);
    let (args, ltitle, what): (&dyn Fn(Side) -> Vec<String>, String, &str) = match route {
        Route::Kludge if !job.kludge_new => {
            say!("issei: {title}: its Kludge pane was closed; this Kludge cannot join its session");
            return Reopened {
                pane: None,
                line: Some(format!(
                    "{}: closed; Kludge 8.15 or later puts it back (this one: kludge --list, then kludge --attach <id> in a terminal)",
                    kludge_title(&job.name)
                )),
            };
        }
        Route::Kludge => (&kludge, kludge_title(&job.name), "Kludge"),
        Route::Editor(ed) if ed.editor.in_pane() => {
            (&editor, editor_title(&job.name), "the editor")
        }
        Route::Editor(_) => {
            return Reopened {
                pane: None,
                line: None,
            };
        }
    };
    let (st, instead) = match open_side(ply, log, job, pane, args, "its pane again") {
        Ok(got) => got,
        Err(e) => {
            say!("issei: {title}: {what} not put back: {e}");
            return Reopened {
                pane: None,
                line: Some(format!("{ltitle}: not put back: {e}")),
            };
        }
    };
    let args = args(if instead.is_some() {
        Side::Tab
    } else {
        Side::Beside(pane)
    });
    match &instead {
        None => say!(
            "issei: {title}: {what}'s pane was closed; {what} put back left of Issei (pane {}; Issei runs in pane {pane})",
            st.pane
        ),
        Some(why) => say!(
            "issei: {title}: {what}'s pane was closed; {what} put back in a tab of its own (pane {}; Issei runs in pane {pane}): {why}",
            st.pane
        ),
    }
    if !check.is_zero() {
        std::thread::sleep(check);
    }
    let gone = ply::list(ply, log).is_ok_and(|all| {
        !matches!(
            ply::pane_state(&all, &st.session, st.pane, &ltitle),
            ply::PaneState::Running { .. }
        )
    });
    if gone {
        let by_hand = format!(
            "cd {} && {}",
            crate::terminal::shell_quote(&job.cwd.to_string_lossy()),
            crate::terminal::shell_line(
                &args[args.iter().position(|a| a == "--").map_or(0, |i| i + 1)..]
            )
        );
        say!("issei: {title}: {what} put back exited at once");
        return Reopened {
            pane: None,
            line: Some(format!(
                "{ltitle}: exited at once; to see why, run in a terminal: {by_hand}"
            )),
        };
    }
    Reopened {
        pane: Some((st.pane, ltitle.clone())),
        line: Some(match instead {
            None => format!("{ltitle}: put back left of Issei (tab {})", st.tab + 1),
            Some(why) => format!(
                "{ltitle}: put back in a tab of its own, {why} (tab {})",
                st.tab + 1
            ),
        }),
    }
}

/// The panes to close once the launch's tab is open (`opened`, `ply
/// run`'s answer): every other pane of live session `issei` named
/// `title` that is no launch (`is_launch`). Covers a shell left in a
/// live session's last slot and the tab 0 Ply brings back with a saved
/// session (`ply run --new` revives it: a fresh shell under the old
/// name). Never the pane just opened, a pane of another name, or one
/// whose process Ply could not name.
pub fn leftovers(sessions: &[ply::Session], title: &str, opened: u64) -> Vec<u64> {
    debug_panes(sessions, title)
        .filter(|p| p.id != opened && !is_launch(p))
        .map(|p| p.id)
        .collect()
}

/// `leftovers` of `name`'s debug tab (`opened` the new one), each with
/// the Kludge or editor pane in its tab (`kludge: <name>`, `editor:
/// <name>`; 3.48.0 to 3.49.0 put them beside Issei), when there is one:
/// the old tab goes whole, so a new Debug replaces it. Issei's pane is
/// kept (`--keep`) once Issei ends, so such an old tab still has both; a
/// Kludge left there would hold the same debug set as the new one. Pane
/// `keep` (the one reused, `reusable_left`) is never named: it stays,
/// alone in its tab. A tab's side pane goes with the first leftover of
/// that tab only; one in a tab with no leftover is never named (3.50.0:
/// Kludge's own tab).
pub fn leftovers_with_kludge(
    sessions: &[ply::Session],
    name: &str,
    opened: u64,
    keep: Option<u64>,
) -> Vec<(u64, Option<(u64, String)>)> {
    let title = tab_title(name);
    let sides = [kludge_title(name), editor_title(name)];
    let gone = leftovers(sessions, &title, opened);
    let mut out = Vec::new();
    let mut paired: Vec<u64> = Vec::new();
    for s in sessions.iter().filter(|s| s.live && s.name == SESSION) {
        for t in &s.tabs {
            let mut kludge = t
                .panes
                .iter()
                .find(|p| sides.contains(&p.name) && p.id != opened && Some(p.id) != keep)
                .map(|p| (p.id, p.name.clone()));
            // The new tab's own panes are never closed.
            if t.panes.iter().any(|p| p.id == opened) {
                kludge = None;
            }
            for p in t.panes.iter().filter(|p| gone.contains(&p.id)) {
                let k = kludge.take().filter(|(k, _)| !paired.contains(k));
                if let Some((k, _)) = &k {
                    paired.push(*k);
                }
                out.push((p.id, k));
            }
        }
    }
    out
}

/// A Kludge pane of a set's earlier run, kept for the next Debug of it
/// (3.48.0): the user's open files and breakpoints stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reuse {
    /// The `kludge: <name>` pane.
    pub kludge: u64,
    /// Its tab, from 0, as `ls` said before the new launch.
    pub tab: u32,
    /// The kept Issei pane of the ended run beside it, if any: closed
    /// before the new Issei pane opens there.
    pub kept: Option<u64>,
}

/// Whether the tab holds a running launch titled `title`.
fn runs_launch(t: &ply::Tab, title: &str) -> bool {
    t.panes.iter().any(|p| p.name == title && is_launch(p))
}

/// The Kludge pane a new Debug of `name` reuses (3.48.0): a `kludge:
/// <name>` pane of live session `issei` that runs Kludge (`is_launch`),
/// in a tab running no launch of that name. One beside a kept Issei
/// pane (the run ended by itself) first, else the first listed (the
/// Issei pane was stopped and is gone).
#[cfg(test)]
pub fn reusable(sessions: &[ply::Session], name: &str) -> Option<Reuse> {
    reusable_left(sessions, name, &kludge_title(name))
}

/// `reusable` for a left pane titled `ktitle`: Kludge's, or a terminal
/// editor's (`editor_title`, 3.48.0); `Reuse::kludge` is that pane.
pub fn reusable_left(sessions: &[ply::Session], name: &str, ktitle: &str) -> Option<Reuse> {
    let title = tab_title(name);
    // 3.50.0: the pane has a tab of its own, so "a tab running no launch"
    // no longer tells: a launch of the name running anywhere holds it.
    if debug_panes(sessions, &title).any(is_launch) {
        return None;
    }
    // 3.52.0: a pane in a tab of its own (Pluck 3.50.0, or a split Ply
    // refused) is not reused: Issei split into it would be a tab named
    // for Kludge. It is closed (`old_side_tabs`), and a new one opens.
    let own = [kludge_tab(name), editor_tab(name)];
    let mut first = None;
    for s in sessions.iter().filter(|s| s.live && s.name == SESSION) {
        for t in s
            .tabs
            .iter()
            .filter(|t| !runs_launch(t, &title) && !own.contains(&t.name))
        {
            let Some(k) = t.panes.iter().find(|p| p.name == ktitle && is_launch(p)) else {
                continue;
            };
            let kept = t.panes.iter().find(|p| p.name == title).map(|p| p.id);
            let here = Reuse {
                kludge: k.id,
                tab: t.index,
                kept,
            };
            if kept.is_some() {
                return Some(here);
            }
            first.get_or_insert(here);
        }
    }
    first
}

/// The Kludge and terminal editor panes of `name` (`kludge: <name>`,
/// `editor: <name>`) in a tab of their own (`kludge - <name>`, `editor -
/// <name>`: Pluck 3.50.0's layout, or a split Ply refused), not the new
/// launch's (`opened`) and in no tab running a launch of the name: closed
/// once the new tab is open (3.52.0), so the new one opens beside Issei.
pub fn old_side_tabs(sessions: &[ply::Session], name: &str, opened: u64) -> Vec<(u64, String)> {
    let title = tab_title(name);
    let own = [kludge_tab(name), editor_tab(name)];
    let sides = [kludge_title(name), editor_title(name)];
    sessions
        .iter()
        .filter(|s| s.live && s.name == SESSION)
        .flat_map(|s| &s.tabs)
        .filter(|t| {
            own.contains(&t.name)
                && !t.panes.iter().any(|p| p.id == opened)
                && !runs_launch(t, &title)
        })
        .flat_map(|t| &t.panes)
        .filter(|p| sides.contains(&p.name))
        .map(|p| (p.id, p.name.clone()))
        .collect()
}

/// The Kludge panes of `name` that are no one's once the new launch is
/// open in pane `opened` (3.48.0): a `kludge: <name>` pane in a tab with
/// no running launch of that name, not in the new launch's tab, none of
/// `paired` (closed with their leftover already). A set has at most one
/// Kludge pane: these go before a new one opens.
pub fn stray_kludges(
    sessions: &[ply::Session],
    name: &str,
    opened: u64,
    paired: &[u64],
) -> Vec<u64> {
    let (title, ktitle) = (tab_title(name), kludge_title(name));
    sessions
        .iter()
        .filter(|s| s.live && s.name == SESSION)
        .flat_map(|s| &s.tabs)
        .filter(|t| !t.panes.iter().any(|p| p.id == opened) && !runs_launch(t, &title))
        .flat_map(|t| &t.panes)
        .filter(|p| p.name == ktitle && !paired.contains(&p.id))
        .map(|p| p.id)
        .collect()
}

/// The debug tab already running for `name` in `ply ls` (its Issei pane).
#[cfg(test)]
pub fn running(sessions: &[ply::Session], name: &str) -> Option<u64> {
    match found(sessions, name) {
        Found::Running(p) => Some(p),
        _ => None,
    }
}

/// A version as asked: None not yet, Some(None) none (no binary, no
/// version line).
pub type Known = Option<Option<(u32, u32, u32)>>;

/// What Shift+Enter says while the versions are being read.
pub const CHECKING: &str = "checking Issei's, Kludge's and Ply's versions; press Shift+Enter again";

/// `x.y.z`.
fn dotted(v: (u32, u32, u32)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// A version's words for what Shift+Enter says: `(this is 2.2.1)`, `(not
/// installed)`.
fn have(v: Option<(u32, u32, u32)>) -> String {
    match v {
        Some(v) => format!("this is {}", dotted(v)),
        None => "not installed".into(),
    }
}

impl super::IsseiSource {
    /// `kludge --version`, asked once per run on a thread.
    pub(super) fn ask_kludge(&self, wake: &Waker) {
        if self.lock_kv().is_some() || self.kludge_asking.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((_, r)) = self.kludge.clone() else {
            *self.lock_kv() = Some(None);
            self.kludge_asking.store(false, Ordering::SeqCst);
            return;
        };
        let (kv, asking, wake) = (
            self.kludge_version.clone(),
            self.kludge_asking.clone(),
            wake.clone(),
        );
        std::thread::spawn(move || {
            let (_, out) = r.run(&["--version".to_string()], ply::TIMEOUT, None);
            let v = out
                .ok()
                .and_then(|o| crate::sources::kludge::parse::version(&o.text));
            match v {
                Some(v) => say!("issei: kludge {}", dotted(v)),
                None => say!("issei: kludge --version: no version line"),
            }
            *kv.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            asking.store(false, Ordering::SeqCst);
            wake();
        });
    }

    fn lock_kv(&self) -> std::sync::MutexGuard<'_, Known> {
        self.kludge_version
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Shift+Enter's gate (Issei 3.0.0, Kludge 8.0.0, Ply 3.5.0): Ok, or
    /// what needs updating (each one named), or `CHECKING`.
    pub(super) fn debug_gate(&self) -> Result<(), String> {
        let issei = match &self.version {
            super::Version::Known(Ok(Some(v)), _) => Some(Some(*v)),
            super::Version::Known(..) => Some(None),
            _ => None,
        };
        let kludge = if self.kludge.is_none() {
            Some(None)
        } else {
            *self.lock_kv()
        };
        let ply = if self.ply.is_none() {
            Some(None)
        } else {
            self.ply_probe.version()
        };
        let (Some(issei), Some(kludge), Some(ply)) = (issei, kludge, ply) else {
            return Err(CHECKING.into());
        };
        let mut need = Vec::new();
        for (what, want, v) in [
            ("Issei", ISSEI_DEBUG, issei),
            ("Kludge", KLUDGE_DEBUG, kludge),
            ("Ply", ply::DEBUG_TABS, ply),
        ] {
            if !v.is_some_and(|v| v >= want) {
                need.push(format!("{what} {} ({})", dotted(want), have(v)));
            }
        }
        if need.is_empty() {
            Ok(())
        } else {
            Err(format!("Debug needs {}", need.join(", ")))
        }
    }

    /// Run row `n`'s apps as the debug chooser lists them: a project's
    /// enabled apps (bare ids), a profile's (`slug/app` when they span
    /// projects), each with its adapter from `list` (`debug_kind`).
    pub(super) fn debug_apps_of(&self, n: usize) -> Vec<DebugApp> {
        let kind = |slug: &str, app: &str| {
            adapter(self.app(slug, app).and_then(|a| a.debug_kind.as_deref()))
        };
        match &self.nodes[n].item {
            Item::RunProject { slug } => {
                // A twin is not offered: it runs a program already here.
                let out: Vec<String> = self.twins_of(n).into_iter().map(|(_, o)| o).collect();
                self.projects
                    .iter()
                    .find(|p| &p.slug == slug)
                    .map(|p| {
                        p.apps
                            .iter()
                            .filter(|a| a.enabled && !out.contains(&a.id))
                            .map(|a| DebugApp {
                                id: a.id.clone(),
                                adapter: kind(slug, &a.id),
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
            Item::RunProfile { members, .. } => {
                let one = members
                    .iter()
                    .all(|(p, _)| Some(p) == members.first().map(|m| &m.0));
                members
                    .iter()
                    .map(|(p, a)| DebugApp {
                        id: if one { a.clone() } else { format!("{p}/{a}") },
                        adapter: kind(p, a),
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The twins in Run row `n` (3.48.0, `twins`): pairs (kept, left
    /// out) of debuggable apps that run one program, ids as the chooser
    /// has them; a profile's are found within each of its projects.
    pub(super) fn twins_of(&self, n: usize) -> Vec<(String, String)> {
        let env = self.row_env(n);
        let found = |slug: &str, ids: &[(String, String)]| -> Vec<(String, String)> {
            let apps: Vec<(String, &parse::App)> = ids
                .iter()
                .filter_map(|(shown, id)| self.app(slug, id).map(|a| (shown.clone(), a)))
                .collect();
            twins(&apps, &env)
        };
        match &self.nodes[n].item {
            Item::RunProject { slug } => {
                let ids: Vec<(String, String)> = self
                    .projects
                    .iter()
                    .find(|p| &p.slug == slug)
                    .map(|p| {
                        p.apps
                            .iter()
                            .filter(|a| a.enabled)
                            .map(|a| (a.id.clone(), a.id.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                found(slug, &ids)
            }
            Item::RunProfile { members, .. } => {
                let one = members
                    .iter()
                    .all(|(p, _)| Some(p) == members.first().map(|m| &m.0));
                let mut slugs: Vec<&String> = Vec::new();
                for (p, _) in members {
                    if !slugs.contains(&p) {
                        slugs.push(p);
                    }
                }
                slugs
                    .into_iter()
                    .flat_map(|slug| {
                        let ids: Vec<(String, String)> = members
                            .iter()
                            .filter(|(p, _)| p == slug)
                            .map(|(p, a)| {
                                let shown = if one { a.clone() } else { format!("{p}/{a}") };
                                (shown, a.clone())
                            })
                            .collect();
                        found(slug, &ids)
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The apps of row `n` debugged now (config `debug_apps`, else each
    /// with an adapter).
    pub(super) fn debug_on(&self, n: usize, apps: &[DebugApp]) -> BTreeSet<String> {
        let kept = super::row_key(&self.nodes[n].item).and_then(|k| self.debug_sel.get(&k));
        debugged(apps, kept)
    }

    /// Whether `id` is a row of the debug chooser.
    pub fn is_debug_app(&self, id: u64) -> bool {
        self.node_of(id)
            .is_some_and(|n| matches!(n.item, Item::DebugApp { .. }))
    }

    /// Space on a chooser row: debug or run (an app with no debugger
    /// always runs), kept in config `debug_apps`. The footer line.
    pub fn toggle_debug(&mut self, id: u64) -> Option<String> {
        let Item::DebugApp { row, app, adapter } = self.node_of(id)?.item.clone() else {
            return None;
        };
        if adapter.is_none() {
            return Some(format!("{app} has no debugger Kludge attaches to: it runs"));
        }
        let apps = self.debug_apps_of(row);
        let mut on = self.debug_on(row, &apps);
        let now = if on.remove(&app) {
            "run"
        } else {
            on.insert(app.clone());
            "debug"
        };
        let key = super::row_key(&self.nodes[row].item)?;
        let list: Vec<String> = apps
            .iter()
            .filter(|a| on.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        self.debug_sel.insert(key.clone(), list.clone());
        crate::config::try_update(|c| {
            c.debug_apps.insert(key, list);
        });
        Some(format!("{app}: {now}"))
    }

    /// A chooser row's tag: `debug`, `run`, `run (no debugger)`.
    pub(super) fn debug_tag(&self, n: usize) -> String {
        let Item::DebugApp { row, app, adapter } = &self.nodes[n].item else {
            return String::new();
        };
        if adapter.is_none() {
            return "run (no debugger)".into();
        }
        let apps = self.debug_apps_of(*row);
        if self.debug_on(*row, &apps).contains(app) {
            "debug".into()
        } else {
            "run".into()
        }
    }

    /// Shift+Enter on Run row `n` (module docs): the gate, prod's second
    /// press, then the chooser (a profile, a project with several apps)
    /// or the debug tab at once (a project with one).
    pub fn debug(&mut self, n: usize, wake: &Waker) -> DebugGo {
        if !self.nodes.get(n).is_some_and(|x| x.item.run_row()) {
            return DebugGo::Wait;
        }
        self.ask_kludge(wake);
        if let Err(why) = self.debug_gate() {
            self.status.push(why);
            return DebugGo::Wait;
        }
        let Some(launch) = self.launch_item(n, false) else {
            return DebugGo::Wait;
        };
        let key = super::row_key(&launch).unwrap_or_default();
        if launch.prod() {
            if !self.armed.confirm(format!("prod {key} debug")) {
                self.status
                    .push("Shift+Enter again debugs on prod · Esc cancels".into());
                return DebugGo::Wait;
            }
        } else {
            self.armed.clear();
        }
        let twins = self.twins_of(n);
        if !twins.is_empty() && !matches!(self.nodes[n].item, Item::RunProject { .. }) {
            self.status.push(twins_refused(&self.nodes[n].text, &twins));
            return DebugGo::Wait;
        }
        let apps = self.debug_apps_of(n);
        if apps.is_empty() {
            self.status
                .push(format!("{}: no apps to debug", self.nodes[n].text));
            return DebugGo::Wait;
        }
        if matches!(self.nodes[n].item, Item::RunProject { .. }) && apps.len() == 1 {
            if apps[0].adapter.is_none() {
                self.status.push(format!(
                    "{}: no debugger Kludge attaches to (debugpy or node)",
                    apps[0].id
                ));
                return DebugGo::Wait;
            }
            return self.debug_start(n, wake);
        }
        let kids = apps
            .iter()
            .map(|a| {
                Built::leaf(
                    &a.id,
                    a.adapter.as_deref().unwrap_or(""),
                    Item::DebugApp {
                        row: n,
                        app: a.id.clone(),
                        adapter: a.adapter.clone(),
                    },
                )
            })
            .collect();
        let c = self.insert(Built::group(
            &format!("Debug {}", self.nodes[n].text),
            "",
            Item::DebugApps { row: n },
            kids,
        ));
        self.chooser = Some(c);
        DebugGo::Choose
    }

    /// Start row `n`'s debug tab (Enter in the chooser, or at once): the
    /// events file, then the worker (a running tab for it is gone to
    /// instead, never a second one).
    pub fn debug_start(&mut self, n: usize, wake: &Waker) -> DebugGo {
        if let Err(why) = self.debug_gate() {
            self.status.push(why);
            return DebugGo::Wait;
        }
        let (Some(ply), Some((kludge, kludge_r))) = (self.ply.clone(), self.kludge.clone()) else {
            return DebugGo::Wait;
        };
        let kludge_new = matches!(*self.lock_kv(), Some(Some(v)) if v >= KLUDGE_ENTRY);
        let Some(launch) = self.launch_item(n, false) else {
            return DebugGo::Wait;
        };
        // A program twice in the row (3.48.0, `twins_of`): a profile is
        // refused, a project's twin is left out of the launch.
        let twins = self.twins_of(n);
        if !twins.is_empty() && !matches!(self.nodes[n].item, Item::RunProject { .. }) {
            self.status.push(twins_refused(&self.nodes[n].text, &twins));
            return DebugGo::Wait;
        }
        let apps = self.debug_apps_of(n);
        let on = self.debug_on(n, &apps);
        let debugged_ids: Vec<String> = apps
            .iter()
            .filter(|a| on.contains(&a.id) && a.adapter.is_some())
            .map(|a| a.id.clone())
            .collect();
        let Some(flags) = debug_flags(&apps, &on) else {
            self.status
                .push("nothing to debug: Space marks an app debug".into());
            return DebugGo::Wait;
        };
        let (name, mut a) = match &launch {
            Item::Launch { slug, env, .. } => (
                slug.clone(),
                ["launch", slug, "--env", env]
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>(),
            ),
            Item::Profile {
                name, env, saved, ..
            } => {
                let mut a: Vec<String> = ["launch", "--profile", name]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                if env != saved {
                    a.extend(["--env".to_string(), env.clone()]);
                }
                // 3.49.0: `debug - <name>`, `<name> (profile)` when a
                // project has that name: never a project's tab.
                (self.profile_name(name), a)
            }
            _ => return DebugGo::Wait,
        };
        if !twins.is_empty() {
            // Only the apps kept: `--mode debug` would start a twin too.
            a.push("--apps".into());
            a.push(
                apps.iter()
                    .map(|x| x.id.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            );
            let line = twins_left_out(&name, &twins);
            say!("issei: {line}");
            self.status.push(line);
        }
        a.extend(flags);
        let key = super::row_key(&launch).unwrap_or_default();
        if let Some(p) = self.policy_once.remove(&key)
            && self.at_least(super::POLICY)
        {
            a.extend(["--env-policy".to_string(), p]);
        }
        // 3.49.0: a pre-flight warning never stops a launch from Pluck
        // (Issei 6.1.0 ignores the flag: it stops only on an error).
        a.push("--force".into());
        let mut issei = vec![self.bin.to_string_lossy().into_owned()];
        issei.extend(a);
        let dir = match &self.events_dir {
            Some(d) => crate::outside::private_dir(d),
            None => crate::outside::dir(),
        };
        let events = match dir
            .and_then(|d| crate::outside::write_private(&d, "issei-events", "jsonl", ""))
        {
            Ok(p) => p,
            Err(e) => {
                self.status.push(format!("debug: no events file: {e}"));
                return DebugGo::Wait;
            }
        };
        let launch_node = self.launch_node(launch);
        let (root, _, _) = self.picker_target(launch_node);
        let cwd = root
            .filter(|r| r.is_dir())
            .or_else(|| self.home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        // Ply passes on PATH only; the rest goes through `env`.
        let path = self.launch_path();
        let env = vec![("PATH".to_string(), path.clone())];
        // The editor route's facts (3.47.0), read here, used by the
        // worker only if Issei's editor is not Kludge: the project of a
        // bare app id, and each project's root.
        let single = match &self.nodes[n].item {
            Item::RunProject { slug } => Some(slug.clone()),
            Item::RunProfile { members, .. } => members
                .first()
                .map(|m| m.0.clone())
                .filter(|p| members.iter().all(|(q, _)| q == p)),
            _ => None,
        };
        let roots: BTreeMap<String, PathBuf> = self
            .projects
            .iter()
            .filter(|p| !p.root.is_empty())
            .map(|p| (p.slug.clone(), PathBuf::from(&p.root)))
            .collect();
        let (issei_r, over) = (self.runner.clone(), self.debug_editor.clone());
        let by_hand = by_hand(&cwd, &issei);
        let issei = ply::with_pane_env(issei, &ply::pane_vars());
        let job = Job {
            name: name.clone(),
            cwd,
            issei,
            kludge,
            env,
            events,
            by_hand,
            kludge_new,
            tab_named: matches!(self.ply_probe.version(), Some(Some(v)) if v >= ply::TAB_TITLE),
            debugged: debugged_ids,
        };
        self.prod_ok = None;
        self.armed.clear();
        let title = tab_title(&name);
        self.status.push(format!("{title}: starting in Ply…"));
        let (tx, epoch, alive, quiet, wake) = (
            self.tx.clone(),
            self.epoch,
            self.debug_alive,
            self.debug_quiet,
            wake.clone(),
        );
        std::thread::spawn(move || {
            let send = |payload: Payload| {
                let _ = tx.send(Done {
                    epoch,
                    target: Target::Status,
                    payload,
                });
                wake();
            };
            // The route, once (`editor::decide`): before the launch, or to
            // put a running launch's closed left pane back (E-1(a)).
            let decide_route = || {
                let get = |key: &str| {
                    super::call(&*issei_r, &editor::settings_args(key), super::LIST_TIMEOUT)
                };
                match editor::decide(&over, &get) {
                    Decided::Kludge(why) => {
                        say!("issei: {title}: Kludge opens left of Issei ({why})");
                        Route::Kludge
                    }
                    Decided::Editor(ed) => {
                        say!(
                            "issei: {title}: no Kludge: Issei's editor is {}; the owner attaches from it",
                            if ed.command.is_empty() {
                                "not set (debug_editor is editor)".to_string()
                            } else {
                                ed.command.clone()
                            }
                        );
                        let path = path.clone();
                        Route::Editor(Box::new(EditorJob {
                            editor: ed,
                            issei: issei_r.clone(),
                            single,
                            roots,
                            open: std::sync::Arc::new(move |argv: &[String], root: &Path| {
                                editor::spawn(argv, root, &path)
                            }),
                        }))
                    }
                }
            };
            // A tab of this launch already there: go to it (two would
            // fight over the same ports). One whose launch ended (a shell
            // in its slot) is not it: a new launch starts, and the worker
            // closes the leftover once the new tab is open (`leftovers`).
            if let Ok(all) = ply::list(&*ply, TOOL.log) {
                match found(&all, &name) {
                    Found::Running(pane) => {
                        crate::outside::remove(&job.events);
                        say!("issei: {title}: running already (pane {pane}); going to it");
                        // E-1(a): its left pane closed by hand: put back
                        // and focused (Issei when there is none).
                        // 3.50.0: its Kludge (or editor) tab is gone to
                        // when there is one: the debugging is there.
                        let back = if left_closed(&all, &name, pane) {
                            reopen_left(&*ply, TOOL.log, &job, pane, &decide_route(), REOPEN_CHECK)
                        } else {
                            Reopened {
                                pane: None,
                                line: None,
                            }
                        };
                        let already = back.pane.is_none();
                        let (at, at_title) = back
                            .pane
                            .clone()
                            .or_else(|| side_pane(&all, &name))
                            .unwrap_or((pane, title.clone()));
                        let got = ply::focus(&*ply, TOOL.log, SESSION, at, &at_title);
                        send(Payload::Focused {
                            session: SESSION.into(),
                            pane: at,
                            title: at_title,
                            got,
                            already,
                        });
                        if let Some(line) = back.line {
                            send(Payload::Status(line));
                        }
                        return;
                    }
                    Found::Leftover(pane) => {
                        say!(
                            "issei: {title}: pane {pane} has that name but its launch has ended; starting a new one"
                        );
                    }
                    Found::None => {}
                }
            }
            let route = decide_route();
            let ended: Option<&dyn Runner> = kludge_new.then_some(&*kludge_r);
            run_routed(
                &*ply,
                TOOL.log,
                &job,
                &route,
                ended,
                alive,
                quiet,
                &|said| {
                    send(match said {
                        Said::Started(st) => Payload::PlyStarted {
                            title: title.clone(),
                            track: true,
                            got: Ok(ply::Went {
                                started: st,
                                instead: None,
                            }),
                        },
                        Said::Kludge(st, None) => Payload::Status(format!(
                            "{}: attached, left of Issei (Ply {} · tab {})",
                            kludge_title(&name),
                            st.session,
                            st.tab + 1
                        )),
                        // 3.52.0: Ply refused the split: a tab of its own,
                        // and why.
                        Said::Kludge(st, Some(why)) => Payload::Status(format!(
                            "{}: attached, in a tab of its own, {why} (Ply {} · tab {})",
                            kludge_title(&name),
                            st.session,
                            st.tab + 1
                        )),
                        Said::Line(l) => Payload::Status(l),
                        Said::Route(editor) => Payload::DebugNote {
                            title: title.clone(),
                            note: Note::Route(editor),
                        },
                        Said::Attach(a) => Payload::DebugNote {
                            title: title.clone(),
                            note: Note::Attach(a),
                        },
                        Said::Over => Payload::DebugNote {
                            title: title.clone(),
                            note: Note::Over,
                        },
                        Said::Note(n) => Payload::DebugNote {
                            title: title.clone(),
                            note: Note::Says(n),
                        },
                        Said::Failed { why, fails, over } => Payload::DebugNote {
                            title: title.clone(),
                            note: Note::Failed { why, fails, over },
                        },
                    })
                },
            );
        });
        DebugGo::Started
    }

    /// Where the panel goes now that an answer is in (once).
    pub fn take_nav(&mut self) -> Option<Nav> {
        self.receive();
        self.nav.take()
    }

    /// `Ctrl+Enter` on a story with Issei 3.0.0: its repo roots from
    /// `story show --json`, then the picker (one) or a chooser (several).
    /// The footer line.
    pub fn branch(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let Item::Story { key, .. } = self.nodes.get(n)?.item.clone() else {
            return None;
        };
        if self.kludge.is_none() {
            return Some("Branch in Kludge's Git tab: Kludge is not installed".into());
        }
        let args: Vec<String> = ["story", "show", &key, "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let k = key.clone();
        self.spawn(Target::Status, wake, move |r| Payload::BranchRoots {
            got: super::call(r, &args, super::LIST_TIMEOUT)
                .and_then(|t| super::read(&args, parse::story(&t)))
                .map(|st| {
                    let mut seen = BTreeSet::new();
                    st.repos
                        .into_iter()
                        .filter(|r| !r.root.is_empty() && seen.insert(r.root.clone()))
                        .map(|r| (r.project, r.root))
                        .collect()
                }),
            key: k,
        });
        Some(format!("{key}: reading its repos…"))
    }

    /// `story show`'s roots for `key` (`receive`).
    pub(super) fn branch_roots(&mut self, key: String, got: Result<Vec<(String, String)>, String>) {
        let roots = match got {
            Ok(r) => r,
            Err(e) => {
                self.status.push(e.lines().next().unwrap_or("").to_string());
                return;
            }
        };
        let row = |root: &str, project: &str| {
            let shown = parse::tilde(root, self.home.as_deref());
            Built::leaf(
                &shown,
                &format!("{project}: kludge --tab g, where you pick"),
                Item::Branch {
                    key: key.clone(),
                    root: root.to_string(),
                },
            )
        };
        match roots.as_slice() {
            [] => self.status.push(format!("{key} has no repos to branch in")),
            [(p, r)] => {
                let b = row(r, p);
                let n = self.insert(b);
                self.nav = Some(Nav::Pick(n));
            }
            many => {
                let kids = many.iter().map(|(p, r)| row(r, p)).collect();
                let c = self.insert(Built::group(
                    &format!("Branch {key} in which repo?"),
                    "",
                    Item::BranchRoots { key: key.clone() },
                    kids,
                ));
                self.chooser = Some(c);
                self.nav = Some(Nav::Choose);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kludge 8.0 takes `[a-z0-9_-]` names for sets and apps.
    #[test]
    fn a_set_name_never_holds_a_slash() {
        assert_eq!(set_name("demo-shop"), "demo-shop");
        assert_eq!(set_name("shop/api"), "shop-api");
        assert_eq!(set_name("my shop.v2"), "my-shop-v2");
        let r = Ready {
            app: "shop/api".into(),
            cwd: "/a:b/api".into(),
            port: 5678,
            adapter: "debugpy".into(),
            entry: None,
        };
        assert_eq!(r.spec(), "shop-api=/a:b/api:5678:debugpy");
    }

    /// Issei 3.0.0's example: `--debug-apps api --debug-wait`.
    const EVENTS: &str = include_str!("../testdata/issei-3.0-spec-debug-events.jsonl");
    /// Two apps debugged, web's root holding ':'.
    const EVENTS_TWO: &str = include_str!("../testdata/issei-3.0-spec-debug-events-two.jsonl");

    fn job() -> Job {
        Job {
            name: "demo-shop".into(),
            cwd: PathBuf::from("/Users/me/src/demo-shop"),
            issei: vec![
                "/x/issei".into(),
                "launch".into(),
                "demo-shop".into(),
                "--env".into(),
                "local".into(),
                "--mode".into(),
                "debug".into(),
            ],
            kludge: PathBuf::from("/x/kludge"),
            env: Vec::new(),
            events: PathBuf::from("/tmp/pluck-edit-501/issei-events-ab12.jsonl"),
            by_hand:
                "cd /Users/me/src/demo-shop && /x/issei launch demo-shop --env local --mode debug"
                    .into(),
            kludge_new: false,
            tab_named: false,
            debugged: vec!["api".into()],
        }
    }

    /// Kludge's `--app`s once settled, how many times it settled, and the
    /// lines said, for `events`.
    fn heard(events: &str) -> (Vec<String>, usize, Vec<String>) {
        let mut h = Heard::default();
        let mut lines = Vec::new();
        let mut opened = 0;
        let mut specs = Vec::new();
        for l in events.lines() {
            if let Some(ev) = event(l) {
                lines.extend(h.take("demo-shop", ev));
                if h.settled() {
                    h.kludge = true;
                    opened += 1;
                    specs = h.ready_list().iter().map(Ready::spec).collect();
                }
            }
        }
        (specs, opened, lines)
    }

    #[test]
    fn issei_3s_example_stream_opens_kludge_once_on_debug_ready() {
        let (specs, opened, lines) = heard(EVENTS);
        assert_eq!(opened, 1);
        assert_eq!(
            specs,
            ["api=/Users/me/src/demo-shop/api:5678:debugpy"],
            "worker runs: not waited for, not attached"
        );
        assert_eq!(lines, ["debug - demo-shop: api ready (debugpy :5678)"]);
        // Kludge goes on debug_ready, before `up` and `all_up`.
        let at = EVENTS
            .lines()
            .position(|l| l.contains("\"debug_ready\""))
            .unwrap();
        let mut h = Heard::default();
        for l in EVENTS.lines().take(at + 1) {
            if let Some(ev) = event(l) {
                h.take("x", ev);
            }
        }
        assert!(h.settled());
    }

    #[test]
    fn an_lldb_app_is_said_and_left_out_and_a_finished_task_is_resolved() {
        let (specs, opened, lines) = heard(
            r#"{"type":"planned","apps":[{"app":"api","mode":"debug","adapter":"debugpy"},{"app":"cli","mode":"debug","adapter":"lldb"},{"app":"migrate","mode":"debug","adapter":"debugpy"}]}
{"type":"debug_ready","app":"cli","adapter":"lldb","port":null,"pid":7,"root":"/r","cwd":"/r/cli","launch_json":null,"config":"issei: cli (local)"}
{"type":"done","app":"migrate"}
{"type":"debug_fail","app":"migrate","adapter":"debugpy","port":5679,"reason":"finished before its debugger was seen listening"}
{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"pid":8,"root":"/r","cwd":"/r/api","launch_json":null,"config":"issei: api (local)"}"#,
        );
        assert_eq!(opened, 1);
        assert_eq!(specs, ["api=/r/api:5678:debugpy"]);
        assert_eq!(
            lines[..3],
            [
                "debug - demo-shop: cli: no debugger Kludge can attach (lldb)",
                "debug - demo-shop: cli: no debugger Kludge can attach (lldb)",
                "debug - demo-shop: migrate: finished before its debugger was seen listening",
            ]
        );
    }

    #[test]
    fn the_events_wait_for_every_debugged_app_then_open_kludge_once() {
        let mut h = Heard::default();
        let mut lines = Vec::new();
        let mut opened = 0;
        for l in EVENTS_TWO.lines() {
            if let Some(ev) = event(l) {
                lines.extend(h.take("demo-shop", ev));
                if h.settled() {
                    h.kludge = true;
                    opened += 1;
                }
            }
        }
        assert_eq!(opened, 1, "Kludge once, on the second debug_ready");
        assert_eq!(
            h.ready_list().iter().map(Ready::spec).collect::<Vec<_>>(),
            [
                "api=/Users/me/src/demo-shop/api:5678:debugpy",
                "web=/Users/me/src/demo:shop/web:9229:node",
            ],
            "a root holding ':' passes through untouched"
        );
        assert_eq!(lines[0], "debug - demo-shop: api ready (debugpy :5678)");
    }

    #[test]
    fn the_argv_of_the_tab_and_of_kludge_left_of_issei() {
        let j = job();
        let a = tab_args(&j);
        // 3.52.0: `--tiling manual` again (the split holds as made).
        assert_eq!(
            a[..10],
            [
                "run",
                "issei",
                "--new",
                "--tab",
                "--tiling",
                "manual",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "debug - demo-shop"
            ]
        );
        assert!(!a.iter().any(|x| x == "--split"), "{a:?}");
        let tail = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            a[tail + 1..],
            [
                "/x/issei",
                "launch",
                "demo-shop",
                "--env",
                "local",
                "--mode",
                "debug",
                "--events",
                "/tmp/pluck-edit-501/issei-events-ab12.jsonl"
            ]
        );
        let r = Ready {
            app: "web".into(),
            cwd: "/a:b/web".into(),
            port: 9229,
            adapter: "node".into(),
            entry: None,
        };
        // 3.52.0, the user's "they should be panes": Kludge left of the
        // Issei pane the tab's `ply run` named, 65 %, in that tab.
        let k = kludge_args(&j, Side::Beside(7), std::slice::from_ref(&r));
        let tail = k.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            k[..tail - 1],
            [
                "run",
                "issei",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "7",
                "--at-title",
                "debug - demo-shop",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "kludge: demo-shop"
            ]
        );
        assert_eq!(k[tail - 1], "--json");
        assert!(!k.iter().any(|x| x == "--keep" || x == "--tab"), "{k:?}");
        assert_eq!(
            k[tail + 1..],
            [
                "/x/kludge",
                "debug",
                "--set",
                "demo-shop",
                "--app",
                "web=/a:b/web:9229:node"
            ]
        );
        // The fallback when Ply refuses the split: 3.50.0's tab of its own.
        let k = kludge_args(&j, Side::Tab, &[r]);
        let tail = k.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            k[..tail - 1],
            [
                "run",
                "issei",
                "--new",
                "--tab",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "kludge: demo-shop"
            ]
        );
        // A kept Kludge pane: Issei right of it, 35 %, kept.
        let b = split_beside(&j, 4, "kludge: demo-shop");
        let tail = b.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            b[..tail],
            [
                "run",
                "issei",
                "--split",
                "right",
                "--size",
                "35%",
                "--at",
                "4",
                "--at-title",
                "kludge: demo-shop",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "debug - demo-shop",
                "--keep",
                "--json"
            ]
        );
        assert_eq!(
            b[tail + 1..],
            a[a.iter().position(|x| x == "--").unwrap() + 1..]
        );
    }

    #[test]
    fn all_debugged_is_mode_debug_some_is_debug_apps_none_is_nothing() {
        let apps = vec![
            DebugApp {
                id: "api".into(),
                adapter: Some("debugpy".into()),
            },
            DebugApp {
                id: "worker".into(),
                adapter: None,
            },
            DebugApp {
                id: "web".into(),
                adapter: Some("node".into()),
            },
        ];
        // The first time: every app with an adapter.
        let on = debugged(&apps, None);
        assert_eq!(on, BTreeSet::from(["api".to_string(), "web".to_string()]));
        assert_eq!(
            debug_flags(&apps, &on),
            Some(vec!["--debug-apps".to_string(), "api,web".to_string()])
        );
        let kept = vec!["web".to_string()];
        assert_eq!(
            debug_flags(&apps, &debugged(&apps, Some(&kept))),
            Some(vec!["--debug-apps".to_string(), "web".to_string()])
        );
        assert_eq!(debug_flags(&apps, &BTreeSet::new()), None);
        let both = &apps[..1];
        assert_eq!(
            debug_flags(both, &debugged(both, None)),
            Some(vec!["--mode".to_string(), "debug".to_string()])
        );
        assert_eq!(adapter(Some("lldb")), None);
        assert_eq!(adapter(Some("node")).as_deref(), Some("node"));
    }

    #[test]
    fn a_debug_fail_is_said_and_kludge_opens_with_the_others() {
        let mut h = Heard::default();
        let lines = [
            r#"{"type":"planned","apps":[{"app":"api","mode":"debug","adapter":"debugpy"},{"app":"web","mode":"debug","adapter":"node"},{"app":"worker","mode":"run","adapter":null}]}"#,
            r#"{"type":"debug_fail","app":"web","adapter":"node","port":9229,"reason":"port 9229 in use"}"#,
            r#"{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"pid":41,"root":"/r","cwd":"/r/api","launch_json":"/r/.vscode/launch.json","config":"issei: api"}"#,
        ];
        let mut said = Vec::new();
        for l in lines {
            said.extend(h.take("shop", event(l).unwrap()));
        }
        assert!(h.settled());
        assert_eq!(said[0], "debug - shop: web: port 9229 in use");
        assert_eq!(
            h.ready_list().iter().map(Ready::spec).collect::<Vec<_>>(),
            ["api=/r/api:5678:debugpy"]
        );
    }

    /// Issei 4.2.0's `fail` with `tail`, one without it (older Issei),
    /// and a `tail` of another shape, which never loses the `fail`.
    #[test]
    fn a_fail_keeps_its_reason_and_reads_tail_as_optional() {
        let with = r#"{"type":"fail","app":"acme-worker","reason":"no venv at .venv","tail":["Traceback (most recent call last):","\u001b[31mModuleNotFoundError: No module named 'acme'\u001b[0m","DATABASE_URL=********"]}"#;
        assert_eq!(
            event(with),
            Some(Event::LaunchFail(AppFail {
                app: Some("acme-worker".into()),
                reason: "no venv at .venv".into(),
                tail: vec![
                    "Traceback (most recent call last):".into(),
                    "ModuleNotFoundError: No module named 'acme'".into(),
                    "DATABASE_URL=********".into(),
                ],
            }))
        );
        let without = r#"{"type":"fail","app":"acme-worker","reason":"no venv at .venv"}"#;
        assert_eq!(
            event(without),
            Some(Event::LaunchFail(AppFail {
                app: Some("acme-worker".into()),
                reason: "no venv at .venv".into(),
                tail: Vec::new(),
            }))
        );
        let Some(Event::LaunchFail(f)) = event(without) else {
            panic!()
        };
        assert_eq!(f.why(), "acme-worker: no venv at .venv");
        let odd = r#"{"type":"fail","reason":"pre-flight failed","tail":"not a list"}"#;
        assert_eq!(
            event(odd),
            Some(Event::LaunchFail(AppFail {
                app: None,
                reason: "pre-flight failed".into(),
                tail: Vec::new(),
            }))
        );
        let Some(Event::LaunchFail(f)) = event(odd) else {
            panic!()
        };
        assert_eq!(f.why(), "pre-flight failed", "no app: the reason alone");
        let many: Vec<String> = (0..25).map(|i| format!("line {i}")).collect();
        let long = serde_json::json!({"type": "fail", "reason": "x", "tail": many}).to_string();
        let Some(Event::LaunchFail(AppFail { tail, .. })) = event(&long) else {
            panic!()
        };
        assert_eq!(tail.len(), TAIL_MAX);
        assert_eq!(tail[0], "line 5", "the last lines are kept");
    }

    #[test]
    fn waiting_names_the_apps_not_ready_and_output_of_ready_apps_is_no_news() {
        let mut h = Heard::default();
        assert_eq!(h.waiting(), None, "nothing planned yet");
        h.take(
            "acme",
            event(r#"{"type":"planned","apps":[{"app":"api","mode":"debug","adapter":"debugpy"},{"app":"web","mode":"debug","adapter":"node"},{"app":"acme-worker","mode":"debug","adapter":"debugpy"}]}"#).unwrap(),
        );
        assert_eq!(
            h.waiting().as_deref(),
            Some("waiting for api, web, acme-worker (0 of 3 ready)")
        );
        for l in [
            r#"{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"cwd":"/r/api"}"#,
            r#"{"type":"debug_ready","app":"web","adapter":"node","port":9229,"cwd":"/r/web"}"#,
        ] {
            h.take("acme", event(l).unwrap());
        }
        assert_eq!(
            h.waiting().as_deref(),
            Some("waiting for acme-worker (2 of 3 ready)")
        );
        let out = |app: &str| Event::Output(Some(app.into()));
        assert!(!h.news(&out("api")), "a ready app's output");
        assert!(h.news(&out("acme-worker")), "the waited-for app's output");
        assert!(h.news(&Event::Other), "spawned, up, …");
        h.kludge = true;
        assert_eq!(h.waiting(), None);
    }

    /// Ply keeps the slot of a session's last pane with a shell in it
    /// under the same name once Issei ended (`mux.rs`, `remove_pane`).
    const LS_LEFTOVER: &str = r#"[{"last_used":1762900000,"live":true,"name":"issei","tabs":[{"active":true,"index":0,"name":"debug - demo-shop","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":12,"idle":false,"index":1,"name":"debug - demo-shop","process":"bash","title":""}]}],"windows_open":1}]"#;

    #[test]
    fn a_shell_left_under_the_tabs_name_is_a_leftover_not_a_running_launch() {
        let all = ply::sessions(LS_LEFTOVER).unwrap();
        assert_eq!(found(&all, "demo-shop"), Found::Leftover(12));
        assert_eq!(running(&all, "demo-shop"), None);
        let ls = include_str!("../testdata/ply-3.23-spec-ls-issei.json");
        let all = ply::sessions(ls).unwrap();
        assert_eq!(found(&all, "demo-shop"), Found::Running(12));
        // Held by --keep, a login shell, idle, unknown.
        let pane = |process: &str, idle: bool| ply::Pane {
            id: 1,
            cwd: String::new(),
            process: process.into(),
            idle,
            name: "debug - x".into(),
            focused: false,
            floating: false,
        };
        assert!(!is_launch(&pane("ply", false)));
        assert!(!is_launch(&pane("-zsh", false)));
        assert!(!is_launch(&pane("issei", true)));
        assert!(is_launch(&pane("issei", false)));
        assert!(is_launch(&pane("", false)), "unknown is never ended");
    }

    /// After the new tab (pane 1) opened: what is closed is every other
    /// pane of its name in session `debug` with no launch in it.
    #[test]
    fn the_panes_closed_after_the_new_tab_are_its_names_with_no_launch() {
        let all = ply::sessions(LS_LEFTOVER).unwrap();
        assert_eq!(
            leftovers(&all, "debug - demo-shop", 1),
            [12],
            "live leftover"
        );
        assert_eq!(
            leftovers(&all, "debug - demo-shop", 12),
            Vec::<u64>::new(),
            "never the pane just opened"
        );
        let ls = include_str!("../testdata/ply-3.23-spec-ls-issei.json");
        let all = ply::sessions(ls).unwrap();
        assert_eq!(
            leftovers(&all, "debug - demo-shop", 1),
            Vec::<u64>::new(),
            "a running launch, Kludge beside it"
        );
        assert_eq!(
            leftovers(&all, "debug - other", 1),
            Vec::<u64>::new(),
            "a pane of that name in another session"
        );
        let pane = |id: u64, name: &str, process: &str, idle: bool| serde_json::json!({"id": id, "name": name, "process": process, "idle": idle});
        let t = "debug - demo-shop";
        let revived = serde_json::json!([{
            "name": "issei", "live": true,
            "tabs": [
                {"index": 0, "panes": [pane(17, t, "zsh", true)]},
                {"index": 1, "panes": [
                    pane(1, t, "issei", false),
                    pane(23, "kludge: demo-shop", "zsh", true),
                ]},
                {"index": 2, "panes": [
                    pane(20, t, "", false),
                    pane(21, t, "ply", false),
                    pane(22, t, "-bash", false),
                ]},
            ]
        }]);
        let all = ply::sessions(&revived.to_string()).unwrap();
        assert_eq!(
            leftovers(&all, t, 1),
            [17, 21, 22],
            "not the launch, another name or an unknown process"
        );
        // Saved (not live): nothing is closed, nothing can be.
        let saved = revived
            .to_string()
            .replace("\"live\":true", "\"live\":false");
        assert_eq!(
            leftovers(&ply::sessions(&saved).unwrap(), t, 1),
            Vec::<u64>::new()
        );
    }

    /// A fake Ply whose first `ls` of the tailing (past the one the
    /// worker makes once the tab is open, `leftovers`) appends `lines` to
    /// the events file, once: what Issei wrote just before its pane went.
    struct WritesOnLs {
        ply: ply::tests::FakePly,
        events: PathBuf,
        lines: std::sync::Mutex<Option<&'static str>>,
    }

    impl Runner for WritesOnLs {
        fn run(
            &self,
            args: &[String],
            timeout: Duration,
            cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            // Not the `ls` before the tab opens (3.48.0: is its tab
            // there?) nor the one after it (leftovers): the tailing's.
            let listed = self.ply.calls().iter().filter(|c| c[0] == "ls").count();
            if args.first().is_some_and(|a| a == "ls")
                && listed >= 2
                && let Some(l) = self.lines.lock().unwrap().take()
            {
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&self.events)
                    .unwrap();
                std::io::Write::write_all(&mut f, l.as_bytes()).unwrap();
            }
            self.ply.run(args, timeout, cancel)
        }
    }

    /// The worker, run to its end against `lines` written as the pane
    /// goes (its `ls` lists no debug tab): what it said, and whether the
    /// events file is gone.
    fn run_to_end(tag: &str, lines: &'static str) -> (Vec<Said>, bool) {
        run_with(tag, lines, "[]", Duration::ZERO, QUIET)
    }

    /// `run_to_end` with `ls` listing `ls`, asked every `alive`, and
    /// `quiet`.
    fn run_with(
        tag: &str,
        lines: &'static str,
        ls: &str,
        alive: Duration,
        quiet: Duration,
    ) -> (Vec<Said>, bool) {
        let dir =
            std::env::temp_dir().join(format!("pluck-test-debug-run-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = crate::outside::private_dir(&dir).unwrap();
        let events = crate::outside::write_private(&dir, "issei-events", "jsonl", "").unwrap();
        let ply = WritesOnLs {
            ply: ply::tests::FakePly::new("ply 3.5.0\n", ls),
            events: events.clone(),
            lines: std::sync::Mutex::new(Some(lines)),
        };
        let j = Job {
            events: events.clone(),
            ..job()
        };
        let said = std::sync::Mutex::new(Vec::new());
        run(&ply, "test", &j, alive, quiet, &|s| {
            said.lock().unwrap().push(s)
        });
        let gone = !events.exists();
        let _ = std::fs::remove_dir_all(&dir);
        (said.into_inner().unwrap(), gone)
    }

    /// Issei says nothing (a pre-flight that hangs, a question in its
    /// pane) while its pane runs: said once after `quiet`, then `down`.
    #[test]
    fn nothing_from_issei_is_said_and_the_tailing_goes_on() {
        let ls = include_str!("../testdata/ply-3.23-spec-ls-issei.json");
        let (said, gone) = run_with(
            "hush",
            "{\"type\":\"down\"}\n",
            ls,
            Duration::from_millis(400),
            Duration::from_millis(50),
        );
        assert!(gone);
        let hush = Said::Note(Some("nothing from Issei in 50 ms; look at its tab".into()));
        assert_eq!(said.iter().filter(|s| **s == hush).count(), 1, "{said:?}");
        assert!(
            matches!(said.last(), Some(Said::Failed { why, .. }) if why.starts_with("the launch ended without saying why"))
        );
    }

    #[test]
    fn a_fail_written_as_the_pane_goes_is_read_before_the_file_goes() {
        let (said, gone) = run_to_end(
            "fail",
            "{\"type\":\"planned\",\"apps\":[{\"app\":\"api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"}]}\n\
             {\"type\":\"fail\",\"app\":\"api\",\"reason\":\"no venv at api/.venv\",\"tail\":[\"uv: no interpreter\"]}\n",
        );
        assert!(gone, "removed once read");
        assert_eq!(
            said.last(),
            Some(&Said::Failed {
                why: "the launch failed: api: no venv at api/.venv".into(),
                fails: vec![AppFail {
                    app: Some("api".into()),
                    reason: "no venv at api/.venv".into(),
                    tail: vec!["uv: no interpreter".into()],
                }],
                over: true,
            }),
            "{said:?}"
        );
        assert!(said.contains(&Said::Over));
        assert!(
            crate::brand::said()
                .contains("issei: debug - demo-shop: the launch failed: api: no venv at api/.venv (its last line is in the row's details)")
        );
    }

    /// Three apps' `fail`s, as Issei words them (two apps with no venv
    /// was the rehearsal): long, short, a path.
    const FAILS: [(&str, &str); 3] = [
        (
            "acme-api",
            "exited with code 1 before it was ready; python could not import a package (ModuleNotFoundError: No module named 'fastapi'): no venv; python resolves to /usr/bin/python3",
        ),
        ("api-vscode", "no venv"),
        (
            "acme-worker",
            "pre-flight: /Users/me/src/acme/acme-worker/.venv does not exist",
        ),
    ];

    /// The first `n` of `FAILS` as events (each with two lines of `tail`
    /// when `tail`), then `down`.
    fn fail_events(n: usize, tail: bool) -> &'static str {
        let mut ev = String::from(
            "{\"type\":\"planned\",\"apps\":[{\"app\":\"acme-api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"}]}\n",
        );
        for (app, reason) in &FAILS[..n] {
            let mut f = serde_json::json!({"type": "fail", "app": app, "reason": reason});
            if tail {
                f["tail"] = serde_json::json!([format!("{app} line 1"), "TOKEN=********"]);
            }
            ev.push_str(&format!("{f}\n"));
        }
        ev.push_str("{\"type\":\"down\"}\n");
        Box::leak(ev.into_boxed_str())
    }

    #[test]
    fn one_two_or_three_apps_failed_each_is_named_in_the_reason() {
        let one = "the launch failed: acme-api: exited with code 1 before it was ready; python could not import a package (ModuleNotFoundError: No module named 'fastapi'): no venv; python resolves to /usr/bin/python3";
        let two = "2 apps failed: acme-api: exited with code 1 before it was ready...; api-vscode: no venv";
        let three = "3 apps failed: acme-api: exited with code 1 before it was ready...; api-vscode: no venv; acme-worker: pre-flight: /Users/me/src/acme/acme-worker/.v...";
        for (n, want) in [(1, one), (2, two), (3, three)] {
            for tail in [true, false] {
                let (said, gone) = run_to_end(&format!("fails-{n}-{tail}"), fail_events(n, tail));
                assert!(gone);
                let Some(Said::Failed { why, fails, over }) = said.last() else {
                    panic!("{said:?}")
                };
                assert_eq!(why, want, "{n} {tail}");
                assert!(over);
                assert_eq!(fails.len(), n, "every fail is kept, app by app");
                for (f, (app, reason)) in fails.iter().zip(FAILS) {
                    assert_eq!(f.app.as_deref(), Some(app));
                    assert_eq!(f.reason, reason, "the whole reason, for the detail");
                    assert_eq!(f.tail.len(), if tail { 2 } else { 0 });
                }
                // Each app was said as its `fail` came.
                for (app, _) in &FAILS[..n] {
                    let start = format!("debug - demo-shop: {app}: ");
                    assert!(
                        said.iter()
                            .any(|s| matches!(s, Said::Line(l) if l.starts_with(&start))),
                        "{said:?}"
                    );
                }
                let lines = match (n, tail) {
                    (_, false) => String::new(),
                    (1, true) => " (its last 2 lines are in the row's details)".into(),
                    (n, true) => format!(" ({} lines of theirs are in the row's details)", 2 * n),
                };
                assert!(
                    crate::brand::said()
                        .contains(&format!("issei: debug - demo-shop: {want}{lines}")),
                    "{n} {tail}"
                );
            }
        }
    }

    #[test]
    fn a_second_fail_of_one_app_replaces_its_first_and_one_without_an_app_is_kept() {
        let fail = |app: Option<&str>, reason: &str| AppFail {
            app: app.map(str::to_string),
            reason: reason.into(),
            tail: Vec::new(),
        };
        assert_eq!(
            launch_failed(&[
                fail(None, "pre-flight failed"),
                fail(Some("api"), "no venv")
            ]),
            "the launch failed: pre-flight failed; api: no venv",
            "not all of them apps"
        );
        let (said, _) = run_to_end(
            "fails-again",
            "{\"type\":\"fail\",\"app\":\"api\",\"reason\":\"first\"}\n\
             {\"type\":\"fail\",\"app\":\"web\",\"reason\":\"no venv\"}\n\
             {\"type\":\"fail\",\"app\":\"api\",\"reason\":\"second\"}\n",
        );
        let Some(Said::Failed { why, .. }) = said.last() else {
            panic!("{said:?}")
        };
        assert_eq!(why, "2 apps failed: api: second; web: no venv");
        // A path with no word to cut at is cut where it reaches the bound.
        let long = fail(Some("a"), &format!("/{}", "x".repeat(80)));
        assert_eq!(
            launch_failed(&[long.clone(), long]),
            format!("2 apps failed: a: /{x}...; a: /{x}...", x = "x".repeat(44))
        );
    }

    #[test]
    fn a_tab_gone_with_nothing_said_tells_the_command_to_run_by_hand() {
        let (said, gone) = run_to_end("silent", "");
        assert!(gone);
        assert_eq!(
            said.last(),
            Some(&Said::Failed {
                why: "the launch ended without saying why; run it in a terminal: cd /Users/me/src/demo-shop && /x/issei launch demo-shop --env local --mode debug".into(),
                fails: Vec::new(),
                over: true,
            })
        );
        // A `down` before the debugger was ready names what it waited for.
        let (said, _) = run_to_end(
            "down",
            "{\"type\":\"planned\",\"apps\":[{\"app\":\"api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"}]}\n{\"type\":\"down\"}\n",
        );
        let Some(Said::Failed { why, .. }) = said.last() else {
            panic!("{said:?}")
        };
        assert!(
            why.starts_with("the launch ended before api reported ready, without saying why; run it in a terminal: cd "),
            "{why}"
        );
    }

    #[test]
    fn the_running_tab_is_found_by_its_panes_name_in_the_debug_session() {
        let ls = include_str!("../testdata/ply-3.23-spec-ls-issei.json");
        let all = ply::sessions(ls).unwrap();
        assert_eq!(running(&all, "demo-shop"), Some(12));
        assert_eq!(
            running(&all, "other"),
            None,
            "a title, not a name, is not it"
        );
    }

    // ───────── 3.48.0 ─────────

    /// The Issei pane is kept (`--keep`, before `--json`), so its last
    /// lines stay on screen when Issei ends.
    #[test]
    fn the_issei_pane_is_kept_when_issei_ends() {
        let a = tab_args(&job());
        let dash = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[10..dash], ["--keep", "--json"]);
        assert_eq!(a.iter().filter(|x| *x == "--keep").count(), 1);
        // Beside a kept Kludge pane too (3.52.0).
        let b = split_beside(&job(), 5, "kludge: demo-shop");
        let dash = b.iter().position(|x| x == "--").unwrap();
        assert_eq!(b[dash - 2..dash], ["--keep", "--json"]);
    }

    /// Issei 6.0.0's `debug_ready.entry` is read; Kludge 8.15.0 gets it as
    /// `--entry <app>=<file>`, an older Kludge never does.
    #[test]
    fn the_entry_file_goes_to_kludge_only_when_it_takes_it() {
        let line = r#"{"type":"debug_ready","app":"shop/api","adapter":"debugpy","port":5678,"cwd":"/r/api","entry":"/r/api/src/server.py"}"#;
        let Some(Event::Ready(r)) = event(line) else {
            panic!("a ready app")
        };
        assert_eq!(r.entry.as_deref(), Some("/r/api/src/server.py"));
        let none = r#"{"type":"debug_ready","app":"web","adapter":"node","port":9229,"cwd":"/r/web","entry":""}"#;
        let Some(Event::Ready(w)) = event(none) else {
            panic!("a ready app")
        };
        assert_eq!(w.entry, None, "an empty entry is none");
        let old = kludge_args(&job(), Side::Beside(1), &[r.clone(), w.clone()]);
        assert!(!old.contains(&"--entry".to_string()), "{old:?}");
        let j = Job {
            kludge_new: true,
            ..job()
        };
        let new = kludge_args(&j, Side::Beside(1), &[r, w]);
        let dash = new.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            new[dash + 1..],
            [
                "/x/kludge",
                "debug",
                "--set",
                "demo-shop",
                "--app",
                "shop-api=/r/api:5678:debugpy",
                "--app",
                "web=/r/web:9229:node",
                "--entry",
                "shop-api=/r/api/src/server.py"
            ]
        );
    }

    /// The reason goes on stdin: one line, ANSI gone, cut.
    #[test]
    fn the_ended_call_carries_the_reason_on_stdin_only() {
        assert_eq!(
            ended_args("demo shop", "shop/api"),
            [
                "debug",
                "--set",
                "demo-shop",
                "--ended",
                "shop-api",
                "--reason",
                "-"
            ]
        );
        assert_eq!(
            ended_reason("\n\x1b[31mexited 1\x1b[0m: address in use\nmore"),
            "exited 1: address in use\n"
        );
        let long = ended_reason(&"x".repeat(400));
        assert_eq!(long.chars().count(), ENDED_MAX + 4);
        assert!(long.ends_with("...\n"));
    }

    /// Kludge's `debug --set … --ended` as a fake: records each call
    /// with its stdin; exit 0.
    #[derive(Default)]
    struct EndedKludge {
        calls: std::sync::Mutex<Vec<(Vec<String>, String)>>,
        /// Each flag's exit and stderr (`--relaunch`, `--close`,
        /// `--ended`); one not named exits 0.
        answers: Vec<(&'static str, i32, &'static str)>,
        /// Each call, as `kludge <flag>`, in one sequence with Ply's.
        seq: Option<std::sync::Arc<std::sync::Mutex<Vec<String>>>>,
    }

    impl Runner for EndedKludge {
        fn run(
            &self,
            args: &[String],
            timeout: Duration,
            cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            self.run_in(args, None, timeout, cancel)
        }

        fn run_in(
            &self,
            args: &[String],
            input: Option<&[u8]>,
            _timeout: Duration,
            _cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            self.calls.lock().unwrap().push((
                args.to_vec(),
                String::from_utf8_lossy(input.unwrap_or_default()).into_owned(),
            ));
            if let Some(seq) = &self.seq {
                seq.lock().unwrap().push(format!("kludge {}", args[3]));
            }
            match self
                .answers
                .iter()
                .find(|(f, ..)| args.iter().any(|a| a == f))
            {
                Some((_, code, err)) if *code != 0 => (
                    Some(*code),
                    Err(crate::command::Failure::Exit(err.to_string())),
                ),
                _ => (
                    Some(0),
                    Ok(crate::command::Output {
                        text: String::new(),
                        truncated: false,
                        stderr: String::new(),
                    }),
                ),
            }
        }
    }

    /// A fake Ply putting each call, as `ply <cmd> [--split dir]`, in
    /// one sequence with Kludge's.
    struct SeqPly {
        ply: ply::tests::FakePly,
        seq: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Runner for SeqPly {
        fn run(
            &self,
            args: &[String],
            timeout: Duration,
            cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            let mut said = format!("ply {}", args[0]);
            if let Some(i) = args.iter().position(|a| a == "--split") {
                said.push_str(&format!(" --split {}", args[i + 1]));
            }
            if args[0] == "close-pane" {
                said.push_str(&format!(" {}", args[1]));
            }
            if args[0] != "ls" {
                self.seq.lock().unwrap().push(said);
            }
            self.ply.run(args, timeout, cancel)
        }
    }

    /// What one Debug of the set did, run to its end.
    struct Reran {
        said: Vec<Said>,
        /// Kludge's calls, with their stdin.
        kludge: Vec<(Vec<String>, String)>,
        /// Ply's calls.
        ply: Vec<Vec<String>>,
        /// Both, in order (no `ls`).
        seq: Vec<String>,
    }

    /// The worker run to its end for a new Debug: `before` what `ply ls`
    /// lists until the new launch opens, `after` from then on; Issei
    /// writes `lines`; Kludge `new` or not, answering `answers`.
    fn rerun(
        tag: &str,
        before: serde_json::Value,
        after: serde_json::Value,
        lines: &str,
        new: bool,
        answers: Vec<(&'static str, i32, &'static str)>,
    ) -> Reran {
        rerun_on(tag, before, after, lines, new, answers, &Route::Kludge)
    }

    /// `rerun` on `route` (3.48.0: the editor route's panes too).
    fn rerun_on(
        tag: &str,
        before: serde_json::Value,
        after: serde_json::Value,
        lines: &str,
        new: bool,
        answers: Vec<(&'static str, i32, &'static str)>,
        route: &Route,
    ) -> Reran {
        rerun_refusing(tag, before, after, lines, new, answers, route, Vec::new())
    }

    /// `rerun_on`, Ply refusing each `run --at` with `at_errs` in turn
    /// (3.52.0: a split it will not make).
    #[allow(clippy::too_many_arguments)]
    fn rerun_refusing(
        tag: &str,
        before: serde_json::Value,
        after: serde_json::Value,
        lines: &str,
        new: bool,
        answers: Vec<(&'static str, i32, &'static str)>,
        route: &Route,
        at_errs: Vec<&'static str>,
    ) -> Reran {
        let dir = std::env::temp_dir().join(format!(
            "pluck-test-debug-rerun-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = crate::outside::private_dir(&dir).unwrap();
        let events = crate::outside::write_private(&dir, "issei-events", "jsonl", lines).unwrap();
        let seq = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let fake = ply::tests::FakePly::new("ply 3.5.0\n", &before.to_string());
        *fake.ls_after_run.lock().unwrap() = Some(after.to_string());
        *fake.at_errs.lock().unwrap() = at_errs;
        let ply = SeqPly {
            ply: fake,
            seq: seq.clone(),
        };
        let kludge = EndedKludge {
            answers,
            seq: Some(seq.clone()),
            ..EndedKludge::default()
        };
        let j = Job {
            events,
            kludge_new: new,
            ..job()
        };
        let said = std::sync::Mutex::new(Vec::new());
        run_routed(
            &ply,
            "test",
            &j,
            route,
            Some(&kludge),
            Duration::from_secs(60),
            QUIET,
            &|s| said.lock().unwrap().push(s),
        );
        let _ = std::fs::remove_dir_all(&dir);
        let seq = seq.lock().unwrap().clone();
        Reran {
            said: said.into_inner().unwrap(),
            kludge: kludge.calls.into_inner().unwrap(),
            ply: ply.ply.calls(),
            seq,
        }
    }

    /// A pane of `ply ls --json`.
    fn pane(id: u64, name: &str, process: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "name": name, "process": process, "idle": false})
    }

    /// Live session `debug` with these tabs' panes.
    fn debug_ls(tabs: Vec<Vec<serde_json::Value>>) -> serde_json::Value {
        let tabs: Vec<serde_json::Value> = tabs
            .into_iter()
            .enumerate()
            .map(|(i, panes)| serde_json::json!({"index": i, "panes": panes}))
            .collect();
        serde_json::json!([{"name": "issei", "live": true, "tabs": tabs}])
    }

    const KLUDGE_PANE: &str = "kludge: demo-shop";
    const ISSEI_PANE: &str = "debug - demo-shop";

    /// The new run's events: api ready on a new port with its entry,
    /// then `down`.
    const READY_AGAIN: &str = "{\"type\":\"planned\",\"apps\":[{\"app\":\"api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"}]}\n\
         {\"type\":\"debug_ready\",\"app\":\"api\",\"adapter\":\"debugpy\",\"port\":5690,\"cwd\":\"/r/api\",\"entry\":\"/r/api/main.py\"}\n\
         {\"type\":\"down\"}\n";

    /// What Kludge 8.15.0 says when its running server is older.
    const MISMATCH: &str =
        "kludge: the running server is 8.14.0 and this is 8.15.0; run: kludge server restart\n";

    /// The Ply calls that open a Kludge pane (`kludge_args`).
    fn kludge_panes(r: &Reran) -> usize {
        r.ply
            .iter()
            .filter(|c| {
                c[0] == "run"
                    && c.windows(2)
                        .any(|w| w[0] == "--title" && w[1] == KLUDGE_PANE)
            })
            .count()
    }

    /// 3.52.0: every split a Debug asks of Ply is `--at` a pane Pluck
    /// named for this target, checked by Ply (`--at-title`): its new
    /// Issei pane, or the Kludge or editor pane it kept. Never a tab the
    /// user works in, never the focused pane.
    fn splits_only_its_own(r: &Reran) {
        for c in r.ply.iter().filter(|c| c.iter().any(|a| a == "--split")) {
            let at = c.iter().position(|a| a == "--at").expect("--at");
            assert!(c[at + 1].parse::<u64>().is_ok(), "{c:?}");
            let t = c
                .iter()
                .position(|a| a == "--at-title")
                .expect("--at-title");
            assert!(
                [ISSEI_PANE, KLUDGE_PANE, "editor: demo-shop"].contains(&c[t + 1].as_str()),
                "{c:?}"
            );
            assert!(!c.iter().any(|a| a == "--tab" || a == "--new"), "{c:?}");
        }
    }

    /// The one Debug run after the last was stopped (its Issei pane
    /// closed, Kludge left alone in its tab): 3.52.0, Issei goes right of
    /// the kept Kludge pane, 35 %, in its tab (3.50.0: a new tab), so the
    /// tab is Kludge left and Issei right as a fresh Debug's; Kludge is
    /// told the new run and gone to, no second Kludge pane.
    #[test]
    fn stop_then_debug_reuses_the_kludge_pane() {
        let before = debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        let after = debug_ls(vec![vec![
            pane(5, KLUDGE_PANE, "kludge"),
            pane(1, ISSEI_PANE, "issei"),
        ]]);
        let r = rerun("stop", before, after, READY_AGAIN, true, Vec::new());
        let runs: Vec<&Vec<String>> = r.ply.iter().filter(|c| c[0] == "run").collect();
        assert_eq!(runs.len(), 1, "Issei only: {runs:?}");
        let j = job();
        let want = split_beside(&j, 5, KLUDGE_PANE);
        let dash = want.iter().position(|a| a == "--").unwrap();
        assert!(want[..dash].contains(&"--keep".to_string()));
        assert_eq!(want[dash + 1..dash + 8], j.issei[..]);
        // The events file is the run's own (a scratch one here).
        assert_eq!(runs[0][..dash], want[..dash]);
        assert_eq!(r.seq[..2], ["ply run --split right", "kludge --relaunch"]);
        splits_only_its_own(&r);
        assert_eq!(kludge_panes(&r), 0, "no second Kludge pane");
        assert!(!r.ply.iter().any(|c| c[0] == "close-pane"), "{:?}", r.ply);
        // Kludge's tab is gone to once it is told the new run.
        assert!(
            r.ply.iter().any(|c| c[0] == "focus-pane"
                && c[1] == "5"
                && c.contains(&KLUDGE_PANE.to_string())),
            "{:?}",
            r.ply
        );
        // Kludge told the new port and the entry, then the end.
        assert_eq!(
            r.kludge[0].0,
            [
                "debug",
                "--set",
                "demo-shop",
                "--relaunch",
                "--app",
                "api=/r/api:5690:debugpy",
                "--entry",
                "api=/r/api/main.py"
            ]
        );
        assert_eq!(r.kludge[0].1, "", "nothing on stdin");
        assert!(!r.kludge.iter().any(|(a, _)| a[3] == "--close"));
        assert_eq!(
            r.said.iter().find(|s| matches!(s, Said::Kludge(..))),
            Some(&Said::Kludge(
                ply::Started {
                    pane: 5,
                    session: SESSION.into(),
                    tab: 0
                },
                None
            ))
        );
        assert_eq!(ended_only(r.kludge).len(), 1, "told api's run ended");
    }

    /// I-1: a kept Kludge pane is told this launch ended when no debugger
    /// listened, so it never shows the last run as current. Refused at
    /// pre-flight (a `fail` with no app, nothing planned): each app this
    /// Debug asked for, the refusal as the reason. An app planned that
    /// failed first: its own reason. Never `--relaunch`, never a second
    /// Kludge pane; an older Kludge (nothing kept) is told nothing.
    #[test]
    fn a_launch_that_never_listened_tells_the_kept_kludge_pane() {
        let before = || debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        let after = || {
            debug_ls(vec![vec![
                pane(5, KLUDGE_PANE, "kludge"),
                pane(1, ISSEI_PANE, "issei"),
            ]])
        };
        let refused = "{\"type\":\"fail\",\"reason\":\"port 5678 is in use by pid 4242\"}\n{\"type\":\"down\"}\n";
        let r = rerun("refused", before(), after(), refused, true, Vec::new());
        assert_eq!(kludge_panes(&r), 0);
        assert!(!r.kludge.iter().any(|(a, _)| a[3] == "--relaunch"));
        let ended = ended_only(r.kludge);
        assert_eq!(
            ended,
            [(
                ended_args("demo-shop", "api"),
                "the launch failed: port 5678 is in use by pid 4242\n".to_string()
            )]
        );
        let failed = "{\"type\":\"planned\",\"apps\":[{\"app\":\"api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"},{\"app\":\"web\",\"mode\":\"debug\",\"adapter\":\"node\"}]}\n\
             {\"type\":\"fail\",\"app\":\"api\",\"reason\":\"no venv at .venv\"}\n\
             {\"type\":\"down\"}\n";
        let r = rerun("failed-first", before(), after(), failed, true, Vec::new());
        let ended = ended_only(r.kludge);
        assert_eq!(
            ended,
            [
                (ended_args("demo-shop", "api"), "no venv at .venv\n".into()),
                (
                    ended_args("demo-shop", "web"),
                    "the launch failed: api: no venv at .venv\n".into()
                ),
            ]
        );
        let r = rerun("refused-old", before(), after(), refused, false, Vec::new());
        assert!(r.kludge.is_empty(), "{:?}", r.kludge);
    }

    /// E-1(a): a running launch whose left pane was closed by hand is
    /// found (`left_closed`) and the pane put back: Kludge with
    /// `--join` (it attaches to the set's session), a terminal editor
    /// with its own argv, a GUI editor nothing; the new pane is what gets
    /// focused. A Kludge that exits at once (the join refused) is said
    /// with the command to run by hand; an older Kludge is said, nothing
    /// run.
    #[test]
    fn a_closed_left_pane_of_a_running_launch_is_put_back() {
        let alone = debug_ls(vec![vec![pane(7, ISSEI_PANE, "issei")]]);
        let all = ply::sessions(&alone.to_string()).unwrap();
        assert!(left_closed(&all, "demo-shop", 7));
        assert!(!left_closed(&all, "demo-shop", 8), "not listed");
        for left in [KLUDGE_PANE, "editor: demo-shop"] {
            let both = debug_ls(vec![vec![pane(5, left, "x"), pane(7, ISSEI_PANE, "issei")]]);
            let all = ply::sessions(&both.to_string()).unwrap();
            assert!(!left_closed(&all, "demo-shop", 7), "{left}");
            // 3.50.0: in a tab of its own, it is there all the same.
            let own = debug_ls(vec![
                vec![pane(5, left, "x")],
                vec![pane(7, ISSEI_PANE, "issei")],
            ]);
            let all = ply::sessions(&own.to_string()).unwrap();
            assert!(!left_closed(&all, "demo-shop", 7), "{left}");
            assert_eq!(side_pane(&all, "demo-shop"), Some((5, left.to_string())));
        }
        assert_eq!(side_pane(&all, "demo-shop"), None);
        // The fake's `run` answers pane 1, session demo, tab 1.
        let back = |left: &str, process: &str| {
            let p = ply::tests::FakePly::new("ply 3.5.0\n", &alone.to_string());
            let listed = serde_json::json!([{"name": "demo", "live": true, "tabs": [
                {"index": 1, "panes": [pane(1, left, process)]},
            ]}]);
            *p.ls_after_run.lock().unwrap() = Some(listed.to_string());
            p
        };
        let j = Job {
            kludge_new: true,
            ..job()
        };
        let p = back(KLUDGE_PANE, "kludge");
        let got = reopen_left(&p, "test", &j, 7, &Route::Kludge, Duration::ZERO);
        assert_eq!(
            got,
            Reopened {
                pane: Some((1, KLUDGE_PANE.into())),
                line: Some("kludge: demo-shop: put back left of Issei (tab 2)".into()),
            }
        );
        let runs: Vec<Vec<String>> = p.calls().into_iter().filter(|c| c[0] == "run").collect();
        assert_eq!(runs, [join_args(&j, Side::Beside(7))]);
        let dash = runs[0].iter().position(|a| a == "--").unwrap();
        // 3.52.0: left of the running Issei pane again (3.50.0: a tab).
        assert_eq!(
            runs[0][..14],
            [
                "run",
                "issei",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "7",
                "--at-title",
                "debug - demo-shop",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "kludge: demo-shop"
            ]
        );
        assert_eq!(
            runs[0][dash + 1..],
            ["/x/kludge", "debug", "--set", "demo-shop", "--join"]
        );
        // Ply refuses the split (Issei's pane floated meanwhile): a tab
        // of its own, said.
        let p = back(KLUDGE_PANE, "kludge");
        *p.at_errs.lock().unwrap() = vec!["Error: run: pane 7 is floating; split a tiled pane\n"];
        let got = reopen_left(&p, "test", &j, 7, &Route::Kludge, Duration::ZERO);
        assert_eq!(got.pane, Some((1, KLUDGE_PANE.into())));
        let line = got.line.unwrap();
        assert!(
            line.starts_with("kludge: demo-shop: put back in a tab of its own, not beside Issei (")
                && line.contains("pane 7 is floating")
                && line.ends_with("(tab 2)"),
            "{line}"
        );
        let runs: Vec<Vec<String>> = p.calls().into_iter().filter(|c| c[0] == "run").collect();
        assert_eq!(
            runs,
            [join_args(&j, Side::Beside(7)), join_args(&j, Side::Tab)]
        );
        assert_eq!(runs[1][..4], ["run", "issei", "--new", "--tab"]);
        // Kludge gone at once: said, with the command.
        let p = back("someone else", "zsh");
        let got = reopen_left(&p, "test", &j, 7, &Route::Kludge, Duration::ZERO);
        assert_eq!(got.pane, None);
        assert_eq!(
            got.line.as_deref(),
            Some(
                "kludge: demo-shop: exited at once; to see why, run in a terminal: cd /Users/me/src/demo-shop && /x/kludge debug --set demo-shop --join"
            )
        );
        // An older Kludge: nothing run, said.
        let p = back(KLUDGE_PANE, "kludge");
        let got = reopen_left(&p, "test", &job(), 7, &Route::Kludge, Duration::ZERO);
        assert_eq!(got.pane, None);
        assert!(
            got.line
                .unwrap()
                .contains("Kludge 8.15 or later puts it back")
        );
        assert!(!p.calls().iter().any(|c| c[0] == "run"));
        // A terminal editor: its pane again, its argv.
        let p = back("editor: demo-shop", "hx");
        let route = editor_route("hx", true);
        let got = reopen_left(&p, "test", &j, 7, &route, Duration::ZERO);
        assert_eq!(got.pane, Some((1, "editor: demo-shop".into())));
        let run = p.calls().into_iter().find(|c| c[0] == "run").unwrap();
        let dash = run.iter().position(|a| a == "--").unwrap();
        assert_eq!(run[dash + 1..], ["hx", "/Users/me/src/demo-shop"]);
        assert_eq!(run[2..8], ["--split", "left", "--size", "65%", "--at", "7"]);
        // A GUI editor: no pane, nothing said.
        let p = back("x", "x");
        let got = reopen_left(
            &p,
            "test",
            &j,
            7,
            &editor_route("code", false),
            Duration::ZERO,
        );
        assert_eq!(
            got,
            Reopened {
                pane: None,
                line: None
            }
        );
        assert!(p.calls().is_empty() || !p.calls().iter().any(|c| c[0] == "run"));
    }

    /// G-1: a listing taken while Ply is still closing an old tab's
    /// panes counts that tab as gone, so the footers name one tab; a
    /// listing without them keeps the tab; a tab with a pane left stays.
    #[test]
    fn the_tab_number_counts_a_tab_whose_panes_are_closing() {
        let ls = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let all = ply::sessions(&ls.to_string()).unwrap();
        assert_eq!(tab_after_closing(&all, SESSION, 1, &[5]), 0);
        assert_eq!(tab_after_closing(&all, SESSION, 1, &[]), 1);
        let kept = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge"), pane(6, "other", "zsh")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let all = ply::sessions(&kept.to_string()).unwrap();
        assert_eq!(tab_after_closing(&all, SESSION, 1, &[5]), 1);
        assert_eq!(debug_tabs(&all), 2);
        assert_eq!(debug_tabs(&[]), 0);
    }

    /// G-1 through the worker: a stray old Kludge pane's tab, still
    /// listed while it closes, does not make the footer name tab 2.
    /// 3.50.0: every Debug opens a new tab (3.52.0: but for one beside a
    /// kept Kludge pane), so "opened a new debug tab" (E-1(b), said when a
    /// tab was appended rather than reused) is no longer said.
    #[test]
    fn a_new_tab_is_named_as_it_will_be() {
        let other = debug_ls(vec![vec![pane(3, "debug - other", "issei")]]);
        let after = debug_ls(vec![
            vec![pane(3, "debug - other", "issei")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let r = rerun("appended", other, after, READY_AGAIN, true, Vec::new());
        splits_only_its_own(&r);
        assert!(
            !r.said
                .iter()
                .any(|s| matches!(s, Said::Line(l) if l.starts_with("opened a new")))
        );
        // The first Debug in an empty debug session says nothing of it.
        let r = rerun(
            "first",
            serde_json::json!([]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            Vec::new(),
        );
        assert!(
            !r.said
                .iter()
                .any(|s| matches!(s, Said::Line(l) if l.starts_with("opened a new")))
        );
        // Old Kludge 8.14 (nothing reused): its stray pane's tab is
        // closed; Ply still lists it - the footer names tab 1, as
        // Kludge's will.
        let before = debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        // The fake's `run` answers session `demo`: the same two tabs are
        // listed there too, as Ply would list the run's own session.
        let mut lagging = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let mut demo = lagging[0].clone();
        demo["name"] = "demo".into();
        lagging.as_array_mut().unwrap().push(demo);
        let r = rerun("lag", before, lagging, READY_AGAIN, false, Vec::new());
        assert!(
            r.seq.contains(&"ply close-pane 5".to_string()),
            "{:?}",
            r.seq
        );
        let started = r.said.iter().find_map(|s| match s {
            Said::Started(st) => Some(st.tab),
            _ => None,
        });
        assert_eq!(started, Some(0), "{:?}", r.said);
    }

    /// The run ended by itself: its Issei pane kept (held by `ply`)
    /// right of Kludge. 3.52.0 (as 3.48.0): that held pane is closed
    /// first, then the new Issei goes right of Kludge in the same tab,
    /// and Kludge is told the run: the tab ends Kludge left, Issei right.
    #[test]
    fn debug_after_the_app_ended_closes_the_kept_pane_and_reuses_kludge() {
        let before = debug_ls(vec![vec![
            pane(5, KLUDGE_PANE, "kludge"),
            pane(4, ISSEI_PANE, "ply"),
        ]]);
        let after = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge"), pane(4, ISSEI_PANE, "ply")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let r = rerun("ended", before, after, READY_AGAIN, true, Vec::new());
        splits_only_its_own(&r);
        assert_eq!(
            r.seq[..3],
            [
                "ply close-pane 4",
                "ply run --split right",
                "kludge --relaunch"
            ],
            "{:?}",
            r.seq
        );
        assert_eq!(r.seq.iter().filter(|c| *c == "ply close-pane 4").count(), 1);
        assert!(
            r.ply
                .contains(&ply::close_args(SESSION, 4, ISSEI_PANE, true))
        );
        assert_eq!(kludge_panes(&r), 0);
        assert!(!r.seq.contains(&"ply close-pane 5".to_string()));
    }

    /// No session holds the set any more (exit 1): the kept Kludge pane
    /// is closed and a new one opens left of Issei (3.52.0; 3.50.0: in a
    /// tab of its own).
    #[test]
    fn relaunch_refused_closes_the_old_kludge_pane_and_opens_a_new_one() {
        let before = debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        let after = debug_ls(vec![vec![
            pane(5, KLUDGE_PANE, "kludge"),
            pane(1, ISSEI_PANE, "issei"),
        ]]);
        let r = rerun(
            "none",
            before,
            after,
            READY_AGAIN,
            true,
            vec![(
                "--relaunch",
                1,
                "debug set demo-shop: no session holds it\n",
            )],
        );
        assert_eq!(
            r.seq[..5],
            [
                "ply run --split right",
                "kludge --relaunch",
                "ply close-pane 5",
                "kludge --close",
                "ply run --split left"
            ],
            "{:?}",
            r.seq
        );
        splits_only_its_own(&r);
        assert_eq!(kludge_panes(&r), 1);
    }

    /// 3.52.0: Ply refuses to split Kludge in beside Issei (that pane
    /// changed, floats, is gone): Kludge opens in a tab of its
    /// own (3.50.0's), and Pluck says why. A refusal only: anything else
    /// (a timeout, which may have started it) is not tried again.
    #[test]
    fn a_refused_split_puts_kludge_in_a_tab_of_its_own_and_says_why() {
        let r = rerun_refusing(
            "split-refused",
            debug_ls(vec![]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            Vec::new(),
            &Route::Kludge,
            vec!["Error: run: pane 1 changed; try again\n"],
        );
        assert_eq!(
            r.seq[..4],
            [
                "ply run",
                "kludge --close",
                "ply run --split left",
                "ply run"
            ],
            "{:?}",
            r.seq
        );
        let runs: Vec<&Vec<String>> = r.ply.iter().filter(|c| c[0] == "run").collect();
        let tail = runs[2].iter().position(|a| a == "--").unwrap();
        assert_eq!(
            runs[2][..tail],
            kludge_args(&job(), Side::Tab, &[])[..tail],
            "{:?}",
            runs[2]
        );
        let why = r.said.iter().find_map(|s| match s {
            Said::Kludge(_, why) => Some(why.clone()),
            _ => None,
        });
        let why = why.flatten().expect("said why");
        assert!(
            why.starts_with("not beside Issei (") && why.contains("pane 1 changed"),
            "{why}"
        );
        // Without a refusal, nothing is said of it.
        let r = rerun(
            "split-made",
            debug_ls(vec![]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            Vec::new(),
        );
        assert!(
            r.said.iter().any(|s| matches!(s, Said::Kludge(_, None))),
            "{:?}",
            r.said
        );
        // A timeout is not a refusal: not tried again as a tab.
        struct Slow(std::sync::Mutex<usize>);
        impl Runner for Slow {
            fn run(
                &self,
                _: &[String],
                _: Duration,
                _: Option<&std::sync::atomic::AtomicBool>,
            ) -> (
                Option<i32>,
                Result<crate::command::Output, crate::command::Failure>,
            ) {
                *self.0.lock().unwrap() += 1;
                (None, Err(crate::command::Failure::TimedOut))
            }
        }
        let slow = Slow(std::sync::Mutex::new(0));
        let j = job();
        let args = |side| kludge_args(&j, side, &[]);
        assert!(open_side(&slow, "test", &j, 1, &args, "Kludge").is_err());
        assert_eq!(*slow.0.lock().unwrap(), 1, "asked once");
    }

    /// 3.52.0: Ply will not split the new Issei in beside the kept Kludge
    /// pane (it floats now): Issei opens in a new tab, the kept pane is
    /// closed, and a new Kludge opens left of the new Issei, so the
    /// layout is the same either way.
    #[test]
    fn a_kept_pane_ply_will_not_split_is_replaced_beside_the_new_issei() {
        let before = debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        let after = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let r = rerun_refusing(
            "beside-refused",
            before,
            after,
            READY_AGAIN,
            true,
            Vec::new(),
            &Route::Kludge,
            vec!["Error: run: pane 5 is floating; split a tiled pane\n"],
        );
        assert_eq!(
            r.seq[..5],
            [
                "ply run --split right",
                "ply run",
                "ply close-pane 5",
                "kludge --close",
                "ply run --split left"
            ],
            "{:?}",
            r.seq
        );
        splits_only_its_own(&r);
        assert!(!r.kludge.iter().any(|(a, _)| a[3] == "--relaunch"));
        assert_eq!(kludge_panes(&r), 1);
        let runs: Vec<&Vec<String>> = r.ply.iter().filter(|c| c[0] == "run").collect();
        assert_eq!(
            runs[1][..6],
            ["run", "issei", "--new", "--tab", "--tiling", "manual"]
        );
    }

    /// 3.52.0: a Kludge or terminal editor pane in a tab of its own (the
    /// layout of Pluck 3.50.0 and 3.51.0) is not reused: once the new tab
    /// is open it is closed, and a new one opens left of the new Issei,
    /// so an upgrade ends in the one layout.
    #[test]
    fn an_old_tab_of_its_own_is_closed_and_the_new_pane_opens_beside_issei() {
        let tabbed = |side: &str, process: &str, also: Vec<serde_json::Value>| {
            let own = if side == KLUDGE_PANE {
                "kludge - demo-shop"
            } else {
                "editor - demo-shop"
            };
            let mut tabs = vec![
                serde_json::json!({"index": 0, "name": own, "panes": [pane(5, side, process)]}),
                serde_json::json!({"index": 1, "name": ISSEI_PANE, "panes": [pane(4, ISSEI_PANE, "ply")]}),
            ];
            for (i, p) in also.into_iter().enumerate() {
                tabs.push(serde_json::json!({"index": 2 + i, "name": ISSEI_PANE, "panes": [p]}));
            }
            serde_json::json!([{"name": "issei", "live": true, "tabs": tabs}])
        };
        let all = ply::sessions(&tabbed(KLUDGE_PANE, "kludge", vec![]).to_string()).unwrap();
        assert_eq!(reusable_left(&all, "demo-shop", KLUDGE_PANE), None);
        assert_eq!(
            old_side_tabs(&all, "demo-shop", 1),
            [(5, KLUDGE_PANE.to_string())]
        );
        let r = rerun(
            "old-tab",
            tabbed(KLUDGE_PANE, "kludge", vec![]),
            tabbed(KLUDGE_PANE, "kludge", vec![pane(1, ISSEI_PANE, "issei")]),
            READY_AGAIN,
            true,
            Vec::new(),
        );
        assert_eq!(
            r.seq[..5],
            [
                "ply run",
                "ply close-pane 4",
                "ply close-pane 5",
                "kludge --close",
                "ply run --split left"
            ],
            "{:?}",
            r.seq
        );
        assert!(
            r.ply
                .contains(&ply::close_args(SESSION, 5, KLUDGE_PANE, true))
        );
        splits_only_its_own(&r);
        // A terminal editor's old tab the same.
        let ed = "editor: demo-shop";
        let r = rerun_on(
            "old-editor-tab",
            tabbed(ed, "nvim", vec![]),
            tabbed(ed, "nvim", vec![pane(1, ISSEI_PANE, "issei")]),
            READY_AGAIN,
            true,
            Vec::new(),
            &editor_route("nvim", true),
        );
        assert_eq!(
            r.seq,
            [
                "ply run",
                "ply close-pane 4",
                "ply close-pane 5",
                "ply run --split left"
            ],
            "{:?}",
            r.seq
        );
    }

    /// Kludge's running server speaks another protocol (exit 3): its
    /// line in the footer, once; no Kludge pane, the old one left as is.
    #[test]
    fn a_protocol_mismatch_is_said_and_no_kludge_pane_opens() {
        let before = debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        let after = debug_ls(vec![vec![
            pane(5, KLUDGE_PANE, "kludge"),
            pane(1, ISSEI_PANE, "issei"),
        ]]);
        let r = rerun(
            "mismatch",
            before.clone(),
            after.clone(),
            READY_AGAIN,
            true,
            vec![("--relaunch", 3, MISMATCH), ("--ended", 3, MISMATCH)],
        );
        let line = "debug - demo-shop: kludge: the running server is 8.14.0 and this is 8.15.0; run: kludge server restart";
        let said: Vec<&Said> = r
            .said
            .iter()
            .filter(|s| matches!(s, Said::Line(l) if l.contains("server restart")))
            .collect();
        assert_eq!(said, [&Said::Line(line.into())], "{:?}", r.said);
        assert_eq!(kludge_panes(&r), 0);
        assert!(!r.said.iter().any(|s| matches!(s, Said::Kludge(..))));
        assert!(!r.ply.iter().any(|c| c[0] == "close-pane"));
        assert!(
            !r.kludge.iter().any(|(a, _)| a[3] == "--close"),
            "{:?}",
            r.kludge
        );
        assert!(crate::brand::said().contains(&format!(
            "issei: debug - demo-shop: Kludge: {}",
            MISMATCH.trim()
        )));
        // The same from `--close`, with no Kludge pane to reuse.
        let r = rerun(
            "mismatch-close",
            debug_ls(vec![]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            vec![("--close", 3, MISMATCH)],
        );
        assert_eq!(kludge_panes(&r), 0);
        assert!(r.said.contains(&Said::Line(line.into())), "{:?}", r.said);
    }

    /// No Kludge pane, but a session left holding the set (its pane
    /// closed by hand): ended with `--close` before the new pane opens.
    #[test]
    fn a_detached_session_is_closed_before_a_new_kludge_pane_opens() {
        let r = rerun(
            "detached",
            debug_ls(vec![]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            Vec::new(),
        );
        assert_eq!(
            r.seq[..3],
            ["ply run", "kludge --close", "ply run --split left"],
            "{:?}",
            r.seq
        );
        assert_eq!(r.kludge[0], (close_set_args("demo-shop"), String::new()));
        assert_eq!(
            close_set_args("demo shop"),
            ["debug", "--set", "demo-shop", "--close"]
        );
    }

    /// An older Kludge: never reused, never `--relaunch` or `--close`;
    /// its pane is closed once the new tab is open, before Kludge again.
    #[test]
    fn an_older_kludges_pane_is_closed_and_never_reused() {
        let before = debug_ls(vec![vec![pane(5, KLUDGE_PANE, "kludge")]]);
        let after = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let r = rerun("old", before, after, READY_AGAIN, false, Vec::new());
        assert!(r.kludge.is_empty(), "{:?}", r.kludge);
        assert_eq!(
            r.seq[..3],
            ["ply run", "ply close-pane 5", "ply run --split left"],
            "{:?}",
            r.seq
        );
        assert_eq!(
            r.ply.iter().find(|c| c[0] == "run").unwrap()[..4],
            ["run", "issei", "--new", "--tab"]
        );
    }

    /// 3.48.0, the user's rule, case 1: a debug tab is named for what was
    /// launched, the same string every time; the tab itself carries the
    /// name with a Ply that takes `--tab-title`. 3.49.0, the user's
    /// "debug - appname/profilename": a project by its slug, a profile by
    /// its name, `<name> (profile)` when a project has that name (so it is
    /// still another tab and another Kludge set).
    #[test]
    fn a_debug_tab_is_named_for_its_target_every_time() {
        let slugs = ["shop", "web"];
        let project = target_name(Some("shop"), None, &slugs);
        let profile = target_name(None, Some("shop"), &slugs);
        let lone = target_name(None, Some("nightly"), &slugs);
        assert_eq!(tab_title(&project), "debug - shop");
        assert_eq!(tab_title(&profile), "debug - shop (profile)");
        assert_eq!(tab_title(&lone), "debug - nightly");
        assert_eq!(kind_title("run", &profile), "run - shop (profile)");
        assert_eq!(set_name(&profile), "shop--profile-");
        assert_ne!(set_name(&project), set_name(&profile));
        assert_eq!(
            target_name(None, Some("shop"), &slugs),
            profile,
            "the same each time"
        );
        let named = Job {
            tab_named: true,
            ..job()
        };
        let a = tab_args(&named);
        let at = a.iter().position(|x| x == "--title").unwrap();
        assert_eq!(
            a[..at + 4],
            [
                "run",
                "issei",
                "--new",
                "--tab",
                "--tiling",
                "manual",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "debug - demo-shop",
                "--tab-title",
                "debug - demo-shop"
            ]
        );
        assert!(
            !tab_args(&job()).contains(&"--tab-title".to_string()),
            "an older Ply is not given it"
        );
        // 3.52.0: Kludge and a terminal editor are panes of that tab (a
        // split takes no `--tab-title`); in the fallback, a tab of their
        // own, named (3.50.0).
        for (a, t) in [
            (kludge_args(&named, Side::Tab, &[]), "kludge - demo-shop"),
            (
                editor_args(&named, Side::Tab, &["nvim".into()]),
                "editor - demo-shop",
            ),
        ] {
            let i = a.iter().position(|x| x == "--tab-title").expect("named");
            assert_eq!(a[i + 1], t, "{a:?}");
            assert!(!a.iter().any(|x| x == "--split" || x == "--at"), "{a:?}");
        }
        for a in [
            kludge_args(&named, Side::Beside(1), &[]),
            editor_args(&named, Side::Beside(1), &["nvim".into()]),
            split_beside(&named, 5, KLUDGE_PANE),
        ] {
            assert!(
                !a.iter()
                    .any(|x| x == "--tab-title" || x == "--tab" || x == "--tiling"),
                "{a:?}"
            );
        }
    }

    /// Case 2: another target's tab in session `debug`: Debug adds a tab
    /// to that session (`--new` only makes it when missing), closes and
    /// reuses nothing of the other target's.
    #[test]
    fn a_second_target_adds_a_tab_to_the_debug_session() {
        let other = vec![
            pane(41, "kludge: other", "kludge"),
            pane(40, "debug - other", "issei"),
        ];
        let before = debug_ls(vec![other.clone()]);
        let after = debug_ls(vec![other, vec![pane(1, ISSEI_PANE, "issei")]]);
        let r = rerun("second", before, after, READY_AGAIN, true, Vec::new());
        let runs: Vec<&Vec<String>> = r.ply.iter().filter(|c| c[0] == "run").collect();
        assert_eq!(runs.len(), 2, "Issei's tab, Kludge beside it: {runs:?}");
        assert_eq!(runs[0][..4], ["run", "issei", "--new", "--tab"]);
        assert!(
            runs.iter().all(|c| c[1] == SESSION),
            "one session: {runs:?}"
        );
        // Beside the new Issei (pane 1, the fake's answer), never the
        // other target's panes.
        assert_eq!(
            runs[1][..14],
            [
                "run",
                "issei",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "1",
                "--at-title",
                ISSEI_PANE,
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                KLUDGE_PANE
            ]
        );
        splits_only_its_own(&r);
        assert!(!r.ply.iter().any(|c| c[0] == "close-pane"), "{:?}", r.ply);
        assert!(!r.kludge.iter().any(|(a, _)| a[3] == "--relaunch"));
    }

    /// Case 3, its run ended and nothing to keep (Kludge quit): a new
    /// tab, Issei in it; then the ended run's pane goes, so there is never
    /// a second tab of the name, and Kludge opens left of the new Issei
    /// (3.52.0).
    #[test]
    fn an_ended_runs_pane_goes_once_the_new_tab_is_open() {
        let before = debug_ls(vec![vec![pane(4, ISSEI_PANE, "ply")]]);
        let after = debug_ls(vec![
            vec![pane(4, ISSEI_PANE, "ply")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let r = rerun("kept-only", before, after, READY_AGAIN, true, Vec::new());
        assert_eq!(
            r.seq[..4],
            [
                "ply run",
                "ply close-pane 4",
                "kludge --close",
                "ply run --split left"
            ],
            "{:?}",
            r.seq
        );
        let first = r.ply.iter().find(|c| c[0] == "run").unwrap();
        let dash = first.iter().position(|a| a == "--").unwrap();
        assert_eq!(first[..dash], tab_args(&job())[..dash]);
        splits_only_its_own(&r);
        assert_eq!(kludge_panes(&r), 1);
        // An older Kludge's pane in that tab cannot be told the new run:
        // it goes after the kept pane, and a new one opens.
        let before = debug_ls(vec![vec![
            pane(5, KLUDGE_PANE, "kludge"),
            pane(4, ISSEI_PANE, "ply"),
        ]]);
        let after = debug_ls(vec![
            vec![pane(5, KLUDGE_PANE, "kludge"), pane(4, ISSEI_PANE, "ply")],
            vec![pane(1, ISSEI_PANE, "issei")],
        ]);
        let r = rerun("kept-old", before, after, READY_AGAIN, false, Vec::new());
        splits_only_its_own(&r);
        assert_eq!(
            r.seq[..4],
            [
                "ply run",
                "ply close-pane 5",
                "ply close-pane 4",
                "ply run --split left"
            ],
            "{:?}",
            r.seq
        );
        assert!(
            r.ply
                .contains(&ply::close_args(SESSION, 5, KLUDGE_PANE, true))
        );
    }

    /// The editor route's job: Issei's editor `command`, a terminal app
    /// or not; Issei answers no attach configuration; nothing is started
    /// detached.
    fn editor_route(command: &str, terminal: bool) -> Route {
        let mut roots = BTreeMap::new();
        roots.insert(
            "demo-shop".to_string(),
            PathBuf::from("/Users/me/src/demo-shop"),
        );
        Route::Editor(Box::new(EditorJob {
            editor: editor::Editor {
                command: command.into(),
                args: Vec::new(),
                open: true,
                terminal,
            },
            issei: std::sync::Arc::new(EndedKludge::default()),
            single: Some("demo-shop".into()),
            roots,
            open: std::sync::Arc::new(|_: &[String], _: &Path| Err("not in a test".into())),
        }))
    }

    /// Case 6: a terminal editor that is not Kludge is the Ply terminal's
    /// as Kludge is: 3.52.0 left of Issei (3.50.0: a tab of its own);
    /// kept for the next Debug of it as Kludge's pane is (it attaches to
    /// nothing, so it is told nothing), never a second one.
    #[test]
    fn a_terminal_editor_opens_left_of_issei_and_is_kept_for_the_next_debug() {
        let route = editor_route("nvim", true);
        let r = rerun_on(
            "nvim-new",
            debug_ls(vec![]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            Vec::new(),
            &route,
        );
        assert_eq!(r.seq, ["ply run", "ply run --split left"], "{:?}", r.seq);
        splits_only_its_own(&r);
        let left = r
            .ply
            .iter()
            .find(|c| c.iter().any(|a| a == "editor: demo-shop"))
            .unwrap();
        assert_eq!(
            left,
            &editor_args(
                &job(),
                Side::Beside(1),
                &["nvim".into(), "/Users/me/src/demo-shop".into()]
            )
        );
        assert_eq!(
            left[..14],
            [
                "run",
                "issei",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "1",
                "--at-title",
                ISSEI_PANE,
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "editor: demo-shop"
            ]
        );
        assert!(
            r.kludge.is_empty(),
            "Kludge is never called: {:?}",
            r.kludge
        );
        let said = |r: &Reran| {
            r.said
                .iter()
                .find_map(|s| match s {
                    Said::Attach(a) => Some(a.said.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert!(said(&r).starts_with("nvim opened left of Issei; attach from it: debuggers listening on api 127.0.0.1:5690"), "{}", said(&r));
        // The next Debug: the editor pane stays, the ended run's pane
        // goes, and the new Issei goes right of the editor in its tab.
        let ed = "editor: demo-shop";
        let r = rerun_on(
            "nvim-kept",
            debug_ls(vec![vec![pane(6, ed, "nvim"), pane(4, ISSEI_PANE, "ply")]]),
            debug_ls(vec![
                vec![pane(6, ed, "nvim"), pane(4, ISSEI_PANE, "ply")],
                vec![pane(1, ISSEI_PANE, "issei")],
            ]),
            READY_AGAIN,
            true,
            Vec::new(),
            &route,
        );
        assert_eq!(
            r.seq,
            ["ply close-pane 4", "ply run --split right"],
            "{:?}",
            r.seq
        );
        splits_only_its_own(&r);
        let issei = r.ply.iter().find(|c| c[0] == "run").unwrap();
        assert_eq!(
            issei[2..10],
            [
                "--split",
                "right",
                "--size",
                "35%",
                "--at",
                "6",
                "--at-title",
                ed
            ]
        );
        assert!(!r.ply.contains(&ply::close_args(SESSION, 6, ed, true)));
        assert!(
            said(&r).starts_with("nvim kept left of Issei"),
            "{}",
            said(&r)
        );
    }

    /// Case 7: a GUI editor (VS Code) gets no pane: the debug tab holds
    /// Issei alone, whole; no Kludge, no editor pane, nothing closed.
    #[test]
    fn a_gui_editor_gets_no_pane_in_the_debug_tab() {
        let r = rerun_on(
            "code",
            debug_ls(vec![]),
            debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]),
            READY_AGAIN,
            true,
            Vec::new(),
            &editor_route("code", false),
        );
        assert_eq!(r.seq, ["ply run"], "{:?}", r.seq);
        assert_eq!(
            r.ply.iter().find(|c| c[0] == "run").unwrap()[..4],
            ["run", "issei", "--new", "--tab"]
        );
        assert!(r.kludge.is_empty());
    }

    /// Which Kludge pane a new Debug reuses, and which go.
    #[test]
    fn the_reused_kludge_pane_is_one_with_no_launch_beside_it() {
        let all = |v: serde_json::Value| ply::sessions(&v.to_string()).unwrap();
        // A running launch's Kludge is never reused nor closed.
        let running = all(debug_ls(vec![vec![
            pane(5, KLUDGE_PANE, "kludge"),
            pane(4, ISSEI_PANE, "issei"),
        ]]));
        assert_eq!(reusable(&running, "demo-shop"), None);
        assert_eq!(
            stray_kludges(&running, "demo-shop", 9, &[]),
            Vec::<u64>::new()
        );
        // Beside a kept pane first; a Kludge that is a shell is not.
        let two = all(debug_ls(vec![
            vec![pane(7, KLUDGE_PANE, "kludge")],
            vec![pane(8, KLUDGE_PANE, "zsh")],
            vec![pane(5, KLUDGE_PANE, "kludge"), pane(4, ISSEI_PANE, "ply")],
        ]));
        assert_eq!(
            reusable(&two, "demo-shop"),
            Some(Reuse {
                kludge: 5,
                tab: 2,
                kept: Some(4)
            })
        );
        // The new launch beside 5: 7 and 8 are no one's.
        assert_eq!(stray_kludges(&two, "demo-shop", 5, &[]), [7, 8]);
        assert_eq!(stray_kludges(&two, "demo-shop", 5, &[7]), [8]);
        let shell = all(debug_ls(vec![vec![pane(8, KLUDGE_PANE, "zsh")]]));
        assert_eq!(reusable(&shell, "demo-shop"), None);
    }

    /// Kludge exits at once (its pane, not kept, closes): said, with the
    /// command that shows why; a Kludge still there says nothing.
    #[test]
    fn a_kludge_that_exits_at_once_is_said_with_how_to_see_why() {
        for (gone, tag) in [(true, "gone"), (false, "stays")] {
            let dir = std::env::temp_dir().join(format!(
                "pluck-test-debug-early-{tag}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let dir = crate::outside::private_dir(&dir).unwrap();
            let ready = READY_AGAIN.replace("{\"type\":\"down\"}\n", "");
            let events =
                crate::outside::write_private(&dir, "issei-events", "jsonl", &ready).unwrap();
            // Ply's answer to every `run` is pane 1 of session `demo`:
            // Kludge's pane, listed there unless it is gone.
            let mut ls = debug_ls(vec![vec![pane(1, ISSEI_PANE, "issei")]]);
            if !gone {
                ls.as_array_mut().unwrap().push(serde_json::json!({
                    "name": "demo", "live": true,
                    "tabs": [{"index": 0, "panes": [pane(1, KLUDGE_PANE, "kludge")]}]
                }));
            }
            let ply = DownAfterLs {
                ply: ply::tests::FakePly::new("ply 3.5.0\n", &ls.to_string()),
                events: events.clone(),
                after: 4,
            };
            let j = Job { events, ..job() };
            let said = std::sync::Mutex::new(Vec::new());
            run_routed(
                &ply,
                "test",
                &j,
                &Route::Kludge,
                None,
                Duration::ZERO,
                QUIET,
                &|s| said.lock().unwrap().push(s),
            );
            let _ = std::fs::remove_dir_all(&dir);
            let said = said.into_inner().unwrap();
            let early: Vec<&Said> = said
                .iter()
                .filter(|s| matches!(s, Said::Line(l) if l.contains("exited at once")))
                .collect();
            if gone {
                assert_eq!(early.len(), 1, "{said:?}");
                let Said::Line(l) = early[0] else {
                    unreachable!()
                };
                assert!(
                    l.starts_with("debug - demo-shop: kludge exited at once (its pane closed "),
                    "{l}"
                );
                assert!(
                    l.ends_with("to see why, run in a terminal: cd /Users/me/src/demo-shop && /x/kludge debug --set demo-shop"),
                    "{l}"
                );
            } else {
                assert!(early.is_empty(), "{said:?}");
            }
        }
    }

    /// A fake Ply that appends `down` to the events file at its `after`th
    /// `ls`: the launch ends once the tailing has listed a few times.
    struct DownAfterLs {
        ply: ply::tests::FakePly,
        events: PathBuf,
        after: usize,
    }

    impl Runner for DownAfterLs {
        fn run(
            &self,
            args: &[String],
            timeout: Duration,
            cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            let listed = self.ply.calls().iter().filter(|c| c[0] == "ls").count();
            if args[0] == "ls" && listed + 1 == self.after {
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&self.events)
                    .unwrap();
                std::io::Write::write_all(&mut f, b"{\"type\":\"down\"}\n").unwrap();
            }
            self.ply.run(args, timeout, cancel)
        }
    }

    /// One tab number for a run's footers, and a path cut in a footer.
    #[test]
    fn the_footer_cuts_a_long_path_to_its_last_parts() {
        assert_eq!(
            short_paths("api: pre-flight: /Users/me/src/acme/acme-worker/.venv does not exist"),
            "api: pre-flight: …/acme-worker/.venv does not exist"
        );
        assert_eq!(
            short_paths("no venv at (/Users/me/src/demo-shop/api/.venv); ok /a/b"),
            "no venv at (…/api/.venv); ok /a/b"
        );
        assert_eq!(short_paths("a/b/c/d/e relative"), "a/b/c/d/e relative");
    }

    /// The tab a run's footers name is where its tab is once the old
    /// tabs closed: one number for "running in" and for Kludge.
    #[test]
    fn the_started_tab_is_read_again_after_old_tabs_close() {
        // Ply's answer: pane 1, tab 1 of session `demo`. An old kept
        // pane (4) is closed; then the fake lists pane 1 in tab 0.
        let dir =
            std::env::temp_dir().join(format!("pluck-test-debug-tabno-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = crate::outside::private_dir(&dir).unwrap();
        let events =
            crate::outside::write_private(&dir, "issei-events", "jsonl", READY_AGAIN).unwrap();
        let ls = serde_json::json!([
            {"name": "issei", "live": true, "tabs": [
                {"index": 0, "panes": [pane(4, ISSEI_PANE, "ply")]},
            ]},
            {"name": "demo", "live": true, "tabs": [
                {"index": 0, "panes": [pane(9, "x", "zsh")]},
                {"index": 1, "panes": [pane(1, ISSEI_PANE, "issei")]},
            ]},
        ]);
        let p = ply::tests::FakePly::new("ply 3.5.0\n", &ls.to_string());
        let shifted = serde_json::json!([{"name": "demo", "live": true, "tabs": [
            {"index": 0, "panes": [pane(1, ISSEI_PANE, "issei")]},
        ]}]);
        let seq = ShiftAfterClose {
            ply: p,
            shifted: shifted.to_string(),
        };
        let j = Job { events, ..job() };
        let said = std::sync::Mutex::new(Vec::new());
        run_routed(
            &seq,
            "test",
            &j,
            &Route::Kludge,
            None,
            Duration::from_secs(60),
            QUIET,
            &|s| said.lock().unwrap().push(s),
        );
        let _ = std::fs::remove_dir_all(&dir);
        let said = said.into_inner().unwrap();
        assert!(
            said.contains(&Said::Started(ply::Started {
                pane: 1,
                session: "demo".into(),
                tab: 0
            })),
            "{said:?}"
        );
    }

    /// A fake Ply listing `shifted` once a pane was closed.
    struct ShiftAfterClose {
        ply: ply::tests::FakePly,
        shifted: String,
    }

    impl Runner for ShiftAfterClose {
        fn run(
            &self,
            args: &[String],
            timeout: Duration,
            cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            if args[0] == "ls" && self.ply.calls().iter().any(|c| c[0] == "close-pane") {
                return (
                    Some(0),
                    Ok(crate::command::Output {
                        text: self.shifted.clone(),
                        truncated: false,
                        stderr: String::new(),
                    }),
                );
            }
            self.ply.run(args, timeout, cancel)
        }
    }

    /// The worker run to its end on `lines` (written before it starts,
    /// `ls` listing the running tab), Kludge `new` or not: what it said
    /// and each `--ended` call Kludge got.
    fn run_ended(tag: &str, lines: &str, new: bool) -> (Vec<Said>, Vec<(Vec<String>, String)>) {
        let dir = std::env::temp_dir().join(format!(
            "pluck-test-debug-ended-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = crate::outside::private_dir(&dir).unwrap();
        let events = crate::outside::write_private(&dir, "issei-events", "jsonl", lines).unwrap();
        let ls = include_str!("../testdata/ply-3.23-spec-ls-issei.json");
        let ply = ply::tests::FakePly::new("ply 3.5.0\n", ls);
        let kludge = EndedKludge::default();
        let j = Job {
            events,
            kludge_new: new,
            ..job()
        };
        let said = std::sync::Mutex::new(Vec::new());
        run_routed(
            &ply,
            "test",
            &j,
            &Route::Kludge,
            Some(&kludge),
            Duration::from_secs(60),
            QUIET,
            &|s| said.lock().unwrap().push(s),
        );
        let _ = std::fs::remove_dir_all(&dir);
        (
            said.into_inner().unwrap(),
            kludge.calls.into_inner().unwrap(),
        )
    }

    /// The `--ended` calls of `calls`.
    fn ended_only(calls: Vec<(Vec<String>, String)>) -> Vec<(Vec<String>, String)> {
        calls
            .into_iter()
            .filter(|(a, _)| a[3] == "--ended")
            .collect()
    }

    const TWO_READY_ONE_FAILS: &str = "{\"type\":\"planned\",\"apps\":[{\"app\":\"api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"},{\"app\":\"web\",\"mode\":\"debug\",\"adapter\":\"node\"}]}\n\
         {\"type\":\"debug_ready\",\"app\":\"api\",\"adapter\":\"debugpy\",\"port\":5678,\"cwd\":\"/r/api\",\"entry\":\"/r/api/main.py\"}\n\
         {\"type\":\"debug_ready\",\"app\":\"web\",\"adapter\":\"node\",\"port\":9229,\"cwd\":\"/r/web\"}\n\
         {\"type\":\"fail\",\"app\":\"api\",\"reason\":\"exited with code 1: OSError: [Errno 48] Address already in use\",\"tail\":[\"Traceback\"]}\n\
         {\"type\":\"down\"}\n";

    /// A `fail` after Kludge opened is handed to its set for that app;
    /// at `down` every other app Kludge has is told the launch ended,
    /// naming what failed. The reason never in argv; once per app.
    #[test]
    fn a_fail_after_kludge_opened_is_handed_to_kludge_with_its_reason() {
        let (said, calls) = run_ended("new", TWO_READY_ONE_FAILS, true);
        assert!(
            said.iter().any(|s| matches!(s, Said::Kludge(..))),
            "{said:?}"
        );
        // No Kludge pane to reuse: the set's sessions are ended first.
        assert_eq!(calls[0], (close_set_args("demo-shop"), String::new()));
        let calls = ended_only(calls);
        assert_eq!(
            calls,
            [
                (
                    ended_args("demo-shop", "api"),
                    "exited with code 1: OSError: [Errno 48] Address already in use\n".to_string()
                ),
                (
                    ended_args("demo-shop", "web"),
                    "the launch ended: api: exited with code 1: OSError: [Errno 48] Address already in use\n"
                        .to_string()
                ),
            ]
        );
        for (args, _) in &calls {
            assert!(
                !args.iter().any(|a| a.contains("Address")),
                "no reason in argv: {args:?}"
            );
        }
        // The footer and row still say it, as before.
        assert!(
            matches!(said.last(), Some(Said::Failed { why, .. }) if why.contains("Address already in use")),
            "{said:?}"
        );
        // A clean end: each app told the launch ended.
        let clean = TWO_READY_ONE_FAILS.replace(
            "{\"type\":\"fail\",\"app\":\"api\",\"reason\":\"exited with code 1: OSError: [Errno 48] Address already in use\",\"tail\":[\"Traceback\"]}\n",
            "",
        );
        let (_, calls) = run_ended("clean", &clean, true);
        assert_eq!(
            ended_only(calls)
                .iter()
                .map(|(a, i)| (a[4].as_str(), i.as_str()))
                .collect::<Vec<_>>(),
            [("api", "the launch ended\n"), ("web", "the launch ended\n")]
        );
        // An older Kludge is never asked.
        let (said, calls) = run_ended("old", TWO_READY_ONE_FAILS, false);
        assert!(calls.is_empty(), "{calls:?}");
        assert!(said.iter().any(|s| matches!(s, Said::Kludge(..))));
    }

    /// A `fail` before Kludge opened (nothing ready) tells Kludge
    /// nothing: there is no pane to tell.
    #[test]
    fn nothing_is_handed_to_kludge_before_its_pane_opened() {
        let (said, calls) = run_ended(
            "early",
            "{\"type\":\"planned\",\"apps\":[{\"app\":\"api\",\"mode\":\"debug\",\"adapter\":\"debugpy\"}]}\n\
             {\"type\":\"fail\",\"app\":\"api\",\"reason\":\"pre-flight: no debugpy\"}\n{\"type\":\"down\"}\n",
            true,
        );
        assert!(calls.is_empty(), "{calls:?}");
        assert!(!said.iter().any(|s| matches!(s, Said::Kludge(..))));
    }

    /// A kept Issei pane (`ply` holds it after Issei ended) is a
    /// leftover, and the Kludge beside it goes with it: a new Debug
    /// replaces the old tab whole. Never the new tab's panes, never a
    /// running launch's Kludge.
    #[test]
    fn a_kept_pane_and_its_kludge_are_closed_for_a_new_debug() {
        let pane = |id: u64, name: &str, process: &str, idle: bool| serde_json::json!({"id": id, "name": name, "process": process, "idle": idle});
        let (t, k) = ("debug - demo-shop", "kludge: demo-shop");
        let ls = serde_json::json!([{
            "name": "issei", "live": true,
            "tabs": [
                {"index": 0, "panes": [pane(5, k, "kludge", false), pane(4, t, "ply", false)]},
                {"index": 1, "panes": [pane(9, t, "issei", false)]},
                {"index": 2, "panes": [pane(30, t, "ply", false)]},
                {"index": 3, "panes": [pane(40, "debug - other", "ply", false), pane(41, "kludge: other", "kludge", false)]},
            ]
        }]);
        let all = ply::sessions(&ls.to_string()).unwrap();
        assert_eq!(found(&all, "demo-shop"), Found::Running(9));
        // The new tab is pane 9's (just opened): the old tab with Kludge
        // goes whole, the kept pane alone in tab 2 goes, `other` stays.
        assert_eq!(
            leftovers_with_kludge(&all, "demo-shop", 9, None),
            [(4, Some((5, k.to_string()))), (30, None)]
        );
        // 3.50.0: the Kludge reused is never named: it stays, alone in
        // its tab once the kept pane goes.
        assert_eq!(
            leftovers_with_kludge(&all, "demo-shop", 9, Some(5)),
            [(4, None), (30, None)]
        );
        // Only a kept pane: a leftover, not a running launch.
        let kept = serde_json::json!([{"name": "issei", "live": true, "tabs": [
            {"index": 0, "panes": [pane(5, k, "kludge", false), pane(4, t, "ply", false)]}
        ]}]);
        assert_eq!(
            found(&ply::sessions(&kept.to_string()).unwrap(), "demo-shop"),
            Found::Leftover(4)
        );
        // A running launch with Kludge beside it: nothing is named.
        let running = serde_json::json!([{"name": "issei", "live": true, "tabs": [
            {"index": 0, "panes": [pane(5, k, "kludge", false), pane(4, t, "issei", false)]}
        ]}]);
        assert_eq!(
            leftovers_with_kludge(
                &ply::sessions(&running.to_string()).unwrap(),
                "demo-shop",
                9,
                None
            ),
            Vec::<(u64, Option<(u64, String)>)>::new()
        );
    }

    /// The worker closes the old tab's Kludge, then its kept Issei pane,
    /// through checked `close-pane`s, after the new tab is open.
    #[test]
    fn the_worker_closes_the_old_tab_whole_after_the_new_one_opened() {
        let pane = |id: u64, name: &str, process: &str| serde_json::json!({"id": id, "name": name, "process": process, "idle": false});
        let ls = serde_json::json!([{"name": "issei", "live": true, "tabs": [
            {"index": 0, "panes": [pane(5, "kludge: demo-shop", "kludge"), pane(4, "debug - demo-shop", "ply")]},
            {"index": 1, "panes": [pane(1, "debug - demo-shop", "issei")]},
        ]}]);
        let dir =
            std::env::temp_dir().join(format!("pluck-test-debug-oldtab-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = crate::outside::private_dir(&dir).unwrap();
        let events =
            crate::outside::write_private(&dir, "issei-events", "jsonl", "{\"type\":\"down\"}\n")
                .unwrap();
        let p = ply::tests::FakePly::new("ply 3.5.0\n", &ls.to_string());
        let j = Job { events, ..job() };
        run(&p, "test", &j, Duration::from_secs(60), QUIET, &|_| {});
        let _ = std::fs::remove_dir_all(&dir);
        let closes: Vec<Vec<String>> = p
            .calls()
            .into_iter()
            .filter(|c| c[0] == "close-pane")
            .collect();
        assert_eq!(
            closes,
            [
                ply::close_args("issei", 5, "kludge: demo-shop", true),
                ply::close_args("issei", 4, "debug - demo-shop", true),
            ]
        );
    }

    fn app(json: serde_json::Value) -> parse::App {
        serde_json::from_value(json).unwrap()
    }

    /// What an app starts: debugpy's options skipped (also a config's own
    /// doubled `-m debugpy --listen`), a file joined to its folder.
    #[test]
    fn an_apps_entry_is_its_file_or_module_past_debugpy() {
        let e = |dir: &str, debug: &[&str]| {
            entry_of(&app(
                serde_json::json!({"id": "a", "dir": dir, "debug": debug}),
            ))
        };
        assert_eq!(
            e(
                "svc",
                &[
                    "python",
                    "-m",
                    "debugpy",
                    "--listen",
                    "127.0.0.1:{debug_port}",
                    "main.py"
                ]
            )
            .as_deref(),
            Some("file:svc/main.py")
        );
        assert_eq!(
            e(
                ".",
                &[
                    "python",
                    "-m",
                    "debugpy",
                    "--listen",
                    "127.0.0.1:{debug_port}",
                    "-m",
                    "debugpy",
                    "--listen",
                    "5678",
                    "--wait-for-client",
                    "{root}/svc/./main.py"
                ]
            )
            .as_deref(),
            Some("file:svc/main.py"),
            "a launch.json config that wrapped debugpy itself"
        );
        assert_eq!(
            e(
                "svc",
                &[
                    "python", "-m", "debugpy", "--listen", "x", "-m", "uvicorn", "app:app"
                ]
            )
            .as_deref(),
            Some("module:uvicorn")
        );
        assert_eq!(
            e(
                ".",
                &[
                    "node",
                    "--inspect=127.0.0.1:{debug_port}",
                    "./web/server.js"
                ]
            )
            .as_deref(),
            Some("file:web/server.js")
        );
        assert_eq!(
            e(
                "svc",
                &[
                    "python",
                    "-m",
                    "debugpy",
                    "--listen",
                    "x",
                    "-c",
                    "from a import b; b()"
                ]
            ),
            None
        );
        // No debug command: the run command.
        let a = app(
            serde_json::json!({"id": "a", "dir": "x", "run": ["uv", "run", "python", "app.py"]}),
        );
        assert_eq!(entry_of(&a).as_deref(), Some("file:x/app.py"));
    }

    /// The user's case before Issei 6.0.0 folds it: a folder app and the
    /// launch.json config that debugs the same server.
    #[test]
    fn a_launch_config_debugging_an_apps_program_is_its_twin() {
        let server = app(serde_json::json!({
            "id": "adaptcli", "dir": "adaptcli", "debug_kind": "debugpy",
            "run": ["uv", "run", "python", "server.py"],
            "debug": ["python", "-m", "debugpy", "--listen", "127.0.0.1:{debug_port}", "server.py"],
            "ports": {"local": 8500}
        }));
        let config = app(serde_json::json!({
            "id": "debug-server-py", "dir": ".", "debug_kind": "debugpy",
            "run": ["python", "{root}/adaptcli/server.py"],
            "debug": ["python", "-m", "debugpy", "--listen", "127.0.0.1:{debug_port}", "{root}/adaptcli/server.py"],
            "ports": {"local": null}
        }));
        let other = app(serde_json::json!({
            "id": "worker", "dir": "worker", "debug_kind": "debugpy",
            "run": ["uv", "run", "python", "server.py"],
            "ports": {"local": 8500}
        }));
        let apps = vec![
            ("adaptcli".to_string(), &server),
            ("debug-server-py".to_string(), &config),
            ("worker".to_string(), &other),
        ];
        assert_eq!(
            twins(&apps, "local"),
            [("adaptcli".to_string(), "debug-server-py".to_string())],
            "another folder's server.py on the same port is another program"
        );
        // Same folder, same port, different files: one port, so twins.
        let a = app(
            serde_json::json!({"id": "a", "dir": "s", "debug_kind": "debugpy", "run": ["python", "a.py"], "ports": {"xq1": 8000}}),
        );
        let b = app(
            serde_json::json!({"id": "b", "dir": "./s", "debug_kind": "debugpy", "run": ["python", "b.py"], "ports": {"xq1": 8000}}),
        );
        let pair = vec![("a".to_string(), &a), ("b".to_string(), &b)];
        assert_eq!(twins(&pair, "xq1"), [("a".to_string(), "b".to_string())]);
        assert!(twins(&pair, "local").is_empty(), "no port known in local");
        // An app with no debugger is never a twin.
        let c = app(
            serde_json::json!({"id": "c", "dir": "s", "debug_kind": "none", "run": ["python", "a.py"]}),
        );
        let pair = vec![("a".to_string(), &a), ("c".to_string(), &c)];
        assert!(twins(&pair, "local").is_empty());
        assert_eq!(
            twins_left_out("shop", &[("a".into(), "b".into())]),
            "debug - shop: b runs the same program as a; debugging it once, b left out (Issei 6 keeps one app per program)"
        );
    }

    /// The real `ply` at a path, every call kept (the argv as sent).
    struct Recorded {
        bin: crate::sources::cli::Bin,
        calls: std::sync::Mutex<Vec<Vec<String>>>,
    }

    impl Runner for Recorded {
        fn run(
            &self,
            args: &[String],
            timeout: Duration,
            cancel: Option<&std::sync::atomic::AtomicBool>,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            self.calls.lock().unwrap().push(args.to_vec());
            self.bin.run(args, timeout, cancel)
        }

        fn run_env(
            &self,
            args: &[String],
            env: &[(String, String)],
            timeout: Duration,
        ) -> (
            Option<i32>,
            Result<crate::command::Output, crate::command::Failure>,
        ) {
            self.calls.lock().unwrap().push(args.to_vec());
            self.bin.run_env(args, env, timeout)
        }
    }

    /// 3.48.0, live: the user's rule for where a Debug lands, the worker
    /// (`run_routed`) against a real headless Ply. 3.52.0, the user's "the
    /// debug launches two tabs one for kl and one for terminal where logs
    /// are running. they should be panes": every step's `ply ls` has, in
    /// each debug tab of session `issei`, Issei and its Kludge or terminal
    /// editor beside it and nothing else, and one pane in every other tab
    /// (`one_tab_per_debug`); a Run and a make target (`land`) in tabs of
    /// their own, the make's output read back after it ended
    /// (`PLUCK_LIVE_PEEK`, when set: a client that prints a pane's screen
    /// as Ply replays it; else the file its recipe writes), and run again:
    /// a new tab, the ended pane gone. Stand-ins for Issei
    /// (writes `planned`, `debug_ready`, then `down` once its stop file
    /// is there) and for Kludge and a terminal editor (wait to be
    /// closed); Kludge's own calls (`--relaunch`, `--close`, `--ended`)
    /// and the GUI editor's detached start are recorded, not run.
    ///
    /// Refused unless PLUCK_PLY_NO_WINDOW=1 and HOME, XDG_RUNTIME_DIR,
    /// PLY_STATE_DIR and PLUCK_LIVE_DIR are under the temp dir or /tmp.
    /// `PLUCK_LIVE_PLY`: the `ply` to run (its plyd beside it starts on
    /// the first call); the caller stops that plyd. Writes each step's
    /// Ply calls and `ply ls --json` to `$PLUCK_LIVE_DIR/landing.json`.
    #[test]
    #[ignore]
    fn live_debug_landing_on_a_headless_ply() {
        use std::sync::{Arc, Mutex};
        let tmp = std::env::temp_dir().to_string_lossy().into_owned();
        let scratch = |v: &str| {
            !v.is_empty()
                && (v.starts_with(&tmp)
                    || v.starts_with("/tmp/")
                    || v.starts_with("/private/tmp/")
                    || v.starts_with("/private/var/folders/"))
        };
        assert_eq!(std::env::var("PLUCK_PLY_NO_WINDOW").as_deref(), Ok("1"));
        for v in ["HOME", "XDG_RUNTIME_DIR", "PLY_STATE_DIR", "PLUCK_LIVE_DIR"] {
            let got = std::env::var(v).unwrap_or_default();
            assert!(scratch(&got), "{v} must be a scratch dir, is {got:?}");
        }
        let dir = PathBuf::from(std::env::var("PLUCK_LIVE_DIR").unwrap());
        let ply = Recorded {
            bin: crate::sources::cli::Bin(PathBuf::from(
                std::env::var("PLUCK_LIVE_PLY").expect("PLUCK_LIVE_PLY"),
            )),
            calls: Mutex::new(Vec::new()),
        };
        let python = std::env::var("PLUCK_LIVE_PYTHON").expect("PLUCK_LIVE_PYTHON");
        let script = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!{python} -I\n{body}")).unwrap();
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            p
        };
        let issei = script(
            "issei",
            "import sys, json, time, os\n\
             a = sys.argv[1:]\n\
             ev, stop, port = a[a.index('--events') + 1], a[a.index('--stop') + 1], int(a[a.index('--port') + 1])\n\
             print('stand-in issei:', ' '.join(a[:2]), 'in', os.getcwd(), flush=True)\n\
             def w(o):\n    open(ev, 'a').write(json.dumps(o) + '\\n')\n\
             w({'type': 'planned', 'apps': [{'app': 'api', 'mode': 'debug', 'adapter': 'debugpy'}]})\n\
             w({'type': 'debug_ready', 'app': 'api', 'adapter': 'debugpy', 'port': port, 'cwd': os.getcwd(), 'entry': os.path.join(os.getcwd(), 'main.py')})\n\
             while not os.path.exists(stop):\n    time.sleep(0.1)\n\
             w({'type': 'down'})\n\
             print('stand-in issei: down', flush=True)\n",
        );
        let waits = "import sys, time\nprint(sys.argv[0].rsplit('/', 1)[-1], ' '.join(sys.argv[1:]), flush=True)\nwhile True:\n    time.sleep(3600)\n";
        let kludge = script("kludge", waits);
        let nvim = script("nvim", waits);
        // Each detached start: the argv and where.
        type Starts = Mutex<Vec<(Vec<String>, PathBuf)>>;
        let opened: Arc<Starts> = Arc::default();
        let editor_route = |command: &Path, terminal: bool, slug: &str| {
            let o = opened.clone();
            let mut roots = BTreeMap::new();
            roots.insert(slug.to_string(), dir.join(slug));
            Route::Editor(Box::new(EditorJob {
                editor: editor::Editor {
                    command: command.to_string_lossy().into_owned(),
                    args: Vec::new(),
                    open: true,
                    terminal,
                },
                issei: Arc::new(EndedKludge::default()),
                single: Some(slug.into()),
                roots,
                open: Arc::new(move |argv: &[String], at: &Path| {
                    o.lock().unwrap().push((argv.to_vec(), at.to_path_buf()));
                    Ok(())
                }),
            }))
        };
        let kludge_calls = EndedKludge::default();
        let stop = |name: &str| dir.join(format!("stop-{}", name.replace(' ', "-")));
        let job_for = |name: &str, slug: &str, port: u16| {
            let root = dir.join(slug);
            std::fs::create_dir_all(&root).unwrap();
            let _ = std::fs::remove_file(stop(name));
            let events = crate::outside::write_private(&dir, "issei-events", "jsonl", "").unwrap();
            let issei = vec![
                issei.to_string_lossy().into_owned(),
                "launch".into(),
                slug.into(),
                "--port".into(),
                port.to_string(),
                "--stop".into(),
                stop(name).to_string_lossy().into_owned(),
            ];
            let mut issei_ev = issei.clone();
            issei_ev.extend(["--events".into(), events.to_string_lossy().into_owned()]);
            Job {
                name: name.into(),
                cwd: root.clone(),
                issei,
                kludge: kludge.clone(),
                env: Vec::new(),
                events,
                by_hand: by_hand(&root, &issei_ev),
                kludge_new: true,
                tab_named: true,
                debugged: Vec::new(),
            }
        };
        let ls = || -> serde_json::Value {
            let (_, out) = ply.bin.run(
                &["ls".to_string(), "--json".into()],
                Duration::from_secs(10),
                None,
            );
            serde_json::from_str(&out.unwrap().text).unwrap()
        };
        let panes_named = |v: &serde_json::Value, name: &str| -> Vec<serde_json::Value> {
            v.as_array()
                .unwrap()
                .iter()
                .filter(|s| s["name"] == SESSION)
                .flat_map(|s| s["tabs"].as_array().unwrap().clone())
                .flat_map(|t| {
                    t["panes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| {
                            let mut p = p.clone();
                            p["tab"] = t["index"].clone();
                            p["tab_name"] = t["name"].clone();
                            p
                        })
                        .collect::<Vec<_>>()
                })
                .filter(|p| p["name"] == name)
                .collect()
        };
        let running = |v: &serde_json::Value, name: &str| {
            panes_named(v, name).into_iter().find(|p| {
                let process = p["process"].as_str().unwrap_or_default();
                !(p["idle"] == true || process == "ply" || ply::is_shell(process))
            })
        };
        let wait = |what: &str, ok: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                let v = ls();
                if ok(&v) {
                    return v;
                }
                assert!(Instant::now() < until, "never: {what}\n{v:#}");
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        let sessions_named_debug = |v: &serde_json::Value| {
            v.as_array()
                .unwrap()
                .iter()
                .filter(|s| s["name"] == SESSION)
                .count()
        };
        // 3.52.0: a debug tab holds its Issei and the Kludge or editor
        // pane of the same target, no more; every other tab one pane.
        let one_tab_per_debug = |v: &serde_json::Value| {
            for s in v
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| s["name"] == SESSION)
            {
                for t in s["tabs"].as_array().unwrap() {
                    let panes = t["panes"].as_array().unwrap();
                    if panes.len() == 1 {
                        continue;
                    }
                    assert_eq!(panes.len(), 2, "tab {}: {v:#}", t["name"]);
                    let names: Vec<&str> = panes
                        .iter()
                        .map(|p| p["name"].as_str().unwrap_or(""))
                        .collect();
                    let issei = names
                        .iter()
                        .find_map(|n| n.strip_prefix("debug - "))
                        .unwrap_or_else(|| panic!("tab {} split, no Issei: {v:#}", t["name"]));
                    assert!(
                        names.contains(&kludge_title(issei).as_str())
                            || names.contains(&editor_title(issei).as_str()),
                        "tab {}: {names:?}",
                        t["name"]
                    );
                }
            }
        };
        let steps: Mutex<Vec<serde_json::Value>> = Mutex::new(Vec::new());
        let mark = Mutex::new(0usize);
        let step = |case: &str, said: &str, v: &serde_json::Value| {
            one_tab_per_debug(v);
            let calls = ply.calls.lock().unwrap();
            let mut m = mark.lock().unwrap();
            let new: Vec<_> = calls[*m..]
                .iter()
                .filter(|c| c[0] != "ls" && c[0] != "--version")
                .cloned()
                .collect();
            *m = calls.len();
            steps.lock().unwrap().push(serde_json::json!({
                "case": case, "note": said, "ply_calls": new, "ply_ls": v,
            }));
        };
        let said_all: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let say = |s: Said| said_all.lock().unwrap().push(format!("{s:?}"));
        let worker = |job: &Job, route: &Route| {
            run_routed(
                &ply,
                "live",
                job,
                route,
                Some(&kludge_calls),
                Duration::from_millis(500),
                Duration::from_secs(600),
                &say,
            )
        };
        let k = Route::Kludge;
        let pshop = target_name(None, Some("shop"), &["shop"]);
        let shop = target_name(Some("shop"), None, &["shop"]);
        let v = ls();
        assert_eq!(sessions_named_debug(&v), 0, "a fresh Ply: {v}");
        step("0", "before: no debug session", &v);
        let r_ed = editor_route(&nvim, true, "ed");
        let r_gui = editor_route(Path::new("code"), false, "gui");
        let (worker, k, r_ed, r_gui) = (&worker, &k, &r_ed, &r_gui);
        std::thread::scope(|s| {
            // 1: no `debug` session: made, one tab named for the project.
            let j_shop = job_for(&shop, "shop", 5701);
            let w_shop = s.spawn(move || worker(&j_shop, k));
            let v = wait("shop's Kludge", &|v| running(v, "kludge: shop").is_some());
            assert_eq!(sessions_named_debug(&v), 1);
            let i = running(&v, "debug - shop").unwrap();
            assert_eq!(i["tab_name"], "debug - shop", "{v:#}");
            let kt = running(&v, "kludge: shop").unwrap();
            assert_eq!(kt["tab"], i["tab"], "a pane of the debug tab: {v:#}");
            assert_eq!(kt["tab_name"], "debug - shop", "{v:#}");
            step("1", "project shop, no debug session before", &v);
            // 1/2: the profile `shop` is another tab; so is project web.
            let j_web = job_for("web", "web", 5702);
            let w_web = s.spawn(move || worker(&j_web, k));
            let j_pshop = job_for(&pshop, "shop", 5703);
            let w_pshop = s.spawn(move || worker(&j_pshop, k));
            let v = wait("web's and profile shop's Kludge", &|v| {
                running(v, "kludge: web").is_some()
                    && running(v, "kludge: shop (profile)").is_some()
            });
            assert_eq!(sessions_named_debug(&v), 1, "{v:#}");
            for t in ["debug - shop", "debug - web", "debug - shop (profile)"] {
                let p = panes_named(&v, t);
                assert_eq!(p.len(), 1, "{t}: {v:#}");
                assert_eq!(p[0]["tab_name"], t, "{v:#}");
            }
            step("1+2", "project web and profile shop while shop runs", &v);
            // 4: shop again while it runs: gone to, nothing opened.
            let all = ply::sessions(&v.to_string()).unwrap();
            let Found::Running(p) = found(&all, &shop) else {
                panic!("shop runs: {v:#}")
            };
            let (code, out) = ply.run(
                &ply::focus_args(SESSION, p, &tab_title(&shop)),
                Duration::from_secs(10),
                None,
            );
            assert_eq!(code, Some(0), "{out:?}");
            let v4 = ls();
            assert_eq!(panes_named(&v4, "debug - shop").len(), 1);
            step(
                "4",
                &format!(
                    "shop again while running: found Running({p}), focus-pane answered {:?}",
                    out.map(|o| o.text)
                ),
                &v4,
            );
            // 3: shop stopped; Debug of shop again: the same tab, the same
            // Kludge pane, a new Issei pane beside it (3.52.0).
            let kl = running(&v4, "kludge: shop").unwrap();
            std::fs::write(stop(&shop), "").unwrap();
            w_shop.join().unwrap();
            let v = wait("shop's kept pane", &|v| {
                running(v, "debug - shop").is_none() && !panes_named(v, "debug - shop").is_empty()
            });
            step("3-stopped", "shop stopped (its Issei pane kept)", &v);
            let j_shop2 = job_for(&shop, "shop", 5704);
            let w_shop2 = s.spawn(move || worker(&j_shop2, k));
            let v = wait("shop's new run, its Kludge kept", &|v| {
                running(v, "debug - shop").is_some_and(|p| p["id"] != i["id"])
                    && panes_named(v, "debug - shop").len() == 1
            });
            let kl2 = panes_named(&v, "kludge: shop");
            assert_eq!(kl2.len(), 1, "{v:#}");
            assert_eq!(kl2[0]["id"], kl["id"], "the same Kludge pane: {v:#}");
            assert_eq!(
                running(&v, "debug - shop").unwrap()["tab"],
                kl2[0]["tab"],
                "Issei beside the kept Kludge: {v:#}"
            );
            step("3", "shop again after it stopped", &v);
            // 3, ended by itself with Kludge quit: web's tab takes it.
            std::fs::write(stop("web"), "").unwrap();
            w_web.join().unwrap();
            let v = wait("web's kept pane", &|v| running(v, "debug - web").is_none());
            let kw = running(&v, "kludge: web").unwrap();
            let kept = panes_named(&v, "debug - web")[0].clone();
            let (code, _) = ply.run(
                &ply::close_args(SESSION, kw["id"].as_u64().unwrap(), "kludge: web", true),
                Duration::from_secs(10),
                None,
            );
            assert_eq!(code, Some(0));
            let v = wait("web's Kludge gone", &|v| {
                panes_named(v, "kludge: web").is_empty()
            });
            step(
                "3b-ended",
                "web ended, its Kludge quit: only the kept pane left",
                &v,
            );
            let j_web2 = job_for("web", "web", 5705);
            let w_web2 = s.spawn(move || worker(&j_web2, k));
            let v = wait("web's new run in its tab", &|v| {
                running(v, "kludge: web").is_some() && panes_named(v, "debug - web").len() == 1
            });
            let now = running(&v, "debug - web").unwrap();
            assert_eq!(now["tab_name"], "debug - web");
            assert_ne!(now["id"], kept["id"]);
            assert_eq!(running(&v, "kludge: web").unwrap()["tab"], now["tab"]);
            step(
                "3b",
                "web again: a new tab, Kludge beside Issei; the kept pane went",
                &v,
            );
            // 6: a terminal editor: 3.52.0 left of Issei; kept for the
            // next run.
            let j_ed = job_for("ed", "ed", 5706);
            let w_ed = s.spawn(move || worker(&j_ed, r_ed));
            let v = wait("ed's editor pane", &|v| running(v, "editor: ed").is_some());
            let ed = running(&v, "editor: ed").unwrap();
            assert_eq!(ed["tab_name"], "debug - ed", "{v:#}");
            assert_eq!(ed["tab"], running(&v, "debug - ed").unwrap()["tab"]);
            step("6", "terminal editor (stand-in nvim)", &v);
            std::fs::write(stop("ed"), "").unwrap();
            w_ed.join().unwrap();
            let j_ed2 = job_for("ed", "ed", 5707);
            let w_ed2 = s.spawn(move || worker(&j_ed2, r_ed));
            let v = wait("ed's new run, its editor kept", &|v| {
                running(v, "debug - ed").is_some() && panes_named(v, "debug - ed").len() == 1
            });
            let ed2 = panes_named(&v, "editor: ed");
            assert_eq!(ed2.len(), 1);
            assert_eq!(ed2[0]["id"], ed["id"], "the same editor pane: {v:#}");
            assert_eq!(ed2[0]["tab"], running(&v, "debug - ed").unwrap()["tab"]);
            step("6-again", "terminal editor, Debug again", &v);
            // 7: a GUI editor: started detached (recorded), no pane.
            let j_gui = job_for("gui", "gui", 5708);
            let w_gui = s.spawn(move || worker(&j_gui, r_gui));
            let v = wait("gui's editor started", &|v| {
                running(v, "debug - gui").is_some() && !opened.lock().unwrap().is_empty()
            });
            let tab = running(&v, "debug - gui").unwrap()["tab"].clone();
            let in_tab: Vec<_> = v
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| s["name"] == SESSION)
                .flat_map(|s| s["tabs"].as_array().unwrap().clone())
                .filter(|t| t["index"] == tab)
                .flat_map(|t| t["panes"].as_array().unwrap().clone())
                .collect();
            assert_eq!(in_tab.len(), 1, "Issei alone: {in_tab:?}");
            step(
                "7",
                &format!(
                    "GUI editor code: started detached {:?}",
                    opened.lock().unwrap()
                ),
                &v,
            );
            // E-1(a): Kludge's or the editor's pane closed by hand while
            // its run goes on is put back (3.52.0: left of Issei again)
            // and focused: Kludge (`--join`; the stand-in waits, so it
            // stays), then the terminal editor.
            for (target, left, route) in [
                (&shop, "kludge: shop", k),
                (&"ed".to_string(), "editor: ed", r_ed),
            ] {
                let v = ls();
                let lp = running(&v, left).unwrap();
                let ip = running(&v, &tab_title(target)).unwrap();
                let (code, _) = ply.run(
                    &ply::close_args(SESSION, lp["id"].as_u64().unwrap(), left, true),
                    Duration::from_secs(10),
                    None,
                );
                assert_eq!(code, Some(0));
                let v = wait("the left pane closed", &|v| panes_named(v, left).is_empty());
                let all = ply::sessions(&v.to_string()).unwrap();
                let Found::Running(p) = found(&all, target) else {
                    panic!("{target} runs: {v:#}")
                };
                assert_eq!(Some(p), ip["id"].as_u64());
                assert!(left_closed(&all, target, p), "{v:#}");
                step(
                    &format!("E-1a-closed {left}"),
                    "closed by hand while running",
                    &v,
                );
                let mut j = job_for(target, target, 5799);
                j.cwd = dir.join(if target == "ed" { "ed" } else { "shop" });
                let back = reopen_left(&ply, "live", &j, p, route, REOPEN_CHECK);
                let (np, nt) = back.pane.clone().expect("put back");
                assert_eq!(nt, left);
                let got = ply::focus(&ply, "live", SESSION, np, &nt);
                assert!(got.is_ok(), "{got:?}");
                let v = wait("the left pane back", &|v| running(v, left).is_some());
                let again = running(&v, left).unwrap();
                assert_eq!(again["id"].as_u64(), Some(np));
                assert_eq!(again["tab"], ip["tab"], "beside Issei: {v:#}");
                assert_eq!(again["tab_name"], tab_title(target).as_str(), "{v:#}");
                assert_eq!(panes_named(&v, &tab_title(target)).len(), 1);
                assert!(!left_closed(
                    &ply::sessions(&v.to_string()).unwrap(),
                    target,
                    p
                ));
                step(
                    &format!("E-1a {left}"),
                    &format!(
                        "put back and focused: {:?}; focus {:?}",
                        back.line,
                        got.map(|s| s.pane)
                    ),
                    &v,
                );
            }
            // 3.50.0: a Run and a make target, by `land`: each a tab of
            // its own, kept when it ends; make's output read back then.
            let mk = dir.join("mk");
            std::fs::create_dir_all(&mk).unwrap();
            std::fs::write(
                mk.join("Makefile"),
                ".PHONY: test\ntest: ## Run the tests\n\t@echo make-test-output-$$((6*7)) | tee -a made.txt\n",
            )
            .unwrap();
            let run_title = "run - mk";
            let runner = script(
                "runner",
                &format!(
                    "import os, time\nprint('stand-in run', flush=True)\nwhile not os.path.exists({:?}):\n    time.sleep(0.1)\n",
                    stop("run").to_string_lossy()
                ),
            );
            let _ = std::fs::remove_file(stop("run"));
            let landed = land(
                &ply,
                "live",
                run_title,
                &mk,
                &[runner.to_string_lossy().into_owned()],
                &[],
                true,
            );
            assert!(matches!(landed, Landed::Started(_)), "{landed:?}");
            let v = wait("the run's tab", &|v| running(v, run_title).is_some());
            assert_eq!(running(&v, run_title).unwrap()["tab_name"], run_title);
            step("run", "Run by land: a tab of its own", &v);
            let make_title = crate::sources::issei::make_title("mk", "test");
            let make_argv = ["make".to_string(), "test".to_string()];
            let landed = land(&ply, "live", &make_title, &mk, &make_argv, &[], true);
            assert!(matches!(landed, Landed::Started(_)), "{landed:?}");
            let held = |v: &serde_json::Value| {
                panes_named(v, &make_title)
                    .into_iter()
                    .find(|p| p["process"] == "ply")
            };
            let v = wait("make ended, its pane kept", &|v| held(v).is_some());
            let made = held(&v).unwrap();
            assert_eq!(made["tab_name"], make_title.as_str());
            // The pane's screen when a peek client is given; else what
            // the recipe wrote beside the Makefile (it ran, in its dir).
            let text = match std::env::var("PLUCK_LIVE_PEEK") {
                Ok(peek) => {
                    let screen = std::process::Command::new(&peek)
                        .args([SESSION, &made["id"].to_string()])
                        .output()
                        .unwrap();
                    String::from_utf8_lossy(&screen.stdout).into_owned()
                }
                Err(_) => std::fs::read_to_string(mk.join("made.txt")).unwrap_or_default(),
            };
            assert!(text.contains("make-test-output-42"), "{text:?}");
            step(
                "make",
                &format!("make test ended; its pane reads: {:?}", text.trim()),
                &v,
            );
            // Again: a new tab, then the ended pane goes.
            let landed = land(&ply, "live", &make_title, &mk, &make_argv, &[], true);
            assert!(matches!(landed, Landed::Started(_)), "{landed:?}");
            let v = wait("make again, the old pane gone", &|v| {
                let p = panes_named(v, &make_title);
                p.len() == 1 && p[0]["id"] != made["id"]
            });
            step(
                "make-again",
                "make test again: a new tab, the ended pane closed",
                &v,
            );
            std::fs::write(stop("run"), "").unwrap();
            // 5: every `--new` went to the one session.
            assert_eq!(sessions_named_debug(&v), 1);
            for n in [&pshop, &shop, "web", "ed", "gui"] {
                std::fs::write(stop(n), "").unwrap();
            }
            for w in [w_pshop, w_shop2, w_web2, w_ed2, w_gui] {
                w.join().unwrap();
            }
        });
        let v = ls();
        step("end", "every stand-in Issei stopped", &v);
        let out = serde_json::json!({
            "steps": steps.into_inner().unwrap(),
            "said": said_all.into_inner().unwrap(),
            "kludge_calls": kludge_calls.calls.into_inner().unwrap(),
        });
        std::fs::write(
            dir.join("landing.json"),
            serde_json::to_string_pretty(&out).unwrap(),
        )
        .unwrap();
    }
}
