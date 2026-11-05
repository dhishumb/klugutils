//! Ermine's page code in an isolated world. Every document of a pane (the page, its
//! frames of the same origin, the frames of other origins in the page's process, the
//! cross-site frames behind their DevTools sessions, `frames.rs`) has, next to the page's
//! own JavaScript world, a world of Ermine's (`WORLD`): it shares the DOM, but not the
//! globals, prototypes or expandos, so a page neither sees Ermine's helpers
//! (`__ermine_hints`, the frame tags on `<iframe>` elements) nor replaces them, and the
//! prototypes they call are the browser's, whatever the page patched.
//!
//! The page scripts that only watch the document (`insert.js`, `signin.js`, the user
//! stylesheet) are installed there (`Page.addScriptToEvaluateOnNewDocument` with
//! `worldName`); the calls the shell makes (hints, caret, scrolling, frames, the editor)
//! go to that world's execution context of the document (`Runtime.evaluate` with
//! `contextId`). Two scripts stay in the page's world because they change what the page's
//! own calls do: `farble.js` (fingerprinting) and `clip.js` (the clipboard guard, which
//! wraps the page's clipboard functions); the user's greasemonkey scripts too, which
//! expect the page's globals.
//!
//! A context id is asked for once per document (`Page.createIsolatedWorld`, which answers
//! the world the scripts were installed in) and kept per frame (`Worlds`) until the frame
//! navigates (`Page.frameNavigated`, which the Page domain enabled for the scripts sends
//! anyway) or goes; a call to a context that is gone (`Cannot find context`) asks again
//! once. `Runtime.enable` is never sent: it would stream every console message and
//! exception of the page to the browser, and pages detect it (a console argument's
//! getters run when DevTools previews it).
//!
//! The page scripts report through console messages (`__ermine:KEY:signal`, caught by
//! `on_console_message`), which reach the browser from either world. KEY is a secret of
//! this run, one for the scripts of Ermine's world and one for `clip.js`'s: a page can
//! write any console message, but it cannot read either key, so it cannot fake a signal.

use super::*;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The name of Ermine's world (only DevTools sees it).
pub(super) const WORLD: &str = "ermine";

/// A document Ermine's calls go to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub(super) struct Doc {
    /// Its DevTools session (None: the tab's own).
    pub session: Option<String>,
    /// A frame in that session's renderer of another origin than the document around it
    /// (a frame of the same site); None: the session's own document.
    pub frame: Option<String>,
}

impl Doc {
    /// The document of a cross-site frame's session.
    pub fn session(session: &str) -> Doc {
        Doc {
            session: Some(session.to_string()),
            frame: None,
        }
    }

    pub fn is_top(&self) -> bool {
        self.session.is_none() && self.frame.is_none()
    }
}

/// A frame as `Page.frameNavigated` described it.
#[derive(Clone, Debug, PartialEq)]
struct FrameInfo {
    parent: Option<String>,
    origin: String,
}

/// A frame of a session: (session, frame id).
type FrameKey = (Option<String>, String);

/// What a pane knows about the documents its calls go to: Ermine's execution context in
/// each, the frames of its sessions' renderers and their origins, and the frames the
/// documents' frame lists named by a tag.
#[derive(Default)]
pub(super) struct Worlds {
    /// The frame id of each session's own document (None: the tab's main frame).
    mains: HashMap<Option<String>, String>,
    contexts: HashMap<FrameKey, i64>,
    frames: HashMap<FrameKey, FrameInfo>,
    /// A frame tag (`frames.js` `tag`) -> the frame id behind it and the document whose
    /// list named it (the tags of every document's world are different).
    tags: HashMap<String, (String, Doc)>,
}

impl Worlds {
    pub fn set_main(&mut self, session: Option<&str>, frame: &str) {
        self.mains
            .insert(session.map(str::to_string), frame.to_string());
    }

    /// The frame id of `doc`, when known.
    pub fn frame_of(&self, doc: &Doc) -> Option<String> {
        doc.frame
            .clone()
            .or_else(|| self.mains.get(&doc.session).cloned())
    }

    pub fn context(&self, doc: &Doc) -> Option<i64> {
        let frame = self.frame_of(doc)?;
        self.contexts.get(&(doc.session.clone(), frame)).copied()
    }

    pub fn set_context(&mut self, session: Option<&str>, frame: &str, context: i64) {
        self.contexts
            .insert((session.map(str::to_string), frame.to_string()), context);
    }

    /// `context` of `doc` turned out gone.
    pub fn forget(&mut self, doc: &Doc, context: i64) {
        if let Some(frame) = self.frame_of(doc) {
            let key = (doc.session.clone(), frame);
            if self.contexts.get(&key) == Some(&context) {
                self.contexts.remove(&key);
            }
        }
    }

    /// Whether `doc` is frame `frame` of session `session`.
    fn is_frame(&self, doc: &Doc, session: &Option<String>, frame: &str) -> bool {
        &doc.session == session && self.frame_of(doc).as_deref() == Some(frame)
    }

    /// `Page.frameNavigated`: frame `frame` of session `session` shows a new document.
    pub fn navigated(
        &mut self,
        session: Option<&str>,
        frame: &str,
        parent: Option<&str>,
        origin: &str,
    ) {
        let session = session.map(str::to_string);
        if session.is_none() && parent.is_none() {
            self.mains.insert(None, frame.to_string());
        }
        let key = (session.clone(), frame.to_string());
        self.contexts.remove(&key);
        let gone: Vec<String> = self
            .tags
            .iter()
            .filter(|(_, (_, d))| self.is_frame(d, &session, frame))
            .map(|(t, _)| t.clone())
            .collect();
        for t in gone {
            self.tags.remove(&t);
        }
        self.frames.insert(
            key,
            FrameInfo {
                parent: parent.map(str::to_string),
                origin: origin.to_string(),
            },
        );
    }

    /// `Page.frameDetached`: the frame left the session's renderer (`removed`: its element
    /// is gone too; else it went to another renderer, a frame of another site now).
    pub fn detached(&mut self, session: Option<&str>, frame: &str, removed: bool) {
        let session = session.map(str::to_string);
        let key = (session.clone(), frame.to_string());
        self.contexts.remove(&key);
        self.frames.remove(&key);
        let gone: Vec<String> = self
            .tags
            .iter()
            .filter(|(_, (f, d))| (removed && f == frame) || self.is_frame(d, &session, frame))
            .map(|(t, _)| t.clone())
            .collect();
        for t in gone {
            self.tags.remove(&t);
        }
    }

    /// A cross-site frame's session ended.
    pub fn session_gone(&mut self, session: &str) {
        let s = Some(session.to_string());
        self.contexts.retain(|(k, _), _| k != &s);
        self.frames.retain(|(k, _), _| k != &s);
        self.tags.retain(|_, (_, d)| d.session != s);
        self.mains.remove(&s);
    }

    pub fn tag(&self, tag: &str) -> Option<&(String, Doc)> {
        self.tags.get(tag)
    }

    pub fn set_tag(&mut self, tag: &str, frame: &str, listed_by: &Doc) {
        self.tags
            .insert(tag.to_string(), (frame.to_string(), listed_by.clone()));
    }

    /// The document whose list named frame `frame` (the one around it).
    pub fn listed_by(&self, frame: &str) -> Option<&Doc> {
        self.tags.values().find(|(f, _)| f == frame).map(|(_, d)| d)
    }

    /// The frames of another origin than the document around them in the same renderer
    /// (frames of the same site, which have no session of their own).
    pub fn foreign_frames(&self) -> Vec<Doc> {
        let mut out: Vec<Doc> = self
            .frames
            .iter()
            .filter(|((session, _), info)| {
                info.parent.as_ref().is_some_and(|p| {
                    self.frames
                        .get(&(session.clone(), p.clone()))
                        .is_some_and(|pi| pi.origin != info.origin)
                })
            })
            .map(|((session, frame), _)| Doc {
                session: session.clone(),
                frame: Some(frame.clone()),
            })
            .collect();
        out.sort_by(|a, b| (&a.session, &a.frame).cmp(&(&b.session, &b.frame)));
        out
    }
}

/// Whether a DevTools error says the context the call named is gone (a new document).
pub(super) fn is_stale(error: &str) -> bool {
    error.contains("Cannot find context with specified id")
        || error.contains("Cannot find default execution context")
}

/// The keys of this run's page signals: Ermine's world's, then `clip.js`'s.
fn keys() -> &'static (String, String) {
    static KEYS: OnceLock<(String, String)> = OnceLock::new();
    KEYS.get_or_init(|| {
        let k = super::urlmarks::new_token();
        (k[..16].to_string(), k[16..].to_string())
    })
}

/// Where a page signal came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    /// Ermine's world (`insert.js`, `signin.js`).
    World,
    /// The page's world (`clip.js`).
    Main,
}

/// `source` with its console signals (`"__ermine:...`) keyed for `from`.
pub(super) fn keyed(source: &str, from: Source) -> String {
    let key = match from {
        Source::World => &keys().0,
        Source::Main => &keys().1,
    };
    source.replace("\"__ermine:", &format!("\"__ermine:{key}:"))
}

/// A console message: the signal and where it came from, when it carries a key of this
/// run; None for anything else (a page's own message, also one that looks like ours).
pub(super) fn signal(message: &str) -> Option<(Source, &str)> {
    let rest = message.strip_prefix("__ermine:")?;
    let (key, signal) = rest.split_once(':')?;
    let (world, main) = keys();
    let matches = |k: &str| k.len() == key.len() && k.bytes().zip(key.bytes()).all(|(a, b)| a == b);
    if matches(world) {
        Some((Source::World, signal))
    } else if matches(main) {
        Some((Source::Main, signal))
    } else {
        None
    }
}

/// How `world_eval` evaluates.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Eval {
    /// The value itself (else a reference, for `objectId`).
    pub by_value: bool,
    /// With user activation (a focus, a click from script).
    pub gesture: bool,
    /// Wait for a Promise the expression answers.
    pub await_promise: bool,
    /// The object group of a reference.
    pub group: Option<&'static str>,
}

impl Eval {
    pub const VALUE: Eval = Eval {
        by_value: true,
        gesture: false,
        await_promise: false,
        group: None,
    };

    pub const fn gesture(mut self) -> Eval {
        self.gesture = true;
        self
    }

    pub const fn awaited(mut self) -> Eval {
        self.await_promise = true;
        self
    }

    pub const fn reference(group: &'static str) -> Eval {
        Eval {
            by_value: false,
            gesture: false,
            await_promise: false,
            group: Some(group),
        }
    }

    fn params(&self, expression: &str) -> serde_json::Value {
        let mut p = serde_json::json!({"expression": expression});
        if self.by_value {
            p["returnByValue"] = true.into();
        }
        if self.gesture {
            p["userGesture"] = true.into();
        }
        if self.await_promise {
            p["awaitPromise"] = true.into();
        }
        if let Some(g) = self.group {
            p["objectGroup"] = g.into();
        }
        p
    }
}

/// Gets a context id (or why there is none).
type WorldThen = Box<dyn FnOnce(&mut Shell, Result<i64, String>)>;

/// The `Page.createIsolatedWorld` calls on their way, with who waits for each.
pub(super) type WorldWaiting = HashMap<(i32, Doc), Vec<WorldThen>>;

impl Shell {
    /// Evaluate `expression` in Ermine's world of document `doc` of pane `pane`.
    pub(super) fn world_eval(
        &mut self,
        pane: i32,
        doc: &Doc,
        expression: &str,
        how: Eval,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        self.world_call(
            pane,
            doc.clone(),
            "Runtime.evaluate",
            "contextId",
            how.params(expression),
            Box::new(callback),
            false,
        );
    }

    /// `world_eval` nobody waits for (a failure is logged).
    pub(super) fn world_js(&mut self, pane: i32, doc: &Doc, expression: &str, how: Eval) {
        self.world_eval(pane, doc, expression, how, |_s, r| {
            if let Err(e) = r {
                tracing::debug!("page call: {e}");
            }
        });
    }

    /// A DevTools call that names Ermine's context of `doc` in parameter `key`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn world_call(
        &mut self,
        pane: i32,
        doc: Doc,
        method: &'static str,
        key: &'static str,
        params: serde_json::Value,
        callback: JsCallback,
        retried: bool,
    ) {
        let cached = self.pane_by_id(pane).and_then(|p| p.worlds.context(&doc));
        match cached {
            Some(context) => {
                self.world_send(pane, doc, context, method, key, params, callback, retried)
            }
            None => {
                let d = doc.clone();
                self.world_context(
                    pane,
                    d,
                    Box::new(move |s, r| match r {
                        Ok(context) => {
                            s.world_send(pane, doc, context, method, key, params, callback, true)
                        }
                        Err(e) => callback(s, Err(e)),
                    }),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn world_send(
        &mut self,
        pane: i32,
        doc: Doc,
        context: i64,
        method: &'static str,
        key: &'static str,
        params: serde_json::Value,
        callback: JsCallback,
        retried: bool,
    ) {
        let mut sent = params.clone();
        sent[key] = context.into();
        let session = doc.session.clone();
        self.devtools_call(
            pane,
            session.as_deref(),
            method,
            sent,
            move |s, r| match r {
                Err(e) if !retried && is_stale(&e) => {
                    if let Some(p) = s.pane_mut(pane) {
                        p.worlds.forget(&doc, context);
                    }
                    s.world_call(pane, doc, method, key, params, callback, true);
                }
                r => callback(s, r),
            },
        );
    }

    /// Ermine's context in `doc`: asked for once per document, the calls made meanwhile
    /// wait for the same answer.
    fn world_context(&mut self, pane: i32, doc: Doc, then: WorldThen) {
        let key = (pane, doc.clone());
        if let Some(waiting) = self.world_waiting.get_mut(&key) {
            waiting.push(then);
            return;
        }
        let Some(p) = self.pane_by_id(pane) else {
            return then(self, Err("no tab".into()));
        };
        match p.worlds.frame_of(&doc) {
            Some(frame) => {
                self.world_waiting.insert(key, vec![then]);
                self.world_create(pane, doc, frame);
            }
            // The page's main frame: its id once (it stays the same for the tab's life).
            None if doc.session.is_none() => {
                self.world_waiting.insert(key.clone(), vec![then]);
                self.devtools_call(
                    pane,
                    None,
                    "Page.getFrameTree",
                    serde_json::json!({}),
                    move |s, r| {
                        let frame = r.and_then(|v| {
                            v["frameTree"]["frame"]["id"]
                                .as_str()
                                .map(str::to_string)
                                .ok_or_else(|| "no main frame".to_string())
                        });
                        match frame {
                            Ok(frame) => {
                                if let Some(p) = s.pane_mut(pane) {
                                    p.worlds.set_main(None, &frame);
                                }
                                s.world_create(pane, doc, frame);
                            }
                            Err(e) => s.world_answer(pane, &doc, Err(e)),
                        }
                    },
                );
            }
            None => then(self, Err("the frame is gone".into())),
        }
    }

    fn world_create(&mut self, pane: i32, doc: Doc, frame: String) {
        let params = serde_json::json!({
            "frameId": frame, "worldName": WORLD, "grantUniveralAccess": false,
        });
        let session = doc.session.clone();
        self.devtools_call(
            pane,
            session.as_deref(),
            "Page.createIsolatedWorld",
            params,
            move |s, r| {
                let r = r.and_then(|v| {
                    v["executionContextId"]
                        .as_i64()
                        .ok_or_else(|| "no execution context".to_string())
                });
                if let (Ok(context), Some(p)) = (&r, s.pane_mut(pane)) {
                    p.worlds
                        .set_context(doc.session.as_deref(), &frame, *context);
                }
                s.world_answer(pane, &doc, r);
            },
        );
    }

    fn world_answer(&mut self, pane: i32, doc: &Doc, r: Result<i64, String>) {
        let waiting = self
            .world_waiting
            .remove(&(pane, doc.clone()))
            .unwrap_or_default();
        for then in waiting {
            then(self, r.clone());
        }
    }

    /// `Page.frameNavigated` in pane `id`'s session `session`.
    pub(super) fn world_navigated(&mut self, id: i32, n: frames::Navigated) {
        self.with_browser_window(Some(id), |s| {
            if let Some(p) = s.pane_mut(id) {
                p.worlds.navigated(
                    n.session.as_deref(),
                    &n.frame,
                    n.parent.as_deref(),
                    &n.origin,
                );
            }
        });
    }

    /// `Page.frameDetached` in pane `id`'s session `session`.
    pub(super) fn world_detached(
        &mut self,
        id: i32,
        session: Option<String>,
        frame: String,
        removed: bool,
    ) {
        self.with_browser_window(Some(id), |s| {
            if let Some(p) = s.pane_mut(id) {
                p.worlds.detached(session.as_deref(), &frame, removed);
            }
        });
    }

    /// The document of frame `frame` named in session `session`'s document: a cross-site
    /// frame's session, else that frame in the same renderer.
    pub(super) fn doc_of_frame(&self, pane: i32, session: Option<&str>, frame: &str) -> Doc {
        match self.frame_session(pane, frame) {
            Some(s) => Doc::session(&s),
            None => Doc {
                session: session.map(str::to_string),
                frame: Some(frame.to_string()),
            },
        }
    }

    /// The document around `doc` (the page's for the page itself).
    pub(super) fn parent_doc(&self, pane: i32, doc: &Doc) -> Doc {
        let Some(p) = self.pane_by_id(pane) else {
            return Doc::default();
        };
        let frame = match (&doc.frame, &doc.session) {
            (Some(f), _) => f.clone(),
            (None, Some(s)) => match p.frames.iter().find(|f| &f.session == s) {
                Some(f) => f.frame.clone(),
                None => return Doc::default(),
            },
            (None, None) => return Doc::default(),
        };
        if let Some(d) = p.worlds.listed_by(&frame) {
            return d.clone();
        }
        match (&doc.frame, &doc.session) {
            (Some(_), session) => Doc {
                session: session.clone(),
                frame: None,
            },
            (None, Some(s)) => p
                .frames
                .iter()
                .find(|f| &f.session == s)
                .and_then(|f| f.parent.clone())
                .map(|s| Doc::session(&s))
                .unwrap_or_default(),
            (None, None) => Doc::default(),
        }
    }

    /// Whether pane `pane` has frames JavaScript of its page cannot reach into: of other
    /// sites (sessions of their own) or of other origins of the same site.
    pub(super) fn has_foreign_frames(&self, pane: i32) -> bool {
        self.pane_by_id(pane)
            .is_some_and(|p| !p.frames.is_empty() || !p.worlds.foreign_frames().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(session: Option<&str>, frame: &str) -> Doc {
        Doc {
            session: session.map(str::to_string),
            frame: Some(frame.to_string()),
        }
    }

    #[test]
    fn contexts_follow_the_documents() {
        let mut w = Worlds::default();
        let top = Doc::default();
        assert_eq!(w.frame_of(&top), None);
        // The page's main frame navigates: its id is learnt.
        w.navigated(None, "M", None, "http://a.test");
        assert_eq!(w.frame_of(&top).as_deref(), Some("M"));
        w.set_context(None, "M", 5);
        assert_eq!(w.context(&top), Some(5));
        // A frame of the same site, another origin, in the page's renderer.
        w.navigated(None, "F", Some("M"), "http://b.test");
        w.set_context(None, "F", 7);
        assert_eq!(w.context(&local(None, "F")), Some(7));
        // A cross-site frame's session, its own document by the target id.
        w.set_main(Some("S"), "X");
        w.set_context(Some("S"), "X", 3);
        assert_eq!(w.context(&Doc::session("S")), Some(3));
        // Same frame id in another session is another document.
        assert_eq!(w.context(&local(Some("S"), "F")), None);
        // A new document in the frame: its context goes, the page's stays.
        w.navigated(None, "F", Some("M"), "http://b.test");
        assert_eq!(w.context(&local(None, "F")), None);
        assert_eq!(w.context(&top), Some(5));
        // A context found gone is forgotten, unless a newer one came meanwhile.
        w.forget(&top, 4);
        assert_eq!(w.context(&top), Some(5));
        w.forget(&top, 5);
        assert_eq!(w.context(&top), None);
        w.session_gone("S");
        assert_eq!(w.context(&Doc::session("S")), None);
        assert_eq!(w.frame_of(&Doc::session("S")), None);
    }

    #[test]
    fn frames_of_other_origins() {
        let mut w = Worlds::default();
        w.navigated(None, "M", None, "http://a.test");
        // Same origin, and an about:blank frame (its parent's origin): reachable.
        w.navigated(None, "A", Some("M"), "http://a.test");
        assert!(w.foreign_frames().is_empty());
        w.navigated(None, "B", Some("M"), "http://b.test");
        // Nested in the same-origin frame, another origin.
        w.navigated(None, "C", Some("A"), "http://c.a.test");
        // A cross-site frame's own document has its parent in another renderer.
        w.navigated(Some("S"), "X", Some("M"), "http://x.test");
        assert_eq!(w.foreign_frames(), vec![local(None, "B"), local(None, "C")]);
        w.detached(None, "B", false);
        assert_eq!(w.foreign_frames(), vec![local(None, "C")]);
    }

    #[test]
    fn tags_go_with_their_documents() {
        let mut w = Worlds::default();
        w.navigated(None, "M", None, "http://a.test");
        w.set_main(Some("S"), "X");
        let top = Doc::default();
        w.set_tag("t1", "F", &top);
        w.set_tag("t2", "X", &top);
        w.set_tag("t3", "Y", &Doc::session("S"));
        assert_eq!(w.tag("t1"), Some(&("F".to_string(), top.clone())));
        assert_eq!(w.listed_by("Y"), Some(&Doc::session("S")));
        // A frame that moves to another renderer keeps its element and tag.
        w.detached(None, "X", false);
        assert!(w.tag("t2").is_some());
        // One removed takes its tag.
        w.detached(None, "F", true);
        assert!(w.tag("t1").is_none());
        // The session's document navigates: the tags its list gave are gone.
        w.navigated(Some("S"), "X", Some("M"), "http://x.test");
        assert!(w.tag("t3").is_none());
        // The page navigates: all of its tags go.
        w.navigated(None, "M", None, "http://a.test");
        assert!(w.tag("t2").is_none());
    }

    #[test]
    fn stale_contexts() {
        assert!(is_stale("Cannot find context with specified id"));
        assert!(!is_stale("Uncaught ReferenceError: x is not defined"));
    }

    #[test]
    fn signals_need_this_run_s_key() {
        let src = "console.log(\"__ermine:focus:\" + x); console.log(\"__ermine:blur\");";
        let world = keyed(src, Source::World);
        let main = keyed(src, Source::Main);
        assert_ne!(world, main);
        assert!(!world.contains("\"__ermine:focus:\""));
        let (wk, mk) = keys();
        assert!(world.contains(&format!("\"__ermine:{wk}:blur\"")));
        assert!(main.contains(&format!("\"__ermine:{mk}:focus:\"")));
        assert_eq!(
            signal(&format!("__ermine:{wk}:blur")),
            Some((Source::World, "blur"))
        );
        assert_eq!(
            signal(&format!("__ermine:{mk}:clip:refused")),
            Some((Source::Main, "clip:refused"))
        );
        // What a page could write itself.
        assert_eq!(signal("__ermine:focus:click"), None);
        assert_eq!(signal("__ermine:0123456789abcdef:focus:click"), None);
        assert_eq!(signal("hello"), None);
    }

    #[test]
    fn evaluate_parameters() {
        assert_eq!(
            Eval::VALUE.gesture().params("1"),
            serde_json::json!({"expression": "1", "returnByValue": true, "userGesture": true})
        );
        assert_eq!(
            Eval::reference("g").params("x"),
            serde_json::json!({"expression": "x", "objectGroup": "g"})
        );
        assert_eq!(
            Eval::VALUE.awaited().params("p"),
            serde_json::json!({"expression": "p", "returnByValue": true, "awaitPromise": true})
        );
    }
}
