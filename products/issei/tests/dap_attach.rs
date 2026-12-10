//! The attach a GUI editor makes, proved without one: `issei launch
//! --mode debug` starts the `dap-py` fixture under the venv's own
//! debugpy, and `scripts/dap-attach.py` (a DAP client of its own,
//! standard library only) attaches to the port `debug_ready` names the
//! way VS Code's Python debugger does for a `connect` attach: initialize,
//! attach with `connect` / `pathMappings` / `justMyCode`, setBreakpoints
//! on the handler's line, configurationDone; then an HTTP request stops
//! there (`stopped`, the source path and line read from the top frame),
//! `continue` lets the response through.
//!
//! The venv with debugpy is built by `uv` in a temp copy of the fixture.
//! With no `uv`, no Python or no network that build fails and the test
//! says `SKIP` and passes: plain `cargo test` never depends on the
//! network. No editor, window or clipboard is touched; HOME, ISSEI_HOME
//! and KLUG_HOME are temp dirs; every process started is stopped and
//! checked gone.

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use issei::model::{App, AppKind, AppRole, DebugKind, EnvName, EnvVar, Project};
use serde_json::Value;

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A port for an app's HTTP side, outside the ephemeral range and the
/// debug bases (as `tests/cli.rs` picks them), checked with a connect.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // A stride per process so parallel test binaries do not overlap.
    let base = 30000 + (std::process::id() % 200) as u16 * 50;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::SeqCst);
        let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
            return port;
        }
    }
}

/// Run `cmd` to its end within `limit`; `Err` = why not (killed when
/// it overran).
fn run_bounded(mut cmd: Command, limit: Duration) -> Result<(), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{e}"))?;
    let deadline = Instant::now() + limit;
    loop {
        if let Some(s) = child.try_wait().map_err(|e| format!("{e}"))? {
            if s.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                use std::io::Read;
                let _ = e.read_to_string(&mut err);
            }
            return Err(format!("{s}: {}", err.trim()));
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no answer in {}s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A temp copy of the fixture at `dir` with `.venv` holding debugpy, or
/// why it could not be made.
fn fixture_with_debugpy(dir: &Path, scratch: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for f in ["app.py", "pyproject.toml"] {
        std::fs::copy(
            manifest().join("tests/fixtures/dap-py").join(f),
            dir.join(f),
        )
        .map_err(|e| e.to_string())?;
    }
    let uv = |args: &[&str]| {
        let mut c = Command::new("uv");
        c.args(args)
            .current_dir(dir)
            .env("HOME", scratch)
            .env_remove("VIRTUAL_ENV")
            .env("UV_PROJECT_ENVIRONMENT", "");
        // A cache the developer set is used (it may hold debugpy, so no
        // network is needed); else one in the scratch dir.
        if std::env::var_os("UV_CACHE_DIR").is_none() {
            c.env("UV_CACHE_DIR", scratch.join("uv-cache"));
        }
        c
    };
    run_bounded(uv(&["venv", "--quiet", ".venv"]), Duration::from_secs(120))
        .map_err(|e| format!("uv venv: {e}"))?;
    run_bounded(
        uv(&[
            "pip",
            "install",
            "--quiet",
            "--python",
            ".venv/bin/python",
            "debugpy",
        ]),
        Duration::from_secs(180),
    )
    .map_err(|e| format!("uv pip install debugpy: {e}"))
}

/// The fixture's breakpoint line: the one marked `# BREAK`.
fn break_line() -> usize {
    let text = std::fs::read_to_string(manifest().join("tests/fixtures/dap-py/app.py")).unwrap();
    text.lines().position(|l| l.contains("# BREAK")).unwrap() + 1
}

/// Store project `slug` at `root`: one Python service `python app.py`
/// (debugged through the venv's debugpy, the debug command derived), its
/// HTTP port `port` in PORT, its name in APP_NAME.
fn store_project(home: &Path, slug: &str, root: &Path, port: u16) {
    let mut app = App::new("web", ".", AppKind::Python);
    app.role = AppRole::Service;
    app.run = vec!["python".into(), "app.py".into()];
    app.debug_kind = DebugKind::Debugpy;
    app.port_key = Some("PORT".into());
    app.default_port = Some(port);
    let mut p = Project {
        id: None,
        slug: slug.into(),
        name: slug.into(),
        root: root.to_path_buf(),
        apps: vec![app],
        added_at: String::new(),
    };
    let db = issei::db::Db::open(&home.join("issei")).unwrap();
    db.insert_project(&mut p).unwrap();
    let id = p.apps[0].id.unwrap();
    for (k, v) in [("PORT", port.to_string()), ("APP_NAME", slug.to_string())] {
        db.env_upsert(id, EnvName::Local, &EnvVar::new(k, v))
            .unwrap();
    }
}

/// `issei launch <slugs> --mode debug --json`, its events read on a
/// thread.
struct Launch {
    child: Child,
    rx: mpsc::Receiver<Value>,
    seen: Vec<Value>,
}

impl Launch {
    fn start(home: &Path, slugs: &[&str], extra: &[&str]) -> Launch {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_issei"));
        cmd.arg("launch")
            .args(slugs)
            .args(["--mode", "debug", "--force", "--json"])
            .args(extra)
            .env("HOME", home)
            .env("ISSEI_HOME", home.join("issei"))
            .env("KLUG_HOME", home.join("klug"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && tx.send(v).is_err()
                {
                    break;
                }
            }
        });
        Launch {
            child,
            rx,
            seen: Vec::new(),
        }
    }

    /// Events until one of `ty` (panics on `fail` or the deadline).
    fn until(&mut self, ty: &str, deadline: Instant) -> Value {
        if let Some(v) = self.seen.iter().find(|e| e["type"] == ty) {
            return v.clone();
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let v = self
                .rx
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {ty} event; seen: {:?}", self.seen));
            self.seen.push(v.clone());
            assert_ne!(v["type"], "fail", "the launch failed: {:?}", self.seen);
            if v["type"] == ty {
                return v;
            }
        }
    }

    /// The `debug_ready` of each app, by app id.
    fn ready(&mut self, deadline: Instant) -> Vec<Value> {
        self.until("all_up", deadline);
        self.seen
            .iter()
            .filter(|e| e["type"] == "debug_ready")
            .cloned()
            .collect()
    }

    /// SIGTERM, as a launcher stops it: `down` comes and it exits 0.
    fn stop(mut self, deadline: Instant) {
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(self.child.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        self.until("down", deadline);
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                assert!(s.success(), "{s}");
                break;
            }
            assert!(Instant::now() < deadline, "issei did not exit");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        // A failed assertion still stops the run (issei stops its apps).
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(self.child.id() as i32),
                nix::sys::signal::Signal::SIGTERM,
            );
            let deadline = Instant::now() + Duration::from_secs(20);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// `scripts/dap-attach.py` with `args`, its one JSON report.
fn dap_attach(python: &Path, args: &[String]) -> Value {
    let out = Command::new(python)
        .arg("-I")
        .arg(manifest().join("scripts/dap-attach.py"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).unwrap_or_else(|e| {
        panic!(
            "{e}: {text}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn target(ready: &Value, http: u16) -> String {
    format!(
        "{},{},http://127.0.0.1:{http}/",
        ready["port"],
        ready["cwd"].as_str().unwrap()
    )
}

/// Every process whose command line names `dir`: none may be left.
fn left_in(dir: &Path) -> String {
    let out = Command::new("pgrep")
        .arg("-fl")
        .arg(dir.to_string_lossy().as_ref())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn listening(port: u64) -> bool {
    Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The stopped frame of one target: the fixture's file under `cwd`, the
/// marked line, and the answer the app gave after `continue`.
fn assert_stopped(t: &Value, cwd: &Path, name: &str, line: usize) {
    assert_eq!(t["attached"], true, "{t}");
    assert_eq!(t["breakpoints"][0]["verified"], true, "{t}");
    assert_eq!(t["stopped"]["reason"], "breakpoint", "{t}");
    assert_eq!(
        t["stopped"]["path"].as_str(),
        Some(cwd.join("app.py").to_str().unwrap()),
        "{t}"
    );
    assert_eq!(t["stopped"]["line"], line, "{t}");
    assert_eq!(t["stopped"]["name"], "do_GET", "{t}");
    assert_eq!(t["response"]["status"], 200, "{t}");
    assert_eq!(t["response"]["body"], format!("hello from {name}\n"), "{t}");
}

#[test]
fn an_editor_attaches_to_a_debugged_app_as_vs_code_does() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let (a, b) = (base.join("alpha"), base.join("beta"));
    for dir in [&a, &b] {
        if let Err(why) = fixture_with_debugpy(dir, &home) {
            eprintln!(
                "SKIP an_editor_attaches_to_a_debugged_app_as_vs_code_does: no venv with debugpy ({why}); \
                 needs uv and, without a cache holding debugpy, the network"
            );
            return;
        }
    }
    let python = a.join(".venv/bin/python");
    let line = break_line();
    let (pa, pb) = (free_port(), free_port());
    store_project(&home, "alpha", &a, pa);
    store_project(&home, "beta", &b, pb);
    let deadline = Instant::now() + Duration::from_secs(120);

    // One app: attached with Issei's own pathMappings (`remoteRoot: .`,
    // what its launch.json entry says), then with both roots absolute.
    let mut run = Launch::start(&home, &["alpha"], &[]);
    let ready = run.ready(deadline);
    assert_eq!(ready.len(), 1, "{:?}", run.seen);
    assert_eq!(ready[0]["adapter"], "debugpy");
    let port = ready[0]["port"].as_u64().unwrap();
    let args = |extra: &[&str]| {
        let mut v = vec![
            "--file".to_string(),
            "app.py".into(),
            "--line".into(),
            line.to_string(),
            "--target".into(),
            target(&ready[0], pa),
            "--timeout".into(),
            "20".into(),
        ];
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    };
    for extra in [&["--remote-root", "."][..], &[][..]] {
        let r = dap_attach(&python, &args(extra));
        assert_stopped(&r["targets"][0], &a, "alpha", line);
    }

    // The configuration Issei hands out to paste (`issei debug
    // attach-config`), used as VS Code would: its `connect` port and its
    // `pathMappings`.
    let out = Command::new(env!("CARGO_BIN_EXE_issei"))
        .env("HOME", &home)
        .env("ISSEI_HOME", home.join("issei"))
        .env("KLUG_HOME", home.join("klug"))
        .args(["debug", "attach-config", "alpha", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got: Value = serde_json::from_slice(&out.stdout).unwrap();
    let cfg = &got[0]["config"];
    assert_eq!(got[0]["listening"], true, "{got}");
    assert_eq!(cfg["type"], "debugpy", "{cfg}");
    assert_eq!(cfg["connect"]["port"].as_u64(), Some(port), "{cfg}");
    let map = &cfg["pathMappings"][0];
    let pasted = vec![
        "--file".to_string(),
        "app.py".into(),
        "--line".into(),
        line.to_string(),
        "--target".into(),
        format!(
            "{},{},http://127.0.0.1:{pa}/",
            cfg["connect"]["port"],
            map["localRoot"].as_str().unwrap()
        ),
        "--remote-root".into(),
        map["remoteRoot"].as_str().unwrap().to_string(),
        "--timeout".into(),
        "20".into(),
    ];
    let r = dap_attach(&python, &pasted);
    assert_stopped(&r["targets"][0], &a, "alpha", line);

    // A second client while the first is stopped at the breakpoint:
    // debugpy refuses its attach and the first carries on.
    let r = dap_attach(&python, &args(&["--second-client"]));
    assert_stopped(&r["targets"][0], &a, "alpha", line);
    let second = &r["second_client"];
    let refused = second["after_attach"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["command"] == "attach")
        .unwrap_or_else(|| panic!("{second}"));
    assert_eq!(refused["success"], false, "{second}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("already being debugged"),
        "{second}"
    );
    // And it still takes a client after both are gone.
    let r = dap_attach(&python, &args(&[]));
    assert_stopped(&r["targets"][0], &a, "alpha", line);
    run.stop(deadline);
    assert!(!listening(port), "debug port {port} released");

    // Two projects in one launch, two clients at once (VS Code's
    // compound): each stops in its own file.
    let mut run = Launch::start(&home, &["alpha", "beta"], &[]);
    let ready = run.ready(deadline);
    assert_eq!(ready.len(), 2, "{:?}", run.seen);
    let of = |app: &str| ready.iter().find(|r| r["app"] == app).unwrap().clone();
    let (ra, rb) = (of("alpha/web"), of("beta/web"));
    assert_ne!(ra["port"], rb["port"]);
    let r = dap_attach(
        &python,
        &[
            "--file".into(),
            "app.py".into(),
            "--line".into(),
            line.to_string(),
            "--target".into(),
            target(&ra, pa),
            "--target".into(),
            target(&rb, pb),
            "--remote-root".into(),
            ".".into(),
            "--timeout".into(),
            "20".into(),
        ],
    );
    assert_stopped(&r["targets"][0], &a, "alpha", line);
    assert_stopped(&r["targets"][1], &b, "beta", line);
    let ports = [ra["port"].as_u64().unwrap(), rb["port"].as_u64().unwrap()];
    run.stop(deadline);
    for p in ports {
        assert!(!listening(p), "debug port {p} released");
    }

    // `--debug-wait`: the app runs no line before the client attaches.
    let mut run = Launch::start(&home, &["alpha"], &["--debug-wait"]);
    let ready = run.until("debug_ready", deadline);
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, pa));
    assert!(
        std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_err(),
        "nothing serves before the debugger is attached"
    );
    let r = dap_attach(
        &python,
        &[
            "--file".into(),
            "app.py".into(),
            "--line".into(),
            line.to_string(),
            "--target".into(),
            target(&ready, pa),
            "--timeout".into(),
            "20".into(),
        ],
    );
    assert_stopped(&r["targets"][0], &a, "alpha", line);
    run.stop(deadline);

    // An editor that stays attached when the run stops (Kludge 8.15
    // before its fix did): debugpy's adapter, detached from the app's
    // group, would keep the port for it. The run's teardown stops it:
    // the port is free and the client sees the end of the stream.
    let mut run = Launch::start(&home, &["alpha"], &[]);
    let ready = run.ready(deadline);
    let port = ready[0]["port"].as_u64().unwrap() as u16;
    let mut client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    for (i, cmd) in ["initialize", "attach", "configurationDone"]
        .iter()
        .enumerate()
    {
        let body = serde_json::json!({"seq": i + 1, "type": "request", "command": cmd,
            "arguments": {"adapterID": "debugpy", "justMyCode": false}})
        .to_string();
        use std::io::Write;
        write!(client, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }
    std::thread::sleep(Duration::from_millis(500));
    assert!(listening(port as u64), "the adapter serves the held client");
    run.stop(deadline);
    assert!(
        !listening(port as u64),
        "debug port {port} released with a client still attached"
    );
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut buf = [0u8; 65536];
    let eof = loop {
        use std::io::Read;
        match client.read(&mut buf) {
            Ok(0) => break true,
            Ok(_) => continue,
            Err(_) => break false,
        }
    };
    assert!(eof, "the held client sees the end of the stream");

    assert_eq!(left_in(&base), "", "every process started is gone");
}

#[test]
fn the_dap_client_script_is_plain_python() {
    // Standard library only, so it runs on any python3 the test finds.
    let text = std::fs::read_to_string(manifest().join("scripts/dap-attach.py")).unwrap();
    for l in text
        .lines()
        .filter(|l| l.starts_with("import ") || l.starts_with("from "))
    {
        let m = l
            .split_whitespace()
            .nth(1)
            .unwrap()
            .split('.')
            .next()
            .unwrap();
        assert!(
            [
                "argparse",
                "json",
                "os",
                "socket",
                "sys",
                "threading",
                "time",
                "urllib"
            ]
            .contains(&m),
            "{l}"
        );
    }
}
