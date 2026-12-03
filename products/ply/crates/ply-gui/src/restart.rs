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

//!
//! Before any of that, the plyd that will start is asked to read the state
//! key (`check_key`), as the installer has a new build do before a swap. A
//! new build is a new binary to the keychain; a cold start of one it
//! hasn't been told about can't read the key without asking, so it comes
//! up with every saved session locked, and the window shows one fresh
//! session as if the rest were gone. Asked here, macOS puts its one
//! prompt up while the user is looking at the window that asked; if the
//! answer is no, nothing has been stopped. `restart anyway` skips it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// How long the key check may take, the keychain's dialog included: the
/// installer's bound for the same check.
pub const CHECK_KEY_WITHIN: Duration = Duration::from_secs(120);

/// How long `--version` may take before the check gives up on a binary.
const VERSION_WITHIN: Duration = Duration::from_secs(5);

/// The first plyd with `--check-key` (3.0.3). An older one would take the
/// flag for nothing and start serving instead.
const CHECK_KEY_SINCE: (u32, u32, u32) = (3, 0, 3);

/// Linux: the check never asks the keyring (`PLY_CHECK_KEY_QUIET`), since
/// its dialog grabs the keyboard and pointer and only an explicit `unlock`
/// may put it up. A locked keyring is a "no", and the words say `unlock`.
/// macOS: the keychain's prompt is the point, while the user is looking.
pub const QUIET_CHECK: bool = !cfg!(target_os = "macos");

pub const CHECKING: &str = if cfg!(target_os = "macos") {
    "restart now: first checking the plyd it starts can read the saved sessions' key… macOS may ask: choose Always Allow"
} else {
    "restart now: first checking the plyd it starts can read the saved sessions' key…"
};

pub const STILL_CHECKING: &str =
    "restart now: still checking the new plyd can read the key (answer the prompt if one is up)";

/// The refusal stays up this long: it says what to do next. Not longer:
/// with the tab bar hidden (the default) a notice sits over the grid's
/// last row, often the prompt's, as the Linux run showed.
pub const REFUSED_TTL: Duration = Duration::from_secs(15);

/// What the window says when the check said no. Nothing was stopped.
/// What to do comes first and the reason last: a notice is one line, and
/// a narrow window cuts its end off (the Linux run showed it cut before
/// the way on).
pub fn refused(why: &str) -> String {
    let next = if QUIET_CHECK {
        "`unlock` first, then `restart now` again"
    } else {
        "allow it when macOS asks, then `restart now` again"
    };
    format!(
        "not restarted, nothing stopped: {next}, or `restart anyway` (saved sessions stay locked until `unlock`). The new plyd can't read the saved sessions' key: {why}"
    )
}

/// Can `plyd` read the state key and open the state with it? Runs
/// `plyd --check-key`, which reads only (nothing written or created) and,
/// unless `quiet`, may bring up the keychain's prompt. Bounded by
/// `within`: a dialog nobody answers is a "no". Only for a plyd new enough
/// to know the flag, asked first with `--version`. Blocks: call it off the
/// UI thread.
pub fn check_key(plyd: &Path, quiet: bool, within: Duration) -> Result<String, String> {
    let shown = plyd.display();
    let v = run_bounded(plyd, "--version", false, VERSION_WITHIN)?;
    if !v.ok {
        return Err(format!("{shown} failed on --version"));
    }
    match plyd_version(&v.out) {
        Some(have) if have >= CHECK_KEY_SINCE => {}
        Some((a, b, c)) => {
            return Err(format!(
                "{shown} is plyd {a}.{b}.{c}, too old to check its key; reinstall"
            ));
        }
        None => return Err(format!("{shown} doesn't say it is a plyd")),
    }
    let r = run_bounded(plyd, "--check-key", quiet, within)?;
    if r.ok {
        Ok(r.out.lines().next().unwrap_or("").trim().to_string())
    } else {
        let why = r.err.lines().next().unwrap_or("").trim();
        let why = why.strip_prefix("plyd: ").unwrap_or(why);
        Err(if why.is_empty() {
            "it failed without saying why".into()
        } else {
            why.to_string()
        })
    }
}

/// `plyd 3.16.2` (the first line of `--version`) → `(3, 16, 2)`.
fn plyd_version(out: &str) -> Option<(u32, u32, u32)> {
    let v = out.lines().next()?.trim().strip_prefix("plyd ")?;
    let mut parts = v.split('.').map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

struct Ran {
    ok: bool,
    out: String,
    err: String,
}

/// `path arg`, its stdout and stderr, given at most `within`; past it the
/// process is killed and reaped and the answer is a "no".
fn run_bounded(path: &Path, arg: &str, quiet: bool, within: Duration) -> Result<Ran, String> {
    use std::io::Read;
    let mut cmd = Command::new(path);
    cmd.arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if quiet {
        cmd.env("PLY_CHECK_KEY_QUIET", "1");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{} can't be run ({e})", path.display()))?;
    let deadline = Instant::now() + within;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} {arg} didn't answer within {} s",
                    path.display(),
                    within.as_secs()
                ));
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    };
    let (mut out, mut err) = (String::new(), String::new());
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut err);
    }
    Ok(Ran {
        ok: status.success(),
        out,
        err,
    })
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

    /// A stand-in plyd: `--version` says `version`, `--check-key` runs
    /// `check` (and leaves a mark that it ran, with the quiet variable).
    fn fake_plyd(dir: &Path, name: &str, version: &str, check: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        let mark = dir.join(format!("{name}.checked"));
        let body = format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) printf '%s\\nhandoff 1\\nkeyfd 1\\n' '{version}' ;;\n--check-key) echo \"quiet=$PLY_CHECK_KEY_QUIET\" > '{}'; {check} ;;\n*) exit 9 ;;\nesac\n",
            mark.display()
        );
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// `restart now` goes only on a plyd that read the key; every other
    /// answer is a "no" that says why, within the bound, and a plyd too
    /// old to know the flag is never handed it.
    #[test]
    fn the_key_check_says_yes_only_when_the_new_plyd_reads_the_key() {
        let dir = std::env::temp_dir().join(format!("plyrck{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t = Duration::from_secs(10);

        let good = fake_plyd(
            &dir,
            "good",
            "plyd 3.16.3",
            "echo 'this build reads the state key from the login keychain'",
        );
        assert_eq!(
            check_key(&good, false, t),
            Ok("this build reads the state key from the login keychain".into())
        );
        let mark = |n: &str| std::fs::read_to_string(dir.join(format!("{n}.checked"))).ok();
        assert_eq!(mark("good").as_deref(), Some("quiet=\n"));
        // Quiet: the environment says so, for a plyd that never asks.
        check_key(&good, true, t).unwrap();
        assert_eq!(mark("good").as_deref(), Some("quiet=1\n"));

        let denied = fake_plyd(
            &dir,
            "denied",
            "plyd 3.16.3",
            "echo 'plyd: keychain: User interaction is not allowed.' >&2; exit 1",
        );
        assert_eq!(
            check_key(&denied, false, t),
            Err("keychain: User interaction is not allowed.".into())
        );

        let old = fake_plyd(&dir, "old", "plyd 3.0.2", "echo yes");
        let e = check_key(&old, false, t).unwrap_err();
        assert!(e.contains("too old"), "{e}");
        assert_eq!(mark("old"), None, "an old plyd was handed --check-key");

        let junk = fake_plyd(&dir, "junk", "hello", "echo yes");
        assert!(
            check_key(&junk, false, t)
                .unwrap_err()
                .contains("doesn't say")
        );
        assert_eq!(mark("junk"), None);

        // Nobody answers the dialog: a "no" at the bound, not a hang.
        let wedged = fake_plyd(&dir, "wedged", "plyd 3.16.3", "exec sleep 30");
        let started = Instant::now();
        let e = check_key(&wedged, false, Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("didn't answer"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(5));

        let e = check_key(&dir.join("missing"), false, t).unwrap_err();
        assert!(e.contains("can't be run"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_says_nothing_stopped_and_both_ways_on() {
        let r = refused("keychain: User interaction is not allowed.");
        assert!(r.starts_with("not restarted, nothing stopped"), "{r}");
        assert!(r.contains("User interaction is not allowed"), "{r}");
        assert!(r.contains("`restart now` again"), "{r}");
        assert!(
            r.contains("`restart anyway`") && r.contains("`unlock`"),
            "{r}"
        );
        // The way on before the reason: a narrow window cuts the end off.
        assert!(
            r.find("`restart anyway`") < r.find("User interaction"),
            "{r}"
        );
        assert_eq!(plyd_version("plyd 3.16.2\nhandoff 1"), Some((3, 16, 2)));
        assert_eq!(plyd_version("ply 3.16.2"), None);
        assert!((3, 16, 2) >= CHECK_KEY_SINCE && (3, 0, 2) < CHECK_KEY_SINCE);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn relaunch_goes_through_open() {
        let argv = relaunch_argv();
        assert_eq!(argv[..2], ["/usr/bin/open", "-a"]);
        assert!(argv[2] == "Plyterm" || argv[2].ends_with("/Plyterm.app"));
    }
}
