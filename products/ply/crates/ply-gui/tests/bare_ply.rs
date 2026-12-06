// A bare `ply` from a script or an agent's shell (stdin not a terminal,
// stdout a pipe) prints the help and exits 2 instead of opening a window
// on the user's last session. Scratch HOME / runtime / state dirs, and
// PLY_NO_FOCUS, so a regression shows up as a timeout here rather than as
// a window in front of the user.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Run `cmd` (a bare ply, one way or another) and insist it refused.
fn refuses(mut cmd: Command, tag: &str) {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mut child = cmd
        .env("HOME", &tmp)
        .env("XDG_RUNTIME_DIR", &tmp)
        .env("PLY_STATE_DIR", &tmp)
        .env("PLY_NO_FOCUS", "1")
        .env_remove("PLY_SESSION")
        .env_remove("PLY_FOREGROUND")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ply");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut out = String::new();
    let mut err = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);

    let status = status.expect("ply kept running: it opened a window");
    assert_eq!(status.code(), Some(2), "stderr: {err}");
    assert!(out.contains("ply attach"), "no help on stdout: {out}");
    assert!(err.contains("no window opened"), "{err}");
}

#[test]
fn a_bare_ply_from_a_script_prints_help_and_opens_nothing() {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ply"));
    cmd.env_remove("TATAMI_LAUNCH_PID");
    refuses(cmd, "bp");
}

// Tatami marks what its keys start with that program's pid. A shell in a
// terminal Tatami started inherits the mark; a ply that shell (or an
// agent in it) runs is two processes down and still a script's. Here
// the test is the "terminal", the shell its child, ply the grandchild.
#[test]
fn a_launch_mark_inherited_from_further_up_is_no_pass() {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg("\"$0\"; exit $?")
        .arg(env!("CARGO_BIN_EXE_ply"))
        .env("TATAMI_LAUNCH_PID", std::process::id().to_string());
    refuses(cmd, "bm");
}
