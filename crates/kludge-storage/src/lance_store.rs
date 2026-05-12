//! LanceDB-backed [`KvStore`] + [`VectorStore`].
//!
//! KV tables are 2-column Arrow records `(key: Binary, value: Binary)`.
//! Vector tables are 3-column records `(id: Utf8, embedding:
//! FixedSizeList<Float32, dim>, payload_json: Utf8)`. The payload is
//! stored as opaque JSON for v1 — schema-aware decoding (e.g. for the
//! Notes tab's image columns) is a Phase 3 follow-up.
//!
//! The trait surface is sync; LanceDB is async-first, so every method
//! drives the LanceDB future on the runtime handle this store was
//! constructed with via [`Handle::block_on`]. The runtime must be the
//! `current_thread` or multi-thread tokio runtime that owns the
//! LanceDB connection — kludge already keeps one alive in
//! [`crate::Runtime`].

use std::path::PathBuf;
use std::sync::Arc;

use arrow::record_batch::{RecordBatch, RecordBatchIterator, RecordBatchReader};
use arrow_array::types::Float32Type;
use arrow_array::{BinaryArray, FixedSizeListArray, Float32Array, StringArray};
use arrow_schema::{DataType, Field, Schema};
use futures::TryStreamExt;
use lancedb::{
    connection::Connection,
    query::{ExecutableQuery, QueryBase},
    table::Table,
    DistanceType,
};
use tokio::runtime::Handle;

use crate::traits::{KvStore, SearchHit, StorageResult, VectorRow, VectorStore};

pub struct LanceStore {
    conn: Connection,
    rt: Handle,
}

impl LanceStore {
    /// Open (or create) the LanceDB database at `path`. The `rt`
    /// handle must outlive the store — every trait method dispatches
    /// onto it.
    pub fn open(path: PathBuf, rt: Handle) -> StorageResult<Self> {
        let _ = std::fs::create_dir_all(&path);
        let uri = path
            .to_str()
            .ok_or_else(|| "lance: non-utf8 db path".to_string())?
            .to_string();
        let conn = rt
            .block_on(async { lancedb::connect(&uri).execute().await })
            .map_err(|e| format!("lance: connect {uri}: {e}"))?;
        Ok(Self { conn, rt })
    }

    /// Default kludge lance path: `$KLUDGE_LANCE_PATH` or
    /// `~/.kludge/lance/`.
    pub fn open_default(rt: Handle) -> StorageResult<Self> {
        let path = if let Ok(p) = std::env::var("KLUDGE_LANCE_PATH") {
            PathBuf::from(p)
        } else {
            let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            home.join(".kludge").join("lance")
        };
        Self::open(path, rt)
    }

    fn block_on<F, T>(&self, fut: F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        self.rt.block_on(fut)
    }

    async fn open_kv_table(&self, table: &str) -> Result<Table, lancedb::Error> {
        self.conn.open_table(&sanitize_table(table)).execute().await
    }

    async fn ensure_kv_table_async(&self, table: &str) -> Result<Table, lancedb::Error> {
        let lance_name = sanitize_table(table);
        if let Ok(t) = self.conn.open_table(&lance_name).execute().await {
            return Ok(t);
        }
        let schema = kv_schema();
        let empty = RecordBatchIterator::new(std::iter::empty(), schema.clone());
        let boxed: Box<dyn RecordBatchReader + Send> = Box::new(empty);
        self.conn.create_table(&lance_name, boxed).execute().await
    }

    async fn ensure_vector_table_async(
        &self,
        table: &str,
        dim: usize,
    ) -> Result<Table, lancedb::Error> {
        let lance_name = sanitize_table(table);
        if let Ok(t) = self.conn.open_table(&lance_name).execute().await {
            return Ok(t);
        }
        let schema = vector_schema(dim);
        let empty = RecordBatchIterator::new(std::iter::empty(), schema.clone());
        let boxed: Box<dyn RecordBatchReader + Send> = Box::new(empty);
        self.conn.create_table(&lance_name, boxed).execute().await
    }
}

/// Map a kludge table name (which may contain `/` for hierarchy) to
/// a LanceDB-legal identifier. Lance only allows
/// `[A-Za-z0-9_\-\.]` — we replace `/` with `__sep__` so it round-
/// trips losslessly via [`desanitize_table`].
fn sanitize_table(name: &str) -> String {
    name.replace('/', "__sep__")
}

fn desanitize_table(name: &str) -> String {
    name.replace("__sep__", "/")
}

// -----------------------------------------------------------------
// KvStore
// -----------------------------------------------------------------

impl KvStore for LanceStore {
    fn get(&self, table: &str, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(None),
                Err(e) => return Err(format!("lance get: open {table}: {e}")),
            };
            let mut stream = tbl
                .query()
                .only_if(format!("key = {}", encode_blob_literal(key)))
                .limit(1)
                .execute()
                .await
                .map_err(|e| format!("lance get: query {table}: {e}"))?;
            while let Some(b) = stream
                .try_next()
                .await
                .map_err(|e| format!("lance get: stream {table}: {e}"))?
            {
                if b.num_rows() > 0 {
                    let vcol = b
                        .column_by_name("value")
                        .ok_or_else(|| format!("lance: {table} missing 'value' column"))?
                        .as_any()
                        .downcast_ref::<BinaryArray>()
                        .ok_or_else(|| format!("lance: {table}.value not Binary"))?;
                    return Ok(Some(vcol.value(0).to_vec()));
                }
            }
            Ok(None)
        })
    }

    fn put(&self, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()> {
        self.block_on(async {
            let tbl = self
                .ensure_kv_table_async(table)
                .await
                .map_err(|e| format!("lance put: ensure {table}: {e}"))?;
            let schema = kv_schema();
            let keys = BinaryArray::from_iter_values([key]);
            let values = BinaryArray::from_iter_values([value]);
            let batch = RecordBatch::try_new(schema.clone(), vec![Arc::new(keys), Arc::new(values)])
                .map_err(|e| format!("lance put: build batch: {e}"))?;
            let batches = RecordBatchIterator::new(vec![Ok(batch)], schema);
            let boxed: Box<dyn RecordBatchReader + Send> = Box::new(batches);
            let mut merge = tbl.merge_insert(&["key"]);
            merge
                .when_matched_update_all(None)
                .when_not_matched_insert_all();
            merge
                .execute(boxed)
                .await
                .map_err(|e| format!("lance put: merge {table}: {e}"))?;
            Ok(())
        })
    }

    fn delete(&self, table: &str, key: &[u8]) -> StorageResult<()> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(()),
                Err(e) => return Err(format!("lance del: open {table}: {e}")),
            };
            tbl.delete(&format!("key = {}", encode_blob_literal(key)))
                .await
                .map_err(|e| format!("lance del: delete {table}: {e}"))?;
            Ok(())
        })
    }

    fn iter(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(Vec::new()),
                Err(e) => return Err(format!("lance iter: open {table}: {e}")),
            };
            // LanceDB's Query doesn't expose `offset`, so we pull
            // (skip + limit) and slice. Bounded callers (DB tab pulls
            // 200 at a time) keep this cheap. Big-table pagination is
            // a v2 concern.
            //
            // LanceDB converts the limit to i64 internally — `usize::MAX`
            // overflows to -1 and the scan rejects "Limit must be non-
            // negative". Cap at i64::MAX (a row count we will never
            // see) and at the actual row count if it's smaller.
            let total = tbl
                .count_rows(None)
                .await
                .map_err(|e| format!("lance iter: count {table}: {e}"))?;
            let wanted = skip.saturating_add(limit).min(total).min(i64::MAX as usize);
            let mut stream = tbl
                .query()
                .limit(wanted.max(1))
                .execute()
                .await
                .map_err(|e| format!("lance iter: query {table}: {e}"))?;
            let cap = wanted.saturating_sub(skip).min(4096);
            let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(cap);
            let mut seen = 0usize;
            while let Some(b) = stream
                .try_next()
                .await
                .map_err(|e| format!("lance iter: stream {table}: {e}"))?
            {
                let kcol = b
                    .column_by_name("key")
                    .and_then(|c| c.as_any().downcast_ref::<BinaryArray>());
                let vcol = b
                    .column_by_name("value")
                    .and_then(|c| c.as_any().downcast_ref::<BinaryArray>());
                let (Some(kcol), Some(vcol)) = (kcol, vcol) else {
                    continue;
                };
                for i in 0..b.num_rows() {
                    if seen < skip {
                        seen += 1;
                        continue;
                    }
                    if out.len() >= limit {
                        return Ok(out);
                    }
                    out.push((kcol.value(i).to_vec(), vcol.value(i).to_vec()));
                }
            }
            Ok(out)
        })
    }

    fn iter_keys(&self, table: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
        Ok(self
            .iter(table, skip, limit)?
            .into_iter()
            .map(|(k, _)| k)
            .collect())
    }

    fn len(&self, table: &str) -> StorageResult<usize> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(0),
                Err(e) => return Err(format!("lance len: open {table}: {e}")),
            };
            tbl.count_rows(None)
                .await
                .map_err(|e| format!("lance len: count {table}: {e}"))
        })
    }

    fn clear(&self, table: &str) -> StorageResult<()> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(()),
                Err(e) => return Err(format!("lance clear: open {table}: {e}")),
            };
            tbl.delete("true")
                .await
                .map_err(|e| format!("lance clear: delete {table}: {e}"))?;
            Ok(())
        })
    }

    fn tables(&self) -> StorageResult<Vec<String>> {
        self.block_on(async {
            let raw = self
                .conn
                .table_names()
                .execute()
                .await
                .map_err(|e| format!("lance tables: {e}"))?;
            Ok(raw.into_iter().map(|n| desanitize_table(&n)).collect())
        })
    }

    fn flush(&self) -> StorageResult<()> {
        // LanceDB commits writes synchronously on `add` / `merge` /
        // `delete`. Nothing to flush here.
        Ok(())
    }
}

// -----------------------------------------------------------------
// VectorStore
// -----------------------------------------------------------------

impl VectorStore for LanceStore {
    fn ensure_vector_table(&self, table: &str, dim: usize) -> StorageResult<()> {
        self.block_on(async {
            self.ensure_vector_table_async(table, dim)
                .await
                .map(|_| ())
                .map_err(|e| format!("lance ensure_vector: {table}: {e}"))
        })
    }

    fn upsert(&self, table: &str, rows: &[VectorRow]) -> StorageResult<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let dim = rows[0].embedding.len();
        if dim == 0 {
            return Err("lance upsert: empty embedding".into());
        }
        for r in rows {
            if r.embedding.len() != dim {
                return Err(format!(
                    "lance upsert: dim mismatch in batch (expected {dim}, got {})",
                    r.embedding.len()
                ));
            }
        }
        self.block_on(async {
            let tbl = self
                .ensure_vector_table_async(table, dim)
                .await
                .map_err(|e| format!("lance upsert: ensure {table}: {e}"))?;
            let schema = vector_schema(dim);

            let ids = StringArray::from_iter_values(rows.iter().map(|r| r.id.as_str()));
            let payloads = StringArray::from_iter_values(
                rows.iter().map(|r| r.payload.to_string()),
            );
            let embeds = FixedSizeListArray::from_iter_primitive::<Float32Type, _, _>(
                rows.iter().map(|r| {
                    Some(
                        r.embedding
                            .iter()
                            .copied()
                            .map(Some)
                            .collect::<Vec<Option<f32>>>(),
                    )
                }),
                dim as i32,
            );
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![Arc::new(ids), Arc::new(embeds), Arc::new(payloads)],
            )
            .map_err(|e| format!("lance upsert: build batch: {e}"))?;
            let batches = RecordBatchIterator::new(vec![Ok(batch)], schema);
            let boxed: Box<dyn RecordBatchReader + Send> = Box::new(batches);
            let mut merge = tbl.merge_insert(&["id"]);
            merge
                .when_matched_update_all(None)
                .when_not_matched_insert_all();
            merge
                .execute(boxed)
                .await
                .map_err(|e| format!("lance upsert: merge {table}: {e}"))?;
            Ok(())
        })
    }

    fn delete(&self, table: &str, ids: &[String]) -> StorageResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.block_on(async {
            let tbl = match self.conn.open_table(&sanitize_table(table)).execute().await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(()),
                Err(e) => return Err(format!("lance del: open {table}: {e}")),
            };
            let list = ids
                .iter()
                .map(|s| format!("'{}'", s.replace('\'', "''")))
                .collect::<Vec<_>>()
                .join(", ");
            tbl.delete(&format!("id IN ({list})"))
                .await
                .map_err(|e| format!("lance del: delete {table}: {e}"))?;
            Ok(())
        })
    }

    fn search(
        &self,
        table: &str,
        embedding: &[f32],
        k: usize,
    ) -> StorageResult<Vec<SearchHit>> {
        if k == 0 {
            return Ok(Vec::new());
        }
        self.block_on(async {
            let tbl = match self.conn.open_table(&sanitize_table(table)).execute().await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(Vec::new()),
                Err(e) => return Err(format!("lance search: open {table}: {e}")),
            };
            let mut stream = tbl
                .query()
                .nearest_to(embedding.to_vec())
                .map_err(|e| format!("lance search: nearest_to: {e}"))?
                .distance_type(DistanceType::Cosine)
                .limit(k)
                .execute()
                .await
                .map_err(|e| format!("lance search: execute {table}: {e}"))?;
            let mut hits: Vec<SearchHit> = Vec::with_capacity(k);
            while let Some(b) = stream
                .try_next()
                .await
                .map_err(|e| format!("lance search: stream {table}: {e}"))?
            {
                let ids = b
                    .column_by_name("id")
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>());
                let payloads = b
                    .column_by_name("payload_json")
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>());
                let dists = b
                    .column_by_name("_distance")
                    .and_then(|c| c.as_any().downcast_ref::<Float32Array>());
                let (Some(ids), Some(payloads), Some(dists)) = (ids, payloads, dists) else {
                    continue;
                };
                for i in 0..b.num_rows() {
                    let payload = serde_json::from_str(payloads.value(i))
                        .unwrap_or(serde_json::Value::Null);
                    hits.push(SearchHit {
                        id: ids.value(i).to_string(),
                        distance: dists.value(i),
                        payload,
                    });
                    if hits.len() >= k {
                        return Ok(hits);
                    }
                }
            }
            Ok(hits)
        })
    }

    fn list(
        &self,
        table: &str,
        limit: usize,
    ) -> StorageResult<Vec<(String, serde_json::Value)>> {
        self.block_on(async {
            let tbl = match self.conn.open_table(&sanitize_table(table)).execute().await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(Vec::new()),
                Err(e) => return Err(format!("lance list: open {table}: {e}")),
            };
            let total = tbl
                .count_rows(None)
                .await
                .map_err(|e| format!("lance list: count {table}: {e}"))?;
            let wanted = limit.min(total).min(i64::MAX as usize);
            let mut stream = tbl
                .query()
                .select(lancedb::query::Select::columns(&["id", "payload_json"]))
                .limit(wanted.max(1))
                .execute()
                .await
                .map_err(|e| format!("lance list: query {table}: {e}"))?;
            let mut out: Vec<(String, serde_json::Value)> =
                Vec::with_capacity(wanted.min(4096));
            while let Some(b) = stream
                .try_next()
                .await
                .map_err(|e| format!("lance list: stream {table}: {e}"))?
            {
                let ids = b
                    .column_by_name("id")
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>());
                let payloads = b
                    .column_by_name("payload_json")
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>());
                let (Some(ids), Some(payloads)) = (ids, payloads) else {
                    continue;
                };
                for i in 0..b.num_rows() {
                    if out.len() >= limit {
                        return Ok(out);
                    }
                    let id = ids.value(i).to_string();
                    let payload = serde_json::from_str(payloads.value(i))
                        .unwrap_or(serde_json::Value::Null);
                    out.push((id, payload));
                }
            }
            Ok(out)
        })
    }

    fn count(&self, table: &str) -> StorageResult<usize> {
        <Self as KvStore>::len(self, table)
    }

    fn clear(&self, table: &str) -> StorageResult<()> {
        <Self as KvStore>::clear(self, table)
    }
}

// -----------------------------------------------------------------
// Helpers
// -----------------------------------------------------------------

fn kv_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("key", DataType::Binary, false),
        Field::new("value", DataType::Binary, false),
    ]))
}

fn vector_schema(dim: usize) -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("id", DataType::Utf8, false),
        Field::new(
            "embedding",
            DataType::FixedSizeList(
                Arc::new(Field::new("item", DataType::Float32, true)),
                dim as i32,
            ),
            false,
        ),
        Field::new("payload_json", DataType::Utf8, false),
    ]))
}

/// Render a byte slice as an SQL BLOB literal: `X'hexhex…'`. Used in
/// LanceDB `only_if` / `delete` filters where the column is Binary.
fn encode_blob_literal(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2 + 3);
    s.push_str("X'");
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s.push('\'');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir() -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        base.join(format!("kludge-lance-test-{pid}-{nanos}-{n}"))
    }

    fn store_on_rt() -> (LanceStore, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store = LanceStore::open(tmp_dir(), rt.handle().clone()).unwrap();
        (store, rt)
    }

    #[test]
    fn kv_roundtrip() {
        let (s, _rt) = store_on_rt();
        s.put("t", b"hello", b"world").unwrap();
        assert_eq!(s.get("t", b"hello").unwrap().as_deref(), Some(&b"world"[..]));
        assert_eq!(s.len("t").unwrap(), 1);
        <LanceStore as KvStore>::delete(&s, "t", b"hello").unwrap();
        assert_eq!(s.get("t", b"hello").unwrap(), None);
    }

    #[test]
    fn vector_upsert_and_search() {
        let (s, _rt) = store_on_rt();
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
        ];
        <LanceStore as VectorStore>::upsert(&s, "vec", &rows).unwrap();
        let hits = <LanceStore as VectorStore>::search(&s, "vec", &[1.0, 0.0, 0.0, 0.0], 2).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "a");
        <LanceStore as VectorStore>::delete(&s, "vec", &["a".into()]).unwrap();
        assert_eq!(<LanceStore as VectorStore>::count(&s, "vec").unwrap(), 1);
    }

    #[test]
    fn tables_lists_created() {
        let (s, _rt) = store_on_rt();
        s.put("t1", b"a", b"b").unwrap();
        s.put("t2", b"c", b"d").unwrap();
        let mut names = <LanceStore as KvStore>::tables(&s).unwrap();
        names.sort();
        assert_eq!(names, vec!["t1".to_string(), "t2".to_string()]);
    }
}
