//! Starting a program from the window in a project folder (`launch.rs`):
//! the real app shell (`earwig::app::tour::Shell`), real child
//! processes, scratch folders only (state, helpers, project, a stand-in
//! login shell). The child is this test binary
//! (`report_helper_for_run_project`): it writes its working folder, the
//! names of its environment and whether a secret arrived to a report
//! file, never the secret itself.
//!
//! Pictures of the run box go to `$EARWIG_RUN_PICTURES` (default
//! `target/run-project`), rendered headlessly with wgpu.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use earwig::app::tour::Shell;
use earwig_core::{NoticeLevel, RestartOptions, Session};
use earwig_ui::ListenerPicker;

const REPORT: &str = "EARWIG_RUN_PROJECT_REPORT";
const EXPECT: &str = "EARWIG_RUN_PROJECT_EXPECT";
const LINGER: &str = "EARWIG_RUN_PROJECT_LINGER";
const SECRET_NAME: &str = "SECRET_TOKEN";

/// Run as the started program (it is this test binary): writes the
/// report, then lingers when asked (to be restarted). In a normal test
/// run it returns at once.
#[test]
fn report_helper_for_run_project() {
    let Some(report) = std::env::var_os(REPORT) else {
        return;
    };
    let cwd = std::env::current_dir().unwrap();
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    names.sort();
    let secret = match (
        std::env::var(SECRET_NAME).ok(),
        std::env::var_os(EXPECT).and_then(|p| std::fs::read_to_string(p).ok()),
    ) {
        (None, _) => "unset",
        (Some(v), Some(want)) if v == want.trim() => "match",
        _ => "differ",
    };
    let text = format!(
        "cwd {}\nsecret {secret}\n{}\n",
        cwd.display(),
        names.join("\n")
    );
    let tmp = PathBuf::from(&report).with_extension("tmp");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, &report).unwrap();
    println!("report written");
    if std::env::var_os(LINGER).is_some() {
        std::thread::sleep(Duration::from_secs(30));
    }
}

struct Report {
    cwd: PathBuf,
    secret: String,
    names: Vec<String>,
}

fn read_report(path: &Path, secs: u64) -> Report {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Ok(t) = std::fs::read_to_string(path) {
            let mut lines = t.lines();
            let cwd = PathBuf::from(lines.next().unwrap().strip_prefix("cwd ").unwrap());
            let secret = lines
                .next()
                .unwrap()
                .strip_prefix("secret ")
                .unwrap()
                .to_string();
            let names = lines.map(String::from).collect();
            return Report { cwd, secret, names };
        }
        assert!(Instant::now() < until, "no report at {}", path.display());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A scratch folder for one test, removed at the end.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let d =
            std::env::temp_dir().join(format!("earwig-run-project-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(std::fs::canonicalize(&d).unwrap())
    }

    fn dir(&self, sub: &str) -> PathBuf {
        let p = self.0.join(sub);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn shell(t: &Tmp) -> Shell {
    Shell::new(
        ListenerPicker::with_listeners(Vec::new()),
        earwig_core::capabilities(),
        Vec::new(),
        0,
    )
    .with_state_dir(&t.dir("state"))
    .with_helpers_dir(t.dir("helpers"))
    .with_start_dir(t.dir("started-here").to_str().unwrap())
}

fn exe_line() -> String {
    let exe = std::env::current_exe().unwrap();
    format!(
        "'{}' report_helper_for_run_project --exact --nocapture --test-threads=1",
        exe.display()
    )
}

/// Every file under `dir` that holds `needle`.
fn files_holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_holding(&p, needle));
        } else if std::fs::read(&p)
            .is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            out.push(p);
        }
    }
    out
}

/// What earwig gives a program it starts (helpers, unbuffered Python,
/// Node's inspector), by name: the variables this test process does not
/// have, and those earwig changes when they are there.
fn helper_names(r: &Report) -> Vec<String> {
    const CHANGED: &[&str] = &[
        "DYLD_INSERT_LIBRARIES",
        "LD_PRELOAD",
        "PYTHONPATH",
        "PYTHONUNBUFFERED",
        "NODE_OPTIONS",
    ];
    let own: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    r.names
        .iter()
        .filter(|n| {
            CHANGED.contains(&n.as_str())
                || (!own.contains(n) && !n.starts_with("EARWIG_RUN_PROJECT_"))
        })
        .cloned()
        .collect()
}

/// The run box's Run, in a project folder, with a secret set in front:
/// the program runs in that folder and gets the secret; the secret is in
/// no notice, title, log line, error, and no file of the state folder;
/// the command is remembered without it, the name as a hint; the
/// assignments whose names are not secrets' are remembered as typed.
#[test]
fn a_launch_runs_in_its_folder_and_keeps_no_secret() {
    let t = Tmp::new("secret");
    let project = t.dir("projects/api");
    let out = t.dir("out");
    let secret = format!("s3cr3t-{}-zq9", std::process::id());
    std::fs::write(out.join("expect"), &secret).unwrap();
    let mut sh = shell(&t);
    let line = format!(
        "{REPORT}={} {EXPECT}={} {SECRET_NAME}={secret} {}",
        out.join("report").display(),
        out.join("expect").display(),
        exe_line()
    );
    sh.launch(project.to_str().unwrap(), &line);
    assert_eq!(sh.error(), None);
    assert_eq!(sh.sessions().len(), 1);
    let r = read_report(&out.join("report"), 30);
    assert_eq!(r.cwd, project, "the program reports its folder");
    assert_eq!(r.secret, "match", "the secret reached the program");

    let view = &sh.sessions()[0];
    let s = view.session();
    // Let its output arrive, then look everywhere a value could show.
    let until = Instant::now() + Duration::from_secs(10);
    while s.is_running() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));
    let notices = s.notices();
    let first = notices.first().expect("a first notice");
    assert!(
        first
            .message
            .starts_with(&format!("started in {}; environment: ", project.display()))
            || first.message.starts_with("started in ~"),
        "{}",
        first.message
    );
    let logs: Vec<String> = s
        .logs(&Default::default())
        .into_iter()
        .map(|l| l.message)
        .collect();
    assert!(
        logs.iter().any(|l| l.contains("report written")),
        "its output is read: {logs:?}"
    );
    let mut said: Vec<String> = notices.iter().map(|n| n.message.clone()).collect();
    said.extend(logs);
    said.push(view.title().to_string());
    said.push(s.info().process.command.clone());
    said.push(sh.message().unwrap_or_default().to_string());
    for text in &said {
        assert!(!text.contains(&secret), "the secret shows: {text}");
    }
    assert!(
        files_holding(&t.0.join("state"), &secret).is_empty(),
        "the secret was written to the state folder"
    );
    assert!(files_holding(&t.0.join("helpers"), &secret).is_empty());
    // Remembered: the command, and the names as a hint.
    let saved = std::fs::read_to_string(t.0.join("state/projects.json")).unwrap();
    assert!(saved.contains("report_helper_for_run_project"), "{saved}");
    assert!(saved.contains(SECRET_NAME), "{saved}");
    assert!(!saved.contains(&secret));
    // A key is a secret only by its name: the others come back next time.
    let kept = format!("{REPORT}={}", out.join("report").display());
    assert!(saved.contains(&kept), "{saved}");
    assert!(!saved.contains(&format!("{SECRET_NAME}=")), "{saved}");
    // The project folder got nothing.
    assert_eq!(std::fs::read_dir(&project).unwrap().count(), 0);
    let (folder, command) = sh.run_box();
    assert_eq!(
        folder,
        project.to_string_lossy(),
        "the run box follows the new tab"
    );
    let _ = command;
    sh.sessions_mut().clear();
}

/// A folder that does not exist is refused with a plain message, nothing
/// starts and nothing is created.
#[test]
fn a_missing_folder_is_refused_and_nothing_is_made() {
    let t = Tmp::new("missing");
    let mut sh = shell(&t);
    let missing = t.0.join("no/such/project");
    sh.launch(missing.to_str().unwrap(), "true");
    let e = sh.error().unwrap_or_default().to_string();
    assert!(e.ends_with("no such folder (nothing was created)"), "{e}");
    assert!(sh.sessions().is_empty());
    assert!(!t.0.join("no").exists());
    assert!(!t.0.join("state/projects.json").exists());
    // A program not on PATH says which environment was searched.
    let here = t.dir("p");
    sh.launch(here.to_str().unwrap(), "no-such-program-earwig --x");
    let e = sh.error().unwrap_or_default().to_string();
    assert!(
        e.starts_with("no-such-program-earwig: not found on PATH (environment: "),
        "{e}"
    );
}

/// A window launch gives the program what "Restart under earwig" with
/// Node's inspector gives it: the same helper variables, by name.
#[test]
fn a_window_launch_sets_what_a_restart_sets() {
    let t = Tmp::new("same");
    let project = t.dir("projects/api");
    let out = t.dir("out");
    let mut sh = shell(&t);
    let line = format!("{REPORT}={} {}", out.join("launch").display(), exe_line());
    sh.launch(project.to_str().unwrap(), &line);
    assert_eq!(sh.error(), None);
    let launched = read_report(&out.join("launch"), 30);
    sh.sessions_mut().clear();

    // The same program started outside earwig (its own process group, as
    // a terminal starts it), then restarted under earwig.
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(&exe)
        .args([
            "report_helper_for_run_project",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(REPORT, out.join("before"))
        .env(LINGER, "1")
        .current_dir(&project)
        .process_group(0)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let before = read_report(&out.join("before"), 30);
    assert!(
        helper_names(&before).is_empty(),
        "{:?}",
        helper_names(&before)
    );
    let plan = earwig_core::restart_plan_for(child.id()).expect("a restart plan");
    assert_eq!(plan.target.pid, child.id(), "{}", plan.why);
    // The restarted copy writes its own report.
    let _ = std::fs::remove_file(out.join("before"));
    let ropts = RestartOptions {
        node_inspect: true,
        term_timeout: Duration::from_secs(2),
        ..RestartOptions::default()
    };
    let restarted: Session =
        earwig_core::restart_process(&plan, &ropts, sh.launch_options()).expect("restart");
    let _ = child.wait();
    let again = read_report(&out.join("before"), 30);
    drop(restarted);

    let (a, b) = (helper_names(&launched), helper_names(&again));
    println!("helper variables, window launch: {a:?}");
    println!("helper variables, restart:       {b:?}");
    assert_eq!(a, b, "window launch vs restart");
    for must in [
        "EARWIG_AGENT_SOCK",
        "EARWIG_PROJECT_ROOT",
        "PYTHONPATH",
        "PYTHONUNBUFFERED",
        "NODE_OPTIONS",
    ] {
        assert!(a.iter().any(|n| n == must), "{must} missing: {a:?}");
    }
    if earwig_core::inproc::interposer_built() {
        assert!(a.iter().any(|n| n == "EARWIG_IP_SOCK"), "{a:?}");
    }
    assert_eq!(launched.cwd, project);
    assert_eq!(again.cwd, project);
}

/// The command is remembered per folder, newest first, at most five, and
/// the window lets go of the list after a day unused.
#[test]
fn commands_are_remembered_per_folder_and_bounded() {
    let t = Tmp::new("remember");
    let a = t.dir("a");
    let b = t.dir("b");
    let mut sh = shell(&t);
    for i in 0..7 {
        sh.launch(a.to_str().unwrap(), &format!("true {i}"));
        assert_eq!(sh.error(), None);
    }
    sh.launch(b.to_str().unwrap(), "true b");
    // A line whose argument looks like a secret is not kept.
    sh.launch(b.to_str().unwrap(), "true --token=abc123");
    assert_eq!(
        sh.message(),
        Some("not remembered: an argument looks like it carries a secret")
    );
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(t.0.join("state/projects.json")).unwrap())
            .unwrap();
    let folders = saved["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[0]["dir"], b.to_str().unwrap(), "newest first");
    let cmds: Vec<&str> = folders[1]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["command"].as_str().unwrap())
        .collect();
    assert_eq!(cmds, ["true 6", "true 5", "true 4", "true 3", "true 2"]);
    assert!(!saved.to_string().contains("abc123"));
    sh.sessions_mut().clear();
    // Held now; let go a day later; read again when needed.
    assert!(sh.sweep_at(Instant::now()));
    assert!(!sh.sweep_at(Instant::now() + Duration::from_secs(24 * 3600)));
}

/// Started from the Dock (no terminal), a launch builds on the login
/// shell's environment; a shell that hangs is given up after the
/// timeout and the session's first line says earwig's own was used.
#[test]
fn the_login_shells_environment_or_a_plain_reason() {
    let t = Tmp::new("login");
    let project = t.dir("p");
    let out = t.dir("out");
    let write_shell = |name: &str, body: &str| {
        use std::os::unix::fs::PermissionsExt;
        let p = t.0.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    };
    let good = write_shell(
        "good-shell",
        &format!(
            "printf '\\n__EARWIG_SHELL_ENV_BEGIN__\\n'; printf 'EARWIG_FROM_LOGIN_SHELL=1\\0PATH={}\\0'; printf '__EARWIG_SHELL_ENV_END__\\n'",
            std::env::var("PATH").unwrap()
        ),
    );
    let mut sh = shell(&t).with_login_shell(good, Duration::from_secs(3));
    let line = format!("{REPORT}={} {}", out.join("good").display(), exe_line());
    sh.launch(project.to_str().unwrap(), &line);
    assert_eq!(sh.error(), None);
    let r = read_report(&out.join("good"), 30);
    assert!(r.names.iter().any(|n| n == "EARWIG_FROM_LOGIN_SHELL"));
    let first = sh.sessions()[0].session().notices()[0].clone();
    assert_eq!(first.level, NoticeLevel::Info);
    assert!(
        first
            .message
            .contains("environment: your login shell's (good-shell -l -i)"),
        "{}",
        first.message
    );
    sh.sessions_mut().clear();

    let pids = t.0.join("hang-pids");
    let hang = write_shell(
        "hang-shell",
        &format!("sleep 60 &\necho \"$$ $!\" > '{}'\nwait", pids.display()),
    );
    let mut sh = shell(&t).with_login_shell(hang, Duration::from_millis(800));
    let line = format!("{REPORT}={} {}", out.join("hang").display(), exe_line());
    let started = Instant::now();
    sh.launch(project.to_str().unwrap(), &line);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(sh.error(), None);
    let r = read_report(&out.join("hang"), 30);
    assert!(!r.names.iter().any(|n| n == "EARWIG_FROM_LOGIN_SHELL"));
    let first = sh.sessions()[0].session().notices()[0].clone();
    assert_eq!(first.level, NoticeLevel::Warn);
    assert!(
        first
            .message
            .ends_with("environment: earwig's own, because hang-shell -l -i took over 1 s"),
        "{}",
        first.message
    );
    sh.sessions_mut().clear();
    let ids: Vec<i32> = std::fs::read_to_string(&pids)
        .unwrap()
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect();
    let until = Instant::now() + Duration::from_secs(3);
    // SAFETY: signal 0 only checks.
    let alive = |p: i32| unsafe { libc_kill(p, 0) } == 0;
    while ids.iter().any(|p| alive(*p)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    for p in ids {
        assert!(!alive(p), "the hung shell left pid {p}");
    }
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

// ------------------------------------------------------------- pictures

mod pictures {
    use super::*;
    use egui::{Theme, Vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn out_dir() -> PathBuf {
        let d = std::env::var_os("EARWIG_RUN_PICTURES")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/run-project")
            });
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `earwig open FOLDER` in a fresh window: the run box open on that
    /// folder, its last command filled in (with the names it set last
    /// time as a hint), the keyboard in it; nothing started. Then the
    /// tab a Run makes, and the help's "find an app" rows.
    #[test]
    fn the_run_box_on_a_project_pictures() {
        let t = Tmp::new("pictures");
        let project = t.dir("src/apiserver");
        let other = t.dir("src/worker");
        // Remembered from an earlier run (no value kept).
        std::fs::write(
            t.dir("state").join("projects.json"),
            serde_json::json!({"schema": 1, "folders": [
                {"dir": project.to_str().unwrap(), "used_ms": earwig_core::now_ms(),
                 "commands": [{"command": "AWS_ENDPOINT_URL=http://127.0.0.1:5005 uv run server.py --port 8001", "names": ["OPENAI_API_KEY"]},
                              {"command": "uv run pytest", "names": []}]},
                {"dir": other.to_str().unwrap(), "used_ms": earwig_core::now_ms() - 1000,
                 "commands": [{"command": "npm start", "names": []}]}
            ]})
            .to_string(),
        )
        .unwrap();
        let mut sh = shell(&t);
        sh.open_project(project.clone());
        let dir = out_dir();
        let mut h = Harness::builder()
            .with_size(Vec2::new(1100.0, 700.0))
            .with_theme(Theme::Dark)
            .with_max_steps(16)
            .wgpu()
            .build_eframe(move |_| sh);
        h.run_ok();
        let save = |h: &mut Harness<'_, Shell>, name: &str| {
            h.run_ok();
            let img = h.render().expect("render with wgpu");
            img.save(dir.join(format!("{name}.png"))).unwrap();
        };
        let (folder, command) = h.state_mut().run_box();
        assert_eq!(folder, project.to_string_lossy());
        assert_eq!(
            command,
            "AWS_ENDPOINT_URL=http://127.0.0.1:5005 uv run server.py --port 8001"
        );
        assert!(h.state().sessions().is_empty(), "nothing started");
        assert!(h.state().tool_open() == Some("Run a command"));
        assert!(
            h.query_all_by_label_contains("last time also OPENAI_API_KEY=…")
                .next()
                .is_some()
        );
        save(&mut h, "01-open-project-run-box");
        // The folder menu.
        h.get_all_by_label("\u{23F7}").next().unwrap().click();
        h.run_ok();
        save(&mut h, "02-folder-menu");
        h.key_press(egui::Key::Escape);
        h.run_ok();
        // A missing folder typed: Run says so.
        h.state_mut()
            .launch(t.0.join("nope").to_str().unwrap(), "true");
        save(&mut h, "03-missing-folder");
        assert!(!t.0.join("nope").exists());
        // Run with a secret in front: the tab, its first line.
        let out = t.dir("out");
        let line = format!(
            "{REPORT}={} {SECRET_NAME}=pictured-secret-value {}",
            out.join("report").display(),
            exe_line()
        );
        h.state_mut().launch(project.to_str().unwrap(), &line);
        assert_eq!(h.state().error(), None);
        read_report(&out.join("report"), 30);
        std::thread::sleep(Duration::from_millis(800));
        for _ in 0..4 {
            h.run_ok();
        }
        save(&mut h, "04-started-tab");
        assert!(
            h.query_all_by_label_contains("pictured-secret-value")
                .next()
                .is_none(),
            "the secret shows in the window"
        );
        h.state_mut().sessions_mut().clear();
        h.run_ok();
        // The help on starting programs.
        let ctx = h.ctx.clone();
        h.state_mut().run_command(&ctx, "help");
        h.remove_cursor();
        for _ in 0..8 {
            h.run_ok();
        }
        save(&mut h, "05-help-find-an-app");
    }
}
