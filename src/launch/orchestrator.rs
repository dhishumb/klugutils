//! The supervisor: one tokio task that owns every child of a run.
//!
//! Start everything, wait for every service port and every task exit,
//! tear it all down on the first failure (or on `Stop`), and put the
//! `.env` files back. Every observable step is a [`RunEvent`] on the
//! channel the caller gave us; the supervisor never touches the UI.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use nix::sys::signal::Signal;
use tokio::sync::{mpsc, oneshot};

use crate::{
    config::Config,
    db::{Backup, Db},
    model::{AppKind, AppRole},
};

use super::{AppLaunch, LaunchPlan, ReadyCheck, child, envwrite, ports};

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
    /// Every service is up and every task has finished.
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

/// Start the supervisor on the current runtime. `store_root` is where
/// its own store connection (for the run journal) opens.
pub fn spawn_supervisor(
    store_root: PathBuf,
    events: mpsc::UnboundedSender<RunEvent>,
) -> Supervisor {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(rx, events, store_root));
    Supervisor { tx }
}

/// Messages from the per-child tasks back to the supervisor.
enum Internal {
    Output(String, Stream, String),
    Ready(String),
    Timeout(String),
    Exited(String, Option<i32>, Option<i32>),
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
}

async fn run(
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: mpsc::UnboundedSender<RunEvent>,
    store_root: PathBuf,
) {
    let (itx, mut irx) = mpsc::unbounded_channel::<Internal>();
    let mut current: Option<Running> = None;
    let emit = |e: RunEvent| {
        let _ = events.send(e);
    };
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
                emit(RunEvent::Ready { app_id });
            }
            check_all_ready(r, emit);
            None
        }
        Internal::Timeout(app_id) => {
            emit(RunEvent::Failed {
                app_id: app_id.clone(),
                reason: "did not open its port in time".into(),
            });
            Some(("readiness timeout".into(), vec![app_id]))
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
            let app = r.plan.apps.iter().find(|a| a.app_id == app_id);
            let hint = match (app, r.import_errors.get(&app_id)) {
                (Some(a), Some(line)) => import_hint(a, line),
                _ => String::new(),
            };
            match app.map(|a| a.ready) {
                Some(ReadyCheck::Exit0) if code == Some(0) => {
                    r.done.push(app_id);
                    check_all_ready(r, emit);
                    None
                }
                Some(ReadyCheck::Exit0) => {
                    emit(RunEvent::Failed {
                        app_id: app_id.clone(),
                        reason: format!("exited with {}{hint}", describe(code, signal)),
                    });
                    Some(("task failed".into(), vec![app_id]))
                }
                _ => {
                    emit(RunEvent::Failed {
                        app_id: app_id.clone(),
                        reason: format!("service exited ({}){hint}", describe(code, signal)),
                    });
                    Some(("service exited".into(), vec![app_id]))
                }
            }
        }
    }
}

/// Why Python could not import a package, as the tail of a failure's
/// reason: the venv the app ran in (or none), the `python` its PATH
/// resolves to, and the setting that points it elsewhere.
fn import_hint(a: &AppLaunch, line: &str) -> String {
    let path = a
        .env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("PATH").ok());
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
        ReadyCheck::Exit0 => r.done.contains(&a.app_id),
    });
    if all {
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
    itx: &mpsc::UnboundedSender<Internal>,
    irx: &mut mpsc::UnboundedReceiver<Internal>,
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
        while let Ok(ev) = irx.try_recv() {
            if let Internal::Output(id, s, l) = ev {
                emit(RunEvent::Output {
                    app_id: id,
                    stream: s,
                    line: l,
                });
            }
        }
    }

    // 3. Spawn everything.
    let ready_timeout = Duration::from_secs(cfg.timeouts.ready_secs.max(1));
    let task_timeout =
        (cfg.timeouts.task_secs > 0).then(|| Duration::from_secs(cfg.timeouts.task_secs));
    let interval = Duration::from_millis(cfg.timeouts.probe_interval_ms.max(20));
    for a in r.plan.apps.clone() {
        match child::spawn(&a.exec_argv(&a.argv), &a.cwd, &a.env, &a.env_unset) {
            Ok(mut ch) => {
                let pid = ch.id().unwrap_or(0);
                if let (Some(db), Some(id)) = (&db, run_id) {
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
                // Waiter.
                {
                    let (tx, id) = (itx.clone(), a.app_id.clone());
                    let deadline = match a.ready {
                        ReadyCheck::Exit0 => task_timeout,
                        ReadyCheck::Tcp(_) => None,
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
                // Readiness probe.
                if let ReadyCheck::Tcp(port) = a.ready {
                    let (tx, id) = (itx.clone(), a.app_id.clone());
                    tokio::spawn(async move {
                        if ports::probe(port, ready_timeout, interval).await {
                            let _ = tx.send(Internal::Ready(id));
                        } else {
                            let _ = tx.send(Internal::Timeout(id));
                        }
                    });
                }
            }
            Err(e) => {
                emit(RunEvent::Failed {
                    app_id: a.app_id.clone(),
                    reason: format!("spawn: {e}"),
                });
                return Err(Box::new(r));
            }
        }
    }

    // 4. Debug: attach configs now that every pid is known.
    if r.plan.mode == crate::model::Mode::Debug {
        let pids: HashMap<String, u32> = r.procs.iter().map(|(k, v)| (k.clone(), v.pid)).collect();
        match crate::debug::launch_json::write(&r.plan, &pids, store_root, cfg.rust_launch_fallback)
        {
            Ok(path) => emit(RunEvent::LaunchJsonWritten(path)),
            Err(e) => emit(RunEvent::Output {
                app_id: String::new(),
                stream: Stream::Stderr,
                line: format!("launch.json: {e}"),
            }),
        }
    }
    Ok(r)
}

async fn run_pre(
    a: &AppLaunch,
    pre: &[String],
    timeout: Duration,
    itx: &mpsc::UnboundedSender<Internal>,
) -> bool {
    let mut ch = match child::spawn(&a.exec_argv(pre), &a.cwd, &a.env, &a.env_unset) {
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

async fn teardown(
    mut r: Running,
    reason: &str,
    culprits: Vec<String>,
    store_root: &Path,
    emit: &(dyn Fn(RunEvent) + Sync),
    irx: &mut mpsc::UnboundedReceiver<Internal>,
) {
    r.tearing_down = true;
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
        while let Ok(ev) = irx.try_recv() {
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
            while let Ok(ev) = irx.try_recv() {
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
