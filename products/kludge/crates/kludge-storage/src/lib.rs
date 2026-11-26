//! Storage layer for kludge.
//!
//! Three trait surfaces — [`KvStore`] for byte-level namespaced KV
//! tables, [`VectorStore`] for embedding-indexed tables and
//! [`TextSearch`] for the full-text indexes beside some of them. All are
//! satisfied by [`SqliteStore`]: one SQLCipher file (`~/.kludge/kludge.db`,
//! keyed from the macOS Keychain - [`key`]) with sqlite-vec for the
//! vectors and FTS5 for the text. [`open`] is how the server and the CLI
//! get it.
//!
//! The trait API is **sync**: a row-at-a-time SQLite call takes
//! microseconds, so the render loop's neighbours (key handlers,
//! ex-commands) call it directly and nothing needs a runtime.

mod cloud_creds;
mod config_store;
pub mod encrypt_migration;
mod env_store;
pub mod fts;
pub mod key;
mod mask;
mod opening;
pub mod recovery;
pub mod secret_gate;
mod sqlite_store;
mod traits;
pub mod transfer;
pub mod upgrade;
pub mod vec_meta;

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
    copied_note, dotenv_line, generation as env_generation, is_secret_key, is_valid_key,
    is_valid_profile_name, normalize_profile_name, parse_dotenv, parse_sections, section_marker,
    template_base, to_dotenv, to_sectioned_dotenv,
};
pub use fts::{CODER_CHUNKS_TABLE, KG_CHUNKS_TEXT, KG_SYMBOLS_TABLE};
pub use key::DbKey;
pub use mask::{
    Masked, SECRET_FILE_WITHHELD, Shown, is_secret_header, is_secret_path, mask_query, mask_text,
    mask_value, shown_value,
};
pub use opening::{OpenedStore, open, open_at, open_at_with_key, resolve_key, resolve_key_unsealed};
pub use sqlite_store::{SCHEMA_VERSION, SqliteStore, default_data_dir, default_db_path};
pub use traits::{
    CompactReport, KvHandle, KvStore, Replaced, SearchHit, StorageError, StorageResult, TableStats,
    TextHit, TextSearch, VectorHandle, VectorRow, VectorStore,
};
pub use vec_meta::{REEMBED_TABLE, VEC_META_TABLE, VecIdentity};

#[cfg(test)]
mod guard_tests {
    /// After 6.0.1 the 3.x LanceDB migrator and the pre-v2 sled reader went;
    /// neither stack may come back into the build (`lancedb`, any
    /// `lance*` / `arrow*` crate, `sled`), by any crate of the workspace.
    #[test]
    fn no_legacy_store_crates() {
        let lock = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
        let text = std::fs::read_to_string(&lock).expect("the workspace Cargo.lock");
        let names: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("name = \""))
            .filter_map(|l| l.strip_suffix('"'))
            .collect();
        assert!(names.len() > 100, "parsed {} packages", names.len());
        let bad: Vec<&str> = names
            .into_iter()
            .filter(|n| n.starts_with("lance") || n.starts_with("arrow") || *n == "sled")
            .collect();
        assert!(bad.is_empty(), "legacy store crates in Cargo.lock: {bad:?}");
    }
}
