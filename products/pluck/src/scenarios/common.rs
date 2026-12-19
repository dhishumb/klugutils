//! What every panel scenario starts from (docs/TESTING.md).
//!
//! **Two processes.** The panel reads `HOME`, `PATH`, `PLUCK_HOME` and
//! the rest from its process, so each scenario runs in a child of the
//! test binary whose whole environment is its scratch folder's
//! (`klug_scenario::child`). In the test process, [`run`] makes the
//! folder (`klug-scenario`'s `Scratch`, prefix `lsc`), puts the real
//! debug-built `ply`, `plyd` and `issei` of this repository and the
//! stand-ins in its `bin/`, sets the environment, runs the child, and
//! afterwards fails the scenario on a forbidden program called or a
//! process left running. In the child, the scenario's body gets an
//! [`Sc`]: the folder, its own scratch `plyd` when it starts one, git
//! against temp repositories, and the real panel ([`Panel`]).
//!
//! **Nothing of the user's.** `HOME`, `PLUCK_HOME`, `XDG_*`, Ply's
//! state, socket and key store, Issei's store and key, git's global and
//! system config: all inside the folder. `PLUCK_ISOLATED=1` and
//! `PLUCK_PLY_NO_WINDOW=1` (every `ply run` / `focus-pane` carries
//! `--no-window`); the store key is the unit tests' fixed key (no
//! Keychain); pastes are recorded, never the clipboard; the Browser's
//! opener is a recorder. The sources see only the tools in the folder's
//! `bin/` (`Registry::in_dir`), never an app bundle or `/opt/homebrew`.
//! `osascript`, `open`, `xdg-open`, `screencapture`, `security`,
//! `pkill`, `pgrep`, `launchctl`, `systemctl`, `notify-send`,
//! `terminal-notifier`, `pbcopy` and `pbpaste` are stand-ins that record
//! a call, and a call fails the scenario. `gh` is always a recording
//! stand-in (no network); `podman` and `docker` answer empty lists.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use klug_scenario::{Scratch, ScratchOptions, scratch};
pub use klug_scenario::{poll_until, procs, secs, wait_for};
use serde_json::Value;

pub use crate::app::scenario::{Panel, REACT};
pub use crate::sources::Registry;
pub use egui::Key;

pub const OPTS: ScratchOptions = ScratchOptions {
    prefix: "lsc",
    env_prefix: "PLUCK_SCENARIO",
    longest_socket: "run/ply/sock",
};

/// A whole scenario in its child: a hang catcher.
const CAP: Duration = Duration::from_secs(240);
/// One CLI call's cap.
const CLI_CAP: Duration = Duration::from_secs(30);
/// How long a scratch plyd may take to answer.
pub const START: Duration = Duration::from_secs(30);

/// The fixed test key every scratch Issei store uses (Issei's own
/// scenarios' key; a debug issei only).
pub const ISSEI_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The fixture's secret: never drawn in clear unless revealed, never in a
/// child's argv.
pub const SHOP_TOKEN: &str = "tok-pluck-scenario-5150";
/// The fixture project's `.env` (`Sc::shop`).
pub const SHOP_ENV: &str = "API_TOKEN=tok-pluck-scenario-5150\nLOG_LEVEL=debug\n";

/// Programs a scenario must never run (they reach the desktop, the
/// Keychain, launchd or other processes): stand-ins that record the call
/// in `calls/FORBIDDEN`, which fails the scenario.
const FORBIDDEN: &[&str] = &[
    "osascript",
    "open",
    "xdg-open",
    "screencapture",
    "security",
    "pkill",
    "pgrep",
    "launchctl",
    "systemctl",
    "notify-send",
    "terminal-notifier",
    "pbcopy",
    "pbpaste",
];

/// Binaries a debug build carries and a release one does not: a release
/// plyd keeps its key in the Keychain, a release issei keys its store
/// from it.
const PLYD_MARK: &str = "PLY_TEST_KEYSTORE";
const PLY_MARK: &str = "attempt to add with overflow";
const ISSEI_MARK: &str = "2db3key8test_key";

/// The real binaries of this repository the scenarios drive.
struct Bins {
    ply: PathBuf,
    plyd: PathBuf,
    issei: PathBuf,
}

/// `$PLUCK_SCENARIO_PLY` / `_PLYD` / `_ISSEI`, else this checkout's debug
/// builds, built once per test run into each product's own `target/`
/// (a no-op when they are current).
fn bins() -> &'static Bins {
    static BINS: OnceLock<Bins> = OnceLock::new();
    BINS.get_or_init(|| {
        let products = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let over = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let (ply, plyd) = match (over("PLUCK_SCENARIO_PLY"), over("PLUCK_SCENARIO_PLYD")) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                let target = products.join("ply/target");
                cargo_build(
                    &products.join("ply/Cargo.toml"),
                    &target,
                    &[
                        "-p",
                        "ply-daemon",
                        "--bin",
                        "plyd",
                        "-p",
                        "ply-gui",
                        "--bin",
                        "ply",
                    ],
                );
                (target.join("debug/ply"), target.join("debug/plyd"))
            }
        };
        let issei = over("PLUCK_SCENARIO_ISSEI").unwrap_or_else(|| {
            let target = products.join("issei/target");
            cargo_build(
                &products.join("issei/Cargo.toml"),
                &target,
                &["--bin", "issei"],
            );
            target.join("debug/issei")
        });
        for (b, mark) in [(&ply, PLY_MARK), (&plyd, PLYD_MARK), (&issei, ISSEI_MARK)] {
            assert!(
                scratch::binary_has(b, mark),
                "{} is not a debug build: a release one would use the Keychain",
                b.display()
            );
        }
        Bins { ply, plyd, issei }
    })
}

fn cargo_build(manifest: &Path, target: &Path, args: &[&str]) {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let st = Command::new(cargo)
        .args(["build", "--quiet"])
        .args(args)
        .arg("--manifest-path")
        .arg(manifest)
        .arg("--target-dir")
        .arg(target)
        .status()
        .expect("run cargo");
    assert!(
        st.success(),
        "cargo build {args:?} ({}) failed",
        manifest.display()
    );
}

/// Hard-link `src` to `dst`, else copy it.
fn link_or_copy(src: &Path, dst: &Path) {
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst).unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
        scratch::set_mode(dst, 0o755);
    }
}

/// A stand-in that records each call as one line, every argument in
/// `[...]` (so one argument holding spaces is one), in `calls/<file>`.
fn recorder(dir: &Path, name: &str, file: &str, then: &str) -> String {
    format!(
        "#!/bin/sh\n# pluck scenario stand-in: {name}\nline=\"{name}\"\nfor a in \"$@\"; do line=\"$line[$a]\"; done\n\
         printf '%s\\n' \"$line\" >> '{}/calls/{file}'\n{then}\n",
        dir.display()
    )
}

/// The test process's half (module docs): make the folder, run the
/// scenario's child, fail on what it left. In the child: run `body`.
pub fn run(module: &str, name: &str, body: impl FnOnce(&mut Sc)) {
    if let Some(dir) = klug_scenario::child::child_dir(OPTS.env_prefix) {
        let mut sc = Sc {
            name: name.to_string(),
            dir,
            plyd: None,
        };
        body(&mut sc);
        sc.finish();
        return;
    }
    let bins = bins();
    let mut s = Scratch::new(&OPTS, name);
    prepare(&mut s, bins);
    let test = match module.split_once("::") {
        Some((_, rest)) => format!("{rest}::{name}"),
        None => name.to_string(),
    };
    let child = s.run_test_in_child(&test, CAP);
    let forbidden = std::fs::read_to_string(s.path("calls/FORBIDDEN")).unwrap_or_default();
    if !child.passed {
        panic!(
            "[{name}] the scenario failed (scratch folder {}):\n{}",
            s.dir.display(),
            tail(&child.text(), 400)
        );
    }
    assert!(
        forbidden.is_empty(),
        "[{name}] a forbidden program was run:\n{forbidden}"
    );
    // A quick call the panel had just started (`issei --version` on a
    // worker) may outlive the child by a moment; anything still there
    // after this is left behind for real.
    poll_until(secs(5), || s.leftovers().is_empty());
    s.finish();
}

/// The last `n` lines of `text`.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The folder and environment of one scenario (module docs).
fn prepare(s: &mut Scratch, bins: &Bins) {
    for d in [
        "calls",
        "pluck",
        "issei",
        "ply/state",
        "ply/keys",
        "home/.config",
    ] {
        std::fs::create_dir_all(s.path(d)).expect("make the scratch dirs");
    }
    for d in ["ply/state", "ply/keys", "pluck"] {
        scratch::set_mode(&s.path(d), 0o700);
    }
    for (src, name) in [
        (&bins.ply, "ply"),
        (&bins.plyd, "plyd"),
        (&bins.issei, "issei"),
    ] {
        link_or_copy(src, &s.path(&format!("bin/{name}")));
    }
    // The panes' shell, by a path naming the folder.
    std::os::unix::fs::symlink("/bin/sh", s.path("bin/sh")).expect("link sh");
    let dir = s.dir.clone();
    for name in FORBIDDEN {
        s.install(name, &recorder(&dir, name, "FORBIDDEN", "exit 1"));
    }
    // gh: never the network. Pull requests are answered by a scenario's own.
    s.install(
        "gh",
        &recorder(
            &dir,
            "gh",
            "gh",
            "echo 'gh: not logged in (a scenario stand-in)' >&2\nexit 4",
        ),
    );
    for engine in ["podman", "docker"] {
        s.install(engine, &recorder(&dir, engine, engine, "echo '[]'"));
    }
    let ply_config = s.write(
        "ply/config.toml",
        &format!(
            "[shell]\nprogram = \"{}\"\nlogin = false\nhistory = false\n",
            s.path("bin/sh").display()
        ),
    );
    s.write(
        "gitconfig",
        "[user]\n\tname = Scenario\n\temail = scenario@example.invalid\n[init]\n\tdefaultBranch = main\n\
         [commit]\n\tgpgsign = false\n[advice]\n\tdetachedHead = false\n",
    );
    s.write("gitconfig-system", "");
    let p = |rel: &str| s.path(rel).display().to_string();
    let env = [
        ("PLUCK_HOME", p("pluck")),
        ("PLUCK_ISOLATED", "1".into()),
        ("PLUCK_PLY_NO_WINDOW", "1".into()),
        ("DHISHUMB_RECOVERY_PUB", p("recovery.pub")),
        ("PLY_STATE_DIR", p("ply/state")),
        ("PLY_TEST_KEYSTORE", p("ply/keys")),
        ("PLY_CONFIG", ply_config.display().to_string()),
        ("PLY_NO_FOCUS", "1".into()),
        ("PLY_NO_RELAUNCH", "1".into()),
        ("PLY_NO_RC", "1".into()),
        ("ZDOTDIR", p("home")),
        ("ISSEI_HOME", p("issei")),
        ("ISSEI_TEST_KEY", ISSEI_KEY.into()),
        (
            "ISSEI_KLUDGE_COMMAND",
            "issei-no-kludge-in-a-scenario".into(),
        ),
        ("ISSEI_GH_COMMAND", "issei-no-gh-in-a-scenario".into()),
        ("ISSEI_LOGIN_SHELL", String::new()),
        ("GIT_CONFIG_GLOBAL", p("gitconfig")),
        ("GIT_CONFIG_SYSTEM", p("gitconfig-system")),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
    ];
    for (k, v) in env {
        s.set_env(k, &v);
    }
}

/// What one command did.
#[derive(Debug)]
pub struct Out {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// One scenario, in its child (module docs).
pub struct Sc {
    pub name: String,
    pub dir: PathBuf,
    plyd: Option<Child>,
}

impl Sc {
    /// `<dir>/<rel>`.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// Write `<dir>/<rel>`, making its folders.
    pub fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.path(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).expect("make the file's folders");
        }
        std::fs::write(&p, text).expect("write the scratch file");
        p
    }

    /// A program on the scratch `PATH` (`bin/<name>`), replacing any.
    pub fn install(&self, name: &str, script: &str) -> PathBuf {
        let p = self.path(&format!("bin/{name}"));
        let _ = std::fs::remove_file(&p);
        self.write(&format!("bin/{name}"), script);
        scratch::set_mode(&p, 0o755);
        p
    }

    /// A stand-in `name` that records each call (`calls(name)`), then
    /// runs `then` (shell; its arguments are still `$@`).
    pub fn stand_in(&self, name: &str, then: &str) -> PathBuf {
        self.install(name, &recorder(&self.dir, name, name, then))
    }

    /// `<dir>/<rel>`'s text, empty when missing.
    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap_or_default()
    }

    /// Each recorded call of stand-in `name`: its arguments.
    pub fn calls(&self, name: &str) -> Vec<Vec<String>> {
        self.read(&format!("calls/{name}"))
            .lines()
            .map(|l| {
                let rest = l.strip_prefix(name).unwrap_or(l);
                rest.strip_prefix('[')
                    .and_then(|r| r.strip_suffix(']'))
                    .map(|r| r.split("][").map(str::to_string).collect())
                    .unwrap_or_default()
            })
            .collect()
    }

    /// The real panel over this folder's tools, hidden as the daemon
    /// starts it.
    pub fn panel(&self) -> Panel {
        // What the daemon loads before its first frame.
        if !crate::config::is_initialized() {
            crate::config::init();
            crate::notes::init();
        }
        let mut reg = Registry::in_dir(&self.path("bin"));
        if let Some(b) = reg.browser.as_mut() {
            b.set_starter(Arc::new(Opened(self.path("calls/opened"))));
        }
        Panel::new(reg)
    }

    /// `prog <args>` (a name on the scratch `PATH` or a path) in `cwd`,
    /// with this process's (the scratch) environment; capped.
    pub fn run_in(&self, prog: &str, args: &[&str], cwd: &Path) -> Out {
        let bin = if prog.contains('/') {
            PathBuf::from(prog)
        } else {
            let p = self.path(&format!("bin/{prog}"));
            if p.exists() { p } else { PathBuf::from(prog) }
        };
        let mut child = Command::new(&bin)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("run {}: {e}", bin.display()));
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let read = |mut r: Box<dyn std::io::Read + Send>| {
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = r.read_to_string(&mut s);
                s
            })
        };
        let (ro, re) = (read(Box::new(out)), read(Box::new(err)));
        let mut status = None;
        poll_until(CLI_CAP, || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        });
        if status.is_none() {
            let _ = child.kill();
            status = child.wait().ok();
        }
        Out {
            code: status.and_then(|s| s.code()),
            stdout: ro.join().unwrap_or_default(),
            stderr: re.join().unwrap_or_default(),
        }
    }

    /// `prog <args>` in `cwd`, which must succeed: its stdout.
    #[track_caller]
    pub fn ok_in(&self, prog: &str, args: &[&str], cwd: &Path) -> String {
        let out = self.run_in(prog, args, cwd);
        assert_eq!(
            out.code,
            Some(0),
            "{prog} {args:?} in {}: exit {:?}\n--- stdout\n{}--- stderr\n{}",
            cwd.display(),
            out.code,
            out.stdout,
            out.stderr
        );
        out.stdout
    }

    // ───────────────────────── Ply ─────────────────────────

    /// Start this scenario's own plyd (its log `ply/plyd.log`) and wait
    /// for its socket.
    pub fn start_ply(&mut self) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path("ply/plyd.log"))
            .expect("open plyd.log");
        let child = Command::new(self.path("bin/plyd"))
            .current_dir(self.path("home"))
            .stdin(Stdio::null())
            .stdout(log.try_clone().expect("log fd"))
            .stderr(log)
            .spawn()
            .expect("spawn plyd");
        self.plyd = Some(child);
        let sock = self.path("run/ply/sock");
        wait_for("plyd's socket to answer", START, || {
            std::os::unix::net::UnixStream::connect(&sock).is_ok()
        });
    }

    /// `ply <args>`: only commands that open nothing (`run` and
    /// `focus-pane` must say `--no-window`).
    pub fn ply(&self, args: &[&str]) -> Out {
        match args.first().copied() {
            Some("run" | "focus-pane") => assert!(
                args.contains(&"--no-window"),
                "`ply {}` without --no-window would open a window",
                args[0]
            ),
            Some("ls" | "close-pane" | "daemon" | "--version") => {}
            other => panic!("`ply {other:?}` is not for a scenario"),
        }
        self.run_in("ply", args, &self.path("home"))
    }

    /// `ply ls --json`.
    #[track_caller]
    pub fn ls(&self) -> Value {
        let out = self.ply(&["ls", "--json"]);
        assert_eq!(out.code, Some(0), "ply ls: {out:?}");
        serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("ply ls --json ({e}): {out:?}"))
    }

    /// `ply run <session> --no-window --json --cwd <cwd> [flags] -- <cmd>`:
    /// the new pane's id.
    #[track_caller]
    pub fn ply_run(&self, session: &str, cwd: &Path, flags: &[&str], cmd: &[&str]) -> u64 {
        let cwd_s = cwd.display().to_string();
        let mut args = vec!["run", session, "--no-window", "--json", "--cwd", &cwd_s];
        args.extend_from_slice(flags);
        args.push("--");
        args.extend_from_slice(cmd);
        let out = self.ply(&args);
        assert_eq!(out.code, Some(0), "ply {args:?}: {out:?}");
        let v: Value = serde_json::from_str(&out.stdout).expect("ply run's JSON");
        v["pane"].as_u64().expect("a pane id")
    }

    /// `bin/linger`: a program that runs until hung up, by a path naming
    /// the folder.
    pub fn linger(&self) -> String {
        self.install("linger", "#!/bin/sh\nwhile :; do sleep 1; done\n")
            .display()
            .to_string()
    }

    // ───────────────────────── git ─────────────────────────

    /// `git <args>` in `cwd` (the scratch global config), which must
    /// succeed: its stdout. The git Folders finds.
    #[track_caller]
    pub fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let git = crate::sources::folders::detect().expect("a git");
        self.ok_in(&git.display().to_string(), args, cwd)
    }

    /// A repository at `home/<rel>`: one commit (`README`) on `main`,
    /// pushed to a bare `origin` at `remotes/<rel>.git` with its upstream
    /// set.
    pub fn repo(&self, rel: &str) -> PathBuf {
        let root = self.path(&format!("home/{rel}"));
        let bare = self.path(&format!("remotes/{rel}.git"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&bare).unwrap();
        self.git(&bare, &["init", "--bare", "--quiet", "-b", "main"]);
        self.git(&root, &["init", "--quiet", "-b", "main"]);
        std::fs::write(root.join("README"), "hello\n").unwrap();
        self.git(&root, &["add", "README"]);
        self.git(&root, &["commit", "--quiet", "-m", "first"]);
        let bare_s = bare.display().to_string();
        self.git(&root, &["remote", "add", "origin", &bare_s]);
        self.git(&root, &["push", "--quiet", "-u", "origin", "main"]);
        root
    }

    // ───────────────────────── Issei ─────────────────────────

    /// `issei <args>` in `home/`, which must succeed: its stdout.
    #[track_caller]
    pub fn issei(&self, args: &[&str]) -> String {
        self.ok_in("issei", args, &self.path("home"))
    }

    /// The fixture project `shop` at `home/work/shop`, onboarded through
    /// the real issei as the user does: one Python app `api` (`[tool.issei]
    /// run`: a program in the folder that runs until stopped), a `.env`
    /// with a secret, and `makefile` as its root `Makefile` (Issei 7.1.0
    /// lists its targets).
    pub fn shop(&self, makefile: &str) -> PathBuf {
        let root = self.path("home/work/shop");
        let linger = self.linger();
        self.write("home/work/shop/Makefile", makefile);
        self.write(
            "home/work/shop/api/pyproject.toml",
            &format!(
                "[project]\nname = \"api\"\nversion = \"0.1.0\"\n\n[tool.issei]\nrun = [\"{linger}\"]\n"
            ),
        );
        self.write("home/work/shop/.env", SHOP_ENV);
        let root_s = root.display().to_string();
        self.issei(&[
            "onboard",
            &root_s,
            "--no-github",
            "--env-file",
            ".env",
            "--json",
        ]);
        root
    }

    // ───────────────────────── the end ─────────────────────────

    /// Stop this scenario's plyd (`ply daemon stop --force`) and wait for
    /// it; the test process then fails on anything left.
    fn finish(&mut self) {
        if let Some(mut child) = self.plyd.take() {
            let out = self.ply(&["daemon", "stop", "--force"]);
            let gone = poll_until(REACT, || child.try_wait().ok().flatten().is_some());
            if !gone {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "[{}] plyd still ran after `ply daemon stop --force`: {out:?}",
                    self.name
                );
            }
        }
    }
}

impl Drop for Sc {
    /// A failed scenario: its plyd goes (the test process then kills what
    /// still names the folder).
    fn drop(&mut self) {
        if let Some(mut child) = self.plyd.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// One pane of a live session in `ply ls --json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneInfo {
    pub session: String,
    /// The tab's index and name.
    pub tab: u64,
    pub tab_name: String,
    pub tab_active: bool,
    pub id: u64,
    /// `ply run --title`'s.
    pub name: String,
    /// The pane's foreground process (`ply` while `--keep` holds it).
    pub process: String,
    pub cwd: String,
}

/// Every pane of every live session.
pub fn panes(ls: &Value) -> Vec<PaneInfo> {
    let mut v = Vec::new();
    let s = |x: &Value| x.as_str().unwrap_or_default().to_string();
    for sess in ls.as_array().into_iter().flatten() {
        if sess["live"] != true {
            continue;
        }
        for tab in sess["tabs"].as_array().into_iter().flatten() {
            for pane in tab["panes"].as_array().into_iter().flatten() {
                v.push(PaneInfo {
                    session: s(&sess["name"]),
                    tab: tab["index"].as_u64().unwrap_or(0),
                    tab_name: s(&tab["name"]),
                    tab_active: tab["active"] == true,
                    id: pane["id"].as_u64().unwrap_or(0),
                    name: s(&pane["name"]),
                    process: s(&pane["process"]),
                    cwd: s(&pane["cwd"]),
                });
            }
        }
    }
    v
}

/// Projects › All projects › `project`, as the keys go: the project's
/// apps and make targets listed.
#[track_caller]
pub fn open_project(p: &mut Panel, project: &str) {
    p.send(crate::Event::ShowIssei);
    p.wait_text("All projects");
    p.select("All projects");
    p.key(Key::Enter);
    p.wait_text(project);
    p.select(project);
    p.key(Key::Enter);
    p.wait_text("make test");
}

/// The Browser's opener in a scenario: each page or program it would
/// start, recorded as one line in `calls/opened`.
struct Opened(PathBuf);

impl crate::sources::browser::Starter for Opened {
    fn start(&self, program: &Path, args: &[String]) -> Result<(), String> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
            .map_err(|e| e.to_string())?;
        writeln!(f, "{} {}", program.display(), args.join(" ")).map_err(|e| e.to_string())
    }
}

/// `scenario! { /// doc  fn name(sc) { ... } }`: a test that runs its
/// body in its own child with its own scratch folder (module docs).
macro_rules! scenario {
    ($(#[$m:meta])* fn $name:ident($sc:ident) $body:block) => {
        $(#[$m])*
        #[test]
        fn $name() {
            $crate::scenarios::common::run(
                module_path!(),
                stringify!($name),
                |$sc: &mut $crate::scenarios::common::Sc| $body,
            );
        }
    };
}
pub(crate) use scenario;
