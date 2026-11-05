//! The notes as stored: one shared surface over the vector table
//! (`notes/items`), the trash (`notes/trash`) and the image bytes
//! (`notes/images`), used by the tab, the importer, the vault sync and
//! the `kludge notes` CLI alike.
//!
//! Every write that changes a note's text re-embeds it (`title + "\n" +
//! body`). The embed `block_on`s the runtime, so call these from the
//! session loop, a std thread or the CLI's main thread - never from
//! inside a tokio task.

use std::sync::Arc;

use kludge_agents::embeddings::EmbeddingClient;
use kludge_storage::{KvStore, VectorRow, VectorStore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use crate::{IMAGES_TABLE, NOTES_TABLE, NoteAttachment, NotePayload};

/// Most rows one `list` reads (the table is human-scale; the old 1024
/// cap hid notes past it once an import brought a thousand in).
pub(crate) const LIST_LIMIT: usize = 100_000;

/// Largest image a note may carry.
pub(crate) const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// The notes' store: the vector table, the trash, the images.
#[derive(Clone)]
pub struct NoteStore {
    pub(crate) kv: Arc<dyn KvStore>,
    pub(crate) vec: Arc<dyn VectorStore>,
    pub(crate) embedder: Arc<EmbeddingClient>,
    pub(crate) rt: Handle,
}

/// One trashed note.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TrashEntry {
    #[serde(skip)]
    pub id: String,
    pub note: NotePayload,
    pub trashed_at: i64,
}

impl NoteStore {
    /// A store over the shared handles.
    pub fn new(
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn VectorStore>,
        embedder: Arc<EmbeddingClient>,
        rt: Handle,
    ) -> Self {
        Self {
            kv,
            vec,
            embedder,
            rt,
        }
    }

    /// Every live note, `(id, payload)`; rows that don't parse are skipped.
    pub(crate) fn list(&self) -> Vec<(String, NotePayload)> {
        list_payloads(&*self.vec)
    }

    /// The text a note is embedded from: every writer (the editor, the
    /// importer, the vault, the server's re-embed conversion) uses this.
    pub(crate) fn embed_text(p: &NotePayload) -> String {
        format!("{}\n{}", p.title, p.body_md)
    }

    /// [`NoteStore::embed_text`] of a stored payload (JSON as the vector
    /// table holds it). A row that is not a whole note (an older shape)
    /// gives the same `title \n body_md` from its fields; `None` when it
    /// has neither.
    pub fn embed_text_of(payload: &serde_json::Value) -> Option<String> {
        if let Ok(p) = serde_json::from_value::<NotePayload>(payload.clone()) {
            return Some(Self::embed_text(&p));
        }
        let field = |k: &str| payload.get(k).and_then(|v| v.as_str());
        let (title, body) = (field("title"), field("body_md"));
        (title.is_some() || body.is_some())
            .then(|| format!("{}\n{}", title.unwrap_or(""), body.unwrap_or("")))
    }

    /// Record the embedder beside the notes' vectors (`vec/meta`) after
    /// a write of `dim`-dim vectors: a store later read with another
    /// model is found and re-embedded.
    pub(crate) fn record_written(&self, dim: usize) {
        let _ = kludge_storage::vec_meta::record(
            self.kv.as_ref(),
            NOTES_TABLE,
            &self.embedder.written(dim),
        );
    }

    /// Embed `p` (blocks on the runtime).
    pub(crate) fn embed(&self, p: &NotePayload) -> Result<Vec<f32>, String> {
        let text = Self::embed_text(p);
        let embedder = self.embedder.clone();
        self.rt
            .block_on(async move { embedder.embed(&text).await })
            .map_err(|e| format!("embed: {e}"))
    }

    /// Embed and write one note.
    pub(crate) fn upsert(&self, id: &str, p: &NotePayload) -> Result<(), String> {
        self.upsert_many(&[(id.to_string(), p.clone())])
    }

    /// Embed every note, then write them in one batch (an import's
    /// thousand notes are one merge, not a thousand).
    pub(crate) fn upsert_many(&self, notes: &[(String, NotePayload)]) -> Result<(), String> {
        if notes.is_empty() {
            return Ok(());
        }
        let mut rows = Vec::with_capacity(notes.len());
        for (id, p) in notes {
            rows.push(VectorRow {
                id: id.clone(),
                embedding: self.embed(p)?,
                payload: serde_json::to_value(p).map_err(|e| format!("serialize: {e}"))?,
            });
        }
        self.vec
            .upsert(NOTES_TABLE, &rows)
            .map_err(|e| format!("upsert: {e}"))?;
        self.record_written(rows[0].embedding.len());
        Ok(())
    }

    /// Move a note to the trash: the payload goes to `notes/trash`, the
    /// vector row is deleted (so vector search and Related skip it).
    pub(crate) fn trash(&self, id: &str, p: &NotePayload, now: i64) -> Result<(), String> {
        let entry = TrashEntry {
            id: id.to_string(),
            note: p.clone(),
            trashed_at: now,
        };
        let bytes = serde_json::to_vec(&entry).map_err(|e| format!("serialize: {e}"))?;
        self.kv
            .put(kludge_storage::NOTES_TRASH_TABLE, id.as_bytes(), &bytes)
            .map_err(|e| format!("trash: {e}"))?;
        self.vec
            .delete(NOTES_TABLE, &[id.to_string()])
            .map_err(|e| format!("delete: {e}"))
    }

    /// The trash, most recently trashed first.
    pub(crate) fn trash_list(&self) -> Vec<TrashEntry> {
        let mut out: Vec<TrashEntry> = self
            .kv
            .iter(kludge_storage::NOTES_TRASH_TABLE, 0, LIST_LIMIT)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| {
                let mut e: TrashEntry = serde_json::from_slice(&v).ok()?;
                e.id = String::from_utf8(k).ok()?;
                Some(e)
            })
            .collect();
        out.sort_by(|a, b| b.trashed_at.cmp(&a.trashed_at).then(a.id.cmp(&b.id)));
        out
    }

    /// Bring a trashed note back (re-embedded); returns it.
    pub(crate) fn restore(&self, id: &str) -> Result<NotePayload, String> {
        let bytes = self
            .kv
            .get(kludge_storage::NOTES_TRASH_TABLE, id.as_bytes())
            .map_err(|e| format!("trash: {e}"))?
            .ok_or_else(|| format!("{id} is not in the trash"))?;
        let entry: TrashEntry =
            serde_json::from_slice(&bytes).map_err(|e| format!("trash row: {e}"))?;
        self.upsert(id, &entry.note)?;
        self.kv
            .delete(kludge_storage::NOTES_TRASH_TABLE, id.as_bytes())
            .map_err(|e| format!("trash: {e}"))?;
        Ok(entry.note)
    }

    /// Delete a trashed note for good.
    pub(crate) fn purge(&self, id: &str) -> Result<(), String> {
        self.kv
            .delete(kludge_storage::NOTES_TRASH_TABLE, id.as_bytes())
            .map_err(|e| format!("purge: {e}"))
    }

    /// Purge every note trashed more than `days` days before `now`;
    /// `days == 0` purges nothing. Returns how many went.
    pub(crate) fn purge_older_than(&self, days: u32, now: i64) -> usize {
        if days == 0 {
            return 0;
        }
        let cutoff = now - i64::from(days) * 86_400;
        self.trash_list()
            .into_iter()
            .filter(|e| e.trashed_at < cutoff)
            .filter(|e| self.purge(&e.id).is_ok())
            .count()
    }

    /// Store image bytes (decoded once for the format and size) in
    /// `notes/images`; returns the attachment's metadata. `write = false`
    /// checks without storing (an import's dry run).
    pub(crate) fn put_image(
        &self,
        bytes: &[u8],
        alt: &str,
        write: bool,
    ) -> Result<NoteAttachment, String> {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(format!("{} KB, the cap is 8 MB", bytes.len() / 1024));
        }
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| format!("format probe: {e}"))?;
        let kind = reader
            .format()
            .map(|f| format!("image/{}", format!("{f:?}").to_lowercase()))
            .unwrap_or_else(|| "image/bin".to_string());
        let (width, height) = reader
            .into_dimensions()
            .map_err(|e| format!("decode: {e}"))?;
        let id = image_id(bytes);
        if write {
            self.kv
                .put(IMAGES_TABLE, id.as_bytes(), bytes)
                .map_err(|e| format!("kv put: {e}"))?;
        }
        Ok(NoteAttachment {
            id,
            kind,
            alt: alt.to_string(),
            width,
            height,
            bytes_len: bytes.len() as u64,
        })
    }
}

/// Every live note in `vec`, `(id, payload)`; rows that don't parse are
/// skipped (the store's `list`, and the CLI's peeks).
pub(crate) fn list_payloads(vec: &dyn VectorStore) -> Vec<(String, NotePayload)> {
    vec.list(NOTES_TABLE, LIST_LIMIT)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(id, v)| Some((id, serde_json::from_value::<NotePayload>(v).ok()?)))
        .collect()
}

/// An image's attachment id: the first 8 bytes of its sha256, as hex.
pub(crate) fn image_id(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// A short content hash (the vault sync compares files by it).
pub(crate) fn text_hash(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod identity_tests {
    use std::sync::Arc;

    use super::*;
    use crate::test_support::{MemKv, MemVec, store_over};

    /// A note save records which embedder wrote the vectors, and the
    /// conversion's text of a stored payload is the save path's.
    #[test]
    fn a_save_records_the_embedder() {
        let kv = Arc::new(MemKv::default());
        let (store, _rt) = store_over(kv.clone(), Arc::new(MemVec::default()));
        assert_eq!(
            kludge_storage::vec_meta::recorded(kv.as_ref(), NOTES_TABLE),
            None
        );
        let p = crate::graph::tests::note("Sourdough", "feed it daily", &[]);
        store.upsert("n1", &p).unwrap();
        let id = kludge_storage::vec_meta::recorded(kv.as_ref(), NOTES_TABLE).unwrap();
        assert_eq!(id.backend, "bundled");
        assert_eq!(id.dim, 16);
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(
            NoteStore::embed_text_of(&json).as_deref(),
            Some(NoteStore::embed_text(&p).as_str())
        );
        assert_eq!(
            NoteStore::embed_text_of(&serde_json::json!({"title": "T"})).as_deref(),
            Some("T\n")
        );
        assert_eq!(NoteStore::embed_text_of(&serde_json::json!({"x": 1})), None);
    }
}
