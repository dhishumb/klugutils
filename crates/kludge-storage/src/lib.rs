//! Storage layer for kludge.
//!
//! Phase 1 just hosts the existing sled-backed [`Store`] wrapper (moved
//! verbatim from `kludge-core/src/store.rs`). Phase 2 introduces
//! `KvStore` + `VectorStore` traits and a LanceDB implementation; sled
//! disappears in the cutover commit at the end of Phase 2.

use std::path::PathBuf;

use sled::Db;

pub struct Store {
    pub db: Db,
}

impl Store {
    pub fn open() -> sled::Result<Self> {
        let path = db_path();
        let _ = std::fs::create_dir_all(&path);
        let db = sled::open(&path)?;
        Ok(Self { db })
    }

    pub fn tree(&self, name: &str) -> sled::Result<sled::Tree> {
        self.db.open_tree(name)
    }
}

fn db_path() -> PathBuf {
    if let Ok(p) = std::env::var("KLUDGE_DB_PATH") {
        return PathBuf::from(p);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".kludge").join("db")
}
