//! The handoff: what one tatamid tells the next.
//!
//! A hot swap starts the `tatamid` on disk as a new process and hands it
//! the socket and the layout; the old one exits once the new one serves.
//! No window moves (parked ones stay parked) and the Accessibility grant,
//! keyed to the signing identity, carries over. Not an `exec`: a process
//! that exec'd itself never gets a menu bar item from macOS. Two things
//! cross: the listening socket, as the new daemon's standard input, and
//! this manifest, written next to the socket and named on the command
//! line (`--adopt <path>`). The manifest carries the layout, as a
//! `SavedState`, because a disabled `restore` must not lose it, and the
//! `enable` flag. Window identity crosses on its own: the restore matcher
//! finds every window again by pid and window id.
//!
//! On macOS the new daemon is launchd's, never ours: macOS charges a
//! process's Accessibility to whoever started it, so a tatamid spawned by
//! one that a terminal started is the terminal's (the grant ticked for
//! tatamid does not apply). There the old daemon writes the manifest,
//! gives up the socket and asks launchd (`launchctl kickstart -k`); the
//! tatamid launchd starts finds the manifest at its fixed path, with no
//! `--adopt`, and takes it only while it is fresh ([`take_fresh`]).
//!
//! `tatamid --version` prints `handoff <format>` on its second line, and a
//! swap refuses a binary that does not: a truncated file or a build from
//! before hot swap would ignore `--adopt`, find the socket taken, and exit,
//! taking the window manager with it.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tatami_state::SavedState;

/// Bumps when the manifest's shape changes incompatibly. Fields added with
/// `#[serde(default)]` do not need a bump.
pub const HANDOFF_FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub handoff: u32,
    /// The writer's release, for the log.
    pub version: String,
    /// `enable` state; a disabled daemon stays disabled across the swap.
    #[serde(default = "yes")]
    pub enabled: bool,
    pub state: SavedState,
    /// When it was written (Unix seconds); 0 from a build before 1.6.1,
    /// which only ever named it on the command line.
    #[serde(default)]
    pub written_at: u64,
}

/// How old a manifest found without `--adopt` may be. launchd starts the
/// new daemon within a second of the kickstart; one older than this is
/// left from a swap that failed, and its layout is not the live one.
pub const FRESH_FOR: u64 = 30;

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A launchd-started daemon's look for a handoff at `path`: `None` when
/// there is none; else it is read and removed either way, and is the
/// manifest only when written within [`FRESH_FOR`] seconds of `now`.
pub fn take_fresh(path: &Path, now: u64) -> Option<Result<Manifest, String>> {
    if std::fs::symlink_metadata(path).is_err() {
        return None;
    }
    Some(read_and_remove(path).and_then(|m| {
        let age = now.saturating_sub(m.written_at);
        if m.written_at == 0 || age > FRESH_FOR || m.written_at > now + 5 {
            Err(format!(
                "{} is stale (written {}), not this swap's; ignored",
                path.display(),
                if m.written_at == 0 {
                    "by a build before 1.6.1".to_string()
                } else {
                    format!("{age} s ago")
                }
            ))
        } else {
            Ok(m)
        }
    }))
}

fn yes() -> bool {
    true
}

/// Next to the socket, in the owner-only runtime dir.
pub fn path() -> PathBuf {
    tatami_protocol::socket_path().with_file_name("handoff")
}

/// How the last swap went, for whoever asked without a socket to hear
/// back on (the installer, after `SIGUSR1`). The new image writes
/// `ok <version>` once it is serving; the old one `failed <why>` when it
/// gives up and keeps serving.
pub fn status_path() -> PathBuf {
    tatami_protocol::socket_path().with_file_name("swap-status")
}

pub fn write_status(line: &str) {
    let p = status_path();
    let tmp = p.with_extension("tmp");
    if tatami_protocol::private::write(&tmp, format!("{line}\n").as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// Mode 0600, written whole and renamed into place.
pub fn write(path: &Path, m: &Manifest) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let bytes = serde_json::to_vec(m).map_err(|e| format!("encode manifest: {e}"))?;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("create {}: {e}", tmp.display()))?;
    f.write_all(&bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("rename to {}: {e}", path.display()))
}

/// Read and delete in one step: a manifest is for the one image that
/// inherited the socket with it.
pub fn read_and_remove(path: &Path) -> Result<Manifest, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let _ = std::fs::remove_file(path);
    let m: Manifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if m.handoff != HANDOFF_FORMAT {
        return Err(format!(
            "manifest is handoff format {}, this build reads {HANDOFF_FORMAT}",
            m.handoff
        ));
    }
    Ok(m)
}

/// What `tatamid --version` must say for a swap to it to be safe.
pub fn check_version_output(out: &str) -> Result<String, String> {
    let mut lines = out.lines();
    let version = match lines.next().and_then(|l| l.strip_prefix("tatamid ")) {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => return Err(format!("not a tatamid (`--version` said {out:?})")),
    };
    let fmt = lines
        .find_map(|l| l.strip_prefix("handoff "))
        .and_then(|f| f.trim().parse::<u32>().ok());
    match fmt {
        Some(f) if f == HANDOFF_FORMAT => Ok(version),
        Some(f) => Err(format!(
            "tatamid {version} speaks handoff {f}; this build hands off {HANDOFF_FORMAT}"
        )),
        None => Err(format!(
            "tatamid {version} predates hot swap; restart it instead"
        )),
    }
}

/// Run `<exe> --version` and check it before anything is touched. It runs
/// on the main thread, so one that hangs is killed after `timeout`.
pub fn preflight(exe: &Path, timeout: std::time::Duration) -> Result<String, String> {
    let out =
        crate::child::output_within(std::process::Command::new(exe).arg("--version"), timeout)
            .map_err(|e| format!("run {} --version: {e}", exe.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} --version exited with {}",
            exe.display(),
            out.status
        ));
    }
    check_version_output(&out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tatami_state::STATE_VERSION;

    fn sample() -> Manifest {
        Manifest {
            handoff: HANDOFF_FORMAT,
            version: "0.1.0".into(),
            enabled: false,
            written_at: 1_000_000,
            state: SavedState {
                one_window_each: false,
                version: STATE_VERSION,
                saved_at: String::new(),
                model: "per-monitor".into(),
                focused_monitor: None,
                monitors: Vec::new(),
            },
        }
    }

    #[test]
    fn manifest_round_trips_and_is_consumed() {
        let dir = std::env::temp_dir().join(format!("tatami-handoff-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("handoff");
        write(&p, &sample()).unwrap();
        assert_eq!(read_and_remove(&p).unwrap(), sample());
        assert!(!p.exists(), "read once, then gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launchd_started_daemon_takes_a_fresh_handoff_and_ignores_a_stale_one() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("handoff");
        let now = 1_000_000;
        assert!(take_fresh(&p, now).is_none(), "none there");

        write(&p, &sample()).unwrap();
        assert_eq!(take_fresh(&p, now + 2).unwrap().unwrap(), sample());
        assert!(!p.exists(), "taken");

        write(&p, &sample()).unwrap();
        let e = take_fresh(&p, now + FRESH_FOR + 1).unwrap().unwrap_err();
        assert!(e.contains("stale"), "{e}");
        assert!(!p.exists(), "a stale one is removed too");

        // A 1.6.0 manifest (no time) left from a failed --adopt swap.
        let mut old = serde_json::to_value(sample()).unwrap();
        old.as_object_mut().unwrap().remove("written_at");
        std::fs::write(&p, serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(
            take_fresh(&p, now)
                .unwrap()
                .unwrap_err()
                .contains("before 1.6.1")
        );

        // One from the future (a clock moved back) is not trusted either.
        write(&p, &sample()).unwrap();
        assert!(take_fresh(&p, now - 60).unwrap().is_err());
    }

    #[test]
    fn a_foreign_format_is_refused() {
        let dir = std::env::temp_dir().join(format!("tatami-handoff2-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("handoff");
        let mut m = sample();
        m.handoff = HANDOFF_FORMAT + 1;
        write(&p, &m).unwrap();
        assert!(read_and_remove(&p).unwrap_err().contains("handoff format"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_output_must_name_tatamid_and_the_handoff_format() {
        assert_eq!(
            check_version_output("tatamid 0.2.0\nhandoff 1\n").unwrap(),
            "0.2.0"
        );
        assert!(
            check_version_output("tatamid 0.1.0\n")
                .unwrap_err()
                .contains("predates")
        );
        assert!(
            check_version_output("tatamid 0.3.0\nhandoff 2\n")
                .unwrap_err()
                .contains("handoff 2")
        );
        assert!(
            check_version_output("plyd 2.0.0\nhandoff 1\n")
                .unwrap_err()
                .contains("not a tatamid")
        );
        assert!(check_version_output("").is_err());
    }

    /// A binary at the daemon's path that never answers (a hung or
    /// half-written file) costs the main thread its timeout, not forever.
    #[test]
    fn a_preflight_that_hangs_is_given_up() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("tatamid");
        std::fs::write(&exe, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = std::time::Instant::now();
        let e = preflight(&exe, std::time::Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("did not finish"), "{e}");
        assert!(t.elapsed() < std::time::Duration::from_secs(3));
        std::fs::write(&exe, "#!/bin/sh\necho tatamid 9.9.9; echo handoff 1\n").unwrap();
        assert_eq!(
            preflight(&exe, std::time::Duration::from_secs(5)).unwrap(),
            "9.9.9"
        );
    }
}
