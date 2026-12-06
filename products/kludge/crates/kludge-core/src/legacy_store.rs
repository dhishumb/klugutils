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

/// `~/.kludge` when it still holds kludge's files and
/// `~/.klugutils/data/kludge` does not exist (the move never happened
/// here), as the one line the server log (at start) and the terminal that
/// starts a server print; `None` when `$KLUDGE_DB_PATH` puts the store
/// elsewhere. Kludge carries on with the new folder; nothing is moved.
pub(crate) fn unmigrated_line() -> Option<String> {
    if std::env::var_os("KLUDGE_DB_PATH").is_some_and(|p| !p.is_empty()) {
        return None;
    }
    let old = klug_paths::unmigrated(klug_paths::Product::Kludge)?;
    Some(unmigrated_line_for(&old, dirs::home_dir().as_deref()))
}

fn unmigrated_line_for(old: &Path, home: Option<&Path>) -> String {
    format!(
        "kludge: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
        shown(old, home)
    )
}

/// 7.1.1: the line `kludge db list` and the server log (at start) print
/// for each plaintext leftover of an older kludge in the data dir;
/// `{path}` and `{what}` are filled by [`leftover_line`]. Never deleted.
pub const LEGACY_LEFTOVER_LINE: &str = "legacy: {path} ({what}) is plaintext from an older kludge; remove it when you no longer need it";

/// A leftover of an older kludge in the data dir, named by its name only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Leftover {
    pub path: PathBuf,
    pub what: &'static str,
}

/// What a data-dir entry named `name` is, when it is a leftover: by name
/// alone (and, for `db/`, that a `conf` is in it) - nothing is opened.
fn leftover_kind(dir: &Path, name: &str, is_dir: bool) -> Option<&'static str> {
    match name {
        SLED_DIR if is_dir && dir.join(SLED_DIR).join("conf").exists() => {
            Some("a pre-v2 sled store")
        }
        "imported" if is_dir => Some("legacy configs (imported)"),
        _ if !is_dir && name.starts_with("config.toml.bak.") => Some("an old config backup"),
        _ if !is_dir
            && name.len() > "config.default..toml".len()
            && name.starts_with("config.default.")
            && name.ends_with(".toml") =>
        {
            Some("an old default config")
        }
        _ => None,
    }
}

/// The leftovers in the data dir `dir`, in name order: a sled `db/` (one
/// holding `conf`), `config.toml.bak.*`, `config.default.*.toml`,
/// `imported/`. Reads the directory's names only; a symlink is not one.
pub(crate) fn legacy_leftovers(dir: &Path) -> Vec<Leftover> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Leftover> = rd
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_symlink() {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let what = leftover_kind(dir, &name, ft.is_dir())?;
            Some(Leftover {
                path: e.path(),
                what,
            })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// One [`LEGACY_LEFTOVER_LINE`], the path shown `~/...` under `home`.
pub(crate) fn leftover_line(l: &Leftover, home: Option<&Path>) -> String {
    LEGACY_LEFTOVER_LINE
        .replace("{path}", &shown(&l.path, home))
        .replace("{what}", l.what)
}

/// Every leftover line for the default store's data dir.
pub(crate) fn leftover_lines() -> Vec<String> {
    let db = kludge_storage::default_db_path();
    let Some(dir) = db.parent() else {
        return Vec::new();
    };
    let home = dirs::home_dir();
    legacy_leftovers(dir)
        .iter()
        .map(|l| leftover_line(l, home.as_deref()))
        .collect()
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
    fn the_leftover_line_is_pinned() {
        assert_eq!(
            LEGACY_LEFTOVER_LINE,
            "legacy: {path} ({what}) is plaintext from an older kludge; remove it when you \
             no longer need it"
        );
        let h = home("pinned");
        let l = Leftover {
            path: h.join(".kludge/db"),
            what: "a pre-v2 sled store",
        };
        assert_eq!(
            leftover_line(&l, Some(&h)),
            "legacy: ~/.kludge/db (a pre-v2 sled store) is plaintext from an older kludge; \
             remove it when you no longer need it"
        );
    }

    /// The 7.1.0 install's names: each leftover named once, by its name,
    /// nothing else; nothing opened, nothing removed.
    #[test]
    fn leftovers_are_named_by_name_and_kept() {
        let h = home("leftovers");
        let k = h.join(".kludge");
        for d in [
            "db/blobs",
            "imported",
            "dap",
            "agents.example",
            "routing.example",
            "rules.example",
            "models",
        ] {
            std::fs::create_dir_all(k.join(d)).unwrap();
        }
        for f in [
            "db/conf",
            "db/db",
            "kludge.db",
            "config.default.v1.4.0.toml",
            "config.toml.bak.20260510-123330",
            "config.toml",
            "config.default.toml",
            "draft.log",
            "examples.README.md",
        ] {
            std::fs::write(k.join(f), b"x").unwrap();
        }
        // A symlink by a leftover's name is not one.
        std::os::unix::fs::symlink(k.join("draft.log"), k.join("config.toml.bak.link")).unwrap();
        let lines: Vec<String> = legacy_leftovers(&k)
            .iter()
            .map(|l| leftover_line(l, Some(&h)))
            .collect();
        let tail = "is plaintext from an older kludge; remove it when you no longer need it";
        assert_eq!(
            lines,
            vec![
                format!(
                    "legacy: ~/.kludge/config.default.v1.4.0.toml (an old default config) {tail}"
                ),
                format!(
                    "legacy: ~/.kludge/config.toml.bak.20260510-123330 (an old config backup) {tail}"
                ),
                format!("legacy: ~/.kludge/db (a pre-v2 sled store) {tail}"),
                format!("legacy: ~/.kludge/imported (legacy configs (imported)) {tail}"),
            ]
        );
        assert!(
            k.join("db/conf").exists() && k.join("imported").exists(),
            "kept"
        );
        // A `db/` without `conf` is not a sled store.
        std::fs::remove_file(k.join("db/conf")).unwrap();
        assert!(legacy_leftovers(&k).iter().all(|l| !l.path.ends_with("db")));
    }

    #[test]
    fn the_unmigrated_line_names_the_old_folder_under_the_home() {
        let h = home("unmigrated");
        assert_eq!(
            unmigrated_line_for(&h.join(".kludge"), Some(&h)),
            "kludge: your files are still in ~/.kludge; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."
        );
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
