//! Legacy sled-backed [`KvStore`] (Phase 2 transitional).
//!
//! The pre-revamp app talked to `sled` directly — every consumer held
//! its own [`sled::Tree`]. The trait wrapper here lets the same data
//! be served through the new `Arc<dyn KvStore>` surface so consumers
//! can migrate one at a time. Removed in the cutover commit at the
//! end of Phase 2.

use std::path::PathBuf;

use sled::Db;

use crate::traits::{KvStore, StorageError, StorageResult};

pub struct SledStore {
    pub db: Db,
}

impl SledStore {
    pub fn open() -> sled::Result<Self> {
        let path = db_path();
        let _ = std::fs::create_dir_all(&path);
        let db = sled::open(&path)?;
        Ok(Self { db })
    }

    pub fn open_at(path: PathBuf) -> sled::Result<Self> {
        let _ = std::fs::create_dir_all(&path);
        let db = sled::open(&path)?;
        Ok(Self { db })
    }

    /// Legacy direct-tree handle. Still used by code that hasn't been
    /// migrated to the trait yet; goes away with the cutover.
    pub fn tree(&self, name: &str) -> sled::Result<sled::Tree> {
        self.db.open_tree(name)
    }
}

impl KvStore for SledStore {
    fn get(&self, table: &str, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        let tree = self.db.open_tree(table).map_err(err)?;
        Ok(tree.get(key).map_err(err)?.map(|iv| iv.to_vec()))
    }

    fn put(&self, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()> {
        let tree = self.db.open_tree(table).map_err(err)?;
        tree.insert(key, value).map_err(err)?;
        Ok(())
    }

    fn delete(&self, table: &str, key: &[u8]) -> StorageResult<()> {
        let tree = self.db.open_tree(table).map_err(err)?;
        tree.remove(key).map_err(err)?;
        Ok(())
    }

    fn iter(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        let tree = self.db.open_tree(table).map_err(err)?;
        Ok(tree
            .iter()
            .skip(skip)
            .take(limit)
            .filter_map(|r| r.ok())
            .map(|(k, v)| (k.to_vec(), v.to_vec()))
            .collect())
    }

    fn iter_keys(&self, table: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
        let tree = self.db.open_tree(table).map_err(err)?;
        Ok(tree
            .iter()
            .keys()
            .skip(skip)
            .take(limit)
            .filter_map(|r| r.ok())
            .map(|k| k.to_vec())
            .collect())
    }

    fn len(&self, table: &str) -> StorageResult<usize> {
        Ok(self.db.open_tree(table).map_err(err)?.len())
    }

    fn clear(&self, table: &str) -> StorageResult<()> {
        let tree = self.db.open_tree(table).map_err(err)?;
        tree.clear().map_err(err)?;
        tree.flush().map_err(err)?;
        Ok(())
    }

    fn tables(&self) -> StorageResult<Vec<String>> {
        Ok(self
            .db
            .tree_names()
            .into_iter()
            .map(|n| String::from_utf8_lossy(&n).into_owned())
            // sled exposes the default tree as "__sled__default" — hide it.
            .filter(|n| n != "__sled__default")
            .collect())
    }

    fn flush(&self) -> StorageResult<()> {
        self.db.flush().map_err(err)?;
        Ok(())
    }
}

fn err(e: sled::Error) -> StorageError {
    format!("sled: {e}")
}

fn db_path() -> PathBuf {
    if let Ok(p) = std::env::var("KLUDGE_DB_PATH") {
        return PathBuf::from(p);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".kludge").join("db")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_store() -> SledStore {
        let dir = tempfile_dir();
        SledStore::open_at(dir).unwrap()
    }

    fn tempfile_dir() -> PathBuf {
        // Atomic counter so concurrent tests get unique paths even if
        // they're created in the same nanosecond.
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        base.join(format!("kludge-sled-test-{pid}-{nanos}-{n}"))
    }

    #[test]
    fn put_get_delete_roundtrip() {
        let s = tmp_store();
        s.put("t", b"k", b"v").unwrap();
        assert_eq!(s.get("t", b"k").unwrap().as_deref(), Some(&b"v"[..]));
        s.delete("t", b"k").unwrap();
        assert_eq!(s.get("t", b"k").unwrap(), None);
    }

    #[test]
    fn iter_and_len_track() {
        let s = tmp_store();
        for i in 0..5 {
            s.put("t", format!("k{i}").as_bytes(), &[i as u8]).unwrap();
        }
        assert_eq!(s.len("t").unwrap(), 5);
        let page = s.iter("t", 1, 2).unwrap();
        assert_eq!(page.len(), 2);
    }

    #[test]
    fn tables_lists_open_trees() {
        let s = tmp_store();
        s.put("a", b"x", b"x").unwrap();
        s.put("b", b"y", b"y").unwrap();
        let mut t = s.tables().unwrap();
        t.sort();
        assert_eq!(t, vec!["a".to_string(), "b".to_string()]);
    }
}
