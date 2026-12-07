//! A desk is the set of monitors connected right now, named by their
//! uuids. Each desk keeps its own layout file (`desks/<id>.json`, the
//! `SavedState` shape), so a laptop that is docked to two monitors at work
//! and three at home comes back to the arrangement it had on each. The id
//! is a hash of the sorted uuids: stable across reboots and independent
//! of the order macOS lists the displays in.

use std::path::Path;

use crate::schema::SavedState;
use crate::store;

/// Fingerprint of a monitor set: FNV-1a over the sorted uuids, 16 hex
/// digits. Std only; the hash needs to be stable, not fast or secret.
pub fn desk_id_of<S: AsRef<str>>(uuids: &[S]) -> String {
    let mut v: Vec<&str> = uuids.iter().map(AsRef::as_ref).collect();
    v.sort_unstable();
    v.dedup();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for u in v {
        for b in u.bytes().chain(std::iter::once(b'\n')) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{h:016x}")
}

/// A desk as the menu and `desk list` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskInfo {
    pub id: String,
    /// `3 monitors: A, B, C`, left to right.
    pub name: String,
    pub monitors: usize,
    pub saved_at: String,
}

impl SavedState {
    /// The desk this layout belongs to.
    pub fn desk_id(&self) -> String {
        let uuids: Vec<&str> = self.monitors.iter().map(|m| m.uuid.as_str()).collect();
        desk_id_of(&uuids)
    }

    /// `2 monitors: Built-in Retina Display, DELL U2723QE`, left to right.
    pub fn desk_name(&self) -> String {
        let mut mons: Vec<_> = self.monitors.iter().collect();
        mons.sort_by(|a, b| a.frame.x.total_cmp(&b.frame.x));
        let names: Vec<&str> = mons
            .iter()
            .map(|m| {
                if m.name.is_empty() {
                    "?"
                } else {
                    m.name.as_str()
                }
            })
            .collect();
        desk_name(&names)
    }

    pub fn desk_info(&self) -> DeskInfo {
        DeskInfo {
            id: self.desk_id(),
            name: self.desk_name(),
            monitors: self.monitors.len(),
            saved_at: self.saved_at.clone(),
        }
    }
}

pub fn desk_name(names: &[&str]) -> String {
    let n = names.len();
    format!(
        "{n} monitor{}: {}",
        if n == 1 { "" } else { "s" },
        names.join(", ")
    )
}

/// Delete the desks in `dir` whose file is older than `keep_for`, except
/// `present` (its file is rewritten with every save, but an idle machine
/// may not save for weeks). Files set aside as unreadable go by the same
/// age and are never renamed. Returns the names forgotten.
pub fn prune_desks(dir: &Path, keep_for: std::time::Duration, present: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let now = std::time::SystemTime::now();
    let mut out = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Some(id) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if p.extension().and_then(|x| x.to_str()) != Some("json") || id == present {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > keep_for);
        if old && std::fs::remove_file(&p).is_ok() {
            out.push(id.to_string());
        }
    }
    out.sort();
    out
}

/// Every saved desk in `dir`, most monitors first then by name. Only
/// reads: a file that does not parse is skipped (and set aside by the
/// daemon's load when that desk is actually used), and a file already set
/// aside is not a desk. Listing used to load, so every listing renamed a
/// bad file once more (`x.corrupt.corrupt.json`), and a set-aside file
/// that did parse was listed as a desk of its own.
pub fn list_desks(dir: &Path) -> Vec<DeskInfo> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<DeskInfo> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()?.to_str()? != "json" || store::is_set_aside(&p) {
                return None;
            }
            let s = store::read(&p).ok()??;
            let mut info = s.desk_info();
            // The file name is the id the daemon wrote it under; trust it
            // over a recomputation so a hand-copied file still lists.
            info.id = p.file_stem()?.to_str()?.to_string();
            Some(info)
        })
        .collect();
    out.sort_by(|a, b| {
        b.monitors
            .cmp(&a.monitors)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_forgets_old_desks_but_never_the_present_one() {
        let dir = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 24 * 3600);
        for (id, age) in [("aaaa", Some(old)), ("bbbb", None), ("cccc", Some(old))] {
            let p = dir.path().join(format!("{id}.json"));
            std::fs::write(&p, "{}").unwrap();
            if let Some(t) = age {
                std::fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_modified(t)
                    .unwrap();
            }
        }
        let gone = prune_desks(
            dir.path(),
            std::time::Duration::from_secs(30 * 24 * 3600),
            "cccc",
        );
        assert_eq!(gone, ["aaaa"]);
        assert!(dir.path().join("bbbb.json").exists());
        assert!(
            dir.path().join("cccc.json").exists(),
            "the present desk stays"
        );
    }
    use crate::schema::SavedMonitor;
    use tatami_protocol::Rect;

    fn mon(uuid: &str, name: &str, x: f64) -> SavedMonitor {
        SavedMonitor {
            uuid: uuid.into(),
            name: name.into(),
            frame: Rect::new(x, 0.0, 100.0, 100.0),
            active: "1".into(),
            workspaces: Vec::new(),
        }
    }

    #[test]
    fn the_id_ignores_order_and_the_name_reads_left_to_right() {
        assert_eq!(desk_id_of(&["b", "a"]), desk_id_of(&["a", "b"]));
        assert_ne!(desk_id_of(&["a"]), desk_id_of(&["a", "b"]));
        assert_eq!(desk_id_of(&["a", "b"]).len(), 16);
        let s = SavedState {
            one_window_each: false,
            version: 1,
            saved_at: String::new(),
            model: "per-monitor".into(),
            focused_monitor: None,
            monitors: vec![mon("u2", "Right", 100.0), mon("u1", "Left", 0.0)],
        };
        assert_eq!(s.desk_name(), "2 monitors: Left, Right");
        assert_eq!(s.desk_id(), desk_id_of(&["u1", "u2"]));
    }

    #[test]
    fn listing_reads_the_directory() {
        let dir = std::env::temp_dir().join(format!("tatami-desks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let one = SavedState {
            one_window_each: false,
            version: 1,
            saved_at: "t".into(),
            model: "per-monitor".into(),
            focused_monitor: None,
            monitors: vec![mon("u1", "Only", 0.0)],
        };
        let two = SavedState {
            monitors: vec![mon("u1", "Left", 0.0), mon("u2", "Right", 100.0)],
            ..one.clone()
        };
        store::save(&dir.join(format!("{}.json", one.desk_id())), &one).unwrap();
        store::save(&dir.join(format!("{}.json", two.desk_id())), &two).unwrap();
        std::fs::write(dir.join("junk.json"), "{").unwrap();
        let list = list_desks(&dir);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "2 monitors: Left, Right");
        assert_eq!(list[0].id, two.desk_id());
        assert_eq!(list[1].monitors, 1);
        assert!(dir.join("junk.json").exists(), "a listing renames nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_never_sets_aside_and_never_lists_what_was() {
        // Every listing used to load each file and rename a bad one once
        // more, so a home Mac collected `x.corrupt.corrupt.corrupt.json`,
        // and a set-aside file that parsed was listed as a desk of its
        // own.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("aaaaaaaaaaaaaaaa.json"), "{ not json").unwrap();
        let good = SavedState {
            one_window_each: false,
            version: 1,
            saved_at: "t".into(),
            model: "per-monitor".into(),
            focused_monitor: None,
            monitors: vec![mon("u1", "Only", 0.0)],
        };
        store::save(&p.join("bbbbbbbbbbbbbbbb.corrupt.json"), &good).unwrap();
        for _ in 0..3 {
            assert!(list_desks(p).is_empty());
        }
        let mut names: Vec<String> = std::fs::read_dir(p)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["aaaaaaaaaaaaaaaa.json", "bbbbbbbbbbbbbbbb.corrupt.json"]
        );
        // Old enough, a set-aside file is pruned like any other.
        let f = p.join("bbbbbbbbbbbbbbbb.corrupt.json");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 24 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let gone = prune_desks(p, std::time::Duration::from_secs(30 * 24 * 3600), "x");
        assert_eq!(gone, ["bbbbbbbbbbbbbbbb.corrupt"]);
        assert!(p.join("aaaaaaaaaaaaaaaa.json").exists());
    }
}
