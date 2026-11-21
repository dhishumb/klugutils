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

/// Default data directory: `~/.klugutils/data/yoink/` once that folder
/// exists (`$KLUG_HOME/data/yoink` when set), else `~/.yoink/` (across
/// platforms). klug-paths holds the rule for every klugutils product.
pub fn default_data_dir() -> Result<PathBuf> {
    default_data_dir_in(&klug_paths::System)
}

/// [`default_data_dir`] with the environment given.
pub fn default_data_dir_in(env: &dyn klug_paths::Env) -> Result<PathBuf> {
    klug_paths::data_dir_in(env, klug_paths::Product::Yoink)
        .ok_or_else(|| Error::Msg("$HOME not set".into()))
}

/// What `yoink path` checks without asking for the password: that `path`
/// is a file starting with the vault's magic bytes.
pub fn check_vault_file(path: &Path) -> Result<()> {
    use std::io::Read;
    if !path.exists() {
        return Err(Error::Msg(format!("no file at {}", path.display())));
    }
    if path.is_dir() {
        return Err(Error::Msg(
            "path points to a directory, not a vault file".into(),
        ));
    }
    let mut header = [0u8; 8];
    let mut f = fs::File::open(path)?;
    f.read_exact(&mut header).map_err(|_| Error::BadFormat)?;
    if &header != yoink_core::crypto::MAGIC {
        return Err(Error::Msg(
            "file is not a yoink vault (wrong magic bytes)".into(),
        ));
    }
    Ok(())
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
    fn the_data_dir_is_the_new_folder_once_it_exists() {
        use klug_paths::MapEnv;
        let home = TempDir::new().unwrap();
        let env = MapEnv::new().with_var("HOME", home.path());
        assert_eq!(
            default_data_dir_in(&env).unwrap(),
            home.path().join(".yoink")
        );
        let new = home.path().join(".klugutils/data/yoink");
        fs::create_dir_all(&new).unwrap();
        assert_eq!(default_data_dir_in(&env).unwrap(), new);
        // KLUG_HOME moves the root; without its data/yoink, ~/.yoink.
        let root = home.path().join("kh");
        let moved = env.clone().with_var("KLUG_HOME", &root);
        assert_eq!(
            default_data_dir_in(&moved).unwrap(),
            home.path().join(".yoink")
        );
        fs::create_dir_all(root.join("data/yoink")).unwrap();
        assert_eq!(
            default_data_dir_in(&moved).unwrap(),
            root.join("data/yoink")
        );
        assert!(default_data_dir_in(&MapEnv::new()).is_err());
    }

    #[test]
    fn check_vault_file_reads_only_the_header() {
        let dir = TempDir::new().unwrap();
        let s = FilesystemStorage::with_data_dir(dir.path().to_path_buf());
        assert!(check_vault_file(&s.vault).is_err());
        vault::save(&s, &Vault::new(), b"pw").unwrap();
        check_vault_file(&s.vault).unwrap();
        fs::write(&s.vault, b"not a vault at all").unwrap();
        assert!(check_vault_file(&s.vault).is_err());
        assert!(check_vault_file(dir.path()).is_err());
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
