//! The recovery blob (7.1): the store's 32-byte key sealed with age to
//! the user's X25519 recipient, so the store opens on another Mac (or
//! after the Keychain item is lost) for whoever holds the age secret.
//!
//! - **The recipient** (`age1...`, the public half) is read from the file
//!   `$DHISHUMB_RECOVERY_PUB` names, else `~/.klugutils/recovery.pub` when
//!   it exists, else `$HOME/.config/dhishumb/recovery.pub`
//!   ([`recipient_path`]) - honoured in every build: it is a public key. A
//!   test process reads neither ([`recipient_path`] answers `None` there),
//!   and the functions below take the path, so tests hand theirs in.
//! - **The blob** is `<data dir>/db-key.age` (the raw 32 bytes, age
//!   encrypted to the recipient) beside `<data dir>/db-key.age.recipient`
//!   (the recipient it was sealed to, one line), both `0600`, each written
//!   as a temp file and renamed in (blob first: a crash between leaves a
//!   sidecar naming the old recipient, so the next open reseals).
//! - **Resealed by every opener** ([`auto_seal`], from
//!   `opening::resolve_key`): when a recipient is configured and the blob
//!   is missing or the sidecar names another recipient. One line,
//!   [`sealed_line`]; a failure is a warning line and never keeps the
//!   store closed. A new store, a migration and an import drop the old blob
//!   first ([`forget`]): their key may be another one.
//! - **Opening it** ([`recover`]) needs the age secret
//!   (`AGE-SECRET-KEY-1...`), which kludge never stores: the key is proved
//!   to open the store before it goes into the Keychain.
//!
//! Every message is a pub const (Pluck matches them).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::encrypt_migration::{FileState, OpenRefusal, apply_key, file_state, key_opens};
use crate::key::{DbKey, KeyProvider, account_for, data_dir_of, keychain_unavailable_line, zero};

/// The variable naming the recipient file (tests, scratch runs).
pub const RECOVERY_PUB_ENV: &str = "DHISHUMB_RECOVERY_PUB";

/// The recipient file under `$HOME`.
pub const RECOVERY_PUB_HOME: &str = ".config/dhishumb/recovery.pub";

/// The sealed key's file name in the data dir.
pub const BLOB_NAME: &str = "db-key.age";

/// The sidecar naming the recipient the blob was sealed to.
pub const SIDECAR_NAME: &str = "db-key.age.recipient";

/// `db seal` (not `--check`) with no recovery key configured: exit 1.
pub const SEAL_NO_RECOVERY_KEY: &str =
    "kludge: db seal: no recovery key (put its public half in ~/.config/dhishumb/recovery.pub)";

/// `db recover` while a server answers: exit 1.
pub const RECOVER_NEEDS_SERVER_STOPPED: &str =
    "kludge: db recover needs the server stopped; run: kludge server stop";

/// `db recover` with no blob in the data dir: exit 1.
pub const NO_SEALED_KEY: &str = "kludge: db recover: no sealed key at <path>";

/// A secret that does not open the blob: exit 1.
pub const WRONG_SECRET: &str = "kludge: db recover: that secret does not open db-key.age";

/// A blob whose key does not open the store here: exit 1.
pub const SEALED_KEY_WRONG: &str = "kludge: db recover: the sealed key does not open this store";

/// Input that is not an age X25519 secret key: exit 2.
pub const NOT_AN_AGE_SECRET: &str =
    "kludge: db recover: not an age secret key (AGE-SECRET-KEY-1...)";

/// The line an opener logs when it sealed the key.
pub fn sealed_line(recipient: &str) -> String {
    format!("recovery: key sealed to {recipient}")
}

/// [`NO_SEALED_KEY`] naming the blob.
pub fn no_sealed_key_line(blob: &Path) -> String {
    NO_SEALED_KEY.replace("<path>", &blob.display().to_string())
}

/// The blob of the store at `db`.
pub fn blob_path(db: &Path) -> PathBuf {
    data_dir_of(db).join(BLOB_NAME)
}

/// The sidecar of the store at `db`.
pub fn sidecar_path(db: &Path) -> PathBuf {
    data_dir_of(db).join(SIDECAR_NAME)
}

/// Where this process reads the recipient from: `$DHISHUMB_RECOVERY_PUB`
/// when set (an empty value: none), else (8.8.0, klug-paths'
/// `recovery_pub`) `~/.klugutils/recovery.pub` (`$KLUG_HOME/recovery.pub`)
/// when that file exists, else `$HOME/.config/dhishumb/recovery.pub` -
/// except in a test process, which gets none: a test hands its recipient
/// path in, so an exported variable can't seal a test key to the owner's
/// real recipient (7.4.0).
pub fn recipient_path() -> Option<PathBuf> {
    if in_test_process() {
        return None;
    }
    recipient_path_in(&klug_paths::System)
}

/// [`recipient_path`] with the environment given (no test-process guard).
pub fn recipient_path_in(env: &dyn klug_paths::Env) -> Option<PathBuf> {
    if let Some(v) = env.var_os(RECOVERY_PUB_ENV) {
        return (!v.is_empty()).then(|| PathBuf::from(v));
    }
    klug_paths::recovery_pub_in(env)
}

/// A cargo test binary (`key::is_cargo_test_exe`: both of cargo's
/// layouts), in any build profile.
fn in_test_process() -> bool {
    cfg!(test)
        || std::env::current_exe()
            .ok()
            .is_some_and(|p| crate::key::is_cargo_test_exe(&p))
}

/// The recipient in the file at `path`: its first line that is neither
/// blank nor a `#` comment, checked as an age X25519 recipient. `Ok(None)`
/// when the file does not exist.
pub fn read_recipient(path: &Path) -> Result<Option<String>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let Some(line) = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
    else {
        return Err(format!("{} holds no recipient", path.display()));
    };
    age::x25519::Recipient::from_str(line)
        .map_err(|e| format!("{}: not an age X25519 recipient ({e})", path.display()))?;
    Ok(Some(line.to_string()))
}

/// Where the blob stands against the configured recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The blob is sealed to the current recipient.
    Sealed,
    /// A recipient is configured, but the blob is missing or sealed to
    /// another one.
    Stale,
    /// No recipient is configured.
    None,
}

impl Status {
    /// `sealed` / `stale` / `none` (the JSON's `recovery`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sealed => "sealed",
            Self::Stale => "stale",
            Self::None => "none",
        }
    }
}

/// The seal of one data dir, as `kludge db seal --check` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealState {
    pub status: Status,
    /// The configured recipient.
    pub recipient: Option<String>,
    /// The recipient the sidecar names.
    pub sealed_to: Option<String>,
    /// The blob, when it exists.
    pub blob: Option<PathBuf>,
}

impl SealState {
    /// The one `recovery:` line (`db seal`, `db list`).
    pub fn line(&self) -> String {
        match (self.status, &self.recipient) {
            (Status::Sealed, Some(r)) => format!("recovery: sealed to {r}"),
            (Status::Stale, Some(r)) => format!(
                "recovery: sealed to an old recipient ({}); current is {r}",
                self.sealed_to.as_deref().unwrap_or("none")
            ),
            _ => "recovery: not sealed (no recovery.pub)".into(),
        }
    }

    /// `{"recovery", "recipient", "sealed_to", "blob"}`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "recovery": self.status.as_str(),
            "recipient": self.recipient,
            "sealed_to": self.sealed_to,
            "blob": self.blob.as_ref().map(|b| b.display().to_string()),
        })
    }
}

/// The seal of the store at `db` against the recipient file `pub_path`
/// (`None`: no recipient). Reads files only.
pub fn state(db: &Path, pub_path: Option<&Path>) -> Result<SealState, String> {
    let recipient = match pub_path {
        Some(p) => read_recipient(p)?,
        None => None,
    };
    let blob = blob_path(db);
    let blob = blob.is_file().then_some(blob);
    let sealed_to = std::fs::read_to_string(sidecar_path(db))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let status = match &recipient {
        None => Status::None,
        Some(r) if blob.is_some() && sealed_to.as_deref() == Some(r.as_str()) => Status::Sealed,
        Some(_) => Status::Stale,
    };
    Ok(SealState {
        status,
        recipient,
        sealed_to,
        blob,
    })
}

/// Seal `key` to `recipient` for the store at `db`: the blob, then the
/// sidecar, each `0600` through a temp file and a rename.
pub fn seal(db: &Path, key: &DbKey, recipient: &str) -> Result<(), String> {
    let r = age::x25519::Recipient::from_str(recipient)
        .map_err(|e| format!("not an age X25519 recipient ({e})"))?;
    let sealed = age::encrypt(&r, key.bytes()).map_err(|e| format!("seal the key: {e}"))?;
    write_private(&blob_path(db), &sealed)?;
    write_private(&sidecar_path(db), format!("{recipient}\n").as_bytes())
}

/// `bytes` into `path` (`0600`) through a temp file beside it, fsynced and
/// renamed over it.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = data_dir_of(path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", path.display()));
    }
    Ok(())
}

/// Drop the blob and its sidecar (a new key for this data dir: the next
/// opener seals that one).
pub fn forget(db: &Path) {
    let _ = std::fs::remove_file(blob_path(db));
    let _ = std::fs::remove_file(sidecar_path(db));
}

/// Seal `key` when the recipient in `pub_path` is configured and the blob
/// is missing or sealed to another one. `Ok(Some(recipient))` when it
/// sealed now, `Ok(None)` when nothing was due.
pub fn ensure_sealed(
    db: &Path,
    key: &DbKey,
    pub_path: Option<&Path>,
) -> Result<Option<String>, String> {
    let s = state(db, pub_path)?;
    match (s.status, s.recipient) {
        (Status::Stale, Some(r)) => {
            seal(db, key, &r)?;
            Ok(Some(r))
        }
        _ => Ok(None),
    }
}

/// What every opener runs once it holds the key: [`ensure_sealed`] with
/// this process's [`recipient_path`], its line (or a warning) on stderr -
/// the server's log. Never fails the open.
pub fn auto_seal(db: &Path, key: &DbKey) {
    let Some(p) = recipient_path() else { return };
    match ensure_sealed(db, key, Some(&p)) {
        Ok(Some(r)) => eprintln!("kludge: {}", sealed_line(&r)),
        Ok(None) => {}
        Err(e) => eprintln!("kludge: warning: recovery: the key was not sealed: {e}"),
    }
}

// -----------------------------------------------------------------
// Recovering
// -----------------------------------------------------------------

/// The age secret typed or piped to `db recover`: zeroed on drop,
/// `Debug` redacted, never printed.
pub struct RecoverySecret(String);

impl RecoverySecret {
    /// Take ownership of the text (surrounding whitespace is ignored).
    pub fn new(text: String) -> Self {
        Self(text)
    }

    fn identity(&self) -> Option<age::x25519::Identity> {
        let t = self.0.trim();
        if !t
            .get(..16)
            .is_some_and(|p| p.eq_ignore_ascii_case("AGE-SECRET-KEY-1"))
        {
            return None;
        }
        age::x25519::Identity::from_str(t).ok()
    }

    /// Whether it parses as an age X25519 secret key.
    pub fn is_well_formed(&self) -> bool {
        self.identity().is_some()
    }
}

impl std::fmt::Debug for RecoverySecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoverySecret(****)")
    }
}

impl Drop for RecoverySecret {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8, and the String is dropped next.
        zero(unsafe { self.0.as_bytes_mut() });
    }
}

/// Why a recovery failed: the line, and whether it is a usage error
/// (exit 2) rather than a failure (exit 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverError {
    pub line: String,
    pub usage: bool,
}

impl RecoverError {
    fn failed(line: impl Into<String>) -> Self {
        Self {
            line: line.into(),
            usage: false,
        }
    }
}

/// A finished recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    /// The Keychain account the key is under.
    pub account: String,
    /// The item was written (false: the item there already opened it).
    pub changed: bool,
}

/// Open the blob beside the store at `db` with `secret`, prove its key
/// opens the store (the cipher check and one read), and put it in
/// `provider` under the store's account - replacing an item only when
/// that item's key does not open the store. The store is never written.
pub fn recover(
    db: &Path,
    secret: &RecoverySecret,
    provider: &dyn KeyProvider,
) -> Result<Recovered, RecoverError> {
    let blob = blob_path(db);
    let sealed = match std::fs::read(&blob) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(RecoverError::failed(no_sealed_key_line(&blob)));
        }
        Err(e) => {
            return Err(RecoverError::failed(format!(
                "kludge: db recover: read {}: {e}",
                blob.display()
            )));
        }
    };
    let Some(identity) = secret.identity() else {
        return Err(RecoverError {
            line: NOT_AN_AGE_SECRET.into(),
            usage: true,
        });
    };
    let key = open_blob(&sealed, &identity)?;
    if !proves(db, &key)? {
        return Err(RecoverError::failed(SEALED_KEY_WRONG));
    }
    let account = account_for(db);
    if let Some(r) = crate::encrypt_migration::test_key_refusal(provider, &account, db) {
        return Err(RecoverError::failed(r.text().to_string()));
    }
    let unavailable =
        |e: crate::key::KeyError| RecoverError::failed(crate::key::refusal_line(&e, &account));
    if let Some(have) = provider.get(&account).map_err(unavailable)?
        && key_opens(db, &have).map_err(|e| RecoverError::failed(e.text().to_string()))?
    {
        return Ok(Recovered {
            account,
            changed: false,
        });
    }
    provider.set(&account, &key).map_err(unavailable)?;
    match provider.get(&account).map_err(unavailable)? {
        Some(back) if back.same_as(&key) => Ok(Recovered {
            account,
            changed: true,
        }),
        _ => Err(RecoverError::failed(keychain_unavailable_line(
            "the key read back differs from the one written",
        ))),
    }
}

/// The 32-byte key in `sealed`, opened with `identity`.
fn open_blob(sealed: &[u8], identity: &age::x25519::Identity) -> Result<DbKey, RecoverError> {
    let mut plain = age::decrypt(identity, sealed).map_err(|e| match e {
        age::DecryptError::NoMatchingKeys
        | age::DecryptError::DecryptionFailed
        | age::DecryptError::KeyDecryptionFailed
        | age::DecryptError::InvalidMac => RecoverError::failed(WRONG_SECRET),
        other => RecoverError::failed(format!(
            "kludge: db recover: db-key.age is damaged ({other})"
        )),
    })?;
    let out = if plain.len() == 32 {
        let mut a = [0u8; 32];
        a.copy_from_slice(&plain);
        let k = DbKey::from_bytes(a);
        zero(&mut a);
        Ok(k)
    } else {
        Err(RecoverError::failed(SEALED_KEY_WRONG))
    };
    zero(&mut plain);
    out
}

/// `key` opens the encrypted store at `db`: the header check
/// (`key_opens`), `cipher_integrity_check` empty, and one read.
fn proves(db: &Path, key: &DbKey) -> Result<bool, RecoverError> {
    let fail = |e: OpenRefusal| RecoverError::failed(e.text().to_string());
    if file_state(db).map_err(|e| RecoverError::failed(format!("kludge: db recover: {e}")))?
        != FileState::Encrypted
    {
        return Ok(false);
    }
    if !key_opens(db, key).map_err(fail)? {
        return Ok(false);
    }
    crate::sqlite_store::register_vec();
    let c = rusqlite::Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| RecoverError::failed(format!("kludge: db recover: open: {e}")))?;
    apply_key(&c, key)
        .map_err(|e| RecoverError::failed(format!("kludge: db recover: key: {e}")))?;
    let problems: Vec<String> = {
        let Ok(mut st) = c.prepare("PRAGMA cipher_integrity_check") else {
            return Ok(false);
        };
        let rows = st.query_map([], |r| r.get::<_, String>(0));
        match rows.and_then(|r| r.collect::<rusqlite::Result<Vec<String>>>()) {
            Ok(v) => v,
            Err(_) => return Ok(false),
        }
    };
    if !problems.is_empty() {
        return Ok(false);
    }
    Ok(c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .is_ok())
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
