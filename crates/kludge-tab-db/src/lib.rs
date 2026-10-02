//! DB tab — a browser for the embedded LanceDB, plus a vector-search
//! front end for the coder index, plus the few writes that clean it up:
//! `d` delete the selected row, `D` drop the focused table (its name
//! typed), `C` compact it. Every write runs on a blocking task and is
//! merged in `poll`; `config/docs` and `env/profiles` are never dropped
//! from here (the CLI's `kludge db drop --force` is the one way).
//!
//! Three columns: tree picker on the left, entries (keys) in the
//! middle, decoded value on the right. Keeps the UI snappy by:
//!
//! - discovering tree names cheaply (sled exposes them in O(1)),
//! - loading keys lazily in batches (default 200 per fetch, M loads more),
//! - decoding only the value the cursor is sitting on,
//! - running vector embedding + search on the tokio runtime so the
//!   render loop never stalls.

use std::{path::PathBuf, sync::Arc, time::Duration};

use crossterm::event::{Event, KeyCode};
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
    Attachment, ChatContext, Form, FormOutcome, HelpSection, Tab, TabAction, profile_grid,
};

/// Tables the tab never drops: they hold the user's config and profiles.
pub const PROTECTED: [&str; 2] = [DOCS_TABLE, ENV_PROFILES_TABLE];

/// Tables whose values are secrets (the Cloud tab's stored temporary
/// credentials): keys and counts show, every value is `********`.
pub const MASKED: &[&str] = kludge_storage::MASKED_TABLES;

/// What a masked table's value shows.
pub const MASKED_VALUE: &str = "********";

/// Initial batch size for tree-key listing. Big enough that most trees
/// fit in one read; small enough that even pathological trees (millions
/// of chunks) don't stall on first load.
const KEYS_PAGE: usize = 200;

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

    focus: Pane,

    /// Inline filter input (set by `/`). When `Some`, captures keystrokes
    /// into the buffer. When applied, narrows `entries.keys` by prefix.
    filter_input: Option<String>,

    /// Vector-search overlay. When `Some`, the entries column shows
    /// vector results instead of the focused tree's keys.
    vector: Option<VectorState>,

    /// Outgoing → incoming: async results from sled / index.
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
    /// Full sled tree name (e.g. "coder/index/chunks").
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
    /// Total entries in the tree (sled tells us this without scanning).
    total: usize,
    /// Whether more keys remain past `keys.len()`.
    has_more: bool,
}

struct DetailView {
    /// Display form of the key (utf-8 lossy + length tag if it's bytes).
    key_label: String,
    /// Decoded value rendered as text. Either pretty JSON or a hex dump.
    body: String,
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
}

impl DbTab {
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
            focus: Pane::Trees,
            filter_input: None,
            vector: None,
            tx,
            rx,
            pending_action: None,
            last_status: None,
            modal: None,
            writes: 0,
            stats_wanted: true,
        };
        tab.load_tree_at_cursor();
        tab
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
            self.refresh_detail_for_cursor();
        }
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
                DbMsg::Entries { tree_name, keys, total, has_more } => {
                    if tree_name == self.entries.tree_name {
                        self.entries.keys.extend(keys);
                        self.entries.total = total;
                        self.entries.has_more = has_more;
                        self.refresh_detail_for_cursor();
                    }
                }
                DbMsg::Vector { query, top_k, result } => {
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
                                self.last_status = Some(format!(
                                    "{} hit(s) for `{query}`",
                                    v.hits.len()
                                ));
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
        // a slow backend (LanceDB scan on a large table) doesn't stall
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
            self.detail = v.hits.get(v.cursor).map(|h| DetailView {
                key_label: format!(
                    "{}  ({}-{})  score {:.3}",
                    h.path, h.start_line, h.end_line, h.score
                ),
                body: h.snippet.clone(),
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
            self.detail = Some(DetailView {
                key_label: render_key(&key),
                body: "(missing - entry was deleted between load and read)".into(),
            });
            return;
        };
        self.detail = Some(DetailView {
            key_label: render_key(&key),
            body: decode_value(&self.entries.tree_name, &value),
        });
    }

    fn jump_to_focused_chunk(&mut self) {
        let Some(v) = self.vector.as_ref() else { return };
        let Some(hit) = v.hits.get(v.cursor).cloned() else { return };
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
        let Some(v) = self.vector.as_mut() else { return };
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
            let result = tokio::task::spawn_blocking(move || {
                index.search(&query_for_search, top_k)
            })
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
        let Some(v) = self.vector.as_mut() else { return };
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
        let list = List::new(items).block(block).highlight_style(highlight(focused));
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
                .map(|h| {
                    let line = Line::from(vec![
                        Span::styled(
                            format!("{:>5.2}  ", h.score),
                            Style::default().fg(Color::LightYellow),
                        ),
                        Span::raw(h.path.clone()),
                        Span::styled(
                            format!(":{}-{}", h.start_line, h.end_line),
                            Style::default().fg(Color::DarkGray),
                        ),
                    ]);
                    ListItem::new(line)
                })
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

    fn render_detail(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Pane::Detail;
        let title = self
            .detail
            .as_ref()
            .map(|d| format!(" {} ", d.key_label))
            .unwrap_or_else(|| " Detail ".to_string());
        let block = pane_block(&title, focused);
        let body = self
            .detail
            .as_ref()
            .map(|d| d.body.clone())
            .unwrap_or_else(|| "(select an entry)".to_string());
        let para = Paragraph::new(body).block(block).wrap(Wrap { trim: false });
        frame.render_widget(para, area);
    }

    /// The permanent key row under the panes: what the keys do from
    /// the pane (or prompt) in front. While a prompt types, `?` is a
    /// character, so it names `F1`.
    pub(crate) fn footer(&self) -> &'static str {
        if let Some(m) = &self.modal {
            return match m {
                Modal::DropTyped { .. } => "type the table's name  Enter drop  Esc cancel  F1 help",
                _ => "y confirm  any other key cancels  F1 help",
            };
        }
        if self.filter_input.is_some() {
            return "type to filter keys  Enter keep  Backspace erase  Esc cancel  F1 help";
        }
        match self.vector.as_ref().map(|v| v.mode) {
            Some(VectorMode::Editing) => return "type a query  Enter search  Esc cancel  F1 help",
            Some(VectorMode::Browsing) => {
                return "j/k move  Enter open in Editor  M more  Esc close  ? help";
            }
            None => {}
        }
        match self.focus {
            Pane::Trees => "j/k move  Enter open  D drop  C compact  / filter  v search  ? help",
            Pane::Entries => "j/k move  Enter open  d delete  D drop  C compact  / filter  ? help",
            Pane::Detail => "h back  D drop  C compact  / filter  ? help",
        }
    }

    /// The focused pane / prompt's "Here" table and its title (the same
    /// keys as [`DbTab::footer`], with full descriptions).
    fn here(&self) -> (&'static str, &'static [kludge_tab_api::HereKey]) {
        if let Some(m) = &self.modal {
            return match m {
                Modal::DropTyped { .. } => ("Here: drop a table", DB_DROP_HERE),
                _ => ("Here: confirm", DB_CONFIRM_HERE),
            };
        }
        if self.filter_input.is_some() {
            return ("Here: key filter", DB_FILTER_HERE);
        }
        match self.vector.as_ref().map(|v| v.mode) {
            Some(VectorMode::Editing) => {
                return ("Here: vector search prompt", DB_VEC_PROMPT_HERE);
            }
            Some(VectorMode::Browsing) => return ("Here: vector hits", DB_VEC_HITS_HERE),
            None => {}
        }
        match self.focus {
            Pane::Trees => ("Here: tables", DB_TABLES_HERE),
            Pane::Entries => ("Here: entries", DB_ENTRIES_HERE),
            Pane::Detail => ("Here: detail", DB_DETAIL_HERE),
        }
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        let line = Line::from(Span::styled(
            format!(" {}", self.footer()),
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
    fn name(&self) -> &str {
        "DB"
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
        self.render_trees(frame, cols[0]);
        self.render_entries(frame, cols[1]);
        self.render_detail(frame, cols[2]);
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
        self.modal.is_some()
            || self.filter_input.is_some()
            || self
                .vector
                .as_ref()
                .map(|v| v.mode == VectorMode::Editing)
                .unwrap_or(false)
    }

    fn handle_event(&mut self, event: &Event) {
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
                    self.refresh_detail_for_cursor();
                }
                KeyCode::Char(c) => {
                    if let Some(s) = self.filter_input.as_mut() {
                        s.push(c);
                    }
                    self.entry_cursor = 0;
                    self.refresh_detail_for_cursor();
                }
                _ => {}
            }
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
            KeyCode::Char('G') => {
                match self.focus {
                    Pane::Trees => {
                        self.tree_cursor = self.trees.len().saturating_sub(1);
                        self.load_tree_at_cursor();
                    }
                    Pane::Entries => {
                        self.entry_cursor = self.visible_entry_count().saturating_sub(1);
                        self.refresh_detail_for_cursor();
                    }
                    Pane::Detail => {}
                }
            }
            KeyCode::Char('R') => {
                self.trees = discover_trees(&*self.kv);
                self.load_tree_at_cursor();
                self.fetch_stats();
                self.last_status = Some("refreshed".into());
            }
            KeyCode::Char('d') => self.start_delete(),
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
            _ => {}
        }
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j/k", "move"),
            ("h/l/Tab", "focus column"),
            ("Enter", "open table / entry"),
            ("/", "filter keys"),
            ("v", "vector search"),
            ("M", "load more"),
            ("Enter (vec)", "open in editor"),
            ("R", "refresh"),
            ("d", "delete row (confirm)"),
            ("D", "drop table (type its name)"),
            ("C", "compact table"),
        ]
    }

    /// The focused pane's keys, short (the footer's).
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        kludge_tab_api::here_hints(self.here().1)
    }

    /// The `?` modal's Here section: the footer's keys, in full.
    fn help_here(&self) -> HelpSection {
        let (title, rows) = self.here();
        kludge_tab_api::here_section(title, rows)
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "DB tab - navigation",
                bindings: vec![
                    ("j / k, Down / Up", "Move the cursor in the focused column"),
                    (
                        "h / l, Left / Right",
                        "Move focus between Tables / Entries / Detail",
                    ),
                    (
                        "Enter",
                        "Tables: open the table's entries; Entries: the entry's detail",
                    ),
                    ("g / G", "Top / bottom of the focused column"),
                    ("R", "Re-discover tables (rows, size on disk)"),
                    ("? (F1 while a prompt types)", "This help"),
                ],
            },
            HelpSection {
                title: "DB tab - clean up",
                bindings: vec![
                    ("d (Entries)", "Delete the selected row (y confirms)"),
                    (
                        "D",
                        "Drop the focused table: type its name (y/n when empty); config/docs and env/profiles are refused",
                    ),
                    (
                        "C",
                        "Compact the focused table: merge files, prune old versions - where deleted rows' space comes back",
                    ),
                ],
            },
            HelpSection {
                title: "DB tab - search",
                bindings: vec![
                    ("/", "Inline prefix filter on the focused tree's keys (Esc cancels)"),
                    ("v", "Vector search prompt; Enter runs it, Esc cancels"),
                    ("M (browse)", "Load the next batch of keys (200 per fetch)"),
                    ("M (vector)", "Double top-K and re-run"),
                    ("Enter (vector)", "Open the selected chunk's file in the Editor tab"),
                ],
            },
        ]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let mut summary = format!("db: {} trees", self.trees.len());
        if !self.entries.tree_name.is_empty() {
            summary.push_str(&format!(" | viewing {}", self.entries.tree_name));
        }
        let mut attachments: Vec<Attachment> = Vec::new();
        if let Some(d) = self.detail.as_ref() {
            attachments.push(Attachment::Text {
                label: format!("db entry: {}", d.key_label),
                body: d.body.clone(),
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
                    "compacted `{table}`: {} -> {} ({} old versions removed)",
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

fn decode_value(tree_name: &str, value: &[u8]) -> String {
    if MASKED.contains(&tree_name) {
        return format!(
            "{MASKED_VALUE}\n\n(secret: {} bytes, not shown; `kludge cloud logout` removes it)",
            value.len()
        );
    }
    // Try JSON first — the bulk of kludge's persisted state is JSON.
    // Pretty-print it for readability.
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(value)
        && let Ok(pretty) = serde_json::to_string_pretty(&v)
    {
        return pretty;
    }
    // The HNSW blob is bincode + a leading version byte; never parses
    // as JSON. Show a small hex preview rather than dumping megabytes.
    let n = value.len();
    let preview = hex_preview(value, HEX_PREVIEW_BYTES);
    let _ = tree_name;
    format!("(binary, {n} bytes)\n\n{preview}")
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

fn pane_block(title: &str, focused: bool) -> Block<'static> {
    let color = if focused { Color::LightMagenta } else { Color::DarkGray };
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
        let index = Arc::new(
            Index::open(
                kv.clone(),
                Arc::new(FakeVec),
                embedder,
                rt.handle().clone(),
                kludge_config::CoderIndexConfig::default(),
            )
            .unwrap(),
        );
        let mut t = DbTab::new(kv, index, rt.handle().clone());
        t.entries.tree_name = "t".into();
        t
    }

    fn queue_page(t: &DbTab) {
        t.tx.send(DbMsg::Entries {
            tree_name: "t".into(),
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
        assert_eq!(decode_value("t", b"\"x\""), "\"x\"");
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
        let dynkv: Arc<dyn KvStore> = kv;
        let embedder = Arc::new(EmbeddingClient::new(
            kludge_config::EmbeddingsConfig::default(),
        ));
        let index = Arc::new(
            Index::open(
                dynkv.clone(),
                Arc::new(NoVec),
                embedder,
                rt.handle().clone(),
                kludge_config::CoderIndexConfig::default(),
            )
            .unwrap(),
        );
        let mut t = DbTab::new(dynkv, index, rt.handle().clone());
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
            Some("compacted `t`: 4.0K -> 1.0K (3 old versions removed)")
        );
    }

    /// The footer row names the keys from every pane and prompt, and
    /// says `F1` (not `?`) while a prompt is typing.
    #[test]
    fn the_footer_names_the_keys_per_pane() {
        let rt = rt();
        let kv = Arc::new(RecKv::with(&[("t", &["k1", "k2"])]));
        let mut t = tab(&rt, kv);
        let s = screen(&mut t);
        assert!(
            s.contains("j/k move  Enter open  D drop  C compact  / filter  v search  ? help"),
            "{s}"
        );
        key(&mut t, '\n');
        assert!(
            t.focus == Pane::Entries,
            "Enter on a table opens its entries"
        );
        let s = screen(&mut t);
        assert!(
            s.contains("j/k move  Enter open  d delete  D drop  C compact  / filter  ? help"),
            "{s}"
        );
        key(&mut t, '\n');
        assert!(t.focus == Pane::Detail, "Enter on an entry: its detail");
        assert!(screen(&mut t).contains("h back  D drop  C compact  / filter  ? help"));
        key(&mut t, '/');
        assert!(t.captures_input(), "? is typed into the filter");
        let s = screen(&mut t);
        assert!(s.contains("Esc cancel  F1 help"), "{s}");
        key(&mut t, '\x1b');
        keys(&mut t, "hd");
        assert!(screen(&mut t).contains("y confirm  any other key cancels  F1 help"));
        key(&mut t, 'n');
        assert!(t.modal.is_none());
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
            "h / l",
            "Enter",
            "g / G",
            "R",
            "d (Entries)",
            "D",
            "C",
            "/",
            "v",
            "M (browse)",
            "?",
        ] {
            assert!(
                rows.iter()
                    .any(|(key, desc)| key.starts_with(k) && !desc.is_empty()),
                "{k} missing from {rows:?}"
            );
        }
    }
}

/// The DB view's "Here" keys per pane / prompt: `(key, short, full)`.
const DB_TABLES_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Cursor in the table list"),
    ("Enter / l", "open", "Open the table's entries"),
    (
        "D",
        "drop",
        "Drop the table (type its name; protected tables refused)",
    ),
    (
        "C",
        "compact",
        "Compact the table: merge files, prune old versions",
    ),
    ("/", "filter", "Prefix filter on the keys"),
    ("v", "search", "Vector search over the coder index"),
    (
        "R",
        "refresh",
        "Re-discover the tables (rows, size on disk)",
    ),
];

const DB_ENTRIES_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Cursor in the entries"),
    ("Enter / l", "open", "The entry's detail"),
    ("h", "tables", "Back to the table list"),
    ("d", "delete", "Delete the row (y confirms)"),
    ("D / C", "drop / compact", "Drop / compact the table"),
    ("/", "filter", "Prefix filter on the keys"),
    ("M", "more", "Load the next 200 keys"),
];

const DB_DETAIL_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "scroll", "Scroll the value"),
    ("h", "back", "Back to the entries"),
    ("D / C", "drop / compact", "Drop / compact the table"),
    ("/", "filter", "Prefix filter on the keys"),
];

const DB_FILTER_HERE: &[kludge_tab_api::HereKey] = &[
    ("type", "filter", "Keys that start with the text"),
    ("Enter", "keep", "Keep the filter"),
    ("Backspace", "erase", "Erase a character"),
    ("Esc", "cancel", "Drop the filter"),
];

const DB_VEC_PROMPT_HERE: &[kludge_tab_api::HereKey] = &[
    ("type", "query", "What to search the coder index for"),
    ("Enter", "search", "Run the vector search"),
    ("Esc", "cancel", "Close the prompt"),
];

const DB_VEC_HITS_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Cursor in the hits"),
    ("Enter", "open", "Open the chunk's file in the Editor"),
    ("M", "more", "Double top-K and run again"),
    ("Esc", "close", "Back to the tables"),
];

const DB_CONFIRM_HERE: &[kludge_tab_api::HereKey] = &[
    ("y", "confirm", "Delete / drop"),
    ("any other key", "cancel", "Nothing changes"),
];

const DB_DROP_HERE: &[kludge_tab_api::HereKey] = &[
    ("type", "name", "The table's name, exactly"),
    ("Enter", "drop", "Drop it once the name matches"),
    ("Esc", "cancel", "Nothing changes"),
];
