//! Yoink core: vault format, crypto primitives, data model, and the
//! password/secret generator.
//!
//! Without features it makes no platform or I/O assumptions: frontends
//! provide a [`VaultReader`] and/or [`VaultWriter`] for the 1.x blob
//! (yoink-mobile reads those). The `store` feature is the desktop's 2.0.0
//! vault: the SQLCipher database ([`store`]), its key in the keystore and
//! wrapped with the transfer password ([`key`]), the recovery copy
//! ([`recovery`]), the 1.x migration ([`migrate`]) and what a replica
//! pulls ([`replica`]).

pub mod crypto;
pub mod error;
#[cfg(feature = "store")]
pub mod fsutil;
pub mod generator;
pub mod import;
#[cfg(feature = "store")]
pub mod key;
#[cfg(feature = "store")]
pub mod migrate;
pub mod model;
#[cfg(feature = "store")]
pub mod recovery;
#[cfg(feature = "store")]
pub mod replica;
#[cfg(feature = "store")]
pub mod secret_service;
pub mod storage;
#[cfg(feature = "store")]
pub mod store;
pub mod vault;

pub use error::{Error, Result};
pub use storage::{MemoryStorage, VaultReader, VaultWriter};
