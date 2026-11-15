//! Page scripts in cross-site frames. Under site isolation a cross-site iframe runs in a
//! renderer of its own (an out-of-process iframe), and the DevTools session of the tab's
//! main frame does not reach it: `Page.addScriptToEvaluateOnNewDocument` there covers the
//! main frame and the frames in its process only. So the tab's session auto-attaches to
//! its iframe targets (`Target.setAutoAttach`, flattened sessions, paused before their
//! first document) and each frame's session gets the same scripts, the same auto-attach
//! (frames nested in it) and then `Runtime.runIfWaitingForDebugger`.
//!
//! A frame is attached before its first document commits, when its target has no URL
//! yet, so every cross-site frame gets the scripts (Chromium's PDF viewer, an extension
//! frame, too; `greasemonkey.js` skips Chromium's own pages). The attach and resume add
//! one DevTools round trip per frame as it starts (1 to 10 ms measured, 60 ms for the PDF
//! viewer), which the frame waits for.
//!
//! Flattened sessions share the tab's DevTools connection: a message to a frame carries
//! its `sessionId`, and the frame's answers and events come back with `sessionId` as their
//! last key. CEF's parser for `on_dev_tools_method_result` expects nothing after
//! `"result"`, so `ErmineDevToolsObserver::on_dev_tools_message` takes those answers
//! (`route`), the two target events and the two frame events Ermine's world keeps its
//! contexts by (`Page.frameNavigated`, `Page.frameDetached`, `world.rs`; the Page domain
//! the scripts need sends them anyway) itself and passes everything else on.

use super::*;

/// What `ErmineDevToolsObserver::on_dev_tools_message` does with a message.
#[derive(Debug, PartialEq)]
pub(super) enum Route {
    /// Not ours: CEF parses it (`on_dev_tools_method_result`, `on_dev_tools_event`).
    Pass,
    /// `Target.attachedToTarget`.
    Attached(Attached),
    /// `Target.detachedFromTarget`: the frame's session is gone.
    Detached { session: String },
    /// The answer to a call sent to a frame's session: `result` is the JSON of its
    /// `result` (or `error`) object, as `on_dev_tools_method_result` would hand it over.
    Answer {
        id: i32,
        success: bool,
        result: String,
    },
    /// `Page.frameNavigated`: a frame of a session's renderer has a new document.
    Navigated(Navigated),
    /// `Page.frameDetached` (`removed`: the frame is gone, else it moved to another
    /// renderer).
    FrameGone {
        session: Option<String>,
        frame: String,
        removed: bool,
    },
}

/// A `Page.frameNavigated` (`world.rs` keeps the frames and their contexts by it).
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Navigated {
    /// The session it came on (None: the tab's own).
    pub session: Option<String>,
    pub frame: String,
    pub parent: Option<String>,
    pub origin: String,
}

/// A target the auto-attach attached to.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Attached {
    /// The new session.
    pub session: String,
    /// The session whose auto-attach found it (None: the tab's own).
    pub parent: Option<String>,
    /// `targetInfo.targetId`: for a frame, its frame id (`Page.getFrameTree`).
    pub target: String,
    /// `targetInfo.type`: `iframe` for a frame (anything else is let go).
    pub kind: String,
    pub url: String,
    pub waiting: bool,
}

/// A frame session of a pane and the page scripts installed in it.
pub(super) struct FrameSession {
    pub session: String,
    /// The frame's id (its target id).
    pub frame: String,
    /// The session of the document holding its `<iframe>` (None: the tab's own).
    pub parent: Option<String>,
    pub scripts: Vec<String>,
}

const ATTACHED: &[u8] = b"{\"method\":\"Target.attachedToTarget\"";
const DETACHED: &[u8] = b"{\"method\":\"Target.detachedFromTarget\"";
const NAVIGATED: &[u8] = b"{\"method\":\"Page.frameNavigated\"";
const FRAME_DETACHED: &[u8] = b"{\"method\":\"Page.frameDetached\"";
const RESULT: &[u8] = b"{\"id\":";
const SESSION_KEY: &[u8] = b"\"sessionId\":\"";

/// Whether `sessionId` is among the first or the last bytes of `msg` (Chromium appends it;
/// looking at the ends only keeps a 20 MB screenshot answer cheap).
fn has_session(msg: &[u8]) -> bool {
    const SPAN: usize = 96;
    let tail = &msg[msg.len().saturating_sub(SPAN)..];
    let head = &msg[..msg.len().min(SPAN)];
    let has = |h: &[u8]| h.windows(SESSION_KEY.len()).any(|w| w == SESSION_KEY);
    has(tail) || has(head)
}

/// Sort a DevTools message: cheap prefix checks, a parse only for the messages taken.
pub(super) fn route(msg: &[u8]) -> Route {
    if msg.starts_with(ATTACHED) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(msg) else {
            return Route::Pass;
        };
        let p = &v["params"];
        let Some(session) = p["sessionId"].as_str() else {
            return Route::Pass;
        };
        let info = &p["targetInfo"];
        return Route::Attached(Attached {
            session: session.to_string(),
            parent: v["sessionId"].as_str().map(str::to_string),
            target: info["targetId"].as_str().unwrap_or_default().to_string(),
            kind: info["type"].as_str().unwrap_or_default().to_string(),
            url: info["url"].as_str().unwrap_or_default().to_string(),
            waiting: p["waitingForDebugger"].as_bool().unwrap_or(false),
        });
    }
    if msg.starts_with(DETACHED) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(msg) else {
            return Route::Pass;
        };
        return match v["params"]["sessionId"].as_str() {
            Some(s) => Route::Detached {
                session: s.to_string(),
            },
            None => Route::Pass,
        };
    }
    if msg.starts_with(NAVIGATED) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(msg) else {
            return Route::Pass;
        };
        let f = &v["params"]["frame"];
        let Some(frame) = f["id"].as_str() else {
            return Route::Pass;
        };
        return Route::Navigated(Navigated {
            session: v["sessionId"].as_str().map(str::to_string),
            frame: frame.to_string(),
            parent: f["parentId"].as_str().map(str::to_string),
            origin: f["securityOrigin"].as_str().unwrap_or_default().to_string(),
        });
    }
    if msg.starts_with(FRAME_DETACHED) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(msg) else {
            return Route::Pass;
        };
        let p = &v["params"];
        let Some(frame) = p["frameId"].as_str() else {
            return Route::Pass;
        };
        return Route::FrameGone {
            session: v["sessionId"].as_str().map(str::to_string),
            frame: frame.to_string(),
            removed: p["reason"].as_str() != Some("swap"),
        };
    }
    if msg.starts_with(RESULT) && has_session(msg) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(msg) else {
            return Route::Pass;
        };
        let (Some(id), true) = (v["id"].as_i64(), v.get("sessionId").is_some()) else {
            return Route::Pass;
        };
        let (success, body) = match (v.get("result"), v.get("error")) {
            (_, Some(e)) => (false, e),
            (Some(r), None) => (true, r),
            (None, None) => (true, &serde_json::Value::Null),
        };
        return Route::Answer {
            id: id as i32,
            success,
            result: body.to_string(),
        };
    }
    Route::Pass
}

/// A DevTools call, to the tab's session or to the flattened session `session`.
pub(super) fn message(
    id: i32,
    session: Option<&str>,
    method: &str,
    params: serde_json::Value,
) -> Vec<u8> {
    let mut m = serde_json::json!({"id": id, "method": method, "params": params});
    if let Some(s) = session {
        m["sessionId"] = s.into();
    }
    serde_json::to_vec(&m).expect("json")
}

/// `Target.setAutoAttach` for iframe targets only, each paused until it is resumed.
pub(super) fn auto_attach_params() -> serde_json::Value {
    serde_json::json!({
        "autoAttach": true,
        "waitForDebuggerOnStart": true,
        "flatten": true,
        "filter": [{"type": "iframe", "exclude": false}, {"exclude": true}],
    })
}

impl Shell {
    /// Auto-attach to the iframe targets of `tab_id`'s session `session` (None: the tab's).
    pub(super) fn auto_attach_frames(&mut self, tab_id: i32, session: Option<&str>) {
        self.devtools_call(
            tab_id,
            session,
            "Target.setAutoAttach",
            auto_attach_params(),
            move |_s, r| {
                if let Err(e) = r {
                    tracing::warn!("Target.setAutoAttach in pane {tab_id}: {e}");
                }
            },
        );
    }

    /// `Target.attachedToTarget` in browser `id` (from the observer, `at` when CEF handed
    /// it over): install the page scripts in a frame and resume it. A frame paused on start
    /// that is never resumed stays blank, so the resume goes out whatever came before.
    pub(super) fn frame_attached(&mut self, id: i32, a: Attached, at: Instant) {
        tracing::debug!(
            pane = id,
            kind = a.kind,
            url = a.url,
            waiting = a.waiting,
            nested = a.parent.is_some(),
            "frame attached"
        );
        self.with_browser_window(Some(id), |s| {
            let session = a.session.as_str();
            if a.kind == "iframe" {
                match s.pane_mut(id) {
                    Some(p) => {
                        p.frames.push(FrameSession {
                            session: session.to_string(),
                            frame: a.target.clone(),
                            parent: a.parent.clone(),
                            scripts: Vec::new(),
                        });
                        p.worlds.set_main(Some(session), &a.target);
                    }
                    None => tracing::debug!(id, "frame attached to a pane that is gone"),
                }
                s.install_scripts_in(id, Some(session));
                s.auto_attach_frames(id, Some(session));
            }
            let (kind, url) = (a.kind.clone(), a.url.clone());
            s.devtools_call(
                id,
                Some(session),
                "Runtime.runIfWaitingForDebugger",
                serde_json::json!({}),
                move |_s, r| match r {
                    Ok(_) => tracing::debug!(
                        pane = id,
                        kind,
                        url,
                        elapsed = ?at.elapsed(),
                        "frame resumed"
                    ),
                    Err(e) => tracing::warn!(pane = id, kind, url, "frame resume: {e}"),
                },
            );
            if a.kind != "iframe" {
                // No filter (an older protocol): let the worker or page go.
                let params = serde_json::json!({"sessionId": session});
                s.devtools_call(
                    id,
                    a.parent.as_deref(),
                    "Target.detachFromTarget",
                    params,
                    |_s, _r| {},
                );
            }
        });
    }

    /// `Target.detachedFromTarget`: the frame's session ended (it closed, or navigated into
    /// its parent's process, whose scripts cover it there).
    pub(super) fn frame_detached(&mut self, id: i32, session: &str) {
        self.with_browser_window(Some(id), |s| {
            if let Some(p) = s.pane_mut(id) {
                p.frames.retain(|f| f.session != session);
                p.worlds.session_gone(session);
            }
        });
    }

    /// The session of pane `id`'s cross-site frame with frame id `frame`.
    pub(super) fn frame_session(&self, id: i32, frame: &str) -> Option<String> {
        self.pane_by_id(id)?
            .frames
            .iter()
            .find(|f| f.frame == frame)
            .map(|f| f.session.clone())
    }

    /// The frame sessions of pane `id`.
    pub(super) fn frame_sessions(&self, id: i32) -> Vec<String> {
        self.pane_by_id(id)
            .map(|p| p.frames.iter().map(|f| f.session.clone()).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_target_events() {
        let msg = br#"{"method":"Target.attachedToTarget","params":{"sessionId":"S1","targetInfo":{"targetId":"T","type":"iframe","title":"","url":"http://localhost:1/f.html","attached":true,"canAccessOpener":false},"waitingForDebugger":true}}"#;
        assert_eq!(
            route(msg),
            Route::Attached(Attached {
                session: "S1".into(),
                parent: None,
                target: "T".into(),
                kind: "iframe".into(),
                url: "http://localhost:1/f.html".into(),
                waiting: true,
            })
        );
        // Nested: the parent frame's session is the message's own.
        let msg = br#"{"method":"Target.attachedToTarget","params":{"sessionId":"S2","targetInfo":{"type":"worker","url":""},"waitingForDebugger":false},"sessionId":"S1"}"#;
        let Route::Attached(a) = route(msg) else {
            panic!("not attached");
        };
        assert_eq!(
            (a.parent.as_deref(), a.kind.as_str(), a.waiting),
            (Some("S1"), "worker", false)
        );
        let msg =
            br#"{"method":"Target.detachedFromTarget","params":{"sessionId":"S1","targetId":"T"}}"#;
        assert_eq!(
            route(msg),
            Route::Detached {
                session: "S1".into()
            }
        );
    }

    #[test]
    fn routes_frame_answers_only() {
        let msg = br#"{"id":7,"result":{"identifier":"3"},"sessionId":"S1"}"#;
        assert_eq!(
            route(msg),
            Route::Answer {
                id: 7,
                success: true,
                result: r#"{"identifier":"3"}"#.into()
            }
        );
        let msg = br#"{"id":8,"error":{"code":-32601,"message":"no"},"sessionId":"S1"}"#;
        assert_eq!(
            route(msg),
            Route::Answer {
                id: 8,
                success: false,
                result: r#"{"code":-32601,"message":"no"}"#.into()
            }
        );
        // The tab's own answers and events stay with CEF, also when a value mentions a
        // session.
        assert_eq!(route(br#"{"id":9,"result":{}}"#), Route::Pass);
        assert_eq!(
            route(
                br#"{"id":9,"result":{"result":{"type":"string","value":"\"sessionId\":\"x\""}}}"#
            ),
            Route::Pass
        );
        assert_eq!(
            route(br#"{"method":"Page.loadEventFired","params":{"timestamp":1},"sessionId":"S1"}"#),
            Route::Pass
        );
        assert_eq!(
            route(b"{\"method\":\"Target.attachedToTarget\""),
            Route::Pass
        );
        let msg = br#"{"method":"Page.frameNavigated","params":{"frame":{"id":"F","parentId":"M","loaderId":"L","url":"http://b.test/","securityOrigin":"http://b.test","mimeType":"text/html"},"type":"Navigation"},"sessionId":"S1"}"#;
        assert_eq!(
            route(msg),
            Route::Navigated(Navigated {
                session: Some("S1".into()),
                frame: "F".into(),
                parent: Some("M".into()),
                origin: "http://b.test".into(),
            })
        );
        let msg = br#"{"method":"Page.frameNavigated","params":{"frame":{"id":"M","loaderId":"L","url":"http://a.test/","securityOrigin":"http://a.test"},"type":"BackForwardCacheRestore"}}"#;
        let Route::Navigated(n) = route(msg) else {
            panic!("not navigated");
        };
        assert_eq!((n.session, n.parent), (None, None));
        assert_eq!(
            route(br#"{"method":"Page.frameDetached","params":{"frameId":"F","reason":"swap"}}"#),
            Route::FrameGone {
                session: None,
                frame: "F".into(),
                removed: false
            }
        );
        assert_eq!(
            route(
                br#"{"method":"Page.frameDetached","params":{"frameId":"F","reason":"remove"},"sessionId":"S"}"#
            ),
            Route::FrameGone {
                session: Some("S".into()),
                frame: "F".into(),
                removed: true
            }
        );
        let big = format!(
            r#"{{"id":10,"result":{{"data":"{}"}}}}"#,
            "A".repeat(1 << 20)
        );
        assert_eq!(route(big.as_bytes()), Route::Pass);
    }

    #[test]
    fn builds_session_messages() {
        let m: serde_json::Value = serde_json::from_slice(&message(
            3,
            Some("S1"),
            "Runtime.runIfWaitingForDebugger",
            serde_json::json!({}),
        ))
        .unwrap();
        assert_eq!(
            m,
            serde_json::json!({"id": 3, "method": "Runtime.runIfWaitingForDebugger", "params": {}, "sessionId": "S1"})
        );
        let m: serde_json::Value =
            serde_json::from_slice(&message(4, None, "Page.enable", serde_json::json!({})))
                .unwrap();
        assert!(m.get("sessionId").is_none());
        assert_eq!(auto_attach_params()["filter"][1]["exclude"], true);
    }
}
