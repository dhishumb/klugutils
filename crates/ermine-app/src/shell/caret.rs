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

    pub(super) fn caret_enter(&mut self) {
        self.caret_js("enable()");
    }

    pub(super) fn caret_leave(&mut self) {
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

    pub(super) fn cmd_selection(&mut self, name: &str, line: bool) {
        match name {
            "selection-toggle" => self.caret_js(&format!("toggleSelection({line})")),
            "selection-drop" => self.caret_js("dropSelection()"),
            "selection-reverse" => self.caret_js("reverseSelection()"),
            other => self.error(format!("{other}: not implemented yet")),
        }
    }

    /// `selection-follow [--tab]`: open the link under the selection.
    pub(super) fn cmd_selection_follow(&mut self, tab: bool) {
        let code = format!("{CARET_JS}\n__ermine_caret.selectedLink()");
        self.eval_js_result(&code, move |s, result| match result {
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

    /// `yank selection [-s]`: the page's current selection (any mode).
    pub(super) fn yank_selection(&mut self, primary: bool, quiet: bool) {
        let code = format!("{CARET_JS}\n__ermine_caret.selectedText()");
        self.eval_js_result(&code, move |s, result| match result {
            Ok(serde_json::Value::String(text)) if !text.is_empty() => {
                let target = if primary { "primary selection" } else { "clipboard" };
                match clipboard_set(&text) {
                    Ok(()) => {
                        if !quiet {
                            s.info(format!(
                                "{} chars yanked to {target}",
                                text.chars().count()
                            ));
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
