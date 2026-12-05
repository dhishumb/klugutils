//! Hints in the shell: `:hint` / `:hint-follow`, label drawing through the page script,
//! and the actions a fired hint performs. The decisions (labels, filtering, auto-follow)
//! live in `ermine_core::hints`; this file turns its effects into page calls, tabs,
//! clipboard writes and commands.

use super::*;
use ermine_core::hints::{
    AutoFollow, HintContext, HintEffect, HintElem, HintMode, HintSession, HintSettings, HintTarget,
    WordHinter,
};
use ermine_core::themes;
use framemap::{FRAMES_JS, FocusedCode, FrameMap, Gathered, Rect};

/// The page-side script (`__ermine_hints`), prepended to every call so a fresh page gets
/// it installed; its own guard makes that idempotent.
pub(super) const HINTS_JS: &str = include_str!("../js/hints.js");

/// DevTools `Input.dispatchMouseEvent` modifier bits.
pub(super) const MOD_CTRL: u32 = 2;
pub(super) const MOD_META: u32 = 4;
pub(super) const MOD_SHIFT: u32 = 8;

/// The modifier that makes a link click open a background tab (Chromium's rule: Cmd on
/// macOS, Ctrl elsewhere); with Shift the tab opens in the foreground.
pub(super) const MOD_NEW_TAB: u32 = if cfg!(target_os = "macos") {
    MOD_META
} else {
    MOD_CTRL
};

/// A mouse button for `Shell::synth_mouse`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Left,
    Right,
}

/// Where a hinted element is at click time (`__ermine_hints.prepare`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClickPoint {
    pub(super) x: f64,
    pub(super) y: f64,
    /// The element itself (or a descendant) is the topmost element at the point.
    pub(super) hit: bool,
}

/// A running hint session, bound to the tab it was started in.
pub struct Hinting {
    pub session: HintSession,
    pub tab: i32,
    /// The page's name for this session (`find`'s `sess`): a `stop` sent after a click
    /// leaves the labels of a session started since alone.
    seq: u32,
    /// Each label as the page shows it (text as drawn, matched bytes, visible), so
    /// `hint_draw` sends only what changed.
    drawn: Vec<(String, usize, bool)>,
    /// Leaving hint mode leaves the labels up: a followed hint removes them after its
    /// click (`HintEffect::Leave` followed by `Fire`).
    keep_labels: bool,
    /// Label changes not pushed yet (`hint_flush`).
    dirty: bool,
}

/// Ermine's built-in hint group: elements that own text (`hint text caret`, `;c`).
const TEXT_GROUP: &str = "text";

/// Numbers for `Hinting::seq`.
static HINT_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The labels of a followed hint, still drawn: browser id and `Hinting::seq`.
type LabelsUp = Option<(i32, u32)>;

/// A hinted element in a frame of another origin: that frame's document and the element's
/// id in that document's table.
pub(super) type InFrame = Option<(Doc, u32)>;

/// Which hints of the last session are in frames of other origins (`Shell::hint_frames`;
/// kept after the session, which a followed hint has left before it fires): ids from
/// `top` on, in pane `tab`.
#[derive(Default)]
pub struct HintFrames {
    tab: i32,
    top: u32,
    remote: Vec<(Doc, u32)>,
}

impl HintFrames {
    fn get(&self, tab: i32, id: u32) -> InFrame {
        if tab != self.tab || id < self.top {
            return None;
        }
        self.remote.get((id - self.top) as usize).cloned()
    }
}

/// The hintable elements of one frame of another origin: ids in its document's table, and
/// where each label goes in the page's viewport.
#[derive(Debug, PartialEq)]
struct FramePart {
    doc: Doc,
    elems: Vec<HintElem>,
    places: Vec<(f64, f64)>,
}

/// The parts of the frames of other origins on screen that answered (`map` order), with
/// the elements on screen: inside the frame's own viewport (the frame checked) and in the
/// part of it the page shows. A label sits at its element's corner, or at the frame's
/// edge when the element starts outside.
fn frame_parts(map: &FrameMap, answers: &HashMap<Doc, serde_json::Value>) -> Vec<FramePart> {
    let mut parts = Vec::new();
    for f in &map.frames {
        let (Some(doc), Some(clip)) = (&f.doc, f.visible) else {
            continue;
        };
        let Some(hints) = answers.get(doc).and_then(|a| a.get("hints")) else {
            continue;
        };
        let elems = elems_from_find(hints.get("items").unwrap_or(&serde_json::Value::Null));
        let rects = hints.get("rects").and_then(|r| r.as_array());
        let mut part = FramePart {
            doc: doc.clone(),
            elems: Vec::new(),
            places: Vec::new(),
        };
        for (elem, rect) in elems.into_iter().zip(rects.into_iter().flatten()) {
            let Some(r) = Rect::from_json(rect).map(|r| r.shifted(f.rect.x, f.rect.y)) else {
                continue;
            };
            if clip.intersect(&r).is_none() && !clip.contains(r.x, r.y) {
                continue;
            }
            part.places.push((r.x.max(clip.x), r.y.max(clip.y)));
            part.elems.push(elem);
        }
        if !part.elems.is_empty() {
            parts.push(part);
        }
    }
    parts
}

/// `merge_parts`' answer: the elements, the frame and id of each one from `top` on, and
/// where their labels go.
type Merged = (Vec<HintElem>, Vec<(Doc, u32)>, Vec<(f64, f64)>);

/// The session's elements: the page's (ids 0..`top`, the page's table) and the frames'
/// (ids from `top` on, `remote[id - top]` naming each one's frame and id there, its label
/// at `places[id - top]`). `first`: the frame of another origin whose elements go first
/// (`gi` with the focus in it).
fn merge_parts(mut top: Vec<HintElem>, parts: Vec<FramePart>, first: Option<&Doc>) -> Merged {
    let mut next = top.len() as u32;
    let mut remote = Vec::new();
    let mut places = Vec::new();
    let mut ahead = Vec::new();
    let mut behind = Vec::new();
    for part in parts {
        let list = if first == Some(&part.doc) {
            &mut ahead
        } else {
            &mut behind
        };
        for (mut elem, place) in part.elems.into_iter().zip(part.places) {
            remote.push((part.doc.clone(), elem.id));
            places.push(place);
            elem.id = next;
            next += 1;
            list.push(elem);
        }
    }
    let mut elems = ahead;
    elems.append(&mut top);
    elems.append(&mut behind);
    (elems, remote, places)
}

impl Shell {
    /// `:hint [--rapid] [--first] [--mode m] [--add-history] [group] [target] [args...]`.
    pub(super) fn cmd_hint(&mut self, args: &ermine_core::command::ParsedArgs) {
        let group = args.pos(0).unwrap_or("all").to_string();
        let target_name = args.pos(1).unwrap_or("normal");
        let Some(target) = HintTarget::parse(target_name) else {
            return self.error(format!(
                "hint: Invalid value {target_name} - expected one of: {}",
                HintTarget::ALL
                    .iter()
                    .map(|t| t.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        let extra: Vec<String> = args.rest(2).to_vec();
        if !extra.is_empty() && !target.takes_args() {
            return self.error(format!(
                "Arguments are only allowed with target userscript/spawn/run/fill (got {})",
                extra.join(" ")
            ));
        }
        if target.takes_args()
            && extra.is_empty()
            && !matches!(target, HintTarget::Fill | HintTarget::Run)
        {
            return self.error(format!(
                "'args' argument needs a value for target {target_name}"
            ));
        }
        let rapid = args.flag("rapid");
        if rapid && !target.allows_rapid(self.core.config.get_bool("tabs.background")) {
            return self.error(format!(
                "Rapid hinting makes no sense with target {target_name}!"
            ));
        }
        let mut settings = self.hint_settings();
        if let Some(mode) = args.value("mode") {
            match HintMode::parse(mode) {
                Some(m) => settings.mode = m,
                None => {
                    return self.error(format!(
                        "hint: Invalid value {mode} - expected one of: number, letter, word"
                    ));
                }
            }
        }
        if self.core.modeman.mode == KeyMode::Hint {
            let _ = self.core.modeman.leave(KeyMode::Hint, "re-hinting", true);
            self.process_mode_events();
        }
        let url = self.state.url.clone();
        let (selector, rule) = match self.hint_group(&group, &url) {
            Ok(found) => found,
            Err(e) => return self.error(e),
        };
        let ctx = HintContext {
            target,
            rapid,
            first: args.flag("first"),
            // Nothing a private tab shows goes into the history.
            add_history: args.flag("add-history") && self.cur_private().is_none(),
            args: extra,
            baseurl: url,
        };
        let Some(tab) = self.current_id() else {
            return self.error("No tab to hint in".into());
        };
        // The page keeps the elements; the answer carries only what the labels need: the
        // count, the texts for number mode's filter (and `full-match`, which compares them),
        // every element's description for word hints.
        let detail = match settings.mode {
            HintMode::Word => 2,
            HintMode::Number => 1,
            HintMode::Letter if settings.auto_follow == AutoFollow::FullMatch => 1,
            HintMode::Letter => 0,
        };
        let seq = HINT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let selector = js_string(&selector);
        if !self.has_foreign_frames(tab) {
            let code = format!(
                "{HINTS_JS}\n__ermine_hints.find({selector}, true, {rule}, {detail}, {seq})"
            );
            return self.eval_js_result(&code, move |s, result| match result {
                Ok(value) => s.hint_start(tab, seq, ctx, settings, value),
                Err(e) => s.error(format!("hint: {e}")),
            });
        }
        // Frames of other sites: each finds its own elements and answers where they are;
        // the page draws all the labels (`framemap` for the frames' places).
        let first = ctx.first;
        let call = |opts: &str| {
            format!(
                "{HINTS_JS}\n{FRAMES_JS}\n({{hints: __ermine_hints.find({selector}, true, {rule}, \
                 {detail}, {seq}, {{focusFirst: {first}{opts}}}), frames: __ermine_frames.list()}})"
            )
        };
        let (top, frame) = (call(""), call(", rects: true"));
        self.frame_gather(tab, top, frame, move |s, g| {
            s.hint_start_frames(tab, seq, ctx, settings, g)
        });
    }

    /// Hint group `group`'s selector for `url` (`hints.selectors`, `[[pattern]]` aware) and
    /// the page script's `extra` rule as JavaScript (`find`): `true` for the `all` group at
    /// its default, `"text"` for Ermine's own `text` group, else `false`. Link navigation
    /// (`linknav.rs`) asks for `all`, so it steps through what `f` labels.
    pub(super) fn hint_group(
        &self,
        group: &str,
        url: &str,
    ) -> Result<(String, &'static str), String> {
        let selectors = match self.core.config.get_for("hints.selectors", Some(url)) {
            Value::Dict(d) => d.into_iter().find(|(k, _)| *k == group).map(|(_, v)| v),
            _ => None,
        };
        // Ermine's `text` group (blocks of text, for the caret target) when
        // `hints.selectors` has no group of that name: no selector, the page finds the
        // elements that own text.
        let selectors = match selectors {
            None if group == TEXT_GROUP => Some(Value::Str(String::new())),
            other => other,
        };
        let Some(selectors) = selectors else {
            return Err(format!("No hint group {group}!"));
        };
        // The `all` group at its default also gets elements that only have a pointer
        // cursor (click handlers on divs), as vimium finds them; a user's own `all` list is
        // taken as is.
        let rule = if group == "all" && is_default_all_group(&selectors) {
            "true"
        } else if group == TEXT_GROUP && selectors == Value::Str(String::new()) {
            "\"text\""
        } else {
            "false"
        };
        let selector = match selectors {
            Value::List(l) => l
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
                .join(", "),
            Value::Str(s) => s,
            _ => return Err(format!("Hint group {group} has no selectors")),
        };
        Ok((selector, rule))
    }

    /// `hint_start` for a page with frames of other sites: the page's elements, then the
    /// frames' (`frame_parts`); their labels are placed in the page's table (`addRemote`)
    /// before the first draw.
    fn hint_start_frames(
        &mut self,
        tab: i32,
        seq: u32,
        ctx: HintContext,
        settings: HintSettings,
        g: Gathered,
    ) {
        if self.current_id() != Some(tab) {
            tracing::debug!("hint: tab changed while finding elements");
            return;
        }
        let hints = match &g.top {
            Ok(v) => v.get("hints").cloned().unwrap_or_default(),
            Err(e) => return self.error(format!("hint: {e}")),
        };
        if let Some(e) = hints.get("error").and_then(|e| e.as_str()) {
            return self.error(format!("hint: {e}"));
        }
        let top = elems_from_find(hints.get("items").unwrap_or(&serde_json::Value::Null));
        let top_count = top.len() as u32;
        let parts = frame_parts(&g.map, &g.frames);
        let first = ctx.first.then(|| g.map.focused_doc()).flatten();
        let (elems, remote, places) = merge_parts(top, parts, first);
        tracing::debug!(
            page = top_count,
            frames = remote.len(),
            "hint elements in frames of other sites"
        );
        if !places.is_empty() {
            let places: Vec<[f64; 2]> = places.iter().map(|&(x, y)| [x, y]).collect();
            let places = serde_json::to_string(&places).unwrap_or_default();
            self.eval_js_in(
                tab,
                &format!(
                    "window.__ermine_hints && __ermine_hints.addRemote({top_count}, {places})"
                ),
            );
        }
        self.hint_frames = HintFrames {
            tab,
            top: top_count,
            remote,
        };
        self.hint_begin(tab, seq, ctx, settings, elems);
    }

    /// `focus-input` (`gI`): focus the text field of the topmost open dialog, popover, menu
    /// or dropdown (else the page's first) and enter insert mode. `gi` takes the page's
    /// first field, which is rarely the search box of a dropdown that just opened.
    ///
    /// In the document the keyboard focus is in: a frame's (`frame-focus`, a click), of
    /// another site too (`eval_focused`), else the page's. A frame without a field passes
    /// on to the page's documents, and those to the frames of other sites on screen, in
    /// order. After a `frame-focus` on its way (`eval_focused` waits for it).
    pub(super) fn cmd_focus_input(&mut self) {
        let Some(pane) = self.current_id() else {
            return self.error("No text field found".into());
        };
        if !self.has_foreign_frames(pane) && !self.frame_focus_moving() {
            let code = format!("{HINTS_JS}\n__ermine_hints.focusInput()");
            return self.eval_js_result_in(pane, &code, |s, result| s.focus_input_done(result));
        }
        let code: FocusedCode =
            Rc::new(|outer| format!("{HINTS_JS}\n__ermine_hints.focusInput({})", !outer));
        self.eval_focused(
            pane,
            Doc::default(),
            code,
            true,
            Box::new(move |s, at, r| match r {
                Ok(serde_json::Value::Null) if at.is_top() => s.focus_input_frames(pane, None),
                Ok(serde_json::Value::Null) => {
                    let code = format!("{HINTS_JS}\n__ermine_hints.focusInput(false)");
                    let top = Doc::default();
                    s.world_eval(
                        pane,
                        &top,
                        &code,
                        Eval::VALUE.gesture(),
                        move |s, r| match r {
                            Ok(serde_json::Value::Null) => s.focus_input_frames(pane, Some(at)),
                            r => s.focus_input_done(r),
                        },
                    );
                }
                r => s.focus_input_done(r),
            }),
        );
    }

    /// `focus-input` found no field in the page's documents (nor in frame `tried`): the
    /// frames of other origins on screen, one after the other.
    fn focus_input_frames(&mut self, pane: i32, tried: Option<Doc>) {
        let code = format!("{FRAMES_JS}\n({{frames: __ermine_frames.list()}})");
        self.frame_gather(pane, code.clone(), code, move |s, g| {
            let docs: VecDeque<Doc> = g
                .map
                .frames
                .iter()
                .filter(|f| f.visible.is_some())
                .filter_map(|f| f.doc.clone())
                .filter(|f| Some(f) != tried.as_ref())
                .collect();
            s.focus_input_next(pane, docs);
        });
    }

    fn focus_input_next(&mut self, pane: i32, mut docs: VecDeque<Doc>) {
        let Some(doc) = docs.pop_front() else {
            return self.error("No text field found".into());
        };
        let code = format!("{HINTS_JS}\n__ermine_hints.focusInput(false)");
        self.world_eval(
            pane,
            &doc,
            &code,
            Eval::VALUE.gesture(),
            move |s, r| match r {
                Ok(serde_json::Value::String(_)) => s.focus_input_done(r),
                _ => s.focus_input_next(pane, docs),
            },
        );
    }

    fn focus_input_done(&mut self, result: Result<serde_json::Value, String>) {
        match result {
            Ok(serde_json::Value::String(what)) => {
                tracing::debug!("focus-input: {what}");
                self.core
                    .modeman
                    .enter(KeyMode::Insert, "focus-input", false);
                self.process_mode_events();
            }
            Ok(_) => self.error("No text field found".into()),
            Err(e) => self.error(format!("focus-input: {e}")),
        }
    }

    /// `:hint-follow [--select] [keystring]`.
    pub(super) fn cmd_hint_follow(&mut self, select: bool, keystring: Option<&str>) {
        let Some(h) = &mut self.hinting else {
            return self.error("No hint to follow".into());
        };
        match h.session.follow_hint(select, keystring) {
            Ok(effects) => self.apply_hint_effects(effects, false),
            Err(e) => self.error(e),
        }
    }

    fn hint_settings(&self) -> HintSettings {
        let cfg = &self.core.config;
        HintSettings {
            mode: HintMode::parse(&cfg.get_string("hints.mode")).unwrap_or(HintMode::Letter),
            chars: cfg.get_string("hints.chars"),
            min_chars: cfg.get_int("hints.min_chars").max(1) as usize,
            scatter: cfg.get_bool("hints.scatter"),
            auto_follow: AutoFollow::parse(&cfg.get_string("hints.auto_follow")),
            auto_follow_timeout: cfg.get_int("hints.auto_follow_timeout").max(0) as u64,
            hide_unmatched_rapid_hints: cfg.get_bool("hints.hide_unmatched_rapid_hints"),
        }
    }

    /// The dictionary for word hints, read once per path.
    fn word_hinter(&mut self) -> Option<&WordHinter> {
        let path = self.core.config.get_string("hints.dictionary");
        if self.word_hinter.as_ref().is_none_or(|(p, _)| *p != path) {
            let hinter = match std::fs::read_to_string(&path) {
                Ok(text) => WordHinter::from_dictionary(&text),
                Err(e) => {
                    self.error(format!(
                        "Word hints requires reading the file at {path}: {e}"
                    ));
                    return None;
                }
            };
            self.word_hinter = Some((path, hinter));
        }
        self.word_hinter.as_ref().map(|(_, h)| h)
    }

    /// The page reported its hintable elements: build the session and enter hint mode.
    fn hint_start(
        &mut self,
        tab: i32,
        seq: u32,
        ctx: HintContext,
        settings: HintSettings,
        value: serde_json::Value,
    ) {
        if self.current_id() != Some(tab) {
            tracing::debug!("hint: tab changed while finding elements");
            return;
        }
        if let Some(e) = value.get("error").and_then(|e| e.as_str()) {
            return self.error(format!("hint: {e}"));
        }
        self.hint_frames = HintFrames::default();
        self.hint_begin(tab, seq, ctx, settings, elems_from_find(&value));
    }

    /// Build the session from the elements found and enter hint mode.
    fn hint_begin(
        &mut self,
        tab: i32,
        seq: u32,
        ctx: HintContext,
        settings: HintSettings,
        elems: Vec<HintElem>,
    ) {
        let words = if settings.mode == HintMode::Word {
            self.word_hinter().cloned()
        } else {
            None
        };
        match HintSession::new(ctx, settings, elems, words.as_ref()) {
            Ok((session, effects)) => {
                tracing::info!(
                    elems = session.elems().len(),
                    labels = ?session.labels().iter().map(|l| l.string.as_str()).collect::<Vec<_>>(),
                    "hints started"
                );
                let text = session.status_text();
                self.hinting = Some(Hinting {
                    session,
                    tab,
                    seq,
                    drawn: Vec::new(),
                    keep_labels: false,
                    dirty: false,
                });
                // The labels are drawn for the first time here (full draw), the bindings set.
                self.apply_hint_effects(effects, false);
                self.state.message = Some(text);
                self.state.message_level = ui::MessageLevel::Info;
                self.core
                    .modeman
                    .enter(KeyMode::Hint, "HintManager.start", false);
                self.process_mode_events();
                if let Some(h) = &mut self.hinting {
                    let effects = h.session.after_enter();
                    self.apply_hint_effects(effects, false);
                }
            }
            Err(e) => self.error(e),
        }
    }

    /// Hint mode's keystring changed (letter mode prefix, or a typed number).
    pub(super) fn hint_partial_key(&mut self, keystr: &str) {
        let Some(h) = &mut self.hinting else { return };
        let effects = h.session.handle_partial_key(keystr);
        self.apply_hint_effects(effects, true);
    }

    /// Number mode: the element-text filter changed.
    pub(super) fn hint_filter(&mut self, filter: &str) {
        let Some(h) = &mut self.hinting else { return };
        let effects = h.session.filter_hints(Some(filter));
        self.apply_hint_effects(effects, true);
    }

    /// Hint mode was left: remove the labels (unless a followed hint removes them after
    /// its click) and forget the session.
    pub(super) fn hint_stop(&mut self) {
        if let Some(h) = self.hinting.take() {
            if !h.keep_labels {
                self.hint_js(h.tab, "stop()");
            }
            if self.state.message.as_deref() == Some(h.session.status_text().as_str()) {
                self.state.message = None;
            }
        }
    }

    /// Remove the labels a followed hint left up (`LabelsUp`).
    fn hint_labels_off(&mut self, labels: LabelsUp) {
        if let Some((tab, seq)) = labels {
            self.hint_js(tab, &format!("stop({seq})"));
        }
    }

    /// `defer`: leave a trailing label redraw to `hint_flush` (key-driven changes).
    fn apply_hint_effects(&mut self, effects: Vec<HintEffect>, defer: bool) {
        let mut redraw = false;
        let mut labels_up: LabelsUp = None;
        let mut effects = effects.into_iter().peekable();
        while let Some(effect) = effects.next() {
            match effect {
                HintEffect::Bindings {
                    strings,
                    preserve_filter,
                } => {
                    let number = self
                        .hinting
                        .as_ref()
                        .is_some_and(|h| h.session.is_number_mode());
                    self.core
                        .modeman
                        .set_hint_strings(&strings, preserve_filter, number);
                    // Bindings changed: the labels need a full redraw (new strings).
                    self.hint_draw(true);
                    redraw = false;
                }
                HintEffect::Labels => redraw = true,
                HintEffect::Leave(reason) => {
                    // Leaving removes the labels: redrawing them first is wasted work.
                    redraw = false;
                    // A followed hint keeps them until its click is sent: they take no
                    // pointer events, and removing 500 of them first made the page lay out
                    // again before the click-time hit test.
                    if matches!(effects.peek(), Some(HintEffect::Fire { .. }))
                        && let Some(h) = &mut self.hinting
                    {
                        h.keep_labels = true;
                        labels_up = Some((h.tab, h.seq));
                    }
                    let _ = self.core.modeman.leave(KeyMode::Hint, &reason, true);
                    self.process_mode_events();
                    if let Some(h) = &mut self.hinting {
                        // Still hinting (the mode was not left): the labels stay its own.
                        h.keep_labels = false;
                        labels_up = None;
                    }
                }
                HintEffect::InhibitNormal(ms) => {
                    if ms > 0 {
                        self.core
                            .modeman
                            .inhibit_normal(Duration::from_millis(ms), Instant::now());
                    }
                }
                HintEffect::Fire {
                    elem,
                    target,
                    rapid,
                    add_history,
                    args,
                    baseurl: _,
                    first_run,
                } => {
                    if redraw {
                        self.hint_draw(false);
                        redraw = false;
                    }
                    let fired = HintFired {
                        target,
                        rapid,
                        add_history,
                        args,
                        first_run,
                        labels: labels_up.take(),
                        frame: None,
                    };
                    self.hint_fire(elem.id, fired);
                }
                HintEffect::Error(e) => self.error(e),
            }
        }
        if redraw {
            match &mut self.hinting {
                Some(h) if defer => h.dirty = true,
                _ => self.hint_draw(false),
            }
        }
    }

    /// Push the label changes `hint_partial_key` and `hint_filter` left (`Hinting::dirty`):
    /// run after a key's mode events, so a completed hint does not first show every label
    /// again (its keystring is cleared before `hint-follow` runs and leaves the mode).
    pub(super) fn hint_flush(&mut self) {
        if self.hinting.as_ref().is_some_and(|h| h.dirty) {
            self.hint_draw(false);
        }
    }

    /// Push the labels to the page: `full` recreates them (new strings), otherwise only
    /// the labels whose text, match or visibility changed since the last push are sent.
    fn hint_draw(&mut self, full: bool) {
        let uppercase = self.core.config.get_bool("hints.uppercase");
        let match_fg = js_string(&themes::resolve_str(
            &self.core.config,
            "colors.hints.match.fg",
        ));
        let css = full.then(|| js_string(&self.hint_label_css()));
        let Some(h) = &mut self.hinting else { return };
        h.dirty = false;
        let ids: Vec<u32> = h
            .session
            .labels()
            .iter()
            .map(|l| h.session.elems()[l.elem].id)
            .collect();
        let now: Vec<(String, usize, bool)> = h
            .session
            .labels()
            .iter()
            .map(|l| {
                let text = if uppercase {
                    l.string.to_uppercase()
                } else {
                    l.string.clone()
                };
                (text, l.matched, l.active && l.visible)
            })
            .collect();
        let mut code = String::new();
        if let Some(css) = css {
            // `draw` takes the texts by element id and shows them all, nothing matched.
            let mut texts = vec![String::new(); ids.iter().max().map_or(0, |&m| m as usize + 1)];
            for (&id, (text, _, _)) in ids.iter().zip(&now) {
                texts[id as usize] = text.clone();
            }
            let texts = serde_json::Value::from(texts);
            code = format!("__ermine_hints.draw({texts}, {css}, {match_fg});");
            h.drawn = now.iter().map(|(t, _, _)| (t.clone(), 0, true)).collect();
        }
        let changed: Vec<serde_json::Value> = now
            .iter()
            .enumerate()
            .filter(|(i, label)| h.drawn.get(*i) != Some(label))
            .map(|(i, (text, matched, visible))| {
                serde_json::json!([ids[i], text, matched, visible])
            })
            .collect();
        if !changed.is_empty() {
            let changed = serde_json::Value::Array(changed);
            code.push_str(&format!("__ermine_hints.update({changed}, {match_fg});"));
        }
        h.drawn = now;
        if code.is_empty() {
            return;
        }
        let tab = h.tab;
        // The script was installed by `find` on this document; after a navigation there
        // are no elements to label.
        self.eval_js_in(tab, &format!("if (window.__ermine_hints) {{ {code} }}"));
    }

    /// CSS for a label from `hints.*`, `colors.hints.*` and `fonts.hints`.
    fn hint_label_css(&self) -> String {
        let cfg = &self.core.config;
        let font = {
            let size = cfg.get_string("fonts.default_size");
            let family = cfg.get_str_list("fonts.default_family");
            let family = if family.is_empty() {
                "sans-serif".to_string()
            } else {
                family
                    .iter()
                    .map(|f| format!("\"{}\"", f.replace('"', "")))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            cfg.get_string("fonts.hints")
                .replace("default_size", &size)
                .replace("default_family", &family)
        };
        let padding = match cfg.get("hints.padding") {
            Value::Dict(d) => {
                let side = |name: &str| {
                    d.iter()
                        .find(|(k, _)| k == name)
                        .and_then(|(_, v)| v.as_int())
                        .unwrap_or(0)
                };
                format!(
                    "{}px {}px {}px {}px",
                    side("top"),
                    side("right"),
                    side("bottom"),
                    side("left")
                )
            }
            _ => "0 3px".into(),
        };
        // `!important`: the page script puts these in a stylesheet rule, which (unlike the
        // inline style before it) page rules for `span` could otherwise beat.
        format!(
            "font:{font} !important;color:{fg} !important;background:{bg} !important;\
             border:{border} !important;padding:{padding} !important;\
             border-radius:{radius}px !important;",
            fg = themes::resolve_str(cfg, "colors.hints.fg"),
            bg = css_background(&themes::resolve_str(cfg, "colors.hints.bg")),
            border = cfg.get_string("hints.border"),
            radius = cfg.get_int("hints.radius").max(0),
        )
    }

    /// Act on a fired hint (`HintActions`). The session only has the element's index:
    /// one call (`__ermine_hints.fire`) gets its description and, for the targets that
    /// click or hover, where it is now (`prepare`).
    fn hint_fire(&mut self, id: u32, mut fired: HintFired) {
        let Some(tab) = self.current_id() else {
            return self.hint_labels_off(fired.labels);
        };
        fired.frame = self.hint_frames.get(tab, id);
        if fired.target == HintTarget::Delete {
            tracing::info!(target = fired.target.name(), id, "hint fired");
            let frame = fired.frame.clone();
            self.hint_elem_js(tab, &frame, id, |id| format!("remove({id})"));
            return self.hint_labels_off(fired.labels);
        }
        let measure = match fired.target {
            // A text field is focused, not clicked.
            HintTarget::Normal | HintTarget::Current => "\"click\"",
            HintTarget::Tab
            | HintTarget::TabFg
            | HintTarget::TabBg
            | HintTarget::Window
            | HintTarget::Hover
            | HintTarget::RightClick => "\"always\"",
            _ => "false",
        };
        let remove_blank = fired.target == HintTarget::Current;
        let fire = |id: u32| {
            format!(
                "window.__ermine_hints ? __ermine_hints.fire({id}, {measure}, {remove_blank}) : null"
            )
        };
        if let Some((doc, local)) = fired.frame.clone() {
            return self.hint_fire_in_frame(tab, id, doc, fire(local), fired);
        }
        let code = fire(id);
        self.eval_js_result_in(tab, &code, move |s, result| {
            let described = match result {
                Ok(v) if v.is_object() => Some(v),
                Ok(_) => None,
                Err(e) => {
                    tracing::warn!("hint: fire: {e}");
                    None
                }
            };
            let Some(v) = described else {
                s.hint_labels_off(fired.labels);
                return s.error("The element is gone from the page.".into());
            };
            let mut elem = elem_from_json(&v);
            elem.id = id;
            let point = v.get("point").and_then(point_from_json);
            s.hint_act(tab, elem, point, fired);
        });
    }

    /// `hint_fire` for an element of a frame of another origin: the frame describes and
    /// measures it (`prepare` scrolls it into view there, which may scroll the page too),
    /// then the frame is measured again and the click point moved into the page's
    /// viewport, where Chromium's input routing delivers the DevTools mouse event to the
    /// frame. The frame's hit test stands, unless the point is outside the part of the
    /// frame the page shows (then the click is the element's own `click()`, in the frame).
    fn hint_fire_in_frame(&mut self, tab: i32, id: u32, doc: Doc, code: String, fired: HintFired) {
        let at = doc.clone();
        self.world_eval(tab, &at, &code, Eval::VALUE, move |s, result| {
            let v = match result {
                Ok(v) if v.is_object() => v,
                other => {
                    if let Err(e) = other {
                        tracing::warn!("hint: fire in a frame: {e}");
                    }
                    s.hint_labels_off(fired.labels);
                    return s.error("The element is gone from the page.".into());
                }
            };
            let mut elem = elem_from_json(&v);
            elem.id = id;
            let Some(p) = v.get("point").and_then(point_from_json) else {
                return s.hint_act(tab, elem, None, fired);
            };
            let code = format!("{FRAMES_JS}\n({{frames: __ermine_frames.list()}})");
            s.frame_gather(tab, code.clone(), code, move |s, g| {
                let point = match g.map.by_doc(&doc) {
                    Some(f) => {
                        let (x, y) = (p.x + f.rect.x, p.y + f.rect.y);
                        let shown = f.visible.is_some_and(|v| v.contains(x, y));
                        ClickPoint {
                            x,
                            y,
                            hit: p.hit && shown,
                        }
                    }
                    None => ClickPoint { hit: false, ..p },
                };
                tracing::debug!(?doc, ?p, ?point, "hint in a frame");
                s.hint_act(tab, elem, Some(point), fired);
            });
        });
    }

    /// A call on the hint script for element `id`: in the page, or in its frame's
    /// document (`frame`), with user activation there (a focus, a click from script).
    fn hint_elem_js(&mut self, tab: i32, frame: &InFrame, id: u32, call: impl Fn(u32) -> String) {
        match frame {
            None => self.hint_js(tab, &call(id)),
            Some((doc, local)) => {
                let code = format!("window.__ermine_hints && __ermine_hints.{}", call(*local));
                self.world_js(tab, doc, &code, Eval::VALUE.gesture());
            }
        }
    }

    /// `hint_fire` once the page described the element (`point`: where to click it, for
    /// the targets that measure). Removes labels left up for this follow when done.
    fn hint_act(&mut self, tab: i32, elem: HintElem, point: Option<ClickPoint>, fired: HintFired) {
        let HintFired {
            target,
            rapid,
            add_history,
            ref args,
            first_run,
            labels,
            ref frame,
        } = fired;
        tracing::info!(target = target.name(), tag = elem.tag, url = ?elem.url, rapid, "hint fired");
        let url_for = |elem: &HintElem| -> Result<String, String> {
            match &elem.url {
                Some(u) if !u.is_empty() => Ok(u.clone()),
                _ => Err("No suitable link found for this element.".into()),
            }
        };
        match target {
            HintTarget::Normal | HintTarget::Current => {
                if elem.editable {
                    self.hint_elem_js(tab, frame, elem.id, |id| format!("focus({id})"));
                    if self.core.config.get_bool("input.insert_mode.auto_enter") {
                        self.core
                            .modeman
                            .enter(KeyMode::Insert, "clicking input", false);
                        self.process_mode_events();
                    }
                } else {
                    return self.hint_click(tab, elem, 0, point, labels, frame.clone());
                }
            }
            HintTarget::Tab | HintTarget::TabFg | HintTarget::TabBg | HintTarget::Window => {
                let background = match target {
                    HintTarget::Tab => self.core.config.get_bool("tabs.background"),
                    HintTarget::TabBg => true,
                    _ => false,
                };
                let modifiers = MOD_NEW_TAB | if background { 0 } else { MOD_SHIFT };
                return self.hint_click(tab, elem, modifiers, point, labels, frame.clone());
            }
            HintTarget::Hover | HintTarget::RightClick => {
                if let Some(p) = point {
                    let button = (target == HintTarget::RightClick).then_some(Button::Right);
                    return self.synth_mouse_then(tab, p.x, p.y, 0, button, move |s| {
                        s.hint_labels_off(labels)
                    });
                }
            }
            HintTarget::Yank | HintTarget::YankPrimary => match url_for(&elem) {
                Ok(url) => {
                    let url = strip_password(&url);
                    let mut content = url.clone();
                    // Second and later yanks in rapid mode append to the clipboard.
                    if rapid
                        && !first_run
                        && let Ok(old) = clipboard_get()
                        && !old.is_empty()
                    {
                        content = format!("{old}\n{url}");
                    }
                    match clipboard_set(&content) {
                        Ok(()) => self.info_unlogged(
                            "hint: yanked a URL",
                            format!("Yanked URL to clipboard: {url}"),
                        ),
                        Err(e) => self.error(format!("Clipboard: {e}")),
                    }
                    if add_history {
                        self.history.visit(&url, "");
                    }
                }
                Err(e) => self.error(e),
            },
            HintTarget::Run => match url_for(&elem) {
                Ok(url) => {
                    let text = hint_args_for_command_line(args, &url).join(" ");
                    if add_history {
                        self.history.visit(&url, "");
                    }
                    self.run_command_line(&text, None);
                }
                Err(e) => self.error(e),
            },
            HintTarget::Fill => match url_for(&elem) {
                Ok(url) => {
                    let text = hint_args_for_command_line(args, &url).join(" ");
                    if !text.starts_with(':') {
                        self.error(format!("Invalid command text '{text}'."));
                    } else {
                        self.state.cmdline = text;
                        self.state.focus_cmdline = true;
                        self.core
                            .modeman
                            .enter(KeyMode::Command, "hint fill", false);
                        self.history_pos = None;
                        self.update_completion();
                        self.process_mode_events();
                    }
                }
                Err(e) => self.error(e),
            },
            // Handled in `hint_fire` without a description.
            HintTarget::Delete => {}
            // The resolved `href`, also for links whose real target a script decides: a
            // pane cannot take a modified click the way a tab does.
            HintTarget::Pane => match url_for(&elem) {
                Ok(url) => {
                    if add_history {
                        self.history.visit(&url, "");
                    }
                    self.add_pane(&url);
                }
                Err(e) => self.error(e),
            },
            HintTarget::Download => match url_for(&elem) {
                Ok(url) => self.start_download(&url),
                Err(e) => self.error(e),
            },
            HintTarget::Spawn => {
                // `hint_spawn` runs `spawn ARGS` as a command line, so the page's URL must
                // not carry a `;;` into it (`https://x/;;quit` ran `:quit`).
                // Without a password in the link: a spawned command's arguments are
                // visible to `ps`.
                let url = without_password(elem.url.as_deref().unwrap_or_default());
                let args = hint_args_for_command_line(args, &url);
                self.hint_spawn(&args);
            }
            HintTarget::Userscript => self.hint_userscript(tab, &elem, frame, args),
            // Caret mode starts at the element's text (`caret_enter` asks the page).
            HintTarget::Caret => {
                self.caret_hint = Some(match frame {
                    Some((doc, local)) => (doc.clone(), *local),
                    None => (Doc::default(), elem.id),
                });
                self.core.modeman.enter(KeyMode::Caret, "caret hint", false);
                self.process_mode_events();
            }
        }
        self.hint_labels_off(labels);
    }

    /// A call on the page's hint script for the running (or just followed) session. Not
    /// prefixed with `HINTS_JS`: the call is only meaningful on the document `find`
    /// installed it in, whose element table it uses.
    fn hint_js(&mut self, tab: i32, call: &str) {
        self.eval_js_in(
            tab,
            &format!("window.__ermine_hints && __ermine_hints.{call}"),
        );
    }

    /// Click a hinted element at `point`, measured at fire time (`prepare`: menus animate
    /// in, pages scroll), plainly (`modifiers` 0) or to open it in a new tab (`MOD_NEW_TAB`,
    /// plus `MOD_SHIFT` for the foreground). `point` is None when the element is gone.
    ///
    /// When the element is the topmost element at its point, the click is a synthesized
    /// mouse click: it carries user activation (`target=_blank` and `window.open` are not
    /// popup-blocked) and runs the page's own handlers, so a tab click does what Cmd/Ctrl+
    /// click does in Chrome: a router or `onclick` that decides the real target is honoured
    /// instead of opening a placeholder `href`. When something covers it, a plain click falls
    /// back to the element's `click()`, and a tab click opens the resolved `href` (or, for
    /// `#`/`javascript:` links and non-links, dispatches a modified click from script).
    /// The labels left up for this follow go once the click is sent.
    fn hint_click(
        &mut self,
        tab: i32,
        elem: HintElem,
        modifiers: u32,
        point: Option<ClickPoint>,
        labels: LabelsUp,
        frame: InFrame,
    ) {
        // A `javascript:` link has nothing to open in a tab, and Chromium ignores a
        // modified click on it: run it in place.
        let modifiers = if is_javascript_link(&elem) {
            0
        } else {
            modifiers
        };
        let Some(p) = point else {
            self.hint_labels_off(labels);
            return self.error("The element is gone from the page.".into());
        };
        tracing::debug!(
            id = elem.id,
            x = p.x,
            y = p.y,
            hit = p.hit,
            modifiers,
            "hint click"
        );
        if p.hit {
            return self.synth_mouse_then(tab, p.x, p.y, modifiers, Some(Button::Left), move |s| {
                s.hint_labels_off(labels)
            });
        }
        let url = elem
            .url
            .clone()
            .filter(|_| elem.is_link && opens_href(&elem));
        if modifiers == 0 {
            match url {
                // A covered `target=_blank` link: `click()` would be popup-blocked.
                Some(url) if elem.attr("target") == Some("_blank") => {
                    self.popup_requested(Some(tab), url, false, true)
                }
                _ => self.hint_elem_js(tab, &frame, elem.id, |id| format!("click({id})")),
            }
        } else {
            match url {
                Some(url) => {
                    let private = self.private_of(Some(tab));
                    let pos = self.new_tab_index(true);
                    self.open_tab_in(&url, modifiers & MOD_SHIFT == 0, pos, private);
                }
                None => self.hint_elem_js(tab, &frame, elem.id, |id| {
                    format!(
                        "clickModified({id}, {}, {}, {})",
                        modifiers & MOD_META != 0,
                        modifiers & MOD_CTRL != 0,
                        modifiers & MOD_SHIFT != 0
                    )
                }),
            }
        }
        self.hint_labels_off(labels);
    }

    /// A mouse event at a point of tab `tab`'s viewport (CSS px), through DevTools
    /// `Input.dispatchMouseEvent`: a move, then press and release of `button` (None: only
    /// the move, a hover). Not CEF's `send_mouse_*_event`: on a parented (windowed) view,
    /// a click synthesized that way that leads to `history.pushState` plus a DOM change
    /// crashes the renderer from the second document of a tab on (CEF 156, macOS), which
    /// reloaded single-page apps at the pushed URL; DevTools input does not.
    pub(super) fn synth_mouse(
        &mut self,
        tab: i32,
        x: f64,
        y: f64,
        modifiers: u32,
        button: Option<Button>,
    ) {
        self.synth_mouse_then(tab, x, y, modifiers, button, |_| {});
    }

    /// `synth_mouse`, then `then` once the last event was handled (or failed).
    fn synth_mouse_then(
        &mut self,
        tab: i32,
        x: f64,
        y: f64,
        modifiers: u32,
        button: Option<Button>,
        then: impl FnOnce(&mut Shell) + 'static,
    ) {
        let mut events = vec![serde_json::json!({
            "type": "mouseMoved", "x": x, "y": y, "modifiers": modifiers, "buttons": 0,
        })];
        if let Some(button) = button {
            let (name, buttons) = match button {
                Button::Left => ("left", 1),
                Button::Right => ("right", 2),
            };
            for (ty, pressed) in [("mousePressed", buttons), ("mouseReleased", 0)] {
                events.push(serde_json::json!({
                    "type": ty, "x": x, "y": y, "modifiers": modifiers, "buttons": pressed,
                    "button": name, "clickCount": 1,
                }));
            }
        }
        let mut then = Some(then);
        let last = events.len() - 1;
        for (i, params) in events.into_iter().enumerate() {
            let then = if i == last { then.take() } else { None };
            self.devtools_call_in(tab, "Input.dispatchMouseEvent", params, move |s, result| {
                if let Err(e) = result {
                    tracing::warn!("Input.dispatchMouseEvent: {e}");
                }
                if let Some(then) = then {
                    then(s);
                }
            });
        }
    }
}

/// What a fired hint carries besides its element (`HintEffect::Fire`), plus the labels
/// left up for it.
struct HintFired {
    target: HintTarget,
    rapid: bool,
    add_history: bool,
    args: Vec<String>,
    first_run: bool,
    labels: LabelsUp,
    /// The element's frame of another site (`hint_fire` fills it in).
    frame: InFrame,
}

/// Whether following a link means loading its `href`: not for `href="#"`, an empty
/// `href` or `javascript:` (their real target is in a click handler).
pub(super) fn opens_href(elem: &HintElem) -> bool {
    let raw = elem.attr("href").unwrap_or("").trim();
    !(raw.is_empty() || raw == "#" || is_javascript_link(elem))
}

fn is_javascript_link(elem: &HintElem) -> bool {
    let js = |s: &str| {
        s.trim_start()
            .to_ascii_lowercase()
            .starts_with("javascript:")
    };
    elem.attr("href").is_some_and(js) || elem.url.as_deref().is_some_and(js)
}

/// Whether `selectors` is the default selector list of the `all` hint group.
fn is_default_all_group(selectors: &Value) -> bool {
    match ermine_core::settings::default_value("hints.selectors") {
        Some(Value::Dict(d)) => d.iter().any(|(k, v)| k == "all" && v == selectors),
        _ => false,
    }
}

/// `HintContext.get_args`: `{hint-url}` in the extra arguments.
fn hint_args(args: &[String], url: &str) -> Vec<String> {
    args.iter().map(|a| a.replace("{hint-url}", url)).collect()
}

/// `{hint-url}` for a command line (`run`, `fill`): `;;` would split the line into two
/// commands, so the second `;` is percent-encoded (servers decode `%3B` to `;`).
fn hint_args_for_command_line(args: &[String], url: &str) -> Vec<String> {
    hint_args(args, &url.replace(";;", ";%3B"))
}

/// qutebrowser yanks URLs with the password removed (and `mailto:` without its scheme).
pub(super) fn strip_password(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("mailto:") {
        return rest.to_string();
    }
    match url::Url::parse(url) {
        Ok(mut u) if u.password().is_some() => {
            let _ = u.set_password(None);
            u.to_string()
        }
        _ => url.to_string(),
    }
}

/// `colors.hints.bg` defaults to a Qt gradient; translate the common vertical form to CSS,
/// pass anything else through as a CSS color.
fn css_background(value: &str) -> String {
    let Some(inner) = value
        .trim()
        .strip_prefix("qlineargradient(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return value.to_string();
    };
    // "x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), stop:1 rgba(255, 197, 66, 0.8)"
    let mut stops = Vec::new();
    let mut rest = inner;
    while let Some(pos) = rest.find("stop:") {
        let after = &rest[pos + 5..];
        let (offset, color_rest) = match after.split_once(' ') {
            Some(p) => p,
            None => break,
        };
        let color_rest = color_rest.trim_start();
        let end = if color_rest.starts_with("rgb") {
            color_rest.find(')').map(|i| i + 1)
        } else {
            color_rest.find(',')
        }
        .unwrap_or(color_rest.len());
        let color = color_rest[..end].trim();
        let pct = offset.parse::<f64>().unwrap_or(0.0) * 100.0;
        stops.push(format!("{color} {pct:.0}%"));
        rest = &color_rest[end..];
    }
    if stops.is_empty() {
        return "#ffe066".to_string();
    }
    let direction = if inner.contains("x2:1") && !inner.contains("y2:1") {
        "to right"
    } else {
        "to bottom"
    };
    format!("linear-gradient({direction}, {})", stops.join(", "))
}

/// The session's elements from `__ermine_hints.find`'s answer: a count, the texts, or
/// full descriptions; ids are the page's table indexes. The rest of an element is
/// described when its hint fires.
fn elems_from_find(value: &serde_json::Value) -> Vec<HintElem> {
    match value {
        serde_json::Value::Number(n) => (0..n.as_u64().unwrap_or(0).min(u32::MAX as u64) as u32)
            .map(|id| HintElem {
                id,
                ..Default::default()
            })
            .collect(),
        serde_json::Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let mut elem = match v {
                    serde_json::Value::String(text) => HintElem {
                        text: text.clone(),
                        ..Default::default()
                    },
                    v => elem_from_json(v),
                };
                elem.id = i as u32;
                elem
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Where `prepare` found the element (`{x, y, hit}`; null when it is gone).
pub(super) fn point_from_json(v: &serde_json::Value) -> Option<ClickPoint> {
    Some(ClickPoint {
        x: v.get("x")?.as_f64()?,
        y: v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0),
        hit: v.get("hit").and_then(|h| h.as_bool()).unwrap_or(false),
    })
}

/// An element's description (`describe` in the page script); the id is the caller's.
pub(super) fn elem_from_json(v: &serde_json::Value) -> HintElem {
    HintElem {
        id: 0,
        tag: v
            .get("tag")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        text: v
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        attrs: v
            .get("attrs")
            .and_then(|a| a.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        url: v.get("url").and_then(|u| u.as_str()).map(str::to_string),
        // The labels are placed by the page, from its own table.
        rect: Default::default(),
        editable: v.get("editable").and_then(|e| e.as_bool()).unwrap_or(false),
        is_link: v.get("link").and_then(|e| e.as_bool()).unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qt_gradient_to_css() {
        let css = css_background(
            "qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), stop:1 rgba(255, 197, 66, 0.8))",
        );
        assert_eq!(
            css,
            "linear-gradient(to bottom, rgba(255, 247, 133, 0.8) 0%, rgba(255, 197, 66, 0.8) 100%)"
        );
        assert_eq!(css_background("#ff0"), "#ff0");
        assert_eq!(
            css_background("qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 red, stop:1 blue)"),
            "linear-gradient(to right, red 0%, blue 100%)"
        );
    }

    #[test]
    fn hint_url_args_and_password() {
        assert_eq!(
            hint_args(&[":open".into(), "{hint-url}".into()], "https://x.org/"),
            vec![":open", "https://x.org/"]
        );
        assert_eq!(
            strip_password("https://user:secret@x.org/p"),
            "https://user@x.org/p"
        );
        assert_eq!(strip_password("mailto:a@b.c"), "a@b.c");
        // `;;` would split a `fill`/`run` command line in two.
        assert_eq!(
            hint_args_for_command_line(
                &[":open".into(), "{hint-url}".into()],
                "https://x/s?a=1;;b=2"
            ),
            vec![":open", "https://x/s?a=1;%3Bb=2"]
        );
        // The `spawn` target's command line stays one command whatever the link says.
        let args = hint_args_for_command_line(
            &["mpv".into(), "{hint-url}".into()],
            "https://evil.example/v;;quit",
        );
        let line = format!("spawn {}", args.join(" "));
        let reg = ermine_core::commands::builtin_commands();
        let cfg = ermine_core::command::ParserConfig::default();
        let parsed = runner::run(&line, None, &reg, &cfg, KeyMode::Normal, |_| {
            Err(String::new())
        })
        .unwrap();
        assert_eq!(parsed.len(), 1, "{line}");
        assert_eq!(parsed[0].as_ref().unwrap().name, "spawn");
    }

    fn link(href: &str, url: &str) -> HintElem {
        HintElem {
            tag: "a".into(),
            attrs: vec![("href".into(), href.into())],
            url: Some(url.into()),
            is_link: true,
            ..Default::default()
        }
    }

    #[test]
    fn find_answers_by_detail() {
        // A count: ids only, the page keeps the rest.
        let elems = elems_from_find(&serde_json::json!(3));
        assert_eq!(
            elems.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert!(elems.iter().all(|e| e.text.is_empty() && e.url.is_none()));
        // Texts for number mode.
        let elems = elems_from_find(&serde_json::json!(["one", "two"]));
        assert_eq!((elems[1].id, elems[1].text.as_str()), (1, "two"));
        // Descriptions for word hints, and what `fire` answers with.
        let v = serde_json::json!([{"tag": "a", "text": "Docs", "attrs": {"href": "/d", "title": "Read"},
            "url": "https://x/d", "editable": false, "link": true}]);
        let elems = elems_from_find(&v);
        assert_eq!(elems[0].attr("title"), Some("Read"));
        assert_eq!(elems[0].url.as_deref(), Some("https://x/d"));
        assert!(elems[0].is_link && !elems[0].editable);
        assert!(elems_from_find(&serde_json::json!({"error": "x"})).is_empty());
        assert_eq!(
            point_from_json(&serde_json::json!({"x": 3.5, "y": 4, "hit": true})),
            Some(ClickPoint {
                x: 3.5,
                y: 4.0,
                hit: true
            })
        );
        assert_eq!(point_from_json(&serde_json::Value::Null), None);
    }

    #[test]
    fn frame_hints_are_placed_in_the_page() {
        use framemap::{FrameList, compose};
        // A frame of another site at (100, 200), 300x100 of it on screen (cut at the
        // bottom), and a hidden one.
        let top = FrameList::from_json(&serde_json::json!({
            "frames": [
                {"x": 100, "y": 200, "w": 300, "h": 150, "v": [100, 200, 300, 100], "t": "a"},
                {"x": 0, "y": 0, "w": 300, "h": 150, "v": null, "t": "b"},
            ],
            "focus": 0,
        }))
        .unwrap();
        // A frame of the page's site in its renderer works the same (`world::Doc`).
        let sa = Doc {
            session: None,
            frame: Some("FA".to_string()),
        };
        let children: HashMap<String, Doc> = [
            ("a".to_string(), sa.clone()),
            ("b".to_string(), Doc::session("SB")),
        ]
        .into_iter()
        .collect();
        let map = compose(&top, &HashMap::new(), &children);
        let mut answers = HashMap::new();
        answers.insert(
            sa.clone(),
            serde_json::json!({"hints": {"items": 4, "rects": [
                [10, 10, 50, 20],
                // Below the part on screen: dropped.
                [10, 120, 50, 20],
                // Starts above the frame's top edge: its label goes on the edge.
                [10, -5, 50, 20],
                [200, 50, 50, 20],
            ]}}),
        );
        answers.insert(
            Doc::session("SB"),
            serde_json::json!({"hints": {"items": 1, "rects": [[0, 0, 5, 5]]}}),
        );
        let parts = frame_parts(&map, &answers);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].doc, sa);
        assert_eq!(
            parts[0].elems.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![0, 2, 3]
        );
        assert_eq!(
            parts[0].places,
            vec![(110.0, 210.0), (110.0, 200.0), (300.0, 250.0)]
        );
        let page: Vec<HintElem> = (0..2)
            .map(|id| HintElem {
                id,
                ..Default::default()
            })
            .collect();
        // The page's elements first, the frame's after them with ids from 2 on.
        let (elems, remote, places) = merge_parts(page.clone(), frame_parts(&map, &answers), None);
        assert_eq!(
            elems.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4]
        );
        assert_eq!(
            remote,
            vec![(sa.clone(), 0), (sa.clone(), 2), (sa.clone(), 3)]
        );
        assert_eq!(places.len(), 3);
        let frames = HintFrames {
            tab: 7,
            top: 2,
            remote,
        };
        assert_eq!(frames.get(7, 1), None);
        assert_eq!(frames.get(7, 3), Some((sa.clone(), 2)));
        assert_eq!(frames.get(8, 3), None);
        assert_eq!(frames.get(7, 5), None);
        // `gi` with the focus in the frame: its elements first, ids unchanged.
        let (elems, _, _) = merge_parts(page, frame_parts(&map, &answers), Some(&sa));
        assert_eq!(
            elems.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![2, 3, 4, 0, 1]
        );
        assert_eq!(map.focused_doc(), Some(&sa));
    }

    #[test]
    fn pointer_rule_only_for_the_default_all_group() {
        let Some(Value::Dict(d)) = ermine_core::settings::default_value("hints.selectors") else {
            panic!("hints.selectors has no default dict");
        };
        let all = d
            .iter()
            .find(|(k, _)| k == "all")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert!(is_default_all_group(&all));
        assert!(!is_default_all_group(&Value::List(vec![Value::Str(
            "button".into()
        )])));
    }

    #[test]
    fn which_links_open_their_href() {
        assert!(opens_href(&link("/a b", "https://x/a%20b")));
        assert!(opens_href(&link("#section", "https://x/#section")));
        assert!(!opens_href(&link("#", "https://x/#")));
        assert!(!opens_href(&link("", "https://x/")));
        assert!(!opens_href(&link(
            " JavaScript:void(0)",
            "javascript:void(0)"
        )));
        assert!(is_javascript_link(&link(
            "javascript:go()",
            "javascript:go()"
        )));
        assert!(!is_javascript_link(&link("/js", "https://x/js")));
    }
}
