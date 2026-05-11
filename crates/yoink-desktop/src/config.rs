//! Unencrypted preferences stored outside the vault. Holds settings
//! that are needed *before* the vault is decrypted — chiefly, where
//! the vault file lives.

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use yoink_core::{Error, Result};
// (no further imports — Error/Result re-exported above)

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
