//! macOS: a hot swap ends with a tatamid that launchd started.
//!
//! macOS charges a process's Accessibility to its responsible process,
//! which a child inherits and keeps after it is reparented to launchd. A
//! tatamid the installer, the CLI or a terminal-started daemon spawns is
//! therefore the terminal's: the grant ticked for tatamid does not apply,
//! and `launchctl print` calls the agent "not running" beside it. One
//! launchd starts (its own responsible process, signed as
//! `com.vgupta.tatami`) keeps the grant. So the old daemon never starts
//! the new one: it writes the manifest, gives up the socket and asks
//! launchd to (re)start the agent; the new one finds the manifest at its
//! fixed path. When launchd ran the old one, `kickstart -k` stops it
//! first (SIGTERM, which a daemon handing over answers with a plain exit);
//! when it did not (an orphan from an earlier swap), the old one waits
//! for the new one's `ok` and exits.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub const LABEL: &str = "com.vgupta.tatami";

/// `gui/<uid>/com.vgupta.tatami`.
pub fn target(uid: u32) -> String {
    format!("gui/{uid}/{LABEL}")
}

/// What the swap asks of launchd.
pub trait Launchd {
    /// The agent is loaded (it can be started, whether or not it runs).
    fn loaded(&self, target: &str) -> bool;
    /// Stop the agent's process if it runs, then start it.
    fn kickstart(&self, target: &str) -> Result<(), String>;
}

/// The real one: `launchctl`.
pub struct System;

/// `launchctl kickstart -k <target>`, in its own process group: launchd
/// cleans up a stopped job's process group, and this child must outlive
/// the daemon it is stopping.
pub fn kickstart_command(target: &str) -> Command {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new("launchctl");
    c.args(["kickstart", "-k", target]).process_group(0);
    c
}

impl Launchd for System {
    fn loaded(&self, target: &str) -> bool {
        Command::new("launchctl")
            .args(["print", target])
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn kickstart(&self, target: &str) -> Result<(), String> {
        let st = kickstart_command(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("launchctl: {e}"))?;
        if st.success() {
            Ok(())
        } else {
            Err(format!("launchctl kickstart -k {target} exited with {st}"))
        }
    }
}

/// The watcher's half, on its own thread: ask launchd for the new daemon,
/// then wait for its word in `status` (`ok <version>` once it serves,
/// `failed <why>`). The manifest is already written and the socket
/// already given up.
pub fn hand_over(
    launchd: &dyn Launchd,
    target: &str,
    status: &Path,
    timeout: Duration,
) -> Result<String, String> {
    launchd.kickstart(target)?;
    let deadline = Instant::now() + timeout;
    loop {
        let line = std::fs::read_to_string(status).unwrap_or_default();
        let line = line.lines().next().unwrap_or("").trim();
        if let Some(v) = line.strip_prefix("ok ") {
            return Ok(v.trim().to_string());
        }
        if let Some(w) = line.strip_prefix("failed ") {
            return Err(w.to_string());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "no word from the tatamid launchd started after {} s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;

    /// Records every call; `kickstart` plays the new daemon by writing
    /// `answer` to the status file.
    struct Fake {
        loaded: bool,
        calls: RefCell<Vec<String>>,
        status: PathBuf,
        answer: Option<&'static str>,
    }

    impl Launchd for Fake {
        fn loaded(&self, target: &str) -> bool {
            self.calls.borrow_mut().push(format!("print {target}"));
            self.loaded
        }
        fn kickstart(&self, target: &str) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("kickstart -k {target}"));
            if let Some(a) = self.answer {
                std::fs::write(&self.status, format!("{a}\n")).unwrap();
            }
            Ok(())
        }
    }

    #[test]
    fn the_swap_asks_launchd_and_reads_the_new_daemons_word() {
        let dir = tempfile::tempdir().unwrap();
        let status = dir.path().join("swap-status");
        let fake = Fake {
            loaded: true,
            calls: RefCell::default(),
            status: status.clone(),
            answer: Some("ok 1.6.1"),
        };
        let got = hand_over(&fake, &target(501), &status, Duration::from_secs(2));
        assert_eq!(got, Ok("1.6.1".to_string()));
        assert_eq!(
            fake.calls.borrow().as_slice(),
            ["kickstart -k gui/501/com.vgupta.tatami"]
        );
    }

    #[test]
    fn silence_or_a_failure_from_the_new_daemon_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let status = dir.path().join("swap-status");
        let mut fake = Fake {
            loaded: true,
            calls: RefCell::default(),
            status: status.clone(),
            answer: Some("failed cannot bind"),
        };
        let e = hand_over(&fake, &target(501), &status, Duration::from_secs(2)).unwrap_err();
        assert_eq!(e, "cannot bind");
        let _ = std::fs::remove_file(&status);
        fake.answer = None;
        let e = hand_over(&fake, &target(501), &status, Duration::from_millis(100)).unwrap_err();
        assert!(e.contains("no word"), "{e}");
    }

    #[test]
    fn the_command_is_launchctl_kickstart_never_tatamid() {
        let c = kickstart_command(&target(501));
        assert_eq!(c.get_program(), "launchctl");
        let args: Vec<_> = c.get_args().collect();
        assert_eq!(args, ["kickstart", "-k", "gui/501/com.vgupta.tatami"]);
    }
}
