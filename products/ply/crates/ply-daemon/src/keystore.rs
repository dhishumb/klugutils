//! Where the 32-byte key that encrypts `state.db` lives. Never in a file
//! on macOS: a generic password in the login keychain, service
//! [`SERVICE`], created by plyd and so trusted only to plyd as signed by
//! the installer's identity. Linux uses the Secret Service, or, when there
//! is none, a 0600 file beside the state (announced in `ply store status`).
//!
//! plyd is the only process that ever reads it: every `ply store` verb is
//! carried out by the daemon, so there is one binary in the item's ACL and
//! nothing else for macOS to prompt about.
//!
//! Debug builds never touch a real store. They are unsigned, so an item
//! one made would be trusted to a binary that is gone by the next build,
//! and a test must never read, write or delete the user's item. They keep
//! keys in a directory instead, one file per account: `PLY_TEST_KEYSTORE`,
//! else `<state dir>/.test-keystore`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

pub const SERVICE: &str = "dev.dhishumb.ply";

/// How long a non-interactive keychain call may take before plyd gives up
/// on it and runs without persistence. securityd answers in milliseconds;
/// this only bounds a wedged one.
const NON_INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a Secret Service write may take. gnome-keyring answers in
/// milliseconds, but a locked collection puts up its unlock prompt and
/// waits on it, and plyd writes a new key at start, where on a hot-swap
/// every adopted shell waits behind it.
#[cfg(target_os = "linux")]
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// `f`'s answer, or `None` when it takes longer than `limit`. It runs on a
/// thread of its own, which is left to finish (or not) on its own: a
/// keychain or D-Bus call can't be cancelled.
fn bounded<T: Send + 'static>(
    limit: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit).ok()
}

/// The state key. Its `Debug` never shows it, and it is wiped on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(pub [u8; 32]);

impl Key {
    pub fn generate() -> Result<Key> {
        let mut k = [0u8; 32];
        getrandom::fill(&mut k).map_err(|e| anyhow::anyhow!("random key: {e}"))?;
        Ok(Key(k))
    }

    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(s: &str) -> Option<Key> {
        let s = s.trim();
        if s.len() != 64 {
            return None;
        }
        let mut k = [0u8; 32];
        for (i, b) in k.iter_mut().enumerate() {
            *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Some(Key(k))
    }

    pub fn from_bytes(b: &[u8]) -> Option<Key> {
        <[u8; 32]>::try_from(b).ok().map(Key)
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key([redacted])")
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: a plain byte write through a valid &mut; volatile so
            // the wipe isn't optimised away as a dead store.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

/// The plain account, for the user's real state.
pub const ACCOUNT: &str = "db-key";

/// The account a state directory's key is filed under: `db-key` for the
/// user's real folder, `~/.ply` or (after a migrate) `~/.klugutils/data/ply`,
/// and `db-key-<12 hex of sha256(canonical dir)>` for any other (a
/// `PLY_STATE_DIR`, a scratch HOME, a `KLUG_HOME`), so a scratch run can
/// never read or overwrite the key the user's real state needs. The real
/// home is the password database's, never `$HOME`: the login keychain is
/// per user, so a scratch HOME's ~/.ply must not get the real account.
/// The migrate's `~/.ply` symlink resolves to the new folder, so both
/// spellings give `db-key`. The rule is klug-paths', shared by every
/// klugutils product that files its key by folder.
pub fn account_for(state_dir: &Path) -> String {
    account_in(&klug_paths::System, state_dir)
}

/// [`account_for`] with the environment (and the password database's
/// home) given.
pub fn account_in(env: &dyn klug_paths::Env, state_dir: &Path) -> String {
    klug_paths::key_account_in(
        env,
        klug_paths::Product::Ply,
        ACCOUNT,
        state_dir,
        env.var_os("PLY_STATE_DIR").is_some(),
    )
}

/// Which store a key for `state_dir` is kept in, and where, without
/// creating anything: `plyd --key-account` (the installer's migrate
/// asks before it moves a folder). The same choice as
/// [`Keystore::from_env`].
pub fn store_kind(state_dir: &Path) -> (&'static str, Option<PathBuf>) {
    if cfg!(debug_assertions) {
        let dir = std::env::var_os("PLY_TEST_KEYSTORE")
            .map(PathBuf::from)
            .unwrap_or_else(|| state_dir.join(".test-keystore"));
        return ("test", Some(dir));
    }
    if cfg!(target_os = "macos") {
        ("keychain", None)
    } else {
        ("secret-service", None)
    }
}

/// What a read found.
#[derive(Debug)]
pub enum Found {
    Key(Key),
    /// No item for this account.
    Missing,
    /// There may be one, but it couldn't be read without asking (a locked
    /// keychain, an ACL that wants a click, no Secret Service answering).
    Unavailable(String),
}

#[derive(Debug, Clone)]
pub enum Keystore {
    #[cfg(target_os = "macos")]
    Keychain,
    /// The Secret Service, and the file used when there is none.
    #[cfg(target_os = "linux")]
    SecretService { fallback: PathBuf },
    /// Debug builds and tests: one file per account in this directory.
    Dir(PathBuf),
}

impl Keystore {
    /// The platform's store; a directory in a debug build. `cfg!`, not
    /// `#[cfg]`: a release build compiles the branch out, so it never
    /// reads `PLY_TEST_KEYSTORE`.
    pub fn from_env(state_dir: &Path) -> Keystore {
        if cfg!(debug_assertions) {
            if let Some(d) = std::env::var_os("PLY_TEST_KEYSTORE") {
                return Keystore::Dir(PathBuf::from(d));
            }
            let d = state_dir.join(".test-keystore");
            let _ = ply_config::private::create_dir(&d);
            return Keystore::Dir(d);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = state_dir;
            Keystore::Keychain
        }
        #[cfg(target_os = "linux")]
        {
            Keystore::SecretService {
                fallback: state_dir.join("db-key"),
            }
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Keystore::Keychain => "keychain",
            #[cfg(target_os = "linux")]
            Keystore::SecretService { fallback } if fallback.exists() => "file",
            #[cfg(target_os = "linux")]
            Keystore::SecretService { .. } => "secret-service",
            Keystore::Dir(_) => "test",
        }
    }

    /// The store in words, for messages.
    pub fn noun(&self) -> &'static str {
        match self.kind() {
            "keychain" => "login keychain",
            "secret-service" => "Secret Service",
            "file" => "key file",
            _ => "test keystore",
        }
    }

    /// Read the key. Without `interactive` nothing may prompt: plyd calls
    /// this at start and on every hot-swap, with every shell waiting.
    pub fn read(&self, account: &str, interactive: bool) -> Found {
        let (store, account) = (self.clone(), account.to_string());
        let call = move || store.read_now(&account, interactive);
        if interactive {
            return call();
        }
        bounded(NON_INTERACTIVE_TIMEOUT, call)
            .unwrap_or_else(|| Found::Unavailable("the keychain didn't answer".into()))
    }

    fn read_now(&self, account: &str, interactive: bool) -> Found {
        match self {
            #[cfg(target_os = "macos")]
            Keystore::Keychain => mac::read(account, interactive),
            #[cfg(target_os = "linux")]
            Keystore::SecretService { fallback } => linux::read(account, fallback),
            Keystore::Dir(dir) => {
                let _ = interactive;
                match std::fs::read_to_string(dir.join(account)) {
                    Ok(s) => match Key::from_hex(&s) {
                        Some(k) => Found::Key(k),
                        None => Found::Unavailable("test keystore entry is malformed".into()),
                    },
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
                    Err(e) => Found::Unavailable(e.to_string()),
                }
            }
        }
    }

    /// Store `key` under `account`, replacing what is there. Callers read
    /// it back before trusting it.
    pub fn write(&self, account: &str, key: &Key) -> Result<()> {
        match self {
            #[cfg(target_os = "macos")]
            Keystore::Keychain => mac::write(account, key),
            #[cfg(target_os = "linux")]
            Keystore::SecretService { fallback } => linux::write(account, key, fallback),
            Keystore::Dir(dir) => {
                // Tests make it unwritable to stand in for a refusing
                // keychain, so don't create what isn't there.
                if !dir.is_dir() {
                    bail!("test keystore {dir:?} is missing");
                }
                ply_config::private::write(&dir.join(account), key.hex())
                    .with_context(|| format!("write test keystore {dir:?}"))
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework::passwords;

    const ITEM_NOT_FOUND: i32 = -25300;

    pub fn read(account: &str, interactive: bool) -> Found {
        // Process-wide, so held only for this one call. With interaction
        // off, an item whose ACL would ask fails at once instead of
        // putting a dialog in front of the user while plyd waits.
        let _quiet = if interactive {
            None
        } else {
            match SecKeychain::disable_user_interaction() {
                Ok(lock) => Some(lock),
                Err(e) => return Found::Unavailable(format!("keychain: {e}")),
            }
        };
        match passwords::get_generic_password(SERVICE, account) {
            Ok(bytes) => match std::str::from_utf8(&bytes).ok().and_then(Key::from_hex) {
                Some(k) => Found::Key(k),
                None => Found::Unavailable("the keychain item isn't a ply key".into()),
            },
            Err(e) if e.code() == ITEM_NOT_FOUND => Found::Missing,
            Err(e) => Found::Unavailable(format!("keychain: {e}")),
        }
    }

    pub fn write(account: &str, key: &Key) -> Result<()> {
        let _quiet = SecKeychain::disable_user_interaction()
            .map_err(|e| anyhow::anyhow!("keychain: {e}"))?;
        passwords::set_generic_password(SERVICE, account, key.hex().as_bytes())
            .map_err(|e| anyhow::anyhow!("keychain: {e}"))
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    pub fn read(account: &str, fallback: &Path) -> Found {
        match keyring::Entry::new(SERVICE, account).and_then(|e| e.get_password()) {
            Ok(s) => match Key::from_hex(&s) {
                Some(k) => Found::Key(k),
                None => Found::Unavailable("the keyring entry isn't a ply key".into()),
            },
            Err(keyring::Error::NoEntry) if !fallback.exists() => Found::Missing,
            Err(_) => match std::fs::read_to_string(fallback) {
                Ok(s) => Key::from_hex(&s)
                    .map(Found::Key)
                    .unwrap_or_else(|| Found::Unavailable("db-key file is malformed".into())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
                Err(e) => Found::Unavailable(e.to_string()),
            },
        }
    }

    /// The Secret Service, else (none running) the 0600 file. One that is
    /// there but doesn't answer in [`WRITE_TIMEOUT`] is an error, not a
    /// reason for the file: it is most likely waiting on its unlock
    /// prompt, and the key belongs in it once that is answered.
    pub fn write(account: &str, key: &Key, fallback: &Path) -> Result<()> {
        write_bounded(account, key, fallback, WRITE_TIMEOUT, |account, hex| {
            keyring::Entry::new(SERVICE, account).and_then(|e| e.set_password(hex))
        })
    }

    /// [`write`] with the store call and its limit given, for tests.
    pub(super) fn write_bounded(
        account: &str,
        key: &Key,
        fallback: &Path,
        limit: Duration,
        set: impl FnOnce(&str, &str) -> keyring::Result<()> + Send + 'static,
    ) -> Result<()> {
        let (owned, hex) = (account.to_string(), key.hex());
        match bounded(limit, move || set(&owned, &hex)) {
            Some(Ok(())) => Ok(()),
            Some(Err(e)) => {
                tracing::warn!(error = %e, "no Secret Service; keeping the state key in a 0600 file");
                ply_config::private::write(fallback, key.hex())
                    .with_context(|| format!("write {fallback:?}"))
            }
            None => bail!(
                "the Secret Service didn't answer within {}s (a locked keyring waiting on its \
                 unlock prompt?); no key was stored",
                limit.as_secs()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_that_outlasts_its_limit_is_none_and_a_quick_one_answers() {
        assert_eq!(bounded(Duration::from_secs(5), || 7), Some(7));
        let t = std::time::Instant::now();
        let slow = bounded(Duration::from_millis(100), || {
            std::thread::sleep(Duration::from_secs(3));
            7
        });
        assert_eq!(slow, None);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    /// A Secret Service that hangs (its unlock prompt up) fails the write
    /// in time and leaves no key file; one that isn't there at all gets
    /// the file, as before.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_hung_secret_service_write_times_out_without_a_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("db-key");
        let key = Key::generate().unwrap();
        let t = std::time::Instant::now();
        let hung = linux::write_bounded("a", &key, &file, Duration::from_millis(200), |_, _| {
            std::thread::sleep(Duration::from_secs(3));
            Ok(())
        });
        let err = format!("{:#}", hung.unwrap_err());
        assert!(err.contains("didn't answer"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(!file.exists());
        linux::write_bounded("a", &key, &file, Duration::from_secs(5), |_, _| {
            Err(keyring::Error::NoStorageAccess("no D-Bus".into()))
        })
        .unwrap();
        assert_eq!(
            Key::from_hex(&std::fs::read_to_string(&file).unwrap()),
            Some(key)
        );
    }

    #[test]
    fn key_hex_roundtrips_and_debug_hides_it() {
        let k = Key::generate().unwrap();
        assert_eq!(Key::from_hex(&k.hex()), Some(k.clone()));
        assert!(!format!("{k:?}").contains(&k.hex()[..8]));
        assert!(Key::from_hex("abc").is_none());
    }

    use klug_paths::MapEnv;

    /// A home standing in for the password database's, with the old and
    /// the new real folders in it.
    fn real_home() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join(".ply");
        let new = home.path().join(".klugutils/data/ply");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        (home, old, new)
    }

    #[test]
    fn the_old_and_the_new_real_folder_both_get_db_key() {
        let (home, old, new) = real_home();
        let env = MapEnv::new()
            .with_var("HOME", home.path())
            .with_passwd_home(home.path());
        assert_eq!(account_in(&env, &old), "db-key");
        assert_eq!(account_in(&env, &new), "db-key");
    }

    #[test]
    fn the_migrate_symlink_keeps_db_key() {
        // After `--migrate`: the folder lives in data/ply and ~/.ply links
        // to it. Both spellings are the real store.
        let home = tempfile::tempdir().unwrap();
        let new = home.path().join(".klugutils/data/ply");
        std::fs::create_dir_all(&new).unwrap();
        let link = home.path().join(".ply");
        std::os::unix::fs::symlink(&new, &link).unwrap();
        let env = MapEnv::new().with_passwd_home(home.path());
        assert_eq!(account_in(&env, &new), "db-key");
        assert_eq!(account_in(&env, &link), "db-key");
    }

    #[test]
    fn a_scratch_home_never_gets_the_real_account() {
        // `$HOME` pointed elsewhere doesn't make its ~/.ply (or its new
        // folder) the real one: only the password database's home does.
        let (scratch, old, new) = real_home();
        let real = tempfile::tempdir().unwrap();
        let env = MapEnv::new()
            .with_var("HOME", scratch.path())
            .with_passwd_home(real.path());
        for dir in [&old, &new] {
            let a = account_in(&env, dir);
            assert!(
                a.starts_with("db-key-") && a.len() == "db-key-".len() + 12,
                "{a}"
            );
        }
        assert_ne!(account_in(&env, &old), account_in(&env, &new));
    }

    #[test]
    fn an_override_never_gets_the_real_account() {
        let (home, old, new) = real_home();
        let env = MapEnv::new().with_passwd_home(home.path());
        for var in ["PLY_STATE_DIR", "KLUG_HOME"] {
            let env = env.clone().with_var(var, home.path());
            assert_ne!(account_in(&env, &old), "db-key", "{var}");
            assert_ne!(account_in(&env, &new), "db-key", "{var}");
        }
    }

    #[test]
    fn a_scratch_dirs_hash_is_the_one_it_always_had() {
        // What 3.11 computed: sha256 of the canonical path's bytes, the
        // first six bytes in hex. A changed hash would strand every
        // scratch store's key.
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let canon = std::fs::canonicalize(dir.path()).unwrap();
        let digest = Sha256::digest(canon.as_os_str().as_encoded_bytes());
        let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
        let env = MapEnv::new();
        assert_eq!(account_in(&env, dir.path()), format!("db-key-{hex}"));
        // And pinned, for a path that doesn't exist (taken as given).
        assert_eq!(
            account_in(&env, Path::new("/nonexistent/ply-state")),
            "db-key-56543b531311"
        );
        let other = tempfile::tempdir().unwrap();
        assert_ne!(account_in(&env, dir.path()), account_in(&env, other.path()));
    }
}
