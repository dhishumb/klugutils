//! `pluck store backup LABEL` (3.17.1): the installer's copy of the data
//! files before an upgrade swaps the binary (the safe-upgrade rule of
//! docs/plans/security-baseline.md, section 2).
//!
//! `<data dir>/backup/<label>/` (0700) holds every data file as it is on
//! disk (0600): `items.json`, `notes.json`, `secrets.json`,
//! `artifactory.json`, `blobs/`, and the sealed key (`db-key.age` with
//! its recipient). They are already encrypted under the store key; a
//! legacy plaintext data file (none since 2.x, but the format allows
//! one) is encrypted with the key on the way in, so the backup never
//! holds plaintext. Each encrypted file is decrypted once with the key to
//! prove the copy opens (`unreadable` counts the ones that did not). The
//! Secret values stay in the Keychain, which an upgrade does not touch.
//! The newest `KEPT` backups are kept; older ones are deleted.
//!
//! Written to `.<label>.tmp` first and renamed, so a half-made backup is
//! never mistaken for one. Works with the daemon running: it writes each
//! file by rename, so a read sees a whole file.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::crypto;

/// Under the data dir.
pub const DIR: &str = "backup";
/// How many backups are kept.
pub const KEPT: usize = 2;
/// Copied as they are, beside the data files.
const SEALED: &[&str] = &[
    crate::recovery::BLOB_FILE,
    crate::recovery::BLOB_RECIPIENT_FILE,
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub dir: String,
    /// Data files and image blobs copied.
    pub files: usize,
    pub blobs: usize,
    /// Plaintext data files encrypted on the way in.
    pub encrypted: usize,
    /// Encrypted files the key did not open (copied as they were).
    pub unreadable: usize,
    /// Older backups deleted (beyond `KEPT`).
    pub pruned: Vec<String>,
}

/// A label is a plain name: letters, digits, `.`, `-`, `_`; not starting
/// with `.` (`pre-3.17.1`).
pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 64
        && !label.starts_with('.')
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// One data file into `to`: encrypted as it is (proved with `key`), a
/// plaintext one encrypted with `key`.
fn copy_data(from: &Path, to: &Path, key: &[u8; 32], r: &mut Report) -> Result<(), String> {
    let bytes = std::fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let out = if crypto::has_magic(&bytes) {
        if crypto::decrypt_with(key, &bytes).is_none() {
            r.unreadable += 1;
        }
        bytes
    } else {
        r.encrypted += 1;
        crypto::encrypt_with(key, &bytes).ok_or("could not encrypt a plaintext file")?
    };
    write_private(to, &out).map_err(|e| format!("{}: {e}", to.display()))
}

/// Back `dir`'s data files up into `dir/backup/<label>/` (module docs).
pub fn take(dir: &Path, label: &str, key: &[u8; 32]) -> Result<Report, String> {
    if !valid_label(label) {
        return Err(format!(
            "{label:?} is not a backup name (letters, digits, '.', '-', '_')"
        ));
    }
    let root = dir.join(DIR);
    crate::paths::create_private_dir(&root);
    let dest = root.join(label);
    let tmp = root.join(format!(".{label}.tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    crate::paths::create_private_dir(&tmp);
    let mut r = Report {
        dir: dest.display().to_string(),
        files: 0,
        blobs: 0,
        encrypted: 0,
        unreadable: 0,
        pruned: Vec::new(),
    };
    let fill = |r: &mut Report| -> Result<(), String> {
        for name in crypto::PROBE_FILES {
            let from = dir.join(name);
            if from.is_file() {
                copy_data(&from, &tmp.join(name), key, r)?;
                r.files += 1;
            }
        }
        for name in SEALED {
            let from = dir.join(name);
            if from.is_file() {
                let b = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
                write_private(&tmp.join(name), &b).map_err(|e| format!("{name}: {e}"))?;
                r.files += 1;
            }
        }
        let blobs = dir.join(crate::paths::BLOBS_DIR);
        if let Ok(rd) = std::fs::read_dir(&blobs) {
            let to = tmp.join(crate::paths::BLOBS_DIR);
            crate::paths::create_private_dir(&to);
            let mut names: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect();
            names.sort();
            for p in names {
                let Some(n) = p.file_name() else { continue };
                copy_data(&p, &to.join(n), key, r)?;
                r.blobs += 1;
            }
        }
        Ok(())
    };
    if let Err(e) = fill(&mut r) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    // The same label again (an install re-run): the new copy replaces it.
    let old = root.join(format!(".{label}.old"));
    let _ = std::fs::remove_dir_all(&old);
    if dest.exists() {
        std::fs::rename(&dest, &old).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::rename(&old, &dest);
        return Err(format!("{}: {e}", dest.display()));
    }
    let _ = std::fs::remove_dir_all(&old);
    r.pruned = prune(&root, label);
    Ok(r)
}

/// Delete all but the newest `KEPT` backups (by modification time; never
/// `keep`). The names deleted.
fn prune(root: &Path, keep: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut all: Vec<(std::time::SystemTime, String, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let t = e.metadata().and_then(|m| m.modified()).ok()?;
            Some((t, name, e.path()))
        })
        .collect();
    // Newest first; the one just written always stays.
    all.sort_by(|a, b| (b.1 == keep).cmp(&(a.1 == keep)).then(b.0.cmp(&a.0)));
    let mut gone = Vec::new();
    for (_, name, path) in all.into_iter().skip(KEPT) {
        if std::fs::remove_dir_all(&path).is_ok() {
            gone.push(name);
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: [u8; 32] = [3u8; 32];

    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn data(name: &str) -> PathBuf {
        let d = crate::paths::test_dir(name);
        std::fs::write(
            d.join("items.json"),
            crypto::encrypt_with(&K, b"[1]").unwrap(),
        )
        .unwrap();
        // A legacy plaintext file: encrypted on the way into the backup.
        std::fs::write(d.join("notes.json"), b"[\"fake note\"]").unwrap();
        std::fs::write(d.join("db-key.age"), b"age blob").unwrap();
        std::fs::create_dir_all(d.join("blobs")).unwrap();
        std::fs::write(
            d.join("blobs/1.png"),
            crypto::encrypt_with(&K, b"png").unwrap(),
        )
        .unwrap();
        std::fs::write(d.join("config.json"), b"{}").unwrap();
        d
    }

    #[test]
    fn a_backup_holds_every_data_file_encrypted_owner_only() {
        let d = data("bk-take");
        let r = take(&d, "pre-3.17.1", &K).unwrap();
        let b = d.join("backup/pre-3.17.1");
        assert_eq!(r.dir, b.display().to_string());
        assert_eq!((r.files, r.blobs, r.encrypted, r.unreadable), (3, 1, 1, 0));
        assert_eq!(mode(&d.join("backup")), 0o700);
        assert_eq!(mode(&b), 0o700);
        for f in ["items.json", "notes.json", "db-key.age", "blobs/1.png"] {
            assert_eq!(mode(&b.join(f)), 0o600, "{f}");
        }
        assert!(!b.join("config.json").exists(), "settings are not data");
        // Nothing in it is plaintext; each data file opens with the key.
        let notes = std::fs::read(b.join("notes.json")).unwrap();
        assert!(crypto::has_magic(&notes));
        assert_eq!(
            crypto::decrypt_with(&K, &notes).unwrap(),
            b"[\"fake note\"]"
        );
        assert_eq!(
            std::fs::read(b.join("items.json")).unwrap(),
            std::fs::read(d.join("items.json")).unwrap(),
            "an encrypted file is copied as it is"
        );
        // The original is left as it was.
        assert_eq!(
            std::fs::read(d.join("notes.json")).unwrap(),
            b"[\"fake note\"]"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_the_key_does_not_open_is_counted_and_the_newest_two_are_kept() {
        let d = data("bk-prune");
        assert_eq!(take(&d, "pre-1", &[9u8; 32]).unwrap().unreadable, 2);
        for (i, l) in ["pre-2", "pre-3"].iter().enumerate() {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let r = take(&d, l, &K).unwrap();
            assert_eq!(r.pruned.len(), i, "{l}: {:?}", r.pruned);
        }
        let mut left: Vec<String> = std::fs::read_dir(d.join("backup"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["pre-2", "pre-3"]);
        // The same label again replaces it, and stays.
        let r = take(&d, "pre-2", &K).unwrap();
        assert!(r.pruned.is_empty(), "{:?}", r.pruned);
        assert!(d.join("backup/pre-2/items.json").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_plain_names_are_labels() {
        for ok in ["pre-3.17.1", "a", "pre_3"] {
            assert!(valid_label(ok), "{ok}");
        }
        for bad in ["", ".x", "../x", "a/b", "a b", &"x".repeat(65)] {
            assert!(!valid_label(bad), "{bad}");
        }
        let d = crate::paths::test_dir("bk-label");
        assert!(take(&d, "../escape", &K).is_err());
        assert!(
            !d.join("backup").exists() || std::fs::read_dir(d.join("backup")).unwrap().count() == 0
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
