//! The Debug tab (3.25.0, plan `docs/plans/pluck-run-debug-http.md`):
//! "since debugger usually requres a terminal and an editor for it to be
//! useful. issei starts debugger but how should editors or debuggers be
//! handled". Shift+Enter on a Run row opens a new tab in the Ply session
//! `debug` (made when missing) with Issei on the right and Kludge on the
//! left, attached to each app's debugger.
//!
//! ```text
//! ply run debug --new --tab --tiling manual --cwd <root>
//!     --title "debug: <name>" --json --
//!     issei launch <slug | --profile p> [--env e]
//!         (--mode debug | --debug-apps a,b) --events <file>
//! ply run debug --split left --size 65% --at <issei pane>
//!     --at-title "debug: <name>" --cwd <root> --title "kludge: <name>"
//!     --json -- kludge debug --set <name> --app <app>=<cwd>:<port>:<adapter>…
//! ```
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
//! plyd), and a tab is found by its pane's `name`, `debug: <name>`.
//!
//! 3.47.0: the owner is told when the flow cannot go on. While Kludge
//! waits the footer, the tab's Running in Ply row and the log say for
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
/// The Ply session debug tabs open in.
pub const SESSION: &str = "debug";
/// The left pane's share of the tab (Kludge).
pub const KLUDGE_SIZE: &str = "65%";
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

/// The debug tab's title (its Issei pane's `name`).
pub fn tab_title(name: &str) -> String {
    format!("debug: {name}")
}

/// The Kludge pane's title.
pub fn kludge_title(name: &str) -> String {
    format!("kludge: {name}")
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
        "debug: {row}: not started: {}; take one out of the profile in Issei",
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
}

/// What happens once the debugged apps settle (3.47.0, module docs):
/// Kludge beside Issei, or the owner told how to attach from Issei's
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

/// `ply run debug --new --tab --tiling manual …`: the debug tab, Issei in
/// it.
pub fn tab_args(job: &Job) -> Vec<String> {
    let mut a: Vec<String> = [
        "run", SESSION, "--new", "--tab", "--tiling", "manual", "--cwd",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(job.cwd.to_string_lossy().into_owned());
    a.extend(["--title".into(), tab_title(&job.name)]);
    // 3.48.0: the pane stays when Issei ends, its last lines (the reason)
    // on screen; `ply ls` then names `ply` as its process (`is_launch`).
    a.push("--keep".into());
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
    a.extend(job.issei.iter().cloned());
    a.extend(["--events".into(), job.events.to_string_lossy().into_owned()]);
    a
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

/// `ply run debug --split left --size 65% --at <pane> …`: Kludge left of
/// Issei, attached to the ready apps.
pub fn kludge_args(job: &Job, pane: u64, ready: &[Ready]) -> Vec<String> {
    let mut a: Vec<String> = [
        "run",
        SESSION,
        "--split",
        "left",
        "--size",
        KLUDGE_SIZE,
        "--at",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(pane.to_string());
    a.extend([
        "--at-title".into(),
        tab_title(&job.name),
        "--cwd".into(),
        job.cwd.to_string_lossy().into_owned(),
        "--title".into(),
        kludge_title(&job.name),
    ]);
    if ply::no_window() {
        a.push("--no-window".into());
    }
    a.extend(["--json".into(), "--".into()]);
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
    /// Kludge went beside it.
    Kludge(ply::Started),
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

/// The panes of live session `debug` named `title`, as `ls` lists them.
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
    /// The Issei pane `ply run` answered with (Kludge goes beside it).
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
    /// (`ended_args`); None for an older Kludge.
    ended_r: Option<&'a dyn Runner>,
    /// Ply opened the Kludge pane.
    kludge_open: bool,
    /// The apps Kludge was told ended, once each.
    ended: BTreeSet<String>,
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
        let args = ended_args(&self.job.name, app);
        let input = ended_reason(reason);
        let (code, got) = r.run_in(&args, Some(input.as_bytes()), ENDED_TIMEOUT, None);
        let title = self.title();
        match (code, got) {
            (Some(0), Ok(_)) => say!("issei: {title}: Kludge told {app} ended"),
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

    /// Take in the lines read.
    fn lines(&mut self, lines: Vec<String>) {
        for line in lines {
            let Some(ev) = event(&line) else { continue };
            if self.heard.news(&ev) {
                self.news = Instant::now();
            }
            // A `fail` once Kludge is beside it: its set is told (3.48.0).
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
            if let Some(l) = self.heard.take(&self.job.name, ev) {
                (self.said)(Said::Line(l));
            }
            if let Some((app, reason)) = told {
                self.tell_ended(&app, &reason);
            }
            // Not once the launch is gone: Kludge beside no pane.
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
        let told = editor::tell(ed, &ready, &asked, &missing, &opened);
        say!("issei: {title}: {}", told.said);
        (self.said)(Said::Attach(told));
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
        let args = kludge_args(self.job, self.pane, &ready);
        match ply::run_given(self.ply, self.log, &args, &self.job.env, "Kludge beside it") {
            Ok(k) => {
                self.kludge_open = true;
                (self.said)(Said::Kludge(k));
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
    let started = match ply::run_given(ply, log, &tab_args(job), &job.env, "the debug tab") {
        Ok(s) => s,
        Err(e) => {
            crate::outside::remove(&job.events);
            said(Said::Line(format!("{title}: Ply did not open it: {e}")));
            return;
        }
    };
    said(Said::Started(started.clone()));
    if let Route::Editor(ed) = route {
        said(Said::Route(ed.editor.name()));
    }
    // The new tab is open: any other pane of its name with no launch in
    // it goes, so one tab is left. Read now, not before the run: a saved
    // session is listed not live until `ply run` revives it, its tab 0 a
    // shell under this name. Closed after, never before: a leftover may
    // be its session's last pane.
    if let Ok(all) = ply::list(ply, log) {
        let ktitle = kludge_title(&job.name);
        for (p, kludge) in leftovers_with_kludge(&all, &job.name, started.pane) {
            match kludge {
                Some(k) => {
                    say!(
                        "issei: {title}: pane {p} has this tab's name but no launch in it; closing it and Kludge beside it (pane {k})"
                    );
                    ply::close(ply, log, SESSION, k, &ktitle, true);
                }
                None => say!(
                    "issei: {title}: pane {p} has this tab's name but no launch in it; closing it"
                ),
            }
            ply::close(ply, log, SESSION, p, &title, true);
        }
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
        ended_r: ended.filter(|_| job.kludge_new && matches!(route, Route::Kludge)),
        kludge_open: false,
        ended: BTreeSet::new(),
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
            if let Ok(all) = ply::list(ply, log)
                && !debug_panes(&all, &title).any(is_launch)
            {
                break End::Gone;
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
    let title = tab_title(name);
    let mut left = None;
    for p in debug_panes(sessions, &title) {
        if is_launch(p) {
            return Found::Running(p.id);
        }
        left.get_or_insert(p.id);
    }
    left.map_or(Found::None, Found::Leftover)
}

/// The panes to close once the launch's tab is open (`opened`, `ply
/// run`'s answer): every other pane of live session `debug` named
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
/// the Kludge pane in its tab (`kludge: <name>`, 3.48.0), when there is
/// one: the old tab goes whole, so a new Debug replaces it. Issei's pane
/// is kept (`--keep`) once Issei ends, so the old tab still has both; a
/// Kludge left there would hold the same debug set as the new one. A
/// tab's Kludge goes with the first leftover of that tab only; a Kludge
/// pane in a tab with no leftover (the running launch's) is never named.
pub fn leftovers_with_kludge(
    sessions: &[ply::Session],
    name: &str,
    opened: u64,
) -> Vec<(u64, Option<u64>)> {
    let title = tab_title(name);
    let ktitle = kludge_title(name);
    let gone = leftovers(sessions, &title, opened);
    let mut out = Vec::new();
    let mut paired: Vec<u64> = Vec::new();
    for s in sessions.iter().filter(|s| s.live && s.name == SESSION) {
        for t in &s.tabs {
            let mut kludge = t
                .panes
                .iter()
                .find(|p| p.name == ktitle && p.id != opened)
                .map(|p| p.id);
            // The new tab's own panes are never closed.
            if t.panes.iter().any(|p| p.id == opened) {
                kludge = None;
            }
            for p in t.panes.iter().filter(|p| gone.contains(&p.id)) {
                let k = kludge.take().filter(|k| !paired.contains(k));
                if let Some(k) = k {
                    paired.push(k);
                }
                out.push((p.id, k));
            }
        }
    }
    out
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
        let Some(flags) = debug_flags(&apps, &self.debug_on(n, &apps)) else {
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
                (name.clone(), a)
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
            // A tab of this launch already there: go to it (two would
            // fight over the same ports). One whose launch ended (a shell
            // in its slot) is not it: a new launch starts, and the worker
            // closes the leftover once the new tab is open (`leftovers`).
            if let Ok(all) = ply::list(&*ply, TOOL.log) {
                match found(&all, &name) {
                    Found::Running(pane) => {
                        crate::outside::remove(&job.events);
                        say!("issei: {title}: running already (pane {pane}); going to it");
                        let got = ply::focus(&*ply, TOOL.log, SESSION, pane, &title);
                        send(Payload::Focused {
                            session: SESSION.into(),
                            pane,
                            title: title.clone(),
                            got,
                        });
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
            // The route, once, before the launch (`editor::decide`).
            let get = |key: &str| {
                super::call(&*issei_r, &editor::settings_args(key), super::LIST_TIMEOUT)
            };
            let route = match editor::decide(&over, &get) {
                Decided::Kludge(why) => {
                    say!("issei: {title}: Kludge opens beside Issei ({why})");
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
            };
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
                        Said::Kludge(st) => Payload::Status(format!(
                            "{}: attached, left of Issei (Ply {} · tab {})",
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
        assert_eq!(lines, ["debug: demo-shop: api ready (debugpy :5678)"]);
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
                "debug: demo-shop: cli: no debugger Kludge can attach (lldb)",
                "debug: demo-shop: cli: no debugger Kludge can attach (lldb)",
                "debug: demo-shop: migrate: finished before its debugger was seen listening",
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
        assert_eq!(lines[0], "debug: demo-shop: api ready (debugpy :5678)");
    }

    #[test]
    fn the_argv_of_the_tab_and_of_kludge_beside_it() {
        let j = job();
        let a = tab_args(&j);
        assert_eq!(
            a[..10],
            [
                "run",
                "debug",
                "--new",
                "--tab",
                "--tiling",
                "manual",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "debug: demo-shop"
            ]
        );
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
        let k = kludge_args(&j, 7, &[r]);
        let tail = k.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            k[..tail - 1],
            [
                "run",
                "debug",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "7",
                "--at-title",
                "debug: demo-shop",
                "--cwd",
                "/Users/me/src/demo-shop",
                "--title",
                "kludge: demo-shop"
            ]
        );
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
        assert_eq!(said[0], "debug: shop: web: port 9229 in use");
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
    const LS_LEFTOVER: &str = r#"[{"last_used":1762900000,"live":true,"name":"debug","tabs":[{"active":true,"index":0,"name":"debug: demo-shop","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":12,"idle":false,"index":1,"name":"debug: demo-shop","process":"bash","title":""}]}],"windows_open":1}]"#;

    #[test]
    fn a_shell_left_under_the_tabs_name_is_a_leftover_not_a_running_launch() {
        let all = ply::sessions(LS_LEFTOVER).unwrap();
        assert_eq!(found(&all, "demo-shop"), Found::Leftover(12));
        assert_eq!(running(&all, "demo-shop"), None);
        let ls = include_str!("../testdata/ply-3.5-spec-ls-debug.json");
        let all = ply::sessions(ls).unwrap();
        assert_eq!(found(&all, "demo-shop"), Found::Running(12));
        // Held by --keep, a login shell, idle, unknown.
        let pane = |process: &str, idle: bool| ply::Pane {
            id: 1,
            cwd: String::new(),
            process: process.into(),
            idle,
            name: "debug: x".into(),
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
            leftovers(&all, "debug: demo-shop", 1),
            [12],
            "live leftover"
        );
        assert_eq!(
            leftovers(&all, "debug: demo-shop", 12),
            Vec::<u64>::new(),
            "never the pane just opened"
        );
        let ls = include_str!("../testdata/ply-3.5-spec-ls-debug.json");
        let all = ply::sessions(ls).unwrap();
        assert_eq!(
            leftovers(&all, "debug: demo-shop", 1),
            Vec::<u64>::new(),
            "a running launch, Kludge beside it"
        );
        assert_eq!(
            leftovers(&all, "debug: other", 1),
            Vec::<u64>::new(),
            "a pane of that name in another session"
        );
        let pane = |id: u64, name: &str, process: &str, idle: bool| serde_json::json!({"id": id, "name": name, "process": process, "idle": idle});
        let t = "debug: demo-shop";
        let revived = serde_json::json!([{
            "name": "debug", "live": true,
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
            let listed = self.ply.calls().iter().filter(|c| c[0] == "ls").count();
            if args.first().is_some_and(|a| a == "ls")
                && listed >= 1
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
        let ls = include_str!("../testdata/ply-3.5-spec-ls-debug.json");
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
                .contains("issei: debug: demo-shop: the launch failed: api: no venv at api/.venv (its last line is in the row's details)")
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
                    let start = format!("debug: demo-shop: {app}: ");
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
                        .contains(&format!("issei: debug: demo-shop: {want}{lines}")),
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
        let ls = include_str!("../testdata/ply-3.5-spec-ls-debug.json");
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
        let old = kludge_args(&job(), 7, &[r.clone(), w.clone()]);
        assert!(!old.contains(&"--entry".to_string()), "{old:?}");
        let j = Job {
            kludge_new: true,
            ..job()
        };
        let new = kludge_args(&j, 7, &[r, w]);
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
            (
                Some(0),
                Ok(crate::command::Output {
                    text: String::new(),
                    truncated: false,
                    stderr: String::new(),
                }),
            )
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
        let ls = include_str!("../testdata/ply-3.5-spec-ls-debug.json");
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
            said.iter().any(|s| matches!(s, Said::Kludge(_))),
            "{said:?}"
        );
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
            calls
                .iter()
                .map(|(a, i)| (a[4].as_str(), i.as_str()))
                .collect::<Vec<_>>(),
            [("api", "the launch ended\n"), ("web", "the launch ended\n")]
        );
        // An older Kludge is never asked.
        let (said, calls) = run_ended("old", TWO_READY_ONE_FAILS, false);
        assert!(calls.is_empty(), "{calls:?}");
        assert!(said.iter().any(|s| matches!(s, Said::Kludge(_))));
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
        assert!(!said.iter().any(|s| matches!(s, Said::Kludge(_))));
    }

    /// A kept Issei pane (`ply` holds it after Issei ended) is a
    /// leftover, and the Kludge beside it goes with it: a new Debug
    /// replaces the old tab whole. Never the new tab's panes, never a
    /// running launch's Kludge.
    #[test]
    fn a_kept_pane_and_its_kludge_are_closed_for_a_new_debug() {
        let pane = |id: u64, name: &str, process: &str, idle: bool| serde_json::json!({"id": id, "name": name, "process": process, "idle": idle});
        let (t, k) = ("debug: demo-shop", "kludge: demo-shop");
        let ls = serde_json::json!([{
            "name": "debug", "live": true,
            "tabs": [
                {"index": 0, "panes": [pane(5, k, "kludge", false), pane(4, t, "ply", false)]},
                {"index": 1, "panes": [pane(9, t, "issei", false)]},
                {"index": 2, "panes": [pane(30, t, "ply", false)]},
                {"index": 3, "panes": [pane(40, "debug: other", "ply", false), pane(41, "kludge: other", "kludge", false)]},
            ]
        }]);
        let all = ply::sessions(&ls.to_string()).unwrap();
        assert_eq!(found(&all, "demo-shop"), Found::Running(9));
        // The new tab is pane 9's (just opened): the old tab with Kludge
        // goes whole, the kept pane alone in tab 2 goes, `other` stays.
        assert_eq!(
            leftovers_with_kludge(&all, "demo-shop", 9),
            [(4, Some(5)), (30, None)]
        );
        // Only a kept pane: a leftover, not a running launch.
        let kept = serde_json::json!([{"name": "debug", "live": true, "tabs": [
            {"index": 0, "panes": [pane(5, k, "kludge", false), pane(4, t, "ply", false)]}
        ]}]);
        assert_eq!(
            found(&ply::sessions(&kept.to_string()).unwrap(), "demo-shop"),
            Found::Leftover(4)
        );
        // A running launch with Kludge beside it: nothing is named.
        let running = serde_json::json!([{"name": "debug", "live": true, "tabs": [
            {"index": 0, "panes": [pane(5, k, "kludge", false), pane(4, t, "issei", false)]}
        ]}]);
        assert_eq!(
            leftovers_with_kludge(
                &ply::sessions(&running.to_string()).unwrap(),
                "demo-shop",
                9
            ),
            Vec::<(u64, Option<u64>)>::new()
        );
    }

    /// The worker closes the old tab's Kludge, then its kept Issei pane,
    /// through checked `close-pane`s, after the new tab is open.
    #[test]
    fn the_worker_closes_the_old_tab_whole_after_the_new_one_opened() {
        let pane = |id: u64, name: &str, process: &str| serde_json::json!({"id": id, "name": name, "process": process, "idle": false});
        let ls = serde_json::json!([{"name": "debug", "live": true, "tabs": [
            {"index": 0, "panes": [pane(5, "kludge: demo-shop", "kludge"), pane(4, "debug: demo-shop", "ply")]},
            {"index": 1, "panes": [pane(1, "debug: demo-shop", "issei")]},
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
                ply::close_args("debug", 5, "kludge: demo-shop", true),
                ply::close_args("debug", 4, "debug: demo-shop", true),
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
            "debug: shop: b runs the same program as a; debugging it once, b left out (Issei 6 keeps one app per program)"
        );
    }
}
