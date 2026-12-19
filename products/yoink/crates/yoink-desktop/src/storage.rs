//! Where the vault is: the data folder (`$YOINK_DIR`, else
//! `~/.klugutils/data/yoink`, whether or not it exists; never the old
//! `~/.yoink`, which [`unmigrated_line`] names when it was never moved),
//! `vault.db`
//! and `vault.key` in it (or where `config.toml`'s `db_path` says), the
//! keystore account it is filed under, and a 1.x `vault.yoink` still to
//! migrate.

use crate::config::AppConfig;
use std::path::{Path, PathBuf};
use yoink_core::key::{self, Keyring, Keystore};
use yoink_core::{Error, Result, store};

pub const DB_FILE: &str = "vault.db";
pub const KEY_FILE: &str = "vault.key";
pub const LEGACY_FILE: &str = "vault.yoink";

#[derive(Debug, Clone)]
pub struct Layout {
    /// The data folder: config.toml, and the account the key is filed by.
    pub dir: PathBuf,
    pub config: AppConfig,
    pub db: PathBuf,
    pub key_file: PathBuf,
    pub keyring: Keyring,
}

/// What is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No vault, 1.x or 2.0.
    Empty,
    /// Only a 1.x vault: `yoink migrate`.
    Legacy(PathBuf),
    /// `vault.db`.
    Ready,
}

impl Layout {
    pub fn discover() -> Result<Layout> {
        Self::discover_in(&klug_paths::System)
    }

    pub fn discover_in(env: &dyn klug_paths::Env) -> Result<Layout> {
        let dir = default_data_dir_in(env)?;
        Self::at_in(env, dir)
    }

    /// The layout of the data folder `dir`.
    pub fn at_in(env: &dyn klug_paths::Env, dir: PathBuf) -> Result<Layout> {
        let config = AppConfig::load(&dir)?;
        let db = config.db_path.clone().unwrap_or_else(|| dir.join(DB_FILE));
        let key_file = db
            .parent()
            .map(|p| p.join(KEY_FILE))
            .unwrap_or_else(|| PathBuf::from(KEY_FILE));
        let account = key::account_for_in(env, &dir);
        let keyring = Keyring {
            store: Keystore::for_account(&account)?,
            account,
        };
        Ok(Layout {
            dir,
            config,
            db,
            key_file,
            keyring,
        })
    }

    /// The folder `vault.db`, `vault.key` and `db-key.age` are in.
    pub fn store_dir(&self) -> PathBuf {
        self.db
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.dir.clone())
    }

    /// The 1.x vault this folder still has: `config.toml`'s `vault_path`,
    /// else `<data dir>/vault.yoink`, when that file exists.
    pub fn legacy(&self) -> Option<PathBuf> {
        let p = self
            .config
            .vault_path
            .clone()
            .unwrap_or_else(|| self.dir.join(LEGACY_FILE));
        p.is_file().then_some(p)
    }

    pub fn state(&self) -> State {
        if self.db.exists() {
            State::Ready
        } else if let Some(l) = self.legacy() {
            State::Legacy(l)
        } else {
            State::Empty
        }
    }

    /// The master this machine is a read-only replica of (`replica_of`).
    pub fn replica_of(&self) -> Option<&str> {
        self.config
            .replica_of
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
    }

    /// Ok on a vault of its own; on a replica, the one line saying edits
    /// happen on the master (exit 2), before anything is opened or asked.
    pub fn refuse_if_replica(&self, what: &str) -> Result<()> {
        match self.replica_of() {
            Some(host) => Err(Error::Usage(replica_refusal(host, what))),
            None => Ok(()),
        }
    }

    /// Ok when there is a 2.0 vault; else what to do, as an error with
    /// the right exit code (1 none, 3 a 1.x vault to migrate).
    pub fn require_vault(&self) -> Result<()> {
        match self.state() {
            State::Ready => Ok(()),
            State::Legacy(p) => Err(Error::Locked(format!(
                "the vault at {} is Yoink 1.x's; run in a terminal: yoink migrate (it asks the master password twice)",
                p.display()
            ))),
            State::Empty => Err(Error::Missing(format!(
                "no vault at {}; yoink init makes one (or yoink adopt <vault.db>)",
                self.db.display()
            ))),
        }
    }
}

/// The line a replica answers an edit with (CLI and TUI): `what` is the
/// thing refused (`add`, `this edit`).
pub fn replica_refusal(host: &str, what: &str) -> String {
    let name = host.split(':').next().unwrap_or(host);
    format!(
        "{what} refused: this machine is a read-only replica of {name}; edits happen on {name} (ssh {name} yoink), and reach this copy at the next pull"
    )
}

/// `$YOINK_DIR`, else `~/.klugutils/data/yoink/` (`$KLUG_HOME/data/yoink`
/// when set), whether or not it exists.
pub fn default_data_dir() -> Result<PathBuf> {
    default_data_dir_in(&klug_paths::System)
}

/// [`default_data_dir`] with the environment given.
pub fn default_data_dir_in(env: &dyn klug_paths::Env) -> Result<PathBuf> {
    if let Some(d) = env.var_os(key::DIR_VAR).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    klug_paths::data_dir_in(env, klug_paths::Product::Yoink)
        .ok_or_else(|| Error::Msg("$HOME not set".into()))
}

/// The one line yoink prints at start when its vault was never moved:
/// `~/.yoink` still holds it and `~/.klugutils/data/yoink` does not exist.
/// `None` with `$YOINK_DIR` set. Yoink carries on with the new folder;
/// nothing is moved.
pub fn unmigrated_line() -> Option<String> {
    unmigrated_line_in(&klug_paths::System)
}

/// [`unmigrated_line`] with the environment given.
pub fn unmigrated_line_in(env: &dyn klug_paths::Env) -> Option<String> {
    if env.var_os(key::DIR_VAR).is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let old = klug_paths::unmigrated_in(env, klug_paths::Product::Yoink)?;
    Some(format!(
        "yoink: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
        old.display()
    ))
}

/// What `yoink path` checks without a key: that `path` is a 2.0 vault
/// (an encrypted database) or a 1.x one (its magic bytes).
pub fn check_vault_file(path: &Path) -> Result<()> {
    match store::file_kind(path)? {
        store::FileKind::Opaque | store::FileKind::LegacyVault => Ok(()),
        store::FileKind::Missing => Err(Error::Missing(format!("no file at {}", path.display()))),
        _ => Err(Error::Msg(format!(
            "{} is not a yoink vault",
            path.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_paths::MapEnv;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn the_data_dir_is_yoink_dir_then_the_new_folder_never_the_old() {
        let home = TempDir::new().unwrap();
        let env = MapEnv::new().with_var("HOME", home.path());
        let new = home.path().join(".klugutils/data/yoink");
        let old = home.path().join(".yoink");
        // Nothing there: the new folder, nothing to say.
        assert_eq!(default_data_dir_in(&env).unwrap(), new);
        assert_eq!(unmigrated_line_in(&env), None);
        // Only the old folder: still the new one, and the line names it.
        fs::create_dir_all(&old).unwrap();
        assert_eq!(default_data_dir_in(&env).unwrap(), new);
        assert_eq!(
            unmigrated_line_in(&env),
            Some(format!(
                "yoink: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
                old.display()
            ))
        );
        let own_dir = env.clone().with_var(key::DIR_VAR, home.path().join("mine"));
        assert_eq!(unmigrated_line_in(&own_dir), None);
        // Both there: the new folder, nothing to say.
        fs::create_dir_all(&new).unwrap();
        assert_eq!(default_data_dir_in(&env).unwrap(), new);
        assert_eq!(unmigrated_line_in(&env), None);
        let root = home.path().join("kh");
        let moved = env.clone().with_var("KLUG_HOME", &root);
        assert_eq!(
            default_data_dir_in(&moved).unwrap(),
            root.join("data/yoink")
        );
        fs::create_dir_all(root.join("data/yoink")).unwrap();
        assert_eq!(
            default_data_dir_in(&moved).unwrap(),
            root.join("data/yoink")
        );
        let own = env.clone().with_var(key::DIR_VAR, home.path().join("mine"));
        assert_eq!(default_data_dir_in(&own).unwrap(), home.path().join("mine"));
        assert!(default_data_dir_in(&MapEnv::new()).is_err());
    }

    #[test]
    fn a_layout_finds_the_1x_vault_and_the_db_path() {
        let home = TempDir::new().unwrap();
        let dir = home.path().join(".klugutils/data/yoink");
        fs::create_dir_all(&dir).unwrap();
        // No passwd home in this environment: never the real account.
        let env = MapEnv::new().with_var("HOME", home.path());
        let l = Layout::at_in(&env, dir.clone()).unwrap();
        assert_eq!(l.db, dir.join("vault.db"));
        assert_eq!(l.key_file, dir.join("vault.key"));
        assert_eq!(l.state(), State::Empty);
        assert!(matches!(l.require_vault(), Err(Error::Missing(_))));
        fs::write(dir.join("vault.yoink"), b"YOINKv01").unwrap();
        assert_eq!(l.state(), State::Legacy(dir.join("vault.yoink")));
        assert_eq!(l.require_vault().unwrap_err().exit_code(), 3);
        // A 1.x vault_path elsewhere is the one to migrate.
        let drive = home.path().join("Drive/vault.yoink");
        fs::create_dir_all(drive.parent().unwrap()).unwrap();
        fs::write(&drive, b"YOINKv01").unwrap();
        AppConfig {
            vault_path: Some(drive.clone()),
            ..AppConfig::default()
        }
        .save(&dir)
        .unwrap();
        let l = Layout::at_in(&env, dir.clone()).unwrap();
        assert_eq!(l.legacy(), Some(drive));
        // An in-place vault.db: the key file sits beside it.
        let elsewhere = home.path().join("Sync/vault.db");
        AppConfig {
            db_path: Some(elsewhere.clone()),
            ..AppConfig::default()
        }
        .save(&dir)
        .unwrap();
        let l = Layout::at_in(&env, dir.clone()).unwrap();
        assert_eq!(l.db, elsewhere);
        assert_eq!(l.key_file, home.path().join("Sync/vault.key"));
        assert!(
            l.keyring.account.starts_with("db-key-"),
            "{}",
            l.keyring.account
        );
    }
}
