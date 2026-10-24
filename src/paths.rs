//! All Hoarder data files live under `~/.hoarder/` (or `$HOARDER_HOME`).
//!
//! `migrate_legacy()` runs once at startup and copies any pre-existing files
//! from the old `~/Library/Application Support/Hoarder/` location.
//! `atomic_write` is how every one of those files is saved.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Overrides `~/.hoarder` when set and non-empty. Tests and a hand-started
/// scratch instance use it; data, lock and log all follow it.
pub const HOME_ENV: &str = "HOARDER_HOME";

/// True when `$HOARDER_HOME` points the data dir somewhere else. Such a
/// scratch instance leaves the user's real login item and legacy files
/// alone.
pub fn home_overridden() -> bool {
    std::env::var_os(HOME_ENV).is_some_and(|d| !d.is_empty())
}

/// Returns `~/.hoarder/` (or `$HOARDER_HOME`), creating it if missing.
pub fn dir() -> Option<PathBuf> {
    let dir = resolve_dir(std::env::var_os(HOME_ENV), || {
        Some(directories::BaseDirs::new()?.home_dir().to_path_buf())
    })?;
    let _ = fs::create_dir_all(&dir);
    Some(dir)
}

/// Pure part of `dir`: the override wins, else `<home>/.hoarder`.
fn resolve_dir(
    override_dir: Option<OsString>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match override_dir {
        Some(d) if !d.is_empty() => Some(PathBuf::from(d)),
        _ => Some(home()?.join(".hoarder")),
    }
}

/// Returns `~/.hoarder/<name>` (parent dir auto-created).
pub fn file(name: &str) -> Option<PathBuf> {
    Some(dir()?.join(name))
}

/// Encrypted image bytes, one `<id>.png` per image item.
pub const BLOBS_DIR: &str = "blobs";
/// The daemon's Unix socket (see `ipc`).
pub const SOCKET_FILE: &str = "hoarder.sock";

/// Returns `~/.hoarder/blobs/` (created if missing).
pub fn blobs_dir() -> Option<PathBuf> {
    let d = dir()?.join(BLOBS_DIR);
    let _ = fs::create_dir_all(&d);
    Some(d)
}

/// One-time copy from the pre-v0.1 location (used by builds where files lived
/// in `~/Library/Application Support/Hoarder/`). Idempotent — only copies files
/// that don't already exist in the new location.
pub fn migrate_legacy() {
    // A scratch data dir must not be seeded with the user's real files.
    if home_overridden() {
        return;
    }
    let Some(new_dir) = dir() else {
        return;
    };
    let Some(project_dirs) = directories::ProjectDirs::from("", "", "Hoarder") else {
        return;
    };
    let old_dir = project_dirs.config_dir().to_path_buf();
    if old_dir == new_dir || !old_dir.exists() {
        return;
    }
    for name in [
        "config.json",
        "permanent.json",
        "history.json",
        "secrets.json",
    ] {
        let old = old_dir.join(name);
        let new = new_dir.join(name);
        if old.exists() && !new.exists() {
            match std::fs::copy(&old, &new) {
                Ok(_) => eprintln!("hoarder: migrated {name} → {}", new.display()),
                Err(e) => eprintln!("hoarder: failed to migrate {name}: {e}"),
            }
        }
    }
}

/// `<path>.tmp`, next to `path` so the rename stays on one filesystem.
fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Replace `path` with `bytes` so that a crash or power loss at any point
/// leaves either the old file or the new one, never a truncated mix:
/// write `<path>.tmp`, fsync it, rename it over `path`, fsync the
/// directory. A plain `fs::write` truncates first, and a history file cut
/// short no longer decrypts, which loads as empty history.
///
/// On Unix the file is created owner-only (0600) — it is also used for the
/// encryption key, which must never exist with wider permissions.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_with(path, bytes, || Ok(()))
}

/// `atomic_write` with a hook that runs after the tmp file is durable and
/// before the rename. Tests return an error from it to simulate the
/// process dying in between (no cleanup happens, as with a real kill).
fn atomic_write_with(
    path: &Path,
    bytes: &[u8],
    before_rename: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let tmp = tmp_path(path);
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    before_rename()?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Make the rename itself durable (the directory entry).
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(d) = fs::File::open(parent)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hoarder-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).expect("create test dir");
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_override_wins_and_empty_is_ignored() {
        let home = || Some(PathBuf::from("/Users/x"));
        assert_eq!(
            resolve_dir(None, home),
            Some(PathBuf::from("/Users/x/.hoarder"))
        );
        assert_eq!(
            resolve_dir(Some(OsString::new()), home),
            Some(PathBuf::from("/Users/x/.hoarder"))
        );
        assert_eq!(
            resolve_dir(Some(OsString::from("/tmp/h")), home),
            Some(PathBuf::from("/tmp/h"))
        );
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_tmp() {
        let d = test_dir("atomic-ok");
        let p = d.join("history.json");
        atomic_write(&p, b"one").unwrap();
        atomic_write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert!(!tmp_path(&p).exists(), "tmp file left behind");
        let names: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [OsString::from("history.json")]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn killed_between_tmp_write_and_rename_keeps_previous_file() {
        let d = test_dir("atomic-kill");
        let p = d.join("history.json");
        let key = [7u8; 32];
        let good = crate::crypto::encrypt_with(&key, b"[\"previous\"]").unwrap();
        atomic_write(&p, &good).unwrap();

        let next = crate::crypto::encrypt_with(&key, b"[\"next\"]").unwrap();
        let died = atomic_write_with(&p, &next, || Err(io::Error::other("killed")));
        assert!(died.is_err());

        let on_disk = fs::read(&p).unwrap();
        assert_eq!(on_disk, good, "previous file must be untouched");
        assert_eq!(
            crate::crypto::decrypt_with(&key, &on_disk).as_deref(),
            Some(&b"[\"previous\"]"[..]),
            "previous file must still decrypt"
        );
        // The next successful save replaces both and cleans up the tmp.
        atomic_write(&p, &next).unwrap();
        assert!(!tmp_path(&p).exists());
        assert_eq!(
            crate::crypto::decrypt_with(&key, &fs::read(&p).unwrap()).as_deref(),
            Some(&b"[\"next\"]"[..])
        );
        let _ = fs::remove_dir_all(&d);
    }
}
