//! A scratch home for one scenario: every Kludge / Issei / klug folder,
//! socket and config path inside one temp dir, a server of its own, and
//! nothing of the user's - no real config, store, server, Keychain or
//! network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;

use crate::term::{Term, TermOptions};

/// The config every scenario's server reads (`$KLUDGE_CONFIG_PATH`):
/// nothing that reaches the network or does background work a scenario
/// does not ask for. A scenario adds to it with [`Scratch::config`].
pub const BASE_CONFIG: &str = r#"
[ui]
update_check = false
markdown_viewer = ""

[router.embeddings]
backend = "disabled"

[coder]
auto_index = false

[coder.index]
watch_git = false
"#;

/// Scenarios running at once (each a server, a client or two). More
/// than this queue in [`Scratch::new`]. `KLUDGE_SCENARIO_JOBS` sets it.
fn max_jobs() -> usize {
    std::env::var("KLUDGE_SCENARIO_JOBS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4)
}

static SLOTS: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

struct Slot;

impl Slot {
    fn take() -> Slot {
        let (m, cv) = &SLOTS;
        let mut used = m.lock().unwrap_or_else(|e| e.into_inner());
        while *used >= max_jobs() {
            used = cv.wait(used).unwrap_or_else(|e| e.into_inner());
        }
        *used += 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let (m, cv) = &SLOTS;
        *m.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        cv.notify_one();
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// One scenario's home (see the module docs). Dropping it stops its
/// server - on a panic too - kills anything left running from it, checks
/// that nothing is, and removes the folder (kept when the scenario
/// failed, or with `KLUDGE_SCENARIO_KEEP=1`).
pub struct Scratch {
    pub name: String,
    pub dir: PathBuf,
    bin: PathBuf,
    env: Vec<(String, String)>,
    config: String,
    server_pid: Option<u32>,
    _slot: Slot,
}

impl Scratch {
    /// A new home for `bin` (the debug-built `kludge`): `home/`,
    /// `klug/`, `run/` (0700), `bin/` (first on `PATH`, for fakes),
    /// `config.toml` ([`BASE_CONFIG`]).
    pub fn new(bin: impl Into<PathBuf>, name: &str) -> Scratch {
        let bin = bin.into();
        assert!(
            is_debug_build(&bin),
            "{}: not a debug build of kludge - a release binary ignores the test store key and \
             would ask the Keychain; scenarios run debug builds only",
            bin.display()
        );
        let slot = Slot::take();
        // Short: the server's socket path must stay under the 104 bytes
        // a Unix socket allows (`<dir>/run/kludge/server.sock`).
        let base = std::env::temp_dir();
        let leaf = format!(
            "ksc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        let mut dir = base.join(&leaf);
        if dir.join("run/kludge/server.sock").as_os_str().len() > 100 {
            dir = PathBuf::from("/tmp").join(&leaf);
        }
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["home", "klug", "run", "bin", "issei", "models"] {
            std::fs::create_dir_all(dir.join(d)).expect("make the scratch dirs");
        }
        let dir = std::fs::canonicalize(&dir).expect("canonical scratch dir");
        set_mode(&dir.join("run"), 0o700);
        std::fs::write(dir.join("NAME"), name).ok();
        let p = |s: &str| dir.join(s).display().to_string();
        let env = vec![
            ("HOME".into(), p("home")),
            ("KLUG_HOME".into(), p("klug")),
            ("XDG_RUNTIME_DIR".into(), p("run")),
            ("XDG_CONFIG_HOME".into(), p("home/.config")),
            ("XDG_DATA_HOME".into(), p("home/.local/share")),
            ("XDG_CACHE_HOME".into(), p("home/.cache")),
            ("XDG_STATE_HOME".into(), p("home/.local/state")),
            ("KLUDGE_DB_PATH".into(), p("klug/kludge.db")),
            ("KLUDGE_CONFIG_PATH".into(), p("config.toml")),
            ("KLUDGE_MODELS_DIR".into(), p("models")),
            ("ISSEI_HOME".into(), p("issei")),
            (
                kludge_storage::key::TEST_KEY_ENV.into(),
                kludge_storage::key::TEST_DB_KEY_HEX.into(),
            ),
            ("PATH".into(), format!("{}:/usr/bin:/bin", p("bin"))),
            ("TERM".into(), "xterm-256color".into()),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("SHELL".into(), "/bin/sh".into()),
            ("TMPDIR".into(), std::env::temp_dir().display().to_string()),
        ];
        let me = Scratch {
            name: name.to_string(),
            dir,
            bin,
            env,
            config: BASE_CONFIG.to_string(),
            server_pid: None,
            _slot: slot,
        };
        me.write("config.toml", &me.config);
        me
    }

    /// `<dir>/<rel>`.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// Write `<dir>/<rel>`, making its folders.
    pub fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("make the file's folders");
        }
        std::fs::write(&p, text).expect("write the scratch file");
        p
    }

    /// A program on the scratch `PATH`: `bin/<name>`, executable.
    pub fn install(&self, name: &str, script: &str) -> PathBuf {
        let p = self.write(&format!("bin/{name}"), script);
        set_mode(&p, 0o755);
        p
    }

    /// Add `toml` to the server's config (before [`Self::start_server`]).
    pub fn config(&mut self, toml: &str) {
        self.config.push('\n');
        self.config.push_str(toml);
        let text = self.config.clone();
        self.write("config.toml", &text);
    }

    /// Set (or replace) one variable of every process started here.
    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.into(), value.into()));
    }

    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    /// `kludge <args>` with no terminal (a CLI verb), in `<dir>/home`;
    /// killed after 60 s.
    pub fn kludge(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(&self.bin);
        cmd.args(args)
            .current_dir(self.dir.join("home"))
            .env_clear();
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run kludge");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                _ if Instant::now() >= deadline => {
                    let _ = child.kill();
                    break;
                }
                // A poll of the child process.
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        child.wait_with_output().expect("kludge's output")
    }

    /// Start this home's server and wait until it answers; remembers its
    /// pid for the stop.
    pub fn start_server(&mut self) {
        let out = self.kludge(&["server", "start"]);
        assert!(
            out.status.success(),
            "[{}] kludge server start: {}\n{}\nserver.log:\n{}",
            self.name,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            self.server_log()
        );
        let st = self.kludge(&["server", "status", "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&st.stdout).unwrap_or_default();
        self.server_pid = v["server"]["pid"].as_u64().map(|p| p as u32);
        assert!(
            self.server_pid.is_some(),
            "[{}] no server pid in {v}",
            self.name
        );
    }

    pub fn server_pid(&self) -> Option<u32> {
        self.server_pid
    }

    /// The server's log, for a failure message.
    pub fn server_log(&self) -> String {
        let mut out = String::new();
        for rel in ["klug/data/kludge/server.log", "home/.kludge/server.log"] {
            if let Ok(t) = std::fs::read_to_string(self.dir.join(rel)) {
                let tail: Vec<&str> = t.lines().rev().take(40).collect();
                out.push_str(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            }
        }
        out
    }

    /// The command for a client: `kludge <args>` in `cwd` with this
    /// home's environment and nothing else of the caller's.
    pub fn command(&self, args: &[&str], cwd: &Path) -> CommandBuilder {
        let mut cmd = CommandBuilder::new(&self.bin);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env_clear();
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        cmd
    }

    /// A client in a pty of `rows` x `cols` (a terminal that answers
    /// queries), in `cwd`.
    pub fn client(&self, args: &[&str], cwd: &Path, rows: u16, cols: u16) -> Term {
        self.client_with(
            args,
            cwd,
            &TermOptions {
                rows,
                cols,
                answer_queries: true,
            },
        )
    }

    pub fn client_with(&self, args: &[&str], cwd: &Path, opts: &TermOptions) -> Term {
        Term::spawn(&self.name, self.command(args, cwd), opts)
    }

    /// Stop the server and everything started from this home; an error
    /// names what had to be killed. Run by `Drop`; call it at the end of
    /// a scenario to have a leftover fail the scenario.
    pub fn stop(&mut self) -> Result<(), String> {
        let mut problems = Vec::new();
        if let Some(pid) = self.server_pid.take() {
            let _ = self.kludge(&["server", "stop"]);
            if !gone_within(pid, Duration::from_secs(15)) {
                kill(pid, libc::SIGKILL);
                problems.push(format!(
                    "server {pid} still running after `kludge server stop`: killed"
                ));
            }
        }
        // Anything with this home in its arguments (a fake Issei, a
        // client): there should be none.
        for pid in pids_naming(&self.dir) {
            let what = command_of(pid);
            kill(pid, libc::SIGKILL);
            problems.push(format!("process {pid} ({what}) left running: killed"));
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }

    /// [`Self::stop`], failing the scenario on a leftover.
    #[track_caller]
    pub fn finish(mut self) {
        if let Err(e) = self.stop() {
            panic!("[{}] {e}", self.name);
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let stopped = self.stop();
        if let Err(e) = &stopped {
            eprintln!("[{}] cleanup: {e}", self.name);
        }
        let keep = std::thread::panicking() || std::env::var_os("KLUDGE_SCENARIO_KEEP").is_some();
        if keep {
            eprintln!("[{}] scratch home kept: {}", self.name, self.dir.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Whether `bin` honours `KLUDGE_TEST_DB_KEY`: only a debug build holds
/// that override's error text (`kludge-storage` `key::env_override`,
/// `cfg(debug_assertions)`). Read once per binary.
fn is_debug_build(bin: &Path) -> bool {
    static SEEN: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, ok)) = seen.iter().find(|(p, _)| p == bin) {
        return *ok;
    }
    const MARK: &[u8] = b" is not 64 hex digits";
    let ok = std::fs::read(bin).is_ok_and(|bytes| bytes.windows(MARK.len()).any(|w| w == MARK));
    seen.push((bin.to_path_buf(), ok));
    ok
}

fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn kill(pid: u32, sig: libc::c_int) {
    // SAFETY: a pid this scenario started (its server, or a process with
    // its scratch home in its arguments).
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

/// Polls every 20 ms until `pid` is gone or `timeout` passes.
fn gone_within(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// Processes whose command line holds `dir` (`pgrep -f`), this test
/// process left out.
/// `s` as a literal in an extended regex (pgrep's).
fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.^$|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `ps`'s command line of `pid` (for the leftover report).
fn command_of(pid: u32) -> String {
    Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Processes whose arguments name a path inside `dir`. The pattern ends
/// in `/`: `ksc-7-1` alone would also match `ksc-7-10`, another
/// scenario's home, and kill its processes.
fn pids_naming(dir: &Path) -> Vec<u32> {
    let pattern = format!("{}/", regex_escape(&dir.display().to_string()));
    let Ok(out) = Command::new("/usr/bin/pgrep")
        .arg("-f")
        .arg(pattern)
        .output()
    else {
        return Vec::new();
    };
    let me = std::process::id();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .filter(|p| *p != me)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Home `...-1` never claims a process of home `...-10` (a parallel
    /// run's stop killed another scenario's fake Issei that way).
    #[test]
    fn a_home_finds_only_its_own_processes() {
        let base = std::env::temp_dir().join(format!("ksc-self-{}", std::process::id()));
        let (one, ten) = (base.join("h-1"), base.join("h-10"));
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 30; :", "sh"])
            .arg(ten.join("bin/issei"))
            .spawn()
            .expect("spawn sh");
        let pid = child.id();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !pids_naming(&ten).contains(&pid) {
            assert!(
                std::time::Instant::now() < deadline,
                "pgrep never saw {pid}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!pids_naming(&one).contains(&pid));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(regex_escape("a.b+c"), "a\\.b\\+c");
    }
}
