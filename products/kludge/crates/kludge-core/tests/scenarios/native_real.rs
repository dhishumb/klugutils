//! The real thing, by hand, in a Linux container only
//! (`tests/native-debug/real-kludge.sh`, `docs/TESTING.md`): this
//! `kludge debug --project acme` in a pty, the real `issei` launching a
//! Python app under debugpy whose venv holds the `nativedemo` pyo3
//! extension built by `maturin develop`, and the real lldb-dap attached
//! to the same interpreter. Driven by keys; every step's screen is
//! printed (`--nocapture`) for the record.
//!
//! `#[ignore]`d and gated on `KLUDGE_NATIVE_REAL=1`; it refuses outside
//! a container (it attaches a debugger). Inputs (the script sets them):
//! `KLUDGE_NATIVE_PROJECT` (the prepared project), `KLUDGE_NATIVE_OPS`
//! (its gitops folder), `KLUDGE_NATIVE_ISSEI` (a debug-built issei),
//! `KLUDGE_NATIVE_PATH` (directories put on the session `PATH` after the
//! scratch `bin/`: rustc's, lldb-dap's), `KLUDGE_NATIVE_EXPECT`
//! (`attach`, default; `blocked` - ptrace refused; `install` - no
//! lldb-dap, a stand-in `brew` on the scratch `PATH` installs it).

use crate::common::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ROWS: u16 = 45;
const COLS: u16 = 160;
/// A launch (venv python, debugpy, Issei's checks) and lldb-dap's attach.
const UP: Duration = Duration::from_secs(120);
/// A stop: the app reaches its breakpoint within a tick or two.
const HIT: Duration = Duration::from_secs(40);

struct Real {
    project: PathBuf,
    ops: PathBuf,
    issei: PathBuf,
    path: String,
    expect: String,
}

/// The inputs, or `None` (skipped) without `KLUDGE_NATIVE_REAL=1`.
fn real() -> Option<Real> {
    if std::env::var("KLUDGE_NATIVE_REAL").as_deref() != Ok("1") {
        eprintln!("skipped: KLUDGE_NATIVE_REAL=1 not set (tests/native-debug/real-kludge.sh)");
        return None;
    }
    assert!(
        Path::new("/run/.containerenv").exists() || Path::new("/.dockerenv").exists(),
        "native_real attaches a real debugger: containers only (tests/native-debug/real-kludge.sh)"
    );
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set"));
    Some(Real {
        project: PathBuf::from(var("KLUDGE_NATIVE_PROJECT")),
        ops: PathBuf::from(var("KLUDGE_NATIVE_OPS")),
        issei: PathBuf::from(var("KLUDGE_NATIVE_ISSEI")),
        path: std::env::var("KLUDGE_NATIVE_PATH").unwrap_or_default(),
        expect: std::env::var("KLUDGE_NATIVE_EXPECT").unwrap_or_else(|_| "attach".into()),
    })
}

/// The screen, for the record.
fn record(t: &Term, step: &str) {
    eprintln!("\n==== {step}\n{}", t.shot().text().trim_end());
}

fn wait_record(t: &Term, text: &str, timeout: Duration, step: &str) {
    t.wait_text(text, timeout);
    record(t, step);
}

/// The scratch home: issei by its path, a stand-in uv, the session
/// `PATH`, the project onboarded, the server up.
fn home(r: &Real, name: &str) -> Scratch {
    let mut s = scratch(name);
    let bin = s.path("bin").display().to_string();
    let path = if r.path.is_empty() {
        format!("{bin}:/usr/bin:/bin")
    } else {
        format!("{bin}:{}:/usr/bin:/bin", r.path)
    };
    s.set_env("PATH", &path);
    for k in ["RUSTUP_HOME", "CARGO_HOME"] {
        if let Ok(v) = std::env::var(k) {
            s.set_env(k, &v);
        }
    }
    s.set_env(
        "ISSEI_TEST_KEY",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    );
    s.set_env("ISSEI_LOGIN_SHELL", "");
    s.set_env("UV_PROJECT_ENVIRONMENT", "");
    s.install(
        "issei",
        &format!("#!/bin/sh\nexec '{}' \"$@\"\n", r.issei.display()),
    );
    // Never run in debug mode (the venv has debugpy: Issei drops `uv
    // run`), here so a run-mode slip fails loudly.
    s.install(
        "uv",
        "#!/bin/sh\necho 'stand-in uv: not for this check' >&2\nexit 9\n",
    );
    let issei = s.path("bin/issei");
    let ok = |args: &[&str]| {
        let out = s.run(&issei, args);
        assert!(
            out.status.success(),
            "issei {args:?}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let base = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap()
        .to_string();
    ok(&["settings", "set", "python-debug-port-base", &base]);
    let root = r.project.display().to_string();
    let ops = r.ops.display().to_string();
    eprintln!(
        "onboard: {}",
        ok(&[
            "onboard",
            &root,
            "--no-github",
            "--gitops",
            &ops,
            "--env-file",
            ".env",
            "--json"
        ])
        .trim()
    );
    s.start_server();
    s
}

/// The app's interpreter: a `python` whose cwd is the project's `api/`.
fn app_pids(project: &Path) -> Vec<u32> {
    let want = project.join("api");
    let mut out = Vec::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
        let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap_or_default();
        if cmd.contains("main.py") && cwd == want {
            out.push(pid);
        }
    }
    out
}

/// `/proc/<pid>/status`'s `TracerPid` (0: nothing traces it).
fn tracer_of(pid: u32) -> Option<u32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    s.lines()
        .find_map(|l| l.strip_prefix("TracerPid:"))
        .and_then(|v| v.trim().parse().ok())
}

/// Every process whose name starts `lldb` (lldb-dap, lldb-server).
fn lldb_pids() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if comm.starts_with("lldb") {
            out.push((pid, comm.trim().to_string()));
        }
    }
    out
}

fn until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Open `file` in the editor, cursor on the line holding `marker`, and
/// toggle a breakpoint there (F9).
fn breakpoint_at(t: &Term, file: &Path, marker: &str) {
    t.keys(&[ESC]);
    t.type_text(&format!(":e {}", file.display()));
    t.keys(&[ENTER]);
    t.wait_text(file.file_name().unwrap().to_string_lossy().as_ref(), REACT);
    t.type_text(&format!("/{marker}"));
    t.keys(&[ENTER]);
    std::thread::sleep(ms(300));
    t.keys(&[F9]);
}

/// The interpreter's pid, once, with what traces it.
fn the_app(r: &Real) -> u32 {
    let pids = app_pids(&r.project);
    assert_eq!(pids.len(), 1, "one app interpreter: {pids:?}");
    pids[0]
}

#[test]
#[ignore = "a real debugger: tests/native-debug/real-kludge.sh in a container"]
fn real_python_and_rust_in_one_debug_project() {
    let Some(r) = real() else { return };
    let s = home(&r, "native-real");
    let mut t = s.client(
        &["debug", "--project", "acme", "--env", "dit"],
        &r.project,
        ROWS,
        COLS,
    );
    let lib = r.project.join("nativedemo/src/lib.rs");
    let main_py = r.project.join("api/main.py");

    match r.expect.as_str() {
        "blocked" => {
            wait_record(
                &t,
                "[attached + native off]",
                UP,
                "ptrace refused: the native side off",
            );
            t.wait_text("ptrace", REACT);
            record(&t, "the line naming the fix");
            let app = the_app(&r);
            assert_eq!(tracer_of(app), Some(0), "nothing traces the app");
            // Python debugging carries on: its breakpoint hits, its locals show.
            breakpoint_at(&t, &main_py, "BREAK-PY");
            t.wait_until("the python locals with rust off", HIT, |sh| {
                locals(sh).contains("text")
            });
            record(&t, "python still stops, its locals shown");
            t.keys(&[F9]);
            t.keys(&[F5]);
            t.wait_until("running again", REACT, |sh| !locals(sh).contains("text"));
            record(&t, "continued");
            quit_and_check(&s, &mut t, &r);
            return;
        }
        "install" => {
            wait_record(&t, "install", UP, "lldb-dap missing: the install runs");
        }
        _ => {}
    }
    wait_record(&t, "[attached + native]", UP, "1. both debuggers attached");
    let app = the_app(&r);
    let tracer = tracer_of(app).unwrap();
    assert!(tracer != 0, "lldb traces the app");
    eprintln!(
        "app pid {app}, TracerPid {tracer} ({}); lldb processes {:?}",
        String::from_utf8_lossy(
            &std::fs::read(format!("/proc/{tracer}/cmdline")).unwrap_or_default()
        )
        .replace('\0', " "),
        lldb_pids()
    );

    // 2. A Rust breakpoint: set, resolved, hit; the locals.
    breakpoint_at(&t, &lib, "BREAK-RUST-KLUDGE");
    record(&t, "2a. breakpoint set in lib.rs");
    wait_record(&t, "[stopped: rust]", HIT, "2b. stopped in rust");
    // The Locals pane, not the code (which names them too).
    t.wait_until("the rust locals", REACT, |sh| {
        let l = locals(sh);
        l.contains("greeting") && l.contains("doubled") && l.contains("tick-")
    });
    record(&t, "2c. the rust locals");
    let l = locals(&t.shot());
    assert!(
        l.contains("\"tick-"),
        "a String reads as its text (rustc's formatters):\n{l}"
    );
    // 3. Off and continue: Python's side back.
    t.keys(&[F9]);
    t.keys(&[F5]);
    wait_record(&t, "[attached + native]", HIT, "3. continued");

    // 4. A Python breakpoint in the same run.
    breakpoint_at(&t, &main_py, "BREAK-PY");
    wait_record(&t, "[stopped: python]", HIT, "4a. stopped in python");
    t.wait_until("the python locals", REACT, |sh| locals(sh).contains("text"));
    record(&t, "4b. the python locals");
    t.keys(&[F9]);
    t.keys(&[F5]);
    wait_record(&t, "[attached + native]", HIT, "4c. continued");

    // 5. Pause each side: Python (lands when the extension returns), then
    // twice quickly - the second pauses Rust inside `crunch`.
    t.keys(&[SPACE, "d", "h"]);
    wait_record(&t, "[stopped: python]", HIT, "5a. paused python");
    t.keys(&[F5]);
    t.wait_text("[attached + native]", HIT);
    std::thread::sleep(ms(300));
    t.keys(&[SPACE, "d", "h"]);
    std::thread::sleep(ms(150));
    t.keys(&[SPACE, "d", "h"]);
    wait_record(&t, "[stopped: rust]", HIT, "5b. paused rust");
    t.keys(&[F5]);
    // Python's pause asked first lands when the extension returns.
    t.wait_until("running or python stopped", HIT, |sh| {
        sh.contains("[attached + native]") || sh.contains("[stopped: python]")
    });
    if t.shot().contains("[stopped: python]") {
        record(&t, "5c. python's earlier pause landed");
        t.keys(&[F5]);
        t.wait_text("[attached + native]", HIT);
    }
    record(&t, "5d. running");

    // 6. <leader> d m off: lldb lets go, nothing traces the app; on again.
    t.keys(&[SPACE, "d", "m"]);
    t.wait_until("native off", REACT, |sh| {
        sh.contains("[attached]") && !sh.contains("+ native")
    });
    record(&t, "6a. <leader> d m: rust debugger off");
    until("lldb let go of the app", REACT, || {
        tracer_of(app) == Some(0)
    });
    t.keys(&[SPACE, "d", "m"]);
    wait_record(&t, "[attached + native]", UP, "6b. <leader> d m: on again");
    assert!(tracer_of(app).unwrap_or(0) != 0);

    // 7. Detach while lldb holds a stop: the app runs on, untraced.
    breakpoint_at(&t, &lib, "BREAK-RUST-KLUDGE");
    wait_record(&t, "[stopped: rust]", HIT, "7a. stopped in rust again");
    let ticks = std::fs::read_to_string(format!("/proc/{app}/stat")).unwrap_or_default();
    t.keys(&[ESC, SPACE, "d", "m"]);
    t.wait_until("native off while stopped", REACT, |sh| {
        sh.contains("[attached]") && !sh.contains("stopped")
    });
    until("lldb let go of the stopped app", REACT, || {
        tracer_of(app) == Some(0)
    });
    // It runs: its CPU time moves and it prints again.
    until("the app runs on", REACT, || {
        std::fs::read_to_string(format!("/proc/{app}/stat")).unwrap_or_default() != ticks
    });
    record(
        &t,
        "7b. <leader> d m while stopped in rust: the app runs on",
    );
    t.keys(&[SPACE, "d", "m"]);
    wait_record(
        &t,
        "[stopped: rust]",
        UP,
        "7c. on again: the breakpoint hits",
    );

    // 8. Stop the debug while stopped in rust: every process gone.
    t.keys(&[ESC, SPACE, "d", "q"]);
    t.wait_until("down", UP, |sh| {
        sh.contains("apps stopped") || sh.contains("[stopped]")
    });
    record(&t, "8a. <leader> d q while stopped in rust");
    until("the app gone", UP, || app_pids(&r.project).is_empty());
    until("no lldb left", REACT, || lldb_pids().is_empty());
    record(&t, "8b. every app process gone, no lldb left");
    quit_and_check(&s, &mut t, &r);
}

/// Closing the pane (the client killed) while lldb holds a stop: the
/// apps stop (Issei's down), nothing is left traced or running.
#[test]
#[ignore = "a real debugger: tests/native-debug/real-kludge.sh in a container"]
fn real_closing_the_pane_while_stopped_in_rust() {
    let Some(r) = real() else { return };
    if r.expect != "attach" {
        eprintln!("skipped: KLUDGE_NATIVE_EXPECT={}", r.expect);
        return;
    }
    let s = home(&r, "native-real-close");
    let mut t = s.client(
        &["debug", "--project", "acme", "--env", "dit"],
        &r.project,
        ROWS,
        COLS,
    );
    let lib = r.project.join("nativedemo/src/lib.rs");
    wait_record(&t, "[attached + native]", UP, "C1. both attached");
    breakpoint_at(&t, &lib, "BREAK-RUST-KLUDGE");
    wait_record(&t, "[stopped: rust]", HIT, "C2. stopped in rust");
    let app = the_app(&r);
    let pid = t.pid().unwrap();
    // SAFETY: a signal to the client this test started.
    unsafe { libc::kill(pid as i32, libc::SIGHUP) };
    assert!(t.wait_exit(REACT).is_some(), "the client ended");
    until("the app gone", UP, || app_pids(&r.project).is_empty());
    until("no lldb left", REACT, || lldb_pids().is_empty());
    eprintln!("C3. pane closed while stopped in rust: app {app} gone, no lldb left");
    s.finish();
}

/// The Locals pane (the debug column, left, at `COLS` 160).
fn locals(sh: &kludge_scenario::Shot) -> String {
    sh.region(1, 0, 11, 50)
}

/// Quit the client: its tty back to cooked, the apps and lldb gone.
fn quit_and_check(s: &Scratch, t: &mut Term, r: &Real) {
    t.keys(&[ESC, SPACE, SPACE, "q"]);
    std::thread::sleep(ms(300));
    t.keys(&["y"]);
    let code = t.wait_exit(UP);
    assert!(code.is_some(), "{}", t.failure("the client did not exit"));
    let modes = t.try_tty_modes();
    eprintln!("client exit {code:?}; tty after: {modes:?}");
    if let Some(m) = modes {
        assert!(!m.is_raw(), "the tty is left raw: {m:?}");
    }
    until("the app gone", UP, || app_pids(&r.project).is_empty());
    assert!(lldb_pids().is_empty(), "lldb left: {:?}", lldb_pids());
    let _ = s;
}
