//! One scenario's folder: every path a product reads (`HOME`,
//! `KLUG_HOME`, `XDG_*`, its socket folder) inside one temp dir, the
//! child's environment an allowlist pointing into it, and nothing of the
//! user's - no real config, store, daemon, Keychain or network.
//!
//! The product's own layer (its store key, its daemon, its config) sets
//! its variables with [`Scratch::set_env`] on top.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;

use crate::procs;
use crate::term::{Term, TermOptions};

/// What differs between products' scratch folders.
#[derive(Clone, Debug)]
pub struct ScratchOptions {
    /// The folder's name starts `<prefix>-<pid>-<n>` (`ksc`, `isc`, `psc`):
    /// short, so a socket inside stays under the 104 bytes a Unix socket
    /// path allows.
    pub prefix: &'static str,
    /// `<env_prefix>_JOBS` caps scenarios at once (default 4),
    /// `<env_prefix>_KEEP=1` keeps every folder (`KLUDGE_SCENARIO`).
    pub env_prefix: &'static str,
    /// The longest path a socket will have inside the folder
    /// (`run/kludge/server.sock`): when the temp dir makes it too long,
    /// the folder goes to `/tmp` instead.
    pub longest_socket: &'static str,
}

/// Scenarios running at once. More than this queue in [`Scratch::new`].
fn max_jobs(env_prefix: &str) -> usize {
    std::env::var(format!("{env_prefix}_JOBS"))
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4)
}

static SLOTS: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

struct Slot;

impl Slot {
    fn take(limit: usize) -> Slot {
        let (m, cv) = &SLOTS;
        let mut used = m.lock().unwrap_or_else(|e| e.into_inner());
        while *used >= limit {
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

/// One scenario's folder (see the module docs). Dropping it kills
/// anything still running that names the folder - on a panic too - and
/// removes the folder (kept when the scenario failed, or with
/// `<env_prefix>_KEEP=1`).
pub struct Scratch {
    pub name: String,
    pub dir: PathBuf,
    opts: ScratchOptions,
    env: Vec<(String, String)>,
    _slot: Slot,
}

impl Scratch {
    /// A new folder: `home/`, `klug/`, `run/` (0700), `bin/` (first on
    /// `PATH`, for stand-ins), and the base environment: `HOME`,
    /// `KLUG_HOME`, `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
    /// `XDG_CACHE_HOME`, `XDG_STATE_HOME` inside it, `PATH=<dir>/bin:
    /// /usr/bin:/bin`, `TERM`, `LANG`, `SHELL=/bin/sh`, `TMPDIR`.
    pub fn new(opts: &ScratchOptions, name: &str) -> Scratch {
        let slot = Slot::take(max_jobs(opts.env_prefix));
        let leaf = format!(
            "{}-{}-{}",
            opts.prefix,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        let mut dir = std::env::temp_dir().join(&leaf);
        if dir.join(opts.longest_socket).as_os_str().len() > 100 {
            dir = PathBuf::from("/tmp").join(&leaf);
        }
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["home", "klug", "run", "bin"] {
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
            ("PATH".into(), format!("{}:/usr/bin:/bin", p("bin"))),
            ("TERM".into(), "xterm-256color".into()),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("SHELL".into(), "/bin/sh".into()),
            ("TMPDIR".into(), std::env::temp_dir().display().to_string()),
        ];
        Scratch {
            name: name.to_string(),
            dir,
            opts: opts.clone(),
            env,
            _slot: slot,
        }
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

    /// `<dir>/<rel>`, executable.
    pub fn write_exe(&self, rel: &str, script: &str) -> PathBuf {
        let p = self.write(rel, script);
        set_mode(&p, 0o755);
        p
    }

    /// A program on the scratch `PATH`: `bin/<name>`, executable.
    pub fn install(&self, name: &str, script: &str) -> PathBuf {
        self.write_exe(&format!("bin/{name}"), script)
    }

    /// Set (or replace) one variable of every process started here.
    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.into(), value.into()));
    }

    /// Leave one variable out of every process started here.
    pub fn remove_env(&mut self, key: &str) {
        self.env.retain(|(k, _)| k != key);
    }

    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    /// One variable's value here.
    pub fn var(&self, key: &str) -> Option<&str> {
        self.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// `bin <args>` for a pty, in `cwd`, with this folder's environment
    /// and nothing else of the caller's.
    pub fn command(&self, bin: &Path, args: &[&str], cwd: &Path) -> CommandBuilder {
        let mut cmd = CommandBuilder::new(bin);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env_clear();
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        cmd
    }

    /// `bin <args>` as a plain child (no terminal), in `cwd`, with this
    /// folder's environment and nothing else of the caller's.
    pub fn std_command(&self, bin: &Path, args: &[&str], cwd: &Path) -> Command {
        let mut cmd = Command::new(bin);
        cmd.args(args).current_dir(cwd).env_clear();
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        cmd
    }

    /// Run `bin <args>` with no terminal in `<dir>/home`, `stdin` written
    /// to it (else /dev/null); killed after `timeout`.
    pub fn run(
        &self,
        bin: &Path,
        args: &[&str],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Output {
        self.run_in(bin, args, &self.dir.join("home"), stdin, timeout)
    }

    /// [`Self::run`] in `cwd`.
    pub fn run_in(
        &self,
        bin: &Path,
        args: &[&str],
        cwd: &Path,
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Output {
        let cmd = self.std_command(bin, args, cwd);
        capped(cmd, &self.name, bin, stdin, timeout)
    }

    /// `<env_prefix>` of this folder's options (`<env_prefix>_JOBS`, ...).
    pub fn env_prefix(&self) -> &'static str {
        self.opts.env_prefix
    }

    /// This folder's environment with `key=value` added.
    pub fn clone_env_with(&self, key: &str, value: &Path) -> Vec<(String, String)> {
        let mut env = self.env.clone();
        env.retain(|(k, _)| k != key);
        env.push((key.into(), value.display().to_string()));
        env
    }

    /// [`Self::run`] with `env` as the child's whole environment (no
    /// stdin), in `<dir>/home`.
    pub fn run_with_env(
        &self,
        bin: &Path,
        args: &[&str],
        env: &[(String, String)],
        timeout: Duration,
    ) -> Output {
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .current_dir(self.dir.join("home"))
            .env_clear();
        for (k, v) in env {
            cmd.env(k, v);
        }
        capped(cmd, &self.name, bin, None, timeout)
    }
}

/// Run `cmd` (its stdin `stdin`, else /dev/null), both pipes read while
/// it runs; killed after `timeout`.
fn capped(
    mut cmd: Command,
    name: &str,
    bin: &Path,
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Output {
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("[{name}] run {}: {e}", bin.display()));
    if let Some(bytes) = stdin {
        let mut w = child.stdin.take().expect("stdin");
        let _ = w.write_all(bytes);
    }
    // Read both pipes while waiting: a chatty child must not block on
    // a full pipe.
    let out = child.stdout.take().expect("stdout");
    let err = child.stderr.take().expect("stderr");
    let reader = |mut r: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
    };
    let (ro, re) = (reader(Box::new(out)), reader(Box::new(err)));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            _ if Instant::now() >= deadline => {
                let _ = child.kill();
                break child.wait().expect("wait for the killed child");
            }
            // A poll of the child process.
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    Output {
        status,
        stdout: ro.join().unwrap_or_default(),
        stderr: re.join().unwrap_or_default(),
    }
}

impl Scratch {
    /// `bin <args>` in a pty, in `cwd`.
    pub fn term(&self, bin: &Path, args: &[&str], cwd: &Path, opts: &TermOptions) -> Term {
        Term::spawn(&self.name, self.command(bin, args, cwd), opts)
    }

    /// Processes still naming this folder, with their command lines.
    pub fn leftovers(&self) -> Vec<(u32, String)> {
        procs::pids_naming(&self.dir)
            .into_iter()
            .map(|p| (p, procs::command_of(p)))
            .collect()
    }

    /// Kill everything still naming this folder - with every process
    /// under it and every process group it leads, which need not name
    /// the folder (an app's server started by its script) and would
    /// otherwise outlive it; an error names what had to be killed. Run
    /// by `Drop`; a product's own stop (its daemon first) calls it last.
    pub fn stop(&mut self) -> Result<(), String> {
        let left = self.leftovers();
        if left.is_empty() {
            return Ok(());
        }
        let pids: Vec<u32> = left.iter().map(|(p, _)| *p).collect();
        // Found before any kill: a killed parent's children are re-parented.
        let under = procs::descendants(&pids);
        for p in &pids {
            if procs::pgid_of(*p) == Some(*p) {
                procs::signal_group(*p, libc::SIGKILL);
            }
        }
        for p in pids.iter().chain(&under) {
            procs::signal(*p, libc::SIGKILL);
        }
        let mut problems: Vec<String> = left
            .into_iter()
            .map(|(pid, what)| format!("process {pid} ({what}) left running: killed"))
            .collect();
        if !under.is_empty() {
            problems.push(format!(
                "and {} process(es) under them: killed",
                under.len()
            ));
        }
        Err(problems.join("; "))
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
        if let Err(e) = self.stop() {
            eprintln!("[{}] cleanup: {e}", self.name);
        }
        let keep = std::thread::panicking()
            || std::env::var_os(format!("{}_KEEP", self.opts.env_prefix)).is_some();
        if keep {
            eprintln!(
                "[{}] scratch folder kept: {}",
                self.name,
                self.dir.display()
            );
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Whether the file at `bin` holds `mark` - a string only a debug build
/// carries (the error text of a test-key override), so a scenario never
/// drives a release binary that would reach the Keychain. Read once per
/// (binary, mark).
pub fn binary_has(bin: &Path, mark: &str) -> bool {
    type Seen = Vec<(PathBuf, String, bool)>;
    static SEEN: Mutex<Seen> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, ok)) = seen.iter().find(|(p, m, _)| p == bin && m == mark) {
        return *ok;
    }
    let m = mark.as_bytes();
    let ok = std::fs::read(bin).is_ok_and(|bytes| bytes.windows(m.len()).any(|w| w == m));
    seen.push((bin.to_path_buf(), mark.to_string(), ok));
    ok
}

/// chmod.
pub fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

/// Every file and folder under `root`, as paths relative to it, sorted:
/// for "the run left nothing behind" checks.
pub fn tree(root: &Path) -> Vec<String> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(at) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap_or(&p).display().to_string();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            out.push(if is_dir { format!("{rel}/") } else { rel });
            if is_dir {
                walk(root, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTS: ScratchOptions = ScratchOptions {
        prefix: "kscn",
        env_prefix: "KLUG_SCENARIO_SELFTEST",
        longest_socket: "run/x/sock",
    };

    /// A child sees the allowlist and nothing of this process's own
    /// environment; a leftover naming the folder fails `finish`; the
    /// folder is gone after a clean drop.
    #[test]
    fn the_child_sees_only_the_scratch_environment_and_a_leftover_is_caught() {
        // SAFETY: a variable only this test reads, set before any child.
        unsafe { std::env::set_var("KLUG_SCENARIO_SECRET_PROBE", "leak") };
        let s = Scratch::new(&OPTS, "env");
        let out = s.run(
            Path::new("/usr/bin/env"),
            &[],
            None,
            Duration::from_secs(10),
        );
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(text.contains(&format!("HOME={}", s.path("home").display())));
        assert!(!text.contains("KLUG_SCENARIO_SECRET_PROBE"), "{text}");
        assert_eq!(s.var("SHELL"), Some("/bin/sh"));

        // `sleep` under a name inside the folder (a script that `exec`s
        // would lose the name: only the command line is matched).
        let lingers = s.path("bin/lingers");
        std::os::unix::fs::symlink("/bin/sleep", &lingers).expect("link sleep");
        let mut child = s
            .std_command(&lingers, &["30"], &s.dir)
            .spawn()
            .expect("spawn");
        let pid = child.id();
        assert!(crate::poll_until(Duration::from_secs(5), || {
            s.leftovers().iter().any(|(p, _)| *p == pid)
        }));
        let dir = s.dir.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.finish()));
        assert!(r.is_err(), "finish must fail on a leftover");
        let _ = child.wait();
        // The panic kept the folder for a look; this test removes it.
        assert!(dir.exists());
        let _ = std::fs::remove_dir_all(&dir);

        let s = Scratch::new(&OPTS, "clean");
        let dir = s.dir.clone();
        s.write("home/a/b.txt", "x");
        assert_eq!(tree(&dir.join("home")), vec!["a/", "a/b.txt"]);
        s.finish();
        assert!(!dir.exists());
    }

    /// A leftover's child that does not name the folder (a server its
    /// script started) dies with it, not orphaned.
    #[test]
    fn a_leftover_takes_the_processes_under_it_along() {
        let mut s = Scratch::new(&OPTS, "tree");
        let script = s.write_exe("bin/parent", "#!/bin/sh\nsleep 30\nexit 0\n");
        let mut child = s.std_command(&script, &[], &s.dir).spawn().expect("spawn");
        let pid = child.id();
        let mut sleeper = None;
        assert!(crate::poll_until(Duration::from_secs(5), || {
            sleeper = procs::children_of(pid).first().copied();
            sleeper.is_some()
        }));
        let sleeper = sleeper.unwrap();
        assert!(!procs::command_of(sleeper).contains(&s.dir.display().to_string()));
        let err = s.stop().expect_err("a leftover");
        assert!(err.contains("1 process(es) under them"), "{err}");
        let _ = child.wait();
        assert!(procs::gone_within(sleeper, Duration::from_secs(5)));
        s.finish();
    }

    /// A CLI call that hangs is killed at its cap; stdin reaches it.
    #[test]
    fn a_call_gets_its_stdin_and_is_capped() {
        let s = Scratch::new(&OPTS, "cap");
        let out = s.run(
            Path::new("/bin/cat"),
            &[],
            Some(b"hello"),
            Duration::from_secs(10),
        );
        assert_eq!(out.stdout, b"hello");
        let t = Instant::now();
        let out = s.run(
            Path::new("/bin/sleep"),
            &["30"],
            None,
            Duration::from_millis(300),
        );
        assert!(!out.status.success());
        assert!(t.elapsed() < Duration::from_secs(10));
        s.finish();
    }
}
