//! Where earwig keeps its files: `$KLUG_HOME/data/earwig`
//! (`~/.klugutils/data/earwig`), the folder every klugutils product keeps
//! under its root (shared/klug-paths). `EARWIG_STATE_DIR` and
//! `EARWIG_CA_DIR` still override it (see [`crate::proxy::shared::state_dir`]
//! and [`crate::proxy::ca_dir`]).
//!
//! Earwig 0.1.0 kept them in `~/Library/Application Support/earwig`
//! ([`klug_paths::earwig_legacy_dir`]). The first earwig that resolves its
//! folder moves what is there into the new one, once ([`move_legacy`]):
//!
//! - each top-level entry (window.json, helpers/, the shared proxy's files,
//!   the local CA folder `ca/`) is renamed into the new folder, never
//!   copied and never over something already there; the CA keeps its
//!   files, its key's mode and its certificate, so a CA you trusted stays
//!   trusted;
//! - an entry that is in both places stays in the old folder untouched (the
//!   new one is the one in use); nothing is deleted except the old folder
//!   itself once it is empty;
//! - a marker (`.moved-from-0.1`) in the new folder records what was moved
//!   and what was left, so the move is tried once, not at every start;
//! - anything that fails (another disk, no permission, a full disk) leaves
//!   that entry where it was and says so once on stderr: earwig carries on
//!   with the new folder and never stops for it.
//!
//! A shell still running 0.1.0's `shell-init` snippet reads the old state
//! file, finds none and exports nothing: the safe default. `/Library/...`
//! (packet capture) is not this folder and stays where it is.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The marker the move leaves in the new folder.
pub const MOVED_MARKER: &str = ".moved-from-0.1";

/// What [`move_legacy`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    /// Entries renamed from the old folder into the new one.
    pub moved: Vec<String>,
    /// Entries left in the old folder because the new one has its own.
    pub kept: Vec<String>,
    /// Entries that could not be moved, with why.
    pub failed: Vec<(String, String)>,
    /// The old folder was empty afterwards and is gone.
    pub removed_old: bool,
}

impl Moved {
    /// Whether anything happened.
    pub fn is_empty(&self) -> bool {
        self.moved.is_empty() && self.kept.is_empty() && self.failed.is_empty() && !self.removed_old
    }

    /// One line for people (stderr), or None when there is nothing to say.
    pub fn line(&self, old: &Path, new: &Path) -> Option<String> {
        if self.kept.is_empty() && self.failed.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        if !self.kept.is_empty() {
            parts.push(format!(
                "kept in the old folder because {} has its own: {}",
                new.display(),
                self.kept.join(", ")
            ));
        }
        if !self.failed.is_empty() {
            parts.push(format!(
                "not moved: {}",
                self.failed
                    .iter()
                    .map(|(n, e)| format!("{n} ({e})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        Some(format!(
            "earwig: moved its files from {} to {}; {}",
            old.display(),
            new.display(),
            parts.join("; ")
        ))
    }
}

/// A real folder (a symlink there is not one).
fn real_dir(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Creates `dir` and its parents; the folder itself 0700.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if !real_dir(dir) {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let m = std::fs::metadata(dir)?;
    if m.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Renames `from` to `to`, refusing to replace anything at `to`.
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let f = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let t = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        // SAFETY: two valid NUL-terminated paths for the duration of the call.
        let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if to.symlink_metadata().is_ok() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        std::fs::rename(from, to)
    }
}

/// Moves 0.1.0's folder `old` into `new`, once (see the module docs).
/// Nothing when `old` is not a real folder, or `new` has the marker.
pub fn move_legacy(old: &Path, new: &Path) -> Moved {
    let mut m = Moved::default();
    if !real_dir(old) || new.join(MOVED_MARKER).exists() {
        return m;
    }
    if let Err(e) = private_dir(new) {
        m.failed
            .push((new.display().to_string(), format!("cannot create it: {e}")));
        return m;
    }
    let mut names: Vec<std::ffi::OsString> = match std::fs::read_dir(old) {
        Ok(rd) => rd.flatten().map(|e| e.file_name()).collect(),
        Err(e) => {
            m.failed
                .push((old.display().to_string(), format!("cannot read it: {e}")));
            return m;
        }
    };
    names.sort();
    for name in names {
        let shown = name.to_string_lossy().into_owned();
        let to = new.join(&name);
        let from = old.join(&name);
        // Gone from the old folder: another earwig moved it first.
        let gone = || from.symlink_metadata().is_err();
        if to.symlink_metadata().is_ok() {
            if !gone() {
                m.kept.push(shown);
            }
            continue;
        }
        match rename_new(&from, &to) {
            Ok(()) => m.moved.push(shown),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && gone() => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => m.kept.push(shown),
            Err(e) => m.failed.push((shown, e.to_string())),
        }
    }
    if m.kept.is_empty() && m.failed.is_empty() && std::fs::remove_dir(old).is_ok() {
        m.removed_old = true;
    }
    // Tried once: a failure is not retried at every start (it is said
    // once, and the marker names it).
    let note = format!(
        "earwig moved its files here from {} on its first start.\nmoved: {}\nkept there (this folder has its own): {}\nnot moved: {}\n",
        old.display(),
        m.moved.join(", "),
        m.kept.join(", "),
        m.failed
            .iter()
            .map(|(n, e)| format!("{n} ({e})"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = write_private(&new.join(MOVED_MARKER), note.as_bytes());
    m
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)
}

/// The folder with the environment given: `$KLUG_HOME/data/earwig`, else
/// `$HOME/.klugutils/data/earwig`; with neither, a per-user folder in the
/// temporary directory (`earwig-<uid>`), so earwig still works.
pub fn data_dir_in(env: &dyn klug_paths::Env) -> PathBuf {
    klug_paths::data_dir_in(env, klug_paths::Product::Earwig).unwrap_or_else(|| {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        std::env::temp_dir().join(format!("earwig-{uid}"))
    })
}

/// earwig's folder ([`data_dir_in`] with the real environment). The first
/// call in a process moves 0.1.0's folder into it ([`move_legacy`]) and
/// prints one line on stderr if something was left behind.
pub fn data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let new = data_dir_in(&klug_paths::System);
        if let Some(old) = klug_paths::earwig_legacy_dir() {
            let m = move_legacy(&old, &new);
            if let Some(l) = m.line(&old, &new) {
                eprintln!("{l}");
            }
        }
        new
    })
    .clone()
}

/// Where 0.1.0 kept its files, and whether that folder is still there.
pub fn legacy_dir() -> Option<(PathBuf, bool)> {
    klug_paths::earwig_legacy_dir().map(|d| {
        let there = real_dir(&d);
        (d, there)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(tag: &str) -> Tmp {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "earwig-datadir-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn write(p: &Path, text: &str, mode: u32) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }
    /// 0.1.0's folder as the home Mac has it, with a CA.
    fn old_folder(t: &Tmp) -> PathBuf {
        let old = t.0.join("home/Library/Application Support/earwig");
        write(&old.join("window.json"), "{\"shell_proxy\":false}", 0o644);
        write(
            &old.join("helpers/0.1.0-abc/libearwig_interpose.dylib"),
            "x",
            0o755,
        );
        write(&old.join("ca/earwig-ca-key.pem"), "KEY", 0o600);
        write(&old.join("ca/earwig-ca.pem"), "CERT", 0o644);
        std::fs::set_permissions(old.join("ca"), std::fs::Permissions::from_mode(0o700)).unwrap();
        old
    }

    #[test]
    fn the_old_folder_with_a_ca_moves_whole_and_goes() {
        let t = tmp("move");
        let old = old_folder(&t);
        let new = t.0.join("klug/data/earwig");
        let m = move_legacy(&old, &new);
        assert_eq!(m.moved, ["ca", "helpers", "window.json"]);
        assert!(m.kept.is_empty() && m.failed.is_empty() && m.removed_old);
        assert!(!old.exists());
        assert_eq!(mode(&new), 0o700);
        // The CA is the same CA: its key, its certificate, their modes.
        assert_eq!(
            std::fs::read_to_string(new.join("ca/earwig-ca-key.pem")).unwrap(),
            "KEY"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("ca/earwig-ca.pem")).unwrap(),
            "CERT"
        );
        assert_eq!(mode(&new.join("ca/earwig-ca-key.pem")), 0o600);
        assert_eq!(mode(&new.join("ca")), 0o700);
        assert_eq!(
            std::fs::read_to_string(new.join("window.json")).unwrap(),
            "{\"shell_proxy\":false}"
        );
        assert_eq!(mode(&new.join(MOVED_MARKER)), 0o600);
        assert!(m.line(&old, &new).is_none());
        // Once: a second call does nothing, even with an old folder again.
        write(&old.join("window.json"), "again", 0o644);
        assert!(move_legacy(&old, &new).is_empty());
        assert_eq!(
            std::fs::read_to_string(old.join("window.json")).unwrap(),
            "again"
        );
    }

    #[test]
    fn no_old_folder_moves_nothing_and_leaves_no_marker() {
        let t = tmp("absent");
        let old = t.0.join("home/Library/Application Support/earwig");
        let new = t.0.join("klug/data/earwig");
        assert!(move_legacy(&old, &new).is_empty());
        assert!(!new.exists());
        // A symlink there is not 0.1.0's folder.
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::create_dir_all(t.0.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(t.0.join("elsewhere"), &old).unwrap();
        assert!(move_legacy(&old, &new).is_empty());
        assert!(!new.exists());
    }

    #[test]
    fn both_folders_keep_the_new_ones_and_lose_nothing() {
        let t = tmp("both");
        let old = old_folder(&t);
        let new = t.0.join("klug/data/earwig");
        // The new folder already has its own CA and prefs (klug made the
        // folder; an earwig 0.2 ran with EARWIG_STATE_DIR unset).
        write(&new.join("ca/earwig-ca-key.pem"), "NEWKEY", 0o600);
        write(&new.join("window.json"), "new", 0o600);
        let m = move_legacy(&old, &new);
        assert_eq!(m.moved, ["helpers"]);
        assert_eq!(m.kept, ["ca", "window.json"]);
        assert!(!m.removed_old);
        // Nothing lost: the old CA and prefs are where they were.
        assert_eq!(
            std::fs::read_to_string(old.join("ca/earwig-ca-key.pem")).unwrap(),
            "KEY"
        );
        assert_eq!(
            std::fs::read_to_string(old.join("window.json")).unwrap(),
            "{\"shell_proxy\":false}"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("ca/earwig-ca-key.pem")).unwrap(),
            "NEWKEY"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("window.json")).unwrap(),
            "new"
        );
        let line = m.line(&old, &new).unwrap();
        assert!(
            line.contains("kept in the old folder") && line.contains("ca, window.json"),
            "{line}"
        );
        let marker = std::fs::read_to_string(new.join(MOVED_MARKER)).unwrap();
        assert!(marker.contains("kept there (this folder has its own): ca, window.json"));
    }

    #[test]
    fn an_empty_new_folder_klug_made_is_filled() {
        let t = tmp("empty-new");
        let old = old_folder(&t);
        let new = t.0.join("klug/data/earwig");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
        let m = move_legacy(&old, &new);
        assert_eq!(m.moved.len(), 3);
        assert!(m.removed_old);
        // Tightened to 0700, as the CA's folder needs.
        assert_eq!(mode(&new), 0o700);
    }

    #[test]
    fn an_unwritable_new_folder_moves_nothing_and_loses_nothing() {
        let t = tmp("unwritable");
        let old = old_folder(&t);
        let parent = t.0.join("klug/data");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let new = parent.join("earwig");
        let m = move_legacy(&old, &new);
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(m.moved.is_empty());
        assert_eq!(m.failed.len(), 1, "{m:?}");
        assert!(old.join("ca/earwig-ca-key.pem").exists());
        assert!(old.join("window.json").exists());
    }

    #[test]
    fn the_folder_follows_klug_home_and_home() {
        let env = klug_paths::MapEnv::new().with_var("HOME", "/h");
        assert_eq!(
            data_dir_in(&env),
            PathBuf::from("/h/.klugutils/data/earwig")
        );
        let env = env.with_var("KLUG_HOME", "/k");
        assert_eq!(data_dir_in(&env), PathBuf::from("/k/data/earwig"));
        // No home at all: still a folder, in the temporary directory.
        let none = data_dir_in(&klug_paths::MapEnv::new());
        assert!(none.starts_with(std::env::temp_dir()), "{}", none.display());
    }
}
