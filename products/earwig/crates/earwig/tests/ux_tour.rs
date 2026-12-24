//! Screenshot tour of the Overview tab, the Logs explanations, the restart
//! and enable-capture dialogs, the launched-program console, request rows
//! from access logs, the reduced-mode banner, the running tap and the
//! coloured tabs and badges: the real app shell driven headlessly with
//! egui_kittest, rendered with wgpu to PNG files.
//!
//! ```sh
//! cargo test -p earwig --test ux_tour -- --nocapture
//! ```
//!
//! Writes `target/ux-tour/*.png` and `assertions.txt`. The sessions are
//! demo sessions ([`Session::open_demo`]): they look live but watch no
//! process, and refuse every action on one (restart, tap, environment),
//! so clicking those buttons shows the refusal. "Enable full capture" runs
//! with a fake administrator prompt that only records the call.

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use earwig::app::tour::Shell;
use earwig_core::admin::AdminRunner;
use earwig_core::overview::{ProcArgs, ProcBrief, ProcessOverview, ResourceSample};
use earwig_core::{LogRecord, LogSource, RestartPlan, Session, SessionExport, TapStatus, logparse};
use earwig_ui::{ListenerPicker, SessionView, Tab};
use egui::accesskit::Role;
use egui::{Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{AccessKitNode, NodeT, Queryable};
use serde_json::json;

type H = Harness<'static, Shell>;

const BASE: u64 = support::BASE;

fn out_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ux-tour");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        if e.path().extension().is_some_and(|x| x == "png") {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    dir
}

// ---------------------------------------------------------------- data

/// Pids above macOS's largest (99998): no real process has them.
const PY_PID: u32 = 100_101;
const WEB_PID: u32 = 100_201;
const RUST_PID: u32 = 100_301;
const PG_PID: u32 = 100_401;

fn brief(pid: u32, ppid: u32, name: &str, command: &str) -> serde_json::Value {
    json!({"pid": pid, "ppid": ppid, "name": name, "command": command, "uid": 501, "pgid": PY_PID - 1})
}

fn history(n: u64, cpu: impl Fn(u64) -> u32, mem: impl Fn(u64) -> u64) -> Vec<ResourceSample> {
    (0..n)
        .map(|i| {
            serde_json::from_value(json!({
                "ts_ms": BASE + i * 1000,
                "cpu_tenths": cpu(i),
                "cpu_time_ms": 1200 + i * 9,
                "footprint_bytes": mem(i),
                "resident_bytes": mem(i) + 14_000_000,
                "threads": 6, "open_files": 11, "sockets": 3,
            }))
            .unwrap()
        })
        .collect()
}

fn overview(v: serde_json::Value) -> ProcessOverview {
    serde_json::from_value(v).expect("overview fixture")
}

fn env_names() -> serde_json::Value {
    json!([
        "HOME",
        "LANG",
        "LOGNAME",
        "OPENAI_API_KEY",
        "PATH",
        "PWD",
        "SHELL",
        "SHLVL",
        "TERM",
        "TERM_PROGRAM",
        "TMPDIR",
        "USER",
        "UV",
        "VIRTUAL_ENV",
        "XPC_FLAGS",
        "__CF_USER_TEXT_ENCODING"
    ])
}

/// The user's case: a FastAPI app started with `uv run server.py` in a
/// terminal, attached in reduced mode. Output on the terminal.
fn python_app() -> SessionExport {
    let mut e = support::empty_session();
    e.info.process.pid = PY_PID;
    e.info.process.name = "python3.13".into();
    e.info.process.command = ".venv/bin/python3 server.py".into();
    e.info.session = format!("{PY_PID}-{BASE}");
    let tty = json!({"kind": "terminal", "path": "/dev/ttys012"});
    e.overview = Some(overview(json!({
        "ts_ms": BASE + 120_000,
        "process": {
            "pid": PY_PID, "name": "python3.13",
            "parent": brief(PY_PID - 1, 4100, "uv", "uv run server.py"),
            "user": "dev", "uid": 501,
            "executable": "/Users/dev/.local/share/uv/python/cpython-3.13.5-macos-aarch64-none/bin/python3.13",
            "argv": [".venv/bin/python3", "server.py"],
            "cwd": "/Users/dev/source/python/apiserver",
            "started_ms": BASE, "state": "sleeping",
            "stdin": tty, "stdout": tty, "stderr": tty, "tty": "/dev/ttys012",
            "pgid": PY_PID - 1,
            "lineage": [brief(PY_PID - 1, 4100, "uv", "uv run server.py"), brief(4100, 4000, "zsh", "-zsh")],
        },
        "resources": {"ts_ms": BASE + 119_000, "cpu_tenths": 3, "cpu_time_ms": 2350,
                      "resident_bytes": 56_200_000, "footprint_bytes": 40_200_000,
                      "threads": 6, "open_files": 11, "sockets": 3},
        "network": {"listening": [{"port": 8000, "address": "127.0.0.1", "pid": PY_PID}],
                    "inbound_open": 1, "outbound_open": 2,
                    "top_remotes": [
                        {"name": "dynamodb.us-west-2.amazonaws.com:443", "service": "AWS DynamoDB (us-west-2)", "connections": 2},
                        {"name": "localhost:53012", "connections": 1}]},
        "code": {
            "runtime": {"kind": "python", "version": "3.13.5",
                        "interpreter": "/Users/dev/.local/share/uv/python/cpython-3.13.5-macos-aarch64-none/bin/python3.13",
                        "venv": "/Users/dev/source/python/apiserver/.venv"},
            "frameworks": ["uvicorn", "fastapi"],
            "project": {"root": "/Users/dev/source/python/apiserver", "name": "apiserver",
                        "markers": ["pyproject.toml", "uv.lock"],
                        "git": {"branch": "main", "commit": "4e1c9a2", "dirty": true,
                                "root": "/Users/dev/source/python/apiserver"}},
            "entry": "server.py",
            "source_files": ["server.py", "app/routes.py", "app/models.py"],
            "source_note": "Python: only the files it holds open are listed (modules already imported are not)",
        },
        "env": {"names": env_names()},
    })));
    // A CPU bump two thirds in, memory creeping up.
    e.resources = history(
        120,
        |i| {
            if (70..80).contains(&i) {
                180 + (i as u32 % 5) * 40
            } else {
                2 + (i as u32 % 4)
            }
        },
        |i| 38_000_000 + i * 18_000,
    );
    e
}

fn log(id: u64, pid: u32, ts: u64, line: &str, stderr: bool) -> LogRecord {
    let p = logparse::parse_line(line);
    // As a live session does: the message, else the whole line.
    let access = logparse::parse_access(&p.message).or_else(|| logparse::parse_access(&p.raw));
    LogRecord {
        id,
        pid,
        ts_ms: p.ts_ms.unwrap_or(ts),
        level: p.level,
        source: if stderr {
            LogSource::Stderr
        } else {
            LogSource::Stdout
        },
        target: p.target,
        message: p.message,
        fields: p.fields,
        format: p.format,
        raw: p.raw,
        access,
    }
}

/// A program started under earwig (reduced mode): its output is read, the
/// uvicorn access lines become request rows, and a tap is running.
fn launched_app() -> SessionExport {
    let mut e = support::empty_session();
    e.info.process.pid = WEB_PID;
    e.info.process.name = "uvicorn".into();
    e.info.process.command = "uv run uvicorn shop.main:app --port 8000 --reload".into();
    e.info.launched = true;
    e.info.session = format!("{WEB_PID}-{BASE}");
    let lines: &[(&str, bool)] = &[
        (
            "INFO:     Will watch for changes in these directories: ['/Users/dev/shop']",
            true,
        ),
        (
            "INFO:     Uvicorn running on http://127.0.0.1:8000 (Press CTRL+C to quit)",
            true,
        ),
        (
            "INFO:     Started reloader process [100200] using WatchFiles",
            true,
        ),
        ("INFO:     Started server process [100201]", true),
        ("INFO:     Waiting for application startup.", true),
        ("INFO:     Application startup complete.", true),
        (
            "INFO:     127.0.0.1:53012 - \"GET /api/items HTTP/1.1\" 200 OK",
            false,
        ),
        (
            "INFO:     127.0.0.1:53012 - \"GET /api/items/42 HTTP/1.1\" 200 OK",
            false,
        ),
        (
            "INFO:     127.0.0.1:53014 - \"POST /api/orders HTTP/1.1\" 201 Created",
            false,
        ),
        (
            "WARNING:  slow query: SELECT * FROM orders WHERE customer_id = $1 (412 ms)",
            true,
        ),
        (
            "INFO:     127.0.0.1:53014 - \"GET /api/orders/1042 HTTP/1.1\" 404 Not Found",
            false,
        ),
        (
            "INFO:     127.0.0.1:53016 - \"DELETE /api/cart/7 HTTP/1.1\" 204 No Content",
            false,
        ),
        (
            "INFO:     127.0.0.1:53016 - \"PATCH /api/cart/7 HTTP/1.1\" 422 Unprocessable Entity",
            false,
        ),
        ("ERROR:    Exception in ASGI application", true),
        ("Traceback (most recent call last):", true),
        (
            "  File \"/Users/dev/shop/shop/main.py\", line 88, in checkout",
            true,
        ),
        ("KeyError: 'payment_method'", true),
        (
            "INFO:     127.0.0.1:53018 - \"POST /api/checkout HTTP/1.1\" 500 Internal Server Error",
            false,
        ),
        (
            "INFO:     127.0.0.1:53020 - \"GET /healthz HTTP/1.1\" 200 OK",
            false,
        ),
        (
            "INFO:     127.0.0.1:53022 - \"GET /api/items?page=2 HTTP/1.1\" 200 OK",
            false,
        ),
    ];
    e.logs = lines
        .iter()
        .enumerate()
        .map(|(i, (l, err))| log(i as u64 + 1, WEB_PID, BASE + i as u64 * 1_700, l, *err))
        .collect();
    e.tap = Some(
        serde_json::from_value::<TapStatus>(json!({
            "running": true, "listen": "127.0.0.1:52811", "upstream": "127.0.0.1:8000",
            "connections": 3, "requests": 7
        }))
        .unwrap(),
    );
    let pipe = json!({"kind": "pipe", "peer": {"pid": 77001, "ppid": 1, "name": "earwig", "command": "earwig"}});
    e.overview = Some(overview(json!({
        "ts_ms": BASE + 60_000,
        // A launched launcher (`uv run`) is described by the app it
        // started: the overview is the listening Python child's.
        "process": {
            "pid": WEB_PID + 1, "name": "python3.12", "user": "dev", "uid": 501,
            "argv": ["python3.12", "-m", "uvicorn", "shop.main:app", "--port", "8000", "--reload"],
            "cwd": "/Users/dev/shop", "started_ms": BASE, "state": "sleeping",
            "parent": brief(WEB_PID, 77001, "uv", "uv run uvicorn shop.main:app --port 8000 --reload"),
            "stdin": {"kind": "null", "path": "/dev/null"}, "stdout": pipe, "stderr": pipe,
        },
        "resources": {"ts_ms": BASE + 59_000, "cpu_tenths": 12, "cpu_time_ms": 800,
                      "resident_bytes": 18_000_000, "footprint_bytes": 9_000_000,
                      "threads": 4, "open_files": 9, "sockets": 0},
        "network": {"listening": [{"port": 8000, "address": "127.0.0.1", "pid": WEB_PID + 1}]},
        "code": {"runtime": {"kind": "python", "version": "3.12.8"}, "frameworks": ["uvicorn", "fastapi"],
                 "project": {"root": "/Users/dev/shop", "name": "shop", "markers": ["pyproject.toml"],
                             "git": {"branch": "checkout-fix", "commit": "b81f03d", "dirty": false}},
                 "entry": "shop.main:app"},
        "env": {"names": env_names()},
    })));
    e.resources = history(60, |i| 5 + (i as u32 * 7) % 30, |i| 9_000_000 + i * 50_000);
    e
}

/// A native Rust binary with packet capture: symbols, a project, git.
fn rust_app() -> SessionExport {
    let mut e = support::empty_session();
    e.info.process.pid = RUST_PID;
    e.info.process.name = "orders-api".into();
    e.info.process.command = "target/debug/orders-api --config config/dev.toml".into();
    e.info.capabilities = support::full_caps();
    e.info.session = format!("{RUST_PID}-{BASE}");
    let file = json!({"kind": "file", "path": "/Users/dev/shop/logs/orders-api.log"});
    e.overview = Some(overview(json!({
        "ts_ms": BASE + 30_000,
        "process": {
            "pid": RUST_PID, "name": "orders-api", "user": "dev", "uid": 501,
            "parent": brief(4300, 4000, "cargo", "cargo watch -x run"),
            "executable": "/Users/dev/shop/target/debug/orders-api",
            "argv": ["target/debug/orders-api", "--config", "config/dev.toml"],
            "cwd": "/Users/dev/shop", "started_ms": BASE, "state": "running",
            "stdin": {"kind": "null", "path": "/dev/null"}, "stdout": file, "stderr": file,
        },
        "resources": {"ts_ms": BASE + 29_000, "cpu_tenths": 241, "cpu_time_ms": 15_400,
                      "resident_bytes": 210_000_000, "footprint_bytes": 182_000_000,
                      "threads": 18, "open_files": 41, "sockets": 22},
        "network": {"listening": [{"port": 8080, "address": "0.0.0.0", "pid": RUST_PID},
                                  {"port": 9100, "address": "127.0.0.1", "pid": RUST_PID}],
                    "inbound_open": 6, "outbound_open": 14,
                    "top_remotes": [
                        {"name": "db.internal:5432", "service": "Postgres", "connections": 8},
                        {"name": "s3.us-east-1.amazonaws.com:443", "service": "AWS S3 (us-east-1)", "connections": 3},
                        {"name": "cache.internal:6379", "service": "Redis", "connections": 3}]},
        "code": {
            "runtime": {"kind": "rust", "version": "rustc 1.92.0"},
            "frameworks": ["axum", "tokio"],
            "project": {"root": "/Users/dev/shop", "name": "orders-api", "markers": ["Cargo.toml", "Cargo.lock"],
                        "git": {"branch": "main", "commit": "9d2e6f1", "dirty": false}},
            "symbols": {"symbols": 48211, "dwarf_in_binary": false,
                        "dsym": "/Users/dev/shop/target/debug/orders-api.dSYM",
                        "summary": "48211 symbols; debug info in orders-api.dSYM (file and line numbers in profiles)"},
            "source_files": [],
            "source_note": "compiled: source files are not open at run time (debug info names them)",
        },
        "env": {"names": env_names()},
    })));
    e.resources = history(
        30,
        |i| 200 + (i as u32 * 13) % 90,
        |i| 170_000_000 + i * 400_000,
    );
    e
}

/// Another user's process: most sections cannot be read, and say why.
fn other_user() -> SessionExport {
    let mut e = support::empty_session();
    e.info.process.pid = PG_PID;
    e.info.session = format!("{PG_PID}-{BASE}");
    let unknown = json!({"kind": "unknown", "note": "owned by another user"});
    e.overview = Some(overview(json!({
        "ts_ms": BASE + 5_000,
        "process": {
            "pid": PG_PID, "name": "postgres", "user": "_postgres", "uid": 216,
            "argv_note": "not readable: the process belongs to _postgres (macOS shows a process's arguments only to its owner and root)",
            "cwd_note": "not readable: owned by another user",
            "started_ms": BASE, "state": "sleeping",
            "stdin": unknown, "stdout": unknown, "stderr": unknown,
        },
        "resources_note": "not readable: macOS gives resource usage only for your own processes",
        "network": {"listening": [{"port": 5432, "address": "127.0.0.1", "pid": PG_PID}],
                    "note": "connections of other users' processes are not visible without packet capture"},
        "code": {"runtime": {"kind": "native"},
                 "project_note": "no working directory to start from (owned by another user)",
                 "source_note": "not readable: owned by another user"},
        "env": {"note": "not readable: owned by another user"},
    })));
    e
}

fn restart_plan() -> RestartPlan {
    let b = |pid: u32, ppid: u32, name: &str, cmd: &str, exe: &str| {
        let mut p = ProcBrief::default();
        p.pid = pid;
        p.ppid = ppid;
        p.name = name.into();
        p.command = cmd.into();
        p.executable = Some(exe.into());
        p.uid = Some(501);
        p.pgid = Some(PY_PID - 1);
        p.tty_dev = Some(0x1000_000c);
        p
    };
    let watched = b(
        PY_PID,
        PY_PID - 1,
        "python3.13",
        ".venv/bin/python3 server.py",
        "/Users/dev/.local/share/uv/python/cpython-3.13.5-macos-aarch64-none/bin/python3.13",
    );
    let uv = b(
        PY_PID - 1,
        4100,
        "uv",
        "uv run server.py",
        "/opt/homebrew/bin/uv",
    );
    let mut zsh = b(4100, 4000, "zsh", "-zsh", "/bin/zsh");
    zsh.pgid = Some(4100);
    let args = ProcArgs {
        exec_path: "/opt/homebrew/bin/uv".into(),
        argv: vec!["uv".into(), "run".into(), "server.py".into()],
        env: vec![
            ("HOME".into(), "/Users/dev".into()),
            ("PATH".into(), "/opt/homebrew/bin:/usr/bin:/bin".into()),
            ("OPENAI_API_KEY".into(), "sk-not-a-real-key".into()),
            ("TERM".into(), "xterm-256color".into()),
        ],
    };
    RestartPlan::from_parts(
        &watched,
        &[uv, zsh],
        args,
        "/Users/dev/source/python/apiserver",
        vec![8000],
    )
    .expect("plan")
}

/// Records what it was asked to run and answers "the user cancelled".
/// Never runs anything.
#[derive(Default)]
struct FakePrompt(Mutex<Vec<(String, Vec<String>)>>);

impl AdminRunner for FakePrompt {
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<(i32, String, String)> {
        self.0.lock().unwrap().push((program.into(), args.to_vec()));
        Ok((
            1,
            String::new(),
            "execution error: User canceled. (-128)".into(),
        ))
    }
}

// ------------------------------------------------------------- harness

struct Pass {
    theme: Theme,
    size: Vec2,
    tag: String,
    dir: PathBuf,
    files: Vec<String>,
    checks: Vec<String>,
}

impl Pass {
    fn harness(&self, shell: Shell) -> H {
        let mut h = Harness::builder()
            .with_size(self.size)
            .with_theme(self.theme)
            .with_max_steps(16)
            .wgpu()
            .build_eframe(move |_| shell);
        h.run_ok();
        h
    }

    fn shot(&mut self, h: &mut H, name: &str) {
        h.remove_cursor();
        settle(h);
        let img = h.render().expect("render with wgpu");
        let file = format!("{name}-{}.png", self.tag);
        img.save(self.dir.join(&file)).unwrap();
        self.files.push(file);
    }

    #[track_caller]
    fn check(&mut self, what: &str, ok: bool) {
        assert!(ok, "[{}] FAILED: {what}", self.tag);
        let line = format!("ok   [{}] {what}", self.tag);
        println!("{line}");
        self.checks.push(line);
    }
}

fn settle(h: &mut H) {
    h.run_ok();
    h.run_steps(2);
}

fn text(n: &AccessKitNode<'_>) -> Option<String> {
    if n.role() == Role::Label {
        n.value()
    } else {
        n.label()
    }
}

fn has_label(h: &H, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

fn has_text_containing(h: &H, part: &str) -> bool {
    let part = part.to_string();
    h.query_all_by(move |n| text(n).is_some_and(|t| t.contains(&part)))
        .next()
        .is_some()
}

fn has_text_starting(h: &H, prefix: &str) -> bool {
    let prefix = prefix.to_string();
    h.query_all_by(move |n| text(n).is_some_and(|t| t.starts_with(&prefix)))
        .next()
        .is_some()
}

fn click(h: &mut H, label: &str) {
    h.get_by_label(label).click();
    settle(h);
}

/// Scroll the widget into view, then click it.
fn click_in_view(h: &mut H, label: &str) {
    h.get_by_label(label).scroll_to_me();
    settle(h);
    click(h, label);
}

fn click_starting(h: &mut H, prefix: &str) {
    let p = prefix.to_string();
    h.query_all_by(move |n| text(n).is_some_and(|t| t.starts_with(&p)))
        .next()
        .unwrap_or_else(|| panic!("nothing labelled {prefix:?}..."))
        .click();
    settle(h);
}

/// Whether the node labelled `label` is inside the window.
fn visible(h: &H, p: &Pass, label: &str) -> bool {
    h.query_all_by_label(label).any(|n| {
        let r = n.rect();
        r.left() >= 0.0 && r.right() <= p.size.x + 0.5 && r.bottom() <= p.size.y + 0.5
    })
}

fn view(e: SessionExport) -> SessionView {
    SessionView::new(Session::open_demo(e))
}

/// The side panel's fixture listeners, with the demo sessions' processes
/// in them (apiserver, orders-api and postgres are the sessions' pids), so
/// the list marks the ones that are open.
fn demo_listeners() -> Vec<earwig_core::Listener> {
    support::listener_specs()
        .into_iter()
        .map(|mut s| {
            s.pid = match s.pid {
                75435 => PY_PID,
                81189 => RUST_PID,
                6262 => PG_PID,
                pid => pid,
            };
            s
        })
        .flat_map(|s| s.listeners())
        .collect()
}

fn visuals(p: &Pass) -> egui::Visuals {
    match p.theme {
        Theme::Dark => egui::Visuals::dark(),
        _ => egui::Visuals::light(),
    }
}

// -------------------------------------------------------------- scenes

fn scenes(p: &mut Pass) {
    let prompt = Arc::new(FakePrompt::default());
    let mut sessions = vec![
        view(python_app()),
        view(launched_app()),
        view(rust_app()),
        view(other_user()),
        SessionView::new(Session::open_export(support::exited_session())),
    ];
    sessions[0].set_admin_runner(prompt.clone());
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(demo_listeners()),
        support::reduced_caps(),
        sessions,
        0,
    ));
    let v = visuals(p);
    p.check(
        "the list marks the apps with an open session, in their tab dot's colour",
        [PY_PID, RUST_PID, PG_PID].iter().all(|&pid| {
            let s = h
                .state()
                .sessions()
                .iter()
                .find(|s| s.session().pid() == pid)
                .unwrap();
            h.state().picker().open_marker(pid) == Some(Some(s.state_tone().0.color(&v)))
        }) && h.state().picker().open_marker(9020).is_none(),
    );

    // --- Overview of the user's case: a Python app attached.
    p.check(
        "an attached program opens on Overview",
        h.state().sessions()[0].tab == Tab::Overview,
    );
    p.check("Overview is the first tab", {
        let ov = h.get_by_label("Overview").rect();
        let tr = h.get_by_label_contains("Traffic").rect();
        ov.left() < tr.left()
    });
    p.check(
        "the header names the runtime and the project",
        has_label(&h, "Python 3.13.5")
            && has_label(&h, "project apiserver")
            && has_text_containing(&h, "main 4e1c9a2 (modified)"),
    );
    p.check(
        "the command, folder, parent and where its output goes",
        has_label(&h, ".venv/bin/python3 server.py")
            && has_label(&h, "/Users/dev/source/python/apiserver")
            && has_label(&h, "uv (100100)")
            && has_label(&h, "terminal /dev/ttys012")
            && has_text_starting(&h, "Its output goes to terminal /dev/ttys012,"),
    );
    p.check(
        "resources: CPU and memory with history, threads and descriptors",
        // The latest of the history: 0.5% and 40.1 MB (38.3 MiB).
        has_label(&h, "0.5%")
            && has_label(&h, "38.3 MB")
            && has_text_starting(&h, "6 threads · 11 open files · 3 sockets"),
    );
    p.check(
        "code: virtualenv, frameworks, project markers, git, source files",
        has_label(&h, "/Users/dev/source/python/apiserver/.venv")
            && has_label(&h, "uvicorn, fastapi")
            && has_label(&h, "apiserver (pyproject.toml, uv.lock)")
            && has_label(&h, "main 4e1c9a2, uncommitted changes")
            && has_label(&h, "app/routes.py"),
    );
    p.check(
        "environment: names only, values behind a button",
        has_label(&h, "16 variables")
            && has_label(&h, "Show values")
            && !has_text_containing(&h, "sk-"),
    );
    p.check(
        "the Overview leads with what earwig cannot see, one line each",
        has_text_starting(
            &h,
            "earwig did not start this app, so it cannot read its requests",
        ) && has_text_starting(&h, "earwig did not start this Python program")
            && has_label(
                &h,
                "restarts the app with the same command, folder and environment",
            ),
    );
    p.check(
        "the Overview offers restart, tap and enable capture",
        has_label(&h, "Restart under earwig")
            && has_label(&h, "Tap incoming requests")
            && has_label(&h, "Enable full capture"),
    );
    p.shot(&mut h, "40-overview-python");
    click_in_view(&mut h, "Show values");
    p.check(
        "Show values on a demo session says why there are none",
        has_text_containing(&h, "demo session"),
    );
    click_in_view(&mut h, "Show values");

    // --- Logs: the explanation, not an empty table.
    click_starting(&mut h, "Logs (");
    p.check(
        "Logs explains that the output goes to the terminal",
        has_label(&h, "This app prints to its terminal (/dev/ttys012).")
            && has_label(
                &h,
                &format!(
                    "{} does not let another program read that. To see its output here, restart it under earwig.",
                    if cfg!(target_os = "linux") { "Linux" } else { "macOS" }
                ),
            ),
    );
    // The unified log is macOS's: on Linux there is no checkbox at all.
    p.check(
        "the unified log is an explicitly secondary checkbox, off (macOS only)",
        has_label(
            &h,
            "Also follow the macOS unified log (os_log messages, not its output)",
        ) == cfg!(target_os = "macos"),
    );
    p.check(
        "no empty log table under the explanation",
        !has_label(&h, "Level") && visible(&h, p, "Restart under earwig"),
    );
    p.shot(&mut h, "41-logs-terminal");

    // The real restart button: the demo session refuses to plan.
    click(&mut h, "Restart under earwig");
    p.check(
        "Restart on a session it cannot restart says why, and offers Close",
        has_text_starting(&h, "Cannot restart it: ") && has_label(&h, "Close"),
    );
    click(&mut h, "Close");
    p.check(
        "Close closes the dialog",
        !h.state().sessions()[0].dialog_open(),
    );

    // The confirmation, with a plan for the uv-wrapped app.
    h.state_mut().sessions_mut()[0].open_restart_dialog(restart_plan(), false);
    settle(&mut h);
    p.check(
        "the confirmation shows exactly what will run, where, and what it stops",
        has_label(&h, "uv run server.py")
            && has_label(&h, "/opt/homebrew/bin/uv")
            && has_text_starting(&h, "uv (100100), python3.13 (100101) (SIGTERM")
            && has_text_starting(&h, "the same 4 variables, plus PYTHONUNBUFFERED=1")
            && has_label(&h, "waits for 8000 to be free first"),
    );
    p.check(
        "the options: decrypt HTTPS, record allocation stacks; and Cancel",
        has_label(&h, "Decrypt HTTPS (launch through proxy)")
            && has_label(&h, "Record allocation stacks (slower)")
            && has_label(&h, "Stop and restart")
            && has_label(&h, "Cancel"),
    );
    p.check(
        "secret values are not in the dialog",
        !has_text_containing(&h, "sk-not-a-real-key"),
    );
    // The side panel has a checkbox of the same name: the dialog's is the
    // one right of the side panel.
    let in_dialog = |h: &H| {
        h.query_all_by_label("Decrypt HTTPS (launch through proxy)")
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .unwrap()
            .accesskit_node()
            .toggled()
    };
    p.check(
        "the decrypt option starts off",
        in_dialog(&h) == Some(egui::accesskit::Toggled::False),
    );
    h.query_all_by_label("Decrypt HTTPS (launch through proxy)")
        .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap()
        .click();
    settle(&mut h);
    p.check(
        "the decrypt option toggles",
        in_dialog(&h) == Some(egui::accesskit::Toggled::True),
    );
    p.shot(&mut h, "42-restart-confirm");
    click(&mut h, "Cancel");
    p.check(
        "Cancel closes the confirmation; nothing ran",
        !h.state().sessions()[0].dialog_open() && h.state().sessions()[0].session().is_running(),
    );

    // --- Traffic of an attached app: one line, one action, then the
    // other ways.
    click_starting(&mut h, "Traffic");
    p.check(
        "Traffic says why in one line and offers a restart, then three other ways",
        has_label(
            &h,
            "earwig did not start this app, so it cannot read its requests and responses.",
        ) && has_label(&h, "Restart under earwig")
            && has_label(&h, "Enable full capture")
            && has_label(&h, "Tap incoming requests")
            && has_label(&h, "Restart under earwig with HTTPS decryption"),
    );
    p.shot(&mut h, "43-traffic-reduced-banner");
    p.check(
        "the restart buttons name their : command beside them",
        has_text_starting(&h, "or :restart") && has_text_containing(&h, "or :restart decrypt"),
    );
    click(&mut h, "Tap incoming requests");
    p.check(
        "tapping a demo session says why it did not start",
        has_text_starting(&h, "tap not started: "),
    );

    // --- Enable full capture, with the fake prompt (macOS); on Linux the
    // dialog names the terminal command and the window asks nothing.
    click(&mut h, "Enable full capture");
    if cfg!(target_os = "macos") {
        p.check(
            "the dialog says why the password is needed and what will change",
            has_label(&h, earwig_core::admin::WHY_PASSWORD)
                && has_label(&h, "What it does (once, as root):")
                && has_label(&h, "The script that runs as root")
                && has_label(&h, "Cancel"),
        );
        p.shot(&mut h, "44-enable-capture");
        click(&mut h, "Enable (macOS asks for your password)");
        for _ in 0..20 {
            if has_label(&h, "Cancelled: nothing was changed.") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            settle(&mut h);
        }
        p.check(
            "cancelling macOS's prompt reports that nothing changed",
            has_label(&h, "Cancelled: nothing was changed."),
        );
        {
            let calls = prompt.0.lock().unwrap();
            p.check(
                "the prompt was asked once, through osascript, with the script as an argument",
                calls.len() == 1
                    && calls[0].0 == "/usr/bin/osascript"
                    && calls[0]
                        .1
                        .iter()
                        .any(|a| a.contains("with administrator privileges")),
            );
        }
        p.shot(&mut h, "44b-enable-capture-cancelled");
        click(&mut h, "Close");
    } else {
        p.check(
            "Linux: the dialog says why, what changes, and the command to run in a terminal",
            has_label(&h, earwig_core::admin::why_password())
                && has_label(&h, "What it does (once, as root):")
                && has_label(&h, "In a terminal, run:")
                && has_label(&h, earwig_core::admin::TERMINAL_COMMAND)
                && has_label(&h, "Copy the command")
                && !has_label(&h, "Enable (macOS asks for your password)"),
        );
        p.shot(&mut h, "44-enable-capture-linux");
        p.check(
            "Linux: the window never asks for a password itself",
            prompt.0.lock().unwrap().is_empty(),
        );
        click(&mut h, "Close");
    }

    // --- A program started under earwig: console, request rows, tap.
    // Named after the app `uv run` started (its project), not `uv`.
    click_starting(&mut h, "shop (100202)");
    p.check(
        "a launched program opens on its Logs, as a console",
        h.state().sessions()[1].tab == Tab::Logs && h.state().sessions()[1].logs_console,
    );
    p.check(
        "console lines: access lines as method, path and status",
        has_label(&h, "GET")
            && has_label(&h, "/api/orders/1042")
            && has_label(&h, "404")
            && has_label(&h, "500"),
    );
    p.check(
        "console: follow on, raw toggle, table toggle",
        h.get_by_label("Follow").accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
            && has_label(&h, "Raw")
            && has_label(&h, "Table"),
    );
    p.shot(&mut h, "45-console");
    click(&mut h, "Raw");
    p.check(
        "Raw shows the lines as printed",
        has_text_containing(
            &h,
            "\"POST /api/checkout HTTP/1.1\" 500 Internal Server Error",
        ),
    );
    click(&mut h, "Raw");
    click(&mut h, "Table");
    p.check(
        "Table switches to the log table",
        !h.state().sessions()[1].logs_console && has_label(&h, "Level"),
    );
    p.shot(&mut h, "45b-logs-table-badges");
    click(&mut h, "Console view");
    click_starting(&mut h, "Traffic (");
    p.check(
        "access-log lines are request rows in Traffic, marked as from the log",
        has_label(&h, "GET /api/items")
            && (has_label(&h, "from access log")
                // Narrow: Kind is hidden to fit; the Columns menu says so.
                || p.size.x < 1000.0 && has_text_starting(&h, "Columns (")),
    );
    p.check(
        "the running tap: where to send requests, Copy, counts, Stop",
        has_text_containing(&h, "send them to http://127.0.0.1:52811 instead of :8000")
            && has_label(&h, "Copy")
            && has_label(&h, "3 connections, 7 requests")
            && has_label(&h, "Stop tap"),
    );
    p.shot(&mut h, "46-traffic-access-rows-tap");
    click(&mut h, "Overview");
    p.shot(&mut h, "47-overview-launched");

    // --- Native binary with symbols, full capture.
    click_starting(&mut h, "orders-api (100301)");
    p.check(
        "a native binary: Rust, symbols and dSYM, compiled-source note",
        has_label(&h, "Rust rustc 1.92.0")
            && has_text_starting(&h, "48211 symbols; debug info in orders-api.dSYM")
            && has_text_starting(&h, "compiled: source files are not open"),
    );
    p.check(
        "its output goes to a file: no restart offered",
        has_label(&h, "file /Users/dev/shop/logs/orders-api.log")
            && !has_label(&h, "Restart under earwig"),
    );
    p.shot(&mut h, "48-overview-native");

    // --- Another user's process: each section says why it is empty.
    click_starting(&mut h, "postgres (100401)");
    p.check(
        "unreadable sections say why",
        has_text_starting(&h, "not readable: the process belongs to _postgres")
            && has_text_starting(&h, "not readable: macOS gives resource usage only")
            && has_text_starting(&h, "no working directory to start from")
            && has_label(&h, "not readable: owned by another user"),
    );
    p.shot(&mut h, "49-overview-other-user");

    // --- Tabs: a coloured dot per session.
    click_starting(&mut h, "worker (90411)");
    let tones: Vec<_> = h
        .state()
        .sessions()
        .iter()
        .map(|s| s.state_tone().1)
        .collect();
    p.check(
        &format!("tab dots: running, recorded ({tones:?})"),
        tones[..4].iter().all(|t| *t == "running") && tones[4] == "recorded session",
    );
    p.shot(&mut h, "50-tabs-recorded-logs");
    drop(h);
    project_card_scene(p);
    in_process_scene(p);
    tap_port_scene(p);
}

const INPROC_PID: u32 = 100_501;

/// A Python app started under earwig: requests read inside it, its Python
/// functions and memory from earwig's agent.
fn python_in_process() -> SessionExport {
    use earwig_core::profile::python::{
        AgentProfile, alloc_sites_from_heap, heap_from_agent, profile_from_agents,
    };
    let mut e = support::empty_session();
    e.info.process.pid = INPROC_PID;
    e.info.process.name = "uv".into();
    e.info.process.command = "uv run server.py".into();
    e.info.launched = true;
    e.info.session = format!("{INPROC_PID}-{BASE}");
    e.in_process = Some(
        serde_json::from_value(json!({
            "traffic": {"state": "active", "pids": [INPROC_PID, INPROC_PID + 3],
                        "detail": "requests captured in-process: earwig's interposer runs in python3 (pid 100504) and 1 other process(es)"},
            "python": {"state": "active", "pids": [INPROC_PID + 3],
                       "detail": "Python 3.13.5 (pid 100504): Profile shows its functions and, on request, its memory (tracemalloc)"}
        }))
        .unwrap(),
    );
    e.flows = support::flows(INPROC_PID + 3, 40, 7)
        .into_iter()
        .map(|mut f| {
            f.in_process = true;
            f
        })
        .collect();
    let reply = json!({
        "t": "profile", "id": 1, "pid": INPROC_PID + 3, "elapsed_ms": 5000, "interval_us": 5000,
        "frames": [
            ["Runner.run", "asyncio.runners", "asyncio/runners.py", 110, "stdlib", 118],
            ["health", "app.routes.health", "app/routes/health.py", 10, "app", 14],
            ["fib", "app.services.math", "app/services/math.py", 3, "app", 6],
            ["Router.__call__", "starlette.routing", "starlette/routing.py", 700, "library", 715],
            ["<module>", "__main__", "server.py", 1, "app", 51],
            ["main", "__main__", "server.py", 40, "app", 47],
            ["json.dumps", "json", "json/__init__.py", 183, "stdlib", 231],
            ["Condition.wait", "threading", "threading.py", 300, "stdlib", 320]
        ],
        "stacks": [
            ["MainThread", [4, 5, 0], 600],
            ["MainThread", [4, 5, 0, 3, 1, 2], 220],
            ["MainThread", [4, 5, 0, 3, 1, 2, 2], 90],
            ["MainThread", [4, 5, 0, 3, 1, 6], 40],
            ["AnyIO worker", [7], 1000]
        ]
    });
    let prof = profile_from_agents(
        &[AgentProfile {
            pid: INPROC_PID + 3,
            process: "python3.13".into(),
            reply,
        }],
        BASE + 30_000,
    )
    .unwrap();
    e.profiles = vec![prof];
    let heap = |i: u64, grow: u64| {
        json!({
            "t": "heap", "pid": INPROC_PID + 3, "since_ms": BASE + 10_000, "started_now": i == 0,
            "traced_bytes": 2_100_000 + grow, "peak_bytes": 11_100_000, "traced_count": 2844 + i * 100,
            "overhead_bytes": 90_000,
            "sites": [
                {"function": "ItemStore.put", "module": "app.services.item_store",
                 "file": "app/services/item_store.py", "line": 21, "origin": "app",
                 "size": 1_800_000 + grow, "count": 57 + i * 40,
                 "size_diff": if i == 0 { serde_json::Value::Null } else { json!(grow) },
                 "count_diff": if i == 0 { serde_json::Value::Null } else { json!(40) },
                 "stack": [["<module>", "__main__", "server.py", 51, "app"],
                           ["ItemStore.put", "app.services.item_store", "app/services/item_store.py", 21, "app"]]},
                {"function": "Request.json", "module": "starlette.requests",
                 "file": "starlette/requests.py", "line": 252, "origin": "library",
                 "size": 108_400, "count": 1195, "size_diff": 0, "count_diff": 0, "stack": []},
                {"function": "format_datetime", "module": "email.utils",
                 "file": "email/utils.py", "line": 275, "origin": "stdlib",
                 "size": 7_400, "count": 156, "size_diff": 120, "count_diff": 3, "stack": []}
            ]
        })
    };
    let mut snaps = Vec::new();
    for (i, grow) in [(0u64, 0u64), (1, 2_500_000), (2, 5_600_000)] {
        let py = heap_from_agent(&heap(i, grow)).unwrap();
        let mut s: earwig_core::HeapSnapshot = serde_json::from_value(json!({
            "pid": INPROC_PID + 3, "ts_ms": BASE + 20_000 + i * 5_000,
            "physical_footprint": 34_900_000 + grow, "source": "python_agent"
        }))
        .unwrap();
        if i == 2 {
            e.alloc_sites = Some(alloc_sites_from_heap(&py, s.ts_ms));
        }
        s.python = Some(py);
        snaps.push(s);
    }
    e.heap = snaps;
    e
}

/// "Tap incoming requests" on an app that listens on two ports (8080 and
/// 9100): the window asks which one the tap relays to.
fn tap_port_scene(p: &mut Pass) {
    let mut e = rust_app();
    e.info.capabilities = support::reduced_caps();
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(demo_listeners()),
        support::reduced_caps(),
        vec![view(e)],
        0,
    ));
    settle(&mut h);
    click_in_view(&mut h, "Tap incoming requests");
    p.check(
        "tapping an app with two ports asks which one, first port chosen",
        has_text_starting(&h, "this app listens on 2 ports")
            && has_label(&h, ":8080")
            && has_label(&h, ":9100")
            && has_label(&h, "Start tap")
            && h.get_by_label(":8080").accesskit_node().toggled()
                == Some(egui::accesskit::Toggled::True),
    );
    click(&mut h, ":9100");
    p.check(
        "the port can be changed",
        h.get_by_label(":9100").accesskit_node().toggled() == Some(egui::accesskit::Toggled::True),
    );
    p.shot(&mut h, "56-tap-port-picker");
    click(&mut h, "Start tap");
    p.check(
        "Start tap closes the choice and starts it (a demo session says why it did not)",
        !has_label(&h, "Start tap") && has_text_starting(&h, "tap not started: "),
    );
    click_in_view(&mut h, "Tap incoming requests");
    click(&mut h, "Cancel");
    p.check("Cancel closes the choice", !has_label(&h, "Start tap"));
}

/// In-process traffic, Python functions and memory; and the Profile tab
/// of a Python app earwig did not start.
fn in_process_scene(p: &mut Pass) {
    let sessions = vec![view(python_in_process()), view(python_app())];
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(demo_listeners()),
        support::reduced_caps(),
        sessions,
        0,
    ));
    settle(&mut h);
    click_starting(&mut h, "Traffic (");
    p.check(
        "in-process: Traffic shows requests read inside the app, with no capture banner",
        has_label(&h, "Requests captured in-process")
            && !has_label(
                &h,
                "earwig did not start this app, so it cannot read its requests and responses.",
            )
            && !has_label(&h, "Enable full capture"),
    );
    p.shot(&mut h, "52-traffic-in-process");
    click_starting(&mut h, "Whole program");
    p.check(
        "Python functions from the agent: the app's own named, with their file",
        has_label(&h, "fib") && has_label(&h, "health") && has_text_containing(&h, "python agent"),
    );
    p.shot(&mut h, "53-profile-python-agent");
    click(&mut h, "Heap");
    p.check(
        "Python memory: totals, the growing line, by line with growth",
        has_label(&h, "Python memory")
            && has_text_starting(&h, "Growing most since the last snapshot: ItemStore.put")
            && has_label(&h, "app/services/item_store.py:21"),
    );
    p.shot(&mut h, "54-heap-python");
    // A Python app earwig did not start: Profile says why, one button.
    click_starting(&mut h, "python3.13 (");
    click_starting(&mut h, "Whole program");
    p.check(
        "Whole program of an attached Python app: why, in one line, and Restart under earwig",
        has_text_starting(&h, "earwig did not start this Python program")
            && has_label(&h, "Restart under earwig"),
    );
    p.shot(&mut h, "55-profile-attached-python");
    drop(h);
}

/// A throwaway Python server of this test's own, in a scratch project
/// folder (`pyproject.toml` names it `tour-api`). Killed on drop.
struct RealServer {
    child: std::process::Child,
    dir: PathBuf,
    port: u16,
}

impl RealServer {
    fn start(tag: &str) -> Option<RealServer> {
        let python = ["/usr/bin/python3", "/opt/homebrew/bin/python3"]
            .into_iter()
            .find(|p| Path::new(p).exists())?;
        let dir = std::env::temp_dir().join(format!("tourapi-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let dir = dir.canonicalize().ok()?;
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"tour-api\"\n",
        )
        .ok()?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .ok()?
            .local_addr()
            .ok()?
            .port();
        let child = std::process::Command::new(python)
            .args([
                "-m",
                "http.server",
                &port.to_string(),
                "--bind",
                "127.0.0.1",
            ])
            .current_dir(&dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        Some(RealServer { child, dir, port })
    }
}

impl Drop for RealServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The two halves together on a real process: its card in "Your
/// projects" (from earwig's own detection) opens a session on the
/// Overview, whose project and runtime are the card's, and the card is
/// marked in the colour of the session tab's dot.
fn project_card_scene(p: &mut Pass) {
    let Some(server) = RealServer::start(&p.tag) else {
        p.check("no python3: the real project scene is skipped", true);
        return;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let listed = loop {
        let mine: Vec<_> = earwig_core::list_listeners()
            .unwrap_or_default()
            .into_iter()
            .filter(|l| l.port == server.port)
            .collect();
        if !mine.is_empty() {
            break mine;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the server did not listen"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let pid = listed[0].pid;
    let app = listed[0].app.clone().expect("app info");
    let folder = server
        .dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    p.check(
        "a real Python server in a project folder is one of your projects, named after the folder",
        app.category == earwig_core::AppCategory::Project
            && app.title == folder
            && app.runtime == earwig_core::RuntimeKind::Python,
    );
    let mut l = demo_listeners();
    l.extend(listed);
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(l),
        support::reduced_caps(),
        vec![],
        0,
    ));
    click_in_view(&mut h, &format!("{} :{}", app.title, server.port));
    p.check(
        "one click on the card opens its session, on the Overview, its tab named as the card",
        h.state().sessions().len() == 1
            && h.state().sessions()[0].session().pid() == pid
            && h.state().sessions()[0].tab == Tab::Overview
            && h.state().sessions()[0].title() == format!("{} ({pid})", app.title),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let header = format!("project {folder}");
    while h.state().sessions()[0].session().overview().is_none() || !has_label(&h, &header) {
        assert!(std::time::Instant::now() < deadline, "no overview arrived");
        std::thread::sleep(std::time::Duration::from_millis(100));
        settle(&mut h);
    }
    settle(&mut h);
    let o = h.state().sessions()[0].session().overview().unwrap();
    let project = o.code.project.as_ref();
    p.check(
        "the Overview and the card agree: project, folder and runtime",
        project.and_then(|p| p.name.as_deref()) == app.project.as_deref()
            && project.map(|p| p.root.as_str()) == app.project_root.as_deref()
            && project.and_then(|p| p.package.as_deref()) == Some("tour-api")
            && o.code.runtime.as_ref().map(|r| r.kind) == Some(app.runtime)
            && has_label(&h, &header),
    );
    let (tone, why) = h.state().sessions()[0].state_tone();
    p.check(
        "the card is marked in the colour of the tab's dot (running)",
        why == "running"
            && h.state().picker().open_marker(pid) == Some(Some(tone.color(&visuals(p)))),
    );
    p.check(
        "the Overview shows the manifest's name as secondary while naming by folder",
        has_label(&h, "Package name") && has_label(&h, "tour-api"),
    );
    p.shot(&mut h, "51-project-card-overview");

    // Names: Package. The card, the tab and the Overview follow; the
    // folder becomes the secondary name.
    p.check(
        "the listener list carries both names",
        app.package.as_deref() == Some("tour-api"),
    );
    click(&mut h, earwig_ui::picker::NAME_BY_PACKAGE);
    settle(&mut h);
    p.check(
        "naming by package: the card, the tab and the Overview heading say tour-api",
        h.state().naming() == earwig_core::ProjectNaming::Package
            && has_label(&h, &format!("tour-api :{}", server.port))
            && h.state().sessions()[0].title() == format!("tour-api ({pid})")
            && has_label(&h, "project tour-api")
            && has_label(&h, "Folder")
            && has_label(&h, &folder),
    );
    p.shot(&mut h, "52-project-card-named-by-package");
    // "Folder" is also the Overview's secondary row: the side panel's
    // button is the leftmost.
    let left = h
        .get_all_by_label(earwig_ui::picker::NAME_BY_FOLDER)
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .expect("the Folder button");
    left.click();
    settle(&mut h);
    p.check(
        "back to folder names",
        h.state().sessions()[0].title() == format!("{folder} ({pid})") && has_label(&h, &header),
    );
    drop(h);
    drop(server);
}

#[test]
fn ux_tour() {
    // SAFETY: the only test in this binary; nothing else runs yet.
    unsafe { std::env::set_var("TZ", "UTC") };
    let dir = out_dir();
    let mut files = Vec::new();
    let mut checks = Vec::new();
    for (theme, w, h) in [
        (Theme::Dark, 1400.0, 900.0),
        (Theme::Light, 1400.0, 900.0),
        (Theme::Dark, 900.0, 600.0),
        (Theme::Light, 900.0, 600.0),
    ] {
        let t = match theme {
            Theme::Dark => "dark",
            Theme::Light => "light",
        };
        let mut p = Pass {
            theme,
            size: Vec2::new(w, h),
            tag: format!("{t}-{w}x{h}"),
            dir: dir.clone(),
            files: Vec::new(),
            checks: Vec::new(),
        };
        scenes(&mut p);
        files.append(&mut p.files);
        checks.append(&mut p.checks);
    }
    std::fs::write(dir.join("assertions.txt"), checks.join("\n") + "\n").unwrap();
    println!(
        "\n{} screenshots, {} passed checks in {}",
        files.len(),
        checks.len(),
        dir.display()
    );
}
