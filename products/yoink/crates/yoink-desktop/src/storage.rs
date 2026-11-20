//! Filesystem-backed implementation of [`VaultReader`] + [`VaultWriter`].
//!
//! Atomic save: write to `vault.yoink.tmp`, fsync, rename over the
//! existing `vault.yoink`. The previous `vault.yoink` is rotated to
//! `vault.yoink.bak` so there's always one generation of rollback.

use crate::config::AppConfig;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use yoink_core::{
    Error, Result,
    storage::{VaultReader, VaultWriter},
};

#[derive(Debug, Clone)]
pub struct FilesystemStorage {
    pub vault: PathBuf,
    pub backup: PathBuf,
    pub data_dir: PathBuf,
}

impl FilesystemStorage {
    /// Resolve the vault location from `AppConfig` (if present) and OS defaults.
    pub fn discover() -> Result<Self> {
        let config = AppConfig::load_or_default()?;
        let default_data_dir = default_data_dir()?;
        let vault = config
            .vault_path
            .clone()
            .unwrap_or_else(|| default_data_dir.join("vault.yoink"));
        Ok(Self::from_vault_path(vault))
    }

    /// Build from any vault file path.
    pub fn from_vault_path(vault: PathBuf) -> Self {
        let data_dir = vault
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let backup = with_suffix(&vault, ".bak");
        Self {
            vault,
            backup,
            data_dir,
        }
    }

    /// Convenience for tests / temp dirs.
    pub fn with_data_dir(data_dir: PathBuf) -> Self {
        let vault = data_dir.join("vault.yoink");
        let backup = with_suffix(&vault, ".bak");
        Self {
            vault,
            backup,
            data_dir,
        }
    }

    pub fn ensure_data_dir(&self) -> Result<()> {
        if !self.data_dir.exists() {
            fs::create_dir_all(&self.data_dir)?;
        }
        Ok(())
    }
}

impl VaultReader for FilesystemStorage {
    fn exists(&self) -> bool {
        self.vault.exists()
    }

    fn load_bytes(&self) -> Result<Vec<u8>> {
        Ok(fs::read(&self.vault)?)
    }
}

impl VaultWriter for FilesystemStorage {
    fn save_bytes(&self, bytes: &[u8]) -> Result<()> {
        self.ensure_data_dir()?;
        // 1. Write the new blob to a temp file and fsync it. If this
        //    fails, the live vault hasn't been touched.
        let tmp = with_suffix(&self.vault, ".tmp");
        {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        // 2. Only now rotate the previous vault to .bak (best effort).
        if self.vault.exists() {
            let _ = fs::rename(&self.vault, &self.backup);
        }
        // 3. Rename the fully-written temp file into place.
        fs::rename(&tmp, &self.vault)?;
        // 4. Persist the directory entries themselves.
        if let Ok(dir) = fs::File::open(&self.data_dir) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

/// Default data directory: `~/.yoink/` (across platforms).
pub fn default_data_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| Error::Msg("$HOME not set".into()))?;
    Ok(PathBuf::from(home).join(".yoink"))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use yoink_core::{model::Vault, vault};

    #[test]
    fn save_rotates_backup() {
        let dir = TempDir::new().unwrap();
        let s = FilesystemStorage::with_data_dir(dir.path().to_path_buf());
        vault::save(&s, &Vault::new(), b"pw").unwrap();
        assert!(s.vault.exists());
        assert!(!s.backup.exists());
        vault::save(&s, &Vault::new(), b"pw").unwrap();
        assert!(s.vault.exists());
        assert!(s.backup.exists());
    }

    #[test]
    fn save_writes_atomically_no_tmp_left() {
        let dir = TempDir::new().unwrap();
        let s = FilesystemStorage::with_data_dir(dir.path().to_path_buf());
        vault::save(&s, &Vault::new(), b"pw").unwrap();
        let tmp = with_suffix(&s.vault, ".tmp");
        assert!(!tmp.exists());
    }
}
