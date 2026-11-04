//! The page's frames as the keyboard reaches them: `frame-focus`, the commands that act in
//! the document the focus is in (`eval_focused`), and the map of the frames that hints in
//! frames of other sites are placed by.
//!
//! A document sees into its same-origin frames, not into a frame of another site, which
//! runs in a renderer of its own behind a DevTools session of the pane (`frames.rs`). So
//! each document that has a session of its own (the page, every such frame) describes the
//! frames it can see (`js/frames.js` `list`: document order, viewport rectangles, what is
//! on screen, the frame the focus is in), and the shell composes those lists into one map
//! (`compose`): a frame of another site is an entry in its parent's list, named by a tag
//! on its `<iframe>` element, and the session behind a tag is learnt once per frame from
//! the element `DOM.getFrameOwner` names (`frame_tag`, three round trips on the parent's
//! session, in parallel with the lists). Offsets add up from the page down (the frame's
//! content box in its parent's viewport), the part on screen is cut by every frame around
//! it. CSS transforms other than a translation are not followed.
//!
//! The lists are asked for in parallel; once the page's own document answered, the frames
//! get `FRAME_WAIT` more and a frame that has not answered by then is left out (a hung
//! renderer must not hold hints up).

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) const FRAMES_JS: &str = include_str!("../js/frames.js");

/// How long the frames of other sites may take once the page's own document answered.
pub(super) const FRAME_WAIT: Duration = Duration::from_millis(100);

/// The smallest part of a frame on screen (CSS px each way) `frame-focus` stops at:
/// smaller ones are trackers, spacers and hidden widgets.
const MIN_FRAME: f64 = 40.0;

/// Run on the `<iframe>` element `DOM.getFrameOwner` names: its tag (`frames.js` `tag`).
const TAG_FN: &str = concat!(
    "function () {\n",
    include_str!("../js/frames.js"),
    "\nreturn window.__ermine_frames.tag(this);\n}"
);

/// DevTools' object group for the frame elements `frame_tag` resolves.
const GROUP: &str = "ermine-frames";

/// A rectangle of a viewport, CSS px.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(super) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let r = (self.x + self.w).min(o.x + o.w);
        let b = (self.y + self.h).min(o.y + o.h);
        (r > x && b > y).then_some(Rect {
            x,
            y,
            w: r - x,
            h: b - y,
        })
    }

    pub fn shifted(&self, dx: f64, dy: f64) -> Rect {
        Rect {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    /// `[x, y, w, h]`.
    pub fn from_json(v: &serde_json::Value) -> Option<Rect> {
        let a = v.as_array()?;
        let n = |i: usize| a.get(i).and_then(|v| v.as_f64()).filter(|v| v.is_finite());
        Some(Rect {
            x: n(0)?,
            y: n(1)?,
            w: n(2)?,
            h: n(3)?,
        })
    }
}

/// A frame of one document's `list`, in that document's viewport.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Listed {
    pub rect: Rect,
    /// The part on screen (None: hidden, scrolled away, covered by a modal dialog).
    pub visible: Option<Rect>,
    /// The tag of a frame of another site (None: same origin).
    pub tag: Option<String>,
    /// A same-origin frame's host.
    pub host: Option<String>,
}

/// `__ermine_frames.list()`'s answer.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct FrameList {
    pub frames: Vec<Listed>,
    /// The innermost listed frame the keyboard focus is in.
    pub focus: Option<usize>,
    pub host: String,
}

impl FrameList {
    pub fn from_json(v: &serde_json::Value) -> Option<FrameList> {
        let frames = v
            .get("frames")?
            .as_array()?
            .iter()
            .map(|f| {
                let n = |k: &str| f.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let s = |k: &str| f.get(k).and_then(|v| v.as_str()).map(str::to_string);
                Listed {
                    rect: Rect {
                        x: n("x"),
                        y: n("y"),
                        w: n("w"),
                        h: n("h"),
                    },
                    visible: f.get("v").and_then(Rect::from_json),
                    tag: s("t").filter(|t| !t.is_empty()),
                    host: s("host"),
                }
            })
            .collect::<Vec<_>>();
        let focus = v
            .get("focus")
            .and_then(|f| f.as_i64())
            .filter(|&f| f >= 0 && (f as usize) < frames.len())
            .map(|f| f as usize);
        Some(FrameList {
            frames,
            focus,
            host: v
                .get("host")
                .and_then(|h| h.as_str())
                .unwrap_or("")
                .to_string(),
        })
    }
}

/// A frame of the page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MapFrame {
    /// The session of the document its element is in (None: the page's own).
    pub root: Option<String>,
    /// Its index in that document's `list`.
    pub index: usize,
    /// Its own session (a frame of another site whose session is known).
    pub session: Option<String>,
    /// Its viewport in the page's viewport, and the part of it on screen.
    pub rect: Rect,
    pub visible: Option<Rect>,
    pub host: String,
}

/// The page's frames in document order (a frame's frames follow it).
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct FrameMap {
    pub frames: Vec<MapFrame>,
    /// The innermost frame the keyboard focus is in (None: the page's own document).
    pub focused: Option<usize>,
}

impl FrameMap {
    pub fn by_session(&self, session: &str) -> Option<&MapFrame> {
        self.frames
            .iter()
            .find(|f| f.session.as_deref() == Some(session))
    }

    /// The session of the frame of another site the focus is in, if it is in one.
    pub fn focused_session(&self) -> Option<&str> {
        self.focused.and_then(|i| self.frames[i].session.as_deref())
    }
}

/// A frame session as `compose` needs it: (session, parent session, owner tag).
pub(super) type Link = (String, Option<String>, Option<String>);

/// Put the lists of the page (`top`) and of its frames' sessions (`lists`) together.
pub(super) fn compose(
    top: &FrameList,
    lists: &HashMap<String, FrameList>,
    links: &[Link],
) -> FrameMap {
    let mut map = FrameMap::default();
    let everything = Rect {
        x: f64::MIN / 4.0,
        y: f64::MIN / 4.0,
        w: f64::MAX / 2.0,
        h: f64::MAX / 2.0,
    };
    add_list(
        &mut map,
        None,
        top,
        (0.0, 0.0),
        Some(everything),
        true,
        lists,
        links,
        0,
    );
    map
}

#[allow(clippy::too_many_arguments)]
fn add_list(
    map: &mut FrameMap,
    root: Option<&str>,
    list: &FrameList,
    (dx, dy): (f64, f64),
    clip: Option<Rect>,
    focus_here: bool,
    lists: &HashMap<String, FrameList>,
    links: &[Link],
    depth: usize,
) {
    for (i, f) in list.frames.iter().enumerate() {
        let rect = f.rect.shifted(dx, dy);
        let visible = f
            .visible
            .map(|v| v.shifted(dx, dy))
            .and_then(|v| clip.and_then(|c| v.intersect(&c)));
        let session = f.tag.as_ref().and_then(|t| {
            links
                .iter()
                .rev()
                .find(|(_, p, o)| p.as_deref() == root && o.as_ref() == Some(t))
                .map(|(s, _, _)| s.clone())
        });
        let inner = session.as_ref().and_then(|s| lists.get(s));
        let host = f
            .host
            .clone()
            .or_else(|| inner.map(|l| l.host.clone()))
            .unwrap_or_default();
        let focused = focus_here && list.focus == Some(i);
        if focused {
            map.focused = Some(map.frames.len());
        }
        map.frames.push(MapFrame {
            root: root.map(str::to_string),
            index: i,
            session: session.clone(),
            rect,
            visible,
            host,
        });
        if let (Some(s), Some(l)) = (&session, inner)
            && depth < 16
        {
            add_list(
                map,
                Some(s),
                l,
                (rect.x, rect.y),
                visible,
                focused,
                lists,
                links,
                depth + 1,
            );
        }
    }
}

/// Where `frame-focus` goes from `current` (None: the page's own document) among the
/// frames `visible` (map indexes, in order), `count` steps forward or back; None: back to
/// the page's document, after the last frame (or before the first).
pub(super) fn cycle(
    visible: &[usize],
    current: Option<usize>,
    forward: bool,
    count: usize,
) -> Option<usize> {
    let mut at = current;
    for _ in 0..count.max(1) {
        at = match (forward, at) {
            (true, None) => visible.first().copied(),
            (true, Some(c)) => visible.iter().copied().find(|&v| v > c),
            (false, None) => visible.last().copied(),
            (false, Some(c)) => visible.iter().rev().copied().find(|&v| v < c),
        };
    }
    at
}

/// The frames `frame-focus` stops at: enough of them on screen.
pub(super) fn focusable(map: &FrameMap) -> Vec<usize> {
    map.frames
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.visible
                .is_some_and(|v| v.w >= MIN_FRAME && v.h >= MIN_FRAME)
        })
        .map(|(i, _)| i)
        .collect()
}

/// What the documents answered to a `frame_gather`.
pub(super) struct Gathered {
    /// The page's own document.
    pub top: Result<serde_json::Value, String>,
    /// The frames' sessions that answered in time.
    pub frames: HashMap<String, serde_json::Value>,
    pub map: FrameMap,
}

type GatherThen = Box<dyn FnOnce(&mut Shell, Gathered)>;

struct Gather {
    left: usize,
    top: Option<Result<serde_json::Value, String>>,
    frames: HashMap<String, serde_json::Value>,
    then: Option<GatherThen>,
    timer: bool,
    at: Instant,
}

/// A `{remote: tag}` answer: the focus is in a frame of another site.
fn remote_tag(r: &Result<serde_json::Value, String>) -> Option<String> {
    r.as_ref()
        .ok()?
        .get("remote")?
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// A `{none: true}` answer: nothing to do in this frame (`scroll.js`).
fn is_none(r: &Result<serde_json::Value, String>) -> bool {
    r.as_ref()
        .ok()
        .and_then(|v| v.get("none"))
        .and_then(|n| n.as_bool())
        == Some(true)
}

/// Builds a page call for `eval_focused`: true for its form that acts around a frame of
/// another site the focus is in instead of naming it.
pub(super) type FocusedCode = Rc<dyn Fn(bool) -> String>;

/// Gets the answer of `eval_focused` and the session it came from (None: the page's).
pub(super) type FocusedThen =
    Box<dyn FnOnce(&mut Shell, Option<String>, Result<serde_json::Value, String>)>;

fn evaluate(expression: String, gesture: bool) -> serde_json::Value {
    serde_json::json!({
        "expression": expression, "returnByValue": true, "userGesture": gesture,
    })
}

impl Shell {
    /// Evaluate `top` in pane `pane`'s page and `frame` in each of its frames of other
    /// sites, learn the tags of frames not tagged yet, and hand everything to `then` with
    /// the composed map (each answer's `frames` key is that document's `list`).
    pub(super) fn frame_gather(
        &mut self,
        pane: i32,
        top: String,
        frame: String,
        then: impl FnOnce(&mut Shell, Gathered) + 'static,
    ) {
        let (sessions, untagged): (Vec<String>, Vec<String>) = match self.pane_by_id(pane) {
            Some(p) => (
                p.frames.iter().map(|f| f.session.clone()).collect(),
                p.frames
                    .iter()
                    .filter(|f| f.owner.is_none())
                    .map(|f| f.session.clone())
                    .collect(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let state = Rc::new(RefCell::new(Gather {
            left: 1 + sessions.len() + untagged.len(),
            top: None,
            frames: HashMap::new(),
            then: Some(Box::new(then)),
            timer: false,
            at: Instant::now(),
        }));
        let st = state.clone();
        self.devtools_call(
            pane,
            None,
            "Runtime.evaluate",
            evaluate(top, false),
            move |s, r| {
                let wait = {
                    let mut g = st.borrow_mut();
                    g.top = Some(r);
                    g.left -= 1;
                    let wait = g.left > 0 && !g.timer;
                    g.timer |= wait;
                    wait
                };
                if wait {
                    let st = st.clone();
                    s.call_after(FRAME_WAIT, move |s| {
                        s.with_browser_window(Some(pane), |s| gather_done(s, pane, &st))
                    });
                } else {
                    gather_done(s, pane, &st);
                }
            },
        );
        for session in sessions {
            let st = state.clone();
            let id = session.clone();
            self.devtools_call(
                pane,
                Some(&session),
                "Runtime.evaluate",
                evaluate(frame.clone(), false),
                move |s, r| {
                    {
                        let mut g = st.borrow_mut();
                        g.left -= 1;
                        match r {
                            Ok(v) => {
                                g.frames.insert(id, v);
                            }
                            Err(e) => tracing::debug!(session = id, "frame gather: {e}"),
                        }
                    }
                    gather_step(s, pane, &st);
                },
            );
        }
        for session in untagged {
            let st = state.clone();
            self.frame_tag(pane, session, move |s| {
                st.borrow_mut().left -= 1;
                gather_step(s, pane, &st);
            });
        }
    }

    /// Learn the tag of frame session `session`'s `<iframe>` element: the element
    /// `DOM.getFrameOwner` names in the parent's session, resolved and asked.
    fn frame_tag(&mut self, pane: i32, session: String, then: impl FnOnce(&mut Shell) + 'static) {
        let Some((frame, parent)) = self.pane_by_id(pane).and_then(|p| {
            p.frames
                .iter()
                .find(|f| f.session == session)
                .map(|f| (f.frame.clone(), f.parent.clone()))
        }) else {
            return then(self);
        };
        let params = serde_json::json!({"frameId": frame});
        let p1 = parent.clone();
        self.devtools_call(
            pane,
            parent.as_deref(),
            "DOM.getFrameOwner",
            params,
            move |s, r| {
                let node = match r {
                    Ok(v) => v.get("backendNodeId").and_then(|n| n.as_i64()),
                    Err(e) => {
                        tracing::debug!(session, "DOM.getFrameOwner: {e}");
                        None
                    }
                };
                let Some(node) = node else { return then(s) };
                let params = serde_json::json!({"backendNodeId": node, "objectGroup": GROUP});
                let p2 = p1.clone();
                s.devtools_call(pane, p1.as_deref(), "DOM.resolveNode", params, move |s, r| {
                let object = r
                    .ok()
                    .and_then(|v| v["object"]["objectId"].as_str().map(str::to_string));
                let Some(object) = object else { return then(s) };
                let params = serde_json::json!({
                    "objectId": object, "functionDeclaration": TAG_FN, "returnByValue": true,
                });
                let p3 = p2.clone();
                s.devtools_call(pane, p2.as_deref(), "Runtime.callFunctionOn", params, move |s, r| {
                    match r {
                        Ok(serde_json::Value::String(tag)) if !tag.is_empty() => {
                            if let Some(f) = s
                                .pane_mut(pane)
                                .and_then(|p| p.frames.iter_mut().find(|f| f.session == session))
                            {
                                tracing::debug!(session, tag, "frame tagged");
                                f.owner = Some(tag);
                            }
                        }
                        Ok(v) => tracing::debug!(session, "frame tag: {v}"),
                        Err(e) => tracing::debug!(session, "frame tag: {e}"),
                    }
                    let params = serde_json::json!({"objectGroup": GROUP});
                    s.devtools_call(
                        pane,
                        p3.as_deref(),
                        "Runtime.releaseObjectGroup",
                        params,
                        |_s, _r| {},
                    );
                    then(s);
                });
            });
            },
        );
    }

    /// The session of the frame whose `<iframe>` in session `root`'s document (None: the
    /// page's) has tag `tag`; tags not learnt yet are learnt first.
    fn resolve_tag(
        &mut self,
        pane: i32,
        root: Option<String>,
        tag: String,
        then: impl FnOnce(&mut Shell, Option<String>) + 'static,
    ) {
        let find = {
            let (root, tag) = (root.clone(), tag.clone());
            move |s: &Shell| -> Option<String> {
                s.pane_by_id(pane)?
                    .frames
                    .iter()
                    .rev()
                    .find(|f| f.parent == root && f.owner.as_deref() == Some(tag.as_str()))
                    .map(|f| f.session.clone())
            }
        };
        if let Some(found) = find(self) {
            return then(self, Some(found));
        }
        let children: Vec<(String, bool)> = self
            .pane_by_id(pane)
            .map(|p| {
                p.frames
                    .iter()
                    .filter(|f| f.parent == root)
                    .map(|f| (f.session.clone(), f.owner.is_none()))
                    .collect()
            })
            .unwrap_or_default();
        // The frames not tagged yet, else all of them (one may have a new element).
        let todo: Vec<String> = if children.iter().any(|c| c.1) {
            children.into_iter().filter(|c| c.1).map(|c| c.0).collect()
        } else {
            children.into_iter().map(|c| c.0).collect()
        };
        if todo.is_empty() {
            return then(self, None);
        }
        type Then = Box<dyn FnOnce(&mut Shell, Option<String>)>;
        let left = Rc::new(RefCell::new((todo.len(), Some(Box::new(then) as Then))));
        let find = Rc::new(find);
        for session in todo {
            let (left, find) = (left.clone(), find.clone());
            self.frame_tag(pane, session, move |s| {
                let done = {
                    let mut l = left.borrow_mut();
                    l.0 -= 1;
                    if l.0 == 0 { l.1.take() } else { None }
                };
                if let Some(then) = done {
                    let found = find(s);
                    then(s, found);
                }
            });
        }
    }

    /// Run a page call in the document the keyboard focus is in: `code(false)` goes to
    /// pane `pane`'s page (`session` None) and answers there, or answers `{remote: tag}`
    /// when the focus is in a frame of another site, which is then asked in turn; a frame
    /// answering `{none: true}` (nothing to scroll) passes the call to the document around
    /// it as `code(true)`. `gesture`: with user activation (focusing a field).
    pub(super) fn eval_focused(
        &mut self,
        pane: i32,
        session: Option<String>,
        code: FocusedCode,
        gesture: bool,
        then: FocusedThen,
    ) {
        self.eval_focused_at(pane, session, code, gesture, 0, then);
    }

    fn eval_focused_at(
        &mut self,
        pane: i32,
        session: Option<String>,
        code: FocusedCode,
        gesture: bool,
        depth: u8,
        then: FocusedThen,
    ) {
        let params = evaluate(code(false), gesture);
        let at = session.clone();
        self.devtools_call(
            pane,
            at.as_deref(),
            "Runtime.evaluate",
            params,
            move |s, r| {
                if let Some(tag) = remote_tag(&r).filter(|_| depth < 8) {
                    let root = session.clone();
                    return s.resolve_tag(pane, root, tag, move |s, child| match child {
                        Some(child) => {
                            s.eval_focused_at(pane, Some(child), code, gesture, depth + 1, then)
                        }
                        // A frame without a session of its own (another origin of the same
                        // site shares the renderer, out of the script's reach): around it.
                        None => s.eval_outer(pane, session, code, gesture, depth, then),
                    });
                }
                if is_none(&r)
                    && let Some(frame) = &session
                {
                    let parent = s
                        .pane_by_id(pane)
                        .and_then(|p| p.frames.iter().find(|f| &f.session == frame))
                        .and_then(|f| f.parent.clone());
                    return s.eval_outer(pane, parent, code, gesture, depth + 1, then);
                }
                then(s, session, r)
            },
        );
    }

    /// `code(true)` in session `session` (None: the page's), and on up while frames answer
    /// `{none: true}`.
    fn eval_outer(
        &mut self,
        pane: i32,
        session: Option<String>,
        code: FocusedCode,
        gesture: bool,
        depth: u8,
        then: FocusedThen,
    ) {
        let params = evaluate(code(true), gesture);
        let at = session.clone();
        self.devtools_call(
            pane,
            at.as_deref(),
            "Runtime.evaluate",
            params,
            move |s, r| {
                if is_none(&r)
                    && depth < 16
                    && let Some(frame) = &session
                {
                    let parent = s
                        .pane_by_id(pane)
                        .and_then(|p| p.frames.iter().find(|f| &f.session == frame))
                        .and_then(|f| f.parent.clone());
                    return s.eval_outer(pane, parent, code, gesture, depth + 1, then);
                }
                then(s, session, r)
            },
        );
    }

    /// `frame-focus [next|prev|main]`: move the keyboard focus into the next (previous)
    /// frame on screen, in document order, frames of other sites and nested ones
    /// included; past the last back to the page's own document (`main`: there at once).
    /// The frame is outlined for a moment and the statusbar names its host.
    pub(super) fn cmd_frame_focus(&mut self, which: Option<&str>, count: usize) {
        let forward = match which.unwrap_or("next") {
            "next" => Some(true),
            "prev" => Some(false),
            "main" => None,
            other => {
                return self.error(format!(
                    "frame-focus: Invalid value {other} - expected one of: next, prev, main"
                ));
            }
        };
        let Some(pane) = self.current_id() else {
            return self.error("No tab".into());
        };
        let Some(forward) = forward else {
            return self.frame_focus_main(pane);
        };
        let code = format!("{FRAMES_JS}\n({{frames: __ermine_frames.list()}})");
        self.frame_gather(pane, code.clone(), code, move |s, g| {
            s.frame_focus_go(pane, forward, count, g)
        });
    }

    fn frame_focus_go(&mut self, pane: i32, forward: bool, count: usize, g: Gathered) {
        if self.current_id() != Some(pane) {
            return;
        }
        if let Err(e) = &g.top {
            return self.error(format!("frame-focus: {e}"));
        }
        let visible = focusable(&g.map);
        tracing::debug!(frames = ?g.map.frames, focused = ?g.map.focused, ?visible, "frame-focus");
        if visible.is_empty() {
            return self.error(if g.map.frames.is_empty() {
                "No frames on this page".into()
            } else {
                "No frame on screen".into()
            });
        }
        let Some(i) = cycle(&visible, g.map.focused, forward, count) else {
            return self.frame_focus_main(pane);
        };
        let f = g.map.frames[i].clone();
        let pos = visible.iter().position(|&v| v == i).unwrap_or(0) + 1;
        let code = format!("{FRAMES_JS}\n__ermine_frames.focus({})", f.index);
        let message = format!(
            "Frame {pos}/{}: {}",
            visible.len(),
            if f.host.is_empty() {
                "(no address)"
            } else {
                &f.host
            }
        );
        let root = f.root.clone();
        self.devtools_call(
            pane,
            root.as_deref(),
            "Runtime.evaluate",
            evaluate(code, true),
            move |s, r| match r {
                Ok(serde_json::Value::Bool(true)) => {
                    if let Some(v) = f.visible {
                        s.eval_js_in(
                            pane,
                            &format!(
                                "{FRAMES_JS}\n__ermine_frames.flash({}, {}, {}, {})",
                                v.x, v.y, v.w, v.h
                            ),
                        );
                    }
                    s.info(message);
                }
                Ok(_) => s.error("frame-focus: the frame is gone".into()),
                Err(e) => s.error(format!("frame-focus: {e}")),
            },
        );
    }

    fn frame_focus_main(&mut self, pane: i32) {
        let code = format!("{FRAMES_JS}\n__ermine_frames.focusMain()");
        self.devtools_call(
            pane,
            None,
            "Runtime.evaluate",
            evaluate(code, true),
            |s, r| match r {
                Ok(_) => s.info("Main document focused".into()),
                Err(e) => s.error(format!("frame-focus: {e}")),
            },
        );
    }
}

/// A gathered answer came in: finish once all are in (the page's included).
fn gather_step(s: &mut Shell, pane: i32, st: &Rc<RefCell<Gather>>) {
    let done = {
        let g = st.borrow();
        g.left == 0 && g.top.is_some()
    };
    if done {
        gather_done(s, pane, st);
    }
}

/// Hand what came in to the gather's `then` (once).
fn gather_done(s: &mut Shell, pane: i32, st: &Rc<RefCell<Gather>>) {
    let (then, top, frames, left, at) = {
        let mut g = st.borrow_mut();
        let Some(then) = g.then.take() else { return };
        (
            then,
            g.top.take().unwrap_or_else(|| Err("no answer".into())),
            std::mem::take(&mut g.frames),
            g.left,
            g.at,
        )
    };
    let lists: HashMap<String, FrameList> = frames
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), FrameList::from_json(v.get("frames")?)?)))
        .collect();
    let links: Vec<Link> = s
        .pane_by_id(pane)
        .map(|p| {
            p.frames
                .iter()
                .map(|f| (f.session.clone(), f.parent.clone(), f.owner.clone()))
                .collect()
        })
        .unwrap_or_default();
    let top_list = top
        .as_ref()
        .ok()
        .and_then(|v| v.get("frames"))
        .and_then(FrameList::from_json)
        .unwrap_or_default();
    let map = compose(&top_list, &lists, &links);
    tracing::debug!(
        pane,
        frames = map.frames.len(),
        answered = frames.len(),
        missing = left,
        elapsed = ?at.elapsed(),
        "frames gathered"
    );
    then(s, Gathered { top, frames, map });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn rects() {
        assert_eq!(
            r(0.0, 0.0, 100.0, 50.0).intersect(&r(50.0, 25.0, 100.0, 100.0)),
            Some(r(50.0, 25.0, 50.0, 25.0))
        );
        assert_eq!(
            r(0.0, 0.0, 10.0, 10.0).intersect(&r(10.0, 0.0, 5.0, 5.0)),
            None
        );
        assert!(r(10.0, 10.0, 5.0, 5.0).contains(10.0, 14.9));
        assert!(!r(10.0, 10.0, 5.0, 5.0).contains(15.0, 12.0));
        assert_eq!(
            Rect::from_json(&json!([1, 2.5, 3, 4])),
            Some(r(1.0, 2.5, 3.0, 4.0))
        );
        assert_eq!(Rect::from_json(&json!([1, 2])), None);
    }

    /// The page: a same-origin frame `A` (with a frame of another site `B` in it), a frame
    /// of another site `C` (with a frame `D` of a third site in it), and a hidden frame.
    fn page() -> (FrameList, HashMap<String, FrameList>, Vec<Link>) {
        let top = FrameList::from_json(&json!({
            "frames": [
                {"x": 10, "y": 100, "w": 400, "h": 200, "v": [10, 100, 400, 200], "p": -1, "t": null, "host": "a.test"},
                {"x": 20, "y": 120, "w": 300, "h": 100, "v": [20, 120, 300, 100], "p": 0, "t": "tB", "host": null},
                {"x": 10, "y": 700, "w": 400, "h": 300, "v": [10, 700, 400, 100], "p": -1, "t": "tC", "host": null},
                {"x": 0, "y": 0, "w": 300, "h": 150, "v": null, "p": -1, "t": "tH", "host": null},
            ],
            "focus": 2,
            "host": "page.test",
        }))
        .unwrap();
        let mut lists = HashMap::new();
        lists.insert(
            "SB".to_string(),
            FrameList::from_json(&json!({"frames": [], "focus": -1, "host": "b.test"})).unwrap(),
        );
        lists.insert(
            "SC".to_string(),
            FrameList::from_json(&json!({
                "frames": [{"x": 5, "y": 50, "w": 100, "h": 100, "v": [5, 50, 100, 100], "p": -1, "t": "tD"}],
                "focus": 0,
                "host": "c.test",
            }))
            .unwrap(),
        );
        lists.insert(
            "SD".to_string(),
            FrameList::from_json(&json!({"frames": [], "focus": -1, "host": "d.test"})).unwrap(),
        );
        let links = vec![
            ("SB".to_string(), None, Some("tB".to_string())),
            ("SC".to_string(), None, Some("tC".to_string())),
            (
                "SD".to_string(),
                Some("SC".to_string()),
                Some("tD".to_string()),
            ),
            // Not tagged yet: its frame stays without a session.
            ("SH".to_string(), None, None),
        ];
        (top, lists, links)
    }

    #[test]
    fn composes_the_page_s_frames() {
        let (top, lists, links) = page();
        let map = compose(&top, &lists, &links);
        let hosts: Vec<&str> = map.frames.iter().map(|f| f.host.as_str()).collect();
        assert_eq!(hosts, ["a.test", "b.test", "c.test", "d.test", ""]);
        let sessions: Vec<Option<&str>> = map.frames.iter().map(|f| f.session.as_deref()).collect();
        assert_eq!(sessions, [None, Some("SB"), Some("SC"), Some("SD"), None]);
        // D is at C's offset plus its own; only C's on-screen part of it shows.
        let d = map.by_session("SD").unwrap();
        assert_eq!(d.rect, r(15.0, 750.0, 100.0, 100.0));
        assert_eq!(d.visible, Some(r(15.0, 750.0, 100.0, 50.0)));
        assert_eq!((d.root.as_deref(), d.index), (Some("SC"), 0));
        // The focus is in C, and on in D.
        assert_eq!(map.focused, Some(3));
        assert_eq!(map.focused_session(), Some("SD"));
        assert_eq!(focusable(&map), vec![0, 1, 2, 3]);
        // The focus in C's list counts only while C has it.
        let mut top2 = top.clone();
        top2.focus = Some(0);
        let map = compose(&top2, &lists, &links);
        assert_eq!(map.focused, Some(0));
        assert_eq!(map.focused_session(), None);
    }

    #[test]
    fn small_and_hidden_frames_are_skipped() {
        let top = FrameList::from_json(&json!({
            "frames": [
                {"x": 0, "y": 0, "w": 10, "h": 10, "v": [0, 0, 10, 10], "t": null},
                {"x": 0, "y": 0, "w": 300, "h": 300, "v": null, "t": null},
                {"x": 0, "y": 980, "w": 300, "h": 300, "v": [0, 980, 300, 20], "t": null},
                {"x": 0, "y": 0, "w": 300, "h": 300, "v": [0, 0, 300, 300], "t": null},
            ],
            "focus": -1,
        }))
        .unwrap();
        let map = compose(&top, &HashMap::new(), &[]);
        assert_eq!(focusable(&map), vec![3]);
        assert_eq!(map.focused, None);
    }

    #[test]
    fn cycles_through_the_frames_and_back() {
        let v = [1, 3, 4];
        assert_eq!(cycle(&v, None, true, 1), Some(1));
        assert_eq!(cycle(&v, Some(1), true, 1), Some(3));
        assert_eq!(cycle(&v, Some(4), true, 1), None);
        assert_eq!(cycle(&v, None, true, 3), Some(4));
        assert_eq!(cycle(&v, None, true, 4), None);
        assert_eq!(cycle(&v, None, false, 1), Some(4));
        assert_eq!(cycle(&v, Some(1), false, 1), None);
        // From a frame not on the list (too small, or inside one): the next one after it.
        assert_eq!(cycle(&v, Some(2), true, 1), Some(3));
        assert_eq!(cycle(&v, Some(2), false, 1), Some(1));
        assert_eq!(cycle(&[], None, true, 1), None);
    }

    #[test]
    fn reads_answers() {
        assert_eq!(
            remote_tag(&Ok(json!({"remote": "x.1"}))).as_deref(),
            Some("x.1")
        );
        assert_eq!(remote_tag(&Ok(json!({"remote": ""}))), None);
        assert_eq!(remote_tag(&Ok(json!("window"))), None);
        assert_eq!(remote_tag(&Err("e".into())), None);
        assert!(is_none(&Ok(json!({"none": true}))));
        assert!(!is_none(&Ok(json!("window"))));
        assert!(
            TAG_FN.starts_with("function () {") && TAG_FN.contains("__ermine_frames.tag(this)")
        );
    }
}
