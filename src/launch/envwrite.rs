//! The `.env` handed to an app: written for the run, the original kept
//! beside it, put back afterwards.

use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub use crate::db::Backup;

/// The name an existing `.env` is moved to.
pub fn backup_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| ".env".into());
    target.with_file_name(format!("{name}.issei.bak"))
}

/// Move an existing `target` aside (overwriting a stale backup) and
/// write `text` in its place with mode 0600.
pub fn write_with_backup(target: &Path, text: &str) -> std::io::Result<Backup> {
    let backup = if target.exists() {
        let b = backup_path(target);
        std::fs::rename(target, &b)?;
        Some(b)
    } else {
        None
    };
    if let Some(dir) = target.parent()
        && !dir.exists()
    {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(target)?;
    f.write_all(text.as_bytes())?;
    Ok(Backup {
        target: target.to_path_buf(),
        backup,
    })
}

/// Put the original back: rename the backup over the target, or delete
/// the target when there was no original. Idempotent.
pub fn restore(b: &Backup) -> std::io::Result<()> {
    match &b.backup {
        Some(bak) if bak.exists() => std::fs::rename(bak, &b.target),
        Some(_) => Ok(()), // already restored
        None => match std::fs::remove_file(&b.target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    }
}

/// Restore every backup of every run that never ended, and close those
/// runs. Returns `(restored, errors)`.
pub fn restore_open_runs(db: &crate::db::Db) -> anyhow::Result<(usize, Vec<String>)> {
    let mut restored = 0;
    let mut errors = Vec::new();
    for run in db.runs_open()? {
        for b in &run.backups {
            match restore(b) {
                Ok(()) => restored += 1,
                Err(e) => errors.push(format!("{}: {e}", b.target.display())),
            }
        }
        db.run_end(run.run_id, "restored after crash")?;
    }
    Ok((restored, errors))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn backs_up_writes_and_restores_byte_for_byte() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join(".env");
        std::fs::write(&target, "ORIGINAL=1\n").unwrap();
        let b = write_with_backup(&target, "NEW=2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "NEW=2\n");
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_to_string(b.backup.as_ref().unwrap()).unwrap(),
            "ORIGINAL=1\n"
        );
        restore(&b).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
        assert!(!backup_path(&target).exists());
        restore(&b).unwrap(); // idempotent
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
    }

    #[test]
    fn no_original_means_delete_on_restore() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("sub/.env");
        let b = write_with_backup(&target, "A=1\n").unwrap();
        assert!(b.backup.is_none());
        assert!(target.exists());
        restore(&b).unwrap();
        assert!(!target.exists());
        restore(&b).unwrap();
    }
}
