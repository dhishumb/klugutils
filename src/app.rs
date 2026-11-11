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

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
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
use crate::sources::clipboard::Tab;
use crate::sources::containers::{INFO_ROW, RowKind};
use crate::sources::env::KeyEditor;
use crate::sources::http::edit::{EditField, EditState};
use crate::sources::http::form::{self, Field};
use crate::sources::{self, Action, ContainerOp, Registry, Source, SourceId, TatamiThen, menu};
use crate::store::{self, Item, Kind, SlotItem};
use crate::{Event, focus, notes, paste, terminal};

mod editor;
mod jsonui;
mod preview;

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
}

/// Where the panel is: the list of sources, or inside one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum View {
    Root,
    In {
        source: SourceId,
        /// Index into the source's `sections()` (0 for a flat source).
        section: usize,
        /// Reached from the root: Left and Esc go back up instead of closing.
        from_root: bool,
        /// A tree source's level (empty for a flat source: its top).
        trail: Trail,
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
    /// `PluckApp::form_back`.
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
    /// A source, at the root: Enter opens it.
    Source(SourceId),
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
}

impl Row {
    /// The source this row belongs to (a root `Source` row: the one it opens).
    fn source(&self) -> SourceId {
        match self {
            Row::Item(_) | Row::Secret(_) => SourceId::Clipboard,
            Row::Line { source, .. } | Row::Source(source) | Row::Node { source, .. } => *source,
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

    /// The Tatami window a row stands for.
    fn tatami_handle(&self) -> Option<u64> {
        match self {
            Row::Line {
                source: SourceId::Tatami,
                id,
                ..
            } => Some(*id),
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
    let n = match event {
        Event::ShowMenu => sources::root_len_on_show(),
        // Always more processes than rows; size for the full panel. The
        // note editor takes the full panel too.
        Event::ShowProcesses | Event::NewNote | Event::ShowTatami => usize::MAX,
        // One dim `loading…` line until the worker's first listing.
        Event::ShowContainers => 1,
        // Kludge's top level: Profile … Open Kludge; Issei's: Projects …
        Event::ShowKludge => sources::kludge::TOP_ROWS,
        Event::ShowHttp => sources::http::TOP_ROWS,
        Event::ShowIssei => sources::issei::TOP_ROWS,
        Event::ShowArtifactory => sources::artifactory::TOP_ROWS,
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

/// The root's rows. No query: one row per source, in registry order.
/// A query: the sources whose name matches, then up to `ROOT_HITS`
/// matching rows of each source's first section.
fn root_rows(reg: &Registry, query: &str) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    let all = reg.sources();
    let mut out: Vec<Row> = all
        .iter()
        .filter(|s| sources::matches(s.name(), &q))
        .map(|s| Row::Source(s.id()))
        .collect();
    if !q.is_empty() {
        for s in &all {
            out.extend(s.rows(0, &q).into_iter().take(ROOT_HITS));
        }
    }
    out
}

/// What picking `row` at the root does: open a source, or whatever its
/// own source does with it.
fn root_action(reg: &Registry, row: &Row) -> Action {
    match row {
        Row::Source(id) => Action::Drill(*id),
        other => reg
            .get(other.source())
            .map_or(Action::Nothing, |s| s.activate(other)),
    }
}

/// A root search hit is drawn after its source's name, dim.
fn root_prefix<'a>(reg: &'a Registry, row: &Row) -> Option<&'a str> {
    match row {
        Row::Source(_) => None,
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
        Mode::Search => match view {
            View::Root => "Search".into(),
            View::In { source, trail, .. } => match reg.get(*source) {
                Some(s) if s.is_tree() => format!("Search {}", s.crumbs(&trail.path).join(" › ")),
                Some(s) => s.hint(),
                None => "Search".into(),
            },
            View::Note { .. } => "Label".into(),
            View::ImportCurl | View::EditSend => String::new(),
        },
    }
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

/// After showing, the window reports "unfocused" for a frame or two until
/// the OS makes it key. Don't treat that as the user clicking away.
const FOCUS_GRACE: Duration = Duration::from_millis(1000);
/// How often the Processes source re-runs `ps` while it is open.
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
    window_configured: bool,
    /// Can we synthesize the paste keystroke? Re-checked on every show so
    /// the footer hint clears as soon as the grant lands (no restart).
    accessibility_ok: bool,
    /// The monitor the panel opened on (under the cursor at show time).
    /// Resizes re-centre on it, so moving the mouse while typing never
    /// makes the panel jump screens.
    monitor: Option<MonitorRect>,
    /// (width, rows) the viewport was last sized for.
    applied: Option<(u32, usize)>,

    view: View,
    registry: Registry,
    mode: Mode,
    query: String,
    selected: usize,
    scroll_to_selected: bool,
    focus_search: bool,
    /// When the Processes source last ran `ps`.
    processes_at: Option<Instant>,
    /// When the Tatami source last listed the windows.
    tatami_at: Option<Instant>,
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
    /// thread, shown in the footer).
    outside_said: Arc<std::sync::Mutex<Option<String>>>,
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
    edit_ui: EditUi,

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
}

impl PluckApp {
    pub fn new(ctx: &egui::Context, rx: Receiver<Event>) -> Self {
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
        // Plyterm sessions an earlier run left behind (their window closed).
        terminal::reap_in_background();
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
            accessibility_ok: platform::accessibility_trusted(false),
            shown_at: None,
            window_configured: false,
            monitor: None,
            applied: None,
            view: clipboard_view(),
            registry: {
                let mut r = Registry::new();
                if let Some(k) = r.kludge.as_mut() {
                    k.set_profile(&cfg.kludge_profile);
                }
                if let Some(h) = r.http.as_mut() {
                    h.set_profile(&cfg.http_profile);
                    h.set_runprovider(&cfg.http_runprovider);
                }
                if let Some(i) = r.issei.as_mut() {
                    i.set_path(&cfg.issei_path);
                }
                if let Some(a) = r.artifactory.as_mut() {
                    a.set_config(
                        &cfg.artifactory_url,
                        &cfg.artifactory_repo,
                        &cfg.artifactory_alias,
                    );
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
            edit_ui: EditUi::new(),
            snap_gen: u64::MAX,
            cfg_gen: config::generation(),
            cfg,
            theme_pref: None,
            thumbs: HashMap::new(),
            thumb_req,
            thumb_rx,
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
            edit_ui: EditUi::new(),
            snap_gen: u64::MAX,
            cfg_gen: 0,
            cfg: Config::default(),
            theme_pref: None,
            thumbs: HashMap::new(),
            thumb_req,
            thumb_rx,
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
            }
            if let Some(a) = self.registry.artifactory.as_mut() {
                a.set_config(
                    &self.cfg.artifactory_url,
                    &self.cfg.artifactory_repo,
                    &self.cfg.artifactory_alias,
                );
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
                if let Some(h) = self.registry.http.as_mut() {
                    h.set_clipboard_curl(curl);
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
            View::Root | View::Note { .. } | View::ImportCurl | View::EditSend => None,
            View::In { source, .. } => Some(source),
        }
    }

    fn in_note(&self) -> bool {
        matches!(self.view, View::Note { .. })
    }

    fn in_form(&self) -> bool {
        self.view == View::ImportCurl
    }

    fn in_edit(&self) -> bool {
        self.view == View::EditSend
    }

    /// The list length the panel sizes for: the editor always takes the
    /// full panel.
    fn list_len(&self, rows: usize) -> usize {
        if self.in_note() || self.detail.is_some() {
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
    fn rows(&self) -> Vec<Row> {
        let q = match self.mode {
            Mode::Search => self.query.trim(),
            Mode::SaveSecret { .. } | Mode::Rename { .. } | Mode::KeyName | Mode::KeyValue => "",
        };
        match &self.view {
            View::Root => root_rows(&self.registry, q),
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
        if self.in_edit()
            && let Some(h) = self.registry.http.as_mut()
        {
            h.close_edit_form();
        }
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
        let opened = self.open_source();
        if opened == Some(SourceId::Processes) {
            self.refresh_processes(false);
        }
        if opened == Some(SourceId::Tatami) {
            self.refresh_tatami(false);
        }
        if opened == Some(SourceId::Containers)
            && let Some(c) = self.registry.containers.as_mut()
        {
            c.reset();
            terminal::reap_in_background();
        }
        // A tree source drops what it loaded long ago.
        if let Some(id) = opened
            && let Some(s) = self.registry.get_mut(id)
            && s.is_tree()
        {
            s.on_open();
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
            View::Note { .. } | View::ImportCurl | View::EditSend => Vec::new(),
        };
        let path = self
            .view
            .trail()
            .map(|t| t.path.clone())
            .unwrap_or_default();
        let at_root = self.view == View::Root;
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
                    self.mode = Mode::KeyValue;
                    self.query = v;
                    self.value_shown = false;
                    self.focus_search = true;
                    self.status = None;
                }
                Err(e) => self.status = Some((e, Instant::now())),
            }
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
        self.detail_rows = self.applied.map(|(_, rows)| rows);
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
            Op::Ask => {
                // The root's row: Ask Kludge… on what was typed there.
                let Some(child) = k.ask_child() else {
                    return;
                };
                let typed = self.query.trim().to_string();
                self.enter_view(View::open(SourceId::Kludge, 0, true));
                if let View::In { trail, .. } = &mut self.view {
                    trail.descend(child, child, String::new());
                }
                self.query = typed;
                self.search_from = None;
                self.selected = 0;
            }
            Op::More(n) => k.more_rows(n, &wake),
            Op::Pick { argv, root } => {
                k.set_picker(argv, root);
                self.drop_detail();
                self.descend(sources::kludge::PICK);
            }
            Op::RunIn(n) => {
                if k.run_in(n, &wake) {
                    self.ascend();
                }
            }
            Op::RunTyped { of, place } => {
                if k.run_at(of, place, &wake) {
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
        }
    }

    /// What Enter on an Issei place did: out of the picker, and Here in
    /// Pluck's run starts and shows.
    fn ran_in(&mut self, ctx: &egui::Context, r: sources::issei::RunIn) {
        use sources::issei::RunIn;
        match r {
            RunIn::Wait => {}
            RunIn::Started => {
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

    /// Back up to the root, with the source we came from highlighted.
    fn go_root(&mut self) {
        let came_from = self.open_source();
        self.enter_view(View::Root);
        if let Some(id) = came_from {
            self.selected = self
                .rows()
                .iter()
                .position(|r| matches!(r, Row::Source(s) if *s == id))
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

    /// Re-run `ps`. With `keep`, the highlight stays on the same process
    /// when it is still there.
    fn refresh_processes(&mut self, keep: bool) {
        let pid = if keep {
            self.rows().get(self.selected).and_then(Row::pid)
        } else {
            None
        };
        self.registry.processes.refresh();
        self.processes_at = Some(Instant::now());
        if let Some(pid) = pid
            && let Some(i) = self.rows().iter().position(|r| r.pid() == Some(pid))
        {
            self.selected = i;
        }
    }

    /// `ps` is due: every `PROCESS_REFRESH` while Processes is open, and
    /// at the root while a search is typed (its hits include processes;
    /// an empty root lists only the sources, so showing it runs no `ps`).
    fn processes_due(&self) -> bool {
        let wanted = match self.view {
            View::Root => !self.query.trim().is_empty(),
            View::In { source, .. } => source == SourceId::Processes,
            View::Note { .. } | View::ImportCurl | View::EditSend => false,
        };
        self.visible
            && wanted
            && self
                .processes_at
                .is_none_or(|t| t.elapsed() >= PROCESS_REFRESH)
    }

    /// Re-list Tatami's windows, keeping the highlight on the same window
    /// (with `keep`) when it is still there.
    fn refresh_tatami(&mut self, keep: bool) {
        let handle = if keep {
            self.rows().get(self.selected).and_then(Row::tatami_handle)
        } else {
            None
        };
        let Some(t) = self.registry.tatami.as_mut() else {
            return;
        };
        t.refresh();
        self.tatami_at = Some(Instant::now());
        if let Some(h) = handle
            && let Some(i) = self
                .rows()
                .iter()
                .position(|r| r.tatami_handle() == Some(h))
        {
            self.selected = i;
        }
    }

    /// The windows are due for a re-list: as for `ps` (`processes_due`).
    fn tatami_due(&self) -> bool {
        let wanted = match self.view {
            View::Root => !self.query.trim().is_empty(),
            View::In { source, .. } => source == SourceId::Tatami,
            View::Note { .. } | View::ImportCurl | View::EditSend => false,
        };
        self.visible
            && wanted
            && self.registry.tatami.is_some()
            && self
                .tatami_at
                .is_none_or(|t| t.elapsed() >= PROCESS_REFRESH)
    }

    /// Hide (no focus hand-back: Tatami moves the focus), then focus the
    /// window and do the follow-up on a worker thread.
    fn tatami_action(&mut self, ctx: &egui::Context, handle: u64, then: TatamiThen) {
        let Some(bin) = self.registry.tatami.as_ref().map(|t| t.bin().to_path_buf()) else {
            return;
        };
        self.hide(ctx);
        std::thread::spawn(move || {
            // Let the hide land before the focus moves.
            std::thread::sleep(Duration::from_millis(40));
            sources::tatami::act(&bin, handle, then);
        });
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
            View::Note { .. } | View::ImportCurl | View::EditSend => false,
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

    // ───────────────────────── show / hide ─────────────────────────

    /// Rows the panel should have room for right now.
    fn wanted_rows(&self, items: usize) -> usize {
        if self.in_form() || self.in_edit() {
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
        self.applied = Some((self.cfg.panel_width, rows));
        let Some(m) = self.monitor else {
            return;
        };
        let (pos, size) =
            platform::panel_viewport_frame(m, &self.cfg, rows, ctx.pixels_per_point());
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
    }

    /// Resize when the filtered row count (or the width) changed.
    fn fit_to_content(&mut self, ctx: &egui::Context, items: usize) {
        let rows = self.wanted_rows(items);
        if self.visible && self.applied != Some((self.cfg.panel_width, rows)) {
            self.reposition(ctx, rows);
        }
    }

    /// Show the panel on `view` (or, already visible, switch to it).
    fn show(&mut self, ctx: &egui::Context, view: View) {
        if !self.visible {
            // Snapshot the frontmost app BEFORE we take focus, so paste
            // can hand focus back to it.
            focus::capture_prev_app();
            self.accessibility_ok = platform::accessibility_trusted(false);
            self.monitor = platform::cursor_monitor();
        }
        self.enter_view(view);
        let rows = self.wanted_rows(self.list_len(self.rows().len()));
        self.reposition(ctx, rows);
        let what = match &self.view {
            View::Root => "root",
            View::In { source, .. } => source.log_name(),
            View::Note { .. } => "note",
            View::ImportCurl => "import curl",
            View::EditSend => "edit and send",
        };
        say!("panel shown ({what}, {rows} rows)");
        if !self.visible {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            self.visible = true;
            VISIBLE.store(true, Ordering::Release);
            self.shown_at = Some(Instant::now());
        }
    }

    /// Hide the panel. A pending `pluck menu` is answered "cancelled".
    fn hide(&mut self, ctx: &egui::Context) {
        // Every way out of the editor saves it (Esc, Ctrl+Enter, focus lost).
        self.commit_note();
        // A detail's token or secret does not outlive the panel; nor do
        // revealed profile values or a value being typed.
        self.drop_detail();
        if matches!(self.mode, Mode::KeyName | Mode::KeyValue) {
            self.mode = Mode::Search;
            self.query.clear();
        }
        self.value_shown = false;
        if let Some(i) = self.registry.issei.as_mut() {
            i.on_hide();
        }
        if let Some(a) = self.registry.artifactory.as_mut() {
            a.on_hide();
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
        self.visible = false;
        VISIBLE.store(false, Ordering::Release);
        self.shown_at = None;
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
                } else {
                    self.show(ctx, clipboard_view());
                }
            }
            // `pluck show`: open on the clipboard; if the panel is up on
            // another view (a menu, the launcher), switch to it.
            Event::Show => {
                if !self.visible || self.open_source() != Some(SourceId::Clipboard) {
                    self.cancel_menu();
                    self.show(ctx, clipboard_view());
                }
            }
            Event::ShowMenu => self.show(ctx, View::Root),
            // Again while the editor is up: save and close.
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
            Event::ShowKludge => {
                self.cancel_menu();
                self.show(ctx, View::open(SourceId::Kludge, 0, false));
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
            View::Root => root_action(&self.registry, &row),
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
            Action::Descend(child) => self.descend(child),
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
        let rect = ui.max_rect().shrink2(egui::vec2(PAD, 6.0));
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
                let mono = FontId::monospace(12.0);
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
                            egui::Label::new(RichText::new(text).font(mono).color(pal.fg)).wrap(),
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
                            let size = if run.is_some() { RUN_MONO } else { 12.0 };
                            let job = rich_job(&spans, self.revealed, pal, size);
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
        if newer {
            Field::ALL.to_vec()
        } else {
            vec![Field::Curl]
        }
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
    /// (`take_jump`), and the footer says where it went.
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
        if let Some(k) = self.registry.http.as_mut() {
            k.jump_to(imp.path.clone());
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
        self.status = Some((
            format!("added {} to {}", imp.name, imp.collection),
            Instant::now(),
        ));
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
                        if f == Field::Name && replace {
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
        let back = if self.in_edit() {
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
        if !self.visible || !self.in_edit() {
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
            self.edit_cancel(ctx);
            return;
        }
        let field = self.edit_ui.field;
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
                        let off = form.headers[i].off;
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
                            if off {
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
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Nothing here is saved to Kludge: it changes this one send only.",
                            )
                            .size(11.0)
                            .color(pal.dim),
                        )
                        .wrap(),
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
    fn edit_footer_text(&self) -> String {
        let m = MOD_LABEL;
        let mut v: Vec<String> = vec!["Tab next field".into()];
        if self.edit_ui.field.single_line() {
            v.push("Enter next field".into());
        }
        v.push(format!("{m}n add header"));
        if self.edit_ui.field.header().is_some() {
            v.push(format!("{m}Backspace remove header"));
        }
        v.push(format!("{m}Enter send once (not saved)"));
        v.push("Esc cancel".into());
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
            Row::Line { .. } | Row::Source(_) | Row::Node { .. } => {}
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
            self.close_detail();
            return;
        }
        if self.ascend() {
            return;
        }
        match self.view {
            View::In {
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
            self.close_detail();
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
        // Ctrl+j (3.18.0) copies a JSON body pretty-printed.
        if chord(Key::J)
            && let Some(msg) = self
                .registry
                .get_mut(source)
                .and_then(|s| s.copy_pretty(id))
        {
            self.status = Some((msg, Instant::now()));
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
        // A Running in Ply row's detail: Ctrl+g goes to its pane.
        if source == SourceId::Issei
            && chord(Key::G)
            && let Some(msg) = self
                .registry
                .issei
                .as_mut()
                .and_then(|i| i.focus(id, &wake))
        {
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
        // Ctrl+g on a "Running in Ply" row: go to its pane (Ply 3.2.0;
        // older, or another row: as before, not handled here).
        if chord(Key::G) {
            let wake = self.waker(ctx);
            if let Some(msg) = self
                .registry
                .issei
                .as_mut()
                .and_then(|i| i.focus(id, &wake))
            {
                self.status = Some((msg, Instant::now()));
                return true;
            }
        }
        // Ctrl+k on a "Running in Ply" row: close its pane through Ply.
        if chord(Key::K) {
            let wake = self.waker(ctx);
            if let Some(msg) = self.registry.issei.as_mut().and_then(|i| i.stop(id, &wake)) {
                self.status = Some((msg, Instant::now()));
            }
            return true;
        }
        // Ctrl+p on a launch row: its next launch's one-off env policy.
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
        if self.in_note() {
            self.handle_note_keys(ctx);
            return;
        }
        if self.in_form() {
            self.handle_form_keys(ctx);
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

        let in_save = !matches!(self.mode, Mode::Search);
        if consume(Modifiers::NONE, Key::Escape) {
            if in_save {
                if matches!(self.mode, Mode::KeyName | Mode::KeyValue)
                    && let Some(e) = self.editor_mut()
                {
                    e.cancel_edit();
                }
                self.mode = Mode::Search;
                self.query.clear();
                self.value_shown = false;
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
            if consume(Modifiers::NONE, Key::ArrowDown) && self.selected + 1 < items.len() {
                self.selected += 1;
                self.scroll_to_selected = true;
            }
            if consume(Modifiers::NONE, Key::ArrowUp) && self.selected > 0 {
                self.selected -= 1;
                self.scroll_to_selected = true;
            }
            // Left goes back up (a tree level, then the root), but only with
            // an empty search: otherwise it moves the caret, as in any text
            // field.
            if (self.opened_from_root() || self.depth() > 0)
                && self.query.is_empty()
                && consume(Modifiers::NONE, Key::ArrowLeft)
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
                Some(Row::Node { child: Some(c), .. })
                    if consume(Modifiers::NONE, Key::ArrowRight) =>
                {
                    self.descend(*c);
                    return;
                }
                _ => {}
            }
            let n = self.sections().len();
            let section = match self.view {
                View::In { section, .. } => section,
                View::Root | View::Note { .. } | View::ImportCurl | View::EditSend => 0,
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
                    }
                }
                // Ctrl+1–9 on a window: send it to that workspace.
                if let Some(handle) = selected.and_then(Row::tatami_handle) {
                    for (key, n) in DIGIT_KEYS {
                        if chord(key) {
                            self.tatami_action(ctx, handle, TatamiThen::ToWorkspace(n));
                            return;
                        }
                    }
                }
            }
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
                    self.mode = Mode::Search;
                    self.value_shown = false;
                    self.focus_search = true;
                    if let Some(msg) = msg {
                        self.status = Some((msg, Instant::now()));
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
    fn draw_header(&mut self, ui: &mut Ui, pal: &Palette) {
        // A detail view: its title in place of the search field; code's
        // with where it is (3.21.0).
        if let Some(d) = self.detail_content() {
            if let Some(cv) = self.code_view() {
                let job = preview::code_title(ui, &d.title, &cv.label, cv.hit, pal);
                ui.label(job);
                return;
            }
            let title = d.title;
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
            (View::In { source, trail, .. }, Mode::Search)
                if self.registry.get(*source).is_some_and(|s| s.is_tree()) =>
            {
                let crumbs = self
                    .registry
                    .get(*source)
                    .map(|s| s.crumbs(&trail.path))
                    .unwrap_or_default();
                let font = FontId::proportional(15.0);
                fit_crumbs(&crumbs, |t| {
                    ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), pal.dim))
                        .size()
                        .x
                        <= width - 8.0
                })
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
            View::Root | View::Note { .. } | View::ImportCurl | View::EditSend => 0,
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
    fn draw_footer(&mut self, ui: &mut Ui, pal: &Palette) {
        if let Some((msg, at)) = &self.status
            && at.elapsed() < STATUS_FOR
        {
            ui.label(RichText::new(msg.as_str()).size(11.0).color(pal.fg));
            return;
        }
        let clipboard = self.open_source() == Some(SourceId::Clipboard);
        let needs_ax = self.cfg.paste_on_select && !self.accessibility_ok;
        if clipboard && needs_ax && matches!(self.mode, Mode::Search) {
            let r = ui
                .add(
                    egui::Label::new(
                        RichText::new("Cmd+v to paste · click to enable Accessibility")
                            .size(11.0)
                            .color(pal.accent),
                    )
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
        if self.in_note()
            && let Some(place) = self.note_place()
        {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(place).size(11.0).color(pal.dim));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new(self.footer_text()).size(11.0).color(pal.dim));
                });
            });
            return;
        }
        ui.label(RichText::new(self.footer_text()).size(11.0).color(pal.dim));
    }

    fn footer_text(&self) -> String {
        if self.in_note() {
            return self.note_footer_text();
        }
        if self.in_form() {
            return self.form_footer_text();
        }
        if self.in_edit() {
            return self.edit_footer_text();
        }
        let m = MOD_LABEL;
        match self.mode {
            Mode::Search => {}
            Mode::KeyName => return "Enter next: its value   Esc cancel".to_string(),
            Mode::KeyValue => {
                let secret = self.editor().and_then(|e| e.edit_secret()) == Some(true);
                let mut v = vec!["Enter save".to_string()];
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
                hints.push("Left back".into());
            }
            hints.push("Esc".into());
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
        let mut hints: Vec<String> = match self.open_source() {
            None => vec!["Enter open".into(), format!("{m}, settings")],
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
                        format!("{m}, settings"),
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
                    v.push(format!("{m}, settings"));
                    v
                }
            }
            Some(SourceId::Menu) => vec!["Enter pick".into()],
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
                if let Some(e) = self.registry.tatami.as_ref().and_then(|t| t.error()) {
                    return e.to_string();
                }
                vec![
                    "Enter focus".into(),
                    format!("{m}1–9 to workspace"),
                    format!("{m}Backspace close"),
                ]
            }
        };
        if self.opened_from_root() || self.depth() > 0 {
            hints.push("Left back".into());
        }
        hints.push("Esc".into());
        hints.join("   ")
    }

    fn empty_message(&self) -> String {
        match self.view {
            View::Root | View::Note { .. } | View::ImportCurl | View::EditSend => {
                "No matches.".to_string()
            }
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

    fn draw_list(&mut self, ui: &mut Ui, pal: &Palette, items: &[Row]) -> Option<usize> {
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
        // Node rows of one list share a key column.
        let key_col = node_key_column(ui, items, &font, ui.available_width());
        // A hit's path fits its row (3.21.0): the room in characters.
        let char_w = preview::char_width(ui, &font, pal);
        area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, item) in items.iter().enumerate() {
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
                    Row::Line { .. } | Row::Source(_) | Row::Node { .. } => (None, None, false),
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
                if selected && self.scroll_to_selected {
                    resp.scroll_to_me(None);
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

fn node_key_column(ui: &Ui, items: &[Row], font: &FontId, width: f32) -> Option<f32> {
    let widths: Vec<f32> = items
        .iter()
        .filter_map(|r| match r {
            Row::Node {
                text,
                hint,
                child: None,
                dim: false,
                ..
            } if !hint.is_empty() => Some(
                ui.fonts_mut(|f| f.layout_no_wrap(one_line(text), font.clone(), Color32::WHITE))
                    .size()
                    .x,
            ),
            _ => None,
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
        form::Preview::Ready(p) => {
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
                job.append(a, 0.0, fg);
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
        Row::Source(_) => String::new(),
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
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent: the rounded panel below is the only thing drawn.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        if !self.window_configured {
            platform::configure_window(&*frame);
            self.window_configured = true;
        }
        self.frame_ui(root);
    }
}

impl PluckApp {
    /// One frame: events, keys, loads, then the panel drawn. Apart from
    /// `eframe::App::ui` (which configures the window first), the tests
    /// drive it with `Context::run_ui`, typed text and all.
    fn frame_ui(&mut self, root: &mut Ui) {
        let ctx = root.ctx().clone();
        self.sync_config(&ctx);
        self.sync_snapshot();
        self.sync_notes();
        self.receive_thumbs(&ctx);

        while let Ok(ev) = self.rx.try_recv() {
            self.handle_event(&ctx, ev);
        }

        if self.visible {
            let focused = ctx.input(|i| i.viewport().focused);
            let past_grace = self.shown_at.is_none_or(|t| t.elapsed() > FOCUS_GRACE);
            if focused == Some(false) && past_grace {
                say!("window lost focus");
                self.hide(&ctx);
            }
        }

        if self.processes_due() {
            self.refresh_processes(true);
        }
        if self.tatami_due() {
            self.refresh_tatami(true);
        }
        self.drive_containers(&ctx);
        self.track_query();
        self.drive_trees(&ctx);
        self.drive_form(&ctx);
        self.drive_edit(&ctx);

        let items = self.rows();
        self.selected = self.selected.min(items.len().saturating_sub(1));
        self.sync_json();
        self.handle_keys(&ctx, &items);
        self.sync_json();
        // Keys can hide the panel or leave the source: stop listing now.
        self.drive_containers(&ctx);
        self.drive_trees(&ctx);
        self.drive_form(&ctx);
        self.drive_edit(&ctx);
        // Keys can change what the list shows (view, section, mode, Settings).
        let items = if self.visible { self.rows() } else { items };
        self.selected = self.selected.min(items.len().saturating_sub(1));
        if self.visible && self.in_note() {
            self.note_autosave(&ctx);
            self.note_reload();
        }
        self.sync_preview(&ctx, &items);
        if let Some(msg) = self.outside_said.lock().ok().and_then(|mut s| s.take()) {
            self.status = Some((msg, Instant::now()));
        }
        self.fit_to_content(&ctx, self.list_len(items.len()));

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
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(header.shrink2(egui::vec2(PAD, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        if in_note {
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
                        if in_note {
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
                    self.activate_row(&ctx, items[i].clone());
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
        // No query: one Drill row per source, in registry order.
        let rows = super::root_rows(&reg, "");
        let actions: Vec<Action> = rows.iter().map(|r| root_action(&reg, r)).collect();
        assert_eq!(
            actions,
            [
                Action::Drill(SourceId::Clipboard),
                Action::Drill(SourceId::Notes),
                Action::Drill(SourceId::Processes),
                Action::Drill(SourceId::Menu),
            ]
        );
        assert!(rows.iter().all(|r| root_prefix(&reg, r).is_none()));
        // A source's name: only that source.
        let rows = super::root_rows(&reg, "clip");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(matches!(rows[0], Row::Source(SourceId::Clipboard)));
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
                Row::Item(_) | Row::Secret(_) => "item".into(),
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
        let at = app
            .rows()
            .iter()
            .position(|r| matches!(r, Row::Source(SourceId::Http)))
            .unwrap();
        assert!(
            matches!(app.rows()[at - 1], Row::Source(SourceId::Kludge)),
            "HTTP sits beside Kludge"
        );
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
        key(&mut app, &ctx, Key::Escape); // opened from the root: back there
        assert_eq!(app.view, View::Root);
        assert_eq!(app.selected, at, "HTTP highlighted");
        assert!(app.visible);
    }

    #[test]
    fn kludges_old_http_row_opens_http_and_its_hotkey_opens_it_too() {
        let ctx = egui::Context::default();
        let mut app = tree_app();
        app.enter_view(View::open(SourceId::Kludge, 0, true));
        app.selected = 1;
        assert!(
            app.footer_text().contains("Enter open HTTP"),
            "{}",
            app.footer_text()
        );
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.open_source(), Some(SourceId::Http));
        assert!(app.opened_from_root(), "Esc goes back to the root");
        app.hide(&ctx);
        app.handle_event(&ctx, crate::Event::ShowHttp);
        assert_eq!(app.open_source(), Some(SourceId::Http));
        assert!(!app.opened_from_root());
        assert_eq!(
            super::rows_on_show(20, crate::Event::ShowHttp),
            crate::sources::http::TOP_ROWS
        );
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
        app.selected = 2;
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
        assert_eq!(path(&app), [4, 2], "Esc leaves the detail, not the level");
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
        app.selected = app
            .rows()
            .iter()
            .position(|r| matches!(r, Row::Source(SourceId::Processes)))
            .unwrap();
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
            vec![0],
            vec![1],
            vec![1, 2],
            vec![1, 3],
            vec![1, 4, 0],
            vec![3],
            vec![4],
        ] {
            if let View::In { trail, .. } = &mut app.view {
                trail.path = p.clone();
            }
            for r in app.rows() {
                seen.extend(app.registry.kludge.as_ref().unwrap().keys(&r));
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
            .rows_at(&[4], 0, "")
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
            trail.path = vec![3, 0];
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
        assert_eq!(path(&app), [3, 0, sources::kludge::PICK]);
        assert!(app.query.is_empty());
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), [3, 0]);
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
        assert!(
            app.footer_text().contains("Ctrl+Shift+Enter edit and send"),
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
            "Tab next field   Enter next field   Ctrl+n add header   Ctrl+Enter send once (not saved)   Esc cancel"
        );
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
                vec![3, 0],
                &["kg", "search"][..],
                "fibonacci",
                "main",
                "(type to search code)",
            ),
            (
                vec![3, 1],
                &["kg", "symbol"][..],
                "mai",
                "main",
                "(type to search code (a symbol name))",
            ),
            (
                vec![8],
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
            open_level(&mut app, &ctx, &[3, 2 + i]);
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
        // The root: a row that opens Ask Kludge… on the same text.
        let (mut app, f) = kludge_app();
        app.enter_view(View::Root);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("fibonacci".into())]);
        let at = texts(&app)
            .iter()
            .position(|t| t == "Ask Kludge")
            .expect("the Ask Kludge row");
        assert!(
            !ran(&f, &["kg", "search"], "fibonacci"),
            "nothing runs at the root"
        );
        app.selected = at;
        app.search_from = None;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        assert_eq!(app.open_source(), Some(SourceId::Kludge));
        assert_eq!(path(&app), [8]);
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
        // Esc: Kludge's top, Ask Kludge… highlighted.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert_eq!((path(&app), app.selected), (vec![], 8));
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
            (vec![3, 0], q.as_str()),
            (vec![3, 1], "fib"),
            (vec![8], q.as_str()),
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
            open_level(&mut app, &ctx, &[3, i]);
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
        app.selected = 5;
        assert_eq!(texts(&app)[5], "Import curl");
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(app.view, View::ImportCurl);
        assert_eq!(
            form(&app).curl,
            CURL,
            "the clipboard's curl, its prompt gone"
        );
        assert_eq!(app.wanted_rows(0), FORM_ROWS);
        settle_form(&mut app, &ctx, known);
        assert_eq!(app.form_fields(), Field::ALL);
        assert_eq!(form(&app).name, "POST /v1/login");
        let footer = app.footer_text();
        assert_eq!(
            footer,
            "Tab next field   Enter newline   Shift+Tab back   Ctrl+Enter import   Esc cancel"
        );
        key(&mut app, &ctx, Key::Escape);
        assert_eq!(path(&app), Vec::<usize>::new(), "back at HTTP's top");
        assert_eq!(app.selected, 5, "on Import curl");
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
                .rows_at(&[0], 0, "")
                .len()
                > 1
        });
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![0];
        }
        settle_app(&mut app, &ctx, |a| texts(a).len() > 2);
        let i = texts(&app).iter().position(|t| t == "local env").unwrap();
        let http = vec![0, i, 0];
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
            trail.path = vec![0, i, 1];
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

    /// 3.16.0: with Ply 2.7.0, Enter on a launch opens "where should this
    /// run?" with the place picked last highlighted (3.17.4: while its
    /// session has a window open), and Enter there runs it in a new Ply
    /// tab and leaves the picker.
    #[test]
    fn an_issei_launch_asks_where_and_enter_twice_runs_it_in_ply() {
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
            trail.path = vec![2, 2];
        }
        settle_app(&mut app, &ctx, |a| {
            texts(a).len() == 12 && a.footer_text().starts_with("Enter where to run it")
        });
        app.selected = 0;
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [2, 2, crate::sources::issei::PICK]);
        settle_app(&mut app, &ctx, |a| a.selected == 3);
        assert_eq!(
            texts(&app),
            [
                "work · new pane here",
                "work · new tab",
                "demo · new pane here",
                "demo · new tab",
                "notes",
                "old",
                "New Ply session demo-shop in ~/src/demo-shop",
                "Here in Pluck"
            ]
        );
        assert_eq!(app.selected, 3, "the place picked last, its window open");
        key(&mut app, &ctx, Key::Enter);
        assert_eq!(path(&app), [2, 2], "out of the picker");
        assert!(app.detail.is_none());
        settle_app(&mut app, &ctx, |a| {
            a.status
                .as_ref()
                .is_some_and(|s| s.0.contains("running in Ply"))
        });
        assert!(ply.calls().iter().any(|c| c.starts_with(&[
            "run".into(),
            "demo".into(),
            "--tab".into()
        ])));
        assert!(!f.calls.lock().unwrap().iter().any(|c| c[0] == "launch"));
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
        // Run › demo-shop › local · run: Enter shows the launch.
        if let View::In { trail, .. } = &mut app.view {
            trail.path = vec![2, 2];
        }
        settle_app(&mut app, &ctx, |a| rows_of(a).len() == 12);
        app.selected = 0;
        assert!(app.footer_text().starts_with("Enter launch"));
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

    #[test]
    fn a_code_hits_lines_browse_copy_and_alt_down_goes_to_the_next_hit() {
        let ctx = egui::Context::default();
        let (mut app, _f) = kludge_app();
        app.visible = true;
        open_level(&mut app, &ctx, &[3, 0]);
        type_in(&mut app, &ctx, "main");
        assert_eq!(texts(&app), ["main", "main.py"]);
        app.selected = 0;
        frame(&mut app, &ctx, vec![key_event(Key::Enter, Modifiers::NONE)]);
        frames_until(&mut app, &ctx, |a| a.code_view().is_some());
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
        assert_eq!(said(&app), "copied python/main.py:20");
        for _ in 0..2 {
            frame(
                &mut app,
                &ctx,
                vec![key_event(Key::ArrowDown, Modifiers::NONE)],
            );
        }
        ctrl(&mut app, Key::P);
        assert_eq!(said(&app), "copied python/main.py:22");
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
        assert_eq!(said(&app), "copied 3 lines");
        // A plain move ends the selection; Ctrl+y the line.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::ArrowUp, Modifiers::NONE)],
        );
        assert_eq!(app.json_view().unwrap().anchor(), None);
        ctrl(&mut app, Key::Y);
        assert_eq!(said(&app), "copied line 23");
        // Ctrl+c: all the code.
        ctrl(&mut app, Key::C);
        assert_eq!(said(&app), "copied 9 lines");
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
        assert_eq!(path(&app), [3, 0, sources::kludge::PICK]);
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
        frame(&mut app, &ctx, vec![key_event(Key::O, Modifiers::CTRL)]);
        frame(&mut app, &ctx, vec![]);
        let d = app.detail.clone().expect("Ctrl+o opened it");
        assert_eq!(d.source, SourceId::Clipboard);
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
        assert_eq!(said(&app), "copied the body");
        // Nothing stored changed; Esc back to the list, the item as it was.
        frame(
            &mut app,
            &ctx,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.detail.is_none());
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
        open_level(&mut app, &ctx, &[3, 0]);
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
        assert_eq!(said(&app), "copied python/main.py:31");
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
        open_level(&mut app, &ctx, &[3, 0]);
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
        open_level(&mut app, &ctx, &[3, 1]);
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
}
