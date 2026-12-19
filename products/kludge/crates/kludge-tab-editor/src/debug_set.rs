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
    /// The file the app starts in (8.15, `--entry`): opened when the
    /// app's workspace shows nothing. Absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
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

/// One `--app <app>=<root>:<port>:<adapter>` (and its `--entry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugAppArg {
    pub app: String,
    pub root: String,
    pub port: u16,
    pub adapter: AppAdapter,
    /// `--entry <app>=<file>` (8.15): the file the app starts in,
    /// absolute; `None` when the launcher knows none. Left out of the JSON
    /// when `None`, so the target reads as an 8.14 one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// 8.21: Issei's `debug_ready` `native` - the app imports a native
    /// (pyo3 / maturin) extension. Not remembered with the set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeArg>,
}

/// Issei 7.4's `debug_ready` `native` object, as a set keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeArg {
    /// The Python interpreter's pid (not uv's wrapper); `None`: debugpy's
    /// `process` event says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_pid: Option<u32>,
    /// The crates' folders (absolute): a `.rs` breakpoint under one goes
    /// to this app's native debugger.
    #[serde(default)]
    pub crates: Vec<String>,
    /// The built extension files (`.so` / `.dylib` / `.pyd`).
    #[serde(default)]
    pub modules: Vec<String>,
    /// `yes` / `no` / `unknown`: built with debug symbols.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbols: Option<String>,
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
            .map(|a| {
                let before = remembered.and_then(|r| r.apps.iter().find(|x| x.app == a.app));
                DebugApp {
                    app: a.app.clone(),
                    root: a.root.clone(),
                    port: a.port,
                    adapter: a.adapter,
                    enabled: before.is_none_or(|x| x.enabled),
                    // None given: the one remembered for the same root.
                    entry: a.entry.clone().or_else(|| {
                        before
                            .filter(|x| x.root == a.root)
                            .and_then(|x| x.entry.clone())
                    }),
                }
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
    pub(crate) fn with(dap: Option<Arc<DapManager>>) -> Self {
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
    /// The launcher said the app ended (8.15, `kludge debug --set <s>
    /// --ended <app> --reason ...`), with its reason when it gave one:
    /// never retried; `<leader> d d` twice or `<leader> d r` attaches
    /// again (a new launch of the app).
    Ended(Option<String>),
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
    /// 8.21: the native (lldb-dap) debugger beside debugpy
    /// (`debug_native.rs`); `None` until one is asked for.
    pub(crate) native: Option<Box<crate::debug_native::NativeDbg>>,
    /// Issei's `native` for it (auto-attach, crates, modules, symbols).
    pub(crate) native_arg: Option<NativeArg>,
    /// The Python pid debugpy's `process` event gave.
    pub(crate) py_pid: Option<u32>,
    /// `<leader> d m` turned the native side off: no auto-attach again.
    pub(crate) native_declined: bool,
    /// The last native line said (said once).
    pub(crate) native_said: Option<String>,
}

impl AppDbg {
    /// A new app's debugger state: `slot` its manager, nothing attached.
    pub(crate) fn fresh(cfg: DebugApp, link: Link, slot: DapSlot) -> Self {
        Self {
            cfg,
            slot,
            events: None,
            link,
            delay: REATTACH_EVERY,
            epoch: 0,
            stop_rx: None,
            native: None,
            native_arg: None,
            py_pid: None,
            native_declined: false,
            native_said: None,
        }
    }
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
            Link::Ended(_) => "ended",
            Link::Waiting { .. } | Link::Attaching => "waiting",
            Link::Attached => match state {
                DapState::Stopped { .. } => "stopped",
                _ => "attached",
            },
        }
    }

    /// The header's label: `1 api [attached]`, `1 api [ended: address
    /// already in use]` (the reason cut to [`HEADER_REASON`] columns).
    /// [`Self::label`] with the native side's tag after the word (8.21):
    /// `1 api [attached + native]`, `1 api [stopped: rust]`.
    pub(crate) fn label_with(&self, n: usize, state: &DapState, tag: &str) -> String {
        let word = match tag {
            ": rust" => "stopped",
            _ => self.word(state),
        };
        match &self.link {
            Link::Ended(Some(r)) if self.cfg.enabled => {
                format!("{n} {} [{word}: {}]", self.cfg.app, clip(r, HEADER_REASON))
            }
            _ => format!("{n} {} [{word}{tag}]", self.cfg.app),
        }
    }

    /// Where it is, in words, while its debugger is not attached (the
    /// empty state, the debug panel's title and placeholders): `None`
    /// once attached.
    pub(crate) fn note(&self) -> Option<String> {
        let app = &self.cfg.app;
        if !self.cfg.enabled {
            return Some(format!("{app}: debugger off - <leader> d d attaches"));
        }
        match &self.link {
            Link::Attached => None,
            Link::Off => Some(format!("{app}: debugger off - <leader> d d attaches")),
            Link::Waiting { .. } | Link::Attaching => Some(format!(
                "waiting for {app} to listen on 127.0.0.1:{}",
                self.cfg.port
            )),
            Link::Failed(why) => Some(format!("{app}: {why}")),
            Link::Ended(Some(r)) => Some(format!("{app} ended: {r}")),
            Link::Ended(None) => Some(format!("{app} ended")),
        }
    }
}

/// How much of an ended app's reason its header label shows.
const HEADER_REASON: usize = 32;

/// The longest reason kept (`--reason`): the rest is cut with `...`.
pub const REASON_MAX: usize = 300;

/// `s` cut to `n` characters, `...` marking the cut.
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// A launcher's reason as the editor shows it: one line (line breaks and
/// other control characters become spaces, runs of spaces one), ASCII
/// (the arrows and dashes a launcher writes as `->` / `-` / `...`, any
/// other character `?`: the header is drawn on every row's terminal),
/// at most [`REASON_MAX`] characters. `None` when nothing is left.
pub fn clean_reason(raw: &str) -> Option<String> {
    let mut out = String::new();
    for c in raw.chars() {
        // By code point, so this file holds no glyph outside ASCII.
        let piece: &str = match c as u32 {
            _ if c.is_ascii_control() || c.is_whitespace() => " ",
            0x2192 => "->",
            0x2190 => "<-",
            0x2026 => "...",
            0x2013 | 0x2014 | 0x2212 => "-",
            0x2018 | 0x2019 => "'",
            0x201c | 0x201d => "\"",
            _ if c.is_ascii() => {
                out.push(c);
                continue;
            }
            _ => "?",
        };
        if piece == " " && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        out.push_str(piece);
    }
    let out = out.trim_end().to_string();
    (!out.is_empty()).then(|| clip(&out, REASON_MAX))
}

/// "The app ended" as the launcher hands it to a running set (8.15,
/// `kludge debug --set <s> --ended <app> [--reason ...]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedNote {
    pub app: String,
    pub reason: Option<String>,
}

/// Which debug set each live session of this server has open, and the
/// launcher's notes waiting for each (8.15): one per server (kludge-core's
/// `Services`), shared by every session's editor. The editor publishes
/// its set from `Tab::poll` and takes its notes there; the server drops a
/// session's rows when it ends. No I/O under its lock.
#[derive(Debug, Default)]
pub struct DebugSetBoard {
    inner: std::sync::Mutex<Board>,
    /// Launches a `kludge debug --project` session left running
    /// (`<leader> d l`), by [`crate::debug_launch::DebugProjectOpen::key`]:
    /// a later open of the same project takes its launch back. Dropped
    /// with the server (Issei then stops the apps).
    kept: KeptLaunches,
    /// Every `issei launch` this server started (8.19.1), from the moment
    /// it starts: `kludge debug --project <slug> --stop` and the server's
    /// end find them here, shown, kept or never attached. Ended ones are
    /// dropped as the list is read.
    running: std::sync::Mutex<Vec<RunningLaunch>>,
    /// Where the launches' events files go instead of the run dir (a
    /// test server's scratch dir); `None`: `<run dir>/debug`.
    events_base: std::sync::Mutex<Option<std::path::PathBuf>>,
}

/// One launch on [`DebugSetBoard`]'s list: what it launched and its
/// handle.
#[derive(Debug, Clone)]
struct RunningLaunch {
    /// `profile` or `project`.
    kind: &'static str,
    name: String,
    env: Option<String>,
    handle: crate::debug_launch::LaunchHandle,
}

/// What `kludge debug --project <slug> [--env e] --stop` names: the kind
/// keeps a project and a profile of the same name apart; no env matches
/// every env of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchTarget {
    /// A profile (`--profile`), else a project (`--project`).
    pub profile: bool,
    pub name: String,
    pub env: Option<String>,
}

impl LaunchTarget {
    fn kind(&self) -> &'static str {
        if self.profile { "profile" } else { "project" }
    }

    /// `project acme` / `profile web (env dit)`: how the CLI and the log
    /// name it.
    pub fn label(&self) -> String {
        match &self.env {
            Some(e) => format!("{} {} (env {e})", self.kind(), self.name),
            None => format!("{} {}", self.kind(), self.name),
        }
    }

    fn matches(&self, r: &RunningLaunch) -> bool {
        r.kind == self.kind() && r.name == self.name && (self.env.is_none() || self.env == r.env)
    }
}

/// The board's detached launches (`IsseiLaunch` has no `Debug`).
#[derive(Default)]
struct KeptLaunches(
    std::sync::Mutex<std::collections::HashMap<String, crate::debug_launch::IsseiLaunch>>,
);

impl std::fmt::Debug for KeptLaunches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.0.lock().map(|m| m.len()).unwrap_or_default();
        write!(f, "KeptLaunches({n})")
    }
}

/// A launcher's word for a running set, waiting on the board for its
/// session's editor (taken in `Tab::poll`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetNote {
    /// `--ended <app>` (8.15).
    Ended(EndedNote),
    /// `--relaunch --app ...` (8.15): these apps' new specs, attached now.
    Relaunch(Vec<DebugAppArg>),
    /// `--close` (8.15): every debugger disconnected before the server
    /// ends the session.
    Close,
}

#[derive(Debug, Default)]
struct Board {
    /// Session id -> (set name, its apps).
    open: std::collections::HashMap<u32, (String, Vec<String>)>,
    /// Session id -> the notes not taken yet.
    inbox: std::collections::HashMap<u32, Vec<SetNote>>,
}

impl DebugSetBoard {
    fn lock(&self) -> std::sync::MutexGuard<'_, Board> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Session `session` now has set `set` (with these apps) open, or none.
    pub fn publish(&self, session: u32, set: Option<(&str, &[String])>) {
        let mut b = self.lock();
        match set {
            Some((name, apps)) => {
                b.open.insert(session, (name.to_string(), apps.to_vec()));
            }
            None => {
                b.open.remove(&session);
                b.inbox.remove(&session);
            }
        }
    }

    /// Session `session` ended: forget it.
    pub fn remove(&self, session: u32) {
        let mut b = self.lock();
        b.open.remove(&session);
        b.inbox.remove(&session);
    }

    /// Hand `note` to every session that has set `set` open: their ids,
    /// ascending. `Err` (nothing handed) when none has it open, or its
    /// apps hold no `note.app`.
    pub fn deliver(&self, set: &str, note: &EndedNote) -> Result<Vec<u32>, String> {
        self.hand(set, &[note.app.as_str()], SetNote::Ended(note.clone()))
    }

    /// Hand the apps' new specs (`--relaunch`) to every session that has
    /// set `set` open: their ids. `Err` (nothing handed) when none has
    /// it, or it has no app of one of those names.
    pub fn relaunch(&self, set: &str, apps: &[DebugAppArg]) -> Result<Vec<u32>, String> {
        let names: Vec<&str> = apps.iter().map(|a| a.app.as_str()).collect();
        self.hand(set, &names, SetNote::Relaunch(apps.to_vec()))
    }

    /// Tell every session holding set `set` to let its debuggers go
    /// (`--close`): their ids, `Err` when none has it.
    pub fn close(&self, set: &str) -> Result<Vec<u32>, String> {
        self.hand(set, &[], SetNote::Close)
    }

    fn hand(&self, set: &str, apps_named: &[&str], note: SetNote) -> Result<Vec<u32>, String> {
        let mut b = self.lock();
        let mut ids: Vec<u32> = b
            .open
            .iter()
            .filter(|(_, (name, _))| name == set)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        let Some(first) = ids.first() else {
            return Err(format!("no running session has debug set `{set}` open"));
        };
        let apps = b.open[first].1.clone();
        if let Some(missing) = apps_named.iter().find(|a| !apps.iter().any(|x| x == *a)) {
            return Err(format!(
                "debug set `{set}` has no app `{missing}` (its apps: {})",
                apps.join(", ")
            ));
        }
        for id in &ids {
            b.inbox.entry(*id).or_default().push(note.clone());
        }
        Ok(ids)
    }

    /// The sessions that have set `set` open, ascending (8.15, `--join`).
    pub fn holders(&self, set: &str) -> Vec<u32> {
        let mut ids: Vec<u32> = self
            .lock()
            .open
            .iter()
            .filter(|(_, (name, _))| name == set)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Whether any session has set `set` open.
    pub fn holds(&self, set: &str) -> bool {
        self.lock().open.values().any(|(name, _)| name == set)
    }

    /// Whether any of `sessions` has a note not taken yet.
    pub fn untaken(&self, sessions: &[u32]) -> bool {
        let b = self.lock();
        sessions
            .iter()
            .any(|id| b.inbox.get(id).is_some_and(|n| !n.is_empty()))
    }

    /// The notes waiting for session `session` (taken).
    pub fn take(&self, session: u32) -> Vec<SetNote> {
        self.lock().inbox.remove(&session).unwrap_or_default()
    }

    /// Keep a launch running under `key` (a project session detached).
    /// One already kept there is dropped (its apps stop).
    pub(crate) fn keep_launch(&self, key: String, launch: crate::debug_launch::IsseiLaunch) {
        let old = {
            let mut m = self.kept.0.lock().unwrap_or_else(|e| e.into_inner());
            m.insert(key, launch)
        };
        drop(old);
    }

    /// The launch kept under `key`, taken.
    pub(crate) fn take_launch(&self, key: &str) -> Option<crate::debug_launch::IsseiLaunch> {
        self.kept
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key)
    }

    /// Whether a launch is kept under `key`.
    pub fn holds_launch(&self, key: &str) -> bool {
        self.kept
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(key)
    }

    /// Put this server's launches' events files under `base/debug` (tests:
    /// a scratch dir, never the user's run dir).
    pub fn set_events_base(&self, base: std::path::PathBuf) {
        *self.events_base.lock().unwrap_or_else(|e| e.into_inner()) = Some(base);
    }

    /// [`DebugSetBoard::set_events_base`]'s dir, if set.
    pub(crate) fn events_base(&self) -> Option<std::path::PathBuf> {
        self.events_base
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn running_lock(&self) -> std::sync::MutexGuard<'_, Vec<RunningLaunch>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Put a launch on the server's list as it starts (8.19.1).
    pub(crate) fn track_launch(
        &self,
        open: &crate::debug_launch::DebugProjectOpen,
        handle: crate::debug_launch::LaunchHandle,
    ) {
        let kind = if open.profile.is_some() {
            "profile"
        } else {
            "project"
        };
        let mut r = self.running_lock();
        r.retain(|l| l.handle.is_live());
        r.push(RunningLaunch {
            kind,
            name: open.name(),
            env: open.env.clone(),
            handle,
        });
    }

    /// The live launches `target` names.
    pub fn live_launches(&self, target: &LaunchTarget) -> Vec<crate::debug_launch::LaunchHandle> {
        let mut r = self.running_lock();
        r.retain(|l| l.handle.is_live());
        r.iter()
            .filter(|l| target.matches(l))
            .map(|l| l.handle.clone())
            .collect()
    }

    /// Kept launches that ended are dropped (their `Drop` sends nothing).
    fn prune_kept(&self) {
        let ended: Vec<crate::debug_launch::IsseiLaunch> = {
            let mut m = self.kept.0.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<String> = m
                .iter()
                .filter(|(_, l)| !l.handle().is_live())
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| m.remove(k)).collect()
        };
        drop(ended);
    }

    /// `kludge debug --project <slug> [--env e] --stop` (8.19.1): wait up
    /// to `appear` for a live launch of `target` (the launcher may ask
    /// right after starting it), send each its one SIGTERM (none twice:
    /// one already stopping is only waited for), then wait up to `wait`
    /// for each to write `down`. `Ok(n)`: n launches stopped, every app
    /// down and its `.env` restored. `Err(line)`: nothing running for it,
    /// or Issei ended without `down`, or it is still stopping.
    pub fn stop_launches(
        &self,
        target: &LaunchTarget,
        appear: Duration,
        wait: Duration,
    ) -> Result<usize, String> {
        let deadline = std::time::Instant::now() + appear;
        let launches = loop {
            let l = self.live_launches(target);
            if !l.is_empty() || std::time::Instant::now() >= deadline {
                break l;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        if launches.is_empty() {
            return Err(format!("nothing is running for {}", target.label()));
        }
        for l in &launches {
            l.stop();
        }
        let all = crate::debug_launch::wait_down(&launches, wait);
        self.prune_kept();
        if !all {
            return Err(format!(
                "{}: still stopping after {} s (issei has its SIGTERM)",
                target.label(),
                wait.as_secs()
            ));
        }
        if let Some(how) = launches
            .iter()
            .find(|l| !l.is_down())
            .map(|l| l.exited().unwrap_or_default())
        {
            return Err(format!(
                "{}: issei ended ({how}) before writing down - issei restore puts back any .env file it left",
                target.label()
            ));
        }
        Ok(launches.len())
    }

    /// The server's end (8.19.1): every live launch gets its SIGTERM, then
    /// up to `wait` for each to end. How many were running, and whether
    /// every one ended in time (Issei finishes its teardown on its own
    /// either way: it stops when its parent goes).
    pub fn stop_every_launch(&self, wait: Duration) -> (usize, bool) {
        let launches: Vec<_> = {
            let mut r = self.running_lock();
            r.retain(|l| l.handle.is_live());
            r.iter().map(|l| l.handle.clone()).collect()
        };
        for l in &launches {
            l.stop();
        }
        let all = crate::debug_launch::wait_down(&launches, wait);
        self.prune_kept();
        (launches.len(), all)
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
    /// Its launcher closed the set (`--close`, 8.15): every debugger let
    /// go and nothing attaches again. A client leaving does not park a
    /// set: its connections stay, as in 8.14, so a client back finds it
    /// attached (K5).
    pub(crate) parked: bool,
    /// Kludge launched the apps (`kludge debug --project`): their output
    /// comes from Issei's events, so an attach does not ask debugpy for
    /// it (`redirectOutput` would show every line twice).
    pub(crate) launched: bool,
    /// 8.21: which debugger of the front app is in the editor's fields.
    pub(crate) side: crate::debug_native::Side,
    /// `brew install llvm` running for app N's native debugger.
    pub(crate) install: Option<(usize, kludge_dap::native::InstallRun)>,
    /// `<leader> d h` paused Python once; the next press pauses rust.
    pub(crate) pause_asked: bool,
}

/// An app's event, tagged with the session it came from.
type Tagged = (usize, u64, DapEvent);

impl EditorTab {
    /// Swap the editor's debugger fields with `slot`'s.
    pub(crate) fn swap_dap_slot(&mut self, slot: &mut DapSlot) {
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
        self.debug_set_open_with(open, false);
    }

    /// [`Self::debug_set_open`]; `launched`: Kludge started the apps
    /// (`kludge debug --project`), so no attach asks for their output.
    pub(crate) fn debug_set_open_with(&mut self, open: DebugSetOpen, launched: bool) {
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
                .map(|cfg| {
                    let link = if cfg.enabled {
                        Link::Waiting { at: now }
                    } else {
                        Link::Off
                    };
                    let native_arg = open
                        .apps
                        .iter()
                        .find(|a| a.app == cfg.app)
                        .and_then(|a| a.native.clone());
                    let mut app =
                        AppDbg::fresh(cfg, link, DapSlot::with(Some(Arc::new(base.sibling()))));
                    app.native_arg = native_arg;
                    app
                })
                .collect(),
            front,
            normal: DapSlot::with(None),
            also_stopped: None,
            last_stop: None,
            clock: None,
            parked: false,
            launched,
            side: crate::debug_native::Side::Python,
            install: None,
            pause_asked: false,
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
        // K2 (8.15): a set name reused with another root - the launcher
        // asked for this file now, and the old root's buffers are not
        // this run's.
        let named_entry = open
            .apps
            .iter()
            .find(|a| a.app == set.apps[front].cfg.app)
            .is_some_and(|a| a.entry.is_some());
        let rows: Vec<(String, String)> = set
            .apps
            .iter()
            .map(|a| (a.cfg.app.clone(), a.cfg.root.clone()))
            .collect();
        self.debug_set = Some(set);
        for root in &roots {
            self.queue_index_for(root);
        }
        for (app, root) in &rows {
            self.drop_foreign_workspace(&open.name, app, root);
        }
        self.debug_set_load_workspace();
        self.dap_panel_reset();
        // The debug view from the start (8.15): the panel up in its
        // waiting state, the front app's entry file open when known.
        self.dap_panel_open = true;
        let entry = self.debug_set_open_entry(named_entry);
        // No file to show: the panel is the view, and the console has the
        // keys - the first key acts on what is on screen (`f` zooms, `/`
        // searches). `Esc` hands them to the explorer (`l` / Enter opens).
        // A file shown keeps them: `F9` sets a breakpoint on its cursor
        // line, and the F-keys pass through a focused pane anyway.
        let console = self.layout.is_none();
        if console {
            self.dap_pane_focus = DapPaneFocus::Output;
            self.dap_pane_max = false;
            self.explorer_focused = false;
        } else {
            self.explorer_takes_empty();
        }
        for i in enabled {
            self.debug_set_attach(i);
        }
        self.debug_set_save();
        let keys = format!("<leader> w 1..{count} switches apps");
        let msg = match entry {
            EntryOpened::Opened(name) => format!(
                "debug set {}: {name} open - F9 (<leader> d b) sets a breakpoint on the cursor \
                 line; {keys}",
                open.name
            ),
            EntryOpened::Shown => format!(
                "debug set {}: {count} app(s) - {keys}, <leader> d d turns this one's debugger \
                 off / on",
                open.name
            ),
            EntryOpened::Missing(file) => format!(
                "debug set {}: entry file {file} not found - {CONSOLE_HAS_KEYS}; {OPEN_A_FILE}",
                open.name
            ),
            EntryOpened::Unknown => {
                format!("debug set {}: {CONSOLE_HAS_KEYS}; {OPEN_A_FILE}", open.name)
            }
        };
        self.set_status(msg, StatusKind::Info);
    }

    /// The front app's entry file in the editor when its workspace shows
    /// no buffer, or always when the launcher named it this time
    /// (`named`, 8.15 K2): what happened, for the status line.
    fn debug_set_open_entry(&mut self, named: bool) -> EntryOpened {
        if self.layout.is_some() && !named {
            return EntryOpened::Shown;
        }
        let Some(entry) = self
            .debug_set
            .as_ref()
            .and_then(|s| s.apps[s.front].cfg.entry.clone())
        else {
            return EntryOpened::Unknown;
        };
        let path = PathBuf::from(&entry);
        if !path.is_file() {
            return EntryOpened::Missing(entry);
        }
        self.open_or_focus(path.clone());
        if self.layout.is_none() {
            return EntryOpened::Missing(entry);
        }
        // The keys go to the file, not the explorer beside it.
        self.explorer_focused = false;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(entry);
        EntryOpened::Opened(name)
    }

    /// End the open set: every app's debugger disconnected (the apps keep
    /// running), the editor's own debugger back.
    pub(crate) fn debug_set_close(&mut self) {
        // Every native debugger first (8.21): lldb lets the process go
        // before debugpy's disconnect.
        self.native_detach_all();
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
        let mut launch = attach_config(&set.name, &app.cfg, env);
        // Kludge launched it: Issei's events carry the output already.
        if set.launched {
            launch.extra.remove("redirectOutput");
        }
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
                // 8.21: its goodbye waits for a native side still ending.
                if let Some(g) = app.native.as_ref().and_then(|n| n.gate.clone()) {
                    session.waits_for(Some(g));
                }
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
            .filter(|s| !s.parked)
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
        changed |= self.poll_native();
        changed
    }

    /// One event of app `i`'s session.
    fn debug_set_event(&mut self, i: usize, ev: DapEvent) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        // 8.21: the front app's native side is out (rust stopped) and
        // Python wants the panel: Python's side back first.
        if i == set.front
            && set.side == crate::debug_native::Side::Native
            && matches!(ev, DapEvent::Stopped { .. } | DapEvent::Initialized)
        {
            self.debug_set_side(crate::debug_native::Side::Python);
        }
        let front = self.py_out(i);
        match ev {
            // 8.21: debugpy's `process` event: the Python pid, which a
            // native debugger attaches to when Issei gave none.
            DapEvent::Process { pid } => {
                if let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) {
                    app.py_pid = pid.or(app.py_pid);
                }
                self.native_auto(i);
            }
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
                self.native_auto(i);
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
            // The program's own output (`redirectOutput`, js-debug's
            // console calls) is in the console, from the trace; a server's
            // log stream echoed on the status line would bury every
            // message there, so the front app's stays off it too.
            DapEvent::Output { category, .. }
                if matches!(category.as_str(), "stdout" | "stderr") => {}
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
        self.native_detach(i);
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
            .filter(|p| !kludge_dap::native::is_native_source(p))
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
        // Python's end takes the native side with it, detached first.
        if self.debug_set.as_ref().is_some_and(|s| {
            matches!(
                s.apps.get(i).map(|a| &a.link),
                Some(Link::Attached | Link::Attaching)
            )
        }) {
            self.native_detach(i);
        }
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
        // 8.15 (D1): the old connection says goodbye and closes - an
        // adapter that sent `terminated` keeps its port while a client
        // stays connected (debugpy's `--listen`).
        let old = if front {
            self.dap_session.take()
        } else {
            app.slot.session.take()
        };
        if let Some(s) = old {
            s.terminate();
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
        // The front app's Python side back in the editor's fields first.
        self.debug_set_side(crate::debug_native::Side::Python);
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
        self.debug_set_open_entry(false);
        self.dap_panel_reset();
        self.debug_set_replay_stop();
        self.debug_set_save();
        true
    }

    /// The new front app is stopped: the panel open on its stack, the
    /// stopped line shown.
    pub(crate) fn debug_set_replay_stop(&mut self) {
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
        if set.apps[i].cfg.enabled {
            self.native_detach(i);
        }
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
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
        if let Some(i) = self.debug_set.as_ref().map(|s| s.front) {
            self.native_detach(i);
        }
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
        // 8.21: a Rust / C file's breakpoints go to the native debuggers,
        // never to debugpy (which would answer "unverified" for ever).
        if kludge_dap::native::is_native_source(path) {
            return Some(Ok(self.native_route(path)));
        }
        let owners = owners_of(set.apps.iter().map(|a| a.cfg.root.as_str()), path);
        if owners.is_empty() {
            return Some(Err(set.name.clone()));
        }
        Some(Ok(owners
            .into_iter()
            .filter_map(|i| {
                let front = i == set.front;
                let session = self.py_session(i);
                session.map(|s| (s, front && set.side == crate::debug_native::Side::Python))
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
            .filter(|p| !kludge_dap::native::is_native_source(p))
            .filter(|p| owners_of(roots.iter().copied(), p).contains(&set.front))
            .cloned()
            .collect()
    }

    /// The launcher's word that an app of the open set ended (8.15,
    /// `kludge debug --set <s> --ended <app> [--reason ...]`): its session
    /// dropped, `ended` (with the reason) on its header label, the status
    /// line and its console; never attached again by itself, so the
    /// `attaching again when it listens` line stops with it. `<leader> d
    /// d` twice or `<leader> d r` attaches again (a new launch).
    pub(crate) fn debug_set_app_ended(&mut self, note: EndedNote) {
        let reason = note.reason.as_deref().and_then(clean_reason);
        if let Some(i) = self
            .debug_set
            .as_ref()
            .and_then(|s| s.apps.iter().position(|a| a.cfg.app == note.app))
        {
            self.native_detach(i);
        }
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let Some(i) = set.apps.iter().position(|a| a.cfg.app == note.app) else {
            let msg = format!("debug set {}: no app `{}`", set.name, note.app);
            self.set_status(msg, StatusKind::Error);
            return;
        };
        let front = i == set.front;
        if set.also_stopped == Some(i) {
            set.also_stopped = None;
        }
        let app = &mut set.apps[i];
        app.epoch += 1;
        app.events = None;
        app.stop_rx = None;
        app.link = Link::Ended(reason.clone());
        let name = app.cfg.app.clone();
        let bg = if front {
            None
        } else {
            app.slot.state = DapState::Idle;
            Some((
                app.slot.session.take(),
                app.slot.dap.as_ref().map(|d| d.trace()),
            ))
        };
        let said = match &reason {
            Some(r) => format!("{name} ended: {r}"),
            None => format!("{name} ended (its launcher says so)"),
        };
        match bg {
            Some((session, trace)) => {
                if let Some(s) = session {
                    s.terminate();
                }
                if let Some(t) = trace {
                    t.log_note(&said);
                }
            }
            None => {
                if let Some(s) = self.dap_session.take() {
                    s.terminate();
                }
                self.dap_state = DapState::Idle;
                self.dap_panel_clear_session();
                if let Some(t) = self.dap_trace() {
                    t.log_note(&said);
                }
            }
        }
        self.set_status(
            format!("debug set: {said} - <leader> d d twice attaches again after a new launch"),
            StatusKind::Error,
        );
    }

    /// App `i`'s session, taken from wherever it lives (the editor's
    /// fields for the front app, its slot otherwise), disconnected, its
    /// queued events dropped; the front's panel cleared.
    fn debug_set_drop_session(&mut self, i: usize) {
        // The native debugger first (8.21), never after debugpy.
        self.native_detach(i);
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let front = i == set.front;
        if set.also_stopped == Some(i) {
            set.also_stopped = None;
        }
        let app = &mut set.apps[i];
        app.epoch += 1;
        app.events = None;
        app.stop_rx = None;
        let session = if front {
            self.dap_session.take()
        } else {
            app.slot.state = DapState::Idle;
            app.slot.session.take()
        };
        if let Some(s) = session {
            s.terminate();
        }
        if front {
            self.dap_state = DapState::Idle;
            self.dap_panel_clear_session();
        }
    }

    /// Let every debugger of the open set go (8.15, `--close`): its
    /// connection disconnected and closed, so no port stays held for a
    /// set its launcher closed. An app that was attached, attaching or waiting waits
    /// again, and nothing attaches while `parked` (a `--relaunch` clears
    /// it). `why` is the console's and the status line's.
    pub(crate) fn debug_set_park(&mut self, why: &str) {
        let now = self.debug_now();
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        set.parked = true;
        let n = set.apps.len();
        for i in 0..n {
            self.debug_set_drop_session(i);
            if let Some(app) = self.debug_set.as_mut().map(|s| &mut s.apps[i])
                && app.cfg.enabled
                && matches!(
                    app.link,
                    Link::Attached | Link::Attaching | Link::Waiting { .. }
                )
            {
                app.link = Link::Waiting { at: now };
                app.delay = REATTACH_EVERY;
            }
        }
        let line = format!("debuggers disconnected: {why}");
        if let Some(t) = self.dap_trace() {
            t.log_note(&line);
        }
        self.set_status(format!("debug set: {line}"), StatusKind::Info);
    }

    /// The launcher started these apps again (8.15, `kludge debug --set
    /// <s> --relaunch --app ...`): each one's spec replaced (root, port,
    /// adapter; its `--entry`), `ended` / `failed` / `off` cleared, its old
    /// connection closed and an attach started now - waiting, and retried,
    /// until the port listens. An app given with the spec it has and
    /// attached (or attaching) is left alone. A new root drops the
    /// app's remembered workspace and entry (K2); the front app's entry,
    /// when given, is shown.
    pub(crate) fn debug_set_relaunch(&mut self, apps: Vec<DebugAppArg>) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        let name = set.name.clone();
        let mut done: Vec<String> = Vec::new();
        let mut show_front = false;
        let mut front_moved = false;
        for arg in apps {
            let Some(set) = self.debug_set.as_ref() else {
                return;
            };
            let Some(i) = set.apps.iter().position(|a| a.cfg.app == arg.app) else {
                self.set_status(
                    format!("debug set {name}: no app `{}`", arg.app),
                    StatusKind::Error,
                );
                continue;
            };
            let front = i == set.front;
            let cfg = &set.apps[i].cfg;
            let same = cfg.root == arg.root && cfg.port == arg.port && cfg.adapter == arg.adapter;
            let live = matches!(set.apps[i].link, Link::Attached | Link::Attaching);
            let root_moved = cfg.root != arg.root;
            if same && live && cfg.enabled && arg.entry.is_none() {
                continue;
            }
            self.debug_set_drop_session(i);
            if root_moved {
                self.drop_foreign_workspace(&name, &arg.app, &arg.root);
                front_moved |= front;
            }
            let Some(app) = self.debug_set.as_mut().map(|s| &mut s.apps[i]) else {
                return;
            };
            if root_moved {
                app.cfg.entry = None;
            }
            if arg.entry.is_some() {
                app.cfg.entry = arg.entry.clone();
                show_front |= front;
            }
            if arg.native.is_some() {
                app.native_arg = arg.native.clone();
            }
            app.cfg.root = arg.root;
            app.cfg.port = arg.port;
            app.cfg.adapter = arg.adapter;
            app.cfg.enabled = true;
            app.delay = REATTACH_EVERY;
            done.push(app.cfg.app.clone());
            self.debug_set_attach(i);
        }
        if let Some(set) = self.debug_set.as_mut() {
            set.parked = false;
        }
        if front_moved {
            self.debug_set_load_workspace();
        }
        if show_front || front_moved {
            self.debug_set_open_entry(show_front);
            self.explorer_takes_empty();
        }
        self.debug_set_save();
        if !done.is_empty() {
            if let Some(t) = self.dap_trace() {
                t.log_note(&format!("--- relaunched: {} ---", done.join(", ")));
            }
            self.set_status(
                format!(
                    "debug set {name}: relaunched {} - attaching when it listens",
                    done.join(", ")
                ),
                StatusKind::Info,
            );
        }
    }

    /// Add `arg` to the open set and attach it now (`kludge debug
    /// --project`: an app whose debugger listens after the set opened); an
    /// app the set has already is relaunched with this spec.
    pub(crate) fn debug_set_add(&mut self, arg: DebugAppArg) {
        let Some(set) = self.debug_set.as_ref() else {
            return;
        };
        if set.apps.iter().any(|a| a.cfg.app == arg.app) {
            self.debug_set_relaunch(vec![arg]);
            return;
        }
        let Some(base) = self.dap.clone() else {
            return;
        };
        let now = self.debug_now();
        let root = PathBuf::from(&arg.root);
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let mut app = AppDbg::fresh(
            DebugApp {
                app: arg.app,
                root: arg.root,
                port: arg.port,
                adapter: arg.adapter,
                enabled: true,
                entry: arg.entry,
            },
            Link::Waiting { at: now },
            DapSlot::with(Some(Arc::new(base.sibling()))),
        );
        app.native_arg = arg.native;
        set.apps.push(app);
        let i = set.apps.len() - 1;
        self.queue_index_for(&root);
        self.debug_set_attach(i);
        self.debug_set_save();
    }

    /// K2 (8.15): the workspace row `<set>/<app>` dropped when it belongs
    /// to another root (a buffer or the explorer outside `root`; an
    /// unreadable row too). True when it was.
    pub(crate) fn drop_foreign_workspace(&mut self, set: &str, app: &str, root: &str) -> bool {
        let Some(kv) = self.kv.clone() else {
            return false;
        };
        let ws = workspace_name(set, app);
        let Ok(Some(bytes)) = kv.get(WORKSPACES_TREE, ws.as_bytes()) else {
            return false;
        };
        let root = Path::new(root);
        let foreign = match serde_json::from_slice::<WorkspaceData>(&bytes) {
            Ok(d) => {
                d.buffers.iter().any(|b| !Path::new(b).starts_with(root))
                    || d.explorer_root
                        .as_deref()
                        .is_some_and(|e| !Path::new(e).starts_with(root))
            }
            Err(_) => true,
        };
        if foreign {
            let _ = kv.delete(WORKSPACES_TREE, ws.as_bytes());
            let _ = kv.flush();
            if self.current_workspace.as_deref() == Some(ws.as_str()) {
                self.current_workspace = None;
            }
        }
        foreign
    }

    /// Hand the editor the server's [`DebugSetBoard`].
    pub fn set_debug_board(&mut self, board: Arc<DebugSetBoard>) {
        self.debug_board = Some(board);
        self.debug_board_published = None;
    }

    /// From `poll`: publish the open set when it changed (one comparison
    /// when nothing moved) and apply the launcher's notes. True when one
    /// landed.
    pub(crate) fn poll_debug_board(&mut self) -> bool {
        let (Some(board), Some(id)) = (self.debug_board.clone(), self.ctx.session_id()) else {
            return false;
        };
        let now = self.debug_set.as_ref().map(|s| {
            (
                s.name.clone(),
                s.apps.iter().map(|a| a.cfg.app.clone()).collect::<Vec<_>>(),
            )
        });
        if self.debug_board_published.as_ref() != Some(&now) {
            board.publish(id, now.as_ref().map(|(n, a)| (n.as_str(), a.as_slice())));
            self.debug_board_published = Some(now);
        }
        let notes = board.take(id);
        let landed = !notes.is_empty();
        for n in notes {
            match n {
                SetNote::Ended(n) => self.debug_set_app_ended(n),
                SetNote::Relaunch(apps) => self.debug_set_relaunch(apps),
                SetNote::Close => self.debug_set_park("its launcher closed the set"),
            }
        }
        landed
    }

    /// The front app's state in words while its debugger is not attached
    /// (`waiting for api to listen on 127.0.0.1:5678`, `api ended: ...`):
    /// the debug panel's title and placeholders, the empty state.
    pub(crate) fn debug_set_front_note(&self) -> Option<String> {
        let set = self.debug_set.as_ref()?;
        set.apps[set.front].note()
    }

    /// `<leader> w N`: in a set, its Nth app; else the Nth saved
    /// workspace by name (the `<leader> w n / p` order, a set app's row
    /// `<set>/<app>` left out).
    pub(crate) fn workspace_nth(&mut self, n: usize) {
        // A project: its Nth app (one that only runs shows in Output).
        if self.project_nth(n) {
            return;
        }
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
            let state = self.py_state(i);
            let word = if self.native_stopped(i) {
                "stopped"
            } else {
                app.word(&state)
            };
            let label = app.label_with(i + 1, &state, &self.native_header_tag(i));
            let style = if i == set.front {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(match word {
                    "stopped" => Color::LightYellow,
                    "attached" => Color::LightGreen,
                    "failed" | "ended" => Color::LightRed,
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
        let app = |name: &str, enabled: bool| {
            AppDbg::fresh(
                DebugApp {
                    app: name.into(),
                    root: format!("{cwd}/{name}"),
                    port: 5678,
                    adapter: AppAdapter::Debugpy,
                    enabled,
                    entry: None,
                },
                Link::Attached,
                DapSlot::with(Some(Arc::new(base.sibling()))),
            )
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
            parked: false,
            launched: false,
            side: crate::debug_native::Side::Python,
            install: None,
            pause_asked: false,
        };
        set.apps[2].link = Link::Off;
        self.debug_set = Some(set);
    }
}

/// The status line for a set key with no set open.
const NO_SET: &str = "no debug set open - kludge debug --set <name> opens one";

/// What to do with no entry file known (the status line and the empty
/// state).
pub(crate) const OPEN_A_FILE: &str = "open a file (l / Enter in the explorer, or :e <path>), then F9 (<leader> d b) sets a \
     breakpoint on the cursor line";

/// A set opened with no file: the console has the keys.
pub(crate) const CONSOLE_HAS_KEYS: &str = "the console has the keys (f zoom, Esc the explorer)";

/// What [`EditorTab::debug_set_open_entry`] did.
enum EntryOpened {
    /// The entry file is open (its name).
    Opened(String),
    /// The workspace already shows a buffer: left as it was.
    Shown,
    /// The launcher named a file that is not there.
    Missing(String),
    /// No entry file known.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(app: &str, root: &str, port: u16) -> DebugAppArg {
        DebugAppArg {
            app: app.into(),
            root: root.into(),
            port,
            adapter: AppAdapter::Debugpy,
            entry: None,
            native: None,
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
                    entry: None,
                },
                DebugApp {
                    app: "web".into(),
                    root: "/r/web".into(),
                    port: 2,
                    adapter: AppAdapter::Node,
                    enabled: true,
                    entry: Some("/r/web/src/index.js".into()),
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
        assert_eq!(old.entry, None);
        // No entry: the JSON is an 8.14 one (no `entry` key).
        let shown = serde_json::to_string(&arg("api", "/r/api", 1)).unwrap();
        assert!(!shown.contains("entry"), "{shown}");
    }

    /// `--entry` rides with its app; none given keeps the one remembered
    /// for the same root, never one remembered for another root.
    #[test]
    fn an_entry_is_given_or_remembered_for_the_same_root() {
        let mut web = arg("web", "/r/web", 2);
        let open = DebugSetOpen {
            name: "demo".into(),
            apps: vec![web.clone()],
        };
        let (apps, _) = merge_open(Some(&row()), &open).unwrap();
        assert_eq!(apps[0].entry.as_deref(), Some("/r/web/src/index.js"));
        web.root = "/elsewhere/web".into();
        let moved = DebugSetOpen {
            name: "demo".into(),
            apps: vec![web.clone()],
        };
        assert_eq!(merge_open(Some(&row()), &moved).unwrap().0[0].entry, None);
        web.entry = Some("/elsewhere/web/main.js".into());
        let given = DebugSetOpen {
            name: "demo".into(),
            apps: vec![web],
        };
        assert_eq!(
            merge_open(Some(&row()), &given).unwrap().0[0]
                .entry
                .as_deref(),
            Some("/elsewhere/web/main.js")
        );
    }

    /// A launcher's reason: one ASCII line, cut at `REASON_MAX`.
    #[test]
    fn a_reason_is_one_ascii_line() {
        assert_eq!(
            clean_reason("  api: exited 1\n  OSError: [Errno 48] Address already in use\t "),
            Some("api: exited 1 OSError: [Errno 48] Address already in use".into())
        );
        assert_eq!(
            clean_reason("a \u{2192} b \u{2014} c\u{2026} \u{00e9}"),
            Some("a -> b - c... ?".into())
        );
        assert_eq!(clean_reason(" \n\t "), None);
        let long = clean_reason(&"x".repeat(1000)).unwrap();
        assert_eq!(long.len(), REASON_MAX);
        assert!(long.ends_with("..."));
    }

    /// The board hands a note to every session with the set open, and only
    /// for one of its apps; a closed set or a gone session gets nothing.
    #[test]
    fn the_board_delivers_to_the_sessions_holding_the_set() {
        let b = DebugSetBoard::default();
        let apps = vec!["api".to_string(), "web".to_string()];
        let note = |app: &str| EndedNote {
            app: app.into(),
            reason: Some("boom".into()),
        };
        assert_eq!(
            b.deliver("demo", &note("api")).unwrap_err(),
            "no running session has debug set `demo` open"
        );
        b.publish(4, Some(("demo", &apps)));
        b.publish(7, Some(("demo", &apps)));
        b.publish(9, Some(("other", &apps)));
        assert!(b.holds("demo") && !b.holds("nope"));
        assert_eq!(
            b.deliver("demo", &note("worker")).unwrap_err(),
            "debug set `demo` has no app `worker` (its apps: api, web)"
        );
        assert_eq!(b.deliver("demo", &note("api")).unwrap(), vec![4, 7]);
        assert_eq!(b.take(4), vec![SetNote::Ended(note("api"))]);
        assert!(b.take(4).is_empty(), "taken once");
        assert!(b.take(9).is_empty(), "another set");
        b.remove(7);
        b.publish(4, None);
        assert!(b.take(7).is_empty() && !b.holds("demo"));
    }
}
