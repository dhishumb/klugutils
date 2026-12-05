//! The recovery copy of the vault key (security baseline §2b, §2c): the
//! 32 key bytes sealed (age, X25519) to the public recipient every
//! klugutils product shares, whose secret half the user keeps offline.
//! The same shape as Issei's, Ermine's and Pluck's, so Pluck's `recovery
//! status` reads them all one way:
//!
//! - the recipient (`age1…`) in `$DHISHUMB_RECOVERY_PUB` (an empty value
//!   is unset), else `~/.klugutils/recovery.pub` (klug-paths'
//!   `recovery_pub`; `klug migrate` copied the old
//!   `~/.config/dhishumb/recovery.pub` there);
//! - the sealed key at `<vault folder>/db-key.age` (0600) with
//!   `db-key.age.recipient` (0600) naming the recipient it was sealed to;
//! - a status: `sealed` (to the current recipient), `stale` (to another)
//!   or `none`.
//!
//! Sealing needs the public half only; Yoink sees the secret only in
//! `yoink store recover`, read from the terminal or one stdin line.

use crate::key::{Found, Key, Keyring};
use crate::store::Store;
use crate::{Error, Result, fsutil};
use std::path::{Path, PathBuf};
use std::str::FromStr;

pub const PUB_ENV: &str = "DHISHUMB_RECOVERY_PUB";
pub const BLOB_FILE: &str = "db-key.age";
pub const RECIPIENT_FILE: &str = "db-key.age.recipient";

/// `$DHISHUMB_RECOVERY_PUB`, else `~/.klugutils/recovery.pub` when it
/// exists, else `~/.config/dhishumb/recovery.pub`.
pub fn recipient_path() -> Option<PathBuf> {
    recipient_path_in(&klug_paths::System)
}

/// [`recipient_path`] with the environment given.
pub fn recipient_path_in(env: &dyn klug_paths::Env) -> Option<PathBuf> {
    if let Some(p) = env.var_os(PUB_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    klug_paths::recovery_pub_in(env)
}

/// Where the recipient is looked for, for a message.
pub fn recipient_path_shown() -> String {
    recipient_path().map_or_else(
        || "~/.klugutils/recovery.pub".to_string(),
        |p| p.display().to_string(),
    )
}

/// The current recipient, when the file is there and holds one.
pub fn recipient() -> Option<String> {
    let text = std::fs::read_to_string(recipient_path()?).ok()?;
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    age::x25519::Recipient::from_str(line).ok()?;
    Some(line.to_string())
}

pub fn blob_path(dir: &Path) -> PathBuf {
    dir.join(BLOB_FILE)
}

pub fn recipient_file(dir: &Path) -> PathBuf {
    dir.join(RECIPIENT_FILE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Sealed,
    Stale,
    None,
}

impl State {
    pub fn as_str(&self) -> &'static str {
        match self {
            State::Sealed => "sealed",
            State::Stale => "stale",
            State::None => "none",
        }
    }
}

/// What a vault's sealed key is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub recovery: State,
    pub recipient: Option<String>,
    pub sealed_to: Option<String>,
    pub blob: Option<PathBuf>,
}

impl Status {
    /// The one line `store seal` prints.
    pub fn line(&self) -> String {
        match (&self.recovery, &self.recipient, &self.sealed_to) {
            (State::Sealed, _, Some(r)) => format!("recovery: sealed to {r}"),
            (State::Stale, Some(now), Some(old)) => {
                format!("recovery: sealed to an old recipient ({old}); current is {now}")
            }
            (State::None, None, _) => "recovery: not sealed (no recovery.pub)".to_string(),
            (State::None, Some(r), _) => format!("recovery: not sealed (recipient {r})"),
            _ => "recovery: not sealed".to_string(),
        }
    }

    /// The shared shape: `{"recovery", "recipient", "sealed_to", "blob"}`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "recovery": self.recovery.as_str(),
            "recipient": self.recipient,
            "sealed_to": self.sealed_to,
            "blob": self.blob,
        })
    }
}

pub fn status(dir: &Path) -> Status {
    let recipient = recipient();
    let blob = blob_path(dir);
    let sealed_to = std::fs::read_to_string(recipient_file(dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && blob.exists());
    let recovery = match (&recipient, &sealed_to) {
        (Some(r), Some(s)) if r == s => State::Sealed,
        (Some(_), Some(_)) => State::Stale,
        _ => State::None,
    };
    Status {
        recovery,
        recipient,
        sealed_to,
        blob: blob.exists().then_some(blob),
    }
}

/// Seal `k` to the current recipient into `dir`, whatever is there now.
/// `None` when there is no recipient.
pub fn seal(dir: &Path, k: &Key) -> Result<Option<String>> {
    let Some(recipient) = recipient() else {
        return Ok(None);
    };
    let r = age::x25519::Recipient::from_str(&recipient)
        .map_err(|e| Error::Msg(format!("recovery.pub: {e}")))?;
    let sealed = age::encrypt(&r, k.as_bytes()).map_err(|e| Error::Msg(format!("age: {e}")))?;
    fsutil::write_private(&blob_path(dir), &sealed)?;
    fsutil::write_private(&recipient_file(dir), format!("{recipient}\n").as_bytes())?;
    Ok(Some(recipient))
}

/// Seal when the blob is missing or sealed to another recipient: the
/// recipient when it did, `None` when nothing was needed or possible.
pub fn reseal_if_needed(dir: &Path, k: &Key) -> Result<Option<String>> {
    match status(dir).recovery {
        State::Sealed => Ok(None),
        _ if recipient().is_none() => Ok(None),
        _ => seal(dir, k),
    }
}

/// Open the sealed key with the secret half.
pub fn unseal(dir: &Path, secret: &str) -> Result<Key> {
    let blob = blob_path(dir);
    let bytes = std::fs::read(&blob).map_err(|_| {
        Error::Missing(format!(
            "store recover: no sealed key at {}",
            blob.display()
        ))
    })?;
    let id = age::x25519::Identity::from_str(secret.trim()).map_err(|_| {
        Error::Usage("store recover: not an age secret key (AGE-SECRET-KEY-1...)".into())
    })?;
    let out =
        zeroize::Zeroizing::new(age::decrypt(&id, &bytes).map_err(|_| {
            Error::Msg("store recover: that secret does not open db-key.age".into())
        })?);
    Key::from_slice(&out).map_err(|_| Error::Msg("db-key.age does not hold a 32-byte key".into()))
}

/// What [`recover`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovered {
    pub account: String,
    /// False when the keystore's key opened the vault already.
    pub changed: bool,
}

/// `store recover`: the sealed key in `dir` must open the vault at `db`;
/// then it goes into this machine's keystore, unless the key there opens
/// the vault already (that one is never overwritten).
pub fn recover(dir: &Path, db: &Path, keyring: &Keyring, secret: &str) -> Result<Recovered> {
    let k = unseal(dir, secret)?;
    if !db.exists() {
        return Err(Error::Missing(format!(
            "store recover: no vault at {}",
            db.display()
        )));
    }
    if Store::open(db, &k).is_err() {
        return Err(Error::Msg(
            "store recover: the sealed key does not open this vault".into(),
        ));
    }
    if let Found::Key(have) = keyring.read(true)
        && Store::open(db, &have).is_ok()
    {
        return Ok(Recovered {
            account: keyring.account.clone(),
            changed: false,
        });
    }
    keyring.write(&k)?;
    Ok(Recovered {
        account: keyring.account.clone(),
        changed: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::Keystore;
    use age::secrecy::ExposeSecret;

    /// Tests in this module set the recipient variable; one at a time.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn seal_status_unseal_and_recover() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("yoink");
        std::fs::create_dir(&dir).unwrap();
        let id = age::x25519::Identity::generate();
        let recipient = id.to_public().to_string();
        let pub_file = t.path().join("recovery.pub");
        std::fs::write(&pub_file, format!("# mine\n{recipient}\n")).unwrap();
        // SAFETY: the tests touching this variable hold LOCK.
        unsafe { std::env::set_var(PUB_ENV, &pub_file) };

        let k = Key::generate();
        let db = dir.join("vault.db");
        drop(Store::create(&db, &k).unwrap());
        assert_eq!(status(&dir).recovery, State::None);
        assert_eq!(
            reseal_if_needed(&dir, &k).unwrap().as_deref(),
            Some(recipient.as_str())
        );
        let st = status(&dir);
        assert_eq!(st.recovery, State::Sealed);
        assert_eq!(st.json()["recovery"], "sealed");
        assert_eq!(st.line(), format!("recovery: sealed to {recipient}"));
        assert!(
            reseal_if_needed(&dir, &k).unwrap().is_none(),
            "nothing to do"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [blob_path(&dir), recipient_file(&dir)] {
                let m = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
                assert_eq!(m, 0o600, "{}", p.display());
            }
        }
        let secret = id.to_string();
        assert_eq!(unseal(&dir, secret.expose_secret()).unwrap(), k);
        let other = age::x25519::Identity::generate().to_string();
        assert!(unseal(&dir, other.expose_secret()).is_err());
        assert!(matches!(unseal(&dir, "nope"), Err(Error::Usage(_))));

        // An empty keystore gets the key back, and the vault opens with it.
        let ks = tempfile::tempdir().unwrap();
        let ring = Keyring {
            store: Keystore::TestDir(ks.path().to_path_buf()),
            account: "db-key-0123456789ab".into(),
        };
        let r = recover(&dir, &db, &ring, secret.expose_secret()).unwrap();
        assert!(r.changed);
        assert!(matches!(ring.read(false), Found::Key(ref got) if got == &k));
        let again = recover(&dir, &db, &ring, secret.expose_secret()).unwrap();
        assert!(!again.changed, "a key that opens the vault is kept");

        // A new recipient: stale until resealed.
        let id2 = age::x25519::Identity::generate();
        std::fs::write(&pub_file, format!("{}\n", id2.to_public())).unwrap();
        assert_eq!(status(&dir).recovery, State::Stale);
        reseal_if_needed(&dir, &k).unwrap();
        assert_eq!(status(&dir).recovery, State::Sealed);
        unsafe { std::env::remove_var(PUB_ENV) };
    }

    #[test]
    fn no_recipient_means_none_and_no_blob() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var(PUB_ENV, t.path().join("missing.pub")) };
        let k = Key::generate();
        assert!(reseal_if_needed(t.path(), &k).unwrap().is_none());
        let st = status(t.path());
        assert_eq!(st.recovery, State::None);
        assert_eq!(st.line(), "recovery: not sealed (no recovery.pub)");
        assert!(!blob_path(t.path()).exists());
        assert!(matches!(
            unseal(t.path(), "AGE-SECRET-KEY-1X"),
            Err(Error::Missing(_))
        ));
        unsafe { std::env::remove_var(PUB_ENV) };
    }

    #[test]
    fn the_recipient_is_the_variable_then_klugutils() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let env = klug_paths::MapEnv::new()
            .with_var("HOME", h)
            .with_passwd_home(h);
        let old = h.join(".config/dhishumb/recovery.pub");
        let new = h.join(".klugutils/recovery.pub");
        // The old file alone is never the answer.
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "age1x\n").unwrap();
        assert_eq!(recipient_path_in(&env), Some(new.clone()));
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "age1x\n").unwrap();
        assert_eq!(recipient_path_in(&env), Some(new));
        let own = env.clone().with_var(PUB_ENV, h.join("mine.pub"));
        assert_eq!(recipient_path_in(&own), Some(h.join("mine.pub")));
        let empty = env.clone().with_var(PUB_ENV, "");
        assert_ne!(
            recipient_path_in(&empty),
            Some(PathBuf::new()),
            "empty is unset"
        );
    }
}
