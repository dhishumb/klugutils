//! The store's encryption key: 32 random bytes made once and kept as a
//! generic password in the macOS login keychain (service
//! [`SERVICE`]), never in a file. The login keychain is local to this
//! Mac (it never syncs to iCloud) and its ACL names the binary that
//! made the item, so issei is signed with one stable identity
//! (`issei-codesign`, see `scripts/codesign-lib.sh`) and a rebuild
//! keeps reading it; any other process gets the Keychain's prompt.
//!
//! The account is `db-key` for the real store only
//! (`~/.config/issei`, the home from the passwd database, not `$HOME`);
//! every other data directory (a scratch `ISSEI_HOME`, a test, another
//! user) uses `db-key-<12 hex of sha256(canonical dir)>`, so nothing
//! run against a scratch store can touch the real key. In a debug build
//! a scratch directory may instead take its key from `ISSEI_TEST_KEY`
//! (64 hex), which is what the tests do; the real store never does, and
//! a release binary ignores the variable.
//!
//! Without a reachable Keychain the store is not opened. There is no
//! plaintext fallback and no key file.

use std::path::Path;

use anyhow::Context;

/// The Keychain service every issei key is filed under.
pub const SERVICE: &str = "dev.dhishumb.issei";
/// The account of the real store's key.
pub const REAL_ACCOUNT: &str = "db-key";
/// The debug-only override for scratch stores.
pub const TEST_KEY_VAR: &str = "ISSEI_TEST_KEY";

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
    Keychain,
    /// `ISSEI_TEST_KEY` (debug builds, scratch directories only).
    Test,
}

/// The real store's directory: `.config/issei` under the home the
/// passwd database gives this uid (not `$HOME`, which a scratch run
/// overrides).
fn real_root() -> Option<std::path::PathBuf> {
    let user = nix::unistd::User::from_uid(nix::unistd::getuid()).ok()??;
    Some(user.dir.join(".config").join("issei"))
}

/// The Keychain account for the store under `root`.
pub fn account_for(root: &Path) -> String {
    let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let is_real = real_root()
        .map(|r| std::fs::canonicalize(&r).unwrap_or(r))
        .is_some_and(|r| r == canon);
    if is_real {
        return REAL_ACCOUNT.to_string();
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, canon.as_os_str().as_encoded_bytes());
    let hex: String = digest.as_ref()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{REAL_ACCOUNT}-{hex}")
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

    use super::{Key, SERVICE};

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
            Err(e) => Err(anyhow::anyhow!(
                "the store's key could not be read from the Keychain ({SERVICE} / {account}): {e}"
            )),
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

#[cfg(not(target_os = "macos"))]
mod keychain {
    use super::Key;

    fn none<T>() -> anyhow::Result<T> {
        anyhow::bail!("the store's key lives in the macOS Keychain; there is none here")
    }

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

    #[test]
    fn the_real_account_never_takes_the_test_key() {
        assert!(test_key(REAL_ACCOUNT).unwrap().is_none());
        assert!(test_key("db-key-0123456789ab").unwrap().is_some());
    }
}
