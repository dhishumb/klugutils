//! DAP wire types — the slice of the spec kludge actually drives.
//!
//! DAP messages are JSON objects with a `type` discriminator
//! (`request` | `response` | `event`). Each carries a `seq` (sequence
//! number assigned by the sender). Requests have `command` +
//! `arguments`; responses echo `request_seq` and have `success` + an
//! optional `body`; events have an `event` name + `body`. The body
//! payloads vary per command/event and are mostly free-form JSON —
//! we keep them as `serde_json::Value` here and the consumer-side
//! actor extracts only the fields it cares about.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One DAP message in either direction. `type` discriminates the
/// variant. We round-trip `seq` because adapters that emit
/// per-message-ordered telemetry need it stable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Message {
    Request {
        seq: u64,
        command: String,
        #[serde(default)]
        arguments: Value,
    },
    Response {
        seq: u64,
        request_seq: u64,
        success: bool,
        command: String,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        body: Value,
    },
    Event {
        seq: u64,
        event: String,
        #[serde(default)]
        body: Value,
    },
}

/// Reason an adapter stopped the program. Mirrors the strings in the
/// DAP `stopped` event's `reason` field; unknown values fall through
/// to `Other` so we don't lose them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoppedReason {
    Breakpoint,
    Step,
    Exception,
    Pause,
    Entry,
    Other(String),
}

impl StoppedReason {
    pub fn from_str(s: &str) -> Self {
        match s {
            "breakpoint" => Self::Breakpoint,
            "step" => Self::Step,
            "exception" => Self::Exception,
            "pause" => Self::Pause,
            "entry" => Self::Entry,
            other => Self::Other(other.to_string()),
        }
    }
}

// ----- helpers used by both the server actor and the manager ----

/// Build the JSON body for an `initialize` request — the only
/// non-trivial argument set we have to hand-code. Other request
/// arguments are passed in as `Value` literals at the call site.
pub fn initialize_args(client_id: &str) -> Value {
    serde_json::json!({
        "clientID": client_id,
        "clientName": "kludge",
        "adapterID": "kludge",
        "pathFormat": "path",
        "linesStartAt1": true,
        "columnsStartAt1": true,
        "supportsRunInTerminalRequest": false,
        "supportsVariableType": true,
        "supportsVariablePaging": false,
        "supportsMemoryReferences": false,
        "supportsProgressReporting": false,
        "supportsInvalidatedEvent": false,
        "supportsMemoryEvent": false,
        "supportsArgsCanBeInterpretedByShell": false,
        "supportsStartDebuggingRequest": false,
        "locale": "en-us",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_round_trips_request() {
        let m = Message::Request {
            seq: 1,
            command: "initialize".into(),
            arguments: serde_json::json!({"adapterID": "kludge"}),
        };
        let s = serde_json::to_string(&m).unwrap();
        let back: Message = serde_json::from_str(&s).unwrap();
        assert!(matches!(back, Message::Request { seq: 1, .. }));
    }

    #[test]
    fn message_round_trips_event() {
        let raw = r#"{"type":"event","seq":7,"event":"stopped","body":{"reason":"breakpoint","threadId":1}}"#;
        let m: Message = serde_json::from_str(raw).unwrap();
        match m {
            Message::Event { event, body, .. } => {
                assert_eq!(event, "stopped");
                assert_eq!(body["reason"], "breakpoint");
            }
            _ => panic!("expected event"),
        }
    }

    #[test]
    fn stopped_reason_known_and_fallback() {
        assert_eq!(StoppedReason::from_str("breakpoint"), StoppedReason::Breakpoint);
        assert_eq!(
            StoppedReason::from_str("data breakpoint"),
            StoppedReason::Other("data breakpoint".into())
        );
    }
}
