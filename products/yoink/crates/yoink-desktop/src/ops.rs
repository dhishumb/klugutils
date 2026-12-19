//! What the CLI and the TUI both do to a vault: make one, adopt one from
//! another machine, migrate a 1.x one, let this build read the key, change
//! the transfer password, and report.

use crate::session::{self, NoKey, Session, Via, announce};
use crate::storage::{Layout, State};
use std::path::{Path, PathBuf};
use yoink_core::crypto::KdfParams;
use yoink_core::key::{self, Found, Key, Keystore, MIN_PASSWORD_LEN};
use yoink_core::migrate::{self, Migrated};
use yoink_core::store::{self, Store};
use yoink_core::{Error, Result, fsutil, recovery};
use zeroize::Zeroizing;

/// The prompts for a 1.x vault's master password: the CLI's, the TUI's
/// title, and the scripts' expect patterns use these words.
pub const MASTER_PROMPT: &str = "Master password (Yoink 1.x): ";
pub const CONFIRM_MASTER_PROMPT: &str = "Confirm the master password: ";
/// What a confirmation that differs says (CLI and TUI).
pub const DIFFER: &str = "the two passwords differ; nothing was changed";

/// The 1.x master password for a migration. With `confirm` (a person at a
/// terminal) it is asked twice, and two different answers stop here, exit
/// 2, before anything is decrypted or written; otherwise (`--password-stdin`,
/// no terminal) once.
pub fn ask_master(
    ask: &mut dyn FnMut(&str) -> Result<Zeroizing<String>>,
    confirm: bool,
) -> Result<Zeroizing<String>> {
    let pw = ask(MASTER_PROMPT)?;
    if confirm && *ask(CONFIRM_MASTER_PROMPT)? != *pw {
        return Err(Error::Usage(DIFFER.into()));
    }
    Ok(pw)
}

/// A transfer password long enough to use.
pub fn check_new_password(pw: &str) -> Result<()> {
    if pw.chars().count() < MIN_PASSWORD_LEN {
        return Err(Error::Usage(format!(
            "the transfer password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

/// `init` on a replica: refused, naming `replica leave`.
pub fn refuse_init_on_replica(layout: &Layout) -> Result<()> {
    match layout.replica_of() {
        Some(host) => Err(Error::Usage(format!(
            "init refused: this machine is a replica of {host}; to make a vault of its own, run yoink replica leave first"
        ))),
        None => Ok(()),
    }
}

/// A new, empty vault: a new key kept in this machine's keystore (read
/// back), `vault.db`, and `vault.key` wrapped with `password`.
pub fn init(layout: &Layout, password: &str) -> Result<Session> {
    refuse_init_on_replica(layout)?;
    match layout.state() {
        State::Ready => {
            return Err(Error::Msg(format!(
                "a vault exists already at {}",
                layout.db.display()
            )));
        }
        State::Legacy(p) => {
            return Err(Error::Msg(format!(
                "a Yoink 1.x vault is at {}; run yoink migrate instead",
                p.display()
            )));
        }
        State::Empty => {}
    }
    check_new_password(password)?;
    fsutil::private_dir(&layout.store_dir())?;
    fsutil::private_dir(&layout.dir)?;
    // Every option, commented with its default, for the owner to find
    // (`[serve] devices` on the master); an existing file is left alone.
    crate::config::AppConfig::write_template_if_missing(&layout.dir)?;
    let k = layout.keyring.fixed_key().unwrap_or_else(Key::generate);
    let via = match layout.keyring.write(&k) {
        Ok(()) => Via::Keystore,
        // Asked once: whether there is a keystore at all is decided
        // without asking it again (`no_keystore_here`).
        Err(Error::Locked(why)) if layout.keyring.no_keystore_here() => {
            announce(&format!(
                "yoink: the vault key is not kept in a keystore here ({why}); the transfer \
                 password unlocks the vault each run"
            ));
            Via::Password
        }
        Err(e) => return Err(e),
    };
    let made = (|| {
        drop(Store::create(&layout.db, &k)?);
        fsutil::write_private(
            &layout.key_file,
            &key::wrap(&k, password.as_bytes(), KdfParams::DEFAULT)?,
        )
    })();
    if let Err(e) = made {
        fsutil::remove_db_files(&layout.db);
        let _ = std::fs::remove_file(&layout.key_file);
        return Err(e);
    }
    session::open_with(layout, k, via)
}

/// `yoink adopt <vault.db>`: a vault from another machine, with its
/// `vault.key` beside it. The password unwraps the key, which must open
/// the vault; only then is anything written: the database (and
/// `vault.key`) copied into the data folder, or used where it is with
/// `in_place`, and the key kept in this machine's keystore.
pub fn adopt(layout: &Layout, src: &Path, in_place: bool, password: &str) -> Result<Session> {
    layout.refuse_if_replica("adopt")?;
    let src = std::fs::canonicalize(src)
        .map_err(|_| Error::Missing(format!("no file at {}", src.display())))?;
    match store::file_kind(&src)? {
        store::FileKind::Opaque => {}
        store::FileKind::LegacyVault => {
            return Err(Error::Usage(format!(
                "{} is a Yoink 1.x vault: copy it to {} and run yoink migrate",
                src.display(),
                layout.dir.join(crate::storage::LEGACY_FILE).display()
            )));
        }
        _ => {
            return Err(Error::Usage(format!(
                "{} is not a yoink vault (vault.db)",
                src.display()
            )));
        }
    }
    let src_key = src
        .parent()
        .map(|p| p.join(crate::storage::KEY_FILE))
        .unwrap_or_default();
    let wrapped = std::fs::read(&src_key).map_err(|_| {
        Error::Missing(format!(
            "no {} beside {}: copy vault.key with vault.db",
            src_key.display(),
            src.display()
        ))
    })?;
    let same = std::fs::canonicalize(&layout.db).ok().as_deref() == Some(src.as_path());
    if layout.db.exists() && !same {
        return Err(Error::Msg(format!(
            "this machine has a vault already at {}; nothing was changed",
            layout.db.display()
        )));
    }
    if layout.legacy().is_some() && !same {
        return Err(Error::Msg(
            "this machine still has a Yoink 1.x vault; run yoink migrate first, or move it aside"
                .into(),
        ));
    }
    let k = key::unwrap(&wrapped, password.as_bytes()).map_err(|e| match e {
        Error::BadPassword => Error::Msg("wrong transfer password; nothing was changed".into()),
        e => e,
    })?;
    {
        let s = Store::open(&src, &k).map_err(|e| match e {
            Error::WrongKey => Error::Msg(
                "that vault.key does not open that vault.db (were they copied together?); nothing was changed"
                    .into(),
            ),
            e => e,
        })?;
        s.checkpoint()?;
    }

    fsutil::private_dir(&layout.dir)?;
    let mut config = layout.config.clone();
    if in_place || same {
        config.db_path = (src != layout.dir.join(crate::storage::DB_FILE)).then(|| src.clone());
    } else {
        fsutil::private_dir(&layout.store_dir())?;
        let tmp = fsutil::with_suffix(&layout.db, ".adopting");
        fsutil::remove_db_files(&tmp);
        fsutil::copy_private(&src, &tmp)?;
        if let Err(e) = Store::open(&tmp, &k) {
            fsutil::remove_db_files(&tmp);
            return Err(e);
        }
        fsutil::write_private(&layout.key_file, &wrapped)?;
        std::fs::rename(&tmp, &layout.db)?;
        fsutil::sync_dir(&layout.db);
        config.db_path = None;
    }
    config.vault_path = None;
    config.save(&layout.dir)?;
    let layout = Layout {
        config: config.clone(),
        db: config
            .db_path
            .clone()
            .unwrap_or_else(|| layout.dir.join(crate::storage::DB_FILE)),
        key_file: if in_place || same {
            src_key.clone()
        } else {
            layout.key_file.clone()
        },
        ..layout.clone()
    };
    let via = keep_in_keystore(&layout, &k)?;
    session::open_with(&layout, k, via)
}

/// Keep `k` in the keystore when there is one; [`Via::Password`] when
/// there is none here.
pub fn keep_in_keystore(layout: &Layout, k: &Key) -> Result<Via> {
    match layout.keyring.write(k) {
        Ok(()) => Ok(Via::Keystore),
        // Asked once: whether there is a keystore at all is decided
        // without asking it again (`no_keystore_here`).
        Err(Error::Locked(why)) if layout.keyring.no_keystore_here() => {
            announce(&format!(
                "yoink: the vault key is not kept in a keystore here ({why}); the transfer \
                 password unlocks the vault each run"
            ));
            Ok(Via::Password)
        }
        Err(e) => Err(e),
    }
}

/// `yoink migrate`: the 1.x vault into `vault.db` + `vault.key` (see
/// `yoink_core::migrate`). A 1.x `vault_path` outside the data folder
/// migrates into the data folder and is dropped from `config.toml`; the
/// old file stays where it was, renamed.
pub fn migrate(layout: &Layout, password: &str, fail_at: Option<&str>) -> Result<Migrated> {
    layout.refuse_if_replica("migrate")?;
    let Some(source) = layout.legacy() else {
        return Err(Error::Missing(match layout.state() {
            State::Ready => format!(
                "nothing to migrate: the vault is Yoink 2's already ({})",
                layout.db.display()
            ),
            _ => format!(
                "nothing to migrate: no 1.x vault at {}",
                layout.dir.join(crate::storage::LEGACY_FILE).display()
            ),
        }));
    };
    fsutil::private_dir(&layout.dir)?;
    // A 1.x vault elsewhere comes into the data folder; so does one that
    // config.toml named in place.
    let db = layout.dir.join(crate::storage::DB_FILE);
    let key_file = layout.dir.join(crate::storage::KEY_FILE);
    let plan = migrate::Plan {
        source: source.clone(),
        db,
        key_file,
        keyring: &layout.keyring,
        fail_at,
    };
    let m = migrate::run(&plan, password.as_bytes())?;
    if layout.config.vault_path.is_some() || layout.config.db_path.is_some() {
        let mut c = layout.config.clone();
        c.vault_path = None;
        c.db_path = None;
        c.save(&layout.dir)?;
    }
    let _ = fsutil::harden(&layout.dir);
    if let Found::Key(k) = layout.keyring.read(true) {
        let _ = recovery::reseal_if_needed(&layout.dir, &k);
    }
    Ok(m)
}

/// What `store unlock` did.
pub enum Unlocked {
    /// No vault yet: nothing to unlock.
    NoVault,
    /// The keystore's key opens the vault (this build may read it).
    Already { entries: usize },
    /// The transfer password put the key into the keystore.
    Stored { entries: usize },
}

/// `yoink store unlock`: let this build read the vault key, in the
/// foreground (the Keychain may ask; answer "Always Allow"). A 1.x vault
/// is migrated first. When the keystore has no key (or a wrong one) the
/// transfer password unwraps `vault.key` and the key goes into it.
/// `confirm` asks the master password twice (see [`ask_master`]).
pub fn unlock(
    layout: &Layout,
    ask: &mut dyn FnMut(&str) -> Result<Zeroizing<String>>,
    confirm: bool,
    fail_at: Option<&str>,
) -> Result<Unlocked> {
    let mut layout = layout.clone();
    if let State::Legacy(p) = layout.state() {
        announce(&format!(
            "yoink: {} is a Yoink 1.x vault; migrating it first (the master password becomes the transfer password)",
            p.display()
        ));
        let pw = ask_master(ask, confirm)?;
        let m = migrate(&layout, &pw, fail_at)?;
        announce(&format!(
            "migrated: {} entries; the 1.x vault is kept as {}",
            m.entries,
            m.kept.display()
        ));
        layout = Layout::at_in(&klug_paths::System, layout.dir.clone())?;
    }
    if layout.state() == State::Empty {
        return Ok(Unlocked::NoVault);
    }
    match session::from_keystore(&layout, true) {
        Ok(s) => Ok(Unlocked::Already {
            entries: s.store.count()?,
        }),
        Err(NoKey::Missing | NoKey::WrongKey) => {
            if !layout.key_file.exists() {
                return Err(Error::Locked(format!(
                    "this machine's {} has no key that opens the vault, and there is no {} to unwrap; run: yoink store recover",
                    layout.keyring.store.noun(),
                    layout.key_file.display()
                )));
            }
            let pw = ask("Transfer password: ")?;
            let k = session::key_from_password(&layout, &pw)?;
            let s = session::open_with(&layout, k.clone(), Via::Password)?;
            layout.keyring.write(&k)?;
            Ok(Unlocked::Stored {
                entries: s.store.count()?,
            })
        }
        Err(NoKey::Unavailable(why)) => Err(Error::Locked(format!(
            "no keystore here to unlock ({why}); yoink asks for the transfer password each run instead"
        ))),
        Err(NoKey::Failed(e)) => Err(e),
        Err(r @ NoKey::Refused(_)) => Err(Error::Locked(r.line(&layout))),
    }
}

/// `yoink password change`: re-wrap the key under a new transfer
/// password; the database is unchanged. The current password must open
/// `vault.key`, and the key in it must open the vault.
pub fn change_password(layout: &Layout, current: &str, new: &str) -> Result<()> {
    layout.refuse_if_replica("password change")?;
    layout.require_vault()?;
    check_new_password(new)?;
    let blob = std::fs::read(&layout.key_file)
        .map_err(|_| Error::Missing(format!("no {} to re-wrap", layout.key_file.display())))?;
    let k = key::unwrap(&blob, current.as_bytes()).map_err(|e| match e {
        Error::BadPassword => Error::Msg("the current transfer password is wrong".into()),
        e => e,
    })?;
    drop(Store::open(&layout.db, &k).map_err(|e| match e {
        Error::WrongKey => Error::Msg("vault.key does not hold this vault's key".into()),
        e => e,
    })?);
    let params = KdfParams::DEFAULT.max(key::wrap_params(&blob)?);
    fsutil::write_private(&layout.key_file, &key::wrap(&k, new.as_bytes(), params)?)
}

/// `store status --json`, in the shape Ermine's and Issei's take:
/// `{store, exists, encrypted, service, account, keystore, key, error,
/// entries, key_file, legacy, data_dir, recovery, recipient, sealed_to,
/// blob}`, and the vault's two timeouts: `idle_lock_secs` and
/// `clipboard_clear_secs` in effect (at most 24 h), `…_set_secs` as set
/// (null without the key). `key` is `ok`, `none` (no vault), `missing`,
/// `mismatch`, `locked` (refused, or no keystore here) or `error`. Reads the key in
/// the background (no dialog) and asks for nothing.
pub fn status_json(layout: &Layout) -> serde_json::Value {
    let exists = layout.db.exists();
    let encrypted = exists && store::file_kind(&layout.db).ok() == Some(store::FileKind::Opaque);
    let (key_state, error, entries, cipher, settings) = if !exists {
        ("none", None, None, None, None)
    } else {
        match session::from_keystore(layout, false) {
            Ok(s) => (
                "ok",
                None,
                s.store.count().ok(),
                s.store.cipher_version(),
                s.store.settings().ok(),
            ),
            Err(why) => {
                let state = match why {
                    NoKey::Missing => "missing",
                    NoKey::WrongKey => "mismatch",
                    NoKey::Refused(_) | NoKey::Unavailable(_) => "locked",
                    NoKey::Failed(_) => "error",
                };
                (state, Some(why.line(layout)), None, None, None)
            }
        }
    };
    let mut v = serde_json::json!({
        "store": layout.db,
        "exists": exists,
        "encrypted": encrypted,
        "cipher": cipher,
        "service": key::SERVICE,
        "account": layout.keyring.account,
        "keystore": layout.keyring.store.kind(),
        "key": key_state,
        "error": error,
        "entries": entries,
        "key_file": layout.key_file.exists().then_some(&layout.key_file),
        "legacy": layout.legacy(),
        "data_dir": layout.dir,
        // The two timeouts in effect (at most 24 h), and as set.
        "idle_lock_secs": settings.as_ref().map(|s| s.idle_lock_effective_secs()),
        "idle_lock_set_secs": settings.as_ref().map(|s| s.idle_lock_secs),
        "clipboard_clear_secs": settings.as_ref().map(|s| s.clipboard_clear_effective_secs()),
        "clipboard_clear_set_secs": settings.as_ref().map(|s| s.clipboard_clear_secs),
    });
    let r = recovery::status(&layout.store_dir()).json();
    if let (Some(m), serde_json::Value::Object(r)) = (v.as_object_mut(), r) {
        m.extend(r);
    }
    // A replica: whose, and as of when (null on a vault of its own).
    if let (Some(m), serde_json::Value::Object(r)) =
        (v.as_object_mut(), crate::replica::status_json(layout))
    {
        m.extend(r);
    }
    v
}

/// `store where`: the paths and the account, one `name: value` a line, for
/// the installer. Reads no key.
pub fn where_lines(layout: &Layout) -> Vec<(String, String)> {
    let show = |p: Option<PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
    vec![
        ("dir".into(), layout.dir.display().to_string()),
        ("db".into(), layout.db.display().to_string()),
        ("key_file".into(), layout.key_file.display().to_string()),
        ("legacy".into(), show(layout.legacy())),
        ("account".into(), layout.keyring.account.clone()),
        ("keystore".into(), layout.keyring.store.kind().to_string()),
        (
            "state".into(),
            match layout.state() {
                State::Empty => "empty",
                State::Legacy(_) => "legacy",
                State::Ready => "ready",
            }
            .into(),
        ),
    ]
}

/// Whether this keystore is a debug build's stand-in.
pub fn is_test_keystore(layout: &Layout) -> bool {
    !matches!(layout.keyring.store, Keystore::Platform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// An `ask` that answers in turn and records the prompts.
    fn answers<'a>(
        given: &'a [&'a str],
        asked: &'a RefCell<Vec<String>>,
    ) -> impl FnMut(&str) -> Result<Zeroizing<String>> + 'a {
        move |p: &str| {
            let mut a = asked.borrow_mut();
            let n = a.len();
            a.push(p.to_string());
            Ok(Zeroizing::new(
                given.get(n).copied().unwrap_or("").to_string(),
            ))
        }
    }

    #[test]
    fn the_master_password_is_asked_twice_only_to_confirm() {
        let asked = RefCell::new(Vec::new());
        let pw = ask_master(&mut answers(&["one", "one"], &asked), true).unwrap();
        assert_eq!(*pw, "one");
        assert_eq!(*asked.borrow(), [MASTER_PROMPT, CONFIRM_MASTER_PROMPT]);

        let asked = RefCell::new(Vec::new());
        let e = ask_master(&mut answers(&["one", "two"], &asked), true).unwrap_err();
        assert_eq!(e.exit_code(), 2);
        assert_eq!(e.to_string(), DIFFER);

        let asked = RefCell::new(Vec::new());
        let pw = ask_master(&mut answers(&["one", "two"], &asked), false).unwrap();
        assert_eq!(*pw, "one");
        assert_eq!(*asked.borrow(), [MASTER_PROMPT], "once without a terminal");
    }

    /// A scratch data folder with the 1.2.0 fixture vault, on a scratch
    /// test keystore (never the login keychain).
    fn legacy_layout(root: &Path) -> Layout {
        let dir = root.join("data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("keystore")).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../yoink-core/tests/fixtures/vault-1.2.0.yoink"),
            dir.join(crate::storage::LEGACY_FILE),
        )
        .unwrap();
        let mut l = Layout::at_in(&klug_paths::System, dir).unwrap();
        l.keyring.store = Keystore::TestDir(root.join("keystore"));
        l
    }

    #[test]
    fn unlock_stops_before_migrating_when_the_two_answers_differ() {
        let root = tempfile::TempDir::new().unwrap();
        let l = legacy_layout(root.path());
        let before = std::fs::read(l.dir.join("vault.yoink")).unwrap();
        let asked = RefCell::new(Vec::new());
        let r = unlock(
            &l,
            &mut answers(&["fixture-password-1", "fixture-password-2"], &asked),
            true,
            None,
        );
        assert_eq!(r.err().map(|e| e.exit_code()), Some(2));
        assert_eq!(*asked.borrow(), [MASTER_PROMPT, CONFIRM_MASTER_PROMPT]);
        assert_eq!(std::fs::read(l.dir.join("vault.yoink")).unwrap(), before);
        let names: Vec<_> = std::fs::read_dir(&l.dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["vault.yoink"], "nothing written");
        assert!(
            std::fs::read_dir(root.path().join("keystore"))
                .unwrap()
                .next()
                .is_none()
        );

        // Without a terminal: one prompt, and a wrong answer is the
        // migration's own refusal (exit 1), still with nothing written.
        let asked = RefCell::new(Vec::new());
        let r = unlock(&l, &mut answers(&["wrong", "wrong"], &asked), false, None);
        assert_eq!(r.err().map(|e| e.exit_code()), Some(1));
        assert_eq!(*asked.borrow(), [MASTER_PROMPT]);
        assert_eq!(std::fs::read(l.dir.join("vault.yoink")).unwrap(), before);
    }
}
