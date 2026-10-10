//! LanceDB-backed [`KvStore`] + [`VectorStore`]: the 3.x store, kept
//! only so the 4.0 migrator (`migrate.rs`, feature `lance-migrate`) can
//! read it - and so a failed migration can keep running on it.
//!
//! KV tables are 2-column Arrow records `(key: Binary, value: Binary)`.
//! Vector tables are 3-column records `(id: Utf8, embedding:
//! FixedSizeList<Float32, dim>, payload_json: Utf8)`. The payload is
//! stored as opaque JSON for v1 — schema-aware decoding (e.g. for the
//! Notes tab's image columns) is a Phase 3 follow-up.
//!
//! The trait surface is sync; LanceDB is async-first, so every method
//! drives the LanceDB future on the runtime handle this store was
//! constructed with via [`Handle::block_on`] ([`LanceStore::open_owned`]
//! builds and keeps a runtime of its own).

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

use crate::traits::{
    CompactReport, KvStore, SearchHit, StorageResult, TableStats, VectorRow, VectorStore,
};

/// The database holds profiles' secrets and the Cloud tab's temporary
/// credentials: keep its directory `0700`, tightening one an older
/// build created `0755` (best effort - a failure leaves it as it was).
#[cfg(unix)]
fn restrict_to_owner(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = std::fs::metadata(path)
        && m.is_dir()
        && m.permissions().mode() & 0o077 != 0
    {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &std::path::Path) {}

pub struct LanceStore {
    conn: Connection,
    rt: Handle,
    /// The database directory (each table is `<sanitized>.lance` in it).
    root: PathBuf,
    /// The runtime [`LanceStore::open_owned`] made (dropped last).
    _owned: Option<tokio::runtime::Runtime>,
}

impl LanceStore {
    /// Open (or create) the LanceDB database at `path`. The `rt`
    /// handle must outlive the store — every trait method dispatches
    /// onto it.
    pub fn open(path: PathBuf, rt: Handle) -> StorageResult<Self> {
        let _ = std::fs::create_dir_all(&path);
        restrict_to_owner(&path);
        let uri = path
            .to_str()
            .ok_or_else(|| "lance: non-utf8 db path".to_string())?
            .to_string();
        let conn = rt
            .block_on(async { lancedb::connect(&uri).execute().await })
            .map_err(|e| format!("lance: connect {uri}: {e}"))?;
        Ok(Self {
            conn,
            rt,
            root: path,
            _owned: None,
        })
    }

    /// Open the database at `path` on a small runtime of its own (the
    /// migrator, and the fallback when a migration failed).
    pub fn open_owned(path: PathBuf) -> StorageResult<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("kludge-lance")
            .enable_all()
            .build()
            .map_err(|e| format!("lance: runtime: {e}"))?;
        let mut s = Self::open(path, rt.handle().clone())?;
        s._owned = Some(rt);
        Ok(s)
    }

    /// Whether `table` is a vector table (`id` / `embedding` /
    /// `payload_json`) rather than a KV one.
    pub fn is_vector_table(&self, table: &str) -> StorageResult<bool> {
        self.block_on(async {
            let tbl = self
                .open_kv_table(table)
                .await
                .map_err(|e| format!("lance: open {table}: {e}"))?;
            Ok(matches!(key_column(&tbl).await?, KeyCol::Id))
        })
    }

    /// A vector table's embedding dimension.
    pub fn vector_dim(&self, table: &str) -> StorageResult<usize> {
        self.block_on(async {
            let tbl = self
                .open_kv_table(table)
                .await
                .map_err(|e| format!("lance: open {table}: {e}"))?;
            let schema = tbl
                .schema()
                .await
                .map_err(|e| format!("lance: schema: {e}"))?;
            match schema.field_with_name("embedding").map(|f| f.data_type().clone()) {
                Ok(DataType::FixedSizeList(_, n)) => Ok(n as usize),
                _ => Err(format!("lance: {table} has no fixed-size `embedding` column")),
            }
        })
    }

    /// Every row of vector table `table` as stored: `(id, embedding,
    /// payload_json text)`.
    pub fn raw_vector_rows(&self, table: &str) -> StorageResult<Vec<(String, Vec<f32>, String)>> {
        self.block_on(async {
            let tbl = self
                .open_kv_table(table)
                .await
                .map_err(|e| format!("lance: open {table}: {e}"))?;
            let total = tbl
                .count_rows(None)
                .await
                .map_err(|e| format!("lance rows: count {table}: {e}"))?;
            let mut stream = tbl
                .query()
                .limit(total.max(1))
                .execute()
                .await
                .map_err(|e| format!("lance rows: query {table}: {e}"))?;
            let mut out = Vec::with_capacity(total);
            while let Some(b) = stream
                .try_next()
                .await
                .map_err(|e| format!("lance rows: stream {table}: {e}"))?
            {
                let ids = b
                    .column_by_name("id")
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>());
                let payloads = b
                    .column_by_name("payload_json")
                    .and_then(|c| c.as_any().downcast_ref::<StringArray>());
                let embeds = b
                    .column_by_name("embedding")
                    .and_then(|c| c.as_any().downcast_ref::<FixedSizeListArray>());
                let (Some(ids), Some(payloads), Some(embeds)) = (ids, payloads, embeds) else {
                    return Err(format!("lance rows: {table}: unexpected columns"));
                };
                for i in 0..b.num_rows() {
                    let v = embeds.value(i);
                    let f = v
                        .as_any()
                        .downcast_ref::<Float32Array>()
                        .ok_or_else(|| format!("lance rows: {table}: embedding not f32"))?;
                    out.push((
                        ids.value(i).to_string(),
                        f.values().to_vec(),
                        payloads.value(i).to_string(),
                    ));
                }
            }
            Ok(out)
        })
    }

    /// Write many KV rows in one merge (test fixtures).
    #[cfg(test)]
    pub(crate) fn put_batch(&self, table: &str, rows: &[(Vec<u8>, Vec<u8>)]) -> StorageResult<()> {
        self.block_on(async {
            let tbl = self
                .ensure_kv_table_async(table)
                .await
                .map_err(|e| format!("lance put: ensure {table}: {e}"))?;
            let schema = kv_schema();
            let keys = BinaryArray::from_iter_values(rows.iter().map(|(k, _)| k.as_slice()));
            let values = BinaryArray::from_iter_values(rows.iter().map(|(_, v)| v.as_slice()));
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

    /// The database directory this store was opened on.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    fn table_dir(&self, table: &str) -> PathBuf {
        self.root.join(format!("{}.lance", sanitize_table(table)))
    }

    /// Every key (a KV table's `key`, a vector table's `id` as bytes)
    /// and the filter literal that matches it, for the deletes.
    async fn keys_with_literals(&self, tbl: &Table) -> Result<Vec<(Vec<u8>, String)>, String> {
        let col = key_column(tbl).await?;
        let mut stream = tbl
            .query()
            .select(lancedb::query::Select::columns(&[col.name()]))
            .execute()
            .await
            .map_err(|e| format!("lance keys: query: {e}"))?;
        let mut out = Vec::new();
        while let Some(b) = stream
            .try_next()
            .await
            .map_err(|e| format!("lance keys: stream: {e}"))?
        {
            let Some(c) = b.column_by_name(col.name()) else {
                continue;
            };
            match col {
                KeyCol::Key => {
                    let Some(a) = c.as_any().downcast_ref::<BinaryArray>() else {
                        continue;
                    };
                    for i in 0..b.num_rows() {
                        let k = a.value(i).to_vec();
                        let lit = encode_blob_literal(&k);
                        out.push((k, lit));
                    }
                }
                KeyCol::Id => {
                    let Some(a) = c.as_any().downcast_ref::<StringArray>() else {
                        continue;
                    };
                    for i in 0..b.num_rows() {
                        let k = a.value(i);
                        out.push((k.as_bytes().to_vec(), encode_str_literal(k)));
                    }
                }
            }
        }
        Ok(out)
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

    fn tables_with_stats(&self) -> StorageResult<Vec<TableStats>> {
        let mut names = <Self as KvStore>::tables(self)?;
        names.sort();
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let rows = <Self as KvStore>::len(self, &name).unwrap_or(0);
            out.push(TableStats {
                bytes_on_disk: Some(dir_size(&self.table_dir(&name))),
                name,
                rows,
            });
        }
        Ok(out)
    }

    fn delete_row(&self, table: &str, key: &[u8]) -> StorageResult<usize> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(0),
                Err(e) => return Err(format!("lance delete_row: open {table}: {e}")),
            };
            let filter = match key_column(&tbl).await? {
                KeyCol::Key => format!("key = {}", encode_blob_literal(key)),
                KeyCol::Id => format!(
                    "id = {}",
                    encode_str_literal(
                        std::str::from_utf8(key)
                            .map_err(|_| format!("lance delete_row: {table}: ids are UTF-8"))?
                    )
                ),
            };
            let r = tbl
                .delete(&filter)
                .await
                .map_err(|e| format!("lance delete_row: {table}: {e}"))?;
            Ok(r.num_deleted_rows as usize)
        })
    }

    fn delete_where_prefix(&self, table: &str, prefix: &[u8]) -> StorageResult<usize> {
        self.block_on(async {
            let tbl = match self.open_kv_table(table).await {
                Ok(t) => t,
                Err(lancedb::Error::TableNotFound { .. }) => return Ok(0),
                Err(e) => return Err(format!("lance delete_prefix: open {table}: {e}")),
            };
            let col = key_column(&tbl).await?;
            let lits: Vec<String> = self
                .keys_with_literals(&tbl)
                .await?
                .into_iter()
                .filter(|(k, _)| k.starts_with(prefix))
                .map(|(_, l)| l)
                .collect();
            let mut deleted = 0usize;
            // One version per chunk, not per row.
            for chunk in lits.chunks(500) {
                let filter = format!("{} IN ({})", col.name(), chunk.join(", "));
                let r = tbl
                    .delete(&filter)
                    .await
                    .map_err(|e| format!("lance delete_prefix: {table}: {e}"))?;
                deleted += r.num_deleted_rows as usize;
            }
            Ok(deleted)
        })
    }

    fn drop_table(&self, table: &str) -> StorageResult<()> {
        self.block_on(async {
            self.conn
                .drop_table(sanitize_table(table), &[])
                .await
                .map_err(|e| match e {
                    lancedb::Error::TableNotFound { .. } => format!("no table `{table}`"),
                    e => format!("lance drop {table}: {e}"),
                })
        })
    }

    fn compact(&self, table: &str) -> StorageResult<CompactReport> {
        use lancedb::table::{CompactionOptions, Duration, OptimizeAction};
        let dir = self.table_dir(table);
        let bytes_before = Some(dir_size(&dir));
        self.block_on(async {
            let tbl = self
                .open_kv_table(table)
                .await
                .map_err(|e| format!("lance compact: open {table}: {e}"))?;
            // Merge small fragments and materialise deletions (a new
            // version that no longer references the deleted rows' files)...
            let c = tbl
                .optimize(OptimizeAction::Compact {
                    options: CompactionOptions::default(),
                    remap_options: None,
                })
                .await
                .map_err(|e| format!("lance compact: {table}: {e}"))?;
            // ...then drop every version but the latest. `delete_unverified`
            // stays false: a file no manifest references and younger than
            // 7 days might belong to a write in flight, so it is kept.
            let p = tbl
                .optimize(OptimizeAction::Prune {
                    older_than: Some(Duration::zero()),
                    delete_unverified: Some(false),
                    error_if_tagged_old_versions: Some(false),
                })
                .await
                .map_err(|e| format!("lance prune: {table}: {e}"))?;
            let (fragments_removed, fragments_added) = c
                .compaction
                .map(|m| (m.fragments_removed, m.fragments_added))
                .unwrap_or((0, 0));
            let (versions_removed, bytes_removed) = p
                .prune
                .map(|r| (r.old_versions, r.bytes_removed))
                .unwrap_or((0, 0));
            Ok(CompactReport {
                table: table.to_string(),
                bytes_before,
                bytes_after: Some(dir_size(&dir)),
                fragments_removed,
                fragments_added,
                versions_removed,
                bytes_removed,
            })
        })
    }

    fn orphans(&self) -> StorageResult<Vec<String>> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(&self.root) else {
            return Ok(out);
        };
        for e in rd.flatten() {
            let path = e.path();
            let Some(stem) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".lance"))
            else {
                continue;
            };
            if path.is_dir() && !has_manifest(&path) {
                out.push(desanitize_table(stem));
            }
        }
        out.sort();
        Ok(out)
    }

    fn vacuum_orphans(&self) -> StorageResult<Vec<String>> {
        let names = <Self as KvStore>::orphans(self)?;
        for n in &names {
            let dir = self.table_dir(n);
            std::fs::remove_dir_all(&dir)
                .map_err(|e| format!("vacuum: remove {}: {e}", dir.display()))?;
        }
        Ok(names)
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

/// Which column a table is keyed by.
#[derive(Clone, Copy)]
enum KeyCol {
    /// KV tables: `key Binary`.
    Key,
    /// Vector tables: `id Utf8`.
    Id,
}

impl KeyCol {
    fn name(self) -> &'static str {
        match self {
            KeyCol::Key => "key",
            KeyCol::Id => "id",
        }
    }
}

async fn key_column(tbl: &Table) -> Result<KeyCol, String> {
    let schema = tbl
        .schema()
        .await
        .map_err(|e| format!("lance: schema: {e}"))?;
    if schema.field_with_name("key").is_ok() {
        Ok(KeyCol::Key)
    } else if schema.field_with_name("id").is_ok() {
        Ok(KeyCol::Id)
    } else {
        Err("lance: table has neither a `key` nor an `id` column".into())
    }
}

/// `'text'` with `'` doubled, for an SQL filter on a Utf8 column.
fn encode_str_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Bytes of every file under `dir` (0 when it is missing).
fn dir_size(dir: &std::path::Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

/// A Lance dataset directory with at least one version manifest.
fn has_manifest(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir.join("_versions"))
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "manifest"))
        })
        .unwrap_or(false)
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

    /// The database directory is the owner's only: `0700` when created,
    /// and an older `0755` one is tightened on open.
    #[cfg(unix)]
    #[test]
    fn the_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let fresh = tmp_dir();
        drop(LanceStore::open(fresh.clone(), rt.handle().clone()).unwrap());
        assert_eq!(mode(&fresh), 0o700);
        let old = tmp_dir();
        std::fs::create_dir_all(&old).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        drop(LanceStore::open(old.clone(), rt.handle().clone()).unwrap());
        assert_eq!(mode(&old), 0o700);
        let _ = std::fs::remove_dir_all(fresh);
        let _ = std::fs::remove_dir_all(old);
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

    fn stats_of(s: &LanceStore, t: &str) -> TableStats {
        s.tables_with_stats()
            .unwrap()
            .into_iter()
            .find(|x| x.name == t)
            .unwrap()
    }

    #[test]
    fn stats_list_rows_and_bytes() {
        let (s, _rt) = store_on_rt();
        for i in 0..5u8 {
            s.put("a/b", &[b'k', i], b"value").unwrap();
        }
        s.put("c", b"x", b"y").unwrap();
        let all = s.tables_with_stats().unwrap();
        let names: Vec<&str> = all.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["a/b", "c"], "sorted, desanitized");
        let ab = stats_of(&s, "a/b");
        assert_eq!(ab.rows, 5);
        assert!(ab.bytes_on_disk.unwrap() > 0);
        assert!(s.orphans().unwrap().is_empty());
    }

    #[test]
    fn delete_row_prefix_and_drop() {
        let (s, _rt) = store_on_rt();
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
        <LanceStore as VectorStore>::upsert(&s, "vec", &rows).unwrap();
        assert_eq!(s.delete_where_prefix("vec", b"n/").unwrap(), 2);
        assert_eq!(s.delete_row("vec", b"m/1").unwrap(), 1);
        assert_eq!(<LanceStore as VectorStore>::count(&s, "vec").unwrap(), 0);

        s.drop_table("t").unwrap();
        assert!(
            !<LanceStore as KvStore>::tables(&s)
                .unwrap()
                .contains(&"t".to_string())
        );
        assert!(!s.table_dir("t").exists(), "the directory went");
        assert!(s.drop_table("t").unwrap_err().contains("no table"));
    }

    /// Deleting rows does not shrink a Lance table: the old version keeps
    /// the data files. `compact` (compaction + pruning every old version)
    /// is what gives the bytes back.
    #[test]
    fn compact_reclaims_after_deletes() {
        let (s, _rt) = store_on_rt();
        let big = vec![b'x'; 4096];
        for i in 0..40u32 {
            s.put("h", format!("k/{i:03}").as_bytes(), &big).unwrap();
        }
        let before_delete = stats_of(&s, "h").bytes_on_disk.unwrap();
        assert_eq!(s.delete_where_prefix("h", b"k/00").unwrap(), 10);
        assert_eq!(s.delete_where_prefix("h", b"k/").unwrap(), 30);
        let after_delete = stats_of(&s, "h").bytes_on_disk.unwrap();
        assert!(
            after_delete >= before_delete,
            "deletes alone free nothing: {before_delete} -> {after_delete}"
        );
        let r = s.compact("h").unwrap();
        eprintln!("compact report: {r:?}");
        assert_eq!(r.bytes_before, Some(after_delete));
        let after = r.bytes_after.unwrap();
        assert!(
            after < after_delete / 4,
            "compaction reclaimed: {after_delete} -> {after}"
        );
        assert!(r.versions_removed > 0);
        assert_eq!(s.len("h").unwrap(), 0);
        // Still a working table.
        s.put("h", b"again", b"v").unwrap();
        assert_eq!(s.get("h", b"again").unwrap().as_deref(), Some(&b"v"[..]));
        let all = s.compact_all().unwrap();
        assert_eq!(all.len(), 1);
    }

    /// Partial deletes: compaction rewrites the small fragments into one
    /// and the prune drops the versions that referenced the old files.
    #[test]
    fn compact_merges_fragments_after_partial_deletes() {
        let (s, _rt) = store_on_rt();
        let big = vec![b'y'; 4096];
        for i in 0..40u32 {
            s.put("p", format!("k/{i:03}").as_bytes(), &big).unwrap();
        }
        assert_eq!(s.delete_where_prefix("p", b"k/00").unwrap(), 10);
        assert_eq!(s.delete_where_prefix("p", b"k/01").unwrap(), 10);
        let r = s.compact("p").unwrap();
        eprintln!("partial compact report: {r:?}");
        assert!(r.fragments_removed > r.fragments_added, "{r:?}");
        assert!(r.reclaimed().unwrap() > 0, "{r:?}");
        assert_eq!(s.len("p").unwrap(), 20);
        assert_eq!(s.get("p", b"k/039").unwrap().as_deref(), Some(&big[..]));
    }

    #[test]
    fn vacuum_removes_only_dirs_without_a_manifest() {
        let (s, _rt) = store_on_rt();
        s.put("real", b"k", b"v").unwrap();
        std::fs::create_dir_all(s.root().join("ghost__sep__x.lance").join("data")).unwrap();
        assert_eq!(s.orphans().unwrap(), vec!["ghost/x".to_string()]);
        assert_eq!(s.vacuum_orphans().unwrap(), vec!["ghost/x".to_string()]);
        assert!(s.orphans().unwrap().is_empty());
        assert_eq!(s.get("real", b"k").unwrap().as_deref(), Some(&b"v"[..]));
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
