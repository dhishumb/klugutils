//! The response view: a windowed, foldable, searchable body.
//!
//! `RespDoc` is built once per response, on the send worker (never on
//! the render path): the display text (JSON pretty-printed at 2 spaces,
//! key order kept - `json::pretty`), the byte offset of every line, and
//! the JSON fold ranges. Nothing materialises the body as lines: a frame
//! walks `rows(top, n)` - the visible rows from `top`, skipping closed
//! folds through `HiddenRows` - the way the Git review view's
//! `Document::rows` does, and `RespView::built` counts the rows made.
//!
//! `RespView` is per request tab (it rides in the slot next to the
//! response): the cursor (row + column), top row, horizontal scroll, the
//! fold state (the editor's `kludge_buffer::folds::FoldState`, so `za` /
//! `zM` / `zR` mean the same), the `v` / `V` selection, the search and
//! whether the view is full size (`f`).
//!
//! The model (`RespDoc` = `kludge_buffer::json_view::JsonDoc`, the
//! `DocView` inside `RespView`), the row painter and the read-only vim
//! vocabulary (`DocView::handle_key`: motions, counts, `v` / `V` / `y` /
//! `yy` / `Y`, `/` `?` `n` `N`) are shared with the Cloud tab's detail
//! pane; the response's own keys (sub-tabs, `f`, `D` / `+`, `.` / `x` /
//! `o` / `s`, `yh` / `yc`) stay here.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use kludge_tab_api::{Form, FormOutcome, TabAction};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::{HttpTab, Pane, RESPONSE_TABS, ResponseState, StatusKind, pane_colors};

use kludge_buffer::json_view::{DocKey, DocView, hits_message};

/// A response body laid out for the view: the shared
/// `kludge_buffer::json_view::JsonDoc` (the Cloud tab's detail uses it too).
pub(crate) type RespDoc = kludge_buffer::json_view::JsonDoc;

/// What a `RespView` shows and where, per request tab: the shared
/// `DocView` (cursor, folds, search, `V`, `f`, the `/` input; `Deref`s to
/// it) plus the HTTP-only tools.
#[derive(Default)]
pub(crate) struct RespView {
    pub core: DocView,
    /// `.`: a JSON path being typed.
    pub filter_input: Option<String>,
    /// The `.` filter in force (its body replaces the response's).
    pub filter: Option<crate::resp_tools::Filter>,
    /// `D`: the diff against an example, in the body's place.
    pub diff: Option<crate::resp_tools::DiffView>,
    /// `y` off the Body sub-tab: `yh` / `yc` may follow.
    pub y_pending: bool,
}

impl std::ops::Deref for RespView {
    type Target = DocView;
    fn deref(&self) -> &DocView {
        &self.core
    }
}

impl std::ops::DerefMut for RespView {
    fn deref_mut(&mut self) -> &mut DocView {
        &mut self.core
    }
}

impl RespView {
    /// A fresh view over `doc`, keeping `full` (a re-send stays full size).
    pub(crate) fn for_doc(doc: &RespDoc, full: bool) -> Self {
        Self {
            core: DocView::for_doc(doc, full),
            ..Self::default()
        }
    }
}

impl HttpTab {
    /// The finished response's laid-out body, if any.
    pub(crate) fn resp_doc(&self) -> Option<Arc<RespDoc>> {
        if let Some(f) = self.resp_view.filter.as_ref().and_then(|f| f.doc.clone()) {
            return Some(f);
        }
        self.base_doc()
    }

    /// The response's own laid-out body (a stream's so far), unfiltered.
    pub(crate) fn base_doc(&self) -> Option<Arc<RespDoc>> {
        match &self.response {
            ResponseState::Done(d) => Some(d.doc.clone()),
            ResponseState::Streaming(s) => Some(s.doc.clone()),
            _ => None,
        }
    }

    /// Whether the response view is taking keys it would otherwise not
    /// see (full size - `q` closes it - or a `/` query being typed).
    pub(crate) fn resp_captures(&self) -> bool {
        self.resp_view.full
            || self.resp_view.input.is_some()
            || self.resp_view.filter_input.is_some()
            || self.resp_view.diff.is_some()
            || self.resp_form.is_some()
    }

    /// The Body sub-tab of a response has the keys: a vim viewer, so digits
    /// are counts and `?` searches back (`Tab::claims_digit_key` /
    /// `claims_help_key`).
    pub(crate) fn resp_viewer_focused(&self) -> bool {
        self.focused == Pane::Response
            && self.ws_session.is_none()
            && RESPONSE_TABS[self.response_tab] == "Body"
            && self.resp_doc().is_some()
            && self.resp_view.diff.is_none()
            && self.resp_form.is_none()
    }

    /// A key for the response pane (not WS). Returns whether it was used.
    /// The response's own keys go first (sub-tabs, full size, `D` / `+`
    /// examples, `.` / `x` / `o` / `s`, `yh` / `yc`); the Body answers the
    /// shared read-only vim vocabulary (`DocView::handle_key`).
    pub(crate) fn resp_key(&mut self, key: KeyEvent) -> bool {
        let code = key.code;
        if self.resp_view.filter_input.is_some() {
            self.filter_input_key(key);
            return true;
        }
        // A streamed body: `Esc` stops it.
        if code == KeyCode::Esc && self.stop_stream() {
            return true;
        }
        if self.resp_view.diff.is_some() && self.diff_key(code) {
            return true;
        }
        // A `/` / `?` query being typed owns every key.
        if self.resp_view.input.is_some() {
            if let Some(doc) = self.resp_doc() {
                if let DocKey::Hits { query, count } = self.resp_view.handle_key(&doc, &key) {
                    self.note_hits(&query, count);
                }
            } else {
                self.resp_view.input = None;
            }
            return true;
        }
        // `yh` / `yc`: the headers / the request as curl (off the Body
        // sub-tab too, where `y` means nothing else).
        let y_pending = self.resp_view.y_pending || self.resp_view.core.keys.pending() == Some('y');
        if y_pending {
            match code {
                KeyCode::Char('h') => {
                    self.resp_view.y_pending = false;
                    self.resp_view.core.keys.clear_pending();
                    self.copy_headers();
                    return true;
                }
                KeyCode::Char('c') => {
                    self.resp_view.y_pending = false;
                    self.resp_view.core.keys.clear_pending();
                    self.copy_as_curl();
                    return true;
                }
                KeyCode::Char('C') => {
                    self.resp_view.y_pending = false;
                    self.resp_view.core.keys.clear_pending();
                    self.start_codegen();
                    return true;
                }
                _ if self.resp_view.y_pending => {
                    self.resp_view.y_pending = false;
                    return true;
                }
                _ => {}
            }
        }
        let busy = self.resp_view.core.keys.is_pending();
        let view = &mut self.resp_view;
        if !busy {
            match code {
                KeyCode::Char('f') => {
                    view.full = !view.full;
                    if view.full {
                        self.focused = Pane::Response;
                    }
                    return true;
                }
                KeyCode::Char('q') | KeyCode::Esc if view.full && !view.selecting() => {
                    view.full = false;
                    return true;
                }
                KeyCode::Char('H') | KeyCode::BackTab => {
                    self.response_tab =
                        (self.response_tab + RESPONSE_TABS.len() - 1) % RESPONSE_TABS.len();
                    return true;
                }
                KeyCode::Char('L') | KeyCode::Tab => {
                    self.response_tab = (self.response_tab + 1) % RESPONSE_TABS.len();
                    return true;
                }
                KeyCode::Char('Y') => {
                    self.copy_body();
                    return true;
                }
                KeyCode::Char('D') if matches!(self.response, ResponseState::Done(_)) => {
                    self.start_diff();
                    return true;
                }
                KeyCode::Char('+') if matches!(self.response, ResponseState::Done(_)) => {
                    self.start_save_example();
                    return true;
                }
                KeyCode::Char('y') if RESPONSE_TABS[self.response_tab] != "Body" => {
                    // Only `yh` / `yc` mean something off the Body sub-tab.
                    view.y_pending = true;
                    return true;
                }
                _ => {}
            }
        }
        if RESPONSE_TABS[self.response_tab] != "Body" {
            return false;
        }
        let Some(doc) = self.resp_doc() else {
            return false;
        };
        if !busy {
            match code {
                KeyCode::Home => {
                    let view = &mut self.resp_view;
                    view.cursor = 0;
                    view.top = 0;
                    view.core.keys.col = 0;
                    return true;
                }
                KeyCode::End => {
                    self.resp_view.to_end(&doc);
                    return true;
                }
                KeyCode::Char('.') if doc.json => {
                    self.start_filter();
                    return true;
                }
                KeyCode::Char('x') if doc.json => {
                    self.start_extract(&doc);
                    return true;
                }
                KeyCode::Char('o') => {
                    self.open_response_scratch(&doc);
                    return true;
                }
                KeyCode::Char('s') => {
                    self.start_save_response(&doc);
                    return true;
                }
                _ => {}
            }
        }
        match self.resp_view.handle_key(&doc, &key) {
            DocKey::Copy { text, lines } => self.clip_set(&text, &format!("{lines} line(s)")),
            DocKey::CopyAll => self.copy_body(),
            DocKey::Hits { query, count } => self.note_hits(&query, count),
            DocKey::NoSearch => self.set_status("no search: / first".into(), StatusKind::Info),
            DocKey::Pass if code == KeyCode::Esc => {
                if self.resp_view.search.take().is_none() {
                    self.clear_filter();
                }
            }
            DocKey::Pass => return false,
            DocKey::Done | DocKey::Chord(..) => {}
        }
        true
    }
    fn note_hits(&mut self, q: &str, n: Option<(usize, usize)>) {
        match hits_message(q, n) {
            Ok(m) => self.set_status(m, StatusKind::Info),
            Err(m) => self.set_status(m, StatusKind::Error),
        }
    }

    /// Put `text` on the clipboard and say what went there.
    pub(crate) fn clip_set(&mut self, text: &str, what: &str) {
        match self.clip.set(text) {
            Ok(()) => self.set_status(format!("yanked {what}"), StatusKind::Info),
            Err(e) => self.set_status(format!("yank {what}: {e}"), StatusKind::Error),
        }
    }

    fn copy_headers(&mut self) {
        let ResponseState::Done(d) = &self.response else {
            self.set_status("no response yet".into(), StatusKind::Info);
            return;
        };
        let text: String = d
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}\n"))
            .collect();
        let n = d.headers.len();
        self.clip_set(&text, &format!("{n} header(s)"));
    }

    fn copy_body(&mut self) {
        let Some(doc) = self.resp_doc() else {
            self.set_status("no response yet".into(), StatusKind::Info);
            return;
        };
        let size = crate::format_size(doc.text.len());
        self.clip_set(&doc.text, &format!("body ({size})"));
    }

    /// `o`: the body in the Editor tab, as a scratch buffer.
    fn open_response_scratch(&mut self, doc: &RespDoc) {
        let name = match &self.response {
            ResponseState::Done(d) => {
                let path = crate::split_url_parts(&d.url).path;
                format!("response {} {} {}", d.status, d.method, path)
            }
            _ => "response".into(),
        };
        self.pending = Some(TabAction::OpenScratch {
            name: name.trim().to_string(),
            text: doc.text.clone(),
            ext: doc.ext.to_string(),
        });
    }

    /// `s`: ask for a path (the compact form), then write off the key path.
    fn start_save_response(&mut self, doc: &RespDoc) {
        let default = format!("response.{}", doc.ext);
        self.resp_form = Some(Form::new("save response body", "save").field("path", &default));
        self.resp_form_kind = crate::resp_tools::RespFormKind::Save;
    }

    /// A key while the save form is open.
    pub(crate) fn resp_form_key(&mut self, key: KeyEvent) {
        let Some(mut form) = self.resp_form.take() else {
            return;
        };
        match form.handle_key(&key) {
            FormOutcome::Continue => self.resp_form = Some(form),
            FormOutcome::Cancel => {}
            FormOutcome::Submit => self.submit_resp_form(form),
        }
    }

    /// `s`'s form: write the body to a new file, off the key path.
    pub(crate) fn submit_save_form(&mut self, form: &Form) {
        let raw = form.value(0).trim().to_string();
        if raw.is_empty() {
            self.set_status("a path, please".into(), StatusKind::Error);
            self.resp_form = Some(form.clone());
            return;
        }
        let Some(doc) = self.resp_doc() else { return };
        let path = self.ctx.cwd().join(&raw);
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-http-save".into())
            .spawn(move || {
                let _ = tx.send(write_new(&path, &doc.text));
            });
        match started {
            Ok(_) => self.resp_io = Some(rx),
            Err(e) => self.set_status(format!("save: {e}"), StatusKind::Error),
        }
    }

    /// A finished `s` write, merged in `poll`.
    pub(crate) fn drain_resp_io(&mut self) -> bool {
        let Some(rx) = self.resp_io.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(msg)) => self.set_status(msg, StatusKind::Info),
            Ok(Err(msg)) => self.set_status(msg, StatusKind::Error),
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
        self.resp_io = None;
        true
    }

    /// The Body sub-tab: the windowed rows, the search count in the title
    /// and the `/` prompt on the last row.
    pub(crate) fn render_resp_body(&mut self, frame: &mut Frame, area: Rect, doc: &RespDoc) {
        let focused = self.focused == Pane::Response;
        let (border, _) = pane_colors(focused);
        let v = &self.resp_view;
        let mut title = format!(" L{}/{} ", v.cursor + 1, doc.lines());
        if doc.json {
            title.push_str("json ");
        }
        title.push_str(v.mode_label());
        title.push(' ');
        if let (Some(s), Some((i, n))) = (&v.search, v.search_count()) {
            title.push_str(&format!("| /{} {i}/{n} ", s.query));
        }
        if let Some(f) = &v.filter {
            title.push_str(&format!("| filter {} ", f.path));
        }
        if v.full {
            title.push_str("| full size: f/q back ");
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let prompt = self.resp_view.input.is_some() || self.resp_view.filter_input.is_some();
        let h = (inner.height as usize).saturating_sub(prompt as usize);
        let width = inner.width as usize;
        self.resp_view.scroll_to_cursor_in(doc, h, width);
        let v = &self.resp_view;
        let lines = v.body_lines(doc, h, width, focused, false);
        let body_area = Rect {
            height: h as u16,
            ..inner
        };
        frame.render_widget(Paragraph::new(lines), body_area);
        if let Some(q) = &v.filter_input {
            let r = Rect {
                y: inner.y + h as u16,
                height: 1,
                ..inner
            };
            let line = Line::from(vec![
                Span::styled("filter ", Style::default().fg(Color::LightMagenta)),
                Span::raw(q.clone()),
                kludge_tab_api::cursor_mark(),
                Span::styled(
                    "  Enter apply (. = all) | Esc cancel",
                    Style::default().fg(Color::DarkGray),
                ),
            ]);
            kludge_tab_api::place_cursor_at_mark(frame, r, std::slice::from_ref(&line), false);
            frame.render_widget(Paragraph::new(line), r);
        }
        if let Some(q) = &v.input {
            let r = Rect {
                y: inner.y + h as u16,
                height: 1,
                ..inner
            };
            let line = Line::from(vec![
                Span::styled("/", Style::default().fg(Color::LightMagenta)),
                Span::raw(q.clone()),
                kludge_tab_api::cursor_mark(),
                Span::styled(
                    "  Enter search | Esc cancel",
                    Style::default().fg(Color::DarkGray),
                ),
            ]);
            kludge_tab_api::place_cursor_at_mark(frame, r, std::slice::from_ref(&line), false);
            frame.render_widget(Paragraph::new(line), r);
        }
    }

    /// The save form, centred on the tab.
    pub(crate) fn render_resp_form(&self, frame: &mut Frame, area: Rect) {
        if let Some(f) = &self.resp_form {
            f.render(frame, area);
        }
    }
}

/// Write `text` to a new file at `path` (never over an existing one).
pub(crate) fn write_new(path: &std::path::Path, text: &str) -> Result<String, String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    Ok(format!(
        "saved {} ({})",
        path.display(),
        crate::format_size(text.len())
    ))
}

/// Plan test 7: the response view.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossterm::event::KeyCode;
    use kludge_storage::KvStore;
    use kludge_tab_api::Tab;

    use super::*;
    use crate::test_support::{MemClip, MemKv, keys, screen, tab_with_requests};

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// A JSON body of `items` objects, 8 pretty lines each.
    pub(crate) fn big_json(items: usize) -> String {
        let mut s = String::from("{\"items\":[");
        for i in 0..items {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "{{\"id\":\"id-{i}\",\"n\":{i},\"tags\":[\"a\",\"b\"]}}"
            ));
        }
        s.push_str("]}");
        s
    }

    fn json_headers() -> Vec<(String, String)> {
        vec![("content-type".into(), "application/json".into())]
    }

    fn cursor_line(t: &HttpTab) -> String {
        t.resp_doc().unwrap().line(t.resp_view.cursor).to_string()
    }

    #[test]
    fn full_size_folds_windows_searches_copies_and_opens() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv, 1);
        let clip = MemClip::default();
        t.clip = Box::new(clip.clone());
        keys(&mut t, "j\n]]");
        assert_eq!(t.focused, Pane::Response);
        t.show_response(200, json_headers(), &big_json(700));
        let doc = t.resp_doc().unwrap();
        assert!(doc.json && doc.lines() > 5000, "{} lines", doc.lines());
        assert_eq!(doc.line(0), "{");
        assert_eq!(doc.line(1), "  \"items\": [");

        // `f` fills the tab: no sidebar, no request pane.
        keys(&mut t, "f");
        assert!(t.resp_view.full && t.captures_input());
        let s = screen(&mut t, 120, 40);
        assert!(
            s.contains("full size: f/q back") && !s.contains("Collections"),
            "{s}"
        );
        // Windowed: the frame built exactly the rows it shows.
        let h = t.resp_view.height;
        assert!(h > 30 && h < 40, "{h}");
        assert_eq!(t.resp_view.built.get(), h);

        // Folds: `za` on `"items": [` hides the array.
        keys(&mut t, "jza");
        screen(&mut t, 120, 40);
        let rows = t.resp_view.rows(&doc, 100);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[1], (1, doc.lines() - 3));
        assert!(
            screen(&mut t, 120, 40)
                .contains(&format!("\"items\": [  ... {} lines", doc.lines() - 3))
        );
        keys(&mut t, "zR");
        assert_eq!(t.resp_view.rows(&doc, 100).len(), 100);
        keys(&mut t, "zM");
        assert_eq!(
            t.resp_view.rows(&doc, 100).len(),
            1,
            "the root fold closes too"
        );
        keys(&mut t, "zR");

        // `/` searches the whole body (past the window), `n` / `N` step.
        keys(&mut t, "/id-50\n");
        assert!(cursor_line(&t).contains("\"id-50\""), "{}", cursor_line(&t));
        assert_eq!(t.resp_view.search_count(), Some((1, 11)));
        keys(&mut t, "n");
        assert!(cursor_line(&t).contains("\"id-500\""));
        assert_eq!(t.resp_view.search_count(), Some((2, 11)));
        keys(&mut t, "N");
        assert!(cursor_line(&t).contains("\"id-50\""));
        let s = screen(&mut t, 120, 40);
        assert!(s.contains("/id-50 1/11"), "{s}");
        // A hit inside a closed fold opens it.
        keys(&mut t, "zM/id-600\n");
        assert!(cursor_line(&t).contains("\"id-600\""));
        assert!(
            !t.resp_view
                .folds
                .hidden_rows()
                .is_hidden(t.resp_view.cursor)
        );

        // yy / Y / yh.
        keys(&mut t, "yy");
        assert_eq!(*clip.0.lock().unwrap(), cursor_line(&t));
        keys(&mut t, "Y");
        assert_eq!(*clip.0.lock().unwrap(), doc.text);
        keys(&mut t, "yh");
        assert_eq!(*clip.0.lock().unwrap(), "content-type: application/json\n");
        // Plan test 7: `V` + `j` + `y` copies the two lines (the cursor
        // back at the first), and `i` does nothing.
        let c = t.resp_view.cursor;
        keys(&mut t, "Vjy");
        assert_eq!(
            *clip.0.lock().unwrap(),
            format!("{}\n{}", doc.line(c), doc.line(c + 1))
        );
        assert_eq!(t.resp_view.cursor, c);
        keys(&mut t, "i");
        assert_eq!(t.resp_doc().unwrap().text, doc.text);
        assert_eq!(t.resp_view.cursor, c);
        // Motions and a charwise copy: `0 w` onto `"id"`, `v e y`.
        keys(&mut t, "0wvey");
        assert_eq!(*clip.0.lock().unwrap(), "\"id");
        // `?` back to the previous hit, counts move.
        keys(&mut t, "zR?id-599\n");
        assert!(
            cursor_line(&t).contains("\"id-599\""),
            "{}",
            cursor_line(&t)
        );
        let c = t.resp_view.cursor;
        keys(&mut t, "3j");
        assert_eq!(t.resp_view.cursor, c + 3);
        assert!(t.claims_digit_key('3') && t.claims_help_key());
        assert!(screen(&mut t, 120, 40).contains("json read-only"));
        // `o`: a scratch buffer in the Editor.
        keys(&mut t, "o");
        match t.take_pending_action() {
            Some(TabAction::OpenScratch { name, text, ext }) => {
                assert!(name.starts_with("response 200 GET"), "{name}");
                assert_eq!((text.as_str(), ext.as_str()), (doc.text.as_str(), "json"));
            }
            _ => panic!("no OpenScratch"),
        }

        // `q` leaves full size.
        keys(&mut t, "q");
        assert!(!t.resp_view.full && !t.captures_input());
    }

    #[test]
    fn s_saves_the_body_through_the_path_form() {
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let dir = std::env::temp_dir().join(format!("kludge-http-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = kludge_tab_api::SessionCtx::new(dir.clone(), "sh".into());
        let mut t = HttpTab::new(kv, rt.handle().clone(), &ctx);
        keys(&mut t, "]]");
        t.show_response(200, json_headers(), r#"{"ok":true}"#);
        keys(&mut t, "s");
        assert!(t.resp_form.is_some() && t.captures_input());
        assert!(screen(&mut t, 100, 30).contains("save response body"));
        keys(&mut t, "\n");
        assert!(crate::test_support::settle(&mut t, |t| t.resp_io.is_none()));
        let saved = std::fs::read_to_string(dir.join("response.json")).unwrap();
        assert_eq!(saved, "{\n  \"ok\": true\n}");
        // Never over an existing file.
        keys(&mut t, "s\n");
        assert!(crate::test_support::settle(&mut t, |t| t.resp_io.is_none()));
        assert!(
            t.status.as_ref().is_some_and(|s| s.0.contains("exists")),
            "{:?}",
            t.status.as_ref().map(|s| &s.0)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The plan's response numbers, in release:
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-tab-http
    /// probe_two_mb_response -- --ignored --nocapture`.
    /// Gates: open full size < 50 ms, a scroll frame <= 1 ms, `/` < 30 ms.
    #[test]
    #[ignore]
    fn probe_two_mb_response() {
        use std::time::Instant;
        let rt = rt();
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut t = tab_with_requests(&rt, kv, 1);
        keys(&mut t, "j\n]]");
        let mut body = big_json(1);
        let mut n = 1;
        while body.len() < 2 * 1024 * 1024 {
            n *= 2;
            body = big_json(n);
        }
        // Trim to just over 2 MB.
        while body.len() > 2 * 1024 * 1024 + 64 * 1024 {
            n = n * 97 / 100;
            body = big_json(n);
        }
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
        let mut draw = |t: &mut HttpTab| {
            term.draw(|f| t.render(f, f.area())).unwrap();
        };
        draw(&mut t);

        let t0 = Instant::now();
        let doc = RespDoc::build(&body, &json_headers());
        let build = t0.elapsed();
        let lines = doc.lines();
        drop(doc);

        // Open full size: the send result lands (layout included, which the
        // worker does), `f`, first frame.
        let t0 = Instant::now();
        t.show_response(200, json_headers(), &body);
        keys(&mut t, "f");
        draw(&mut t);
        let open = t0.elapsed();
        let t0 = Instant::now();
        keys(&mut t, "f");
        draw(&mut t);
        keys(&mut t, "f");
        draw(&mut t);
        let toggle = t0.elapsed() / 2;
        assert!(t.resp_view.built.get() <= t.resp_view.height);

        // Scroll: a key and a frame, 500 times each way; then pages.
        let frames = 500u32;
        let t0 = Instant::now();
        for _ in 0..frames {
            keys(&mut t, "j");
            draw(&mut t);
        }
        let per_j = t0.elapsed() / frames;
        let t0 = Instant::now();
        for _ in 0..frames {
            crate::test_support::press(&mut t, KeyCode::PageDown);
            draw(&mut t);
        }
        let per_page = t0.elapsed() / frames;
        keys(&mut t, "G");
        let t0 = Instant::now();
        for _ in 0..frames {
            keys(&mut t, "k");
            draw(&mut t);
        }
        let per_k_end = t0.elapsed() / frames;
        assert!(t.resp_view.built.get() <= t.resp_view.height);

        // Search the whole body: a hit near the end, and a miss.
        let q = format!("/id-{}\n", n - 3);
        let t0 = Instant::now();
        keys(&mut t, &q);
        let search_hit = t0.elapsed();
        assert!(cursor_line(&t).contains(&format!("id-{}", n - 3)));
        let t0 = Instant::now();
        keys(&mut t, "/no-such-thing\n");
        let search_miss = t0.elapsed();
        let t0 = Instant::now();
        keys(&mut t, "/Id-1\n");
        let search_exact = t0.elapsed();
        let t0 = Instant::now();
        keys(&mut t, "/tags\n");
        let search_many = t0.elapsed();
        let hits = t.resp_view.search_count().map(|c| c.1).unwrap_or(0);
        keys(&mut t, "zM");
        let t0 = Instant::now();
        keys(&mut t, "zR");
        draw(&mut t);
        let unfold_all = t0.elapsed();

        println!(
            "probe 2 MB JSON: {} bytes, {n} items, {lines} pretty lines\n\
             layout (worker)            {build:?}\n\
             open full size (lands+f+1st frame) {open:?}  [gate < 50 ms]\n\
             f toggle + frame           {toggle:?}\n\
             scroll j + frame           {per_j:?}  [gate <= 1 ms]\n\
             scroll PageDown + frame    {per_page:?}\n\
             scroll k + frame at end    {per_k_end:?}\n\
             / hit near the end         {search_hit:?}  [gate < 30 ms]\n\
             / miss                     {search_miss:?}\n\
             / exact-case               {search_exact:?}\n\
             / {hits} hits (capped)       {search_many:?}\n\
             zR + frame                 {unfold_all:?}",
            body.len()
        );
        assert!(open.as_millis() < 50, "open {open:?}");
        assert!(per_j.as_micros() <= 1000, "scroll {per_j:?}");
        assert!(search_hit.as_millis() < 30, "search {search_hit:?}");
    }

    #[test]
    fn plain_text_is_windowed_too() {
        let body: String = (0..3000).map(|i| format!("line {i}\r\n")).collect();
        let doc = RespDoc::build(&body, &[("content-type".into(), "text/plain".into())]);
        assert!(!doc.json && doc.ext == "txt");
        assert_eq!(doc.line(2999), "line 2999");
        let mut v = RespView::for_doc(&doc, false);
        v.scroll_to_cursor(&doc, 20);
        v.step(&doc, 2000, false);
        v.scroll_to_cursor(&doc, 20);
        let rows = v.rows(&doc, 20);
        assert_eq!(rows.len(), 20);
        assert_eq!(rows.last().unwrap().0, 2000);
        assert_eq!(v.built.get(), 20);
    }
}
