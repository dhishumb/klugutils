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

/// The longest line kept from an app, in bytes: the rest of a longer
/// line is not kept, and the line ends with [`truncated`]'s marker.
pub const LINE_CAP: usize = 64 * 1024;

/// What starts the marker at the end of a cut line.
pub const TRUNCATED: &str = "… [truncated: ";

/// The marker at the end of a line that had `more` bytes past
/// [`LINE_CAP`].
pub fn truncated(more: usize) -> String {
    format!("{TRUNCATED}{more} more bytes]")
}

/// Read lines from `reader` until EOF, handing each to `on_line`. A
/// line longer than [`LINE_CAP`] is cut there (at a character) and
/// marked; the rest of it is read and counted, never held. A line that
/// is not UTF-8 is skipped; `\r\n` ends a line like `\n`.
pub async fn read_lines<R>(reader: R, on_line: impl FnMut(String))
where
    R: tokio::io::AsyncRead + Unpin,
{
    read_lines_capped(reader, LINE_CAP, on_line).await
}

/// [`read_lines`] with the cap given.
pub async fn read_lines_capped<R>(reader: R, cap: usize, mut on_line: impl FnMut(String))
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut r = BufReader::new(reader);
    let mut line: Vec<u8> = Vec::new();
    let mut more = 0usize;
    let mut open = false;
    loop {
        let (used, end) = match r.fill_buf().await {
            Ok([]) => break,
            Ok(buf) => {
                open = true;
                let (part, used, end) = match buf.iter().position(|&b| b == b'\n') {
                    Some(i) => (&buf[..i], i + 1, true),
                    None => (buf, buf.len(), false),
                };
                let room = cap.saturating_sub(line.len()).min(part.len());
                line.extend_from_slice(&part[..room]);
                more += part.len() - room;
                (used, end)
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        r.consume(used);
        if end {
            if let Some(l) = finish_line(&mut line, &mut more) {
                on_line(l);
            }
            open = false;
        }
    }
    if open && let Some(l) = finish_line(&mut line, &mut more) {
        on_line(l);
    }
}

/// The line read so far as text (its `\r` taken off, the marker added
/// when it was cut); `None` for a line that is not UTF-8. Resets both.
fn finish_line(line: &mut Vec<u8>, more: &mut usize) -> Option<String> {
    let mut bytes = std::mem::take(line);
    let cut = std::mem::take(more);
    if cut == 0 && bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    match String::from_utf8(bytes) {
        Ok(t) if cut > 0 => Some(format!("{t}{}", truncated(cut))),
        Ok(t) => Some(t),
        // Cut inside a character: keep what is whole.
        Err(e) if cut > 0 && e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            let dropped = b.len() - valid;
            b.truncate(valid);
            let t = String::from_utf8(b).ok()?;
            Some(format!("{t}{}", truncated(cut + dropped)))
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn lines_of(input: &[u8], cap: usize) -> Vec<String> {
        let mut got = Vec::new();
        read_lines_capped(input, cap, |l| got.push(l)).await;
        got
    }

    #[tokio::test]
    async fn a_long_line_is_cut_at_the_cap_with_a_marker_and_the_next_line_is_whole() {
        let mut input = vec![b'x'; 1 << 20];
        input.extend_from_slice(b"\nnext\r\nlast");
        let got = lines_of(&input, LINE_CAP).await;
        let lens: Vec<usize> = got.iter().map(|l| l.len()).collect();
        assert_eq!(got.len(), 3, "{lens:?}");
        assert_eq!(
            got[0],
            format!(
                "{}{}",
                "x".repeat(LINE_CAP),
                truncated((1 << 20) - LINE_CAP)
            )
        );
        assert_eq!(got[1], "next");
        assert_eq!(got[2], "last");
    }

    #[tokio::test]
    async fn a_cut_inside_a_character_keeps_what_is_whole_and_bad_utf8_is_skipped() {
        // "é" is two bytes; a cap of 4 falls inside the second one.
        let got = lines_of("aééé\nok\n".as_bytes(), 4).await;
        assert_eq!(got[0], format!("aé{}", truncated(4)));
        assert_eq!(got[1], "ok");
        let got = lines_of(b"\xff\xfe\nok\n", 64).await;
        assert_eq!(got, vec!["ok".to_string()]);
    }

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
