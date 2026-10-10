//! Storage layer for kludge.
//!
//! Two trait surfaces — [`KvStore`] for byte-level namespaced KV
//! tables and [`VectorStore`] for embedding-indexed tables. Both are
//! satisfied by [`LanceStore`], the live backend.
//!
//! [`SledStore`] sticks around purely so the `kludge migrate-sled`
//! one-shot can still read an existing `~/.kludge/db`. Nothing in the
//! running TUI touches it.
//!
//! Trait API is **sync** — most kludge call sites are sync (Ratatui
//! render loop, ex-commands), so the LanceDB-backed impl `block_on`s
//! its async API on a [`tokio::runtime::Handle`] passed in at
//! construction.

mod cloud_creds;
mod config_store;
mod env_store;
mod lance_store;
mod sled_store;
mod traits;

pub use cloud_creds::{
    CLOUD_CREDS_TABLE, CLOUD_VALKEY_AWS_TABLE, CLOUD_VALKEY_TABLE, HTTP_OAUTH_TOKENS_TABLE,
    MASKED_TABLES, NOTES_TABLE, NOTES_TRASH_TABLE, NOTES_VAULT_TABLE, bump_cloud_creds_generation,
    cloud_creds_generation,
};
pub use config_store::{
    ConfigStore, DOCS_TABLE, DocInfo, HISTORY_KEEP, HISTORY_TABLE, HistoryEntry, ImportReport,
    META_TABLE, doc, is_valid_doc,
};

pub use env_store::{
    CLOUD_SEED_KEYS, DEFAULT_PROFILES, Dotenv, DotenvError, ENV_HISTORY_KEEP, ENV_HISTORY_TABLE,
    ENV_META_TABLE, ENV_PROFILES_TABLE, EnvHistoryEntry, EnvProfile, EnvStore, EnvVar, MASK,
    MergeCounts, MigrationReport, RawCounts, SHARED_PROFILE, Section, SectionedDotenv, SetOutcome,
    dotenv_line, generation as env_generation, is_secret_key, is_valid_key, is_valid_profile_name,
    normalize_profile_name, parse_dotenv, parse_sections, section_marker, template_base, to_dotenv,
    to_sectioned_dotenv,
};
pub use lance_store::LanceStore;
pub use sled_store::SledStore;
pub use traits::{
    CompactReport, KvHandle, KvStore, SearchHit, StorageError, StorageResult, TableStats,
    VectorHandle, VectorRow, VectorStore,
};
