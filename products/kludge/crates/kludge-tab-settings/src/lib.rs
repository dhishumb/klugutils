//! The Settings tab: the config documents (`config`, `keymaps`, `debug`,
//! `rules`, and the overlays stored as `profile:<name>`, shown as
//! `overlay:<name>`) edited in place.
//!
//! Left, a tree of documents; right, the selected one as a **property
//! grid** over a `toml_edit::DocumentMut` (so comments and ordering
//! survive every edit), a **raw** TOML mode in the shared vim `Buffer`,
//! or its **history**. A save goes through `ConfigStore::save` (which
//! keeps the history) and then posts `TabAction::ConfigChanged`, so the
//! shell reloads the shared config and every session's tabs follow.
//!
//! The tab can't depend on `kludge-core`, where the keymap and rules
//! parsers live, so the shell hands it a [`DocSchema`]: the real
//! validator and the built-in default text for each document.
//!
//! The same tab edits the **profiles** (`env.rs`): the `EnvStore`'s
//! `KEY=value` sets (an `[http]` and an `[env]` part each) in the shared
//! `kludge_tab_api::profile_grid`, a raw `.env` buffer, `.env` import /
//! export and history; `s` makes one this session's active profile
//! (`TabAction::SetProfile`).
//!
//! Adding a property, a table, editing a value and naming a profile all
//! use the compact `kludge_tab_api::form` popup (4-5 rows).
//!
//! All store I/O runs on worker threads (`io`) and is merged in
//! `Tab::poll`; `render` drains nothing.

mod env;
pub mod grid;
mod io;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use kludge_buffer::{Buffer, ESC_DIRTY_MSG, EditOutcome, StatusKind};
use kludge_storage::{ConfigStore, EnvStore, EnvVar, HistoryEntry, KvHandle, Section, doc};
pub use kludge_tab_api::Clip;
use kludge_tab_api::{
    ChatContext, Form, FormOutcome, HelpSection, ProfileGrid, SessionCtx, Tab, TabAction,
    profile_grid,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use toml_edit::DocumentMut;

use grid::{Path, Row, RowKind};

/// What the tab needs from the shell about each document's schema. The
/// parsers for `keymaps` and `rules` live in `kludge-core`, which no tab
/// may depend on, so they come in as plain functions.
#[derive(Clone, Copy)]
pub struct DocSchema {
    /// Parse `text` as document `name` with its real deserializer. `Err`
    /// is the message to show; the document must not be saved.
    pub validate: fn(&str, &str) -> Result<(), String>,
    /// The built-in text of a document that has never been saved.
    pub default_text: fn(&str) -> &'static str,
}

/// The system clipboard via `arboard`. Like the editor and Git tabs it
/// runs in the server process, so under the daemon it is the server
/// machine's clipboard.
pub struct SystemClip;

impl Clip for SystemClip {
    fn get(&mut self) -> Result<String, String> {
        arboard::Clipboard::new()
            .and_then(|mut c| c.get_text())
            .map_err(|e| e.to_string())
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        arboard::Clipboard::new()
            .and_then(|mut c| c.set_text(text.to_string()))
            .map_err(|e| e.to_string())
    }
}

/// What applies live after a save of `name`, for the status line.
pub fn live_note(name: &str) -> &'static str {
    match name {
        doc::CONFIG => "live: leader, decorations, git repos, keymap; the rest on next open",
        doc::KEYMAPS => "live: the keymap",
        doc::DEBUG => "live: launch configs",
        doc::RULES => "applies on the next chat turn",
        _ => "live when this overlay is active ([profile] active)",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    Header(&'static str, u16),
    Doc(String),
    Env(String),
}

impl Node {
    fn selectable(&self) -> bool {
        !matches!(self, Node::Header(..))
    }
}

/// How a document is named on screen: the overlays are stored as
/// `profile:<name>` (no data migration) but shown as `overlay:<name>`, so
/// "profile" only ever means a `KEY=value` set.
pub fn display_doc(name: &str) -> String {
    match name.strip_prefix(doc::PROFILE_PREFIX) {
        Some(o) => format!("overlay:{o}"),
        None => name.to_string(),
    }
}

fn build_tree(overlays: &[String], profiles: &[String]) -> Vec<Node> {
    let mut t = vec![Node::Header("Config", 0)];
    t.extend(doc::FIXED.iter().map(|d| Node::Doc(d.to_string())));
    t.push(Node::Header("Overlays", 0));
    t.extend(overlays.iter().map(|p| Node::Doc(doc::profile(p))));
    t.push(Node::Header("Profiles", 0));
    t.extend(profiles.iter().map(|e| Node::Env(e.clone())));
    t
}

/// The open document.
struct Loaded {
    name: String,
    /// The text as stored (or the built-in default when never saved).
    saved: String,
    stored: bool,
    doc: DocumentMut,
    /// The stored text doesn't parse: the grid is empty, raw mode fixes it.
    parse_error: Option<String>,
    rows: Vec<Row>,
    dirty: bool,
}

impl Loaded {
    fn new(name: String, text: String, stored: bool) -> Self {
        let (doc, parse_error) = match text.parse::<DocumentMut>() {
            Ok(d) => (d, None),
            Err(e) => (
                DocumentMut::new(),
                Some(grid::locate_error(&text, &e.to_string())),
            ),
        };
        let rows = grid::rows(&doc);
        Self {
            name,
            saved: text,
            stored,
            doc,
            parse_error,
            rows,
            dirty: false,
        }
    }

    /// The document's current text: the grid's, or the stored text while
    /// it doesn't parse.
    fn text(&self) -> String {
        if self.parse_error.is_some() {
            self.saved.clone()
        } else {
            self.doc.to_string()
        }
    }

    fn rebuild(&mut self) {
        self.rows = grid::rows(&self.doc);
        self.dirty = self.text() != self.saved;
    }
}

/// The config grid's compact forms.
enum FormKind {
    /// `a`: key + TOML value under `table`.
    AddProp { table: Path },
    /// `A`: a table name (`a.b` nests).
    AddTable,
    /// `Enter` on a value: the value's TOML, prefilled.
    Edit { path: Path },
}

enum ConfirmKind {
    Delete(Path),
    /// Leave unsaved edits and open tree node `idx`.
    Discard(usize),
    /// `P`: save this (validated) text as the whole open document.
    ReplaceDoc(String),
    /// `P` on a profile: this `.env` text (markers) becomes its vars.
    ReplaceEnv(String),
}

struct HistRow {
    entry: HistoryEntry,
    add: usize,
    del: usize,
}

enum Mode {
    Grid,
    /// A compact form over the config grid (`a`, `A`, `Enter`).
    Form {
        kind: FormKind,
        form: Form,
    },
    /// `/`: the filter, applied as typed.
    Filter {
        input: String,
    },
    Confirm {
        kind: ConfirmKind,
        msg: String,
    },
    Raw {
        buffer: Box<Buffer>,
    },
    History {
        rows: Vec<HistRow>,
        cursor: usize,
        /// Unified diff current -> the selected version.
        preview: Vec<String>,
    },
    /// The profile as `.env` text (`# [http]` / `# [env]` markers) in the
    /// vim buffer; `masked` are the keys written as `********`.
    EnvRaw {
        buffer: Box<Buffer>,
        masked: HashSet<(Section, String)>,
    },
    /// `c`: pick the profile to copy `vars` into (each into its own part).
    EnvPick {
        vars: Vec<(Section, EnvVar)>,
        names: Vec<String>,
        cursor: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Tree,
    Grid,
}

/// The Settings tab.
pub struct SettingsTab {
    store: ConfigStore,
    env_store: EnvStore,
    /// Where relative `I` / `E` paths resolve: the session's directory.
    cwd: Option<PathBuf>,
    /// Profile names for the tree (from the env store).
    env_names: Vec<String>,
    /// The open profile (instead of a config document), in the shared grid.
    env: Option<ProfileGrid>,
    /// Ask for this profile on the next `poll`.
    want_env: Option<String>,
    /// This session's active profile (`Tab::profile_changed`).
    env_active: String,
    /// `s` was pressed here; the next `profile_changed` reports it.
    set_active_asked: bool,
    /// `kludge_storage::env_generation()` when the open profile was read.
    env_gen: u64,
    schema: DocSchema,
    clip: Box<dyn Clip>,
    tx: Sender<io::Done>,
    rx: Receiver<io::Done>,
    in_flight: usize,
    /// First render seen: the first document has been asked for.
    started: bool,
    /// Ask for this document on the next `poll` (never from `render`).
    want_open: Option<String>,
    /// The document an `Open` is in flight for.
    opening: Option<String>,
    tree: Vec<Node>,
    tree_cursor: usize,
    focus: Focus,
    loaded: Option<Loaded>,
    folded: HashSet<Path>,
    filter: String,
    cursor: usize,
    scroll: usize,
    mode: Mode,
    z_pending: bool,
    status: Option<(String, bool)>,
    pending: Option<TabAction>,
    /// Saved this document and asked the shell to reload; the next
    /// `config_changed` completes the status line.
    awaiting_reload: Option<String>,
    /// How long the last `Open` took in the store (the measurement reads it).
    pub last_open: Option<Duration>,
}

impl SettingsTab {
    /// A Settings tab over the config and env stores in `kv`, using the
    /// system clipboard; relative `.env` paths resolve in `ctx`'s directory.
    pub fn new(kv: KvHandle, schema: DocSchema, ctx: &SessionCtx) -> Self {
        let mut t = Self::with_clip(kv, schema, Box::new(SystemClip));
        t.cwd = Some(ctx.cwd_buf());
        t
    }

    /// [`SettingsTab::new`] with a given clipboard and no session
    /// directory (tests; relative paths are refused).
    pub fn with_clip(kv: KvHandle, schema: DocSchema, clip: Box<dyn Clip>) -> Self {
        let (tx, rx) = channel();
        let env_names: Vec<String> = kludge_storage::DEFAULT_PROFILES
            .iter()
            .map(|s| s.to_string())
            .collect();
        let tree = build_tree(&[], &env_names);
        Self {
            store: ConfigStore::new(kv.clone()),
            env_store: EnvStore::new(kv),
            cwd: None,
            env_names,
            env: None,
            want_env: None,
            set_active_asked: false,
            env_active: kludge_storage::DEFAULT_PROFILES[0].to_string(),
            env_gen: kludge_storage::env_generation(),
            schema,
            clip,
            tx,
            rx,
            in_flight: 0,
            started: false,
            want_open: None,
            opening: None,
            tree_cursor: 1,
            tree,
            focus: Focus::Grid,
            loaded: None,
            folded: HashSet::new(),
            filter: String::new(),
            cursor: 0,
            scroll: 0,
            mode: Mode::Grid,
            z_pending: false,
            status: None,
            pending: None,
            awaiting_reload: None,
            last_open: None,
        }
    }

    /// Swap the clipboard (the shell's tests: never the real one).
    pub fn set_clip(&mut self, clip: Box<dyn Clip>) {
        self.clip = clip;
    }

    /// True while store work is in flight or queued.
    pub fn busy(&self) -> bool {
        self.in_flight > 0 || self.want_open.is_some() || self.want_env.is_some()
    }

    /// The status line's text, if any (tests).
    pub fn status_text(&self) -> Option<&str> {
        self.status.as_ref().map(|(s, _)| s.as_str())
    }

    /// The open document's current text (tests, the measurement).
    pub fn current_text(&self) -> Option<String> {
        self.loaded.as_ref().map(Loaded::text)
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), false));
    }

    fn set_error(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), true));
    }

    fn run(&mut self, job: io::Job) {
        self.in_flight += 1;
        let stores = io::Stores {
            config: self.store.clone(),
            env: self.env_store.clone(),
        };
        io::spawn(&stores, &self.tx, job);
    }

    fn open_doc(&mut self, name: &str) {
        self.env = None;
        self.want_open = Some(name.to_string());
        if let Some(i) = self
            .tree
            .iter()
            .position(|n| *n == Node::Doc(name.to_string()))
        {
            self.tree_cursor = i;
        }
    }

    fn visible(&self) -> Vec<usize> {
        match &self.loaded {
            Some(l) => grid::visible(&l.rows, &self.folded, &self.filter),
            None => Vec::new(),
        }
    }

    fn current_row(&self) -> Option<&Row> {
        let l = self.loaded.as_ref()?;
        let vis = self.visible();
        vis.get(self.cursor).map(|&i| &l.rows[i])
    }

    fn select_path(&mut self, path: &[grid::Seg]) {
        let Some(l) = &self.loaded else { return };
        let vis = grid::visible(&l.rows, &self.folded, &self.filter);
        if let Some(pos) = vis.iter().position(|&i| l.rows[i].path == path) {
            self.cursor = pos;
        }
        self.clamp_cursor();
    }

    fn clamp_cursor(&mut self) {
        let n = self.visible().len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
    }

    fn move_cursor(&mut self, delta: isize) {
        let n = self.visible().len();
        if n == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + delta).clamp(0, n as isize - 1) as usize;
    }

    fn move_tree(&mut self, delta: isize) {
        let mut i = self.tree_cursor as isize;
        loop {
            i += delta;
            if i < 0 || i >= self.tree.len() as isize {
                return;
            }
            if self.tree[i as usize].selectable() {
                self.tree_cursor = i as usize;
                return;
            }
        }
    }

    /// Open tree node `idx`, asking first when that would drop unsaved
    /// grid edits.
    fn open_node(&mut self, idx: usize) {
        let dirty = self.loaded.as_ref().is_some_and(|l| l.dirty)
            || self.env.as_ref().is_some_and(ProfileGrid::dirty);
        let same = matches!(
            (&self.tree.get(idx), &self.loaded),
            (Some(Node::Doc(d)), Some(l)) if *d == l.name
        ) || matches!(
            (&self.tree.get(idx), &self.env),
            (Some(Node::Env(e)), Some(d)) if *e == d.name
        );
        if same {
            self.focus = Focus::Grid;
            return;
        }
        if dirty {
            let name = self
                .loaded
                .as_ref()
                .map(|l| display_doc(&l.name))
                .or_else(|| self.env.as_ref().map(|d| format!("profile {}", d.name)))
                .unwrap_or_default();
            self.mode = Mode::Confirm {
                kind: ConfirmKind::Discard(idx),
                msg: format!("`{name}` has unsaved changes - discard them?"),
            };
            return;
        }
        self.open_node_now(idx);
    }

    fn open_node_now(&mut self, idx: usize) {
        match self.tree.get(idx).cloned() {
            Some(Node::Doc(d)) => {
                self.open_doc(&d);
                self.focus = Focus::Grid;
            }
            Some(Node::Env(e)) => {
                self.tree_cursor = idx;
                self.open_env(&e);
                self.focus = Focus::Grid;
            }
            _ => {}
        }
    }

    fn merge(&mut self, done: io::Done) {
        match done {
            io::Done::Opened {
                doc,
                text,
                profiles,
                took,
            } => {
                self.last_open = Some(took);
                self.rebuild_tree(Some(profiles), None);
                if self.opening.as_deref() == Some(doc.as_str()) {
                    self.opening = None;
                }
                // A profile was picked while this read was in flight.
                if self.env.is_some() || self.want_env.is_some() {
                    return;
                }
                let text = match text {
                    Ok(t) => t,
                    Err(e) => {
                        self.set_error(format!("{doc}: {e}"));
                        return;
                    }
                };
                let same = self.loaded.as_ref().is_some_and(|l| l.name == doc);
                if same && self.loaded.as_ref().is_some_and(|l| l.dirty) {
                    self.set_status(format!(
                        "`{doc}` changed elsewhere; w here would overwrite it"
                    ));
                    return;
                }
                let stored = text.is_some();
                let text = text.unwrap_or_else(|| (self.schema.default_text)(&doc).to_string());
                let keep = same
                    .then(|| self.current_row().map(|r| r.path.clone()))
                    .flatten();
                if !same {
                    self.folded.clear();
                    self.filter.clear();
                    self.cursor = 0;
                    self.scroll = 0;
                }
                let loaded = Loaded::new(doc.clone(), text, stored);
                if let Some(e) = &loaded.parse_error {
                    self.set_error(format!("`{doc}` does not parse ({e}) - R to fix it"));
                }
                self.loaded = Some(loaded);
                match keep {
                    Some(p) => self.select_path(&p),
                    None => self.clamp_cursor(),
                }
            }
            io::Done::Saved { doc, text, result } => match result {
                Ok(()) => {
                    if let Some(l) = self.loaded.as_mut().filter(|l| l.name == doc) {
                        l.saved = text;
                        l.stored = true;
                        l.dirty = l.text() != l.saved;
                    }
                    self.set_status(format!("saved {doc}"));
                    self.awaiting_reload = Some(doc);
                    self.pending = Some(TabAction::ConfigChanged);
                }
                Err(e) => {
                    self.set_error(format!("{doc} not saved: {e}"));
                }
            },
            io::Done::History { doc, result } => match result {
                Ok(entries) => {
                    let current = match &self.loaded {
                        Some(l) if l.name == doc => l.text(),
                        _ => return,
                    };
                    let rows: Vec<HistRow> = entries
                        .into_iter()
                        .map(|entry| {
                            let (add, del) = diff_counts(&current, &entry.text);
                            HistRow { entry, add, del }
                        })
                        .collect();
                    let preview = rows
                        .first()
                        .map(|r| diff_preview(&current, &r.entry.text))
                        .unwrap_or_default();
                    if rows.is_empty() {
                        self.set_status(format!("`{doc}` has no history yet"));
                    }
                    self.mode = Mode::History {
                        rows,
                        cursor: 0,
                        preview,
                    };
                }
                Err(e) => self.set_error(format!("history: {e}")),
            },
            io::Done::Restored { doc, result } => match result {
                Ok(text) => {
                    let keep = self.current_row().map(|r| r.path.clone());
                    self.loaded = Some(Loaded::new(doc.clone(), text, true));
                    if let Some(p) = keep {
                        self.select_path(&p);
                    }
                    self.clamp_cursor();
                    self.mode = Mode::Grid;
                    self.set_status(format!("restored {doc}"));
                    self.awaiting_reload = Some(doc);
                    self.pending = Some(TabAction::ConfigChanged);
                }
                Err(e) => self.set_error(format!("restore failed: {e}")),
            },
            other => self.merge_env(other),
        }
    }

    /// Rebuild the tree with new profile-document and / or env names,
    /// keeping the cursor on the same node.
    fn rebuild_tree(&mut self, profiles: Option<Vec<String>>, envs: Option<Vec<String>>) {
        let chosen = self.tree.get(self.tree_cursor).cloned();
        let profiles = profiles.unwrap_or_else(|| {
            self.tree
                .iter()
                .filter_map(|n| match n {
                    Node::Doc(d) => d.strip_prefix(doc::PROFILE_PREFIX).map(str::to_string),
                    _ => None,
                })
                .collect()
        });
        if let Some(e) = envs {
            self.env_names = e;
        }
        self.tree = build_tree(&profiles, &self.env_names);
        self.tree_cursor = chosen
            .and_then(|n| self.tree.iter().position(|m| *m == n))
            .unwrap_or(1);
    }

    // -- grid actions ---------------------------------------------------

    fn editable(&mut self) -> bool {
        match &self.loaded {
            None => false,
            Some(l) if l.parse_error.is_some() => {
                self.set_error("the document does not parse - R to fix it in raw mode");
                false
            }
            Some(_) => true,
        }
    }

    fn fold(&mut self, how: Option<bool>) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        // On a value, fold its table.
        let target = if row.foldable() {
            row.path.clone()
        } else if row.path.len() > 1 {
            row.path[..row.path.len() - 1].to_vec()
        } else {
            return;
        };
        let close = how.unwrap_or(!self.folded.contains(&target));
        if close {
            self.folded.insert(target.clone());
        } else {
            self.folded.remove(&target);
        }
        self.select_path(&target);
    }

    fn enter_row(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        match row.kind {
            RowKind::Table | RowKind::Tables => self.fold(None),
            RowKind::Value if matches!(row.ty, "arr" | "tbl") => self.open_raw(Some(&row.path)),
            RowKind::Value => {
                if !self.editable() {
                    return;
                }
                let form = Form::new(format!("edit {}", grid::describe(&row.path)), "set")
                    .field("value", &row.value);
                self.mode = Mode::Form {
                    kind: FormKind::Edit { path: row.path },
                    form,
                };
            }
        }
    }

    /// Apply `text` as the new value at `path`.
    fn commit_value(&mut self, path: &[grid::Seg], text: &str) {
        let line = text.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        let (v, note) = grid::parse_value(&line);
        let ty = grid::type_tag(&v);
        let Some(l) = self.loaded.as_mut() else {
            return;
        };
        match grid::set_value(&mut l.doc, path, v) {
            Ok(()) => {
                l.rebuild();
                self.select_path(path);
                let mut msg = format!("{} = {line} ({ty}) | w to save", grid::describe(path));
                if let Some(n) = note {
                    msg = format!("{msg} | {n}");
                }
                self.set_status(msg);
            }
            Err(e) => self.set_error(e),
        }
    }

    fn start_add(&mut self) {
        if !self.editable() {
            return;
        }
        match grid::owning_table(self.current_row()) {
            Some(table) => {
                let title = if table.is_empty() {
                    "add property at the top level".to_string()
                } else {
                    format!("add property under [{}]", grid::describe(&table))
                };
                let form = Form::new(title, "add").field("key", "").field("value", "");
                self.mode = Mode::Form {
                    kind: FormKind::AddProp { table },
                    form,
                }
            }
            None => self.set_error("a: pick one [[entry]] of the group first"),
        }
    }

    fn start_delete(&mut self) {
        if !self.editable() {
            return;
        }
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        let what = match row.kind {
            RowKind::Value => format!("delete `{}`?", grid::describe(&row.path)),
            _ => {
                let n = self
                    .loaded
                    .as_ref()
                    .map(|l| {
                        l.rows
                            .iter()
                            .filter(|r| {
                                r.path.len() > row.path.len() && r.path.starts_with(&row.path)
                            })
                            .count()
                    })
                    .unwrap_or(0);
                format!("delete {} and the {n} row(s) under it?", row.label)
            }
        };
        self.mode = Mode::Confirm {
            kind: ConfirmKind::Delete(row.path),
            msg: what,
        };
    }

    fn yank_row(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        let l = self.loaded.as_ref();
        let (text, what) = match row.kind {
            RowKind::Value => (
                l.and_then(|l| grid::value_at(&l.doc, &row.path))
                    .map(grid::yank_text)
                    .unwrap_or_default(),
                grid::describe(&row.path),
            ),
            // A table: the whole of it, headers and sub-tables, as TOML.
            _ => {
                let t = l
                    .and_then(|l| grid::yank_table(&l.doc, &row.path))
                    .unwrap_or_else(|| row.label.clone());
                let what = format!("{} as TOML ({} lines)", row.label, t.lines().count());
                (t, what)
            }
        };
        match self.clip.set(&text) {
            Ok(()) => self.set_status(format!("yanked {what}")),
            Err(e) => self.set_error(format!("clipboard: {e}")),
        }
    }

    fn paste(&mut self) {
        if !self.editable() {
            return;
        }
        let row = self.current_row().cloned();
        if row.as_ref().is_none_or(|r| r.kind != RowKind::Value) {
            self.paste_fragment(row.map(|r| r.path));
            return;
        }
        let Some(row) = row else { return };
        let text = match self.clip.get() {
            Ok(t) => t,
            Err(e) => {
                self.set_error(format!("clipboard: {e}"));
                return;
            }
        };
        let lines = text.trim().lines().count();
        if lines > 1 {
            self.set_error(format!(
                "the clipboard has {lines} lines - paste blocks in raw mode (R)"
            ));
            return;
        }
        self.commit_value(&row.path, &text);
    }

    /// `p` on a table row (or an empty document): merge the clipboard's
    /// TOML under that table; the grid stays dirty until `w`.
    fn paste_fragment(&mut self, at: Option<Path>) {
        let table = match &at {
            None => Vec::new(),
            Some(p) => {
                let is_group = self
                    .current_row()
                    .is_some_and(|r| r.kind == RowKind::Tables);
                if is_group {
                    self.set_error("p: pick one [[entry]] of the group to paste into");
                    return;
                }
                p.clone()
            }
        };
        let text = match self.clip.get() {
            Ok(t) => t,
            Err(e) => {
                self.set_error(format!("clipboard: {e}"));
                return;
            }
        };
        let Some(l) = self.loaded.as_mut() else {
            return;
        };
        match grid::merge_fragment(&mut l.doc, &table, &text) {
            Ok(c) => {
                l.rebuild();
                self.folded.remove(&table);
                self.select_path(&table);
                let under = if table.is_empty() {
                    "the top level".to_string()
                } else {
                    format!("[{}]", grid::describe(&table))
                };
                self.set_status(format!(
                    "pasted: {} keys ({} replaced) under {under} | w to save",
                    c.keys, c.replaced
                ));
            }
            Err(e) => self.set_error(format!("p: not pasted: {e}")),
        }
    }

    /// `P`: the clipboard as the whole document, validated with its real
    /// parser first; confirmed with the line delta, then saved (history
    /// kept by the store).
    fn start_replace_doc(&mut self) {
        let Some(l) = &self.loaded else { return };
        let (name, current, dirty) = (l.name.clone(), l.text(), l.dirty);
        let text = match self.clip.get() {
            Ok(t) => t,
            Err(e) => {
                self.set_error(format!("clipboard: {e}"));
                return;
            }
        };
        if let Err(e) = (self.schema.validate)(&name, &text) {
            self.set_error(format!(
                "P: not replaced: {}",
                grid::locate_error(&text, &e)
            ));
            return;
        }
        if text == current {
            self.set_status(format!(
                "P: the clipboard is `{}` already",
                display_doc(&name)
            ));
            return;
        }
        let (add, del) = diff_counts(&current, &text);
        let msg = format!(
            "replace `{}` with the clipboard ({} lines: +{add} -{del})?{} y/n",
            display_doc(&name),
            text.lines().count(),
            if dirty {
                " Unsaved grid edits are dropped."
            } else {
                ""
            }
        );
        self.mode = Mode::Confirm {
            kind: ConfirmKind::ReplaceDoc(text),
            msg,
        };
    }

    /// Show `text` (already validated and sent to the store) as the open
    /// document; `Saved` settles `dirty`.
    fn show_saving(&mut self, name: String, text: String) {
        let stored = self.loaded.as_ref().is_some_and(|l| l.stored);
        let saved = self
            .loaded
            .as_ref()
            .map(|l| l.saved.clone())
            .unwrap_or_default();
        let keep = self.current_row().map(|r| r.path.clone());
        let mut l = Loaded::new(name, text, stored);
        l.saved = saved;
        l.dirty = l.text() != l.saved;
        self.loaded = Some(l);
        if let Some(p) = keep {
            self.select_path(&p);
        }
        self.clamp_cursor();
    }

    fn yank_doc(&mut self) {
        let Some(l) = &self.loaded else { return };
        let (name, text) = (l.name.clone(), l.text());
        match self.clip.set(&text) {
            Ok(()) => self.set_status(format!("yanked `{name}` ({} lines)", text.lines().count())),
            Err(e) => self.set_error(format!("clipboard: {e}")),
        }
    }

    fn save(&mut self) {
        let Some(l) = &self.loaded else { return };
        if !l.dirty {
            self.set_status(format!("`{}`: no changes to save", l.name));
            return;
        }
        let (name, text) = (l.name.clone(), l.text());
        self.save_text(&name, text);
    }

    /// Validate with the document's real parser; save when it passes.
    /// Returns the error shown, if any.
    fn save_text(&mut self, name: &str, text: String) -> Option<String> {
        if let Err(e) = (self.schema.validate)(name, &text) {
            let msg = format!("not saved: {}", grid::locate_error(&text, &e));
            self.set_error(msg.clone());
            return Some(msg);
        }
        self.set_status(format!("saving {name}..."));
        self.run(io::Job::Save {
            doc: name.to_string(),
            text,
        });
        None
    }

    fn open_raw(&mut self, at: Option<&[grid::Seg]>) {
        let Some(l) = &self.loaded else { return };
        let text = l.text();
        let line = at.and_then(|p| grid::line_of(&text, p)).unwrap_or(1);
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{}.toml]", l.name.replace(':', "-")),
            text,
        ));
        buffer.syntax_ext = Some("toml".into());
        buffer.jump_to(line.saturating_sub(1), 0);
        self.mode = Mode::Raw { buffer };
    }

    /// The text the history diff compares against: the document, or the
    /// open profile as `.env` text with every secret masked.
    fn history_current(&self) -> String {
        match &self.env {
            Some(d) => d.work.masked_dotenv(&HashSet::new()).0,
            None => self.current_text().unwrap_or_default(),
        }
    }

    fn open_history(&mut self) {
        let Some(l) = &self.loaded else { return };
        let name = l.name.clone();
        self.run(io::Job::History { doc: name });
    }

    // -- key handling per mode --------------------------------------------

    fn grid_key(&mut self, key: KeyEvent) {
        if std::mem::take(&mut self.z_pending) {
            match key.code {
                KeyCode::Char('c') => self.fold(Some(true)),
                KeyCode::Char('o') => self.fold(Some(false)),
                KeyCode::Char('a') => self.fold(None),
                _ => {}
            }
            return;
        }
        let tree = self.focus == Focus::Tree;
        if self.env.is_some() {
            match key.code {
                KeyCode::Char('j') | KeyCode::Down if tree => self.move_tree(1),
                KeyCode::Char('k') | KeyCode::Up if tree => self.move_tree(-1),
                KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter if tree => {
                    self.open_node(self.tree_cursor)
                }
                _ => self.env_key(key, tree),
            }
            return;
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down if tree => self.move_tree(1),
            KeyCode::Char('k') | KeyCode::Up if tree => self.move_tree(-1),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter if tree => {
                self.open_node(self.tree_cursor)
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.move_cursor(isize::MAX / 2),
            KeyCode::PageDown => self.move_cursor(10),
            KeyCode::PageUp => self.move_cursor(-10),
            KeyCode::Char('h') | KeyCode::Left => self.focus = Focus::Tree,
            KeyCode::Char('l') | KeyCode::Right => {}
            KeyCode::Enter => self.enter_row(),
            KeyCode::Char('z') => self.z_pending = true,
            KeyCode::Char('a') => self.start_add(),
            KeyCode::Char('A') => {
                if self.editable() {
                    let form = Form::new("add table (a.b for nested)", "add").field("table", "");
                    self.mode = Mode::Form {
                        kind: FormKind::AddTable,
                        form,
                    };
                }
            }
            KeyCode::Char('d') => self.start_delete(),
            KeyCode::Char('y') => self.yank_row(),
            KeyCode::Char('p') => self.paste(),
            _ => {}
        }
        // Document-level keys work from the tree too.
        match key.code {
            KeyCode::Char('Y') => self.yank_doc(),
            KeyCode::Char('P') => self.start_replace_doc(),
            KeyCode::Char('R') => {
                let at = self.current_row().map(|r| r.path.clone());
                self.open_raw(at.as_deref());
            }
            KeyCode::Char('u') => self.open_history(),
            KeyCode::Char('w') => self.save(),
            KeyCode::Char('/') => {
                self.mode = Mode::Filter {
                    input: self.filter.clone(),
                }
            }
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.clamp_cursor();
            }
            _ => {}
        }
    }

    fn form_key(&mut self, kind: FormKind, mut form: Form, key: KeyEvent) {
        match form.handle_key(&key) {
            FormOutcome::Cancel => self.set_status("cancelled"),
            FormOutcome::Continue => self.mode = Mode::Form { kind, form },
            FormOutcome::Submit => self.submit_form(kind, form),
        }
    }

    /// Apply a submitted form. A refused input keeps the form open with
    /// the reason in the status line.
    fn submit_form(&mut self, kind: FormKind, form: Form) {
        match kind {
            FormKind::Edit { path } => {
                let text = form.value(0).to_string();
                self.commit_value(&path, &text);
            }
            FormKind::AddProp { table } => {
                let key = form.value(0).trim().to_string();
                if key.is_empty() {
                    self.set_error("a key first");
                    self.mode = Mode::Form {
                        kind: FormKind::AddProp { table },
                        form,
                    };
                    return;
                }
                let (v, note) = grid::parse_value(form.value(1));
                let ty = grid::type_tag(&v);
                let Some(l) = self.loaded.as_mut() else {
                    return;
                };
                match grid::insert_value(&mut l.doc, &table, &key, v) {
                    Ok(path) => {
                        l.rebuild();
                        self.folded.remove(&table);
                        self.select_path(&path);
                        let mut msg = format!("added {} ({ty}) | w to save", grid::describe(&path));
                        if let Some(n) = note {
                            msg = format!("{msg} | {n}");
                        }
                        self.set_status(msg);
                    }
                    Err(e) => {
                        self.set_error(e);
                        self.mode = Mode::Form {
                            kind: FormKind::AddProp { table },
                            form,
                        };
                    }
                }
            }
            FormKind::AddTable => {
                let Some(l) = self.loaded.as_mut() else {
                    return;
                };
                match grid::insert_table(&mut l.doc, form.value(0)) {
                    Ok(path) => {
                        l.rebuild();
                        self.select_path(&path);
                        self.set_status(format!("added [{}] | w to save", grid::header(&path)));
                    }
                    Err(e) => {
                        self.set_error(e);
                        self.mode = Mode::Form {
                            kind: FormKind::AddTable,
                            form,
                        };
                    }
                }
            }
        }
    }

    fn filter_key(&mut self, mut input: String, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filter.clear();
                self.clamp_cursor();
            }
            KeyCode::Enter => {
                self.filter = input.trim().to_string();
                self.clamp_cursor();
            }
            KeyCode::Backspace => {
                input.pop();
                self.keep_filter(input);
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                input.push(c);
                self.keep_filter(input);
            }
            _ => self.keep_filter(input),
        }
    }

    fn keep_filter(&mut self, input: String) {
        self.filter = input.clone();
        self.cursor = 0;
        self.mode = Mode::Filter { input };
    }

    fn confirm_key(&mut self, kind: ConfirmKind, key: KeyEvent) {
        if key.code != KeyCode::Char('y') {
            self.set_status("cancelled");
            return;
        }
        match kind {
            ConfirmKind::Delete(path) => {
                let Some(l) = self.loaded.as_mut() else {
                    return;
                };
                match grid::remove(&mut l.doc, &path) {
                    Ok(()) => {
                        l.rebuild();
                        self.folded.retain(|f| !f.starts_with(&path));
                        self.clamp_cursor();
                        self.set_status(format!("deleted {} | w to save", grid::describe(&path)));
                    }
                    Err(e) => self.set_error(e),
                }
            }
            ConfirmKind::ReplaceDoc(text) => {
                let Some(name) = self.loaded.as_ref().map(|l| l.name.clone()) else {
                    return;
                };
                if self.save_text(&name, text.clone()).is_none() {
                    self.show_saving(name, text);
                }
            }
            ConfirmKind::ReplaceEnv(text) => self.env_replace(text),
            ConfirmKind::Discard(idx) => {
                if let Some(l) = self.loaded.as_mut() {
                    l.doc = l.saved.parse().unwrap_or_default();
                    l.rebuild();
                }
                if let Some(d) = self.env.as_mut() {
                    d.work = d.saved.clone();
                }
                self.open_node_now(idx);
            }
        }
    }

    fn raw_key(&mut self, mut buffer: Box<Buffer>, event: &Event) {
        if let Event::Key(key) = event {
            // `:w` is ours: validate with the real parser, then save.
            if key.code == KeyCode::Enter {
                let cmd = buffer.command.as_deref().map(str::trim);
                let close = match cmd {
                    Some(":w") | Some(":write") => Some(false),
                    Some(":wq") | Some(":x") => Some(true),
                    _ => None,
                };
                if let Some(close) = close {
                    buffer.command = None;
                    self.raw_save(buffer, close);
                    return;
                }
            }
            // `q` leaves raw mode the way a clean `Esc` does.
            if key.code == KeyCode::Char('q')
                && key.modifiers == KeyModifiers::NONE
                && buffer.is_normal_mode()
                && !buffer.has_pending_input()
            {
                if buffer.has_unsaved_changes() {
                    buffer.status = Some((ESC_DIRTY_MSG.into(), StatusKind::Error));
                    self.mode = Mode::Raw { buffer };
                }
                return;
            }
        }
        match buffer.handle_event_closing_on_esc(event) {
            EditOutcome::Quit { force: true } => self.set_status("raw edits discarded"),
            // A clean `:q` / `Esc`, or `ZZ`: save only if the text moved.
            EditOutcome::Quit { force: false } => {
                let changed = self
                    .loaded
                    .as_ref()
                    .is_some_and(|l| buffer.text() != l.text());
                if changed {
                    self.raw_save(buffer, true);
                }
            }
            _ => self.mode = Mode::Raw { buffer },
        }
    }

    /// `:w` / `:wq` in raw mode. A rejected document keeps the buffer
    /// open (dirty) with `line N: <error>` and saves nothing.
    fn raw_save(&mut self, mut buffer: Box<Buffer>, close: bool) {
        let Some(name) = self.loaded.as_ref().map(|l| l.name.clone()) else {
            return;
        };
        let text = buffer.text();
        let unchanged = self
            .loaded
            .as_ref()
            .is_some_and(|l| !l.dirty && l.saved == text);
        if unchanged {
            buffer.dirty = false;
            self.set_status(format!("`{name}`: no changes to save"));
            if !close {
                buffer.set_status_info("no changes");
                self.mode = Mode::Raw { buffer };
            }
            return;
        }
        if let Some(err) = self.save_text(&name, text.clone()) {
            buffer.dirty = true;
            buffer.status = Some((err, StatusKind::Error));
            self.mode = Mode::Raw { buffer };
            return;
        }
        // Accepted: the grid shows the new text now; the row is written
        // on the worker and `Saved` settles `dirty`.
        self.show_saving(name.clone(), text.clone());
        if !close {
            buffer.original_text = text;
            buffer.dirty = false;
            buffer.set_status_info(&format!("saved {name}"));
            self.mode = Mode::Raw { buffer };
        }
    }

    fn history_key(
        &mut self,
        mut rows: Vec<HistRow>,
        mut cursor: usize,
        preview: Vec<String>,
        key: KeyEvent,
    ) {
        let current = self.history_current();
        let moved = |c: usize, rows: &Vec<HistRow>| {
            rows.get(c)
                .map(|r| diff_preview(&current, &r.entry.text))
                .unwrap_or_default()
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {}
            KeyCode::Char('j') | KeyCode::Down => {
                cursor = (cursor + 1).min(rows.len().saturating_sub(1));
                let preview = moved(cursor, &rows);
                self.mode = Mode::History {
                    rows,
                    cursor,
                    preview,
                };
            }
            KeyCode::Char('k') | KeyCode::Up => {
                cursor = cursor.saturating_sub(1);
                let preview = moved(cursor, &rows);
                self.mode = Mode::History {
                    rows,
                    cursor,
                    preview,
                };
            }
            KeyCode::Enter if cursor < rows.len() && self.env.is_some() => {
                let entry = rows.swap_remove(cursor).entry;
                self.env_restore(entry.id);
            }
            KeyCode::Enter if cursor < rows.len() => {
                let dirty = self.loaded.as_ref().is_some_and(|l| l.dirty);
                let Some(name) = self.loaded.as_ref().map(|l| l.name.clone()) else {
                    return;
                };
                let entry = rows.swap_remove(cursor).entry;
                if dirty {
                    self.set_error("unsaved grid edits - w to save them first");
                } else if let Err(e) = (self.schema.validate)(&name, &entry.text) {
                    self.set_error(format!(
                        "that version no longer validates: {}",
                        grid::locate_error(&entry.text, &e)
                    ));
                } else {
                    self.set_status(format!("restoring {name}..."));
                    self.run(io::Job::Restore {
                        doc: name,
                        id: entry.id,
                    });
                }
            }
            _ => {
                self.mode = Mode::History {
                    rows,
                    cursor,
                    preview,
                }
            }
        }
    }

    // -- rendering --------------------------------------------------------

    fn render_tree(&self, frame: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Tree && matches!(self.mode, Mode::Grid);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Settings ")
            .border_style(Style::default().fg(if focused {
                Color::Cyan
            } else {
                Color::DarkGray
            }));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let open = self.loaded.as_ref().map(|l| l.name.as_str());
        let lines: Vec<Line> = self
            .tree
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let (text, mut style) = match n {
                    Node::Header(h, indent) => (
                        format!("{:w$}{h}", "", w = *indent as usize),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Node::Doc(d) => (format!("  {}", display_doc(d)), Style::default()),
                    Node::Env(e) if *e == self.env_active => {
                        (format!("  {e} *"), Style::default().fg(Color::LightYellow))
                    }
                    Node::Env(e) => (format!("  {e}"), Style::default()),
                };
                let is_open = matches!(n, Node::Doc(d) if Some(d.as_str()) == open)
                    || matches!(n, Node::Env(e) if self.env.as_ref().is_some_and(|d| d.name == *e));
                if is_open {
                    style = style.fg(Color::Cyan).add_modifier(Modifier::BOLD);
                }
                if i == self.tree_cursor && focused {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                Line::styled(text, style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_grid(&mut self, frame: &mut Frame, area: Rect) {
        if self.env.is_some() {
            self.render_env_grid(frame, area);
            return;
        }
        let focused = self.focus == Focus::Grid;
        let mut title = String::from(" ");
        if let Some(l) = &self.loaded {
            title.push_str(&display_doc(&l.name));
            if l.dirty {
                title.push_str(" [+]");
            }
            if !l.stored {
                title.push_str(" (built-in default)");
            }
        } else {
            title.push_str("loading");
        }
        if !self.filter.is_empty() {
            title.push_str(&format!(" | filter: {}", self.filter));
        }
        title.push(' ');
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(if focused {
                Color::Cyan
            } else {
                Color::DarkGray
            }));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let Some(l) = &self.loaded else {
            frame.render_widget(Paragraph::new("loading..."), inner);
            return;
        };
        if let Some(e) = &l.parse_error {
            let p = Paragraph::new(vec![
                Line::styled(
                    "The stored document does not parse:",
                    Style::default().fg(Color::Red),
                ),
                Line::from(e.clone()),
                Line::from(""),
                Line::from("R opens it in raw mode to fix it; u lists earlier versions."),
            ])
            .wrap(Wrap { trim: false });
            frame.render_widget(p, inner);
            return;
        }
        let vis = grid::visible(&l.rows, &self.folded, &self.filter);
        if vis.is_empty() {
            let msg = if self.filter.is_empty() {
                "(empty document) | a add a property, A add a table, R raw mode"
            } else {
                "(no row matches the filter) | Esc clears it"
            };
            frame.render_widget(Paragraph::new(msg), inner);
            return;
        }
        let h = inner.height as usize;
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if h > 0 && self.cursor >= self.scroll + h {
            self.scroll = self.cursor + 1 - h;
        }
        let w = inner.width as usize;
        let key_w = vis
            .iter()
            .map(|&i| {
                let r = &l.rows[i];
                r.depth * 2 + 2 + r.label.chars().count()
            })
            .max()
            .unwrap_or(0)
            .min(w * 45 / 100)
            .max(8);
        let lines: Vec<Line> = vis
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(h)
            .map(|(pos, &i)| {
                let r = &l.rows[i];
                let mut line = row_line(r, key_w, w, self.folded.contains(&r.path));
                if pos == self.cursor && focused {
                    line = line.style(Style::default().add_modifier(Modifier::REVERSED));
                }
                line
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_history(
        &self,
        frame: &mut Frame,
        area: Rect,
        rows: &[HistRow],
        cursor: usize,
        preview: &[String],
    ) {
        let name = match (&self.loaded, &self.env) {
            (Some(l), _) => display_doc(&l.name),
            (None, Some(d)) => format!("profile {}", d.name),
            _ => String::new(),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" history: {name} | Enter restore, Esc back "))
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if rows.is_empty() {
            frame.render_widget(Paragraph::new("no earlier versions yet"), inner);
            return;
        }
        let list_h = (rows.len() as u16 + 1).min(inner.height / 2).max(3);
        let [list, diff] =
            Layout::vertical([Constraint::Length(list_h), Constraint::Fill(1)]).areas(inner);
        let now = now_ms();
        let start = cursor.saturating_sub(list.height.saturating_sub(1) as usize);
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .skip(start)
            .take(list.height as usize)
            .map(|(i, r)| {
                let text = format!(
                    "{}  {:>8}  +{} -{}  ({} lines)",
                    format_utc(r.entry.saved_ms),
                    ago(now, r.entry.saved_ms),
                    r.add,
                    r.del,
                    r.entry.text.lines().count()
                );
                let style = if i == cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::styled(text, style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), list);
        let diff_lines: Vec<Line> = preview
            .iter()
            .take(diff.height as usize)
            .map(|l| {
                let style = if l.starts_with('+') {
                    Style::default().fg(Color::Green)
                } else if l.starts_with('-') {
                    Style::default().fg(Color::Red)
                } else if l.starts_with("@@") {
                    Style::default().fg(Color::Cyan)
                } else {
                    Style::default().fg(Color::DarkGray)
                };
                Line::styled(l.clone(), style)
            })
            .collect();
        let dblock = Block::default()
            .borders(Borders::TOP)
            .title(" restoring would change (current -> version) ")
            .border_style(Style::default().fg(Color::DarkGray));
        let dinner = dblock.inner(diff);
        frame.render_widget(dblock, diff);
        frame.render_widget(Paragraph::new(diff_lines), dinner);
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        let (text, style) = match &self.status {
            Some((s, true)) => (s.clone(), Style::default().fg(Color::Red)),
            Some((s, false)) => (s.clone(), Style::default().fg(Color::Green)),
            None => (
                match self.mode {
                    Mode::Raw { .. } => ":w validate + save | :wq save + back | :q / q / Esc back",
                    Mode::EnvRaw { .. } => ":w parse + save (******** keeps a secret) | :wq save + back | :q / q / Esc back",
                    Mode::History { .. } => "j/k move | Enter restore | Esc back",
                    Mode::EnvPick { .. } => "j/k move | Enter copy there | Esc cancel",
                    _ if self.env.is_some() => "a add | Enter edit | d del | y/p | Y/P all | V range | S secret | v reveal | c copy | s use | I/E .env | R raw | u history | w save",
                    _ => "Enter edit | a/A add | d del | y/p yank/paste | Y/P document | w save | R raw | u history | / filter | ? help",
                }
                .to_string(),
                Style::default().fg(Color::DarkGray),
            ),
        };
        frame.render_widget(Paragraph::new(Line::styled(text, style)), area);
    }
}

impl SettingsTab {
    /// The focused state's "Here" table and its title.
    fn here(&self) -> (&'static str, Vec<kludge_tab_api::HereKey>) {
        let fixed = |t: &'static str, r: &[kludge_tab_api::HereKey]| (t, r.to_vec());
        match &self.mode {
            Mode::Form { .. } => return fixed("Here: form", SETTINGS_FORM_HERE),
            Mode::Filter { .. } => return fixed("Here: filter", SETTINGS_FILTER_HERE),
            Mode::Confirm { .. } => {
                return fixed("Here: confirm", SETTINGS_CONFIRM_HERE);
            }
            Mode::Raw { .. } => return fixed("Here: raw TOML", SETTINGS_RAW_HERE),
            Mode::EnvRaw { .. } => return fixed("Here: raw .env", SETTINGS_RAW_HERE),
            Mode::History { .. } => {
                return fixed("Here: history", SETTINGS_HISTORY_HERE);
            }
            Mode::EnvPick { .. } => {
                return fixed("Here: copy to profile", SETTINGS_PICK_HERE);
            }
            Mode::Grid => {}
        }
        if self.focus == Focus::Tree {
            return fixed("Here: tree", SETTINGS_TREE_HERE);
        }
        if self.env.is_some() {
            let mut rows = profile_grid::HERE.to_vec();
            rows.extend_from_slice(SETTINGS_PROFILE_HERE);
            return ("Here: profile", rows);
        }
        fixed("Here: config grid", SETTINGS_GRID_HERE)
    }
}

/// The Settings tab's "Here" keys per state: `(key, short, full)`.
const SETTINGS_TREE_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Config documents, overlays, profiles"),
    (
        "l / Enter",
        "open",
        "Open the document or profile in the grid",
    ),
    (
        "s",
        "use profile",
        "With a profile open: make it this session's (profile:<name>)",
    ),
    ("w", "save", "Save the open document / profile"),
    (
        "R / u",
        "raw / history",
        "Raw text / saved versions of the open one",
    ),
    ("/", "filter", "Filter the open document's keys and values"),
];

const SETTINGS_GRID_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Rows of the document"),
    ("h", "tree", "Back to the tree"),
    (
        "Enter",
        "edit / fold",
        "Edit the value in a form; on a table, fold",
    ),
    ("a / A", "add", "Add a property under the table / a table"),
    ("d", "delete", "Delete the row (y confirms)"),
    (
        "y / p",
        "yank / paste",
        "Yank the value (a table as TOML) / paste into it",
    ),
    (
        "Y / P",
        "whole doc",
        "Yank the whole document / replace it from the clipboard",
    ),
    ("/", "filter", "Filter keys and values"),
    (
        "w",
        "save",
        "Validate, save (history kept), reload every session",
    ),
    ("R", "raw", "Raw TOML at this row"),
    ("u", "history", "The document's saved versions"),
    ("zc / zo", "fold", "Close / open the table"),
];

const SETTINGS_PROFILE_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "s",
        "use profile",
        "Make this profile this session's (profile:<name> in the tab bar)",
    ),
    ("w", "save", "Save the profile (history kept)"),
    ("R", "raw", "Raw .env text (# [http] / # [env] markers)"),
    ("u", "history", "The profile's saved versions"),
    ("c", "copy", "Copy the var or range to another profile"),
    (
        "Y / P",
        "whole profile",
        "Yank it as .env text / replace it from the clipboard",
    ),
    ("h", "tree", "Back to the tree"),
];

const SETTINGS_FORM_HERE: &[kludge_tab_api::HereKey] = &[
    ("type", "edit", "The field's text"),
    ("Tab / S-Tab", "next field", "Move between the fields"),
    ("Enter", "submit", "Apply it"),
    ("Esc", "cancel", "Leave the document as it was"),
];

const SETTINGS_FILTER_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "filter",
        "Keys and values that match (applied as typed)",
    ),
    ("Enter", "keep", "Keep the filter"),
    ("Esc", "clear", "Clear it"),
];

const SETTINGS_CONFIRM_HERE: &[kludge_tab_api::HereKey] = &[
    ("y", "confirm", "Do it"),
    ("n / Esc", "cancel", "Nothing changes"),
];

const SETTINGS_RAW_HERE: &[kludge_tab_api::HereKey] = &[
    ("vim keys", "edit", "The shared vim buffer"),
    (
        ":w",
        "save",
        "Validate and save; line N: <error> keeps it unsaved",
    ),
    (":wq", "save + back", "Save and back to the grid"),
    (":q / Esc", "back", "Back to the grid when clean"),
    (":q!", "discard", "Back, dropping the edits"),
];

const SETTINGS_HISTORY_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "j / k",
        "move",
        "Versions; the diff shows what restoring would change",
    ),
    (
        "Enter",
        "restore",
        "Restore the version (itself a save with history)",
    ),
    ("Esc / q", "back", "Back to the grid"),
];

const SETTINGS_PICK_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "The profile to copy into"),
    ("Enter", "copy", "Copy the vars into its same parts"),
    ("Esc", "cancel", "Nothing copied"),
];

fn type_color(ty: &str) -> Color {
    match ty {
        "str" => Color::Green,
        "int" | "float" => Color::Magenta,
        "bool" => Color::Cyan,
        "date" => Color::Blue,
        _ => Color::Reset,
    }
}

fn clip_to(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else if n <= 3 {
        s.chars().take(n).collect()
    } else {
        let mut out: String = s.chars().take(n - 3).collect();
        out.push_str("...");
        out
    }
}

/// One grid row: indent, fold marker, key, ` = `, value, type tag.
fn row_line(r: &Row, key_w: usize, width: usize, folded: bool) -> Line<'static> {
    let indent = " ".repeat(r.depth * 2);
    let ty_w = 6;
    match r.kind {
        RowKind::Table | RowKind::Tables => {
            let marker = if folded { "+ " } else { "- " };
            let label = clip_to(
                &format!("{indent}{marker}{}", r.label),
                width.saturating_sub(ty_w),
            );
            let pad = width.saturating_sub(label.chars().count() + ty_w);
            let mut spans = vec![Span::styled(
                label,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )];
            if r.kind == RowKind::Tables {
                spans.push(Span::styled(
                    format!("  {}", r.value),
                    Style::default().fg(Color::DarkGray),
                ));
            } else {
                spans.push(Span::raw(" ".repeat(pad)));
                spans.push(Span::styled(
                    format!("{:>w$}", r.ty, w = ty_w),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            Line::from(spans)
        }
        RowKind::Value => {
            let key = clip_to(&format!("{indent}  {}", r.label), key_w);
            let key_pad = key_w.saturating_sub(key.chars().count());
            let val_w = width.saturating_sub(key_w + 3 + ty_w);
            let val = clip_to(&r.value, val_w);
            let val_pad = val_w.saturating_sub(val.chars().count());
            Line::from(vec![
                Span::raw(format!("{key}{}", " ".repeat(key_pad))),
                Span::styled(" = ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!("{val}{}", " ".repeat(val_pad)),
                    Style::default().fg(type_color(r.ty)),
                ),
                Span::styled(
                    format!("{:>w$}", r.ty, w = ty_w),
                    Style::default().fg(Color::DarkGray),
                ),
            ])
        }
    }
}

fn popup(area: Rect, width_pct: u16, height: u16) -> Rect {
    let w = (area.width * width_pct / 100).max(20).min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 3,
        width: w,
        height: h,
    }
}

/// `(+added, -removed)` lines going from `from` to `to`.
pub fn diff_counts(from: &str, to: &str) -> (usize, usize) {
    let d = similar::TextDiff::from_lines(from, to);
    let (mut add, mut del) = (0, 0);
    for c in d.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => add += 1,
            similar::ChangeTag::Delete => del += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (add, del)
}

fn diff_preview(from: &str, to: &str) -> Vec<String> {
    let d = similar::TextDiff::from_lines(from, to);
    d.unified_diff()
        .context_radius(2)
        .to_string()
        .lines()
        .filter(|l| !l.starts_with("---") && !l.starts_with("+++"))
        .map(str::to_string)
        .collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `YYYY-MM-DD HH:MM` (UTC; no tz database) for unix ms.
fn format_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (h, m) = (rem / 3600, (rem % 3600) / 60);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02} UTC")
}

fn ago(now: u64, ms: u64) -> String {
    let s = now.saturating_sub(ms) / 1000;
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86_400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

impl Tab for SettingsTab {
    fn name(&self) -> &str {
        "Settings"
    }

    /// Start store work asked for since the last loop and merge results.
    fn poll(&mut self) -> bool {
        let mut changed = false;
        // `poll` runs from the first loop after the tab is built (on
        // its first visit), before its first draw: the earliest moment
        // to ask.
        if !self.started {
            self.started = true;
            self.open_doc(doc::CONFIG);
        }
        if let Some(d) = self.want_open.take() {
            self.opening = Some(d.clone());
            self.run(io::Job::Open { doc: d });
            changed = true;
        }
        if let Some(name) = self.want_env.take() {
            self.env_gen = kludge_storage::env_generation();
            self.run(io::Job::EnvOpen { name });
            changed = true;
        }
        while let Ok(done) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            self.merge(done);
            changed = true;
        }
        // A profile written elsewhere (another session, the HTTP tab, a
        // CLI import through the server): follow it while clean.
        self.env_follow_store();
        changed || self.in_flight > 0
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        if !self.started {
            // First sight of the tab: ask for `config`. `poll` starts it.
            self.started = true;
            self.open_doc(doc::CONFIG);
        }
        let [body, status] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
        let tree_w = 24.min(body.width / 3);
        let [tree, right] =
            Layout::horizontal([Constraint::Length(tree_w), Constraint::Fill(1)]).areas(body);
        self.render_tree(frame, tree);
        let mode = std::mem::replace(&mut self.mode, Mode::Grid);
        match &mode {
            Mode::Raw { .. } | Mode::EnvRaw { .. } | Mode::History { .. } => {}
            _ => self.render_grid(frame, right),
        }
        let mode = match mode {
            Mode::Raw { mut buffer } => {
                buffer.render_with_focus(frame, right, true);
                Mode::Raw { buffer }
            }
            Mode::EnvRaw { mut buffer, masked } => {
                buffer.render_with_focus(frame, right, true);
                Mode::EnvRaw { buffer, masked }
            }
            Mode::EnvPick {
                vars,
                names,
                cursor,
            } => {
                self.render_env_pick(frame, right, &vars, &names, cursor);
                Mode::EnvPick {
                    vars,
                    names,
                    cursor,
                }
            }
            Mode::History {
                rows,
                cursor,
                preview,
            } => {
                self.render_history(frame, right, &rows, cursor, &preview);
                Mode::History {
                    rows,
                    cursor,
                    preview,
                }
            }
            Mode::Form { kind, form } => {
                form.render(frame, right);
                Mode::Form { kind, form }
            }
            Mode::Filter { input } => {
                let r = popup(right, 70, 3);
                kludge_tab_api::overlay::clear(frame, r);
                let block = Block::default()
                    .borders(Borders::ALL)
                    .title(" filter keys and values | Enter keep, Esc clear ")
                    .border_style(Style::default().fg(Color::Cyan));
                let inner = block.inner(r);
                frame.render_widget(block, r);
                frame.render_widget(Paragraph::new(input.as_str()), inner);
                kludge_tab_api::place_cursor_at_col(
                    frame,
                    inner,
                    Span::raw(input.as_str()).width(),
                );
                Mode::Filter { input }
            }
            Mode::Confirm { kind, msg } => {
                profile_grid::render_confirm(frame, right, &msg);
                Mode::Confirm { kind, msg }
            }
            Mode::Grid => {
                // The profile grid's own popups (add / edit forms,
                // confirms) draw over the right pane.
                if let Some(g) = &self.env {
                    g.render_popup(frame, right);
                }
                Mode::Grid
            }
        };
        self.mode = mode;
        self.render_status(frame, status);
    }

    fn handle_event(&mut self, event: &Event) {
        let key = match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => *k,
            Event::Paste(text) => {
                match &mut self.mode {
                    Mode::Filter { input } => {
                        input.push_str(&kludge_tab_api::paste_line(text));
                        self.filter = input.clone();
                    }
                    Mode::Form { form, .. } => form.paste(text),
                    Mode::Raw { buffer, .. } | Mode::EnvRaw { buffer, .. } => {
                        buffer.handle_event(event);
                    }
                    // The env grid: its open form, or (grid side
                    // focused) `KEY=value` lines merged like `p`.
                    Mode::Grid => {
                        let tree = self.focus == Focus::Tree;
                        if let Some(g) = self.env.as_mut()
                            && (g.has_popup() || !tree)
                        {
                            g.handle_paste(text);
                            self.take_grid_note();
                        }
                    }
                    _ => {}
                }
                return;
            }
            _ => return,
        };
        // A new key replaces the last message, as vim's command line does.
        if !matches!(self.mode, Mode::Raw { .. } | Mode::EnvRaw { .. }) {
            self.status = None;
        }
        match std::mem::replace(&mut self.mode, Mode::Grid) {
            Mode::Grid => self.grid_key(key),
            Mode::Form { kind, form } => self.form_key(kind, form, key),
            Mode::Filter { input } => self.filter_key(input, key),
            Mode::Confirm { kind, .. } => self.confirm_key(kind, key),
            Mode::Raw { buffer } => self.raw_key(buffer, event),
            Mode::History {
                rows,
                cursor,
                preview,
            } => self.history_key(rows, cursor, preview, key),
            Mode::EnvRaw { buffer, masked } => self.env_raw_key(buffer, masked, event),
            Mode::EnvPick {
                vars,
                names,
                cursor,
            } => self.env_pick_key(vars, names, cursor, key),
        }
    }

    fn captures_input(&self) -> bool {
        !matches!(self.mode, Mode::Grid)
            || self.z_pending
            || self.env.as_ref().is_some_and(ProfileGrid::captures_input)
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending.take()
    }

    /// The history list and the copy-to picker are lists, nothing typed:
    /// the global leader chords apply there.
    fn allows_leader(&self) -> bool {
        matches!(self.mode, Mode::History { .. } | Mode::EnvPick { .. })
    }

    /// `profile:<name>` (`TabAction::OpenTabAt`, the Cloud tab's `e`):
    /// open that profile in the grid, asking first when the open document
    /// or profile has unsaved edits. Other targets are ignored.
    fn open_target(&mut self, target: &str) {
        let Some(name) = target.strip_prefix("profile:") else {
            return;
        };
        let name = kludge_storage::normalize_profile_name(name);
        if name.is_empty() || !matches!(self.mode, Mode::Grid) {
            return;
        }
        // The config document is not wanted on first sight any more.
        self.started = true;
        if let Some(idx) = self.tree.iter().position(|n| *n == Node::Env(name.clone())) {
            self.open_node(idx);
            return;
        }
        let dirty = self.loaded.as_ref().is_some_and(|l| l.dirty)
            || self.env.as_ref().is_some_and(ProfileGrid::dirty);
        if dirty {
            self.set_error(format!(
                "unsaved edits here: w or discard them, then open profile {name}"
            ));
            return;
        }
        self.open_env(&name);
        self.focus = Focus::Grid;
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn profile_changed(&mut self, name: &str) {
        let from_here = std::mem::take(&mut self.set_active_asked);
        self.env_active = name.to_string();
        if from_here {
            self.set_status(format!("profile:{name} is active in this session"));
        }
    }

    fn config_changed(&mut self, _config: &Arc<kludge_config::Config>) {
        if let Some(d) = self.awaiting_reload.take() {
            self.set_status(format!("saved {d} | reloaded | {}", live_note(&d)));
            return;
        }
        // Someone else saved: follow them unless there's work here.
        let Some(l) = &self.loaded else { return };
        if l.dirty || !matches!(self.mode, Mode::Grid) {
            self.set_status(format!(
                "config reloaded elsewhere; unsaved edits to `{}` here would overwrite it",
                l.name
            ));
        } else {
            self.want_open = Some(l.name.clone());
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Enter", "edit value / fold table"),
            ("a / A", "add property / table"),
            ("d", "delete (confirm)"),
            ("w", "save + reload"),
            ("R", "raw TOML"),
            ("u", "history"),
            ("/", "filter"),
        ]
    }

    /// The focused state's keys (tree, config grid, profile grid, a
    /// form, the filter, raw mode, history), short.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        kludge_tab_api::here_hints(&self.here().1)
    }

    /// The `?` modal's Here section for the focused state.
    fn help_here(&self) -> HelpSection {
        let (title, rows) = self.here();
        kludge_tab_api::here_section(title, &rows)
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Settings - grid",
                bindings: vec![
                    ("j/k", "Move (tree or grid)"),
                    ("h/l", "Focus tree / grid (l or Enter in the tree opens)"),
                    (
                        "Enter",
                        "Edit the value in a one-line form (arrays / inline tables open raw mode); on a table, fold",
                    ),
                    ("zc / zo / za", "Close / open / toggle the table's fold"),
                    (
                        "a",
                        "Add a property under the current table (compact key + TOML value form)",
                    ),
                    ("A", "Add a table (a.b for nested)"),
                    ("d", "Delete the row (y to confirm)"),
                    (
                        "y",
                        "Yank the value (a string's text, else TOML); on a table, the whole table and its sub-tables as TOML",
                    ),
                    (
                        "p",
                        "Paste the clipboard into the value; on a table, merge a TOML fragment into it (w saves)",
                    ),
                    ("Y", "Yank the whole document"),
                    (
                        "P",
                        "Replace the whole document from the clipboard (validated, y/n with the line delta, history kept)",
                    ),
                    ("/", "Filter keys and values (Esc clears)"),
                    ("w", "Validate, save (history kept), reload every session"),
                    ("R", "Raw TOML mode at the current row"),
                    ("u", "History of the document"),
                ],
            },
            HelpSection {
                title: "Settings - raw mode",
                bindings: vec![
                    ("vim motions", "The shared vim buffer (edtui)"),
                    (
                        ":w",
                        "Validate with the document's parser; line N: <error> keeps it unsaved",
                    ),
                    (":wq", "Save and back to the grid"),
                    (
                        ":q / q / Esc",
                        "Back to the grid (clean buffer); :q! discards",
                    ),
                ],
            },
            HelpSection {
                title: "Settings - profiles",
                bindings: {
                    let mut b: Vec<(&'static str, &'static str)> = profile_grid::HELP.to_vec();
                    b.extend([
                        ("c", "Copy the var or range to another profile (same part)"),
                        (
                            "s",
                            "Use this profile in this session (profile:<name> in the tab bar)",
                        ),
                        (
                            "R",
                            "Raw .env text (# [http] / # [env] markers); :w parses, bad lines by number",
                        ),
                        ("u", "History of the profile"),
                        ("w", "Save the profile (history kept)"),
                        (
                            "Y",
                            "Yank the whole profile as .env text with # [http] / # [env] markers (real values)",
                        ),
                        (
                            "P",
                            "Replace the profile's vars from .env text on the clipboard (y/n with counts, saved)",
                        ),
                    ]);
                    b
                },
            },
            HelpSection {
                title: "Settings - history",
                bindings: vec![
                    ("j/k", "Move; the diff shows what restoring would change"),
                    ("Enter", "Restore the version (itself a save with history)"),
                    ("Esc / q", "Back to the grid"),
                ],
            },
        ]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        if let Some(d) = &self.env {
            // Names and counts only - never a value.
            return Some(ChatContext {
                kind: "settings",
                summary: format!(
                    "Settings tab: profile `{}` ({} http vars, {} env vars, {} secret){}; active in this session: {}",
                    d.name,
                    d.work.http.len(),
                    d.work.env.len(),
                    d.work
                        .http
                        .iter()
                        .chain(d.work.env.iter())
                        .filter(|v| v.secret)
                        .count(),
                    if d.dirty() { " (unsaved edits)" } else { "" },
                    self.env_active
                ),
                attachments: Vec::new(),
            });
        }
        let l = self.loaded.as_ref()?;
        let row = self
            .current_row()
            .map(|r| match r.kind {
                // A value under a secret key (`api_key`, a token...) is
                // named, never sent.
                RowKind::Value if row_is_secret(&r.path, &r.value) => {
                    format!(
                        ", row {} = {}",
                        grid::describe(&r.path),
                        kludge_storage::MASK
                    )
                }
                RowKind::Value => format!(", row {} = {}", grid::describe(&r.path), r.value),
                _ => format!(", row {}", r.label),
            })
            .unwrap_or_default();
        Some(ChatContext {
            kind: "settings",
            summary: format!(
                "Settings tab: config document `{}`{}{}",
                display_doc(&l.name),
                if l.dirty { " (unsaved edits)" } else { "" },
                row
            ),
            attachments: Vec::new(),
        })
    }
}

/// Whether a config row's value is a secret the chat context must not
/// carry: its key is a secret's or a credential header's
/// (`kludge_storage::is_secret_header`: `api_key`, `token`,
/// `Authorization`...), or the value holds a secret shape (`mask_text`).
fn row_is_secret(path: &grid::Path, value: &str) -> bool {
    let key = path.iter().rev().find_map(|s| match s {
        grid::Seg::Key(k) => Some(k.as_str()),
        grid::Seg::Index(_) => None,
    });
    let bare = value.trim_matches('"');
    key.is_some_and(|k| kludge_storage::is_secret_header(k, bare))
        || kludge_storage::mask_text(value).1
}

#[cfg(test)]
mod tests;
