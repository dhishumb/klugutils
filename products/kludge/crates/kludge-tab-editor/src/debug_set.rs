//! Debug sets (8.0, `docs/plans/debug-sets.md`): one workspace per app,
//! a debugger attached to each, and a stop switches workspaces.
//!
//! `kludge debug --set <name> --app <app>=<root>:<port>:<adapter>...`
//! opens a new session on the Editor with the target
//! [`kludge_tab_api::TARGET_DEBUG_SET`] + [`DebugSetOpen`] as JSON. The
//! editor then holds a [`DebugSetState`]: one [`AppDbg`] per app, each
//! with its own `DapManager` ([`kludge_dap::DapManager::sibling`] of this
//! session's, so nothing is shared between sessions) and its own editor
//! workspace `<set>/<app>` (the `editor/workspaces` row).
//!
//! **The front app's debugger is the editor's.** Its manager, session,
//! state and adapter capabilities ([`DapSlot`]) are swapped into the
//! tab's own `dap` / `dap_session` / `dap_state` ... fields, so the
//! debug panel, the step keys, the REPL and the stop handling are the
//! single-session code they always were. The other apps keep theirs in
//! their slot; the editor's own debugger (F5 outside a set) waits in
//! [`DebugSetState::normal`]. Switching apps saves the workspace left,
//! swaps the slots, loads the other workspace and replays its stop.
//!
//! **Every app's events are drained here** ([`EditorTab::poll_debug_set`],
//! from `Tab::poll`, front or not): the front app's go through
//! `apply_dap_event` (after the set's own bookkeeping), the others' are
//! handled here (breakpoints on `Initialized`, a stop's location, the
//! end of a connection). A background stop switches the front to that
//! app unless the front is stopped or another stop came within
//! [`STOP_COALESCE`]; then the status line names it and `<leader> d g`
//! goes there.
//!
//! **Reattach.** A connection that ends while the app is enabled goes
//! `waiting` and is attached again after [`REATTACH_EVERY`], doubling to
//! [`REATTACH_MAX`]; `DapManager::start` connects on the runtime, never
//! on this thread. The clock is [`DebugSetState::clock`] in tests.
//!
//! **Remembered** in KV [`DEBUG_SETS_TREE`] by set name
//! ([`DebugSetRow`]), saved on every change of apps / enabled / front
//! and on checkpoint.

use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use super::*;

/// KV table of the remembered debug sets, one [`DebugSetRow`] per name.
pub const DEBUG_SETS_TREE: &str = "editor/debug_sets";

/// Two stops this close together: the second one does not switch.
pub(crate) const STOP_COALESCE: Duration = Duration::from_millis(250);
/// A dropped connection's first retry; each failed attempt doubles it.
pub(crate) const REATTACH_EVERY: Duration = Duration::from_secs(1);
/// The longest wait between two attach attempts.
pub(crate) const REATTACH_MAX: Duration = Duration::from_secs(5);

/// The debugger an app listens for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppAdapter {
    /// `python -m debugpy --listen <port>`: kludge connects to the port.
    Debugpy,
    /// `node --inspect=<port>`: vscode-js-debug attaches to it.
    Node,
}

impl AppAdapter {
    /// `debugpy` / `node` (any case).
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "debugpy" => Some(Self::Debugpy),
            "node" => Some(Self::Node),
            _ => None,
        }
    }

    /// The name the CLI takes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Debugpy => "debugpy",
            Self::Node => "node",
        }
    }
}

/// One app of a set as remembered: `enabled` is `<leader> d d`'s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugApp {
    pub app: String,
    /// Absolute, canonical.
    pub root: String,
    pub port: u16,
    pub adapter: AppAdapter,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

/// A remembered set (KV [`DEBUG_SETS_TREE`], key = the name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugSetRow {
    pub v: u32,
    pub name: String,
    pub apps: Vec<DebugApp>,
    /// The app in front when it was last saved.
    #[serde(default)]
    pub front: String,
}

/// One `--app <app>=<root>:<port>:<adapter>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugAppArg {
    pub app: String,
    pub root: String,
    pub port: u16,
    pub adapter: AppAdapter,
}

/// What `kludge debug --set` hands the editor (the JSON after
/// [`kludge_tab_api::TARGET_DEBUG_SET`]): no apps = the remembered ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugSetOpen {
    pub name: String,
    pub apps: Vec<DebugAppArg>,
}

/// The remembered set `name`, if any.
pub fn load_set(kv: &dyn KvStore, name: &str) -> Option<DebugSetRow> {
    let bytes = kv.get(DEBUG_SETS_TREE, name.as_bytes()).ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// Every remembered set's name, sorted.
pub fn set_names(kv: &dyn KvStore) -> Vec<String> {
    let mut names: Vec<String> = kv
        .iter_keys(DEBUG_SETS_TREE, 0, usize::MAX)
        .unwrap_or_default()
        .into_iter()
        .map(|k| String::from_utf8_lossy(&k).into_owned())
        .collect();
    names.sort();
    names
}

/// The apps this run of set `open.name` debugs and the one in front.
/// Without `--app` values: the remembered apps. With them: those apps in
/// that order - a remembered app of the same name keeps its `enabled`,
/// a new one is on, a remembered one not given is dropped from the run
/// (its workspace row stays). The front is the remembered front when it
/// is still in the set, else the first app.
pub fn merge_open(
    remembered: Option<&DebugSetRow>,
    open: &DebugSetOpen,
) -> Result<(Vec<DebugApp>, usize), String> {
    let apps: Vec<DebugApp> = if open.apps.is_empty() {
        match remembered {
            Some(r) => r.apps.clone(),
            None => return Err(format!("no debug set `{}`", open.name)),
        }
    } else {
        open.apps
            .iter()
            .map(|a| DebugApp {
                app: a.app.clone(),
                root: a.root.clone(),
                port: a.port,
                adapter: a.adapter,
                enabled: remembered
                    .and_then(|r| r.apps.iter().find(|x| x.app == a.app))
                    .is_none_or(|x| x.enabled),
            })
            .collect()
    };
    if apps.is_empty() {
        return Err(format!("debug set `{}` has no apps", open.name));
    }
    let front = remembered
        .and_then(|r| apps.iter().position(|a| a.app == r.front))
        .unwrap_or(0);
    Ok((apps, front))
}

/// The apps whose root holds `path`, in set order: the longest root wins
/// when roots nest, and every app with that root when several share it
/// (one folder run two ways - each its own process and debug port - so
/// each debugger gets the file's breakpoints). Empty: no app's root
/// holds it. Roots compare by path components, so `/r/api` and
/// `/r/api/` are one root.
pub fn owners_of<'a>(roots: impl Iterator<Item = &'a str>, path: &Path) -> Vec<usize> {
    let mut best = 0;
    let mut owners = Vec::new();
    for (i, r) in roots.enumerate() {
        let root = Path::new(r);
        if !path.starts_with(root) {
            continue;
        }
        let depth = root.components().count();
        if depth > best {
            best = depth;
            owners.clear();
        }
        if depth == best {
            owners.push(i);
        }
    }
    owners
}

/// The workspace row of `app` in `set`.
pub(crate) fn workspace_name(set: &str, app: &str) -> String {
    format!("{set}/{app}")
}

/// The attach config for `app` (kludge-dap's `attach_to_port`), with the
/// session's child env (js-debug is a process this session spawns).
pub(crate) fn attach_config(set: &str, app: &DebugApp, env: Vec<(String, String)>) -> LaunchConfig {
    let mut c = LaunchConfig::attach_to_port(
        workspace_name(set, &app.app),
        app.adapter == AppAdapter::Node,
        app.port,
        app.root.clone(),
    );
    c.extra_env = env;
    c
}

/// The debugger fields the front app lends the editor (swapped in and
/// out by [`EditorTab::swap_dap_slot`]).
pub(crate) struct DapSlot {
    pub(crate) dap: Option<Arc<DapManager>>,
    pub(crate) session: Option<DapSession>,
    pub(crate) state: DapState,
    pub(crate) filters: Vec<kludge_dap::ExceptionFilter>,
    pub(crate) active_filters: BTreeSet<String>,
    pub(crate) caps: dap_vars::DapCaps,
    pub(crate) last_launch: Option<LaunchConfig>,
}

impl DapSlot {
    fn with(dap: Option<Arc<DapManager>>) -> Self {
        Self {
            dap,
            session: None,
            state: DapState::Idle,
            filters: Vec::new(),
            active_filters: BTreeSet::new(),
            caps: dap_vars::DapCaps::default(),
            last_launch: None,
        }
    }
}

/// Where an app's connection is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Link {
    /// `<leader> d d` turned it off: never retried.
    Off,
    /// Not connected; the next attach at `at`.
    Waiting { at: Instant },
    /// Connecting / in the handshake.
    Attaching,
    /// The adapter said `initialized`.
    Attached,
    /// Cannot attach (no adapter for it); `<leader> d d` twice retries.
    Failed(String),
}

/// One app of the open set.
pub(crate) struct AppDbg {
    pub(crate) cfg: DebugApp,
    /// Its debugger while it is not in front (empty while it is).
    pub(crate) slot: DapSlot,
    /// Its session's events: drained by `poll_debug_set`, front or not.
    pub(crate) events: Option<std_mpsc::Receiver<DapEvent>>,
    pub(crate) link: Link,
    /// The wait before the next attempt after a failed one.
    delay: Duration,
    /// Bumped when a session ends, so its queued events are dropped.
    epoch: u64,
    /// A background stop without a location: its stack request.
    stop_rx: Option<std_mpsc::Receiver<Result<Vec<kludge_dap::StackFrame>, String>>>,
}

impl AppDbg {
    /// The header's word for it, `state` its session's state.
    pub(crate) fn word(&self, state: &DapState) -> &'static str {
        if !self.cfg.enabled {
            return "off";
        }
        match &self.link {
            Link::Off => "off",
            Link::Failed(_) => "failed",
            Link::Waiting { .. } | Link::Attaching => "waiting",
            Link::Attached => match state {
                DapState::Stopped { .. } => "stopped",
                _ => "attached",
            },
        }
    }
}

/// The open debug set (`EditorTab::debug_set`).
pub(crate) struct DebugSetState {
    pub(crate) name: String,
    pub(crate) apps: Vec<AppDbg>,
    pub(crate) front: usize,
    /// The editor's own debugger (F5 outside a set), while the set is open.
    normal: DapSlot,
    /// The latest stop that did not switch (`<leader> d g` goes there).
    pub(crate) also_stopped: Option<usize>,
    /// When the last stop arrived (`STOP_COALESCE`).
    last_stop: Option<Instant>,
    /// Tests: the time instead of `Instant::now()`.
    pub(crate) clock: Option<Instant>,
}

/// An app's event, tagged with the session it came from.
type Tagged = (usize, u64, DapEvent);

impl EditorTab {
    /// Swap the editor's debugger fields with `slot`'s.
    fn swap_dap_slot(&mut self, slot: &mut DapSlot) {
        std::mem::swap(&mut self.dap, &mut slot.dap);
        std::mem::swap(&mut self.dap_session, &mut slot.session);
        std::mem::swap(&mut self.dap_state, &mut slot.state);
        std::mem::swap(&mut self.dap_exception_filters, &mut slot.filters);
        std::mem::swap(
            &mut self.dap_active_exception_filters,
            &mut slot.active_filters,
        );
        std::mem::swap(&mut self.dap_caps, &mut slot.caps);
        std::mem::swap(&mut self.dap_last_launch, &mut slot.last_launch);
    }

    /// The set's clock (an injected one in tests).
    pub(crate) fn debug_now(&self) -> Instant {
        self.debug_set
            .as_ref()
            .and_then(|s| s.clock)
            .unwrap_or_else(Instant::now)
    }

    /// The front app's workspace name while a set is open.
    pub(crate) fn debug_set_workspace(&self) -> Option<String> {
        let set = self.debug_set.as_ref()?;
        Some(workspace_name(&set.name, &set.apps[set.front].cfg.app))
    }

    /// `debug-set:<json>`: open the set (replacing one already open).
    pub(crate) fn debug_set_open(&mut self, open: DebugSetOpen) {
        let Some(kv) = self.kv.clone() else {
            self.set_status("debug set: store unavailable".into(), StatusKind::Error);
            return;
        };
        let remembered = load_set(&*kv, &open.name);
        let (apps, front) = match merge_open(remembered.as_ref(), &open) {
            Ok(x) => x,
            Err(e) => {
                self.set_status(format!("debug: {e}"), StatusKind::Error);
                return;
            }
        };
        if self.debug_set.is_some() {
            self.debug_set_close();
        }
        // The editor's own session, if one runs, ends: a set owns the panel.
        if self.dap_session.is_some() {
            self.dap_terminate();
        }
        let Some(base) = self.dap.clone() else {
            self.set_status(
                "debug set: no debugger in this build".into(),
                StatusKind::Error,
            );
            return;
        };
        // The project the editor was in keeps its workspace.
        self.checkpoint();
        let now = Instant::now();
        let mut set = DebugSetState {
            name: open.name.clone(),
            apps: apps
                .into_iter()
                .map(|cfg| AppDbg {
                    link: if cfg.enabled {
                        Link::Waiting { at: now }
                    } else {
                        Link::Off
                    },
                    cfg,
                    slot: DapSlot::with(Some(Arc::new(base.sibling()))),
                    events: None,
                    delay: REATTACH_EVERY,
                    epoch: 0,
                    stop_rx: None,
                })
                .collect(),
            front,
            normal: DapSlot::with(None),
            also_stopped: None,
            last_stop: None,
            clock: None,
        };
        self.swap_dap_slot(&mut set.normal);
        self.swap_dap_slot(&mut set.apps[front].slot);
        let count = set.apps.len();
        let enabled: Vec<usize> = (0..count).filter(|&i| set.apps[i].cfg.enabled).collect();
        // Every app's project is indexed, not only the front one's (which
        // `note_root_change` would see): each is a project being worked on.
        let roots: Vec<PathBuf> = set
            .apps
            .iter()
            .map(|a| PathBuf::from(&a.cfg.root))
            .collect();
        self.debug_set = Some(set);
        for root in &roots {
            self.queue_index_for(root);
        }
        self.debug_set_load_workspace();
        self.dap_panel_reset();
        for i in enabled {
            self.debug_set_attach(i);
        }
        self.debug_set_save();
        self.set_status(
            format!(
                "debug set {}: {count} app(s) - <leader> w 1..{count} switches, <leader> d d \
                 turns this one's debugger off / on",
                open.name
            ),
            StatusKind::Info,
        );
    }

    /// End the open set: every app's debugger disconnected (the apps keep
    /// running), the editor's own debugger back.
    pub(crate) fn debug_set_close(&mut self) {
        self.checkpoint();
        let Some(mut set) = self.debug_set.take() else {
            return;
        };
        let front = set.front;
        self.swap_dap_slot(&mut set.apps[front].slot);
        for app in set.apps.iter_mut() {
            if let Some(s) = app.slot.session.take() {
                s.terminate();
            }
            app.events = None;
        }
        self.swap_dap_slot(&mut set.normal);
        self.dap_panel_reset();
    }

    /// Persist the open set (apps, enabled flags, front).
    pub(crate) fn debug_set_save(&self) {
        let (Some(set), Some(kv)) = (self.debug_set.as_ref(), self.kv.as_ref()) else {
            return;
        };
        let row = DebugSetRow {
            v: 1,
            name: set.name.clone(),
            apps: set.apps.iter().map(|a| a.cfg.clone()).collect(),
            front: set.apps[set.front].cfg.app.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&row) {
            let _ = kv.put(DEBUG_SETS_TREE, set.name.as_bytes(), &bytes);
            let _ = kv.flush();
        }
    }

    /// The front app's workspace in place of whatever was shown: its
    /// saved row, else a new one with the explorer at the app's root.
    fn debug_set_load_workspace(&mut self) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        let app = &set.apps[set.front].cfg;
        let ws = workspace_name(&set.name, &app.app);
        let root = PathBuf::from(&app.root);
        let status = self.status.take();
        self.reset_for_workspace_switch();
        if self.workspace_exists(&ws) {
            self.workspace_load(&ws);
        } else {
            self.explorer = Some(Explorer::new(root.clone()));
            self.current_workspace = Some(ws);
        }
        self.current_project_root = Some(root);
        self.status = status;
        self.refresh_breakpoint_markers();
    }

    /// The panel's per-session state cleared and the console rebuilt from
    /// the (new) front debugger's trace.
    pub(crate) fn dap_panel_reset(&mut self) {
        self.dap_stack_rx = None;
        self.dap_scopes_rx = None;
        self.dap_variables_rx = None;
        self.dap_vars_clear();
        self.dap_scope_name = None;
        self.dap_stack.clear();
        self.dap_stack_cursor = 0;
        self.dap_scopes.clear();
        self.dap_scope_cursor = 0;
        self.dap_threads.clear();
        self.dap_thread_cursor = 0;
        self.dap_threads_rx = None;
        for w in self.dap_watches.iter_mut() {
            w.value = None;
            w.ty = None;
            w.error = None;
        }
        self.dap_watches_rx.clear();
        self.dap_hover = None;
        self.dap_repl_rx.clear();
        self.dap_oneshot = None;
        self.dap_stop_note = None;
        self.dap_restart_pending = false;
        self.dap_session_gen += 1;
        self.dap_output = dap_log_pane(JsonDoc::empty("log"));
        self.dap_console = dap_log_pane(JsonDoc::empty("log"));
        self.dap_console_rows.clear();
        self.dap_trace_seen = 0;
        self.dap_output_follow = true;
        self.dap_console_follow = true;
        for buf in self.buffers.iter_mut() {
            buf.set_dap_exec_line(None);
        }
        self.refresh_dap_state_labels();
    }

    /// Attach app `i` now (its manager connects on the runtime).
    pub(crate) fn debug_set_attach(&mut self, i: usize) {
        let env = self.ctx.child_env();
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let Some(app) = set.apps.get_mut(i) else {
            return;
        };
        let front = i == set.front;
        let launch = attach_config(&set.name, &app.cfg, env);
        let dap = if front {
            self.dap.clone()
        } else {
            app.slot.dap.clone()
        };
        let Some(dap) = dap else { return };
        app.stop_rx = None;
        app.epoch += 1;
        match dap.start(launch.clone()) {
            Ok((session, events)) => {
                app.events = Some(events);
                app.link = Link::Attaching;
                if front {
                    self.dap_session = Some(session);
                    self.dap_state = DapState::Initializing;
                    self.dap_caps = dap_vars::DapCaps::default();
                    self.dap_last_launch = Some(launch);
                    self.dap_session_gen += 1;
                } else {
                    app.slot.session = Some(session);
                    app.slot.state = DapState::Initializing;
                    app.slot.caps = dap_vars::DapCaps::default();
                    app.slot.last_launch = Some(launch);
                }
            }
            Err(e) => {
                app.events = None;
                app.link = Link::Failed(e.clone());
                if front {
                    let msg = format!("debug set: {}: {e}", app.cfg.app);
                    self.set_status(msg, StatusKind::Error);
                }
            }
        }
    }

    /// Drain every app's events, the background stops' locations and the
    /// attach retries that are due (from `poll`). True when anything moved.
    pub(crate) fn poll_debug_set(&mut self) -> bool {
        let Some(set) = self.debug_set.as_mut() else {
            return false;
        };
        let mut batch: Vec<Tagged> = Vec::new();
        let mut located: Vec<(usize, Option<PathBuf>, Option<u32>)> = Vec::new();
        for (i, app) in set.apps.iter_mut().enumerate() {
            if let Some(rx) = app.events.as_ref() {
                loop {
                    match rx.try_recv() {
                        Ok(ev) => batch.push((i, app.epoch, ev)),
                        Err(std_mpsc::TryRecvError::Empty) => break,
                        Err(std_mpsc::TryRecvError::Disconnected) => {
                            batch.push((i, app.epoch, DapEvent::Disconnected));
                            app.events = None;
                            break;
                        }
                    }
                }
            }
            if let Some(rx) = app.stop_rx.as_ref() {
                match rx.try_recv() {
                    Ok(Ok(frames)) => {
                        let top = frames.first();
                        located.push((
                            i,
                            top.and_then(|f| f.file.clone()),
                            top.and_then(|f| f.line),
                        ));
                        app.stop_rx = None;
                    }
                    Ok(Err(_)) | Err(std_mpsc::TryRecvError::Disconnected) => {
                        located.push((i, None, None));
                        app.stop_rx = None;
                    }
                    Err(std_mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        let mut changed = !batch.is_empty() || !located.is_empty();
        let mut front_moved = false;
        for (i, epoch, ev) in batch {
            let Some(set) = self.debug_set.as_ref() else {
                break;
            };
            if set.apps.get(i).is_none_or(|a| a.epoch != epoch) {
                continue;
            }
            front_moved |= i == set.front;
            self.debug_set_event(i, ev);
        }
        for (i, file, line) in located {
            if let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i))
                && let DapState::Stopped {
                    file: f, line: l, ..
                } = &mut app.slot.state
            {
                *f = file;
                *l = line;
                self.debug_set_bg_stopped(i);
            }
        }
        if front_moved {
            self.refresh_dap_state_labels();
        }
        let now = self.debug_now();
        let due: Vec<usize> = self
            .debug_set
            .as_ref()
            .map(|s| {
                s.apps
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| {
                        a.cfg.enabled && matches!(a.link, Link::Waiting { at } if now >= at)
                    })
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default();
        for i in due {
            self.debug_set_attach(i);
            changed = true;
        }
        changed
    }

    /// One event of app `i`'s session.
    fn debug_set_event(&mut self, i: usize, ev: DapEvent) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        let front = i == set.front;
        match ev {
            DapEvent::Terminated | DapEvent::Exited(_) | DapEvent::Disconnected => {
                self.debug_set_ended(i)
            }
            DapEvent::ConnectFailed(_) => self.debug_set_ended(i),
            DapEvent::AdapterMissing { adapter, .. } => self.debug_set_fail(
                i,
                format!("{adapter} is not installed (F5 in a project installs it)"),
            ),
            // The program refused the attach (debugpy: another client is
            // attached already) - retrying would not help.
            DapEvent::StartFailed(why) => self.debug_set_fail(i, why),
            DapEvent::Initialized => {
                let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) else {
                    return;
                };
                app.link = Link::Attached;
                app.delay = REATTACH_EVERY;
                let note = format!("attached: {} (127.0.0.1:{})", app.cfg.app, app.cfg.port);
                let bg_trace = app.slot.dap.as_ref().map(|d| d.trace());
                let trace = if front { self.dap_trace() } else { bg_trace };
                if let Some(t) = trace {
                    t.log_note(&note);
                }
                if front {
                    self.apply_dap_event(DapEvent::Initialized);
                } else {
                    self.debug_set_bg_initialized(i);
                }
            }
            DapEvent::Stopped {
                reason,
                thread_id,
                file,
                line,
                description,
                text,
            } => {
                let now = self.debug_now();
                if front {
                    if let Some(set) = self.debug_set.as_mut() {
                        set.last_stop = Some(now);
                    }
                    self.apply_dap_event(DapEvent::Stopped {
                        reason,
                        thread_id,
                        file,
                        line,
                        description,
                        text,
                    });
                    return;
                }
                let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) else {
                    return;
                };
                let located = file.is_some() && line.is_some();
                app.slot.state = DapState::Stopped {
                    reason,
                    thread_id,
                    file,
                    line,
                    exception: None,
                };
                if located {
                    self.debug_set_bg_stopped(i);
                } else if let Some(s) = app.slot.session.as_ref() {
                    app.stop_rx = Some(s.stack_trace(thread_id));
                }
            }
            DapEvent::Continued if !front => {
                if let Some(set) = self.debug_set.as_mut() {
                    set.apps[i].slot.state = DapState::Running;
                    if set.also_stopped == Some(i) {
                        set.also_stopped = None;
                    }
                }
            }
            DapEvent::ExceptionFilters(filters) if !front => {
                if let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) {
                    app.slot.active_filters = filters
                        .iter()
                        .filter(|f| f.default)
                        .map(|f| f.id.clone())
                        .collect();
                    app.slot.filters = filters;
                    if let Some(s) = app.slot.session.as_ref() {
                        s.set_exception_breakpoints(
                            app.slot.active_filters.iter().cloned().collect(),
                        );
                    }
                }
            }
            DapEvent::Capabilities { set_variable } if !front => {
                if let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) {
                    app.slot.caps.set_variable = set_variable;
                }
            }
            // The front app's everything else is the editor's single
            // session code; a background app's output is in its trace.
            ev if front => self.apply_dap_event(ev),
            _ => {}
        }
    }

    /// App `i` cannot attach for `why`: its session closed (disconnect,
    /// the program runs on), `failed` - no retry; `<leader> d d` twice
    /// tries again.
    fn debug_set_fail(&mut self, i: usize, why: String) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        let session = if i == set.front {
            self.dap_session.clone()
        } else {
            set.apps[i].slot.session.clone()
        };
        if let Some(s) = session {
            s.terminate();
        }
        self.debug_set_ended(i);
        if let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) {
            app.link = Link::Failed(why.clone());
            let msg = format!(
                "debug set: {}: {why} - <leader> d d twice tries again",
                app.cfg.app
            );
            self.set_status(msg, StatusKind::Error);
        }
    }

    /// A background app's adapter is ready: its breakpoints (the files it
    /// owns - shared with an app of the same root), then
    /// `configurationDone`.
    fn debug_set_bg_initialized(&mut self, i: usize) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        let Some(session) = set.apps[i].slot.session.clone() else {
            return;
        };
        let roots: Vec<&str> = set.apps.iter().map(|a| a.cfg.root.as_str()).collect();
        let paths: Vec<PathBuf> = self
            .breakpoints
            .keys()
            .filter(|p| owners_of(roots.iter().copied(), p).contains(&i))
            .cloned()
            .collect();
        for p in paths {
            let specs = self.breakpoint_specs(&p);
            let _ = session.set_breakpoints(p, specs);
        }
        session.configuration_done();
        if let Some(set) = self.debug_set.as_mut() {
            set.apps[i].slot.state = DapState::Running;
        }
    }

    /// App `i`'s session ended (the app restarted, or never answered): the
    /// session dropped, then `waiting` (enabled) or `off`.
    fn debug_set_ended(&mut self, i: usize) {
        let now = self.debug_now();
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let front = i == set.front;
        let app = &mut set.apps[i];
        let was_attached = match app.link {
            Link::Attached => true,
            Link::Attaching => false,
            _ => return,
        };
        app.epoch += 1;
        app.events = None;
        app.stop_rx = None;
        if set.also_stopped == Some(i) {
            set.also_stopped = None;
        }
        let name = app.cfg.app.clone();
        if app.cfg.enabled {
            if was_attached {
                app.delay = REATTACH_EVERY;
            }
            app.link = Link::Waiting {
                at: now + app.delay,
            };
            app.delay = (app.delay * 2).min(REATTACH_MAX);
        } else {
            app.link = Link::Off;
        }
        if front {
            if was_attached {
                // The panel clears and the console says `terminated`, once.
                self.apply_dap_event(DapEvent::Terminated);
                self.set_status(
                    format!("debug set: {name} disconnected - attaching again when it listens"),
                    StatusKind::Info,
                );
            } else {
                self.dap_session = None;
                self.dap_state = DapState::Idle;
            }
        } else {
            app.slot.session = None;
            app.slot.state = DapState::Idle;
        }
    }

    /// A background app stopped at its (known) location: switch to it,
    /// unless the front is stopped or a stop came within `STOP_COALESCE`
    /// - then the status line names it for `<leader> d g`.
    fn debug_set_bg_stopped(&mut self, i: usize) {
        let now = self.debug_now();
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let coalesce = set
            .last_stop
            .is_some_and(|t| now.saturating_duration_since(t) < STOP_COALESCE);
        set.last_stop = Some(now);
        let front_stopped = matches!(self.dap_state, DapState::Stopped { .. });
        if !(front_stopped || coalesce) && self.debug_set_switch(i) {
            if self.pending_action.is_none() {
                self.pending_action = Some(TabAction::ActivateTab("Editor".into()));
            }
            return;
        }
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        set.also_stopped = Some(i);
        let app = &set.apps[i];
        let at = match &app.slot.state {
            DapState::Stopped { file, line, .. } => {
                let file = file.as_deref().map_or_else(
                    || "?".to_string(),
                    |f| {
                        f.strip_prefix(&app.cfg.root)
                            .unwrap_or(f)
                            .display()
                            .to_string()
                    },
                );
                match line {
                    Some(l) => format!("{file}:{l}"),
                    None => file,
                }
            }
            _ => "?".into(),
        };
        let msg = format!(
            "also stopped: {} at {at} - <leader> d g goes there",
            app.cfg.app
        );
        self.set_status(msg, StatusKind::Info);
    }

    /// Bring app `i` to the front: the workspace left saved, the
    /// debuggers swapped, `i`'s workspace loaded and its stop (if any)
    /// shown. False when it cannot switch (no such app, a dirty scratch).
    pub(crate) fn debug_set_switch(&mut self, i: usize) -> bool {
        let Some(set) = self.debug_set.as_ref() else {
            return false;
        };
        if i >= set.apps.len() {
            let msg = format!("debug set {} has {} app(s)", set.name, set.apps.len());
            self.set_status(msg, StatusKind::Error);
            return false;
        }
        if i == set.front {
            return true;
        }
        let scratch = self
            .buffers
            .iter()
            .filter(|b| b.dirty && b.is_scratch())
            .count();
        if scratch > 0 {
            self.set_status(
                format!("{scratch} unsaved scratch buffer(s) would be lost - `:w <path>` or `:bd!` them first"),
                StatusKind::Error,
            );
            return false;
        }
        if let Some(ws) = self.debug_set_workspace() {
            self.workspace_save_silent(&ws);
        }
        let Some(mut set) = self.debug_set.take() else {
            return false;
        };
        let old = set.front;
        self.swap_dap_slot(&mut set.apps[old].slot);
        set.front = i;
        self.swap_dap_slot(&mut set.apps[i].slot);
        // Its stop's location comes with the replay's stack now.
        set.apps[i].stop_rx = None;
        if set.also_stopped == Some(i) {
            set.also_stopped = None;
        }
        let msg = format!("debug set {}: {}", set.name, set.apps[i].cfg.app);
        self.debug_set = Some(set);
        self.set_status(msg, StatusKind::Info);
        self.debug_set_load_workspace();
        self.dap_panel_reset();
        self.debug_set_replay_stop();
        self.debug_set_save();
        true
    }

    /// The new front app is stopped: the panel open on its stack, the
    /// stopped line shown.
    fn debug_set_replay_stop(&mut self) {
        let DapState::Stopped {
            thread_id,
            file,
            line,
            ..
        } = &self.dap_state
        else {
            return;
        };
        let (tid, file, line) = (*thread_id, file.clone(), *line);
        self.dap_panel_open = true;
        if let Some(s) = &self.dap_session {
            self.dap_stack_rx = Some(s.stack_trace(tid));
            self.dap_threads_rx = Some(s.threads());
        }
        if let (Some(file), Some(line)) = (file, line) {
            self.seek_to_stopped(&file, line);
        }
        self.refresh_dap_state_labels();
    }

    /// `<leader> d g`: the app named by the last `also stopped`.
    pub(crate) fn debug_set_go_stopped(&mut self) {
        let Some(set) = self.debug_set.as_mut() else {
            self.set_status(NO_SET.into(), StatusKind::Info);
            return;
        };
        match set.also_stopped.take() {
            Some(i) => {
                self.debug_set_switch(i);
            }
            None => self.set_status(
                "debug set: no other app is stopped".into(),
                StatusKind::Info,
            ),
        }
    }

    /// `<leader> d d`: the front app's debugger off (disconnected, the app
    /// keeps running, breakpoints kept) or back on (attached again).
    pub(crate) fn debug_set_toggle_front(&mut self) {
        let Some(set) = self.debug_set.as_mut() else {
            self.set_status(NO_SET.into(), StatusKind::Info);
            return;
        };
        let i = set.front;
        let app = &mut set.apps[i];
        let name = app.cfg.app.clone();
        if app.cfg.enabled {
            app.cfg.enabled = false;
            app.link = Link::Off;
            app.events = None;
            app.epoch += 1;
            app.stop_rx = None;
            if set.also_stopped == Some(i) {
                set.also_stopped = None;
            }
            if let Some(s) = self.dap_session.take() {
                s.terminate();
            }
            self.dap_state = DapState::Idle;
            self.dap_panel_clear_session();
            if let Some(t) = self.dap_trace() {
                t.log_note(&format!("debugger off: {name} (the app keeps running)"));
            }
            self.set_status(
                format!("debug set: {name} off - breakpoints kept; <leader> d d attaches again"),
                StatusKind::Info,
            );
        } else {
            app.cfg.enabled = true;
            app.delay = REATTACH_EVERY;
            let port = app.cfg.port;
            self.debug_set_attach(i);
            self.set_status(
                format!("debug set: {name} attaching to 127.0.0.1:{port}"),
                StatusKind::Info,
            );
        }
        self.debug_set_save();
    }

    /// `<leader> d r` / `S-F5` in a set: the front app's session ended
    /// now and attached again (`restart`), or turned off (`stop`).
    pub(crate) fn debug_set_restart_front(&mut self) {
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let i = set.front;
        let app = &mut set.apps[i];
        app.events = None;
        app.epoch += 1;
        app.cfg.enabled = true;
        app.delay = REATTACH_EVERY;
        let name = app.cfg.app.clone();
        if let Some(s) = self.dap_session.take() {
            s.terminate();
        }
        self.dap_state = DapState::Idle;
        self.dap_panel_clear_session();
        if let Some(t) = self.dap_trace() {
            t.log_note("--- restart ---");
        }
        self.debug_set_attach(i);
        self.set_status(
            format!("debug set: {name} attaching again"),
            StatusKind::Info,
        );
    }

    /// The session's views cleared (stack, variables, threads, the exec
    /// line); the console kept.
    fn dap_panel_clear_session(&mut self) {
        self.dap_stack_rx = None;
        self.dap_scopes_rx = None;
        self.dap_variables_rx = None;
        self.dap_vars_clear();
        self.dap_scope_name = None;
        self.dap_stack.clear();
        self.dap_stack_cursor = 0;
        self.dap_scopes.clear();
        self.dap_scope_cursor = 0;
        self.dap_threads.clear();
        self.dap_thread_cursor = 0;
        self.dap_threads_rx = None;
        self.dap_session_gen += 1;
        for buf in self.buffers.iter_mut() {
            buf.set_dap_exec_line(None);
        }
        self.refresh_dap_state_labels();
    }

    /// Where a breakpoint of `path` goes while a set is open: `Ok` the
    /// sessions of every owning app attached now (`owners_of`: two apps
    /// with one root both own its files), each with whether it is the
    /// front app's - an owner not attached gets them on attach; `Err` no
    /// app's root holds it (the set's name).
    pub(crate) fn debug_set_route(
        &self,
        path: &Path,
    ) -> Option<Result<Vec<(DapSession, bool)>, String>> {
        let set = self.debug_set.as_ref()?;
        let owners = owners_of(set.apps.iter().map(|a| a.cfg.root.as_str()), path);
        if owners.is_empty() {
            return Some(Err(set.name.clone()));
        }
        Some(Ok(owners
            .into_iter()
            .filter_map(|i| {
                let front = i == set.front;
                let session = if front {
                    self.dap_session.clone()
                } else {
                    set.apps[i].slot.session.clone()
                };
                session.map(|s| (s, front))
            })
            .collect()))
    }

    /// The files whose breakpoints the front session gets on
    /// `Initialized`: all of them, or in a set those the front app owns
    /// (with any app of the same root).
    pub(crate) fn front_breakpoint_paths(&self) -> Vec<PathBuf> {
        let Some(set) = self.debug_set.as_ref() else {
            return self.breakpoints.keys().cloned().collect();
        };
        let roots: Vec<&str> = set.apps.iter().map(|a| a.cfg.root.as_str()).collect();
        self.breakpoints
            .keys()
            .filter(|p| owners_of(roots.iter().copied(), p).contains(&set.front))
            .cloned()
            .collect()
    }

    /// `<leader> w N`: in a set, its Nth app; else the Nth saved
    /// workspace by name (the `<leader> w n / p` order, a set app's row
    /// `<set>/<app>` left out).
    pub(crate) fn workspace_nth(&mut self, n: usize) {
        if self.debug_set.is_some() {
            self.debug_set_switch(n);
            return;
        }
        let Some(names) = self.listed_workspace_names() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        let Some(target) = names.get(n).cloned() else {
            self.set_status(
                format!("no workspace {} ({} saved)", n + 1, names.len()),
                StatusKind::Info,
            );
            return;
        };
        self.workspace_switch_to(&target);
    }

    /// The header row's spans: `1 api [attached]  2 web [stopped]`, the
    /// front app highlighted.
    pub(crate) fn debug_set_header(&self) -> Option<Vec<Span<'static>>> {
        let set = self.debug_set.as_ref()?;
        let mut spans = Vec::new();
        for (i, app) in set.apps.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw("  "));
            }
            let state = if i == set.front {
                &self.dap_state
            } else {
                &app.slot.state
            };
            let word = app.word(state);
            let label = format!("{} {} [{word}]", i + 1, app.cfg.app);
            let style = if i == set.front {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(match word {
                    "stopped" => Color::LightYellow,
                    "attached" => Color::LightGreen,
                    "failed" => Color::LightRed,
                    "off" => Color::DarkGray,
                    _ => Color::Gray,
                })
            };
            spans.push(Span::styled(label, style));
        }
        Some(spans)
    }

    /// Glyph-guard hook: a set of three apps (the front attached, one
    /// stopped, one off) with nothing connected; `false` drops it.
    pub fn show_sample_debug_set(&mut self, on: bool) {
        if !on {
            self.debug_set = None;
            return;
        }
        let Some(base) = self.dap.clone() else { return };
        let cwd = self.ctx.cwd_buf().display().to_string();
        let app = |name: &str, enabled: bool| AppDbg {
            cfg: DebugApp {
                app: name.into(),
                root: format!("{cwd}/{name}"),
                port: 5678,
                adapter: AppAdapter::Debugpy,
                enabled,
            },
            slot: DapSlot::with(Some(Arc::new(base.sibling()))),
            events: None,
            link: Link::Attached,
            delay: REATTACH_EVERY,
            epoch: 0,
            stop_rx: None,
        };
        let mut web = app("web", true);
        web.slot.state = DapState::Stopped {
            reason: StoppedReason::Breakpoint,
            thread_id: 1,
            file: None,
            line: Some(3),
            exception: None,
        };
        let mut set = DebugSetState {
            name: "demo".into(),
            apps: vec![app("api", true), web, app("worker", false)],
            front: 0,
            normal: DapSlot::with(None),
            also_stopped: None,
            last_stop: None,
            clock: None,
        };
        set.apps[2].link = Link::Off;
        self.debug_set = Some(set);
    }
}

/// The status line for a set key with no set open.
const NO_SET: &str = "no debug set open - kludge debug --set <name> opens one";

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(app: &str, root: &str, port: u16) -> DebugAppArg {
        DebugAppArg {
            app: app.into(),
            root: root.into(),
            port,
            adapter: AppAdapter::Debugpy,
        }
    }

    fn row() -> DebugSetRow {
        DebugSetRow {
            v: 1,
            name: "demo".into(),
            apps: vec![
                DebugApp {
                    app: "api".into(),
                    root: "/r/api".into(),
                    port: 1,
                    adapter: AppAdapter::Debugpy,
                    enabled: false,
                },
                DebugApp {
                    app: "web".into(),
                    root: "/r/web".into(),
                    port: 2,
                    adapter: AppAdapter::Node,
                    enabled: true,
                },
            ],
            front: "web".into(),
        }
    }

    /// No `--app`: the remembered apps and front; an unknown set errs.
    #[test]
    fn no_apps_is_the_remembered_set() {
        let open = DebugSetOpen {
            name: "demo".into(),
            apps: vec![],
        };
        let (apps, front) = merge_open(Some(&row()), &open).unwrap();
        assert_eq!(apps, row().apps);
        assert_eq!(front, 1);
        assert_eq!(merge_open(None, &open).unwrap_err(), "no debug set `demo`");
    }

    /// `--app` values override by name (enabled kept), add new apps (on)
    /// and drop the remembered ones not given; the front falls back to
    /// the first app when the remembered one was dropped.
    #[test]
    fn apps_given_override_add_and_drop() {
        let open = DebugSetOpen {
            name: "demo".into(),
            apps: vec![arg("api", "/new/api", 9), arg("worker", "/r/worker", 3)],
        };
        let (apps, front) = merge_open(Some(&row()), &open).unwrap();
        let names: Vec<_> = apps
            .iter()
            .map(|a| (a.app.as_str(), a.port, a.enabled))
            .collect();
        assert_eq!(names, [("api", 9, false), ("worker", 3, true)]);
        assert_eq!(apps[0].root, "/new/api");
        assert_eq!(front, 0);
        let (_, front) = merge_open(None, &open).unwrap();
        assert_eq!(front, 0);
    }

    /// The longest root wins when roots nest; a file under none is no one's.
    #[test]
    fn the_longest_root_owns_a_file() {
        let roots = ["/r/api", "/r/api/plugins", "/r/web"];
        let own = |p: &str| owners_of(roots.iter().copied(), Path::new(p));
        assert_eq!(own("/r/api/app.py"), [0]);
        assert_eq!(own("/r/api/plugins/x.py"), [1]);
        assert_eq!(own("/r/web/src/i.js"), [2]);
        assert!(own("/r/apix/a.py").is_empty());
        assert!(own("/elsewhere.py").is_empty());
    }

    /// Apps sharing a root all own its files (in set order); a longer
    /// root still wins alone over a tie at a shorter one, and a tie at
    /// the longer root is all of it. A trailing `/` is the same root.
    #[test]
    fn tied_roots_all_own_a_file() {
        let roots = ["/r/api", "/r/web", "/r/api/", "/r/api/plugins"];
        let own = |p: &str| owners_of(roots.iter().copied(), Path::new(p));
        assert_eq!(own("/r/api/server.py"), [0, 2]);
        assert_eq!(own("/r/api/plugins/x.py"), [3]);
        assert_eq!(own("/r/web/i.js"), [1]);
        let nested = ["/r/api", "/r/api/plugins", "/r/api/plugins"];
        let own = |p: &str| owners_of(nested.iter().copied(), Path::new(p));
        assert_eq!(own("/r/api/plugins/x.py"), [1, 2]);
        assert_eq!(own("/r/api/a.py"), [0]);
    }

    /// The app's config: named `<set>/<app>`, an attach, its root the cwd.
    #[test]
    fn attach_configs_per_adapter() {
        let mut app = row().apps[0].clone();
        let c = attach_config("demo", &app, vec![("K".into(), "v".into())]);
        assert_eq!(
            (c.name.as_str(), c.adapter.as_str()),
            ("demo/api", "debugpy")
        );
        assert_eq!(c.request, LaunchRequest::Attach);
        assert_eq!(c.cwd.as_deref(), Some("/r/api"));
        assert_eq!(c.extra_env, [("K".to_string(), "v".to_string())]);
        app.adapter = AppAdapter::Node;
        assert_eq!(attach_config("demo", &app, Vec::new()).adapter, "js-debug");
    }

    /// The row's JSON shape: `{v, name, apps: [{app, root, port, adapter,
    /// enabled}], front}`; `enabled` defaults on.
    #[test]
    fn the_row_round_trips() {
        let json = serde_json::to_value(row()).unwrap();
        assert_eq!(json["v"], 1);
        assert_eq!(json["apps"][1]["adapter"], "node");
        assert_eq!(json["front"], "web");
        let back: DebugSetRow = serde_json::from_value(json).unwrap();
        assert_eq!(back, row());
        let old: DebugApp =
            serde_json::from_str(r#"{"app":"a","root":"/r","port":1,"adapter":"debugpy"}"#)
                .unwrap();
        assert!(old.enabled);
    }
}
