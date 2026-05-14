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

use std::collections::{BTreeSet, HashMap};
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
    /// Pinned notes sort to the top of the list and render with a
    /// 📌 marker. Toggled with `P` in browse mode. `#[serde(default)]`
    /// so notes saved before pin support still load cleanly.
    #[serde(default)]
    pinned: bool,
    created_at: i64,
    updated_at: i64,
}

#[derive(Clone, Debug)]
struct NoteSummary {
    id: String,
    title: String,
    updated_at: i64,
    snippet: String,
    tags: Vec<String>,
    pinned: bool,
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
    /// `t` chord in browse mode opens an inline prompt. Each
    /// keystroke narrows the visible list to notes whose tags
    /// contain (substring, case-insensitive) the typed query.
    /// Enter / Esc exit the mode.
    TagFilter(String),
    /// `E` in browse mode opens an inline prompt for a target
    /// directory. Enter writes every note as `<slug>.md` there;
    /// Esc cancels.
    ExportPrompt(String),
}

struct EditState {
    /// Note id; `None` for a brand-new note.
    note_id: Option<String>,
    buffer: Buffer,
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
    /// Full payloads indexed by id. Populated alongside `notes` in
    /// `reload()` from the same `vec.list` call so cursor moves don't
    /// re-scan the whole table to pull the focused row's body.
    details: HashMap<String, NotePayload>,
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
            details: HashMap::new(),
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
        let mut notes: Vec<NoteSummary> = Vec::with_capacity(raw.len());
        let mut details: HashMap<String, NotePayload> = HashMap::with_capacity(raw.len());
        for (id, payload) in raw {
            let Ok(p) = serde_json::from_value::<NotePayload>(payload) else {
                continue;
            };
            notes.push(NoteSummary {
                id: id.clone(),
                title: p.title.clone(),
                updated_at: p.updated_at,
                snippet: first_nonempty_line(&p.body_md),
                tags: p.tags.clone(),
                pinned: p.pinned,
            });
            details.insert(id, p);
        }
        // Pinned first, then most-recent. Sort is stable so notes
        // with the same (pinned, updated_at) keep their relative
        // order from `vec.list`.
        notes.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        self.notes = notes;
        self.details = details;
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
        // Cache hit: `reload()` populated `details` from the same
        // `vec.list` call that built `notes`, so cursor moves are a
        // HashMap lookup instead of a per-keystroke 1024-row scan.
        self.detail = self.details.get(&summary.id).cloned();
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
        let template = "# Untitled\n\n".to_string();
        let buffer = Buffer::scratch_host_persisted("[new note]".into(), template);
        self.mode = Mode::Editing(EditState {
            note_id: None,
            buffer,
        });
    }

    fn start_edit(&mut self) {
        let Some(summary) = self.notes.get(self.list_cursor).cloned() else {
            return;
        };
        let Some(detail) = self.detail.clone() else {
            return;
        };
        let composed = compose_note_text(
            &detail.title,
            &detail.body_md,
            &detail.tags,
            detail.pinned,
        );
        let buffer = Buffer::scratch_host_persisted(
            format!("[note: {}]", short_label(&detail.title)),
            composed,
        );
        self.mode = Mode::Editing(EditState {
            note_id: Some(summary.id),
            buffer,
        });
    }

    fn finalize_edit(&mut self, state: EditState, force_discard: bool) {
        if force_discard {
            self.last_status = Some("note: discarded".into());
            return;
        }
        let raw = state.buffer.text();
        // Pull front-matter off the top first (if any). Whatever
        // remains goes through `split_title_and_body` so the
        // `# Title` line continues to win as a fallback.
        let (fm, after_fm) = parse_frontmatter(&raw);
        let (mut title, body) = split_title_and_body(&after_fm);
        // Front-matter values win over inferred ones.
        if let Some(t) = fm.title.clone() {
            title = t;
        }
        if title.trim().is_empty() && body.trim().is_empty() {
            self.last_status = Some("note: empty, not saved".into());
            return;
        }
        let now = now_secs();
        let (id, created_at, prior_tags, prior_pinned) = match state.note_id.as_deref() {
            Some(existing) => {
                let detail = self.detail.as_ref();
                (
                    existing.to_string(),
                    detail.map(|d| d.created_at).unwrap_or(now),
                    detail.map(|d| d.tags.clone()).unwrap_or_default(),
                    detail.map(|d| d.pinned).unwrap_or(false),
                )
            }
            None => (new_note_id(&title, now), now, Vec::new(), false),
        };
        // Front-matter tags / pinned override the existing values
        // when provided; otherwise we keep whatever was there.
        let tags = fm.tags.unwrap_or(prior_tags);
        let pinned = fm.pinned.unwrap_or(prior_pinned);
        let payload = NotePayload {
            title: title.clone(),
            body_md: body.clone(),
            tags,
            pinned,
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
                        tags: p.tags,
                        pinned: p.pinned,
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
            // `P` (capital) toggles pin on the selected note.
            // Pinned notes sort to the top with a 📌 glyph.
            KeyCode::Char('P') => self.toggle_pin_at_cursor(),
            // `t` enters a tag-filter sub-mode where keystrokes
            // narrow the list to notes containing the typed tag
            // prefix. Esc / Enter exits.
            KeyCode::Char('t') => self.mode = Mode::TagFilter(String::new()),
            // `E` exports every note to a directory the user types.
            // `:export` from the inline editor handles single-note
            // export; this is the bulk-dump variant.
            KeyCode::Char('E') => self.mode = Mode::ExportPrompt(String::new()),
            // `f` follows a `[[wiki-link]]` from the current
            // note's body. Single link → jumps directly; multiple
            // → opens a picker. None → status hint.
            KeyCode::Char('f') => self.follow_link(),
            _ => {}
        }
    }

    /// Jump to the note referenced by the first `[[link]]` in
    /// the current note's body. If there are multiple links and
    /// none are unique → just take the first; v2 can add a
    /// proper picker. No links / no current note → status hint.
    fn follow_link(&mut self) {
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        let links = extract_wiki_links(&detail.body_md);
        if links.is_empty() {
            self.last_status = Some("no [[wiki-links]] in this note".into());
            return;
        }
        for link in &links {
            let target = link.trim().to_lowercase();
            if let Some(pos) = self
                .notes
                .iter()
                .position(|n| n.title.to_lowercase() == target)
            {
                self.list_cursor = pos;
                self.refresh_detail();
                self.last_status = Some(format!("→ {}", self.notes[pos].title));
                return;
            }
        }
        // No resolvable link — surface which titles were tried.
        let attempted: Vec<&str> = links.iter().map(String::as_str).take(3).collect();
        self.last_status = Some(format!(
            "no matching note for: {}",
            attempted.join(", ")
        ));
    }

    /// Flip the pinned state on the note under the cursor. Reloads
    /// so the list re-sorts with pinned notes on top.
    fn toggle_pin_at_cursor(&mut self) {
        let Some(summary) = self.notes.get(self.list_cursor).cloned() else {
            return;
        };
        let Some(payload) = self.details.get(&summary.id).cloned() else {
            return;
        };
        let mut new_payload = payload;
        new_payload.pinned = !new_payload.pinned;
        new_payload.updated_at = now_secs();
        // Re-embed `title + body` since save uses the same shape.
        // No semantic change but keeps the embedding aligned with
        // the current content/timestamp.
        let embed_input = format!("{}\n{}", new_payload.title, new_payload.body_md);
        let embed = match self
            .rt
            .block_on(async { self.embedder.embed(&embed_input).await })
        {
            Ok(v) => v,
            Err(e) => {
                self.last_status = Some(format!("pin: embed failed: {e}"));
                return;
            }
        };
        let payload_json = match serde_json::to_value(&new_payload) {
            Ok(v) => v,
            Err(e) => {
                self.last_status = Some(format!("pin: serialize: {e}"));
                return;
            }
        };
        let row = VectorRow {
            id: summary.id.clone(),
            embedding: embed,
            payload: payload_json,
        };
        if let Err(e) = self.vec.upsert(NOTES_TABLE, &[row]) {
            self.last_status = Some(format!("pin: save failed: {e}"));
            return;
        }
        self.last_status = Some(format!(
            "{} {}",
            if new_payload.pinned { "📌 pinned" } else { "unpinned" },
            new_payload.title,
        ));
        self.reload();
        // Keep the cursor on this note after reload so the user
        // sees their just-pinned row jump to the top with the
        // selection still on it.
        if let Some(pos) = self.notes.iter().position(|n| n.id == summary.id) {
            self.list_cursor = pos;
            self.refresh_detail();
        }
    }

    fn handle_tag_filter_key(&mut self, code: KeyCode) {
        let Mode::TagFilter(buf) = &mut self.mode else { return };
        match code {
            KeyCode::Esc | KeyCode::Enter => self.mode = Mode::Browse,
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
    }

    fn handle_export_prompt_key(&mut self, code: KeyCode) {
        let Mode::ExportPrompt(buf) = &mut self.mode else { return };
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => {
                let target = std::mem::take(buf);
                self.mode = Mode::Browse;
                self.export_all_notes(&target);
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
    }

    /// Write every note in `details` to `<dir>/<slug>.md`. The
    /// front-matter block is included so the round-trip back into
    /// kludge preserves tags / pinned state.
    fn export_all_notes(&mut self, dir: &str) {
        let dir = expand_tilde(dir.trim());
        if dir.as_os_str().is_empty() {
            self.last_status = Some("export: needs a directory path".into());
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.last_status = Some(format!("export: mkdir {}: {e}", dir.display()));
            return;
        }
        let mut written = 0usize;
        let mut skipped = 0usize;
        let payloads: Vec<NotePayload> = self.details.values().cloned().collect();
        for p in payloads {
            let slug = slugify_title(&p.title);
            if slug.is_empty() {
                skipped += 1;
                continue;
            }
            let path = dir.join(format!("{slug}.md"));
            let body =
                compose_note_text(&p.title, &p.body_md, &p.tags, p.pinned);
            if std::fs::write(&path, &body).is_ok() {
                written += 1;
            } else {
                skipped += 1;
            }
        }
        self.last_status = Some(format!(
            "exported {written} note(s) to {}{}",
            dir.display(),
            if skipped > 0 {
                format!(" · skipped {skipped}")
            } else {
                String::new()
            },
        ));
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
        let title_filter = if let Mode::Filter(s) = &self.mode {
            Some(s.to_lowercase())
        } else {
            None
        };
        let tag_filter = if let Mode::TagFilter(s) = &self.mode {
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
            .filter(|n| match title_filter.as_deref() {
                Some(f) => n.title.to_lowercase().contains(f),
                None => true,
            })
            .filter(|n| match tag_filter.as_deref() {
                // Empty tag query matches every note (so opening
                // `t` doesn't immediately blank the list).
                Some(f) if f.is_empty() => true,
                Some(f) => n
                    .tags
                    .iter()
                    .any(|t| t.to_lowercase().contains(f)),
                None => true,
            })
            .collect()
    }

    fn render_list(&self, frame: &mut Frame, area: Rect) {
        let title = match &self.mode {
            Mode::Filter(s) => format!("Notes · /{s}"),
            Mode::TagFilter(s) => format!("Notes · tag:{s}"),
            Mode::ExportPrompt(s) => format!("Notes · export → {s}"),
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
                let mut spans: Vec<Span<'static>> = Vec::new();
                if n.pinned {
                    spans.push(Span::styled("📌 ", Style::default().fg(Color::LightYellow)));
                }
                spans.push(Span::raw(title));
                for tag in n.tags.iter().take(3) {
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(
                        format!("#{tag}"),
                        Style::default().fg(Color::LightCyan),
                    ));
                }
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("· {}", format_relative_ts(n.updated_at)),
                    dim,
                ));
                ListItem::new(Line::from(spans))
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
        // Build a single Text with one Line per body line so we
        // can colorize `[[wiki-style]]` links inline. Resolved
        // links render cyan + underlined; unresolved (no matching
        // note title) render red so the user sees broken refs.
        let known_titles: BTreeSet<String> = self
            .notes
            .iter()
            .map(|n| n.title.to_lowercase())
            .collect();
        let lines: Vec<Line<'static>> = body
            .split('\n')
            .map(|raw| highlight_wiki_links(raw, &known_titles))
            .collect();
        let p = Paragraph::new(ratatui::text::Text::from(lines))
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
                    // `:export <path>` writes the current buffer
                    // to `<path>.md`. Handled here (vs. inside
                    // Buffer's ex-command dispatch) because it's
                    // Notes-specific — the markdown
                    // affordances on Buffer are universal, but
                    // export needs Notes-tab context.
                    if let Some(rest) = cmd.strip_prefix(":export") {
                        let arg = rest.trim();
                        if arg.is_empty() {
                            state
                                .buffer
                                .set_status_info(":export needs a path");
                        } else {
                            let body = state.buffer.text();
                            match export_buffer_to_path(arg, &body) {
                                Ok(path) => state.buffer.set_status_info(&format!(
                                    "wrote {}",
                                    path.display()
                                )),
                                Err(e) => state
                                    .buffer
                                    .set_status_info(&format!("export failed: {e}")),
                            }
                        }
                        return;
                    }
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
            Mode::TagFilter(_) => self.handle_tag_filter_key(k.code),
            Mode::ExportPrompt(_) => self.handle_export_prompt_key(k.code),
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
                (":export", "write .md"),
            ],
            Mode::Filter(_) => vec![("Esc", "cancel"), ("Enter", "keep filter")],
            Mode::TagFilter(_) => vec![("Esc", "cancel"), ("Enter", "keep filter")],
            Mode::ExportPrompt(_) => vec![("Esc", "cancel"), ("Enter", "export here")],
            Mode::Search(_) => vec![
                ("Enter", "run search"),
                ("Esc", "cancel"),
            ],
            _ => vec![
                ("n", "new"),
                ("e", "edit"),
                ("d", "delete"),
                ("f", "follow [[link]]"),
                ("P", "pin"),
                ("t", "tag filter"),
                ("E", "export all"),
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

/// Front-matter block parsed off the top of a note. All fields
/// are optional — None means "no opinion", and the corresponding
/// existing payload value is preserved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Frontmatter {
    title: Option<String>,
    tags: Option<Vec<String>>,
    pinned: Option<bool>,
}

/// Parse a leading `--- … ---` front-matter block. Returns the
/// `(parsed, body)` pair — `body` is the input with the block
/// stripped. When the input doesn't start with `---` (or the
/// closing fence is missing), returns `(Default::default(), raw)`.
///
/// Supports a tiny dialect that's enough for note metadata:
///   title: My Note
///   tags: [work, urgent]        ← bracketed list
///   tags: work, urgent          ← comma-separated list
///   pinned: true
///
/// Anything else inside the block is ignored. No nesting, no
/// multiline strings — keep the parser dumb and the surface area
/// tight.
fn parse_frontmatter(raw: &str) -> (Frontmatter, String) {
    let mut lines = raw.split_inclusive('\n').peekable();
    let first = match lines.peek() {
        Some(l) => l.trim_end_matches(['\r', '\n']).to_string(),
        None => return (Frontmatter::default(), raw.to_string()),
    };
    if first.trim() != "---" {
        return (Frontmatter::default(), raw.to_string());
    }
    // Consume the opening fence.
    lines.next();
    let mut fm = Frontmatter::default();
    let mut closed = false;
    let mut consumed = first.len();
    for chunk in lines.by_ref() {
        consumed += chunk.len();
        let line = chunk.trim_end_matches(['\r', '\n']);
        if line.trim() == "---" {
            closed = true;
            break;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let value = v.trim();
        match key {
            "title" => {
                fm.title = Some(value.trim_matches(|c: char| c == '"' || c == '\'').to_string());
            }
            "tags" => {
                fm.tags = Some(parse_tags_value(value));
            }
            "pinned" => {
                let parsed = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => Some(true),
                    "false" | "no" | "0" => Some(false),
                    _ => None,
                };
                if let Some(p) = parsed {
                    fm.pinned = Some(p);
                }
            }
            _ => {}
        }
    }
    if !closed {
        // No closing fence — bail back to "no front-matter" so we
        // don't accidentally swallow the entire note.
        return (Frontmatter::default(), raw.to_string());
    }
    let body = raw[consumed..].trim_start_matches('\n').to_string();
    (fm, body)
}

/// Parse a YAML-ish tags value — either `[a, b, c]` or `a, b, c`.
/// Strips surrounding quotes from each entry; trims whitespace.
fn parse_tags_value(raw: &str) -> Vec<String> {
    let inner = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    inner
        .split(',')
        .map(|s| s.trim().trim_matches(|c: char| c == '"' || c == '\'').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Compose a front-matter block from the payload metadata, ahead
/// of the body text. Used by `compose_note_text` so tags / pinned
/// state round-trip through the inline editor.
fn render_frontmatter(tags: &[String], pinned: bool) -> String {
    if tags.is_empty() && !pinned {
        return String::new();
    }
    let mut out = String::from("---\n");
    if !tags.is_empty() {
        out.push_str(&format!("tags: [{}]\n", tags.join(", ")));
    }
    if pinned {
        out.push_str("pinned: true\n");
    }
    out.push_str("---\n\n");
    out
}

/// Walk a line of markdown text, splitting on `[[…]]` wiki-link
/// patterns. Resolved links (title exists in `known_titles`,
/// case-insensitively) render cyan + underlined; unresolved
/// render red so the user can see broken references. The whole
/// remaining context renders in the default style.
fn highlight_wiki_links(line: &str, known_titles: &BTreeSet<String>) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut last_emit = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            // Find the closing `]]`.
            let start = i;
            let body_start = i + 2;
            let mut j = body_start;
            let mut found = None;
            while j + 1 <= bytes.len() {
                if j + 1 < bytes.len() && bytes[j] == b']' && bytes[j + 1] == b']' {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close) = found {
                // Flush any preceding plain text.
                if start > last_emit {
                    spans.push(Span::raw(line[last_emit..start].to_string()));
                }
                let title = &line[body_start..close];
                let resolved = known_titles.contains(&title.to_lowercase());
                let style = if resolved {
                    Style::default()
                        .fg(Color::LightCyan)
                        .add_modifier(Modifier::UNDERLINED)
                } else {
                    Style::default().fg(Color::LightRed)
                };
                spans.push(Span::styled(format!("[[{title}]]"), style));
                i = close + 2;
                last_emit = i;
                continue;
            }
        }
        i += 1;
    }
    if last_emit < line.len() {
        spans.push(Span::raw(line[last_emit..].to_string()));
    }
    Line::from(spans)
}

/// Pull every `[[…]]` link out of `body` in source order.
/// Duplicates kept so the order matches what the user sees.
fn extract_wiki_links(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            let mut j = start;
            while j + 1 <= bytes.len() {
                if j + 1 < bytes.len() && bytes[j] == b']' && bytes[j + 1] == b']' {
                    out.push(body[start..j].to_string());
                    i = j + 2;
                    break;
                }
                j += 1;
            }
            if i < start {
                // No closing `]]` found — bail.
                break;
            }
            continue;
        }
        i += 1;
    }
    out
}

/// Write `body` to `<path>` — append `.md` if the user didn't.
/// Tilde-expanded. Returns the resolved path on success so the
/// caller can echo it back.
fn export_buffer_to_path(path: &str, body: &str) -> Result<std::path::PathBuf, String> {
    let p = expand_tilde(path);
    let p = if p.extension().is_none() {
        let mut q = p.clone();
        q.set_extension("md");
        q
    } else {
        p
    };
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(&p, body).map_err(|e| e.to_string())?;
    Ok(p)
}

/// `~/foo` → `<home>/foo`, otherwise unchanged. Used by export so
/// the user can type `~/notes-export` without thinking about it.
fn expand_tilde(p: &str) -> std::path::PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    std::path::PathBuf::from(p)
}

/// Title → filesystem-safe slug. Lowercases, replaces non-ASCII
/// alphanumerics with `-`, collapses runs of `-`, trims edges.
fn slugify_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn first_nonempty_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Compose a markdown view of a note for the inline editor — an
/// optional `--- … ---` front-matter block when metadata is set,
/// then `# title` on the first line, a blank line, then the body.
/// On save we strip the front-matter back off in `finalize_edit`.
fn compose_note_text(title: &str, body: &str, tags: &[String], pinned: bool) -> String {
    let fm = render_frontmatter(tags, pinned);
    if body.starts_with(&format!("# {title}")) {
        return format!("{fm}{body}");
    }
    format!("{fm}# {title}\n\n{body}")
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

/// Trim a note title down to a short label suitable for the
/// modeline (the inline editor uses this as the buffer's
/// "filename"). Empty titles render as `untitled`.
fn short_label(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return "untitled".into();
    }
    let mut out: String = trimmed.chars().take(32).collect();
    if trimmed.chars().count() > 32 {
        out.push('…');
    }
    out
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

#[cfg(test)]
mod notes_v3_tests {
    use super::*;

    #[test]
    fn frontmatter_parses_yaml_lite() {
        let raw = "---\ntitle: My Note\ntags: [work, urgent]\npinned: true\n---\n# Body\nhello\n";
        let (fm, body) = parse_frontmatter(raw);
        assert_eq!(fm.title.as_deref(), Some("My Note"));
        assert_eq!(
            fm.tags.as_deref(),
            Some(&["work".to_string(), "urgent".to_string()][..]),
        );
        assert_eq!(fm.pinned, Some(true));
        assert_eq!(body, "# Body\nhello\n");
    }

    #[test]
    fn frontmatter_handles_comma_list() {
        let raw = "---\ntags: work, urgent, side-project\n---\nbody\n";
        let (fm, body) = parse_frontmatter(raw);
        assert_eq!(
            fm.tags.as_deref(),
            Some(
                &[
                    "work".to_string(),
                    "urgent".to_string(),
                    "side-project".to_string(),
                ][..]
            ),
        );
        assert_eq!(body, "body\n");
    }

    #[test]
    fn frontmatter_missing_close_returns_unchanged() {
        let raw = "---\ntitle: orphan\nno-close\n";
        let (fm, body) = parse_frontmatter(raw);
        assert_eq!(fm, Frontmatter::default());
        assert_eq!(body, raw);
    }

    #[test]
    fn frontmatter_skipped_when_first_line_not_fence() {
        let (fm, body) = parse_frontmatter("# Title\nbody\n");
        assert_eq!(fm, Frontmatter::default());
        assert_eq!(body, "# Title\nbody\n");
    }

    #[test]
    fn slugify_basic() {
        assert_eq!(slugify_title("Hello World"), "hello-world");
        assert_eq!(slugify_title("  My/Note: 2026  "), "my-note-2026");
        assert_eq!(slugify_title("---"), "");
        assert_eq!(slugify_title("ALL CAPS"), "all-caps");
    }

    #[test]
    fn extract_wiki_links_finds_them_in_order() {
        let body = "see [[Alpha]] and also [[Beta]]; bare [unrelated]";
        let links = extract_wiki_links(body);
        assert_eq!(links, vec!["Alpha".to_string(), "Beta".to_string()]);
    }

    #[test]
    fn extract_wiki_links_ignores_unterminated() {
        let body = "broken [[link without close";
        assert!(extract_wiki_links(body).is_empty());
    }

    #[test]
    fn render_frontmatter_emits_block_when_meta_present() {
        let s = render_frontmatter(&["a".into(), "b".into()], true);
        assert!(s.starts_with("---\n"));
        assert!(s.contains("tags: [a, b]"));
        assert!(s.contains("pinned: true"));
        assert!(s.ends_with("---\n\n"));
    }

    #[test]
    fn render_frontmatter_empty_when_no_meta() {
        let s = render_frontmatter(&[], false);
        assert_eq!(s, "");
    }
}

