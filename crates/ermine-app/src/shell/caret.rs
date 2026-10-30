//! Caret mode in the shell: entering/leaving `KeyMode::Caret` drives the page script
//! (`src/js/caret.js`), the `move-to-*` and `selection-*` commands map onto
//! `Selection.modify` granularities, `yank selection` and `selection-follow` read the
//! selection back through DevTools.

use super::*;

const CARET_JS: &str = include_str!("../js/caret.js");

impl Shell {
    fn caret_js(&self, call: &str) {
        self.eval_js(&format!("{CARET_JS}\n__ermine_caret.{call}"));
    }

    /// Run a caret call and hand its answer to `callback`; the calls answer Promises (they
    /// wait for `enable`), so DevTools awaits them.
    fn caret_call(
        &mut self,
        call: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        let Some(id) = self.current_id() else {
            return callback(self, Err("no tab".into()));
        };
        let code = format!("{CARET_JS}\n__ermine_caret.{call}");
        self.devtools_call_in(
            id,
            "Runtime.evaluate",
            serde_json::json!({"expression": code, "returnByValue": true, "awaitPromise": true}),
            callback,
        );
    }

    /// Run a caret call that answers the selection state (`off`/`chars`/`lines`) and
    /// show it in the mode indicator.
    fn caret_state_js(&mut self, call: &str) {
        self.caret_call(call, |s, result| {
            if s.core.modeman.mode != KeyMode::Caret {
                return;
            }
            if let Ok(serde_json::Value::String(state)) = result {
                s.state.caret_selection = ui::CaretSelection::from_js(&state);
            }
        });
    }

    /// Where caret mode starts: the text of the hint the caret target fired; else the
    /// active search match, selected, so `/word` Return `v` `y` copies it; else what the
    /// page script picks (`caret.js` `start`: a selection, the focused element, the first
    /// line of readable text in view).
    pub(super) fn caret_enter(&mut self) {
        let start = match self.caret_hint.take() {
            Some(id) => format!("{{hint:{id}}}"),
            None => self.search_to_selection().to_string(),
        };
        self.state.caret_selection = ui::CaretSelection::Off;
        self.caret_state_js(&format!("enable({start})"));
    }

    pub(super) fn caret_leave(&mut self) {
        self.state.caret_selection = ui::CaretSelection::Off;
        self.caret_js("disable()");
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
                    let pos = s.new_tab_index(true);
                    s.open_tab(&url, false, pos);
                } else {
                    s.navigate(&url);
                }
            }
            Ok(_) => s.error("No link under the selection".into()),
            Err(e) => s.error(format!("selection-follow: {e}")),
        });
    }

    /// `yank selection [-s] [--keep]`: the page's current selection (any mode). As in
    /// qutebrowser, a yank leaves caret mode unless `--keep`.
    pub(super) fn yank_selection(&mut self, primary: bool, quiet: bool, keep: bool) {
        self.caret_call("selectedText()", move |s, result| match result {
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
                            s.info(format!("{n} {chars} yanked to {target}"));
                        }
                        if !keep {
                            let _ = s.core.modeman.leave(KeyMode::Caret, "yank selected", true);
                            s.process_mode_events();
                        }
                    }
                    Err(e) => s.error(format!("Clipboard: {e}")),
                }
            }
            Ok(_) => s.error("Nothing to yank".into()),
            Err(e) => s.error(format!("yank selection: {e}")),
        });
    }
}
