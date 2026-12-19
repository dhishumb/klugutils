//! Run an external command with a deadline (3.6.0): the Containers source
//! and `terminal.rs` shell out to `podman`, `docker` and `ply`, any of
//! which can hang (a wedged VM, a daemon that never answers). Both pipes
//! are drained on threads so a large listing cannot fill a pipe and stall
//! the child while we wait for it. `stream_input` (3.8.0 as `stream`)
//! hands the output over as it arrives, for the Kludge run view. Since
//! 3.9.0 it and `run_input` can give the child a stdin (a value to store,
//! a curl command), so that never goes on the command line.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Why a command did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// It could not be started (`No such file or directory`).
    Spawn(String),
    /// It ran past the deadline and was killed.
    TimedOut,
    /// It exited unsuccessfully; what it wrote to stderr.
    Exit(String),
    /// `run_with`'s cancel flag was set (a newer call replaced it).
    Cancelled,
}

impl Failure {
    /// The first non-blank line of stderr (empty for the other kinds).
    pub fn first_line(&self) -> &str {
        match self {
            Failure::Exit(err) => err.lines().map(str::trim).find(|l| !l.is_empty()),
            _ => None,
        }
        .unwrap_or("")
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Spawn(e) => write!(f, "{e}"),
            Failure::TimedOut => write!(f, "did not answer"),
            Failure::Cancelled => write!(f, "cancelled"),
            Failure::Exit(_) => match self.first_line() {
                "" => write!(f, "failed"),
                l => write!(f, "{l}"),
            },
        }
    }
}

/// The program a spawn runs. Test builds only, in a scenario's child
/// (`PLUCK_SCENARIO_CHILD` names its scratch folder, `src/scenarios/`):
/// a program that reaches the user's desktop by its absolute path, so
/// no stand-in on PATH can stand for it (`open`, `osascript`,
/// `xdg-open`), or another copy of this binary (`pluck settings` is the
/// test binary there), is not run. It is recorded in the scratch
/// folder's `calls/FORBIDDEN`, which fails the scenario, and
/// `/usr/bin/false` runs instead. Everywhere else: `bin`.
#[cfg(test)]
pub fn guarded<'a, S: AsRef<std::ffi::OsStr>>(
    bin: &'a Path,
    args: &[S],
) -> std::borrow::Cow<'a, Path> {
    use std::borrow::Cow;
    let Some(dir) = std::env::var_os("PLUCK_SCENARIO_CHILD") else {
        return Cow::Borrowed(bin);
    };
    let desktop = ["/usr/bin/open", "/usr/bin/osascript", "/usr/bin/xdg-open"]
        .iter()
        .any(|p| bin == Path::new(p));
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let own = std::env::current_exe().is_ok_and(|me| canon(&me) == canon(bin));
    if !desktop && !own {
        return Cow::Borrowed(bin);
    }
    let mut line = bin.display().to_string();
    for a in args {
        line.push_str(&format!("[{}]", a.as_ref().to_string_lossy()));
    }
    let calls = Path::new(&dir).join("calls/FORBIDDEN");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(calls)
    {
        let _ = writeln!(f, "{line}");
    }
    Cow::Borrowed(Path::new("/usr/bin/false"))
}

#[cfg(not(test))]
#[inline(always)]
pub fn guarded<'a, S: AsRef<std::ffi::OsStr>>(
    bin: &'a Path,
    _args: &[S],
) -> std::borrow::Cow<'a, Path> {
    std::borrow::Cow::Borrowed(bin)
}

/// Run `bin args…` with stdin closed; its stdout, or why it failed.
pub fn run(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, Failure> {
    run_with(bin, args, timeout, None, usize::MAX)
        .1
        .map(|o| o.text)
}

/// What `run_with` read from stdout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub text: String,
    /// Stdout went past the cap; `text` holds its first `cap` bytes.
    pub truncated: bool,
    /// What it wrote to stderr (some CLIs print their help there).
    pub stderr: String,
}

/// `run`, plus: `cancel` (when it turns true the child is killed and the
/// result is `Failure::Cancelled`), and at most `cap` bytes of stdout are
/// kept (the rest is read and dropped, so the child never blocks on a
/// full pipe). The exit code comes first (None when it never exited:
/// not started, timed out, cancelled, or killed by a signal).
pub fn run_with(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    cap: usize,
) -> (Option<i32>, Result<Output, Failure>) {
    run_input(bin, args, None, timeout, cancel, cap)
}

/// Start `bin args…`, both output pipes captured; `input` (None: stdin
/// closed) is written to its stdin on a thread, which then closes it, so
/// a child that writes before it reads cannot deadlock us.
fn spawn(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    env: &[(String, String)],
) -> Result<std::process::Child, Failure> {
    spawn_env(bin, args, input, env, None)
}

/// `spawn`; with `keep_only`, the child's environment is only those of
/// this process's variables (plus `env`).
fn spawn_env(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    env: &[(String, String)],
    keep_only: Option<&[&str]>,
) -> Result<std::process::Child, Failure> {
    let mut cmd = Command::new(guarded(bin, args).as_ref());
    if let Some(keep) = keep_only {
        cmd.env_clear();
        for k in keep {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
    }
    let mut child = cmd
        .args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Failure::Spawn(e.to_string()))?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            // A child that exits without reading gives EPIPE: not ours to report.
            let _ = stdin.write_all(&data);
        });
    }
    Ok(child)
}

/// `run_with`, with `input` on the child's stdin.
pub fn run_input(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    cap: usize,
) -> (Option<i32>, Result<Output, Failure>) {
    run_full(bin, args, input, &[], timeout, cancel, cap)
}

/// `run_with`, `env` added to the child's environment (3.16.0: the PATH
/// `ply run` hands on to an Issei launch).
pub fn run_env(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
) -> (Option<i32>, Result<Output, Failure>) {
    run_full(bin, args, None, env, timeout, None, usize::MAX)
}

/// `run_env` that `cancel` stops (3.41.0: a text search a newer one
/// replaces).
pub fn run_env_with(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> (Option<i32>, Result<Output, Failure>) {
    run_full(bin, args, None, env, timeout, cancel, usize::MAX)
}

fn run_full(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    env: &[(String, String)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    cap: usize,
) -> (Option<i32>, Result<Output, Failure>) {
    let (code, r) = run_raw(bin, args, input, env, timeout, cancel, cap);
    (
        code,
        r.map(|o| Output {
            text: String::from_utf8_lossy(&o.bytes).into_owned(),
            truncated: o.truncated,
            stderr: o.stderr,
        }),
    )
}

/// What `run_bytes` read from stdout: the bytes as they came (3.29.0: a
/// file's raw contents, which may not be text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawOutput {
    pub bytes: Vec<u8>,
    /// Stdout went past the cap; `bytes` holds its first `cap` bytes.
    pub truncated: bool,
    pub stderr: String,
}

/// `run_env` with a cancel flag and a cap, stdout kept as bytes (3.29.0:
/// `gh api` with GitHub's raw media type, for Repos' preview and saves).
pub fn run_bytes(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    cap: usize,
) -> (Option<i32>, Result<RawOutput, Failure>) {
    run_raw(bin, args, None, env, timeout, cancel, cap)
}

fn run_raw(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    env: &[(String, String)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    cap: usize,
) -> (Option<i32>, Result<RawOutput, Failure>) {
    let mut child = match spawn(bin, args, input, env) {
        Ok(c) => c,
        Err(f) => return (None, Err(f)),
    };
    let pipe = |r: Option<Box<dyn Read + Send>>, cap: usize| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut over = false;
            if let Some(mut r) = r {
                let _ = (&mut r).take(cap as u64).read_to_end(&mut buf);
                // Anything past the cap is drained, not kept.
                over = std::io::copy(&mut r, &mut std::io::sink()).is_ok_and(|n| n > 0);
            }
            (buf, over)
        })
    };
    let out = pipe(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        cap,
    );
    let err = pipe(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        64 * 1024,
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            return (None, Err(Failure::Cancelled));
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return (None, Err(Failure::TimedOut));
            }
            Err(e) => return (None, Err(Failure::Spawn(e.to_string()))),
        }
    };
    let (stdout, truncated) = out.join().unwrap_or_default();
    let (stderr, _) = err.join().unwrap_or_default();
    let result = if status.success() {
        Ok(RawOutput {
            bytes: stdout,
            truncated,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    } else {
        Err(Failure::Exit(String::from_utf8_lossy(&stderr).into_owned()))
    };
    (status.code(), result)
}

/// The pipe a `stream` chunk came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe {
    Out,
    Err,
}

/// How long `stream_input` keeps reading after the child is gone (a grandchild
/// can hold the pipes open).
const DRAIN: Duration = Duration::from_secs(2);

/// `run_input`, streaming: each chunk of stdout or stderr goes to `sink`
/// in the order it arrived, while the child runs. `input` (None: stdin
/// closed) goes to its stdin. The exit code comes first, as in
/// `run_with`; a non-zero exit is `Failure::Exit` with an empty text (the
/// sink has seen stderr).
pub fn stream_input(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    match spawn(bin, args, input, &[]) {
        Ok(child) => pump(
            child,
            Some(Instant::now() + timeout),
            cancel,
            None,
            false,
            sink,
        ),
        Err(f) => (None, Err(f)),
    }
}

/// `bin args…` in `cwd` as the leader of a process group of its own,
/// stdin closed (`/dev/null`), `env` added to the environment and the
/// variables named in `unset` taken out of it (Unreleased: the Folders
/// source's git and gh).
fn group_command(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    unset: &[&str],
    cwd: &Path,
) -> Command {
    let mut cmd = Command::new(guarded(bin, args).as_ref());
    for k in unset {
        cmd.env_remove(k);
    }
    cmd.args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

/// A bounded read in a group of its own (Unreleased, the Folders source:
/// `git status`, `git branch`, `gh pr list`): `group_command`, at most
/// `cap` bytes of stdout kept, and past `timeout` the whole group is
/// killed (a read only: nothing it does needs cleaning up), so a git
/// that hangs (a network filesystem, a credential helper waiting) never
/// holds the caller longer than that. The exit code comes first; stderr
/// is in `Failure::Exit` (or `RawOutput::stderr` on success).
pub fn run_group(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    unset: &[&str],
    cwd: &Path,
    timeout: Duration,
    cap: usize,
) -> (Option<i32>, Result<RawOutput, Failure>) {
    let child = match group_command(bin, args, env, unset, cwd).spawn() {
        Ok(c) => c,
        Err(e) => return (None, Err(Failure::Spawn(e.to_string()))),
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut truncated = false;
    let (code, r) = pump(
        child,
        Some(Instant::now() + timeout),
        None,
        None,
        true,
        &mut |pipe, b| match pipe {
            Pipe::Out => {
                let room = cap.saturating_sub(out.len());
                if b.len() > room {
                    truncated = true;
                }
                out.extend_from_slice(&b[..b.len().min(room)]);
            }
            Pipe::Err if err.len() < 64 * 1024 => err.extend_from_slice(b),
            Pipe::Err => {}
        },
    );
    let stderr = String::from_utf8_lossy(&err).into_owned();
    match r {
        Ok(()) => (
            code,
            Ok(RawOutput {
                bytes: out,
                truncated,
                stderr,
            }),
        ),
        Err(Failure::Exit(_)) => (code, Err(Failure::Exit(stderr))),
        Err(f) => (code, Err(f)),
    }
}

/// `stream_group` with variables taken out of the environment too
/// (Unreleased, the Folders source's git and gh runs: `GPG_TTY`).
#[allow(clippy::too_many_arguments)]
pub fn stream_group_env(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    unset: &[&str],
    cwd: &Path,
    stop: &AtomicBool,
    on_pid: &mut dyn FnMut(u32),
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    match group_command(bin, args, env, unset, cwd).spawn() {
        Ok(child) => {
            on_pid(child.id());
            pump(child, None, Some(stop), Some(terminate_group), false, sink)
        }
        Err(e) => (None, Err(Failure::Spawn(e.to_string()))),
    }
}

/// `stream_input` with stdin closed and `env` added to the child's
/// environment (Repos' fetch of a repository: `gh api …/tarball/<ref>`
/// written to a file as it comes, never held in memory).
pub fn stream_env(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    match spawn(bin, args, None, env) {
        Ok(child) => pump(
            child,
            Some(Instant::now() + timeout),
            cancel,
            None,
            false,
            sink,
        ),
        Err(f) => (None, Err(f)),
    }
}

/// `stream_input` with no cancel and a child environment of only `keep`
/// (of this process's variables): curl to Artifactory.
pub fn stream_input_only_env(
    bin: &Path,
    args: &[&str],
    keep: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    match spawn_env(bin, args, input, &[], Some(keep)) {
        Ok(child) => pump(
            child,
            Some(Instant::now() + timeout),
            None,
            None,
            false,
            sink,
        ),
        Err(f) => (None, Err(f)),
    }
}

/// `stream_input` for a run that is stopped, not killed (an Issei
/// launch, 3.12.0): stdin closed, `env` added to the child's
/// environment, `on_pid` told its pid, and no deadline. When `stop`
/// turns true the child gets one SIGTERM and is waited for, however long
/// it takes; it is never sent SIGKILL. A child that ends after the
/// SIGTERM reports its own exit (0 when it tore down cleanly).
pub fn stream_term(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    stop: &AtomicBool,
    on_pid: &mut dyn FnMut(u32),
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    match spawn(bin, args, None, env) {
        Ok(child) => {
            on_pid(child.id());
            pump(child, None, Some(stop), Some(terminate), false, sink)
        }
        Err(f) => (None, Err(f)),
    }
}

/// `stream_term` in `cwd`, the child the leader of a process group of
/// its own (3.52.0: a make target run in the panel). When `stop` turns
/// true that whole group gets one SIGTERM (make and every recipe it
/// started: make alone does not pass it on), and the child is waited
/// for; never SIGKILL. Stdin is closed (`/dev/null`): a program that
/// asks for input reads end-of-file at once, it never waits; and the
/// group has no terminal, so one that opens `/dev/tty` is refused.
pub fn stream_group(
    bin: &Path,
    args: &[&str],
    env: &[(String, String)],
    cwd: &Path,
    stop: &AtomicBool,
    on_pid: &mut dyn FnMut(u32),
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    let mut cmd = Command::new(guarded(bin, args).as_ref());
    cmd.args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    match cmd.spawn() {
        Ok(child) => {
            on_pid(child.id());
            pump(child, None, Some(stop), Some(terminate_group), false, sink)
        }
        Err(e) => (None, Err(Failure::Spawn(e.to_string()))),
    }
}

/// What opens a URL or a file in the user's default app: macOS's `open`,
/// Linux's `xdg-open` (3.38.0).
#[cfg(not(target_os = "linux"))]
pub const OPENER: &str = "/usr/bin/open";
#[cfg(target_os = "linux")]
pub const OPENER: &str = "/usr/bin/xdg-open";

/// Send SIGTERM to `pid` (an Issei launch's `stream_term` child).
pub fn terminate(pid: u32) {
    #[cfg(unix)]
    // SAFETY: kill(2) with a pid we started and have not reaped yet.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    {
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
}

/// SIGTERM to the process group `pgid` leads (`stream_group`'s child).
pub fn terminate_group(pgid: u32) {
    #[cfg(unix)]
    // SAFETY: kill(2) with the negative of a group leader we started and
    // have not reaped yet: the signal goes to every process of the group.
    unsafe {
        libc::kill(-(pgid as libc::pid_t), libc::SIGTERM);
    }
    #[cfg(not(unix))]
    terminate(pgid);
}

/// SIGKILL to the process group `pgid` leads (`run_group`'s child past
/// its deadline: a read, nothing to clean up).
fn kill_group(pgid: u32) {
    #[cfg(unix)]
    // SAFETY: kill(2) with the negative of a group leader we started and
    // have not reaped yet: the signal goes to every process of the group.
    unsafe {
        libc::kill(-(pgid as libc::pid_t), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pgid;
}

/// Read both pipes into `sink` while `child` runs. Past `deadline` it is
/// killed; when `cancel` turns true it is killed too, or with `term`
/// (`terminate`, `terminate_group`) sent one SIGTERM and still waited
/// for. With `group` (the child leads a process group of its own) a
/// kill is sent to the whole group, so nothing it started outlives it.
fn pump(
    mut child: std::process::Child,
    deadline: Option<Instant>,
    cancel: Option<&AtomicBool>,
    term: Option<fn(u32)>,
    group: bool,
    sink: &mut dyn FnMut(Pipe, &[u8]),
) -> (Option<i32>, Result<(), Failure>) {
    let kill = |child: &mut std::process::Child| {
        if group {
            kill_group(child.id());
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let (tx, rx) = mpsc::channel::<(Pipe, Vec<u8>)>();
    let reader = |r: Option<Box<dyn Read + Send>>, pipe: Pipe| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let Some(mut r) = r else { return };
            let mut buf = [0u8; 8192];
            loop {
                match r.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send((pipe, buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    };
    reader(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        Pipe::Out,
    );
    reader(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        Pipe::Err,
    );
    drop(tx);
    let mut termed = false;
    let ended = loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            let Some(term) = term else {
                kill(&mut child);
                break Err(Failure::Cancelled);
            };
            if !termed {
                termed = true;
                term(child.id());
            }
        }
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if deadline.is_none_or(|d| Instant::now() < d) => {
                if let Ok((pipe, b)) = rx.recv_timeout(Duration::from_millis(5)) {
                    sink(pipe, &b);
                }
            }
            Ok(None) => {
                kill(&mut child);
                break Err(Failure::TimedOut);
            }
            Err(e) => break Err(Failure::Spawn(e.to_string())),
        }
    };
    // What is still in the pipes (both readers end at EOF).
    let until = Instant::now() + DRAIN;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok((pipe, b)) => sink(pipe, &b),
            Err(_) => break,
        }
    }
    match ended {
        Ok(st) if st.success() => (st.code(), Ok(())),
        Ok(st) => (st.code(), Err(Failure::Exit(String::new()))),
        Err(f) => (None, Err(f)),
    }
}

/// Whether `p` is an executable file.
pub fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn output_failure_and_timeout() {
        let sh = Path::new("/bin/sh");
        let t = Duration::from_secs(5);
        assert_eq!(run(sh, &["-c", "echo hi"], t), Ok("hi\n".into()));
        let e = run(sh, &["-c", "echo >&2; echo 'boom here' >&2; exit 3"], t).unwrap_err();
        assert_eq!(e.first_line(), "boom here");
        assert_eq!(e.to_string(), "boom here");
        assert_eq!(
            run(sh, &["-c", "sleep 5"], Duration::from_millis(100)),
            Err(Failure::TimedOut)
        );
        assert!(matches!(
            run(Path::new("/nonexistent/x"), &[], t),
            Err(Failure::Spawn(_))
        ));
    }

    #[test]
    fn cancel_kills_and_the_cap_truncates() {
        let sh = Path::new("/bin/sh");
        let t = Duration::from_secs(5);
        let stop = AtomicBool::new(true);
        let started = Instant::now();
        assert_eq!(
            run_with(sh, &["-c", "sleep 5"], t, Some(&stop), usize::MAX),
            (None, Err(Failure::Cancelled))
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        let (code, o) = run_with(sh, &["-c", "printf 0123456789"], t, None, 4);
        let o = o.unwrap();
        assert_eq!(
            (code, o.text.as_str(), o.truncated),
            (Some(0), "0123", true)
        );
        let o = run_with(sh, &["-c", "printf 0123"], t, None, 4).1.unwrap();
        assert_eq!((o.text.as_str(), o.truncated), ("0123", false));
        let (code, e) = run_with(sh, &["-c", "exit 2"], t, None, 4);
        assert_eq!(code, Some(2));
        assert!(matches!(e, Err(Failure::Exit(_))));
    }

    #[test]
    fn stream_hands_over_both_pipes_in_order_and_stops_on_cancel() {
        let sh = Path::new("/bin/sh");
        let t = Duration::from_secs(5);
        let mut got: Vec<(Pipe, String)> = Vec::new();
        let (code, r) = stream_input(
            sh,
            &[
                "-c",
                "echo one; sleep 0.1; echo two >&2; sleep 0.1; echo three; exit 4",
            ],
            None,
            t,
            None,
            &mut |p, b| got.push((p, String::from_utf8_lossy(b).into_owned())),
        );
        assert_eq!(code, Some(4));
        assert!(matches!(r, Err(Failure::Exit(_))));
        assert_eq!(
            got,
            [
                (Pipe::Out, "one\n".to_string()),
                (Pipe::Err, "two\n".to_string()),
                (Pipe::Out, "three\n".to_string())
            ]
        );
        let stop = AtomicBool::new(true);
        let started = Instant::now();
        let (code, r) = stream_input(sh, &["-c", "sleep 5"], None, t, Some(&stop), &mut |_, _| {});
        assert_eq!((code, r), (None, Err(Failure::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
        let (_, r) = stream_input(
            sh,
            &["-c", "sleep 5"],
            None,
            Duration::from_millis(100),
            None,
            &mut |_, _| {},
        );
        assert_eq!(r, Err(Failure::TimedOut));
        let (code, r) = stream_input(sh, &["-c", "printf x"], None, t, None, &mut |_, _| {});
        assert_eq!((code, r), (Some(0), Ok(())));
    }

    #[test]
    fn a_term_stream_sends_sigterm_once_and_waits_for_the_end() {
        let sh = Path::new("/bin/sh");
        let stop = AtomicBool::new(false);
        let mut pid = 0;
        let mut got = String::new();
        // It traps TERM, says so, takes a while and exits 0 on its own:
        // nothing kills it, and its environment has what was given.
        let script = "trap 'echo got-term; sleep 0.3; echo done; exit 0' TERM; \
                      echo \"up $PLUCK_T\"; while :; do sleep 0.05; done";
        let started = Instant::now();
        std::thread::scope(|s| {
            let stop = &stop;
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::Relaxed);
            });
            let (code, r) = stream_term(
                sh,
                &["-c", script],
                &[("PLUCK_T".to_string(), "fake-1".to_string())],
                stop,
                &mut |p| pid = p,
                &mut |_, b| got.push_str(&String::from_utf8_lossy(b)),
            );
            assert_eq!((code, r), (Some(0), Ok(())));
        });
        assert!(pid > 0);
        assert_eq!(got, "up fake-1\ngot-term\ndone\n");
        assert!(started.elapsed() >= Duration::from_millis(600));
    }

    /// 3.52.0, a make target in the panel: it runs in the dir given, with
    /// stdin closed (a `read` gets end-of-file at once, it never waits),
    /// and the one SIGTERM goes to its whole group: a child it started
    /// (a recipe) gets it too. Past 5 s the group is killed by its token
    /// and the test fails instead of leaving it.
    #[test]
    fn a_group_runs_in_its_dir_stdin_closed_and_its_sigterm_reaches_the_children() {
        let dir = std::env::temp_dir().join(format!("pluck-group-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let token = format!("pluck-group-test-{}", std::process::id());
        let script = format!(
            "pwd; if read x; then echo got-input; else echo eof; fi; \
             /bin/sh -c 'trap \"echo child-term; exit 0\" TERM; echo child-up; \
             while :; do sleep 0.05; done # {token}' & wait"
        );
        let stop = AtomicBool::new(false);
        let mut got = String::new();
        let mut pid = 0;
        std::thread::scope(|s| {
            let (stop, token) = (&stop, &token);
            let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
            let seen2 = seen.clone();
            s.spawn(move || {
                let t = Instant::now();
                while !seen2.lock().unwrap().contains("child-up")
                    && t.elapsed() < Duration::from_secs(3)
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                stop.store(true, Ordering::Relaxed);
                std::thread::sleep(Duration::from_secs(5));
                // Still there: the SIGTERM missed it. Never left running.
                let _ = Command::new("/usr/bin/pkill")
                    .args(["-KILL", "-f", token])
                    .status();
            });
            let (code, _) = stream_group(
                Path::new("/bin/sh"),
                &["-c", &script],
                &[],
                &dir,
                stop,
                &mut |p| pid = p,
                &mut |_, b| {
                    let t = String::from_utf8_lossy(b);
                    got.push_str(&t);
                    seen.lock().unwrap().push_str(&t);
                },
            );
            // The parent shell ends by the signal itself.
            assert_eq!(code, None);
        });
        assert!(pid > 0);
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(lines[0], dir.to_string_lossy());
        assert_eq!(lines[1], "eof", "stdin closed: {got:?}");
        assert!(lines.contains(&"child-up"), "{got:?}");
        assert!(
            lines.contains(&"child-term"),
            "the child got the group's SIGTERM: {got:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_env_adds_to_the_childs_environment() {
        let sh = Path::new("/bin/sh");
        let env = [("PLUCK_T".to_string(), "fake-2".to_string())];
        let (code, o) = run_env(sh, &["-c", "echo $PLUCK_T"], &env, Duration::from_secs(5));
        assert_eq!((code, o.unwrap().text.as_str()), (Some(0), "fake-2\n"));
    }

    #[test]
    fn input_reaches_the_childs_stdin_and_is_closed_after() {
        let sh = Path::new("/bin/sh");
        let t = Duration::from_secs(5);
        // `cat` ends only when stdin is closed.
        let (code, o) = run_input(sh, &["-c", "cat"], Some(b"fake value\n"), t, None, 1024);
        assert_eq!((code, o.unwrap().text.as_str()), (Some(0), "fake value\n"));
        let mut got = Vec::new();
        let (code, _) = stream_input(
            sh,
            &["-c", "tr a-z A-Z"],
            Some(b"curl x"),
            t,
            None,
            &mut |_, b| got.extend_from_slice(b),
        );
        assert_eq!((code, got.as_slice()), (Some(0), b"CURL X".as_slice()));
        // A child that never reads: no hang, no error of ours.
        let big = vec![b'x'; 1 << 20];
        let (code, _) = run_input(sh, &["-c", "exit 0"], Some(&big), t, None, 16);
        assert_eq!(code, Some(0));
    }
}
