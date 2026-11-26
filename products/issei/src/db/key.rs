//! The store's encryption key: 32 random bytes made once and kept as a
//! generic password in the macOS login keychain (service
//! [`SERVICE`]), never in a file. The login keychain is local to this
//! Mac (it never syncs to iCloud) and its ACL names the binary that
//! made the item, so issei is signed with one stable identity
//! (`issei-codesign`, see `scripts/codesign-lib.sh`) and a rebuild
//! keeps reading it; any other process gets the Keychain's prompt.
//!
//! The account is `db-key` for the real store only: `~/.config/issei`
//! or, once moved there, `~/.klugutils/data/issei`, both under the home
//! from the passwd database (not `$HOME`), and only while neither
//! `ISSEI_HOME` nor `KLUG_HOME` is set (the rule is klug-paths'
//! `key_account`, the same for every klugutils product). `$XDG_CONFIG_HOME`
//! never makes a folder real: honouring it would hand a scratch run that
//! sets it the real account. Every other data directory (a scratch
//! `ISSEI_HOME`, a test, another user, an XDG store) uses
//! `db-key-<12 hex of sha256(canonical dir)>`, so nothing run against a
//! scratch store can touch the real key. In a debug build
//! a scratch directory may instead take its key from `ISSEI_TEST_KEY`
//! (64 hex), which is what the tests do; the real store never does, and
//! a release binary ignores the variable.
//!
//! **Every rebuild is a new binary to the Keychain** (Ply found it: with
//! no team ID the item's ACL goes by cdhash, the `issei-codesign`
//! identity notwithstanding). The first read by a new build gets one
//! dialog ("Always Allow" asks for the login password); `install.sh`
//! takes it by opening the store in the foreground, and `issei store
//! unlock` does the same by hand. A call made with `--json` is a
//! program's (Pluck's), so it reads with interaction off
//! ([`set_interactive`]) and a refused read fails at once with
//! [`Refused`], which says what to run, instead of a dialog nobody is
//! there to answer.
//!
//! **On Linux** the key is kept in the Secret Service (gnome-keyring,
//! unlocked at login through PAM: the login keychain's equivalent) under
//! the same service and account, as 64 hex digits (Ply's and Yoink's
//! form), through `keyring` 3 as they do. There is no code signing and
//! no per-binary access list there, so a rebuild reads it with no
//! prompt. Every request is preceded by a read of the default
//! collection's `Locked` property, which never prompts
//! (`db::secret_gate`): a locked keyring is [`Refused::SecretServiceLocked`]
//! and no default keyring [`Refused::NoKeyring`], with nothing asked -
//! only `issei store unlock` at a terminal asks a locked keyring, whose
//! unlock dialog grabs the whole keyboard and pointer. A call with
//! neither stdin nor stderr on a terminal, or with `--json`, waits at
//! most [`BACKGROUND_TIMEOUT`] ([`Refused::Timeout`]), a terminal's
//! [`INTERACTIVE_TIMEOUT`]; after one request that failed or ran out,
//! the process asks nothing more.
//!
//! Without a reachable Keychain or Secret Service the store is not
//! opened ([`NO_SECRET_SERVICE`] on Linux) and no key is made. There is
//! no plaintext fallback and no key file.

use std::path::Path;

use anyhow::Context;

/// The Keychain service every issei key is filed under.
pub const SERVICE: &str = "dev.dhishumb.issei";
/// The account of the real store's key.
pub const REAL_ACCOUNT: &str = "db-key";
/// The debug-only override for scratch stores.
pub const TEST_KEY_VAR: &str = "ISSEI_TEST_KEY";
/// Where the key is kept on this platform, for messages: the Keychain
/// on macOS, the Secret Service on Linux.
pub const KEYSTORE: &str = if cfg!(target_os = "linux") {
    "Secret Service"
} else {
    "Keychain"
};
/// The same as the subject of a message: "this Mac's Keychain" (the
/// words Pluck matches on macOS) or "this machine's Secret Service".
pub const HERE: &str = if cfg!(target_os = "linux") {
    "this machine's Secret Service"
} else {
    "this Mac's Keychain"
};
/// Linux: what a call says when no Secret Service answers on the session
/// bus. The store stays closed and no key is made (Kludge's rule: never
/// a key file, never a key that cannot be kept).
pub const NO_SECRET_SERVICE: &str =
    "no Secret Service (start gnome-keyring); the store stays closed";
/// Linux: how long a program's (`--json`) call waits on the Secret
/// Service before it gives up with [`Refused::Timeout`]. gnome-keyring
/// answers in milliseconds; this bounds a wedged one or an unlock prompt
/// nobody is there to answer.
pub const BACKGROUND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Linux: how long a call made at a terminal waits (`issei store unlock`
/// may be waiting on a person typing the keyring's password).
pub const INTERACTIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The Keychain holds the key but did not hand it over. Each is one
/// line naming the account and what to do; a program (Pluck) matches
/// the start of the line, so the wording is part of the CLI contract.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// `errSecAuthFailed` (or the dialog cancelled): this binary is not
    /// on the item's access list, a rebuild that nobody has allowed
    /// yet.
    #[error(
        "this build of issei is not yet allowed to read the store key from the Keychain (account {account}); run once in a terminal: issei store unlock"
    )]
    NotAllowed { account: String },
    /// `errSecInteractionNotAllowed`: the login keychain is locked (or
    /// there is no session to ask in) and the call may not ask.
    #[error(
        "the login keychain is locked, so the store key cannot be read (account {account}); unlock it and run issei again"
    )]
    Locked { account: String },
    /// Linux: the Secret Service's keyring is locked (or its unlock
    /// prompt was dismissed). Nothing was asked.
    #[error(
        "the Secret Service is locked, so the store key cannot be read (account {account}); unlock the login keyring, or run in a terminal: issei store unlock"
    )]
    SecretServiceLocked { account: String },
    /// Linux: the Secret Service has no default keyring; keeping a key
    /// would raise the dialog that makes one. Nothing was asked.
    #[error(
        "the Secret Service has no default keyring, so the store key cannot be kept (account {account}); to make one run in a terminal: issei store unlock"
    )]
    NoKeyring { account: String },
    /// Linux: a program's call, and the Secret Service did not answer in
    /// [`BACKGROUND_TIMEOUT`].
    #[error(
        "the Secret Service did not answer within {secs}s (account {account}); run once in a terminal: issei store unlock"
    )]
    Timeout { account: String, secs: u64 },
}

/// Whether a call made with these arguments is a program's: `--json`
/// anywhere before a `--`. Such a call never gets a Keychain dialog.
pub fn non_interactive<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    args.into_iter()
        .take_while(|a| a.as_ref() != "--")
        .any(|a| a.as_ref() == "--json")
}

/// Whether this process's keystore calls are a person's: on macOS, no
/// `--json` (unchanged: a program's call reads with dialogs off); on
/// Linux also stdin or stderr on a terminal, so a headless call without
/// `--json` (a script, a service) is bounded like a program's.
pub fn interactive_for<I, S>(args: I, stdin_tty: bool, stderr_tty: bool) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let person = !non_interactive(args);
    if cfg!(target_os = "linux") {
        person && (stdin_tty || stderr_tty)
    } else {
        person
    }
}

/// Whether the Keychain may put up a dialog for this process (a
/// locked keychain's password, a new build's "Always Allow"). Off, a
/// read the item's access list does not allow fails at once.
pub fn set_interactive(allowed: bool) {
    keychain::set_interactive(allowed);
}

/// Linux: whether this process may ask a locked (or missing) keyring, so
/// that the Secret Service raises its unlock dialog: only `issei store
/// unlock` run at a terminal. Off until set; everything else refuses a
/// locked keyring without asking. (No effect on macOS.)
pub fn allow_unlock_prompt(allowed: bool) {
    keychain::allow_unlock_prompt(allowed);
}

/// A 32-byte raw key, as SQLCipher takes it: `x'<64 hex>'`.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; 32]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    pub fn from_hex(hex: &str) -> anyhow::Result<Self> {
        let hex = hex.trim();
        anyhow::ensure!(hex.len() == 64, "a key is 64 hex digits");
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).context("a key is hex")?;
        }
        Ok(Self(out))
    }

    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The `PRAGMA key` / `ATTACH … KEY` literal for this key.
    pub fn pragma_literal(&self) -> String {
        format!("\"x'{}'\"", self.to_hex())
    }

    /// 32 bytes from the system's random source.
    pub fn generate() -> anyhow::Result<Self> {
        use std::io::Read;
        let mut out = [0u8; 32];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut out))
            .context("read /dev/urandom")?;
        Ok(Self(out))
    }
}

/// Where a store's key came from, for messages and the doctor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The platform's keystore: the Keychain, or the Secret Service.
    Keychain,
    /// `ISSEI_TEST_KEY` (debug builds, scratch directories only).
    Test,
}

/// The variable that moves the store anywhere (`db::store_root`); set,
/// no folder is the real one.
pub const HOME_VAR: &str = "ISSEI_HOME";

/// The Keychain account for the store under `root`: [`REAL_ACCOUNT`]
/// for the user's real folder, old (`~/.config/issei`) or new
/// (`~/.klugutils/data/issei`), under the passwd database's home, with
/// neither `ISSEI_HOME` nor `KLUG_HOME` set; else
/// `db-key-<12 hex of sha256(canonical root)>`, the hash issei has
/// always used.
pub fn account_for(root: &Path) -> String {
    account_for_in(&klug_paths::System, root)
}

/// [`account_for`] with the environment and the passwd database's home
/// given (tests inject both).
pub fn account_for_in(env: &dyn klug_paths::Env, root: &Path) -> String {
    let override_set = env.var_os(HOME_VAR).is_some();
    klug_paths::key_account_in(
        env,
        klug_paths::Product::Issei,
        REAL_ACCOUNT,
        root,
        override_set,
    )
}

/// Whether `root` is the real store (its key is the real one).
pub fn is_real(root: &Path) -> bool {
    account_for(root) == REAL_ACCOUNT
}

/// The key for the store under `root`: the test override when it
/// applies, else the Keychain item, made on first use.
pub fn load_or_create(root: &Path) -> anyhow::Result<(Key, Source)> {
    let account = account_for(root);
    if let Some(k) = test_key(&account)? {
        return Ok((k, Source::Test));
    }
    let k = keychain::load_or_create(&account)?;
    Ok((k, Source::Keychain))
}

/// The key for the store under `root` if one is kept; never makes one.
pub fn load(root: &Path) -> anyhow::Result<Option<Key>> {
    let account = account_for(root);
    if let Some(k) = test_key(&account)? {
        return Ok(Some(k));
    }
    keychain::load(&account)
}

/// Keep `k` as the key of the store under `root` (`store recover`),
/// over whatever is there.
pub fn store(root: &Path, k: &Key) -> anyhow::Result<()> {
    let account = account_for(root);
    if test_key(&account)?.is_some() {
        return Ok(());
    }
    keychain::store(&account, k)
}

/// The key again, read back from where it is kept (never generated):
/// what a migration checks with before it lets the plaintext go.
pub fn reload(root: &Path) -> anyhow::Result<Key> {
    let account = account_for(root);
    if let Some(k) = test_key(&account)? {
        return Ok(k);
    }
    keychain::load(&account)?.context("the key was not kept in the Keychain")
}

/// Forget the key of a *scratch* store (never the real one): what a
/// test or a scratch run does when it is done.
pub fn forget(root: &Path) -> anyhow::Result<bool> {
    let account = account_for(root);
    anyhow::ensure!(
        account != REAL_ACCOUNT,
        "refusing to forget the real store's key"
    );
    if test_key(&account)?.is_some() {
        return Ok(false);
    }
    keychain::delete(&account)
}

/// The debug-only test key, for a scratch account only.
fn test_key(account: &str) -> anyhow::Result<Option<Key>> {
    if !cfg!(debug_assertions) || account == REAL_ACCOUNT {
        return Ok(None);
    }
    match std::env::var(TEST_KEY_VAR) {
        Ok(hex) if !hex.trim().is_empty() => Key::from_hex(&hex)
            .map(Some)
            .with_context(|| TEST_KEY_VAR.to_string()),
        _ => Ok(None),
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    use std::sync::Once;

    use anyhow::Context;
    use keyring_core::Entry;

    use super::{Key, SERVICE, refused};

    fn init_store() -> anyhow::Result<()> {
        static ONCE: Once = Once::new();
        let mut err = None;
        ONCE.call_once(
            || match apple_native_keyring_store::keychain::Store::new_with_configuration(
                &std::collections::HashMap::new(),
            ) {
                Ok(s) => keyring_core::set_default_store(s),
                Err(e) => err = Some(e),
            },
        );
        match err {
            Some(e) => Err(anyhow::anyhow!("the login keychain is not reachable: {e}")),
            None if keyring_core::get_default_store().is_none() => {
                Err(anyhow::anyhow!("the login keychain is not reachable"))
            }
            None => Ok(()),
        }
    }

    fn entry(account: &str) -> anyhow::Result<Entry> {
        init_store()?;
        Entry::new(SERVICE, account).map_err(|e| anyhow::anyhow!("keychain entry: {e}"))
    }

    pub fn load(account: &str) -> anyhow::Result<Option<Key>> {
        match entry(account)?.get_secret() {
            Ok(bytes) => {
                let arr: [u8; 32] = bytes
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("the Keychain item is not a 32-byte key"))?;
                Ok(Some(Key(arr)))
            }
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => match os_status(&e).and_then(|c| refused(c, account)) {
                Some(r) => Err(r.into()),
                None => Err(anyhow::anyhow!(
                    "the store's key could not be read from the Keychain ({SERVICE} / {account}): {e}"
                )),
            },
        }
    }

    /// The OSStatus behind a keyring error, when there is one.
    fn os_status(e: &keyring_core::Error) -> Option<i32> {
        match e {
            keyring_core::Error::PlatformFailure(err)
            | keyring_core::Error::NoStorageAccess(err) => err
                .downcast_ref::<security_framework::base::Error>()
                .map(|e| e.code()),
            _ => None,
        }
    }

    pub fn allow_unlock_prompt(_allowed: bool) {}

    pub fn set_interactive(allowed: bool) {
        // SAFETY: a plain per-process flag in the Security framework;
        // no pointers cross.
        unsafe {
            security_framework_sys::keychain::SecKeychainSetUserInteractionAllowed(u8::from(
                allowed,
            ));
        }
    }

    pub fn store(account: &str, k: &Key) -> anyhow::Result<()> {
        entry(account)?.set_secret(&k.0).map_err(|e| {
            anyhow::anyhow!("the store's key could not be kept in the Keychain: {e}")
        })?;
        // Read back: the store is only ever encrypted with a key the
        // Keychain really holds.
        let back = load(account)?.context("the key was not kept in the Keychain")?;
        anyhow::ensure!(&back == k, "the Keychain gave back a different key");
        Ok(())
    }

    pub fn load_or_create(account: &str) -> anyhow::Result<Key> {
        if let Some(k) = load(account)? {
            return Ok(k);
        }
        let k = Key::generate()?;
        store(account, &k)?;
        Ok(k)
    }

    pub fn delete(account: &str) -> anyhow::Result<bool> {
        match entry(account)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring_core::Error::NoEntry) => Ok(false),
            Err(e) => Err(anyhow::anyhow!("keychain delete: {e}")),
        }
    }
}

/// The error for a Secret Service request the gate did not make, or that
/// had no answer in `bound`: a [`Refused`] line naming the fix, or the
/// earlier failure's line again. (Linux; pure, so pinned everywhere.)
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn asked_error<E>(account: &str, a: &crate::db::secret_gate::Asked<E>) -> anyhow::Error {
    use crate::db::secret_gate::{Asked, Blocked, State};
    let account = account.to_string();
    match a {
        Asked::Blocked(Blocked::Earlier(why)) => anyhow::anyhow!("{why}"),
        Asked::Blocked(Blocked::Now(State::Locked)) => {
            Refused::SecretServiceLocked { account }.into()
        }
        Asked::Blocked(Blocked::Now(State::NoKeyring)) => Refused::NoKeyring { account }.into(),
        Asked::Blocked(Blocked::Now(_)) => Refused::Timeout {
            account,
            secs: crate::db::secret_gate::PROBE_TIMEOUT.as_secs(),
        }
        .into(),
        Asked::NoAnswer(bound) => Refused::Timeout {
            account,
            secs: bound.as_secs(),
        }
        .into(),
        Asked::Failed(..) => anyhow::anyhow!("the Secret Service request failed"),
    }
}

/// The [`Refused`] an OSStatus from a read means, if it is one:
/// `errSecAuthFailed` (-25293) and `errSecUserCanceled` (-128) are a
/// binary the item does not allow, `errSecInteractionNotAllowed`
/// (-25308) a locked keychain that may not ask. (macOS only; the tests
/// pin the words everywhere.)
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn refused(code: i32, account: &str) -> Option<Refused> {
    let account = account.to_string();
    match code {
        -25293 | -128 => Some(Refused::NotAllowed { account }),
        -25308 => Some(Refused::Locked { account }),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
mod keychain {
    //! The Secret Service, through `keyring` 3 (as Ply and Yoink). The
    //! item holds the key as 64 hex digits; 32 raw bytes read too.

    use std::sync::atomic::{AtomicBool, Ordering};

    use anyhow::Context;

    use super::{
        BACKGROUND_TIMEOUT, INTERACTIVE_TIMEOUT, Key, NO_SECRET_SERVICE, Refused, SERVICE,
    };
    use crate::db::secret_gate::{Asked, Gate};

    /// Off for a program's call (`--json`, or no terminal on stdin or
    /// stderr): every call is then bounded by [`BACKGROUND_TIMEOUT`].
    static INTERACTIVE: AtomicBool = AtomicBool::new(true);
    /// `issei store unlock` at a terminal: may ask a locked keyring.
    static UNLOCK: AtomicBool = AtomicBool::new(false);
    /// This process's gate (`db::secret_gate`).
    static GATE: Gate = Gate::new();

    pub fn set_interactive(allowed: bool) {
        INTERACTIVE.store(allowed, Ordering::Relaxed);
    }

    pub fn allow_unlock_prompt(allowed: bool) {
        UNLOCK.store(allowed, Ordering::Relaxed);
    }

    /// Run `f` against the Secret Service through the gate: only while
    /// the default collection reads unlocked (or there is no Secret
    /// Service, where `f` fails at once), on a thread of its own, at most
    /// [`INTERACTIVE_TIMEOUT`] for a person at a terminal and
    /// [`BACKGROUND_TIMEOUT`] for a program. A call that times out is
    /// left to finish on its thread, and the gate asks nothing more.
    fn call<T: Send + 'static>(
        account: &str,
        f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let bound = if INTERACTIVE.load(Ordering::Relaxed) {
            INTERACTIVE_TIMEOUT
        } else {
            BACKGROUND_TIMEOUT
        };
        let out = GATE.ask(
            "issei-keyring",
            UNLOCK.load(Ordering::Relaxed),
            bound,
            crate::db::secret_gate::probe,
            f,
            |a| match a {
                Asked::Failed(e, _) => format!("{e:#}"),
                other => super::asked_error(account, other).to_string(),
            },
        );
        out.map_err(|a| match a {
            Asked::Failed(e, _) => e,
            other => super::asked_error(account, &other),
        })
    }

    /// A keyring error in the words a person can act on.
    fn plain(account: &str, what: &str, e: keyring::Error) -> anyhow::Error {
        match e {
            keyring::Error::NoStorageAccess(_) => Refused::SecretServiceLocked {
                account: account.to_string(),
            }
            .into(),
            keyring::Error::PlatformFailure(err) => {
                anyhow::anyhow!("{NO_SECRET_SERVICE} ({SERVICE} / {account}: {err})")
            }
            e => anyhow::anyhow!(
                "the store's key could not be {what} the Secret Service ({SERVICE} / {account}): {e}"
            ),
        }
    }

    fn entry(account: &str) -> Result<keyring::Entry, keyring::Error> {
        keyring::Entry::new(SERVICE, account)
    }

    /// The item's bytes as a key: 64 hex digits, or 32 raw bytes.
    fn parse(bytes: &[u8]) -> anyhow::Result<Key> {
        if let Ok(arr) = <[u8; 32]>::try_from(bytes) {
            return Ok(Key(arr));
        }
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| Key::from_hex(s).ok())
            .context("the Secret Service item is not a 32-byte key")
    }

    pub fn load(account: &str) -> anyhow::Result<Option<Key>> {
        let acct = account.to_string();
        call(account, move || {
            match entry(&acct).and_then(|e| e.get_secret()) {
                Ok(bytes) => parse(&bytes).map(Some),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(plain(&acct, "read from", e)),
            }
        })
    }

    pub fn store(account: &str, k: &Key) -> anyhow::Result<()> {
        let acct = account.to_string();
        let hex = k.to_hex();
        call(account, move || {
            entry(&acct)
                .and_then(|e| e.set_secret(hex.as_bytes()))
                .map_err(|e| plain(&acct, "kept in", e))
        })?;
        // Read back: the store is only ever encrypted with a key the
        // Secret Service really holds.
        let back = load(account)?.context("the key was not kept in the Secret Service")?;
        anyhow::ensure!(&back == k, "the Secret Service gave back a different key");
        Ok(())
    }

    pub fn load_or_create(account: &str) -> anyhow::Result<Key> {
        if let Some(k) = load(account)? {
            return Ok(k);
        }
        let k = Key::generate()?;
        store(account, &k)?;
        Ok(k)
    }

    pub fn delete(account: &str) -> anyhow::Result<bool> {
        let acct = account.to_string();
        call(account, move || {
            match entry(&acct).and_then(|e| e.delete_credential()) {
                Ok(()) => Ok(true),
                Err(keyring::Error::NoEntry) => Ok(false),
                Err(e) => Err(plain(&acct, "deleted from", e)),
            }
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod keychain {
    use super::Key;

    fn none<T>() -> anyhow::Result<T> {
        anyhow::bail!(
            "the store's key lives in the macOS Keychain or the Secret Service; there is none here"
        )
    }

    pub fn set_interactive(_allowed: bool) {}

    pub fn allow_unlock_prompt(_allowed: bool) {}

    pub fn load(_account: &str) -> anyhow::Result<Option<Key>> {
        none()
    }

    pub fn load_or_create(_account: &str) -> anyhow::Result<Key> {
        none()
    }

    pub fn store(_account: &str, _k: &Key) -> anyhow::Result<()> {
        none()
    }

    pub fn delete(_account: &str) -> anyhow::Result<bool> {
        none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_the_literal_is_a_raw_key() {
        let k = Key::generate().unwrap();
        let hex = k.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(Key::from_hex(&hex).unwrap(), k);
        assert_eq!(k.pragma_literal(), format!("\"x'{hex}'\""));
        assert!(Key::from_hex("abc").is_err());
        assert_eq!(format!("{k:?}"), "Key(…)", "a key never prints");
    }

    #[test]
    fn a_scratch_dir_gets_its_own_account_and_the_test_key() {
        let dir = tempfile::tempdir().unwrap();
        let account = account_for(dir.path());
        assert!(account.starts_with("db-key-"), "{account}");
        assert_eq!(account.len(), "db-key-".len() + 12, "{account}");
        assert_eq!(account, account_for(dir.path()), "stable");
        assert_ne!(account, account_for(std::env::temp_dir().as_path()));
        assert!(!is_real(dir.path()));
        // The tests run with ISSEI_TEST_KEY set (.cargo/config.toml).
        let (k, src) = load_or_create(dir.path()).unwrap();
        assert_eq!(src, Source::Test);
        assert_eq!(reload(dir.path()).unwrap(), k);
        assert!(!forget(dir.path()).unwrap(), "nothing kept for a test key");
    }

    /// The formula issei filed scratch keys under before klug-paths:
    /// sha256 of the canonical dir, the first six bytes in hex.
    fn hash_as_before(dir: &Path) -> String {
        let canon = std::fs::canonicalize(dir).unwrap();
        let d = ring::digest::digest(&ring::digest::SHA256, canon.as_os_str().as_encoded_bytes());
        let hex: String = d.as_ref()[..6].iter().map(|b| format!("{b:02x}")).collect();
        format!("db-key-{hex}")
    }

    #[test]
    fn the_old_and_the_new_real_folder_get_db_key() {
        let home = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(home.path()).unwrap();
        let old = home.join(".config").join("issei");
        let new = home.join(".klugutils").join("data").join("issei");
        let env = klug_paths::MapEnv::new()
            .with_var("HOME", &home)
            .with_passwd_home(&home);
        // Before either exists (the account a first open would use) and after.
        assert_eq!(account_for_in(&env, &old), REAL_ACCOUNT);
        assert_eq!(account_for_in(&env, &new), REAL_ACCOUNT);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(account_for_in(&env, &old), REAL_ACCOUNT);
        assert_eq!(account_for_in(&env, &new), REAL_ACCOUNT);
        // `$HOME` is not the real home: the passwd database's is.
        let elsewhere = klug_paths::MapEnv::new()
            .with_var("HOME", &home)
            .with_passwd_home("/nonexistent-home");
        assert_eq!(account_for_in(&elsewhere, &old), hash_as_before(&old));
        assert_eq!(account_for_in(&elsewhere, &new), hash_as_before(&new));
        // ISSEI_HOME or KLUG_HOME set: never the real account, even on
        // the real folder.
        for var in [HOME_VAR, "KLUG_HOME"] {
            let set = env.clone().with_var(var, &old);
            assert_eq!(account_for_in(&set, &old), hash_as_before(&old), "{var}");
            assert_eq!(account_for_in(&set, &new), hash_as_before(&new), "{var}");
        }
        // XDG_CONFIG_HOME moves the store but never makes it real.
        let xdg = home.join("xdg");
        std::fs::create_dir_all(xdg.join("issei")).unwrap();
        let env_xdg = env.clone().with_var("XDG_CONFIG_HOME", &xdg);
        assert_eq!(
            account_for_in(&env_xdg, &xdg.join("issei")),
            hash_as_before(&xdg.join("issei"))
        );
        assert_eq!(account_for_in(&env_xdg, &old), REAL_ACCOUNT);
    }

    #[test]
    fn a_scratch_folder_keeps_the_hash_it_always_had() {
        let home = tempfile::tempdir().unwrap();
        let env = klug_paths::MapEnv::new()
            .with_var("HOME", home.path())
            .with_passwd_home(home.path());
        let scratch = home.path().join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let a = account_for_in(&env, &scratch);
        assert_eq!(a, hash_as_before(&scratch));
        assert_eq!(a.len(), "db-key-".len() + 12, "{a}");
        // The same through the real environment (the tests' passwd home
        // is never a temp dir).
        assert_eq!(account_for(&scratch), a);
        // A pinned value (`printf %s /private/tmp/issei-scratch |
        // shasum -a 256`): the bytes hashed are the canonical path's.
        assert_eq!(
            klug_paths::hashed_account(REAL_ACCOUNT, Path::new("/private/tmp/issei-scratch")),
            "db-key-725700254917"
        );
    }

    #[test]
    fn the_real_account_never_takes_the_test_key() {
        assert!(test_key(REAL_ACCOUNT).unwrap().is_none());
        assert!(test_key("db-key-0123456789ab").unwrap().is_some());
    }

    #[test]
    fn a_json_call_is_a_program_s_and_a_refused_read_says_what_to_run() {
        assert!(non_interactive(["issei", "list", "--json"]));
        assert!(non_interactive([
            "issei", "launch", "demo", "--json", "--force"
        ]));
        assert!(!non_interactive(["issei", "list"]));
        assert!(!non_interactive(["issei"]));
        assert!(!non_interactive(["issei", "store", "unlock"]));
        assert!(
            !non_interactive(["issei", "env", "set", "demo", "api", "K", "--", "--json"]),
            "after -- it is a value"
        );
        let a = "db-key-0123456789ab";
        assert_eq!(
            refused(-25293, a).unwrap().to_string(),
            "this build of issei is not yet allowed to read the store key from the Keychain (account db-key-0123456789ab); run once in a terminal: issei store unlock"
        );
        assert_eq!(
            refused(-128, a),
            Some(Refused::NotAllowed { account: a.into() })
        );
        assert_eq!(
            refused(-25308, a).unwrap().to_string(),
            "the login keychain is locked, so the store key cannot be read (account db-key-0123456789ab); unlock it and run issei again"
        );
        assert_eq!(refused(-25300, a), None, "not found is not a refusal");
        assert_eq!(refused(0, a), None);
        // Through anyhow the line is the whole message (main prints `{e:#}`).
        let e: anyhow::Error = Refused::Locked { account: a.into() }.into();
        assert!(format!("{e:#}").starts_with("the login keychain is locked"));
    }

    /// The Linux lines (a program matches their starts, as it does the
    /// Keychain's), pinned on every platform.
    #[test]
    fn the_secret_service_lines_say_what_to_do() {
        let a = "db-key-0123456789ab";
        assert_eq!(
            NO_SECRET_SERVICE,
            "no Secret Service (start gnome-keyring); the store stays closed"
        );
        assert_eq!(
            Refused::SecretServiceLocked { account: a.into() }.to_string(),
            "the Secret Service is locked, so the store key cannot be read (account db-key-0123456789ab); unlock the login keyring, or run in a terminal: issei store unlock"
        );
        assert_eq!(
            Refused::NoKeyring { account: a.into() }.to_string(),
            "the Secret Service has no default keyring, so the store key cannot be kept (account db-key-0123456789ab); to make one run in a terminal: issei store unlock"
        );
        assert_eq!(
            Refused::Timeout {
                account: a.into(),
                secs: BACKGROUND_TIMEOUT.as_secs()
            }
            .to_string(),
            "the Secret Service did not answer within 5s (account db-key-0123456789ab); run once in a terminal: issei store unlock"
        );
        if cfg!(target_os = "linux") {
            assert_eq!(HERE, "this machine's Secret Service");
        } else {
            assert_eq!(HERE, "this Mac's Keychain", "Pluck matches these words");
        }
    }

    /// Linux: a call with no terminal on stdin or stderr is a program's,
    /// `--json` or not (its requests are bounded); macOS keeps `--json`
    /// as the only rule.
    #[test]
    fn a_headless_call_is_a_program_s_on_linux() {
        assert!(interactive_for(["issei", "list"], true, true));
        assert!(interactive_for(["issei", "list"], false, true));
        assert!(interactive_for(["issei", "list"], true, false));
        assert!(!interactive_for(["issei", "list", "--json"], true, true));
        assert_eq!(
            interactive_for(["issei", "list"], false, false),
            !cfg!(target_os = "linux"),
            "headless without --json"
        );
    }

    /// A request the gate did not make is the line naming the fix; an
    /// earlier failure's line is repeated as it was.
    #[test]
    fn a_refused_keyring_request_names_the_fix() {
        use crate::db::secret_gate::{Asked, Blocked, State};
        let a = "db-key-0123456789ab";
        let line = |x: Asked<()>| format!("{:#}", asked_error(a, &x));
        assert!(
            line(Asked::Blocked(Blocked::Now(State::Locked)))
                .starts_with("the Secret Service is locked"),
            "Pluck matches this start"
        );
        assert!(
            line(Asked::Blocked(Blocked::Now(State::NoKeyring)))
                .starts_with("the Secret Service has no default keyring")
        );
        assert_eq!(
            line(Asked::Blocked(Blocked::Now(State::NoAnswer))),
            "the Secret Service did not answer within 2s (account db-key-0123456789ab); run once in a terminal: issei store unlock"
        );
        assert_eq!(
            line(Asked::NoAnswer(BACKGROUND_TIMEOUT)),
            "the Secret Service did not answer within 5s (account db-key-0123456789ab); run once in a terminal: issei store unlock"
        );
        assert_eq!(
            line(Asked::Blocked(Blocked::Earlier("an earlier line".into()))),
            "an earlier line"
        );
    }

    /// The real keystore (the login keychain, or on Linux the Secret
    /// Service) on a hashed scratch account that is deleted at the end,
    /// never `db-key`. Ignored: it writes an item for a moment. On Linux
    /// run it inside `dbus-run-session` with a scratch gnome-keyring
    /// (docs/linux.md in klugutils), never against the login one:
    /// `cargo test --lib -- --ignored platform_keystore`.
    #[test]
    #[ignore]
    fn platform_keystore_round_trip_on_a_scratch_account() {
        let dir = tempfile::tempdir().unwrap();
        let account = account_for(dir.path());
        assert!(account.starts_with("db-key-"), "{account}");
        let _ = keychain::delete(&account);
        assert!(keychain::load(&account).unwrap().is_none());
        let k = keychain::load_or_create(&account).unwrap();
        assert_eq!(keychain::load(&account).unwrap().as_ref(), Some(&k));
        assert_eq!(keychain::load_or_create(&account).unwrap(), k, "kept");
        // A program's read (bounded on Linux, no dialog on macOS).
        set_interactive(false);
        let bg = keychain::load(&account);
        set_interactive(true);
        assert_eq!(bg.unwrap().as_ref(), Some(&k));
        assert!(keychain::delete(&account).unwrap());
        assert!(!keychain::delete(&account).unwrap());
        assert!(keychain::load(&account).unwrap().is_none());
    }
}
