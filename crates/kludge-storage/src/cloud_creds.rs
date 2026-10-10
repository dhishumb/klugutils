//! The Cloud tab's stored temporary credentials: the table name, the
//! masked-table list the DB browser honours, and the process-wide
//! generation every removal bumps. The rows themselves are written and
//! read by `kludge_tab_cloud::auth::store` (this crate knows no AWS
//! types).

use std::sync::atomic::{AtomicU64, Ordering};

/// One row per profile: the temporary credentials a login command
/// produced, until they expire (`kludge cloud logout` removes them).
pub const CLOUD_CREDS_TABLE: &str = "cloud/creds";

/// The Cloud tab's Valkey connections, one row per connection (key =
/// name): `{v, name, url, auth}` - a `url` connection's URL may hold a
/// password, so the table is masked too.
pub const CLOUD_VALKEY_TABLE: &str = "cloud/valkey";

/// The Cloud tab's ElastiCache discovery cache: one row per (profile,
/// credential-inputs fingerprint, region) - the serverless caches,
/// replication groups and users the `Describe*` calls listed, with the
/// time they were listed (24 h). No secret: names, endpoints, flags.
pub const CLOUD_VALKEY_AWS_TABLE: &str = "cloud/valkey_aws";

/// The HTTP tab's request history (key = the send's time in
/// microseconds, big-endian): full-text indexed with its bodies.
pub const HTTP_HISTORY_TABLE: &str = "http/history";

/// The kept response bodies of [`HTTP_HISTORY_TABLE`] (same keys).
pub const HTTP_HISTORY_BODY_TABLE: &str = "http/history_body";

/// The HTTP tab's OAuth token cache (token presets and manual OAuth
/// configs), one row per configuration hash: access / refresh tokens.
pub const HTTP_OAUTH_TOKENS_TABLE: &str = "http/oauth_tokens";

/// Tables whose values are secrets: the DB browser shows each value as
/// `********` (`kludge db list` still counts the rows).
pub const MASKED_TABLES: &[&str] = &[
    CLOUD_CREDS_TABLE,
    CLOUD_VALKEY_TABLE,
    HTTP_OAUTH_TOKENS_TABLE,
];

/// The Notes tab's notes (a vector table: id + embedding + the note as
/// JSON). Named here so the DB view can tell it apart without depending
/// on the Notes crate; a row is edited only in the Notes view, which
/// keeps the embedding in step with the text.
pub const NOTES_TABLE: &str = "notes/items";

/// Trashed notes (KV: note id -> `{ "note": <payload>, "trashed_at": secs }`).
/// `d` in the Notes tab moves a note here (its vector row is deleted);
/// a restore re-embeds it, `[notes] trash_days` purges by age.
pub const NOTES_TRASH_TABLE: &str = "notes/trash";

/// The Notes vault sync state (KV: `<vault root>\n<note id>` -> the file
/// path, its hash and the note's `updated_at` at the last sync), so the
/// sync can tell which side changed.
pub const NOTES_VAULT_TABLE: &str = "notes/vault";

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Bumped whenever stored cloud credentials are removed in this process
/// (a logout through the server, a `kludge db delete` / drop, the DB
/// tab). Sessions drop what they hold in memory when it moved, so a
/// logout is not undone by a cached copy.
pub fn cloud_creds_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Mark the stored cloud credentials as removed (see
/// [`cloud_creds_generation`]).
pub fn bump_cloud_creds_generation() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}
