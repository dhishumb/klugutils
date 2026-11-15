//! Caret mode in the shell: entering/leaving `KeyMode::Caret` drives the page script
//! (`src/js/caret.js`), the `move-to-*` and `selection-*` commands map onto
//! `Selection.modify` granularities, `yank selection` and `selection-follow` read the
//! selection back through DevTools.
//!
//! The page's `caret.js` works in the page or in the same-origin frame the focus is in
//! (shadow roots included). When the focus is in a frame of another origin, out of the
//! page's reach, `enable` answers `{remote: true, focused: true}`; the page's `<iframe>`
//! element the focus went into (`remoteFrame`, by reference) gives its frame id
//! (`DOM.describeNode`): the target id of one of the pane's frame sessions (`frames.rs`, a
//! frame of another site), else a frame of the page's renderer (one of the same site,
//! `world::Doc`). Caret mode then runs in that document (`CaretTarget::Frame`), where
//! `caret.js` draws the caret. A frame inside that frame is found the same way from its
//! document. A search match no same-origin document holds (`focused: false`), or a frame
//! id that names no document: every frame of another origin is asked which one has the
//! selection or the focus (`PROBE_JS`).

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

const CARET_JS: &str = include_str!("../js/caret.js");

/// Asked of every cross-site frame of the pane when `caret.js` cannot name the frame:
/// `focus` from the document the keyboard focus is in (down through its same-origin
/// frames, not on into another cross-site frame), `selection` from one that holds a
/// selection (a search match), else "".
const PROBE_JS: &str = r#"(() => {
    const s = getSelection();
    const selected = !!s && s.rangeCount > 0 && (!s.isCollapsed || String(s) !== "")
        ? "selection" : "";
    if (!document.hasFocus()) {
        return selected;
    }
    for (let w = window;;) {
        let a = w.document.activeElement;
        while (a && a.shadowRoot && a.shadowRoot.activeElement) {
            a = a.shadowRoot.activeElement;
        }
        if (!a || (a.tagName !== "IFRAME" && a.tagName !== "FRAME")) {
            return "focus";
        }
        let d = null;
        try {
            d = a.contentDocument;
        } catch (e) {}
        if (!d) {
            return selected;
        }
        w = d.defaultView;
    }
})()"#;

/// Where caret mode runs. The page's `caret.js` covers the page and its same-origin
/// frames; a frame of another origin is a document of its own (`world::Doc`).
#[derive(Default)]
pub(super) enum CaretTarget {
    /// The current pane's page.
    #[default]
    Page,
    /// A frame of another origin of pane `pane`.
    Frame { pane: i32, doc: Doc },
    /// Caret mode is starting: `enable` went to pane `pane`'s page or a frame's document
    /// `doc`, and maybe on into a frame of another origin; calls made meanwhile wait.
    Finding {
        queue: Vec<Waiting>,
        pane: i32,
        doc: Doc,
    },
}

/// A caret call made while caret mode is starting.
type Waiting = Box<dyn FnOnce(&mut Shell)>;

fn caret_code(call: &str) -> String {
    format!("{CARET_JS}\n__ermine_caret.{call}")
}

/// `caret.js`'s answer when the focus (or the search match) is in a cross-site frame:
/// Some(whether the focus is, so `remoteFrame` names the frame).
fn remote(v: &serde_json::Value) -> Option<bool> {
    if v.get("remote").and_then(|r| r.as_bool()) != Some(true) {
        return None;
    }
    Some(v.get("focused").and_then(|f| f.as_bool()) == Some(true))
}

/// DevTools' object group for the frame element `caret_locate` asks for.
const GROUP: &str = "ermine-caret";

/// Which frame's document caret mode goes to, from the frames' `PROBE_JS` answers in the
/// order they came: the focused document's, or the one holding a selection; `search`
/// (the find's match is the selection) prefers the selection.
fn choose_frame<D: Clone>(answers: &[(D, String)], search: bool) -> Option<D> {
    let first = |kind: &str| {
        answers
            .iter()
            .find(|(_, a)| a == kind)
            .map(|(s, _)| s.clone())
    };
    if search {
        first("selection").or_else(|| first("focus"))
    } else {
        first("focus").or_else(|| first("selection"))
    }
}

impl Shell {
    /// A caret call nobody waits for: in the page (the fast path, a key's move) or in the
    /// frame's document caret mode runs in. Once `caret.js` is installed in the page
    /// (`caret_installed`) a key sends only its call: the script with the call appended
    /// was a new 34 kB source for V8 to parse on every key (0.2 ms). A page that lost it (a
    /// new document under caret mode) answers `lost`, and the call goes again with the
    /// script (the keys after it too, until `enable` answered again).
    fn caret_js(&mut self, call: &str) {
        let installed = self.caret_installed;
        match &mut self.caret_target {
            CaretTarget::Page if installed => {
                let Some(pane) = self.current_id() else {
                    return;
                };
                let code = format!("window.__ermine_caret ? (__ermine_caret.{call}, 0) : \"lost\"");
                let call = call.to_string();
                self.world_eval(pane, &Doc::default(), &code, Eval::VALUE, move |s, r| {
                    if let Ok(serde_json::Value::String(lost)) = &r
                        && lost == "lost"
                    {
                        s.caret_installed = false;
                        s.caret_js(&call);
                    }
                });
            }
            CaretTarget::Page => self.eval_js(&caret_code(call)),
            CaretTarget::Frame { pane, doc } => {
                let (pane, doc) = (*pane, doc.clone());
                self.caret_eval(pane, &doc, call, |_s, r| {
                    if let Err(e) = r {
                        tracing::debug!("caret in a frame: {e}");
                    }
                });
            }
            CaretTarget::Finding { queue, .. } => {
                let call = call.to_string();
                queue.push(Box::new(move |s| s.caret_js(&call)));
            }
        }
    }

    /// Run a caret call in document `doc` of pane `pane` and hand its answer to
    /// `callback`; the calls answer Promises (they wait for `enable`), so DevTools awaits
    /// them.
    fn caret_eval(
        &mut self,
        pane: i32,
        doc: &Doc,
        call: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        let how = Eval::VALUE.awaited();
        self.world_eval(pane, doc, &caret_code(call), how, callback);
    }

    /// Run a caret call where caret mode runs and hand its answer to `callback`.
    fn caret_call(
        &mut self,
        call: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        match &mut self.caret_target {
            CaretTarget::Page => match self.current_id() {
                Some(id) => self.caret_eval(id, &Doc::default(), call, callback),
                None => callback(self, Err("no tab".into())),
            },
            CaretTarget::Frame { pane, doc } => {
                let (pane, doc) = (*pane, doc.clone());
                self.caret_eval(pane, &doc, call, callback);
            }
            CaretTarget::Finding { queue, .. } => {
                let call = call.to_string();
                queue.push(Box::new(move |s| s.caret_call(&call, callback)));
            }
        }
    }

    /// Run a caret call that answers the selection state (`off`/`chars`/`lines`) and
    /// show it in the mode indicator.
    fn caret_state_js(&mut self, call: &str) {
        let generation = self.caret_gen;
        self.caret_call(call, move |s, result| {
            if s.core.modeman.mode != KeyMode::Caret || s.caret_gen != generation {
                return;
            }
            if let Ok(serde_json::Value::String(state)) = result {
                s.state.caret_selection = ui::CaretSelection::from_js(&state);
            }
        });
    }

    /// The document of the frame of another origin the focus went into from document
    /// `from` of pane `pane` (`focused`), else the one the frames say has the focus or
    /// (`search`) the selection. `then` gets it, or None.
    fn caret_locate(
        &mut self,
        pane: i32,
        from: Doc,
        focused: bool,
        search: bool,
        then: impl FnOnce(&mut Shell, Option<Doc>) + 'static,
    ) {
        if !focused {
            return self.caret_find_frame(pane, search, then);
        }
        let at = Instant::now();
        let code = caret_code("remoteFrame()");
        let doc = from.clone();
        self.world_eval(pane, &doc, &code, Eval::reference(GROUP), move |s, r| {
            let object = r
                .ok()
                .and_then(|v| v["objectId"].as_str().map(str::to_string));
            let Some(object) = object else {
                return s.caret_find_frame(pane, search, then);
            };
            let params = serde_json::json!({"objectId": object});
            let session = from.session.clone();
            let to = from.session.as_deref();
            s.devtools_call(pane, to, "DOM.describeNode", params, move |s, r| {
                let frame = r
                    .ok()
                    .and_then(|v| v["node"]["frameId"].as_str().map(str::to_string));
                let doc = frame
                    .as_deref()
                    .map(|f| s.doc_of_frame(pane, session.as_deref(), f));
                tracing::debug!(pane, ?frame, ?doc, elapsed = ?at.elapsed(), "caret frame");
                let params = serde_json::json!({"objectGroup": GROUP});
                s.devtools_call(
                    pane,
                    session.as_deref(),
                    "Runtime.releaseObjectGroup",
                    params,
                    |_s, _r| {},
                );
                match doc {
                    Some(doc) => then(s, Some(doc)),
                    None => s.caret_find_frame(pane, search, then),
                }
            });
        });
    }

    /// Ask the document of every frame of another origin of pane `pane` at once which one
    /// has the focus (`search`: first the one holding the selection, the find's match);
    /// `then` gets it, or None.
    fn caret_find_frame(
        &mut self,
        pane: i32,
        search: bool,
        then: impl FnOnce(&mut Shell, Option<Doc>) + 'static,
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
        if docs.is_empty() {
            return then(self, None);
        }
        type Then = Box<dyn FnOnce(&mut Shell, Option<Doc>)>;
        let left = Rc::new(RefCell::new((
            docs.len(),
            Vec::new(),
            Some(Box::new(then) as Then),
        )));
        let at = Instant::now();
        for doc in docs {
            let left = left.clone();
            let id = doc.clone();
            self.world_eval(pane, &doc, PROBE_JS, Eval::VALUE, move |s, r| {
                let done = {
                    let mut l = left.borrow_mut();
                    l.0 -= 1;
                    match r {
                        Ok(serde_json::Value::String(a)) => l.1.push((id, a)),
                        Ok(v) => tracing::debug!(doc = ?id, "caret frame probe: {v}"),
                        Err(e) => tracing::debug!(doc = ?id, "caret frame probe: {e}"),
                    }
                    (l.0 == 0).then(|| (l.2.take(), choose_frame(&l.1, search), l.1.clone()))
                };
                if let Some((Some(then), found, answers)) = done {
                    tracing::debug!(pane, ?answers, ?found, elapsed = ?at.elapsed(), "caret frame probe");
                    then(s, found);
                }
            });
        }
    }

    /// Send `enable(from)` to document `doc` of pane `pane`, while the calls made meanwhile
    /// wait (`CaretTarget::Finding`); after a `frame-focus` on its way, as `enable` starts
    /// where the focus is.
    fn caret_enable(&mut self, pane: i32, doc: Doc, from: &str, search: bool) {
        let queue = match std::mem::take(&mut self.caret_target) {
            CaretTarget::Finding { queue, .. } => queue,
            _ => Vec::new(),
        };
        self.caret_target = CaretTarget::Finding {
            queue,
            pane,
            doc: doc.clone(),
        };
        let generation = self.caret_gen;
        let call = format!("enable({from})");
        self.after_frame_focus(
            pane,
            false,
            Box::new(move |s, _| {
                let at = doc.clone();
                s.caret_eval(pane, &at, &call, move |s, r| {
                    s.caret_enabled(generation, pane, doc, search, r)
                });
            }),
        );
    }

    /// `enable`'s answer from document `doc` of pane `pane`: caret mode runs there, and
    /// the calls that waited go to it; or the focus (or the search match) is in a frame of
    /// another origin, which is looked up and enabled in turn. No frame found: caret mode
    /// starts where it was asked after all (`enable('here')`).
    fn caret_enabled(
        &mut self,
        generation: u64,
        pane: i32,
        doc: Doc,
        search: bool,
        result: Result<serde_json::Value, String>,
    ) {
        if self.caret_gen != generation || self.core.modeman.mode != KeyMode::Caret {
            return;
        }
        let state = match result {
            Ok(v) => {
                if let Some(focused) = remote(&v) {
                    let from = doc.clone();
                    return self.caret_locate(pane, from, focused, search, move |s, found| {
                        if s.caret_gen != generation {
                            return;
                        }
                        match found {
                            Some(frame) => {
                                let call = if search { "true" } else { "false" };
                                s.caret_enable(pane, frame, call, search)
                            }
                            None => s.caret_enable(pane, doc, "'here'", search),
                        }
                    });
                }
                v
            }
            Err(e) => {
                tracing::debug!("caret: {e}");
                serde_json::Value::Null
            }
        };
        if let serde_json::Value::String(state) = &state {
            self.state.caret_selection = ui::CaretSelection::from_js(state);
            self.caret_installed = doc.is_top();
        }
        let queue = match std::mem::take(&mut self.caret_target) {
            CaretTarget::Finding { queue, .. } => queue,
            _ => Vec::new(),
        };
        self.caret_target = if doc.is_top() {
            CaretTarget::Page
        } else {
            CaretTarget::Frame { pane, doc }
        };
        for call in queue {
            call(self);
        }
    }

    /// Where caret mode starts: the text of the hint the caret target fired; else the
    /// active search match, selected, so `/word` Return `v` `y` copies it; else what the
    /// page script picks (`caret.js` `start`: a selection, the focused element, the first
    /// line of readable text in view), in the document the focus is in: the page's, a
    /// same-origin frame's or one of another origin (`caret_enabled`). Keys pressed before
    /// that is known wait for it (one DevTools round trip, the frame lookup's 2 ms more).
    pub(super) fn caret_enter(&mut self) {
        let (frame, start) = match self.caret_hint.take() {
            Some((frame, id)) => (frame, format!("{{hint:{id}}}")),
            None => (Doc::default(), self.search_to_selection().to_string()),
        };
        self.caret_gen += 1;
        self.state.caret_selection = ui::CaretSelection::Off;
        self.caret_target = CaretTarget::Page;
        self.caret_installed = false;
        let Some(pane) = self.current_id() else {
            return;
        };
        let search = start == "true";
        self.caret_enable(pane, frame, &start, search);
    }

    pub(super) fn caret_leave(&mut self) {
        self.state.caret_selection = ui::CaretSelection::Off;
        self.caret_gen += 1;
        match std::mem::take(&mut self.caret_target) {
            // Still starting: the calls that waited go; `disable` follows the `enable` sent
            // (a page or frame that sent caret mode on was not enabled, and ignores it).
            CaretTarget::Finding { pane, doc, .. } => {
                self.caret_eval(pane, &doc, "disable()", |_s, _r| {});
            }
            target => {
                self.caret_target = target;
                self.caret_js("disable()");
                self.caret_target = CaretTarget::Page;
            }
        }
        self.caret_installed = false;
    }

    /// `move-to-*` commands (caret mode only), repeated `count` times.
    pub(super) fn cmd_move_to(&mut self, name: &str, count: usize) {
        let call = match name {
            "move-to-next-char" => format!("move('forward','character',{count})"),
            "move-to-prev-char" => format!("move('backward','character',{count})"),
            "move-to-next-word" => format!("move('forward','word',{count})"),
            "move-to-end-of-word" => format!("move('forward','word',{count})"),
            "move-to-prev-word" => format!("move('backward','word',{count})"),
            "move-to-next-line" => format!("move('forward','line',{count})"),
            "move-to-prev-line" => format!("move('backward','line',{count})"),
            "move-to-start-of-line" => "move('backward','lineboundary',1)".to_string(),
            "move-to-end-of-line" => "move('forward','lineboundary',1)".to_string(),
            "move-to-start-of-next-block" => format!("move('forward','paragraph',{count})"),
            "move-to-start-of-prev-block" => format!("move('backward','paragraph',{count})"),
            "move-to-end-of-next-block" => {
                format!("move('forward','paragraphboundary',{count})")
            }
            "move-to-end-of-prev-block" => {
                format!("move('backward','paragraphboundary',{count})")
            }
            "move-to-start-of-document" => "toBoundary('start')".to_string(),
            "move-to-end-of-document" => "toBoundary('end')".to_string(),
            other => return self.error(format!("{other}: not implemented yet")),
        };
        self.caret_js(&call);
    }

    /// `selection-toggle [--line] [--on]` (`--on`: only start one, for the Shift-arrows),
    /// `selection-drop`, `selection-reverse`.
    pub(super) fn cmd_selection(&mut self, name: &str, line: bool, on: bool) {
        match name {
            "selection-toggle" => self.caret_state_js(&format!("toggleSelection({line}, {on})")),
            "selection-drop" => self.caret_state_js("dropSelection()"),
            "selection-reverse" => self.caret_js("reverseSelection()"),
            other => self.error(format!("{other}: not implemented yet")),
        }
    }

    /// `selection-follow [--tab]`: open the link under the selection.
    pub(super) fn cmd_selection_follow(&mut self, tab: bool) {
        self.caret_call("selectedLink()", move |s, result| match result {
            Ok(serde_json::Value::String(url)) => {
                if tab {
                    let private = s.cur_private();
                    let pos = s.new_tab_index(true);
                    s.open_tab_in(&url, false, pos, private);
                } else {
                    s.navigate(&url);
                }
            }
            Ok(_) => s.error("No link under the selection".into()),
            Err(e) => s.error(format!("selection-follow: {e}")),
        });
    }

    /// `yank selection [-s] [--keep]`: the page's current selection (any mode). As in
    /// qutebrowser, a yank leaves caret mode unless `--keep`. Outside caret mode with the
    /// focus in a cross-site frame, that frame's selection.
    pub(super) fn yank_selection(&mut self, primary: bool, quiet: bool, keep: bool) {
        self.caret_call("selectedText()", move |s, result| match result {
            Ok(v) if remote(&v).is_some() => {
                let Some(pane) = s.current_id() else {
                    return;
                };
                let focused = remote(&v) == Some(true);
                let top = Doc::default();
                s.caret_locate(pane, top, focused, false, move |s, found| match found {
                    Some(doc) => s.caret_eval(pane, &doc, "selectedText()", move |s, r| {
                        s.yanked(r, primary, quiet, keep)
                    }),
                    None => s.error("Nothing to yank".into()),
                });
            }
            r => s.yanked(r, primary, quiet, keep),
        });
    }

    /// The selected text `yank selection` asked for.
    fn yanked(
        &mut self,
        result: Result<serde_json::Value, String>,
        primary: bool,
        quiet: bool,
        keep: bool,
    ) {
        match result {
            Ok(serde_json::Value::String(text)) if !text.is_empty() => {
                let target = if primary {
                    "primary selection"
                } else {
                    "clipboard"
                };
                match clipboard_set(&text) {
                    Ok(()) => {
                        if !quiet {
                            let n = text.chars().count();
                            let chars = if n == 1 { "char" } else { "chars" };
                            self.info(format!("{n} {chars} yanked to {target}"));
                        }
                        if !keep {
                            let _ = self
                                .core
                                .modeman
                                .leave(KeyMode::Caret, "yank selected", true);
                            self.process_mode_events();
                        }
                    }
                    Err(e) => self.error(format!("Clipboard: {e}")),
                }
            }
            Ok(_) => self.error("Nothing to yank".into()),
            Err(e) => self.error(format!("yank selection: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chooses_the_focused_frame() {
        let a = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(s, k)| (s.to_string(), k.to_string()))
                .collect()
        };
        let answers = a(&[("S1", ""), ("S2", "selection"), ("S3", "focus")]);
        assert_eq!(choose_frame(&answers, false).as_deref(), Some("S3"));
        assert_eq!(choose_frame(&answers, true).as_deref(), Some("S2"));
        assert_eq!(
            choose_frame(&a(&[("S1", "focus")]), true).as_deref(),
            Some("S1")
        );
        assert_eq!(choose_frame(&a(&[("S1", ""), ("S2", "")]), false), None);
    }

    #[test]
    fn reads_remote_answers() {
        assert_eq!(remote(&json!("off")), None);
        assert_eq!(
            remote(&json!({"remote": true, "focused": true})),
            Some(true)
        );
        assert_eq!(
            remote(&json!({"remote": true, "focused": false})),
            Some(false)
        );
        assert_eq!(remote(&json!({"remote": false})), None);
    }
}
