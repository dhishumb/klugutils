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

/// Start `argv` in `cwd` with `env` overlaid on ours (`unset` taken
/// out of ours first), in a new session (so a `killpg` later reaches
/// children of children too). stdin is `/dev/null`; stdout and stderr
/// are pipes.
pub fn spawn(
    argv: &[String],
    cwd: &Path,
    env: &[(String, String)],
    unset: &[String],
) -> std::io::Result<Child> {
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
    for k in unset {
        cmd.env_remove(k);
    }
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

/// Whether `pid` still leads a process group of its own (as every app
/// issei spawns does, after `setsid`) and runs `program` (`argv[0]`
/// as spawned; compared by file name against `ps`'s command). A restore
/// after a crash asks this before signalling a pid the system may have
/// given to something else since.
pub fn looks_like(pid: u32, program: &str) -> bool {
    let p = Pid::from_raw(pid as i32);
    if nix::unistd::getpgid(Some(p)) != Ok(p) {
        return false;
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "command=", "-p"])
        .arg(pid.to_string())
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let Ok(out) = out else { return false };
    let command = String::from_utf8_lossy(&out.stdout);
    let base = |s: &str| {
        std::path::Path::new(s)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // `argv[0]` as spawned may be a script: the kernel runs its
    // interpreter, so `ps` shows `node /opt/homebrew/bin/npm run start`
    // for an app spawned as `npm run start`, or `/bin/sh ./run.sh`.
    // So the program may be any of the first tokens, by file name,
    // with a script extension ignored (`yarn.js` is `yarn`).
    let stem = |s: &str| -> String {
        let b = base(s);
        match b.rsplit_once('.') {
            Some((head, ext))
                if !head.is_empty() && matches!(ext, "js" | "cjs" | "mjs" | "sh" | "py" | "rb") =>
            {
                head.to_string()
            }
            _ => b,
        }
    };
    let want = stem(program);
    !want.is_empty()
        && command
            .split_whitespace()
            .take(4)
            .any(|tok| stem(tok) == want)
}

/// When `pid` started, as `ps` prints it (`lstart`, to the second);
/// `None` when there is no such process. Recorded with a run and
/// compared later: the same pid with another stamp is another process.
pub fn start_stamp(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p"])
        .arg(pid.to_string())
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// Whether the kernel knows `pid` (`kill(pid, 0)`; EPERM counts).
pub fn process_exists(pid: u32) -> bool {
    match nix::sys::signal::kill(Pid::from_raw(pid as i32), None) {
        Ok(()) => true,
        Err(nix::errno::Errno::EPERM) => true,
        Err(_) => false,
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

    #[test]
    fn start_stamp_names_a_live_process_only() {
        let me = start_stamp(std::process::id()).expect("we are running");
        assert!(!me.is_empty());
        assert_eq!(
            start_stamp(std::process::id()).as_deref(),
            Some(me.as_str())
        );
        assert_eq!(start_stamp(u32::MAX - 1), None);
    }

    #[tokio::test]
    async fn looks_like_sees_through_a_script_s_interpreter() {
        let d = tempfile::tempdir().unwrap();
        let script = d.path().join("myapp");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Spawned as `./myapp`; ps shows `/bin/sh ./myapp` (then `sleep
        // 30` once the exec happened: the leader keeps its pid).
        let argv: Vec<String> = vec!["./myapp".into()];
        let mut child = spawn(&argv, d.path(), &[], &[]).unwrap();
        let pid = child.id().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let ps = std::process::Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let shown = String::from_utf8_lossy(&ps.stdout).trim().to_string();
        // After `exec sleep 30` the command is sleep's; before, the
        // shell's. Either way the journaled program must be found when
        // it is there, and `node` must not.
        if shown.contains("myapp") {
            assert!(looks_like(pid, "./myapp"), "{shown}");
            assert!(looks_like(pid, "myapp.sh"), "extension ignored: {shown}");
        }
        assert!(
            looks_like(pid, "sleep") || shown.contains("myapp"),
            "{shown}"
        );
        assert!(!looks_like(pid, "node"), "{shown}");
        signal_group(pid, Signal::SIGKILL);
        let _ = child.wait().await;
    }

    #[tokio::test]
    async fn looks_like_checks_the_group_and_the_program() {
        let argv: Vec<String> = ["sleep", "30"].iter().map(|s| s.to_string()).collect();
        let mut child = spawn(&argv, &std::env::temp_dir(), &[], &[]).unwrap();
        let pid = child.id().unwrap();
        assert!(looks_like(pid, "sleep"), "the group leader running sleep");
        assert!(looks_like(pid, "/usr/bin/sleep"), "compared by file name");
        assert!(!looks_like(pid, "node"), "another program: no");
        // A pid that is gone: no.
        assert!(!looks_like(u32::MAX - 1, "sleep"));
        signal_group(pid, Signal::SIGKILL);
        let _ = child.wait().await;
        assert!(!looks_like(pid, "sleep"));
    }

    #[tokio::test]
    async fn spawn_overlays_env_and_takes_unset_out_of_ours() {
        // HOME is in every test's environment; the child is told to
        // run without it, and with X.
        let argv: Vec<String> = ["sh", "-c", "echo HOME=${HOME-unset} X=${X-unset}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut child = spawn(
            &argv,
            Path::new("/"),
            &[("X".into(), "1".into())],
            &["HOME".into()],
        )
        .unwrap();
        let out = child.stdout.take().unwrap();
        let mut out = BufReader::new(out).lines();
        assert_eq!(
            out.next_line().await.unwrap().as_deref(),
            Some("HOME=unset X=1")
        );
        let _ = child.wait().await;
    }

    #[tokio::test]
    async fn spawn_streams_output_and_the_group_dies_like_in_teardown() {
        let argv: Vec<String> = ["sh", "-c", "echo out; echo err 1>&2; sleep 30 & wait"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut child = spawn(&argv, Path::new("/"), &[("X".into(), "1".into())], &[]).unwrap();
        let pid = child.id().unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let mut out = BufReader::new(out).lines();
        let mut err = BufReader::new(err).lines();
        assert_eq!(out.next_line().await.unwrap().as_deref(), Some("out"));
        assert_eq!(err.next_line().await.unwrap().as_deref(), Some("err"));
        assert!(group_alive(pid));
        // The supervisor's sequence: TERM the group, give it a moment,
        // KILL whatever is left. The shell dies on TERM; a background
        // `sleep` may or may not (bash sets it up to survive some
        // signals), which is exactly why teardown escalates.
        assert!(signal_group(pid, Signal::SIGTERM));
        let status = child.wait().await.unwrap();
        assert!(!status.success());
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        if group_alive(pid) {
            signal_group(pid, Signal::SIGKILL);
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while group_alive(pid) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            !group_alive(pid),
            "the grandchild is gone within the grace window"
        );
        // With every holder of the pipe gone, the reader sees EOF.
        assert_eq!(out.next_line().await.unwrap(), None);
    }
}
