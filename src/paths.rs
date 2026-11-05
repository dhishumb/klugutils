//! All Pluck data files live under `~/.pluck/` (or `$PLUCK_HOME`); the
//! names come from `brand`. `atomic_write` is how every one of those
//! files is saved.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Overrides `~/.pluck` when set and non-empty. Tests and a hand-started
/// scratch instance use it; data, lock and log all follow it.
pub const HOME_ENV: &str = crate::brand::HOME_ENV;

/// True when `$PLUCK_HOME` points the data dir somewhere else. Such a
/// scratch instance leaves the user's real login item and legacy files
/// alone.
pub fn home_overridden() -> bool {
    std::env::var_os(HOME_ENV).is_some_and(|d| !d.is_empty())
}

/// Returns `~/.pluck/` (or `$PLUCK_HOME`), creating it (0700) if
/// missing.
pub fn dir() -> Option<PathBuf> {
    // Unit tests never reach the real `~/.pluck`.
    #[cfg(test)]
    let dir = resolve_dir(std::env::var_os(HOME_ENV), || {
        Some(std::env::temp_dir().join(format!("pluck-unit-{}", std::process::id())))
    })?;
    #[cfg(not(test))]
    let dir = resolve_dir(std::env::var_os(HOME_ENV), home)?;
    create_private_dir(&dir);
    Some(dir)
}

fn home() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.home_dir().to_path_buf())
}

/// `~/.pluck`, whatever `$PLUCK_HOME` says.
pub fn default_dir() -> Option<PathBuf> {
    Some(home()?.join(crate::brand::DATA_DIR))
}

/// `create_dir_all`, with the last component owner-only (0700).
pub fn create_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
    }
    #[cfg(not(unix))]
    {
        let _ = fs::create_dir_all(dir);
    }
}

/// The Keychain account of the data key for `dir` (the account rule of
/// docs/plans/security-baseline.md): `db-key` for the default `~/.pluck`,
/// `db-key-<first 12 hex of sha256(canonical dir)>` for any other, so a
/// scratch `$PLUCK_HOME` (tests, hand-started daemons) can never read,
/// overwrite or delete the user's real item. Secret values follow the
/// same rule (`secrets::account`).
pub fn key_account(dir: &Path) -> String {
    match dir_tag(dir) {
        None => KEY_ACCOUNT.to_string(),
        Some(tag) => format!("{KEY_ACCOUNT}-{tag}"),
    }
}

/// The data key's Keychain account for the default data dir.
pub const KEY_ACCOUNT: &str = "db-key";

/// None for the default data dir; else the first 12 hex digits of the
/// SHA-256 of the canonical path. A dir that cannot be canonicalized is
/// hashed as given (and so is never mistaken for the default).
pub fn dir_tag(dir: &Path) -> Option<String> {
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let default = default_dir().map(|d| fs::canonicalize(&d).unwrap_or(d));
    tag_unless_default(&canon, default.as_deref())
}

/// Pure part of `dir_tag`.
fn tag_unless_default(canon: &Path, default: Option<&Path>) -> Option<String> {
    if default == Some(canon) {
        return None;
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(canon.as_os_str().as_encoded_bytes());
    Some(
        digest
            .iter()
            .take(6)
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Tighten the data dir on start: the dir and every subdirectory 0700,
/// every file 0600 (data, blobs, logs, config, the lock; the socket is
/// already 0600). Symlinks are left alone. Returns how many entries were
/// changed. Unix only.
pub fn tighten(dir: &Path) -> usize {
    #[cfg(unix)]
    {
        tighten_unix(dir, 0)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        0
    }
}

#[cfg(unix)]
fn tighten_unix(path: &Path, depth: usize) -> usize {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    let ft = meta.file_type();
    if ft.is_symlink() {
        return 0;
    }
    let mode = meta.permissions().mode() & 0o777;
    let want = if ft.is_dir() { 0o700 } else { mode & 0o600 };
    let mut changed = 0;
    if mode & 0o077 != 0
        && fs::set_permissions(path, fs::Permissions::from_mode(want)).is_ok()
    {
        changed += 1;
    }
    // Deep enough for blobs/ and an aside dir's blobs/; never follows
    // links out of the data dir.
    if ft.is_dir()
        && depth < 4
        && let Ok(rd) = fs::read_dir(path)
    {
        for e in rd.flatten() {
            changed += tighten_unix(&e.path(), depth + 1);
        }
    }
    changed
}

/// Pure part of `dir`: the override wins, else `<home>/.pluck`.
fn resolve_dir(
    override_dir: Option<OsString>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match override_dir {
        Some(d) if !d.is_empty() => Some(PathBuf::from(d)),
        _ => Some(home()?.join(crate::brand::DATA_DIR)),
    }
}

/// Returns `~/.pluck/<name>` (parent dir auto-created).
pub fn file(name: &str) -> Option<PathBuf> {
    Some(dir()?.join(name))
}

/// Encrypted image bytes, one `<id>.png` per image item.
pub const BLOBS_DIR: &str = "blobs";
/// The daemon's Unix socket (see `ipc`).
pub const SOCKET_FILE: &str = crate::brand::SOCKET_FILE;

/// Returns `~/.pluck/blobs/` (created if missing).
pub fn blobs_dir() -> Option<PathBuf> {
    let d = dir()?.join(BLOBS_DIR);
    create_private_dir(&d);
    Some(d)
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
        // `mode` applies only when the file is created: a stale tmp left
        // by a crash keeps its old mode unless it is set here.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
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
    let d = std::env::temp_dir().join(format!("pluck-test-{}-{name}", std::process::id()));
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
            Some(PathBuf::from("/Users/x/.pluck"))
        );
        assert_eq!(
            resolve_dir(Some(OsString::new()), home),
            Some(PathBuf::from("/Users/x/.pluck"))
        );
        assert_eq!(
            resolve_dir(Some(OsString::from("/tmp/h")), home),
            Some(PathBuf::from("/tmp/h"))
        );
    }

    #[test]
    fn the_default_dir_has_the_plain_account_and_any_other_a_tagged_one() {
        let real = Path::new("/Users/x/.pluck");
        assert_eq!(tag_unless_default(real, Some(real)), None);
        let scratch = tag_unless_default(Path::new("/tmp/pk"), Some(real)).unwrap();
        assert_eq!(scratch.len(), 12);
        assert!(scratch.chars().all(|c| c.is_ascii_hexdigit()));
        // sha256("/tmp/pk"), first 6 bytes: stable across runs.
        assert_eq!(
            tag_unless_default(Path::new("/tmp/pk"), Some(real)).unwrap(),
            scratch
        );
        assert_ne!(
            tag_unless_default(Path::new("/tmp/pk2"), Some(real)).unwrap(),
            scratch
        );
        // No home dir: never the default.
        assert!(tag_unless_default(real, None).is_some());
        // A test dir is never the default dir.
        let d = test_dir("account");
        assert!(key_account(&d).starts_with("db-key-"));
        assert_eq!(key_account(&d).len(), "db-key-".len() + 12);
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn tighten_makes_dirs_0700_and_files_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = test_dir("tighten");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(d.join("blobs")).unwrap();
        fs::set_permissions(d.join("blobs"), fs::Permissions::from_mode(0o755)).unwrap();
        for f in ["config.json", "pluck.log", "blobs/1.png"] {
            fs::write(d.join(f), b"x").unwrap();
            fs::set_permissions(d.join(f), fs::Permissions::from_mode(0o644)).unwrap();
        }
        fs::write(d.join("already.json"), b"x").unwrap();
        fs::set_permissions(d.join("already.json"), fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(tighten(&d), 5);
        assert_eq!(mode(&d), 0o700);
        assert_eq!(mode(&d.join("blobs")), 0o700);
        assert_eq!(mode(&d.join("config.json")), 0o600);
        assert_eq!(mode(&d.join("pluck.log")), 0o600);
        assert_eq!(mode(&d.join("blobs/1.png")), 0o600);
        assert_eq!(tighten(&d), 0, "a second pass changes nothing");
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_tmp_with_wide_permissions_still_ends_up_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = test_dir("stale-tmp");
        let p = d.join("items.json");
        fs::write(tmp_path(&p), b"old").unwrap();
        fs::set_permissions(tmp_path(&p), fs::Permissions::from_mode(0o644)).unwrap();
        atomic_write(&p, b"new").unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&d);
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
