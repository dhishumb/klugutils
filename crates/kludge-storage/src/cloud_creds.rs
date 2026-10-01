//! The Cloud tab's stored temporary credentials: the table name, the
//! masked-table list the DB browser honours, and the process-wide
//! generation every removal bumps. The rows themselves are written and
//! read by `kludge_tab_cloud::auth::store` (this crate knows no AWS
//! types).

use std::sync::atomic::{AtomicU64, Ordering};

/// One row per profile: the temporary credentials a login command
/// produced, until they expire (`kludge cloud logout` removes them).
pub const CLOUD_CREDS_TABLE: &str = "cloud/creds";

/// Tables whose values are secrets: the DB browser shows each value as
/// `********` (`kludge db list` still counts the rows).
pub const MASKED_TABLES: &[&str] = &[CLOUD_CREDS_TABLE];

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
