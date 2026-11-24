//! The encrypted store and the one-time migration, over temp files and a
//! fake key provider (never the Keychain).

use super::*;
use crate::key::tests::FakeKeys;
use crate::key::{DbKey, KEY_MISSING, KEY_WRONG};
use crate::sqlite_store::SqliteStore;
use crate::traits::{KvStore, TextSearch, VectorRow, VectorStore};
use crate::{HTTP_HISTORY_TABLE, NOTES_TABLE};

fn tmp_db(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kludge-encmig-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("kludge.db")
}

fn cleanup(db: &Path) {
    if let Some(d) = db.parent() {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn no_server() -> Option<String> {
    None
}

fn emb(i: usize) -> Vec<f32> {
    (0..8).map(|j| ((i * 7 + j) % 11) as f32 + 0.5).collect()
}

/// A 6.15-shaped plaintext store: KV rows, a vec0 table with full-text
/// indexed notes, HTTP history; a `lance.bak-*` backup beside it.
fn plaintext_fixture(db: &Path) -> BTreeMap<String, u64> {
    {
        let s = SqliteStore::open_with(db.to_path_buf(), None, false).unwrap();
        for i in 0..20u32 {
            s.put(
                "editor/workspaces",
                &i.to_be_bytes(),
                format!("ws {i}").as_bytes(),
            )
            .unwrap();
        }
        s.put(
            "env/profiles",
            b"dev",
            br#"{"name":"dev","vars":[{"key":"API_TOKEN","value":"tok-123","secret":true}]}"#,
        )
        .unwrap();
        let rows: Vec<VectorRow> = (0..12)
            .map(|i| VectorRow {
                id: format!("n{i}"),
                embedding: emb(i),
                payload: serde_json::json!({
                    "title": format!("Retry budget {i}"),
                    "body_md": "the retries are capped at three attempts",
                    "tags": ["ops"],
                    "category": "notes",
                }),
            })
            .collect();
        s.upsert(NOTES_TABLE, &rows).unwrap();
        s.put(
            HTTP_HISTORY_TABLE,
            &1u64.to_be_bytes(),
            br#"{"method":"GET","url":"https://api.example.com/users","status":200}"#,
        )
        .unwrap();
    }
    let data = data_dir_of(db);
    std::fs::create_dir_all(data.join("lance.bak-20261010").join("x")).unwrap();
    std::fs::write(data.join("lance.bak-20261010").join("x").join("f"), b"old").unwrap();
    assert_eq!(file_state(db).unwrap(), FileState::Plaintext);
    let c = Connection::open(db).unwrap();
    let counts = table_counts(&c, "main").unwrap();
    drop(c);
    counts
}

#[test]
fn a_store_opened_with_one_key_does_not_open_with_another_or_none() {
    let db = tmp_db("keys");
    let a = DbKey::from_bytes([1u8; 32]);
    let b = DbKey::from_bytes([2u8; 32]);
    {
        let s = SqliteStore::open_keyed(&db, &a).unwrap();
        s.put("t", b"k", b"secret value").unwrap();
    }
    let e = SqliteStore::open_keyed(&db, &b)
        .err()
        .expect("key B refused");
    assert!(e.contains("file is not a database"), "{e}");
    let e = SqliteStore::open_with(db.clone(), None, false)
        .err()
        .expect("no key refused");
    assert!(e.contains("file is not a database"), "{e}");
    let e = SqliteStore::open_read_only_keyed(&db, &b)
        .and_then(|s| s.get("t", b"k"))
        .err()
        .expect("read-only with key B refused");
    assert!(e.contains("file is not a database"), "{e}");
    let s = SqliteStore::open_keyed(&db, &a).unwrap();
    assert_eq!(
        s.get("t", b"k").unwrap().as_deref(),
        Some(&b"secret value"[..])
    );
    drop(s);
    cleanup(&db);
}

#[test]
fn the_file_never_starts_with_the_plaintext_header_nor_holds_the_text() {
    let db = tmp_db("header");
    let k = DbKey::test_key();
    {
        let s = SqliteStore::open_keyed(&db, &k).unwrap();
        s.put("t", b"k", b"plain-marker-0123456789").unwrap();
        s.checkpoint().unwrap();
    }
    let bytes = std::fs::read(&db).unwrap();
    assert_ne!(&bytes[..16], PLAINTEXT_HEADER);
    assert_eq!(file_state(&db).unwrap(), FileState::Encrypted);
    let needle = b"plain-marker-0123456789";
    assert!(!bytes.windows(needle.len()).any(|w| w == needle));
    cleanup(&db);
}

#[test]
fn vacuum_and_compact_keep_the_file_encrypted() {
    let db = tmp_db("vacuum");
    let k = DbKey::test_key();
    let s = SqliteStore::open_keyed(&db, &k).unwrap();
    for i in 0..200u32 {
        s.put("t", &i.to_be_bytes(), &[7u8; 512]).unwrap();
    }
    KvStore::clear(&s, "t").unwrap();
    s.compact("t").unwrap();
    assert_eq!(file_state(&db).unwrap(), FileState::Encrypted);
    s.compact_all().unwrap();
    s.vacuum().unwrap();
    s.put("t", b"after", b"vacuum").unwrap();
    s.checkpoint().unwrap();
    drop(s);
    assert_eq!(file_state(&db).unwrap(), FileState::Encrypted);
    assert!(SqliteStore::open_with(db.clone(), None, false).is_err());
    let s = SqliteStore::open_keyed(&db, &k).unwrap();
    assert_eq!(
        s.get("t", b"after").unwrap().as_deref(),
        Some(&b"vacuum"[..])
    );
    drop(s);
    // Nothing else in the dir is a plaintext SQLite file.
    for e in std::fs::read_dir(db.parent().unwrap()).unwrap().flatten() {
        assert_ne!(
            file_state(&e.path()).unwrap_or(FileState::Missing),
            FileState::Plaintext,
            "{}",
            e.path().display()
        );
    }
    cleanup(&db);
}

#[test]
fn a_plaintext_store_migrates_with_equal_counts_and_working_search() {
    let db = tmp_db("migrate");
    let before = plaintext_fixture(&db);
    assert!(
        before.keys().any(|t| t.starts_with("fts_notes_")),
        "{before:?}"
    );
    assert!(
        before.keys().any(|t| t.starts_with("vec_notes_items_")),
        "{before:?}"
    );
    let fake = FakeKeys::default();
    let (key, report) = prepare(&db, &fake, &no_server).unwrap();
    let report = report.expect("migrated");
    let (tables, rows) = totals(&before);
    assert_eq!(report, MigrationReport { tables, rows });
    assert_eq!(
        report.line(),
        format!("store encrypted: {tables} tables, {rows} rows")
    );
    assert_eq!(fake.sets.lock().unwrap().len(), 1, "a key was minted once");

    assert_eq!(file_state(&db).unwrap(), FileState::Encrypted);
    let dir = data_dir_of(&db);
    for left in [
        "kludge.db-wal",
        "kludge.db-shm",
        "kludge.db.enc-tmp",
        "lance.bak-20261010",
    ] {
        assert!(!dir.join(left).exists(), "{left} left behind");
    }

    let c = Connection::open(&db).unwrap();
    apply_key(&c, &key).unwrap();
    assert_eq!(table_counts(&c, "main").unwrap(), before);
    drop(c);
    let s = SqliteStore::open_keyed(&db, &key).unwrap();
    let hits = VectorStore::search(&s, NOTES_TABLE, &emb(3), 1).unwrap();
    assert_eq!(hits[0].id, "n3");
    let text = TextSearch::search(&s, NOTES_TABLE, "retries", 5).unwrap();
    assert_eq!(text.len(), 5);
    assert_eq!(s.len("editor/workspaces").unwrap(), 20);
    drop(s);

    // Again: nothing to do, the file unchanged, no key written.
    let bytes = std::fs::read(&db).unwrap();
    let (again, report) = prepare(&db, &fake, &no_server).unwrap();
    assert!(report.is_none());
    assert!(again.same_as(&key));
    assert_eq!(std::fs::read(&db).unwrap(), bytes);
    assert_eq!(fake.sets.lock().unwrap().len(), 1);
    cleanup(&db);
}

/// Not a gate: writes a fake 6.15-shaped PLAINTEXT store (profiles with a
/// secret, HTTP collections and history, notes with 384-dim vectors and
/// their full text, editor rows, a `lance.bak-*` dir beside it) for the
/// end-to-end proofs (`scripts/keychain-proof.sh`). Refuses an existing
/// file and anything under `~/.kludge`.
/// `KLUDGE_FIXTURE_DB=<scratch>/data/kludge.db cargo test -p kludge-storage write_plaintext_fixture -- --ignored`
#[test]
#[ignore]
fn write_plaintext_fixture() {
    let Some(db) = std::env::var_os("KLUDGE_FIXTURE_DB").map(PathBuf::from) else {
        println!("set KLUDGE_FIXTURE_DB=<scratch>/data/kludge.db");
        return;
    };
    assert!(!db.exists(), "{} exists", db.display());
    assert!(db.is_absolute(), "an absolute path");
    if let Some(home) = crate::key::real_home() {
        assert!(
            !db.starts_with(home.join(".kludge")),
            "never under the real ~/.kludge"
        );
    }
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let s = std::sync::Arc::new(SqliteStore::open_with(db.clone(), None, false).unwrap());
    let kv: crate::KvHandle = s.clone();
    crate::EnvStore::new(kv.clone()).prepare();
    let env = crate::EnvStore::new(kv.clone());
    let mut dev = env.load("dev").unwrap().unwrap();
    dev.set(crate::Section::Http, "BASE_URL", "https://api.example.test");
    dev.set(crate::Section::Http, "API_TOKEN", "fake-token-0123456789");
    env.save(&dev).unwrap();
    kv.put(
        "http/collections",
        b"demo",
        br#"{"name":"demo","requests":[{"name":"users","method":"GET","url":"{{BASE_URL}}/users"}]}"#,
    )
    .unwrap();
    for i in 0..25u64 {
        let ts = 1_762_000_000_000_000i64 + i as i64 * 1_000_000;
        let entry = serde_json::json!({
            "ts": ts, "method": "GET", "url": format!("https://api.example.test/users/{i}"),
            "status": 200, "elapsed_ms": 12, "size_bytes": 40,
            "request_name": "demo/users", "env_name": "dev",
        });
        let key = ((ts / 1000) as u64).to_be_bytes();
        kv.put(HTTP_HISTORY_TABLE, &key, entry.to_string().as_bytes())
            .unwrap();
        kv.put(
            crate::HTTP_HISTORY_BODY_TABLE,
            &key,
            format!("{{\"id\":{i},\"name\":\"user {i}\"}}").as_bytes(),
        )
        .unwrap();
    }
    let topics = [
        "retry budget",
        "deploy runbook",
        "valkey cache",
        "python debugger",
    ];
    let rows: Vec<VectorRow> = (0..40)
        .map(|i| {
            let mut v: Vec<f32> = (0..384).map(|j| ((i * 31 + j * 7) % 97) as f32 / 97.0).collect();
            v[i % 384] += 1.0;
            VectorRow {
                id: format!("note-{i:03}"),
                embedding: v,
                payload: serde_json::json!({
                    "title": format!("Note {i}: {}", topics[i % 4]),
                    "body_md": format!("Fake note {i} about the {} for the scratch proof.", topics[i % 4]),
                    "tags": ["fixture"], "pinned": false, "category": "scratch",
                    "created_at": 1_762_000_000 + i as i64, "updated_at": 1_762_000_000 + i as i64,
                }),
            }
        })
        .collect();
    VectorStore::upsert(&*s, NOTES_TABLE, &rows).unwrap();
    for i in 0..10u32 {
        kv.put(
            "editor/workspaces",
            format!(".proj/tmp/repo{i}").as_bytes(),
            b"{}",
        )
        .unwrap();
    }
    drop(env);
    drop(kv);
    drop(s);
    let data = data_dir_of(&db);
    std::fs::create_dir_all(data.join("lance.bak-20261010T000000").join("notes")).unwrap();
    std::fs::write(
        data.join("lance.bak-20261010T000000")
            .join("notes")
            .join("x"),
        b"old",
    )
    .unwrap();
    assert_eq!(file_state(&db).unwrap(), FileState::Plaintext);
    let c = Connection::open(&db).unwrap();
    let (tables, rows) = totals(&table_counts(&c, "main").unwrap());
    println!(
        "wrote a plaintext store: {} ({tables} tables, {rows} rows)",
        db.display()
    );
}

#[test]
fn the_test_key_never_opens_the_real_store() {
    let fixed = crate::key::FixedKey::new(DbKey::test_key());
    let scratch = Path::new("/nonexistent/kludge-scratch/kludge.db");
    assert_eq!(
        test_key_refusal(&fixed, crate::key::DEFAULT_ACCOUNT, scratch),
        Some(OpenRefusal::Failed(crate::key::TEST_KEY_REAL_STORE.into()))
    );
    assert_eq!(
        test_key_refusal(&fixed, "db-key-0123456789ab", scratch),
        None
    );
    let real = FakeKeys::default();
    assert_eq!(
        test_key_refusal(&real, crate::key::DEFAULT_ACCOUNT, scratch),
        None
    );
    // 8.8.0: a store in the real data dir, old or new, that an override
    // gives a hashed account is refused as well (nothing is opened).
    if let Some(home) = crate::key::real_home() {
        for dir in [".kludge", ".klugutils/data/kludge"] {
            let db = home.join(dir).join("kludge.db");
            assert_eq!(
                test_key_refusal(&fixed, "db-key-0123456789ab", &db),
                Some(OpenRefusal::Failed(crate::key::TEST_KEY_REAL_STORE.into())),
                "{dir}"
            );
        }
    }
    // Every test process's default provider is a test key.
    if cfg!(debug_assertions) {
        assert!(crate::key::provider().is_test_key());
    }
}

/// A store outside `~/.kludge` (`$KLUDGE_DB_PATH`): the lock, the
/// `lance.bak-*` sweep and the account follow its own directory - a
/// `.kludge` elsewhere (the real one, in life) is never touched.
#[test]
fn the_lock_sweep_and_account_follow_the_stores_own_dir() {
    let db = tmp_db("override");
    let root = db.parent().unwrap().to_path_buf();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let store = data.join("kludge.db");
    plaintext_fixture(&store);
    let other = root.join("home").join(".kludge");
    std::fs::create_dir_all(other.join("lance.bak-20261001")).unwrap();
    let fake = FakeKeys::default();
    prepare(&store, &fake, &no_server).unwrap();
    assert!(
        data.join("kludge.db.lock").exists(),
        "the lock is beside the store"
    );
    assert!(
        !data.join("lance.bak-20261010").exists(),
        "its own backups swept"
    );
    assert!(
        other.join("lance.bak-20261001").exists(),
        "another dir's untouched"
    );
    assert!(!other.join("kludge.db.lock").exists());
    let account = crate::key::account_for(&store);
    assert_eq!(*fake.sets.lock().unwrap(), vec![account.clone()]);
    assert_eq!(
        account,
        crate::key::keychain_account(
            &std::fs::canonicalize(&data).unwrap(),
            crate::key::real_home()
                .map(|h| h.join(".kludge"))
                .as_deref()
        )
    );
    assert_ne!(account, crate::key::DEFAULT_ACCOUNT);
    cleanup(&db);
}

#[test]
fn an_interrupted_migration_leaves_the_plaintext_and_retries() {
    let db = tmp_db("interrupt");
    let before = plaintext_fixture(&db);
    let fake = FakeKeys::default();
    let e = migrate_inner(&db, &fake, &no_server, true, false).err().unwrap();
    assert_eq!(e, OpenRefusal::Failed("stopped before the rename".into()));
    assert_eq!(file_state(&db).unwrap(), FileState::Plaintext);
    assert!(
        sibling(&db, ".enc-tmp").exists(),
        "the half-done copy is left"
    );
    {
        let s = SqliteStore::open_with(db.clone(), None, false).unwrap();
        assert_eq!(s.len("editor/workspaces").unwrap(), 20);
    }
    let (key, report) = prepare(&db, &fake, &no_server).unwrap();
    assert!(report.is_some());
    assert!(!sibling(&db, ".enc-tmp").exists());
    let c = Connection::open(&db).unwrap();
    apply_key(&c, &key).unwrap();
    assert_eq!(table_counts(&c, "main").unwrap(), before);
    assert_eq!(
        fake.sets.lock().unwrap().len(),
        1,
        "the retry reuses the key"
    );
    drop(c);
    cleanup(&db);
}

/// 8.10.0 (Linux): nothing answers for the Secret Service. A missing
/// store is one plain line and no file at all; a plaintext one is left
/// byte for byte. Never a key file, never a key minted.
#[test]
fn no_secret_service_is_one_line_and_creates_nothing() {
    let gone = || FakeKeys {
        fail_get: Some(crate::key::NO_SECRET_SERVICE_WHY.into()),
        fail_set: Some(crate::key::NO_SECRET_SERVICE_WHY.into()),
        ..Default::default()
    };
    let db = tmp_db("nosecretservice");
    let dir = data_dir_of(&db);
    let before: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let fake = gone();
    let e = prepare(&db, &fake, &no_server).err().unwrap();
    assert_eq!(
        e,
        OpenRefusal::Pinned(crate::key::NO_SECRET_SERVICE.to_string())
    );
    assert_eq!(
        crate::key::NO_SECRET_SERVICE,
        "kludge: no Secret Service (start gnome-keyring); the store stays closed"
    );
    let after: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(before, after, "no file is created");
    assert!(fake.sets.lock().unwrap().is_empty(), "never minted");
    assert!(!db.exists());
    plaintext_fixture(&db);
    let bytes = std::fs::read(&db).unwrap();
    let fake = gone();
    let e = prepare(&db, &fake, &no_server).err().unwrap();
    assert_eq!(
        e,
        OpenRefusal::Pinned(crate::key::NO_SECRET_SERVICE.to_string())
    );
    assert_eq!(
        std::fs::read(&db).unwrap(),
        bytes,
        "the plaintext is untouched"
    );
    assert!(!sibling(&db, ".enc-tmp").exists());
    cleanup(&db);
}

#[test]
fn a_failing_key_provider_leaves_the_plaintext_untouched() {
    for fake in [
        FakeKeys {
            fail_set: Some("access denied".into()),
            ..Default::default()
        },
        FakeKeys {
            fail_get: Some("keychain locked".into()),
            ..Default::default()
        },
        FakeKeys {
            forget: true,
            ..Default::default()
        },
    ] {
        let db = tmp_db("failkey");
        plaintext_fixture(&db);
        let bytes = std::fs::read(&db).unwrap();
        let e = prepare(&db, &fake, &no_server).err().unwrap();
        let OpenRefusal::Pinned(line) = &e else {
            panic!("{e:?}")
        };
        // macOS: "...in the macOS Keychain, which is unavailable here (";
        // Linux: "...in the Secret Service, which is unavailable here (".
        let (head, tail) = crate::key::KEYCHAIN_UNAVAILABLE
            .split_once("<why>")
            .unwrap();
        assert!(line.starts_with(head), "{line}");
        assert!(line.ends_with(tail), "{line}");
        assert_eq!(tail, "); the store stays closed");
        assert_eq!(
            std::fs::read(&db).unwrap(),
            bytes,
            "the plaintext is untouched"
        );
        assert!(!sibling(&db, ".enc-tmp").exists());
        assert!(data_dir_of(&db).join("lance.bak-20261010").exists());
        cleanup(&db);
    }
}

#[test]
fn an_older_server_holding_the_store_refuses_the_migration() {
    let db = tmp_db("older");
    plaintext_fixture(&db);
    let bytes = std::fs::read(&db).unwrap();
    let fake = FakeKeys::default();
    let older = || Some("6.15.0".to_string());
    let e = prepare(&db, &fake, &older).err().unwrap();
    assert_eq!(
        e,
        OpenRefusal::Pinned(
            "kludge: the store needs a one-time encryption, but kludge server 6.15.0 is still running; run: kludge server restart".into()
        )
    );
    assert_eq!(std::fs::read(&db).unwrap(), bytes);
    assert!(fake.sets.lock().unwrap().is_empty());
    cleanup(&db);
}

#[test]
fn an_encrypted_store_without_its_key_is_refused_and_no_key_is_written() {
    let db = tmp_db("nokey");
    let real = DbKey::from_bytes([9u8; 32]);
    drop(SqliteStore::open_keyed(&db, &real).unwrap());
    let account = crate::key::account_for(&db);

    let empty = FakeKeys::default();
    let e = prepare(&db, &empty, &no_server).err().unwrap();
    assert_eq!(
        e,
        OpenRefusal::Pinned(KEY_MISSING.replace("<account>", &account))
    );
    assert!(
        empty.sets.lock().unwrap().is_empty(),
        "no key minted over an encrypted store"
    );

    let wrong = FakeKeys::default();
    wrong
        .items
        .lock()
        .unwrap()
        .insert(account.clone(), DbKey::from_bytes([3u8; 32]));
    let e = prepare(&db, &wrong, &no_server).err().unwrap();
    assert_eq!(
        e,
        OpenRefusal::Pinned(KEY_WRONG.replace("<account>", &account))
    );
    assert!(
        wrong.sets.lock().unwrap().is_empty(),
        "the item is never overwritten"
    );
    assert!(wrong.items.lock().unwrap()[&account].same_as(&DbKey::from_bytes([3u8; 32])));

    let right = FakeKeys::default();
    right
        .items
        .lock()
        .unwrap()
        .insert(account.clone(), real.clone());
    let (k, r) = prepare(&db, &right, &no_server).unwrap();
    assert!(k.same_as(&real) && r.is_none());
    assert!(right.sets.lock().unwrap().is_empty());
    cleanup(&db);
}

#[test]
fn a_missing_store_mints_one_key() {
    let db = tmp_db("fresh");
    let fake = FakeKeys::default();
    let (k, r) = prepare(&db, &fake, &no_server).unwrap();
    assert!(r.is_none());
    assert_eq!(fake.sets.lock().unwrap().len(), 1);
    drop(SqliteStore::open_keyed(&db, &k).unwrap());
    let (again, _) = prepare(&db, &fake, &no_server).unwrap();
    assert!(again.same_as(&k));
    assert_eq!(fake.sets.lock().unwrap().len(), 1);
    cleanup(&db);
}

/// The path openers (`SqliteStore::open` / `open_read_only`) migrate a
/// plaintext file with the process's provider (the debug test key here).
#[test]
fn the_path_openers_migrate_a_plaintext_store() {
    let db = tmp_db("pathopen");
    let before = plaintext_fixture(&db);
    let ro = SqliteStore::open_read_only(&db).unwrap();
    assert_eq!(ro.len("editor/workspaces").unwrap(), 20);
    assert!(
        ro.put("t", b"k", b"v").is_err(),
        "read-only stays read-only"
    );
    drop(ro);
    assert_eq!(file_state(&db).unwrap(), FileState::Encrypted);
    let c = Connection::open(&db).unwrap();
    apply_key(&c, &crate::key::provider().get("x").unwrap().unwrap()).unwrap();
    assert_eq!(table_counts(&c, "main").unwrap(), before);
    drop(c);
    let s = SqliteStore::open(&db).unwrap();
    assert_eq!(s.len("editor/workspaces").unwrap(), 20);
    drop(s);
    cleanup(&db);
}

/// Measurement, not a gate: plaintext vs encrypted vs encrypted with
/// `cipher_memory_security`, median of 3 - open, 5,000 KV writes, 10,000
/// 384-dim vector inserts + 100 KNN queries, 100 FTS queries. Memory
/// security is process-wide and can only be switched on, so it runs last.
/// `cargo test -p kludge-storage --release measure_encryption_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn measure_encryption_cost() {
    use std::time::Instant;
    fn rand_vec(seed: &mut u64) -> Vec<f32> {
        (0..384)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                (*seed % 1000) as f32 / 1000.0 - 0.5
            })
            .collect()
    }
    let words = [
        "retry", "budget", "deploy", "cache", "token", "valkey", "python", "debug", "editor",
        "branch",
    ];
    let mut results: Vec<(&str, [f64; 7])> = Vec::new();
    if let Ok(kib) = std::env::var("KLUDGE_BENCH_CACHE_KIB") {
        crate::sqlite_store::CACHE_KIB
            .store(kib.parse().unwrap(), std::sync::atomic::Ordering::Relaxed);
    }
    println!(
        "page cache per connection: {} KiB",
        crate::sqlite_store::CACHE_KIB.load(std::sync::atomic::Ordering::Relaxed)
    );
    let test_key = DbKey::test_key();
    // Plaintext and encrypted interleaved (other load drifts alike for
    // both), memory security last (it cannot be switched off again).
    let schedule: Vec<(usize, Option<&DbKey>, bool)> = vec![
        (0, None, false),
        (1, Some(&test_key), false),
        (0, None, false),
        (1, Some(&test_key), false),
        (0, None, false),
        (1, Some(&test_key), false),
        (2, Some(&test_key), true),
        (2, Some(&test_key), true),
        (2, Some(&test_key), true),
    ];
    let labels = ["plaintext", "encrypted", "encrypted+memsec"];
    let mut by_config: Vec<Vec<[f64; 7]>> = vec![Vec::new(), Vec::new(), Vec::new()];
    for (run, (cfg, key, memsec)) in schedule.into_iter().enumerate() {
        {
            let db = tmp_db(&format!("bench-{run}"));
            let t = Instant::now();
            let s = SqliteStore::open_with(db.clone(), key, memsec).unwrap();
            let open = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            for i in 0..5000u32 {
                s.put(
                    "bench/kv",
                    &i.to_be_bytes(),
                    format!("value {i} {}", "x".repeat(100)).as_bytes(),
                )
                .unwrap();
            }
            let kv = t.elapsed().as_secs_f64() * 1e3;
            let mut seed = 0x9e3779b97f4a7c15u64;
            let t = Instant::now();
            for chunk in 0..100 {
                let rows: Vec<VectorRow> = (0..100)
                    .map(|i| {
                        let n = chunk * 100 + i;
                        VectorRow {
                            id: format!("n{n}"),
                            embedding: rand_vec(&mut seed),
                            payload: serde_json::json!({
                                "title": format!("note {n} {}", words[n % 10]),
                                "body_md": format!("{} {} {}", words[n % 10], words[(n / 10) % 10], words[(n / 100) % 10]),
                            }),
                        }
                    })
                    .collect();
                s.upsert(NOTES_TABLE, &rows).unwrap();
            }
            let ins = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            for _ in 0..100 {
                let q = rand_vec(&mut seed);
                assert_eq!(
                    VectorStore::search(&s, NOTES_TABLE, &q, 10).unwrap().len(),
                    10
                );
            }
            let knn = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            for i in 0..100 {
                let hits = TextSearch::search(&s, NOTES_TABLE, words[i % 10], 20).unwrap();
                assert!(!hits.is_empty());
            }
            let fts = t.elapsed().as_secs_f64() * 1e3;
            // The cold case: a write between queries resets every WAL
            // reader's page cache, so each KNN reads the table afresh.
            let t = Instant::now();
            for i in 0..20u32 {
                s.put("bench/kv", &i.to_be_bytes(), b"rewritten").unwrap();
                let q = rand_vec(&mut seed);
                assert_eq!(
                    VectorStore::search(&s, NOTES_TABLE, &q, 10).unwrap().len(),
                    10
                );
            }
            let cold = t.elapsed().as_secs_f64() * 1e3 / 20.0;
            let bytes = s.size_on_disk() as f64 / 1e6;
            drop(s);
            cleanup(&db);
            by_config[cfg].push([open, kv, ins, knn, fts, cold, bytes]);
        }
    }
    for (label, runs) in labels.into_iter().zip(by_config) {
        let mut med = [0f64; 7];
        for (i, m) in med.iter_mut().enumerate() {
            let mut col: Vec<f64> = runs.iter().map(|r| r[i]).collect();
            col.sort_by(|a, b| a.partial_cmp(b).unwrap());
            *m = col[1];
        }
        results.push((label, med));
    }
    println!(
        "{:<18} {:>9} {:>11} {:>14} {:>12} {:>11} {:>16} {:>8}",
        "config",
        "open ms",
        "5k kv ms",
        "10k vec ins ms",
        "100 knn ms",
        "100 fts ms",
        "knn after write",
        "MB"
    );
    for (label, m) in &results {
        println!(
            "{:<18} {:>9.2} {:>11.1} {:>14.1} {:>12.1} {:>11.2} {:>13.1} ms {:>8.1}",
            label, m[0], m[1], m[2], m[3], m[4], m[5], m[6]
        );
    }
    let base = results[0].1;
    for (label, m) in &results[1..] {
        println!(
            "{label}: open {:+.0}%  kv {:+.0}%  insert {:+.0}%  knn {:+.0}%  fts {:+.0}%  knn after write {:+.0}%",
            (m[0] / base[0] - 1.0) * 100.0,
            (m[1] / base[1] - 1.0) * 100.0,
            (m[2] / base[2] - 1.0) * 100.0,
            (m[3] / base[3] - 1.0) * 100.0,
            (m[4] / base[4] - 1.0) * 100.0,
            (m[5] / base[5] - 1.0) * 100.0,
        );
    }
}
