//! DB tab — a read-only browser for the embedded sled database, plus
//! a vector-search front end for the coder index.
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
use kludge_storage::KvStore;
use kludge_tab_api::{Attachment, ChatContext, HelpSection, Tab, TabAction};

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
        };
        tab.load_tree_at_cursor();
        tab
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
                let count = t.count.map(|n| format!(" ({n})")).unwrap_or_default();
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
                Span::styled("█", Style::default().fg(Color::LightCyan)),
            ]))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::LightCyan)),
            );
            frame.render_widget(prompt, v_layout[0]);
            v_layout[1]
        } else if self.filter_input.is_some() {
            let f_layout =
                Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).split(area);
            let prompt = Paragraph::new(Line::from(vec![
                Span::styled("filter> ", Style::default().fg(Color::LightYellow).bold()),
                Span::raw(self.filter_input.clone().unwrap_or_default()),
                Span::styled("█", Style::default().fg(Color::LightYellow)),
            ]))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::LightYellow)),
            );
            frame.render_widget(prompt, f_layout[0]);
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
        self.drain()
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(area);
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

        // Refresh detail every render so the right column stays in sync
        // with the cursor without explicit refresh elsewhere.
        // (Cheap — only does work if the focused entry actually changed.)
    }

    fn captures_input(&self) -> bool {
        // While the user is typing into a filter / vector prompt we
        // need every key, so the global Tab cycle / 1..9 / q don't
        // intercept. Otherwise behave normally.
        self.filter_input.is_some()
            || self
                .vector
                .as_ref()
                .map(|v| v.mode == VectorMode::Editing)
                .unwrap_or(false)
    }

    fn handle_event(&mut self, event: &Event) {
        let Event::Key(key) = event else { return };
        if !key.is_press() {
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
                self.last_status = Some("refreshed".into());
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
            KeyCode::Enter => {
                if self.vector.is_some() {
                    self.jump_to_focused_chunk();
                }
            }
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
            ("/", "filter keys"),
            ("v", "vector search"),
            ("M", "load more"),
            ("Enter (vec)", "open in editor"),
            ("R", "refresh"),
        ]
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "DB tab - navigation",
                bindings: vec![
                    ("j / k", "Move cursor in the focused column"),
                    ("h / l (or Tab / S-Tab)", "Move focus between Trees / Entries / Detail"),
                    ("g / G", "Top / bottom of the focused column"),
                    ("R", "Re-discover trees from sled"),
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
    let mut names: Vec<String> = kv.tables().unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let depth = name.matches('/').count() as u16;
            let leaf = name.rsplit('/').next().unwrap_or(&name).to_string();
            // Cache the count once at discovery.
            let count = kv.len(&name).ok();
            TreeNode {
                name,
                leaf,
                depth,
                count,
            }
        })
        .collect()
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
