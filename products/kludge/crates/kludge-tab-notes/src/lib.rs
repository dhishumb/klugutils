//! The Notes tab — markdown notes persisted as rows in a vector table
//! (`notes/items`), vector-searchable via the same embedding pipeline
//! as the coder index, full-text searchable (`/`) through the store's
//! FTS5 index. Addon crate gated by the `tab-notes` feature on
//! `kludge-core`.
//!
//! List / view / create / edit / delete, `/` full-text search over
//! titles and bodies (ranked, with a snippet; a title substring filter
//! when the store keeps no text index), and vector search. Image bytes
//! live in the `notes/images` KV table, not in the note row.

mod add;
pub mod cli;
mod code_links;
mod features;
mod graph;
pub mod hubs;
pub mod import;
mod links;
mod related;
mod store;
#[cfg(test)]
mod tab_tests;
mod templates;
#[cfg(test)]
mod test_support;
mod vault;

pub use add::{NewNote, add_note};
pub use import::{ImportOptions, ImportReport, import_dir};
pub use links::{CodeHit, CodeLookup, CodeNode, WorkspaceCode};
pub use store::NoteStore;
pub use templates::DECISION_TEMPLATE;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use kludge_agents::embeddings::EmbeddingClient;
use kludge_buffer::json_view::{JsonDoc, PaneKey, ViewerPane};
use kludge_buffer::markdown::{self, External, Launch, MarkdownView};
use kludge_buffer::registers::Registers;
use kludge_buffer::{Buffer, EditOutcome};
use kludge_storage::{KvStore, VectorRow, VectorStore};
use kludge_tab_api::{Attachment, ChatContext, HelpSection, SessionCtx, Tab, TabAction};

const NOTES_TABLE: &str = kludge_storage::NOTES_TABLE;
/// KV table holding raw image bytes for note attachments. The vector
/// row stays small (metadata only); the bytes themselves go here,
/// keyed by `NoteAttachment::id`. One image can be referenced by
/// multiple notes — we share via sha256 and refcount via a sweep on
/// note delete (best-effort GC; orphans cost ~hundreds of KB each
/// and are recoverable via a future `!notes gc`).
const IMAGES_TABLE: &str = "notes/images";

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
    /// Image attachments. Bytes live in `notes/images` keyed by `id`;
    /// the row holds metadata only. `#[serde(default)]` so older
    /// notes (saved before 11/6) deserialize as empty.
    #[serde(default)]
    attachments: Vec<NoteAttachment>,
    /// Optional category path. Forward-slash separated levels
    /// (`work/projects/X`) are surfaced as the de-facto hierarchy;
    /// kludge doesn't enforce a schema. Empty string and `None`
    /// both render as "uncategorized". Set via front-matter
    /// (`category: work/projects/X`) at save time.
    #[serde(default)]
    category: Option<String>,
    created_at: i64,
    updated_at: i64,
    /// The file an import read this note from (absolute): a re-import of
    /// the same file updates the note instead of adding another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_path: Option<String>,
    /// A vault conflict copy (`<title> (disk)`): flagged `!` in the list
    /// until it is edited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    conflict: bool,
}

/// Metadata for one attached image. The bytes live in the sibling
/// `notes/images` KV table keyed by `id` (sha256-derived). Width /
/// height / `bytes_len` are recorded at attach time so the detail
/// render can show "(800×600 · 42 KB)" without decoding the image.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct NoteAttachment {
    /// sha256 hex of the bytes (truncated to 16 chars). Doubles as
    /// the KV key under `notes/images`.
    id: String,
    /// Mime-ish hint: `image/png`, `image/jpeg`, `image/webp`, etc.
    /// Surfaced in the render; not used for decode (the `image`
    /// crate sniffs the format from the bytes).
    kind: String,
    /// User-supplied caption, defaulted to the source filename.
    alt: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    bytes_len: u64,
}

#[derive(Clone, Debug)]
struct NoteSummary {
    id: String,
    title: String,
    updated_at: i64,
    snippet: String,
    tags: Vec<String>,
    pinned: bool,
    /// Empty string when the note has no category. Sorted in
    /// `reload()` so same-category notes cluster in the list.
    category: String,
    /// A vault conflict copy.
    conflict: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Detail,
    /// The Links section under the detail: backlinks and Related.
    Links,
}

enum Mode {
    Browse,
    Editing(EditState),
    Filter(String),
    Search(SearchState),
    /// `t` chord in browse mode opens an inline prompt. Each
    /// keystroke narrows the visible list to notes whose tags
    /// contain (substring, case-insensitive) the typed query.
    /// Enter / Esc exit the mode.
    TagFilter(String),
    /// `C` chord — same shape as `TagFilter` but matches against
    /// the note's category path (substring, case-insensitive).
    /// Useful when the user wants "show me everything under
    /// `work/projects/` " regardless of tags.
    CategoryFilter(String),
    /// `E` in browse mode opens an inline prompt for a target
    /// directory. Enter writes every note as `<slug>.md` there;
    /// Esc cancels.
    ExportPrompt(String),
    /// `i` opens an inline prompt for an image file path. On Enter
    /// the file's bytes are read, hashed, stored in `notes/images`,
    /// and a `NoteAttachment` entry is appended to the focused
    /// note. Esc cancels.
    AttachPrompt(String),
    /// `d` in detail focus followed by a digit (0–9) removes the
    /// Nth attachment from the focused note. Esc cancels.
    DetachPending,
    /// `I`: a folder to import (category from the folder path).
    ImportPrompt(String),
    /// `T`: the trash (restore / purge).
    Trash(features::TrashView),
    /// `x` in the trash: purge this note for good? (`y`).
    PurgeConfirm(String),
    /// `G`: the note's link graph.
    Graph(features::GraphView),
    /// `n` with templates: pick one, `(blank)` first.
    TemplatePick(features::TemplatePick),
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
    /// The query the shown hits (or `error`) answer; until it equals
    /// `query` the title says Enter searches, never "0 hits".
    ran: Option<String>,
    /// Why the last search found nothing to show: the embed or the
    /// store failed (`None` = it ran).
    error: Option<String>,
}

pub struct NotesTab {
    /// Image-attachment bytes live here under `notes/images` keyed
    /// by `NoteAttachment::id`.
    kv: Arc<dyn KvStore>,
    vec: Arc<dyn VectorStore>,
    embedder: Arc<EmbeddingClient>,
    rt: Handle,

    notes: Vec<NoteSummary>,
    /// Full payloads indexed by id. Populated alongside `notes` in
    /// `reload()` from the same `vec.list` call so cursor moves don't
    /// re-scan the whole table to pull the focused row's body.
    details: HashMap<String, NotePayload>,
    /// Reverse `[[wiki-link]]` index — given a target title (always
    /// lowercased so the lookup matches the case-insensitive
    /// resolution in `follow_link`), the value is the list of
    /// **source** titles (preserved case for display) that mention
    /// it. Built in `reload()` in the same pass that populates
    /// `details`; rendered as a "Backlinks" footer in the detail
    /// pane when the focused note is referenced anywhere.
    backlinks: HashMap<String, Vec<String>>,
    list_cursor: usize,
    focus: Pane,
    detail: Option<NotePayload>,
    /// The focused note's body as a read-only vim viewer
    /// (`kludge_buffer::viewer`), rebuilt when the body changes.
    detail_pane: Option<ViewerPane>,
    /// The focused note's body rendered (`kludge_buffer::markdown`): what
    /// the detail shows unless `raw`.
    detail_md: Option<MarkdownView>,
    /// `r`: the detail shows the raw markdown.
    raw: bool,
    /// Where the detail viewer's yanks go (the editor's registers:
    /// unnamed = the system clipboard).
    regs: Registers,
    /// `[ui] markdown_viewer`: what `O` runs on the note (exported to a
    /// temp `.md`); empty: the OS opener.
    markdown_viewer: String,
    /// The session (its child env goes to the viewer); `with_session`.
    session: Option<SessionCtx>,
    /// An `O` launch in flight; its report lands in `poll`.
    launch: Option<Launch>,
    /// The terminal viewer `O` handed the shell (its name), until
    /// `after_resume`.
    viewer_running: Option<String>,

    mode: Mode,
    last_status: Option<String>,

    /// Channel for async results (vector search hits, save completion).
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,

    pending_action: Option<TabAction>,

    /// Image-rendering picker (terminal-capability snapshot). Shared
    /// with the Explorer tab via `App::new`. Used to wrap decoded
    /// `DynamicImage`s into `StatefulProtocol`s for the detail pane.
    picker: ratatui_image::picker::Picker,
    /// Decoded image cache keyed by attachment id. The decode cost
    /// (image::ImageReader → DynamicImage) is one-shot on first
    /// render; switching notes invalidates entries that don't appear
    /// on the new note so we don't grow unbounded.
    image_cache: HashMap<String, ratatui_image::protocol::StatefulProtocol>,

    /// The DB browser, embedded as the tab's second view (`Notes | DB`
    /// across the top, `H` / `L` switch). Handed in by the shell
    /// (`with_db_view`), so this crate never depends on the DB tab's.
    db: Option<Box<dyn Tab>>,
    view: NotesView,
    /// The DB view has been shown: from then on its channels are
    /// drained every loop, so a write finishing elsewhere still lands.
    db_seen: bool,

    /// The same handles as one store (the importer, the vault, the trash).
    store: NoteStore,
    /// Files and symbols for code links, code chunks for Related: the
    /// session's workspace (`with_session`), or a test double.
    code: Option<Arc<dyn CodeLookup>>,
    /// The shared code index (`with_index`): symbols for code links, the
    /// graph's `uses` edges, the repo hubs.
    index: Option<Arc<kludge_agents::index::Index>>,
    /// `[notes]`.
    notes_cfg: kludge_config::NotesConfig,
    /// The vault worker, while `[notes] vault` is set (shared per folder).
    vault: Option<Arc<vault::VaultSync>>,
    /// The vault generation this tab has reloaded for.
    vault_gen: u64,
    /// The vault status line this tab has shown.
    vault_status_seq: u64,
    /// The trash was purged by age (once per tab).
    purged: bool,
    /// `[editor] leader`: a replayed leader then `d` is the daily note.
    leader: char,
    /// The leader was replayed to the tab: the next key may be its chord.
    leader_armed: bool,
    /// Every linking line, by lowercased target title.
    backlink_lines: HashMap<String, Vec<features::Backlink>>,
    /// The Links section's cursor.
    links_cursor: usize,
    /// Related for the focused note.
    related: related::Related,
    /// The note Related was last scheduled for.
    related_for: Option<String>,
    /// A Related refresh waiting out the debounce.
    related_due: Option<(String, Instant)>,
    /// The `[[` autocomplete popup over the editor.
    complete: Option<features::Autocomplete>,
    /// `/`'s full-text matches for the query typed (the store's FTS5
    /// index over titles, bodies, tags and categories), best first; `None`
    /// when nothing is typed or the store keeps no text index (then `/`
    /// is a title substring filter).
    fts: Option<FtsHits>,
}

/// `/`'s full-text result for one query.
struct FtsHits {
    query: String,
    /// `(note id, snippet)`, best first.
    hits: Vec<(String, String)>,
}

/// Most full-text matches `/` lists.
const FTS_LIMIT: usize = 200;

/// The Notes tab's two views.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotesView {
    Notes,
    Db,
}

enum Msg {
    SearchResults {
        query: String,
        /// The hits, or why there are none to show.
        hits: Result<Vec<NoteSummary>, String>,
    },
    /// Sent by future async paths (image upload, big-body save) when
    /// the store has been mutated and the list pane needs to refresh.
    #[allow(dead_code)]
    Reload,
    /// Surface an async task's user-facing status string. Reserved
    /// for v2 (image-attachment upload, etc.).
    #[allow(dead_code)]
    Status(String),
    /// Related for note `id`: notes, code, how long it took (ms).
    Related {
        id: String,
        result: Result<(Vec<related::NoteHit>, Vec<links::CodeHit>, u128), String>,
    },
    /// An `I` import finished.
    Imported(Result<ImportReport, String>),
    /// The repo hub notes were refreshed: how many were written.
    Hubs(usize),
}

impl NotesTab {
    pub fn new(
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn VectorStore>,
        embedder: Arc<EmbeddingClient>,
        rt: Handle,
        picker: ratatui_image::picker::Picker,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let store = NoteStore::new(kv.clone(), vec.clone(), embedder.clone(), rt.clone());
        let mut tab = Self {
            store,
            code: None,
            index: None,
            notes_cfg: kludge_config::NotesConfig::default(),
            vault: None,
            vault_gen: 0,
            vault_status_seq: 0,
            purged: false,
            leader: ' ',
            leader_armed: false,
            backlink_lines: HashMap::new(),
            links_cursor: 0,
            related: related::Related::None,
            related_for: None,
            related_due: None,
            complete: None,
            fts: None,
            kv,
            vec,
            embedder,
            rt,
            notes: Vec::new(),
            details: HashMap::new(),
            backlinks: HashMap::new(),
            list_cursor: 0,
            focus: Pane::List,
            detail: None,
            detail_pane: None,
            detail_md: None,
            raw: false,
            regs: Registers::new(),
            markdown_viewer: String::new(),
            session: None,
            launch: None,
            viewer_running: None,
            mode: Mode::Browse,
            last_status: None,
            tx,
            rx,
            pending_action: None,
            picker,
            image_cache: HashMap::new(),
            db: None,
            view: NotesView::Notes,
            db_seen: false,
        };
        tab.reload();
        // One-shot migration: notes saved before inline-image
        // rendering shipped have attachments but no body refs, so
        // they'd render with no images. Inject the missing
        // `![alt](kludge://image/<id>)` lines once at startup; the
        // detail render then picks them up. Idempotent — re-runs
        // find nothing to fix.
        tab.migrate_orphan_attachments();
        tab
    }

    /// For every loaded note, walk `attachments` and append an inline
    /// body reference for any whose id doesn't already appear in the
    /// body text. Re-upserts the touched notes so the migration is
    /// persistent. Emits a single `last_status` summary if any notes
    /// were touched.
    fn migrate_orphan_attachments(&mut self) {
        let mut to_save: Vec<(String, NotePayload)> = Vec::new();
        for (id, payload) in &self.details {
            if payload.attachments.is_empty() {
                continue;
            }
            let mut body = payload.body_md.clone();
            let mut changed = false;
            for att in &payload.attachments {
                let marker = format!("kludge://image/{}", att.id);
                if !body.contains(&marker) {
                    if !body.is_empty() && !body.ends_with('\n') {
                        body.push('\n');
                    }
                    body.push_str(&format!("![{}](kludge://image/{})\n", att.alt, att.id,));
                    changed = true;
                }
            }
            if changed {
                let mut p = payload.clone();
                p.body_md = body;
                to_save.push((id.clone(), p));
            }
        }
        if to_save.is_empty() {
            return;
        }
        let n = to_save.len();
        let mut failed = 0usize;
        for (id, p) in to_save {
            if self.reembed_and_upsert(&id, &p).is_err() {
                failed += 1;
            }
        }
        let detail = match failed {
            0 => format!("migrated {n} note(s): injected inline image ref(s)"),
            _ => format!("migrated {} note(s) | {failed} failed", n - failed),
        };
        self.last_status = Some(detail);
    }

    fn reload(&mut self) {
        let raw = self
            .vec
            .list(NOTES_TABLE, store::LIST_LIMIT)
            .unwrap_or_default();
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
                category: p.category.clone().unwrap_or_default(),
                conflict: p.conflict,
            });
            details.insert(id, p);
        }
        // Sort: pinned first (so the user's most-important entries
        // always sit at the top regardless of category), then by
        // category alphabetically (uncategorized = empty string
        // sorts first), then most-recent within the category. Sort
        // is stable so notes with identical keys keep `vec.list`
        // order.
        notes.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| a.category.cmp(&b.category))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        self.notes = notes;
        self.backlinks = build_backlinks(details.values().map(|p| (&p.title, &p.body_md)));
        self.backlink_lines = features::build_backlink_lines(details.iter());
        // `notes/code_links` (the editor's `<leader> t n`): rebuilt with
        // the backlinks; a no-op write when nothing changed.
        code_links::rebuild(self.kv.as_ref(), details.iter());
        self.details = details;
        if self.list_cursor >= self.notes.len() {
            self.list_cursor = self.notes.len().saturating_sub(1);
        }
        self.refresh_fts();
        self.refresh_detail();
    }

    /// Re-run `/`'s full-text search for the query typed (the store's
    /// FTS5 index: microseconds on a human-scale table, so on the key
    /// that changed the query, never in `render`).
    fn refresh_fts(&mut self) {
        let Mode::Filter(q) = &self.mode else {
            self.fts = None;
            return;
        };
        if q.trim().is_empty() {
            self.fts = None;
            return;
        }
        self.fts = self.kv.text_search().and_then(|ts| {
            let hits = ts.search(NOTES_TABLE, q, FTS_LIMIT).ok()?;
            Some(FtsHits {
                query: q.clone(),
                hits: hits.into_iter().map(|h| (h.id, h.snippet)).collect(),
            })
        });
    }

    /// The full-text result for the filter typed now, when it is current.
    fn fts_current(&self) -> Option<&FtsHits> {
        match (&self.mode, &self.fts) {
            (Mode::Filter(q), Some(f)) if f.query == *q => Some(f),
            _ => None,
        }
    }

    fn refresh_detail(&mut self) {
        let Some(summary) = self.notes.get(self.list_cursor) else {
            self.detail = None;
            self.schedule_related();
            return;
        };
        // Cache hit: `reload()` populated `details` from the same
        // `vec.list` call that built `notes`, so cursor moves are a
        // HashMap lookup instead of a per-keystroke 1024-row scan.
        let same = self
            .detail
            .as_ref()
            .zip(self.details.get(&summary.id))
            .is_some_and(|(a, b)| a.title == b.title && a.body_md == b.body_md);
        self.detail = self.details.get(&summary.id).cloned();
        if !same {
            self.links_cursor = 0;
            if self.related_for.as_deref() != Some(summary.id.as_str()) {
                self.related = related::Related::None;
            }
        }
        self.schedule_related();
    }

    /// Merge async search results / reload requests / status. Called from
    /// `Tab::poll` every loop — never from `render`. Returns whether any
    /// message arrived.
    fn drain_async(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                Msg::SearchResults { query, hits } => {
                    if let Mode::Search(s) = &mut self.mode
                        && s.query == query
                    {
                        s.cursor = 0;
                        s.in_flight = false;
                        s.ran = Some(query);
                        match hits {
                            Ok(h) => {
                                s.hits = h;
                                s.error = None;
                            }
                            Err(e) => {
                                s.hits = Vec::new();
                                self.last_status = Some(format!("vector search failed: {e}"));
                                s.error = Some(e);
                            }
                        }
                    }
                }
                Msg::Reload => self.reload(),
                Msg::Status(s) => self.last_status = Some(s),
                Msg::Related { id, result } => self.merge_related(id, result),
                Msg::Imported(r) => self.merge_import(r),
                Msg::Hubs(n) => {
                    let id = self.focused_note_id();
                    self.reload();
                    if let Some(id) = id {
                        self.select_note_id(&id);
                    }
                    self.last_status = Some(format!("repo hubs: {n} note(s) updated"));
                }
            }
        }
        changed
    }

    // -- actions -----------------------------------------------------

    fn start_new(&mut self) {
        self.open_new_editor("# Untitled\n\n".to_string());
    }

    /// The editor on a new (unsaved) note holding `text`.
    fn open_new_editor(&mut self, text: String) {
        let mut buffer = Buffer::scratch_host_persisted("[new note]".into(), text);
        // Notes are markdown; the `[new note]` label has no extension to
        // resolve a grammar from.
        buffer.syntax_ext = Some("md".into());
        self.complete = None;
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
            detail.category.as_deref(),
        );
        let mut buffer = Buffer::scratch_host_persisted(
            format!("[note: {}]", short_label(&detail.title)),
            composed,
        );
        buffer.syntax_ext = Some("md".into());
        self.complete = None;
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
        // `:q` / `Esc` on an untouched note reach here as a clean quit.
        // Nothing to persist: don't re-embed, bump `updated_at`, or save
        // an untouched `n` template as an "Untitled" note.
        if raw == state.buffer.original_text {
            self.last_status = Some("note: unchanged".into());
            return;
        }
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
        let (id, created_at, prior_tags, prior_pinned, prior_category) =
            match state.note_id.as_deref() {
                Some(existing) => {
                    let detail = self.detail.as_ref();
                    (
                        existing.to_string(),
                        detail.map(|d| d.created_at).unwrap_or(now),
                        detail.map(|d| d.tags.clone()).unwrap_or_default(),
                        detail.map(|d| d.pinned).unwrap_or(false),
                        detail.and_then(|d| d.category.clone()),
                    )
                }
                None => (new_note_id(&title, now), now, Vec::new(), false, None),
            };
        // Front-matter tags / pinned / category override the
        // existing values when provided; otherwise we keep
        // whatever was there.
        let tags = fm.tags.unwrap_or(prior_tags);
        let pinned = fm.pinned.unwrap_or(prior_pinned);
        let category = match fm.category {
            Some(opt) => opt,
            None => prior_category,
        };
        // Preserve attachments across edits — they're metadata
        // attached out-of-band via `i` / `da` and shouldn't be
        // disturbed by text-only saves.
        let prior_attachments = self
            .details
            .get(&id)
            .map(|p| p.attachments.clone())
            .unwrap_or_default();
        let source_path = self.details.get(&id).and_then(|p| p.source_path.clone());
        let payload = NotePayload {
            title: title.clone(),
            body_md: body.clone(),
            tags,
            pinned,
            attachments: prior_attachments,
            category,
            created_at,
            updated_at: now,
            source_path,
            // Edited: the conflict copy is resolved.
            conflict: false,
        };
        let embed_input = NoteStore::embed_text(&payload);
        let embed = match self
            .rt
            .block_on(async { self.embedder.embed(&embed_input).await })
        {
            Ok(v) => v,
            Err(e) => return self.keep_editing(state, format!("embed failed - {e}")),
        };
        let payload_json = match serde_json::to_value(&payload) {
            Ok(v) => v,
            Err(e) => return self.keep_editing(state, format!("serialize - {e}")),
        };
        let dim = embed.len();
        let row = VectorRow {
            id: id.clone(),
            embedding: embed,
            payload: payload_json,
        };
        if let Err(e) = self.vec.upsert(NOTES_TABLE, &[row]) {
            return self.keep_editing(state, format!("store - {e}"));
        }
        self.store.record_written(dim);
        self.last_status = Some(format!("note saved: {title}"));
        let decision = payload
            .tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case(templates::DECISION_TAG));
        self.reload();
        if decision {
            // Its repo hub's `## Decisions` lists it.
            self.refresh_hubs(true);
        }
        // Move cursor to the just-saved note so it's selected.
        if let Some(pos) = self.notes.iter().position(|n| n.id == id) {
            self.list_cursor = pos;
            self.refresh_detail();
        }
        self.after_write();
    }

    /// A save that failed: the editor goes back up with the buffer as it
    /// was (still dirty), and the status says why - the text is never lost.
    fn keep_editing(&mut self, mut state: EditState, why: String) {
        let msg = format!("not saved: {why}; text kept");
        state.buffer.set_status_info(&msg);
        self.last_status = Some(msg);
        self.mode = Mode::Editing(state);
    }

    fn start_search(&mut self) {
        self.mode = Mode::Search(SearchState {
            query: String::new(),
            hits: Vec::new(),
            cursor: 0,
            in_flight: false,
            ran: None,
            error: None,
        });
        self.focus = Pane::List;
    }

    fn submit_search(&mut self) {
        let Mode::Search(s) = &mut self.mode else {
            return;
        };
        if s.query.trim().is_empty() {
            return;
        }
        s.in_flight = true;
        let query = s.query.clone();
        let tx = self.tx.clone();
        let embedder = self.embedder.clone();
        let vec = self.vec.clone();
        // The blocking pool: the store's calls `block_on` the runtime,
        // which panics from inside an async task.
        let handle = self.rt.clone();
        self.rt.spawn_blocking(move || {
            let hits = run_vector_search(&handle, &embedder, vec.as_ref(), &query);
            let _ = tx.send(Msg::SearchResults { query, hits });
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
            // `G` is the graph (from the list); `End` is the bottom.
            KeyCode::End => {
                self.list_cursor = self.notes.len().saturating_sub(1);
                self.refresh_detail();
            }
            KeyCode::Char('G') => self.open_graph(),
            KeyCode::Char('h') | KeyCode::Left => self.focus = Pane::List,
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => self.focus = Pane::Detail,
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Pane::List => Pane::Detail,
                    Pane::Detail => Pane::Links,
                    Pane::Links => Pane::List,
                };
            }
            // `b`: the Links section (backlinks, Related).
            KeyCode::Char('b') => self.focus = Pane::Links,
            KeyCode::Char('n') => self.start_new_or_pick(),
            KeyCode::Char('e') => self.start_edit(),
            // `d`: to the trash (`T` lists it; `r` there restores).
            KeyCode::Char('d') => self.trash_at_cursor(),
            KeyCode::Char('T') => self.open_trash(),
            KeyCode::Char('I') => self.mode = Mode::ImportPrompt(String::new()),
            KeyCode::Char('L') => self.load_embedder(),
            KeyCode::Char('R') => {
                self.reload();
                self.refresh_hubs(false);
                if let Some(v) = &self.vault {
                    v.sync();
                }
            }
            // `r`: the detail's raw markdown / rendered view.
            KeyCode::Char('r') => self.toggle_raw(),
            // `O`: the note in the external markdown viewer.
            KeyCode::Char('O') => self.open_external(),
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
            // `C` opens a category filter prompt. Same UX as `t` —
            // each keystroke narrows by case-insensitive substring
            // on the category path. Esc / Enter exit.
            KeyCode::Char('C') => self.mode = Mode::CategoryFilter(String::new()),
            // `E` exports every note to a directory the user types.
            // `:export` from the inline editor handles single-note
            // export; this is the bulk-dump variant.
            KeyCode::Char('E') => self.mode = Mode::ExportPrompt(String::new()),
            // `f` follows a `[[wiki-link]]` from the current
            // note's body. Single link → jumps directly; multiple
            // → opens a picker. None → status hint.
            KeyCode::Char('f') => self.follow_link(),
            // `i` opens an inline file-path prompt to attach an
            // image to the focused note. Works from either pane.
            KeyCode::Char('i') => {
                if self.detail.is_some() {
                    self.mode = Mode::AttachPrompt(String::new());
                } else {
                    self.last_status = Some("no note selected to attach to".into());
                }
            }
            // `a` then a digit removes the Nth attachment. From the list:
            // in the detail pane `a` is an (inert) edit key of the
            // read-only viewer.
            KeyCode::Char('a') => {
                if self.detail_has_attachments() {
                    self.mode = Mode::DetachPending;
                } else {
                    self.last_status = Some("no attachments on this note".into());
                }
            }
            _ => {}
        }
    }

    /// The detail pane has the keys in browse mode: a read-only vim
    /// viewer over the note's body (digits are counts, `?` searches back).
    fn notes_viewer_focused(&self) -> bool {
        matches!(self.mode, Mode::Browse) && self.focus == Pane::Detail && self.detail.is_some()
    }

    /// The viewer over the focused note's body, (re)built when it changed.
    fn ensure_detail_pane(&mut self) -> Option<&mut ViewerPane> {
        let body = self.detail.as_ref()?.body_md.as_str();
        let stale = self.detail_pane.as_ref().is_none_or(|p| p.doc.text != body);
        if stale {
            self.detail_pane = Some(ViewerPane::new(JsonDoc::plain(body.to_string(), "md")));
        }
        self.detail_pane.as_mut()
    }

    /// The focused note's body rendered, (re)built when the body changed.
    fn ensure_detail_md(&mut self) -> Option<&mut MarkdownView> {
        let body = self.detail.as_ref()?.body_md.as_str();
        let stale = self.detail_md.as_ref().is_none_or(|m| m.source() != body);
        if stale {
            self.detail_md = Some(MarkdownView::new(body.to_string()));
        }
        self.detail_md.as_mut()
    }

    /// The detail's viewer in front: the rendered note, or the raw text
    /// after `r`. Keys before the first frame lay the note out at a
    /// nominal width (the frame re-lays it out, keeping the line).
    fn detail_front(&mut self) -> Option<&mut ViewerPane> {
        if self.raw {
            return self.ensure_detail_pane();
        }
        let md = self.ensure_detail_md()?;
        if md.rendered().rows() == 0 {
            md.ensure(80);
        }
        Some(md.pane_mut())
    }

    /// `r`: raw <-> rendered detail.
    fn toggle_raw(&mut self) {
        self.raw = !self.raw;
        self.last_status = Some(
            if self.raw {
                "raw markdown"
            } else {
                "rendered markdown"
            }
            .into(),
        );
    }

    /// `O`: the focused note, exported to a temp `.md` (written here: it
    /// is small), in `[ui] markdown_viewer` with the session's child env -
    /// a terminal viewer on the user's terminal (`TabAction::SuspendAndRun`,
    /// back in `after_resume`), the OS opener detached on a worker.
    fn open_external(&mut self) {
        let Some(d) = self.detail.as_ref() else {
            self.last_status = Some("no note selected".into());
            return;
        };
        let slug = slugify_title(&d.title);
        let slug = if slug.is_empty() {
            "note".to_string()
        } else {
            slug
        };
        let path = std::env::temp_dir()
            .join("kludge-notes")
            .join(format!("{slug}.md"));
        let text = if d.body_md.starts_with(&format!("# {}", d.title)) {
            d.body_md.clone()
        } else {
            format!("# {}\n\n{}", d.title, d.body_md)
        };
        let wrote = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text));
        if let Err(e) = wrote {
            self.last_status = Some(format!("write {}: {e}", path.display()));
            return;
        }
        let (env, cwd) = match self.session.as_ref() {
            Some(ctx) => (ctx.child_env(), ctx.cwd_buf()),
            None => (Vec::new(), std::env::temp_dir()),
        };
        match markdown::open_external(&self.markdown_viewer, &path, &cwd, env) {
            External::Terminal { action, name } => {
                self.pending_action = Some(action);
                self.viewer_running = Some(name);
                self.last_status = None;
            }
            External::Detached(launch) => {
                self.launch = Some(launch);
                self.last_status = Some(format!("opening {} ...", path.display()));
            }
        }
    }

    /// The session this tab belongs to: its child env goes to what `O`
    /// launches.
    pub fn with_session(mut self, ctx: SessionCtx) -> Self {
        self.session = Some(ctx);
        self.rebuild_code_lookup();
        self
    }

    /// The shared code index: code links resolve through its symbol
    /// table, the graph shows its `uses` edges, and the repo hub notes
    /// follow its `kg/repos` rows (refreshed here once when stale).
    pub fn with_index(mut self, index: Arc<kludge_agents::index::Index>) -> Self {
        self.index = Some(index);
        self.rebuild_code_lookup();
        self.refresh_hubs(false);
        self
    }

    /// Code links and Related's code chunks: the session's workspace,
    /// with the index when there is one.
    fn rebuild_code_lookup(&mut self) {
        if let Some(ctx) = &self.session {
            self.code = Some(Arc::new(
                WorkspaceCode::new(ctx.cwd_buf(), self.vec.clone()).with_index(self.index.clone()),
            ));
        }
    }

    /// Yanks go to `regs` (tests: a store over an in-memory clipboard).
    #[doc(hidden)]
    pub fn set_registers(&mut self, regs: Registers) {
        self.regs = regs;
    }

    /// One key for the detail viewer. The note's own keys that don't
    /// collide with the vocabulary stay (`f` follow, `P` pin, `t` / `C`
    /// filters, `s` search, `R`); `Enter` edits, `h` at column 0 and `Esc`
    /// go back to the list. Whether it took the key.
    fn detail_view_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let regs = self.regs.clone();
        let Some(pane) = self.detail_front() else {
            return false;
        };
        // `gf`: follow the link under the cursor (vim's "go to file").
        if pane.view.keys.pending() == Some('g') && k.code == KeyCode::Char('f') {
            pane.view.keys.clear_pending();
            self.follow_link();
            return true;
        }
        if !pane.busy() {
            match k.code {
                KeyCode::Char('h') | KeyCode::Left if pane.at_left_edge() => {
                    self.focus = Pane::List;
                    return true;
                }
                KeyCode::Enter => {
                    self.start_edit();
                    return true;
                }
                KeyCode::Tab
                | KeyCode::Char('f' | 'P' | 't' | 'C' | 's' | 'R' | 'r' | 'O' | 'T' | 'L') => {
                    return false;
                }
                _ => {}
            }
        }
        let Some(pane) = self.detail_front() else {
            return false;
        };
        match pane.key(k, &regs) {
            PaneKey::Pass => {
                if k.code == KeyCode::Esc {
                    if pane.view.search.take().is_none() {
                        self.focus = Pane::List;
                    }
                    return true;
                }
                // An edit key (`i a o d c x p u`) does nothing here.
                matches!(k.code, KeyCode::Char(c) if kludge_buffer::viewer::EDIT_KEYS.contains(&c))
            }
            PaneKey::Done => true,
            PaneKey::Note(n) | PaneKey::Error(n) => {
                self.last_status = Some(n);
                true
            }
        }
    }
    fn detail_has_attachments(&self) -> bool {
        self.detail
            .as_ref()
            .map(|d| !d.attachments.is_empty())
            .unwrap_or(false)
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
        let embed_input = NoteStore::embed_text(&new_payload);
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
        let dim = embed.len();
        let row = VectorRow {
            id: summary.id.clone(),
            embedding: embed,
            payload: payload_json,
        };
        if let Err(e) = self.vec.upsert(NOTES_TABLE, &[row]) {
            self.last_status = Some(format!("pin: save failed: {e}"));
            return;
        }
        self.store.record_written(dim);
        self.last_status = Some(format!(
            "{} {}",
            if new_payload.pinned {
                "pinned"
            } else {
                "unpinned"
            },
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
        self.after_write();
    }

    fn handle_tag_filter_key(&mut self, code: KeyCode) {
        let Mode::TagFilter(buf) = &mut self.mode else {
            return;
        };
        match code {
            KeyCode::Esc | KeyCode::Enter => self.mode = Mode::Browse,
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
    }

    fn handle_category_filter_key(&mut self, code: KeyCode) {
        let Mode::CategoryFilter(buf) = &mut self.mode else {
            return;
        };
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
        let Mode::ExportPrompt(buf) = &mut self.mode else {
            return;
        };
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

    fn handle_attach_prompt_key(&mut self, code: KeyCode) {
        let Mode::AttachPrompt(buf) = &mut self.mode else {
            return;
        };
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => {
                let path = std::mem::take(buf);
                self.mode = Mode::Browse;
                self.attach_image_from_path(&path);
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
    }

    fn handle_detach_pending_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Char(c) if c.is_ascii_digit() => {
                self.mode = Mode::Browse;
                let idx = (c as u8 - b'0') as usize;
                self.detach_attachment(idx);
            }
            _ => self.mode = Mode::Browse,
        }
    }

    /// Load `path`, compute its sha256, store the bytes in
    /// `notes/images`, and append a `NoteAttachment` to the focused
    /// note's payload (then re-upsert). Best-effort: any error
    /// surfaces in the status line and the note is left untouched.
    fn attach_image_from_path(&mut self, path: &str) {
        let p = expand_tilde(path.trim());
        if p.as_os_str().is_empty() {
            self.last_status = Some("attach: needs a file path".into());
            return;
        }
        let bytes = match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) => {
                self.last_status = Some(format!("attach: read {}: {e}", p.display()));
                return;
            }
        };
        if bytes.len() > 8 * 1024 * 1024 {
            self.last_status = Some(format!(
                "attach: {} is {}KB | cap is 8MB",
                p.display(),
                bytes.len() / 1024
            ));
            return;
        }
        // Decode once to capture dimensions + mime hint. The bytes
        // are stored as-is — we never re-encode.
        let reader =
            match image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format() {
                Ok(r) => r,
                Err(e) => {
                    self.last_status = Some(format!("attach: format probe failed: {e}"));
                    return;
                }
            };
        let kind = reader
            .format()
            .map(|f| format!("image/{}", format!("{f:?}").to_lowercase()))
            .unwrap_or_else(|| "image/bin".to_string());
        let img = match reader.decode() {
            Ok(i) => i,
            Err(e) => {
                self.last_status = Some(format!("attach: decode failed: {e}"));
                return;
            }
        };
        let (w, h) = (img.width(), img.height());
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let digest = hasher.finalize();
        let id: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        if let Err(e) = self.kv.put(IMAGES_TABLE, id.as_bytes(), &bytes) {
            self.last_status = Some(format!("attach: kv put: {e}"));
            return;
        }
        let alt = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| id.clone());
        let bytes_len = bytes.len() as u64;
        let Some(note_id) = self.focused_note_id() else {
            self.last_status = Some("attach: no focused note".into());
            return;
        };
        let Some(mut payload) = self.details.get(&note_id).cloned() else {
            return;
        };
        // De-dup: if this image is already attached, just nudge alt.
        if payload.attachments.iter().any(|a| a.id == id) {
            self.last_status = Some(format!("attach: already attached ({alt})"));
            return;
        }
        payload.attachments.push(NoteAttachment {
            id: id.clone(),
            kind,
            alt: alt.clone(),
            width: w,
            height: h,
            bytes_len,
        });
        // Append an inline reference to the body so the renderer can
        // position the image. User can move this line via `e` (edit
        // mode) to place the image elsewhere in the note. Trailing
        // newline preserved so `e` puts the cursor on a fresh line.
        let img_ref = format!("![{alt}](kludge://image/{id})");
        if !payload.body_md.ends_with('\n') && !payload.body_md.is_empty() {
            payload.body_md.push('\n');
        }
        payload.body_md.push_str(&img_ref);
        payload.body_md.push('\n');
        payload.updated_at = now_secs();
        match self.reembed_and_upsert(&note_id, &payload) {
            Ok(()) => {
                self.last_status = Some(format!(
                    "attached {alt} ({w}x{h} | {} KB)",
                    bytes_len / 1024
                ));
            }
            Err(e) => {
                self.last_status = Some(format!("attach: upsert failed: {e}"));
            }
        }
    }

    /// Remove the Nth attachment from the focused note, re-upsert,
    /// and drop the cached `StatefulProtocol`. The KV row stays —
    /// future GC can sweep orphaned image rows.
    fn detach_attachment(&mut self, idx: usize) {
        let Some(note_id) = self.focused_note_id() else {
            return;
        };
        let Some(mut payload) = self.details.get(&note_id).cloned() else {
            return;
        };
        if idx >= payload.attachments.len() {
            self.last_status = Some(format!(
                "detach: index {idx} out of range (0..{})",
                payload.attachments.len()
            ));
            return;
        }
        let removed = payload.attachments.remove(idx);
        self.image_cache.remove(&removed.id);
        // Strip any inline references to this image from the body.
        // We match the full marker — anything else (alt mismatches,
        // surrounding text on the same line) we leave alone to be
        // conservative.
        let marker = format!("](kludge://image/{})", removed.id);
        payload.body_md = payload
            .body_md
            .lines()
            .filter(|line| !line.contains(&marker))
            .collect::<Vec<_>>()
            .join("\n");
        if !payload.body_md.is_empty() && !payload.body_md.ends_with('\n') {
            payload.body_md.push('\n');
        }
        payload.updated_at = now_secs();
        match self.reembed_and_upsert(&note_id, &payload) {
            Ok(()) => {
                self.last_status = Some(format!("detached {} ({})", removed.alt, removed.id));
            }
            Err(e) => {
                self.last_status = Some(format!("detach: upsert failed: {e}"));
            }
        }
    }

    fn focused_note_id(&self) -> Option<String> {
        self.notes.get(self.list_cursor).map(|n| n.id.clone())
    }

    /// Re-embed the note's text and upsert the vector row with the
    /// new payload. Shared by attach / detach since both mutate the
    /// payload but leave title + body unchanged (so the embedding
    /// CAN be reused, but re-embed keeps the code path uniform and
    /// safe against future text mutations).
    fn reembed_and_upsert(&mut self, id: &str, payload: &NotePayload) -> Result<(), String> {
        let embed_input = NoteStore::embed_text(payload);
        let embed = self
            .rt
            .block_on(async { self.embedder.embed(&embed_input).await })
            .map_err(|e| format!("embed: {e}"))?;
        let payload_json = serde_json::to_value(payload).map_err(|e| format!("serialize: {e}"))?;
        let dim = embed.len();
        let row = VectorRow {
            id: id.to_string(),
            embedding: embed,
            payload: payload_json,
        };
        self.vec
            .upsert(NOTES_TABLE, &[row])
            .map_err(|e| format!("upsert: {e}"))?;
        self.store.record_written(dim);
        self.details.insert(id.to_string(), payload.clone());
        self.detail = Some(payload.clone());
        self.after_write();
        Ok(())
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
            let body = compose_note_text(
                &p.title,
                &p.body_md,
                &p.tags,
                p.pinned,
                p.category.as_deref(),
            );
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
                format!(" | skipped {skipped}")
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
        let Mode::Filter(buf) = &mut self.mode else {
            return;
        };
        match code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => self.mode = Mode::Browse,
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
        self.refresh_fts();
    }

    fn handle_search_key(&mut self, k: &KeyEvent) {
        let Mode::Search(s) = &mut self.mode else {
            return;
        };
        // A Ctrl / Alt chord is not query text (zellij / AeroSpace own
        // them; a raw `\n` arrives as Ctrl+J).
        if matches!(k.code, KeyCode::Char(_))
            && k.modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        match k.code {
            KeyCode::Esc => self.mode = Mode::Browse,
            KeyCode::Enter => self.submit_search(),
            KeyCode::Backspace => {
                s.query.pop();
            }
            // Arrows only: `j` / `k` are query text (`jwt`, `kafka`).
            KeyCode::Down => {
                if !s.hits.is_empty() {
                    s.cursor = (s.cursor + 1).min(s.hits.len() - 1);
                }
            }
            KeyCode::Up => {
                s.cursor = s.cursor.saturating_sub(1);
            }
            KeyCode::Char(c) => s.query.push(c),
            _ => {}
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
        let category_filter = if let Mode::CategoryFilter(s) = &self.mode {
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
        // `/` with a text index: the full-text matches, best first.
        if let Some(f) = self.fts_current() {
            let by_id: HashMap<&str, &NoteSummary> =
                self.notes.iter().map(|n| (n.id.as_str(), n)).collect();
            return f
                .hits
                .iter()
                .filter_map(|(id, _)| by_id.get(id.as_str()).copied())
                .collect();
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
                Some(f) => n.tags.iter().any(|t| t.to_lowercase().contains(f)),
                None => true,
            })
            .filter(|n| match category_filter.as_deref() {
                Some(f) if f.is_empty() => true,
                Some(f) => n.category.to_lowercase().contains(f),
                None => true,
            })
            .collect()
    }

    fn render_list(&self, frame: &mut Frame, area: Rect) {
        let title = match &self.mode {
            Mode::Filter(s) => match self.fts_current() {
                Some(f) => format!("Notes | /{s} ({} full-text)", f.hits.len()),
                None => format!("Notes | /{s}"),
            },
            Mode::TagFilter(s) => format!("Notes | tag:{s}"),
            Mode::CategoryFilter(s) => format!("Notes | cat:{s}"),
            Mode::ExportPrompt(s) => format!("Notes | export -> {s}"),
            Mode::AttachPrompt(s) => format!("Notes | attach -> {s}"),
            Mode::DetachPending => "Notes | detach which? press 0-9".into(),
            Mode::Search(s) => {
                if s.in_flight {
                    format!("Notes | search {} (...)", s.query)
                } else if s.ran.as_deref() != Some(s.query.as_str()) {
                    format!("Notes | search {} (Enter searches)", s.query)
                } else if let Some(e) = &s.error {
                    format!("Notes | search {} (failed: {e})", s.query)
                } else {
                    format!("Notes | search {} ({} hits)", s.query, s.hits.len())
                }
            }
            _ => format!("Notes ({})", self.notes.len()),
        };
        // The tag / category / export / attach prompts are typed into
        // the title: the terminal cursor goes after it.
        let title_prompt = matches!(
            self.mode,
            Mode::TagFilter(_)
                | Mode::CategoryFilter(_)
                | Mode::ExportPrompt(_)
                | Mode::AttachPrompt(_)
        );
        if title_prompt {
            let col = 1 + Span::raw(title.as_str()).width();
            kludge_tab_api::place_cursor_at_col(frame, area, col);
        }
        let focused = matches!(self.focus, Pane::List);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style(focused));
        let snippets: HashMap<&str, &str> = self
            .fts_current()
            .map(|f| {
                f.hits
                    .iter()
                    .map(|(id, s)| (id.as_str(), s.as_str()))
                    .collect()
            })
            .unwrap_or_default();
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
                    spans.push(Span::styled("* ", Style::default().fg(Color::LightYellow)));
                }
                // A vault conflict copy, until it is edited.
                if n.conflict {
                    spans.push(Span::styled("! ", Style::default().fg(Color::LightRed)));
                }
                // A generated repo hub note.
                if hubs::is_hub(&n.tags) {
                    spans.push(Span::styled("@ ", Style::default().fg(Color::LightGreen)));
                }
                // Category prefix: dim magenta, slash-delimited
                // hierarchy. Notes without a category show no prefix
                // so uncategorized list rows stay clean.
                if !n.category.is_empty() {
                    spans.push(Span::styled(
                        format!("[{}] ", n.category),
                        Style::default().fg(Color::LightMagenta),
                    ));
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
                    format!("| {}", format_relative_ts(n.updated_at)),
                    dim,
                ));
                // A full-text match: where the words were found.
                if let Some(snip) = snippets.get(n.id.as_str()) {
                    spans.push(Span::styled(
                        format!("  ~ {snip}"),
                        dim.add_modifier(Modifier::ITALIC),
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let mut state = ListState::default();
        let cursor = match &self.mode {
            Mode::Search(s) => s.cursor,
            _ => self.list_cursor,
        };
        state.select(Some(cursor.min(items.len().saturating_sub(1))));
        let list = List::new(items).block(block).highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
        );
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_detail(&mut self, frame: &mut Frame, area: Rect) {
        let focused = matches!(self.focus, Pane::Detail);
        let (title, body, attachments): (String, String, Vec<NoteAttachment>) =
            match (&self.mode, self.detail.as_ref()) {
                (Mode::Search(s), _) if !s.hits.is_empty() => {
                    let h = &s.hits[s.cursor.min(s.hits.len() - 1)];
                    // Search-hit preview has no payload-side
                    // attachments yet — pull them from `details`
                    // if we have the full row cached.
                    let atts = self
                        .details
                        .get(&h.id)
                        .map(|p| p.attachments.clone())
                        .unwrap_or_default();
                    (h.title.clone(), h.snippet.clone(), atts)
                }
                (_, Some(d)) => (d.title.clone(), d.body_md.clone(), d.attachments.clone()),
                _ => return self.render_empty_detail(frame, area, focused),
            };
        let display_title = if title.is_empty() {
            "(untitled)".to_string()
        } else {
            title
        };
        // The body is a read-only vim viewer in browse mode; a note with
        // images keeps the inline image layout until the pane is focused.
        let segments = parse_body_segments(&body);
        let has_images = segments
            .iter()
            .any(|s| matches!(s, BodySegment::ImageRef { .. }));
        let viewer =
            matches!(self.mode, Mode::Browse) && self.detail.is_some() && (focused || !has_images);
        // Lay the note out for the pane first, so the title counts its
        // rendered rows.
        if viewer
            && !self.raw
            && let Some(md) = self.ensure_detail_md()
        {
            md.ensure(area.width.saturating_sub(2) as usize);
        }
        let kind = if self.raw { "raw" } else { "rendered" };
        let shown_title = match self.detail_front().filter(|_| viewer) {
            Some(pane) => format!(
                "{display_title}  L{}/{} {} {kind}",
                pane.view.cursor + 1,
                pane.doc.lines(),
                pane.view.mode_label()
            ),
            None => display_title.clone(),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(shown_title)
            .border_style(border_style(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        // The Links section (backlinks with their lines, Related) under
        // the body, when the pane has the room; the body takes the rest.
        let searching = matches!(&self.mode, Mode::Search(s) if !s.hits.is_empty());
        let want = if searching { 0 } else { self.links_height() };
        let cap = inner.height.saturating_mul(2) / 5;
        let links_h = want.min(cap);
        let (body_area, footer_area) = if links_h >= 2 && inner.height >= 8 {
            let chunks =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(links_h)]).split(inner);
            (chunks[0], Some(chunks[1]))
        } else {
            (inner, None)
        };

        // Parse the body into a sequence of `(Text, ImageRef)`
        // segments, then render each one in its own sub-rect so
        // images sit inline at the position the markdown declares.
        // `ratatui-image` widgets can't share a Paragraph with
        // text — they need their own area — so we stack segments
        // top-down. Bottom overflow is clipped with a `…` marker.
        if viewer {
            let known: BTreeSet<String> =
                self.notes.iter().map(|n| n.title.to_lowercase()).collect();
            if self.raw {
                if let Some(pane) = self.ensure_detail_pane() {
                    pane.render(
                        frame,
                        body_area,
                        focused,
                        false,
                        Some(&|_, text| wiki_segments(text, &known)),
                    );
                }
            } else if let Some(md) = self.ensure_detail_md() {
                // The markdown's own colours, `[[known]]` / `[[unknown]]`
                // links on top.
                md.render(
                    frame,
                    body_area,
                    focused,
                    Some(&|_, text| wiki_segments(text, &known)),
                );
            }
        } else {
            self.render_body_segments(frame, body_area, &segments, &attachments);
        }

        if let Some(rect) = footer_area {
            self.render_links(frame, rect);
        }
    }

    /// Walk the parsed body segments, layouting them top-down inside
    /// `area`. Each text segment renders as a wrapped Paragraph;
    /// each image segment claims a fixed block (IMG_ROWS for the
    /// image + 1 row caption). Attachments whose metadata is missing
    /// render as a single-line `[missing image: <id>]` placeholder.
    fn render_body_segments(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        segments: &[BodySegment],
        attachments: &[NoteAttachment],
    ) {
        use ratatui_image::StatefulImage;
        const IMG_ROWS: u16 = 10;
        let known_titles: BTreeSet<String> =
            self.notes.iter().map(|n| n.title.to_lowercase()).collect();
        let mut y = area.y;
        let bottom = area.y + area.height;
        for (i, seg) in segments.iter().enumerate() {
            if y >= bottom {
                if i < segments.len() {
                    // Tail too big — drop a marker on the last row.
                    let p = Paragraph::new(Span::styled(
                        format!("  ...{} more segment(s) clipped", segments.len() - i),
                        Style::default().fg(Color::DarkGray),
                    ));
                    let last = Rect {
                        x: area.x,
                        y: bottom.saturating_sub(1),
                        width: area.width,
                        height: 1,
                    };
                    frame.render_widget(p, last);
                }
                break;
            }
            match seg {
                BodySegment::Text(text) => {
                    let lines: Vec<Line<'static>> = if self.raw {
                        text.split('\n')
                            .map(|raw| highlight_wiki_links(raw, &known_titles))
                            .collect()
                    } else {
                        md_lines(text, area.width as usize, &known_titles)
                    };
                    // Estimate height: a wrapped Paragraph uses
                    // ⌈chars / width⌉ rows per line, but we don't
                    // have render-time width math here — use raw
                    // line count and let Paragraph wrap inside the
                    // area we allocate. Cap to remaining vertical
                    // room so we don't overshoot.
                    let want = lines.len() as u16;
                    let height = want.min(bottom - y).max(1);
                    let rect = Rect {
                        x: area.x,
                        y,
                        width: area.width,
                        height,
                    };
                    let p =
                        Paragraph::new(ratatui::text::Text::from(lines)).wrap(Wrap { trim: false });
                    frame.render_widget(p, rect);
                    y += height;
                }
                BodySegment::ImageRef { id, alt } => {
                    let att = attachments.iter().find(|a| a.id == *id);
                    let row_height = IMG_ROWS.min(bottom - y);
                    if row_height < 3 {
                        let p = Paragraph::new(Span::styled(
                            "  [image clipped]",
                            Style::default().fg(Color::DarkGray),
                        ));
                        frame.render_widget(
                            p,
                            Rect {
                                x: area.x,
                                y,
                                width: area.width,
                                height: 1,
                            },
                        );
                        y += 1;
                        continue;
                    }
                    let img_area = Rect {
                        x: area.x,
                        y,
                        width: area.width,
                        height: row_height.saturating_sub(1),
                    };
                    let caption_area = Rect {
                        x: area.x,
                        y: y + img_area.height,
                        width: area.width,
                        height: 1,
                    };
                    let id_key = id.clone();
                    if !self.image_cache.contains_key(&id_key) {
                        if let Some(proto) = self.decode_attachment(&id_key) {
                            self.image_cache.insert(id_key.clone(), proto);
                        }
                    }
                    if let Some(proto) = self.image_cache.get_mut(&id_key) {
                        frame.render_stateful_widget(StatefulImage::default(), img_area, proto);
                    } else {
                        let p = Paragraph::new(Span::styled(
                            format!("  [missing image: {id}]"),
                            Style::default().fg(Color::LightRed),
                        ));
                        frame.render_widget(p, img_area);
                    }
                    let caption_text = match att {
                        Some(a) => format!(
                            "  {} | {}x{} | {} KB",
                            if !alt.is_empty() {
                                alt.as_str()
                            } else {
                                a.alt.as_str()
                            },
                            a.width,
                            a.height,
                            a.bytes_len / 1024,
                        ),
                        None => format!("  {alt} | (orphan ref | {id})"),
                    };
                    frame.render_widget(
                        Paragraph::new(Span::styled(
                            caption_text,
                            Style::default().fg(Color::DarkGray),
                        )),
                        caption_area,
                    );
                    y += row_height;
                }
            }
        }
    }

    /// Decode a stored image into a `StatefulProtocol` via the
    /// tab's `Picker`. Returns None when the row is missing from
    /// the KV table or the bytes don't decode.
    fn decode_attachment(&self, id: &str) -> Option<ratatui_image::protocol::StatefulProtocol> {
        let bytes = self.kv.get(IMAGES_TABLE, id.as_bytes()).ok().flatten()?;
        let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()?;
        let img = reader.decode().ok()?;
        Some(self.picker.new_resize_protocol(img))
    }

    fn render_empty_detail(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title("Notes")
            .border_style(border_style(focused));
        let body = if self.notes.is_empty() {
            "No notes yet - press n to create one."
        } else {
            "Select a note on the left."
        };
        let p = Paragraph::new(body).block(block).wrap(Wrap { trim: false });
        frame.render_widget(p, area);
    }
}

/// The Notes view's own `Tab` surface; `impl Tab` routes to these or to
/// the embedded DB view.
impl NotesTab {
    fn notes_name(&self) -> &str {
        "Notes"
    }

    /// Merge async results here, every loop — never in `render`.
    fn notes_poll(&mut self) -> bool {
        let mut changed = self.drain_async();
        changed |= self.poll_features();
        if let Some(r) = self.launch.as_ref().and_then(Launch::poll) {
            self.launch = None;
            self.last_status = Some(match r {
                Ok(m) | Err(m) => m,
            });
            changed = true;
        }
        changed
    }

    fn notes_render(&mut self, frame: &mut Frame, area: Rect) {
        // If we're editing, the inline buffer takes over the whole tab
        // body (modal), on the terminal's own background like the Editor
        // tab. Restore the list/detail split when it closes.
        let edit_active = matches!(self.mode, Mode::Editing(_));
        if edit_active {
            kludge_tab_api::overlay::clear_plain(frame, area);
            if let Mode::Editing(state) = &mut self.mode {
                state.buffer.render_with_focus(frame, area, true);
            }
            self.render_autocomplete(frame, area);
            return;
        }
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(35), Constraint::Min(20)])
            .split(area);
        self.render_list(frame, cols[0]);
        let detail_area = cols[1];
        self.render_detail(frame, detail_area);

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
                kludge_tab_api::overlay::clear(frame, prompt_rect);
                frame.render_widget(p, prompt_rect);
                let col = " filter> ".len() + Span::raw(s.as_str()).width();
                kludge_tab_api::place_cursor_at_col(frame, prompt_rect, col);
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
            kludge_tab_api::overlay::clear(frame, prompt_rect);
            frame.render_widget(p, prompt_rect);
            let col = " vector> ".len() + Span::raw(s.query.as_str()).width();
            kludge_tab_api::place_cursor_at_col(frame, prompt_rect, col);
        }
        if let Mode::ImportPrompt(s) = &self.mode {
            let prompt_rect = Rect {
                x: cols[0].x + 1,
                y: cols[0].y + cols[0].height.saturating_sub(2),
                width: cols[0].width.saturating_sub(2),
                height: 1,
            };
            let p = Paragraph::new(Line::from(vec![
                Span::styled(
                    " import folder> ",
                    Style::default().bg(Color::LightMagenta).fg(Color::Black),
                ),
                Span::raw(s.clone()),
            ]));
            kludge_tab_api::overlay::clear(frame, prompt_rect);
            frame.render_widget(p, prompt_rect);
            let col = " import folder> ".len() + Span::raw(s.as_str()).width();
            kludge_tab_api::place_cursor_at_col(frame, prompt_rect, col);
        }
        match &self.mode {
            Mode::Trash(_) => self.render_trash(frame, area),
            Mode::Graph(_) => self.render_graph(frame, area),
            Mode::TemplatePick(_) => self.render_template_pick(frame, area),
            Mode::PurgeConfirm(_) => {
                let popup = centered_rect(50, 12, area);
                kludge_tab_api::overlay::clear(frame, popup);
                let block = Block::default()
                    .borders(Borders::ALL)
                    .title("purge for good?")
                    .border_style(Style::default().fg(Color::LightRed));
                let inner = block.inner(popup);
                frame.render_widget(block, popup);
                let p =
                    Paragraph::new("press y to delete the note for good, any other key to keep it")
                        .wrap(Wrap { trim: true });
                frame.render_widget(p, inner);
            }
            _ => {}
        }
    }

    fn notes_handle_event(&mut self, event: &Event) {
        // Editing mode: the Buffer takes every key (the `[[` popup first).
        if matches!(self.mode, Mode::Editing(_))
            && let Event::Key(k) = event
            && k.kind == KeyEventKind::Press
            && self.autocomplete_key(k)
        {
            return;
        }
        if let Mode::Editing(state) = &mut self.mode {
            let outcome = state.buffer.handle_event_closing_on_esc(event);
            match outcome {
                EditOutcome::Continue => {
                    self.update_autocomplete();
                    return;
                }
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
                            state.buffer.set_status_info(":export needs a path");
                        } else {
                            let body = state.buffer.text();
                            match export_buffer_to_path(arg, &body) {
                                Ok(path) => state
                                    .buffer
                                    .set_status_info(&format!("wrote {}", path.display())),
                                Err(e) => {
                                    state.buffer.set_status_info(&format!("export failed: {e}"))
                                }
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
                    self.complete = None;
                    self.finalize_edit(state, force);
                    return;
                }
            }
        }
        if let Event::Paste(text) = event {
            let line = kludge_tab_api::paste_line(text);
            match &mut self.mode {
                Mode::Filter(buf)
                | Mode::TagFilter(buf)
                | Mode::CategoryFilter(buf)
                | Mode::ExportPrompt(buf)
                | Mode::AttachPrompt(buf)
                | Mode::ImportPrompt(buf) => buf.push_str(&line),
                Mode::Search(s) => s.query.push_str(&line),
                Mode::Graph(g) if g.typing => g.filter.push_str(&line),
                _ => {}
            }
            self.refresh_fts();
            return;
        }
        let Event::Key(k) = event else { return };
        if k.kind != KeyEventKind::Press {
            return;
        }
        // `<leader> d`: the shell replays a non-chord leader to the tab,
        // then the key - the leader arms, the next key decides.
        if matches!(self.mode, Mode::Browse) {
            let plain = !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
            if plain && k.code == KeyCode::Char(self.leader) {
                self.leader_armed = true;
                return;
            }
            if std::mem::take(&mut self.leader_armed) && plain && k.code == KeyCode::Char('d') {
                self.open_daily();
                return;
            }
        }
        if self.notes_viewer_focused() && self.detail_view_key(k) {
            return;
        }
        if matches!(self.mode, Mode::Browse) && self.focus == Pane::Links {
            return self.handle_links_key(k.code);
        }
        match &self.mode {
            Mode::Browse => self.handle_browse_key(k.code),
            Mode::Filter(_) => self.handle_filter_key(k.code),
            Mode::Search(_) => self.handle_search_key(k),
            Mode::ImportPrompt(_) => self.handle_import_prompt_key(k.code),
            Mode::Trash(_) => self.handle_trash_key(k.code),
            Mode::PurgeConfirm(_) => self.handle_purge_key(k.code),
            Mode::Graph(_) => self.handle_graph_key(k.code),
            Mode::TemplatePick(_) => self.handle_template_key(k.code),
            Mode::TagFilter(_) => self.handle_tag_filter_key(k.code),
            Mode::CategoryFilter(_) => self.handle_category_filter_key(k.code),
            Mode::ExportPrompt(_) => self.handle_export_prompt_key(k.code),
            Mode::AttachPrompt(_) => self.handle_attach_prompt_key(k.code),
            Mode::DetachPending => self.handle_detach_pending_key(k.code),
            Mode::Editing(_) => unreachable!(),
        }
    }

    fn notes_captures_input(&self) -> bool {
        // Browse-mode key handling is keyed off plain chars (`n`, `e`,
        // `/`, `\`, `d`) — all of which collide with the global
        // shortcuts (`i` to focus chat, `1`..`9` to switch tabs, etc.)
        // are *not* in our set, so browse mode does NOT capture. Once
        // the user enters any modal (edit / filter / search / delete
        // confirm) we capture everything until they exit.
        !matches!(self.mode, Mode::Browse)
    }

    fn notes_take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn notes_hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.mode {
            Mode::Editing(_) => vec![
                (":wq", "save & close"),
                ("Esc", "close if clean"),
                (":q!", "discard"),
                (":export", "write .md"),
            ],
            Mode::Filter(_) => vec![("Esc", "cancel"), ("Enter", "keep filter")],
            Mode::TagFilter(_) => vec![("Esc", "cancel"), ("Enter", "keep filter")],
            Mode::CategoryFilter(_) => vec![("Esc", "cancel"), ("Enter", "keep filter")],
            Mode::ExportPrompt(_) => vec![("Esc", "cancel"), ("Enter", "export here")],
            Mode::AttachPrompt(_) => vec![("Esc", "cancel"), ("Enter", "attach")],
            Mode::DetachPending => vec![("0-9", "remove Nth"), ("Esc", "cancel")],
            Mode::Search(_) => vec![("Enter", "run search"), ("Esc", "cancel")],
            Mode::ImportPrompt(_) => vec![("Esc", "cancel"), ("Enter", "import")],
            Mode::Trash(_) => vec![("r", "restore"), ("x", "purge"), ("Esc", "back")],
            Mode::PurgeConfirm(_) => vec![("y", "purge"), ("other", "keep")],
            Mode::Graph(_) => vec![("Enter", "jump"), ("/", "filter"), ("Esc", "back")],
            Mode::TemplatePick(_) => vec![("Enter", "pick"), ("Esc", "cancel")],
            _ => vec![
                ("n", "new"),
                ("e", "edit"),
                ("d", "trash"),
                ("f", "follow [[link]]"),
                ("G", "graph"),
                ("T", "trash list"),
                ("b", "links"),
                ("I", "import folder"),
                ("L", "load embedder"),
                ("<leader> d", "daily note"),
                ("i", "attach image"),
                ("a", "detach"),
                ("P", "pin"),
                ("t", "tag filter"),
                ("C", "category filter"),
                ("E", "export all"),
                ("/", "filter"),
                ("s", "vector search"),
                ("r", "raw / rendered"),
                ("O", "md viewer"),
            ],
        }
    }

    fn notes_help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Notes tab - browse",
                bindings: vec![
                    ("j/k", "Move cursor"),
                    ("h/l", "Focus list / detail"),
                    (
                        "detail: h j k l w b e 0 $ gg G { } % v V y yy Y / ? n N",
                        "The detail is a read-only vim viewer over the body (Enter edits; h at column 0 / Esc back; digits are counts there)",
                    ),
                    ("g / End", "Top / bottom of the list (G is the graph)"),
                    (
                        "n",
                        "New note (from the list); with notes in the [notes] templates category, a template picker first",
                    ),
                    ("e", "Edit selected (from the list; Enter in the detail)"),
                    ("d", "Move the note to the trash (T lists it)"),
                    ("R", "Reload from store (and sync the vault)"),
                    (
                        "/",
                        "Full-text search: titles, bodies, tags (ranked, with a snippet)",
                    ),
                    ("t", "Filter by tag substring"),
                    (
                        "C",
                        "Filter by category substring (set `category:` in front-matter to assign)",
                    ),
                    ("s", "Vector search prompt"),
                    ("r", "The detail: raw markdown / rendered (the default)"),
                    (
                        "O",
                        "Open the note (exported to a temp .md) in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
                    ),
                ],
            },
            HelpSection {
                title: "Notes tab - links",
                bindings: vec![
                    (
                        "f",
                        "Follow a link: from the list the first that resolves, from the detail the one under the cursor",
                    ),
                    (
                        "gf",
                        "In the detail: follow the link under the cursor (as f)",
                    ),
                    (
                        "[[Title]] [[Title#Heading]] [[Title|alias]]",
                        "Note links: the note, at a heading; the alias is the text shown",
                    ),
                    (
                        "[[path/to/file.rs]] [[file.rs#symbol]]",
                        "Code links: the file (from the workspace root, or the one indexed file ending so), at the symbol's declaration - opens the Editor",
                    ),
                    (
                        "b",
                        "The Links section: backlinks (the linking note and line), Related notes and code; j / k, Enter opens, h / Esc back",
                    ),
                    (
                        "L",
                        "Load the embedder: Related (8 nearest notes, 8 nearest code chunks) runs only while it is resident",
                    ),
                    (
                        "G",
                        "The link graph: the note's neighbourhood two levels deep; Enter jumps, / filters",
                    ),
                    (
                        "[[ (editing)",
                        "Autocomplete note titles and workspace files: Tab / Down, S-Tab / Up, Enter completes, Esc closes",
                    ),
                ],
            },
            HelpSection {
                title: "Notes tab - decisions, code, repo hubs",
                bindings: vec![
                    (
                        "[[repo:path#symbol]]",
                        "A repo-qualified code link (kludge:crates/x/src/lib.rs#run): resolved through the code index's symbols, the workspace file as the fallback; the repo prefix is optional",
                    ),
                    (
                        "[[file# (editing)",
                        "After # on a code link: the file's symbols from the code index",
                    ),
                    (
                        "n -> decision",
                        "The built-in decision template (Context / Options considered / Decision / Consequences / Links), tagged decision, filed under [notes] decisions_category; a template titled decision of your own wins",
                    ),
                    (
                        "<leader> t d (Editor)",
                        "A decision note for the symbol under the cursor: the code link filled in, tagged repo:<name>",
                    ),
                    (
                        "<leader> t n (Editor)",
                        "The notes linking the symbol or file under the cursor (notes/code_links); Enter opens one at its line",
                    ),
                    (
                        "@ repo: <name>",
                        "A repo hub note, generated from the code index after each index run (languages, layout, entry points, dependencies, decisions); everything from ## Notes on is yours and kept",
                    ),
                    (
                        "G: * -> <- @ # ?",
                        "Graph rows: the note, links out / in, a hub note, code (its uses / used by below it), a missing note; 1 / 2 / 3 the depth, Enter on # opens the Editor",
                    ),
                    (
                        "kludge notes add --title <t> [--template decision] [--link <repo:path#sym>]...",
                        "A note from the command line (--tag, --category, --body-file <f>|-); through the server when one runs",
                    ),
                ],
            },
            HelpSection {
                title: "Notes tab - trash, templates, daily",
                bindings: vec![
                    ("d", "Move the note to the trash"),
                    (
                        "T",
                        "The trash: r / Enter restore, x purge (y confirms), Esc back",
                    ),
                    (
                        "[notes] trash_days",
                        "Trashed notes older than this are purged when the tab starts (30; 0 = never)",
                    ),
                    (
                        "n",
                        "With templates ([notes] templates = category, default templates): pick one, (blank) first",
                    ),
                    (
                        "{{date}} {{time}} {{title}}",
                        "Expanded in a template (YYYY-MM-DD, HH:MM, the new title)",
                    ),
                    (
                        "<leader> d",
                        "Today's note Daily/YYYY-MM-DD in the editor (the template titled daily seeds a new one)",
                    ),
                ],
            },
            HelpSection {
                title: "Notes tab - import and vault",
                bindings: vec![
                    (
                        "I",
                        "Import a folder (.md / .markdown / .txt; category from the folder path; images attached; a re-import updates, never duplicates)",
                    ),
                    (
                        "kludge notes import <dir> [--category-from-path] [--dry-run]",
                        "The same from the command line, with a per-file report",
                    ),
                    (
                        "[notes] vault",
                        "Every note also a file <vault>/<category>/<slug>.md, synced both ways on a worker; a conflict keeps both (<title> (disk), flagged !)",
                    ),
                ],
            },
            HelpSection {
                title: "Notes tab - edit",
                bindings: vec![
                    (
                        "vim motions",
                        "edtui inside the popup - counts, operators, text objects, `.`, `U` redo (the Editor help lists them)",
                    ),
                    (":wq", "Save and close"),
                    (
                        "Esc",
                        "Insert/visual -> normal; in normal mode, close if clean (as :q)",
                    ),
                    (":q!", "Discard"),
                ],
            },
            HelpSection {
                title: "Notes tab - image attachments",
                bindings: vec![
                    (
                        "i",
                        "Prompt for a file path; attach as image to the focused note",
                    ),
                    (
                        "a",
                        "Detach (from the list): opens a digit prompt (`0`-`9` removes the Nth)",
                    ),
                    (
                        "(render)",
                        "Decoded thumbnails stack at the bottom of the detail pane; each row shows alt | dimensions | size | mime.",
                    ),
                    (
                        "(storage)",
                        "Bytes live in `notes/images` KV table keyed by sha256; payload row carries metadata only - no blob column needed.",
                    ),
                    (
                        "(cap)",
                        "8MB per image; non-image files rejected at decode.",
                    ),
                ],
            },
        ]
    }

    /// The notes view's "Here" table for its mode, and its title.
    fn notes_here(&self) -> (&'static str, &'static [kludge_tab_api::HereKey]) {
        match self.mode {
            Mode::Editing(_) => ("Here: editing a note", NOTES_EDIT_HERE),
            Mode::Filter(_) | Mode::TagFilter(_) | Mode::CategoryFilter(_) => {
                ("Here: filter", NOTES_FILTER_HERE)
            }
            Mode::Search(_) => ("Here: vector search", NOTES_SEARCH_HERE),
            Mode::PurgeConfirm(_) => ("Here: purge?", NOTES_PURGE_HERE),
            Mode::ExportPrompt(_) | Mode::AttachPrompt(_) | Mode::ImportPrompt(_) => {
                ("Here: path prompt", NOTES_PROMPT_HERE)
            }
            Mode::DetachPending => ("Here: detach an image", NOTES_DETACH_HERE),
            Mode::Trash(_) => ("Here: trash", NOTES_TRASH_HERE),
            Mode::Graph(_) => ("Here: link graph", NOTES_GRAPH_HERE),
            Mode::TemplatePick(_) => ("Here: pick a template", NOTES_TEMPLATE_HERE),
            Mode::Browse if self.focus == Pane::Links => ("Here: links", NOTES_LINKS_HERE),
            Mode::Browse if self.notes_viewer_focused() => ("Here: note detail", NOTES_DETAIL_HERE),
            Mode::Browse => ("Here: browse", NOTES_BROWSE_HERE),
        }
    }

    fn notes_chat_context(&self) -> Option<ChatContext> {
        let summary = match &self.mode {
            Mode::Search(s) => format!(
                "notes tab | vector search '{}' | {} hits",
                s.query,
                s.hits.len()
            ),
            _ => format!("notes tab | {} note(s)", self.notes.len()),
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

/// The Notes view's "Here" keys per mode: `(key, short, full)`.
const NOTES_BROWSE_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Cursor in the list"),
    ("h / l", "list / detail", "Focus the list / the detail pane"),
    (
        "b",
        "links",
        "Focus the Links section (backlinks with their lines, Related notes and code)",
    ),
    (
        "n",
        "new",
        "A new note (inline vim editor); with notes in the [notes] templates category, pick a template first",
    ),
    ("e", "edit", "Edit the selected note"),
    (
        "d",
        "trash",
        "Move the note to the trash (T lists it, r there restores)",
    ),
    (
        "T",
        "trash list",
        "The trash: r / Enter restore, x purge for good; purged after [notes] trash_days",
    ),
    (
        "/",
        "full text",
        "Full-text search over titles, bodies and tags, best match first, a snippet on each row",
    ),
    (
        "t / C",
        "tag / category",
        "Filter by tag / by category path",
    ),
    ("s", "search", "Vector search over every note"),
    (
        "f",
        "follow link",
        "Follow the first [[link]] that resolves: [[Title]], [[Title#Heading]], [[Title|alias]], or code - [[path/file.rs]], [[file.rs#symbol]] open the Editor at the line",
    ),
    (
        "G",
        "graph",
        "The note's link graph, two levels deep (links out -> and in <-): Enter jumps, / filters",
    ),
    (
        "L",
        "load embedder",
        "Load the embedder so the Related section runs (it only runs while the embedder is resident)",
    ),
    (
        "<leader> d",
        "daily note",
        "Today's note, Daily/YYYY-MM-DD, in the editor - from the template titled daily when there is one",
    ),
    (
        "I",
        "import folder",
        "Import a folder of .md / .markdown / .txt: category from the folder path, front matter, images, links; a re-import updates",
    ),
    (
        "i / a",
        "attach / detach",
        "Attach an image file; a then 0-9 removes the Nth (from the list)",
    ),
    ("P", "pin", "Pin the note to the top"),
    (
        "E",
        "export",
        "Write every note as <slug>.md into a directory",
    ),
    (
        "R",
        "reload",
        "Re-read the notes from the store (and sync the vault)",
    ),
    (
        "r",
        "raw / rendered",
        "The detail: the raw markdown / the rendered view",
    ),
    (
        "O",
        "md viewer",
        "Open the note (a temp .md) in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
    ),
    ("g / End", "top / bottom", "The first / the last note"),
];

/// The detail pane: a read-only vim viewer over the body.
const NOTES_DETAIL_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "h j k l w b e 0 $",
        "move",
        "vim motions over the note (read-only; W B E ^ too, counts: 3j)",
    ),
    (
        "gg G { } % PgUp PgDn zz",
        "jump",
        "Top / bottom, paragraphs, the matching bracket, a page, centre",
    ),
    (
        "v V y yy Y",
        "copy",
        "Select chars / lines and copy; the line; the whole note (\"a: a register)",
    ),
    (
        "/ ? n N",
        "search",
        "Search the note forward / back; next / previous",
    ),
    (
        "f / gf",
        "follow link",
        "Follow the [[link]] under the cursor (else the nearest on its line): a note, #heading, |alias, file.rs, file.rs#symbol (the Editor at the line)",
    ),
    ("Enter", "edit", "Edit the note (inline vim editor)"),
    (
        "r",
        "raw / rendered",
        "The raw markdown / the rendered view",
    ),
    (
        "O",
        "md viewer",
        "Open the note (a temp .md) in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
    ),
    (
        "P / t / C / s / T / L",
        "note keys",
        "Pin, tag / category filter, search, the trash, load the embedder",
    ),
    ("h at col 0 / Esc", "back", "Back to the list"),
];

/// The Links section under the detail.
const NOTES_LINKS_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Through the backlinks (the linking note and line), the related notes, the related code",
    ),
    (
        "Enter",
        "open",
        "A backlink: its note at the linking line; a related note: select it; related code: the Editor at the chunk",
    ),
    (
        "L",
        "load embedder",
        "Load the embedder: Related (the 8 nearest notes and code chunks) runs only while it is resident",
    ),
    ("h / Esc / b", "back", "Back to the list"),
];

const NOTES_EDIT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "i / a / o",
        "insert",
        "Insert mode (vim motions in normal mode)",
    ),
    (
        "[[",
        "link complete",
        "Typing [[ lists note titles and workspace files: Tab / Down next, S-Tab / Up previous, Enter completes and closes the ]], Esc closes the list",
    ),
    (":wq", "save", "Save (re-embedded) and close"),
    (
        "Esc",
        "normal / close",
        "Insert -> normal; in normal mode close when clean",
    ),
    (":q!", "discard", "Close without saving"),
    (":export", "write .md", "Write the note as a markdown file"),
];

const NOTES_FILTER_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "narrow",
        "The list narrows as you type (`/`: full text over titles and bodies, every word as a prefix)",
    ),
    ("Enter", "keep", "Keep the filter and go back to the list"),
    ("Esc", "clear", "Clear the filter"),
];

const NOTES_SEARCH_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "query",
        "What to search for (by meaning, not substring)",
    ),
    (
        "Enter",
        "search",
        "Run the vector search (the title says Enter searches until it has run; a failure shows its reason there)",
    ),
    ("Up / Down", "move", "Through the hits"),
    ("Esc", "cancel", "Back to the list"),
];

const NOTES_PURGE_HERE: &[kludge_tab_api::HereKey] = &[
    ("y", "purge", "Delete the trashed note for good"),
    ("any other key", "keep", "Keep it in the trash"),
];

const NOTES_PROMPT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "path",
        "A directory (export), an image file (attach) or a folder to import (I; ~ and relative paths work)",
    ),
    ("Enter", "go", "Export / attach / import"),
    ("Esc", "cancel", "Back to the list"),
];

const NOTES_DETACH_HERE: &[kludge_tab_api::HereKey] = &[
    ("0-9", "remove Nth", "Remove the Nth attachment of the note"),
    ("Esc", "cancel", "Back"),
];

const NOTES_TRASH_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Through the trashed notes, newest first"),
    (
        "r / Enter",
        "restore",
        "Restore the note (re-embedded, back in the list)",
    ),
    ("x", "purge", "Delete it for good (y confirms)"),
    ("Esc / T", "back", "Back to the list"),
];

const NOTES_GRAPH_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Through the tree: -> links out, <- links in, @ a repo hub note, # code (its uses / used by below it), ? a missing note",
    ),
    (
        "Enter",
        "jump",
        "A note: select it in the list; a # code row: open it in the Editor at its line",
    ),
    (
        "1 / 2 / 3",
        "depth",
        "How many levels the tree shows (2 when it opens)",
    ),
    (
        "/",
        "filter",
        "Keep rows whose title holds the text (and their parents); Enter keeps, Esc clears",
    ),
    ("Esc / G", "back", "Back to the list"),
];

const NOTES_TEMPLATE_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "(blank), then decision (built-in, unless you have your own), then each template",
    ),
    (
        "Enter",
        "pick",
        "A new note from it ({{date}}, {{time}}, {{title}} expand); (blank) is an empty note",
    ),
    ("Esc", "cancel", "Back to the list"),
];

/// `1` / `2` (and `]` / `[`) between the views, the Notes | DB keys the
/// Here section adds while nothing is typed.
const VIEWS_HERE: &[(&str, &str)] = &[("1 / 2", "Notes / DB view"), ("] / [", "cycle the views")];

/// `1` / `2` (and `]` / `[`) between the views, and the one-line
/// `1 Notes | 2 DB` header - the Cloud tab's pattern.
const VIEWS_HELP: (&str, &str) = (
    "1 / 2  ] / [",
    "Switch the view: 1 Notes | 2 DB (the DB browser); ] / [ cycle. 3..9 still jump kludge tabs",
);

impl NotesTab {
    /// Embed `db` (the DB browser) as the tab's second view.
    pub fn with_db_view(mut self, db: Box<dyn Tab>) -> Self {
        self.db = Some(db);
        self
    }

    /// The view in front.
    pub fn view(&self) -> NotesView {
        self.view
    }

    /// The embedded DB view (tests, downcasts).
    pub fn db_view_mut(&mut self) -> Option<&mut Box<dyn Tab>> {
        self.db.as_mut()
    }

    fn set_view(&mut self, view: NotesView) {
        if view == NotesView::Db && self.db.is_none() {
            return;
        }
        self.view = view;
        if view == NotesView::Db {
            self.db_seen = true;
        }
    }

    /// The view in front has a vim viewer focused that wants digit `c`
    /// as a count.
    fn front_viewer_claims(&self, c: char) -> bool {
        match self.db_front() {
            Some(db) => db.claims_digit_key(c),
            None => self.notes_viewer_focused(),
        }
    }

    /// The DB view, while it is the one in front.
    fn db_front(&self) -> Option<&dyn Tab> {
        match self.view {
            NotesView::Db => self.db.as_deref(),
            NotesView::Notes => None,
        }
    }

    fn render_views_header(&self, frame: &mut Frame, area: Rect) {
        let on = Style::default()
            .fg(Color::LightMagenta)
            .add_modifier(Modifier::BOLD);
        let off = Style::default().fg(Color::DarkGray);
        let (n, d) = match self.view {
            NotesView::Notes => (on, off),
            NotesView::Db => (off, on),
        };
        let line = Line::from(vec![
            Span::raw(" "),
            Span::styled("1 Notes", n),
            Span::styled(" | ", off),
            Span::styled("2 DB", d),
        ]);
        frame.render_widget(Paragraph::new(line), area);
    }
}

impl Tab for NotesTab {
    fn name(&self) -> &str {
        self.notes_name()
    }

    fn poll(&mut self) -> bool {
        let mut changed = self.notes_poll();
        if (self.view == NotesView::Db || self.db_seen)
            && let Some(db) = self.db.as_mut()
        {
            changed |= db.poll();
        }
        changed
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        if self.db.is_none() {
            return self.notes_render(frame, area);
        }
        let [head, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        self.render_views_header(frame, head);
        match (self.view, self.db.as_mut()) {
            (NotesView::Db, Some(db)) => db.render(frame, body),
            _ => self.notes_render(frame, body),
        }
    }

    fn handle_event(&mut self, event: &Event) {
        // `1` / `2` pick a view and `]` / `[` cycle them, while the view
        // in front isn't taking every key (a filter, an editor, a popup).
        // Shift is allowed: terminals report some of these with it.
        if self.db.is_some()
            && !self.captures_input()
            && let Event::Key(k) = event
            && k.kind != KeyEventKind::Release
            && !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && let KeyCode::Char(c @ ('1' | '2' | ']' | '[')) = k.code
            && !(matches!(c, '1' | '2') && self.front_viewer_claims(c))
        {
            let view = match c {
                '1' => NotesView::Notes,
                '2' => NotesView::Db,
                // Two views: either direction is the other one.
                _ => match self.view {
                    NotesView::Notes => NotesView::Db,
                    NotesView::Db => NotesView::Notes,
                },
            };
            self.set_view(view);
            return;
        }
        match (self.view, self.db.as_mut()) {
            (NotesView::Db, Some(db)) => db.handle_event(event),
            _ => self.notes_handle_event(event),
        }
    }

    fn shed_caches(&mut self) {
        self.image_cache.clear();
        if let Some(db) = self.db.as_mut() {
            db.shed_caches();
        }
    }

    fn config_changed(&mut self, config: &Arc<kludge_config::Config>) {
        self.markdown_viewer = config.ui.markdown_viewer.clone();
        self.leader = config.editor.leader_char();
        self.apply_notes_config(&config.notes);
        if let Some(db) = self.db.as_mut() {
            db.config_changed(config);
        }
    }

    fn profile_changed(&mut self, name: &str) {
        if let Some(db) = self.db.as_mut() {
            db.profile_changed(name);
        }
    }

    fn captures_input(&self) -> bool {
        match self.db_front() {
            Some(db) => db.captures_input(),
            None => self.notes_captures_input(),
        }
    }

    /// The DB view's answer while it is in front; the Notes view captures
    /// only to type (an editor, a filter, a prompt), so never there.
    fn allows_leader(&self) -> bool {
        self.db_front().is_some_and(|db| db.allows_leader())
    }

    /// `1` / `2` are the views while nothing is being typed (`3`..`9`
    /// still jump kludge tabs).
    fn claims_digit_key(&self, c: char) -> bool {
        // The graph's depth keys while it is up.
        if self.db_front().is_none() && matches!(self.mode, Mode::Graph(_)) {
            return matches!(c, '1' | '2' | '3');
        }
        // A viewer in front (the note's detail, the DB's) takes digits as
        // counts.
        self.front_viewer_claims(c)
            || (self.db.is_some() && !self.captures_input() && matches!(c, '1' | '2'))
    }

    fn claims_help_key(&self) -> bool {
        // ... and `?` as its backward search.
        match self.db_front() {
            Some(db) => db.claims_help_key(),
            None => self.notes_viewer_focused(),
        }
    }

    /// `<leader> d` (the daily note) while the notes are in front and
    /// browsing.
    fn leader_rows(&self) -> Vec<(&'static str, &'static str)> {
        if self.db_front().is_none() && matches!(self.mode, Mode::Browse) {
            vec![("d", "daily note")]
        } else {
            Vec::new()
        }
    }

    /// `new:decision:<repo>:<path>#<symbol>` (the editor's `<leader> t d`)
    /// and `note:<id>:<line>` (its `<leader> t n`).
    fn open_target(&mut self, target: &str) {
        self.set_view(NotesView::Notes);
        self.open_notes_target(target);
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        if let Some(a) = self.notes_take_pending_action() {
            return Some(a);
        }
        self.db.as_mut().and_then(|db| db.take_pending_action())
    }

    fn after_resume(&mut self, success: bool) {
        // Back from the markdown viewer `O` ran: a failed exit says so.
        if let Some(name) = self.viewer_running.take() {
            if !success {
                self.last_status = Some(format!("{name} exited with an error"));
            }
        } else if let Some(db) = self.db.as_mut() {
            db.after_resume(success);
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut v = match self.db_front() {
            Some(db) => db.hints(),
            None => self.notes_hints(),
        };
        if self.db.is_some() && !self.captures_input() {
            v.push(("1/2", "notes / db"));
        }
        v
    }

    /// The view in front's keys, plus `1/2` (the views) while nothing is
    /// typed.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        let mut v = match self.db_front() {
            Some(db) => db.hint_row(),
            None => kludge_tab_api::here_hints(self.notes_here().1),
        };
        if self.db.is_some() && !self.captures_input() {
            v.push(("1/2", "views"));
        }
        v
    }

    /// The `?` modal's Here section: the view in front's, plus the view
    /// keys while nothing is typed.
    fn help_here(&self) -> HelpSection {
        let mut h = match self.db_front() {
            Some(db) => db.help_here(),
            None => {
                let (title, rows) = self.notes_here();
                kludge_tab_api::here_section(title, rows)
            }
        };
        if self.db.is_some() && !self.captures_input() {
            h.bindings.extend_from_slice(VIEWS_HERE);
        }
        h
    }

    /// The view in front's sections first, then the other's, so the
    /// chat's help text knows both.
    fn help_sections(&self) -> Vec<HelpSection> {
        let Some(db) = self.db.as_deref() else {
            return self.notes_help_sections();
        };
        let views = HelpSection {
            title: "Notes tab - views",
            bindings: vec![VIEWS_HELP],
        };
        let (mut a, b) = match self.view {
            NotesView::Db => (db.help_sections(), self.notes_help_sections()),
            NotesView::Notes => (self.notes_help_sections(), db.help_sections()),
        };
        a.push(views);
        a.extend(b);
        a
    }

    fn chat_context(&self) -> Option<ChatContext> {
        match self.db_front() {
            Some(db) => db.chat_context(),
            None => self.notes_chat_context(),
        }
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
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
    /// A vault file's note id.
    id: Option<String>,
    title: Option<String>,
    tags: Option<Vec<String>>,
    pinned: Option<bool>,
    /// Three-state field: `None` means "absent from front-matter,
    /// preserve existing"; `Some(None)` means "the user typed
    /// `category:` with no value — clear it"; `Some(Some(s))` is a
    /// real category path.
    category: Option<Option<String>>,
    /// `generated: true`: a repo hub note's vault file.
    generated: Option<bool>,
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
            "id" => {
                let id = value.trim_matches(|c: char| c == '"' || c == '\'');
                fm.id = (!id.is_empty()).then(|| id.to_string());
            }
            "title" => {
                fm.title = Some(
                    value
                        .trim_matches(|c: char| c == '"' || c == '\'')
                        .to_string(),
                );
            }
            "tags" => {
                fm.tags = Some(parse_tags_value(value));
            }
            "generated" => {
                fm.generated = Some(matches!(
                    value.to_ascii_lowercase().as_str(),
                    "true" | "yes" | "1"
                ));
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
            "category" => {
                let cleaned = value
                    .trim_matches(|c: char| c == '"' || c == '\'')
                    .trim_matches('/')
                    .trim()
                    .to_string();
                fm.category = Some(if cleaned.is_empty() {
                    None
                } else {
                    Some(cleaned)
                });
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
    let inner = raw.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|s| {
            s.trim()
                .trim_matches(|c: char| c == '"' || c == '\'')
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Compose a front-matter block from the payload metadata, ahead
/// of the body text. Used by `compose_note_text` so tags / pinned /
/// category state round-trip through the inline editor.
fn render_frontmatter(tags: &[String], pinned: bool, category: Option<&str>) -> String {
    let has_category = matches!(category, Some(c) if !c.is_empty());
    if tags.is_empty() && !pinned && !has_category {
        return String::new();
    }
    let mut out = String::from("---\n");
    if let Some(c) = category.filter(|s| !s.is_empty()) {
        out.push_str(&format!("category: {c}\n"));
    }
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
/// One piece of a note body after splitting on inline image refs.
/// Pure text (possibly multi-line) renders as a wrapped Paragraph;
/// `ImageRef` claims its own vertical block.
enum BodySegment {
    Text(String),
    ImageRef { id: String, alt: String },
}

/// Parse a note body into alternating Text and ImageRef segments.
/// Inline images use markdown-image syntax with a `kludge://image/`
/// URL scheme:
///
/// ```text
/// ![alt text](kludge://image/<id>)
/// ```
///
/// Only references that appear *on their own line* (possibly with
/// leading whitespace) become standalone image blocks. Inline refs
/// embedded inside a sentence stay as plain text — they'd need
/// custom paragraph layout to render mid-line and that's out of
/// today's scope.
fn parse_body_segments(body: &str) -> Vec<BodySegment> {
    let mut out: Vec<BodySegment> = Vec::new();
    let mut text_buf = String::new();
    for line in body.split('\n') {
        if let Some((alt, id)) = parse_image_line(line) {
            if !text_buf.is_empty() {
                // Trim trailing newline so the Paragraph doesn't add
                // a blank row before the image.
                while text_buf.ends_with('\n') {
                    text_buf.pop();
                }
                if !text_buf.is_empty() {
                    out.push(BodySegment::Text(std::mem::take(&mut text_buf)));
                } else {
                    text_buf.clear();
                }
            }
            out.push(BodySegment::ImageRef { id, alt });
        } else {
            text_buf.push_str(line);
            text_buf.push('\n');
        }
    }
    if !text_buf.is_empty() {
        while text_buf.ends_with('\n') {
            text_buf.pop();
        }
        if !text_buf.is_empty() {
            out.push(BodySegment::Text(text_buf));
        }
    }
    out
}

/// Recognise `![alt](kludge://image/<id>)` on its own line (leading
/// whitespace tolerated). Returns `(alt, id)` on match.
fn parse_image_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("![")?;
    let alt_end = rest.find("](")?;
    let alt = rest[..alt_end].to_string();
    let after = &rest[alt_end + 2..];
    let url_end = after.find(')')?;
    let url = &after[..url_end];
    let after_close = after[url_end + 1..].trim();
    if !after_close.is_empty() {
        // Trailing garbage on the same line — treat as prose so the
        // user sees what they wrote.
        return None;
    }
    let id = url.strip_prefix("kludge://image/")?;
    if id.is_empty() {
        return None;
    }
    Some((alt, id.to_string()))
}

/// `text` rendered as markdown for `width` columns, `[[known]]` /
/// `[[unknown]]` links coloured on top (the image layout's text runs).
fn md_lines(text: &str, width: usize, known_titles: &BTreeSet<String>) -> Vec<Line<'static>> {
    let r = markdown::layout(text, width);
    r.text
        .split('\n')
        .zip(r.segs.iter())
        .map(|(row, segs)| {
            let mut segs = segs.clone();
            for (a, b, st) in wiki_segments(row, known_titles) {
                if st != Style::default() {
                    segs = kludge_buffer::json_view::overlay(segs, a, b, st);
                }
            }
            Line::from(
                segs.into_iter()
                    .map(|(a, b, st)| Span::styled(row[a..b].to_string(), st))
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}

/// [`highlight_wiki_links`] as styled byte ranges (the detail viewer's
/// row colours): `[[known]]` cyan underlined, `[[unknown]]` red.
fn wiki_segments(line: &str, known_titles: &BTreeSet<String>) -> Vec<(usize, usize, Style)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let Some(close) = rest[open + 2..].find("]]") else {
            break;
        };
        let (s, e) = (at + open, at + open + 2 + close + 2);
        let title = &line[s + 2..e - 2];
        if s > at {
            out.push((at, s, Style::default()));
        }
        let style = if known_titles.contains(&title.to_lowercase()) {
            Style::default()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::UNDERLINED)
        } else {
            Style::default().fg(Color::LightRed)
        };
        out.push((s, e, style));
        at = e;
        rest = &line[e..];
    }
    if at < line.len() {
        out.push((at, line.len(), Style::default()));
    }
    out
}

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
/// Build the reverse-link index across a set of notes. Returns a
/// map from `target-title (lowercased)` to the list of source titles
/// (preserved case, deduped, sorted) that reference it via
/// `[[target]]` somewhere in their body. Each (source, target) pair
/// is counted once even if the body repeats the link.
///
/// Lowercased keys mirror the case-insensitive resolution in
/// `follow_link`, so a `[[alpha]]` ref reaches a note titled
/// `Alpha`. Iteration order of the input doesn't affect the output
/// — sources are sorted per target.
fn build_backlinks<'a, I>(notes: I) -> HashMap<String, Vec<String>>
where
    I: IntoIterator<Item = (&'a String, &'a String)>,
{
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (title, body) in notes {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for link in extract_wiki_links(body) {
            let key = link.trim().to_lowercase();
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            out.entry(key).or_default().push(title.clone());
        }
    }
    for sources in out.values_mut() {
        sources.sort();
        sources.dedup();
    }
    out
}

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

/// The `s` vector search: `query` embedded, the 25 nearest notes. Blocks
/// (the embed, the store): run it on the blocking pool. An embed or a
/// store error is the `Err` - the caller shows it, never "0 hits".
fn run_vector_search(
    rt: &Handle,
    embedder: &EmbeddingClient,
    vec: &dyn VectorStore,
    query: &str,
) -> Result<Vec<NoteSummary>, String> {
    let q = rt
        .block_on(embedder.embed(query))
        .map_err(|e| format!("embed failed - {e}"))?;
    let hits = vec.search(NOTES_TABLE, &q, 25)?;
    // A payload that is not a note is skipped, as `reload` skips it.
    Ok(hits
        .into_iter()
        .filter_map(|h| {
            let p: NotePayload = serde_json::from_value(h.payload).ok()?;
            Some(NoteSummary {
                id: h.id,
                snippet: first_nonempty_line(&p.body_md),
                title: p.title,
                updated_at: p.updated_at,
                tags: p.tags,
                pinned: p.pinned,
                category: p.category.unwrap_or_default(),
                conflict: p.conflict,
            })
        })
        .collect())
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
fn compose_note_text(
    title: &str,
    body: &str,
    tags: &[String],
    pinned: bool,
    category: Option<&str>,
) -> String {
    let fm = render_frontmatter(tags, pinned, category);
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
    if trimmed.chars().count() <= 32 {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(29).collect();
    out.push_str("...");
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
mod attachment_tests {
    use super::*;

    #[test]
    fn payload_without_attachments_deserializes() {
        // Pre-11/6 records had no `attachments` field. Default-on
        // serde should let them load cleanly.
        let raw = r#"{
            "title": "t",
            "body_md": "b",
            "tags": [],
            "pinned": false,
            "created_at": 1,
            "updated_at": 2
        }"#;
        let p: NotePayload = serde_json::from_str(raw).unwrap();
        assert!(p.attachments.is_empty());
    }

    #[test]
    fn payload_with_attachments_roundtrips() {
        let p = NotePayload {
            title: "t".into(),
            body_md: "b".into(),
            tags: vec!["x".into()],
            pinned: false,
            attachments: vec![NoteAttachment {
                id: "abc123".into(),
                kind: "image/png".into(),
                alt: "shot.png".into(),
                width: 800,
                height: 600,
                bytes_len: 4096,
            }],
            category: None,
            created_at: 1,
            updated_at: 2,
            source_path: None,
            conflict: false,
        };
        let s = serde_json::to_string(&p).unwrap();
        let back: NotePayload = serde_json::from_str(&s).unwrap();
        assert_eq!(back.attachments.len(), 1);
        assert_eq!(back.attachments[0].id, "abc123");
        assert_eq!(back.attachments[0].kind, "image/png");
        assert_eq!(back.attachments[0].width, 800);
        assert_eq!(back.attachments[0].bytes_len, 4096);
    }

    #[test]
    fn body_segments_pure_text() {
        let segs = parse_body_segments("hello\nworld");
        assert_eq!(segs.len(), 1);
        match &segs[0] {
            BodySegment::Text(s) => assert_eq!(s, "hello\nworld"),
            _ => panic!("expected Text"),
        }
    }

    #[test]
    fn body_segments_text_image_text() {
        let body = "intro line\n![shot](kludge://image/abc123)\noutro line\n";
        let segs = parse_body_segments(body);
        assert_eq!(segs.len(), 3);
        match &segs[0] {
            BodySegment::Text(s) => assert_eq!(s, "intro line"),
            _ => panic!("seg 0 should be text"),
        }
        match &segs[1] {
            BodySegment::ImageRef { id, alt } => {
                assert_eq!(id, "abc123");
                assert_eq!(alt, "shot");
            }
            _ => panic!("seg 1 should be image"),
        }
        match &segs[2] {
            BodySegment::Text(s) => assert_eq!(s, "outro line"),
            _ => panic!("seg 2 should be text"),
        }
    }

    #[test]
    fn body_segments_back_to_back_images() {
        let body = "![a](kludge://image/a)\n![b](kludge://image/b)\n";
        let segs = parse_body_segments(body);
        assert_eq!(segs.len(), 2);
        for seg in &segs {
            assert!(matches!(seg, BodySegment::ImageRef { .. }));
        }
    }

    #[test]
    fn image_line_with_trailing_text_falls_through_as_prose() {
        // Mid-sentence refs aren't supported in v1 — render as prose.
        let body = "see ![pic](kludge://image/x) here";
        let segs = parse_body_segments(body);
        assert_eq!(segs.len(), 1);
        assert!(matches!(segs[0], BodySegment::Text(_)));
    }

    #[test]
    fn image_line_with_other_url_scheme_falls_through() {
        let body = "![pic](https://example.com/x.png)";
        let segs = parse_body_segments(body);
        assert_eq!(segs.len(), 1);
        assert!(matches!(segs[0], BodySegment::Text(_)));
    }

    #[test]
    fn image_line_with_leading_whitespace_is_recognised() {
        let body = "    ![pic](kludge://image/x)";
        let segs = parse_body_segments(body);
        assert_eq!(segs.len(), 1);
        assert!(matches!(segs[0], BodySegment::ImageRef { .. }));
    }

    #[test]
    fn empty_id_is_rejected() {
        let body = "![pic](kludge://image/)";
        let segs = parse_body_segments(body);
        assert_eq!(segs.len(), 1);
        assert!(matches!(segs[0], BodySegment::Text(_)));
    }

    #[test]
    fn attachment_default_values_fill_missing_fields() {
        // A record written by a version that didn't populate the
        // size fields should still deserialize.
        let raw = r#"{
            "title": "t",
            "body_md": "b",
            "attachments": [
                { "id": "x", "kind": "image/png", "alt": "x" }
            ],
            "created_at": 0,
            "updated_at": 0
        }"#;
        let p: NotePayload = serde_json::from_str(raw).unwrap();
        assert_eq!(p.attachments.len(), 1);
        assert_eq!(p.attachments[0].width, 0);
        assert_eq!(p.attachments[0].height, 0);
        assert_eq!(p.attachments[0].bytes_len, 0);
    }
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
        let s = render_frontmatter(&["a".into(), "b".into()], true, None);
        assert!(s.starts_with("---\n"));
        assert!(s.contains("tags: [a, b]"));
        assert!(s.contains("pinned: true"));
        assert!(s.ends_with("---\n\n"));
    }

    #[test]
    fn render_frontmatter_empty_when_no_meta() {
        let s = render_frontmatter(&[], false, None);
        assert_eq!(s, "");
    }

    #[test]
    fn frontmatter_parses_category() {
        let raw = "---\ncategory: work/projects/foo\n---\nbody\n";
        let (fm, _) = parse_frontmatter(raw);
        assert_eq!(fm.category, Some(Some("work/projects/foo".into())));
    }

    #[test]
    fn frontmatter_blank_category_clears() {
        let raw = "---\ncategory:\n---\nbody\n";
        let (fm, _) = parse_frontmatter(raw);
        assert_eq!(fm.category, Some(None));
    }

    #[test]
    fn render_frontmatter_includes_category() {
        let s = render_frontmatter(&[], false, Some("work/x"));
        assert!(s.contains("category: work/x"));
    }

    #[test]
    fn backlinks_index_basic() {
        let alpha = ("Alpha".to_string(), "see [[Beta]]".to_string());
        let beta = ("Beta".to_string(), "no links here".to_string());
        let gamma = (
            "Gamma".to_string(),
            "also [[Beta]] and [[Alpha]]".to_string(),
        );
        let notes = [&alpha, &beta, &gamma];
        let idx = build_backlinks(notes.iter().map(|(t, b)| (t, b)));
        assert_eq!(
            idx.get("beta"),
            Some(&vec!["Alpha".to_string(), "Gamma".to_string()])
        );
        assert_eq!(idx.get("alpha"), Some(&vec!["Gamma".to_string()]));
        assert!(idx.get("gamma").is_none());
    }

    #[test]
    fn backlinks_index_dedupes_repeated_links_per_source() {
        let n = (
            "Source".to_string(),
            "[[Target]] then [[target]] then [[Target]] again".to_string(),
        );
        let idx = build_backlinks(std::iter::once((&n.0, &n.1)));
        // Source only counts once for Target, regardless of how
        // many times the body mentions it (case-insensitive).
        assert_eq!(idx.get("target"), Some(&vec!["Source".to_string()]));
    }

    #[test]
    fn backlinks_index_is_case_insensitive_keying() {
        let n = ("S".to_string(), "[[CamelCase]]".to_string());
        let idx = build_backlinks(std::iter::once((&n.0, &n.1)));
        // Lookup uses lowercased key — matches the resolution in
        // `follow_link` which also lowercases for comparison.
        assert!(idx.contains_key("camelcase"));
        assert!(!idx.contains_key("CamelCase"));
    }

    #[test]
    fn backlinks_index_handles_empty_link() {
        let n = ("S".to_string(), "broken [[]] and [[Real]]".to_string());
        let idx = build_backlinks(std::iter::once((&n.0, &n.1)));
        // Empty `[[]]` is silently dropped — only `Real` gets indexed.
        assert_eq!(idx.len(), 1);
        assert!(idx.contains_key("real"));
    }
}

#[cfg(test)]
mod editing_esc_tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use kludge_buffer::ESC_DIRTY_MSG;
    use kludge_storage::{SearchHit, StorageResult};
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeVec {
        rows: Mutex<Vec<(String, serde_json::Value)>>,
        upserts: Mutex<usize>,
    }

    impl VectorStore for FakeVec {
        fn ensure_vector_table(&self, _: &str, _: usize) -> StorageResult<()> {
            Ok(())
        }
        fn upsert(&self, _: &str, _: &[VectorRow]) -> StorageResult<()> {
            *self.upserts.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            Ok(())
        }
        fn delete(&self, _: &str, _: &[String]) -> StorageResult<()> {
            Ok(())
        }
        fn search(&self, _: &str, _: &[f32], _: usize) -> StorageResult<Vec<SearchHit>> {
            Ok(Vec::new())
        }
        fn list(&self, _: &str, _: usize) -> StorageResult<Vec<(String, serde_json::Value)>> {
            Ok(self.rows.lock().unwrap_or_else(|e| e.into_inner()).clone())
        }
        fn count(&self, _: &str) -> StorageResult<usize> {
            Ok(self.rows.lock().unwrap_or_else(|e| e.into_inner()).len())
        }
        fn clear(&self, _: &str) -> StorageResult<()> {
            Ok(())
        }
    }

    struct FakeKv;

    impl KvStore for FakeKv {
        fn get(&self, _: &str, _: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(None)
        }
        fn put(&self, _: &str, _: &[u8], _: &[u8]) -> StorageResult<()> {
            Ok(())
        }
        fn delete(&self, _: &str, _: &[u8]) -> StorageResult<()> {
            Ok(())
        }
        fn iter(&self, _: &str, _: usize, _: usize) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(Vec::new())
        }
        fn iter_keys(&self, _: &str, _: usize, _: usize) -> StorageResult<Vec<Vec<u8>>> {
            Ok(Vec::new())
        }
        fn len(&self, _: &str) -> StorageResult<usize> {
            Ok(0)
        }
        fn clear(&self, _: &str) -> StorageResult<()> {
            Ok(())
        }
        fn tables(&self) -> StorageResult<Vec<String>> {
            Ok(Vec::new())
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
    }

    struct Fixture {
        tab: NotesTab,
        vec: Arc<FakeVec>,
        _rt: tokio::runtime::Runtime,
    }

    fn fixture() -> Fixture {
        let vec = Arc::new(FakeVec::default());
        let payload = NotePayload {
            title: "Groceries".into(),
            body_md: "milk\n".into(),
            tags: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
            category: None,
            created_at: 1,
            updated_at: 1,
            source_path: None,
            conflict: false,
        };
        vec.rows
            .lock()
            .unwrap()
            .push(("n1".into(), serde_json::to_value(&payload).unwrap()));
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let embedder = Arc::new(EmbeddingClient::new(
            kludge_config::EmbeddingsConfig::default(),
        ));
        let tab = NotesTab::new(
            Arc::new(FakeKv),
            vec.clone(),
            embedder,
            rt.handle().clone(),
            ratatui_image::picker::Picker::halfblocks(),
        );
        Fixture { tab, vec, _rt: rt }
    }

    fn press(tab: &mut NotesTab, code: KeyCode) {
        tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn open_note(f: &mut Fixture) {
        press(&mut f.tab, KeyCode::Char('e'));
        assert!(
            matches!(f.tab.mode, Mode::Editing(_)),
            "`e` opens the editor"
        );
    }

    fn buffer(f: &Fixture) -> &Buffer {
        match &f.tab.mode {
            Mode::Editing(s) => &s.buffer,
            _ => panic!("not editing"),
        }
    }

    fn upserts(f: &Fixture) -> usize {
        *f.vec.upserts.lock().unwrap()
    }

    /// A paste in the note editor lands after the cursor in normal mode
    /// and `u` takes it back (the host forwards every key); insert mode
    /// gets the real terminal cursor, normal mode none.
    #[test]
    fn a_paste_undoes_with_u_and_insert_shows_the_cursor() {
        let mut f = fixture();
        open_note(&mut f);
        let before = buffer(&f).text();
        f.tab.handle_event(&Event::Paste("eggs ".into()));
        assert_ne!(buffer(&f).text(), before);
        press(&mut f.tab, KeyCode::Char('u'));
        assert_eq!(buffer(&f).text(), before);
        let cur = |f: &mut Fixture| {
            kludge_tab_api::cursor::cursor_of(100, 30, |fr| f.tab.render(fr, fr.area()))
        };
        assert_eq!(cur(&mut f), None, "normal mode: no terminal cursor");
        press(&mut f.tab, KeyCode::Char('i'));
        assert!(cur(&mut f).is_some(), "insert mode: the terminal cursor");
    }

    #[test]
    fn clean_esc_returns_to_browse_without_saving() {
        let mut f = fixture();
        open_note(&mut f);
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Browse));
        assert_eq!(upserts(&f), 0, "an untouched note isn't re-embedded");
    }

    #[test]
    fn untouched_new_note_esc_saves_nothing() {
        let mut f = fixture();
        press(&mut f.tab, KeyCode::Char('n'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Browse));
        assert_eq!(upserts(&f), 0, "no `Untitled` note from a bare `n` + Esc");
    }

    #[test]
    fn esc_from_insert_returns_to_normal_and_stays_open() {
        let mut f = fixture();
        open_note(&mut f);
        press(&mut f.tab, KeyCode::Char('i'));
        press(&mut f.tab, KeyCode::Char('x'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Editing(_)));
        assert!(buffer(&f).is_normal_mode());
    }

    #[test]
    fn undo_back_to_unchanged_is_clean() {
        let mut f = fixture();
        open_note(&mut f);
        press(&mut f.tab, KeyCode::Char('x'));
        assert!(buffer(&f).has_unsaved_changes());
        press(&mut f.tab, KeyCode::Char('u'));
        assert!(!buffer(&f).has_unsaved_changes(), "`:q` would accept this");
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Browse));
        assert_eq!(upserts(&f), 0);
    }

    #[test]
    fn dirty_esc_warns_and_stays_open() {
        let mut f = fixture();
        open_note(&mut f);
        let before = buffer(&f).text();
        press(&mut f.tab, KeyCode::Char('x'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Editing(_)));
        assert_eq!(
            buffer(&f).status.as_ref().map(|s| s.0.as_str()),
            Some(ESC_DIRTY_MSG)
        );
        assert_ne!(buffer(&f).text(), before, "nothing discarded");
        assert_eq!(upserts(&f), 0);
    }

    #[test]
    fn esc_after_operator_cancels_it_and_stays_open() {
        let mut f = fixture();
        open_note(&mut f);
        let before = buffer(&f).text();
        press(&mut f.tab, KeyCode::Char('d'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Editing(_)));
        assert_eq!(buffer(&f).text(), before);
        press(&mut f.tab, KeyCode::Esc);
        assert!(matches!(f.tab.mode, Mode::Browse), "second Esc closes");
    }

    #[test]
    fn poll_merges_a_queued_status_and_render_does_not() {
        let mut f = fixture();
        f.tab.poll(); // anything the constructor queued
        f.tab.last_status = None;
        f.tab.tx.send(Msg::Status("indexed".into())).unwrap();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        term.draw(|fr| f.tab.render(fr, fr.area())).unwrap();
        assert_eq!(f.tab.last_status, None, "render left the message queued");
        assert!(f.tab.poll(), "a merged message asks for a redraw");
        assert_eq!(f.tab.last_status.as_deref(), Some("indexed"));
        assert!(!f.tab.poll(), "nothing queued -> nothing to draw");
    }

    /// A stand-in for the DB view: records what the Notes tab forwards.
    #[derive(Default)]
    struct StubDb {
        keys: Arc<Mutex<Vec<KeyCode>>>,
        polls: Arc<Mutex<usize>>,
        sheds: Arc<Mutex<usize>>,
        typing: bool,
    }

    impl Tab for StubDb {
        fn name(&self) -> &str {
            "DB"
        }
        fn render(&mut self, frame: &mut Frame, area: Rect) {
            frame.render_widget(Paragraph::new("stub db view"), area);
        }
        fn handle_event(&mut self, event: &Event) {
            if let Event::Key(k) = event {
                self.keys.lock().unwrap().push(k.code);
                if k.code == KeyCode::Char('/') {
                    self.typing = true;
                }
            }
        }
        fn poll(&mut self) -> bool {
            *self.polls.lock().unwrap() += 1;
            false
        }
        fn shed_caches(&mut self) {
            *self.sheds.lock().unwrap() += 1;
        }
        fn captures_input(&self) -> bool {
            self.typing
        }
        fn take_pending_action(&mut self) -> Option<TabAction> {
            Some(TabAction::FocusChat)
        }
        fn help_sections(&self) -> Vec<HelpSection> {
            vec![HelpSection {
                title: "DB tab - stub",
                bindings: vec![("d", "delete")],
            }]
        }
    }

    fn screen(tab: &mut NotesTab) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|fr| tab.render(fr, fr.area())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// Plan test 7: the detail pane is a read-only vim viewer - `V j y`
    /// copies two lines into the registers, `i` (attach, on the list) and
    /// the other edit keys do nothing there, `/` searches the body,
    /// digits are counts and `?` is the pane's; `Enter` edits, `h` at
    /// column 0 goes back.
    #[test]
    fn the_detail_is_a_vim_viewer() {
        let mut f = fixture();
        if let Some(d) = f.tab.detail.as_mut() {
            d.body_md = "- milk\n- eggs [[bread]]\n- butter\n".into();
        }
        let regs = Registers::in_memory();
        f.tab.set_registers(regs.clone());
        press(&mut f.tab, KeyCode::Char('l'));
        assert!(f.tab.focus == Pane::Detail);
        assert!(f.tab.claims_digit_key('3') && f.tab.claims_help_key());
        for c in "Vjy".chars() {
            press(&mut f.tab, KeyCode::Char(c));
        }
        assert_eq!(regs.get(None), "- milk\n- eggs [[bread]]");
        for c in "idxpua".chars() {
            press(&mut f.tab, KeyCode::Char(c));
        }
        assert!(matches!(f.tab.mode, Mode::Browse), "no prompt, no editor");
        assert_eq!(
            f.tab.detail.as_ref().unwrap().body_md,
            "- milk\n- eggs [[bread]]\n- butter\n"
        );
        for c in "/butter".chars() {
            press(&mut f.tab, KeyCode::Char(c));
        }
        press(&mut f.tab, KeyCode::Enter);
        assert_eq!(f.tab.detail_md.as_ref().unwrap().pane().view.cursor, 2);
        for c in "k0wwvey".chars() {
            press(&mut f.tab, KeyCode::Char(c));
        }
        assert_eq!(regs.get(None), "[[");
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|fr| f.tab.render(fr, fr.area())).unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("read-only"), "{screen}");
        press(&mut f.tab, KeyCode::Char('0'));
        press(&mut f.tab, KeyCode::Char('h'));
        assert!(f.tab.focus == Pane::List);
        press(&mut f.tab, KeyCode::Char('l'));
        press(&mut f.tab, KeyCode::Enter);
        assert!(matches!(f.tab.mode, Mode::Editing(_)), "Enter edits");
    }
    /// Plan test 5: the detail renders the markdown (`# Title` as a
    /// heading, `**b**` bold without the stars), `r` shows the raw text
    /// (and back), `V j y` yanks rendered rows; `O` exports the note to a
    /// temp `.md` and hands the viewer to the shell (`SuspendAndRun`).
    #[test]
    fn the_detail_renders_r_shows_raw_and_o_launches_on_a_temp_file() {
        let mut f = fixture();
        if let Some(d) = f.tab.detail.as_mut() {
            d.body_md = "# Groceries\n\nBuy **milk** and [[bread]].\n\n1. one\n2. two\n".into();
        }
        let regs = Registers::in_memory();
        f.tab.set_registers(regs.clone());
        let s = screen(&mut f.tab);
        assert!(s.contains("Buy milk and [[bread]]."), "{s}");
        assert!(!s.contains("**milk**") && !s.contains("# Groceries"), "{s}");
        press(&mut f.tab, KeyCode::Char('l'));
        let s = screen(&mut f.tab);
        assert!(s.contains("rendered"), "{s}");
        // Rows: Groceries, =========, "", Buy..., "", 1. one, 2. two.
        for c in "GkVjy".chars() {
            press(&mut f.tab, KeyCode::Char(c));
        }
        assert_eq!(regs.get(None), "1. one\n2. two");
        press(&mut f.tab, KeyCode::Char('r'));
        let s = screen(&mut f.tab);
        assert!(
            s.contains("**milk**") && s.contains("# Groceries"),
            "raw: {s}"
        );
        assert!(s.contains(" raw"), "{s}");
        press(&mut f.tab, KeyCode::Char('r'));
        let s = screen(&mut f.tab);
        assert!(!s.contains("**milk**"), "rendered again: {s}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("kludge-notes-o-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let fake = |name: &str, out: &std::path::Path| {
                let p = bin.join(name);
                std::fs::write(&p, format!("#!/bin/sh\necho \"$@\" > {}\n", out.display()))
                    .unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
                p
            };
            let out = dir.join("argv.txt");
            let viewer = fake("fakemd", &out);
            let ctx = SessionCtx::new(dir.clone(), "sh".into());
            ctx.set_child_env(vec![("PATH".into(), bin.display().to_string())]);
            f.tab.session = Some(ctx);
            let mut cfg = kludge_config::Config::default();
            cfg.ui.markdown_viewer = format!("{} --watch", viewer.display());
            f.tab.config_changed(&Arc::new(cfg));
            // A terminal viewer: the note written first, then a
            // SuspendAndRun on it (nothing spawned here).
            press(&mut f.tab, KeyCode::Char('O'));
            let Some(TabAction::SuspendAndRun { program, args, cwd }) = f.tab.take_pending_action()
            else {
                panic!("a terminal viewer is a SuspendAndRun");
            };
            assert_eq!(program, viewer.display().to_string());
            assert_eq!(args.len(), 2, "{args:?}");
            assert_eq!(args[0], "--watch");
            let path = std::path::PathBuf::from(&args[1]);
            assert!(path.ends_with("kludge-notes/groceries.md"), "{args:?}");
            assert_eq!(Some(cwd.as_path()), path.parent());
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "# Groceries\n\nBuy **milk** and [[bread]].\n\n1. one\n2. two\n"
            );
            assert!(f.tab.launch.is_none() && !out.exists(), "nothing spawned");
            f.tab.after_resume(false);
            assert_eq!(
                f.tab.last_status.as_deref(),
                Some("fakemd exited with an error")
            );
            press(&mut f.tab, KeyCode::Char('O'));
            assert!(f.tab.take_pending_action().is_some());
            f.tab.after_resume(true);
            assert_eq!(f.tab.last_status, None, "a clean exit says nothing");

            // The default `mdx` not installed: the OS opener (a fake one
            // on the session's PATH), detached, and the status says so.
            let opener_out = dir.join("opener.txt");
            fake(markdown::os_opener(), &opener_out);
            f.tab
                .config_changed(&Arc::new(kludge_config::Config::default()));
            press(&mut f.tab, KeyCode::Char('O'));
            assert!(f.tab.take_pending_action().is_none());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while f.tab.launch.is_some() && std::time::Instant::now() < deadline {
                f.tab.poll();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(
                f.tab.last_status.clone().unwrap_or_default(),
                format!("mdx not found: opened with {}", markdown::os_opener())
            );
            let argv = loop {
                if let Ok(t) = std::fs::read_to_string(&opener_out)
                    && t.ends_with('\n')
                {
                    break t;
                }
                assert!(std::time::Instant::now() < deadline, "the opener never ran");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            assert!(argv.trim().ends_with("kludge-notes/groceries.md"), "{argv}");

            // Neither on the PATH: the error.
            let empty = dir.join("empty-bin");
            std::fs::create_dir_all(&empty).unwrap();
            if let Some(ctx) = f.tab.session.as_ref() {
                ctx.set_child_env(vec![("PATH".into(), empty.display().to_string())]);
            }
            press(&mut f.tab, KeyCode::Char('O'));
            while f.tab.launch.is_some() && std::time::Instant::now() < deadline {
                f.tab.poll();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(
                f.tab.last_status.clone().unwrap_or_default(),
                format!(
                    "markdown viewer not found on PATH: mdx (nor {})",
                    markdown::os_opener()
                )
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// `1` / `2` switch Notes | DB (claimed from the shell while nothing
    /// is typed) and `]` / `[` cycle; the DB view gets the keys, polls,
    /// sheds and its pending action; a typing DB view keeps the digits.
    #[test]
    fn digits_switch_between_notes_and_the_db_view() {
        let f = fixture();
        let stub = StubDb::default();
        let (keys, polls, sheds) = (stub.keys.clone(), stub.polls.clone(), stub.sheds.clone());
        let mut tab = f.tab.with_db_view(Box::new(stub));
        assert_eq!(tab.view(), NotesView::Notes);
        let s = screen(&mut tab);
        assert!(s.starts_with(" 1 Notes | 2 DB "), "{s}");
        assert!(tab.claims_digit_key('1') && tab.claims_digit_key('2'));
        assert!(!tab.claims_digit_key('3'), "3..9 still jump kludge tabs");
        tab.poll();
        assert_eq!(*polls.lock().unwrap(), 0, "not polled before it is shown");
        press(&mut tab, KeyCode::Char('2'));
        assert_eq!(tab.view(), NotesView::Db);
        assert!(screen(&mut tab).contains("stub db view"));
        press(&mut tab, KeyCode::Char('d'));
        assert_eq!(*keys.lock().unwrap(), [KeyCode::Char('d')]);
        assert!(
            tab.help_sections()[0].title.starts_with("DB tab"),
            "the DB's first"
        );
        assert!(
            tab.take_pending_action().is_some(),
            "the DB's action reaches the shell"
        );
        tab.poll();
        tab.shed_caches();
        assert_eq!((*polls.lock().unwrap(), *sheds.lock().unwrap()), (1, 1));
        // Typing in the DB view: `1` is a character for it.
        press(&mut tab, KeyCode::Char('/'));
        assert!(tab.captures_input());
        assert!(!tab.claims_digit_key('1'));
        press(&mut tab, KeyCode::Char('1'));
        assert_eq!(tab.view(), NotesView::Db);
        assert_eq!(keys.lock().unwrap().last(), Some(&KeyCode::Char('1')));
        // Back to Notes (a fresh stub isn't typing); `]` / `[` cycle, with
        // or without the Shift some terminals add.
        let mut tab = fixture().tab.with_db_view(Box::new(StubDb::default()));
        press(&mut tab, KeyCode::Char('2'));
        press(&mut tab, KeyCode::Char('1'));
        assert_eq!(tab.view(), NotesView::Notes);
        press(&mut tab, KeyCode::Char(']'));
        assert_eq!(tab.view(), NotesView::Db);
        tab.handle_event(&Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Char('['),
            crossterm::event::KeyModifiers::SHIFT,
        )));
        assert_eq!(tab.view(), NotesView::Notes);
        tab.poll();
        assert!(tab.help_sections()[0].title.starts_with("Notes tab"));
    }

    /// A note being edited keeps every digit: `2` is text (a count), not
    /// the DB view, and the shell is not asked to route it.
    #[test]
    fn digits_typed_while_editing_a_note_stay_text() {
        let mut tab = fixture().tab.with_db_view(Box::new(StubDb::default()));
        press(&mut tab, KeyCode::Char('n'));
        assert!(tab.captures_input(), "the editor is up");
        assert!(!tab.claims_digit_key('2'));
        press(&mut tab, KeyCode::Char('2'));
        press(&mut tab, KeyCode::Char(']'));
        assert_eq!(tab.view(), NotesView::Notes);
    }

    /// Without the DB view (`tab-notes` without `tab-db`) there is no
    /// header and the digits stay the shell's.
    #[test]
    fn without_a_db_view_notes_is_the_whole_tab() {
        let mut f = fixture();
        assert!(!screen(&mut f.tab).contains("Notes | 2 DB"));
        assert!(
            !f.tab.claims_digit_key('2'),
            "2 still jumps to kludge tab 2"
        );
        press(&mut f.tab, KeyCode::Char(']'));
        assert_eq!(f.tab.view(), NotesView::Notes);
    }
}
