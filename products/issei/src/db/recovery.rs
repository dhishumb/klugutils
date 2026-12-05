//! The recovery key: the store's 32-byte key sealed (age, X25519) to a
//! public recipient the user keeps the secret half of offline, so the
//! store opens on any Mac without this Mac's Keychain. One shape for
//! every dhishumb product, so Pluck reads them all the same way:
//!
//! - the recipient (`age1…`) in `$DHISHUMB_RECOVERY_PUB`, else
//!   `~/.klugutils/recovery.pub` (`$KLUG_HOME/recovery.pub`) when it
//!   exists, else `$HOME/.config/dhishumb/recovery.pub` (klug-paths'
//!   `recovery_pub`);
//! - the sealed key at `<data dir>/db-key.age` (0600) with
//!   `<data dir>/db-key.age.recipient` (0600) naming the recipient it
//!   was sealed to (an X25519 stanza does not);
//! - a status: `sealed` (to the current recipient), `stale` (to an old
//!   one) or `none`.
//!
//! Sealing needs only the public half; issei never sees the secret
//! except on `store recover`, read from the terminal or stdin.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::key::{self, Key};

/// `$DHISHUMB_RECOVERY_PUB`, else `~/.klugutils/recovery.pub` (`klug
/// migrate` copied the old `~/.config/dhishumb/recovery.pub` there).
pub fn recipient_path() -> Option<PathBuf> {
    recipient_path_in(&klug_paths::System)
}

/// [`recipient_path`] with the environment given.
pub fn recipient_path_in(env: &dyn klug_paths::Env) -> Option<PathBuf> {
    if let Some(p) = env.var_os("DHISHUMB_RECOVERY_PUB") {
        return Some(PathBuf::from(p));
    }
    klug_paths::recovery_pub_in(env)
}

/// Where the recipient is looked for, for a message: the file
/// [`recipient_path`] names, or the new place when there is no home.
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
    line.parse::<age::x25519::Recipient>().ok()?;
    Some(line.to_string())
}

pub fn blob_path(root: &Path) -> PathBuf {
    root.join("db-key.age")
}

pub fn recipient_file(root: &Path) -> PathBuf {
    root.join("db-key.age.recipient")
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

/// What a store's sealed key is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub recovery: State,
    /// The current recipient (`recovery.pub`), if any.
    pub recipient: Option<String>,
    /// The recipient the blob was sealed to, if there is a blob.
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
}

pub fn status(root: &Path) -> Status {
    let recipient = recipient();
    let blob = blob_path(root);
    let sealed_to = std::fs::read_to_string(recipient_file(root))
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

/// Seal `k` to the current recipient, whatever the blob holds now.
/// `None` when there is no recipient.
pub fn seal(root: &Path, k: &Key) -> anyhow::Result<Option<String>> {
    let Some(recipient) = recipient() else {
        return Ok(None);
    };
    let r: age::x25519::Recipient = recipient
        .parse()
        .map_err(|e: &str| anyhow::anyhow!("recovery.pub: {e}"))?;
    let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))
        .map_err(|e| anyhow::anyhow!("age: {e}"))?;
    let mut sealed = Vec::new();
    let mut w = enc.wrap_output(&mut sealed)?;
    w.write_all(k.as_bytes())?;
    w.finish()?;
    write_private(&blob_path(root), &sealed)?;
    write_private(&recipient_file(root), recipient.as_bytes())?;
    Ok(Some(recipient))
}

/// Seal when the blob is missing or sealed to another recipient; the
/// recipient when it did, `None` when nothing was needed or possible.
pub fn reseal_if_needed(root: &Path, k: &Key) -> anyhow::Result<Option<String>> {
    match status(root).recovery {
        State::Sealed => Ok(None),
        _ if recipient().is_none() => Ok(None),
        _ => seal(root, k),
    }
}

/// Open the sealed key with the secret half.
pub fn unseal(root: &Path, secret: &str) -> anyhow::Result<Key> {
    let blob = blob_path(root);
    let bytes = std::fs::read(&blob)
        .map_err(|_| anyhow::anyhow!("store recover: no sealed key at {}", blob.display()))?;
    let id: age::x25519::Identity = secret.trim().parse().map_err(|_| {
        anyhow::anyhow!("store recover: not an age secret key (AGE-SECRET-KEY-1...)")
    })?;
    let dec = age::Decryptor::new(&bytes[..]).map_err(|e| anyhow::anyhow!("db-key.age: {e}"))?;
    let mut r = dec
        .decrypt(std::iter::once(&id as &dyn age::Identity))
        .map_err(|_| anyhow::anyhow!("store recover: that secret does not open db-key.age"))?;
    let mut out = Vec::new();
    r.read_to_end(&mut out)
        .map_err(|_| anyhow::anyhow!("store recover: that secret does not open db-key.age"))?;
    let arr: [u8; 32] = out
        .try_into()
        .map_err(|_| anyhow::anyhow!("db-key.age does not hold a 32-byte key"))?;
    Ok(Key::from_bytes(arr))
}

/// What [`recover`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovered {
    pub account: String,
    /// `false` when the Keychain's key opened the store already.
    pub changed: bool,
}

/// `store recover`: the sealed key must open the store; then it goes
/// into this Mac's Keychain, unless the key there opens the store
/// already (that one is never overwritten).
pub fn recover(root: &Path, secret: &str) -> anyhow::Result<Recovered> {
    let path = root.join("issei.db");
    let k = unseal(root, secret)?;
    anyhow::ensure!(
        path.exists(),
        "store recover: no store at {}",
        path.display()
    );
    if super::open_encrypted(&path, &k).is_err() {
        anyhow::bail!("store recover: the sealed key does not open this store");
    }
    let account = key::account_for(root);
    if let Some(have) = key::load(root)?
        && super::open_encrypted(&path, &have).is_ok()
    {
        return Ok(Recovered {
            account,
            changed: false,
        });
    }
    key::store(root, &k)?;
    Ok(Recovered {
        account,
        changed: true,
    })
}

fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("write {}", tmp.display()))?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch pair; the recipient file points `DHISHUMB_RECOVERY_PUB`
    /// at it for the test (tests in this module run one at a time).
    fn scratch_pair(dir: &Path) -> (age::x25519::Identity, String) {
        let id = age::x25519::Identity::generate();
        let recipient = id.to_public().to_string();
        std::fs::write(dir.join("recovery.pub"), format!("{recipient}\n")).unwrap();
        (id, recipient)
    }

    #[test]
    fn seal_status_and_recover_round_trip() {
        use age::secrecy::ExposeSecret;
        let _lock = LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let (id, recipient) = scratch_pair(dir.path());
        // SAFETY: tests touching the recipient variable hold LOCK.
        unsafe { std::env::set_var("DHISHUMB_RECOVERY_PUB", dir.path().join("recovery.pub")) };
        // Nothing sealed yet.
        std::fs::create_dir_all(&root).unwrap();
        let st = status(&root);
        assert_eq!(st.recovery, State::None);
        assert_eq!(st.recipient.as_deref(), Some(recipient.as_str()));
        assert!(st.blob.is_none());
        // Opening the store seals the key.
        let db = super::super::Db::open(&root).unwrap();
        drop(db);
        let st = status(&root);
        assert_eq!(st.recovery, State::Sealed, "{st:?}");
        assert_eq!(st.sealed_to.as_deref(), Some(recipient.as_str()));
        assert_eq!(st.line(), format!("recovery: sealed to {recipient}"));
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(mode(&blob_path(&root)), 0o600);
        assert_eq!(mode(&recipient_file(&root)), 0o600);
        // The secret opens it and it is the store's key.
        let secret = id.to_string();
        let k = unseal(&root, secret.expose_secret()).unwrap();
        assert_eq!(k, key::reload(&root).unwrap());
        // Recover: the (test) key opens the store already, so nothing
        // changes.
        let r = recover(&root, secret.expose_secret()).unwrap();
        assert!(!r.changed);
        assert!(r.account.starts_with("db-key-"));
        // A wrong secret, and a string that is no secret.
        let other = age::x25519::Identity::generate().to_string();
        let err = unseal(&root, other.expose_secret())
            .unwrap_err()
            .to_string();
        assert_eq!(err, "store recover: that secret does not open db-key.age");
        let err = unseal(&root, "nope").unwrap_err().to_string();
        assert_eq!(
            err,
            "store recover: not an age secret key (AGE-SECRET-KEY-1...)"
        );
        // A new recipient: stale until resealed.
        let (_id2, recipient2) = scratch_pair(dir.path());
        let st = status(&root);
        assert_eq!(st.recovery, State::Stale);
        assert_eq!(
            st.line(),
            format!("recovery: sealed to an old recipient ({recipient}); current is {recipient2}")
        );
        let k = key::reload(&root).unwrap();
        assert_eq!(
            reseal_if_needed(&root, &k).unwrap().as_deref(),
            Some(recipient2.as_str())
        );
        assert_eq!(status(&root).recovery, State::Sealed);
        assert!(
            reseal_if_needed(&root, &k).unwrap().is_none(),
            "nothing to do"
        );
        unsafe { std::env::remove_var("DHISHUMB_RECOVERY_PUB") };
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
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "age1x\n").unwrap();
        assert_eq!(
            recipient_path_in(&env),
            Some(new.clone()),
            "never the old one"
        );
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "age1x\n").unwrap();
        assert_eq!(
            recipient_path_in(&env),
            Some(new),
            "the copy in ~/.klugutils"
        );
        let k = h.join("klug");
        std::fs::create_dir_all(&k).unwrap();
        std::fs::write(k.join("recovery.pub"), "age1x\n").unwrap();
        let klug = env.clone().with_var("KLUG_HOME", &k);
        assert_eq!(recipient_path_in(&klug), Some(k.join("recovery.pub")));
        let own = env
            .clone()
            .with_var("DHISHUMB_RECOVERY_PUB", h.join("mine.pub"));
        assert_eq!(
            recipient_path_in(&own),
            Some(h.join("mine.pub")),
            "the variable wins"
        );
        assert_eq!(recipient_path_in(&klug_paths::MapEnv::new()), None);
    }

    #[test]
    fn no_recipient_means_none_and_no_blob() {
        let _lock = LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        unsafe { std::env::set_var("DHISHUMB_RECOVERY_PUB", dir.path().join("missing.pub")) };
        let db = super::super::Db::open(&root).unwrap();
        drop(db);
        let st = status(&root);
        assert_eq!(st.recovery, State::None);
        assert_eq!(st.line(), "recovery: not sealed (no recovery.pub)");
        assert!(!blob_path(&root).exists());
        let err = unseal(&root, "AGE-SECRET-KEY-1X").unwrap_err().to_string();
        assert!(err.starts_with("store recover: no sealed key at "), "{err}");
        unsafe { std::env::remove_var("DHISHUMB_RECOVERY_PUB") };
    }

    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
