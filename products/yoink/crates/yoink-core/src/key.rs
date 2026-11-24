//! The vault's key: 32 random bytes that open `vault.db` (SQLCipher, a raw
//! key), kept in this machine's keystore and, wrapped with the transfer
//! password, in `vault.key` beside the database.
//!
//! - **The keystore** is the login keychain on macOS (a generic password,
//!   service [`SERVICE`], read through `security-framework` as plyd does)
//!   and the Secret Service on Linux (`keyring` 3, as plyd). The value is
//!   the key in hex. Day to day the CLI, the TUI and Pluck read it from
//!   there and nothing is typed.
//! - **The account** is `db-key` only for the user's real data folder
//!   (`~/.yoink` or `~/.klugutils/data/yoink` under the passwd database's
//!   home, with neither `YOINK_DIR` nor `KLUG_HOME` set: klug-paths'
//!   `key_account`, the rule every klugutils product shares). Any other
//!   folder (a scratch run, a test) gets `db-key-<12 hex of sha256(dir)>`,
//!   so nothing run against a scratch vault can touch the real key.
//! - **A background read** (a `--json` call, or one with no terminal on
//!   stdin: Pluck's) runs with Keychain interaction off and within
//!   [`BACKGROUND_TIMEOUT`]; a refused read is a [`Refused`] line naming
//!   `yoink store unlock`, never a dialog nobody is there to answer.
//! - **`vault.key`** is the key wrapped with the user's transfer password:
//!   Argon2id (at [`KdfParams::DEFAULT`] or stronger, the costs in the
//!   header) then XChaCha20-Poly1305 with the header as associated data,
//!   magic [`WRAP_MAGIC`]. Copy `vault.db` and `vault.key` to another
//!   machine and `yoink adopt` opens them there with the password.
//! - **Debug builds only, scratch accounts only** (never `db-key`; a
//!   release binary ignores both): `YOINK_TEST_KEY=<64 hex>` is the key,
//!   whatever the keystore holds, as Issei's `ISSEI_TEST_KEY`; and
//!   `YOINK_TEST_KEYSTORE=<dir>` keeps one hex file per account in `dir`
//!   instead of the keystore (`none`: no keystore at all, as over SSH or
//!   on a Linux box without a Secret Service; `refuse`: one that refuses).
//!   `YOINK_TEST_KEYSTORE` wins over `YOINK_TEST_KEY`.

use crate::crypto::{self, KdfParams};
use crate::{Error, Result, fsutil};
use rand::RngCore;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

/// The keystore service every Yoink key is filed under.
pub const SERVICE: &str = "dev.dhishumb.yoink";
/// The account of the real vault's key.
pub const REAL_ACCOUNT: &str = "db-key";
/// Moves the data folder anywhere; set, no folder is the real one.
pub const DIR_VAR: &str = "YOINK_DIR";
/// Debug builds, scratch accounts: the key itself (64 hex).
pub const TEST_KEY_VAR: &str = "YOINK_TEST_KEY";
/// Debug builds, scratch accounts: a folder standing in for the keystore,
/// or `none`, or `refuse`.
pub const TEST_KEYSTORE_VAR: &str = "YOINK_TEST_KEYSTORE";
/// `vault.key`'s magic.
pub const WRAP_MAGIC: &[u8; 8] = b"YOINKK01";
/// The shortest transfer password accepted.
pub const MIN_PASSWORD_LEN: usize = 8;
/// How long a background read may take before it counts as refused.
/// securityd answers in milliseconds; this bounds a wedged one.
pub const BACKGROUND_TIMEOUT: Duration = Duration::from_secs(5);

/// The vault key. Its `Debug` never shows it, and it is wiped on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; 32]);

impl Drop for Key {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    /// 32 bytes from the operating system's random source.
    pub fn generate() -> Self {
        let mut b = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut b);
        Self(b)
    }

    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }

    pub fn from_slice(b: &[u8]) -> Result<Self> {
        let arr: [u8; 32] = b
            .try_into()
            .map_err(|_| Error::Msg("a vault key is 32 bytes".into()))?;
        Ok(Self(arr))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> Zeroizing<String> {
        let mut s = String::with_capacity(64);
        for b in self.0 {
            s.push_str(&format!("{b:02x}"));
        }
        Zeroizing::new(s)
    }

    pub fn from_hex(hex: &str) -> Result<Self> {
        let hex = hex.trim();
        if hex.len() != 64 || !hex.is_ascii() {
            return Err(Error::Msg("a vault key is 64 hex digits".into()));
        }
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
                .map_err(|_| Error::Msg("a vault key is 64 hex digits".into()))?;
        }
        Ok(Self(out))
    }

    /// The `PRAGMA key` literal: `"x'<64 hex>'"`, a raw key (no KDF).
    pub fn pragma_literal(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("\"x'{}'\"", self.to_hex().as_str()))
    }
}

/// The keystore account for the vault whose data folder is `dir`.
pub fn account_for(dir: &Path) -> String {
    account_for_in(&klug_paths::System, dir)
}

/// [`account_for`] with the environment given.
pub fn account_for_in(env: &dyn klug_paths::Env, dir: &Path) -> String {
    klug_paths::key_account_in(
        env,
        klug_paths::Product::Yoink,
        REAL_ACCOUNT,
        dir,
        env.var_os(DIR_VAR).is_some(),
    )
}

/// The keystore holds the key (or may) but did not hand it over. Each is
/// one line naming the account and what to run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// `errSecAuthFailed` / `errSecUserCanceled`: this build is not on the
    /// item's access list yet (a rebuild nobody has allowed).
    #[error(
        "this build of yoink is not yet allowed to read the vault key from the Keychain (account {account}); run once in a terminal: yoink store unlock"
    )]
    NotAllowed { account: String },
    /// `errSecInteractionNotAllowed`: the login keychain is locked and
    /// the call may not ask.
    #[error(
        "the login keychain is locked, so the vault key cannot be read (account {account}); unlock it, or run in a terminal: yoink store unlock"
    )]
    Locked { account: String },
    /// The keystore did not answer within the background time limit.
    #[error(
        "the keystore did not answer within {secs}s (account {account}); run in a terminal: yoink store unlock"
    )]
    Timeout { account: String, secs: u64 },
}

/// What a keystore read found.
#[derive(Debug)]
pub enum Found {
    Key(Key),
    /// No item for this account.
    Missing,
    /// There is a keystore, and it said no.
    Refused(Refused),
    /// There is no keystore to ask (no Secret Service, no keychain over
    /// SSH, another platform): the transfer password has to stand in.
    Unavailable(String),
}

/// Where a key is kept.
#[derive(Debug, Clone)]
pub enum Keystore {
    /// The login keychain (macOS) or the Secret Service (Linux).
    Platform,
    /// Debug builds: `YOINK_TEST_KEY`.
    TestKey(Key),
    /// Debug builds: `YOINK_TEST_KEYSTORE=<dir>`.
    TestDir(PathBuf),
    /// Debug builds: `YOINK_TEST_KEYSTORE=none`.
    TestNone,
    /// Debug builds: `YOINK_TEST_KEYSTORE=refuse`.
    TestRefuse,
}

impl Keystore {
    /// The keystore for `account`: a test one only in a debug build and
    /// only for a scratch account.
    pub fn for_account(account: &str) -> Result<Keystore> {
        if !cfg!(debug_assertions) || account == REAL_ACCOUNT {
            return Ok(Keystore::Platform);
        }
        if let Some(v) = std::env::var_os(TEST_KEYSTORE_VAR).filter(|v| !v.is_empty()) {
            return Ok(match v.to_str() {
                Some("none") => Keystore::TestNone,
                Some("refuse") => Keystore::TestRefuse,
                _ => Keystore::TestDir(PathBuf::from(v)),
            });
        }
        match std::env::var(TEST_KEY_VAR) {
            Ok(hex) if !hex.trim().is_empty() => Key::from_hex(&hex)
                .map(Keystore::TestKey)
                .map_err(|_| Error::Usage(format!("{TEST_KEY_VAR} is not 64 hex digits"))),
            _ => Ok(Keystore::Platform),
        }
    }

    /// `keychain`, `secret-service`, `none` (no platform keystore), or
    /// `test-key` / `test-dir` / `test-none` / `test-refuse`.
    pub fn kind(&self) -> &'static str {
        match self {
            Keystore::Platform => platform::KIND,
            Keystore::TestKey(_) => "test-key",
            Keystore::TestDir(_) => "test-dir",
            Keystore::TestNone => "test-none",
            Keystore::TestRefuse => "test-refuse",
        }
    }

    /// The keystore in words, for messages.
    pub fn noun(&self) -> &'static str {
        match self {
            Keystore::Platform => platform::NOUN,
            _ => "test keystore",
        }
    }
}

/// One account in one keystore: the vault key's home on this machine.
#[derive(Debug, Clone)]
pub struct Keyring {
    pub store: Keystore,
    pub account: String,
}

impl Keyring {
    /// The keyring of the vault whose data folder is `dir`.
    pub fn for_dir(dir: &Path) -> Result<Keyring> {
        let account = account_for(dir);
        Ok(Keyring {
            store: Keystore::for_account(&account)?,
            account,
        })
    }

    pub fn is_real(&self) -> bool {
        self.account == REAL_ACCOUNT
    }

    /// The key a debug build's `YOINK_TEST_KEY` fixes, when that is this
    /// keyring's store: a new vault takes it instead of a fresh one.
    pub fn fixed_key(&self) -> Option<Key> {
        match &self.store {
            Keystore::TestKey(k) => Some(k.clone()),
            _ => None,
        }
    }

    /// The key, if this keystore gives it. `interactive` false: no dialog,
    /// and an answer within [`BACKGROUND_TIMEOUT`] or [`Refused::Timeout`].
    pub fn read(&self, interactive: bool) -> Found {
        match &self.store {
            Keystore::Platform => {
                if interactive {
                    return platform::read(&self.account, true);
                }
                let account = self.account.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(platform::read(&account, false));
                });
                rx.recv_timeout(BACKGROUND_TIMEOUT).unwrap_or_else(|_| {
                    Found::Refused(Refused::Timeout {
                        account: self.account.clone(),
                        secs: BACKGROUND_TIMEOUT.as_secs(),
                    })
                })
            }
            Keystore::TestKey(k) => Found::Key(k.clone()),
            Keystore::TestDir(dir) => match std::fs::read_to_string(dir.join(&self.account)) {
                Ok(s) => match Key::from_hex(&s) {
                    Ok(k) => Found::Key(k),
                    Err(_) => Found::Unavailable("the test keystore entry is not a key".into()),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
                Err(e) => Found::Unavailable(e.to_string()),
            },
            Keystore::TestNone => {
                Found::Unavailable(format!("no keystore ({TEST_KEYSTORE_VAR}=none)"))
            }
            Keystore::TestRefuse => Found::Refused(Refused::NotAllowed {
                account: self.account.clone(),
            }),
        }
    }

    /// Keep `k` under this account (replacing what is there), then read it
    /// back: a vault is only ever trusted to a key the keystore really
    /// holds. Interactive (a foreground verb's), so the Keychain may ask.
    pub fn write(&self, k: &Key) -> Result<()> {
        match &self.store {
            Keystore::Platform => platform::write(&self.account, k)?,
            Keystore::TestKey(t) => {
                if t != k {
                    return Err(Error::Msg(format!(
                        "{TEST_KEY_VAR} holds another key; unset it to keep this one"
                    )));
                }
                return Ok(());
            }
            Keystore::TestDir(dir) => {
                if !dir.is_dir() {
                    return Err(Error::Msg(format!(
                        "the test keystore {} is missing",
                        dir.display()
                    )));
                }
                fsutil::write_private(&dir.join(&self.account), k.to_hex().as_bytes())?;
            }
            Keystore::TestNone => {
                return Err(Error::Locked(format!(
                    "no keystore to keep the vault key in ({TEST_KEYSTORE_VAR}=none)"
                )));
            }
            Keystore::TestRefuse => {
                return Err(Error::Locked(
                    Refused::NotAllowed {
                        account: self.account.clone(),
                    }
                    .to_string(),
                ));
            }
        }
        match self.read(true) {
            Found::Key(back) if &back == k => Ok(()),
            Found::Key(_) => Err(Error::Msg(format!(
                "the {} gave back a different key (account {})",
                self.store.noun(),
                self.account
            ))),
            _ => Err(Error::Msg(format!(
                "the key was not kept in the {} (account {})",
                self.store.noun(),
                self.account
            ))),
        }
    }

    /// Delete a *scratch* account's item (never the real one): what a test
    /// or a scratch run does when it is done. False when there was none.
    pub fn forget(&self) -> Result<bool> {
        if self.is_real() {
            return Err(Error::Msg("refusing to forget the real vault's key".into()));
        }
        match &self.store {
            Keystore::Platform => platform::delete(&self.account),
            Keystore::TestDir(dir) => match std::fs::remove_file(dir.join(&self.account)) {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e.into()),
            },
            _ => Ok(false),
        }
    }
}

/// `k` wrapped with `password` at `params` (`vault.key`'s bytes).
pub fn wrap(k: &Key, password: &[u8], params: KdfParams) -> Result<Vec<u8>> {
    crypto::seal(*WRAP_MAGIC, params, password, k.as_bytes())
}

/// The key in a `vault.key` blob; [`Error::BadPassword`] for a wrong
/// password or a changed byte.
pub fn unwrap(blob: &[u8], password: &[u8]) -> Result<Key> {
    let pt = Zeroizing::new(crypto::open(WRAP_MAGIC, password, blob)?);
    Key::from_slice(&pt)
}

/// The Argon2id costs a `vault.key` was wrapped with.
pub fn wrap_params(blob: &[u8]) -> Result<KdfParams> {
    crypto::params_of(WRAP_MAGIC, blob)
}

/// Whether `blob` starts like a `vault.key`.
pub fn is_wrapped_key(blob: &[u8]) -> bool {
    blob.len() >= crypto::Header::SIZE && &blob[..8] == WRAP_MAGIC
}

/// A refusal's OSStatus, as the Keychain reports them: `errSecAuthFailed`
/// (-25293) and `errSecUserCanceled` (-128) are a binary the item does
/// not allow, `errSecInteractionNotAllowed` (-25308) a locked keychain
/// that may not ask.
pub fn refused(code: i32, account: &str) -> Option<Refused> {
    let account = account.to_string();
    match code {
        -25293 | -128 => Some(Refused::NotAllowed { account }),
        -25308 => Some(Refused::Locked { account }),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Found, Key, SERVICE, refused};
    use crate::{Error, Result};
    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework::passwords;

    pub const KIND: &str = "keychain";
    pub const NOUN: &str = "login keychain";
    const ITEM_NOT_FOUND: i32 = -25300;

    pub fn read(account: &str, interactive: bool) -> Found {
        // Process-wide, so held only for this one call. With interaction
        // off an item whose access list would ask fails at once.
        let _quiet = if interactive {
            None
        } else {
            match SecKeychain::disable_user_interaction() {
                Ok(lock) => Some(lock),
                Err(e) => return Found::Unavailable(format!("keychain: {e}")),
            }
        };
        match passwords::get_generic_password(SERVICE, account) {
            Ok(bytes) => {
                let hex = zeroize::Zeroizing::new(bytes);
                match std::str::from_utf8(&hex).ok().map(Key::from_hex) {
                    Some(Ok(k)) => Found::Key(k),
                    _ => Found::Unavailable("the Keychain item is not a yoink key".into()),
                }
            }
            Err(e) if e.code() == ITEM_NOT_FOUND => Found::Missing,
            Err(e) => match refused(e.code(), account) {
                Some(r) => Found::Refused(r),
                None => Found::Unavailable(format!("keychain: {e}")),
            },
        }
    }

    pub fn write(account: &str, k: &Key) -> Result<()> {
        passwords::set_generic_password(SERVICE, account, k.to_hex().as_bytes()).map_err(|e| {
            match refused(e.code(), account) {
                Some(r) => Error::Locked(r.to_string()),
                None => Error::Msg(format!(
                    "the vault key could not be kept in the Keychain ({SERVICE} / {account}): {e}"
                )),
            }
        })
    }

    pub fn delete(account: &str) -> Result<bool> {
        match passwords::delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(false),
            Err(e) => Err(Error::Msg(format!("keychain delete: {e}"))),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Found, Key, SERVICE};
    use crate::{Error, Result};

    pub const KIND: &str = "secret-service";
    pub const NOUN: &str = "Secret Service";

    pub fn read(account: &str, _interactive: bool) -> Found {
        match keyring::Entry::new(SERVICE, account).and_then(|e| e.get_password()) {
            Ok(s) => {
                let s = zeroize::Zeroizing::new(s);
                match Key::from_hex(&s) {
                    Ok(k) => Found::Key(k),
                    Err(_) => Found::Unavailable("the keyring entry is not a yoink key".into()),
                }
            }
            Err(keyring::Error::NoEntry) => Found::Missing,
            Err(e @ keyring::Error::NoStorageAccess(_)) => {
                Found::Unavailable(format!("the Secret Service is locked: {e}"))
            }
            Err(e) => Found::Unavailable(format!("no Secret Service (start gnome-keyring): {e}")),
        }
    }

    pub fn write(account: &str, k: &Key) -> Result<()> {
        keyring::Entry::new(SERVICE, account)
            .and_then(|e| e.set_password(k.to_hex().as_str()))
            .map_err(|e| match e {
                keyring::Error::NoStorageAccess(_) | keyring::Error::PlatformFailure(_) => {
                    Error::Locked(format!(
                        "no Secret Service to keep the vault key in (start gnome-keyring): {e}"
                    ))
                }
                e => Error::Msg(format!(
                    "the vault key could not be kept in the Secret Service ({SERVICE} / {account}): {e}"
                )),
            })
    }

    pub fn delete(account: &str) -> Result<bool> {
        match keyring::Entry::new(SERVICE, account).and_then(|e| e.delete_credential()) {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(e) => Err(Error::Msg(format!("Secret Service delete: {e}"))),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::{Found, Key};
    use crate::{Error, Result};

    pub const KIND: &str = "none";
    pub const NOUN: &str = "keystore";

    pub fn read(_account: &str, _interactive: bool) -> Found {
        Found::Unavailable("no keystore on this platform".into())
    }

    pub fn write(_account: &str, _k: &Key) -> Result<()> {
        Err(Error::Locked("no keystore on this platform".into()))
    }

    pub fn delete(_account: &str) -> Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast() -> KdfParams {
        KdfParams {
            m_cost: 8 * 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    #[test]
    fn hex_round_trips_and_never_prints() {
        let k = Key::generate();
        let hex = k.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(Key::from_hex(&hex).unwrap(), k);
        assert_eq!(
            k.pragma_literal().as_str(),
            format!("\"x'{}'\"", hex.as_str())
        );
        assert!(Key::from_hex("abc").is_err());
        assert!(Key::from_hex(&"zz".repeat(32)).is_err());
        assert_eq!(format!("{k:?}"), "Key(…)");
        assert_ne!(Key::generate(), k, "two keys differ");
    }

    #[test]
    fn wrap_round_trips_and_a_wrong_password_fails() {
        let k = Key::generate();
        let blob = wrap(&k, b"transfer-pw", fast()).unwrap();
        assert!(is_wrapped_key(&blob));
        assert_eq!(wrap_params(&blob).unwrap(), fast());
        assert_eq!(unwrap(&blob, b"transfer-pw").unwrap(), k);
        assert!(matches!(unwrap(&blob, b"wrong"), Err(Error::BadPassword)));
        // A changed byte anywhere (header included) fails too.
        for i in [0usize, 12, blob.len() - 1] {
            let mut bad = blob.clone();
            bad[i] ^= 1;
            assert!(unwrap(&bad, b"transfer-pw").is_err(), "byte {i}");
        }
        // A 1.x vault blob is not a wrapped key.
        let v1 = crypto::encrypt(b"x", b"y").unwrap();
        assert!(!is_wrapped_key(&v1));
        assert!(matches!(unwrap(&v1, b"x"), Err(Error::BadFormat)));
    }

    #[test]
    fn a_scratch_folder_gets_a_hashed_account_never_db_key() {
        let home = tempfile::tempdir().unwrap();
        let h = std::fs::canonicalize(home.path()).unwrap();
        let old = h.join(".yoink");
        let new = h.join(".klugutils/data/yoink");
        let real = klug_paths::MapEnv::new()
            .with_var("HOME", &h)
            .with_passwd_home(&h);
        assert_eq!(account_for_in(&real, &old), REAL_ACCOUNT);
        assert_eq!(account_for_in(&real, &new), REAL_ACCOUNT);
        // YOINK_DIR or KLUG_HOME set: never the real account.
        for var in [DIR_VAR, "KLUG_HOME"] {
            let set = real.clone().with_var(var, &new);
            let a = account_for_in(&set, &new);
            assert!(a.starts_with("db-key-") && a.len() == 19, "{var}: {a}");
        }
        // $HOME is not the real home: the passwd database's is.
        let scratch = klug_paths::MapEnv::new()
            .with_var("HOME", &h)
            .with_passwd_home("/nonexistent-home");
        assert_ne!(account_for_in(&scratch, &new), REAL_ACCOUNT);
        // Through the real environment a temp dir is never real.
        assert_ne!(account_for(&new), REAL_ACCOUNT);
    }

    #[test]
    fn the_real_account_never_takes_a_test_keystore() {
        // Whatever the environment says, `db-key` is the platform's.
        assert!(matches!(
            Keystore::for_account(REAL_ACCOUNT).unwrap(),
            Keystore::Platform
        ));
    }

    #[test]
    fn a_test_dir_keystore_reads_writes_and_forgets() {
        let t = tempfile::tempdir().unwrap();
        let r = Keyring {
            store: Keystore::TestDir(t.path().to_path_buf()),
            account: "db-key-0123456789ab".into(),
        };
        assert!(matches!(r.read(false), Found::Missing));
        let k = Key::generate();
        r.write(&k).unwrap();
        assert!(matches!(r.read(false), Found::Key(ref got) if got == &k));
        assert!(r.forget().unwrap());
        assert!(!r.forget().unwrap());
        let real = Keyring {
            store: Keystore::TestDir(t.path().to_path_buf()),
            account: REAL_ACCOUNT.into(),
        };
        assert!(real.forget().is_err(), "the real key is never forgotten");
    }

    #[test]
    fn refusals_say_what_to_run() {
        let a = "db-key-0123456789ab";
        assert_eq!(
            refused(-25293, a).unwrap().to_string(),
            "this build of yoink is not yet allowed to read the vault key from the Keychain (account db-key-0123456789ab); run once in a terminal: yoink store unlock"
        );
        assert_eq!(
            refused(-128, a),
            Some(Refused::NotAllowed { account: a.into() })
        );
        assert!(
            refused(-25308, a)
                .unwrap()
                .to_string()
                .contains("yoink store unlock")
        );
        assert_eq!(refused(-25300, a), None, "not found is not a refusal");
        let none = Keyring {
            store: Keystore::TestNone,
            account: a.into(),
        };
        assert!(matches!(none.read(false), Found::Unavailable(_)));
        assert!(matches!(
            none.write(&Key::generate()),
            Err(Error::Locked(_))
        ));
        let refuse = Keyring {
            store: Keystore::TestRefuse,
            account: a.into(),
        };
        assert!(matches!(
            refuse.read(false),
            Found::Refused(Refused::NotAllowed { .. })
        ));
    }

    /// The real platform keystore, on a hashed scratch account that is
    /// deleted at the end (never `db-key`). Ignored by default: it puts an
    /// item in the login keychain for a moment. Run it by hand with
    /// `cargo test -p yoink-core --features store -- --ignored platform_keystore`.
    #[test]
    #[ignore]
    fn platform_keystore_round_trip_on_a_scratch_account() {
        let dir = tempfile::Builder::new()
            .prefix("yoink-keychain-test")
            .tempdir_in("/tmp")
            .unwrap();
        let account = klug_paths::hashed_account(REAL_ACCOUNT, &klug_paths::canonical(dir.path()));
        assert_ne!(account, REAL_ACCOUNT);
        let r = Keyring {
            store: Keystore::Platform,
            account,
        };
        let _ = r.forget();
        assert!(matches!(r.read(false), Found::Missing));
        let k = Key::generate();
        let wrote = r.write(&k);
        let read_bg = r.read(false);
        let forgot = r.forget();
        wrote.unwrap();
        assert!(
            matches!(read_bg, Found::Key(ref got) if got == &k),
            "{read_bg:?}"
        );
        assert!(forgot.unwrap(), "the scratch item is deleted");
        assert!(matches!(r.read(false), Found::Missing));
    }
}
