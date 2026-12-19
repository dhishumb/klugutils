//! The supervisor against the `fake` subcommand: all-or-nothing,
//! teardown, `.env` restore, crash recovery.

use std::{
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    time::Duration,
};

use issei::{
    config::Config,
    db::Db,
    launch::{AppLaunch, LaunchPlan, ReadyCheck, RunEvent, spawn_supervisor},
    model::{AppKind, AppRole, DebugKind, EnvName, Mode},
};
use tokio::sync::mpsc;

fn bin() -> String {
    env!("CARGO_BIN_EXE_issei").to_string()
}

/// A port for a test's service. Not `bind(0)`, and not a probe
/// listener either: macOS has no `SOCK_CLOEXEC`, so a socket is
/// briefly inheritable between `socket()` and `fcntl(FD_CLOEXEC)`, and
/// a child another test thread spawns in that moment keeps the bound
/// port for its lifetime, which made pre-flight say "already in use"
/// for a port nobody else had. So: a run of ports outside the
/// ephemeral range (macOS: 49152 and up), one per call, each checked
/// with a connect (refused = nothing listens; a leaked client socket
/// holds nothing).
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // A stride per process so parallel test binaries do not overlap.
    let base = 20000 + (std::process::id() % 200) as u16 * 50;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::SeqCst);
        let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
            return port;
        }
    }
}

fn app(id: &str, role: AppRole, port: Option<u16>, args: &[String], dir: &Path) -> AppLaunch {
    let mut argv = vec![bin(), "fake".into()];
    argv.extend(args.iter().cloned());
    AppLaunch {
        app_id: id.into(),
        project_slug: "p".into(),
        root: PathBuf::from("/repo"),
        kind: AppKind::Custom,
        role,
        pre: None,
        argv,
        cwd: dir.to_path_buf(),
        env: Vec::new(),
        env_unset: Vec::new(),
        base: Default::default(),
        origins: Default::default(),
        venv: None,
        env_target: dir.join(format!("{id}.env")),
        env_source: None,
        env_text: format!("APP={id}\n"),
        env_policy: issei::model::EnvPolicy::Replace,
        env_kept: 0,
        port,
        debug_port: None,
        ready: match (role, port) {
            (AppRole::Service, Some(p)) => ReadyCheck::Tcp(p),
            _ => ReadyCheck::Exit0,
        },
        debug_kind: DebugKind::None,
        debug_program: None,
        warnings: Vec::new(),
        errors: Vec::new(),
        notes: Vec::new(),
        mode: Mode::Run,
        debug_wait: false,
        secret_keys: Vec::new(),
        entry: None,
        native: None,
    }
}

fn listen(id: &str, port: u16, after_ms: u64, dir: &Path) -> AppLaunch {
    app(
        id,
        AppRole::Service,
        Some(port),
        &[
            "listen".into(),
            port.to_string(),
            "--after".into(),
            after_ms.to_string(),
        ],
        dir,
    )
}

fn exit(id: &str, code: i32, after_ms: u64, dir: &Path) -> AppLaunch {
    app(
        id,
        AppRole::Task,
        None,
        &[
            "exit".into(),
            code.to_string(),
            "--after".into(),
            after_ms.to_string(),
        ],
        dir,
    )
}

fn plan(mut apps: Vec<AppLaunch>, root: &Path, mode: Mode) -> LaunchPlan {
    for a in &mut apps {
        a.mode = mode;
    }
    LaunchPlan {
        project_slug: "t".into(),
        project_id: None,
        root: root.to_path_buf(),
        env: EnvName::Local,
        mode,
        apps,
        ordered: false,
        db_env: None,
    }
}

fn cfg(ready_secs: u64, grace: u64) -> Config {
    let mut c = Config::default();
    c.timeouts.ready_secs = ready_secs;
    c.timeouts.term_grace_secs = grace;
    c.timeouts.probe_interval_ms = 50;
    c
}

/// Collect events until `until` matches (or 20 s pass).
async fn collect(
    rx: &mut mpsc::UnboundedReceiver<RunEvent>,
    until: impl Fn(&RunEvent) -> bool,
) -> Vec<RunEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(ev)) => {
                let stop = until(&ev);
                out.push(ev);
                if stop {
                    return out;
                }
            }
            _ => panic!("timed out waiting; got {out:?}"),
        }
    }
}

fn has(evs: &[RunEvent], f: impl Fn(&RunEvent) -> bool) -> bool {
    evs.iter().any(f)
}

#[tokio::test]
async fn two_services_come_up_and_stop_restores_env() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("a.env"), "ORIGINAL=yes\n").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(10, 2);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let (pa, pb) = (free_port(), free_port());
    sup.launch(
        plan(
            vec![
                listen("a", pa, 0, work.path()),
                listen("b", pb, 200, work.path()),
            ],
            work.path(),
            Mode::Run,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::EnvWritten { app_id, backed_up: true, .. } if app_id == "a")
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::EnvWritten { app_id, backed_up: false, .. } if app_id == "b")
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Ready { app_id } if app_id == "a")
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Ready { app_id } if app_id == "b")
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Output { line, .. } if line.contains("listening"))
    ));
    assert_eq!(
        std::fs::read_to_string(work.path().join("a.env")).unwrap(),
        "APP=a\n"
    );

    sup.stop();
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Teardown { reason, .. } if reason == "stopped")
    ));
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, RunEvent::Exited { .. }))
            .count(),
        2
    );
    assert!(
        matches!(evs.last(), Some(RunEvent::Stopped { restored: 2, errors }) if errors.is_empty())
    );
    assert_eq!(
        std::fs::read_to_string(work.path().join("a.env")).unwrap(),
        "ORIGINAL=yes\n"
    );
    assert!(!work.path().join("b.env").exists());
    assert!(!work.path().join("a.env.issei.bak").exists());
    // Ports are free again.
    assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, pa)).is_ok());
    // The journal is closed.
    let db = Db::open(store.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty());
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_failing_app_tears_everything_down() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(10, 2);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let pa = free_port();
    sup.launch(
        plan(
            vec![
                listen("a", pa, 0, work.path()),
                exit("bad", 1, 300, work.path()),
            ],
            work.path(),
            Mode::Run,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(!has(&evs, |e| matches!(e, RunEvent::AllReady)));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Failed { app_id, .. } if app_id == "bad")
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Teardown { culprits, .. } if culprits == &vec!["bad".to_string()])
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Exited { app_id, .. } if app_id == "a")
    ));
    assert!(
        TcpListener::bind((Ipv4Addr::LOCALHOST, pa)).is_ok(),
        "listener killed"
    );
    assert!(!work.path().join("a.env").exists());
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn readiness_timeout_fails_the_run() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(1, 1);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let pa = free_port();
    sup.launch(
        plan(
            vec![listen("slow", pa, 5000, work.path())],
            work.path(),
            Mode::Run,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Failed { app_id, reason } if app_id == "slow" && reason.contains("port"))
    ));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Teardown { reason, .. } if reason.contains("timeout"))
    ));
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn sigterm_ignorers_are_killed_within_grace() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(10, 1);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let mut stubborn = app(
        "stubborn",
        AppRole::Task,
        None,
        &["hang".into(), "--ignore-term".into()],
        work.path(),
    );
    stubborn.ready = ReadyCheck::Exit0;
    sup.launch(plan(vec![stubborn], work.path(), Mode::Run), c.clone());
    let _ = collect(
        &mut rx,
        |e| matches!(e, RunEvent::Output { line, .. } if line.contains("hanging")),
    )
    .await;
    let t0 = std::time::Instant::now();
    sup.stop();
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Exited { app_id, signal: Some(9), .. } if app_id == "stubborn")
    ));
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn test_mode_tasks_done_or_failed() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(10, 1);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    sup.launch(
        plan(
            vec![
                exit("t1", 0, 100, work.path()),
                exit("t2", 0, 200, work.path()),
            ],
            work.path(),
            Mode::Test,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, RunEvent::Exited { code: Some(0), .. }))
            .count(),
        2
    );
    sup.stop();
    let _ = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;

    sup.launch(
        plan(
            vec![exit("t3", 2, 100, work.path())],
            work.path(),
            Mode::Test,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Failed { app_id, reason } if app_id == "t3" && reason.contains("code 2"))
    ));
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn pre_step_runs_first_and_its_failure_aborts() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(10, 1);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let pa = free_port();
    let mut a = listen("a", pa, 0, work.path());
    a.pre = Some(vec![
        "sh".into(),
        "-c".into(),
        "echo building; exit 3".into(),
    ]);
    sup.launch(plan(vec![a], work.path(), Mode::Debug), c.clone());
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(has(&evs, |e| matches!(
        e,
        RunEvent::PreDone { ok: false, .. }
    )));
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Output { line, .. } if line == "building")
    ));
    assert!(!has(&evs, |e| matches!(e, RunEvent::Spawned { .. })));
    assert!(
        !work.path().join("a.env").exists(),
        "env restored after a failed pre-step"
    );
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn grandchildren_die_with_the_group() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let c = cfg(10, 1);
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let pa = free_port();
    let mut a = listen("wrapped", pa, 0, work.path());
    a.argv = vec![
        "sh".into(),
        "-c".into(),
        format!("{} fake listen {pa} & wait", bin()),
    ];
    sup.launch(plan(vec![a], work.path(), Mode::Run), c.clone());
    let _ = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    sup.stop();
    let _ = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        TcpListener::bind((Ipv4Addr::LOCALHOST, pa)).is_ok(),
        "grandchild listener gone"
    );
    sup.shutdown().await.unwrap();
}

#[test]
fn crash_recovery_restores_from_the_journal() {
    // Simulate a crash: journal rows exist, files replaced, no end.
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let target = work.path().join(".env");
    std::fs::write(&target, "ORIGINAL=1\n").unwrap();
    let b = issei::launch::envwrite::write_with_backup(&target, "RUN=1\n").unwrap();
    let db = Db::open(store.path()).unwrap();
    let run = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
    db.run_add_backup(run, &b).unwrap();
    // The test owns the run and is alive; a restore would leave it
    // alone. The issei that crashed is gone: say so.
    db.run_disown(run).unwrap();
    // An app the crashed run left behind (its own group, like every
    // app issei spawns), and a pid row whose program is not what runs
    // there any more (the test itself, standing in for a reused pid).
    let rt = tokio::runtime::Runtime::new().unwrap();
    let argv = vec![bin(), "fake".into(), "hang".into()];
    let mut left =
        rt.block_on(async { issei::launch::child::spawn(&argv, work.path(), &[], &[]).unwrap() });
    let left_pid = left.id().unwrap();
    db.run_add_pid(
        run,
        &issei::db::OpenPid {
            app_id: "svc".into(),
            pid: left_pid,
            program: bin(),
        },
    )
    .unwrap();
    db.run_add_pid(
        run,
        &issei::db::OpenPid {
            app_id: "ghost".into(),
            pid: std::process::id(),
            program: "/usr/bin/node".into(),
        },
    )
    .unwrap();
    drop(db);
    // Reap it as it dies (a real orphan is reaped by init; here the
    // test is its parent, and a zombie would still count as alive).
    let waiter = rt.spawn(async move { left.wait().await });
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", store.path())
        .arg("restore")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains("restored 1 file(s), stopped 1 app(s)"),
        "{text}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
    let status = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("the leftover app is gone")
            .unwrap()
            .unwrap()
    });
    assert!(!status.success(), "stopped by a signal: {status:?}");
    let db = Db::open(store.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty());
    let _ = PathBuf::new();
}

/// A `.env.issei.bak` already beside the file is never written over.
/// The journal says whose it is: a crashed run's original goes back
/// first; a live run's, or one nobody claims, stops the launch with
/// both files as they are.
#[tokio::test]
async fn a_backup_already_there_is_restored_first_or_the_launch_refuses() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let target = work.path().join("a.env");
    let bak = work.path().join("a.env.issei.bak");
    let c = cfg(10, 2);

    // 1. A crash left the file as issei wrote it and the original as
    //    the backup, and nobody ran `issei restore`.
    std::fs::write(&target, "ORIGINAL=yes\n").unwrap();
    let left = issei::launch::envwrite::write_with_backup(&target, "APP=crashed\n").unwrap();
    let db = Db::open(store.path()).unwrap();
    let crashed = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
    db.run_add_backup(crashed, &left).unwrap();
    db.run_disown(crashed).unwrap();
    drop(db);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let pa = free_port();
    sup.launch(
        plan(
            vec![listen("a", pa, 0, work.path())],
            work.path(),
            Mode::Run,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    assert!(
        has(
            &evs,
            |e| matches!(e, RunEvent::EnvWritten { app_id, backed_up: true, restored_run: Some(r), .. } if app_id == "a" && *r == crashed)
        ),
        "{evs:?}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "APP=a\n");
    assert_eq!(
        std::fs::read_to_string(&bak).unwrap(),
        "ORIGINAL=yes\n",
        "the original, put back and then backed up again"
    );

    // 2. A second launch while the first still holds the file: refused,
    //    nothing touched.
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let sup2 = spawn_supervisor(store.path().to_path_buf(), tx2);
    let pb = free_port();
    sup2.launch(
        plan(
            vec![listen("a", pb, 0, work.path())],
            work.path(),
            Mode::Run,
        ),
        c.clone(),
    );
    let evs = collect(&mut rx2, |e| matches!(e, RunEvent::Stopped { .. })).await;
    let reason = evs
        .iter()
        .find_map(|e| match e {
            RunEvent::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        reason.contains("still holds it") && reason.contains("stop that launch first"),
        "{reason}"
    );
    assert!(
        !has(&evs, |e| matches!(e, RunEvent::EnvWritten { .. })),
        "{evs:?}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "APP=a\n");
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), "ORIGINAL=yes\n");
    sup2.shutdown().await.unwrap();

    sup.stop();
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(
        matches!(evs.last(), Some(RunEvent::Stopped { restored: 1, errors }) if errors.is_empty()),
        "{evs:?}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=yes\n");
    assert!(!bak.exists());
    sup.shutdown().await.unwrap();

    // 3. Both files there and no run claims them: refused, both as
    //    they were.
    std::fs::write(&target, "WHICH=1\n").unwrap();
    std::fs::write(&bak, "WHICH=2\n").unwrap();
    let (tx3, mut rx3) = mpsc::unbounded_channel();
    let sup3 = spawn_supervisor(store.path().to_path_buf(), tx3);
    sup3.launch(
        plan(
            vec![listen("a", pa, 0, work.path())],
            work.path(),
            Mode::Run,
        ),
        c,
    );
    let evs = collect(&mut rx3, |e| matches!(e, RunEvent::Stopped { .. })).await;
    let reason = evs
        .iter()
        .find_map(|e| match e {
            RunEvent::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        reason.contains("no open run in issei's journal claims it"),
        "{reason}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "WHICH=1\n");
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), "WHICH=2\n");
    sup3.shutdown().await.unwrap();
    let db = Db::open(store.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty(), "every run is closed");
}

/// An app that dies on a Python import error is explained: the venv it
/// ran in (or none), the `python` its PATH resolves to, the setting
/// that points it elsewhere.
#[tokio::test]
async fn an_import_error_names_the_venv_and_the_fix() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let mut a = exit("job", 1, 0, work.path());
    a.argv = vec![
        "sh".into(),
        "-c".into(),
        "echo 'ModuleNotFoundError: No module named fastapi' >&2; exit 1".into(),
    ];
    a.project_slug = "shop".into();
    a.app_id = "shop/job".into();
    sup.launch(plan(vec![a], work.path(), Mode::Run), cfg(10, 2));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    let reason = evs
        .iter()
        .find_map(|e| match e {
            RunEvent::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{evs:?}"));
    assert!(reason.starts_with("exited with code 1; python could not import a package (ModuleNotFoundError: No module named fastapi): no venv; python resolves to "), "{reason}");
    assert!(
        reason.contains("issei app set shop job --venv <path>"),
        "{reason}"
    );
    sup.shutdown().await.unwrap();
}

/// A service in debug mode whose fake opens a debugger port first.
fn debugged(id: &str, port: u16, debug: Option<u16>, kind: DebugKind, dir: &Path) -> AppLaunch {
    let mut args = vec!["listen".to_string(), port.to_string()];
    if let Some(d) = debug {
        args.extend(["--debug-port".to_string(), d.to_string()]);
    }
    let mut a = app(id, AppRole::Service, Some(port), &args, dir);
    a.root = dir.to_path_buf();
    a.mode = Mode::Debug;
    a.debug_kind = kind;
    a.debug_port = (kind != DebugKind::Lldb).then(|| debug.unwrap_or_else(free_port));
    a
}

/// `plan` with `apps` as given (their own modes kept).
fn mixed(apps: Vec<AppLaunch>, root: &Path) -> LaunchPlan {
    let mut p = plan(Vec::new(), root, Mode::Run);
    p.apps = apps;
    p
}

#[tokio::test]
async fn debug_ready_comes_once_each_debugger_listens() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let (py, pyd, nd, ndd, ll) = (
        free_port(),
        free_port(),
        free_port(),
        free_port(),
        free_port(),
    );
    let mut run = listen("plain", free_port(), 0, work.path());
    run.root = work.path().to_path_buf();
    let p = mixed(
        vec![
            debugged("py", py, Some(pyd), DebugKind::Debugpy, work.path()),
            debugged("nd", nd, Some(ndd), DebugKind::Node, work.path()),
            debugged("ll", ll, None, DebugKind::Lldb, work.path()),
            run,
        ],
        work.path(),
    );
    sup.launch(p, cfg(10, 2));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    type Ready = (
        DebugKind,
        Option<u16>,
        u32,
        PathBuf,
        PathBuf,
        Option<PathBuf>,
        String,
    );
    let ready = |id: &str| -> Ready {
        evs.iter()
            .find_map(|e| match e {
                RunEvent::DebugReady {
                    app_id,
                    adapter,
                    port,
                    pid,
                    root,
                    cwd,
                    launch_json,
                    config,
                    ..
                } if app_id == id => Some((
                    *adapter,
                    *port,
                    *pid,
                    root.clone(),
                    cwd.clone(),
                    launch_json.clone(),
                    config.clone(),
                )),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no debug_ready for {id}: {evs:?}"))
    };
    let spawned = |id: &str| {
        evs.iter()
            .find_map(|e| match e {
                RunEvent::Spawned { app_id, pid } if app_id == id => Some(*pid),
                _ => None,
            })
            .unwrap()
    };
    let lj = work.path().join(".vscode/launch.json");
    let (k, port, pid, root, cwd, j, config) = ready("py");
    assert_eq!(
        (k, port, pid),
        (DebugKind::Debugpy, Some(pyd), spawned("py"))
    );
    assert_eq!(
        (root, cwd),
        (work.path().to_path_buf(), work.path().to_path_buf())
    );
    assert_eq!(j.as_deref(), Some(lj.as_path()));
    assert_eq!(config, "issei: py (local)");
    let (k, port, ..) = ready("nd");
    assert_eq!((k, port), (DebugKind::Node, Some(ndd)));
    // lldb: by pid, right after the spawn.
    let (k, port, pid, ..) = ready("ll");
    assert_eq!((k, port, pid), (DebugKind::Lldb, None, spawned("ll")));
    assert!(
        !has(
            &evs,
            |e| matches!(e, RunEvent::DebugReady { app_id, .. } if app_id == "plain")
        ),
        "a run-mode app has no debugger"
    );
    // The launch.json holds the debugged apps only, each by the name
    // its debug_ready gave.
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&lj).unwrap()).unwrap();
    let names: Vec<&str> = v["configurations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "issei: py (local)",
            "issei: nd (local)",
            "issei: ll (local)"
        ]
    );
    assert_eq!(v["configurations"][2]["pid"], spawned("ll"));
    // Order: spawned, then its debug_ready.
    let at = |f: &dyn Fn(&RunEvent) -> bool| evs.iter().position(f).unwrap();
    assert!(
        at(&|e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "py"))
            < at(&|e| matches!(e, RunEvent::DebugReady { app_id, .. } if app_id == "py"))
    );
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_debugger_that_never_listens_fails_the_run() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    // The app runs; its debugger's port never opens.
    let mut a = debugged("py", free_port(), None, DebugKind::Debugpy, work.path());
    a.role = AppRole::Task;
    a.ready = ReadyCheck::Exit0;
    a.argv = vec![bin(), "fake".into(), "hang".into()];
    sup.launch(mixed(vec![a], work.path()), cfg(1, 2));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    let fail = evs
        .iter()
        .position(|e| {
            matches!(e, RunEvent::DebugFailed { app_id, adapter: DebugKind::Debugpy, .. } if app_id == "py")
        })
        .unwrap_or_else(|| panic!("{evs:?}"));
    let (RunEvent::DebugFailed { reason, .. }, RunEvent::Failed { reason: r2, .. }) =
        (&evs[fail], &evs[fail + 1])
    else {
        panic!("debug_fail then fail: {evs:?}");
    };
    assert_eq!(reason, r2);
    assert!(reason.contains("did not listen within 1s"), "{reason}");
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Teardown { culprits, .. } if culprits == &["py".to_string()])
    ));
    // An app that exits before its debugger listens: debug_fail with
    // the exit's reason, then the fail.
    let mut b = debugged("dies", free_port(), None, DebugKind::Node, work.path());
    b.argv = vec![bin(), "fake".into(), "exit".into(), "3".into()];
    sup.launch(mixed(vec![b], work.path()), cfg(10, 2));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    let reasons: Vec<&str> = evs
        .iter()
        .filter_map(|e| match e {
            RunEvent::DebugFailed { reason, .. } | RunEvent::Failed { reason, .. } => {
                Some(reason.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        reasons,
        ["service exited (code 3)", "service exited (code 3)"],
        "{evs:?}"
    );
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_waiting_app_s_port_may_open_after_the_ready_timeout() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let port = free_port();
    let mut a = debugged(
        "py",
        port,
        Some(free_port()),
        DebugKind::Debugpy,
        work.path(),
    );
    a.debug_wait = true;
    a.argv.extend(["--after".into(), "2500".into()]);
    sup.launch(mixed(vec![a], work.path()), cfg(1, 2));
    let evs = collect(&mut rx, |e| {
        matches!(e, RunEvent::AllReady | RunEvent::Failed { .. })
    })
    .await;
    assert!(matches!(evs.last(), Some(RunEvent::AllReady)), "{evs:?}");
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::DebugReady { app_id, .. } if app_id == "py")
    ));
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    sup.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_ordered_run_starts_each_app_once_the_one_before_is_up() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let mut p = plan(
        vec![
            listen("first", free_port(), 800, work.path()),
            exit("task", 0, 300, work.path()),
            listen("last", free_port(), 0, work.path()),
        ],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    sup.launch(p, cfg(10, 2));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    let at =
        |f: &dyn Fn(&RunEvent) -> bool| evs.iter().position(f).unwrap_or_else(|| panic!("{evs:?}"));
    let spawned = |id: &'static str| move |e: &RunEvent| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == id);
    assert!(
        at(&|e| matches!(e, RunEvent::Ready { app_id } if app_id == "first"))
            < at(&spawned("task"))
    );
    assert!(
        at(&|e| matches!(e, RunEvent::Done { app_id } if app_id == "task")) < at(&spawned("last"))
    );
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    // An earlier app failing tears down; the later ones never start.
    let mut p = plan(
        vec![
            exit("broken", 1, 0, work.path()),
            listen("never", free_port(), 0, work.path()),
        ],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    sup.launch(p, cfg(10, 2));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Failed { app_id, .. } if app_id == "broken")
    ));
    assert!(
        !has(
            &evs,
            |e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "never")
        ),
        "{evs:?}"
    );
    sup.shutdown().await.unwrap();
}

/// `cfg` with the ordered run's task settle time.
fn settle(secs: u64) -> Config {
    let mut c = cfg(10, 2);
    c.timeouts.task_settle_secs = secs;
    c
}

/// The one line saying `id` is taken as a service, if any.
fn taken(evs: &[RunEvent], id: &str) -> Option<String> {
    evs.iter().find_map(|e| match e {
        RunEvent::Output { app_id, line, .. }
            if app_id.is_empty()
                && line.starts_with(&format!("{id}: "))
                && line.contains("treating it as a service") =>
        {
            Some(line.clone())
        }
        _ => None,
    })
}

fn hang(id: &str, dir: &Path) -> AppLaunch {
    app(id, AppRole::Task, None, &["hang".into()], dir)
}

/// The rehearsal's case: a profile's first app was guessed a task but
/// never ends (a worker that serves). After the settle time it is taken
/// as started: one line says so, it is `up`, the next app starts and
/// the run is all up.
#[tokio::test]
async fn an_ordered_run_takes_a_task_that_keeps_running_as_a_service() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let mut p = plan(
        vec![
            hang("worker", work.path()),
            listen("api", free_port(), 0, work.path()),
        ],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    sup.launch(p, settle(1));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    let line = taken(&evs, "worker").unwrap_or_else(|| panic!("{evs:?}"));
    assert_eq!(
        line,
        "worker: still running after 1s; treating it as a service (set its role with issei app set p worker --role service)"
    );
    let at =
        |f: &dyn Fn(&RunEvent) -> bool| evs.iter().position(f).unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        at(&|e| matches!(e, RunEvent::Ready { app_id } if app_id == "worker"))
            < at(&|e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "api"))
    );
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Ready { app_id } if app_id == "api")
    ));
    assert!(!has(&evs, |e| matches!(e, RunEvent::Failed { .. })));
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    sup.shutdown().await.unwrap();
}

/// A task with a port of its own that it listens on is taken as
/// started as soon as the port answers, long before the settle time.
#[tokio::test]
async fn an_ordered_run_takes_a_task_listening_on_its_port_as_started() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let port = free_port();
    let worker = app(
        "worker",
        AppRole::Task,
        Some(port),
        &["listen".into(), port.to_string()],
        work.path(),
    );
    assert_eq!(worker.ready, ReadyCheck::Exit0);
    let mut p = plan(
        vec![worker, listen("api", free_port(), 0, work.path())],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    // The settle time is far past `collect`'s 20 s: only the port can
    // have done it.
    sup.launch(p, settle(600));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    let line = taken(&evs, "worker").unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        line.starts_with(&format!("worker: listens on its port {port};")),
        "{line}"
    );
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    sup.shutdown().await.unwrap();
}

/// A real one-shot task (it ends within the settle time) still gates
/// the next app until it exits; no line says anything about a service.
/// In test mode a task is never taken as a service, however long.
#[tokio::test]
async fn a_one_shot_task_still_gates_the_next_app_and_test_mode_always_waits() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let mut p = plan(
        vec![
            exit("migrate", 0, 1200, work.path()),
            listen("api", free_port(), 0, work.path()),
        ],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    sup.launch(p, settle(5));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    let at =
        |f: &dyn Fn(&RunEvent) -> bool| evs.iter().position(f).unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        at(&|e| matches!(e, RunEvent::Done { app_id } if app_id == "migrate"))
            < at(&|e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "api"))
    );
    assert!(taken(&evs, "migrate").is_none(), "{evs:?}");
    assert!(!has(
        &evs,
        |e| matches!(e, RunEvent::Ready { app_id } if app_id == "migrate")
    ));
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;

    // Test mode: a 2.5 s test task with a 1 s settle time is waited for.
    let mut p = plan(
        vec![
            exit("unit", 0, 2500, work.path()),
            exit("e2e", 0, 0, work.path()),
        ],
        work.path(),
        Mode::Test,
    );
    p.ordered = true;
    sup.launch(p, settle(1));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    let at =
        |f: &dyn Fn(&RunEvent) -> bool| evs.iter().position(f).unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        at(&|e| matches!(e, RunEvent::Done { app_id } if app_id == "unit"))
            < at(&|e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "e2e"))
    );
    assert!(taken(&evs, "unit").is_none(), "{evs:?}");
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    sup.shutdown().await.unwrap();
}

/// A task that exits non-zero fails the run, whether it ended before
/// the settle time or after it was taken as a service.
#[tokio::test]
async fn a_task_exiting_non_zero_still_fails_the_ordered_run() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    // Before the settle time: the next app never starts.
    let mut p = plan(
        vec![
            exit("broken", 3, 300, work.path()),
            listen("never", free_port(), 0, work.path()),
        ],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    sup.launch(p, settle(5));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(has(&evs, |e| matches!(
        e,
        RunEvent::Failed { app_id, reason } if app_id == "broken" && reason == "exited with code 3"
    )));
    assert!(!has(
        &evs,
        |e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "never")
    ));
    // After it was taken as a service: the run fails then.
    let mut p = plan(
        vec![
            exit("late", 4, 2500, work.path()),
            listen("api", free_port(), 0, work.path()),
        ],
        work.path(),
        Mode::Run,
    );
    p.ordered = true;
    sup.launch(p, settle(1));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    assert!(taken(&evs, "late").is_some(), "{evs:?}");
    assert!(has(
        &evs,
        |e| matches!(e, RunEvent::Spawned { app_id, .. } if app_id == "api")
    ));
    assert!(has(&evs, |e| matches!(
        e,
        RunEvent::Failed { app_id, reason } if app_id == "late" && reason == "exited with code 4"
    )));
    assert!(has(&evs, |e| matches!(
        e,
        RunEvent::Teardown { reason, .. } if reason == "task failed"
    )));
    sup.shutdown().await.unwrap();
}

/// A task that waits for its debugger (`--debug-wait`) cannot end until
/// one attaches: once its debugger listens the next app starts, so a
/// reader waiting for every debugger hears them all.
#[tokio::test]
async fn an_ordered_run_does_not_wait_on_a_task_waiting_for_its_debugger() {
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    let mut worker = debugged(
        "worker",
        free_port(),
        Some(free_port()),
        DebugKind::Node,
        work.path(),
    );
    worker.role = AppRole::Task;
    worker.ready = ReadyCheck::Exit0;
    worker.port = None;
    worker.debug_wait = true;
    let api = debugged(
        "api",
        free_port(),
        Some(free_port()),
        DebugKind::Node,
        work.path(),
    );
    let mut p = mixed(vec![worker, api], work.path());
    p.ordered = true;
    // The settle time cannot be what does it.
    sup.launch(p, settle(600));
    let evs = collect(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    let line = taken(&evs, "worker").unwrap_or_else(|| panic!("{evs:?}"));
    assert!(
        line.starts_with("worker: it waits for its debugger;"),
        "{line}"
    );
    for id in ["worker", "api"] {
        assert!(
            has(
                &evs,
                |e| matches!(e, RunEvent::DebugReady { app_id, .. } if app_id == id)
            ),
            "{id}: {evs:?}"
        );
    }
    sup.stop();
    collect(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await;
    sup.shutdown().await.unwrap();
}

/// A flood of output against a reader that does not read (a stalled
/// TUI, a `launch --json` reader that stopped): the lines waiting stay
/// within the lane's bound however much the app prints, the lines that
/// did not fit are counted and said in the app's own output, and every
/// event that is not a line arrives, in order.
#[tokio::test]
async fn a_flood_against_a_stalled_reader_is_bounded_counted_and_keeps_every_event() {
    use issei::launch::lane::{BYTES, LINES, lane};
    let store = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let done = work.path().join("flooded");
    let n = 200_000;
    let mut flood = app("flood", AppRole::Task, None, &[], work.path());
    flood.argv = vec![
        "sh".into(),
        "-c".into(),
        format!(
            "yes 'a line of output from the app' | head -n {n}; touch '{}'",
            done.display()
        ),
    ];
    let port = free_port();
    let (tx, mut rx) = lane::<RunEvent>();
    let sup = spawn_supervisor(store.path().to_path_buf(), tx);
    sup.launch(
        plan(
            vec![flood, listen("svc", port, 0, work.path())],
            work.path(),
            Mode::Run,
        ),
        cfg(10, 2),
    );
    // Nobody reads while the app prints.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut most = 0;
    while !done.exists() {
        most = most.max(rx.waiting_lines());
        assert!(
            std::time::Instant::now() < deadline,
            "the flood never ended"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Its exit comes after the last line.
    tokio::time::sleep(Duration::from_millis(300)).await;
    most = most.max(rx.waiting_lines());
    assert!(most <= LINES + 8, "{most} lines waited");
    assert!(rx.waiting_bytes() <= BYTES);
    // The reader reads again: up to the run being up, then the stop.
    let mut evs = collect_lane(&mut rx, |e| matches!(e, RunEvent::AllReady)).await;
    sup.stop();
    evs.extend(collect_lane(&mut rx, |e| matches!(e, RunEvent::Stopped { .. })).await);
    let (mut lines, mut dropped) = (0usize, 0usize);
    for e in &evs {
        if let RunEvent::Output { app_id, line, .. } = e
            && app_id == "flood"
        {
            match line
                .strip_prefix("issei: ")
                .and_then(|r| r.split(' ').next())
            {
                Some(k) => dropped += k.parse::<usize>().unwrap(),
                None => lines += 1,
            }
        }
    }
    assert!(
        dropped > 0,
        "the reader stalled: some lines must be dropped"
    );
    assert_eq!(lines + dropped, n, "every line arrived or was counted");
    let order: Vec<String> = evs
        .iter()
        .filter(|e| !matches!(e, RunEvent::Output { .. }))
        .map(|e| match e {
            RunEvent::Planned { .. } => "planned".to_string(),
            RunEvent::EnvWritten { app_id, .. } => format!("env {app_id}"),
            RunEvent::Spawned { app_id, .. } => format!("spawned {app_id}"),
            RunEvent::Ready { app_id } => format!("up {app_id}"),
            RunEvent::Done { app_id } => format!("done {app_id}"),
            RunEvent::Exited { app_id, .. } => format!("exited {app_id}"),
            RunEvent::AllReady => "all_up".into(),
            RunEvent::Teardown { .. } => "teardown".into(),
            RunEvent::Stopped { .. } => "down".into(),
            other => format!("{other:?}"),
        })
        .collect();
    let at = |s: &str| {
        order
            .iter()
            .position(|o| o == s)
            .unwrap_or_else(|| panic!("no {s}: {order:?}"))
    };
    assert_eq!(order[0], "planned");
    assert!(at("spawned flood") < at("exited flood"), "{order:?}");
    assert!(at("exited flood") < at("done flood"), "{order:?}");
    assert!(at("up svc") < at("all_up") && at("done flood") < at("all_up"));
    assert!(at("all_up") < at("teardown") && at("teardown") < at("exited svc"));
    assert_eq!(order.last().map(String::as_str), Some("down"));
    sup.shutdown().await.unwrap();
}

/// [`collect`] for a lane.
async fn collect_lane(
    rx: &mut issei::launch::lane::LaneRx<RunEvent>,
    until: impl Fn(&RunEvent) -> bool,
) -> Vec<RunEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(ev)) => {
                let stop = until(&ev);
                out.push(ev);
                if stop {
                    return out;
                }
            }
            _ => panic!("timed out waiting; got {} events", out.len()),
        }
    }
}
