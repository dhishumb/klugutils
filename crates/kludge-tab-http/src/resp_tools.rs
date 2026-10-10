//! Response tools: the JSON path filter line (`.`), `x` extract a value
//! into a profile var, `+` save the response as a named example on its
//! request and `D` diff the response against another one: a picker of
//! the request's last 20 responses in the history and its saved
//! examples; in the diff `D` swaps the sides and `<` / `>` walk the
//! picker's list.
//!
//! The filter and the diff run on `kludge-http-filter` /
//! `kludge-http-diff` threads and land in `poll` (`drain_resp_tools`);
//! nothing new runs per keystroke. The filter keeps the source order: it
//! finds the value's byte range in the laid-out text (`json::value_range`,
//! no tree) and lays that slice out like a response. The diff is a local
//! unified diff (`similar`, 3 lines of context) of the two laid-out
//! bodies - the Git review renderer lives in `kludge-tab-git`, which a
//! tab crate can't depend on, and `kludge-tab-api` doesn't expose it -
//! drawn windowed like the body.

use std::cell::Cell;
use std::sync::{Arc, mpsc};

use crossterm::event::{KeyCode, KeyEvent};
use kludge_storage::Section;
use kludge_tab_api::Form;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use crate::response::{RespDoc, RespView};
use crate::{Example, HttpTab, Pane, ResponseState, SidebarRef, StatusKind, pane_colors};

/// Examples bigger than this are refused (the collection row holds them).
const MAX_EXAMPLE_BYTES: usize = 2 * 1024 * 1024;

/// What the response pane's compact form is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RespFormKind {
    /// `s`: save the body to a file.
    Save,
    /// `e`: save the response as a named example.
    Example,
    /// `x`: a value into a profile var.
    Extract,
}

/// A `.` filter: its path, and the filtered body once laid out.
pub(crate) struct Filter {
    pub path: String,
    pub doc: Option<Arc<RespDoc>>,
    rx: Option<mpsc::Receiver<Result<RespDoc, String>>>,
}

/// One diff row's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tag {
    Meta,
    Hunk,
    Same,
    Add,
    Del,
}

/// A laid-out diff: every row, and where the hunks start.
pub(crate) struct DiffDoc {
    pub rows: Vec<(Tag, String)>,
    pub hunks: Vec<usize>,
    pub added: usize,
    pub removed: usize,
}

/// A response the current one can be diffed against.
#[derive(Clone, Debug)]
pub(crate) struct DiffSource {
    /// The picker's row and the diff's header (`history 2m ago 200` /
    /// `example ok 200`).
    pub label: String,
    pub headers: Vec<(String, String)>,
    /// An example's body; a history entry's is read on choice (`ts`).
    pub body: Option<String>,
    /// A history entry's key.
    pub ts: Option<i64>,
}

/// `D`: the diff of the response against `sources[source]` (the source
/// on the left, the current response on the right; `swapped` flips them).
pub(crate) struct DiffView {
    pub source: usize,
    pub sources: Vec<DiffSource>,
    pub swapped: bool,
    pub name: String,
    pub doc: Option<Arc<DiffDoc>>,
    rx: Option<mpsc::Receiver<DiffDoc>>,
    pub cursor: usize,
    pub top: usize,
    pub height: usize,
    /// Rows the last frame built (never more than the window).
    pub built: Cell<usize>,
}

impl DiffView {
    /// A diff already laid out (the glyph guard's).
    pub(crate) fn ready(name: &str, doc: DiffDoc) -> Self {
        DiffView {
            source: 0,
            sources: Vec::new(),
            swapped: false,
            name: name.to_string(),
            cursor: doc.hunks.first().copied().unwrap_or(0),
            doc: Some(Arc::new(doc)),
            rx: None,
            top: 0,
            height: 0,
            built: Cell::new(0),
        }
    }
}

/// The unified diff of `old` against `new` (3 lines of context).
pub(crate) fn diff_docs(old: &str, new: &str, old_label: &str, new_label: &str) -> DiffDoc {
    let mut out = DiffDoc {
        rows: vec![
            (Tag::Meta, format!("--- {old_label}")),
            (Tag::Meta, format!("+++ {new_label}")),
        ],
        hunks: Vec::new(),
        added: 0,
        removed: 0,
    };
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_secs(2))
        .diff_lines(old, new);
    let groups = diff.grouped_ops(3);
    if groups.is_empty() {
        out.rows.push((Tag::Meta, "(no differences)".into()));
        return out;
    }
    for group in groups {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let (o, n) = (first.old_range().start, first.new_range().start);
        let (oe, ne) = (last.old_range().end, last.new_range().end);
        out.hunks.push(out.rows.len());
        out.rows.push((
            Tag::Hunk,
            format!("@@ -{},{} +{},{} @@", o + 1, oe - o, n + 1, ne - n),
        ));
        for op in group {
            for change in diff.iter_changes(&op) {
                let tag = match change.tag() {
                    similar::ChangeTag::Equal => Tag::Same,
                    similar::ChangeTag::Insert => {
                        out.added += 1;
                        Tag::Add
                    }
                    similar::ChangeTag::Delete => {
                        out.removed += 1;
                        Tag::Del
                    }
                };
                let text = change.value().trim_end_matches(['\n', '\r']).to_string();
                out.rows.push((tag, text));
            }
        }
    }
    out
}

/// The key and value on JSON display line `row` of `doc`: a scalar's
/// value (a string unquoted), or a whole object / array when the row
/// opens one (compact). The key is the line's own, else `value`.
pub(crate) fn value_at(doc: &RespDoc, row: usize) -> Option<(String, String)> {
    let line = doc.line(row).trim();
    let (key, rest) = match line.strip_prefix('"') {
        Some(_) => {
            let end = crate::json::value_range(line, &[])?.1;
            let after = line[end..].trim_start();
            match after.strip_prefix(':') {
                Some(v) => (serde_json::from_str::<String>(&line[..end]).ok(), v.trim()),
                None => (None, line),
            }
        }
        None => (None, line),
    };
    let rest = rest.trim_end_matches(',').trim();
    if rest.is_empty() || rest.starts_with('}') || rest.starts_with(']') {
        return None;
    }
    let value = if rest == "{" || rest == "[" {
        let f = doc.folds.iter().find(|f| f.start == row)?;
        let block = doc.span_text(row, f.end);
        let block = block.trim().trim_end_matches(',');
        let open = block.find(['{', '['])?;
        let v: serde_json::Value = serde_json::from_str(&block[open..]).ok()?;
        v.to_string()
    } else if rest.starts_with('"') {
        serde_json::from_str::<String>(rest).ok()?
    } else {
        rest.to_string()
    };
    Some((key.unwrap_or_else(|| "value".into()), value))
}

impl HttpTab {
    /// `.`: open the filter line (prefilled with the current path).
    pub(crate) fn start_filter(&mut self) {
        let Some(doc) = self.base_doc() else {
            return;
        };
        if !doc.json {
            self.set_status("the filter is for JSON bodies".into(), StatusKind::Info);
            return;
        }
        let path = self
            .resp_view
            .filter
            .as_ref()
            .map(|f| f.path.clone())
            .unwrap_or_else(|| ".".into());
        self.resp_view.filter_input = Some(path);
    }

    /// `Enter` on the filter line: lay the value out on a worker (an empty
    /// path, or `.`, clears the filter).
    pub(crate) fn run_filter(&mut self, path: String) {
        let path = path.trim().to_string();
        if path.is_empty() || path == "." {
            self.clear_filter();
            return;
        }
        let segs = match crate::asserts::parse_path(&path) {
            Ok(s) => s,
            Err(e) => {
                self.set_status(format!("filter {path}: {e}"), StatusKind::Error);
                return;
            }
        };
        let Some(doc) = self.base_doc() else { return };
        let (tx, rx) = mpsc::channel();
        let p2 = path.clone();
        let started = std::thread::Builder::new()
            .name("kludge-http-filter".into())
            .spawn(move || {
                let r = match crate::json::value_range(&doc.text, &segs) {
                    Some((a, b)) => Ok(RespDoc::build(
                        &doc.text[a..b],
                        &[("content-type".into(), "application/json".into())],
                    )),
                    None => Err(format!("filter {p2}: no such value")),
                };
                let _ = tx.send(r);
            });
        match started {
            Ok(_) => {
                self.resp_view.filter = Some(Filter {
                    path,
                    doc: None,
                    rx: Some(rx),
                })
            }
            Err(e) => self.set_status(format!("filter: {e}"), StatusKind::Error),
        }
    }

    /// Back to the whole body.
    pub(crate) fn clear_filter(&mut self) {
        if self.resp_view.filter.take().is_some()
            && let Some(doc) = self.base_doc()
        {
            let full = self.resp_view.full;
            self.resp_view = RespView::for_doc(&doc, full);
        }
    }

    /// `x`: the value on the cursor line into a profile var (the form
    /// asks for the key, the value and the part).
    pub(crate) fn start_extract(&mut self, doc: &RespDoc) {
        let Some(name) = self
            .active_env
            .and_then(|i| self.envs.get(i))
            .map(|e| e.name.clone())
        else {
            self.set_status(
                "no HTTP profile loaded: E picks one".into(),
                StatusKind::Error,
            );
            return;
        };
        let Some((key, value)) = value_at(doc, self.resp_view.cursor) else {
            self.set_status(
                "x extracts a JSON value: put the cursor on one".into(),
                StatusKind::Info,
            );
            return;
        };
        let form = Form::new(format!("extract into profile {name}"), "extract")
            .field("key", &key)
            .field("value", &value)
            .field("part (http/env)", "http");
        self.resp_form = Some(form);
        self.resp_form_kind = RespFormKind::Extract;
    }

    fn submit_extract(&mut self, form: &Form) -> Result<(), String> {
        let key = form.value(0).trim().to_string();
        let value = form.value(1).to_string();
        let section = match form.value(2).trim().to_ascii_lowercase().as_str() {
            "" | "http" => Section::Http,
            "env" => Section::Env,
            other => return Err(format!("part `{other}`: http or env")),
        };
        if !kludge_storage::is_valid_key(&key) {
            return Err(format!(
                "`{key}` is not a var name (letters, digits, _ . -)"
            ));
        }
        let Some(i) = self.active_env else {
            return Err("no HTTP profile loaded".into());
        };
        let env = &mut self.envs[i];
        let mut p = env.to_profile();
        p.set(section, &key, &value);
        let secret = p.vars(section).iter().any(|v| v.key == key && v.secret);
        env.http = p.http;
        env.env = p.env;
        let name = env.name.clone();
        self.save_env(i)?;
        self.sync_prof_grid();
        let shown = if secret {
            kludge_storage::MASK.to_string()
        } else {
            crate::shorten_for_status(&value)
        };
        let part = if section == Section::Http {
            "http"
        } else {
            "env"
        };
        self.set_status(
            format!("profile {name} [{part}]: {key} = {shown}"),
            StatusKind::Info,
        );
        Ok(())
    }

    /// `e`: save the response as a named example on its request.
    pub(crate) fn start_save_example(&mut self) {
        let Some(SidebarRef::Request { col, req }) = self.current else {
            self.set_status(
                "examples live on a saved request: S / a saves this one first".into(),
                StatusKind::Error,
            );
            return;
        };
        let ResponseState::Done(d) = &self.response else {
            return;
        };
        let n = self
            .collections
            .get(col)
            .and_then(|c| c.requests.get(req))
            .map_or(0, |r| r.examples.len());
        let form = Form::new("save the response as an example", "save")
            .field("name", &format!("{} example {}", d.status, n + 1));
        self.resp_form = Some(form);
        self.resp_form_kind = RespFormKind::Example;
    }

    fn submit_example(&mut self, form: &Form) -> Result<(), String> {
        let name = form.value(0).trim().to_string();
        if name.is_empty() {
            return Err("a name, please".into());
        }
        let Some(SidebarRef::Request { col, req }) = self.current else {
            return Err("the request is gone".into());
        };
        let ResponseState::Done(d) = &self.response else {
            return Err("no response".into());
        };
        if d.body.len() > MAX_EXAMPLE_BYTES {
            return Err(format!(
                "the body is {} (examples keep up to {})",
                crate::format_size(d.body.len()),
                crate::format_size(MAX_EXAMPLE_BYTES)
            ));
        }
        let ex = Example {
            name: name.clone(),
            status: d.status,
            headers: d.headers.clone(),
            body: d.body.clone(),
            saved_at: crate::now_secs(),
        };
        let r = self
            .collections
            .get_mut(col)
            .and_then(|c| c.requests.get_mut(req))
            .ok_or("the request is gone")?;
        match r.examples.iter_mut().find(|e| e.name == name) {
            Some(e) => *e = ex,
            None => r.examples.push(ex),
        }
        let n = r.examples.len();
        self.save_collection(col)?;
        self.set_status(
            format!("example `{name}` saved ({n} on this request) | D diffs against it"),
            StatusKind::Info,
        );
        Ok(())
    }

    /// The saved request's examples.
    fn examples(&self) -> &[Example] {
        match self.current {
            Some(SidebarRef::Request { col, req }) => self
                .collections
                .get(col)
                .and_then(|c| c.requests.get(req))
                .map_or(&[][..], |r| r.examples.as_slice()),
            _ => &[],
        }
    }

    /// What `D` offers: the request's last 20 responses in the history
    /// (not the one shown) and its examples, newest first.
    pub(crate) fn diff_sources(&self) -> Vec<DiffSource> {
        let (url, shown) = match &self.response {
            ResponseState::Done(d) => (d.url.clone(), d.history_ts),
            _ => (String::new(), None),
        };
        let now = crate::now_secs();
        let mut out: Vec<DiffSource> = self
            .history_of_request(21, &url)
            .into_iter()
            .filter(|e| Some(e.ts) != shown)
            .take(20)
            .map(|e| DiffSource {
                label: format!(
                    "history  {}  {}  {}",
                    crate::friendly_age(now, e.ts),
                    e.status,
                    crate::format_size(e.size_bytes)
                ),
                headers: e.response.map(|r| r.headers).unwrap_or_default(),
                body: None,
                ts: Some(e.ts),
            })
            .collect();
        out.extend(self.examples().iter().rev().map(|ex| DiffSource {
            label: format!("example  {}  {}", ex.name, ex.status),
            headers: ex.headers.clone(),
            body: Some(ex.body.clone()),
            ts: None,
        }));
        out
    }

    /// `D`: the picker of what to diff against.
    pub(crate) fn start_diff(&mut self) {
        let sources = self.diff_sources();
        if sources.is_empty() {
            self.set_status(
                "nothing to diff against: send again (history keeps responses) or + saves an example".into(),
                StatusKind::Info,
            );
            return;
        }
        let items = sources.iter().map(|s| s.label.clone()).collect();
        self.popup = Some(crate::popup::Popup::pick(
            "diff the response against",
            items,
            crate::popup::PickKind::Diff(sources),
        ));
    }

    /// The picker's choice: diff `sources[idx]` against the response.
    pub(crate) fn diff_against(&mut self, sources: Vec<DiffSource>, idx: usize) {
        self.run_diff(sources, idx, false);
    }

    fn run_diff(&mut self, mut sources: Vec<DiffSource>, idx: usize, swapped: bool) {
        let Some(src) = sources.get_mut(idx) else {
            return;
        };
        if src.body.is_none()
            && let Some(ts) = src.ts
        {
            src.body = Some(crate::history::body_of(&*self.kv, ts));
        }
        let src = src.clone();
        let Some(doc) = self.base_doc() else { return };
        let (tx, rx) = mpsc::channel();
        let status = match &self.response {
            ResponseState::Done(d) => d.status,
            _ => 0,
        };
        let name = src.label.split_whitespace().collect::<Vec<_>>().join(" ");
        let label = name.clone();
        let started = std::thread::Builder::new()
            .name("kludge-http-diff".into())
            .spawn(move || {
                let old = RespDoc::build(src.body.as_deref().unwrap_or(""), &src.headers);
                let cur_label = format!("current (status {status})");
                let d = if swapped {
                    diff_docs(&doc.text, &old.text, &cur_label, &label)
                } else {
                    diff_docs(&old.text, &doc.text, &label, &cur_label)
                };
                let _ = tx.send(d);
            });
        if let Err(e) = started {
            self.set_status(format!("diff: {e}"), StatusKind::Error);
            return;
        }
        self.resp_view.diff = Some(DiffView {
            source: idx,
            sources,
            swapped,
            name,
            doc: None,
            rx: Some(rx),
            cursor: 0,
            top: 0,
            height: 0,
            built: Cell::new(0),
        });
    }

    /// A key while the diff is up (it takes them all but `f`).
    pub(crate) fn diff_key(&mut self, code: KeyCode) -> bool {
        let Some(v) = self.resp_view.diff.as_mut() else {
            return false;
        };
        let rows = v.doc.as_ref().map_or(0, |d| d.rows.len());
        let page = v.height.max(2) - 1;
        match code {
            KeyCode::Char('f') => return false,
            KeyCode::Char('q') | KeyCode::Esc => {
                self.resp_view.diff = None;
            }
            KeyCode::Char('D') => {
                let (sources, idx, swapped) =
                    (std::mem::take(&mut v.sources), v.source, !v.swapped);
                if sources.is_empty() {
                    // A sample with nothing behind it: D closes.
                    self.resp_view.diff = None;
                } else {
                    self.run_diff(sources, idx, swapped);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                v.cursor = (v.cursor + 1).min(rows.saturating_sub(1))
            }
            KeyCode::Char('k') | KeyCode::Up => v.cursor = v.cursor.saturating_sub(1),
            KeyCode::PageDown => v.cursor = (v.cursor + page).min(rows.saturating_sub(1)),
            KeyCode::PageUp => v.cursor = v.cursor.saturating_sub(page),
            KeyCode::Char('g') | KeyCode::Home => v.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => v.cursor = rows.saturating_sub(1),
            KeyCode::Char('n') | KeyCode::Char('N') => {
                if let Some(d) = &v.doc {
                    let next = if code == KeyCode::Char('n') {
                        d.hunks.iter().find(|&&h| h > v.cursor).or(d.hunks.first())
                    } else {
                        d.hunks
                            .iter()
                            .rev()
                            .find(|&&h| h < v.cursor)
                            .or(d.hunks.last())
                    };
                    if let Some(&h) = next {
                        v.cursor = h;
                    }
                }
            }
            KeyCode::Char('<') | KeyCode::Char('>') => {
                let (cur, n, swapped) = (v.source, v.sources.len(), v.swapped);
                let next = if code == KeyCode::Char('<') {
                    cur.checked_sub(1)
                } else {
                    (cur + 1 < n).then_some(cur + 1)
                };
                match next {
                    Some(i) => {
                        let sources = std::mem::take(&mut v.sources);
                        self.run_diff(sources, i, swapped);
                    }
                    None => self.set_status(format!("source {}/{n}", cur + 1), StatusKind::Info),
                }
            }
            _ => {}
        }
        true
    }

    /// The `s` / `e` / `x` form's Enter.
    pub(crate) fn submit_resp_form(&mut self, form: Form) {
        let r = match self.resp_form_kind {
            RespFormKind::Save => {
                self.submit_save_form(&form);
                return;
            }
            RespFormKind::Example => self.submit_example(&form),
            RespFormKind::Extract => self.submit_extract(&form),
        };
        if let Err(why) = r {
            self.set_status(why, StatusKind::Error);
            self.resp_form = Some(form);
        }
    }

    /// A key while the `.` filter line is open.
    pub(crate) fn filter_input_key(&mut self, key: KeyEvent) {
        let Some(q) = self.resp_view.filter_input.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.resp_view.filter_input = None,
            KeyCode::Enter => {
                let p = self.resp_view.filter_input.take().unwrap_or_default();
                self.run_filter(p);
            }
            KeyCode::Backspace => {
                q.pop();
            }
            KeyCode::Char(c) => q.push(c),
            _ => {}
        }
    }

    /// Finished filter / diff work, merged in `poll`.
    pub(crate) fn drain_resp_tools(&mut self) -> bool {
        let mut changed = false;
        if let Some(f) = self.resp_view.filter.as_mut()
            && let Some(rx) = f.rx.as_ref()
        {
            match rx.try_recv() {
                Ok(Ok(doc)) => {
                    let doc = Arc::new(doc);
                    let full = self.resp_view.full;
                    let mut filter = self.resp_view.filter.take();
                    self.resp_view = RespView::for_doc(&doc, full);
                    if let Some(f) = filter.as_mut() {
                        f.rx = None;
                        f.doc = Some(doc.clone());
                        self.set_status(
                            format!("filter {}: {} line(s) | Esc clears", f.path, doc.lines()),
                            StatusKind::Info,
                        );
                    }
                    self.resp_view.filter = filter;
                    changed = true;
                }
                Ok(Err(e)) => {
                    self.resp_view.filter = None;
                    self.set_status(e, StatusKind::Error);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.resp_view.filter = None;
                    changed = true;
                }
            }
        }
        if let Some(d) = self.resp_view.diff.as_mut()
            && let Some(rx) = d.rx.as_ref()
        {
            match rx.try_recv() {
                Ok(doc) => {
                    let msg = format!(
                        "diff vs `{}`: +{} -{} in {} hunk(s)",
                        d.name,
                        doc.added,
                        doc.removed,
                        doc.hunks.len()
                    );
                    d.cursor = doc.hunks.first().copied().unwrap_or(0);
                    d.doc = Some(Arc::new(doc));
                    d.rx = None;
                    self.set_status(msg, StatusKind::Info);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.resp_view.diff = None;
                    changed = true;
                }
            }
        }
        changed
    }

    /// The diff, windowed, in the response body's place.
    pub(crate) fn render_diff(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.focused == Pane::Response;
        let (border, _) = pane_colors(focused);
        let Some(v) = self.resp_view.diff.as_mut() else {
            return;
        };
        let n = v.sources.len();
        let sides = if v.swapped { "current vs " } else { "" };
        let mut title = if n > 0 {
            format!(" diff: {sides}{} ({}/{n}) ", v.name, v.source + 1)
        } else {
            format!(" diff: example {} ", v.name)
        };
        if let Some(d) = &v.doc {
            let at = d.hunks.iter().filter(|&&h| h <= v.cursor).count();
            title.push_str(&format!(
                "+{} -{} | hunk {at}/{} ",
                d.added,
                d.removed,
                d.hunks.len()
            ));
        }
        title.push_str("| n/N hunk  </> source  D swap  q back ");
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let h = inner.height as usize;
        v.height = h;
        let Some(doc) = v.doc.clone() else {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "... diffing",
                    Style::default().fg(Color::DarkGray),
                )),
                inner,
            );
            return;
        };
        if v.cursor < v.top {
            v.top = v.cursor;
        } else if v.cursor >= v.top + h.max(1) {
            v.top = v.cursor + 1 - h.max(1);
        }
        let width = inner.width as usize;
        let lines: Vec<Line<'static>> = doc
            .rows
            .iter()
            .enumerate()
            .skip(v.top)
            .take(h)
            .map(|(i, (tag, text))| {
                let (mark, style) = match tag {
                    Tag::Meta => ("", Style::default().fg(Color::DarkGray).bold()),
                    Tag::Hunk => ("", Style::default().fg(Color::LightCyan)),
                    Tag::Same => (" ", Style::default().fg(Color::Gray)),
                    Tag::Add => ("+", Style::default().fg(Color::LightGreen)),
                    Tag::Del => ("-", Style::default().fg(Color::LightRed)),
                };
                let t: String = format!("{mark}{text}")
                    .chars()
                    .map(|c| if c == '\t' { ' ' } else { c })
                    .take(width)
                    .collect();
                let mut line = Line::styled(t, style);
                if i == v.cursor && focused {
                    line = line.style(Style::default().add_modifier(Modifier::REVERSED));
                }
                line
            })
            .collect();
        v.built.set(lines.len());
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_docs_are_unified_with_hunks() {
        let old: String = (0..40).map(|i| format!("line {i}\n")).collect();
        let new = old
            .replace("line 5\n", "line five\n")
            .replace("line 30\n", "");
        let d = diff_docs(&old, &new, "a", "b");
        assert_eq!((d.added, d.removed, d.hunks.len()), (1, 2, 2));
        assert_eq!(d.rows[0], (Tag::Meta, "--- a".to_string()));
        assert_eq!(d.rows[d.hunks[0]].1, "@@ -3,7 +3,7 @@");
        assert!(d.rows.contains(&(Tag::Add, "line five".into())));
        assert!(d.rows.contains(&(Tag::Del, "line 30".into())));
        let same = diff_docs("a\n", "a\n", "x", "y");
        assert_eq!(same.rows.last().unwrap().1, "(no differences)");
    }

    #[test]
    fn value_at_reads_scalars_and_blocks() {
        let doc = RespDoc::build(
            r#"{"token":"abc","n":5,"obj":{"a":[1,2]},"list":["x"]}"#,
            &[("content-type".into(), "application/json".into())],
        );
        let find = |needle: &str| {
            (0..doc.lines())
                .find(|&i| doc.line(i).contains(needle))
                .unwrap()
        };
        assert_eq!(
            value_at(&doc, find("\"token\"")),
            Some(("token".into(), "abc".into()))
        );
        assert_eq!(
            value_at(&doc, find("\"n\"")),
            Some(("n".into(), "5".into()))
        );
        assert_eq!(
            value_at(&doc, find("\"obj\"")),
            Some(("obj".into(), r#"{"a":[1,2]}"#.into()))
        );
        assert_eq!(
            value_at(&doc, find("\"x\"")),
            Some(("value".into(), "x".into()))
        );
        assert_eq!(value_at(&doc, 0).map(|v| v.0), Some("value".into()));
        assert_eq!(value_at(&doc, doc.lines() - 1), None);
    }
}
