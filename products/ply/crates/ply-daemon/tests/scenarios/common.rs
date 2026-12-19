//! What every scenario starts from: a scratch folder (`klug-scenario`'s
//! `Scratch`) with Ply's layer on top - its own `plyd`, the real `ply`
//! for every command, and a stop that fails the scenario on anything
//! plyd started that outlives it.
//!
//! The binaries are hard-linked into `<dir>/bin/`, so every process they
//! start names the folder (`<dir>/bin/plyd`, `<dir>/bin/ply __keep`) and
//! the leftover check finds it by that name alone. `ply` looks for the
//! plyd beside itself when none answers, so even a daemon `ply` starts is
//! the scratch one.
//!
//! Nothing reaches the desktop or the user's Ply: the environment is an
//! allowlist (`env_clear`) pointing into the folder; every `ply run` and
//! `ply focus-pane` carries `--no-window` (refused otherwise, before
//! anything runs); `pkill`, `pgrep`, `osascript`, `open`, `notify-send`,
//! `screencapture` and `security` on the scratch `PATH` are stand-ins that
//! only record the call, and a call fails the scenario; plyd's key is the
//! debug build's directory store (`PLY_TEST_KEYSTORE`), never the
//! Keychain; and a release binary, which would use the Keychain, is
//! refused.

use klug_scenario::{Scratch, ScratchOptions, scratch};
pub use klug_scenario::{poll_until, procs, secs, wait_for};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

/// How long plyd may take to answer on a fresh socket: a debug build,
/// several scenarios at once.
pub const START: Duration = Duration::from_secs(30);
/// How long a reaction (a layout, a notice, a file a pane writes) may take.
/// A hang catcher, not the assertion.
pub const REACT: Duration = Duration::from_secs(10);
/// One `ply` command's cap.
const CLI_CAP: Duration = Duration::from_secs(30);

const OPTS: ScratchOptions = ScratchOptions {
    prefix: "psc",
    env_prefix: "PLY_SCENARIO",
    longest_socket: "run/ply/sock",
};

/// A string only debug builds of plyd carry: the test key store's
/// variable, compiled out of a release build (`keystore::Keystore::from_env`),
/// which would use the Keychain instead.
const PLYD_DEBUG_MARK: &str = "PLY_TEST_KEYSTORE";
/// Overflow checks are on in the dev profile only; a release `ply` has no
/// such panic text.
const PLY_DEBUG_MARK: &str = "attempt to add with overflow";

/// Programs a scenario's Ply must never run: each is a stand-in on the
/// scratch `PATH` that records its call (`<dir>/called`). `pkill -x plyd`
/// is what `ply` does to a daemon too old to say `VersionMismatch`; the
/// rest would reach the desktop.
const STAND_INS: &[&str] = &[
    "pkill",
    "pgrep",
    "osascript",
    "notify-send",
    "terminal-notifier",
    "open",
    "screencapture",
    "security",
];

/// The plyd under test: the one this test binary was built with, or
/// `$PLY_SCENARIO_PLYD` (an older debug build, to show a scenario fails
/// before its fix).
pub fn plyd_bin() -> PathBuf {
    std::env::var_os("PLY_SCENARIO_PLYD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_plyd")))
}

/// The `ply` under test: `$PLY_SCENARIO_PLY`, else the workspace's debug
/// `ply`, built first. `ply` is ply-gui's binary, and Cargo only hands an
/// integration test its own package's binaries, so the suite asks the
/// same cargo for it once, into the same target folder: a no-op when
/// `cargo test --workspace` has just built it, and never a stale `ply`.
pub fn ply_bin() -> PathBuf {
    static PLY: OnceLock<PathBuf> = OnceLock::new();
    PLY.get_or_init(|| {
        if let Some(p) = std::env::var_os("PLY_SCENARIO_PLY") {
            return PathBuf::from(p);
        }
        let plyd = PathBuf::from(env!("CARGO_BIN_EXE_plyd"));
        let profile = plyd.parent().expect("plyd's folder");
        let target = profile.parent().expect("the target folder");
        let mut cmd = std::process::Command::new(
            std::env::var_os("CARGO").unwrap_or_else(|| env!("CARGO").into()),
        );
        cmd.args(["build", "--quiet", "-p", "ply-gui", "--bin", "ply"])
            .arg("--manifest-path")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml"))
            .arg("--target-dir")
            .arg(target);
        if profile.file_name().is_some_and(|n| n == "release") {
            cmd.arg("--release");
        }
        let st = cmd.status().expect("run cargo to build ply");
        assert!(st.success(), "cargo build -p ply-gui --bin ply failed");
        profile.join("ply")
    })
    .clone()
}

/// What one `ply` command did.
#[derive(Debug)]
pub struct Out {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// One scenario's Ply (see the module docs).
pub struct Ply {
    pub s: Scratch,
    /// `<dir>/bin/ply`, `<dir>/bin/plyd`.
    pub ply: PathBuf,
    pub plyd: PathBuf,
    /// `<dir>/run/ply/sock`.
    pub sock: PathBuf,
    daemon: Option<Child>,
    /// What plyd was seen running (pid, command line): it must all be
    /// gone once plyd is.
    started: Vec<(u32, String)>,
}

impl Ply {
    /// A scratch Ply, its daemon not started.
    pub fn new(name: &str) -> Ply {
        let (plyd_src, ply_src) = (plyd_bin(), ply_bin());
        assert!(
            scratch::binary_has(&plyd_src, PLYD_DEBUG_MARK),
            "{} is not a debug build: a release plyd keeps its key in the Keychain",
            plyd_src.display()
        );
        assert!(
            scratch::binary_has(&ply_src, PLY_DEBUG_MARK),
            "{} is not a debug build",
            ply_src.display()
        );
        // plyd has no way to the desktop: a notice is only a message to a
        // window, and the only window here is the stand-in.
        assert!(
            !scratch::binary_has(&plyd_src, "osascript"),
            "plyd can post desktop notices now; keep the scenarios off the desktop"
        );
        let mut s = Scratch::new(&OPTS, name);
        let (ply, plyd) = (s.path("bin/ply"), s.path("bin/plyd"));
        link_or_copy(&ply_src, &ply);
        link_or_copy(&plyd_src, &plyd);
        // The panes' shell, by a path naming the folder.
        std::os::unix::fs::symlink("/bin/sh", s.path("bin/sh")).expect("link sh");
        let called = s.path("called");
        for name in STAND_INS {
            s.install(
                name,
                &format!(
                    "#!/bin/sh\necho \"{name} $*\" >> '{}'\nexit 1\n",
                    called.display()
                ),
            );
        }
        for d in ["state", "keys"] {
            std::fs::create_dir_all(s.path(d)).expect("make the state folders");
            scratch::set_mode(&s.path(d), 0o700);
        }
        let config = s.write(
            "config.toml",
            &format!(
                "[shell]\nprogram = \"{}\"\nlogin = false\nhistory = false\n",
                s.path("bin/sh").display()
            ),
        );
        let p = |rel: &str| s.path(rel).display().to_string();
        let env = [
            ("PLY_STATE_DIR", p("state")),
            ("PLY_TEST_KEYSTORE", p("keys")),
            ("PLY_CONFIG", config.display().to_string()),
            ("PLY_NO_FOCUS", "1".into()),
            ("PLY_NO_RELAUNCH", "1".into()),
        ];
        for (k, v) in env {
            s.set_env(k, &v);
        }
        let sock = s.path("run/ply/sock");
        Ply {
            s,
            ply,
            plyd,
            sock,
            daemon: None,
            started: Vec::new(),
        }
    }

    /// [`Ply::new`] with its plyd started and answering.
    pub fn started(name: &str) -> Ply {
        let mut p = Ply::new(name);
        p.start_daemon();
        p
    }

    /// Start `<dir>/bin/plyd` (its log in `<dir>/plyd.log`) and wait for
    /// its socket to answer.
    pub fn start_daemon(&mut self) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.s.path("plyd.log"))
            .expect("open plyd.log");
        let child = self
            .s
            .std_command(&self.plyd, &[], &self.s.path("home"))
            .stdin(Stdio::null())
            .stdout(log.try_clone().expect("log fd"))
            .stderr(log)
            .spawn()
            .expect("spawn plyd");
        self.daemon = Some(child);
        let sock = self.sock.clone();
        wait_for("plyd's socket to answer", START, || {
            std::os::unix::net::UnixStream::connect(&sock).is_ok()
        });
    }

    /// The plyd this scenario started.
    pub fn daemon_pid(&self) -> u32 {
        self.daemon.as_ref().expect("plyd started").id()
    }

    /// `<dir>/<rel>`.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.s.path(rel)
    }

    /// `<dir>/<rel>` as a string, for an argument.
    pub fn arg(&self, rel: &str) -> String {
        self.s.path(rel).display().to_string()
    }

    /// Run `ply <args>`. Only commands that open nothing: `run` and
    /// `focus-pane` must say `--no-window` (before any `--`).
    pub fn ply(&self, args: &[&str]) -> Out {
        let window_flag = || {
            let end = args.iter().position(|a| *a == "--").unwrap_or(args.len());
            args[..end].contains(&"--no-window")
        };
        match args.first().copied() {
            Some("run" | "focus-pane") => assert!(
                window_flag(),
                "`ply {}` without --no-window would open a window: {args:?}",
                args[0]
            ),
            Some("ls" | "close-pane" | "daemon" | "send" | "inspect" | "delete") => {}
            other => panic!("`ply {other:?}` is not a command a scenario may run: {args:?}"),
        }
        let out = self.s.run(&self.ply, args, None, CLI_CAP);
        Out {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// `ply <args>`, which must succeed; its stdout.
    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> String {
        let out = self.ply(args);
        assert_eq!(out.code, Some(0), "ply {args:?} failed: {out:?}");
        out.stdout
    }

    /// `ply <args>`, which must fail with exit 1 and `Error: ...`; the
    /// error.
    #[track_caller]
    pub fn refused(&self, args: &[&str]) -> String {
        let out = self.ply(args);
        assert_eq!(out.code, Some(1), "ply {args:?} was not refused: {out:?}");
        assert!(out.stderr.contains("Error: "), "{out:?}");
        out.stderr
    }

    /// `ply <args>`, its stdout parsed as exactly one JSON value.
    #[track_caller]
    pub fn json(&self, args: &[&str]) -> Value {
        let out = self.ok(args);
        serde_json::from_str(&out)
            .unwrap_or_else(|e| panic!("ply {args:?} printed more than JSON ({e}): {out:?}"))
    }

    /// `ply ls --json`.
    #[track_caller]
    pub fn ls(&self) -> Value {
        self.json(&["ls", "--json"])
    }

    /// `ply run <session> --no-window --json <flags> -- <cmd>`: the new
    /// pane's id.
    #[track_caller]
    pub fn run(&self, session: &str, flags: &[&str], cmd: &[&str]) -> u64 {
        let mut args = vec!["run", session, "--no-window", "--json"];
        args.extend_from_slice(flags);
        args.push("--");
        args.extend_from_slice(cmd);
        let v = self.json(&args);
        assert_eq!(v["session"], session, "{v}");
        v["pane"].as_u64().expect("a pane id")
    }

    /// Write a script to `<dir>/bin/<name>` and return its path.
    pub fn script(&self, name: &str, body: &str) -> String {
        self.s
            .install(name, &format!("#!/bin/sh\n{body}"))
            .display()
            .to_string()
    }

    /// `bin/waiter <file> [code]`: waits for the file, then exits with
    /// the code (0).
    pub fn waiter(&self) -> String {
        self.script(
            "waiter",
            "while [ ! -e \"$1\" ]; do sleep 0.05; done\nexit \"${2:-0}\"\n",
        )
    }

    /// `bin/linger`: runs until hung up (SIGHUP's default).
    pub fn linger(&self) -> String {
        self.script("linger", "while :; do sleep 1; done\n")
    }

    /// Create `<dir>/<rel>` (a waiter's cue).
    pub fn touch(&self, rel: &str) {
        self.s.write(rel, "");
    }

    /// `<dir>/<rel>`'s text, empty when missing.
    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.s.path(rel)).unwrap_or_default()
    }

    /// Note everything plyd is running now (its descendants), for
    /// [`Ply::finish`].
    pub fn track(&mut self) {
        let Some(root) = self.daemon.as_ref().map(|c| c.id()) else {
            return;
        };
        let table = procs::table();
        let mut todo = vec![root];
        while let Some(pid) = todo.pop() {
            for (p, pp, cmd) in &table {
                if *pp == pid && !self.started.iter().any(|(q, _)| q == p) {
                    self.started.push((*p, cmd.clone()));
                    todo.push(*p);
                }
            }
        }
    }

    /// Of what plyd was seen running, what is still there (the same pid
    /// with the same command line).
    pub fn outlived(&self) -> Vec<(u32, String)> {
        let table = procs::table();
        self.started
            .iter()
            .filter(|(p, cmd)| table.iter().any(|(q, _, c)| q == p && c == cmd))
            .cloned()
            .collect()
    }

    /// Wait for the plyd this scenario started to exit; false at `timeout`.
    pub fn daemon_exits_within(&mut self, timeout: Duration) -> bool {
        let Some(child) = self.daemon.as_mut() else {
            return true;
        };
        let gone = poll_until(timeout, || child.try_wait().ok().flatten().is_some());
        if gone {
            self.daemon = None;
        }
        gone
    }

    /// End the scenario: `ply daemon stop --force`, plyd gone, then fail
    /// on anything it ran that outlived it, any process still naming the
    /// folder, and any call to a stand-in.
    #[track_caller]
    pub fn finish(mut self) {
        let mut problems = Vec::new();
        if self.daemon.is_some() {
            self.track();
            let out = self.ply(&["daemon", "stop", "--force"]);
            if out.code != Some(0) {
                problems.push(format!("ply daemon stop --force: {out:?}"));
            }
            if !self.daemon_exits_within(REACT) {
                problems.push("plyd still running after `ply daemon stop --force`".into());
            }
        }
        // A program gets SIGHUP when plyd goes; give it time to act on it.
        poll_until(secs(5), || self.outlived().is_empty());
        for (pid, cmd) in self.outlived() {
            procs::signal(pid, libc::SIGKILL);
            problems.push(format!("{pid} ({cmd}) outlived plyd: killed"));
        }
        let called = self.read("called");
        if !called.is_empty() {
            problems.push(format!("a stand-in was called: {called}"));
        }
        if let Err(e) = self.s.stop() {
            problems.push(e);
        }
        if !problems.is_empty() {
            panic!("[{}] {}", self.s.name, problems.join("; "));
        }
    }
}

impl Drop for Ply {
    /// On a failed scenario: plyd and whatever it ran are killed (the
    /// `Scratch` then kills what names the folder and keeps it).
    fn drop(&mut self) {
        if let Some(pid) = self.daemon.as_ref().map(Child::id) {
            self.track();
            procs::signal(pid, libc::SIGKILL);
            if let Some(mut child) = self.daemon.take() {
                let _ = child.wait();
            }
        }
        for (pid, _) in self.outlived() {
            procs::signal(pid, libc::SIGKILL);
        }
    }
}

/// Hard-link `src` to `dst` (the same file, under a name in the folder),
/// else copy it.
fn link_or_copy(src: &Path, dst: &Path) {
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst).unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
        scratch::set_mode(dst, 0o755);
    }
}

/// How many pty masters process `pid` holds open: each pane plyd keeps
/// costs some (its master, and the reader's and writer's copies), so this
/// is how a scenario sees a pane's terminal actually let go. From
/// `/proc` on Linux and `lsof` on macOS; only ever pointed at a scratch
/// plyd.
pub fn pty_masters(pid: u32) -> usize {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .map(|d| {
                d.flatten()
                    .filter(|e| {
                        std::fs::read_link(e.path()).is_ok_and(|t| {
                            t.as_os_str() == "/dev/ptmx" || t.starts_with("/dev/pts/ptmx")
                        })
                    })
                    .count()
            })
            .unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = std::process::Command::new("/usr/sbin/lsof")
            .args([
                "-n",
                "-P",
                "-a",
                "-p",
                &pid.to_string(),
                "-d",
                "0-65535",
                "-Fn",
            ])
            .output()
            .expect("run lsof");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| *l == "n/dev/ptmx")
            .count()
    }
}

/// The session `name` in `ply ls --json`.
pub fn session<'a>(ls: &'a Value, name: &str) -> Option<&'a Value> {
    ls.as_array()?.iter().find(|s| s["name"] == name)
}

/// Pane `id` in a running session of `ply ls --json`, with the session's
/// name and its tab. A session that ended stays listed from disk (`live`
/// false, its saved panes) for 10 s; its panes run nowhere.
pub fn pane(ls: &Value, id: u64) -> Option<(String, usize, Value)> {
    for s in ls.as_array()?.iter().filter(|s| s["live"] == true) {
        for (t, tab) in s["tabs"].as_array()?.iter().enumerate() {
            for p in tab["panes"].as_array()? {
                if p["id"] == id {
                    return Some((s["name"].as_str()?.to_string(), t, p.clone()));
                }
            }
        }
    }
    None
}

/// The tabs of session `name`: each tab's pane ids.
pub fn tabs(ls: &Value, name: &str) -> Vec<Vec<u64>> {
    session(ls, name)
        .and_then(|s| s["tabs"].as_array())
        .map(|tabs| {
            tabs.iter()
                .map(|t| {
                    t["panes"]
                        .as_array()
                        .map(|ps| ps.iter().filter_map(|p| p["id"].as_u64()).collect())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default()
}
