//! The Chromium update alert (`chromium.update_check.enabled`): once a day, some seconds
//! after the first page has loaded, ask Google's version history API which Chrome stable
//! releases are newer than the Chromium Ermine runs on, and say so in the statusbar (once
//! a day) and on `ermine://version`. The comparison and the remembered record are
//! `ermine_core::chromium`; the request goes through `crate::fetch` (CEF's `URLRequest`).
//! Failures log one debug line and show nothing.
//!
//! Test knobs: `ERMINE_CHROMIUM_CHECK_URL` replaces the endpoint (a `file://` path or an
//! absolute path is read directly, see `fetch`), `ERMINE_CHROMIUM_CHECK_NOW=1` checks
//! one second after the first load and ignores the once-a-day memory for that check.

use super::*;
use ermine_core::chromium::{self, DAY, Record};

/// From the first page load to the check: well clear of startup.
const FIRST_DELAY: Duration = Duration::from_secs(10);
/// After a failed check (offline, a timeout).
const RETRY_DELAY: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub(super) struct ChromiumCheck {
    /// The first page has loaded: from then on a check is due at `at`.
    armed: bool,
    /// When the next check runs; None before the first load, while a check is in flight
    /// and while the setting is off.
    at: Option<Instant>,
    /// The last check's result, from `cache/chromium-check.json` once armed.
    record: Option<Record>,
}

fn record_path() -> std::path::PathBuf {
    crate::ermine_dir()
        .join("cache")
        .join("chromium-check.json")
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn forced() -> bool {
    std::env::var_os("ERMINE_CHROMIUM_CHECK_NOW").is_some_and(|v| v == "1")
}

impl Shell {
    /// A page finished loading: the first time, read the last record and schedule the
    /// check.
    pub(super) fn chromium_check_arm(&mut self) {
        if self.chromium_check.armed {
            return;
        }
        self.chromium_check.armed = true;
        self.chromium_check.record = std::fs::read_to_string(record_path())
            .ok()
            .and_then(|t| Record::from_json(&t));
        let delay = if forced() {
            Duration::from_secs(1)
        } else {
            FIRST_DELAY
        };
        self.chromium_check_schedule(delay);
    }

    fn chromium_check_schedule(&mut self, delay: Duration) {
        self.chromium_check.at = self
            .core
            .config
            .get_bool("chromium.update_check.enabled")
            .then(|| Instant::now() + delay);
    }

    /// The setting may have been turned on: schedule a check if none is.
    pub(super) fn chromium_check_config_changed(&mut self) {
        let c = &self.chromium_check;
        if c.armed && c.at.is_none() {
            self.chromium_check_schedule(FIRST_DELAY);
        }
    }

    pub(super) fn chromium_check_deadline(&self) -> Option<Instant> {
        self.chromium_check.at
    }

    pub(super) fn chromium_check_tick(&mut self, now: Instant) {
        if self.chromium_check.at.is_none_or(|t| t > now) {
            return;
        }
        self.chromium_check.at = None;
        if !self.core.config.get_bool("chromium.update_check.enabled") || self.quitting {
            return;
        }
        let running = crate::chromium_version();
        let url = match std::env::var("ERMINE_CHROMIUM_CHECK_URL") {
            Ok(u) if !u.is_empty() => u,
            _ => match chromium::history_platform(std::env::consts::OS, std::env::consts::ARCH) {
                Some(p) => chromium::history_url(p, &running),
                None => {
                    tracing::debug!("chromium update check: no Chrome builds for this platform");
                    return;
                }
            },
        };
        let now_unix = unix_now();
        if let Some(r) = &self.chromium_check.record
            && !forced()
            && !r.stale(now_unix, &running)
        {
            let left = DAY.saturating_sub(now_unix - r.checked);
            self.chromium_check_show(now_unix);
            self.chromium_check_schedule(Duration::from_secs(left.max(60)));
            return;
        }
        tracing::debug!(url, "chromium update check");
        crate::fetch::fetch(
            &url,
            Box::new(move |result| {
                shell_call(move |s| s.chromium_check_done(result, running));
            }),
        );
    }

    fn chromium_check_done(&mut self, result: Result<Vec<u8>, String>, running: String) {
        let stable = result.and_then(|body| {
            serde_json::from_slice(&body)
                .ok()
                .and_then(|v| chromium::stable_versions(&v))
                .ok_or_else(|| "not a version history answer".to_string())
        });
        let stable = match stable {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!("chromium update check failed: {e}");
                self.chromium_check_schedule(RETRY_DELAY);
                return;
            }
        };
        let now = unix_now();
        let shown = match &self.chromium_check.record {
            Some(r) if !forced() => r.shown,
            _ => 0,
        };
        let record = Record::new(now, &running, &stable, shown);
        tracing::info!(
            latest = record.latest,
            behind = record.update.is_behind(),
            "chromium update check"
        );
        self.chromium_check.record = Some(record);
        self.chromium_check_show(now);
        self.chromium_check_schedule(Duration::from_secs(DAY));
    }

    /// Show the message if one is due, remember that it was shown, write the record.
    fn chromium_check_show(&mut self, now: u64) {
        let Some(record) = self.chromium_check.record.as_mut() else {
            return;
        };
        let msg = record.due_message(now);
        if msg.is_some() {
            record.shown = now;
        }
        let text = record.to_json();
        let path = record_path();
        if let Err(e) = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, text))
        {
            tracing::debug!("chromium update check: {}: {e}", path.display());
        }
        // Ermine bundles its Chromium (CEF), so there is nothing to update by hand: say so,
        // or the alert reads as a request to the user.
        if let Some(msg) = msg {
            self.info(format!(
                "{msg}. Nothing to do: the next Ermine release brings it (ermine://version)"
            ));
        }
    }

    /// `ermine://version`'s line: the latest stable release, when it was checked, and
    /// whether Ermine is behind.
    pub(super) fn chromium_check_text(&self) -> String {
        if !self.core.config.get_bool("chromium.update_check.enabled") {
            return "not checked (chromium.update_check.enabled is off)".into();
        }
        let Some(r) = &self.chromium_check.record else {
            return "not checked yet".into();
        };
        let ago = unix_now().saturating_sub(r.checked);
        let ago = match ago {
            0..60 => "just now".to_string(),
            60..3600 => format!("{} minutes ago", ago / 60),
            3600..86400 => format!("{} hours ago", ago / 3600),
            _ => format!("{} days ago", ago / 86400),
        };
        let verdict = match r.update.message(&r.running) {
            Some(m) => format!("behind: {m}"),
            None => "Ermine is current".into(),
        };
        format!("{}, checked {ago}; {verdict}", r.latest)
    }

    /// The `version` RPC's `chromium_stable`, None before a check.
    pub(super) fn chromium_check_json(&self) -> Option<serde_json::Value> {
        let r = self.chromium_check.record.as_ref()?;
        Some(serde_json::json!({
            "latest": r.latest,
            "checked": r.checked,
            "behind": r.update.is_behind(),
            "message": r.update.message(&r.running),
        }))
    }
}
