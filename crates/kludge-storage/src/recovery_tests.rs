//! The recovery blob over temp dirs: a scratch age pair made in the test,
//! fake key providers per "Mac" (never the Keychain), recipient files
//! handed in by path (never `$HOME`).

use super::*;
use crate::key::tests::FakeKeys;
use crate::sqlite_store::SqliteStore;
use crate::traits::KvStore;
use age::secrecy::ExposeSecret;

fn tmp_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kludge-recov-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A scratch age pair: the recipient written to `<dir>/recovery.pub`, the
/// secret handed back.
fn pair(dir: &Path, name: &str) -> (PathBuf, String, String) {
    let id = age::x25519::Identity::generate();
    let recipient = id.to_public().to_string();
    let path = dir.join(name);
    std::fs::write(&path, format!("# a scratch recovery key\n{recipient}\n")).unwrap();
    (path, recipient, id.to_string().expose_secret().to_string())
}

/// A store at `db` under the key `mac` mints for it, with a few rows.
fn filled(db: &Path, mac: &FakeKeys) -> DbKey {
    let (k, _) = crate::encrypt_migration::prepare(db, mac, &|| None).unwrap();
    let s = SqliteStore::open_keyed(db, &k).unwrap();
    for i in 0..20u32 {
        s.put(
            "http/history",
            &u64::from(i).to_be_bytes(),
            b"{\"url\":\"https://x\"}",
        )
        .unwrap();
    }
    s.put("notes/meta", b"n1", b"Runbook").unwrap();
    k
}

fn rows(db: &Path, key: &DbKey) -> Vec<(String, usize)> {
    let s = SqliteStore::open_keyed(db, key).unwrap();
    let mut v: Vec<(String, usize)> = s
        .tables()
        .unwrap()
        .into_iter()
        .map(|t| {
            let n = s.len(&t).unwrap();
            (t, n)
        })
        .collect();
    v.sort();
    v
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_pinned_lines_are_verbatim() {
    assert_eq!(
        SEAL_NO_RECOVERY_KEY,
        "kludge: db seal: no recovery key (put its public half in ~/.config/dhishumb/recovery.pub)"
    );
    assert_eq!(
        RECOVER_NEEDS_SERVER_STOPPED,
        "kludge: db recover needs the server stopped; run: kludge server stop"
    );
    assert_eq!(
        no_sealed_key_line(Path::new("/d/db-key.age")),
        "kludge: db recover: no sealed key at /d/db-key.age"
    );
    assert_eq!(
        WRONG_SECRET,
        "kludge: db recover: that secret does not open db-key.age"
    );
    assert_eq!(
        SEALED_KEY_WRONG,
        "kludge: db recover: the sealed key does not open this store"
    );
    assert_eq!(
        NOT_AN_AGE_SECRET,
        "kludge: db recover: not an age secret key (AGE-SECRET-KEY-1...)"
    );
    assert_eq!(sealed_line("age1x"), "recovery: key sealed to age1x");
}

#[test]
fn seal_writes_the_blob_and_its_recipient_owner_only() {
    let d = tmp_dir("seal");
    let db = d.join("kludge.db");
    let mac = FakeKeys::default();
    let key = filled(&db, &mac);
    let (pubf, recipient, _) = pair(&d, "recovery.pub");
    assert_eq!(state(&db, Some(&pubf)).unwrap().status, Status::Stale);
    assert_eq!(
        ensure_sealed(&db, &key, Some(&pubf)).unwrap().as_deref(),
        Some(recipient.as_str())
    );
    let s = state(&db, Some(&pubf)).unwrap();
    assert_eq!(s.status, Status::Sealed);
    assert_eq!(s.sealed_to.as_deref(), Some(recipient.as_str()));
    assert_eq!(s.blob.as_deref(), Some(d.join(BLOB_NAME).as_path()));
    assert_eq!(
        std::fs::read_to_string(d.join(SIDECAR_NAME)).unwrap(),
        format!("{recipient}\n")
    );
    #[cfg(unix)]
    {
        assert_eq!(mode(&d.join(BLOB_NAME)), 0o600);
        assert_eq!(mode(&d.join(SIDECAR_NAME)), 0o600);
    }
    // The blob holds the key sealed, never in the clear.
    let blob = std::fs::read(d.join(BLOB_NAME)).unwrap();
    assert!(blob.starts_with(b"age-encryption.org/v1\n"));
    assert!(!blob.windows(32).any(|w| w == key.bytes()));
    assert!(!String::from_utf8_lossy(&blob).contains(key.hex().as_str()));
    // Nothing left over, nothing due again.
    let names: Vec<String> = std::fs::read_dir(&d)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(names.is_empty(), "{names:?}");
    assert_eq!(ensure_sealed(&db, &key, Some(&pubf)).unwrap(), None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_statuses_and_their_lines() {
    let d = tmp_dir("status");
    let db = d.join("kludge.db");
    let mac = FakeKeys::default();
    let key = filled(&db, &mac);
    // No recipient file, or none configured.
    let none = state(&db, Some(&d.join("missing.pub"))).unwrap();
    assert_eq!(none.status, Status::None);
    assert_eq!(none.line(), "recovery: not sealed (no recovery.pub)");
    assert_eq!(
        none.json(),
        serde_json::json!({"recovery": "none", "recipient": null, "sealed_to": null, "blob": null})
    );
    assert_eq!(state(&db, None).unwrap().status, Status::None);
    // Sealed to the current one.
    let (old_pub, old, _) = pair(&d, "old.pub");
    seal(&db, &key, &old).unwrap();
    let sealed = state(&db, Some(&old_pub)).unwrap();
    assert_eq!(sealed.line(), format!("recovery: sealed to {old}"));
    let blob = d.join(BLOB_NAME).display().to_string();
    assert_eq!(
        sealed.json(),
        serde_json::json!({"recovery": "sealed", "recipient": old, "sealed_to": old, "blob": blob})
    );
    // A new recipient: stale until resealed.
    let (new_pub, new, _) = pair(&d, "new.pub");
    let stale = state(&db, Some(&new_pub)).unwrap();
    assert_eq!(stale.status, Status::Stale);
    assert_eq!(
        stale.line(),
        format!("recovery: sealed to an old recipient ({old}); current is {new}")
    );
    assert_eq!(
        stale.json(),
        serde_json::json!({"recovery": "stale", "recipient": new, "sealed_to": old, "blob": blob})
    );
    // A blob with no recipient file is still reported, as none.
    let gone = state(&db, Some(&d.join("missing.pub"))).unwrap();
    assert_eq!(gone.status, Status::None);
    assert_eq!(gone.sealed_to.as_deref(), Some(old.as_str()));
    // A recipient file holding something else is an error, not a seal.
    std::fs::write(d.join("bad.pub"), "ssh-ed25519 AAAA nope\n").unwrap();
    assert!(state(&db, Some(&d.join("bad.pub"))).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_new_recipient_is_resealed_by_the_next_open() {
    let d = tmp_dir("reseal");
    let db = d.join("kludge.db");
    let mac = FakeKeys::default();
    let key = filled(&db, &mac);
    let (pubf, a, secret_a) = pair(&d, "recovery.pub");
    assert_eq!(ensure_sealed(&db, &key, Some(&pubf)).unwrap(), Some(a));
    // Rotation: recovery.pub now holds another recipient.
    let (rotated, b, secret_b) = pair(&d, "rotated.pub");
    std::fs::rename(&rotated, &pubf).unwrap();
    assert_eq!(state(&db, Some(&pubf)).unwrap().status, Status::Stale);
    assert_eq!(
        ensure_sealed(&db, &key, Some(&pubf)).unwrap().as_deref(),
        Some(b.as_str())
    );
    assert_eq!(state(&db, Some(&pubf)).unwrap().status, Status::Sealed);
    // The blob opens with the new secret only.
    let mac2 = FakeKeys::default();
    assert_eq!(
        recover(&db, &RecoverySecret::new(secret_a), &mac2)
            .unwrap_err()
            .line,
        WRONG_SECRET
    );
    let r = recover(&db, &RecoverySecret::new(secret_b), &mac2).unwrap();
    assert!(r.changed);
    // A missing blob (deleted) is resealed too.
    std::fs::remove_file(d.join(BLOB_NAME)).unwrap();
    assert_eq!(state(&db, Some(&pubf)).unwrap().status, Status::Stale);
    assert!(ensure_sealed(&db, &key, Some(&pubf)).unwrap().is_some());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn recover_into_a_second_data_dir_keeps_every_row() {
    let src = tmp_dir("src");
    let dst = tmp_dir("dst");
    let (db1, db2) = (src.join("kludge.db"), dst.join("kludge.db"));
    let mac1 = FakeKeys::default();
    let key = filled(&db1, &mac1);
    let before = rows(&db1, &key);
    let (pubf, _, secret) = pair(&src, "recovery.pub");
    ensure_sealed(&db1, &key, Some(&pubf)).unwrap();
    // The new Mac: the data dir copied across, no key for it.
    for f in ["kludge.db", BLOB_NAME, SIDECAR_NAME] {
        std::fs::copy(src.join(f), dst.join(f)).unwrap();
    }
    let mac2 = FakeKeys::default();
    let account = account_for(&db2);
    assert!(crate::encrypt_migration::prepare(&db2, &mac2, &|| None).is_err());
    let r = recover(&db2, &RecoverySecret::new(secret.clone()), &mac2).unwrap();
    assert_eq!(
        r,
        Recovered {
            account: account.clone(),
            changed: true
        }
    );
    assert_eq!(*mac2.sets.lock().unwrap(), vec![account.clone()]);
    // The store opens on the new Mac with the recovered item.
    let (k2, _) = crate::encrypt_migration::prepare(&db2, &mac2, &|| None).unwrap();
    assert!(k2.same_as(&key));
    assert_eq!(rows(&db2, &k2), before);
    // Again: the item there opens it, so nothing is written.
    let again = recover(&db2, &RecoverySecret::new(secret), &mac2).unwrap();
    assert!(!again.changed);
    assert_eq!(mac2.sets.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}

#[test]
fn a_wrong_item_is_replaced_and_a_good_one_kept() {
    let d = tmp_dir("replace");
    let db = d.join("kludge.db");
    let mac = FakeKeys::default();
    let key = filled(&db, &mac);
    let (pubf, _, secret) = pair(&d, "recovery.pub");
    ensure_sealed(&db, &key, Some(&pubf)).unwrap();
    let account = account_for(&db);
    // An item whose key does not open the store (a password reset).
    let wrong = FakeKeys::default();
    wrong
        .items
        .lock()
        .unwrap()
        .insert(account.clone(), DbKey::generate().unwrap());
    let r = recover(&db, &RecoverySecret::new(secret.clone()), &wrong).unwrap();
    assert!(r.changed);
    assert!(wrong.items.lock().unwrap()[&account].same_as(&key));
    // The original Mac's item opens it: kept, never written.
    let sets = mac.sets.lock().unwrap().len();
    let r = recover(&db, &RecoverySecret::new(secret), &mac).unwrap();
    assert!(!r.changed);
    assert_eq!(mac.sets.lock().unwrap().len(), sets);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_wrong_or_malformed_secret_is_refused_and_the_store_untouched() {
    let d = tmp_dir("wrong");
    let db = d.join("kludge.db");
    let mac = FakeKeys::default();
    let key = filled(&db, &mac);
    let (pubf, _, _) = pair(&d, "recovery.pub");
    ensure_sealed(&db, &key, Some(&pubf)).unwrap();
    let bytes = std::fs::read(&db).unwrap();
    let blob = std::fs::read(d.join(BLOB_NAME)).unwrap();
    let other = age::x25519::Identity::generate();
    let other_secret = other.to_string().expose_secret().to_string();
    let mac2 = FakeKeys::default();
    let e = recover(&db, &RecoverySecret::new(other_secret.clone()), &mac2).unwrap_err();
    assert_eq!(
        e,
        RecoverError {
            line: WRONG_SECRET.into(),
            usage: false
        }
    );
    assert!(!e.line.contains(&other_secret));
    for bad in ["", "hunter2", "AGE-SECRET-KEY-1NOTBECH32", "age1qqqq"] {
        let e = recover(&db, &RecoverySecret::new(bad.into()), &mac2).unwrap_err();
        assert_eq!(e.line, NOT_AN_AGE_SECRET, "{bad:?}");
        assert!(e.usage);
    }
    // A lowercase secret with whitespace around it parses.
    assert!(RecoverySecret::new(format!("  {}\n", other_secret.to_lowercase())).is_well_formed());
    assert!(mac2.sets.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(&db).unwrap(), bytes, "the store is untouched");
    assert_eq!(std::fs::read(d.join(BLOB_NAME)).unwrap(), blob);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn no_blob_or_a_blob_of_another_store_is_refused() {
    let d = tmp_dir("noblob");
    let db = d.join("kludge.db");
    let mac = FakeKeys::default();
    let key = filled(&db, &mac);
    let (pubf, recipient, secret) = pair(&d, "recovery.pub");
    let e = recover(&db, &RecoverySecret::new(secret.clone()), &mac).unwrap_err();
    assert_eq!(e.line, no_sealed_key_line(&d.join(BLOB_NAME)));
    assert!(!e.usage);
    // The blob seals some other key.
    seal(&db, &DbKey::generate().unwrap(), &recipient).unwrap();
    let mac2 = FakeKeys::default();
    let e = recover(&db, &RecoverySecret::new(secret.clone()), &mac2).unwrap_err();
    assert_eq!(e.line, SEALED_KEY_WRONG);
    assert!(mac2.sets.lock().unwrap().is_empty());
    // A store that is gone: the key opens nothing here.
    ensure_sealed(&db, &key, Some(&pubf)).unwrap();
    seal(&db, &key, &recipient).unwrap();
    std::fs::remove_file(&db).unwrap();
    let e = recover(&db, &RecoverySecret::new(secret), &mac2).unwrap_err();
    assert_eq!(e.line, SEALED_KEY_WRONG);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_new_store_drops_a_blob_left_behind() {
    let d = tmp_dir("fresh");
    let db = d.join("kludge.db");
    let (_, recipient, _) = pair(&d, "recovery.pub");
    seal(&db, &DbKey::generate().unwrap(), &recipient).unwrap();
    assert!(d.join(BLOB_NAME).is_file());
    let mac = FakeKeys::default();
    crate::encrypt_migration::prepare(&db, &mac, &|| None).unwrap();
    assert!(!d.join(BLOB_NAME).exists());
    assert!(!d.join(SIDECAR_NAME).exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_secret_is_never_shown() {
    let id = age::x25519::Identity::generate();
    let text = id.to_string().expose_secret().to_string();
    let s = RecoverySecret::new(text.clone());
    let shown = format!("{s:?}");
    assert_eq!(shown, "RecoverySecret(****)");
    assert!(!shown.contains(&text[16..24]));
}

#[test]
fn a_test_process_reads_no_recipient() {
    // Neither `$HOME`'s recovery.pub nor an exported variable: a test
    // never seals to the owner's real recipient.
    assert_eq!(recipient_path(), None, "no recipient in a test process");
}

/// For `scripts/recovery-proof.sh` when `age-keygen` is not installed:
/// writes a scratch pair to `$KLUDGE_AGE_FIXTURE_DIR` (`recovery.pub`,
/// `recovery.key`, both `0600`). Not a gate.
#[test]
#[ignore]
fn write_age_pair_fixture() {
    let Some(dir) = std::env::var_os("KLUDGE_AGE_FIXTURE_DIR") else {
        eprintln!("set KLUDGE_AGE_FIXTURE_DIR");
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let id = age::x25519::Identity::generate();
    write_private(
        &dir.join("recovery.pub"),
        format!("{}\n", id.to_public()).as_bytes(),
    )
    .unwrap();
    write_private(
        &dir.join("recovery.key"),
        format!("{}\n", id.to_string().expose_secret()).as_bytes(),
    )
    .unwrap();
    eprintln!("wrote {}/recovery.pub and recovery.key", dir.display());
}
