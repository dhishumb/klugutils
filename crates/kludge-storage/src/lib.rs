//! Storage layer for kludge.
//!
//! Three trait surfaces — [`KvStore`] for byte-level namespaced KV
//! tables, [`VectorStore`] for embedding-indexed tables and
//! [`TextSearch`] for the full-text indexes beside some of them. All are
//! satisfied by [`SqliteStore`]: one SQLite file (`~/.kludge/kludge.db`)
//! with sqlite-vec for the vectors and FTS5 for the text. [`open`] is
//! how the server and the CLI get it (it migrates a 3.x store on the
//! first start: see [`migrate`]).
//!
//! [`SledStore`] sticks around purely so the `kludge migrate-sled`
//! one-shot can still read an existing `~/.kludge/db`. Nothing in the
//! running TUI touches it.
//!
//! The trait API is **sync**: a row-at-a-time SQLite call takes
//! microseconds, so the render loop's neighbours (key handlers,
//! ex-commands) call it directly and nothing needs a runtime.

mod cloud_creds;
mod config_store;
mod env_store;
pub mod fts;
pub mod migrate;
mod sled_store;
mod sqlite_store;
mod traits;

pub use cloud_creds::{
    CLOUD_CREDS_TABLE, CLOUD_VALKEY_AWS_TABLE, CLOUD_VALKEY_TABLE, HTTP_HISTORY_BODY_TABLE,
    HTTP_HISTORY_TABLE, HTTP_OAUTH_TOKENS_TABLE, MASKED_TABLES, NOTES_TABLE, NOTES_TRASH_TABLE,
    NOTES_VAULT_TABLE, bump_cloud_creds_generation, cloud_creds_generation,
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
pub use fts::{CODER_CHUNKS_TABLE, KG_CHUNKS_TEXT, KG_SYMBOLS_TABLE};
pub use migrate::{MigrateOptions, OpenedStore, StorePaths, open, open_with};
pub use sled_store::SledStore;
pub use sqlite_store::{SCHEMA_VERSION, SqliteStore, default_db_path};
pub use traits::{
    CompactReport, KvHandle, KvStore, SearchHit, StorageError, StorageResult, TableStats, TextHit,
    TextSearch, VectorHandle, VectorRow, VectorStore,
};
