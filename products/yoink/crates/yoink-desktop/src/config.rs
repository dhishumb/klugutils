//! Unencrypted preferences stored outside the vault. Holds settings
//! that are needed *before* the vault is decrypted — chiefly, where
//! the vault file lives.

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
    /// `config.toml` in the data folder: `~/.klugutils/data/yoink/` once
    /// it exists, else `~/.yoink/` (`storage::default_data_dir`).
    pub fn config_path() -> Result<PathBuf> {
        Ok(crate::storage::default_data_dir()?.join("config.toml"))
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
