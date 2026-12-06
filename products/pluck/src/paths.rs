//! All Pluck data files live in one folder: `$PLUCK_HOME` when set, else
//! `~/.klugutils/data/pluck`, whether or not it exists yet
//! (docs/plans/klug-migrate.md; `klug_paths` holds the rule for every
//! product). The old `~/.pluck` is never looked at to decide where the
//! files are; a Mac whose files were never moved gets one line in the log
//! naming it ([`unmigrated_line`]). The names come from `brand`.
//! `atomic_write` is how every one of those files is saved.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use klug_paths::{Env, Product};

/// Overrides the data folder when set and non-empty. Tests and a
/// hand-started scratch instance use it; data, lock and log all follow it.
pub const HOME_ENV: &str = crate::brand::HOME_ENV;

/// `KLUG_SCRATCH=1`: an install or a run in a scratch `HOME`
/// (docs/plans/klug-migrate.md). Pluck then never runs `launchctl` (the
/// LaunchAgent's plist is still written, under the scratch `HOME`), never
/// watches the clipboard or registers hotkeys (as `PLUCK_ISOLATED`), and a
/// debug build takes `PLUCK_TEST_KEY` for a folder that is not the user's
/// real one, so a scratch `~/.pluck` can be moved like the real one
/// without a Keychain item.
pub const SCRATCH_ENV: &str = "KLUG_SCRATCH";

/// True when `$PLUCK_HOME` points the data dir somewhere else. Such a
/// scratch instance leaves the user's real login item and legacy files
/// alone.
pub fn home_overridden() -> bool {
    home_overridden_in(&klug_paths::System)
}

fn home_overridden_in(env: &dyn Env) -> bool {
    env.var_os(HOME_ENV).is_some_and(|d| !d.is_empty())
}

/// `KLUG_SCRATCH=1` is set (see `SCRATCH_ENV`).
pub fn klug_scratch() -> bool {
    std::env::var_os(SCRATCH_ENV).is_some_and(|v| v == "1")
}

/// Whether a debug build may take its store key from `PLUCK_TEST_KEY`:
/// for a `$PLUCK_HOME` store, or under `KLUG_SCRATCH=1` for a folder that
/// is not the user's real one (a scratch `HOME`'s `~/.pluck` or
/// `~/.klugutils/data/pluck`). Never for the real folder.
pub fn test_key_allowed() -> bool {
    home_overridden() || (klug_scratch() && dir().is_some_and(|d| dir_tag(&d).is_some()))
}

/// Returns the data folder (see the module docs), creating it (0700) if
/// missing.
pub fn dir() -> Option<PathBuf> {
    // Unit tests never reach the real folder.
    #[cfg(test)]
    let dir = match std::env::var_os(HOME_ENV) {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => std::env::temp_dir().join(format!("pluck-unit-{}", std::process::id())),
    };
    #[cfg(not(test))]
    let dir = resolve_dir_in(&klug_paths::System)?;
    // Asked once, before this process first makes the folder (the socket,
    // the lock and the log are all in it), so the daemon can still say
    // so once its log is up.
    #[cfg(not(test))]
    UNMIGRATED.get_or_init(|| unmigrated_line_in(&klug_paths::System));
    create_private_dir(&dir);
    Some(dir)
}

/// [`unmigrated_line`]'s answer, taken the first time this process
/// resolved the folder, before it made it.
static UNMIGRATED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Pure part of `dir`: `$PLUCK_HOME` (not empty) wins, else
/// `default_dir_in`.
fn resolve_dir_in(env: &dyn Env) -> Option<PathBuf> {
    match env.var_os(HOME_ENV) {
        Some(d) if !d.is_empty() => Some(PathBuf::from(d)),
        _ => default_dir_in(env),
    }
}

/// Pluck's own folder whatever `$PLUCK_HOME` says:
/// `<root>/data/pluck` (`~/.klugutils`, or `$KLUG_HOME`; with neither
/// `$KLUG_HOME` nor `$HOME`, under the password database's home), whether
/// or not it exists.
fn default_dir_in(env: &dyn Env) -> Option<PathBuf> {
    klug_paths::data_dir_in(env, Product::Pluck)
}

/// The one line the daemon logs at start when Pluck's files were never
/// moved: `~/.pluck` still holds them and `~/.klugutils/data/pluck` does
/// not exist. `None` with `$PLUCK_HOME` set. Pluck carries on with the new
/// folder; nothing is moved.
pub fn unmigrated_line() -> Option<String> {
    UNMIGRATED
        .get_or_init(|| unmigrated_line_in(&klug_paths::System))
        .clone()
}

fn unmigrated_line_in(env: &dyn Env) -> Option<String> {
    if home_overridden_in(env) {
        return None;
    }
    let old = klug_paths::unmigrated_in(env, Product::Pluck)?;
    Some(format!(
        "pluck: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
        old.display()
    ))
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
/// docs/plans/security-baseline.md, kept in `klug_paths::key_account`
/// since 3.34.0): `db-key` for the user's real folder, `~/.pluck` or
/// `~/.klugutils/data/pluck` under the home the password database gives
/// this uid (never `$HOME`), with neither `$PLUCK_HOME` nor `$KLUG_HOME`
/// set; `db-key-<first 12 hex of sha256(canonical dir)>` for any other,
/// so a scratch folder (tests, hand-started daemons, a scratch `HOME`)
/// can never read, overwrite or delete the user's real item. Secret
/// values follow the same rule (`secrets::account`).
pub fn key_account(dir: &Path) -> String {
    key_account_in(&klug_paths::System, dir)
}

fn key_account_in(env: &dyn Env, dir: &Path) -> String {
    klug_paths::key_account_in(
        env,
        Product::Pluck,
        KEY_ACCOUNT,
        dir,
        home_overridden_in(env),
    )
}

/// The data key's Keychain account for the default data dir.
pub const KEY_ACCOUNT: &str = "db-key";

/// None for the user's real folder (`key_account` is plain); else the 12
/// hex digits `key_account` appends.
pub fn dir_tag(dir: &Path) -> Option<String> {
    tag_of(&key_account(dir))
}

/// The tag in an account `key_account` made: None for the plain one.
fn tag_of(account: &str) -> Option<String> {
    account
        .strip_prefix(KEY_ACCOUNT)?
        .strip_prefix('-')
        .map(str::to_string)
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
    if mode & 0o077 != 0 && fs::set_permissions(path, fs::Permissions::from_mode(want)).is_ok() {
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

/// Returns `<data dir>/<name>` (the folder auto-created).
pub fn file(name: &str) -> Option<PathBuf> {
    Some(dir()?.join(name))
}

/// Encrypted image bytes, one `<id>.png` per image item.
pub const BLOBS_DIR: &str = "blobs";
/// The daemon's Unix socket (see `ipc`).
pub const SOCKET_FILE: &str = crate::brand::SOCKET_FILE;

/// Returns `<data dir>/blobs/` (created if missing).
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

    use klug_paths::MapEnv;

    /// The account as Pluck computed it before 3.34.0 (`dir_tag`): sha256
    /// of the canonical folder, the first six bytes in hex.
    fn account_before_3_34(dir: &Path) -> String {
        use sha2::{Digest, Sha256};
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let digest = Sha256::digest(canon.as_os_str().as_encoded_bytes());
        let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
        format!("{KEY_ACCOUNT}-{hex}")
    }

    #[test]
    fn the_folder_is_pluck_home_else_data_pluck_never_dot_pluck() {
        let t = test_dir("klug-dir");
        let home = t.join("home");
        fs::create_dir_all(&home).unwrap();
        let env = MapEnv::new()
            .with_var("HOME", &home)
            .with_passwd_home(&home);
        let new = home.join(".klugutils").join("data").join("pluck");
        // Nothing there yet: the new folder, nothing to say.
        assert_eq!(resolve_dir_in(&env), Some(new.clone()));
        assert_eq!(unmigrated_line_in(&env), None);
        // Only the old folder: still the new one, and the line names it.
        let old = home.join(".pluck");
        fs::create_dir_all(&old).unwrap();
        assert_eq!(resolve_dir_in(&env), Some(new.clone()));
        assert_eq!(
            klug_paths::socket_path_in(&env, Product::Pluck),
            Some(new.join(SOCKET_FILE))
        );
        assert_eq!(
            unmigrated_line_in(&env),
            Some(format!(
                "pluck: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
                old.display()
            ))
        );
        // An empty PLUCK_HOME is ignored; a set one wins, and says nothing.
        assert_eq!(
            resolve_dir_in(&env.clone().with_var(HOME_ENV, "")),
            Some(new.clone())
        );
        let own = env.clone().with_var(HOME_ENV, t.join("own"));
        assert_eq!(resolve_dir_in(&own), Some(t.join("own")));
        assert_eq!(unmigrated_line_in(&own), None);
        // Both there: data/pluck, and everything in the folder follows it.
        fs::create_dir_all(&new).unwrap();
        assert_eq!(unmigrated_line_in(&env), None);
        assert_eq!(resolve_dir_in(&env), Some(new.clone()));
        assert_eq!(
            klug_paths::socket_path_in(&env, Product::Pluck),
            Some(new.join(SOCKET_FILE))
        );
        assert_eq!(
            resolve_dir_in(&env)
                .unwrap()
                .join(crate::brand::LAUNCHD_LOG_FILE),
            new.join(if cfg!(target_os = "linux") {
                "systemd.log"
            } else {
                "launchd.log"
            }),
            "the LaunchAgent's plist (the systemd unit) names the current folder's log"
        );
        // KLUG_HOME moves the root.
        let root = t.join("klug-root");
        fs::create_dir_all(root.join("data").join("pluck")).unwrap();
        assert_eq!(
            resolve_dir_in(&env.clone().with_var("KLUG_HOME", &root)),
            Some(root.join("data").join("pluck"))
        );
        // PLUCK_HOME wins over both.
        assert_eq!(
            resolve_dir_in(&env.clone().with_var(HOME_ENV, "/tmp/h")),
            Some(PathBuf::from("/tmp/h"))
        );
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn db_key_for_the_old_and_the_new_real_folder_and_hashed_for_any_other() {
        let t = test_dir("klug-account");
        let real = t.join("real");
        let old = real.join(".pluck");
        let new = real.join(".klugutils").join("data").join("pluck");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        // The password database's home, injected: never the user's.
        let env = MapEnv::new()
            .with_var("HOME", &real)
            .with_passwd_home(&real);
        assert_eq!(key_account_in(&env, &old), "db-key");
        assert_eq!(key_account_in(&env, &new), "db-key");
        assert_eq!(tag_of("db-key"), None);
        // PLUCK_HOME or KLUG_HOME set: hashed, even for the real folder.
        let pluck_home = env.clone().with_var(HOME_ENV, &old);
        assert_eq!(key_account_in(&pluck_home, &old), account_before_3_34(&old));
        let klug_home = env.clone().with_var("KLUG_HOME", real.join(".klugutils"));
        assert_eq!(key_account_in(&klug_home, &new), account_before_3_34(&new));
        // A scratch HOME without PLUCK_HOME: its old folder and its default
        // (new) folder are hashed (HOME is not the password database's).
        let scratch = t.join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        let senv = MapEnv::new()
            .with_var("HOME", &scratch)
            .with_passwd_home(&real);
        let sold = scratch.join(".pluck");
        fs::create_dir_all(&sold).unwrap();
        let a_old = key_account_in(&senv, &sold);
        assert_eq!(a_old, account_before_3_34(&sold));
        let snew = scratch.join(".klugutils").join("data").join("pluck");
        assert_eq!(resolve_dir_in(&senv), Some(snew.clone()));
        fs::create_dir_all(&snew).unwrap();
        assert_eq!(resolve_dir_in(&senv), Some(snew.clone()));
        let a_new = key_account_in(&senv, &snew);
        assert_eq!(a_new, account_before_3_34(&snew));
        assert_ne!(a_old, a_new, "a moved scratch folder has another account");
        assert_eq!(tag_of(&a_new).map(|t| t.len()), Some(12));
        // No password database home: never the plain account.
        let nobody = MapEnv::new().with_var("HOME", &real);
        assert!(key_account_in(&nobody, &old).starts_with("db-key-"));
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn existing_scratch_accounts_keep_their_hash() {
        // The same formula as before: an existing folder (paths::dir
        // creates it before any account is asked) hashes as it did.
        let d = test_dir("account");
        assert_eq!(key_account(&d), account_before_3_34(&d));
        assert_eq!(dir_tag(&d).map(|t| t.len()), Some(12));
        assert_eq!(
            klug_paths::hashed_account(KEY_ACCOUNT, Path::new("/tmp/pk")),
            {
                use sha2::{Digest, Sha256};
                let digest = Sha256::digest(b"/tmp/pk");
                let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
                format!("db-key-{hex}")
            }
        );
        // Under `cargo test` the data dir is never the real one.
        assert!(key_account(&dir().unwrap()).starts_with("db-key-"));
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
