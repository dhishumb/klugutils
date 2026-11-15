//! The full-text indexes (SQLite FTS5) kept beside two tables:
//!
//! - `fts_notes(id UNINDEXED, title, body, tags, category)` over the
//!   Notes tab's vector table `notes/items` (the note's `title`,
//!   `body_md`, `tags` joined by spaces, `category`);
//! - `fts_http_history(id UNINDEXED, method, url, status, body)` over the
//!   HTTP tab's `http/history` (method / URL / status from the entry's
//!   JSON - the URL through [`crate::mask_query`], so a secret query
//!   value is never indexed) and `http/history_body` (the kept response
//!   body), both keyed by the same 8-byte key, here as hex;
//! - `fts_kg_symbols(id UNINDEXED, name, qualname, signature, kind, repo)`
//!   over the code index's `kg/symbols` KV table (the row's JSON; the id
//!   is the key as hex);
//! - `fts_kg_chunks(id UNINDEXED, path, symbol, content)`, the code
//!   index's chunk text. Chunks live in the vector table
//!   `coder/index/chunks`, whose payload carries no fields the store
//!   could index by itself, so the index run *feeds* this one
//!   (`TextSearch::index("kg/chunks", chunk id, ..)`); the store only
//!   drops a row when its chunk goes (a vector delete / clear / drop of
//!   `coder/index/chunks`), so no writer can leave one behind.
//!
//! All use `tokenize='porter unicode61'`. The store calls the `on_*`
//! hooks inside the same transaction as the write they follow, so an
//! index is never out of step with its table whoever writes it (the tab,
//! the CLI, the vault sync, the DB browser, the migrator). `fts_rows`
//! maps `(fts, id)` to the FTS rowid, so a write touches one row by key
//! instead of scanning the `UNINDEXED` id column.

use rusqlite::{Connection, OptionalExtension, params};

use crate::cloud_creds::{HTTP_HISTORY_BODY_TABLE, HTTP_HISTORY_TABLE, NOTES_TABLE};
use crate::traits::{StorageResult, TextHit};

/// The code index's symbols (KV; key `repo \0 path \0 qualname`, value
/// the symbol's JSON): full-text indexed as `fts_kg_symbols`.
pub const KG_SYMBOLS_TABLE: &str = "kg/symbols";
/// The name the chunk text index (`fts_kg_chunks`) is addressed by in
/// [`crate::TextSearch`]; no table holds rows under it.
pub const KG_CHUNKS_TEXT: &str = "kg/chunks";
/// The code index's chunk vectors; a chunk's text row in
/// [`KG_CHUNKS_TEXT`] goes when its vector row does.
pub const CODER_CHUNKS_TABLE: &str = "coder/index/chunks";

/// One full-text index: the table it follows, its FTS5 table, its
/// columns (after `id`) and their BM25 weights (`id` first, 0).
pub(crate) struct Spec {
    pub table: &'static str,
    pub fts: &'static str,
    pub cols: &'static [&'static str],
    weights: &'static str,
    /// Re-derived from its table by [`rebuild`]. `false` for an index a
    /// caller feeds (`fts_kg_chunks`): a rebuild leaves it alone.
    derived: bool,
}

pub(crate) const SPECS: &[Spec] = &[
    Spec {
        table: NOTES_TABLE,
        fts: "fts_notes",
        cols: &["title", "body", "tags", "category"],
        // A word in the title counts most, then tags, then category.
        weights: "0.0, 10.0, 1.0, 4.0, 2.0",
        derived: true,
    },
    Spec {
        table: HTTP_HISTORY_TABLE,
        fts: "fts_http_history",
        cols: &["method", "url", "status", "body"],
        weights: "0.0, 2.0, 4.0, 2.0, 1.0",
        derived: true,
    },
    Spec {
        table: KG_SYMBOLS_TABLE,
        fts: "fts_kg_symbols",
        cols: &["name", "qualname", "signature", "kind", "repo"],
        weights: "0.0, 10.0, 6.0, 2.0, 1.0, 1.0",
        derived: true,
    },
    Spec {
        table: KG_CHUNKS_TEXT,
        fts: "fts_kg_chunks",
        cols: &["path", "symbol", "content"],
        weights: "0.0, 2.0, 8.0, 1.0",
        derived: false,
    },
];

/// Bumped when what the indexes hold changes; a store opened with an
/// older value rebuilds them from their tables ([`upgrade`]). `3`
/// (6.12.1): a history row's URL is indexed masked. `4` (7.0): masked by
/// the wider rule (signatures, OAuth codes, `key` / `sig` parameters).
pub(crate) const FTS_VERSION: &str = "4";

/// The schema: the FTS5 tables and the id map.
pub(crate) fn schema_sql() -> String {
    let mut sql = String::from(
        "CREATE TABLE IF NOT EXISTS fts_rows(
            rid INTEGER PRIMARY KEY,
            fts TEXT NOT NULL,
            id TEXT NOT NULL,
            UNIQUE(fts, id)
        );\n",
    );
    for s in SPECS {
        sql.push_str(&format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {} USING fts5(id UNINDEXED, {}, tokenize='porter unicode61');\n",
            s.fts,
            s.cols.join(", ")
        ));
    }
    sql
}

/// Whether `name` is one of the full-text indexes (`fts_notes`, ...):
/// derived from or fed by a table, never a table itself.
pub fn is_text_index(name: &str) -> bool {
    SPECS.iter().any(|s| s.fts == name)
}

pub(crate) fn spec_of(table: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.table == table)
}

/// A KV key as the index's id: lowercase hex.
pub fn key_id(key: &[u8]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes of a [`key_id`] (None when it is not even-length hex).
pub fn id_key(id: &str) -> Option<Vec<u8>> {
    if !id.len().is_multiple_of(2) {
        return None;
    }
    (0..id.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(id.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The FTS5 query for what a user typed: every word must match, each
/// also as a prefix (`"word"*`), quoted so punctuation is never syntax.
/// `None` when nothing searchable is left.
pub fn fts_query(user: &str) -> Option<String> {
    let words = quoted_words(user);
    (!words.is_empty()).then(|| words.join(" "))
}

/// Like [`fts_query`], but any word may match (`"a"* OR "b"*`): BM25
/// then ranks the rows that match more, and rarer, words first.
pub fn fts_query_any(user: &str) -> Option<String> {
    let words = quoted_words(user);
    (!words.is_empty()).then(|| words.join(" OR "))
}

fn quoted_words(user: &str) -> Vec<String> {
    user.split_whitespace()
        .map(|w| w.replace('"', ""))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{w}\"*"))
        .collect()
}

fn rid_of(conn: &Connection, spec: &Spec, id: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT rid FROM fts_rows WHERE fts = ?1 AND id = ?2",
        params![spec.fts, id],
        |r| r.get(0),
    )
    .optional()
}

/// Set `fields` of row `id` (columns not named keep their value, or
/// start empty). `create = false` only updates an existing row.
pub(crate) fn index(
    conn: &Connection,
    spec: &Spec,
    id: &str,
    fields: &[(&str, &str)],
    create: bool,
) -> StorageResult<()> {
    for (c, _) in fields {
        if !spec.cols.contains(c) {
            return Err(format!("fts: `{}` has no column `{c}`", spec.table));
        }
    }
    let err = |e: rusqlite::Error| format!("fts {}: {e}", spec.fts);
    match rid_of(conn, spec, id).map_err(err)? {
        Some(rid) => {
            if fields.is_empty() {
                return Ok(());
            }
            let sets: Vec<String> = fields
                .iter()
                .enumerate()
                .map(|(i, (c, _))| format!("{c} = ?{}", i + 2))
                .collect();
            let sql = format!(
                "UPDATE {} SET {} WHERE rowid = ?1",
                spec.fts,
                sets.join(", ")
            );
            let mut values: Vec<&dyn rusqlite::ToSql> = vec![&rid];
            for (_, v) in fields {
                values.push(v);
            }
            conn.execute(&sql, values.as_slice()).map_err(err)?;
        }
        None if create => {
            conn.execute(
                "INSERT INTO fts_rows(fts, id) VALUES (?1, ?2)",
                params![spec.fts, id],
            )
            .map_err(err)?;
            let rid = conn.last_insert_rowid();
            let cols: Vec<&str> = spec.cols.to_vec();
            let vals: Vec<String> = cols
                .iter()
                .map(|c| {
                    fields
                        .iter()
                        .find(|(f, _)| f == c)
                        .map(|(_, v)| v.to_string())
                        .unwrap_or_default()
                })
                .collect();
            let marks: Vec<String> = (0..cols.len()).map(|i| format!("?{}", i + 3)).collect();
            let sql = format!(
                "INSERT INTO {}(rowid, id, {}) VALUES (?1, ?2, {})",
                spec.fts,
                cols.join(", "),
                marks.join(", ")
            );
            let mut values: Vec<&dyn rusqlite::ToSql> = vec![&rid, &id];
            for v in &vals {
                values.push(v);
            }
            conn.execute(&sql, values.as_slice()).map_err(err)?;
        }
        None => {}
    }
    Ok(())
}

/// Drop row `id` from the index.
pub(crate) fn unindex(conn: &Connection, spec: &Spec, id: &str) -> StorageResult<()> {
    let err = |e: rusqlite::Error| format!("fts {}: {e}", spec.fts);
    if let Some(rid) = rid_of(conn, spec, id).map_err(err)? {
        conn.execute(&format!("DELETE FROM {} WHERE rowid = ?1", spec.fts), [rid])
            .map_err(err)?;
        conn.execute("DELETE FROM fts_rows WHERE rid = ?1", [rid])
            .map_err(err)?;
    }
    Ok(())
}

/// Empty the index.
pub(crate) fn clear(conn: &Connection, spec: &Spec) -> StorageResult<()> {
    let err = |e: rusqlite::Error| format!("fts {}: {e}", spec.fts);
    conn.execute(&format!("DELETE FROM {}", spec.fts), [])
        .map_err(err)?;
    conn.execute("DELETE FROM fts_rows WHERE fts = ?1", [spec.fts])
        .map_err(err)?;
    Ok(())
}

/// Rows of the index (for `kludge db list`): count and the bytes of
/// their text.
pub(crate) fn stats(conn: &Connection, spec: &Spec) -> StorageResult<(usize, u64)> {
    let sum: Vec<String> = spec.cols.iter().map(|c| format!("length({c})")).collect();
    conn.query_row(
        &format!(
            "SELECT count(*), coalesce(sum({}), 0) FROM {}",
            sum.join(" + "),
            spec.fts
        ),
        [],
        |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as u64)),
    )
    .map_err(|e| format!("fts {}: {e}", spec.fts))
}

/// Up to `limit` rows matching `query` (see [`fts_query`]; with `any`,
/// [`fts_query_any`]), best first.
pub(crate) fn search(
    conn: &Connection,
    spec: &Spec,
    query: &str,
    limit: usize,
    any: bool,
) -> StorageResult<Vec<TextHit>> {
    let q = if any {
        fts_query_any(query)
    } else {
        fts_query(query)
    };
    let Some(q) = q else {
        return Ok(Vec::new());
    };
    if limit == 0 {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT id, bm25({f}, {w}) AS r, snippet({f}, -1, '[', ']', '...', 12)
         FROM {f} WHERE {f} MATCH ?1 ORDER BY r LIMIT ?2",
        f = spec.fts,
        w = spec.weights
    );
    let err = |e: rusqlite::Error| format!("fts search {}: {e}", spec.fts);
    let mut stmt = conn.prepare_cached(&sql).map_err(err)?;
    let rows = stmt
        .query_map(params![q, limit.min(i64::MAX as usize) as i64], |r| {
            Ok(TextHit {
                id: r.get(0)?,
                rank: r.get(1)?,
                snippet: r
                    .get::<_, String>(2)?
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            })
        })
        .map_err(err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(err)
}

/// The note fields of a `notes/items` payload.
fn note_fields(payload: &str) -> Option<[(&'static str, String); 4]> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let tags = v
        .get("tags")
        .and_then(|t| t.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    Some([
        ("title", s("title")),
        ("body", s("body_md")),
        ("tags", tags),
        ("category", s("category")),
    ])
}

/// The symbol fields of a `kg/symbols` row.
fn symbol_fields(value: &[u8]) -> [(&'static str, String); 5] {
    let v: serde_json::Value = serde_json::from_slice(value).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    [
        ("name", s("name")),
        ("qualname", s("qualname")),
        ("signature", s("signature")),
        ("kind", s("kind")),
        ("repo", s("repo")),
    ]
}

/// After a vector row of `table` was written.
pub(crate) fn on_vec_upsert(
    conn: &Connection,
    table: &str,
    id: &str,
    payload: &str,
) -> StorageResult<()> {
    if table != NOTES_TABLE {
        return Ok(());
    }
    let Some(spec) = spec_of(table) else {
        return Ok(());
    };
    match note_fields(payload) {
        Some(f) => {
            let fields: Vec<(&str, &str)> = f.iter().map(|(c, v)| (*c, v.as_str())).collect();
            index(conn, spec, id, &fields, true)
        }
        None => unindex(conn, spec, id),
    }
}

/// After a vector row of `table` was deleted.
pub(crate) fn on_vec_delete(conn: &Connection, table: &str, id: &str) -> StorageResult<()> {
    if table == CODER_CHUNKS_TABLE {
        return unindex(conn, spec_of(KG_CHUNKS_TEXT).expect("kg chunks spec"), id);
    }
    match spec_of(table) {
        Some(spec) => unindex(conn, spec, id),
        None => Ok(()),
    }
}

/// After every row of `table` (KV or vector) went.
pub(crate) fn on_clear(conn: &Connection, table: &str) -> StorageResult<()> {
    if table == CODER_CHUNKS_TABLE {
        return clear(conn, spec_of(KG_CHUNKS_TEXT).expect("kg chunks spec"));
    }
    if let Some(spec) = spec_of(table) {
        return clear(conn, spec);
    }
    if table == HTTP_HISTORY_BODY_TABLE {
        let spec = spec_of(HTTP_HISTORY_TABLE).expect("http spec");
        conn.execute(&format!("UPDATE {} SET body = ''", spec.fts), [])
            .map_err(|e| format!("fts {}: {e}", spec.fts))?;
    }
    Ok(())
}

/// After a KV row was written.
pub(crate) fn on_kv_put(
    conn: &Connection,
    table: &str,
    key: &[u8],
    value: &[u8],
) -> StorageResult<()> {
    if table == HTTP_HISTORY_TABLE {
        let spec = spec_of(HTTP_HISTORY_TABLE).expect("http spec");
        let v: serde_json::Value = serde_json::from_slice(value).unwrap_or_default();
        let s = |k: &str| match v.get(k) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let (method, url, status) = (s("method"), crate::mask_query(&s("url")), s("status"));
        index(
            conn,
            spec,
            &key_id(key),
            &[("method", &method), ("url", &url), ("status", &status)],
            true,
        )
    } else if table == HTTP_HISTORY_BODY_TABLE {
        let spec = spec_of(HTTP_HISTORY_TABLE).expect("http spec");
        let body = String::from_utf8_lossy(value);
        index(conn, spec, &key_id(key), &[("body", &body)], true)
    } else if table == KG_SYMBOLS_TABLE {
        let spec = spec_of(KG_SYMBOLS_TABLE).expect("kg symbols spec");
        let f = symbol_fields(value);
        let fields: Vec<(&str, &str)> = f.iter().map(|(c, v)| (*c, v.as_str())).collect();
        index(conn, spec, &key_id(key), &fields, true)
    } else {
        Ok(())
    }
}

/// After a KV row was deleted.
pub(crate) fn on_kv_delete(conn: &Connection, table: &str, key: &[u8]) -> StorageResult<()> {
    if table == HTTP_HISTORY_TABLE || table == KG_SYMBOLS_TABLE {
        unindex(conn, spec_of(table).expect("spec"), &key_id(key))
    } else if table == HTTP_HISTORY_BODY_TABLE {
        let spec = spec_of(HTTP_HISTORY_TABLE).expect("http spec");
        index(conn, spec, &key_id(key), &[("body", "")], false)
    } else {
        Ok(())
    }
}

/// Bring a store's indexes written at `from` (its `fts_version`) up to
/// [`FTS_VERSION`]: from `2` or `3` only `fts_http_history` changed (the
/// masked URL), so only it is re-derived and then merged (`optimize`, so no
/// segment keeps an unmasked term); anything else rebuilds every derived
/// index.
pub(crate) fn upgrade(conn: &Connection, from: Option<&str>) -> StorageResult<()> {
    if !matches!(from, Some("2" | "3")) {
        return rebuild(conn);
    }
    let spec = spec_of(HTTP_HISTORY_TABLE).expect("http spec");
    clear(conn, spec)?;
    rederive_kv(conn, &[HTTP_HISTORY_TABLE, HTTP_HISTORY_BODY_TABLE])?;
    conn.execute(
        &format!("INSERT INTO {0}({0}) VALUES ('optimize')", spec.fts),
        [],
    )
    .map_err(|e| format!("fts {}: {e}", spec.fts))?;
    Ok(())
}

/// Index every row of the KV `tables` again ([`on_kv_put`]).
fn rederive_kv(conn: &Connection, tables: &[&str]) -> StorageResult<()> {
    let err = |e: rusqlite::Error| format!("fts rebuild: {e}");
    for t in tables {
        let mut stmt = conn
            .prepare("SELECT key, value FROM kv WHERE tbl = ?1 ORDER BY key")
            .map_err(err)?;
        let rows: Vec<(Vec<u8>, Vec<u8>)> = stmt
            .query_map([t], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        for (k, v) in rows {
            on_kv_put(conn, t, &k, &v)?;
        }
    }
    Ok(())
}

/// Re-derive every derived index from its table (a store whose indexes
/// predate [`FTS_VERSION`]). A fed one (`fts_kg_chunks`) is kept.
pub(crate) fn rebuild(conn: &Connection) -> StorageResult<()> {
    for s in SPECS.iter().filter(|s| s.derived) {
        clear(conn, s)?;
    }
    let err = |e: rusqlite::Error| format!("fts rebuild: {e}");
    {
        let mut stmt = conn
            .prepare("SELECT id, payload FROM vec_meta WHERE tbl = ?1 ORDER BY rid")
            .map_err(err)?;
        let rows: Vec<(String, String)> = stmt
            .query_map([NOTES_TABLE], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        for (id, payload) in rows {
            on_vec_upsert(conn, NOTES_TABLE, &id, &payload)?;
        }
    }
    rederive_kv(
        conn,
        &[
            HTTP_HISTORY_TABLE,
            HTTP_HISTORY_BODY_TABLE,
            KG_SYMBOLS_TABLE,
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_quote_every_word_as_a_prefix() {
        assert_eq!(fts_query("hello"), Some("\"hello\"*".into()));
        assert_eq!(
            fts_query(" api3.example  \"x\" "),
            Some("\"api3.example\"* \"x\"*".into())
        );
        assert_eq!(fts_query("  - ** "), None);
        assert_eq!(fts_query(""), None);
        assert_eq!(
            fts_query_any("load user"),
            Some("\"load\"* OR \"user\"*".into())
        );
        assert_eq!(fts_query_any(" - "), None);
    }

    #[test]
    fn key_ids_round_trip() {
        let k = 1_760_000_000_000_000i64.to_be_bytes();
        assert_eq!(id_key(&key_id(&k)).unwrap(), k.to_vec());
        assert_eq!(id_key("abc"), None);
        assert_eq!(id_key("zz"), None);
    }
}
