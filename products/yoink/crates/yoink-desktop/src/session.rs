//! An open vault and how its key was had: from this machine's keystore
//! (day to day, nothing typed), or from `vault.key` with the transfer
//! password (no keystore here: an SSH session, a Linux box without a
//! Secret Service), the key then kept in memory only.
//!
//! A background call (a `--json` call, or one with no terminal on stdin:
//! Pluck's) never shows a Keychain dialog and never asks for a password;
//! when the key is not to be had it fails with exit 3 and the line that
//! names what to run. `--password-stdin` lets a script hand over the
//! transfer password instead.

use crate::storage::Layout;
use std::sync::atomic::{AtomicBool, Ordering};
use yoink_core::key::{self, Found, Key, Refused};
use yoink_core::store::Store;
use yoink_core::{Error, Result, fsutil, recovery};
use zeroize::Zeroizing;

/// Set by the TUI: nothing may reach the terminal while it owns it.
static QUIET: AtomicBool = AtomicBool::new(false);

pub fn set_quiet() {
    QUIET.store(true, Ordering::Relaxed);
}

/// A line for the person at the terminal (stderr), unless the TUI is up.
pub fn announce(line: &str) {
    if !QUIET.load(Ordering::Relaxed) {
        eprintln!("{line}");
    }
}

/// Where the key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Keystore,
    /// The transfer password unwrapped `vault.key`; the key is in memory
    /// only.
    Password,
}

pub struct Session {
    pub store: Store,
    pub key: Key,
    pub via: Via,
}

/// What the caller may do to get the key.
#[derive(Debug, Clone, Copy)]
pub struct Access {
    /// Someone is at a terminal: the Keychain may ask, and so may we.
    pub interactive: bool,
    /// The transfer password may be read from one stdin line.
    pub password_stdin: bool,
}

/// Why the keystore did not open the vault.
#[derive(Debug)]
pub enum NoKey {
    Missing,
    /// The keystore's key does not open this vault.
    WrongKey,
    Refused(Refused),
    Unavailable(String),
    Failed(Error),
}

impl NoKey {
    /// The one line for this, naming what to run.
    pub fn line(&self, layout: &Layout) -> String {
        let acct = &layout.keyring.account;
        let noun = layout.keyring.store.noun();
        match self {
            NoKey::Missing => format!(
                "this machine's {noun} has no key for the vault (account {acct}); run in a terminal: yoink store unlock (asks the transfer password once), or yoink store recover"
            ),
            NoKey::WrongKey => format!(
                "the key in this machine's {noun} does not open the vault (account {acct}); run in a terminal: yoink store unlock (asks the transfer password once), or yoink store recover"
            ),
            NoKey::Refused(r) => r.to_string(),
            NoKey::Unavailable(why) => format!(
                "no keystore to read the vault key from ({why}), and no terminal to ask the transfer password; run yoink in a terminal, or pass --password-stdin"
            ),
            NoKey::Failed(e) => e.to_string(),
        }
    }
}

/// Open the vault at `layout` with `key`: [`Error::WrongKey`] when it does
/// not fit. Then the folder is tightened (0700 / 0600) and the recovery
/// copy sealed when it is missing or stale.
pub fn open_with(layout: &Layout, key: Key, via: Via) -> Result<Session> {
    // A replica's copy only ever opens read-only: nothing here can write
    // it, and a pull can rename a newer copy over it at any time.
    let store = if layout.replica_of().is_some() {
        Store::open_read_only(&layout.db, &key)?
    } else {
        Store::open(&layout.db, &key)?
    };
    after_open(layout, &key);
    Ok(Session { store, key, via })
}

/// The key from this machine's keystore, and the vault opened with it.
pub fn from_keystore(layout: &Layout, interactive: bool) -> std::result::Result<Session, NoKey> {
    match layout.keyring.read(interactive) {
        Found::Key(k) => match open_with(layout, k, Via::Keystore) {
            Ok(s) => Ok(s),
            Err(Error::WrongKey) => Err(NoKey::WrongKey),
            Err(e) => Err(NoKey::Failed(e)),
        },
        Found::Missing => Err(NoKey::Missing),
        Found::Refused(r) => Err(NoKey::Refused(r)),
        Found::Unavailable(w) => Err(NoKey::Unavailable(w)),
    }
}

/// The key from `vault.key` with the transfer password.
pub fn key_from_password(layout: &Layout, password: &str) -> Result<Key> {
    let blob = std::fs::read(&layout.key_file).map_err(|_| {
        Error::Missing(format!(
            "no {} beside the vault: the transfer password has nothing to open",
            layout.key_file.display()
        ))
    })?;
    key::unwrap(&blob, password.as_bytes()).map_err(|e| match e {
        Error::BadPassword => Error::Msg("wrong transfer password".into()),
        e => e,
    })
}

/// The vault, opened as `access` allows. `ask` asks for the transfer
/// password (a terminal prompt, or one stdin line).
pub fn open(
    layout: &Layout,
    access: Access,
    ask: &mut dyn FnMut(&str) -> Result<Zeroizing<String>>,
) -> Result<Session> {
    layout.require_vault()?;
    let why = match from_keystore(layout, access.interactive) {
        Ok(s) => return Ok(s),
        Err(NoKey::Failed(e)) => return Err(e),
        Err(why) => why,
    };
    let may_ask = access.interactive || access.password_stdin;
    match &why {
        NoKey::Refused(_) | NoKey::Unavailable(_) if may_ask && layout.key_file.exists() => {
            if access.interactive {
                announce(&format!(
                    "yoink: {}; asking for the transfer password instead (the key stays in memory)",
                    match &why {
                        NoKey::Unavailable(w) => format!("no keystore here ({w})"),
                        other => other.line(layout),
                    }
                ));
            }
            let pw = ask("Transfer password: ")?;
            let k = key_from_password(layout, &pw)?;
            open_with(layout, k, Via::Password).map_err(|e| match e {
                Error::WrongKey => Error::Msg(
                    "vault.key does not hold this vault's key (were vault.db and vault.key copied together?)".into(),
                ),
                e => e,
            })
        }
        NoKey::Refused(_) | NoKey::Unavailable(_) if may_ask => Err(Error::Locked(format!(
            "{}; and there is no {} to unwrap with the transfer password (copy it beside vault.db), or run: yoink store recover",
            why.line(layout).split("; ").next().unwrap_or_default(),
            layout.key_file.display()
        ))),
        _ => Err(Error::Locked(why.line(layout))),
    }
}

/// After an open: the data folder 0700 with its files 0600 (what 1.x left
/// at 0755 / 0644 included), and the recovery copy sealed when needed.
pub fn after_open(layout: &Layout, key: &Key) {
    let _ = fsutil::harden(&layout.dir);
    let store_dir = layout.store_dir();
    if store_dir != layout.dir {
        // An in-place vault: only its own files, never the folder's others.
        for f in [&layout.db, &layout.key_file] {
            if f.exists() {
                let _ = fsutil::set_mode(f, 0o600);
            }
        }
    }
    match recovery::reseal_if_needed(&store_dir, key) {
        Ok(Some(r)) => announce(&format!("recovery: key sealed to {r}")),
        Ok(None) => {}
        Err(e) => announce(&format!("recovery: the key was not sealed: {e}")),
    }
}
