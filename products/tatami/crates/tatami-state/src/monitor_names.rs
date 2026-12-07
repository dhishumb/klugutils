//! The names given to monitors (`rename-monitor`), by uuid, in a file of
//! their own (`monitor-names.json`): a name outlives every layout, so it
//! is not in `state.json`, which a desk's file replaces at a start and
//! which a start with restore off does not read. The uuid is the one a
//! desk and a restore know a monitor by (`distinct_screens` makes it
//! unique), so an unplugged monitor keeps its name for its return.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::paths::state_dir;

pub fn monitor_names_path() -> PathBuf {
    state_dir().join("monitor-names.json")
}

/// The names in `path`; none when there is no file. A file that does not
/// read or parse is logged and taken as none: a name is not worth a
/// failed start.
pub fn load_monitor_names(path: &Path) -> BTreeMap<String, String> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(e) => {
            tracing::warn!(
                "{}: not read ({e}); monitors keep their own names",
                path.display()
            );
            return BTreeMap::new();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        tracing::warn!(
            "{}: unreadable ({e}); monitors keep their own names",
            path.display()
        );
        BTreeMap::new()
    })
}

/// Write `names` to `path` whole (a temporary file renamed into place).
pub fn save_monitor_names(path: &Path, names: &BTreeMap<String, String>) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("monitor names path has no parent"))?;
    tatami_protocol::private::create_dir(dir)?;
    let body = serde_json::to_vec_pretty(names).map_err(io::Error::other)?;
    let tmp = tempfile::Builder::new()
        .prefix(".monitor-names-")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    fs::write(tmp.path(), &body)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_a_missing_or_bad_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("monitor-names.json");
        assert!(load_monitor_names(&path).is_empty());
        let mut names = BTreeMap::new();
        names.insert("u1".to_string(), "Desk left".to_string());
        names.insert("u2#2".to_string(), "Desk right".to_string());
        save_monitor_names(&path, &names).unwrap();
        assert_eq!(load_monitor_names(&path), names);
        fs::write(&path, b"{ not json").unwrap();
        assert!(load_monitor_names(&path).is_empty());
    }
}
