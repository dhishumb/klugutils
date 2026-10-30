//! Is the Chromium Ermine runs on behind Chrome stable? The pure half of the update alert
//! (`shell/chromium_check.rs` fetches and shows it) and of `cargo xtask cef-check`.
//!
//! Chrome's releases come from Google's version history API
//! (`versionhistory.googleapis.com`): for one platform's stable channel it lists versions,
//! newest first. [`history_url`] asks only for those newer than the running one, so an
//! up-to-date Ermine gets an empty list (about 50 bytes; a few hundred while behind).
//! [`compare`] reads two things from the list: a newer release of the running major (the
//! branch CEF builds from, so security fixes Ermine lacks) and a newer major.
//!
//! [`Record`] is what the browser remembers between runs (`cache/chromium-check.json`):
//! when it last checked, what it found, and when it last said so, so that neither the
//! request nor the statusbar message comes more than once a day.

use serde_json::{Value, json};

/// Seconds in the "once a day" of the check and of its message.
pub const DAY: u64 = 86_400;

/// Numeric parts of a dotted version (`156.0.8078.48` -> [156, 0, 8078, 48]); parsing
/// stops at the first part that is not a number (`156.2.0+156.0.14` -> [156, 2, 0, 156,
/// 0, 14] since `+` separates too).
pub fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', '+']).map_while(|p| p.parse().ok()).collect()
}

/// `a` is a newer version than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    version_key(a) > version_key(b)
}

fn major(v: &str) -> Option<u64> {
    v.split('.').next()?.parse().ok()
}

/// The version history API's platform name for an OS and CPU (`std::env::consts`), None
/// where Chrome has no build to compare with.
pub fn history_platform(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("mac_arm64"),
        ("macos", "x86_64") => Some("mac"),
        ("linux", "x86_64") => Some("linux"),
        _ => None,
    }
}

/// Chrome stable releases for `platform` newer than `running`, at most 20.
pub fn history_url(platform: &str, running: &str) -> String {
    format!(
        "https://versionhistory.googleapis.com/v1/chrome/platforms/{platform}/channels/stable/versions?filter=version%3E{running}&pageSize=20"
    )
}

/// The `version` of each entry of a version history answer, newest first; None when the
/// answer is not one (no `versions` array).
pub fn stable_versions(answer: &Value) -> Option<Vec<String>> {
    let mut out: Vec<String> = answer
        .get("versions")?
        .as_array()?
        .iter()
        .filter_map(|e| e.get("version")?.as_str().map(str::to_string))
        .filter(|v| !version_key(v).is_empty())
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
    Some(out)
}

/// What Chrome stable has that `running` lacks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Update {
    /// The newest release of the running major, when newer than `running`.
    pub branch: Option<String>,
    /// The newest release overall, when its major is newer.
    pub major: Option<String>,
}

impl Update {
    pub fn is_behind(&self) -> bool {
        self.branch.is_some() || self.major.is_some()
    }

    /// The statusbar message, None when Ermine is current.
    pub fn message(&self, running: &str) -> Option<String> {
        let major_text = |m: &str| format!("Chromium {} is out", major(m).unwrap_or_default());
        match (&self.branch, &self.major) {
            (Some(b), None) => Some(format!(
                "Chromium security update: {b} is out, Ermine runs {running}"
            )),
            (Some(b), Some(m)) => Some(format!(
                "Chromium security update: {b} is out, Ermine runs {running} ({} too)",
                major_text(m)
            )),
            (None, Some(m)) => Some(format!("{} ({m}), Ermine runs {running}", major_text(m))),
            (None, None) => None,
        }
    }
}

/// Compare `running` with Chrome's stable releases (any order).
pub fn compare(running: &str, stable: &[String]) -> Update {
    let mine = major(running);
    let newest = |same_major: bool| {
        stable
            .iter()
            .filter(|v| (major(v) == mine) == same_major)
            .filter(|v| newer(v, running))
            .max_by_key(|v| version_key(v))
            .cloned()
    };
    Update {
        branch: newest(true),
        major: newest(false).filter(|v| major(v) > mine),
    }
}

/// The last check, as kept in `cache/chromium-check.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// Unix time of the last successful check.
    pub checked: u64,
    /// The Chromium version that check compared (an upgraded Ermine checks again).
    pub running: String,
    /// The newest Chrome stable release it saw, `running` when none was newer.
    pub latest: String,
    pub update: Update,
    /// Unix time the statusbar message was last shown, 0 for never.
    pub shown: u64,
}

impl Record {
    /// The record of a check at `now` that got `stable` (the releases newer than
    /// `running`, or any list), keeping when the message was last shown.
    pub fn new(now: u64, running: &str, stable: &[String], shown: u64) -> Self {
        let latest = stable
            .iter()
            .filter(|v| newer(v, running))
            .max_by_key(|v| version_key(v))
            .cloned()
            .unwrap_or_else(|| running.to_string());
        Record {
            checked: now,
            running: running.to_string(),
            latest,
            update: compare(running, stable),
            shown,
        }
    }

    /// Whether a check at `now` would fetch again: a day after the last one, or for a
    /// different Chromium.
    pub fn stale(&self, now: u64, running: &str) -> bool {
        self.running != running || now.saturating_sub(self.checked) >= DAY || now < self.checked
    }

    /// The message to show at `now`, if one is due: Ermine is behind and the message was
    /// not shown in the last day.
    pub fn due_message(&self, now: u64) -> Option<String> {
        if self.shown != 0 && now >= self.shown && now - self.shown < DAY {
            return None;
        }
        self.update.message(&self.running)
    }

    pub fn to_json(&self) -> String {
        let v = json!({
            "checked": self.checked,
            "running": self.running,
            "latest": self.latest,
            "branch": self.update.branch,
            "major": self.update.major,
            "shown": self.shown,
        });
        format!("{v:#}\n")
    }

    /// None for a file that is not a record (a fresh check replaces it).
    pub fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Record {
            checked: v.get("checked")?.as_u64()?,
            running: s("running")?,
            latest: s("latest")?,
            update: Update {
                branch: s("branch"),
                major: s("major"),
            },
            shown: v.get("shown").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(newer("156.0.8078.80", "156.0.8078.48"));
        assert!(newer("156.0.8078.100", "156.0.8078.99"));
        assert!(newer("157.0.8103.5", "156.0.8078.80"));
        assert!(!newer("156.0.8078.48", "156.0.8078.48"));
        assert!(newer("156.10.0", "156.9.0"));
        assert_eq!(version_key("156.2.0+156.0.14"), [156, 2, 0, 156, 0, 14]);
        assert_eq!(version_key("x.1"), Vec::<u64>::new());
    }

    #[test]
    fn platforms() {
        assert_eq!(history_platform("macos", "aarch64"), Some("mac_arm64"));
        assert_eq!(history_platform("linux", "x86_64"), Some("linux"));
        assert_eq!(history_platform("linux", "aarch64"), None);
        assert_eq!(
            history_url("linux", "156.0.8078.48"),
            "https://versionhistory.googleapis.com/v1/chrome/platforms/linux/channels/stable/versions?filter=version%3E156.0.8078.48&pageSize=20"
        );
    }

    #[test]
    fn parses_the_api_answer() {
        let v: Value = serde_json::from_str(
            r#"{"versions": [
                {"name": "chrome/platforms/mac_arm64/channels/stable/versions/156.0.8078.74",
                 "version": "156.0.8078.74"},
                {"version": "157.0.8103.26"}, {"version": "156.0.8078.75"}, {"version": "junk"},
                {"name": "no version"}],
              "nextPageToken": ""}"#,
        )
        .unwrap();
        assert_eq!(
            stable_versions(&v).unwrap(),
            ["157.0.8103.26", "156.0.8078.75", "156.0.8078.74"]
        );
        let empty: Value =
            serde_json::from_str(r#"{"versions": [], "nextPageToken": ""}"#).unwrap();
        assert_eq!(stable_versions(&empty), Some(vec![]));
        let error: Value = serde_json::from_str(r#"{"error": {"code": 400}}"#).unwrap();
        assert_eq!(stable_versions(&error), None);
    }

    #[test]
    fn compare_and_message() {
        let running = "156.0.8078.48";
        let both = compare(
            running,
            &list(&["157.0.8103.26", "156.0.8078.80", "156.0.8078.49"]),
        );
        assert_eq!(both.branch.as_deref(), Some("156.0.8078.80"));
        assert_eq!(both.major.as_deref(), Some("157.0.8103.26"));
        assert_eq!(
            both.message(running).unwrap(),
            "Chromium security update: 156.0.8078.80 is out, Ermine runs 156.0.8078.48 \
             (Chromium 157 is out too)"
        );
        let branch = compare(running, &list(&["156.0.8078.80", "155.0.1.1"]));
        assert_eq!(
            branch.message(running).unwrap(),
            "Chromium security update: 156.0.8078.80 is out, Ermine runs 156.0.8078.48"
        );
        let major = compare(running, &list(&["157.0.8103.26", "156.0.8078.48"]));
        assert_eq!(
            major.message(running).unwrap(),
            "Chromium 157 is out (157.0.8103.26), Ermine runs 156.0.8078.48"
        );
        let current = compare(running, &list(&["156.0.8078.48", "155.0.1.1"]));
        assert!(!current.is_behind());
        assert_eq!(current.message(running), None);
        assert_eq!(compare(running, &[]), Update::default());
    }

    #[test]
    fn record_round_trip_and_timing() {
        let r = Record::new(1000, "156.0.8078.48", &list(&["156.0.8078.80"]), 0);
        assert_eq!(r.latest, "156.0.8078.80");
        assert_eq!(Record::from_json(&r.to_json()), Some(r.clone()));
        assert!(!r.stale(1000 + DAY - 1, "156.0.8078.48"));
        assert!(r.stale(1000 + DAY, "156.0.8078.48"));
        assert!(
            r.stale(1001, "156.0.8078.80"),
            "an upgraded Ermine checks again"
        );
        assert!(
            r.stale(999, "156.0.8078.48"),
            "a clock set back checks again"
        );
        // Never shown: due at once; then not again within a day.
        assert!(r.due_message(1000).is_some());
        let shown = Record { shown: 5000, ..r };
        assert_eq!(shown.due_message(5000 + DAY - 1), None);
        assert!(shown.due_message(5000 + DAY).is_some());
        // Up to date: the latest is the running version and there is nothing to say.
        let current = Record::new(1000, "156.0.8078.80", &[], 0);
        assert_eq!(current.latest, "156.0.8078.80");
        assert_eq!(current.due_message(1000), None);
        assert_eq!(Record::from_json("{}"), None);
        assert_eq!(Record::from_json("not json"), None);
    }
}
