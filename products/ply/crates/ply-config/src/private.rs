//! Owner-only modes for what ply keeps on disk. The state file holds every
//! pane's scrollback, the AI history holds what was asked of it, and a
//! checkpoint copies both: none of it is for other users of the machine.
//! Directories are 0700 and files 0600; [`tighten_all`] puts back what an
//! older build (or a hand-made `config.toml.bak`) left readable.
//!
//! Not `umask(077)`: plyd's shells would inherit it, and every file the
//! user made in a pane would come out 0600 too.

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// `create_dir_all`, then 0700 on `dir` itself.
pub fn create_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    strip_others(dir);
    Ok(())
}

/// Write `bytes` to `path` as a 0600 file (an existing one is tightened
/// too), creating its directory 0700 if need be.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        create_dir(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // `mode` only applies when the file is created.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes.as_ref())
}

/// Open `path` for appending, as a 0600 file in a 0700 directory.
pub fn append(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(dir) = path.parent() {
        create_dir(dir)?;
    }
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(f)
}

/// Open `path` for reading and writing in place (created empty if
/// missing, never truncated), as a 0600 file in a 0700 directory: a
/// small file several processes share under a lock.
pub fn open_rw(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(dir) = path.parent() {
        create_dir(dir)?;
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(f)
}

/// Clear the group and other bits on everything under `root`, `root`
/// included. Symlinks are left alone and never followed: a config.toml
/// linked from a dotfiles repo is that repo's business.
pub fn tighten(root: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(root) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    strip_others(root);
    if meta.is_dir()
        && let Ok(entries) = std::fs::read_dir(root)
    {
        for e in entries.flatten() {
            tighten(&e.path());
        }
    }
}

/// Every directory ply writes its own data to, for this environment.
pub fn dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    // Ply's folder: ~/.klugutils/data/ply once migrated (its `~/.ply`
    // symlink is left alone by `tighten`), else ~/.ply.
    if let Some(home) = crate::paths::home() {
        out.push(home);
    }
    if let Some(d) = std::env::var_os("PLY_STATE_DIR") {
        out.push(PathBuf::from(d));
    }
    for var in ["XDG_DATA_HOME", "XDG_CONFIG_HOME"] {
        if let Some(d) = std::env::var_os(var) {
            out.push(Path::new(&d).join("ply"));
        }
    }
    out
}

/// [`tighten`] each of [`dirs`]. Cheap: a few dozen entries.
pub fn tighten_all() {
    for d in dirs() {
        tighten(&d);
    }
}

fn strip_others(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            let _ = std::fs::set_permissions(
                path,
                std::fs::Permissions::from_mode(mode & !0o077 & 0o7777),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn everything_under_the_dir_ends_up_owner_only() {
        let root = std::env::temp_dir().join(format!("ply-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // What an older build left behind: 0755 dirs, 0644 files, an
        // executable script, and a link out to somewhere else.
        std::fs::create_dir_all(root.join("checkpoints/old")).unwrap();
        std::fs::write(root.join("state.redb"), "x").unwrap();
        std::fs::write(root.join("checkpoints/old/state.redb"), "x").unwrap();
        std::fs::write(root.join("hook.sh"), "#!/bin/sh\n").unwrap();
        let outside = root.with_extension("outside");
        std::fs::write(&outside, "x").unwrap();
        for (p, m) in [
            (root.clone(), 0o755),
            (root.join("checkpoints"), 0o755),
            (root.join("checkpoints/old"), 0o755),
            (root.join("state.redb"), 0o644),
            (root.join("checkpoints/old/state.redb"), 0o644),
            (root.join("hook.sh"), 0o755),
            (outside.clone(), 0o644),
        ] {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(m)).unwrap();
        }
        std::os::unix::fs::symlink(&outside, root.join("config.toml")).unwrap();

        tighten(&root);
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("checkpoints/old")), 0o700);
        assert_eq!(mode(&root.join("state.redb")), 0o600);
        assert_eq!(mode(&root.join("checkpoints/old/state.redb")), 0o600);
        assert_eq!(mode(&root.join("hook.sh")), 0o700, "keeps the owner's x");
        assert_eq!(mode(&outside), 0o644, "followed a symlink out");

        // New files and dirs come out owner-only, and so does an
        // existing file that is rewritten.
        write(&root.join("run/keymap.txt"), "k").unwrap();
        assert_eq!(mode(&root.join("run")), 0o700);
        assert_eq!(mode(&root.join("run/keymap.txt")), 0o600);
        write(&root.join("last_session"), "a").unwrap();
        std::fs::set_permissions(
            root.join("last_session"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        write(&root.join("last_session"), "b").unwrap();
        assert_eq!(mode(&root.join("last_session")), 0o600);
        drop(append(&root.join("ai_history/s.jsonl")).unwrap());
        assert_eq!(mode(&root.join("ai_history/s.jsonl")), 0o600);
        // A shared file opened in place keeps what it holds.
        write(&root.join("open_windows"), "1 a\n").unwrap();
        std::fs::set_permissions(
            root.join("open_windows"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        drop(open_rw(&root.join("open_windows")).unwrap());
        assert_eq!(mode(&root.join("open_windows")), 0o600);
        assert_eq!(
            std::fs::read_to_string(root.join("open_windows")).unwrap(),
            "1 a\n"
        );
        drop(open_rw(&root.join("run2/attach.lock")).unwrap());
        assert_eq!(mode(&root.join("run2")), 0o700);
        assert_eq!(mode(&root.join("run2/attach.lock")), 0o600);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&outside);
    }
}
