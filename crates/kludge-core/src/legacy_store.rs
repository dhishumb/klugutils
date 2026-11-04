//! The safety net for a home this build cannot read. After 6.0.1 kludge
//! dropped two old stores' readers - the 3.x LanceDB directory (`lance/`, which
//! 4.0..=6.0.1 migrated on the first start) and the pre-v2 sled store
//! (`db/`, which `kludge migrate-sled` copied). Opening the store over
//! either would create an empty `kludge.db` beside the user's data and
//! start on nothing, so the server, standalone, the client before it
//! spawns one and every CLI command that opens the store refuse instead
//! and name the release that still converts it.

use std::path::{Path, PathBuf};

use color_eyre::eyre::eyre;

/// The last release that reads both old stores.
pub(crate) const CONVERTING_RELEASE: &str = "v6.0.1";

/// The 3.x store's directory beside the database (a `lance.bak-*`
/// backup is a finished migration's, not this).
const LANCE_DIR: &str = "lance";

/// The pre-v2 sled store's directory beside the database.
const SLED_DIR: &str = "db";

/// What to tell the user when `db` does not exist yet but its directory
/// holds a store this build cannot read (`lance/`, or a sled `db/` - one
/// with sled's `conf` file); `None` otherwise. `home` only shortens the
/// paths shown to `~/...`.
pub(crate) fn legacy_store_notice(db: &Path, home: Option<&Path>) -> Option<String> {
    if db.exists() {
        return None;
    }
    let dir = db.parent().unwrap_or(Path::new("."));
    let lance = dir.join(LANCE_DIR);
    if lance.is_dir() {
        return Some(format!(
            "a 3.x store is at {} and this build no longer reads it: install \
             {CONVERTING_RELEASE} once (git checkout {CONVERTING_RELEASE} && \
             ./scripts/install.sh --upgrade && kludge server start) to convert it, \
             then upgrade - or move it away to start with an empty store",
            shown(&lance, home)
        ));
    }
    let sled = dir.join(SLED_DIR);
    if sled.join("conf").is_file() {
        return Some(format!(
            "a pre-v2 sled store is at {} and this build no longer reads it: install \
             {CONVERTING_RELEASE} once (git checkout {CONVERTING_RELEASE} && \
             ./scripts/install.sh --upgrade && kludge migrate-sled) to convert it, \
             then upgrade - or move it away to start with an empty store",
            shown(&sled, home)
        ));
    }
    None
}

/// `Err(notice)` when the default database's home holds only a store
/// this build cannot read (see [`legacy_store_notice`]).
pub(crate) fn refuse_legacy_store() -> color_eyre::Result<()> {
    let db = kludge_storage::default_db_path();
    match legacy_store_notice(&db, dirs::home_dir().as_deref()) {
        Some(notice) => Err(eyre!("{notice}")),
        None => Ok(()),
    }
}

fn shown(p: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| p.strip_prefix(h).ok().map(PathBuf::from)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let h = crate::search::test_dir(&format!("legacy-{tag}"));
        std::fs::create_dir_all(h.join(".kludge")).unwrap();
        h
    }

    fn db_of(h: &Path) -> PathBuf {
        h.join(".kludge").join("kludge.db")
    }

    #[test]
    fn a_live_lance_dir_and_no_database_is_refused() {
        let h = home("lance");
        std::fs::create_dir_all(h.join(".kludge/lance/http__sep__collections.lance")).unwrap();
        let n = legacy_store_notice(&db_of(&h), Some(&h)).expect("a notice");
        assert_eq!(
            n,
            "a 3.x store is at ~/.kludge/lance and this build no longer reads it: install \
             v6.0.1 once (git checkout v6.0.1 && ./scripts/install.sh --upgrade && kludge \
             server start) to convert it, then upgrade - or move it away to start with an \
             empty store"
        );
        assert!(!db_of(&h).exists(), "the check creates nothing");
    }

    #[test]
    fn a_lance_backup_alone_is_a_finished_migration() {
        let h = home("bak");
        std::fs::create_dir_all(h.join(".kludge/lance.bak-20261010-120000")).unwrap();
        assert_eq!(legacy_store_notice(&db_of(&h), Some(&h)), None);
    }

    #[test]
    fn a_database_present_wins_over_either_old_store() {
        let h = home("db");
        std::fs::create_dir_all(h.join(".kludge/lance")).unwrap();
        std::fs::create_dir_all(h.join(".kludge/db")).unwrap();
        std::fs::write(h.join(".kludge/db/conf"), b"segment_size: 524288\n").unwrap();
        std::fs::write(db_of(&h), b"").unwrap();
        assert_eq!(legacy_store_notice(&db_of(&h), Some(&h)), None);
    }

    #[test]
    fn a_sled_store_and_no_database_is_refused() {
        let h = home("sled");
        std::fs::create_dir_all(h.join(".kludge/db")).unwrap();
        // A `db/` without sled's `conf` is not a sled store.
        assert_eq!(legacy_store_notice(&db_of(&h), Some(&h)), None);
        std::fs::write(h.join(".kludge/db/conf"), b"segment_size: 524288\n").unwrap();
        let n = legacy_store_notice(&db_of(&h), Some(&h)).expect("a notice");
        assert!(
            n.starts_with(
                "a pre-v2 sled store is at ~/.kludge/db and this build no longer reads it"
            ),
            "{n}"
        );
        assert!(n.contains("kludge migrate-sled"), "{n}");
    }

    #[test]
    fn an_empty_home_starts_fresh() {
        let h = home("empty");
        assert_eq!(legacy_store_notice(&db_of(&h), Some(&h)), None);
        // Outside the home the path is shown as is.
        let other = crate::search::test_dir("legacy-other");
        std::fs::create_dir_all(other.join("lance")).unwrap();
        let n = legacy_store_notice(&other.join("kludge.db"), Some(&h)).unwrap();
        assert!(
            n.contains(&other.join("lance").display().to_string()),
            "{n}"
        );
    }
}
