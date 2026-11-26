//! At-rest encryption for the persisted files (`items.json`, the image
//! blobs, `notes.json`, `secrets.json`, `artifactory.json`).
//!
//! - Key: 32 random bytes, made once per data dir and kept in the macOS
//!   login keychain as a generic password: service `dev.dhishumb.pluck`,
//!   account `db-key` for the default `~/.pluck`, `db-key-<12 hex>` for
//!   any other data dir (`paths::key_account`), so a scratch
//!   `$PLUCK_HOME` never touches the user's item. No key file on disk.
//!   Up to 3.16 the key lived in `~/.pluck/.key` because ad hoc
//!   `cargo run` builds change the binary identity and the Keychain then
//!   refuses the item; every installed binary is now signed with the
//!   stable `pluck-codesign` identity (`scripts/codesign-lib.sh`), whose
//!   designated requirement survives rebuilds, so the item's ACL keeps
//!   trusting it. Dev builds against a scratch dir make their own item
//!   (or use `PLUCK_TEST_KEY`, debug builds only).
//! - Accessibility: `keyring_core`'s macOS store writes to the login
//!   keychain (a file-based keychain, never iCloud synced, locked when
//!   the user's session locks it). `WhenUnlockedThisDeviceOnly` exists
//!   only for the data-protection keychain, which needs an entitlement a
//!   self-signed binary cannot carry, so it is not set.
//! - Migration (`resolve`): a `.key` left by 3.16 or earlier is written
//!   into the item, read back, proved against an existing encrypted file,
//!   and only then deleted. Any failure keeps `.key` and keeps using it.
//! - No Keychain and no `.key`: the store stays closed (nothing is read,
//!   moved aside or written). Never plaintext, never a new key file.
//! - Encrypted data with no item, or an item that does not open it: the
//!   store stays closed and nothing is overwritten (`pluck store recover`
//!   or `pluck store import` restores it).
//! - Every rebuild is a new binary to the Keychain (3.17.1; Ply 3.0.x
//!   found it): with no team ID, macOS files the item's access by cdhash,
//!   so a new build reads it only after one dialog ("Always Allow" asks
//!   for the login password). So the data key is read with Keychain
//!   dialogs off (`SecKeychainSetUserInteractionAllowed(false)`) and at
//!   most `QUIET_BOUND` (5 s): a read that would have asked fails, and
//!   the store stays closed with `LOCKED_LINE`. Only `pluck store
//!   unlock`, typed in a terminal (the installer runs it in the
//!   foreground), allows the dialog (`allow_keychain_ui`). Secret values
//!   (service `Pluck`) are read as before, when the user picks one.
//! - Linux (the Secret Service): every call, the data key's and the Secret
//!   values', goes through `secret_service::GATE` first (`os_store`): it
//!   reads whether the default collection is locked, which never prompts,
//!   and refuses while it is locked or missing, so the unlock dialog
//!   (gcr-prompter, which grabs the keyboard and pointer) never comes up
//!   from the daemon. Each call runs for at most `QUIET_BOUND`, and after
//!   one that failed or did not answer the process asks nothing more.
//!   Only `pluck store unlock` in a terminal asks.
//! - AEAD: XChaCha20-Poly1305 with a fresh random 24-byte nonce per write.
//! - File format: `b"HRDR1\0" | nonce(24) | ciphertext+tag`.
//!
//! `decrypt` returns `None` for any input that doesn't start with the magic
//! header — callers can use that to fall back to a legacy plaintext-JSON
//! parse for one-time migration.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const MAGIC: &[u8; 6] = b"HRDR1\0";
const NONCE_LEN: usize = 24;
/// The pre-3.17 key file, read only to move it into the Keychain.
pub(crate) const KEY_FILE: &str = ".key";
/// Keychain service of the data key (the Secret values keep theirs,
/// `brand::KEYCHAIN_SERVICE`).
pub const KEY_SERVICE: &str = crate::brand::DATA_KEY_SERVICE;
/// Debug builds only, and only with `$PLUCK_HOME` set: 64 hex digits used
/// as the key instead of the Keychain (the end-to-end tests). A release
/// build ignores it.
#[cfg_attr(test, allow(dead_code))]
pub const TEST_KEY_ENV: &str = "PLUCK_TEST_KEY";

/// The one line a store whose key the Keychain did not hand over
/// without a dialog shows: in the panel, `pluck doctor` and the log.
#[cfg(not(target_os = "linux"))]
pub const LOCKED_LINE: &str = "Pluck's data is locked: run `pluck store unlock` in a terminal";
/// Linux (3.38.0): the Secret Service did not hand the key over without
/// a dialog (its keyring locked or missing, none running, or no answer
/// within `QUIET_BOUND`); `KeyState::why` says which. Pluck never makes a
/// key it cannot keep, and never writes one to a file.
#[cfg(target_os = "linux")]
pub const LOCKED_LINE: &str = "Pluck's data is locked: the Secret Service did not hand over its \
     key without a dialog (keyring locked, or none running); run `pluck store unlock` in a \
     terminal, then `pluck daemon restart`";
/// How long a data-key call with dialogs off may take before Pluck gives
/// up on it (securityd answers in milliseconds; this bounds a wedged one).
pub const QUIET_BOUND: Duration = Duration::from_secs(5);

/// Whether a data-key call may put up a Keychain dialog (`pluck store
/// unlock` only). Off by default: the daemon, `pluck doctor` and every
/// other reader never ask.
static INTERACTIVE: AtomicBool = AtomicBool::new(false);

/// Allow (or stop allowing) the Keychain's dialog for the data key in this
/// process.
pub fn allow_keychain_ui(on: bool) {
    INTERACTIVE.store(on, Ordering::SeqCst);
}

fn keychain_ui_allowed() -> bool {
    INTERACTIVE.load(Ordering::SeqCst)
}

/// The data files whose header proves a key: the first that exists and
/// is encrypted is decrypted with a candidate key before anything is
/// deleted or trusted.
pub const PROBE_FILES: &[&str] = &[
    "items.json",
    "notes.json",
    "secrets.json",
    "artifactory.json",
];

/// A Keychain (or a test double): generic passwords by service and
/// account. Errors are short descriptions without any secret material.
pub trait Vault {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String>;
    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), String>;
    /// Ok when there was nothing to delete.
    fn delete(&self, service: &str, account: &str) -> Result<(), String>;
}

/// The OS keychain: the login keychain on macOS (through `keyring_core`),
/// the Secret Service on Linux (3.38.0, through `keyring` 3, as plyd and
/// Yoink). The same service and account names on both.
pub struct Keychain;

/// Set up the OS store once per process (`keyring_core`'s default store;
/// nothing to set up for the Secret Service, which is reached per call).
pub fn keychain_ready() -> Result<(), String> {
    os_store::ready()
}

/// What the store is called in a line the user reads.
#[cfg(not(target_os = "linux"))]
pub const STORE_NAME: &str = "the Keychain";
#[cfg(target_os = "linux")]
pub const STORE_NAME: &str = "the Secret Service";
/// The same, at the start of a note (`Keychain (account db-key)`).
#[cfg(not(target_os = "linux"))]
const KC: &str = "Keychain";
#[cfg(target_os = "linux")]
const KC: &str = "Secret Service";

/// What a read of an item that is not there says.
#[cfg(not(target_os = "linux"))]
pub const MISSING_ITEM: &str = "no such Keychain item";
#[cfg(target_os = "linux")]
pub const MISSING_ITEM: &str = "no such Secret Service item";

/// A keychain error in words, never with the item's bytes.
#[cfg(not(target_os = "linux"))]
pub fn describe(e: keyring_core::Error) -> String {
    use keyring_core::Error as E;
    match e {
        E::NoStorageAccess(p) => format!("no access to the Keychain: {p}"),
        E::PlatformFailure(p) => format!("Keychain failure: {p}"),
        E::NoEntry => MISSING_ITEM.into(),
        E::BadEncoding(_) | E::BadDataFormat(..) => "the Keychain item is not text".into(),
        E::NoDefaultStore => "no Keychain on this platform".into(),
        E::Ambiguous(v) => format!("{} Keychain items match", v.len()),
        other => other.to_string(),
    }
}

/// A Secret Service error in words, never with the item's bytes.
#[cfg(target_os = "linux")]
pub fn describe(e: keyring::Error) -> String {
    use keyring::Error as E;
    match e {
        E::NoStorageAccess(p) => format!("no Secret Service ({p})"),
        E::PlatformFailure(p) => format!("no Secret Service ({p})"),
        E::NoEntry => MISSING_ITEM.into(),
        E::BadEncoding(_) => "the Secret Service item is not text".into(),
        E::Ambiguous(v) => format!("{} Secret Service items match", v.len()),
        other => other.to_string(),
    }
}

/// Generic passwords by service and account in the OS store, with "not
/// there" as `None` (get) or Ok (delete). The one place that knows which
/// store this platform has; `Keychain` and `secrets` go through it.
pub(crate) mod os_store {
    #[cfg(not(target_os = "linux"))]
    pub fn ready() -> Result<(), String> {
        use std::sync::OnceLock;
        static READY: OnceLock<Result<(), String>> = OnceLock::new();
        READY
            .get_or_init(|| crate::secrets::pick_default_store().map_err(super::describe))
            .clone()
    }

    #[cfg(target_os = "linux")]
    pub fn ready() -> Result<(), String> {
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn entry(service: &str, account: &str) -> Result<keyring_core::Entry, String> {
        ready()?;
        keyring_core::Entry::new(service, account).map_err(super::describe)
    }

    #[cfg(target_os = "linux")]
    fn entry(service: &str, account: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(service, account).map_err(super::describe)
    }

    #[cfg(target_os = "linux")]
    use keyring::Error as KeyError;
    #[cfg(not(target_os = "linux"))]
    use keyring_core::Error as KeyError;

    fn get_now(service: &str, account: &str) -> Result<Option<String>, String> {
        match entry(service, account)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(KeyError::NoEntry) => Ok(None),
            Err(e) => Err(super::describe(e)),
        }
    }

    fn set_now(service: &str, account: &str, value: &str) -> Result<(), String> {
        entry(service, account)?
            .set_password(value)
            .map_err(super::describe)
    }

    fn delete_now(service: &str, account: &str) -> Result<(), String> {
        match entry(service, account)?.delete_credential() {
            Ok(()) | Err(KeyError::NoEntry) => Ok(()),
            Err(e) => Err(super::describe(e)),
        }
    }

    pub fn get(service: &str, account: &str) -> Result<Option<String>, String> {
        let (s, a) = (service.to_string(), account.to_string());
        guarded("a Secret Service read", move || get_now(&s, &a))
    }

    pub fn set(service: &str, account: &str, value: &str) -> Result<(), String> {
        let (s, a) = (service.to_string(), account.to_string());
        let v = zeroize::Zeroizing::new(value.to_string());
        guarded("a Secret Service write", move || set_now(&s, &a, &v))
    }

    pub fn delete(service: &str, account: &str) -> Result<(), String> {
        let (s, a) = (service.to_string(), account.to_string());
        guarded("a Secret Service delete", move || delete_now(&s, &a))
    }

    /// Linux: `call` only when the default collection is unlocked (or there
    /// is no service, where it fails at once), for at most `QUIET_BOUND`,
    /// and never after a call of this process failed
    /// (`secret_service::Gate`). Only `pluck store unlock`
    /// (`allow_keychain_ui`) calls straight through: the one call that may
    /// put up the unlock dialog, typed in a terminal.
    #[cfg(target_os = "linux")]
    fn guarded<T: Send + 'static>(
        what: &str,
        call: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        if super::keychain_ui_allowed() {
            return call();
        }
        crate::secret_service::GATE
            .run(
                crate::secret_service::probe,
                what,
                super::QUIET_BOUND,
                |r: &Result<T, String>| r.is_ok(),
                call,
            )
            .map_err(|r| r.to_string())?
    }

    /// Elsewhere a call asks nothing it was not allowed to: `Keychain`'s
    /// quiet calls turn the Keychain's dialogs off themselves.
    #[cfg(not(target_os = "linux"))]
    fn guarded<T>(_what: &str, call: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        call()
    }
}

impl Keychain {
    fn get_now(service: &str, account: &str) -> Result<Option<String>, String> {
        os_store::get(service, account)
    }

    fn set_now(service: &str, account: &str, value: &str) -> Result<(), String> {
        os_store::set(service, account, value)
    }

    fn delete_now(service: &str, account: &str) -> Result<(), String> {
        os_store::delete(service, account)
    }
}

/// Whether a call on `service` must not put up a dialog: the data key's,
/// unless `allow_keychain_ui` said so. Linux: none here; every Secret
/// Service call is gated and bounded in `os_store` instead.
fn quiet(service: &str) -> bool {
    cfg!(not(target_os = "linux")) && service == KEY_SERVICE && !keychain_ui_allowed()
}

/// `f` with Keychain dialogs off, on a thread, for at most `QUIET_BOUND`.
/// The setting is process-wide, so it is held only for this one call.
fn bounded<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    bounded_for(QUIET_BOUND, f)
}

fn bounded_for<T: Send + 'static>(
    bound: Duration,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = match no_dialogs() {
            Ok(_quiet) => f(),
            Err(e) => Err(e),
        };
        let _ = tx.send(r);
    });
    rx.recv_timeout(bound).unwrap_or_else(|_| {
        Err(format!(
            "{STORE_NAME} did not answer in {} ms",
            bound.as_millis()
        ))
    })
}

/// Keychain dialogs off until the guard drops.
#[cfg(target_os = "macos")]
fn no_dialogs() -> Result<impl Drop, String> {
    security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
        .map_err(|e| format!("Keychain: {e}"))
}

/// Elsewhere there is no dialog to turn off here (Linux never comes here:
/// `quiet` is false there, and `os_store` gates every call).
#[cfg(not(target_os = "macos"))]
fn no_dialogs() -> Result<impl Drop, String> {
    struct Nothing;
    impl Drop for Nothing {
        fn drop(&mut self) {}
    }
    Ok(Nothing)
}

impl Vault for Keychain {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        if !quiet(service) {
            return Self::get_now(service, account);
        }
        let (s, a) = (service.to_string(), account.to_string());
        bounded(move || Self::get_now(&s, &a))
    }
    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), String> {
        if !quiet(service) {
            return Self::set_now(service, account, value);
        }
        let (s, a) = (service.to_string(), account.to_string());
        let v = zeroize::Zeroizing::new(value.to_string());
        bounded(move || Self::set_now(&s, &a, &v))
    }
    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        if !quiet(service) {
            return Self::delete_now(service, account);
        }
        let (s, a) = (service.to_string(), account.to_string());
        bounded(move || Self::delete_now(&s, &a))
    }
}

/// Where the key came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The Keychain item (the normal case).
    Keychain,
    /// `.key`, still on disk: its move into the Keychain failed or is
    /// pending (a client never moves it; the daemon does at start).
    KeyFile,
    /// `PLUCK_TEST_KEY` or a unit test's fixed key.
    Test,
    /// No key: the encrypted files are not opened.
    Closed,
}

/// Who resolves the key. Only the owner of the data dir (the daemon, or
/// `pluck store import` / `recover` holding the instance lock) moves
/// `.key` or makes a new key; everyone else only reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Owner,
    ReadOnly,
}

/// The resolved key and one line about it (for the log and `pluck
/// doctor`; never key material).
pub struct KeyState {
    key: Option<zeroize::Zeroizing<[u8; 32]>>,
    pub source: Source,
    pub account: String,
    pub note: String,
    /// What the Keychain said when it did not hand the key over (the log
    /// line after `note`); never key material.
    pub why: Option<String>,
}

impl std::fmt::Debug for KeyState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyState")
            .field("key", &self.key.as_ref().map(|_| "(hidden)"))
            .field("source", &self.source)
            .field("account", &self.account)
            .field("note", &self.note)
            .field("why", &self.why)
            .finish()
    }
}

impl KeyState {
    fn with(key: [u8; 32], source: Source, account: &str, note: String) -> KeyState {
        KeyState {
            key: Some(zeroize::Zeroizing::new(key)),
            source,
            account: account.to_string(),
            note,
            why: None,
        }
    }
    fn closed(account: &str, note: String) -> KeyState {
        KeyState {
            key: None,
            source: Source::Closed,
            account: account.to_string(),
            note,
            why: None,
        }
    }
    /// Closed because the Keychain did not hand the key over (`why`).
    fn locked(account: &str, why: String) -> KeyState {
        KeyState {
            why: Some(why),
            ..KeyState::closed(account, LOCKED_LINE.into())
        }
    }
    /// The Keychain did not hand the key over (`LOCKED_LINE`).
    pub fn is_locked(&self) -> bool {
        self.source == Source::Closed && self.why.is_some()
    }
    pub fn key(&self) -> Option<[u8; 32]> {
        self.key.as_deref().copied()
    }
}

/// The line for encrypted data with no Keychain item (shared wording with
/// Kludge 7.0, docs/plans/pluck-move-mac.md).
pub fn no_item_line(account: &str) -> String {
    format!(
        "the store is encrypted but {HERE} has no key for it (account {account}); \
         restore it with: pluck store recover, or pluck store import <export>"
    )
}

/// Where the key is looked for, in a line the user reads.
#[cfg(not(target_os = "linux"))]
pub(crate) const HERE: &str = "this Mac's Keychain";
#[cfg(target_os = "linux")]
pub(crate) const HERE: &str = "the Secret Service";
#[cfg(not(target_os = "linux"))]
pub(crate) const HERE_KEY: &str = "this Mac's Keychain key";
#[cfg(target_os = "linux")]
pub(crate) const HERE_KEY: &str = "the Secret Service's key";

/// The line for an item whose key does not open the data.
pub fn wrong_item_line(account: &str) -> String {
    format!(
        "{HERE_KEY} does not open the store (account {account}); \
         restore it with: pluck store recover, or pluck store import <export>"
    )
}

/// The encrypted files in `dir` that prove a key: `PROBE_FILES` that
/// exist with the header, then the first image blob. (name, bytes).
pub fn probes(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = PROBE_FILES
        .iter()
        .filter_map(|n| {
            let b = std::fs::read(dir.join(n)).ok()?;
            has_magic(&b).then(|| (n.to_string(), b))
        })
        .collect();
    let blobs = dir.join(crate::paths::BLOBS_DIR);
    if let Ok(rd) = std::fs::read_dir(&blobs) {
        let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        names.sort();
        if let Some((p, b)) = names.into_iter().find_map(|p| {
            std::fs::read(&p)
                .ok()
                .filter(|b| has_magic(b))
                .map(|b| (p, b))
        }) {
            let name = p
                .file_name()
                .map(|n| format!("{}/{}", crate::paths::BLOBS_DIR, n.to_string_lossy()))
                .unwrap_or_default();
            out.push((name, b));
        }
    }
    out
}

/// `key` opens every probe (true when there are none).
pub fn opens(key: &[u8; 32], probes: &[(String, Vec<u8>)]) -> bool {
    probes.iter().all(|(_, b)| decrypt_with(key, b).is_some())
}

fn probe_names(probes: &[(String, Vec<u8>)]) -> String {
    if probes.is_empty() {
        "no encrypted file yet".into()
    } else {
        let names: Vec<&str> = probes.iter().map(|(n, _)| n.as_str()).collect();
        format!("checked against {}", names.join(", "))
    }
}

/// Find this data dir's key (see the module docs). Pure apart from `dir`
/// and `vault`, so every branch is tested with a fake vault.
pub fn resolve(dir: &Path, account: &str, vault: &dyn Vault, mode: Mode) -> KeyState {
    let key_path = dir.join(KEY_FILE);
    let file_key = std::fs::read_to_string(&key_path)
        .ok()
        .and_then(|s| parse_key(&s));
    let probes = probes(dir);
    let item = vault.get(KEY_SERVICE, account);
    match item {
        Err(why) => match file_key {
            Some(f) => KeyState::with(
                f,
                Source::KeyFile,
                account,
                format!("{STORE_NAME} is unavailable ({why}); still using .key"),
            ),
            // A read that would have asked (a new build's cdhash, a
            // locked login keychain), or no Keychain answering: closed,
            // nothing minted, `pluck store unlock` asks in a terminal.
            None => KeyState::locked(account, why),
        },
        Ok(Some(text)) => {
            let Some(k) = parse_key(&text) else {
                return match file_key {
                    Some(f) => KeyState::with(
                        f,
                        Source::KeyFile,
                        account,
                        format!(
                            "{STORE_NAME} item (account {account}) is not a key; still using .key"
                        ),
                    ),
                    None => KeyState::closed(account, wrong_item_line(account)),
                };
            };
            match file_key {
                Some(f) if f == k => {
                    if mode == Mode::Owner {
                        match remove_key_file(&key_path) {
                            Ok(()) => KeyState::with(
                                k,
                                Source::Keychain,
                                account,
                                format!(
                                    "{KC} (account {account}); deleted .key, which held the same key"
                                ),
                            ),
                            Err(e) => KeyState::with(
                                k,
                                Source::Keychain,
                                account,
                                format!("{KC} (account {account}); could not delete .key ({e})"),
                            ),
                        }
                    } else {
                        KeyState::with(
                            k,
                            Source::Keychain,
                            account,
                            format!("{KC} (account {account})"),
                        )
                    }
                }
                Some(f) => {
                    if !probes.is_empty() && opens(&k, &probes) {
                        KeyState::with(
                            k,
                            Source::Keychain,
                            account,
                            format!(
                                "{KC} (account {account}); a different .key was left in place, untouched"
                            ),
                        )
                    } else if opens(&f, &probes) {
                        KeyState::with(
                            f,
                            Source::KeyFile,
                            account,
                            format!(
                                "{STORE_NAME} item (account {account}) does not open the store; \
                                 still using .key (the item is left as it is)"
                            ),
                        )
                    } else {
                        KeyState::closed(account, wrong_item_line(account))
                    }
                }
                None if opens(&k, &probes) => KeyState::with(
                    k,
                    Source::Keychain,
                    account,
                    format!("{KC} (account {account})"),
                ),
                None => KeyState::closed(account, wrong_item_line(account)),
            }
        }
        Ok(None) => match file_key {
            Some(f) if mode == Mode::Owner => {
                move_into_keychain(f, &key_path, account, vault, &probes)
            }
            Some(f) => KeyState::with(
                f,
                Source::KeyFile,
                account,
                format!("still in .key; the daemon moves it into {STORE_NAME} at its next start"),
            ),
            None if !probes.is_empty() => KeyState::closed(account, no_item_line(account)),
            None if mode == Mode::Owner => {
                let k = random_key();
                match store_and_check(vault, account, &k) {
                    Ok(()) => KeyState::with(
                        k,
                        Source::Keychain,
                        account,
                        format!("made a new store key in {STORE_NAME} (account {account})"),
                    ),
                    Err(e) => KeyState::closed(
                        account,
                        format!(
                            "could not keep a new store key in {STORE_NAME} ({e}); the store stays closed"
                        ),
                    ),
                }
            }
            None => KeyState::closed(
                account,
                "no store key yet (the daemon makes one at its first start)".into(),
            ),
        },
    }
}

/// Write `k` as the item and read it back.
fn store_and_check(vault: &dyn Vault, account: &str, k: &[u8; 32]) -> Result<(), String> {
    vault.set(KEY_SERVICE, account, &key_file_text(k))?;
    let back = vault
        .get(KEY_SERVICE, account)?
        .ok_or("the item was not there when read back")?;
    if parse_key(&back) != Some(*k) {
        return Err("the item read back differs".into());
    }
    Ok(())
}

/// The one-time move of `.key` into the Keychain: write the item, read
/// it back, prove the read-back key opens the encrypted files, then
/// delete `.key`. Any failure keeps `.key` (and removes an item this
/// call wrote).
fn move_into_keychain(
    f: [u8; 32],
    key_path: &Path,
    account: &str,
    vault: &dyn Vault,
    probes: &[(String, Vec<u8>)],
) -> KeyState {
    let keep = |why: String| {
        KeyState::with(
            f,
            Source::KeyFile,
            account,
            format!("could not move .key into {STORE_NAME} ({why}); keeping .key and using it"),
        )
    };
    if !opens(&f, probes) {
        return keep(".key does not open the encrypted files".into());
    }
    if let Err(e) = store_and_check(vault, account, &f) {
        let _ = vault.delete(KEY_SERVICE, account);
        return keep(e);
    }
    if let Err(e) = remove_key_file(key_path) {
        // The item is right; the file stays until the next start retries.
        return KeyState::with(
            f,
            Source::Keychain,
            account,
            format!(
                "moved the key into {STORE_NAME} (account {account}), but could not delete .key ({e})"
            ),
        );
    }
    KeyState::with(
        f,
        Source::Keychain,
        account,
        format!(
            "moved .key into {STORE_NAME} (service {KEY_SERVICE}, account {account}), {}; .key deleted",
            probe_names(probes)
        ),
    )
}

fn remove_key_file(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let _ = std::fs::remove_file(PathBuf::from(tmp));
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(d) = std::fs::File::open(parent)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

static STATE: OnceLock<KeyState> = OnceLock::new();

/// Resolve this process's key once (the first `mode` wins). The daemon
/// calls it with `Owner` at start; anything else that reads the files
/// gets `ReadOnly` on first use.
pub fn init(mode: Mode) -> &'static KeyState {
    STATE.get_or_init(|| load(mode))
}

/// The resolved key state (resolving it read-only if nobody has).
pub fn state() -> &'static KeyState {
    init(Mode::ReadOnly)
}

/// The store can be opened (a key was found).
pub fn available() -> bool {
    state().key.is_some()
}

/// The line a closed store shows in the panel (None when it is open).
pub fn closed_line() -> Option<String> {
    let st = state();
    st.key.is_none().then(|| st.note.clone())
}

#[cfg(test)]
fn load(_mode: Mode) -> KeyState {
    // Unit tests never touch the Keychain.
    KeyState::with(UNIT_TEST_KEY, Source::Test, "test", "unit test key".into())
}

/// The fixed key `encrypt`/`decrypt` use under `cargo test`.
#[cfg(test)]
pub(crate) const UNIT_TEST_KEY: [u8; 32] = [0x5a; 32];

#[cfg(not(test))]
fn load(mode: Mode) -> KeyState {
    let Some(dir) = crate::paths::dir() else {
        return KeyState::closed("db-key", "no home directory".into());
    };
    let account = crate::paths::key_account(&dir);
    if let Some(k) = test_override() {
        // Proved like the Keychain's: a test key that does not open the
        // files never gets to write over them (3.17.1).
        if !opens(&k, &probes(&dir)) {
            return KeyState::closed(
                &account,
                format!("{TEST_KEY_ENV} does not open the store; the store stays closed"),
            );
        }
        return KeyState::with(
            k,
            Source::Test,
            &account,
            format!("{TEST_KEY_ENV} (debug build)"),
        );
    }
    resolve(&dir, &account, &Keychain, mode)
}

/// `PLUCK_TEST_KEY`, when it stands in for the Keychain in this process.
pub fn test_key() -> Option<[u8; 32]> {
    if cfg!(test) { None } else { test_override() }
}

/// `PLUCK_TEST_KEY`, honoured only by a debug build with `$PLUCK_HOME`
/// set, or under `KLUG_SCRATCH=1` for a folder that is not the user's
/// real one (`paths::test_key_allowed`).
fn test_override() -> Option<[u8; 32]> {
    if !cfg!(debug_assertions) || !crate::paths::test_key_allowed() {
        return None;
    }
    parse_key(&std::env::var(TEST_KEY_ENV).ok()?)
}

/// A `.key` file's contents (64 hex digits, surrounding whitespace
/// ignored) as a key.
pub(crate) fn parse_key(text: &str) -> Option<[u8; 32]> {
    let bytes = from_hex(text.trim())?;
    <[u8; 32]>::try_from(bytes.as_slice()).ok()
}

/// The hex text of `key`, as the Keychain item (and `.key`) holds it.
pub(crate) fn key_file_text(key: &[u8; 32]) -> String {
    to_hex(key)
}

pub(crate) fn random_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    OsRng.fill_bytes(&mut k);
    k
}

fn key() -> Option<[u8; 32]> {
    state().key()
}

/// `n` random bytes (salts, nonces).
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

pub fn encrypt(plaintext: &[u8]) -> Option<Vec<u8>> {
    encrypt_with(&key()?, plaintext)
}

pub fn decrypt(blob: &[u8]) -> Option<Vec<u8>> {
    if !has_magic(blob) {
        return None;
    }
    decrypt_with(&key()?, blob)
}

/// True if `blob` carries the `HRDR1\0` header, i.e. was written by
/// `encrypt`. Callers use a `false` to fall back to legacy plaintext JSON.
pub fn has_magic(blob: &[u8]) -> bool {
    blob.len() >= MAGIC.len() + NONCE_LEN && &blob[..MAGIC.len()] == MAGIC
}

pub(crate) fn encrypt_with(key: &[u8; 32], plaintext: &[u8]) -> Option<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new_from_slice(key).ok()?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ciphertext = cipher.encrypt(nonce, plaintext).ok()?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Some(out)
}

pub(crate) fn decrypt_with(key: &[u8; 32], blob: &[u8]) -> Option<Vec<u8>> {
    if !has_magic(blob) {
        return None;
    }
    let cipher = XChaCha20Poly1305::new_from_slice(key).ok()?;
    let nonce = XNonce::from_slice(&blob[MAGIC.len()..MAGIC.len() + NONCE_LEN]);
    let ciphertext = &blob[MAGIC.len() + NONCE_LEN..];
    cipher.decrypt(nonce, ciphertext).ok()
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(hex_nibble(b >> 4));
        s.push(hex_nibble(b & 0xf));
    }
    s
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for &[h, l] in bytes.as_chunks::<2>().0 {
        let hi = nibble_val(h)?;
        let lo = nibble_val(l)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + n - 10) as char,
        _ => '?',
    }
}

fn nibble_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: [u8; 32] = [7u8; 32];

    #[test]
    fn round_trip() {
        let blob = encrypt_with(&K, b"hello").unwrap();
        assert!(has_magic(&blob));
        assert_eq!(decrypt_with(&K, &blob).unwrap(), b"hello");
    }

    #[test]
    fn fresh_nonce_per_write() {
        let a = encrypt_with(&K, b"same").unwrap();
        let b = encrypt_with(&K, b"same").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn wrong_key_and_tampering_fail_closed() {
        let mut blob = encrypt_with(&K, b"secret").unwrap();
        assert!(decrypt_with(&[8u8; 32], &blob).is_none());
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(decrypt_with(&K, &blob).is_none());
    }

    #[test]
    fn plaintext_json_is_not_mistaken_for_a_blob() {
        assert!(!has_magic(b"[]"));
        assert!(!has_magic(
            b"[{\"id\":1,\"text\":\"legacy plaintext history\"}]"
        ));
        assert!(decrypt_with(&K, b"[]").is_none());
    }

    use crate::transfer::tests::FakeVault;

    /// A vault whose every call fails (no Keychain, a locked one).
    struct NoVault;
    impl Vault for NoVault {
        fn get(&self, _: &str, _: &str) -> Result<Option<String>, String> {
            Err("keychain locked".into())
        }
        fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
            Err("keychain locked".into())
        }
        fn delete(&self, _: &str, _: &str) -> Result<(), String> {
            Err("keychain locked".into())
        }
    }

    /// Reads work, writes fail.
    struct ReadOnlyVault(FakeVault);
    impl Vault for ReadOnlyVault {
        fn get(&self, s: &str, a: &str) -> Result<Option<String>, String> {
            self.0.get(s, a)
        }
        fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
            Err("write refused".into())
        }
        fn delete(&self, s: &str, a: &str) -> Result<(), String> {
            self.0.delete(s, a)
        }
    }

    const ACC: &str = "db-key-0123456789ab";

    fn data_dir(name: &str, key: Option<&[u8; 32]>, key_file: Option<&[u8; 32]>) -> PathBuf {
        let d = crate::paths::test_dir(name);
        if let Some(k) = key {
            std::fs::write(d.join("items.json"), encrypt_with(k, b"[]").unwrap()).unwrap();
        }
        if let Some(f) = key_file {
            std::fs::write(d.join(KEY_FILE), key_file_text(f)).unwrap();
        }
        d
    }

    fn item(v: &FakeVault) -> Option<[u8; 32]> {
        v.get(KEY_SERVICE, ACC).unwrap().and_then(|t| parse_key(&t))
    }

    #[test]
    fn a_key_file_moves_into_the_keychain_once_proved_and_is_deleted() {
        let d = data_dir("kc-migrate", Some(&K), Some(&K));
        let v = FakeVault::default();
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!(st.source, Source::Keychain);
        assert_eq!(st.key(), Some(K));
        assert_eq!(item(&v), Some(K));
        assert!(!d.join(KEY_FILE).exists(), ".key deleted");
        assert!(
            st.note.contains("checked against items.json"),
            "{}",
            st.note
        );
        assert!(
            !st.note.contains(&key_file_text(&K)),
            "no key material in the note"
        );
        // Next start: the item alone.
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!((st.source, st.key()), (Source::Keychain, Some(K)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_client_never_moves_the_key_file() {
        let d = data_dir("kc-client", Some(&K), Some(&K));
        let v = FakeVault::default();
        let st = resolve(&d, ACC, &v, Mode::ReadOnly);
        assert_eq!((st.source, st.key()), (Source::KeyFile, Some(K)));
        assert!(d.join(KEY_FILE).exists());
        assert_eq!(item(&v), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn any_failure_keeps_the_key_file_and_uses_it() {
        // The write fails.
        let d = data_dir("kc-fail-write", Some(&K), Some(&K));
        let v = ReadOnlyVault(FakeVault::default());
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!((st.source, st.key()), (Source::KeyFile, Some(K)));
        assert!(d.join(KEY_FILE).exists());
        assert!(
            st.note
                .starts_with(&format!("could not move .key into {STORE_NAME}")),
            "{}",
            st.note
        );
        let _ = std::fs::remove_dir_all(&d);
        // No Keychain at all.
        let d = data_dir("kc-fail-none", Some(&K), Some(&K));
        let st = resolve(&d, ACC, &NoVault, Mode::Owner);
        assert_eq!((st.source, st.key()), (Source::KeyFile, Some(K)));
        assert!(d.join(KEY_FILE).exists());
        let _ = std::fs::remove_dir_all(&d);
        // A .key that does not open the data is not moved.
        let d = data_dir("kc-fail-wrong", Some(&K), Some(&[8u8; 32]));
        let v = FakeVault::default();
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!(st.source, Source::KeyFile);
        assert!(d.join(KEY_FILE).exists());
        assert_eq!(item(&v), None, "the item is not left behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_keychain_and_no_key_file_keeps_the_store_closed() {
        let d = data_dir("kc-closed", Some(&K), None);
        let st = resolve(&d, ACC, &NoVault, Mode::Owner);
        assert_eq!((st.source, st.key()), (Source::Closed, None));
        // 3.17.1: one line, what to run; the Keychain's words beside it.
        assert_eq!(st.note, LOCKED_LINE);
        assert!(st.is_locked());
        assert_eq!(st.why.as_deref(), Some("keychain locked"));
        // An empty dir does not get a key file either.
        let e = data_dir("kc-closed-empty", None, None);
        let st = resolve(&e, ACC, &NoVault, Mode::Owner);
        assert_eq!(st.source, Source::Closed);
        assert!(!e.join(KEY_FILE).exists());
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&e);
    }

    #[test]
    fn encrypted_data_never_gets_a_fresh_key_and_an_opening_item_is_never_overwritten() {
        // Data, no item, no .key: closed, nothing written.
        let d = data_dir("kc-noitem", Some(&K), None);
        let v = FakeVault::default();
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!(st.source, Source::Closed);
        assert_eq!(st.note, no_item_line(ACC));
        assert!(st.note.contains("pluck store recover") && st.note.contains("pluck store import"));
        assert_eq!(item(&v), None);
        // An item that does not open the data: closed, item untouched.
        v.set(KEY_SERVICE, ACC, &key_file_text(&[4u8; 32])).unwrap();
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!(st.source, Source::Closed);
        assert_eq!(st.note, wrong_item_line(ACC));
        assert_eq!(item(&v), Some([4u8; 32]));
        // The right item: open.
        v.set(KEY_SERVICE, ACC, &key_file_text(&K)).unwrap();
        assert_eq!(resolve(&d, ACC, &v, Mode::Owner).key(), Some(K));
        // An item that opens the data and a different stale .key: the item
        // wins and neither is changed.
        std::fs::write(d.join(KEY_FILE), key_file_text(&[6u8; 32])).unwrap();
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!((st.source, st.key()), (Source::Keychain, Some(K)));
        assert_eq!(item(&v), Some(K));
        assert!(d.join(KEY_FILE).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_fresh_dir_gets_a_new_key_only_from_the_owner() {
        let d = data_dir("kc-fresh", None, None);
        let v = FakeVault::default();
        let st = resolve(&d, ACC, &v, Mode::ReadOnly);
        assert_eq!(st.source, Source::Closed);
        assert_eq!(item(&v), None);
        let st = resolve(&d, ACC, &v, Mode::Owner);
        assert_eq!(st.source, Source::Keychain);
        assert_eq!(item(&v), st.key());
        assert!(!d.join(KEY_FILE).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The Keychain refused without a dialog (a new build's cdhash): the
    /// owner neither mints a key nor touches the item or the files.
    struct Refusing(FakeVault);
    impl Vault for Refusing {
        fn get(&self, _: &str, _: &str) -> Result<Option<String>, String> {
            Err("Keychain failure: errSecAuthFailed (-25293)".into())
        }
        fn set(&self, s: &str, a: &str, v: &str) -> Result<(), String> {
            self.0.set(s, a, v)
        }
        fn delete(&self, s: &str, a: &str) -> Result<(), String> {
            self.0.delete(s, a)
        }
    }

    #[test]
    fn a_refused_read_is_locked_and_never_mints_a_key_even_for_an_empty_dir() {
        for (name, data) in [("kc-refused", Some(&K)), ("kc-refused-empty", None)] {
            let d = data_dir(name, data, None);
            let before = std::fs::read_dir(&d).unwrap().flatten().count();
            let v = Refusing(FakeVault::default());
            for mode in [Mode::Owner, Mode::ReadOnly] {
                let st = resolve(&d, ACC, &v, mode);
                assert_eq!((st.source, st.key()), (Source::Closed, None), "{name}");
                assert_eq!(st.note, LOCKED_LINE);
                assert!(st.why.as_deref().unwrap().contains("-25293"));
            }
            assert_eq!(v.0.get(KEY_SERVICE, ACC).unwrap(), None, "nothing written");
            let after = std::fs::read_dir(&d).unwrap().flatten().count();
            assert_eq!(before, after, "no file made or removed");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn only_the_data_key_is_read_quietly_and_only_unlock_allows_the_dialog() {
        // Linux: nothing here; `os_store` gates every Secret Service call
        // (`secret_service`), Secret values included.
        let here = cfg!(not(target_os = "linux"));
        assert_eq!(quiet(KEY_SERVICE), here);
        assert!(
            !quiet(crate::brand::KEYCHAIN_SERVICE),
            "Secret values as before"
        );
        allow_keychain_ui(true);
        assert!(!quiet(KEY_SERVICE));
        allow_keychain_ui(false);
        assert_eq!(quiet(KEY_SERVICE), here);
    }

    #[test]
    fn a_wedged_keychain_call_is_given_up_on() {
        let t = std::time::Instant::now();
        let r: Result<(), String> = bounded_for(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        });
        assert_eq!(r, Err(format!("{STORE_NAME} did not answer in 50 ms")));
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(bounded_for(Duration::from_secs(1), || Ok(7)), Ok(7));
    }

    #[test]
    fn the_debug_form_hides_the_key() {
        let st = KeyState::with(K, Source::Test, ACC, "n".into());
        let dbg = format!("{st:?}");
        assert!(dbg.contains("(hidden)"));
        assert!(!dbg.contains("7, 7"));
    }

    #[test]
    fn hex_round_trip() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(from_hex(&to_hex(&bytes)).unwrap(), bytes);
        assert!(from_hex("abc").is_none());
        assert!(from_hex("zz").is_none());
    }
}
