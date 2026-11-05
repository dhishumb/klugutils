//! Owner-only files. What tatami keeps (the layout with window titles,
//! the config, the log, the socket) describes the user's windows, so its
//! directories are 0700 and its files 0600. New ones are made that way;
//! `tighten` brings older installs and files others created (launchd makes
//! the log 0644) into line at start.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// `create_dir_all` with every directory it makes 0700.
pub fn create_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Write a whole file, 0600 whether it is new or was there.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)
}

/// Directories under `root` (itself included) to 0700, files to owner
/// bits only. Symlinks are left alone, and not followed: a config dir
/// linked into a dotfiles checkout is the user's, not ours.
pub fn tighten(root: &Path) {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return;
    };
    let mode = meta.permissions().mode() & 0o7777;
    if meta.is_dir() {
        if mode != 0o700 {
            let _ = fs::set_permissions(root, fs::Permissions::from_mode(0o700));
        }
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        for e in entries.flatten() {
            tighten(&e.path());
        }
    } else if meta.is_file() && mode & 0o077 != 0 {
        let _ = fs::set_permissions(root, fs::Permissions::from_mode(mode & 0o700));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn mode(p: &Path) -> u32 {
        fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("tatami-private-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn new_dirs_and_files_are_owner_only() {
        let root = scratch("new");
        let deep = root.join("a/b");
        create_dir(&deep).unwrap();
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("a")), 0o700);
        assert_eq!(mode(&deep), 0o700);
        let f = deep.join("f");
        fs::write(&f, "old").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        write(&f, b"new").unwrap();
        assert_eq!(mode(&f), 0o600, "rewriting a 0644 file tightens it");
        assert_eq!(fs::read(&f).unwrap(), b"new");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tighten_walks_the_tree_and_leaves_links_alone() {
        let root = scratch("old");
        let outside = scratch("outside");
        fs::create_dir_all(root.join("log")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("log/tatamid.log"), "x").unwrap();
        fs::write(root.join("run.sh"), "x").unwrap();
        fs::write(outside.join("theirs"), "x").unwrap();
        for (p, m) in [
            (root.clone(), 0o755),
            (root.join("log"), 0o755),
            (root.join("log/tatamid.log"), 0o644),
            (root.join("run.sh"), 0o755),
            (outside.clone(), 0o755),
            (outside.join("theirs"), 0o644),
        ] {
            fs::set_permissions(&p, fs::Permissions::from_mode(m)).unwrap();
        }
        symlink(&outside, root.join("linked")).unwrap();
        tighten(&root);
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("log")), 0o700);
        assert_eq!(mode(&root.join("log/tatamid.log")), 0o600);
        assert_eq!(mode(&root.join("run.sh")), 0o700, "the owner keeps x");
        assert_eq!(mode(&outside), 0o755, "a link is not followed");
        assert_eq!(mode(&outside.join("theirs")), 0o644);
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }
}
