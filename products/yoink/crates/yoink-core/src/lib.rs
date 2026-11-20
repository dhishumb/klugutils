//! Yoink core: vault format, crypto primitives, data model, and the
//! password/secret generator.
//!
//! No platform or I/O assumptions — frontends provide a [`VaultReader`]
//! and/or [`VaultWriter`] implementation to bridge the encrypted blob to
//! their storage (filesystem on desktop, a security-scoped URL on iOS,
//! a `content://` URI on Android, etc.).

pub mod crypto;
pub mod error;
pub mod generator;
pub mod import;
pub mod model;
pub mod storage;
pub mod vault;

pub use error::{Error, Result};
pub use storage::{MemoryStorage, VaultReader, VaultWriter};
