//! The page's frames as the keyboard reaches them: `frame-focus`, the commands that act in
//! the document the focus is in (`eval_focused`), and the map of the frames that hints in
//! frames of other origins are placed by.
//!
//! A document sees into its same-origin frames, not into a frame of another origin: one of
//! another site runs in a renderer of its own behind a DevTools session of the pane
//! (`frames.rs`), one of another origin of the same site (`www.example.com` framing
//! `app.example.com`) in the page's renderer, reached there by its frame id (`world.rs`
//! `Doc`). So each document JavaScript cannot reach from the page (the page, every such
//! frame) describes the frames it can see (`js/frames.js` `list`: document order,
//! viewport rectangles, what is on screen, the frame the focus is in), and the shell
//! composes those lists into one map (`compose`): a frame of another origin is an entry in
//! its parent's list, named by a tag on its `<iframe>` element (in Ermine's world, which
//! the page does not see). The frame behind a tag is learnt once per element, in the
//! document that listed it: its element by reference, `DOM.describeNode` for its frame id
//! (`resolve_tag`, two round trips). Offsets add up from the page down (the frame's content
//! box in its parent's viewport), the part on screen is cut by every frame around it. CSS
//! transforms other than a translation are not followed.
//!
//! The lists are asked for in parallel; once the page's own document answered, the frames
//! get `FRAME_WAIT` more and a frame that has not answered by then is left out (a hung
//! renderer must not hold hints up).
//!
//! `frame-focus` picks its frame from where the focus is, and so does a call in the
//! document the focus is in (`eval_focused`); both read it from the documents' lists. A
//! `frame-focus` sent while another one is still on its way (a gather, then the move:
//! round trips to the frames' renderers, slower while one is busy) would read the focus
//! where it was, and `]f ]f` would land on the first frame twice. So they take turns
//! (`FocusMoves`): a move goes when the one before it is done, a call in the focused
//! document when no move is on its way.

use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

pub(super) const FRAMES_JS: &str = include_str!("../js/frames.js");

/// How long the frames of other sites may take once the page's own document answered.
pub(super) const FRAME_WAIT: Duration = Duration::from_millis(100);

/// The smallest part of a frame on screen (CSS px each way) `frame-focus` stops at:
/// smaller ones are trackers, spacers and hidden widgets.
const MIN_FRAME: f64 = 40.0;

/// DevTools' object group for the frame elements `resolve_tag` asks for.
const GROUP: &str = "ermine-frames";

/// How long a `frame-focus` holds the calls after it up at most: one whose answer never
/// comes (a renderer gone or hung) must not stop them.
const FOCUS_MOVE_WAIT: Duration = Duration::from_secs(1);

/// `frame-focus` commands (`moves`) and the calls in the focused document, in turns: a
/// move goes when no move is on its way, a call too; one that comes meanwhile waits, in
/// order. Turn numbers name the moves (0: a call that moves nothing).
pub(super) struct FocusMoves<T> {
    moving: Option<u64>,
    turns: u64,
    waiting: VecDeque<(bool, T)>,
}

impl<T> Default for FocusMoves<T> {
    fn default() -> Self {
        FocusMoves {
            moving: None,
            turns: 0,
            waiting: VecDeque::new(),
        }
    }
}

impl<T> FocusMoves<T> {
    /// `item` with its turn when it may go now; None: it waits for the move on its way.
    pub fn admit(&mut self, moves: bool, item: T) -> Option<(u64, T)> {
        if self.moving.is_some() {
            self.waiting.push_back((moves, item));
            return None;
        }
        Some((self.begin(moves), item))
    }

    fn begin(&mut self, moves: bool) -> u64 {
        if !moves {
            return 0;
        }
        self.turns += 1;
        self.moving = Some(self.turns);
        self.turns
    }

    /// Move `turn` is done (or gave up); false when it is not the one on its way (its
    /// time ran out before, `FOCUS_MOVE_WAIT`, or it was already done).
    pub fn done(&mut self, turn: u64) -> bool {
        if turn == 0 || self.moving != Some(turn) {
            return false;
        }
        self.moving = None;
        true
    }

    /// The next waiting item that may go now, with its turn.
    pub fn next(&mut self) -> Option<(u64, T)> {
        if self.moving.is_some() {
            return None;
        }
        let (moves, item) = self.waiting.pop_front()?;
        Some((self.begin(moves), item))
    }

    pub fn moving(&self) -> bool {
        self.moving.is_some()
    }
}

/// A turn of `FocusMoves`: gets its turn number (a move ends it with
/// `frame_focus_done`).
pub(super) type FocusCall = Box<dyn FnOnce(&mut Shell, u64)>;

/// The shell's turns (`Shell::focus_moves`), each with its pane.
pub(super) type FocusTurns = FocusMoves<(i32, FocusCall)>;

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
    /// The tag of a frame of another origin (None: same origin).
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

    /// The tags of its frames on screen, and of the one the focus is in: those a gather
    /// learns the documents of.
    fn wanted_tags(&self) -> impl Iterator<Item = &str> {
        self.frames
            .iter()
            .enumerate()
            .filter(|(i, f)| f.visible.is_some() || self.focus == Some(*i))
            .filter_map(|(_, f)| f.tag.as_deref())
    }
}

/// A frame of the page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MapFrame {
    /// The document its element is in.
    pub root: Doc,
    /// Its index in that document's `list`.
    pub index: usize,
    /// Its own document, for a frame of another origin whose document is known.
    pub doc: Option<Doc>,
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
    pub fn by_doc(&self, doc: &Doc) -> Option<&MapFrame> {
        self.frames.iter().find(|f| f.doc.as_ref() == Some(doc))
    }

    /// The document of the frame of another origin the focus is in, if it is in one.
    pub fn focused_doc(&self) -> Option<&Doc> {
        self.focused.and_then(|i| self.frames[i].doc.as_ref())
    }
}

/// Put the lists of the page (`top`) and of the documents of its frames of other origins
/// (`lists`) together; `children` names the document behind each frame tag.
pub(super) fn compose(
    top: &FrameList,
    lists: &HashMap<Doc, FrameList>,
    children: &HashMap<String, Doc>,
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
        &Doc::default(),
        top,
        (0.0, 0.0),
        Some(everything),
        true,
        lists,
        children,
        0,
    );
    map
}

#[allow(clippy::too_many_arguments)]
fn add_list(
    map: &mut FrameMap,
    root: &Doc,
    list: &FrameList,
    (dx, dy): (f64, f64),
    clip: Option<Rect>,
    focus_here: bool,
    lists: &HashMap<Doc, FrameList>,
    children: &HashMap<String, Doc>,
    depth: usize,
) {
    for (i, f) in list.frames.iter().enumerate() {
        let rect = f.rect.shifted(dx, dy);
        let visible = f
            .visible
            .map(|v| v.shifted(dx, dy))
            .and_then(|v| clip.and_then(|c| v.intersect(&c)));
        let doc = f.tag.as_ref().and_then(|t| children.get(t)).cloned();
        let inner = doc.as_ref().and_then(|d| lists.get(d));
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
            root: root.clone(),
            index: i,
            doc: doc.clone(),
            rect,
            visible,
            host,
        });
        if let (Some(d), Some(l)) = (&doc, inner)
            && depth < 16
        {
            add_list(
                map,
                d,
                l,
                (rect.x, rect.y),
                visible,
                focused,
                lists,
                children,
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
    /// The documents of frames of other origins that answered in time.
    pub frames: HashMap<Doc, serde_json::Value>,
    pub map: FrameMap,
}

type GatherThen = Box<dyn FnOnce(&mut Shell, Gathered)>;

struct Gather {
    /// The calls not answered yet.
    left: usize,
    top: Option<Result<serde_json::Value, String>>,
    frames: HashMap<Doc, serde_json::Value>,
    /// The documents asked, and the tags being learnt.
    asked: HashSet<Doc>,
    learning: HashSet<String>,
    /// The call for a frame's document.
    code: String,
    then: Option<GatherThen>,
    timer: bool,
    at: Instant,
}

/// A `{remote: tag}` answer: the focus is in a frame of another origin.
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
/// another origin the focus is in instead of naming it.
pub(super) type FocusedCode = Rc<dyn Fn(bool) -> String>;

/// Gets the answer of `eval_focused` and the document it came from.
pub(super) type FocusedThen = Box<dyn FnOnce(&mut Shell, Doc, Result<serde_json::Value, String>)>;

/// Gets the document behind a frame tag, if it could be learnt.
type TagThen = Box<dyn FnOnce(&mut Shell, Option<Doc>)>;

impl Shell {
    /// Evaluate `top` in pane `pane`'s page and `frame` in the documents of its frames of
    /// other origins, learn the documents behind the frame tags not known yet, and hand
    /// everything to `then` with the composed map (each answer's `frames` key is that
    /// document's `list`). The documents known beforehand (the sessions of frames of other
    /// sites, the frames of other origins in the page's renderer) are asked at once; one
    /// a list names that was not is asked when its tag is learnt.
    pub(super) fn frame_gather(
        &mut self,
        pane: i32,
        top: String,
        frame: String,
        then: impl FnOnce(&mut Shell, Gathered) + 'static,
    ) {
        let docs: Vec<Doc> = match self.pane_by_id(pane) {
            Some(p) => p
                .frames
                .iter()
                .map(|f| Doc::session(&f.session))
                .chain(p.worlds.foreign_frames())
                .collect(),
            None => Vec::new(),
        };
        let state = Rc::new(RefCell::new(Gather {
            left: 1,
            top: None,
            frames: HashMap::new(),
            asked: HashSet::new(),
            learning: HashSet::new(),
            code: frame,
            then: Some(Box::new(then)),
            timer: false,
            at: Instant::now(),
        }));
        let st = state.clone();
        self.world_eval(pane, &Doc::default(), &top, Eval::VALUE, move |s, r| {
            if let Ok(v) = &r {
                gather_tags(s, pane, &st, &Doc::default(), v);
            }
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
        });
        for doc in docs {
            gather_ask(self, pane, &state, doc);
        }
    }

    /// The document behind tag `tag` of a frame `listed_by` listed: learnt once per
    /// element there (its element by reference, then its frame id).
    fn resolve_tag(&mut self, pane: i32, listed_by: Doc, tag: String, then: TagThen) {
        let known = self
            .pane_by_id(pane)
            .and_then(|p| p.worlds.tag(&tag))
            .map(|(frame, by)| (frame.clone(), by.session.clone()));
        if let Some((frame, session)) = known {
            let doc = self.doc_of_frame(pane, session.as_deref(), &frame);
            return then(self, Some(doc));
        }
        let at = Instant::now();
        let code = format!(
            "{FRAMES_JS}\n__ermine_frames.owner({})",
            serde_json::Value::from(tag.as_str())
        );
        let doc = listed_by.clone();
        self.world_eval(pane, &doc, &code, Eval::reference(GROUP), move |s, r| {
            let object = r
                .ok()
                .and_then(|v| v["objectId"].as_str().map(str::to_string));
            let Some(object) = object else {
                tracing::debug!(tag, "frame tag: no element");
                return then(s, None);
            };
            let session = listed_by.session.clone();
            let params = serde_json::json!({"objectId": object});
            let to = session.clone();
            s.devtools_call(
                pane,
                to.as_deref(),
                "DOM.describeNode",
                params,
                move |s, r| {
                    let frame = r
                        .ok()
                        .and_then(|v| v["node"]["frameId"].as_str().map(str::to_string));
                    let params = serde_json::json!({"objectGroup": GROUP});
                    s.devtools_call(
                        pane,
                        session.as_deref(),
                        "Runtime.releaseObjectGroup",
                        params,
                        |_s, _r| {},
                    );
                    let Some(frame) = frame else {
                        tracing::debug!(tag, "frame tag: no frame id");
                        return then(s, None);
                    };
                    if let Some(p) = s.pane_mut(pane) {
                        p.worlds.set_tag(&tag, &frame, &listed_by);
                    }
                    let doc = s.doc_of_frame(pane, session.as_deref(), &frame);
                    tracing::debug!(tag, frame, ?doc, elapsed = ?at.elapsed(), "frame tagged");
                    then(s, Some(doc));
                },
            );
        });
    }

    /// Run a page call in the document the keyboard focus is in: `code(false)` goes to
    /// `doc` (the page's to start with) and answers there, or answers `{remote: tag}`
    /// when the focus is in a frame of another origin, which is then asked in turn; a frame
    /// answering `{none: true}` (nothing to scroll) passes the call to the document around
    /// it as `code(true)`. `gesture`: with user activation (focusing a field). Waits for a
    /// `frame-focus` on its way (`FocusMoves`).
    pub(super) fn eval_focused(
        &mut self,
        pane: i32,
        doc: Doc,
        code: FocusedCode,
        gesture: bool,
        then: FocusedThen,
    ) {
        self.after_frame_focus(
            pane,
            false,
            Box::new(move |s, _| s.eval_focused_at(pane, doc, code, gesture, 0, then)),
        );
    }

    /// Whether a `frame-focus` is moving the focus (a call that reads it must wait).
    pub(super) fn frame_focus_moving(&self) -> bool {
        self.focus_moves.moving()
    }

    /// Run `call` in pane `pane` once no `frame-focus` is on its way (at once when none
    /// is); `moves`: it is one, and ends its turn with `frame_focus_done`.
    pub(super) fn after_frame_focus(&mut self, pane: i32, moves: bool, call: FocusCall) {
        if let Some((turn, (_, call))) = self.focus_moves.admit(moves, (pane, call)) {
            self.focus_turn(turn, call);
        }
    }

    fn focus_turn(&mut self, turn: u64, call: FocusCall) {
        if turn > 0 {
            self.call_after(FOCUS_MOVE_WAIT, move |s| s.frame_focus_done(turn));
        }
        call(self, turn);
    }

    /// `frame-focus` turn `turn` moved the focus, or gave up: the calls that waited for it
    /// go, up to the next move.
    fn frame_focus_done(&mut self, turn: u64) {
        if !self.focus_moves.done(turn) {
            return;
        }
        while let Some((turn, (pane, call))) = self.focus_moves.next() {
            self.with_browser_window(Some(pane), |s| s.focus_turn(turn, call));
        }
    }

    fn eval_focused_at(
        &mut self,
        pane: i32,
        doc: Doc,
        code: FocusedCode,
        gesture: bool,
        depth: u8,
        then: FocusedThen,
    ) {
        let how = if gesture {
            Eval::VALUE.gesture()
        } else {
            Eval::VALUE
        };
        let at = doc.clone();
        self.world_eval(pane, &at, &code(false), how, move |s, r| {
            if let Some(tag) = remote_tag(&r).filter(|_| depth < 8) {
                let root = doc.clone();
                return s.resolve_tag(
                    pane,
                    root,
                    tag,
                    Box::new(move |s, child| match child {
                        Some(child) => {
                            s.eval_focused_at(pane, child, code, gesture, depth + 1, then)
                        }
                        // A frame whose document is out of reach: around it.
                        None => s.eval_outer(pane, doc, code, gesture, depth, then),
                    }),
                );
            }
            if is_none(&r) && !doc.is_top() {
                let parent = s.parent_doc(pane, &doc);
                return s.eval_outer(pane, parent, code, gesture, depth + 1, then);
            }
            then(s, doc, r)
        });
    }

    /// `code(true)` in `doc`, and on up while frames answer `{none: true}`.
    fn eval_outer(
        &mut self,
        pane: i32,
        doc: Doc,
        code: FocusedCode,
        gesture: bool,
        depth: u8,
        then: FocusedThen,
    ) {
        let how = if gesture {
            Eval::VALUE.gesture()
        } else {
            Eval::VALUE
        };
        let at = doc.clone();
        self.world_eval(pane, &at, &code(true), how, move |s, r| {
            if is_none(&r) && depth < 16 && !doc.is_top() {
                let parent = s.parent_doc(pane, &doc);
                return s.eval_outer(pane, parent, code, gesture, depth + 1, then);
            }
            then(s, doc, r)
        });
    }

    /// `frame-focus [next|prev|main]`: move the keyboard focus into the next (previous)
    /// frame on screen, in document order, frames of other origins and nested ones
    /// included; past the last back to the page's own document (`main`: there at once).
    /// The frame is outlined for a moment and the statusbar names its host. One sent
    /// while another is on its way goes when that one is done (`FocusMoves`).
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
        self.after_frame_focus(
            pane,
            true,
            Box::new(move |s, turn| {
                let Some(forward) = forward else {
                    return s.frame_focus_main(pane, turn);
                };
                let code = format!("{FRAMES_JS}\n({{frames: __ermine_frames.list()}})");
                s.frame_gather(pane, code.clone(), code, move |s, g| {
                    s.frame_focus_go(pane, forward, count, g, turn)
                });
            }),
        );
    }

    fn frame_focus_go(&mut self, pane: i32, forward: bool, count: usize, g: Gathered, turn: u64) {
        if self.current_id() != Some(pane) {
            return self.frame_focus_done(turn);
        }
        if let Err(e) = &g.top {
            self.error(format!("frame-focus: {e}"));
            return self.frame_focus_done(turn);
        }
        let visible = focusable(&g.map);
        tracing::debug!(frames = ?g.map.frames, focused = ?g.map.focused, ?visible, "frame-focus");
        if visible.is_empty() {
            self.error(if g.map.frames.is_empty() {
                "No frames on this page".into()
            } else {
                "No frame on screen".into()
            });
            return self.frame_focus_done(turn);
        }
        let Some(i) = cycle(&visible, g.map.focused, forward, count) else {
            return self.frame_focus_main(pane, turn);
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
        self.world_eval(pane, &root, &code, Eval::VALUE.gesture(), move |s, r| {
            match r {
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
            }
            s.frame_focus_done(turn);
        });
    }

    fn frame_focus_main(&mut self, pane: i32, turn: u64) {
        let code = format!("{FRAMES_JS}\n__ermine_frames.focusMain()");
        self.world_eval(
            pane,
            &Doc::default(),
            &code,
            Eval::VALUE.gesture(),
            move |s, r| {
                match r {
                    Ok(_) => s.info("Main document focused".into()),
                    Err(e) => s.error(format!("frame-focus: {e}")),
                }
                s.frame_focus_done(turn);
            },
        );
    }
}

/// Ask document `doc` of a gather for its frames (once).
fn gather_ask(s: &mut Shell, pane: i32, st: &Rc<RefCell<Gather>>, doc: Doc) {
    let code = {
        let mut g = st.borrow_mut();
        if g.then.is_none() || !g.asked.insert(doc.clone()) {
            return;
        }
        g.left += 1;
        g.code.clone()
    };
    let st = st.clone();
    let at = doc.clone();
    s.world_eval(pane, &at, &code, Eval::VALUE, move |s, r| {
        match r {
            Ok(v) => {
                gather_tags(s, pane, &st, &doc, &v);
                st.borrow_mut().frames.insert(doc, v);
            }
            Err(e) => tracing::debug!(?doc, "frame gather: {e}"),
        }
        st.borrow_mut().left -= 1;
        gather_step(s, pane, &st);
    });
}

/// Learn the documents behind the tags `doc`'s answer lists that are not known yet, and
/// ask those not asked yet.
fn gather_tags(
    s: &mut Shell,
    pane: i32,
    st: &Rc<RefCell<Gather>>,
    doc: &Doc,
    answer: &serde_json::Value,
) {
    let Some(list) = answer.get("frames").and_then(FrameList::from_json) else {
        return;
    };
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for tag in list.wanted_tags() {
        match s.pane_by_id(pane).and_then(|p| p.worlds.tag(tag)) {
            Some((frame, by)) => known.push((frame.clone(), by.session.clone())),
            None => unknown.push(tag.to_string()),
        }
    }
    for (frame, session) in known {
        let child = s.doc_of_frame(pane, session.as_deref(), &frame);
        gather_ask(s, pane, st, child);
    }
    let tags: Vec<String> = {
        let mut g = st.borrow_mut();
        unknown
            .into_iter()
            .filter(|t| g.learning.insert(t.clone()))
            .collect()
    };
    for tag in tags {
        st.borrow_mut().left += 1;
        let st = st.clone();
        s.resolve_tag(
            pane,
            doc.clone(),
            tag,
            Box::new(move |s, child| {
                if let Some(child) = child {
                    gather_ask(s, pane, &st, child);
                }
                st.borrow_mut().left -= 1;
                gather_step(s, pane, &st);
            }),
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
    let lists: HashMap<Doc, FrameList> = frames
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), FrameList::from_json(v.get("frames")?)?)))
        .collect();
    let top_list = top
        .as_ref()
        .ok()
        .and_then(|v| v.get("frames"))
        .and_then(FrameList::from_json)
        .unwrap_or_default();
    let tags: Vec<String> = std::iter::once(&top_list)
        .chain(lists.values())
        .flat_map(|l| l.frames.iter().filter_map(|f| f.tag.clone()))
        .collect();
    let children: HashMap<String, Doc> = tags
        .into_iter()
        .filter_map(|t| {
            let (frame, by) = s.pane_by_id(pane)?.worlds.tag(&t)?.clone();
            Some((t, s.doc_of_frame(pane, by.session.as_deref(), &frame)))
        })
        .collect();
    let map = compose(&top_list, &lists, &children);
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

    fn local(frame: &str) -> Doc {
        Doc {
            session: None,
            frame: Some(frame.to_string()),
        }
    }

    /// The page: a same-origin frame `A` (with a frame of another site `B` in it), a frame
    /// of another site `C` (with a frame `D` of a third site in it), a frame of another
    /// origin of the page's site `E` (in the page's renderer, with a frame `G` of another
    /// site in it), and a hidden frame.
    fn page() -> (FrameList, HashMap<Doc, FrameList>, HashMap<String, Doc>) {
        let top = FrameList::from_json(&json!({
            "frames": [
                {"x": 10, "y": 100, "w": 400, "h": 200, "v": [10, 100, 400, 200], "p": -1, "t": null, "host": "a.test"},
                {"x": 20, "y": 120, "w": 300, "h": 100, "v": [20, 120, 300, 100], "p": 0, "t": "tB", "host": null},
                {"x": 10, "y": 700, "w": 400, "h": 300, "v": [10, 700, 400, 100], "p": -1, "t": "tC", "host": null},
                {"x": 0, "y": 0, "w": 300, "h": 150, "v": null, "p": -1, "t": "tH", "host": null},
                {"x": 500, "y": 100, "w": 200, "h": 200, "v": [500, 100, 200, 200], "p": -1, "t": "tE", "host": null},
            ],
            "focus": 2,
            "host": "page.test",
        }))
        .unwrap();
        let mut lists = HashMap::new();
        lists.insert(
            Doc::session("SB"),
            FrameList::from_json(&json!({"frames": [], "focus": -1, "host": "b.test"})).unwrap(),
        );
        lists.insert(
            Doc::session("SC"),
            FrameList::from_json(&json!({
                "frames": [{"x": 5, "y": 50, "w": 100, "h": 100, "v": [5, 50, 100, 100], "p": -1, "t": "tD"}],
                "focus": 0,
                "host": "c.test",
            }))
            .unwrap(),
        );
        lists.insert(
            Doc::session("SD"),
            FrameList::from_json(&json!({"frames": [], "focus": -1, "host": "d.test"})).unwrap(),
        );
        lists.insert(
            local("E"),
            FrameList::from_json(&json!({
                "frames": [{"x": 10, "y": 10, "w": 50, "h": 50, "v": [10, 10, 50, 50], "p": -1, "t": "tG"}],
                "focus": -1,
                "host": "e.page.test",
            }))
            .unwrap(),
        );
        lists.insert(
            Doc::session("SG"),
            FrameList::from_json(&json!({"frames": [], "focus": -1, "host": "g.test"})).unwrap(),
        );
        // tH is not known: its frame stays without a document.
        let children: HashMap<String, Doc> = [
            ("tB", Doc::session("SB")),
            ("tC", Doc::session("SC")),
            ("tD", Doc::session("SD")),
            ("tE", local("E")),
            ("tG", Doc::session("SG")),
        ]
        .into_iter()
        .map(|(t, d)| (t.to_string(), d))
        .collect();
        (top, lists, children)
    }

    #[test]
    fn composes_the_page_s_frames() {
        let (top, lists, children) = page();
        let map = compose(&top, &lists, &children);
        let hosts: Vec<&str> = map.frames.iter().map(|f| f.host.as_str()).collect();
        assert_eq!(
            hosts,
            [
                "a.test",
                "b.test",
                "c.test",
                "d.test",
                "",
                "e.page.test",
                "g.test"
            ]
        );
        let docs: Vec<Option<Doc>> = map.frames.iter().map(|f| f.doc.clone()).collect();
        assert_eq!(
            docs,
            [
                None,
                Some(Doc::session("SB")),
                Some(Doc::session("SC")),
                Some(Doc::session("SD")),
                None,
                Some(local("E")),
                Some(Doc::session("SG")),
            ]
        );
        // D is at C's offset plus its own; only C's on-screen part of it shows.
        let d = map.by_doc(&Doc::session("SD")).unwrap();
        assert_eq!(d.rect, r(15.0, 750.0, 100.0, 100.0));
        assert_eq!(d.visible, Some(r(15.0, 750.0, 100.0, 50.0)));
        assert_eq!((&d.root, d.index), (&Doc::session("SC"), 0));
        // G, in the frame of the same site, at E's offset; listed by E's document.
        let g = map.by_doc(&Doc::session("SG")).unwrap();
        assert_eq!(g.rect, r(510.0, 110.0, 50.0, 50.0));
        assert_eq!(g.root, local("E"));
        // The focus is in C, and on in D.
        assert_eq!(map.focused, Some(3));
        assert_eq!(map.focused_doc(), Some(&Doc::session("SD")));
        assert_eq!(focusable(&map), vec![0, 1, 2, 3, 5, 6]);
        // The focus in C's list counts only while C has it.
        let mut top2 = top.clone();
        top2.focus = Some(0);
        let map = compose(&top2, &lists, &children);
        assert_eq!(map.focused, Some(0));
        assert_eq!(map.focused_doc(), None);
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
        let map = compose(&top, &HashMap::new(), &HashMap::new());
        assert_eq!(focusable(&map), vec![3]);
        assert_eq!(map.focused, None);
    }

    #[test]
    fn learns_the_tags_on_screen_and_in_focus() {
        let list = FrameList::from_json(&json!({
            "frames": [
                {"x": 0, "y": 0, "w": 10, "h": 10, "v": [0, 0, 10, 10], "t": "a"},
                {"x": 0, "y": 0, "w": 10, "h": 10, "v": null, "t": "hidden"},
                {"x": 0, "y": 0, "w": 10, "h": 10, "v": null, "t": "focused"},
                {"x": 0, "y": 0, "w": 10, "h": 10, "v": [0, 0, 10, 10], "t": null, "host": "same"},
            ],
            "focus": 2,
        }))
        .unwrap();
        assert_eq!(list.wanted_tags().collect::<Vec<_>>(), ["a", "focused"]);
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
    fn frame_focus_takes_turns() {
        let mut q = FocusMoves::default();
        // Nothing on its way: a call in the focused document goes at once.
        assert_eq!(q.admit(false, "j"), Some((0, "j")));
        assert!(!q.moving());
        // `]f ]f gI`: the second move and the gI wait for the first move.
        assert_eq!(q.admit(true, "]f 1"), Some((1, "]f 1")));
        assert_eq!(q.admit(true, "]f 2"), None);
        assert_eq!(q.admit(false, "gI"), None);
        assert_eq!(q.next(), None);
        // An old turn (its time ran out, then it answered) changes nothing.
        assert!(!q.done(0));
        assert!(q.done(1));
        assert!(!q.done(1));
        assert_eq!(q.next(), Some((2, "]f 2")));
        assert_eq!(q.next(), None);
        assert!(q.done(2));
        assert_eq!(q.next(), Some((0, "gI")));
        assert_eq!(q.next(), None);
        assert!(!q.moving());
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
    }
}
