//! The entries picker (8.1; the contract's section C): `n` in a request
//! tab's URL bar or request pane lists the entries that apply to the
//! request (`entries.rs`) - a top row `As saved`, then each entry `name
//! VAR=value ...` (secrets masked).
//!
//! | Key | Does |
//! | --- | --- |
//! | `j k` / arrows, `g G` | move |
//! | `Enter` | send once with it (nothing changed in the tab; `As saved` = a plain send) |
//! | `o` | fill the tab with it: its vars as request vars, its body, its headers; the tab marked modified, nothing saved |
//! | `d` then `y` | delete the entry (any other key keeps it) |
//! | `s` | save the open tab as an entry (a name prompt): its request vars, its body when it differs from the saved request's, its headers that differ from the saved request's; `Authorization` / `Cookie` / `Host` / `Content-Length` left out and named |
//! | `/` | filter the rows (name, vars; any case): `Enter` keeps it, `Esc` clears it |
//! | `Esc` / `q` | close |
//!
//! 8.9: opening a request with flows from the tree (executeflow,
//! previewWorkflow) opens the picker at once (`on_open`): `Enter` puts
//! the flow under the cursor into the tab (as `o` does), `Esc` (or `As
//! saved`) leaves the request as saved; `s` is not offered there.
//!
//! It lives in the tab's one popup slot (`Popup::Entries`), so it takes
//! every key while open, draws over the whole tab and holds a tree
//! reload, like the `w` picker it is shaped after. A save or delete
//! anywhere (another session, `kludge http entries delete`, an import)
//! moves `entries::entries_generation`, and `poll` re-reads the list.

use crossterm::event::{KeyCode, KeyEvent};
use kludge_tab_api::{Form, FormOutcome};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use crate::entries::{self, Entry};
use crate::popup::Popup;
use crate::{HttpTab, SidebarRef, StatusKind};

/// The picker's state.
pub(crate) struct EntriesPicker {
    /// The request's collection and index.
    col: usize,
    req: usize,
    /// `collection/folder/name`.
    path: String,
    /// The entries that apply, by name.
    entries: Vec<Entry>,
    /// Indexes into `entries` the filter keeps.
    shown: Vec<usize>,
    /// 0 = `As saved`, `i + 1` = `shown[i]`.
    cursor: usize,
    filter: String,
    typing: bool,
    /// `d` pressed: the next `y` deletes this entry.
    confirm: Option<String>,
    /// `s`: the name prompt.
    naming: Option<Form>,
    /// [`entries::entries_generation`] when the list was read.
    generation: u64,
    /// 8.9: opened with the request from the tree - `Enter` applies the
    /// flow, `Esc` keeps the request as saved.
    pub(crate) on_open: bool,
}

impl EntriesPicker {
    fn selected(&self) -> Option<&Entry> {
        self.cursor
            .checked_sub(1)
            .and_then(|i| self.shown.get(i))
            .and_then(|&i| self.entries.get(i))
    }

    fn refilter(&mut self) {
        let q = self.filter.to_lowercase();
        self.shown = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                q.is_empty()
                    || e.name.to_lowercase().contains(&q)
                    || e.vars.keys().any(|k| k.to_lowercase().contains(&q))
            })
            .collect();
        self.cursor = self.cursor.min(self.shown.len());
    }

    /// The rows as drawn (`As saved` first).
    pub(crate) fn rows(&self) -> Vec<String> {
        let mut out = vec!["As saved".to_string()];
        out.extend(self.shown.iter().map(|&i| self.entries[i].row(false)));
        out
    }

    /// Whether the name prompt is up (a paste goes there).
    pub(crate) fn naming_mut(&mut self) -> Option<&mut Form> {
        self.naming.as_mut()
    }
}

impl HttpTab {
    /// `n`: the entries picker for the request in front (a saved one: an
    /// entry belongs to its collection).
    pub(crate) fn open_entries_picker(&mut self) {
        let Some(SidebarRef::Request { col, req }) = self.current else {
            self.set_status(
                "entries belong to a saved request's collection - S saves this one first".into(),
                StatusKind::Info,
            );
            return;
        };
        if let Some(p) = self.entries_picker_for(col, req) {
            self.popup = Some(Popup::Entries(Box::new(p)));
        }
    }

    /// 8.9: the tree opened the request in front - with flows that apply,
    /// the picker at once (`on_open`: `Enter` applies, `Esc` as saved).
    pub(crate) fn open_flow_picker_on_open(&mut self) {
        let Some(SidebarRef::Request { col, req }) = self.current else {
            return;
        };
        if self.popup.is_some() {
            return;
        }
        let Some(mut p) = self.entries_picker_for(col, req) else {
            return;
        };
        if p.entries.is_empty() {
            return;
        }
        p.on_open = true;
        let n = p.entries.len();
        self.popup = Some(Popup::Entries(Box::new(p)));
        self.set_status(
            format!(
                "{n} flow{} for this request - Enter applies one, Esc keeps it as saved",
                if n == 1 { "" } else { "s" }
            ),
            StatusKind::Info,
        );
    }

    /// The picker for request `req` of `col`, its entries read.
    fn entries_picker_for(&self, col: usize, req: usize) -> Option<EntriesPicker> {
        let c = self.collections.get(col)?;
        let r = c.requests.get(req)?;
        let path = format!("{}/{}", c.name, crate::headless::request_rel(r));
        let mut p = EntriesPicker {
            col,
            req,
            path,
            entries: Vec::new(),
            shown: Vec::new(),
            cursor: 0,
            filter: String::new(),
            typing: false,
            confirm: None,
            naming: None,
            generation: 0,
            on_open: false,
        };
        self.reload_entries_into(&mut p);
        Some(p)
    }

    /// Read the entries of `p`'s request again (the live URL decides what
    /// applies, so an edited `{{VAR}}` counts).
    fn reload_entries_into(&self, p: &mut EntriesPicker) {
        p.generation = entries::entries_generation();
        let Some(c) = self.collections.get(p.col) else {
            p.entries.clear();
            p.refilter();
            return;
        };
        let mut live = request_of!(self);
        live.name = c
            .requests
            .get(p.req)
            .map(|r| r.name.clone())
            .unwrap_or_default();
        p.entries = entries::load_for(&*self.kv, &c.name)
            .into_iter()
            .filter(|e| e.applies_to(&live, &p.path))
            .collect();
        p.refilter();
    }

    /// `poll`: the list again when an entry was written anywhere.
    pub(crate) fn poll_entries_picker(&mut self) -> bool {
        let Some(Popup::Entries(p)) = self.popup.as_mut() else {
            return false;
        };
        if p.generation == entries::entries_generation() {
            return false;
        }
        let Some(Popup::Entries(mut p)) = self.popup.take() else {
            return false;
        };
        self.reload_entries_into(&mut p);
        self.popup = Some(Popup::Entries(p));
        true
    }

    /// A key while the picker is open.
    pub(crate) fn entries_key(&mut self, key: KeyEvent) {
        let Some(Popup::Entries(mut p)) = self.popup.take() else {
            return;
        };
        // The name prompt.
        if let Some(mut form) = p.naming.take() {
            match form.handle_key(&key) {
                FormOutcome::Continue => p.naming = Some(form),
                FormOutcome::Cancel => {}
                FormOutcome::Submit => {
                    let name = form.value(0).to_string();
                    match self.save_tab_as_entry(&p, &name) {
                        Ok(note) => {
                            self.set_status(note, StatusKind::Info);
                            self.reload_entries_into(&mut p);
                        }
                        Err(why) => {
                            form.set_status(why.clone());
                            self.set_status(why, StatusKind::Error);
                            p.naming = Some(form);
                        }
                    }
                }
            }
            self.popup = Some(Popup::Entries(p));
            return;
        }
        // `d` asked: `y` deletes, anything else keeps it.
        if let Some(name) = p.confirm.take() {
            if matches!(key.code, KeyCode::Char('y')) {
                let col_name = self
                    .collections
                    .get(p.col)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                match entries::delete(&*self.kv, &col_name, &name) {
                    Ok(e) => self.set_status(
                        format!("entry {} deleted from {col_name}", e.name),
                        StatusKind::Info,
                    ),
                    Err(why) => self.set_status(why, StatusKind::Error),
                }
                self.reload_entries_into(&mut p);
            } else {
                self.set_status("entry kept".into(), StatusKind::Info);
            }
            self.popup = Some(Popup::Entries(p));
            return;
        }
        // The `/` filter being typed.
        if p.typing {
            match key.code {
                KeyCode::Enter => p.typing = false,
                KeyCode::Esc => {
                    p.typing = false;
                    p.filter.clear();
                    p.refilter();
                }
                KeyCode::Backspace => {
                    p.filter.pop();
                    p.refilter();
                }
                KeyCode::Char(c) => {
                    p.filter.push(c);
                    p.refilter();
                }
                _ => {}
            }
            self.popup = Some(Popup::Entries(p));
            return;
        }
        let last = p.shown.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if !p.filter.is_empty() && key.code == KeyCode::Esc {
                    p.filter.clear();
                    p.refilter();
                } else {
                    if p.on_open {
                        self.set_status("as saved: no flow applied".into(), StatusKind::Info);
                    }
                    return;
                }
            }
            // 8.9, opened with the request: Enter applies the flow (`o`).
            KeyCode::Enter if p.on_open => {
                match p.selected().cloned() {
                    None => self.set_status("as saved: no flow applied".into(), StatusKind::Info),
                    Some(e) => {
                        self.fill_with_entry(&e);
                        self.say_flow_applied(&e);
                    }
                }
                return;
            }
            KeyCode::Char('s') if p.on_open => {}
            KeyCode::Char('j') | KeyCode::Down => p.cursor = (p.cursor + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => p.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => p.cursor = last,
            KeyCode::Char('/') => p.typing = true,
            KeyCode::Enter => {
                let chosen = p.selected().cloned();
                // The picker closes: the response is what to look at.
                match chosen {
                    None => self.send_request(),
                    Some(e) => self.send_once_with_entry(&e),
                }
                return;
            }
            KeyCode::Char('o') => match p.selected().cloned() {
                Some(e) => {
                    self.fill_with_entry(&e);
                    return;
                }
                None => self.set_status(
                    "As saved: the tab already holds the saved request (o fills an entry)".into(),
                    StatusKind::Info,
                ),
            },
            KeyCode::Char('d') => match p.selected() {
                Some(e) => {
                    self.set_status(
                        format!("delete entry {}? y deletes, any other key keeps it", e.name),
                        StatusKind::Info,
                    );
                    p.confirm = Some(e.name.clone());
                }
                None => self.set_status(
                    "As saved is the request itself - d deletes an entry".into(),
                    StatusKind::Info,
                ),
            },
            KeyCode::Char('s') => {
                let title = format!("save this tab as an entry of {}", {
                    self.collections
                        .get(p.col)
                        .map(|c| c.name.clone())
                        .unwrap_or_default()
                });
                p.naming = Some(Form::new(title, "save").field("entry name", ""));
            }
            _ => {}
        }
        self.popup = Some(Popup::Entries(p));
    }

    /// Send the live request once with entry `e` - its vars over the
    /// profile's, its body and headers - then put the tab back as it was.
    pub(crate) fn send_once_with_entry(&mut self, e: &Entry) {
        let before = request_of!(self);
        let dirty = self.dirty;
        self.apply_entry_live(e);
        self.send_request();
        fill_from_request!(self, &before);
        self.dirty = dirty;
        self.entry_vars.clear();
        if self.send_rx.is_some() {
            self.set_status(
                format!("sending with entry {} (this send only, not saved)", e.name),
                StatusKind::Info,
            );
        }
    }

    /// Entry `e` over the live fields (its body and headers) and its vars
    /// into the `{{KEY}}` map (`entry_vars`), a `--var` key left out.
    pub(crate) fn apply_entry_live(&mut self, e: &Entry) {
        let mut r = request_of!(self);
        e.apply_to(&mut r);
        fill_from_request!(self, &r);
        self.entry_vars = e
            .vars
            .iter()
            .filter(|(k, _)| !self.cli_var_keys.iter().any(|c| c == *k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
    }

    /// `o`: the tab filled with `e` - its vars as request vars, its body,
    /// its headers; marked modified, nothing saved.
    pub(crate) fn fill_with_entry(&mut self, e: &Entry) {
        let mut r = request_of!(self);
        e.apply_to(&mut r);
        for (k, v) in &e.vars {
            match r.vars_pre.iter_mut().find(|p| p.key == *k) {
                Some(p) => {
                    p.value = v.clone();
                    p.enabled = true;
                }
                None => r.vars_pre.push(crate::import::kv(k, v, true)),
            }
        }
        fill_from_request!(self, &r);
        self.dirty = true;
        self.strip_touched = Some(std::time::Instant::now());
        self.set_status(
            format!(
                "entry {} filled in - modified, S saves it into the request",
                e.name
            ),
            StatusKind::Info,
        );
    }

    /// Entry `name` of collection `col` for request `req`, when it applies
    /// to it (`--entry`); else why not.
    pub(crate) fn entry_for(&self, col: usize, req: usize, name: &str) -> Result<Entry, String> {
        let c = self
            .collections
            .get(col)
            .ok_or_else(|| "the collection is gone".to_string())?;
        let r = c
            .requests
            .get(req)
            .ok_or_else(|| "the request is gone".to_string())?;
        let path = format!("{}/{}", c.name, crate::headless::request_rel(r));
        let Some(e) = entries::find(&*self.kv, &c.name, name) else {
            return Err(entries::no_entry(
                &c.name,
                name.trim(),
                &entries::load_for(&*self.kv, &c.name),
            ));
        };
        if !e.applies_to(r, &path) {
            return Err(format!(
                "entry `{}` does not apply to {path} (it sets {})",
                e.name,
                e.sets()
            ));
        }
        Ok(e)
    }

    /// `s` in the picker: the open tab as entry `name` - its request vars,
    /// its body when it differs from the saved request's, its headers that
    /// differ (the credentials left out and named). The status line.
    fn save_tab_as_entry(&self, p: &EntriesPicker, name: &str) -> Result<String, String> {
        let c = self
            .collections
            .get(p.col)
            .ok_or_else(|| "the collection is gone".to_string())?;
        let saved = c
            .requests
            .get(p.req)
            .ok_or_else(|| "the request is gone".to_string())?;
        let name = entries::check_name(name)?;
        if let Some(old) = entries::find(&*self.kv, &c.name, &name) {
            return Err(format!(
                "entry `{}` exists in {} - d deletes it first",
                old.name, c.name
            ));
        }
        let live = request_of!(self);
        let mut e = Entry::new(&c.name, &name);
        e.request = Some(p.path.clone());
        e.vars = live
            .vars_pre
            .iter()
            .filter(|v| v.enabled && !v.key.is_empty())
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect();
        let (ours, theirs) = (entries::body_text(&live), entries::body_text(saved));
        if live.body_kind != saved.body_kind || !entries::same_body(&ours, &theirs) {
            e.body_kind = Some(entries::kind_name(&live).unwrap_or("none").to_string());
            e.body = Some(ours);
        }
        let mut left_out: Vec<String> = Vec::new();
        for h in live
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.trim().is_empty())
        {
            let k = h.key.trim();
            let same = saved
                .headers
                .iter()
                .any(|s| s.enabled && s.key.trim().eq_ignore_ascii_case(k) && s.value == h.value);
            if same {
                continue;
            }
            if entries::NEVER_HELD
                .iter()
                .any(|n| k.eq_ignore_ascii_case(n))
            {
                if !left_out.iter().any(|x| x.eq_ignore_ascii_case(k)) {
                    left_out.push(k.to_string());
                }
                continue;
            }
            e.headers.retain(|x, _| !x.eq_ignore_ascii_case(k));
            e.headers.insert(k.to_string(), h.value.clone());
        }
        let what = entries::what_it_holds(e.headers.len(), e.body.is_some());
        let sets = e.sets();
        entries::save(&*self.kv, e, false)?;
        let mut note = format!("entry {name} saved to {} ({sets}; {what})", c.name);
        if !left_out.is_empty() {
            note.push_str(&format!(" - left out {}", left_out.join(", ")));
        }
        Ok(note)
    }

    /// Draw the picker over `area` (the whole tab).
    pub(crate) fn render_entries_picker(&self, frame: &mut Frame, area: Rect, p: &EntriesPicker) {
        let rows = p.rows();
        let title = if p.on_open {
            format!(" flows of {} - which one? ", p.path)
        } else {
            format!(" entries of {} ", p.path)
        };
        let footer = if p.confirm.is_some() {
            " y deletes the entry  any other key keeps it".to_string()
        } else if p.typing {
            format!(" filter: {}  (Enter keeps, Esc clears)", p.filter)
        } else if p.on_open {
            " Enter applies it  d delete  / filter  Esc as saved".to_string()
        } else if !p.filter.is_empty() {
            format!(
                " /{}  Enter send  o fill  s save  d delete  Esc clear",
                p.filter
            )
        } else {
            " Enter send once  o fill  s save tab  d delete  / filter  Esc close".to_string()
        };
        let widest = rows
            .iter()
            .map(|s| s.chars().count() + 4)
            .chain([title.chars().count() + 4, footer.chars().count() + 2])
            .max()
            .unwrap_or(20);
        let w = (widest as u16).min(area.width);
        let h = (rows.len() as u16 + 4).min(area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        kludge_tab_api::overlay::clear(frame, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let room = inner.height.saturating_sub(2) as usize;
        let top = (p.cursor + 1).saturating_sub(room.max(1));
        let mut lines: Vec<Line<'static>> = rows
            .iter()
            .enumerate()
            .skip(top)
            .take(room)
            .map(|(i, s)| {
                let mut line = Line::raw(format!(" {s}"));
                if i == 0 {
                    line = line.style(Style::default().fg(Color::Cyan));
                }
                if i == p.cursor {
                    line = line.style(Style::default().add_modifier(Modifier::REVERSED));
                }
                line
            })
            .collect();
        if rows.len() == 1 {
            lines.push(Line::styled(
                if p.filter.is_empty() {
                    " (no entries apply - s saves this tab as one)"
                } else {
                    " (no entry matches the filter)"
                },
                Style::default().fg(Color::DarkGray),
            ));
        }
        while lines.len() < room + 1 {
            lines.push(Line::raw(""));
        }
        lines.truncate(room + 1);
        lines.push(Line::styled(footer, Style::default().fg(Color::DarkGray)));
        frame.render_widget(Paragraph::new(lines), inner);
        if let Some(form) = &p.naming {
            form.render(frame, area);
        }
    }

    /// Open the picker on a sample (the glyph guard): `which` = `list` or
    /// `save` (the name prompt up); `close` closes it. Only the popup
    /// changes: the tab's collections and fields are left alone.
    #[doc(hidden)]
    pub fn show_entries_sample(&mut self, which: &str) {
        self.popup = None;
        if which == "close" {
            return;
        }
        let name = "guard".to_string();
        let col = 0;
        let mut nightly = Entry::new(&name, "nightly");
        nightly.vars.insert("FLOW_ID".into(), "1234".into());
        nightly
            .vars
            .insert("API_TOKEN".into(), "sample-secret".into());
        nightly.headers.insert("X-Tenant".into(), "acme".into());
        nightly.body = Some("{\"mode\":\"nightly\"}".into());
        let mut adhoc = Entry::new(&name, "adhoc");
        adhoc.vars.insert("FLOW_ID".into(), "77".into());
        let mut p = EntriesPicker {
            col,
            req: 0,
            path: format!("{name}/executeFlow"),
            entries: vec![adhoc, nightly],
            shown: Vec::new(),
            cursor: 1,
            filter: String::new(),
            typing: false,
            confirm: None,
            naming: None,
            generation: entries::entries_generation(),
            on_open: which == "open",
        };
        p.refilter();
        if which == "save" {
            p.naming = Some(
                Form::new("save this tab as an entry of guard", "save")
                    .field("entry name", "weekly"),
            );
        }
        self.popup = Some(Popup::Entries(Box::new(p)));
    }
}
