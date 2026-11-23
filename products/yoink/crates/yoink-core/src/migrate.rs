//! From a Yoink 1.x vault (`vault.yoink`, one Argon2id + XChaCha20-Poly1305
//! blob under the master password) to 2.0.0's `vault.db` + `vault.key`.
//! Upgrades never disrupt:
//!
//! 1. the master password decrypts `vault.yoink` (a wrong one changes
//!    nothing);
//! 2. the key is the keystore's when it holds one, else a new one kept
//!    there (and read back); with no keystore at all it stays in memory and
//!    the password unlocks it each run;
//! 3. `vault.db.migrating` gets every entry and the settings, and
//!    `vault.key.migrating` the key wrapped with the same password, at the
//!    old vault's Argon2id costs or [`KdfParams::DEFAULT`], whichever is
//!    stronger: the old master password becomes the transfer password;
//! 4. both are read back from disk, the database with the key as the
//!    keystore gives it back and `vault.key` with the password, and every
//!    entry and setting is compared field by field;
//! 5. only then are they renamed into place and `vault.yoink` renamed to
//!    `vault.yoink.pre-2.0.0` (kept, as is `vault.yoink.bak`).
//!
//! Any failure removes what this run made, so `vault.yoink` stays the vault.
//! Run again after a success there is nothing to do; after a stop between
//! the swap and the rename it finishes once `vault.db` matches.

use crate::crypto::{self, KdfParams};
use crate::key::{self, Found, Key, Keyring};
use crate::model::{Entry, Vault};
use crate::storage::MemoryStorage;
use crate::store::Store;
use crate::{Error, Result, fsutil, vault};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What the 1.x vault is renamed to once it has been migrated.
pub const KEPT_SUFFIX: &str = ".pre-2.0.0";
/// The one failure point a test can ask for (debug builds): after both
/// files are in place, before the old one is renamed.
pub const FAIL_AFTER_DB: &str = "after-db";

/// What to migrate, and where to.
pub struct Plan<'a> {
    /// The 1.x vault.
    pub source: PathBuf,
    /// The 2.0 database to make.
    pub db: PathBuf,
    /// `vault.key`, beside it.
    pub key_file: PathBuf,
    pub keyring: &'a Keyring,
    /// Tests only: fail on purpose at this point ([`FAIL_AFTER_DB`]).
    pub fail_at: Option<&'a str>,
}

/// What a run did.
#[derive(Debug)]
pub struct Migrated {
    pub entries: usize,
    /// Where the 1.x vault is now.
    pub kept: PathBuf,
    /// True when the key could not be kept in a keystore (none here).
    pub memory_only: bool,
    /// True when an earlier run had made `vault.db` already and this one
    /// only checked it and renamed the old file.
    pub finished_earlier_run: bool,
}

pub fn run(plan: &Plan<'_>, password: &[u8]) -> Result<Migrated> {
    let blob = std::fs::read(&plan.source)
        .map_err(|e| Error::Missing(format!("no 1.x vault at {}: {e}", plan.source.display())))?;
    let old = vault::load(&MemoryStorage::with_bytes(blob.clone()), password)?;
    let params = KdfParams::DEFAULT.max(crypto::params_of(crypto::MAGIC, &blob)?);

    if plan.db.exists() {
        return finish_earlier(plan, password, &old);
    }

    let (k, memory_only) = match plan.keyring.read(true) {
        Found::Key(k) => (k, false),
        Found::Missing => {
            let k = Key::generate();
            plan.keyring.write(&k)?;
            (k, false)
        }
        Found::Unavailable(_) => (Key::generate(), true),
        Found::Refused(r) => return Err(Error::Locked(r.to_string())),
    };

    let tmp_db = fsutil::with_suffix(&plan.db, ".migrating");
    let tmp_key = fsutil::with_suffix(&plan.key_file, ".migrating");
    fsutil::remove_db_files(&tmp_db);
    let _ = std::fs::remove_file(&tmp_key);
    let mut placed = false;
    let mut kept = None;
    let made = (|| -> Result<()> {
        let mut s = Store::create(&tmp_db, &k)?;
        s.replace_all(&old)?;
        s.checkpoint()?;
        drop(s);
        fsutil::write_private(&tmp_key, &key::wrap(&k, password, params)?)?;

        // Read everything back from where it is kept, not from memory.
        let back = if memory_only {
            k.clone()
        } else {
            match plan.keyring.read(true) {
                Found::Key(b) if b == k => b,
                _ => {
                    return Err(Error::Msg(
                        "the keystore did not give back the vault key".into(),
                    ));
                }
            }
        };
        if key::unwrap(&std::fs::read(&tmp_key)?, password)? != k {
            return Err(Error::Msg("vault.key does not hold the vault key".into()));
        }
        let check = Store::open(&tmp_db, &back)?;
        compare(&old, &check.load_vault()?)?;
        drop(check);

        std::fs::rename(&tmp_key, &plan.key_file)?;
        std::fs::rename(&tmp_db, &plan.db)?;
        placed = true;
        fsutil::sync_dir(&plan.db);
        if plan.fail_at == Some(FAIL_AFTER_DB) {
            return Err(Error::Msg(format!(
                "failing on purpose after writing vault.db ({FAIL_AFTER_DB})"
            )));
        }
        kept = Some(retire(&plan.source)?);
        Ok(())
    })();
    if let Err(e) = made {
        fsutil::remove_db_files(&tmp_db);
        let _ = std::fs::remove_file(&tmp_key);
        if placed {
            fsutil::remove_db_files(&plan.db);
            let _ = std::fs::remove_file(&plan.key_file);
        }
        return Err(e);
    }
    Ok(Migrated {
        entries: old.entries.len(),
        kept: kept.expect("set on success"),
        memory_only,
        finished_earlier_run: false,
    })
}

/// `vault.db` is there already next to a 1.x vault: an earlier run
/// stopped between the swap and the rename. Finish only when it opens and
/// holds exactly the old vault.
fn finish_earlier(plan: &Plan<'_>, password: &[u8], old: &Vault) -> Result<Migrated> {
    let k = match plan.keyring.read(true) {
        Found::Key(k) => k,
        _ => key::unwrap(&std::fs::read(&plan.key_file)?, password)?,
    };
    let s = Store::open(&plan.db, &k).map_err(|_| {
        Error::Msg(format!(
            "both {} and {} exist and the new one does not open; nothing was changed (move vault.db aside and run yoink migrate again)",
            plan.source.display(),
            plan.db.display()
        ))
    })?;
    compare(old, &s.load_vault()?)?;
    drop(s);
    let kept = retire(&plan.source)?;
    Ok(Migrated {
        entries: old.entries.len(),
        kept,
        memory_only: false,
        finished_earlier_run: true,
    })
}

/// Rename the 1.x vault to `<name>.pre-2.0.0` (`.1`, `.2` … when taken).
fn retire(source: &Path) -> Result<PathBuf> {
    let mut to = fsutil::with_suffix(source, KEPT_SUFFIX);
    let mut n = 1;
    while to.exists() {
        to = fsutil::with_suffix(source, &format!("{KEPT_SUFFIX}.{n}"));
        n += 1;
    }
    std::fs::rename(source, &to)?;
    fsutil::sync_dir(&to);
    Ok(to)
}

/// Every entry and setting of `old` in `new`, field by field. The error
/// names the entry's title and the fields, never a value.
pub fn compare(old: &Vault, new: &Vault) -> Result<()> {
    if old.settings != new.settings {
        return Err(Error::Msg(
            "migration check: the settings differ; nothing was changed".into(),
        ));
    }
    if old.entries.len() != new.entries.len() {
        return Err(Error::Msg(format!(
            "migration check: {} entries in the old vault, {} in the new; nothing was changed",
            old.entries.len(),
            new.entries.len()
        )));
    }
    let by_id: HashMap<_, &Entry> = new.entries.iter().map(|e| (e.id, e)).collect();
    for e in &old.entries {
        let Some(n) = by_id.get(&e.id) else {
            return Err(Error::Msg(format!(
                "migration check: \"{}\" is missing from the new vault; nothing was changed",
                e.title
            )));
        };
        let fields = differing_fields(e, n);
        if !fields.is_empty() {
            return Err(Error::Msg(format!(
                "migration check: \"{}\" differs in {}; nothing was changed",
                e.title,
                fields.join(", ")
            )));
        }
    }
    Ok(())
}

fn differing_fields(a: &Entry, b: &Entry) -> Vec<&'static str> {
    let mut v = Vec::new();
    let mut f = |same: bool, name| {
        if !same {
            v.push(name)
        }
    };
    f(a.category == b.category, "category");
    f(a.title == b.title, "title");
    f(a.username == b.username, "username");
    f(a.password == b.password, "password");
    f(a.url == b.url, "url");
    f(a.notes == b.notes, "notes");
    f(a.card == b.card, "card");
    f(a.created_at == b.created_at, "created_at");
    f(a.updated_at == b.updated_at, "updated_at");
    f(a.tags == b.tags, "tags");
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::Keystore;
    use crate::model::{CardFields, Category};

    const PW: &[u8] = b"fixture-password-1";

    /// The vault the 1.2.0 fixture holds (tests/fixtures/README.md).
    fn fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vault-1.2.0.yoink")
    }

    struct Scratch {
        _t: tempfile::TempDir,
        dir: PathBuf,
        ring: Keyring,
    }

    fn scratch() -> Scratch {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("yoink");
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(t.path().join("keystore")).unwrap();
        let ring = Keyring {
            store: Keystore::TestDir(t.path().join("keystore")),
            account: "db-key-0123456789ab".into(),
        };
        std::fs::copy(fixture_path(), dir.join("vault.yoink")).unwrap();
        Scratch { _t: t, dir, ring }
    }

    fn plan<'a>(s: &'a Scratch, fail_at: Option<&'a str>) -> Plan<'a> {
        Plan {
            source: s.dir.join("vault.yoink"),
            db: s.dir.join("vault.db"),
            key_file: s.dir.join("vault.key"),
            keyring: &s.ring,
            fail_at,
        }
    }

    fn old_vault() -> Vault {
        let blob = std::fs::read(fixture_path()).unwrap();
        vault::load(&MemoryStorage::with_bytes(blob), PW).unwrap()
    }

    #[test]
    fn the_1_2_0_fixture_migrates_and_every_field_matches() {
        let s = scratch();
        let p = plan(&s, None);
        let m = run(&p, PW).unwrap();
        assert_eq!(m.entries, 3);
        assert!(!m.memory_only && !m.finished_earlier_run);
        assert_eq!(m.kept, s.dir.join("vault.yoink.pre-2.0.0"));
        assert!(!s.dir.join("vault.yoink").exists());
        assert_eq!(
            std::fs::read(&m.kept).unwrap(),
            std::fs::read(fixture_path()).unwrap(),
            "the old vault is kept byte for byte"
        );
        let Found::Key(k) = s.ring.read(false) else {
            panic!("the key is in the keystore")
        };
        let back = Store::open(&p.db, &k).unwrap().load_vault().unwrap();
        let old = old_vault();
        assert_eq!(back.entries, old.entries, "field by field");
        assert_eq!(back.settings, old.settings);
        // The literal values the fixture was made with.
        let by = |t: &str| back.entries.iter().find(|e| e.title == t).unwrap().clone();
        let gh = by("github");
        assert_eq!(gh.category, Category::Login);
        assert_eq!(gh.username.as_deref(), Some("pat"));
        assert_eq!(gh.password, "s3cret-test");
        assert_eq!(gh.url.as_deref(), Some("https://github.com"));
        assert_eq!(gh.tags, vec!["work".to_string(), "code".to_string()]);
        let card = by("amex");
        assert_eq!(
            card.card,
            Some(CardFields {
                holder: Some("Pat Example".into()),
                number: Some("3782 822463 10005".into()),
                expiry: Some("12/29".into()),
                cvv: Some("1234".into()),
            })
        );
        let note = by("wifi");
        assert_eq!(note.category, Category::SecureNote);
        assert_eq!(note.notes.as_deref(), Some("home: hunter2"));
        assert_eq!(note.tags, vec!["home".to_string()]);
        // The old master password is the transfer password now, at the
        // old vault's costs or stronger.
        let wrapped = std::fs::read(&p.key_file).unwrap();
        assert_eq!(key::unwrap(&wrapped, PW).unwrap(), k);
        let params = key::wrap_params(&wrapped).unwrap();
        assert_eq!(params, KdfParams::DEFAULT.max(params));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [&p.db, &p.key_file] {
                let m = std::fs::metadata(f).unwrap().permissions().mode() & 0o777;
                assert_eq!(m, 0o600, "{}", f.display());
            }
        }
        // No temp file is left.
        assert!(!fsutil::with_suffix(&p.db, ".migrating").exists());
        assert!(!fsutil::with_suffix(&p.key_file, ".migrating").exists());
    }

    #[test]
    fn a_wrong_password_changes_nothing() {
        let s = scratch();
        let p = plan(&s, None);
        assert!(matches!(
            run(&p, b"wrong-password"),
            Err(Error::BadPassword)
        ));
        assert_eq!(
            std::fs::read(&p.source).unwrap(),
            std::fs::read(fixture_path()).unwrap()
        );
        assert!(!p.db.exists() && !p.key_file.exists());
        assert!(matches!(s.ring.read(false), Found::Missing), "no key made");
        let names: Vec<_> = std::fs::read_dir(&s.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("vault.yoink")]);
    }

    #[test]
    fn a_failure_after_writing_vault_db_leaves_vault_yoink_in_use() {
        let s = scratch();
        let p = plan(&s, Some(FAIL_AFTER_DB));
        let e = run(&p, PW).unwrap_err().to_string();
        assert!(e.contains("on purpose"), "{e}");
        assert!(p.source.exists(), "vault.yoink is still the vault");
        assert_eq!(
            std::fs::read(&p.source).unwrap(),
            std::fs::read(fixture_path()).unwrap()
        );
        assert!(!p.db.exists(), "the new database is gone again");
        assert!(!p.key_file.exists());
        assert!(!s.dir.join("vault.yoink.pre-2.0.0").exists());
        // And a second, clean run migrates.
        let m = run(&plan(&s, None), PW).unwrap();
        assert_eq!(m.entries, 3);
    }

    #[test]
    fn running_it_again_does_nothing_and_a_stopped_run_is_finished() {
        let s = scratch();
        run(&plan(&s, None), PW).unwrap();
        // Again: no 1.x vault, nothing to do (the caller says so).
        let again = run(&plan(&s, None), PW);
        assert!(matches!(again, Err(Error::Missing(_))));
        assert!(s.dir.join("vault.db").exists());

        // A run that stopped after the swap: the old file is back beside
        // the new one. Finishing checks vault.db and renames.
        std::fs::copy(fixture_path(), s.dir.join("vault.yoink")).unwrap();
        let m = run(&plan(&s, None), PW).unwrap();
        assert!(m.finished_earlier_run);
        assert_eq!(m.kept, s.dir.join("vault.yoink.pre-2.0.0.1"));
        assert!(
            s.dir.join("vault.yoink.pre-2.0.0").exists(),
            "the first kept copy stays"
        );
    }

    #[test]
    fn with_no_keystore_the_key_stays_in_memory_and_the_password_unlocks_it() {
        let mut s = scratch();
        s.ring.store = Keystore::TestNone;
        let p = plan(&s, None);
        let m = run(&p, PW).unwrap();
        assert!(m.memory_only);
        let k = key::unwrap(&std::fs::read(&p.key_file).unwrap(), PW).unwrap();
        assert_eq!(Store::open(&p.db, &k).unwrap().count().unwrap(), 3);
    }

    #[test]
    fn a_refusing_keystore_changes_nothing() {
        let mut s = scratch();
        s.ring.store = Keystore::TestRefuse;
        let p = plan(&s, None);
        assert!(matches!(run(&p, PW), Err(Error::Locked(_))));
        assert!(p.source.exists() && !p.db.exists() && !p.key_file.exists());
    }

    #[test]
    fn compare_names_the_field_never_the_value() {
        let old = old_vault();
        let mut new = old.clone();
        new.entries[0].password = "something-else".into();
        let e = compare(&old, &new).unwrap_err().to_string();
        assert!(e.contains("password"), "{e}");
        assert!(
            !e.contains("something-else") && !e.contains("s3cret-test"),
            "{e}"
        );
        let mut fewer = old.clone();
        fewer.entries.pop();
        assert!(compare(&old, &fewer).is_err());
    }
}
