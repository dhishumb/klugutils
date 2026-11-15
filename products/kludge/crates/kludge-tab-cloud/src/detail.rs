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

use crate::valkey::{PageAt, Shape, Typed};
use crate::window::{border, sanitize};

/// Lines above a [`KvTable`]'s first row (the column names, a rule).
pub const TABLE_HEAD: usize = 2;
/// A cell longer than this is cut (`...`); `Enter` shows it whole.
pub const CELL_MAX: usize = 80;
/// The left column is at most this wide.
const LEFT_MAX: usize = 40;

/// A typed Valkey value as two columns - `field | value` (hash),
/// `index | value` (list, set), `score | member` (zset), `id | fields`
/// (stream) - laid out as the detail's text. `.` filters the rows by
/// the left column; `Enter` opens a row's value full size; `m` reads
/// the next page of a list / set / zset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KvTable {
    pub key: String,
    pub kind: String,
    pub cols: (&'static str, &'static str),
    /// `(left, value)`, the value whole.
    pub rows: Vec<(String, String)>,
    /// `.`: the rows whose left column holds this (case ignored).
    pub filter: String,
    /// The rows listed, in order (all, or the filter's).
    pub shown: Vec<usize>,
    /// Where `m` continues.
    pub next: Option<PageAt>,
    /// The element count the server gave.
    pub len: Option<i64>,
}

/// A value on one row: a multi-line JSON object or array compacted (one
/// already on one line is kept as written, key order included), control
/// characters escaped, cut at [`CELL_MAX`].
pub fn cell(v: &str) -> String {
    let one = match v.contains('\n') {
        true => match serde_json::from_str::<serde_json::Value>(v) {
            Ok(j) if j.is_object() || j.is_array() => j.to_string(),
            _ => v.to_string(),
        },
        false => v.to_string(),
    };
    let mut out = String::with_capacity(one.len().min(CELL_MAX + 3));
    let mut n = 0;
    for c in one.chars() {
        let esc = match c {
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            c if c.is_control() => ".",
            _ => "",
        };
        let w = if esc.is_empty() { 1 } else { esc.len() };
        if n + w > CELL_MAX {
            out.push_str("...");
            return out;
        }
        if esc.is_empty() {
            out.push(c);
        } else {
            out.push_str(esc);
        }
        n += w;
    }
    out
}

impl KvTable {
    /// The table for a collection (`None` for a string or a gone key).
    pub fn from_typed(t: &Typed) -> Option<Self> {
        let cols = match &t.shape {
            Shape::Hash(_) => ("field", "value"),
            Shape::List { .. } | Shape::Set(_) => ("index", "value"),
            Shape::Zset { .. } => ("score", "member"),
            Shape::Stream(_) => ("id", "fields"),
            Shape::Text(_) | Shape::Other(_) => return None,
        };
        let mut table = Self {
            key: t.key.clone(),
            kind: t.kind.clone(),
            cols,
            rows: Vec::new(),
            filter: String::new(),
            shown: Vec::new(),
            next: None,
            len: t.len,
        };
        table.append(t.shape.clone(), t.next.clone());
        Some(table)
    }

    /// Add a page's rows (`m`), and where the next one starts.
    pub fn append(&mut self, shape: Shape, next: Option<PageAt>) {
        let at = self.rows.len();
        match shape {
            Shape::Hash(p) => self.rows.extend(p),
            Shape::List { start, items } => self.rows.extend(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| ((start + i as i64).to_string(), v)),
            ),
            Shape::Set(m) => self.rows.extend(
                m.into_iter()
                    .enumerate()
                    .map(|(i, v)| ((at + i).to_string(), v)),
            ),
            Shape::Zset { items, .. } => self.rows.extend(items.into_iter().map(|(m, s)| (s, m))),
            Shape::Stream(e) => self.rows.extend(e.into_iter().map(|(id, fv)| {
                let obj: serde_json::Map<String, serde_json::Value> = fv
                    .into_iter()
                    .map(|(f, v)| (f, serde_json::Value::String(v)))
                    .collect();
                (id, serde_json::Value::Object(obj).to_string())
            })),
            Shape::Text(_) | Shape::Other(_) => {}
        }
        self.next = next;
        self.refilter();
    }

    /// Apply `filter` (empty: every row).
    pub fn set_filter(&mut self, f: &str) {
        self.filter = f.trim().to_string();
        self.refilter();
    }

    fn refilter(&mut self) {
        let q = self.filter.to_lowercase();
        self.shown = (0..self.rows.len())
            .filter(|&i| q.is_empty() || self.rows[i].0.to_lowercase().contains(&q))
            .collect();
    }

    /// What names row `i` across a re-read: the member of a set / zset
    /// (its index or score may move), else the left column (field,
    /// index, stream id).
    pub fn ident(&self, i: usize) -> String {
        let (left, value) = &self.rows[i];
        match self.kind.as_str() {
            "set" | "zset" => value.clone(),
            _ => left.clone(),
        }
    }

    /// The row [`KvTable::ident`] names, if the table still has it.
    pub fn find(&self, ident: &str) -> Option<usize> {
        (0..self.rows.len()).find(|&i| self.ident(i) == ident)
    }

    /// The row on doc line `line`, if that line is one.
    pub fn row_at(&self, line: usize) -> Option<usize> {
        line.checked_sub(TABLE_HEAD)
            .and_then(|i| self.shown.get(i).copied())
    }

    /// The table as the detail's text: the column names, a rule, a line
    /// per shown row.
    pub fn doc(&self) -> JsonDoc {
        let width = self
            .shown
            .iter()
            .map(|&i| self.rows[i].0.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(self.cols.0.len(), LEFT_MAX);
        let mut t = String::with_capacity(self.shown.len() * 32 + 64);
        let pad = |s: &str| {
            let n = s.chars().count();
            if n > width {
                let cut: String = s.chars().take(width.saturating_sub(3)).collect();
                format!("{cut}...")
            } else {
                format!("{s}{}", " ".repeat(width - n))
            }
        };
        t.push_str(&format!("{} | {}\n", pad(self.cols.0), self.cols.1));
        t.push_str(&format!(
            "{}-+-{}\n",
            "-".repeat(width),
            "-".repeat(self.cols.1.len())
        ));
        if self.shown.is_empty() {
            if self.filter.is_empty() {
                t.push_str("(empty)");
            } else {
                t.push_str(&format!("(no {} holds `{}`)", self.cols.0, self.filter));
            }
        }
        for (n, &i) in self.shown.iter().enumerate() {
            let (l, v) = &self.rows[i];
            if n > 0 {
                t.push('\n');
            }
            t.push_str(&pad(&cell(l)));
            t.push_str(" | ");
            t.push_str(&cell(v));
        }
        JsonDoc::plain(t, "txt")
    }
}

/// A row's value opened full size: what goes back on `Esc`.
#[derive(Debug)]
struct Zoom {
    field: String,
    /// The row's [`KvTable::ident`]: a re-read zooms the same row.
    ident: String,
    doc: Arc<JsonDoc>,
    view: DocView,
}

/// A `.` filter: the path, and its doc once laid out.
#[derive(Debug)]
struct PathFilter {
    path: String,
    doc: Option<Arc<JsonDoc>>,
    rx: Option<mpsc::Receiver<Result<JsonDoc, String>>>,
    /// Re-run on a re-read value: `doc` is the old result, shown until
    /// the new one lands, and the view keeps its place then.
    rerun: bool,
}

/// `path` over `src` on a `kludge-cloud-filter` thread.
fn spawn_filter(
    path: &str,
    src: Arc<JsonDoc>,
) -> Result<mpsc::Receiver<Result<JsonDoc, String>>, String> {
    let segs = json::parse_path(path).map_err(|e| format!("filter {path}: {e}"))?;
    let (tx, rx) = mpsc::channel();
    let p = path.to_string();
    std::thread::Builder::new()
        .name("kludge-cloud-filter".into())
        .spawn(move || {
            let r = match json::value_range(&src.text, &segs) {
                Some((a, b)) => Ok(JsonDoc::build(&src.text[a..b], &[])),
                None => Err(format!("filter {p}: no such path")),
            };
            let _ = tx.send(r);
        })
        .map_err(|e| format!("filter: {e}"))?;
    Ok(rx)
}

/// `old`'s place on `doc` (a re-read of the same value): the cursor,
/// scroll, column, closed folds, a `/` search (its hits found again), a
/// `v` / `V` selection, a half-typed `/` and full size - clamped to the
/// new text.
fn carry_view(old: &DocView, doc: &JsonDoc) -> DocView {
    let last = doc.lines().saturating_sub(1);
    let mut view = DocView::for_doc(doc, old.full);
    // A closed fold stays closed where a fold still starts.
    view.folds.closed = old.folds.closed.clone();
    let (ranges, source) = (view.folds.ranges.clone(), view.folds.source);
    view.folds.set_ranges(ranges, source);
    view.hidden = view.folds.hidden_rows();
    let cursor = view.hidden.snap(old.cursor.min(last));
    view.cursor = cursor;
    if let Some(s) = &old.search {
        // Finds the hits again; the place is put back below.
        view.search_dir(doc, &s.query, s.back);
        view.cursor = cursor;
    }
    view.top = view.hidden.snap(old.top.min(cursor));
    view.hscroll = old.hscroll;
    view.input = old.input.clone();
    view.input_back = old.input_back;
    let mut keys = old.keys.clone();
    if let Some(sel) = keys.sel.as_mut() {
        sel.anchor.row = view.hidden.snap(sel.anchor.row.min(last));
    }
    keys.clamp(&view.lines(doc), cursor);
    view.keys = keys;
    view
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
    /// `m` on a Valkey list / set / zset: read the page at `.1` of key
    /// `.0` (`.2` its length).
    MoreKv(String, PageAt, Option<i64>),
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
    /// A typed Valkey collection shown as a table.
    pub table: Option<KvTable>,
    /// `Enter` on a table row: its value, full size.
    zoom: Option<Zoom>,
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
            table: None,
            zoom: None,
        }
    }

    /// Over a typed collection's table (its doc laid out on a worker).
    pub fn with_table(mut self, table: KvTable) -> Self {
        self.table = Some(table);
        self
    }

    /// The table's rows shown, of all loaded (`None` without a table).
    pub fn table_rows(&self) -> Option<(usize, usize)> {
        self.table.as_ref().map(|t| (t.shown.len(), t.rows.len()))
    }

    /// A row's value is open full size.
    pub fn zoomed(&self) -> bool {
        self.zoom.is_some()
    }

    /// The next page of the table arrived: add it, keep the cursor.
    pub fn more_rows(&mut self, shape: Shape, next: Option<PageAt>) {
        let Some(t) = self.table.as_mut() else {
            return;
        };
        t.append(shape, next);
        let doc = Arc::new(t.doc());
        if let Some(z) = self.zoom.as_mut() {
            // Back from the zoom onto the longer table.
            z.view = DocView::for_doc(&doc, false);
            z.doc = doc;
        } else {
            self.replace(doc);
        }
    }

    fn table_filter(&mut self, q: &str) -> DetailAct {
        let Some(t) = self.table.as_mut() else {
            return DetailAct::None;
        };
        t.set_filter(q);
        let note = if t.filter.is_empty() {
            "filter cleared".to_string()
        } else {
            format!(
                "{} {} of {} hold `{}`",
                t.shown.len(),
                t.cols.0,
                t.rows.len(),
                t.filter
            )
        };
        let doc = Arc::new(t.doc());
        let full = self.view.full;
        self.view = DocView::for_doc(&doc, full);
        self.doc = doc;
        DetailAct::Note(note)
    }

    fn zoom_in(&mut self) -> DetailAct {
        let Some(t) = &self.table else {
            return DetailAct::None;
        };
        let Some(i) = t.row_at(self.view.cursor) else {
            return DetailAct::Note(format!("Enter on a row opens its {}", t.cols.1));
        };
        let (left, value) = &t.rows[i];
        let field = format!("{} {left}", t.cols.0);
        let ident = t.ident(i);
        let doc = Arc::new(JsonDoc::build(value, &[]));
        let view = std::mem::replace(&mut self.view, DocView::for_doc(&doc, true));
        let old = std::mem::replace(&mut self.doc, doc);
        let note = format!("{field}: Esc back to the table");
        self.zoom = Some(Zoom {
            field,
            ident,
            doc: old,
            view,
        });
        DetailAct::Note(note)
    }

    fn zoom_out(&mut self) -> bool {
        let Some(z) = self.zoom.take() else {
            return false;
        };
        self.filter = None;
        self.doc = z.doc;
        self.view = z.view;
        true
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

    /// Can the value be read again in place (`R`, the watch)? Whenever
    /// it is not still loading: [`Detail::keep_view`] carries every
    /// state over.
    pub fn rereadable(&self) -> bool {
        !self.loading
    }

    /// A re-read of the same value (`old` the detail it replaces): keep
    /// the place on the new value - the table's row filter, a zoomed row
    /// (the same field / index / member, its new value), the `.` path
    /// filter (re-run on the new value; the old result stays shown until
    /// it lands), a half-typed `.` / `/`, and the view ([`carry_view`]:
    /// cursor, scroll, column, folds, search, selection, full size).
    /// Returns a note when part of it could not be kept (the zoomed row
    /// is gone).
    pub fn keep_view(&mut self, old: &Detail) -> Option<String> {
        if let (Some(t), Some(o)) = (self.table.as_mut(), old.table.as_ref())
            && !o.filter.is_empty()
        {
            t.set_filter(&o.filter);
            self.doc = Arc::new(t.doc());
        }
        self.show_raw = old.show_raw && self.raw.is_some();
        self.filter_input = old.filter_input.clone();
        if let Some(z) = &old.zoom {
            let table_doc = self.doc.clone();
            let table_view = carry_view(&z.view, &table_doc);
            let row = self.table.as_ref().and_then(|t| {
                let i = t.find(&z.ident)?;
                let (left, value) = &t.rows[i];
                Some((format!("{} {left}", t.cols.0), value.clone()))
            });
            let Some((field, value)) = row else {
                // The row went away: back on the table, in its place.
                self.view = table_view;
                return Some(format!("{}: gone from the value", z.field));
            };
            self.doc = Arc::new(JsonDoc::build(&value, &[]));
            self.zoom = Some(Zoom {
                field,
                ident: z.ident.clone(),
                doc: table_doc,
                view: table_view,
            });
        }
        let mut note = None;
        if let Some(f) = &old.filter {
            match spawn_filter(&f.path, self.base_doc()) {
                Ok(rx) => {
                    self.filter = Some(PathFilter {
                        path: f.path.clone(),
                        doc: f.doc.clone(),
                        rx: Some(rx),
                        rerun: true,
                    });
                    if let Some(d) = &f.doc {
                        self.view = carry_view(&old.view, d);
                        return None;
                    }
                }
                Err(e) => note = Some(e),
            }
        }
        self.view = carry_view(&old.view, &self.base_doc());
        note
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
        let rerun = std::mem::take(&mut f.rerun);
        match r {
            // A re-read's filter: the new result in place, no note (the
            // place kept, as for the value).
            Ok(doc) if rerun => {
                let doc = Arc::new(doc);
                self.view = carry_view(&self.view, &doc);
                f.doc = Some(doc);
                Some(Ok(String::new()))
            }
            Ok(doc) => {
                let path = f.path.clone();
                let doc = Arc::new(doc);
                self.view = DocView::for_doc(&doc, self.view.full);
                if let Some(f) = self.filter.as_mut() {
                    f.doc = Some(doc);
                }
                Some(Ok(format!("filter {path}")))
            }
            // The path is gone from the new value: the filter stays (a
            // later read may bring it back), the body says so.
            Err(e) if rerun => {
                let doc = Arc::new(JsonDoc::plain(format!("({e} in this value)"), "txt"));
                self.view = carry_view(&self.view, &doc);
                f.doc = Some(doc);
                Some(Err(e))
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
        match spawn_filter(&path, self.base_doc()) {
            Ok(rx) => {
                self.filter = Some(PathFilter {
                    path,
                    doc: None,
                    rx: Some(rx),
                    rerun: false,
                });
                DetailAct::None
            }
            Err(e) => DetailAct::Error(e),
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
                    if self.table.is_some() && self.zoom.is_none() {
                        return self.table_filter(&q);
                    }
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
                KeyCode::Enter if self.table.is_some() && self.zoom.is_none() => {
                    return self.zoom_in();
                }
                KeyCode::Char('.') if self.table.is_some() && self.zoom.is_none() => {
                    let q = self.table.as_ref().map(|t| t.filter.clone());
                    self.filter_input = q;
                    return DetailAct::None;
                }
                KeyCode::Char('m') if self.table.is_some() && self.zoom.is_none() => {
                    let Some(t) = &self.table else {
                        return DetailAct::None;
                    };
                    return match &t.next {
                        Some(at) => DetailAct::MoreKv(t.key.clone(), at.clone(), t.len),
                        None => DetailAct::Note(format!("the whole {} is read", t.kind)),
                    };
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
                if self.zoom_out() {
                    return DetailAct::None;
                }
                if self.table.as_ref().is_some_and(|t| !t.filter.is_empty()) {
                    return self.table_filter("");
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
        if let Some(z) = &self.zoom {
            title.push_str(&format!(" | {} (Esc table)", z.field));
        } else if let Some(t) = &self.table {
            let total = t.len.map_or("?".to_string(), |n| n.to_string());
            if t.filter.is_empty() {
                title.push_str(&format!(" | {} of {total}", t.rows.len()));
            } else {
                title.push_str(&format!(
                    " | .{} {}/{}",
                    t.filter,
                    t.shown.len(),
                    t.rows.len()
                ));
            }
            if t.next.is_some() {
                title.push_str(" (m more)");
            }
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
        let table = self.table.is_some() && self.zoom.is_none();
        let (lead, q, hint) = match (&self.filter_input, &self.view.input) {
            (Some(q), _) if table => ("rows ", q, "  Enter filter (empty = all)  Esc cancel"),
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

    /// A typed collection's table: the cells, `.` filtering the left
    /// column, `Enter` opening a value full size and `Esc` back, the
    /// viewer vocabulary over the table text, `m` asking for the next
    /// page.
    #[test]
    fn a_kv_table_filters_zooms_and_pages() {
        use crate::valkey::{Shape, Typed};
        assert_eq!(cell("{\n  \"a\": 1\n}"), "{\"a\":1}");
        assert_eq!(cell(r#"{"z":1,"a":2}"#), r#"{"z":1,"a":2}"#, "order kept");
        assert_eq!(cell("a\tb\nc"), "a\\tb\\nc");
        let long = cell(&"x".repeat(200));
        assert!(
            long.ends_with("...") && long.len() == CELL_MAX + 3,
            "{long}"
        );
        let typed = Typed {
            key: "h".into(),
            kind: "hash".into(),
            ttl: -1,
            encoding: None,
            memory: None,
            len: Some(3),
            shape: Shape::Hash(vec![
                ("name".into(), "Ada".into()),
                ("prefs".into(), "{\n \"a\": 1\n}".into()),
                ("note".into(), "x".repeat(200)),
            ]),
            next: None,
        };
        let table = KvTable::from_typed(&typed).unwrap();
        let mut d = Detail::with_doc("h", None, table.doc()).with_table(table);
        let doc = d.doc();
        assert_eq!(doc.line(0), "field | value");
        assert_eq!(doc.line(1), "------+------");
        assert_eq!(doc.line(3), "prefs | {\"a\":1}");
        assert_eq!(
            code(&mut d, KeyCode::Enter),
            DetailAct::Note("Enter on a row opens its value".into())
        );
        // The viewer vocabulary over the table text.
        k(&mut d, 'V');
        k(&mut d, 'j');
        assert_eq!(
            k(&mut d, 'y'),
            DetailAct::Copy("field | value\n------+------".into(), "2 line(s)".into())
        );
        assert_eq!(k(&mut d, 'i'), DetailAct::None, "i is inert");
        // `.`: the rows whose field holds the text.
        k(&mut d, '.');
        for c in "PRE".chars() {
            k(&mut d, c);
        }
        assert_eq!(
            code(&mut d, KeyCode::Enter),
            DetailAct::Note("1 field of 3 hold `PRE`".into())
        );
        assert_eq!(d.doc().lines(), 3);
        assert_eq!(d.table_rows(), Some((1, 3)));
        // `Enter` on the row: the value, pretty, full size; `Esc` back.
        k(&mut d, 'j');
        k(&mut d, 'j');
        assert!(matches!(code(&mut d, KeyCode::Enter), DetailAct::Note(_)));
        assert!(d.zoomed() && d.view.full);
        assert_eq!(d.doc().text, "{\n  \"a\": 1\n}");
        assert_eq!(
            k(&mut d, 'm'),
            DetailAct::Note("m reads more of a large S3 object".into())
        );
        assert_eq!(code(&mut d, KeyCode::Esc), DetailAct::None);
        assert!(
            !d.zoomed() && d.doc().lines() == 3,
            "back on the filtered table"
        );
        assert_eq!(
            code(&mut d, KeyCode::Esc),
            DetailAct::Note("filter cleared".into())
        );
        assert_eq!(d.doc().lines(), 5);
        assert_eq!(
            k(&mut d, 'm'),
            DetailAct::Note("the whole hash is read".into())
        );
        assert_eq!(code(&mut d, KeyCode::Esc), DetailAct::Back);
        // A list with more: `m` asks for the page after.
        let list = Typed {
            kind: "list".into(),
            len: Some(450),
            shape: Shape::List {
                start: 0,
                items: vec!["a".into(); 200],
            },
            next: Some(PageAt::List(200)),
            ..typed
        };
        let table = KvTable::from_typed(&list).unwrap();
        let mut d = Detail::with_doc("l", None, table.doc()).with_table(table);
        assert_eq!(
            k(&mut d, 'm'),
            DetailAct::MoreKv("h".into(), PageAt::List(200), Some(450))
        );
        d.more_rows(
            Shape::List {
                start: 200,
                items: vec!["b".into(); 200],
            },
            Some(PageAt::List(400)),
        );
        assert_eq!(d.table_rows(), Some((400, 400)));
        assert_eq!(d.doc().line(202), "200   | b");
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
