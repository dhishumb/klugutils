//! Cross-restart session state.
//!
//! Stored as a single JSON blob at table `session/v1`, key `state` —
//! one round-trip per launch / quit instead of N keyed reads. The
//! schema is versioned via the table name; bumping to `session/v2`
//! lets the old state stay readable as a fallback while the new
//! shape ships.
//!
//! What's persisted:
//!
//! * **Active tab** — index into `App.tabs` at quit time. Clamped on
//!   restore so dropping an addon tab via cargo features doesn't
//!   leave the index pointing past the end.
//! * **Editor project root** — the last `current_project_root`. The
//!   editor's existing auto-workspace machinery
//!   (`.proj<absolute-path>`) holds the actual buffer set + layout
//!   + cursors, so the session blob only needs the root key.
//! * **Chat viewport** — `viewport_top` + `auto_follow`. Lets the
//!   user come back to wherever they were in the transcript instead
//!   of always jumping to the bottom.
//!
//! What's intentionally NOT persisted in v2.0:
//!
//! * HTTP active slot — slots are in-memory and don't have stable
//!   ids; restoring an index would land on whatever slot rebuilt
//!   from `new()` filled that position. The HTTP collections / envs
//!   already persist via their own KV namespaces.
//! * Editor cursor / scroll inside the auto-workspace — that lives
//!   in the workspace blob the editor already manages.

use kludge_storage::KvStore;
use serde::{Deserialize, Serialize};

const TREE: &str = "session/v1";
const KEY: &[u8] = b"state";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub active_tab: u8,
    #[serde(default)]
    pub chat_viewport_top: usize,
    /// Defaults to true so a corrupt / first-run state still feels
    /// natural (chat tracks the latest message).
    #[serde(default = "default_true")]
    pub chat_auto_follow: bool,
    #[serde(default)]
    pub editor_last_project_root: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Read the persisted session, or `Session::default()` if nothing is
/// there yet (or the row failed to decode). Decoding errors are
/// swallowed because a fresh-default startup is always preferable to
/// crashing the binary on a stale row.
pub fn load(kv: &dyn KvStore) -> Session {
    let bytes = match kv.get(TREE, KEY) {
        Ok(Some(b)) => b,
        _ => return Session::default(),
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Persist the session blob. Errors are dropped — a failed
/// checkpoint on quit shouldn't block the process from exiting.
pub fn save(kv: &dyn KvStore, s: &Session) {
    let Ok(bytes) = serde_json::to_vec(s) else { return };
    let _ = kv.put(TREE, KEY, &bytes);
    let _ = kv.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let s = Session::default();
        assert_eq!(s.active_tab, 0);
        assert_eq!(s.chat_viewport_top, 0);
        // chat_auto_follow defaults to false via #[derive(Default)] —
        // the serde default only fires on deserialize.
        assert!(!s.chat_auto_follow);
        assert!(s.editor_last_project_root.is_none());
    }

    #[test]
    fn missing_auto_follow_decodes_to_true() {
        // Simulate a v2.0 record written before `chat_auto_follow`
        // existed: serde's `default = "default_true"` should fill it
        // in instead of leaving it `false`.
        let json = r#"{"active_tab":2,"chat_viewport_top":0}"#;
        let s: Session = serde_json::from_str(json).unwrap();
        assert_eq!(s.active_tab, 2);
        assert!(s.chat_auto_follow);
    }

    #[test]
    fn round_trip() {
        let s = Session {
            active_tab: 3,
            chat_viewport_top: 42,
            chat_auto_follow: false,
            editor_last_project_root: Some("/Users/x/proj".into()),
        };
        let bytes = serde_json::to_vec(&s).unwrap();
        let back: Session = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.active_tab, 3);
        assert_eq!(back.chat_viewport_top, 42);
        assert!(!back.chat_auto_follow);
        assert_eq!(back.editor_last_project_root.as_deref(), Some("/Users/x/proj"));
    }
}
