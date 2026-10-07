//! The right pane: the HTTP tab's response viewer, over the shared model
//! (`kludge_buffer::json_view`: `JsonDoc` laid out off the render path,
//! `DocView` for cursor / folds / search / `V`, the windowed row
//! painter). The keys are the shared read-only vim vocabulary
//! (`kludge_buffer::viewer`: motions, counts, `v` / `V` + `y`, `yy`, `Y`,
//! `/` `?` `n` `N`, `z` folds, `zz`) over whatever is shown - the `.`
//! path-filtered doc too - plus `f` (full size), `.` (a JSON path filter,
//! on a `kludge-cloud-filter` thread), `r` (a DynamoDB item's raw
//! attribute-typed JSON) and `m` (an S3 object's next range). `h` at
//! column 0 and `Backspace` step back to the middle pane.

use std::sync::{Arc, mpsc};

use crossterm::event::{KeyCode, KeyEvent};
use kludge_buffer::json;
use kludge_buffer::json_view::{DocKey, DocView, JsonDoc, hits_message};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::window::{border, sanitize};

/// A `.` filter: the path, and its doc once laid out.
#[derive(Debug)]
struct PathFilter {
    path: String,
    doc: Option<Arc<JsonDoc>>,
    rx: Option<mpsc::Receiver<Result<JsonDoc, String>>>,
}

/// More of an S3 object to read: where the next range starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranged {
    pub bucket: String,
    pub key: String,
    /// Bytes read so far.
    pub read: u64,
    pub size: u64,
    /// The bytes read so far (the next range is appended to them).
    pub bytes: Arc<Vec<u8>>,
    pub content_type: Option<String>,
}

/// What a detail key asks the tab for.
#[derive(Debug, PartialEq, Eq)]
pub enum DetailAct {
    None,
    /// Back to the middle pane.
    Back,
    /// Put `.0` on the clipboard; `.1` says what it was.
    Copy(String, String),
    Note(String),
    Error(String),
    /// `m`: read the next range.
    More(Ranged),
}

/// The detail pane's content and view.
#[derive(Debug)]
pub struct Detail {
    pub title: String,
    /// One line above the body (an object's headers, a key's TTL).
    pub meta: Option<String>,
    doc: Arc<JsonDoc>,
    /// DynamoDB: the item as stored (`{"S": ..}`), shown with `r`.
    raw: Option<Arc<JsonDoc>>,
    pub show_raw: bool,
    pub view: DocView,
    filter: Option<PathFilter>,
    /// `.`: a path being typed.
    pub filter_input: Option<String>,
    /// Still being read (the body says so).
    pub loading: bool,
    /// An S3 object read in ranges: what `m` continues from.
    pub ranged: Option<Ranged>,
}

impl Detail {
    /// A placeholder while the body is read.
    pub fn loading(title: impl Into<String>) -> Self {
        let mut d = Self::with_doc(title, None, JsonDoc::plain("loading...".into(), "txt"));
        d.loading = true;
        d
    }

    /// `text`, pretty-printed when it is JSON.
    pub fn text(title: impl Into<String>, meta: Option<String>, text: &str) -> Self {
        Self::with_doc(title, meta, JsonDoc::build(text, &[]))
    }

    /// Over a doc laid out elsewhere (a worker).
    pub fn with_doc(title: impl Into<String>, meta: Option<String>, doc: JsonDoc) -> Self {
        Self::with_arc(title, meta, Arc::new(doc))
    }

    /// Over a shared doc.
    pub fn with_arc(title: impl Into<String>, meta: Option<String>, doc: Arc<JsonDoc>) -> Self {
        Self {
            title: title.into(),
            meta,
            view: DocView::for_doc(&doc, false),
            doc,
            raw: None,
            show_raw: false,
            filter: None,
            filter_input: None,
            loading: false,
            ranged: None,
        }
    }

    /// An error in the body's place.
    pub fn error(&mut self, e: &str) {
        let full = self.view.full;
        self.doc = Arc::new(JsonDoc::plain(format!("error: {e}"), "txt"));
        self.view = DocView::for_doc(&self.doc, full);
        self.loading = false;
    }

    /// With the raw form (`r` toggles to it).
    pub fn with_raw(mut self, raw: JsonDoc) -> Self {
        self.raw = Some(Arc::new(raw));
        self
    }

    /// Does it have a raw form?
    pub fn has_raw(&self) -> bool {
        self.raw.is_some()
    }

    /// Replace the body (a re-read or the next range), keeping the
    /// cursor, scroll and full size where they fit.
    pub fn replace(&mut self, doc: Arc<JsonDoc>) {
        let (cursor, top, full) = (self.view.cursor, self.view.top, self.view.full);
        self.view = DocView::for_doc(&doc, full);
        self.view.cursor = cursor.min(doc.lines().saturating_sub(1));
        self.view.top = top.min(self.view.cursor);
        self.doc = doc;
        self.loading = false;
        self.filter = None;
    }

    /// What is on screen: the `.` filter's doc, else raw or plain.
    pub fn doc(&self) -> Arc<JsonDoc> {
        if let Some(d) = self.filter.as_ref().and_then(|f| f.doc.clone()) {
            return d;
        }
        self.base_doc()
    }

    fn base_doc(&self) -> Arc<JsonDoc> {
        match (&self.raw, self.show_raw) {
            (Some(r), true) => r.clone(),
            _ => self.doc.clone(),
        }
    }

    /// The whole shown text (`Y`, export).
    pub fn shown_text(&self) -> String {
        self.doc().text.clone()
    }

    /// A key is being typed into a prompt (`/`, `.`).
    pub fn typing(&self) -> bool {
        self.view.input.is_some() || self.filter_input.is_some()
    }

    /// Drain the `.` filter's thread. Returns whether anything landed.
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let f = self.filter.as_mut()?;
        let rx = f.rx.as_ref()?;
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("filter: the worker stopped".into()),
        };
        f.rx = None;
        match r {
            Ok(doc) => {
                let path = f.path.clone();
                let doc = Arc::new(doc);
                self.view = DocView::for_doc(&doc, self.view.full);
                if let Some(f) = self.filter.as_mut() {
                    f.doc = Some(doc);
                }
                Some(Ok(format!("filter {path}")))
            }
            Err(e) => {
                self.filter = None;
                Some(Err(e))
            }
        }
    }

    fn start_filter(&mut self, path: &str) -> DetailAct {
        let path = path.trim().to_string();
        if path.is_empty() || path == "." {
            self.clear_filter();
            return DetailAct::Note("filter cleared".into());
        }
        let segs = match json::parse_path(&path) {
            Ok(s) => s,
            Err(e) => return DetailAct::Error(format!("filter {path}: {e}")),
        };
        let src = self.base_doc();
        let (tx, rx) = mpsc::channel();
        let p = path.clone();
        let started = std::thread::Builder::new()
            .name("kludge-cloud-filter".into())
            .spawn(move || {
                let r = match json::value_range(&src.text, &segs) {
                    Some((a, b)) => Ok(JsonDoc::build(&src.text[a..b], &[])),
                    None => Err(format!("filter {p}: no such path")),
                };
                let _ = tx.send(r);
            });
        match started {
            Ok(_) => {
                self.filter = Some(PathFilter {
                    path,
                    doc: None,
                    rx: Some(rx),
                });
                DetailAct::None
            }
            Err(e) => DetailAct::Error(format!("filter: {e}")),
        }
    }

    fn clear_filter(&mut self) -> bool {
        if self.filter.take().is_some() {
            self.view = DocView::for_doc(&self.base_doc(), self.view.full);
            return true;
        }
        false
    }

    /// A terminal paste: its first line extends the open filter or
    /// search line. `false` when neither is open.
    pub fn paste(&mut self, text: &str) -> bool {
        let line = kludge_tab_api::paste_line(text);
        match (self.filter_input.as_mut(), self.view.input.as_mut()) {
            (Some(q), _) | (None, Some(q)) => {
                q.push_str(&line);
                true
            }
            (None, None) => false,
        }
    }

    /// One key (the tab took its own first): the detail's own keys
    /// (`f`, `.`, `r`, `m`, `Backspace`, `h` at the left edge, the `Esc`
    /// chain), then the shared read-only vocabulary (`DocView::handle_key`)
    /// over what is shown - the `.` filtered doc included.
    pub fn key(&mut self, key: KeyEvent) -> DetailAct {
        let code = key.code;
        if let Some(q) = self.filter_input.as_mut() {
            match code {
                KeyCode::Esc => self.filter_input = None,
                KeyCode::Enter => {
                    let q = self.filter_input.take().unwrap_or_default();
                    return self.start_filter(&q);
                }
                KeyCode::Backspace => {
                    q.pop();
                }
                KeyCode::Char(c) => q.push(c),
                _ => {}
            }
            return DetailAct::None;
        }
        // A `/` / `?` query, a count or a chord owns the next key.
        let busy = self.view.input.is_some() || self.view.keys.is_pending();
        if !busy {
            match code {
                KeyCode::Char('f') => {
                    self.view.full = !self.view.full;
                    return DetailAct::None;
                }
                KeyCode::Char('q') if self.view.full => {
                    self.view.full = false;
                    return DetailAct::None;
                }
                KeyCode::Backspace => return DetailAct::Back,
                KeyCode::Char('h') | KeyCode::Left
                    if self.view.keys.col == 0 && !self.view.selecting() =>
                {
                    return DetailAct::Back;
                }
                KeyCode::Home => {
                    self.view.cursor = 0;
                    self.view.top = 0;
                    self.view.keys.col = 0;
                    return DetailAct::None;
                }
                KeyCode::End => {
                    let doc = self.doc();
                    self.view.to_end(&doc);
                    return DetailAct::None;
                }
                KeyCode::Char('.') => {
                    if !self.base_doc().json {
                        return DetailAct::Note(". filters JSON: this value isn't".into());
                    }
                    self.filter_input = Some(String::new());
                    return DetailAct::None;
                }
                KeyCode::Char('r') => {
                    if self.raw.is_none() {
                        return DetailAct::Note("r: only a DynamoDB item has a raw form".into());
                    }
                    self.show_raw = !self.show_raw;
                    self.filter = None;
                    self.view = DocView::for_doc(&self.base_doc(), self.view.full);
                    return DetailAct::Note(
                        if self.show_raw {
                            "raw: DynamoDB JSON (r: plain)"
                        } else {
                            "plain JSON (r: raw)"
                        }
                        .into(),
                    );
                }
                KeyCode::Char('m') => {
                    return match &self.ranged {
                        Some(r) if r.read < r.size => DetailAct::More(r.clone()),
                        Some(_) => DetailAct::Note("the whole object is read".into()),
                        None => DetailAct::Note("m reads more of a large S3 object".into()),
                    };
                }
                _ => {}
            }
        }
        let doc = self.doc();
        match self.view.handle_key(&doc, &key) {
            DocKey::Copy { text, lines } => DetailAct::Copy(text, format!("{lines} line(s)")),
            DocKey::CopyAll => DetailAct::Copy(
                doc.text.clone(),
                format!(
                    "the whole value ({})",
                    crate::jobs::size(doc.text.len() as u64)
                ),
            ),
            DocKey::Hits { query, count } => match hits_message(&query, count) {
                Ok(m) => DetailAct::Note(m),
                Err(m) => DetailAct::Error(m),
            },
            DocKey::NoSearch => DetailAct::Note("no search: / first".into()),
            DocKey::Pass if code == KeyCode::Esc => {
                // The selection and a pending chord went first (`Done`).
                if self.view.search.take().is_some() {
                    return DetailAct::None;
                }
                if self.clear_filter() {
                    return DetailAct::Note("filter cleared".into());
                }
                if self.view.full {
                    self.view.full = false;
                    return DetailAct::None;
                }
                DetailAct::Back
            }
            DocKey::Pass | DocKey::Done | DocKey::Chord(..) => DetailAct::None,
        }
    }

    /// Draw it: title with position / search / filter / raw / full size,
    /// the meta line, the windowed rows, a prompt row while typing.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let doc = self.doc();
        let v = &self.view;
        // The state goes after the name, and the name gives way to it.
        let mut title = format!("  L{}/{}", v.cursor + 1, doc.lines());
        if doc.json {
            title.push_str(" json");
        }
        title.push(' ');
        title.push_str(v.mode_label());
        if let (Some(s), Some((i, n))) = (&v.search, v.search_count()) {
            title.push_str(&format!(" | /{} {i}/{n}", s.query));
        }
        if let Some(f) = &self.filter {
            let wait = if f.doc.is_none() { "..." } else { "" };
            title.push_str(&format!(" | filter {}{wait}", f.path));
        }
        if self.show_raw {
            title.push_str(" | raw");
        }
        if let Some(r) = &self.ranged
            && r.read < r.size
        {
            title.push_str(&format!(
                " | {} of {} (m more)",
                crate::jobs::size(r.read),
                crate::jobs::size(r.size)
            ));
        }
        if v.full {
            title.push_str(" | full size: f back");
        }
        let room = (area.width.saturating_sub(4) as usize).saturating_sub(title.len());
        let n = self.title.chars().count();
        let name = if n > room && room > 3 {
            format!("{}...", sanitize(&self.title, 0, room - 3))
        } else {
            sanitize(&self.title, 0, room)
        };
        let title = format!("{name}{title}");
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " {} ",
                sanitize(&title, 0, area.width.saturating_sub(4) as usize)
            ))
            .border_style(border(focused));
        let mut inner = block.inner(area);
        frame.render_widget(block, area);
        let width = inner.width as usize;
        if let Some(m) = &self.meta
            && inner.height > 1
        {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    sanitize(m, 0, width),
                    Style::default().fg(Color::DarkGray),
                )),
                Rect { height: 1, ..inner },
            );
            inner.y += 1;
            inner.height -= 1;
        }
        let prompt = self.typing() as usize;
        let h = (inner.height as usize).saturating_sub(prompt);
        self.view.scroll_to_cursor_in(&doc, h, width);
        let lines = self.view.body_lines(&doc, h, width, focused, true);
        frame.render_widget(
            Paragraph::new(lines),
            Rect {
                height: h as u16,
                ..inner
            },
        );
        let (lead, q, hint) = match (&self.filter_input, &self.view.input) {
            (Some(q), _) => ("filter ", q, "  Enter apply (. = all)  Esc cancel"),
            (None, Some(q)) => ("/", q, "  Enter search  Esc cancel"),
            _ => return,
        };
        let q = sanitize(q, 0, width.saturating_sub(lead.len() + 1));
        let row = Rect {
            y: inner.y + h as u16,
            height: 1,
            ..inner
        };
        let col = lead.len() + Span::raw(q.as_str()).width();
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(lead, Style::default().fg(Color::LightMagenta)),
                Span::raw(q.clone()),
                // The terminal cursor's cell.
                Span::raw(" "),
                Span::styled(
                    sanitize(hint, 0, width.saturating_sub(lead.len() + q.len() + 1)),
                    Style::default().fg(Color::DarkGray),
                ),
            ])),
            row,
        );
        kludge_tab_api::place_cursor_at_col(frame, row, col);
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;

    fn k(d: &mut Detail, c: char) -> DetailAct {
        d.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn code(d: &mut Detail, c: KeyCode) -> DetailAct {
        d.key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    #[test]
    fn folds_search_copy_raw_and_filter() {
        let mut d = Detail::text("item", None, r#"{"a":{"b":[1,2]},"name":"Ada"}"#)
            .with_raw(JsonDoc::build(r#"{"name":{"S":"Ada"}}"#, &[]));
        assert!(d.doc().json);
        k(&mut d, 'j');
        k(&mut d, 'z');
        k(&mut d, 'a');
        let doc = d.doc();
        assert_eq!(d.view.rows(&doc, 50).len(), 4, "the a block folded");
        assert_eq!(k(&mut d, 'y'), DetailAct::None, "y waits for its motion");
        assert_eq!(
            k(&mut d, 'y'),
            DetailAct::Copy(doc.span_text(1, 6), "6 line(s)".into())
        );
        k(&mut d, '/');
        for c in "ada".chars() {
            k(&mut d, c);
        }
        assert_eq!(
            code(&mut d, KeyCode::Enter),
            DetailAct::Note("/ada: 1/1".into())
        );
        assert_eq!(d.doc().line(d.view.cursor).trim(), "\"name\": \"Ada\"");
        assert!(matches!(k(&mut d, 'r'), DetailAct::Note(_)));
        assert!(d.doc().text.contains("\"S\": \"Ada\""));
        k(&mut d, 'r');
        // `.a.b` on a thread.
        k(&mut d, '.');
        for c in ".a.b".chars() {
            k(&mut d, c);
        }
        assert_eq!(code(&mut d, KeyCode::Enter), DetailAct::None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while d.poll().is_none() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(d.doc().text, "[\n  1,\n  2\n]");
        // Esc: the filter, then back.
        assert_eq!(
            code(&mut d, KeyCode::Esc),
            DetailAct::Note("filter cleared".into())
        );
        assert_eq!(code(&mut d, KeyCode::Esc), DetailAct::Back);
        // `h` at column 0 is back too; after `l` it moves the cursor.
        k(&mut d, 'j');
        k(&mut d, 'l');
        assert_eq!(k(&mut d, 'h'), DetailAct::None);
        assert_eq!(k(&mut d, 'h'), DetailAct::Back);
    }

    fn wait_filter(d: &mut Detail) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while d.poll().is_none() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Plan test 6: the `.` filtered doc answers the viewer vocabulary -
    /// `w` `$` `V j y` copy exactly the shown lines, `Y` the whole filtered
    /// doc, `/` searches inside it; `i` (an edit key) does nothing.
    #[test]
    fn the_filtered_doc_is_a_vim_viewer() {
        let src = r#"{"meta":{"n":2},"items":[{"id":"a-1","tag":"x"},{"id":"b-2","tag":"y"}]}"#;
        let mut d = Detail::text("item", None, src);
        k(&mut d, '.');
        for c in ".items".chars() {
            k(&mut d, c);
        }
        code(&mut d, KeyCode::Enter);
        wait_filter(&mut d);
        let doc = d.doc();
        assert!(
            doc.text.starts_with("[\n  {\n    \"id\": \"a-1\""),
            "{}",
            doc.text
        );
        // `j j w`: onto `"id"` of the first item, `$` its end.
        for c in "jjw".chars() {
            k(&mut d, c);
        }
        assert_eq!((d.view.cursor, d.view.keys.col), (2, 4));
        k(&mut d, '$');
        assert_eq!(d.view.keys.col, doc.line(2).chars().count() - 1);
        assert_eq!(k(&mut d, 'i'), DetailAct::None, "i is inert");
        assert_eq!(d.doc().text, doc.text);
        k(&mut d, 'V');
        k(&mut d, 'j');
        assert_eq!(
            k(&mut d, 'y'),
            DetailAct::Copy(
                format!("{}\n{}", doc.line(2), doc.line(3)),
                "2 line(s)".into()
            )
        );
        let size = crate::jobs::size(doc.text.len() as u64);
        assert_eq!(
            k(&mut d, 'Y'),
            DetailAct::Copy(doc.text.clone(), format!("the whole value ({size})"))
        );
        // `/` stays inside the filtered doc (`meta` is outside it).
        k(&mut d, '/');
        for c in "b-2".chars() {
            k(&mut d, c);
        }
        assert_eq!(
            code(&mut d, KeyCode::Enter),
            DetailAct::Note("/b-2: 1/1".into())
        );
        assert!(d.doc().line(d.view.cursor).contains("b-2"));
        k(&mut d, '/');
        for c in "meta".chars() {
            k(&mut d, c);
        }
        assert_eq!(
            code(&mut d, KeyCode::Enter),
            DetailAct::Error("/meta: no match".into())
        );
        // `?` searches backward, `v e y` copies a word.
        k(&mut d, 'G');
        k(&mut d, '?');
        for c in "id".chars() {
            k(&mut d, c);
        }
        code(&mut d, KeyCode::Enter);
        assert!(d.doc().line(d.view.cursor).contains("b-2"));
        k(&mut d, 'v');
        k(&mut d, 'e');
        assert_eq!(
            k(&mut d, 'y'),
            DetailAct::Copy("id".into(), "1 line(s)".into())
        );
        // The title says read-only.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 12)).unwrap();
        term.draw(|f| d.render(f, f.area(), true)).unwrap();
        let top: String = (0..80)
            .map(|x| term.backend().buffer()[(x, 0)].symbol().to_string())
            .collect();
        assert!(top.contains("json read-only"), "{top}");
    }
}
