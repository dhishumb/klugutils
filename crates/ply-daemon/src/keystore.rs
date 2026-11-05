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

/// The account a state directory's key is filed under: `db-key` for the
/// default `~/.ply`, and `db-key-<12 hex of sha256(canonical dir)>` for any
/// other (a `PLY_STATE_DIR`, a scratch HOME), so a scratch run can never
/// read or overwrite the key the user's real state needs.
pub fn account_for(state_dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let canon = std::fs::canonicalize(state_dir).unwrap_or_else(|_| state_dir.to_path_buf());
    // The user's real home from the password database, not `$HOME`: the
    // login keychain is per user, so a scratch HOME's ~/.ply must not get
    // the account the real one uses.
    let default = real_home()
        .map(|h| h.join(".ply"))
        .and_then(|d| std::fs::canonicalize(d).ok());
    if std::env::var_os("PLY_STATE_DIR").is_none() && default.as_deref() == Some(canon.as_path()) {
        return "db-key".into();
    }
    let digest = Sha256::digest(canon.as_os_str().as_encoded_bytes());
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("db-key-{hex}")
}

fn real_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r fills `pw` with pointers into `buf`, both ours and
    // alive for the whole call and the read of `pw_dir` after it.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pw,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        )
    };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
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
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(call());
        });
        rx.recv_timeout(NON_INTERACTIVE_TIMEOUT)
            .unwrap_or_else(|_| Found::Unavailable("the keychain didn't answer".into()))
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

    pub fn write(account: &str, key: &Key, fallback: &Path) -> Result<()> {
        match keyring::Entry::new(SERVICE, account).and_then(|e| e.set_password(&key.hex())) {
            Ok(()) => Ok(()),
            Err(e) => {
                tracing::warn!(error = %e, "no Secret Service; keeping the state key in a 0600 file");
                ply_config::private::write(fallback, key.hex())
                    .with_context(|| format!("write {fallback:?}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_hex_roundtrips_and_debug_hides_it() {
        let k = Key::generate().unwrap();
        assert_eq!(Key::from_hex(&k.hex()), Some(k.clone()));
        assert!(!format!("{k:?}").contains(&k.hex()[..8]));
        assert!(Key::from_hex("abc").is_none());
    }

    #[test]
    fn a_scratch_home_never_gets_the_real_account() {
        // `$HOME` pointed elsewhere doesn't make its ~/.ply the real one.
        let home = tempfile::tempdir().unwrap();
        let ply = home.path().join(".ply");
        std::fs::create_dir_all(&ply).unwrap();
        assert_ne!(account_for(&ply), "db-key");
        assert_eq!(
            real_home()
                .map(|h| h.join(".ply"))
                .as_deref()
                .map(account_for)
                .as_deref(),
            std::env::var_os("PLY_STATE_DIR")
                .is_none()
                .then_some("db-key")
                .filter(|_| { real_home().is_some_and(|h| h.join(".ply").exists()) }),
            "the real ~/.ply is the one account named plainly"
        );
    }

    #[test]
    fn a_scratch_dir_never_gets_the_real_account() {
        let dir = tempfile::tempdir().unwrap();
        let a = account_for(dir.path());
        assert!(
            a.starts_with("db-key-") && a.len() == "db-key-".len() + 12,
            "{a}"
        );
        assert_ne!(a, "db-key");
        let other = tempfile::tempdir().unwrap();
        assert_ne!(a, account_for(other.path()));
    }
}
