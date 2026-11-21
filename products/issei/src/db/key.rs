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

/// Whether the Keychain may put up a dialog for this process (a
/// locked keychain's password, a new build's "Always Allow"). Off, a
/// read the item's access list does not allow fails at once.
pub fn set_interactive(allowed: bool) {
    keychain::set_interactive(allowed);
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

/// The [`Refused`] an OSStatus from a read means, if it is one:
/// `errSecAuthFailed` (-25293) and `errSecUserCanceled` (-128) are a
/// binary the item does not allow, `errSecInteractionNotAllowed`
/// (-25308) a locked keychain that may not ask.
fn refused(code: i32, account: &str) -> Option<Refused> {
    let account = account.to_string();
    match code {
        -25293 | -128 => Some(Refused::NotAllowed { account }),
        -25308 => Some(Refused::Locked { account }),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
mod keychain {
    use super::Key;

    fn none<T>() -> anyhow::Result<T> {
        anyhow::bail!("the store's key lives in the macOS Keychain; there is none here")
    }

    pub fn set_interactive(_allowed: bool) {}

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
}
