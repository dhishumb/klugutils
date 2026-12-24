//! The user's login shell's environment, for programs the window starts
//! when earwig itself was not started from a terminal.
//!
//! Typed in a terminal, `uv run server.py` sees what `.zprofile` and
//! `.zshrc` export: a `PATH` with `uv` and `node` on it, a CA bundle, a
//! proxy. earwig started from the Dock, Finder or a launcher has none of
//! that. So when earwig's own environment has no `TERM` (no terminal
//! started it), a start from the window reads the login + interactive
//! shell's environment once (`$SHELL -l -i -c '… env -0'`) and lays it
//! over earwig's own ([`layer`]); started from a terminal, earwig's own
//! environment is already that terminal's and is used as it is.
//!
//! The read never hangs the window or breaks a start: the shell runs in
//! its own session (no terminal), stdin `/dev/null`, stderr dropped,
//! output before a marker ignored (rc files that print), at most
//! [`TIMEOUT`]; then its whole process group is killed. A shell that
//! fails, hangs or prints nothing usable leaves the start with earwig's
//! own environment and one line saying so ([`Base::note`]).
//!
//! The values are the user's secrets: kept in memory only, never
//! written, logged or put in a message, and let go after a day no start
//! used them ([`LoginEnv::sweep`]; read again on the next start).
//! `EARWIG_LOGIN_SHELL` names the shell (over `$SHELL`); set empty, it
//! turns the read off. The shell gets `EARWIG_SHELL_ENV=1`, so a startup
//! file can skip what only a terminal wants.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long the shell may take before the start goes on without it.
pub const TIMEOUT: Duration = Duration::from_secs(3);
/// A read nobody used for this long is let go.
pub const UNUSED: Duration = Duration::from_secs(24 * 3600);
/// Over `$SHELL`; empty = do not read a shell's environment.
pub const SHELL_VAR: &str = "EARWIG_LOGIN_SHELL";
/// Set (to `1`) in the shell earwig reads.
pub const MARK_VAR: &str = "EARWIG_SHELL_ENV";

const BEGIN: &str = "__EARWIG_SHELL_ENV_BEGIN__";
const END: &str = "__EARWIG_SHELL_ENV_END__";
/// More than any real environment; a shell printing without end is cut.
const MAX_OUTPUT: usize = 4 << 20;
/// Keys a shell sets for itself, never the user's: not passed on.
const VOLATILE: [&str; 5] = ["_", "SHLVL", "PWD", "OLDPWD", MARK_VAR];

/// The shell to read: `over` (`EARWIG_LOGIN_SHELL`) when set (empty:
/// none), else `shell` (`$SHELL`).
pub fn shell_from(over: Option<OsString>, shell: Option<OsString>) -> Option<PathBuf> {
    if let Some(v) = over {
        return (!v.is_empty()).then(|| PathBuf::from(v));
    }
    shell.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// [`shell_from`] this process's environment.
pub fn shell() -> Option<PathBuf> {
    shell_from(std::env::var_os(SHELL_VAR), std::env::var_os("SHELL"))
}

/// Was earwig started from a terminal (its environment has `TERM`)?
pub fn from_terminal() -> bool {
    std::env::var_os("TERM").is_some_and(|t| !t.is_empty())
}

/// The script given to `-c`: a marker, the environment NUL-separated, a
/// marker. Plain enough for zsh, bash, sh, ksh and fish.
fn script() -> String {
    format!("printf '\\n{BEGIN}\\n'; command env -0; printf '{END}\\n'")
}

/// The pairs between the markers of `out`; whatever a startup file
/// printed before is skipped. `None` when the markers are not both there.
pub fn parse(out: &[u8]) -> Option<Vec<(String, String)>> {
    let begin = format!("\n{BEGIN}\n");
    let start = find(out, begin.as_bytes())? + begin.len();
    let rest = &out[start..];
    let end = find(rest, format!("\0{END}").as_bytes())?;
    let mut pairs = Vec::new();
    for entry in rest[..end].split(|b| *b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let Some((k, v)) = entry.split_once('=') else {
            continue;
        };
        if k.is_empty() || VOLATILE.contains(&k) {
            continue;
        }
        pairs.push((k.to_string(), v.to_string()));
    }
    (!pairs.is_empty()).then_some(pairs)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn display(shell: &Path) -> String {
    shell
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| shell.display().to_string())
}

/// Run `shell -l -i -c <script>` and read its environment, within
/// `timeout`. The error is a short reason with no value in it. Nothing
/// the shell started is left behind: its process group is killed.
pub fn capture(shell: &Path, timeout: Duration) -> Result<Vec<(String, String)>, String> {
    use std::os::unix::process::CommandExt;
    let name = display(shell);
    let mut cmd = Command::new(shell);
    cmd.args(["-l", "-i", "-c", &script()])
        .env(MARK_VAR, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        cmd.current_dir(home);
    }
    // SAFETY: setsid is async-signal-safe and touches no shared state. Its
    // own session: no controlling terminal to touch, and one group to kill.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{name} did not start: {e}"))?;
    let pid = child.id() as libc::pid_t;
    let Some(mut out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{name} gave no output"));
    };
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let reader = std::thread::Builder::new()
        .name("earwig-login-env".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match out.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) if buf.len() < MAX_OUTPUT => buf.extend_from_slice(&chunk[..n]),
                    Ok(_) => {}
                }
            }
            let _ = tx.send(buf);
        });
    if reader.is_err() {
        // SAFETY: killpg on the group this function made.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
        let _ = child.wait();
        return Err(format!("no thread to read {name}"));
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() >= deadline => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    // Whatever the startup files left in the group goes too, so nothing
    // holds the pipe and nothing outlives the read.
    // SAFETY: killpg on the group this function made (the shell leads it).
    unsafe { libc::killpg(pid, libc::SIGKILL) };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "{name} -l -i took over {} s",
            timeout.as_secs_f32().round()
        ));
    };
    let buf = rx
        .recv_timeout(Duration::from_millis(500))
        .map_err(|_| format!("{name} -l -i left its output open"))?;
    match parse(&buf) {
        Some(p) => Ok(p),
        None if !status.success() => Err(format!(
            "{name} -l -i exited with {} before printing its environment",
            status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "a signal".into())
        )),
        None => Err(format!(
            "{name} -l -i printed no environment earwig could read"
        )),
    }
}

/// `own` with `shell`'s pairs over it: the shell's value wins where both
/// have a name; what only earwig's own has stays.
pub fn layer(own: Vec<(String, String)>, shell: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = own
        .into_iter()
        .filter(|(k, _)| !shell.iter().any(|(n, _)| n == k))
        .collect();
    out.extend(shell);
    out
}

/// The environment a start builds on, and where it came from.
#[derive(Clone)]
pub struct Base {
    pub env: Vec<(String, String)>,
    /// Where it came from, in a few words; no value.
    pub note: String,
    /// The login shell was wanted but could not be read.
    pub failed: bool,
}

impl std::fmt::Debug for Base {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Base")
            .field("env", &format_args!("[{} variables]", self.env.len()))
            .field("note", &self.note)
            .field("failed", &self.failed)
            .finish()
    }
}

enum State {
    Idle,
    Reading,
    Read {
        result: Result<Vec<(String, String)>, String>,
        used: Instant,
    },
}

/// The login shell's environment for the window's starts: read once in
/// the background ([`LoginEnv::prefetch`]), kept for the process, let go
/// after a day unused ([`LoginEnv::sweep`]).
pub struct LoginEnv {
    /// `None`: earwig's own environment is the base (a terminal started
    /// it, or the read is off).
    shell: Option<PathBuf>,
    timeout: Duration,
    state: Arc<(Mutex<State>, Condvar)>,
}

impl LoginEnv {
    /// No shell read: earwig's own environment.
    pub fn off() -> LoginEnv {
        LoginEnv::with(None, TIMEOUT)
    }

    /// As this process needs: the login shell when no terminal started
    /// earwig, else none.
    pub fn for_this_process() -> LoginEnv {
        if from_terminal() {
            LoginEnv::off()
        } else {
            LoginEnv::with(shell(), TIMEOUT)
        }
    }

    /// Read `shell` (none: off), giving it `timeout`.
    pub fn with(shell: Option<PathBuf>, timeout: Duration) -> LoginEnv {
        LoginEnv {
            shell,
            timeout,
            state: Arc::new((Mutex::new(State::Idle), Condvar::new())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start reading in the background, when a shell is to be read and
    /// it has not been (cheap to call every frame).
    pub fn prefetch(&self) {
        let Some(shell) = self.shell.clone() else {
            return;
        };
        let mut st = self.lock();
        if !matches!(*st, State::Idle) {
            return;
        }
        *st = State::Reading;
        drop(st);
        let state = Arc::clone(&self.state);
        let timeout = self.timeout;
        let spawned = std::thread::Builder::new()
            .name("earwig-login-shell".into())
            .spawn(move || {
                let result = capture(&shell, timeout);
                let (m, cv) = &*state;
                *m.lock().unwrap_or_else(|e| e.into_inner()) = State::Read {
                    result,
                    used: Instant::now(),
                };
                cv.notify_all();
            });
        if spawned.is_err() {
            *self.lock() = State::Read {
                result: Err("no thread to read the login shell".into()),
                used: Instant::now(),
            };
        }
    }

    /// The environment to start a program with: the login shell's over
    /// earwig's own when a shell is read (waiting for the read, at most
    /// its timeout and a second), else earwig's own.
    pub fn base(&self) -> Base {
        let own: Vec<(String, String)> = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        let Some(shell) = &self.shell else {
            return Base {
                env: own,
                note: if from_terminal() {
                    "environment: the terminal's earwig was started from".into()
                } else {
                    "environment: earwig's own".into()
                },
                failed: false,
            };
        };
        self.prefetch();
        let name = display(shell);
        let (m, cv) = &*self.state;
        let guard = m.lock().unwrap_or_else(|e| e.into_inner());
        let (mut guard, _) = cv
            .wait_timeout_while(guard, self.timeout + Duration::from_secs(1), |s| {
                matches!(s, State::Reading)
            })
            .unwrap_or_else(|e| e.into_inner());
        match &mut *guard {
            State::Read { result, used } => {
                *used = Instant::now();
                match result {
                    Ok(env) => Base {
                        env: layer(own, env.clone()),
                        note: format!("environment: your login shell's ({name} -l -i)"),
                        failed: false,
                    },
                    Err(why) => Base {
                        env: own,
                        note: format!("environment: earwig's own, because {why}"),
                        failed: true,
                    },
                }
            }
            _ => Base {
                env: own,
                note: format!(
                    "environment: earwig's own, because {name} -l -i is still being read"
                ),
                failed: true,
            },
        }
    }

    /// Let go of a read nobody used for [`UNUSED`] (by `now`). True when
    /// one was let go.
    pub fn sweep(&self, now: Instant) -> bool {
        let mut st = self.lock();
        let stale = matches!(&*st, State::Read { used, .. } if now.saturating_duration_since(*used) >= UNUSED);
        if stale {
            *st = State::Idle;
        }
        stale
    }

    /// The read is held (for tests).
    pub fn holds_a_read(&self) -> bool {
        matches!(*self.lock(), State::Read { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("earwig-login-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn script_file(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("shell");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[test]
    fn the_shell_is_chosen_and_can_be_turned_off() {
        let s = |o: Option<&str>, sh: Option<&str>| {
            shell_from(o.map(OsString::from), sh.map(OsString::from))
        };
        assert_eq!(s(None, Some("/bin/zsh")), Some("/bin/zsh".into()));
        assert_eq!(s(Some("/x/sh"), Some("/bin/zsh")), Some("/x/sh".into()));
        assert_eq!(s(Some(""), Some("/bin/zsh")), None);
        assert_eq!(s(None, Some("")), None);
        assert_eq!(s(None, None), None);
    }

    #[test]
    fn output_around_the_markers_is_ignored() {
        let mut out = b"welcome!\n".to_vec();
        out.extend(format!("\n{BEGIN}\n").as_bytes());
        out.extend(b"PATH=/opt/bin:/usr/bin\0SHLVL=2\0A=b=c\0");
        out.extend(format!("{END}\n").as_bytes());
        assert_eq!(
            parse(&out),
            Some(vec![
                ("PATH".into(), "/opt/bin:/usr/bin".into()),
                ("A".into(), "b=c".into())
            ])
        );
        assert_eq!(parse(b"nothing"), None);
        let own = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("ONLY_MINE".to_string(), "1".to_string()),
        ];
        let l = layer(own, vec![("PATH".into(), "/opt/bin:/usr/bin".into())]);
        assert_eq!(
            l,
            [
                ("ONLY_MINE".to_string(), "1".to_string()),
                ("PATH".to_string(), "/opt/bin:/usr/bin".to_string())
            ]
        );
    }

    #[test]
    fn a_shell_is_read_layered_and_let_go_after_a_day() {
        let d = tmp("read");
        let sh = script_file(
            &d,
            "echo noise; printf '\\n__EARWIG_SHELL_ENV_BEGIN__\\n'; \
             printf 'EARWIG_TEST_FROM_SHELL=yes\\0PATH=/from/shell\\0'; \
             printf '__EARWIG_SHELL_ENV_END__\\n'",
        );
        let le = LoginEnv::with(Some(sh), Duration::from_secs(3));
        let b = le.base();
        assert!(!b.failed, "{}", b.note);
        assert_eq!(b.note, "environment: your login shell's (shell -l -i)");
        let get = |k: &str| b.env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("EARWIG_TEST_FROM_SHELL"), Some("yes"));
        assert_eq!(get("PATH"), Some("/from/shell"));
        assert!(!format!("{b:?}").contains("/from/shell"));
        // Used now: kept; a day unused: let go, and read again on demand.
        assert!(!le.sweep(Instant::now()));
        assert!(le.holds_a_read());
        assert!(le.sweep(Instant::now() + UNUSED));
        assert!(!le.holds_a_read());
        assert!(!le.base().failed);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A shell that hangs (an rc file waiting on something) gives up
    /// after the timeout, says so without a value, and leaves nothing
    /// running: neither the shell nor what it started.
    #[test]
    fn a_hanging_shell_times_out_and_leaves_no_child() {
        let d = tmp("hang");
        let pids = d.join("pids");
        let sh = script_file(
            &d,
            &format!("sleep 60 &\necho \"$$ $!\" > '{}'\nwait\n", pids.display()),
        );
        let le = LoginEnv::with(Some(sh), Duration::from_millis(800));
        let started = Instant::now();
        let b = le.base();
        let took = started.elapsed();
        assert!(b.failed);
        assert_eq!(
            b.note,
            "environment: earwig's own, because shell -l -i took over 1 s"
        );
        assert!(took < Duration::from_secs(3), "took {took:?}");
        // earwig's own environment.
        assert!(b.env.iter().any(|(k, _)| k == "PATH"));
        let text = std::fs::read_to_string(&pids).unwrap();
        let ids: Vec<i32> = text
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect();
        assert_eq!(ids.len(), 2, "{text}");
        let until = Instant::now() + Duration::from_secs(3);
        while ids.iter().any(|p| alive(*p)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        for p in &ids {
            assert!(!alive(*p), "pid {p} is left running");
        }
        // Cached: the next start does not wait again.
        let again = Instant::now();
        assert!(le.base().failed);
        assert!(again.elapsed() < Duration::from_millis(500));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn off_is_earwigs_own_environment() {
        let b = LoginEnv::off().base();
        assert!(!b.failed);
        assert!(b.env.iter().any(|(k, _)| k == "PATH"));
        assert!(b.note.starts_with("environment: "));
    }
}
