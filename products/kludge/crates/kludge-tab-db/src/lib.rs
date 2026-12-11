//! DB view (inside the Notes tab) — a browser for the embedded store
//! (SQLite), plus a vector-search front end for the coder index, plus the few writes that clean it up:
//! `d` delete the selected row, `D` drop the focused table (its name
//! typed), `C` compact it - and `e`, which edits a text row in the vim
//! buffer and saves it through the table's owner (`edit`). Every write
//! runs on a blocking task and is merged in `poll`; `config/docs` and
//! `env/profiles` are never dropped from here (the CLI's `kludge db drop
//! --force` is the one way).
//!
//! Three columns: tree picker on the left, entries (keys) in the
//! middle, decoded value on the right. Keeps the UI snappy by:
//!
//! - discovering table names cheaply (the store lists them in one query),
//! - loading keys lazily in batches (default 100 per fetch, M loads more),
//! - decoding only the value the cursor is sitting on,
//! - running vector embedding + search on the tokio runtime so the
//!   render loop never stalls.

mod edit;

use std::{path::PathBuf, sync::Arc, time::Duration};

use crossterm::event::{Event, KeyCode};
use kludge_buffer::json_view::{PaneKey, ViewerPane};
use kludge_buffer::registers::Registers;
use kludge_buffer::{EditOutcome, StatusKind};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use tokio::{runtime::Handle, sync::mpsc};

use kludge_agents::index::{Hit, Index};
use kludge_storage::{DOCS_TABLE, ENV_PROFILES_TABLE, KvStore, TableStats};
use kludge_tab_api::{
    Attachment, ChatContext, Form, FormOutcome, HelpTable, Tab, TabAction, profile_grid,
};

use edit::RowEdit;
pub use edit::{DocValidate, RowFn, RowWriter};

/// Tables the tab never drops: they hold the user's config and profiles.
pub const PROTECTED: [&str; 2] = [DOCS_TABLE, ENV_PROFILES_TABLE];

/// Tables whose values are secrets (the Cloud tab's stored temporary
/// credentials): keys and counts show, every value is `********`.
pub const MASKED: &[&str] = kludge_storage::MASKED_TABLES;

/// What a masked value shows.
pub const MASKED_VALUE: &str = kludge_storage::MASK;

/// Batch size for tree-key listing: a table opens on its first 100 keys
/// and `M` loads the next 100, so a big table (the coder index grows
/// with every repo indexed) never loads more than asked for. Also the
/// cap on the notes table's full-text hits (`/`).
const KEYS_PAGE: usize = 100;

/// Default top-K for vector search. Doubles each time the user hits M.
const VECTOR_K_DEFAULT: usize = 10;

/// Hexdump preview length when a value isn't decodable as JSON.
const HEX_PREVIEW_BYTES: usize = 256;

pub struct DbTab {
    kv: Arc<dyn KvStore>,
    index: Arc<Index>,
    rt: Handle,

    trees: Vec<TreeNode>,
    tree_cursor: usize,

    entries: EntriesView,
    entry_cursor: usize,
    detail: Option<DetailView>,
    /// Where the detail's yanks go (the editor's registers: unnamed =
    /// the system clipboard).
    regs: Registers,

    focus: Pane,

    /// Inline filter input (set by `/`). When `Some`, captures keystrokes
    /// into the buffer. When applied, narrows `entries.keys` by substring;
    /// on `notes/items` over a store with a text index, to the notes the
    /// full-text search finds (`text_hits`).
    filter_input: Option<String>,
    /// `/` on `notes/items`: `(table, query, ids best first)` of the
    /// store's full-text search for the filter typed.
    text_hits: Option<(String, String, Vec<Vec<u8>>)>,

    /// Vector-search overlay. When `Some`, the entries column shows
    /// vector results instead of the focused tree's keys.
    vector: Option<VectorState>,

    /// Outgoing → incoming: async results from the store / index.
    tx: mpsc::UnboundedSender<DbMsg>,
    rx: mpsc::UnboundedReceiver<DbMsg>,

    pending_action: Option<TabAction>,
    last_status: Option<String>,

    /// A confirm / type-the-name popup for a write.
    modal: Option<Modal>,
    /// Writes in flight (their results come back as `DbMsg::Done`).
    writes: usize,
    /// Read the sizes on the next `poll` - the first one, not in `new`:
    /// building a session must not start a blocking-pool thread for a
    /// tab nobody has looked at.
    stats_wanted: bool,

    /// `e`: the focused row open in the vim buffer.
    edit: Option<RowEdit>,
    /// `config/docs` edits: the shell's validator (the real parsers).
    doc_validate: Option<DocValidate>,
    /// Writers for tables another crate owns (`cloud/valkey`).
    writers: Vec<(String, RowWriter)>,
}

/// The popups in front of a write.
enum Modal {
    /// `d`: delete `key` from `table`? y/n.
    Delete { table: String, key: Vec<u8> },
    /// `D` on an empty table: y/n.
    DropEmpty { table: String },
    /// `D` on a table with rows: type its name.
    DropTyped {
        table: String,
        rows: usize,
        form: Form,
    },
}

/// A write for the worker.
#[derive(Clone, Debug)]
enum Write {
    Delete { table: String, key: Vec<u8> },
    Drop { table: String },
    Compact { table: String },
}

#[derive(Clone)]
struct TreeNode {
    /// Full table name (e.g. "coder/index/chunks").
    name: String,
    /// Display label — the leaf segment of the path for nested trees,
    /// or the full name for top-level ones.
    leaf: String,
    /// Indentation level (0 = root, 1 = first slash, …).
    depth: u16,
    /// Cached entry count. None until first compute.
    count: Option<usize>,
    /// Size on disk (`tables_with_stats`, read off-thread). None until
    /// it arrives, or when the backend can't say.
    bytes: Option<u64>,
}

struct EntriesView {
    /// Tree this view points at. Empty when no tree is focused.
    tree_name: String,
    /// Loaded keys (raw bytes — formatted on demand).
    keys: Vec<Vec<u8>>,
    /// Total entries in the table (`KvStore::len`, one count query).
    total: usize,
    /// Whether more keys remain past `keys.len()`.
    has_more: bool,
}

struct DetailView {
    /// Display form of the key (utf-8 lossy + length tag if it's bytes).
    key_label: String,
    /// Decoded value rendered as text. Either pretty JSON or a hex dump.
    body: String,
    /// The body as a read-only vim viewer (`kludge_buffer::viewer`).
    pane: ViewerPane,
    /// A row with something masked (a `MASKED` table's, a profile's
    /// secret, a `password` field: `kludge_storage::mask_value`): its
    /// masked form, and whether `r` revealed the real value (shown in
    /// `body` then). `None` elsewhere.
    secret: Option<Secret>,
}

/// A masked row's detail: the masked text (what the chat sees, always)
/// and whether the real value is on screen.
struct Secret {
    masked: String,
    revealed: bool,
}

impl DetailView {
    fn new(key_label: String, body: String) -> Self {
        Self {
            pane: ViewerPane::text(&body),
            key_label,
            body,
            secret: None,
        }
    }

    /// A row with secrets, masked.
    fn masked(key_label: String, masked: String) -> Self {
        let mut d = Self::new(key_label, masked.clone());
        d.secret = Some(Secret {
            masked,
            revealed: false,
        });
        d
    }

    /// Show `body` instead (the viewer starts over on it).
    fn set_body(&mut self, body: String) {
        self.pane = ViewerPane::text(&body);
        self.body = body;
    }

    /// Back to the masked form, when revealed.
    fn remask(&mut self) {
        if let Some(s) = self.secret.as_mut()
            && s.revealed
        {
            s.revealed = false;
            let masked = s.masked.clone();
            self.set_body(masked);
        }
    }

    /// `masked` / `revealed` for a row with secrets, else nothing.
    fn secret_state(&self) -> Option<&'static str> {
        self.secret
            .as_ref()
            .map(|s| if s.revealed { "revealed" } else { "masked" })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Trees,
    Entries,
    Detail,
}

struct VectorState {
    /// Either Editing (the user is typing the query) or Browsing
    /// (results visible). Editing captures keys into `query`.
    mode: VectorMode,
    query: String,
    /// Last completed search's K.
    top_k: usize,
    /// Whether a search is currently in flight.
    in_flight: bool,
    /// Hits returned by the runtime; index_cursor is into this Vec.
    hits: Vec<Hit>,
    cursor: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VectorMode {
    Editing,
    Browsing,
}

enum DbMsg {
    Entries {
        tree_name: String,
        /// The page started here: 0 replaces the list (a reload), else it
        /// extends it (`M`).
        skip: usize,
        keys: Vec<Vec<u8>>,
        total: usize,
        has_more: bool,
    },
    Vector {
        query: String,
        top_k: usize,
        result: Result<Vec<Hit>, String>,
    },
    /// Fresh per-table stats (sizes).
    Stats(Vec<TableStats>),
    /// A write finished: the line for the status bar, and the stats
    /// read after it.
    Done {
        write: Write,
        result: Result<String, String>,
        stats: Vec<TableStats>,
    },
    /// An `e` edit was written: the payload's size after, or why not.
    Saved {
        table: String,
        key: Vec<u8>,
        text: String,
        result: Result<usize, String>,
        stats: Vec<TableStats>,
    },
}

impl DbTab {
    /// Yanks go to `regs` (tests: a store over an in-memory clipboard).
    #[doc(hidden)]
    pub fn set_registers(&mut self, regs: Registers) {
        self.regs = regs;
    }

    pub fn new(kv: Arc<dyn KvStore>, index: Arc<Index>, rt: Handle) -> Self {
        let trees = discover_trees(&*kv);
        let (tx, rx) = mpsc::unbounded_channel();
        let mut tab = Self {
            kv,
            index,
            rt,
            trees,
            tree_cursor: 0,
            entries: EntriesView::empty(),
            entry_cursor: 0,
            detail: None,
            regs: Registers::new(),
            focus: Pane::Trees,
            filter_input: None,
            text_hits: None,
            vector: None,
            tx,
            rx,
            pending_action: None,
            last_status: None,
            modal: None,
            writes: 0,
            stats_wanted: true,
            edit: None,
            doc_validate: None,
            writers: Vec::new(),
        };
        tab.load_tree_at_cursor();
        tab
    }

    /// The validator `config/docs` edits pass before `ConfigStore::save`
    /// (the shell's `config_hub::validate`). Without one they are refused.
    pub fn with_doc_validator(mut self, validate: DocValidate) -> Self {
        self.doc_validate = Some(validate);
        self
    }

    /// Edits of `table` go through `writer` (a table another crate owns,
    /// e.g. the Cloud tab's `cloud/valkey`), never a raw `put`.
    pub fn with_row_writer(mut self, table: &str, writer: RowWriter) -> Self {
        self.writers.retain(|(t, _)| t != table);
        self.writers.push((table.to_string(), writer));
        self
    }

    fn writer_for(&self, table: &str) -> Option<&RowWriter> {
        self.writers
            .iter()
            .find(|(t, _)| t == table)
            .map(|(_, w)| w)
    }

    /// `e`: open the selected row's payload in the vim buffer, or say why
    /// it is not edited here.
    fn start_edit(&mut self) {
        if self.vector.is_some() || self.focus == Pane::Trees {
            self.last_status = Some("e: select a row in Entries first".into());
            return;
        }
        let table = self.entries.tree_name.clone();
        if let Some(why) = edit::refused_table(&table) {
            self.last_status = Some(format!("not editable: {why}"));
            return;
        }
        let indices = self.filtered_entry_indices();
        let Some(key) = indices
            .get(self.entry_cursor)
            .and_then(|&i| self.entries.keys.get(i))
            .cloned()
        else {
            self.last_status = Some("e: no row selected".into());
            return;
        };
        if table == kludge_storage::CLOUD_VALKEY_TABLE && self.writer_for(&table).is_none() {
            self.last_status =
                Some("not editable: the Cloud tab (which owns it) is not in this build".into());
            return;
        }
        if table == DOCS_TABLE && self.doc_validate.is_none() {
            self.last_status = Some("not editable: no config validator in this build".into());
            return;
        }
        let value = match self.kv.get(&table, &key) {
            Ok(Some(v)) => v,
            Ok(None) => {
                self.last_status = Some("e: the row is gone (R reloads)".into());
                return;
            }
            Err(e) => {
                self.last_status = Some(format!("e: {e}"));
                return;
            }
        };
        match edit::editable_text(&value) {
            Ok((text, json)) => {
                self.edit = Some(RowEdit::open(&table, &key, text, json));
                self.last_status = Some(format!("editing {table}/{}", render_key(&key)));
            }
            Err(why) => self.last_status = Some(format!("not editable: {why}")),
        }
    }

    /// A key or paste while a row is open.
    fn edit_event(&mut self, mut ed: RowEdit, event: &Event) {
        if let Event::Key(key) = event
            && key.is_press()
            && key.code == KeyCode::Enter
        {
            let write = match ed.buffer.command.as_deref().map(str::trim) {
                Some(":w") | Some(":write") => Some(false),
                Some(":wq") | Some(":x") => Some(true),
                _ => None,
            };
            if let Some(close) = write {
                ed.buffer.command = None;
                self.save_edit(ed, close);
                return;
            }
        }
        match ed.buffer.handle_event_closing_on_esc(event) {
            EditOutcome::Quit { force: true } => {
                self.last_status = Some("edits discarded".into());
            }
            // A clean `:q` / `Esc`, or `ZZ`: save only if the text moved.
            EditOutcome::Quit { force: false } => {
                if ed.buffer.text() != ed.buffer.original_text {
                    self.save_edit(ed, true);
                } else {
                    self.last_status = Some("closed".into());
                }
            }
            _ => self.edit = Some(ed),
        }
    }

    /// `:w` / `:wq`: check the text, then write it on a worker (merged as
    /// `DbMsg::Saved`). A rejected text keeps the buffer open, dirty, with
    /// `not saved: <reason>`; nothing is written.
    fn save_edit(&mut self, mut ed: RowEdit, close: bool) {
        if ed.saving.is_some() {
            ed.buffer.set_status_info("saving...");
            self.edit = Some(ed);
            return;
        }
        let text = ed.buffer.text();
        if text == ed.buffer.original_text {
            ed.buffer.dirty = false;
            self.last_status = Some("no changes".into());
            if !close {
                ed.buffer.set_status_info("no changes");
                self.edit = Some(ed);
            }
            return;
        }
        let prepared = edit::prepare(
            &ed.table,
            &ed.key,
            &text,
            ed.json,
            self.doc_validate,
            self.writer_for(&ed.table),
        );
        let p = match prepared {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("not saved: {e}");
                ed.buffer.dirty = true;
                ed.buffer.status = Some((msg.clone(), StatusKind::Error));
                self.last_status = Some(msg);
                self.edit = Some(ed);
                return;
            }
        };
        ed.saving = Some(close);
        self.writes += 1;
        self.last_status = Some(format!("saving {}/{}...", ed.table, render_key(&ed.key)));
        let (kv, tx) = (self.kv.clone(), self.tx.clone());
        let (table, key) = (ed.table.clone(), ed.key.clone());
        self.edit = Some(ed);
        self.rt.spawn(async move {
            let (t, k) = (table.clone(), key.clone());
            let out = tokio::task::spawn_blocking(move || {
                let result = edit::write(&kv, &t, &k, p);
                let stats = kv.tables_with_stats().unwrap_or_default();
                (result, stats)
            })
            .await;
            let (result, stats) = out.unwrap_or_else(|e| (Err(e.to_string()), Vec::new()));
            let _ = tx.send(DbMsg::Saved {
                table,
                key,
                text,
                result,
                stats,
            });
        });
    }

    /// Merge a finished `e` write: the buffer (closed on `:wq`, clean on
    /// `:w`, the error on a failure), the detail, the entry list, sizes;
    /// `config/docs` tells the shell to reload.
    fn merge_saved(
        &mut self,
        table: String,
        key: Vec<u8>,
        text: String,
        result: Result<usize, String>,
        stats: Vec<TableStats>,
    ) {
        self.writes = self.writes.saturating_sub(1);
        let mine = self
            .edit
            .as_ref()
            .is_some_and(|e| e.table == table && e.key == key);
        let close = if mine {
            self.edit
                .as_mut()
                .and_then(|e| e.saving.take())
                .unwrap_or(false)
        } else {
            false
        };
        let n = match result {
            Ok(n) => n,
            Err(e) => {
                let msg = format!("not saved: {e}");
                if mine && let Some(ed) = self.edit.as_mut() {
                    ed.buffer.dirty = true;
                    ed.buffer.status = Some((msg.clone(), StatusKind::Error));
                }
                self.last_status = Some(msg);
                return;
            }
        };
        let msg = format!("saved {table}/{} ({n} bytes)", render_key(&key));
        if mine {
            if close {
                self.edit = None;
            } else if let Some(ed) = self.edit.as_mut() {
                if ed.buffer.text() == text {
                    ed.buffer.dirty = false;
                }
                ed.buffer.original_text = text;
                ed.buffer.set_status_info(&msg);
            }
        }
        self.last_status = Some(msg);
        self.merge_stats(&stats);
        if table == self.entries.tree_name {
            self.refresh_detail_for_cursor();
            // The list again, from the top (the cursor stays).
            self.fetch_more_keys(0);
        }
        if table == DOCS_TABLE {
            self.pending_action = Some(TabAction::ConfigChanged);
        }
    }

    fn render_edit(&mut self, frame: &mut Frame, area: Rect) {
        let Some(ed) = self.edit.as_mut() else { return };
        let [hint, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        let line = Line::from(vec![
            Span::styled(
                format!(" edit {} / {} ", ed.table, render_key(&ed.key)),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightMagenta)
                    .bold(),
            ),
            Span::styled(
                format!(
                    "  {}{}",
                    if ed.json { "json" } else { "text" },
                    if ed.saving.is_some() {
                        "  saving..."
                    } else {
                        ""
                    }
                ),
                Style::default().fg(Color::DarkGray),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), hint);
        ed.buffer.render_with_focus(frame, body, true);
    }

    /// Read `tables_with_stats` on a blocking task; sizes merge in `poll`.
    fn fetch_stats(&self) {
        let kv = self.kv.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            if let Ok(Ok(stats)) = tokio::task::spawn_blocking(move || kv.tables_with_stats()).await
            {
                let _ = tx.send(DbMsg::Stats(stats));
            }
        });
    }

    fn merge_stats(&mut self, stats: &[TableStats]) {
        for t in &mut self.trees {
            if let Some(s) = stats.iter().find(|s| s.name == t.name) {
                t.count = Some(s.rows);
                t.bytes = s.bytes_on_disk;
            }
        }
    }

    /// Run `w` off the render path; the result comes back as `Done`.
    fn start_write(&mut self, w: Write) {
        self.writes += 1;
        self.last_status = Some(match &w {
            Write::Delete { table, .. } => format!("deleting from `{table}`..."),
            Write::Drop { table } => format!("dropping `{table}`..."),
            Write::Compact { table } => format!("compacting `{table}`..."),
        });
        let kv = self.kv.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let job = w.clone();
            let out = tokio::task::spawn_blocking(move || {
                let result = run_write(&*kv, &job);
                let stats = kv.tables_with_stats().unwrap_or_default();
                (result, stats)
            })
            .await;
            let (result, stats) = out.unwrap_or_else(|e| (Err(e.to_string()), Vec::new()));
            let _ = tx.send(DbMsg::Done {
                write: w,
                result,
                stats,
            });
        });
    }

    /// Merge a finished write: the status line, the entry list, the tree.
    fn merge_done(&mut self, write: Write, result: Result<String, String>, stats: Vec<TableStats>) {
        self.writes = self.writes.saturating_sub(1);
        let ok = result.is_ok();
        self.last_status = Some(match result {
            Ok(s) => s,
            Err(e) => format!("failed: {e}"),
        });
        if !ok {
            return;
        }
        match write {
            Write::Delete { table, key } => {
                if table == self.entries.tree_name
                    && let Some(i) = self.entries.keys.iter().position(|k| *k == key)
                {
                    self.entries.keys.remove(i);
                    self.entries.total = self.entries.total.saturating_sub(1);
                    let n = self.visible_entry_count();
                    self.entry_cursor = self.entry_cursor.min(n.saturating_sub(1));
                    self.refresh_detail_for_cursor();
                }
            }
            Write::Drop { .. } => {
                let names: Vec<String> = stats.iter().map(|s| s.name.clone()).collect();
                self.trees = trees_from(names, |n| {
                    stats.iter().find(|s| s.name == n).map(|s| s.rows)
                });
                self.tree_cursor = self.tree_cursor.min(self.trees.len().saturating_sub(1));
                self.focus = Pane::Trees;
                self.load_tree_at_cursor();
            }
            Write::Compact { .. } => {}
        }
        self.merge_stats(&stats);
    }

    fn focused_table(&self) -> Option<String> {
        self.trees.get(self.tree_cursor).map(|t| t.name.clone())
    }

    /// `d`: confirm deleting the selected entry.
    fn start_delete(&mut self) {
        if self.vector.is_some() || self.focus == Pane::Trees {
            self.last_status = Some("d: select a row in Entries first".into());
            return;
        }
        let indices = self.filtered_entry_indices();
        let Some(key) = indices
            .get(self.entry_cursor)
            .and_then(|&i| self.entries.keys.get(i))
            .cloned()
        else {
            self.last_status = Some("d: no row selected".into());
            return;
        };
        self.modal = Some(Modal::Delete {
            table: self.entries.tree_name.clone(),
            key,
        });
    }

    /// `D`: drop the focused table - refused for the protected ones, a
    /// y/n for an empty one, the name typed for one with rows.
    fn start_drop(&mut self) {
        let Some(table) = self.focused_table() else {
            return;
        };
        if PROTECTED.contains(&table.as_str()) {
            self.last_status = Some(format!(
                "`{table}` holds your config - not dropped here (kludge db drop {table} --force)"
            ));
            return;
        }
        let rows = self
            .trees
            .get(self.tree_cursor)
            .and_then(|t| t.count)
            .unwrap_or(0);
        self.modal = Some(if rows == 0 {
            Modal::DropEmpty { table }
        } else {
            let form = Form::new(
                format!("drop `{table}` ({rows} rows) - type its name"),
                "drop",
            )
            .field("table", "");
            Modal::DropTyped { table, rows, form }
        });
    }

    /// A terminal paste: its first line goes into the typed-name drop
    /// form, the vector query or the filter, whichever is open.
    fn paste(&mut self, text: &str) {
        let line = kludge_tab_api::paste_line(text);
        if let Some(m) = self.modal.as_mut() {
            if let Modal::DropTyped { form, .. } = m {
                form.paste(text);
            }
            return;
        }
        if let Some(v) = self.vector.as_mut()
            && v.mode == VectorMode::Editing
        {
            v.query.push_str(&line);
            return;
        }
        if let Some(s) = self.filter_input.as_mut() {
            s.push_str(&line);
            self.entry_cursor = 0;
            self.refresh_text_hits();
            self.refresh_detail_for_cursor();
        }
    }

    /// `/` on the notes table: the store's full-text matches for the
    /// filter typed (FTS5 over titles, bodies, tags; microseconds - on
    /// the key, never in `render`). A hit not loaded yet joins the list.
    fn refresh_text_hits(&mut self) {
        self.text_hits = None;
        let table = self.entries.tree_name.clone();
        let Some(q) = self.filter_input.clone().filter(|q| !q.trim().is_empty()) else {
            return;
        };
        let Some(ts) = self.kv.text_search() else {
            return;
        };
        if !ts.text_tables().contains(&table.as_str()) || table != kludge_storage::NOTES_TABLE {
            return;
        }
        let Ok(hits) = ts.search(&table, &q, KEYS_PAGE) else {
            return;
        };
        let ids: Vec<Vec<u8>> = hits.into_iter().map(|h| h.id.into_bytes()).collect();
        for id in &ids {
            if !self.entries.keys.contains(id) {
                self.entries.keys.push(id.clone());
            }
        }
        self.text_hits = Some((table, q, ids));
    }

    fn modal_key(&mut self, m: Modal, key: &crossterm::event::KeyEvent) {
        match m {
            Modal::Delete { table, key: k } => {
                if key.code == KeyCode::Char('y') {
                    self.start_write(Write::Delete { table, key: k });
                } else {
                    self.last_status = Some("cancelled".into());
                }
            }
            Modal::DropEmpty { table } => {
                if key.code == KeyCode::Char('y') {
                    self.start_write(Write::Drop { table });
                } else {
                    self.last_status = Some("cancelled".into());
                }
            }
            Modal::DropTyped {
                table,
                rows,
                mut form,
            } => match form.handle_key(key) {
                FormOutcome::Continue => self.modal = Some(Modal::DropTyped { table, rows, form }),
                FormOutcome::Cancel => self.last_status = Some("cancelled".into()),
                FormOutcome::Submit if form.value(0).trim() == table => {
                    self.start_write(Write::Drop { table })
                }
                FormOutcome::Submit => {
                    self.last_status = Some(format!(
                        "not dropped: `{}` is not `{table}`",
                        form.value(0).trim()
                    ))
                }
            },
        }
    }

    fn render_modal(&self, frame: &mut Frame, area: Rect) {
        match &self.modal {
            None => {}
            Some(Modal::Delete { table, key }) => profile_grid::render_confirm(
                frame,
                area,
                &format!("delete `{}` from `{table}`?", render_key(key)),
            ),
            Some(Modal::DropEmpty { table }) => profile_grid::render_confirm(
                frame,
                area,
                &format!("drop the empty table `{table}`?"),
            ),
            Some(Modal::DropTyped { form, .. }) => form.render(frame, area),
        }
    }

    /// Pull async results out of the channel into local state. Called
    /// from `Tab::poll` every loop — never from `render` — so a result
    /// that lands while the window is idle still merges and asks for a
    /// redraw. Returns whether any message arrived.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                DbMsg::Entries {
                    tree_name,
                    skip,
                    keys,
                    total,
                    has_more,
                } => {
                    if tree_name == self.entries.tree_name {
                        if skip == 0 {
                            self.entries.keys = keys;
                            let n = self.visible_entry_count();
                            self.entry_cursor = self.entry_cursor.min(n.saturating_sub(1));
                        } else {
                            self.entries.keys.extend(keys);
                        }
                        self.entries.total = total;
                        self.entries.has_more = has_more;
                        self.refresh_detail_for_cursor();
                    }
                }
                DbMsg::Vector {
                    query,
                    top_k,
                    result,
                } => {
                    if let Some(v) = self.vector.as_mut()
                        && v.query == query
                        && v.top_k == top_k
                    {
                        v.in_flight = false;
                        match result {
                            Ok(hits) => {
                                v.hits = hits;
                                v.cursor = 0;
                                v.mode = VectorMode::Browsing;
                                self.last_status =
                                    Some(format!("{} hit(s) for `{query}`", v.hits.len()));
                            }
                            Err(e) => {
                                v.hits.clear();
                                self.last_status = Some(format!("vector search failed: {e}"));
                            }
                        }
                        self.refresh_detail_for_cursor();
                    }
                }
                DbMsg::Stats(stats) => self.merge_stats(&stats),
                DbMsg::Done {
                    write,
                    result,
                    stats,
                } => self.merge_done(write, result, stats),
                DbMsg::Saved {
                    table,
                    key,
                    text,
                    result,
                    stats,
                } => self.merge_saved(table, key, text, result, stats),
            }
        }
        changed
    }

    fn load_tree_at_cursor(&mut self) {
        self.entries = EntriesView::empty();
        self.entry_cursor = 0;
        self.detail = None;
        let Some(node) = self.trees.get(self.tree_cursor).cloned() else {
            return;
        };
        self.entries.tree_name = node.name.clone();
        self.fetch_more_keys(0);
    }

    fn fetch_more_keys(&mut self, skip: usize) {
        let tree_name = self.entries.tree_name.clone();
        if tree_name.is_empty() {
            return;
        }
        let kv = self.kv.clone();
        let tx = self.tx.clone();
        // KvStore::iter_keys is sync; we keep it on a blocking task so
        // a slow read (a big table on a busy disk) doesn't stall
        // the render loop.
        self.rt.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let total = kv.len(&tree_name).unwrap_or(0);
                let keys = kv
                    .iter_keys(&tree_name, skip, KEYS_PAGE)
                    .unwrap_or_default();
                let has_more = skip + keys.len() < total;
                (keys, total, has_more, tree_name)
            })
            .await
            .ok();
            if let Some((keys, total, has_more, tree_name)) = result {
                let _ = tx.send(DbMsg::Entries {
                    tree_name,
                    skip,
                    keys,
                    total,
                    has_more,
                });
            }
        });
    }

    fn move_cursor(&mut self, delta: i32) {
        let len = match self.focus {
            Pane::Trees => self.trees.len(),
            Pane::Entries => self.visible_entry_count(),
            Pane::Detail => return,
        };
        if len == 0 {
            return;
        }
        let cursor = match self.focus {
            Pane::Trees => &mut self.tree_cursor,
            Pane::Entries => match self.vector.as_mut() {
                Some(v) => &mut v.cursor,
                None => &mut self.entry_cursor,
            },
            Pane::Detail => unreachable!(),
        };
        let new = (*cursor as i32 + delta).rem_euclid(len as i32) as usize;
        *cursor = new;
        if matches!(self.focus, Pane::Trees) {
            self.load_tree_at_cursor();
        } else {
            self.refresh_detail_for_cursor();
        }
    }

    fn visible_entry_count(&self) -> usize {
        if let Some(v) = self.vector.as_ref() {
            return v.hits.len();
        }
        self.filtered_entry_indices().len()
    }

    /// Indices into `entries.keys` that survive the filter. When the
    /// filter is unset, returns 0..keys.len(). Re-computed on every
    /// access — keys are bounded at KEYS_PAGE * (load batches), so a
    /// tight loop here is fine.
    fn filtered_entry_indices(&self) -> Vec<usize> {
        let filter = self.filter_input.as_deref().unwrap_or("");
        if filter.is_empty() {
            return (0..self.entries.keys.len()).collect();
        }
        if let Some((table, q, ids)) = &self.text_hits
            && *table == self.entries.tree_name
            && q == filter
        {
            return ids
                .iter()
                .filter_map(|id| self.entries.keys.iter().position(|k| k == id))
                .collect();
        }
        self.entries
            .keys
            .iter()
            .enumerate()
            .filter(|(_, k)| {
                String::from_utf8_lossy(k)
                    .to_lowercase()
                    .contains(&filter.to_lowercase())
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn refresh_detail_for_cursor(&mut self) {
        // Vector mode: detail = the chunk's content + metadata.
        if let Some(v) = self.vector.as_ref() {
            self.detail = v.hits.get(v.cursor).map(|h| {
                DetailView::new(
                    format!(
                        "{}{}  ({}-{})  score {:.3}",
                        h.symbol_label()
                            .map(|l| format!("{l}  "))
                            .unwrap_or_default(),
                        h.path,
                        h.start_line,
                        h.end_line,
                        h.score
                    ),
                    h.snippet.clone(),
                )
            });
            return;
        }

        // Browse mode: load + decode the value at the focused key.
        let indices = self.filtered_entry_indices();
        let Some(&key_idx) = indices.get(self.entry_cursor) else {
            self.detail = None;
            return;
        };
        let Some(key) = self.entries.keys.get(key_idx).cloned() else {
            self.detail = None;
            return;
        };
        let Ok(Some(value)) = self.kv.get(&self.entries.tree_name, &key) else {
            self.detail = Some(DetailView::new(
                render_key(&key),
                "(missing - entry was deleted between load and read)".into(),
            ));
            return;
        };
        let (body, masked) = decode_value(&self.entries.tree_name, &value);
        self.detail = Some(if masked {
            DetailView::masked(render_key(&key), body)
        } else {
            DetailView::new(render_key(&key), body)
        });
    }

    /// The selected entry's key (browse mode).
    fn selected_key(&self) -> Option<Vec<u8>> {
        let indices = self.filtered_entry_indices();
        indices
            .get(self.entry_cursor)
            .and_then(|&i| self.entries.keys.get(i))
            .cloned()
    }

    /// `r` on a row with secrets: the real value in the detail, or back
    /// to the masked form. Whether the key was this (a masked row in
    /// browse mode); anywhere else `r` stays inert. The value goes to the
    /// viewer only - never the status line.
    fn toggle_reveal(&mut self) -> bool {
        if self.vector.is_some() {
            return false;
        }
        let revealed = match self.detail.as_ref().and_then(|d| d.secret.as_ref()) {
            Some(s) => s.revealed,
            None => return false,
        };
        if revealed {
            self.remask();
            return true;
        }
        let value = self
            .selected_key()
            .and_then(|k| self.kv.get(&self.entries.tree_name, &k).ok().flatten());
        let Some(value) = value else {
            self.last_status = Some("r: the row is gone".into());
            return true;
        };
        if let Some(d) = self.detail.as_mut() {
            d.set_body(decode_plain(&value));
            if let Some(s) = d.secret.as_mut() {
                s.revealed = true;
            }
        }
        true
    }

    /// A revealed row goes back to masked (the detail was left).
    fn remask(&mut self) {
        if let Some(d) = self.detail.as_mut() {
            d.remask();
        }
    }

    fn jump_to_focused_chunk(&mut self) {
        let Some(v) = self.vector.as_ref() else {
            return;
        };
        let Some(hit) = v.hits.get(v.cursor).cloned() else {
            return;
        };
        // Hit::path is repo-relative — but we don't carry repo_root on
        // the Hit. The chunk record on disk has it; fetch it.
        let abs = self.resolve_chunk_path(&hit);
        if let Some(path) = abs {
            self.pending_action = Some(TabAction::OpenInEditorTab(path));
            self.last_status = Some(format!("opening {} in editor...", hit.path));
        } else {
            self.last_status = Some(format!("could not resolve absolute path for {}", hit.path));
        }
    }

    /// Vector search returns `Hit { path, start_line, … }` where path is
    /// repo-relative. To open it in the editor we need the absolute
    /// path. We pull it from the dir map's recorded `root` (set by the
    /// last `!index`).
    fn resolve_chunk_path(&self, hit: &Hit) -> Option<PathBuf> {
        // Walk the chunks tree until we find a record matching `path`
        // and read its `repo_root`. Cheap enough for v1; if it ever
        // matters, cache the (path → abs) lookup.
        for (_, value) in self.kv.iter("coder/index/chunks", 0, usize::MAX).ok()? {
            let rec: serde_json::Value = serde_json::from_slice(&value).ok()?;
            if rec.get("path").and_then(|p| p.as_str()) == Some(&hit.path) {
                let root = rec.get("repo_root").and_then(|p| p.as_str())?;
                return Some(PathBuf::from(root).join(&hit.path));
            }
        }
        None
    }

    fn start_vector_search(&mut self) {
        self.vector = Some(VectorState {
            mode: VectorMode::Editing,
            query: String::new(),
            top_k: VECTOR_K_DEFAULT,
            in_flight: false,
            hits: Vec::new(),
            cursor: 0,
        });
        self.focus = Pane::Entries;
    }

    fn submit_vector_search(&mut self) {
        let Some(v) = self.vector.as_mut() else {
            return;
        };
        if v.query.trim().is_empty() {
            self.vector = None;
            return;
        }
        v.in_flight = true;
        v.mode = VectorMode::Browsing;
        // Capture the query/top_k twice so we can both pass them into
        // the search and echo them back in the response (so `drain` can
        // ignore stale results that don't match the latest request).
        let query_for_search = v.query.clone();
        let query_for_echo = v.query.clone();
        let top_k = v.top_k;
        let index = self.index.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || index.search(&query_for_search, top_k))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
            let _ = tx.send(DbMsg::Vector {
                query: query_for_echo,
                top_k,
                result,
            });
        });
    }

    fn show_more_vector(&mut self) {
        let Some(v) = self.vector.as_mut() else {
            return;
        };
        v.top_k = (v.top_k * 2).min(200);
        self.submit_vector_search();
    }

    fn cycle_focus(&mut self, forward: bool) {
        self.focus = match (self.focus, forward) {
            (Pane::Trees, true) => Pane::Entries,
            (Pane::Entries, true) => Pane::Detail,
            (Pane::Detail, true) => Pane::Trees,
            (Pane::Trees, false) => Pane::Detail,
            (Pane::Entries, false) => Pane::Trees,
            (Pane::Detail, false) => Pane::Entries,
        };
    }

    fn render_trees(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Trees;
        let items: Vec<ListItem> = self
            .trees
            .iter()
            .map(|t| {
                let pad = "  ".repeat(t.depth as usize);
                let count = match (t.count, t.bytes) {
                    (Some(n), Some(b)) => format!(" ({n}, {})", short_bytes(b)),
                    (Some(n), None) => format!(" ({n})"),
                    (None, _) => String::new(),
                };
                let line = Line::from(vec![
                    Span::raw(pad),
                    Span::styled(t.leaf.clone(), Style::default().fg(Color::Gray)),
                    Span::styled(count, Style::default().fg(Color::DarkGray)),
                ]);
                ListItem::new(line)
            })
            .collect();
        let block = pane_block(" Trees ", focused);
        let list = List::new(items)
            .block(block)
            .highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !self.trees.is_empty() {
            state.select(Some(self.tree_cursor.min(self.trees.len() - 1)));
        }
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn render_entries(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Entries;
        let title = if let Some(v) = self.vector.as_ref() {
            let suffix = if v.in_flight {
                " | searching...".to_string()
            } else {
                format!(" | top {}", v.top_k)
            };
            format!(" Vector{suffix} ")
        } else {
            let mut t = format!(" {} ", self.entries.tree_name);
            if !self.entries.keys.is_empty() {
                t.push_str(&format!(" | {} entries ", self.entries.total));
                if self.entries.has_more {
                    t.push_str("(M to load more) ");
                }
            }
            t
        };

        // Vector input row, when in editing mode.
        let body_area = if let Some(v) = self.vector.as_ref()
            && v.mode == VectorMode::Editing
        {
            let v_layout =
                Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).split(area);
            let prompt = Paragraph::new(Line::from(vec![
                Span::styled("vector> ", Style::default().fg(Color::LightCyan).bold()),
                Span::raw(v.query.clone()),
            ]))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::LightCyan)),
            );
            frame.render_widget(prompt, v_layout[0]);
            let row = v_layout[0].inner(ratatui::layout::Margin::new(1, 1));
            let col = "vector> ".len() + Span::raw(v.query.as_str()).width();
            kludge_tab_api::place_cursor_at_col(frame, row, col);
            v_layout[1]
        } else if self.filter_input.is_some() {
            let f_layout =
                Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).split(area);
            let prompt = Paragraph::new(Line::from(vec![
                Span::styled("filter> ", Style::default().fg(Color::LightYellow).bold()),
                Span::raw(self.filter_input.clone().unwrap_or_default()),
            ]))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::LightYellow)),
            );
            frame.render_widget(prompt, f_layout[0]);
            let row = f_layout[0].inner(ratatui::layout::Margin::new(1, 1));
            let typed = Span::raw(self.filter_input.as_deref().unwrap_or_default()).width();
            kludge_tab_api::place_cursor_at_col(frame, row, "filter> ".len() + typed);
            f_layout[1]
        } else {
            area
        };

        let block = pane_block(&title, focused);
        let inner = block.inner(body_area);
        frame.render_widget(block, body_area);

        if let Some(v) = self.vector.as_ref() {
            // Vector results list
            let items: Vec<ListItem> = v
                .hits
                .iter()
                .map(|h| ListItem::new(vector_row(h)))
                .collect();
            let list = List::new(items).highlight_style(highlight(focused));
            let mut state = ListState::default();
            if !v.hits.is_empty() {
                state.select(Some(v.cursor.min(v.hits.len() - 1)));
            }
            frame.render_stateful_widget(list, inner, &mut state);
            return;
        }

        let indices = self.filtered_entry_indices();
        let items: Vec<ListItem> = indices
            .iter()
            .map(|&i| {
                let key = &self.entries.keys[i];
                ListItem::new(Line::from(Span::raw(render_key(key))))
            })
            .collect();
        let list = List::new(items).highlight_style(highlight(focused));
        let mut state = ListState::default();
        if !indices.is_empty() {
            state.select(Some(self.entry_cursor.min(indices.len() - 1)));
        }
        frame.render_stateful_widget(list, inner, &mut state);
    }

    fn render_detail(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Detail;
        let Some(d) = self.detail.as_mut() else {
            let block = pane_block(" Detail ", focused);
            let para = Paragraph::new("(select an entry)")
                .block(block)
                .wrap(Wrap { trim: false });
            frame.render_widget(para, area);
            return;
        };
        let v = &d.pane.view;
        // A masked table's row says which form is shown (and copied).
        let state = d
            .secret_state()
            .map(|s| format!(" {s} "))
            .unwrap_or_default();
        let title = format!(
            " {}  L{}/{} {} {state}",
            d.key_label,
            v.cursor + 1,
            d.pane.doc.lines(),
            v.mode_label()
        );
        let block = pane_block(&title, focused);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        d.pane.render(frame, inner, focused, false, None);
    }

    /// The Detail pane has the keys: the read-only vim vocabulary over
    /// the value; `h` at column 0 goes back to the entries, `Enter` edits
    /// the row. Whether it took the key.
    fn detail_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        let Some(d) = self.detail.as_mut() else {
            return false;
        };
        if !d.pane.busy() {
            match key.code {
                KeyCode::Char('h') | KeyCode::Left if d.pane.at_left_edge() => {
                    self.focus = Pane::Entries;
                    self.remask();
                    return true;
                }
                // Not in the viewer vocabulary: a masked row's reveal.
                KeyCode::Char('r') if d.secret.is_some() => return self.toggle_reveal(),
                KeyCode::Enter => {
                    self.start_edit();
                    return true;
                }
                KeyCode::Tab | KeyCode::BackTab => return false,
                _ => {}
            }
        }
        match d.pane.key(key, &self.regs) {
            PaneKey::Pass => {
                // An edit key (`d` `x` `p` ...) does nothing here; `Esc`
                // with nothing to drop goes back to the entries.
                if key.code == KeyCode::Esc {
                    if d.pane.view.search.take().is_none() {
                        self.focus = Pane::Entries;
                        self.remask();
                    }
                    return true;
                }
                matches!(key.code, KeyCode::Char(c) if kludge_buffer::viewer::EDIT_KEYS.contains(&c))
            }
            PaneKey::Done => true,
            PaneKey::Note(n) => {
                self.last_status = Some(n);
                true
            }
            PaneKey::Error(e) => {
                self.last_status = Some(e);
                true
            }
        }
    }

    /// The detail has the keys (digits are counts, `?` searches back).
    fn detail_focused(&self) -> bool {
        self.focus == Pane::Detail && self.detail.is_some() && self.vector.is_none()
    }

    /// The rows of the state's table ([`DbTab::here`]) the footer shows,
    /// in the table's order: a row about masked rows (`r`) only while the
    /// row in view is masked - and then first, the most useful key there.
    pub(crate) fn footer_rows(&self) -> Vec<kludge_tab_api::HereKey> {
        let masked = self
            .detail
            .as_ref()
            .and_then(DetailView::secret_state)
            .is_some();
        let about_masked = |full: &str| full.contains("masked row");
        let mut rows: Vec<kludge_tab_api::HereKey> = self
            .here()
            .keys
            .iter()
            .filter(|(_, _, full)| masked || !about_masked(full))
            .copied()
            .collect();
        rows.sort_by_key(|(_, _, full)| !about_masked(full));
        rows
    }

    /// The footer's tail: `? keys`, or `F1 keys` while `?` is typed (a
    /// prompt, the row editor) or searches back (the detail).
    pub(crate) fn footer_tail(&self) -> kludge_tab_api::Hint {
        kludge_tab_api::help_tail(!(self.captures_input() || self.detail_focused()))
    }

    /// The permanent key row under the panes, `width` wide: the state
    /// (`masked` / `revealed` on a masked row's detail), then the keys of
    /// the pane or prompt in front from its table ([`Self::footer_rows`],
    /// `... 1/n` when they do not all fit, the tail last).
    pub(crate) fn footer_line(&self, width: usize) -> String {
        let state = match (self.focus, self.vector.is_none()) {
            (Pane::Detail, true) if self.edit.is_none() && self.modal.is_none() => self
                .detail
                .as_ref()
                .and_then(DetailView::secret_state)
                .unwrap_or(""),
            _ => "",
        };
        let lead = if state.is_empty() {
            " ".to_string()
        } else {
            format!(" {state}  ")
        };
        let room = width.saturating_sub(lead.chars().count());
        let keys = kludge_tab_api::table_line(&self.footer_rows(), room, &self.footer_tail());
        format!("{lead}{}", keys.text)
    }

    /// The focused pane / prompt's table (its Here section, and the
    /// footer's keys: [`DbTab::footer_line`]).
    fn here(&self) -> &'static HelpTable {
        if self.edit.is_some() {
            return &DB_EDIT;
        }
        if let Some(m) = &self.modal {
            return match m {
                Modal::DropTyped { .. } => &DB_DROP,
                _ => &DB_CONFIRM,
            };
        }
        if self.filter_input.is_some() {
            return &DB_FILTER;
        }
        if self.detail.as_ref().is_some_and(|d| d.pane.typing()) {
            return &DB_DETAIL_SEARCH;
        }
        match self.vector.as_ref().map(|v| v.mode) {
            Some(VectorMode::Editing) => return &DB_VEC_PROMPT,
            Some(VectorMode::Browsing) => return &DB_VEC_HITS,
            None => {}
        }
        match self.focus {
            Pane::Trees => &DB_TREES,
            Pane::Entries => &DB_ENTRIES,
            Pane::Detail => &DB_DETAIL,
        }
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        let line = Line::from(Span::styled(
            self.footer_line(usize::from(area.width)),
            Style::default().fg(Color::DarkGray),
        ));
        frame.render_widget(Paragraph::new(line), area);
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let line = match &self.last_status {
            Some(s) => Line::from(Span::styled(
                format!(" {s}"),
                Style::default().fg(Color::DarkGray),
            )),
            None => Line::raw(""),
        };
        frame.render_widget(Paragraph::new(line), area);
    }
}

impl Tab for DbTab {
    fn claims_digit_key(&self, _c: char) -> bool {
        // The detail is a vim viewer: digits are counts.
        self.detail_focused()
    }

    fn claims_help_key(&self) -> bool {
        // ... and `?` searches back (F1 still helps).
        self.detail_focused()
    }

    fn name(&self) -> &str {
        "DB"
    }

    /// A detached session: a revealed secret goes back to masked.
    fn shed_caches(&mut self) {
        self.remask();
    }

    /// Merge key pages and vector-search results here, every loop —
    /// never in `render`.
    fn poll(&mut self) -> bool {
        if std::mem::take(&mut self.stats_wanted) {
            self.fetch_stats();
        }
        self.drain()
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let v = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);
        let cols = Layout::horizontal([
            Constraint::Percentage(22),
            Constraint::Percentage(33),
            Constraint::Fill(1),
        ])
        .split(v[0]);
        if self.edit.is_some() {
            self.render_edit(frame, v[0]);
        } else {
            self.render_trees(frame, cols[0]);
            self.render_entries(frame, cols[1]);
            self.render_detail(frame, cols[2]);
        }
        self.render_status(frame, v[1]);
        self.render_footer(frame, v[2]);
        self.render_modal(frame, v[0]);

        // Refresh detail every render so the right column stays in sync
        // with the cursor without explicit refresh elsewhere.
        // (Cheap — only does work if the focused entry actually changed.)
    }

    fn captures_input(&self) -> bool {
        // While the user is typing into a filter / vector prompt we
        // need every key, so the global Tab cycle / 1..9 / q don't
        // intercept. Otherwise behave normally.
        self.edit.is_some()
            || self.modal.is_some()
            || self.filter_input.is_some()
            || self.detail.as_ref().is_some_and(|d| d.pane.typing())
            || self
                .vector
                .as_ref()
                .map(|v| v.mode == VectorMode::Editing)
                .unwrap_or(false)
    }

    fn handle_event(&mut self, event: &Event) {
        // An open row editor owns every key and paste.
        if let Some(ed) = self.edit.take() {
            self.edit_event(ed, event);
            return;
        }
        if let Event::Paste(text) = event {
            self.paste(text);
            return;
        }
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }

        // A write's popup owns every key.
        if let Some(m) = self.modal.take() {
            self.modal_key(m, key);
            return;
        }

        // Vector input mode: capture every key into the query buffer.
        if let Some(v) = self.vector.as_mut()
            && v.mode == VectorMode::Editing
        {
            match key.code {
                KeyCode::Esc => self.vector = None,
                KeyCode::Enter => self.submit_vector_search(),
                KeyCode::Backspace => {
                    v.query.pop();
                }
                KeyCode::Char(c) => v.query.push(c),
                _ => {}
            }
            return;
        }

        // Filter input mode: same shape as vector input.
        if self.filter_input.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.filter_input = None;
                    self.text_hits = None;
                }
                KeyCode::Enter => {
                    // Apply (already applied live); just close the prompt.
                    self.entry_cursor = 0;
                    self.refresh_detail_for_cursor();
                }
                KeyCode::Backspace => {
                    if let Some(s) = self.filter_input.as_mut() {
                        s.pop();
                    }
                    self.entry_cursor = 0;
                    self.refresh_text_hits();
                    self.refresh_detail_for_cursor();
                }
                KeyCode::Char(c) => {
                    if let Some(s) = self.filter_input.as_mut() {
                        s.push(c);
                    }
                    self.entry_cursor = 0;
                    self.refresh_text_hits();
                    self.refresh_detail_for_cursor();
                }
                _ => {}
            }
            return;
        }

        // The Detail pane is a read-only vim viewer over the value.
        if self.detail_focused() && self.detail_key(key) {
            return;
        }

        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char('h') | KeyCode::Left => {
                if matches!(self.focus, Pane::Entries) {
                    self.focus = Pane::Trees;
                } else if matches!(self.focus, Pane::Detail) {
                    self.focus = Pane::Entries;
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if matches!(self.focus, Pane::Trees) {
                    self.focus = Pane::Entries;
                } else if matches!(self.focus, Pane::Entries) {
                    self.focus = Pane::Detail;
                }
            }
            KeyCode::Tab => self.cycle_focus(true),
            KeyCode::BackTab => self.cycle_focus(false),
            KeyCode::Char('g') => {
                match self.focus {
                    Pane::Trees => self.tree_cursor = 0,
                    Pane::Entries => self.entry_cursor = 0,
                    Pane::Detail => {}
                }
                if matches!(self.focus, Pane::Trees) {
                    self.load_tree_at_cursor();
                } else {
                    self.refresh_detail_for_cursor();
                }
            }
            KeyCode::Char('G') => match self.focus {
                Pane::Trees => {
                    self.tree_cursor = self.trees.len().saturating_sub(1);
                    self.load_tree_at_cursor();
                }
                Pane::Entries => {
                    self.entry_cursor = self.visible_entry_count().saturating_sub(1);
                    self.refresh_detail_for_cursor();
                }
                Pane::Detail => {}
            },
            KeyCode::Char('R') => {
                self.trees = discover_trees(&*self.kv);
                self.load_tree_at_cursor();
                self.fetch_stats();
                self.last_status = Some("refreshed".into());
            }
            KeyCode::Char('d') => self.start_delete(),
            KeyCode::Char('e') => self.start_edit(),
            KeyCode::Char('D') => self.start_drop(),
            KeyCode::Char('C') => {
                if let Some(table) = self.focused_table() {
                    self.start_write(Write::Compact { table });
                }
            }
            KeyCode::Char('M') => {
                if self.vector.is_some() {
                    self.show_more_vector();
                } else if self.entries.has_more {
                    self.fetch_more_keys(self.entries.keys.len());
                }
            }
            KeyCode::Char('/') => self.filter_input = Some(String::new()),
            KeyCode::Char('v') => self.start_vector_search(),
            KeyCode::Esc => {
                if self.vector.is_some() {
                    self.vector = None;
                    self.refresh_detail_for_cursor();
                }
            }
            // Vector results: open the chunk. Browse: a table opens its
            // entries, an entry its detail.
            KeyCode::Enter => match (self.vector.is_some(), self.focus) {
                (true, _) => self.jump_to_focused_chunk(),
                (false, Pane::Trees) => self.focus = Pane::Entries,
                (false, Pane::Entries) => self.focus = Pane::Detail,
                (false, Pane::Detail) => {}
            },
            // A masked table's row: its detail, revealed. Elsewhere inert.
            KeyCode::Char('r') if self.focus == Pane::Entries => {
                let masked = self.detail.as_ref().is_some_and(|d| d.secret.is_some());
                if masked && self.toggle_reveal() {
                    self.focus = Pane::Detail;
                }
            }
            _ => {}
        }
        // A reveal lasts while its detail has the keys.
        if self.focus != Pane::Detail {
            self.remask();
        }
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    /// Every DB view table, the table list first: the one source of its
    /// help (the Notes tab lists them after its own).
    fn help_tables(&self) -> Vec<&'static HelpTable> {
        DB_TABLES.to_vec()
    }

    /// The focused pane / prompt's table.
    fn here_table(&self) -> Option<&'static HelpTable> {
        Some(self.here())
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let mut summary = format!("db: {} trees", self.trees.len());
        if !self.entries.tree_name.is_empty() {
            summary.push_str(&format!(" | viewing {}", self.entries.tree_name));
        }
        let mut attachments: Vec<Attachment> = Vec::new();
        if let Some(d) = self.detail.as_ref() {
            // A revealed secret stays on the screen: the chat gets the
            // masked form.
            let body = d.secret.as_ref().map_or(&d.body, |s| &s.masked);
            attachments.push(Attachment::Text {
                label: format!("db entry: {}", d.key_label),
                body: body.clone(),
            });
        }
        Some(ChatContext {
            kind: "db",
            summary,
            attachments,
        })
    }
}

impl EntriesView {
    fn empty() -> Self {
        Self {
            tree_name: String::new(),
            keys: Vec::new(),
            total: 0,
            has_more: false,
        }
    }
}

fn discover_trees(kv: &dyn KvStore) -> Vec<TreeNode> {
    // Cache the count once at discovery.
    trees_from(kv.tables().unwrap_or_default(), |n| kv.len(n).ok())
}

fn trees_from(mut names: Vec<String>, count: impl Fn(&str) -> Option<usize>) -> Vec<TreeNode> {
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let depth = name.matches('/').count() as u16;
            let leaf = name.rsplit('/').next().unwrap_or(&name).to_string();
            TreeNode {
                count: count(&name),
                bytes: None,
                name,
                leaf,
                depth,
            }
        })
        .collect()
}

/// One write against the store, as the status line reports it.
fn run_write(kv: &dyn KvStore, w: &Write) -> Result<String, String> {
    let r = run_write_inner(kv, w);
    // Stored cloud credentials removed: sessions drop their copies.
    if let Write::Delete { table, .. } | Write::Drop { table } = w
        && table == kludge_storage::CLOUD_CREDS_TABLE
        && r.is_ok()
    {
        kludge_storage::bump_cloud_creds_generation();
    }
    r
}

fn run_write_inner(kv: &dyn KvStore, w: &Write) -> Result<String, String> {
    match w {
        Write::Delete { table, key } => {
            let n = kv.delete_row(table, key)?;
            Ok(if n == 0 {
                format!("`{}` was already gone from `{table}`", render_key(key))
            } else {
                format!(
                    "deleted `{}` from `{table}` | C compacts to reclaim the space",
                    render_key(key)
                )
            })
        }
        Write::Drop { table } => {
            if PROTECTED.contains(&table.as_str()) {
                return Err(format!("`{table}` is protected"));
            }
            let rows = kv.len(table)?;
            kv.drop_table(table)?;
            Ok(format!("dropped `{table}` ({rows} rows)"))
        }
        Write::Compact { table } => {
            let r = kv.compact(table)?;
            Ok(match (r.bytes_before, r.bytes_after) {
                (Some(b), Some(a)) => format!(
                    "compacted `{table}`: {} -> {} ({} free pages handed back)",
                    short_bytes(b),
                    short_bytes(a),
                    r.versions_removed
                ),
                _ => format!("compacted `{table}`"),
            })
        }
    }
}

/// `512B` / `1.5K` / `3.0M` - short, for the table list.
fn short_bytes(b: u64) -> String {
    const UNITS: [&str; 4] = ["B", "K", "M", "G"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b}B")
    } else {
        format!("{v:.1}{}", UNITS[u])
    }
}

fn render_key(key: &[u8]) -> String {
    // Show as UTF-8 if it's printable-ish, otherwise hex. Most kludge
    // keys are either readable ascii (e.g. "repo_meta") or sha256 hex
    // (e.g. chunk ids), so the lossy form is friendly.
    if key.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        String::from_utf8_lossy(key).into_owned()
    } else {
        format!("(bytes, {} bytes)", key.len())
    }
}

/// The Detail's body for a row of `tree_name`, and whether anything in it
/// is masked.
fn decode_value(tree_name: &str, value: &[u8]) -> (String, bool) {
    decode_value_at(tree_name, value, unix_now())
}

/// [`decode_value`] at `now` (unix seconds): the masking is
/// `kludge_storage::mask_value`'s, the rule `kludge db rows` / `get`
/// share. A masked table's value is [`mask_secret`]ed (its shape and the
/// expiry comments); another value with a secret in it (a profile's
/// secret var, a `password` field) is the masked JSON and a note; the
/// rest decodes as it is.
fn decode_value_at(tree_name: &str, value: &[u8], now: i64) -> (String, bool) {
    if MASKED.contains(&tree_name) {
        return (mask_secret(tree_name, value, now), true);
    }
    let m = kludge_storage::mask_value(tree_name, value);
    if m.masked {
        let note = secret_note(tree_name);
        return (format!("{}\n\n({note})", m.shown.pretty()), true);
    }
    (decode_plain(value), false)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The note under a masked table's value: how to see it, how it goes.
fn secret_note(tree_name: &str) -> &'static str {
    if tree_name == kludge_storage::HTTP_OAUTH_TOKENS_TABLE {
        "secret: r reveals, o on the request in the HTTP tab clears it"
    } else if tree_name == kludge_storage::CLOUD_VALKEY_TABLE {
        "secret: r reveals, kludge cloud valkey rm removes it"
    } else if tree_name == kludge_storage::CLOUD_CREDS_TABLE {
        "secret: r reveals, kludge cloud logout removes it"
    } else {
        "secret values masked: r reveals"
    }
}

/// A secret table's value with no secret in it: JSON keeps its shape
/// (keys, numbers, booleans, null) with every string `********`
/// (`kludge_storage::mask_value`) and the timestamps explained against
/// `now`; anything else is the mask and its size. Then a blank line and
/// the note.
fn mask_secret(tree_name: &str, value: &[u8], now: i64) -> String {
    let note = secret_note(tree_name);
    match kludge_storage::mask_value(tree_name, value).shown {
        kludge_storage::Shown::Json(v) => format!("{}\n\n({note})", commented_json(&v, now)),
        _ => format!("{MASKED_VALUE}\n\n({note}; {} bytes)", value.len()),
    }
}

/// Integer fields read as unix seconds (when they look like a date).
const TIME_FIELDS: [&str; 4] = ["expires_at", "fetched_at", "expiry", "expires"];

/// `v` (already masked) pretty-printed (2 spaces, serde_json's layout);
/// a [`TIME_FIELDS`] value gets a `// exp in 52m` / `// 7m ago` comment.
fn commented_json(v: &serde_json::Value, now: i64) -> String {
    let mut lines: Vec<(String, Option<String>)> = Vec::new();
    comment_lines(v, String::new(), 0, None, now, &mut lines);
    lines
        .into_iter()
        .map(|(text, comment)| match comment {
            Some(c) => format!("{text} // {c}"),
            None => text,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Push `v`'s lines (each `(text, comment)`), the first after `head`
/// (the indent and `"key": `); `field` is the key it sits under.
fn comment_lines(
    v: &serde_json::Value,
    head: String,
    depth: usize,
    field: Option<&str>,
    now: i64,
    out: &mut Vec<(String, Option<String>)>,
) {
    use serde_json::Value;
    let pad = |d: usize| "  ".repeat(d);
    // The children's lines, commas between them.
    let children = |items: Vec<(String, Option<&str>, &Value)>,
                    out: &mut Vec<(String, Option<String>)>| {
        let n = items.len();
        for (i, (h, f, child)) in items.into_iter().enumerate() {
            comment_lines(child, h, depth + 1, f, now, out);
            if i + 1 < n
                && let Some(last) = out.last_mut()
            {
                last.0.push(',');
            }
        }
    };
    match v {
        Value::Object(map) if map.is_empty() => out.push((format!("{head}{{}}"), None)),
        Value::Array(a) if a.is_empty() => out.push((format!("{head}[]"), None)),
        Value::Object(map) => {
            out.push((format!("{head}{{"), None));
            let items = map
                .iter()
                .map(|(k, c)| {
                    let key = serde_json::to_string(k).unwrap_or_default();
                    (format!("{}{key}: ", pad(depth + 1)), Some(k.as_str()), c)
                })
                .collect();
            children(items, out);
            out.push((format!("{}}}", pad(depth)), None));
        }
        Value::Array(a) => {
            out.push((format!("{head}["), None));
            let items = a.iter().map(|c| (pad(depth + 1), None, c)).collect();
            children(items, out);
            out.push((format!("{}]", pad(depth)), None));
        }
        Value::String(s) => out.push((
            format!("{head}{}", serde_json::to_string(s).unwrap_or_default()),
            None,
        )),
        Value::Number(n) => {
            let comment = field
                .filter(|f| TIME_FIELDS.contains(f))
                .and_then(|f| n.as_i64().map(|t| (f, t)))
                .filter(|(_, t)| (1_000_000_000..=100_000_000_000).contains(t))
                .map(|(f, t)| time_comment(f, t, now));
            out.push((format!("{head}{n}"), comment));
        }
        Value::Bool(b) => out.push((format!("{head}{b}"), None)),
        Value::Null => out.push((format!("{head}null"), None)),
    }
}

/// `exp in 52m` / `expired 3m ago` for an expiry, `7m ago` / `in 2m`
/// for `fetched_at`.
fn time_comment(field: &str, t: i64, now: i64) -> String {
    let d = t - now;
    match (field == "fetched_at", d > 0) {
        (false, true) => format!("exp in {}", span(d)),
        (false, false) => format!("expired {} ago", span(-d)),
        (true, true) => format!("in {}", span(d)),
        (true, false) => format!("{} ago", span(-d)),
    }
}

/// `45s`, `52m`, `2h 5m`, `3d 4h`.
fn span(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3_600 => format!("{}m", s / 60),
        3_600..86_400 => match (s / 3_600, s % 3_600 / 60) {
            (h, 0) => format!("{h}h"),
            (h, m) => format!("{h}h {m}m"),
        },
        _ => match (s / 86_400, s % 86_400 / 3_600) {
            (d, 0) => format!("{d}d"),
            (d, h) => format!("{d}d {h}h"),
        },
    }
}

/// A value as it is (`kludge_storage::shown_value`, as `kludge db get
/// --reveal` decodes it): pretty JSON, else text (a config document's
/// TOML), else `(binary, N bytes)` and a small hex preview rather than
/// megabytes.
fn decode_plain(value: &[u8]) -> String {
    match kludge_storage::shown_value(value) {
        b @ kludge_storage::Shown::Binary(_) => {
            let preview = hex_preview(value, HEX_PREVIEW_BYTES);
            format!("{}\n\n{preview}", b.pretty())
        }
        shown => shown.pretty(),
    }
}

fn hex_preview(bytes: &[u8], max: usize) -> String {
    let take = bytes.len().min(max);
    let mut out = String::new();
    for chunk in bytes[..take].chunks(16) {
        let hex: String = chunk.iter().map(|b| format!("{:02x} ", b)).collect();
        let ascii: String = chunk
            .iter()
            .map(|b| {
                if b.is_ascii_graphic() || *b == b' ' {
                    *b as char
                } else {
                    '.'
                }
            })
            .collect();
        out.push_str(&format!("{:<48} {}\n", hex, ascii));
    }
    if bytes.len() > take {
        out.push_str(&format!("... ({} more bytes)\n", bytes.len() - take));
    }
    out
}

#[cfg(test)]
mod mask_tests {
    use super::*;
    use kludge_storage::{CLOUD_CREDS_TABLE, HTTP_OAUTH_TOKENS_TABLE};

    const EXP: i64 = 1_792_345_678;
    const NOW: i64 = EXP - 52 * 60;

    /// `v` as a masked table's row shows it: masked by the shared rule,
    /// then commented.
    fn masked_json(v: &serde_json::Value, now: i64) -> String {
        let m = kludge_storage::mask_value(CLOUD_CREDS_TABLE, v.to_string().as_bytes());
        match m.shown {
            kludge_storage::Shown::Json(j) => commented_json(&j, now),
            other => panic!("{other:?}"),
        }
    }

    /// An OAuth token row: the shape, `********` for each string, the
    /// expiry and fetch times explained, the note.
    #[test]
    fn an_oauth_token_shows_its_shape_and_times() {
        let fetched = NOW - 7 * 60;
        let raw = format!(
            r#"{{"access_token":"at-SECRET-1","expires_at":{EXP},"fetched_at":{fetched},"refresh_token":"rt-SECRET-2"}}"#
        );
        let out = mask_secret(HTTP_OAUTH_TOKENS_TABLE, raw.as_bytes(), NOW);
        assert_eq!(
            out,
            format!(
                "{{\n  \"access_token\": \"********\",\n  \"expires_at\": {EXP}, // exp in 52m\n  \"fetched_at\": {fetched}, // 7m ago\n  \"refresh_token\": \"********\"\n}}\n\n(secret: r reveals, o on the request in the HTTP tab clears it)"
            )
        );
        assert!(!out.contains("SECRET"));
        // Through the table check, at a given time.
        assert_eq!(
            decode_value_at(HTTP_OAUTH_TOKENS_TABLE, raw.as_bytes(), NOW),
            (out, true)
        );
        // Another table: a secret-looking field masked (the shared rule),
        // a plain value as it is.
        let (body, masked) = decode_value_at("t", raw.as_bytes(), NOW);
        assert!(masked && !body.contains("SECRET"), "{body}");
        assert!(
            body.ends_with("\n\n(secret values masked: r reveals)"),
            "{body}"
        );
        assert_eq!(
            decode_value_at("t", br#"{"a":"b"}"#, NOW),
            (decode_plain(br#"{"a":"b"}"#), false)
        );
    }

    /// Nested objects and arrays recurse; strings anywhere are masked,
    /// numbers / booleans / null stay; the layout is serde_json's pretty
    /// one with the strings swapped.
    #[test]
    fn nested_json_masks_every_string() {
        let raw = br#"{"a":[1,"x-SECRET",{"b":"y-SECRET","c":false}],"d":null,"e":{},"f":[],"g":{"h":[["i-SECRET"]],"n":2.5}}"#;
        let v: serde_json::Value = serde_json::from_slice(raw).unwrap();
        let got = masked_json(&v, NOW);
        assert!(!got.contains("SECRET"), "{got}");
        fn swap(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::String(s) => *s = MASKED_VALUE.into(),
                serde_json::Value::Array(a) => a.iter_mut().for_each(swap),
                serde_json::Value::Object(m) => m.values_mut().for_each(swap),
                _ => {}
            }
        }
        let mut want = v.clone();
        swap(&mut want);
        assert_eq!(got, serde_json::to_string_pretty(&want).unwrap());
        assert!(got.contains("\"c\": false") && got.contains("\"d\": null"));
        assert!(got.contains("\"n\": 2.5") && got.contains("\"e\": {}"));
        // A bare string is masked too.
        assert_eq!(
            masked_json(&serde_json::json!("SECRET"), NOW),
            "\"********\""
        );
    }

    /// Future, past and not-a-timestamp numbers.
    #[test]
    fn expiry_comments_only_for_timestamps() {
        let (past, old, later, soon) = (
            NOW - 180,
            NOW - (3 * 86_400 + 4 * 3_600),
            NOW + 2 * 3_600 + 5 * 60,
            NOW + 120,
        );
        let raw = format!(
            r#"{{"a_expires_at":{EXP},"expired":{{"expires_at":{past}}},"expires":{old},"expiry":{later},"fetched_at":{soon},"float":{{"expires_at":1792345678.5}},"small":{{"expires_at":3600}},"str":{{"expires_at":"{EXP}"}}}}"#,
        );
        let out = mask_secret(CLOUD_CREDS_TABLE, raw.as_bytes(), NOW);
        for want in [
            // Not one of the fields: no comment.
            format!("\"a_expires_at\": {EXP},\n"),
            format!("\"expires_at\": {past} // expired 3m ago\n"),
            format!("\"expires\": {old}, // expired 3d 4h ago\n"),
            format!("\"expiry\": {later}, // exp in 2h 5m\n"),
            format!("\"fetched_at\": {soon}, // in 2m\n"),
            // Not a timestamp: a float, too small, a string.
            "\"expires_at\": 1792345678.5\n".to_string(),
            "\"expires_at\": 3600\n".to_string(),
            "\"expires_at\": \"********\"\n".to_string(),
        ] {
            assert!(out.contains(&want), "{want} in {out}");
        }
        assert_eq!(out.matches("//").count(), 4, "{out}");
        assert!(out.ends_with("\n\n(secret: r reveals, kludge cloud logout removes it)"));
    }

    /// A value that is not JSON: the old one-line mask with its size.
    #[test]
    fn non_json_is_the_mask_and_its_size() {
        assert_eq!(
            mask_secret(CLOUD_CREDS_TABLE, b"plain-SECRET", NOW),
            "********\n\n(secret: r reveals, kludge cloud logout removes it; 12 bytes)"
        );
        let out = mask_secret(kludge_storage::CLOUD_VALKEY_TABLE, &[0xff, 0, 1], NOW);
        assert!(out.starts_with("********\n\n(secret: r reveals, kludge cloud valkey rm"));
    }

    #[test]
    fn spans_read_like_a_clock() {
        for (s, want) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (3_599, "59m"),
            (3_600, "1h"),
            (3_660, "1h 1m"),
            (86_400, "1d"),
            (90_000, "1d 1h"),
        ] {
            assert_eq!(span(s), want);
        }
        assert_eq!(time_comment("expires_at", NOW, NOW), "expired 0s ago");
    }
}

fn pane_block(title: &str, focused: bool) -> Block<'static> {
    let color = if focused {
        Color::LightMagenta
    } else {
        Color::DarkGray
    };
    let title_style = if focused {
        Style::default().fg(color).bold()
    } else {
        Style::default().fg(color)
    };
    Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(title.to_string(), title_style))
        .border_style(Style::default().fg(color))
}

fn highlight(focused: bool) -> Style {
    if focused {
        Style::default()
            .fg(Color::Black)
            .bg(Color::LightMagenta)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().bg(Color::DarkGray).fg(Color::Gray)
    }
}

#[allow(dead_code)]
fn _silence(_: Duration) {}

/// One vector-search result row: `score  kind qualname  path:start-end`
/// (the symbol only when the chunk has one).
fn vector_row(h: &Hit) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!("{:>5.2}  ", h.score),
        Style::default().fg(Color::LightYellow),
    )];
    if let Some(l) = h.symbol_label() {
        spans.push(Span::raw(format!("{l}  ")));
    }
    spans.push(Span::raw(h.path.clone()));
    spans.push(Span::styled(
        format!(":{}-{}", h.start_line, h.end_line),
        Style::default().fg(Color::DarkGray),
    ));
    Line::from(spans)
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use kludge_agents::embeddings::EmbeddingClient;
    use kludge_storage::{SearchHit, StorageResult, VectorRow, VectorStore};
    use ratatui::{Terminal, backend::TestBackend};

    struct FakeKv;

    impl KvStore for FakeKv {
        fn get(&self, _: &str, _: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(Some(b"value".to_vec()))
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
        // No tables, so `DbTab::new` dispatches no key fetch of its own.
        fn tables(&self) -> StorageResult<Vec<String>> {
            Ok(Vec::new())
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
    }

    struct FakeVec;

    impl VectorStore for FakeVec {
        fn ensure_vector_table(&self, _: &str, _: usize) -> StorageResult<()> {
            Ok(())
        }
        fn upsert(&self, _: &str, _: &[VectorRow]) -> StorageResult<()> {
            Ok(())
        }
        fn delete(&self, _: &str, _: &[String]) -> StorageResult<()> {
            Ok(())
        }
        fn search(&self, _: &str, _: &[f32], _: usize) -> StorageResult<Vec<SearchHit>> {
            Ok(Vec::new())
        }
        fn list(&self, _: &str, _: usize) -> StorageResult<Vec<(String, serde_json::Value)>> {
            Ok(Vec::new())
        }
        fn count(&self, _: &str) -> StorageResult<usize> {
            Ok(0)
        }
        fn clear(&self, _: &str) -> StorageResult<()> {
            Ok(())
        }
    }

    fn tab(rt: &tokio::runtime::Runtime) -> DbTab {
        let kv: Arc<dyn KvStore> = Arc::new(FakeKv);
        let embedder = Arc::new(EmbeddingClient::new(
            kludge_config::EmbeddingsConfig::default(),
        ));
        let index = Arc::new(Index::new(
            kv.clone(),
            Arc::new(FakeVec),
            kludge_agents::embeddings::KgEmbedder::shared(embedder, rt.handle().clone()),
            kludge_config::CoderIndexConfig::default(),
        ));
        let mut t = DbTab::new(kv, index, rt.handle().clone());
        t.entries.tree_name = "t".into();
        t
    }

    fn queue_page(t: &DbTab) {
        t.tx.send(DbMsg::Entries {
            tree_name: "t".into(),
            skip: 0,
            keys: vec![b"k1".to_vec(), b"k2".to_vec()],
            total: 2,
            has_more: false,
        })
        .unwrap();
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// `cloud/creds` (the stored temporary credentials) is browsable but
    /// masked: the keys show, the value is `********`, on screen and in
    /// what the chat sees.
    #[test]
    fn stored_cloud_credentials_are_masked() {
        let rt = rt();
        let mut t = tab(&rt);
        t.entries.tree_name = kludge_storage::CLOUD_CREDS_TABLE.into();
        t.tx.send(DbMsg::Entries {
            tree_name: kludge_storage::CLOUD_CREDS_TABLE.into(),
            skip: 0,
            keys: vec![b"dev".to_vec()],
            total: 1,
            has_more: false,
        })
        .unwrap();
        assert!(t.poll());
        let body = &t.detail.as_ref().expect("detail").body;
        assert!(body.starts_with("********"), "{body}");
        assert!(!body.contains("value"), "{body}");
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            screen.contains("********") && screen.contains("dev"),
            "{screen}"
        );
        for a in t.chat_context().map(|c| c.attachments).unwrap_or_default() {
            if let Attachment::Text { body, .. } = a {
                assert!(body.starts_with("********"), "{body}");
            }
        }
        // Other tables still decode.
        assert_eq!(decode_value("t", b"\"x\"").0, "\"x\"");
    }

    #[test]
    fn poll_merges_a_queued_page_without_a_render() {
        let rt = rt();
        let mut t = tab(&rt);
        queue_page(&t);
        assert!(t.poll(), "a merged page asks for a redraw");
        assert_eq!(t.entries.keys.len(), 2);
        assert_eq!(t.entries.total, 2);
        assert!(t.detail.is_some(), "detail follows the cursor");
        assert!(!t.poll(), "nothing queued -> nothing to draw");
    }

    #[test]
    fn render_does_not_consume_a_queued_page() {
        let rt = rt();
        let mut t = tab(&rt);
        queue_page(&t);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        assert!(t.entries.keys.is_empty(), "render left the page queued");
        assert!(t.poll());
        assert_eq!(t.entries.keys.len(), 2);
    }
}

#[cfg(test)]
mod write_tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use kludge_agents::embeddings::EmbeddingClient;
    use kludge_storage::{CompactReport, SearchHit, StorageResult, VectorRow, VectorStore};
    use ratatui::{Terminal, backend::TestBackend};
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    type Tables = BTreeMap<String, BTreeMap<Vec<u8>, Vec<u8>>>;

    /// An in-memory store that records the maintenance calls.
    #[derive(Default)]
    struct RecKv {
        t: Mutex<Tables>,
        log: Mutex<Vec<String>>,
    }

    impl RecKv {
        fn with(tables: &[(&str, &[&str])]) -> Self {
            let s = Self::default();
            for (t, keys) in tables {
                let mut m = BTreeMap::new();
                for k in *keys {
                    m.insert(k.as_bytes().to_vec(), b"{\"v\":1}".to_vec());
                }
                s.t.lock().unwrap().insert(t.to_string(), m);
            }
            s
        }
        fn keys(&self, t: &str) -> Vec<String> {
            self.t
                .lock()
                .unwrap()
                .get(t)
                .map(|m| {
                    m.keys()
                        .map(|k| String::from_utf8_lossy(k).into_owned())
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    impl KvStore for RecKv {
        fn get(&self, t: &str, k: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(self
                .t
                .lock()
                .unwrap()
                .get(t)
                .and_then(|m| m.get(k).cloned()))
        }
        fn put(&self, t: &str, k: &[u8], v: &[u8]) -> StorageResult<()> {
            self.t
                .lock()
                .unwrap()
                .entry(t.to_string())
                .or_default()
                .insert(k.to_vec(), v.to_vec());
            Ok(())
        }
        fn delete(&self, t: &str, k: &[u8]) -> StorageResult<()> {
            if let Some(m) = self.t.lock().unwrap().get_mut(t) {
                m.remove(k);
            }
            Ok(())
        }
        fn iter(
            &self,
            t: &str,
            skip: usize,
            limit: usize,
        ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(self
                .t
                .lock()
                .unwrap()
                .get(t)
                .map(|m| {
                    m.iter()
                        .skip(skip)
                        .take(limit)
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default())
        }
        fn iter_keys(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
            Ok(self
                .iter(t, skip, limit)?
                .into_iter()
                .map(|(k, _)| k)
                .collect())
        }
        fn len(&self, t: &str) -> StorageResult<usize> {
            Ok(self.t.lock().unwrap().get(t).map_or(0, |m| m.len()))
        }
        fn clear(&self, t: &str) -> StorageResult<()> {
            if let Some(m) = self.t.lock().unwrap().get_mut(t) {
                m.clear();
            }
            Ok(())
        }
        fn tables(&self) -> StorageResult<Vec<String>> {
            Ok(self.t.lock().unwrap().keys().cloned().collect())
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
        fn tables_with_stats(&self) -> StorageResult<Vec<TableStats>> {
            Ok(self
                .t
                .lock()
                .unwrap()
                .iter()
                .map(|(n, m)| TableStats {
                    name: n.clone(),
                    rows: m.len(),
                    bytes_on_disk: Some(1536 * m.len() as u64),
                })
                .collect())
        }
        fn drop_table(&self, t: &str) -> StorageResult<()> {
            self.log.lock().unwrap().push(format!("drop {t}"));
            self.t.lock().unwrap().remove(t);
            Ok(())
        }
        fn compact(&self, t: &str) -> StorageResult<CompactReport> {
            self.log.lock().unwrap().push(format!("compact {t}"));
            Ok(CompactReport {
                table: t.into(),
                bytes_before: Some(4096),
                bytes_after: Some(1024),
                versions_removed: 3,
                ..CompactReport::default()
            })
        }
    }

    struct NoVec;

    impl VectorStore for NoVec {
        fn ensure_vector_table(&self, _: &str, _: usize) -> StorageResult<()> {
            Ok(())
        }
        fn upsert(&self, _: &str, _: &[VectorRow]) -> StorageResult<()> {
            Ok(())
        }
        fn delete(&self, _: &str, _: &[String]) -> StorageResult<()> {
            Ok(())
        }
        fn search(&self, _: &str, _: &[f32], _: usize) -> StorageResult<Vec<SearchHit>> {
            Ok(Vec::new())
        }
        fn list(&self, _: &str, _: usize) -> StorageResult<Vec<(String, serde_json::Value)>> {
            Ok(Vec::new())
        }
        fn count(&self, _: &str) -> StorageResult<usize> {
            Ok(0)
        }
        fn clear(&self, _: &str) -> StorageResult<()> {
            Ok(())
        }
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    fn tab(rt: &tokio::runtime::Runtime, kv: Arc<RecKv>) -> DbTab {
        tab_with(rt, kv, |t| t)
    }

    /// [`tab`], built through `f` (a validator, a row writer) first.
    fn tab_with(
        rt: &tokio::runtime::Runtime,
        kv: Arc<RecKv>,
        f: impl FnOnce(DbTab) -> DbTab,
    ) -> DbTab {
        let dynkv: Arc<dyn KvStore> = kv;
        let embedder = Arc::new(EmbeddingClient::new(
            kludge_config::EmbeddingsConfig::default(),
        ));
        let index = Arc::new(Index::new(
            dynkv.clone(),
            Arc::new(NoVec),
            kludge_agents::embeddings::KgEmbedder::shared(embedder, rt.handle().clone()),
            kludge_config::CoderIndexConfig::default(),
        ));
        let mut t = f(DbTab::new(dynkv, index, rt.handle().clone()));
        settle(&mut t, |t| {
            t.trees.iter().all(|n| n.bytes.is_some()) && !t.entries.keys.is_empty()
        });
        t
    }

    /// Poll until `done` (2 s cap) - the writes run on the runtime.
    fn settle(t: &mut DbTab, done: impl Fn(&DbTab) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !done(t) && std::time::Instant::now() < deadline {
            t.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        t.poll();
    }

    fn key(t: &mut DbTab, c: char) {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            c => KeyCode::Char(c),
        };
        t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn keys(t: &mut DbTab, s: &str) {
        for c in s.chars() {
            key(t, c);
        }
    }

    fn screen(t: &mut DbTab) -> String {
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| t.render(f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        let s: String = (0..buf.area.height)
            .map(|y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.trim_end().to_string() + "\n"
            })
            .collect();
        // The glyph guard's rule (the prompts' block cursor aside).
        assert!(
            s.chars()
                .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)),
            "{s}"
        );
        s
    }

    /// A table opens on its first `KEYS_PAGE` (100) keys, the title says
    /// `M` loads more, and `M` loads the rest (owner report 2026-10-11:
    /// "only load a minimum amount, say 100, with an option of more").
    #[test]
    fn a_table_opens_on_one_page_and_m_loads_the_next() {
        let rt = rt();
        let names: Vec<String> = (0..KEYS_PAGE + 5).map(|i| format!("k{i:04}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let kv = Arc::new(RecKv::with(&[("big", &refs)]));
        let mut t = tab(&rt, kv);
        // `tab` settled on the first page; wait (60 s hang-catcher) on
        // the state this test controls, never the clock.
        let wait = |t: &mut DbTab, done: &dyn Fn(&DbTab) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while !done(t) {
                assert!(std::time::Instant::now() < deadline, "never settled");
                t.poll();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut t, &|t| t.entries.keys.len() == KEYS_PAGE);
        assert_eq!(KEYS_PAGE, 100);
        assert!(t.entries.has_more);
        assert_eq!(t.entries.total, KEYS_PAGE + 5);
        let s = screen(&mut t);
        assert!(s.contains("(M to load more)"), "{s}");
        key(&mut t, 'M');
        wait(&mut t, &|t| t.entries.keys.len() == KEYS_PAGE + 5);
        assert!(!t.entries.has_more);
        assert!(!screen(&mut t).contains("(M to load more)"));
    }

    #[test]
    fn the_table_list_shows_rows_and_size() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("a/t", &["k1", "k2"]), ("b", &["x"])]));
        let mut t = tab(&rt, kv);
        let s = screen(&mut t);
        assert!(
            s.contains("t (2, 3.0K)") && s.contains("b (1, 1.5K)"),
            "{s}"
        );
    }

    /// `d` asks first; anything but `y` cancels; `y` deletes off-thread
    /// and the list follows in `poll`.
    #[test]
    fn d_deletes_the_selected_row_after_y() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1", "k2"])]));
        let mut t = tab(&rt, kv.clone());
        key(&mut t, 'd');
        assert!(t.modal.is_none(), "not from the Trees pane");
        keys(&mut t, "ld");
        assert!(t.captures_input());
        let s = screen(&mut t);
        assert!(s.contains("delete `k1` from `t`?"), "{s}");
        key(&mut t, 'n');
        assert_eq!(t.last_status.as_deref(), Some("cancelled"));
        assert_eq!(kv.keys("t"), ["k1", "k2"]);
        keys(&mut t, "dy");
        assert!(render_is_pure(&mut t), "render merges nothing");
        settle(&mut t, |t| t.writes == 0);
        assert_eq!(kv.keys("t"), ["k2"]);
        assert_eq!(t.entries.keys, vec![b"k2".to_vec()]);
        assert!(
            t.last_status
                .as_deref()
                .unwrap()
                .starts_with("deleted `k1` from `t`"),
            "{:?}",
            t.last_status
        );
        assert_eq!(t.trees[0].count, Some(1), "the tree's count follows");
    }

    fn render_is_pure(t: &mut DbTab) -> bool {
        let before = t.writes;
        screen(t);
        t.writes == before
    }

    /// `D` on a table with rows needs its name typed; a wrong name drops
    /// nothing; the protected tables are refused outright.
    #[test]
    fn big_d_drops_only_after_typing_the_name() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[
            ("config/docs", &["config"]),
            ("env/profiles", &["dev"]),
            ("scratch", &["a", "b"]),
        ]));
        let mut t = tab(&rt, kv.clone());
        key(&mut t, 'D');
        assert!(t.modal.is_none());
        assert!(t.last_status.as_deref().unwrap().contains("--force"));
        keys(&mut t, "jD");
        assert!(t.modal.is_none(), "env/profiles too");
        keys(&mut t, "jD");
        let s = screen(&mut t);
        assert!(s.contains("drop `scratch` (2 rows) - type its name"), "{s}");
        keys(&mut t, "scr\n");
        assert_eq!(
            t.last_status.as_deref(),
            Some("not dropped: `scr` is not `scratch`")
        );
        assert!(kv.log.lock().unwrap().is_empty());
        keys(&mut t, "Dscratch\n");
        settle(&mut t, |t| t.writes == 0);
        assert_eq!(*kv.log.lock().unwrap(), ["drop scratch"]);
        assert_eq!(t.last_status.as_deref(), Some("dropped `scratch` (2 rows)"));
        assert_eq!(t.trees.len(), 2);
        assert!(t.trees.iter().all(|n| n.name != "scratch"));
        // An empty table is a y/n.
        kv.put("empty", b"k", b"v").unwrap();
        kv.delete("empty", b"k").unwrap();
        key(&mut t, 'R');
        settle(&mut t, |t| t.trees.len() == 3);
        keys(&mut t, "gjD");
        let s = screen(&mut t);
        assert!(s.contains("drop the empty table `empty`?"), "{s}");
        key(&mut t, 'y');
        settle(&mut t, |t| t.writes == 0);
        assert_eq!(kv.log.lock().unwrap().last().unwrap(), "drop empty");
    }

    #[test]
    fn big_c_compacts_the_focused_table() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k"])]));
        let mut t = tab(&rt, kv.clone());
        key(&mut t, 'C');
        settle(&mut t, |t| t.writes == 0);
        assert_eq!(*kv.log.lock().unwrap(), ["compact t"]);
        assert_eq!(
            t.last_status.as_deref(),
            Some("compacted `t`: 4.0K -> 1.0K (3 free pages handed back)")
        );
    }

    /// Plan test 7: the Detail pane is a read-only vim viewer - `V j y`
    /// copies two lines into the registers (the system clipboard), `i`
    /// and the other edit keys do nothing, `/` searches the value, digits
    /// are counts and `?` is the detail's.
    #[test]
    fn the_detail_is_a_vim_viewer() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1"])]));
        kv.put("t", b"k1", br#"{"b":1,"a":[1,2],"c":"x"}"#).unwrap();
        let mut t = tab(&rt, kv.clone());
        let regs = Registers::in_memory();
        t.set_registers(regs.clone());
        keys(&mut t, "\n\n");
        assert!(t.focus == Pane::Detail);
        assert!(t.claims_digit_key('3') && t.claims_help_key());
        let s = screen(&mut t);
        assert!(s.contains("L1/8 read-only"), "{s}");
        keys(&mut t, "jVjy");
        assert_eq!(regs.get(None), "  \"a\": [\n    1,");
        keys(&mut t, "idxpu");
        let d = t.detail.as_ref().unwrap();
        assert_eq!(d.pane.doc.text, d.body);
        assert!(t.edit.is_none() && t.modal.is_none(), "no edit, no delete");
        keys(&mut t, "gg5jwve");
        keys(&mut t, "y");
        assert_eq!(regs.get(None), "\"b");
        keys(&mut t, "/\"c\n");
        assert_eq!(t.detail.as_ref().unwrap().pane.view.cursor, 6);
        assert!(
            t.last_status.as_deref().is_some_and(|s| s.contains("1/1")),
            "{:?}",
            t.last_status
        );
        keys(&mut t, "Y");
        assert_eq!(regs.get(None), t.detail.as_ref().unwrap().body);
        // `h` at column 0 goes back to the entries.
        keys(&mut t, "0h");
        assert!(t.focus == Pane::Entries);
    }

    /// An `http/oauth_tokens` row (the HTTP tab's `CachedToken` shape)
    /// over a store, the tab's registers in memory.
    fn oauth_tab(rt: &tokio::runtime::Runtime) -> (DbTab, Registers, String) {
        let now = unix_now();
        let raw = format!(
            r#"{{"access_token":"at-SECRET-xyz","refresh_token":"rt-SECRET-abc","expires_at":{},"fetched_at":{}}}"#,
            now + 3_000,
            now - 60
        );
        let table = kludge_storage::HTTP_OAUTH_TOKENS_TABLE;
        let kv = Arc::new(RecKv::with(&[(table, &["preset-1", "preset-2"])]));
        kv.put(table, b"preset-1", raw.as_bytes()).unwrap();
        let mut t = tab(rt, kv);
        let regs = Registers::in_memory();
        t.set_registers(regs.clone());
        (t, regs, raw)
    }

    /// No byte of a secret on screen, in the status line or what the
    /// chat would get.
    fn assert_masked(t: &mut DbTab) {
        let s = screen(t);
        assert!(!s.contains("SECRET"), "{s}");
        assert!(s.contains("********") && s.contains("exp in"), "{s}");
        assert!(!format!("{:?}", t.last_status).contains("SECRET"));
        assert_chat_masked(t);
    }

    fn assert_chat_masked(t: &DbTab) {
        for a in t.chat_context().map(|c| c.attachments).unwrap_or_default() {
            if let Attachment::Text { body, .. } = a {
                assert!(!body.contains("SECRET"), "{body}");
            }
        }
    }

    /// The owner's ask: a stored OAuth token shows masked (its shape and
    /// expiry), `r` reveals it, `Y` copies the real JSON, `r` again /
    /// leaving the detail masks it; `r` in the entries opens it revealed.
    #[test]
    fn r_reveals_a_masked_row_while_its_detail_is_open() {
        let rt = rt();
        let (mut t, regs, raw) = oauth_tab(&rt);
        keys(&mut t, "\n\n");
        assert!(t.focus == Pane::Detail);
        assert_masked(&mut t);
        let s = screen(&mut t);
        assert!(s.contains(" masked ") && s.contains("r reveal"), "{s}");
        // `r`: the real value, the title says so; nothing leaks.
        key(&mut t, 'r');
        let s = screen(&mut t);
        assert!(
            s.contains("at-SECRET-xyz") && s.contains("rt-SECRET-abc"),
            "{s}"
        );
        assert!(
            s.contains(" revealed ") && s.contains("r reveal / mask"),
            "{s}"
        );
        assert!(!format!("{:?}", t.last_status).contains("SECRET"));
        assert_chat_masked(&t);
        // `Y`: the whole revealed JSON, as it decodes.
        key(&mut t, 'Y');
        assert_eq!(regs.get(None), decode_plain(raw.as_bytes()));
        assert!(regs.get(None).contains("at-SECRET-xyz"));
        assert!(!format!("{:?}", t.last_status).contains("SECRET"));
        // `V y` copies a revealed line.
        keys(&mut t, "ggjVy");
        assert!(
            regs.get(None).contains("at-SECRET-xyz"),
            "{}",
            regs.get(None)
        );
        // `r` again: masked.
        key(&mut t, 'r');
        assert_masked(&mut t);
        // Revealed, then `Esc` back to the entries: masked; `Enter` opens
        // it masked.
        key(&mut t, 'r');
        assert!(screen(&mut t).contains("at-SECRET-xyz"));
        key(&mut t, '\x1b');
        assert!(t.focus == Pane::Entries);
        assert_masked(&mut t);
        key(&mut t, '\n');
        assert!(t.focus == Pane::Detail);
        assert_masked(&mut t);
        // `h` at column 0 leaves it too.
        keys(&mut t, "r0h");
        assert!(t.focus == Pane::Entries);
        assert_masked(&mut t);
        // `r` in the entries: the detail, already revealed.
        key(&mut t, 'r');
        assert!(t.focus == Pane::Detail);
        assert!(screen(&mut t).contains("at-SECRET-xyz"));
        // Moving to another entry (through the entries) masks.
        keys(&mut t, "\x1bj");
        assert!(t.detail.as_ref().unwrap().body.starts_with("{"));
        assert!(!screen(&mut t).contains("SECRET"));
        keys(&mut t, "k");
        assert_masked(&mut t);
        // Edit stays refused on the table, revealed or not.
        keys(&mut t, "\nr\n");
        assert!(t.edit.is_none());
        assert!(
            t.last_status
                .as_deref()
                .is_some_and(|s| s.starts_with("not editable: secret OAuth tokens")),
            "{:?}",
            t.last_status
        );
        // A detached session's shed masks it.
        t.shed_caches();
        assert_masked(&mut t);
    }

    /// `r` on a table that is not masked does nothing, in either pane.
    #[test]
    fn r_on_a_plain_table_changes_nothing() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1"])]));
        let mut t = tab(&rt, kv);
        key(&mut t, '\n');
        let before = t.detail.as_ref().unwrap().body.clone();
        key(&mut t, 'r');
        assert!(t.focus == Pane::Entries, "r opened nothing");
        key(&mut t, '\n');
        key(&mut t, 'r');
        assert!(t.focus == Pane::Detail);
        let d = t.detail.as_ref().unwrap();
        assert!(d.secret.is_none());
        assert_eq!(d.body, before);
        assert_eq!(d.pane.doc.text, before);
        assert!(t.last_status.is_none(), "{:?}", t.last_status);
        let s = screen(&mut t);
        assert!(!s.contains("masked") && !s.contains("revealed"), "{s}");
    }

    /// `env/profiles` goes through the shared rule (`kludge_storage::
    /// mask_value`, the one `kludge db get` uses): a flagged secret and an
    /// `is_secret_key` var show `********` on screen and to the chat, a
    /// plain var and an empty secret as they are; `r` reveals, leaving
    /// masks again.
    #[test]
    fn profile_secrets_are_masked_in_the_detail() {
        let rt = rt();
        let table = kludge_storage::ENV_PROFILES_TABLE;
        let raw = r#"{"name":"dev","vars":[{"key":"BASE_URL","value":"http://plain","secret":false},{"key":"PIN","value":"pin-SECRET-1","secret":true}],"env":[{"key":"API_TOKEN","value":"tok-SECRET-2","secret":false},{"key":"DB_PASSWORD","value":"","secret":true}],"cookies":[]}"#;
        let kv = Arc::new(RecKv::with(&[(table, &["dev"])]));
        kv.put(table, b"dev", raw.as_bytes()).unwrap();
        let mut t = tab(&rt, kv);
        keys(&mut t, "\n\n");
        assert!(t.focus == Pane::Detail);
        let s = screen(&mut t);
        assert!(!s.contains("SECRET"), "{s}");
        assert!(s.contains("********") && s.contains("http://plain"), "{s}");
        assert!(s.contains(" masked ") && s.contains("r reveal"), "{s}");
        assert!(!t.detail.as_ref().unwrap().body.contains("SECRET"));
        assert_chat_masked(&t);
        key(&mut t, 'r');
        let s = screen(&mut t);
        assert!(
            s.contains("pin-SECRET-1") && s.contains("tok-SECRET-2"),
            "{s}"
        );
        assert_chat_masked(&t);
        key(&mut t, '\x1b');
        assert!(!screen(&mut t).contains("SECRET"));
    }

    /// The var rule on any `{key, value}` list and the profile's cookie
    /// jar, through the shared function: a collection's `X-Api-Key` header
    /// masked, its `Accept` shown; a profile cookie's value masked, its
    /// name and domain shown.
    #[test]
    fn header_and_cookie_secrets_are_masked_in_the_detail() {
        let rt = rt();
        for (table, raw, plain) in [
            (
                "http/collections",
                r#"{"name":"api","headers":[{"key":"X-Api-Key","value":"hk-SECRET-1","enabled":true},{"key":"Accept","value":"application/json","enabled":true}]}"#,
                &["X-Api-Key", "application/json"][..],
            ),
            (
                kludge_storage::ENV_PROFILES_TABLE,
                r#"{"name":"dev","vars":[],"env":[],"cookies":[{"name":"session","value":"ck-SECRET-2","domain":"api.example","path":"/"}]}"#,
                &["session", "api.example"][..],
            ),
        ] {
            let kv = Arc::new(RecKv::with(&[(table, &["row"])]));
            kv.put(table, b"row", raw.as_bytes()).unwrap();
            let mut t = tab(&rt, kv);
            keys(&mut t, "\n\n");
            assert!(t.focus == Pane::Detail, "{table}");
            let s = screen(&mut t);
            assert!(!s.contains("SECRET"), "{table}: {s}");
            assert!(
                s.contains("********") && s.contains(" masked "),
                "{table}: {s}"
            );
            for p in plain {
                assert!(s.contains(p), "{table}: {p} in {s}");
            }
            let body = &t.detail.as_ref().unwrap().body;
            assert_eq!(
                body.split("\n\n").next().unwrap(),
                match kludge_storage::mask_value(table, raw.as_bytes()).shown {
                    kludge_storage::Shown::Json(v) => serde_json::to_string_pretty(&v).unwrap(),
                    other => panic!("{other:?}"),
                },
                "{table}: the shared function's masked form"
            );
            assert_chat_masked(&t);
        }
    }

    /// The footer in the state `t` is in: one line at 60 / 80 / 120 /
    /// 200 columns, every key on it a row of the state's table, `tail`
    /// last; the 120-column line is what the screen draws.
    fn check_footer(t: &mut DbTab, tail: &str) {
        let table = t.here();
        for w in [60usize, 80, 120, 200] {
            let line = t.footer_line(w);
            let ctx = format!("{} at {w}: {line:?}", table.here);
            assert!(!line.contains('\n') && line.chars().count() <= w, "{ctx}");
            assert!(line.ends_with(tail), "{ctx}");
            let mut rest = format!("  {}  ", line.trim());
            let mut rows: Vec<String> = table
                .keys
                .iter()
                .map(|(k, s, _)| format!("  {k} {s}  "))
                .collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.len()));
            for r in rows {
                while rest.contains(&r) {
                    rest = rest.replacen(&r, "    ", 1);
                }
            }
            let stray: Vec<&str> = rest
                .split_whitespace()
                .filter(|w| !matches!(*w, "?" | "F1" | "keys" | "..." | "masked" | "revealed"))
                .filter(|w| {
                    !w.split('/')
                        .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                })
                .collect();
            assert!(
                stray.is_empty(),
                "{ctx}: {stray:?} is not a row of {}",
                table.title
            );
        }
        let s = screen(t);
        assert!(s.contains(t.footer_line(120).trim_end()), "{s}");
    }

    /// The footer row is the state's table (`?` keys, or `F1` while a
    /// prompt is typing or the detail has `?`), one line at every width.
    #[test]
    fn the_footer_names_the_keys_per_pane() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1", "k2"])]));
        let mut t = tab(&rt, kv);
        check_footer(&mut t, "? keys");
        assert!(
            t.footer_line(200).starts_with(" j / k move"),
            "{}",
            t.footer_line(200)
        );
        key(&mut t, '\n');
        assert!(
            t.focus == Pane::Entries,
            "Enter on a table opens its entries"
        );
        check_footer(&mut t, "? keys");
        assert!(!t.footer_line(200).contains("r reveal"), "not a masked row");
        key(&mut t, '\n');
        assert!(t.focus == Pane::Detail, "Enter on an entry: its detail");
        check_footer(&mut t, "F1 keys");
        key(&mut t, '\n');
        assert!(t.captures_input(), "the editor takes every key");
        check_footer(&mut t, "F1 keys");
        assert_eq!(t.help_here().title, "Here: editing a row");
        keys(&mut t, ":q\n");
        assert!(t.edit.is_none());
        key(&mut t, '/');
        assert!(t.captures_input(), "? is typed into the detail's search");
        check_footer(&mut t, "F1 keys");
        key(&mut t, '\x1b');
        keys(&mut t, "hd");
        assert!(t.modal.is_some());
        check_footer(&mut t, "F1 keys");
        key(&mut t, 'n');
        assert!(t.modal.is_none());
        key(&mut t, '/');
        check_footer(&mut t, "F1 keys");
        key(&mut t, '\x1b');
    }

    /// Every DB key is in the help sections, with a description.
    #[test]
    fn help_lists_every_key() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k"])]));
        let t = tab(&rt, kv);
        let rows: Vec<(&str, &str)> = t
            .help_sections()
            .into_iter()
            .flat_map(|s| s.bindings)
            .collect();
        for k in [
            "j / k",
            "h / Left",
            "Enter",
            "g / G",
            "R",
            "d",
            "e",
            ":q / Esc",
            "D",
            "C",
            "/",
            "v",
            "M",
            "r",
            "1 / 2  ] / [",
            "] / [",
            "za zM zR",
        ] {
            assert!(
                rows.iter().any(|(key, desc)| *key == k && !desc.is_empty()),
                "{k} missing from {rows:?}"
            );
        }
        // No stale wording: the view is not a tab, `/` is not a prefix
        // match, compact hands free pages back.
        for (k, d) in &rows {
            let line = format!("{k} {d}");
            for bad in ["DB tab", "Prefix", "prune old versions", "merge files"] {
                assert!(!line.contains(bad), "{line}");
            }
        }
    }

    /// One source: one section per table, the Here section is the focused
    /// pane's table, no key twice in a table.
    #[test]
    fn the_help_is_derived_from_the_tables() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k"])]));
        let mut t = tab(&rt, kv);
        let titles: Vec<&str> = t.help_sections().iter().map(|s| s.title).collect();
        let want: Vec<&str> = DB_TABLES.iter().map(|t| t.title).collect();
        assert_eq!(titles, want);
        for table in DB_TABLES {
            assert!(table.title.starts_with("DB view - "), "{}", table.title);
            let mut keys: Vec<&str> = table.keys.iter().map(|(k, _, _)| *k).collect();
            keys.sort();
            let n = keys.len();
            keys.dedup();
            assert_eq!(keys.len(), n, "{} repeats a key", table.title);
        }
        assert_eq!(t.help_here().title, DB_TREES.here);
        assert_eq!(t.hint_row(), DB_TREES.hints());
        key(&mut t, '\n');
        assert_eq!(t.help_here().title, DB_ENTRIES.here);
        key(&mut t, '/');
        assert_eq!(t.help_here().bindings, DB_FILTER.here_section().bindings);
    }

    // ------------------------------------------------------------ `e`

    /// The row editor's text, its modeline status.
    fn ed(t: &DbTab) -> (String, String) {
        let e = t.edit.as_ref().expect("the editor is open");
        (
            e.buffer.text(),
            e.buffer
                .status
                .as_ref()
                .map(|s| s.0.clone())
                .unwrap_or_default(),
        )
    }

    fn set_text(t: &mut DbTab, text: &str) {
        t.edit.as_mut().unwrap().buffer.set_text_edited(text);
    }

    fn raw(kv: &RecKv, t: &str, k: &str) -> String {
        String::from_utf8(kv.get(t, k.as_bytes()).unwrap().unwrap()).unwrap()
    }

    fn toml_ok(_doc: &str, text: &str) -> Result<(), String> {
        toml::from_str::<toml::Value>(text)
            .map(|_| ())
            .map_err(|e| e.to_string().lines().next().unwrap_or("").to_string())
    }

    /// `e` on a JSON row: pretty JSON (key order kept) in the buffer,
    /// titled with the row; `:w` writes it back compact and the detail
    /// shows it; the buffer stays open, clean; `:q` closes.
    #[test]
    fn e_opens_pretty_json_and_w_writes_it_back_compact() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1"])]));
        kv.put("t", b"k1", br#"{"b":1,"a":[1,2]}"#).unwrap();
        let mut t = tab(&rt, kv.clone());
        key(&mut t, 'e');
        assert!(t.edit.is_none(), "not from the Trees pane");
        keys(&mut t, "le");
        let (text, status) = ed(&t);
        assert_eq!(text, "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}");
        assert_eq!(status, ":w save  :q close  (dirty: :q! discards)");
        assert_eq!(
            t.edit.as_ref().unwrap().buffer.syntax_ext.as_deref(),
            Some("json")
        );
        let s = screen(&mut t);
        assert!(
            s.contains(" edit t / k1 ") && s.contains("(dirty: :q! discards)"),
            "{s}"
        );
        set_text(&mut t, &text.replace("\"b\": 1", "\"b\": 2"));
        keys(&mut t, ":w\n");
        assert!(render_is_pure(&mut t), "render merges nothing");
        settle(&mut t, |t| t.writes == 0);
        assert_eq!(
            raw(&kv, "t", "k1"),
            r#"{"b":2,"a":[1,2]}"#,
            "compact, in order"
        );
        let msg = "saved t/k1 (17 bytes)";
        assert_eq!(t.last_status.as_deref(), Some(msg));
        let (_, status) = ed(&t);
        assert_eq!(status, msg);
        assert!(
            !t.edit.as_ref().unwrap().buffer.dirty,
            "clean after the save"
        );
        assert!(t.detail.as_ref().unwrap().body.contains("\"b\": 2"));
        keys(&mut t, ":q\n");
        assert!(t.edit.is_none());
        assert!(screen(&mut t).contains("\"b\": 2"), "the detail shows it");
    }

    /// A JSON row that no longer parses: `not saved: not JSON: line L col
    /// C ...` in the modeline and the status line, nothing written, the
    /// buffer still open and dirty; `:wq` too.
    #[test]
    fn invalid_json_is_not_saved() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1"])]));
        let mut t = tab(&rt, kv.clone());
        keys(&mut t, "le");
        set_text(&mut t, "{\"v\": ");
        for cmd in [":w\n", ":wq\n"] {
            keys(&mut t, cmd);
            settle(&mut t, |t| t.writes == 0);
            let (_, status) = ed(&t);
            assert!(
                status.starts_with("not saved: not JSON: line 1 col"),
                "{status}"
            );
            assert_eq!(t.last_status.as_deref(), Some(status.as_str()));
            assert!(t.edit.as_ref().unwrap().buffer.dirty);
            assert_eq!(raw(&kv, "t", "k1"), r#"{"v":1}"#, "the store is unchanged");
        }
        // Esc on the dirty buffer stays and says so; `:q!` discards.
        key(&mut t, '\x1b');
        assert!(t.edit.is_some());
        assert_eq!(ed(&t).1, kludge_buffer::ESC_DIRTY_MSG);
        keys(&mut t, ":q!\n");
        assert!(t.edit.is_none());
        assert_eq!(t.last_status.as_deref(), Some("edits discarded"));
    }

    /// `Esc` on a clean buffer in normal mode closes; dirty stays.
    #[test]
    fn esc_closes_a_clean_buffer_only() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1"])]));
        let mut t = tab(&rt, kv.clone());
        keys(&mut t, "le");
        key(&mut t, '\x1b');
        assert!(t.edit.is_none(), "clean: Esc closes");
        assert!(!t.captures_input());
        keys(&mut t, "e");
        set_text(&mut t, "{\"v\": 3}");
        key(&mut t, '\x1b');
        assert!(t.edit.is_some(), "dirty: stays");
        assert_eq!(ed(&t).1, kludge_buffer::ESC_DIRTY_MSG);
        // `:wq` saves and closes.
        keys(&mut t, ":wq\n");
        settle(&mut t, |t| t.writes == 0);
        assert!(t.edit.is_none());
        assert_eq!(raw(&kv, "t", "k1"), r#"{"v":3}"#);
    }

    /// `config/docs` goes through `ConfigStore` with the shell's
    /// validator: TOML highlighting, the history grows by the replaced
    /// text, the shell is told to reload; bad TOML is refused; without a
    /// validator it isn't edited at all.
    #[test]
    fn config_docs_edits_go_through_the_config_store() {
        let rt = rt();
        let kv = Arc::new(RecKv::default());
        let store = kludge_storage::ConfigStore::new(kv.clone());
        store.save("config", "[editor]\ntab_width = 4\n").unwrap();
        let history = || store.history("config").unwrap().len();
        assert_eq!(history(), 0);
        let mut t = tab_with(&rt, kv.clone(), |t| t.with_doc_validator(toml_ok));
        assert_eq!(t.entries.tree_name, "config/docs");
        keys(&mut t, "le");
        let (text, _) = ed(&t);
        assert_eq!(text, "[editor]\ntab_width = 4\n", "as stored");
        assert_eq!(
            t.edit.as_ref().unwrap().buffer.syntax_ext.as_deref(),
            Some("toml")
        );
        // Bad TOML: refused, nothing written.
        set_text(&mut t, "[editor\ntab_width = 2\n");
        keys(&mut t, ":w\n");
        assert!(ed(&t).1.starts_with("not saved: "), "{}", ed(&t).1);
        assert_eq!(t.writes, 0);
        assert_eq!(
            store.load("config").unwrap().as_deref(),
            Some("[editor]\ntab_width = 4\n")
        );
        assert!(t.take_pending_action().is_none());
        // Good TOML: saved through the store (history +1), reload asked.
        set_text(&mut t, "[editor]\ntab_width = 2\n");
        keys(&mut t, ":wq\n");
        settle(&mut t, |t| t.writes == 0);
        assert!(t.edit.is_none());
        assert_eq!(
            store.load("config").unwrap().as_deref(),
            Some("[editor]\ntab_width = 2\n")
        );
        assert_eq!(history(), 1, "the replaced text is in the history");
        assert!(matches!(
            t.take_pending_action(),
            Some(TabAction::ConfigChanged)
        ));
        assert_eq!(
            t.last_status.as_deref(),
            Some("saved config/docs/config (23 bytes)")
        );
        assert!(
            t.detail.as_ref().unwrap().body.contains("tab_width = 2"),
            "text detail"
        );
        // No validator: not edited here.
        let mut t = tab(&rt, kv.clone());
        keys(&mut t, "le");
        assert!(t.edit.is_none());
        assert_eq!(
            t.last_status.as_deref(),
            Some("not editable: no config validator in this build")
        );
    }

    /// `env/profiles` goes through `EnvStore` (the generation moves, so
    /// every session's Settings / HTTP / Cloud views re-read); a `name`
    /// that isn't the row's is refused.
    #[test]
    fn env_profile_edits_go_through_the_env_store() {
        let rt = rt();
        let kv = Arc::new(RecKv::default());
        let store = kludge_storage::EnvStore::new(kv.clone());
        let mut p = kludge_storage::EnvProfile::new("dev");
        p.http
            .push(kludge_storage::EnvVar::new("HOST", "a.example"));
        store.save(&p).unwrap();
        let mut t = tab(&rt, kv.clone());
        // env/meta, env/profiles (no history yet).
        assert_eq!(t.entries.tree_name, "env/meta");
        keys(&mut t, "j");
        settle(&mut t, |t| !t.entries.keys.is_empty());
        keys(&mut t, "le");
        let (text, _) = ed(&t);
        assert!(text.starts_with("{\n  \"name\": \"dev\""), "{text}");
        set_text(&mut t, &text.replace("\"dev\"", "\"qa\""));
        keys(&mut t, ":w\n");
        assert!(ed(&t).1.contains("the row is `dev`"), "{}", ed(&t).1);
        let g = kludge_storage::env_generation();
        set_text(&mut t, &text.replace("a.example", "b.example"));
        keys(&mut t, ":wq\n");
        settle(&mut t, |t| t.writes == 0);
        assert!(t.edit.is_none(), "{:?}", t.last_status);
        let back = store.load("dev").unwrap().unwrap();
        assert_eq!(back.http[0].value, "b.example");
        assert!(
            kludge_storage::env_generation() > g,
            "the env generation moved"
        );
        assert_eq!(store.history("dev").unwrap().len(), 1, "the old vars kept");
        // Not a profile at all.
        keys(&mut t, "e");
        set_text(&mut t, "{\"nope\": 1}");
        keys(&mut t, ":w\n");
        assert!(
            ed(&t).1.starts_with("not saved: not a profile: "),
            "{}",
            ed(&t).1
        );
    }

    /// A table with a writer from the shell (`cloud/valkey`'s `ConnStore`):
    /// its check refuses, its write is the only write; without one the
    /// table is refused.
    #[test]
    fn a_shell_writer_owns_its_table() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("cloud/valkey", &["prod"])]));
        let mut t = tab(&rt, kv.clone());
        keys(&mut t, "le");
        assert!(t.edit.is_none());
        assert!(
            t.last_status
                .as_deref()
                .unwrap()
                .contains("not in this build")
        );
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let w = log.clone();
        let writer = RowWriter {
            check: Arc::new(|_, text| {
                if text.contains("\"bad\"") {
                    Err("not a Valkey connection".into())
                } else {
                    Ok(())
                }
            }),
            write: Arc::new(move |k, text| {
                w.lock()
                    .unwrap()
                    .push(format!("{}={text}", String::from_utf8_lossy(k)));
                Ok(())
            }),
        };
        let mut t = tab_with(&rt, kv.clone(), |t| {
            t.with_row_writer(kludge_storage::CLOUD_VALKEY_TABLE, writer)
        });
        keys(&mut t, "le");
        let (text, _) = ed(&t);
        assert!(
            text.contains("\"v\": 1"),
            "the real value, not the mask: {text}"
        );
        set_text(&mut t, "{\"bad\": 1}");
        keys(&mut t, ":w\n");
        assert_eq!(ed(&t).1, "not saved: not a Valkey connection");
        set_text(&mut t, "{\"v\": 2}");
        keys(&mut t, ":wq\n");
        settle(&mut t, |t| t.writes == 0);
        assert_eq!(*log.lock().unwrap(), ["prod={\"v\": 2}"]);
        assert_eq!(raw(&kv, "cloud/valkey", "prod"), r#"{"v":1}"#, "no raw put");
    }

    /// Refused with a reason: a binary payload, the coder index's
    /// tables, the Notes table, the stored credentials.
    #[test]
    fn rows_that_are_not_edited_here_say_why() {
        let rt = rt();
        let kv = Arc::new(RecKv::default());
        kv.put("bin", b"k", &[0xff, 0x00, 0x01]).unwrap();
        kv.put("cloud/creds", b"dev", b"{}").unwrap();
        kv.put("coder/index/meta", b"roots", b"[]").unwrap();
        kv.put("notes/items", b"n1", b"{\"title\":\"x\"}").unwrap();
        let mut t = tab(&rt, kv.clone());
        let mut seen = Vec::new();
        for (i, want) in [
            "not editable: not text (3 bytes)",
            "not editable: secret temporary credentials: kludge cloud logout removes them",
            "not editable: derived from files: re-run !index",
            "not editable: edit in the Notes view (1)",
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                keys(&mut t, "hj");
                settle(&mut t, |t| !t.entries.keys.is_empty());
            }
            keys(&mut t, "le");
            assert!(t.edit.is_none(), "{want}");
            assert_eq!(t.last_status.as_deref(), Some(want));
            seen.push(screen(&mut t));
        }
        assert!(
            seen[3].contains("not editable: edit in the Notes view (1)"),
            "{}",
            seen[3]
        );
    }
}

/// The DB view's key tables, one per pane / prompt, in reference order:
/// the only place its keys are written (`Tab::help_tables`; the Notes
/// tab lists them after its own).
pub const DB_TABLES: &[&HelpTable] = &[
    &DB_TREES,
    &DB_ENTRIES,
    &DB_DETAIL,
    &DB_DETAIL_SEARCH,
    &DB_EDIT,
    &DB_FILTER,
    &DB_VEC_PROMPT,
    &DB_VEC_HITS,
    &DB_CONFIRM,
    &DB_DROP,
];

/// The table list (left).
const DB_TREES: HelpTable = HelpTable {
    title: "DB view - tables",
    here: "Here: tables",
    keys: &[
        (
            "j / k",
            "move",
            "Cursor in the table list (rows and size on each; Down / Up too)",
        ),
        ("Enter / l", "open", "Open the table's rows in Entries"),
        ("g / G", "top / bottom", "The first / the last table"),
        (
            "/",
            "filter",
            "Filter the open table's keys: any part of the key, any case (on notes/items full text over the notes)",
        ),
        ("v", "vector search", "Vector search over the code index"),
        ("M", "more", "Load the next 100 keys of the open table"),
        (
            "D",
            "drop",
            "Drop the table: type its name (y / n when it is empty); config/docs and env/profiles are refused",
        ),
        (
            "C",
            "compact",
            "Hand the store's free pages back to the disk, where deleted rows' space comes back (one file holds every table)",
        ),
        (
            "R",
            "refresh",
            "Re-discover the tables (rows, size on disk)",
        ),
        (
            "1 / 2  ] / [",
            "views",
            "The Notes view (1) / the DB view (2); ] / [ switch",
        ),
    ],
};

/// The rows of the open table (middle).
const DB_ENTRIES: HelpTable = HelpTable {
    title: "DB view - entries",
    here: "Here: entries",
    keys: &[
        ("j / k", "move", "Cursor in the rows (Down / Up too)"),
        ("Enter / l", "open", "The row's detail"),
        ("h / Left", "tables", "Back to the table list"),
        (
            "e",
            "edit",
            "Edit the row's text in a vim buffer (JSON pretty-printed); :w checks it and saves it through the table's owner",
        ),
        (
            "r",
            "reveal",
            "On a masked row (cloud/creds, cloud/valkey, http/oauth_tokens, a profile's secrets, a password or token field): its detail, revealed; leaving the detail masks it again",
        ),
        ("d", "delete", "Delete the row (y confirms)"),
        (
            "/",
            "filter",
            "Filter the keys: any part of the key, any case",
        ),
        ("M", "more", "Load the next 100 keys"),
        ("g / G", "top / bottom", "The first / the last row"),
        (
            "D / C",
            "drop / compact",
            "Drop the table / hand the store's free pages back",
        ),
        ("v", "vector search", "Vector search over the code index"),
        ("R", "refresh", "Re-discover the tables"),
        (
            "1 / 2  ] / [",
            "views",
            "The Notes view (1) / the DB view (2); ] / [ switch",
        ),
    ],
};

/// The value (right): a read-only vim viewer.
const DB_DETAIL: HelpTable = HelpTable {
    title: "DB view - detail",
    here: "Here: detail",
    keys: &[
        (
            "h j k l w b e 0 $",
            "move",
            "vim motions over the value, read-only (W B E ^ too; counts: 3j)",
        ),
        (
            "gg G { } % PgUp PgDn zz",
            "jump",
            "Top / bottom, paragraphs, the matching bracket, a page, centre",
        ),
        (
            "v V y yy Y",
            "copy",
            "Select chars / lines and copy; the line; the whole value (\"a: a register)",
        ),
        (
            "/ ? n N",
            "search",
            "Search the value forward / back (a capital makes it exact); next / previous",
        ),
        ("za zM zR", "fold", "Fold the JSON block / all / none"),
        (
            "Enter",
            "edit",
            "Edit the row's text in a vim buffer (JSON pretty-printed); :w saves through its owner",
        ),
        (
            "r",
            "reveal / mask",
            "On a masked row: reveal / mask its values again",
        ),
        (
            "D / C",
            "drop / compact",
            "Drop the table / hand the store's free pages back",
        ),
        (
            "h at col 0 / Esc",
            "back",
            "Back to the entries (Esc first closes a search)",
        ),
        (
            "] / [",
            "views",
            "The Notes view and back (digits are counts here)",
        ),
    ],
};

/// `/` or `?` typing in the detail.
const DB_DETAIL_SEARCH: HelpTable = HelpTable {
    title: "DB view - detail search (/ ?)",
    here: "Here: detail search",
    keys: &[
        (
            "type",
            "query",
            "Search the value (a capital makes it exact)",
        ),
        (
            "Enter",
            "search",
            "Jump to the nearest hit (/ forward, ? back)",
        ),
        ("Esc", "cancel", "Close the search line"),
    ],
};

/// `e` (Entries) / `Enter` (Detail): the row editor.
const DB_EDIT: HelpTable = HelpTable {
    title: "DB view - row editor (e)",
    here: "Here: editing a row",
    keys: &[
        (
            ":w",
            "save",
            "Check the text (JSON / the config parsers / the profile shape) and save it through the table's owner",
        ),
        (":wq / :x", "save + close", "Save, then back to the entries"),
        (
            ":q / Esc",
            "close",
            "Close a clean buffer (edited: it stays open and says so)",
        ),
        (":q!", "discard", "Close and drop the edits"),
        ("vim keys", "edit", "A full vim buffer over the row's text"),
        ("F1", "help", "This help (? is typed into the buffer)"),
    ],
};

/// `/`: the key filter typing.
const DB_FILTER: HelpTable = HelpTable {
    title: "DB view - key filter (/)",
    here: "Here: key filter",
    keys: &[
        (
            "type",
            "filter",
            "Keys holding the text, any case (on notes/items: full text over the notes, best first)",
        ),
        ("Backspace", "erase", "Erase a character"),
        (
            "Enter",
            "first match",
            "The first match's detail; the prompt stays open (Esc leaves it)",
        ),
        ("Esc", "cancel", "Drop the filter and close the prompt"),
    ],
};

/// `v`: the vector query typing.
const DB_VEC_PROMPT: HelpTable = HelpTable {
    title: "DB view - vector search prompt (v)",
    here: "Here: vector search prompt",
    keys: &[
        ("type", "query", "What to search the code index for"),
        ("Enter", "search", "Run the vector search"),
        ("Esc", "cancel", "Close the prompt"),
    ],
};

/// The vector hits.
const DB_VEC_HITS: HelpTable = HelpTable {
    title: "DB view - vector hits",
    here: "Here: vector hits",
    keys: &[
        ("j / k", "move", "Cursor in the hits"),
        ("Enter", "open", "Open the chunk's file in the Editor tab"),
        ("M", "more", "Double top-K (at most 200) and run again"),
        ("Esc", "close", "Close the hits: back to the table's rows"),
    ],
};

/// `d` / an empty table's `D`: y / n.
const DB_CONFIRM: HelpTable = HelpTable {
    title: "DB view - confirm (d D)",
    here: "Here: confirm",
    keys: &[
        (
            "y",
            "confirm",
            "Delete the row / drop the empty table (a lowercase y only)",
        ),
        ("any other key", "cancel", "Nothing changes"),
    ],
};

/// `D` on a table with rows: its name typed.
const DB_DROP: HelpTable = HelpTable {
    title: "DB view - drop a table (D)",
    here: "Here: drop a table",
    keys: &[
        ("type", "name", "The table's name, exactly"),
        ("Enter", "drop", "Drop it when the name matches"),
        ("Esc", "cancel", "Nothing changes"),
    ],
};

#[cfg(test)]
mod text_tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use kludge_agents::embeddings::EmbeddingClient;
    use kludge_storage::{VectorRow, VectorStore};

    /// `/` on `notes/items` over the real store is full text (titles and
    /// bodies, best first) - the notes' rows list now, keyed by id; a
    /// match not loaded yet joins the list. Another table keeps the key
    /// substring filter.
    #[test]
    fn slash_on_the_notes_table_is_full_text() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("kludge-db-fts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let note = |id: &str, title: &str, body: &str| VectorRow {
            id: id.into(),
            embedding: vec![1.0, 0.0],
            payload: serde_json::json!({"title": title, "body_md": body}),
        };
        db.upsert(
            kludge_storage::NOTES_TABLE,
            &[
                note("n-1", "Packing", "passport and the zephyr jacket"),
                note("n-2", "Zephyr notes", "about the wind"),
                note("n-3", "Other", "nothing here"),
            ],
        )
        .unwrap();
        db.put("plain", b"zephyr-key", b"v").unwrap();
        db.put("plain", b"other", b"v").unwrap();
        let kv: Arc<dyn KvStore> = db.clone();
        let index = Arc::new(Index::new(
            kv.clone(),
            db.clone(),
            kludge_agents::embeddings::KgEmbedder::shared(
                Arc::new(EmbeddingClient::new(
                    kludge_config::EmbeddingsConfig::default(),
                )),
                rt.handle().clone(),
            ),
            kludge_config::CoderIndexConfig::default(),
        ));
        let mut t = DbTab::new(kv.clone(), index, rt.handle().clone());
        assert_eq!(
            kv.iter_keys(kludge_storage::NOTES_TABLE, 0, 10)
                .unwrap()
                .len(),
            3
        );
        // The notes table, with only one row loaded so far.
        t.entries.tree_name = kludge_storage::NOTES_TABLE.into();
        t.entries.keys = vec![b"n-3".to_vec()];
        let press = |t: &mut DbTab, c: char| {
            t.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::Char(c),
                KeyModifiers::NONE,
            )))
        };
        press(&mut t, '/');
        for c in "zeph".chars() {
            press(&mut t, c);
        }
        let shown: Vec<String> = t
            .filtered_entry_indices()
            .into_iter()
            .map(|i| String::from_utf8_lossy(&t.entries.keys[i]).into_owned())
            .collect();
        assert_eq!(
            shown,
            vec!["n-2", "n-1"],
            "title match first; loaded on demand"
        );
        // Another table: the key substring filter.
        t.handle_event(&Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        t.entries.tree_name = "plain".into();
        t.entries.keys = vec![b"zephyr-key".to_vec(), b"other".to_vec()];
        press(&mut t, '/');
        for c in "zeph".chars() {
            press(&mut t, c);
        }
        assert!(t.text_hits.is_none());
        assert_eq!(t.filtered_entry_indices(), vec![0]);
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod vector_row_tests {
    use super::*;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// A vector hit's row names its symbol before the path; a window's
    /// row is as before.
    #[test]
    fn a_vector_row_names_the_symbol() {
        let mut h = Hit {
            repo_root: "/src/api".into(),
            path: "app/users.py".into(),
            start_line: 10,
            end_line: 24,
            score: 0.5,
            symbol: Some("UserRepo.find".into()),
            kind: Some("method".into()),
            ..Default::default()
        };
        assert_eq!(
            text(&vector_row(&h)),
            " 0.50  method UserRepo.find  app/users.py:10-24"
        );
        h.symbol = None;
        assert_eq!(text(&vector_row(&h)), " 0.50  app/users.py:10-24");
    }
}
