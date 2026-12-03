//! Where the 32-byte key that encrypts `state.db` lives. Never in a file
//! on macOS: a generic password in the login keychain, service
//! [`SERVICE`], created by plyd and so trusted only to plyd as signed by
//! the installer's identity. Linux uses the Secret Service, or, when there
//! is none, a 0600 file beside the state (announced in `ply store status`).
//!
//! On Linux every call goes through `secret_service::GATE` first: it reads
//! whether the default collection is locked, which never prompts, and a
//! locked (or missing, or silent) keyring is never asked, so GNOME
//! Keyring's unlock dialog (gcr-prompter, which grabs the keyboard and
//! pointer) never comes up from plyd. A locked keyring: a read takes the
//! 0600 file when there is one, else runs without persistence and says
//! `ply store unlock`; a write stores nothing. No default keyring (making
//! one is a dialog too): the 0600 file, as with no Secret Service at all,
//! which is what plyd always did there. After one call that failed or did not
//! answer, plyd asks nothing more until `ply store unlock`, the one call
//! that may put up the dialog (`interactive`).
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

/// How long `ply store unlock`'s write may wait on the dialog it puts up
/// on purpose (typing a keyring password).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const ON_PURPOSE_TIMEOUT: Duration = Duration::from_secs(60);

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
        // Gated and bounded call by call (`read_gated`).
        #[cfg(target_os = "linux")]
        if let Keystore::SecretService { fallback } = self {
            return linux::read(account, fallback, interactive);
        }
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
            Keystore::SecretService { fallback } => linux::read(account, fallback, interactive),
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
        self.write_as(account, key, false)
    }

    /// [`Keystore::write`] for `ply store unlock`, typed in a terminal: on
    /// Linux the one write that may put up the Secret Service's dialog (a
    /// locked keyring's, or the one that makes a missing default keyring),
    /// given [`ON_PURPOSE_TIMEOUT`] to be answered. Elsewhere the same.
    pub fn write_on_purpose(&self, account: &str, key: &Key) -> Result<()> {
        self.write_as(account, key, true)
    }

    fn write_as(&self, account: &str, key: &Key, on_purpose: bool) -> Result<()> {
        let _ = on_purpose;
        match self {
            #[cfg(target_os = "macos")]
            Keystore::Keychain => mac::write(account, key),
            #[cfg(target_os = "linux")]
            Keystore::SecretService { fallback } => {
                linux::write(account, key, fallback, on_purpose)
            }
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

/// What one Secret Service call answered (Linux; here so the rules below
/// are tested everywhere).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Answer {
    /// A read's value (the key in hex), or a write's success.
    Done(String),
    /// No such item.
    NoEntry,
    /// The Secret Service is there and said no: the keyring stayed
    /// locked, or its unlock prompt was dismissed (`keyring`'s
    /// `NoStorageAccess`). Not a reason to make or use a key file.
    Refused(String),
    /// Any other failure (no Secret Service running, most often).
    Failed(String),
}

/// The 0600 key file used when there is no Secret Service.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn read_key_file(file: &Path) -> Found {
    match std::fs::read_to_string(file) {
        Ok(s) => Key::from_hex(&s)
            .map(Found::Key)
            .unwrap_or_else(|| Found::Unavailable("db-key file is malformed".into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
        Err(e) => Found::Unavailable(e.to_string()),
    }
}

/// Linux's read. Not `interactive` (plyd's start, every cold restart):
/// `get` only through the gate (`secret_service`), so a locked, missing or
/// silent keyring is never asked. A locked or silent one: the 0600 key
/// file when there is one, else [`Found::Unavailable`] (no persistence
/// this run, and the line names `ply store unlock`), never
/// [`Found::Missing`], which would make a new key while the real one may
/// sit in the locked keyring. No default keyring: as with no Secret
/// Service, the file or [`Found::Missing`] (a new key goes to the file,
/// as it always did). `interactive` (`ply store unlock`, typed in a
/// terminal) calls straight through and may put up the unlock dialog; an
/// answer opens the gate again.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn read_gated(
    gate: &crate::secret_service::Gate,
    probe: impl FnOnce() -> crate::secret_service::State,
    interactive: bool,
    fallback: &Path,
    get: impl FnOnce() -> Answer + Send + 'static,
) -> Found {
    let answered = |a: &Answer| matches!(a, Answer::Done(_) | Answer::NoEntry);
    let answer = if interactive {
        let a = get();
        if answered(&a) {
            gate.reopen();
        }
        a
    } else {
        match gate.run(
            probe,
            "reading the state key",
            NON_INTERACTIVE_TIMEOUT,
            answered,
            get,
        ) {
            Ok(a) => a,
            Err(r) if fallback.exists() || r == crate::secret_service::Refusal::NoKeyring => {
                tracing::info!(reason = %r, "state key: the Secret Service is not asked; using the 0600 key file");
                return read_key_file(fallback);
            }
            Err(r) => return Found::Unavailable(r.to_string()),
        }
    };
    match answer {
        Answer::Done(s) => match Key::from_hex(&s) {
            Some(k) => Found::Key(k),
            None => Found::Unavailable("the keyring entry isn't a ply key".into()),
        },
        // `ply store unlock` with its prompt dismissed: the key is in the
        // keyring, which said no. "No key, run recover" would be untrue.
        Answer::Refused(why) if !fallback.exists() => {
            Found::Unavailable(format!("the keyring didn't give the key: {why}"))
        }
        Answer::NoEntry if !fallback.exists() => Found::Missing,
        Answer::NoEntry | Answer::Failed(_) | Answer::Refused(_) => read_key_file(fallback),
    }
}

/// Linux's write: the Secret Service, else (none running, or no default
/// keyring, which is not asked: making one puts up a dialog) the 0600
/// file. A keyring that is locked or silent is not asked and gets nothing
/// (`ply store unlock` first), and one that doesn't answer within `limit`
/// is an error, not a reason for the file: it is most likely waiting on
/// its unlock prompt, and the key belongs in it once that is answered.
/// `on_purpose` (`ply store unlock`) skips the gate: the one write that may
/// put up the dialog; a success opens the gate again.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn write_gated(
    gate: &crate::secret_service::Gate,
    probe: impl FnOnce() -> crate::secret_service::State,
    on_purpose: bool,
    key: &Key,
    fallback: &Path,
    limit: Duration,
    set: impl FnOnce() -> Answer + Send + 'static,
) -> Result<()> {
    use crate::secret_service::Refusal;
    let stored = |a: &Answer| matches!(a, Answer::Done(_));
    let answer = if on_purpose {
        let a = bounded(limit, set).ok_or(Refusal::Timeout(limit));
        if a.as_ref().is_ok_and(stored) {
            gate.reopen();
        }
        a
    } else {
        gate.run(probe, "storing the state key", limit, stored, set)
    };
    match answer {
        Ok(Answer::Done(_)) => Ok(()),
        Ok(Answer::NoEntry) => {
            tracing::warn!("no Secret Service; keeping the state key in a 0600 file");
            ply_config::private::write(fallback, key.hex())
                .with_context(|| format!("write {fallback:?}"))
        }
        // A keyring that is there and won't take it gets nothing, and no
        // file either: the key belongs in it once it is unlocked.
        Ok(Answer::Refused(e)) => {
            bail!("the keyring didn't take the key: {e}; no key was stored (run: ply store unlock)")
        }
        Ok(Answer::Failed(e)) => {
            tracing::warn!(error = %e, "no Secret Service; keeping the state key in a 0600 file");
            ply_config::private::write(fallback, key.hex())
                .with_context(|| format!("write {fallback:?}"))
        }
        Err(Refusal::NoKeyring) => {
            tracing::warn!(
                "no default keyring (making one would put up a dialog); keeping the state key in a 0600 file"
            );
            ply_config::private::write(fallback, key.hex())
                .with_context(|| format!("write {fallback:?}"))
        }
        Err(Refusal::Timeout(d)) => bail!(
            "the Secret Service didn't answer within {}s (a locked keyring waiting on its \
             unlock prompt?); no key was stored",
            d.as_secs()
        ),
        Err(r) => bail!("{r}; no key was stored (run: ply store unlock)"),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::secret_service::{self as ss, GATE};

    fn answer(r: keyring::Result<String>) -> Answer {
        match r {
            Ok(s) => Answer::Done(s),
            Err(keyring::Error::NoEntry) => Answer::NoEntry,
            Err(e @ keyring::Error::NoStorageAccess(_)) => Answer::Refused(e.to_string()),
            Err(e) => Answer::Failed(e.to_string()),
        }
    }

    pub fn read(account: &str, fallback: &Path, interactive: bool) -> Found {
        let a = account.to_string();
        read_gated(&GATE, ss::probe, interactive, fallback, move || {
            answer(keyring::Entry::new(SERVICE, &a).and_then(|e| e.get_password()))
        })
    }

    pub fn write(account: &str, key: &Key, fallback: &Path, on_purpose: bool) -> Result<()> {
        let (a, hex) = (account.to_string(), key.hex());
        let limit = if on_purpose {
            ON_PURPOSE_TIMEOUT
        } else {
            WRITE_TIMEOUT
        };
        write_gated(
            &GATE,
            ss::probe,
            on_purpose,
            key,
            fallback,
            limit,
            move || {
                answer(
                    keyring::Entry::new(SERVICE, &a)
                        .and_then(|e| e.set_password(&hex))
                        .map(|()| String::new()),
                )
            },
        )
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
    #[test]
    fn a_hung_secret_service_write_times_out_without_a_key_file() {
        use crate::secret_service::{Gate, State};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("db-key");
        let key = Key::generate().unwrap();
        let t = std::time::Instant::now();
        let gate = Gate::new();
        let hung = write_gated(
            &gate,
            || State::Unlocked,
            false,
            &key,
            &file,
            Duration::from_millis(200),
            || {
                std::thread::sleep(Duration::from_secs(3));
                Answer::Done(String::new())
            },
        );
        let err = format!("{:#}", hung.unwrap_err());
        assert!(err.contains("didn't answer"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(!file.exists());
        write_gated(
            &Gate::new(),
            || State::NoService("no D-Bus".into()),
            false,
            &key,
            &file,
            Duration::from_secs(5),
            || Answer::Failed("no D-Bus".into()),
        )
        .unwrap();
        assert_eq!(
            Key::from_hex(&std::fs::read_to_string(&file).unwrap()),
            Some(key)
        );
    }

    /// A locked (missing, silent) keyring is never asked: a start reads
    /// the 0600 file when there is one, else runs unpersisted with a line
    /// (never `Missing`, which would make a new key); a write stores
    /// nothing anywhere. After a failed call nothing more is asked until
    /// `ply store unlock`, whose answer opens the gate again.
    #[test]
    fn a_locked_keyring_is_never_asked_and_never_makes_a_key() {
        use crate::secret_service::{Gate, State};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("db-key");
        let key = Key::generate().unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let call = |a: Answer| {
            let n = asked.clone();
            move || {
                n.fetch_add(1, Ordering::SeqCst);
                a
            }
        };
        let gate = Gate::new();
        for state in [State::Locked, State::NoAnswer] {
            let f = read_gated(
                &gate,
                || state.clone(),
                false,
                &file,
                call(Answer::Done(key.hex())),
            );
            assert!(matches!(f, Found::Unavailable(_)), "{state:?}: {f:?}");
            let w = write_gated(
                &gate,
                || state.clone(),
                false,
                &key,
                &file,
                WAIT,
                call(Answer::NoEntry),
            );
            let e = format!("{:#}", w.unwrap_err());
            assert!(e.contains("ply store unlock"), "{e}");
            assert!(!file.exists(), "{state:?}: a key file was written");
        }
        let f = read_gated(&gate, || State::Locked, false, &file, call(Answer::NoEntry));
        assert!(
            matches!(&f, Found::Unavailable(w) if w.contains("locked")),
            "{f:?}"
        );
        assert_eq!(asked.load(Ordering::SeqCst), 0, "the keyring was asked");

        // No default keyring: not asked (making one is a dialog); as with
        // no Secret Service, a new key goes to the 0600 file and is read
        // back from it.
        let f = read_gated(
            &gate,
            || State::NoKeyring,
            false,
            &file,
            call(Answer::NoEntry),
        );
        assert!(matches!(f, Found::Missing), "{f:?}");
        write_gated(
            &gate,
            || State::NoKeyring,
            false,
            &key,
            &file,
            WAIT,
            call(Answer::Done(String::new())),
        )
        .unwrap();
        let f = read_gated(
            &gate,
            || State::NoKeyring,
            false,
            &file,
            call(Answer::NoEntry),
        );
        assert!(matches!(f, Found::Key(ref k) if k == &key), "{f:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 0, "the keyring was asked");
        std::fs::remove_file(&file).unwrap();

        // A key file from a box without a Secret Service is read instead.
        ply_config::private::write(&file, key.hex()).unwrap();
        let f = read_gated(&gate, || State::Locked, false, &file, call(Answer::NoEntry));
        assert!(matches!(f, Found::Key(ref k) if k == &key), "{f:?}");
        std::fs::remove_file(&file).unwrap();

        // Unlocked: asked, as before.
        let f = read_gated(
            &gate,
            || State::Unlocked,
            false,
            &file,
            call(Answer::NoEntry),
        );
        assert!(matches!(f, Found::Missing), "{f:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        // One failed call closes the gate: nothing more is asked.
        let f = read_gated(
            &gate,
            || State::Unlocked,
            false,
            &file,
            call(Answer::Failed("dismissed".into())),
        );
        assert!(matches!(f, Found::Missing), "{f:?}");
        let f = read_gated(
            &gate,
            || State::Unlocked,
            false,
            &file,
            call(Answer::Done(key.hex())),
        );
        assert!(matches!(f, Found::Unavailable(_)), "{f:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 2, "asked after a failure");

        // `ply store unlock` asks on purpose, and its answer reopens it.
        let f = read_gated(
            &gate,
            || State::Locked,
            true,
            &file,
            call(Answer::Done(key.hex())),
        );
        assert!(matches!(f, Found::Key(ref k) if k == &key), "{f:?}");
        let f = read_gated(
            &gate,
            || State::Unlocked,
            false,
            &file,
            call(Answer::Done(key.hex())),
        );
        assert!(matches!(f, Found::Key(_)), "{f:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 4);

        // `ply store unlock`'s write asks even with no default keyring
        // (the dialog that makes one), and only it does.
        write_gated(
            &Gate::new(),
            || State::NoKeyring,
            true,
            &key,
            &file,
            WAIT,
            call(Answer::Done(String::new())),
        )
        .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 5);
        assert!(!file.exists(), "kept in the keyring, not a file");
    }

    /// No Secret Service at all: the start read fails at once, and the
    /// write of the new key that follows still runs (and fails), so the key
    /// goes to the 0600 file as it always did. Found by the Linux run: a
    /// gate closed by that first failure refused the write.
    #[test]
    fn with_no_secret_service_a_new_key_still_goes_to_the_file() {
        use crate::secret_service::{Gate, State};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("db-key");
        let key = Key::generate().unwrap();
        let gate = Gate::new();
        let none = || State::NoService("not provided by any .service files".into());
        let f = read_gated(&gate, none, false, &file, || {
            Answer::Failed("no D-Bus".into())
        });
        assert!(matches!(f, Found::Missing), "{f:?}");
        write_gated(&gate, none, false, &key, &file, WAIT, || {
            Answer::Failed("no D-Bus".into())
        })
        .unwrap();
        let f = read_gated(&gate, none, false, &file, || {
            Answer::Failed("no D-Bus".into())
        });
        assert!(matches!(f, Found::Key(ref k) if k == &key), "{f:?}");
    }

    /// `ply store unlock` (or the palette's `unlock`) with the keyring's
    /// prompt dismissed: the keyring is there and said no. That is "locked,
    /// and why", not "no key, run recover", and a write it refuses leaves
    /// no 0600 file behind: the key belongs in the keyring.
    #[test]
    fn a_dismissed_prompt_is_a_no_not_a_missing_key_nor_a_key_file() {
        use crate::secret_service::{Gate, State};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("db-key");
        let key = Key::generate().unwrap();
        let dismissed = || Answer::Refused("the prompt was dismissed".into());
        let f = read_gated(&Gate::new(), || State::Locked, true, &file, dismissed);
        assert!(
            matches!(&f, Found::Unavailable(w) if w.contains("didn't give the key") && w.contains("dismissed")),
            "{f:?}"
        );
        let w = write_gated(
            &Gate::new(),
            || State::Locked,
            true,
            &key,
            &file,
            WAIT,
            dismissed,
        );
        let e = format!("{:#}", w.unwrap_err());
        assert!(e.contains("didn't take the key"), "{e}");
        assert!(!file.exists(), "a refused write left a key file");
        // A key file from a box without a Secret Service is still read.
        ply_config::private::write(&file, key.hex()).unwrap();
        let f = read_gated(&Gate::new(), || State::Locked, true, &file, dismissed);
        assert!(matches!(f, Found::Key(ref k) if k == &key), "{f:?}");
    }

    const WAIT: Duration = Duration::from_secs(5);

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
