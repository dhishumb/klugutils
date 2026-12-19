//! A whole session in one JSON file: connections, traffic, logs,
//! notices, profiles, heap snapshots, the last leak check and allocation
//! sites. Written by [`crate::Session::export`] / `earwig export`, read
//! back by [`SessionExport::load`] and reopened with
//! [`crate::Session::open_export`] (the window's "Open" does this).
//!
//! ```json
//! {"format":"earwig-session","schema":1,"exported_ms":1734567890123,
//!  "info":{...SessionInfo...},"connections":[...],"flows":[...],"logs":[...],
//!  "notices":[...],"profiles":[...],"heap":[...],"leaks":null,"alloc_sites":null,
//!  "exit":{"code":0,"signal":null},"proxy":null}
//! ```
//!
//! Every part uses the same types as the event stream ([`crate::event`]),
//! under the same [`SCHEMA_VERSION`] rules: fields are only added within a
//! version, so older files keep loading.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::event::{
    Event, ExitInfo, InProcessStatus, Notice, ProxyStatus, SCHEMA_VERSION, SessionInfo, TapStatus,
};
use crate::model::{
    AllocSites, Connection, Flow, HeapSnapshot, LeakReport, LogRecord, Millis, ProfileSample,
};
use crate::overview::ProcessOverview;

/// The `format` tag of an export file.
pub const EXPORT_FORMAT: &str = "earwig-session";

/// One session, everything earwig stored about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionExport {
    /// Always [`EXPORT_FORMAT`].
    pub format: String,
    /// [`SCHEMA_VERSION`] of the writer.
    pub schema: u32,
    pub exported_ms: Millis,
    pub info: SessionInfo,
    #[serde(default)]
    pub connections: Vec<Connection>,
    #[serde(default)]
    pub flows: Vec<Flow>,
    #[serde(default)]
    pub logs: Vec<LogRecord>,
    #[serde(default)]
    pub notices: Vec<Notice>,
    /// Oldest first.
    #[serde(default)]
    pub profiles: Vec<ProfileSample>,
    /// Oldest first.
    #[serde(default)]
    pub heap: Vec<HeapSnapshot>,
    #[serde(default)]
    pub leaks: Option<LeakReport>,
    #[serde(default)]
    pub alloc_sites: Option<AllocSites>,
    /// How the process ended, if it had when exported.
    #[serde(default)]
    pub exit: Option<ExitInfo>,
    /// The HTTPS proxy's last status, for sessions started with one
    /// (added within schema 1: older files have none).
    #[serde(default)]
    pub proxy: Option<ProxyStatus>,
    /// The process overview at export time (added within schema 1).
    /// Environment values are never part of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<ProcessOverview>,
    /// The inbound tap's last status, when one ran (added within
    /// schema 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tap: Option<TapStatus>,
    /// Resource samples for the Overview's charts (about one a second,
    /// the last two minutes before export).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<crate::overview::ResourceSample>,
    /// What earwig saw from inside the program (launched sessions;
    /// added within schema 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_process: Option<InProcessStatus>,
}

impl SessionExport {
    /// Compact JSON.
    pub fn to_json(&self) -> String {
        // Plain data: serialising cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Parse an export, checking its format tag and schema version.
    pub fn from_json(text: &str) -> Result<SessionExport> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| Error::Format(format!("not JSON: {e}")))?;
        if v.get("format").and_then(serde_json::Value::as_str) != Some(EXPORT_FORMAT) {
            return Err(Error::Format(format!(
                "not an earwig session export (no \"format\": \"{EXPORT_FORMAT}\")"
            )));
        }
        let schema = v
            .get("schema")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if schema > u64::from(SCHEMA_VERSION) {
            return Err(Error::Format(format!(
                "export uses schema {schema}; this earwig reads up to {SCHEMA_VERSION}"
            )));
        }
        serde_json::from_value(v).map_err(|e| Error::Format(format!("bad export: {e}")))
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        std::fs::write(path, self.to_json())?;
        Ok(())
    }

    pub fn load(path: impl AsRef<Path>) -> Result<SessionExport> {
        SessionExport::from_json(&std::fs::read_to_string(path)?)
    }

    /// The session as events, in the order a subscriber would get them
    /// (without `started`).
    pub fn events(&self) -> Vec<Event> {
        let mut out: Vec<Event> = Vec::new();
        out.extend(self.notices.iter().cloned().map(Event::Notice));
        out.extend(self.connections.iter().cloned().map(Event::Connection));
        out.extend(self.flows.iter().cloned().map(|f| Event::Flow(Box::new(f))));
        out.extend(self.logs.iter().cloned().map(Event::Log));
        out.extend(
            self.profiles
                .iter()
                .cloned()
                .map(|p| Event::ProfileSample(Box::new(p))),
        );
        out.extend(
            self.heap
                .iter()
                .cloned()
                .map(|h| Event::HeapSnapshot(Box::new(h))),
        );
        if let Some(l) = &self.leaks {
            out.push(Event::Leaks(Box::new(l.clone())));
        }
        if let Some(a) = &self.alloc_sites {
            out.push(Event::AllocSites(Box::new(a.clone())));
        }
        if let Some(p) = &self.proxy {
            out.push(Event::Proxy(p.clone()));
        }
        if let Some(o) = &self.overview {
            out.push(Event::Overview(Box::new(o.clone())));
        }
        if let Some(t) = &self.tap {
            out.push(Event::Tap(t.clone()));
        }
        if let Some(t) = &self.in_process {
            out.push(Event::InProcess(t.clone()));
        }
        if let Some(x) = &self.exit {
            out.push(Event::Exited(x.clone()));
        }
        out
    }

    /// A suggested file name: `earwig-<name>-<pid>-<time>.json`.
    pub fn file_name(&self) -> String {
        let name: String = self
            .info
            .process
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!(
            "earwig-{name}-{}-{}.json",
            self.info.process.pid, self.exported_ms
        )
    }
}
