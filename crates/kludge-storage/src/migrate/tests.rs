use super::*;
use std::time::Duration;

fn tmp_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "kludge-migrate-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Nothing in `crates/*/src` but this file and the old store's reader
/// mentions the old store (a word *starting* with "lance", any case - so
/// "balance" and "glance" are fine).
#[test]
fn nothing_outside_the_migrator_names_the_old_store() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for c in std::fs::read_dir(crates).unwrap().flatten() {
        let src = c.path().join("src");
        if src.is_dir() {
            walk(&src, &mut files);
        }
    }
    assert!(files.len() > 50, "found the sources: {}", files.len());
    let exempt = ["migrate.rs", "lance_store.rs"];
    let needle = ['l', 'a', 'n', 'c', 'e'].iter().collect::<String>();
    let mut hits = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_str().unwrap();
        let in_migrate_dir = f.parent().is_some_and(|p| p.ends_with("migrate"));
        if exempt.contains(&name) || in_migrate_dir {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        for (i, line) in text.lines().enumerate() {
            let low = line.to_lowercase();
            let mut from = 0;
            while let Some(at) = low[from..].find(&needle) {
                let at = from + at;
                let prev = low[..at].chars().next_back();
                if !prev.is_some_and(|c| c.is_ascii_alphabetic()) {
                    hits.push(format!("{}:{}: {}", f.display(), i + 1, line.trim()));
                    break;
                }
                from = at + needle.len();
            }
        }
    }
    assert!(
        hits.is_empty(),
        "the old store named outside the migrator:\n{}",
        hits.join("\n")
    );
}

#[test]
fn stamps_are_utc_calendar_times() {
    let at = |s: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
    assert_eq!(stamp(at(0)), "19700101-000000");
    assert_eq!(stamp(at(951_782_400)), "20000229-000000");
    assert_eq!(stamp(at(1_791_000_123)), "20261003-040203");
}

#[test]
fn the_old_directory_sits_beside_the_database() {
    let p = StorePaths::at("/x/y/kludge.db");
    assert_eq!(p.legacy, PathBuf::from("/x/y/lance"));
}

#[test]
fn a_store_with_no_old_directory_opens_as_is() {
    let dir = tmp_dir("plain");
    let paths = StorePaths::at(dir.join("kludge.db"));
    let o = open_with(&paths, &MigrateOptions::default()).unwrap();
    assert!(o.notes.is_empty());
    assert!(o.sqlite.is_some());
    o.kv.put("t", b"k", b"v").unwrap();
    assert!(o.describe().contains("kludge.db"));
    drop(o);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_refuses_what_is_missing_or_in_the_way() {
    let dir = tmp_dir("restore-refuse");
    let paths = StorePaths::at(dir.join("kludge.db"));
    assert!(restore_backup(&dir.join("nope"), &paths).is_err());
    std::fs::create_dir_all(dir.join("lance.bak-1")).unwrap();
    std::fs::create_dir_all(&paths.legacy).unwrap();
    assert!(
        restore_backup(&dir.join("lance.bak-1"), &paths)
            .unwrap_err()
            .contains("move it away")
    );
    assert_eq!(backups(&paths), vec![dir.join("lance.bak-1")]);
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "lance-migrate")]
mod with_the_old_store {
    use super::*;
    use crate::traits::{KvStore, VectorRow, VectorStore};
    use crate::{HTTP_HISTORY_BODY_TABLE, HTTP_HISTORY_TABLE, NOTES_TABLE};
    use std::time::Instant;

    const DIM: usize = 8;

    fn emb(i: usize) -> Vec<f32> {
        // Distinct directions: row i is closest to itself.
        (0..DIM)
            .map(|d| {
                ((i * 7 + d * 13) % 17) as f32
                    + if d == i % DIM { 40.0 } else { 0.0 }
                    + i as f32 / 97.0
            })
            .collect()
    }

    /// A KV table's name and rows.
    type KvTable = (String, Vec<(Vec<u8>, Vec<u8>)>);

    /// What the fixture wrote, to compare the new store against.
    struct Fixture {
        kv: Vec<KvTable>,
        vectors: Vec<(String, Vec<VectorRow>)>,
    }

    /// A 3.x store with every table kind: text and binary KV values,
    /// 2,000 rows in one table, an empty table, 500 vectors whose payload
    /// holds every JSON type, three notes, an HTTP history entry.
    fn build(dir: &Path) -> Fixture {
        let old = LanceStore::open_owned(dir.to_path_buf()).unwrap();
        let mut kv = Vec::new();
        let big: Vec<(Vec<u8>, Vec<u8>)> = (0..2000u32)
            .map(|i| {
                (
                    format!("k/{i:05}").into_bytes(),
                    format!("value {i} {}", "x".repeat((i % 50) as usize)).into_bytes(),
                )
            })
            .collect();
        old.put_batch("big/table", &big).unwrap();
        kv.push(("big/table".to_string(), big));
        let bin: Vec<(Vec<u8>, Vec<u8>)> = vec![
            (vec![0, 1, 2, 255], vec![0xff, 0x00, 0xfe, 0x80]),
            (vec![0xc3, 0x28], (0..=255u8).collect()),
            (b"plain".to_vec(), Vec::new()),
        ];
        for (k, v) in &bin {
            old.put("bin", k, v).unwrap();
        }
        kv.push(("bin".to_string(), bin));
        let docs = vec![(b"config".to_vec(), b"[editor]\nleader = \" \"\n".to_vec())];
        old.put("config/docs", &docs[0].0, &docs[0].1).unwrap();
        kv.push(("config/docs".to_string(), docs));
        old.put("empty", b"gone", b"soon").unwrap();
        <LanceStore as KvStore>::clear(&old, "empty").unwrap();
        kv.push(("empty".to_string(), Vec::new()));
        let hk = 1_760_000_000_000_000i64.to_be_bytes().to_vec();
        let entry = br#"{"ts":1760000000000000,"method":"POST","url":"https://api.example.com/orders","status":201}"#.to_vec();
        old.put(HTTP_HISTORY_TABLE, &hk, &entry).unwrap();
        old.put(HTTP_HISTORY_BODY_TABLE, &hk, b"{\"order\":\"quixotic-42\"}")
            .unwrap();
        kv.push((HTTP_HISTORY_TABLE.to_string(), vec![(hk.clone(), entry)]));
        kv.push((
            HTTP_HISTORY_BODY_TABLE.to_string(),
            vec![(hk, b"{\"order\":\"quixotic-42\"}".to_vec())],
        ));

        let chunks: Vec<VectorRow> = (0..500)
            .map(|i| VectorRow {
                id: format!("chunk-{i:04}"),
                embedding: emb(i),
                payload: serde_json::json!({
                    "null": null, "yes": true, "no": false, "int": i, "neg": -7,
                    "float": 0.125 + i as f64, "big": 9_007_199_254_740_993u64,
                    "text": format!("caf\u{e9} \"quoted\" line\nbreak {i}"),
                    "list": [1, "two", [3.5], {"four": null}],
                    "obj": {"nested": {"deep": [true, false]}},
                }),
            })
            .collect();
        <LanceStore as VectorStore>::upsert(&old, "coder/index/chunks", &chunks).unwrap();
        let notes: Vec<VectorRow> = [
            ("n1", "Packing list", "passport, charger and the zephyr jacket"),
            ("n2", "Recipes", "sourdough with rye"),
            ("n3", "Ideas", "a tiny terminal workbench"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (id, title, body))| VectorRow {
            id: id.to_string(),
            embedding: emb(1000 + i),
            payload: serde_json::json!({"title": title, "body_md": body, "tags": ["t"], "updated_at": 1}),
        })
        .collect();
        <LanceStore as VectorStore>::upsert(&old, NOTES_TABLE, &notes).unwrap();
        Fixture {
            kv,
            vectors: vec![
                ("coder/index/chunks".to_string(), chunks),
                (NOTES_TABLE.to_string(), notes),
            ],
        }
    }

    fn check_copied(f: &Fixture, o: &OpenedStore) {
        let s = o.sqlite.as_ref().expect("on the new store");
        let mut want_tables: Vec<String> = f.kv.iter().map(|(t, _)| t.clone()).collect();
        want_tables.extend(f.vectors.iter().map(|(t, _)| t.clone()));
        want_tables.sort();
        assert_eq!(s.tables().unwrap(), want_tables);
        for (t, rows) in &f.kv {
            let mut want = rows.clone();
            want.sort();
            assert_eq!(s.iter(t, 0, usize::MAX).unwrap(), want, "table {t}");
        }
        for (t, rows) in &f.vectors {
            let mut got = s.vector_rows_raw(t).unwrap();
            got.sort_by(|a, b| a.0.cmp(&b.0));
            let mut want: Vec<&VectorRow> = rows.iter().collect();
            want.sort_by(|a, b| a.id.cmp(&b.id));
            assert_eq!(got.len(), rows.len(), "{t}");
            for (r, (id, e, p)) in want.iter().zip(&got) {
                assert_eq!(&r.id, id);
                assert_eq!(&r.embedding, e);
                assert_eq!(&r.payload.to_string(), p, "payload text verbatim");
                let back: serde_json::Value = serde_json::from_str(p).unwrap();
                assert_eq!(&back, &r.payload);
            }
            for r in rows.iter().step_by(37) {
                let hit = <SqliteStore as VectorStore>::search(s, t, &r.embedding, 1).unwrap();
                assert_eq!(hit[0].id, r.id, "top-1 of {t}/{}", r.id);
            }
        }
        let ts = s.text_search().unwrap();
        assert_eq!(
            ts.search(NOTES_TABLE, "zephyr", 5).unwrap()[0].id,
            "n1",
            "a body word"
        );
        assert_eq!(
            ts.search(HTTP_HISTORY_TABLE, "quixotic", 5).unwrap().len(),
            1
        );
    }

    #[test]
    fn the_first_start_migrates_verifies_and_keeps_a_backup() {
        let dir = tmp_dir("first");
        let paths = StorePaths::at(dir.join("kludge.db"));
        let fixture = build(&paths.legacy);
        let t = Instant::now();
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        let took = t.elapsed();
        eprintln!(
            "measure: migration of the fixture (2,000 + 6 KV rows, 503 vectors): {took:?}; {:?} / {:?}",
            o.notes, o.log
        );
        assert_eq!(o.notes.len(), 1, "{:?}", o.notes);
        let line = &o.notes[0];
        assert!(
            line.starts_with("migrated 8 tables (2006 rows), 503 vectors from Lance; backup at "),
            "{line}"
        );
        assert!(o.log[0].contains("verified row counts"), "{:?}", o.log);
        assert!(o.log[0].contains("top-1 of 23 sampled"), "{:?}", o.log);
        check_copied(&fixture, &o);
        let s = o.sqlite.clone().unwrap();
        let record: serde_json::Value =
            serde_json::from_str(&s.meta_get(MIGRATED_KEY).unwrap().unwrap()).unwrap();
        assert_eq!(record["kv_rows"], 2006);
        assert_eq!(record["vectors"], 503);
        assert!(!paths.legacy.exists(), "the old directory moved");
        let b = backups(&paths);
        assert_eq!(b.len(), 1);
        assert_eq!(record["backup"], b[0].display().to_string());
        assert!(
            b[0].join("big__sep__table.lance").is_dir(),
            "the backup is the old store"
        );
        assert!(!with_suffix(&paths.db, ".partial").exists());
        assert!(!with_suffix(&paths.db, ".migrating").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&paths.db).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(s);
        drop(o);
        // A second start does nothing.
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        assert!(o.notes.is_empty(), "{:?}", o.notes);
        assert_eq!(backups(&paths).len(), 1);
        check_copied(&fixture, &o);
        drop(o);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn corrupt(s: &SqliteStore) {
        s.put("big/table", b"k/00042", b"not what was there")
            .unwrap();
    }

    #[test]
    fn a_failed_verification_rolls_back_and_stays_on_the_old_store() {
        let dir = tmp_dir("fail");
        let paths = StorePaths::at(dir.join("kludge.db"));
        let fixture = build(&paths.legacy);
        let opts = MigrateOptions {
            tamper: Some(corrupt),
            ..MigrateOptions::default()
        };
        let o = open_with(&paths, &opts).unwrap();
        assert!(o.sqlite.is_none());
        assert_eq!(
            o.notes,
            vec![
                "migration failed: verify `big/table`: key `k/00042`: the value differs; \
                 still on Lance, run kludge migrate-lance"
                    .to_string()
            ]
        );
        assert!(paths.legacy.is_dir(), "the old store is untouched");
        assert!(!paths.db.exists());
        assert!(
            !with_suffix(&paths.db, ".partial").exists(),
            "the partial copy went"
        );
        assert!(backups(&paths).is_empty());
        // Still serving the old data.
        let (k, v) = &fixture.kv[0].1[7];
        assert_eq!(o.kv.get("big/table", k).unwrap().as_ref(), Some(v));
        assert_eq!(o.vec.count(NOTES_TABLE).unwrap(), 3);
        assert!(o.describe().contains("not migrated"));
        drop(o);
        // The failure stands: the next open stays on Lance, no retry (a CLI
        // command must not migrate under a server running on the old store).
        assert!(last_failure(&paths).unwrap().contains("the value differs"));
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        assert!(o.sqlite.is_none());
        assert!(
            o.notes[0].starts_with("the last migration failed: verify `big/table`"),
            "{:?}",
            o.notes
        );
        assert!(!with_suffix(&paths.db, ".partial").exists());
        drop(o);
        // `kludge migrate-lance` (by hand) succeeds and clears it.
        let r = migrate(&paths.legacy, &paths.db, &MigrateOptions::default()).unwrap();
        assert!(r.backup.is_some());
        assert!(last_failure(&paths).is_none());
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        assert!(o.notes.is_empty(), "{:?}", o.notes);
        check_copied(&fixture, &o);
        drop(o);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn verify_only_reports_and_writes_nothing() {
        let dir = tmp_dir("verify");
        let paths = StorePaths::at(dir.join("kludge.db"));
        build(&paths.legacy);
        let opts = MigrateOptions {
            verify_only: true,
            ..MigrateOptions::default()
        };
        let r = migrate(&paths.legacy, &paths.db, &opts).unwrap();
        assert!(r.verify_only);
        assert_eq!((r.kv_rows, r.vectors), (2006, 503));
        assert!(
            r.summary()
                .starts_with("verified 8 tables (2006 rows), 503 vectors"),
            "{}",
            r.summary()
        );
        assert!(!paths.db.exists());
        assert!(!with_suffix(&paths.db, ".partial").exists());
        assert!(paths.legacy.is_dir());
        assert!(backups(&paths).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_restored_backup_migrates_again() {
        let dir = tmp_dir("restore");
        let paths = StorePaths::at(dir.join("kludge.db"));
        let fixture = build(&paths.legacy);
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        o.kv.put("written/after", b"k", b"v").unwrap();
        drop(o);
        let b = backups(&paths).remove(0);
        let lines = restore_backup(&b, &paths).unwrap();
        assert!(lines[0].starts_with("moved "), "{lines:?}");
        assert!(lines[1].starts_with("restored "), "{lines:?}");
        assert!(paths.legacy.is_dir());
        assert!(!paths.db.exists());
        let aside: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("kludge.db.bak-")
            })
            .collect();
        assert_eq!(aside.len(), 1, "the database was kept, not deleted");
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        assert!(o.notes[0].starts_with("migrated "), "{:?}", o.notes);
        check_copied(&fixture, &o);
        assert_eq!(
            o.kv.get("written/after", b"k").unwrap(),
            None,
            "back to the old data"
        );
        drop(o);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_database_holding_data_is_only_replaced_with_force() {
        let dir = tmp_dir("force");
        let paths = StorePaths::at(dir.join("kludge.db"));
        let fixture = build(&paths.legacy);
        {
            let s = SqliteStore::open(&paths.db).unwrap();
            s.put("env/profiles", b"local", b"{}").unwrap();
        }
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        assert!(o.notes[0].contains("already holds data"), "{:?}", o.notes);
        assert!(
            o.notes[0].contains("migrate-lance --force"),
            "{:?}",
            o.notes
        );
        drop(o);
        assert!(paths.legacy.is_dir());
        let e = migrate(&paths.legacy, &paths.db, &MigrateOptions::default()).unwrap_err();
        assert!(e.contains("--force"), "{e}");
        let force = MigrateOptions {
            force: true,
            ..MigrateOptions::default()
        };
        let r = migrate(&paths.legacy, &paths.db, &force).unwrap();
        assert!(r.backup.is_some());
        let o = open_with(&paths, &MigrateOptions::default()).unwrap();
        assert!(o.notes.is_empty());
        check_copied(&fixture, &o);
        drop(o);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Measurement (`cargo test -p kludge-storage --features lance-migrate
    /// --release probe_search_old_vs_new -- --ignored --nocapture`): top-10
    /// cosine over 10,000 x 384 in the old store and in vec0.
    #[test]
    #[ignore]
    fn probe_search_old_vs_new() {
        let dir = tmp_dir("probe");
        let old = LanceStore::open_owned(dir.join("lance")).unwrap();
        let new = SqliteStore::open(dir.join("kludge.db")).unwrap();
        let dim = 384;
        let mut x: u64 = 0x9e3779b97f4a7c15;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % 2000) as f32 / 1000.0 - 1.0
        };
        let rows: Vec<VectorRow> = (0..10_000)
            .map(|i| VectorRow {
                id: format!("c{i}"),
                embedding: (0..dim).map(|_| rnd()).collect(),
                payload: serde_json::json!({"path": format!("src/f{i}.rs"), "content": "fn x() {}"}),
            })
            .collect();
        for chunk in rows.chunks(1000) {
            <LanceStore as VectorStore>::upsert(&old, "c", chunk).unwrap();
            <SqliteStore as VectorStore>::upsert(&new, "c", chunk).unwrap();
        }
        let q: Vec<f32> = (0..dim).map(|_| rnd()).collect();
        let median = |f: &dyn Fn() -> Vec<String>| {
            let mut v: Vec<f64> = (0..20)
                .map(|_| {
                    let t = Instant::now();
                    std::hint::black_box(f());
                    t.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[10]
        };
        let a = <LanceStore as VectorStore>::search(&old, "c", &q, 10).unwrap();
        let b = <SqliteStore as VectorStore>::search(&new, "c", &q, 10).unwrap();
        let ids = |h: &[crate::SearchHit]| h.iter().map(|h| h.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&a), ids(&b), "the same top-10");
        let mo = median(&|| ids(&<LanceStore as VectorStore>::search(&old, "c", &q, 10).unwrap()));
        let mn = median(&|| ids(&<SqliteStore as VectorStore>::search(&new, "c", &q, 10).unwrap()));
        println!(
            "top-10 cosine over 10k x {dim}: old store median {mo:.2} ms, vec0 median {mn:.2} ms"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A work-scale 3.x store with history, for an out-of-process check of
/// the migrator: `KLUDGE_STRESS_DIR=<dir> cargo test -p kludge-storage
/// --features lance-migrate build_stress_fixture -- --ignored --nocapture`
/// writes `<dir>/lance` (overwrites, deletes, clears, many versions, 30k
/// vectors, multi-MB bodies, binary keys) and `<dir>/manifest.json`, the
/// state it should hold afterwards (`fnv1a64` of every value / payload /
/// embedding). Migrate it with the binary, then compare the database
/// against the manifest and the Lance files with an independent reader.
#[cfg(feature = "lance-migrate")]
mod stress {
    use super::*;
    use crate::NOTES_TABLE;
    use crate::traits::{KvStore, VectorRow, VectorStore};
    use std::collections::BTreeMap;
    use std::time::Instant;

    fn fnv(b: &[u8]) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        for x in b {
            h ^= *x as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    }

    fn emb_bytes(e: &[f32]) -> Vec<u8> {
        e.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn f(&mut self) -> f32 {
            (self.below(2000) as f32) / 1000.0 - 1.0
        }
        fn bytes(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.below(256) as u8).collect()
        }
        fn emb(&mut self, dim: usize) -> Vec<f32> {
            (0..dim).map(|_| self.f()).collect()
        }
    }

    #[test]
    #[ignore]
    fn build_stress_fixture() {
        let Ok(dir) = std::env::var("KLUDGE_STRESS_DIR") else {
            eprintln!("KLUDGE_STRESS_DIR not set; skipped");
            return;
        };
        let dir = PathBuf::from(dir);
        let lance_dir = dir.join("lance");
        let _ = std::fs::remove_dir_all(&lance_dir);
        std::fs::create_dir_all(&lance_dir).unwrap();
        let old = LanceStore::open_owned(lance_dir.clone()).unwrap();
        let mut rng = Rng(0x9e3779b97f4a7c15);
        let mut kv: BTreeMap<String, BTreeMap<Vec<u8>, Vec<u8>>> = BTreeMap::new();
        let mut vec: BTreeMap<String, BTreeMap<String, (String, Vec<f32>)>> = BTreeMap::new();
        let t0 = Instant::now();

        // http/history + bodies: 20,000 time-keyed entries in 20 batches,
        // bodies of 0..8 KB, five of 1-6 MB, some binary; then deletes.
        let mut hist = BTreeMap::new();
        let mut bodies = BTreeMap::new();
        for b in 0..20u64 {
            let mut rows = Vec::new();
            let mut brows = Vec::new();
            for i in 0..1000u64 {
                let n = b * 1000 + i;
                let key = (1_700_000_000_000_000i64 + n as i64 * 1_000_003)
                    .to_be_bytes()
                    .to_vec();
                let method = ["GET", "POST", "PUT", "DELETE"][(n % 4) as usize];
                let status = [200, 201, 404, 500][(n % 4) as usize];
                let entry = serde_json::json!({
                    "ts": 1_700_000_000_000_000i64 + n as i64 * 1_000_003,
                    "method": method,
                    "url": format!("https://api.work.example.com/v{}/orders/{n}?page={}", n % 3, n % 17),
                    "status": status,
                    "headers": {"content-type": "application/json", "x-request-id": format!("{:032x}", rng.next())},
                    "elapsed_ms": n % 900,
                })
                .to_string()
                .into_bytes();
                let body = match n {
                    7 => rng.bytes(6 * 1024 * 1024),
                    1234 => format!("{{\"big\":\"{}\"}}", "y".repeat(3 * 1024 * 1024)).into_bytes(),
                    5000 | 9999 | 15000 => rng.bytes(1024 * 1024 + n as usize),
                    _ if n % 97 == 0 => Vec::new(),
                    _ if n % 11 == 0 => rng.bytes((n % 8192) as usize),
                    _ => format!("{{\"n\":{n},\"items\":[{}],\"text\":\"caf\u{e9} \u{1F600} line\\nbreak\"}}", "1,".repeat((n % 2000) as usize)).into_bytes(),
                };
                rows.push((key.clone(), entry.clone()));
                brows.push((key.clone(), body.clone()));
                hist.insert(key.clone(), entry);
                bodies.insert(key, body);
            }
            old.put_batch("http/history", &rows).unwrap();
            old.put_batch("http/history_body", &brows).unwrap();
        }
        // Overwrite 300 entries (a re-run), delete 500 by prefix and 50 by key.
        for n in (0..20000u64).step_by(67).take(300) {
            let key = (1_700_000_000_000_000i64 + n as i64 * 1_000_003)
                .to_be_bytes()
                .to_vec();
            let v = format!(
                "{{\"ts\":{},\"method\":\"GET\",\"url\":\"https://rerun/{n}\",\"status\":204}}",
                n
            )
            .into_bytes();
            old.put("http/history", &key, &v).unwrap();
            hist.insert(key, v);
        }
        let mut prefixes: Vec<Vec<u8>> = Vec::new();
        for k in hist.keys().skip(3000).take(500) {
            prefixes.push(k.clone());
        }
        for (i, k) in prefixes.iter().enumerate() {
            if i < 450 {
                continue;
            }
            KvStore::delete_row(&old, "http/history", k).unwrap();
            KvStore::delete_row(&old, "http/history_body", k).unwrap();
            hist.remove(k);
            bodies.remove(k);
        }
        let p6 = prefixes[0][..6].to_vec();
        let removed: Vec<Vec<u8>> = hist
            .keys()
            .filter(|k| k.starts_with(&p6))
            .cloned()
            .collect();
        let n1 = old.delete_where_prefix("http/history", &p6).unwrap();
        let n2 = old.delete_where_prefix("http/history_body", &p6).unwrap();
        assert_eq!(n1, removed.len());
        assert_eq!(n2, removed.len());
        for k in &removed {
            hist.remove(k);
            bodies.remove(k);
        }
        eprintln!(
            "history: {} rows ({} removed by prefix) at {:?}",
            hist.len(),
            removed.len(),
            t0.elapsed()
        );
        kv.insert("http/history".into(), hist);
        kv.insert("http/history_body".into(), bodies);

        // Big collections overwritten three times; chat transcripts.
        let mut coll = BTreeMap::new();
        for i in 0..40u64 {
            let key = format!("col-{i:03}").into_bytes();
            for rev in 0..3u64 {
                let v = format!(
                    "{{\"name\":\"Collection {i}\",\"rev\":{rev},\"items\":\"{}\"}}",
                    "x".repeat((50_000 + i as usize * 3_000) as usize)
                )
                .into_bytes();
                old.put("http/collections", &key, &v).unwrap();
                coll.insert(key.clone(), v);
            }
        }
        kv.insert("http/collections".into(), coll);
        let mut chat = BTreeMap::new();
        let mut rows = Vec::new();
        for i in 0..50u64 {
            let key = format!("conv/{:016x}", 0x1000 + i).into_bytes();
            let v = format!(
                "[{{\"role\":\"user\",\"text\":\"{}\"}}]",
                "hello \u{00e9}\u{00e8} ".repeat(8_000)
            )
            .into_bytes();
            rows.push((key.clone(), v.clone()));
            chat.insert(key, v);
        }
        old.put_batch("chat/transcripts", &rows).unwrap();
        kv.insert("chat/transcripts".into(), chat);

        // Odd keys and values; an emptied table; a dropped-then-recreated one.
        let mut odd = BTreeMap::new();
        let oddrows: Vec<(Vec<u8>, Vec<u8>)> = vec![
            (vec![0u8], vec![]),
            (vec![0, 0, 0], vec![0]),
            (vec![0xff; 64], rng.bytes(100_000)),
            (
                "ключ/\u{1F600}/\t".as_bytes().to_vec(),
                "значение".as_bytes().to_vec(),
            ),
            (b"a'b\"c\\d".to_vec(), b"quotes".to_vec()),
            (b"x".repeat(2000), b"long key".to_vec()),
            (vec![0xc3, 0x28, 0xa0, 0xa1], vec![0xf0, 0x28, 0x8c, 0x28]),
        ];
        for (k, v) in &oddrows {
            old.put("odd/keys", k, v).unwrap();
            odd.insert(k.clone(), v.clone());
        }
        kv.insert("odd/keys".into(), odd);
        old.put("was/emptied", b"k", b"v").unwrap();
        old.put("was/emptied", b"k2", b"v2").unwrap();
        KvStore::clear(&old, "was/emptied").unwrap();
        kv.insert("was/emptied".into(), BTreeMap::new());
        old.put("dropped", b"k", b"v").unwrap();
        KvStore::drop_table(&old, "dropped").unwrap();
        old.put("dropped", b"again", b"v2").unwrap();
        kv.insert(
            "dropped".into(),
            [(b"again".to_vec(), b"v2".to_vec())].into_iter().collect(),
        );
        for (t, n) in [
            ("config/docs", 5),
            ("config/history", 60),
            ("env/profiles", 10),
            ("env/history", 60),
            ("env/meta", 12),
            ("coder/index/meta", 3),
            ("editor/workspaces", 30),
        ] {
            let mut m = BTreeMap::new();
            for i in 0..n {
                let k = format!("{t}-key-{i:04}").into_bytes();
                let v =
                    format!("[section]\nvalue = \"{}\"\n", "v".repeat(i * 37 % 4000)).into_bytes();
                old.put(t, &k, &v).unwrap();
                if i % 2 == 0 {
                    // Overwrite half of them once.
                    let v2 = format!("{} # rev2", String::from_utf8_lossy(&v)).into_bytes();
                    old.put(t, &k, &v2).unwrap();
                    m.insert(k, v2);
                } else {
                    m.insert(k, v);
                }
            }
            kv.insert(t.into(), m);
        }
        eprintln!("kv done at {:?}", t0.elapsed());

        // coder/index/chunks: 30,000 x 384 in batches of 1,000; 5,000
        // re-upserted with new text and vectors; 1,000 deleted.
        let dim = 384;
        let mut chunks: BTreeMap<String, (String, Vec<f32>)> = BTreeMap::new();
        for b in 0..30u64 {
            let rows: Vec<VectorRow> = (0..1000u64)
                .map(|i| {
                    let n = b * 1000 + i;
                    let e = rng.emb(dim);
                    let p = serde_json::json!({
                        "path": format!("crates/kludge-tab-{}/src/f{}.rs", n % 9, n),
                        "start": n % 400, "end": n % 400 + 30, "lang": "rust",
                        "content": format!("fn f{n}() {{\n    // caf\u{e9} \u{1F600}\n    let x = {n};\n}}\n"),
                        "hash": format!("{:016x}", rng.next()),
                    });
                    chunks.insert(format!("ch-{n:06}"), (p.to_string(), e.clone()));
                    VectorRow { id: format!("ch-{n:06}"), embedding: e, payload: p }
                })
                .collect();
            VectorStore::upsert(&old, "coder/index/chunks", &rows).unwrap();
        }
        for b in 0..5u64 {
            let rows: Vec<VectorRow> = (0..1000u64)
                .map(|i| {
                    let n = (b * 1000 + i) * 6 % 30000;
                    let e = rng.emb(dim);
                    let p = serde_json::json!({"path": format!("re/{n}.rs"), "content": format!("re-indexed {n}"), "rev": 2});
                    chunks.insert(format!("ch-{n:06}"), (p.to_string(), e.clone()));
                    VectorRow { id: format!("ch-{n:06}"), embedding: e, payload: p }
                })
                .collect();
            VectorStore::upsert(&old, "coder/index/chunks", &rows).unwrap();
        }
        let gone: Vec<String> = (0..30000u64)
            .step_by(30)
            .map(|n| format!("ch-{n:06}"))
            .collect();
        for c in gone.chunks(100) {
            VectorStore::delete(&old, "coder/index/chunks", c).unwrap();
        }
        for id in &gone {
            chunks.remove(id);
        }
        eprintln!("chunks: {} rows at {:?}", chunks.len(), t0.elapsed());
        vec.insert("coder/index/chunks".into(), chunks);

        // notes/items: 2,000 notes with long unicode bodies; 500 edited; 100
        // trashed; one with a zero vector.
        let mut notes: BTreeMap<String, (String, Vec<f32>)> = BTreeMap::new();
        for b in 0..10u64 {
            let rows: Vec<VectorRow> = (0..200u64)
                .map(|i| {
                    let n = b * 200 + i;
                    let e = if n == 17 { vec![0.0; dim] } else { rng.emb(dim) };
                    let p = serde_json::json!({
                        "id": format!("note-{n:05}"), "title": format!("Meeting notes {n} \u{2014} caf\u{e9}"),
                        "body_md": format!("# Heading\n\n{}\n\n[[Other note|alias]] `code` \u{1F600}\u{00e9}\u{4e2d}\u{6587}\n", "lorem ipsum dolor sit amet ".repeat((n % 700) as usize)),
                        "tags": ["work", format!("t{}", n % 7)], "category": format!("c{}", n % 5),
                        "updated_at": 1_700_000_000 + n, "created_at": 1_700_000_000,
                    });
                    notes.insert(format!("note-{n:05}"), (p.to_string(), e.clone()));
                    VectorRow { id: format!("note-{n:05}"), embedding: e, payload: p }
                })
                .collect();
            VectorStore::upsert(&old, NOTES_TABLE, &rows).unwrap();
        }
        let rows: Vec<VectorRow> = (0..500u64)
            .map(|i| {
                let n = i * 4;
                let e = rng.emb(dim);
                let p = serde_json::json!({"id": format!("note-{n:05}"), "title": format!("Edited {n}"), "body_md": "edited body \u{00e9}", "tags": [], "category": "", "updated_at": 1_800_000_000 + n});
                notes.insert(format!("note-{n:05}"), (p.to_string(), e.clone()));
                VectorRow { id: format!("note-{n:05}"), embedding: e, payload: p }
            })
            .collect();
        VectorStore::upsert(&old, NOTES_TABLE, &rows).unwrap();
        let gone: Vec<String> = (0..2000u64)
            .step_by(20)
            .map(|n| format!("note-{n:05}"))
            .collect();
        VectorStore::delete(&old, NOTES_TABLE, &gone).unwrap();
        for id in &gone {
            notes.remove(id);
        }
        vec.insert(NOTES_TABLE.into(), notes);
        // An empty vector table (every row deleted) and one never filled.
        VectorStore::upsert(
            &old,
            "vec/emptied",
            &[VectorRow {
                id: "x".into(),
                embedding: vec![1.0; 8],
                payload: serde_json::json!({}),
            }],
        )
        .unwrap();
        VectorStore::delete(&old, "vec/emptied", &["x".to_string()]).unwrap();
        vec.insert("vec/emptied".into(), BTreeMap::new());
        VectorStore::ensure_vector_table(&old, "vec/fresh", 16).unwrap();
        vec.insert("vec/fresh".into(), BTreeMap::new());
        eprintln!("notes done at {:?}", t0.elapsed());

        // The manifest.
        let kv_m: serde_json::Map<String, serde_json::Value> = kv
            .iter()
            .map(|(t, rows)| {
                let m: serde_json::Map<String, serde_json::Value> = rows
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                            serde_json::Value::String(fnv(v)),
                        )
                    })
                    .collect();
                (t.clone(), serde_json::Value::Object(m))
            })
            .collect();
        let vec_m: serde_json::Map<String, serde_json::Value> = vec
            .iter()
            .map(|(t, rows)| {
                let m: serde_json::Map<String, serde_json::Value> = rows
                    .iter()
                    .map(|(id, (p, e))| {
                        (
                            id.clone(),
                            serde_json::json!([fnv(p.as_bytes()), fnv(&emb_bytes(e))]),
                        )
                    })
                    .collect();
                (t.clone(), serde_json::Value::Object(m))
            })
            .collect();
        let manifest = serde_json::json!({"kv": kv_m, "vec": vec_m, "hash": "fnv1a64"});
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let kv_rows: usize = kv.values().map(|m| m.len()).sum();
        let vectors: usize = vec.values().map(|m| m.len()).sum();
        eprintln!(
            "fixture: {} kv tables ({kv_rows} rows), {} vector tables ({vectors} vectors) in {:?}",
            kv.len(),
            vec.len(),
            t0.elapsed()
        );
    }
}
