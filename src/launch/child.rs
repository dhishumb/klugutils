//! Spawning an app in its own process group, streaming its output, and
//! stopping it (and everything it spawned).

use std::{path::Path, process::Stdio};

use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

/// Start `argv` in `cwd` with `env` overlaid on ours, in a new session
/// (so a `killpg` later reaches children of children too). stdin is
/// `/dev/null`; stdout and stderr are pipes.
pub fn spawn(argv: &[String], cwd: &Path, env: &[(String, String)]) -> std::io::Result<Child> {
    let (prog, args) = argv
        .split_first()
        .ok_or_else(|| std::io::Error::other("empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    for (k, v) in env {
        cmd.env(k, v);
    }
    // SAFETY: setsid is async-signal-safe and touches no shared state.
    unsafe {
        cmd.pre_exec(|| {
            nix::unistd::setsid().map_err(std::io::Error::other)?;
            Ok(())
        });
    }
    cmd.spawn()
}

/// Signal the whole process group of `pid` (its pgid == pid after
/// `setsid`). A group that is already gone is not an error.
pub fn signal_group(pid: u32, sig: Signal) -> bool {
    match killpg(Pid::from_raw(pid as i32), sig) {
        Ok(()) => true,
        Err(nix::errno::Errno::ESRCH) => false,
        Err(e) => {
            tracing::warn!("killpg({pid}, {sig:?}): {e}");
            false
        }
    }
}

/// Whether any process in the group still exists.
pub fn group_alive(pid: u32) -> bool {
    match killpg(Pid::from_raw(pid as i32), None) {
        Ok(()) => true,
        Err(nix::errno::Errno::EPERM) => true,
        Err(_) => false,
    }
}

/// Read lines from `reader` until EOF, handing each to `on_line`.
pub async fn read_lines<R>(reader: R, mut on_line: impl FnMut(String))
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut lines = BufReader::new(reader).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(l)) => on_line(l),
            Ok(None) => break,
            Err(e) => {
                // Non-UTF-8 output: skip the line rather than stop reading.
                if e.kind() == std::io::ErrorKind::InvalidData {
                    continue;
                }
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn spawn_streams_output_and_killpg_reaches_grandchildren() {
        let argv: Vec<String> = ["sh", "-c", "echo out; echo err 1>&2; sleep 30 & wait"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut child = spawn(&argv, Path::new("/"), &[("X".into(), "1".into())]).unwrap();
        let pid = child.id().unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        // One line each: the pipes stay open while `sleep` runs, so EOF
        // only comes once the group is gone.
        let mut out = BufReader::new(out).lines();
        let mut err = BufReader::new(err).lines();
        assert_eq!(out.next_line().await.unwrap().as_deref(), Some("out"));
        assert_eq!(err.next_line().await.unwrap().as_deref(), Some("err"));
        assert!(group_alive(pid));
        assert!(signal_group(pid, Signal::SIGTERM));
        let status = child.wait().await.unwrap();
        assert!(!status.success());
        // The sleep grandchild died with the group, so the pipes close.
        assert_eq!(out.next_line().await.unwrap(), None);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!group_alive(pid));
    }
}
