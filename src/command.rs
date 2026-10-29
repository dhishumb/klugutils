//! Run an external command with a deadline (3.6.0): the Containers source
//! and `terminal.rs` shell out to `podman`, `docker` and `ply`, any of
//! which can hang (a wedged VM, a daemon that never answers). Both pipes
//! are drained on threads so a large listing cannot fill a pipe and stall
//! the child while we wait for it.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
    let mut child = match Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return (None, Err(Failure::Spawn(e.to_string()))),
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
        Ok(Output {
            text: String::from_utf8_lossy(&stdout).into_owned(),
            truncated,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    } else {
        Err(Failure::Exit(String::from_utf8_lossy(&stderr).into_owned()))
    };
    (status.code(), result)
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
}
