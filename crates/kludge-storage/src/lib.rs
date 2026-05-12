//! Storage layer for kludge.
//!
//! Phase 2 introduces the [`KvStore`] + [`VectorStore`] traits and a
//! LanceDB-backed implementation. The legacy sled-backed [`SledStore`]
//! still exists so the `kludge migrate-sled` subcommand can read from
//! it; it'll be removed in the cutover commit at the end of Phase 2.
//!
//! Trait API is **sync** — most kludge call sites are sync (Ratatui
//! render loop, ex-commands), so backends with async APIs (LanceDB)
//! `block_on` internally via a [`tokio::runtime::Handle`] they hold
//! at construction time.

mod sled_store;
mod lance_store;
mod traits;

pub use lance_store::LanceStore;
pub use sled_store::SledStore;
pub use traits::{
    KvHandle, KvStore, SearchHit, StorageError, StorageResult, VectorHandle, VectorRow,
    VectorStore,
};

// Legacy alias kept so existing call sites (and the rest of Phase 1)
// keep compiling. Removed when consumers migrate to the trait
// objects in step 2.4.
pub use sled_store::SledStore as Store;
