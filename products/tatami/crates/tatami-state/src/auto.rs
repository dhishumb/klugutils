//! Automatic profiles: the layout the daemon saves on its own every so
//! often (`[profiles] auto_every_min`), so a mess (a monitor unplugged, a
//! restore gone wrong) can be undone from the menu. They live in
//! `profiles/auto/`, one file per snapshot named by its time in UTC, and
//! are restored like any profile as `auto/<time>`. A name the user gives
//! can never contain a `/` (`paths::profile_path`), so the two can never
//! collide, and pruning reads only this folder: a profile the user named
//! is never deleted to make room.

use std::path::Path;

use crate::schema::SavedState;
use crate::store::{self, StoreError};

/// The folder under `profiles/`, and the prefix of an automatic profile's
/// name.
pub const AUTO_DIR: &str = "auto";

/// `auto/2026-12-04-2015` for `secs` since the epoch: sorts by time.
pub fn auto_name(secs: u64) -> String {
    let [y, mo, d, h, m, _] = utc_fields(secs);
    format!("{AUTO_DIR}/{y:04}-{mo:02}-{d:02}-{h:02}{m:02}")
}

/// An automatic profile's name, as opposed to one the user gave.
pub fn is_auto(name: &str) -> bool {
    name.strip_prefix(AUTO_DIR)
        .is_some_and(|r| r.starts_with('/'))
}

/// How the menu and `profile list` show an automatic profile:
/// `automatic, 2026-12-04 20:15 UTC`. `None` for any other name.
pub fn auto_label(name: &str) -> Option<String> {
    let stem = name.strip_prefix(AUTO_DIR)?.strip_prefix('/')?;
    let b = stem.as_bytes();
    let well_formed = b.len() == 15
        && [4, 7, 10].iter().all(|&i| b[i] == b'-')
        && b.iter()
            .enumerate()
            .all(|(i, c)| [4, 7, 10].contains(&i) || c.is_ascii_digit());
    if !well_formed {
        return Some(format!("automatic, {stem}"));
    }
    Some(format!(
        "automatic, {} {}:{} UTC",
        &stem[..10],
        &stem[11..13],
        &stem[13..15]
    ))
}

/// The automatic profiles in `profiles_dir`, newest first, by name.
pub fn list_auto(profiles_dir: &Path) -> Vec<String> {
    let mut v = stems(profiles_dir);
    v.reverse();
    v.into_iter().map(|s| format!("{AUTO_DIR}/{s}")).collect()
}

/// Write `state` as the automatic profile for `secs` and return its name.
pub fn save_auto(profiles_dir: &Path, state: &SavedState, secs: u64) -> Result<String, StoreError> {
    let name = auto_name(secs);
    store::save(&profiles_dir.join(format!("{name}.json")), state)?;
    Ok(name)
}

/// Delete all but the newest `keep` automatic profiles; returns the names
/// deleted. Only `profiles/auto/` is read, and only its `*.json`.
pub fn prune_auto(profiles_dir: &Path, keep: usize) -> Vec<String> {
    let all = stems(profiles_dir);
    let excess = all.len().saturating_sub(keep);
    let dir = profiles_dir.join(AUTO_DIR);
    all.into_iter()
        .take(excess)
        .filter(|s| std::fs::remove_file(dir.join(format!("{s}.json"))).is_ok())
        .map(|s| format!("{AUTO_DIR}/{s}"))
        .collect()
}

/// The file stems in `profiles/auto/`, oldest first. A file set aside as
/// unreadable is not one of them.
fn stems(profiles_dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(profiles_dir.join(AUTO_DIR)) else {
        return Vec::new();
    };
    let mut v: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension()?.to_str()? == "json"
                && !stem.starts_with('.')
                && !store::is_set_aside(&p))
            .then_some(stem)
        })
        .collect();
    v.sort();
    v
}

/// `[year, month, day, hour, minute, second]` in UTC for `secs` since the
/// epoch, without a time crate (Howard Hinnant's civil-from-days).
pub fn utc_fields(secs: u64) -> [i64; 6] {
    let secs = secs as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    [y, mo, d, h, m, s]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> SavedState {
        SavedState {
            one_window_each: false,
            version: 1,
            saved_at: String::new(),
            model: "per-monitor".into(),
            focused_monitor: None,
            monitors: Vec::new(),
        }
    }

    #[test]
    fn names_sort_by_time_and_read_as_automatic() {
        // 2026-12-04 20:15:30 UTC.
        let t = 1_796_415_330;
        assert_eq!(utc_fields(t), [2026, 12, 4, 20, 15, 30]);
        assert_eq!(auto_name(t), "auto/2026-12-04-2015");
        assert!(auto_name(t) < auto_name(t + 3600));
        assert!(is_auto("auto/2026-12-04-2015"));
        assert!(!is_auto("auto-1796415330"), "an unnamed `profile save`");
        assert!(!is_auto("automatic"));
        assert_eq!(
            auto_label("auto/2026-12-04-2015").as_deref(),
            Some("automatic, 2026-12-04 20:15 UTC")
        );
        assert_eq!(auto_label("work"), None);
    }

    #[test]
    fn pruning_keeps_the_newest_and_never_touches_a_named_profile() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        store::save(&p.join("work.json"), &state()).unwrap();
        store::save(&p.join("auto-1796415330.json"), &state()).unwrap();
        for i in 0..5 {
            save_auto(p, &state(), 1_796_415_330 + i * 900).unwrap();
        }
        assert_eq!(list_auto(p).len(), 5);
        let gone = prune_auto(p, 3);
        assert_eq!(gone, ["auto/2026-12-04-2015", "auto/2026-12-04-2030"]);
        assert_eq!(
            list_auto(p),
            [
                "auto/2026-12-04-2115",
                "auto/2026-12-04-2100",
                "auto/2026-12-04-2045"
            ],
            "newest first"
        );
        assert!(p.join("work.json").exists());
        assert!(p.join("auto-1796415330.json").exists());
        let named: Vec<String> = store::list_profiles(p).into_iter().map(|e| e.0).collect();
        assert_eq!(named.len(), 2, "the folder is not a profile: {named:?}");
    }
}
