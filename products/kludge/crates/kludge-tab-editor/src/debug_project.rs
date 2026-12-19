//! `kludge debug --project <slug>` / `--profile <name>` (8.19,
//! `docs/plans/kludge-debug-one-tab.md`): one Editor tab that starts the
//! apps through `issei launch` (`debug_launch.rs`), shows their output
//! from Issei's events and attaches a debugger to each app as its port
//! listens - the debug set machinery (`debug_set.rs`) with the set opened
//! by the events instead of by `--app` arguments.
//!
//! State: [`ProjectSession`] (`EditorTab::project`). `poll` ->
//! [`EditorTab::poll_debug_project`] copies what the events tail read
//! since the last poll: program output into the mirror (and the Output
//! pane when it shows that app), Issei's own lines into the Issei pane,
//! app states into the header, `debug_ready` into the set
//! (`debug_set_open_with(.., launched)` for the first, `debug_set_add`
//! after), `exited` / `fail` into `debug_set_app_ended`. The layout and
//! the bottom panel's keys are `debug_panel_bottom.rs`.

use super::*;
use crate::dap_console::{
    ConsoleKind, ConsoleRow, DAP_CONSOLE_KEEP_LINES, DAP_CONSOLE_MAX_LINES, append_log,
    console_row, dap_log_pane,
};
use crate::debug_launch::{DebugProjectOpen, Ev, IsseiLaunch, LINES_KEPT, Ready};
use std::collections::VecDeque;

/// What `<leader> d k` put in the left column of a project debug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Column {
    /// The file tree (the explorer).
    Files,
    /// The debug column (Variables, Watch, Call Stack, Breakpoints).
    Debug,
}

/// The bottom panel's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BottomTab {
    /// The apps' stdout / stderr, from Issei's events.
    Output,
    /// The front app's debug console (debugger notes, the REPL).
    Console,
    /// Issei's own lines.
    Issei,
}

/// Whose output the Output tab shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// The front app's (follows `<leader> w N`).
    Front,
    /// One app's, by Issei's id.
    App(String),
    /// Every app's, each line tagged `[app]`.
    All,
}

/// One app of the launch, in Issei's order.
#[derive(Clone, Debug)]
pub(crate) struct ProjApp {
    /// Issei's id (`api`, `slug/api`).
    pub(crate) id: String,
    /// Its name in the debug set (`[a-z0-9_-]`).
    pub(crate) set_app: String,
    /// Started under its debugger.
    pub(crate) debug: bool,
    /// What Issei says of it: `starting`, `running`, `up`, `done`,
    /// `exited`, `failed`.
    pub(crate) word: &'static str,
    /// Why it failed / how it exited.
    pub(crate) reason: Option<String>,
}

/// A line one app printed.
#[derive(Clone, Debug)]
struct OutLine {
    app: String,
    stderr: bool,
    text: String,
}

/// A project being debugged in this tab.
pub(crate) struct ProjectSession {
    pub(crate) open: DebugProjectOpen,
    /// [`DebugProjectOpen::key`]: what a detach keeps it under.
    pub(crate) key: String,
    /// The debug set's name (the project or profile, Pluck's spelling).
    pub(crate) set_name: String,
    /// The Issei child (`None` once detached).
    pub(crate) launch: Option<IsseiLaunch>,
    /// The last event sequence copied.
    seen: u64,
    pub(crate) apps: Vec<ProjApp>,
    /// Every output line (the Output tab rebuilds from it on a switch).
    lines: VecDeque<OutLine>,
    pub(crate) output: ViewerPane,
    pub(crate) output_rows: Vec<ConsoleRow>,
    pub(crate) output_follow: bool,
    pub(crate) issei: ViewerPane,
    pub(crate) issei_rows: Vec<ConsoleRow>,
    pub(crate) issei_follow: bool,
    pub(crate) source: Source,
    /// What the Output tab was built for: `Some(app)`, `None` = every app.
    shown: Option<Option<String>>,
    pub(crate) tab: BottomTab,
    /// `<leader> d k`'s choice of the left column: `None` until pressed
    /// (the debug column from the start in a wide terminal, at a stop in
    /// a narrow one), then the file tree or the debug column (8.20.0;
    /// `debug_panel_bottom::side_shown`).
    pub(crate) column: Option<Column>,
    /// `=` / `-` on the bottom panel (rows over a third of the body).
    pub(crate) rows_delta: i16,
    /// Issei wrote `down` (the apps are stopped, `.env` restored).
    pub(crate) down: bool,
    /// `<leader> d q` asked Issei to stop.
    pub(crate) stopping: bool,
    /// 8.21: the SIGTERM waits for these (each app's lldb-dap letting go:
    /// a process lldb holds stopped cannot take a signal or read
    /// debugpy's goodbye) or `NATIVE_LET_GO` after the `Instant`.
    pub(crate) stop_after: Option<(std::time::Instant, Vec<std::sync::Arc<kludge_dap::EndGate>>)>,
    /// Issei's end (without `down`) has been said.
    ended_said: bool,
}

impl ProjectSession {
    fn new(open: DebugProjectOpen, launch: IsseiLaunch) -> Self {
        Self {
            key: open.key(),
            set_name: project_set_name(&open),
            open,
            launch: Some(launch),
            seen: 0,
            apps: Vec::new(),
            lines: VecDeque::new(),
            output: dap_log_pane(JsonDoc::plain(String::new(), "log")),
            output_rows: Vec::new(),
            output_follow: true,
            issei: dap_log_pane(JsonDoc::plain(String::new(), "log")),
            issei_rows: Vec::new(),
            issei_follow: true,
            source: Source::Front,
            shown: None,
            tab: BottomTab::Output,
            column: None,
            rows_delta: 0,
            down: false,
            stopping: false,
            stop_after: None,
            ended_said: false,
        }
    }

    /// The app called `id` (Issei's id).
    fn app_mut(&mut self, id: &str) -> Option<&mut ProjApp> {
        self.apps.iter_mut().find(|a| a.id == id)
    }

    /// The pane of a viewer tab (`None` for the console: the editor's).
    pub(crate) fn pane_mut(&mut self) -> Option<(&mut ViewerPane, &mut bool)> {
        match self.tab {
            BottomTab::Output => Some((&mut self.output, &mut self.output_follow)),
            BottomTab::Issei => Some((&mut self.issei, &mut self.issei_follow)),
            BottomTab::Console => None,
        }
    }

    /// The doc's text of the Output tab (tests).
    #[cfg(test)]
    pub(crate) fn output_text(&self) -> String {
        self.output.doc.text.clone()
    }

    /// The doc's text of the Issei tab (tests).
    #[cfg(test)]
    pub(crate) fn issei_text(&self) -> String {
        self.issei.doc.text.clone()
    }
}

/// A debug set's name for a project or profile: Pluck's `set_name` rule
/// (anything but `[A-Za-z0-9_-]` becomes `-`), so a set Pluck opened for
/// the project and this one share their workspaces.
pub(crate) fn set_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() { "project".into() } else { s }
}

/// How long a session's end waits for Issei's `down` (8.19.1): its
/// teardown is a SIGTERM per app group, a grace, then SIGKILL. Past it the
/// session ends anyway; Issei finishes on its own (it also stops when its
/// parent goes).
pub(crate) const END_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long Issei's SIGTERM waits for every app's lldb-dap to let go
/// (8.21): its disconnect resumes and detaches a process it holds
/// stopped, which until then takes no signal and no goodbye.
pub(crate) const NATIVE_LET_GO: std::time::Duration = std::time::Duration::from_secs(3);

/// The debug set a launch opens (8.19.1): a project's is [`set_name`] of
/// its slug, Pluck's spelling; a profile's is `profile-<name>`, so a
/// project and a profile of the same name never share a set (its
/// workspaces, its remembered row, `--set <s> --close`).
pub(crate) fn project_set_name(open: &DebugProjectOpen) -> String {
    match &open.profile {
        Some(p) => format!("profile-{}", set_name(p)),
        None => set_name(&open.name()),
    }
}

/// An app's name in the debug set: Issei's id lowercased, anything but
/// `[a-z0-9_-]` as `-` (`slug/api` -> `slug-api`).
pub(crate) fn set_app_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The Output tab's line for `l`: tagged with its app when every app's
/// output shows.
fn out_row(l: &OutLine, tagged: bool) -> (String, ConsoleRow) {
    let kind = if l.stderr {
        ConsoleKind::Stderr
    } else {
        ConsoleKind::Stdout
    };
    if tagged {
        console_row(kind, &format!("[{}] {}", l.app, l.text))
    } else {
        console_row(kind, &l.text)
    }
}

/// The picker's items: a project (every app under its debugger), each
/// app of it alone, each profile. The target rides in `path`.
pub(crate) fn picker_items(
    projects: &serde_json::Value,
    profiles: &serde_json::Value,
    issei: Option<&str>,
) -> Vec<lsp_ui::PickItem> {
    let target = |open: DebugProjectOpen| -> PathBuf {
        let json = serde_json::to_string(&open).unwrap_or_default();
        PathBuf::from(format!("{}{json}", kludge_tab_api::TARGET_DEBUG_PROJECT))
    };
    let item = |label: String, detail: String, path: PathBuf| lsp_ui::PickItem {
        label,
        detail,
        path,
        line: 0,
        col: 0,
    };
    let base = DebugProjectOpen {
        issei: issei.map(str::to_string),
        ..Default::default()
    };
    let mut out = Vec::new();
    for p in projects.as_array().into_iter().flatten() {
        let Some(slug) = p["slug"].as_str() else {
            continue;
        };
        let root = p["root"].as_str().unwrap_or("");
        let apps: Vec<&serde_json::Value> = p["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["enabled"].as_bool().unwrap_or(true))
            .collect();
        out.push(item(
            format!("{slug}  (every app, debugged)"),
            root.to_string(),
            target(DebugProjectOpen {
                project: Some(slug.to_string()),
                ..base.clone()
            }),
        ));
        for a in apps {
            let Some(id) = a["id"].as_str() else {
                continue;
            };
            let kind = a["debug_kind"].as_str().unwrap_or("");
            out.push(item(
                format!("{slug} / {id}"),
                format!("debug {id}, run the rest  {kind}"),
                target(DebugProjectOpen {
                    project: Some(slug.to_string()),
                    debug_apps: vec![id.to_string()],
                    ..base.clone()
                }),
            ));
        }
    }
    for p in profiles.as_array().into_iter().flatten() {
        let Some(name) = p["name"].as_str() else {
            continue;
        };
        let apps: Vec<String> = p["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| Some(format!("{}/{}", a["project"].as_str()?, a["app"].as_str()?)))
            .collect();
        out.push(item(
            format!("profile {name}"),
            apps.join(", "),
            target(DebugProjectOpen {
                profile: Some(name.to_string()),
                ..base.clone()
            }),
        ));
    }
    out
}

/// What the picker's lookup thread hands back.
pub(crate) type PickerReply = Result<Vec<lsp_ui::PickItem>, String>;

/// Run `issei <args>` and parse its stdout as JSON (the picker's thread).
fn issei_json(
    program: &Path,
    args: &[&str],
    env: &[(String, String)],
    cwd: &Path,
) -> Result<serde_json::Value, String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null());
    kludge_tab_api::apply_env(&mut cmd, env);
    let out = cmd
        .output()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().next().unwrap_or("").trim();
        return Err(format!(
            "issei {}: {}",
            args.join(" "),
            crate::debug_launch::clean_text(line)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("issei {}: {e}", args.join(" ")))
}

impl EditorTab {
    /// `debug-project:<json>`: the picker (no project, no profile), else
    /// start (or take back) the launch.
    pub(crate) fn debug_project_open(&mut self, open: DebugProjectOpen) {
        if open.is_picker() {
            self.debug_project_picker(open.issei.clone());
            return;
        }
        if let Some(p) = self.project.as_ref() {
            let msg = if p.key == open.key() {
                format!("debug {}: already open here", p.open.name())
            } else {
                format!(
                    "debug {}: is open in this session - <leader> d q stops it first",
                    p.open.name()
                )
            };
            self.set_status(msg, StatusKind::Error);
            return;
        }
        if let Some(set) = self.debug_set.as_ref() {
            let msg = format!(
                "debug: debug set {} is open in this session - one debug view per session",
                set.name
            );
            self.set_status(msg, StatusKind::Error);
            return;
        }
        let name = open.name();
        // A launch this server kept running (`<leader> d l`): take it back.
        let kept = self
            .debug_board
            .as_ref()
            .and_then(|b| b.take_launch(&open.key()));
        let (launch, adopted) = match kept {
            Some(l) if !lock_log(&l).down() && lock_log(&l).exited.is_none() => (l, true),
            _ => match self.debug_project_spawn(&open) {
                Ok(l) => {
                    // On the server's list from now on: `--stop` and the
                    // server's end reach it before any debugger attaches.
                    if let Some(b) = self.debug_board.as_ref() {
                        b.track_launch(&open, l.handle());
                    }
                    (l, false)
                }
                Err(e) => {
                    self.set_status(format!("debug {name}: {e}"), StatusKind::Error);
                    return;
                }
            },
        };
        self.project = Some(ProjectSession::new(open, launch));
        self.dap_panel_open = true;
        let msg = if adopted {
            format!("debug {name}: took back the running apps - attaching as they listen")
        } else {
            format!(
                "debug {name}: issei launch started - each app attaches when its debugger listens"
            )
        };
        self.set_status(msg, StatusKind::Info);
    }

    /// Start `issei launch` for `open`.
    fn debug_project_spawn(&self, open: &DebugProjectOpen) -> Result<IsseiLaunch, String> {
        let env = self.ctx.child_env();
        let program = match open.issei.as_deref() {
            Some(p) => PathBuf::from(p),
            None => crate::debug_launch::find_program("issei", &env).ok_or(
                "issei is not on PATH - install Issei 5.0.0 or newer (or attach to running apps: kludge debug --set <name> --app <app>=<root>:<port>:<adapter>)",
            )?,
        };
        let base = self
            .project_events_base
            .clone()
            .or_else(|| self.debug_board.as_ref().and_then(|b| b.events_base()));
        let dir = crate::debug_launch::events_dir(base.as_deref())?;
        IsseiLaunch::start(&program, open, &dir, &self.ctx.cwd_buf(), &env)
    }

    /// `<leader> d p` / the palette / an empty `debug-project:`: list the
    /// projects, their apps and the profiles (`issei list --json`, `issei
    /// profile list --json`, on a thread).
    pub(crate) fn debug_project_picker(&mut self, issei: Option<String>) {
        let env = self.ctx.child_env();
        let program = match issei {
            Some(p) => PathBuf::from(p),
            None => match crate::debug_launch::find_program("issei", &env) {
                Some(p) => p,
                None => {
                    self.set_status(
                        "debug project: issei is not on PATH - install Issei 5.0.0 or newer".into(),
                        StatusKind::Error,
                    );
                    return;
                }
            },
        };
        let cwd = self.ctx.cwd_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let issei = program.to_string_lossy().into_owned();
        let spawned = std::thread::Builder::new()
            .name("kludge-issei-list".into())
            .spawn(move || {
                let reply = issei_json(&program, &["list", "--json"], &env, &cwd).map(|projects| {
                    let profiles = issei_json(&program, &["profile", "list", "--json"], &env, &cwd)
                        .unwrap_or(serde_json::Value::Null);
                    picker_items(&projects, &profiles, Some(&issei))
                });
                let _ = tx.send(reply);
            });
        match spawned {
            Ok(_) => {
                self.project_pick_rx = Some(rx);
                self.set_status(
                    "debug project: asking issei for the projects...".into(),
                    StatusKind::Info,
                );
            }
            Err(e) => self.set_status(format!("debug project: {e}"), StatusKind::Error),
        }
    }

    /// The picker's answer, from `poll`.
    fn poll_project_picker(&mut self) -> bool {
        let Some(rx) = self.project_pick_rx.as_ref() else {
            return false;
        };
        let reply = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("issei list ended without an answer".into())
            }
        };
        self.project_pick_rx = None;
        match reply {
            Ok(items) if items.is_empty() => self.set_status(
                "debug project: issei has no projects - issei add <path>".into(),
                StatusKind::Info,
            ),
            Ok(items) => {
                self.picker =
                    Some(lsp_ui::Picker::new("debug a project", items).with_verb("debug"));
                self.project_picking = true;
            }
            Err(e) => self.set_status(format!("debug project: {e}"), StatusKind::Error),
        }
        true
    }

    /// The picker's `Enter`.
    pub(crate) fn debug_project_pick(&mut self, it: &lsp_ui::PickItem) {
        let path = it.path.to_string_lossy().into_owned();
        let Some(json) = path.strip_prefix(kludge_tab_api::TARGET_DEBUG_PROJECT) else {
            return;
        };
        match serde_json::from_str::<DebugProjectOpen>(json) {
            Ok(open) => self.debug_project_open(open),
            Err(e) => self.set_status(format!("debug project: {e}"), StatusKind::Error),
        }
    }

    /// From `poll`: the picker's answer, then what the events tail read.
    pub(crate) fn poll_debug_project(&mut self) -> bool {
        let picked = self.poll_project_picker();
        let Some(mut p) = self.project.take() else {
            return picked;
        };
        if let Some((at, gates)) = p.stop_after.as_ref()
            && (gates.iter().all(|g| g.is_ended()) || at.elapsed() >= NATIVE_LET_GO)
        {
            p.stop_after = None;
            if let Some(l) = p.launch.as_ref() {
                l.stop();
            }
        }
        let (evs, seq, exited) = match p.launch.as_ref() {
            Some(l) => {
                let g = lock_log(l);
                let (evs, seq) = g.since(p.seen);
                (evs, seq, g.exited.clone())
            }
            None => (Vec::new(), p.seen, None),
        };
        p.seen = seq;
        let mut changed = !evs.is_empty();
        let mut issei_lines: Vec<(String, ConsoleRow)> = Vec::new();
        let mut new_out: Vec<OutLine> = Vec::new();
        for ev in evs {
            if let Some((text, error)) = ev.issei_line() {
                let kind = if error {
                    ConsoleKind::Error
                } else {
                    ConsoleKind::Stdout
                };
                issei_lines.push(console_row(kind, &text));
            }
            match ev {
                Ev::Planned(apps) => {
                    for a in apps {
                        if p.app_mut(&a.id).is_none() {
                            p.apps.push(ProjApp {
                                set_app: set_app_name(&a.id),
                                id: a.id,
                                debug: a.debug,
                                word: "starting",
                                reason: None,
                            });
                        }
                    }
                }
                Ev::Output { app, stderr, line } => {
                    if p.app_mut(&app).is_none() && !app.is_empty() {
                        p.apps.push(ProjApp {
                            set_app: set_app_name(&app),
                            id: app.clone(),
                            debug: false,
                            word: "running",
                            reason: None,
                        });
                    }
                    new_out.push(OutLine {
                        app,
                        stderr,
                        text: line,
                    });
                }
                Ev::Spawned { app, .. } | Ev::Up(app) => {
                    if let Some(a) = p.app_mut(&app)
                        && a.word == "starting"
                    {
                        a.word = "running";
                    }
                }
                Ev::Done(app) => {
                    if let Some(a) = p.app_mut(&app) {
                        a.word = "done";
                    }
                }
                Ev::Exited { app, code, signal } => {
                    let how = crate::debug_launch::exit_words(code, signal);
                    // Taken down by Issei (a stop, or another app's
                    // failure): `stopped` once `down` comes, not news.
                    let quiet = p.stopping || p.down;
                    let Some(a) = p.app_mut(&app) else {
                        continue;
                    };
                    if a.word != "failed" && !quiet {
                        a.word = if code == Some(0) { "done" } else { "exited" };
                        a.reason = Some(how.clone());
                    }
                    let set_app = a.set_app.clone();
                    // Its debugger lets go either way (nothing reattaches
                    // to a port no program holds any more); during a
                    // teardown the status keeps what explains it.
                    let kept = quiet.then(|| self.status.clone());
                    self.debug_project_app_gone(&set_app, &format!("exited ({how})"));
                    if let Some(kept) = kept {
                        self.status = kept;
                    } else if code != Some(0) {
                        self.set_status(
                            format!("debug: {app} exited ({how}) - its lines are in Output (s picks the app)"),
                            StatusKind::Error,
                        );
                    }
                }
                Ev::Fail { app, reason } => match p.app_mut(&app) {
                    Some(a) => {
                        a.word = "failed";
                        a.reason = Some(reason.clone());
                        let set_app = a.set_app.clone();
                        self.debug_project_app_gone(&set_app, &reason);
                        // Its lines are what explains it: Output shows them.
                        if p.source == Source::Front
                            && self.project_front_id(&p).as_deref() != Some(app.as_str())
                        {
                            p.source = Source::App(app.clone());
                        }
                        p.tab = BottomTab::Output;
                        self.set_status(
                            format!("debug: {app} failed: {reason} - its lines are in Output"),
                            StatusKind::Error,
                        );
                    }
                    None => {
                        // The launch itself was refused.
                        p.tab = BottomTab::Issei;
                        self.set_status(
                            format!("debug: issei: {reason} - the Issei tab has its lines"),
                            StatusKind::Error,
                        );
                    }
                },
                Ev::DebugReady(r) => self.debug_project_ready(&mut p, r),
                Ev::DebugFail { app, reason } => {
                    self.set_status(
                        format!("debug: {app}: the debugger did not start: {reason}"),
                        StatusKind::Error,
                    );
                }
                // A teardown (a stop, or a failed service taking the rest
                // down): the exits that follow keep the culprit's status.
                Ev::Stopping(_) | Ev::Teardown { .. } => p.stopping = true,
                Ev::Down { errors } => {
                    p.down = true;
                    // A failed app took the launch down: that stays the news.
                    let failed: Vec<&str> = p
                        .apps
                        .iter()
                        .filter(|a| a.word == "failed")
                        .map(|a| a.id.as_str())
                        .collect();
                    let msg = if !failed.is_empty() && errors.is_empty() {
                        format!(
                            "debug {}: {} failed - every app stopped, .env files restored; its lines are in Output",
                            p.open.name(),
                            failed.join(", ")
                        )
                    } else if errors.is_empty() {
                        format!("debug {}: apps stopped, .env files restored", p.open.name())
                    } else {
                        format!(
                            "debug {}: stopped with errors: {}",
                            p.open.name(),
                            errors.join("; ")
                        )
                    };
                    let kind = if errors.is_empty() && failed.is_empty() {
                        StatusKind::Info
                    } else {
                        StatusKind::Error
                    };
                    self.set_status(msg, kind);
                }
                Ev::AllUp | Ev::Note { .. } => {}
            }
        }
        // Issei is gone without saying `down` (killed, crashed): say so,
        // with its lines in front.
        if let Some(how) = exited
            && !p.down
            && !p.ended_said
        {
            p.ended_said = true;
            changed = true;
            p.tab = BottomTab::Issei;
            let before = if p.apps.is_empty() {
                " before planning any app"
            } else {
                ""
            };
            issei_lines.push(console_row(
                ConsoleKind::Error,
                &format!("issei ended ({how}){before}"),
            ));
            self.set_status(
                format!(
                    "debug {}: issei ended ({how}){before} - the Issei tab has its last lines",
                    p.open.name()
                ),
                StatusKind::Error,
            );
        }
        if !issei_lines.is_empty() {
            let (lines, rows): (Vec<String>, Vec<ConsoleRow>) = issei_lines.into_iter().unzip();
            append_log(
                &mut p.issei,
                &mut p.issei_follow,
                &lines,
                false,
                DAP_CONSOLE_MAX_LINES,
                DAP_CONSOLE_KEEP_LINES,
                Some((&mut p.issei_rows, rows)),
                false,
            );
        }
        // The Output tab: rebuilt when what it shows moved (a front
        // switch, `s`), else the new lines of what it shows.
        let want = self.project_shown(&p);
        if p.shown.as_ref() != Some(&want) {
            for l in new_out {
                push_line(&mut p.lines, l);
            }
            p.shown = Some(want.clone());
            rebuild_output(&mut p, &want);
            changed = true;
        } else if !new_out.is_empty() {
            let mut lines = Vec::new();
            let mut rows = Vec::new();
            for l in new_out {
                if want.as_ref().is_none_or(|a| *a == l.app) {
                    let (t, r) = out_row(&l, want.is_none());
                    lines.push(t);
                    rows.push(r);
                }
                push_line(&mut p.lines, l);
            }
            append_log(
                &mut p.output,
                &mut p.output_follow,
                &lines,
                false,
                DAP_CONSOLE_MAX_LINES,
                DAP_CONSOLE_KEEP_LINES,
                Some((&mut p.output_rows, rows)),
                false,
            );
        }
        self.project = Some(p);
        changed || picked
    }

    /// `debug_ready`: attach to the app (the set opens with the first).
    fn debug_project_ready(&mut self, p: &mut ProjectSession, r: Ready) {
        let Some(a) = p.app_mut(&r.app) else {
            return;
        };
        let set_app = a.set_app.clone();
        let (Some(adapter), Some(port)) = (debug_set::AppAdapter::parse(&r.adapter), r.port) else {
            let note = format!(
                "{}: Kludge attaches to debugpy and node apps; {} is not one - attach to it yourself",
                r.app, r.adapter
            );
            let row = console_row(ConsoleKind::Error, &note);
            append_log(
                &mut p.issei,
                &mut p.issei_follow,
                &[row.0],
                false,
                DAP_CONSOLE_MAX_LINES,
                DAP_CONSOLE_KEEP_LINES,
                Some((&mut p.issei_rows, vec![row.1])),
                false,
            );
            return;
        };
        let dir = if r.cwd.is_empty() { &r.root } else { &r.cwd };
        let root = std::fs::canonicalize(dir)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| dir.clone());
        let entry = r.entry.clone().filter(|e| Path::new(e).is_absolute());
        let arg = debug_set::DebugAppArg {
            app: set_app,
            root,
            port,
            adapter,
            entry,
            native: r.native.clone(),
        };
        let ours = self
            .debug_set
            .as_ref()
            .is_some_and(|s| s.name == p.set_name);
        if ours {
            self.debug_set_add(arg);
        } else {
            let status = self.status.clone();
            self.debug_set_open_with(
                debug_set::DebugSetOpen {
                    name: p.set_name.clone(),
                    apps: vec![arg],
                },
                true,
            );
            // The project's status line stays the one in front unless the
            // set had something to say about the file.
            if self.status.is_none() {
                self.status = status;
            }
        }
    }

    /// An app Issei says ended or failed: its debugger let go (it is not
    /// coming back on this port).
    fn debug_project_app_gone(&mut self, set_app: &str, why: &str) {
        let in_set = self
            .debug_set
            .as_ref()
            .is_some_and(|s| s.apps.iter().any(|a| a.cfg.app == set_app));
        if in_set {
            self.debug_set_app_ended(debug_set::EndedNote {
                app: set_app.to_string(),
                reason: Some(why.to_string()),
            });
        }
    }

    /// Issei's id of the front app: the set's front, else the first app
    /// under the debugger, else the first app.
    pub(crate) fn project_front_id(&self, p: &ProjectSession) -> Option<String> {
        if let Some(set) = self.debug_set.as_ref() {
            let front = &set.apps[set.front].cfg.app;
            if let Some(a) = p.apps.iter().find(|a| &a.set_app == front) {
                return Some(a.id.clone());
            }
        }
        p.apps
            .iter()
            .find(|a| a.debug)
            .or(p.apps.first())
            .map(|a| a.id.clone())
    }

    /// What the Output tab shows: `Some(app)`, `None` = every app.
    fn project_shown(&self, p: &ProjectSession) -> Option<String> {
        match &p.source {
            Source::All => None,
            Source::App(a) => Some(a.clone()),
            Source::Front => Some(self.project_front_id(p).unwrap_or_default()),
        }
    }

    /// The source selector's word (`api`, `all apps`).
    pub(crate) fn project_source_word(&self, p: &ProjectSession) -> String {
        match self.project_shown(p) {
            None => "all apps".into(),
            Some(a) if a.is_empty() => "front app".into(),
            Some(a) => a,
        }
    }

    /// `s` on the bottom panel: the front app -> each app -> every app.
    pub(crate) fn project_cycle_source(&mut self) {
        let Some(mut p) = self.project.take() else {
            return;
        };
        let ids: Vec<String> = p.apps.iter().map(|a| a.id.clone()).collect();
        p.source = match &p.source {
            Source::Front => ids
                .first()
                .map(|a| Source::App(a.clone()))
                .unwrap_or(Source::All),
            Source::App(a) => match ids.iter().position(|x| x == a) {
                Some(i) if i + 1 < ids.len() => Source::App(ids[i + 1].clone()),
                _ => Source::All,
            },
            Source::All => Source::Front,
        };
        let want = self.project_shown(&p);
        p.shown = Some(want.clone());
        rebuild_output(&mut p, &want);
        let word = match &p.source {
            Source::Front => format!("the front app ({})", self.project_source_word(&p)),
            Source::App(a) => a.clone(),
            Source::All => "every app, each line tagged".into(),
        };
        p.tab = BottomTab::Output;
        self.project = Some(p);
        self.set_status(format!("output: {word} (s next)"), StatusKind::Info);
    }

    /// `<leader> d q`: stop the apps (one SIGTERM to Issei; `down` says
    /// when they are stopped).
    pub(crate) fn debug_project_stop(&mut self) {
        let Some(p) = self.project.as_mut() else {
            self.set_status(
                "no project is being debugged - kludge debug --project <slug> (or <leader> d p)"
                    .into(),
                StatusKind::Info,
            );
            return;
        };
        let name = p.open.name();
        if p.down {
            self.set_status(format!("debug {name}: already stopped"), StatusKind::Info);
            return;
        }
        let sent = self.project_stop_after_native();
        let msg = if sent {
            format!("debug {name}: stopping the apps (issei restores the .env files)...")
        } else {
            format!("debug {name}: already stopping")
        };
        self.set_status(msg, StatusKind::Info);
    }

    /// `<leader> d l`: leave the apps running and let this view go. The
    /// launch is kept by the server (`DebugSetBoard`): a later `kludge
    /// debug --project` of the same project (and env) takes it back and
    /// attaches again; the server's end stops the apps.
    pub(crate) fn debug_project_detach(&mut self) {
        let Some(p) = self.project.as_ref() else {
            self.set_status("no project is being debugged".into(), StatusKind::Info);
            return;
        };
        let name = p.open.name();
        if p.down {
            self.set_status(
                format!("debug {name}: the apps are stopped - nothing to leave running"),
                StatusKind::Info,
            );
            return;
        }
        let Some(board) = self.debug_board.clone() else {
            self.set_status(
                format!("debug {name}: leaving the apps running needs the kludge server - <leader> d q stops them"),
                StatusKind::Error,
            );
            return;
        };
        let Some(mut p) = self.project.take() else {
            return;
        };
        if let Some(l) = p.launch.take() {
            board.keep_launch(p.key.clone(), l);
        }
        if self
            .debug_set
            .as_ref()
            .is_some_and(|s| s.name == p.set_name)
        {
            self.debug_set_close();
        }
        self.dap_leave_panel();
        self.set_status(
            format!(
                "debug {name}: the apps keep running - kludge debug {} attaches again",
                what_to_type(&p.open)
            ),
            StatusKind::Info,
        );
    }

    /// The session's last client went away (8.19.1: a pane or tab closed,
    /// the client killed or crashed, the terminal gone, a switch to
    /// another session) - anything but `<leader> d l`, which hands the
    /// launch to the server first. The apps stop as `<leader> d q` stops
    /// them (one SIGTERM); a detached session still polls, so `down`
    /// lands. True when the SIGTERM went now.
    pub(crate) fn debug_project_client_gone(&mut self) -> bool {
        let Some(p) = self.project.as_mut() else {
            return false;
        };
        let Some(l) = p.launch.as_ref() else {
            return false;
        };
        if p.down || !l.handle().is_live() {
            return false;
        }
        let name = p.open.name();
        let sent = self.project_stop_after_native();
        self.set_status(
            format!(
                "debug {name}: its client went away - stopping the apps (issei restores the .env files); <leader> d l leaves them running"
            ),
            StatusKind::Info,
        );
        sent
    }

    /// The session ends (a quit, `--end`, `--set <s> --close`, the
    /// server's end; 8.19.1): the apps stop and the end waits for `down`,
    /// at most `wait`, so the `.env` files are back before the session is
    /// gone. A launch `<leader> d l` left on the board is not this
    /// session's.
    pub(crate) fn debug_project_end(&mut self, wait: std::time::Duration) {
        let Some(h) = self
            .project
            .as_ref()
            .and_then(|p| p.launch.as_ref())
            .map(IsseiLaunch::handle)
        else {
            return;
        };
        if !h.is_live() {
            return;
        }
        // 8.21: lldb lets go first (the session thread is ending; a
        // short wait here is the point).
        let gates = self.native_let_go();
        let until = std::time::Instant::now() + NATIVE_LET_GO;
        while !gates.iter().all(|g| g.is_ended()) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        h.stop();
        crate::debug_launch::wait_down(&[h], wait);
    }

    /// The stop of `<leader> d q` and a client gone (8.21): every app's
    /// lldb-dap lets go first (a process it holds stopped would take
    /// neither Issei's SIGTERM nor debugpy's goodbye until it does), and
    /// Issei's SIGTERM follows from `poll_debug_project` once each has
    /// gone, at most `NATIVE_LET_GO` later; with no native side, at once.
    /// True when the SIGTERM went now or is on its way.
    fn project_stop_after_native(&mut self) -> bool {
        let gates = self.native_let_go();
        let Some(p) = self.project.as_mut() else {
            return false;
        };
        p.stopping = true;
        let Some(l) = p.launch.as_ref() else {
            return false;
        };
        if gates.is_empty() {
            return l.stop();
        }
        if p.stop_after.is_some() || !l.handle().is_live() {
            return false;
        }
        p.stop_after = Some((std::time::Instant::now(), gates));
        true
    }

    /// `<leader> d k` (8.20.0): flips the left column between the debug
    /// column and the file tree, from what is on screen now. The choice
    /// holds until the apps are down, when the file tree is back.
    pub(crate) fn debug_project_flip_column(&mut self) {
        if self.project.is_none() {
            self.set_status("no project is being debugged".into(), StatusKind::Info);
            return;
        }
        let shown = self.project_side_shown(self.last_width);
        // A side pane with the keys would keep the column up: they go
        // back to the code (or the tree) with the flip.
        if shown
            && matches!(
                self.dap_pane_focus,
                DapPaneFocus::Variables | DapPaneFocus::Watches | DapPaneFocus::Stack
            )
        {
            self.dap_leave_panel();
        }
        let to = if shown { Column::Files } else { Column::Debug };
        if to == Column::Files && self.explorer.is_none() {
            // The tree by the editor's one rule (8.20.1): the app's root
            // for its file, the file revealed.
            let file = self.explorer_file();
            self.explorer = Some(self.explorer_for(file.as_deref()));
        }
        if to == Column::Debug {
            self.explorer_focused = false;
        }
        if let Some(p) = self.project.as_mut() {
            p.column = Some(to);
        }
        let msg = match to {
            Column::Files => "debug: the file tree - <leader> d k brings the debug column back",
            Column::Debug => "debug: the debug column - <leader> d k brings the file tree back",
        };
        self.set_status(msg.into(), StatusKind::Info);
    }

    /// `<leader> w N` while a project is open: its Nth app - a debugged
    /// one comes to the front; one that only runs shows in Output.
    pub(crate) fn project_nth(&mut self, n: usize) -> bool {
        let Some(p) = self.project.as_ref() else {
            return false;
        };
        let Some(app) = p.apps.get(n).cloned() else {
            self.set_status(
                format!("no app {} ({} in this launch)", n + 1, p.apps.len()),
                StatusKind::Info,
            );
            return true;
        };
        let at = self
            .debug_set
            .as_ref()
            .and_then(|s| s.apps.iter().position(|a| a.cfg.app == app.set_app));
        match at {
            Some(i) => {
                self.debug_set_switch(i);
                if let Some(p) = self.project.as_mut()
                    && matches!(p.source, Source::App(_))
                {
                    p.source = Source::Front;
                }
            }
            None => {
                if let Some(p) = self.project.as_mut() {
                    p.source = Source::App(app.id.clone());
                    p.tab = BottomTab::Output;
                }
                let why = if app.debug {
                    "its debugger is not attached yet"
                } else {
                    "it runs without the debugger"
                };
                self.set_status(format!("output: {} ({why})", app.id), StatusKind::Info);
            }
        }
        true
    }

    /// The header row: the project, each app with its state (the front
    /// marked), the step keys.
    pub(crate) fn project_header(&self, p: &ProjectSession, width: u16) -> Vec<Span<'static>> {
        let mut spans = vec![Span::styled(
            format!("{} ", p.open.name()),
            Style::default().add_modifier(Modifier::BOLD),
        )];
        let front = self.project_front_id(p);
        for (i, a) in p.apps.iter().enumerate() {
            let word = self.project_app_word(p, a);
            let tag = self.project_native_tag(p, a);
            let label = format!("{} {} [{word}{tag}]", i + 1, a.id);
            let style = if front.as_deref() == Some(a.id.as_str()) && self.debug_set.is_some() {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(match word {
                    "stopped" => Color::LightYellow,
                    "attached" | "running" | "up" => Color::LightGreen,
                    "failed" | "exited" | "ended" => Color::LightRed,
                    "off" | "done" => Color::DarkGray,
                    _ => Color::Gray,
                })
            };
            spans.push(Span::raw(" "));
            spans.push(Span::styled(label, style));
        }
        let tail = if p.down {
            "   stopped".to_string()
        } else if p.stopping {
            "   stopping...".to_string()
        } else if p.launch.is_none() {
            String::new()
        } else {
            let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            let flip = if self.project_side_shown(width) {
                "<leader> d k files"
            } else {
                "<leader> d k debug"
            };
            let hints = [
                "F5 continue",
                "F10 over",
                "F11 into",
                "S-F11 out",
                "<leader> d q stop",
                flip,
            ];
            fit_hints(&hints, (width as usize).saturating_sub(used))
        };
        spans.push(Span::styled(tail, Style::default().fg(Color::DarkGray)));
        spans
    }

    /// An app's header word: Issei's end first (failed / exited / done),
    /// else its debugger's, else Issei's (starting / running).
    pub(crate) fn project_app_word(&self, p: &ProjectSession, a: &ProjApp) -> &'static str {
        if matches!(a.word, "failed" | "exited" | "done") {
            return a.word;
        }
        if p.down {
            return "stopped";
        }
        if let Some(set) = self.debug_set.as_ref()
            && let Some(i) = set.apps.iter().position(|x| x.cfg.app == a.set_app)
        {
            if self.native_stopped(i) {
                return "stopped";
            }
            return set.apps[i].word(&self.py_state(i));
        }
        a.word
    }

    /// 8.21: what the header says of an app's rust debugger after its
    /// word (`: rust`, ` + native`...); empty while the apps run on or
    /// are down, or it has none.
    fn project_native_tag(&self, p: &ProjectSession, a: &ProjApp) -> String {
        if p.down || matches!(a.word, "failed" | "exited" | "done") {
            return String::new();
        }
        self.debug_set
            .as_ref()
            .and_then(|set| set.apps.iter().position(|x| x.cfg.app == a.set_app))
            .map(|i| self.native_header_tag(i))
            .unwrap_or_default()
    }
}

/// The header's key hints in `room` columns: `"   "` then the hints, two
/// spaces apart, in order, as many whole ones as fit - one that does not
/// fit is dropped with every one after it, never cut mid-word (8.20.0:
/// `F5 continue  F10` was the header of a narrow pane). Empty when not
/// even the first fits.
pub(crate) fn fit_hints(hints: &[&str], room: usize) -> String {
    let mut out = String::new();
    for h in hints {
        let sep = if out.is_empty() { "   " } else { "  " };
        if out.len() + sep.len() + h.len() > room {
            break;
        }
        out.push_str(sep);
        out.push_str(h);
    }
    out
}

/// `--project acme --env dit` again, for the detach message.
fn what_to_type(open: &DebugProjectOpen) -> String {
    let mut s = match (&open.profile, &open.project) {
        (Some(p), _) => format!("--profile {p}"),
        (None, Some(s)) => format!("--project {s}"),
        _ => String::new(),
    };
    if let Some(e) = &open.env {
        s.push_str(&format!(" --env {e}"));
    }
    s
}

fn lock_log(l: &IsseiLaunch) -> std::sync::MutexGuard<'_, crate::debug_launch::LaunchLog> {
    l.log.lock().unwrap_or_else(|e| e.into_inner())
}

fn push_line(lines: &mut VecDeque<OutLine>, l: OutLine) {
    lines.push_back(l);
    while lines.len() > LINES_KEPT {
        lines.pop_front();
    }
}

/// The Output tab rebuilt for `want` (`None`: every app, tagged).
fn rebuild_output(p: &mut ProjectSession, want: &Option<String>) {
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    for l in p.lines.iter() {
        if want.as_ref().is_none_or(|a| *a == l.app) {
            let (t, r) = out_row(l, want.is_none());
            lines.push(t);
            rows.push(r);
        }
    }
    append_log(
        &mut p.output,
        &mut p.output_follow,
        &lines,
        true,
        DAP_CONSOLE_MAX_LINES,
        DAP_CONSOLE_KEEP_LINES,
        Some((&mut p.output_rows, rows)),
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_pluck_and_the_set_rules() {
        assert_eq!(set_name("acme web"), "acme-web");
        assert_eq!(set_app_name("Acme/API"), "acme-api");
    }

    #[test]
    fn the_picker_lists_projects_apps_and_profiles() {
        let projects = serde_json::json!([{
            "slug": "acme", "root": "/r",
            "apps": [{"id": "api", "enabled": true, "debug_kind": "debugpy"},
                     {"id": "old", "enabled": false}]
        }]);
        let profiles =
            serde_json::json!([{"name": "both", "apps": [{"project": "acme", "app": "api"}]}]);
        let items = picker_items(&projects, &profiles, Some("/bin/issei"));
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            ["acme  (every app, debugged)", "acme / api", "profile both"]
        );
        let p = items[1].path.to_string_lossy().into_owned();
        let open: DebugProjectOpen = serde_json::from_str(
            p.strip_prefix(kludge_tab_api::TARGET_DEBUG_PROJECT)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(open.project.as_deref(), Some("acme"));
        assert_eq!(open.debug_apps, ["api"]);
        assert_eq!(open.issei.as_deref(), Some("/bin/issei"));
    }
}
