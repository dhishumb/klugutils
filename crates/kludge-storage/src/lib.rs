//! Storage abstraction for kludge. Phase 1.4 moves `Store` (the sled
//! wrapper at `kludge-core/src/store.rs`) into this crate. Phase 2
//! introduces `KvStore` + `VectorStore` traits and a LanceDB
//! implementation; sled disappears in the cutover at the end of
//! Phase 2.
