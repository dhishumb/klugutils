//! A real `pluck daemon` with no display (Linux): the bug seen on a real
//! desktop, where systemd started the daemon at login before X, it
//! panicked in the clipboard watcher and exited 0, and
//! `Restart=on-failure` never brought it back.
//!
//! Everything in a scratch `PLUCK_HOME` (data, lock, socket, log);
//! `PLUCK_ISOLATED=1` and the test key, so no clipboard, no hotkeys, no
//! Secret Service; `KLUG_SCRATCH=1` and no `PLUCK_UNIT`, so it is not the
//! unit's copy and runs no `systemctl`. Linux only: on macOS the same
//! command would open a hidden window. (The decision itself is tested on
//! every platform in `display.rs`.)

#![cfg(target_os = "linux")]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_pluck");
const TEST_KEY_HEX: &str = "abababababababababababababababababababababababababababababababab";

#[test]
fn a_daemon_with_no_display_exits_75_quickly_without_a_panic() {
    let home = std::env::temp_dir().join(format!("pluck-no-display-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("run")).unwrap();
    let started = Instant::now();
    let mut child = Command::new(BIN)
        .arg("daemon")
        .env("PLUCK_HOME", &home)
        .env("PLUCK_ISOLATED", "1")
        .env("PLUCK_TEST_KEY", TEST_KEY_HEX)
        .env("KLUG_SCRATCH", "1")
        .env("DHISHUMB_RECOVERY_PUB", home.join("recovery.pub"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("PLY_STATE_DIR", home.join("ply"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("PLUCK_UNIT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // Not a terminal: the daemon logs to pluck.log in PLUCK_HOME.
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pluck daemon");
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if started.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&home);
            panic!("the daemon with no display was still running after 20 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let log = std::fs::read_to_string(home.join("pluck.log")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(status.code(), Some(75), "status {status:?}, log:\n{log}");
    assert!(!log.contains("panic"), "a panic in the log:\n{log}");
    assert!(
        !log.contains("clipboard watcher started"),
        "the watcher started:\n{log}"
    );
    let said: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("pluck: no display yet ("))
        .collect();
    assert_eq!(said.len(), 1, "one no-display line, in:\n{log}");
    assert!(
        said[0].contains("DISPLAY, WAYLAND_DISPLAY and WAYLAND_SOCKET are not set"),
        "{}",
        said[0]
    );
}
