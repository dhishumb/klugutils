//! Why a start failed, from the CLI: a Python app with no venv is a
//! pre-flight failure (nothing starts, one `fail` event names it), and
//! an app that dies while starting leaves its own last lines in its
//! `fail` event (`tail`, secrets masked; `app` and `reason` as before).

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
    let base = 40000 + (std::process::id() % 15000) as u16;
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
        let mut c = Command::new(ISSEI);
        c.args(["launch", "pyapp", "--json"])
            .args(extra)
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
        let mut child = self
            .launch(&[])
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
        let _ = child.wait();
        let _ = reader.join();
        seen.extend(rx.try_iter());
        seen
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
    // The events file carries the same one `fail`.
    let file: Vec<Value> = std::fs::read_to_string(&events_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let ffails = of(&file, "fail");
    assert_eq!(ffails.len(), 1, "{file:?}");
    assert_eq!(ffails[0]["app"], "svc");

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

#[test]
fn an_app_started_through_uv_run_without_a_venv_is_not_blocked() {
    let w = world(
        AppKind::Python,
        Some(vec![
            "uv".into(),
            "run".into(),
            "python".into(),
            "main.py".into(),
        ]),
        VenvSetting::Auto,
    );
    let (_code, events) = w.run_to_end(&[]);
    let pre = of(&events, "preflight");
    assert!(
        !pre.iter().any(|e| e["level"] == "error"),
        "no pre-flight error: {events:?}"
    );
    assert!(
        pre.iter().any(|e| e["level"] == "warn"
            && e["text"]
                .as_str()
                .unwrap()
                .starts_with("python app: no venv found")),
        "the old warning stays: {events:?}"
    );
    assert!(of(&events, "fail").is_empty(), "{events:?}");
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
