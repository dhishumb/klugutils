//! Multi-line fields (the body, GraphQL variables, the pre / post
//! scripts and tests, the checks, the request vars, the docs) in the
//! shared vim `Buffer`, drawn over the request pane. The Vars sub-tab is
//! edited as `.bru` blocks (`vars:pre-request` / `vars:post-response`)
//! and parsed back on `:w`.
//!
//! The Profiles view's raw mode is the pattern: a host-persisted scratch
//! buffer, the grammar by content (`json` / `graphql` / `js` / `py` /
//! `xml` / `html` / `txt`); `:w` writes the text back into the field
//! (and marks the request tab dirty), `:wq` / `:x` write and close,
//! `q` / `Esc` / `:q` close a clean buffer, `:q!` discards. `=` in normal
//! mode re-indents JSON at 2 spaces (`json::pretty`, key order kept).
//! A JSON field that doesn't parse is still written - a body with
//! `{{VAR}}` placeholders is legitimately "invalid" - and the status says
//! where the first error is.

use crossterm::event::{Event, KeyCode, KeyModifiers};
use kludge_buffer::{Buffer, ESC_DIRTY_MSG, EditOutcome, StatusKind as BufStatus};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{BodyKind, EditTarget, HttpTab, ScriptLang, StatusKind, json};

/// An open multi-line field editor.
pub(crate) struct BodyEdit {
    pub target: EditTarget,
    /// `EditTarget::Inherited`: whose settings these are.
    pub settings: Option<crate::inherit::SettingsFor>,
    pub buffer: Box<Buffer>,
    /// The field holds JSON: `:w` validates it.
    pub json: bool,
    pub ext: &'static str,
}

/// The grammar for a raw body of content type `ct`.
fn ext_for_content_type(ct: &str) -> &'static str {
    let ct = ct.to_ascii_lowercase();
    if ct.contains("json") {
        "json"
    } else if ct.contains("xml") {
        "xml"
    } else if ct.contains("html") {
        "html"
    } else if ct.contains("javascript") {
        "js"
    } else if ct.contains("yaml") {
        "yaml"
    } else {
        "txt"
    }
}

fn lang_ext(l: ScriptLang) -> &'static str {
    match l {
        ScriptLang::Js => "js",
        ScriptLang::Python => "py",
    }
}

impl HttpTab {
    fn field_text(&self, target: EditTarget) -> Option<&str> {
        Some(match target {
            EditTarget::Body => &self.body,
            EditTarget::BodyVariables => &self.body_variables,
            EditTarget::PreScript => &self.pre_script,
            EditTarget::PostScript => &self.post_script,
            EditTarget::Asserts => &self.asserts,
            EditTarget::TestsScript => &self.tests,
            EditTarget::Docs => &self.notes,
            _ => return None,
        })
    }

    fn field_mut(&mut self, target: EditTarget) -> Option<&mut String> {
        Some(match target {
            EditTarget::Body => &mut self.body,
            EditTarget::BodyVariables => &mut self.body_variables,
            EditTarget::PreScript => &mut self.pre_script,
            EditTarget::PostScript => &mut self.post_script,
            EditTarget::Asserts => &mut self.asserts,
            EditTarget::TestsScript => &mut self.tests,
            EditTarget::Docs => &mut self.notes,
            _ => return None,
        })
    }

    /// `(ext, is_json, label)` for the field.
    fn field_kind(&self, target: EditTarget) -> (&'static str, bool, &'static str) {
        match target {
            EditTarget::Body => match self.body_kind {
                BodyKind::Json => ("json", true, "body"),
                BodyKind::GraphQL => ("graphql", false, "query"),
                _ => {
                    let ext = ext_for_content_type(&self.body_content_type);
                    (ext, ext == "json", "body")
                }
            },
            EditTarget::BodyVariables => ("json", true, "variables"),
            EditTarget::PreScript => (lang_ext(self.pre_lang), false, "pre-request"),
            EditTarget::PostScript => (lang_ext(self.post_lang), false, "post-response"),
            EditTarget::Asserts => ("txt", false, "checks"),
            EditTarget::TestsScript => (lang_ext(self.post_lang), false, "tests"),
            EditTarget::Vars => ("bru", false, "vars"),
            EditTarget::Docs => ("md", false, "docs"),
            EditTarget::Inherited => ("bru", false, "settings"),
            _ => ("txt", false, "field"),
        }
    }

    /// Open `target` (a multi-line field) in the vim buffer.
    pub(crate) fn open_body_editor(&mut self, target: EditTarget) {
        let text = if target == EditTarget::Vars {
            crate::import::bruno::request_vars_text(&self.vars_pre, &self.vars_post)
        } else {
            let Some(text) = self.field_text(target).map(str::to_string) else {
                return;
            };
            text
        };
        let (ext, json, label) = self.field_kind(target);
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{label}.{ext}]"),
            text,
        ));
        buffer.syntax_ext = Some(ext.to_string());
        self.body_edit = Some(BodyEdit {
            target,
            settings: None,
            buffer,
            json,
            ext,
        });
    }

    /// The tree's `e`: a collection's / folder's settings as `.bru` text.
    pub(crate) fn open_settings_editor(
        &mut self,
        target: crate::inherit::SettingsFor,
        text: String,
    ) {
        let label = if target.folder.is_empty() {
            target.col.clone()
        } else {
            format!("{}/{}", target.col, target.folder)
        };
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{label} settings.bru]"),
            text,
        ));
        buffer.syntax_ext = Some("txt".to_string());
        self.body_edit = Some(BodyEdit {
            target: EditTarget::Inherited,
            settings: Some(target),
            buffer,
            json: false,
            ext: "bru",
        });
    }

    /// A key or paste while the editor is open.
    pub(crate) fn body_edit_event(&mut self, event: &Event) {
        let Some(mut ed) = self.body_edit.take() else {
            return;
        };
        if let Event::Key(key) = event
            && key.is_press()
        {
            let settled = ed.buffer.is_normal_mode()
                && !ed.buffer.has_pending_input()
                && key.modifiers == KeyModifiers::NONE;
            if key.code == KeyCode::Enter {
                let write = match ed.buffer.command.as_deref().map(str::trim) {
                    Some(":w") | Some(":write") => Some(false),
                    Some(":wq") | Some(":x") => Some(true),
                    _ => None,
                };
                if let Some(close) = write {
                    ed.buffer.command = None;
                    self.body_edit_write(ed, close);
                    return;
                }
            }
            if settled && key.code == KeyCode::Char('=') {
                self.body_edit_format(&mut ed);
                self.body_edit = Some(ed);
                return;
            }
            if settled && key.code == KeyCode::Char('q') {
                if ed.buffer.has_unsaved_changes() {
                    ed.buffer.status = Some((ESC_DIRTY_MSG.into(), BufStatus::Error));
                    self.body_edit = Some(ed);
                }
                return;
            }
        }
        match ed.buffer.handle_event_closing_on_esc(event) {
            EditOutcome::Quit { force: true } => {
                self.set_status("edits discarded".into(), StatusKind::Info)
            }
            EditOutcome::Quit { force: false } => {}
            _ => self.body_edit = Some(ed),
        }
    }

    /// `=`: re-indent the buffer's JSON at 2 spaces.
    fn body_edit_format(&mut self, ed: &mut BodyEdit) {
        let text = ed.buffer.text();
        match json::pretty(&text) {
            Some(p) if p.text == text => ed.buffer.set_status_info("already formatted"),
            Some(p) => {
                ed.buffer.set_text_edited(&p.text);
                ed.buffer.set_status_info("formatted (2 spaces)");
            }
            None => {
                let why = json::error_at(&text).unwrap_or_default();
                ed.buffer.status = Some((format!("= formats JSON: {why}"), BufStatus::Error));
            }
        }
    }

    /// `:w` / `:wq`: the text back into the field (the request tab is
    /// dirty when it changed), validated when it is JSON.
    fn body_edit_write(&mut self, mut ed: BodyEdit, close: bool) {
        let text = ed.buffer.text();
        if let Some(set) = ed.settings.clone() {
            match self.apply_settings_text(&set, &text) {
                Ok(msg) => {
                    self.set_status(msg, StatusKind::Info);
                    if close {
                        return;
                    }
                    ed.buffer.original_text = text;
                    ed.buffer.dirty = false;
                    ed.buffer.set_status_info("saved");
                }
                Err(why) => {
                    ed.buffer.status = Some((why.clone(), BufStatus::Error));
                    self.set_status(why, StatusKind::Error);
                }
            }
            self.body_edit = Some(ed);
            return;
        }
        let target = ed.target;
        let changed = if target == EditTarget::Vars {
            match crate::import::bruno::parse_request_vars(&text) {
                Ok((pre, post)) => {
                    let changed = pre != self.vars_pre || post != self.vars_post;
                    self.vars_pre = pre;
                    self.vars_post = post;
                    changed
                }
                Err(why) => {
                    ed.buffer.status = Some((format!("not applied: {why}"), BufStatus::Error));
                    self.set_status(format!("vars not applied: {why}"), StatusKind::Error);
                    self.body_edit = Some(ed);
                    return;
                }
            }
        } else {
            let changed = self.field_text(target).is_some_and(|t| t != text);
            if let Some(f) = self.field_mut(target) {
                f.clone_from(&text);
            }
            changed
        };
        if changed {
            self.dirty = true;
        }
        let bad = if ed.json && !text.trim().is_empty() {
            json::error_at(&text)
        } else {
            None
        };
        let (_, _, label) = self.field_kind(target);
        match &bad {
            Some(why) => self.set_status(
                format!("{label} saved, but it is not valid JSON: {why}"),
                StatusKind::Error,
            ),
            None if changed => self.set_status(format!("{label} applied"), StatusKind::Info),
            None => self.set_status(format!("{label}: no changes"), StatusKind::Info),
        }
        if close {
            return;
        }
        ed.buffer.original_text = text;
        ed.buffer.dirty = false;
        match bad {
            Some(why) => {
                ed.buffer.status = Some((format!("saved; invalid JSON at {why}"), BufStatus::Error))
            }
            None => ed.buffer.set_status_info("applied"),
        }
        self.body_edit = Some(ed);
    }

    /// The editor over the request pane: a hint row where the sub-tabs
    /// were, then the buffer (which draws its own border and modeline).
    pub(crate) fn render_body_edit(&mut self, frame: &mut Frame, area: Rect) {
        let Some(ed) = self.body_edit.as_mut() else {
            return;
        };
        let [hint, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        let name = ed
            .buffer
            .path
            .to_string_lossy()
            .trim_matches(['[', ']'])
            .to_string();
        let line = Line::from(vec![
            Span::styled(
                format!(" edit {name} ({}) ", ed.ext),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightGreen)
                    .bold(),
            ),
            Span::styled(
                "  :w apply  :wq apply+close  = format JSON  q/Esc close",
                Style::default().fg(Color::DarkGray),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), hint);
        ed.buffer.render_with_focus(frame, body, true);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kludge_storage::KvStore;
    use kludge_tab_api::Tab;

    use super::*;
    use crate::test_support::{MemKv, keys, screen, tab_with_requests};
    use crate::{Pane, REQUEST_TABS};

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// A tab on its Body sub-tab with a JSON body.
    fn json_tab(rt: &tokio::runtime::Runtime, body: &str) -> HttpTab {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(rt, kv, 1);
        keys(&mut t, "j\n]LL");
        assert_eq!(
            (t.focused, REQUEST_TABS[t.request_tab]),
            (Pane::Request, "Body")
        );
        t.body_kind = BodyKind::Json;
        t.body = body.to_string();
        t
    }

    fn status(t: &HttpTab) -> String {
        t.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
    }

    #[test]
    fn equals_pretty_prints_and_w_writes_back() {
        let rt = rt();
        let mut t = json_tab(&rt, r#"{"a":1,"b":[1,2]}"#);
        keys(&mut t, "e");
        let ed = t.body_edit.as_ref().expect("the buffer is open");
        assert_eq!((ed.ext, ed.json), ("json", true));
        // Drawn the size of the request pane, not a box.
        let s = screen(&mut t, 120, 40);
        assert!(s.contains("edit body.json (json)"), "{s}");
        keys(&mut t, "=");
        let pretty = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ]\n}";
        assert_eq!(t.body_edit.as_ref().unwrap().buffer.text(), pretty);
        assert_eq!(t.body, r#"{"a":1,"b":[1,2]}"#, "not written until :w");
        keys(&mut t, ":w\n");
        assert_eq!(t.body, pretty);
        assert!(t.dirty, "the request tab has unsaved edits");
        assert!(t.body_edit.is_some(), ":w keeps it open");
        keys(&mut t, ":q\n");
        assert!(t.body_edit.is_none() && !t.captures_input());
    }

    #[test]
    fn a_multi_line_paste_lands_intact() {
        let rt = rt();
        let mut t = json_tab(&rt, "");
        let pasted = "{\n  \"name\": \"x\",\n  \"tags\": [\n    \"a\"\n  ]\n}";
        keys(&mut t, "ei");
        t.handle_event(&Event::Paste(pasted.into()));
        keys(&mut t, "\x1b:wq\n");
        assert!(t.body_edit.is_none());
        assert_eq!(t.body, pasted);
    }

    /// A normal-mode paste lands after the cursor and `u` (which the host
    /// hands to the buffer) takes it back.
    #[test]
    fn a_paste_undoes_with_u() {
        let rt = rt();
        let mut t = json_tab(&rt, "{}");
        keys(&mut t, "e");
        t.handle_event(&Event::Paste("\"a\":1".into()));
        assert_eq!(t.body_edit.as_ref().unwrap().buffer.text(), "{\"a\":1}");
        keys(&mut t, "u");
        assert_eq!(t.body_edit.as_ref().unwrap().buffer.text(), "{}");
        // The real terminal cursor: none in normal mode, on the typed
        // cell in insert mode.
        let cur =
            |t: &mut HttpTab| kludge_tab_api::cursor::cursor_of(120, 40, |f| t.render(f, f.area()));
        assert_eq!(cur(&mut t), None);
        keys(&mut t, "a");
        assert!(cur(&mut t).is_some(), "insert mode places the cursor");
    }

    #[test]
    fn invalid_json_is_saved_and_flagged_with_a_position() {
        let rt = rt();
        let mut t = json_tab(&rt, "");
        keys(&mut t, "ei");
        t.handle_event(&Event::Paste("{\n  \"id\": {{ID}}\n}".into()));
        keys(&mut t, "\x1b:w\n");
        assert_eq!(t.body, "{\n  \"id\": {{ID}}\n}", "saved as typed");
        let st = status(&t);
        assert!(
            st.contains("not valid JSON") && st.contains("line 2 col"),
            "{st}"
        );
        // `=` refuses and says why, text untouched.
        keys(&mut t, "=");
        let ed = t.body_edit.as_ref().unwrap();
        assert!(
            ed.buffer
                .status
                .as_ref()
                .is_some_and(|s| s.0.contains("line 2 col"))
        );
        assert_eq!(ed.buffer.text(), t.body);
        // Esc on a clean buffer closes it.
        keys(&mut t, "\x1b");
        assert!(t.body_edit.is_none());
    }

    #[test]
    fn scripts_and_graphql_get_their_grammar() {
        let rt = rt();
        let mut t = json_tab(&rt, "");
        t.body_kind = BodyKind::GraphQL;
        keys(&mut t, "e");
        assert_eq!(t.body_edit.as_ref().unwrap().ext, "graphql");
        keys(&mut t, ":q\n");
        keys(&mut t, "v");
        assert_eq!(t.body_edit.as_ref().unwrap().ext, "json");
        keys(&mut t, ":q\n");
        keys(&mut t, "LLL");
        assert_eq!(REQUEST_TABS[t.request_tab], "Scripts");
        t.pre_lang = ScriptLang::Python;
        keys(&mut t, "e");
        assert_eq!(t.body_edit.as_ref().unwrap().ext, "py");
    }

    #[test]
    fn raw_bodies_pick_their_grammar_from_the_content_type() {
        assert_eq!(
            ext_for_content_type("application/json; charset=utf-8"),
            "json"
        );
        assert_eq!(ext_for_content_type("text/xml"), "xml");
        assert_eq!(ext_for_content_type("text/plain"), "txt");
    }
}
