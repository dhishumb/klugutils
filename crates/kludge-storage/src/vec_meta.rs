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
//!
//! A table rebuilt from scratch for a new model (the code index: its
//! chunks dropped, every root run again) keeps a [`Reembed`] record in
//! [`REEMBED_TABLE`] (`vec/reembed`) until the rebuild ends: the rows it
//! held before (the progress' `total`, surviving a restart), who wrote
//! them, the model it is rebuilt for and what the rebuild re-runs. While
//! it is there the table's verdict is [`Verdict::Reembedding`] (never
//! `Ok`), and a table dropped and not yet recreated is still listed (0
//! rows). Clearing or dropping the table forgets it too.

use serde::{Deserialize, Serialize};

use crate::traits::{KvStore, StorageResult, VectorStore};

/// KV table: vector table name -> [`VecIdentity`] JSON.
pub const VEC_META_TABLE: &str = "vec/meta";

/// KV table: vector table name -> [`Reembed`] JSON, while the table is
/// rebuilt from scratch for another model.
pub const REEMBED_TABLE: &str = "vec/reembed";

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

/// A table being rebuilt from scratch for another model (the code
/// index's re-embed): written before its rows are dropped, removed when
/// the rebuild ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reembed {
    /// Rows the table held before the rebuild (the progress' total).
    pub total: usize,
    /// Who wrote those rows (`None`: a legacy table).
    pub old: Option<VecIdentity>,
    /// The backend the table is rebuilt for.
    pub backend: String,
    /// The model the table is rebuilt for.
    pub model: String,
    /// What the rebuild re-runs (the code index: its roots).
    #[serde(default)]
    pub roots: Vec<String>,
}

/// The rebuild record of `table`, while there is one.
pub fn reembed_of(kv: &dyn KvStore, table: &str) -> Option<Reembed> {
    let bytes = kv.get(REEMBED_TABLE, table.as_bytes()).ok().flatten()?;
    serde_json::from_slice(&bytes).ok()
}

/// Record that `table` is being rebuilt (see [`Reembed`]).
pub fn record_reembed(kv: &dyn KvStore, table: &str, r: &Reembed) -> StorageResult<()> {
    let bytes = serde_json::to_vec(r).map_err(|e| e.to_string())?;
    kv.put(REEMBED_TABLE, table.as_bytes(), &bytes)
}

/// The rebuild of `table` ended: forget its record.
pub fn clear_reembed(kv: &dyn KvStore, table: &str) -> StorageResult<()> {
    if kv.get(REEMBED_TABLE, table.as_bytes())?.is_none() {
        return Ok(());
    }
    kv.delete(REEMBED_TABLE, table.as_bytes())
}

/// One vector table, as the status lines show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VecTableInfo {
    pub table: String,
    pub rows: usize,
    /// The vec0 table's dimension (0: dropped for a rebuild, not
    /// recreated yet).
    pub dim: usize,
    /// What [`record`] wrote; `None` for a legacy table.
    pub identity: Option<VecIdentity>,
    /// The rebuild in progress, if any ([`reembed_of`]).
    pub reembed: Option<Reembed>,
}

impl VecTableInfo {
    /// The model column: the recorded model, else the one a rebuild is
    /// for, else `unknown`.
    pub fn model_label(&self) -> &str {
        self.identity
            .as_ref()
            .map(|i| i.model.as_str())
            .or(self.reembed.as_ref().map(|r| r.model.as_str()))
            .unwrap_or("unknown")
    }

    /// `(done, total)` while a rebuild runs: the rows written so far and
    /// the rows the table held before.
    pub fn reembed_progress(&self) -> Option<(usize, usize)> {
        self.reembed.as_ref().map(|r| (self.rows, r.total))
    }
}

/// Every vector table the store holds, with its rows, dimension and
/// recorded identity, then every table a rebuild dropped and has not
/// recreated yet (0 rows, dim 0). Store reads only.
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
            reembed: reembed_of(kv, &table),
            table,
        });
    }
    for (key, bytes) in kv.iter_prefix(REEMBED_TABLE, b"").unwrap_or_default() {
        let table = String::from_utf8_lossy(&key).into_owned();
        if out.iter().any(|i| i.table == table) {
            continue;
        }
        let Ok(r) = serde_json::from_slice::<Reembed>(&bytes) else {
            continue;
        };
        out.push(VecTableInfo {
            table,
            rows: 0,
            dim: 0,
            identity: None,
            reembed: Some(r),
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
    /// Being rebuilt for the active model ([`Reembed`]): `done` rows
    /// written of the `total` it held before.
    Reembedding { done: usize, total: usize },
}

impl Verdict {
    /// Whether the table must be re-embedded.
    pub fn is_mismatch(&self) -> bool {
        matches!(self, Verdict::Mismatch(_))
    }
}

/// Compare `info` with `active`. The model decides (two models of one
/// dimension make incomparable vectors); a dimension that differs is a
/// mismatch whatever the record says. A rebuild for the active model is
/// [`Verdict::Reembedding`] until it ends (one for another model is
/// judged like any table).
pub fn verdict(info: &VecTableInfo, active: &ActiveIdentity) -> Verdict {
    if let Some(r) = &info.reembed
        && r.backend == active.backend
        && r.model == active.model
    {
        return Verdict::Reembedding {
            done: info.rows,
            total: r.total,
        };
    }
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
/// the model: `ok`, `MISMATCH - ...`, `empty`); a dropped table's
/// dimension is `-`.
pub fn table_line(info: &VecTableInfo, tail: &str) -> String {
    let dim = if info.dim == 0 {
        "-".to_string()
    } else {
        format!("{}-dim", info.dim)
    };
    format!(
        "{}  {} row{}  {dim}  {}  {tail}",
        info.table,
        info.rows,
        if info.rows == 1 { "" } else { "s" },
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
            reembed: None,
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
