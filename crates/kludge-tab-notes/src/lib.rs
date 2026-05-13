//! The Notes tab — markdown notes persisted as rows in a LanceDB
//! vector table, vector-searchable via the same embedding pipeline
//! as the coder index. Addon crate gated by the `tab-notes` feature
//! on `kludge-core`.
//!
//! v1 covers list / view / create / edit / delete plus substring
//! filter and vector search. Images are intentionally out of scope —
//! storing inline-binary attachments in Lance is a v2 decision that
//! belongs in the polish phase after the text-only flow is in your
//! hands.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{Event, KeyCode, KeyEventKind};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use kludge_agents::embeddings::EmbeddingClient;
use kludge_buffer::{Buffer, EditOutcome};
use kludge_storage::{KvStore, VectorRow, VectorStore};
use kludge_tab_api::{Attachment, ChatContext, HelpSection, Tab, TabAction};

const NOTES_TABLE: &str = "notes/items";

/// On-disk shape of the JSON payload column for one note row.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct NotePayload {
    title: String,
    body_md: String,
    #[serde(default)]
    tags: Vec<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Clone, Debug)]
struct NoteSummary {
    id: String,
    title: String,
    updated_at: i64,
    snippet: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    List,
    Detail,
}

enum Mode {
    Browse,
    Editing(EditState),
    Filter(String),
    Search(SearchState),
    DeleteConfirm(String),
}

struct EditState {
    /// Note id; `None` for a brand-new note.
    note_id: Option<String>,
    buffer: Buffer,
    /// Path the buffer is writing to. Cleaned up on save/discard.
    body_file: PathBuf,
}

struct SearchState {
    /// Current query string (line-edit prompt).
    query: String,
    /// Last completed query's results.
    hits: Vec<NoteSummary>,
    /// Cursor into `hits`.
    cursor: usize,
    in_flight: bool,
}

pub struct NotesTab {
    /// Reserved for v2 image-attachment storage in a sibling KV
    /// table. Wired through `new()` so app construction doesn't have
    /// to change when v2 lands.
    #[allow(dead_code)]
    kv: Arc<dyn KvStore>,
    vec: Arc<dyn VectorStore>,
    embedder: Arc<EmbeddingClient>,
    rt: Handle,

    notes: Vec<NoteSummary>,
    list_cursor: usize,
    focus: Pane,
    detail: Option<NotePayload>,

    mode: Mode,
    last_status: Option<String>,

    /// Channel for async results (vector search hits, save completion).
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,

    pending_action: Option<TabAction>,
}

enum Msg {
    SearchResults { query: String, hits: Vec<NoteSummary> },
    /// Sent by future async paths (image upload, big-body save) when
    /// the store has been mutated and the list pane needs to refresh.
    #[allow(dead_code)]
    Reload,
    /// Surface an async task's user-facing status string. Reserved
    /// for v2 (image-attachment upload, etc.).
    #[allow(dead_code)]
    Status(String),
}

impl NotesTab {
    pub fn new(
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn VectorStore>,
        embedder: Arc<EmbeddingClient>,
        rt: Handle,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut tab = Self {
            kv,
            vec,
            embedder,
            rt,
            notes: Vec::new(),
            list_cursor: 0,
            focus: Pane::List,
            detail: None,
            mode: Mode::Browse,
            last_status: None,
            tx,
            rx,
            pending_action: None,
        };
        tab.reload();
        tab
    }

    fn reload(&mut self) {
        let raw = self.vec.list(NOTES_TABLE, 1024).unwrap_or_default();
        let mut notes: Vec<NoteSummary> = raw
            .into_iter()
            .filter_map(|(id, payload)| {
                let p: NotePayload = serde_json::from_value(payload).ok()?;
                let snippet = first_nonempty_line(&p.body_md);
                Some(NoteSummary {
                    id,
                    title: p.title,
                    updated_at: p.updated_at,
                    snippet,
                })
            })
            .collect();
        // Most-recent first.
        notes.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        self.notes = notes;
        if self.list_cursor >= self.notes.len() {
            self.list_cursor = self.notes.len().saturating_sub(1);
        }
        self.refresh_detail();
    }

    fn refresh_detail(&mut self) {
        let Some(summary) = self.notes.get(self.list_cursor) else {
            self.detail = None;
            return;
        };
        // Pull the full row by re-listing — payloads come back with
        // every list() call. Cheaper than search-by-id since the list
        // is bounded to 1024 anyway.
        let id = summary.id.clone();
        let raw = self.vec.list(NOTES_TABLE, 1024).unwrap_or_default();
        self.detail = raw
            .into_iter()
            .find(|(rid, _)| rid == &id)
            .and_then(|(_, payload)| serde_json::from_value::<NotePayload>(payload).ok());
    }

    fn drain_async(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::SearchResults { query, hits } => {
                    if let Mode::Search(s) = &mut self.mode {
                        if s.query == query {
                            s.hits = hits;
                            s.cursor = 0;
                            s.in_flight = false;
                        }
                    }
                }
                Msg::Reload => self.reload(),
                Msg::Status(s) => self.last_status = Some(s),
            }
        }
    }

    // -- actions -----------------------------------------------------

    fn start_new(&mut self) {
        let body_file = match notes_workdir().map(|d| d.join("new-note.md")) {
            Some(p) => p,
            None => {
                self.last_status = Some("no work dir for notes".into());
                return;
            }
        };
        let template = "# Untitled\n\n";
        if let Err(e) = std::fs::write(&body_file, template) {
            self.last_status = Some(format!("write template: {e}"));
            return;
        }
        match Buffer::open_plain(body_file.clone()) {
            Ok(buffer) => {
                self.mode = Mode::Editing(EditState {
                    note_id: None,
                    buffer,
                    body_file,
                });
            }
            Err(e) => {
                self.last_status = Some(format!("open editor: {e}"));
            }
        }
    }

    fn start_edit(&mut self) {
        let Some(summary) = self.notes.get(self.list_cursor).cloned() else {
            return;
        };
        let Some(detail) = self.detail.clone() else {
            return;
        };
        let body_file = match notes_workdir().map(|d| d.join(format!("edit-{}.md", summary.id))) {
            Some(p) => p,
            None => {
                self.last_status = Some("no work dir for notes".into());
                return;
            }
        };
        let composed = compose_note_text(&detail.title, &detail.body_md);
        if let Err(e) = std::fs::write(&body_file, &composed) {
            self.last_status = Some(format!("write template: {e}"));
            return;
        }
        match Buffer::open_plain(body_file.clone()) {
            Ok(buffer) => {
                self.mode = Mode::Editing(EditState {
                    note_id: Some(summary.id),
                    buffer,
                    body_file,
                });
            }
            Err(e) => {
                self.last_status = Some(format!("open editor: {e}"));
            }
        }
    }

    fn finalize_edit(&mut self, state: EditState, force_discard: bool) {
        let path = state.body_file.clone();
        if force_discard {
            let _ = std::fs::remove_file(&path);
            self.last_status = Some("note: discarded".into());
            return;
        }
        let raw = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        let (title, body) = split_title_and_body(&raw);
        if title.trim().is_empty() && body.trim().is_empty() {
            self.last_status = Some("note: empty, not saved".into());
            return;
        }
        let now = now_secs();
        let (id, created_at) = match state.note_id.as_deref() {
            Some(existing) => {
                let created = self
                    .detail
                    .as_ref()
                    .map(|d| d.created_at)
                    .unwrap_or(now);
                (existing.to_string(), created)
            }
            None => (new_note_id(&title, now), now),
        };
        let payload = NotePayload {
            title: title.clone(),
            body_md: body.clone(),
            tags: Vec::new(),
            created_at,
            updated_at: now,
        };
        let embed_input = format!("{title}\n{body}");
        let embed = match self
            .rt
            .block_on(async { self.embedder.embed(&embed_input).await })
        {
            Ok(v) => v,
            Err(e) => {
                self.last_status = Some(format!("embed failed: {e}"));
                return;
            }
        };
        let payload_json = match serde_json::to_value(&payload) {
            Ok(v) => v,
            Err(e) => {
                self.last_status = Some(format!("serialize: {e}"));
                return;
            }
        };
        let row = VectorRow {
            id: id.clone(),
            embedding: embed,
            payload: payload_json,
        };
        if let Err(e) = self.vec.upsert(NOTES_TABLE, &[row]) {
            self.last_status = Some(format!("save failed: {e}"));
            return;
        }
        self.last_status = Some(format!("note saved: {title}"));
        self.reload();
        // Move cursor to the just-saved note so it's selected.
        if let Some(pos) = self.notes.iter().position(|n| n.id == id) {
            self.list_cursor = pos;
            self.refresh_detail();
        }
    }

    fn confirm_delete(&mut self, id: String) {
        if let Err(e) = self.vec.delete(NOTES_TABLE, &[id.clone()]) {
            self.last_status = Some(format!("delete failed: {e}"));
            return;
        }
        self.last_status = Some("note deleted".into());
        self.reload();
    }

    fn start_search(&mut self) {
        self.mode = Mode::Search(SearchState {
            query: String::new(),
            hits: Vec::new(),
            cursor: 0,
            in_flight: false,
        });
        self.focus = Pane::List;
    }

    fn submit_search(&mut self) {
        let Mode::Search(s) = &mut self.mode else { return };
        if s.query.trim().is_empty() {
            return;
        }
        s.in_flight = true;
        let query = s.query.clone();
        let tx = self.tx.clone();
        let embedder = self.embedder.clone();
        let vec = self.vec.clone();
        self.rt.spawn(async move {
            let q = match embedder.embed(&query).await {
                Ok(v) => v,
                Err(_) => {
                    let _ = tx.send(Msg::SearchResults {
                        query,
                        hits: Vec::new(),
                    });
                    return;
                }
            };
            let hits = vec.search(NOTES_TABLE, &q, 25).unwrap_or_default();
            let summaries: Vec<NoteSummary> = hits
                .into_iter()
                .filter_map(|h| {
                    let p: NotePayload = serde_json::from_value(h.payload).ok()?;
                    Some(NoteSummary {
                        id: h.id,
                        title: p.title,
                        updated_at: p.updated_at,
                        snippet: first_nonempty_line(&p.body_md),
                    })
                })
                .collect();
            let _ = tx.send(Msg::SearchResults {
                query,
                hits: summaries,
            });
        });
    }

    // -- key handling ------------------------------------------------

    fn handle_browse_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char('g') | KeyCode::Home => {
                self.list_cursor = 0;
                self.refresh_detail();
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.list_cursor = self.notes.len().saturating_sub(1);
                self.refresh_detail();
            }
            KeyCode::Char('h') | KeyCode::Left => self.focus = Pane::List,
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => self.focus = Pane::Detail,
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Pane::List => Pane::Detail,
                    Pane::Detail => Pane::List,
                };
            }
            KeyCode::Char('n') => self.start_new(),
            KeyCode::Char('e') => self.start_edit(),
            KeyCode::Char('d') => {
                if let Some(s) = self.notes.get(self.list_cursor) {
                    self.mode = Mode::DeleteConfirm(s.id.clone());
                }
            }
            KeyCode::Char('R') => self.reload(),
            KeyCode::Char('/') => self.mode = Mode::Filter(String::new()),
            // `\` would collide with the global chat-toggle shortcut
            // (app.rs::cycle_chat_state) since Notes browse mode
            // doesn't capture input. `s` for "search" is unused
            // globally.
            KeyCode::Char('s') => self.start_search(),
            _ => {}
        }
    }

    fn move_cursor(&mut self, delta: i32) {
        let len = self.notes.len();
        if len == 0 {
            return;
        }
        let new = (self.list_cursor as i32 + delta).rem_euclid(len as i32) as usize;
        self.list_cursor = new;
        self.refresh_detail();
    }

    fn handle_filter_key(&mut self, code: KeyCode) {
        let Mode::Filter(buf) = &mut self.mode else { return };
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => self.mode = Mode::Browse,
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
    }

    fn handle_search_key(&mut self, code: KeyCode) {
        let Mode::Search(s) = &mut self.mode else { return };
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => self.submit_search(),
            KeyCode::Backspace => {
                s.query.pop();
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if !s.hits.is_empty() {
                    s.cursor = (s.cursor + 1).min(s.hits.len() - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                s.cursor = s.cursor.saturating_sub(1);
            }
            KeyCode::Char(c) => s.query.push(c),
            _ => {}
        }
    }

    fn handle_confirm_key(&mut self, code: KeyCode) {
        let id = if let Mode::DeleteConfirm(id) = &self.mode {
            id.clone()
        } else {
            return;
        };
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.confirm_delete(id);
                self.mode = Mode::Browse;
            }
            _ => self.mode = Mode::Browse,
        }
    }

    // -- rendering ---------------------------------------------------

    fn visible_notes(&self) -> Vec<&NoteSummary> {
        let filter = if let Mode::Filter(s) = &self.mode {
            Some(s.to_lowercase())
        } else {
            None
        };
        // In vector-search mode, the right pane shows hits instead of
        // the local list. Detail still reads from `self.detail` (the
        // browse cursor's note) — kept simple for v1.
        if let Mode::Search(s) = &self.mode {
            return s.hits.iter().collect();
        }
        self.notes
            .iter()
            .filter(|n| match filter.as_deref() {
                Some(f) => n.title.to_lowercase().contains(f),
                None => true,
            })
            .collect()
    }

    fn render_list(&self, frame: &mut Frame, area: Rect) {
        let title = match &self.mode {
            Mode::Filter(s) => format!("Notes · /{s}"),
            Mode::Search(s) => {
                if s.in_flight {
                    format!("Notes · search {} (…)", s.query)
                } else {
                    format!("Notes · search {} ({} hits)", s.query, s.hits.len())
                }
            }
            _ => format!("Notes ({})", self.notes.len()),
        };
        let focused = matches!(self.focus, Pane::List);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style(focused));
        let items: Vec<ListItem> = self
            .visible_notes()
            .into_iter()
            .map(|n| {
                let title = if n.title.is_empty() {
                    "(untitled)".to_string()
                } else {
                    n.title.clone()
                };
                let dim = Style::default().fg(Color::DarkGray);
                ListItem::new(Line::from(vec![
                    Span::raw(title),
                    Span::raw(" "),
                    Span::styled(format!("· {}", format_relative_ts(n.updated_at)), dim),
                ]))
            })
            .collect();
        let mut state = ListState::default();
        let cursor = match &self.mode {
            Mode::Search(s) => s.cursor,
            _ => self.list_cursor,
        };
        state.select(Some(cursor.min(items.len().saturating_sub(1))));
        let list = List::new(items)
            .block(block)
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD),
            );
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_detail(&self, frame: &mut Frame, area: Rect) {
        let focused = matches!(self.focus, Pane::Detail);
        let (title, body) = match (&self.mode, self.detail.as_ref()) {
            (Mode::Search(s), _) if !s.hits.is_empty() => {
                let h = &s.hits[s.cursor.min(s.hits.len() - 1)];
                (h.title.clone(), h.snippet.clone())
            }
            (_, Some(d)) => (d.title.clone(), d.body_md.clone()),
            _ => return self.render_empty_detail(frame, area, focused),
        };
        let display_title = if title.is_empty() {
            "(untitled)".to_string()
        } else {
            title
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(display_title)
            .border_style(border_style(focused));
        let p = Paragraph::new(body)
            .block(block)
            .wrap(Wrap { trim: false });
        frame.render_widget(p, area);
    }

    fn render_empty_detail(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title("Notes")
            .border_style(border_style(focused));
        let body = if self.notes.is_empty() {
            "No notes yet — press n to create one."
        } else {
            "Select a note on the left."
        };
        let p = Paragraph::new(body).block(block).wrap(Wrap { trim: false });
        frame.render_widget(p, area);
    }
}

impl Tab for NotesTab {
    fn name(&self) -> &str {
        "Notes"
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.drain_async();
        // If we're editing, the inline buffer takes over the whole tab
        // body (modal). Restore the list/detail split when it closes.
        let edit_active = matches!(self.mode, Mode::Editing(_));
        if edit_active {
            // Use a centered popup with most of the area.
            let popup = centered_rect(80, 80, area);
            frame.render_widget(Clear, popup);
            if let Mode::Editing(state) = &mut self.mode {
                state.buffer.render(frame, popup);
            }
            return;
        }
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(35), Constraint::Min(20)])
            .split(area);
        self.render_list(frame, cols[0]);
        self.render_detail(frame, cols[1]);

        // Filter prompt overlay (one line, anchored to bottom of list pane).
        if let Mode::Filter(s) = &self.mode {
            let h = cols[0].height.saturating_sub(2);
            if h > 0 {
                let prompt_rect = Rect {
                    x: cols[0].x + 1,
                    y: cols[0].y + cols[0].height.saturating_sub(2),
                    width: cols[0].width.saturating_sub(2),
                    height: 1,
                };
                let p = Paragraph::new(Line::from(vec![
                    Span::styled(
                        " filter> ",
                        Style::default().bg(Color::DarkGray).fg(Color::White),
                    ),
                    Span::raw(s.clone()),
                ]));
                frame.render_widget(Clear, prompt_rect);
                frame.render_widget(p, prompt_rect);
            }
        }
        if let Mode::Search(s) = &self.mode {
            let prompt_rect = Rect {
                x: cols[0].x + 1,
                y: cols[0].y + cols[0].height.saturating_sub(2),
                width: cols[0].width.saturating_sub(2),
                height: 1,
            };
            let p = Paragraph::new(Line::from(vec![
                Span::styled(
                    " vector> ",
                    Style::default().bg(Color::LightMagenta).fg(Color::Black),
                ),
                Span::raw(s.query.clone()),
            ]));
            frame.render_widget(Clear, prompt_rect);
            frame.render_widget(p, prompt_rect);
        }
        if let Mode::DeleteConfirm(_) = &self.mode {
            let popup = centered_rect(50, 12, area);
            frame.render_widget(Clear, popup);
            let block = Block::default()
                .borders(Borders::ALL)
                .title("delete note?")
                .border_style(Style::default().fg(Color::LightRed));
            let inner = block.inner(popup);
            frame.render_widget(block, popup);
            let p = Paragraph::new("press y to confirm, any other key to cancel")
                .wrap(Wrap { trim: true });
            frame.render_widget(p, inner);
        }
    }

    fn handle_event(&mut self, event: &Event) {
        // Editing mode: the Buffer takes every key.
        if let Mode::Editing(state) = &mut self.mode {
            let outcome = state.buffer.handle_event(event);
            match outcome {
                EditOutcome::Continue => return,
                EditOutcome::Command(cmd) => {
                    state
                        .buffer
                        .set_status_info(&format!("unrecognised: {cmd}"));
                    return;
                }
                EditOutcome::QuitAndRun(action) => {
                    self.pending_action = Some(action);
                    return;
                }
                EditOutcome::Quit { force } => {
                    let state = match std::mem::replace(&mut self.mode, Mode::Browse) {
                        Mode::Editing(s) => s,
                        _ => return,
                    };
                    self.finalize_edit(state, force);
                    return;
                }
            }
        }
        let Event::Key(k) = event else { return };
        if k.kind != KeyEventKind::Press {
            return;
        }
        match &self.mode {
            Mode::Browse => self.handle_browse_key(k.code),
            Mode::Filter(_) => self.handle_filter_key(k.code),
            Mode::Search(_) => self.handle_search_key(k.code),
            Mode::DeleteConfirm(_) => self.handle_confirm_key(k.code),
            Mode::Editing(_) => unreachable!(),
        }
    }

    fn captures_input(&self) -> bool {
        // Browse-mode key handling is keyed off plain chars (`n`, `e`,
        // `/`, `\`, `d`) — all of which collide with the global
        // shortcuts (`i` to focus chat, `1`..`9` to switch tabs, etc.)
        // are *not* in our set, so browse mode does NOT capture. Once
        // the user enters any modal (edit / filter / search / delete
        // confirm) we capture everything until they exit.
        !matches!(self.mode, Mode::Browse)
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.mode {
            Mode::Editing(_) => vec![
                (":wq", "save & close"),
                (":q!", "discard"),
            ],
            Mode::Filter(_) => vec![("Esc", "cancel"), ("Enter", "keep filter")],
            Mode::Search(_) => vec![
                ("Enter", "run search"),
                ("Esc", "cancel"),
            ],
            _ => vec![
                ("n", "new"),
                ("e", "edit"),
                ("d", "delete"),
                ("/", "filter"),
                ("s", "vector search"),
            ],
        }
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Notes tab — browse",
                bindings: vec![
                    ("j/k", "Move cursor"),
                    ("h/l", "Focus list / detail"),
                    ("g/G", "Top / bottom"),
                    ("n", "New note"),
                    ("e", "Edit selected"),
                    ("d", "Delete (y to confirm)"),
                    ("R", "Reload from store"),
                    ("/", "Substring filter on title"),
                    ("s", "Vector search prompt"),
                ],
            },
            HelpSection {
                title: "Notes tab — edit",
                bindings: vec![
                    ("vim motions", "edtui inside the popup"),
                    (":wq", "Save and close"),
                    (":q!", "Discard"),
                ],
            },
        ]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let summary = match &self.mode {
            Mode::Search(s) => format!(
                "notes tab · vector search '{}' · {} hits",
                s.query,
                s.hits.len()
            ),
            _ => format!("notes tab · {} note(s)", self.notes.len()),
        };
        let mut attachments: Vec<Attachment> = Vec::new();
        if let Some(d) = &self.detail {
            attachments.push(Attachment::Text {
                label: format!("note: {}", d.title),
                body: d.body_md.clone(),
            });
        }
        Some(ChatContext {
            kind: "notes",
            summary,
            attachments,
        })
    }
}

// -- helpers ---------------------------------------------------------

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_relative_ts(ts: i64) -> String {
    let now = now_secs();
    let delta = now.saturating_sub(ts);
    if delta < 60 {
        "just now".into()
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86400 {
        format!("{}h ago", delta / 3600)
    } else {
        format!("{}d ago", delta / 86400)
    }
}

fn first_nonempty_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Compose a markdown view of a note for the inline editor — `# title`
/// on the first line, blank line, then the body. On save we parse the
/// title back out of the first `#` heading.
fn compose_note_text(title: &str, body: &str) -> String {
    if body.starts_with(&format!("# {title}")) {
        return body.to_string();
    }
    format!("# {title}\n\n{body}")
}

/// Pull `title` from the first `# `-prefixed line, everything else is
/// body. If the buffer doesn't start with a heading the entire thing
/// becomes the body and the title is the first non-empty line.
fn split_title_and_body(raw: &str) -> (String, String) {
    let mut lines = raw.lines();
    let first = lines.next().unwrap_or("");
    if let Some(rest) = first.strip_prefix("# ") {
        // Eat one optional blank line between the title and body.
        let mut peek = lines.clone().peekable();
        let body_start = if peek.peek().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.next();
            lines.collect::<Vec<&str>>().join("\n")
        } else {
            lines.collect::<Vec<&str>>().join("\n")
        };
        (rest.trim().to_string(), body_start)
    } else {
        let body = raw.to_string();
        let title = first_nonempty_line(&body);
        (title, body)
    }
}

fn new_note_id(title: &str, ts: i64) -> String {
    let mut h = Sha256::new();
    h.update(title.as_bytes());
    h.update(ts.to_be_bytes());
    let bytes = h.finalize();
    // 16 hex chars (= 8 bytes) is plenty for collision-avoidance at
    // human-scale note counts and stays readable in the DB tab.
    bytes.iter().take(8).map(|b| format!("{:02x}", b)).collect()
}

fn notes_workdir() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let dir = home.join(".kludge").join("notes-work");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

fn border_style(focused: bool) -> Style {
    if focused {
        Style::default().fg(Color::LightMagenta)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

