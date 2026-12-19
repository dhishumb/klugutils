//! The supervisor: one tokio task that owns every child of a run.
//!
//! Start everything, wait for every service port and every task exit,
//! tear it all down on the first failure (or on `Stop`), and put the
//! `.env` files back. Every observable step is a [`RunEvent`] on the
//! channel the caller gave us; the supervisor never touches the UI.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nix::sys::signal::Signal;
use tokio::sync::{mpsc, oneshot};

use crate::{
    config::Config,
    db::{Backup, Db},
    model::{AppKind, AppRole, DebugKind, Mode},
};

use super::{
    AppLaunch, LaunchPlan, ReadyCheck, child, envwrite,
    lane::{LaneRx, LaneTx, Lossy, dropped_text, lane, lines_in},
    ports,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// What the UI (or the headless runner) is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEvent {
    Planned {
        apps: Vec<AppSummary>,
    },
    EnvWritten {
        app_id: String,
        backed_up: bool,
        /// What was done with the app's own file.
        policy: crate::model::EnvPolicy,
        /// Keys of the app's own file kept with their own value.
        kept: usize,
        /// The crashed run whose backup of this file was put back
        /// before it was written (the file was still as that run left
        /// it: nobody had run `issei restore`).
        restored_run: Option<i64>,
    },
    PreStarted {
        app_id: String,
    },
    PreDone {
        app_id: String,
        ok: bool,
    },
    Spawned {
        app_id: String,
        pid: u32,
    },
    Output {
        app_id: String,
        stream: Stream,
        line: String,
    },
    Ready {
        app_id: String,
    },
    /// A task finished with 0.
    Done {
        app_id: String,
    },
    Exited {
        app_id: String,
        code: Option<i32>,
        signal: Option<i32>,
    },
    Failed {
        app_id: String,
        reason: String,
    },
    /// The debugger of an app in debug mode listens: debugpy's port has
    /// a listener (seen with lsof, never connected to: debugpy serves
    /// one client, and a probe's connect would be it), node's inspector
    /// answers `/json/version`; an lldb app right after its spawn (its
    /// entry attaches by pid, `port` is none).
    DebugReady {
        app_id: String,
        adapter: DebugKind,
        port: Option<u16>,
        pid: u32,
        /// The app's project root and the dir it runs in.
        root: PathBuf,
        cwd: PathBuf,
        /// The launch.json that holds the app's attach entry (none when
        /// writing it failed).
        launch_json: Option<PathBuf>,
        /// That entry's name.
        config: String,
        /// The file the program starts in, when known (6.0.0): what an
        /// editor opens first.
        entry: Option<PathBuf>,
        /// A debugpy app that loads a Rust extension (7.4.0): the
        /// extension and the Python interpreter's pid, for a native
        /// debugger (lldb) to attach to beside debugpy.
        native: Option<super::native::DebugNative>,
    },
    /// The debugger did not listen within the ready timeout, or the app
    /// exited first; a `Failed` with the same reason (and the teardown)
    /// follows, except after a task that finished with 0.
    DebugFailed {
        app_id: String,
        adapter: DebugKind,
        port: Option<u16>,
        reason: String,
    },
    /// Every service is up, every task has finished and every debugger
    /// listens.
    AllReady,
    LaunchJsonWritten(PathBuf),
    Teardown {
        reason: String,
        culprits: Vec<String>,
    },
    Stopped {
        restored: usize,
        errors: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSummary {
    pub app_id: String,
    pub kind: AppKind,
    pub role: AppRole,
    pub port: Option<u16>,
    pub debug_port: Option<u16>,
    pub argv: Vec<String>,
    /// The Python venv the commands run in, when any.
    pub venv: Option<super::venv::Venv>,
    /// How the app runs in this launch.
    pub mode: Mode,
    /// The debug adapter that attaches to it (debug mode only).
    pub adapter: Option<DebugKind>,
}

pub enum Cmd {
    Launch(Box<(LaunchPlan, Config)>),
    Stop,
    Shutdown(oneshot::Sender<()>),
}

/// The caller's handle.
#[derive(Clone)]
pub struct Supervisor {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl Supervisor {
    /// Start a run with these settings (timeouts, debug options).
    pub fn launch(&self, plan: LaunchPlan, cfg: Config) {
        let _ = self.tx.send(Cmd::Launch(Box::new((plan, cfg))));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    /// Ask the supervisor to tear down and exit; resolves when done.
    pub fn shutdown(&self) -> oneshot::Receiver<()> {
        let (ack, rx) = oneshot::channel();
        let _ = self.tx.send(Cmd::Shutdown(ack));
        rx
    }
}

/// Where the supervisor's [`RunEvent`]s go: a [`super::lane`] (the TUI
/// and `issei launch`: a reader that falls behind loses output lines,
/// counted, never an event) or a plain channel (tests that read every
/// line).
pub trait RunSink: Send + Sync + 'static {
    fn send_event(&self, ev: RunEvent);
}

impl RunSink for mpsc::UnboundedSender<RunEvent> {
    fn send_event(&self, ev: RunEvent) {
        let _ = self.send(ev);
    }
}

impl RunSink for LaneTx<RunEvent> {
    fn send_event(&self, ev: RunEvent) {
        let _ = self.send(ev);
    }
}

impl Lossy for RunEvent {
    fn line(&self) -> Option<(&str, Stream, usize)> {
        match self {
            RunEvent::Output {
                app_id,
                stream,
                line,
            } => Some((app_id, *stream, line.len() + app_id.len())),
            _ => None,
        }
    }

    fn weight(&self) -> u64 {
        match self {
            RunEvent::Output { line, .. } => lines_in(line),
            _ => 1,
        }
    }

    fn dropped(app: &str, stream: Stream, n: u64) -> Self {
        RunEvent::Output {
            app_id: app.to_string(),
            stream,
            line: dropped_text(n),
        }
    }
}

/// Start the supervisor on the current runtime. `store_root` is where
/// its own store connection (for the run journal) opens.
pub fn spawn_supervisor(store_root: PathBuf, events: impl RunSink) -> Supervisor {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(rx, Box::new(events), store_root));
    Supervisor { tx }
}

/// Messages from the per-child tasks back to the supervisor.
enum Internal {
    Output(String, Stream, String),
    Ready(String),
    Timeout(String),
    Exited(String, Option<i32>, Option<i32>),
    /// The app's debugger listens; the Python interpreter's pid, when
    /// the app has a Rust extension and it was found.
    DebugReady(String, Option<u32>),
    /// The app's debugger did not listen; why.
    DebugTimeout(String, String),
    /// A task of an ordered run looks long-running (its port listens,
    /// or it is still running after the settle time); why, as words.
    Settled(String, String),
}

/// The apps' lines wait in a lane on their way to the supervisor too
/// (it does not read while a pre-step runs or a teardown waits).
impl Lossy for Internal {
    fn line(&self) -> Option<(&str, Stream, usize)> {
        match self {
            Internal::Output(app, stream, line) => Some((app, *stream, line.len() + app.len())),
            _ => None,
        }
    }

    fn weight(&self) -> u64 {
        match self {
            Internal::Output(_, _, line) => lines_in(line),
            _ => 1,
        }
    }

    fn dropped(app: &str, stream: Stream, n: u64) -> Self {
        Internal::Output(app.to_string(), stream, dropped_text(n))
    }
}

struct Proc {
    pid: u32,
    exited: bool,
}

struct Running {
    run_id: Option<i64>,
    cfg: Config,
    plan: LaunchPlan,
    backups: Vec<Backup>,
    procs: HashMap<String, Proc>,
    ready: Vec<String>,
    done: Vec<String>,
    all_ready_sent: bool,
    tearing_down: bool,
    /// The first output line per app that was Python failing to import
    /// a package: an exit after it is explained with the venv.
    import_errors: HashMap<String, String>,
    /// The run journal's store (pids are journaled at every spawn).
    db: Option<Db>,
    store_root: PathBuf,
    itx: LaneTx<Internal>,
    /// An ordered run's apps not started yet, and the one the next
    /// waits for.
    queue: VecDeque<AppLaunch>,
    waiting_on: Option<String>,
    /// Debugged apps whose debugger has not been seen listening yet.
    debug_pending: HashSet<String>,
    /// Tasks of an ordered run taken as started (services) because they
    /// kept running: [`promote`].
    promoted: HashSet<String>,
    /// The roots whose launch.json holds this run's entries.
    launch_json: HashSet<PathBuf>,
    launch_json_sent: bool,
    /// The Python interpreter's pid of each debugpy app with a Rust
    /// extension, once its debugger listens: `debug_ready`'s
    /// `native.python_pid` and the lldb entry's `pid`.
    native_pids: HashMap<String, u32>,
    /// Cleared at teardown: the probes of this run stop.
    live: Arc<AtomicBool>,
}

impl Running {
    fn app(&self, id: &str) -> Option<&AppLaunch> {
        self.plan.apps.iter().find(|a| a.app_id == id)
    }

    fn proc_exited(&self, id: &str) -> bool {
        self.procs.get(id).is_some_and(|p| p.exited)
    }
}

async fn run(
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: Box<dyn RunSink>,
    store_root: PathBuf,
) {
    let (itx, mut irx) = lane::<Internal>();
    let mut current: Option<Running> = None;
    let emit = |e: RunEvent| events.send_event(e);
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                None => {
                    if let Some(r) = current.take() {
                        teardown(r, "issei exited", Vec::new(), &store_root, &emit, &mut irx).await;
                    }
                    return;
                }
                Some(Cmd::Launch(boxed)) => {
                    let (plan, cfg) = *boxed;
                    if current.is_some() {
                        emit(RunEvent::Failed { app_id: String::new(), reason: "a run is already active".into() });
                        continue;
                    }
                    let r = start(plan, cfg, &store_root, &emit, &itx, &mut irx).await;
                    match r {
                        Ok(r) => current = Some(r),
                        Err(r) => {
                            // `start` already emitted the failure; tear down what it had.
                            teardown(*r, "start failed", Vec::new(), &store_root, &emit, &mut irx).await;
                        }
                    }
                }
                Some(Cmd::Stop) => {
                    if let Some(r) = current.take() {
                        teardown(r, "stopped", Vec::new(), &store_root, &emit, &mut irx).await;
                    }
                }
                Some(Cmd::Shutdown(ack)) => {
                    if let Some(r) = current.take() {
                        teardown(r, "issei exited", Vec::new(), &store_root, &emit, &mut irx).await;
                    }
                    let _ = ack.send(());
                    return;
                }
            },
            Some(ev) = irx.recv() => {
                let Some(r) = current.as_mut() else { continue };
                if let Some((reason, culprits)) = handle(r, ev, &emit) {
                    let r = current.take().unwrap();
                    teardown(r, &reason, culprits, &store_root, &emit, &mut irx).await;
                }
            }
        }
    }
}

/// Apply one internal event; `Some((reason, culprits))` means tear down.
fn handle(
    r: &mut Running,
    ev: Internal,
    emit: &(dyn Fn(RunEvent) + Sync),
) -> Option<(String, Vec<String>)> {
    match ev {
        Internal::Output(app_id, stream, line) => {
            if super::venv::is_import_error(&line) {
                r.import_errors
                    .entry(app_id.clone())
                    .or_insert_with(|| line.clone());
            }
            emit(RunEvent::Output {
                app_id,
                stream,
                line,
            });
            None
        }
        Internal::Ready(app_id) => {
            if !r.ready.contains(&app_id) {
                r.ready.push(app_id.clone());
                emit(RunEvent::Ready {
                    app_id: app_id.clone(),
                });
            }
            check_all_ready(r, emit);
            advance(r, &app_id, emit)
        }
        // A task taken as a service runs as long as it likes.
        Internal::Timeout(app_id) if r.promoted.contains(&app_id) => None,
        Internal::Timeout(app_id) => {
            emit(RunEvent::Failed {
                app_id: app_id.clone(),
                reason: "did not open its port in time".into(),
            });
            Some(("readiness timeout".into(), vec![app_id]))
        }
        Internal::DebugReady(app_id, python_pid) => {
            if !r.debug_pending.contains(&app_id) || r.proc_exited(&app_id) {
                return None;
            }
            r.debug_pending.remove(&app_id);
            if let Some(p) = python_pid {
                r.native_pids.insert(app_id.clone(), p);
            }
            let a = r.app(&app_id).cloned();
            if let Some(a) = &a {
                // The lldb entry's pid is known only now: launch.json
                // once more, before the event that names it (so a
                // reader of the file on `debug_ready` sees the pid).
                if a.native.is_some() {
                    write_launch_json(r, emit);
                }
                emit(debug_ready(r, a));
            }
            check_all_ready(r, emit);
            // A task that waits for its debugger cannot finish before a
            // client attaches: the next app must not wait for it.
            match a {
                Some(a) if a.debug_wait => promote(r, &app_id, "it waits for its debugger", emit),
                _ => None,
            }
        }
        Internal::Settled(app_id, why) => promote(r, &app_id, &why, emit),
        Internal::DebugTimeout(app_id, reason) => {
            if !r.debug_pending.remove(&app_id) || r.proc_exited(&app_id) {
                return None;
            }
            let a = r.app(&app_id).cloned();
            emit(RunEvent::DebugFailed {
                app_id: app_id.clone(),
                adapter: a
                    .as_ref()
                    .and_then(|a| a.adapter())
                    .unwrap_or(DebugKind::None),
                port: a.as_ref().and_then(|a| a.debug_port),
                reason: reason.clone(),
            });
            emit(RunEvent::Failed {
                app_id: app_id.clone(),
                reason,
            });
            Some(("debugger not listening".into(), vec![app_id]))
        }
        Internal::Exited(app_id, code, signal) => {
            if let Some(p) = r.procs.get_mut(&app_id) {
                p.exited = true;
            }
            emit(RunEvent::Exited {
                app_id: app_id.clone(),
                code,
                signal,
            });
            if r.tearing_down {
                return None;
            }
            let app = r.app(&app_id).cloned();
            let hint = match (&app, r.import_errors.get(&app_id)) {
                (Some(a), Some(line)) => import_hint(a, line),
                _ => String::new(),
            };
            let ok_task =
                app.as_ref().map(|a| a.ready) == Some(ReadyCheck::Exit0) && code == Some(0);
            let reason = match app.as_ref().map(|a| a.ready) {
                Some(ReadyCheck::Exit0) if ok_task => {
                    "finished before its debugger was seen listening".to_string()
                }
                Some(ReadyCheck::Exit0) => format!("exited with {}{hint}", describe(code, signal)),
                _ => format!("service exited ({}){hint}", describe(code, signal)),
            };
            // The debugger never listened: say so first.
            if r.debug_pending.remove(&app_id) {
                emit(RunEvent::DebugFailed {
                    app_id: app_id.clone(),
                    adapter: app
                        .as_ref()
                        .and_then(|a| a.adapter())
                        .unwrap_or(DebugKind::None),
                    port: app.as_ref().and_then(|a| a.debug_port),
                    reason: reason.clone(),
                });
            }
            match app.map(|a| a.ready) {
                Some(ReadyCheck::Exit0) if ok_task => {
                    r.done.push(app_id.clone());
                    emit(RunEvent::Done {
                        app_id: app_id.clone(),
                    });
                    check_all_ready(r, emit);
                    advance(r, &app_id, emit)
                }
                Some(ReadyCheck::Exit0) => {
                    emit(RunEvent::Failed {
                        app_id: app_id.clone(),
                        reason,
                    });
                    Some(("task failed".into(), vec![app_id]))
                }
                _ => {
                    emit(RunEvent::Failed {
                        app_id: app_id.clone(),
                        reason,
                    });
                    Some(("service exited".into(), vec![app_id]))
                }
            }
        }
    }
}

/// An ordered run: `app_id` is up or done, so start the next app if it
/// was the one waited for. A spawn that fails tears the run down.
fn advance(
    r: &mut Running,
    app_id: &str,
    emit: &(dyn Fn(RunEvent) + Sync),
) -> Option<(String, Vec<String>)> {
    if !r.plan.ordered || r.waiting_on.as_deref() != Some(app_id) {
        return None;
    }
    r.waiting_on = None;
    let next = r.queue.pop_front()?;
    if let Err(reason) = spawn_one(r, &next, emit) {
        emit(RunEvent::Failed {
            app_id: next.app_id.clone(),
            reason,
        });
        return Some(("spawn failed".into(), vec![next.app_id]));
    }
    r.waiting_on = Some(next.app_id.clone());
    after_spawn(r, &[next.app_id], emit);
    None
}

/// An ordered run waits for `app_id`, a task, to finish; it is plainly
/// long-running (`why`), so it is taken as started: one line says so,
/// it is `up`, and the next app starts. Its exit is then read as a
/// task's (0: `done`; else the run fails, as for a task). Nothing for
/// an app that is not waited for, has exited, or is not a task.
fn promote(
    r: &mut Running,
    app_id: &str,
    why: &str,
    emit: &(dyn Fn(RunEvent) + Sync),
) -> Option<(String, Vec<String>)> {
    let a = r.app(app_id).cloned()?;
    if !r.plan.ordered
        || a.ready != ReadyCheck::Exit0
        || r.waiting_on.as_deref() != Some(app_id)
        || r.proc_exited(app_id)
        || r.done.iter().any(|d| d == app_id)
        || !r.promoted.insert(app_id.to_string())
    {
        return None;
    }
    let bare = app_id
        .strip_prefix(&format!("{}/", a.project_slug))
        .unwrap_or(app_id);
    emit(RunEvent::Output {
        app_id: String::new(),
        stream: Stream::Stdout,
        line: format!(
            "{app_id}: {why}; treating it as a service (set its role with issei app set {} {bare} --role service)",
            a.project_slug
        ),
    });
    if !r.ready.iter().any(|x| x == app_id) {
        r.ready.push(app_id.to_string());
        emit(RunEvent::Ready {
            app_id: app_id.to_string(),
        });
    }
    check_all_ready(r, emit);
    advance(r, app_id, emit)
}

/// The `debug_ready` event of `a`.
fn debug_ready(r: &Running, a: &AppLaunch) -> RunEvent {
    RunEvent::DebugReady {
        app_id: a.app_id.clone(),
        adapter: a.adapter().unwrap_or(DebugKind::None),
        port: if a.debug_kind == DebugKind::Lldb {
            None
        } else {
            a.debug_port
        },
        pid: r.procs.get(&a.app_id).map(|p| p.pid).unwrap_or(0),
        root: a.root.clone(),
        cwd: a.cwd.clone(),
        launch_json: r
            .launch_json
            .contains(&a.root)
            .then(|| a.root.join(".vscode/launch.json")),
        config: crate::debug::launch_json::config_name(&a.app_id, r.plan.env_name()),
        entry: a.entry.clone(),
        native: a.native.clone().map(|native| super::native::DebugNative {
            python_pid: r.native_pids.get(&a.app_id).copied(),
            native,
        }),
    }
}

/// Why Python could not import a package, as the tail of a failure's
/// reason: the venv the app ran in (or none), the `python` its PATH
/// resolves to, and the setting that points it elsewhere.
fn import_hint(a: &AppLaunch, line: &str) -> String {
    let path = a.path();
    let python = ["python", "python3"]
        .into_iter()
        .find_map(|p| which::which_in(p, path.as_ref(), &a.cwd).ok())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "nothing on PATH".into());
    let venv = match &a.venv {
        Some(v) => format!(
            "venv {} ({}{})",
            v.path.display(),
            v.source_text(),
            if v.how == super::venv::How::Activate {
                ", via bin/activate"
            } else {
                ""
            }
        ),
        None => "no venv".into(),
    };
    let app = a
        .app_id
        .strip_prefix(&format!("{}/", a.project_slug))
        .unwrap_or(&a.app_id);
    format!(
        "; python could not import a package ({}): {venv}; python resolves to {python}; install into that venv (uv sync, or pip install into it) or name the right one: issei app set {} {app} --venv <path> (pyproject: [tool.issei] venv = \"<path>\")",
        line.trim(),
        a.project_slug
    )
}

fn describe(code: Option<i32>, signal: Option<i32>) -> String {
    match (code, signal) {
        (Some(c), _) => format!("code {c}"),
        (None, Some(s)) => format!("signal {s}"),
        _ => "unknown status".into(),
    }
}

fn check_all_ready(r: &mut Running, emit: &(dyn Fn(RunEvent) + Sync)) {
    if r.all_ready_sent {
        return;
    }
    let all = r.plan.apps.iter().all(|a| match a.ready {
        ReadyCheck::Tcp(_) => r.ready.contains(&a.app_id),
        // A task taken as a service ([`promote`]) is up.
        ReadyCheck::Exit0 => r.done.contains(&a.app_id) || r.promoted.contains(&a.app_id),
    });
    // Every debugger listens too: `all_up` comes after each `debug_ready`.
    if all && r.debug_pending.is_empty() {
        r.all_ready_sent = true;
        emit(RunEvent::AllReady);
    }
}

/// Journal, write env files, run pre-steps, spawn everything. On a
/// failure the partially built `Running` comes back as `Err` so the
/// caller tears it down.
async fn start(
    plan: LaunchPlan,
    cfg: Config,
    store_root: &Path,
    emit: &(dyn Fn(RunEvent) + Sync),
    itx: &LaneTx<Internal>,
    irx: &mut LaneRx<Internal>,
) -> Result<Running, Box<Running>> {
    emit(RunEvent::Planned {
        apps: plan
            .apps
            .iter()
            .map(|a| AppSummary {
                app_id: a.app_id.clone(),
                kind: a.kind,
                role: a.role,
                port: a.port,
                debug_port: a.debug_port,
                argv: a.argv.clone(),
                venv: a.venv.clone(),
                mode: a.mode,
                adapter: a.adapter(),
            })
            .collect(),
    });
    let db = Db::open(store_root).ok();
    let run_id = db
        .as_ref()
        .and_then(|db| db.run_start(plan.project_id, plan.env, plan.mode).ok());
    let mut r = Running {
        run_id,
        cfg,
        plan,
        backups: Vec::new(),
        procs: HashMap::new(),
        ready: Vec::new(),
        done: Vec::new(),
        all_ready_sent: false,
        tearing_down: false,
        import_errors: HashMap::new(),
        db: None,
        store_root: store_root.to_path_buf(),
        itx: itx.clone(),
        queue: VecDeque::new(),
        waiting_on: None,
        debug_pending: HashSet::new(),
        promoted: HashSet::new(),
        launch_json: HashSet::new(),
        launch_json_sent: false,
        native_pids: HashMap::new(),
        live: Arc::new(AtomicBool::new(true)),
    };

    // 1. Env files (journal first).
    for a in &r.plan.apps {
        // Two apps sharing a target get one backup.
        if r.backups.iter().any(|b| b.target == a.env_target) {
            continue;
        }
        // A backup already beside the file is never written over: the
        // journal says whose it is. A crashed run's original goes
        // back first; a live run's, or one nobody claims, stops the
        // launch with both files as they are.
        let bak = envwrite::backup_path(&a.env_target);
        let mut restored_run = None;
        if bak.exists() && a.env_target.exists() {
            let held = db
                .as_ref()
                .map(|db| envwrite::held_by(db, &a.env_target))
                .unwrap_or(envwrite::Held::Unknown);
            match &held {
                envwrite::Held::Crashed {
                    run_id: left,
                    backup,
                } => match envwrite::restore_file(backup) {
                    envwrite::Outcome::PutBack => {
                        if let Some(db) = &db {
                            let _ = db.run_drop_backup(*left, &a.env_target);
                        }
                        restored_run = Some(*left);
                    }
                    other => {
                        let why = other
                            .error(backup)
                            .unwrap_or_else(|| other.as_str().to_string());
                        emit(RunEvent::Failed {
                            app_id: a.app_id.clone(),
                            reason: format!("{}: {why}", held.refusal(&a.env_target)),
                        });
                        return Err(Box::new(r));
                    }
                },
                _ => {
                    emit(RunEvent::Failed {
                        app_id: a.app_id.clone(),
                        reason: held.refusal(&a.env_target),
                    });
                    return Err(Box::new(r));
                }
            }
        }
        let planned = Backup {
            target: a.env_target.clone(),
            backup: (a.env_target.exists() || bak.exists()).then_some(bak),
            written: Some(envwrite::fingerprint(a.env_text.as_bytes())),
            last_error: None,
        };
        if let (Some(db), Some(id)) = (&db, run_id) {
            let _ = db.run_add_backup(id, &planned);
        }
        match envwrite::write_with_backup(&a.env_target, &a.env_text) {
            Ok(b) => {
                emit(RunEvent::EnvWritten {
                    app_id: a.app_id.clone(),
                    backed_up: b.backup.is_some(),
                    policy: a.env_policy,
                    kept: a.env_kept,
                    restored_run,
                });
                r.backups.push(b);
            }
            Err(e) => {
                emit(RunEvent::Failed {
                    app_id: a.app_id.clone(),
                    reason: format!("write {}: {e}", a.env_target.display()),
                });
                return Err(Box::new(r));
            }
        }
    }

    // 2. Pre-steps, one at a time.
    let cfg = r.cfg.clone();
    let build_timeout = Duration::from_secs(cfg.timeouts.build_secs.max(1));
    for a in r.plan.apps.clone() {
        let Some(pre) = &a.pre else { continue };
        emit(RunEvent::PreStarted {
            app_id: a.app_id.clone(),
        });
        let ok = run_pre(&a, pre, build_timeout, itx).await;
        emit(RunEvent::PreDone {
            app_id: a.app_id.clone(),
            ok,
        });
        if !ok {
            emit(RunEvent::Failed {
                app_id: a.app_id.clone(),
                reason: "pre-step failed".into(),
            });
            return Err(Box::new(r));
        }
        // Drain output produced by the pre-step so it reaches the UI in order.
        while let Some(ev) = irx.try_recv() {
            if let Internal::Output(id, s, l) = ev {
                emit(RunEvent::Output {
                    app_id: id,
                    stream: s,
                    line: l,
                });
            }
        }
    }

    // 3. Spawn: everything at once, or (a run profile) the first app,
    // the next once it is up or done.
    r.db = db;
    let apps = r.plan.apps.clone();
    let now: Vec<AppLaunch> = if r.plan.ordered {
        let mut q: VecDeque<AppLaunch> = apps.into_iter().collect();
        let first = q.pop_front();
        r.queue = q;
        first.into_iter().collect()
    } else {
        apps
    };
    for a in &now {
        if let Err(reason) = spawn_one(&mut r, a, emit) {
            emit(RunEvent::Failed {
                app_id: a.app_id.clone(),
                reason,
            });
            return Err(Box::new(r));
        }
        if r.plan.ordered {
            r.waiting_on = Some(a.app_id.clone());
        }
    }
    // 4. Debug: attach configs now that the pids are known.
    let ids: Vec<String> = now.iter().map(|a| a.app_id.clone()).collect();
    after_spawn(&mut r, &ids, emit);
    Ok(r)
}

/// Start one app: spawn, journal its pid, read its output, wait for
/// it, probe its port and its debugger.
fn spawn_one(
    r: &mut Running,
    a: &AppLaunch,
    emit: &(dyn Fn(RunEvent) + Sync),
) -> Result<(), String> {
    let cfg = &r.cfg;
    let ready_timeout = Duration::from_secs(cfg.timeouts.ready_secs.max(1));
    let task_timeout =
        (cfg.timeouts.task_secs > 0).then(|| Duration::from_secs(cfg.timeouts.task_secs));
    let interval = Duration::from_millis(cfg.timeouts.probe_interval_ms.max(20));
    let itx = r.itx.clone();
    let (set, unset) = a.spawn_env();
    let mut ch = child::spawn(&a.exec_argv(&a.argv), &a.cwd, &set, &unset)
        .map_err(|e| format!("spawn: {e}"))?;
    let pid = ch.id().unwrap_or(0);
    if let (Some(db), Some(id)) = (&r.db, r.run_id) {
        let _ = db.run_add_pid(
            id,
            &crate::db::OpenPid {
                app_id: a.app_id.clone(),
                pid,
                program: a.argv.first().cloned().unwrap_or_default(),
            },
        );
    }
    emit(RunEvent::Spawned {
        app_id: a.app_id.clone(),
        pid,
    });
    r.procs
        .insert(a.app_id.clone(), Proc { pid, exited: false });
    let out_reader = ch.stdout.take().map(|out| {
        let (tx, id) = (itx.clone(), a.app_id.clone());
        tokio::spawn(async move {
            child::read_lines(out, |l| {
                let _ = tx.send(Internal::Output(id.clone(), Stream::Stdout, l));
            })
            .await;
        })
    });
    let err_reader = ch.stderr.take().map(|err| {
        let (tx, id) = (itx.clone(), a.app_id.clone());
        tokio::spawn(async move {
            child::read_lines(err, |l| {
                let _ = tx.send(Internal::Output(id.clone(), Stream::Stderr, l));
            })
            .await;
        })
    });
    // Waiter. An app waiting for its debugger has no deadline.
    {
        let (tx, id) = (itx.clone(), a.app_id.clone());
        let deadline = match a.ready {
            ReadyCheck::Exit0 if !a.debug_wait => task_timeout,
            _ => None,
        };
        tokio::spawn(async move {
            let wait = ch.wait();
            let status = match deadline {
                Some(d) => match tokio::time::timeout(d, wait).await {
                    Ok(s) => s,
                    Err(_) => {
                        let _ = tx.send(Internal::Timeout(id.clone()));
                        // Keep reaping so no zombie is left.
                        ch.wait().await
                    }
                },
                None => wait.await,
            };
            use std::os::unix::process::ExitStatusExt;
            let (code, signal) = match status {
                Ok(s) => (s.code(), s.signal()),
                Err(_) => (None, None),
            };
            // The last lines first, so an exit is explained
            // by what was printed before it (a traceback);
            // briefly, since a grandchild may hold the pipes.
            let drain = async {
                if let Some(t) = out_reader {
                    let _ = t.await;
                }
                if let Some(t) = err_reader {
                    let _ = t.await;
                }
            };
            let _ = tokio::time::timeout(Duration::from_millis(500), drain).await;
            let _ = tx.send(Internal::Exited(id, code, signal));
        });
    }
    // A task an ordered run waits for that does not end: its port
    // listening (when it has one) or the settle time passed with no
    // exit says it is long-running ([`promote`]). Never in test mode,
    // where every app is a task meant to finish.
    let settle = Duration::from_secs(cfg.timeouts.task_settle_secs);
    if r.plan.ordered && a.ready == ReadyCheck::Exit0 && a.mode != Mode::Test && !settle.is_zero() {
        let (tx, id, live, port) = (itx.clone(), a.app_id.clone(), r.live.clone(), a.port);
        tokio::spawn(async move {
            let why = match port.filter(|p| *p > 0) {
                Some(p) => match ports::probe_while(p, Some(settle), interval, &live).await {
                    Some(true) => format!("listens on its port {p}"),
                    Some(false) => format!("still running after {}s", settle.as_secs()),
                    None => return,
                },
                None => {
                    tokio::time::sleep(settle).await;
                    format!("still running after {}s", settle.as_secs())
                }
            };
            if live.load(Ordering::SeqCst) {
                let _ = tx.send(Internal::Settled(id, why));
            }
        });
    }
    // Readiness probe: no deadline for an app that waits for its
    // debugger (its port opens once one attaches).
    if let ReadyCheck::Tcp(port) = a.ready {
        let (tx, id, live) = (itx.clone(), a.app_id.clone(), r.live.clone());
        let deadline = (!a.debug_wait).then_some(ready_timeout);
        tokio::spawn(async move {
            match ports::probe_while(port, deadline, interval, &live).await {
                Some(true) => {
                    let _ = tx.send(Internal::Ready(id));
                }
                Some(false) => {
                    let _ = tx.send(Internal::Timeout(id));
                }
                None => {}
            }
        });
    }
    // The debugger's probe (lldb's ready is sent after launch.json).
    if let Some(adapter) = a.adapter() {
        r.debug_pending.insert(a.app_id.clone());
        let (tx, id, live) = (itx.clone(), a.app_id.clone(), r.live.clone());
        let late = format!(
            "its debugger did not listen within {}s",
            ready_timeout.as_secs()
        );
        match (adapter, a.debug_port) {
            (DebugKind::Lldb, _) | (DebugKind::None, _) => {}
            (_, None) => {
                let _ = tx.send(Internal::DebugTimeout(
                    id,
                    "no debug port was allocated, so its debugger cannot listen".into(),
                ));
            }
            (DebugKind::Debugpy, Some(port)) => {
                let interval = interval.max(Duration::from_millis(200));
                let native = a.native.is_some();
                tokio::spawn(async move {
                    let start = tokio::time::Instant::now();
                    loop {
                        if !live.load(Ordering::SeqCst) {
                            return;
                        }
                        match ports::debugpy_listening(port, pid).await {
                            Ok(true) => {
                                // `pid` leads the group: `uv`, or a
                                // shell until its exec; lldb wants the
                                // interpreter itself.
                                let python = if native {
                                    super::native::find_python_pid(pid).await
                                } else {
                                    None
                                };
                                let _ = tx.send(Internal::DebugReady(id, python));
                                return;
                            }
                            Ok(false) => {}
                            Err(e) => {
                                let _ = tx.send(Internal::DebugTimeout(
                                    id,
                                    format!("cannot see its debugger's port {port}: lsof: {e}"),
                                ));
                                return;
                            }
                        }
                        if start.elapsed() >= ready_timeout {
                            let _ = tx.send(Internal::DebugTimeout(id, late));
                            return;
                        }
                        tokio::time::sleep(interval).await;
                    }
                });
            }
            (DebugKind::Node, Some(port)) => {
                tokio::spawn(async move {
                    let start = tokio::time::Instant::now();
                    loop {
                        if !live.load(Ordering::SeqCst) {
                            return;
                        }
                        if ports::inspector_answers(port, interval.max(Duration::from_millis(200)))
                            .await
                        {
                            let _ = tx.send(Internal::DebugReady(id, None));
                            return;
                        }
                        if start.elapsed() >= ready_timeout {
                            let _ = tx.send(Internal::DebugTimeout(id, late));
                            return;
                        }
                        tokio::time::sleep(interval).await;
                    }
                });
            }
        }
    }
    Ok(())
}

/// After `ids` were spawned: the launch.json entries of every debugged
/// app (rewritten with the pids known so far; `launch_json` once), then
/// lldb's `debug_ready` (it attaches by pid, so it is ready now).
fn after_spawn(r: &mut Running, ids: &[String], emit: &(dyn Fn(RunEvent) + Sync)) {
    let debugged: Vec<AppLaunch> = ids
        .iter()
        .filter_map(|id| r.app(id))
        .filter(|a| a.mode == Mode::Debug)
        .cloned()
        .collect();
    if debugged.is_empty() {
        return;
    }
    write_launch_json(r, emit);
    for a in debugged {
        if a.adapter() == Some(DebugKind::Lldb) && r.debug_pending.remove(&a.app_id) {
            emit(debug_ready(r, &a));
        }
    }
    check_all_ready(r, emit);
}

/// Write the run's launch.json entries with the pids known so far (the
/// groups', and the Python interpreters' of apps with a Rust
/// extension); `launch_json` the first time.
fn write_launch_json(r: &mut Running, emit: &(dyn Fn(RunEvent) + Sync)) {
    let pids: HashMap<String, u32> = r.procs.iter().map(|(k, v)| (k.clone(), v.pid)).collect();
    match crate::debug::launch_json::write(
        &r.plan,
        &pids,
        &r.native_pids,
        &r.store_root,
        r.cfg.rust_launch_fallback,
    ) {
        Ok(path) => {
            for a in &r.plan.apps {
                if a.mode == Mode::Debug {
                    r.launch_json.insert(a.root.clone());
                }
            }
            if !r.launch_json_sent {
                r.launch_json_sent = true;
                emit(RunEvent::LaunchJsonWritten(path));
            }
        }
        Err(e) => emit(RunEvent::Output {
            app_id: String::new(),
            stream: Stream::Stderr,
            line: format!("launch.json: {e}"),
        }),
    }
}

async fn run_pre(a: &AppLaunch, pre: &[String], timeout: Duration, itx: &LaneTx<Internal>) -> bool {
    let (set, unset) = a.spawn_env();
    let mut ch = match child::spawn(&a.exec_argv(pre), &a.cwd, &set, &unset) {
        Ok(c) => c,
        Err(e) => {
            let _ = itx.send(Internal::Output(
                a.app_id.clone(),
                Stream::Stderr,
                format!("pre: {e}"),
            ));
            return false;
        }
    };
    let pid = ch.id().unwrap_or(0);
    let out = ch.stdout.take();
    let err = ch.stderr.take();
    let (t1, id1) = (itx.clone(), a.app_id.clone());
    let (t2, id2) = (itx.clone(), a.app_id.clone());
    let readers = async {
        tokio::join!(
            async {
                if let Some(o) = out {
                    child::read_lines(o, |l| {
                        let _ = t1.send(Internal::Output(id1.clone(), Stream::Stdout, l));
                    })
                    .await;
                }
            },
            async {
                if let Some(e) = err {
                    child::read_lines(e, |l| {
                        let _ = t2.send(Internal::Output(id2.clone(), Stream::Stderr, l));
                    })
                    .await;
                }
            }
        );
    };
    match tokio::time::timeout(timeout, async {
        let (status, _) = tokio::join!(ch.wait(), readers);
        status
    })
    .await
    {
        Ok(Ok(s)) => s.success(),
        Ok(Err(_)) => false,
        Err(_) => {
            child::signal_group(pid, Signal::SIGKILL);
            let _ = ch.wait().await;
            let _ = itx.send(Internal::Output(
                a.app_id.clone(),
                Stream::Stderr,
                format!("pre-step timed out after {}s", timeout.as_secs()),
            ));
            false
        }
    }
}

/// After the apps' groups are gone: debugpy's adapter for a debugged
/// app's port, which `python -m debugpy --listen` detaches into a
/// session of its own, outlives the group while an editor stays
/// connected, keeping the port (the next debug run then moves to
/// another, and adapters pile up). The app it served is gone, so it
/// is stopped: SIGTERM, then SIGKILL after a second. Only a process
/// whose command line is debugpy's `--for-server` adapter with
/// `--port <that port>` (`ports::debugpy_adapters`).
async fn stop_debugpy_adapters(plan: &LaunchPlan, emit: &(dyn Fn(RunEvent) + Sync)) {
    for a in &plan.apps {
        let (Mode::Debug, DebugKind::Debugpy, Some(port)) = (a.mode, a.debug_kind, a.debug_port)
        else {
            continue;
        };
        let Ok(pids) = ports::debugpy_adapters(port).await else {
            continue;
        };
        if pids.is_empty() {
            continue;
        }
        for pid in &pids {
            let _ =
                nix::sys::signal::kill(nix::unistd::Pid::from_raw(*pid as i32), Signal::SIGTERM);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let mut left = pids.clone();
        while !left.is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
            left.retain(|p| child::process_exists(*p));
        }
        for pid in &left {
            let _ =
                nix::sys::signal::kill(nix::unistd::Pid::from_raw(*pid as i32), Signal::SIGKILL);
        }
        tracing::info!(app = %a.app_id, port, ?pids, "stopped debugpy's adapter left on the debug port");
        emit(RunEvent::Output {
            app_id: a.app_id.clone(),
            stream: Stream::Stderr,
            line: format!(
                "issei: stopped debugpy's adapter still holding port {port} (an editor stayed connected)"
            ),
        });
    }
}

async fn teardown(
    mut r: Running,
    reason: &str,
    culprits: Vec<String>,
    store_root: &Path,
    emit: &(dyn Fn(RunEvent) + Sync),
    irx: &mut LaneRx<Internal>,
) {
    r.tearing_down = true;
    r.live.store(false, Ordering::SeqCst);
    emit(RunEvent::Teardown {
        reason: reason.into(),
        culprits,
    });
    // SIGTERM every live group.
    for p in r.procs.values() {
        if !p.exited {
            child::signal_group(p.pid, Signal::SIGTERM);
        }
    }
    let grace = Duration::from_secs(r.cfg.timeouts.term_grace_secs.max(1));
    let deadline = tokio::time::Instant::now() + grace;
    loop {
        // Consume exits (and output) while waiting.
        while let Some(ev) = irx.try_recv() {
            match ev {
                Internal::Exited(id, code, signal) => {
                    if let Some(p) = r.procs.get_mut(&id) {
                        p.exited = true;
                    }
                    emit(RunEvent::Exited {
                        app_id: id,
                        code,
                        signal,
                    });
                }
                Internal::Output(id, s, l) => emit(RunEvent::Output {
                    app_id: id,
                    stream: s,
                    line: l,
                }),
                _ => {}
            }
        }
        let live: Vec<u32> = r
            .procs
            .values()
            .filter(|p| !p.exited || child::group_alive(p.pid))
            .map(|p| p.pid)
            .collect();
        if live.is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            for pid in live {
                child::signal_group(pid, Signal::SIGKILL);
            }
            // Give the waiters a moment to report.
            tokio::time::sleep(Duration::from_millis(200)).await;
            while let Some(ev) = irx.try_recv() {
                if let Internal::Exited(id, code, signal) = ev {
                    if let Some(p) = r.procs.get_mut(&id) {
                        p.exited = true;
                    }
                    emit(RunEvent::Exited {
                        app_id: id,
                        code,
                        signal,
                    });
                }
            }
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop_debugpy_adapters(&r.plan, emit).await;
    // Restore env files.
    let mut restored = 0;
    let mut errors = Vec::new();
    for b in &r.backups {
        match envwrite::restore(b) {
            Ok(_) => restored += 1,
            Err(e) => errors.push(format!("{}: {e}", b.target.display())),
        }
    }
    if let Some(id) = r.run_id
        && let Ok(db) = Db::open(store_root)
    {
        let outcome = if errors.is_empty() {
            reason.to_string()
        } else {
            format!("{reason} (restore errors)")
        };
        let _ = db.run_end(id, &outcome);
    }
    emit(RunEvent::Stopped { restored, errors });
}
