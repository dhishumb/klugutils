//! Live, `#[ignore]`d: a real program attached as a debug set attaches
//! (`LaunchConfig::attach_to_port`), its output piped to a file as Issei
//! pipes it. What reaches kludge as `output` events, and that the pipe
//! still gets everything. Each needs what it names, else it says
//! `skipped` and passes:
//!
//! ```sh
//! KLUDGE_LIVE_PYTHON=<a python with debugpy> \
//!   cargo test -p kludge-dap live_debugpy -- --ignored --nocapture
//! KLUG_HOME=<a root whose data/kludge/dap/js-debug holds vscode-js-debug> \
//!   cargo test -p kludge-dap live_node -- --ignored --nocapture
//! ```
use super::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A fresh directory for one test (removed by the caller).
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let d = std::env::temp_dir().join(format!("kludge-live-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// The program has written `lead` to its pipe (60 s catches a hang).
/// debugpy opens its port before it runs the program, so a first print
/// means it listens - and a bare connect to find out would be taken as
/// its one client.
fn wait_printed(log: &Path, lead: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .any(|l| l.starts_with(lead))
    {
        assert!(
            Instant::now() < deadline,
            "the program never printed {lead}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The program's debug port answers (60 s catches a hang).
fn wait_listening(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "nothing listened on {port}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The program, its stdout and stderr into `log` (Issei's pipe).
fn spawn_piped(cmd: &mut Command, log: &Path) -> Child {
    let out = std::fs::File::create(log).unwrap();
    let err = out.try_clone().unwrap();
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
        .unwrap()
}

/// Attach as a debug set does, answer each `Initialized` with
/// `configurationDone` (the editor's part), and gather the program's
/// output until `enough` says so: `(category, text)` in order.
fn gather(
    launch: LaunchConfig,
    enough: impl Fn(&[(String, String)]) -> bool,
) -> Vec<(String, String)> {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dap = DapManager::new(
        rt.handle().clone(),
        DebugConfig::parse("trace = false").unwrap(),
    );
    let (session, rx) = dap.start(launch).unwrap();
    let mut got: Vec<(String, String)> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !enough(&got) {
        assert!(Instant::now() < deadline, "not enough output: {got:?}");
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(DapEvent::Initialized) => session.configuration_done(),
            Ok(DapEvent::Output { category, text }) => got.push((category, text)),
            Ok(ev @ (DapEvent::Terminated | DapEvent::Disconnected)) => {
                eprintln!("session ended: {ev:?}");
                break;
            }
            Ok(other) => eprintln!("event: {other:?}"),
            Err(_) => {}
        }
    }
    session.terminate();
    got
}

/// The lines of `got` in `category` that start with `lead`.
fn lines_of(got: &[(String, String)], category: &str, lead: &str) -> usize {
    got.iter()
        .filter(|(c, _)| c == category)
        .flat_map(|(_, t)| t.lines())
        .filter(|l| l.starts_with(lead))
        .count()
}

fn summary(got: &[(String, String)]) -> String {
    let mut by: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for (c, t) in got {
        for l in t.lines().filter(|l| !l.is_empty()) {
            let lead = l.split(' ').next().unwrap_or_default().to_string();
            *by.entry(c.clone()).or_default().entry(lead).or_default() += 1;
        }
    }
    format!("{by:?}")
}

/// debugpy: prints, `sys.stderr` writes and a logging handler made after
/// the attach reach the console; a handler `basicConfig` made at start
/// holds the original stream and does not. The pipe keeps all of it.
#[test]
#[ignore]
fn live_debugpy_attach_streams_the_programs_output() {
    let Some(python) = std::env::var_os("KLUDGE_LIVE_PYTHON") else {
        eprintln!("skipped: set KLUDGE_LIVE_PYTHON to a python with debugpy");
        return;
    };
    let dir = scratch("debugpy");
    let app = dir.join("app.py");
    std::fs::write(
        &app,
        "import logging, sys, time\n\
         logging.basicConfig(level=logging.INFO, format='LOG %(message)s')\n\
         for i in range(600):\n\
         \x20   print(f'print {i}', flush=True)\n\
         \x20   logging.info('early %d', i)\n\
         \x20   sys.stderr.write(f'stderr {i}\\n'); sys.stderr.flush()\n\
         \x20   if i == 6:\n\
         \x20       h = logging.StreamHandler(); h.setFormatter(logging.Formatter('LATE %(message)s'))\n\
         \x20       logging.getLogger('late').addHandler(h); logging.getLogger('late').propagate = False\n\
         \x20   if i > 6: logging.getLogger('late').warning('late %d', i)\n\
         \x20   time.sleep(0.1)\n",
    )
    .unwrap();
    let port = free_port();
    let log = dir.join("pipe.log");
    let mut child = spawn_piped(
        Command::new(&python)
            .args(["-m", "debugpy", "--listen"])
            .arg(format!("127.0.0.1:{port}"))
            .arg(&app),
        &log,
    );
    wait_printed(&log, "print");
    let launch =
        LaunchConfig::attach_to_port("live/api".into(), false, port, dir.display().to_string());
    let got = gather(launch, |g| {
        lines_of(g, "stdout", "print") >= 5
            && lines_of(g, "stderr", "stderr") >= 5
            && lines_of(g, "stderr", "LATE") >= 3
    });
    let _ = child.kill();
    let _ = child.wait();
    eprintln!(
        "debugpy output events by category and line kind: {}",
        summary(&got)
    );
    assert_eq!(
        lines_of(&got, "stderr", "LOG"),
        0,
        "an early handler is not redirected"
    );
    let pipe = std::fs::read_to_string(&log).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    for lead in ["print", "stderr", "LOG", "LATE"] {
        assert!(
            pipe.lines().any(|l| l.starts_with(lead)),
            "the pipe lost {lead}: {pipe}"
        );
    }
}

/// node through vscode-js-debug: `console.log` / `console.error` reach the
/// console; `process.stdout.write` does not (js-debug sees the inspector,
/// not the pipe). The pipe keeps all of it.
#[test]
#[ignore]
fn live_node_attach_streams_console_calls() {
    if find_vscode_js_debug().is_none() {
        eprintln!("skipped: no vscode-js-debug (KLUG_HOME/data/kludge/dap/js-debug)");
        return;
    }
    let dir = scratch("node");
    let app = dir.join("app.js");
    std::fs::write(
        &app,
        "let i = 0;\n\
         const t = setInterval(() => {\n\
         \x20 console.log(`log ${i}`);\n\
         \x20 console.error(`err ${i}`);\n\
         \x20 process.stdout.write(`raw ${i}\\n`);\n\
         \x20 if (++i > 600) clearInterval(t);\n\
         }, 100);\n",
    )
    .unwrap();
    let port = free_port();
    let log = dir.join("pipe.log");
    let mut child = spawn_piped(
        Command::new("node")
            .arg(format!("--inspect=127.0.0.1:{port}"))
            .arg(&app),
        &log,
    );
    wait_listening(port);
    let launch =
        LaunchConfig::attach_to_port("live/web".into(), true, port, dir.display().to_string());
    let got = gather(launch, |g| {
        let all: Vec<(String, String)> = g.to_vec();
        let n = |lead| {
            all.iter()
                .flat_map(|(_, t)| t.lines())
                .filter(|l| l.starts_with(lead))
                .count()
        };
        n("log") >= 5 && n("err") >= 5
    });
    let _ = child.kill();
    let _ = child.wait();
    eprintln!(
        "js-debug output events by category and line kind: {}",
        summary(&got)
    );
    let raw = got
        .iter()
        .flat_map(|(_, t)| t.lines())
        .filter(|l| l.starts_with("raw"))
        .count();
    eprintln!("process.stdout.write lines in the console: {raw}");
    let pipe = std::fs::read_to_string(&log).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    for lead in ["log", "err", "raw"] {
        assert!(
            pipe.lines().any(|l| l.starts_with(lead)),
            "the pipe lost {lead}: {pipe}"
        );
    }
}
