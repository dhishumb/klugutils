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
