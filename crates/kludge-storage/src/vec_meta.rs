//! Which embedder wrote each vector table.
//!
//! A vector table's vectors are only comparable with a query embedded by
//! the same model. The store cannot tell a `nomic-embed-text` vector from
//! a `bge-small` one, so every writer records the embedder it used in the
//! KV table [`VEC_META_TABLE`] (`vec/meta`), keyed by the vector table's
//! name: `{backend, model, dim}` JSON. A table with rows and no record is
//! a *legacy* table (written before 6.7): its model is unknown, its
//! dimension is the vec0 table's.
//!
//! [`verdict`] compares a table with the active embedder; the server's
//! conversion (kludge-core `reembed.rs`) re-embeds a mismatched table,
//! `kludge server status` / `kludge embeddings check` / `kludge db list`
//! print it. Clearing or dropping a vector table forgets its record (in
//! the same transaction, `SqliteStore`).

use serde::{Deserialize, Serialize};

use crate::traits::{KvStore, StorageResult, VectorStore};

/// KV table: vector table name -> [`VecIdentity`] JSON.
pub const VEC_META_TABLE: &str = "vec/meta";

/// The embedder a vector table's vectors came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VecIdentity {
    /// `bundled` / `ollama` / `openai_compat` (the embedder's backend label).
    pub backend: String,
    /// The `[router.embeddings] model`.
    pub model: String,
    /// The vectors' dimension.
    pub dim: usize,
}

impl VecIdentity {
    /// An identity from its parts.
    pub fn new(backend: impl Into<String>, model: impl Into<String>, dim: usize) -> Self {
        Self {
            backend: backend.into(),
            model: model.into(),
            dim,
        }
    }

    /// `bundled bge-small-en-v1.5 (384-dim)`.
    pub fn label(&self) -> String {
        format!("{} {} ({}-dim)", self.backend, self.model, self.dim)
    }
}

/// The identity recorded for `table`, if any (a legacy table has none).
pub fn recorded(kv: &dyn KvStore, table: &str) -> Option<VecIdentity> {
    let bytes = kv.get(VEC_META_TABLE, table.as_bytes()).ok().flatten()?;
    serde_json::from_slice(&bytes).ok()
}

/// Record that `table`'s vectors come from `id`. Writes only when the
/// record differs, so a writer may call it after every upsert.
pub fn record(kv: &dyn KvStore, table: &str, id: &VecIdentity) -> StorageResult<()> {
    if recorded(kv, table).as_ref() == Some(id) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(id).map_err(|e| e.to_string())?;
    kv.put(VEC_META_TABLE, table.as_bytes(), &bytes)
}

/// One vector table, as the status lines show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VecTableInfo {
    pub table: String,
    pub rows: usize,
    /// The vec0 table's dimension.
    pub dim: usize,
    /// What [`record`] wrote; `None` for a legacy table.
    pub identity: Option<VecIdentity>,
}

impl VecTableInfo {
    /// The model column: the recorded model, or `unknown`.
    pub fn model_label(&self) -> &str {
        self.identity
            .as_ref()
            .map(|i| i.model.as_str())
            .unwrap_or("unknown")
    }
}

/// Every vector table the store holds, with its rows, dimension and
/// recorded identity. Store reads only.
pub fn vector_tables(kv: &dyn KvStore, vec: &dyn VectorStore) -> StorageResult<Vec<VecTableInfo>> {
    let mut out = Vec::new();
    for table in vec.vector_tables()? {
        let Some(dim) = vec.dim(&table)? else {
            continue;
        };
        out.push(VecTableInfo {
            rows: vec.count(&table)?,
            dim,
            identity: recorded(kv, &table),
            table,
        });
    }
    Ok(out)
}

/// What the active embedder makes: its backend, model and - once known
/// (after an embed, or from the bundled model's config) - dimension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveIdentity {
    pub backend: String,
    pub model: String,
    pub dim: Option<usize>,
}

impl ActiveIdentity {
    /// `bundled bge-small-en-v1.5 (384-dim)`, `ollama x (dim unknown)`.
    pub fn label(&self) -> String {
        match self.dim {
            Some(d) => format!("{} {} ({d}-dim)", self.backend, self.model),
            None => format!("{} {} (dim unknown)", self.backend, self.model),
        }
    }

    /// The identity to record, when the dimension is known.
    pub fn known(&self) -> Option<VecIdentity> {
        Some(VecIdentity::new(&self.backend, &self.model, self.dim?))
    }
}

/// A vector table measured against the active embedder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No rows: nothing to compare.
    Empty,
    /// Written by the active embedder.
    Ok,
    /// A legacy table (no record) at the active embedder's dimension:
    /// assumed to be its vectors, and recorded as such.
    AssumedMatch,
    /// Written by another embedder (the text says by which), or at
    /// another dimension: every search is wrong or fails until it is
    /// re-embedded.
    Mismatch(String),
    /// A legacy table, and the active embedder's dimension is not known
    /// yet (an HTTP backend before its first embed).
    Unknown,
}

impl Verdict {
    /// Whether the table must be re-embedded.
    pub fn is_mismatch(&self) -> bool {
        matches!(self, Verdict::Mismatch(_))
    }
}

/// Compare `info` with `active`. The model decides (two models of one
/// dimension make incomparable vectors); a dimension that differs is a
/// mismatch whatever the record says.
pub fn verdict(info: &VecTableInfo, active: &ActiveIdentity) -> Verdict {
    if info.rows == 0 {
        return Verdict::Empty;
    }
    if let Some(d) = active.dim
        && d != info.dim
    {
        let by = match &info.identity {
            Some(id) => format!("written by {} {}", id.backend, id.model),
            None => "written by an unknown model".to_string(),
        };
        return Verdict::Mismatch(format!(
            "{by} at {}-dim, the active model makes {d}",
            info.dim
        ));
    }
    match &info.identity {
        Some(id) if id.backend == active.backend && id.model == active.model => Verdict::Ok,
        Some(id) => Verdict::Mismatch(format!(
            "written by {} {}, the active model is {} {}",
            id.backend, id.model, active.backend, active.model
        )),
        None if active.dim.is_some() => Verdict::AssumedMatch,
        None => Verdict::Unknown,
    }
}

/// The status line of one table: `notes/items  3 rows  768-dim
/// nomic-embed-text  MISMATCH - re-embedding` (`tail` is what follows
/// the model: `ok`, `MISMATCH - ...`, `empty`).
pub fn table_line(info: &VecTableInfo, tail: &str) -> String {
    format!(
        "{}  {} row{}  {}-dim  {}  {tail}",
        info.table,
        info.rows,
        if info.rows == 1 { "" } else { "s" },
        info.dim,
        info.model_label()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(rows: usize, dim: usize, id: Option<VecIdentity>) -> VecTableInfo {
        VecTableInfo {
            table: "notes/items".into(),
            rows,
            dim,
            identity: id,
        }
    }

    fn active(model: &str, dim: Option<usize>) -> ActiveIdentity {
        ActiveIdentity {
            backend: "bundled".into(),
            model: model.into(),
            dim,
        }
    }

    #[test]
    fn verdicts_cover_every_case() {
        let bge = VecIdentity::new("bundled", "bge", 384);
        let nomic = VecIdentity::new("ollama", "nomic", 768);
        assert_eq!(
            verdict(&info(0, 768, None), &active("bge", Some(384))),
            Verdict::Empty
        );
        assert_eq!(
            verdict(&info(3, 384, Some(bge.clone())), &active("bge", Some(384))),
            Verdict::Ok
        );
        assert_eq!(
            verdict(&info(3, 384, Some(bge)), &active("bge", None)),
            Verdict::Ok,
            "a recorded same model needs no dimension"
        );
        assert!(
            verdict(
                &info(3, 768, Some(nomic.clone())),
                &active("bge", Some(384))
            )
            .is_mismatch()
        );
        // Same dimension, another model: the ranking would be garbage.
        let other768 = ActiveIdentity {
            backend: "ollama".into(),
            model: "mxbai".into(),
            dim: Some(768),
        };
        assert!(verdict(&info(3, 768, Some(nomic)), &other768).is_mismatch());
        // Legacy tables.
        assert_eq!(
            verdict(&info(3, 384, None), &active("bge", Some(384))),
            Verdict::AssumedMatch
        );
        assert!(verdict(&info(3, 768, None), &active("bge", Some(384))).is_mismatch());
        assert_eq!(
            verdict(&info(3, 768, None), &active("bge", None)),
            Verdict::Unknown
        );
    }

    #[test]
    fn lines_name_the_table_rows_dim_and_model() {
        let i = info(
            3,
            768,
            Some(VecIdentity::new("ollama", "nomic-embed-text", 768)),
        );
        assert_eq!(
            table_line(&i, "MISMATCH - re-embedding"),
            "notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH - re-embedding"
        );
        assert_eq!(
            table_line(&info(1, 384, None), "ok"),
            "notes/items  1 row  384-dim  unknown  ok"
        );
        assert_eq!(
            VecIdentity::new("bundled", "bge-small-en-v1.5", 384).label(),
            "bundled bge-small-en-v1.5 (384-dim)"
        );
    }
}
