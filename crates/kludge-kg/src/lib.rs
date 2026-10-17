//! kludge's code index (the "knowledge graph" over code): walks roots,
//! scans declarations ([`symbols`]), cuts item-shaped chunks
//! ([`chunk`]), embeds them through an [`Embedder`], and answers hybrid
//! searches (vectors + full text + exact symbol names, [`hybrid`]),
//! `uses` edges between symbols ([`edges`]) and one hub per repo
//! ([`hub`]: languages, layout, entry points, the [`manifests`]'
//! dependencies, `dep` / `depends` edges).
//!
//! Nothing here depends on a tab crate or on kludge-agents (which
//! implements [`Embedder`] for its `EmbeddingClient` and re-exports
//! [`index`] and [`walk`] under their old paths).

pub mod chunk;
pub mod code_links;
pub mod edges;
pub mod embedder;
pub mod hub;
pub mod hybrid;
pub mod index;
pub mod manifests;
pub mod neighbourhood;
pub mod symbols;
pub mod walk;

#[cfg(test)]
mod probe;

pub use chunk::{Chunk, chunk_file, chunk_lines, embed_text};
pub use edges::{DEP, DEPENDS, Edge, SymbolId, USES};
pub use embedder::{Embedder, HashEmbedder};
pub use hub::{Dep, REPOS_TABLE, RepoHub, watch_targets};
pub use index::{Hit, INDEX_VERSION, Index, IndexProgress, IndexStats};
pub use neighbourhood::{
    Neighbourhood, NeighbourhoodOpts, NoteHit, NoteRef, Packed, Section, SectionKind, est_tokens,
};
pub use symbols::{Lang, Symbol, SymbolKind, lang_of, scan};
