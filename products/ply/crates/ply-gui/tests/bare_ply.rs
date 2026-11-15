// A bare `ply` from a script or an agent's shell (stdin not a terminal,
// stdout a pipe) prints the help and exits 2 instead of opening a window
// on the user's last session. Scratch HOME / runtime / state dirs, and
// PLY_NO_FOCUS, so a regression shows up as a timeout here rather than as
// a window in front of the user.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn a_bare_ply_from_a_script_prints_help_and_opens_nothing() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}bp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ply"))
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
