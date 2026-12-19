//! A debug set app's second debugger (8.21): `lldb-dap` attached to the
//! Python process its debugpy is attached to, for the Rust (pyo3 /
//! maturin) or C code the app imports.
//!
//! **One app, two debuggers.** [`AppDbg::native`] holds the native side:
//! its own `DapManager` sibling, session, events, state ([`NativeDbg`]).
//! The front app lends the editor one side at a time
//! ([`DebugSetState::side`]): the Python side normally, the native side
//! while the native debugger has the process stopped - its stop brings
//! the app to the front with the native side out, so the step keys, the
//! stack, the variables and the console are lldb's; its `continued`
//! gives the Python side back. Breakpoints go by file: a `.rs` / `.c` /
//! `.cpp` / `.h` file's to the native side, every other file's to
//! debugpy ([`EditorTab::debug_set_route`]).
//!
//! **When it attaches.** After the Python side attached: by itself for an
//! app Issei marks native (`debug_ready`'s `native`, `[native] mode =
//! "auto"`), or on `<leader> d m` for any debugpy app of a set. The pid is
//! Issei's `python_pid`, else debugpy's `process` event. Before the
//! attach a thread runs [`kludge_dap::native::check`]: the permission
//! first (developer mode, groups, `ptrace_scope`, a protected
//! interpreter - nothing may raise a dialog), then the adapter, then the
//! install. Every "off" case is one line, said once, in the console and
//! on the status row; the Python side carries on as before.
//!
//! **The install** (`[native] install = "auto"`): `brew install lldb`
//! once, its lines in the console, `<leader> d m` cancels; a failure is
//! remembered (KV [`NATIVE_TREE`]) and never retried by itself.
//!
//! **Frozen.** While the native side has the process stopped, debugpy
//! answers nothing: the Python session's requests time out
//! ([`FROZEN_WAIT`]) instead of waiting, and the app is never marked
//! dead for it. **Detach order**: the native side first, then debugpy -
//! always a `disconnect` without `terminateDebuggee`; a native adapter
//! that dies takes nothing else with it.

use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use kludge_dap::native::{
    self as native, InstallMode, InstallMsg, InstallPlan, InstallRun, NativeHost, NativeMode,
    RealHost, Verdict,
};

use super::*;
use crate::debug_set::{AppAdapter, NativeArg};

/// KV table of what native debugging remembers (a failed install).
pub const NATIVE_TREE: &str = "editor/native";
/// The key of the last failed install's line.
const INSTALL_FAILED: &[u8] = b"install_failed";

/// How long a request to debugpy is waited for while the native side has
/// the process stopped.
pub(crate) const FROZEN_WAIT: Duration = Duration::from_secs(3);

/// A native `continued` with no stop after it this long: Python's side
/// comes back out.
pub(crate) const STEP_SETTLE: Duration = Duration::from_millis(300);

/// The line while the native side has the process stopped.
pub(crate) const FROZEN: &str = "python is paused while rust is stopped";

/// Which debugger of the front app the editor holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Side {
    #[default]
    Python,
    Native,
}

/// Where the native side is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NLink {
    /// Not attached (never asked, or detached by `<leader> d m`).
    Off,
    /// The permission / adapter check is running.
    Checking,
    /// `brew install lldb` is running for it.
    Installing,
    Attaching,
    Attached,
    /// Cannot attach: the line said (no retry; `<leader> d m` tries again).
    Failed(String),
}

/// The native side of one app.
pub(crate) struct NativeDbg {
    pub(crate) slot: debug_set::DapSlot,
    pub(crate) events: Option<std_mpsc::Receiver<DapEvent>>,
    pub(crate) link: NLink,
    pub(crate) epoch: u64,
    /// The pid it attached to.
    pub(crate) pid: Option<u32>,
    check_rx: Option<std_mpsc::Receiver<(Verdict, Vec<String>)>>,
    /// The native session's end, which the Python session's goodbye waits
    /// for (`kludge_dap::EndGate`).
    pub(crate) gate: Option<Arc<kludge_dap::EndGate>>,
    /// rustc's LLDB formatters for the attach (`initCommands`), found by
    /// the check thread; empty when rustc is not on the session `PATH`.
    init: Vec<String>,
    /// Asked by `<leader> d m` (an install may start without `auto`).
    explicit: bool,
    /// The "no debug symbols" line was said.
    said_symbols: bool,
    /// When a `continued` came while its side was out: the Python side
    /// comes back after [`STEP_SETTLE`] unless a stop came first (a step
    /// is `continued` then `stopped`; the panel must not flip between).
    resumed: Option<std::time::Instant>,
}

impl NativeDbg {
    fn new(dap: Option<Arc<DapManager>>) -> Self {
        Self {
            slot: debug_set::DapSlot::with(dap),
            events: None,
            link: NLink::Off,
            epoch: 0,
            pid: None,
            check_rx: None,
            init: Vec::new(),
            gate: None,
            explicit: false,
            said_symbols: false,
            resumed: None,
        }
    }

    /// The header's tag after the Python word: `native`, `native...`,
    /// `native off`; `None` when it was never asked.
    pub(crate) fn tag(&self) -> Option<&'static str> {
        match self.link {
            NLink::Attached => Some("native"),
            NLink::Checking | NLink::Installing | NLink::Attaching => Some("native..."),
            NLink::Failed(_) => Some("native off"),
            NLink::Off => None,
        }
    }
}

/// The machine the checks read: the real one, or a test's.
pub type HostArc = Arc<dyn NativeHost + Send + Sync>;

/// The line of the last failed or cancelled lldb-dap install the store
/// remembers (`kludge debug --native-check` reads it too).
pub fn install_failed_in(kv: &dyn KvStore) -> Option<String> {
    let bytes = kv.get(NATIVE_TREE, INSTALL_FAILED).ok()??;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

impl EditorTab {
    /// The `[native]` table of the debug document.
    fn native_config(&self) -> native::NativeConfig {
        self.dap
            .as_ref()
            .map(|d| d.config().native)
            .unwrap_or_default()
    }

    /// The host the checks read (a test's when one was set).
    fn native_host(&self) -> HostArc {
        match &self.native_host {
            Some(h) => h.clone(),
            None => Arc::new(RealHost::for_env(&self.ctx.child_env())),
        }
    }

    /// Tests: the machine the native checks read.
    pub fn set_native_host(&mut self, host: HostArc) {
        self.native_host = Some(host);
    }

    /// A failed install remembered (KV), if any.
    fn native_install_failed(&self) -> Option<String> {
        install_failed_in(self.kv.as_deref()?)
    }

    fn native_remember_install(&self, failed: Option<&str>) {
        let Some(kv) = self.kv.as_ref() else { return };
        match failed {
            Some(line) => {
                let _ = kv.put(NATIVE_TREE, INSTALL_FAILED, line.as_bytes());
            }
            None => {
                let _ = kv.delete(NATIVE_TREE, INSTALL_FAILED);
            }
        }
        let _ = kv.flush();
    }

    /// App `i`'s Python side is out (in the editor's fields).
    pub(crate) fn py_out(&self, i: usize) -> bool {
        self.debug_set
            .as_ref()
            .is_some_and(|s| i == s.front && s.side == Side::Python)
    }

    /// App `i`'s native side is out.
    pub(crate) fn native_out(&self, i: usize) -> bool {
        self.debug_set
            .as_ref()
            .is_some_and(|s| i == s.front && s.side == Side::Native)
    }

    /// App `i`'s Python session, wherever it is.
    pub(crate) fn py_session(&self, i: usize) -> Option<DapSession> {
        if self.py_out(i) {
            return self.dap_session.clone();
        }
        self.debug_set.as_ref()?.apps.get(i)?.slot.session.clone()
    }

    /// App `i`'s native session, wherever it is.
    fn native_session(&self, i: usize) -> Option<DapSession> {
        if self.native_out(i) {
            return self.dap_session.clone();
        }
        self.debug_set
            .as_ref()?
            .apps
            .get(i)?
            .native
            .as_ref()?
            .slot
            .session
            .clone()
    }

    /// App `i`'s Python state, wherever it is.
    pub(crate) fn py_state(&self, i: usize) -> DapState {
        if self.py_out(i) {
            return self.dap_state.clone();
        }
        self.debug_set
            .as_ref()
            .and_then(|s| s.apps.get(i))
            .map(|a| a.slot.state.clone())
            .unwrap_or(DapState::Idle)
    }

    /// App `i`'s native state, when it has a native side.
    pub(crate) fn native_state(&self, i: usize) -> Option<DapState> {
        if self.native_out(i) {
            return Some(self.dap_state.clone());
        }
        let n = self.debug_set.as_ref()?.apps.get(i)?.native.as_ref()?;
        Some(n.slot.state.clone())
    }

    /// The front app's other debugger out instead of this one: the panel
    /// rebuilt from its trace, its stop (if any) replayed. False when it
    /// has no native side.
    pub(crate) fn debug_set_side(&mut self, side: Side) -> bool {
        let Some(mut set) = self.debug_set.take() else {
            return false;
        };
        let f = set.front;
        if set.side == side {
            self.debug_set = Some(set);
            return true;
        }
        if side == Side::Native && set.apps[f].native.is_none() {
            self.debug_set = Some(set);
            return false;
        }
        match set.side {
            Side::Python => self.swap_dap_slot(&mut set.apps[f].slot),
            Side::Native => {
                if let Some(n) = set.apps[f].native.as_mut() {
                    self.swap_dap_slot(&mut n.slot);
                }
            }
        }
        match side {
            Side::Python => self.swap_dap_slot(&mut set.apps[f].slot),
            Side::Native => {
                if let Some(n) = set.apps[f].native.as_mut() {
                    self.swap_dap_slot(&mut n.slot);
                }
            }
        }
        set.side = side;
        self.debug_set = Some(set);
        self.dap_panel_reset();
        self.debug_set_replay_stop();
        true
    }

    /// A line about app `i`'s native side, said once (the same line twice
    /// in a row is said once): the app's console (its Python trace, the
    /// Debug Console) and, when `status`, the status row.
    fn native_say(&mut self, i: usize, line: &str, kind: StatusKind) {
        let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) else {
            return;
        };
        if app.native_said.as_deref() == Some(line) {
            return;
        }
        app.native_said = Some(line.to_string());
        let name = app.cfg.app.clone();
        let trace = if self.py_out(i) {
            self.dap_trace()
        } else {
            self.debug_set
                .as_ref()
                .and_then(|s| s.apps[i].slot.dap.as_ref())
                .map(|d| d.trace())
        };
        if let Some(t) = trace {
            match kind {
                StatusKind::Error => t.log_error(line),
                _ => t.log_note(line),
            }
        }
        self.set_status(format!("{name}: {line}"), kind);
    }

    /// A console line about app `i`'s native side (not the status row).
    fn native_note(&self, i: usize, line: &str) {
        let trace = if self.native_out(i) || self.py_out(i) {
            self.dap_trace()
        } else {
            self.debug_set
                .as_ref()
                .and_then(|s| s.apps[i].slot.dap.as_ref())
                .map(|d| d.trace())
        };
        if let Some(t) = trace {
            t.log_note(line);
        }
    }

    /// The pid a native debugger of app `i` attaches to: Issei's
    /// `python_pid`, else debugpy's `process` event.
    fn native_pid(&self, i: usize) -> Option<u32> {
        let app = self.debug_set.as_ref()?.apps.get(i)?;
        app.native_arg
            .as_ref()
            .and_then(|n| n.python_pid)
            .or(app.py_pid)
    }

    /// App `i`'s Python side attached (or said its pid): attach the native
    /// side when Issei marked the app native and `[native] mode` is auto.
    pub(crate) fn native_auto(&mut self, i: usize) {
        let Some(app) = self.debug_set.as_ref().and_then(|s| s.apps.get(i)) else {
            return;
        };
        if app.native_arg.is_none()
            || app.cfg.adapter != AppAdapter::Debugpy
            || app.native.as_ref().is_some_and(|n| n.link != NLink::Off)
            || app.native_declined
        {
            return;
        }
        if self.native_config().mode == NativeMode::Off {
            return;
        }
        if self.native_pid(i).is_none() {
            // The `process` event brings it.
            return;
        }
        self.native_want(i, false);
    }

    /// `<leader> d m`: the front app's native debugger on or off; an
    /// install in flight cancelled.
    pub(crate) fn debug_native_toggle(&mut self) {
        let Some(set) = self.debug_set.as_ref() else {
            self.set_status(
                "rust debugger: <leader> d m works in a debug set or a project debug (kludge debug --set / --project)".into(),
                StatusKind::Info,
            );
            return;
        };
        let i = set.front;
        if let Some((who, run)) = set.install.as_ref()
            && *who == i
        {
            run.cancel();
            self.set_status(
                "rust debugger: cancelling the lldb-dap install...".into(),
                StatusKind::Info,
            );
            return;
        }
        let app = &set.apps[i];
        if app.cfg.adapter != AppAdapter::Debugpy {
            let msg = format!(
                "rust debugger: {} is a node app - it attaches to python apps",
                app.cfg.app
            );
            self.set_status(msg, StatusKind::Info);
            return;
        }
        let on = app.native.as_ref().is_some_and(|n| {
            matches!(
                n.link,
                NLink::Attached | NLink::Attaching | NLink::Checking | NLink::Installing
            )
        });
        let name = app.cfg.app.clone();
        if on {
            self.native_detach(i);
            if let Some(a) = self.debug_set.as_mut().map(|s| &mut s.apps[i]) {
                a.native_declined = true;
            }
            let line = format!(
                "rust debugger off for {name} (python debugging carries on) - <leader> d m attaches it again"
            );
            self.native_note(i, &line);
            self.set_status(line, StatusKind::Info);
            return;
        }
        if !matches!(app.link, debug_set::Link::Attached) {
            let msg = format!(
                "rust debugger: {name}'s python debugger is not attached yet - it attaches after it"
            );
            self.set_status(msg, StatusKind::Info);
            return;
        }
        if self.native_pid(i).is_none() {
            self.set_status(
                format!("rust debugger: debugpy has not said which process {name} is yet - try again in a moment"),
                StatusKind::Info,
            );
            return;
        }
        if let Some(a) = self.debug_set.as_mut().map(|s| &mut s.apps[i]) {
            a.native_declined = false;
            a.native_said = None;
        }
        self.native_want(i, true);
    }

    /// Check (on a thread) and then attach app `i`'s native side.
    fn native_want(&mut self, i: usize, explicit: bool) {
        let Some(pid) = self.native_pid(i) else {
            return;
        };
        let cfg = self.native_config();
        let host = self.native_host();
        let failed = self.native_install_failed();
        // `<leader> d m` is the retry: a remembered failure does not stop it.
        let failed = if explicit { None } else { failed };
        let base = self.dap.clone();
        let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) else {
            return;
        };
        let root = std::path::PathBuf::from(&app.cfg.root);
        let n = app
            .native
            .get_or_insert_with(|| Box::new(NativeDbg::new(base.map(|b| Arc::new(b.sibling())))));
        let (tx, rx) = std_mpsc::channel();
        n.check_rx = Some(rx);
        n.link = NLink::Checking;
        n.explicit = explicit;
        n.pid = Some(pid);
        let spawned = std::thread::Builder::new()
            .name("kludge-native-check".into())
            .spawn(move || {
                let v = native::check(&cfg, &*host, Some(pid), failed.as_deref());
                // rustc's formatters for lldb-dap: rustc on the session
                // `PATH`, asked in the app's root; none -> skipped quietly.
                let init = match &v {
                    Verdict::Ready(a) if a.kind == native::AdapterKind::LldbDap => host
                        .rustc_sysroot(&root)
                        .map(|s| native::rust_formatter_commands(&s, &*host))
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                let _ = tx.send((v, init));
            });
        if spawned.is_err() {
            n.link = NLink::Failed("rust debugger: could not start its check".into());
        }
    }

    /// From `poll_debug_set`: every app's native check answer, native
    /// events and the install's lines. True when anything moved.
    pub(crate) fn poll_native(&mut self) -> bool {
        let Some(set) = self.debug_set.as_mut() else {
            return false;
        };
        let mut verdicts: Vec<(usize, Verdict)> = Vec::new();
        let mut batch: Vec<(usize, u64, DapEvent)> = Vec::new();
        for (i, app) in set.apps.iter_mut().enumerate() {
            let Some(n) = app.native.as_mut() else {
                continue;
            };
            if let Some(rx) = n.check_rx.as_ref() {
                match rx.try_recv() {
                    Ok((v, init)) => {
                        verdicts.push((i, v));
                        n.init = init;
                        n.check_rx = None;
                    }
                    Err(std_mpsc::TryRecvError::Disconnected) => n.check_rx = None,
                    Err(std_mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some(rx) = n.events.as_ref() {
                loop {
                    match rx.try_recv() {
                        Ok(ev) => batch.push((i, n.epoch, ev)),
                        Err(std_mpsc::TryRecvError::Empty) => break,
                        Err(std_mpsc::TryRecvError::Disconnected) => {
                            batch.push((i, n.epoch, DapEvent::Disconnected));
                            n.events = None;
                            break;
                        }
                    }
                }
            }
        }
        let install: Vec<InstallMsg> = set
            .install
            .as_ref()
            .map(|(_, run)| run.drain())
            .unwrap_or_default();
        let mut changed = !verdicts.is_empty() || !batch.is_empty() || !install.is_empty();
        changed |= self.native_settle();
        for (i, v) in verdicts {
            self.native_verdict(i, v);
        }
        for (i, epoch, ev) in batch {
            let live = self
                .debug_set
                .as_ref()
                .and_then(|s| s.apps.get(i))
                .and_then(|a| a.native.as_ref())
                .is_some_and(|n| n.epoch == epoch);
            if live {
                self.native_event(i, ev);
            }
        }
        for m in install {
            changed = true;
            self.native_install_msg(m);
        }
        changed
    }

    /// The front app's native side out, running for [`STEP_SETTLE`] with
    /// no stop: Python's side back. True when it switched.
    fn native_settle(&mut self) -> bool {
        let now = self.debug_now();
        let Some(set) = self.debug_set.as_mut() else {
            return false;
        };
        if set.side != Side::Native {
            return false;
        }
        let f = set.front;
        let Some(n) = set.apps[f].native.as_mut() else {
            return false;
        };
        match n.resumed {
            Some(t) if now.saturating_duration_since(t) >= STEP_SETTLE => {
                n.resumed = None;
                self.debug_set_side(Side::Python);
                true
            }
            _ => false,
        }
    }

    /// The check answered for app `i`.
    fn native_verdict(&mut self, i: usize, v: Verdict) {
        let explicit = self
            .debug_set
            .as_ref()
            .and_then(|s| s.apps.get(i)?.native.as_ref())
            .is_some_and(|n| n.explicit);
        match v {
            Verdict::Ready(adapter) => self.native_attach(i, adapter),
            Verdict::WillInstall => self.native_install(i),
            Verdict::AskInstall | Verdict::InstallFailed(_) if explicit => self.native_install(i),
            Verdict::Off => self.native_link(i, NLink::Off),
            other => {
                let line = other.line();
                self.native_link(i, NLink::Failed(line.clone()));
                self.native_say(i, &line, StatusKind::Error);
            }
        }
    }

    fn native_link(&mut self, i: usize, link: NLink) {
        if let Some(n) = self
            .debug_set
            .as_mut()
            .and_then(|s| s.apps.get_mut(i))
            .and_then(|a| a.native.as_mut())
        {
            n.link = link;
        }
    }

    /// Start `brew install lldb` for app `i` (one install at a time).
    fn native_install(&mut self, i: usize) {
        let host = self.native_host();
        let plan = native::install_plan(&*host);
        let cfg = self.native_config();
        let explicit = self
            .debug_set
            .as_ref()
            .and_then(|s| s.apps.get(i)?.native.as_ref())
            .is_some_and(|n| n.explicit);
        let brew = match plan {
            InstallPlan::ByHand(line) => {
                self.native_link(i, NLink::Failed(line.clone()));
                self.native_say(i, &line, StatusKind::Error);
                return;
            }
            InstallPlan::Brew { brew } => brew,
        };
        if cfg.install == InstallMode::Off && !explicit {
            let line = Verdict::NotInstalled(format!(
                "rust debugging needs lldb-dap: run `{}` (the debug config's [native] install is off)",
                native::brew_command()
            ))
            .line();
            self.native_link(i, NLink::Failed(line.clone()));
            self.native_say(i, &line, StatusKind::Error);
            return;
        }
        if self.debug_set.as_ref().is_some_and(|s| s.install.is_some()) {
            // Another app's install is running: this one attaches after.
            self.native_link(i, NLink::Installing);
            return;
        }
        let (prog, args, env) = native::brew_install_argv(&brew);
        let path = kludge_dap_session_path(&self.ctx.child_env());
        self.native_say(i, &native::install_first_line(), StatusKind::Info);
        match InstallRun::start(&prog, &args, &env, &path) {
            Ok(run) => {
                self.native_link(i, NLink::Installing);
                if let Some(s) = self.debug_set.as_mut() {
                    s.install = Some((i, run));
                }
            }
            Err(e) => {
                let line = format!(
                    "lldb-dap install did not start ({e}): run `{}` by hand, then <leader> d m",
                    native::brew_command()
                );
                self.native_remember_install(Some(&line));
                self.native_link(i, NLink::Failed(line.clone()));
                self.native_say(i, &line, StatusKind::Error);
            }
        }
    }

    /// A line or the end of the install.
    fn native_install_msg(&mut self, m: InstallMsg) {
        let Some(i) = self
            .debug_set
            .as_ref()
            .and_then(|s| s.install.as_ref().map(|(i, _)| *i))
        else {
            return;
        };
        match m {
            InstallMsg::Line(l) => self.native_note(i, &format!("install: {l}")),
            InstallMsg::Done(r) => {
                if let Some(s) = self.debug_set.as_mut() {
                    s.install = None;
                }
                let waiting: Vec<usize> = self
                    .debug_set
                    .as_ref()
                    .map(|s| {
                        s.apps
                            .iter()
                            .enumerate()
                            .filter(|(_, a)| {
                                a.native
                                    .as_ref()
                                    .is_some_and(|n| n.link == NLink::Installing)
                            })
                            .map(|(j, _)| j)
                            .collect()
                    })
                    .unwrap_or_default();
                match r {
                    Ok(()) => {
                        self.native_remember_install(None);
                        self.native_say(
                            i,
                            "lldb-dap installed (brew install lldb)",
                            StatusKind::Info,
                        );
                        // The check again - the permission before the attach,
                        // after an install as before any other.
                        for j in waiting {
                            let explicit = self
                                .debug_set
                                .as_ref()
                                .and_then(|s| s.apps.get(j)?.native.as_ref())
                                .is_some_and(|n| n.explicit);
                            self.native_want(j, explicit);
                        }
                    }
                    Err(line) => {
                        self.native_remember_install(Some(&line));
                        for j in waiting {
                            self.native_link(j, NLink::Failed(line.clone()));
                        }
                        self.native_say(i, &line, StatusKind::Error);
                    }
                }
            }
        }
    }

    /// Start app `i`'s native session on `adapter`.
    fn native_attach(&mut self, i: usize, adapter: native::Adapter) {
        let Some(pid) = self.native_pid(i) else {
            return;
        };
        let env = self.ctx.child_env();
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        let name = format!("{}/{} rust", set.name, set.apps[i].cfg.app);
        let root = set.apps[i].cfg.root.clone();
        let Some(n) = set.apps[i].native.as_mut() else {
            return;
        };
        let mut launch = native::attach_config(name, &adapter, pid, root, &n.init);
        launch.extra_env = env;
        let Some(dap) = n.slot.dap.clone() else {
            return;
        };
        n.epoch += 1;
        n.pid = Some(pid);
        match dap.start(launch.clone()) {
            Ok((session, events)) => {
                // lldb lets go before debugpy says goodbye: a process it
                // holds stopped could not read debugpy's `disconnect`.
                let gate = kludge_dap::EndGate::new();
                session.signals_end(gate.clone());
                n.gate = Some(gate.clone());
                n.events = Some(events);
                n.link = NLink::Attaching;
                n.slot.session = Some(session);
                n.slot.state = DapState::Initializing;
                n.slot.last_launch = Some(launch);
                let line = format!(
                    "rust: attaching {} ({}) to python pid {pid}",
                    adapter.program, adapter.from
                );
                if let Some(py) = self.py_session(i) {
                    py.waits_for(Some(gate));
                }
                self.native_note(i, &line);
            }
            Err(e) => {
                let line = format!("rust debugger could not start: {e}");
                n.link = NLink::Failed(line.clone());
                self.native_say(i, &line, StatusKind::Error);
            }
        }
    }

    /// One event of app `i`'s native session.
    fn native_event(&mut self, i: usize, ev: DapEvent) {
        let out = self.native_out(i);
        match ev {
            DapEvent::Initialized => {
                let pid = self.native_pid(i);
                let Some(app) = self.debug_set.as_mut().and_then(|s| s.apps.get_mut(i)) else {
                    return;
                };
                let symbols_no = app
                    .native_arg
                    .as_ref()
                    .is_some_and(|a| a.symbols.as_deref() == Some("no"));
                let module = app
                    .native_arg
                    .as_ref()
                    .and_then(|a| a.modules.first().cloned())
                    .map(|m| {
                        Path::new(&m)
                            .file_name()
                            .map(|f| f.to_string_lossy().into_owned())
                            .unwrap_or(m)
                    });
                let Some(n) = app.native.as_mut() else { return };
                n.link = NLink::Attached;
                n.slot.state = DapState::Running;
                let session = n.slot.session.clone();
                let paths = self.native_breakpoint_paths(i);
                if let Some(s) = session {
                    for p in paths {
                        let specs = self.breakpoint_specs(&p);
                        let _ = s.set_breakpoints(p, specs);
                    }
                    s.configuration_done();
                }
                let line = format!(
                    "rust debugger attached to python pid {} - a breakpoint in a .rs file stops there",
                    pid.map_or_else(|| "?".into(), |p| p.to_string())
                );
                self.native_note(i, &line);
                self.set_status(
                    format!(
                        "{}: {line}",
                        self.debug_set
                            .as_ref()
                            .map_or("", |s| s.apps[i].cfg.app.as_str())
                    ),
                    StatusKind::Info,
                );
                if symbols_no {
                    self.native_symbols(i, module.as_deref().unwrap_or("the extension"));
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
                if let Some(s) = self.py_session(i) {
                    s.set_request_timeout(Some(FROZEN_WAIT));
                }
                if let Some(n) = self
                    .debug_set
                    .as_mut()
                    .and_then(|s| s.apps.get_mut(i))
                    .and_then(|a| a.native.as_mut())
                {
                    n.resumed = None;
                }
                let stop = DapEvent::Stopped {
                    reason,
                    thread_id,
                    file,
                    line,
                    description,
                    text,
                };
                if out {
                    self.apply_dap_event(stop);
                } else {
                    let front = self.debug_set.as_ref().map(|s| s.front);
                    if front != Some(i) && !self.debug_set_switch(i) {
                        // A dirty scratch kept the front: it stays stopped there.
                        if let Some(n) = self
                            .debug_set
                            .as_mut()
                            .and_then(|s| s.apps.get_mut(i))
                            .and_then(|a| a.native.as_mut())
                        {
                            n.slot.state = DapState::Stopped {
                                reason: StoppedReason::Other("native".into()),
                                thread_id,
                                file: None,
                                line: None,
                                exception: None,
                            };
                        }
                        return;
                    }
                    self.debug_set_side(Side::Native);
                    self.apply_dap_event(stop);
                }
                let name = self
                    .debug_set
                    .as_ref()
                    .map(|s| s.apps[i].cfg.app.clone())
                    .unwrap_or_default();
                self.native_note(i, FROZEN);
                self.set_status(
                    format!("{name} stopped in rust - {FROZEN} (F5 continues)"),
                    StatusKind::Info,
                );
            }
            DapEvent::Continued => {
                if let Some(s) = self.py_session(i) {
                    s.set_request_timeout(None);
                }
                if out {
                    self.apply_dap_event(DapEvent::Continued);
                    let now = self.debug_now();
                    if let Some(n) = self
                        .debug_set
                        .as_mut()
                        .and_then(|s| s.apps.get_mut(i))
                        .and_then(|a| a.native.as_mut())
                    {
                        n.resumed = Some(now);
                    }
                } else if let Some(n) = self
                    .debug_set
                    .as_mut()
                    .and_then(|s| s.apps.get_mut(i))
                    .and_then(|a| a.native.as_mut())
                {
                    n.slot.state = DapState::Running;
                }
            }
            DapEvent::Terminated
            | DapEvent::Exited(_)
            | DapEvent::Disconnected
            | DapEvent::ConnectFailed(_) => {
                let attached = self
                    .debug_set
                    .as_ref()
                    .and_then(|s| s.apps.get(i)?.native.as_ref())
                    .is_some_and(|n| matches!(n.link, NLink::Attached | NLink::Attaching));
                if !attached {
                    return;
                }
                self.native_detach(i);
                let line = "rust debugger ended (lldb-dap went away) - python debugging carries on; <leader> d m attaches it again".to_string();
                self.native_link(i, NLink::Failed(line.clone()));
                self.native_say(i, &line, StatusKind::Error);
            }
            DapEvent::StartFailed(why) => {
                let pid = self.native_pid(i).unwrap_or(0);
                self.native_detach(i);
                let line = format!(
                    "rust debugger could not attach to python pid {pid}: {} - python debugging carries on",
                    why.trim_start_matches("dap: ")
                );
                self.native_link(i, NLink::Failed(line.clone()));
                self.native_say(i, &line, StatusKind::Error);
            }
            DapEvent::AdapterMissing { adapter, .. } => {
                self.native_detach(i);
                let line = format!(
                    "rust debugger: {adapter} is not there any more - <leader> d m looks again"
                );
                self.native_link(i, NLink::Failed(line.clone()));
                self.native_say(i, &line, StatusKind::Error);
            }
            DapEvent::BreakpointsUpdated(bps) => {
                for b in bps.iter().filter(|b| !b.verified) {
                    let file = b
                        .file
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.native_note(
                        i,
                        &format!(
                            "rust: breakpoint {file}:{} pending - it resolves when the module loads",
                            b.line
                        ),
                    );
                }
            }
            DapEvent::BreakpointChanged(b) if b.verified => {
                let file = b
                    .file
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.native_note(i, &format!("rust: breakpoint {file}:{} resolved", b.line));
            }
            DapEvent::Module {
                name,
                path,
                symbols: Some(false),
            } => {
                let ours = self
                    .debug_set
                    .as_ref()
                    .and_then(|s| s.apps.get(i)?.native_arg.as_ref())
                    .is_some_and(|a| {
                        a.modules.iter().any(|m| {
                            Path::new(m)
                                .file_name()
                                .map(|f| f.to_string_lossy().into_owned())
                                == Some(name.clone())
                                || path.as_deref() == Some(m.as_str())
                        })
                    });
                if ours {
                    self.native_symbols(i, &name);
                }
            }
            DapEvent::ExceptionFilters(filters) if !out => {
                if let Some(n) = self
                    .debug_set
                    .as_mut()
                    .and_then(|s| s.apps.get_mut(i))
                    .and_then(|a| a.native.as_mut())
                {
                    n.slot.filters = filters;
                }
            }
            DapEvent::Capabilities { set_variable } if !out => {
                if let Some(n) = self
                    .debug_set
                    .as_mut()
                    .and_then(|s| s.apps.get_mut(i))
                    .and_then(|a| a.native.as_mut())
                {
                    n.slot.caps.set_variable = set_variable;
                }
            }
            DapEvent::Output { category, .. }
                if matches!(category.as_str(), "stdout" | "stderr") => {}
            ev if out => self.apply_dap_event(ev),
            _ => {}
        }
    }

    /// The "built without debug symbols" line for app `i`, once.
    fn native_symbols(&mut self, i: usize, module: &str) {
        let Some(n) = self
            .debug_set
            .as_mut()
            .and_then(|s| s.apps.get_mut(i))
            .and_then(|a| a.native.as_mut())
        else {
            return;
        };
        if n.said_symbols {
            return;
        }
        n.said_symbols = true;
        self.native_say(i, &native::no_symbols_line(module), StatusKind::Error);
    }

    /// App `i`'s native side let go: the Python side back out if it was
    /// in, the session disconnected (never terminating the program), the
    /// Python session's timeout cleared. Always before debugpy's.
    pub(crate) fn native_detach(&mut self, i: usize) {
        if self.native_out(i) {
            self.debug_set_side(Side::Python);
            // The disconnect resumes the program: its stop's marks go, as
            // a `continued` takes them (the real run showed `stopped at
            // line 30` left on the buffer).
            for buf in self.buffers.iter_mut() {
                buf.set_dap_exec_line(None);
                if buf
                    .status
                    .as_ref()
                    .is_some_and(|(s, _)| s.starts_with("stopped at line "))
                {
                    buf.status = None;
                }
            }
        }
        if let Some(s) = self.py_session(i) {
            s.set_request_timeout(None);
        }
        let Some(set) = self.debug_set.as_mut() else {
            return;
        };
        if let Some((who, run)) = set.install.as_ref()
            && *who == i
        {
            run.cancel();
        }
        let Some(n) = set.apps.get_mut(i).and_then(|a| a.native.as_mut()) else {
            return;
        };
        n.epoch += 1;
        n.events = None;
        n.check_rx = None;
        n.slot.state = DapState::Idle;
        n.link = NLink::Off;
        if let Some(s) = n.slot.session.take() {
            s.terminate();
        }
    }

    /// Every app's native side let go, as `native_detach_all`; the end
    /// gates of the ones not gone yet (each ends once its lldb-dap has
    /// disconnected - the process resumed and detached - and exited).
    pub(crate) fn native_let_go(&mut self) -> Vec<Arc<kludge_dap::EndGate>> {
        let gates: Vec<_> = self.debug_set.as_ref().map_or_else(Vec::new, |s| {
            s.apps
                .iter()
                .filter_map(|a| a.native.as_ref()?.gate.clone())
                .filter(|g| !g.is_ended())
                .collect()
        });
        self.native_detach_all();
        gates
    }

    /// Every app's native side let go (before their Python sides).
    pub(crate) fn native_detach_all(&mut self) {
        let n = self.debug_set.as_ref().map_or(0, |s| s.apps.len());
        for i in 0..n {
            self.native_detach(i);
        }
        if let Some(s) = self.debug_set.as_mut()
            && let Some((_, run)) = s.install.take()
        {
            run.cancel();
        }
    }

    /// The files whose breakpoints app `i`'s native side gets: native
    /// sources under one of its crates, else under the app's root, else
    /// (no crate known) any native source.
    fn native_breakpoint_paths(&self, i: usize) -> Vec<PathBuf> {
        self.breakpoints
            .keys()
            .filter(|p| native::is_native_source(p) && self.native_owners(p).contains(&i))
            .cloned()
            .collect()
    }

    /// The apps whose native side owns the native source `path`: those
    /// whose crate holds it, else those whose root holds it, else every
    /// app with a native side.
    pub(crate) fn native_owners(&self, path: &Path) -> Vec<usize> {
        let Some(set) = self.debug_set.as_ref() else {
            return Vec::new();
        };
        let with: Vec<usize> = (0..set.apps.len())
            .filter(|&i| set.apps[i].native.is_some())
            .collect();
        let by_crate: Vec<usize> = with
            .iter()
            .copied()
            .filter(|&i| {
                set.apps[i]
                    .native_arg
                    .as_ref()
                    .is_some_and(|a| a.crates.iter().any(|c| path.starts_with(c)))
            })
            .collect();
        if !by_crate.is_empty() {
            return by_crate;
        }
        let by_root: Vec<usize> = with
            .iter()
            .copied()
            .filter(|&i| path.starts_with(&set.apps[i].cfg.root))
            .collect();
        if !by_root.is_empty() {
            return by_root;
        }
        with
    }

    /// Where a native source's breakpoints go: each owning app's native
    /// session attached now (the flag: it is out, i.e. the front one).
    pub(crate) fn native_route(&self, path: &Path) -> Vec<(DapSession, bool)> {
        self.native_owners(path)
            .into_iter()
            .filter(|&i| {
                self.debug_set
                    .as_ref()
                    .and_then(|s| s.apps[i].native.as_ref())
                    .is_some_and(|n| n.link == NLink::Attached)
            })
            .filter_map(|i| self.native_session(i).map(|s| (s, self.native_out(i))))
            .collect()
    }

    /// `<leader> d h` in a set whose front app has a native side: the
    /// first press pauses Python; a second one while it still runs (busy
    /// inside the extension, where debugpy cannot stop it) pauses the
    /// native side. True when it handled the key.
    pub(crate) fn debug_native_pause(&mut self) -> bool {
        let Some(set) = self.debug_set.as_ref() else {
            return false;
        };
        let i = set.front;
        let attached = set.apps[i]
            .native
            .as_ref()
            .is_some_and(|n| n.link == NLink::Attached);
        if !attached || set.side != Side::Python || !matches!(self.dap_state, DapState::Running) {
            // Not running any more (Python's pause landed): the next
            // press starts over with Python.
            if let Some(s) = self.debug_set.as_mut() {
                s.pause_asked = false;
            }
            return false;
        }
        let asked = set.pause_asked;
        if asked {
            if let Some(s) = self.native_session(i) {
                s.pause();
            }
            if let Some(s) = self.debug_set.as_mut() {
                s.pause_asked = false;
            }
            self.set_status("dap: pausing rust...".into(), StatusKind::Info);
        } else {
            if let Some(s) = self.dap_session.as_ref() {
                s.pause();
            }
            if let Some(s) = self.debug_set.as_mut() {
                s.pause_asked = true;
            }
            self.set_status(
                "dap: pausing python... - <leader> d h again pauses rust (python inside the extension stops only when it returns)".into(),
                StatusKind::Info,
            );
        }
        true
    }

    /// The header's text after an app's word: `: rust` / `: python` for a
    /// stop when it has a native side, ` · native` (ASCII: `, native`)...
    pub(crate) fn native_header_tag(&self, i: usize) -> String {
        let Some(app) = self.debug_set.as_ref().and_then(|s| s.apps.get(i)) else {
            return String::new();
        };
        let Some(n) = app.native.as_ref() else {
            return String::new();
        };
        if matches!(self.native_state(i), Some(DapState::Stopped { .. })) {
            return ": rust".into();
        }
        let py_stopped = matches!(self.py_state(i), DapState::Stopped { .. });
        match (py_stopped, n.tag()) {
            (true, Some(_)) => ": python".into(),
            (false, Some(t)) => format!(" + {t}"),
            _ => String::new(),
        }
    }

    /// The word of app `i` when its native side has the process stopped.
    pub(crate) fn native_stopped(&self, i: usize) -> bool {
        matches!(self.native_state(i), Some(DapState::Stopped { .. }))
    }
}

/// The session's `PATH` (the child env over the process's).
fn kludge_dap_session_path(env: &[(String, String)]) -> String {
    match env.iter().rev().find(|(k, _)| k == "PATH") {
        Some((_, v)) if !v.is_empty() => v.clone(),
        _ => std::env::var("PATH").unwrap_or_default(),
    }
}

/// `debug_ready`'s `native` (Issei 7.4) as the set keeps it.
pub(crate) fn native_arg_of(v: &serde_json::Value) -> Option<NativeArg> {
    let n = v.get("native")?;
    if !n.is_object() {
        return None;
    }
    let strings = |k: &str| -> Vec<String> {
        n[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(NativeArg {
        python_pid: n["python_pid"].as_u64().and_then(|p| u32::try_from(p).ok()),
        crates: strings("crates"),
        modules: strings("modules"),
        symbols: n["symbols"].as_str().map(String::from),
    })
}
