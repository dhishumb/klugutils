//! The panel: a centred, Spotlight-like palette — a 38 pt header with the
//! search field (and, for a source with sections, its tab strip), 30 pt
//! rows, and a 20 pt key-hint footer. It resizes to the rows it shows. One
//! `eframe::App`; the window stays hidden until a hotkey, `pluck show` or
//! `pluck menu` arrives on the event channel.
//!
//! Two levels (3.4.0): the root lists the sources (`sources::Registry`),
//! Enter or Right opens one, Left or Esc comes back. Ctrl+Shift+v and
//! `pluck show` open straight into the clipboard with no root above it;
//! the launcher hotkey opens the root; `pluck menu` opens straight into its
//! lines. A tree source (3.7.0, Kludge) has levels of its own: Enter or
//! Right opens a group, Left or Esc goes back up one level, and each level
//! keeps its selection (`Trail`). A leaf can open a detail view (`Detail`)
//! in the rows band.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, TextStyle,
    ThemePreference, Ui, UiBuilder, ViewportCommand,
};

use crate::color;
use crate::config::{self, Config, Theme};
use crate::platform::{self, MOD_LABEL, MonitorRect};
use crate::secrets::SecretRef;
use crate::sources::browser::Where;
use crate::sources::clipboard::Tab;
use crate::sources::containers::{INFO_ROW, RowKind};
use crate::sources::env::KeyEditor;
use crate::sources::http::edit::{AuthPick, EditField, EditState};
use crate::sources::http::form::{self, Field};
use crate::sources::http::{AS_SENT_KEY, SAVE_KEY};
use crate::sources::processes::Proc;
use crate::sources::root::{self, GroupId, Node};
use crate::sources::tatami::Listing;
#[cfg(test)]
use crate::sources::tatami::Win;
use crate::sources::{self, Action, ContainerOp, Registry, Source, SourceId, TatamiThen, menu};
use crate::store::{self, Item, Kind, SlotItem};
use crate::{Event, focus, keys, notes, paste, terminal};

mod editor;
mod folders;
mod frames;
mod help;
mod jsonui;
mod keep;
mod preview;
mod repos;
mod rows;
#[cfg(test)]
pub(crate) mod scenario;
mod textsearch;

pub(crate) use rows::Rows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Search,
    /// The search field is the label for the secret being created.
    SaveSecret {
        entry_id: u64,
    },
    /// The search field is the new name for an entry or secret (⌘n).
    Rename {
        id: u64,
        is_secret: bool,
    },
    /// The search field is the name of a new key of the open source (a
    /// Kludge profile's, 3.9.0; an Issei app's, 3.12.0; where it goes is
    /// the source's, `sources::env::KeyEditor`; Artifactory's user ID and
    /// password, 3.15.0).
    KeyName,
    /// The search field is the value of the open source's key, drawn as
    /// a password for a secret until Ctrl+e (`value_shown`).
    KeyValue,
    /// The search field is Repos' save destination (3.29.0): Left and
    /// Right go through its choices, Enter saves, Ctrl+Enter overwrites,
    /// Esc stops a save or closes the form. The list is the form's rows.
    RepoSave,
    /// The search field is a Tatami workspace's name (Unreleased): a new
    /// one's (Ctrl+n) or the highlighted one's new name (Ctrl+r); what it
    /// is for is the source's (`TatamiSource::naming_hint`).
    WorkspaceName,
    /// The search field is a text Folders asks for (Unreleased): a commit
    /// message (its first line, then the rest), a new branch's name, a
    /// stash's message, a pull request's title and text. Enter takes it,
    /// Esc cancels; the list shows what it is about
    /// (`FoldersSource::text_hint`).
    GitText,
}

/// Where the panel is: the main menu, a group of it (3.22.0), or inside
/// a source.
#[derive(Clone, Debug, PartialEq, Eq)]
enum View {
    Root,
    /// A group of the main menu (3.22.0, `sources::root`): its members.
    /// `from_root`: Left and Esc go back to the root (a hotkey's group
    /// closes instead).
    Group {
        id: GroupId,
        from_root: bool,
    },
    In {
        source: SourceId,
        /// Index into the source's `sections()` (0 for a flat source).
        section: usize,
        /// Reached from the root: Left and Esc go back up instead of closing.
        from_root: bool,
        /// A tree source's level (empty for a flat source: its top).
        trail: Trail,
        /// The group it was opened from (and whether that group was
        /// reached from the root): where Left and Esc go back to.
        group: Option<(GroupId, bool)>,
    },
    /// The note editor (3.5.0): a label field and a multi-line body.
    /// `id` is None until a new note has something in it.
    Note {
        id: Option<u64>,
        from: NoteFrom,
    },
    /// The Import curl form (3.11.0): the command, a preview, the
    /// collection, folder and name (`sources::http::form`); where Esc
    /// goes is `PluckApp::form_back`.
    ImportCurl,
    /// The Edit and send form (3.18.0, `sources::http::edit`): a request's
    /// method, URL, headers and body, sent once; Esc goes back to
    /// `PluckApp::form_back`. With a detail open over it (3.30.0, Ctrl+d),
    /// the request as sent; Esc there comes back to the form as typed.
    EditSend,
}

impl View {
    /// Inside `source` at its top.
    fn open(source: SourceId, section: usize, from_root: bool) -> View {
        View::In {
            source,
            section,
            from_root,
            trail: Trail::default(),
            group: None,
        }
    }

    fn trail(&self) -> Option<&Trail> {
        match self {
            View::In { trail, .. } => Some(trail),
            _ => None,
        }
    }
}

/// Where a tree source is (3.7.0): the groups opened from its top (child
/// indices) and the highlighted row and typed text of each level above,
/// put back when that level shows again (a query level's search survives
/// a trip into the Ply sessions a hit opens).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Trail {
    path: Vec<usize>,
    above: Vec<(usize, String)>,
}

impl Trail {
    fn descend(&mut self, child: usize, selected: usize, typed: String) {
        self.path.push(child);
        self.above.push((selected, typed));
    }

    /// Up one level: the selection and text to put back (None at the top).
    fn ascend(&mut self) -> Option<(usize, String)> {
        self.path.pop()?;
        self.above.pop()
    }
}

/// An open detail view: whose row, and where the list was.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenDetail {
    source: SourceId,
    id: u64,
}

/// What was tucked away, set aside while another view shows (3.25.3:
/// "the tuck away works great but when i bring it back its a new start i
/// have lost what i was tucking away", the user). The view-level state
/// `enter_view` would replace; a run's output is its source's (its thread
/// keeps writing it), so a run set aside keeps going and keeps all it
/// says. `TUCK_KEY` (or the toggle, on a closed panel) brings it back.
struct Aside {
    /// What the footer names: `Ctrl+Shift+h back to <what>`.
    what: String,
    view: View,
    /// Kludge's entry (`Source::enter_at`) when the view is in Kludge:
    /// another view may open Kludge at another.
    start: Option<root::Start>,
    mode: Mode,
    query: String,
    selected: usize,
    search_from: Option<usize>,
    detail: Option<OpenDetail>,
    detail_run: bool,
    detail_follow: bool,
    detail_rows: Option<usize>,
    detail_offset: f32,
    /// The JSON view's folds and cursor (the highlight in a reading view).
    json: jsonui::JsonCache,
}

/// Where the note editor was opened from, which decides where Esc goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteFrom {
    /// `notes_hotkey` / `pluck note`: Esc saves and closes.
    Hotkey,
    /// The Notes list: Esc saves and returns to it.
    List { from_root: bool },
    /// A root search hit: Esc saves and returns to the root.
    Root,
}

/// The editor's fields: the label, the body, and the find bar's two
/// (3.19.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoteField {
    Label,
    Body,
    Find,
    With,
}

/// What the note editor holds while it is open.
struct NoteEdit {
    label: String,
    body: String,
    /// The field with keyboard focus (as of the last frame).
    field: NoteField,
    /// Give this field focus on the next frame.
    focus: Option<NoteField>,
    /// The last unsaved edit, for the 1 s autosave.
    changed_at: Option<Instant>,
    /// Find, the selection, monospace (3.19.0, `editor`).
    ed: editor::Editing,
}

impl NoteEdit {
    fn new(label: String, body: String) -> NoteEdit {
        NoteEdit {
            label,
            body,
            field: NoteField::Label,
            focus: Some(NoteField::Label),
            changed_at: None,
            ed: editor::Editing::default(),
        }
    }
}

/// Where the Edit and send form's keyboard is (3.18.0; its text is the
/// HTTP source's, `edit::EditSend`).
struct EditUi {
    field: EditField,
    focus: Option<EditField>,
}

impl EditUi {
    fn new() -> EditUi {
        EditUi {
            field: EditField::Method,
            focus: Some(EditField::Method),
        }
    }
}

/// Where the Import curl form's keyboard is (its text is the HTTP
/// source's, `form::ImportForm`).
struct FormUi {
    /// The field with keyboard focus (as of the last frame).
    field: Field,
    /// Give this field focus on the next frame.
    focus: Option<Field>,
    /// The highlighted suggestion (Up, Down) under the focused field.
    pick: Option<usize>,
}

impl FormUi {
    fn new() -> FormUi {
        FormUi {
            field: Field::Curl,
            focus: Some(Field::Curl),
            pick: None,
        }
    }
}

/// One row of the list.
#[derive(Clone, Debug)]
pub enum Row {
    /// A clipboard item.
    Item(Item),
    /// A secret (the clipboard's SECRETS section).
    Secret(SecretRef),
    /// A line of a flat source: a process (`id` = pid), a menu line
    /// (`id` = its index). `hint` is drawn dim after the text.
    Line {
        source: SourceId,
        text: String,
        hint: String,
        id: u64,
    },
    /// A source, at the root: Enter opens it (since 3.22.0 only the
    /// pending `pluck menu`).
    Source(SourceId),
    /// An entry or a group of the main menu (3.22.0, `sources::root`);
    /// `alias`: the alias a search matched, drawn dim after the label.
    Menu {
        node: Node,
        alias: Option<&'static str>,
    },
    /// A row of a tree source (3.7.0): a group when `child` is set (Enter
    /// or Right opens child `child` of the level), else a leaf that `id`
    /// names to its source. `tag` is drawn dim at the right (a group's
    /// count, a search hit's path); a `dim` row is a note (loading…, an
    /// error, what to type).
    Node {
        source: SourceId,
        text: String,
        hint: String,
        tag: String,
        id: u64,
        child: Option<usize>,
        dim: bool,
    },
    /// A jump key's row (3.35.0, jump mode of the main menu): its letter
    /// and its place in `root::JUMPS`.
    Jump { letter: char, index: usize },
}

impl Row {
    /// The source this row belongs to (a root `Source` row: the one it opens).
    fn source(&self) -> SourceId {
        match self {
            Row::Item(_) | Row::Secret(_) => SourceId::Clipboard,
            Row::Line { source, .. } | Row::Source(source) | Row::Node { source, .. } => *source,
            Row::Jump { .. } => SourceId::Menu,
            // What the entry opens (a group or Settings: none of them).
            Row::Menu { node, .. } => match node {
                Node::Entry(id) => match root::entry_of(*id).target {
                    root::Target::Source(s) | root::Target::At(s, _) => s,
                    root::Target::Settings => SourceId::Menu,
                },
                Node::Group(_) => SourceId::Menu,
            },
        }
    }

    /// The note a row stands for.
    fn note_id(&self) -> Option<u64> {
        match self {
            Row::Line {
                source: SourceId::Notes,
                id,
                ..
            } => Some(*id),
            _ => None,
        }
    }

    /// The Tatami window a row stands for (not a workspace's row).
    fn tatami_handle(&self) -> Option<u64> {
        match self {
            Row::Line {
                source: SourceId::Tatami,
                id,
                ..
            } if !sources::tatami::is_workspace_row(*id) => Some(*id),
            _ => None,
        }
    }

    /// The container (or machine, or the info line) a row stands for.
    fn container_row(&self) -> Option<u64> {
        match self {
            Row::Line {
                source: SourceId::Containers,
                id,
                ..
            } => Some(*id),
            _ => None,
        }
    }

    /// The process a row stands for.
    fn pid(&self) -> Option<u32> {
        match self {
            Row::Line {
                source: SourceId::Processes,
                id,
                ..
            } => Some(*id as u32),
            _ => None,
        }
    }
}

/// Where Passwords puts a value (3.35.0): the system clipboard through
/// `paste`, or, in tests, a record (`RECORDED`, `take_pastes`), so no test
/// writes the real clipboard.
#[derive(Clone, Copy)]
struct Pastes {
    /// A secret, pasted (`paste::paste_secret`).
    secret: fn(String, bool),
    /// A secret for the user's own paste (`paste::copy_secret`).
    copy_secret: fn(String),
    /// A normal clip, pasted (`paste::paste_text`).
    text: fn(String, bool),
}

impl Pastes {
    const SYSTEM: Pastes = Pastes {
        secret: paste::paste_secret,
        copy_secret: paste::copy_secret,
        text: paste::paste_text,
    };
    #[cfg(test)]
    const RECORDED: Pastes = Pastes {
        secret: |v, _| record_paste("secret", v),
        copy_secret: |v| record_paste("copy_secret", v),
        text: |v, _| record_paste("text", v),
    };
}

/// What `Pastes::RECORDED` was given: (how, value).
#[cfg(test)]
static PASTED: std::sync::Mutex<Vec<(&'static str, String)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn record_paste(how: &'static str, v: String) {
    PASTED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push((how, v));
}

/// Wait (up to 10 s) for a recorded paste `pick` accepts; it is taken.
#[cfg(test)]
fn wait_pasted(pick: impl Fn(&str, &str) -> bool) -> Option<(&'static str, String)> {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        {
            let mut p = PASTED.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(i) = p.iter().position(|(how, v)| pick(how, v)) {
                return Some(p.remove(i));
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// An image row's thumbnail: decoded off the UI thread, then uploaded.
enum Thumb {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

/// Mirrors `PluckApp::visible` for the hotkey and socket threads in
/// `main.rs`, which must know whether a frame will run (visible) or
/// whether they have to act without one (hidden).
pub static VISIBLE: AtomicBool = AtomicBool::new(false);

/// Mirrors the panel's window focus (3.22.1), for `main::dispatch`: a
/// hotkey while the panel is up behind another app brings it back
/// instead of closing it. True from a show; false once the window is seen
/// unfocused, and on hide.
pub static FOCUSED: AtomicBool = AtomicBool::new(false);

// The last value this thread wrote to `FOCUSED`: tests run in parallel and
// all write the one static.
#[cfg(test)]
thread_local! {
    static FOCUSED_HERE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The rows of a panel tucked away (3.22.1, `TUCK_KEY`); 0: none is.
/// The toggle (3.25.3: and the global `TUCK_KEY`) brings it back at that
/// size, set aside or not.
static TUCKED_ROWS: AtomicUsize = AtomicUsize::new(0);

/// The rows a tucked panel (`tucked`, its rows) comes back with: the
/// toggle and `Event::Untuck` bring it back as it was; any other show
/// opens its own view.
fn tucked_rows(event: Event, tucked: Option<usize>) -> Option<usize> {
    tucked.filter(|_| matches!(event, Event::Toggle | Event::Untuck))
}

/// The global `TUCK_KEY` on or off (3.25.3, `main::tuck_hotkey`); tests
/// only note what was asked (`TUCK_KEY_ASKED`).
#[cfg(not(test))]
fn register_tuck_key(on: bool) -> Result<(), String> {
    crate::tuck_hotkey(on)
}

#[cfg(test)]
thread_local! {
    /// What this test thread asked of the global `TUCK_KEY`, in order.
    static TUCK_KEY_ASKED: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The next registration fails with this.
    static TUCK_KEY_FAILS: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn register_tuck_key(on: bool) -> Result<(), String> {
    TUCK_KEY_ASKED.with(|a| a.borrow_mut().push(on));
    match TUCK_KEY_FAILS.with(|f| f.borrow_mut().take()) {
        Some(e) if on => Err(e),
        _ => Ok(()),
    }
}

/// A tucked view's name cut for the footer (3.25.3): at most 40
/// characters, `…` for the rest.
fn cut_label(s: &str) -> String {
    const MOST: usize = 40;
    if s.chars().count() <= MOST {
        return s.to_string();
    }
    let mut t: String = s.chars().take(MOST - 1).collect();
    t.push('…');
    t
}

/// The clipboard's current section (`Tab::index`): ⌃⇧v reopens it, and
/// the native show path sizes the window for it.
static CLIP_SECTION: AtomicU8 = AtomicU8::new(0);

fn clip_section() -> usize {
    CLIP_SECTION.load(Ordering::Relaxed) as usize
}

/// Rows the panel will show when `event` opens it (the search is cleared
/// on show), at most `panel_rows`: the clipboard section's items for
/// ⌃⇧v / `pluck show`, one per source for the launcher, the lines of a
/// `pluck menu`. Safe from any thread.
pub fn rows_on_show(panel_rows: usize, event: Event) -> usize {
    let tucked = TUCKED_ROWS.load(Ordering::Acquire);
    if let Some(rows) = tucked_rows(event, (tucked > 0).then_some(tucked)) {
        return rows;
    }
    let n = match event {
        Event::ShowMenu => sources::root_len_on_show(),
        // Always more processes than rows; size for the full panel. The
        // note editor takes the full panel too.
        Event::ShowProcesses | Event::NewNote | Event::ShowTatami => usize::MAX,
        // One dim `loading…` line until the worker's first listing.
        Event::ShowContainers => 1,
        // 3.22.0: the Code group; Issei's top: Projects …
        Event::ShowKludge => root::group_len_on_show(sources::detected, GroupId::Code),
        // The Browser's top (3.23.0: at most five rows), from detection.
        Event::ShowBrowser => sources::browser::top_len_on_show(),
        Event::ShowHttp => sources::http::TOP_ROWS,
        // Its logins are read once shown: room for the panel's rows.
        Event::ShowPasswords => usize::MAX,
        Event::ShowIssei => sources::issei::TOP_ROWS,
        Event::ShowArtifactory => sources::artifactory::TOP_ROWS,
        // One row a product (and Pluck's own).
        Event::ShowKeys => sources::keys::PRODUCTS.len() + 1,
        // The form has its own height.
        Event::ImportCurl => return FORM_ROWS.max(panel_rows),
        Event::Menu => menu::pending_len().unwrap_or(0),
        _ => {
            let c = store::counts();
            match Tab::from_index(clip_section()) {
                Tab::Text => c.text,
                Tab::Media => c.media,
                Tab::Pinned => c.pinned,
                Tab::Secrets => c.secrets,
            }
        }
    };
    platform::visible_rows(n, panel_rows)
}

/// At the root, each source contributes at most this many search hits.
const ROOT_HITS: usize = 20;
/// The root's footer the first time 3.22.0 shows it (`seen_menu_322`).
pub const MENU_NOTE: &str =
    "The menu is grouped now: type to find anything, or Settings › Help for where things went.";

/// The root's rows (3.22.0, `sources::root`). No query: the pending menu,
/// then the entries and groups present. A query: the entries and groups
/// it matches (by label, else by an alias), then up to `ROOT_HITS`
/// matching rows of each source's first section, then the Browser's
/// search rows (2 characters or more: `Search Google: <query>`).
fn root_rows(reg: &Registry, query: &str) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return root::root_rows(reg);
    }
    let mut out = Vec::new();
    if reg.menu.is_some() && sources::matches("Menu", &q) {
        out.push(Row::Source(SourceId::Menu));
    }
    out.extend(root::search(reg, &q));
    for s in reg.sources() {
        out.extend(s.rows(0, &q).into_iter().take(ROOT_HITS));
    }
    if let Some(b) = &reg.browser {
        out.extend(b.root_rows(query));
    }
    out
}

/// What picking `row` at the root does: open an entry or a group, or
/// whatever a hit's own source does with it.
fn root_action(reg: &Registry, row: &Row) -> Action {
    match row {
        Row::Source(id) => Action::Drill(*id),
        Row::Menu { node, .. } => Action::Menu(*node),
        Row::Jump { index, .. } => Action::Jump(*index),
        other => reg
            .get(other.source())
            .map_or(Action::Nothing, |s| s.activate(other)),
    }
}

/// A root search hit is drawn after its source's name, dim.
fn root_prefix<'a>(reg: &'a Registry, row: &Row) -> Option<&'a str> {
    match row {
        Row::Source(_) | Row::Menu { .. } | Row::Jump { .. } => None,
        // A search row says what it is itself (`Search Google: …`).
        Row::Node {
            source: SourceId::Browser,
            ..
        } => None,
        other => reg.get(other.source()).map(|s| s.name()),
    }
}

/// The search field's hint: `Search` at the root, `Search <name>` inside
/// a source (a menu's `--prompt` instead), the breadcrumb in a tree
/// source (`Search Kludge › HTTP › cfaas-local`), or what the edit mode
/// wants.
fn hint_text(view: &View, reg: &Registry, mode: Mode) -> String {
    match mode {
        Mode::SaveSecret { .. } => "Name this secret, then Enter".into(),
        Mode::Rename {
            is_secret: true, ..
        } => "Rename secret, then Enter".into(),
        Mode::Rename { .. } => "Name this item (empty clears), then Enter".into(),
        Mode::KeyName | Mode::KeyValue => match view {
            View::In { source, .. } => reg
                .editor(*source)
                .and_then(|e| e.edit_hint(mode == Mode::KeyName))
                .unwrap_or_default(),
            _ => String::new(),
        },
        Mode::RepoSave => "Destination: a folder (Left and Right: the choices below)".into(),
        Mode::GitText => reg
            .folders
            .as_ref()
            .and_then(|f| f.text_hint())
            .unwrap_or_default(),
        Mode::WorkspaceName => reg
            .tatami
            .as_ref()
            .and_then(|t| t.naming_hint())
            .unwrap_or_default(),
        Mode::Search => match view {
            View::Root => "Search".into(),
            // The Browser's top (3.23.0): what typing does.
            View::In {
                source: SourceId::Browser,
                trail,
                ..
            } if trail.path.is_empty() => reg
                .browser
                .as_ref()
                .map_or_else(|| "Search".into(), |b| b.search_hint()),
            // Repos' top (3.29.0): what typing does.
            View::In {
                source: SourceId::Repos,
                trail,
                ..
            } if trail.path.is_empty() => sources::repos::LIST_HINT.into(),
            View::Group { id, .. } => format!("Search {}", root::group_of(*id).label),
            View::In { source, trail, .. } => match reg.get(*source) {
                Some(s) if s.is_tree() => {
                    let crumbs = format!("Search {}", s.crumbs(&trail.path).join(" › "));
                    match s.search_tip(&trail.path) {
                        Some(tip) => format!("{crumbs} · {tip}"),
                        None => crumbs,
                    }
                }
                Some(s) => s.hint(),
                None => "Search".into(),
            },
            View::Note { .. } => "Label".into(),
            View::ImportCurl | View::EditSend => String::new(),
        },
    }
}

/// The breadcrumb hint with what typing does there (3.31.1, `tip`: an S3
/// folder's wildcard) after it, whole crumbs going from the left to make
/// room; without the tip (`fit_crumbs`) when even the last crumb and it
/// do not fit.
fn fit_hint(crumbs: &[String], tip: Option<&str>, fits: impl Fn(&str) -> bool) -> String {
    if let Some(tip) = tip {
        for skip in 0..crumbs.len().max(1) {
            let t = match skip {
                0 => format!("Search {} · {tip}", crumbs.join(" › ")),
                _ => format!("Search … › {} · {tip}", crumbs[skip..].join(" › ")),
            };
            if fits(&t) {
                return t;
            }
        }
    }
    fit_crumbs(crumbs, fits)
}

/// The breadcrumb hint cut to what `fits`: whole crumbs go from the left
/// first (`Search … › Editor › Folding`), then characters of the last.
fn fit_crumbs(crumbs: &[String], fits: impl Fn(&str) -> bool) -> String {
    let full = format!("Search {}", crumbs.join(" › "));
    if fits(&full) {
        return full;
    }
    for skip in 1..crumbs.len() {
        let t = format!("Search … › {}", crumbs[skip..].join(" › "));
        if fits(&t) {
            return t;
        }
    }
    let last: Vec<char> = crumbs.last().map_or(Vec::new(), |c| c.chars().collect());
    for start in 1..last.len() {
        let t = format!("Search …{}", last[start..].iter().collect::<String>());
        if fits(&t) {
            return t;
        }
    }
    "Search …".into()
}

/// The expanded viewer's key (3.22.0). Ctrl+Shift+f, the plan's first
/// pick, formats JSON in the note editor; Ctrl+Shift+m is the plan's
/// second (in the note editor, which is no reading view, it stays
/// monospace). 3.25.3: only code search's views open expanded until it
/// is pressed (`config::EXPANDED_KINDS`); the rest open compact.
pub const EXPAND_KEY: &str = "Ctrl+Shift+m";

/// Tucks the panel away (3.22.1: "can i get a keybind to move it back? if
/// i need", the user, now that it stays up over other windows): hidden
/// with everything kept, the view, a run going on in it, the search, a
/// pending `pluck menu`; the toggle hotkey brings it back as it was.
/// Taken before every view's keys. (Settings suggested it once for the
/// HTTP hotkey, a global chord that would take it from the panel; the
/// example is now `Ctrl+Shift+u`.)
///
/// 3.25.3: while something is tucked it is also a global hotkey
/// (`Event::Untuck`, registered only then, so other apps keep it the rest
/// of the time) that brings it back; and another show sets the tucked
/// view aside (`Aside`) instead of replacing it.
pub const TUCK_KEY: &str = "Ctrl+Shift+h";

/// The footer's keys as drawn (3.51.0): one line, never wrapped, no entry
/// cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyLine {
    /// The line: the entries that fit, then (when some did not) `...`,
    /// then the tail (`Ctrl+/ keys`).
    pub text: String,
    /// Indices of the entries shown.
    pub shown: Vec<usize>,
    /// Some entries are not on the line (the help's Here has them all).
    pub more: bool,
    /// A line that is no list of keys (one entry too wide for any line: a
    /// message): drawn as it is, cut at the panel's edge.
    pub plain: bool,
}

/// Lay a view's footer `entries` out on one line `width` points wide,
/// `tail` (`Ctrl+/ keys`) at its end (3.51.0; `klug_help::one_line`):
/// most-used first, as many whole entries as fit; when they do not all
/// fit, the first page and `... Ctrl+/ keys` (the marker is the help key:
/// `Ctrl+/` opens the help on Here, every key of the view in it).
///
/// `one_line` counts characters; the panel's font does not give every
/// character the same width. So the width in characters is searched:
/// from `width` over the line's average glyph width (`measure`, egui's
/// real layout) down, the first whose line `measure`s within `width`.
pub(crate) fn fit_keys(
    entries: &[klug_help::Hint],
    tail: &klug_help::Hint,
    width: f32,
    measure: impl Fn(&str) -> f32,
) -> KeyLine {
    use klug_help::{MORE, SEP, one_line};
    let render = |l: &klug_help::HintLine| -> String {
        if l.pages <= 1 {
            return l.text.clone();
        }
        let mut parts: Vec<String> = l.shown.iter().map(|&i| entries[i].text()).collect();
        parts.push(format!("{MORE} {}", l.tail));
        parts.join(SEP)
    };
    let all: String = entries
        .iter()
        .map(klug_help::Hint::text)
        .chain([tail.text()])
        .collect::<Vec<_>>()
        .join(SEP);
    let chars = all.chars().count().max(1);
    let avg = (measure(&all) / chars as f32).max(0.5);
    let mut w = ((width / avg) as usize + 4).min(chars + 4);
    loop {
        let l = one_line(entries, w, Some(tail), 0);
        let text = render(&l);
        if measure(&text) <= width || w == 0 {
            // Nothing fits but entries too wide for any line: a message.
            if l.shown.is_empty()
                && let Some(&first) = l.dropped.iter().find(|&&i| !entries[i].text().is_empty())
            {
                return KeyLine {
                    text: entries[first].text(),
                    shown: vec![first],
                    more: entries.len() > 1,
                    plain: true,
                };
            }
            return KeyLine {
                more: l.pages > 1 || l.shown.len() < entries.len(),
                text,
                shown: l.shown,
                plain: false,
            };
        }
        w -= 1;
    }
}

/// The clipboard's footer while paste on select lacks the grant.
const FOOTER_AX: &str = "Cmd+v to paste · click to enable Accessibility";

/// Between the view's keys and the tuck key's hint in a corner (3.50.0).
const TUCK_GAP: f32 = 16.0;

/// Whether `Ctrl+Shift+h tuck away` (`hint` wide) fits in the footer's
/// right corner beside the view's keys (`keys` wide) in `width` (3.50.0);
/// when not, it goes to the header's corner and the keys keep the footer.
fn tuck_fits(keys: f32, hint: f32, width: f32) -> bool {
    keys + TUCK_GAP + hint <= width
}

/// After showing, the window reports "unfocused" for a frame or two until
/// the OS makes it key. Until it has been seen focused, and for this
/// long, that is not taken as the user going to another app (3.22.1:
/// which no longer hides the panel; it only marks it as behind one).
const FOCUS_GRACE: Duration = Duration::from_millis(1000);
/// A press this soon after the panel got the focus back from another app
/// is the click that brought it back (AppKit can report the focus a frame
/// before the press).
const FOCUS_CLICK: Duration = Duration::from_millis(300);
/// How often the Processes source re-runs `ps` while it is open (and
/// Tatami re-lists its windows), on a worker thread (3.31.3).
const PROCESS_REFRESH: Duration = Duration::from_secs(2);
/// How long a signal's result stays in the footer.
const STATUS_FOR: Duration = Duration::from_secs(2);
/// The note editor saves this long after the last keystroke.
const NOTE_AUTOSAVE: Duration = Duration::from_secs(1);
/// The Import curl form's height in rows, whatever `panel_rows` says
/// (the command, the preview, three fields and their suggestions).
pub const FORM_ROWS: usize = 14;
/// The fewest rows a run view keeps (at most `panel_rows`).
const RUN_MIN_ROWS: usize = 5;
/// A run view's output size: smaller than a detail's 12 pt (93 columns
/// at the default width; 13 pt lines).
const RUN_MONO: f32 = 11.0;
const HEADER_HEIGHT: f32 = platform::PANEL_HEADER as f32;
const ROW_HEIGHT: f32 = platform::PANEL_ROW as f32;
const FOOTER_HEIGHT: f32 = platform::PANEL_FOOTER as f32;
/// Left/right padding inside the panel.
const PAD: f32 = 12.0;
/// The expanded viewer's type (3.22.0, "something that is still keeps the
/// spirit and is easy on the eyes"): 13 pt monospace, lines 1.35 high,
/// 16 pt inside the frame, the text column about 110 characters.
const BIG_MONO: f32 = 13.0;
const BIG_LINE: f32 = 1.35;
const BIG_PAD: f32 = 16.0;
const BIG_COLUMN: f32 = 110.0;

/// How a reading view's text is set: compact, or expanded (`big`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Typo {
    big: bool,
    /// The monospace size (compact: 12, a run 11).
    mono: f32,
    /// A line's height (None: the font's own).
    line: Option<f32>,
    pad: f32,
    /// The text column's most characters (None: the panel's width).
    column: Option<f32>,
}
/// Thumbnail edge in points; decoded at 2× for Retina.
const THUMB_PT: f32 = 24.0;
const THUMB_PX: u32 = 48;
const TABS_WIDTH: f32 = 236.0;
/// Room reserved at the right of a row for the "Ctrl+Shift+N" slot badge.
const BADGE_WIDTH: f32 = 76.0;

const DIGIT_KEYS: [(Key, u8); 9] = [
    (Key::Num1, 1),
    (Key::Num2, 2),
    (Key::Num3, 3),
    (Key::Num4, 4),
    (Key::Num5, 5),
    (Key::Num6, 6),
    (Key::Num7, 7),
    (Key::Num8, 8),
    (Key::Num9, 9),
];

struct Palette {
    bg: Color32,
    fg: Color32,
    dim: Color32,
    border: Color32,
    hover: Color32,
    selection: Color32,
    accent: Color32,
}

pub struct PluckApp {
    rx: Receiver<Event>,

    visible: bool,
    shown_at: Option<Instant>,
    /// The window has the focus (3.22.1, `FOCUSED`): set on show, then
    /// what the viewport says once it is past the show's flicker
    /// (`track_focus`).
    focused: bool,
    /// The viewport has said "focused" since the last show.
    seen_focus: bool,
    /// When the panel last got the focus back from another app.
    regained_at: Option<Instant>,
    /// The last press on the panel was the one that brought it back from
    /// another app: its click selects a row but does not act on it, so
    /// clicking back never pastes or sends.
    focus_click: bool,
    /// Something was handed to another app's window from this show (a
    /// run in a Ply pane, a note in an editor, 3.22.1): when it lands
    /// there, the panel hides, as losing the focus used to make it.
    handoff: bool,
    /// Tucked away (`TUCK_KEY`): hidden with its state kept; the toggle
    /// brings it back as it was (`untuck`).
    tucked: bool,
    /// What was tucked, set aside while another view shows (3.25.3):
    /// `TUCK_KEY` brings it back (`back_from_aside`).
    aside: Option<Box<Aside>>,
    /// The global `TUCK_KEY` was last asked on (3.25.3): while something
    /// is tucked (`has_tucked`).
    tuck_key: bool,
    /// Why the global `TUCK_KEY` could not be registered: said once in
    /// the footer the next time the panel shows.
    tuck_key_note: Option<String>,
    /// 3.50.0: the view's keys left no room for `Ctrl+Shift+h tuck away`
    /// in the footer's right corner last frame: the header's right
    /// corner shows it (`tuck_hint`).
    tuck_up: bool,
    /// The footer's line as last drawn (3.51.0, `fit_keys`).
    footer_drawn: String,
    /// The last fit: its keys, its width and the line (`footer_line`).
    footer_fit: RefCell<Option<(String, u32, KeyLine)>>,
    window_configured: bool,
    /// Can we synthesize the paste keystroke? Re-checked on every show so
    /// the footer hint clears as soon as the grant lands (no restart).
    accessibility_ok: bool,
    /// The monitor the panel opened on (under the cursor at show time).
    /// Resizes re-centre on it, so moving the mouse while typing never
    /// makes the panel jump screens.
    monitor: Option<MonitorRect>,
    /// (width, rows, expanded) the viewport was last sized for.
    applied: Option<(u32, usize, bool)>,

    view: View,
    registry: Registry,
    mode: Mode,
    query: String,
    selected: usize,
    scroll_to_selected: bool,
    focus_search: bool,
    /// When the Processes source last started `ps` (None: due now).
    processes_at: Option<Instant>,
    /// When the Tatami source last started listing the windows.
    tatami_at: Option<Instant>,
    /// `ps` on its worker thread (3.31.3), one at a time.
    ps_run: frames::OneRun<Result<Vec<Proc>, String>>,
    /// Tatami's listing on its worker thread, one at a time.
    tatami_run: frames::OneRun<Result<Listing, String>>,
    /// A Tatami workspace command (new, rename, delete) on its worker
    /// thread, one at a time; its footer line when it lands.
    tatami_cmd: frames::OneRun<String>,
    /// The next `ps` result to land keeps the highlight on its process
    /// (off for the first after Processes opens: it starts at the top).
    ps_keep: bool,
    /// As `ps_keep`, for Tatami's windows.
    tatami_keep: bool,
    /// Which slow frames are logged (3.31.3).
    slow: frames::SlowFrames,
    /// The level's rows, built once per change (3.32.0, `rows`).
    rows_cache: RefCell<rows::RowsCache>,
    /// A big level's filter on its worker (3.32.0), the text it is for,
    /// and how a newer text stops it.
    filter_run: frames::OneRun<(rows::RowsKey, Vec<Row>)>,
    filter_for: Option<rows::RowsKey>,
    filter_stop: Arc<AtomicBool>,
    /// A big level's text waiting for its worker (or on it).
    filter_want: Option<rows::Want>,
    /// A big level's text its source would not hand over: built on the
    /// frame.
    filter_refused: Option<rows::RowsKey>,
    /// The test's hold on the next filter job: it waits for a send.
    #[cfg(test)]
    filter_gate: Option<Receiver<()>>,
    /// The key column, measured once per list and width: (the list's
    /// serial, the width's bits, the column).
    key_col: Option<(u64, u32, Option<f32>)>,
    /// Whether the list has a code hit (a preview beside it), once per
    /// list: (its serial, the answer).
    preview_hits: Option<(u64, bool)>,
    /// The rows `draw_list` laid out last frame: the first, and how many.
    drawn_rows: Cell<(usize, usize)>,
    /// The last signal's result, shown in the footer for `STATUS_FOR`.
    status: Option<(String, Instant)>,
    /// A detail view over the rows band (a tree source's leaf).
    detail: Option<OpenDetail>,
    /// The detail's secrets are shown (`Ctrl+e`); off when it closes.
    revealed: bool,
    /// A Kludge key's value field shows a secret as typed (`Ctrl+e`).
    value_shown: bool,
    /// The detail's scroll offset last frame, and one asked for by a key.
    detail_offset: f32,
    detail_scroll: Option<f32>,
    /// The detail's furthest scroll last frame (its content's height past
    /// the view).
    detail_max: f32,
    /// The open detail is a run view (3.16.0): compact, following its tail.
    detail_run: bool,
    /// A run view sticks to its last line until scrolled up (End, or
    /// scrolling back to the bottom, sticks it again).
    detail_follow: bool,
    /// The panel's rows when the detail opened: a run view keeps them.
    detail_rows: Option<usize>,
    /// In a tree source, the highlighted row when typing started: put back
    /// when the search is cleared.
    search_from: Option<usize>,
    /// Asks for a frame from a tree source's worker threads.
    waker: Option<sources::Waker>,
    /// The note editor's fields (meaningful in `View::Note`).
    note: NoteEdit,
    /// What handing a note to an outside editor said (3.19.0; from its
    /// thread, shown in the footer), and whether it opened there (3.22.1:
    /// the panel then hides).
    outside_said: Arc<std::sync::Mutex<Option<(String, bool)>>>,
    /// The open detail's JSON view (3.19.0, `jsonui`).
    json: jsonui::JsonCache,
    /// A code hit's preview beside the list (3.21.0, `preview`).
    preview: Option<preview::PreviewState>,
    notes_gen: u64,
    /// The Import curl form's focus, and what Esc goes back to (None:
    /// it opened on a hidden panel, so Esc hides).
    form_ui: FormUi,
    /// Where Esc in the Import curl or the Edit and send form goes.
    form_back: Option<(View, usize)>,
    /// What the field held before Repos' save form took it (3.29.0).
    repo_typed: Option<String>,
    /// Unreleased: the level and `/words` whose files Enter opens (the
    /// Enter that ends the typing, or Down or Up, put it here). Another
    /// text or level drops it (`app::repos`).
    repos_enter_opens: Option<(Vec<usize>, String)>,
    edit_ui: EditUi,
    /// The root's once-only footer (3.22.0) shows on this root.
    menu_note: bool,
    /// Jump mode (3.35.0): the main menu lists the jump keys, and a
    /// letter opens its entry.
    jump: bool,
    /// The Help view (`Ctrl+/`, `app/help.rs`): Pluck's keys over the
    /// view that was showing, filtered by what is typed. None: closed.
    help: Option<help::HelpOpen>,
    /// Where Passwords' values go (3.35.0): `paste`'s functions; tests
    /// record them instead of writing the system clipboard.
    pastes: Pastes,
    /// The viewport's last frame (3.22.0): the expanded viewer's or the
    /// compact panel's, in points; what a resize compares against.
    frame_size: Option<(f32, f32)>,

    snap_gen: u64,
    cfg: Config,
    cfg_gen: u64,
    theme_pref: Option<ThemePreference>,

    /// Image thumbnails by item id; entries for items that are gone are
    /// dropped when the snapshot changes.
    thumbs: HashMap<u64, Thumb>,
    /// Decode requests to the one thumbnail worker thread (one decode
    /// at a time: a list of large screenshots must not decode all at once).
    thumb_req: Sender<(u64, Kind)>,
    thumb_rx: Receiver<(u64, Option<egui::ColorImage>)>,

    /// Unreleased (`keep`): when every source was last swept, when the
    /// panel last hid and whether the values have gone since, and the
    /// alarm that wakes a hidden panel for both (None in tests).
    swept_at: Instant,
    hidden_at: Option<Instant>,
    values_forgotten: bool,
    alarm: Option<Sender<Instant>>,
}

impl PluckApp {
    pub fn new(ctx: &egui::Context, rx: Receiver<Event>) -> Self {
        // Plyterm sessions an earlier run left behind (their window closed).
        terminal::reap_in_background();
        let mut app = PluckApp::with_registry(
            ctx,
            rx,
            Registry::new(),
            platform::accessibility_trusted(false),
        );
        app.alarm = keep::alarm(ctx.clone());
        app
    }

    /// `new` on these sources (the scenarios: every tool in their scratch
    /// folder, `Registry::in_dir`), with Accessibility as given: the
    /// panel as the daemon makes it, less the reap of old Plyterm
    /// sessions and the system's Accessibility question.
    fn with_registry(
        ctx: &egui::Context,
        rx: Receiver<Event>,
        registry: Registry,
        accessibility_ok: bool,
    ) -> Self {
        ctx.all_styles_mut(|s| {
            s.text_styles
                .insert(TextStyle::Body, FontId::proportional(13.0));
            s.text_styles
                .insert(TextStyle::Button, FontId::proportional(12.5));
            s.text_styles
                .insert(TextStyle::Small, FontId::proportional(10.5));
            s.spacing.item_spacing = egui::vec2(6.0, 4.0);
            s.spacing.button_padding = egui::vec2(8.0, 3.0);
        });
        install_symbol_font(ctx);
        let cfg = config::get();
        let (thumb_tx, thumb_rx) = mpsc::channel::<(u64, Option<egui::ColorImage>)>();
        let (thumb_req, thumb_work) = mpsc::channel::<(u64, Kind)>();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                for (id, kind) in thumb_work {
                    let img = decode_thumb(&kind);
                    if img.is_none() {
                        say!("thumbnail for #{id} unavailable");
                    }
                    if thumb_tx.send((id, img)).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
            })
            .expect("spawn thumbnail thread");
        Self {
            rx,
            visible: false,
            accessibility_ok,
            shown_at: None,
            focused: false,
            seen_focus: false,
            regained_at: None,
            focus_click: false,
            handoff: false,
            tucked: false,
            aside: None,
            tuck_key: false,
            tuck_key_note: None,
            tuck_up: false,
            footer_drawn: String::new(),
            footer_fit: RefCell::new(None),
            window_configured: false,
            monitor: None,
            applied: None,
            view: clipboard_view(),
            registry: {
                let mut r = registry;
                if let Some(k) = r.kludge.as_mut() {
                    k.set_profile(&cfg.kludge_profile);
                }
                if let Some(h) = r.http.as_mut() {
                    h.set_profile(&cfg.http_profile);
                    h.set_runprovider(&cfg.http_runprovider);
                }
                if let Some(i) = r.issei.as_mut() {
                    i.set_path(&cfg.issei_path);
                    i.set_envs(&cfg.run_envs);
                    i.set_debug_apps(&cfg.debug_apps);
                    i.set_debug_editor(&cfg.debug_editor);
                }
                if let Some(a) = r.artifactory.as_mut() {
                    a.set_config(
                        &cfg.artifactory_url,
                        &cfg.artifactory_repo,
                        &cfg.artifactory_alias,
                    );
                }
                if let Some(b) = r.browser.as_mut() {
                    b.set_engines(&cfg.browser_engines);
                    b.set_text_results(
                        cfg.browser_search != crate::config::BROWSER_SEARCH_PAGE,
                        cfg.panel_width,
                    );
                    b.set_jira(&cfg.browser_jira);
                    b.set_github(
                        &cfg.browser_github_host,
                        &cfg.browser_repo_roots,
                        &cfg.browser_pr_orgs,
                    );
                }
                if let Some(rp) = r.repos.as_mut() {
                    rp.set_github(&cfg.browser_github_host, &cfg.browser_repo_roots);
                    rp.set_state(&cfg.repos_recent, &cfg.repos_last_dest);
                }
                if let Some(f) = r.folders.as_mut() {
                    f.set_github(&cfg.browser_github_host);
                }
                r
            },
            mode: Mode::Search,
            query: String::new(),
            selected: 0,
            scroll_to_selected: false,
            focus_search: false,
            processes_at: None,
            tatami_at: None,
            ps_run: frames::OneRun::new(),
            tatami_run: frames::OneRun::new(),
            tatami_cmd: frames::OneRun::new(),
            ps_keep: true,
            tatami_keep: true,
            slow: frames::SlowFrames::default(),
            rows_cache: RefCell::default(),
            filter_run: frames::OneRun::new(),
            filter_for: None,
            filter_stop: Arc::default(),
            filter_want: None,
            filter_refused: None,
            #[cfg(test)]
            filter_gate: None,
            key_col: None,
            drawn_rows: Cell::new((0, 0)),
            preview_hits: None,
            status: None,
            detail: None,
            revealed: false,
            value_shown: false,
            detail_offset: 0.0,
            detail_scroll: None,
            detail_max: 0.0,
            detail_run: false,
            detail_follow: false,
            detail_rows: None,
            search_from: None,
            waker: None,
            note: NoteEdit::new(String::new(), String::new()),
            outside_said: Arc::default(),
            json: None,
            preview: None,
            notes_gen: u64::MAX,
            form_ui: FormUi::new(),
            form_back: None,
            repo_typed: None,
            repos_enter_opens: None,
            edit_ui: EditUi::new(),
            menu_note: false,
            jump: false,
            help: None,
            pastes: Pastes::SYSTEM,
            frame_size: None,
            snap_gen: u64::MAX,
            cfg_gen: config::generation(),
            cfg,
            theme_pref: None,
            thumbs: HashMap::new(),
            thumb_req,
            thumb_rx,
            swept_at: Instant::now(),
            hidden_at: None,
            values_forgotten: false,
            alarm: None,
        }
    }

    /// A panel for unit tests: no window, no threads, default config,
    /// the given sources, visible.
    #[cfg(test)]
    fn for_test(registry: Registry) -> PluckApp {
        let (_tx, rx) = mpsc::channel();
        let (thumb_req, _) = mpsc::channel();
        let (_, thumb_rx) = mpsc::channel();
        PluckApp {
            rx,
            visible: true,
            accessibility_ok: true,
            shown_at: None,
            focused: true,
            seen_focus: true,
            regained_at: None,
            focus_click: false,
            handoff: false,
            tucked: false,
            aside: None,
            tuck_key: false,
            tuck_key_note: None,
            tuck_up: false,
            footer_drawn: String::new(),
            footer_fit: RefCell::new(None),
            window_configured: true,
            monitor: None,
            applied: None,
            view: View::Root,
            registry,
            mode: Mode::Search,
            query: String::new(),
            selected: 0,
            scroll_to_selected: false,
            focus_search: false,
            processes_at: None,
            tatami_at: None,
            ps_run: frames::OneRun::new(),
            tatami_run: frames::OneRun::new(),
            tatami_cmd: frames::OneRun::new(),
            ps_keep: true,
            tatami_keep: true,
            slow: frames::SlowFrames::default(),
            rows_cache: RefCell::default(),
            filter_run: frames::OneRun::new(),
            filter_for: None,
            filter_stop: Arc::default(),
            filter_want: None,
            filter_refused: None,
            #[cfg(test)]
            filter_gate: None,
            key_col: None,
            drawn_rows: Cell::new((0, 0)),
            preview_hits: None,
            status: None,
            detail: None,
            revealed: false,
            value_shown: false,
            detail_offset: 0.0,
            detail_scroll: None,
            detail_max: 0.0,
            detail_run: false,
            detail_follow: false,
            detail_rows: None,
            search_from: None,
            waker: None,
            note: NoteEdit::new(String::new(), String::new()),
            outside_said: Arc::default(),
            json: None,
            preview: None,
            notes_gen: u64::MAX,
            form_ui: FormUi::new(),
            form_back: None,
            repo_typed: None,
            repos_enter_opens: None,
            edit_ui: EditUi::new(),
            menu_note: false,
            jump: false,
            help: None,
            pastes: Pastes::RECORDED,
            frame_size: None,
            snap_gen: u64::MAX,
            cfg_gen: 0,
            cfg: Config::default(),
            theme_pref: None,
            thumbs: HashMap::new(),
            thumb_req,
            thumb_rx,
            swept_at: Instant::now(),
            hidden_at: None,
            values_forgotten: false,
            alarm: None,
        }
    }

    // ───────────────────────── state sync ─────────────────────────

    fn sync_config(&mut self, ctx: &egui::Context) {
        let g = config::generation();
        if g != self.cfg_gen {
            self.cfg_gen = g;
            let c = config::get();
            if c != self.cfg {
                self.cfg = c;
            }
            if let Some(k) = self.registry.kludge.as_mut() {
                k.set_profile(&self.cfg.kludge_profile);
                k.set_places(&self.cfg.run_places);
            }
            if let Some(h) = self.registry.http.as_mut() {
                h.set_profile(&self.cfg.http_profile);
                h.set_runprovider(&self.cfg.http_runprovider);
            }
            if let Some(i) = self.registry.issei.as_mut() {
                i.set_path(&self.cfg.issei_path);
                i.set_places(&self.cfg.run_places);
                i.set_envs(&self.cfg.run_envs);
                i.set_debug_apps(&self.cfg.debug_apps);
                i.set_debug_editor(&self.cfg.debug_editor);
            }
            if let Some(a) = self.registry.artifactory.as_mut() {
                a.set_config(
                    &self.cfg.artifactory_url,
                    &self.cfg.artifactory_repo,
                    &self.cfg.artifactory_alias,
                );
            }
            if let Some(b) = self.registry.browser.as_mut() {
                b.set_engines(&self.cfg.browser_engines);
                b.set_text_results(
                    self.cfg.browser_search != crate::config::BROWSER_SEARCH_PAGE,
                    self.cfg.panel_width,
                );
                b.set_jira(&self.cfg.browser_jira);
                b.set_github(
                    &self.cfg.browser_github_host,
                    &self.cfg.browser_repo_roots,
                    &self.cfg.browser_pr_orgs,
                );
            }
            if let Some(r) = self.registry.repos.as_mut() {
                r.set_github(&self.cfg.browser_github_host, &self.cfg.browser_repo_roots);
                r.set_state(&self.cfg.repos_recent, &self.cfg.repos_last_dest);
            }
            if let Some(f) = self.registry.folders.as_mut() {
                f.set_github(&self.cfg.browser_github_host);
            }
        }
        let pref = match self.cfg.theme {
            Theme::Auto => ThemePreference::System,
            Theme::Custom => {
                let bg = color::parse(&self.cfg.background_color).unwrap_or(Color32::BLACK);
                if color::luminance(bg) < 0.5 {
                    ThemePreference::Dark
                } else {
                    ThemePreference::Light
                }
            }
        };
        if self.theme_pref != Some(pref) {
            self.theme_pref = Some(pref);
            ctx.set_theme(pref);
        }
    }

    fn sync_snapshot(&mut self) {
        let g = store::generation();
        if g != self.snap_gen {
            self.snap_gen = g;
            let s = store::snapshot();
            let snap = &mut self.registry.clipboard.snap;
            if s != *snap {
                *snap = s;
                let live: std::collections::HashSet<u64> =
                    snap.items.iter().map(|i| i.id).collect();
                self.thumbs.retain(|id, _| live.contains(id));
                let curl = newest_curl(&snap.items);
                let token = newest_token(&snap.items);
                if let Some(h) = self.registry.http.as_mut() {
                    h.set_clipboard_curl(curl);
                    h.set_clipboard_token(token);
                }
                // 3.29.0: Repos offers the newest clip when it is a link.
                let newest = newest_text(&snap.items);
                if let Some(r) = self.registry.repos.as_mut() {
                    r.set_clip(newest.as_deref());
                }
            }
        }
    }

    fn sync_notes(&mut self) {
        let g = notes::generation();
        if g != self.notes_gen {
            self.notes_gen = g;
            self.registry.notes = sources::NotesSource::new(notes::snapshot(), None);
        }
    }

    /// Upload thumbnails the decoder threads have finished.
    fn receive_thumbs(&mut self, ctx: &egui::Context) {
        while let Ok((id, img)) = self.thumb_rx.try_recv() {
            if !self.thumbs.contains_key(&id) {
                continue; // the item went away meanwhile
            }
            let t = match img {
                Some(img) => Thumb::Ready(ctx.load_texture(
                    format!("thumb-{id}"),
                    img,
                    egui::TextureOptions::LINEAR,
                )),
                None => Thumb::Failed,
            };
            self.thumbs.insert(id, t);
        }
    }

    /// The thumbnail for an image item, starting its decode on first use.
    fn thumb(&mut self, item: &Item) -> Option<egui::TextureHandle> {
        match self.thumbs.get(&item.id) {
            Some(Thumb::Ready(t)) => return Some(t.clone()),
            Some(_) => return None,
            None => {}
        }
        let queued = self.thumb_req.send((item.id, item.kind.clone())).is_ok();
        self.thumbs.insert(
            item.id,
            if queued {
                Thumb::Loading
            } else {
                Thumb::Failed
            },
        );
        None
    }

    fn palette(&self, ctx: &egui::Context) -> Palette {
        let (custom_bg, custom_fg) = match self.cfg.theme {
            Theme::Custom => (
                color::parse(&self.cfg.background_color),
                color::parse(&self.cfg.text_color),
            ),
            Theme::Auto => (None, None),
        };
        let dark = match custom_bg {
            Some(bg) => color::luminance(bg) < 0.5,
            None => ctx.theme() == egui::Theme::Dark,
        };
        let accent = Color32::from_rgb(10, 132, 255);
        if dark {
            Palette {
                bg: custom_bg.unwrap_or(Color32::from_rgba_unmultiplied(30, 30, 32, 217)),
                fg: custom_fg.unwrap_or(Color32::from_rgba_unmultiplied(255, 255, 255, 230)),
                dim: Color32::from_rgba_unmultiplied(255, 255, 255, 110),
                border: Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                hover: Color32::from_rgba_unmultiplied(255, 255, 255, 13),
                selection: Color32::from_rgba_unmultiplied(10, 132, 255, 72),
                accent,
            }
        } else {
            Palette {
                bg: custom_bg.unwrap_or(Color32::from_rgba_unmultiplied(250, 250, 250, 225)),
                fg: custom_fg.unwrap_or(Color32::from_rgba_unmultiplied(0, 0, 0, 220)),
                dim: Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                border: Color32::from_rgba_unmultiplied(0, 0, 0, 26),
                hover: Color32::from_rgba_unmultiplied(0, 0, 0, 10),
                selection: Color32::from_rgba_unmultiplied(10, 132, 255, 44),
                accent,
            }
        }
    }

    // ───────────────────────── views ─────────────────────────

    /// The source open right now (None at the root).
    fn open_source(&self) -> Option<SourceId> {
        match self.view {
            View::Root
            | View::Group { .. }
            | View::Note { .. }
            | View::ImportCurl
            | View::EditSend => None,
            View::In { source, .. } => Some(source),
        }
    }

    fn in_note(&self) -> bool {
        matches!(self.view, View::Note { .. })
    }

    fn in_form(&self) -> bool {
        self.view == View::ImportCurl
    }

    /// The Edit and send form is showing (not the request as sent over
    /// it, 3.30.0).
    fn in_edit(&self) -> bool {
        self.edit_open() && self.detail.is_none()
    }

    /// The Edit and send form is open, showing or under the request as
    /// sent: what was typed in it holds until it closes.
    fn edit_open(&self) -> bool {
        self.view == View::EditSend
    }

    /// The request as sent, over the Edit and send form (3.30.0, Ctrl+d).
    fn as_sent(&self) -> bool {
        self.edit_open() && self.detail.is_some()
    }

    /// The list length the panel sizes for: the editor always takes the
    /// full panel.
    fn list_len(&self, rows: usize) -> usize {
        if self.in_note() || self.detail.is_some() || self.help.is_some() {
            usize::MAX
        } else {
            rows
        }
    }

    fn opened_from_root(&self) -> bool {
        matches!(
            self.view,
            View::In {
                from_root: true,
                ..
            } | View::Group {
                from_root: true,
                ..
            }
        )
    }

    /// The open source's section names (none at the root or in a flat source).
    fn sections(&self) -> &[&str] {
        self.open_source()
            .and_then(|id| self.registry.get(id))
            .map_or(&[], |s| s.sections())
    }

    /// The rows the list shows now: the root's, or the open source's for
    /// the current section and search (none while naming something).
    /// 3.32.0: a level whose source says when its rows change
    /// (`rows_gen`) is built once per change; while a big level's text is
    /// on its worker, what showed stays.
    fn rows(&self) -> Rows {
        let Some(key) = self.rows_key() else {
            return Rows::new(self.build_rows());
        };
        {
            let c = self.rows_cache.borrow();
            if let Some(r) = c.get(&key) {
                return r;
            }
            // Typed text over a big level goes to a worker
            // (`drive_filter`): what showed stays meanwhile, even for the
            // footer of the frame the key was typed in.
            if !key.query.is_empty()
                && self.filter_refused.as_ref() != Some(&key)
                && self.level_size() > rows::BIG_LEVEL
                && let Some(r) = c.shown(&key)
            {
                return r;
            }
        }
        let rows = Rows::new(self.build_rows());
        self.rows_cache.borrow_mut().put(key, rows.clone());
        rows
    }

    /// What the open level's rows depend on, when its source keeps them
    /// (3.32.0): None for the root, a group, a form, a field that names
    /// something, and a level whose source does not say.
    fn rows_key(&self) -> Option<rows::RowsKey> {
        let View::In {
            source,
            section,
            trail,
            ..
        } = &self.view
        else {
            return None;
        };
        if self.mode != Mode::Search {
            return None;
        }
        let stamp = self
            .registry
            .get(*source)?
            .rows_gen(&trail.path, *section)?;
        Some(rows::RowsKey {
            view: self.view.clone(),
            mode: self.mode,
            query: self.query.trim().to_string(),
            stamp,
        })
    }

    /// How many entries typed text at the open level is matched against
    /// (`Source::search_size`).
    fn level_size(&self) -> usize {
        match &self.view {
            View::In {
                source,
                section,
                trail,
                ..
            } => self
                .registry
                .get(*source)
                .map_or(0, |s| s.search_size(&trail.path, *section)),
            _ => 0,
        }
    }

    /// The rows, built now (`rows` keeps them when it can).
    fn build_rows(&self) -> Vec<Row> {
        self.rows_cache.borrow_mut().built += 1;
        let q = match self.mode {
            Mode::Search => self.query.trim(),
            // 3.29.0: Repos' save form shows its own rows.
            Mode::RepoSave => {
                return self
                    .registry
                    .repos
                    .as_ref()
                    .map(|r| r.save_rows(&self.query))
                    .unwrap_or_default();
            }
            Mode::SaveSecret { .. }
            | Mode::Rename { .. }
            | Mode::KeyName
            | Mode::KeyValue
            | Mode::GitText
            | Mode::WorkspaceName => "",
        };
        match &self.view {
            View::Root | View::Group { .. } if self.jump => self.jump_rows(),
            View::Root => root_rows(&self.registry, q),
            View::Group { id, .. } => root::group_rows(&self.registry, *id, q),
            View::In {
                source,
                section,
                trail,
                ..
            } => self
                .registry
                .get(*source)
                .map(|s| s.rows_at(&trail.path, *section, q))
                .unwrap_or_default(),
            View::Note { .. } | View::ImportCurl | View::EditSend => Vec::new(),
        }
    }

    /// 3.32.0: a big level's typed text (more than `rows::BIG_LEVEL`
    /// entries to search) is filtered on a worker, `rows::FILTER_PAUSE`
    /// after the last key; a newer text stops the one running. Its rows
    /// are kept when they land and are still what is typed.
    fn drive_filter(&mut self, ctx: &egui::Context) {
        if let Some((key, rows)) = self.filter_run.take() {
            self.filter_for = None;
            if self.rows_key().as_ref() == Some(&key) {
                self.rows_cache.borrow_mut().put(key, Rows::new(rows));
            }
        }
        let want = self
            .rows_key()
            .filter(|k| !k.query.is_empty() && self.rows_cache.borrow().get(k).is_none());
        let Some(key) = want else {
            self.filter_want = None;
            return;
        };
        let View::In {
            source,
            section,
            trail,
            ..
        } = &self.view
        else {
            return;
        };
        let (source, section, path) = (*source, *section, trail.path.clone());
        let size = self
            .registry
            .get(source)
            .map_or(0, |s| s.search_size(&path, section));
        if size <= rows::BIG_LEVEL {
            self.filter_want = None;
            return;
        }
        // Enter acts on what is typed: a pending filter is done now, on
        // the frame (one slow frame rather than the wrong row).
        if ctx.input(|i| i.key_pressed(Key::Enter)) {
            self.filter_want = None;
            self.filter_refused = Some(key.clone());
            if self.filter_run.busy() {
                self.filter_stop.store(true, Ordering::Relaxed);
            }
            let rows = Rows::new(self.build_rows());
            self.rows_cache.borrow_mut().put(key, rows);
            return;
        }
        let now = Instant::now();
        if self.filter_want.as_ref().is_none_or(|w| w.key != key) {
            self.filter_want = Some(rows::Want {
                key: key.clone(),
                since: now,
                size,
            });
        }
        let since = self.filter_want.as_ref().map_or(now, |w| w.since);
        let left = rows::FILTER_PAUSE.saturating_sub(now.saturating_duration_since(since));
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        if self.filter_run.busy() {
            // A newer text: the one running stops (its rows are dropped),
            // and this one starts when it has.
            if self.filter_for.as_ref() != Some(&key) {
                self.filter_stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        let Some(job) = self
            .registry
            .get(source)
            .and_then(|s| s.filter_job(&path, section, &key.query))
        else {
            // The source cannot hand it over: built on the frame.
            self.filter_want = None;
            self.filter_refused = Some(key);
            return;
        };
        self.filter_stop = Arc::new(AtomicBool::new(false));
        let stop = self.filter_stop.clone();
        #[cfg(test)]
        let gate = self.filter_gate.take();
        let for_key = key.clone();
        let repaint = ctx.clone();
        let started = self.filter_run.start(
            "pluck-filter",
            move || {
                #[cfg(test)]
                if let Some(g) = gate {
                    let _ = g.recv();
                }
                let t = Instant::now();
                let rows = job(&stop);
                let took = t.elapsed();
                if took >= frames::SLOW && !stop.load(Ordering::Relaxed) {
                    say!(
                        "panel: filtered {size} entries on a worker in {} ms",
                        took.as_millis()
                    );
                }
                (for_key, rows)
            },
            move || repaint.request_repaint(),
        );
        if started {
            self.filter_for = Some(key);
            self.rows_cache.borrow_mut().built += 1;
        } else {
            self.filter_want = None;
            self.filter_refused = Some(key);
        }
    }

    /// Switch to `view` with a fresh search. The Processes source re-runs
    /// `ps` on entry.
    fn enter_view(&mut self, view: View) {
        // Leaving (or replacing) the editor saves it; the Import curl form
        // and the command in it go.
        self.commit_note();
        if self.in_form()
            && let Some(h) = self.registry.http.as_mut()
        {
            h.close_form();
        }
        // The Edit and send form goes too, and what was typed in it.
        if self.edit_open()
            && let Some(h) = self.registry.http.as_mut()
        {
            h.close_edit_form();
        }
        // Repos' save form (3.29.0) goes with the view (a save under way
        // goes on, and says when it is done).
        if self.mode == Mode::RepoSave
            && let Some(r) = self.registry.repos.as_mut()
            && !r.save_running()
        {
            r.cancel_save();
        }
        // Folders' typing (a commit message) goes with the view.
        if self.mode == Mode::GitText {
            if let Some(f) = self.registry.folders.as_mut() {
                f.text_cancel();
                f.take_query_back();
            }
            self.mode = Mode::Search;
        }
        self.repo_typed = None;
        self.repos_enter_opens = None;
        self.jump = false;
        self.view = view;
        if let View::Note { id, .. } = self.view {
            let (label, body, mono) = id
                .and_then(notes::get)
                .map_or_else(Default::default, |n| (n.label, n.text, n.mono));
            self.note = NoteEdit::new(label, body);
            self.note.ed.mono = mono;
        }
        if let View::In {
            source: SourceId::Clipboard,
            section,
            ..
        } = self.view
        {
            CLIP_SECTION.store(section as u8, Ordering::Relaxed);
        }
        self.query.clear();
        self.mode = Mode::Search;
        self.value_shown = false;
        // A key edit does not follow to another view.
        for e in self.registry.editors_mut() {
            e.cancel_edit();
        }
        self.selected = 0;
        self.scroll_to_selected = true;
        self.focus_search = true;
        self.status = None;
        self.drop_detail();
        self.search_from = None;
        // 3.22.0: the first root shown says once that the menu is grouped.
        self.menu_note = self.view == View::Root && !self.cfg.seen_menu_322;
        if self.menu_note {
            self.cfg.seen_menu_322 = true;
            config::try_update(|c| c.seen_menu_322 = true);
            say!("panel: the grouped menu's note shown once");
        }
        let opened = self.open_source();
        if opened == Some(SourceId::Processes) {
            self.refresh_processes(false);
        }
        if opened == Some(SourceId::Apps)
            && let Some(a) = self.registry.apps.as_mut()
        {
            a.reload();
        }
        if opened == Some(SourceId::Tatami) {
            if let Some(t) = self.registry.tatami.as_mut() {
                t.cancel_move();
            }
            self.refresh_tatami(false);
        }
        if opened == Some(SourceId::Containers)
            && let Some(c) = self.registry.containers.as_mut()
        {
            c.reset();
            terminal::reap_in_background();
        }
        // A tree source drops what it loaded long ago, and (Unreleased)
        // frees the nodes nothing reaches any more.
        if let Some(id) = opened
            && let Some(s) = self.registry.get_mut(id)
            && s.is_tree()
        {
            s.on_open();
            self.compact_opened(id);
        }
    }

    // ───────────────────────── tree levels ─────────────────────────

    /// The open source when it is a tree.
    fn open_tree(&self) -> Option<SourceId> {
        self.open_source()
            .filter(|id| self.registry.get(*id).is_some_and(|s| s.is_tree()))
    }

    /// How many levels below its top the open source is.
    fn depth(&self) -> usize {
        self.view.trail().map_or(0, |t| t.path.len())
    }

    /// Enter or Right on a group: one level down, with a fresh search.
    fn descend(&mut self, child: usize) {
        let selected = self.search_from.take().unwrap_or(self.selected);
        let typed = std::mem::take(&mut self.query);
        if let View::In { trail, .. } = &mut self.view {
            trail.descend(child, selected, typed);
        }
        self.query.clear();
        self.selected = 0;
        self.scroll_to_selected = true;
        self.focus_search = true;
        self.status = None;
    }

    /// Enter or Right on `row`, a group: one level down. A Passwords login
    /// found by a root search (3.36.0) opens Passwords first, that login
    /// highlighted, then the entry under it.
    fn descend_row(&mut self, row: &Row, child: usize) {
        if !matches!(self.view, View::In { .. }) && row.source() == SourceId::Passwords {
            let id = match row {
                Row::Node { id, .. } => *id,
                _ => return,
            };
            self.enter_view(View::open(SourceId::Passwords, 0, true));
            if let Some(i) = self
                .rows()
                .iter()
                .position(|r| matches!(r, Row::Node { id: x, .. } if *x == id))
            {
                self.selected = i;
            }
        }
        self.descend(child);
    }

    /// Up one level, the selection put back. False at the source's top.
    fn ascend(&mut self) -> bool {
        let Some((selected, typed)) = (match &mut self.view {
            View::In { trail, .. } => trail.ascend(),
            _ => None,
        }) else {
            return false;
        };
        // Text put back is not a new search: the row stays highlighted.
        self.search_from = (!typed.trim().is_empty()).then_some(0);
        self.query = typed;
        self.selected = selected;
        self.scroll_to_selected = true;
        self.focus_search = true;
        self.status = None;
        true
    }

    /// In a tree source, typing remembers the highlighted row and starts
    /// at the first hit; clearing the search puts the row back.
    fn track_query(&mut self) {
        if self.open_tree().is_none() || !matches!(self.mode, Mode::Search) {
            self.search_from = None;
            return;
        }
        // Repos' list (unreleased): `/word` searches inside the highlighted
        // repository, so the list and its highlight stay as they are.
        if self.repos_list_search() {
            if let Some(s) = self.search_from.take() {
                self.selected = s;
                self.scroll_to_selected = true;
            }
            return;
        }
        let empty = self.query.trim().is_empty();
        match (self.search_from, empty) {
            (None, false) => {
                self.search_from = Some(self.selected);
                self.selected = 0;
                self.scroll_to_selected = true;
            }
            (Some(s), true) => {
                self.search_from = None;
                self.selected = s;
                self.scroll_to_selected = true;
            }
            _ => {}
        }
    }

    fn waker(&mut self, ctx: &egui::Context) -> sources::Waker {
        self.waker
            .get_or_insert_with(|| {
                let c = ctx.clone();
                Arc::new(move || c.request_repaint())
            })
            .clone()
    }

    /// Let tree sources load what the view shows (the open level, or the
    /// root's search), and take their footer messages.
    fn drive_trees(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let wake = self.waker(ctx);
        // While the field holds a name or a value it is not a search (a
        // Kludge value never reaches a source's query).
        let query = match self.mode {
            Mode::Search => self.query.trim().to_string(),
            _ => String::new(),
        };
        let ids: Vec<SourceId> = match &self.view {
            View::Root => self
                .registry
                .sources()
                .iter()
                .filter(|s| s.is_tree())
                .map(|s| s.id())
                .collect(),
            View::In { .. } => self.open_tree().into_iter().collect(),
            View::Group { .. } | View::Note { .. } | View::ImportCurl | View::EditSend => {
                Vec::new()
            }
        };
        let path = self
            .view
            .trail()
            .map(|t| t.path.clone())
            .unwrap_or_default();
        let at_root = self.view == View::Root;
        // 3.33.0: your Jira issues joining Stories keep the highlight on
        // its row.
        let keep = self.mine_keep();
        for id in ids {
            let Some(s) = self.registry.get_mut(id) else {
                continue;
            };
            if at_root {
                s.visit_root(&query, &wake);
            } else {
                s.visit(&path, &query, &wake);
                // A picker that loaded: its remembered place highlighted.
                if query.is_empty()
                    && let Some(row) = s.take_preselect(&path)
                {
                    self.selected = row;
                    self.scroll_to_selected = true;
                }
            }
            if let Some(msg) = s.take_status() {
                self.status = Some((msg, Instant::now()));
            }
        }
        // Issei's answer is in (3.25.0: a story's repos): its picker, or
        // the chooser.
        if self.open_source() == Some(SourceId::Issei)
            && self.detail.is_none()
            && let Some(nav) = self.registry.issei.as_mut().and_then(|i| i.take_nav())
        {
            match nav {
                sources::issei::Nav::Pick(n) => {
                    if let Some(i) = self.registry.issei.as_mut() {
                        i.set_picker(n);
                    }
                    self.descend(sources::issei::PICK);
                }
                sources::issei::Nav::Choose => self.descend(sources::issei::CHOOSE),
            }
        }
        if self
            .registry
            .issei
            .as_mut()
            .is_some_and(|i| i.take_mine_joined())
            && let Some((path, id)) = keep
            && self.view.trail().map(|t| &t.path) == Some(&path)
            && let Some(at) = self
                .rows()
                .iter()
                .position(|r| matches!(r, Row::Node { id: x, .. } if *x == id))
        {
            self.selected = at;
            self.scroll_to_selected = true;
        }
        // An import just went through: open the levels down to it.
        if self.open_source() == Some(SourceId::Http)
            && let Some((path, row)) = self.registry.http.as_mut().and_then(|k| k.take_jump())
            && let View::In { trail, .. } = &mut self.view
        {
            *trail = Trail {
                above: path.iter().map(|&i| (i, String::new())).collect(),
                path,
            };
            self.query.clear();
            self.search_from = None;
            self.selected = row;
            self.scroll_to_selected = true;
        }
        // Repos (3.29.0): a link's levels once its tree is in; the save
        // form once its destination is known.
        self.drive_repos();
        // 3.41.0: a search row's text search that came back without
        // results opens the page.
        self.drive_text_results(ctx);
        // A run or a go-to that reached Ply's window (3.22.1): the panel
        // hides, as losing the focus to it used to make it. Every tree's
        // flag is taken, so one from an earlier show never fires later.
        let mut landed = false;
        for id in [
            SourceId::Kludge,
            SourceId::Http,
            SourceId::Issei,
            SourceId::Folders,
        ] {
            if let Some(s) = self.registry.get_mut(id) {
                landed |= s.take_handoff();
            }
        }
        if landed && self.handoff {
            say!("panel: handed off to Ply; hiding");
            self.hide(ctx);
            return;
        }
        // A run view shown over another source still reports its end.
        if let Some(d) = &self.detail
            && Some(d.source) != self.open_source()
            && let Some(msg) = self
                .registry
                .get_mut(d.source)
                .and_then(|s| s.take_status())
        {
            self.status = Some((msg, Instant::now()));
        }
        // A key's value arrived (Kludge, Issei): edit it in the search field.
        if self.mode == Mode::Search
            && let Some(got) = self.editor_mut().and_then(|e| e.take_edit_value())
        {
            match got {
                Ok(v) => {
                    // What was typed goes back after (a link, 3.24.0).
                    let typed = std::mem::replace(&mut self.query, v);
                    if let Some(e) = self.editor_mut() {
                        e.keep_query(typed);
                    }
                    self.mode = Mode::KeyValue;
                    self.value_shown = false;
                    self.focus_search = true;
                    self.status = None;
                }
                Err(e) => self.status = Some((e, Instant::now())),
            }
        }
    }

    /// While Issei's `story find @me` is out (3.33.0) and Issei is open:
    /// the level and the id of the highlighted row, to keep it highlighted
    /// when the issues join Stories.
    fn mine_keep(&self) -> Option<(Vec<usize>, u64)> {
        if self.open_source() != Some(SourceId::Issei)
            || !self.registry.issei.as_ref()?.mine_waiting()
        {
            return None;
        }
        let path = self.view.trail()?.path.clone();
        match self.rows().get(self.selected)? {
            Row::Node { id, .. } if *id != sources::issei::INFO_ID => Some((path, *id)),
            _ => None,
        }
    }

    /// Show `id`'s detail view (its source starts loading it).
    fn open_detail(&mut self, ctx: &egui::Context, source: SourceId, id: u64) {
        if self.detail != Some(OpenDetail { source, id }) {
            self.drop_detail();
        }
        let wake = self.waker(ctx);
        if let Some(s) = self.registry.get_mut(source) {
            s.open_detail(id, &wake);
        }
        self.detail = Some(OpenDetail { source, id });
        self.detail_offset = 0.0;
        self.detail_max = 0.0;
        self.detail_rows = self.applied.map(|(_, rows, _)| rows);
        // A run view opens at its last line and follows it.
        self.detail_run = self
            .detail_content()
            .is_some_and(|d| matches!(d.body, sources::Body::Rich { run: Some(_), .. }));
        self.detail_follow = self.detail_run;
        self.detail_scroll = (!self.detail_run).then_some(0.0);
    }

    fn close_detail(&mut self) {
        self.drop_detail();
        self.focus_search = true;
    }

    /// Esc or Left in a detail: back to its list, or, for a view an entry
    /// opened at once (3.22.0: Check tools), back to the menu.
    fn leave_detail(&mut self, ctx: &egui::Context) {
        let at_start = self.depth() == 0
            && self.open_source() == Some(SourceId::Kludge)
            && self.registry.kludge.as_ref().and_then(|k| k.start_detail())
                == self.detail.as_ref().map(|d| d.id);
        self.close_detail();
        if at_start {
            if self.opened_from_root() {
                self.go_root();
            } else {
                self.hide(ctx);
            }
        }
    }

    /// The detail goes: masked again, and its source drops what it held
    /// for it (a token, a revealed request, a secret's value).
    fn drop_detail(&mut self) {
        self.revealed = false;
        if let Some(d) = self.detail.take()
            && let Some(s) = self.registry.get_mut(d.source)
        {
            s.close_detail(d.id);
        }
    }

    /// The open detail's content.
    fn detail_content(&self) -> Option<sources::Detail> {
        let d = self.detail.as_ref()?;
        self.registry.get(d.source)?.detail(d.id)
    }

    /// Something only Kludge's tree does (Kludge's menu, or HTTP's: `sid`).
    fn kludge_op(&mut self, ctx: &egui::Context, sid: SourceId, op: sources::kludge::Op) {
        use sources::kludge::Op;
        let wake = self.waker(ctx);
        let Some(k) = self.registry.kludge_of_mut(sid) else {
            return;
        };
        match op {
            Op::Run(n) => {
                if let Some(id) = k.start_run(n, &wake) {
                    self.open_detail(ctx, sid, id);
                }
            }
            Op::Link(n) => {
                if let Some(id) = k.start_linked(n, &wake) {
                    self.open_detail(ctx, sid, id);
                }
            }
            Op::EditSend(n) => match k.begin_edit_send(n, &wake) {
                Ok(()) => self.open_edit_form(),
                Err(e) => self.status = Some((e, Instant::now())),
            },
            Op::SetRunprovider(path) => {
                let profile = k.profile_name();
                self.cfg
                    .http_runprovider
                    .insert(profile.clone(), path.clone());
                let all = self.cfg.http_runprovider.clone();
                k.set_runprovider(&all);
                config::try_update(|c| {
                    c.http_runprovider.insert(profile, path.clone());
                });
                say!("http: providers send the runprovider request picked");
                self.ascend();
                self.status = Some(("Providers send it now".into(), Instant::now()));
            }
            Op::EditKey(n) => {
                if let Some(msg) = k.begin_edit(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            Op::LastRun(n) => {
                if k.has_run(n) {
                    self.open_detail(ctx, sid, sources::kludge::RUN_ID | n as u64);
                }
            }
            Op::FetchAll => k.fetch_all(&wake),
            Op::ImportForm => self.open_import_form(ctx, None),
            // 3.24.0: Import from a link…
            Op::ImportLink(n) => {
                if let Some(msg) = k.import_link(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            Op::LinkToken(n) => {
                k.begin_link_token(n);
            }
            Op::OpenCollection(c) => {
                k.jump_to(c);
                // HTTP's Collections (loading again) until it is found.
                if let Some(h) = k.http_index()
                    && let View::In { trail, .. } = &mut self.view
                {
                    *trail = Trail {
                        path: vec![h],
                        above: vec![(h, String::new())],
                    };
                }
                self.query.clear();
                self.search_from = None;
                self.selected = 0;
            }
            Op::Ask => {
                // The root's row: Code › Ask on what was typed there.
                let typed = self.query.trim().to_string();
                self.open_entry(ctx, root::EntryId::Ask, Some((GroupId::Code, true)));
                self.query = typed;
                self.search_from = None;
                self.selected = 0;
            }
            Op::More(n) => k.more_rows(n, &wake),
            // 3.32.0: S3's `More keys may follow` row.
            Op::S3Whole(n) => k.list_s3_whole(n, &wake),
            // 3.26.0: Export a collection…
            Op::Export(n) => {
                if let Some(msg) = k.export(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            Op::Pick { argv, root } => {
                k.set_picker(argv, root);
                self.drop_detail();
                self.descend(sources::kludge::PICK);
            }
            // `ply run` raises Ply's window: once it has, the panel hides.
            Op::RunIn(n) => {
                if k.run_in(n, &wake) {
                    self.handoff = true;
                    self.ascend();
                }
            }
            Op::RunTyped { of, place } => {
                if k.run_at(of, place, &wake) {
                    self.handoff = true;
                    self.ascend();
                }
            }
            Op::TypeInto {
                session,
                attached,
                argv,
            } => self.type_into(ctx, session, attached, argv, "kludge"),
            Op::SetProfile(p) => {
                k.set_profile(&p);
                // Kludge's Cloud and HTTP each keep their own (3.18.0).
                if sid == SourceId::Http {
                    self.cfg.http_profile = p.clone();
                    config::try_update(|c| c.http_profile = p.clone());
                } else {
                    self.cfg.kludge_profile = p.clone();
                    config::try_update(|c| c.kludge_profile = p.clone());
                }
                let shown = if p.is_empty() {
                    "Kludge's active profile".to_string()
                } else {
                    format!("profile {p}")
                };
                say!("{}: using {shown}", sid.log_name());
                // Back to the top, where the Profile row names it.
                if let View::In { trail, .. } = &mut self.view {
                    *trail = Trail::default();
                }
                self.query.clear();
                self.selected = 0;
                self.scroll_to_selected = true;
                self.status = Some((format!("using {shown}"), Instant::now()));
            }
        }
    }

    /// Ctrl+Shift+e on an HTTP request (3.19.0): Kludge's HTTP tab on it
    /// (7.4.0; before, the tab) where the place picker says.
    fn open_request_in_kludge(&mut self, ctx: &egui::Context, id: u64) {
        let Some((op, older)) = self.registry.http.as_ref().and_then(|h| h.open_request(id)) else {
            return;
        };
        self.kludge_op(ctx, SourceId::Http, op);
        if let Some(o) = older {
            self.say(o);
        }
    }

    /// Open Kludge, Open Issei: hide, then type `argv` into Ply session
    /// `session` (`terminal::type_into`) and bring Plyterm forward.
    fn type_into(
        &mut self,
        ctx: &egui::Context,
        session: String,
        attached: bool,
        argv: Vec<String>,
        log: &'static str,
    ) {
        let inst = terminal::Installed::detect();
        self.hide(ctx);
        std::thread::spawn(
            move || match terminal::type_into(&inst, &session, attached, &argv) {
                Ok(()) => say!("{log}: typed into Ply session {session}"),
                Err(e) => say!("{log}: Ply session {session}: {e}"),
            },
        );
    }

    /// Something only Issei does.
    fn issei_op(&mut self, ctx: &egui::Context, op: sources::issei::Op) {
        use sources::issei::Op;
        let wake = self.waker(ctx);
        let Some(i) = self.registry.issei.as_mut() else {
            return;
        };
        match op {
            Op::Run(n) | Op::Force(n) => {
                let force = matches!(op, Op::Force(_));
                if let Some(id) = i.start_run(n, force, &wake) {
                    self.open_detail(ctx, SourceId::Issei, id);
                }
            }
            Op::LastRun(n) => {
                if i.has_run(n) {
                    self.open_detail(ctx, SourceId::Issei, sources::issei::RUN_ID | n as u64);
                }
            }
            Op::EditKey(n) => {
                if let Some(msg) = i.begin_edit(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            Op::TypeInto {
                session,
                attached,
                argv,
            } => self.type_into(ctx, session, attached, argv, "issei"),
            Op::Pick(n) => {
                i.set_picker(n);
                self.drop_detail();
                self.descend(sources::issei::PICK);
            }
            Op::RunIn(n) => {
                let r = i.run_in(n, &wake);
                self.ran_in(ctx, r);
            }
            Op::RunTyped { of, place } => {
                let r = i.run_at(of, place, &wake);
                self.ran_in(ctx, r);
            }
            Op::SetPolicy(n) => {
                if let Some(msg) = i.set_policy(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            // 3.25.0: Shift+Enter on a Run row, Enter in its chooser.
            Op::Debug { row } => match i.debug(row, &wake) {
                sources::issei::DebugGo::Choose => {
                    self.drop_detail();
                    self.descend(sources::issei::CHOOSE);
                }
                sources::issei::DebugGo::Started => self.handoff = true,
                sources::issei::DebugGo::Wait => {}
            },
            Op::DebugStart { row } => {
                if i.debug_start(row, &wake) == sources::issei::DebugGo::Started {
                    self.handoff = true;
                    self.ascend();
                }
            }
            Op::Branch(n) => {
                if let Some(msg) = i.branch(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            // 3.26.0: a person's Jira issues, a key added to Stories.
            Op::Find(n) => {
                i.set_finder(n);
                self.drop_detail();
                self.descend(sources::issei::FIND);
            }
            Op::AddStory(n) => {
                if let Some(msg) = i.add_story(n, &wake) {
                    self.status = Some((msg, Instant::now()));
                }
            }
            // 3.33.0: Stories' `Jira: …` row (exit 3): Token › Settings.
            Op::JiraSettings => {
                let Some(path) = i.settings_path() else {
                    return;
                };
                self.drop_detail();
                if let View::In { trail, .. } = &mut self.view {
                    *trail = Trail {
                        above: path.iter().map(|&i| (i, String::new())).collect(),
                        path,
                    };
                }
                self.query.clear();
                self.search_from = None;
                self.selected = 0;
                self.scroll_to_selected = true;
                self.focus_search = true;
                self.status = None;
            }
            // 3.24.0: Enter or Ctrl+t on a Run row.
            // 3.49.0: no "where should this run?": its tab in Ply session
            // `issei` (or the tab running it already).
            Op::Launch { row, test } => match i.launch_row(row, test, &wake) {
                sources::issei::RowLaunch::InPly => self.handoff = true,
                sources::issei::RowLaunch::Show(id) => self.open_detail(ctx, SourceId::Issei, id),
                sources::issei::RowLaunch::Wait => {}
            },
            // 3.49.0: Sync dependencies, in its tab.
            Op::Sync(n) => {
                if i.sync(n, &wake) == sources::issei::RowLaunch::InPly {
                    self.handoff = true;
                }
            }
            // 3.50.0: a make target, in its tab. 3.52.0: here in the
            // panel, its run view (the panel stays); Shift+Enter in its
            // tab (or a run of it in Ply: gone to).
            Op::Make(n) => match i.make(n, &wake) {
                sources::issei::RowLaunch::InPly => self.handoff = true,
                sources::issei::RowLaunch::Show(id) => self.open_detail(ctx, SourceId::Issei, id),
                sources::issei::RowLaunch::Wait => {}
            },
            Op::MakeInPly(n) => match i.make_in_ply(n, &wake) {
                sources::issei::RowLaunch::InPly => self.handoff = true,
                sources::issei::RowLaunch::Show(id) => self.open_detail(ctx, SourceId::Issei, id),
                sources::issei::RowLaunch::Wait => {}
            },
            Op::Show(id) => self.open_detail(ctx, SourceId::Issei, id),
        }
    }

    /// What Enter on an Issei place did: out of the picker, and Here in
    /// Pluck's run starts and shows.
    fn ran_in(&mut self, ctx: &egui::Context, r: sources::issei::RunIn) {
        use sources::issei::RunIn;
        match r {
            RunIn::Wait => {}
            // In Ply (a run, or a go to its pane): hides once Ply has it.
            RunIn::Started => {
                self.handoff = true;
                self.ascend();
            }
            RunIn::Here(of) => {
                // A prod launch's first press stays in the picker (its
                // second `Enter` on Here starts it).
                let wake = self.waker(ctx);
                if let Some(id) = self
                    .registry
                    .issei
                    .as_mut()
                    .and_then(|i| i.start_run(of, false, &wake))
                {
                    self.ascend();
                    self.open_detail(ctx, SourceId::Issei, id);
                }
            }
        }
    }

    /// Something only Artifactory does.
    fn artifactory_op(&mut self, ctx: &egui::Context, op: sources::artifactory::Op) {
        use sources::artifactory::Op;
        let Some(a) = self.registry.artifactory.as_mut() else {
            return;
        };
        match op {
            Op::EditCredentials => {
                if let Some(msg) = a.begin_edit() {
                    self.status = Some((msg, Instant::now()));
                }
            }
            Op::Refresh => {
                let msg = a.refresh();
                self.status = Some((msg, Instant::now()));
            }
            Op::Settings => {
                self.hide(ctx);
                crate::open_settings();
            }
        }
    }

    /// Something only the Browser does (3.22.0): a footer line, or hide
    /// (no focus hand-back: Ermine raises its window) and run it on a
    /// thread.
    fn browser_op(&mut self, ctx: &egui::Context, op: sources::browser::Op) {
        use sources::browser::Op;
        let Some(b) = self.registry.browser.as_ref() else {
            return;
        };
        match op {
            Op::Say(msg) => self.status = Some((msg, Instant::now())),
            // 3.41.0: a Google search as text, in the panel.
            Op::Results { engine, typed } => self.open_text_results(engine, &typed),
            // 3.32.0: a full pull request list's search on GitHub.
            Op::SearchGithub { list, words } => {
                let wake = self.waker(ctx);
                if let Some(msg) = self
                    .registry
                    .browser
                    .as_mut()
                    .and_then(|b| b.search_github(list, &words, &wake))
                {
                    self.status = Some((msg, Instant::now()));
                }
            }
            op => {
                let d = b.driver();
                self.hide(ctx);
                std::thread::spawn(move || match d.run(&op) {
                    Ok(_) => {}
                    Err(e) => say!("browser: {e}"),
                });
            }
        }
    }

    /// Ctrl+r in a tree source: load the level again.
    fn reload_level(&mut self) {
        let Some(id) = self.open_tree() else {
            return;
        };
        let path = self
            .view
            .trail()
            .map(|t| t.path.clone())
            .unwrap_or_default();
        if let Some(s) = self.registry.get_mut(id) {
            s.reload(&path);
        }
    }

    /// Open `id` from the root.
    fn drill(&mut self, id: SourceId) {
        let section = if id == SourceId::Clipboard {
            clip_section()
        } else {
            0
        };
        self.enter_view(View::open(id, section, true));
    }

    /// Enter on a main-menu row (3.22.0): a group's members, or what an
    /// entry opens (from `group`, when it is in one).
    fn open_node(&mut self, ctx: &egui::Context, node: Node) {
        let from = match self.view {
            View::Group { id, from_root } => Some((id, from_root)),
            _ => None,
        };
        match node {
            Node::Group(id) => self.enter_view(View::Group {
                id,
                from_root: true,
            }),
            Node::Entry(id) => {
                // A search hit opens as if from its group.
                let group = from.or_else(|| root::group_holding(id).map(|g| (g, true)));
                self.open_entry(ctx, id, group);
            }
        }
    }

    /// Open entry `id`: its source (Kludge at its node), or Settings.
    fn open_entry(
        &mut self,
        ctx: &egui::Context,
        id: root::EntryId,
        group: Option<(GroupId, bool)>,
    ) {
        let (source, start) = match root::entry_of(id).target {
            root::Target::Settings => {
                self.hide(ctx);
                crate::open_settings();
                return;
            }
            root::Target::Source(s) => (s, None),
            root::Target::At(s, st) => (s, Some(st)),
        };
        if let Some(st) = start
            && !self
                .registry
                .get_mut(source)
                .is_some_and(|s| s.enter_at(st))
        {
            return;
        }
        let section = if source == SourceId::Clipboard {
            clip_section()
        } else {
            0
        };
        self.enter_view(View::In {
            source,
            section,
            from_root: true,
            trail: Trail::default(),
            group,
        });
        // Check tools is a view, not a list: shown at once.
        if start.is_some()
            && let Some(d) = self.registry.kludge.as_ref().and_then(|k| k.start_detail())
        {
            self.open_detail(ctx, source, d);
        }
    }

    /// The main-menu row a view came from (its entry, or its group).
    fn came_from(&self) -> Option<Node> {
        match &self.view {
            View::Group { id, .. } => Some(Node::Group(*id)),
            View::In { source, .. } => {
                let start = match source {
                    SourceId::Kludge => self.registry.kludge.as_ref().and_then(|k| k.start()),
                    _ => None,
                };
                root::entry_for(*source, start).map(Node::Entry)
            }
            _ => None,
        }
    }

    /// Back up one menu level (3.22.0): a member to its group, a group or a
    /// direct entry to the root, with where we came from highlighted.
    fn go_root(&mut self) {
        let came = self.came_from();
        let up = match &self.view {
            View::In {
                group: Some((g, from_root)),
                ..
            } => View::Group {
                id: *g,
                from_root: *from_root,
            },
            _ => View::Root,
        };
        self.enter_view(up);
        if let Some(node) = came {
            self.selected = self
                .rows()
                .iter()
                .position(|r| match (r, node) {
                    (Row::Menu { node: n, .. }, _) => *n == node,
                    _ => false,
                })
                .unwrap_or(0);
        }
    }

    fn switch_section(&mut self, section: usize) {
        if let View::In {
            source,
            section: cur,
            ..
        } = &mut self.view
            && *cur != section
        {
            *cur = section;
            if *source == SourceId::Clipboard {
                CLIP_SECTION.store(section as u8, Ordering::Relaxed);
            }
            self.selected = 0;
            self.scroll_to_selected = true;
        }
        self.focus_search = true;
    }

    /// Re-run `ps` now (on its thread: `drive_lists` starts it, after
    /// the one running, if any). With `keep`, the highlight stays on the
    /// same process when the result lands and it is still there.
    fn refresh_processes(&mut self, keep: bool) {
        self.processes_at = None;
        self.ps_keep = keep;
    }

    /// Take the `ps` and Tatami results that landed, and start the ones
    /// due (3.31.3: the commands run on worker threads, never here).
    fn drive_lists(&mut self, ctx: &egui::Context) {
        if let Some(listed) = self.ps_run.take() {
            let pid = if self.ps_keep {
                self.rows().get(self.selected).and_then(Row::pid)
            } else {
                None
            };
            self.ps_keep = true;
            self.registry.processes.apply(listed);
            if let Some(pid) = pid
                && let Some(i) = self.rows().iter().position(|r| r.pid() == Some(pid))
            {
                self.selected = i;
            }
        }
        if let Some(listed) = self.tatami_run.take() {
            let handle = if self.tatami_keep {
                self.rows().get(self.selected).and_then(Row::tatami_handle)
            } else {
                None
            };
            self.tatami_keep = true;
            if let Some(t) = self.registry.tatami.as_mut() {
                t.apply(listed);
            }
            if let Some(h) = handle
                && let Some(i) = self
                    .rows()
                    .iter()
                    .position(|r| r.tatami_handle() == Some(h))
            {
                self.selected = i;
            }
        }
        // A workspace command ended: Tatami's line, and the list again
        // (the highlight kept on its window, if it was on one).
        if let Some(msg) = self.tatami_cmd.take() {
            self.status = Some((msg, Instant::now()));
            self.refresh_tatami(true);
        }
        if self.processes_due() {
            let list = self.registry.processes.lister();
            let wake = self.waker(ctx);
            self.ps_run.start("ps", move || list(), move || wake());
            self.processes_at = Some(Instant::now());
        }
        if self.tatami_due()
            && let Some(list) = self.registry.tatami.as_ref().map(|t| t.lister())
        {
            let wake = self.waker(ctx);
            self.tatami_run
                .start("tatami-list", move || list(), move || wake());
            self.tatami_at = Some(Instant::now());
        }
    }

    /// `ps` is due: every `PROCESS_REFRESH` while Processes is open, and
    /// at the root while a search is typed (its hits include processes;
    /// an empty root lists only the sources, so showing it runs no `ps`);
    /// never while one still runs.
    fn processes_due(&self) -> bool {
        let wanted = match self.view {
            View::Root => !self.query.trim().is_empty(),
            View::In { source, .. } => source == SourceId::Processes,
            View::Group { .. } | View::Note { .. } | View::ImportCurl | View::EditSend => false,
        };
        self.visible
            && wanted
            && !self.ps_run.busy()
            && self
                .processes_at
                .is_none_or(|t| t.elapsed() >= PROCESS_REFRESH)
    }

    /// Re-list Tatami's windows now (on its thread, as `refresh_processes`),
    /// keeping the highlight on the same window (with `keep`) when the
    /// result lands and it is still there.
    fn refresh_tatami(&mut self, keep: bool) {
        self.tatami_at = None;
        self.tatami_keep = keep;
    }

    /// The windows are due for a re-list: as for `ps` (`processes_due`).
    fn tatami_due(&self) -> bool {
        let wanted = match self.view {
            View::Root => !self.query.trim().is_empty(),
            View::In { source, .. } => source == SourceId::Tatami,
            View::Group { .. } | View::Note { .. } | View::ImportCurl | View::EditSend => false,
        };
        self.visible
            && wanted
            && self.registry.tatami.is_some()
            && !self.tatami_run.busy()
            && self
                .tatami_at
                .is_none_or(|t| t.elapsed() >= PROCESS_REFRESH)
    }

    /// Hide (no focus hand-back: Tatami moves the focus), then focus the
    /// window and do the follow-up on a worker thread.
    fn tatami_action(&mut self, ctx: &egui::Context, handle: u64, then: TatamiThen) {
        let Some(cli) = self.registry.tatami.as_ref().map(|t| t.cli()) else {
            return;
        };
        if let Some(t) = self.registry.tatami.as_mut() {
            t.cancel_move();
        }
        self.hide(ctx);
        std::thread::spawn(move || {
            // Let the hide land before the focus moves.
            std::thread::sleep(Duration::from_millis(40));
            sources::tatami::act(&cli, handle, then);
        });
    }

    /// Run a Tatami workspace command (`workspace-new`, `rename-workspace`,
    /// `delete-workspace`) on its worker thread, the panel staying up:
    /// `drive_lists` shows Tatami's answer and lists again when it lands.
    fn tatami_command(&mut self, ctx: &egui::Context, args: Vec<String>) {
        let Some(cli) = self.registry.tatami.as_ref().map(|t| t.cli()) else {
            return;
        };
        let wake = self.waker(ctx);
        let line = args.join(" ");
        let started = self.tatami_cmd.start(
            "tatami-cmd",
            move || sources::tatami::run_command(&cli, &args),
            move || wake(),
        );
        let msg = if started {
            format!("tatami {line}…")
        } else {
            "Tatami is still on the last command; try again in a moment".to_string()
        };
        self.status = Some((msg, Instant::now()));
    }

    // ───────────────────────── containers ─────────────────────────

    /// Keep the containers worker listing while its rows can be seen (the
    /// source is open, or a root search may hit them), take in what it
    /// sent, and keep the highlight on the same container.
    fn drive_containers(&mut self, ctx: &egui::Context) {
        if self.registry.containers.is_none() {
            return;
        }
        let shown = match self.view {
            View::Root => !self.query.trim().is_empty(),
            View::In { source, .. } => source == SourceId::Containers,
            View::Group { .. } | View::Note { .. } | View::ImportCurl | View::EditSend => false,
        };
        let keep = if shown {
            self.rows().get(self.selected).and_then(Row::container_row)
        } else {
            None
        };
        let show_all = self.cfg.containers_show_all;
        let wanted = self.visible && shown;
        let Some(c) = self.registry.containers.as_mut() else {
            return;
        };
        if c.show_all != show_all {
            c.set_show_all(show_all);
        }
        let repaint = ctx.clone();
        c.watch(wanted, move || Arc::new(move || repaint.request_repaint()));
        if let Some(msg) = c.receive().pop() {
            self.status = Some((msg, Instant::now()));
        }
        if !shown {
            return;
        }
        let rows = self.rows();
        if let Some(id) = keep
            && let Some(i) = rows.iter().position(|r| r.container_row() == Some(id))
        {
            self.selected = i;
        }
        // The dim "no running containers" line is not something to pick.
        if rows.get(self.selected).and_then(Row::container_row) == Some(INFO_ROW)
            && self.selected + 1 < rows.len()
        {
            self.selected += 1;
        }
    }

    /// Ctrl+a in Containers: list stopped containers too, or not. Saved,
    /// so it sticks across opens and restarts.
    fn toggle_show_all(&mut self) {
        let on = !self.cfg.containers_show_all;
        self.cfg.containers_show_all = on;
        config::update(|c| c.containers_show_all = on);
        if let Some(c) = self.registry.containers.as_mut() {
            c.set_show_all(on);
        }
        let msg = if on { "showing all" } else { "showing running" };
        self.status = Some((msg.into(), Instant::now()));
        say!("containers: {msg}");
    }

    /// A container key: stop and start run on a thread and the panel stays
    /// open; a shell, logs or the machine's ssh open in a terminal, after
    /// the panel hides (no focus hand-back: the terminal takes it).
    fn container_op(&mut self, ctx: &egui::Context, op: ContainerOp) {
        let Some(c) = self.registry.containers.as_ref() else {
            return;
        };
        match &op {
            ContainerOp::Stop { name, .. } | ContainerOp::Start { name, .. } => {
                let verb = if matches!(op, ContainerOp::Stop { .. }) {
                    "stopping"
                } else {
                    "starting"
                };
                self.status = Some((format!("{verb} {name}…"), Instant::now()));
                c.act(op);
            }
            _ => {
                let Some((title, argv)) = op.terminal_command(c.engines()) else {
                    return;
                };
                match terminal::resolve(&self.cfg.terminal) {
                    Err(e) => {
                        say!("containers: {title}: {e}");
                        self.status = Some((e, Instant::now()));
                    }
                    Ok((kind, inst)) => {
                        self.hide(ctx);
                        std::thread::spawn(move || {
                            match terminal::open(kind, &inst, &title, &argv) {
                                Ok(w) => say!("containers: {title} opened in {w}"),
                                Err(e) => say!("containers: {title}: {e}"),
                            }
                        });
                    }
                }
            }
        }
    }

    /// Apps' row `id` (3.38.0, Linux): start it detached, or in Ply for a
    /// `Terminal=true` entry, and hide. A failure stays in the footer.
    fn start_app(&mut self, ctx: &egui::Context, id: u64) {
        use crate::sources::apps::{self, Launch};
        let Some(launch) = self.registry.apps.as_ref().and_then(|a| a.launch_of(id)) else {
            return;
        };
        match launch {
            Launch::Run(argv) => match apps::spawn_window(&argv) {
                Ok(()) => {
                    say!("apps: started {}", argv.join(" "));
                    self.hide(ctx);
                }
                Err(e) => {
                    say!("apps: {e}");
                    self.status = Some((e, Instant::now()));
                }
            },
            Launch::InTerminal { title, argv } => match terminal::resolve(&self.cfg.terminal) {
                Err(e) => {
                    say!("apps: {title}: {e}");
                    self.status = Some((e, Instant::now()));
                }
                Ok((kind, inst)) => {
                    self.hide(ctx);
                    std::thread::spawn(move || match terminal::open(kind, &inst, &title, &argv) {
                        Ok(w) => say!("apps: {title} opened in {w}"),
                        Err(e) => say!("apps: {title}: {e}"),
                    });
                }
            },
        }
    }

    // ───────────────────────── jump keys ─────────────────────────

    /// Jump mode on (3.35.0): the jump rows, the first highlighted.
    fn start_jump(&mut self) {
        self.jump = true;
        self.selected = 0;
        self.scroll_to_selected = true;
        say!("panel: jump mode");
    }

    /// The jump rows: each present jump with a letter (`jump_keys`).
    fn jump_rows(&self) -> Vec<Row> {
        root::jumps(&self.registry, &self.cfg.jump_keys)
            .into_iter()
            .map(|(letter, index)| Row::Jump { letter, index })
            .collect()
    }

    /// Jump mode's keys (3.35.0, plan `docs/plans/yoink-2.0.md`, Design
    /// 9b): on the main menu or a group, `Space` with nothing typed starts
    /// it (a space in typed text is a space); in it, a letter opens its
    /// entry and `Esc` leaves. Up, Down and Enter work on its rows as on
    /// any list. True when a key was taken.
    fn handle_jump_keys(&mut self, ctx: &egui::Context) -> bool {
        let on_menu =
            matches!(self.view, View::Root | View::Group { .. }) && self.mode == Mode::Search;
        if !on_menu {
            self.jump = false;
            return false;
        }
        if !self.jump {
            if self.query.is_empty()
                && ctx.input_mut(|i| {
                    let had = i.consume_key(Modifiers::NONE, Key::Space)
                        || i.consume_key(Modifiers::SHIFT, Key::Space);
                    if had {
                        i.events
                            .retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
                    }
                    had
                })
            {
                self.start_jump();
                return true;
            }
            return false;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.jump = false;
            self.selected = 0;
            return true;
        }
        // Typed text never reaches the field in jump mode.
        let typed = ctx.input_mut(|i| {
            let mut t = String::new();
            i.events.retain(|e| match e {
                egui::Event::Text(s) => {
                    t.push_str(s);
                    false
                }
                _ => true,
            });
            t
        });
        let Some(c) = typed.chars().find(|c| !c.is_whitespace()) else {
            return false;
        };
        let c = c.to_ascii_lowercase();
        match root::jumps(&self.registry, &self.cfg.jump_keys)
            .into_iter()
            .find(|&(l, _)| l == c)
        {
            Some((_, i)) => self.jump_to(ctx, i),
            None => self.status = Some((format!("no jump key {c}"), Instant::now())),
        }
        true
    }

    /// Open jump `i`: its entry (from its group, so Left and Esc go back
    /// there), then its child (Cloud › DynamoDB) or its engine.
    fn jump_to(&mut self, ctx: &egui::Context, i: usize) {
        let Some(j) = root::JUMPS.get(i).copied() else {
            return;
        };
        self.jump = false;
        self.query.clear();
        if let Some(b) = self.registry.browser.as_mut() {
            b.prefer_engine(None);
        }
        say!("panel: jump to {}", j.label);
        let group = root::group_holding(j.entry).map(|g| (g, true));
        self.open_entry(ctx, j.entry, group);
        match j.then {
            root::Then::Open => {}
            root::Then::Child(label) => {
                let child = self.rows().iter().find_map(|r| match r {
                    Row::Node {
                        text,
                        child: Some(c),
                        ..
                    } if text == label => Some(*c),
                    _ => None,
                });
                match child {
                    Some(c) => self.descend(c),
                    None => self.status = Some((format!("{label} is not here"), Instant::now())),
                }
            }
            root::Then::Engine(name) => {
                if let Some(b) = self.registry.browser.as_mut() {
                    b.prefer_engine(Some(name));
                }
            }
        }
    }

    // ───────────────────────── passwords ─────────────────────────

    /// `Ctrl+u` and `Ctrl+o` on a Passwords login (3.35.0), inside
    /// Passwords or on a root search hit; `Ctrl+e` on a field of an open
    /// entry (3.36.0): reveal it in place, or hide it again (`Ctrl+r` is
    /// the tree's reload).
    fn passwords_chords(
        &mut self,
        ctx: &egui::Context,
        row: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
    ) -> bool {
        let Some(
            row @ Row::Node {
                source: SourceId::Passwords,
                dim: false,
                ..
            },
        ) = row
        else {
            return false;
        };
        if self.open_source() == Some(SourceId::Passwords) && chord(Key::E) {
            let wake = self.waker(ctx);
            if let Some(p) = self.registry.passwords.as_mut() {
                p.toggle_reveal(row, &wake);
            }
            return true;
        }
        let Some(p) = self.registry.passwords.as_ref() else {
            return false;
        };
        let op = if chord(Key::U) {
            p.username_op(row)
        } else if chord(Key::O) {
            p.site_op(row)
        } else {
            return false;
        };
        if let Some(op) = op {
            self.passwords_op(ctx, op);
        }
        true
    }

    /// Something only Passwords does (3.35.0, plan
    /// `docs/plans/yoink-2.0.md`). The panel hides first and Yoink runs on
    /// a thread, as a clipboard secret's paste does; a value is read from
    /// `yoink`'s stdout and goes straight into `paste`, never the log.
    fn passwords_op(&mut self, ctx: &egui::Context, op: sources::passwords::Op) {
        use sources::passwords::{self as pw, Op};
        let Some(p) = self.registry.passwords.as_ref() else {
            return;
        };
        let r = p.runner();
        let pastes = self.pastes;
        match op {
            Op::Say(msg) => self.status = Some((msg, Instant::now())),
            Op::Unlock => {
                let argv = p.unlock_argv();
                match terminal::resolve(&self.cfg.terminal) {
                    Err(e) => {
                        say!("yoink: store unlock: {e}");
                        self.status = Some((e, Instant::now()));
                    }
                    Ok((kind, inst)) => {
                        if let Some(p) = self.registry.passwords.as_mut() {
                            p.forget();
                        }
                        self.hide(ctx);
                        std::thread::spawn(move || {
                            match terminal::open(kind, &inst, pw::UNLOCK_TITLE, &argv) {
                                Ok(w) => say!("yoink: store unlock opened in {w}"),
                                Err(e) => say!("yoink: store unlock: {e}"),
                            }
                        });
                    }
                }
            }
            Op::Copy { id, field } => {
                self.hide(ctx);
                std::thread::spawn(move || match pw::reveal(r.as_ref(), &id, field) {
                    Ok(v) => (pastes.secret)(v, true),
                    Err(e) => say!("yoink: not copied: {e}"),
                });
            }
            Op::Username { username } => {
                self.hide(ctx);
                std::thread::spawn(move || (pastes.text)(username, true));
            }
            Op::Site { id, field, url } => {
                let d = self.registry.browser.as_ref().map(|b| b.driver());
                self.hide(ctx);
                std::thread::spawn(move || {
                    if let Some(d) = d {
                        let page = sources::browser::Op::Page {
                            url,
                            to: Where::Tab,
                        };
                        if let Err(e) = d.run(&page) {
                            say!("yoink: open site: {e}");
                        }
                    }
                    // No paste keystroke: the focus is in the browser,
                    // maybe in its address bar.
                    match pw::reveal(r.as_ref(), &id, field) {
                        Ok(v) => (pastes.copy_secret)(v),
                        Err(e) => say!("yoink: not copied: {e}"),
                    }
                });
            }
            Op::Generate(g) => {
                self.hide(ctx);
                std::thread::spawn(move || match pw::generate(r.as_ref(), g) {
                    Ok(v) => (pastes.secret)(v, true),
                    Err(e) => say!("yoink: no password generated: {e}"),
                });
            }
            Op::Save(g, login) => {
                if let Some(p) = self.registry.passwords.as_mut() {
                    p.forget();
                }
                self.hide(ctx);
                std::thread::spawn(move || match pw::save(r.as_ref(), g, &login) {
                    Ok(v) => {
                        say!("yoink: a new login saved");
                        (pastes.secret)(v, true)
                    }
                    Err(e) => say!("yoink: not saved: {e}"),
                });
            }
        }
    }

    // ───────────────────────── show / hide ─────────────────────────

    /// Rows the panel should have room for right now.
    fn wanted_rows(&self, items: usize) -> usize {
        if self.in_form() || self.edit_open() {
            return FORM_ROWS.max(self.cfg.panel_rows);
        }
        // A run view keeps the height the panel had (3.16.0: it used to
        // take all of `panel_rows`), with room for a few lines.
        if self.detail.is_some() && self.detail_run {
            let most = self.cfg.panel_rows.max(1);
            return self
                .detail_rows
                .unwrap_or(most)
                .clamp(RUN_MIN_ROWS.min(most), most);
        }
        // A code hit's preview: below the list, or beside it (3.21.0).
        let rows = platform::visible_rows(items, self.cfg.panel_rows);
        self.preview_rows(rows).unwrap_or(rows)
    }

    /// Size the viewport for `rows` rows and centre it on the monitor it
    /// opened on: `InnerSize` first, then the position (on macOS a resize
    /// keeps the bottom edge, so the top must be put back).
    fn reposition(&mut self, ctx: &egui::Context, rows: usize) {
        let expanded = self.expanded();
        self.applied = Some((self.cfg.panel_width, rows, expanded));
        let Some(m) = self.monitor else {
            return;
        };
        // 3.22.0: a reading view expanded is the same window, moved and
        // resized; nothing else about it changes (its floating subrole
        // and level stay: Tatami skips it).
        let (pos, size) = if expanded {
            platform::expanded_viewport_frame(m, &self.cfg, ctx.pixels_per_point())
        } else {
            platform::panel_viewport_frame(m, &self.cfg, rows, ctx.pixels_per_point())
        };
        self.frame_size = Some((size.x, size.y));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
    }

    /// Resize when the filtered row count (or the width, or expanded or
    /// not) changed.
    fn fit_to_content(&mut self, ctx: &egui::Context, items: usize) {
        let rows = self.wanted_rows(items);
        if self.visible && self.applied != Some((self.cfg.panel_width, rows, self.expanded())) {
            self.reposition(ctx, rows);
        }
    }

    /// The reading view shown, by kind (3.22.0): `edit` (Edit and send,
    /// and the request as sent over it), `code`, `ask` (an answer), `run`,
    /// `json`, `text` (a clipboard item or note opened with Ctrl+o),
    /// `detail` (any other view), `preview` (a hit list with its preview).
    /// None: a list.
    fn reading_kind(&self) -> Option<&'static str> {
        // The request as sent over the form (3.30.0) is the form's size.
        if self.edit_open() {
            return Some("edit");
        }
        if self.in_note() || self.in_form() {
            return None;
        }
        if let Some(d) = &self.detail {
            let answer = self
                .registry
                .kludge_of(d.source)
                .is_some_and(|k| k.is_answer(d.id));
            return Some(if self.code_view().is_some() {
                "code"
            } else if answer {
                "ask"
            } else if self.detail_run {
                "run"
            } else if self.json_view().is_some() {
                "json"
            } else if matches!(d.source, SourceId::Clipboard | SourceId::Notes) {
                "text"
            } else {
                "detail"
            });
        }
        self.preview.as_ref().map(|_| "preview")
    }

    /// Whether the panel is the expanded viewer now: a reading view whose
    /// kind opens expanded (3.25.3: code search's, `config::EXPANDED_KINDS`,
    /// unless the user set it otherwise with Ctrl+Shift+m, `viewer_expand`).
    fn expanded(&self) -> bool {
        self.reading_kind().is_some_and(|k| self.cfg.expands(k))
    }

    /// How the open reading view's text is set (3.22.0).
    fn typo(&self) -> Typo {
        if self.expanded() {
            Typo {
                big: true,
                mono: BIG_MONO,
                line: Some((BIG_MONO * BIG_LINE).round()),
                pad: BIG_PAD,
                column: Some(BIG_COLUMN),
            }
        } else {
            Typo {
                big: false,
                mono: if self.detail_run { RUN_MONO } else { 12.0 },
                line: None,
                pad: PAD,
                column: None,
            }
        }
    }

    /// Ctrl+Shift+m in a reading view: expanded or compact, kept for its
    /// kind.
    fn toggle_expanded(&mut self) {
        let Some(kind) = self.reading_kind() else {
            return;
        };
        let on = !self.expanded();
        self.cfg.viewer_expand.insert(kind.to_string(), on);
        config::try_update(|c| {
            c.viewer_expand.insert(kind.to_string(), on);
        });
        say!(
            "panel: {kind} views open {}",
            if on { "expanded" } else { "compact" }
        );
    }

    /// Show the panel on `view` (or, already visible, switch to it). A
    /// tucked panel's view is set aside first (3.25.3, `set_aside`), not
    /// replaced: `TUCK_KEY` brings it back.
    fn show(&mut self, ctx: &egui::Context, view: View) {
        self.set_aside();
        self.wake_up();
        // 3.27.0: the Browser's bookmarks are read again, once this show.
        if let Some(b) = self.registry.browser.as_mut() {
            b.on_show();
        }
        // 3.35.0: Yoink's list too (an unlock or a save since).
        if let Some(p) = self.registry.passwords.as_mut() {
            p.on_show();
        }
        self.enter_view(view);
        self.reveal_panel(ctx);
    }

    /// Ctrl+Shift+v on a tucked panel (3.22.1): back as it was, the view,
    /// a run and its output, the search and the highlight, on the monitor
    /// under the cursor.
    fn untuck(&mut self, ctx: &egui::Context) {
        say!("panel back from tucked away");
        self.wake_up();
        self.set_tucked(false);
        self.reveal_panel(ctx);
    }

    /// Something is tucked (3.25.3): the panel hidden with its view
    /// (`tucked`), or that view set aside while another shows (`aside`).
    fn has_tucked(&self) -> bool {
        self.tucked || self.aside.is_some()
    }

    /// The global `TUCK_KEY`, the toggle on a closed panel, or `TUCK_KEY`
    /// in the panel while something is set aside (3.25.3): back to what
    /// is tucked, as it was.
    fn back_to_tucked(&mut self, ctx: &egui::Context) {
        if self.tucked {
            self.untuck(ctx);
        } else if self.aside.is_some() {
            self.back_from_aside(ctx);
        } else {
            // The key was let go of meanwhile; `main::dispatch` may have
            // put the window up for it.
            say!("{TUCK_KEY}: nothing is tucked");
            if !self.visible {
                self.hide(ctx);
            }
        }
    }

    /// Another show on a tucked panel (3.25.3): its view goes aside
    /// (`Aside`) instead of being replaced, a run and its output, the
    /// search and the highlight; the show then opens its own view. What
    /// cannot wait there goes as a show always made it go: a pending
    /// `pluck menu` (the show answers or replaces it) and a form (what is
    /// typed in it can hold a token, and HTTP has one form: the view it
    /// was opened from is set aside instead).
    fn set_aside(&mut self) {
        if !self.tucked {
            return;
        }
        self.tucked = false;
        // The note is saved, as leaving the editor does.
        self.commit_note();
        let form = matches!(self.view, View::ImportCurl | View::EditSend);
        let aside = if self.open_source() == Some(SourceId::Menu) {
            say!("panel: a tucked pluck menu is not set aside (the show answers it)");
            None
        } else if form {
            // `enter_view` closes the form; where it came from waits.
            self.form_back.take().map(|(view, selected)| Aside {
                what: self.label_of(&view, None),
                start: self.start_of(&view),
                view,
                mode: Mode::Search,
                query: String::new(),
                selected,
                search_from: None,
                detail: None,
                detail_run: false,
                detail_follow: false,
                detail_rows: None,
                detail_offset: 0.0,
                json: None,
            })
        } else {
            // A key being edited goes, as on any other view change (and a
            // value typed for it with it: it can be a secret).
            let editing = matches!(self.mode, Mode::KeyName | Mode::KeyValue);
            let detail = self.detail.take();
            let view = std::mem::replace(&mut self.view, View::Root);
            Some(Aside {
                what: self.label_of(&view, detail.as_ref()),
                start: self.start_of(&view),
                view,
                mode: if editing { Mode::Search } else { self.mode },
                query: if editing {
                    String::new()
                } else {
                    std::mem::take(&mut self.query)
                },
                selected: self.selected,
                search_from: self.search_from.take(),
                detail,
                detail_run: self.detail_run,
                detail_follow: self.detail_follow,
                detail_rows: self.detail_rows,
                detail_offset: self.detail_offset,
                json: self.json.take(),
            })
        };
        if let Some(a) = aside {
            say!("panel: what was tucked is set aside ({})", a.what);
            self.aside = Some(Box::new(a));
        }
        // Nothing set aside: nothing tucked any more.
        self.set_tucked(false);
    }

    /// `TUCK_KEY` while what was tucked is set aside (3.25.3): the view it
    /// was in, a run and its output (all of it, and what came in
    /// meanwhile), the search and the highlight; the view shown now
    /// closes, as on any show.
    fn back_from_aside(&mut self, ctx: &egui::Context) {
        let Some(a) = self.aside.take() else {
            return;
        };
        say!("panel back to what was tucked ({})", a.what);
        self.wake_up();
        if let Some(st) = a.start
            && let Some(k) = self.registry.get_mut(SourceId::Kludge)
        {
            k.enter_at(st);
        }
        self.enter_view(a.view);
        self.mode = a.mode;
        self.query = a.query;
        self.selected = a.selected;
        self.search_from = a.search_from;
        if let Some(d) = a.detail {
            // Fetched again if the source dropped it meanwhile (a run's is
            // its output, kept); a run is watched again.
            let wake = self.waker(ctx);
            if let Some(s) = self.registry.get_mut(d.source) {
                s.open_detail(d.id, &wake);
            }
            self.detail = Some(d);
            self.detail_run = a.detail_run;
            self.detail_follow = a.detail_follow;
            self.detail_rows = a.detail_rows;
            self.detail_offset = a.detail_offset;
            self.detail_max = 0.0;
            self.detail_scroll = (!a.detail_follow).then_some(a.detail_offset);
            self.json = a.json;
        }
        self.set_tucked(false);
        self.reveal_panel(ctx);
    }

    /// What was set aside goes for good (3.25.3): its detail is closed as
    /// a show would have closed it (a token view drops its token).
    fn drop_aside(&mut self) {
        if let Some(a) = self.aside.take()
            && let Some(d) = a.detail
            && let Some(s) = self.registry.get_mut(d.source)
        {
            s.close_detail(d.id);
        }
    }

    /// Kludge's entry when `view` is in Kludge (`Aside::start`).
    fn start_of(&self, view: &View) -> Option<root::Start> {
        match view {
            View::In {
                source: SourceId::Kludge,
                ..
            } => self.registry.kludge.as_ref().and_then(|k| k.start()),
            _ => None,
        }
    }

    /// What the footer calls a tucked view (3.25.3, `Ctrl+Shift+h back to
    /// <what>`): a run by its source and what it runs (`HTTP run: kludge
    /// http send get-items`), a detail by its title, a tree level by its
    /// breadcrumb, anything else by its name.
    fn label_of(&self, view: &View, detail: Option<&OpenDetail>) -> String {
        let name = |id: SourceId| {
            self.registry
                .get(id)
                .map_or_else(|| id.log_name().to_string(), |s| s.name().to_string())
        };
        if let Some(d) = detail {
            let title = self
                .registry
                .get(d.source)
                .and_then(|s| s.detail(d.id))
                .map(|c| c.title)
                .unwrap_or_default();
            let title = cut_label(&title);
            return match (self.detail_run, title.is_empty()) {
                (true, true) => format!("{} run", name(d.source)),
                (true, false) => format!("{} run: {title}", name(d.source)),
                (false, true) => name(d.source),
                (false, false) => title,
            };
        }
        match view {
            View::Root => "the launcher".into(),
            View::Group { id, .. } => root::group_of(*id).label.to_string(),
            View::In { source, trail, .. } => match self.registry.get(*source) {
                Some(s) if s.is_tree() && !trail.path.is_empty() => {
                    cut_label(&s.crumbs(&trail.path).join(" › "))
                }
                _ => name(*source),
            },
            View::Note { .. } if self.note.label.trim().is_empty() => "a note".into(),
            View::Note { .. } => format!("note: {}", cut_label(self.note.label.trim())),
            View::ImportCurl => "Import curl".into(),
            View::EditSend => "Edit and send".into(),
        }
    }

    /// Before a hidden panel shows: the app to hand focus back to, the
    /// Accessibility grant, the monitor under the cursor.
    fn wake_up(&mut self) {
        if !self.visible {
            // Snapshot the frontmost app BEFORE we take focus, so paste
            // can hand focus back to it.
            focus::capture_prev_app();
            self.accessibility_ok = platform::accessibility_trusted(false);
            self.monitor = platform::cursor_monitor();
        }
    }

    fn set_tucked(&mut self, on: bool) {
        if self.tucked != on {
            self.tucked = on;
            if on {
                let rows = self.applied.map_or(self.cfg.panel_rows, |a| a.1).max(1);
                TUCKED_ROWS.store(rows, Ordering::Release);
            }
        }
        // Set aside, it keeps its rows (and the key) until it is back.
        if !self.has_tucked() {
            TUCKED_ROWS.store(0, Ordering::Release);
        }
        self.sync_tuck_key();
    }

    /// The global `TUCK_KEY` (3.25.3): registered while something is
    /// tucked, unregistered once nothing is, so other apps keep it the
    /// rest of the time. A failure is logged (by `main`) and said once in
    /// the footer; the toggle and the key in the panel still bring it
    /// back.
    fn sync_tuck_key(&mut self) {
        let want = self.has_tucked();
        if want == self.tuck_key {
            return;
        }
        self.tuck_key = want;
        if let Err(e) = register_tuck_key(want)
            && want
        {
            say!("panel: {TUCK_KEY} is not global while tucked: {e}");
            self.tuck_key_note = Some(format!(
                "{TUCK_KEY} could not be taken from other apps ({e}); {} brings it back",
                self.cfg.toggle_hotkey
            ));
        }
    }

    /// Size the panel for its view, and make it visible and focused.
    fn reveal_panel(&mut self, ctx: &egui::Context) {
        let rows = self.wanted_rows(self.list_len(self.rows().len()));
        self.reposition(ctx, rows);
        // Said once (3.25.3): the tuck key could not be made global.
        if let Some(note) = self.tuck_key_note.take() {
            self.status = Some((note, Instant::now()));
        }
        let what = match &self.view {
            View::Root => "root",
            View::Group { .. } => "group",
            View::In { source, .. } => source.log_name(),
            View::Note { .. } => "note",
            View::ImportCurl => "import curl",
            View::EditSend => "edit and send",
        };
        say!("panel shown ({what}, {rows} rows)");
        if !self.visible {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            // X11 (3.38.0): the focus is taken, not only asked for.
            #[cfg(target_os = "linux")]
            platform::raise_window();
            self.visible = true;
            VISIBLE.store(true, Ordering::Release);
            self.shown_at = Some(Instant::now());
            self.set_focused(true);
            self.seen_focus = false;
        }
    }

    /// The window's focus as the panel knows it, and `FOCUSED` with it.
    fn set_focused(&mut self, on: bool) {
        self.focused = on;
        FOCUSED.store(on, Ordering::Release);
        #[cfg(test)]
        FOCUSED_HERE.with(|f| f.set(Some(on)));
    }

    /// Follow the window's focus (3.22.1). Losing it no longer hides the
    /// panel ("i think it persisting and using escape for closing is
    /// better since today i was running an http call and work and while
    /// it was running started doing something on other screen and the
    /// run/window closed without me seeing what happened", the user): it
    /// stays where it is, a run in it keeps going, until Esc, the hotkey
    /// or an action closes it. On the way out the app the user went to
    /// becomes the one a paste goes back to, once per change. A press on
    /// the panel while it is not focused asks for the focus, so typing
    /// lands here (AppKit makes a clicked window key; this is the backup),
    /// and that click selects a row without acting on it (`focus_click`).
    fn track_focus(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let (now, pressed) = ctx.input(|i| (i.viewport().focused, i.pointer.any_pressed()));
        if pressed {
            let just_back = self.regained_at.is_some_and(|t| t.elapsed() < FOCUS_CLICK);
            self.focus_click = !self.focused || now != Some(true) || just_back;
        }
        match now {
            Some(true) => {
                self.seen_focus = true;
                if !self.focused {
                    say!("panel focused");
                    if self.shown_at.is_some_and(|t| t.elapsed() > FOCUS_GRACE) {
                        self.regained_at = Some(Instant::now());
                    }
                    self.set_focused(true);
                }
            }
            Some(false) => {
                let past_grace = self.shown_at.is_none_or(|t| t.elapsed() > FOCUS_GRACE);
                if self.focused && (self.seen_focus || past_grace) {
                    say!("panel behind another app; it stays open");
                    self.set_focused(false);
                    focus::capture_prev_app();
                }
                if pressed && !self.focused {
                    say!("panel clicked while not focused; raising");
                    platform::raise_window();
                }
            }
            None => {}
        }
    }

    /// Hide the panel. A pending `pluck menu` is answered "cancelled".
    fn hide(&mut self, ctx: &egui::Context) {
        // Every way out of the editor saves it (Esc, Ctrl+Enter, the
        // hotkey again, a handoff to an outside editor).
        self.commit_note();
        // The Help view is not where the next show starts.
        self.help = None;
        // A detail's token or secret does not outlive the panel; nor do
        // revealed profile values or a value being typed.
        self.drop_detail();
        if matches!(self.mode, Mode::KeyName | Mode::KeyValue | Mode::GitText) {
            self.mode = Mode::Search;
            self.query.clear();
        }
        self.value_shown = false;
        // A message being typed does not outlive the panel.
        if let Some(f) = self.registry.folders.as_mut() {
            f.on_hide();
            f.take_query_back();
        }
        if let Some(i) = self.registry.issei.as_mut() {
            i.on_hide();
        }
        if let Some(a) = self.registry.artifactory.as_mut() {
            a.on_hide();
        }
        if let Some(p) = self.registry.passwords.as_mut() {
            p.on_hide();
        }
        if let Some(b) = self.registry.browser.as_mut() {
            b.on_hide();
        }
        if let Some(k) = self.registry.kludge.as_mut() {
            k.on_hide();
        }
        if let Some(h) = self.registry.http.as_mut() {
            h.on_hide();
            // Nor does a curl command typed in the form (it can hold a
            // token), nor an edit of a request (3.18.0).
            if self.view == View::ImportCurl {
                h.close_form();
            }
            if self.view == View::EditSend {
                h.close_edit_form();
            }
        }
        if matches!(self.view, View::ImportCurl | View::EditSend) {
            self.form_back = None;
        }
        if self.visible {
            say!("panel hidden");
        }
        self.cancel_menu();
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        if self.visible {
            self.hidden_now(Instant::now());
        }
        self.visible = false;
        VISIBLE.store(false, Ordering::Release);
        self.shown_at = None;
        self.set_focused(false);
        self.handoff = false;
        self.set_tucked(false);
    }

    /// `TUCK_KEY` (3.22.1): out of the way, nothing closed. The window is
    /// ordered out as on hide (its level and subrole stay: Tatami skips
    /// it; nothing is put behind other windows), but the view, a detail
    /// and a run in it (its output keeps arriving in its buffer: no frame
    /// is needed), the search, a key being edited and a pending `pluck
    /// menu` all stay. Only what is shown revealed is masked again. A run
    /// that ends meanwhile does not bring it back: the toggle does.
    ///
    /// 3.25.3: what was tucked before and set aside is replaced (said in
    /// the log). `TUCK_KEY` in the panel brings that back instead
    /// (`back_to_tucked`), so only a direct call gets here with one.
    fn tuck(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        if let Some(what) = self.aside.as_ref().map(|a| a.what.clone()) {
            say!("panel: tucking replaces what was tucked before ({what})");
            self.drop_aside();
        }
        // The note is saved, as the autosave would.
        if self.in_note() && self.note.changed_at.is_some() {
            self.commit_note();
        }
        if self.revealed {
            self.revealed = false;
            if let Some(d) = self.detail.clone() {
                let wake = self.waker(ctx);
                if let Some(s) = self.registry.get_mut(d.source) {
                    s.reveal(d.id, false, &wake);
                }
            }
        }
        self.value_shown = false;
        for id in [
            SourceId::Kludge,
            SourceId::Http,
            SourceId::Issei,
            SourceId::Passwords,
        ] {
            if let Some(s) = self.registry.get_mut(id) {
                s.on_tuck();
            }
        }
        say!("panel tucked away (its view kept)");
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.hidden_now(Instant::now());
        self.visible = false;
        VISIBLE.store(false, Ordering::Release);
        self.shown_at = None;
        self.set_focused(false);
        // A run handed to Ply meanwhile does not hide it later.
        self.handoff = false;
        self.set_tucked(true);
    }

    fn cancel_menu(&mut self) {
        if let Some(m) = self.registry.menu.take() {
            menu::answer(m.seq, None);
        }
    }

    /// Answer the pending menu (`None`: cancelled), hide, and give focus
    /// back as the copy-only paste does: the shell that ran `pluck menu`
    /// is waiting for the line.
    fn finish_menu(&mut self, ctx: &egui::Context, pick: Option<String>) {
        if let Some(m) = self.registry.menu.take() {
            menu::answer(m.seq, pick);
        }
        self.hide(ctx);
        std::thread::spawn(|| paste::hand_back_focus(true));
    }

    fn handle_event(&mut self, ctx: &egui::Context, ev: Event) {
        match ev {
            Event::Toggle => {
                if self.visible {
                    self.hide(ctx);
                } else if self.has_tucked() {
                    self.back_to_tucked(ctx);
                } else {
                    self.show(ctx, clipboard_view());
                }
            }
            // The global `TUCK_KEY` (3.25.3), registered while something
            // is tucked.
            Event::Untuck => self.back_to_tucked(ctx),
            // `pluck show`: open on the clipboard; if the panel is up on
            // another view (a menu, the launcher), switch to it.
            Event::Show => {
                if !self.visible || self.open_source() != Some(SourceId::Clipboard) {
                    self.cancel_menu();
                    self.show(ctx, clipboard_view());
                }
            }
            // 3.35.0: the launcher's chord again on the main menu with
            // nothing typed (Space while still holding Ctrl+Shift): jump
            // mode.
            Event::ShowMenu
                if self.visible
                    && self.focused
                    && self.view == View::Root
                    && self.mode == Mode::Search
                    && self.query.is_empty() =>
            {
                self.start_jump();
            }
            Event::ShowMenu => self.show(ctx, View::Root),
            Event::ShowPasswords if self.registry.passwords.is_none() => {
                say!("passwords hotkey: no yoink CLI was found; nothing to show");
            }
            Event::ShowPasswords => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Passwords, 0, false));
            }
            // Again while the editor is up: save and close. Up behind
            // another app (3.22.1), `main::dispatch` raised it: it stays.
            Event::NewNote if self.visible && self.in_note() && !self.focused => {}
            Event::NewNote if self.visible && self.in_note() => self.hide(ctx),
            Event::NewNote => {
                self.cancel_menu();
                self.show(
                    ctx,
                    View::Note {
                        id: None,
                        from: NoteFrom::Hotkey,
                    },
                );
            }
            Event::ShowProcesses => self.show(ctx, View::open(SourceId::Processes, 0, false)),
            Event::ShowTatami if self.registry.tatami.is_none() => {
                say!("tatami hotkey: no tatami CLI was found; nothing to show");
            }
            Event::ShowTatami => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Tatami, 0, false));
            }
            Event::ShowKludge if self.registry.kludge.is_none() => {
                say!("kludge hotkey: no kludge CLI was found; nothing to show");
            }
            // 3.22.0: the Code group (Kludge's old top is gone).
            Event::ShowKludge => {
                self.cancel_menu();
                self.show(
                    ctx,
                    View::Group {
                        id: GroupId::Code,
                        from_root: false,
                    },
                );
            }
            Event::ShowBrowser if self.registry.browser.is_none() => {
                say!("browser hotkey: no Browser source; nothing to show");
            }
            // On its first row: typing is a search (Enter: Google).
            Event::ShowBrowser => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Browser, 0, false));
            }
            Event::ShowHttp if self.registry.http.is_none() => {
                say!("http hotkey: no kludge CLI was found; nothing to show");
            }
            Event::ShowHttp => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Http, 0, false));
            }
            Event::ShowIssei if self.registry.issei.is_none() => {
                say!("issei hotkey: no issei CLI was found; nothing to show");
            }
            Event::ShowIssei => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Issei, 0, false));
            }
            Event::ShowArtifactory if self.registry.artifactory.is_none() => {
                say!("artifactory hotkey: no /usr/bin/curl was found; nothing to show");
            }
            Event::ShowArtifactory => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Artifactory, 0, false));
            }
            Event::ShowKeys if self.registry.keys.is_none() => {
                say!("keys hotkey: the Keys source is off; nothing to show");
            }
            Event::ShowKeys => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Keys, 0, false));
            }
            Event::ImportCurl if self.registry.http.is_none() => {
                say!("import curl: no kludge CLI was found; nothing to show");
            }
            Event::ImportCurl => {
                self.cancel_menu();
                self.open_import_form(ctx, None);
            }
            Event::ShowContainers if self.registry.containers.is_none() => {
                say!("containers hotkey: no podman or docker was found; nothing to show");
            }
            Event::ShowContainers => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Containers, 0, false));
            }
            Event::Menu => {
                // `submit` has already cancelled any earlier menu; None
                // here means this one was answered before we got to it.
                let Some(m) = menu::current() else {
                    return;
                };
                self.registry.menu = Some(m);
                self.show(ctx, View::open(SourceId::Menu, 0, false));
            }
            // The Settings window is its own process (main::open_settings
            // has already spawned it); just get out of its way.
            Event::ShowSettings => self.hide(ctx),
            Event::PasteSlot(n) => self.paste_slot(ctx, n),
            // Handled on the hotkey thread (main::dispatch); never queued.
            Event::Copy => {}
        }
    }

    // ───────────────────────── actions ─────────────────────────

    /// Enter (or a click) on `row`: ask its source what to do, then do it.
    fn activate_row(&mut self, ctx: &egui::Context, row: Row) {
        let action = match &self.view {
            View::Root | View::Group { .. } => root_action(&self.registry, &row),
            View::In { source, .. } => self
                .registry
                .get(*source)
                .map_or(Action::Nothing, |s| s.activate(&row)),
            View::Note { .. } | View::ImportCurl | View::EditSend => Action::Nothing,
        };
        match action {
            Action::Paste => self.paste_item(ctx, row),
            Action::Pick(line) => self.finish_menu(ctx, Some(line)),
            Action::Drill(id) => self.drill(id),
            Action::Menu(node) => self.open_node(ctx, node),
            Action::Browser(op) => self.browser_op(ctx, op),
            Action::Repos(op) => self.repos_op(op),
            Action::Folders(op) => self.folders_op(ctx, op),
            Action::Passwords(op) => self.passwords_op(ctx, op),
            Action::App(id) => self.start_app(ctx, id),
            Action::Jump(i) => self.jump_to(ctx, i),
            // 3.51.0: a Keys row: its keys on the clipboard, the panel
            // stays (another key may be wanted).
            Action::CopyKeys(keys) => {
                let msg = match paste::copy_text(&keys, true) {
                    Ok(()) => format!("copied {keys}"),
                    Err(e) => e,
                };
                self.status = Some((msg, Instant::now()));
            }
            Action::OpenNote(id) => {
                let from = match self.view {
                    View::In { from_root, .. } => NoteFrom::List { from_root },
                    _ => NoteFrom::Root,
                };
                self.enter_view(View::Note { id: Some(id), from });
            }
            Action::Signal { pid, force } => self.signal(pid, force),
            Action::Tatami { handle, then } => self.tatami_action(ctx, handle, then),
            Action::Container(op) => self.container_op(ctx, op),
            Action::Descend(child) => self.descend_row(&row, child),
            Action::DescendSearching(child) => {
                let typed = self.query.clone();
                self.descend(child);
                self.query = typed;
                self.search_from = None;
                self.selected = 0;
            }
            Action::Detail(id) => self.open_detail(ctx, row.source(), id),
            Action::Kludge(op) => self.kludge_op(ctx, SourceId::Kludge, op),
            Action::Http(op) => self.kludge_op(ctx, SourceId::Http, op),
            Action::Issei(op) => self.issei_op(ctx, op),
            Action::Artifactory(op) => self.artifactory_op(ctx, op),
            Action::Refresh => self.refresh_processes(true),
            Action::Nothing => {}
        }
    }

    // ───────────────────────── notes ─────────────────────────

    /// Save what the editor holds: a new note is created once it is not
    /// blank, an existing one is updated (unchanged text writes nothing).
    fn commit_note(&mut self) {
        let View::Note { id, from } = self.view else {
            return;
        };
        // Nothing typed since the last save: nothing to write. (A note
        // handed to an outside editor, 3.19.0, gets its saves from there;
        // the panel's copy, left behind when it hid, must not undo them.)
        if id.is_some() && self.note.changed_at.is_none() {
            return;
        }
        self.note.changed_at = None;
        match id {
            Some(id) => {
                notes::update(id, &self.note.label, &self.note.body);
            }
            None => {
                if let Some(id) = notes::create(&self.note.label, &self.note.body) {
                    if self.note.ed.mono {
                        notes::set_mono(id, true);
                    }
                    self.view = View::Note { id: Some(id), from };
                }
            }
        }
    }

    /// Esc in the editor: save, then back to where it was opened from
    /// (the Notes list with that note highlighted, the root) or close.
    fn note_back(&mut self, ctx: &egui::Context) {
        let View::Note { from, .. } = self.view else {
            return;
        };
        self.commit_note();
        let id = match self.view {
            View::Note { id, .. } => id,
            _ => None,
        };
        match from {
            NoteFrom::Hotkey => self.hide(ctx),
            NoteFrom::Root => self.enter_view(View::Root),
            NoteFrom::List { from_root } => {
                self.sync_notes();
                self.enter_view(View::open(SourceId::Notes, 0, from_root));
                if let Some(id) = id {
                    self.selected = self
                        .rows()
                        .iter()
                        .position(|r| r.note_id() == Some(id))
                        .unwrap_or(0);
                }
            }
        }
    }

    /// Ctrl+n in the Notes list: a blank note; Esc comes back here.
    fn new_note_from_list(&mut self) {
        let from_root = self.opened_from_root();
        self.enter_view(View::Note {
            id: None,
            from: NoteFrom::List { from_root },
        });
    }

    /// Ctrl+Enter on a note: paste its body into the previous app, as a
    /// text item pastes (honouring "Paste on select").
    fn paste_note(&mut self, ctx: &egui::Context, id: u64) {
        let Some(body) = self.registry.notes.get(id).map(|n| n.text.clone()) else {
            return;
        };
        if body.trim().is_empty() {
            self.status = Some(("that note is empty".into(), Instant::now()));
            return;
        }
        say!("note {id}: pasting");
        self.hide(ctx);
        std::thread::spawn(move || paste::paste_text(body, true));
    }

    /// Ctrl+Backspace on a note: delete it, say so in the footer.
    fn delete_note(&mut self, id: u64) {
        if let Some(gone) = notes::delete(id) {
            let title = gone.title();
            let title = if title.is_empty() {
                "the empty note"
            } else {
                title
            };
            self.status = Some((format!("deleted {}", one_line(title)), Instant::now()));
            self.sync_notes();
        }
    }

    /// The editor's keys, consumed before its text fields see them.
    fn handle_note_keys(&mut self, ctx: &egui::Context) {
        self.note_requeue(ctx);
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |m: Modifiers, k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND | m, k))
                || consume(Modifiers::CTRL | m, k)
        };
        // Ctrl+Shift+n again, Ctrl+Enter: save and close.
        if chord(Modifiers::SHIFT, Key::N) || chord(Modifiers::NONE, Key::Enter) {
            self.hide(ctx);
            return;
        }
        if consume(Modifiers::NONE, Key::Escape) {
            // The keys sheet and the find bar close first (3.19.0).
            if !self.note_escape() {
                self.note_back(ctx);
                return;
            }
        }
        if chord(Modifiers::NONE, Key::Comma) {
            self.hide(ctx);
            crate::open_settings();
            return;
        }
        self.note_chords(ctx);
        // Enter or Tab in the label goes to the body (Shift+Tab in the body
        // outdents since 3.19.0; Ctrl+l goes back up). Focus moves now,
        // before the fields are drawn, so keys typed after the switch in
        // the same frame (fast typing, synthesized input) land in the body;
        // the text typed before it is applied to the label here.
        let switch = |e: &egui::Event| match e {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.ctrl && !modifiers.command && !modifiers.alt => {
                *key == Key::Enter || (*key == Key::Tab && !modifiers.shift)
            }
            _ => false,
        };
        let before = (self.note.field == NoteField::Label)
            .then(|| {
                ctx.input_mut(|i| {
                    let at = i.events.iter().position(switch)?;
                    let before: Vec<egui::Event> = i.events.drain(..at).collect();
                    i.events.remove(0);
                    Some(before)
                })
            })
            .flatten();
        if let Some(before) = before {
            if apply_typed(&mut self.note.label, &before) {
                self.note.changed_at = Some(Instant::now());
            }
            self.note.focus = Some(NoteField::Body);
        }
        match self.note.field {
            // Shift+Tab in the label goes nowhere (and never to another widget).
            NoteField::Label => {
                consume(Modifiers::SHIFT, Key::Tab);
            }
            NoteField::Body if self.note.focus.is_none() && !self.note.ed.keys => {
                self.note_body_keys(ctx);
            }
            NoteField::Find | NoteField::With => self.note_find_keys(ctx),
            NoteField::Body => {}
        }
        // Give focus where it is wanted (opening, a switch, a click that
        // left nothing focused) before anything is drawn.
        let nothing_focused = ctx.memory(|m| m.focused().is_none());
        let want = self
            .note
            .focus
            .take()
            .or(nothing_focused.then_some(self.note.field));
        if let Some(f) = want {
            let id = note_field_id(f);
            ctx.memory_mut(|m| m.request_focus(id));
            // The caret goes to the end, to carry on writing (back from the
            // find bar, the body's goes to the match instead).
            let len = match f {
                NoteField::Label => self.note.label.chars().count(),
                NoteField::Body => self.note.body.chars().count(),
                NoteField::Find => self
                    .note
                    .ed
                    .find
                    .as_ref()
                    .map_or(0, |x| x.query.chars().count()),
                NoteField::With => self
                    .note
                    .ed
                    .find
                    .as_ref()
                    .map_or(0, |x| x.with.chars().count()),
            };
            if !(f == NoteField::Body && self.note.ed.going()) {
                let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(len),
                    )));
                state.store(ctx, id);
            }
            self.note.field = f;
        }
    }

    /// Autosave 1 s after the last change.
    fn note_autosave(&mut self, ctx: &egui::Context) {
        if let Some(at) = self.note.changed_at {
            let left = NOTE_AUTOSAVE.saturating_sub(at.elapsed());
            if left.is_zero() {
                self.commit_note();
            } else {
                ctx.request_repaint_after(left);
            }
        }
    }

    /// 38 pt: a dim `Label`, then the label field.
    fn draw_note_header(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.label(RichText::new("Label").size(12.0).color(pal.dim));
        ui.add_space(6.0);
        let edit = egui::TextEdit::singleline(&mut self.note.label)
            .id(note_field_id(NoteField::Label))
            .hint_text(RichText::new("optional").color(pal.dim))
            .text_color(pal.fg)
            .font(FontId::proportional(15.0))
            .frame(egui::Frame::NONE)
            .lock_focus(true)
            .desired_width(ui.available_width());
        let resp = ui.add(edit);
        if resp.changed() {
            self.note.changed_at = Some(Instant::now());
        }
        if resp.has_focus() {
            self.note.field = NoteField::Label;
        }
    }

    /// The rows band as a detail view: the text, scrolling inside.
    fn draw_detail(&mut self, ui: &mut Ui, pal: &Palette) {
        let Some(d) = self.detail.clone() else {
            return;
        };
        let content = self.detail_content();
        let t = self.typo();
        let mut rect = ui
            .max_rect()
            .shrink2(egui::vec2(t.pad, if t.big { t.pad } else { 6.0 }));
        // Expanded: the text column capped and centred (the gutter and
        // the fold markers outside the cap).
        if let Some(cols) = t.column {
            let cw = preview::char_width(ui, &FontId::monospace(t.mono), pal);
            let gutter = self.code_view().map_or(0.0, |cv| {
                (cv.first as usize + cv.lines).to_string().len() as f32 + 2.0
            });
            let w = ((cols + gutter) * cw + 14.0).min(rect.width());
            rect = Rect::from_center_size(rect.center(), egui::vec2(w, rect.height()));
        }
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            // A run's state stays above its output (which scrolls).
            if let Some(sources::Body::Rich { run: Some(st), .. }) =
                content.as_ref().map(|c| &c.body)
            {
                match st {
                    sources::RunState::Running { since } => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0).color(pal.dim));
                            ui.label(
                                RichText::new(format!(
                                    "running · {}",
                                    sources::cli::took(since.elapsed())
                                ))
                                .color(pal.dim),
                            );
                        });
                    }
                    sources::RunState::Done(end) => {
                        ui.label(RichText::new(end).color(pal.dim));
                    }
                }
            }
            // A body with pretty JSON in it: browsed a line at a time.
            if self.json_view().is_some() {
                let truncated = match content.as_ref().map(|c| &c.body) {
                    Some(sources::Body::Rich { truncated, .. })
                    | Some(sources::Body::Text { truncated, .. }) => *truncated,
                    _ => false,
                };
                self.draw_json(ui, pal, truncated);
                return;
            }
            let mut area = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt(("pluck-detail", d.source, d.id));
            let run_view = self.detail_run;
            // Following a run's tail: last frame's bottom (new lines are
            // caught up with on the next frame).
            let mut followed = None;
            if let Some(off) = self.detail_scroll.take() {
                area = area.vertical_scroll_offset(off);
            } else if run_view && self.detail_follow {
                area = area.vertical_scroll_offset(self.detail_max);
                followed = Some(self.detail_max);
            }
            let out = area.show(ui, |ui| {
                ui.set_width(rect.width());
                let mono = FontId::monospace(if t.big { t.mono } else { 12.0 });
                match content.map(|c| c.body) {
                    None | Some(sources::Body::Loading) => {
                        ui.label(RichText::new("loading…").color(pal.dim));
                    }
                    Some(sources::Body::Text { text, truncated }) => {
                        let text = if text.trim().is_empty() {
                            "(no output)".to_string()
                        } else {
                            text
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .font(mono)
                                    .line_height(t.line)
                                    .color(pal.fg),
                            )
                            .wrap(),
                        );
                        if truncated {
                            ui.label(RichText::new("… truncated").color(pal.dim));
                        }
                    }
                    Some(sources::Body::Failed(e)) => {
                        ui.add(egui::Label::new(RichText::new(e).font(mono).color(pal.dim)).wrap());
                    }
                    Some(sources::Body::Rich {
                        spans,
                        truncated,
                        run,
                    }) => {
                        if !spans.is_empty() {
                            let size = match (t.big, run.is_some()) {
                                (true, _) => t.mono,
                                (false, true) => RUN_MONO,
                                (false, false) => 12.0,
                            };
                            let mut job = rich_job(&spans, self.revealed, pal, size);
                            for sec in &mut job.sections {
                                sec.format.line_height = t.line;
                            }
                            ui.add(egui::Label::new(job).wrap());
                        } else if run.is_none() {
                            ui.label(RichText::new("(no output)").color(pal.dim));
                        }
                        if truncated {
                            ui.label(RichText::new("… truncated").color(pal.dim));
                        }
                    }
                }
            });
            self.detail_offset = out.state.offset.y;
            let max = (out.content_size.y - out.inner_rect.height()).max(0.0);
            self.detail_max = max;
            if run_view {
                let off = out.state.offset.y;
                match followed {
                    // Scrolled up (the wheel) while it followed.
                    Some(at) if off + 1.0 < at.min(max) => self.detail_follow = false,
                    Some(_) => {}
                    // Back at the bottom: follow again.
                    None => self.detail_follow |= off + 2.0 >= max,
                }
            }
        });
    }

    // ───────────────────────── the Import curl form (3.11.0) ─────────────────────────

    /// The form's fields with this Kludge: all four, or the command alone
    /// (an older Kludge names nothing; also while it is being asked).
    fn form_fields(&self) -> Vec<Field> {
        let newer = self
            .registry
            .http
            .as_ref()
            .and_then(|k| k.import_support())
            .is_some_and(|s| s.newer());
        if !newer {
            return vec![Field::Curl];
        }
        // 3.26.0: a curl that matches a request is a flow on it.
        self.registry
            .http
            .as_ref()
            .and_then(|k| k.form())
            .map_or_else(|| Field::REQUEST.to_vec(), |f| f.fields())
    }

    fn form_suggestions(&self, f: Field) -> Vec<String> {
        self.registry
            .http
            .as_ref()
            .map_or_else(Vec::new, |k| k.suggestions(f))
    }

    /// Open the form on `curl` (None: the newest curl command on the
    /// clipboard). Esc comes back to what the panel showed, or hides it
    /// when it was hidden.
    fn open_import_form(&mut self, ctx: &egui::Context, curl: Option<String>) {
        if self.registry.http.is_none() {
            return;
        }
        let back = if !self.visible {
            None
        } else if self.in_form() {
            self.form_back.take()
        } else {
            Some((self.view.clone(), self.selected))
        };
        self.show(ctx, View::ImportCurl);
        self.form_back = back;
        self.form_ui = FormUi::new();
        let wake = self.waker(ctx);
        let last = self.cfg.http_import_collection.clone();
        if let Some(k) = self.registry.http.as_mut() {
            k.open_form(curl, &last, &wake);
        }
    }

    /// Esc in the form: back where it was opened from, or hide.
    fn form_cancel(&mut self, ctx: &egui::Context) {
        match self.form_back.take() {
            Some((view, selected)) => {
                self.enter_view(view);
                self.selected = selected;
                self.scroll_to_selected = true;
            }
            None => self.hide(ctx),
        }
    }

    /// Ctrl+Enter in the form.
    fn form_submit(&mut self, ctx: &egui::Context) {
        let wake = self.waker(ctx);
        let Some(k) = self.registry.http.as_mut() else {
            return;
        };
        if let Err(f) = k.submit_form(&wake) {
            self.form_ui.focus = Some(f);
        }
    }

    /// While the form shows: its preview and suggestions, and when the
    /// import went through, the panel at the new request.
    fn drive_form(&mut self, ctx: &egui::Context) {
        if !self.visible || !self.in_form() {
            return;
        }
        let wake = self.waker(ctx);
        let Some(k) = self.registry.http.as_mut() else {
            return;
        };
        k.drive_form(&wake);
        let newer = k.import_support().is_some_and(|s| s.newer());
        if let Some(imp) = k.take_imported() {
            self.form_imported(imp, newer);
        }
    }

    /// The import went through: HTTP › Collections › its collection › folder,
    /// the new request highlighted once HTTP is listed again
    /// (`take_jump`), and the footer says where it went. A flow (3.26.0):
    /// the request it was added to, `added flow <name> to <request>`;
    /// 3.37.0 (Kludge 8.9.0): HTTP › Flows, the new flow highlighted.
    fn form_imported(&mut self, imp: sources::kludge::Imported, newer: bool) {
        let from_root = matches!(
            self.form_back,
            Some((
                View::In {
                    source: SourceId::Http,
                    from_root: true,
                    ..
                },
                _
            ))
        );
        // Offered next time (an older Kludge chose `curl` itself).
        if newer && self.cfg.http_import_collection != imp.collection {
            let c = imp.collection.clone();
            self.cfg.http_import_collection = c.clone();
            config::try_update(|cfg| cfg.http_import_collection = c.clone());
        }
        self.form_back = None;
        self.enter_view(View::open(SourceId::Http, 0, from_root));
        let path = if imp.is_flow() {
            imp.matched.clone().unwrap_or_default()
        } else {
            imp.path.clone()
        };
        // 3.37.0 (Kludge 8.9.0): a flow lands in Flows, selected.
        if imp.is_flow()
            && let Some(k) = self.registry.http.as_mut()
            && k.flows_ok() == Some(true)
            && let Some(f) = k.flows_index()
        {
            k.jump_to_flow(
                imp.collection.clone(),
                imp.entry.clone().unwrap_or_default(),
            );
            if let View::In { trail, .. } = &mut self.view {
                *trail = Trail {
                    path: vec![f],
                    above: vec![(f, String::new())],
                };
            }
            self.status = Some((imp.flow_line(), Instant::now()));
            return;
        }
        if let Some(k) = self.registry.http.as_mut() {
            k.jump_to(path);
            // HTTP's level (loading again) until the request is found.
            if let Some(h) = k.http_index()
                && let View::In { trail, .. } = &mut self.view
            {
                *trail = Trail {
                    path: vec![h],
                    above: vec![(h, String::new())],
                };
            }
        }
        let said = if imp.is_flow() {
            imp.flow_line()
        } else {
            format!("added {} to {}", imp.name, imp.collection)
        };
        self.status = Some((said, Instant::now()));
    }

    /// The form's keys, consumed before its fields are drawn.
    fn handle_form_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        if chord(Key::Enter) {
            self.form_submit(ctx);
            return;
        }
        if consume(Modifiers::NONE, Key::Escape) {
            // A highlighted suggestion first, then the form.
            if self.form_ui.pick.take().is_none() {
                self.form_cancel(ctx);
            }
            return;
        }
        let fields = self.form_fields();
        if !fields.contains(&self.form_ui.field) {
            self.form_ui.field = Field::Curl;
            self.form_ui.focus = Some(Field::Curl);
        }
        let field = self.form_ui.field;
        // Up and Down go through the suggestions under the field.
        if field.suggests() {
            let n = self.form_suggestions(field).len();
            if n == 0 {
                self.form_ui.pick = None;
            } else {
                if consume(Modifiers::NONE, Key::ArrowDown) {
                    self.form_ui.pick = Some(self.form_ui.pick.map_or(0, |p| (p + 1).min(n - 1)));
                }
                if consume(Modifiers::NONE, Key::ArrowUp) {
                    self.form_ui.pick = self.form_ui.pick.and_then(|p| p.checked_sub(1));
                }
                self.form_ui.pick = self.form_ui.pick.filter(|&p| p < n);
            }
        }
        // Tab, Shift+Tab, and Enter in a single-line field move to another
        // field now, before the fields are drawn, so keys typed after it
        // in the same frame land in the new one; what was typed before it
        // goes to the old one (the 3.5.0 typing-focus fix).
        let switch = |e: &egui::Event| match e {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.ctrl && !modifiers.command && !modifiers.alt => {
                *key == Key::Tab || (*key == Key::Enter && !modifiers.shift && field.single_line())
            }
            _ => false,
        };
        let found = ctx.input_mut(|i| {
            let at = i.events.iter().position(switch)?;
            let before: Vec<egui::Event> = i.events.drain(..at).collect();
            let ev = i.events.remove(0);
            Some((before, ev))
        });
        if let Some((before, ev)) = found {
            let (back, enter) = match &ev {
                egui::Event::Key { key, modifiers, .. } => {
                    (*key == Key::Tab && modifiers.shift, *key == Key::Enter)
                }
                _ => (false, false),
            };
            let picked = if back {
                None
            } else {
                self.form_ui
                    .pick
                    .take()
                    .and_then(|p| self.form_suggestions(field).get(p).cloned())
            };
            if let Some(f) = self.registry.http.as_mut().and_then(|k| k.form_mut()) {
                if apply_typed(f.text_mut(field), &before) {
                    f.edited(field);
                }
                // A highlighted suggestion fills the field first.
                if let Some(p) = picked {
                    *f.text_mut(field) = p;
                    f.edited(field);
                }
            }
            let n = fields.len();
            let i = fields.iter().position(|&f| f == field).unwrap_or(0);
            let to = if back {
                fields[(i + n - 1) % n]
            } else if enter && i + 1 == n {
                // Enter in the last field stays; Ctrl+Enter imports.
                self.status = Some((format!("{MOD_LABEL}Enter imports"), Instant::now()));
                field
            } else {
                fields[(i + 1) % n]
            };
            self.form_ui.focus = Some(to);
            self.form_ui.pick = None;
        }
        // Give focus where it is wanted (opening, a switch, a click that
        // left nothing focused) before anything is drawn.
        let nothing_focused = ctx.memory(|m| m.focused().is_none());
        let want = self
            .form_ui
            .focus
            .take()
            .or(nothing_focused.then_some(self.form_ui.field));
        if let Some(f) = want {
            let id = form_field_id(f);
            ctx.memory_mut(|m| m.request_focus(id));
            // The caret goes to the end, to carry on writing.
            let len = self
                .registry
                .http
                .as_ref()
                .and_then(|k| k.form())
                .map_or(0, |form| form.text(f).chars().count());
            let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(len),
                )));
            state.store(ctx, id);
            self.form_ui.field = f;
        }
    }

    /// 38 pt: what the form is for, and `importing…` while it runs.
    fn draw_form_header(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.label(
            RichText::new("Import a curl command into HTTP")
                .size(15.0)
                .color(pal.fg),
        );
        let importing = self
            .registry
            .http
            .as_ref()
            .and_then(|k| k.form())
            .is_some_and(|f| f.importing());
        if importing {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("importing…").size(11.0).color(pal.dim));
                ui.add(egui::Spinner::new().size(11.0).color(pal.dim));
            });
        }
    }

    /// The rows band: each field under its label, the preview after the
    /// command, Kludge's refusal under the field it is about, the
    /// suggestions under the field with focus.
    fn draw_form(&mut self, ui: &mut Ui, pal: &Palette) {
        let fields = self.form_fields();
        let focused = self.form_ui.field;
        let Some(k) = self.registry.http.as_ref() else {
            return;
        };
        let Some(form) = k.form() else {
            return;
        };
        let older = k.import_support() == Some(form::Support::Older);
        let suggestions = if focused.suggests() {
            k.suggestions(focused)
        } else {
            Vec::new()
        };
        let tags: Vec<(Field, String)> = Field::ALL
            .iter()
            .map(|&f| {
                let tag = match f {
                    Field::Curl => String::new(),
                    Field::Collection if form.collection.trim().is_empty() => "required".into(),
                    Field::Collection if form.collection.contains('/') => {
                        "a collection name has no /".into()
                    }
                    Field::Folder if form::folder_problem(&form.folder).is_some() => {
                        "an empty folder name".into()
                    }
                    Field::Collection if k.is_new(f) => "new collection".into(),
                    Field::Folder if k.is_new(f) => "new folder".into(),
                    Field::Folder => "optional".into(),
                    Field::Name if !form.name_typed && !form.name.is_empty() => {
                        "Kludge's name for it; type your own".into()
                    }
                    Field::Name if form.name.trim().is_empty() => "required".into(),
                    Field::Flow if form.flow.trim().is_empty() => {
                        "required: Kludge captured no value to name it".into()
                    }
                    Field::Flow if !form.flow_typed => {
                        "Kludge's name for it (the first value it captured); type your own".into()
                    }
                    _ => String::new(),
                };
                (f, tag)
            })
            .collect();
        let preview = preview_job(&form.preview, older, pal);
        let refusals: Vec<(Field, Option<String>)> = Field::ALL
            .iter()
            .map(|&f| (f, form.refusal(f.about()).map(str::to_string)))
            .collect();
        let general = form
            .refusal(sources::kludge::About::Form)
            .map(str::to_string);
        let replace = form.offers_replace();
        let error = Color32::from_rgb(230, 80, 70);
        let rect = ui.max_rect().shrink2(egui::vec2(PAD, 6.0));
        let mut clicked: Option<String> = None;
        let mut edited: Vec<Field> = Vec::new();
        let mut has_focus = None;
        let Some(form) = self.registry.http.as_mut().and_then(|k| k.form_mut()) else {
            return;
        };
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("pluck-form")
                .show(ui, |ui| {
                    ui.set_width(rect.width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for &f in &fields {
                        let tag = tags.iter().find(|(t, _)| *t == f).map_or("", |(_, t)| t);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(f.label()).size(11.0).color(pal.fg));
                            if !tag.is_empty() {
                                ui.label(RichText::new(tag).size(10.5).color(pal.dim));
                            }
                        });
                        let frame = egui::Frame::new()
                            .fill(pal.hover)
                            .stroke(Stroke::new(
                                1.0,
                                if f == focused { pal.accent } else { pal.border },
                            ))
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(6, 4));
                        let edit = if f == Field::Curl {
                            egui::TextEdit::multiline(form.text_mut(f))
                                .desired_rows(4)
                                .font(FontId::monospace(12.0))
                                .hint_text(RichText::new("paste a curl command").color(pal.dim))
                        } else {
                            egui::TextEdit::singleline(form.text_mut(f))
                                .font(FontId::proportional(13.0))
                        };
                        let resp = ui.add(
                            edit.id(form_field_id(f))
                                .text_color(pal.fg)
                                .frame(frame)
                                .lock_focus(true)
                                .desired_width(f32::INFINITY),
                        );
                        if resp.changed() {
                            edited.push(f);
                        }
                        if resp.has_focus() {
                            has_focus = Some(f);
                        }
                        if let Some(Some(msg)) =
                            refusals.iter().find(|(t, _)| *t == f).map(|(_, m)| m)
                        {
                            ui.add(
                                egui::Label::new(RichText::new(msg).size(11.0).color(error)).wrap(),
                            );
                        }
                        if matches!(f, Field::Name | Field::Flow) && replace {
                            ui.label(
                                RichText::new(format!("{MOD_LABEL}Enter again replaces it"))
                                    .size(11.0)
                                    .color(pal.accent),
                            );
                        }
                        // The suggestions of the field with focus.
                        if f == focused && !suggestions.is_empty() {
                            for (i, sug) in suggestions.iter().enumerate() {
                                let (r, resp) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), 20.0),
                                    Sense::click(),
                                );
                                if self.form_ui.pick == Some(i) {
                                    ui.painter().rect_filled(r, 4.0, pal.selection);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(r, 4.0, pal.hover);
                                }
                                ui.painter().text(
                                    egui::pos2(r.left() + 8.0, r.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    sug,
                                    FontId::proportional(12.5),
                                    pal.fg,
                                );
                                if resp.clicked() {
                                    clicked = Some(sug.clone());
                                }
                            }
                        }
                        // The preview, after the command.
                        if f == Field::Curl {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Preview").size(11.0).color(pal.fg));
                            ui.add(egui::Label::new(preview.clone()).wrap());
                        }
                        ui.add_space(6.0);
                    }
                    if older {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{}: Kludge names it and puts it in the curl collection; \
                                     {MOD_LABEL}Enter imports",
                                    form::OLDER
                                ))
                                .size(11.0)
                                .color(pal.dim),
                            )
                            .wrap(),
                        );
                    }
                    if let Some(msg) = &general {
                        ui.add(egui::Label::new(RichText::new(msg).size(11.0).color(error)).wrap());
                    }
                });
        });
        for f in edited {
            form.edited(f);
            self.form_ui.pick = None;
        }
        // A clicked suggestion fills the field; on to the next one.
        if let Some(sug) = clicked {
            *form.text_mut(focused) = sug;
            form.edited(focused);
            let i = fields.iter().position(|&f| f == focused).unwrap_or(0);
            self.form_ui.focus = Some(fields[(i + 1).min(fields.len() - 1)]);
            self.form_ui.pick = None;
        }
        if let Some(f) = has_focus {
            self.form_ui.field = f;
        }
    }

    /// The form's footer: the keys for the field with focus.
    fn form_footer_text(&self) -> String {
        let m = MOD_LABEL;
        let field = self.form_ui.field;
        let several = self.form_fields().len() > 1;
        let replace = self
            .registry
            .http
            .as_ref()
            .and_then(|k| k.form())
            .is_some_and(|f| f.offers_replace());
        let mut v: Vec<String> = Vec::new();
        if field.suggests() && !self.form_suggestions(field).is_empty() {
            v.push("Up Down suggestions".into());
            v.push("Tab pick".into());
        } else if several {
            v.push("Tab next field".into());
        }
        v.push(if field.single_line() {
            "Enter next field".into()
        } else {
            "Enter newline".into()
        });
        if several {
            v.push("Shift+Tab back".into());
        }
        v.push(if replace {
            format!("{m}Enter replace it")
        } else {
            format!("{m}Enter import")
        });
        v.push("Esc cancel".into());
        v.join("   ")
    }

    // ───────────────────────── Edit and send (3.18.0) ─────────────────────────

    /// The form (its text is HTTP's, loading `http show --json`); Esc comes
    /// back to the row or detail it was opened from.
    fn open_edit_form(&mut self) {
        let back = if self.edit_open() {
            self.form_back.take()
        } else {
            Some((self.view.clone(), self.selected))
        };
        self.drop_detail();
        self.view = View::EditSend;
        self.query.clear();
        self.form_back = back;
        self.edit_ui = EditUi::new();
    }

    /// Esc in the form: back where it was opened from; nothing was sent.
    fn edit_cancel(&mut self, ctx: &egui::Context) {
        if let Some(h) = self.registry.http.as_mut() {
            h.close_edit_form();
        }
        match self.form_back.take() {
            Some((view, selected)) => {
                self.enter_view(view);
                self.selected = selected;
                self.scroll_to_selected = true;
            }
            None => self.hide(ctx),
        }
    }

    /// Ctrl+Enter in the form: send it; the form stays until Kludge
    /// took the edit (`drive_edit`), so a refusal shows under it.
    fn edit_submit(&mut self, ctx: &egui::Context) {
        let wake = self.waker(ctx);
        let Some(h) = self.registry.http.as_mut() else {
            return;
        };
        if let Err(e) = h.submit_edit_send(&wake) {
            self.status = Some((e, Instant::now()));
        }
    }

    /// While the form shows: `http show`'s answer, and once a send went,
    /// its run view over where the form was opened from.
    fn drive_edit(&mut self, ctx: &egui::Context) {
        if !self.visible || !self.edit_open() {
            return;
        }
        let Some(id) = self
            .registry
            .http
            .as_mut()
            .and_then(|h| h.drive_edit_form())
        else {
            return;
        };
        if let Some((view, selected)) = self.form_back.take() {
            self.view = view;
            self.selected = selected;
            self.query.clear();
        }
        self.open_detail(ctx, SourceId::Http, id);
    }

    /// The form is a provider's (3.31.0): the runprovider request, its
    /// body the provider's.
    fn edit_is_provider(&self) -> bool {
        self.registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .is_some_and(|f| f.is_provider())
    }

    /// Ctrl+s in a provider's form (3.31.0): its body saved as the
    /// provider's entry (over a saved one, a second Ctrl+s); what it says
    /// shows under the form, which stays open.
    fn edit_save(&mut self, ctx: &egui::Context) {
        let wake = self.waker(ctx);
        let Some(h) = self.registry.http.as_mut() else {
            return;
        };
        if let Err(e) = h.save_provider(&wake) {
            self.status = Some((e, Instant::now()));
        }
    }

    fn edit_fields(&self) -> Vec<EditField> {
        self.registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .map_or_else(|| vec![EditField::Method], |f| f.fields())
    }

    /// The form's keys, consumed before its fields are drawn.
    fn handle_edit_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        if chord(Key::Enter) {
            self.edit_submit(ctx);
            return;
        }
        if consume(Modifiers::NONE, Key::Escape) {
            // 3.31.0: while Ctrl+s asks, Esc keeps the saved entry (the
            // form stays).
            let kept = self
                .registry
                .http
                .as_mut()
                .is_some_and(|h| h.keep_provider_entry());
            if !kept {
                self.edit_cancel(ctx);
            }
            return;
        }
        // Ctrl+d (3.30.0): the request as sent, over the form.
        if chord(Key::D) {
            self.edit_as_sent(ctx);
            return;
        }
        // Ctrl+s (3.31.0): a provider's body saved as its entry.
        if self.edit_is_provider() && chord(Key::S) {
            self.edit_save(ctx);
            return;
        }
        let field = self.edit_ui.field;
        // Left and Right on the Auth row (3.24.0): its choice.
        if field == EditField::Auth {
            for (k, back) in [(Key::ArrowLeft, true), (Key::ArrowRight, false)] {
                if consume(Modifiers::NONE, k)
                    && let Some(f) = self.registry.http.as_mut().and_then(|h| h.edit_form_mut())
                {
                    f.cycle_auth(back);
                }
            }
        }
        // Ctrl+n a header row; Ctrl+Backspace removes the one with focus.
        if chord(Key::N)
            && let Some(f) = self.registry.http.as_mut().and_then(|h| h.edit_form_mut())
        {
            self.edit_ui.focus = Some(f.add_header());
        }
        if let Some(i) = field.header()
            && (chord(Key::Backspace) || chord(Key::Delete))
            && let Some(f) = self.registry.http.as_mut().and_then(|h| h.edit_form_mut())
        {
            self.edit_ui.focus = Some(f.remove_header(i));
        }
        let fields = self.edit_fields();
        if !fields.contains(&self.edit_ui.field) {
            self.edit_ui.field = EditField::Method;
            self.edit_ui.focus.get_or_insert(EditField::Method);
        }
        let field = self.edit_ui.field;
        // Tab, Shift+Tab and Enter in a single-line field move on now, so
        // what was typed before goes to the old field (as the Import curl
        // form does).
        let switch = |e: &egui::Event| match e {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.ctrl && !modifiers.command && !modifiers.alt => {
                *key == Key::Tab || (*key == Key::Enter && !modifiers.shift && field.single_line())
            }
            _ => false,
        };
        let found = ctx.input_mut(|i| {
            let at = i.events.iter().position(switch)?;
            let before: Vec<egui::Event> = i.events.drain(..at).collect();
            let ev = i.events.remove(0);
            Some((before, ev))
        });
        if let Some((before, ev)) = found {
            // The form moves focus itself: egui's own Tab move (read from
            // the pass's input before this) is cancelled, or Tab skipped a
            // field (3.24.0).
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            let back =
                matches!(&ev, egui::Event::Key { key: Key::Tab, modifiers, .. } if modifiers.shift);
            if let Some(t) = self
                .registry
                .http
                .as_mut()
                .and_then(|h| h.edit_form_mut())
                .and_then(|f| f.text_mut(field))
            {
                apply_typed(t, &before);
            }
            let n = fields.len();
            let i = fields.iter().position(|&f| f == field).unwrap_or(0);
            self.edit_ui.focus = Some(if back {
                fields[(i + n - 1) % n]
            } else {
                fields[(i + 1) % n]
            });
        }
        let nothing_focused = ctx.memory(|m| m.focused().is_none());
        let want = self
            .edit_ui
            .focus
            .take()
            .or(nothing_focused.then_some(self.edit_ui.field));
        if let Some(f) = want {
            let id = edit_field_id(f);
            ctx.memory_mut(|m| m.request_focus(id));
            let len = self
                .registry
                .http
                .as_ref()
                .and_then(|h| h.edit_form())
                .map_or(0, |form| form.text(f).chars().count());
            let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(len),
                )));
            state.store(ctx, id);
            self.edit_ui.field = f;
        }
    }

    /// 38 pt: what is being sent, and `loading…` while Kludge answers.
    fn draw_edit_header(&mut self, ui: &mut Ui, pal: &Palette) {
        let (title, busy) = self
            .registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .map_or((String::new(), None), |f| {
                let busy = match f.state {
                    EditState::Loading => Some("loading…"),
                    EditState::Sending(_) => Some("sending…"),
                    _ => None,
                };
                (f.title.clone(), busy)
            });
        ui.label(
            RichText::new(format!("Edit and send: {title}"))
                .size(15.0)
                .color(pal.fg),
        );
        if let Some(what) = busy {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(what).size(11.0).color(pal.dim));
                ui.add(egui::Spinner::new().size(11.0).color(pal.dim));
            });
        }
    }

    /// The rows band: Method, URL, a row per header (name, value), the
    /// headers the collection adds (read-only), Body, what is wrong under
    /// the field it is about, and that nothing is saved.
    fn draw_edit(&mut self, ui: &mut Ui, pal: &Palette) {
        let focused = self.edit_ui.field;
        let error = Color32::from_rgb(230, 80, 70);
        let rect = ui.max_rect().shrink2(egui::vec2(PAD, 6.0));
        let Some(form) = self.registry.http.as_mut().and_then(|h| h.edit_form_mut()) else {
            return;
        };
        let mut has_focus = None;
        let mut add = false;
        let mut remove = None;
        let problem = form.error.clone();
        let said = |ui: &mut Ui, at: Option<EditField>| {
            if let Some((f, msg)) = &problem
                && *f == at
            {
                ui.add(egui::Label::new(RichText::new(msg).size(11.0).color(error)).wrap());
            }
        };
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("pluck-edit")
                .show(ui, |ui| {
                    ui.set_width(rect.width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    match &form.state {
                        EditState::Loading => {
                            ui.label(
                                RichText::new("asking Kludge for the request (masked)…")
                                    .color(pal.dim),
                            );
                            return;
                        }
                        EditState::Failed(e) => {
                            ui.add(
                                egui::Label::new(RichText::new(e).size(12.0).color(error)).wrap(),
                            );
                            return;
                        }
                        EditState::Ready | EditState::Sending(_) => {}
                    }
                    let frame = |f: EditField| {
                        egui::Frame::new()
                            .fill(pal.hover)
                            .stroke(Stroke::new(
                                1.0,
                                if f == focused { pal.accent } else { pal.border },
                            ))
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(6, 4))
                    };
                    let label = |ui: &mut Ui, text: &str, tag: &str| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(text).size(11.0).color(pal.fg));
                            if !tag.is_empty() {
                                ui.label(RichText::new(tag).size(10.5).color(pal.dim));
                            }
                        });
                    };
                    // 3.24.0 (Kludge 7.7.0): Auth for this send.
                    if form.auth_shown {
                        label(ui, "Auth", "Left/Right: as saved, a preset, or a token, this send only");
                        // A field like the others (Tab, focus), its text a
                        // copy: Left and Right are taken before it draws.
                        let mut shown = format!("‹  {}  ›", form.auth_words());
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut shown)
                                .id(edit_field_id(EditField::Auth))
                                .font(FontId::monospace(12.5))
                                .text_color(pal.fg)
                                .frame(frame(EditField::Auth))
                                .desired_width(f32::INFINITY),
                        );
                        if resp.has_focus() {
                            has_focus = Some(EditField::Auth);
                        }
                        said(ui, Some(EditField::Auth));
                        if form.auth == AuthPick::Paste {
                            let f = EditField::AuthToken;
                            if let Some(t) = form.text_mut(f) {
                                let resp = ui.add(
                                    egui::TextEdit::singleline(t)
                                        .id(edit_field_id(f))
                                        .password(true)
                                        .hint_text("paste the token (hidden, sent on stdin)")
                                        .font(FontId::monospace(12.5))
                                        .text_color(pal.fg)
                                        .frame(frame(f))
                                        .desired_width(f32::INFINITY),
                                );
                                if resp.has_focus() {
                                    has_focus = Some(f);
                                }
                            }
                            if let Some(c) = form.clip.as_ref().filter(|_| form.token_is_clip()) {
                                ui.label(
                                    RichText::new(format!(
                                        "{} is in it, hidden; type over it to send another",
                                        c.words(std::time::SystemTime::now())
                                    ))
                                    .size(10.5)
                                    .color(pal.dim),
                                );
                            }
                            said(ui, Some(f));
                        }
                        ui.add_space(4.0);
                    }
                    for f in [EditField::Method, EditField::Url] {
                        let (name, tag) = match f {
                            EditField::Method => ("Method", "GET POST PUT PATCH DELETE HEAD OPTIONS"),
                            _ if form.masked(f) => ("URL", "holds a secret (********): left as it is, kept"),
                            _ => ("URL", "{{KEY}} resolves as it does on any send"),
                        };
                        label(ui, name, tag);
                        if let Some(t) = form.text_mut(f) {
                            let resp = ui.add(
                                egui::TextEdit::singleline(t)
                                    .id(edit_field_id(f))
                                    .font(FontId::monospace(12.5))
                                    .text_color(pal.fg)
                                    .frame(frame(f))
                                    .desired_width(f32::INFINITY),
                            );
                            if resp.has_focus() {
                                has_focus = Some(f);
                            }
                        }
                        said(ui, Some(f));
                        ui.add_space(4.0);
                    }
                    label(ui, "Headers", "the request's own, a row each: name, value");
                    let width = ui.available_width();
                    for i in 0..form.headers.len() {
                        let (nf, vf) = (EditField::HeaderName(i), EditField::HeaderValue(i));
                        let masked = form.masked(vf);
                        // Off As saved, Auth sets it (3.24.0): dim.
                        let by_auth = form.set_by_auth(i);
                        let off = form.headers[i].off || by_auth;
                        ui.horizontal(|ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut form.headers[i].name)
                                    .id(edit_field_id(nf))
                                    .font(FontId::monospace(12.5))
                                    .text_color(if off { pal.dim } else { pal.fg })
                                    .frame(frame(nf))
                                    .desired_width(width * 0.3),
                            );
                            if resp.has_focus() {
                                has_focus = Some(nf);
                            }
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut form.headers[i].value)
                                    .id(edit_field_id(vf))
                                    .font(FontId::monospace(12.5))
                                    .text_color(if masked || off { pal.dim } else { pal.fg })
                                    .frame(frame(vf))
                                    .desired_width(width * 0.55),
                            );
                            if resp.has_focus() {
                                has_focus = Some(vf);
                            }
                            if by_auth {
                                ui.label(RichText::new("set by Auth").size(10.5).color(pal.dim));
                            } else if off {
                                ui.label(RichText::new("off").size(10.5).color(pal.dim));
                            }
                            if ui
                                .add(
                                    egui::Label::new(RichText::new("×").color(pal.dim))
                                        .sense(Sense::click()),
                                )
                                .on_hover_text(format!("{MOD_LABEL}Backspace removes it"))
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                        said(ui, Some(nf));
                        said(ui, Some(vf));
                    }
                    if ui
                        .add(
                            egui::Label::new(
                                RichText::new(format!("+ add a header ({MOD_LABEL}n)"))
                                    .size(11.5)
                                    .color(pal.accent),
                            )
                            .sense(Sense::click()),
                        )
                        .clicked()
                    {
                        add = true;
                    }
                    if form.headers.iter().any(|h| h.value.contains("********")) {
                        ui.label(
                            RichText::new(
                                "******** is a secret Kludge masked: left as it is, the saved one is sent",
                            )
                            .size(10.5)
                            .color(pal.dim),
                        );
                    }
                    if !form.orig.inherited.is_empty() {
                        ui.add_space(2.0);
                        label(ui, "Also sent", "from the collection or folder (name one above to override)");
                        for (k, v) in &form.orig.inherited {
                            let v = if crate::sources::cli::secret_span(&format!("{k}: {v}")).is_some() {
                                crate::sources::mask(v)
                            } else {
                                v.clone()
                            };
                            ui.label(
                                RichText::new(format!("{k}: {v}"))
                                    .font(FontId::monospace(11.5))
                                    .color(pal.dim),
                            );
                        }
                    }
                    ui.add_space(4.0);
                    if form.orig.body_fixed() {
                        label(ui, "Body", &format!("a {} body: edit it in Kludge", form.orig.body_kind));
                    } else {
                        let tag = if form.masked(EditField::Body) {
                            "holds a secret (********): left as it is, kept"
                        } else if form.body_start != form.orig.body.clone().unwrap_or_default() {
                            "JSON shown pretty; sent as you leave it"
                        } else {
                            ""
                        };
                        label(ui, "Body", tag);
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut form.body)
                                .id(edit_field_id(EditField::Body))
                                .desired_rows(8)
                                .font(FontId::monospace(12.0))
                                .text_color(pal.fg)
                                .frame(frame(EditField::Body))
                                .lock_focus(true)
                                .desired_width(f32::INFINITY),
                        );
                        if resp.has_focus() {
                            has_focus = Some(EditField::Body);
                        }
                        said(ui, Some(EditField::Body));
                    }
                    said(ui, None);
                    // 3.31.0: Ctrl+s's question, or how a save went.
                    if let Some(line) = form.provider.as_ref().and_then(|p| p.line.as_ref()) {
                        ui.add(
                            egui::Label::new(RichText::new(line).size(11.5).color(pal.accent))
                                .wrap(),
                        );
                    }
                    ui.add_space(6.0);
                    let saved = match &form.provider {
                        Some(p) if p.save_refused.is_none() => format!(
                            "Nothing here is saved to Kludge unless you press {MOD_LABEL}{SAVE_KEY}: it saves the body, and only the body, as {}'s entry. Sending never saves.",
                            p.name
                        ),
                        _ => "Nothing here is saved to Kludge: it changes this one send only.".into(),
                    };
                    ui.add(
                        egui::Label::new(RichText::new(saved).size(11.0).color(pal.dim)).wrap(),
                    );
                });
        });
        if add {
            self.edit_ui.focus = Some(form.add_header());
        }
        if let Some(i) = remove {
            self.edit_ui.focus = Some(form.remove_header(i));
        }
        if let Some(f) = has_focus {
            self.edit_ui.field = f;
        }
    }

    /// The form's footer: its keys, and that nothing is saved.
    /// 3.30.0: send, as sent and back first (a compact footer keeps the
    /// first keys that fit).
    fn edit_footer_text(&self) -> String {
        let m = MOD_LABEL;
        // 3.31.0: a provider's form saves its body (Kludge 8.4.0) and
        // shows the body as Kludge fills it.
        let provider = self
            .registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .and_then(|f| f.provider.as_ref());
        let mut v: Vec<String> = match provider {
            Some(p) => {
                let mut v = vec![format!("{m}Enter send")];
                if p.save_refused.is_none() {
                    v.push(format!("{m}{SAVE_KEY} save body"));
                }
                v.extend([format!("{m}{AS_SENT_KEY} as filled"), "Esc back".into()]);
                v
            }
            None => vec![
                format!("{m}Enter send"),
                format!("{m}{AS_SENT_KEY} as sent"),
                "Esc back".into(),
            ],
        };
        if self.edit_ui.field == EditField::Auth {
            v.push("Left/Right auth".into());
        }
        v.push("Tab next field".into());
        if self.edit_ui.field.single_line() {
            v.push("Enter next field".into());
        }
        v.push(format!("{m}n add header"));
        if self.edit_ui.field.header().is_some() {
            v.push(format!("{m}Backspace remove header"));
        }
        v.join("   ")
    }

    /// Ctrl+d in the form (3.30.0): the request as sent (`http show`,
    /// resolved, masked; a flow's with `--entry`), over the form, which
    /// keeps what was typed.
    fn edit_as_sent(&mut self, ctx: &egui::Context) {
        let Some(n) = self
            .registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .map(|f| f.node)
        else {
            return;
        };
        self.open_detail(ctx, SourceId::Http, n as u64);
    }

    /// Out of the request as sent: the form, as it was typed.
    fn back_to_edit(&mut self) {
        self.drop_detail();
        self.edit_ui.focus = Some(self.edit_ui.field);
    }

    /// The request as sent over the form: Esc, Left and Ctrl+d go back to
    /// the form; Ctrl+Enter sends the form from here; Ctrl+Shift+Enter
    /// (the form's key before 3.30.0) is the form again. The rest is any
    /// detail's (scroll, Ctrl+e reveal, Ctrl+c copy).
    fn handle_as_sent_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        let shift_chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND | Modifiers::SHIFT, k))
                || consume(Modifiers::CTRL | Modifiers::SHIFT, k)
        };
        // Before Ctrl+Enter, which would match it.
        if shift_chord(Key::Enter) {
            self.back_to_edit();
            return;
        }
        if chord(Key::Enter) {
            self.back_to_edit();
            self.edit_submit(ctx);
            return;
        }
        if consume(Modifiers::NONE, Key::Escape)
            || chord(Key::D)
            || (self.json_view().is_none() && consume(Modifiers::NONE, Key::ArrowLeft))
        {
            self.back_to_edit();
            return;
        }
        self.handle_detail_keys(ctx);
    }

    /// The request as sent's title (`As sent: GET ping`, a flow's with
    /// it), over the form (None: not shown).
    fn as_sent_title(&self) -> Option<String> {
        if !self.as_sent() {
            return None;
        }
        let form = self.registry.http.as_ref()?.edit_form()?;
        let what = form.title.clone();
        // 3.31.0: a provider's is the body Kludge fills.
        let label = if form.is_provider() {
            "As filled"
        } else {
            "As sent"
        };
        Some(if self.revealed {
            format!("{label}: {what} (revealed)")
        } else {
            format!("{label}: {what}")
        })
    }

    /// The request as sent's footer: back, send, reveal first.
    fn as_sent_footer_text(&self) -> String {
        let m = MOD_LABEL;
        let v = [
            "Esc back to the form".to_string(),
            format!("{m}Enter send"),
            if self.revealed {
                format!("{m}e hide")
            } else {
                format!("{m}e reveal")
            },
            format!("{m}c copy"),
            "Up Down scroll".into(),
        ];
        v.join("   ")
    }

    /// Signal a process, report it in the footer, stay open.
    fn signal(&mut self, pid: u32, force: bool) {
        let msg = self.registry.processes.signal(pid, force);
        self.status = Some((msg, Instant::now()));
        self.refresh_processes(true);
    }

    /// Hide, give focus back to the app that had it, and paste on a
    /// worker thread (keychain fetch + clipboard write + key synth).
    fn paste_item(&mut self, ctx: &egui::Context, row: Row) {
        if !matches!(row, Row::Item(_) | Row::Secret(_)) {
            return;
        }
        self.hide(ctx);
        std::thread::spawn(move || match row {
            Row::Item(item) => paste::paste_item(item, true),
            Row::Secret(s) => match store::fetch_secret(&s) {
                Ok(v) => paste::paste_secret(v, true),
                Err(e) => say!("secret fetch failed: {e}"),
            },
            Row::Line { .. }
            | Row::Source(_)
            | Row::Node { .. }
            | Row::Menu { .. }
            | Row::Jump { .. } => {}
        });
    }

    /// A slot hotkey while the panel is open: close it, hand focus back,
    /// then paste. (When the panel is hidden the hotkey thread calls
    /// `paste_slot_direct` itself — no frame runs in that state.)
    fn paste_slot(&mut self, ctx: &egui::Context, slot: usize) {
        self.hide(ctx);
        paste_slot_direct_with(slot, true);
    }

    /// Esc with nothing being named: out of a detail view, up one level of
    /// a tree source, up to the root when we came from there; otherwise
    /// close (a menu is answered "cancelled").
    fn back_or_close(&mut self, ctx: &egui::Context) {
        if self.detail.is_some() {
            self.leave_detail(ctx);
            return;
        }
        if self.ascend() {
            return;
        }
        match self.view {
            View::In {
                from_root: true, ..
            }
            | View::Group {
                from_root: true, ..
            } => self.go_root(),
            View::In {
                source: SourceId::Menu,
                ..
            } => self.finish_menu(ctx, None),
            _ => self.hide(ctx),
        }
    }

    /// A detail view's keys: scroll, copy, back.
    fn handle_detail_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        // Ctrl+Shift+<key> (3.18.0: Ctrl+Shift+Enter, Edit and send).
        let shift_chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND | Modifiers::SHIFT, k))
                || consume(Modifiers::CTRL | Modifiers::SHIFT, k)
        };
        // A JSON body's keys first (3.19.0): Up and Down move its cursor
        // line, Left folds (and, with nothing to fold, goes back below).
        if self.json_keys(ctx) {
            return;
        }
        if consume(Modifiers::NONE, Key::Escape) || consume(Modifiers::NONE, Key::ArrowLeft) {
            self.leave_detail(ctx);
            return;
        }
        // Shift+Enter in a Repos preview (3.29.0): the file's page, in a
        // pane of the browser.
        if let Some(OpenDetail {
            source: SourceId::Repos,
            id,
        }) = self.detail
            && let Some(op) = self
                .registry
                .repos
                .as_ref()
                .and_then(|r| r.page_op(id, &[]))
            && consume(Modifiers::SHIFT, Key::Enter)
        {
            self.browser_op(ctx, op);
            return;
        }
        // Ctrl+Shift+e on a request's detail: Open in Kludge (3.19.0).
        if let Some(OpenDetail {
            source: SourceId::Http,
            id,
        }) = self.detail
            && self.json_view().is_none()
            && shift_chord(Key::E)
        {
            self.open_request_in_kludge(ctx, id);
            return;
        }
        let page = (self.cfg.panel_rows as f32 * ROW_HEIGHT - 24.0).max(60.0);
        let step = |k: Key| match k {
            Key::ArrowDown => 40.0,
            Key::ArrowUp => -40.0,
            Key::PageDown => page,
            Key::PageUp => -page,
            _ => 0.0,
        };
        for k in [Key::ArrowDown, Key::ArrowUp, Key::PageDown, Key::PageUp] {
            if consume(Modifiers::NONE, k) {
                self.detail_scroll = Some((self.detail_offset + step(k)).max(0.0));
                // Up leaves a run's tail; down to the bottom follows it again.
                if matches!(k, Key::ArrowUp | Key::PageUp) {
                    self.detail_follow = false;
                }
            }
        }
        // Home: the first line; End: the last (a run view follows it).
        if consume(Modifiers::NONE, Key::Home) {
            self.detail_scroll = Some(0.0);
            self.detail_follow = false;
        }
        if consume(Modifiers::NONE, Key::End) {
            if self.detail_run {
                self.detail_follow = true;
            } else {
                self.detail_scroll = Some(self.detail_max);
            }
        }
        if chord(Key::Comma) {
            self.hide(ctx);
            crate::open_settings();
            return;
        }
        let Some(OpenDetail { source, id }) = self.detail.clone() else {
            return;
        };
        let wake = self.waker(ctx);
        // Ctrl+e: the secrets shown or masked again.
        if chord(Key::E) {
            let body = self.detail_content().map(|d| d.body);
            let can = body.as_ref().is_some_and(sources::Body::has_secret)
                || self.registry.get(source).is_some_and(|s| s.can_reveal(id));
            if can {
                self.revealed = !self.revealed;
                let on = self.revealed;
                if let Some(s) = self.registry.get_mut(source) {
                    s.reveal(id, on, &wake);
                }
            }
        }
        // Ctrl+c copies the real values, revealed or not; with a secret in
        // it the clipboard history skips it.
        if chord(Key::C) {
            let msg = match self
                .registry
                .get_mut(source)
                .and_then(|s| s.copy_detail(id, &wake))
            {
                Some(msg) => msg,
                None => match self.detail_content().and_then(|d| d.body.copy_text()) {
                    Some((text, secret)) => match paste::copy_text(&text, !secret) {
                        Ok(()) => "copied".to_string(),
                        Err(e) => e,
                    },
                    None => "nothing to copy yet".to_string(),
                },
            };
            self.status = Some((msg, Instant::now()));
        }
        // Ctrl+p in a Repos preview that is not code (3.29.0): the raw
        // link (the code view's own Ctrl+p copies it there).
        if source == SourceId::Repos
            && chord(Key::P)
            && let Some(msg) = self.registry.repos.as_ref().and_then(|r| r.copy_link(id))
        {
            self.status = Some((msg, Instant::now()));
        }
        // Ctrl+j (3.18.0) copies a JSON body pretty-printed.
        if chord(Key::J)
            && let Some(msg) = self
                .registry
                .get_mut(source)
                .and_then(|s| s.copy_pretty(id))
        {
            self.status = Some((msg, Instant::now()));
        }
        // A Folders run view (Unreleased): Ctrl+k stops it, Ctrl+Enter
        // opens the pull request it made.
        if source == SourceId::Folders && self.folders_detail_keys(ctx, id, &chord) {
            return;
        }
        // Ctrl+k stops a running run view.
        if matches!(source, SourceId::Kludge | SourceId::Http)
            && chord(Key::K)
            && let Some(k) = self.registry.kludge_of_mut(source)
            && k.stop(id)
        {
            self.status = Some(("stopping…".into(), Instant::now()));
        }
        // Ctrl+Shift+Enter on a request's detail (or its send's view):
        // Edit and send (3.18.0). Before Ctrl+Enter, which it would match.
        if source == SourceId::Http && self.detail.is_some() && shift_chord(Key::Enter) {
            match self
                .registry
                .http
                .as_ref()
                .and_then(|k| k.ctrl_shift_enter(id))
            {
                Some(op) => self.kludge_op(ctx, source, op),
                None => {
                    self.status = Some((
                        "Edit and send is for a saved request".into(),
                        Instant::now(),
                    ))
                }
            }
            return;
        }
        // Ctrl+Enter on a Kludge row's detail does what it does on the row.
        if let Some(OpenDetail { source, id }) = self.detail
            && matches!(source, SourceId::Kludge | SourceId::Http)
            && chord(Key::Enter)
            && let Some(op) = self
                .registry
                .kludge_of(source)
                .and_then(|k| k.ctrl_enter(id))
        {
            self.kludge_op(ctx, source, op);
        }
        // An Issei run view: Ctrl+k sends its one SIGTERM; Ctrl+Enter
        // launches again (with --force after pre-flight warnings) or preps
        // a story's branches.
        if source == SourceId::Issei
            && chord(Key::K)
            && let Some(msg) = self.registry.issei.as_mut().and_then(|i| i.stop(id, &wake))
        {
            self.status = Some((msg, Instant::now()));
        }
        // A Running in Ply row's detail: Ctrl+g goes to its pane (and
        // the panel hides once Ply is there, 3.22.1).
        if source == SourceId::Issei
            && chord(Key::G)
            && let Some(msg) = self
                .registry
                .issei
                .as_mut()
                .and_then(|i| i.focus(id, &wake))
        {
            self.handoff = true;
            self.status = Some((msg, Instant::now()));
        }
        if let Some(OpenDetail {
            source: SourceId::Issei,
            id,
        }) = self.detail
            && chord(Key::Enter)
            && let Some(op) = self.registry.issei.as_ref().and_then(|i| i.ctrl_enter(id))
        {
            self.issei_op(ctx, op);
        }
        // An Artifactory version's detail: Ctrl+Enter restores it (twice).
        if source == SourceId::Artifactory
            && chord(Key::Enter)
            && let Some(msg) = self
                .registry
                .artifactory
                .as_mut()
                .and_then(|a| a.restore(id, &wake))
        {
            self.status = Some((msg, Instant::now()));
        }
    }

    /// The open source's key editor (Kludge's profiles, Issei's env).
    fn editor(&self) -> Option<&dyn KeyEditor> {
        self.registry.editor(self.open_source()?)
    }

    fn editor_mut(&mut self) -> Option<&mut dyn KeyEditor> {
        let id = self.open_source()?;
        self.registry.editor_mut(id)
    }

    /// The keys of a level of keys, in a source that has them (Kludge's
    /// profiles, Issei's env): Ctrl+e reveals them, Ctrl+n adds one (also
    /// on an empty level's dim row), Ctrl+Backspace on a key deletes it
    /// on a second press. True when one acted.
    fn key_chords(
        &mut self,
        ctx: &egui::Context,
        row: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
    ) -> bool {
        let Some(source) = self.open_source() else {
            return false;
        };
        if self.registry.editor(source).is_none() {
            return false;
        }
        let wake = self.waker(ctx);
        let path = self
            .view
            .trail()
            .map(|t| t.path.clone())
            .unwrap_or_default();
        let (row_id, leaf) = match row {
            Some(Row::Node {
                source: s,
                id,
                child,
                dim: false,
                ..
            }) if *s == source => (Some(*id), child.is_none()),
            _ => (None, false),
        };
        if chord(Key::E) {
            if let Some(msg) = self
                .registry
                .editor_mut(source)
                .and_then(|e| e.toggle_env_reveal(&path, &wake))
            {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        if chord(Key::N)
            && let Some(e) = self.registry.editor_mut(source)
        {
            if e.begin_new(&path, row_id) {
                self.mode = Mode::KeyName;
                self.query.clear();
                self.focus_search = true;
            }
            return true;
        }
        if let (Some(id), true) = (row_id, leaf)
            && (chord(Key::Backspace) || chord(Key::Delete))
        {
            if let Some(msg) = self
                .registry
                .editor_mut(source)
                .and_then(|e| e.delete_key(id, &wake))
            {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        false
    }

    /// Kludge's keys on a row (in the source, or a root search hit; also
    /// HTTP's, 3.18.0). True when one acted.
    fn kludge_chords(
        &mut self,
        ctx: &egui::Context,
        row: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
        shift_chord: &impl Fn(Key) -> bool,
    ) -> bool {
        let wake = self.waker(ctx);
        let Some(Row::Node {
            source: sid @ (SourceId::Kludge | SourceId::Http),
            id,
            child,
            dim: false,
            ..
        }) = row
        else {
            return false;
        };
        let (sid, id, group) = (*sid, *id, child.is_some());
        // A request with flows (3.26.0) is a level, and still a request.
        let request = sid == SourceId::Http
            && self
                .registry
                .http
                .as_ref()
                .is_some_and(|k| k.is_request(id));
        let group = group && !request;
        // Ctrl+Shift+e on a request: Open in Kludge (3.19.0).
        if sid == SourceId::Http && !group && shift_chord(Key::E) {
            self.open_request_in_kludge(ctx, id);
            return true;
        }
        // Ctrl+Shift+Enter on a request: Edit and send (before Ctrl+Enter,
        // which would match it too).
        if sid == SourceId::Http && !group && shift_chord(Key::Enter) {
            if let Some(op) = self
                .registry
                .http
                .as_ref()
                .and_then(|k| k.ctrl_shift_enter(id))
            {
                self.kludge_op(ctx, sid, op);
            }
            return true;
        }
        // Ctrl+Enter and Ctrl+o work on a collection or folder too (a run).
        if chord(Key::Enter) {
            if let Some(op) = self.registry.kludge_of(sid).and_then(|k| k.ctrl_enter(id)) {
                self.kludge_op(ctx, sid, op);
            }
            return true;
        }
        if chord(Key::O) {
            match self.registry.kludge_of(sid).and_then(|k| k.ctrl_o(id)) {
                Some(op) => self.kludge_op(ctx, sid, op),
                None => self.status = Some(("no run here yet".into(), Instant::now())),
            }
            return true;
        }
        if group {
            return false;
        }
        // Ctrl+p on a code hit (3.21.0): its `repo/path:line`, as its code
        // view copies it.
        if let Some(place) = self.registry.kludge_of(sid).and_then(|k| k.hit_place(id))
            && chord(Key::P)
        {
            let msg = match paste::copy_text(&place, true) {
                Ok(()) => format!("copied {place}"),
                Err(e) => e,
            };
            self.status = Some((msg, Instant::now()));
            return true;
        }
        for (key, token) in [(Key::C, false), (Key::T, true)] {
            if chord(key) {
                if let Some(msg) = self
                    .registry
                    .kludge_of_mut(sid)
                    .and_then(|k| k.copy(id, token, &wake))
                {
                    self.status = Some((msg, Instant::now()));
                }
                return true;
            }
        }
        false
    }

    /// Issei's keys on a row (in the source, or a root search hit):
    /// Ctrl+Enter, Ctrl+o, Ctrl+c. True when one acted.
    fn issei_chords(
        &mut self,
        ctx: &egui::Context,
        row: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
    ) -> bool {
        let Some(Row::Node {
            source: SourceId::Issei,
            id,
            dim: false,
            ..
        }) = row
        else {
            return false;
        };
        let id = *id;
        if chord(Key::Enter) {
            if let Some(op) = self.registry.issei.as_ref().and_then(|i| i.ctrl_enter(id)) {
                self.issei_op(ctx, op);
            }
            return true;
        }
        if chord(Key::O) {
            match self.registry.issei.as_ref().and_then(|i| i.ctrl_o(id)) {
                Some(op) => self.issei_op(ctx, op),
                None => self.status = Some(("no run here yet".into(), Instant::now())),
            }
            return true;
        }
        if chord(Key::C) {
            let wake = self.waker(ctx);
            if let Some(msg) = self.registry.issei.as_mut().and_then(|i| i.copy(id, &wake)) {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        // Ctrl+g on a Run or sync row (3.49.0; a "Running in Ply" row
        // before): go to its tab's pane (Ply 3.2.0; older, or another
        // row: as before, not handled here).
        if chord(Key::G) {
            let wake = self.waker(ctx);
            if let Some(msg) = self
                .registry
                .issei
                .as_mut()
                .and_then(|i| i.focus(id, &wake))
            {
                self.handoff = true;
                self.status = Some((msg, Instant::now()));
                return true;
            }
        }
        // Ctrl+k on a Run or sync row: close its tab's running pane
        // through Ply (or stop its run here).
        if chord(Key::K) {
            let wake = self.waker(ctx);
            if let Some(msg) = self.registry.issei.as_mut().and_then(|i| i.stop(id, &wake)) {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        // Ctrl+t on a Run row (3.24.0): test it.
        if let Some(op) = self.registry.issei.as_ref().and_then(|i| i.test_op(id))
            && chord(Key::T)
        {
            self.issei_op(ctx, op);
            return true;
        }
        // Ctrl+p on a Run row: its next launch's one-off env policy.
        if chord(Key::P) {
            if let Some(msg) = self
                .registry
                .issei
                .as_mut()
                .and_then(|i| i.cycle_policy(id))
            {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        false
    }

    /// Artifactory's keys on a row (in the source, or a root search hit):
    /// Ctrl+Enter restores a version, on a second press. True when one
    /// acted.
    fn artifactory_chords(
        &mut self,
        ctx: &egui::Context,
        row: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
    ) -> bool {
        let Some(Row::Node {
            source: SourceId::Artifactory,
            id,
            dim: false,
            ..
        }) = row
        else {
            return false;
        };
        let id = *id;
        if chord(Key::Enter) {
            let wake = self.waker(ctx);
            if let Some(msg) = self
                .registry
                .artifactory
                .as_mut()
                .and_then(|a| a.restore(id, &wake))
            {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        false
    }

    fn handle_keys(&mut self, ctx: &egui::Context, items: &[Row]) {
        // Ctrl+Shift+h (3.22.1, `TUCK_KEY`): tucked away, in every view;
        // 3.25.3: with something set aside, back to it (the footer says
        // so), never over it.
        if self.visible && editor::lead_key(ctx, Key::H, true) {
            if self.aside.is_some() {
                self.back_to_tucked(ctx);
            } else {
                self.tuck(ctx);
            }
            return;
        }
        // The Help view (`Ctrl+/`, `app/help.rs`), over any view but the
        // note editor, whose `Ctrl+/` is its own editing keys sheet.
        if self.help.is_some() {
            self.handle_help_keys(ctx);
            return;
        }
        if !self.in_note() && help::help_key(ctx) {
            self.open_help();
            return;
        }
        // Ctrl+Shift+m (3.22.0): a reading view expanded or compact (in
        // the note editor, which is no reading view, it is monospace).
        if self.reading_kind().is_some()
            && ctx.input_mut(|i| {
                (cfg!(target_os = "macos")
                    && i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::M))
                    || i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::M)
            })
        {
            self.toggle_expanded();
            return;
        }
        if self.in_note() {
            self.handle_note_keys(ctx);
            return;
        }
        if self.in_form() {
            self.handle_form_keys(ctx);
            return;
        }
        if self.as_sent() {
            self.handle_as_sent_keys(ctx);
            return;
        }
        if self.in_edit() {
            self.handle_edit_keys(ctx);
            return;
        }
        if self.detail.is_some() {
            self.handle_detail_keys(ctx);
            return;
        }
        if self.mode == Mode::RepoSave {
            self.handle_repo_save_keys(ctx);
            return;
        }
        if self.mode == Mode::GitText {
            self.handle_git_text_keys(ctx);
            return;
        }
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        // The panel's leader is Control, labelled "Ctrl+" (3.4.1; ⌘ is
        // accepted too on macOS, unlabelled). The letters are mnemonic:
        // p pin, s secret, n name.
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        // Ctrl+Shift+<key> (3.18.0: Ctrl+Shift+Enter, Edit and send).
        let shift_chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND | Modifiers::SHIFT, k))
                || consume(Modifiers::CTRL | Modifiers::SHIFT, k)
        };

        // 3.35.0: jump mode (Space on the main menu's empty search).
        if self.handle_jump_keys(ctx) {
            return;
        }
        let in_save = !matches!(self.mode, Mode::Search);
        // Esc while a prod launch waits for its second Enter (3.24.0):
        // forgotten, nothing runs, the level stays.
        if !in_save
            && self.open_source() == Some(SourceId::Issei)
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && self
                .registry
                .issei
                .as_mut()
                .is_some_and(|i| i.cancel_prod())
        {
            consume(Modifiers::NONE, Key::Escape);
            return;
        }
        // Esc while a Tatami window is being moved: back to the list.
        if !in_save
            && self.open_source() == Some(SourceId::Tatami)
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && self
                .registry
                .tatami
                .as_mut()
                .is_some_and(|t| t.cancel_move())
        {
            consume(Modifiers::NONE, Key::Escape);
            self.query.clear();
            return;
        }
        if consume(Modifiers::NONE, Key::Escape) {
            if in_save {
                let mut back = None;
                if matches!(self.mode, Mode::KeyName | Mode::KeyValue)
                    && let Some(e) = self.editor_mut()
                {
                    e.cancel_edit();
                    back = e.take_query_back();
                }
                if self.mode == Mode::WorkspaceName
                    && let Some(t) = self.registry.tatami.as_mut()
                {
                    t.cancel_naming();
                }
                self.mode = Mode::Search;
                // What was typed before the field took it (a link, 3.24.0).
                self.query = back.unwrap_or_default();
                self.value_shown = false;
            } else if self.repos_search_from_list() {
                // Unreleased: a search the list started goes back to the
                // list, its repository highlighted.
                self.repos_back_to_list();
                return;
            } else if self.open_source() == Some(SourceId::Repos)
                && self.depth() > 0
                && sources::repos::code_query(&self.query).is_some()
            {
                // 3.40.0: Esc leaves a code search (as Ermine's `/` line):
                // the tree as it was, its row put back (`track_query`).
                self.query.clear();
                self.focus_search = true;
            } else {
                self.back_or_close(ctx);
                return;
            }
        }
        // A key's value: Ctrl+s secret or not, Ctrl+e shows it.
        if self.mode == Mode::KeyValue {
            if chord(Key::S)
                && let Some(e) = self.editor_mut()
                && !e.secret_fixed()
            {
                e.toggle_edit_secret();
            }
            if chord(Key::E) {
                self.value_shown = !self.value_shown;
            }
        }
        if !in_save {
            let down = consume(Modifiers::NONE, Key::ArrowDown);
            if down && self.selected + 1 < items.len() {
                self.selected += 1;
                self.scroll_to_selected = true;
            }
            let up = consume(Modifiers::NONE, Key::ArrowUp);
            if up && self.selected > 0 {
                self.selected -= 1;
                self.scroll_to_selected = true;
            }
            // Unreleased: Down or Up over the files a Repos search found:
            // Enter opens them from now on.
            if down || up {
                self.repos_arm_enter();
            }
            // Left and Right on an Issei Run row (3.24.0): its env, with an
            // empty search (otherwise they move the caret).
            if self.query.is_empty()
                && let Some(Row::Node {
                    source: SourceId::Issei,
                    id,
                    dim: false,
                    ..
                }) = items.get(self.selected)
                && self
                    .registry
                    .issei
                    .as_ref()
                    .is_some_and(|i| i.is_run_row(*id))
            {
                let id = *id;
                for (key, back) in [(Key::ArrowLeft, true), (Key::ArrowRight, false)] {
                    if consume(Modifiers::NONE, key) {
                        if let Some(msg) = self
                            .registry
                            .issei
                            .as_mut()
                            .and_then(|i| i.cycle_env(id, back))
                        {
                            self.status = Some((msg, Instant::now()));
                        }
                        return;
                    }
                }
            }
            // Left goes back up (a tree level, then the root), but only with
            // an empty search: otherwise it moves the caret, as in any text
            // field. 3.29.0: in a repository Backspace with nothing typed
            // goes up too.
            if (self.opened_from_root() || self.depth() > 0)
                && self.query.is_empty()
                && (consume(Modifiers::NONE, Key::ArrowLeft)
                    || (self.open_source() == Some(SourceId::Repos)
                        && self.depth() > 0
                        && consume(Modifiers::NONE, Key::Backspace)))
            {
                if !self.ascend() {
                    self.go_root();
                }
                return;
            }
            // Right opens the highlighted source (root rows) or group (a
            // tree level).
            match items.get(self.selected) {
                Some(Row::Source(id)) if consume(Modifiers::NONE, Key::ArrowRight) => {
                    self.drill(*id);
                    return;
                }
                Some(Row::Menu { node, .. }) if consume(Modifiers::NONE, Key::ArrowRight) => {
                    self.open_node(ctx, *node);
                    return;
                }
                Some(row @ Row::Node { child: Some(c), .. })
                    if consume(Modifiers::NONE, Key::ArrowRight) =>
                {
                    let (row, c) = (row.clone(), *c);
                    self.descend_row(&row, c);
                    return;
                }
                _ => {}
            }
            let n = self.sections().len();
            let section = match self.view {
                View::In { section, .. } => section,
                View::Root
                | View::Group { .. }
                | View::Note { .. }
                | View::ImportCurl
                | View::EditSend => 0,
            };
            if consume(Modifiers::NONE, Key::Tab) && n > 0 {
                self.switch_section((section + 1) % n);
            }
            if consume(Modifiers::SHIFT, Key::Tab) && n > 0 {
                self.switch_section((section + n - 1) % n);
            }
            if chord(Key::Comma) {
                self.hide(ctx);
                crate::open_settings();
                return;
            }
            if self.open_source() == Some(SourceId::Clipboard) {
                // Ctrl+o on a secret: its value, masked until Ctrl+e; on a
                // text item (3.21.0): it read-only, JSON formatted.
                let view = match items.get(self.selected) {
                    Some(Row::Secret(r)) => Some(r.id),
                    Some(Row::Item(e)) if matches!(e.kind, Kind::Text(_)) => {
                        Some(sources::clipboard::ITEM_VIEW | e.id)
                    }
                    _ => None,
                };
                if let Some(id) = view
                    && chord(Key::O)
                {
                    self.open_detail(ctx, SourceId::Clipboard, id);
                    return;
                }
                // Ctrl+i on a curl command: the Import curl form, on it.
                if let Some(cmd) = items.get(self.selected).and_then(curl_of)
                    && self.registry.http.is_some()
                    && chord(Key::I)
                {
                    self.open_import_form(ctx, Some(cmd));
                    return;
                }
                self.clipboard_chords(items, &chord);
            } else {
                let selected = items.get(self.selected);
                if self.open_tree().is_some() && chord(Key::R) {
                    self.reload_level();
                    return;
                }
                if self.key_chords(ctx, selected, &chord)
                    || self.kludge_chords(ctx, selected, &chord, &shift_chord)
                    || self.issei_chords(ctx, selected, &chord)
                    || self.artifactory_chords(ctx, selected, &chord)
                    || self.repos_chords(ctx, selected, &chord)
                    || self.folders_chords(ctx, selected, &chord, &shift_chord)
                    || self.text_results_chords(&chord)
                    || self.passwords_chords(ctx, selected, &chord)
                {
                    return;
                }
                if self.open_source() == Some(SourceId::Containers) {
                    if chord(Key::A) {
                        self.toggle_show_all();
                        return;
                    }
                    let id = selected.and_then(Row::container_row);
                    let c = self.registry.containers.as_ref();
                    if chord(Key::L)
                        && let Some(op) = c.zip(id).and_then(|(c, id)| c.logs_op(id))
                    {
                        self.container_op(ctx, op);
                        return;
                    }
                    if chord(Key::S)
                        && let Some(op) = c.zip(id).and_then(|(c, id)| c.stop_op(id))
                    {
                        self.container_op(ctx, op);
                        return;
                    }
                }
                if self.open_source() == Some(SourceId::Notes) && chord(Key::N) {
                    self.new_note_from_list();
                    return;
                }
                // Ctrl+o on a note (3.21.0): it read-only, JSON formatted.
                if let Some(id) = selected.and_then(Row::note_id)
                    && chord(Key::O)
                {
                    self.open_detail(ctx, SourceId::Notes, id);
                    return;
                }
                if let Some(id) = selected.and_then(Row::note_id)
                    && chord(Key::Enter)
                {
                    self.paste_note(ctx, id);
                    return;
                }
                if chord(Key::Backspace) || chord(Key::Delete) {
                    if let Some(pid) = selected.and_then(Row::pid) {
                        // Ctrl+Backspace on a process: SIGKILL.
                        self.signal(pid, true);
                    } else if let Some(id) = selected.and_then(Row::note_id) {
                        self.delete_note(id);
                    } else if let Some(handle) = selected.and_then(Row::tatami_handle) {
                        self.tatami_action(ctx, handle, TatamiThen::Close);
                        return;
                    } else if let Some(press) = selected.and_then(|r| {
                        self.registry
                            .tatami
                            .as_mut()
                            .filter(|t| t.moving_app().is_none())?
                            .delete_press(r)
                    }) {
                        // On a workspace: twice deletes it.
                        match press {
                            sources::tatami::Press::Ask(msg) => {
                                self.status = Some((msg, Instant::now()));
                            }
                            sources::tatami::Press::Run(args) => self.tatami_command(ctx, args),
                        }
                        return;
                    }
                }
                // Ctrl+n in Tatami's list: a new workspace, named here;
                // Ctrl+r on a workspace: its new name, the old one to edit.
                if self.open_source() == Some(SourceId::Tatami)
                    && self
                        .registry
                        .tatami
                        .as_ref()
                        .is_some_and(|t| t.moving_app().is_none())
                {
                    if chord(Key::N) {
                        if let Some(t) = self.registry.tatami.as_mut() {
                            t.begin_new();
                        }
                        self.mode = Mode::WorkspaceName;
                        self.query.clear();
                        self.focus_search = true;
                        return;
                    }
                    let on_space = selected.is_some_and(|r| {
                        self.registry
                            .tatami
                            .as_ref()
                            .is_some_and(|t| t.workspace_of(r).is_some())
                    });
                    if on_space
                        && chord(Key::R)
                        && let Some(name) =
                            selected.and_then(|r| self.registry.tatami.as_mut()?.begin_rename(r))
                    {
                        self.mode = Mode::WorkspaceName;
                        self.query = name;
                        self.focus_search = true;
                        return;
                    }
                }
                // Ctrl+m on a window: pick the workspace to move it to, by
                // name (Tatami's workspaces are named; Ctrl+1–9 went with
                // its numbered ones).
                if let Some(handle) = selected.and_then(Row::tatami_handle)
                    && chord(Key::M)
                    && self
                        .registry
                        .tatami
                        .as_mut()
                        .is_some_and(|t| t.start_move(handle))
                {
                    self.query.clear();
                    self.selected = 0;
                    self.focus_search = true;
                    return;
                }
            }
        }
        // Ctrl+Enter on a Browser row (3.23.0): private. Nothing else in
        // a Browser view or on its root rows takes it (a note's paste is
        // on a note row).
        if self.mode == Mode::Search
            && let Some(op) = items
                .get(self.selected)
                .and_then(|r| self.registry.browser.as_ref()?.op(r, Where::Private))
            && chord(Key::Enter)
        {
            self.browser_op(ctx, op);
            return;
        }
        // Shift+Enter on an Issei Run row (3.25.0): debug it (the
        // chooser, or the debug tab); 3.52.0: on a make row, in its Ply
        // tab. Before Enter, which matches it.
        let issei_row = match items.get(self.selected) {
            Some(Row::Node {
                source: SourceId::Issei,
                id,
                dim: false,
                ..
            }) => Some(*id),
            _ => None,
        };
        if self.mode == Mode::Search
            && let Some(op) = issei_row.and_then(|id| {
                let i = self.registry.issei.as_ref()?;
                i.debug_op(id).or_else(|| i.make_tab_op(id))
            })
            && consume(Modifiers::SHIFT, Key::Enter)
        {
            self.issei_op(ctx, op);
            return;
        }
        // Space on a row of the debug chooser (3.25.0): debug or run.
        // Taken from the input, so the search field never gets it.
        if self.mode == Mode::Search
            && self.query.is_empty()
            && let Some(id) = issei_row.filter(|&id| {
                self.registry
                    .issei
                    .as_ref()
                    .is_some_and(|i| i.is_debug_app(id))
            })
            && ctx.input_mut(|i| {
                let had = i.consume_key(Modifiers::NONE, Key::Space);
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
                had
            })
        {
            if let Some(msg) = self
                .registry
                .issei
                .as_mut()
                .and_then(|i| i.toggle_debug(id))
            {
                self.status = Some((msg, Instant::now()));
            }
            return;
        }
        // Shift+Enter on a flow (3.26.0): Edit and send, filled from it;
        // on `As saved`, the request's. Before Enter, which matches it.
        if self.mode == Mode::Search
            && let Some(Row::Node {
                source: SourceId::Http,
                id,
                dim: false,
                ..
            }) = items.get(self.selected)
            && let Some(op) = self.registry.http.as_ref().and_then(|k| k.shift_enter(*id))
            && consume(Modifiers::SHIFT, Key::Enter)
        {
            self.kludge_op(ctx, SourceId::Http, op);
            return;
        }
        // Repos (3.29.0): Space with nothing typed marks a file or a
        // folder (taken from the input, so the field never gets it);
        // Shift+Enter opens a row's page in a pane of the browser.
        if self.mode == Mode::Search && self.open_source() == Some(SourceId::Repos) {
            let path = self
                .view
                .trail()
                .map(|t| t.path.clone())
                .unwrap_or_default();
            let row = items.get(self.selected);
            if self.query.is_empty()
                && !path.is_empty()
                && let Some(r) = row
                && self
                    .registry
                    .repos
                    .as_ref()
                    .is_some_and(|rp| rp.is_entry(r))
                && ctx.input_mut(|i| {
                    let had = i.consume_key(Modifiers::NONE, Key::Space);
                    i.events
                        .retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
                    had
                })
            {
                if let Some(msg) = self
                    .registry
                    .repos
                    .as_mut()
                    .and_then(|rp| rp.toggle_mark(&path, r))
                {
                    self.status = Some((msg, Instant::now()));
                }
                return;
            }
            let id = match row {
                Some(Row::Node { id, .. }) => *id,
                _ => sources::repos::INFO_ID,
            };
            if let Some(op) = self
                .registry
                .repos
                .as_ref()
                .and_then(|rp| rp.page_op(id, &path))
                && consume(Modifiers::SHIFT, Key::Enter)
            {
                self.browser_op(ctx, op);
                return;
            }
        }
        // Shift+Enter on a Browser row (3.22.0): a new pane, not a tab.
        // Before Enter, which matches it too (Shift is not checked).
        if self.mode == Mode::Search
            && let Some(op) = items
                .get(self.selected)
                .and_then(|r| self.registry.browser.as_ref()?.op(r, Where::Pane))
            && consume(Modifiers::SHIFT, Key::Enter)
        {
            self.browser_op(ctx, op);
            return;
        }
        // Unreleased: in Repos with `/words` typed, the Enter that ends the
        // typing searches (at once; from the list, in the highlighted
        // repository) and leaves the files found as a list.
        if self.repos_search_enter(items.get(self.selected)) && consume(Modifiers::NONE, Key::Enter)
        {
            self.repos_end_typing(items.get(self.selected));
            return;
        }
        // Enter while a Tatami window is moved and no workspace is left in
        // the list: a new one by the name typed, the window moved there;
        // a name Tatami would refuse is said, and nothing runs.
        if self.mode == Mode::Search
            && items.is_empty()
            && self.open_source() == Some(SourceId::Tatami)
            && let Some(made) = self
                .registry
                .tatami
                .as_ref()
                .and_then(|t| t.move_to_new(&self.query))
            && consume(Modifiers::NONE, Key::Enter)
        {
            match made {
                Ok(Action::Tatami { handle, then }) => self.tatami_action(ctx, handle, then),
                Ok(_) => {}
                Err(e) => self.status = Some((e, Instant::now())),
            }
            return;
        }
        if consume(Modifiers::NONE, Key::Enter) {
            match self.mode {
                Mode::Search => {
                    if let Some(row) = items.get(self.selected) {
                        self.activate_row(ctx, row.clone());
                    }
                }
                Mode::SaveSecret { entry_id } => {
                    let label = self.query.trim().to_string();
                    if !label.is_empty() && store::save_as_secret(entry_id, label) {
                        self.mode = Mode::Search;
                        self.query.clear();
                        self.hide(ctx);
                    }
                }
                Mode::KeyName => {
                    let typed = self.query.clone();
                    let named = self.editor_mut().map(|e| e.name_edit(&typed));
                    match named {
                        Some(Ok(())) => {
                            self.mode = Mode::KeyValue;
                            self.query.clear();
                            self.value_shown = false;
                            self.focus_search = true;
                        }
                        Some(Err(e)) => self.status = Some((e, Instant::now())),
                        None => self.mode = Mode::Search,
                    }
                }
                Mode::KeyValue => {
                    // The value leaves the field at once, saved or not.
                    let value = std::mem::take(&mut self.query);
                    let wake = self.waker(ctx);
                    let msg = self.editor_mut().and_then(|e| e.save_edit(&value, &wake));
                    if let Some(q) = self.editor_mut().and_then(|e| e.take_query_back()) {
                        self.query = q;
                    }
                    self.mode = Mode::Search;
                    self.value_shown = false;
                    self.focus_search = true;
                    if let Some(msg) = msg {
                        self.status = Some((msg, Instant::now()));
                    }
                }
                Mode::RepoSave | Mode::GitText => {}
                Mode::WorkspaceName => {
                    let typed = self.query.clone();
                    match self
                        .registry
                        .tatami
                        .as_mut()
                        .and_then(|t| t.finish_naming(&typed))
                    {
                        Some(Ok(args)) => {
                            self.mode = Mode::Search;
                            self.query.clear();
                            self.focus_search = true;
                            self.tatami_command(ctx, args);
                        }
                        // A name Tatami would refuse: said, the field kept.
                        Some(Err(e)) => self.status = Some((e, Instant::now())),
                        None => self.mode = Mode::Search,
                    }
                }
                Mode::Rename { id, is_secret } => {
                    let label = self.query.trim().to_string();
                    let ok = if is_secret {
                        store::rename_secret(id, label)
                    } else {
                        store::set_label(id, Some(label))
                    };
                    if ok {
                        self.mode = Mode::Search;
                        self.query.clear();
                        self.focus_search = true;
                    }
                }
            }
        }
    }

    /// The clipboard's ⌘ chords (p s n 1–9 ⌫), unchanged since 3.3.0;
    /// they fire only while the clipboard source is open.
    fn clipboard_chords(&mut self, items: &[Row], chord: &impl Fn(Key) -> bool) {
        if chord(Key::P)
            && let Some(Row::Item(e)) = items.get(self.selected)
        {
            store::toggle_pin(e.id);
        }
        if chord(Key::S) {
            match items.get(self.selected) {
                Some(Row::Item(e)) if matches!(e.kind, Kind::Text(_)) => {
                    self.mode = Mode::SaveSecret { entry_id: e.id };
                    self.query.clear();
                    self.focus_search = true;
                }
                _ => say!("nothing to save as secret (only text can be)"),
            }
        }
        if chord(Key::Backspace) || chord(Key::Delete) {
            match items.get(self.selected) {
                Some(Row::Item(e)) => {
                    store::delete_entry(e.id);
                }
                Some(Row::Secret(s)) => store::delete_secret(s.id),
                _ => {}
            }
        }
        // ⌘n: name the highlighted item (secrets: rename).
        if chord(Key::N) {
            match items.get(self.selected) {
                Some(Row::Item(e)) => {
                    self.mode = Mode::Rename {
                        id: e.id,
                        is_secret: false,
                    };
                    self.query = e.label.clone().unwrap_or_default();
                    self.focus_search = true;
                }
                Some(Row::Secret(r)) => {
                    self.mode = Mode::Rename {
                        id: r.id,
                        is_secret: true,
                    };
                    self.query = r.label.clone();
                    self.focus_search = true;
                }
                _ => {}
            }
        }
        // ⌘1–⌘9: give the highlighted item that slot hotkey. An unpinned
        // item is pinned first, so the slot survives history eviction.
        for (key, slot) in DIGIT_KEYS {
            if chord(key) {
                match items.get(self.selected) {
                    Some(Row::Item(e)) => {
                        if !e.pinned {
                            store::toggle_pin(e.id);
                        }
                        store::assign_slot(e.id, slot);
                    }
                    Some(Row::Secret(r)) => {
                        store::assign_slot(r.id, slot);
                    }
                    _ => {}
                }
            }
        }
    }

    // ───────────────────────── drawing ─────────────────────────

    /// 38 pt: the search field, then the open source's sections at the
    /// right (when it has any).
    ///
    /// 3.50.0: when the footer had no room for `Ctrl+Shift+h tuck away`
    /// beside the view's keys (`tuck_up`), it is in this row's right
    /// corner instead.
    fn draw_header(&mut self, ui: &mut Ui, pal: &Palette) {
        match self.tuck_hint().filter(|_| self.tuck_up) {
            Some(h) => {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(h).size(10.5).color(pal.dim));
                    ui.add_space(TUCK_GAP);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        self.draw_header_left(ui, pal);
                    });
                });
            }
            None => self.draw_header_left(ui, pal),
        }
    }

    /// The header but the tuck hint.
    fn draw_header_left(&mut self, ui: &mut Ui, pal: &Palette) {
        // A detail view: its title in place of the search field; code's
        // with where it is (3.21.0).
        if let Some(d) = self.detail_content() {
            if let Some(cv) = self.code_view() {
                let job = preview::code_title(ui, &d.title, &cv.label, cv.hit, pal);
                ui.label(job);
                return;
            }
            // 3.30.0: over Edit and send, what this is.
            let title = self.as_sent_title().unwrap_or(d.title);
            let job = LayoutJob {
                wrap: TextWrapping::truncate_at_width(ui.available_width()),
                ..LayoutJob::single_section(
                    title,
                    egui::TextFormat::simple(FontId::proportional(15.0), pal.fg),
                )
            };
            ui.label(job);
            return;
        }
        let strip = !self.sections().is_empty();
        let width = if strip {
            (ui.available_width() - TABS_WIDTH).max(60.0)
        } else {
            ui.available_width()
        };
        let hint = match (&self.view, self.mode) {
            (
                View::In {
                    source: SourceId::Browser | SourceId::Repos,
                    trail,
                    ..
                },
                Mode::Search,
            ) if trail.path.is_empty() => hint_text(&self.view, &self.registry, self.mode),
            (View::In { source, trail, .. }, Mode::Search)
                if self.registry.get(*source).is_some_and(|s| s.is_tree()) =>
            {
                let s = self.registry.get(*source);
                let crumbs = s.map(|s| s.crumbs(&trail.path)).unwrap_or_default();
                let tip = s.and_then(|s| s.search_tip(&trail.path));
                let font = FontId::proportional(15.0);
                fit_hint(&crumbs, tip, |t| {
                    ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), pal.dim))
                        .size()
                        .x
                        <= width - 8.0
                })
            }
            _ if self.jump && matches!(self.view, View::Root | View::Group { .. }) => {
                "Jump: press a letter (Esc leaves)".to_string()
            }
            _ => hint_text(&self.view, &self.registry, self.mode),
        };
        // A secret key's value is dots until Ctrl+e.
        let password = self.mode == Mode::KeyValue
            && !self.value_shown
            && self.editor().and_then(|e| e.edit_secret()) == Some(true);
        let edit = egui::TextEdit::singleline(&mut self.query)
            .hint_text(RichText::new(hint).color(pal.dim))
            .text_color(pal.fg)
            .font(FontId::proportional(15.0))
            .frame(egui::Frame::NONE)
            .lock_focus(true)
            .password(password)
            .desired_width(width);
        let resp = ui.add(edit);
        // The search box owns keyboard focus whenever the list is
        // showing; nothing else in this view takes input.
        if self.focus_search || ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
            self.focus_search = false;
        }
        if !strip {
            return;
        }
        let current = match self.view {
            View::In { section, .. } => section,
            View::Root
            | View::Group { .. }
            | View::Note { .. }
            | View::ImportCurl
            | View::EditSend => 0,
        };
        let labels: Vec<String> = self.sections().iter().map(|s| s.to_string()).collect();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, label) in labels.iter().enumerate().rev() {
                if i + 1 < labels.len() {
                    ui.label(RichText::new("·").size(10.5).color(pal.dim));
                }
                let active = i == current;
                let color = if active { pal.fg } else { pal.dim };
                let r = ui.add(
                    egui::Label::new(RichText::new(label).size(10.5).color(color))
                        .sense(Sense::click())
                        .selectable(false),
                );
                if active {
                    ui.painter().hline(
                        r.rect.x_range(),
                        r.rect.bottom() + 2.0,
                        Stroke::new(1.0, pal.accent),
                    );
                }
                if r.clicked() {
                    self.switch_section(i);
                }
            }
            if self.cfg.capture_paused && self.open_source() == Some(SourceId::Clipboard) {
                ui.add_space(6.0);
                ui.label(RichText::new("paused").size(10.0).color(pal.dim));
            }
        });
    }

    /// 20 pt: key hints for the view, a signal's result for 2 s, or —
    /// in the clipboard, while the paste keystroke would be dropped for
    /// want of the Accessibility grant — how to paste and a click target
    /// that opens the right System Settings pane.
    ///
    /// 3.50.0: `Ctrl+Shift+h tuck away` in its right corner, in every
    /// view, while the view's keys leave room for it; when they do not,
    /// the header's right corner has it (`tuck_up`), so the view's own
    /// keys are never pushed out by it.
    fn draw_footer(&mut self, ui: &mut Ui, pal: &Palette) {
        let font = FontId::proportional(11.0);
        let measure = |t: &str| {
            ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), pal.dim))
                .size()
                .x
        };
        let avail = ui.available_width();
        // The note editor's body: the caret's place on the right.
        let place = if self.help.is_none() && self.in_note() {
            self.note_place()
        } else {
            None
        };
        let place_w = place.as_deref().map_or(0.0, |p| measure(p) + TUCK_GAP);
        let line = self.footer_line(avail - place_w, &measure);
        let hint = self.tuck_hint();
        let fits = hint
            .as_deref()
            .is_some_and(|h| tuck_fits(measure(&line.text) + place_w, measure(h), avail));
        self.tuck_up = hint.is_some() && !fits;
        self.footer_drawn = line.text.clone();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // 3.51.0: the gaps are `TUCK_GAP` exactly, as measured above;
            // egui's own spacing between them cut the keys' last letters.
            ui.spacing_mut().item_spacing.x = 0.0;
            if let Some(h) = hint.filter(|_| fits) {
                ui.label(RichText::new(h).size(11.0).color(pal.dim));
                ui.add_space(TUCK_GAP);
            }
            if let Some(p) = place {
                ui.label(RichText::new(p).size(11.0).color(pal.dim));
                ui.add_space(TUCK_GAP);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.draw_footer_left(ui, pal, line.text);
            });
        });
    }

    /// The tuck key's hint (3.50.0), in every view of the panel; none
    /// while something is set aside: the footer starts with
    /// `Ctrl+Shift+h back to <what>` then.
    fn tuck_hint(&self) -> Option<String> {
        self.aside.is_none().then(|| keys::TUCK.hint())
    }

    /// Whether the accessibility line takes the footer (the clipboard,
    /// paste on select, the grant missing).
    fn footer_needs_ax(&self) -> bool {
        self.open_source() == Some(SourceId::Clipboard)
            && self.cfg.paste_on_select
            && !self.accessibility_ok
            && matches!(self.mode, Mode::Search)
    }

    /// Whether a signal's result (`status`) has the footer now.
    fn footer_says_status(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() < STATUS_FOR)
    }

    /// The view's footer entries, most-used first (3.51.0): `footer_text`'s
    /// keys, one entry each; a reading view's `Ctrl+Shift+m more room`
    /// (`less room` expanded) second, so it is on every line.
    pub(crate) fn footer_entries(&self) -> Vec<klug_help::Hint> {
        let text = self.footer_text();
        let mut v: Vec<klug_help::Hint> = text
            .split("   ")
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(|e| klug_help::Hint::new("", e))
            .collect();
        if self.help.is_none() && self.reading_kind().is_some() && matches!(self.mode, Mode::Search)
        {
            let word = if self.expanded() {
                "less room"
            } else {
                "more room"
            };
            v.insert(v.len().min(1), klug_help::Hint::new(EXPAND_KEY, word));
        }
        #[cfg(test)]
        self.check_footer_rows(&v);
        v
    }

    /// Every test that draws a footer checks it (3.51.0): each key it
    /// names is a row of the view's help topics (or of Type and Shared),
    /// so the help, and `pluck keys`, can find what the footer shows.
    #[cfg(test)]
    fn check_footer_rows(&self, entries: &[klug_help::Hint]) {
        let topics = if self.help.is_some() {
            vec![keys::topic::HELP]
        } else {
            self.help_topics()
        };
        let texts: Vec<String> = entries.iter().map(klug_help::Hint::text).collect();
        // Once per footer: a frame-time test draws thousands of frames.
        thread_local! {
            static CHECKED: RefCell<std::collections::HashSet<String>> = RefCell::default();
        }
        let seen = format!("{topics:?}{texts:?}");
        if CHECKED.with(|c| !c.borrow_mut().insert(seen)) {
            return;
        }
        let missing = keys::missing_rows(&self.help_all(), &topics, &texts);
        assert!(
            missing.is_empty(),
            "footer keys with no row in {topics:?}: {missing:?}\nfooter: {texts:?}"
        );
    }

    /// The footer's line `width` points wide (3.51.0): a signal's result
    /// or the accessibility line as they are; otherwise the view's keys,
    /// one line that never wraps, ending `Ctrl+/ keys` (`fit_keys`).
    fn footer_line(&self, width: f32, measure: &impl Fn(&str) -> f32) -> KeyLine {
        let plain = |t: String| KeyLine {
            text: t,
            shown: Vec::new(),
            more: false,
            plain: true,
        };
        if self.footer_says_status() {
            return plain(
                self.status
                    .as_ref()
                    .map(|s| s.0.clone())
                    .unwrap_or_default(),
            );
        }
        if self.help.is_none() && self.footer_needs_ax() {
            return plain(FOOTER_AX.to_string());
        }
        let entries = self.footer_entries();
        let tail = self.help_tail();
        // Laid out again only when the keys or the width change.
        let key = format!(
            "{}\u{1}{}",
            entries
                .iter()
                .map(klug_help::Hint::text)
                .collect::<Vec<_>>()
                .join("\u{1}"),
            tail.text()
        );
        if let Some((k, w, line)) = self.footer_fit.borrow().as_ref()
            && *k == key
            && *w == width.to_bits()
        {
            return line.clone();
        }
        let line = fit_keys(&entries, &tail, width, measure);
        *self.footer_fit.borrow_mut() = Some((key, width.to_bits(), line.clone()));
        line
    }

    /// The footer but the tuck hint and the caret's place: `text` from
    /// `footer_line`, on one row (cut at the edge if a message is wider).
    fn draw_footer_left(&mut self, ui: &mut Ui, pal: &Palette, text: String) {
        let one_row = |t: RichText| egui::Label::new(t).wrap_mode(egui::TextWrapMode::Truncate);
        if self.footer_says_status() {
            ui.add(one_row(RichText::new(text).size(11.0).color(pal.fg)));
            return;
        }
        if self.help.is_none() && self.footer_needs_ax() {
            let r = ui
                .add(
                    one_row(RichText::new(text).size(11.0).color(pal.accent))
                        .sense(Sense::click())
                        .selectable(false),
                )
                .on_hover_text(format!(
                    "Selecting copies the item and returns you to your app. With Accessibility \
                     access {} pastes it for you.",
                    crate::brand::APP_NAME
                ));
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                platform::open_accessibility_settings();
                platform::accessibility_trusted(true);
            }
            return;
        }
        ui.add(one_row(RichText::new(text).size(11.0).color(pal.dim)));
    }

    /// The view's keys; while something is set aside (3.25.3), first
    /// `Ctrl+Shift+h back to <what>`, in every view.
    fn footer_text(&self) -> String {
        let text = self.view_footer_text();
        match &self.aside {
            Some(a) => format!("{TUCK_KEY} back to {}   {text}", a.what),
            None => text,
        }
    }

    fn view_footer_text(&self) -> String {
        if self.help.is_some() {
            return self.help_footer_text();
        }
        if self.in_note() {
            return self.note_footer_text();
        }
        if self.in_form() {
            return self.form_footer_text();
        }
        if self.in_edit() {
            return self.edit_footer_text();
        }
        if self.as_sent() {
            return self.as_sent_footer_text();
        }
        let m = MOD_LABEL;
        match self.mode {
            Mode::Search => {}
            Mode::KeyName => return "Enter next: its value   Esc cancel".to_string(),
            Mode::WorkspaceName => {
                return self
                    .registry
                    .tatami
                    .as_ref()
                    .and_then(|t| t.naming_keys())
                    .unwrap_or_default();
            }
            Mode::RepoSave => {
                return self
                    .registry
                    .repos
                    .as_ref()
                    .map(|r| r.save_keys())
                    .unwrap_or_default();
            }
            Mode::GitText => {
                return self
                    .registry
                    .folders
                    .as_ref()
                    .map(|f| f.text_keys())
                    .unwrap_or_default();
            }
            Mode::KeyValue => {
                let secret = self.editor().and_then(|e| e.edit_secret()) == Some(true);
                let mut v = vec![
                    self.editor()
                        .map_or("Enter save", |e| e.save_words())
                        .to_string(),
                ];
                // Artifactory's login: the password is always secret.
                if !self.editor().is_some_and(|e| e.secret_fixed()) {
                    v.push(format!(
                        "{m}s secret: {}",
                        if secret { "on" } else { "off" }
                    ));
                }
                if secret {
                    v.push(if self.value_shown {
                        format!("{m}e hide")
                    } else {
                        format!("{m}e show")
                    });
                }
                v.push("Esc cancel".into());
                return v.join("   ");
            }
            _ => return "Enter save   Esc cancel".to_string(),
        }
        if let Some(d) = &self.detail {
            let scroll = if self.detail_run {
                "Up Down Home End scroll"
            } else {
                "Up Down scroll"
            };
            let json = self.json_view().is_some();
            let mut hints = if json {
                self.json_hints()
            } else {
                vec![scroll.to_string()]
            };
            // A run (3.22.1) can be put out of the way and keep going:
            // 3.50.0, the footer's corner says so in every view
            // (`tuck_hint`), so it is no longer one of the run's keys.
            hints.push(format!("{m}c copy"));
            let src = self.registry.get(d.source);
            let secret = self.detail_content().is_some_and(|c| c.body.has_secret());
            if secret || src.is_some_and(|s| s.can_reveal(d.id)) {
                hints.push(if self.revealed {
                    format!("{m}e hide")
                } else {
                    format!("{m}e reveal")
                });
            }
            // Code's own keys say how to open it (3.20.0).
            if self.code_view().is_none() {
                hints.extend(src.map(|s| s.detail_keys(d.id)).unwrap_or_default());
            }
            if !json {
                hints.push(keys::BACK.hint());
            }
            hints.push(keys::ESC.hint());
            return hints.join("   ");
        }
        // A closed store says why on every screen of its data, even when
        // something copied since is listed (it is not saved).
        if matches!(
            self.open_source(),
            None | Some(SourceId::Clipboard) | Some(SourceId::Notes)
        ) && let Some(line) = crate::crypto::closed_line()
        {
            return line;
        }
        if self.jump && matches!(self.view, View::Root | View::Group { .. }) {
            return "a letter opens it   Up Down Enter   Esc leave".to_string();
        }
        // 3.22.0: once, on the first root shown.
        if self.view == View::Root && self.menu_note && self.query.is_empty() {
            return MENU_NOTE.to_string();
        }
        let mut hints: Vec<String> = match self.open_source() {
            // 3.47.0: `Space jump keys` while nothing is typed, where
            // `handle_jump_keys` takes it (the menu or a group); once
            // something is typed a space is a space, and the hint goes.
            // 3.51.0: `Ctrl+/ keys` ends every footer (`help_tail`).
            None if self.query.is_empty()
                && matches!(self.view, View::Root | View::Group { .. }) =>
            {
                vec![keys::OPEN.hint(), keys::JUMP.hint(), keys::SETTINGS.hint()]
            }
            None => vec![keys::OPEN.hint(), keys::SETTINGS.hint()],
            Some(SourceId::Clipboard) => {
                let enter = if self.cfg.paste_on_select {
                    "paste"
                } else {
                    "copy"
                };
                let secrets = matches!(
                    self.view,
                    View::In { section, .. } if Tab::from_index(section) == Tab::Secrets
                );
                if secrets {
                    vec![
                        format!("Enter {enter}"),
                        format!("{m}o view"),
                        format!("{m}n name"),
                        keys::SETTINGS.hint(),
                    ]
                } else {
                    let mut v = vec![
                        format!("Enter {enter}"),
                        format!("{m}p pin"),
                        format!("{m}s secret"),
                        format!("{m}n name"),
                    ];
                    // On JSON: its view, formatted (3.21.0).
                    if self.rows().get(self.selected).is_some_and(|r| {
                        matches!(r, Row::Item(e) if matches!(&e.kind, Kind::Text(t) if sources::looks_json(t)))
                    }) {
                        v.insert(1, format!("{m}o view JSON"));
                    }
                    // Only on a curl command, and only with Kludge found.
                    if self.registry.http.is_some()
                        && self.rows().get(self.selected).and_then(curl_of).is_some()
                    {
                        v.push(format!("{m}i import into HTTP"));
                    }
                    v.push(keys::SETTINGS.hint());
                    v
                }
            }
            Some(SourceId::Menu) => vec!["Enter pick".into()],
            Some(SourceId::Passwords) => self
                .registry
                .passwords
                .as_ref()
                .map(|p| p.keys(self.rows().get(self.selected)))
                .unwrap_or_default(),
            Some(SourceId::Browser) => self
                .registry
                .browser
                .as_ref()
                .map(|b| b.keys(self.rows().get(self.selected)))
                .unwrap_or_default(),
            Some(SourceId::Repos) => {
                let path = self
                    .view
                    .trail()
                    .map(|t| t.path.clone())
                    .unwrap_or_default();
                self.registry
                    .repos
                    .as_ref()
                    .map(|r| r.keys(&path, self.rows().get(self.selected)))
                    .unwrap_or_default()
            }
            Some(SourceId::Folders) => {
                let path = self
                    .view
                    .trail()
                    .map(|t| t.path.clone())
                    .unwrap_or_default();
                self.registry
                    .folders
                    .as_ref()
                    .map(|f| f.keys(&path, self.rows().get(self.selected)))
                    .unwrap_or_default()
            }
            Some(id @ (SourceId::Kludge | SourceId::Http)) => {
                match (self.registry.kludge_of(id), self.rows().get(self.selected)) {
                    (Some(k), Some(row)) => k.keys(row),
                    _ => Vec::new(),
                }
            }
            Some(SourceId::Issei) => {
                match (self.registry.issei.as_ref(), self.rows().get(self.selected)) {
                    (Some(i), Some(row)) => i.keys(row),
                    _ => Vec::new(),
                }
            }
            Some(SourceId::Artifactory) => match (
                self.registry.artifactory.as_ref(),
                self.rows().get(self.selected),
            ) {
                (Some(a), Some(row)) => a.keys(row),
                _ => Vec::new(),
            },
            Some(SourceId::Notes) => {
                let mut v = vec![
                    "Enter open".into(),
                    format!("{m}Enter paste"),
                    format!("{m}n new"),
                    format!("{m}Backspace delete"),
                ];
                // On JSON: its view, formatted, the note untouched (3.21.0).
                let json = self
                    .rows()
                    .get(self.selected)
                    .and_then(Row::note_id)
                    .and_then(|id| self.registry.notes.get(id))
                    .is_some_and(|n| sources::looks_json(&n.text));
                if json {
                    v.insert(1, format!("{m}o view JSON"));
                }
                v
            }
            Some(SourceId::Processes) => {
                vec!["Enter TERM".into(), format!("{m}Backspace KILL")]
            }
            Some(SourceId::Apps) => vec!["Enter start".into()],
            // 3.51.0: every product's keys.
            Some(SourceId::Keys) => match self.rows().get(self.selected) {
                Some(Row::Node { child: Some(_), .. }) => {
                    vec!["Enter open".into(), format!("{m}r ask again")]
                }
                Some(Row::Node { dim: false, .. }) => {
                    vec!["Enter copy the keys".into(), format!("{m}r ask again")]
                }
                _ => vec![format!("{m}r ask again")],
            },
            Some(SourceId::Containers) => {
                let Some(c) = self.registry.containers.as_ref() else {
                    return String::new();
                };
                if let Some(e) = c.error() {
                    return e.to_string();
                }
                let kind = self
                    .rows()
                    .get(self.selected)
                    .and_then(Row::container_row)
                    .and_then(|id| c.kind(id));
                let all = if c.show_all {
                    format!("{m}a running only")
                } else {
                    format!("{m}a show all")
                };
                match kind {
                    Some(RowKind::Running) => vec![
                        "Enter shell".into(),
                        format!("{m}l logs"),
                        format!("{m}s stop"),
                        all,
                    ],
                    Some(RowKind::Stopped) => {
                        vec!["Enter start".into(), format!("{m}l logs"), all]
                    }
                    Some(RowKind::Machine) => vec!["Enter ssh".into(), all],
                    Some(RowKind::Info) | None => vec![all],
                }
            }
            Some(SourceId::Tatami) => {
                let t = self.registry.tatami.as_ref();
                if let Some(e) = t.and_then(|t| t.error()) {
                    return e.to_string();
                }
                if let Some(app) = t.and_then(|t| t.moving_app()) {
                    return format!(
                        "move {app}: type a workspace's name (a new one makes it)  ·  Enter move  \
                         ·  Esc back"
                    );
                }
                let on_space = t
                    .zip(self.rows().get(self.selected))
                    .is_some_and(|(t, r)| t.workspace_of(r).is_some());
                if on_space {
                    vec![
                        "Enter show".into(),
                        format!("{m}n new workspace"),
                        format!("{m}r rename"),
                        format!("{m}Backspace delete"),
                    ]
                } else {
                    vec![
                        "Enter show or focus".into(),
                        format!("{m}m move to a workspace"),
                        format!("{m}n new workspace"),
                        format!("{m}Backspace close"),
                    ]
                }
            }
        };
        if self.opened_from_root() || self.depth() > 0 {
            hints.push(keys::BACK.hint());
        }
        hints.push(keys::ESC.hint());
        // 3.32.0: a big level's text on its worker; a level still filling
        // in (Repos' paths).
        if let Some(w) = &self.filter_want {
            hints.insert(0, format!("searching {}…", rows::grouped(w.size)));
        }
        if let (Some(s), Some(t)) = (
            self.open_source().and_then(|id| self.registry.get(id)),
            self.view.trail(),
        ) && let Some(note) = s.busy_note(&t.path, self.query.trim())
        {
            hints.insert(0, note);
        }
        hints.join("   ")
    }

    fn empty_message(&self) -> String {
        match self.view {
            View::Root
            | View::Group { .. }
            | View::Note { .. }
            | View::ImportCurl
            | View::EditSend => "No matches.".to_string(),
            // The store did not open (3.17.1: a new build the Keychain has
            // not allowed yet): its one line, not an empty history.
            View::In {
                source: SourceId::Clipboard | SourceId::Notes,
                ..
            } if crate::crypto::closed_line().is_some() => {
                crate::crypto::closed_line().unwrap_or_default()
            }
            View::In {
                source: SourceId::Clipboard,
                section,
                ..
            } => {
                let tab = Tab::from_index(section);
                match (tab, self.registry.clipboard.total(tab)) {
                    (Tab::Text, 0) => "No text copied yet.".to_string(),
                    (Tab::Media, 0) => {
                        "No images or files yet. Copy one in Finder or any app.".to_string()
                    }
                    (Tab::Pinned, 0) => {
                        format!("No pinned items. Select one and press {MOD_LABEL}p.")
                    }
                    (Tab::Secrets, 0) => {
                        format!("No secrets. Select a text item and press {MOD_LABEL}s.")
                    }
                    _ => "No matches.".to_string(),
                }
            }
            View::In {
                source: SourceId::Containers,
                ..
            } => match self.registry.containers.as_ref() {
                Some(c) if !c.loaded() => "loading…".to_string(),
                Some(c) if c.rows(0, "").is_empty() => {
                    c.error().unwrap_or(c.empty_line()).to_string()
                }
                _ => "No matches.".to_string(),
            },
            // A window being moved, a name no workspace has: what Enter
            // makes of it, or why Tatami would refuse it.
            View::In {
                source: SourceId::Tatami,
                ..
            } if self
                .registry
                .tatami
                .as_ref()
                .is_some_and(|t| t.moving_app().is_some()) =>
            {
                self.registry
                    .tatami
                    .as_ref()
                    .and_then(|t| t.move_to_new_line(&self.query))
                    .unwrap_or_default()
            }
            View::In { source, .. } => {
                let total = self.registry.get(source).map_or(0, |s| s.rows(0, "").len());
                match (source, total) {
                    (SourceId::Processes, 0) => "No processes.".to_string(),
                    (SourceId::Tatami, 0) => self
                        .registry
                        .tatami
                        .as_ref()
                        .and_then(|t| t.error())
                        .unwrap_or("No windows.")
                        .to_string(),
                    (SourceId::Notes, 0) => format!("No notes yet. {MOD_LABEL}n writes one."),
                    (SourceId::Menu, 0) => "Nothing to pick.".to_string(),
                    _ => "No matches.".to_string(),
                }
            }
        }
    }

    /// The list: 3.32.0, only the rows on screen are laid out
    /// (`show_rows`; every row is `ROW_HEIGHT`), so a frame costs the same
    /// for 20 rows and for 70,000.
    fn draw_list(&mut self, ui: &mut Ui, pal: &Palette, items: &Rows) -> Option<usize> {
        self.drawn_rows.set((0, 0));
        if items.is_empty() {
            let msg = self.empty_message();
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ROW_HEIGHT),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| ui.label(RichText::new(msg).color(pal.dim)),
            );
            return None;
        }

        let mut clicked = None;
        let font = FontId::proportional(13.0);
        let mark_pinned = matches!(
            self.view,
            View::In {
                source: SourceId::Clipboard,
                section: 0 | 1,
                ..
            }
        );
        let at_root = self.view == View::Root;
        // Each level of a tree keeps its own scroll offset.
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if self.open_tree().is_some()
            && let Some(t) = self.view.trail()
        {
            area = area.id_salt(("pluck-level", self.open_source(), t.path.clone()));
        }
        // Node rows of one list share a key column (3.32.0: measured once
        // per list and width).
        let width = ui.available_width();
        let key_col = match self.key_col {
            Some((serial, w, col)) if serial == items.serial() && w == width.to_bits() => col,
            _ => {
                let col = node_key_column(ui, &rows::key_sample(items), &font, width);
                self.key_col = Some((items.serial(), width.to_bits(), col));
                col
            }
        };
        // A hit's path fits its row (3.21.0): the room in characters.
        let char_w = preview::char_width(ui, &font, pal);
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW_HEIGHT, items.len(), |ui, shown| {
            // The highlighted row is brought into view even when it is not
            // drawn (it is off screen).
            if self.scroll_to_selected && self.selected < items.len() {
                let top = ui.max_rect().top() - shown.start as f32 * ROW_HEIGHT;
                let at = Rect::from_min_size(
                    egui::pos2(
                        ui.max_rect().left(),
                        top + self.selected as f32 * ROW_HEIGHT,
                    ),
                    egui::vec2(ui.max_rect().width(), ROW_HEIGHT),
                );
                ui.scroll_to_rect(at, None);
            }
            let first = shown.start;
            for i in shown {
                let item = &items[i];
                self.drawn_rows.set((first, self.drawn_rows.get().1 + 1));
                let selected = i == self.selected;
                let image = match item {
                    Row::Item(it) if matches!(it.kind, Kind::Image { .. }) => Some(it),
                    _ => None,
                };
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_HEIGHT),
                    Sense::click(),
                );
                // A code hit's whole `repo/path:line` on hover (3.21.0).
                let resp = match item {
                    Row::Node { source, id, .. } => match self
                        .registry
                        .kludge_of(*source)
                        .and_then(|k| k.hit_place(*id))
                    {
                        Some(place) => resp.on_hover_text(place),
                        None => resp,
                    },
                    _ => resp,
                };
                let bg = rect.shrink2(egui::vec2(6.0, 2.0));
                if selected {
                    ui.painter().rect_filled(bg, 6.0, pal.selection);
                } else if resp.hovered() {
                    ui.painter().rect_filled(bg, 6.0, pal.hover);
                }
                let (label, slot, pinned) = match item {
                    Row::Item(e) => (e.label.as_deref(), e.slot, e.pinned),
                    Row::Secret(r) => (None, r.slot, false),
                    Row::Line { .. }
                    | Row::Source(_)
                    | Row::Node { .. }
                    | Row::Menu { .. }
                    | Row::Jump { .. } => (None, None, false),
                };
                let cy = rect.center().y;
                // Pin marker column (TEXT and MEDIA tabs).
                if mark_pinned && pinned {
                    ui.painter().circle_filled(
                        egui::pos2(rect.left() + PAD + 3.0, cy),
                        3.0,
                        pal.accent,
                    );
                }
                let mut left = rect.left() + PAD + 12.0;
                if let Some(it) = image {
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(left, cy - THUMB_PT / 2.0),
                        egui::vec2(THUMB_PT, THUMB_PT),
                    );
                    if let Some(tex) = self.thumb(it) {
                        let sz = tex.size_vec2();
                        let scale = THUMB_PT / sz.x.max(sz.y).max(1.0);
                        let fit = egui::Rect::from_center_size(cell.center(), sz * scale);
                        ui.painter().image(
                            tex.id(),
                            fit,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        ui.painter().rect_stroke(
                            cell,
                            3.0,
                            Stroke::new(1.0, pal.border),
                            egui::StrokeKind::Inside,
                        );
                    }
                    left += THUMB_PT + 8.0;
                }
                let tag = match item {
                    Row::Node { tag, .. } if !tag.is_empty() => Some(ui.fonts_mut(|f| {
                        f.layout_no_wrap(tag.clone(), FontId::proportional(11.0), pal.dim)
                    })),
                    // A group of the main menu (3.22.0).
                    Row::Menu {
                        node: Node::Group(_),
                        ..
                    } => Some(ui.fonts_mut(|f| {
                        f.layout_no_wrap("›".into(), FontId::proportional(15.0), pal.dim)
                    })),
                    _ => None,
                };
                let tag_width = tag.as_ref().map_or(0.0, |g| g.size().x.min(220.0) + 12.0);
                let text_width = rect.right()
                    - PAD
                    - left
                    - tag_width
                    - if slot.is_some() { BADGE_WIDTH } else { 0.0 };
                let mut job = LayoutJob {
                    wrap: TextWrapping::truncate_at_width(text_width.max(10.0)),
                    ..Default::default()
                };
                let fg = egui::TextFormat::simple(font.clone(), pal.fg);
                let dim = egui::TextFormat::simple(font.clone(), pal.dim);
                // A root search hit says which source it is from.
                if at_root && let Some(prefix) = root_prefix(&self.registry, item) {
                    job.append(prefix, 0.0, dim.clone());
                    job.append("   ", 0.0, dim.clone());
                }
                match item {
                    Row::Source(id) => {
                        job.append("▸  ", 0.0, dim.clone());
                        let name = self.registry.get(*id).map_or("", |s| s.name());
                        job.append(name, 0.0, fg.clone());
                    }
                    // 3.35.0: a jump key, its letter, then where it goes.
                    Row::Jump { letter, index } => {
                        let j = &root::JUMPS[*index];
                        job.append(&letter.to_string(), 0.0, fg.clone());
                        job.append(j.label, 18.0, fg.clone());
                        job.append(&root::jump_place(j), 12.0, dim.clone());
                    }
                    // 3.22.0: an entry or a group (a `›` at its right), its
                    // hint dim; a search's alias after the label.
                    Row::Menu { node, alias } => {
                        let (label, hint) = root::label(*node);
                        job.append(label, 0.0, fg.clone());
                        match alias {
                            Some(a) => job.append(&format!(" · {a}"), 0.0, dim.clone()),
                            None => job.append(hint, 12.0, dim.clone()),
                        }
                    }
                    Row::Node {
                        source,
                        text,
                        hint,
                        child,
                        dim: note,
                        id,
                        ..
                    } => {
                        // Leaves line their hints up after the widest key
                        // of the list (capped).
                        let key_w = ui
                            .fonts_mut(|f| f.layout_no_wrap(one_line(text), font.clone(), pal.fg))
                            .size()
                            .x;
                        let pad = match (child, key_col) {
                            (None, Some(col)) => (col - key_w).max(12.0),
                            _ => 12.0,
                        };
                        // A code hit's row in colours (3.20.0), its path
                        // fitted to the room left (3.21.0).
                        let room = ((text_width - key_w - pad) / char_w).max(0.0) as usize;
                        let coloured = (!*note && child.is_none())
                            .then(|| {
                                self.registry
                                    .get(*source)
                                    .and_then(|s| s.row_spans(*id, text, hint, room))
                            })
                            .flatten();
                        if *note {
                            job.append(hint, 0.0, dim.clone());
                        } else {
                            if child.is_some() {
                                job.append("▸  ", 0.0, dim.clone());
                            }
                            match &coloured {
                                Some((t, _)) => append_spans(&mut job, t, 0.0, &font, pal),
                                None => job.append(&one_line(text), 0.0, fg.clone()),
                            }
                            if !hint.is_empty() {
                                match &coloured {
                                    Some((_, h)) => append_spans(&mut job, h, pad, &font, pal),
                                    None => job.append(hint, pad, dim.clone()),
                                }
                            }
                        }
                    }
                    Row::Line { text, hint, .. } => {
                        job.append(&one_line(text), 0.0, fg.clone());
                        if !hint.is_empty() {
                            // A row with only a hint is a dim note
                            // (Containers' "no running containers").
                            if !text.is_empty() {
                                job.append("   ", 0.0, dim.clone());
                            }
                            job.append(hint, 0.0, dim.clone());
                        }
                    }
                    Row::Item(_) | Row::Secret(_) => {
                        if let Some(label) = label {
                            job.append(label, 0.0, fg.clone());
                            job.append("  ", 0.0, dim.clone());
                            job.append(&preview(item), 0.0, dim.clone());
                        } else {
                            job.append(&preview(item), 0.0, fg.clone());
                        }
                    }
                }
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let pos = egui::pos2(left, cy - galley.size().y / 2.0);
                ui.painter().galley(pos, galley, pal.fg);
                if let Some(g) = tag {
                    let at = egui::pos2(
                        rect.right() - PAD - g.size().x.min(220.0),
                        cy - g.size().y / 2.0,
                    );
                    ui.painter().with_clip_rect(rect).galley(at, g, pal.dim);
                }
                if let Some(n) = slot {
                    ui.painter().text(
                        egui::pos2(rect.right() - PAD, cy),
                        egui::Align2::RIGHT_CENTER,
                        platform::accel_label(&format!("{}+{n}", self.cfg.slot_modifier)),
                        FontId::proportional(10.5),
                        pal.dim,
                    );
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
            }
        });
        self.scroll_to_selected = false;
        clicked
    }
}

/// A JSON piece's colour (3.18.0): muted hues mixed into the text colour,
/// so they read on the light and the dark theme alike (and on a custom
/// one); punctuation dim, plain text the text colour. 3.20.0: code's
/// keywords and types, comments dim, a hit's score fainter still.
fn tone_color(tone: sources::Tone, pal: &Palette) -> Color32 {
    use sources::Tone;
    let hue = match tone {
        Tone::Text => return pal.fg,
        Tone::Punct | Tone::Comment => return pal.dim,
        Tone::Faint => return mix(pal.dim, pal.bg, 0.4),
        Tone::Key => pal.accent,
        Tone::Str => Color32::from_rgb(76, 160, 92),
        Tone::Num => Color32::from_rgb(204, 140, 52),
        Tone::Lit => Color32::from_rgb(170, 110, 200),
        Tone::Kw => Color32::from_rgb(86, 124, 222),
        Tone::Type => Color32::from_rgb(40, 160, 170),
    };
    mix(pal.fg, hue, 0.6)
}

/// A row's pieces (3.20.0, `Source::row_spans`) into `job`: dim ones
/// dim, the rest in their tone.
fn append_spans(
    job: &mut LayoutJob,
    spans: &[sources::Span],
    lead: f32,
    font: &FontId,
    pal: &Palette,
) {
    for (i, s) in spans.iter().enumerate() {
        let color = if s.dim {
            pal.dim
        } else {
            tone_color(s.tone, pal)
        };
        let at = if i == 0 { lead } else { 0.0 };
        job.append(&s.text, at, egui::TextFormat::simple(font.clone(), color));
    }
}

/// `a` and `b` mixed, `t` of `b` (alpha from `a`).
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    let [ar, ag, ab, aa] = a.to_srgba_unmultiplied();
    let [br, bg, bb, _] = b.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(ch(ar, br), ch(ag, bg), ch(ab, bb), aa)
}

/// Where leaf hints start in a list of tree rows: after the widest key
/// (at most 40% of the width), so `za   Toggle…` lines up. None when the
/// list has no leaf with a hint.
/// A rich detail's text: dim spans in the dim colour, secret spans
/// masked unless `revealed`, a JSON body's pieces in their muted colours
/// (`tone_color`), all monospace.
fn rich_job(spans: &[sources::Span], revealed: bool, pal: &Palette, size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = FontId::monospace(size);
    for s in spans {
        let color = if s.dim || (s.secret && !revealed) {
            pal.dim
        } else {
            tone_color(s.tone, pal)
        };
        let text = if s.secret && !revealed {
            sources::mask(&s.text)
        } else {
            s.text.clone()
        };
        job.append(&text, 0.0, egui::TextFormat::simple(font.clone(), color));
    }
    job
}

/// 3.32.0: over the keys `rows::key_sample` picks (the longest, for a
/// big list), once per list.
fn node_key_column(ui: &Ui, keys: &[&str], font: &FontId, width: f32) -> Option<f32> {
    let widths: Vec<f32> = keys
        .iter()
        .map(|text| {
            ui.fonts_mut(|f| f.layout_no_wrap(one_line(text), font.clone(), Color32::WHITE))
                .size()
                .x
        })
        .collect();
    let widest = widths
        .into_iter()
        .fold(None, |m: Option<f32>, w| Some(m.map_or(w, |m| m.max(w))))?;
    Some((widest + 16.0).min(width * 0.4))
}

/// The note editor's text fields have fixed ids so focus can be moved
/// before they are drawn.
fn note_field_id(f: NoteField) -> egui::Id {
    egui::Id::new(match f {
        NoteField::Label => "pluck-note-label",
        NoteField::Body => "pluck-note-body",
        NoteField::Find => "pluck-note-find",
        NoteField::With => "pluck-note-replace",
    })
}

/// The form's preview: the method and URL, then the headers, query,
/// body and auth Kludge would store, masked values drawn with
/// `sources::mask`; or what Kludge said instead.
fn preview_job(p: &form::Preview, older: bool, pal: &Palette) -> LayoutJob {
    let mono = FontId::monospace(12.0);
    let fg = egui::TextFormat::simple(mono.clone(), pal.fg);
    let dim = egui::TextFormat::simple(mono.clone(), pal.dim);
    let bad = egui::TextFormat::simple(mono, Color32::from_rgb(230, 80, 70));
    let mut job = LayoutJob::default();
    match p {
        form::Preview::Empty => job.append("what Kludge makes of the command shows here", 0.0, dim),
        form::Preview::Waiting => job.append("previewing…", 0.0, dim),
        form::Preview::Failed(e) => job.append(e, 0.0, bad),
        form::Preview::Local(t) => {
            job.append(t, 0.0, fg);
            if older {
                job.append("\nheaders and body as the command says", 0.0, dim);
            }
        }
        // 3.26.0: a flow on the request it matched.
        form::Preview::Ready(p) if p.is_flow() => {
            job.append(&format!("{} {}", p.method, p.url), 0.0, fg.clone());
            let line = |job: &mut LayoutJob, what: &str, text: &str| {
                job.append(&format!("\n{what:<9}"), 0.0, dim.clone());
                job.append(text, 0.0, fg.clone());
            };
            line(
                &mut job,
                "matches",
                &format!(
                    "{} (a flow on it; no request is added)",
                    p.matched.as_deref().unwrap_or("")
                ),
            );
            let vars: Vec<String> = p.vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
            line(
                &mut job,
                "vars",
                &if vars.is_empty() {
                    "none captured".to_string()
                } else {
                    vars.join(" ")
                },
            );
            let names: Vec<&str> = p.headers.iter().map(|h| h.key.as_str()).collect();
            line(
                &mut job,
                "headers",
                &if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                },
            );
            // 3.28.0: what was left out, and that the presets supply a
            // credential.
            if let Some(l) = form::left_out(&p.dropped) {
                job.append(&format!("\n{l}"), 0.0, fg.clone());
            }
            if let Some(b) = p
                .body
                .as_ref()
                .filter(|b| b.kind != "none" && !b.kind.is_empty())
            {
                job.append(&format!("\n{:<9}", "body"), 0.0, dim.clone());
                job.append(&format!("{} · ", b.kind), 0.0, dim);
                job.append(&parse_one_line(&b.preview), 0.0, fg);
            }
        }
        form::Preview::Ready(p) => {
            // 3.31.2 (Kludge 8.5.0): why the curl is not a flow, first.
            if let Some(l) = form::not_a_flow(p.near.as_ref()) {
                job.append(&format!("{l}\n"), 0.0, bad.clone());
            }
            job.append(&format!("{} {}", p.method, p.url), 0.0, fg.clone());
            let pairs = |job: &mut LayoutJob, what: &str, list: &[sources::kludge::Pair]| {
                for (i, h) in list.iter().enumerate() {
                    let head = if i == 0 { what } else { "" };
                    job.append(&format!("\n{head:<9}"), 0.0, dim.clone());
                    job.append(&format!("{}: ", h.key), 0.0, fg.clone());
                    if h.masked {
                        job.append(&sources::mask(&h.value), 0.0, dim.clone());
                    } else {
                        job.append(&parse_one_line(&h.value), 0.0, fg.clone());
                    }
                }
            };
            pairs(&mut job, "headers", &p.headers);
            pairs(&mut job, "query", &p.query);
            match &p.body {
                Some(b) if b.kind != "none" && !b.kind.is_empty() => {
                    job.append(&format!("\n{:<9}", "body"), 0.0, dim.clone());
                    job.append(&format!("{} · ", b.kind), 0.0, dim.clone());
                    job.append(&parse_one_line(&b.preview), 0.0, fg.clone());
                }
                _ => job.append(&format!("\n{:<9}none", "body"), 0.0, dim.clone()),
            }
            if let Some(a) = &p.auth {
                job.append(&format!("\n{:<9}", "auth"), 0.0, dim.clone());
                job.append(a, 0.0, fg.clone());
            }
            // 3.28.0 (Kludge 8.3.1): the headers Kludge left out; a
            // credential among them is the presets'.
            if let Some(l) = form::left_out(&p.dropped) {
                job.append(&format!("\n{l}"), 0.0, fg);
            }
        }
    }
    job
}

/// One line of at most 200 characters (a header value, a body preview).
fn parse_one_line(t: &str) -> String {
    one_line(t).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The form's text fields have fixed ids, as the editor's do.
fn form_field_id(f: Field) -> egui::Id {
    egui::Id::new(match f {
        Field::Curl => "pluck-form-curl",
        Field::Collection => "pluck-form-collection",
        Field::Folder => "pluck-form-folder",
        Field::Name => "pluck-form-name",
        Field::Flow => "pluck-form-flow",
    })
}

/// The Edit and send form's text fields have fixed ids too.
fn edit_field_id(f: EditField) -> egui::Id {
    egui::Id::new(("pluck-edit", f))
}

/// Apply the typing in `events` to the end of `field` (where the caret is
/// while someone types): text is appended, Backspace removes the last
/// character. True when `field` changed. Used for the keys that arrive in
/// the same frame as, and before, an Enter or Tab that moves the focus.
fn apply_typed(field: &mut String, events: &[egui::Event]) -> bool {
    let mut changed = false;
    for e in events {
        match e {
            egui::Event::Text(t) => {
                field.push_str(t);
                changed |= !t.is_empty();
            }
            egui::Event::Key {
                key: Key::Backspace,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => {
                changed |= field.pop().is_some();
            }
            _ => {}
        }
    }
    changed
}

/// ⌃⇧v and `pluck show`: the clipboard, on the section last used, with no
/// root above it.
/// The curl command a clipboard row holds (a text item; never a secret).
fn curl_of(row: &Row) -> Option<String> {
    match row {
        Row::Item(Item {
            kind: Kind::Text(t),
            ..
        }) => sources::kludge::curl_command(t).map(str::to_string),
        _ => None,
    }
}

/// The newest text item on the clipboard (3.29.0: Repos' `From
/// clipboard` row when it is a GitHub link).
fn newest_text(items: &[Item]) -> Option<String> {
    items
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::Text(t) => Some((e.captured_at, t)),
            _ => None,
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, t)| t.trim().to_string())
}

/// The newest text item on the clipboard that is a curl command.
fn newest_curl(items: &[Item]) -> Option<String> {
    items
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::Text(t) => {
                sources::kludge::curl_command(t).map(|c| (e.captured_at, c.to_string()))
            }
            _ => None,
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, c)| c)
}

/// The newest text item on the clipboard that looks like a token (a
/// JWT, a long one with no spaces; `http::link::token_like`), 3.24.0.
fn newest_token(items: &[Item]) -> Option<sources::http::link::ClipToken> {
    let newest = items
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::Text(t) => Some((e.captured_at, t)),
            _ => None,
        })
        .filter_map(|(at, t)| sources::http::link::token_like(t).map(|(tok, kind)| (at, tok, kind)))
        .max_by_key(|(at, _, _)| *at)?;
    let (at, tok, kind) = newest;
    Some(sources::http::link::ClipToken {
        value: zeroize::Zeroizing::new(tok.to_string()),
        kind,
        at,
    })
}

fn clipboard_view() -> View {
    View::open(SourceId::Clipboard, clip_section(), false)
}

/// Slot hotkeys (⌃⇧1–9 by default) paste without the panel: slot 1 is the first
/// pinned item, then recent clips, then secrets. Safe from any thread.
/// Add the system's Apple Symbols font as a fallback to both families,
/// for the `⌃ ⌘ ⌥ ⌫ ⏎` glyphs egui's own fonts lack. The panel and the
/// Settings window both call it.
pub fn install_symbol_font(ctx: &egui::Context) {
    let Some(bytes) = platform::symbol_font() else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symbols".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("symbols".into());
    }
    ctx.set_fonts(fonts);
}

pub fn paste_slot_direct(slot: usize) {
    paste_slot_direct_with(slot, false);
}

fn paste_slot_direct_with(slot: usize, restore_focus: bool) {
    let Some(item) = store::snapshot().nth(slot) else {
        say!("slot {} is empty", slot + 1);
        return;
    };
    std::thread::spawn(move || match item {
        SlotItem::Item(e) => paste::paste_item(e, restore_focus),
        SlotItem::Secret(s) => match store::fetch_secret(&s) {
            Ok(v) => paste::paste_secret(v, restore_focus),
            Err(e) => say!("slot secret fetch failed: {e}"),
        },
    });
}

/// One line per row: newlines and tabs collapse to a space, long text is
/// truncated at layout time. Files show their basenames, images their size.
fn preview(row: &Row) -> String {
    match row {
        Row::Item(e) => match &e.kind {
            Kind::Text(t) => one_line(t),
            Kind::Image { w, h, .. } => format!("{w}×{h} image"),
            Kind::Files(f) => store::basenames(f).join(", "),
        },
        Row::Secret(s) => s.label.clone(),
        Row::Line { text, .. } | Row::Node { text, .. } => one_line(text),
        Row::Source(_) | Row::Menu { .. } | Row::Jump { .. } => String::new(),
    }
}

/// The first 200 characters of `t` with line breaks and tabs as spaces.
fn one_line(t: &str) -> String {
    t.chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .take(200)
        .collect()
}

/// Decode an image item's blob into a thumbnail at most `THUMB_PX` on a side.
fn decode_thumb(kind: &Kind) -> Option<egui::ColorImage> {
    let png = store::read_blob(kind).ok()?;
    let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?;
    let rgba = img.thumbnail(THUMB_PX, THUMB_PX).to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

impl eframe::App for PluckApp {
    /// Unreleased: every wake, a hidden window's included (eframe runs
    /// this alone then: no pass, nothing painted): the sweep when due.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(Instant::now());
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent: the rounded panel below is the only thing drawn.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        if !self.window_configured {
            platform::configure_window(&*frame);
            self.window_configured = true;
            // X11 (3.38.0): the window is mapped at start whatever
            // `with_visible(false)` said, and takes the focus; hidden
            // until a hotkey or `pluck show` asks for it, as on macOS.
            #[cfg(target_os = "linux")]
            if !self.visible {
                root.ctx()
                    .send_viewport_cmd(ViewportCommand::Visible(false));
                say!("panel: hidden at start");
            }
        }
        self.frame_ui(root);
    }
}

impl PluckApp {
    /// One frame: events, keys, loads, then the panel drawn. Apart from
    /// `eframe::App::ui` (which configures the window first), the tests
    /// drive it with `Context::run_ui`, typed text and all.
    fn frame_ui(&mut self, root: &mut Ui) {
        // 3.31.3: a frame of `frames::SLOW` or more says where it went.
        let mut clock = frames::FrameClock::start();
        let ctx = root.ctx().clone();
        self.sync_config(&ctx);
        self.sync_snapshot();
        self.sync_notes();
        self.receive_thumbs(&ctx);
        clock.mark("sync");

        while let Ok(ev) = self.rx.try_recv() {
            self.handle_event(&ctx, ev);
        }

        // After the events: one sent while the panel was behind another
        // app is handled as such (the hotkey for the editor brings it
        // back rather than closing it).
        self.track_focus(&ctx);
        clock.mark("events");

        self.drive_lists(&ctx);
        self.drive_containers(&ctx);
        self.track_query();
        self.drive_trees(&ctx);
        self.drive_form(&ctx);
        self.drive_edit(&ctx);
        self.drive_filter(&ctx);
        clock.mark("drive");

        let items = self.rows();
        self.selected = self.selected.min(items.len().saturating_sub(1));
        clock.mark("rows");
        self.sync_json();
        self.handle_keys(&ctx, &items);
        self.sync_json();
        clock.mark("keys");
        // Keys can hide the panel or leave the source: stop listing now;
        // or open Processes or Windows: list them now.
        self.drive_lists(&ctx);
        self.drive_containers(&ctx);
        self.drive_trees(&ctx);
        self.drive_form(&ctx);
        self.drive_edit(&ctx);
        self.drive_filter(&ctx);
        clock.mark("drive again");
        // Keys can change what the list shows (view, section, mode, Settings).
        let items = if self.visible { self.rows() } else { items };
        self.selected = self.selected.min(items.len().saturating_sub(1));
        clock.mark("rows again");
        if self.visible && self.in_note() {
            self.note_autosave(&ctx);
            self.note_reload();
        }
        self.sync_preview(&ctx, &items);
        clock.mark("preview");
        if let Some((msg, went)) = self.outside_said.lock().ok().and_then(|mut s| s.take()) {
            self.status = Some((msg, Instant::now()));
            // The editor opened (a Ply pane, TextEdit): it has the user now.
            if went && self.handoff && self.visible {
                say!("panel: the note is in its editor; hiding");
                self.hide(&ctx);
            }
        }
        self.fit_to_content(&ctx, self.list_len(items.len()));
        clock.mark("fit");

        let pal = self.palette(&ctx);
        let frame_style = egui::Frame::new()
            .fill(pal.bg)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(10.0)
            .inner_margin(0);
        egui::CentralPanel::default()
            .frame(frame_style)
            .show(root, |ui| {
                ui.visuals_mut().override_text_color = Some(pal.fg);
                let full = ui.max_rect();
                let header = Rect::from_min_size(full.min, egui::vec2(full.width(), HEADER_HEIGHT));
                let footer = Rect::from_min_max(
                    egui::pos2(full.left(), full.bottom() - FOOTER_HEIGHT),
                    full.max,
                );
                let list = Rect::from_min_max(
                    egui::pos2(full.left(), header.bottom()),
                    egui::pos2(full.right(), footer.top()),
                );
                let in_note = self.in_note();
                let in_form = self.in_form();
                let in_edit = self.in_edit();
                let in_help = self.help.is_some();
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(header.shrink2(egui::vec2(PAD, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        if in_help {
                            self.draw_help_header(ui, &pal)
                        } else if in_note {
                            self.draw_note_header(ui, &pal)
                        } else if in_form {
                            self.draw_form_header(ui, &pal)
                        } else if in_edit {
                            self.draw_edit_header(ui, &pal)
                        } else {
                            self.draw_header(ui, &pal)
                        }
                    },
                );
                ui.painter().hline(
                    header.x_range(),
                    header.bottom() - 0.5,
                    Stroke::new(1.0, pal.border),
                );
                let clicked = ui
                    .scope_builder(UiBuilder::new().max_rect(list), |ui| {
                        if in_help {
                            self.draw_help(ui, &pal);
                            None
                        } else if in_note {
                            self.draw_note_body(ui, &pal);
                            None
                        } else if in_form {
                            self.draw_form(ui, &pal);
                            None
                        } else if in_edit {
                            self.draw_edit(ui, &pal);
                            None
                        } else if self.detail.is_some() {
                            self.draw_detail(ui, &pal);
                            None
                        } else if let Some((rows, pane)) = self.preview_split(list) {
                            let clicked = ui
                                .scope_builder(UiBuilder::new().max_rect(rows), |ui| {
                                    self.draw_list(ui, &pal, &items)
                                })
                                .inner;
                            ui.scope_builder(UiBuilder::new().max_rect(pane), |ui| {
                                self.draw_preview(ui, &pal)
                            });
                            clicked
                        } else {
                            self.draw_list(ui, &pal, &items)
                        }
                    })
                    .inner;
                ui.painter().hline(
                    footer.x_range(),
                    footer.top() + 0.5,
                    Stroke::new(1.0, pal.border),
                );
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(footer.shrink2(egui::vec2(PAD, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| self.draw_footer(ui, &pal),
                );
                if let Some(i) = clicked {
                    self.selected = i;
                    if std::mem::take(&mut self.focus_click) {
                        say!("click brought the panel back: row selected, not run");
                    } else {
                        self.activate_row(&ctx, items[i].clone());
                    }
                }
            });

        if self.visible {
            // Poll the clipboard/config generations while showing; when
            // hidden, frames only run on request_repaint from main::dispatch.
            // A run view ticks faster: its spinner, its time, its output.
            let running = self.detail_content().is_some_and(|d| {
                matches!(
                    d.body,
                    sources::Body::Rich {
                        run: Some(sources::RunState::Running { .. }),
                        ..
                    }
                )
            });
            let every = if running { 100 } else { 250 };
            ctx.request_repaint_after(Duration::from_millis(every));
        }
        clock.mark("draw");
        let (took, phases) = clock.done();
        if let Some(line) = self.slow.line(Instant::now(), took, &phases, items.len()) {
            say!("{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Note;
    use crate::sources::http::jsonview;
    use crate::sources::processes::{Proc, ProcessSource};
    use crate::sources::{ClipboardSource, MenuSource, NotesSource};
    use crate::store::Snapshot;
    use std::sync::Arc;
    use std::time::SystemTime;

    fn text_item(id: u64, text: &str) -> Item {
        Item {
            id,
            kind: Kind::Text(Arc::from(text)),
            captured_at: SystemTime::UNIX_EPOCH,
            label: None,
            slot: None,
            pinned: false,
        }
    }

    /// Clipboard (two text items), Notes (one), Processes (two), and a
    /// pending menu.
    fn registry() -> Registry {
        Registry {
            clipboard: ClipboardSource::new(Snapshot {
                items: vec![text_item(1, "ssh -t megabox"), text_item(2, "Hello world")],
                secrets: Vec::new(),
            }),
            notes: NotesSource::new(
                vec![Note {
                    id: 5,
                    label: "standup".into(),
                    text: "ask about the cache".into(),
                    created: 0,
                    updated: 0,
                    mono: false,
                }],
                Some(0),
            ),
            processes: ProcessSource::with_procs(
                vec![
                    Proc {
                        pid: 731,
                        name: "Safari".into(),
                        cpu: 3.0,
                        mem: 1.0,
                    },
                    Proc {
                        pid: 42,
                        name: "zsh".into(),
                        cpu: 0.1,
                        mem: 0.1,
                    },
                ],
                999_999,
            ),
            tatami: None,
            containers: None,
            kludge: None,
            http: None,
            issei: None,
            artifactory: None,
            browser: None,
            repos: None,
            folders: None,
            apps: None,
            keys: None,
            passwords: None,
            menu: Some(MenuSource::new(
                7,
                vec!["alpha".into(), "beta".into()],
                Some("Pick a host".into()),
            )),
        }
    }

    #[test]
    fn root_rows() {
        let reg = registry();
        // No query (3.22.0): the pending menu, then the main menu's rows
        // present (no Browser in this registry; System for Processes).
        let rows = super::root_rows(&reg, "");
        let actions: Vec<Action> = rows.iter().map(|r| root_action(&reg, r)).collect();
        assert_eq!(
            actions,
            [
                Action::Drill(SourceId::Menu),
                Action::Menu(Node::Entry(root::EntryId::Clipboard)),
                Action::Menu(Node::Entry(root::EntryId::Notes)),
                Action::Menu(Node::Group(GroupId::System)),
            ]
        );
        assert!(rows.iter().all(|r| root_prefix(&reg, r).is_none()));
        // An entry's name: only that entry.
        let rows = super::root_rows(&reg, "clip");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(
            rows[0],
            Row::Menu {
                node: Node::Entry(root::EntryId::Clipboard),
                alias: None
            }
        ));
        // A clipboard item's text: that item, under the source's name.
        let rows = super::root_rows(&reg, "HELLO");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(&rows[0], Row::Item(i) if i.id == 2));
        assert_eq!(root_prefix(&reg, &rows[0]), Some("Clipboard"));
        assert_eq!(root_action(&reg, &rows[0]), Action::Paste);
        // Hits from the other sources act as they do inside them.
        let rows = super::root_rows(&reg, "safari");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(root_prefix(&reg, &rows[0]), Some("Processes"));
        assert_eq!(
            root_action(&reg, &rows[0]),
            Action::Signal {
                pid: 731,
                force: false
            }
        );
        // A note opens in the editor.
        let rows = super::root_rows(&reg, "cache");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(root_prefix(&reg, &rows[0]), Some("Notes"));
        assert_eq!(root_action(&reg, &rows[0]), Action::OpenNote(5));
        let rows = super::root_rows(&reg, "beta");
        assert_eq!(root_action(&reg, &rows[0]), Action::Pick("beta".into()));
    }

    #[test]
    fn root_search_takes_at_most_twenty_rows_per_source() {
        let mut reg = registry();
        reg.clipboard.snap.items = (0..30).map(|i| text_item(i, "same text")).collect();
        assert_eq!(super::root_rows(&reg, "same").len(), ROOT_HITS);
    }

    #[test]
    fn keys_before_a_field_switch_are_applied_to_the_old_field() {
        let key = |k: Key| egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut label = "stand".to_string();
        let events = [
            egui::Event::Text("upx".into()),
            key(Key::Backspace),
            egui::Event::Text("-zq".into()),
        ];
        assert!(apply_typed(&mut label, &events));
        assert_eq!(label, "standup-zq");
        assert!(!apply_typed(&mut label, &[key(Key::ArrowLeft)]));
    }

    #[test]
    fn hint_text() {
        let reg = registry();
        let inside = |source| View::open(source, 0, false);
        assert_eq!(super::hint_text(&View::Root, &reg, Mode::Search), "Search");
        assert_eq!(
            super::hint_text(&inside(SourceId::Clipboard), &reg, Mode::Search),
            "Search Clipboard"
        );
        assert_eq!(
            super::hint_text(&inside(SourceId::Processes), &reg, Mode::Search),
            "Search Processes"
        );
        assert_eq!(
            super::hint_text(&inside(SourceId::Notes), &reg, Mode::Search),
            "Search Notes"
        );
        assert_eq!(
            super::hint_text(&inside(SourceId::Menu), &reg, Mode::Search),
            "Pick a host"
        );
        assert_eq!(
            super::hint_text(
                &inside(SourceId::Clipboard),
                &reg,
                Mode::SaveSecret { entry_id: 1 }
            ),
            "Name this secret, then Enter"
        );
    }

    // ───────── tree levels (3.7.0) ─────────

    use crate::sources::kludge::tests::{fake, fake_http, settle};

    /// The test registry plus Kludge and HTTP (3.18.0) on a fake CLI, with
    /// HTTP's Collections (its top row 1) loaded.
    fn tree_app() -> PluckApp {
        let mut reg = registry();
        let (k, _) = fake();
        let (mut h, _) = fake_http();
        settle(&mut h, &[1], "", |k| k.rows_at(&[1], 0, "").len() > 1);
        reg.kludge = Some(k);
        reg.http = Some(h);
        PluckApp::for_test(reg)
    }

    fn press(app: &mut PluckApp, ctx: &egui::Context, key: Key, mods: Modifiers) {
        app.track_query();
        let items = app.rows();
        app.selected = app.selected.min(items.len().saturating_sub(1));
        ctx.begin_pass(egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            }],
            ..Default::default()
        });
        app.handle_keys(ctx, &items);
        // Nothing is painted: the font atlas the pass made is dropped
        // (a debug build panics on an unapplied texture delta).
        ctx.end_pass().textures_delta.clear();
    }

    fn key(app: &mut PluckApp, ctx: &egui::Context, k: Key) {
        press(app, ctx, k, Modifiers::NONE);
    }

    fn texts(app: &PluckApp) -> Vec<String> {
        app.rows()
            .iter()
            .map(|r| match r {
                Row::Node {
                    text, hint, dim, ..
                } if *dim => format!("({hint})"),
                Row::Node { text, .. } | Row::Line { text, .. } => text.clone(),
                Row::Source(id) => format!("[{}]", id.log_name()),
                Row::Menu { node, alias } => match alias {
                    Some(a) => format!("{} · {a}", root::label(*node).0),
                    None => root::label(*node).0.to_string(),
                },
                Row::Item(_) | Row::Secret(_) => "item".into(),
                Row::Jump { letter, index } => format!("{letter} {}", root::JUMPS[*index].label),
            })
            .collect()
    }

    fn path(app: &PluckApp) -> Vec<usize> {
        app.view.trail().map(|t| t.path.clone()).unwrap_or_default()
    }

    /// Drive the open level's loads until `done` (2 s at most).
    fn settle_app(app: &mut PluckApp, ctx: &egui::Context, done: impl Fn(&PluckApp) -> bool) {
        let t = Instant::now();
        while !done(app) && t.elapsed() < Duration::from_secs(2) {
            app.drive_trees(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn descend_two_levels_and_back_with_each_selection_restored() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::Root);
        // Data & cloud › HTTP (3.22.0).
        let data = texts(&app)
            .iter()
            .position(|t| t == "Data & cloud")
            .unwrap();
        app.selected = data;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(texts(&app), ["Cloud", "Databases", "HTTP"]);
        let at = 2;
        app.selected = at;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.open_source(), Some(SourceId::Http));
        assert!(app.opened_from_root());
        settle_app(&mut app, &ctx, |a| texts(a)[0].starts_with("Profile:"));
        assert_eq!(texts(&app)[1], "Collections");
        key(&mut app, &ctx, Key::ArrowDown);
        key(&mut app, &ctx, Key::Enter); // into Collections
        assert_eq!(path(&app), [1]);
        assert_eq!(texts(&app)[1], "cfaas-local (no AWS)");
        key(&mut app, &ctx, Key::ArrowDown);
        key(&mut app, &ctx, Key::ArrowRight); // into cfaas-local
        assert_eq!(path(&app), [1, 1]);
        assert_eq!(texts(&app), ["agentcore-addition", "bedrock-sim-addition"]);
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Search HTTP (local) › Collections › cfaas-local (no AWS)"
        );
        assert!(
            app.footer_text().ends_with("Left back   Esc"),
            "{}",
            app.footer_text()
        );
        key(&mut app, &ctx, Key::ArrowDown);
        key(&mut app, &ctx, Key::ArrowLeft); // back to Collections
        assert_eq!(
            (path(&app), app.selected),
            (vec![1], 1),
            "cfaas-local again"
        );
        key(&mut app, &ctx, Key::Escape); // back to the top
        assert_eq!((path(&app), app.selected), (vec![], 1), "Collections again");
        key(&mut app, &ctx, Key::Escape); // opened from its group: back there
        assert_eq!(
            app.view,
            View::Group {
                id: GroupId::Data,
                from_root: true
            }
        );
        assert_eq!(app.selected, at, "HTTP highlighted");
        key(&mut app, &ctx, Key::Escape); // and the root, the group highlighted
        assert_eq!(app.view, View::Root);
        assert_eq!(app.selected, data);
        assert!(app.visible);
    }

    #[test]
    fn the_kludge_hotkey_opens_code_and_the_http_and_browser_hotkeys_their_entries() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.registry.browser = Some(crate::sources::browser::tests::absent().0);
        app.visible = false;
        // `kludge_hotkey`: the Code group (Kludge's old top is gone).
        app.handle_event(&ctx, crate::Event::ShowKludge);
        assert_eq!(
            app.view,
            View::Group {
                id: GroupId::Code,
                from_root: false
            }
        );
        assert_eq!(
            texts(&app),
            ["Search code", "Ask", "Knowledge notes", "Open editor"]
        );
        key(&mut app, &ctx, Key::Escape);
        assert!(!app.visible, "a hotkey's group closes on Esc");
        app.handle_event(&ctx, crate::Event::ShowHttp);
        assert_eq!(app.open_source(), Some(SourceId::Http));
        assert!(!app.opened_from_root());
        assert_eq!(
            super::rows_on_show(20, crate::Event::ShowHttp),
            crate::sources::http::TOP_ROWS
        );
        app.hide(&ctx);
        // `browser_hotkey`: Browser, typing a search straight away.
        app.handle_event(&ctx, crate::Event::ShowBrowser);
        assert_eq!(app.open_source(), Some(SourceId::Browser));
        app.query = "rust lifetimes".into();
        assert_eq!(texts(&app)[0], "Search Google: rust lifetimes");
    }

    #[test]
    fn a_tree_opened_by_its_hotkey_closes_from_its_top() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Http, 0, false));
        app.selected = 1;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [1]);
        key(&mut app, &ctx, Key::ArrowLeft);
        assert_eq!(path(&app), Vec::<usize>::new());
        key(&mut app, &ctx, Key::ArrowLeft);
        assert!(
            app.visible,
            "Left at the top of a hotkey-opened source does nothing"
        );
        key(&mut app, &ctx, Key::Escape);
        assert!(!app.visible, "Esc at its top hides");
    }

    #[test]
    fn a_loading_level_then_its_rows_and_an_error_level_with_its_detail() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        app.selected = 2;
        key(&mut app, &ctx, Key::Enter); // Notes, not loaded yet
        assert_eq!(texts(&app), ["(loading…)"]);
        settle_app(&mut app, &ctx, |a| texts(a).len() > 1);
        assert_eq!(texts(&app)[..2], ["Search text…", "Related (vector)…"]);
        key(&mut app, &ctx, Key::Escape);
        app.selected = 4;
        key(&mut app, &ctx, Key::Enter); // Cloud
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter); // S3: no credentials here
        settle_app(&mut app, &ctx, |a| texts(a) != ["(loading…)"]);
        let rows = texts(&app);
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].starts_with("(cloud s3 ls: profile local has no AWS credentials"),
            "{rows:?}"
        );
        key(&mut app, &ctx, Key::Enter);
        let d = app.detail_content().expect("the error's detail");
        assert_eq!(d.title, "S3 failed");
        assert!(
            app.footer_text().contains("Ctrl+c copy"),
            "{}",
            app.footer_text()
        );
        key(&mut app, &ctx, Key::Escape);
        assert!(app.detail.is_none());
        assert_eq!(path(&app), [4, 0], "Esc leaves the detail, not the level");
    }

    #[test]
    fn search_at_a_middle_level_lists_its_leaves_and_clearing_restores_the_row() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Http, 0, true));
        app.selected = 1;
        key(&mut app, &ctx, Key::Enter); // Collections
        app.selected = 1;
        key(&mut app, &ctx, Key::Enter); // cfaas-local
        app.selected = 1;
        app.query = "ping".into();
        app.track_query();
        assert_eq!(app.selected, 0, "a search starts at its first hit");
        let hits: Vec<(String, String)> = app
            .rows()
            .iter()
            .map(|r| match r {
                Row::Node { text, tag, .. } => (text.clone(), tag.clone()),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            hits,
            [
                ("GET ping".to_string(), "agentcore-addition".to_string()),
                ("GET ping".to_string(), "bedrock-sim-addition".to_string())
            ]
        );
        // Left moves the caret while something is typed.
        key(&mut app, &ctx, Key::ArrowLeft);
        assert_eq!(path(&app), [1, 1]);
        app.query.clear();
        app.track_query();
        assert_eq!(app.selected, 1, "the row from before the search");
    }

    #[test]
    fn a_flat_source_is_unchanged() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::Root);
        app.selected = texts(&app).iter().position(|t| t == "System").unwrap();
        key(&mut app, &ctx, Key::ArrowRight);
        app.selected = texts(&app).iter().position(|t| t == "Processes").unwrap();
        key(&mut app, &ctx, Key::ArrowRight);
        assert_eq!(app.open_source(), Some(SourceId::Processes));
        assert_eq!(path(&app), Vec::<usize>::new());
        assert_eq!(
            app.footer_text(),
            "Enter TERM   Ctrl+Backspace KILL   Left back   Esc"
        );
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Search Processes"
        );
        key(&mut app, &ctx, Key::ArrowRight);
        assert_eq!(
            app.open_source(),
            Some(SourceId::Processes),
            "Right does nothing here"
        );
        key(&mut app, &ctx, Key::ArrowLeft);
        assert!(matches!(
            app.view,
            View::Group {
                id: GroupId::System,
                ..
            }
        ));
        key(&mut app, &ctx, Key::ArrowLeft);
        assert_eq!(app.view, View::Root);
        app.enter_view(View::open(SourceId::Processes, 0, false));
        assert_eq!(app.footer_text(), "Enter TERM   Ctrl+Backspace KILL   Esc");
        key(&mut app, &ctx, Key::Escape);
        assert!(!app.visible);
    }

    #[test]
    fn breadcrumbs_are_cut_from_the_left() {
        let crumbs: Vec<String> = [
            "Kludge (dev)",
            "HTTP",
            "cfaas-local (no AWS)",
            "agentcore-addition",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let fits = |n: usize| move |t: &str| t.chars().count() <= n;
        assert_eq!(
            fit_crumbs(&crumbs, fits(100)),
            "Search Kludge (dev) › HTTP › cfaas-local (no AWS) › agentcore-addition"
        );
        assert_eq!(
            fit_crumbs(&crumbs, fits(60)),
            "Search … › HTTP › cfaas-local (no AWS) › agentcore-addition"
        );
        assert_eq!(
            fit_crumbs(&crumbs, fits(40)),
            "Search … › agentcore-addition"
        );
        assert_eq!(fit_crumbs(&crumbs, fits(15)), "Search …ddition");
        assert_eq!(fit_crumbs(&crumbs, fits(3)), "Search …");
    }

    /// 3.31.1: an S3 folder's hint says what a wildcard does, after the
    /// crumbs; crumbs go first to make room, then the tip.
    #[test]
    fn an_s3_folders_hint_says_what_a_wildcard_does() {
        use crate::sources::kludge::S3_TIP;
        let crumbs: Vec<String> = ["Cloud (dev)", "S3", "fake-bucket", "logs/"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let fits = |n: usize| move |t: &str| t.chars().count() <= n;
        assert_eq!(
            fit_hint(&crumbs, Some(S3_TIP), fits(100)),
            "Search Cloud (dev) › S3 › fake-bucket › logs/ · * and ? match names in this folder"
        );
        assert_eq!(
            fit_hint(&crumbs, Some(S3_TIP), fits(60)),
            "Search … › logs/ · * and ? match names in this folder"
        );
        assert_eq!(
            fit_hint(&crumbs, Some(S3_TIP), fits(25)),
            "Search … › logs/"
        );
        assert_eq!(
            fit_hint(&crumbs, None, fits(100)),
            fit_crumbs(&crumbs, fits(100))
        );
        // In the panel: at a folder of the fake bucket, not at S3's top.
        let (mut k, f) = crate::sources::kludge::tests::fake();
        f.s3.store(true, std::sync::atomic::Ordering::Relaxed);
        k.start_at(root::Start::Cloud);
        crate::sources::kludge::tests::rows_of(&mut k, &[0], "");
        crate::sources::kludge::tests::rows_of(&mut k, &[0, 0], "");
        let mut reg = registry();
        reg.kludge = Some(k);
        let at = |path: Vec<usize>| View::In {
            source: SourceId::Kludge,
            section: 0,
            from_root: false,
            trail: Trail {
                path,
                above: Vec::new(),
            },
            group: None,
        };
        assert_eq!(
            super::hint_text(&at(vec![0, 0]), &reg, Mode::Search),
            "Search Cloud (local) › S3 › fake-bucket · * and ? match names in this folder"
        );
        assert_eq!(
            super::hint_text(&at(vec![0]), &reg, Mode::Search),
            "Search Cloud (local) › S3"
        );
    }

    /// Glyphs the user reads as keys of their own (decision 10).
    const GLYPHS: [char; 8] = ['⏎', '↵', '←', '→', '⌘', '⌃', '⇧', '⌫'];

    #[test]
    fn no_hint_or_footer_names_a_key_with_a_glyph() {
        let mut app = tree_app();
        let mut seen = Vec::new();
        let mut views = vec![View::Root];
        for id in [
            SourceId::Clipboard,
            SourceId::Notes,
            SourceId::Processes,
            SourceId::Menu,
            SourceId::Kludge,
        ] {
            views.push(View::open(id, 0, true));
            views.push(View::open(id, 0, false));
        }
        for v in views {
            for mode in [
                Mode::Search,
                Mode::SaveSecret { entry_id: 1 },
                Mode::Rename {
                    id: 1,
                    is_secret: false,
                },
                Mode::Rename {
                    id: 1,
                    is_secret: true,
                },
                Mode::KeyName,
                Mode::KeyValue,
                Mode::RepoSave,
            ] {
                app.enter_view(v.clone());
                app.mode = mode;
                let n = app.rows().len();
                for sel in 0..n.max(1) {
                    app.selected = sel;
                    seen.push(app.footer_text());
                }
                seen.push(super::hint_text(&app.view, &app.registry, mode));
                seen.push(app.empty_message());
            }
        }
        // Every Kludge row's keys, at a few levels.
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        for p in [
            vec![],
            vec![4, 4, 0],
            vec![1],
            vec![1, 2],
            vec![1, 3],
            vec![1, 4, 0],
            vec![3],
            vec![4],
            vec![4, 4],
        ] {
            if let View::In { trail, .. } = &mut app.view {
                trail.path = p.clone();
            }
            for r in app.rows().iter() {
                seen.extend(app.registry.kludge.as_ref().unwrap().keys(r));
            }
        }
        app.detail = Some(OpenDetail {
            source: SourceId::Kludge,
            id: 3,
        });
        seen.push(app.footer_text());
        // A run view, running and done.
        let k = app.registry.kludge.as_mut().unwrap();
        let login = k
            .rows_at(&[4, 4], 0, "")
            .iter()
            .find_map(|r| match r {
                Row::Node { id, text, .. } if text == "Login" => Some(*id as usize),
                _ => None,
            })
            .unwrap();
        let wake: sources::Waker = Arc::new(|| {});
        let run = k.start_run(login, &wake).unwrap();
        app.detail = Some(OpenDetail {
            source: SourceId::Kludge,
            id: run,
        });
        seen.push(app.footer_text());
        std::thread::sleep(Duration::from_millis(50));
        seen.push(app.footer_text());
        app.detail = None;
        app.view = View::Note {
            id: None,
            from: NoteFrom::Hotkey,
        };
        app.note.field = NoteField::Label;
        seen.push(app.footer_text());
        app.note.field = NoteField::Body;
        seen.push(app.footer_text());
        seen.push(crate::settings::panel_keys_note());
        // The Import curl form's footer, field by field.
        app.view = View::ImportCurl;
        for f in Field::ALL {
            app.form_ui.field = f;
            seen.push(app.footer_text());
        }
        for s in &seen {
            assert!(
                !s.chars().any(|c| GLYPHS.contains(&c)),
                "a key glyph in {s:?}"
            );
        }
        assert!(seen.len() > 50, "{} strings checked", seen.len());
    }

    #[test]
    fn ctrl_e_reveals_a_secret_and_closing_the_view_masks_and_drops_it() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Clipboard, 3, false));
        app.registry
            .clipboard
            .view_with(7, "work token", "fake-secret-value-9876");
        app.detail = Some(OpenDetail {
            source: SourceId::Clipboard,
            id: 7,
        });
        let footer = app.footer_text();
        assert!(footer.contains("Ctrl+e reveal"), "{footer}");
        let body = app.detail_content().unwrap().body;
        assert!(body.has_secret());
        assert_eq!(
            body.copy_text(),
            Some(("fake-secret-value-9876".into(), true)),
            "Ctrl+c copies the real value, kept out of history"
        );
        press(&mut app, &ctx, Key::E, Modifiers::CTRL);
        assert!(app.revealed);
        assert!(app.footer_text().contains("Ctrl+e hide"));
        press(&mut app, &ctx, Key::E, Modifiers::CTRL);
        assert!(!app.revealed, "Ctrl+e again masks it");
        press(&mut app, &ctx, Key::E, Modifiers::CTRL);
        key(&mut app, &ctx, Key::Escape);
        assert!(app.detail.is_none());
        assert!(!app.revealed, "revealed does not outlive the view");
        assert!(
            !app.registry.clipboard.holds_secret(),
            "the value is dropped"
        );
        // Hiding drops it too.
        app.registry.clipboard.view_with(7, "work token", "x");
        app.detail = Some(OpenDetail {
            source: SourceId::Clipboard,
            id: 7,
        });
        app.revealed = true;
        app.hide(&ctx);
        assert!(!app.revealed && !app.registry.clipboard.holds_secret());
    }

    #[test]
    fn ctrl_e_does_nothing_in_a_view_without_secrets() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        // DB's Help: plain text.
        app.detail = Some(OpenDetail {
            source: SourceId::Kludge,
            id: 3,
        });
        assert!(!app.footer_text().contains("reveal"));
        press(&mut app, &ctx, Key::E, Modifiers::CTRL);
        assert!(!app.revealed);
    }

    #[test]
    fn a_query_level_keeps_its_search_across_the_ply_session_level() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![0, 0];
        }
        app.query = "main".into();
        app.kludge_op(
            &ctx,
            SourceId::Kludge,
            sources::kludge::Op::Pick {
                argv: vec!["/x/kludge".into(), "/a.py:1".into()],
                root: None,
            },
        );
        assert_eq!(path(&app), [0, 0, sources::kludge::PICK]);
        assert!(app.query.is_empty());
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), [0, 0]);
        assert_eq!(app.query, "main", "the search is back");
    }

    /// One whole frame as the panel runs it (`frame_ui`), with `events`:
    /// typed text reaches the search field the way egui hands it over.
    fn frame(app: &mut PluckApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        // The process-wide stores stay out of the test's sources.
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        )
        .textures_delta
        .clear();
    }

    // ───────── 3.18.0: HTTP's Edit and send ─────────

    /// 3.24.0 (Kludge 7.7.0): the form's Auth row is first; Left and
    /// Right on it pick as saved, a preset or Paste a token (its own
    /// hidden field), and dim the Authorization header off As saved.
    #[test]
    fn the_edit_forms_auth_row_takes_left_and_right() {
        use crate::sources::http::edit::AuthPick;
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (mut h, f) = fake_http();
        f.v77.store(true, std::sync::atomic::Ordering::Relaxed);
        settle(&mut h, &[1], "", |k| k.rows_at(&[1], 0, "").len() > 1);
        h.set_version((7, 7, 0));
        reg.http = Some(h);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![1, 1, 0];
            trail.above = vec![(1, String::new()), (1, String::new()), (0, String::new())];
        }
        app.selected = 0;
        press(
            &mut app,
            &ctx,
            Key::Enter,
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        assert_eq!(app.view, View::EditSend);
        frames_until(&mut app, &ctx, |a| {
            a.registry
                .http
                .as_ref()
                .and_then(|h| h.edit_form())
                .is_some_and(|f| f.state == EditState::Ready && f.presets.is_some())
        });
        let form = |a: &PluckApp| {
            a.registry
                .http
                .as_ref()
                .unwrap()
                .edit_form()
                .unwrap()
                .clone()
        };
        assert_eq!(form(&app).fields()[0], EditField::Auth);
        // Shift+Tab from Method: the Auth row.
        frame(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::SHIFT)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.edit_ui.field, EditField::Auth);
        assert!(
            app.footer_text().starts_with(
                "Ctrl+Enter send   Ctrl+d as sent   Esc back   Left/Right auth   Tab next field"
            ),
            "{}",
            app.footer_text()
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(form(&app).auth, AuthPick::Preset("OKTA_DEV".into()));
        assert!(form(&app).set_by_auth(1), "Authorization: set by Auth");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(form(&app).auth, AuthPick::Paste);
        assert!(form(&app).fields().contains(&EditField::AuthToken));
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert_eq!(form(&app).auth, AuthPick::Saved);
        // Left and Right in a text field still move its caret.
        frame(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::NONE)]);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert_eq!(app.edit_ui.field, EditField::Method);
        assert_eq!(form(&app).auth, AuthPick::Saved);
    }

    /// 3.24.0: Import from a link… in the panel: a 401, Paste a token in
    /// the search field (hidden, the clip copied last in it), Enter
    /// imports with it on stdin, and the link is back in the field with
    /// its result; Enter on that opens HTTP's Collections.
    #[test]
    fn a_link_import_takes_a_pasted_token_in_the_field_and_gives_the_link_back() {
        use crate::sources::kludge::tests::{PASTED_TOKEN, calls as kcalls};
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (mut h, f) = fake_http();
        f.v77.store(true, std::sync::atomic::Ordering::Relaxed);
        h.set_version((7, 7, 0));
        reg.http = Some(h);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![8];
            trail.above = vec![(8, String::new())];
        }
        let url = "http://localhost:8000/secured/docs";
        app.query = url.into();
        frames_until(&mut app, &ctx, |a| {
            texts(a).first().is_some_and(|t| t.starts_with("Import "))
        });
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, |a| {
            texts(a).iter().any(|t| t == "Paste a token")
        });
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Paste a token")
            .unwrap();
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, |a| a.mode == Mode::KeyValue);
        assert!(app.footer_text().starts_with("Enter import with it"));
        assert!(!app.footer_text().contains("Ctrl+s"), "always secret");
        assert_eq!(app.query, "", "no token-like clip: an empty field");
        app.query = PASTED_TOKEN.into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::Search);
        assert_eq!(app.query, url, "the link is back");
        frames_until(&mut app, &ctx, |a| {
            texts(a).first().is_some_and(|t| t.starts_with("Imported"))
        });
        assert!(
            kcalls(&f)
                .iter()
                .all(|c| !c.iter().any(|a| a.contains(PASTED_TOKEN)))
        );
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [1], "HTTP's Collections, looking for it");
        assert!(app.query.is_empty());
    }

    /// 3.24.0: the newest clip that looks like a token is what a token
    /// field starts with; ordinary text is not one.
    #[test]
    fn the_newest_token_like_clip_is_offered_and_ordinary_text_is_not() {
        let at = |s: u64| std::time::UNIX_EPOCH + Duration::from_secs(s);
        let text = |id: u64, t: &str, s: u64| Item {
            id,
            kind: Kind::Text(t.into()),
            captured_at: at(s),
            label: None,
            slot: None,
            pinned: false,
        };
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmYWtlIn0.c2lnbmF0dXJlLWZha2U";
        let items = vec![
            text(1, jwt, 100),
            text(2, "an ordinary sentence copied later", 300),
            text(3, "fake_older_tok_1a2b3c4d5e6f7a8b9c", 50),
        ];
        let got = newest_token(&items).unwrap();
        assert_eq!(*got.value, jwt);
        assert_eq!(got.kind, crate::sources::http::link::TokenKind::Jwt);
        assert_eq!(got.at, at(100));
        assert!(newest_token(&items[1..2]).is_none());
    }

    #[test]
    fn ctrl_shift_enter_opens_edit_and_send_esc_comes_back_and_ctrl_enter_sends_once() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.visible = true;
        app.registry.http.as_mut().unwrap().set_version((7, 3, 0));
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![1, 1, 0];
            trail.above = vec![(1, String::new()), (1, String::new()), (0, String::new())];
        }
        app.selected = 0;
        // 3.30.0: Enter opens the form; Ctrl+Shift+Enter is its alias.
        assert!(
            app.footer_text().starts_with(
                "Enter open (edit before sending)   Ctrl+Enter send   Ctrl+c copy curl"
            ),
            "{}",
            app.footer_text()
        );
        press(
            &mut app,
            &ctx,
            Key::Enter,
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        assert_eq!(app.view, View::EditSend);
        assert_eq!(app.reading_kind(), Some("edit"));
        assert!(!app.expanded(), "Edit and send opens compact (3.25.3)");
        assert!(
            app.detail.is_none(),
            "no send yet: Ctrl+Shift+Enter is not Ctrl+Enter"
        );
        frames_until(&mut app, &ctx, |a| {
            a.registry
                .http
                .as_ref()
                .and_then(|h| h.edit_form())
                .is_some_and(|f| f.state == EditState::Ready)
        });
        assert_eq!(
            app.footer_text(),
            "Ctrl+Enter send   Ctrl+d as sent   Esc back   Tab next field   Enter next field   Ctrl+n add header"
        );
        // Tab goes to the next field, not the one after (3.24.0).
        frame(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::NONE)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.edit_ui.field, EditField::Url);
        frame(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::SHIFT)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.edit_ui.field, EditField::Method);
        // Ctrl+n adds a header row, focused.
        frame(&mut app, &ctx, vec![key_event(Key::N, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.edit_ui.field, EditField::HeaderName(4));
        frame(&mut app, &ctx, vec![egui::Event::Text("X-New".into())]);
        assert_eq!(
            app.registry
                .http
                .as_ref()
                .unwrap()
                .edit_form()
                .unwrap()
                .headers[4]
                .name,
            "X-New"
        );
        // Esc: back on the request, nothing sent, the form gone.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_eq!(path(&app), [1, 1, 0]);
        assert!(app.registry.http.as_ref().unwrap().edit_form().is_none());
        // Again, then Ctrl+Enter: once Kludge took it, its run view.
        press(
            &mut app,
            &ctx,
            Key::Enter,
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        frames_until(&mut app, &ctx, |a| {
            a.registry
                .http
                .as_ref()
                .and_then(|h| h.edit_form())
                .is_some_and(|f| f.state == EditState::Ready)
        });
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| a.detail.is_some());
        assert_eq!(path(&app), [1, 1, 0], "the run view over the request");
        let d = app.detail_content().unwrap();
        assert_eq!(
            d.title,
            "kludge http send GET ping (as saved: nothing changed)"
        );
        // Below 7.3.0 the action says what it needs.
        app.close_detail();
        app.registry.http.as_mut().unwrap().set_version((7, 2, 0));
        press(
            &mut app,
            &ctx,
            Key::Enter,
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        assert_ne!(app.view, View::EditSend);
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("Edit and send needs Kludge 7.3.0 (this is 7.2.0)")
        );
    }

    // ───────── 3.30.0: Enter on a request opens it editable ─────────

    /// HTTP on the fake CLI as Kludge `v`, on the level of `GET ping`
    /// (Collections › cfaas-local › its folder), its row selected.
    fn ping_app(v: (u32, u32, u32)) -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        let mut reg = registry();
        let (mut h, f) = fake_http();
        settle(&mut h, &[1], "", |k| k.rows_at(&[1], 0, "").len() > 1);
        h.set_version(v);
        reg.http = Some(h);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![1, 1, 0];
            trail.above = vec![(1, String::new()), (1, String::new()), (0, String::new())];
        }
        app.selected = 0;
        (app, f)
    }

    fn edit_form_of(app: &PluckApp) -> crate::sources::http::edit::EditSend {
        app.registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .expect("the form")
            .clone()
    }

    fn edit_ready(app: &PluckApp) -> bool {
        app.registry
            .http
            .as_ref()
            .and_then(|h| h.edit_form())
            .is_some_and(|f| f.state == EditState::Ready)
    }

    /// The `--edit -` sends the fake took: their patches, oldest first.
    fn edit_patches(f: &crate::sources::kludge::tests::Fake) -> Vec<String> {
        f.inputs
            .lock()
            .unwrap()
            .iter()
            .filter(|(a, _)| a.starts_with(&["http".into(), "send".into()]))
            .filter(|(a, _)| a.windows(2).any(|w| w == ["--edit", "-"]))
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// "i went to collections, opened a request and pressed enter and
    /// then right before ctrl enter" (the user, 2026-11-13): Enter is the
    /// form; Ctrl+Enter with nothing changed sends `{}` once, as Enter then
    /// Ctrl+Enter did; a header changed sends only that change.
    #[test]
    fn enter_on_a_request_opens_it_editable_and_ctrl_enter_sends_only_what_changed() {
        let ctx = egui::Context::default();
        let (mut app, f) = ping_app((7, 3, 0));
        assert!(
            app.footer_text()
                .starts_with("Enter open (edit before sending)   Ctrl+Enter send"),
            "{}",
            app.footer_text()
        );
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.view, View::EditSend);
        assert!(app.detail.is_none(), "the form, not the request as sent");
        frames_until(&mut app, &ctx, edit_ready);
        assert!(edit_ready(&app));
        assert!(
            app.footer_text()
                .starts_with("Ctrl+Enter send   Ctrl+d as sent   Esc back"),
            "{}",
            app.footer_text()
        );
        // Nothing changed: `{}`, once.
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| a.detail.is_some());
        assert_eq!(path(&app), [1, 1, 0], "the run view over the request");
        assert_eq!(
            app.detail_content().unwrap().title,
            "kludge http send GET ping (as saved: nothing changed)"
        );
        assert_eq!(edit_patches(&f), ["{}"]);
        // Again, a header changed: only that change goes.
        app.close_detail();
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, edit_ready);
        let form = app
            .registry
            .http
            .as_mut()
            .and_then(|h| h.edit_form_mut())
            .unwrap();
        assert_eq!(form.headers[0].name, "X-Keep");
        form.headers[0].value = "k2".into();
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| a.detail.is_some());
        assert_eq!(edit_patches(&f), ["{}", r#"{"headers":{"X-Keep":"k2"}}"#]);
        // Nothing was saved to Kludge.
        assert!(
            crate::sources::kludge::tests::calls(&f)
                .iter()
                .all(|c| c.iter().all(|a| a != "--save" && a != "save"))
        );
    }

    /// Ctrl+d in the form: the request as sent (`http show`, masked;
    /// Ctrl+e reveals); Esc (or Left, or Ctrl+d) is the form again with
    /// what was typed; Ctrl+Enter there sends the form.
    #[test]
    fn ctrl_d_shows_the_request_as_sent_and_esc_comes_back_to_the_form_as_typed() {
        let ctx = egui::Context::default();
        let (mut app, f) = ping_app((7, 3, 0));
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, edit_ready);
        let node = edit_form_of(&app).node;
        app.registry
            .http
            .as_mut()
            .and_then(|h| h.edit_form_mut())
            .unwrap()
            .headers[0]
            .value = "typed".into();
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        assert!(app.as_sent() && !app.in_edit());
        assert_eq!(app.view, View::EditSend, "the form is still open under it");
        assert_eq!(app.detail.as_ref().map(|d| d.id), Some(node as u64));
        assert_eq!(app.reading_kind(), Some("edit"), "the form's size");
        frames_until(&mut app, &ctx, |a| {
            a.detail_content()
                .is_some_and(|d| d.body != sources::Body::Loading)
        });
        let d = app.detail_content().unwrap();
        assert_eq!(d.title, "GET ping");
        assert_eq!(app.as_sent_title().as_deref(), Some("As sent: GET ping"));
        assert!(
            matches!(&d.body, sources::Body::Text { text, .. } if text.starts_with("GET cfaas-local")),
            "{:?}",
            d.body
        );
        assert!(
            app.footer_text()
                .starts_with("Esc back to the form   Ctrl+Enter send   Ctrl+e reveal"),
            "{}",
            app.footer_text()
        );
        // Never `--reveal` until Ctrl+e.
        let reveals = |f: &crate::sources::kludge::tests::Fake| {
            crate::sources::kludge::tests::calls(f)
                .iter()
                .filter(|c| c.iter().any(|a| a == "--reveal"))
                .count()
        };
        assert_eq!(reveals(&f), 0);
        frame(&mut app, &ctx, vec![key_event(Key::E, Modifiers::CTRL)]);
        assert!(app.revealed);
        frames_until(&mut app, &ctx, |a| {
            a.detail_content().is_some_and(|d| {
                d.title.ends_with("(revealed)") && d.body != sources::Body::Loading
            })
        });
        assert_eq!(reveals(&f), 1);
        assert_eq!(
            app.as_sent_title().as_deref(),
            Some("As sent: GET ping (revealed)")
        );
        // Esc: the form, as typed, masked again.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.in_edit() && app.detail.is_none() && !app.revealed);
        assert_eq!(edit_form_of(&app).headers[0].value, "typed");
        assert!(app.footer_text().starts_with("Ctrl+Enter send"));
        // Ctrl+d and Left go back too.
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        assert!(app.as_sent());
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        assert!(app.in_edit());
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert!(app.in_edit());
        assert_eq!(edit_form_of(&app).headers[0].value, "typed");
        // Ctrl+Shift+Enter there (the form's old key) is the form, too.
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Enter, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert!(app.in_edit());
        assert!(edit_patches(&f).is_empty(), "nothing sent yet");
        // Ctrl+Enter in the request as sent sends the form, as typed.
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| !a.edit_open());
        assert_eq!(edit_patches(&f), [r#"{"headers":{"X-Keep":"typed"}}"#]);
        assert!(app.detail.is_some(), "its run view");
        assert_eq!(path(&app), [1, 1, 0]);
        // Hiding in the request as sent closes both (nothing typed kept).
        app.close_detail();
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, edit_ready);
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        assert!(app.as_sent());
        app.hide(&ctx);
        assert!(app.detail.is_none());
        assert!(app.registry.http.as_ref().unwrap().edit_form().is_none());
    }

    /// HTTP on the fake CLI as Kludge `version`, a runprovider request
    /// listed, on Providers' level, provider-001's row selected (3.31.0).
    fn providers_app(
        version: &'static str,
    ) -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        let mut reg = registry();
        let (mut h, f) = fake_http();
        *f.version.lock().unwrap() = version;
        f.imported.lock().unwrap().push(serde_json::json!({
            "collection": "providers", "folder": null, "name": "runprovider", "method": "POST",
            "path": "providers/runprovider", "url": "{{BASE}}/runprovider/"
        }));
        settle(&mut h, &[4], "", |k| {
            k.runprovider_path().is_some()
                && k.version_known().is_some()
                && k.rows_at(&[4], 0, "").len() > 1
        });
        reg.http = Some(h);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![4];
            trail.above = vec![(4, String::new())];
        }
        app.selected = 3;
        (app, f)
    }

    fn provider_saves(f: &crate::sources::kludge::tests::Fake) -> usize {
        crate::sources::kludge::tests::calls(f)
            .iter()
            .filter(|c| c.len() >= 3 && c[..3] == ["http", "providers", "save"])
            .count()
    }

    fn provider_line(app: &PluckApp) -> Option<String> {
        edit_form_of(app).provider.and_then(|p| p.line)
    }

    /// "if i load a provider and edit it. it can be saved if i choose to"
    /// (the user, 2026-11-16): Enter opens the form, its title the
    /// provider and where the body came from; Ctrl+s saves the body (over
    /// a saved entry: asked first, Esc keeps it); Ctrl+Enter sends `{}`.
    #[test]
    fn enter_on_a_provider_opens_the_form_and_ctrl_s_saves_its_body() {
        let ctx = egui::Context::default();
        let (mut app, f) = providers_app("kludge 8.4.0");
        assert!(
            app.footer_text()
                .starts_with("Enter open (edit before sending)   Ctrl+Enter send"),
            "{}",
            app.footer_text()
        );
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.view, View::EditSend);
        frames_until(&mut app, &ctx, edit_ready);
        let form = edit_form_of(&app);
        assert_eq!(form.title, "provider-001 · body from the schema");
        assert!(form.body.starts_with("{\n  \"input\""), "{}", form.body);
        assert!(
            app.footer_text()
                .starts_with("Ctrl+Enter send   Ctrl+s save body   Ctrl+d as filled   Esc back"),
            "{}",
            app.footer_text()
        );
        // Ctrl+s: a body from the schema saves at once.
        frame(&mut app, &ctx, vec![key_event(Key::S, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| {
            edit_form_of(a).provider.is_some_and(|p| p.saving.is_none())
        });
        assert_eq!(provider_saves(&f), 1);
        assert_eq!(
            edit_form_of(&app).title,
            "provider-001 · body from the saved entry"
        );
        assert!(app.edit_open(), "the form stays");
        // Again: now over the saved entry, it asks; Esc keeps it and the
        // form stays; Esc again goes back to the row.
        frame(&mut app, &ctx, vec![key_event(Key::S, Modifiers::CTRL)]);
        assert_eq!(
            provider_line(&app).as_deref(),
            Some("Ctrl+s again replaces the saved entry for provider-001 · Esc keeps it")
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.edit_open(), "Esc answers the question; the form stays");
        assert_eq!(provider_saves(&f), 1, "nothing saved");
        frame(&mut app, &ctx, vec![key_event(Key::S, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![key_event(Key::S, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| {
            edit_form_of(a).provider.is_some_and(|p| p.saving.is_none())
        });
        assert_eq!(provider_saves(&f), 2, "the second Ctrl+s replaces it");
        // Ctrl+Enter left alone: `{}` with --provider, never a save.
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        frames_until(&mut app, &ctx, |a| a.detail.is_some());
        assert_eq!(path(&app), [4], "the run view over Providers");
        assert_eq!(edit_patches(&f), ["{}"]);
        assert_eq!(provider_saves(&f), 2);
        app.close_detail();
        key(&mut app, &ctx, Key::Escape);
        assert!(!app.edit_open());
    }

    /// Ctrl+d in a provider's form: the body Kludge would fill (`As
    /// filled:`); Esc comes back with the edits kept. Before Kludge 8.4.0
    /// the footer leaves Ctrl+s out and Ctrl+s says what it needs.
    #[test]
    fn a_providers_ctrl_d_is_the_body_as_filled_and_saving_needs_kludge_8_4() {
        let ctx = egui::Context::default();
        let (mut app, f) = providers_app("kludge 8.3.1");
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, edit_ready);
        assert!(
            app.footer_text()
                .starts_with("Ctrl+Enter send   Ctrl+d as filled   Esc back"),
            "{}",
            app.footer_text()
        );
        frame(&mut app, &ctx, vec![key_event(Key::S, Modifiers::CTRL)]);
        assert_eq!(provider_saves(&f), 0);
        let why = "saving a provider needs Kludge 8.4.0 (this is 8.3.1)";
        assert_eq!(edit_form_of(&app).error, Some((None, why.into())));
        assert_eq!(app.status.as_ref().map(|s| s.0.as_str()), Some(why));
        app.registry
            .http
            .as_mut()
            .and_then(|h| h.edit_form_mut())
            .unwrap()
            .body = "{\"typed\": 1}".into();
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        assert!(app.as_sent());
        frames_until(&mut app, &ctx, |a| {
            a.detail_content()
                .is_some_and(|d| d.body != sources::Body::Loading)
        });
        assert_eq!(
            app.as_sent_title().as_deref(),
            Some("As filled: provider-001 · body from the schema")
        );
        let d = app.detail_content().unwrap();
        assert!(
            matches!(&d.body, sources::Body::Rich { spans, .. }
                if spans.iter().map(|s| s.text.as_str()).collect::<String>()
                    .starts_with("provider provider-001 · body from the schema")),
            "{:?}",
            d.body
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.in_edit());
        assert_eq!(edit_form_of(&app).body, "{\"typed\": 1}");
    }

    /// Before Kludge 7.3.0 (no `--edit`), Enter is the request as sent,
    /// as it was.
    #[test]
    fn before_kludge_7_3_enter_shows_the_request_as_sent() {
        let ctx = egui::Context::default();
        let (mut app, _) = ping_app((7, 2, 0));
        assert!(
            app.footer_text()
                .starts_with("Enter details   Ctrl+Enter send"),
            "{}",
            app.footer_text()
        );
        key(&mut app, &ctx, Key::Enter);
        assert_ne!(app.view, View::EditSend);
        assert!(!app.as_sent());
        assert!(app.detail.is_some(), "the read view");
        frames_until(&mut app, &ctx, |a| {
            a.detail_content()
                .is_some_and(|d| d.body != sources::Body::Loading)
        });
        assert_eq!(app.detail_content().unwrap().title, "GET ping");
    }

    // ───────── 3.11.1: the searches, typed ─────────

    /// The test panel with Kludge on a fake CLI, and the fake.
    fn kludge_app() -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        let mut reg = registry();
        let (k, f) = fake();
        reg.kludge = Some(k);
        (PluckApp::for_test(reg), f)
    }

    /// Whole frames until `done` (3 s at most).
    fn frames_until(app: &mut PluckApp, ctx: &egui::Context, done: impl Fn(&PluckApp) -> bool) {
        let t = Instant::now();
        while !done(app) && t.elapsed() < Duration::from_secs(3) {
            frame(app, ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn settled(app: &PluckApp) -> bool {
        !texts(app)
            .iter()
            .any(|t| t.contains("loading…") || t.contains("searching"))
    }

    /// From Kludge's top, as the keys go: for each of `path`, Down to
    /// that row and Enter, each level loaded first.
    fn open_level(app: &mut PluckApp, ctx: &egui::Context, to: &[usize]) {
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        frame(app, ctx, vec![]);
        for &i in to {
            frames_until(app, ctx, settled);
            for _ in 0..i {
                frame(app, ctx, vec![key_event(Key::ArrowDown, Modifiers::NONE)]);
            }
            frame(app, ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        }
        frames_until(app, ctx, settled);
        assert_eq!(path(app), to);
    }

    /// Type `t` into the search field (egui's text event), then frames
    /// until the level has answered.
    fn type_in(app: &mut PluckApp, ctx: &egui::Context, t: &str) {
        frame(app, ctx, vec![egui::Event::Text(t.into())]);
        assert_eq!(app.query, t, "the field has it");
        frames_until(app, ctx, |a| settled(a) && !texts(a).is_empty());
    }

    fn ran(f: &crate::sources::kludge::tests::Fake, verb: &[&str], q: &str) -> bool {
        f.calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.len() > 2 && c[..verb.len()] == *verb && c[verb.len()] == q)
    }

    #[test]
    fn typing_into_each_search_level_runs_its_verb_and_lists_the_hits() {
        let ctx = egui::Context::default();
        for (path, verb, q, want, prompt) in [
            (
                vec![2, 0],
                &["notes", "search"][..],
                "codelldb",
                "# Rust — codelldb",
                "(type to search notes (their text))",
            ),
            (
                vec![2, 1],
                &["notes", "search"][..],
                "debugger",
                "repo: python",
                "(type to search notes (by meaning))",
            ),
            (
                vec![0, 0],
                &["kg", "search"][..],
                "fibonacci",
                "main",
                "(type to search code)",
            ),
            (
                vec![0, 1],
                &["kg", "symbol"][..],
                "mai",
                "main",
                "(type to search code (a symbol name))",
            ),
            (
                vec![1],
                &["kg", "search"][..],
                "fibonacci",
                "main",
                "(type a question: notes and code as you type, Enter on Ask: for an answer)",
            ),
        ] {
            let (mut app, f) = kludge_app();
            open_level(&mut app, &ctx, &path);
            assert_eq!(texts(&app), [prompt], "{path:?} with nothing typed");
            type_in(&mut app, &ctx, q);
            assert!(ran(&f, verb, q), "{path:?}: {verb:?} {q}");
            assert!(
                texts(&app).contains(&want.to_string()),
                "{path:?}: {:?}",
                texts(&app)
            );
        }
    }

    #[test]
    fn the_kg_verbs_run_on_enter_with_the_typed_text_and_show_their_output() {
        let ctx = egui::Context::default();
        for (i, verb) in ["show", "why", "neighbourhood", "links"].iter().enumerate() {
            let (mut app, f) = kludge_app();
            open_level(&mut app, &ctx, &[0, 2 + i]);
            type_in(&mut app, &ctx, "python:main.py#main");
            assert_eq!(
                texts(&app),
                [format!("kludge kg {verb} python:main.py#main")]
            );
            assert!(!ran(&f, &["kg", verb], "python:main.py#main"), "not yet");
            frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            frames_until(&mut app, &ctx, |a| {
                a.detail_content()
                    .is_some_and(|d| d.body != sources::Body::Loading)
            });
            assert!(ran(&f, &["kg", verb], "python:main.py#main"));
            let (text, _) = app.detail_content().unwrap().body.copy_text().unwrap();
            assert_eq!(
                text,
                format!("fake kg {verb} of python:main.py#main\n\npython/main.py:20-28\n"),
                "its stdout, then its stderr"
            );
        }
    }

    #[test]
    fn typing_at_kludges_top_or_the_root_asks_kludge() {
        let ctx = egui::Context::default();
        // The top: the menu rows it matches, then what Ask finds.
        let (mut app, f) = kludge_app();
        open_level(&mut app, &ctx, &[]);
        type_in(&mut app, &ctx, "fibonacci");
        assert!(ran(&f, &["kg", "search"], "fibonacci"));
        assert!(ran(&f, &["notes", "search"], "fibonacci"));
        let t = texts(&app);
        assert!(t.contains(&"main".to_string()), "{t:?}");
        assert!(t.contains(&"repo: python".to_string()), "{t:?}");
        // The root: a row that opens Code › Ask on the same text.
        let (mut app, f) = kludge_app();
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("fibonacci".into())]);
        let at = texts(&app)
            .iter()
            .position(|t| t == "Ask")
            .expect("the Ask row");
        assert!(
            !ran(&f, &["kg", "search"], "fibonacci"),
            "nothing runs at the root"
        );
        app.selected = at;
        app.search_from = None;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.open_source(), Some(SourceId::Kludge));
        assert_eq!(path(&app), Vec::<usize>::new(), "Kludge opened at Ask");
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Search Ask"
        );
        assert_eq!(app.query, "fibonacci");
        frames_until(&mut app, &ctx, |a| settled(a) && texts(a).len() > 1);
        assert!(ran(&f, &["kg", "search"], "fibonacci"));
        let t = texts(&app);
        assert_eq!(t[..2], ["Ask: fibonacci", "main"], "{t:?}");
        assert!(!ran(&f, &["ask", "-"], "--json"), "no ask before Enter");
        // Enter on the Ask row: `kludge ask` in its run view.
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| {
            a.detail_content().is_some_and(|d| {
                matches!(
                    d.body,
                    sources::Body::Rich {
                        run: Some(sources::RunState::Done(_)),
                        ..
                    }
                )
            })
        });
        assert_eq!(app.detail_content().unwrap().title, "Ask: fibonacci");
        assert_eq!(app.reading_kind(), Some("ask"));
        assert!(!app.expanded(), "an answer opens compact (3.25.3)");
        assert!(ran(&f, &["ask", "-"], "--json"));
        // Esc: back to the list, the sources under the Ask row.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_none());
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app)[1], "Ping endpoint");
        // Esc: the Code group, Ask highlighted (3.22.0).
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_eq!(
            app.view,
            View::Group {
                id: GroupId::Code,
                from_root: true
            }
        );
        assert_eq!(texts(&app)[app.selected], "Ask");
    }

    /// The searches against the installed Kludge on a scratch store, typed
    /// into the panel frame by frame (no window): each level, the top's
    /// search, the root's row. A scratch `HOME` and `KLUDGE_DB_PATH` only
    /// (fake notes, a scratch repo indexed there; DEVELOPER.md). Prints
    /// row texts and tags of that fake data and the time to the first
    /// answer.
    #[test]
    #[ignore]
    fn kludge_live_scratch_searches() {
        let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
        let home = std::env::var("HOME").unwrap();
        assert!(
            db.starts_with(&home)
                && std::path::Path::new(&home).parent() != Some(std::path::Path::new("/Users")),
            "a scratch HOME and store only"
        );
        let q = std::env::var("PLUCK_LIVE_QUERY").unwrap_or_else(|_| "fibonacci".into());
        let bin = crate::sources::kludge::detect().expect("kludge installed");
        let ctx = egui::Context::default();
        let app_on = || {
            let mut reg = registry();
            reg.kludge = Some(sources::KludgeSource::new(bin.clone()));
            PluckApp::for_test(reg)
        };
        let show = |what: &str, app: &PluckApp, t: Instant| {
            let rows = app.rows();
            eprintln!("{what} ({} ms):", t.elapsed().as_millis());
            for r in rows.iter().take(12) {
                if let Row::Node {
                    text,
                    hint,
                    tag,
                    dim,
                    ..
                } = r
                {
                    if *dim {
                        eprintln!("    ({hint})");
                    } else {
                        eprintln!("    {text}   [{tag}]");
                    }
                }
            }
        };
        for (path, typed) in [
            (vec![2, 0], q.as_str()),
            (vec![2, 1], q.as_str()),
            (vec![0, 0], q.as_str()),
            (vec![0, 1], "fib"),
            (vec![1], q.as_str()),
            (vec![2, 1], "zzzz"),
        ] {
            let mut app = app_on();
            open_level(&mut app, &ctx, &path);
            let t = Instant::now();
            type_in(&mut app, &ctx, typed);
            let crumbs = app.registry.kludge.as_ref().unwrap().crumbs(&path);
            show(
                &format!("{} for {typed:?}", crumbs[1..].join(" › ")),
                &app,
                t,
            );
        }
        // The kg verbs, on Enter.
        for i in 2..6 {
            let mut app = app_on();
            open_level(&mut app, &ctx, &[0, i]);
            type_in(&mut app, &ctx, "fibonacci");
            let t = Instant::now();
            frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            frames_until(&mut app, &ctx, |a| {
                a.detail_content()
                    .is_some_and(|d| d.body != sources::Body::Loading)
            });
            let d = app.detail_content().unwrap();
            let (text, _) = d.body.copy_text().unwrap_or_default();
            eprintln!(
                "{} ({} ms): {} lines, first {:?}",
                d.title,
                t.elapsed().as_millis(),
                text.lines().count(),
                text.lines().next().unwrap_or("")
            );
        }
        // Typed at the top, and the root's row.
        let mut app = app_on();
        open_level(&mut app, &ctx, &[]);
        let t = Instant::now();
        type_in(&mut app, &ctx, &q);
        show("the top", &app, t);
        let mut app = app_on();
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text(q.clone())]);
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Ask Kludge")
            .expect("the root's row");
        app.search_from = None;
        let t = Instant::now();
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| settled(a) && texts(a).len() > 1);
        show(&format!("the root's row, then {:?}", path(&app)), &app, t);
    }

    // ───────── 3.9.0 ─────────

    // ───────── 3.11.0: the Import curl form ─────────

    const CURL: &str = "curl -X POST https://api.example.test/v1/orders?page=2 \
        -H 'Authorization: Bearer fake-token-5678' -d '{\"item\":\"x\"}'";

    /// The test panel with a clipboard holding a curl command, and Kludge
    /// on a fake CLI (`old`: 6.3.1's `http import`).
    fn form_app(old: bool) -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        let mut reg = registry();
        reg.clipboard = ClipboardSource::new(Snapshot {
            items: vec![
                text_item(1, &format!("$ {CURL}")),
                text_item(2, "Hello world"),
            ],
            secrets: Vec::new(),
        });
        let (mut k, f) = fake_http();
        f.old_import.store(old, Ordering::Relaxed);
        k.set_clipboard_curl(newest_curl(&reg.clipboard.snap.items));
        reg.http = Some(k);
        (PluckApp::for_test(reg), f)
    }

    fn form(app: &PluckApp) -> &form::ImportForm {
        app.registry
            .http
            .as_ref()
            .unwrap()
            .form()
            .expect("the form")
    }

    /// Drive the form until `done` (2 s at most).
    fn settle_form(app: &mut PluckApp, ctx: &egui::Context, done: impl Fn(&PluckApp) -> bool) {
        let t = Instant::now();
        while !done(app) && t.elapsed() < Duration::from_secs(2) {
            app.drive_form(ctx);
            app.drive_trees(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn known(app: &PluckApp) -> bool {
        let k = app.registry.http.as_ref().unwrap();
        k.import_support() != Some(form::Support::Asking)
            && k.collections().is_some()
            && k.form()
                .is_some_and(|f| !matches!(f.preview, form::Preview::Waiting))
    }

    /// One frame's keys, as egui gets them: several events at once.
    fn events(app: &mut PluckApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        ctx.begin_pass(egui::RawInput {
            events,
            ..Default::default()
        });
        app.handle_keys(ctx, &[]);
        ctx.end_pass().textures_delta.clear();
    }

    fn key_event(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn the_import_curl_row_opens_the_form_and_esc_comes_back() {
        let ctx = egui::Context::default();
        let (mut app, _) = form_app(false);
        app.enter_view(View::open(SourceId::Http, 0, true));
        settle_app(&mut app, &ctx, |a| texts(a).len() > 1);
        app.selected = 6;
        assert_eq!(texts(&app)[6], "Import curl");
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.view, View::ImportCurl);
        assert_eq!(
            form(&app).curl,
            CURL,
            "the clipboard's curl, its prompt gone"
        );
        assert_eq!(app.wanted_rows(0), FORM_ROWS);
        settle_form(&mut app, &ctx, known);
        assert_eq!(app.form_fields(), Field::REQUEST);
        assert_eq!(form(&app).name, "POST /v1/login");
        let footer = app.footer_text();
        assert_eq!(
            footer,
            "Tab next field   Enter newline   Shift+Tab back   Ctrl+Enter import   Esc cancel"
        );
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), Vec::<usize>::new(), "back at HTTP's top");
        assert_eq!(app.selected, 6, "on Import curl");
        assert!(app.registry.http.as_ref().unwrap().form().is_none());
        // Opened on a hidden panel (`pluck import-curl`): Esc hides.
        app.visible = false;
        app.handle_event(&ctx, Event::ImportCurl);
        assert!(app.visible && app.in_form());
        key(&mut app, &ctx, Key::Escape);
        assert!(!app.visible);
        // Hiding drops the command typed in it.
        app.handle_event(&ctx, Event::ImportCurl);
        app.hide(&ctx);
        assert!(app.registry.http.as_ref().unwrap().form().is_none());
    }

    /// HTTP on Kludge 8.1.0 (its spec), the `flows` collection listed.
    fn flows_app() -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        let (mut app, f) = form_app(false);
        *f.version.lock().unwrap() = "kludge 8.1.0";
        crate::sources::kludge::tests::flows_collection(&f);
        app.visible = true;
        (app, f)
    }

    #[test]
    fn in_a_collection_with_flows_enter_lists_them_and_enter_or_shift_enter_edits_one() {
        let ctx = egui::Context::default();
        let (mut app, f) = flows_app();
        app.enter_view(View::open(SourceId::Http, 0, true));
        settle_app(&mut app, &ctx, |a| {
            a.registry.http.as_ref().unwrap().version_known() == Some((8, 1, 0))
        });
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![1, 3];
        }
        settle_app(&mut app, &ctx, |a| {
            a.rows()
                .iter()
                .any(|r| matches!(r, Row::Node { tag, .. } if tag == "flows"))
        });
        assert_eq!(
            texts(&app),
            ["POST executeFlow", "GET previewFlow", "GET listFlows"]
        );
        app.selected = 0;
        assert!(app.footer_text().contains("Enter its flows"));
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [1, 3, 0]);
        settle_app(&mut app, &ctx, |a| texts(a).len() == 3);
        assert_eq!(texts(&app), ["As saved", "nightly-sync", "5678"]);
        // Shift+Enter on a flow: Edit and send, filled from it.
        app.selected = 1;
        press(&mut app, &ctx, Key::Enter, Modifiers::SHIFT);
        assert_eq!(app.view, View::EditSend);
        settle_app(&mut app, &ctx, |a| {
            a.registry
                .http
                .as_ref()
                .and_then(|k| k.edit_form())
                .is_some_and(|f| f.state != crate::sources::http::edit::EditState::Loading)
        });
        assert!(
            crate::sources::kludge::tests::calls(&f).iter().any(|c| c
                .contains(&"--entry".to_string())
                && c.get(1).is_some_and(|v| v == "show"))
        );
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), [1, 3, 0], "back on the flows");
        // Enter on a flow (3.30.0): the same form, filled from it.
        assert!(
            app.footer_text()
                .starts_with("Enter open (edit before sending)   Ctrl+Enter send with it"),
            "{}",
            app.footer_text()
        );
        let shows = |f: &crate::sources::kludge::tests::Fake| {
            crate::sources::kludge::tests::calls(f)
                .iter()
                .filter(|c| c.starts_with(&["http".into(), "show".into()]))
                .cloned()
                .collect::<Vec<_>>()
        };
        let before = shows(&f).len();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.view, View::EditSend);
        frames_until(&mut app, &ctx, edit_ready);
        assert_eq!(
            edit_form_of(&app).title,
            "flows/executeFlow · flow nightly-sync"
        );
        assert_eq!(
            shows(&f)[before..],
            [vec![
                "http".to_string(),
                "show".into(),
                "flows/executeFlow".into(),
                "--entry".into(),
                "nightly-sync".into(),
                "--json".into()
            ]]
        );
        // Ctrl+d: the request as the flow sends it (`--entry`, masked).
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        assert!(app.as_sent());
        assert_eq!(
            app.as_sent_title().as_deref(),
            Some("As sent: flows/executeFlow · flow nightly-sync")
        );
        frames_until(&mut app, &ctx, |a| {
            a.detail_content()
                .is_some_and(|d| d.body != sources::Body::Loading)
        });
        assert!(
            matches!(
                &app.detail_content().unwrap().body,
                sources::Body::Text { text, .. } if text.starts_with("GET flows/executeFlow with nightly-sync")
            ),
            "{:?}",
            app.detail_content().unwrap().body
        );
        assert!(
            shows(&f)
                .last()
                .unwrap()
                .ends_with(&["--entry".to_string(), "nightly-sync".into()])
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.in_edit());
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_eq!(path(&app), [1, 3, 0], "back on the flows");
        // Enter on `As saved`: the request's own form.
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.view, View::EditSend);
        frames_until(&mut app, &ctx, edit_ready);
        assert_eq!(edit_form_of(&app).title, "POST executeFlow");
        key(&mut app, &ctx, Key::Escape);
        assert!(
            crate::sources::kludge::tests::calls(&f)
                .iter()
                .all(|c| !c.starts_with(&["http".into(), "send".into()])),
            "nothing sent by Enter"
        );
        // Ctrl+Enter on a flow (3.30.0): its send at once, in a run view.
        app.selected = 1;
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        assert_ne!(app.view, View::EditSend);
        assert!(app.detail.is_some(), "the send's run view");
        let sent = |f: &crate::sources::kludge::tests::Fake| {
            crate::sources::kludge::tests::calls(f).iter().any(|c| {
                c.starts_with(&["http".to_string(), "send".to_string()])
                    && c.windows(2).any(|w| w == ["--entry", "nightly-sync"])
            })
        };
        let t = Instant::now();
        while !sent(&f) && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(sent(&f));
    }

    #[test]
    fn a_curl_that_becomes_a_flow_says_added_flow_to_its_request() {
        let ctx = egui::Context::default();
        let (mut app, _) = flows_app();
        app.enter_view(View::open(SourceId::Http, 0, true));
        settle_app(&mut app, &ctx, |a| {
            a.registry.http.as_ref().unwrap().version_known() == Some((8, 1, 0))
        });
        app.cfg.http_import_collection = "flows".into();
        app.open_import_form(
            &ctx,
            Some("curl -X POST https://flows.example.test/executeFlow/77 -d '{}'".into()),
        );
        settle_form(&mut app, &ctx, |a| known(a) && form(a).is_flow());
        assert_eq!(app.form_fields(), Field::FLOW);
        let f = app.registry.http.as_mut().unwrap().form_mut().unwrap();
        f.flow = "nightly".into();
        f.edited(Field::Flow);
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        settle_form(&mut app, &ctx, |a| !a.in_form());
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("added flow nightly to executeFlow")
        );
    }

    /// 3.37.0 (Kludge 8.9.0): a curl that becomes a flow lands on it in
    /// HTTP › Flows, highlighted; not on the request.
    #[test]
    fn with_kludge_8_9_an_imported_flow_lands_on_it_in_flows() {
        let ctx = egui::Context::default();
        let (mut app, f) = flows_app();
        *f.version.lock().unwrap() = "kludge 8.9.0";
        app.enter_view(View::open(SourceId::Http, 0, true));
        settle_app(&mut app, &ctx, |a| {
            a.registry.http.as_ref().unwrap().version_known() == Some((8, 9, 0))
        });
        app.cfg.http_import_collection = "flows".into();
        app.open_import_form(
            &ctx,
            Some("curl -X POST https://flows.example.test/executeFlow/1234 -d '{}'".into()),
        );
        settle_form(&mut app, &ctx, |a| known(a) && form(a).is_flow());
        let f = app.registry.http.as_mut().unwrap().form_mut().unwrap();
        f.flow = "nightly-sync".into();
        f.edited(Field::Flow);
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        settle_form(&mut app, &ctx, |a| !a.in_form());
        let flows = app.registry.http.as_ref().unwrap().flows_index().unwrap();
        settle_app(&mut app, &ctx, |a| {
            path(a) == [flows] && texts(a).iter().any(|t| t.starts_with("nightly-sync"))
        });
        assert_eq!(path(&app), [flows]);
        assert_eq!(
            texts(&app)[app.selected],
            "nightly-sync · flows · 1234",
            "{:?}",
            texts(&app)
        );
        assert!(
            app.status
                .as_ref()
                .is_some_and(|s| s.0.starts_with("added flow nightly-sync")),
            "{:?}",
            app.status
        );
    }

    #[test]
    fn tab_and_enter_move_between_fields_keeping_what_was_typed_before() {
        let ctx = egui::Context::default();
        let (mut app, _) = form_app(false);
        app.open_import_form(&ctx, None);
        settle_form(&mut app, &ctx, known);
        app.form_ui.field = Field::Collection;
        // Typed, then Tab, in one frame: the text stays in Collection.
        events(
            &mut app,
            &ctx,
            vec![
                egui::Event::Text("Ord".into()),
                key_event(Key::Tab, Modifiers::NONE),
                egui::Event::Text("v1".into()),
            ],
        );
        assert_eq!(form(&app).collection, "Ord");
        assert_eq!(app.form_ui.field, Field::Folder);
        // Shift+Tab back; Down and Tab pick a suggestion.
        events(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::SHIFT)]);
        assert_eq!(app.form_ui.field, Field::Collection);
        app.registry
            .http
            .as_mut()
            .unwrap()
            .form_mut()
            .unwrap()
            .collection = "local".into();
        assert!(
            app.footer_text()
                .starts_with("Up Down suggestions   Tab pick")
        );
        key(&mut app, &ctx, Key::ArrowDown);
        assert_eq!(app.form_ui.pick, Some(0));
        events(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::NONE)]);
        assert_eq!(form(&app).collection, "cfaas-local (no AWS)");
        assert_eq!(app.form_ui.field, Field::Folder);
        // Enter: the next field; in the last one it stays.
        events(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.form_ui.field, Field::Name);
        events(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.form_ui.field, Field::Name);
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("Ctrl+Enter imports")
        );
        // Tab from the last field goes round to the command.
        events(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::NONE)]);
        assert_eq!(app.form_ui.field, Field::Curl);
        // Enter in the command is a newline (not consumed here).
        events(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.form_ui.field, Field::Curl);
        // Esc first drops a highlighted suggestion, then the form.
        app.form_ui.field = Field::Collection;
        app.form_ui.pick = Some(0);
        key(&mut app, &ctx, Key::Escape);
        assert!(app.in_form() && app.form_ui.pick.is_none());
    }

    #[test]
    fn ctrl_enter_imports_and_the_panel_opens_at_the_new_request() {
        let ctx = egui::Context::default();
        let (mut app, f) = form_app(false);
        app.enter_view(View::open(SourceId::Clipboard, 0, false));
        assert!(app.footer_text().contains("Ctrl+i import into HTTP"));
        app.selected = 1;
        assert!(!app.footer_text().contains("Ctrl+i"), "not on other text");
        press(&mut app, &ctx, Key::I, Modifiers::CTRL);
        assert!(!app.in_form());
        app.selected = 0;
        press(&mut app, &ctx, Key::I, Modifiers::CTRL);
        assert!(app.in_form(), "Ctrl+i opens the form on that item");
        settle_form(&mut app, &ctx, known);
        // No collection yet: said under it, focus goes there.
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        assert_eq!(app.form_ui.focus, Some(Field::Collection));
        assert!(
            form(&app)
                .refusal(sources::kludge::About::Collection)
                .is_some()
        );
        let fm = app.registry.http.as_mut().unwrap().form_mut().unwrap();
        fm.collection = "Orders".into();
        fm.folder = "v1".into();
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        settle_form(&mut app, &ctx, |a| !a.in_form());
        settle_app(&mut app, &ctx, |a| path(a).len() == 3);
        assert_eq!(app.open_source(), Some(SourceId::Http));
        // (The first crumb names the profile once `profile list` is back.)
        let crumbs = app.registry.http.as_ref().unwrap().crumbs(&path(&app));
        assert_eq!(crumbs[1..], ["Collections", "Orders", "v1"]);
        assert_eq!(texts(&app)[app.selected], "POST /v1/login");
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("added POST /v1/login to Orders")
        );
        assert_eq!(
            app.cfg.http_import_collection, "Orders",
            "offered next time"
        );
        // Esc goes up the levels it opened.
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app).len(), 2);
        // The command went on stdin only.
        let (args, input) = f.inputs.lock().unwrap().last().unwrap().clone();
        assert_eq!(args[..5], ["http", "import", "--curl", "-", "--collection"]);
        assert_eq!(input, CURL);
        // The next form starts with the collection used.
        app.open_import_form(&ctx, None);
        assert_eq!(form(&app).collection, "Orders");
    }

    #[test]
    fn with_an_older_kludge_the_form_has_the_command_alone_and_imports_into_curl() {
        let ctx = egui::Context::default();
        let (mut app, _) = form_app(true);
        app.open_import_form(&ctx, Some("curl http://127.0.0.1:8080/ping".into()));
        settle_form(&mut app, &ctx, known);
        assert_eq!(app.form_fields(), [Field::Curl]);
        assert_eq!(
            app.footer_text(),
            "Enter newline   Ctrl+Enter import   Esc cancel"
        );
        // Tab goes nowhere (and inserts nothing).
        events(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::NONE)]);
        assert_eq!(app.form_ui.field, Field::Curl);
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        settle_form(&mut app, &ctx, |a| !a.in_form());
        settle_app(&mut app, &ctx, |a| path(a).len() == 2);
        assert_eq!(texts(&app)[app.selected], "GET /ping");
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("added GET /ping to curl")
        );
        assert_eq!(app.cfg.http_import_collection, "", "Kludge chose curl");
    }

    #[test]
    fn a_profile_value_is_typed_in_the_field_and_never_outlives_esc_or_hide() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (k, f) = fake();
        reg.kludge = Some(k);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        settle_app(&mut app, &ctx, |a| {
            a.registry
                .kludge
                .as_ref()
                .unwrap()
                .rows_at(&[4, 4, 0], 0, "")
                .len()
                > 1
        });
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![4, 4, 0];
        }
        settle_app(&mut app, &ctx, |a| texts(a).len() > 2);
        let i = texts(&app).iter().position(|t| t == "local env").unwrap();
        let http = vec![4, 4, 0, i, 0];
        if let View::In { trail, .. } = &mut app.view {
            trail.path = http.clone();
        }
        settle_app(&mut app, &ctx, |a| texts(a) == ["baseUrl", "API_TOKEN"]);
        app.selected = 1;
        assert!(app.footer_text().contains("Ctrl+Backspace delete"));
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| a.mode == Mode::KeyValue);
        assert_eq!(app.query, "fake-api-token-0000-abcd");
        let footer = app.footer_text();
        assert!(
            footer.contains("Ctrl+s secret: on") && footer.contains("Ctrl+e show"),
            "{footer}"
        );
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Value of API_TOKEN (local HTTP), then Enter"
        );
        press(&mut app, &ctx, Key::E, Modifiers::CTRL);
        assert!(app.value_shown);
        press(&mut app, &ctx, Key::S, Modifiers::CTRL);
        assert!(app.footer_text().contains("Ctrl+s secret: off"));
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(app.mode, Mode::Search);
        assert!(app.query.is_empty() && !app.value_shown);
        assert!(app.registry.kludge.as_ref().unwrap().editing().is_none());
        // Hiding clears it too.
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| a.mode == Mode::KeyValue);
        app.hide(&ctx);
        assert_eq!(app.mode, Mode::Search);
        assert!(app.query.is_empty());
        // Ctrl+n in Env: a name, checked, then a value, saved over stdin.
        app.visible = true;
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![4, 4, 0, i, 1];
        }
        settle_app(&mut app, &ctx, |a| texts(a).len() == 3);
        press(&mut app, &ctx, Key::N, Modifiers::CTRL);
        assert_eq!(app.mode, Mode::KeyName);
        assert_eq!(app.footer_text(), "Enter next: its value   Esc cancel");
        app.query = "BAD-1".into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::KeyName, "a bad name is refused");
        app.query = "NEW_KEY".into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::KeyValue);
        assert!(app.query.is_empty());
        app.query = "fake-v".into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::Search);
        assert!(app.query.is_empty(), "the value leaves the field");
        let t = Instant::now();
        while f.inputs.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (args, input) = f.inputs.lock().unwrap()[0].clone();
        assert_eq!(input, "fake-v");
        assert_eq!(args[..5], ["profile", "set", "local", "NEW_KEY", "--env"]);
    }

    /// 3.16.0: with Ply 2.7.0 Enter on a launch runs it in Ply (3.22.1:
    /// and the panel hides once it is running there). 3.49.0: without
    /// asking where: its tab of session `issei`.
    #[test]
    fn an_issei_launch_runs_in_its_tab_of_session_issei_on_one_enter() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (mut i, f) = crate::sources::issei::tests::fake();
        let ply = Arc::new(crate::ply::tests::FakePly::new(
            "ply 2.7.0\n",
            crate::ply::tests::LS,
        ));
        i.ply = Some(ply.clone());
        i.set_places(&std::collections::BTreeMap::from([(
            "issei:demo-shop".to_string(),
            "ply:demo".to_string(),
        )]));
        reg.issei = Some(i);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Issei, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![2];
        }
        settle_app(&mut app, &ctx, |a| texts(a).len() == 7);
        app.selected = 2;
        assert_eq!(texts(&app)[2], "demo-shop");
        assert!(
            app.footer_text()
                .starts_with("Enter run   Shift+Enter debug   Ctrl+t test   Left/Right env")
        );
        // 3.49.0: no "where should this run?": Enter goes to its tab of
        // session `issei`, `run - demo-shop`, made since none is there.
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [2], "no picker");
        assert!(app.detail.is_none());
        settle_app(&mut app, &ctx, |a| {
            a.status
                .as_ref()
                .is_some_and(|s| s.0.contains("running in Ply"))
        });
        let run = ply
            .calls()
            .into_iter()
            .find(|c| c[0] == "run")
            .expect("ply run");
        assert_eq!(run[..4], ["run", "issei", "--new", "--tab"]);
        let title = run.iter().position(|a| a == "--title").unwrap();
        assert_eq!(run[title + 1], "run - demo-shop");
        assert!(run.contains(&"--keep".to_string()));
        assert!(!f.calls.lock().unwrap().iter().any(|c| c[0] == "launch"));
        // 3.22.1: Ply raised its window, so the panel hid (losing the
        // focus to it no longer does).
        assert!(!app.visible, "hidden once Ply has it");
    }

    /// 3.24.0: a Run row's keys in the panel. Left and Right change its
    /// env (not back up a level), Shift+Enter says debug comes next and
    /// runs nothing, Ctrl+t tests, and on prod Enter asks again and Esc
    /// cancels (the level stays, nothing runs).
    #[test]
    fn issei_run_rows_take_left_right_shift_enter_ctrl_t_and_esc() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (i, f) = crate::sources::issei::tests::fake();
        reg.issei = Some(i);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Issei, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![2];
        }
        settle_app(&mut app, &ctx, |a| texts(a).len() == 7);
        app.selected = 2;
        let tag = |a: &PluckApp| match a.rows().get(2) {
            Some(Row::Node { tag, .. }) => tag.clone(),
            _ => String::new(),
        };
        assert_eq!(tag(&app), "local");
        key(&mut app, &ctx, Key::ArrowRight);
        assert_eq!(tag(&app), "dev");
        key(&mut app, &ctx, Key::ArrowLeft);
        key(&mut app, &ctx, Key::ArrowLeft);
        assert_eq!(tag(&app), "prod");
        assert_eq!(path(&app), [2], "Left changed the env, not the level");
        let launches = |f: &crate::sources::issei::tests::Fake| {
            f.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c[0] == "launch")
                .count()
        };
        // Shift+Enter with Issei 1.5.0 (no Kludge, no Ply): it says what
        // needs updating and runs nothing.
        press(&mut app, &ctx, Key::Enter, Modifiers::SHIFT);
        settle_app(&mut app, &ctx, |a| {
            a.status
                .as_ref()
                .is_some_and(|s| s.0.starts_with("Debug needs Issei 3.0.0"))
        });
        assert!(app.detail.is_none());
        assert_eq!(launches(&f), 0);
        // Prod: Enter asks again; Esc cancels and stays.
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| {
            a.status
                .as_ref()
                .is_some_and(|s| s.0 == crate::sources::issei::PROD_AGAIN)
        });
        assert!(app.detail.is_none());
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), [2], "Esc cancelled the prod launch only");
        assert!(app.visible);
        settle_app(&mut app, &ctx, |a| {
            a.status.as_ref().is_some_and(|s| s.0.contains("cancelled"))
        });
        assert_eq!(launches(&f), 0);
        // Ctrl+t on local: the test launch, in its run view.
        key(&mut app, &ctx, Key::ArrowRight);
        assert_eq!(tag(&app), "local");
        press(&mut app, &ctx, Key::T, Modifiers::CTRL);
        assert!(app.detail.is_some(), "the test's run view");
        let t = Instant::now();
        while launches(&f) == 0 && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(f.calls.lock().unwrap().iter().any(|c| c
            == &[
                "launch",
                "demo-shop",
                "--env",
                "local",
                "--mode",
                "test",
                "--force",
                "--json"
            ]));
        press(&mut app, &ctx, Key::K, Modifiers::CTRL);
        settle_app(&mut app, &ctx, |a| {
            a.status.as_ref().is_some_and(|s| s.0.contains("torn down"))
        });
    }

    /// 3.25.0: Shift+Enter on a project with several apps opens the debug
    /// chooser; Space flips an app (never typed into the search field);
    /// Enter opens the debug tab in Ply and leaves the chooser.
    #[test]
    fn shift_enter_opens_the_debug_chooser_and_space_flips_an_app() {
        use crate::sources::issei::tests::{PLY_LS_PUB, debug_source, ply_runs};
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (i, _f, p) = debug_source(
            "issei 3.0.0\n",
            "kludge 8.0.0",
            "ply 3.5.0\n",
            PLY_LS_PUB,
            "panel",
        );
        let dir = i.events_dir.clone().unwrap();
        reg.issei = Some(i);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.enter_view(View::open(SourceId::Issei, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![2];
        }
        settle_app(&mut app, &ctx, |a| texts(a).len() == 7);
        app.selected = texts(&app).iter().position(|t| t == "demo-shop").unwrap();
        press(&mut app, &ctx, Key::Enter, Modifiers::SHIFT);
        assert_eq!(path(&app), [2, crate::sources::issei::CHOOSE]);
        assert_eq!(texts(&app), ["api", "web", "worker", "cli"]);
        assert!(
            app.footer_text()
                .starts_with("Enter start   Space debug or run")
        );
        app.selected = 1;
        frame(
            &mut app,
            &ctx,
            vec![
                key_event(Key::Space, Modifiers::NONE),
                egui::Event::Text(" ".into()),
            ],
        );
        assert_eq!(app.query, "", "Space is not typed");
        assert_eq!(app.status.as_ref().map(|s| s.0.as_str()), Some("web: run"));
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [2], "out of the chooser");
        let t = Instant::now();
        while !ply_runs(&p).iter().any(|c| c.contains(&"--events".into())) {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        let tab = ply_runs(&p)
            .into_iter()
            .find(|c| c.contains(&"--events".into()))
            .unwrap();
        assert!(tab.windows(2).any(|w| w == ["--debug-apps", "api"]));
        let at = tab.iter().position(|a| a == "--events").unwrap();
        std::fs::write(&tab[at + 1], "{\"type\":\"down\"}\n").unwrap();
        let t = Instant::now();
        while std::path::Path::new(&tab[at + 1]).exists() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 3.33.0: Issei 3.1.0 at Run › Stories, its `story find @me` held
    /// (a slow Jira): the stored rows show, and the highlight stays on
    /// Help when your Jira issues join above it.
    fn stories_app(
        mine: Option<(i32, &'static str)>,
        hold: bool,
    ) -> (PluckApp, Arc<crate::sources::issei::tests::Fake>) {
        let mut reg = registry();
        let (i, f) = crate::sources::issei::tests::fake_with(false, "issei 3.1.0\n");
        *f.mine.lock().unwrap() = mine;
        f.hold.store(hold, Ordering::Relaxed);
        reg.issei = Some(i);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Issei, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![3];
        }
        (app, f)
    }

    #[test]
    fn stories_keeps_the_highlighted_row_when_your_jira_issues_join() {
        let ctx = egui::Context::default();
        let (mut app, f) = stories_app(None, true);
        settle_app(&mut app, &ctx, |a| texts(a).len() == 2);
        assert_eq!(texts(&app), ["DEMO-1  Add a fake refund endpoint", "Help"]);
        app.selected = 1;
        // Frames while Jira is slow change nothing.
        for _ in 0..5 {
            app.drive_trees(&ctx);
        }
        assert_eq!(app.selected, 1);
        f.hold.store(false, Ordering::Relaxed);
        settle_app(&mut app, &ctx, |a| texts(a).len() == 4);
        assert_eq!(
            texts(&app),
            [
                "DEMO-1  Add a fake refund endpoint",
                "PROJ-2134  Retry the nightly flow sync",
                "PROJ-77  No status yet",
                "Help",
            ]
        );
        assert_eq!(app.selected, 3, "still on Help");
        // Entered again (from Issei's top), the issues are fetched again;
        // one more above PROJ-77 keeps the highlight on PROJ-77.
        if let View::In { trail, .. } = &mut app.view {
            trail.path = Vec::new();
        }
        app.drive_trees(&ctx);
        f.hold.store(true, Ordering::Relaxed);
        *f.mine.lock().unwrap() = Some((0, MINE_MORE));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![3];
        }
        settle_app(&mut app, &ctx, |a| {
            a.registry.issei.as_ref().is_some_and(|i| i.mine_waiting())
        });
        app.selected = 2;
        assert_eq!(texts(&app)[2], "PROJ-77  No status yet");
        f.hold.store(false, Ordering::Relaxed);
        settle_app(&mut app, &ctx, |a| texts(a).len() == 5);
        assert_eq!(texts(&app)[1], "NEW-1  Just assigned");
        assert_eq!(app.selected, 3);
        assert_eq!(texts(&app)[3], "PROJ-77  No status yet");
    }

    /// A second `story find @me`: an issue more, first.
    const MINE_MORE: &str = r#"[
      {"key": "NEW-1", "summary": "Just assigned", "status": "To Do", "url": "", "stored": false},
      {"key": "PROJ-2134", "summary": "Retry the nightly flow sync", "status": "In Progress", "url": "", "stored": false},
      {"key": "PROJ-77", "summary": "No status yet", "status": null, "url": "", "stored": false}
    ]"#;

    /// 3.33.0: Enter on a Jira row adds it; Stories lists again with the
    /// highlight on it, a stored story now, and Enter shows it.
    #[test]
    fn enter_on_a_jira_row_at_stories_adds_it_and_highlights_it_stored() {
        let ctx = egui::Context::default();
        let (mut app, f) = stories_app(None, false);
        settle_app(&mut app, &ctx, |a| texts(a).len() == 4);
        app.selected = 2;
        assert_eq!(texts(&app)[2], "PROJ-77  No status yet");
        assert!(
            app.footer_text()
                .starts_with("Enter add (issei story add)   Left back")
        );
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| {
            texts(a).contains(&"PROJ-77  added PROJ-77".to_string())
                && texts(a).len() == 4
                && !a.registry.issei.as_ref().is_some_and(|i| i.mine_waiting())
        });
        app.drive_trees(&ctx);
        assert_eq!(
            texts(&app),
            [
                "DEMO-1  Add a fake refund endpoint",
                "PROJ-77  added PROJ-77",
                "PROJ-2134  Retry the nightly flow sync",
                "Help",
            ]
        );
        assert_eq!(app.selected, 1, "on the story just added");
        let adds = f
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with(&["story".to_string(), "add".to_string()]))
            .count();
        assert_eq!(adds, 1);
        key(&mut app, &ctx, Key::Enter);
        assert!(app.detail.is_some(), "Enter shows it");
    }

    /// 3.33.0: exit 3 is one dim `Jira: …` row; Enter on it opens Token ›
    /// Settings, where the Jira address and token are set.
    #[test]
    fn the_jira_row_of_exit_3_opens_token_settings() {
        let ctx = egui::Context::default();
        let (mut app, _) = stories_app(
            Some((3, "issei: story find: Jira refused the credentials (401)\n")),
            false,
        );
        settle_app(&mut app, &ctx, |a| texts(a).len() == 3);
        assert_eq!(
            texts(&app),
            [
                "DEMO-1  Add a fake refund endpoint",
                "(Jira: issei: story find: Jira refused the credentials (401))",
                "Help",
            ]
        );
        app.selected = 1;
        assert!(
            app.footer_text()
                .starts_with("Enter set the Jira address and token (Token › Settings)   Left")
        );
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [6, 6]);
        settle_app(&mut app, &ctx, |a| {
            texts(a).contains(&"Jira URL".to_string())
        });
        assert!(texts(&app).contains(&"Jira token".to_string()));
        // Back: Token, with Settings highlighted.
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), [6]);
        assert_eq!(app.selected, 6);
    }

    /// Issei on a fake CLI: a key edited through the panel's key modes
    /// (3.12.0, the ones Kludge's profile keys use), and a launch shown,
    /// stopped with Ctrl+k and reported in the footer.
    #[test]
    fn an_issei_key_is_edited_and_a_launch_stopped_from_the_panel() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        let (i, f) = crate::sources::issei::tests::fake();
        reg.issei = Some(i);
        let mut app = PluckApp::for_test(reg);
        let ids: Vec<SourceId> = app.registry.sources().iter().map(|s| s.id()).collect();
        assert_eq!(ids[ids.len() - 2..], [SourceId::Issei, SourceId::Menu]);
        app.enter_view(View::open(SourceId::Issei, 0, true));
        let rows_of = |a: &PluckApp| a.registry.issei.as_ref().unwrap().rows_at(&path(a), 0, "");
        for (p, n) in [(vec![1], 3), (vec![1, 0], 4), (vec![1, 0, 0, 0], 4)] {
            if let View::In { trail, .. } = &mut app.view {
                trail.path = p.clone();
            }
            settle_app(&mut app, &ctx, |a| rows_of(a).len() == n);
        }
        assert_eq!(
            texts(&app),
            ["PORT", "GREETING", "API_TOKEN", "ORIGINAL_ENV"]
        );
        app.selected = 2;
        let footer = app.footer_text();
        assert!(
            footer.contains("Ctrl+Backspace delete") && footer.contains("Ctrl+e reveal"),
            "{footer}"
        );
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| a.mode == Mode::KeyValue);
        assert_eq!(app.query, "fake-token-not-real-0000");
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Value of API_TOKEN (demo-shop demo-api local), then Enter"
        );
        assert!(app.footer_text().contains("Ctrl+s secret: on"));
        press(&mut app, &ctx, Key::S, Modifiers::CTRL);
        assert!(app.footer_text().contains("Ctrl+s secret: off"));
        app.query = "fake-edited".into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::Search);
        let t = Instant::now();
        while f.inputs.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (args, input) = f.inputs.lock().unwrap()[0].clone();
        assert_eq!(
            args,
            [
                "env",
                "set",
                "demo-shop",
                "demo-api",
                "local",
                "API_TOKEN",
                "--plain"
            ]
        );
        assert_eq!(input, "fake-edited");
        // Ctrl+n in an app's keys names a new one.
        settle_app(&mut app, &ctx, |a| rows_of(a).len() == 4);
        press(&mut app, &ctx, Key::N, Modifiers::CTRL);
        assert_eq!(app.mode, Mode::KeyName);
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(app.mode, Mode::Search);
        // Run › demo-shop (local): Enter shows the launch.
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![2];
        }
        settle_app(&mut app, &ctx, |a| rows_of(a).len() == 7);
        app.selected = 2;
        assert!(app.footer_text().starts_with("Enter run"));
        key(&mut app, &ctx, Key::Enter);
        assert!(app.detail.is_some(), "the run view");
        // 3.16.0: a run view keeps the panel's height (at least
        // RUN_MIN_ROWS, at most panel_rows), follows its tail, and Home
        // and End go to either end.
        assert!(app.detail_run && app.detail_follow);
        let most = app.cfg.panel_rows;
        for (had, wants) in [(3, RUN_MIN_ROWS), (6, 6), (40, most)] {
            app.detail_rows = Some(had);
            assert_eq!(app.wanted_rows(usize::MAX), wants);
        }
        assert!(app.footer_text().starts_with("Up Down Home End scroll"));
        key(&mut app, &ctx, Key::Home);
        assert!(!app.detail_follow);
        key(&mut app, &ctx, Key::End);
        assert!(app.detail_follow);
        let shows = |a: &PluckApp, what: &str| {
            a.detail_content()
                .is_some_and(|d| d.body.copy_text().is_some_and(|(t, _)| t.contains(what)))
        };
        settle_app(&mut app, &ctx, |a| shows(a, "all up"));
        assert!(app.footer_text().contains("Ctrl+k stop"));
        press(&mut app, &ctx, Key::K, Modifiers::CTRL);
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("stopping… (SIGTERM sent)")
        );
        settle_app(&mut app, &ctx, |a| {
            a.status.as_ref().is_some_and(|s| s.0.contains("torn down"))
        });
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("issei launch demo-shop --env local --mode run: torn down · 1 file restored")
        );
        assert!(app.footer_text().contains("Ctrl+Enter launch again"));
    }

    /// Artifactory on a fake server (127.0.0.1, the real curl): the login
    /// typed through the key modes (the user ID plain, the password as
    /// dots, no Ctrl+s), then a version restored with Ctrl+Enter twice.
    #[test]
    fn an_artifactory_login_is_typed_and_a_version_restored_from_the_panel() {
        use crate::sources::artifactory::tests::{FakeArtifactory, source_on};
        let curl = std::path::PathBuf::from("/usr/bin/curl");
        if !crate::command::is_executable(&curl) {
            return;
        }
        let ctx = egui::Context::default();
        let fake = FakeArtifactory::start();
        let (a, dir) = source_on(&fake, "panel", false, curl);
        let mut reg = registry();
        reg.artifactory = Some(a);
        let mut app = PluckApp::for_test(reg);
        let ids: Vec<SourceId> = app.registry.sources().iter().map(|s| s.id()).collect();
        assert_eq!(
            ids[ids.len() - 2..],
            [SourceId::Artifactory, SourceId::Menu]
        );
        app.enter_view(View::open(SourceId::Artifactory, 0, true));
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().is_some_and(|t| t == "Set credentials")
        });
        app.selected = 0;
        assert_eq!(app.footer_text(), "Enter edit   Left back   Esc");
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| a.mode == Mode::KeyValue);
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Artifactory user ID, then Enter (the password next)"
        );
        assert_eq!(
            app.footer_text(),
            "Enter save   Esc cancel",
            "no Ctrl+s, no Ctrl+e"
        );
        app.query = "user1".into();
        key(&mut app, &ctx, Key::Enter);
        assert!(app.query.is_empty(), "the user ID leaves the field");
        settle_app(&mut app, &ctx, |a| a.mode == Mode::KeyValue);
        assert_eq!(
            app.editor().and_then(|e| e.edit_secret()),
            Some(true),
            "dots"
        );
        assert_eq!(app.footer_text(), "Enter save   Ctrl+e show   Esc cancel");
        press(&mut app, &ctx, Key::S, Modifiers::CTRL);
        assert_eq!(
            app.editor().and_then(|e| e.edit_secret()),
            Some(true),
            "fixed"
        );
        app.query = "fake-pass".into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::Search);
        assert!(app.query.is_empty(), "the password leaves the field");
        settle_app(&mut app, &ctx, |a| {
            texts(a).iter().any(|t| t == "xxx-xxxxxxx-billing")
        });
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "xxx-xxxxxxx-billing")
            .unwrap();
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| texts(a).len() == 4);
        assert_eq!(texts(&app), ["2.4.1", "2.4.0", "2.4.0", "2.3.0rc1"]);
        app.selected = 0;
        assert!(app.footer_text().contains("Ctrl+Enter restore (twice)"));
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        assert!(
            app.status
                .as_ref()
                .is_some_and(|s| s.0.starts_with("Ctrl+Enter again within 3 s")),
            "{:?}",
            app.status
        );
        assert!(fake.calls("api/trash/restore").is_empty());
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        settle_app(&mut app, &ctx, |a| {
            a.status
                .as_ref()
                .is_some_and(|s| s.0.contains("restored tar.gz · whl"))
        });
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("xxx-xxxxxxx-billing 2.4.1: restored tar.gz · whl to pypi-local")
        );
        assert_eq!(fake.calls("api/trash/restore").len(), 2);
        // Read again: 2.4.0 first now; its detail offers the restore too.
        settle_app(&mut app, &ctx, |a| texts(a).len() == 3);
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter);
        assert!(app.detail.is_some());
        assert!(app.footer_text().contains("Ctrl+Enter restore (twice)"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ctrl_enter_and_ctrl_o_work_on_a_collection_row() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![1];
        }
        app.selected = 1; // cfaas-local (no AWS)
        assert!(app.footer_text().contains("Ctrl+Enter run"));
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        assert!(app.detail.is_some(), "the run view");
        key(&mut app, &ctx, Key::Escape);
        assert!(app.detail.is_none());
        press(&mut app, &ctx, Key::O, Modifiers::CTRL);
        assert!(app.detail.is_some(), "Ctrl+o: the last run");
        key(&mut app, &ctx, Key::Escape);
        // The run's own end line first.
        settle_app(&mut app, &ctx, |a| a.status.is_some());
        app.status = None;
        // REAL AWS: the first press only says so.
        app.selected = 0;
        press(&mut app, &ctx, Key::Enter, Modifiers::CTRL);
        assert!(app.detail.is_none());
        settle_app(&mut app, &ctx, |a| a.status.is_some());
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some(sources::kludge::COSTS_MONEY)
        );
    }

    // ───────── 3.19.0: the note editor's editing keys ─────────

    /// A note editor on `body` with the body focused (a frame run so the
    /// caret is at its end), never saved: no frame waits out the autosave.
    fn editor_on(body: &str) -> (PluckApp, egui::Context) {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        app.view = View::Note {
            id: None,
            from: NoteFrom::Hotkey,
        };
        app.note = NoteEdit::new(String::new(), body.to_string());
        app.note.focus = Some(NoteField::Body);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.field, NoteField::Body);
        (app, ctx)
    }

    fn text(t: &str) -> egui::Event {
        egui::Event::Text(t.into())
    }

    #[test]
    fn enter_keeps_the_indent_and_editing_keys_land_in_order_with_typing() {
        let (mut app, ctx) = editor_on("  - milk");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Enter, Modifiers::NONE), text("eggs")],
        );
        assert_eq!(app.note.body, "  - milk\n  eggs");
        // Typed before an editing key in the same frame: in order, the key
        // and what follows it a frame later.
        frame(
            &mut app,
            &ctx,
            vec![text("!"), key_event(Key::Enter, Modifiers::NONE), text("x")],
        );
        assert_eq!(app.note.body, "  - milk\n  eggs!");
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.body, "  - milk\n  eggs!\n  x");
        // Shift+Tab outdents (it no longer goes to the label); Tab indents.
        frame(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::SHIFT)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.body, "  - milk\n  eggs!\nx");
        assert_eq!(app.note.field, NoteField::Body);
        frame(&mut app, &ctx, vec![key_event(Key::Tab, Modifiers::NONE)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.body, "  - milk\n  eggs!\nx  ");
        assert!(app.note.changed_at.is_some(), "an edit, autosaved");
    }

    #[test]
    fn line_keys_duplicate_delete_and_move() {
        let (mut app, ctx) = editor_on("a\nb");
        frame(&mut app, &ctx, vec![key_event(Key::D, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.body, "a\nb\nb");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::ALT)],
        );
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::ALT)],
        );
        frame(&mut app, &ctx, vec![text("<")]);
        assert_eq!(app.note.body, "b<\na\nb", "the caret went with the line");
        assert_eq!(
            app.footer_text(),
            "Ctrl+/ editing keys   Ctrl+f find   Ctrl+Enter save   Esc save and close"
        );
        assert_eq!(app.note_place().as_deref(), Some("Ln 1, Col 3 · 3 lines"));
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::K, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.body, "a\nb");
        // Format JSON: not JSON says so and changes nothing.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::F, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert_eq!(app.note.body, "a\nb");
        assert_eq!(app.status.as_ref().map(|s| s.0.as_str()), Some("not JSON"));
        app.note.body = r#"{"z":1,"a":[2]}"#.into();
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::F, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert_eq!(app.note.body, "{\n  \"z\": 1,\n  \"a\": [\n    2\n  ]\n}");
    }

    #[test]
    fn find_counts_goes_to_matches_replaces_and_esc_closes_it() {
        let (mut app, ctx) = editor_on("Cat cat dog CAT");
        frame(&mut app, &ctx, vec![key_event(Key::F, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.field, NoteField::Find);
        frame(&mut app, &ctx, vec![text("cat")]);
        assert_eq!(app.note.ed.find.as_ref().unwrap().query, "cat");
        // Typing went to the first match after the caret (the end: wraps).
        let cur = |a: &PluckApp| a.note.ed.find.as_ref().and_then(|f| f.cur_range());
        assert_eq!(cur(&app), Some(0..3));
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(cur(&app), Some(4..7));
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Enter, Modifiers::SHIFT)],
        );
        assert_eq!(cur(&app), Some(0..3));
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::G, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert_eq!(cur(&app), Some(12..15), "previous wraps");
        assert!(app.note.body.contains("dog"), "find changes nothing");
        // Replace: Ctrl+h, type, Enter replaces the match gone to.
        frame(&mut app, &ctx, vec![key_event(Key::H, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.field, NoteField::With);
        frame(&mut app, &ctx, vec![text("cow")]);
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.note.body, "Cat cat dog cow");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::ALT)]);
        assert_eq!(app.note.body, "cow cow dog cow");
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("replaced 2")
        );
        // Esc closes the bar, not the note.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        assert!(app.note.ed.find.is_none());
        assert!(matches!(app.view, View::Note { .. }));
        assert_eq!(app.note.field, NoteField::Body);
        // Ctrl+l is the way back to the label now.
        frame(&mut app, &ctx, vec![key_event(Key::L, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.note.field, NoteField::Label);
    }

    // ───────── 3.19.0: a JSON detail, browsed ─────────

    #[test]
    fn a_history_entrys_json_folds_browses_and_finds() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.visible = true;
        app.enter_view(View::open(SourceId::Http, 0, true));
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![3];
            trail.above = vec![(3, String::new())];
        }
        frames_until(&mut app, &ctx, |a| a.rows().len() > 1);
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| a.json_view().is_some());
        let v = app.json_view().expect("the response body is a JSON block");
        let doc = v.doc().clone();
        let root = v.cursor();
        assert_eq!(
            doc.lines[root].pieces[0].text, "{",
            "the cursor starts on the body"
        );
        assert!(
            app.footer_text()
                .starts_with("Arrows browse   Ctrl+f find   Ctrl+y value   Ctrl+c copy"),
            "{}",
            app.footer_text()
        );
        // Down onto "ok", then Left goes to the parent, Left again folds it.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        assert_eq!(app.json_view().unwrap().cursor(), root + 1);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert_eq!(app.json_view().unwrap().cursor(), root);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert!(app.json_view().unwrap().is_folded(root));
        assert!(app.detail.is_some(), "Left folded; it did not go back");
        // A search opens what holds its match.
        frame(&mut app, &ctx, vec![key_event(Key::F, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("PONG".into())]);
        frame(&mut app, &ctx, vec![]);
        let v = app.json_view().unwrap();
        assert!(!v.is_folded(root), "the match's parent unfolded");
        assert_eq!(
            doc.lines[v.cursor()].seg,
            Some(jsonview::Seg::Key("note".into()))
        );
        // Esc closes the find bar first, then the detail.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_some());
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_none());
    }

    // ───────── 3.20.0: a code hit's lines, browsed ─────────

    fn said(app: &PluckApp) -> String {
        app.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
    }

    /// A copy said `want`. Linux with no X display (a headless `cargo
    /// test`, 3.38.0): the system clipboard refuses the write and says
    /// so, which is accepted, with a line saying why; the copy was asked
    /// for all the same. Under Xvfb it is checked in full.
    fn assert_copied(app: &PluckApp, want: &str) {
        let got = said(app);
        if cfg!(target_os = "linux")
            && std::env::var_os("DISPLAY").is_none()
            && got.starts_with("clipboard: ")
        {
            eprintln!("skipped `{want}`: no X display for the clipboard ({got})");
            return;
        }
        assert_eq!(got, want);
    }

    #[test]
    fn a_code_hits_lines_browse_copy_and_alt_down_goes_to_the_next_hit() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        app.visible = true;
        // 3.22.0: the JSON viewer set compact leaves the code view expanded.
        app.cfg.viewer_expand.insert("json".into(), false);
        open_level(&mut app, &ctx, &[0, 0]);
        type_in(&mut app, &ctx, "main");
        assert_eq!(texts(&app), ["main", "main.py"]);
        assert_eq!(
            app.reading_kind(),
            Some("preview"),
            "a hit list and its preview"
        );
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| a.code_view().is_some());
        assert_eq!(app.reading_kind(), Some("code"));
        assert!(app.expanded(), "the code view opens expanded");
        let cv = app.code_view().expect("its lines are code").clone();
        assert_eq!((cv.first, cv.lines, cv.hit), (20, 9, 20));
        assert_eq!(app.json_view().unwrap().cursor(), 0, "on the hit's line");
        let foot = app.footer_text();
        assert!(
            foot.contains("Ctrl+Shift+e Kludge here") && foot.contains("Alt+Down next hit"),
            "{foot}"
        );
        let ctrl =
            |app: &mut PluckApp, k: Key| frame(app, &ctx, vec![key_event(k, Modifiers::CTRL)]);
        // Ctrl+p: `repo/path:line`, the cursor's.
        ctrl(&mut app, Key::P);
        assert_copied(&app, "copied python/main.py:20");
        for _ in 0..2 {
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowDown, Modifiers::NONE)],
            );
        }
        ctrl(&mut app, Key::P);
        assert_copied(&app, "copied python/main.py:22");
        // Shift+Down selects lines; Ctrl+y copies them.
        for _ in 0..2 {
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowDown, Modifiers::SHIFT)],
            );
        }
        let v = app.json_view().unwrap();
        assert_eq!((v.anchor(), v.cursor()), (Some(2), 4));
        ctrl(&mut app, Key::Y);
        assert_copied(&app, "copied 3 lines");
        // A plain move ends the selection; Ctrl+y the line.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::NONE)],
        );
        assert_eq!(app.json_view().unwrap().anchor(), None);
        ctrl(&mut app, Key::Y);
        assert_copied(&app, "copied line 23");
        // Ctrl+c: all the code.
        ctrl(&mut app, Key::C);
        assert_copied(&app, "copied 9 lines");
        // Ctrl+f: the first match at or after the cursor.
        ctrl(&mut app, Key::F);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("fibonacci".into())]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.json_view().unwrap().cursor(), 4);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_some(), "Esc closed the find bar only");
        // Alt+Down: the next hit's lines, in place; its row selected.
        let first = app.detail.clone().unwrap().id;
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::ALT)],
        );
        frames_until(&mut app, &ctx, |a| {
            a.code_view().is_some_and(|c| c.first == 31)
        });
        assert_eq!(app.selected, 1);
        assert_ne!(app.detail.clone().unwrap().id, first);
        assert_eq!(app.json_view().unwrap().cursor(), 0);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::ALT)],
        );
        assert_eq!(said(&app), "no next hit: this is the last");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::ALT)],
        );
        frames_until(&mut app, &ctx, |a| {
            a.code_view().is_some_and(|c| c.first == 20)
        });
        assert_eq!((app.selected, app.detail.clone().unwrap().id), (0, first));
        // Ctrl+Shift+e: Kludge at the cursor's line, in the place picker.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::E, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert_eq!(path(&app), [0, 0, sources::kludge::PICK]);
        assert!(app.detail.is_none());
        assert_eq!(
            app.registry.kludge.as_ref().unwrap().picker_argv(),
            Some(
                &[
                    "/x/kludge".to_string(),
                    "/Users/vgupta/source/python/main.py:21".to_string()
                ][..]
            )
        );
    }

    // ───────── 3.21.0: JSON in every view, a code hit's preview ─────────

    /// The clipboard holding JSON with a fake password, open on it.
    fn json_clipboard_app() -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        let (mut app, f) = kludge_app();
        app.registry.clipboard = ClipboardSource::new(Snapshot {
            items: vec![text_item(
                9,
                r#"{"svc":"fake","auth":{"password":"fake-clip-pass-0008"},"cfg":"{\"retries\":3}"}"#,
            )],
            secrets: Vec::new(),
        });
        app.visible = true;
        app.enter_view(View::open(SourceId::Clipboard, 0, false));
        (app, f)
    }

    #[test]
    fn a_clipboard_items_json_is_viewed_formatted_and_its_store_is_untouched() {
        let ctx = egui::Context::default();
        let (mut app, _f) = json_clipboard_app();
        let stored = app.registry.clipboard.snap.items[0].clone();
        frame(&mut app, &ctx, vec![]);
        assert!(
            app.footer_text().contains("Ctrl+o view JSON"),
            "{}",
            app.footer_text()
        );
        assert!(!app.expanded(), "a list is compact");
        frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        let d = app.detail.clone().expect("Ctrl+o opened it");
        assert_eq!(d.source, SourceId::Clipboard);
        assert_eq!(app.reading_kind(), Some("json"));
        assert!(!app.expanded(), "the JSON viewer opens compact (3.25.3)");
        // The viewer (the gate is any source's now), a block per JSON.
        let v = app.json_view().expect("browsed as JSON");
        let doc = v.doc().clone();
        assert_eq!(doc.lines[v.cursor()].pieces[0].text, "{");
        let all: String = (0..doc.len()).map(|i| doc.shown(i, false) + "\n").collect();
        assert!(all.contains("\"password\": \"••••••••0008\""), "{all}");
        assert!(all.contains(".cfg: formatted from a JSON string"));
        assert!(!all.contains("fake-clip-pass"));
        // Ctrl+y on the password's line: masked.
        let pw = (0..doc.len())
            .find(|&i| doc.path(i).as_deref() == Some(".auth.password"))
            .unwrap();
        assert!(!doc.value(pw).unwrap().contains("fake-clip-pass"));
        // Ctrl+c: the item as stored.
        frame(&mut app, &ctx, vec![key_event(Key::C, Modifiers::CTRL)]);
        assert_copied(&app, "copied the body");
        // Nothing stored changed; Esc back to the list, the item as it was.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_none());
        assert!(!app.expanded(), "back to the list: compact");
        let now = &app.registry.clipboard.snap.items[0];
        assert_eq!(
            (now.id, &now.kind, &now.label),
            (stored.id, &stored.kind, &stored.label)
        );
        assert_eq!(texts(&app), ["item"]);
    }

    #[test]
    fn open_in_kludge_from_another_sources_json_writes_it_masked() {
        let ctx = egui::Context::default();
        let (mut app, _f) = json_clipboard_app();
        frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert!(app.json_view().is_some());
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::E, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        // Kludge's place picker, on a private temp file of the block.
        assert_eq!(app.open_source(), Some(SourceId::Kludge));
        assert_eq!(path(&app), [sources::kludge::PICK]);
        let argv = app
            .registry
            .kludge
            .as_ref()
            .unwrap()
            .picker_argv()
            .unwrap()
            .to_vec();
        assert_eq!(argv[0], "/x/kludge");
        let file = std::path::PathBuf::from(&argv[1]);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(
            written.contains("\"password\": \"••••••••0008\""),
            "{written}"
        );
        assert!(!written.contains("fake-clip-pass"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        crate::outside::remove(&file);
    }

    #[test]
    fn a_multiline_secret_is_no_json_view_until_revealed() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Clipboard, 3, false));
        app.registry.clipboard.view_with(
            7,
            "service account",
            "{\n  \"user\": \"fake\",\n  \"key\": \"fake-sa-key-000009\"\n}",
        );
        app.detail = Some(OpenDetail {
            source: SourceId::Clipboard,
            id: 7,
        });
        frame(&mut app, &ctx, vec![]);
        // 3.22.0: a Ctrl+o view (3.25.3: compact), still one masked block.
        assert_eq!(app.reading_kind(), Some("text"));
        assert!(!app.expanded());
        let pal = app.palette(&ctx);
        let Some(sources::Body::Rich { spans, .. }) = app.detail_content().map(|d| d.body) else {
            panic!("a secret's view is spans")
        };
        let shown = rich_job(&spans, false, &pal, BIG_MONO).text;
        assert_eq!(shown.matches("••••••••").count(), 1, "{shown}");
        assert!(!shown.contains("fake-sa-key"), "{shown}");
        // Masked a line at a time, each line would show its last four.
        assert!(app.json_view().is_none(), "hidden: no document");
        frame(&mut app, &ctx, vec![key_event(Key::E, Modifiers::CTRL)]);
        assert!(app.revealed);
        frame(&mut app, &ctx, vec![]);
        let v = app.json_view().expect("revealed: browsed");
        let doc = v.doc().clone();
        // Copies stay masked, revealed or not.
        for i in 0..doc.len() {
            for copy in [doc.value(i), doc.block_text(i)].into_iter().flatten() {
                assert!(!copy.contains("fake-sa-key"), "{copy}");
            }
        }
    }

    #[test]
    fn a_note_that_is_json_is_viewed_read_only() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.registry.notes = NotesSource::new(
            vec![Note {
                id: 5,
                label: "payload".into(),
                text: "{\"a\":[1,2],\"token\":\"fake-note-token-0010\"}".into(),
                created: 0,
                updated: 0,
                mono: false,
            }],
            Some(0),
        );
        app.enter_view(View::open(SourceId::Notes, 0, false));
        frame(&mut app, &ctx, vec![]);
        assert!(app.footer_text().contains("Ctrl+o view JSON"));
        frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert!(!app.in_note(), "not the editor: nothing rewrites the note");
        let v = app.json_view().expect("the note's JSON, browsed");
        let all: String = (0..v.doc().len())
            .map(|i| v.doc().shown(i, false))
            .collect();
        assert!(!all.contains("fake-note-token"), "{all}");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_eq!(
            app.registry.notes.get(5).unwrap().text,
            "{\"a\":[1,2],\"token\":\"fake-note-token-0010\"}"
        );
    }

    #[test]
    fn a_hit_list_shows_a_preview_below_or_beside_it_and_ctrl_p_copies_the_place() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        app.visible = true;
        // The compact panel's layout (3.22.0 opens a hit list expanded).
        app.cfg.viewer_expand.insert("preview".into(), false);
        open_level(&mut app, &ctx, &[0, 0]);
        assert!(!app.previewing(), "no hits yet: no pane");
        type_in(&mut app, &ctx, "main");
        frame(&mut app, &ctx, vec![]);
        assert!(app.previewing());
        let p = app.preview().expect("the first hit's");
        assert_eq!((p.symbol.as_str(), p.first, p.total), ("main", 20, 9));
        // 640 points: below the list, the panel 6 rows taller.
        assert_eq!(app.cfg.panel_width, 640);
        assert_eq!(app.wanted_rows(2), 2 + preview::PREVIEW_ROWS);
        let band = Rect::from_min_size(egui::pos2(0.0, 38.0), egui::vec2(640.0, 240.0));
        let (list, pane) = app.preview_split(band).unwrap();
        assert!(pane.top() >= list.bottom() && pane.width() == 640.0);
        // Two hits: their two rows, the preview's six.
        assert_eq!(list.height(), 2.0 * ROW_HEIGHT);
        assert_eq!(pane.height(), preview::PREVIEW_ROWS as f32 * ROW_HEIGHT);
        // Wide: beside it.
        app.cfg.panel_width = 1000;
        let band = Rect::from_min_size(egui::pos2(0.0, 38.0), egui::vec2(1000.0, 240.0));
        let (list, pane) = app.preview_split(band).unwrap();
        assert!(pane.left() >= list.right() && pane.height() == 240.0);
        assert_eq!(app.wanted_rows(2), preview::PREVIEW_ROWS);
        app.cfg.panel_width = 640;
        // Down: the chunk's preview, outside any symbol.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        let p = app.preview().unwrap();
        assert_eq!((p.symbol.as_str(), p.first), ("", 31));
        // Ctrl+p on the row: `repo/path:line`.
        frame(&mut app, &ctx, vec![key_event(Key::P, Modifiers::CTRL)]);
        assert_copied(&app, "copied python/main.py:31");
        // Enter: the code view as in 3.20.0; no preview over a detail.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| a.code_view().is_some());
        assert!(!app.previewing());
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        assert!(app.previewing(), "back on the list");
    }

    #[test]
    fn moving_through_hits_starts_no_process_and_a_symbol_at_rest_asks_once() {
        let ctx = egui::Context::default();
        let (mut app, f) = kludge_app();
        app.visible = true;
        open_level(&mut app, &ctx, &[0, 0]);
        type_in(&mut app, &ctx, "main");
        let count = |f: &crate::sources::kludge::tests::Fake| f.calls.lock().unwrap().len();
        let before = count(&f);
        // Up and down through the hits, a frame each, many times, and a
        // rest: the search's hits have their code, nothing is asked.
        for _ in 0..10 {
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowDown, Modifiers::NONE)],
            );
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowUp, Modifiers::NONE)],
            );
        }
        std::thread::sleep(preview::REST + Duration::from_millis(50));
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(count(&f), before, "no call per cursor move");
        // Symbol: its hit is its signature; resting on it asks `kg show`
        // once, and the preview becomes its lines.
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        frame(&mut app, &ctx, vec![]);
        open_level(&mut app, &ctx, &[0, 1]);
        type_in(&mut app, &ctx, "mai");
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.preview().unwrap().total, 1, "the signature");
        let shows = |f: &crate::sources::kludge::tests::Fake| {
            f.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.len() > 1 && c[..2] == ["kg", "show"])
                .count()
        };
        assert_eq!(shows(&f), 0, "not before it rests");
        std::thread::sleep(preview::REST + Duration::from_millis(50));
        frame(&mut app, &ctx, vec![]);
        frames_until(&mut app, &ctx, |a| {
            a.preview().is_some_and(|p| p.total == 9)
        });
        assert_eq!(shows(&f), 1);
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
        }
        std::thread::sleep(preview::REST + Duration::from_millis(50));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(shows(&f), 1, "kept: asked once");
        assert_eq!(app.preview().unwrap().first, 20);
    }

    // ───────── 3.22.0: the grouped menu, Browser, the expanded viewer ─────────

    use crate::sources::browser::tests::{FakeCli, FakeStart};

    /// Every source there: Windows, Containers, Kludge, HTTP, Projects,
    /// Artifacts (a scratch login store) and Browser, on fakes; no menu.
    fn full_registry() -> (Registry, Arc<FakeCli>, Arc<FakeStart>) {
        let mut reg = registry();
        reg.menu = None;
        reg.tatami = Some(crate::sources::TatamiSource::with_windows(Vec::new()));
        reg.containers = Some(crate::sources::ContainersSource::new(
            crate::sources::containers::Engines {
                podman: Some("/x/podman".into()),
                docker: None,
            },
        ));
        let (k, _) = fake();
        reg.kludge = Some(k);
        let (h, _) = fake_http();
        reg.http = Some(h);
        let (i, _) = crate::sources::issei::tests::fake();
        reg.issei = Some(i);
        let dir = crate::paths::test_dir("menu-artifacts");
        reg.artifactory = Some(crate::sources::ArtifactorySource::with_parts(
            Arc::new(crate::sources::artifactory::api::Curl(
                "/nonexistent/curl".into(),
            )),
            crate::sources::artifactory::creds::Store::at(dir.join("a.json"), [3u8; 32]),
        ));
        let (b, cli, start) = crate::sources::browser::tests::fake(false);
        reg.browser = Some(b);
        // 3.29.0: Repos, with no gh (nothing runs).
        reg.repos = Some(crate::sources::ReposSource::with(
            None,
            None,
            start.clone(),
            Arc::new(|_: &str| Ok(())),
        ));
        // 3.35.0: Passwords, its yoink missing (a call fails to start).
        reg.passwords = Some(crate::sources::PasswordsSource::new(
            "/nonexistent/yoink".into(),
        ));
        // 3.51.0: Keys, no product found (nothing runs).
        reg.keys = Some(crate::sources::KeysSource::offline());
        // Unreleased: Folders, Ply listing no tab (no git runs).
        reg.folders = Some(crate::sources::folders::tests::offline());
        (reg, cli, start)
    }

    fn menu_texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Menu { node, alias } => match alias {
                    Some(a) => format!("{} · {a}", root::label(*node).0),
                    None => root::label(*node).0.to_string(),
                },
                Row::Source(id) => format!("[{}]", id.log_name()),
                _ => "-".into(),
            })
            .collect()
    }

    #[test]
    fn the_root_is_eight_entries_with_every_tool_and_four_with_none() {
        let (mut reg, _, _) = full_registry();
        let root = menu_texts(&super::root_rows(&reg, ""));
        assert_eq!(
            root,
            [
                "Clipboard",
                "Notes",
                "Passwords",
                "Browser",
                "Code",
                "Data & cloud",
                "Run",
                "System"
            ]
        );
        // 3.35.0: 8 rows, what panel_rows shows; a pending `pluck menu`
        // is its row first, a ninth, and the root scrolls.
        assert_eq!(root.len(), Config::default().panel_rows, "nothing scrolls");
        reg.menu = Some(MenuSource::new(1, vec!["x".into()], None));
        let root = super::root_rows(&reg, "");
        assert_eq!(menu_texts(&root)[0], "[menu]");
        assert_eq!(root.len(), 9);
        // The native show path counts the same from detection.
        assert_eq!(root::len_on_show(|_| true, false), 8);
        assert_eq!(root::len_on_show(|_| true, true), 9);
        // Nothing optional: Browser still shows (Ermine absent), System for
        // Processes and Settings.
        let mut bare = registry();
        bare.menu = None;
        bare.browser = Some(crate::sources::browser::tests::absent().0);
        assert_eq!(
            menu_texts(&super::root_rows(&bare, "")),
            ["Clipboard", "Notes", "Browser", "System"]
        );
        let none = |id: SourceId| {
            matches!(
                id,
                SourceId::Clipboard | SourceId::Notes | SourceId::Processes | SourceId::Browser
            )
        };
        assert_eq!(root::len_on_show(none, false), 4);
    }

    /// 3.35.0: Passwords shows only with `yoink` found, its logins are
    /// root search hits by title (under its name), and Enter on one opens
    /// it (3.36.0; it copied the password before); Ctrl+u and Ctrl+o are
    /// its second actions.
    #[cfg(unix)]
    #[test]
    fn passwords_is_an_entry_only_with_yoink_and_root_search_finds_a_login() {
        use crate::sources::passwords::{Op, fixture};
        let mut reg = registry();
        reg.menu = None;
        assert!(
            !menu_texts(&super::root_rows(&reg, "")).contains(&"Passwords".to_string()),
            "no yoink: no entry"
        );
        assert!(super::root_rows(&reg, "yoink").is_empty());
        let bin = fixture::yoink("app-passwords", false);
        reg.passwords = Some(crate::sources::PasswordsSource::new(bin.clone()));
        assert_eq!(
            menu_texts(&super::root_rows(&reg, "")),
            ["Clipboard", "Notes", "Passwords", "System"]
        );
        // The product's name finds the entry.
        assert_eq!(
            menu_texts(&super::root_rows(&reg, "yoink")),
            ["Passwords · yoink"]
        );
        // A root search reads the list once, then lists the login.
        let wake: sources::Waker = Arc::new(|| {});
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            reg.passwords.as_mut().unwrap().visit_root("git", &wake);
            if !reg.passwords.as_ref().unwrap().rows(0, "git").is_empty() {
                break;
            }
            assert!(Instant::now() < until, "yoink ls did not answer");
            std::thread::sleep(Duration::from_millis(10));
        }
        let rows = super::root_rows(&reg, "github");
        let hit = rows
            .iter()
            .find(|r| {
                matches!(
                    r,
                    Row::Node {
                        source: SourceId::Passwords,
                        ..
                    }
                )
            })
            .expect("the login is a hit");
        assert_eq!(root_prefix(&reg, hit), Some("Passwords"));
        assert_eq!(root_action(&reg, hit), Action::Descend(1));
        let p = reg.passwords.as_ref().unwrap();
        assert!(matches!(p.username_op(hit), Some(Op::Username { .. })));
        assert!(matches!(p.site_op(hit), Some(Op::Site { .. })));
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    /// Frames until a row reads `text` (a level loading on a thread), and
    /// highlight it.
    #[cfg(unix)]
    fn select_when_shown(app: &mut PluckApp, ctx: &egui::Context, text: &str) {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            frame(app, ctx, vec![]);
            if let Some(i) = texts(app).iter().position(|t| t == text) {
                app.selected = i;
                return;
            }
            assert!(
                Instant::now() < until,
                "{text} never showed: {:?}",
                texts(app)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Passwords in the panel against `bin` (the fixture, or the real
    /// Yoink behind a scratch wrapper): a login found by a root search,
    /// Enter (3.36.0: the entry opens, Password first and highlighted),
    /// Ctrl+e (its password shown in place, nothing pasted, hidden again
    /// on Ctrl+e and on the panel hiding), Enter (its password through the
    /// secret paste; never in the log), Ctrl+u inside
    /// Passwords (its username, a normal clip), New password… with `12 no
    /// symbols` (a 12-letter secret), and Save as login (the new login
    /// listed by `yoink get`). Values go to `Pastes::RECORDED`, never the
    /// system clipboard.
    #[cfg(unix)]
    fn passwords_end_to_end(bin: &std::path::Path, title: &str, password: &str, username: &str) {
        use crate::sources::passwords::{self as pw, Called};
        // One at a time: the record of pastes is the process's.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
        PASTED.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let ctx = egui::Context::default();
        let mut reg = registry();
        reg.menu = None;
        reg.passwords = Some(crate::sources::PasswordsSource::new(bin.to_path_buf()));
        let mut app = PluckApp::for_test(reg);
        // Root search by title, Enter: the entry, Password highlighted.
        app.enter_view(View::Root);
        app.query = title.to_lowercase();
        select_when_shown(&mut app, &ctx, title);
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert!(app.visible, "Enter opens the entry");
        assert_eq!(app.open_source(), Some(SourceId::Passwords));
        assert_eq!(path(&app).len(), 1);
        assert_eq!(app.selected, 0);
        assert_eq!(texts(&app)[0], "Password");
        assert!(
            super::hint_text(&app.view, &app.registry, app.mode)
                .ends_with(&format!("Passwords › {title}")),
            "the breadcrumb names the entry"
        );
        assert!(
            footer(&app).starts_with("Enter copy   Ctrl+e reveal"),
            "{}",
            footer(&app)
        );
        // Ctrl+e: shown in place; nothing pasted (no history), no log.
        let first_hint = |app: &PluckApp| match &app.rows()[0] {
            Row::Node { hint, .. } => hint.clone(),
            r => panic!("{r:?}"),
        };
        frame(&mut app, &ctx, vec![key_event(Key::E, Modifiers::CTRL)]);
        let until = Instant::now() + Duration::from_secs(15);
        while first_hint(&app) != password {
            assert!(
                Instant::now() < until,
                "never revealed: {}",
                first_hint(&app)
            );
            std::thread::sleep(Duration::from_millis(10));
            frame(&mut app, &ctx, vec![]);
        }
        assert!(
            footer(&app).starts_with("Enter copy   Ctrl+e hide"),
            "{}",
            footer(&app)
        );
        assert!(
            PASTED
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .all(|(_, v)| v != password),
            "a reveal pastes nothing"
        );
        frame(&mut app, &ctx, vec![key_event(Key::E, Modifiers::CTRL)]);
        assert_ne!(first_hint(&app), password, "Ctrl+e again hides it");
        // Shown again, then Enter: the panel hides (the value with it) and
        // the password goes to the secret paste.
        frame(&mut app, &ctx, vec![key_event(Key::E, Modifiers::CTRL)]);
        let until = Instant::now() + Duration::from_secs(15);
        while first_hint(&app) != password {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
            frame(&mut app, &ctx, vec![]);
        }
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert!(!app.visible, "Enter hides the panel first");
        assert_eq!(app.registry.passwords.as_ref().unwrap().revealed_count(), 0);
        assert_ne!(first_hint(&app), password, "hidden with the panel");
        assert_eq!(
            wait_pasted(|_, v| v == password).map(|p| p.0),
            Some("secret"),
            "the password went to paste_secret"
        );
        // Left goes up to the list, the login highlighted.
        app.visible = true;
        app.enter_view(View::Root);
        app.query = title.to_lowercase();
        select_when_shown(&mut app, &ctx, title);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(texts(&app)[0], "Password", "Right opens it too");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert!(path(&app).is_empty());
        assert_eq!(texts(&app)[app.selected], title);
        assert!(
            footer(&app).starts_with("Enter open   Ctrl+u copy username   Ctrl+o open site"),
            "{}",
            footer(&app)
        );
        // Inside Passwords, Ctrl+u: the username, a normal clip.
        app.visible = true;
        app.query.clear();
        app.enter_view(View::open(SourceId::Passwords, 0, true));
        select_when_shown(&mut app, &ctx, title);
        frame(&mut app, &ctx, vec![key_event(Key::U, Modifiers::CTRL)]);
        assert_eq!(
            wait_pasted(|how, v| how == "text" && v == username).map(|p| p.0),
            Some("text")
        );
        // New password…, `12 no symbols`, Enter: a 12-character secret.
        let gen12 = |how: &str, v: &str| {
            how == "secret" && v.len() == 12 && v.chars().all(|c| c.is_ascii_alphanumeric())
        };
        app.visible = true;
        app.enter_view(View::open(SourceId::Passwords, 0, true));
        select_when_shown(&mut app, &ctx, "New password…");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        app.query = "12 no symbols".into();
        select_when_shown(&mut app, &ctx, "Copy a new password");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert!(wait_pasted(gen12).is_some(), "a generated password pasted");
        // Save as login: `14`, then `title, username, URL`.
        app.visible = true;
        app.query.clear();
        app.enter_view(View::open(SourceId::Passwords, 0, true));
        select_when_shown(&mut app, &ctx, "New password…");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        app.query = "14".into();
        select_when_shown(&mut app, &ctx, "Save as login…");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        app.query = "Grafana e2e, vgupta, grafana.work".into();
        select_when_shown(&mut app, &ctx, "Save “Grafana e2e” and copy its password");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        let (_, saved) = wait_pasted(|how, v| how == "secret" && v.chars().count() == 14)
            .expect("the saved login's password pasted");
        let r = app.registry.passwords.as_ref().unwrap().runner();
        match pw::call(
            r.as_ref(),
            &["get".into(), "grafana".into(), "--json".into()],
        ) {
            Called::Ok(out) => {
                let got = pw::parse_list(&out).unwrap();
                let saves: Vec<_> = got.iter().filter(|l| l.title == "Grafana e2e").collect();
                assert!(!saves.is_empty(), "{out}");
                // The real Yoink (not the fixture's fixed id): one of them
                // (a run before may have saved another) holds the password
                // pasted.
                if saves
                    .iter()
                    .all(|l| l.id != "0d8f4c2e-1111-4a6b-9c1d-000000000009")
                {
                    assert!(
                        saves
                            .iter()
                            .any(|l| pw::reveal(r.as_ref(), &l.id, "password").as_deref()
                                == Ok(saved.as_str())),
                        "the stored password is the one pasted"
                    );
                }
            }
            other => panic!("yoink get: {other:?}"),
        }
        // No password, revealed, pasted or generated, was ever logged.
        let log = crate::brand::said();
        for secret in [password, saved.as_str()] {
            assert!(
                !log.lines().any(|l| l.contains(secret)),
                "a secret in the log"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn passwords_end_to_end_with_the_fixture() {
        let bin = crate::sources::passwords::fixture::yoink("app-passwords-e2e", false);
        // The fixture's `get` lists GitHub only; Save as login's check
        // needs the new one: give it a `get grafana` answer.
        let script = std::fs::read_to_string(&bin).unwrap().replace(
            "    git*) printf",
            "    grafana*) printf '%s\\n' '[{\"id\":\"0d8f4c2e-1111-4a6b-9c1d-000000000009\",\"title\":\"Grafana e2e\"}]' ;;\n    git*) printf",
        );
        std::fs::write(&bin, script).unwrap();
        passwords_end_to_end(
            &bin,
            "GitHub",
            crate::sources::passwords::fixture::GH_PASSWORD,
            "vgupta",
        );
        let saved = std::fs::read_to_string(bin.parent().unwrap().join("saved.log")).unwrap();
        assert_eq!(
            saved,
            "title=Grafana e2e username=vgupta url=grafana.work\n"
        );
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    /// The same against the real Yoink 2.0.0 (3.35.0 integration pass):
    /// `PLUCK_REAL_YOINK` names a wrapper that runs the debug `yoink` in a
    /// scratch HOME with `YOINK_TEST_KEY` (never the real vault or
    /// Keychain); `PLUCK_REAL_YOINK_LOGIN` is `title:password:username` of
    /// a login in that vault. `PLUCK_REAL_YOINK_LOCKED` names one with
    /// `YOINK_TEST_KEYSTORE=refuse`.
    #[cfg(unix)]
    #[test]
    #[ignore = "needs a scratch Yoink 2.0.0 wrapper (PLUCK_REAL_YOINK)"]
    fn passwords_end_to_end_with_the_real_yoink() {
        use crate::sources::passwords::{self as pw, LOCKED_LINE, Op};
        let bin = std::env::var_os("PLUCK_REAL_YOINK").expect("PLUCK_REAL_YOINK");
        let login = std::env::var("PLUCK_REAL_YOINK_LOGIN").expect("PLUCK_REAL_YOINK_LOGIN");
        let mut parts = login.splitn(3, ':');
        let (title, password, username) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        passwords_end_to_end(std::path::Path::new(&bin), title, password, username);
        // Locked: the one row, whose Enter is the unlock.
        let locked = std::env::var_os("PLUCK_REAL_YOINK_LOCKED").expect("PLUCK_REAL_YOINK_LOCKED");
        let mut s = crate::sources::PasswordsSource::new(locked.into());
        let wake: sources::Waker = Arc::new(|| {});
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            s.visit(&[], "", &wake);
            if s.locked() {
                break;
            }
            assert!(Instant::now() < until, "{:?}", s.rows_at(&[], 0, ""));
            std::thread::sleep(Duration::from_millis(10));
        }
        let rows = s.rows_at(&[], 0, "");
        let Row::Node { text, hint, .. } = &rows[0] else {
            panic!("{rows:?}")
        };
        assert_eq!(text, LOCKED_LINE);
        assert!(hint.contains("yoink store unlock"), "{hint}");
        assert_eq!(s.activate(&rows[0]), Action::Passwords(Op::Unlock));
        let e = pw::reveal(s.runner().as_ref(), "0", "password").unwrap_err();
        assert!(e.contains("yoink store unlock"), "{e}");
    }

    /// 3.29.0: a GitHub link typed in the main menu opens Repos at its
    /// folder; Left and Backspace go up; Space marks; Ctrl+s opens the
    /// save form in the field; Right picks a choice; Esc gives the field
    /// back.
    #[cfg(unix)]
    #[test]
    fn a_typed_link_opens_repos_at_its_folder_and_the_save_form_takes_the_field() {
        use crate::sources::repos::tests as rt;
        let ctx = egui::Context::default();
        let gh = rt::FakeGh::new("app-repos", rt::axum_routes());
        let (r, _) = rt::source(Some(&gh), None);
        let (mut reg, _, _) = full_registry();
        reg.repos = Some(r);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::Root);
        app.query = "https://github.com/tokio-rs/axum/tree/main/axum/src".into();
        let browse = "Browse tokio-rs/axum/axum/src in Repos";
        app.selected = texts(&app)
            .iter()
            .position(|t| t == browse)
            .expect("the main menu offers the link");
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.open_source(), Some(SourceId::Repos));
        settle_app(&mut app, &ctx, |a| path(a).len() == 3);
        assert_eq!(texts(&app), ["routing/", "lib.rs"]);
        // Left goes up to axum, Backspace (nothing typed) to the top, the
        // folder it came from highlighted.
        key(&mut app, &ctx, Key::ArrowLeft);
        assert_eq!(path(&app).len(), 2);
        assert_eq!(texts(&app)[0], "src/");
        key(&mut app, &ctx, Key::Backspace);
        assert_eq!(path(&app).len(), 1);
        assert_eq!(texts(&app)[app.selected], "axum/");
        // Space marks a file; the footer counts it.
        app.selected = texts(&app).iter().position(|t| t == "Cargo.toml").unwrap();
        key(&mut app, &ctx, Key::Space);
        assert!(
            app.footer_text().starts_with("1 marked"),
            "{}",
            app.footer_text()
        );
        // Ctrl+s: the form, the field its destination (no Ply: Downloads).
        press(&mut app, &ctx, Key::S, Modifiers::CTRL);
        settle_app(&mut app, &ctx, |a| a.mode == Mode::RepoSave);
        assert_eq!(app.query, "~/Downloads");
        assert_eq!(texts(&app)[0], "Save 1 file · 1.6 KB to ~/Downloads");
        assert!(app.footer_text().contains("Left Right choices"));
        key(&mut app, &ctx, Key::ArrowRight);
        assert_eq!(app.query, "~/Downloads/axum");
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(app.mode, Mode::Search);
        assert_eq!(app.query, "");
        assert_eq!(path(&app).len(), 1, "the form went, the level stayed");
        assert!(
            gh.calls().iter().all(|c| c.starts_with("api ")),
            "{:?}",
            gh.calls()
        );
    }

    /// 3.31.1: "once i open the preview pane for git preview. it shows the
    /// file but the cursor goes beyond the screen and the view does not
    /// move" (the user). In a Repos file's preview the view follows the
    /// cursor from the frame it opens on: Down past the last line shown,
    /// Page Down, End, Up past the top, Home. The mouse scrolls it freely
    /// while the cursor stays put.
    #[cfg(unix)]
    #[test]
    fn a_repos_preview_follows_its_cursor_and_the_mouse_scrolls_it_freely() {
        use crate::sources::repos::tests as rt;
        let ctx = egui::Context::default();
        // axum/src/lib.rs, 400 lines long.
        let long: String = (1..=400).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
        let mut routes = vec![(
            "api repos/tokio-rs/axum/contents/axum/src/lib.rs?ref=main \
             -H Accept: application/vnd.github.raw"
                .to_string(),
            rt::Answer::Out(long.into_bytes()),
        )];
        routes.extend(rt::axum_routes());
        let gh = rt::FakeGh::new("app-repos-scroll", routes);
        let (r, _) = rt::source(Some(&gh), None);
        let (mut reg, _, _) = full_registry();
        reg.repos = Some(r);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.monitor = Some(laptop());
        app.enter_view(View::Root);
        app.query = "https://github.com/tokio-rs/axum/tree/main/axum/src".into();
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Browse tokio-rs/axum/axum/src in Repos")
            .expect("the main menu offers the link");
        key(&mut app, &ctx, Key::Enter);
        settle_app(&mut app, &ctx, |a| path(a).len() == 3);
        app.selected = texts(&app).iter().position(|t| t == "lib.rs").unwrap();
        // Each frame at the size the panel last asked for, as the window
        // follows it.
        let live = |app: &mut PluckApp, events: Vec<egui::Event>| {
            let size = app.frame_size.unwrap_or((760.0, 400.0));
            frame_in(app, &ctx, size, events);
        };
        live(&mut app, vec![]);
        live(&mut app, vec![key_event(Key::Enter, Modifiers::NONE)]);
        let t = Instant::now();
        while app.code_view().is_none() && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(5));
            live(&mut app, vec![]);
        }
        let v = |app: &PluckApp| {
            let v = app.json_view().expect("the preview's code view");
            (
                v.cursor(),
                v.cursor_on_screen(),
                v.offset(),
                v.lines_shown(),
            )
        };
        // The frame it opened on: line 1, on screen.
        assert_eq!(app.code_view().unwrap().lines, 400);
        let (cursor, on, ..) = v(&app);
        assert!(cursor == 0 && on, "the first frame: {:?}", v(&app));
        live(&mut app, vec![]);
        let shown = v(&app).3;
        assert!(shown > 5 && shown < 100, "{shown} lines shown");
        let press = |app: &mut PluckApp, k: Key, times: usize| {
            for n in 0..times {
                live(app, vec![key_event(k, Modifiers::NONE)]);
                let (cursor, on, offset, _) = v(app);
                assert!(
                    on,
                    "{k:?} #{}: line {cursor} off screen (offset {offset})",
                    n + 1
                );
            }
        };
        // Down past the last line shown, and well on.
        press(&mut app, Key::ArrowDown, 2 * shown + 5);
        assert_eq!(v(&app).0, 2 * shown + 5);
        assert!(v(&app).2 > 0.0, "the view moved");
        press(&mut app, Key::PageDown, 3);
        press(&mut app, Key::End, 1);
        assert_eq!(v(&app).0, 399);
        // Up past the top of what is shown, then Home.
        press(&mut app, Key::ArrowUp, 2 * shown + 5);
        assert_eq!(v(&app).0, 399 - (2 * shown + 5));
        press(&mut app, Key::PageUp, 2);
        press(&mut app, Key::Home, 1);
        assert_eq!((v(&app).0, v(&app).2), (0, 0.0));
        // The mouse scrolls down; the cursor stays on line 1 and the view
        // is not pulled back to it.
        let area = app.json_view().unwrap().drawn.0;
        let wheel = vec![
            egui::Event::PointerMoved(area.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -600.0),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            },
        ];
        live(&mut app, wheel);
        for _ in 0..30 {
            live(&mut app, vec![]);
        }
        let (cursor, on, scrolled, _) = v(&app);
        assert!(cursor == 0 && scrolled > 100.0, "{:?}", v(&app));
        assert!(!on, "line 1 is above the view now");
        for _ in 0..10 {
            live(&mut app, vec![]);
        }
        assert_eq!(v(&app).2, scrolled, "left where the mouse put it");
        // A key that moves the cursor brings its line back.
        press(&mut app, Key::ArrowDown, 1);
        assert_eq!(v(&app).0, 1);
    }

    /// 3.40.0: "the search is mostly going to be on a single repo and a
    /// word search is fine" (the user). In a repository the field's hint
    /// says what `/` does; `/route_layer` lists the files GitHub's code
    /// search found, the preview pane shows the highlighted one's
    /// fragments, Enter opens the file at the line that matched, Esc comes
    /// back to the results and Esc again gives the tree back as it was.
    #[cfg(unix)]
    #[test]
    fn a_slash_search_in_repos_previews_fragments_opens_at_the_line_and_esc_gives_the_tree_back() {
        use crate::sources::repos::tests as rt;
        let ctx = egui::Context::default();
        let mut routes = vec![
            (
                "api -X GET search/code *".to_string(),
                rt::Answer::Out(
                    include_bytes!("sources/testdata/gh-spec-api-search-code.json").to_vec(),
                ),
            ),
            (
                "api repos/tokio-rs/axum/contents/axum/src/routing/mod.rs?ref=main \
                 -H Accept: application/vnd.github.raw"
                    .to_string(),
                rt::Answer::Out(b"//! Routing\n\nuse x;\n\npub fn route_layer() {}\n".to_vec()),
            ),
        ];
        routes.extend(rt::axum_routes());
        let gh = rt::FakeGh::new("app-repos-code", routes);
        let (r, _) = rt::source(Some(&gh), None);
        let (mut reg, _, _) = full_registry();
        reg.repos = Some(r);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        let t = app
            .registry
            .repos
            .as_ref()
            .unwrap()
            .intern(sources::repos::Target::top("tokio-rs", "axum"));
        app.open_repos_at(t);
        frames_until(&mut app, &ctx, |a| {
            texts(a).first().is_some_and(|x| x == "assets/")
        });
        let hint = super::hint_text(&app.view, &app.registry, app.mode);
        assert!(
            hint.ends_with(" · /word searches inside the files"),
            "{hint}"
        );
        app.selected = texts(&app).iter().position(|x| x == "Cargo.toml").unwrap();
        frame(&mut app, &ctx, vec![]);
        assert!(!app.previewing(), "the tree: no pane");
        type_in(&mut app, &ctx, "/route_layer");
        assert_eq!(texts(&app)[0], "axum/src/routing/mod.rs");
        assert_eq!(app.selected, 0, "a search starts at its first row");
        frame(&mut app, &ctx, vec![]);
        assert!(app.previewing());
        let p = app.preview().expect("the first file's fragments");
        assert!(p.bare);
        assert_eq!((p.symbol.as_str(), p.lines.len()), ("mod.rs", 6));
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        assert_eq!(app.preview().unwrap().symbol, "route_layer.md");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::NONE)],
        );
        // Enter: the file, at the line that matched; no pane over it.
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| a.code_view().is_some());
        assert_eq!(app.code_view().unwrap().hit, 5);
        assert!(!app.previewing());
        // Esc: back to the results, the search as it was.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.query, "/route_layer");
        assert_eq!(texts(&app)[0], "axum/src/routing/mod.rs");
        assert!(app.previewing());
        // Esc again: the tree as it was, the row put back, still in the
        // repository.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.query, "");
        assert_eq!(path(&app), [t]);
        assert_eq!(texts(&app)[app.selected], "Cargo.toml");
        assert!(!app.previewing());
        let calls = gh.calls();
        assert_eq!(
            calls.iter().filter(|c| c.contains("search/code")).count(),
            1,
            "{calls:?}"
        );
        assert!(
            !calls.iter().any(|c| c.ends_with("?recursive=1")),
            "no path list: {calls:?}"
        );
    }

    /// Unreleased: "/timeout" typed on Repos' list (the user's first real
    /// use) searched repository names. Now the list and its highlight stay
    /// as they are, nothing searches names, and after the pause the panel
    /// goes into the highlighted repository with the search; Esc comes
    /// back to the list, the repository still highlighted.
    #[cfg(unix)]
    #[test]
    fn slash_on_the_repos_list_searches_inside_the_highlighted_repository() {
        use crate::sources::repos::tests as rt;
        let ctx = egui::Context::default();
        let mut routes = vec![(
            "api -X GET search/code *".to_string(),
            rt::Answer::Out(
                include_bytes!("sources/testdata/gh-spec-api-search-code.json").to_vec(),
            ),
        )];
        routes.extend(rt::axum_routes());
        let gh = rt::FakeGh::new("app-repos-list", routes);
        let (mut r, _) = rt::source(Some(&gh), None);
        r.set_state(&["rust-lang/cargo".into(), "tokio-rs/axum".into()], "");
        let (mut reg, _, _) = full_registry();
        reg.repos = Some(r);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        app.enter_view(View::open(SourceId::Repos, 0, false));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app), ["rust-lang/cargo", "tokio-rs/axum"]);
        let hint = super::hint_text(&app.view, &app.registry, app.mode);
        assert!(
            hint.ends_with("/word searches inside the highlighted repository"),
            "{hint}"
        );
        app.selected = 1;
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("/route_layer".into())],
        );
        assert_eq!(app.query, "/route_layer");
        assert_eq!(app.selected, 1, "the highlight stays");
        assert_eq!(texts(&app), ["rust-lang/cargo", "tokio-rs/axum"]);
        let t = app
            .registry
            .repos
            .as_ref()
            .unwrap()
            .intern(sources::repos::Target::top("tokio-rs", "axum"));
        frames_until(&mut app, &ctx, |a| {
            path(a) == [t]
                && texts(a)
                    .first()
                    .is_some_and(|x| x == "axum/src/routing/mod.rs")
        });
        assert_eq!(path(&app), [t], "into the highlighted repository");
        assert_eq!(app.query, "/route_layer");
        assert_eq!(texts(&app)[0], "axum/src/routing/mod.rs");
        let calls = gh.calls();
        assert!(
            !calls.iter().any(|c| c.starts_with("search repos")),
            "no repository names searched: {calls:?}"
        );
        assert_eq!(
            calls.iter().filter(|c| c.contains("search/code")).count(),
            1
        );
        // Esc: back to the list as it was.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        assert!(path(&app).is_empty());
        assert_eq!(app.query, "");
        assert_eq!(texts(&app)[app.selected], "tokio-rs/axum");
    }

    /// Where a `/word` search in tokio-rs/axum is answered.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Backend {
        Clone,
        GitHub,
        Copy,
    }

    /// tokio-rs/axum's file every backend finds first: `timeout` (and
    /// GitHub's answer's `route_layer`) on line 5.
    #[cfg(unix)]
    const TIMEOUT_RS: &str = "//! Routing\n\nuse x;\n\npub fn route_layer() {} // timeout\n";

    /// Pluck with Repos on the fake `gh` and fake tools: the list has
    /// rust-lang/cargo and tokio-rs/axum, and `/timeout` in axum is
    /// answered by `b` (a clone on disk, GitHub's code search, or a copy
    /// fetched earlier), each finding axum/src/routing/mod.rs first. Also
    /// axum's target and the temp dir (removed by the caller).
    #[cfg(unix)]
    fn code_app(
        name: &str,
        b: Backend,
    ) -> (
        PluckApp,
        usize,
        std::path::PathBuf,
        crate::sources::repos::tests::FakeGh,
    ) {
        use crate::sources::repos::local::tests::{FakeTool, SHA, exit, ok};
        use crate::sources::repos::tests as rt;
        let root = crate::paths::test_dir(&format!("{name}-root"));
        let mut routes = vec![
            (
                "api -X GET search/code *".to_string(),
                rt::Answer::Out(
                    include_bytes!("sources/testdata/gh-spec-api-search-code.json").to_vec(),
                ),
            ),
            (
                "api repos/tokio-rs/axum/contents/axum/src/routing/mod.rs?ref=main \
                 -H Accept: application/vnd.github.raw"
                    .to_string(),
                rt::Answer::Out(TIMEOUT_RS.as_bytes().to_vec()),
            ),
        ];
        routes.extend(rt::axum_routes());
        let gh = rt::FakeGh::new(&format!("{name}-gh"), routes);
        let (mut r, _) = rt::source(Some(&gh), None);
        r.set_state(&["rust-lang/cargo".into(), "tokio-rs/axum".into()], "");
        let grep = FakeTool::new(|a| {
            let d = a.last().unwrap().clone();
            ok(&format!(
                "{d}/axum/src/routing/mod.rs\x005:pub fn timeout() {{}}\n\
                 {d}/axum/src/lib.rs\x002:// timeout\n"
            ))
        });
        let mut tools = crate::sources::repos::local::Tools {
            git: None,
            tar: Some(crate::sources::repos::local::tests::fake_tar(
                crate::sources::repos::local::tests::NAMES,
            )),
            grep: Some(grep),
            cache: Some(root.join("cache")),
        };
        match b {
            Backend::Clone => {
                let clone = root.join("roots/axum");
                std::fs::create_dir_all(clone.join(".git")).unwrap();
                std::fs::write(
                    clone.join(".git/config"),
                    "[remote \"origin\"]\n\turl = git@github.com:tokio-rs/axum.git\n",
                )
                .unwrap();
                r.set_github("", &[root.join("roots").display().to_string()]);
                let git = FakeTool::new(|a| {
                    match (a.get(2).map(String::as_str), a.get(4).map(String::as_str)) {
                        (Some("rev-parse"), _) => ok(&format!("{SHA}\n")),
                        (_, Some("grep")) => ok(&format!(
                            "{SHA}:axum/src/routing/mod.rs\x005\x00pub fn timeout() {{}}\n\
                             {SHA}:axum/src/lib.rs\x002\x00// timeout\n"
                        )),
                        (Some("cat-file"), _) => ok(TIMEOUT_RS),
                        _ => exit(128, "fatal: what?"),
                    }
                });
                tools.git = Some(git);
            }
            Backend::GitHub => {}
            Backend::Copy => {
                let copy = root.join("cache/github.com/tokio-rs/axum").join(SHA);
                std::fs::create_dir_all(copy.join("axum/src/routing")).unwrap();
                std::fs::write(copy.join("axum/src/routing/mod.rs"), TIMEOUT_RS).unwrap();
                std::fs::write(copy.join("axum/src/lib.rs"), "\n// timeout\n").unwrap();
            }
        }
        r.set_tools(tools);
        let t = r.intern(sources::repos::Target::top("tokio-rs", "axum"));
        let (mut reg, _, _) = full_registry();
        reg.repos = Some(r);
        let mut app = PluckApp::for_test(reg);
        app.visible = true;
        (app, t, root, gh)
    }

    /// Frames for a while (`d`), as the panel draws them while the user
    /// looks at it.
    #[cfg(unix)]
    fn frames_for(app: &mut PluckApp, ctx: &egui::Context, d: Duration) {
        let t = Instant::now();
        while t.elapsed() < d {
            frame(app, ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// `/timeout` typed a key at a time, a frame per key, as the user types.
    #[cfg(unix)]
    fn type_slowly(app: &mut PluckApp, ctx: &egui::Context, text: &str) {
        for c in text.chars() {
            frame(app, ctx, vec![egui::Event::Text(c.to_string())]);
            frames_for(app, ctx, Duration::from_millis(40));
        }
        assert_eq!(app.query, text);
    }

    /// The level shows the search's files as a list: the first highlighted,
    /// the preview pane showing its lines, no file opened over it.
    #[cfg(unix)]
    fn assert_results_list(app: &PluckApp, t: usize, b: Backend, how: &str) {
        assert_eq!(path(app), [t], "{b:?} {how}: in axum");
        assert_eq!(app.query, "/timeout", "{b:?} {how}");
        assert_eq!(
            texts(app)[0],
            "axum/src/routing/mod.rs",
            "{b:?} {how}: {:?}",
            texts(app)
        );
        assert!(
            app.detail.is_none(),
            "{b:?} {how}: a file opened over the results ({:?})",
            app.detail
        );
        assert!(app.code_view().is_none(), "{b:?} {how}: no code view");
        assert_eq!(app.selected, 0, "{b:?} {how}: the first file highlighted");
        assert!(app.previewing(), "{b:?} {how}: the pane shows its lines");
        assert_eq!(
            app.preview().map(|p| p.symbol.clone()).as_deref(),
            Some("mod.rs"),
            "{b:?} {how}"
        );
    }

    /// When the user's Enter comes after typing `/timeout`.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Enter {
        /// No Enter: the search runs by itself after the pause.
        Never,
        /// At once, before the pause is over.
        Early,
        /// Once the files are in (a clone answers at once).
        Late,
    }

    /// `/timeout` typed where the panel is, then the user's Enter (`e`),
    /// then the files left on screen a while.
    #[cfg(unix)]
    fn search_timeout(app: &mut PluckApp, ctx: &egui::Context, t: usize, e: Enter) {
        type_slowly(app, ctx, "/timeout");
        let landed = |a: &PluckApp| {
            path(a) == [t]
                && texts(a)
                    .first()
                    .is_some_and(|x| x == "axum/src/routing/mod.rs")
        };
        match e {
            Enter::Never => frames_until(app, ctx, landed),
            Enter::Early => {
                frame(app, ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
                frames_until(app, ctx, landed);
            }
            Enter::Late => {
                frames_until(app, ctx, landed);
                frames_for(app, ctx, Duration::from_millis(100));
                frame(app, ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            }
        }
        frames_for(app, ctx, Duration::from_millis(500));
    }

    /// Unreleased: "code search searching timeout should show the list of
    /// files it found but it jumps to the first location. if i escape from
    /// it then i get the right view" (the user, Pluck 3.42.0). `/timeout`
    /// on Repos' list, tokio-rs/axum highlighted, for each way a search is
    /// answered (a clone, GitHub, a fetched copy) and with the user's Enter
    /// never, before the pause is over, or once the files are in: the
    /// panel goes into axum and the files land as a list (the first
    /// highlighted, its lines in the pane, no file opened). Before, the
    /// Enter once the files were in opened the first file, and the early
    /// one went into axum's tree with the search dropped. Esc goes back to
    /// the list, axum highlighted.
    #[cfg(unix)]
    #[test]
    fn slash_on_the_list_lands_on_the_files_found_not_the_first_file() {
        let ctx = egui::Context::default();
        for b in [Backend::Clone, Backend::GitHub, Backend::Copy] {
            for e in [Enter::Never, Enter::Early, Enter::Late] {
                let name = format!("app-list-lands-{b:?}-{e:?}");
                let (mut app, t, root, gh) = code_app(&name, b);
                let how = format!("from the list, Enter {e:?}");
                app.enter_view(View::open(SourceId::Repos, 0, false));
                frames_until(&mut app, &ctx, |a| {
                    texts(a).contains(&"tokio-rs/axum".to_string())
                });
                app.selected = texts(&app)
                    .iter()
                    .position(|x| x == "tokio-rs/axum")
                    .unwrap();
                frame(&mut app, &ctx, vec![]);
                search_timeout(&mut app, &ctx, t, e);
                assert_results_list(&app, t, b, &how);
                // Down and Up move over the files; nothing opens.
                frame(
                    &mut app,
                    &ctx,
                    vec![key_event(Key::ArrowDown, Modifiers::NONE)],
                );
                frame(&mut app, &ctx, vec![]);
                assert_eq!(app.selected, 1, "{b:?} {how}");
                assert!(app.detail.is_none(), "{b:?} {how}");
                frame(
                    &mut app,
                    &ctx,
                    vec![key_event(Key::ArrowUp, Modifiers::NONE)],
                );
                frame(&mut app, &ctx, vec![]);
                assert_results_list(&app, t, b, &format!("{how}, Down and Up"));
                let n = gh
                    .calls()
                    .iter()
                    .filter(|c| c.contains("search/code"))
                    .count();
                let want = usize::from(b == Backend::GitHub);
                assert_eq!(n, want, "{b:?} {how}: GitHub searched {n} times");
                // Esc: the list, axum highlighted.
                frame(
                    &mut app,
                    &ctx,
                    vec![key_event(Key::Escape, Modifiers::NONE)],
                );
                frame(&mut app, &ctx, vec![]);
                assert!(path(&app).is_empty(), "{b:?} {how}: back on the list");
                assert_eq!(app.query, "", "{b:?} {how}");
                assert_eq!(texts(&app)[app.selected], "tokio-rs/axum", "{b:?} {how}");
                assert!(app.detail.is_none(), "{b:?} {how}");
                std::fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    /// The same typed inside axum (its tree shown, Cargo.toml highlighted):
    /// the files land as a list for each backend and each Enter (the
    /// early one starts the search at once); Esc gives the tree back,
    /// Cargo.toml highlighted.
    #[cfg(unix)]
    #[test]
    fn slash_inside_a_repository_lands_on_the_files_found_not_the_first_file() {
        let ctx = egui::Context::default();
        for b in [Backend::Clone, Backend::GitHub, Backend::Copy] {
            for e in [Enter::Never, Enter::Early, Enter::Late] {
                let name = format!("app-repo-lands-{b:?}-{e:?}");
                let (mut app, t, root, _gh) = code_app(&name, b);
                let how = format!("inside axum, Enter {e:?}");
                app.open_repos_at(t);
                frames_until(&mut app, &ctx, |a| {
                    texts(a).first().is_some_and(|x| x == "assets/")
                });
                app.selected = texts(&app).iter().position(|x| x == "Cargo.toml").unwrap();
                frame(&mut app, &ctx, vec![]);
                search_timeout(&mut app, &ctx, t, e);
                assert_results_list(&app, t, b, &how);
                frame(
                    &mut app,
                    &ctx,
                    vec![key_event(Key::Escape, Modifiers::NONE)],
                );
                frame(&mut app, &ctx, vec![]);
                assert_eq!(path(&app), [t], "{b:?} {how}: still in axum");
                assert_eq!(app.query, "", "{b:?} {how}");
                assert_eq!(texts(&app)[app.selected], "Cargo.toml", "{b:?} {how}");
                assert!(app.detail.is_none(), "{b:?} {how}");
                std::fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    /// The round trip: `/timeout` on the list and the user's Enter leave
    /// the files as a list; Enter again opens the first at its line; Esc
    /// comes back to the SAME list, that row still highlighted and the
    /// search intact (asked once); Enter opens it again at once. Down to
    /// the second, Enter opens it, Esc: back on the second. Esc again:
    /// Repos' list, axum highlighted. For each backend.
    #[cfg(unix)]
    #[test]
    fn enter_on_a_file_found_and_esc_come_back_to_the_same_files() {
        let ctx = egui::Context::default();
        for b in [Backend::Clone, Backend::GitHub, Backend::Copy] {
            let (mut app, t, root, gh) = code_app(&format!("app-roundtrip-{b:?}"), b);
            app.enter_view(View::open(SourceId::Repos, 0, false));
            frames_until(&mut app, &ctx, |a| {
                texts(a).contains(&"tokio-rs/axum".to_string())
            });
            app.selected = texts(&app)
                .iter()
                .position(|x| x == "tokio-rs/axum")
                .unwrap();
            frame(&mut app, &ctx, vec![]);
            search_timeout(&mut app, &ctx, t, Enter::Late);
            assert_results_list(&app, t, b, "after the Enter that ended the typing");
            assert_eq!(
                app.status.as_ref().map(|s| s.0.as_str()),
                Some(sources::repos::ENTER_AGAIN),
                "{b:?}: the footer says what the next Enter does"
            );
            let files = texts(&app);
            // Enter again: the first file, at the line that matched.
            frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            frames_until(&mut app, &ctx, |a| a.code_view().is_some());
            assert_eq!(app.code_view().unwrap().hit, 5, "{b:?}");
            assert!(!app.previewing(), "{b:?}");
            let back = |app: &mut PluckApp, row: usize| {
                frame(app, &ctx, vec![key_event(Key::Escape, Modifiers::NONE)]);
                frames_for(app, &ctx, Duration::from_millis(300));
                assert!(app.detail.is_none(), "{b:?}: the file closed");
                assert_eq!(path(app), [t], "{b:?}: still in axum");
                assert_eq!(app.query, "/timeout", "{b:?}: the search intact");
                assert_eq!(texts(app), files, "{b:?}: the same files");
                assert_eq!(app.selected, row, "{b:?}: the same row");
                assert!(app.previewing(), "{b:?}");
            };
            back(&mut app, 0);
            // Enter opens it again at once (the list was seen).
            frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            frames_until(&mut app, &ctx, |a| a.code_view().is_some());
            assert_eq!(app.code_view().unwrap().hit, 5, "{b:?}");
            back(&mut app, 0);
            // The second file: Down, Enter opens it, Esc: back on it.
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowDown, Modifiers::NONE)],
            );
            frame(&mut app, &ctx, vec![]);
            assert_eq!(app.selected, 1, "{b:?}");
            frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            frames_until(&mut app, &ctx, |a| a.detail.is_some());
            assert!(app.detail.is_some(), "{b:?}: the second file opened");
            frames_for(&mut app, &ctx, Duration::from_millis(200));
            back(&mut app, 1);
            if b == Backend::GitHub {
                let n = gh
                    .calls()
                    .iter()
                    .filter(|c| c.contains("search/code"))
                    .count();
                assert_eq!(n, 1, "{b:?}: searched once");
            }
            // Esc again: Repos' list, axum highlighted.
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::Escape, Modifiers::NONE)],
            );
            frame(&mut app, &ctx, vec![]);
            assert!(path(&app).is_empty(), "{b:?}");
            assert_eq!(texts(&app)[app.selected], "tokio-rs/axum", "{b:?}");
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    /// 3.31.1: the JSON viewer is the same view (`draw_json`) and had the
    /// same fault; its cursor stays on screen too.
    #[test]
    fn the_json_viewer_follows_its_cursor_too() {
        let ctx = egui::Context::default();
        let (mut app, _f) = json_clipboard_app();
        let body: Vec<String> = (0..200).map(|i| format!("\"k{i}\": {i}")).collect();
        app.registry.clipboard = ClipboardSource::new(Snapshot {
            items: vec![text_item(9, &format!("{{{}}}", body.join(",")))],
            secrets: Vec::new(),
        });
        app.monitor = Some(laptop());
        let live = |app: &mut PluckApp, events: Vec<egui::Event>| {
            let size = app.frame_size.unwrap_or((760.0, 400.0));
            frame_in(app, &ctx, size, events);
        };
        live(&mut app, vec![]);
        live(&mut app, vec![key_event(Key::O, Modifiers::CTRL)]);
        live(&mut app, vec![]);
        let on = |app: &PluckApp| app.json_view().unwrap().cursor_on_screen();
        assert!(on(&app));
        for k in [Key::ArrowDown; 80]
            .into_iter()
            .chain([Key::PageDown, Key::End])
            .chain([Key::ArrowUp; 80])
            .chain([Key::Home])
        {
            live(&mut app, vec![key_event(k, Modifiers::NONE)]);
            let v = app.json_view().unwrap();
            assert!(on(&app), "{k:?}: line {} off screen", v.cursor());
        }
    }

    #[test]
    fn groups_list_their_members_in_order_and_hide_when_empty() {
        let (reg, _, _) = full_registry();
        let g = |reg: &Registry, id| menu_texts(&root::group_rows(reg, id, ""));
        assert_eq!(
            g(&reg, GroupId::Code),
            [
                "Repos",
                "Folders",
                "Search code",
                "Ask",
                "Knowledge notes",
                "Open editor"
            ]
        );
        assert_eq!(g(&reg, GroupId::Data), ["Cloud", "Databases", "HTTP"]);
        assert_eq!(
            g(&reg, GroupId::Run),
            ["Projects", "Containers", "Artifacts"]
        );
        assert_eq!(
            g(&reg, GroupId::System),
            ["Windows", "Processes", "Keys", "Settings", "Check tools"]
        );
        // A member whose tool is missing is absent; a group with none is
        // hidden.
        let mut some = registry();
        some.menu = None;
        let (i, _) = crate::sources::issei::tests::fake();
        some.issei = Some(i);
        assert_eq!(g(&some, GroupId::Run), ["Projects"]);
        assert_eq!(g(&some, GroupId::System), ["Processes", "Settings"]);
        let root = menu_texts(&super::root_rows(&some, ""));
        assert_eq!(root, ["Clipboard", "Notes", "Run", "System"]);
        assert!(!root.contains(&"Code".to_string()), "no Kludge: no Code");
        // The hotkey's group sizes from detection too.
        // Unreleased: Folders is a sixth.
        assert_eq!(root::group_len_on_show(|_| true, GroupId::Code), 6);
    }

    #[test]
    fn back_from_kludge_at_cloud_goes_to_data_and_cloud_then_the_root() {
        let ctx = egui::Context::default();
        let (reg, _, _) = full_registry();
        for back in [Key::ArrowLeft, Key::Escape] {
            let mut app = PluckApp::for_test(registry_clone(&reg));
            app.enter_view(View::Root);
            app.selected = texts(&app)
                .iter()
                .position(|t| t == "Data & cloud")
                .unwrap();
            key(&mut app, &ctx, Key::Enter);
            key(&mut app, &ctx, Key::Enter); // Cloud
            assert_eq!(app.open_source(), Some(SourceId::Kludge));
            settle_app(&mut app, &ctx, |a| {
                texts(a).len() > 3
                    && super::hint_text(&a.view, &a.registry, a.mode).ends_with("(local)")
            });
            assert_eq!(
                texts(&app)[..5],
                ["S3", "DynamoDB", "Valkey", "Vault", "Account"]
            );
            assert_eq!(
                super::hint_text(&app.view, &app.registry, app.mode),
                "Search Cloud (local)"
            );
            key(&mut app, &ctx, back);
            assert_eq!(
                app.view,
                View::Group {
                    id: GroupId::Data,
                    from_root: true
                },
                "{back:?}: Data & cloud, never Kludge's old top"
            );
            assert_eq!(texts(&app)[app.selected], "Cloud");
            key(&mut app, &ctx, back);
            assert_eq!(app.view, View::Root);
            assert_eq!(texts(&app)[app.selected], "Data & cloud");
            key(&mut app, &ctx, back);
            if back == Key::Escape {
                assert!(!app.visible, "Esc closes at the root");
            } else {
                assert!(app.visible, "Left does nothing at the root");
            }
        }
        // Check tools: its view at once; Esc back to System.
        let mut app = PluckApp::for_test(registry_clone(&reg));
        app.enter_view(View::Group {
            id: GroupId::System,
            from_root: true,
        });
        app.selected = texts(&app).iter().position(|t| t == "Check tools").unwrap();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(
            app.detail_content().map(|d| d.title).as_deref(),
            Some("Check tools")
        );
        key(&mut app, &ctx, Key::Escape);
        assert!(matches!(
            app.view,
            View::Group {
                id: GroupId::System,
                ..
            }
        ));
    }

    /// A registry like `reg`, built again (sources are not Clone).
    fn registry_clone(_reg: &Registry) -> Registry {
        full_registry().0
    }

    #[test]
    fn aliases_find_entries_by_product_and_synonym() {
        let (reg, _, _) = full_registry();
        let menu = |q: &str| {
            menu_texts(
                &super::root_rows(&reg, q)
                    .into_iter()
                    .filter(|r| matches!(r, Row::Menu { .. }))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            menu("kludge"),
            ["Code · kludge", "Cloud · kludge", "Databases · kludge"]
        );
        assert_eq!(menu("issei"), ["Projects · issei"]);
        assert_eq!(menu("tatami"), ["Windows · tatami"]);
        // Unreleased: Folders by its git words.
        assert_eq!(menu("stash"), ["Folders · stash"]);
        assert!(
            menu("git").iter().any(|m| m == "Folders · git"),
            "{:?}",
            menu("git")
        );
        assert_eq!(menu("ermine"), ["Browser · ermine"]);
        assert_eq!(menu("aws"), ["Cloud · aws"]);
        assert_eq!(menu("artifactory"), ["Artifacts · artifactory"]);
        // A label match shows no alias.
        assert_eq!(menu("cloud")[..2], ["Data & cloud", "Cloud"]);
        // Enter on an alias hit opens the entry, its group above it.
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(full_registry().0);
        app.enter_view(View::Root);
        app.query = "issei".into();
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.open_source(), Some(SourceId::Issei));
        key(&mut app, &ctx, Key::Escape);
        assert!(matches!(
            app.view,
            View::Group {
                id: GroupId::Run,
                ..
            }
        ));
    }

    #[test]
    fn root_search_ends_with_a_search_row_per_engine_from_two_characters() {
        let (mut reg, cli, _) = full_registry();
        let rows = super::root_rows(&reg, "ab");
        let last = rows.last().unwrap();
        assert!(
            matches!(last, Row::Node { text, source: SourceId::Browser, .. } if text == "Search Google: ab"),
            "{last:?}"
        );
        assert_eq!(root_prefix(&reg, last), None, "it says what it is");
        assert!(
            !super::root_rows(&reg, "a").iter().any(|r| matches!(
                r,
                Row::Node {
                    source: SourceId::Browser,
                    ..
                }
            )),
            "one character: none"
        );
        // Confluence configured: a second row, last.
        reg.browser.as_mut().unwrap().set_engines(&[
            crate::config::Engine::google(),
            crate::config::Engine {
                name: "Confluence".into(),
                url: "https://wiki.work.example/dosearchsite.action?queryString={}".into(),
            },
        ]);
        let rows = super::root_rows(&reg, "Release Notes");
        let n = rows.len();
        let t: Vec<String> = rows[n - 2..]
            .iter()
            .map(|r| match r {
                Row::Node { text, .. } => text.clone(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            t,
            [
                "Search Google: Release Notes",
                "Search Confluence: Release Notes"
            ]
        );
        assert!(matches!(
            root_action(&reg, &rows[n - 1]),
            Action::Browser(sources::browser::Op::Search { ref url, to: Where::Tab })
                if url == "https://wiki.work.example/dosearchsite.action?queryString=Release%20Notes"
        ),);
        assert!(
            cli.calls.lock().unwrap().is_empty(),
            "a search row runs nothing"
        );
    }

    #[test]
    fn the_root_lists_bookmarks_once_and_shift_enter_opens_a_pane() {
        let ctx = egui::Context::default();
        let (reg, cli, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::Root);
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        // 3.27.0: showing the root with Ermine running reads its
        // bookmarks, once, and (3.28.0) its tabs; nothing else.
        let marks = argv_of(&[&["--json", "bookmarks"], &["--json", "tabs"]]);
        assert_eq!(ermine_calls(&cli), marks, "showing the root");
        // Typing: the search rows, still no call until Enter.
        frame(&mut app, &ctx, vec![egui::Event::Text("ab".into())]);
        assert_eq!(ermine_calls(&cli), marks);
        // The root's hits include processes (3.31.3: the test registry's
        // fakes, no `ps`); take the search row by its text.
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Search Google: ab")
            .unwrap();
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Enter, Modifiers::SHIFT)],
        );
        assert!(!app.visible, "an action hides the panel");
        let t = Instant::now();
        while cli.calls.lock().unwrap().len() < 3 && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            cli.calls.lock().unwrap()[2],
            ["pane-open", "https://www.google.com/search?q=ab"]
        );
    }

    /// 3.35.0 (Design 9b): Space on the main menu's empty search lists
    /// the jump keys; a letter opens its entry at any depth (DynamoDB is
    /// Data & cloud › Cloud › DynamoDB); Esc leaves; Space in typed text
    /// is a space; a letter changed in `jump_keys` is the one that works;
    /// the launcher's chord again on the menu starts it too.
    #[test]
    fn space_on_the_empty_menu_shows_jump_keys_and_a_letter_opens_its_entry() {
        let ctx = egui::Context::default();
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        let space = || {
            vec![
                key_event(Key::Space, Modifiers::NONE),
                egui::Event::Text(" ".into()),
            ]
        };
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, space());
        assert!(app.jump, "Space with nothing typed");
        assert_eq!(app.query, "", "the space never reaches the field");
        let shown = texts(&app);
        for want in [
            "b Browser",
            "g Google search",
            "k Passwords",
            "h HTTP",
            "d DynamoDB",
            "s S3",
            "r Valkey",
            "n Notes",
            "o Processes",
        ] {
            assert!(shown.contains(&want.to_string()), "{want}: {shown:?}");
        }
        assert!(
            !shown.iter().any(|t| t.contains("Confluence")),
            "no Confluence engine set up: no letter"
        );
        assert!(app.footer_text().contains("Esc leave"));
        // d: DynamoDB, two levels down, from its group.
        frame(&mut app, &ctx, vec![egui::Event::Text("d".into())]);
        assert!(!app.jump);
        assert_eq!(app.open_source(), Some(SourceId::Kludge));
        let crumbs = app
            .registry
            .get(SourceId::Kludge)
            .unwrap()
            .crumbs(&path(&app));
        assert_eq!(
            crumbs.last().map(String::as_str),
            Some("DynamoDB"),
            "{crumbs:?}"
        );
        assert_eq!(app.query, "", "the letter is not typed");
        // k: Passwords.
        app.enter_view(View::Root);
        frame(&mut app, &ctx, space());
        frame(&mut app, &ctx, vec![egui::Event::Text("k".into())]);
        assert_eq!(app.open_source(), Some(SourceId::Passwords));
        // Esc leaves jump mode, the menu stays.
        app.enter_view(View::Root);
        frame(&mut app, &ctx, space());
        assert!(app.jump);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(!app.jump);
        assert_eq!(app.view, View::Root);
        assert!(app.visible, "Esc left jump mode, not the panel");
        // Space after typed text is a space.
        frame(&mut app, &ctx, vec![egui::Event::Text("ab".into())]);
        frame(&mut app, &ctx, space());
        assert!(!app.jump);
        assert_eq!(app.query, "ab ");
        // A changed letter: DynamoDB on y; d is nobody's now.
        app.cfg.jump_keys.insert("dynamodb".into(), "y".into());
        app.query.clear();
        app.enter_view(View::Root);
        frame(&mut app, &ctx, space());
        assert!(texts(&app).contains(&"y DynamoDB".to_string()));
        frame(&mut app, &ctx, vec![egui::Event::Text("d".into())]);
        assert!(app.jump, "d opens nothing now");
        assert_eq!(app.view, View::Root);
        frame(&mut app, &ctx, vec![egui::Event::Text("y".into())]);
        assert_eq!(app.open_source(), Some(SourceId::Kludge));
        // The launcher's chord again, on the menu with nothing typed.
        app.enter_view(View::Root);
        app.visible = true;
        app.focused = true;
        app.handle_event(&ctx, Event::ShowMenu);
        assert!(app.jump);
        // Enter on a highlighted jump row opens it too.
        app.selected = texts(&app).iter().position(|t| t == "n Notes").unwrap();
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.open_source(), Some(SourceId::Notes));
    }

    /// 3.47.0 (plan `docs/plans/batch-1209.md`, P1): "can we put that on
    /// the footer that space is there as well". The main menu's footer
    /// names `Space` while nothing is typed, not once something is (a
    /// space is then a space), and in jump mode says what to do next; a
    /// group, where `Space` works too, says so as well; no glyph.
    #[test]
    fn the_menus_footer_names_space_until_something_is_typed() {
        let ctx = egui::Context::default();
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        // Past the 3.22.0 note, which the first menu shows once instead.
        app.cfg.seen_menu_322 = true;
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        let empty = app.footer_text();
        assert_eq!(
            empty,
            "Enter open   Space jump keys   Ctrl+, settings   Esc"
        );
        // Typed: the hint goes, and Space is text.
        frame(&mut app, &ctx, vec![egui::Event::Text("no".into())]);
        assert_eq!(app.query, "no");
        let typed = app.footer_text();
        assert_eq!(typed, "Enter open   Ctrl+, settings   Esc");
        frame(
            &mut app,
            &ctx,
            vec![
                key_event(Key::Space, Modifiers::NONE),
                egui::Event::Text(" ".into()),
            ],
        );
        assert_eq!(app.query, "no ");
        assert!(!app.jump);
        assert!(
            !app.footer_text().contains("Space"),
            "{}",
            app.footer_text()
        );
        // Cleared: back.
        app.query.clear();
        assert_eq!(app.footer_text(), empty);
        // Jump mode: what to do next, and nothing about Space.
        frame(
            &mut app,
            &ctx,
            vec![
                key_event(Key::Space, Modifiers::NONE),
                egui::Event::Text(" ".into()),
            ],
        );
        assert!(app.jump);
        let jump = app.footer_text();
        assert_eq!(jump, "a letter opens it   Up Down Enter   Esc leave");
        // Esc leaves: the hint is back.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(!app.jump);
        assert_eq!(app.footer_text(), empty);
        // A group: Space starts jump mode there too, so it is named.
        app.enter_view(View::Group {
            id: GroupId::Data,
            from_root: true,
        });
        assert_eq!(
            app.footer_text(),
            "Enter open   Space jump keys   Ctrl+, settings   Left back   Esc"
        );
        // A source's list: Space is its own (or text), never named.
        app.enter_view(View::open(SourceId::Notes, 0, true));
        assert!(
            !app.footer_text().contains("Space"),
            "{}",
            app.footer_text()
        );
        for s in [&empty, &typed, &jump] {
            assert!(s.is_ascii(), "{s}");
            assert!(!s.chars().any(|c| GLYPHS.contains(&c)), "{s}");
        }
    }

    /// g: Browser with Google's search row first and the field saying so.
    #[test]
    fn the_google_jump_puts_its_search_first() {
        let ctx = egui::Context::default();
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![
                key_event(Key::Space, Modifiers::NONE),
                egui::Event::Text(" ".into()),
            ],
        );
        frame(&mut app, &ctx, vec![egui::Event::Text("g".into())]);
        assert_eq!(app.open_source(), Some(SourceId::Browser));
        assert!(
            app.registry
                .browser
                .as_ref()
                .unwrap()
                .search_hint()
                .starts_with("Search Google")
        );
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("docs.rs/serde".into())],
        );
        assert_eq!(texts(&app)[0], "Search Google: docs.rs/serde");
    }

    fn argv_of(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|c| c.iter().map(|a| a.to_string()).collect())
            .collect()
    }

    /// The Browser by its hotkey, frames run until Ermine's features,
    /// (3.27.0) its bookmarks and (3.28.0) its tabs were read: one `--json
    /// version`, one `--json bookmarks`, one `--json tabs`.
    fn browser_app(private_tabs: bool) -> (PluckApp, Arc<FakeCli>, egui::Context) {
        let ctx = egui::Context::default();
        let (reg, cli, _) = full_registry();
        cli.private_tabs
            .store(private_tabs, std::sync::atomic::Ordering::Relaxed);
        let mut app = PluckApp::for_test(reg);
        app.visible = false;
        app.handle_event(&ctx, crate::Event::ShowBrowser);
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            frame(&mut app, &ctx, vec![]);
            if cli.calls.lock().unwrap().len() >= 3 {
                std::thread::sleep(Duration::from_millis(20));
                frame(&mut app, &ctx, vec![]);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            ermine_calls(&cli),
            [
                ["--json", "bookmarks"],
                ["--json", "tabs"],
                ["--json", "version"]
            ]
        );
        (app, cli, ctx)
    }

    /// The `ermine-cli` calls so far, sorted (listings on threads end in
    /// any order).
    fn ermine_calls(cli: &FakeCli) -> Vec<Vec<String>> {
        let mut v = cli.calls.lock().unwrap().clone();
        v.sort();
        v
    }

    #[test]
    fn in_browser_ctrl_enter_opens_private_and_the_footer_says_the_keys() {
        let (mut app, cli, ctx) = browser_app(true);
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "type: tabs, bookmarks, PRs, PROJ-12, @user, words"
        );
        // 3.28.0: the top is the jump list, then Pull requests, Bookmarks
        // and New tab.
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().map(String::as_str) == Some("t1   Example Docs · docs.example.com")
        });
        assert_eq!(
            texts(&app),
            [
                "t1   Example Docs · docs.example.com",
                "t2   Issue 42 · tracker.example.org",
                "t2.1 Issue 42 · tracker.example.org",
                "t2.2 Build log · ci.example.org",
                "t3   Start page · start.example.net",
                "(──)",
                "Pull requests",
                "Bookmarks",
                "New tab"
            ]
        );
        assert!(
            sources::browser::top_len_on_show() <= 5,
            "the show path sizes for it"
        );
        app.selected = 8;
        let footer = app.footer_text();
        assert!(
            footer.starts_with("Enter new tab   Shift+Enter new pane   Ctrl+Enter private"),
            "{footer}"
        );
        // Ctrl+Enter on a tab: Enter only there, said in the footer.
        app.selected = 0;
        assert!(
            app.footer_text().starts_with("Enter go to it"),
            "{}",
            app.footer_text()
        );
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        assert!(app.visible);
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("Ctrl+Enter does nothing here: Enter goes to it")
        );
        assert!(
            !cli.calls.lock().unwrap().iter().any(|c| c[0] == "focus"),
            "nothing ran"
        );
        // Typed words: the search row; Ctrl+Enter, a private tab.
        app.query = "rust".into();
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app)[0], "Search Google: rust");
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        assert!(!app.visible, "an action hides the panel");
        let t = Instant::now();
        let private = || {
            cli.calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c == &["open", "https://www.google.com/search?q=rust", "--private"])
        };
        while !private() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(private(), "{:?}", cli.calls.lock().unwrap());
    }

    #[test]
    fn in_browser_ctrl_enter_on_a_page_with_an_older_ermine_says_so_and_runs_nothing() {
        let (mut app, cli, ctx) = browser_app(false);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("docs.rs/serde".into())],
        );
        assert_eq!(
            texts(&app)[..2],
            ["Open: docs.rs/serde", "Search Google: docs.rs/serde"]
        );
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::CTRL)]);
        assert!(app.visible);
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some(crate::sources::browser::NEEDS_NEWER)
        );
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            ermine_calls(&cli),
            [
                ["--json", "bookmarks"],
                ["--json", "tabs"],
                ["--json", "version"]
            ],
            "only the version, the bookmarks and the tabs read"
        );
    }

    /// 3.41.0: the Browser on a fake Ermine 3.9 that answers the text
    /// calls with `results` and `summary`, text results on, shown and
    /// settled; "rust lifetimes" typed.
    fn text_app(results: &str, summary: &str) -> (PluckApp, Arc<FakeCli>, egui::Context) {
        let ctx = egui::Context::default();
        let (mut reg, cli, _) = full_registry();
        *cli.search.lock().unwrap() = Some((results.to_string(), summary.to_string()));
        reg.browser.as_mut().unwrap().set_text_results(true, 640);
        let mut app = PluckApp::for_test(reg);
        app.visible = false;
        app.handle_event(&ctx, crate::Event::ShowBrowser);
        let t = Instant::now();
        while cli.calls.lock().unwrap().len() < 3 && t.elapsed() < Duration::from_secs(2) {
            frame(&mut app, &ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("rust lifetimes".into())],
        );
        (app, cli, ctx)
    }

    const TEXT_RESULTS: &str = r#"{"id":4,"status":"ok","results":[{"title":"Validating References with Lifetimes","url":"https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html","site":"doc.rust-lang.org","snippet":"Lifetimes are another kind of generic."}],"summary":null,"summary_pending":true}"#;

    /// The text painted right of `x` in one frame of a `size` panel, line
    /// by line (galleys sorted by position, those on one baseline joined):
    /// what the preview pane shows, read off egui's shapes.
    fn painted_right_of(
        app: &mut PluckApp,
        ctx: &egui::Context,
        size: egui::Vec2,
        x: f32,
    ) -> Vec<String> {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        out.textures_delta.clear();
        let mut texts: Vec<(f32, f32, String)> = Vec::new();
        fn walk(s: &egui::Shape, x: f32, out: &mut Vec<(f32, f32, String)>) {
            match s {
                egui::Shape::Text(t) if t.pos.x >= x => {
                    for row in &t.galley.rows {
                        let y = t.pos.y + row.pos.y;
                        out.push((y, t.pos.x + row.pos.x, row.text()));
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, x, out)),
                _ => {}
            }
        }
        for c in &out.shapes {
            walk(&c.shape, x, &mut texts);
        }
        texts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut lines: Vec<(f32, String)> = Vec::new();
        for (y, _, t) in texts {
            match lines.last_mut() {
                Some((ly, l)) if (y - *ly).abs() < 3.0 => l.push_str(&t),
                _ => lines.push((y, t)),
            }
        }
        lines.into_iter().map(|(_, l)| l).collect()
    }

    /// 3.44.1: answers that come only with `search.summary` (the user's
    /// "eiffel tower": the results were answered before the side panel was
    /// parsed) join the level and the pane.
    #[test]
    fn in_browser_answers_that_come_only_with_the_summary_show() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("sources/testdata/search-answers-2026-12.json"))
                .unwrap();
        let summary = serde_json::json!({
            "id": 4, "status": "none", "summary": null, "answers": all["eiffel tower"].clone()
        });
        let (mut app, _cli, ctx) = text_app(TEXT_RESULTS, &summary.to_string());
        app.query = "eiffel tower".into();
        frame(&mut app, &ctx, vec![]);
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Search Google: eiffel tower")
            .expect("the search row");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().map(String::as_str) == Some("Eiffel Tower")
        });
        assert_eq!(
            texts(&app)[..4],
            [
                "Eiffel Tower",
                "Eiffel Tower",
                "Hours",
                &format!("({})", sources::browser::SEPARATOR)
            ]
        );
        let size = egui::vec2(1200.0, 700.0);
        app.frame_size = Some((size.x, size.y));
        painted_right_of(&mut app, &ctx, size, size.x * 0.5);
        let pane = painted_right_of(&mut app, &ctx, size, size.x * 0.5).join("\n");
        assert!(pane.starts_with("Eiffel Tower  answer"), "{pane}");
        // Down: the facts.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        painted_right_of(&mut app, &ctx, size, size.x * 0.5);
        let pane = painted_right_of(&mut app, &ctx, size, size.x * 0.5).join("\n");
        println!("--- answers from the summary only: the facts ---\n{pane}");
        assert!(pane.contains("Height:"), "{pane}");
        assert!(pane.contains("984′, 1,083′ to tip"), "{pane}");
    }

    /// 3.44.0: "nfl games tomorrow" with Ermine 3.11's real answer: the
    /// level is a hit list (the answer block first) with the pane beside
    /// it in the expanded viewer, as Repos' `/word`; the pane paints the
    /// table, and Down paints the next row's content. Enter still opens.
    #[test]
    fn in_browser_text_results_show_in_the_list_and_preview_layout() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("sources/testdata/search-answers-2026-12.json"))
                .unwrap();
        let mut v: serde_json::Value = serde_json::from_str(TEXT_RESULTS).unwrap();
        v["answers"] = all["nfl games tomorrow"].clone();
        let none = r#"{"id":4,"status":"none","summary":null}"#;
        let (mut app, _cli, ctx) = text_app(&v.to_string(), none);
        // The words in the field: the search row, Enter.
        app.query = "nfl games tomorrow".into();
        frame(&mut app, &ctx, vec![]);
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Search Google: nfl games tomorrow")
            .expect("the search row");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        // The results, then the summary's "none" (the overview's note goes).
        settle_app(&mut app, &ctx, |a| {
            let t = texts(a);
            t.first().map(String::as_str) == Some("Sports Results · Matches")
                && !t.iter().any(|r| r.contains("waiting"))
        });
        assert_eq!(
            texts(&app),
            [
                "Sports Results · Matches",
                &format!("({})", sources::browser::SEPARATOR),
                "Validating References with Lifetimes",
                "Open the results page: nfl games tomorrow"
            ]
        );
        app.selected = 0;
        frame(&mut app, &ctx, vec![]);
        assert!(app.previewing(), "the pane beside the list");
        assert!(app.expanded(), "the expanded viewer, as Repos' /word");
        let size = egui::vec2(1200.0, 700.0);
        app.frame_size = Some((size.x, size.y));
        // The first frame at this size lays the pane out for its width.
        painted_right_of(&mut app, &ctx, size, size.x * 0.5);
        let pane = painted_right_of(&mut app, &ctx, size, size.x * 0.5).join("\n");
        println!("--- the painted pane (right half of a 1200 x 700 panel) ---\n{pane}");
        assert!(pane.contains("Sports Results · Matches"), "{pane}");
        assert!(
            pane.contains("Today  1:00 PM  Bengals     Browns"),
            "{pane}"
        );
        assert!(
            pane.contains("Today  1:00 PM  Commanders  Titans"),
            "{pane}"
        );
        // Down: the separator (no preview); again: the result, whole.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowDown, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![]);
        let pane = painted_right_of(&mut app, &ctx, size, size.x * 0.5).join("\n");
        println!("--- after Down: the result ---\n{pane}");
        assert!(
            pane.contains("Lifetimes are another kind of generic."),
            "{pane}"
        );
        assert!(
            pane.contains("https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html"),
            "{pane}"
        );
    }

    #[test]
    fn in_browser_enter_on_a_google_search_shows_its_results_as_text_in_the_panel() {
        let none = r#"{"id":4,"status":"none","summary":null}"#;
        let (mut app, cli, ctx) = text_app(TEXT_RESULTS, none);
        let i = texts(&app)
            .iter()
            .position(|t| t == "Search Google: rust lifetimes")
            .expect("the search row");
        app.selected = i;
        assert!(
            app.footer_text().starts_with("Enter text results"),
            "{}",
            app.footer_text()
        );
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert!(app.visible, "text, in the panel: no page opened");
        assert_eq!(path(&app), [sources::browser::TOP_RESULTS]);
        assert_eq!(app.query, "rust lifetimes", "the words stay in the field");
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().map(String::as_str) == Some("Validating References with Lifetimes")
        });
        assert_eq!(
            texts(&app),
            [
                "Validating References with Lifetimes",
                "Open the results page: rust lifetimes"
            ],
            "no overview: no card"
        );
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Search Browser › Google · type to search again · ? first asks"
        );
        // Ctrl+c with no overview: said, nothing copied.
        frame(&mut app, &ctx, vec![key_event(Key::C, Modifiers::CTRL)]);
        assert_eq!(
            app.status.as_ref().map(|s| s.0.as_str()),
            Some("no AI Overview to copy")
        );
        // Enter on a result: Ermine opens it in a new tab, the URL its
        // own argument.
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert!(!app.visible);
        let t = Instant::now();
        while !cli.calls.lock().unwrap().iter().any(|c| c[0] == "open")
            && t.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            cli.calls.lock().unwrap().contains(&vec![
                "open".to_string(),
                "https://doc.rust-lang.org/book/ch10-03-lifetime-syntax.html".to_string()
            ]),
            "{:?}",
            cli.calls.lock().unwrap()
        );
    }

    #[test]
    fn in_browser_a_consent_page_opens_the_results_page_and_ermine_says_why() {
        let consent =
            r#"{"id":5,"status":"consent","results":[],"summary":null,"summary_pending":false}"#;
        let (mut app, cli, ctx) = text_app(consent, "");
        let i = texts(&app)
            .iter()
            .position(|t| t == "Search Google: rust lifetimes")
            .expect("the search row");
        app.selected = i;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        let t = Instant::now();
        while app.visible && t.elapsed() < Duration::from_secs(2) {
            frame(&mut app, &ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.visible, "the page opens as Enter did before");
        while !cli.calls.lock().unwrap().iter().any(|c| c[0] == "message")
            && t.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let calls = cli.calls.lock().unwrap().clone();
        assert!(calls.contains(&vec![
            "open".to_string(),
            "https://www.google.com/search?q=rust%20lifetimes".to_string()
        ]));
        assert!(calls.contains(&vec![
            "message".to_string(),
            "Pluck: Google asked for cookie consent; opened the results page".to_string()
        ]));
    }

    /// The Browser with Ermine 3.9 not running (its socket, every call),
    /// text results on, shown; "rust lifetimes" typed and its Google row
    /// selected. Starting Ermine brings it up after `up`.
    fn cold_text_app(
        up: Duration,
    ) -> (
        PluckApp,
        Arc<FakeCli>,
        Arc<crate::sources::browser::tests::FakeStart>,
        egui::Context,
    ) {
        let ctx = egui::Context::default();
        let (mut reg, cli, start) = full_registry();
        *cli.search.lock().unwrap() = Some((TEXT_RESULTS.to_string(), String::new()));
        cli.down.store(true, std::sync::atomic::Ordering::Relaxed);
        let c = cli.clone();
        *start.then.lock().unwrap() = Some(Box::new(move || {
            let c = c.clone();
            std::thread::spawn(move || {
                std::thread::sleep(up);
                c.down.store(false, std::sync::atomic::Ordering::Relaxed);
            });
        }));
        reg.browser.as_mut().unwrap().set_text_results(true, 640);
        let mut app = PluckApp::for_test(reg);
        app.visible = false;
        app.handle_event(&ctx, crate::Event::ShowBrowser);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("rust lifetimes".into())],
        );
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Search Google: rust lifetimes")
            .expect("the search row");
        (app, cli, start, ctx)
    }

    /// The user's first try (3.41.0): Ermine not running, Enter on
    /// `Search Google: …` hid the panel and started Ermine on the page.
    #[test]
    fn in_browser_with_ermine_down_enter_keeps_the_panel_starts_ermine_and_shows_text() {
        let (mut app, cli, start, ctx) = cold_text_app(Duration::from_millis(50));
        assert!(
            app.footer_text().starts_with("Enter text results"),
            "{}",
            app.footer_text()
        );
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert!(app.visible, "the panel stays: no page opened");
        assert_eq!(path(&app), [sources::browser::TOP_RESULTS]);
        assert_eq!(texts(&app), ["(searching Google…)"]);
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().map(String::as_str) == Some("Validating References with Lifetimes")
        });
        assert_eq!(
            texts(&app),
            [
                "Validating References with Lifetimes",
                "Open the results page: rust lifetimes"
            ]
        );
        assert!(app.visible);
        assert_eq!(
            start.started.lock().unwrap().clone(),
            [(
                std::path::PathBuf::from("/x/Ermine.app/Contents/MacOS/ermine"),
                vec!["--hidden".to_string()]
            )],
            "started once, hidden, without the page"
        );
        let calls = cli.calls.lock().unwrap().clone();
        assert!(!calls.iter().any(|c| c[0] == "open"), "{calls:?}");
        assert!(calls.iter().any(|c| c[..] == ["--json", "version"]));
    }

    #[test]
    fn in_browser_esc_while_ermine_starts_stops_the_wait_and_opens_nothing() {
        let (mut app, cli, start, ctx) = cold_text_app(Duration::from_millis(150));
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(path(&app), [sources::browser::TOP_RESULTS]);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_ne!(
            path(&app),
            [sources::browser::TOP_RESULTS],
            "left the level"
        );
        // Past Ermine coming up and the whole wait.
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(700) {
            app.drive_trees(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        let calls = cli.calls.lock().unwrap().clone();
        assert!(
            !calls
                .iter()
                .any(|c| c[0] == "open" || c.get(1).is_some_and(|m| m == "search.results")),
            "no search, no page: {calls:?}"
        );
        assert!(
            !calls.iter().any(|c| c[..] == ["--json", "version"]),
            "the wait stopped before Ermine answered: {calls:?}"
        );
        assert_eq!(start.started.lock().unwrap().len(), 1, "Ermine may stay up");
    }

    /// 3.27.0: the Browser rows the view lists, as (text, tag).
    fn browser_rows(app: &PluckApp) -> Vec<(String, String)> {
        app.rows()
            .iter()
            .filter_map(|r| match r {
                Row::Node {
                    source: SourceId::Browser,
                    text,
                    tag,
                    ..
                } => Some((text.clone(), tag.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn typed_bookmarks_are_read_once_per_show_and_more_opens_bookmarks_searched() {
        let ctx = egui::Context::default();
        let (reg, cli, _) = full_registry();
        *cli.bookmarks.lock().unwrap() = Ok(crate::sources::browser::tests::many_marks());
        // No tabs: the bookmarks alone (the jump rows have their tests).
        *cli.tabs.lock().unwrap() = "[]".into();
        let reads = || {
            cli.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c[..] == ["--json", "bookmarks"])
                .count()
        };
        let mut app = PluckApp::for_test(reg);
        app.visible = false;
        // The main menu: read on showing, three at most after the Search
        // row, tagged bookmark.
        app.handle_event(&ctx, crate::Event::ShowMenu);
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(reads(), 1, "on showing, before a key");
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("docs.example".into())],
        );
        settle_app(&mut app, &ctx, |a| browser_rows(a).len() > 1);
        let row = |t: &str, tag: &str| (t.to_string(), tag.to_string());
        assert_eq!(
            browser_rows(&app),
            [
                row("Search Google: docs.example", ""),
                row("Docs 1 · docs.example.com", "bookmark"),
                row("Docs 2 · docs.example.com", "bookmark"),
                row("Docs 3 · docs.example.com", "bookmark"),
            ]
        );
        // More keystrokes: no more reads.
        for c in [".", "c", "o", "m"] {
            frame(&mut app, &ctx, vec![egui::Event::Text(c.into())]);
        }
        assert_eq!(reads(), 1);
        // Shift+Enter on one: a pane, the URL its own argument.
        app.selected = texts(&app)
            .iter()
            .position(|t| t == "Docs 2 · docs.example.com")
            .unwrap();
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Enter, Modifiers::SHIFT)],
        );
        assert!(!app.visible, "an action hides the panel");
        let pane = argv_of(&[&["pane-open", "https://docs.example.com/2"]])[0].clone();
        let t = Instant::now();
        while !cli.calls.lock().unwrap().contains(&pane) && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(cli.calls.lock().unwrap().contains(&pane));
        // The next show reads them again; Browser opened from it does not.
        app.handle_event(&ctx, crate::Event::ShowMenu);
        settle_app(&mut app, &ctx, |_| reads() == 2);
        app.selected = texts(&app).iter().position(|t| t == "Browser").unwrap();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.open_source(), Some(SourceId::Browser));
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(reads(), 2, "once per show");
        // Browser's top: five, then `2 more in Bookmarks`.
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("docs.example.com".into())],
        );
        let t = texts(&app);
        assert_eq!(t[0], "Open: docs.example.com");
        assert_eq!(t[6], "(2 more in Bookmarks)");
        assert_eq!(t[7], "Search Google: docs.example.com");
        // Enter on it: Bookmarks, searched for the same text, all seven.
        app.track_query();
        app.selected = 6;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(
            app.registry
                .get(SourceId::Browser)
                .unwrap()
                .crumbs(&path(&app)),
            ["Browser", "Bookmarks"]
        );
        assert_eq!(app.query, "docs.example.com");
        assert_eq!(
            texts(&app),
            (1..=7)
                .map(|i| format!("Docs {i} · docs.example.com"))
                .collect::<Vec<_>>()
        );
        // Back (Esc; Left moves the caret while text is typed): the top,
        // as typed.
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), Vec::<usize>::new());
        assert_eq!(app.query, "docs.example.com");
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(reads(), 2);
    }

    #[test]
    fn the_grouped_menu_says_so_once() {
        let ctx = egui::Context::default();
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        app.visible = false;
        app.handle_event(&ctx, crate::Event::ShowMenu);
        assert_eq!(app.footer_text(), MENU_NOTE);
        assert!(app.cfg.seen_menu_322);
        assert!(MENU_NOTE.contains("Settings › Help"));
        app.hide(&ctx);
        app.handle_event(&ctx, crate::Event::ShowMenu);
        assert_eq!(
            app.footer_text(),
            "Enter open   Space jump keys   Ctrl+, settings   Esc"
        );
    }

    /// 3.25.3: a run and a text view open compact (3.22.0 opened them
    /// expanded); set expanded with Ctrl+Shift+m, they open so.
    #[test]
    fn a_run_and_a_text_view_open_compact_unless_set_and_lists_compact() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        app.visible = true;
        app.registry
            .kludge
            .as_mut()
            .unwrap()
            .start_at(root::Start::Cloud);
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        assert_eq!(app.reading_kind(), None);
        assert!(!app.expanded());
        let k = app.registry.kludge.as_ref().unwrap();
        let login = k
            .rows_at(&[4], 0, "")
            .iter()
            .find_map(|r| match r {
                Row::Node {
                    text, child: None, ..
                } if text == "Login" => Some(r.clone()),
                _ => None,
            })
            .unwrap();
        app.activate_row(&ctx, login.clone());
        assert_eq!(app.reading_kind(), Some("run"));
        assert!(!app.expanded(), "a run opens compact (3.25.3)");
        app.close_detail();
        app.cfg.viewer_expand.insert("run".into(), true);
        app.activate_row(&ctx, login);
        assert_eq!(app.reading_kind(), Some("run"));
        assert!(app.expanded(), "set expanded: kept");
        app.close_detail();
        assert!(!app.expanded(), "back to a list: compact");
        // A text item opened with Ctrl+o.
        let mut app = tree_app();
        app.registry.clipboard = ClipboardSource::new(Snapshot {
            items: vec![text_item(4, "a plain line of text")],
            secrets: Vec::new(),
        });
        app.enter_view(View::open(SourceId::Clipboard, 0, false));
        press(&mut app, &ctx, Key::O, Modifiers::CTRL);
        assert_eq!(app.reading_kind(), Some("text"));
        assert!(!app.expanded(), "a text view opens compact (3.25.3)");
    }

    #[test]
    fn the_expand_key_flips_a_kind_and_it_sticks() {
        let ctx = egui::Context::default();
        let (mut app, _f) = json_clipboard_app();
        frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert!(!app.expanded(), "JSON opens compact (3.25.3)");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::M, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert!(app.expanded(), "{EXPAND_KEY}: expanded");
        assert_eq!(app.cfg.viewer_expand.get("json"), Some(&true));
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.reading_kind(), Some("json"));
        assert!(app.expanded(), "the next JSON view opens expanded");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::M, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert!(!app.expanded(), "{EXPAND_KEY} again: compact");
        assert_eq!(app.cfg.viewer_expand.get("json"), Some(&false));
        // The code view is its own kind: `a_code_hits_lines_browse_…`
        // opens it expanded with JSON set compact.
        assert_eq!(app.cfg.viewer_expand.get("code"), None);
    }

    #[test]
    fn expanding_moves_and_resizes_the_window_and_nothing_else() {
        let ctx = egui::Context::default();
        let (mut app, _f) = json_clipboard_app();
        // JSON set expanded (3.25.3: it opens compact otherwise).
        app.cfg.viewer_expand.insert("json".into(), true);
        app.monitor = Some(laptop());
        let run = |app: &mut PluckApp, events| {
            app.cfg_gen = config::generation();
            app.snap_gen = store::generation();
            app.notes_gen = notes::generation();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            out.textures_delta.clear();
            out.viewport_output
                .values()
                .flat_map(|v| v.commands.clone())
                .collect::<Vec<_>>()
        };
        // The first frame sets the theme (as any first frame does).
        run(&mut app, vec![]);
        let mut commands = run(&mut app, vec![key_event(Key::O, Modifiers::CTRL)]);
        commands.extend(run(&mut app, vec![]));
        assert!(app.expanded());
        assert_eq!(app.frame_size, Some((1089.0, 737.0)));
        commands.extend(run(&mut app, vec![key_event(Key::Escape, Modifiers::NONE)]));
        assert_eq!(app.frame_size.map(|f| f.0), Some(640.0), "compact again");
        assert!(!commands.is_empty());
        for c in &commands {
            assert!(
                matches!(
                    c,
                    ViewportCommand::InnerSize(_) | ViewportCommand::OuterPosition(_)
                ),
                "the resize path sent {c:?}"
            );
        }
    }

    /// Frames in a window of `size` (the test context's screen), as the
    /// viewport would be after `reposition`.
    fn frame_in(
        app: &mut PluckApp,
        ctx: &egui::Context,
        size: (f32, f32),
        events: Vec<egui::Event>,
    ) {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size.0, size.1),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        )
        .textures_delta
        .clear();
    }

    /// A 1512 × 982 pt laptop screen at scale 2, in the OS's native
    /// units: points on macOS, pixels elsewhere (X11's monitors are in
    /// pixels, 3.38.0), so the same points come out on both.
    fn laptop() -> MonitorRect {
        let u = if cfg!(target_os = "macos") { 1.0 } else { 2.0 };
        MonitorRect {
            x: 0.0,
            y: 0.0,
            w: 1512.0 * u,
            h: 982.0 * u,
            scale: 2.0,
            visible: (0.0, 33.0 * u, 1512.0 * u, 945.0 * u),
        }
    }

    /// Measurement (plan: "Room to read"): the lines of a fixture
    /// function and of a fixture JSON document shown without scrolling,
    /// compact vs expanded, at a 1512 × 945 visible frame; and the kg
    /// preview beside the list once expanded. Printed with --nocapture.
    #[test]
    fn room_to_read_compact_vs_expanded() {
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        for expand in [false, true] {
            // A code hit's lines (kg show's fixture, a function).
            let (mut app, _f) = kludge_app();
            app.visible = true;
            app.monitor = Some(laptop());
            for k in ["code", "json", "preview"] {
                app.cfg.viewer_expand.insert(k.into(), expand);
            }
            open_level(&mut app, &ctx, &[0, 0]);
            type_in(&mut app, &ctx, "main");
            frame(&mut app, &ctx, vec![]);
            if expand {
                assert!(app.preview_wide(), "expanded: the preview beside the list");
                let band = Rect::from_min_size(egui::pos2(0.0, 38.0), egui::vec2(1089.0, 679.0));
                let (list, pane) = app.preview_split(band).unwrap();
                assert!(pane.left() >= list.right(), "side by side");
            } else {
                assert!(!app.preview_wide(), "compact: below the list");
            }
            app.selected = 0;
            frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
            frames_until(&mut app, &ctx, |a| a.code_view().is_some());
            let size = app.frame_size.unwrap();
            for _ in 0..3 {
                frame_in(&mut app, &ctx, size, vec![]);
            }
            let code = app.json_view().unwrap().lines_shown();
            // A JSON document (a clipboard item, 60 lines formatted).
            let (mut app, _f) = json_clipboard_app();
            let body: Vec<String> = (0..58).map(|i| format!("\"k{i}\": {i}")).collect();
            app.registry.clipboard = ClipboardSource::new(Snapshot {
                items: vec![text_item(9, &format!("{{{}}}", body.join(",")))],
                secrets: Vec::new(),
            });
            app.monitor = Some(laptop());
            app.cfg.viewer_expand.insert("json".into(), expand);
            frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
            frame(&mut app, &ctx, vec![]);
            let size = app.frame_size.unwrap();
            for _ in 0..3 {
                frame_in(&mut app, &ctx, size, vec![]);
            }
            let json = app.json_view().unwrap().lines_shown();
            println!(
                "room to read ({}): {}×{} pt, code view {code} lines, JSON viewer {json} lines",
                if expand { "expanded" } else { "compact" },
                size.0,
                size.1
            );
            seen.push((code, json));
        }
        let ((c0, j0), (c1, j1)) = (seen[0], seen[1]);
        // Measured 2026-11-11: 14 vs 35 lines, both views. 3.31.1 counts
        // the spacing between rows (`JsonView::row_h`), so the same
        // frames measure 11 vs 30 (2026-11-17): nothing drawn changed.
        assert!(c1 >= 2 * c0 && j1 >= 2 * j0 && c1 >= 30, "{seen:?}");
    }

    /// Measurement (plan: "Keypresses"): keys from the hotkey to the
    /// place, through the panel's key handler.
    #[test]
    fn keypresses_to_a_search_and_to_cloud_s3() {
        let ctx = egui::Context::default();
        let presses = std::cell::Cell::new(0);
        let go = |app: &mut PluckApp, k: Key, m: Modifiers| {
            presses.set(presses.get() + 1);
            press(app, &ctx, k, m);
        };
        let typed = |app: &mut PluckApp, t: &str| {
            presses.set(presses.get() + 1);
            app.query = t.into();
        };
        let hotkey = |app: &mut PluckApp, e| {
            presses.set(presses.get() + 1);
            app.visible = false;
            app.handle_event(&ctx, e);
        };
        // A Google search with `browser_hotkey`: hotkey, the query, Enter.
        let (reg, cli, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        hotkey(&mut app, crate::Event::ShowBrowser);
        typed(&mut app, "rust lifetimes");
        go(&mut app, Key::Enter, Modifiers::NONE);
        // The open, after the one read of Ermine's features (3.23.0) if
        // a frame started it.
        let opened = || cli.calls.lock().unwrap().iter().any(|c| c[0] == "open");
        let t = Instant::now();
        while !opened() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(opened());
        assert!(
            cli.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| c[0] == "open" || c[..] == ["--json", "version"] || c[0] == "call"),
        );
        let browser_search = presses.replace(0);
        // From the menu hotkey: the search row comes after the other hits.
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        hotkey(&mut app, crate::Event::ShowMenu);
        typed(&mut app, "rust lifetimes");
        while !matches!(app.rows().get(app.selected), Some(Row::Node { text, .. }) if text.starts_with("Search Google"))
        {
            go(&mut app, Key::ArrowDown, Modifiers::NONE);
        }
        go(&mut app, Key::Enter, Modifiers::NONE);
        assert!(!app.visible);
        let menu_search = presses.replace(0);
        // Cloud › S3 by browsing: hotkey, Down to Data & cloud, Enter,
        // Enter (Cloud), Enter (S3).
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        hotkey(&mut app, crate::Event::ShowMenu);
        while texts(&app)[app.selected] != "Data & cloud" {
            go(&mut app, Key::ArrowDown, Modifiers::NONE);
        }
        go(&mut app, Key::Enter, Modifiers::NONE);
        go(&mut app, Key::Enter, Modifiers::NONE);
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().map(String::as_str) == Some("S3")
        });
        go(&mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(path(&app), [0], "in S3");
        let s3_browse = presses.replace(0);
        // Cloud › S3 by typing: hotkey, `s3`, Enter (Cloud · s3), Enter.
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        hotkey(&mut app, crate::Event::ShowMenu);
        typed(&mut app, "s3");
        assert_eq!(texts(&app)[0], "Cloud · s3");
        go(&mut app, Key::Enter, Modifiers::NONE);
        settle_app(&mut app, &ctx, |a| {
            texts(a).first().map(String::as_str) == Some("S3")
        });
        go(&mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(path(&app), [0], "in S3");
        let s3_typed = presses.replace(0);
        // 3.35.0: Cloud › S3 by its jump key: hotkey, Space, s.
        let (reg, _, _) = full_registry();
        let mut app = PluckApp::for_test(reg);
        hotkey(&mut app, crate::Event::ShowMenu);
        go(&mut app, Key::Space, Modifiers::NONE);
        presses.set(presses.get() + 1);
        frame(&mut app, &ctx, vec![egui::Event::Text("s".into())]);
        assert_eq!(path(&app), [0], "in S3");
        let s3_jump = presses.replace(0);
        // Clipboard, Notes, Browser: hotkey, then Enter on the row (Down
        // for Notes and Browser), the same as 3.21.0's rows.
        println!(
            "keypresses: Google search {browser_search} (browser_hotkey), {menu_search} (menu \
             hotkey); Cloud › S3 {s3_browse} browsing, {s3_typed} typing s3, {s3_jump} by its \
             jump key"
        );
        assert_eq!(browser_search, 3);
        // 3.35.0: Passwords above Data & cloud is one more Down.
        assert_eq!((s3_typed, s3_browse, s3_jump), (4, 9, 3));
        assert!(menu_search <= 4, "{menu_search}");
    }

    /// 3.51.0: the footer is one line: as many whole keys as fit, most-used
    /// first, then `... Ctrl+/ keys` (the help has the rest); with room,
    /// all of them and `Ctrl+/ keys`. A width in points, measured.
    #[test]
    fn a_footer_keeps_its_first_keys_whole_and_ends_with_the_help_key() {
        use klug_help::Hint;
        let keys = "Arrows browse   Ctrl+Shift+m more room   Ctrl+f find   Ctrl+y value   \
                    Ctrl+c copy   Ctrl+e reveal   Ctrl+Shift+e open in Kludge   \
                    Ctrl+j copy pretty   Esc";
        let entries: Vec<Hint> = keys.split("   ").map(|e| Hint::new("", e)).collect();
        let tail = keys::HELP.entry();
        // A font whose capitals are wider than the rest: characters are
        // not columns.
        let measure = |t: &str| {
            t.chars()
                .map(|c| if c.is_uppercase() { 9.0 } else { 6.0 })
                .sum::<f32>()
        };
        let width = 640.0 - 2.0 * PAD;
        let compact = fit_keys(&entries, &tail, width, measure);
        assert!(
            compact
                .text
                .starts_with("Arrows browse  Ctrl+Shift+m more room  Ctrl+f find"),
            "{}",
            compact.text
        );
        assert!(
            compact.text.ends_with("... Ctrl+/ keys"),
            "{}",
            compact.text
        );
        assert!(measure(&compact.text) <= width, "{}", compact.text);
        assert!(compact.more && !compact.plain);
        assert!(!compact.text.contains("Esc"), "{}", compact.text);
        for &i in &compact.shown {
            assert!(compact.text.contains(&entries[i].text()), "whole: {i}");
        }
        // The most that fit: one more entry would not.
        let next = compact.shown.len();
        let more = format!(
            "{}  {}  ... Ctrl+/ keys",
            compact.text.trim_end_matches("  ... Ctrl+/ keys"),
            entries[next].text()
        );
        assert!(measure(&more) > width, "{more}");
        // Room for all: all, and the help key.
        let wide = fit_keys(&entries, &tail, 2000.0, measure);
        assert_eq!(
            wide.text,
            format!("{}  Ctrl+/ keys", keys.replace("   ", "  "))
        );
        assert!(!wide.more);
        // A message wider than the line: itself, drawn cut at the edge.
        let msg = [Hint::new("", &"x".repeat(200))];
        let m = fit_keys(&msg, &tail, 300.0, measure);
        assert!(m.plain && m.text == "x".repeat(200));
    }

    /// Product names a row's label must not carry (3.22.0: hints, errors and
    /// version messages may).
    const PRODUCTS: [&str; 6] = ["Kludge", "Issei", "Tatami", "Artifactory", "Ermine", "Ply"];

    fn names_a_product(t: &str) -> Option<&'static str> {
        let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).collect();
        PRODUCTS.iter().find(|p| words.contains(p)).copied()
    }

    /// Every label of every level `s` shows from `path` down, `depth`
    /// levels, each level loaded first.
    fn walk(s: &mut dyn Source, path: Vec<usize>, depth: usize, out: &mut Vec<(String, String)>) {
        let wake: sources::Waker = Arc::new(|| {});
        let t = Instant::now();
        loop {
            s.visit(&path, "", &wake);
            let rows = s.rows_at(&path, 0, "");
            let loading = rows.iter().any(
                |r| matches!(r, Row::Node { hint, dim: true, .. } if hint.contains("loading")),
            );
            if !loading || t.elapsed() > Duration::from_secs(2) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let crumb = s.crumbs(&path).join(" › ");
        for r in s.rows_at(&path, 0, "") {
            let (text, child) = match &r {
                Row::Node {
                    text, child, dim, ..
                } if !*dim => (text.clone(), *child),
                Row::Line { text, .. } => (text.clone(), None),
                _ => continue,
            };
            out.push((crumb.clone(), text.clone()));
            // Import file… lists the real ~/Downloads: not walked.
            if let Some(c) = child
                && depth > 0
                && !text.starts_with("Import file")
            {
                let mut p = path.clone();
                p.push(c);
                walk(s, p, depth - 1, out);
            }
        }
    }

    #[test]
    fn no_row_label_names_a_product() {
        let (mut reg, _, _) = full_registry();
        let mut labels: Vec<(String, String)> = Vec::new();
        // The menu: the root and every group.
        for r in super::root_rows(&reg, "") {
            labels.push((
                "root".into(),
                menu_texts(std::slice::from_ref(&r))[0].clone(),
            ));
        }
        for g in [GroupId::Code, GroupId::Data, GroupId::Run, GroupId::System] {
            for r in root::group_rows(&reg, g, "") {
                labels.push((
                    root::group_of(g).label.into(),
                    menu_texts(std::slice::from_ref(&r))[0].clone(),
                ));
            }
        }
        // Kludge at each of its entries, and every other source's levels.
        for start in [
            root::Start::KgTop,
            root::Start::Ask,
            root::Start::KludgeNotes,
            root::Start::OpenEditor,
            root::Start::Cloud,
            root::Start::Db,
        ] {
            let k = reg.kludge.as_mut().unwrap();
            k.start_at(start);
            walk(k, Vec::new(), 2, &mut labels);
        }
        for id in [
            SourceId::Http,
            SourceId::Issei,
            SourceId::Browser,
            SourceId::Repos,
            SourceId::Containers,
            SourceId::Processes,
            SourceId::Notes,
        ] {
            let s = reg.get_mut(id).unwrap();
            s.on_open();
            walk(s, Vec::new(), 2, &mut labels);
        }
        // And each source's own name (the breadcrumb, the search hint).
        for s in reg.sources() {
            labels.push(("name".into(), s.name().to_string()));
        }
        assert!(labels.len() > 80, "walked {} labels", labels.len());
        let bad: Vec<_> = labels
            .iter()
            .filter(|(_, t)| names_a_product(t).is_some())
            .collect();
        assert!(bad.is_empty(), "labels naming a product: {bad:#?}");
    }

    // ───────── 3.22.1: the panel stays up; Ctrl+Shift+h tucks it away ─────────

    /// One whole frame with the window's focus as `focused` says (None:
    /// the backend did not say, as in the other tests).
    fn frame_focused(
        app: &mut PluckApp,
        ctx: &egui::Context,
        focused: Option<bool>,
        events: Vec<egui::Event>,
    ) {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        let mut input = egui::RawInput {
            events,
            ..Default::default()
        };
        if let Some(v) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            v.focused = focused;
        }
        ctx.run_ui(input, |ui| app.frame_ui(ui))
            .textures_delta
            .clear();
    }

    /// Kludge's Index all roots started and shown in its run view: the
    /// fake's `kg index --all` runs 2 s, then prints `indexed`.
    fn running_index(app: &mut PluckApp, ctx: &egui::Context) -> u64 {
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        let wake = app.waker(ctx);
        let k = app.registry.kludge.as_mut().unwrap();
        settle(k, &[0, 9], "", |k| {
            k.rows_at(&[0, 9], 0, "")
                .first()
                .is_some_and(|r| matches!(r, Row::Node { text, .. } if text == "Index all roots"))
        });
        let row = k.rows_at(&[0, 9], 0, "")[0].clone();
        let Action::Detail(n) = k.activate(&row) else {
            panic!("Enter explains it")
        };
        let Some(sources::kludge::Op::Run(n)) = k.ctrl_enter(n) else {
            panic!("Ctrl+Enter runs it")
        };
        let run = k.start_run(n, &wake).unwrap();
        assert!(k.running(run));
        app.open_detail(ctx, SourceId::Kludge, run);
        assert!(app.detail_run, "a run view");
        run
    }

    fn run_text(app: &PluckApp) -> String {
        app.detail_content()
            .and_then(|d| d.body.copy_text())
            .map(|(t, _)| t)
            .unwrap_or_default()
    }

    /// Clicking back on the panel from another app selects, never pastes
    /// or sends: the press that brings it back is a `focus_click`.
    #[test]
    fn the_click_that_brings_the_panel_back_does_not_act_on_its_row() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        app.shown_at = Some(Instant::now() - Duration::from_secs(5));
        let press = |pressed| {
            vec![egui::Event::PointerButton {
                pos: egui::pos2(10.0, 10.0),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]
        };
        frame_focused(&mut app, &ctx, Some(true), vec![]);
        frame_focused(&mut app, &ctx, Some(false), vec![]);
        assert!(!app.focused);
        // Pressed while behind another app: that click only focuses.
        frame_focused(&mut app, &ctx, Some(false), press(true));
        assert!(app.focus_click);
        // AppKit reporting the focus a frame before the press: the same.
        frame_focused(&mut app, &ctx, Some(false), press(false));
        frame_focused(&mut app, &ctx, Some(false), vec![]);
        app.focus_click = false;
        frame_focused(&mut app, &ctx, Some(true), vec![]);
        frame_focused(&mut app, &ctx, Some(true), press(true));
        assert!(app.focus_click, "a press just after the focus came back");
        frame_focused(&mut app, &ctx, Some(true), press(false));
        // Focused a while: a click acts again.
        app.regained_at = Some(Instant::now() - Duration::from_secs(1));
        frame_focused(&mut app, &ctx, Some(true), press(true));
        assert!(!app.focus_click);
    }

    /// "when i run an http call … and click somewhere else the pluck menu
    /// closes": the window losing the focus, well past the old 1 s grace
    /// and mid-run, leaves the panel up with its run view; the focus is
    /// followed (`FOCUSED`), and false again after a hide.
    #[test]
    fn losing_the_focus_leaves_the_panel_up_with_its_run() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        let run = running_index(&mut app, &ctx);
        app.shown_at = Some(Instant::now() - Duration::from_secs(5));
        frame_focused(&mut app, &ctx, Some(true), vec![]);
        assert!(app.focused);
        for _ in 0..5 {
            frame_focused(&mut app, &ctx, Some(false), vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.visible, "focus lost: still up");
        assert!(!app.focused, "behind another app");
        assert_eq!(FOCUSED_HERE.with(|f| f.get()), Some(false));
        assert_eq!(
            app.detail,
            Some(OpenDetail {
                source: SourceId::Kludge,
                id: run
            }),
            "the run view is still there"
        );
        // A click on it while unfocused (the raise is a no-op without a
        // window) changes nothing else; focused again, it says so.
        frame_focused(
            &mut app,
            &ctx,
            Some(false),
            vec![egui::Event::PointerButton {
                pos: egui::pos2(10.0, 10.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(app.visible);
        frame_focused(&mut app, &ctx, Some(true), vec![]);
        assert!(app.focused && app.visible);
        assert_eq!(FOCUSED_HERE.with(|f| f.get()), Some(true));
        // Esc in the run view: back to its list, the run going on.
        frame_focused(
            &mut app,
            &ctx,
            Some(true),
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_none() && app.visible);
        app.hide(&ctx);
        assert!(!app.focused);
        assert_eq!(FOCUSED_HERE.with(|f| f.get()), Some(false), "false on hide");
    }

    /// Right after a show the window says "unfocused" until the OS makes
    /// it key: before it has been focused, within the grace, that is not
    /// the user going elsewhere.
    #[test]
    fn the_flicker_after_a_show_is_not_taken_as_going_elsewhere() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        app.visible = false;
        app.focused = false;
        app.show(&ctx, View::Root);
        assert!(app.focused && !app.seen_focus);
        frame_focused(&mut app, &ctx, Some(false), vec![]);
        assert!(app.visible && app.focused, "within the grace");
        // Past it, unfocused is unfocused (and still up).
        app.shown_at = Some(Instant::now() - FOCUS_GRACE * 2);
        frame_focused(&mut app, &ctx, Some(false), vec![]);
        assert!(app.visible && !app.focused);
    }

    /// The note hotkey on the open editor saves and closes it, but not
    /// while the panel is behind another app (`main::dispatch` raised
    /// it): the note stays as it is.
    #[test]
    fn the_note_hotkey_brings_a_note_behind_another_app_back() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        app.enter_view(View::Note {
            id: None,
            from: NoteFrom::Hotkey,
        });
        app.focused = false;
        app.handle_event(&ctx, Event::NewNote);
        assert!(app.visible && app.in_note(), "raised, kept");
        app.focused = true;
        app.handle_event(&ctx, Event::NewNote);
        assert!(!app.visible, "focused: saved and closed, as before");
    }

    /// A note handed to an outside editor (Ctrl+Shift+e) used to close
    /// with the focus going to the editor's window; now the panel hides
    /// once the editor says it opened, and stays (saying why) when it
    /// did not, or when the handoff was from an earlier show.
    #[test]
    fn a_note_opened_in_its_editor_hides_the_panel_and_a_failure_stays() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        let note = View::Note {
            id: None,
            from: NoteFrom::Hotkey,
        };
        app.enter_view(note.clone());
        // As `note_open_outside` leaves it while its thread runs.
        app.handoff = true;
        *app.outside_said.lock().unwrap() = Some(("Ply: no daemon".into(), false));
        frame(&mut app, &ctx, vec![]);
        assert!(app.visible, "not opened: the panel stays");
        assert_eq!(app.status.as_ref().unwrap().0, "Ply: no daemon");
        *app.outside_said.lock().unwrap() = Some(("Kludge: Ply work · tab 2".into(), true));
        frame(&mut app, &ctx, vec![]);
        assert!(!app.visible, "opened: hidden");
        assert_eq!(app.status.as_ref().unwrap().0, "Kludge: Ply work · tab 2");
        assert!(!app.handoff, "a hide clears it");
        // One landing after a later show (the panel was closed meanwhile).
        app.show(&ctx, note);
        *app.outside_said.lock().unwrap() = Some(("Kludge: Ply work · tab 3".into(), true));
        frame(&mut app, &ctx, vec![]);
        assert!(app.visible, "not this show's");
    }

    /// Open editor in a Ply pane (`ply run`): Ply raises its window, and
    /// once it has, the panel hides (3.22.1; before, the focus going to
    /// Ply's window closed it).
    #[test]
    fn open_editor_in_ply_hides_the_panel_once_ply_has_it() {
        let ctx = egui::Context::default();
        let (mut k, _f) = fake();
        k.home = Some(std::path::PathBuf::from("/Users/me"));
        let ply = Arc::new(crate::ply::tests::FakePly::new(
            "ply 2.7.0\n",
            crate::ply::tests::LS,
        ));
        k.ply = Some(ply.clone());
        settle(&mut k, &[3], "", |k| k.rows_at(&[3], 0, "").len() > 1);
        let row = k.rows_at(&[3], 0, "")[0].clone();
        let Action::Kludge(op) = k.activate(&row) else {
            panic!("a place row")
        };
        let mut reg = registry();
        reg.kludge = Some(k);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        app.kludge_op(&ctx, SourceId::Kludge, op);
        assert!(app.handoff && app.visible);
        settle_app(&mut app, &ctx, |a| !a.visible);
        assert!(ply.calls().iter().any(|c| c[0] == "run"));
        assert!(!app.visible, "hidden once Ply has it");
        assert!(
            app.status
                .as_ref()
                .is_some_and(|s| s.0.contains("open in Ply")),
            "{:?}",
            app.status
        );
    }

    fn tuck_key() -> egui::Event {
        key_event(Key::H, Modifiers::CTRL | Modifiers::SHIFT)
    }

    /// "can i get a keybind to move it back?": Ctrl+Shift+h mid-run hides
    /// it with everything kept; the run ends meanwhile (no frame runs, the
    /// panel does not come back by itself); the toggle brings it back to
    /// the same run view, its whole output there.
    #[test]
    fn tucked_mid_run_the_toggle_brings_back_the_same_run_with_all_its_output() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        let run = running_index(&mut app, &ctx);
        let (view, selected) = (app.view.clone(), app.selected);
        frame(&mut app, &ctx, vec![]);
        // 3.50.0: in the footer's corner (`tuck_hint`), as in every view.
        assert_eq!(app.tuck_hint().as_deref(), Some("Ctrl+Shift+h tuck away"));
        assert!(
            app.registry.kludge.as_ref().unwrap().running(run),
            "mid-run"
        );
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(!app.visible && app.tucked);
        // The run ends while it is tucked: nothing brings it back.
        assert!(wait_run_end(&app, run).is_some(), "the run ended");
        let all = run_text(&app);
        assert!(
            all.contains("indexed"),
            "what came in while tucked: {all:?}"
        );
        assert!(!app.visible, "still tucked");
        app.handle_event(&ctx, Event::Toggle);
        assert!(app.visible && !app.tucked);
        assert_eq!(app.view, view);
        assert_eq!(app.selected, selected);
        assert_eq!(
            app.detail,
            Some(OpenDetail {
                source: SourceId::Kludge,
                id: run
            })
        );
        assert!(app.detail_run && app.detail_follow, "following its tail");
        frame(&mut app, &ctx, vec![]);
        assert_eq!(run_text(&app), all, "nothing lost");
        // Another show while tucked opens its own view: the run view
        // closes, the run is still listed (its last run).
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(app.tucked);
        app.handle_event(&ctx, Event::ShowMenu);
        assert!(app.visible && !app.tucked);
        assert_eq!(app.view, View::Root);
        assert!(app.detail.is_none());
    }

    /// Ctrl+Shift+h mid-run, then another show hotkey: its view, as a
    /// show does; the run is not stopped.
    #[test]
    fn another_show_on_a_tucked_run_switches_and_the_run_goes_on() {
        let ctx = egui::Context::default();
        let (mut app, f) = kludge_app();
        let run = running_index(&mut app, &ctx);
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::ShowProcesses);
        assert_eq!(app.open_source(), Some(SourceId::Processes));
        assert!(app.detail.is_none());
        let end = wait_run_end(&app, run).expect("the run went on to its end");
        assert!(!end.contains("stop"), "not stopped: {end}");
        assert!(
            f.calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c[..] == ["kg", "index", "--all"])
        );
        let k = app.registry.kludge.as_ref().unwrap();
        assert!(
            k.has_run((run & !sources::kludge::RUN_ID) as usize),
            "its last run is kept"
        );
    }

    /// How run `run` ended (its view's last line), waiting up to 3 s
    /// without a frame: its output and its end come from its thread.
    fn wait_run_end(app: &PluckApp, run: u64) -> Option<String> {
        let t = Instant::now();
        loop {
            let d = app.registry.kludge.as_ref().and_then(|k| k.detail(run));
            if let Some(sources::Detail {
                body:
                    sources::Body::Rich {
                        run: Some(sources::RunState::Done(e)),
                        ..
                    },
                ..
            }) = d
            {
                return Some(e);
            }
            if t.elapsed() > Duration::from_secs(3) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Tucking masks a revealed secret again (only that: the view stays).
    #[test]
    fn a_revealed_secret_is_masked_again_when_tucked() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Clipboard, 3, false));
        app.registry
            .clipboard
            .view_with(7, "work token", "fake-secret-value-9876");
        app.detail = Some(OpenDetail {
            source: SourceId::Clipboard,
            id: 7,
        });
        press(&mut app, &ctx, Key::E, Modifiers::CTRL);
        assert!(app.revealed);
        press(&mut app, &ctx, Key::H, Modifiers::CTRL | Modifiers::SHIFT);
        assert!(app.tucked && !app.revealed, "masked again");
        app.handle_event(&ctx, Event::Toggle);
        assert!(app.visible && !app.revealed);
        assert_eq!(app.detail.as_ref().map(|d| d.id), Some(7), "the view kept");
        assert!(app.footer_text().contains("Ctrl+e reveal"));
    }

    /// A pending `pluck menu` is not answered when the panel is tucked;
    /// the toggle brings it back; a hide still cancels it.
    #[test]
    fn a_tucked_menu_stays_pending() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        reg.menu = Some(MenuSource::new(
            u64::MAX - 7,
            vec!["alpha".into(), "beta".into()],
            None,
        ));
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Menu, 0, false));
        app.query = "be".into();
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(app.tucked);
        assert!(app.registry.menu.is_some(), "not answered");
        assert_eq!(app.query, "be", "the search kept");
        app.handle_event(&ctx, Event::Toggle);
        assert_eq!(app.open_source(), Some(SourceId::Menu));
        assert_eq!(app.query, "be");
        app.hide(&ctx);
        assert!(app.registry.menu.is_none(), "a hide cancels it");
    }

    /// The native show path sizes a tucked panel's toggle for the rows it
    /// had; any other show for its own view.
    #[test]
    fn a_tucked_panel_comes_back_at_its_size_on_the_toggle_only() {
        assert_eq!(tucked_rows(Event::Toggle, Some(6)), Some(6));
        assert_eq!(tucked_rows(Event::Toggle, None), None);
        // 3.25.3: and on the global tuck key.
        assert_eq!(tucked_rows(Event::Untuck, Some(6)), Some(6));
        assert_eq!(tucked_rows(Event::Untuck, None), None);
        for e in [Event::Show, Event::ShowMenu, Event::NewNote, Event::Menu] {
            assert_eq!(tucked_rows(e, Some(6)), None, "{e:?}");
        }
    }

    // ───────── 3.25.3: what was tucked is kept; Ctrl+Shift+h brings it back ─────────

    /// What this test thread asked of the global tuck key so far.
    fn tuck_key_asked() -> Vec<bool> {
        TUCK_KEY_ASKED.with(|a| a.borrow().clone())
    }

    /// "when i bring it back its a new start i have lost what i was
    /// tucking away": tucked mid-run, then the launcher hotkey: the
    /// launcher opens and the run is set aside (it keeps going and keeps
    /// what it says); Esc closes the launcher; the global Ctrl+Shift+h
    /// brings back the run view with all its output.
    #[test]
    fn tuck_then_the_launcher_then_esc_and_the_tuck_key_brings_the_run_back() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        let run = running_index(&mut app, &ctx);
        let (view, selected) = (app.view.clone(), app.selected);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(app.tucked && !app.visible);
        app.handle_event(&ctx, Event::ShowMenu);
        assert!(app.visible && !app.tucked);
        assert_eq!(app.view, View::Root, "the launcher, as before");
        assert!(app.detail.is_none());
        assert!(app.aside.is_some(), "the run view is set aside");
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(!app.visible, "Esc closed the launcher");
        assert!(app.aside.is_some(), "what was tucked still waits");
        // The run goes on set aside and ends; its output is kept.
        assert!(wait_run_end(&app, run).is_some(), "the run ended");
        app.handle_event(&ctx, Event::Untuck);
        assert!(app.visible && !app.tucked && app.aside.is_none());
        assert_eq!(app.view, view);
        assert_eq!(app.selected, selected);
        assert_eq!(
            app.detail,
            Some(OpenDetail {
                source: SourceId::Kludge,
                id: run
            })
        );
        assert!(app.detail_run && app.detail_follow, "following its tail");
        frame(&mut app, &ctx, vec![]);
        let all = run_text(&app);
        assert!(all.contains("indexed"), "what came in set aside: {all:?}");
        assert_eq!(tuck_key_asked(), [true, false], "on while tucked, then off");
    }

    /// The search and the highlight come back too, from any other show
    /// (Processes here), and a JSON view's cursor with its detail.
    #[test]
    fn the_search_and_the_highlight_come_back_from_another_show() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        app.enter_view(View::open(SourceId::Clipboard, 0, false));
        app.query = "o".into();
        frame(&mut app, &ctx, vec![]);
        app.selected = 1;
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app).len(), 2, "{:?}", texts(&app));
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::ShowProcesses);
        assert_eq!(app.open_source(), Some(SourceId::Processes));
        assert!(app.query.is_empty(), "the other view starts afresh");
        app.hide(&ctx);
        assert!(app.aside.is_some(), "a hide leaves it waiting");
        app.handle_event(&ctx, Event::Untuck);
        assert_eq!(app.open_source(), Some(SourceId::Clipboard));
        assert_eq!(app.query, "o");
        assert_eq!(app.selected, 1);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.selected, 1, "the highlight stays");
    }

    /// The global key is registered only while something is tucked:
    /// tucked, then set aside, it stays; back, it goes; a tucked view
    /// that cannot wait (a pending `pluck menu`, answered by the show)
    /// lets it go too. A failure is said once, the next time the panel
    /// shows.
    #[test]
    fn the_global_tuck_key_is_registered_only_while_something_is_tucked() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        app.enter_view(View::open(SourceId::Clipboard, 0, false));
        frame(&mut app, &ctx, vec![]);
        assert!(tuck_key_asked().is_empty(), "nothing tucked: not taken");
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert_eq!(tuck_key_asked(), [true]);
        app.handle_event(&ctx, Event::ShowMenu);
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_eq!(tuck_key_asked(), [true], "set aside: still on");
        app.handle_event(&ctx, Event::Untuck);
        assert_eq!(tuck_key_asked(), [true, false], "back: off");
        // A tucked menu is answered by the next show: nothing waits.
        app.registry.menu = Some(MenuSource::new(
            u64::MAX - 9,
            vec!["alpha".into(), "beta".into()],
            None,
        ));
        app.enter_view(View::open(SourceId::Menu, 0, false));
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert_eq!(tuck_key_asked(), [true, false, true]);
        app.handle_event(&ctx, Event::ShowProcesses);
        assert!(app.aside.is_none() && !app.tucked);
        assert_eq!(tuck_key_asked(), [true, false, true, false], "closed: off");
        // It could not be taken: said once, when the panel shows next.
        TUCK_KEY_FAILS.with(|f| *f.borrow_mut() = Some("taken by another app".into()));
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(app.tucked);
        assert!(app.status.is_none(), "hidden: not said yet");
        app.handle_event(&ctx, Event::Toggle);
        let said = app.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        assert!(
            said.contains("Ctrl+Shift+h could not be taken from other apps (taken by another app)"),
            "{said}"
        );
        assert!(
            !said.contains('⌃') && !said.contains('⇧'),
            "spelled out: {said}"
        );
        app.status = None;
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::Toggle);
        assert!(app.status.is_none(), "once");
    }

    /// Ctrl+Shift+v still brings a tucked panel back, and what was set
    /// aside too when the panel is closed.
    #[test]
    fn the_toggle_still_brings_back_what_is_tucked() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        app.enter_view(View::open(SourceId::Notes, 0, false));
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::Toggle);
        assert!(app.visible && !app.tucked);
        assert_eq!(app.open_source(), Some(SourceId::Notes), "in place");
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::ShowProcesses);
        app.handle_event(&ctx, Event::Toggle);
        assert!(!app.visible, "up: the toggle hides, as ever");
        assert!(app.aside.is_some());
        app.handle_event(&ctx, Event::Toggle);
        assert!(app.visible && app.aside.is_none());
        assert_eq!(app.open_source(), Some(SourceId::Notes), "set aside");
        assert_eq!(tuck_key_asked(), [true, false, true, false]);
        // Nothing tucked: the toggle opens the clipboard, as ever.
        app.hide(&ctx);
        app.handle_event(&ctx, Event::Toggle);
        assert_eq!(app.open_source(), Some(SourceId::Clipboard));
    }

    // ───────── 3.50.0: the tuck key, in every view, and said there ─────────

    /// One frame at `width` points wide.
    fn frame_wide(app: &mut PluckApp, ctx: &egui::Context, width: f32, events: Vec<egui::Event>) {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        )
        .textures_delta
        .clear();
    }

    /// The user's "no ctrl shift h is ok. its just not mentioned
    /// anywhere" (they were in Repos, the git view, and tried Ctrl+h):
    /// Ctrl+Shift+h tucks the panel from every view and mode, whatever
    /// has the keyboard (the search field, a form's field, the note's
    /// body, the help's filter), and the global key brings back that
    /// same view; every one of them has the hint to say so.
    #[test]
    fn ctrl_shift_h_tucks_and_brings_back_every_view_and_mode() {
        for (name, setup) in every_view() {
            let ctx = egui::Context::default();
            let (reg, _, _) = full_registry();
            let mut app = PluckApp::for_test(reg);
            app.menu_note = false;
            setup(&mut app);
            frame(&mut app, &ctx, vec![]);
            assert!(app.visible, "{name}");
            let (view, mode, help, detail) = (
                app.view.clone(),
                app.mode,
                app.help.is_some(),
                app.detail.clone(),
            );
            assert_eq!(
                app.tuck_hint().as_deref(),
                Some("Ctrl+Shift+h tuck away"),
                "{name}"
            );
            frame(&mut app, &ctx, vec![tuck_key()]);
            assert!(app.tucked && !app.visible, "{name}: not tucked");
            app.handle_event(&ctx, Event::Untuck);
            assert!(app.visible && !app.tucked, "{name}: not back");
            assert_eq!(app.view, view, "{name}");
            assert_eq!(app.mode, mode, "{name}");
            assert_eq!(app.help.is_some(), help, "{name}");
            assert_eq!(app.detail, detail, "{name}");
            frame(&mut app, &ctx, vec![]);
            assert!(app.visible, "{name}");
        }
    }

    type Setup = Box<dyn Fn(&mut PluckApp)>;

    /// Every view and mode of the panel, set up on a `full_registry` app
    /// (the tuck key's walk, 3.50.0; the footer's, 3.51.0).
    fn every_view() -> Vec<(&'static str, Setup)> {
        let open =
            |s: SourceId| -> Setup { Box::new(move |a| a.enter_view(View::open(s, 0, false))) };
        vec![
            ("main menu", Box::new(|_| {})),
            ("main menu, typed", Box::new(|a| a.query = "clip".into())),
            ("main menu, jump keys", Box::new(|a| a.jump = true)),
            (
                "the System group",
                Box::new(|a| {
                    a.enter_view(View::Group {
                        id: GroupId::System,
                        from_root: true,
                    })
                }),
            ),
            ("Repos (the git view)", open(SourceId::Repos)),
            ("Folders", open(SourceId::Folders)),
            (
                "Folders, typing a commit message",
                Box::new(|a| {
                    a.enter_view(View::open(SourceId::Folders, 0, false));
                    a.mode = Mode::GitText;
                }),
            ),
            (
                "Repos, typed",
                Box::new(|a| {
                    a.enter_view(View::open(SourceId::Repos, 0, false));
                    a.query = "/route".into();
                }),
            ),
            ("Clipboard", open(SourceId::Clipboard)),
            ("Notes", open(SourceId::Notes)),
            ("Processes", open(SourceId::Processes)),
            ("Code", open(SourceId::Kludge)),
            ("HTTP", open(SourceId::Http)),
            ("Projects", open(SourceId::Issei)),
            ("Artifacts", open(SourceId::Artifactory)),
            ("Browser", open(SourceId::Browser)),
            ("Passwords", open(SourceId::Passwords)),
            ("Windows", open(SourceId::Tatami)),
            ("Containers", open(SourceId::Containers)),
            (
                "a detail",
                Box::new(|a| {
                    a.enter_view(View::open(SourceId::Clipboard, 0, false));
                    a.detail = Some(OpenDetail {
                        source: SourceId::Clipboard,
                        id: 1,
                    });
                }),
            ),
            ("the help", Box::new(|a| a.open_help())),
            (
                "the help, filtered",
                Box::new(|a| {
                    a.open_help();
                    a.help.as_mut().unwrap().query = "tuck".into();
                }),
            ),
            (
                "the note editor",
                Box::new(|a| {
                    a.enter_view(View::Note {
                        id: None,
                        from: NoteFrom::Hotkey,
                    })
                }),
            ),
            (
                "naming an item",
                Box::new(|a| {
                    a.enter_view(View::open(SourceId::Clipboard, 0, false));
                    a.mode = Mode::Rename {
                        id: 1,
                        is_secret: false,
                    };
                }),
            ),
            (
                "saving a secret",
                Box::new(|a| {
                    a.enter_view(View::open(SourceId::Clipboard, 0, false));
                    a.mode = Mode::SaveSecret { entry_id: 1 };
                }),
            ),
            ("Import curl", Box::new(|a| a.enter_view(View::ImportCurl))),
            // 3.51.0: the Keys source, its products and a search.
            ("Keys", open(SourceId::Keys)),
            (
                "Keys, typed",
                Box::new(|a| {
                    a.enter_view(View::open(SourceId::Keys, 0, false));
                    a.query = "fold".into();
                }),
            ),
            ("Apps", open(SourceId::Apps)),
            (
                "the note editor, finding",
                Box::new(|a| {
                    a.enter_view(View::Note {
                        id: None,
                        from: NoteFrom::Hotkey,
                    });
                    a.note.ed.find = Some(Default::default());
                    a.note.field = NoteField::Find;
                    a.note.focus = Some(NoteField::Find);
                }),
            ),
            (
                "the note editor's keys sheet",
                Box::new(|a| {
                    a.enter_view(View::Note {
                        id: None,
                        from: NoteFrom::Hotkey,
                    });
                    a.note.ed.keys = true;
                }),
            ),
        ]
    }

    /// One frame `width` points wide; what it painted.
    fn frame_shapes(
        app: &mut PluckApp,
        ctx: &egui::Context,
        width: f32,
    ) -> Vec<egui::epaint::ClippedShape> {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        out.textures_delta.clear();
        out.shapes
    }

    /// Every text galley painted.
    fn galleys(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Pos2, Arc<egui::Galley>)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(egui::Pos2, Arc<egui::Galley>)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.pos, t.galley.clone())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for c in shapes {
            walk(&c.shape, &mut out);
        }
        out
    }

    /// The brief's footer (3.51.0), in every view and mode at 300, 480,
    /// 640 and 900 points: one row, never cut, ending with the help key;
    /// every key it leaves out is in the help's Here (where `Ctrl+/`
    /// opens). With `PLUCK_FOOTERS` set, prints each line.
    #[test]
    fn every_footer_is_one_whole_row_ending_with_the_help_key() {
        let print = std::env::var_os("PLUCK_FOOTERS").is_some();
        for (name, setup) in every_view() {
            for width in [300.0_f32, 480.0, 640.0, 900.0] {
                let ctx = egui::Context::default();
                let (reg, _, _) = full_registry();
                let mut app = PluckApp::for_test(reg);
                app.menu_note = false;
                setup(&mut app);
                app.status = None;
                frame_shapes(&mut app, &ctx, width);
                app.status = None;
                let shapes = frame_shapes(&mut app, &ctx, width);
                let line = app.footer_drawn.clone();
                let at = format!("{name} at {width}: {line:?}");
                if print {
                    eprintln!("FOOTER {name:<32} {width:>4}  {line}");
                }
                // A source's own message (Containers: no podman here) has
                // the footer for its 2 s; it is no list of keys.
                if app.footer_says_status() {
                    continue;
                }
                // So is a view's message too wide for a line with the help
                // key (Containers: `podman: No such file …` at 300): it is
                // drawn as it is, cut at the edge.
                let plain = app
                    .footer_fit
                    .borrow()
                    .as_ref()
                    .is_some_and(|(_, _, l)| l.plain && l.text == line);
                if plain {
                    assert_eq!(app.footer_entries().len(), 1, "{at}");
                    continue;
                }
                // Painted whole, on one row, inside the panel.
                let painted = galleys(&shapes);
                let (pos, g) = painted
                    .iter()
                    .find(|(_, g)| g.text() == line)
                    .unwrap_or_else(|| panic!("not painted whole: {at}"));
                assert_eq!(g.rows.len(), 1, "{at}");
                let row: Vec<String> = painted
                    .iter()
                    .filter(|(p, _)| (p.y - pos.y).abs() < 6.0)
                    .map(|(p, g)| {
                        format!(
                            "{:.1}+{:.1} {:?} elided={}",
                            p.x,
                            g.rect.width(),
                            g.text(),
                            g.elided
                        )
                    })
                    .collect();
                assert!(!g.elided, "{at}\n{row:#?}");
                assert!(pos.x + g.rect.width() <= width, "{at}");
                // Ends with the help key, `... ` before it when the view
                // has more.
                let tail = app.help_tail().text();
                assert!(line.ends_with(&tail), "{at}");
                // The line is whole entries, in order, then the tail.
                let entries: Vec<String> = app
                    .footer_entries()
                    .iter()
                    .map(klug_help::Hint::text)
                    .collect();
                let body = line.strip_suffix(tail.as_str()).unwrap().trim_end();
                let more = body.ends_with(klug_help::MORE);
                let body = body
                    .strip_suffix(klug_help::MORE)
                    .unwrap_or(body)
                    .trim_end();
                let shown: Vec<&str> = body
                    .split(klug_help::SEP)
                    .filter(|s| !s.is_empty())
                    .collect();
                let mut from = 0;
                for s in &shown {
                    let i = entries[from..]
                        .iter()
                        .position(|e| e == s)
                        .unwrap_or_else(|| panic!("{s:?} is no whole entry of {entries:?}: {at}"));
                    from += i + 1;
                }
                assert_eq!(more, shown.len() < entries.len(), "{at}");
                // Every key not on the line is in the topic the help opens
                // on (or its Type / Shared rows).
                let left: Vec<String> = entries
                    .iter()
                    .filter(|e| !shown.contains(&e.as_str()))
                    .cloned()
                    .collect();
                let missing = keys::missing_rows(&app.help_all(), &app.help_topics(), &left);
                assert!(missing.is_empty(), "{missing:?} not in the help: {at}");
                if app.help.is_none() {
                    let here = app.help_here();
                    let gone = keys::missing_rows(&app.help_all(), &[here], &left);
                    assert!(gone.is_empty(), "{gone:?} not in Here ({here}): {at}");
                }
            }
        }
    }

    /// The hint's place: the footer's right corner while the view's keys
    /// leave room, else the header's (`tuck_up`), so a narrow panel's
    /// footer keeps the view's own keys; wide again, back to the footer.
    #[test]
    fn the_tuck_hint_moves_to_the_header_when_the_footer_is_full() {
        assert!(tuck_fits(300.0, 120.0, 640.0));
        assert!(!tuck_fits(520.0, 120.0, 640.0));
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        app.menu_note = false;
        frame_wide(&mut app, &ctx, 640.0, vec![]);
        assert!(!app.tuck_up, "room at 640: {}", app.footer_text());
        frame_wide(&mut app, &ctx, 300.0, vec![]);
        assert!(app.tuck_up, "no room at 300: the header has it");
        assert_eq!(
            app.footer_text(),
            "Enter open   Space jump keys   Ctrl+, settings   Esc",
            "the view's keys, all of them"
        );
        frame_wide(&mut app, &ctx, 640.0, vec![]);
        assert!(!app.tuck_up);
        // While something is set aside the footer starts with `back to`:
        // no second hint.
        frame_wide(&mut app, &ctx, 640.0, vec![tuck_key()]);
        app.handle_event(&ctx, Event::ShowProcesses);
        assert!(app.aside.is_some());
        assert_eq!(app.tuck_hint(), None);
        assert!(app.footer_text().starts_with("Ctrl+Shift+h back to "));
    }

    /// The footer of any view says `Ctrl+Shift+h back to <what>` while
    /// something is set aside, and only then; in the panel the key goes
    /// back to it (never tucks over it).
    #[test]
    fn the_footer_says_ctrl_shift_h_back_only_while_something_is_tucked() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        running_index(&mut app, &ctx);
        frame(&mut app, &ctx, vec![]);
        let before = app.footer_text();
        assert!(!before.contains("back to"), "{before}");
        assert_eq!(app.tuck_hint().as_deref(), Some("Ctrl+Shift+h tuck away"));
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::ShowMenu);
        let root = app.footer_text();
        assert!(
            root.starts_with("Ctrl+Shift+h back to Code run: kludge kg index --all   "),
            "{root}"
        );
        assert_eq!(app.tuck_hint(), None, "one Ctrl+Shift+h hint, not two");
        // Another view still says it.
        app.handle_event(&ctx, Event::ShowProcesses);
        assert!(
            app.footer_text()
                .starts_with("Ctrl+Shift+h back to Code run"),
            "{}",
            app.footer_text()
        );
        // The key in the panel goes back to it.
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(app.visible && !app.tucked && app.aside.is_none());
        assert!(app.detail_run, "the run view");
        let after = app.footer_text();
        assert!(!after.contains("back to"), "{after}");
        assert_eq!(app.tuck_hint().as_deref(), Some("Ctrl+Shift+h tuck away"));
        // Tucked in place (the panel hidden), no footer is shown at all.
        frame(&mut app, &ctx, vec![tuck_key()]);
        assert!(app.tucked && !app.visible && app.aside.is_none());
    }

    /// Tucking while something is already set aside replaces it: the
    /// earlier one's detail is closed (a token view drops its token), and
    /// the key stays on for the new one.
    #[test]
    fn tucking_again_replaces_what_was_tucked() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Clipboard, 3, false));
        app.registry
            .clipboard
            .view_with(7, "work token", "fake-secret-value-9876");
        app.detail = Some(OpenDetail {
            source: SourceId::Clipboard,
            id: 7,
        });
        frame(&mut app, &ctx, vec![tuck_key()]);
        app.handle_event(&ctx, Event::ShowProcesses);
        assert_eq!(
            app.aside.as_ref().map(|a| a.what.as_str()),
            Some("work token")
        );
        assert!(app.registry.clipboard.holds_secret(), "kept aside");
        app.tuck(&ctx);
        assert!(app.tucked && app.aside.is_none(), "replaced");
        assert!(!app.registry.clipboard.holds_secret(), "its detail closed");
        assert_eq!(tuck_key_asked(), [true], "on throughout");
        app.handle_event(&ctx, Event::Untuck);
        assert_eq!(app.open_source(), Some(SourceId::Processes), "the new one");
        assert_eq!(tuck_key_asked(), [true, false]);
    }

    /// 3.28.0 (Kludge 8.3.1): the import preview says what Kludge left
    /// out, and that the presets supply a credential; nothing left out,
    /// no line.
    #[test]
    fn the_import_preview_says_what_was_left_out() {
        use crate::sources::kludge::parse::curl_preview;
        let app = PluckApp::for_test(registry());
        let pal = app.palette(&egui::Context::default());
        let request = include_str!("sources/testdata/kludge-8.3.1-spec-import-dropped.json");
        let entry = include_str!("sources/testdata/kludge-8.3.1-spec-import-dropped-entry.json");
        let text = |json: &str, dropped: Option<&[&str]>| {
            let mut p = curl_preview(json).unwrap();
            if let Some(d) = dropped {
                p.dropped = d.iter().map(|s| s.to_string()).collect();
            }
            preview_job(&form::Preview::Ready(Box::new(p)), false, &pal).text
        };
        let t = text(request, None);
        assert!(
            t.lines()
                .any(|l| l == "Left out: Authorization (your presets supply it)"),
            "{t}"
        );
        assert!(!t.contains("auth "), "Kludge 8.3.1's auth is null: {t}");
        let t = text(request, Some(&["Cookie"]));
        assert!(t.lines().any(|l| l == "Left out: Cookie"), "{t}");
        let t = text(request, Some(&[]));
        assert!(!t.contains("Left out"), "{t}");
        // A flow: the same line, credentials first.
        let t = text(entry, None);
        assert!(
            t.lines()
                .any(|l| l
                    == "Left out: Authorization, X-Tenant (your presets supply Authorization)"),
            "{t}"
        );
        assert!(!t.contains("dropped"), "{t}");
        assert!(!t.contains("Not a flow"), "{t}");
    }

    #[test]
    fn the_import_preview_says_why_a_curl_is_not_a_flow() {
        use crate::sources::kludge::parse::curl_preview;
        let app = PluckApp::for_test(registry());
        let pal = app.palette(&egui::Context::default());
        let near = include_str!("sources/testdata/kludge-8.5-import-near.json");
        let p = curl_preview(near).unwrap();
        assert!(!p.is_flow());
        let t = preview_job(&form::Preview::Ready(Box::new(p.clone())), false, &pal).text;
        assert_eq!(
            t.lines().next(),
            Some("Not a flow: nearest flows/cfaas/runFlow: segment 3: runFlwo is not runFlow"),
            "{t}"
        );
        assert!(
            t.lines()
                .any(|l| l.starts_with("POST http://localhost:8002/")),
            "{t}"
        );
        // Nothing close (null), or a Kludge before 8.5.0 (no key): no line.
        let mut none = p;
        none.near = None;
        let t = preview_job(&form::Preview::Ready(Box::new(none)), false, &pal).text;
        assert!(!t.contains("Not a flow"), "{t}");
        let old = include_str!("sources/testdata/kludge-8.3.1-spec-import-dropped.json");
        assert_eq!(curl_preview(old).unwrap().near, None);
    }

    // ───────── 3.31.3: `ps` and Tatami off the drawing thread ─────────

    /// A lister that counts its calls and blocks each one until the test
    /// sends on the gate, then lists what `next` holds (a fake `ps` or
    /// Tatami: nothing real is listed, signalled or moved).
    #[allow(clippy::type_complexity)]
    fn gated<T: Clone + Send + 'static>(
        first: Result<Vec<T>, String>,
    ) -> (
        Arc<dyn Fn() -> Result<Vec<T>, String> + Send + Sync>,
        Sender<()>,
        Arc<AtomicUsize>,
        Arc<std::sync::Mutex<Result<Vec<T>, String>>>,
    ) {
        let (gate, wait) = mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let calls = Arc::new(AtomicUsize::new(0));
        let next = Arc::new(std::sync::Mutex::new(first));
        let (c, n) = (calls.clone(), next.clone());
        let list = Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            let _ = wait.lock().unwrap().recv();
            n.lock().unwrap().clone()
        });
        (list, gate, calls, next)
    }

    fn proc(pid: u32, name: &str, cpu: f32) -> Proc {
        Proc {
            pid,
            name: name.into(),
            cpu,
            mem: 0.1,
        }
    }

    fn win(handle: u64, app: &str) -> Win {
        Win {
            handle,
            app: app.into(),
            title: String::new(),
            workspace: "1".into(),
            monitor: "Built-in".into(),
            monitor_index: 1,
            focused: false,
            minimized: false,
        }
    }

    #[test]
    fn ps_runs_on_a_thread_one_at_a_time_and_keeps_the_highlight() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        let (list, gate, calls, next) = gated(Ok(vec![
            proc(77, "vim", 9.0),
            proc(42, "zsh", 5.0),
            proc(731, "Safari", 0.5),
        ]));
        app.registry.processes.set_lister(list);
        app.enter_view(View::open(SourceId::Processes, 0, false));
        // The frame starts `ps` and returns while the fake is blocked.
        frame(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(app.ps_run.busy());
        assert_eq!(texts(&app), ["Safari", "zsh"], "the old list stays");
        // A due tick while it runs starts nothing.
        app.processes_at = Some(Instant::now() - PROCESS_REFRESH * 2);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one at a time");
        // It lands: the new list; the first after opening starts at the
        // top. The tick that was due starts the next `ps` then.
        gate.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| texts(a)[0] == "vim");
        assert_eq!(texts(&app), ["vim", "zsh", "Safari"]);
        assert_eq!(app.selected, 0);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the due tick, now");
        assert!(app.ps_run.busy());
        // The highlight goes to zsh while that one runs; it is kept on
        // zsh when the result lands, though zsh moves down.
        key(&mut app, &ctx, Key::ArrowDown);
        assert_eq!(texts(&app)[app.selected], "zsh");
        *next.lock().unwrap() = Ok(vec![
            proc(77, "vim", 9.0),
            proc(88, "top", 4.0),
            proc(731, "Safari", 0.5),
            proc(42, "zsh", 0.1),
        ]);
        gate.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| texts(a).len() == 4);
        assert_eq!(texts(&app), ["vim", "top", "Safari", "zsh"]);
        assert_eq!(texts(&app)[app.selected], "zsh", "the same pid");
        assert_eq!(app.rows()[app.selected].pid(), Some(42));
    }

    #[test]
    fn a_ps_failure_empties_the_list() {
        let ctx = egui::Context::default();
        let mut app = PluckApp::for_test(registry());
        let (list, gate, _, _) = gated::<Proc>(Err("ps failed: no".into()));
        app.registry.processes.set_lister(list);
        app.enter_view(View::open(SourceId::Processes, 0, false));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app).len(), 2, "still the old list");
        gate.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| texts(a).is_empty());
        assert_eq!(app.empty_message(), "No processes.");
    }

    #[test]
    fn tatami_lists_on_a_thread_and_keeps_the_window() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        reg.tatami = Some(crate::sources::TatamiSource::with_windows(vec![
            win(1, "Code"),
            win(2, "Ermine"),
        ]));
        let mut app = PluckApp::for_test(reg);
        let (list, gate, calls, next) = gated(Ok(vec![win(1, "Code"), win(2, "Ermine")]));
        app.registry
            .tatami
            .as_mut()
            .unwrap()
            .set_lister(Arc::new(move || list().map(Listing::windows)));
        app.enter_view(View::open(SourceId::Tatami, 0, false));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        app.tatami_at = Some(Instant::now() - PROCESS_REFRESH * 2);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one at a time");
        gate.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| !a.tatami_run.busy());
        key(&mut app, &ctx, Key::ArrowDown);
        assert_eq!(app.rows()[app.selected].tatami_handle(), Some(2));
        // A window opens above it: the highlight stays on Ermine.
        *next.lock().unwrap() = Ok(vec![win(3, "Plyterm"), win(1, "Code"), win(2, "Ermine")]);
        app.tatami_at = Some(Instant::now() - PROCESS_REFRESH * 2);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        gate.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| texts(a).len() == 3);
        assert_eq!(texts(&app), ["Plyterm", "Code", "Ermine"]);
        assert_eq!(app.rows()[app.selected].tatami_handle(), Some(2));
        // A failure: the list emptied, the reason in the footer as before.
        *next.lock().unwrap() = Err("tatami is not running".into());
        app.tatami_at = Some(Instant::now() - PROCESS_REFRESH * 2);
        frame(&mut app, &ctx, vec![]);
        gate.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| texts(a).is_empty());
        assert_eq!(app.footer_text(), "tatami is not running");
        assert_eq!(app.empty_message(), "tatami is not running");
    }

    fn space(name: &str, windows: usize, visible: bool) -> crate::sources::tatami::Space {
        crate::sources::tatami::Space {
            name: name.into(),
            monitor: "Built-in".into(),
            monitor_index: 1,
            windows,
            visible,
            focused: visible,
        }
    }

    /// Tatami's workspaces are named and picked by name: Ctrl+m on a
    /// window lists the workspaces, typing narrows them, Esc goes back to
    /// the list (Ctrl+1–9 went with the numbered workspaces).
    #[test]
    fn ctrl_m_on_a_tatami_window_lists_the_workspaces_by_name() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        reg.tatami = Some(crate::sources::TatamiSource::with_listing(Listing {
            spaces: vec![space("1", 1, true), space("web", 0, false)],
            wins: vec![win(1, "Code")],
        }));
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Tatami, 0, false));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app), ["1", "Code", "web"]);
        assert_eq!(app.rows()[0].tatami_handle(), None, "a workspace's row");
        key(&mut app, &ctx, Key::ArrowDown);
        assert_eq!(app.rows()[app.selected].tatami_handle(), Some(1));
        press(&mut app, &ctx, Key::M, Modifiers::CTRL);
        assert_eq!(texts(&app), ["1", "web"], "the workspaces to pick from");
        assert!(
            app.footer_text().starts_with("move Code:"),
            "{}",
            app.footer_text()
        );
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("we".into())]);
        assert_eq!(app.query, "we");
        assert_eq!(texts(&app), ["web"]);
        key(&mut app, &ctx, Key::Escape);
        assert!(app.visible, "Esc leaves the move, not the panel");
        assert_eq!(texts(&app), ["1", "Code", "web"]);
        app.selected = 1;
        assert!(app.footer_text().contains("m move to a workspace"));
    }

    // ───────── Unreleased: Tatami's workspaces made, renamed, deleted ─────────

    /// The commands a fake `tatami` was given, one line each.
    type Calls = Arc<std::sync::Mutex<Vec<String>>>;

    /// The panel in Tatami's list over a fake `tatami` that keeps its own
    /// desk: `web` (shown, Code in it) and an empty `notes`. Every command
    /// is recorded and answered as Tatami answers (`workspace-new` makes,
    /// `rename-workspace` renames, `delete-workspace` refuses one with a
    /// window, in Tatami's words), and the next listing shows the change.
    /// Nothing real runs: no `tatami`, no window.
    fn tatami_desk() -> (PluckApp, Calls, Arc<AtomicUsize>) {
        let code = Win {
            workspace: "web".into(),
            ..win(1, "Code")
        };
        let desk = Arc::new(std::sync::Mutex::new(Listing {
            spaces: vec![space("web", 1, true), space("notes", 0, false)],
            wins: vec![code],
        }));
        let mut t = crate::sources::TatamiSource::with_listing(desk.lock().unwrap().clone());
        let lists = Arc::new(AtomicUsize::new(0));
        let (d, n) = (desk.clone(), lists.clone());
        t.set_lister(Arc::new(move || {
            n.fetch_add(1, Ordering::SeqCst);
            Ok(d.lock().unwrap().clone())
        }));
        let calls: Calls = Arc::default();
        let c = calls.clone();
        t.set_cli(Arc::new(move |args: &[String]| {
            c.lock().unwrap().push(args.join(" "));
            let mut desk = desk.lock().unwrap();
            let refuse = |stderr: &str| Err(crate::sources::tatami::failure_text(stderr));
            match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                ["workspace-new", name] => {
                    desk.spaces.push(space(name, 0, false));
                    Ok(format!("workspace {name} on Built-in\n"))
                }
                ["rename-workspace", from, to] => {
                    let s = desk.spaces.iter_mut().find(|s| s.name == from).unwrap();
                    s.name = to.into();
                    for w in desk.wins.iter_mut().filter(|w| w.workspace == from) {
                        w.workspace = to.into();
                    }
                    Ok(format!("workspace {from} is now {to}\n"))
                }
                ["delete-workspace", name] => {
                    let i = desk.spaces.iter().position(|s| s.name == name).unwrap();
                    match desk.spaces[i].windows {
                        0 => {
                            desk.spaces.remove(i);
                            Ok(format!("deleted workspace {name}\n"))
                        }
                        1 => refuse(&format!(
                            "tatami: {name} has a window; move or close it first\n"
                        )),
                        n => refuse(&format!(
                            "tatami: {name} has {n} windows; move or close them first\n"
                        )),
                    }
                }
                _ => Ok(String::new()),
            }
        }));
        let mut reg = registry();
        reg.tatami = Some(t);
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::open(SourceId::Tatami, 0, false));
        (app, calls, lists)
    }

    fn status(app: &PluckApp) -> &str {
        app.status.as_ref().map_or("", |s| s.0.as_str())
    }

    #[test]
    fn ctrl_n_in_tatami_makes_a_workspace_by_name() {
        let ctx = egui::Context::default();
        let (mut app, calls, lists) = tatami_desk();
        frame(&mut app, &ctx, vec![]);
        frames_until(&mut app, &ctx, |a| !a.tatami_run.busy());
        assert_eq!(texts(&app), ["web", "Code", "notes"]);
        assert_eq!(
            app.footer_text(),
            "Enter show   Ctrl+n new workspace   Ctrl+r rename   Ctrl+Backspace delete   Esc",
            "on a workspace"
        );
        press(&mut app, &ctx, Key::N, Modifiers::CTRL);
        assert_eq!(app.mode, Mode::WorkspaceName);
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "New workspace, on the monitor Tatami calls current (the pointer's): its name, \
             then Enter"
        );
        assert_eq!(
            app.footer_text(),
            "Enter make it (and show it)   Esc cancel"
        );
        // A name Tatami would refuse: said, nothing run, the field kept.
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("my web".into())]);
        assert_eq!(app.query, "my web");
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(status(&app), "`my web`: a workspace name has no spaces");
        assert_eq!(app.mode, Mode::WorkspaceName);
        assert!(
            calls.lock().unwrap().is_empty(),
            "refused before any command"
        );
        // A good one: the command, off the frame; Tatami's answer; the
        // list again, with it.
        app.query = "chat".into();
        let before = lists.load(Ordering::SeqCst);
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.mode, Mode::Search);
        assert_eq!(app.query, "");
        assert_eq!(status(&app), "tatami workspace-new chat…");
        frames_until(&mut app, &ctx, |a| texts(a).contains(&"chat".to_string()));
        assert_eq!(*calls.lock().unwrap(), ["workspace-new chat"]);
        assert_eq!(status(&app), "workspace chat on Built-in");
        assert_eq!(texts(&app), ["web", "Code", "notes", "chat"]);
        assert!(lists.load(Ordering::SeqCst) > before, "listed again");
        assert!(app.visible, "the panel stays up");
        // Esc while naming: nothing runs, back to the list.
        press(&mut app, &ctx, Key::N, Modifiers::CTRL);
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(app.mode, Mode::Search);
        assert!(app.visible);
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn ctrl_r_in_tatami_renames_the_highlighted_workspace() {
        let ctx = egui::Context::default();
        let (mut app, calls, _) = tatami_desk();
        frame(&mut app, &ctx, vec![]);
        frames_until(&mut app, &ctx, |a| !a.tatami_run.busy());
        // On a window, Ctrl+r renames nothing.
        key(&mut app, &ctx, Key::ArrowDown);
        assert_eq!(texts(&app)[app.selected], "Code");
        assert_eq!(
            app.footer_text(),
            "Enter show or focus   Ctrl+m move to a workspace   Ctrl+n new workspace   \
             Ctrl+Backspace close   Esc",
            "on a window"
        );
        press(&mut app, &ctx, Key::R, Modifiers::CTRL);
        assert_eq!(app.mode, Mode::Search);
        key(&mut app, &ctx, Key::ArrowUp);
        press(&mut app, &ctx, Key::R, Modifiers::CTRL);
        assert_eq!(app.mode, Mode::WorkspaceName);
        assert_eq!(app.query, "web", "its name to edit");
        assert_eq!(
            super::hint_text(&app.view, &app.registry, app.mode),
            "Rename workspace web: its new name, then Enter"
        );
        assert_eq!(app.footer_text(), "Enter rename   Esc cancel");
        app.query = "next".into();
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(
            status(&app),
            "`next` is a word of `workspace` (next, prev); pick another name"
        );
        assert!(calls.lock().unwrap().is_empty());
        app.query = "www".into();
        key(&mut app, &ctx, Key::Enter);
        frames_until(&mut app, &ctx, |a| texts(a).contains(&"www".to_string()));
        assert_eq!(*calls.lock().unwrap(), ["rename-workspace web www"]);
        assert_eq!(status(&app), "workspace web is now www");
        assert_eq!(texts(&app), ["www", "Code", "notes"], "Code's with it");
    }

    #[test]
    fn ctrl_backspace_twice_deletes_a_workspace_or_says_tatamis_refusal() {
        let ctx = egui::Context::default();
        let (mut app, calls, lists) = tatami_desk();
        frame(&mut app, &ctx, vec![]);
        frames_until(&mut app, &ctx, |a| !a.tatami_run.busy());
        // `web` holds Code: asked, then refused in Tatami's words.
        press(&mut app, &ctx, Key::Backspace, Modifiers::CTRL);
        assert_eq!(
            status(&app),
            "Ctrl+Backspace again within 3 s to delete workspace web"
        );
        assert!(calls.lock().unwrap().is_empty(), "one press runs nothing");
        let before = lists.load(Ordering::SeqCst);
        press(&mut app, &ctx, Key::Backspace, Modifiers::CTRL);
        frames_until(&mut app, &ctx, |a| {
            !a.tatami_cmd.busy() && lists.load(Ordering::SeqCst) > before
        });
        assert_eq!(*calls.lock().unwrap(), ["delete-workspace web"]);
        assert_eq!(
            status(&app),
            "tatami: web has a window; move or close it first"
        );
        assert!(lists.load(Ordering::SeqCst) > before, "listed again");
        assert_eq!(texts(&app), ["web", "Code", "notes"]);
        // `notes` is empty: gone.
        app.selected = 2;
        press(&mut app, &ctx, Key::Delete, Modifiers::CTRL);
        press(&mut app, &ctx, Key::Delete, Modifiers::CTRL);
        frames_until(&mut app, &ctx, |a| texts(a).len() == 2);
        assert_eq!(
            *calls.lock().unwrap(),
            ["delete-workspace web", "delete-workspace notes"]
        );
        assert_eq!(status(&app), "deleted workspace notes");
        assert_eq!(texts(&app), ["web", "Code"]);
    }

    #[test]
    fn ctrl_m_in_tatami_to_a_new_name_makes_it_and_moves_the_window() {
        let ctx = egui::Context::default();
        let (mut app, calls, _) = tatami_desk();
        frame(&mut app, &ctx, vec![]);
        frames_until(&mut app, &ctx, |a| !a.tatami_run.busy());
        key(&mut app, &ctx, Key::ArrowDown);
        press(&mut app, &ctx, Key::M, Modifiers::CTRL);
        assert_eq!(texts(&app), ["web", "notes"]);
        assert_eq!(
            app.footer_text(),
            "move Code: type a workspace's name (a new one makes it)  ·  Enter move  ·  Esc back"
        );
        // While moving, the workspace keys are off.
        press(&mut app, &ctx, Key::N, Modifiers::CTRL);
        assert_eq!(app.mode, Mode::Search);
        // A name Tatami would refuse: said; nothing runs; still moving.
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("-x".into())]);
        assert!(texts(&app).is_empty());
        assert_eq!(
            app.empty_message(),
            "`-x`: a workspace name cannot start with -"
        );
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(status(&app), "`-x`: a workspace name cannot start with -");
        assert!(app.visible);
        assert!(calls.lock().unwrap().is_empty());
        // A good one: the panel hides and Tatami makes it on the move.
        app.query = "chat".into();
        assert!(texts(&app).is_empty(), "no workspace has it");
        assert_eq!(
            app.empty_message(),
            "Enter: a new workspace chat, Code moved there"
        );
        key(&mut app, &ctx, Key::Enter);
        assert!(!app.visible, "hidden: Tatami moves the focus");
        let t = Instant::now();
        while calls.lock().unwrap().len() < 3 && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            *calls.lock().unwrap(),
            [
                "focus --window-id 1",
                "move-node-to-workspace chat",
                "rename-workspace chat chat"
            ]
        );
    }

    #[test]
    fn typing_at_the_root_still_lists_processes_and_windows() {
        let ctx = egui::Context::default();
        let mut reg = registry();
        reg.tatami = Some(crate::sources::TatamiSource::with_windows(vec![win(
            9, "Safari",
        )]));
        let mut app = PluckApp::for_test(reg);
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("safari".into())]);
        assert_eq!(app.query, "safari");
        // The listings went to their threads (the fakes list the same).
        frames_until(&mut app, &ctx, |a| {
            a.processes_at.is_some()
                && a.tatami_at.is_some()
                && !a.ps_run.busy()
                && !a.tatami_run.busy()
        });
        let rows = app.rows();
        assert!(rows.iter().any(|r| r.pid() == Some(731)), "{rows:?}");
        assert!(
            rows.iter().any(|r| r.tatami_handle() == Some(9)),
            "{rows:?}"
        );
    }

    // ───────── 3.32.0: big lists ─────────

    /// The panel at Cloud › S3 › fake-bucket › logs/ of the fake Kludge,
    /// `logs/` holding `n` keys, loaded.
    fn big_s3_app(n: usize) -> (PluckApp, Arc<crate::sources::kludge::tests::Fake>) {
        use crate::sources::kludge::tests::{fake, rows_of};
        let (mut k, f) = fake();
        f.s3.store(true, Ordering::Relaxed);
        f.big.store(n, Ordering::Relaxed);
        k.start_at(root::Start::Cloud);
        for p in [&[0][..], &[0, 0], &[0, 0, 0]] {
            rows_of(&mut k, p, "");
        }
        let mut reg = registry();
        reg.kludge = Some(k);
        let mut app = PluckApp::for_test(reg);
        app.view = View::In {
            source: SourceId::Kludge,
            section: 0,
            from_root: false,
            trail: Trail {
                path: vec![0, 0, 0],
                above: vec![(0, String::new()); 3],
            },
            group: None,
        };
        (app, f)
    }

    /// The median of `n` whole frames' times (no input), on egui's default
    /// screen (10,000 points tall: about 330 rows in view), or on a panel
    /// of `size`.
    fn median_frame(
        app: &mut PluckApp,
        ctx: &egui::Context,
        n: usize,
        size: Option<(f32, f32)>,
    ) -> Duration {
        let mut v: Vec<Duration> = (0..n)
            .map(|_| {
                let t = Instant::now();
                match size {
                    Some((w, h)) => frame_sized(app, ctx, vec![], w, h),
                    None => frame(app, ctx, vec![]),
                }
                t.elapsed()
            })
            .collect();
        v.sort();
        v[n / 2]
    }

    /// 3.32.0: "can you try it with s3 and other github loading a lot of
    /// data?" (the user). A level of 70,000 rows: a frame with nothing
    /// typed, and one with a word typed, each under 8 ms in a release
    /// run (a debug run only says what it took). Before 3.32.0 (release,
    /// egui's default screen): 116 ms, 114 ms for the frame a key was
    /// typed in, and 13 ms with a word typed.
    #[test]
    fn a_level_of_70000_rows_draws_a_frame_in_a_few_ms() {
        let ctx = egui::Context::default();
        let (mut app, _f) = big_s3_app(70_000);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.rows().len(), 70_000);
        let panel = Some((700.0, HEADER_HEIGHT + FOOTER_HEIGHT + 15.0 * ROW_HEIGHT));
        let idle = median_frame(&mut app, &ctx, 15, None);
        let idle_panel = median_frame(&mut app, &ctx, 15, panel);
        let t = Instant::now();
        frame(&mut app, &ctx, vec![egui::Event::Text("key-6999".into())]);
        let typed_frame = t.elapsed();
        frames_until(&mut app, &ctx, |a| a.rows().len() == 10);
        assert_eq!(app.rows().len(), 10, "key-69990 to key-69999");
        let typed = median_frame(&mut app, &ctx, 15, None);
        let typed_panel = median_frame(&mut app, &ctx, 15, panel);
        eprintln!(
            "70,000 rows: nothing typed {} µs a frame ({} µs on a 15-row panel); \
             the typing frame {} µs; a word typed {} µs a frame ({} µs on the panel)",
            idle.as_micros(),
            idle_panel.as_micros(),
            typed_frame.as_micros(),
            typed.as_micros(),
            typed_panel.as_micros()
        );
        if !cfg!(debug_assertions) {
            for (what, d) in [
                ("nothing typed", idle),
                ("nothing typed, panel", idle_panel),
                ("the typing frame", typed_frame),
                ("a word typed", typed),
                ("a word typed, panel", typed_panel),
            ] {
                assert!(d < Duration::from_millis(8), "{what}: {d:?}");
            }
        }
    }

    /// One whole frame on a screen of `w` × `h` points.
    fn frame_sized(
        app: &mut PluckApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        w: f32,
        h: f32,
    ) {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        )
        .textures_delta
        .clear();
    }

    fn footer(app: &PluckApp) -> String {
        app.view_footer_text()
    }

    /// 3.32.0: typed text over a big level goes to a worker after a
    /// pause: the frames go on while a held filter waits, what showed
    /// stays, the footer says `searching 70,000…`; the level is filtered
    /// once per typed change; clearing the text is instant.
    #[test]
    fn a_big_levels_text_is_filtered_on_a_worker_and_what_showed_stays() {
        let ctx = egui::Context::default();
        let (mut app, _f) = big_s3_app(70_000);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.rows().len(), 70_000);
        let before = app.rows_cache.borrow().built;
        let (go, wait) = mpsc::channel::<()>();
        app.filter_gate = Some(wait);
        frame(&mut app, &ctx, vec![egui::Event::Text("key-6999".into())]);
        assert_eq!(app.query, "key-6999");
        assert_eq!(app.rows().len(), 70_000, "what showed stays");
        // Past the pause the filter starts, held: the frames go on.
        let t = Instant::now();
        while !app.filter_run.busy() && t.elapsed() < Duration::from_secs(2) {
            frame(&mut app, &ctx, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.filter_run.busy(), "on its worker");
        assert!(t.elapsed() >= rows::FILTER_PAUSE.saturating_sub(Duration::from_millis(20)));
        for _ in 0..5 {
            let t = Instant::now();
            frame(&mut app, &ctx, vec![]);
            assert!(
                t.elapsed() < Duration::from_secs(1),
                "the frame did not wait"
            );
        }
        assert_eq!(app.rows().len(), 70_000, "still what showed");
        assert!(
            footer(&app).starts_with("searching 70,000…"),
            "{}",
            footer(&app)
        );
        go.send(()).unwrap();
        frames_until(&mut app, &ctx, |a| a.rows().len() == 10);
        assert_eq!(app.rows().len(), 10, "key-69990 to key-69999");
        assert!(!footer(&app).contains("searching"), "{}", footer(&app));
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
        }
        assert_eq!(
            app.rows_cache.borrow().built - before,
            1,
            "filtered once for the typed change"
        );
        // One more character: once more.
        frame(&mut app, &ctx, vec![egui::Event::Text("5".into())]);
        frames_until(&mut app, &ctx, |a| a.rows().len() == 1);
        assert_eq!(app.rows_cache.borrow().built - before, 2);
        // Cleared: the level's rows at once, nothing built.
        app.query.clear();
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.rows().len(), 70_000);
        assert_eq!(app.rows_cache.borrow().built - before, 2);
    }

    /// 3.32.0: a level under the big level filters on the frame, once per
    /// typed change, and its rows are kept between frames.
    #[test]
    fn a_small_levels_rows_are_built_once_per_change() {
        let ctx = egui::Context::default();
        let (mut app, _f) = big_s3_app(2_000);
        frame(&mut app, &ctx, vec![]);
        let before = app.rows_cache.borrow().built;
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
        }
        assert_eq!(app.rows_cache.borrow().built, before, "kept between frames");
        frame(&mut app, &ctx, vec![egui::Event::Text("key-0001".into())]);
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
        }
        assert_eq!(app.rows().len(), 10);
        assert_eq!(app.rows_cache.borrow().built - before, 1, "filtered once");
        assert!(
            !app.filter_run.busy() && app.filter_want.is_none(),
            "on the frame"
        );
    }

    /// 3.32.0: with 10,000 rows only the rows on screen are laid out; the
    /// highlighted row is scrolled to though it was not drawn, and a click
    /// picks the row under it.
    #[test]
    fn only_the_rows_on_screen_are_laid_out() {
        let ctx = egui::Context::default();
        let (mut app, _f) = big_s3_app(10_000);
        let (w, h) = (700.0, 400.0);
        frame_sized(&mut app, &ctx, vec![], w, h);
        frame_sized(&mut app, &ctx, vec![], w, h);
        let shown = ((h - HEADER_HEIGHT - FOOTER_HEIGHT) / ROW_HEIGHT).ceil() as usize;
        let (first, n) = app.drawn_rows.get();
        assert_eq!(first, 0);
        assert!(
            n >= shown && n <= shown + 2,
            "{n} rows drawn, {shown} on screen"
        );
        // Row 5,000 highlighted: scrolled to.
        app.selected = 5_000;
        app.scroll_to_selected = true;
        // (egui animates the scroll, 1/60 s a frame: past its end.)
        for _ in 0..90 {
            frame_sized(&mut app, &ctx, vec![], w, h);
        }
        let (first, n) = app.drawn_rows.get();
        assert!(
            (first..first + n).contains(&5_000),
            "drawn {first}..{}",
            first + n
        );
        assert!(n <= shown + 2);
        // A click on the row above it picks that row.
        let y = h - FOOTER_HEIGHT - ROW_HEIGHT * 1.5;
        let click = |pressed| egui::Event::PointerButton {
            pos: egui::pos2(100.0, y),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame_sized(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(100.0, y))],
            w,
            h,
        );
        frame_sized(&mut app, &ctx, vec![click(true)], w, h);
        frame_sized(&mut app, &ctx, vec![click(false)], w, h);
        assert_eq!(app.selected, 4_999);
    }

    /// 3.32.0: `rows::BIG_LEVEL` is where a filter on the frame starts to
    /// cost a frame: the time to filter that many S3 keys (text and a
    /// wildcard, Kludge) and paths (Repos), and 70,000, said; in a release
    /// run, `BIG_LEVEL` of each under 4 ms.
    #[test]
    fn the_big_level_filters_on_the_frame_in_a_few_ms() {
        use crate::sources::Source;
        use crate::sources::github::{Entry, Kind};
        use crate::sources::kludge::tests::settle;
        use crate::sources::repos::Tree;
        let best = |f: &dyn Fn() -> usize| {
            (0..5)
                .map(|_| {
                    let t = Instant::now();
                    std::hint::black_box(f());
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let mut said = Vec::new();
        for n in [rows::BIG_LEVEL, 70_000] {
            let (mut app, _f) = big_s3_app(n);
            let k = app.registry.kludge.as_mut().unwrap();
            let path = [0, 0, 0];
            // The whole folder listed, as a wildcard does.
            settle(k, &path, "*9.json", |k| {
                k.rows_at(&path, 0, "*9.json").len() > 1
            });
            assert_eq!(k.rows_at(&path, 0, "").len(), n);
            let s3 = best(&|| k.rows_at(&path, 0, "key-0049").len());
            let s3_glob = best(&|| k.rows_at(&path, 0, "*9.json").len());
            assert_eq!(k.rows_at(&path, 0, "*9.json").len(), n / 10);
            let entries: Vec<Entry> = (0..n)
                .map(|i| Entry {
                    path: format!("src/module{}/file{i:05}.rs", i % 40),
                    kind: Kind::Blob,
                    mode: "100644".into(),
                    size: 10,
                    sha: String::new(),
                })
                .collect();
            let tree = Tree::new("o", "r", "main", entries, false);
            let typed = crate::sources::browser::Typed::new("mod fil 49");
            let repos = best(&|| tree.search(&typed, crate::sources::repos::HITS_MAX).1);
            eprintln!(
                "{} entries filtered on the frame: S3 text {} µs, S3 wildcard {} µs, \
                 Repos paths {} µs",
                rows::grouped(n),
                s3.as_micros(),
                s3_glob.as_micros(),
                repos.as_micros()
            );
            said.push((n, s3, s3_glob, repos));
        }
        if !cfg!(debug_assertions) {
            let (_, s3, s3_glob, repos) = said[0];
            for (what, d) in [("S3 text", s3), ("S3 wildcard", s3_glob), ("Repos", repos)] {
                assert!(d < Duration::from_millis(4), "{what}: {d:?}");
            }
        }
    }

    /// 3.32.0: Enter while a big level's filter waits acts on what is
    /// typed: the filter is done on that frame.
    #[test]
    fn enter_while_a_big_filter_waits_acts_on_what_is_typed() {
        let ctx = egui::Context::default();
        let (mut app, _f) = big_s3_app(70_000);
        frame(&mut app, &ctx, vec![]);
        let (_go, wait) = mpsc::channel::<()>();
        app.filter_gate = Some(wait);
        frame(&mut app, &ctx, vec![egui::Event::Text("key-69995".into())]);
        assert_eq!(app.rows().len(), 70_000, "waiting");
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.rows().len(), 1);
        let title = app.detail_content().map(|d| d.title).unwrap_or_default();
        assert!(title.contains("key-69995"), "{title:?}");
    }

    // ───────── Unreleased: nothing held more than a day (`keep`) ─────────

    /// The hourly sweep a day on, the panel showing Kludge's notes with a
    /// row highlighted: the rows and the highlight stay. The clipboard's
    /// history and pins and the notes are never the sweep's. Hidden, the
    /// next sweep lets Kludge's level go (it lists again when shown), and
    /// `VALUES_HOLD` after the hide the values go, each once.
    #[test]
    fn the_sweep_keeps_what_shows_and_never_touches_the_users_content() {
        use crate::sources::kludge::tests::texts as ktexts;
        use crate::sources::sweep::{self, UNUSED, VALUES_HOLD};
        let ctx = egui::Context::default();
        let mut reg = registry();
        reg.clipboard = ClipboardSource::new(Snapshot {
            items: vec![
                text_item(1, "ssh -t megabox"),
                Item {
                    pinned: true,
                    ..text_item(2, "Hello world")
                },
            ],
            secrets: Vec::new(),
        });
        reg.kludge = Some(fake().0);
        let mut app = PluckApp::for_test(reg);
        let content = |app: &PluckApp| {
            let rows = |s: &dyn Source| {
                (0..s.sections().len().max(1))
                    .flat_map(|i| s.rows(i, ""))
                    .map(|r| format!("{r:?}"))
                    .collect::<Vec<_>>()
            };
            (rows(&app.registry.clipboard), rows(&app.registry.notes))
        };
        let mine = content(&app);
        open_level(&mut app, &ctx, &[2]);
        for _ in 0..3 {
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowDown, Modifiers::NONE)],
            );
        }
        let shown = texts(&app);
        let at = app.selected;
        let day = Instant::now() + UNUSED + Duration::from_secs(60);
        app.tick(day);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(texts(&app), shown);
        assert_eq!(app.selected, at);
        assert_eq!(content(&app), mine, "history, pins and notes untouched");
        // Hidden: an hour later, Kludge's levels go.
        app.hide(&ctx);
        let hid = app.hidden_at.expect("the hide is timed");
        app.tick(day + sweep::EVERY);
        let k = app.registry.kludge.as_ref().unwrap();
        assert_eq!(ktexts(&k.rows_at(&[2], 0, "")), ["(loading…)"]);
        assert_eq!(content(&app), mine);
        app.tick(hid + VALUES_HOLD);
        assert!(app.values_forgotten, "values go VALUES_HOLD after the hide");
        assert_eq!(content(&app), mine);
    }
}
