//! Owner-only files (baseline §3): the data dir is 0700 and every file in
//! it 0600. Writes go through a temp file, fsync and a rename, so a crash
//! never leaves half a file where a whole one was.

use crate::Result;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `path` with `suffix` appended to its file name (`vault.db` + `.tmp`).
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Make `dir` (and its parents) 0700, or tighten an existing one to 0700.
pub fn private_dir(dir: &Path) -> Result<()> {
    if !dir.exists() {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(dir)?;
    }
    set_mode(dir, 0o700)
}

/// Tighten `path` to `mode` when it is looser or different.
pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let now = fs::metadata(path)?.permissions().mode() & 0o777;
        if now != mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

/// The data dir 0700 and every regular file directly in it 0600: what 1.x
/// left (0755 and 0644) tightened on every open. Symlinks and folders
/// inside are left alone.
pub fn harden(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    set_mode(dir, 0o700)?;
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_file() {
            set_mode(&e.path(), 0o600)?;
        }
    }
    Ok(())
}

/// Write `bytes` to `path` as 0600: a temp file beside it, synced, then
/// renamed over it, and the folder synced.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = with_suffix(path, ".tmp");
    let _ = fs::remove_file(&tmp);
    {
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    sync_dir(path);
    Ok(())
}

/// Copy `from` to `to` as 0600 through a temp file (`to` must not exist).
pub fn copy_private(from: &Path, to: &Path) -> Result<()> {
    let bytes = fs::read(from)?;
    write_private(to, &bytes)
}

/// Persist the folder entry of `path` (best effort).
pub fn sync_dir(path: &Path) {
    if let Some(dir) = path.parent()
        && let Ok(d) = fs::File::open(dir)
    {
        let _ = d.sync_all();
    }
}

/// Remove a SQLite file with its `-wal`, `-shm` and `-journal`, quietly.
pub fn remove_db_files(path: &Path) {
    for side in ["", "-wal", "-shm", "-journal"] {
        let _ = fs::remove_file(with_suffix(path, side));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn harden_tightens_what_1x_left() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("yoink");
        fs::create_dir(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        for f in ["vault.yoink", "vault.yoink.bak", "config.toml"] {
            fs::write(d.join(f), b"x").unwrap();
            fs::set_permissions(d.join(f), fs::Permissions::from_mode(0o644)).unwrap();
        }
        harden(&d).unwrap();
        assert_eq!(mode(&d), 0o700);
        for f in ["vault.yoink", "vault.yoink.bak", "config.toml"] {
            assert_eq!(mode(&d.join(f)), 0o600, "{f}");
        }
    }

    #[test]
    fn write_private_is_0600_and_leaves_no_temp() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.key");
        write_private(&p, b"one").unwrap();
        write_private(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(mode(&p), 0o600);
        assert!(!with_suffix(&p, ".tmp").exists());
    }
}
