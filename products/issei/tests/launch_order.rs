//! A run profile's order from the CLI, as Pluck drives it (`launch
//! --profile … --events`): a first app that was guessed a task but
//! keeps running does not hold the rest back (the debug chain's
//! rehearsal), and `issei app set --role` sets the role by hand.

use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use issei::{
    db::Db,
    model::{App, AppKind, AppRole, DebugKind, Project},
};
use serde_json::Value;

const ISSEI: &str = env!("CARGO_BIN_EXE_issei");

/// Ports outside the ephemeral range, one per call, each checked with a
/// connect (see `tests/orchestrator.rs`).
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

fn issei(home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(ISSEI)
        .args(args)
        .env("ISSEI_HOME", home)
        .output()
        .unwrap()
}

fn ok(home: &Path, args: &[&str]) -> String {
    let out = issei(home, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The rehearsal's store: `acme` has `worker`, stored as a task (the
/// guess for a Python folder without main.py), which serves on a port
/// nobody told issei about and never ends; `gadget` has `web`, a
/// service. Profile `chain`: acme, then gadget. Each has a debug
/// command whose fake opens a debugger port (debugpy's place).
struct Chain {
    home: tempfile::TempDir,
    _acme: tempfile::TempDir,
    _gadget: tempfile::TempDir,
}

fn chain() -> Chain {
    let home = tempfile::tempdir().unwrap();
    let acme = tempfile::tempdir().unwrap();
    let gadget = tempfile::tempdir().unwrap();
    {
        let db = Db::open(home.path()).unwrap();
        let hidden = free_port().to_string();
        let mut worker = App::new("worker", ".", AppKind::Custom);
        worker.role = AppRole::Task;
        worker.run = vec![ISSEI.into(), "fake".into(), "listen".into(), hidden];
        let mut web = App::new("web", ".", AppKind::Custom);
        web.role = AppRole::Service;
        web.default_port = Some(free_port());
        web.port_key = Some("PORT".into());
        web.run = vec![
            ISSEI.into(),
            "fake".into(),
            "listen".into(),
            "{port}".into(),
        ];
        for (slug, app, root) in [
            ("acme", worker, acme.path()),
            ("gadget", web, gadget.path()),
        ] {
            let mut app = app;
            app.debug_kind = DebugKind::Debugpy;
            app.debug = app.run.clone();
            app.debug
                .extend(["--debug-port".to_string(), "{debug_port}".to_string()]);
            let mut p = Project {
                id: None,
                slug: slug.into(),
                name: slug.into(),
                root: root.to_path_buf(),
                apps: vec![app],
                added_at: String::new(),
            };
            db.insert_project(&mut p).unwrap();
        }
    }
    let h = home.path();
    ok(h, &["profile", "save", "chain", "acme", "gadget"]);
    let base = free_port();
    for _ in 0..7 {
        free_port();
    }
    for (k, v) in [
        ("python-debug-port-base", base.to_string()),
        ("debug-port-span", "8".to_string()),
        ("task-settle-s", "1".to_string()),
    ] {
        ok(h, &["settings", "set", k, &v]);
    }
    Chain {
        home,
        _acme: acme,
        _gadget: gadget,
    }
}

/// `issei launch <args> --events <file>`, its stdout read and dropped
/// (a pane: a pipe someone reads; `/dev/null` would read as stdout
/// closed to issei's poll on macOS).
fn start(home: &Path, args: &[&str], events: &Path) -> Child {
    let mut child = Command::new(ISSEI)
        .args(args)
        .arg("--events")
        .arg(events)
        .env("ISSEI_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut out, &mut std::io::sink());
    });
    child
}

fn read(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Read the events until `done` says so (or 60 s pass).
fn wait(path: &Path, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let seen = read(path);
        if done(&seen) {
            return seen;
        }
        assert!(Instant::now() < deadline, "timed out: {seen:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// SIGTERM, then wait for the launch to exit and write its `down`.
fn stop(mut child: Child, events: &Path) {
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let _ = child.wait();
    let seen = read(events);
    assert_eq!(
        seen.last().map(|e| e["type"].clone()),
        Some(Value::from("down")),
        "{seen:#?}"
    );
}

fn of<'a>(seen: &'a [Value], kind: &str) -> Vec<&'a Value> {
    seen.iter().filter(|e| e["type"] == kind).collect()
}

/// Pluck's reader (`sources::issei::debug::Heard::settled`): the apps
/// `planned` lists with mode `debug` and an adapter Kludge takes, each
/// heard as `debug_ready` or `debug_fail`.
fn pluck_settled(seen: &[Value]) -> bool {
    let Some(planned) = of(seen, "planned").first().copied() else {
        return false;
    };
    let wanted: Vec<&str> = planned["apps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| {
            a["mode"] == "debug"
                && a["adapter"]
                    .as_str()
                    .is_some_and(|k| ["debugpy", "node"].contains(&k))
        })
        .map(|a| a["app"].as_str().unwrap())
        .collect();
    !wanted.is_empty()
        && wanted.iter().all(|w| {
            seen.iter().any(|e| {
                (e["type"] == "debug_ready" || e["type"] == "debug_fail") && e["app"] == *w
            })
        })
}

/// The rehearsal: profile (acme, gadget), acme's worker a "task" that
/// never ends. Both start and both are up; one line says why the
/// worker was taken as a service, and how to say so for good.
#[test]
fn a_profile_whose_first_task_keeps_running_starts_the_rest() {
    let c = chain();
    let events = c.home.path().join("run.jsonl");
    let child = start(c.home.path(), &["launch", "--profile", "chain"], &events);
    let seen = wait(&events, |s| {
        !of(s, "all_up").is_empty() || !of(s, "down").is_empty()
    });
    assert!(!of(&seen, "all_up").is_empty(), "{seen:#?}");
    for app in ["acme/worker", "gadget/web"] {
        assert!(
            of(&seen, "up").iter().any(|e| e["app"] == app),
            "{app}: {seen:#?}"
        );
    }
    assert!(of(&seen, "fail").is_empty(), "{seen:#?}");
    let said: Vec<&str> = of(&seen, "output")
        .iter()
        .filter_map(|e| e["line"].as_str())
        .filter(|l| l.contains("treating it as a service"))
        .collect();
    assert_eq!(
        said,
        [
            "acme/worker: still running after 1s; treating it as a service (set its role with issei app set acme worker --role service)"
        ],
        "{seen:#?}"
    );
    stop(child, &events);
}

/// The same in debug mode, read as Pluck reads it: every planned debug
/// app reports `debug_ready`, so a reader waiting for all of them
/// settles (and the second app's comes only once the first was taken
/// as started).
#[test]
fn a_debugged_profile_whose_first_task_keeps_running_settles_for_pluck() {
    let c = chain();
    let events = c.home.path().join("debug.jsonl");
    let child = start(
        c.home.path(),
        &["launch", "--profile", "chain", "--mode", "debug"],
        &events,
    );
    let seen = wait(&events, |s| pluck_settled(s) || !of(s, "down").is_empty());
    assert!(pluck_settled(&seen), "{seen:#?}");
    let ready = of(&seen, "debug_ready");
    assert_eq!(ready.len(), 2, "{seen:#?}");
    assert!(of(&seen, "debug_fail").is_empty(), "{seen:#?}");
    assert!(of(&seen, "fail").is_empty(), "{seen:#?}");
    stop(child, &events);
}

/// `issei app set --role` round-trips through `list --json` (the
/// existing `role` field) and the text output; a wrong role is a usage
/// error that changes nothing.
#[test]
fn app_set_role_round_trips() {
    let c = chain();
    let h = c.home.path();
    let role = |h: &Path| {
        let v: Value = serde_json::from_str(&ok(h, &["list", "--json"])).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .find(|p| p["slug"] == "acme")
            .unwrap()["apps"][0]["role"]
            .clone()
    };
    assert_eq!(role(h), "task");
    let text = ok(h, &["app", "set", "acme", "worker", "--role", "service"]);
    assert!(text.contains("acme/worker: role service"), "{text}");
    assert_eq!(role(h), "service");
    // `--json` keeps its fields as they were.
    let v: Value = serde_json::from_str(&ok(
        h,
        &["app", "set", "acme", "worker", "--role", "task", "--json"],
    ))
    .unwrap();
    assert!(v.get("role").is_none(), "{v}");
    assert_eq!(role(h), "task");
    let out = issei(h, &["app", "set", "acme", "worker", "--role", "daemon"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--role daemon: service or task"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(role(h), "task");
}
