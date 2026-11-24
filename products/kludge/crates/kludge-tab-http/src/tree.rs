//! The Collections sidebar's tree: folders under collections, the tree
//! operations, import / export, and linked-folder refresh (on `R`, or
//! from a file watcher).
//!
//! ```text
//! +- Collections | Profiles --------+
//! | - users-api  (3)  [linked]      |
//! |   - admin/                      |
//! |     > POST   create user        |
//! |   > GET    list users           |
//! | + scratch  (1)                  |
//! ```
//!
//! Keys (sidebar, Collections view; `tree_key` runs before the tab's
//! single-letter globals): `c` clone, `r` rename, `m` move (picker),
//! `d` delete (confirm), `n` / `N` new request / folder, `J` / `K`
//! reorder within the folder, `y` / `p` yank / paste a request (an
//! in-tab slot, not the clipboard), `I` import, `X` export to a new
//! Bruno folder, `R` refresh a linked collection, `zR` / `zM` open /
//! close everything, `za` fold the row. Names are asked for in the compact
//! `kludge_tab_api::Form`.
//!
//! The tree starts as `[http] tree_start` says: `collapsed` (the
//! default: every collection and folder closed), `open`, or `remember`
//! (each collection's folds as left, a row per collection in `http/ui`,
//! written when a key changes them).
//!
//! All file work (import, export, refresh reads) runs on
//! `kludge-http-tree` threads and comes back through one channel, merged
//! in `poll` (`drain_tree`). A watcher (`[http] watch_linked`) sends its
//! events into the same channel; they are debounced per collection.
//! Collection rows are shared by every session: every write bumps
//! `import::collections_generation`, and a tab that sees another
//! writer's bump re-reads the rows off-thread.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use kludge_storage::EnvStore;
use kludge_config::TreeStart;
use kludge_tab_api::{Form, FormOutcome};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::import::{self, ImportReport, Imported};
use crate::{
    Collection, HttpTab, Prompt, SavedRequest, SidebarRef, SidebarRow, StatusKind,
    TREE_COLLECTIONS, load_collections,
};

/// How long a watched folder must be quiet before it is re-read.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(200);

/// What a tree operation acts on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TreeTarget {
    Collection(usize),
    Folder(usize, String),
    Request(usize, usize),
}

/// What a tree form's `Enter` does.
#[derive(Clone, Debug)]
pub(crate) enum FormKind {
    Import,
    Export(usize),
    NewRequest { col: usize, folder: String },
    NewFolder { col: usize, parent: String },
    Clone { col: usize, req: usize },
    Rename(TreeTarget),
}

/// An open tree form.
pub(crate) struct TreeForm {
    pub kind: FormKind,
    pub form: Form,
}

/// `m`: where the request can go.
pub(crate) struct MovePicker {
    pub col: usize,
    pub req: usize,
    /// `(collection, folder)`; `""` = the collection's root.
    pub targets: Vec<(usize, String)>,
    pub cursor: usize,
}

/// A finished tree job, or a watcher event.
pub(crate) enum TreeIo {
    Imported(Result<ImportReport, String>),
    Exported {
        path: PathBuf,
        result: Result<usize, String>,
        /// What the format could not say (hurl's; empty for the others).
        warnings: Vec<String>,
    },
    Refreshed {
        name: String,
        started: Instant,
        /// Boxed: a collection (with its inherited auth) is large.
        result: Result<Box<(Imported, Vec<String>)>, String>,
    },
    Loaded {
        tag: u64,
        collections: Vec<Collection>,
    },
    Watch(Vec<PathBuf>),
}

/// A request (or collection) named the way that survives re-sorting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RefKey {
    Collection(String),
    Request {
        col: String,
        folder: String,
        name: String,
    },
}

/// The sidebar tree's per-session state.
pub(crate) struct TreeState {
    /// Folded folders: `(collection, folder path)`.
    pub collapsed: HashSet<(String, String)>,
    pub form: Option<TreeForm>,
    pub picker: Option<MovePicker>,
    /// `y`: the yanked request, pasted by `p`.
    pub yank: Option<SavedRequest>,
    tx: mpsc::Sender<TreeIo>,
    rx: mpsc::Receiver<TreeIo>,
    /// Imports / exports in flight.
    pub jobs: usize,
    /// Collections with a refresh read in flight.
    pub refreshing: HashSet<String>,
    /// Watched collections waiting out the debounce.
    pub due: BTreeMap<String, Instant>,
    /// `collections_generation()` last acted on.
    pub generation: u64,
    /// This tab's collection writes; a load older than the last is stale.
    pub writes: u64,
    pub loading: bool,
    pub reload_wanted: bool,
    /// Select this collection after the next load (an import's).
    pub select_after: Option<String>,
    /// `[http] watch_linked`.
    pub watch_linked: bool,
    /// `[http] tree_start`, and whether the first config has applied it.
    pub start: TreeStart,
    pub start_applied: bool,
    /// `z` pressed in the tree: `zR` / `zM` / `za` next.
    pub z_pending: bool,
    watcher: Option<notify::RecommendedWatcher>,
    watched: Vec<String>,
    /// The last refresh's duration (read, merge, save), for the probe.
    pub last_refresh: Option<Duration>,
}

impl TreeState {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            collapsed: HashSet::new(),
            form: None,
            picker: None,
            yank: None,
            tx,
            rx,
            jobs: 0,
            refreshing: HashSet::new(),
            due: BTreeMap::new(),
            generation: import::collections_generation(),
            writes: 0,
            loading: false,
            reload_wanted: false,
            select_after: None,
            watch_linked: false,
            start: TreeStart::Collapsed,
            start_applied: false,
            z_pending: false,
            watcher: None,
            watched: Vec::new(),
            last_refresh: None,
        }
    }

    /// A form or the move picker is open.
    pub(crate) fn captures(&self) -> bool {
        self.form.is_some() || self.picker.is_some()
    }
}

/// A tab's cursors back inside its (re-filled) rows.
macro_rules! clamp_tab_cursors {
    ($d:expr) => {{
        $d.headers_cursor = $d.headers_cursor.min($d.headers.len().saturating_sub(1));
        $d.params_cursor = $d.params_cursor.min($d.params.len().saturating_sub(1));
        $d.form_cursor = $d.form_cursor.min($d.body_form.len().saturating_sub(1));
        $d.multipart_cursor = $d
            .multipart_cursor
            .min($d.body_multipart.len().saturating_sub(1));
    }};
}

/// What a request tab holds of `r` (`fill_from_request!` then
/// `request_of!`): two stored requests a tab cannot tell apart compare
/// equal (a linked file's hash, the name, the folder are not tab fields).
pub(crate) fn tab_fields(r: &SavedRequest) -> SavedRequest {
    let mut s = crate::RequestSlot::fresh();
    fill_from_request!(s, r);
    request_of!(s)
}

pub(crate) fn parent_of(folder: &str) -> &str {
    folder.rsplit_once('/').map_or("", |(p, _)| p)
}

fn leaf_of(folder: &str) -> &str {
    folder.rsplit('/').next().unwrap_or(folder)
}

fn depth_of(folder: &str) -> usize {
    if folder.is_empty() {
        0
    } else {
        folder.matches('/').count() + 1
    }
}

/// `path` is `root` or inside it.
fn under(path: &Path, root: &str) -> bool {
    let root = Path::new(root);
    if path.starts_with(root) {
        return true;
    }
    // Event paths may come un-canonicalized (a symlinked temp dir).
    let probe = std::fs::canonicalize(path).or_else(|_| {
        path.parent()
            .map(std::fs::canonicalize)
            .unwrap_or_else(|| Err(std::io::Error::other("no parent")))
    });
    probe.is_ok_and(|p| p.starts_with(root))
}

/// A unique name in `taken` (lowercased): `base`, `base 2`, ...
fn free_name(base: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken.contains(&n.to_lowercase()))
        .unwrap_or_else(|| base.to_string())
}

impl HttpTab {
    // -- rows -----------------------------------------------------------------

    /// The sidebar rows: each collection, then (when expanded) its
    /// folders (children first, in `folders` order) and requests.
    pub(crate) fn tree_rows(&self) -> Vec<SidebarRow> {
        let mut rows = Vec::new();
        for (ci, c) in self.collections.iter().enumerate() {
            rows.push(SidebarRow::Collection { col: ci });
            if self.expanded.get(ci).copied().unwrap_or(false) {
                self.push_level(ci, c, "", &mut rows);
            }
        }
        rows
    }

    fn push_level(&self, ci: usize, c: &Collection, parent: &str, rows: &mut Vec<SidebarRow>) {
        for (fi, f) in c.folders.iter().enumerate() {
            if parent_of(f) != parent {
                continue;
            }
            rows.push(SidebarRow::Folder {
                col: ci,
                folder: fi,
            });
            if !self.tree.collapsed.contains(&(c.name.clone(), f.clone())) {
                self.push_level(ci, c, f, rows);
            }
        }
        for (ri, r) in c.requests.iter().enumerate() {
            if r.folder == parent {
                rows.push(SidebarRow::Request { col: ci, req: ri });
            }
        }
    }

    /// Indent depth of a row (collections are 0).
    pub(crate) fn row_depth(&self, row: SidebarRow) -> usize {
        match row {
            SidebarRow::Collection { .. } => 0,
            SidebarRow::Folder { col, folder } => self
                .collections
                .get(col)
                .and_then(|c| c.folders.get(folder))
                .map_or(1, |f| depth_of(f)),
            SidebarRow::Request { col, req } => self
                .collections
                .get(col)
                .and_then(|c| c.requests.get(req))
                .map_or(1, |r| depth_of(&r.folder) + 1),
        }
    }

    /// The `(collection, folder)` a new or pasted request goes into for
    /// the cursor's row.
    fn cursor_place(&self) -> Option<(usize, String)> {
        match self.cursor_row()? {
            SidebarRow::Collection { col } => Some((col, String::new())),
            SidebarRow::Folder { col, folder } => {
                Some((col, self.collections.get(col)?.folders.get(folder)?.clone()))
            }
            SidebarRow::Request { col, req } => Some((
                col,
                self.collections.get(col)?.requests.get(req)?.folder.clone(),
            )),
        }
    }

    fn cursor_target(&self) -> Option<TreeTarget> {
        Some(match self.cursor_row()? {
            SidebarRow::Collection { col } => TreeTarget::Collection(col),
            SidebarRow::Folder { col, folder } => {
                TreeTarget::Folder(col, self.collections.get(col)?.folders.get(folder)?.clone())
            }
            SidebarRow::Request { col, req } => TreeTarget::Request(col, req),
        })
    }

    /// `zR` (`open`) / `zM`: open or close every collection and folder.
    /// The cursor stays on its row's collection when that row hides.
    pub(crate) fn fold_all(&mut self, open: bool) {
        let col = self.cursor_row().map(|r| match r {
            SidebarRow::Collection { col }
            | SidebarRow::Folder { col, .. }
            | SidebarRow::Request { col, .. } => col,
        });
        self.expanded.fill(open);
        self.tree.collapsed.clear();
        if !open {
            for c in &self.collections {
                for f in &c.folders {
                    self.tree.collapsed.insert((c.name.clone(), f.clone()));
                }
            }
            if let Some(col) = col
                && let Some(i) = self
                    .tree_rows()
                    .iter()
                    .position(|r| *r == SidebarRow::Collection { col })
            {
                self.sidebar_cursor = i;
            }
        }
        self.clamp_cursor();
    }

    /// Close collection `col` and every folder in it (a collection first
    /// seen while the tree starts collapsed).
    fn fold_collection(&mut self, col: usize) {
        let Some(c) = self.collections.get(col) else {
            return;
        };
        for f in &c.folders {
            self.tree.collapsed.insert((c.name.clone(), f.clone()));
        }
        if let Some(e) = self.expanded.get_mut(col) {
            *e = false;
        }
    }

    /// `za`: fold / unfold the collection or folder under the cursor.
    pub(crate) fn fold_cursor_row(&mut self) {
        match self.cursor_row() {
            Some(SidebarRow::Collection { col }) => {
                if let Some(e) = self.expanded.get_mut(col) {
                    *e = !*e;
                }
            }
            Some(SidebarRow::Folder { col, folder }) => self.toggle_folder(col, folder),
            _ => {}
        }
        self.clamp_cursor();
    }

    /// A key after `z` in the tree. `true`: the chord took it.
    pub(crate) fn tree_z_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('R') => self.fold_all(true),
            KeyCode::Char('M') => self.fold_all(false),
            KeyCode::Char('a') => self.fold_cursor_row(),
            KeyCode::Esc => {}
            _ => return false,
        }
        true
    }

    /// Apply `[http] tree_start` once, at the first config: `collapsed`
    /// is how `HttpTab::new` left the tree, `open` opens it, `remember`
    /// reads each collection's row from `http/ui`.
    pub(crate) fn apply_tree_start(&mut self, start: TreeStart) {
        self.tree.start = start;
        if std::mem::replace(&mut self.tree.start_applied, true) {
            return;
        }
        match start {
            TreeStart::Collapsed => {}
            TreeStart::Open => self.fold_all(true),
            TreeStart::Remember => {
                for col in 0..self.collections.len() {
                    self.restore_folds(col);
                }
                self.clamp_cursor();
            }
        }
    }

    /// `remember`: collection `col`'s folds from its `http/ui` row; no
    /// row leaves it collapsed.
    fn restore_folds(&mut self, col: usize) {
        let Some(name) = self.collections.get(col).map(|c| c.name.clone()) else {
            return;
        };
        let Ok(Some(bytes)) = self.kv.get(TREE_UI, name.as_bytes()) else {
            return;
        };
        let Ok(row) = serde_json::from_slice::<FoldRow>(&bytes) else {
            return;
        };
        if let Some(e) = self.expanded.get_mut(col) {
            *e = row.open;
        }
        let c = &self.collections[col];
        for f in &c.folders {
            let k = (c.name.clone(), f.clone());
            if row.closed.contains(f) {
                self.tree.collapsed.insert(k);
            } else {
                self.tree.collapsed.remove(&k);
            }
        }
    }

    /// Every collection's folds: open, and its closed folders.
    pub(crate) fn fold_snapshot(&self) -> BTreeMap<String, FoldRow> {
        self.collections
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let closed = c
                    .folders
                    .iter()
                    .filter(|f| self.tree.collapsed.contains(&(c.name.clone(), (*f).clone())))
                    .cloned()
                    .collect();
                let open = self.expanded.get(i).copied().unwrap_or(false);
                (c.name.clone(), FoldRow { open, closed })
            })
            .collect()
    }

    /// `remember`: write the `http/ui` rows of the collections whose folds
    /// differ from `before` (one key's worth of change).
    pub(crate) fn save_changed_folds(&mut self, before: &BTreeMap<String, FoldRow>) {
        let after = self.fold_snapshot();
        let mut wrote = false;
        for (name, row) in &after {
            if before.get(name) == Some(row) {
                continue;
            }
            if let Ok(json) = serde_json::to_vec(row) {
                wrote |= self.kv.put(TREE_UI, name.as_bytes(), &json).is_ok();
            }
        }
        if wrote {
            let _ = self.kv.flush();
        }
    }

    /// Toggle a folder row's fold.
    pub(crate) fn toggle_folder(&mut self, col: usize, folder: usize) {
        let Some(c) = self.collections.get(col) else {
            return;
        };
        let Some(f) = c.folders.get(folder) else {
            return;
        };
        let k = (c.name.clone(), f.clone());
        if !self.tree.collapsed.remove(&k) {
            self.tree.collapsed.insert(k);
        }
    }

    /// `h` / `Left` in the tree: fold the open collection / folder under
    /// the cursor, else move to the row's parent (a folder or the
    /// collection). A folded collection is the left edge.
    pub(crate) fn tree_left(&mut self) {
        let Some(row) = self.cursor_row() else {
            return;
        };
        let (col, parent) = match row {
            SidebarRow::Collection { col } => {
                if let Some(e) = self.expanded.get_mut(col).filter(|e| **e) {
                    *e = false;
                }
                return;
            }
            SidebarRow::Folder { col, folder } => {
                let Some(c) = self.collections.get(col) else {
                    return;
                };
                let Some(f) = c.folders.get(folder) else {
                    return;
                };
                let k = (c.name.clone(), f.clone());
                if !self.tree.collapsed.contains(&k) {
                    self.tree.collapsed.insert(k);
                    return;
                }
                (col, parent_of(f).to_string())
            }
            SidebarRow::Request { col, req } => {
                let Some(r) = self.collections.get(col).and_then(|c| c.requests.get(req)) else {
                    return;
                };
                (col, r.folder.clone())
            }
        };
        let rows = self.tree_rows();
        let target = rows.iter().position(|r| match *r {
            SidebarRow::Collection { col: c } => c == col && parent.is_empty(),
            SidebarRow::Folder { col: c, folder } => {
                c == col
                    && !parent.is_empty()
                    && self.collections[c].folders.get(folder) == Some(&parent)
            }
            SidebarRow::Request { .. } => false,
        });
        if let Some(i) = target {
            self.sidebar_cursor = i;
        }
    }

    /// Put the cursor on request `req` of `col`, unfolding its way there.
    pub(crate) fn select_req(&mut self, col: usize, req: usize) {
        let Some(c) = self.collections.get(col) else {
            return;
        };
        let Some(r) = c.requests.get(req) else { return };
        let (name, mut f) = (c.name.clone(), r.folder.clone());
        while !f.is_empty() {
            self.tree.collapsed.remove(&(name.clone(), f.clone()));
            f = parent_of(&f).to_string();
        }
        if let Some(e) = self.expanded.get_mut(col) {
            *e = true;
        }
        if let Some(i) = self
            .tree_rows()
            .iter()
            .position(|r| *r == SidebarRow::Request { col, req })
        {
            self.sidebar_cursor = i;
        }
    }

    fn select_folder(&mut self, col: usize, path: &str) {
        let Some(c) = self.collections.get(col) else {
            return;
        };
        let name = c.name.clone();
        let Some(fi) = c.folders.iter().position(|f| f == path) else {
            return;
        };
        let mut f = parent_of(path).to_string();
        while !f.is_empty() {
            self.tree.collapsed.remove(&(name.clone(), f.clone()));
            f = parent_of(&f).to_string();
        }
        if let Some(e) = self.expanded.get_mut(col) {
            *e = true;
        }
        if let Some(i) = self
            .tree_rows()
            .iter()
            .position(|r| *r == SidebarRow::Folder { col, folder: fi })
        {
            self.sidebar_cursor = i;
        }
    }

    fn clamp_cursor(&mut self) {
        let n = self.tree_rows().len();
        self.sidebar_cursor = self.sidebar_cursor.min(n.saturating_sub(1));
    }

    // -- refs that survive a re-sort ------------------------------------------

    pub(crate) fn ref_key(&self, r: SidebarRef) -> Option<RefKey> {
        match r {
            SidebarRef::Collection { col } => {
                Some(RefKey::Collection(self.collections.get(col)?.name.clone()))
            }
            SidebarRef::Request { col, req } => {
                let c = self.collections.get(col)?;
                let r = c.requests.get(req)?;
                Some(RefKey::Request {
                    col: c.name.clone(),
                    folder: r.folder.clone(),
                    name: r.name.clone(),
                })
            }
        }
    }

    pub(crate) fn resolve_key(&self, k: &RefKey) -> Option<SidebarRef> {
        match k {
            RefKey::Collection(n) => self
                .collections
                .iter()
                .position(|c| &c.name == n)
                .map(|col| SidebarRef::Collection { col }),
            RefKey::Request { col, folder, name } => {
                let ci = self.collections.iter().position(|c| &c.name == col)?;
                let ri = self.collections[ci]
                    .requests
                    .iter()
                    .position(|r| &r.folder == folder && &r.name == name)?;
                Some(SidebarRef::Request { col: ci, req: ri })
            }
        }
    }

    /// The live request's ref and every slot's, by name.
    pub(crate) fn capture_refs(&self) -> Vec<Option<RefKey>> {
        let mut out = vec![self.current.and_then(|r| self.ref_key(r))];
        out.extend(
            self.slots
                .iter()
                .map(|s| s.current.and_then(|r| self.ref_key(r))),
        );
        out
    }

    /// Point the refs [`HttpTab::capture_refs`] took back at their
    /// requests after a change, `map` renaming keys the change renamed.
    /// A request that is gone leaves its ref empty.
    pub(crate) fn restore_refs(
        &mut self,
        keys: Vec<Option<RefKey>>,
        map: &dyn Fn(RefKey) -> RefKey,
    ) {
        let resolved: Vec<Option<SidebarRef>> = keys
            .into_iter()
            .map(|k| k.map(map).and_then(|k| self.resolve_key(&k)))
            .collect();
        let mut it = resolved.into_iter();
        self.current = it.next().flatten();
        for s in self.slots.iter_mut() {
            s.current = it.next().flatten();
        }
    }

    /// The stored request behind each ref [`HttpTab::capture_refs`] took,
    /// as this tab's copy of the rows has it now.
    pub(crate) fn stored_behind(&self, keys: &[Option<RefKey>]) -> Vec<Option<SavedRequest>> {
        keys.iter()
            .map(|k| match self.resolve_key(k.as_ref()?)? {
                SidebarRef::Request { col, req } => {
                    self.collections.get(col)?.requests.get(req).cloned()
                }
                SidebarRef::Collection { .. } => None,
            })
            .collect()
    }

    /// After the rows were re-read (another window's write, a linked
    /// refresh): every open tab whose stored request changed from
    /// `before` (what [`HttpTab::stored_behind`] gave for `keys` before
    /// the change) follows the store when clean - the store wins over a
    /// clean copy - and is kept and marked (`elsewhere`, the chip's `+!`)
    /// when dirty or mid-edit. A request gone (deleted, renamed away)
    /// leaves its tab a draft: the fields kept, dirty, no request. The
    /// response, its view, the sub-tab and the cursors stay.
    pub(crate) fn follow_store(
        &mut self,
        keys: &[Option<RefKey>],
        before: Vec<Option<SavedRequest>>,
    ) {
        let mut notes: Vec<String> = Vec::new();
        let mut changed = false;
        for (i, (key, old)) in keys.iter().zip(before).enumerate() {
            let Some(RefKey::Request { col, name, .. }) = key else {
                continue;
            };
            let Some(old) = old else { continue };
            let label = format!("{col}/{name}");
            // 0 is the live tab; `i` the parked slot `i - 1`.
            let now_ref = if i == 0 {
                self.current
            } else {
                self.slots.get(i - 1).and_then(|s| s.current)
            };
            let now = match now_ref {
                Some(SidebarRef::Request { col, req }) => self
                    .collections
                    .get(col)
                    .and_then(|c| c.requests.get(req))
                    .cloned(),
                _ => None,
            };
            let Some(new) = now else {
                if i == 0 {
                    self.dirty = true;
                    self.elsewhere = false;
                } else if let Some(s) = self.slots.get_mut(i - 1) {
                    s.dirty = true;
                    s.elsewhere = false;
                }
                notes.push(format!(
                    "{label} was deleted or renamed in another window - kept here as an unsaved draft"
                ));
                changed = true;
                continue;
            };
            if tab_fields(&new) == tab_fields(&old) {
                continue;
            }
            changed = true;
            if i == 0 {
                let editing = self.body_edit.is_some() || self.edit_target.is_some();
                if self.dirty || editing {
                    self.dirty = true;
                    self.elsewhere = true;
                    notes.push(format!("{label}: {}", crate::ELSEWHERE_TITLE.trim()));
                } else {
                    fill_from_request!(self, &new);
                    clamp_tab_cursors!(self);
                    self.fill_preset_memo();
                    notes.push(format!("{label} reloaded: saved in another window"));
                }
            } else if let Some(s) = self.slots.get_mut(i - 1) {
                if s.dirty || s.edit_target.is_some() {
                    s.dirty = true;
                    s.elsewhere = true;
                } else {
                    fill_from_request!(s, &new);
                    clamp_tab_cursors!(s);
                }
            }
        }
        if let Some(first) = notes.into_iter().next() {
            self.set_status(first, StatusKind::Info);
        }
        if changed {
            // A draft (or a marked tab) belongs in the saved strip.
            self.strip_touched = Some(Instant::now());
        }
    }

    /// Collections back in name order (`expanded` along), refs kept.
    fn resort_collections(&mut self, map: &dyn Fn(RefKey) -> RefKey) {
        let keys = self.capture_refs();
        let mut pairs: Vec<(Collection, bool)> = std::mem::take(&mut self.collections)
            .into_iter()
            .zip(
                std::mem::take(&mut self.expanded)
                    .into_iter()
                    .chain(std::iter::repeat(true)),
            )
            .collect();
        pairs.sort_by_key(|a| a.0.name.to_lowercase());
        (self.collections, self.expanded) = pairs.into_iter().unzip();
        self.restore_refs(keys, map);
    }

    /// After a write of this tab's own: adopt the new generation unless
    /// another writer moved it since this tab last looked.
    pub(crate) fn note_own_write(&mut self) {
        self.tree.writes += 1;
        let before = import::collections_generation();
        let now = import::bump_generation();
        if before == self.tree.generation {
            self.tree.generation = now;
        }
    }

    fn save_or_status(&mut self, col: usize) -> bool {
        match self.save_collection(col) {
            Ok(()) => true,
            Err(e) => {
                self.set_status(format!("save failed: {e}"), StatusKind::Error);
                false
            }
        }
    }

    // -- keys -----------------------------------------------------------------

    /// A key while the sidebar shows Collections. `true` when it was a
    /// tree key.
    pub(crate) fn tree_key(&mut self, key: KeyEvent) -> bool {
        if self.coll_vars_key(key) {
            return true;
        }
        // The providers block above the tree (`providers.rs`), then the
        // Flows block between them (8.9, `flows_block.rs`).
        if self.providers.cursor.is_some() {
            return self.providers_key(key);
        }
        if self.flows.cursor.is_some() {
            return self.flows_key(key);
        }
        if !self.coll_vars_focused() && self.flows_key(key) {
            return true;
        }
        match key.code {
            KeyCode::Char('c') => self.start_clone(),
            KeyCode::Char('r') => self.start_tree_rename(),
            KeyCode::Char('m') => self.start_move(),
            KeyCode::Char('d') => self.start_tree_delete(),
            KeyCode::Char('n') => self.start_tree_new(false),
            KeyCode::Char('N') => self.start_tree_new(true),
            KeyCode::Char('J') => self.reorder(1),
            KeyCode::Char('K') => self.reorder(-1),
            KeyCode::Char('y') => self.yank_request(),
            KeyCode::Char('p') => self.paste_request(),
            KeyCode::Char('I') => self.start_import(),
            KeyCode::Char('X') => self.start_export(),
            // The HTTP profile's cookie jar (the sidebar's third view).
            KeyCode::Char('C') => self.focus_cookies(),
            KeyCode::Char('R') => self.refresh_cursor_collection(),
            // A collection / folder: `Enter` runs it (after y/n), `e`
            // edits what its requests inherit. A request keeps `Enter`.
            KeyCode::Enter => match self.cursor_target() {
                Some(t @ (TreeTarget::Collection(_) | TreeTarget::Folder(..))) => self.ask_run(t),
                _ => return false,
            },
            KeyCode::Char('e') => self.start_settings_edit(),
            _ => return false,
        }
        true
    }

    /// A key while a tree form or the move picker is open.
    pub(crate) fn tree_popup_key(&mut self, key: KeyEvent) {
        if let Some(mut p) = self.tree.picker.take() {
            let n = p.targets.len();
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => return,
                KeyCode::Char('j') | KeyCode::Down if n > 0 => p.cursor = (p.cursor + 1).min(n - 1),
                KeyCode::Char('k') | KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
                KeyCode::Char('g') | KeyCode::Home => p.cursor = 0,
                KeyCode::Char('G') | KeyCode::End => p.cursor = n.saturating_sub(1),
                KeyCode::Enter => {
                    if let Some((tc, tf)) = p.targets.get(p.cursor).cloned() {
                        self.move_request(p.col, p.req, tc, &tf);
                    }
                    return;
                }
                _ => {}
            }
            self.tree.picker = Some(p);
            return;
        }
        let Some(mut tf) = self.tree.form.take() else {
            return;
        };
        match tf.form.handle_key(&key) {
            FormOutcome::Continue => self.tree.form = Some(tf),
            FormOutcome::Cancel => {}
            FormOutcome::Submit => {
                if let Err(why) = self.submit_tree_form(&tf) {
                    self.set_status(why, StatusKind::Error);
                    self.tree.form = Some(tf);
                }
            }
        }
    }

    /// A paste while a tree form is open goes into it.
    pub(crate) fn tree_paste(&mut self, text: &str) -> bool {
        match self.tree.form.as_mut() {
            Some(tf) => {
                tf.form.paste(text);
                true
            }
            None => false,
        }
    }

    fn open_form(&mut self, kind: FormKind, form: Form) {
        self.tree.form = Some(TreeForm { kind, form });
    }

    fn start_clone(&mut self) {
        let Some(SidebarRow::Request { col, req }) = self.cursor_row() else {
            self.set_status(
                "c clones a request: put the cursor on one".into(),
                StatusKind::Info,
            );
            return;
        };
        let r = &self.collections[col].requests[req];
        let taken = import::names_in(&self.collections[col], &r.folder);
        let suggestion = free_name(&format!("{} copy", r.name), &taken);
        let form = Form::new(format!("clone {}", r.name), "clone").field("name", &suggestion);
        self.open_form(FormKind::Clone { col, req }, form);
    }

    fn start_tree_rename(&mut self) {
        let Some(t) = self.cursor_target() else {
            return;
        };
        let (what, name) = match &t {
            TreeTarget::Collection(c) => ("collection", self.collections[*c].name.clone()),
            TreeTarget::Folder(_, f) => ("folder", leaf_of(f).to_string()),
            TreeTarget::Request(c, r) => {
                ("request", self.collections[*c].requests[*r].name.clone())
            }
        };
        let form = Form::new(format!("rename {what} {name}"), "rename").field("name", &name);
        self.open_form(FormKind::Rename(t), form);
    }

    fn start_tree_new(&mut self, folder: bool) {
        let Some((col, place)) = self.cursor_place() else {
            self.set_status(
                "no collection yet: A creates one (or I imports)".into(),
                StatusKind::Info,
            );
            return;
        };
        let at = if place.is_empty() {
            self.collections[col].name.clone()
        } else {
            format!("{}/{}", self.collections[col].name, place)
        };
        if folder {
            let form = Form::new(format!("new folder in {at}"), "create").field("name", "");
            self.open_form(FormKind::NewFolder { col, parent: place }, form);
        } else {
            let form = Form::new(format!("new request in {at}"), "create").field("name", "");
            self.open_form(FormKind::NewRequest { col, folder: place }, form);
        }
    }

    /// `I`: the picker - the clipboard's curl (read here, on the key) or
    /// a file or folder.
    fn start_import(&mut self) {
        let curl = self
            .clip
            .get()
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| import::is_curl_command(t));
        self.open_import_picker(curl);
    }

    /// The path form (the `I` picker's file row).
    pub(crate) fn start_path_import(&mut self) {
        if self.tree.jobs > 0 {
            self.set_status(
                "an import / export is still running".into(),
                StatusKind::Error,
            );
            return;
        }
        let form = Form::new(
            "import: Bruno folder, Postman, OpenAPI, Insomnia, HAR or curl",
            "import",
        )
        .field("path", "")
        .field("link (y/n)", "n");
        self.open_form(FormKind::Import, form);
    }

    /// `X` then Bruno: the new folder's path.
    pub(crate) fn start_bruno_export(&mut self, col: usize) {
        let Some(name) = self.collections.get(col).map(|c| &c.name) else {
            return;
        };
        let form =
            Form::new(format!("export {name} to a new Bruno folder"), "export").field("path", name);
        self.open_form(FormKind::Export(col), form);
    }

    fn submit_tree_form(&mut self, tf: &TreeForm) -> Result<(), String> {
        let v0 = tf.form.value(0).trim().to_string();
        match &tf.kind {
            FormKind::Import => {
                let path = self.resolve_path(&v0)?;
                let link = matches!(
                    tf.form.value(1).trim().to_ascii_lowercase().as_str(),
                    "y" | "yes" | "link" | "true" | "1"
                );
                // A file holding a curl: the curl form (a flow when it
                // matches a saved request), not a request in `curl`.
                if !link
                    && path.is_file()
                    && let Ok(text) = import::read_text(&path)
                    && import::is_curl_command(&text)
                {
                    let fallback = self.cursor_collection_name();
                    self.open_curl_import(&text, fallback);
                    return Ok(());
                }
                self.spawn_import(path, link);
                Ok(())
            }
            FormKind::Export(col) => {
                let path = self.resolve_path(&v0)?;
                let c = self
                    .collections
                    .get(*col)
                    .cloned()
                    .ok_or("the collection is gone")?;
                if !c.linked_path.is_empty() && import::link_key(&path) == c.linked_path {
                    return Err("that is the linked folder itself: export writes a new one".into());
                }
                self.spawn_tree_job(move || TreeIo::Exported {
                    result: import::bruno::export_folder(&c, &path),
                    path,
                    warnings: Vec::new(),
                });
                Ok(())
            }
            FormKind::NewRequest { col, folder } => {
                let (col, folder) = (*col, folder.clone());
                self.check_name(col, &folder, &v0, None)?;
                let mut r = import::blank_request(&v0, "GET");
                r.folder = folder;
                self.collections[col].requests.push(r);
                if !self.save_or_status(col) {
                    self.collections[col].requests.pop();
                    return Ok(());
                }
                let req = self.collections[col].requests.len() - 1;
                self.select_req(col, req);
                // Into its own request tab: a dirty working copy stays in
                // the tab it is in.
                self.open_request_tab(col, req);
                self.set_status(format!("new request: {v0}"), StatusKind::Info);
                Ok(())
            }
            FormKind::NewFolder { col, parent } => {
                let col = *col;
                if v0.is_empty() || v0.contains('/') {
                    return Err("a folder name, without /".into());
                }
                let path = import::join_folder(parent, &v0);
                if self.collections[col]
                    .folders
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&path))
                {
                    return Err(format!("exists: {path}"));
                }
                self.collections[col].folders.push(path.clone());
                if !self.save_or_status(col) {
                    self.collections[col].folders.pop();
                    return Ok(());
                }
                self.select_folder(col, &path);
                self.set_status(format!("new folder: {path}"), StatusKind::Info);
                Ok(())
            }
            FormKind::Clone { col, req } => {
                let (col, req) = (*col, *req);
                let Some(src) = self.collections.get(col).and_then(|c| c.requests.get(req)) else {
                    return Ok(());
                };
                let folder = src.folder.clone();
                self.check_name(col, &folder, &v0, None)?;
                let mut r = self.collections[col].requests[req].clone();
                r.name = v0.clone();
                r.source_path.clear();
                r.source_hash.clear();
                let keys = self.capture_refs();
                self.collections[col].requests.insert(req + 1, r);
                self.restore_refs(keys, &|k| k);
                if !self.save_or_status(col) {
                    return Ok(());
                }
                self.select_req(col, req + 1);
                self.set_status(format!("cloned -> {v0}"), StatusKind::Info);
                Ok(())
            }
            FormKind::Rename(t) => self.rename(t.clone(), &v0),
        }
    }

    /// Refuse an empty name or one already used in the folder (`except`
    /// = the request being renamed).
    fn check_name(
        &self,
        col: usize,
        folder: &str,
        name: &str,
        except: Option<usize>,
    ) -> Result<(), String> {
        if name.is_empty() {
            return Err("a name first".into());
        }
        let clash = self.collections[col]
            .requests
            .iter()
            .enumerate()
            .any(|(i, r)| {
                Some(i) != except && r.folder == folder && r.name.eq_ignore_ascii_case(name)
            });
        if clash {
            return Err(format!("exists here: {name}"));
        }
        Ok(())
    }

    fn rename(&mut self, t: TreeTarget, new: &str) -> Result<(), String> {
        if new.is_empty() {
            return Err("a name first".into());
        }
        match t {
            TreeTarget::Collection(col) => {
                let old = self.collections[col].name.clone();
                if new == old {
                    return Ok(());
                }
                if self
                    .collections
                    .iter()
                    .enumerate()
                    .any(|(i, c)| i != col && c.name.eq_ignore_ascii_case(new))
                {
                    return Err(format!("exists: {new}"));
                }
                // Refs are by index, so the new name is already theirs;
                // the re-sort below re-points them by that name.
                self.collections[col].name = new.to_string();
                if !self.save_or_status(col) {
                    self.collections[col].name = old;
                    return Ok(());
                }
                let _ = self.kv.delete(TREE_COLLECTIONS, old.as_bytes());
                let _ = self.kv.flush();
                // 8.1: its entries move with it.
                crate::entries::move_collection(&*self.kv, &old, new);
                self.note_own_write();
                self.tree.collapsed = std::mem::take(&mut self.tree.collapsed)
                    .into_iter()
                    .map(|(c, f)| {
                        if c == old {
                            (new.to_string(), f)
                        } else {
                            (c, f)
                        }
                    })
                    .collect();
                self.resort_collections(&|k| k);
                if let Some(i) = self.collections.iter().position(|c| c.name == new) {
                    self.select_collection_idx(i);
                }
                self.set_status(format!("renamed -> {new}"), StatusKind::Info);
            }
            TreeTarget::Folder(col, path) => {
                if new.contains('/') {
                    return Err("a folder name, without /".into());
                }
                let parent = parent_of(&path).to_string();
                let to = import::join_folder(&parent, new);
                if to == path {
                    return Ok(());
                }
                if self.collections[col]
                    .folders
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&to))
                {
                    return Err(format!("exists: {to}"));
                }
                let keys = self.capture_refs();
                let moved = |f: &str| -> Option<String> {
                    if f == path {
                        Some(to.clone())
                    } else {
                        f.strip_prefix(&format!("{path}/"))
                            .map(|rest| format!("{to}/{rest}"))
                    }
                };
                let c = &mut self.collections[col];
                for f in c.folders.iter_mut() {
                    if let Some(n) = moved(f) {
                        *f = n;
                    }
                }
                c.folder_settings = std::mem::take(&mut c.folder_settings)
                    .into_iter()
                    .map(|(f, s)| (moved(&f).unwrap_or(f), s))
                    .collect();
                for r in c.requests.iter_mut() {
                    if let Some(n) = moved(&r.folder) {
                        r.folder = n;
                    }
                }
                let cname = c.name.clone();
                let (p2, t2) = (path.clone(), to.clone());
                self.restore_refs(keys, &move |k| match k {
                    RefKey::Request { col, folder, name } if col == cname => {
                        let folder = if folder == p2 {
                            t2.clone()
                        } else if let Some(rest) = folder.strip_prefix(&format!("{p2}/")) {
                            format!("{t2}/{rest}")
                        } else {
                            folder
                        };
                        RefKey::Request { col, folder, name }
                    }
                    k => k,
                });
                self.save_or_status(col);
                self.select_folder(col, &to);
                self.set_status(format!("renamed -> {to}"), StatusKind::Info);
            }
            TreeTarget::Request(col, req) => {
                let folder = self.collections[col].requests[req].folder.clone();
                if self.collections[col].requests[req].name == new {
                    return Ok(());
                }
                self.check_name(col, &folder, new, Some(req))?;
                self.collections[col].requests[req].name = new.to_string();
                if !self.save_or_status(col) {
                    return Ok(());
                }
                self.select_req(col, req);
                self.set_status(format!("renamed -> {new}"), StatusKind::Info);
            }
        }
        Ok(())
    }

    fn select_collection_idx(&mut self, col: usize) {
        if let Some(i) = self
            .tree_rows()
            .iter()
            .position(|r| *r == SidebarRow::Collection { col })
        {
            self.sidebar_cursor = i;
        }
    }

    fn start_move(&mut self) {
        let Some(SidebarRow::Request { col, req }) = self.cursor_row() else {
            self.set_status(
                "m moves a request: put the cursor on one".into(),
                StatusKind::Info,
            );
            return;
        };
        let here = self.collections[col].requests[req].folder.clone();
        let mut targets = Vec::new();
        for (ci, c) in self.collections.iter().enumerate() {
            for f in std::iter::once("").chain(c.folders.iter().map(String::as_str)) {
                if !(ci == col && f == here) {
                    targets.push((ci, f.to_string()));
                }
            }
        }
        if targets.is_empty() {
            self.set_status(
                "nowhere to move it: N makes a folder".into(),
                StatusKind::Info,
            );
            return;
        }
        self.tree.picker = Some(MovePicker {
            col,
            req,
            targets,
            cursor: 0,
        });
    }

    /// Move request `req` of `col` into `(to_col, to_folder)`, at the end
    /// of that folder. Leaving its linked collection makes it kludge-side.
    pub(crate) fn move_request(&mut self, col: usize, req: usize, to_col: usize, to_folder: &str) {
        let Some(r) = self
            .collections
            .get(col)
            .and_then(|c| c.requests.get(req))
            .cloned()
        else {
            return;
        };
        if let Err(e) = self.check_name(to_col, to_folder, &r.name, (to_col == col).then_some(req))
        {
            self.set_status(format!("not moved: {e}"), StatusKind::Error);
            return;
        }
        let keys = self.capture_refs();
        let old_key = RefKey::Request {
            col: self.collections[col].name.clone(),
            folder: r.folder.clone(),
            name: r.name.clone(),
        };
        let new_key = RefKey::Request {
            col: self.collections[to_col].name.clone(),
            folder: to_folder.to_string(),
            name: r.name.clone(),
        };
        let mut moved = self.collections[col].requests.remove(req);
        moved.folder = to_folder.to_string();
        if to_col != col {
            moved.source_path.clear();
            moved.source_hash.clear();
        }
        self.collections[to_col].requests.push(moved);
        self.restore_refs(keys, &move |k| {
            if k == old_key { new_key.clone() } else { k }
        });
        let ok = self.save_or_status(col) && (to_col == col || self.save_or_status(to_col));
        let idx = self.collections[to_col].requests.len() - 1;
        self.select_req(to_col, idx);
        if ok {
            let place = if to_folder.is_empty() {
                format!("{}/", self.collections[to_col].name)
            } else {
                format!("{}/{to_folder}/", self.collections[to_col].name)
            };
            self.set_status(format!("moved {} -> {place}", r.name), StatusKind::Info);
        }
    }

    fn start_tree_delete(&mut self) {
        let Some(t) = self.cursor_target() else {
            return;
        };
        self.prompt = Some(Prompt::TreeDelete(t));
    }

    /// The footer's delete question for `t`.
    pub(crate) fn tree_delete_label(&self, t: &TreeTarget) -> String {
        match t {
            TreeTarget::Collection(c) => self
                .collections
                .get(*c)
                .map(|c| format!("collection {} ({} requests)", c.name, c.requests.len()))
                .unwrap_or_default(),
            TreeTarget::Folder(c, f) => {
                let n = self.collections.get(*c).map_or(0, |c| {
                    c.requests
                        .iter()
                        .filter(|r| r.folder == *f || r.folder.starts_with(&format!("{f}/")))
                        .count()
                });
                format!("folder {f}/ and its {n} request(s)")
            }
            TreeTarget::Request(c, r) => self
                .collections
                .get(*c)
                .and_then(|c| c.requests.get(*r))
                .map(|r| format!("request {}", r.name))
                .unwrap_or_default(),
        }
    }

    /// `y` on the footer's delete question.
    pub(crate) fn tree_delete(&mut self, t: TreeTarget) {
        match t {
            TreeTarget::Collection(col) => {
                if col >= self.collections.len() {
                    return;
                }
                let name = self.collections[col].name.clone();
                let keys = self.capture_refs();
                let _ = self.kv.delete(TREE_COLLECTIONS, name.as_bytes());
                let _ = self.kv.flush();
                // 8.1: its entries go too.
                crate::entries::drop_collection(&*self.kv, &name);
                self.note_own_write();
                self.collections.remove(col);
                self.expanded.remove(col);
                self.restore_refs(keys, &|k| k);
                self.clamp_cursor();
                self.set_status(format!("deleted: {name}"), StatusKind::Info);
            }
            TreeTarget::Folder(col, path) => {
                let keys = self.capture_refs();
                let inside = |f: &str| f == path || f.starts_with(&format!("{path}/"));
                let c = &mut self.collections[col];
                let before = c.requests.len();
                c.requests.retain(|r| !inside(&r.folder));
                c.folders.retain(|f| !inside(f));
                c.folder_settings.retain(|f, _| !inside(f));
                let gone = before - c.requests.len();
                self.restore_refs(keys, &|k| k);
                self.save_or_status(col);
                self.clamp_cursor();
                self.set_status(
                    format!("deleted: {path}/ ({gone} request(s))"),
                    StatusKind::Info,
                );
            }
            TreeTarget::Request(col, req) => {
                if req >= self.collections.get(col).map_or(0, |c| c.requests.len()) {
                    return;
                }
                let keys = self.capture_refs();
                let r = self.collections[col].requests.remove(req);
                self.restore_refs(keys, &|k| k);
                self.save_or_status(col);
                self.clamp_cursor();
                self.set_status(format!("deleted: {}", r.name), StatusKind::Info);
            }
        }
    }

    /// `J` / `K`: swap the cursor's request (or folder) with its next /
    /// previous sibling.
    fn reorder(&mut self, delta: i32) {
        match self.cursor_row() {
            Some(SidebarRow::Request { col, req }) => {
                let folder = self.collections[col].requests[req].folder.clone();
                let reqs = &self.collections[col].requests;
                let other = if delta > 0 {
                    (req + 1..reqs.len()).find(|&i| reqs[i].folder == folder)
                } else {
                    (0..req).rev().find(|&i| reqs[i].folder == folder)
                };
                let Some(other) = other else { return };
                let keys = self.capture_refs();
                self.collections[col].requests.swap(req, other);
                self.restore_refs(keys, &|k| k);
                if self.save_or_status(col) {
                    self.select_req(col, other);
                }
            }
            Some(SidebarRow::Folder { col, folder }) => {
                let fs = &self.collections[col].folders;
                let parent = parent_of(&fs[folder]).to_string();
                let other = if delta > 0 {
                    (folder + 1..fs.len()).find(|&i| parent_of(&fs[i]) == parent)
                } else {
                    (0..folder).rev().find(|&i| parent_of(&fs[i]) == parent)
                };
                let Some(other) = other else { return };
                self.collections[col].folders.swap(folder, other);
                let path = self.collections[col].folders[other].clone();
                if self.save_or_status(col) {
                    self.select_folder(col, &path);
                }
            }
            Some(SidebarRow::Collection { .. }) => self.set_status(
                "collections sort by name: J/K reorder requests and folders".into(),
                StatusKind::Info,
            ),
            None => {}
        }
    }

    fn yank_request(&mut self) {
        let Some(SidebarRow::Request { col, req }) = self.cursor_row() else {
            self.set_status(
                "y yanks a request: put the cursor on one".into(),
                StatusKind::Info,
            );
            return;
        };
        let r = self.collections[col].requests[req].clone();
        self.set_status(
            format!("yanked {} | p pastes it (into any collection)", r.name),
            StatusKind::Info,
        );
        self.tree.yank = Some(r);
    }

    fn paste_request(&mut self) {
        let Some(mut r) = self.tree.yank.clone() else {
            self.set_status(
                "nothing yanked: y on a request first".into(),
                StatusKind::Info,
            );
            return;
        };
        let Some((col, folder)) = self.cursor_place() else {
            return;
        };
        let taken = import::names_in(&self.collections[col], &folder);
        let name = if taken.contains(&r.name.to_lowercase()) {
            free_name(&format!("{} copy", r.name), &taken)
        } else {
            r.name.clone()
        };
        r.name = name.clone();
        r.folder = folder;
        r.source_path.clear();
        r.source_hash.clear();
        self.collections[col].requests.push(r);
        if !self.save_or_status(col) {
            self.collections[col].requests.pop();
            return;
        }
        let idx = self.collections[col].requests.len() - 1;
        self.select_req(col, idx);
        let cname = self.collections[col].name.clone();
        self.set_status(format!("pasted {name} into {cname}"), StatusKind::Info);
    }

    // -- jobs -----------------------------------------------------------------

    pub(crate) fn spawn_tree_job(&mut self, job: impl FnOnce() -> TreeIo + Send + 'static) {
        let tx = self.tree.tx.clone();
        let started = std::thread::Builder::new()
            .name("kludge-http-tree".into())
            .spawn(move || {
                let _ = tx.send(job());
            });
        match started {
            Ok(_) => self.tree.jobs += 1,
            Err(e) => self.set_status(format!("tree job: {e}"), StatusKind::Error),
        }
    }

    fn spawn_import(&mut self, path: PathBuf, link: bool) {
        let kv = self.kv.clone();
        self.set_status(
            format!("importing {} ...", path.display()),
            StatusKind::Info,
        );
        self.spawn_tree_job(move || TreeIo::Imported(import::import_into_store(&kv, &path, link)));
    }

    fn refresh_cursor_collection(&mut self) {
        let Some(col) = self.cursor_collection() else {
            return;
        };
        let c = &self.collections[col];
        if c.linked_path.is_empty() {
            let msg = format!(
                "{} is not linked (I with link: y links a Bruno folder)",
                c.name
            );
            self.set_status(msg, StatusKind::Info);
            return;
        }
        let name = c.name.clone();
        self.start_refresh(&name);
    }

    /// Re-read collection `name`'s linked folder off-thread (merged in
    /// `poll`). One read per collection at a time.
    pub(crate) fn start_refresh(&mut self, name: &str) {
        if self.tree.refreshing.contains(name) {
            return;
        }
        let Some(c) = self.collections.iter().find(|c| c.name == name) else {
            return;
        };
        let (path, store) = (
            PathBuf::from(&c.linked_path),
            EnvStore::new(self.kv.clone()),
        );
        let (tx, name2, started) = (self.tree.tx.clone(), name.to_string(), Instant::now());
        let spawned = std::thread::Builder::new()
            .name("kludge-http-tree".into())
            .spawn(move || {
                let result = import::bruno::read_folder(&path).map(|mut imp| {
                    let mut lines = std::mem::take(&mut imp.notes);
                    lines.extend(import::merge_envs(&store, &imp.envs));
                    Box::new((imp, lines))
                });
                let _ = tx.send(TreeIo::Refreshed {
                    name: name2,
                    started,
                    result,
                });
            });
        match spawned {
            Ok(_) => {
                self.tree.refreshing.insert(name.to_string());
            }
            Err(e) => self.set_status(format!("refresh: {e}"), StatusKind::Error),
        }
    }

    fn start_reload(&mut self) {
        self.tree.reload_wanted = false;
        self.tree.loading = true;
        self.tree.generation = import::collections_generation();
        let (kv, tx, tag) = (self.kv.clone(), self.tree.tx.clone(), self.tree.writes);
        let spawned = std::thread::Builder::new()
            .name("kludge-http-tree".into())
            .spawn(move || {
                let collections = load_collections(&*kv);
                let _ = tx.send(TreeIo::Loaded { tag, collections });
            });
        if let Err(e) = spawned {
            self.tree.loading = false;
            self.set_status(format!("collections load: {e}"), StatusKind::Error);
        }
    }

    /// True while a tree job, refresh or load is in flight (tests).
    pub fn tree_busy(&self) -> bool {
        self.tree.jobs > 0
            || !self.tree.refreshing.is_empty()
            || self.tree.loading
            || self.tree.reload_wanted
            || !self.tree.due.is_empty()
    }

    /// Merge finished tree jobs and watcher events (from `poll`); start
    /// due refreshes and reloads. Returns whether anything changed.
    pub(crate) fn drain_tree(&mut self) -> bool {
        // A form, the picker and the delete question hold row indexes: a
        // reload or a refresh merge waits until they close.
        let held = self.tree.captures()
            || matches!(self.prompt, Some(Prompt::TreeDelete(_) | Prompt::Run(_)))
            // The run options / export forms hold a collection index too.
            || self.popup.is_some();
        let mut changed = false;
        while let Ok(msg) = self.tree.rx.try_recv() {
            changed = true;
            match msg {
                TreeIo::Imported(r) => {
                    self.tree.jobs = self.tree.jobs.saturating_sub(1);
                    match r {
                        Ok(rep) => {
                            let mut msg = rep.summary();
                            if let Some(first) = rep.lines.first() {
                                msg.push_str(&format!(" | {first}"));
                                if rep.lines.len() > 1 {
                                    msg.push_str(&format!(" (+{} more)", rep.lines.len() - 1));
                                }
                            }
                            self.set_status(msg, StatusKind::Info);
                            self.tree.select_after = Some(rep.collection);
                            self.tree.reload_wanted = true;
                        }
                        Err(e) => self.set_status(format!("import failed: {e}"), StatusKind::Error),
                    }
                }
                TreeIo::Exported {
                    path,
                    result,
                    warnings,
                } => {
                    self.tree.jobs = self.tree.jobs.saturating_sub(1);
                    match result {
                        Ok(n) => self.set_status(
                            format!(
                                "exported {n} request(s) to {}{}",
                                path.display(),
                                crate::export::hurl::warning_note(&warnings)
                            ),
                            StatusKind::Info,
                        ),
                        Err(e) => self.set_status(format!("export failed: {e}"), StatusKind::Error),
                    }
                }
                TreeIo::Refreshed {
                    name,
                    started,
                    result,
                } => {
                    self.tree.refreshing.remove(&name);
                    if held {
                        // Read it again once the popup is gone.
                        self.tree.due.insert(name, Instant::now());
                        continue;
                    }
                    match result {
                        Ok(b) => {
                            let (imp, lines) = *b;
                            self.merge_refresh(&name, imp, &lines, started)
                        }
                        Err(e) => self
                            .set_status(format!("refresh {name} failed: {e}"), StatusKind::Error),
                    }
                }
                TreeIo::Loaded { tag, collections } => {
                    self.tree.loading = false;
                    if held || tag != self.tree.writes {
                        self.tree.reload_wanted = true;
                    } else {
                        self.adopt_collections(collections);
                    }
                }
                TreeIo::Watch(paths) => {
                    let at = Instant::now() + WATCH_DEBOUNCE;
                    let hits: Vec<String> = self
                        .collections
                        .iter()
                        .filter(|c| {
                            !c.linked_path.is_empty()
                                && paths.iter().any(|p| under(p, &c.linked_path))
                        })
                        .map(|c| c.name.clone())
                        .collect();
                    for n in hits {
                        self.tree.due.insert(n, at);
                    }
                }
            }
        }
        let now = Instant::now();
        let ready: Vec<String> = self
            .tree
            .due
            .iter()
            .filter(|(n, t)| !held && **t <= now && !self.tree.refreshing.contains(*n))
            .map(|(n, _)| n.clone())
            .collect();
        for n in ready {
            self.tree.due.remove(&n);
            self.start_refresh(&n);
        }
        if !held
            && !self.tree.loading
            && (self.tree.reload_wanted || import::collections_generation() != self.tree.generation)
        {
            self.start_reload();
        }
        self.sync_watcher();
        changed
    }

    fn merge_refresh(&mut self, name: &str, imp: Imported, lines: &[String], started: Instant) {
        let Some(col) = self.collections.iter().position(|c| c.name == name) else {
            return;
        };
        let (merged, counts) = import::merge_linked(&self.collections[col], imp.collection);
        let keys = self.capture_refs();
        let before = self.stored_behind(&keys);
        let changed = merged != self.collections[col];
        self.collections[col] = merged;
        self.restore_refs(keys.clone(), &|k| k);
        self.follow_store(&keys, before);
        self.clamp_cursor();
        if changed && !self.save_or_status(col) {
            return;
        }
        self.tree.last_refresh = Some(started.elapsed());
        let mut msg = counts.note(name);
        if let Some(first) = lines
            .iter()
            .find(|l| l.starts_with("profile") && !l.contains("+0 new"))
        {
            msg.push_str(&format!(" | {first}"));
        }
        self.set_status(msg, StatusKind::Info);
    }

    /// Take a fresh read of every collection row: expansion kept by
    /// name, refs re-pointed, the cursor clamped (or on the imported one).
    pub(crate) fn adopt_collections(&mut self, collections: Vec<Collection>) {
        let prev: BTreeMap<String, bool> = self
            .collections
            .iter()
            .zip(self.expanded.iter())
            .map(|(c, e)| (c.name.clone(), *e))
            .collect();
        let keys = self.capture_refs();
        let before = self.stored_behind(&keys);
        self.collections = collections;
        let open = self.tree.start == TreeStart::Open;
        self.expanded = self
            .collections
            .iter()
            .map(|c| prev.get(&c.name).copied().unwrap_or(open))
            .collect();
        // A collection this tab hasn't seen starts as the tree does.
        if !open {
            let new: Vec<usize> = (0..self.collections.len())
                .filter(|&i| !prev.contains_key(&self.collections[i].name))
                .collect();
            for col in new {
                self.fold_collection(col);
                if self.tree.start == TreeStart::Remember {
                    self.restore_folds(col);
                }
            }
        }
        self.restore_refs(keys.clone(), &|k| k);
        self.follow_store(&keys, before);
        self.clamp_cursor();
        // The imported collection, once a load has it. A load that began
        // before the import's write (another session's or test's write
        // moved the generation meanwhile) lands without it: keep the name
        // while the reload the import asked for is still to come, or the
        // selection was lost to that race.
        let found = self
            .tree
            .select_after
            .as_ref()
            .and_then(|n| self.collections.iter().position(|c| &c.name == n));
        if let Some(i) = found {
            self.tree.select_after = None;
            self.select_collection_idx(i);
        } else if !self.tree.reload_wanted {
            self.tree.select_after = None;
        }
    }

    /// Keep the watcher on exactly the linked folders while
    /// `[http] watch_linked` is on.
    fn sync_watcher(&mut self) {
        if !self.tree.watch_linked && self.tree.watched.is_empty() {
            return;
        }
        let mut want: Vec<String> = if self.tree.watch_linked {
            self.collections
                .iter()
                .filter(|c| !c.linked_path.is_empty())
                .map(|c| c.linked_path.clone())
                .collect()
        } else {
            Vec::new()
        };
        want.sort();
        want.dedup();
        if want == self.tree.watched {
            return;
        }
        self.tree.watcher = None;
        self.tree.watched = want.clone();
        if want.is_empty() {
            return;
        }
        use notify::Watcher;
        let tx = self.tree.tx.clone();
        let made = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res
                && !matches!(ev.kind, notify::EventKind::Access(_))
                && !ev.paths.is_empty()
            {
                let _ = tx.send(TreeIo::Watch(ev.paths));
            }
        });
        let mut w = match made {
            Ok(w) => w,
            Err(e) => {
                self.set_status(format!("watch_linked: {e}"), StatusKind::Error);
                return;
            }
        };
        for p in &want {
            if let Err(e) = w.watch(Path::new(p), notify::RecursiveMode::Recursive) {
                self.set_status(format!("watch {p}: {e}"), StatusKind::Error);
            }
        }
        self.tree.watcher = Some(w);
    }

    // -- drawing --------------------------------------------------------------

    /// The move picker, centred on the tab.
    pub(crate) fn render_tree_popup(&self, frame: &mut Frame, area: Rect) {
        if let Some(tf) = &self.tree.form {
            tf.form.render(frame, area);
        }
        let Some(p) = &self.tree.picker else { return };
        let name = self
            .collections
            .get(p.col)
            .and_then(|c| c.requests.get(p.req))
            .map(|r| r.name.clone())
            .unwrap_or_default();
        let w = (area.width * 6 / 10).clamp(40, 72).min(area.width);
        let list_h = (p.targets.len() as u16).min(area.height.saturating_sub(4).max(1));
        let h = (list_h + 3).min(area.height);
        let r = Rect {
            x: area.x + (area.width - w) / 2,
            y: area.y + (area.height - h) / 2,
            width: w,
            height: h,
        };
        kludge_tab_api::overlay::clear(frame, r);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" move {name} to "))
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(r);
        frame.render_widget(block, r);
        let start = (p.cursor + 1).saturating_sub(list_h as usize);
        let mut lines: Vec<Line> = p
            .targets
            .iter()
            .enumerate()
            .skip(start)
            .take(list_h as usize)
            .map(|(i, (c, f))| {
                let cname = self.collections.get(*c).map_or("", |c| c.name.as_str());
                let text = if f.is_empty() {
                    format!(" {cname}/")
                } else {
                    format!(" {cname}/{f}/")
                };
                if i == p.cursor {
                    Line::styled(
                        text,
                        Style::default().bg(Color::LightMagenta).fg(Color::Black),
                    )
                } else {
                    Line::raw(text)
                }
            })
            .collect();
        lines.push(Line::from(Span::styled(
            " Enter move   j/k choose   Esc cancel",
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod follow_tests;
#[cfg(test)]
mod tests;

/// `http/ui`: one row per collection (key = its name) for `[http]
/// tree_start = "remember"`.
pub(crate) const TREE_UI: &str = "http/ui";

/// A collection's folds as `remember` stores them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FoldRow {
    pub open: bool,
    pub closed: BTreeSet<String>,
}
