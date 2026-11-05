use super::*;
use crate::{
    CODER_CHUNKS_TABLE, HTTP_HISTORY_BODY_TABLE, HTTP_HISTORY_TABLE, KG_CHUNKS_TEXT,
    KG_SYMBOLS_TABLE, NOTES_TABLE,
};

pub(crate) fn tmp_db(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir()
        .join(format!(
            "kludge-sqlite-{tag}-{}-{nanos}-{n}",
            std::process::id()
        ))
        .join("kludge.db")
}

fn store(tag: &str) -> SqliteStore {
    SqliteStore::open(tmp_db(tag)).unwrap()
}

fn cleanup(s: &SqliteStore) {
    if let Some(dir) = s.path().and_then(|p| p.parent()) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The database file is the owner's only: `0600` when created, and an
/// older `0644` one is tightened on open.
#[cfg(unix)]
#[test]
fn the_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let s = store("perm");
    let p = s.path().unwrap().to_path_buf();
    assert_eq!(mode(&p), 0o600);
    drop(s);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    let s = SqliteStore::open(&p).unwrap();
    assert_eq!(mode(&p), 0o600);
    cleanup(&s);
}

#[test]
fn kv_roundtrip() {
    let s = store("kv");
    s.put("t", b"hello", b"world").unwrap();
    assert_eq!(
        s.get("t", b"hello").unwrap().as_deref(),
        Some(&b"world"[..])
    );
    s.put("t", b"hello", b"again").unwrap();
    assert_eq!(
        s.get("t", b"hello").unwrap().as_deref(),
        Some(&b"again"[..])
    );
    assert_eq!(s.len("t").unwrap(), 1);
    <SqliteStore as KvStore>::delete(&s, "t", b"hello").unwrap();
    assert_eq!(s.get("t", b"hello").unwrap(), None);
    assert_eq!(s.get("missing", b"x").unwrap(), None);
    // Binary keys and values, including NUL and invalid UTF-8.
    let k = [0u8, 255, 1, 0];
    let v = [0xffu8, 0xfe, 0, 7];
    s.put("bin", &k, &v).unwrap();
    assert_eq!(s.get("bin", &k).unwrap().unwrap(), v.to_vec());
    cleanup(&s);
}

#[test]
fn iteration_is_in_key_order_and_pages() {
    let s = store("iter");
    for i in [5u64, 1, 3, 2, 4] {
        s.put("h", &i.to_be_bytes(), format!("v{i}").as_bytes())
            .unwrap();
    }
    let all = s.iter("h", 0, usize::MAX).unwrap();
    let keys: Vec<u64> = all
        .iter()
        .map(|(k, _)| u64::from_be_bytes(k.as_slice().try_into().unwrap()))
        .collect();
    assert_eq!(keys, vec![1, 2, 3, 4, 5]);
    assert_eq!(s.iter("h", 1, 2).unwrap().len(), 2);
    assert_eq!(s.iter_keys("h", 3, 10).unwrap().len(), 2);
    assert_eq!(s.iter_keys("h", 0, 0).unwrap().len(), 0);
    cleanup(&s);
}

#[test]
fn vector_upsert_and_search() {
    let s = store("vec");
    let rows = vec![
        VectorRow {
            id: "a".into(),
            embedding: vec![1.0, 0.0, 0.0, 0.0],
            payload: serde_json::json!({"label": "x"}),
        },
        VectorRow {
            id: "b".into(),
            embedding: vec![0.0, 1.0, 0.0, 0.0],
            payload: serde_json::json!({"label": "y"}),
        },
        VectorRow {
            id: "c".into(),
            embedding: vec![2.0, 0.1, 0.0, 0.0],
            payload: serde_json::json!({"label": "z"}),
        },
    ];
    <SqliteStore as VectorStore>::upsert(&s, "vec", &rows).unwrap();
    let hits = <SqliteStore as VectorStore>::search(&s, "vec", &[1.0, 0.0, 0.0, 0.0], 3).unwrap();
    let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "c", "b"]);
    assert!(
        hits[0].distance.abs() < 1e-6,
        "identical: {}",
        hits[0].distance
    );
    assert!(
        (hits[2].distance - 1.0).abs() < 1e-6,
        "orthogonal: {}",
        hits[2].distance
    );
    assert_eq!(hits[0].payload["label"], "x");
    // An upsert replaces the row in place.
    <SqliteStore as VectorStore>::upsert(
        &s,
        "vec",
        &[VectorRow {
            id: "b".into(),
            embedding: vec![1.0, 0.0, 0.0, 0.0],
            payload: serde_json::json!({"label": "y2"}),
        }],
    )
    .unwrap();
    assert_eq!(<SqliteStore as VectorStore>::count(&s, "vec").unwrap(), 3);
    let raw = s.vector_rows_raw("vec").unwrap();
    assert_eq!(raw[1].0, "b");
    assert_eq!(raw[1].1, vec![1.0, 0.0, 0.0, 0.0], "stored as given");
    assert_eq!(raw[1].2, "{\"label\":\"y2\"}");
    <SqliteStore as VectorStore>::delete(&s, "vec", &["a".into()]).unwrap();
    assert_eq!(<SqliteStore as VectorStore>::count(&s, "vec").unwrap(), 2);
    let listed = <SqliteStore as VectorStore>::list(&s, "vec", 10).unwrap();
    assert_eq!(listed.len(), 2);
    // A dimension the table does not hold is refused.
    let bad = VectorRow {
        id: "d".into(),
        embedding: vec![1.0, 0.0],
        payload: serde_json::json!({}),
    };
    assert!(<SqliteStore as VectorStore>::upsert(&s, "vec", &[bad]).is_err());
    assert!(<SqliteStore as VectorStore>::search(&s, "vec", &[1.0], 1).is_err());
    assert!(
        <SqliteStore as VectorStore>::search(&s, "nope", &[1.0], 1)
            .unwrap()
            .is_empty()
    );
    // The KV surface sees a vector table's rows as (id, payload).
    assert_eq!(s.len("vec").unwrap(), 2);
    assert_eq!(
        s.iter_keys("vec", 0, 10).unwrap(),
        vec![b"b".to_vec(), b"c".to_vec()]
    );
    assert_eq!(
        s.get("vec", b"c").unwrap().unwrap(),
        b"{\"label\":\"z\"}".to_vec()
    );
    assert!(
        s.put("vec", b"k", b"v").is_err(),
        "no KV write into a vector table"
    );
    cleanup(&s);
}

fn stats_of(s: &SqliteStore, t: &str) -> TableStats {
    s.tables_with_stats()
        .unwrap()
        .into_iter()
        .find(|x| x.name == t)
        .unwrap()
}

#[test]
fn stats_list_rows_and_bytes() {
    let s = store("stats");
    for i in 0..5u8 {
        s.put("a/b", &[b'k', i], b"value").unwrap();
    }
    s.put("c", b"x", b"y").unwrap();
    <SqliteStore as VectorStore>::upsert(
        &s,
        "v/x",
        &[VectorRow {
            id: "1".into(),
            embedding: vec![1.0, 2.0],
            payload: serde_json::json!({}),
        }],
    )
    .unwrap();
    let all = s.tables_with_stats().unwrap();
    let names: Vec<&str> = all.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["a/b", "c", "v/x"], "sorted");
    let ab = stats_of(&s, "a/b");
    assert_eq!(ab.rows, 5);
    assert_eq!(ab.bytes_on_disk, Some(5 * (2 + 5)));
    assert_eq!(stats_of(&s, "v/x").bytes_on_disk, Some(2 + 8));
    assert!(s.orphans().unwrap().is_empty());
    // A cleared table is still a table; a dropped one is not.
    KvStore::clear(&s, "c").unwrap();
    assert!(s.tables().unwrap().contains(&"c".to_string()));
    s.drop_table("c").unwrap();
    assert!(!s.tables().unwrap().contains(&"c".to_string()));
    cleanup(&s);
}

#[test]
fn delete_row_prefix_and_drop() {
    let s = store("del");
    for k in ["doc/1", "doc/2", "doc/3", "other/1", "it's"] {
        s.put("t", k.as_bytes(), b"v").unwrap();
    }
    assert_eq!(s.delete_row("t", b"other/1").unwrap(), 1);
    assert_eq!(s.delete_row("t", b"other/1").unwrap(), 0, "already gone");
    assert_eq!(s.delete_row("missing-table", b"x").unwrap(), 0);
    assert_eq!(s.delete_where_prefix("t", b"doc/").unwrap(), 3);
    assert_eq!(s.len("t").unwrap(), 1);
    assert_eq!(s.delete_row("t", b"it's").unwrap(), 1);

    // Vector tables are keyed by `id`.
    let rows: Vec<VectorRow> = ["n/1", "n/2", "m/1"]
        .iter()
        .map(|id| VectorRow {
            id: id.to_string(),
            embedding: vec![1.0, 0.0],
            payload: serde_json::json!({}),
        })
        .collect();
    <SqliteStore as VectorStore>::upsert(&s, "vec", &rows).unwrap();
    assert_eq!(s.delete_where_prefix("vec", b"n/").unwrap(), 2);
    assert_eq!(s.delete_row("vec", b"m/1").unwrap(), 1);
    assert_eq!(<SqliteStore as VectorStore>::count(&s, "vec").unwrap(), 0);

    s.drop_table("t").unwrap();
    assert!(!s.tables().unwrap().contains(&"t".to_string()));
    assert!(s.drop_table("t").unwrap_err().contains("no table"));
    s.drop_table("vec").unwrap();
    assert!(!s.tables().unwrap().contains(&"vec".to_string()));
    // The name is free again, at another dimension.
    <SqliteStore as VectorStore>::upsert(
        &s,
        "vec",
        &[VectorRow {
            id: "x".into(),
            embedding: vec![1.0, 0.0, 0.0],
            payload: serde_json::json!({}),
        }],
    )
    .unwrap();
    assert!(s.orphans().unwrap().is_empty());
    cleanup(&s);
}

/// Deleting rows leaves free pages; `compact` hands them back and
/// `compact_all` (VACUUM) rewrites the file.
#[test]
fn compact_gives_space_back_after_deletes() {
    let s = store("compact");
    let big = vec![b'x'; 4096];
    for i in 0..200u32 {
        s.put("h", format!("k/{i:03}").as_bytes(), &big).unwrap();
    }
    s.checkpoint().unwrap();
    let full = s.size_on_disk();
    assert_eq!(s.delete_where_prefix("h", b"k/").unwrap(), 200);
    let r = s.compact("h").unwrap();
    eprintln!("compact report: {r:?}");
    assert!(r.bytes_before.is_some());
    assert!(r.versions_removed > 0, "free pages released: {r:?}");
    let after = r.bytes_after.unwrap();
    assert!(after < full / 2, "space came back: {full} -> {after}");
    assert_eq!(s.len("h").unwrap(), 0);
    s.put("h", b"again", b"v").unwrap();
    assert_eq!(s.get("h", b"again").unwrap().as_deref(), Some(&b"v"[..]));
    let all = s.compact_all().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(s.get("h", b"again").unwrap().as_deref(), Some(&b"v"[..]));
    cleanup(&s);
}

#[test]
fn vacuum_removes_unowned_vec_tables() {
    let s = store("orphans");
    s.put("real", b"k", b"v").unwrap();
    s.write(|c| {
        c.execute_batch("CREATE VIRTUAL TABLE vec_ghost USING vec0(embedding float[2]);")
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(s.orphans().unwrap(), vec!["vec_ghost".to_string()]);
    assert_eq!(s.vacuum_orphans().unwrap(), vec!["vec_ghost".to_string()]);
    assert!(s.orphans().unwrap().is_empty());
    assert_eq!(s.get("real", b"k").unwrap().as_deref(), Some(&b"v"[..]));
    cleanup(&s);
}

fn note(title: &str, body: &str, tags: &[&str]) -> serde_json::Value {
    serde_json::json!({"title": title, "body_md": body, "tags": tags, "category": "work/ideas", "updated_at": 1})
}

#[test]
fn notes_are_full_text_searchable_ranked_with_snippets() {
    let s = store("fts-notes");
    let rows: Vec<VectorRow> = [
        (
            "n1",
            note("Groceries", "milk, eggs and a sourdough loaf", &["home"]),
        ),
        (
            "n2",
            note("Sourdough starter", "feed the starter daily", &["baking"]),
        ),
        (
            "n3",
            note("Meeting", "discuss the quarterly roadmap", &["work"]),
        ),
    ]
    .into_iter()
    .map(|(id, p)| VectorRow {
        id: id.into(),
        embedding: vec![1.0, 0.0],
        payload: p,
    })
    .collect();
    <SqliteStore as VectorStore>::upsert(&s, NOTES_TABLE, &rows).unwrap();
    let ts = s.text_search().unwrap();
    let hits = ts.search(NOTES_TABLE, "sourdough", 10).unwrap();
    let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["n2", "n1"],
        "a title match ranks above a body match"
    );
    assert!(hits[0].rank <= hits[1].rank);
    assert!(
        hits[1].snippet.contains("[sourdough]"),
        "{}",
        hits[1].snippet
    );
    // Every word must match, each as a prefix; tags and porter stems too.
    assert_eq!(
        ts.search(NOTES_TABLE, "feed start", 10).unwrap()[0].id,
        "n2"
    );
    assert_eq!(ts.search(NOTES_TABLE, "baking", 10).unwrap()[0].id, "n2");
    assert_eq!(
        ts.search(NOTES_TABLE, "discussing", 10).unwrap()[0].id,
        "n3"
    );
    assert!(
        ts.search(NOTES_TABLE, "milk roadmap", 10)
            .unwrap()
            .is_empty()
    );
    assert!(ts.search(NOTES_TABLE, "  ", 10).unwrap().is_empty());
    assert!(
        ts.search(NOTES_TABLE, "\"(", 10).unwrap().is_empty(),
        "never syntax"
    );
    // An edit re-indexes; a delete unindexes.
    <SqliteStore as VectorStore>::upsert(
        &s,
        NOTES_TABLE,
        &[VectorRow {
            id: "n1".into(),
            embedding: vec![1.0, 0.0],
            payload: note("Groceries", "milk and rye", &[]),
        }],
    )
    .unwrap();
    assert_eq!(ts.search(NOTES_TABLE, "sourdough", 10).unwrap().len(), 1);
    <SqliteStore as VectorStore>::delete(&s, NOTES_TABLE, &["n2".into()]).unwrap();
    assert!(ts.search(NOTES_TABLE, "sourdough", 10).unwrap().is_empty());
    s.delete_row(NOTES_TABLE, b"n3").unwrap();
    assert!(ts.search(NOTES_TABLE, "roadmap", 10).unwrap().is_empty());
    <SqliteStore as KvStore>::clear(&s, NOTES_TABLE).unwrap();
    assert!(ts.search(NOTES_TABLE, "milk", 10).unwrap().is_empty());
    let stats = s.text_index_stats().unwrap();
    assert_eq!(stats[0], ("fts_notes".to_string(), 0, 0));
    cleanup(&s);
}

#[test]
fn http_history_is_searchable_by_line_and_body() {
    let s = store("fts-http");
    let entry = |ts: i64, method: &str, url: &str, status: u16| {
        (
            ts.to_be_bytes().to_vec(),
            serde_json::to_vec(&serde_json::json!({
                "ts": ts, "method": method, "url": url, "status": status
            }))
            .unwrap(),
        )
    };
    let (k1, v1) = entry(1, "GET", "https://api.example.com/users", 200);
    let (k2, v2) = entry(2, "POST", "https://api.example.com/orders", 500);
    s.put(HTTP_HISTORY_TABLE, &k1, &v1).unwrap();
    s.put(HTTP_HISTORY_BODY_TABLE, &k1, br#"{"name":"Ada Lovelace"}"#)
        .unwrap();
    s.put(HTTP_HISTORY_TABLE, &k2, &v2).unwrap();
    s.put(
        HTTP_HISTORY_BODY_TABLE,
        &k2,
        b"internal error: database locked",
    )
    .unwrap();
    let ts = s.text_search().unwrap();
    let hit = |q: &str| -> Vec<Vec<u8>> {
        ts.search(HTTP_HISTORY_TABLE, q, 10)
            .unwrap()
            .into_iter()
            .map(|h| crate::fts::id_key(&h.id).unwrap())
            .collect()
    };
    assert_eq!(hit("lovelace"), vec![k1.clone()], "a body word");
    assert_eq!(hit("orders 500"), vec![k2.clone()], "url + status");
    assert_eq!(hit("post"), vec![k2.clone()]);
    let snip = ts.search(HTTP_HISTORY_TABLE, "locked", 10).unwrap();
    assert!(snip[0].snippet.contains("[locked]"), "{}", snip[0].snippet);
    assert_eq!(hit("example").len(), 2);
    // The body row going clears the body; the entry going unindexes it.
    KvStore::delete(&s, HTTP_HISTORY_BODY_TABLE, &k1).unwrap();
    assert!(hit("lovelace").is_empty());
    assert_eq!(hit("users"), vec![k1.clone()]);
    KvStore::delete(&s, HTTP_HISTORY_TABLE, &k1).unwrap();
    assert!(hit("users").is_empty());
    s.delete_where_prefix(HTTP_HISTORY_TABLE, &[]).unwrap();
    assert!(hit("orders").is_empty());
    cleanup(&s);
}

/// A history row's URL is indexed masked: its secret query value finds
/// nothing, the rest of the URL still does; a store whose index is from
/// `fts_version` 2 (unmasked) re-derives only the history index on open.
#[test]
fn http_history_urls_are_indexed_masked() {
    let s = store("fts-http-mask");
    let key = 7i64.to_be_bytes();
    let url = "http://127.0.0.1:9/login?api_key=sk-zebra-42&page=2";
    let row = serde_json::to_vec(&serde_json::json!({
        "ts": 7, "method": "GET", "url": url, "status": 200
    }))
    .unwrap();
    s.put(HTTP_HISTORY_TABLE, &key, &row).unwrap();
    let hits = |s: &SqliteStore, q: &str| {
        s.text_search()
            .unwrap()
            .search(HTTP_HISTORY_TABLE, q, 10)
            .unwrap()
            .len()
    };
    assert_eq!(hits(&s, "zebra"), 0, "the secret is not indexed");
    assert_eq!(hits(&s, "sk"), 0);
    assert_eq!(hits(&s, "login page"), 1, "the rest of the URL is");
    assert_eq!(hits(&s, "api_key"), 1, "the parameter's name is");
    // An index an older build wrote (the URL as stored), version 2.
    s.write(|c| {
        c.execute("UPDATE fts_http_history SET url = ?1", [url])
            .map_err(|e| e.to_string())?;
        c.execute("UPDATE meta SET value = '2' WHERE key = 'fts_version'", [])
            .map_err(|e| e.to_string())
            .map(|_| ())
    })
    .unwrap();
    assert_eq!(hits(&s, "zebra"), 1, "the old index held it");
    let p = s.path().unwrap().to_path_buf();
    drop(s);
    let s = SqliteStore::open(&p).unwrap();
    assert_eq!(hits(&s, "zebra"), 0, "re-derived masked on open");
    assert_eq!(hits(&s, "login"), 1);
    let v: String = s
        .write(|c| {
            c.query_row(
                "SELECT value FROM meta WHERE key = 'fts_version'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(v, crate::fts::FTS_VERSION);
    cleanup(&s);
}

/// The indexes are re-derived from the tables when they predate this
/// build (and by hand).
#[test]
fn text_indexes_rebuild_from_their_tables() {
    let s = store("fts-rebuild");
    <SqliteStore as VectorStore>::upsert(
        &s,
        NOTES_TABLE,
        &[VectorRow {
            id: "n".into(),
            embedding: vec![1.0],
            payload: note("Kayak trip", "paddle", &[]),
        }],
    )
    .unwrap();
    s.write(|c| {
        c.execute_batch("DELETE FROM fts_notes; DELETE FROM fts_rows; DELETE FROM meta WHERE key = 'fts_version';")
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert!(
        s.text_search()
            .unwrap()
            .search(NOTES_TABLE, "kayak", 5)
            .unwrap()
            .is_empty()
    );
    let p = s.path().unwrap().to_path_buf();
    drop(s);
    let s = SqliteStore::open(&p).unwrap();
    assert_eq!(
        s.text_search()
            .unwrap()
            .search(NOTES_TABLE, "kayak", 5)
            .unwrap()
            .len(),
        1
    );
    cleanup(&s);
}

/// Two handles on one file (the server and a CLI command): each sees
/// the other's writes, and concurrent writers queue on the busy timeout.
#[test]
fn two_handles_share_one_file() {
    let a = store("two");
    let b = SqliteStore::open(a.path().unwrap()).unwrap();
    a.put("t", b"k", b"from a").unwrap();
    assert_eq!(b.get("t", b"k").unwrap().unwrap(), b"from a".to_vec());
    let a = std::sync::Arc::new(a);
    let b = std::sync::Arc::new(b);
    let threads: Vec<_> = (0..4)
        .map(|i| {
            let s = if i % 2 == 0 { a.clone() } else { b.clone() };
            std::thread::spawn(move || {
                for j in 0..50u32 {
                    s.put("c", format!("{i}/{j}").as_bytes(), b"x").unwrap();
                    let _ = s.len("c").unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(a.len("c").unwrap(), 200);
    assert_eq!(b.len("c").unwrap(), 200);
    cleanup(&a);
}

#[test]
fn meta_values_and_memory_stores() {
    let s = SqliteStore::open_in_memory().unwrap();
    assert_eq!(
        s.meta_get("schema_version").unwrap().as_deref(),
        Some(SCHEMA_VERSION)
    );
    s.meta_set("x", "1").unwrap();
    s.meta_set("x", "2").unwrap();
    assert_eq!(s.meta_get("x").unwrap().as_deref(), Some("2"));
    s.put("t", b"k", b"v").unwrap();
    assert_eq!(s.get("t", b"k").unwrap().unwrap(), b"v".to_vec());
    assert_eq!(s.size_on_disk(), 0);
}

/// Measurement (`cargo test -p kludge-storage --release probe_latency --
/// --ignored --nocapture`): a profile-sized KV read / write, and a
/// 10k-chunk cosine search at 384 dims.
#[test]
#[ignore]
fn probe_latency() {
    let s = store("probe");
    let value = vec![b'p'; 2048];
    for i in 0..50 {
        s.put("env/profiles", format!("p{i}").as_bytes(), &value)
            .unwrap();
    }
    let time = |n: usize, f: &mut dyn FnMut(usize)| {
        let mut v: Vec<f64> = (0..n)
            .map(|i| {
                let t = std::time::Instant::now();
                f(i);
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (v[v.len() / 2], v[v.len() * 99 / 100])
    };
    let (g50, g99) = time(1000, &mut |i| {
        std::hint::black_box(
            s.get("env/profiles", format!("p{}", i % 50).as_bytes())
                .unwrap(),
        );
    });
    let (p50, p99) = time(500, &mut |i| {
        s.put("env/profiles", format!("p{}", i % 50).as_bytes(), &value)
            .unwrap();
    });
    let (i50, _) = time(100, &mut |_| {
        std::hint::black_box(s.iter("env/profiles", 0, usize::MAX).unwrap());
    });
    println!(
        "kv get: median {g50:.4} ms p99 {g99:.4} ms | put: median {p50:.4} ms p99 {p99:.4} ms | iter 50 rows: median {i50:.4} ms"
    );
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
    let t = std::time::Instant::now();
    for chunk in rows.chunks(500) {
        <SqliteStore as VectorStore>::upsert(&s, "coder/index/chunks", chunk).unwrap();
    }
    let ins = t.elapsed().as_secs_f64() * 1e3;
    let q: Vec<f32> = (0..dim).map(|_| rnd()).collect();
    let (s50, s99) = time(30, &mut |_| {
        std::hint::black_box(
            <SqliteStore as VectorStore>::search(&s, "coder/index/chunks", &q, 10).unwrap(),
        );
    });
    let (w50, _) = time(10, &mut |_| {
        std::hint::black_box(
            <SqliteStore as VectorStore>::search(&s, "coder/index/chunks", &q, 4000).unwrap(),
        );
    });
    println!(
        "vec0 cosine, 10k x {dim}: insert {ins:.0} ms total | top-10 median {s50:.2} ms p99 {s99:.2} ms | top-4000 median {w50:.2} ms | file {} KiB",
        s.size_on_disk() / 1024
    );
    cleanup(&s);
}

/// `kg/symbols` rows are indexed by the store itself (name, qualname,
/// signature, kind, repo) and leave the index with their row.
#[test]
fn kg_symbols_are_indexed_on_put_and_unindexed_on_delete() {
    let s = store("kg-sym");
    let key = b"/r\0src/repo.py\0UserRepo.find".to_vec();
    let row = serde_json::json!({
        "repo": "/r", "path": "src/repo.py", "name": "find",
        "qualname": "UserRepo.find", "kind": "method",
        "signature": "def find(self, user_id)",
    });
    KvStore::put(&s, KG_SYMBOLS_TABLE, &key, row.to_string().as_bytes()).unwrap();
    let ts = s.text_search().unwrap();
    let hits = ts.search(KG_SYMBOLS_TABLE, "userrepo", 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(crate::fts::id_key(&hits[0].id).unwrap(), key);
    assert_eq!(ts.search(KG_SYMBOLS_TABLE, "user_id", 5).unwrap().len(), 1);
    KvStore::delete(&s, KG_SYMBOLS_TABLE, &key).unwrap();
    assert!(ts.search(KG_SYMBOLS_TABLE, "find", 5).unwrap().is_empty());
    KvStore::put(&s, KG_SYMBOLS_TABLE, &key, row.to_string().as_bytes()).unwrap();
    KvStore::clear(&s, KG_SYMBOLS_TABLE).unwrap();
    assert!(ts.search(KG_SYMBOLS_TABLE, "find", 5).unwrap().is_empty());
    cleanup(&s);
}

/// The chunk text index is fed by its caller, but a chunk's row goes
/// with its vector (a delete, a clear) and a rebuild keeps the rest.
#[test]
fn kg_chunk_text_is_fed_and_follows_the_chunk_vectors() {
    let s = store("kg-chunks");
    let up = |id: &str| {
        <SqliteStore as VectorStore>::upsert(
            &s,
            CODER_CHUNKS_TABLE,
            &[VectorRow {
                id: id.into(),
                embedding: vec![1.0, 0.0],
                payload: serde_json::json!({ "path": "a.py" }),
            }],
        )
        .unwrap();
    };
    up("c1");
    up("c2");
    let ts = s.text_search().unwrap();
    assert!(ts.text_tables().contains(&KG_CHUNKS_TEXT));
    ts.index(
        KG_CHUNKS_TEXT,
        "c1",
        &[
            ("path", "a.py"),
            ("symbol", "load_user"),
            ("content", "def load_user(): pass"),
        ],
    )
    .unwrap();
    ts.index(
        KG_CHUNKS_TEXT,
        "c2",
        &[("path", "a.py"), ("symbol", ""), ("content", "import os")],
    )
    .unwrap();
    assert_eq!(ts.search(KG_CHUNKS_TEXT, "load_user", 5).unwrap().len(), 1);
    // Either word: both rows, the one with both words first.
    let any = ts.search_any(KG_CHUNKS_TEXT, "load os", 5).unwrap();
    assert_eq!(any.len(), 2);
    assert!(ts.search(KG_CHUNKS_TEXT, "load os", 5).unwrap().is_empty());
    // A rebuild re-derives the derived indexes and keeps this one.
    s.rebuild_text_indexes().unwrap();
    assert_eq!(ts.search(KG_CHUNKS_TEXT, "load_user", 5).unwrap().len(), 1);
    <SqliteStore as VectorStore>::delete(&s, CODER_CHUNKS_TABLE, &["c1".to_string()]).unwrap();
    assert!(
        ts.search(KG_CHUNKS_TEXT, "load_user", 5)
            .unwrap()
            .is_empty()
    );
    assert_eq!(ts.search(KG_CHUNKS_TEXT, "import", 5).unwrap().len(), 1);
    <SqliteStore as VectorStore>::clear(&s, CODER_CHUNKS_TABLE).unwrap();
    assert!(ts.search(KG_CHUNKS_TEXT, "import", 5).unwrap().is_empty());
    cleanup(&s);
}

/// `iter_prefix` is a key range; `put_many` / `delete_many` batch.
#[test]
fn prefix_iteration_and_batched_writes() {
    let s = store("prefix");
    let rows: Vec<(Vec<u8>, Vec<u8>)> = [&b"a\0x"[..], b"a\0y", b"a\xff", b"ab", b"b", b"\xff\xff"]
        .iter()
        .map(|k| (k.to_vec(), b"v".to_vec()))
        .collect();
    KvStore::put_many(&s, "t", &rows).unwrap();
    let keys = |p: &[u8]| -> Vec<Vec<u8>> {
        KvStore::iter_prefix(&s, "t", p)
            .unwrap()
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    };
    assert_eq!(keys(b"a\0"), vec![b"a\0x".to_vec(), b"a\0y".to_vec()]);
    assert_eq!(keys(b"a").len(), 4);
    assert_eq!(keys(b"\xff"), vec![b"\xff\xff".to_vec()]);
    assert_eq!(keys(b"").len(), 6);
    let n = KvStore::delete_many(&s, "t", &[b"a\0x".to_vec(), b"nope".to_vec()]).unwrap();
    assert_eq!(n, 1);
    assert_eq!(KvStore::len(&s, "t").unwrap(), 5);
    cleanup(&s);
}

/// `open_read_only` reads what another connection wrote, refuses every
/// write, and never creates a missing file.
#[test]
fn a_read_only_open_reads_and_refuses_writes() {
    let s = store("ro");
    s.put("t", b"k", b"v").unwrap();
    let p = s.path().unwrap().to_path_buf();
    let ro = SqliteStore::open_read_only(&p).unwrap();
    assert_eq!(ro.get("t", b"k").unwrap().as_deref(), Some(&b"v"[..]));
    assert_eq!(KvStore::iter_prefix(&ro, "t", b"").unwrap().len(), 1);
    assert!(ro.put("t", b"k2", b"v").is_err());
    assert_eq!(s.get("t", b"k2").unwrap(), None);
    let missing = p.with_file_name("none.db");
    assert!(SqliteStore::open_read_only(&missing).is_err());
    assert!(!missing.exists());
    drop(ro);
    cleanup(&s);
}

/// `rows_page` (`kludge db rows`): key order, a prefix, strictly after a
/// key, on a KV table and a vector table (id order, the payload only).
#[test]
fn rows_page_orders_by_key_with_prefix_and_after() {
    let s = store("rows-page");
    let rows: Vec<(Vec<u8>, Vec<u8>)> = [&b"b/2"[..], b"a/1", b"b/1", b"c", b"b\xff"]
        .iter()
        .map(|k| (k.to_vec(), b"v".to_vec()))
        .collect();
    KvStore::put_many(&s, "t", &rows).unwrap();
    let keys = |t: &str, p: &[u8], after: Option<&[u8]>, n: usize| -> Vec<Vec<u8>> {
        s.rows_page(t, p, after, n)
            .unwrap()
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    };
    let all = keys("t", b"", None, 10);
    let want: Vec<Vec<u8>> = [&b"a/1"[..], b"b/1", b"b/2", b"b\xff", b"c"]
        .iter()
        .map(|k| k.to_vec())
        .collect();
    assert_eq!(all, want);
    assert_eq!(keys("t", b"", None, 2), all[..2]);
    assert_eq!(keys("t", b"", Some(b"b/1"), 2), all[2..4]);
    assert_eq!(keys("t", b"b/", None, 10), all[1..3]);
    assert_eq!(keys("t", b"b/", Some(b"b/1"), 10), all[2..3]);
    assert_eq!(
        keys("t", b"b/", Some(b"a"), 10),
        all[1..3],
        "after before the prefix"
    );
    assert!(keys("t", b"", Some(b"c"), 10).is_empty());
    assert!(keys("t", b"", None, 0).is_empty());
    let vrows: Vec<VectorRow> = ["n2", "n1", "m"]
        .iter()
        .map(|id| VectorRow {
            id: id.to_string(),
            embedding: vec![1.0, 0.0],
            payload: serde_json::json!({"id": id}),
        })
        .collect();
    s.upsert("v", &vrows).unwrap();
    let page = s.rows_page("v", b"n", None, 10).unwrap();
    assert_eq!(
        page,
        vec![
            (b"n1".to_vec(), br#"{"id":"n1"}"#.to_vec()),
            (b"n2".to_vec(), br#"{"id":"n2"}"#.to_vec())
        ]
    );
    assert_eq!(keys("v", b"", Some(b"m"), 1), [b"n1".to_vec()]);
    cleanup(&s);
}

fn note_row(id: &str, dim: usize, title: &str) -> VectorRow {
    let mut e = vec![0.0; dim];
    e[id.len() % dim] = 1.0;
    VectorRow {
        id: id.to_string(),
        embedding: e,
        payload: serde_json::json!({"title": title, "body_md": format!("{title} body")}),
    }
}

/// A 768-dim notes table re-embedded at 384 in one step: same ids, same
/// payloads (and full text), the new dimension, the identity recorded;
/// search works at 384 and refuses 768.
#[test]
fn replace_vectors_swaps_the_dimension_and_keeps_every_row() {
    use crate::vec_meta::{self, VecIdentity};
    let s = store("replace");
    let rows: Vec<VectorRow> = ["a", "bb", "ccc"]
        .iter()
        .map(|id| note_row(id, 768, &format!("note {id}")))
        .collect();
    s.upsert(NOTES_TABLE, &rows).unwrap();
    assert_eq!(VectorStore::dim(&s, NOTES_TABLE).unwrap(), Some(768));
    assert_eq!(s.vector_tables().unwrap(), vec![NOTES_TABLE.to_string()]);
    assert_eq!(
        vec_meta::recorded(&s, NOTES_TABLE),
        None,
        "legacy: no record"
    );

    let new: Vec<VectorRow> = rows
        .iter()
        .map(|r| VectorRow {
            embedding: note_row(&r.id, 384, "x").embedding,
            ..r.clone()
        })
        .collect();
    let id = VecIdentity::new("bundled", "bge", 384);
    // A row missing from the batch: nothing is written.
    assert_eq!(
        s.replace_vectors(NOTES_TABLE, &id, &new[..2]).unwrap(),
        Replaced::Stale(vec!["ccc".into()])
    );
    assert_eq!(VectorStore::dim(&s, NOTES_TABLE).unwrap(), Some(768));
    // A payload changed since it was read: stale too.
    let mut changed = new.clone();
    changed[0].payload = serde_json::json!({"title": "edited"});
    assert_eq!(
        s.replace_vectors(NOTES_TABLE, &id, &changed).unwrap(),
        Replaced::Stale(vec!["a".into()])
    );
    assert_eq!(
        s.replace_vectors(NOTES_TABLE, &id, &new).unwrap(),
        Replaced::Done(3)
    );
    assert_eq!(VectorStore::dim(&s, NOTES_TABLE).unwrap(), Some(384));
    assert_eq!(vec_meta::recorded(&s, NOTES_TABLE), Some(id));
    let mut ids: Vec<String> = s
        .list(NOTES_TABLE, 10)
        .unwrap()
        .into_iter()
        .map(|(i, _)| i)
        .collect();
    ids.sort();
    assert_eq!(ids, ["a", "bb", "ccc"]);
    let hits = VectorStore::search(&s, NOTES_TABLE, &new[1].embedding, 3).unwrap();
    assert_eq!(hits[0].id, "bb");
    assert_eq!(hits[0].payload, rows[1].payload);
    assert!(VectorStore::search(&s, NOTES_TABLE, &rows[0].embedding, 3).is_err());
    // The full-text side was never touched.
    let t = s.text_search().unwrap();
    assert_eq!(t.search(NOTES_TABLE, "note", 10).unwrap().len(), 3);
    // A new row at the new dimension goes in.
    s.upsert(NOTES_TABLE, &[note_row("dddd", 384, "later")])
        .unwrap();
    assert_eq!(VectorStore::count(&s, NOTES_TABLE).unwrap(), 4);
    // Clearing forgets the identity.
    VectorStore::clear(&s, NOTES_TABLE).unwrap();
    assert_eq!(vec_meta::recorded(&s, NOTES_TABLE), None);
    cleanup(&s);
}

/// A busy table answers every search with the note, and only that table.
#[test]
fn a_busy_table_says_why_and_the_rest_search() {
    let s = store("busy");
    s.upsert(NOTES_TABLE, &[note_row("a", 4, "a")]).unwrap();
    s.upsert("other", &[note_row("a", 4, "a")]).unwrap();
    s.set_busy(NOTES_TABLE, Some("re-embedding for bge: 1/3".into()));
    assert_eq!(
        VectorStore::search(&s, NOTES_TABLE, &[1.0, 0.0, 0.0, 0.0], 3).unwrap_err(),
        "re-embedding for bge: 1/3"
    );
    assert!(VectorStore::search(&s, "other", &[1.0, 0.0, 0.0, 0.0], 3).is_ok());
    s.set_busy(NOTES_TABLE, None);
    assert!(VectorStore::search(&s, NOTES_TABLE, &[1.0, 0.0, 0.0, 0.0], 3).is_ok());
    cleanup(&s);
}

/// Dropping a vector table forgets its record too; `vector_tables`
/// reads the rows, dimension and identity.
#[test]
fn vector_tables_report_and_drop_forgets() {
    use crate::vec_meta::{self, VecIdentity};
    let s = store("vtables");
    s.upsert(
        CODER_CHUNKS_TABLE,
        &[note_row("a", 8, "a"), note_row("bb", 8, "b")],
    )
    .unwrap();
    s.upsert(NOTES_TABLE, &[note_row("a", 4, "a")]).unwrap();
    let id = VecIdentity::new("ollama", "nomic", 8);
    vec_meta::record(&s, CODER_CHUNKS_TABLE, &id).unwrap();
    let infos = vec_meta::vector_tables(&s, &s).unwrap();
    assert_eq!(infos.len(), 2);
    assert_eq!(infos[0].table, CODER_CHUNKS_TABLE);
    assert_eq!((infos[0].rows, infos[0].dim), (2, 8));
    assert_eq!(infos[0].identity.as_ref(), Some(&id));
    assert_eq!(infos[1].identity, None);
    KvStore::drop_table(&s, CODER_CHUNKS_TABLE).unwrap();
    assert_eq!(vec_meta::recorded(&s, CODER_CHUNKS_TABLE), None);
    cleanup(&s);
}

/// A rebuild record: a dropped table is still listed (0 rows, dim 0,
/// `Reembedding`), a recreated one reports its rows against the recorded
/// total (never `Ok`), a model switch mid-rebuild is a mismatch again,
/// and clearing the table forgets the record.
#[test]
fn a_rebuild_record_lists_the_table_until_it_ends() {
    use crate::vec_meta::{self, ActiveIdentity, Reembed, VecIdentity, Verdict};
    let s = store("vrebuild");
    s.upsert(
        CODER_CHUNKS_TABLE,
        &[note_row("a", 8, "a"), note_row("bb", 8, "b")],
    )
    .unwrap();
    let old = VecIdentity::new("ollama", "nomic", 8);
    vec_meta::record(&s, CODER_CHUNKS_TABLE, &old).unwrap();
    KvStore::drop_table(&s, CODER_CHUNKS_TABLE).unwrap();
    let r = Reembed {
        total: 2,
        old: Some(old),
        backend: "bundled".into(),
        model: "bge".into(),
        roots: vec!["/r".into()],
    };
    vec_meta::record_reembed(&s, CODER_CHUNKS_TABLE, &r).unwrap();
    let bge = ActiveIdentity {
        backend: "bundled".into(),
        model: "bge".into(),
        dim: Some(4),
    };
    let infos = vec_meta::vector_tables(&s, &s).unwrap();
    assert_eq!(infos.len(), 1);
    assert_eq!((infos[0].rows, infos[0].dim), (0, 0));
    assert_eq!(infos[0].model_label(), "bge");
    assert_eq!(
        vec_meta::verdict(&infos[0], &bge),
        Verdict::Reembedding { done: 0, total: 2 }
    );
    assert_eq!(
        vec_meta::table_line(&infos[0], "re-embedding 0/2"),
        "coder/index/chunks  0 rows  -  bge  re-embedding 0/2"
    );
    // The first rows of the rebuild: still re-embedding, never ok.
    s.upsert(CODER_CHUNKS_TABLE, &[note_row("a", 4, "a")])
        .unwrap();
    vec_meta::record(
        &s,
        CODER_CHUNKS_TABLE,
        &VecIdentity::new("bundled", "bge", 4),
    )
    .unwrap();
    let infos = vec_meta::vector_tables(&s, &s).unwrap();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].reembed_progress(), Some((1, 2)));
    assert_eq!(
        vec_meta::verdict(&infos[0], &bge),
        Verdict::Reembedding { done: 1, total: 2 }
    );
    // Another model now: judged like any table.
    let mx = ActiveIdentity {
        backend: "bundled".into(),
        model: "mxbai".into(),
        dim: Some(4),
    };
    assert!(vec_meta::verdict(&infos[0], &mx).is_mismatch());
    VectorStore::clear(&s, CODER_CHUNKS_TABLE).unwrap();
    assert_eq!(vec_meta::reembed_of(&s, CODER_CHUNKS_TABLE), None);
    cleanup(&s);
}
