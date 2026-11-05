//! Storage traits.
//!
//! Three surfaces: [`KvStore`] for byte-level KV namespaces (chat
//! transcripts, HTTP collections, editor workspaces, the DB browser),
//! [`VectorStore`] for the embedding-indexed tables (coder index, Notes
//! tab) and [`TextSearch`] for the full-text indexes kept beside some of
//! them (the notes, the HTTP history).
//!
//! All are sync: the SQLite backend answers a row-at-a-time call in
//! microseconds, so call sites need no runtime at the storage boundary.

use std::sync::Arc;

pub type StorageError = String;
pub type StorageResult<T> = Result<T, StorageError>;

/// Byte-level KV API. Tables are isolated namespaces (the `tbl` column
/// of the SQLite `kv` table).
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
    /// (SQLite commits every write) may no-op.
    fn flush(&self) -> StorageResult<()>;

    // -- maintenance (`kludge db`, the DB tab) --------------------------
    //
    // Defaults work over the methods above, so a backend with nothing
    // to reclaim (test fakes) gets sane behaviour
    // for free; `SqliteStore` overrides every one.

    /// Every table with its row count and, when the backend can tell,
    /// the bytes its rows hold.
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

    /// Every (key, value) of `table` whose key starts with `prefix`, in
    /// key order.
    fn iter_prefix(&self, table: &str, prefix: &[u8]) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .iter(table, 0, usize::MAX)?
            .into_iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .collect())
    }

    /// Write many rows of `table` (one transaction where the backend has
    /// them).
    fn put_many(&self, table: &str, rows: &[(Vec<u8>, Vec<u8>)]) -> StorageResult<()> {
        for (k, v) in rows {
            self.put(table, k, v)?;
        }
        Ok(())
    }

    /// Delete the rows `keys` of `table` (one transaction where the
    /// backend has them). Returns the number deleted.
    fn delete_many(&self, table: &str, keys: &[Vec<u8>]) -> StorageResult<usize> {
        let mut n = 0;
        for k in keys {
            n += self.delete_row(table, k)?;
        }
        Ok(n)
    }

    /// Remove `table` entirely (its rows and its registration). Callers
    /// guard the tables that hold the user's config.
    fn drop_table(&self, table: &str) -> StorageResult<()> {
        self.clear(table)
    }

    /// Give the space deleted rows of `table` held back to the file
    /// system.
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

    /// Storage the backend holds for no registered table (a
    /// half-created or half-dropped table). Listing only.
    fn orphans(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }

    /// Remove what [`KvStore::orphans`] lists. Returns what went.
    fn vacuum_orphans(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }

    /// The backend's full-text indexes, when it keeps any (the SQLite
    /// store does; test fakes do not, and callers fall back to a plain
    /// substring match).
    fn text_search(&self) -> Option<&dyn TextSearch> {
        None
    }
}

/// One table in [`KvStore::tables_with_stats`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableStats {
    pub name: String,
    pub rows: usize,
    /// Bytes the table's rows hold (keys + values, or payloads +
    /// embeddings); `None` when the backend cannot tell.
    pub bytes_on_disk: Option<u64>,
}

/// What [`KvStore::compact`] did to one table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactReport {
    pub table: String,
    /// Size of the database on disk before and after (`None` when
    /// unknown).
    pub bytes_before: Option<u64>,
    pub bytes_after: Option<u64>,
    /// Unused for SQLite (kept for the report's shape).
    pub fragments_removed: usize,
    pub fragments_added: usize,
    /// Free pages handed back to the file system, and their bytes.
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
/// `payload` is opaque JSON: backends store it as one text column
/// beside the embedding.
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

    /// The names of every vector table (empty for a backend that can't
    /// list them).
    fn vector_tables(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }

    /// `table`'s embedding dimension; `None` when there is no such
    /// vector table (or the backend can't tell).
    fn dim(&self, _table: &str) -> StorageResult<Option<usize>> {
        Ok(None)
    }

    /// Re-embed `table` in one step: every row gets the vector `rows`
    /// holds for it, at `identity.dim` (the vec0 table is recreated at
    /// that dimension), and `identity` is recorded - all or nothing. A
    /// row is only taken when `rows` holds it with the payload stored
    /// now; otherwise nothing is written and the ids that need a fresh
    /// embed come back as [`Replaced::Stale`]. Ids in `rows` the table no
    /// longer has are ignored. Payloads and ids never change.
    fn replace_vectors(
        &self,
        table: &str,
        _identity: &crate::vec_meta::VecIdentity,
        _rows: &[VectorRow],
    ) -> StorageResult<Replaced> {
        Err(format!(
            "replace_vectors `{table}`: not supported by this store"
        ))
    }

    /// Mark `table` busy (`Some(why)`: every `search` over it answers
    /// `Err(why)` - a conversion in progress) or free again (`None`).
    fn set_busy(&self, _table: &str, _why: Option<String>) {}

    /// Why `table` is busy, while it is.
    fn busy(&self, _table: &str) -> Option<String> {
        None
    }
}

/// What [`VectorStore::replace_vectors`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replaced {
    /// Every row got its new vector; the count.
    Done(usize),
    /// Nothing written: these rows are new or changed since they were
    /// read, and need an embed first.
    Stale(Vec<String>),
}

pub type VectorHandle = Arc<dyn VectorStore>;

/// One full-text match.
#[derive(Clone, Debug, PartialEq)]
pub struct TextHit {
    /// The row's id in the indexed table (a note id; a KV key as hex).
    pub id: String,
    /// BM25 rank: lower is a better match. Hits come best first.
    pub rank: f64,
    /// A short excerpt around the match, the matched words in `[ ]`.
    pub snippet: String,
}

/// Full-text search over the indexes a backend keeps beside some
/// tables. `table` names the *indexed* table (`notes/items`,
/// `http/history`); the backend keeps the index in step with that
/// table's writes by itself, so callers mostly only `search`.
pub trait TextSearch: Send + Sync {
    /// The indexed tables this backend knows.
    fn text_tables(&self) -> Vec<&'static str>;

    /// Set the fields of row `id` (a field not named keeps its value).
    /// Refused for a table with no index.
    fn index(&self, table: &str, id: &str, fields: &[(&str, &str)]) -> StorageResult<()>;

    /// Drop row `id` from `table`'s index.
    fn unindex(&self, table: &str, id: &str) -> StorageResult<()>;

    /// Up to `limit` rows matching every word of `query` (each word also
    /// as a prefix), best first. An empty query matches nothing.
    fn search(&self, table: &str, query: &str, limit: usize) -> StorageResult<Vec<TextHit>>;

    /// Like [`TextSearch::search`], but a row matching *any* word of
    /// `query` is a hit, ranked by BM25 (the rows matching more, and
    /// rarer, words first). Defaults to `search`.
    fn search_any(&self, table: &str, query: &str, limit: usize) -> StorageResult<Vec<TextHit>> {
        self.search(table, query, limit)
    }
}
