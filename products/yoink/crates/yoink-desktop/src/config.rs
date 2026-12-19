//! `config.toml` in the data folder: unencrypted preferences needed before
//! the vault is open (where it is, whose replica it is, whom `yoink serve`
//! serves). Written 0600, every option listed: those set as values, the
//! rest as commented lines with their defaults ([`TEMPLATE_HEAD`]).
//!
//! Only the commands that own a key rewrite it: `adopt` (`db_path`),
//! `migrate` (drops `vault_path`, `db_path`), `replica join` and `replica
//! leave` (`replica_of`); `yoink init` writes the commented file when there
//! is none. The `[serve]` options are the user's to write.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use yoink_core::{Error, Result, fsutil};

/// `yoink serve`'s port when `[serve] port` is not set.
pub const DEFAULT_PORT: u16 = 22863;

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
    /// This machine is a read-only replica of the vault `yoink serve`
    /// serves on this tailnet host (`host` or `host:port`). Set by `yoink
    /// replica join`, dropped by `yoink replica leave`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replica_of: Option<String>,
    #[serde(default)]
    pub serve: ServeConfig,
}

/// `[serve]`: what `yoink serve` (on the master) hands out, and to whom.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeConfig {
    /// Tailnet devices (MagicDNS machine names, or their 100.x addresses)
    /// that may pull the vault. Empty serves nobody.
    #[serde(default)]
    pub devices: Vec<String>,
    /// The port, on the Tailscale address only. `None`: [`DEFAULT_PORT`].
    #[serde(default)]
    pub port: Option<u16>,
}

impl ServeConfig {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_PORT)
    }
}

/// The top of every `config.toml` Yoink writes.
pub const TEMPLATE_HEAD: &str = "\
# Yoink's config. Every option is listed; a commented line shows its default.
# Only `yoink adopt`, `yoink migrate` and `yoink replica join|leave` rewrite
# this file (they keep the values below and this layout); the [serve]
# options are yours to set.
";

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

    /// The file's text: each option set as a value, each other one as a
    /// commented line with its default.
    pub fn render(&self) -> String {
        let s = |v: &str| toml::Value::String(v.to_string()).to_string();
        let p = |v: &Path| s(&v.display().to_string());
        let mut out = String::from(TEMPLATE_HEAD);
        if let Some(v) = &self.vault_path {
            out += &format!(
                "\n# Yoink 1.x's vault, still to migrate (yoink migrate).\nvault_path = {}\n",
                p(v)
            );
        }
        out +=
            "\n# A vault.db used where it is (yoink adopt --in-place); vault.key sits beside it.\n";
        out += &match &self.db_path {
            Some(v) => format!("db_path = {}\n", p(v)),
            None => "# db_path = \"<data folder>/vault.db\"\n".into(),
        };
        out += "\n# This machine is a read-only replica of the vault on this tailnet host\n\
                # (host or host:port; set by yoink replica join, dropped by yoink replica leave).\n";
        out += &match &self.replica_of {
            Some(v) => format!("replica_of = {}\n", s(v)),
            None => "# replica_of = \"\"\n".into(),
        };
        out += "\n[serve]\n\
                # Tailnet devices (MagicDNS machine names or their 100.x addresses) that\n\
                # yoink serve hands the vault to. Empty serves nobody.\n";
        out += &if self.serve.devices.is_empty() {
            "# devices = []\n".to_string()
        } else {
            let list: Vec<String> = self.serve.devices.iter().map(|d| s(d)).collect();
            format!("devices = [{}]\n", list.join(", "))
        };
        out += "# The port yoink serve listens on, on this machine's Tailscale address only.\n";
        out += &match self.serve.port {
            Some(v) => format!("port = {v}\n"),
            None => format!("# port = {DEFAULT_PORT}\n"),
        };
        out
    }

    /// Write it (0600), with every option listed.
    pub fn save(&self, dir: &Path) -> Result<()> {
        fsutil::private_dir(dir)?;
        fsutil::write_private(&Self::path_in(dir), self.render().as_bytes())
    }

    /// Write the commented file when there is none (`yoink init`).
    pub fn write_template_if_missing(dir: &Path) -> Result<()> {
        if Self::path_in(dir).exists() {
            return Ok(());
        }
        Self::default().save(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_1x_config_reads_and_an_empty_one_is_the_template() {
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
        let raw = std::fs::read_to_string(AppConfig::path_in(t.path())).unwrap();
        assert!(!raw.contains("vault_path"), "{raw}");
        assert_eq!(AppConfig::load(t.path()).unwrap(), AppConfig::default());
        c.db_path = Some("/y/vault.db".into());
        c.save(t.path()).unwrap();
        assert_eq!(AppConfig::load(t.path()).unwrap(), c);
    }

    #[test]
    fn every_option_is_listed_with_its_default_and_values_round_trip() {
        let t = tempfile::tempdir().unwrap();
        AppConfig::write_template_if_missing(t.path()).unwrap();
        let raw = std::fs::read_to_string(AppConfig::path_in(t.path())).unwrap();
        for line in [
            "# db_path = ",
            "# replica_of = \"\"",
            "[serve]",
            "# devices = []",
            &format!("# port = {DEFAULT_PORT}"),
        ] {
            assert!(raw.contains(line), "{line} missing from\n{raw}");
        }
        assert_eq!(AppConfig::load(t.path()).unwrap(), AppConfig::default());
        let c = AppConfig {
            replica_of: Some("megabox".into()),
            serve: ServeConfig {
                devices: vec!["laptop".into(), "100.64.0.7".into()],
                port: Some(4000),
            },
            ..AppConfig::default()
        };
        c.save(t.path()).unwrap();
        assert_eq!(AppConfig::load(t.path()).unwrap(), c);
        let raw = std::fs::read_to_string(AppConfig::path_in(t.path())).unwrap();
        assert!(raw.contains("replica_of = \"megabox\""), "{raw}");
        assert!(
            raw.contains("devices = [\"laptop\", \"100.64.0.7\"]"),
            "{raw}"
        );
        // An existing file is never replaced by the template.
        AppConfig::write_template_if_missing(t.path()).unwrap();
        assert_eq!(AppConfig::load(t.path()).unwrap(), c);
        // A misspelt option serves nobody (an unknown key is ignored, as
        // before).
        std::fs::write(AppConfig::path_in(t.path()), "[serve]\ndevice = [\"x\"]\n").unwrap();
        assert!(AppConfig::load(t.path()).unwrap().serve.devices.is_empty());
    }
}
