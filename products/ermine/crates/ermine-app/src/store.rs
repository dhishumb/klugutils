//! Ermine's encrypted store: `~/.ermine/store.db`, SQLCipher 4, holding the browsing
//! history (qutebrowser's tables), the sessions and the never-save list for passwords.
//! Nothing of them is written in plain text any more.
//!
//! - **The key** is 32 random bytes kept as a generic password in the login keychain
//!   (service [`SERVICE`], account `db-key`; never synced to iCloud), or on Linux in the
//!   Secret Service through `secret-tool`. No key file. It is opened as a raw key
//!   (`PRAGMA key = "x'<hex>'"`), no passphrase KDF. The Keychain item's ACL names the
//!   program that made it, and with no Apple team ID macOS partitions the item by cdhash:
//!   every new build reads it after one dialog. `ermine store unlock` (run by
//!   `install.sh`) takes that dialog in the foreground; `ermine store` run headless
//!   never shows it (`HEADLESS`).
//! - **Scratch directories never touch the real key.** The account is `db-key` only for
//!   the real store (`~/.ermine` under the home the password database gives this uid, not
//!   `$HOME`); every other data directory (an `ERMINE_DIR`, a test, a scratch `HOME`) uses
//!   `db-key-<12 hex of sha256(canonical dir)>`. Unit tests keep their keys in memory
//!   (`cfg(test)`); a debug build takes `ERMINE_TEST_KEY` (64 hex) for a scratch account;
//!   `ERMINE_TEST_KEYCHAIN` (a keychain file) holds scratch accounts' items. The real
//!   account takes none of them: with one set, its store stays closed (`choose_keyring`).
//! - **No Keychain, no store.** When the key cannot be read, the store stays closed (no
//!   history, no sessions) and the statusbar says why; there is no plain-text fallback.
//!   When the store exists but the Keychain has no key for it, or one that does not open
//!   it, a fresh key is never made over it: the message names `ermine store recover` and
//!   `ermine store import`.
//! - **Migration.** A plain `history.sqlite` (Ermine before 2.0, or one copied from
//!   qutebrowser) is exported into an empty store with `sqlcipher_export` (merged into
//!   one with rows, in one transaction), checked (`integrity_check`, row counts, the copy
//!   opened with the key read back from the keyring), renamed into place, and only then
//!   deleted with its `-wal`/`-shm`/`*.bak`. A crash before the rename leaves the plain
//!   file for the next start; one after it is recognised by the fingerprint the store
//!   recorded with the rows (`Step` marks where a crash may fall). Session files
//!   (`sessions/*.toml`) and `passwords-never` move in the same way; a session file
//!   dropped there later is taken in on the next start or session command.
//! - **Moving to another Mac:** `ermine store export|import` (a copy under a passphrase)
//!   and `store seal|recover` (the key sealed to the user's age recovery key, `recovery`).
//!   `cli` is the command line; `docs/SECURITY.md` the user's description.

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The Keychain service every Ermine store key is filed under.
pub const SERVICE: &str = "dev.dhishumb.ermine";
/// The account of the real store's key.
pub const REAL_ACCOUNT: &str = "db-key";
/// The debug-only fixed key for scratch stores (64 hex).
pub const TEST_KEY_VAR: &str = "ERMINE_TEST_KEY";
/// The store's file in the data directory.
pub const FILE: &str = "store.db";
/// The plain-text history Ermine wrote before 2.0 (and qutebrowser writes).
pub const PLAIN_HISTORY: &str = "history.sqlite";
/// The Keychain item's label, as Keychain Access shows it.
const LABEL: &str = "Ermine store key";

// ---------------------------------------------------------------------------------------
// The key

/// A 32-byte raw key. `Debug` hides it; the bytes are overwritten on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; 32]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: `b` is a valid, aligned byte of the array.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

/// A string holding key material (hex, a passphrase, an age secret), zeroed on drop.
pub struct Wiped(String);

impl Wiped {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8, and the string is not used again.
        for b in unsafe { self.0.as_mut_vec() }.iter_mut() {
            // SAFETY: `b` is a valid, aligned byte of the vector.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

impl std::fmt::Debug for Wiped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wiped(…)")
    }
}

impl Key {
    /// 32 bytes from the system's random source.
    pub fn generate() -> Result<Self, String> {
        use std::io::Read;
        let mut out = [0u8; 32];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut out))
            .map_err(|e| format!("no random bytes for a key: {e}"))?;
        Ok(Self(out))
    }

    fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; 32]>::try_from(bytes).ok().map(Self)
    }

    fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.trim();
        if hex.len() != 64 || !hex.is_ascii() {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(out))
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn hex(&self) -> Wiped {
        let mut s = String::with_capacity(64);
        for b in self.0 {
            s.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
            s.push(char::from_digit((b & 15) as u32, 16).unwrap_or('0'));
        }
        Wiped(s)
    }

    /// The `PRAGMA key` / `ATTACH … KEY` literal: `"x'<64 hex>'"`, a raw key.
    fn literal(&self) -> Wiped {
        Wiped(format!("\"x'{}'\"", self.hex().expose()))
    }
}

/// A passphrase as a `PRAGMA key` literal: SQLCipher derives the key from it with its
/// default KDF (PBKDF2-HMAC-SHA512, 256,000 iterations in SQLCipher 4).
fn passphrase_literal(pass: &str) -> Wiped {
    Wiped(format!("'{}'", pass.replace('\'', "''")))
}

// ---------------------------------------------------------------------------------------
// Accounts

/// `dir` with every symlink resolved (`/tmp` is `/private/tmp` on macOS), also before it
/// exists: its nearest existing ancestor resolved, the rest appended.
fn canonical(dir: &Path) -> PathBuf {
    klug_paths::canonical(dir)
}

/// The Keychain account for the store in `dir`: `db-key` for the real one,
/// `db-key-<12 hex of sha256(canonical dir)>` for any other. The real one is the user's
/// own folder, old (`~/.ermine`) or new (`~/.klugutils/data/ermine`), under the home the
/// password database gives this uid, found without `ERMINE_DIR` or `KLUG_HOME` set: the
/// rule every klugutils product shares (`klug_paths::key_account`). Unit tests have no
/// real directory, so they never name the real account.
pub fn account_for(dir: &Path) -> String {
    named_account(REAL_ACCOUNT, dir)
}

/// `base` for the real directory, `base-<12 hex of sha256(canonical dir)>` for any other.
fn named_account(base: &str, dir: &Path) -> String {
    if cfg!(test) {
        return klug_paths::hashed_account(base, &canonical(dir));
    }
    named_account_in(
        &klug_paths::System,
        base,
        dir,
        std::env::var_os("ERMINE_DIR").is_some(),
    )
}

/// [`named_account`] with the environment given, and whether `ERMINE_DIR` is set: a folder
/// named through it is never the real one, not even `~/.ermine` itself.
fn named_account_in(env: &dyn klug_paths::Env, base: &str, dir: &Path, dir_set: bool) -> String {
    klug_paths::key_account_in(env, klug_paths::Product::Ermine, base, dir, dir_set)
}

/// The account of the login keychain item Chromium keeps the cookie key in (OSCrypt,
/// macOS; `main` passes it to CEF as `keychain_account_name`, with [`SERVICE`]):
/// `cookies` for the real directory, `cookies-<12 hex>` for any other, by the store
/// key's rule.
pub fn cookie_account(dir: &Path) -> String {
    named_account(COOKIE_ACCOUNT, dir)
}

/// The cookie key's account for the real directory.
pub const COOKIE_ACCOUNT: &str = "cookies";

// ---------------------------------------------------------------------------------------
// Where keys are kept

enum Keyring {
    /// Unit tests: an in-memory map per account.
    #[cfg(test)]
    Fake,
    /// `ERMINE_TEST_KEY` (debug builds, scratch accounts).
    Fixed(Key),
    /// macOS: the login keychain, or a test keychain file (scratch accounts only).
    #[cfg(target_os = "macos")]
    Keychain(Option<PathBuf>),
    /// Linux: the Secret Service through this `secret-tool`.
    #[cfg(not(target_os = "macos"))]
    SecretTool(String),
    /// No place for a key: why.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Missing(String),
}

#[cfg(test)]
pub(crate) mod fake {
    //! The unit tests' keyring: per account, with a switch that makes it unreachable.
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;

    pub static KEYS: Mutex<BTreeMap<String, [u8; 32]>> = Mutex::new(BTreeMap::new());
    pub static DOWN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
}

fn keyring(account: &str) -> Keyring {
    #[cfg(test)]
    {
        let _ = account;
        Keyring::Fake
    }
    #[cfg(not(test))]
    {
        choose_keyring(
            account,
            &Overrides::from_env(),
            cfg!(debug_assertions),
            find_secret_tool,
        )
    }
}

/// The test overrides in the environment: `ERMINE_TEST_KEY` (64 hex) and
/// `ERMINE_TEST_KEYCHAIN` (a keychain file, macOS).
#[derive(Default)]
struct Overrides {
    key: Option<String>,
    keychain: Option<PathBuf>,
}

impl Overrides {
    #[cfg_attr(test, allow(dead_code))]
    fn from_env() -> Self {
        Self {
            key: std::env::var(TEST_KEY_VAR)
                .ok()
                .filter(|v| !v.trim().is_empty()),
            keychain: std::env::var_os("ERMINE_TEST_KEYCHAIN")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from),
        }
    }

    fn any(&self) -> bool {
        self.key.is_some() || self.keychain.is_some()
    }
}

#[cfg_attr(test, allow(dead_code))]
fn find_secret_tool() -> Option<String> {
    #[cfg(target_os = "macos")]
    return None;
    #[cfg(not(target_os = "macos"))]
    return crate::process::which("secret-tool");
}

/// Where the key of `account` is kept. The real account takes no override: with one set
/// (a test pointed at the real directory by mistake) its store stays closed rather than
/// use the user's item. Scratch accounts take `ERMINE_TEST_KEY` in debug builds only,
/// and the test keychain file.
fn choose_keyring(
    account: &str,
    env: &Overrides,
    debug: bool,
    secret_tool: impl FnOnce() -> Option<String>,
) -> Keyring {
    let real = account == REAL_ACCOUNT;
    if real && env.any() {
        return Keyring::Missing(format!(
            "{TEST_KEY_VAR} or ERMINE_TEST_KEYCHAIN is set, and neither applies to the real \
             store; unset them"
        ));
    }
    if !real
        && debug
        && let Some(hex) = &env.key
    {
        return match Key::from_hex(hex) {
            Some(k) => Keyring::Fixed(k),
            None => Keyring::Missing(format!("{TEST_KEY_VAR} is not 64 hex digits")),
        };
    }
    #[cfg(target_os = "macos")]
    {
        let _ = secret_tool;
        Keyring::Keychain(env.keychain.clone().filter(|_| !real))
    }
    #[cfg(not(target_os = "macos"))]
    match secret_tool() {
        Some(tool) => Keyring::SecretTool(tool),
        None => Keyring::Missing(format!(
            "the store's key needs {}",
            crate::passwords::LINUX_PACKAGES
        )),
    }
}

/// Where this system keeps the key, for messages.
pub fn keyring_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "this Mac's Keychain"
    } else {
        "the Secret Service"
    }
}

#[cfg(not(target_os = "macos"))]
fn secret_tool_attrs(account: &str) -> Vec<String> {
    ["service", SERVICE, "account", account]
        .map(String::from)
        .to_vec()
}

fn kr_get(kr: &Keyring, account: &str) -> Result<Option<Key>, String> {
    match kr {
        #[cfg(test)]
        Keyring::Fake => {
            if fake::DOWN.lock().unwrap().contains(account) {
                return Err("the test keyring is down".into());
            }
            Ok(fake::KEYS.lock().unwrap().get(account).map(|b| Key(*b)))
        }
        Keyring::Fixed(k) => Ok(Some(k.clone())),
        #[cfg(target_os = "macos")]
        Keyring::Keychain(kc) => {
            match crate::passwords::keychain::generic_get(kc.as_deref(), SERVICE, account)? {
                None => Ok(None),
                Some(mut bytes) => {
                    let k = Key::from_slice(&bytes);
                    bytes.iter_mut().for_each(|b| *b = 0);
                    k.map(Some).ok_or_else(|| {
                        format!("the Keychain item {SERVICE} / {account} is not a 32-byte key")
                    })
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        Keyring::SecretTool(tool) => {
            let mut args = vec!["lookup".to_string()];
            args.extend(secret_tool_attrs(account));
            let (ok, out, err) = crate::passwords::secret_tool::run(tool, &args, None)?;
            if !ok {
                // A dismissed unlock dialog ends the lookup like "no item", only slowly.
                return if err.is_empty() && crate::secret_service::last_call_slow() {
                    Err(DISMISSED.into())
                } else if err.is_empty() {
                    Ok(None)
                } else {
                    Err(format!("secret-tool lookup: {err}"))
                };
            }
            Key::from_hex(out.expose())
                .map(Some)
                .ok_or_else(|| format!("the Secret Service item for {account} is not a key"))
        }
        Keyring::Missing(why) => Err(why.clone()),
    }
}

/// A lookup that failed slowly with nothing on stderr: its unlock dialog was dismissed.
#[cfg(not(target_os = "macos"))]
const DISMISSED: &str = "the keyring stayed locked (its unlock dialog was dismissed or not \
     answered)";

fn kr_set(kr: &Keyring, account: &str, k: &Key) -> Result<(), String> {
    match kr {
        #[cfg(test)]
        Keyring::Fake => {
            if fake::DOWN.lock().unwrap().contains(account) {
                return Err("the test keyring is down".into());
            }
            fake::KEYS.lock().unwrap().insert(account.to_string(), k.0);
            Ok(())
        }
        Keyring::Fixed(fixed) if fixed == k => Ok(()),
        Keyring::Fixed(_) => Err(format!(
            "{TEST_KEY_VAR} is fixed; it cannot take another key"
        )),
        #[cfg(target_os = "macos")]
        Keyring::Keychain(kc) => crate::passwords::keychain::generic_set(
            kc.as_deref(),
            SERVICE,
            account,
            LABEL,
            k.bytes(),
        ),
        #[cfg(not(target_os = "macos"))]
        Keyring::SecretTool(tool) => {
            let mut args = vec!["store".to_string(), format!("--label={LABEL} ({account})")];
            args.extend(secret_tool_attrs(account));
            let hex = k.hex();
            let (ok, _out, err) =
                crate::passwords::secret_tool::run(tool, &args, Some(hex.expose()))?;
            if ok {
                Ok(())
            } else {
                Err(format!("secret-tool store: {err}"))
            }
        }
        Keyring::Missing(why) => Err(why.clone()),
    }
}

fn kr_delete(kr: &Keyring, account: &str) -> Result<bool, String> {
    match kr {
        #[cfg(test)]
        Keyring::Fake => Ok(fake::KEYS.lock().unwrap().remove(account).is_some()),
        Keyring::Fixed(_) => Ok(false),
        #[cfg(target_os = "macos")]
        Keyring::Keychain(kc) => {
            crate::passwords::keychain::generic_delete(kc.as_deref(), SERVICE, account)
        }
        #[cfg(not(target_os = "macos"))]
        Keyring::SecretTool(tool) => {
            let found = kr_get(kr, account)?.is_some();
            let mut args = vec!["clear".to_string()];
            args.extend(secret_tool_attrs(account));
            let (ok, _out, err) = crate::passwords::secret_tool::run(tool, &args, None)?;
            if !ok && !err.is_empty() {
                return Err(format!("secret-tool clear: {err}"));
            }
            Ok(found)
        }
        Keyring::Missing(why) => Err(why.clone()),
    }
}

/// The key kept for the store in `dir`, None when there is none. For this run's
/// directory a key handed across an exec ([`take_handed_key`]) answers instead of the
/// keyring: the process that handed it read it from there.
pub fn load_key(dir: &Path) -> Result<Option<Key>, String> {
    if let Some(k) = handed_for(dir) {
        return Ok(Some(k));
    }
    let account = account_for(dir);
    kr_get(&keyring(&account), &account).map_err(|e| {
        #[cfg(target_os = "macos")]
        if HEADLESS.load(std::sync::atomic::Ordering::Relaxed)
            && crate::passwords::keychain::needs_prompt(&e)
        {
            return needs_unlock(&account);
        }
        #[cfg(target_os = "macos")]
        if crate::passwords::keychain::needs_prompt(&e) {
            // A new build reads the item only after a dialog; refused or not shown.
            return format!(
                "the store's key could not be read from {} ({e}); run in a terminal: ermine \
                 store unlock",
                keyring_name()
            );
        }
        format!(
            "the store's key could not be read from {} ({e})",
            keyring_name()
        )
    })
}

/// `ermine store` run with neither stdin nor stderr on a terminal (Pluck's calls): the
/// Keychain may not show a dialog, so a build it has not yet trusted fails at once.
static HEADLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Every new build is a new program to the Keychain (no team ID: the item is partitioned
/// by cdhash), so its first read asks once; headless, that read is refused instead.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn needs_unlock(account: &str) -> String {
    format!(
        "this build cannot read the store key without a prompt (account {account}); run in \
         a terminal: ermine store unlock"
    )
}

/// Make a key for the store in `dir` and keep it; read back, so a store is only ever
/// encrypted with a key the Keychain really holds. Only for a directory with no key.
fn create_key(dir: &Path) -> Result<Key, String> {
    let account = account_for(dir);
    let kr = keyring(&account);
    // A locked keyring: a lookup whose unlock dialog was dismissed answers like "no item",
    // so a store after it would ask a second time. `ermine store unlock` stores (and so
    // asks, once) only when the lookup was quick: no dialog came up, the keyring has no
    // item of ours. The browser's gate refuses both before they run.
    #[cfg(not(target_os = "macos"))]
    if matches!(kr, Keyring::SecretTool(_)) {
        use crate::secret_service::{State, last_call_slow, probe};
        let s = probe();
        if s == State::NoAnswer || (s == State::Locked && (!cli() || last_call_slow())) {
            return Err(format!(
                "{} is locked (or does not answer), so no key was made; unlock it and try \
                 again",
                keyring_name()
            ));
        }
    }
    let k = match &kr {
        Keyring::Fixed(fixed) => fixed.clone(),
        _ => Key::generate()?,
    };
    kr_set(&kr, &account, &k).map_err(|e| {
        format!(
            "the store's key could not be kept in {} ({e})",
            keyring_name()
        )
    })?;
    let back = kr_get(&kr, &account)?.ok_or("the key was not kept")?;
    if back != k {
        return Err(format!("{} gave back a different key", keyring_name()));
    }
    tracing::info!(account, "store: made a key in {}", keyring_name());
    Ok(k)
}

/// Keep `k` as the key of the store in `dir`, replacing the one kept (recover).
fn put_key(dir: &Path, k: &Key) -> Result<(), String> {
    let account = account_for(dir);
    let kr = keyring(&account);
    kr_set(&kr, &account, k).map_err(|e| {
        format!(
            "the store's key could not be kept in {} ({e})",
            keyring_name()
        )
    })?;
    match kr_get(&kr, &account)? {
        Some(back) if &back == k => Ok(()),
        _ => Err(format!("{} gave back a different key", keyring_name())),
    }
}

/// Forget the key of a *scratch* store (never the real one): what a scratch run does when
/// it is done. True when there was one.
#[cfg_attr(not(test), allow(dead_code))]
pub fn forget_key(dir: &Path) -> Result<bool, String> {
    let account = account_for(dir);
    if account == REAL_ACCOUNT {
        return Err("refusing to forget the real store's key".into());
    }
    kr_delete(&keyring(&account), &account)
}

// ---------------------------------------------------------------------------------------
// SQLCipher

pub fn store_path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// The file starts with SQLite's own header: plain text. An empty or missing file is not.
pub fn is_plaintext(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|_| &head == b"SQLite format 3\0")
}

/// `PRAGMA key` as the very first statement, the literal as is (a bound parameter would
/// turn the raw form into a passphrase). `cipher_memory_security` (wipe every buffer
/// SQLCipher frees) only when [`MEMORY_SECURITY`] says so: see there for its cost.
fn apply_key(conn: &Connection, literal: &Wiped) -> rusqlite::Result<()> {
    conn.execute_batch(&format!("PRAGMA key = {};", literal.expose()))?;
    if MEMORY_SECURITY {
        conn.execute_batch("PRAGMA cipher_memory_security = ON;")?;
    }
    Ok(())
}

/// Whether connections turn `cipher_memory_security` on (process-wide once set). Measured
/// on an M-series Mac with `tests::memory_security_cost` (release, 5000 visits, runs
/// interleaved): opening the store and loading the completion list takes 3.3 ms from a
/// plain file, 4.8 ms encrypted and 6.1 ms encrypted with this on; a visit's write 35 µs
/// plain, 65 µs encrypted either way. All of it on the history worker, once per start:
/// worth wiping the freed buffers.
const MEMORY_SECURITY: bool = true;

/// Open `path` with a key literal and prove the key fits (SQLCipher only finds out on
/// the first read).
fn open_raw(path: &Path, literal: &Wiped) -> Result<Connection, String> {
    let at = |e: rusqlite::Error| format!("{}: {e}", path.display());
    if !path.exists() {
        // Made 0600 before SQLite opens it; its `-wal` and `-shm` take the same mode.
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let conn = Connection::open(path).map_err(at)?;
    apply_key(&conn, literal).map_err(at)?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(at)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(at)?;
    Ok(conn)
}

/// Whether `literal` opens the database at `path`: false when SQLCipher finds the file
/// is no database under that key, an error for anything else (a locked file, I/O).
fn opens(path: &Path, literal: &Wiped) -> Result<bool, String> {
    let conn = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let tried = apply_key(&conn, literal)
        .and_then(|_| conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())));
    match tried {
        Ok(()) => Ok(true),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ErrorCode::NotADatabase =>
        {
            Ok(false)
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Open the store at `path` with `k` (creating it), WAL on, every table there.
pub fn open_store(path: &Path, k: &Key) -> Result<Connection, String> {
    let conn = open_raw(path, &k.literal())?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;",
    )
    .map_err(|e| e.to_string())?;
    schema(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// qutebrowser's history tables, and Ermine's sessions and notes.
fn schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS History (url TEXT NOT NULL, title TEXT NOT NULL, atime INTEGER NOT NULL, redirect BOOLEAN NOT NULL);
         CREATE INDEX IF NOT EXISTS HistoryIndex ON History (url ASC);
         CREATE INDEX IF NOT EXISTS HistoryAtimeIndex ON History (atime ASC);
         CREATE TABLE IF NOT EXISTS CompletionHistory (url TEXT PRIMARY KEY, title TEXT NOT NULL, last_atime INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS CompletionHistoryAtimeIndex ON CompletionHistory (last_atime ASC);
         CREATE TABLE IF NOT EXISTS CompletionMetaInfo (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS ErmineSessions (name TEXT PRIMARY KEY, body TEXT NOT NULL, saved INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS ErmineMeta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )
}

/// 0600 on a file Ermine made (umask 077 does it too; this covers a copy made elsewhere).
fn private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

/// Rows per table, every table, by name.
pub fn table_counts(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let names: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             ORDER BY name",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    names
        .into_iter()
        .map(|n| {
            let c: i64 =
                conn.query_row(&format!("SELECT count(*) FROM \"{n}\""), [], |r| r.get(0))?;
            Ok((n, c))
        })
        .collect()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |r| {
        r.get(0)
    })
    .unwrap_or(0)
}

fn sidecars(path: &Path) -> [PathBuf; 3] {
    let p = path.display();
    [
        PathBuf::from(format!("{p}-wal")),
        PathBuf::from(format!("{p}-shm")),
        PathBuf::from(format!("{p}-journal")),
    ]
}

/// Delete a SQLite file with its `-wal`, `-shm` and `-journal`, quietly.
fn remove_with_sidecars(path: &Path) {
    let _ = std::fs::remove_file(path);
    for s in sidecars(path) {
        let _ = std::fs::remove_file(s);
    }
}

/// Copy the database open in `from` into a new file `to`, encrypted with `literal`
/// (a raw key or a passphrase), through `sqlcipher_export`, keeping `user_version`. `to`
/// must not exist. Checked after: `integrity_check` and the row counts of every table.
/// The counts.
fn export_copy(
    from: &Connection,
    to: &Path,
    literal: &Wiped,
) -> Result<Vec<(String, i64)>, String> {
    {
        // Made 0600 before SQLite writes into it.
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let to_sql = to.display().to_string().replace('\'', "''");
    from.execute_batch(&format!(
        "ATTACH DATABASE '{to_sql}' AS copy KEY {};",
        literal.expose()
    ))
    .map_err(|e| format!("attach: {e}"))?;
    // One read transaction: the copy and the counts see the same rows while a running
    // Ermine keeps writing (WAL).
    let copied = (|| -> rusqlite::Result<(i64, Vec<(String, i64)>)> {
        let tx = from.unchecked_transaction()?;
        tx.query_row("SELECT sqlcipher_export('copy')", [], |_| Ok(()))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let want = table_counts(&tx)?;
        tx.commit()?;
        Ok((version, want))
    })();
    let _ = from.execute_batch("DETACH DATABASE copy;");
    let (version, want) = copied.map_err(|e| format!("sqlcipher_export: {e}"))?;
    let copy = open_raw(to, literal)?;
    copy.pragma_update(None, "user_version", version)
        .map_err(|e| e.to_string())?;
    check_copy(&copy, &want)?;
    Ok(want)
}

/// `integrity_check` is ok and every table has the rows `want` says.
fn check_copy(conn: &Connection, want: &[(String, i64)]) -> Result<(), String> {
    let ok: String = conn
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .map_err(|e| format!("integrity_check: {e}"))?;
    if ok != "ok" {
        return Err(format!("integrity_check on the copy: {ok}"));
    }
    let got = table_counts(conn).map_err(|e| e.to_string())?;
    if got != want {
        return Err(format!(
            "the copy's row counts differ ({} tables)",
            want.len()
        ));
    }
    Ok(())
}

fn meta_get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM ErmineMeta WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .ok()
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO ErmineMeta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )
    .map(|_| ())
}

/// The SQLCipher version (`4.x.y community`), for status lines.
fn cipher_version(conn: &Connection) -> String {
    conn.query_row("PRAGMA cipher_version", [], |r| r.get::<_, String>(0))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// The browser's store

static STATE: OnceLock<Result<Key, String>> = OnceLock::new();

/// Open the store of `crate::ermine_dir()` for this run: key, migration, session files,
/// recovery seal. Once; later calls see the first answer. An error leaves the store
/// closed for the run (history and sessions off), with the reason for the statusbar.
pub fn init() -> Result<(), String> {
    STATE
        .get_or_init(|| {
            let dir = crate::ermine_dir();
            prepare(&dir).inspect_err(|e| tracing::error!("store: {e}"))
        })
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}

/// Chromium's own history in the profile (plain SQLite, URLs and titles, its favicons and
/// predictor tables): Ermine never reads it, and `history.saving_disabled`
/// (`site_settings::prefs`) keeps it from recording since 2.0.
const CHROMIUM_HISTORY: &[&str] = &[
    "History",
    "Top Sites",
    "Visited Links",
    "Network Action Predictor",
    "Shortcuts",
    "Favicons",
];

/// Delete Chromium's history files from `profile` (`cache/cef/default`), with their
/// `-journal`/`-wal`, before CEF opens the profile: what 1.x let Chromium record does not
/// stay behind in plain text. Every start, since Chromium makes them again (empty). The
/// number of files deleted.
pub fn forget_chromium_history(profile: &Path) -> usize {
    // Another Chromium still holds the profile (a second instance started anyway): its
    // files are its own.
    if profile.join("SingletonLock").symlink_metadata().is_ok() {
        return 0;
    }
    let mut n = 0;
    for name in CHROMIUM_HISTORY {
        let path = profile.join(name);
        for f in std::iter::once(path.clone()).chain(sidecars(&path)) {
            if std::fs::remove_file(&f).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// The store as `ermine://version` shows it: the file, SQLCipher's version and crypto
/// provider and where the key is, or why it is closed.
pub fn describe() -> String {
    static INFO: OnceLock<String> = OnceLock::new();
    match key() {
        Err(e) => format!("closed: {e}"),
        Ok(_) => INFO
            .get_or_init(|| {
                let dir = crate::ermine_dir();
                let cipher = connect()
                    .map(|c| {
                        let provider: String = c
                            .query_row("PRAGMA cipher_provider", [], |r| r.get(0))
                            .unwrap_or_default();
                        format!("SQLCipher {}, {provider}", cipher_version(&c))
                    })
                    .unwrap_or_else(|e| e);
                format!(
                    "{} ({cipher}); key in {}, service {SERVICE}, account {}",
                    store_path(&dir).display(),
                    keyring_name(),
                    account_for(&dir)
                )
            })
            .clone(),
    }
}

/// This run's key, or why the store is closed.
/// `main` opens the store on a thread of its own while CEF initializes (`init_in_background`),
/// so the first caller may wait for it here.
pub fn key() -> Result<&'static Key, String> {
    if STARTED.load(std::sync::atomic::Ordering::Acquire) {
        let deadline = std::time::Instant::now() + OPEN_WAIT;
        loop {
            if let Some(state) = STATE.get() {
                return state.as_ref().map_err(Clone::clone);
            }
            if std::time::Instant::now() > deadline {
                return Err(format!(
                    "the store is still opening after {} s (is {} waiting for an answer?)",
                    OPEN_WAIT.as_secs(),
                    keyring_name()
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    match STATE.get() {
        Some(Ok(k)) => Ok(k),
        Some(Err(e)) => Err(e.clone()),
        None => Err("the store is not open yet".into()),
    }
}

/// Whether [`init_in_background`] runs (or ran): [`key`] then waits for its answer.
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`init`] on a thread of its own: the keyring call (which may wait for a dialog) and a
/// migration overlap CEF's start instead of delaying it. [`key`] waits for the answer.
pub fn init_in_background() {
    STARTED.store(true, std::sync::atomic::Ordering::Release);
    // Linux: the login keyring is locked or missing (`secret_service::at_start`, probed
    // before this): reading the key would raise the unlock dialog, so the store stays
    // closed at once with the line the statusbar shows. A key handed across an exec needs
    // no keyring.
    #[cfg(target_os = "linux")]
    {
        let dir = crate::ermine_dir();
        let account = account_for(&dir);
        if !crate::test_mock_keychain()
            && handed_for(&dir).is_none()
            && matches!(keyring(&account), Keyring::SecretTool(_))
            && let Some(line) = crate::secret_service::at_start().line()
        {
            tracing::warn!("store: closed: {line}");
            let _ = STATE.set(Err(line.to_string()));
            return;
        }
    }
    if let Err(e) = probe_key(&crate::ermine_dir()) {
        tracing::error!("store: {e}");
        let _ = STATE.set(Err(e));
        return;
    }
    let spawned = std::thread::Builder::new().name("store".into()).spawn(|| {
        let started = std::time::Instant::now();
        if init().is_ok() {
            tracing::info!(elapsed = ?started.elapsed(), "store: open");
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("store: no thread ({e}); opening it here");
        let _ = init();
    }
}

/// How long the main thread waits for the store to open (a migration, the keyring's
/// answer) before it goes on without it: the Secret Service may be showing an unlock
/// dialog nobody answers.
const OPEN_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the start's first Keychain read may take (macOS; no dialog is shown, so a
/// read that takes longer is a keychain daemon that does not answer).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const PROBE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The browser's first Keychain read, before Chromium starts (macOS): with dialogs off,
/// so a build the Keychain has not been told to trust fails at once with the unlock
/// hint instead of a dialog that blocks the start (`install.sh` runs `ermine store
/// unlock`, which may show it, after every install). The setting is process-wide, which
/// is why this runs before `cef::initialize`: Chromium's own read of the cookie key
/// comes later and may still ask. A key handed across an exec needs no read.
fn probe_key(dir: &Path) -> Result<(), String> {
    if handed_for(dir).is_some() {
        tracing::info!("store: the key came from the process that started this one");
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let dir = dir.to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        crate::passwords::keychain::without_interaction(|| {
            HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
            let spawned = std::thread::Builder::new()
                .name("store-key".into())
                .spawn(move || {
                    let _ = tx.send(load_key(&dir).map(|_| ()));
                });
            let answer = match spawned {
                Ok(_) => rx.recv_timeout(PROBE_WAIT).unwrap_or_else(|_| {
                    Err(format!(
                        "{} did not answer within {} s",
                        keyring_name(),
                        PROBE_WAIT.as_secs()
                    ))
                }),
                Err(e) => Err(format!("no thread for the keyring: {e}")),
            };
            HEADLESS.store(false, std::sync::atomic::Ordering::Relaxed);
            answer
        })
    }
    #[cfg(not(target_os = "macos"))]
    Ok(())
}

/// Where this run's store stands, without waiting: `open`, `closed` (with why) or
/// `opening`. RPC `version` reports it (`install.sh` checks it after an upgrade).
pub fn state_now() -> (&'static str, Option<String>) {
    match STATE.get() {
        Some(Ok(_)) => ("open", None),
        Some(Err(e)) => ("closed", Some(e.clone())),
        None if STARTED.load(std::sync::atomic::Ordering::Acquire) => ("opening", None),
        None => ("closed", Some("the store is not open yet".into())),
    }
}

// ---------------------------------------------------------------------------------------
// The key across an exec

/// The environment variable naming the pipe a key comes on: a process that starts Ermine
/// again (the detach from a terminal, `:restart`) hands it the key it read, so the new
/// process needs no Keychain read of its own (macOS asks once per build, and only a
/// terminal or the installer should show that). The variable holds a descriptor
/// number, never the key; only the pipe's read end crosses the exec.
pub const KEY_FD_VAR: &str = "ERMINE_KEY_FD";

static HANDED: OnceLock<(PathBuf, Key)> = OnceLock::new();

/// The handed key, when `dir` is the directory it was handed for.
fn handed_for(dir: &Path) -> Option<Key> {
    HANDED
        .get()
        .filter(|(d, _)| canonical(d) == canonical(dir))
        .map(|(_, k)| k.clone())
}

/// Take a key handed across the exec ([`hand_key`]): read the pipe [`KEY_FD_VAR`] names,
/// close it and unset the variable, so neither reaches Chromium's helpers. First thing in
/// `main`, while the process is single-threaded. Anything but a pipe holding one key is
/// ignored (the store then reads the keyring as usual).
pub fn take_handed_key() {
    let Some(v) = std::env::var_os(KEY_FD_VAR) else {
        return;
    };
    // SAFETY: `main` calls this before any thread exists.
    unsafe { std::env::remove_var(KEY_FD_VAR) };
    let Some(fd) = v
        .to_str()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|fd| *fd > 2)
    else {
        return;
    };
    // SAFETY: fstat on a descriptor number into a live struct; a closed one fails.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFIFO {
        return;
    }
    use std::io::Read;
    use std::os::fd::FromRawFd;
    // SAFETY: a pipe this process inherited and nothing else owns; dropped (closed) here.
    let mut pipe = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut buf = Vec::with_capacity(512);
    let _ = (&mut pipe).take(4096).read_to_end(&mut buf);
    drop(pipe);
    let text = Wiped(String::from_utf8_lossy(&buf).into_owned());
    buf.iter_mut().for_each(|b| *b = 0);
    if let Some(handed) = parse_handed(&text) {
        let _ = HANDED.set(handed);
    }
}

/// What [`hand_key`] writes: the directory's path on one line, the key's hex on the next.
fn parse_handed(text: &Wiped) -> Option<(PathBuf, Key)> {
    let mut lines = text.expose().lines();
    let dir = lines.next().filter(|d| !d.is_empty())?;
    let k = Key::from_hex(lines.next()?)?;
    Some((PathBuf::from(dir), k))
}

/// Hand `k` (the key of the store in `dir`) to the Ermine `cmd` starts: a pipe whose
/// write end this process fills and closes now, and whose read end only the child keeps
/// (close-on-exec everywhere else, cleared in the child just before its exec). The
/// returned descriptor is the parent's copy of the read end: drop it once `cmd` spawned.
pub fn hand_key(
    cmd: &mut std::process::Command,
    dir: &Path,
    k: &Key,
) -> Result<std::os::fd::OwnedFd, String> {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let mut fds = [0i32; 2];
    // SAFETY: pipe fills two descriptors we then own.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(format!("pipe: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: just made, owned from here on.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [&read, &write] {
        // SAFETY: fcntl on a descriptor we own.
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let body = Wiped(format!(
        "{}
{}
",
        dir.display(),
        k.hex().expose()
    ));
    // Far below a pipe's buffer: the write never waits for the reader.
    std::fs::File::from(write)
        .write_all(body.expose().as_bytes())
        .map_err(|e| format!("pipe: {e}"))?;
    let raw = read.as_raw_fd();
    cmd.env(KEY_FD_VAR, raw.to_string());
    // SAFETY: only fcntl, which is async-signal-safe, between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(raw, libc::F_SETFD, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(read)
}

/// A connection to this run's store (each caller its own; WAL lets them share the file).
pub fn connect() -> Result<Connection, String> {
    open_store(&store_path(&crate::ermine_dir()), key()?)
}

fn no_item(account: &str) -> String {
    format!(
        "the store is encrypted but {} has no key for it (account {account}); restore it \
         with: ermine store recover, or ermine store import <export>",
        keyring_name()
    )
}

fn mismatch(account: &str) -> String {
    format!(
        "{} key does not open the store (account {account}); restore it with: ermine \
         store recover, or ermine store import <export>",
        keyring_name()
    )
}

/// The key that opens the store in `dir`, never a new one over an existing store.
fn unlock(dir: &Path) -> Result<Key, String> {
    let path = store_path(dir);
    let account = account_for(dir);
    if is_plaintext(&path) {
        return Err(format!(
            "{} is a plain SQLite file, not an encrypted store; move it away",
            path.display()
        ));
    }
    let len = std::fs::metadata(&path).map_or(0, |m| m.len());
    if len > 0 {
        let Some(k) = load_key(dir)? else {
            return Err(no_item(&account));
        };
        if !opens(&path, &k.literal())? {
            return Err(mismatch(&account));
        }
        return Ok(k);
    }
    match load_key(dir)? {
        Some(k) => Ok(k),
        None => create_key(dir),
    }
}

/// Everything a start does for the store in `dir`: the key, the plain history and the
/// session files moved in, the recovery seal. The key, or why the store stays closed.
pub fn prepare(dir: &Path) -> Result<Key, String> {
    let k = unlock(dir)?;
    // Create the file and tables now: a failure here is a store that cannot be used.
    drop(open_store(&store_path(dir), &k)?);
    // What the migration below deletes is kept first, encrypted (`store.db.pre-VERSION`):
    // without that copy nothing is moved, and the plain files stay for the next start.
    match backup_before_migration(dir, &k) {
        Ok(None) => {}
        Ok(Some((path, plan))) => tracing::info!(
            visits = plan.visits,
            pages = plan.pages,
            sessions = plan.sessions,
            files = plan.files.len(),
            "store: kept what the migration moves as {}",
            path.display()
        ),
        Err(e) => {
            tracing::error!("store: no backup before the migration ({e}); nothing moved");
            return Ok(k);
        }
    }
    if let Err(e) = migrate_history(dir, &k) {
        tracing::error!("store: {PLAIN_HISTORY} not moved into the store: {e}");
    }
    match import_session_files(dir, &k) {
        Ok(0) => {}
        Ok(n) => tracing::info!(sessions = n, "store: session files moved into the store"),
        Err(e) => tracing::error!("store: session files: {e}"),
    }
    match import_meta_files(dir, &k) {
        Ok(0) => {}
        Ok(n) => tracing::info!(files = n, "store: plain files moved into the store"),
        Err(e) => tracing::error!("store: {e}"),
    }
    match recovery::reseal_if_needed(dir, &k) {
        Ok(Some(r)) if CLI.load(std::sync::atomic::Ordering::Relaxed) => {
            eprintln!("recovery: key sealed to {r}")
        }
        Ok(Some(r)) => tracing::info!("recovery: key sealed to {r}"),
        Ok(None) => {}
        Err(e) => tracing::warn!("recovery: {e}"),
    }
    Ok(k)
}

/// `ermine store` runs (its lines go to stderr; the browser's to the log).
static CLI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process is `ermine store …` on the command line (not the browser).
pub fn cli() -> bool {
    CLI.load(std::sync::atomic::Ordering::Relaxed)
}

/// `ErmineMeta` key of the last plain history moved in: its [`fingerprint`].
const MIGRATED: &str = "migrated_history";

/// The steps of a migration a crash can fall between (the tests stop there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The encrypted copy is written next to the store.
    Exported,
    /// The copy opened with the key read back from the keyring, its counts match.
    Checked,
    /// The copy is the store (or the rows are merged in); the plain file is still there.
    Moved,
}

#[cfg(test)]
static CRASH: std::sync::Mutex<Vec<(PathBuf, Step)>> = std::sync::Mutex::new(Vec::new());

/// A simulated crash at `step` in `dir` (tests only): the migration stops there, leaving
/// the files as a killed process would.
fn crash_point(dir: &Path, step: Step) -> Result<(), String> {
    #[cfg(test)]
    {
        let mut crash = CRASH.lock().unwrap();
        if let Some(i) = crash.iter().position(|(d, s)| d == dir && *s == step) {
            crash.remove(i);
            return Err(format!("simulated crash after {step:?}"));
        }
    }
    let _ = (dir, step);
    Ok(())
}

/// What identifies a plain history: its row counts and its first and last visit. Recorded
/// in the store with the rows, so a crash between moving them in and deleting the plain
/// file is not merged twice.
fn fingerprint(conn: &Connection) -> rusqlite::Result<String> {
    let (lo, hi): (Option<i64>, Option<i64>) =
        conn.query_row("SELECT min(atime), max(atime) FROM History", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok(format!(
        "History={},CompletionHistory={},atime={}-{}",
        count(conn, "History"),
        count(conn, "CompletionHistory"),
        lo.unwrap_or(0),
        hi.unwrap_or(0)
    ))
}

/// The plain history's own files: `-wal`, `-shm`, `-journal` and any `*.bak` copy.
fn plain_leftovers(dir: &Path) -> Vec<PathBuf> {
    let plain = dir.join(PLAIN_HISTORY);
    let mut out: Vec<PathBuf> = sidecars(&plain).into_iter().collect();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(PLAIN_HISTORY) && name.contains(".bak") {
                out.push(e.path());
            }
        }
    }
    out
}

/// Move a plain `history.sqlite` into the store (see the module docs), then delete it.
/// Into an empty store with `sqlcipher_export`, else row by row (a qutebrowser history
/// copied in later, or one an older Ermine wrote after a downgrade).
fn migrate_history(dir: &Path, k: &Key) -> Result<(), String> {
    let plain = dir.join(PLAIN_HISTORY);
    if !plain.exists() {
        // A `-wal` or a copy left without its database is plain text too.
        for f in plain_leftovers(dir) {
            let _ = std::fs::remove_file(f);
        }
        return Ok(());
    }
    if !is_plaintext(&plain) {
        if std::fs::metadata(&plain).map_or(0, |m| m.len()) == 0 {
            remove_with_sidecars(&plain);
            return Ok(());
        }
        return Err("it is not a plain SQLite file; left as it is".into());
    }
    let src = Connection::open(&plain).map_err(|e| e.to_string())?;
    src.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    // Fold the WAL in so the file is whole before it is copied.
    let _ = src.pragma_update(None, "wal_checkpoint", "TRUNCATE");
    let has_history: i64 = src
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'History'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if has_history == 0 {
        return Err("it has no History table; left as it is".into());
    }
    let ok: String = src
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if ok != "ok" {
        return Err(format!("integrity_check: {ok}; left as it is"));
    }
    let mark = fingerprint(&src).map_err(|e| e.to_string())?;
    let visits = count(&src, "History");
    let pages = count(&src, "CompletionHistory");
    let conn = open_store(&store_path(dir), k)?;
    if meta_get(&conn, MIGRATED).as_deref() == Some(mark.as_str()) {
        // Moved in before a crash kept the plain file: only the delete is left.
        drop((conn, src));
        return finish_migration(dir, &mark, None);
    }
    let rows: i64 = table_counts(&conn)
        .map_err(|e| e.to_string())?
        .iter()
        .map(|(_, n)| n)
        .sum();
    let expected = if rows == 0 {
        drop(conn);
        fresh_export(dir, &src, k, &mark)?;
        drop(src);
        visits
    } else {
        drop(src);
        let before = count(&conn, "History");
        merge(&conn, &plain, &mark)?;
        drop(conn);
        before + visits
    };
    crash_point(dir, Step::Moved)?;
    finish_migration(dir, &mark, Some(expected))?;
    tracing::info!(
        visits,
        pages,
        "store: history moved into the encrypted store; the plain file was deleted"
    );
    Ok(())
}

/// An empty store gets the plain history whole: exported next to it, checked with the
/// key read back from the keyring, renamed over it.
fn fresh_export(dir: &Path, src: &Connection, k: &Key, mark: &str) -> Result<(), String> {
    let store = store_path(dir);
    let tmp = dir.join(format!("{FILE}.migrating"));
    remove_with_sidecars(&tmp);
    let want = export_copy(src, &tmp, &k.literal()).inspect_err(|_| remove_with_sidecars(&tmp))?;
    crash_point(dir, Step::Exported)?;
    // The key as kept, not as held: the plain file goes only once the copy opens with
    // what the keyring gives back.
    let back = load_key(dir)?.ok_or("the key is no longer in the keyring")?;
    if &back != k {
        remove_with_sidecars(&tmp);
        return Err("the keyring gave back a different key; the plain history is kept".into());
    }
    let check = open_store(&tmp, &back)?;
    for (table, n) in &want {
        if count(&check, table) != *n {
            drop(check);
            remove_with_sidecars(&tmp);
            return Err(format!("the copy's {table} rows differ"));
        }
    }
    meta_set(&check, MIGRATED, mark).map_err(|e| e.to_string())?;
    let _ = check.pragma_update(None, "wal_checkpoint", "TRUNCATE");
    drop(check);
    crash_point(dir, Step::Checked)?;
    // The empty store's own WAL must not meet the copy: it would be replayed into it.
    for s in sidecars(&store) {
        let _ = std::fs::remove_file(s);
    }
    std::fs::rename(&tmp, &store).map_err(|e| e.to_string())?;
    for (from, to) in sidecars(&tmp).iter().zip(sidecars(&store)) {
        let _ = std::fs::rename(from, to);
    }
    Ok(())
}

/// Rows of a plain history added to a store that has some already, in one transaction
/// that also records the plain file's fingerprint (so a crash before the delete is not
/// merged twice).
fn merge(conn: &Connection, plain: &Path, mark: &str) -> Result<(), String> {
    let p = plain.display().to_string().replace('\'', "''");
    conn.execute_batch(&format!("ATTACH DATABASE '{p}' AS plain KEY '';"))
        .map_err(|e| format!("attach: {e}"))?;
    let result = (|| -> rusqlite::Result<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(
            "INSERT INTO main.History (url, title, atime, redirect)
                 SELECT url, title, atime, redirect FROM plain.History;
             INSERT INTO main.CompletionHistory (url, title, last_atime)
                 SELECT url, title, last_atime FROM plain.CompletionHistory WHERE true
                 ON CONFLICT(url) DO UPDATE SET
                     title = CASE WHEN excluded.last_atime > last_atime
                                  THEN excluded.title ELSE title END,
                     last_atime = max(last_atime, excluded.last_atime);",
        )?;
        meta_set(&tx, MIGRATED, mark)?;
        tx.commit()
    })();
    let _ = conn.execute_batch("DETACH DATABASE plain;");
    result.map_err(|e| format!("merge: {e}"))
}

/// Open the store once more with the key read back from the keyring, check the rows
/// arrived (`expected` History rows; None for a crash leftover, where the recorded
/// fingerprint says they did), then delete the plain file with its `-wal`/`-shm`/`*.bak`.
fn finish_migration(dir: &Path, mark: &str, expected: Option<i64>) -> Result<(), String> {
    let back = load_key(dir)?.ok_or("the key is no longer in the keyring")?;
    let conn = open_store(&store_path(dir), &back)?;
    if meta_get(&conn, MIGRATED).as_deref() != Some(mark) {
        return Err("the store does not record the move; the plain history is kept".into());
    }
    if let Some(expected) = expected {
        let history = count(&conn, "History");
        if history != expected {
            return Err(format!(
                "the store has {history} visits after the move, {expected} expected; the \
                 plain history is kept"
            ));
        }
    }
    drop(conn);
    let plain = dir.join(PLAIN_HISTORY);
    std::fs::remove_file(&plain).map_err(|e| format!("{}: {e}", plain.display()))?;
    for f in plain_leftovers(dir) {
        let _ = std::fs::remove_file(f);
    }
    if expected.is_none() {
        tracing::info!("store: deleted a plain {PLAIN_HISTORY} already in the store");
    }
    Ok(())
}

/// Every valid `sessions/*.toml` into the store, then deleted. A file that does not parse
/// stays where it is. The number moved.
fn import_session_files(dir: &Path, k: &Key) -> Result<usize, String> {
    let sdir = dir.join("sessions");
    let Ok(entries) = std::fs::read_dir(&sdir) else {
        return Ok(0);
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("toml") {
                return None;
            }
            let name = p.file_stem()?.to_str()?.to_string();
            crate::session::valid_name(&name).then_some((name, p))
        })
        .collect();
    files.sort();
    let mut moved = 0;
    if !files.is_empty() {
        let conn = open_store(&store_path(dir), k)?;
        for (name, path) in files {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Err(e) = crate::session::from_text(&text) {
                tracing::warn!("store: session file {name}: {e}; left in sessions/");
                continue;
            }
            let saved = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            conn.execute(
                "INSERT INTO ErmineSessions (name, body, saved) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(name) DO UPDATE SET body = excluded.body, saved = excluded.saved",
                rusqlite::params![name, text, saved],
            )
            .map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&path);
            moved += 1;
        }
    }
    // Temporary files a crash left behind hold sessions too.
    if let Ok(entries) = std::fs::read_dir(&sdir) {
        for e in entries.flatten() {
            let n = e.file_name();
            let n = n.to_string_lossy();
            if n.starts_with('.') && n.ends_with(".tmp") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(&sdir); // only when empty
    Ok(moved)
}

/// Small texts kept in the store by name (`ErmineMeta`), on this thread's connection.
/// `passwords-never` (the origins never to offer saving for) was a file before 2.0.
pub fn meta_text(key: &str) -> Option<String> {
    sessions::with(|c| {
        match c.query_row("SELECT value FROM ErmineMeta WHERE key = ?1", [key], |r| {
            r.get(0)
        }) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    })
    .ok()
    .flatten()
}

pub fn set_meta_text(key: &str, value: &str) -> Result<(), String> {
    sessions::with(|c| meta_set(c, key, value))
}

/// The plain files of Ermine before 2.0 that move into `ErmineMeta` under their name.
const META_FILES: &[&str] = &["passwords-never"];

/// A plain file's lines into `ErmineMeta` under its name. A value the store has already
/// wins (a file an older Ermine wrote after a downgrade adds its lines).
fn merge_meta(conn: &Connection, name: &str, text: &str) -> rusqlite::Result<()> {
    let merged = match meta_get(conn, name) {
        Some(have) if !have.is_empty() => {
            let mut lines: Vec<&str> = have.lines().collect();
            for l in text.lines() {
                if !lines.contains(&l) {
                    lines.push(l);
                }
            }
            lines.join("\n") + "\n"
        }
        _ => text.to_string(),
    };
    meta_set(conn, name, &merged)
}

/// Each of [`META_FILES`] there into the store, then deleted. The number moved.
fn import_meta_files(dir: &Path, k: &Key) -> Result<usize, String> {
    let mut moved = 0;
    for name in META_FILES {
        let path = dir.join(name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let conn = open_store(&store_path(dir), k)?;
        merge_meta(&conn, name, &text).map_err(|e| e.to_string())?;
        drop(conn);
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        moved += 1;
    }
    Ok(moved)
}

// ---------------------------------------------------------------------------------------
// Before a migration: a dry run on a copy, and a backup

/// What a migration of a data directory takes in (the dry run's report, a backup's
/// contents): counts only.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Plan {
    /// A plain `history.sqlite` that would move in, and its visits and pages.
    pub history: bool,
    pub visits: i64,
    pub pages: i64,
    /// Session files in `sessions/` that parse.
    pub sessions: usize,
    /// Plain files of [`META_FILES`] there.
    pub files: Vec<String>,
    /// Rows the store holds already.
    pub store_rows: i64,
}

impl Plan {
    /// Nothing to move in.
    pub fn is_empty(&self) -> bool {
        !self.history && self.sessions == 0 && self.files.is_empty()
    }

    /// One line: `history.sqlite (N visits, M pages), K sessions, passwords-never`.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.history {
            parts.push(format!(
                "{PLAIN_HISTORY} ({} visits, {} pages)",
                self.visits, self.pages
            ));
        }
        if self.sessions > 0 {
            parts.push(format!(
                "{} session{}",
                self.sessions,
                if self.sessions == 1 { "" } else { "s" }
            ));
        }
        parts.extend(self.files.iter().cloned());
        parts.join(", ")
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "history_visits": self.history.then_some(self.visits),
            "history_pages": self.history.then_some(self.pages),
            "sessions": self.sessions,
            "files": self.files,
            "store_rows": self.store_rows,
        })
    }
}

/// A plain history the migration would take: there, SQLite, with a History table and a
/// clean integrity check. Anything else stays where it is (`migrate_history` says so).
fn plain_source(dir: &Path) -> Option<Connection> {
    let plain = dir.join(PLAIN_HISTORY);
    if !is_plaintext(&plain) {
        return None;
    }
    let src = Connection::open(&plain).ok()?;
    src.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
    let tables: i64 = src
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'History'",
            [],
            |r| r.get(0),
        )
        .ok()?;
    let ok: String = src
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .ok()?;
    (tables == 1 && ok == "ok").then_some(src)
}

/// The session files the migration would take: (name, text, mtime) of each that parses.
fn session_sources(dir: &Path) -> Vec<(String, String, i64)> {
    let Ok(entries) = std::fs::read_dir(dir.join("sessions")) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String, i64)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("toml") {
                return None;
            }
            let name = p.file_stem()?.to_str()?.to_string();
            if !crate::session::valid_name(&name) {
                return None;
            }
            let text = std::fs::read_to_string(&p).ok()?;
            crate::session::from_text(&text).ok()?;
            let saved = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            Some((name, text, saved))
        })
        .collect();
    out.sort();
    out
}

/// What a migration of `dir` would take in, without copying anything.
pub fn plan(dir: &Path) -> Plan {
    let mut plan = Plan::default();
    if let Some(src) = plain_source(dir) {
        plan.history = true;
        plan.visits = count(&src, "History");
        plan.pages = count(&src, "CompletionHistory");
    }
    plan.sessions = session_sources(dir).len();
    plan.files = META_FILES
        .iter()
        .filter(|n| dir.join(n).is_file())
        .map(|n| n.to_string())
        .collect();
    plan
}

/// Write to `to` (which must not exist) an encrypted copy under `k` of everything a
/// migration of `dir` deals with: the store's rows when it has some, the plain history's
/// rows, the session files and the plain files, as a store of its own. Checked:
/// `integrity_check`, and every visit and session there. Nothing is written in plain
/// text, and nothing in `dir` changes but `to`.
fn copy_before_migration(dir: &Path, k: &Key, to: &Path) -> Result<Plan, String> {
    let lit = k.literal();
    let mut plan = plan(dir);
    let store = store_path(dir);
    let here = if std::fs::metadata(&store).map_or(0, |m| m.len()) > 0 {
        Some(open_store(&store, k)?)
    } else {
        None
    };
    let (store_rows, store_visits) = match &here {
        Some(c) => (
            table_counts(c)
                .map_err(|e| e.to_string())?
                .iter()
                .map(|(_, n)| n)
                .sum(),
            count(c, "History"),
        ),
        None => (0, 0),
    };
    plan.store_rows = store_rows;
    let src = plain_source(dir).filter(|_| plan.history);
    match (&here, &src) {
        (Some(c), _) if store_rows > 0 => drop(export_copy(c, to, &lit)?),
        (_, Some(p)) => drop(export_copy(p, to, &lit)?),
        _ => {}
    }
    drop(here);
    let copy = open_store(to, k)?;
    if store_rows > 0
        && let Some(p) = &src
    {
        let mark = fingerprint(p).map_err(|e| e.to_string())?;
        merge(&copy, &dir.join(PLAIN_HISTORY), &mark)?;
    }
    drop(src);
    for (name, text, saved) in session_sources(dir) {
        copy.execute(
            "INSERT INTO ErmineSessions (name, body, saved) VALUES (?1, ?2, ?3)              ON CONFLICT(name) DO UPDATE SET body = excluded.body, saved = excluded.saved",
            rusqlite::params![name, text, saved],
        )
        .map_err(|e| e.to_string())?;
    }
    for name in &plan.files {
        let text = std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        merge_meta(&copy, name, &text).map_err(|e| e.to_string())?;
    }
    let ok: String = copy
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .map_err(|e| format!("integrity_check: {e}"))?;
    if ok != "ok" {
        return Err(format!("integrity_check on the copy: {ok}"));
    }
    let visits = count(&copy, "History");
    let want = store_visits + if plan.history { plan.visits } else { 0 };
    if visits != want || (count(&copy, "ErmineSessions") as usize) < plan.sessions {
        return Err(format!(
            "the copy has {visits} visits, {want} expected, and {} sessions",
            count(&copy, "ErmineSessions")
        ));
    }
    let _ = copy.pragma_update(None, "wal_checkpoint", "TRUNCATE");
    drop(copy);
    private(to);
    Ok(plan)
}

/// The migration of `dir` tried on a copy (encrypted, next to the store, deleted
/// after): what it would move in, or why it would fail. `ermine store unlock` reports
/// it before the installer stops a running Ermine.
pub fn dry_run(dir: &Path, k: &Key) -> Result<Plan, String> {
    let quick = plan(dir);
    if quick.is_empty() {
        return Ok(quick);
    }
    let tmp = dir.join(format!("{FILE}.dry-run"));
    remove_with_sidecars(&tmp);
    let result = copy_before_migration(dir, k, &tmp);
    remove_with_sidecars(&tmp);
    result
}

/// The backups this version keeps: `store.db.pre-<version>`.
fn backup_prefix() -> String {
    format!("{FILE}.pre-")
}

/// Before a migration takes the plain files in and deletes them: the same copy as the
/// dry run's, kept as `store.db.pre-<this version>` (0600, encrypted with the store's
/// key; the two newest such backups stay). Renamed over `store.db` it is the store as
/// the migration would have made it, from files the migration had not touched. None
/// when there is nothing to move.
fn backup_before_migration(dir: &Path, k: &Key) -> Result<Option<(PathBuf, Plan)>, String> {
    if plan(dir).is_empty() {
        return Ok(None);
    }
    let target = dir.join(format!("{}{}", backup_prefix(), crate::VERSION));
    let tmp = PathBuf::from(format!("{}.part", target.display()));
    remove_with_sidecars(&tmp);
    let plan = copy_before_migration(dir, k, &tmp).inspect_err(|_| remove_with_sidecars(&tmp))?;
    remove_with_sidecars(&target);
    std::fs::rename(&tmp, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    for (from, to) in sidecars(&tmp).iter().zip(sidecars(&target)) {
        let _ = std::fs::rename(from, to);
    }
    private(&target);
    prune_backups(dir, 2);
    Ok(Some((target, plan)))
}

/// Keep the `keep` newest `store.db.pre-*` backups, delete the older ones.
fn prune_backups(dir: &Path, keep: usize) {
    let prefix = backup_prefix();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut backups: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.starts_with(&prefix)
                && !name.ends_with(".part")
                && !name.ends_with("-wal")
                && !name.ends_with("-shm")
                && !name.ends_with("-journal");
            ours.then(|| (e.metadata().and_then(|m| m.modified()).ok(), e.path()))
                .and_then(|(t, p)| Some((t?, p)))
        })
        .collect();
    backups.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in backups.into_iter().skip(keep) {
        remove_with_sidecars(&path);
    }
}

pub mod sessions {
    //! The sessions, in the store (they were `sessions/<name>.toml` before 2.0; such a
    //! file is still taken in, on the next start or session command). The shell calls
    //! these on the main thread (autosave, the completion list), so the connection is
    //! opened once per thread and kept.
    use super::*;
    use crate::session::{Session, from_text, to_text};
    use std::cell::RefCell;

    thread_local! {
        static CONN: RefCell<Option<Connection>> = const { RefCell::new(None) };
    }

    /// Run `f` on this thread's connection to the store, after taking in any session
    /// file dropped into `sessions/`.
    pub(super) fn with<T>(f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        let k = key()?;
        let dir = crate::ermine_dir();
        if let Err(e) = import_session_files(&dir, k) {
            tracing::warn!("store: session files: {e}");
        }
        CONN.with(|cell| {
            let mut cell = cell.borrow_mut();
            if cell.is_none() {
                *cell = Some(open_store(&store_path(&dir), k)?);
            }
            let conn = cell.as_ref().expect("just opened");
            f(conn).map_err(|e| {
                // A connection that failed is opened afresh next time.
                let msg = e.to_string();
                if !matches!(e, rusqlite::Error::QueryReturnedNoRows) {
                    *cell = None;
                }
                msg
            })
        })
    }

    fn io(e: String) -> std::io::Error {
        std::io::Error::other(e)
    }

    pub fn save(name: &str, session: &Session) -> std::io::Result<()> {
        let text = to_text(session);
        with(|c| {
            c.execute(
                "INSERT INTO ErmineSessions (name, body, saved) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(name) DO UPDATE SET body = excluded.body, saved = excluded.saved",
                rusqlite::params![name, text, crate::history::now()],
            )
        })
        .map(|_| ())
        .map_err(io)
    }

    pub fn load(name: &str) -> Result<Session, String> {
        let body: Option<String> = with(|c| {
            match c.query_row(
                "SELECT body FROM ErmineSessions WHERE name = ?1",
                [name],
                |r| r.get(0),
            ) {
                Ok(b) => Ok(Some(b)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e),
            }
        })
        .map_err(|e| format!("Session {name}: {e}"))?;
        let body = body.ok_or_else(|| format!("Session {name}: no such session"))?;
        from_text(&body).map_err(|e| format!("Session {name}: {e}"))
    }

    pub fn list() -> Vec<String> {
        with(|c| {
            let mut stmt = c.prepare("SELECT name FROM ErmineSessions ORDER BY name")?;
            let names = stmt.query_map([], |r| r.get(0))?.flatten().collect();
            Ok(names)
        })
        .unwrap_or_default()
    }

    pub fn exists(name: &str) -> bool {
        with(|c| {
            c.query_row(
                "SELECT count(*) FROM ErmineSessions WHERE name = ?1",
                [name],
                |r| r.get::<_, i64>(0),
            )
        })
        .is_ok_and(|n| n > 0)
    }

    pub fn delete(name: &str) -> std::io::Result<()> {
        match with(|c| c.execute("DELETE FROM ErmineSessions WHERE name = ?1", [name])) {
            Ok(0) => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such session",
            )),
            Ok(_) => Ok(()),
            Err(e) => Err(io(e)),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Moving to another Mac: a copy under a passphrase

/// What `export` and `import` did.
#[derive(Debug, PartialEq)]
pub struct Copied {
    pub file: PathBuf,
    pub tables: usize,
    pub rows: i64,
    /// `import`: where the store that was here went (`--replace`, or one this Mac could
    /// not open).
    pub backup: Option<PathBuf>,
}

/// A failure with its exit code (1 failure, 2 usage) and one stable line (printed after
/// `ermine: `).
#[derive(Debug, PartialEq)]
pub struct Fail(pub i32, pub String);

fn fail(msg: impl Into<String>) -> Fail {
    Fail(1, msg.into())
}

/// The shortest passphrase an export takes.
pub const MIN_PASSPHRASE: usize = 12;

fn short_passphrase() -> Fail {
    Fail(
        2,
        format!("the passphrase needs at least {MIN_PASSPHRASE} characters"),
    )
}

/// What `import` and `recover` say while an Ermine runs on the directory.
fn needs_stopped(verb: &str) -> Fail {
    fail(format!(
        "store {verb} needs Ermine stopped; run: ermine-cli :quit"
    ))
}

/// Whether an Ermine runs on `dir`: its RPC socket answers, or Chromium's profile lock
/// names a live process on this host.
fn running(dir: &Path) -> bool {
    let socks = [ermine_rpc::socket_path_for(dir), ermine_rpc::socket_path()];
    let rpc = |dir_matches: bool, p: &PathBuf| {
        dir_matches && std::os::unix::net::UnixStream::connect(p).is_ok()
    };
    // `$ERMINE_RPC_SOCKET` names this directory's socket only when `dir` is this run's.
    if rpc(true, &socks[0]) || rpc(canonical(dir) == canonical(&crate::ermine_dir()), &socks[1]) {
        return true;
    }
    let host = {
        let mut buf = [0 as libc::c_char; 256];
        // SAFETY: gethostname writes at most `len` bytes into `buf`.
        let ok = unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len() - 1) } == 0;
        // SAFETY: NUL-terminated: the last byte is never written.
        ok.then(|| {
            unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        })
    };
    let lock = dir.join("cache/cef/default/SingletonLock");
    let Ok(target) = std::fs::read_link(&lock) else {
        return false;
    };
    let target = target.to_string_lossy().into_owned();
    let Some((lock_host, pid)) = target.rsplit_once('-') else {
        return false;
    };
    let Ok(pid) = pid.parse::<i32>() else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists.
    host.is_some_and(|h| h == lock_host) && unsafe { libc::kill(pid, 0) } == 0
}

/// `ermine store export FILE`: the store, re-encrypted under `pass` (SQLCipher's
/// passphrase KDF), into `file` (0600, written next to it and renamed). Works while
/// Ermine runs.
pub fn export(dir: &Path, file: &Path, pass: &str) -> Result<Copied, Fail> {
    if pass.chars().count() < MIN_PASSPHRASE {
        return Err(short_passphrase());
    }
    if file.exists() {
        return Err(fail(format!(
            "store export: {} already exists",
            file.display()
        )));
    }
    let path = store_path(dir);
    if !path.exists() {
        return Err(fail(format!(
            "store export: no store at {}",
            path.display()
        )));
    }
    let k = unlock(dir).map_err(fail)?;
    let conn = open_store(&path, &k).map_err(fail)?;
    let tmp = PathBuf::from(format!("{}.part", file.display()));
    remove_with_sidecars(&tmp);
    let counts = export_copy(&conn, &tmp, &passphrase_literal(pass)).map_err(|e| {
        remove_with_sidecars(&tmp);
        fail(format!("store export: {e}"))
    })?;
    if file.exists() {
        remove_with_sidecars(&tmp);
        return Err(fail(format!(
            "store export: {} already exists",
            file.display()
        )));
    }
    std::fs::rename(&tmp, file).map_err(|e| fail(format!("store export: {e}")))?;
    remove_with_sidecars(&tmp);
    private(file);
    Ok(Copied {
        file: file.to_path_buf(),
        tables: counts.len(),
        rows: counts.iter().map(|(_, n)| n).sum(),
        backup: None,
    })
}

/// What `import` finds in the data directory.
enum Here {
    /// No store, or one without rows.
    Empty,
    /// A store this Mac opens, with rows.
    Data,
    /// A store this Mac cannot open (no key, or a key that does not open it).
    Closed,
}

/// `ermine store import FILE [--replace]`: an export, checked, re-encrypted under this
/// Mac's key into the store. Refused while Ermine runs on `dir`, and when the store has
/// data unless `replace` (the store that was here is kept aside, still encrypted). A
/// store this Mac cannot open is kept aside the same way without `--replace`: that is
/// the closed-store message's way out.
pub fn import(dir: &Path, file: &Path, pass: &str, replace: bool) -> Result<Copied, Fail> {
    if running(dir) {
        return Err(needs_stopped("import"));
    }
    let wrong = || fail("store import: wrong passphrase or not an ermine export");
    if !file.is_file() || is_plaintext(file) {
        return Err(wrong());
    }
    let src = Connection::open(file).map_err(|_| wrong())?;
    apply_key(&src, &passphrase_literal(pass)).map_err(|_| wrong())?;
    let tables: Vec<String> = table_counts(&src)
        .map_err(|_| wrong())?
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    if !tables.iter().any(|t| t == "History") || !tables.iter().any(|t| t == "ErmineSessions") {
        return Err(wrong());
    }
    let ok: String = src
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .map_err(|e| fail(format!("store import: integrity_check: {e}")))?;
    if ok != "ok" {
        return Err(fail(format!(
            "store import: the export is damaged (integrity_check: {ok})"
        )));
    }
    let path = store_path(dir);
    let stamp = utc_stamp(std::time::SystemTime::now());
    let aside = dir.join(format!("{FILE}.before-import-{stamp}"));
    let here = if std::fs::metadata(&path).map_or(0, |m| m.len()) == 0 {
        Here::Empty
    } else if is_plaintext(&path) {
        Here::Closed
    } else {
        match load_key(dir).map_err(|e| fail(format!("store import: {e}")))? {
            None => Here::Closed,
            Some(k) if !opens(&path, &k.literal()).map_err(fail)? => Here::Closed,
            Some(k) => {
                let c = open_store(&path, &k).map_err(fail)?;
                let rows: i64 = table_counts(&c)
                    .map_err(|e| fail(e.to_string()))?
                    .iter()
                    .filter(|(t, _)| t != "ErmineMeta")
                    .map(|(_, n)| n)
                    .sum();
                let _ = c.pragma_update(None, "wal_checkpoint", "TRUNCATE");
                if rows > 0 { Here::Data } else { Here::Empty }
            }
        }
    };
    let backup = match here {
        Here::Data if !replace => {
            return Err(fail(format!(
                "store import: the store already has data; use --replace (the current store \
                 is kept as {})",
                aside.display()
            )));
        }
        Here::Data | Here::Closed => {
            std::fs::rename(&path, &aside).map_err(|e| fail(format!("store import: {e}")))?;
            for (from, to) in sidecars(&path).iter().zip(sidecars(&aside)) {
                let _ = std::fs::rename(from, to);
            }
            private(&aside);
            Some(aside)
        }
        Here::Empty => {
            remove_with_sidecars(&path);
            None
        }
    };
    // The key kept here, if any (never replaced: it may open the store kept aside), else
    // a new one.
    let k = match load_key(dir).map_err(|e| fail(format!("store import: {e}")))? {
        Some(k) => k,
        None => create_key(dir).map_err(|e| fail(format!("store import: {e}")))?,
    };
    let tmp = dir.join(format!("{FILE}.importing"));
    remove_with_sidecars(&tmp);
    let counts = export_copy(&src, &tmp, &k.literal()).map_err(|e| {
        remove_with_sidecars(&tmp);
        fail(format!("store import: {e}"))
    })?;
    drop(src);
    let back = load_key(dir)
        .map_err(|e| fail(format!("store import: {e}")))?
        .filter(|b| b == &k)
        .ok_or_else(|| {
            remove_with_sidecars(&tmp);
            fail("store import: the keyring did not give the key back")
        })?;
    let check = open_raw(&tmp, &back.literal()).map_err(|e| fail(format!("store import: {e}")))?;
    check_copy(&check, &counts).map_err(|e| fail(format!("store import: {e}")))?;
    drop(check);
    std::fs::rename(&tmp, &path).map_err(|e| fail(format!("store import: {e}")))?;
    drop(open_store(&path, &back).map_err(fail)?);
    if let Ok(Some(r)) = recovery::reseal_if_needed(dir, &back) {
        eprintln!("recovery: key sealed to {r}");
    }
    Ok(Copied {
        file: file.to_path_buf(),
        tables: counts.len(),
        rows: counts.iter().map(|(_, n)| n).sum(),
        backup,
    })
}

/// `YYYYMMDDTHHMMSSZ` for a file name.
fn utc_stamp(t: std::time::SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

// ---------------------------------------------------------------------------------------
// The recovery key

pub mod recovery {
    //! The store key sealed (age, X25519) to the user's recovery key, so the store opens on
    //! any Mac without this one's Keychain. One shape for every dhishumb product:
    //!
    //! - the recipient (`age1…`) in `$DHISHUMB_RECOVERY_PUB`, else
    //!   `~/.klugutils/recovery.pub` when it exists, else
    //!   `$HOME/.config/dhishumb/recovery.pub` (`klug_paths::recovery_pub`; unit tests read
    //!   only the variable);
    //! - the sealed key at `<data dir>/db-key.age` (0600) with `db-key.age.recipient`
    //!   (0600) naming the recipient it was sealed to (an X25519 stanza does not);
    //! - a status: `sealed` (to the current recipient), `stale` (an old one) or `none`.
    //!
    //! Sealing needs only the public half; Ermine sees the secret only on `store recover`,
    //! read from the terminal or stdin.
    use super::*;
    use std::io::{Read, Write};

    pub fn recipient_path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("DHISHUMB_RECOVERY_PUB") {
            return Some(PathBuf::from(p));
        }
        if cfg!(test) {
            return None;
        }
        klug_paths::recovery_pub()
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

    pub fn blob_path(dir: &Path) -> PathBuf {
        dir.join("db-key.age")
    }

    pub fn recipient_file(dir: &Path) -> PathBuf {
        dir.join("db-key.age.recipient")
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum State {
        Sealed,
        Stale,
        None,
    }

    impl State {
        pub fn as_str(self) -> &'static str {
            match self {
                State::Sealed => "sealed",
                State::Stale => "stale",
                State::None => "none",
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Status {
        pub recovery: State,
        pub recipient: Option<String>,
        pub sealed_to: Option<String>,
        pub blob: Option<PathBuf>,
    }

    impl Status {
        /// The one line `store seal` and `store status` print.
        pub fn line(&self) -> String {
            match (self.recovery, &self.recipient, &self.sealed_to) {
                (State::Sealed, _, Some(r)) => format!("recovery: sealed to {r}"),
                (State::Stale, Some(now), Some(old)) => {
                    format!("recovery: sealed to an old recipient ({old}); current is {now}")
                }
                (_, None, _) => "recovery: not sealed (no recovery.pub)".to_string(),
                (_, Some(r), _) => format!("recovery: not sealed yet; current is {r}"),
            }
        }

        /// The shared JSON shape.
        pub fn json(&self) -> serde_json::Value {
            serde_json::json!({
                "recovery": self.recovery.as_str(),
                "recipient": self.recipient,
                "sealed_to": self.sealed_to,
                "blob": self.blob.as_ref().map(|p| p.display().to_string()),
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

    /// Seal `k` to the current recipient, whatever the blob holds now; None without one.
    pub fn seal(dir: &Path, k: &Key) -> Result<Option<String>, String> {
        let Some(recipient) = recipient() else {
            return Ok(None);
        };
        let r: age::x25519::Recipient = recipient
            .parse()
            .map_err(|e: &str| format!("recovery.pub: {e}"))?;
        let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))
            .map_err(|e| format!("age: {e}"))?;
        let mut sealed = Vec::new();
        let mut w = enc
            .wrap_output(&mut sealed)
            .map_err(|e| format!("age: {e}"))?;
        w.write_all(k.bytes()).map_err(|e| format!("age: {e}"))?;
        w.finish().map_err(|e| format!("age: {e}"))?;
        write_private(&blob_path(dir), &sealed)?;
        write_private(&recipient_file(dir), recipient.as_bytes())?;
        Ok(Some(recipient))
    }

    /// Seal when the blob is missing or sealed to another recipient: the recipient when
    /// it did.
    pub fn reseal_if_needed(dir: &Path, k: &Key) -> Result<Option<String>, String> {
        match status(dir).recovery {
            State::Sealed => Ok(None),
            _ if recipient().is_none() => Ok(None),
            _ => seal(dir, k),
        }
    }

    /// Open the sealed key with the secret half.
    pub fn unseal(dir: &Path, secret: &str) -> Result<Key, Fail> {
        let blob = blob_path(dir);
        let bytes = std::fs::read(&blob).map_err(|_| {
            fail(format!(
                "store recover: no sealed key at {}",
                blob.display()
            ))
        })?;
        let id: age::x25519::Identity = secret.trim().parse().map_err(|_| {
            Fail(
                2,
                "store recover: not an age secret key (AGE-SECRET-KEY-1...)".into(),
            )
        })?;
        let wrong = || fail("store recover: that secret does not open db-key.age");
        let dec = age::Decryptor::new(&bytes[..]).map_err(|_| wrong())?;
        if dec.is_scrypt() {
            return Err(wrong());
        }
        let mut r = dec
            .decrypt(std::iter::once(&id as &dyn age::Identity))
            .map_err(|_| wrong())?;
        let mut out = Vec::new();
        r.read_to_end(&mut out).map_err(|_| wrong())?;
        let k = Key::from_slice(&out).ok_or_else(|| fail("db-key.age does not hold a 32-byte key"));
        out.iter_mut().for_each(|b| *b = 0);
        k
    }

    /// What `recover` did: the account, and whether the Keychain changed.
    #[derive(Debug, PartialEq)]
    pub struct Recovered {
        pub account: String,
        pub changed: bool,
    }

    /// `store recover`: the sealed key must open the store; then it goes into this
    /// Mac's Keychain, unless the key there opens the store already (that one is never
    /// overwritten).
    pub fn recover(dir: &Path, secret: &str) -> Result<Recovered, Fail> {
        if running(dir) {
            return Err(needs_stopped("recover"));
        }
        let k = unseal(dir, secret)?;
        let path = store_path(dir);
        if std::fs::metadata(&path).map_or(0, |m| m.len()) == 0 {
            return Err(fail(format!(
                "store recover: no store at {}",
                path.display()
            )));
        }
        if !opens(&path, &k.literal()).map_err(|e| fail(format!("store recover: {e}")))? {
            return Err(fail(
                "store recover: the sealed key does not open this store",
            ));
        }
        let account = account_for(dir);
        if let Ok(Some(have)) = load_key(dir)
            && opens(&path, &have.literal()).unwrap_or(false)
        {
            return Ok(Recovered {
                account,
                changed: false,
            });
        }
        put_key(dir, &k).map_err(|e| fail(format!("store recover: {e}")))?;
        Ok(Recovered {
            account,
            changed: true,
        })
    }

    fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        private(path);
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------
// `ermine store ...`

pub mod cli {
    //! `ermine store status|export|import|seal|recover`. Secrets (a passphrase, the
    //! recovery secret) come from the terminal with echo off, or as one line on stdin
    //! when stdin is not a terminal; never from argv or the environment. Exit codes: 0
    //! done, 1 failed (one line on stderr, `ermine: ...`), 2 usage.
    use super::*;

    const USAGE: &str = "usage: ermine store status [--json]
       ermine store export FILE [--json]
       ermine store import FILE [--replace] [--json]
       ermine store seal [--check] [--json]
       ermine store recover [--json]
       ermine store unlock [--json]";

    /// Run `ermine store ARGS`; the exit code.
    pub fn run(args: &[String]) -> i32 {
        CLI.store(true, std::sync::atomic::Ordering::Relaxed);
        let dir = crate::ermine_dir();
        // SAFETY: isatty only inspects the descriptors.
        let headless = unsafe { libc::isatty(0) == 0 && libc::isatty(2) == 0 };
        let unlock_verb = args.first().is_some_and(|a| a == "unlock");
        if headless && !unlock_verb {
            HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
            #[cfg(target_os = "macos")]
            crate::passwords::keychain::set_interaction(false);
        }
        let flags: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
        let json = flags.contains(&"--json");
        let positional: Vec<&str> = flags
            .iter()
            .copied()
            .filter(|a| !a.starts_with("--"))
            .collect();
        let known = |allowed: &[&str]| {
            flags
                .iter()
                .filter(|a| a.starts_with("--"))
                .all(|a| allowed.contains(a))
        };
        let result = match (args.first().map(String::as_str), positional.as_slice()) {
            (Some("status"), []) if known(&["--json"]) => status(&dir, json),
            (Some("export"), [file]) if known(&["--json"]) => {
                read_secret("Passphrase for the export: ", true).and_then(|pass| {
                    export(&dir, Path::new(file), pass.expose())
                        .map(|c| report("exported", &c, json))
                })
            }
            (Some("import"), [file]) if known(&["--json", "--replace"]) => {
                let replace = flags.contains(&"--replace");
                if running(&dir) {
                    Err(needs_stopped("import"))
                } else {
                    let _ = crate::make_private_dir(&dir);
                    read_secret("Passphrase of the export: ", false).and_then(|pass| {
                        if pass.expose().chars().count() < MIN_PASSPHRASE {
                            return Err(short_passphrase());
                        }
                        import(&dir, Path::new(file), pass.expose(), replace)
                            .map(|c| report("imported", &c, json))
                    })
                }
            }
            (Some("seal"), []) if known(&["--json", "--check"]) => {
                seal(&dir, flags.contains(&"--check"), json)
            }
            (Some("recover"), []) if known(&["--json"]) => recover(&dir, json),
            (Some("unlock"), []) if known(&["--json"]) => unlock_cmd(&dir, json),
            _ => Err(Fail(2, USAGE.into())),
        };
        match result {
            Ok(()) => 0,
            Err(Fail(code, msg)) => {
                if code == 2 && msg.starts_with("usage:") {
                    eprintln!("{msg}");
                } else {
                    eprintln!("ermine: {msg}");
                }
                code
            }
        }
    }

    /// `store unlock`: read the key in the foreground, where the Keychain may ask (once
    /// per new build: "Always Allow"), make it when there is none and no store, try the
    /// migration on a copy (`dry_run`) and say what it moves, then do what a start does
    /// (move a plain history and session files in, after a backup; reseal), or with
    /// Ermine running leave that to its next start. On macOS it then reads Chromium's
    /// cookie key once, when Chromium made one, with the same program the browser runs,
    /// so one "Always Allow" each covers the browser's start. `install.sh` runs it before
    /// it stops a running Ermine: a build that cannot read the key replaces nothing.
    fn unlock_cmd(dir: &Path, json: bool) -> Result<(), Fail> {
        let account = account_for(dir);
        let had_key = load_key(dir).map_err(fail)?.is_some();
        let live = running(dir);
        if !live {
            let _ = crate::make_private_dir(dir);
        }
        let k = unlock(dir).map_err(fail)?;
        let plan = dry_run(dir, &k)
            .map_err(|e| fail(format!("store unlock: the migration failed on a copy: {e}")))?;
        let moved = !live && !plan.is_empty();
        if !live {
            prepare(dir).map_err(fail)?;
        }
        let (cookies, cookie_error) = cookie_key(dir);
        let changed = !had_key || moved;
        if json {
            println!(
                "{}",
                serde_json::json!({
                    "account": account,
                    "changed": changed,
                    "running": live,
                    "migration": if plan.is_empty() { serde_json::Value::Null } else { plan.json() },
                    "moved": moved,
                    "cookies": cookies,
                    "cookies_account": cookie_account(dir),
                    "cookies_error": cookie_error,
                })
            );
        } else {
            println!("unlocked: this build reads the store key (account {account})");
            if plan.is_empty() {
                println!("dry run: nothing to move into {FILE}");
            } else {
                println!(
                    "dry run: {} -> {FILE}, checked on an encrypted copy",
                    plan.describe()
                );
                if moved {
                    println!(
                        "moved: {} into {FILE} (kept before as {FILE}.pre-{})",
                        plan.describe(),
                        crate::VERSION
                    );
                } else {
                    println!("moved at Ermine's next start (Ermine runs now)");
                }
            }
            match cookies {
                "read" => println!(
                    "cookies: this build reads Chromium's cookie key too (account {})",
                    cookie_account(dir)
                ),
                "none" => println!(
                    "cookies: no cookie key yet; Chromium makes it at its first start (account {})",
                    cookie_account(dir)
                ),
                _ => {}
            }
        }
        if let Some(e) = cookie_error {
            eprintln!(
                "ermine: Chromium's cookie key could not be read ({e}); the browser asks for \
                 it at its next start (account {})",
                cookie_account(dir)
            );
        }
        Ok(())
    }

    /// Read Chromium's cookie key once (macOS): `read`, `none` (Chromium has made none
    /// yet; never made here), `skipped` (not macOS, or a test keychain set for the real
    /// account) or `error` with why. The secret is dropped at once.
    fn cookie_key(dir: &Path) -> (&'static str, Option<String>) {
        #[cfg(target_os = "macos")]
        {
            use crate::passwords::keychain;
            let account = cookie_account(dir);
            let env = Overrides::from_env();
            if account == COOKIE_ACCOUNT && env.any() {
                return ("skipped", None);
            }
            let kc = env.keychain.as_deref();
            match keychain::generic_exists(kc, SERVICE, &account) {
                Ok(false) => ("none", None),
                Ok(true) => match keychain::generic_get(kc, SERVICE, &account) {
                    Ok(Some(mut secret)) => {
                        secret.iter_mut().for_each(|b| *b = 0);
                        ("read", None)
                    }
                    Ok(None) => ("none", None),
                    Err(e) => ("error", Some(e)),
                },
                Err(e) => ("error", Some(e)),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = dir;
            ("skipped", None)
        }
    }

    fn report(verb: &str, c: &Copied, json: bool) {
        if json {
            let mut v = serde_json::json!({
                "file": c.file.display().to_string(),
                "tables": c.tables,
                "rows": c.rows,
            });
            if verb == "imported" {
                v["backup"] = serde_json::json!(c.backup.as_ref().map(|p| p.display().to_string()));
            }
            println!("{v}");
        } else {
            println!(
                "{verb}: {} ({} tables, {} rows)",
                c.file.display(),
                c.tables,
                c.rows
            );
            if let Some(b) = &c.backup {
                eprintln!("the store that was here is kept as {}", b.display());
            }
        }
    }

    /// `store status`: where the store is, whether the key opens it, what it holds (counts
    /// only), what plain text is left, and the recovery seal.
    fn status(dir: &Path, json: bool) -> Result<(), Fail> {
        let path = store_path(dir);
        // An empty file is no store yet (and status never makes a key).
        let exists = std::fs::metadata(&path).is_ok_and(|m| m.len() > 0);
        let account = account_for(dir);
        let (key_state, error, counts, cipher) = if !exists {
            ("none", None, None, None)
        } else {
            match unlock(dir) {
                Ok(k) => match open_store(&path, &k) {
                    Ok(c) => (
                        "ok",
                        None,
                        Some((
                            count(&c, "History"),
                            count(&c, "CompletionHistory"),
                            count(&c, "ErmineSessions"),
                        )),
                        Some(cipher_version(&c)),
                    ),
                    Err(e) => ("error", Some(e), None, None),
                },
                Err(e) => {
                    let state = if e.contains("has no key") {
                        "missing"
                    } else if e.contains("does not open") {
                        "mismatch"
                    } else if e.contains("without a prompt") {
                        "locked"
                    } else {
                        "error"
                    };
                    (state, Some(e), None, None)
                }
            }
        };
        let mut plaintext = Vec::new();
        for name in std::iter::once(PLAIN_HISTORY).chain(META_FILES.iter().copied()) {
            if dir.join(name).exists() {
                plaintext.push(name.to_string());
            }
        }
        let session_files = std::fs::read_dir(dir.join("sessions"))
            .map(|d| {
                d.flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
                    .count()
            })
            .unwrap_or(0);
        if session_files > 0 {
            plaintext.push(format!("sessions/*.toml ({session_files})"));
        }
        let rec = recovery::status(dir);
        if json {
            let mut v = serde_json::json!({
                "store": path.display().to_string(),
                "exists": exists,
                "encrypted": exists && !is_plaintext(&path),
                "cipher": cipher,
                "service": SERVICE,
                "account": account,
                "key": key_state,
                "error": error,
                "history_visits": counts.map(|c| c.0),
                "history_pages": counts.map(|c| c.1),
                "sessions": counts.map(|c| c.2),
                "plaintext": plaintext,
            });
            if let (Some(m), serde_json::Value::Object(r)) = (v.as_object_mut(), rec.json()) {
                m.extend(r);
            }
            println!("{v}");
        } else {
            match &cipher {
                Some(c) => println!("store: {} (SQLCipher {c})", path.display()),
                None if exists => println!("store: {}", path.display()),
                None => println!(
                    "store: none yet at {} (made on the next start)",
                    path.display()
                ),
            }
            println!(
                "key: {}, service {SERVICE}, account {account}: {}",
                keyring_name(),
                match key_state {
                    "ok" => "opens the store",
                    "none" => "not needed yet",
                    "missing" => "missing",
                    "mismatch" => "does not open the store",
                    "locked" => "not readable without a prompt (ermine store unlock)",
                    _ => "unreadable",
                }
            );
            if let Some((visits, pages, sessions)) = counts {
                println!("holds: {visits} visits, {pages} pages, {sessions} sessions");
            }
            if plaintext.is_empty() {
                println!("plain text left: none");
            } else {
                println!(
                    "plain text left: {} (moved into the store on the next start)",
                    plaintext.join(", ")
                );
            }
            println!("{}", rec.line());
        }
        match error {
            Some(e) => Err(fail(e)),
            None => Ok(()),
        }
    }

    fn seal(dir: &Path, check: bool, json: bool) -> Result<(), Fail> {
        let print = |st: &recovery::Status| {
            if json {
                println!("{}", st.json());
            } else {
                println!("{}", st.line());
            }
        };
        if check {
            print(&recovery::status(dir));
            return Ok(());
        }
        if recovery::recipient().is_none() {
            return Err(fail(
                "store seal: no recovery key (put its public half in ~/.klugutils/recovery.pub)",
            ));
        }
        let path = store_path(dir);
        let k = if path.exists() {
            unlock(dir).map_err(fail)?
        } else {
            load_key(dir)
                .map_err(fail)?
                .ok_or_else(|| fail("store seal: no store yet; start Ermine once"))?
        };
        recovery::seal(dir, &k).map_err(|e| fail(format!("store seal: {e}")))?;
        print(&recovery::status(dir));
        Ok(())
    }

    fn recover(dir: &Path, json: bool) -> Result<(), Fail> {
        if running(dir) {
            return Err(needs_stopped("recover"));
        }
        let blob = recovery::blob_path(dir);
        if !blob.exists() {
            return Err(fail(format!(
                "store recover: no sealed key at {}",
                blob.display()
            )));
        }
        let secret = read_secret("Recovery secret key (AGE-SECRET-KEY-1...): ", false)?;
        let r = recovery::recover(dir, secret.expose())?;
        if json {
            println!(
                "{}",
                serde_json::json!({"account": r.account, "changed": r.changed})
            );
        } else if r.changed {
            println!(
                "recovered: the store key is in {} (account {})",
                keyring_name(),
                r.account
            );
        } else {
            println!(
                "recovered: nothing to do, {} key already opens the store",
                keyring_name()
            );
        }
        Ok(())
    }

    /// A secret from the terminal (echo off; asked twice when `confirm`), or one line of
    /// stdin when stdin is not a terminal (its trailing newline dropped, no confirmation).
    fn read_secret(prompt: &str, confirm: bool) -> Result<Wiped, Fail> {
        // SAFETY: isatty only inspects the descriptor.
        if unsafe { libc::isatty(0) } == 0 {
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map_err(|e| fail(format!("stdin: {e}")))?;
            let line = Wiped(line);
            let s = line.expose().trim_end_matches(['\n', '\r']).to_string();
            return Ok(Wiped(s));
        }
        let first = tty_read(prompt)?;
        if confirm {
            let again = tty_read("Again: ")?;
            if again.expose() != first.expose() {
                return Err(Fail(2, "the passphrases do not match".into()));
            }
        }
        Ok(first)
    }

    /// One line from /dev/tty with echo off.
    fn tty_read(prompt: &str) -> Result<Wiped, Fail> {
        use std::io::{BufRead, Write};
        use std::os::fd::AsRawFd;
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|e| fail(format!("/dev/tty: {e}")))?;
        let fd = tty.as_raw_fd();
        let mut w = &tty;
        let _ = w.write_all(prompt.as_bytes());
        let _ = w.flush();
        // SAFETY: tcgetattr/tcsetattr on our open terminal with a live termios.
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        let saved = unsafe { libc::tcgetattr(fd, &mut term) } == 0;
        let old = term;
        if saved {
            term.c_lflag &= !libc::ECHO;
            term.c_lflag |= libc::ECHONL;
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &term) };
        }
        let mut line = String::new();
        let read = std::io::BufReader::new(&tty).read_line(&mut line);
        if saved {
            // SAFETY: as above, restoring what was there.
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &old) };
        }
        read.map_err(|e| fail(format!("/dev/tty: {e}")))?;
        let line = Wiped(line);
        Ok(Wiped(
            line.expose().trim_end_matches(['\n', '\r']).to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A scratch data directory, removed (with its fake keyring item) when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("ermine-store-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = forget_key(&self.0);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A plain qutebrowser-schema history with fake visits, some of them left in the WAL.
    fn plain_history(path: &Path, visits: &[(&str, i64)]) {
        let c = Connection::open(path).unwrap();
        c.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE History (url TEXT NOT NULL, title TEXT NOT NULL, atime INTEGER NOT NULL, redirect BOOLEAN NOT NULL);
             CREATE TABLE CompletionHistory (url TEXT PRIMARY KEY, title TEXT NOT NULL, last_atime INTEGER NOT NULL);
             CREATE TABLE CompletionMetaInfo (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        for (url, atime) in visits {
            c.execute(
                "INSERT INTO History VALUES (?1, 'fake', ?2, 0)",
                rusqlite::params![url, atime],
            )
            .unwrap();
            c.execute(
                "INSERT INTO CompletionHistory VALUES (?1, 'fake', ?2) \
                 ON CONFLICT(url) DO UPDATE SET last_atime = excluded.last_atime",
                rusqlite::params![url, atime],
            )
            .unwrap();
        }
        // Leave the connection's WAL in place, as a crashed Ermine would.
        std::mem::forget(c);
    }

    fn visits(dir: &Path) -> (i64, i64) {
        let k = load_key(dir).unwrap().unwrap();
        let c = open_store(&store_path(dir), &k).unwrap();
        (count(&c, "History"), count(&c, "CompletionHistory"))
    }

    #[test]
    fn keys_never_print_and_round_trip_hex() {
        let k = Key::generate().unwrap();
        assert_eq!(format!("{k:?}"), "Key(…)");
        assert_eq!(Key::from_hex(k.hex().expose()).unwrap(), k);
        assert!(k.literal().expose().starts_with("\"x'"));
        assert_eq!(format!("{:?}", Wiped("p".into())), "Wiped(…)");
        assert_eq!(passphrase_literal("it's").expose(), "'it''s'");
    }

    #[test]
    fn scratch_dirs_get_their_own_account() {
        let a = Scratch::new("acct-a");
        let b = Scratch::new("acct-b");
        let acct = account_for(&a.0);
        assert!(acct.starts_with("db-key-"), "{acct}");
        assert_eq!(acct.len(), "db-key-".len() + 12);
        assert_eq!(acct, account_for(&a.0), "stable");
        assert_ne!(acct, account_for(&b.0));
        // The same directory by another path is the same account.
        let dotted = a.0.join(".");
        assert_eq!(account_for(&dotted), acct);
        // Under cfg(test) not even the real directory names the real account.
        if let Some(home) = klug_paths::passwd_home() {
            for real in [home.join(".ermine"), home.join(".klugutils/data/ermine")] {
                assert_ne!(account_for(&real), REAL_ACCOUNT);
                assert_ne!(cookie_account(&real), COOKIE_ACCOUNT);
            }
        }
        assert!(forget_key(&a.0).is_ok());
    }

    #[test]
    fn plain_history_moves_into_the_encrypted_store() {
        let s = Scratch::new("migrate");
        let plain = s.0.join(PLAIN_HISTORY);
        plain_history(
            &plain,
            &[
                ("https://one.invalid/a?fake=1", 10),
                ("https://one.invalid/a?fake=1", 11),
                ("https://two.invalid/", 12),
            ],
        );
        assert!(PathBuf::from(format!("{}-wal", plain.display())).exists());
        let k = prepare(&s.0).unwrap();
        let store = store_path(&s.0);
        assert!(!is_plaintext(&store), "the store is encrypted");
        assert!(!plain.exists());
        for side in sidecars(&plain) {
            assert!(!side.exists(), "{} left", side.display());
        }
        assert_eq!(visits(&s.0), (3, 2));
        let mode = std::fs::metadata(&store).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Without the key it is noise.
        let bare = Connection::open(&store).unwrap();
        assert!(
            bare.query_row("SELECT count(*) FROM History", [], |_| Ok(()))
                .is_err()
        );
        // With another key too.
        assert!(open_raw(&store, &Key::generate().unwrap().literal()).is_err());
        // Idempotent: nothing to do on the next start, same key.
        assert_eq!(prepare(&s.0).unwrap(), k);
        assert_eq!(visits(&s.0), (3, 2));
    }

    #[test]
    fn a_crash_after_the_rename_is_not_merged_twice() {
        let s = Scratch::new("leftover");
        let plain = s.0.join(PLAIN_HISTORY);
        let copy = s.0.join("copy.sqlite");
        plain_history(
            &plain,
            &[("https://a.invalid/", 1), ("https://b.invalid/", 2)],
        );
        {
            let c = Connection::open(&plain).unwrap();
            let _ = c.pragma_update(None, "wal_checkpoint", "TRUNCATE");
        }
        std::fs::copy(&plain, &copy).unwrap();
        prepare(&s.0).unwrap();
        // The plain file comes back as a crash between rename and delete would leave it.
        std::fs::rename(&copy, &plain).unwrap();
        prepare(&s.0).unwrap();
        assert!(!plain.exists());
        assert_eq!(visits(&s.0), (2, 2), "not merged twice");
    }

    #[test]
    fn a_later_plain_history_is_merged() {
        let s = Scratch::new("merge");
        let plain = s.0.join(PLAIN_HISTORY);
        plain_history(&plain, &[("https://a.invalid/", 1)]);
        prepare(&s.0).unwrap();
        plain_history(
            &plain,
            &[("https://a.invalid/", 5), ("https://c.invalid/", 6)],
        );
        prepare(&s.0).unwrap();
        assert!(!plain.exists());
        assert_eq!(visits(&s.0), (3, 2));
    }

    #[test]
    fn no_keyring_no_store_and_no_plaintext_fallback() {
        let s = Scratch::new("down");
        let plain = s.0.join(PLAIN_HISTORY);
        plain_history(&plain, &[("https://a.invalid/", 1)]);
        let acct = account_for(&s.0);
        fake::DOWN.lock().unwrap().insert(acct.clone());
        let err = prepare(&s.0).unwrap_err();
        fake::DOWN.lock().unwrap().remove(&acct);
        assert!(err.contains("could not be"), "{err}");
        assert!(!store_path(&s.0).exists(), "no store without a key");
        assert!(is_plaintext(&plain), "the plain history is left as it was");
    }

    #[test]
    fn a_missing_or_wrong_key_is_never_replaced() {
        let s = Scratch::new("nokey");
        prepare(&s.0).unwrap();
        put_rows(&s.0);
        // Everything folded into the file, so its bytes tell whether anything wrote.
        {
            let c = open_store(&store_path(&s.0), &load_key(&s.0).unwrap().unwrap()).unwrap();
            c.pragma_update(None, "wal_checkpoint", "TRUNCATE").unwrap();
        }
        let bytes = std::fs::read(store_path(&s.0)).unwrap();
        let acct = account_for(&s.0);
        let real = fake::KEYS.lock().unwrap().remove(&acct).unwrap();
        let err = prepare(&s.0).unwrap_err();
        assert_eq!(err, no_item(&acct));
        assert_eq!(
            err,
            format!(
                "the store is encrypted but {} has no key for it (account {acct}); restore it \
                 with: ermine store recover, or ermine store import <export>",
                keyring_name()
            )
        );
        if cfg!(target_os = "macos") {
            assert!(err.starts_with("the store is encrypted but this Mac's Keychain has"));
        }
        assert!(
            !fake::KEYS.lock().unwrap().contains_key(&acct),
            "no fresh key made over the store"
        );
        fake::KEYS.lock().unwrap().insert(acct.clone(), [7u8; 32]);
        let err = prepare(&s.0).unwrap_err();
        assert_eq!(
            err,
            format!(
                "{} key does not open the store (account {acct}); restore it with: ermine \
                 store recover, or ermine store import <export>",
                keyring_name()
            )
        );
        assert_eq!(
            fake::KEYS.lock().unwrap()[&acct],
            [7u8; 32],
            "not overwritten"
        );
        // Export and seal refuse the same way; nothing touched the file.
        let file = s.0.join("out.ermine");
        assert_eq!(
            export(&s.0, &file, "correct horse battery").unwrap_err(),
            Fail(1, mismatch(&acct))
        );
        assert!(!file.exists());
        assert_eq!(
            std::fs::read(store_path(&s.0)).unwrap(),
            bytes,
            "store untouched"
        );
        fake::KEYS.lock().unwrap().insert(acct, real);
        assert!(prepare(&s.0).is_ok());
        assert_eq!(rows(&s.0).len(), 2);
    }

    #[test]
    fn the_account_rule() {
        // The password database's home is injected: nothing here reads the real one.
        let home = Scratch::new("pw-home");
        let env = klug_paths::MapEnv::new().with_passwd_home(&home.0);
        let old = home.0.join(".ermine");
        let new = home.0.join(".klugutils/data/ermine");
        // The real directory, old or new, by any path to it and before it exists, is
        // `db-key` (and `cookies`).
        for real in [&old, &new] {
            for made in [false, true] {
                if made {
                    std::fs::create_dir_all(real).unwrap();
                }
                assert_eq!(named_account_in(&env, REAL_ACCOUNT, real, false), "db-key");
                assert_eq!(
                    named_account_in(&env, COOKIE_ACCOUNT, real, false),
                    "cookies"
                );
            }
            let dotted = real.join(".");
            assert_eq!(
                named_account_in(&env, REAL_ACCOUNT, &dotted, false),
                "db-key"
            );
        }
        // Named through ERMINE_DIR, or with KLUG_HOME set, not even those are real.
        let scratch_root = klug_paths::MapEnv::new()
            .with_passwd_home(&home.0)
            .with_var("KLUG_HOME", home.0.join(".klugutils"));
        for real in [&old, &new] {
            let hashed = named_account_in(&env, REAL_ACCOUNT, real, true);
            assert!(hashed.starts_with("db-key-"), "{hashed}");
            assert_eq!(
                named_account_in(&scratch_root, REAL_ACCOUNT, real, false),
                hashed
            );
        }
        // Everything else has its own account: the hash Ermine has filed scratch keys
        // under since 2.0 (sha256 of the canonical path, six bytes in hex).
        let other = Scratch::new("other-home");
        let acct = named_account_in(&env, REAL_ACCOUNT, &other.0, false);
        use sha2::Digest;
        let canon = std::fs::canonicalize(&other.0).unwrap();
        let digest = sha2::Sha256::digest(canon.as_os_str().as_encoded_bytes());
        let hex: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(acct, format!("db-key-{hex}"));
        assert_eq!(acct, account_for(&other.0));
        assert_eq!(
            named_account_in(&env, COOKIE_ACCOUNT, &other.0, false),
            format!("cookies-{hex}")
        );
        // A fixed path's hash, written down: it must never change.
        assert_eq!(
            named_account_in(
                &env,
                REAL_ACCOUNT,
                Path::new("/nonexistent-ermine/a"),
                false
            ),
            format!("db-key-{}", FIXED_HASH)
        );
        // A directory that does not exist yet has the account it will have once made
        // (`/tmp` and `/private/tmp` agree).
        let later = other.0.join("not-yet");
        let before = account_for(&later);
        std::fs::create_dir(&later).unwrap();
        assert_eq!(account_for(&later), before);
    }

    /// sha256("/nonexistent-ermine/a"), its first six bytes.
    const FIXED_HASH: &str = "f8ca833876d2";

    #[test]
    fn the_real_account_refuses_every_test_override() {
        let none = Overrides::default();
        let key = Overrides {
            key: Some("11".repeat(32)),
            keychain: None,
        };
        let keychain = Overrides {
            key: None,
            keychain: Some(PathBuf::from("/tmp/ermine-test.keychain-db")),
        };
        let tool = || Some("/usr/bin/secret-tool".to_string());
        for env in [&key, &keychain] {
            for debug in [true, false] {
                match choose_keyring(REAL_ACCOUNT, env, debug, tool) {
                    Keyring::Missing(why) => {
                        assert!(why.contains("never") || why.contains("neither"), "{why}")
                    }
                    _ => panic!("the real account took a test override"),
                }
            }
        }
        // Without overrides the real account gets the user's keyring.
        #[cfg(target_os = "macos")]
        assert!(matches!(
            choose_keyring(REAL_ACCOUNT, &none, true, tool),
            Keyring::Keychain(None)
        ));
        #[cfg(not(target_os = "macos"))]
        assert!(matches!(
            choose_keyring(REAL_ACCOUNT, &none, true, tool),
            Keyring::SecretTool(_)
        ));
        // A scratch account takes the fixed key in debug builds only.
        let scratch = "db-key-0123456789ab";
        assert!(matches!(
            choose_keyring(scratch, &key, true, tool),
            Keyring::Fixed(_)
        ));
        assert!(!matches!(
            choose_keyring(scratch, &key, false, tool),
            Keyring::Fixed(_)
        ));
        let bad = Overrides {
            key: Some("not hex".into()),
            keychain: None,
        };
        assert!(matches!(
            choose_keyring(scratch, &bad, true, tool),
            Keyring::Missing(_)
        ));
        #[cfg(target_os = "macos")]
        assert!(matches!(
            choose_keyring(scratch, &keychain, true, tool),
            Keyring::Keychain(Some(_))
        ));
        // No secret-tool on Linux: no key, no store.
        #[cfg(not(target_os = "macos"))]
        assert!(matches!(
            choose_keyring(REAL_ACCOUNT, &none, true, || None),
            Keyring::Missing(_)
        ));
    }

    /// A crash after each step of a migration into an empty store leaves either the plain
    /// file whole or the store whole; the next start finishes, nothing doubled.
    #[test]
    fn a_crash_at_each_step_of_the_migration_retries() {
        for step in [Step::Exported, Step::Checked, Step::Moved] {
            let s = Scratch::new("crash");
            let plain = s.0.join(PLAIN_HISTORY);
            plain_history(
                &plain,
                &[
                    ("https://a.invalid/?fake=1", 1),
                    ("https://b.invalid/", 2),
                    ("https://b.invalid/", 3),
                ],
            );
            std::fs::write(s.0.join("history.sqlite.bak"), "fake old copy").unwrap();
            CRASH.lock().unwrap().push((s.0.clone(), step));
            prepare(&s.0).unwrap();
            assert!(
                CRASH.lock().unwrap().iter().all(|(d, _)| d != &s.0),
                "{step:?} reached"
            );
            assert!(is_plaintext(&plain), "{step:?}: the plain history is kept");
            match step {
                Step::Moved => assert_eq!(visits(&s.0), (3, 2), "{step:?}: already moved"),
                _ => assert_eq!(visits(&s.0), (0, 0), "{step:?}: the store is still empty"),
            }
            // The next start.
            prepare(&s.0).unwrap();
            assert!(!plain.exists(), "{step:?}");
            for f in plain_leftovers(&s.0) {
                assert!(!f.exists(), "{step:?}: {} left", f.display());
            }
            assert!(!s.0.join(format!("{FILE}.migrating")).exists(), "{step:?}");
            assert_eq!(visits(&s.0), (3, 2), "{step:?}: nothing lost or doubled");
            assert!(!is_plaintext(&store_path(&s.0)));
        }
        // The same for a merge into a store that has rows.
        let s = Scratch::new("crash-merge");
        prepare(&s.0).unwrap();
        put_rows(&s.0);
        let plain = s.0.join(PLAIN_HISTORY);
        plain_history(&plain, &[("https://c.invalid/", 9)]);
        CRASH.lock().unwrap().push((s.0.clone(), Step::Moved));
        prepare(&s.0).unwrap();
        assert!(plain.exists());
        assert_eq!(visits(&s.0), (3, 2));
        prepare(&s.0).unwrap();
        assert!(!plain.exists());
        assert_eq!(visits(&s.0), (3, 2), "merged once");
    }

    /// Every table's rows, for comparing two stores.
    fn dump(dir: &Path) -> Vec<String> {
        let k = load_key(dir).unwrap().unwrap();
        let c = open_store(&store_path(dir), &k).unwrap();
        let mut out = Vec::new();
        for (table, _) in table_counts(&c).unwrap() {
            if table == "ErmineMeta" {
                continue;
            }
            let mut stmt = c
                .prepare(&format!("SELECT * FROM \"{table}\" ORDER BY 1, 2"))
                .unwrap();
            let n = stmt.column_count();
            let rows = stmt
                .query_map([], |r| {
                    let mut line = table.clone();
                    for i in 0..n {
                        let v: rusqlite::types::Value = r.get(i)?;
                        line.push_str(&format!("|{v:?}"));
                    }
                    Ok(line)
                })
                .unwrap();
            out.extend(rows.flatten());
        }
        out
    }

    #[test]
    fn an_import_keeps_a_store_this_mac_cannot_open_aside() {
        let a = Scratch::new("closed-a");
        let b = Scratch::new("closed-b");
        prepare(&a.0).unwrap();
        put_rows(&a.0);
        let file = a.0.join("moving.ermine");
        let pass = "correct horse battery";
        export(&a.0, &file, pass).unwrap();
        // b: a store copied from elsewhere, no key here.
        prepare(&b.0).unwrap();
        let bk = fake::KEYS
            .lock()
            .unwrap()
            .remove(&account_for(&b.0))
            .unwrap();
        put_rows_with(&b.0, &Key(bk));
        let got = import(&b.0, &file, pass, false).unwrap();
        let backup = got.backup.expect("kept aside");
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("store.db.before-import-")
        );
        assert!(
            opens(&backup, &Key(bk).literal()).unwrap(),
            "still encrypted, under its key"
        );
        assert_eq!(dump(&a.0), dump(&b.0));
    }

    fn put_rows_with(dir: &Path, k: &Key) {
        let c = open_store(&store_path(dir), k).unwrap();
        c.execute_batch("INSERT INTO History VALUES ('https://z.invalid/', 'z', 9, 0);")
            .unwrap();
    }

    #[test]
    fn the_cookie_key_follows_the_store_keys_account_rule() {
        let s = Scratch::new("cookie-acct");
        let store = account_for(&s.0);
        let cookies = cookie_account(&s.0);
        assert_eq!(
            cookies.strip_prefix("cookies-"),
            store.strip_prefix("db-key-"),
            "{cookies} / {store}"
        );
    }

    #[test]
    fn a_key_crosses_an_exec_on_a_pipe_only_the_child_keeps() {
        let s = Scratch::new("handoff");
        let k = Key::generate().unwrap();
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "cat <&\"$ERMINE_KEY_FD\""])
            .stdout(std::process::Stdio::piped());
        let read = hand_key(&mut cmd, &s.0, &k).unwrap();
        // Another program started meanwhile does not get the read end.
        use std::os::fd::AsRawFd;
        let other = std::process::Command::new("sh")
            .args(["-c", &format!("cat <&{} >/dev/null 2>&1", read.as_raw_fd())])
            .status()
            .unwrap();
        assert!(!other.success(), "the read end leaked into another child");
        let out = cmd.output().unwrap();
        drop(read);
        let text = Wiped(String::from_utf8(out.stdout).unwrap());
        let (dir, back) = parse_handed(&text).unwrap();
        assert_eq!(dir, s.0);
        assert_eq!(back, k);
        // The variable names a descriptor, never the key.
        let var = cmd
            .get_envs()
            .find(|(n, _)| *n == KEY_FD_VAR)
            .and_then(|(_, v)| v)
            .unwrap();
        assert!(var.to_str().unwrap().parse::<i32>().is_ok());
        assert!(parse_handed(&Wiped("only a line".into())).is_none());
        assert!(parse_handed(&Wiped("/x\nnot hex\n".into())).is_none());
    }

    #[test]
    fn a_migration_is_tried_on_a_copy_and_backed_up_first() {
        let s = Scratch::new("backup");
        plain_history(
            &s.0.join(PLAIN_HISTORY),
            &[("https://b.invalid/1", 1), ("https://b.invalid/2", 2)],
        );
        let sdir = s.0.join("sessions");
        std::fs::create_dir_all(&sdir).unwrap();
        std::fs::write(
            sdir.join("work.toml"),
            "current = 0\n[[tabs]]\nurl = \"https://fake.invalid/\"\ntitle = \"F\"\n",
        )
        .unwrap();
        std::fs::write(sdir.join("broken.toml"), "= not toml").unwrap();
        std::fs::write(s.0.join("passwords-never"), "https://never.invalid\n").unwrap();
        let k = unlock(&s.0).unwrap();
        let listing = |d: &Path| {
            let mut v: Vec<String> = std::fs::read_dir(d)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        let before = listing(&s.0);
        // The dry run: the counts, and nothing left behind or moved.
        let plan = dry_run(&s.0, &k).unwrap();
        assert_eq!((plan.history, plan.visits, plan.pages), (true, 2, 2));
        assert_eq!(plan.sessions, 1, "the broken file is not counted");
        assert_eq!(plan.files, ["passwords-never"]);
        assert_eq!(
            plan.describe(),
            "history.sqlite (2 visits, 2 pages), 1 session, passwords-never"
        );
        assert_eq!(listing(&s.0), before);
        // The start: a backup first, encrypted and 0600, then the migration.
        prepare(&s.0).unwrap();
        assert!(!s.0.join(PLAIN_HISTORY).exists());
        let backup = s.0.join(format!("{FILE}.pre-{}", crate::VERSION));
        assert!(backup.is_file());
        assert!(!is_plaintext(&backup));
        let mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let c = open_store(&backup, &k).unwrap();
        assert_eq!(count(&c, "History"), 2);
        assert_eq!(count(&c, "ErmineSessions"), 1);
        assert_eq!(
            meta_get(&c, "passwords-never").as_deref(),
            Some("https://never.invalid\n")
        );
        drop(c);
        assert!(open_raw(&backup, &Key::generate().unwrap().literal()).is_err());
        // Nothing to move: no new backup. A later plain history: one more, two kept.
        assert!(dry_run(&s.0, &k).unwrap().is_empty());
        prepare(&s.0).unwrap();
        let backups = |d: &Path| {
            listing(d)
                .into_iter()
                .filter(|n| n.starts_with("store.db.pre-"))
                .collect::<Vec<_>>()
        };
        assert_eq!(backups(&s.0).len(), 1);
        for (i, name) in ["store.db.pre-0.1.0", "store.db.pre-0.2.0"]
            .iter()
            .enumerate()
        {
            std::fs::copy(&backup, s.0.join(name)).unwrap();
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600 - i as u64);
            std::fs::File::options()
                .write(true)
                .open(s.0.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        plain_history(&s.0.join(PLAIN_HISTORY), &[("https://b.invalid/3", 3)]);
        prepare(&s.0).unwrap();
        let kept = backups(&s.0);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept.contains(&format!("store.db.pre-{}", crate::VERSION)));
        assert!(kept.contains(&"store.db.pre-0.2.0".to_string()), "{kept:?}");
        // The newest backup holds the store's rows and the later history's.
        let c = open_store(&backup, &k).unwrap();
        assert_eq!(count(&c, "History"), 3);
        assert_eq!(visits(&s.0).0, 3);
    }

    #[test]
    fn session_files_move_into_the_store() {
        let s = Scratch::new("sessions");
        let sdir = s.0.join("sessions");
        std::fs::create_dir_all(&sdir).unwrap();
        std::fs::write(
            sdir.join("work.toml"),
            "current = 0\n[[tabs]]\nurl = \"https://fake.invalid/\"\ntitle = \"F\"\n",
        )
        .unwrap();
        std::fs::write(sdir.join("broken.toml"), "this is = = not toml").unwrap();
        std::fs::write(sdir.join(".x.tmp"), "half").unwrap();
        std::fs::write(s.0.join("passwords-never"), "https://never.invalid\n").unwrap();
        let k = prepare(&s.0).unwrap();
        assert!(!sdir.join("work.toml").exists());
        assert!(sdir.join("broken.toml").exists(), "a broken file stays");
        assert!(!sdir.join(".x.tmp").exists());
        assert!(!s.0.join("passwords-never").exists());
        let c = open_store(&store_path(&s.0), &k).unwrap();
        let body: String = c
            .query_row(
                "SELECT body FROM ErmineSessions WHERE name = 'work'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let session = crate::session::from_text(&body).unwrap();
        assert_eq!(session.tabs[0].url, "https://fake.invalid/");
        assert_eq!(
            meta_get(&c, "passwords-never").as_deref(),
            Some("https://never.invalid\n")
        );
        // A file an older Ermine wrote later adds its lines.
        drop(c);
        std::fs::write(s.0.join("passwords-never"), "https://later.invalid\n").unwrap();
        prepare(&s.0).unwrap();
        let c = open_store(&store_path(&s.0), &k).unwrap();
        assert_eq!(
            meta_get(&c, "passwords-never").as_deref(),
            Some("https://never.invalid\nhttps://later.invalid\n")
        );
    }

    fn put_rows(dir: &Path) {
        let k = load_key(dir).unwrap().unwrap();
        let c = open_store(&store_path(dir), &k).unwrap();
        c.execute_batch(
            "INSERT INTO History VALUES ('https://x.invalid/', 'x', 1, 0);
             INSERT INTO History VALUES ('https://y.invalid/?fake', 'y', 2, 0);
             INSERT INTO CompletionHistory VALUES ('https://x.invalid/', 'x', 1);
             INSERT INTO ErmineSessions VALUES ('s', 'current = 0', 3);",
        )
        .unwrap();
    }

    fn rows(dir: &Path) -> Vec<(String, String, i64)> {
        let k = load_key(dir).unwrap().unwrap();
        let c = open_store(&store_path(dir), &k).unwrap();
        let mut stmt = c
            .prepare("SELECT url, title, atime FROM History ORDER BY url")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .flatten()
            .collect()
    }

    #[test]
    fn export_then_import_into_another_dir() {
        let a = Scratch::new("export-a");
        let b = Scratch::new("export-b");
        prepare(&a.0).unwrap();
        put_rows(&a.0);
        let file = a.0.join("moving.ermine");
        assert_eq!(
            export(&a.0, &file, "short").unwrap_err(),
            Fail(2, "the passphrase needs at least 12 characters".into())
        );
        let pass = "correct horse battery";
        let out = export(&a.0, &file, pass).unwrap();
        assert_eq!(out.rows, 2 + 1 + 1);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!is_plaintext(&file));
        // An existing file is not overwritten.
        assert_eq!(
            export(&a.0, &file, pass).unwrap_err(),
            Fail(
                1,
                format!("store export: {} already exists", file.display())
            )
        );
        // The raw key is not what opens the export.
        let ka = load_key(&a.0).unwrap().unwrap();
        assert!(open_raw(&file, &ka.literal()).is_err());

        // A wrong passphrase: refused, nothing made in b.
        let err = import(&b.0, &file, "wrong passphrase!", false).unwrap_err();
        assert_eq!(
            err,
            Fail(
                1,
                "store import: wrong passphrase or not an ermine export".into()
            )
        );
        assert!(!store_path(&b.0).exists());
        assert!(
            load_key(&b.0).unwrap().is_none(),
            "no key made for a refused import"
        );

        // b's own (different) key, rows identical.
        let got = import(&b.0, &file, pass, false).unwrap();
        assert_eq!(got.rows, out.rows);
        assert_eq!(got.backup, None);
        assert_ne!(account_for(&a.0), account_for(&b.0));
        let kb = load_key(&b.0).unwrap().unwrap();
        assert_ne!(kb, ka);
        assert_eq!(rows(&a.0), rows(&b.0));
        assert_eq!(dump(&a.0), dump(&b.0), "every table's rows identical");
        assert!(!dump(&a.0).is_empty());

        // b has data now: refused without --replace, the store untouched.
        let before = dump(&b.0);
        let bytes = std::fs::read(store_path(&b.0)).unwrap();
        let err = import(&b.0, &file, pass, false).unwrap_err();
        let stem = s_aside(&b.0);
        assert!(
            err.1.starts_with(&format!(
                "store import: the store already has data; use --replace (the current store \
                 is kept as {stem}"
            )),
            "{}",
            err.1
        );
        assert_eq!(dump(&b.0), before);
        // A wrong passphrase leaves the store as it is, byte for byte.
        let err = import(&b.0, &file, "another wrong one", true).unwrap_err();
        assert_eq!(
            err,
            Fail(
                1,
                "store import: wrong passphrase or not an ermine export".into()
            )
        );
        assert_eq!(std::fs::read(store_path(&b.0)).unwrap(), bytes);
        // Something that is no export at all: the same line.
        let junk = b.0.join("junk.ermine");
        std::fs::write(&junk, vec![0x5a; 4096]).unwrap();
        assert_eq!(import(&b.0, &junk, pass, true).unwrap_err().1, err.1);
        // With --replace the old store is kept aside, still encrypted under b's key.
        put_rows_with(&b.0, &kb);
        let had = dump(&b.0);
        let got = import(&b.0, &file, pass, true).unwrap();
        let backup = got.backup.unwrap();
        assert!(backup.exists() && !is_plaintext(&backup));
        let mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let old = open_raw(&backup, &kb.literal()).unwrap();
        assert_eq!(count(&old, "History"), 3, "the backup holds what b had");
        drop(old);
        assert_ne!(had, before);
        assert_eq!(dump(&b.0), before);
    }

    /// The prefix of `store.db.before-import-<stamp>` in `dir`.
    fn s_aside(dir: &Path) -> String {
        dir.join(format!("{FILE}.before-import-"))
            .display()
            .to_string()
    }

    static RECOVERY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// `testdata/age-0.11` was sealed by Ermine 3.4.1 (age 0.11.5) to a made-up identity:
    /// whatever age version builds this must still open it, and must refuse another secret.
    #[test]
    fn a_seal_made_with_age_0_11_still_opens() {
        let secret = include_str!("../testdata/age-0.11/identity.txt");
        let dir = Scratch::new("age-0.11");
        std::fs::write(
            recovery::blob_path(&dir.0),
            include_bytes!("../testdata/age-0.11/db-key.age"),
        )
        .unwrap();
        let bytes: Vec<u8> = (0u8..32)
            .map(|b| b.wrapping_mul(7).wrapping_add(3))
            .collect();
        let k = Key::from_slice(&bytes).unwrap();
        assert_eq!(recovery::unseal(&dir.0, secret).unwrap(), k);
        // The public half in the fixture is that identity's.
        let id: age::x25519::Identity = secret.trim().parse().unwrap();
        assert_eq!(
            id.to_public().to_string(),
            include_str!("../testdata/age-0.11/recovery.pub").trim()
        );
        use age::secrecy::ExposeSecret;
        let other = age::x25519::Identity::generate().to_string();
        assert_eq!(
            recovery::unseal(&dir.0, other.expose_secret()).unwrap_err(),
            fail("store recover: that secret does not open db-key.age")
        );
    }

    #[test]
    fn seal_status_and_recover_into_another_dir() {
        let _lock = RECOVERY_LOCK.lock().unwrap();
        let keys = Scratch::new("recovery-keys");
        let id = age::x25519::Identity::generate();
        let recipient = id.to_public().to_string();
        let pub_file = keys.0.join("recovery.pub");
        std::fs::write(&pub_file, format!("{recipient}\n")).unwrap();
        // SAFETY: tests that set the variable hold RECOVERY_LOCK.
        unsafe { std::env::set_var("DHISHUMB_RECOVERY_PUB", &pub_file) };

        let a = Scratch::new("recover-a");
        let k = prepare(&a.0).unwrap();
        put_rows(&a.0);
        let st = recovery::status(&a.0);
        assert_eq!(st.recovery, recovery::State::Sealed, "{st:?}");
        assert_eq!(st.line(), format!("recovery: sealed to {recipient}"));
        assert_eq!(st.json()["recovery"], "sealed");
        assert_eq!(st.json()["sealed_to"], recipient.as_str());
        for f in [recovery::blob_path(&a.0), recovery::recipient_file(&a.0)] {
            let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", f.display());
        }
        use age::secrecy::ExposeSecret;
        let secret = id.to_string();
        assert_eq!(recovery::unseal(&a.0, secret.expose_secret()).unwrap(), k);

        // A second Mac: the data directory copied, no Keychain item for it.
        let b = Scratch::new("recover-b");
        for f in [FILE, "db-key.age", "db-key.age.recipient"] {
            std::fs::copy(a.0.join(f), b.0.join(f)).unwrap();
        }
        assert_eq!(prepare(&b.0).unwrap_err(), no_item(&account_for(&b.0)));
        // A wrong secret, and something that is no secret.
        let other = age::x25519::Identity::generate().to_string();
        assert_eq!(
            recovery::recover(&b.0, other.expose_secret()).unwrap_err(),
            Fail(
                1,
                "store recover: that secret does not open db-key.age".into()
            )
        );
        assert_eq!(
            recovery::recover(&b.0, "nope").unwrap_err(),
            Fail(
                2,
                "store recover: not an age secret key (AGE-SECRET-KEY-1...)".into()
            )
        );
        assert!(
            load_key(&b.0).unwrap().is_none(),
            "nothing written for a wrong secret"
        );
        let r = recovery::recover(&b.0, secret.expose_secret()).unwrap();
        assert!(r.changed);
        assert_eq!(r.account, account_for(&b.0));
        assert_eq!(rows(&a.0), rows(&b.0));
        assert!(prepare(&b.0).is_ok());
        // Again: the key there opens the store, nothing changes.
        assert!(
            !recovery::recover(&b.0, secret.expose_secret())
                .unwrap()
                .changed
        );

        // A sealed key that is not this store's: refused, the item left alone.
        let c = Scratch::new("recover-c");
        prepare(&c.0).unwrap();
        let ck = load_key(&c.0).unwrap().unwrap();
        std::fs::copy(a.0.join("db-key.age"), c.0.join("db-key.age")).unwrap();
        assert_eq!(
            recovery::recover(&c.0, secret.expose_secret()).unwrap_err(),
            Fail(
                1,
                "store recover: the sealed key does not open this store".into()
            )
        );
        assert_eq!(load_key(&c.0).unwrap().unwrap(), ck);

        // A new recipient: stale until the next start reseals.
        let id2 = age::x25519::Identity::generate();
        let recipient2 = id2.to_public().to_string();
        std::fs::write(&pub_file, &recipient2).unwrap();
        let st = recovery::status(&a.0);
        assert_eq!(st.recovery, recovery::State::Stale);
        assert_eq!(
            st.line(),
            format!("recovery: sealed to an old recipient ({recipient}); current is {recipient2}")
        );
        prepare(&a.0).unwrap();
        assert_eq!(recovery::status(&a.0).recovery, recovery::State::Sealed);

        // No recovery.pub: none, and nothing sealed.
        unsafe { std::env::set_var("DHISHUMB_RECOVERY_PUB", keys.0.join("missing.pub")) };
        let d = Scratch::new("recover-d");
        prepare(&d.0).unwrap();
        let st = recovery::status(&d.0);
        assert_eq!(st.recovery, recovery::State::None);
        assert_eq!(st.line(), "recovery: not sealed (no recovery.pub)");
        assert!(!recovery::blob_path(&d.0).exists());
        unsafe { std::env::remove_var("DHISHUMB_RECOVERY_PUB") };
    }

    #[test]
    fn chromium_history_files_go_unless_the_profile_is_in_use() {
        let s = Scratch::new("chromium");
        let files = [
            "History",
            "History-journal",
            "Favicons",
            "Top Sites",
            "Cookies",
        ];
        for f in files {
            std::fs::write(s.0.join(f), "fake").unwrap();
        }
        std::os::unix::fs::symlink("otherhost-1", s.0.join("SingletonLock")).unwrap();
        assert_eq!(
            forget_chromium_history(&s.0),
            0,
            "a running Chromium's profile"
        );
        std::fs::remove_file(s.0.join("SingletonLock")).unwrap();
        assert_eq!(forget_chromium_history(&s.0), 4);
        assert!(s.0.join("Cookies").exists(), "only the history files");
        assert!(!s.0.join("History").exists() && !s.0.join("History-journal").exists());
    }

    /// SQLCipher 4 with the platform's crypto: CommonCrypto on macOS (no OpenSSL).
    #[test]
    fn the_cipher_and_its_provider() {
        let s = Scratch::new("cipher");
        let k = prepare(&s.0).unwrap();
        let c = open_store(&store_path(&s.0), &k).unwrap();
        let version = cipher_version(&c);
        assert!(version.starts_with("4."), "{version}");
        let provider: String = c
            .query_row("PRAGMA cipher_provider", [], |r| r.get(0))
            .unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(provider, "commoncrypto");
        } else {
            assert_eq!(provider, "openssl");
        }
        let page_size: String = c
            .query_row("PRAGMA cipher_page_size", [], |r| r.get(0))
            .unwrap();
        assert_eq!(page_size, "4096");
        let mode: String = c
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let mut head = [0u8; 16];
        use std::io::Read;
        std::fs::File::open(store_path(&s.0))
            .unwrap()
            .read_exact(&mut head)
            .unwrap();
        assert_ne!(&head, b"SQLite format 3\0");
    }

    /// What `cipher_memory_security` costs (`MEMORY_SECURITY`): `cargo test -p ermine-app
    /// --release -- --ignored memory_security --nocapture`. Opens the store, loads the
    /// completion list of 5000 visits as the history worker does, and writes 200 visits.
    #[test]
    #[ignore]
    fn memory_security_cost() {
        let s = Scratch::new("memsec");
        let k = prepare(&s.0).unwrap();
        {
            let c = open_store(&store_path(&s.0), &k).unwrap();
            let tx = c.unchecked_transaction().unwrap();
            for i in 0..5000 {
                let url = format!(
                    "https://site{}.example.invalid/path/{i}?q={}",
                    i % 300,
                    i * 7
                );
                tx.execute(
                    "INSERT INTO History VALUES (?1, 'Example page', ?2, 0)",
                    rusqlite::params![url, i],
                )
                .unwrap();
                tx.execute(
                    "INSERT OR REPLACE INTO CompletionHistory VALUES (?1, 'Example page', ?2)",
                    rusqlite::params![url, i],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        // The pragma is process-wide once on: one setting per run (`MEMSEC=1` for on,
        // `MEMSEC=plain` for the same rows in a plain SQLite file, as before 2.0).
        let mode = std::env::var("MEMSEC").unwrap_or_default();
        let on = mode == "1";
        let plain = s.0.join("plain.sqlite");
        if mode == "plain" {
            let c = Connection::open(&plain).unwrap();
            schema(&c).unwrap();
            let p = store_path(&s.0).display().to_string();
            c.execute_batch(&format!(
                "ATTACH DATABASE '{p}' AS enc KEY {};
                 INSERT INTO main.History SELECT * FROM enc.History;
                 INSERT INTO main.CompletionHistory SELECT * FROM enc.CompletionHistory;
                 DETACH DATABASE enc;",
                k.literal().expose()
            ))
            .unwrap();
            drop(c);
            assert!(is_plaintext(&plain));
        }
        let open = || {
            if mode == "plain" {
                return Connection::open(&plain).unwrap();
            }
            let c = Connection::open(store_path(&s.0)).unwrap();
            c.execute_batch(&format!("PRAGMA key = {};", k.literal().expose()))
                .unwrap();
            if on {
                c.execute_batch("PRAGMA cipher_memory_security = ON;")
                    .unwrap();
            }
            c
        };
        for _ in 0..3 {
            let t = std::time::Instant::now();
            for _ in 0..20 {
                let c = open();
                let n: i64 = c
                    .prepare(
                        "SELECT c.url, c.title, c.last_atime, COUNT(h.url) FROM CompletionHistory c \
                         LEFT JOIN History h ON h.url = c.url GROUP BY c.url",
                    )
                    .unwrap()
                    .query_map([], |r| r.get::<_, String>(0))
                    .unwrap()
                    .count() as i64;
                assert_eq!(n, 5000);
            }
            let load = t.elapsed() / 20;
            let c = open();
            c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
                .unwrap();
            let t = std::time::Instant::now();
            for i in 0..200 {
                c.execute(
                    "INSERT INTO History VALUES ('https://w.invalid/', 'w', ?1, 0)",
                    [i],
                )
                .unwrap();
            }
            let write = t.elapsed() / 200;
            let now: Option<String> = c
                .query_row("PRAGMA cipher_memory_security", [], |r| r.get(0))
                .ok();
            eprintln!(
                "MEMSEC={mode} (cipher_memory_security reads back {now:?}): open + load 5000 \
                 {load:?}, one visit {write:?}"
            );
        }
    }

    #[test]
    fn utc_stamps() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_793_253_600);
        assert_eq!(utc_stamp(t), "20261029T060000Z");
        assert_eq!(utc_stamp(std::time::UNIX_EPOCH), "19700101T000000Z");
    }
}
