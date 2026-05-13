//! Vault storage abstraction.
//!
//! Frontends implement [`VaultReader`] (and [`VaultWriter`] if they need
//! to mutate). yoink-core treats the underlying storage as an opaque
//! byte blob — atomic writes, backups, security-scoped URLs, etc. are
//! the frontend's concern.

use crate::Result;
use std::sync::Mutex;

pub trait VaultReader {
    /// Whether a vault blob currently exists at this location.
    fn exists(&self) -> bool;

    /// Read the entire encrypted blob.
    fn load_bytes(&self) -> Result<Vec<u8>>;
}

pub trait VaultWriter {
    /// Write the entire encrypted blob, replacing any prior contents.
    /// Implementations are expected to be atomic and durable to the
    /// degree the underlying storage allows (e.g. tmp + fsync + rename
    /// on a POSIX filesystem).
    fn save_bytes(&self, bytes: &[u8]) -> Result<()>;
}

/// In-memory storage. Used by tests and as a reference implementation.
#[derive(Debug, Default)]
pub struct MemoryStorage {
    inner: Mutex<Option<Vec<u8>>>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bytes(bytes: Vec<u8>) -> Self {
        Self {
            inner: Mutex::new(Some(bytes)),
        }
    }

    pub fn take(&self) -> Option<Vec<u8>> {
        self.inner.lock().unwrap().clone()
    }
}

impl VaultReader for MemoryStorage {
    fn exists(&self) -> bool {
        self.inner.lock().unwrap().is_some()
    }

    fn load_bytes(&self) -> Result<Vec<u8>> {
        self.inner
            .lock()
            .unwrap()
            .clone()
            .ok_or(crate::Error::BadFormat)
    }
}

impl VaultWriter for MemoryStorage {
    fn save_bytes(&self, bytes: &[u8]) -> Result<()> {
        *self.inner.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }
}
