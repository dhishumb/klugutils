//! `config.toml` in the data folder: unencrypted preferences needed before
//! the vault is open (where it is). Written 0600.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use yoink_core::{Error, Result, fsutil};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Yoink 1.x: where `vault.yoink` was, when not in the data folder
    /// (`yoink adopt` wrote it). 2.0.0 reads it only to migrate that file,
    /// and drops it once migrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_path: Option<PathBuf>,
    /// 2.0.0: a `vault.db` used where it is (`yoink adopt --in-place`)
    /// instead of `<data dir>/vault.db`; its `vault.key` sits beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_path: Option<PathBuf>,
}

impl AppConfig {
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join("config.toml")
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let path = Self::path_in(dir);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&path)?;
        toml::from_str(&raw).map_err(|e| Error::Msg(format!("parse {}: {e}", path.display())))
    }

    /// Write it (0600), or remove the file when nothing is set.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = Self::path_in(dir);
        if *self == Self::default() {
            match std::fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        }
        fsutil::private_dir(dir)?;
        let raw = toml::to_string_pretty(self).map_err(|e| Error::Msg(e.to_string()))?;
        fsutil::write_private(&path, raw.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_1x_config_reads_and_an_empty_one_is_removed() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(
            AppConfig::path_in(t.path()),
            "vault_path = \"/x/vault.yoink\"\n",
        )
        .unwrap();
        let mut c = AppConfig::load(t.path()).unwrap();
        assert_eq!(c.vault_path.as_deref(), Some(Path::new("/x/vault.yoink")));
        c.vault_path = None;
        c.save(t.path()).unwrap();
        assert!(!AppConfig::path_in(t.path()).exists());
        c.db_path = Some("/y/vault.db".into());
        c.save(t.path()).unwrap();
        assert_eq!(AppConfig::load(t.path()).unwrap(), c);
    }
}
