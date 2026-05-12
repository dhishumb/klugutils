//! Storage layer for kludge.
//!
//! Two trait surfaces — [`KvStore`] for byte-level namespaced KV
//! tables and [`VectorStore`] for embedding-indexed tables. Both are
//! satisfied by [`LanceStore`], the live backend.
//!
//! [`SledStore`] sticks around purely so the `kludge migrate-sled`
//! one-shot can still read an existing `~/.kludge/db`. Nothing in the
//! running TUI touches it.
//!
//! Trait API is **sync** — most kludge call sites are sync (Ratatui
//! render loop, ex-commands), so the LanceDB-backed impl `block_on`s
//! its async API on a [`tokio::runtime::Handle`] passed in at
//! construction.

mod sled_store;
mod lance_store;
mod traits;

pub use lance_store::LanceStore;
pub use sled_store::SledStore;
pub use traits::{
    KvHandle, KvStore, SearchHit, StorageError, StorageResult, VectorHandle, VectorRow,
    VectorStore,
};
