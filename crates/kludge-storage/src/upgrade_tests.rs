//! The safe upgrade's store steps over temp dirs: a 6.15-shaped
//! plaintext fixture, a fake key provider (never the Keychain).

use super::*;
use crate::encrypt_migration::{migrate_keeping_rollback, prepare};
use crate::key::tests::FakeKeys;
use crate::sqlite_store::SqliteStore;
use crate::traits::{KvStore, VectorRow, VectorStore};
use crate::{HTTP_HISTORY_TABLE, NOTES_TABLE};
use std::collections::BTreeMap;

fn tmp_db(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kludge-upgrade-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("kludge.db")
}

fn cleanup(db: &Path) {
    let _ = std::fs::remove_dir_all(data_dir_of(db));
}

/// A plaintext store with KV rows, a vec0 table (full-text indexed
/// notes), HTTP history, and a `lance.bak-*` dir beside it; its counts.
fn plaintext(db: &Path) -> BTreeMap<String, u64> {
    {
        let s = SqliteStore::open_with(db.to_path_buf(), None, false).unwrap();
        for i in 0..15u32 {
            s.put(
                "editor/workspaces",
                &i.to_be_bytes(),
                format!("ws {i}").as_bytes(),
            )
            .unwrap();
        }
        let rows: Vec<VectorRow> = (0..8)
            .map(|i| VectorRow {
                id: format!("n{i}"),
                embedding: (0..8).map(|j| ((i * 7 + j) % 11) as f32 + 0.5).collect(),
                payload: serde_json::json!({"title": format!("Runbook {i}"), "body_md": "rotate the keys weekly"}),
            })
            .collect();
        s.upsert(NOTES_TABLE, &rows).unwrap();
        s.put(
            HTTP_HISTORY_TABLE,
            &1u64.to_be_bytes(),
            br#"{"url":"https://x"}"#,
        )
        .unwrap();
    }
    let d = data_dir_of(db);
    std::fs::create_dir_all(d.join("lance.bak-20261010").join("x")).unwrap();
    std::fs::write(
        d.join("lance.bak-20261010").join("x").join("f"),
        vec![7u8; 3000],
    )
    .unwrap();
    assert_eq!(file_state(db).unwrap(), FileState::Plaintext);
    let c = Connection::open(db).unwrap();
    let counts = table_counts(&c, "main").unwrap();
    drop(c);
    counts
}

/// Checkpoint the plaintext (what the migration does first) and return
/// its bytes.
fn checkpointed(db: &Path) -> Vec<u8> {
    let c = Connection::open(db).unwrap();
    let busy: i64 = c
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy, 0);
    drop(c);
    std::fs::read(db).unwrap()
}

fn counts_with(db: &Path, key: &DbKey) -> BTreeMap<String, u64> {
    let c = Connection::open(db).unwrap();
    apply_key(&c, key).unwrap();
    table_counts(&c, "main").unwrap()
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_plaintext_store_is_backed_up_encrypted_and_left_as_it_is() {
    let db = tmp_db("bk-plain");
    let want = plaintext(&db);
    let before = checkpointed(&db);
    let fake = FakeKeys::default();
    let b = backup(&db, &fake, "7.1.0", 2).unwrap();
    assert_eq!(b.path, data_dir_of(&db).join("kludge.db.pre-7.1.0"));
    let (tables, rows) = totals(&want);
    assert_eq!(
        b.line(),
        format!(
            "backup: {} ({tables} tables, {rows} rows)",
            b.path.display()
        )
    );
    // The key was minted (written, read back) and opens the backup.
    let account = account_for(&db);
    assert_eq!(*fake.sets.lock().unwrap(), vec![account.clone()]);
    let key = fake.items.lock().unwrap()[&account].clone();
    assert_eq!(counts_with(&b.path, &key), want);
    assert_ne!(
        &std::fs::read(&b.path).unwrap()[..16],
        crate::encrypt_migration::PLAINTEXT_HEADER
    );
    #[cfg(unix)]
    assert_eq!(mode(&b.path), 0o600);
    // The store is untouched, and the migration later uses that same key.
    assert_eq!(file_state(&db).unwrap(), FileState::Plaintext);
    assert_eq!(std::fs::read(&db).unwrap(), before);
    let (k, report) = prepare(&db, &fake, &|| None).unwrap();
    assert!(report.is_some() && k.same_as(&key));
    cleanup(&db);
}

#[test]
fn an_encrypted_store_is_backed_up_under_its_key_and_old_backups_pruned() {
    let db = tmp_db("bk-enc");
    plaintext(&db);
    let fake = FakeKeys::default();
    let (key, _) = prepare(&db, &fake, &|| None).unwrap();
    let want = counts_with(&db, &key);
    // Two older backups, dated in the past.
    let dir = data_dir_of(&db);
    for (tag, age) in [("6.15.1", 7200u64), ("7.0.0", 3600)] {
        let p = backup_path(&db, tag);
        std::fs::write(&p, b"old").unwrap();
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }
    let b = backup(&db, &fake, "7.1.0", 2).unwrap();
    assert_eq!(counts_with(&b.path, &key), want);
    assert_eq!(b.removed, vec![backup_path(&db, "6.15.1")]);
    assert!(backup_path(&db, "7.0.0").exists() && !backup_path(&db, "6.15.1").exists());
    assert_eq!(
        fake.sets.lock().unwrap().len(),
        1,
        "no new key for an encrypted store"
    );
    // Nothing temporary left.
    let stray: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(stray.is_empty(), "{stray:?}");
    cleanup(&db);
}

#[test]
fn a_backup_refuses_a_bad_tag_a_missing_store_and_a_wrong_key() {
    let db = tmp_db("bk-refuse");
    let fake = FakeKeys::default();
    assert!(
        backup(&db, &fake, "../x", 2)
            .unwrap_err()
            .contains("is not a tag")
    );
    assert!(
        backup(&db, &fake, "7.1.0", 2)
            .unwrap_err()
            .contains("no store at")
    );
    plaintext(&db);
    prepare(&db, &fake, &|| None).unwrap();
    let other = FakeKeys::default();
    other
        .items
        .lock()
        .unwrap()
        .insert(account_for(&db), DbKey::generate().unwrap());
    let e = backup(&db, &other, "7.1.0", 2).unwrap_err();
    assert_eq!(e, crate::key::key_wrong_line(&account_for(&db)));
    assert!(!backup_path(&db, "7.1.0").exists());
    cleanup(&db);
}

#[test]
fn the_dry_run_migrates_a_copy_and_touches_nothing() {
    let db = tmp_db("dry");
    let want = plaintext(&db);
    let before = std::fs::read(&db).unwrap();
    let plan = dry_run(&db).unwrap();
    let (tables, rows) = totals(&want);
    match &plan {
        DryRun::Plan {
            tables: t,
            rows: r,
            lance_dirs,
            bytes,
            ..
        } => {
            assert_eq!((*t, *r, *lance_dirs), (tables, rows, 1));
            assert!(*bytes >= 3000, "{bytes}");
        }
        other => panic!("{other:?}"),
    }
    assert!(plan.line().starts_with(&format!(
        "will encrypt {tables} tables, {rows} rows; will remove kludge.db-wal, kludge.db-shm and 1 lance.bak-* dirs ("
    )));
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "the store is untouched"
    );
    assert!(data_dir_of(&db).join("lance.bak-20261010").is_dir());
    let left: Vec<String> = std::fs::read_dir(data_dir_of(&db))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("dry-run") || n.contains("enc-tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    // Encrypted, or no store: nothing to migrate.
    let fake = FakeKeys::default();
    prepare(&db, &fake, &|| None).unwrap();
    assert_eq!(dry_run(&db).unwrap(), DryRun::NothingToMigrate);
    assert_eq!(DryRun::NothingToMigrate.line(), "nothing to migrate");
    let none = tmp_db("dry-none");
    assert_eq!(dry_run(&none).unwrap(), DryRun::NothingToMigrate);
    assert_eq!(size_text(3000), "2.9 KB");
    cleanup(&db);
    cleanup(&none);
}

#[test]
fn keep_rollback_keeps_the_plaintext_and_drop_rollback_removes_it() {
    let db = tmp_db("keep");
    let want = plaintext(&db);
    let before = checkpointed(&db);
    let fake = FakeKeys::default();
    let (key, report) = migrate_keeping_rollback(&db, &fake, &|| None)
        .unwrap()
        .unwrap();
    assert_eq!((report.tables, report.rows), totals(&want));
    let rb = rollback_path(&db);
    assert_eq!(rb, data_dir_of(&db).join("kludge.db.rollback-6x"));
    assert_eq!(
        std::fs::read(&rb).unwrap(),
        before,
        "the plaintext, complete"
    );
    #[cfg(unix)]
    assert_eq!(mode(&rb), 0o600);
    assert_eq!(file_state(&db).unwrap(), FileState::Encrypted);
    assert_eq!(counts_with(&db, &key), want);
    for s in ["-wal", "-shm"] {
        assert!(!sibling(&db, s).exists(), "{s}");
    }
    assert!(
        data_dir_of(&db).join("lance.bak-20261010").is_dir(),
        "lance dirs stay"
    );
    // A leftover is named, never removed silently.
    let line = rollback_leftover_line(&db).unwrap();
    assert!(
        line.contains("kludge.db.rollback-6x")
            && line.ends_with("kludge db unlock --drop-rollback")
    );
    // A second keep-rollback while one is there is refused.
    let db2 = tmp_db("keep2");
    plaintext(&db2);
    std::fs::write(rollback_path(&db2), b"x").unwrap();
    assert!(
        migrate_keeping_rollback(&db2, &fake, &|| None)
            .unwrap_err()
            .text()
            .contains("a rollback copy is there already")
    );
    assert_eq!(file_state(&db2).unwrap(), FileState::Plaintext);
    // Dropped: the copy and the lance dirs go.
    assert!(drop_rollback(&db).unwrap());
    assert!(!rb.exists() && !data_dir_of(&db).join("lance.bak-20261010").exists());
    assert_eq!(rollback_leftover_line(&db), None);
    assert!(!drop_rollback(&db).unwrap());
    assert_eq!(ROLLBACK_REMOVED, "rollback copy removed");
    cleanup(&db);
    cleanup(&db2);
}

/// The installer's step 12 on scratch: plaintext, `--keep-rollback`, a
/// failed post-check, then the restore - the store is the original
/// plaintext again, byte for byte (after its checkpoint).
#[test]
fn a_failed_first_upgrade_restores_the_plaintext_byte_for_byte() {
    let db = tmp_db("rollback");
    let want = plaintext(&db);
    let original = checkpointed(&db);
    let fake = FakeKeys::default();
    let (key, _) = migrate_keeping_rollback(&db, &fake, &|| None)
        .unwrap()
        .unwrap();
    // Post-check failed: the encrypted store aside, the plaintext back.
    let failed = sibling(&db, ".failed-7.1.0");
    std::fs::rename(&db, &failed).unwrap();
    for s in ["-wal", "-shm"] {
        let _ = std::fs::rename(sibling(&db, s), sibling(&failed, s));
    }
    std::fs::rename(rollback_path(&db), &db).unwrap();
    assert_eq!(std::fs::read(&db).unwrap(), original, "byte-identical");
    assert_eq!(file_state(&db).unwrap(), FileState::Plaintext);
    let c = Connection::open(&db).unwrap();
    assert_eq!(table_counts(&c, "main").unwrap(), want);
    drop(c);
    // The failed attempt is kept, encrypted, and still opens.
    assert_eq!(counts_with(&failed, &key), want);
    assert!(data_dir_of(&db).join("lance.bak-20261010").is_dir());
    cleanup(&db);
}
