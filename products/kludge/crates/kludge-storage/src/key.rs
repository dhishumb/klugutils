//! The store's key (7.0): 32 random bytes per data dir, kept in the macOS
//! Keychain as a generic password (service [`KEYCHAIN_SERVICE`], account
//! [`keychain_account`]) - on Linux (8.10.0) in the Secret Service under
//! the same service and account - handed to SQLCipher as a raw key
//! (`PRAGMA key = "x'<64 hex>'"`, no passphrase KDF).
//!
//! Who supplies it is a [`KeyProvider`]:
//!
//! - **release builds**: the Keychain (the Secret Service on Linux) only
//!   ([`platform_provider`], which `main` installs). `KLUDGE_TEST_DB_KEY`
//!   is ignored.
//! - **debug builds**: `KLUDGE_TEST_DB_KEY=<64 hex>` when set (no
//!   Keychain call at all), else the Keychain - except from a test binary
//!   (an executable under `target/*/deps/`), which never reaches it.
//! - **a process that installed nothing** (every test binary - only
//!   kludge-core's `main` installs one): debug builds use
//!   `KLUDGE_TEST_DB_KEY` or the fixed [`TEST_DB_KEY_HEX`]; a release
//!   build refuses. So no test ever reaches the Keychain, and a release
//!   binary never opens a store without the real key.
//!
//! No Keychain (another platform, an SSH session, a locked keychain, a
//! denied prompt) is one line ([`KEYCHAIN_UNAVAILABLE`]) and a closed
//! store: never a plaintext fallback, never a key file. On Linux, no
//! Secret Service on the session bus is [`NO_SECRET_SERVICE`].
//!
//! A key is minted only for a missing store or a plaintext one about to
//! be encrypted ([`mint`]); an encrypted store whose key is missing or
//! does not open it is refused ([`KEY_MISSING`] / [`KEY_WRONG`]) and the
//! item is never overwritten.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// The Keychain service every kludge key lives under.
pub const KEYCHAIN_SERVICE: &str = "dev.dhishumb.kludge";

/// The account of the default data dir (`~/.kludge` of the real home).
pub const DEFAULT_ACCOUNT: &str = "db-key";

/// The debug-only override: 64 hex digits, used instead of the Keychain.
pub const TEST_KEY_ENV: &str = "KLUDGE_TEST_DB_KEY";

/// The fixed key of test processes (and what tests that spawn the
/// binary put in `KLUDGE_TEST_DB_KEY`). Not a secret: it never opens a
/// real store - a release build never uses it.
pub const TEST_DB_KEY_HEX: &str =
    "6b6c756467652074657374206b6579202d206e6f742061207365637265742121";

/// No Keychain here: printed as is (`<why>` filled in), exit 1.
#[cfg(not(target_os = "linux"))]
pub const KEYCHAIN_UNAVAILABLE: &str = "kludge: the store key is in the macOS Keychain, which is unavailable here (<why>); the store stays closed";

/// Linux (8.10.0): the Secret Service answered, but not with the key
/// (`<why>`: `Secret Service locked`, `access denied`, ...): exit 1.
#[cfg(target_os = "linux")]
pub const KEYCHAIN_UNAVAILABLE: &str = "kludge: the store key is in the Secret Service, which is unavailable here (<why>); the store stays closed";

/// Linux (8.10.0): nothing answers for `org.freedesktop.secrets` on the
/// session bus (or there is no session bus): exit 1. Never a key file.
pub const NO_SECRET_SERVICE: &str =
    "kludge: no Secret Service (start gnome-keyring); the store stays closed";

/// The [`KeyError`] reason behind [`NO_SECRET_SERVICE`].
pub const NO_SECRET_SERVICE_WHY: &str = "no Secret Service";

/// Where this platform keeps the key, as the refusal and recovery lines
/// name it: `this Mac's Keychain`, on Linux `this machine's Secret
/// Service`.
#[cfg(not(target_os = "linux"))]
pub const KEY_STORE_HERE: &str = "this Mac's Keychain";
/// Where this platform keeps the key (Linux).
#[cfg(target_os = "linux")]
pub const KEY_STORE_HERE: &str = "this machine's Secret Service";

/// A plaintext store while an older server holds it: exit 1.
pub const OLDER_SERVER_RUNNING: &str = "kludge: the store needs a one-time encryption, but kludge server <old version> is still running; run: kludge server restart";

/// An encrypted store and no Keychain item for its account: exit 1.
#[cfg(not(target_os = "linux"))]
pub const KEY_MISSING: &str = "kludge: the store is encrypted but this Mac's Keychain has no key for it (account <account>); restore it with: kludge db recover, or kludge db import <export>";
/// An encrypted store and no Secret Service item for its account (Linux).
#[cfg(target_os = "linux")]
pub const KEY_MISSING: &str = "kludge: the store is encrypted but this machine's Secret Service has no key for it (account <account>); restore it with: kludge db recover, or kludge db import <export>";

/// An encrypted store the Keychain item's key does not open: exit 1.
#[cfg(not(target_os = "linux"))]
pub const KEY_WRONG: &str = "kludge: this Mac's Keychain key does not open the store (account <account>); restore it with: kludge db recover, or kludge db import <export>";
/// An encrypted store the Secret Service item's key does not open (Linux).
#[cfg(target_os = "linux")]
pub const KEY_WRONG: &str = "kludge: this machine's Secret Service key does not open the store (account <account>); restore it with: kludge db recover, or kludge db import <export>";

/// 7.1: the Keychain item is there but this build may not read it without
/// a prompt, and this process may not show one (the server, a headless
/// CLI caller): exit 1. A self-signed binary has no team ID, so the item's
/// partition list names the binary's cdhash and every rebuild is a new
/// app to the Keychain.
pub const KEY_NEEDS_PROMPT: &str = "kludge: this build cannot read the store key without a prompt (account <account>); run in a terminal: kludge db unlock";

/// The [`KeyError`] reason of a read that would need a prompt
/// (errSecAuthFailed / errSecInteractionNotAllowed with the UI off, or no
/// answer within [`HEADLESS_BOUND`]).
pub const NEEDS_PROMPT: &str = "the Keychain item needs a prompt";

/// How long a read with the UI off may take before it counts as one that
/// waits on a prompt.
pub const HEADLESS_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

/// [`KEYCHAIN_UNAVAILABLE`] with its reason ([`NO_SECRET_SERVICE`] for
/// [`NO_SECRET_SERVICE_WHY`]).
pub fn keychain_unavailable_line(why: &str) -> String {
    if why == NO_SECRET_SERVICE_WHY {
        return NO_SECRET_SERVICE.to_string();
    }
    KEYCHAIN_UNAVAILABLE.replace("<why>", why)
}

/// [`KEY_NEEDS_PROMPT`] naming the account.
pub fn key_needs_prompt_line(account: &str) -> String {
    KEY_NEEDS_PROMPT.replace("<account>", account)
}

/// The pinned line a provider's error becomes for `account`:
/// [`KEY_NEEDS_PROMPT`] for [`NEEDS_PROMPT`], else
/// [`KEYCHAIN_UNAVAILABLE`] with the reason.
pub fn refusal_line(e: &KeyError, account: &str) -> String {
    if e.0 == NEEDS_PROMPT {
        key_needs_prompt_line(account)
    } else {
        keychain_unavailable_line(&e.0)
    }
}

// -----------------------------------------------------------------
// Prompts
// -----------------------------------------------------------------

static UI_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a Keychain read may show a prompt: never in the server, never
/// for a caller with neither stdin nor stderr on a terminal (Pluck runs
/// headless), else yes.
pub fn interaction_policy(daemon: bool, stdin_tty: bool, stderr_tty: bool) -> bool {
    !daemon && (stdin_tty || stderr_tty)
}

/// Set this process's prompt policy ([`interaction_policy`]; `kludge db
/// unlock` allows it). Off until set.
pub fn set_interaction(allowed: bool) {
    UI_ALLOWED.store(allowed, std::sync::atomic::Ordering::SeqCst);
}

/// This process's prompt policy.
pub fn interaction_allowed() -> bool {
    UI_ALLOWED.load(std::sync::atomic::Ordering::SeqCst)
}

static UNLOCK_PROMPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Linux: whether this process may ask a locked (or missing) keyring, so
/// that the Secret Service raises its unlock dialog: only `kludge db
/// unlock` run at a terminal. Off until set; every other process refuses
/// a locked keyring without asking ([`crate::secret_gate`]).
pub fn set_unlock_prompt(allowed: bool) {
    UNLOCK_PROMPT.store(allowed, std::sync::atomic::Ordering::SeqCst);
}

/// See [`set_unlock_prompt`].
pub fn unlock_prompt_allowed() -> bool {
    UNLOCK_PROMPT.load(std::sync::atomic::Ordering::SeqCst)
}

/// Linux: the `<why>` of [`KEYCHAIN_UNAVAILABLE`] when the login keyring
/// is locked; nothing was asked.
pub const KEYRING_LOCKED_WHY: &str =
    "the login keyring is locked; unlock it, or run in a terminal: kludge db unlock";

/// Linux: the `<why>` when the Secret Service has no default keyring
/// (writing the key would raise the dialog that makes one).
pub const NO_KEYRING_WHY: &str =
    "there is no default keyring; to make one run in a terminal: kludge db unlock";

/// Linux: the `<why>` when the Secret Service did not answer the probe.
pub const NO_ANSWER_WHY: &str =
    "the Secret Service did not answer; run in a terminal: kludge db unlock";

/// The [`KeyError`] reason for a request the gate did not make (pure, so
/// it is tested on every platform).
pub fn blocked_reason(b: &crate::secret_gate::Blocked) -> String {
    use crate::secret_gate::{Blocked, State};
    match b {
        Blocked::Earlier(why) => why.clone(),
        Blocked::Now(State::Locked) => KEYRING_LOCKED_WHY.into(),
        Blocked::Now(State::NoKeyring) => NO_KEYRING_WHY.into(),
        Blocked::Now(State::NoAnswer) => NO_ANSWER_WHY.into(),
        // Never refused: these may ask.
        Blocked::Now(State::Unlocked | State::NoService(_)) => NO_ANSWER_WHY.into(),
    }
}

/// A key handed over by the process that started this one (the daemon's
/// `--key-fd`): answered for its account, everything else asked of
/// `inner`.
pub struct HandedKey {
    account: String,
    key: DbKey,
    inner: Arc<dyn KeyProvider>,
}

impl HandedKey {
    /// `key` for `account`, `inner` for the rest.
    pub fn new(account: String, key: DbKey, inner: Arc<dyn KeyProvider>) -> Self {
        Self {
            account,
            key,
            inner,
        }
    }
}

impl KeyProvider for HandedKey {
    fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError> {
        if account == self.account {
            return Ok(Some(self.key.clone()));
        }
        self.inner.get(account)
    }
    fn set(&self, account: &str, key: &DbKey) -> Result<(), KeyError> {
        self.inner.set(account, key)
    }
    fn describe(&self, account: &str) -> String {
        self.inner.describe(account)
    }
    fn is_test_key(&self) -> bool {
        self.inner.is_test_key()
    }
}

/// [`OLDER_SERVER_RUNNING`] naming the running server's version.
pub fn older_server_line(version: &str) -> String {
    OLDER_SERVER_RUNNING.replace("<old version>", version)
}

/// [`KEY_MISSING`] naming the account.
pub fn key_missing_line(account: &str) -> String {
    KEY_MISSING.replace("<account>", account)
}

/// [`KEY_WRONG`] naming the account.
pub fn key_wrong_line(account: &str) -> String {
    KEY_WRONG.replace("<account>", account)
}

// -----------------------------------------------------------------
// The key
// -----------------------------------------------------------------

/// A store key: 32 bytes. `Debug` prints `DbKey(****)`; zeroed on drop.
#[derive(Clone)]
pub struct DbKey([u8; 32]);

impl DbKey {
    /// A key from its bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// A key from 64 hex digits (either case); `None` otherwise.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.trim().as_bytes();
        if hex.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, pair) in hex.chunks(2).enumerate() {
            let hi = (pair[0] as char).to_digit(16)?;
            let lo = (pair[1] as char).to_digit(16)?;
            out[i] = (hi * 16 + lo) as u8;
        }
        Some(Self(out))
    }

    /// The fixed test key ([`TEST_DB_KEY_HEX`]).
    pub fn test_key() -> Self {
        Self::from_hex(TEST_DB_KEY_HEX).expect("the test key is 64 hex digits")
    }

    /// 32 fresh random bytes (`SecRandomCopyBytes` on macOS,
    /// `/dev/urandom` elsewhere).
    pub fn generate() -> Result<Self, KeyError> {
        let mut b = [0u8; 32];
        fill_random(&mut b).map_err(|e| KeyError(format!("no random bytes: {e}")))?;
        let k = Self(b);
        zero(&mut b);
        Ok(k)
    }

    /// The bytes as 64 lowercase hex digits (zeroed when dropped).
    pub fn hex(&self) -> Secret {
        const D: &[u8; 16] = b"0123456789abcdef";
        let mut s = String::with_capacity(64);
        for b in self.0 {
            s.push(D[(b >> 4) as usize] as char);
            s.push(D[(b & 15) as usize] as char);
        }
        Secret(s)
    }

    /// SQLCipher's raw-key literal `x'<64 hex>'`.
    pub fn raw_literal(&self) -> Secret {
        Secret(format!("x'{}'", self.hex().as_str()))
    }

    /// The raw bytes (what the recovery blob seals).
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Equal keys, compared without an early exit.
    pub fn same_as(&self, other: &DbKey) -> bool {
        self.0
            .iter()
            .zip(other.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl std::fmt::Debug for DbKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DbKey(****)")
    }
}

impl Drop for DbKey {
    fn drop(&mut self) {
        zero(&mut self.0);
    }
}

/// Text derived from a key (its hex, the `PRAGMA key` statement): zeroed
/// on drop, `Debug` redacted.
pub struct Secret(String);

impl Secret {
    /// Wrap text that holds key material.
    pub(crate) fn new(s: String) -> Self {
        Self(s)
    }

    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(****)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8, and the String is dropped next.
        zero(unsafe { self.0.as_bytes_mut() });
    }
}

/// Overwrite `b` with zeros in a way the optimizer keeps.
pub(crate) fn zero(b: &mut [u8]) {
    for x in b.iter_mut() {
        // SAFETY: `x` is a valid, aligned `&mut u8`.
        unsafe { std::ptr::write_volatile(x, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(target_os = "macos")]
fn fill_random(b: &mut [u8]) -> std::io::Result<()> {
    security_framework::random::SecRandom::default().copy_bytes(b)
}

#[cfg(not(target_os = "macos"))]
fn fill_random(b: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(b)
}

// -----------------------------------------------------------------
// Providers
// -----------------------------------------------------------------

/// Why a provider could not answer: the `<why>` of
/// [`KEYCHAIN_UNAVAILABLE`] (`no Keychain on this platform`, `keychain
/// locked`, `access denied`, `OSStatus <n>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

/// Where store keys live, one per Keychain account.
pub trait KeyProvider: Send + Sync {
    /// The key stored for `account`; `None` when there is no item.
    fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError>;
    /// Store the item for `account` (replacing one there). [`mint`] calls
    /// it only after [`get`](Self::get) found none; `recovery::recover`
    /// only when the item there does not open the store.
    fn set(&self, account: &str, key: &DbKey) -> Result<(), KeyError>;
    /// Where the key is, for `kludge db list`: `Keychain
    /// dev.dhishumb.kludge/<account>` / `test key`.
    fn describe(&self, account: &str) -> String;
    /// A fixed, public key (tests, `KLUDGE_TEST_DB_KEY`): never used for
    /// the real store ([`DEFAULT_ACCOUNT`]) - `encrypt_migration::prepare`
    /// refuses.
    fn is_test_key(&self) -> bool {
        false
    }
}

/// Why a test key does not open the default data dir's store.
pub const TEST_KEY_REAL_STORE: &str = "kludge: the test key never opens the real store (~/.kludge); point KLUDGE_DB_PATH at a scratch store";

/// One key for every account: the test key, or `KLUDGE_TEST_DB_KEY`'s.
pub struct FixedKey(DbKey);

impl FixedKey {
    /// A provider that answers `key` for every account.
    pub fn new(key: DbKey) -> Self {
        Self(key)
    }
}

impl KeyProvider for FixedKey {
    fn get(&self, _account: &str) -> Result<Option<DbKey>, KeyError> {
        Ok(Some(self.0.clone()))
    }
    fn set(&self, _account: &str, _key: &DbKey) -> Result<(), KeyError> {
        Err(KeyError("a fixed test key is never replaced".into()))
    }
    fn describe(&self, _account: &str) -> String {
        "test key".into()
    }
    fn is_test_key(&self) -> bool {
        true
    }
}

/// No key anywhere: every call is the reason.
pub struct Unavailable(pub String);

impl KeyProvider for Unavailable {
    fn get(&self, _account: &str) -> Result<Option<DbKey>, KeyError> {
        Err(KeyError(self.0.clone()))
    }
    fn set(&self, _account: &str, _key: &DbKey) -> Result<(), KeyError> {
        Err(KeyError(self.0.clone()))
    }
    fn describe(&self, account: &str) -> String {
        format!(
            "Keychain {KEYCHAIN_SERVICE}/{account}, unavailable: {}",
            self.0
        )
    }
}

/// The key for `account`, minting one when there is no item: 32 random
/// bytes written, then read back and compared. Call it only for a
/// missing store or a plaintext one about to be encrypted - never for an
/// encrypted store (the item would then not open it).
pub fn mint(provider: &dyn KeyProvider, account: &str) -> Result<DbKey, KeyError> {
    mint_reporting(provider, account).map(|(k, _)| k)
}

/// [`mint`], also saying whether the key was minted now (`true`) or was
/// already there - without a second read to find out.
pub fn mint_reporting(
    provider: &dyn KeyProvider,
    account: &str,
) -> Result<(DbKey, bool), KeyError> {
    if let Some(k) = provider.get(account)? {
        return Ok((k, false));
    }
    let fresh = DbKey::generate()?;
    provider.set(account, &fresh)?;
    match provider.get(account)? {
        Some(back) if back.same_as(&fresh) => Ok((back, true)),
        Some(_) => Err(KeyError(
            "the key read back differs from the one written".into(),
        )),
        None => Err(KeyError("the key written could not be read back".into())),
    }
}

// -----------------------------------------------------------------
// The account rule
// -----------------------------------------------------------------

/// The Keychain account of a data dir: [`DEFAULT_ACCOUNT`] for the
/// default one only, else `db-key-<first 12 hex of sha256(data dir)>` -
/// so a scratch HOME, `KLUDGE_DB_PATH` or an isolated daemon can never
/// read, overwrite or delete the real item. Both paths canonical. The
/// hash is klug-paths' `hashed_account`, the one every product computes.
pub fn keychain_account(data_dir: &Path, default_dir: Option<&Path>) -> String {
    if default_dir == Some(data_dir) {
        return DEFAULT_ACCOUNT.to_string();
    }
    klug_paths::hashed_account(DEFAULT_ACCOUNT, data_dir)
}

/// The account for the store at `db` (8.8.0, klug-paths'
/// `key_account`): [`DEFAULT_ACCOUNT`] when its directory is the user's
/// real data dir - `~/.kludge` or `~/.klugutils/data/kludge` of the
/// password database's home, never `$HOME` (a scratch `HOME=/tmp/x` is
/// not it) - and neither `$KLUDGE_DB_PATH` nor `$KLUG_HOME` is set; any
/// other directory's account is its hash ([`keychain_account`]).
pub fn account_for(db: &Path) -> String {
    account_for_in(&klug_paths::System, db, db_path_overridden())
}

/// [`account_for`] with the environment and the `$KLUDGE_DB_PATH` answer
/// given (tests inject the password database's home).
pub fn account_for_in(env: &dyn klug_paths::Env, db: &Path, db_path_set: bool) -> String {
    klug_paths::key_account_in(
        env,
        klug_paths::Product::Kludge,
        DEFAULT_ACCOUNT,
        &data_dir_of(db),
        db_path_set,
    )
}

/// `$KLUDGE_DB_PATH` set and not empty (as `default_db_path` reads it).
fn db_path_overridden() -> bool {
    std::env::var_os("KLUDGE_DB_PATH").is_some_and(|p| !p.is_empty())
}

/// Whether `db`'s directory is one of the user's real data dirs (old or
/// new, under the password database's home) whatever `$KLUDGE_DB_PATH` or
/// `$KLUG_HOME` say: the test key never opens a store there
/// (`encrypt_migration::test_key_refusal`), even when an override would
/// give it a hashed account.
pub fn is_users_real_dir(db: &Path) -> bool {
    match real_home() {
        Some(home) => is_users_real_dir_in(&home, db),
        None => false,
    }
}

/// [`is_users_real_dir`] with the password database's home given.
pub fn is_users_real_dir_in(home: &Path, db: &Path) -> bool {
    // No variables at all: only the folder decides.
    let env = klug_paths::MapEnv::new().with_passwd_home(home);
    klug_paths::is_real_dir_in(&env, klug_paths::Product::Kludge, &data_dir_of(db), false)
}

/// The directory holding `db`.
pub fn data_dir_of(db: &Path) -> PathBuf {
    match db.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// This user's home directory from the password database (klug-paths:
/// `getpwuid_r(getuid())`; the same as `geteuid` for a process that is not
/// setuid, which kludge never is).
pub fn real_home() -> Option<PathBuf> {
    klug_paths::passwd_home()
}

// -----------------------------------------------------------------
// The process's provider and hooks
// -----------------------------------------------------------------

static PROVIDER: OnceLock<Arc<dyn KeyProvider>> = OnceLock::new();
static OLDER_SERVER: OnceLock<fn() -> Option<String>> = OnceLock::new();
static FATAL: OnceLock<fn(&str)> = OnceLock::new();

/// Install the process's key provider (kludge-core's `main`: the
/// [`platform_provider`]). The first install wins.
pub fn install_provider(p: Arc<dyn KeyProvider>) {
    let _ = PROVIDER.set(p);
}

/// Install the check a plaintext store's migration asks first: the
/// version of an older server that still holds the store, if one runs.
pub fn install_older_server_check(f: fn() -> Option<String>) {
    let _ = OLDER_SERVER.set(f);
}

/// Install what a refusal line ([`KEYCHAIN_UNAVAILABLE`],
/// [`OLDER_SERVER_RUNNING`], [`KEY_MISSING`], [`KEY_WRONG`]) does before
/// the open returns it as an error: the binary prints it and exits 1.
pub fn install_fatal(f: fn(&str)) {
    let _ = FATAL.set(f);
}

pub(crate) fn older_server() -> Option<String> {
    OLDER_SERVER.get().and_then(|f| f())
}

pub(crate) fn fatal(line: &str) {
    if let Some(f) = FATAL.get() {
        f(line);
    }
}

/// The provider this process uses: the installed one, else the default
/// (debug: `KLUDGE_TEST_DB_KEY`, else the fixed test key; release: none).
pub fn provider() -> Arc<dyn KeyProvider> {
    if let Some(p) = PROVIDER.get() {
        return p.clone();
    }
    default_provider()
}

#[cfg(debug_assertions)]
fn default_provider() -> Arc<dyn KeyProvider> {
    env_override().unwrap_or_else(|| Arc::new(FixedKey::new(DbKey::test_key())))
}

#[cfg(not(debug_assertions))]
fn default_provider() -> Arc<dyn KeyProvider> {
    Arc::new(Unavailable("no key provider in this process".into()))
}

/// `KLUDGE_TEST_DB_KEY`, honoured by debug builds only.
#[cfg(debug_assertions)]
fn env_override() -> Option<Arc<dyn KeyProvider>> {
    let hex = std::env::var(TEST_KEY_ENV).ok().filter(|v| !v.is_empty())?;
    Some(match DbKey::from_hex(&hex) {
        Some(k) => Arc::new(FixedKey::new(k)),
        None => Arc::new(Unavailable(format!("{TEST_KEY_ENV} is not 64 hex digits"))),
    })
}

/// What the binary installs: debug builds take `KLUDGE_TEST_DB_KEY`
/// first; then the macOS Keychain; on Linux (8.10.0) the Secret Service;
/// elsewhere nothing (every open is [`KEYCHAIN_UNAVAILABLE`]).
pub fn platform_provider() -> Arc<dyn KeyProvider> {
    #[cfg(debug_assertions)]
    if let Some(p) = env_override() {
        return p;
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(keychain::Keychain)
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(secret_service::SecretService)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Arc::new(Unavailable("no Keychain on this platform".into()))
    }
}

/// True in a cargo test binary ([`is_cargo_test_exe`]): the debug-build
/// guard that keeps every test off the Keychain even if one installs the
/// platform provider.
#[cfg(debug_assertions)]
pub(crate) fn in_test_binary() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|p| is_cargo_test_exe(&p))
}

/// Whether `exe` is where cargo puts a test binary, in any profile: in
/// `target/<profile>/deps/<name>-<hash>` before Rust 1.100, and in
/// `target/<profile>/build/<package>/<hash>/out/<name>-<hash>` since its
/// new build-dir layout. A final binary (`target/<profile>/kludge`, an
/// installed `~/.local/bin/kludge`) is neither.
pub(crate) fn is_cargo_test_exe(exe: &std::path::Path) -> bool {
    let up = |n: usize| exe.ancestors().nth(n).and_then(|d| d.file_name());
    up(1).is_some_and(|n| n == "deps")
        || (up(1).is_some_and(|n| n == "out") && up(4).is_some_and(|n| n == "build"))
}

#[cfg(target_os = "macos")]
mod keychain {
    //! The macOS Keychain provider.
    //!
    //! The item is written as 64 hex digits. The access class
    //! `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` (never synced,
    //! readable only while the Mac is unlocked) is honoured on macOS only
    //! by the data-protection keychain (`kSecUseDataProtectionKeychain`),
    //! which needs the `keychain-access-groups` entitlement - a
    //! provisioning-profile entitlement a self-signed binary cannot carry,
    //! so SecItemAdd answers `errSecMissingEntitlement` (-34018). That
    //! attempt comes first; on -34018 the item goes in the login keychain
    //! (file-based: never iCloud-synced; its ACL trusts the binary that
    //! created it, i.e. the stable `kludge-codesign` signature, and any
    //! other process gets a prompt). Reads look in the same two places.
    use super::{DbKey, KEYCHAIN_SERVICE, KeyError, KeyProvider};
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::passwords::{
        PasswordOptions, generic_password, set_generic_password_options,
    };

    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;
    const LABEL: &str = "kludge store key";

    pub struct Keychain;

    /// The `<why>` of an OSStatus.
    pub(super) fn why(code: i32) -> String {
        match code {
            // errSecInteractionNotAllowed: no UI (SSH, a daemon), locked
            -25308 => "keychain locked".into(),
            // errSecAuthFailed, errSecUserCanceled: a denied prompt
            -25293 | -128 => "access denied".into(),
            // errSecNoSuchKeychain, errSecNoDefaultKeychain
            -25294 | -25307 => "no Keychain on this platform".into(),
            n => format!("OSStatus {n}"),
        }
    }

    fn guard() -> Result<(), KeyError> {
        #[cfg(debug_assertions)]
        if super::in_test_binary() {
            return Err(KeyError("a test binary never reaches the Keychain".into()));
        }
        Ok(())
    }

    fn parse(bytes: Vec<u8>) -> Result<Option<DbKey>, KeyError> {
        let mut bytes = bytes;
        let out = match bytes.len() {
            64 => std::str::from_utf8(&bytes).ok().and_then(DbKey::from_hex),
            32 => {
                let mut a = [0u8; 32];
                a.copy_from_slice(&bytes);
                let k = DbKey::from_bytes(a);
                super::zero(&mut a);
                Some(k)
            }
            _ => None,
        };
        super::zero(&mut bytes);
        out.map(Some)
            .ok_or_else(|| KeyError("the Keychain item is not a 32-byte key".into()))
    }

    /// The item's bytes (`None`: no item) or the OSStatus.
    fn read_item(account: &str) -> Result<Option<Vec<u8>>, i32> {
        let mut dp = PasswordOptions::new_generic_password(KEYCHAIN_SERVICE, account);
        dp.use_protected_keychain();
        match generic_password(dp) {
            Ok(b) => return Ok(Some(b)),
            Err(e)
                if e.code() == ERR_SEC_ITEM_NOT_FOUND
                    || e.code() == ERR_SEC_MISSING_ENTITLEMENT => {}
            Err(e) => return Err(e.code()),
        }
        let login = PasswordOptions::new_generic_password(KEYCHAIN_SERVICE, account);
        match generic_password(login) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(e) => Err(e.code()),
        }
    }

    /// Write the item (data-protection keychain first, then login).
    fn write_item(account: &str, key: &DbKey) -> Result<(), i32> {
        let hex = key.hex();
        let mut dp = PasswordOptions::new_generic_password(KEYCHAIN_SERVICE, account);
        dp.use_protected_keychain();
        dp.set_access_synchronized(Some(false));
        dp.set_label(LABEL);
        if let Ok(ac) = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            0,
        ) {
            dp.set_access_control(ac);
        }
        match set_generic_password_options(hex.as_str().as_bytes(), dp) {
            Ok(()) => return Ok(()),
            Err(e) if e.code() == ERR_SEC_MISSING_ENTITLEMENT => {}
            Err(e) => return Err(e.code()),
        }
        let mut login = PasswordOptions::new_generic_password(KEYCHAIN_SERVICE, account);
        login.set_label(LABEL);
        set_generic_password_options(hex.as_str().as_bytes(), login).map_err(|e| e.code())
    }

    /// The reason of an OSStatus: with the UI off, an item locked to
    /// another build (errSecAuthFailed) or one that would need a prompt
    /// (errSecInteractionNotAllowed) is [`super::NEEDS_PROMPT`].
    pub(super) fn reason(code: i32, interactive: bool) -> KeyError {
        if !interactive && (code == -25293 || code == -25308) {
            return KeyError(super::NEEDS_PROMPT.into());
        }
        KeyError(why(code))
    }

    /// Run a Keychain call per this process's prompt policy: as it is
    /// when prompts are allowed, else on a `kludge-keychain` thread with
    /// the UI off, at most [`super::HEADLESS_BOUND`] (no answer:
    /// [`super::NEEDS_PROMPT`] - the server never waits on a prompt).
    fn call<T: Send + 'static>(
        f: impl FnOnce() -> Result<T, i32> + Send + 'static,
    ) -> Result<T, KeyError> {
        if super::interaction_allowed() {
            return f().map_err(|c| reason(c, true));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("kludge-keychain".into())
            .spawn(move || {
                // Process-wide, and never turned back on in a process
                // whose policy is no prompts.
                if let Ok(lock) =
                    security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
                {
                    std::mem::forget(lock);
                }
                let _ = tx.send(f());
            })
            .map_err(|e| KeyError(format!("no Keychain thread: {e}")))?;
        match rx.recv_timeout(super::HEADLESS_BOUND) {
            Ok(r) => r.map_err(|c| reason(c, false)),
            Err(_) => Err(KeyError(super::NEEDS_PROMPT.into())),
        }
    }

    impl KeyProvider for Keychain {
        fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError> {
            guard()?;
            let a = account.to_string();
            match call(move || read_item(&a))? {
                Some(b) => parse(b),
                None => Ok(None),
            }
        }

        fn set(&self, account: &str, key: &DbKey) -> Result<(), KeyError> {
            guard()?;
            let (a, k) = (account.to_string(), key.clone());
            call(move || write_item(&a, &k))
        }

        fn describe(&self, account: &str) -> String {
            format!("Keychain {KEYCHAIN_SERVICE}/{account}")
        }
    }
}

/// How long a Secret Service call may take when this process may prompt
/// (`kludge db unlock` in a terminal): a locked collection waits on its
/// unlock prompt, and the human needs time to answer it.
pub const INTERACTIVE_BOUND: std::time::Duration = std::time::Duration::from_secs(120);

/// The reason of a `keyring` error text that means nothing answers for
/// the Secret Service (no session bus, no `org.freedesktop.secrets` on
/// it): [`NO_SECRET_SERVICE_WHY`]; anything else keeps its text. Pure, so
/// it is tested on every platform.
pub fn secret_service_reason(text: &str) -> String {
    // libdbus's messages (what `keyring` shows: `DBus error: <message>`),
    // and the error names in case a message carries one.
    const UNREACHABLE: [&str; 14] = [
        // ServiceUnknown: no `org.freedesktop.secrets` on the bus.
        "org.freedesktop.secrets was not provided by any .service files",
        // Activation found a service file but it did not start.
        "Could not activate remote peer",
        "Process org.freedesktop.secrets exited",
        // No session bus.
        "Failed to connect to socket",
        "Unable to autolaunch",
        "DBUS_SESSION_BUS_ADDRESS",
        "Could not parse server address",
        "Connection refused",
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
        "org.freedesktop.DBus.Error.FileNotFound",
        "org.freedesktop.DBus.Error.NoServer",
        "org.freedesktop.DBus.Error.Spawn",
        "org.freedesktop.DBus.Error.NotSupported",
    ];
    if UNREACHABLE.iter().any(|m| text.contains(m)) {
        NO_SECRET_SERVICE_WHY.to_string()
    } else {
        format!("Secret Service: {text}")
    }
}

#[cfg(target_os = "linux")]
mod secret_service {
    //! The Secret Service provider (Linux, 8.10.0): `keyring` 3 over
    //! D-Bus (`sync-secret-service`, as Ply and Yoink), service
    //! [`KEYCHAIN_SERVICE`], the same account as the macOS item, the
    //! value 64 hex digits, in the default collection (gnome-keyring's
    //! `login`, unlocked at login by PAM). No Secret Service is
    //! [`super::NO_SECRET_SERVICE`] and a closed store - never a key file.
    //!
    //! Every call goes through the process's [`crate::secret_gate`]: the
    //! default collection's `Locked` property is read first (that never
    //! prompts), and a locked or missing keyring is refused without a
    //! request ([`super::KEYRING_LOCKED_WHY`], [`super::NO_KEYRING_WHY`]) -
    //! except for `kludge db unlock` at a terminal
    //! ([`super::set_unlock_prompt`]), the one caller that asks on purpose.
    //! A locked collection makes the service raise an unlock dialog that
    //! grabs the keyboard and pointer, and wait on it
    //! (`dbus-secret-service` waits up to a year). The request runs on a
    //! `kludge-keyring` thread, bounded: [`super::HEADLESS_BOUND`] with
    //! prompts off (the server, a headless CLI caller; running out is
    //! [`super::NEEDS_PROMPT`]), [`super::INTERACTIVE_BOUND`] with them on.
    //! After one request that failed or ran out, the gate refuses every
    //! later one with the same reason.
    use super::{DbKey, KEYCHAIN_SERVICE, KeyError, KeyProvider};
    use crate::secret_gate::{Asked, Gate};

    /// This process's gate.
    static GATE: Gate = Gate::new();

    pub struct SecretService;

    fn guard() -> Result<(), KeyError> {
        #[cfg(debug_assertions)]
        if super::in_test_binary() {
            return Err(KeyError(
                "a test binary never reaches the Secret Service".into(),
            ));
        }
        Ok(())
    }

    /// A `keyring` error as a [`KeyError`]: unreachable ->
    /// [`super::NO_SECRET_SERVICE_WHY`]; locked or a dismissed prompt ->
    /// [`super::NEEDS_PROMPT`] when this process may not prompt, else
    /// `Secret Service locked`.
    fn reason(e: &keyring::Error, interactive: bool) -> KeyError {
        match e {
            keyring::Error::NoStorageAccess(_) if !interactive => {
                KeyError(super::NEEDS_PROMPT.into())
            }
            keyring::Error::NoStorageAccess(_) => KeyError("Secret Service locked".into()),
            keyring::Error::PlatformFailure(inner) => {
                KeyError(super::secret_service_reason(&inner.to_string()))
            }
            keyring::Error::Ambiguous(items) => KeyError(format!(
                "{} Secret Service items match this account; keep one",
                items.len()
            )),
            e => KeyError(super::secret_service_reason(&e.to_string())),
        }
    }

    fn call<T: Send + 'static>(
        f: impl FnOnce() -> Result<T, keyring::Error> + Send + 'static,
    ) -> Result<T, KeyError> {
        let interactive = super::interaction_allowed();
        let bound = if interactive {
            super::INTERACTIVE_BOUND
        } else {
            super::HEADLESS_BOUND
        };
        let no_answer = move || {
            if interactive {
                KeyError(format!(
                    "Secret Service: no answer within {} s (is its collection locked?)",
                    bound.as_secs()
                ))
            } else {
                KeyError(super::NEEDS_PROMPT.into())
            }
        };
        let out = GATE.ask(
            "kludge-keyring",
            super::unlock_prompt_allowed(),
            bound,
            crate::secret_gate::probe,
            f,
            // What the gate repeats once it closes.
            |a| match a {
                Asked::Failed(e, _) => reason(e, interactive).0,
                Asked::NoAnswer(_) => no_answer().0,
                Asked::Blocked(b) => super::blocked_reason(b),
            },
        );
        match out {
            Ok(v) => Ok(v),
            Err(Asked::Blocked(b)) => Err(KeyError(super::blocked_reason(&b))),
            Err(Asked::Failed(e, _)) => Err(reason(&e, interactive)),
            Err(Asked::NoAnswer(_)) => Err(no_answer()),
        }
    }

    fn entry(account: &str) -> Result<keyring::Entry, keyring::Error> {
        keyring::Entry::new(KEYCHAIN_SERVICE, account)
    }

    impl KeyProvider for SecretService {
        fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError> {
            guard()?;
            let a = account.to_string();
            let got = call(move || match entry(&a)?.get_password() {
                Ok(s) => Ok(Some(super::Secret::new(s))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(e),
            })?;
            match got {
                None => Ok(None),
                Some(hex) => DbKey::from_hex(hex.as_str())
                    .map(Some)
                    .ok_or_else(|| KeyError("the Secret Service item is not a 32-byte key".into())),
            }
        }

        fn set(&self, account: &str, key: &DbKey) -> Result<(), KeyError> {
            guard()?;
            let (a, k) = (account.to_string(), key.clone());
            call(move || entry(&a)?.set_password(k.hex().as_str()))
        }

        fn describe(&self, account: &str) -> String {
            format!("Secret Service {KEYCHAIN_SERVICE}/{account}")
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A provider over a map, recording every `set`; optionally failing.
    #[derive(Default)]
    pub(crate) struct FakeKeys {
        pub items: Mutex<std::collections::HashMap<String, DbKey>>,
        pub sets: Mutex<Vec<String>>,
        pub fail_get: Option<String>,
        pub fail_set: Option<String>,
        /// `get` answers nothing after a `set` (a write that did not stick).
        pub forget: bool,
    }

    impl KeyProvider for FakeKeys {
        fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError> {
            if let Some(w) = &self.fail_get {
                return Err(KeyError(w.clone()));
            }
            if self.forget {
                return Ok(None);
            }
            Ok(self.items.lock().unwrap().get(account).cloned())
        }
        fn set(&self, account: &str, key: &DbKey) -> Result<(), KeyError> {
            self.sets.lock().unwrap().push(account.to_string());
            if let Some(w) = &self.fail_set {
                return Err(KeyError(w.clone()));
            }
            self.items
                .lock()
                .unwrap()
                .insert(account.to_string(), key.clone());
            Ok(())
        }
        fn describe(&self, account: &str) -> String {
            format!("fake {account}")
        }
    }

    #[test]
    fn debug_never_shows_the_bytes() {
        let k = DbKey::test_key();
        let shown = format!("{k:?} {:?} {:?}", k.hex(), k.raw_literal());
        assert_eq!(shown, "DbKey(****) Secret(****) Secret(****)");
        assert!(!shown.contains(&TEST_DB_KEY_HEX[..8]));
    }

    #[test]
    fn hex_round_trips_and_bad_hex_is_refused() {
        let k = DbKey::test_key();
        assert_eq!(k.hex().as_str(), TEST_DB_KEY_HEX);
        assert!(
            DbKey::from_hex(&TEST_DB_KEY_HEX.to_uppercase())
                .unwrap()
                .same_as(&k)
        );
        assert!(DbKey::from_hex("abc").is_none());
        assert!(DbKey::from_hex(&"zz".repeat(32)).is_none());
        assert_eq!(k.raw_literal().as_str(), format!("x'{TEST_DB_KEY_HEX}'"));
        let a = DbKey::generate().unwrap();
        let b = DbKey::generate().unwrap();
        assert!(!a.same_as(&b));
    }

    #[test]
    fn the_account_is_db_key_for_the_default_dir_only() {
        let home = Path::new("/Users/someone/.kludge");
        assert_eq!(keychain_account(home, Some(home)), "db-key");
        let other = keychain_account(Path::new("/tmp/scratch/.kludge"), Some(home));
        assert!(other.starts_with("db-key-"), "{other}");
        assert_eq!(other.len(), "db-key-".len() + 12);
        assert!(
            other["db-key-".len()..]
                .chars()
                .all(|c| c.is_ascii_hexdigit())
        );
        // Stable, and different per dir.
        assert_eq!(
            other,
            keychain_account(Path::new("/tmp/scratch/.kludge"), Some(home))
        );
        assert_ne!(
            other,
            keychain_account(Path::new("/tmp/scratch2/.kludge"), Some(home))
        );
        // No known home: never the default account.
        assert_ne!(keychain_account(home, None), "db-key");
        // sha256("/tmp/scratch/.kludge")[..6], computed independently.
        assert_eq!(other, "db-key-ca6e41c63238");
    }

    /// A home under the temp dir, its real path (`/tmp` is `/private/tmp`
    /// on macOS), with `rel` made under it.
    fn injected_home(tag: &str, rel: &[&str]) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("kludge-key-home-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for r in rel {
            std::fs::create_dir_all(home.join(r)).unwrap();
        }
        std::fs::canonicalize(&home).unwrap()
    }

    /// 8.8.0 (klug migrate): `db-key` for the real data dir, old
    /// (`~/.kludge`) and new (`~/.klugutils/data/kludge`), of the password
    /// database's home; never with `$KLUDGE_DB_PATH` or `$KLUG_HOME` set,
    /// nor for a scratch dir, nor under `$HOME` alone.
    #[test]
    fn the_account_is_db_key_for_the_old_and_the_new_real_dir() {
        let home = injected_home(
            "real",
            &[".kludge", ".klugutils/data/kludge", "scratch/.kludge"],
        );
        let env = klug_paths::MapEnv::new().with_passwd_home(&home);
        let old = home.join(".kludge").join("kludge.db");
        let new = home.join(".klugutils/data/kludge").join("kludge.db");
        assert_eq!(account_for_in(&env, &old, false), DEFAULT_ACCOUNT);
        assert_eq!(account_for_in(&env, &new, false), DEFAULT_ACCOUNT);
        // An override set: hashed, for either.
        for db in [&old, &new] {
            let a = account_for_in(&env, db, true);
            assert_ne!(a, DEFAULT_ACCOUNT, "{}", db.display());
            assert_eq!(a, keychain_account(&data_dir_of(db), None));
        }
        let klug_home = env.clone().with_var("KLUG_HOME", home.join(".klugutils"));
        assert_ne!(account_for_in(&klug_home, &new, false), DEFAULT_ACCOUNT);
        // A scratch dir: its hash, as before 8.8.0 (the canonical path's).
        let scratch = home.join("scratch/.kludge");
        let a = account_for_in(&env, &scratch.join("kludge.db"), false);
        assert_eq!(a, keychain_account(&scratch, Some(&home.join(".kludge"))));
        assert!(
            a.starts_with("db-key-") && a.len() == "db-key-".len() + 12,
            "{a}"
        );
        // `$HOME` is not the real home: a scratch HOME's `.kludge` hashes.
        let other = klug_paths::MapEnv::new()
            .with_var("HOME", &home)
            .with_passwd_home(home.join("scratch"));
        assert_ne!(account_for_in(&other, &old, false), DEFAULT_ACCOUNT);
        // The real dir whatever the overrides say: the test key's guard.
        assert!(is_users_real_dir_in(&home, &old));
        assert!(is_users_real_dir_in(&home, &new));
        assert!(!is_users_real_dir_in(&home, &scratch.join("kludge.db")));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The hash is unchanged by 8.8.0: klug-paths gives the vector the
    /// 7.0 code computed, and an existing scratch dir keeps its account.
    #[test]
    fn the_hashed_account_is_unchanged() {
        assert_eq!(
            klug_paths::hashed_account(DEFAULT_ACCOUNT, Path::new("/tmp/scratch/.kludge")),
            "db-key-ca6e41c63238"
        );
        let home = injected_home("hash", &["d"]);
        let d = home.join("d");
        let env = klug_paths::MapEnv::new().with_passwd_home(home.join("elsewhere"));
        assert_eq!(
            account_for_in(&env, &d.join("kludge.db"), false),
            keychain_account(&d, None)
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_scratch_home_is_not_the_default_data_dir() {
        let dir = std::env::temp_dir().join(format!("kludge-key-acct-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_ne!(account_for(&dir.join("kludge.db")), DEFAULT_ACCOUNT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mint_writes_then_reads_back_and_reuses_an_item() {
        let p = FakeKeys::default();
        let k = mint(&p, "db-key-x").unwrap();
        assert_eq!(*p.sets.lock().unwrap(), vec!["db-key-x".to_string()]);
        let again = mint(&p, "db-key-x").unwrap();
        assert!(again.same_as(&k));
        assert_eq!(
            p.sets.lock().unwrap().len(),
            1,
            "an item is reused, never rewritten"
        );
    }

    #[test]
    fn mint_reporting_says_whether_it_minted_with_no_extra_read() {
        let p = FakeKeys::default();
        let (k, minted) = mint_reporting(&p, "db-key-x").unwrap();
        assert!(minted);
        let (again, minted) = mint_reporting(&p, "db-key-x").unwrap();
        assert!(!minted);
        assert!(again.same_as(&k));
        assert_eq!(p.sets.lock().unwrap().len(), 1);
    }

    /// Linux: a request the gate refused (a locked keyring, none, no
    /// answer, an earlier failure) is one plain line naming the fix, and
    /// never the prompt line of a macOS rebuild.
    #[test]
    fn a_refused_keyring_request_names_the_fix() {
        use crate::secret_gate::{Blocked, State};
        assert_eq!(
            blocked_reason(&Blocked::Now(State::Locked)),
            "the login keyring is locked; unlock it, or run in a terminal: kludge db unlock"
        );
        assert_eq!(
            blocked_reason(&Blocked::Now(State::NoKeyring)),
            "there is no default keyring; to make one run in a terminal: kludge db unlock"
        );
        assert_eq!(
            blocked_reason(&Blocked::Now(State::NoAnswer)),
            "the Secret Service did not answer; run in a terminal: kludge db unlock"
        );
        // An earlier failure's reason is repeated as it was: the pinned
        // line it made stays the same line.
        assert_eq!(
            refusal_line(
                &KeyError(blocked_reason(&Blocked::Earlier(NEEDS_PROMPT.into()))),
                "db-key"
            ),
            key_needs_prompt_line("db-key")
        );
        assert_eq!(
            keychain_unavailable_line(&blocked_reason(&Blocked::Earlier(
                NO_SECRET_SERVICE_WHY.into()
            ))),
            NO_SECRET_SERVICE
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            keychain_unavailable_line(KEYRING_LOCKED_WHY),
            "kludge: the store key is in the Secret Service, which is unavailable here (the login keyring is locked; unlock it, or run in a terminal: kludge db unlock); the store stays closed"
        );
    }

    #[test]
    fn mint_fails_when_the_write_or_the_read_back_fails() {
        let p = FakeKeys {
            fail_set: Some("access denied".into()),
            ..Default::default()
        };
        assert_eq!(mint(&p, "a").unwrap_err().0, "access denied");
        let p = FakeKeys {
            forget: true,
            ..Default::default()
        };
        assert!(mint(&p, "a").unwrap_err().0.contains("read back"));
        let p = FakeKeys {
            fail_get: Some("keychain locked".into()),
            ..Default::default()
        };
        assert_eq!(mint(&p, "a").unwrap_err().0, "keychain locked");
        assert!(p.sets.lock().unwrap().is_empty());
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_pinned_lines_are_verbatim() {
        assert_eq!(
            keychain_unavailable_line("keychain locked"),
            "kludge: the store key is in the macOS Keychain, which is unavailable here (keychain locked); the store stays closed"
        );
        assert_eq!(
            older_server_line("6.15.0"),
            "kludge: the store needs a one-time encryption, but kludge server 6.15.0 is still running; run: kludge server restart"
        );
        assert_eq!(
            key_missing_line("db-key"),
            "kludge: the store is encrypted but this Mac's Keychain has no key for it (account db-key); restore it with: kludge db recover, or kludge db import <export>"
        );
        assert_eq!(
            key_wrong_line("db-key-0123456789ab"),
            "kludge: this Mac's Keychain key does not open the store (account db-key-0123456789ab); restore it with: kludge db recover, or kludge db import <export>"
        );
    }

    /// Linux (8.10.0): the Secret Service's lines, and no Secret Service
    /// at all is its own plain line.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_pinned_lines_are_verbatim() {
        assert_eq!(
            keychain_unavailable_line("Secret Service locked"),
            "kludge: the store key is in the Secret Service, which is unavailable here (Secret Service locked); the store stays closed"
        );
        assert_eq!(
            keychain_unavailable_line(NO_SECRET_SERVICE_WHY),
            "kludge: no Secret Service (start gnome-keyring); the store stays closed"
        );
        assert_eq!(
            older_server_line("5.5.0"),
            "kludge: the store needs a one-time encryption, but kludge server 5.5.0 is still running; run: kludge server restart"
        );
        assert_eq!(
            key_missing_line("db-key"),
            "kludge: the store is encrypted but this machine's Secret Service has no key for it (account db-key); restore it with: kludge db recover, or kludge db import <export>"
        );
        assert_eq!(
            key_wrong_line("db-key-0123456789ab"),
            "kludge: this machine's Secret Service key does not open the store (account db-key-0123456789ab); restore it with: kludge db recover, or kludge db import <export>"
        );
        assert_eq!(
            platform_provider_describe_for_tests("db-key"),
            "Secret Service dev.dhishumb.kludge/db-key"
        );
    }

    #[cfg(target_os = "linux")]
    fn platform_provider_describe_for_tests(account: &str) -> String {
        secret_service::SecretService.describe(account)
    }

    /// What `keyring`'s D-Bus errors become: nothing answering is the one
    /// plain reason, anything else keeps its text.
    #[test]
    fn an_unreachable_secret_service_is_its_own_reason() {
        for text in [
            // Seen on megabox (keyring 3.6.3, a bus with no Secret Service).
            "DBus error: The name org.freedesktop.secrets was not provided by any .service files",
            "DBus error: Unable to autolaunch a dbus-daemon without a $DISPLAY for X11",
            "DBus error: Failed to connect to socket /run/user/1/bus: No such file or directory",
            "DBus error: Failed to connect to socket /x: Connection refused",
            "DBus error: Process org.freedesktop.secrets exited with status 1",
            "x (org.freedesktop.DBus.Error.ServiceUnknown)",
        ] {
            assert_eq!(secret_service_reason(text), NO_SECRET_SERVICE_WHY, "{text}");
        }
        assert_eq!(
            secret_service_reason("DBus error: Did not receive a reply"),
            "Secret Service: DBus error: Did not receive a reply"
        );
        assert_eq!(
            keychain_unavailable_line(&secret_service_reason(
                "(org.freedesktop.DBus.Error.ServiceUnknown)"
            )),
            NO_SECRET_SERVICE
        );
    }

    #[cfg(all(target_os = "linux", debug_assertions))]
    #[test]
    fn a_test_binary_never_reaches_the_secret_service() {
        assert!(in_test_binary());
        // The guard answers before any D-Bus call is made.
        let e = secret_service::SecretService
            .get("db-key-guard-test")
            .unwrap_err();
        assert!(e.0.contains("test binary"), "{e:?}");
        let e = secret_service::SecretService
            .set("db-key-guard-test", &DbKey::test_key())
            .unwrap_err();
        assert!(e.0.contains("test binary"), "{e:?}");
    }

    #[test]
    fn a_locked_item_is_its_own_pinned_line() {
        assert_eq!(
            key_needs_prompt_line("db-key-0123456789ab"),
            "kludge: this build cannot read the store key without a prompt (account db-key-0123456789ab); run in a terminal: kludge db unlock"
        );
        assert_eq!(
            refusal_line(&KeyError(NEEDS_PROMPT.into()), "db-key"),
            key_needs_prompt_line("db-key")
        );
        assert_eq!(
            refusal_line(&KeyError("keychain locked".into()), "db-key"),
            keychain_unavailable_line("keychain locked")
        );
    }

    #[test]
    fn prompts_only_for_a_caller_at_a_terminal() {
        // The server never prompts, whatever its fds are.
        assert!(!interaction_policy(true, true, true));
        // Headless (Pluck): neither stdin nor stderr a terminal.
        assert!(!interaction_policy(false, false, false));
        assert!(interaction_policy(false, true, false));
        assert!(interaction_policy(false, false, true));
    }

    #[test]
    fn a_handed_key_answers_its_account_only() {
        let inner = Arc::new(FakeKeys::default());
        let handed = HandedKey::new("db-key-x".into(), DbKey::test_key(), inner.clone());
        assert!(
            handed
                .get("db-key-x")
                .unwrap()
                .unwrap()
                .same_as(&DbKey::test_key())
        );
        assert!(handed.get("db-key-y").unwrap().is_none());
        handed.set("db-key-y", &DbKey::test_key()).unwrap();
        assert_eq!(*inner.sets.lock().unwrap(), vec!["db-key-y".to_string()]);
        assert_eq!(format!("{:?}", handed.get("db-key-x").unwrap()), "Some(DbKey(****))");
    }

    /// A store a headless process may not read the key of is refused with
    /// the unlock line, and no key is ever minted for it.
    #[test]
    fn a_key_needing_a_prompt_never_mints() {
        let dir = std::env::temp_dir().join(format!("kludge-key-prompt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kludge.db");
        let locked = FakeKeys {
            fail_get: Some(NEEDS_PROMPT.into()),
            ..Default::default()
        };
        let e = crate::encrypt_migration::prepare(&db, &locked, &|| None).unwrap_err();
        assert_eq!(
            e,
            crate::encrypt_migration::OpenRefusal::Pinned(key_needs_prompt_line(&account_for(&db)))
        );
        assert!(locked.sets.lock().unwrap().is_empty(), "never minted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn with_the_ui_off_a_locked_item_needs_a_prompt() {
        assert_eq!(keychain::reason(-25293, false).0, NEEDS_PROMPT);
        assert_eq!(keychain::reason(-25308, false).0, NEEDS_PROMPT);
        assert_eq!(keychain::reason(-25293, true).0, "access denied");
        assert_eq!(keychain::reason(-25308, true).0, "keychain locked");
        assert_eq!(keychain::reason(-99, false).0, "OSStatus -99");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_reasons_name_the_status() {
        assert_eq!(keychain::why(-25308), "keychain locked");
        assert_eq!(keychain::why(-25293), "access denied");
        assert_eq!(keychain::why(-128), "access denied");
        assert_eq!(keychain::why(-99), "OSStatus -99");
    }

    #[test]
    fn both_cargo_layouts_are_test_binaries_and_a_final_binary_is_not() {
        use std::path::Path;
        for (p, test) in [
            ("/r/target/debug/deps/kludge_storage-f9fda131679a51c0", true),
            ("/r/target/release/deps/kludge-0123456789abcdef", true),
            (
                "/r/target/debug/build/kludge-storage/f9fda131679a51c0/out/kludge_storage-f9fda131679a51c0",
                true,
            ),
            ("/r/target/debug/kludge", false),
            ("/r/target/release/kludge", false),
            ("/Users/x/.local/bin/kludge", false),
            ("/r/target/debug/build/kludge-storage/out", false),
        ] {
            assert_eq!(is_cargo_test_exe(Path::new(p)), test, "{p}");
        }
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn a_test_binary_never_reaches_the_keychain() {
        assert!(in_test_binary());
        // The guard answers before any Security call is made.
        let e = keychain::Keychain.get("db-key-guard-test").unwrap_err();
        assert!(e.0.contains("test binary"), "{e:?}");
        let e = keychain::Keychain
            .set("db-key-guard-test", &DbKey::test_key())
            .unwrap_err();
        assert!(e.0.contains("test binary"), "{e:?}");
    }

    #[test]
    fn an_uninstalled_process_uses_the_test_key_in_debug() {
        // Test binaries install nothing.
        if cfg!(debug_assertions) && std::env::var(TEST_KEY_ENV).is_err() {
            let k = provider().get("anything").unwrap().unwrap();
            assert!(k.same_as(&DbKey::test_key()));
            assert_eq!(provider().describe("x"), "test key");
        }
    }
}
