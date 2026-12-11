//! Why a start failed, from the CLI: a Python app with no venv is a
//! pre-flight failure (nothing starts, one `fail` event names it), an
//! app that dies while starting leaves its own last lines in its `fail`
//! event (`tail`, secrets masked; `app` and `reason` as before), and
//! every way a launch declines ends its events file with a `fail` that
//! says why and then `down`.

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use issei::{
    db::Db,
    model::{App, AppKind, AppRole, EnvName, EnvVar, Project, VenvSetting},
};
use serde_json::Value;

const ISSEI: &str = env!("CARGO_BIN_EXE_issei");

fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // A stride per process so parallel test binaries do not overlap.
    let base = 40000 + (std::process::id() % 180) as u16 * 50;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::SeqCst);
        let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
            return port;
        }
    }
}

struct World {
    _tmp: tempfile::TempDir,
    path: PathBuf,
    home: PathBuf,
    port: u16,
}

/// A store with the project `pyapp` (folder `path/pyapp`): one service
/// `svc` of `kind` that runs `run` (`issei fake listen {port}` when
/// `None`).
fn world(kind: AppKind, run: Option<Vec<String>>, venv: VenvSetting) -> World {
    world_with(kind, run, venv, |_| {})
}

/// `world`, the app changed by `edit` before it is stored.
fn world_with(
    kind: AppKind,
    run: Option<Vec<String>>,
    venv: VenvSetting,
    edit: impl FnOnce(&mut App),
) -> World {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let home = path.join("store");
    let repo = path.join("pyapp");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join(".env"), "ORIGINAL=1\n").unwrap();
    let port = free_port();
    let mut a = App::new("svc", ".", kind);
    a.role = AppRole::Service;
    a.default_port = Some(port);
    a.port_key = Some("PORT".into());
    a.venv = venv;
    a.run = run.unwrap_or_else(|| {
        vec![
            ISSEI.to_string(),
            "fake".into(),
            "listen".into(),
            "{port}".into(),
        ]
    });
    edit(&mut a);
    let mut p = Project {
        id: None,
        slug: "pyapp".into(),
        name: "pyapp".into(),
        root: repo,
        apps: vec![a],
        added_at: String::new(),
    };
    Db::open(&home).unwrap().insert_project(&mut p).unwrap();
    World {
        _tmp: tmp,
        path,
        home,
        port,
    }
}

impl World {
    fn repo(&self) -> PathBuf {
        self.path.join("pyapp")
    }

    fn launch(&self, extra: &[&str]) -> Command {
        let mut c = self.cmd(&["launch", "pyapp", "--json"]);
        c.args(extra);
        c
    }

    /// `issei <args>` against this world's store, folder and `$HOME`.
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(ISSEI);
        c.args(args)
            .env("ISSEI_HOME", &self.home)
            // The venv look stops at $HOME; no uv project around.
            .env("HOME", &self.path)
            .env_remove("UV_PROJECT_ENVIRONMENT")
            .env_remove("VIRTUAL_ENV");
        c
    }

    /// Run a launch that ends by itself: its exit code and events.
    fn run_to_end(&self, extra: &[&str]) -> (Option<i32>, Vec<Value>) {
        let out = self.launch(extra).output().unwrap();
        let events = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        (out.status.code(), events)
    }

    /// Start a launch, wait for `all_up`, stop it (SIGTERM) and return
    /// its events.
    fn run_until_up(&self) -> Vec<Value> {
        self.run_until_up_with(&[]).0
    }

    /// `run_until_up` with `extra` arguments; the events and the exit
    /// code after the SIGTERM.
    fn run_until_up_with(&self, extra: &[&str]) -> (Vec<Value>, Option<i32>) {
        let mut child = self
            .launch(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        let out = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str(&l) {
                    let _ = tx.send(v);
                }
            }
        });
        let mut seen = Vec::new();
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if let Ok(v) = rx.recv_timeout(Duration::from_millis(100)) {
                let up = v["type"] == "all_up";
                let stop = v["type"] == "down";
                seen.push(v);
                if up || stop {
                    break;
                }
            }
        }
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        let code = child.wait().ok().and_then(|s| s.code());
        let _ = reader.join();
        seen.extend(rx.try_iter());
        (seen, code)
    }
}

fn of<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events.iter().filter(|e| e["type"] == kind).collect()
}

fn keys(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
    k.sort();
    k
}

fn make_venv(repo: &Path) {
    std::fs::create_dir_all(repo.join(".venv/bin")).unwrap();
    std::fs::write(repo.join(".venv/bin/python"), "").unwrap();
    std::fs::write(repo.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
}

#[test]
fn a_python_app_with_no_venv_fails_pre_flight_and_nothing_starts() {
    let w = world(AppKind::Python, None, VenvSetting::Auto);
    let events_file = w.path.join("events.jsonl");
    let (code, events) = w.run_to_end(&["--events", events_file.to_str().unwrap()]);
    assert_eq!(code, Some(1), "{events:?}");
    let errors: Vec<&Value> = of(&events, "preflight")
        .into_iter()
        .filter(|e| e["level"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{events:?}");
    let text = errors[0]["text"].as_str().unwrap();
    println!("{text}");
    assert!(
        text.starts_with("python app: no venv found for svc"),
        "{text}"
    );
    assert!(
        text.contains(&format!("looked in {}", w.repo().display())),
        "the folder searched: {text}"
    );
    assert!(
        text.contains(&format!("run `uv sync` in {} first", w.repo().display())),
        "the fix: {text}"
    );
    // Nothing started: no plan run, no process, the .env untouched.
    for kind in ["planned", "spawned", "up", "all_up", "env"] {
        assert!(of(&events, kind).is_empty(), "{kind}: {events:?}");
    }
    assert_eq!(
        std::fs::read_to_string(w.repo().join(".env")).unwrap(),
        "ORIGINAL=1\n"
    );
    // One `fail`, the existing event exactly: type, app, reason.
    let fails = of(&events, "fail");
    assert_eq!(fails.len(), 1, "{events:?}");
    assert_eq!(keys(fails[0]), ["app", "reason", "type"]);
    assert_eq!(fails[0]["app"], "svc");
    assert_eq!(fails[0]["reason"], text);
    // The events file carries the same one `fail`, then `down`.
    let file = read_events(&events_file);
    let ffails = of(&file, "fail");
    assert_eq!(ffails.len(), 1, "{file:?}");
    assert_eq!(ffails[0]["app"], "svc");
    ends_with_fail_then_down(&file, "svc", text);

    // Even `--force` does not start it.
    let (code, events) = w.run_to_end(&["--force"]);
    assert_eq!(code, Some(1));
    assert!(of(&events, "spawned").is_empty(), "{events:?}");
}

#[test]
fn the_same_app_with_a_venv_launches() {
    let w = world(AppKind::Python, None, VenvSetting::Auto);
    make_venv(&w.repo());
    let events = w.run_until_up();
    assert_eq!(of(&events, "all_up").len(), 1, "{events:?}");
    assert!(of(&events, "fail").is_empty(), "{events:?}");
    let info: Vec<&Value> = of(&events, "preflight");
    assert!(
        info.iter()
            .all(|e| e["level"] == "info" && e["text"].as_str().unwrap().starts_with("venv: ")),
        "{info:?}"
    );
    let _ = w.port;
}

/// `uv run --no-sync` uses the venv as it is: with none it makes an
/// empty one and the app dies on its first import. Issei gives every
/// `uv run` `--no-sync`, so an app started through `uv run` with no
/// venv is refused like `python …`, with the `uv sync` hint, whether
/// the flag was written or added.
#[test]
fn an_app_started_through_uv_run_no_sync_without_a_venv_is_refused() {
    for run in [
        ["uv", "run", "--no-sync", "python", "worker.py"].as_slice(),
        ["uv", "run", "python", "worker.py"].as_slice(),
    ] {
        let w = world(
            AppKind::Python,
            Some(run.iter().map(|s| s.to_string()).collect()),
            VenvSetting::Auto,
        );
        let events_file = w.path.join("events.jsonl");
        let (code, events) = w.run_to_end(&["--events", events_file.to_str().unwrap()]);
        assert_eq!(code, Some(1), "{run:?}: {events:?}");
        let no_venv: Vec<&Value> = of(&events, "preflight")
            .into_iter()
            .filter(|e| {
                e["level"] == "error"
                    && e["text"]
                        .as_str()
                        .unwrap()
                        .starts_with("python app: no venv found")
            })
            .collect();
        assert_eq!(no_venv.len(), 1, "{run:?}: {events:?}");
        let text = no_venv[0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("python app: no venv found for svc")
                && text.contains(&format!("run `uv sync` in {} first", w.repo().display())),
            "{text}"
        );
        assert!(of(&events, "spawned").is_empty(), "{events:?}");
        assert!(!w.repo().join(".venv").exists(), "uv never ran");
        ends_with_fail_then_down(&read_events(&events_file), "svc", text);
        // `--force` does not pass an error either.
        let (code, events) = w.run_to_end(&["--force"]);
        assert_eq!(code, Some(1));
        assert!(of(&events, "spawned").is_empty(), "{events:?}");
    }
}

/// The JSON lines of an events file.
fn read_events(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect()
}

/// The events end with a `fail` and then `down` (an end a reader
/// sees), and a `fail` of `app` says `reason`, the existing fields
/// only.
fn ends_with_fail_then_down(file: &[Value], app: &str, reason: &str) {
    let n = file.len();
    assert!(n >= 2, "{file:?}");
    assert_eq!(file[n - 1]["type"], "down", "{file:?}");
    assert_eq!(
        keys(&file[n - 1]),
        ["errors", "restored", "type"],
        "{file:?}"
    );
    assert_eq!(file[n - 2]["type"], "fail", "{file:?}");
    let f = of(file, "fail")
        .into_iter()
        .find(|f| f["app"] == app && f["reason"] == reason)
        .unwrap_or_else(|| panic!("no fail of {app} saying {reason}: {file:?}"));
    let k = keys(f);
    assert!(
        k == ["app", "reason", "type"] || k == ["app", "reason", "tail", "type"],
        "{f}"
    );
    assert_eq!(
        file.iter().filter(|e| e["type"] == "down").count(),
        1,
        "one end: {file:?}"
    );
}

/// Each way a launch declines before anything runs, with `--events`:
/// the exit code and the terminal's sentence as before, and the events
/// file ends with a `fail` saying the same, then `down`.
#[test]
fn every_refusal_ends_the_events_with_fail_then_down() {
    let stderr_line = |out: &std::process::Output| {
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        err.lines()
            .last()
            .unwrap_or_default()
            .strip_prefix("issei: ")
            .unwrap_or_else(|| panic!("{err}"))
            .to_string()
    };

    // A pre-flight error of the app's (its program is not there).
    let w = world(
        AppKind::Custom,
        Some(vec!["definitely-not-a-program-xyz".into()]),
        VenvSetting::Auto,
    );
    let ev = w.path.join("a.jsonl");
    let out = w
        .launch(&["--events", ev.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_line(&out),
        "pre-flight failed: svc: `definitely-not-a-program-xyz` not found"
    );
    ends_with_fail_then_down(
        &read_events(&ev),
        "svc",
        "`definitely-not-a-program-xyz` not found",
    );

    // 6.1.0: a pre-flight warning (an override file beside the .env) is
    // no refusal any more: `a_warning_never_stops_a_launch`.

    // Its port is taken.
    let w = world(AppKind::Custom, None, VenvSetting::Auto);
    let _held = std::net::TcpListener::bind(("127.0.0.1", w.port)).unwrap();
    let ev = w.path.join("c.jsonl");
    let out = w
        .launch(&["--events", ev.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    ends_with_fail_then_down(
        &read_events(&ev),
        "svc",
        &format!("port {} is already in use", w.port),
    );
    drop(_held);

    // Not the app's: an unknown profile, project or app, a store that
    // does not open. The `fail` names the profile or the slugs.
    let w = world(AppKind::Custom, None, VenvSetting::Auto);
    // A store folder that cannot be made (under a plain file): no key
    // is ever asked for.
    let file = w.path.join("store-file");
    std::fs::write(&file, "not a folder").unwrap();
    let not_a_dir = file.join("store");
    for (args, app, home) in [
        (vec!["launch", "--profile", "nope"], "nope", None),
        (vec!["launch", "zzz"], "zzz", None),
        (vec!["launch", "pyapp", "--apps", "nope"], "pyapp", None),
        (vec!["launch", "pyapp"], "pyapp", Some(&not_a_dir)),
    ] {
        let ev = w.path.join("d.jsonl");
        let mut c = w.cmd(&args);
        c.args(["--events", ev.to_str().unwrap()]);
        if let Some(h) = home {
            c.env("ISSEI_HOME", h);
        }
        let out = c.output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let said = stderr_line(&out);
        println!("{args:?}: {said}");
        ends_with_fail_then_down(&read_events(&ev), app, &said);
    }

    // A usage error once the file is open: exit 2, and the same end.
    for (extra, says) in [
        (
            vec!["--debug-apps", "nope"],
            "--debug-apps: no app `nope` in this launch (its apps: svc)",
        ),
        (
            vec!["--debug-apps", "svc", "--mode", "test"],
            "--debug-apps picks the debugged apps of a run; not with --mode debug (every app) or --mode test",
        ),
    ] {
        let ev = w.path.join("e.jsonl");
        let mut args = vec!["--force", "--events", ev.to_str().unwrap()];
        args.extend(extra.iter().copied());
        let out = w.launch(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{extra:?}");
        assert!(out.stdout.is_empty(), "{extra:?}: nothing on stdout");
        assert_eq!(stderr_line(&out), says);
        ends_with_fail_then_down(&read_events(&ev), "pyapp", says);
    }

    // The events file cannot be made: the refusal is as before (exit 1,
    // the reason on stderr), and no file.
    let ev = w.path.join("no-such-dir/f.jsonl");
    let out = w
        .launch(&["--events", ev.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr_line(&out).starts_with(&format!("--events {}: ", ev.display())),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!ev.exists());
    // … and with a usage error too, the usage error (exit 2).
    let out = w
        .launch(&[
            "--events",
            ev.to_str().unwrap(),
            "--debug-apps",
            "svc",
            "--mode",
            "debug",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// A start that fails in the supervisor (the program cannot be run):
/// its `fail`, the teardown, and `down` last, as always.
#[test]
fn a_spawn_failure_ends_the_events_with_down() {
    let w = world(AppKind::Custom, None, VenvSetting::Auto);
    let prog = w.repo().join("not-executable");
    std::fs::write(&prog, "#!/bin/sh\n").unwrap();
    {
        let db = Db::open(&w.home).unwrap();
        let p = db.get_project("pyapp").unwrap().unwrap();
        let mut a = p.apps[0].clone();
        a.run = vec![prog.display().to_string()];
        db.update_app(&a).unwrap();
    }
    let ev = w.path.join("events.jsonl");
    let (code, _) = w.run_to_end(&["--events", ev.to_str().unwrap()]);
    assert_eq!(code, Some(1));
    let file = read_events(&ev);
    let n = file.len();
    assert_eq!(file[n - 1]["type"], "down", "{file:?}");
    let fail = of(&file, "fail");
    assert_eq!(fail.len(), 1, "{file:?}");
    assert_eq!(fail[0]["app"], "svc");
    assert!(
        fail[0]["reason"].as_str().unwrap().starts_with("spawn: "),
        "{}",
        fail[0]
    );
    assert_eq!(of(&file, "planned").len(), 1, "{file:?}");
}

#[test]
fn venv_off_is_not_blocked() {
    let w = world(AppKind::Python, None, VenvSetting::Off);
    let events = w.run_until_up();
    assert_eq!(of(&events, "all_up").len(), 1, "{events:?}");
    assert!(
        !of(&events, "preflight")
            .iter()
            .any(|e| e["level"] == "error" || e["level"] == "warn"),
        "{events:?}"
    );
}

/// 6.1.0, the owner's rule: "it should not police the app startup it
/// should just copy over what it finds in env. the app will give the
/// error." A key the app marks required left blank, a certificate path
/// that does not exist, and a pre-flight warning of Issei's own (an
/// override file beside the .env): the launch goes ahead, no finding of
/// any level names those keys, and the app gets the values as stored
/// (the path as it is; the blank one unset, as a blank value always is).
/// The app here checks its own env and exits 0 only when it is so.
#[test]
fn the_apps_values_go_to_it_as_stored_and_nothing_is_said_of_them() {
    let check = "test \"$SSL_CERT_FILE\" = /nonexistent/certs/local.pem || exit 7; \
                 test -z \"${TLS_CERT+set}\" || exit 8; \
                 test ! -e \"$SSL_CERT_FILE\" || exit 9; \
                 echo 'the app reads its own env'";
    let w = world_with(
        AppKind::Custom,
        Some(vec!["sh".into(), "-c".into(), check.into()]),
        VenvSetting::Auto,
        |a| {
            a.role = AppRole::Task;
            a.required_keys = vec!["TLS_CERT".into(), "SSL_CERT_FILE".into()];
        },
    );
    {
        let db = Db::open(&w.home).unwrap();
        let p = db.get_project("pyapp").unwrap().unwrap();
        let id = p.apps[0].id.unwrap();
        for (k, v) in [
            ("TLS_CERT", ""),
            ("SSL_CERT_FILE", "/nonexistent/certs/local.pem"),
        ] {
            db.env_upsert(id, EnvName::Local, &EnvVar::new(k, v))
                .unwrap();
        }
    }
    std::fs::write(w.repo().join(".env.local"), "X=1\n").unwrap();
    let ev = w.path.join("events.jsonl");
    // No `--force`: a warning never stops a launch. The task's `done` is
    // its exit 0 (its own checks of its env passed); then the set is up.
    let (events, code) = w.run_until_up_with(&["--events", ev.to_str().unwrap()]);
    println!("exit after SIGTERM: {code:?}");
    assert!(of(&events, "fail").is_empty(), "{events:?}");
    assert_eq!(of(&events, "done").len(), 1, "{events:?}");
    assert_eq!(of(&events, "all_up").len(), 1, "{events:?}");
    assert_eq!(code, Some(0), "{events:?}");
    let pre = of(&events, "preflight");
    assert!(
        pre.iter().any(|e| e["level"] == "warn"
            && e["text"].as_str().is_some_and(|t| t.contains(".env.local"))),
        "the warning is still said: {pre:?}"
    );
    for e in &pre {
        let t = e.to_string();
        assert!(
            !t.contains("TLS_CERT") && !t.contains("SSL_CERT_FILE") && !t.contains("required"),
            "{t}"
        );
    }
    let file = read_events(&ev);
    assert!(of(&file, "fail").is_empty(), "{file:?}");
    assert_eq!(of(&file, "down").len(), 1, "{file:?}");
}

const SECRET: &str = "fake-secret-4242";

#[test]
fn an_app_that_dies_leaves_its_last_lines_in_its_fail_event_masked() {
    let script = "echo 'starting worker'; \
                  echo 'Traceback (most recent call last):' >&2; \
                  echo '  File \"app.py\", line 3, in <module>' >&2; \
                  echo \"KeyError: bad token $API_TOKEN\" >&2; \
                  exit 1";
    let w = world(
        AppKind::Custom,
        Some(vec!["sh".into(), "-c".into(), script.into()]),
        VenvSetting::Auto,
    );
    {
        let db = Db::open(&w.home).unwrap();
        let p = db.get_project("pyapp").unwrap().unwrap();
        let mut v = EnvVar::new("API_TOKEN", SECRET);
        v.secret = true;
        db.env_upsert(p.apps[0].id.unwrap(), EnvName::Local, &v)
            .unwrap();
    }
    let events_file = w.path.join("events.jsonl");
    let (code, events) = w.run_to_end(&["--events", events_file.to_str().unwrap()]);
    assert_eq!(code, Some(1), "{events:?}");
    let file: Vec<Value> = std::fs::read_to_string(&events_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    for evs in [&events, &file] {
        let fails = of(evs, "fail");
        assert_eq!(fails.len(), 1, "{evs:?}");
        let f = fails[0];
        println!("{f}");
        // The existing fields as they were; one added: `tail`.
        assert_eq!(keys(f), ["app", "reason", "tail", "type"]);
        assert_eq!(f["app"], "svc");
        assert_eq!(f["reason"], "service exited (code 1)");
        let tail: Vec<&str> = f["tail"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        for want in [
            "Traceback (most recent call last):",
            "  File \"app.py\", line 3, in <module>",
            "KeyError: bad token ********",
            "starting worker",
        ] {
            assert!(tail.contains(&want), "{want}: {tail:?}");
        }
        assert!(!f.to_string().contains(SECRET), "{f}");
    }
}
