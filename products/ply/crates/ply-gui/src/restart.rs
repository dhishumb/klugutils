//! `restart now`: bring plyterm back up on whatever binaries are
//! installed, daemon included.
//!
//! plyd owns every PTY, so restarting it ends every shell; layout and
//! scrollback come back from its clean-shutdown save. The installer
//! leaves a changed daemon running for exactly that reason and points
//! here, so the user picks the moment.
//!
//! The order matters. The window goes first, through the normal quit
//! path, so it detaches cleanly instead of watching its daemon vanish;
//! then plyd gets SIGTERM (not SIGKILL: the save runs on SIGTERM); then
//! the app is opened again, and the new `ply` starts the new `plyd`. The
//! GUI can't do the last two steps itself, so a detached `/bin/sh`
//! helper does them, as `scripts/install.sh` does.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// `$1` is the GUI's pid; the rest is the command that opens plyterm
/// again. Each wait is bounded so a wedged process can't strand the user
/// with no window: 10 s for the GUI, 10 s for the daemon's save.
const HELPER: &str = r#"gui=$1; shift
i=0
while kill -0 "$gui" 2>/dev/null && [ "$i" -lt 100 ]; do sleep 0.1; i=$((i+1)); done
pkill -TERM -x plyd 2>/dev/null
i=0
while pgrep -x plyd >/dev/null 2>&1 && [ "$i" -lt 40 ]; do sleep 0.25; i=$((i+1)); done
exec "$@"
"#;

/// How to open plyterm again. On macOS that is `open -a` on the app
/// bundle, the same lookup the installer does, so launchd starts it and
/// the Dock keeps its icon; exec'ing the binary would lose both.
fn relaunch_argv() -> Vec<String> {
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let candidates = [
            Some(PathBuf::from("/Applications/Plyterm.app")),
            home.map(|h| h.join("Applications/Plyterm.app")),
        ];
        let app = candidates
            .into_iter()
            .flatten()
            .find(|p| p.is_dir())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Plyterm".into());
        vec!["/usr/bin/open".into(), "-a".into(), app]
    } else {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "ply".into());
        vec![exe]
    }
}

fn helper_command(gui_pid: u32, relaunch: &[String]) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(HELPER)
        .arg("ply-restart") // $0
        .arg(gui_pid.to_string())
        .args(relaunch)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Its own process group, so nothing aimed at the GUI's group on the
    // way out takes the helper with it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

/// Start the helper. The caller quits the window right after; a failure
/// here means nothing was started and the window should stay.
pub fn spawn_helper() -> std::io::Result<()> {
    helper_command(std::process::id(), &relaunch_argv())
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_waits_for_the_window_then_stops_the_daemon_then_relaunches() {
        let wait_gui = HELPER.find("kill -0 \"$gui\"").expect("waits on the GUI");
        let term = HELPER.find("pkill -TERM -x plyd").expect("SIGTERMs plyd");
        let wait_d = HELPER.find("pgrep -x plyd").expect("waits on plyd");
        let exec = HELPER.find("exec \"$@\"").expect("relaunches");
        assert!(wait_gui < term && term < wait_d && wait_d < exec);
        assert!(!HELPER.contains("-KILL") && !HELPER.contains("-9"));
    }

    #[test]
    fn helper_gets_the_pid_then_the_relaunch_command() {
        let relaunch = vec!["/usr/bin/open".to_string(), "-a".into(), "X.app".into()];
        let cmd = helper_command(4242, &relaunch);
        assert_eq!(cmd.get_program(), "/bin/sh");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(args[0], "-c");
        assert_eq!(args[1], HELPER);
        assert_eq!(args[3..], ["4242", "/usr/bin/open", "-a", "X.app"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn relaunch_goes_through_open() {
        let argv = relaunch_argv();
        assert_eq!(argv[..2], ["/usr/bin/open", "-a"]);
        assert!(argv[2] == "Plyterm" || argv[2].ends_with("/Plyterm.app"));
    }
}
