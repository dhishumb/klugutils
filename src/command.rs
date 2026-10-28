//! Run an external command with a deadline (3.6.0): the Containers source
//! and `terminal.rs` shell out to `podman`, `docker` and `ply`, any of
//! which can hang (a wedged VM, a daemon that never answers). Both pipes
//! are drained on threads so a large listing cannot fill a pipe and stall
//! the child while we wait for it.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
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
            Failure::Exit(_) => match self.first_line() {
                "" => write!(f, "failed"),
                l => write!(f, "{l}"),
            },
        }
    }
}

/// Run `bin args…` with stdin closed; its stdout, or why it failed.
pub fn run(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, Failure> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Failure::Spawn(e.to_string()))?;
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = pipe(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let err = pipe(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::TimedOut);
            }
            Err(e) => return Err(Failure::Spawn(e.to_string())),
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if status.success() {
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    } else {
        Err(Failure::Exit(String::from_utf8_lossy(&stderr).into_owned()))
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
}
