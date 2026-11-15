//! The Notes view's Obsidian-style surface: following links (under the
//! cursor, into code), the Links section (backlinks with their lines,
//! Related), the graph, the trash, templates and the daily note, the
//! folder import, the vault hook-up and the `[[` autocomplete.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::graph::{GraphRow, LinkGraph, RowKind, filter_rows};
use crate::import::{ImportOptions, ImportReport, import_dir};
use crate::links::{self, CodeHit, Resolved};
use crate::related::{self, NoteHit, Related};
use crate::store::TrashEntry;
use crate::templates;
use crate::vault::VaultSync;
use crate::{
    Mode, Msg, NotePayload, NotesTab, Pane, compose_note_text, expand_tilde, extract_wiki_links,
    now_secs,
};

/// `T`: the trash list.
pub(crate) struct TrashView {
    pub entries: Vec<TrashEntry>,
    pub cursor: usize,
}

/// `G`: the note's neighbourhood.
pub(crate) struct GraphView {
    pub rows: Vec<GraphRow>,
    pub filter: String,
    /// `/` is typing the filter.
    pub typing: bool,
    /// Into the filtered rows.
    pub cursor: usize,
    /// The note in the centre.
    pub root: String,
    /// `1` / `2` / `3`.
    pub depth: usize,
}

impl GraphView {
    fn shown(&self) -> Vec<usize> {
        filter_rows(&self.rows, &self.filter)
    }
}

/// `n` with templates: `(blank)` then each template (note ids).
pub(crate) struct TemplatePick {
    pub ids: Vec<String>,
    pub cursor: usize,
}

/// The `[[` autocomplete over the note editor.
pub(crate) struct Autocomplete {
    /// What was typed after `[[`.
    pub query: String,
    pub items: Vec<String>,
    pub selected: usize,
}

/// One line that links to a note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Backlink {
    pub source_id: String,
    pub source_title: String,
    /// 1-based line in the source's body.
    pub line: usize,
    pub text: String,
}

/// Every linking line, keyed by the lowercased target title; one entry
/// per (source, line), sorted by source title then line.
pub(crate) fn build_backlink_lines<'a>(
    notes: impl IntoIterator<Item = (&'a String, &'a NotePayload)>,
) -> HashMap<String, Vec<Backlink>> {
    let mut out: HashMap<String, Vec<Backlink>> = HashMap::new();
    for (id, p) in notes {
        let own = p.title.to_lowercase();
        for (i, line) in p.body_md.lines().enumerate() {
            let mut seen = BTreeSet::new();
            for (_, _, inner) in links::links_in_line(line) {
                let key = links::link_key(inner);
                if key.is_empty() || key == own || !seen.insert(key.clone()) {
                    continue;
                }
                out.entry(key).or_default().push(Backlink {
                    source_id: id.clone(),
                    source_title: p.title.clone(),
                    line: i + 1,
                    text: line.trim().to_string(),
                });
            }
        }
    }
    for v in out.values_mut() {
        v.sort_by(|a, b| (&a.source_title, a.line).cmp(&(&b.source_title, b.line)));
    }
    out
}

/// A selectable row of the Links section.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LinkRow {
    Back(Backlink),
    Note(NoteHit),
    Code(CodeHit),
}

fn pct(score: f32) -> String {
    format!("{:.0}%", (score.clamp(0.0, 1.0) * 100.0).round())
}

impl NotesTab {
    // -- the vault, config, writes ------------------------------------------------

    /// Apply `[notes]`: start / swap / stop the vault worker; purge the
    /// trash by age once per tab.
    pub(crate) fn apply_notes_config(&mut self, cfg: &kludge_config::NotesConfig) {
        self.notes_cfg = cfg.clone();
        let want = cfg.vault.trim();
        let root = (!want.is_empty()).then(|| {
            let p = expand_tilde(want);
            if p.is_relative() {
                self.session.as_ref().map(|s| s.cwd().join(&p)).unwrap_or(p)
            } else {
                p
            }
        });
        let same = match (&self.vault, &root) {
            (Some(v), Some(r)) => v.root() == r.as_path(),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.vault = root.map(|r| VaultSync::shared(r, self.store.clone()));
            self.vault_gen = 0;
        }
        if !self.purged {
            self.purged = true;
            let n = self.store.purge_older_than(cfg.trash_days, now_secs());
            if n > 0 {
                self.last_status = Some(format!(
                    "purged {n} note(s) trashed over {} days ago",
                    cfg.trash_days
                ));
            }
        }
    }

    /// After a write in kludge: the vault syncs, Related refreshes.
    pub(crate) fn after_write(&mut self) {
        if let Some(v) = &self.vault {
            v.sync();
        }
        self.related_for = None;
        self.schedule_related();
    }

    /// The vault worker for tests (and the shell's status).
    #[doc(hidden)]
    pub fn vault_root(&self) -> Option<std::path::PathBuf> {
        self.vault.as_ref().map(|v| v.root().to_path_buf())
    }

    /// Merge what the workers finished: vault passes, Related, imports,
    /// the debounce. Returns whether anything changed.
    pub(crate) fn poll_features(&mut self) -> bool {
        let mut changed = false;
        if let Some(v) = self.vault.clone() {
            let g = v.generation();
            if g != self.vault_gen {
                self.vault_gen = g;
                let id = self.focused_note_id();
                self.reload();
                if let Some(id) = id {
                    self.select_note_id(&id);
                }
                changed = true;
            }
            let (seq, line) = v.status();
            if seq != self.vault_status_seq {
                self.vault_status_seq = seq;
                if let Some(l) = line {
                    self.last_status = Some(l);
                }
                changed = true;
            }
        }
        if let Some((id, due)) = self.related_due.clone()
            && Instant::now() >= due
        {
            self.related_due = None;
            changed |= self.start_related(id);
        }
        changed
    }

    // -- Related -------------------------------------------------------------------

    /// The focused note changed (or its text): Related refreshes after the
    /// debounce.
    pub(crate) fn schedule_related(&mut self) {
        let Some(id) = self.focused_note_id() else {
            self.related = Related::None;
            self.related_for = None;
            return;
        };
        if self.related_for.as_deref() == Some(id.as_str()) {
            return;
        }
        self.related_for = Some(id.clone());
        self.related_due = Some((id, Instant::now() + related::DEBOUNCE));
    }

    fn start_related(&mut self, id: String) -> bool {
        if self.focused_note_id().as_deref() != Some(id.as_str()) {
            return false;
        }
        if let Some(why) = self.embedder.unavailable_reason() {
            let next = Related::Failed(why);
            let changed = self.related != next;
            self.related = next;
            return changed;
        }
        if !self.embedder.is_resident() {
            if self.embedder.is_loading() {
                // `L` is loading it: look again shortly.
                self.related_due = Some((id, Instant::now() + related::DEBOUNCE));
            }
            let changed = self.related != Related::Idle;
            self.related = Related::Idle;
            return changed;
        }
        let Some(p) = self.details.get(&id) else {
            return false;
        };
        self.related = Related::Loading(id.clone());
        related::spawn(
            &self.rt,
            self.embedder.clone(),
            self.vec.clone(),
            self.code.clone(),
            id,
            crate::store::NoteStore::embed_text(p),
            self.tx.clone(),
        );
        true
    }

    /// `L`: load the embedder so Related can run.
    pub(crate) fn load_embedder(&mut self) {
        if let Some(why) = self.embedder.unavailable_reason() {
            self.last_status = Some(format!("embedder unavailable: {why}"));
            return;
        }
        self.embedder.begin_load();
        self.last_status = Some("loading the embedder for Related ...".into());
        self.related_for = None;
        self.schedule_related();
    }

    /// A Related result arrived.
    pub(crate) fn merge_related(
        &mut self,
        id: String,
        result: Result<(Vec<NoteHit>, Vec<CodeHit>, u128), String>,
    ) {
        if self.focused_note_id().as_deref() != Some(id.as_str()) {
            return;
        }
        self.related = match result {
            Ok((notes, code, ms)) => Related::Ready {
                id,
                notes,
                code,
                ms,
            },
            Err(e) if e.contains("not resident") || e.contains("not loaded") => Related::Idle,
            Err(e) => Related::Failed(e),
        };
    }

    // -- the Links section -----------------------------------------------------------

    /// The selectable rows: backlinks, related notes, related code.
    pub(crate) fn link_rows(&self) -> Vec<LinkRow> {
        let mut out = Vec::new();
        if let Some(d) = &self.detail {
            for b in self
                .backlink_lines
                .get(&d.title.to_lowercase())
                .into_iter()
                .flatten()
            {
                out.push(LinkRow::Back(b.clone()));
            }
        }
        if let Related::Ready { notes, code, .. } = &self.related {
            out.extend(notes.iter().cloned().map(LinkRow::Note));
            out.extend(code.iter().cloned().map(LinkRow::Code));
        }
        out
    }

    /// The section's lines: headers, rows (the cursor's highlighted while
    /// the section is focused), the Related state.
    pub(crate) fn links_lines(&self) -> Vec<(Line<'static>, Option<usize>)> {
        let head = Style::default()
            .fg(Color::LightMagenta)
            .add_modifier(Modifier::BOLD);
        let dim = Style::default().fg(Color::DarkGray);
        let link = Style::default().fg(Color::LightCyan);
        let rows = self.link_rows();
        let mut out: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        let backs: Vec<usize> = (0..rows.len())
            .filter(|i| matches!(rows[*i], LinkRow::Back(_)))
            .collect();
        if !backs.is_empty() {
            out.push((
                Line::from(Span::styled(
                    format!("<- backlinks ({})", backs.len()),
                    head,
                )),
                None,
            ));
        }
        for (i, r) in rows.iter().enumerate() {
            let (spans, header): (Vec<Span<'static>>, Option<Line<'static>>) = match r {
                LinkRow::Back(b) => (
                    vec![
                        Span::raw("  "),
                        Span::styled(b.source_title.clone(), link.underlined()),
                        Span::styled(format!("  L{}: ", b.line), dim),
                        Span::raw(b.text.clone()),
                    ],
                    None,
                ),
                LinkRow::Note(n) => (
                    vec![
                        Span::raw("  "),
                        Span::styled(n.title.clone(), link),
                        Span::styled(format!("  {}", pct(n.score)), dim),
                    ],
                    (i == 0 || !matches!(rows[i - 1], LinkRow::Note(_)))
                        .then(|| Line::from(Span::styled("related notes", head))),
                ),
                LinkRow::Code(c) => (
                    vec![
                        Span::raw("  "),
                        Span::styled(
                            crate::related::code_row(c),
                            Style::default().fg(Color::LightGreen),
                        ),
                        Span::styled(format!("  {}", pct(c.score)), dim),
                    ],
                    (i == 0 || !matches!(rows[i - 1], LinkRow::Code(_)))
                        .then(|| Line::from(Span::styled("related code", head))),
                ),
            };
            if let Some(h) = header {
                out.push((h, None));
            }
            out.push((Line::from(spans), Some(i)));
        }
        let state = match &self.related {
            Related::Ready {
                notes, code, ms, ..
            } if notes.is_empty() && code.is_empty() => {
                Some(format!("related: nothing near ({ms} ms)"))
            }
            Related::Ready { .. } => None,
            Related::None => None,
            Related::Loading(_) => Some("related: ...".into()),
            Related::Idle if self.embedder.is_loading() => {
                Some("related: embedder loading ...".into())
            }
            Related::Idle => Some("related: embedder idle - press L to load".into()),
            Related::Failed(e) => Some(format!("related: {e}")),
        };
        if let Some(s) = state {
            out.push((Line::from(Span::styled(s, dim)), None));
        }
        out
    }

    /// Draw the Links section into `area` (scrolled to the cursor).
    pub(crate) fn render_links(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Links;
        let lines = self.links_lines();
        let cur_line = lines
            .iter()
            .position(|(_, i)| *i == Some(self.links_cursor))
            .unwrap_or(0);
        let h = area.height.saturating_sub(1) as usize;
        let top = if h == 0 {
            0
        } else {
            cur_line.saturating_sub(h.saturating_sub(1))
        };
        let sel = Style::default()
            .fg(Color::Black)
            .bg(Color::LightCyan)
            .add_modifier(Modifier::BOLD);
        let shown: Vec<Line<'static>> = lines
            .into_iter()
            .skip(top)
            .map(|(l, i)| {
                if focused && i == Some(self.links_cursor) {
                    l.style(sel)
                } else {
                    l
                }
            })
            .collect();
        let title = if focused { "links (focused)" } else { "links" };
        let block = Block::default()
            .borders(Borders::TOP)
            .title(title)
            .border_style(crate::border_style(focused));
        frame.render_widget(Paragraph::new(shown).block(block), area);
    }

    /// How many rows the section wants (header row included).
    pub(crate) fn links_height(&self) -> u16 {
        (self.links_lines().len() as u16).saturating_add(1)
    }

    /// Keys while the Links section is focused.
    pub(crate) fn handle_links_key(&mut self, code: KeyCode) {
        let n = self.link_rows().len();
        match code {
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.links_cursor = (self.links_cursor + 1).min(n - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.links_cursor = self.links_cursor.saturating_sub(1);
            }
            KeyCode::Enter => self.open_link_row(),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Esc | KeyCode::Char('b') => {
                self.focus = Pane::List;
            }
            KeyCode::Tab => self.focus = Pane::List,
            KeyCode::Char('L') => self.load_embedder(),
            _ => {}
        }
    }

    /// `Enter` in the Links section: a note opens in the list, code in the
    /// Editor at the line.
    pub(crate) fn open_link_row(&mut self) {
        let rows = self.link_rows();
        let Some(row) = rows.get(self.links_cursor).cloned() else {
            self.last_status = Some("nothing linked here".into());
            return;
        };
        match row {
            LinkRow::Back(b) => {
                self.select_note_id(&b.source_id);
                self.focus = Pane::Detail;
                if let Some(pane) = self.detail_front() {
                    let doc = pane.doc.clone();
                    let _ = pane.view.search(&doc, &b.text);
                }
                self.last_status = Some(format!("-> {} L{}", b.source_title, b.line));
            }
            LinkRow::Note(n) => {
                self.select_note_id(&n.id);
                self.focus = Pane::List;
                self.last_status = Some(format!("-> {}", n.title));
            }
            LinkRow::Code(c) => {
                self.last_status = Some(format!("-> {}:{}", c.label, c.start_line));
                self.pending_action = Some(kludge_tab_api::TabAction::OpenAt {
                    path: c.path,
                    line: Some(c.start_line),
                    col: None,
                });
            }
        }
    }

    // -- following links -------------------------------------------------------------

    /// Put the list cursor on note `id`; whether it was found.
    pub(crate) fn select_note_id(&mut self, id: &str) -> bool {
        match self.notes.iter().position(|n| n.id == id) {
            Some(pos) => {
                self.list_cursor = pos;
                self.refresh_detail();
                true
            }
            None => false,
        }
    }

    /// `f` / `gf`: follow a link - from the detail, the one under the
    /// viewer's cursor; from the list, the first one that resolves.
    pub(crate) fn follow_link(&mut self) {
        let Some(detail) = self.detail.clone() else {
            return;
        };
        let notes: Vec<(String, String)> = self
            .notes
            .iter()
            .map(|n| (n.id.clone(), n.title.clone()))
            .collect();
        if self.focus == Pane::Detail {
            let Some(pane) = self.detail_front() else {
                return;
            };
            let line = pane.doc.line(pane.view.cursor).to_string();
            let col = pane.view.keys.col;
            let Some(inner) = links::link_at(&line, col) else {
                self.last_status = Some("no [[link]] on this line".into());
                return;
            };
            let r = links::resolve(&inner, &notes, self.code.as_deref());
            return self.follow_resolved(&inner, r);
        }
        let all = extract_wiki_links(&detail.body_md);
        if all.is_empty() {
            self.last_status = Some("no [[wiki-links]] in this note".into());
            return;
        }
        let mut first_miss = None;
        for inner in &all {
            let r = links::resolve(inner, &notes, self.code.as_deref());
            if matches!(r, Resolved::Unresolved(_)) {
                first_miss.get_or_insert((inner.clone(), r));
                continue;
            }
            return self.follow_resolved(inner, r);
        }
        if let Some((inner, r)) = first_miss {
            self.follow_resolved(&inner, r);
        }
    }

    fn follow_resolved(&mut self, inner: &str, r: Resolved) {
        match r {
            Resolved::Note { id, heading } => {
                self.select_note_id(&id);
                let title = self
                    .detail
                    .as_ref()
                    .map(|d| d.title.clone())
                    .unwrap_or_default();
                match heading {
                    Some(h) => {
                        self.focus = Pane::Detail;
                        let found = self.detail_front().and_then(|pane| {
                            let doc = pane.doc.clone();
                            pane.view.search(&doc, &h)
                        });
                        self.last_status = Some(match found {
                            Some(_) => format!("-> {title} # {h}"),
                            None => format!("-> {title} (no heading {h})"),
                        });
                    }
                    None => self.last_status = Some(format!("-> {title}")),
                }
            }
            Resolved::Code { path, line } => {
                let parts = links::parse_link(inner);
                self.last_status = Some(match (&parts.anchor, line) {
                    (Some(sym), None) => {
                        format!("-> {} ({sym} not found - at the top)", path.display())
                    }
                    (_, Some(l)) => format!("-> {}:{l}", path.display()),
                    _ => format!("-> {}", path.display()),
                });
                self.pending_action = Some(kludge_tab_api::TabAction::OpenAt {
                    path,
                    line,
                    col: None,
                });
            }
            Resolved::Unresolved(why) => self.last_status = Some(why),
        }
    }

    // -- trash ------------------------------------------------------------------------

    /// `d`: the note under the cursor to the trash.
    pub(crate) fn trash_at_cursor(&mut self) {
        let Some(id) = self.focused_note_id() else {
            return;
        };
        let Some(p) = self.details.get(&id).cloned() else {
            return;
        };
        match self.store.trash(&id, &p, now_secs()) {
            Ok(()) => {
                self.last_status = Some(format!("trashed {} | T: the trash, r restores", p.title));
                self.reload();
                self.after_write();
            }
            Err(e) => self.last_status = Some(format!("trash failed: {e}")),
        }
    }

    /// `T`: the trash list.
    pub(crate) fn open_trash(&mut self) {
        self.mode = Mode::Trash(TrashView {
            entries: self.store.trash_list(),
            cursor: 0,
        });
    }

    pub(crate) fn handle_trash_key(&mut self, code: KeyCode) {
        let Mode::Trash(v) = &mut self.mode else {
            return;
        };
        let n = v.entries.len();
        match code {
            KeyCode::Char('j') | KeyCode::Down if n > 0 => v.cursor = (v.cursor + 1).min(n - 1),
            KeyCode::Char('k') | KeyCode::Up => v.cursor = v.cursor.saturating_sub(1),
            KeyCode::Esc | KeyCode::Char('T') | KeyCode::Char('q') => self.mode = Mode::Browse,
            KeyCode::Char('r') | KeyCode::Enter => {
                let Some(e) = v.entries.get(v.cursor).cloned() else {
                    return;
                };
                match self.store.restore(&e.id) {
                    Ok(p) => {
                        self.mode = Mode::Browse;
                        self.reload();
                        self.select_note_id(&e.id);
                        self.last_status = Some(format!("restored {}", p.title));
                        self.after_write();
                    }
                    Err(err) => self.last_status = Some(format!("restore failed: {err}")),
                }
            }
            KeyCode::Char('x') => {
                if let Some(e) = v.entries.get(v.cursor) {
                    self.mode = Mode::PurgeConfirm(e.id.clone());
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_purge_key(&mut self, code: KeyCode) {
        let Mode::PurgeConfirm(id) = &self.mode else {
            return;
        };
        let id = id.clone();
        if matches!(code, KeyCode::Char('y') | KeyCode::Char('Y')) {
            self.last_status = Some(match self.store.purge(&id) {
                Ok(()) => "purged for good".into(),
                Err(e) => format!("purge failed: {e}"),
            });
        }
        self.open_trash();
    }

    pub(crate) fn render_trash(&self, frame: &mut Frame, area: Rect) {
        let Mode::Trash(v) = &self.mode else { return };
        let popup = crate::centered_rect(70, 70, area);
        kludge_tab_api::overlay::clear(frame, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                "trash ({}) | r restore  x purge  Esc back | purged after {} days",
                v.entries.len(),
                self.notes_cfg.trash_days
            ))
            .border_style(Style::default().fg(Color::LightRed));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        if v.entries.is_empty() {
            frame.render_widget(Paragraph::new("The trash is empty."), inner);
            return;
        }
        let h = inner.height as usize;
        let top = v.cursor.saturating_sub(h.saturating_sub(1));
        let lines: Vec<Line> = v
            .entries
            .iter()
            .enumerate()
            .skip(top)
            .take(h)
            .map(|(i, e)| {
                let text = format!(
                    "{}  | trashed {}",
                    if e.note.title.is_empty() {
                        "(untitled)"
                    } else {
                        &e.note.title
                    },
                    crate::format_relative_ts(e.trashed_at)
                );
                if i == v.cursor {
                    Line::from(Span::styled(
                        text,
                        Style::default().fg(Color::Black).bg(Color::LightCyan),
                    ))
                } else {
                    Line::from(text)
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // -- the graph --------------------------------------------------------------------

    /// `G`: the focused note's neighbourhood.
    pub(crate) fn open_graph(&mut self) {
        let Some(id) = self.focused_note_id() else {
            self.last_status = Some("no note selected".into());
            return;
        };
        let depth = crate::graph::DEFAULT_DEPTH;
        self.mode = Mode::Graph(GraphView {
            rows: self.graph_rows(&id, depth),
            filter: String::new(),
            typing: false,
            cursor: 0,
            root: id,
            depth,
        });
    }

    /// The tree around note `id` to `depth`, code rows through the code
    /// lookup (the index's symbols and `uses` edges).
    fn graph_rows(&self, id: &str, depth: usize) -> Vec<GraphRow> {
        LinkGraph::build(self.details.iter()).tree(id, depth, self.code.as_deref())
    }

    pub(crate) fn handle_graph_key(&mut self, code: KeyCode) {
        let Mode::Graph(g) = &mut self.mode else {
            return;
        };
        if g.typing {
            match code {
                KeyCode::Enter => g.typing = false,
                KeyCode::Esc => {
                    g.typing = false;
                    g.filter.clear();
                }
                KeyCode::Backspace => {
                    g.filter.pop();
                }
                KeyCode::Char(c) => g.filter.push(c),
                _ => {}
            }
            g.cursor = g.cursor.min(g.shown().len().saturating_sub(1));
            return;
        }
        let n = g.shown().len();
        match code {
            KeyCode::Char('j') | KeyCode::Down if n > 0 => g.cursor = (g.cursor + 1).min(n - 1),
            KeyCode::Char('k') | KeyCode::Up => g.cursor = g.cursor.saturating_sub(1),
            KeyCode::Char('/') => g.typing = true,
            KeyCode::Esc | KeyCode::Char('G') | KeyCode::Char('q') => self.mode = Mode::Browse,
            // The depth: the tree is rebuilt around the same note.
            KeyCode::Char(c @ '1'..='3') => {
                let depth = c as usize - '0' as usize;
                let root = g.root.clone();
                let rows = self.graph_rows(&root, depth);
                if let Mode::Graph(g) = &mut self.mode {
                    g.rows = rows;
                    g.depth = depth;
                    g.cursor = g.cursor.min(g.shown().len().saturating_sub(1));
                }
            }
            KeyCode::Enter => {
                let shown = g.shown();
                let row = shown.get(g.cursor).map(|i| g.rows[*i].clone());
                let Some(row) = row else { return };
                self.graph_enter(row);
            }
            _ => {}
        }
    }

    /// `Enter` on a graph row: a note (or hub) is selected in the list,
    /// code opens in the Editor at its line.
    fn graph_enter(&mut self, row: GraphRow) {
        match row.kind {
            RowKind::Note | RowKind::Hub => {
                if let Some(id) = row.id {
                    self.mode = Mode::Browse;
                    self.select_note_id(&id);
                    self.last_status = Some(format!("-> {}", row.title));
                }
            }
            RowKind::Code { node: Some(n), .. } | RowKind::Uses(n) => {
                self.last_status = Some(format!("-> {}:{}", n.abs.display(), n.line));
                self.pending_action = Some(kludge_tab_api::TabAction::OpenAt {
                    path: n.abs,
                    line: Some(n.line),
                    col: None,
                });
            }
            // Not in the index: the workspace walk's answer, if any.
            RowKind::Code { node: None, link } => {
                let notes: Vec<(String, String)> = self
                    .notes
                    .iter()
                    .map(|n| (n.id.clone(), n.title.clone()))
                    .collect();
                let r = links::resolve(&link, &notes, self.code.as_deref());
                self.follow_resolved(&link, r);
            }
            RowKind::Missing => {
                self.last_status = Some(format!("no note titled {}", row.title));
            }
        }
    }

    pub(crate) fn render_graph(&self, frame: &mut Frame, area: Rect) {
        let Mode::Graph(g) = &self.mode else { return };
        let popup = crate::centered_rect(80, 80, area);
        kludge_tab_api::overlay::clear(frame, popup);
        let title = if g.typing || !g.filter.is_empty() {
            format!("graph | /{}", g.filter)
        } else {
            format!(
                "graph | depth {} (1-3) | Enter jump  / filter  Esc back",
                g.depth
            )
        };
        if g.typing {
            let col = 1 + Span::raw(title.as_str()).width();
            kludge_tab_api::place_cursor_at_col(frame, popup, col);
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        let shown = g.shown();
        let h = inner.height as usize;
        let top = g.cursor.saturating_sub(h.saturating_sub(1));
        let lines: Vec<Line> = shown
            .iter()
            .enumerate()
            .skip(top)
            .take(h)
            .map(|(i, r)| {
                let row = &g.rows[*r];
                let style = if i == g.cursor {
                    Style::default().fg(Color::Black).bg(Color::LightCyan)
                } else {
                    match &row.kind {
                        RowKind::Missing | RowKind::Code { node: None, .. } => {
                            Style::default().fg(Color::LightRed)
                        }
                        RowKind::Code { .. } | RowKind::Uses(_) => {
                            Style::default().fg(Color::LightGreen)
                        }
                        RowKind::Hub => Style::default().fg(Color::LightYellow),
                        RowKind::Note => Style::default(),
                    }
                };
                Line::from(Span::styled(row.text(), style))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // -- templates and the daily note -------------------------------------------------

    fn template_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .notes
            .iter()
            .filter(|n| {
                templates::is_template(
                    Some(n.category.as_str()).filter(|c| !c.is_empty()),
                    &self.notes_cfg.templates,
                )
            })
            .map(|n| n.id.clone())
            .collect();
        // The built-in `decision` first, unless the user has their own.
        if self.user_decision_template().is_none() {
            ids.insert(0, templates::BUILTIN_DECISION_ID.to_string());
        }
        ids
    }

    /// The user's own `decision` template (a template titled so).
    fn user_decision_template(&self) -> Option<&NotePayload> {
        self.notes
            .iter()
            .find(|n| {
                n.title.eq_ignore_ascii_case(templates::DECISION_TITLE)
                    && templates::is_template(
                        Some(n.category.as_str()).filter(|c| !c.is_empty()),
                        &self.notes_cfg.templates,
                    )
            })
            .and_then(|n| self.details.get(&n.id))
    }

    /// The editor on a new decision note about `repo:path#symbol` (all
    /// three may be empty: `n` -> `decision`): the user's `decision`
    /// template or the built-in, `{{links}}` the code link, tags `decision`
    /// and `repo:<repo>`, `[notes] decisions_category`; the cursor under
    /// `## Context`.
    pub(crate) fn start_decision(&mut self, repo: &str, path: &str, symbol: &str) {
        let (tpl, extra) = match self.user_decision_template() {
            Some(t) => (t.body_md.clone(), t.tags.clone()),
            None => (templates::DECISION_TEMPLATE.to_string(), Vec::new()),
        };
        let links: Vec<String> = if path.is_empty() {
            Vec::new()
        } else {
            vec![kludge_tab_api::code_links::link_text(repo, path, symbol)]
        };
        let subject = if symbol.is_empty() {
            path.rsplit('/').next().unwrap_or(path)
        } else {
            symbol
        };
        let title = templates::decision_title(subject);
        let now = chrono::Local::now();
        let body = templates::expand_with_links(&tpl, &title, &links, &now);
        let tags = templates::decision_tags(&extra, repo);
        let cat = self.notes_cfg.decisions_category.clone();
        let text = compose_note_text(
            &title,
            &body,
            &tags,
            false,
            Some(cat.as_str()).filter(|c| !c.is_empty()),
        );
        let context_row = text
            .lines()
            .position(|l| l.trim() == "## Context")
            .map(|r| r + 1);
        self.open_new_editor(text);
        if let (Some(row), Mode::Editing(state)) = (context_row, &mut self.mode) {
            let last = state.buffer.editor.lines.len().saturating_sub(1);
            state.buffer.editor.cursor = edtui::Index2::new(row.min(last), 0);
        }
        self.last_status = Some(format!("new decision: {title} - :wq saves"));
    }

    /// [`Tab::open_target`]'s Notes half: `new:decision:..` starts a
    /// decision note, `note:<id>:<line>` shows that note at that line.
    pub(crate) fn open_notes_target(&mut self, target: &str) {
        use kludge_tab_api::code_links::{parse_decision_target, parse_note_target};
        if let Some((repo, path, symbol)) = parse_decision_target(target) {
            if matches!(self.mode, Mode::Editing(_)) {
                self.last_status =
                    Some("finish the note being edited first (:wq / :q), then again".into());
                return;
            }
            self.mode = Mode::Browse;
            self.start_decision(&repo, &path, &symbol);
            return;
        }
        if let Some((id, line)) = parse_note_target(target) {
            if matches!(self.mode, Mode::Editing(_)) {
                self.last_status = Some("finish the note being edited first (:wq / :q)".into());
                return;
            }
            self.mode = Mode::Browse;
            if !self.select_note_id(&id) {
                // A note made since the last reload (another session).
                self.reload();
                if !self.select_note_id(&id) {
                    self.last_status = Some(format!("no note {id}"));
                    return;
                }
            }
            self.focus = Pane::Detail;
            let text = self
                .detail
                .as_ref()
                .and_then(|d| d.body_md.lines().nth(line.saturating_sub(1) as usize))
                .map(|l| l.trim().to_string())
                .unwrap_or_default();
            let title = self
                .detail
                .as_ref()
                .map(|d| d.title.clone())
                .unwrap_or_default();
            if !text.is_empty()
                && let Some(pane) = self.detail_front()
            {
                let doc = pane.doc.clone();
                let _ = pane.view.search(&doc, &text);
            }
            self.last_status = Some(format!("-> {title} L{line}"));
        }
    }

    /// The repo hub notes from the index's `kg/repos` (`force`: even when
    /// none is newer than its note - a decision note changed), on a
    /// thread: it embeds. The result lands in `poll` (`Msg::Hubs`).
    pub(crate) fn refresh_hubs(&mut self, force: bool) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let store = self.store.clone();
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new()
            .name("kludge-notes-hubs".into())
            .spawn(move || {
                let hubs = index.hubs();
                if hubs.is_empty() || !(force || crate::hubs::any_stale(&store, &hubs)) {
                    return;
                }
                let n = crate::hubs::materialise(&store, &hubs);
                if n > 0 {
                    let _ = tx.send(Msg::Hubs(n));
                }
            });
    }

    /// `n`: a blank note, or a template picker when there are templates.
    pub(crate) fn start_new_or_pick(&mut self) {
        let ids = self.template_ids();
        if ids.is_empty() {
            self.start_new();
        } else {
            self.mode = Mode::TemplatePick(TemplatePick { ids, cursor: 0 });
        }
    }

    pub(crate) fn handle_template_key(&mut self, code: KeyCode) {
        let Mode::TemplatePick(t) = &mut self.mode else {
            return;
        };
        let n = t.ids.len() + 1;
        match code {
            KeyCode::Char('j') | KeyCode::Down => t.cursor = (t.cursor + 1).min(n - 1),
            KeyCode::Char('k') | KeyCode::Up => t.cursor = t.cursor.saturating_sub(1),
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => {
                let pick = t.cursor.checked_sub(1).and_then(|i| t.ids.get(i).cloned());
                self.mode = Mode::Browse;
                let decision = |tab: &Self, id: &str| {
                    id == templates::BUILTIN_DECISION_ID
                        || tab.details.get(id).is_some_and(|p| {
                            p.title.eq_ignore_ascii_case(templates::DECISION_TITLE)
                        })
                };
                match pick {
                    None => self.start_new(),
                    Some(id) if decision(self, &id) => self.start_decision("", "", ""),
                    Some(id) => self.start_from_template(&id),
                }
            }
            _ => {}
        }
    }

    /// Open the editor on a new note made from template `id`.
    pub(crate) fn start_from_template(&mut self, id: &str) {
        let Some(t) = self.details.get(id).cloned() else {
            return self.start_new();
        };
        let now = chrono::Local::now();
        let title = templates::new_title(&t.title, &now);
        let body = templates::expand(&t.body_md, &title, &now);
        let text = compose_note_text(&title, &body, &t.tags, false, None);
        self.open_new_editor(text);
        self.last_status = Some(format!("new note from template {}", t.title));
    }

    pub(crate) fn render_template_pick(&self, frame: &mut Frame, area: Rect) {
        let Mode::TemplatePick(t) = &self.mode else {
            return;
        };
        let popup = crate::centered_rect(50, 50, area);
        kludge_tab_api::overlay::clear(frame, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title("new note from | Enter pick  Esc cancel")
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        let mut names = vec!["(blank)".to_string()];
        names.extend(t.ids.iter().map(|id| {
            if id == templates::BUILTIN_DECISION_ID {
                return "decision (built-in)".to_string();
            }
            self.details
                .get(id)
                .map(|p| p.title.clone())
                .unwrap_or_default()
        }));
        let lines: Vec<Line> = names
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                if i == t.cursor {
                    Line::from(Span::styled(
                        n,
                        Style::default().fg(Color::Black).bg(Color::LightCyan),
                    ))
                } else {
                    Line::from(n)
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// `<leader> d`: today's note (`Daily/YYYY-MM-DD`) in the editor - the
    /// existing one, or a new one from the `daily` template.
    pub(crate) fn open_daily(&mut self) {
        let now = chrono::Local::now();
        let title = templates::daily_title(&now);
        let existing = self.notes.iter().find(|n| {
            n.title == title && n.category.eq_ignore_ascii_case(templates::DAILY_CATEGORY)
        });
        if let Some(n) = existing {
            let id = n.id.clone();
            self.select_note_id(&id);
            self.start_edit();
            self.last_status = Some(format!("today: {title}"));
            return;
        }
        let tpl = self.notes.iter().find(|n| {
            n.title.eq_ignore_ascii_case(templates::DAILY_TEMPLATE)
                && templates::is_template(
                    Some(n.category.as_str()).filter(|c| !c.is_empty()),
                    &self.notes_cfg.templates,
                )
        });
        let (body, tags) = match tpl.and_then(|n| self.details.get(&n.id)) {
            Some(t) => (templates::expand(&t.body_md, &title, &now), t.tags.clone()),
            None => (String::new(), Vec::new()),
        };
        let from = if tpl.is_some() {
            ", from the daily template"
        } else {
            ""
        };
        let text = compose_note_text(&title, &body, &tags, false, Some(templates::DAILY_CATEGORY));
        self.open_new_editor(text);
        self.last_status = Some(format!("today: {title} (new{from}) - :wq saves"));
    }

    // -- import -----------------------------------------------------------------------

    /// `I` + `Enter`: import a folder on a thread (category from the
    /// folder path); the report lands in `poll`.
    pub(crate) fn start_import(&mut self, path: &str) {
        let p = expand_tilde(path.trim());
        if p.as_os_str().is_empty() {
            self.last_status = Some("import: needs a folder path".into());
            return;
        }
        let p = if p.is_relative() {
            self.session.as_ref().map(|s| s.cwd().join(&p)).unwrap_or(p)
        } else {
            p
        };
        let store = self.store.clone();
        let tx = self.tx.clone();
        self.last_status = Some(format!("importing {} ...", p.display()));
        let _ = std::thread::Builder::new()
            .name("kludge-notes-import".into())
            .spawn(move || {
                let opts = ImportOptions {
                    category_from_path: true,
                    dry_run: false,
                };
                let _ = tx.send(Msg::Imported(import_dir(&store, &p, &opts)));
            });
    }

    pub(crate) fn merge_import(&mut self, r: Result<ImportReport, String>) {
        match r {
            Ok(rep) => {
                self.last_status = Some(rep.summary());
                self.reload();
                self.after_write();
            }
            Err(e) => self.last_status = Some(format!("import failed: {e}")),
        }
    }

    pub(crate) fn handle_import_prompt_key(&mut self, code: KeyCode) {
        let Mode::ImportPrompt(buf) = &mut self.mode else {
            return;
        };
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => {
                let path = std::mem::take(buf);
                self.mode = Mode::Browse;
                self.start_import(&path);
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
    }

    // -- the `[[` autocomplete --------------------------------------------------------

    /// After a key in the editor: open, narrow or close the `[[` popup.
    pub(crate) fn update_autocomplete(&mut self) {
        let titles: Vec<String> = self.notes.iter().map(|n| n.title.clone()).collect();
        let files = self.code.as_ref().map(|c| c.files()).unwrap_or_default();
        let Mode::Editing(state) = &mut self.mode else {
            self.complete = None;
            return;
        };
        let b = &state.buffer;
        if !matches!(b.editor.mode, edtui::EditorMode::Insert) {
            self.complete = None;
            return;
        }
        let (row, col) = (b.editor.cursor.row, b.editor.cursor.col);
        let text = b.text();
        let line = text.lines().nth(row).unwrap_or("");
        let Some((_, query)) = links::open_link_prefix(line, col) else {
            self.complete = None;
            return;
        };
        let items = match query.split_once('#') {
            // `[[file#`: the file's symbols from the index.
            Some((target, sym_q)) => {
                let parts = links::parse_link(target);
                if links::looks_like_file(&parts.path) {
                    let syms = self
                        .code
                        .as_ref()
                        .map(|c| c.file_symbols(parts.repo.as_deref(), &parts.path))
                        .unwrap_or_default();
                    links::complete_symbols(target, sym_q, &syms, 10)
                } else {
                    Vec::new()
                }
            }
            None => links::complete(&query, &titles, &files, 10),
        };
        if items.is_empty() {
            self.complete = None;
            return;
        }
        let selected = match &self.complete {
            Some(c) if c.items == items => c.selected,
            _ => 0,
        };
        self.complete = Some(Autocomplete {
            query,
            items,
            selected,
        });
    }

    /// A key while the popup is open: `Down` / `Tab` and `Up` / `S-Tab`
    /// move, `Enter` completes, `Esc` closes it. Whether it took the key.
    pub(crate) fn autocomplete_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let Some(c) = self.complete.as_mut() else {
            return false;
        };
        let n = c.items.len().max(1);
        match k.code {
            KeyCode::Down | KeyCode::Tab => c.selected = (c.selected + 1) % n,
            KeyCode::Up | KeyCode::BackTab => c.selected = (c.selected + n - 1) % n,
            KeyCode::Esc => self.complete = None,
            KeyCode::Enter => {
                let c = self.complete.take().expect("open");
                let pick = c.items[c.selected.min(c.items.len() - 1)].clone();
                if let Mode::Editing(state) = &mut self.mode {
                    // Replace the typed query with the pick and close the
                    // link (stepping over a `]]` already there, e.g. one
                    // auto-paired), cursor after it, still in insert mode.
                    // Not undoable on its own (`set_text_edited`).
                    let b = &mut state.buffer;
                    let (row, col) = (b.editor.cursor.row, b.editor.cursor.col);
                    let mut lines: Vec<String> = b.text().split('\n').map(String::from).collect();
                    if let Some(line) = lines.get_mut(row) {
                        let chars: Vec<char> = line.chars().collect();
                        let col = col.min(chars.len());
                        let start = col.saturating_sub(c.query.chars().count());
                        let after: String = chars[col..].iter().collect();
                        let close = if after.starts_with("]]") { "" } else { "]]" };
                        let head: String = chars[..start].iter().collect();
                        *line = format!("{head}{pick}{close}{after}");
                        let new_col = start + pick.chars().count() + 2;
                        b.set_text_edited(&lines.join("\n"));
                        b.editor.cursor = edtui::Index2::new(row, new_col);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// The popup, over the bottom of the editor.
    pub(crate) fn render_autocomplete(&self, frame: &mut Frame, popup: Rect) {
        let Some(c) = &self.complete else { return };
        let h = (c.items.len() as u16 + 2).min(popup.height.saturating_sub(2));
        if h < 3 {
            return;
        }
        let w = popup.width.saturating_sub(4).min(60);
        let r = Rect {
            x: popup.x + 2,
            y: popup.y + popup.height.saturating_sub(h + 1),
            width: w,
            height: h,
        };
        kludge_tab_api::overlay::clear(frame, r);
        let lines: Vec<Line> = c
            .items
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if i == c.selected {
                    Line::from(Span::styled(
                        s.clone(),
                        Style::default().fg(Color::Black).bg(Color::LightCyan),
                    ))
                } else {
                    Line::from(s.clone())
                }
            })
            .collect();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                "[[{} | Enter complete  Tab next  Esc close",
                c.query
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        frame.render_widget(Paragraph::new(lines).block(block), r);
    }

    /// Set the code lookup (tests: a fake index).
    #[doc(hidden)]
    pub fn set_code_lookup(&mut self, code: Arc<dyn links::CodeLookup>) {
        self.code = Some(code);
    }
}
