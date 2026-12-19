//! Tier B (docs/TESTING.md): the real `pluck` binary as a process, in a
//! scratch folder (`klug-scenario`), for what runs without a window: the
//! CLI, `status` / `daemon status` / `doctor` with no daemon, and on
//! Linux the daemon with no display (3.52.1). Nothing here starts the
//! panel's event loop or opens a window: on macOS `pluck daemon` would,
//! so the daemon scenarios are Linux only.
//!
//! Every run has the scratch environment and only it: `PLUCK_HOME`
//! (data, lock, socket, log), `PLUCK_ISOLATED=1` (no clipboard, no
//! hotkeys), the test key (no Keychain, no Secret Service), and
//! `KLUG_SCRATCH=1` (no `launchctl`, no `systemctl` of the user's).

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use klug_scenario::{Scratch, ScratchOptions};

const BIN: &str = env!("CARGO_BIN_EXE_pluck");
const OPTS: ScratchOptions = ScratchOptions {
    prefix: "lsb",
    env_prefix: "PLUCK_SCENARIO",
    longest_socket: "pluck/pluck.sock",
};
const CAP: Duration = Duration::from_secs(30);
const TEST_KEY_HEX: &str = "abababababababababababababababababababababababababababababababab";

#[cfg(target_os = "linux")]
mod linux;

/// A scratch folder with Pluck's environment.
pub fn scratch(name: &str) -> Scratch {
    let mut s = Scratch::new(&OPTS, name);
    std::fs::create_dir_all(s.path("pluck")).unwrap();
    klug_scenario::scratch::set_mode(&s.path("pluck"), 0o700);
    let p = |r: &str| s.path(r).display().to_string();
    for (k, v) in [
        ("PLUCK_HOME", p("pluck")),
        ("PLUCK_ISOLATED", "1".into()),
        ("PLUCK_TEST_KEY", TEST_KEY_HEX.into()),
        ("KLUG_SCRATCH", "1".into()),
        ("DHISHUMB_RECOVERY_PUB", p("pluck/recovery.pub")),
        ("PLY_STATE_DIR", p("ply")),
    ] {
        s.set_env(k, &v);
    }
    s
}

/// `pluck <args>` in the folder.
pub fn pluck(s: &Scratch, args: &[&str]) -> Output {
    s.run(Path::new(BIN), args, None, CAP)
}

pub fn text(o: &Output) -> String {
    format!(
        "exit {:?}\n--- stdout\n{}--- stderr\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The pluck binary, for a scenario that spawns it itself.
pub fn bin() -> PathBuf {
    PathBuf::from(BIN)
}

#[test]
fn version_says_the_crate_version() {
    let s = scratch("version_says_the_crate_version");
    let o = pluck(&s, &["--version"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(
        stdout(&o).contains(env!("CARGO_PKG_VERSION")),
        "{}",
        text(&o)
    );
    s.finish();
}

#[test]
fn a_command_it_does_not_know_is_a_usage_error_exit_2() {
    let s = scratch("a_command_it_does_not_know_is_a_usage_error_exit_2");
    let o = pluck(&s, &["no-such-command"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    let o = pluck(&s, &["status", "extra"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    s.finish();
}

#[test]
fn keys_json_lists_every_key_and_nothing_matching_exits_1() {
    let s = scratch("keys_json_lists_every_key_and_nothing_matching_exits_1");
    let o = pluck(&s, &["keys", "--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("keys --json is JSON");
    let keys = v["keys"].as_array().expect("a keys array");
    assert!(keys.len() > 50, "{} keys", keys.len());
    // 3.52.0's make keys and 3.55.0's Folders are in it.
    let all = stdout(&o);
    assert!(all.contains("Shift+Enter"), "no Shift+Enter");
    assert!(
        all.contains("Ctrl+Backspace"),
        "no Ctrl+Backspace (a stash's drop)"
    );
    let o = pluck(&s, &["keys", "zzz-nothing-has-this"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    s.finish();
}

#[test]
fn status_and_daemon_status_say_not_running_without_a_daemon() {
    let s = scratch("status_and_daemon_status_say_not_running_without_a_daemon");
    let o = pluck(&s, &["status"]);
    assert!(
        stdout(&o).lines().next() == Some("not running"),
        "{}",
        text(&o)
    );
    let o = pluck(&s, &["daemon", "status"]);
    assert!(stdout(&o).contains("daemon not running"), "{}", text(&o));
    // Asking started nothing: no daemon, no socket.
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
    s.finish();
}

#[test]
fn doctor_reads_the_test_key_and_says_the_daemon_is_down() {
    let s = scratch("doctor_reads_the_test_key_and_says_the_daemon_is_down");
    let o = pluck(&s, &["doctor"]);
    let out = stdout(&o);
    assert!(out.contains("store key: test key"), "{}", text(&o));
    assert!(
        out.contains(&s.path("pluck").display().to_string()),
        "{}",
        text(&o)
    );
    s.finish();
}
