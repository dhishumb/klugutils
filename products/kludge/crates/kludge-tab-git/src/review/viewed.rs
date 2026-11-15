//! Viewed marks for the review view, persisted in KV so a review
//! resumed tomorrow shows what's left. Logically keyed by
//! `(repo root, target id, path)`; stored as one row per
//! `(repo root, target id)` whose value is the JSON list of viewed
//! paths, so opening a 200-file review is one `get`, not 200.

use std::{collections::HashSet, path::Path};

use kludge_storage::KvStore;

/// KV table holding the marks.
pub const TABLE: &str = "git/review/viewed";

/// Row key for one review: `<repo root>\n<target id>`.
pub fn key(repo: &Path, target_id: &str) -> Vec<u8> {
    format!("{}\n{target_id}", repo.display()).into_bytes()
}

/// The viewed paths for `(repo, target_id)`; empty when none or on error.
pub fn load(kv: &dyn KvStore, repo: &Path, target_id: &str) -> HashSet<String> {
    kv.get(TABLE, &key(repo, target_id))
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

/// Replace the viewed paths for `(repo, target_id)`; an empty set deletes the row.
pub fn save(kv: &dyn KvStore, repo: &Path, target_id: &str, viewed: &HashSet<String>) {
    let k = key(repo, target_id);
    if viewed.is_empty() {
        let _ = kv.delete(TABLE, &k);
        return;
    }
    let mut v: Vec<&String> = viewed.iter().collect();
    v.sort();
    if let Ok(bytes) = serde_json::to_vec(&v) {
        let _ = kv.put(TABLE, &k, &bytes);
    }
}

/// An in-memory `KvStore` for tests.
#[cfg(test)]
pub(crate) mod mem {
    use std::{collections::BTreeMap, sync::Mutex};

    use kludge_storage::{KvStore, StorageResult};

    type Rows = BTreeMap<(String, Vec<u8>), Vec<u8>>;

    #[derive(Default)]
    pub struct MemKv(pub Mutex<Rows>);

    impl KvStore for MemKv {
        fn get(&self, table: &str, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(&(table.to_string(), key.to_vec()))
                .cloned())
        }
        fn put(&self, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()> {
            self.0
                .lock()
                .unwrap()
                .insert((table.to_string(), key.to_vec()), value.to_vec());
            Ok(())
        }
        fn delete(&self, table: &str, key: &[u8]) -> StorageResult<()> {
            self.0
                .lock()
                .unwrap()
                .remove(&(table.to_string(), key.to_vec()));
            Ok(())
        }
        fn iter(
            &self,
            table: &str,
            skip: usize,
            limit: usize,
        ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|((t, _), _)| t == table)
                .skip(skip)
                .take(limit)
                .map(|((_, k), v)| (k.clone(), v.clone()))
                .collect())
        }
        fn iter_keys(&self, table: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
            Ok(self
                .iter(table, skip, limit)?
                .into_iter()
                .map(|(k, _)| k)
                .collect())
        }
        fn len(&self, table: &str) -> StorageResult<usize> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter(|(t, _)| t == table)
                .count())
        }
        fn clear(&self, table: &str) -> StorageResult<()> {
            self.0.lock().unwrap().retain(|(t, _), _| t != table);
            Ok(())
        }
        fn tables(&self) -> StorageResult<Vec<String>> {
            let mut t: Vec<String> = self
                .0
                .lock()
                .unwrap()
                .keys()
                .map(|(t, _)| t.clone())
                .collect();
            t.dedup();
            Ok(t)
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_round_trip_per_target() {
        let kv = mem::MemKv::default();
        let repo = Path::new("/r");
        let set: HashSet<String> = ["a.rs".to_string(), "b.rs".to_string()].into();
        save(&kv, repo, "commit:abc", &set);
        assert_eq!(load(&kv, repo, "commit:abc"), set);
        assert!(load(&kv, repo, "commit:def").is_empty());
        save(&kv, repo, "commit:abc", &HashSet::new());
        assert!(load(&kv, repo, "commit:abc").is_empty());
    }
}
