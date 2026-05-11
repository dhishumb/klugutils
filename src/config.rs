use crate::{Error, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Unencrypted preferences stored outside the vault. Holds settings that are
/// needed *before* the vault is decrypted — chiefly, where the vault lives.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    /// Override for vault file location. If `None`, the OS default is used.
    pub vault_path: Option<PathBuf>,
}

impl AppConfig {
    pub fn config_path() -> Result<PathBuf> {
        let dirs = ProjectDirs::from("dev", "yoink", "yoink")
            .ok_or_else(|| Error::Msg("could not resolve config dir".into()))?;
        Ok(dirs.config_dir().join("config.toml"))
    }

    pub fn load_or_default() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        toml::from_str(&raw).map_err(|e| Error::Msg(format!("parse config.toml: {e}")))
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self).map_err(|e| Error::Msg(e.to_string()))?;
        fs::write(&path, raw)?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub vault: PathBuf,
    pub backup: PathBuf,
}

impl Paths {
    /// Resolve paths using `AppConfig` (if present) and the OS defaults.
    pub fn discover() -> Result<Self> {
        let config = AppConfig::load_or_default()?;
        let default_data_dir = Self::default_data_dir()?;
        let vault = config
            .vault_path
            .clone()
            .unwrap_or_else(|| default_data_dir.join("vault.yoink"));
        Ok(Self::from_vault_path(vault))
    }

    pub fn default_data_dir() -> Result<PathBuf> {
        let dirs = ProjectDirs::from("dev", "yoink", "yoink")
            .ok_or_else(|| Error::Msg("could not resolve data dir".into()))?;
        Ok(dirs.data_dir().to_path_buf())
    }

    /// Build a Paths from an arbitrary vault file path. Used when the user
    /// overrides the vault location.
    pub fn from_vault_path(vault: PathBuf) -> Self {
        let data_dir = vault
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let backup = with_suffix(&vault, ".bak");
        Self { data_dir, vault, backup }
    }

    pub fn with_data_dir(data_dir: PathBuf) -> Self {
        let vault = data_dir.join("vault.yoink");
        let backup = with_suffix(&vault, ".bak");
        Self { data_dir, vault, backup }
    }

    pub fn ensure_data_dir(&self) -> Result<()> {
        if !self.data_dir.exists() {
            fs::create_dir_all(&self.data_dir)?;
        }
        Ok(())
    }

    pub fn vault_exists(&self) -> bool {
        self.vault.exists()
    }

    pub fn tmp_for(&self, path: &Path) -> PathBuf {
        path.with_extension("tmp")
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}
