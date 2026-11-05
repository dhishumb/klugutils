//! Export / import over temp dirs, fake key providers per "Mac".

use super::*;
use crate::encrypt_migration::{PLAINTEXT_HEADER, key_opens};
use crate::key::tests::FakeKeys;
use crate::sqlite_store::SqliteStore;
use crate::traits::{KvStore, TextSearch, VectorRow, VectorStore};
use crate::{NOTES_TABLE, key::DbKey};

const PASS: &str = "correct horse battery staple";

fn tmp_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kludge-xfer-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pass(s: &str) -> Passphrase {
    Passphrase::new(s.to_string())
}

/// A store at `db` under the key `fake` mints for it, holding notes and
/// a collection.
fn source(db: &Path, fake: &FakeKeys) -> DbKey {
    let (k, _) = crate::encrypt_migration::prepare(db, fake, &|| None).unwrap();
    let s = SqliteStore::open_keyed(db, &k).unwrap();
    s.put("http/collections", b"api", br#"{"name":"api"}"#)
        .unwrap();
    s.put("editor/workspaces", b"w", b"x").unwrap();
    let rows: Vec<VectorRow> = (0..5)
        .map(|i| VectorRow {
            id: format!("n{i}"),
            embedding: vec![i as f32 + 1.0, 1.0, 0.5, 0.25],
            payload: serde_json::json!({"title": format!("Runbook {i}"), "body_md": "rotate the keys"}),
        })
        .collect();
    s.upsert(NOTES_TABLE, &rows).unwrap();
    k
}

fn counts(db: &Path, key: &DbKey) -> BTreeMap<String, u64> {
    let c = keyed(db, key).unwrap();
    table_counts(&c, "main").unwrap()
}

#[test]
fn export_then_import_on_another_mac_keeps_every_row() {
    let a = tmp_dir("a");
    let b = tmp_dir("b");
    let (mac_a, mac_b) = (FakeKeys::default(), FakeKeys::default());
    let db_a = a.join("kludge.db");
    let key_a = source(&db_a, &mac_a);
    let file = a.join("move.kludge");
    let out = export(&db_a, &key_a, &file, &pass(PASS)).unwrap();
    assert_eq!(out.backup, None);
    let want = counts(&db_a, &key_a);
    assert_eq!((out.tables, out.rows), totals(&want));

    // The export is not plaintext and the store's raw key does not open it.
    let head = std::fs::read(&file).unwrap();
    assert_ne!(&head[..16], PLAINTEXT_HEADER);
    assert!(!key_opens(&file, &key_a).unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // No temp file left beside it.
    let names: Vec<String> = std::fs::read_dir(&a)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n.contains(".tmp-")), "{names:?}");

    // An existing file is refused.
    let e = export(&db_a, &key_a, &file, &pass(PASS)).unwrap_err();
    assert_eq!(
        e,
        format!("kludge: db export: {} already exists", file.display())
    );

    let db_b = b.join("kludge.db");
    let got = import(&file, &pass(PASS), &db_b, &mac_b, false, "20261105T120000Z").unwrap();
    assert_eq!((got.tables, got.rows), (out.tables, out.rows));
    assert_eq!(got.backup, None);
    let key_b = mac_b.get(&crate::key::account_for(&db_b)).unwrap().unwrap();
    assert!(!key_b.same_as(&key_a), "each Mac has its own key");
    assert_eq!(counts(&db_b, &key_b), want);
    let s = SqliteStore::open_keyed(&db_b, &key_b).unwrap();
    assert_eq!(
        VectorStore::search(&s, NOTES_TABLE, &[3.0, 1.0, 0.5, 0.25], 1).unwrap()[0].id,
        "n2"
    );
    assert_eq!(
        TextSearch::search(&s, NOTES_TABLE, "rotate", 10)
            .unwrap()
            .len(),
        5
    );
    drop(s);
    assert!(!key_opens(&db_b, &key_a).unwrap());
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_wrong_passphrase_is_refused_and_the_store_untouched() {
    let a = tmp_dir("wrong");
    let fake = FakeKeys::default();
    let db = a.join("kludge.db");
    let key = source(&db, &fake);
    let file = a.join("x.kludge");
    export(&db, &key, &file, &pass(PASS)).unwrap();
    let store = a.join("other").join("kludge.db");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    let other = FakeKeys::default();
    let okey = source(&store, &other);
    drop(okey);
    let bytes = std::fs::read(&store).unwrap();
    let e = import(
        &file,
        &pass("not the passphrase at all"),
        &store,
        &other,
        true,
        "s",
    )
    .unwrap_err();
    assert_eq!(e, IMPORT_WRONG_PASSPHRASE);
    assert_eq!(
        e,
        "kludge: db import: wrong passphrase or not a kludge export"
    );
    assert_eq!(std::fs::read(&store).unwrap(), bytes, "byte-identical");
    assert!(!backup_path(&store, "s").exists());
    // Not an export at all: the same line.
    let junk = a.join("junk");
    std::fs::write(&junk, vec![7u8; 8192]).unwrap();
    assert_eq!(
        import(&junk, &pass(PASS), &store, &other, true, "s").unwrap_err(),
        IMPORT_WRONG_PASSPHRASE
    );
    assert_eq!(std::fs::read(&store).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn a_store_with_data_needs_replace_which_keeps_a_backup() {
    let a = tmp_dir("replace");
    let (mac_a, mac_b) = (FakeKeys::default(), FakeKeys::default());
    let db_a = a.join("src").join("kludge.db");
    std::fs::create_dir_all(db_a.parent().unwrap()).unwrap();
    let key_a = source(&db_a, &mac_a);
    let file = a.join("move.kludge");
    export(&db_a, &key_a, &file, &pass(PASS)).unwrap();

    let db_b = a.join("dst").join("kludge.db");
    std::fs::create_dir_all(db_b.parent().unwrap()).unwrap();
    let key_b = {
        let (k, _) = crate::encrypt_migration::prepare(&db_b, &mac_b, &|| None).unwrap();
        let s = SqliteStore::open_keyed(&db_b, &k).unwrap();
        s.put("config/docs", b"config", b"[ui]\n").unwrap();
        k
    };
    let before = std::fs::read(&db_b).unwrap();
    let stamp = "20261105T120000Z";
    let backup = backup_path(&db_b, stamp);
    let e = import(&file, &pass(PASS), &db_b, &mac_b, false, stamp).unwrap_err();
    assert_eq!(
        e,
        format!(
            "kludge: db import: the store already has data; use --replace (the current store is kept as {})",
            backup.display()
        )
    );
    assert_eq!(std::fs::read(&db_b).unwrap(), before);

    let sets_before = mac_b.sets.lock().unwrap().len();
    let got = import(&file, &pass(PASS), &db_b, &mac_b, true, stamp).unwrap();
    assert_eq!(got.backup.as_deref(), Some(backup.as_path()));
    assert_eq!(
        mac_b.sets.lock().unwrap().len(),
        sets_before,
        "this Mac's key is reused"
    );
    // The backup is the old store, still under the old key.
    let s = SqliteStore::open_keyed(&backup, &key_b).unwrap();
    assert_eq!(
        s.get("config/docs", b"config").unwrap().as_deref(),
        Some(&b"[ui]\n"[..])
    );
    drop(s);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(counts(&db_b, &key_b), counts(&db_a, &key_a));
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn a_store_this_mac_cannot_open_is_kept_aside_and_a_key_minted() {
    let a = tmp_dir("lost");
    let mac_a = FakeKeys::default();
    let db_a = a.join("src").join("kludge.db");
    std::fs::create_dir_all(db_a.parent().unwrap()).unwrap();
    let key_a = source(&db_a, &mac_a);
    let file = a.join("move.kludge");
    export(&db_a, &key_a, &file, &pass(PASS)).unwrap();
    // A store encrypted under a key this Mac's Keychain does not have.
    let db_b = a.join("dst").join("kludge.db");
    drop(SqliteStore::open_keyed(&db_b, &DbKey::from_bytes([5u8; 32])).unwrap());
    let mac_b = FakeKeys::default();
    let got = import(&file, &pass(PASS), &db_b, &mac_b, false, "st").unwrap();
    assert_eq!(got.backup, Some(backup_path(&db_b, "st")));
    assert_eq!(
        mac_b.sets.lock().unwrap().len(),
        1,
        "minted once the path was clear"
    );
    let key_b = mac_b.get(&crate::key::account_for(&db_b)).unwrap().unwrap();
    assert_eq!(counts(&db_b, &key_b), counts(&db_a, &key_a));
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn seeded_rows_are_not_user_data() {
    let a = tmp_dir("empty");
    let db = a.join("kludge.db");
    let s = SqliteStore::open_keyed(&db, &DbKey::test_key()).unwrap();
    let kv: crate::KvHandle = std::sync::Arc::new(s);
    crate::EnvStore::new(kv.clone()).prepare();
    kv.put("chat/help_vectors", b"k", b"blob").unwrap();
    kv.put("kg/meta", b"version", b"6").unwrap();
    let c = keyed(&db, &DbKey::test_key()).unwrap();
    assert!(!has_user_data(&c, "main").unwrap());
    let env = crate::EnvStore::new(kv.clone());
    let mut dev = env.load("dev").unwrap().unwrap();
    dev.set(crate::Section::Http, "BASE_URL", "https://x");
    env.save(&dev).unwrap();
    assert!(has_user_data(&c, "main").unwrap());
    drop(c);
    drop(kv);
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn the_passphrase_never_shows() {
    let p = pass(PASS);
    assert_eq!(format!("{p:?}"), "Passphrase(****)");
    assert!(!p.long_enough() || PASS.len() >= PASSPHRASE_MIN_CHARS);
    assert!(!pass("short").long_enough());
    assert!(pass("twelve chars").long_enough());
    // 11 two-byte characters and a digit: 12 characters, 23 bytes.
    let e_acute = char::from_u32(0xe9).unwrap();
    let wide: String = std::iter::repeat_n(e_acute, 11).chain(['1']).collect();
    assert!(pass(&wide).long_enough(), "characters, not bytes");
    assert!(!pass(&wide[..wide.len() - 3]).long_enough());
    assert!(p.same_as(&pass(PASS)) && !p.same_as(&pass("other")));
    assert_eq!(
        PASSPHRASE_TOO_SHORT,
        "kludge: the passphrase needs at least 12 characters"
    );
    assert_eq!(
        IMPORT_NEEDS_SERVER_STOPPED,
        "kludge: db import needs the server stopped; run: kludge server stop"
    );
    assert_eq!(
        IMPORT_STORE_HAS_DATA,
        "kludge: db import: the store already has data; use --replace (the current store is kept as <path>)"
    );
}
