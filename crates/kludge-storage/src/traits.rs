//! Storage traits.
//!
//! Two surfaces: [`KvStore`] for byte-level KV namespaces (replaces
//! `sled::Tree` consumers — chat transcripts, HTTP collections,
//! editor workspaces, DB-tab browser) and [`VectorStore`] for the
//! embedding-indexed tables (coder index, Notes tab).
//!
//! Both are sync; an async backend (LanceDB) holds a runtime
//! [`tokio::runtime::Handle`] and `block_on`s inside each method.
//! That keeps every existing call site untouched at the
//! sync/async boundary.

use std::sync::Arc;

pub type StorageError = String;
pub type StorageResult<T> = Result<T, StorageError>;

/// Byte-level KV API. Tables are isolated namespaces (sled trees,
/// LanceDB tables — same concept).
pub trait KvStore: Send + Sync {
    fn get(&self, table: &str, key: &[u8]) -> StorageResult<Option<Vec<u8>>>;
    fn put(&self, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()>;
    fn delete(&self, table: &str, key: &[u8]) -> StorageResult<()>;

    /// Returns up to `limit` (key, value) pairs from `table`, skipping
    /// the first `skip` rows in iteration order. Backends decide the
    /// order, but it must be stable across calls for the same table.
    fn iter(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>>;

    /// Same as [`KvStore::iter`] but only returns keys — used by the
    /// DB-tab browser, which only decodes values lazily.
    fn iter_keys(&self, table: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>>;

    fn len(&self, table: &str) -> StorageResult<usize>;
    fn clear(&self, table: &str) -> StorageResult<()>;

    /// All KV-table names visible to this store. Used by the DB tab's
    /// tree picker and by the migrator.
    fn tables(&self) -> StorageResult<Vec<String>>;

    /// Flush any buffered writes. Backends with synchronous durability
    /// (LanceDB writes commit on `add`) may no-op.
    fn flush(&self) -> StorageResult<()>;

    // -- maintenance (`kludge db`, the DB tab) --------------------------
    //
    // Defaults work over the methods above, so a backend that has no
    // on-disk versions (the legacy sled store, test fakes) gets sane
    // behaviour for free; `LanceStore` overrides every one.

    /// Every table with its row count and, when the backend can tell,
    /// its size on disk (every file under the table's directory, old
    /// versions included - what compaction can reclaim is in there).
    fn tables_with_stats(&self) -> StorageResult<Vec<TableStats>> {
        let mut out = Vec::new();
        for name in self.tables()? {
            let rows = self.len(&name)?;
            out.push(TableStats {
                name,
                rows,
                bytes_on_disk: None,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Delete the row `key` from `table` (a KV table's `key`, a vector
    /// table's `id`). Returns the number of rows deleted (0 or 1).
    fn delete_row(&self, table: &str, key: &[u8]) -> StorageResult<usize> {
        match self.get(table, key)? {
            Some(_) => {
                self.delete(table, key)?;
                Ok(1)
            }
            None => Ok(0),
        }
    }

    /// Delete every row of `table` whose key starts with `prefix`.
    /// Returns the number deleted.
    fn delete_where_prefix(&self, table: &str, prefix: &[u8]) -> StorageResult<usize> {
        let keys: Vec<Vec<u8>> = self
            .iter_keys(table, 0, usize::MAX)?
            .into_iter()
            .filter(|k| k.starts_with(prefix))
            .collect();
        for k in &keys {
            self.delete(table, k)?;
        }
        Ok(keys.len())
    }

    /// Remove `table` entirely (rows, versions, its directory). Callers
    /// guard the tables that hold the user's config.
    fn drop_table(&self, table: &str) -> StorageResult<()> {
        self.clear(table)
    }

    /// Merge small files and remove old versions of `table`, reclaiming
    /// the space deleted rows still hold on disk.
    fn compact(&self, table: &str) -> StorageResult<CompactReport> {
        Ok(CompactReport {
            table: table.to_string(),
            ..CompactReport::default()
        })
    }

    /// [`KvStore::compact`] on every table.
    fn compact_all(&self) -> StorageResult<Vec<CompactReport>> {
        let mut out = Vec::new();
        for t in self.tables()? {
            out.push(self.compact(&t)?);
        }
        Ok(out)
    }

    /// Table directories the backend cannot open (no readable version:
    /// a half-created or half-dropped table). Listing only.
    fn orphans(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }

    /// Remove the directories [`KvStore::orphans`] lists. Returns what
    /// went.
    fn vacuum_orphans(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }
}

/// One table in [`KvStore::tables_with_stats`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableStats {
    pub name: String,
    pub rows: usize,
    /// Bytes under the table's directory; `None` when the backend has
    /// no per-table files.
    pub bytes_on_disk: Option<u64>,
}

/// What [`KvStore::compact`] did to one table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactReport {
    pub table: String,
    /// Size on disk before and after (`None` when unknown).
    pub bytes_before: Option<u64>,
    pub bytes_after: Option<u64>,
    /// Data fragments rewritten into fewer, larger ones.
    pub fragments_removed: usize,
    pub fragments_added: usize,
    /// Old versions pruned, and the bytes that freed.
    pub versions_removed: u64,
    pub bytes_removed: u64,
}

impl CompactReport {
    /// `before - after`, when both are known (0 if it grew).
    pub fn reclaimed(&self) -> Option<u64> {
        Some(self.bytes_before?.saturating_sub(self.bytes_after?))
    }
}

/// Convenience type alias for the trait object — used throughout
/// kludge as the canonical KV handle.
pub type KvHandle = Arc<dyn KvStore>;

/// A row in a vector table.
///
/// `payload` is opaque JSON: backends store it as a single string
/// column (`payload_json`) alongside the embedding. v1 favours
/// flexibility over typed columns — schema-aware decoding (e.g. for
/// the Notes tab's image blobs) is a Phase 3 concern.
#[derive(Clone, Debug)]
pub struct VectorRow {
    pub id: String,
    pub embedding: Vec<f32>,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub id: String,
    /// Cosine distance: 0.0 = identical, 1.0 = orthogonal. Lower is
    /// closer. Convert to a similarity score with `1.0 - distance`.
    pub distance: f32,
    pub payload: serde_json::Value,
}

pub trait VectorStore: Send + Sync {
    /// Idempotent: creates the table on first call, no-ops afterwards.
    /// `dim` fixes the embedding dimension at creation; later upserts
    /// with a mismatched dim error out.
    fn ensure_vector_table(&self, table: &str, dim: usize) -> StorageResult<()>;

    fn upsert(&self, table: &str, rows: &[VectorRow]) -> StorageResult<()>;
    fn delete(&self, table: &str, ids: &[String]) -> StorageResult<()>;
    fn search(&self, table: &str, embedding: &[f32], k: usize) -> StorageResult<Vec<SearchHit>>;
    /// Unfiltered scan — every (id, payload) in `table`, capped at
    /// `limit`. Skips the embedding column entirely so this stays
    /// cheap when the UI just wants to enumerate things (Notes tab
    /// list pane, future bulk-export). Order is whatever the backend
    /// returns; callers that need ordering sort the payload.
    fn list(&self, table: &str, limit: usize) -> StorageResult<Vec<(String, serde_json::Value)>>;
    fn count(&self, table: &str) -> StorageResult<usize>;
    fn clear(&self, table: &str) -> StorageResult<()>;
}

pub type VectorHandle = Arc<dyn VectorStore>;
