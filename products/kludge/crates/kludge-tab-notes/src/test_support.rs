//! In-memory stores for the crate's tests: a KV map and a vector table
//! with a real cosine search, plus a [`NoteStore`] over them with the
//! fake embedding model (content-dependent, no files, no network).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use kludge_storage::{KvStore, SearchHit, StorageResult, VectorRow, VectorStore};

use crate::store::NoteStore;

type KvTables = BTreeMap<String, BTreeMap<Vec<u8>, Vec<u8>>>;

#[derive(Default)]
pub(crate) struct MemKv {
    tables: Mutex<KvTables>,
}

impl MemKv {
    pub fn is_empty(&self, table: &str) -> bool {
        self.tables
            .lock()
            .unwrap()
            .get(table)
            .is_none_or(|t| t.is_empty())
    }
}

impl KvStore for MemKv {
    fn get(&self, table: &str, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        Ok(self
            .tables
            .lock()
            .unwrap()
            .get(table)
            .and_then(|t| t.get(key).cloned()))
    }
    fn put(&self, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()> {
        self.tables
            .lock()
            .unwrap()
            .entry(table.to_string())
            .or_default()
            .insert(key.to_vec(), value.to_vec());
        Ok(())
    }
    fn delete(&self, table: &str, key: &[u8]) -> StorageResult<()> {
        if let Some(t) = self.tables.lock().unwrap().get_mut(table) {
            t.remove(key);
        }
        Ok(())
    }
    fn iter(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .tables
            .lock()
            .unwrap()
            .get(table)
            .map(|t| {
                t.iter()
                    .skip(skip)
                    .take(limit)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default())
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
            .tables
            .lock()
            .unwrap()
            .get(table)
            .map_or(0, |t| t.len()))
    }
    fn clear(&self, table: &str) -> StorageResult<()> {
        self.tables.lock().unwrap().remove(table);
        Ok(())
    }
    fn tables(&self) -> StorageResult<Vec<String>> {
        Ok(self.tables.lock().unwrap().keys().cloned().collect())
    }
    fn flush(&self) -> StorageResult<()> {
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct MemVec {
    tables: Mutex<BTreeMap<String, Vec<VectorRow>>>,
}

impl MemVec {
    /// The notes table's rows, `(id, payload)`.
    pub fn rows(&self) -> Vec<(String, serde_json::Value)> {
        self.list(crate::NOTES_TABLE, usize::MAX).unwrap()
    }
}

fn cosine_distance(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        return 1.0;
    }
    1.0 - dot / (na * nb)
}

impl VectorStore for MemVec {
    fn ensure_vector_table(&self, _: &str, _: usize) -> StorageResult<()> {
        Ok(())
    }
    fn upsert(&self, table: &str, rows: &[VectorRow]) -> StorageResult<()> {
        let mut g = self.tables.lock().unwrap();
        let t = g.entry(table.to_string()).or_default();
        for r in rows {
            t.retain(|x| x.id != r.id);
            t.push(r.clone());
        }
        Ok(())
    }
    fn delete(&self, table: &str, ids: &[String]) -> StorageResult<()> {
        if let Some(t) = self.tables.lock().unwrap().get_mut(table) {
            t.retain(|x| !ids.contains(&x.id));
        }
        Ok(())
    }
    fn search(&self, table: &str, embedding: &[f32], k: usize) -> StorageResult<Vec<SearchHit>> {
        let g = self.tables.lock().unwrap();
        let mut hits: Vec<SearchHit> = g
            .get(table)
            .map(|t| {
                t.iter()
                    .map(|r| SearchHit {
                        id: r.id.clone(),
                        distance: cosine_distance(&r.embedding, embedding),
                        payload: r.payload.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        hits.sort_by(|a, b| a.distance.partial_cmp(&b.distance).unwrap());
        hits.truncate(k);
        Ok(hits)
    }
    fn list(&self, table: &str, limit: usize) -> StorageResult<Vec<(String, serde_json::Value)>> {
        Ok(self
            .tables
            .lock()
            .unwrap()
            .get(table)
            .map(|t| {
                t.iter()
                    .take(limit)
                    .map(|r| (r.id.clone(), r.payload.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }
    fn count(&self, table: &str) -> StorageResult<usize> {
        Ok(self
            .tables
            .lock()
            .unwrap()
            .get(table)
            .map_or(0, |t| t.len()))
    }
    fn clear(&self, table: &str) -> StorageResult<()> {
        self.tables.lock().unwrap().remove(table);
        Ok(())
    }
}

/// A runtime and a [`NoteStore`] over `kv` / `vec` with the fake model
/// (resident after its first embed; loads instantly).
pub(crate) fn store_over(kv: Arc<MemKv>, vec: Arc<MemVec>) -> (NoteStore, tokio::runtime::Runtime) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let embedder = Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    ));
    (NoteStore::new(kv, vec, embedder, rt.handle().clone()), rt)
}
