//! The Explorer tab — yazi-style three-pane file browser. Pulled out
//! of `kludge-core/src/tabs/files.rs` and renamed `ExplorerTab` →
//! `ExplorerTab` so the crate name and the type name agree. Core
//! crate — always built in.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub mod bookmarks;
pub mod bulk;
pub mod sizes;
pub mod trash;

use bookmarks::Bookmarks;
use sizes::Sizes;
use trash::Trash;

use crossterm::event::{Event, KeyCode};
use kludge_buffer::json_view::{JsonDoc, PaneKey, ViewerPane};
use kludge_buffer::markdown::{self, External, Launch, MarkdownView};
use kludge_buffer::registers::Registers;
use kludge_buffer::{Buffer, EditOutcome, GotoResult, LspAnswer, StatusKind, editor_command};
use kludge_lsp::LspManager;
use kludge_buffer::shared::SharedDocs;
use kludge_tab_api::{Attachment, ChatContext, HelpTable, SessionCtx, Tab, TabAction, TabRole};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use ratatui_image::{StatefulImage, picker::Picker, protocol::StatefulProtocol};

const PREVIEW_BYTE_LIMIT: u64 = 256 * 1024;
const PREVIEW_LINE_LIMIT: usize = 500;
const IMAGE_BYTE_LIMIT: u64 = 16 * 1024 * 1024;
/// How often `poll` stats the directory and the previewed file.
const DISK_CHECK: Duration = Duration::from_secs(1);

/// A path's `(mtime, len)` (`None` when it can't be stat'ed): the
/// directory's moves when an entry is added, removed or renamed, a
/// file's when it is rewritten.
type Stamp = Option<(SystemTime, u64)>;

fn stamp_of(path: &Path) -> Stamp {
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub struct ExplorerTab {
    cwd: PathBuf,
    /// Where `-` goes: the directory before the last change of `cwd`.
    prev_dir: Option<PathBuf>,
    /// Where `gh` goes (`$HOME`; tests set it).
    home: Option<PathBuf>,
    /// Every entry of `cwd`, sorted (dirs first, then `sort`).
    all: Vec<Arc<Entry>>,
    /// `f`: the live filter over `all` (case-insensitive substring);
    /// `entries` is what passes it.
    filter: String,
    /// The filter prompt has the keys (`f` until `Enter` / `Esc`).
    filter_typing: bool,
    /// `s` cycles, `S` reverses; `[files] sort` is the start.
    sort: SortKey,
    sort_rev: bool,
    /// `[files] sort` last applied, so a reload changes the order only
    /// when the setting did.
    sort_config: String,
    /// `[files] trash`: `dd` / `D` move to the trash; `X` is for good.
    trash_on: bool,
    /// The trash to use (the user's; tests: a temp HOME).
    trash: Option<Trash>,
    /// A one-key chord waiting for its second key (`g`, `b`, `'`).
    pending: Option<Pending>,
    /// `b{a-z}` / `'{a-z}`: directory bookmarks, shared by every session.
    bookmarks: Bookmarks,
    /// `z`: sizes counted on workers.
    sizes: Sizes,
    /// A size was counting at the last `poll` (one more redraw when it
    /// finishes).
    sizes_was_running: bool,
    /// `r` with marks: the names in a scratch vim buffer.
    bulk: Option<BulkRename>,
    /// Shared document text. The inline edit (`I`) must join the same
    /// document the Editor tab holds — otherwise the same file is live
    /// as two writable copies and whichever saves last wins silently.
    docs: SharedDocs,
    entries: Vec<Arc<Entry>>,
    parent_entries: Vec<Arc<Entry>>,
    parent_selected: Option<usize>,
    cursor: usize,
    show_hidden: bool,
    preview: Preview,
    /// The preview was dropped by `shed_caches`; the next render loads
    /// it again (once — the same read a cursor move does).
    preview_shed: bool,
    /// `]`: the preview (a read-only vim viewer) has the keys.
    preview_focus: bool,
    /// Where the preview's yanks go (the editor's registers: unnamed =
    /// the system clipboard).
    regs: Registers,
    picker: Picker,
    /// Whether the `chafa` binary is on `$PATH`. Detected once at
    /// construction. When true and the picker resolved to halfblocks
    /// mode (the common path inside Zellij / tmux / non-graphics
    /// terminals), image previews shell out to chafa instead of
    /// using `ratatui-image`'s built-in halfblocks renderer — chafa
    /// uses richer unicode blocks (sextants, quadrants, half-blocks)
    /// for roughly 4× the apparent resolution.
    chafa_available: bool,
    edit: Option<Buffer>,
    pending_action: Option<TabAction>,
    lsp: Arc<LspManager>,
    /// `/` asked fzf for a grep match.
    pending_grep: bool,
    clipboard: Option<Clipboard>,
    marked: HashSet<PathBuf>,
    prompt: Option<Prompt>,
    dd_pending: bool,
    status: Option<(String, StatusKind)>,
    /// The session (its child env goes to an external viewer).
    ctx: SessionCtx,
    /// `[ui] markdown_viewer`: what `O` runs on a markdown file (empty:
    /// the OS opener).
    markdown_viewer: String,
    /// An `O` launch in flight; its report lands in `poll`.
    launch: Option<Launch>,
    /// The terminal viewer `O` handed the shell (its name), until
    /// `after_resume`.
    viewer_running: Option<String>,
    /// The last disk check (`poll`, at most once per `DISK_CHECK`; tests
    /// reset it to `None`).
    disk_check_at: Option<Instant>,
    /// The listings were dropped by a day-idle shed (`Tab::shed_idle`):
    /// the name the cursor was on. The next poll, render or key re-reads
    /// them from disk and puts the cursor back on it.
    listing_shed: Option<Option<String>>,
    /// `cwd` and its parent as the listings last read them.
    cwd_stamp: Stamp,
    parent_stamp: Stamp,
    /// The previewed path and its stamp when the preview was read.
    preview_stamp: Option<(PathBuf, Stamp)>,
    /// Test hooks: how many times the listing / the preview was read.
    #[cfg(test)]
    listing_reads: usize,
    #[cfg(test)]
    preview_reads: usize,
}

/// The listing's order after "directories first".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortKey {
    Name,
    Modified,
    Size,
    Extension,
}

impl SortKey {
    fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "modified" | "mtime" | "time" => Self::Modified,
            "size" => Self::Size,
            "extension" | "ext" => Self::Extension,
            _ => Self::Name,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Name => Self::Modified,
            Self::Modified => Self::Size,
            Self::Size => Self::Extension,
            Self::Extension => Self::Name,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Modified => "modified",
            Self::Size => "size",
            Self::Extension => "extension",
        }
    }
}

/// A chord's first key, waiting for the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    /// `g`: `gg` top, `g.` the repo root, `gh` home.
    G,
    /// `b`: `b{a-z}` bookmarks this directory.
    Bookmark,
    /// `'`: the bookmark list is up; `{a-z}` jumps.
    Jump,
}

/// `r` with marks: the marked names in a scratch vim buffer.
struct BulkRename {
    buf: Buffer,
    paths: Vec<PathBuf>,
}

#[derive(Clone)]
struct Clipboard {
    paths: Vec<PathBuf>,
    mode: ClipMode,
}

#[derive(Clone, Copy)]
enum ClipMode {
    Copy,
    Cut,
}

enum Prompt {
    Create(String),
    Rename { input: String, target: PathBuf },
    /// `dd` / `D`: y / n, then to the trash (or for good with `[files]
    /// trash = false`).
    DeleteConfirm(Vec<PathBuf>),
    /// `X`: deleted for good once `yes` is typed.
    PermanentConfirm { paths: Vec<PathBuf>, input: String },
}

struct Entry {
    name: String,
    /// `name` lowercased, for the filter.
    lower: String,
    /// A directory, or a symlink to one.
    is_dir: bool,
    /// A symlink: where it points (as written in the link).
    link: Option<PathBuf>,
    size: u64,
    modified: Option<SystemTime>,
}

enum Preview {
    /// A text file: a read-only vim viewer, and each line's syntax
    /// colours as byte ranges.
    Text(Box<TextPreview>),
    Dir(Vec<Arc<Entry>>),
    Binary(u64),
    Image(Box<StatefulProtocol>),
    /// Cell-based image preview rendered via the `chafa` external
    /// binary. The path lives on the variant so we can re-run chafa
    /// at the current preview-pane dimensions; `cache` holds the last
    /// (cols, rows, lines) so we skip the fork+exec on idle frames.
    Chafa {
        path: PathBuf,
        cache: Option<(u16, u16, Vec<Line<'static>>)>,
    },
    External { kind: &'static str, size: u64 },
    Empty,
    Error(String),
}

/// A text preview: the viewer (`kludge_buffer::json_view::ViewerPane`)
/// and the syntect colours of each line (byte ranges, made once per file).
/// A markdown file also has its rendered view (`md`), shown unless `raw`
/// (`r` in the focused preview); its raw colours are made on the first
/// `r`.
struct TextPreview {
    pane: ViewerPane,
    segs: Vec<Vec<(usize, usize, Style)>>,
    md: Option<MarkdownView>,
    raw: bool,
    path: PathBuf,
}

fn highlight_segs(text: &str, path: &Path) -> Vec<Vec<(usize, usize, Style)>> {
    use kludge_buffer::syntax;
    let grammar = syntax::syntax_for(path, text.lines().next().unwrap_or(""));
    syntax::highlight_text(text, grammar)
        .into_iter()
        .map(|runs| {
            let mut at = 0;
            runs.into_iter()
                .map(|(t, st)| {
                    let r = (at, at + t.len(), st);
                    at += t.len();
                    r
                })
                .collect()
        })
        .collect()
}

impl TextPreview {
    fn new(text: &str, path: &Path) -> Self {
        Self {
            pane: ViewerPane::new(JsonDoc::plain(text.to_string(), "txt")),
            segs: highlight_segs(text, path),
            md: None,
            raw: false,
            path: path.to_path_buf(),
        }
    }

    /// A markdown file: rendered (laid out at the first frame); the raw
    /// pane's colours wait for `r`.
    fn markdown(text: &str, path: &Path) -> Self {
        Self {
            pane: ViewerPane::new(JsonDoc::plain(text.to_string(), "md")),
            segs: Vec::new(),
            md: Some(MarkdownView::new(text)),
            raw: false,
            path: path.to_path_buf(),
        }
    }

    /// The rendered view is in front.
    fn rendered(&self) -> bool {
        self.md.is_some() && !self.raw
    }

    /// The viewer in front (rendered or raw).
    fn front(&self) -> &ViewerPane {
        match &self.md {
            Some(md) if !self.raw => md.pane(),
            _ => &self.pane,
        }
    }

    fn front_mut(&mut self) -> &mut ViewerPane {
        match &mut self.md {
            Some(md) if !self.raw => md.pane_mut(),
            _ => &mut self.pane,
        }
    }

    /// `r`: raw <-> rendered (a markdown file only). Returns the label.
    fn toggle_raw(&mut self) -> Option<&'static str> {
        self.md.as_ref()?;
        self.raw = !self.raw;
        if self.raw && self.segs.is_empty() {
            self.segs = highlight_segs(&self.pane.doc.text, &self.path);
        }
        Some(if self.raw {
            "raw markdown"
        } else {
            "rendered markdown"
        })
    }
}

impl ExplorerTab {
    /// Yanks from the preview go to `regs` (tests: an in-memory store).
    #[doc(hidden)]
    pub fn set_registers(&mut self, regs: Registers) {
        self.regs = regs;
    }

    /// The preview pane has the keys (`]` from the listing): a read-only
    /// vim viewer over the file.
    fn preview_focused(&self) -> bool {
        self.preview_focus && self.edit.is_none() && matches!(self.preview, Preview::Text(_))
    }

    /// `O`: a markdown file in `[ui] markdown_viewer` (or the OS opener
    /// when that is empty), anything else in the OS opener, with the
    /// session's child env: a terminal viewer on the user's terminal
    /// (`TabAction::SuspendAndRun`, back in `after_resume`), the opener
    /// detached on a worker (its report lands in `poll`).
    fn open_external(&mut self) {
        let Some(path) = self.current_path().filter(|p| p.is_file()) else {
            return;
        };
        let viewer = if markdown::is_markdown_path(&path) {
            self.markdown_viewer.as_str()
        } else {
            ""
        };
        match markdown::open_external(viewer, &path, &self.cwd, self.ctx.child_env()) {
            External::Terminal { action, name } => {
                self.pending_action = Some(action);
                self.viewer_running = Some(name);
                self.status = None;
            }
            External::Detached(launch) => {
                self.launch = Some(launch);
                self.status = Some((
                    format!(
                        "opening {} ...",
                        path.file_name()
                            .map(|n| n.to_string_lossy())
                            .unwrap_or_default()
                    ),
                    StatusKind::Info,
                ));
            }
        }
    }

    /// One key for the focused preview: the viewer vocabulary; `[`, `h`
    /// at column 0 and `Esc` (nothing to drop) go back to the listing.
    fn preview_key(&mut self, key: &crossterm::event::KeyEvent) {
        let Preview::Text(tp) = &mut self.preview else {
            self.preview_focus = false;
            return;
        };
        // Keys before the first frame: lay the markdown out at a nominal
        // width (the frame re-lays it out to the pane's, keeping the line).
        if let Some(md) = tp.md.as_mut()
            && md.rendered().rows() == 0
        {
            md.ensure(80);
        }
        if !tp.front().busy() {
            match key.code {
                KeyCode::Char('[') => {
                    self.preview_focus = false;
                    return;
                }
                KeyCode::Char('h') | KeyCode::Left if tp.front().at_left_edge() => {
                    self.preview_focus = false;
                    return;
                }
                // A markdown file: raw <-> rendered.
                KeyCode::Char('r') => {
                    if let Some(label) = tp.toggle_raw() {
                        self.status = Some((label.into(), StatusKind::Info));
                    }
                    return;
                }
                KeyCode::Char('O') => {
                    self.open_external();
                    return;
                }
                _ => {}
            }
        }
        let pane = tp.front_mut();
        match pane.key(key, &self.regs) {
            PaneKey::Pass if key.code == KeyCode::Esc => {
                if pane.view.search.take().is_none() {
                    self.preview_focus = false;
                }
            }
            PaneKey::Pass | PaneKey::Done => {}
            PaneKey::Note(n) => self.status = Some((n, StatusKind::Info)),
            PaneKey::Error(e) => self.status = Some((e, StatusKind::Error)),
        }
    }

    pub fn new(picker: Picker, lsp: Arc<LspManager>, ctx: SessionCtx, docs: SharedDocs) -> Self {
        // Seed from the session's launch directory, not the process
        // cwd — under the daemon they're different things.
        let cwd = ctx.cwd_buf();
        let session = ctx.clone();
        let mut tab = Self {
            cwd,
            prev_dir: None,
            home: std::env::var_os("HOME").map(PathBuf::from),
            all: Vec::new(),
            filter: String::new(),
            filter_typing: false,
            sort: SortKey::Name,
            sort_rev: false,
            sort_config: "name".into(),
            trash_on: true,
            trash: Trash::native(),
            pending: None,
            bookmarks: Bookmarks::none(),
            sizes: Sizes::default(),
            sizes_was_running: false,
            bulk: None,
            docs,
            entries: Vec::new(),
            parent_entries: Vec::new(),
            parent_selected: None,
            cursor: 0,
            show_hidden: false,
            preview: Preview::Empty,
            preview_shed: false,
            preview_focus: false,
            regs: Registers::new(),
            picker,
            chafa_available: detect_chafa(),
            edit: None,
            pending_action: None,
            lsp,
            pending_grep: false,
            clipboard: None,
            marked: HashSet::new(),
            prompt: None,
            dd_pending: false,
            status: None,
            ctx: session,
            markdown_viewer: String::new(),
            launch: None,
            viewer_running: None,
            disk_check_at: None,
            listing_shed: None,
            cwd_stamp: None,
            parent_stamp: None,
            preview_stamp: None,
            #[cfg(test)]
            listing_reads: 0,
            #[cfg(test)]
            preview_reads: 0,
        };
        tab.refresh();
        tab
    }

    /// Share bookmarks through `kv` (`files/bookmarks`); without it they
    /// last the session.
    pub fn with_store(mut self, kv: Arc<dyn kludge_storage::KvStore>) -> Self {
        self.bookmarks = Bookmarks::with_store(kv);
        self.bookmarks.poll();
        self
    }

    /// Trash into `trash` (tests: a temp HOME).
    #[doc(hidden)]
    pub fn set_trash(&mut self, trash: Trash) {
        self.trash = Some(trash);
    }

    /// Change directory, remembering the one left for `-`.
    fn set_cwd(&mut self, dir: PathBuf) {
        if dir != self.cwd {
            self.prev_dir = Some(std::mem::replace(&mut self.cwd, dir));
            self.filter.clear();
            self.filter_typing = false;
        }
    }

    /// The name under the cursor, to find it again after a re-order.
    fn cursor_name(&self) -> Option<String> {
        self.entries.get(self.cursor).map(|e| e.name.clone())
    }

    /// Put the cursor on `name` when it is listed.
    fn select_name(&mut self, name: Option<&str>) -> bool {
        if let Some(n) = name
            && let Some(idx) = self.entries.iter().position(|e| e.name == n)
        {
            self.cursor = idx;
            return true;
        }
        false
    }

    /// `all` in the current order: directories first, then `sort`
    /// (`S` reverses that part; directories stay first).
    fn sort_all(&mut self) {
        let (key, rev) = (self.sort, self.sort_rev);
        self.all.sort_by(|a, b| {
            use std::cmp::Ordering;
            match (a.is_dir, b.is_dir) {
                (true, false) => return Ordering::Less,
                (false, true) => return Ordering::Greater,
                _ => {}
            }
            let by_name = || a.lower.cmp(&b.lower).then_with(|| a.name.cmp(&b.name));
            let o = match key {
                SortKey::Name => by_name(),
                // Newest / largest first: what you sort by these for.
                SortKey::Modified => b.modified.cmp(&a.modified).then_with(by_name),
                SortKey::Size => b.size.cmp(&a.size).then_with(by_name),
                SortKey::Extension => ext_of(&a.lower)
                    .cmp(ext_of(&b.lower))
                    .then_with(by_name),
            };
            if rev { o.reverse() } else { o }
        });
    }

    /// `entries` = what of `all` passes the filter.
    fn apply_filter(&mut self) {
        let needle = self.filter.to_lowercase();
        self.entries = if needle.is_empty() {
            self.all.clone()
        } else {
            self.all
                .iter()
                .filter(|e| e.lower.contains(&needle))
                .cloned()
                .collect()
        };
        if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len().saturating_sub(1);
        }
    }

    /// Re-order (a sort change), keeping the cursor's entry.
    fn resort(&mut self) {
        let keep = self.cursor_name();
        self.sort_all();
        self.apply_filter();
        self.select_name(keep.as_deref());
        self.update_preview();
    }

    /// The filter changed: narrow the listing, keeping the cursor's entry
    /// when it still passes.
    fn refilter(&mut self) {
        let keep = self.cursor_name();
        self.apply_filter();
        if !self.select_name(keep.as_deref()) {
            self.cursor = 0;
        }
        self.update_preview();
    }

    /// `R`: re-read the listing, the parent pane and the preview. The
    /// next disk check is a second away: everything was just read.
    fn refresh(&mut self) {
        self.disk_check_at = Some(Instant::now());
        self.reread_listing();
        self.sizes.clear_done();
        self.update_preview();
    }

    /// Re-read `cwd` (sort and filter re-applied, the cursor kept by
    /// name, else clamped) and the parent pane; the preview is the
    /// caller's. Stamps are taken before the reads, so a change landing
    /// during one is seen by the next check.
    fn reread_listing(&mut self) {
        #[cfg(test)]
        {
            self.listing_reads += 1;
        }
        let keep = self.cursor_name();
        let at = self.cursor;
        self.cwd_stamp = stamp_of(&self.cwd);
        self.all = list_dir_full(&self.cwd, self.show_hidden);
        self.sort_all();
        self.apply_filter();
        if !self.select_name(keep.as_deref()) {
            self.cursor = at.min(self.entries.len().saturating_sub(1));
        }
        self.reread_parent();
        if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len().saturating_sub(1);
        }
        self.marked.retain(|p| p.exists());
    }

    /// After a day-idle shed: read the listings again, the cursor on the
    /// name it was on (else where it was, clamped). Whether it did.
    fn restore_listing(&mut self) -> bool {
        let Some(keep) = self.listing_shed.take() else {
            return false;
        };
        self.reread_listing();
        self.select_name(keep.as_deref());
        true
    }

    /// The parent pane: `cwd`'s parent listed, `cwd` selected in it.
    fn reread_parent(&mut self) {
        if let Some(parent) = self.cwd.parent() {
            self.parent_stamp = stamp_of(parent);
            self.parent_entries = list_dir(parent, self.show_hidden);
            self.parent_selected = self.cwd.file_name().and_then(|n| {
                let name = n.to_string_lossy();
                self.parent_entries.iter().position(|e| e.name == name)
            });
        } else {
            self.parent_stamp = None;
            self.parent_entries.clear();
            self.parent_selected = None;
        }
    }

    /// The inline edit's LSP answers (from `poll`, never `render`):
    /// diagnostics / completion / hover, and the requests its keys made.
    /// A go-to answer in this file moves the cursor; in another file it
    /// opens the Editor there (`TabAction::OpenAt`); a picker answer
    /// (`gr`, symbols) points at the Editor. Whether anything arrived.
    fn poll_edit_lsp(&mut self) -> bool {
        let Some(edit) = self.edit.as_mut() else {
            return false;
        };
        let mut got = edit.refresh_lsp();
        if edit.take_host_request().is_some() {
            got = true;
            edit.set_status_info("gf / gx: open the file in the Editor tab (Enter) for those");
        }
        for a in edit.poll_lsp_requests() {
            got = true;
            match a {
                LspAnswer::Goto {
                    result: GotoResult::Found(locs),
                    ..
                } => {
                    let Some(loc) = locs.first() else { continue };
                    let Ok(path) = loc.uri.to_file_path() else {
                        continue;
                    };
                    let (line, col) = (loc.range.start.line, loc.range.start.character);
                    if path == edit.path {
                        edit.jump_to(line as usize, col as usize);
                    } else {
                        self.pending_action = Some(TabAction::OpenAt {
                            path,
                            line: Some(line + 1),
                            col: Some(col + 1),
                        });
                    }
                }
                // The buffer's status already says why.
                LspAnswer::Goto { .. } => {}
                _ => edit.set_status_info(
                    "that list opens in the Editor tab (Enter opens the file there)",
                ),
            }
        }
        got
    }

    /// Follow the disk (from `poll`, at most once per `DISK_CHECK`): a
    /// stat of `cwd`, its parent and the previewed path; a moved stamp
    /// re-reads that listing or the preview (keeping its scroll). Held
    /// while the inline edit, the bulk rename or a prompt is open - the
    /// stamps stay old, so the first check after it closes catches up.
    /// Whether anything was re-read.
    fn check_disk(&mut self) -> bool {
        let now = Instant::now();
        if self
            .disk_check_at
            .is_some_and(|t| now.duration_since(t) < DISK_CHECK)
        {
            return false;
        }
        self.disk_check_at = Some(now);
        if self.edit.is_some() || self.bulk.is_some() || self.prompt.is_some() {
            return false;
        }
        let mut changed = false;
        if stamp_of(&self.cwd) != self.cwd_stamp {
            let before = self.current_path();
            self.reread_listing();
            if self.current_path() != before {
                // The entry under the cursor went: preview its successor.
                self.preview_focus = false;
                if !self.preview_shed {
                    self.update_preview();
                }
            }
            changed = true;
        } else if let Some(parent) = self.cwd.parent()
            && stamp_of(parent) != self.parent_stamp
        {
            self.reread_parent();
            changed = true;
        }
        // A shed preview is re-read by the next render anyway.
        if !self.preview_shed
            && let Some((path, stamp)) = self.preview_stamp.as_ref()
            && self.current_path().as_ref() == Some(path)
            && stamp_of(path) != *stamp
            && !self.preview_held()
        {
            self.reload_preview();
            changed = true;
        }
        changed
    }

    /// The focused preview is mid-key (a count, a chord, a `/` query) or
    /// selecting: a re-read now would drop that, so it waits.
    fn preview_held(&self) -> bool {
        match &self.preview {
            Preview::Text(tp) if self.preview_focus => {
                let pane = tp.front();
                pane.busy() || pane.view.selecting()
            }
            _ => false,
        }
    }

    /// Re-read the preview of the same file, keeping where its viewer
    /// was (the cursor and scroll clamped to the new text; a markdown
    /// file stays rendered or raw, on the same source line).
    fn reload_preview(&mut self) {
        let kept = match &self.preview {
            Preview::Text(tp) => {
                let v = &tp.front().view;
                let line = tp
                    .md
                    .as_ref()
                    .filter(|_| !tp.raw)
                    .map(|md| md.rendered().source_of_row(v.cursor));
                Some((v.cursor, v.top, v.hscroll, v.keys.col, tp.raw, line))
            }
            _ => None,
        };
        self.update_preview();
        let (Some((cursor, top, hscroll, col, raw, line)), Preview::Text(tp)) =
            (kept, &mut self.preview)
        else {
            return;
        };
        if raw && tp.md.is_some() {
            tp.toggle_raw();
        }
        match (line, tp.md.as_mut()) {
            (Some(line), Some(md)) if !tp.raw => md.follow_source_line(line),
            _ => {
                let pane = tp.front_mut();
                let last = pane.doc.lines().saturating_sub(1);
                let v = &mut pane.view;
                v.cursor = cursor.min(last);
                v.top = top.min(v.cursor);
                v.hscroll = hscroll;
                v.keys.col = col.min(pane.doc.line(v.cursor).chars().count().saturating_sub(1));
            }
        }
    }

    fn update_preview(&mut self) {
        #[cfg(test)]
        {
            self.preview_reads += 1;
        }
        let Some(entry) = self.entries.get(self.cursor) else {
            self.preview = Preview::Empty;
            self.preview_stamp = None;
            return;
        };
        let path = self.cwd.join(&entry.name);
        // Taken before the read: a write during it shows at the next check.
        self.preview_stamp = Some((path.clone(), stamp_of(&path)));
        if entry.is_dir {
            self.preview = Preview::Dir(list_dir(&path, self.show_hidden));
            return;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase());
        if matches!(ext.as_deref(), Some("svg")) {
            self.preview = self.load_svg(&path);
            return;
        }
        if matches!(
            ext.as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
        ) {
            self.preview = self.load_image(&path);
            return;
        }
        if let Some(kind) = external_preview_kind(ext.as_deref()) {
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            self.preview = Preview::External { kind, size };
            return;
        }
        match fs::metadata(&path) {
            Ok(meta) => {
                let size = meta.len();
                if size > PREVIEW_BYTE_LIMIT {
                    self.preview = Preview::Binary(size);
                    return;
                }
                match fs::read(&path) {
                    Ok(bytes) if is_binary(&bytes) => {
                        self.preview = Preview::Binary(size);
                    }
                    Ok(bytes) if markdown::is_markdown_path(&path) => {
                        // Rendered: the whole file (under the byte cap),
                        // laid out at the first frame.
                        let text = String::from_utf8_lossy(&bytes);
                        self.preview = Preview::Text(Box::new(TextPreview::markdown(&text, &path)));
                    }
                    Ok(bytes) => {
                        let text = String::from_utf8_lossy(&bytes);
                        let truncated: String = text
                            .lines()
                            .take(PREVIEW_LINE_LIMIT)
                            .collect::<Vec<_>>()
                            .join("\n");
                        self.preview = Preview::Text(Box::new(TextPreview::new(&truncated, &path)));
                    }
                    Err(e) => self.preview = Preview::Error(e.to_string()),
                }
            }
            Err(e) => self.preview = Preview::Error(e.to_string()),
        }
    }

    fn load_svg(&self, path: &Path) -> Preview {
        // Chafa supports SVG natively (per `chafa --version` loaders),
        // so when we're in halfblocks mode we can skip the resvg
        // rasterization entirely and hand the SVG path straight to
        // chafa for a sharper symbol-based render.
        if self.chafa_available && self.picker_is_halfblocks() {
            return Preview::Chafa {
                path: path.to_path_buf(),
                cache: None,
            };
        }
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) => return Preview::Error(e.to_string()),
        };
        if bytes.len() as u64 > IMAGE_BYTE_LIMIT {
            return Preview::Binary(bytes.len() as u64);
        }
        let tree = match resvg::usvg::Tree::from_data(&bytes, &resvg::usvg::Options::default()) {
            Ok(t) => t,
            Err(e) => return Preview::Error(e.to_string()),
        };
        let size = tree.size();
        let (sw, sh) = (size.width(), size.height());
        if sw <= 0.0 || sh <= 0.0 {
            return Preview::Error("svg has zero size".into());
        }
        const MAX_DIM: f32 = 1024.0;
        let scale = (MAX_DIM / sw.max(sh)).min(1.0);
        let pw = (sw * scale).ceil().max(1.0) as u32;
        let ph = (sh * scale).ceil().max(1.0) as u32;
        let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(pw, ph) else {
            return Preview::Error("failed to allocate pixmap".into());
        };
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let Some(rgba) = image::RgbaImage::from_raw(pw, ph, pixmap.data().to_vec()) else {
            return Preview::Error("rgba buffer mismatch".into());
        };
        let dyn_img = image::DynamicImage::ImageRgba8(rgba);
        Preview::Image(Box::new(self.picker.new_resize_protocol(dyn_img)))
    }

    fn load_image(&self, path: &Path) -> Preview {
        match fs::metadata(path) {
            Ok(m) if m.len() > IMAGE_BYTE_LIMIT => return Preview::Binary(m.len()),
            Err(e) => return Preview::Error(e.to_string()),
            _ => {}
        }
        // Halfblocks via ratatui-image is the universal fallback, but
        // chafa renders the same image with quadrants / sextants / etc.
        // for ~4× the visible detail per cell. Prefer it whenever the
        // picker resolved to halfblocks and chafa is installed.
        if self.chafa_available && self.picker_is_halfblocks() {
            return Preview::Chafa {
                path: path.to_path_buf(),
                cache: None,
            };
        }
        let reader = match image::ImageReader::open(path)
            .and_then(|r| r.with_guessed_format())
        {
            Ok(r) => r,
            Err(e) => return Preview::Error(e.to_string()),
        };
        match reader.decode() {
            Ok(img) => Preview::Image(Box::new(self.picker.new_resize_protocol(img))),
            Err(e) => Preview::Error(e.to_string()),
        }
    }

    fn picker_is_halfblocks(&self) -> bool {
        matches!(
            self.picker.protocol_type(),
            ratatui_image::picker::ProtocolType::Halfblocks
        )
    }

    fn enter(&mut self) {
        let Some(entry) = self.entries.get(self.cursor) else {
            return;
        };
        let path = self.cwd.join(&entry.name);
        if !entry.is_dir {
            // Promote to the kludge Editor tab. Previously this
            // triggered an in-place yazi-style preview-edit, which
            // confused users expecting "Enter on a file = open in
            // the editor I just hit `3` to jump to." Inline preview
            // edit is still reachable via capital `I`.
            self.pending_action = Some(TabAction::OpenInEditorTab(path));
            return;
        }
        if path.is_dir() {
            self.set_cwd(path);
            self.cursor = 0;
            self.refresh();
        }
    }

    fn ascend(&mut self) {
        let Some(parent) = self.cwd.parent() else {
            return;
        };
        let prev_name = self.cwd.file_name().map(|n| n.to_string_lossy().into_owned());
        self.set_cwd(parent.to_path_buf());
        self.cursor = 0;
        self.refresh();
        if let Some(name) = prev_name
            && let Some(idx) = self.entries.iter().position(|e| e.name == name)
        {
            self.cursor = idx;
            self.update_preview();
        }
    }

    fn move_cursor(&mut self, delta: i32) {
        if self.entries.is_empty() {
            return;
        }
        let len = self.entries.len() as i32;
        self.cursor = (self.cursor as i32 + delta).rem_euclid(len) as usize;
        self.update_preview();
    }

    fn current_path(&self) -> Option<PathBuf> {
        self.entries
            .get(self.cursor)
            .map(|e| self.cwd.join(&e.name))
    }

    fn collect_for_clipboard(&self) -> Vec<PathBuf> {
        if !self.marked.is_empty() {
            let mut v: Vec<PathBuf> = self.marked.iter().cloned().collect();
            v.sort();
            v
        } else if let Some(p) = self.current_path() {
            vec![p]
        } else {
            Vec::new()
        }
    }

    fn yank(&mut self) {
        let paths = self.collect_for_clipboard();
        if paths.is_empty() {
            return;
        }
        let label = clipboard_label(&paths);
        self.clipboard = Some(Clipboard {
            paths,
            mode: ClipMode::Copy,
        });
        self.marked.clear();
        self.set_status(format!("yanked: {label}"), StatusKind::Info);
    }

    fn cut(&mut self) {
        let paths = self.collect_for_clipboard();
        if paths.is_empty() {
            return;
        }
        let label = clipboard_label(&paths);
        self.clipboard = Some(Clipboard {
            paths,
            mode: ClipMode::Cut,
        });
        self.marked.clear();
        self.set_status(format!("cut: {label}"), StatusKind::Info);
    }

    fn paste(&mut self) {
        let Some(clip) = self.clipboard.clone() else {
            self.set_status("clipboard empty".into(), StatusKind::Error);
            return;
        };
        if clip.paths.is_empty() {
            self.set_status("clipboard empty".into(), StatusKind::Error);
            return;
        }

        let mut succeeded = 0usize;
        let mut errors: Vec<String> = Vec::new();
        let mut last_dst: Option<PathBuf> = None;

        for src in &clip.paths {
            let Some(name) = src.file_name() else {
                errors.push("invalid source".into());
                continue;
            };
            let dst = unique_path(&self.cwd.join(name));
            let result = match clip.mode {
                ClipMode::Copy => copy_recursive(src, &dst),
                ClipMode::Cut => move_path(src, &dst),
            };
            match result {
                Ok(()) => {
                    succeeded += 1;
                    last_dst = Some(dst);
                }
                Err(e) => errors.push(format!(
                    "{}: {e}",
                    name.to_string_lossy()
                )),
            }
        }

        if matches!(clip.mode, ClipMode::Cut) && errors.is_empty() {
            self.clipboard = None;
        }

        self.refresh();
        if let Some(dst) = last_dst.as_ref()
            && let Some(idx) = self
                .entries
                .iter()
                .position(|e| Some(e.name.as_str()) == dst.file_name().and_then(|n| n.to_str()))
        {
            self.cursor = idx;
            self.update_preview();
        }

        let verb = match clip.mode {
            ClipMode::Copy => "pasted",
            ClipMode::Cut => "moved",
        };
        if errors.is_empty() {
            self.set_status(format!("{verb}: {succeeded} item(s)"), StatusKind::Info);
        } else if succeeded == 0 {
            self.set_status(
                format!("{verb} failed: {}", errors.join("; ")),
                StatusKind::Error,
            );
        } else {
            self.set_status(
                format!(
                    "{verb}: {succeeded} ok, {} failed ({})",
                    errors.len(),
                    errors.join("; ")
                ),
                StatusKind::Error,
            );
        }
    }

    fn toggle_mark(&mut self) {
        let Some(p) = self.current_path() else {
            return;
        };
        if !self.marked.remove(&p) {
            self.marked.insert(p);
        }
        if self.cursor + 1 < self.entries.len() {
            self.cursor += 1;
            self.update_preview();
        }
    }

    /// `M`: mark every entry of this directory; when they all are already,
    /// unmark them.
    fn mark_all(&mut self) {
        let here: Vec<PathBuf> = self.entries.iter().map(|e| self.cwd.join(&e.name)).collect();
        if !here.is_empty() && here.iter().all(|p| self.marked.contains(p)) {
            for p in &here {
                self.marked.remove(p);
            }
        } else {
            self.marked.extend(here);
        }
    }

    fn clear_marks(&mut self) {
        if !self.marked.is_empty() {
            let n = self.marked.len();
            self.marked.clear();
            self.set_status(format!("cleared {n} mark(s)"), StatusKind::Info);
        }
    }

    fn start_create(&mut self) {
        self.prompt = Some(Prompt::Create(String::new()));
    }

    fn start_rename(&mut self) {
        // Marked entries: rename them all in a scratch vim buffer.
        if !self.marked.is_empty() {
            let mut paths: Vec<PathBuf> = self.marked.iter().cloned().collect();
            paths.sort();
            let text = bulk::buffer_text(&paths);
            let mut buf = Buffer::scratch_host_persisted("[bulk rename]".into(), text);
            buf.status = Some((
                format!(
                    "{} name(s): edit them, :wq renames, :q! cancels - one line per entry",
                    paths.len()
                ),
                StatusKind::Info,
            ));
            self.bulk = Some(BulkRename { buf, paths });
            return;
        }
        if let Some(p) = self.current_path() {
            let cur = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            self.prompt = Some(Prompt::Rename {
                input: cur,
                target: p,
            });
        }
    }

    /// `dd` / `D`: the marked entries (or the cursor's), y / n first.
    fn start_delete(&mut self) {
        let paths = self.collect_for_clipboard();
        if !paths.is_empty() {
            self.prompt = Some(Prompt::DeleteConfirm(paths));
        }
    }

    /// `X`: the marked entries (or the cursor's), for good once `yes` is
    /// typed.
    fn start_permanent_delete(&mut self) {
        let paths = self.collect_for_clipboard();
        if !paths.is_empty() {
            self.prompt = Some(Prompt::PermanentConfirm {
                paths,
                input: String::new(),
            });
        }
    }

    /// Remove `paths` - to the trash when `to_trash`, else for good - and
    /// report the count.
    fn remove_all(&mut self, paths: &[PathBuf], to_trash: bool) {
        let mut ok = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for p in paths {
            let r = if to_trash {
                match self.trash.as_ref() {
                    Some(t) => t.put(p).map(|_| ()),
                    None => Err(std::io::Error::other("no trash ($HOME unset)")),
                }
            } else {
                remove_path(p)
            };
            match r {
                Ok(()) => {
                    ok += 1;
                    self.marked.remove(p);
                }
                Err(e) => errors.push(format!("{}: {e}", label_of(p))),
            }
        }
        self.refresh();
        let verb = if to_trash { "trashed" } else { "deleted" };
        let what = match (ok, paths.len()) {
            (1, 1) => label_of(&paths[0]),
            (n, _) => format!("{n} item(s)"),
        };
        if errors.is_empty() {
            self.set_status(format!("{verb}: {what}"), StatusKind::Info);
        } else {
            self.set_status(
                format!("{verb} {ok}, failed {} ({})", errors.len(), errors.join("; ")),
                StatusKind::Error,
            );
        }
    }

    /// A key while the bulk rename buffer is open: `:wq` applies (or
    /// refuses, the buffer staying open), `:q!` / a clean `Esc` cancel.
    fn bulk_event(&mut self, event: &Event) {
        let Some(b) = self.bulk.as_mut() else { return };
        match b.buf.handle_event_closing_on_esc(event) {
            EditOutcome::Continue => {}
            EditOutcome::Quit { force: true } => {
                self.bulk = None;
                self.set_status("rename cancelled".into(), StatusKind::Info);
            }
            EditOutcome::Quit { force: false } | EditOutcome::QuitAndRun(_) => {
                let text = b.buf.text();
                match bulk::plan(&b.paths, &text) {
                    Err(e) => {
                        // Refused before anything moved; the edit stays.
                        b.buf.status = Some((e, StatusKind::Error));
                    }
                    Ok(renames) if renames.is_empty() => {
                        self.bulk = None;
                        self.set_status("rename: nothing changed".into(), StatusKind::Info);
                    }
                    Ok(renames) => {
                        let result = bulk::apply(&renames);
                        self.bulk = None;
                        self.marked.clear();
                        self.refresh();
                        match result {
                            Ok(n) => self.set_status(format!("renamed {n} item(s)"), StatusKind::Info),
                            Err(e) => self.set_status(format!("rename failed: {e}"), StatusKind::Error),
                        }
                    }
                }
            }
            EditOutcome::Command(cmd) => {
                b.buf.status = Some((
                    format!("`{cmd}`: :wq renames, :q! cancels"),
                    StatusKind::Error,
                ));
            }
        }
    }

    /// `b{a-z}`: bookmark this directory.
    fn set_bookmark(&mut self, c: char) {
        self.bookmarks.set(c, self.cwd.clone());
        self.set_status(
            format!("bookmark {c}: {}", self.cwd.display()),
            StatusKind::Info,
        );
    }

    /// `'{a-z}`: go to bookmark `c`.
    fn jump_bookmark(&mut self, c: char) {
        match self.bookmarks.marks.get(&c).cloned() {
            Some(dir) if dir.is_dir() => self.go_dir(dir),
            Some(dir) => self.set_status(
                format!("bookmark {c}: {} is gone", dir.display()),
                StatusKind::Error,
            ),
            None => self.set_status(format!("no bookmark {c} (b{c} sets it)"), StatusKind::Error),
        }
    }

    /// Browse `dir` from its top.
    fn go_dir(&mut self, dir: PathBuf) {
        self.set_cwd(dir);
        self.cursor = 0;
        self.refresh();
    }

    /// `-`: the previous directory.
    fn go_prev(&mut self) {
        match self.prev_dir.clone() {
            Some(d) if d.is_dir() => self.go_dir(d),
            _ => self.set_status("no previous directory".into(), StatusKind::Error),
        }
    }

    /// `gh`: home.
    fn go_home(&mut self) {
        match self.home.clone() {
            Some(h) if h.is_dir() => self.go_dir(h),
            _ => self.set_status("$HOME is not set".into(), StatusKind::Error),
        }
    }

    /// `g.`: the root of the git repo `cwd` is in.
    fn go_repo_root(&mut self) {
        match repo_root(&self.cwd) {
            Some(r) => self.go_dir(r),
            None => self.set_status("not inside a git repo".into(), StatusKind::Error),
        }
    }

    /// `L`: follow the symlink under the cursor - into the directory it
    /// points at, or to the file it points at (in its directory).
    fn follow_link(&mut self) {
        let Some(e) = self.entries.get(self.cursor).cloned() else { return };
        if e.link.is_none() {
            self.set_status(format!("{} is not a symlink", e.name), StatusKind::Error);
            return;
        }
        let path = self.cwd.join(&e.name);
        match path.canonicalize() {
            Ok(t) if t.is_dir() => self.go_dir(t),
            Ok(t) => self.navigate_to(&t),
            Err(err) => self.set_status(format!("{}: broken link ({err})", e.name), StatusKind::Error),
        }
    }

    /// `z`: count the size of the marked entries (or the cursor's).
    fn start_sizes(&mut self) {
        let paths = self.collect_for_clipboard();
        let n = paths.len();
        for p in paths {
            self.sizes.start(p);
        }
        if n > 0 {
            self.set_status(format!("counting {n} item(s) | Esc stops"), StatusKind::Info);
        }
    }

    fn submit_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        match prompt {
            Prompt::Create(input) => {
                let name = input.trim();
                if name.is_empty() {
                    return;
                }
                let is_dir = name.ends_with('/');
                let trimmed = name.trim_end_matches('/');
                let dst = self.cwd.join(trimmed);
                let result = if is_dir {
                    fs::create_dir_all(&dst).map(|()| format!("created dir: {trimmed}"))
                } else {
                    if let Some(parent) = dst.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&dst)
                        .map(|_| format!("created: {trimmed}"))
                };
                match result {
                    Ok(msg) => {
                        self.refresh();
                        if let Some(idx) = self
                            .entries
                            .iter()
                            .position(|e| Some(e.name.as_str()) == dst.file_name().and_then(|n| n.to_str()))
                        {
                            self.cursor = idx;
                            self.update_preview();
                        }
                        self.set_status(msg, StatusKind::Info);
                    }
                    Err(e) => self.set_status(format!("create failed: {e}"), StatusKind::Error),
                }
            }
            Prompt::Rename { input, target } => {
                let name = input.trim();
                if name.is_empty() {
                    return;
                }
                let dst = self.cwd.join(name);
                match fs::rename(&target, &dst) {
                    Ok(()) => {
                        self.refresh();
                        if let Some(idx) = self
                            .entries
                            .iter()
                            .position(|e| Some(e.name.as_str()) == dst.file_name().and_then(|n| n.to_str()))
                        {
                            self.cursor = idx;
                            self.update_preview();
                        }
                        self.set_status(format!("renamed -> {name}"), StatusKind::Info);
                    }
                    Err(e) => self.set_status(format!("rename failed: {e}"), StatusKind::Error),
                }
            }
            Prompt::DeleteConfirm(paths) => {
                let to_trash = self.trash_on;
                self.remove_all(&paths, to_trash);
            }
            Prompt::PermanentConfirm { paths, input } => {
                if input.trim() == "yes" {
                    self.remove_all(&paths, false);
                } else {
                    self.set_status("not deleted (type yes to delete for good)".into(), StatusKind::Info);
                }
            }
        }
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        // Where the terminal cursor goes: after a prompt's input.
        let mut cursor_col = None;
        let line = if let Some(prompt) = &self.prompt {
            match prompt {
                Prompt::Create(input) => {
                    let before = vec![
                        Span::styled(
                            " new ",
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::LightCyan)
                                .bold(),
                        ),
                        Span::raw(" "),
                        Span::raw(input.clone()),
                    ];
                    cursor_col = Some(kludge_tab_api::spans_width(&before));
                    let mut spans = before;
                    spans.push(Span::styled(
                        "   (trailing / for directory, Esc cancel)",
                        Style::default().fg(Color::DarkGray),
                    ));
                    Line::from(spans)
                }
                Prompt::Rename { input, target } => {
                    let name = target
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    let spans = vec![
                        Span::styled(
                            " rename ",
                            Style::default().fg(Color::Black).bg(Color::LightYellow).bold(),
                        ),
                        Span::raw(" "),
                        Span::styled(name, Style::default().fg(Color::DarkGray)),
                        Span::styled(" -> ", Style::default().fg(Color::DarkGray)),
                        Span::raw(input.clone()),
                    ];
                    cursor_col = Some(kludge_tab_api::spans_width(&spans));
                    Line::from(spans)
                }
                Prompt::DeleteConfirm(targets) => {
                    let verb = if self.trash_on { " trash " } else { " delete " };
                    Line::from(vec![
                        Span::styled(
                            verb,
                            Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            targets_label(targets),
                            Style::default().fg(Color::LightRed).bold(),
                        ),
                        Span::styled(" ? (y/n) ", Style::default().fg(Color::DarkGray)),
                    ])
                }
                Prompt::PermanentConfirm { paths, input } => {
                    let before = vec![
                        Span::styled(
                            " delete for good ",
                            Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            targets_label(paths),
                            Style::default().fg(Color::LightRed).bold(),
                        ),
                        Span::styled(
                            " - type yes + Enter (Esc keeps): ",
                            Style::default().fg(Color::DarkGray),
                        ),
                        Span::raw(input.clone()),
                    ];
                    cursor_col = Some(kludge_tab_api::spans_width(&before));
                    Line::from(before)
                }
            }
        } else if self.filter_typing {
            let before = vec![
                Span::styled(
                    " filter ",
                    Style::default().fg(Color::Black).bg(Color::LightCyan).bold(),
                ),
                Span::raw(" "),
                Span::raw(self.filter.clone()),
            ];
            cursor_col = Some(kludge_tab_api::spans_width(&before));
            let mut spans = before;
            spans.push(Span::styled(
                format!(
                    "   {} of {} | Enter keep, Esc clear",
                    self.entries.len(),
                    self.all.len()
                ),
                Style::default().fg(Color::DarkGray),
            ));
            Line::from(spans)
        } else if let Some((msg, kind)) = &self.status {
            let color = match kind {
                StatusKind::Info => Color::LightGreen,
                StatusKind::Error => Color::LightRed,
            };
            Line::from(Span::styled(msg.clone(), Style::default().fg(color)))
        } else {
            Line::raw("")
        };
        frame.render_widget(Paragraph::new(line), area);
        if let Some(col) = cursor_col {
            kludge_tab_api::place_cursor_at_col(frame, area, col);
        }
    }

    /// A terminal paste into the create / rename prompt: its first line.
    fn paste_into_prompt(&mut self, text: &str) {
        if let Some(
            Prompt::Create(s) | Prompt::Rename { input: s, .. } | Prompt::PermanentConfirm { input: s, .. },
        ) = self.prompt.as_mut()
        {
            s.push_str(&kludge_tab_api::paste_line(text));
        } else if self.filter_typing {
            self.filter.push_str(&kludge_tab_api::paste_line(text));
            self.refilter();
        }
    }

    fn handle_prompt_event(&mut self, key: &crossterm::event::KeyEvent) {
        let Some(prompt) = self.prompt.as_mut() else {
            return;
        };
        match prompt {
            Prompt::Create(s) => match key.code {
                KeyCode::Char(c) => s.push(c),
                KeyCode::Backspace => {
                    s.pop();
                }
                KeyCode::Esc => {
                    self.prompt = None;
                }
                KeyCode::Enter => self.submit_prompt(),
                _ => {}
            },
            Prompt::Rename { input, .. } => match key.code {
                KeyCode::Char(c) => input.push(c),
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Esc => {
                    self.prompt = None;
                }
                KeyCode::Enter => self.submit_prompt(),
                _ => {}
            },
            Prompt::DeleteConfirm(_) => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.submit_prompt(),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.prompt = None;
                }
                _ => {}
            },
            Prompt::PermanentConfirm { input, .. } => match key.code {
                KeyCode::Char(c) => input.push(c),
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Esc => {
                    self.prompt = None;
                }
                KeyCode::Enter => self.submit_prompt(),
                _ => {}
            },
        }
    }

    fn set_status(&mut self, msg: String, kind: StatusKind) {
        self.status = Some((msg, kind));
    }

    fn navigate_to(&mut self, path: &Path) {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd.join(path)
        };
        let abs = abs.canonicalize().unwrap_or(abs);
        let parent = abs.parent().map(Path::to_path_buf).unwrap_or(abs.clone());
        let name = abs
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string);
        self.set_cwd(parent);
        self.cursor = 0;
        self.refresh();
        if let Some(n) = name
            && let Some(idx) = self.entries.iter().position(|e| e.name == n)
        {
            self.cursor = idx;
            self.update_preview();
        }
    }

    fn open_in_default(&mut self) {
        let Some(p) = self.current_path() else {
            return;
        };
        let label = p.display().to_string();
        match open_in_default_app(&p, &self.ctx.child_env()) {
            Ok(()) => self.set_status(format!("opened: {label}"), StatusKind::Info),
            Err(e) => self.set_status(format!("open failed: {e}"), StatusKind::Error),
        }
    }

    fn copy_path_to_clipboard(&mut self) {
        let Some(p) = self.current_path() else {
            return;
        };
        let text = p.display().to_string();
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(text.clone())) {
            Ok(()) => self.set_status(format!("copied: {text}"), StatusKind::Info),
            Err(e) => self.set_status(format!("copy failed: {e}"), StatusKind::Error),
        }
    }

    /// A key while the filter prompt has the keys: type to narrow,
    /// `Enter` keeps the filter and gives the keys back, `Esc` drops it.
    fn filter_key(&mut self, key: &crossterm::event::KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filter_typing = false;
                self.filter.clear();
                self.refilter();
            }
            KeyCode::Enter => self.filter_typing = false,
            KeyCode::Backspace => {
                if self.filter.pop().is_none() {
                    self.filter_typing = false;
                }
                self.refilter();
            }
            KeyCode::Down => self.move_cursor(1),
            KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char(c) => {
                self.filter.push(c);
                self.refilter();
            }
            _ => {}
        }
    }

    /// A chord's second key (`gg` / `g.` / `gh`, `b{a-z}`, `'{a-z}`);
    /// anything else (Esc included) drops the chord.
    fn chord_key(&mut self, pending: Pending, key: &crossterm::event::KeyEvent) {
        let KeyCode::Char(c) = key.code else { return };
        match (pending, c) {
            (Pending::G, 'g') => {
                self.cursor = 0;
                self.update_preview();
            }
            (Pending::G, '.') => self.go_repo_root(),
            (Pending::G, 'h') => self.go_home(),
            (Pending::Bookmark, c) if c.is_ascii_lowercase() => self.set_bookmark(c),
            (Pending::Jump, c) if c.is_ascii_lowercase() => self.jump_bookmark(c),
            _ => {}
        }
    }

    /// `name`, `size desc`, ... for the title and the status line.
    fn sort_label(&self) -> String {
        format!(
            "{}{}",
            self.sort.label(),
            if self.sort_rev { " rev" } else { "" }
        )
    }

    /// The listing's bottom title: the sort, the filter.
    fn listing_footer(&self) -> String {
        let mut t = format!("[{}]", self.sort_label());
        if self.filter_typing || !self.filter.is_empty() {
            t.push_str(&format!("  f:{}", self.filter));
            if self.filter_typing {
                t.push('_');
            }
            t.push_str(&format!(" {}/{}", self.entries.len(), self.all.len()));
        }
        t
    }

    fn open_editor(&mut self, path: PathBuf) {
        if let Ok(buf) = Buffer::open(&self.lsp, path, Some(self.docs.clone())) {
            self.edit = Some(buf);
        }
    }
}

impl Tab for ExplorerTab {
    fn name(&self) -> &str {
        "Explorer"
    }

    fn role(&self) -> TabRole {
        TabRole::Explorer
    }

    /// The directory being browsed is the workspace to search.
    fn search_root(&self) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }

    /// Detached long enough: drop the preview (a decoded image or the
    /// highlighted text) and the inline editor's render caches.
    fn shed_caches(&mut self) {
        self.preview = Preview::Empty;
        self.preview_shed = true;
        if let Some(b) = self.edit.as_mut() {
            b.shed_caches();
        }
    }

    /// A day unused: drop the listings too (one row per entry of `cwd`
    /// and its parent - a big folder's are megabytes); they come back
    /// from disk on the next poll, render or key, the cursor on its name.
    /// Marks, the filter, the sort and the cursor stay. Not while an
    /// inline edit, a bulk rename or a prompt works on them.
    fn shed_idle(&mut self) {
        if self.edit.is_some() || self.bulk.is_some() || self.prompt.is_some() {
            return;
        }
        if self.listing_shed.is_none() {
            self.listing_shed = Some(self.cursor_name());
        }
        self.all = Vec::new();
        self.entries = Vec::new();
        self.parent_entries = Vec::new();
        self.parent_selected = None;
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.restore_listing();
        if std::mem::take(&mut self.preview_shed) {
            self.update_preview();
        }
        let footer_visible = self.prompt.is_some() || self.status.is_some() || self.filter_typing;
        let (body, footer) = if footer_visible {
            let v = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(area);
            (v[0], Some(v[1]))
        } else {
            (area, None)
        };

        let cols = Layout::horizontal([
            Constraint::Percentage(20),
            Constraint::Percentage(30),
            Constraint::Fill(1),
        ])
        .split(body);

        let editing = self.edit.is_some() || self.bulk.is_some();
        render_listing(
            frame,
            cols[0],
            &short_title(self.cwd.parent()),
            &self.parent_entries,
            self.parent_selected,
            false,
            None,
            None,
            None,
        );
        let cwd_marks: Vec<bool> = if self.marked.is_empty() {
            Vec::new()
        } else {
            self.entries
                .iter()
                .map(|e| self.marked.contains(&self.cwd.join(&e.name)))
                .collect()
        };
        let sizes: Vec<Option<String>> = if self.sizes.is_empty() {
            Vec::new()
        } else {
            self.entries
                .iter()
                .map(|e| {
                    self.sizes.get(&self.cwd.join(&e.name)).map(|(b, done)| {
                        format!("{}{}", sizes::human(b), if done { "" } else { "..." })
                    })
                })
                .collect()
        };
        // ` +hidden` must survive a narrow pane: the path gives way to it
        // (the border and the title's two spaces take 4 cells).
        let cwd_title = if self.show_hidden {
            const MARK: &str = " +hidden";
            let room = (cols[1].width as usize)
                .saturating_sub(4 + MARK.len())
                .min(40);
            format!("{}{MARK}", short_title_max(Some(&self.cwd), room))
        } else {
            short_title(Some(&self.cwd))
        };
        render_listing(
            frame,
            cols[1],
            &cwd_title,
            &self.entries,
            (!self.entries.is_empty()).then_some(self.cursor),
            !editing,
            Some(&cwd_marks),
            Some(&sizes),
            Some(&self.listing_footer()),
        );
        if let Some(edit) = self.edit.as_mut() {
            // LSP answers drain in `poll`, never here.
            edit.render_with_focus(frame, cols[2], true);
        } else if let Some(b) = self.bulk.as_mut() {
            b.buf.render_with_focus(frame, cols[2], true);
        } else if self.pending == Some(Pending::Jump) {
            render_bookmarks(frame, cols[2], &self.bookmarks.marks);
        } else {
            let link = self
                .entries
                .get(self.cursor)
                .and_then(|e| e.link.as_ref())
                .map(|t| t.display().to_string());
            render_preview(frame, cols[2], &mut self.preview, self.preview_focus, link.as_deref());
        }

        if let Some(footer_area) = footer {
            self.render_footer(frame, footer_area);
        }
    }

    fn captures_input(&self) -> bool {
        self.edit.is_some()
            || self.bulk.is_some()
            || self.prompt.is_some()
            || self.filter_typing
            // A chord's second key (`gg`, `b{a-z}`, `'{a-z}`) must reach
            // the tab, not the shell's `q` / `i` / `~`.
            || self.pending.is_some()
            || matches!(&self.preview, Preview::Text(tp) if self.preview_focus && tp.front().typing())
    }

    /// `[ui] markdown_viewer`, for `O`.
    fn config_changed(&mut self, config: &Arc<kludge_config::Config>) {
        self.markdown_viewer = config.ui.markdown_viewer.clone();
        self.trash_on = config.files.trash;
        // The starting sort - re-applied only when the setting changed,
        // so a reload keeps an `s` the user pressed.
        if config.files.sort != self.sort_config {
            self.sort_config = config.files.sort.clone();
            self.sort = SortKey::parse(&config.files.sort);
            self.sort_rev = false;
            self.resort();
        }
    }

    fn claims_digit_key(&self, _c: char) -> bool {
        // The focused preview is a vim viewer: digits are counts.
        self.preview_focused()
    }

    fn claims_help_key(&self) -> bool {
        // ... and `?` searches back.
        self.preview_focused()
    }

    /// Keep the inline edit on the shared document: adopt another
    /// session's edits (and its dirty flag) without waiting for a key.
    fn poll(&mut self) -> bool {
        let mut changed = self.restore_listing();
        if let Some(r) = self.launch.as_ref().and_then(Launch::poll) {
            self.launch = None;
            self.status = Some(match r {
                Ok(m) => (m, StatusKind::Info),
                Err(e) => (e, StatusKind::Error),
            });
            changed = true;
        }
        // A bookmark set in another session; a size still counting.
        changed |= self.bookmarks.poll();
        let running = self.sizes.running();
        changed |= running || std::mem::replace(&mut self.sizes_was_running, running);
        // The directory and the preview follow the disk.
        changed |= self.check_disk();
        changed |= self.poll_edit_lsp();
        changed | self.edit.as_mut().is_some_and(Buffer::sync_shared)
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn after_resume(&mut self, success: bool) {
        // Back from the markdown viewer: a failed exit says so.
        if let Some(name) = self.viewer_running.take()
            && !success
        {
            self.status = Some((format!("{name} exited with an error"), StatusKind::Error));
        }
        self.refresh();
    }

    fn fzf_selected(&mut self, selection: Option<String>) {
        if !std::mem::take(&mut self.pending_grep) {
            return;
        }
        let Some(path) = selection.as_deref().and_then(parse_grep_selection) else {
            return;
        };
        self.navigate_to(&path);
    }

    /// Every Files table, the browse pane first: the one source of the
    /// tab's help (the `?` modal, the key reference, `keys.md`).
    fn help_tables(&self) -> Vec<&'static HelpTable> {
        FILES_TABLES.to_vec()
    }

    /// The state's table (browse, the preview, the inline edit, a prompt,
    /// a confirm, the filter, the bookmarks, the bulk rename).
    fn here_table(&self) -> Option<&'static HelpTable> {
        Some(self.here())
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let mut attachments = Vec::new();
        let summary;
        if let Some(edit) = self.edit.as_ref() {
            let dirty = if edit.dirty { " (dirty)" } else { "" };
            summary = format!("editing {}{}", edit.path.display(), dirty);
            if edit.dirty {
                // A secret file's text never goes to a chat turn.
                let body = if kludge_storage::is_secret_path(&edit.path.to_string_lossy()) {
                    kludge_storage::SECRET_FILE_WITHHELD.to_string()
                } else {
                    String::from(edit.editor.lines.clone())
                };
                attachments.push(Attachment::Text {
                    label: format!("dirty buffer | {}", edit.path.display()),
                    body,
                });
            } else {
                attachments.push(Attachment::File {
                    path: edit.path.clone(),
                    range: None,
                });
            }
        } else if let Some(path) = self.current_path() {
            let kind = self
                .entries
                .get(self.cursor)
                .map(|e| if e.is_dir { "dir" } else { "file" })
                .unwrap_or("file");
            summary = format!("browsing {} | cursor on {} ({kind})", self.cwd.display(), path.display());
            if kind == "file" {
                attachments.push(Attachment::File {
                    path,
                    range: None,
                });
            }
        } else {
            summary = format!("browsing {}", self.cwd.display());
        }
        Some(ChatContext {
            kind: "files",
            summary,
            attachments,
        })
    }

    fn handle_event(&mut self, event: &Event) {
        self.restore_listing();
        if let Some(edit) = self.edit.as_mut() {
            // Decide on current shared state: another session's unsaved
            // work in this file must make `:q` / `Esc` refuse here too.
            edit.sync_shared();
            match edit.handle_event_closing_on_esc(event) {
                EditOutcome::Continue => {}
                EditOutcome::Quit { .. } => {
                    self.edit = None;
                    self.update_preview();
                }
                EditOutcome::QuitAndRun(action) => {
                    self.edit = None;
                    self.update_preview();
                    self.pending_action = Some(action);
                }
                EditOutcome::Command(cmd) => {
                    // The Files-tab inline editor only knows :w / :q / :wq.
                    // Multi-buffer / split commands are routed to the Editor
                    // tab; `:e <path>` promotes us there directly.
                    if let Some(rest) = cmd.strip_prefix(":e ").or_else(|| cmd.strip_prefix(":edit ")) {
                        let path = PathBuf::from(rest.trim());
                        let resolved = if path.is_absolute() {
                            path
                        } else {
                            self.cwd.join(path)
                        };
                        self.edit = None;
                        self.update_preview();
                        self.pending_action = Some(TabAction::OpenInEditorTab(resolved));
                    } else if let Some(edit) = self.edit.as_mut() {
                        edit.status = Some((
                            format!("`{cmd}` - use the Editor tab for multi-buffer / splits"),
                            StatusKind::Error,
                        ));
                    }
                }
            }
            return;
        }

        if self.bulk.is_some() {
            self.bulk_event(event);
            return;
        }

        if let Event::Paste(text) = event {
            self.paste_into_prompt(text);
            return;
        }
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }

        if self.prompt.is_some() {
            self.handle_prompt_event(key);
            return;
        }

        if self.filter_typing {
            self.filter_key(key);
            return;
        }

        if let Some(p) = self.pending.take() {
            self.chord_key(p, key);
            return;
        }

        if self.dd_pending {
            self.dd_pending = false;
            if matches!(key.code, KeyCode::Char('d')) {
                self.start_delete();
                return;
            }
        }

        self.status = None;

        if self.preview_focused() {
            self.preview_key(key);
            return;
        }
        self.preview_focus = false;

        match key.code {
            KeyCode::Char(']') if matches!(self.preview, Preview::Text(_)) => {
                self.preview_focus = true;
            }
            // `Esc`: stop a size count first, then drop the filter.
            KeyCode::Esc => {
                if self.sizes.cancel() {
                    self.set_status("size count stopped".into(), StatusKind::Info);
                } else if !self.filter.is_empty() {
                    self.filter.clear();
                    self.refilter();
                }
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char('h') | KeyCode::Left => self.ascend(),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => self.enter(),
            KeyCode::Char('g') => self.pending = Some(Pending::G),
            KeyCode::Home => {
                self.cursor = 0;
                self.update_preview();
            }
            KeyCode::Char('G') | KeyCode::End => {
                if !self.entries.is_empty() {
                    self.cursor = self.entries.len() - 1;
                    self.update_preview();
                }
            }
            KeyCode::Char('.') => {
                self.show_hidden = !self.show_hidden;
                self.refresh();
                let state = if self.show_hidden { "shown" } else { "hidden" };
                self.set_status(format!("hidden files: {state}"), StatusKind::Info);
            }
            KeyCode::Char('R') => self.refresh(),
            KeyCode::Char('m') => self.toggle_mark(),
            KeyCode::Char('M') => self.mark_all(),
            KeyCode::Char('u') => self.clear_marks(),
            KeyCode::Char('y') => self.yank(),
            KeyCode::Char('x') => self.cut(),
            KeyCode::Char('p') => self.paste(),
            KeyCode::Char('a') => self.start_create(),
            KeyCode::Char('r') => self.start_rename(),
            KeyCode::Char('d') => self.dd_pending = true,
            KeyCode::Char('D') => self.start_delete(),
            KeyCode::Char('X') => self.start_permanent_delete(),
            KeyCode::Char('f') => {
                self.filter_typing = true;
            }
            KeyCode::Char('s') => {
                self.sort = self.sort.next();
                self.resort();
                self.set_status(format!("sort: {}", self.sort_label()), StatusKind::Info);
            }
            KeyCode::Char('S') => {
                self.sort_rev = !self.sort_rev;
                self.resort();
                self.set_status(format!("sort: {}", self.sort_label()), StatusKind::Info);
            }
            KeyCode::Char('b') => self.pending = Some(Pending::Bookmark),
            KeyCode::Char('\'') => {
                self.bookmarks.poll();
                self.pending = Some(Pending::Jump);
            }
            KeyCode::Char('-') => self.go_prev(),
            KeyCode::Char('z') => self.start_sizes(),
            KeyCode::Char('L') => self.follow_link(),
            KeyCode::Char('e') => {
                if let Some(entry) = self.entries.get(self.cursor)
                    && !entry.is_dir
                {
                    let path = self.cwd.join(&entry.name);
                    let (program, mut args) = editor_command();
                    args.push(path.display().to_string());
                    self.pending_action = Some(TabAction::SuspendAndRun {
                        program,
                        args,
                        cwd: self.cwd.clone(),
                    });
                }
            }
            KeyCode::Char('E') => {
                if let Some(entry) = self.entries.get(self.cursor)
                    && !entry.is_dir
                {
                    let path = self.cwd.join(&entry.name);
                    self.pending_action = Some(TabAction::OpenInEditorTab(path));
                }
            }
            // `I` — open the file in the *inline* preview-pane
            // editor (yazi-style three-pane edit). Was on Enter
            // before; now opt-in so the default `Enter` goes to
            // the kludge Editor tab.
            KeyCode::Char('I') => {
                if let Some(entry) = self.entries.get(self.cursor)
                    && !entry.is_dir
                {
                    let path = self.cwd.join(&entry.name);
                    self.open_editor(path);
                }
            }
            KeyCode::Char('o') => self.open_in_default(),
            KeyCode::Char('O') => self.open_external(),
            KeyCode::Char('Y') => self.copy_path_to_clipboard(),
            KeyCode::Char('/') => {
                self.pending_grep = true;
                self.pending_action = Some(TabAction::FzfSelect {
                    producer: grep_cmd(),
                    fzf_args: vec![
                        "--prompt=grep> ".into(),
                        "--delimiter=:".into(),
                        "--with-nth=1,4..".into(),
                    ],
                    cwd: self.cwd.clone(),
                });
            }
            _ => {}
        }
    }
}

pub(crate) fn has_program(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|p| {
                let candidate = p.join(name);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn grep_cmd() -> Vec<String> {
    if has_program("rg") {
        vec![
            "rg".into(),
            "--column".into(),
            "--line-number".into(),
            "--no-heading".into(),
            "--color=never".into(),
            "--smart-case".into(),
            "".into(),
        ]
    } else {
        vec![
            "grep".into(),
            "-rn".into(),
            "--exclude-dir=.git".into(),
            "".into(),
            ".".into(),
        ]
    }
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

pub(crate) fn move_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Err(rename_err) = fs::rename(src, dst) {
        copy_recursive(src, dst).map_err(|_| rename_err)?;
        remove_path(src)?;
    }
    Ok(())
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn unique_path(base: &Path) -> PathBuf {
    if !base.exists() {
        return base.to_path_buf();
    }
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = base.extension().and_then(|s| s.to_str()).map(str::to_string);
    for i in 1..u32::MAX {
        let new_name = match &ext {
            Some(e) => format!("{stem}.{i}.{e}"),
            None => format!("{stem}.{i}"),
        };
        let candidate = base.with_file_name(new_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    base.to_path_buf()
}

fn parse_grep_selection(s: &str) -> Option<PathBuf> {
    let path = s.split(':').next()?.trim();
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

fn external_preview_kind(ext: Option<&str>) -> Option<&'static str> {
    match ext? {
        "pdf" => Some("PDF"),
        "doc" | "docx" => Some("MS Word"),
        "xls" | "xlsx" | "xlsm" => Some("MS Excel"),
        "ppt" | "pptx" => Some("MS PowerPoint"),
        "odt" => Some("OpenDocument Text"),
        "ods" => Some("OpenDocument Spreadsheet"),
        "odp" => Some("OpenDocument Presentation"),
        "rtf" => Some("Rich Text"),
        "pages" => Some("Apple Pages"),
        "numbers" => Some("Apple Numbers"),
        "key" => Some("Apple Keynote"),
        _ => None,
    }
}

fn open_in_default_app(path: &Path, env: &[(String, String)]) -> std::io::Result<()> {
    let (program, prefix_args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(target_os = "windows") {
        ("cmd", &["/C", "start", ""])
    } else {
        ("xdg-open", &[])
    };
    let mut cmd = std::process::Command::new(program);
    for a in prefix_args {
        cmd.arg(a);
    }
    cmd.arg(path);
    // The session's child env, `PATH` included (the opener is looked up
    // on it): the rule for every spawn a session makes for the user.
    kludge_tab_api::apply_env(&mut cmd, env);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

/// One directory entry; `meta` also reads its size and mtime (a stat -
/// the browsed directory only, where the sort can use them).
fn read_entry(d: &fs::DirEntry, show_hidden: bool, meta: bool) -> Option<Entry> {
    let name = d.file_name().to_string_lossy().into_owned();
    if !show_hidden && name.starts_with('.') {
        return None;
    }
    let ft = d.file_type().ok();
    let is_link = ft.is_some_and(|t| t.is_symlink());
    let link = is_link.then(|| fs::read_link(d.path()).unwrap_or_default());
    // A symlink to a directory browses like one.
    let is_dir = if is_link {
        d.path().is_dir()
    } else {
        ft.is_some_and(|t| t.is_dir())
    };
    let (size, modified) = if meta {
        match d.metadata() {
            Ok(m) => (m.len(), m.modified().ok()),
            Err(_) => (0, None),
        }
    } else {
        (0, None)
    };
    Some(Entry {
        lower: name.to_lowercase(),
        name,
        is_dir,
        link,
        size,
        modified,
    })
}

/// A directory's entries, name order, dirs first (the parent pane, a
/// directory preview).
fn list_dir(path: &Path, show_hidden: bool) -> Vec<Arc<Entry>> {
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = rd
        .filter_map(|r| r.ok())
        .filter_map(|d| read_entry(&d, show_hidden, false))
        .collect();
    out.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.lower.cmp(&b.lower),
    });
    out.into_iter().map(Arc::new).collect()
}

/// The browsed directory's entries with size and mtime, unsorted.
fn list_dir_full(path: &Path, show_hidden: bool) -> Vec<Arc<Entry>> {
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    rd.filter_map(|r| r.ok())
        .filter_map(|d| read_entry(&d, show_hidden, true))
        .map(Arc::new)
        .collect()
}

/// The extension a sort by extension compares (`""` for none).
fn ext_of(lower: &str) -> &str {
    match lower.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}

/// The nearest directory at or above `dir` holding `.git`.
fn repo_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// A path's file name, for messages.
fn label_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// `name` for one target, `N items` for several.
fn targets_label(paths: &[PathBuf]) -> String {
    match paths {
        [one] => label_of(one),
        many => format!("{} items", many.len()),
    }
}

/// The bookmark list (`'` pending), in the preview pane.
fn render_bookmarks(frame: &mut Frame, area: Rect, marks: &bookmarks::Marks) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            " bookmarks  a-z jump | Esc ",
            Style::default().fg(Color::LightCyan),
        ))
        .border_style(Style::default().fg(Color::LightCyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines: Vec<Line> = if marks.is_empty() {
        vec![Line::from(Span::styled(
            "no bookmarks yet: b then a letter marks this directory",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        marks
            .iter()
            .map(|(c, p)| {
                Line::from(vec![
                    Span::styled(format!(" {c} "), Style::default().fg(Color::LightYellow).bold()),
                    Span::raw(" "),
                    Span::raw(p.display().to_string()),
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(lines), inner);
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&b| b == 0)
}

fn clipboard_label(paths: &[PathBuf]) -> String {
    match paths.len() {
        0 => String::new(),
        1 => paths[0]
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string(),
        n => format!("{n} items"),
    }
}

fn short_title(path: Option<&Path>) -> String {
    short_title_max(path, 40)
}

fn short_title_max(path: Option<&Path>, max: usize) -> String {
    match path {
        Some(p) => {
            // ASCII `...` (see the editor's `short_path`); cut on chars.
            let s = p.display().to_string();
            let n = s.chars().count();
            if n > max {
                let keep = max.saturating_sub(3);
                format!("...{}", s.chars().skip(n - keep).collect::<String>())
            } else {
                s
            }
        }
        None => String::from("(root)"),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_listing(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    entries: &[Arc<Entry>],
    selected: Option<usize>,
    focused: bool,
    marks: Option<&[bool]>,
    sizes: Option<&[Option<String>]>,
    footer: Option<&str>,
) {
    let items: Vec<ListItem> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let marked = marks.and_then(|m| m.get(i).copied()).unwrap_or(false);
            let mut line = format_entry_marked(e, marked);
            if let Some(Some(size)) = sizes.and_then(|s| s.get(i)) {
                line.spans.push(Span::styled(
                    format!("  {size}"),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            ListItem::new(line)
        })
        .collect();
    let border_style = if focused {
        Style::default().fg(Color::LightMagenta)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let highlight = if focused {
        Style::default()
            .add_modifier(Modifier::BOLD)
            .bg(Color::LightMagenta)
            .fg(Color::Black)
    } else {
        Style::default().bg(Color::DarkGray).fg(Color::Gray)
    };
    let title_style = if focused {
        Style::default().fg(Color::LightMagenta).bold()
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(format!(" {title} "), title_style))
        .border_style(border_style);
    if let Some(f) = footer {
        block = block.title_bottom(Span::styled(format!(" {f} "), title_style));
    }
    let list = List::new(items).block(block).highlight_style(highlight);
    let mut state = ListState::default();
    state.select(selected);
    frame.render_stateful_widget(list, area, &mut state);
}

fn format_entry(e: &Entry) -> Line<'static> {
    format_entry_marked(e, false)
}

fn format_entry_marked(e: &Entry, marked: bool) -> Line<'static> {
    let prefix = if marked {
        Span::styled("* ", Style::default().fg(Color::LightYellow).bold())
    } else {
        Span::raw("  ")
    };
    // A symlink: `@` after the name (`-> target` is in the preview's title).
    let at = if e.link.is_some() { "@" } else { "" };
    let body = if e.is_dir {
        Span::styled(
            format!("{}/{at}", e.name),
            Style::default().fg(Color::Cyan).bold(),
        )
    } else if e.link.is_some() {
        Span::styled(format!("{}{at}", e.name), Style::default().fg(Color::LightCyan))
    } else {
        Span::raw(e.name.clone())
    };
    Line::from(vec![prefix, body])
}

fn render_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &mut Preview,
    focused: bool,
    link: Option<&str>,
) {
    // Lay a markdown file out for the pane first, so the title counts
    // its rendered rows.
    if let Preview::Text(tp) = preview
        && !tp.raw
        && let Some(md) = tp.md.as_mut()
    {
        md.ensure(area.width.saturating_sub(2) as usize);
    }
    let title = match preview {
        Preview::Text(tp) => {
            let pane = tp.front();
            let kind = match (&tp.md, tp.raw) {
                (Some(_), false) => " rendered",
                (Some(_), true) => " raw",
                _ => "",
            };
            format!(
                " preview  L{}/{} {}{kind} ",
                pane.view.cursor + 1,
                pane.doc.lines(),
                pane.view.mode_label()
            )
        }
        _ => " preview ".to_string(),
    };
    // A symlink names its target first.
    let title = match link {
        Some(t) => format!(" -> {t} |{title}"),
        None => title,
    };
    let border = if focused && matches!(preview, Preview::Text(_)) {
        Color::LightCyan
    } else {
        Color::DarkGray
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(title, Style::default().fg(Color::LightCyan)))
        .border_style(Style::default().fg(border));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    match preview {
        Preview::Text(tp) if tp.rendered() => {
            if let Some(md) = tp.md.as_mut() {
                md.render(frame, inner, focused, None);
            }
        }
        Preview::Text(tp) => {
            let segs = &tp.segs;
            tp.pane.render(
                frame,
                inner,
                focused,
                false,
                Some(&|row, text| match segs.get(row) {
                    Some(s) if s.last().is_some_and(|l| l.1 == text.len()) => s.clone(),
                    _ => vec![(0, text.len(), Style::default())],
                }),
            );
        }
        Preview::Dir(entries) => {
            let lines: Vec<Line> = entries.iter().map(|e| format_entry(e)).collect();
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Preview::Binary(size) => {
            frame.render_widget(
                Paragraph::new(format!("[binary | {size} bytes]"))
                    .style(Style::default().fg(Color::DarkGray)),
                inner,
            );
        }
        Preview::Image(proto) => {
            frame.render_stateful_widget(StatefulImage::default(), inner, proto.as_mut());
        }
        Preview::Chafa { path, cache } => {
            let cols = inner.width;
            let rows = inner.height;
            if cols == 0 || rows == 0 {
                return;
            }
            let needs_render = match cache {
                Some((c, r, _)) => *c != cols || *r != rows,
                None => true,
            };
            if needs_render {
                let lines = run_chafa(path, cols, rows).unwrap_or_else(|e| {
                    vec![Line::from(Span::styled(
                        format!("chafa: {e}"),
                        Style::default().fg(Color::Red),
                    ))]
                });
                *cache = Some((cols, rows, lines));
            }
            if let Some((_, _, lines)) = cache.as_ref() {
                frame.render_widget(Paragraph::new(lines.clone()), inner);
            }
        }
        Preview::External { kind, size } => {
            let lines = vec![
                Line::from(Span::styled(
                    format!("[{kind}]"),
                    Style::default().fg(Color::LightMagenta).bold(),
                )),
                Line::raw(""),
                Line::from(Span::styled(
                    format!("{} bytes", size),
                    Style::default().fg(Color::DarkGray),
                )),
                Line::raw(""),
                Line::from(Span::styled(
                    "preview unavailable in-pane",
                    Style::default().fg(Color::Gray),
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("press ", Style::default().fg(Color::DarkGray)),
                    Span::styled("o", Style::default().fg(Color::LightMagenta).bold()),
                    Span::styled(
                        " to open in your default app",
                        Style::default().fg(Color::DarkGray),
                    ),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        }
        Preview::Empty => {
            frame.render_widget(
                Paragraph::new("(empty directory)").style(Style::default().fg(Color::DarkGray)),
                inner,
            );
        }
        Preview::Error(e) => {
            frame.render_widget(
                Paragraph::new(e.clone()).style(Style::default().fg(Color::Red)),
                inner,
            );
        }
    }
}

/// Is the `chafa` binary on `$PATH`? Checked once at startup via
/// `chafa --version`; we don't probe again. If the user installs
/// chafa later, they'll need to restart kludge — keeping the check
/// out of the hot preview path is worth that small inconvenience.
fn detect_chafa() -> bool {
    Command::new("chafa")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Shell out to chafa to render an image into ANSI-colored unicode
/// blocks fitting the given preview-pane dimensions, then parse the
/// output into ratatui spans. Errors bubble up as a string so the
/// render path can surface them inline.
fn run_chafa(path: &Path, cols: u16, rows: u16) -> Result<Vec<Line<'static>>, String> {
    let output = Command::new("chafa")
        .args([
            "--format=symbols",
            "--animate=off",
            "--polite=on",
            &format!("--size={}x{}", cols, rows),
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("spawn: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.is_empty() {
            format!("exit {}", output.status)
        } else {
            stderr.trim().to_string()
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parse_chafa_ansi(&text))
}

/// Tiny ANSI parser for the subset of escapes chafa emits with
/// `--format=symbols`: `\x1b[…m` SGR for foreground / background
/// colors (16-color, 256-color, 24-bit). Other CSI escapes are
/// dropped; visible unicode passes through unchanged.
fn parse_chafa_ansi(s: &str) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut style = Style::default();

    let flush_text = |text: &mut String, spans: &mut Vec<Span<'static>>, style: Style| {
        if !text.is_empty() {
            spans.push(Span::styled(std::mem::take(text), style));
        }
    };

    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                flush_text(&mut text, &mut spans, style);
                if chars.peek() == Some(&'[') {
                    chars.next();
                    let mut params = String::new();
                    let mut final_byte = None;
                    for p in chars.by_ref() {
                        if p.is_ascii_alphabetic() {
                            final_byte = Some(p);
                            break;
                        }
                        params.push(p);
                    }
                    if final_byte == Some('m') {
                        apply_sgr(&params, &mut style);
                    }
                }
            }
            '\n' => {
                flush_text(&mut text, &mut spans, style);
                lines.push(Line::from(std::mem::take(&mut spans)));
            }
            '\r' => {} // chafa shouldn't emit CR, but ignore if it does
            _ => text.push(c),
        }
    }
    flush_text(&mut text, &mut spans, style);
    if !spans.is_empty() {
        lines.push(Line::from(spans));
    }
    lines
}

fn apply_sgr(params: &str, style: &mut Style) {
    let parts: Vec<u16> = params
        .split(';')
        .map(|p| p.parse::<u16>().unwrap_or(0))
        .collect();
    let mut i = 0;
    while i < parts.len() {
        let n = parts[i];
        match n {
            0 => *style = Style::default(),
            // Chafa toggles `\x1b[7m` (reverse) frequently — it picks
            // a unicode symbol whose "ink" sits on whichever side
            // (fg/bg) better matches the cell's dominant color, then
            // flips reverse to make the colors line up. Without
            // honoring this the rendered image looks inverted in
            // patches.
            7 => *style = style.add_modifier(Modifier::REVERSED),
            27 => *style = style.remove_modifier(Modifier::REVERSED),
            30..=37 => style.fg = Some(ansi_color(n - 30)),
            40..=47 => style.bg = Some(ansi_color(n - 40)),
            90..=97 => style.fg = Some(ansi_color(n - 90 + 8)),
            100..=107 => style.bg = Some(ansi_color(n - 100 + 8)),
            38 | 48 => match parts.get(i + 1).copied() {
                Some(2) if parts.len() >= i + 5 => {
                    let r = parts[i + 2] as u8;
                    let g = parts[i + 3] as u8;
                    let b = parts[i + 4] as u8;
                    let color = Color::Rgb(r, g, b);
                    if n == 38 {
                        style.fg = Some(color);
                    } else {
                        style.bg = Some(color);
                    }
                    i += 4;
                }
                Some(5) if parts.len() >= i + 3 => {
                    let color = Color::Indexed(parts[i + 2] as u8);
                    if n == 38 {
                        style.fg = Some(color);
                    } else {
                        style.bg = Some(color);
                    }
                    i += 2;
                }
                _ => {}
            },
            _ => {} // bold/italic/etc. — chafa doesn't use these for symbols mode
        }
        i += 1;
    }
}

fn ansi_color(n: u16) -> Color {
    match n {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        15 => Color::White,
        n => Color::Indexed(n as u8),
    }
}

#[cfg(test)]
mod inline_edit_esc_tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use kludge_buffer::{ESC_DIRTY_MSG, new_shared_docs};

    struct Fixture {
        tab: ExplorerTab,
        dir: PathBuf,
        _rt: tokio::runtime::Runtime,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(name: &str, docs: SharedDocs) -> Fixture {
        let dir =
            std::env::temp_dir().join(format!("kludge-explorer-esc-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "hello\n").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(dir.clone(), "sh".into());
        let tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, docs);
        Fixture { tab, dir, _rt: rt }
    }

    fn press(tab: &mut ExplorerTab, code: KeyCode) {
        tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn open_inline(f: &mut Fixture) {
        press(&mut f.tab, KeyCode::Char('I'));
        assert!(f.tab.captures_input(), "`I` opens the inline edit");
    }

    fn edit(f: &Fixture) -> &Buffer {
        f.tab.edit.as_ref().expect("inline edit open")
    }

    /// A dirty inline edit of a secret file sends its path to chat, never
    /// its text; an ordinary file's text goes.
    #[test]
    fn a_secret_files_dirty_text_stays_out_of_the_chat_context() {
        let body_of = |tab: &ExplorerTab| match tab.chat_context().unwrap().attachments.first() {
            Some(Attachment::Text { body, .. }) => body.clone(),
            _ => panic!("no dirty-buffer attachment"),
        };
        let mut f = fixture("secret", new_shared_docs());
        fs::write(f.dir.join("db_password.txt"), "pw-fake-1\n").unwrap();
        press(&mut f.tab, KeyCode::Char('R'));
        press(&mut f.tab, KeyCode::Char('j'));
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Char('x'));
        assert_eq!(body_of(&f.tab), kludge_storage::SECRET_FILE_WITHHELD);
        press(&mut f.tab, KeyCode::Char('u'));
        press(&mut f.tab, KeyCode::Esc);
        press(&mut f.tab, KeyCode::Char('k'));
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Char('x'));
        assert_eq!(body_of(&f.tab), "ello\n");
    }

    #[test]
    fn clean_esc_closes() {
        let mut f = fixture("clean", new_shared_docs());
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Esc);
        assert!(!f.tab.captures_input());
    }

    #[test]
    fn esc_from_insert_returns_to_normal_and_stays_open() {
        let mut f = fixture("insert", new_shared_docs());
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Char('i'));
        press(&mut f.tab, KeyCode::Char('x'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(f.tab.captures_input());
        assert!(edit(&f).is_normal_mode());
    }

    #[test]
    fn undo_back_to_unchanged_is_clean() {
        let mut f = fixture("undo", new_shared_docs());
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Char('x'));
        assert!(edit(&f).has_unsaved_changes());
        press(&mut f.tab, KeyCode::Char('u'));
        assert!(!edit(&f).has_unsaved_changes(), "`:q` would accept this");
        press(&mut f.tab, KeyCode::Esc);
        assert!(!f.tab.captures_input());
    }

    #[test]
    fn dirty_esc_warns_and_stays_open() {
        let mut f = fixture("dirty", new_shared_docs());
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Char('x'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(f.tab.captures_input());
        assert_eq!(
            edit(&f).status.as_ref().map(|s| s.0.as_str()),
            Some(ESC_DIRTY_MSG)
        );
        assert_eq!(edit(&f).text(), "ello\n");
        assert_eq!(fs::read_to_string(f.dir.join("a.txt")).unwrap(), "hello\n");
    }

    #[test]
    fn esc_after_operator_cancels_it_and_stays_open() {
        let mut f = fixture("chord", new_shared_docs());
        open_inline(&mut f);
        press(&mut f.tab, KeyCode::Char('d'));
        press(&mut f.tab, KeyCode::Esc);
        assert!(f.tab.captures_input());
        assert_eq!(edit(&f).text(), "hello\n");
        press(&mut f.tab, KeyCode::Esc);
        assert!(!f.tab.captures_input(), "second Esc closes");
    }

    #[test]
    fn another_sessions_unsaved_work_blocks_esc() {
        let docs = new_shared_docs();
        let mut f = fixture("shared", docs.clone());
        open_inline(&mut f);
        // Another session edits the same file without saving.
        let path = f.dir.join("a.txt");
        docs.lock()
            .unwrap_or_else(|e| e.into_inner())
            .publish(&path, "other\n", true);
        press(&mut f.tab, KeyCode::Esc);
        assert!(f.tab.captures_input());
        assert_eq!(
            edit(&f).status.as_ref().map(|s| s.0.as_str()),
            Some(ESC_DIRTY_MSG)
        );
        assert_eq!(edit(&f).text(), "other\n");
    }
}

#[cfg(test)]
mod short_title_tests {
    use super::short_title;
    use std::path::Path;

    #[test]
    fn long_paths_shorten_with_ascii_dots_on_char_boundaries() {
        let long = format!("/{}/é/{}", "a".repeat(30), "b".repeat(20));
        let t = short_title(Some(Path::new(&long)));
        assert!(t.starts_with("...") && t.ends_with(&"b".repeat(20)), "{t}");
        assert_eq!(t.chars().count(), 40);
        assert_eq!(short_title(Some(Path::new("/short"))), "/short");
    }
}

#[cfg(test)]
mod shed_tests {
    use super::*;
    use kludge_buffer::new_shared_docs;
    use ratatui::{Terminal, backend::TestBackend};

    /// Plan test 7: `]` focuses the preview, a read-only vim viewer -
    /// `V j y` copies two lines into the registers, `i` and the other edit
    /// keys do nothing, `/` searches the file, digits are counts and `?`
    /// is the preview's; `[` goes back to the listing.
    #[test]
    fn the_preview_is_a_vim_viewer() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let dir =
            std::env::temp_dir().join(format!("kludge-explorer-viewer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("a.rs"),
            "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n",
        )
        .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(dir.clone(), "sh".into());
        let mut tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, new_shared_docs());
        let regs = Registers::in_memory();
        tab.set_registers(regs.clone());
        let keys = |tab: &mut ExplorerTab, s: &str| {
            for c in s.chars() {
                let code = match c {
                    '\n' => KeyCode::Enter,
                    '\x1b' => KeyCode::Esc,
                    c => KeyCode::Char(c),
                };
                tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
            }
        };
        assert!(!tab.claims_digit_key('3'));
        keys(&mut tab, "]");
        assert!(tab.preview_focused());
        assert!(tab.claims_digit_key('3') && tab.claims_help_key());
        keys(&mut tab, "Vjy");
        assert_eq!(regs.get(None), "fn main() {\n    let x = 1;");
        let before = fs::read_to_string(dir.join("a.rs")).unwrap();
        keys(&mut tab, "idxpu");
        assert!(tab.edit.is_none() && tab.prompt.is_none(), "nothing opened");
        assert_eq!(fs::read_to_string(dir.join("a.rs")).unwrap(), before);
        keys(&mut tab, "/print\n");
        let Preview::Text(tp) = &tab.preview else {
            panic!("a text preview")
        };
        assert_eq!((tp.pane.view.cursor, tp.pane.view.keys.col), (2, 4));
        keys(&mut tab, "vey");
        assert_eq!(regs.get(None), "println");
        let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
        term.draw(|f| tab.render(f, f.area())).unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("L3/4 read-only"), "{screen}");
        keys(&mut tab, "[");
        assert!(!tab.preview_focused());
        let _ = fs::remove_dir_all(&dir);
    }
    /// A detached session's shed drops the preview; the next render
    /// loads it again and draws the same frame.
    #[test]
    fn shed_drops_the_preview_and_render_reloads_it() {
        let dir = std::env::temp_dir().join(format!("kludge-explorer-shed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "hello preview\n").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(dir.clone(), "sh".into());
        let mut tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, new_shared_docs());
        let draw = |tab: &mut ExplorerTab| {
            let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
            term.draw(|f| tab.render(f, f.area())).unwrap();
            term.backend().buffer().clone()
        };
        let before = draw(&mut tab);
        assert!(matches!(tab.preview, Preview::Text(_)));
        tab.shed_caches();
        assert!(matches!(tab.preview, Preview::Empty));
        assert_eq!(draw(&mut tab), before, "reloaded on the next render");
        assert!(matches!(tab.preview, Preview::Text(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A day unused drops both listings (the memory rule); the next
    /// render reads them again and draws the same frame, the cursor on
    /// its name though a new file moved it, the mark kept; a key after
    /// a second shed acts on the listing read back, not an empty one.
    #[test]
    fn a_day_idle_shed_drops_the_listings_and_they_come_back() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("kludge-explorer-idle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        for f in ["b.txt", "c.txt", "d.txt", "e.txt"] {
            fs::write(sub.join(f), "x\n").unwrap();
        }
        fs::create_dir_all(dir.join("other")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(sub.clone(), "sh".into());
        let mut tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, new_shared_docs());
        let key = |tab: &mut ExplorerTab, c: char| {
            tab.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::Char(c),
                KeyModifiers::NONE,
            )));
        };
        let draw = |tab: &mut ExplorerTab| {
            let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
            term.draw(|f| tab.render(f, f.area())).unwrap();
            term.backend().buffer().clone()
        };
        key(&mut tab, 'j');
        key(&mut tab, 'm');
        assert_eq!(tab.current_path(), Some(sub.join("d.txt")));
        let before = draw(&mut tab);
        let parent_rows = tab.parent_entries.len();
        assert!(parent_rows >= 2, "sub and other");

        tab.shed_idle();
        assert!(tab.all.is_empty() && tab.entries.is_empty() && tab.parent_entries.is_empty());
        assert_eq!(draw(&mut tab), before, "read back on the next render");
        assert_eq!(tab.parent_entries.len(), parent_rows);
        assert!(tab.marked.contains(&sub.join("c.txt")), "the mark stays");

        fs::write(sub.join("a.txt"), "x\n").unwrap();
        tab.shed_idle();
        assert!(tab.entries.is_empty());
        key(&mut tab, 'k');
        assert_eq!(
            tab.current_path(),
            Some(sub.join("c.txt")),
            "the key moved from d.txt, found by name past the new a.txt"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// `m` marks (was `Space`, which is only the leader now) and steps
    /// down; `M` marks every entry, again unmarks them; a bare Space
    /// reaching the tab does nothing.
    #[test]
    fn m_marks_and_capital_m_marks_all() {
        let dir = std::env::temp_dir().join(format!("kludge-explorer-mark-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for f in ["a.txt", "b.txt", "c.txt"] {
            fs::write(dir.join(f), "x\n").unwrap();
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(dir.clone(), "sh".into());
        let mut tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, new_shared_docs());
        let press = |tab: &mut ExplorerTab, c: char| {
            tab.handle_event(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char(c), crossterm::event::KeyModifiers::NONE)));
        };
        press(&mut tab, ' ');
        assert!(tab.marked.is_empty(), "Space is not a mark");
        assert_eq!(tab.cursor, 0);
        press(&mut tab, 'm');
        assert_eq!(tab.marked.len(), 1);
        assert_eq!(tab.cursor, 1, "m steps down");
        press(&mut tab, 'M');
        assert_eq!(tab.marked.len(), 3, "M marks every entry");
        press(&mut tab, 'M');
        assert!(tab.marked.is_empty(), "M again unmarks them");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod md_preview_tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use kludge_buffer::new_shared_docs;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    struct Fx {
        tab: ExplorerTab,
        dir: PathBuf,
        _rt: tokio::runtime::Runtime,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    const DOC: &str = "# Title\n\nSome **bold** text.\n\n- one\n- two\n";

    fn fx(name: &str) -> Fx {
        let dir = std::env::temp_dir().join(format!("kludge-explorer-md-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.md"), DOC).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(dir.clone(), "sh".into());
        let tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, new_shared_docs());
        Fx { tab, dir, _rt: rt }
    }

    fn keys(tab: &mut ExplorerTab, s: &str) {
        for c in s.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            };
            tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    fn screen(tab: &mut ExplorerTab) -> String {
        let mut term = Terminal::new(TestBackend::new(120, 24)).unwrap();
        term.draw(|f| tab.render(f, f.area())).unwrap();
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

    /// Poll until the `O` launch reports (a hang-catcher deadline only).
    fn settle_launch(tab: &mut ExplorerTab) -> (String, bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while tab.launch.is_some() && Instant::now() < deadline {
            tab.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let (m, k) = tab.status.clone().expect("a status");
        (m, matches!(k, StatusKind::Info))
    }

    /// Plan test 3: `.md` renders; `r` toggles raw; `V j y` yanks the
    /// rendered rows.
    #[test]
    fn markdown_renders_r_toggles_raw_and_v_j_y_yanks_rendered_rows() {
        let mut f = fx("render");
        let regs = Registers::in_memory();
        f.tab.set_registers(regs.clone());
        let s = screen(&mut f.tab);
        assert!(s.contains("Title") && s.contains("====="), "{s}");
        assert!(!s.contains("# Title") && !s.contains("**bold**"), "{s}");
        assert!(s.contains("rendered"), "the title says which: {s}");
        keys(&mut f.tab, "]");
        assert!(f.tab.preview_focused());
        // Rows: Title, =====, "", Some bold text., "", - one, - two.
        keys(&mut f.tab, "jjjVjy");
        assert_eq!(regs.get(None), "Some bold text.\n");
        keys(&mut f.tab, "r");
        let s = screen(&mut f.tab);
        assert!(s.contains("# Title") && s.contains("**bold**"), "raw: {s}");
        assert!(s.contains(" raw "), "{s}");
        keys(&mut f.tab, "ggVy");
        assert_eq!(regs.get(None), "# Title");
        keys(&mut f.tab, "r");
        let s = screen(&mut f.tab);
        assert!(!s.contains("# Title"), "rendered again: {s}");
        // The edit keys stay inert; nothing was written.
        keys(&mut f.tab, "idxpu");
        assert!(f.tab.edit.is_none() && f.tab.prompt.is_none());
        assert_eq!(fs::read_to_string(f.dir.join("a.md")).unwrap(), DOC);
    }

    #[cfg(unix)]
    fn fake_program(dir: &Path, name: &str, out: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\necho \"$@\" > {}\n", out.display())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn wait_for(path: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(t) = fs::read_to_string(path)
                && t.ends_with('\n')
            {
                return t;
            }
            assert!(Instant::now() < deadline, "{} never written", path.display());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// `O` with `[ui] markdown_viewer` set posts a `SuspendAndRun` of it
    /// with the path (the shell runs it on the user's terminal; nothing
    /// spawned here), and a failed exit says so after the resume; empty,
    /// the OS opener (a fake `open` / `xdg-open` first on the child env's
    /// PATH) runs detached; the default `mdx` not installed falls back to
    /// the opener and says so; neither: the error.
    #[cfg(unix)]
    #[test]
    fn capital_o_launches_the_viewer_or_the_os_opener() {
        let mut f = fx("launch");
        let bin = f.dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let viewer_out = f.dir.join("viewer.txt");
        let viewer = fake_program(&bin, "fakemd", &viewer_out);
        let mut cfg = kludge_config::Config::default();
        cfg.ui.markdown_viewer = format!("{} --watch", viewer.display());
        f.tab.config_changed(&Arc::new(cfg));
        keys(&mut f.tab, "O");
        let Some(TabAction::SuspendAndRun { program, args, cwd }) = f.tab.take_pending_action()
        else {
            panic!("a terminal viewer is a SuspendAndRun");
        };
        assert_eq!(program, viewer.display().to_string());
        assert_eq!(
            args,
            [
                "--watch".to_string(),
                f.dir.join("a.md").display().to_string()
            ]
        );
        assert_eq!(cwd, f.dir);
        assert!(
            f.tab.launch.is_none() && !viewer_out.exists(),
            "nothing spawned"
        );
        f.tab.after_resume(false);
        assert_eq!(
            f.tab.status.clone().map(|s| s.0).as_deref(),
            Some("fakemd exited with an error")
        );
        // From the focused preview too; a clean exit says nothing.
        keys(&mut f.tab, "]O");
        assert!(matches!(
            f.tab.take_pending_action(),
            Some(TabAction::SuspendAndRun { .. })
        ));
        f.tab.after_resume(true);
        assert!(f.tab.status.is_none());
        keys(&mut f.tab, "[");

        // Empty: the OS opener, found on the session's PATH, detached.
        let opener_out = f.dir.join("opener.txt");
        fake_program(&bin, markdown::os_opener(), &opener_out);
        f.tab
            .ctx
            .set_child_env(vec![("PATH".into(), bin.display().to_string())]);
        let mut cfg = kludge_config::Config::default();
        cfg.ui.markdown_viewer = String::new();
        f.tab.config_changed(&Arc::new(cfg));
        keys(&mut f.tab, "O");
        assert!(f.tab.take_pending_action().is_none());
        let (msg, ok) = settle_launch(&mut f.tab);
        assert!(ok && msg.contains(markdown::os_opener()), "{msg}");
        assert_eq!(
            wait_for(&opener_out).trim(),
            f.dir.join("a.md").display().to_string()
        );

        // The default (`mdx`) not installed: the OS opener, and it says so.
        let _ = fs::remove_file(&opener_out);
        f.tab
            .config_changed(&Arc::new(kludge_config::Config::default()));
        keys(&mut f.tab, "O");
        assert_eq!(
            settle_launch(&mut f.tab),
            (
                format!("mdx not found: opened with {}", markdown::os_opener()),
                true
            )
        );
        assert_eq!(
            wait_for(&opener_out).trim(),
            f.dir.join("a.md").display().to_string()
        );

        // Neither the viewer nor the opener on the PATH.
        let empty = f.dir.join("empty-bin");
        fs::create_dir_all(&empty).unwrap();
        f.tab
            .ctx
            .set_child_env(vec![("PATH".into(), empty.display().to_string())]);
        let mut cfg = kludge_config::Config::default();
        cfg.ui.markdown_viewer = "kludge-no-such-mdviewer".into();
        f.tab.config_changed(&Arc::new(cfg));
        keys(&mut f.tab, "O");
        assert_eq!(
            settle_launch(&mut f.tab),
            (
                format!(
                    "markdown viewer not found on PATH: kludge-no-such-mdviewer (nor {})",
                    markdown::os_opener()
                ),
                false
            )
        );
    }

    /// Measurement: a 5k-line markdown file's preview (read + first
    /// frame) - printed as a PROBE line; the bound is a hang-catcher.
    #[test]
    fn probe_a_5k_line_markdown_preview() {
        let mut f = fx("probe");
        let mut doc = String::new();
        for i in 0..1250 {
            doc.push_str(&format!(
                "## Part {i}\n\nA paragraph with **bold** and `code` and a [link](https://x.dev/{i}).\n- item\n"
            ));
        }
        assert!(doc.lines().count() >= 5000);
        fs::write(f.dir.join("big.md"), &doc).unwrap();
        f.tab.refresh();
        let at = f.tab.entries.iter().position(|e| e.name == "big.md").unwrap();
        f.tab.cursor = at;
        let _ = screen(&mut f.tab); // warm the syntax set
        let t = Instant::now();
        f.tab.update_preview();
        let s = screen(&mut f.tab);
        let took = t.elapsed();
        eprintln!(
            "PROBE files md preview 5k lines: {:.1} ms",
            took.as_secs_f64() * 1e3
        );
        assert!(s.contains("Part 0"), "{s}");
        assert!(took < Duration::from_secs(10));
    }
}

impl ExplorerTab {
    /// This state's table (its Here section).
    fn here(&self) -> &'static HelpTable {
        if self.edit.is_some() {
            &FILES_EDIT
        } else if self.bulk.is_some() {
            &FILES_BULK
        } else if matches!(self.prompt, Some(Prompt::DeleteConfirm(_))) {
            &FILES_CONFIRM
        } else if matches!(self.prompt, Some(Prompt::PermanentConfirm { .. })) {
            &FILES_PERMANENT
        } else if self.filter_typing {
            &FILES_FILTER
        } else if self.pending == Some(Pending::Jump) {
            &FILES_BOOKMARKS
        } else if self.prompt.is_some() {
            &FILES_PROMPT
        } else if self.preview_focused() {
            &FILES_PREVIEW
        } else {
            &FILES_BROWSE
        }
    }
}

/// The Files tab's key tables, one per state, in reference order: the
/// only place its keys are written (`Tab::help_tables`).
const FILES_TABLES: &[&HelpTable] = &[
    &FILES_BROWSE,
    &FILES_PREVIEW,
    &FILES_FILTER,
    &FILES_BOOKMARKS,
    &FILES_PROMPT,
    &FILES_CONFIRM,
    &FILES_PERMANENT,
    &FILES_BULK,
    &FILES_EDIT,
];

/// The listing (the middle pane).
const FILES_BROWSE: HelpTable = HelpTable {
    title: "Files - browse",
    here: "Here: browse",
    keys: &[
        ("j / k / Down / Up", "move", "Cursor down / up"),
        (
            "l / Enter / Right",
            "open",
            "Enter the directory, or open the file in the Editor tab",
        ),
        ("h / Left", "parent", "Up to the parent directory"),
        (
            "f",
            "filter",
            "Filter this listing live: type to narrow, Enter keeps it, Esc clears it",
        ),
        (
            "s / S",
            "sort / reverse",
            "Cycle the sort name / modified / size / extension; reverse it (dirs stay first; the title shows it)",
        ),
        (
            ".",
            "hidden (.)",
            "Show / hide dotfiles and dot-directories (hidden files)",
        ),
        ("gg / G / Home / End", "top / bottom", "First / last entry"),
        ("g.", "repo root", "Go to the root of the git repo this directory is in"),
        ("gh", "home", "Go to your home directory (~ is the shell's process popup)"),
        ("-", "previous dir", "Back to the directory you were in before"),
        (
            "b{a-z}",
            "bookmark",
            "Bookmark this directory under a letter (shared by every session)",
        ),
        (
            "' / '{a-z}",
            "bookmarks",
            "List the bookmarks / jump to one",
        ),
        (
            "m",
            "mark",
            "Toggle the mark on the entry (and step down); marks drive every bulk operation",
        ),
        ("M", "mark all", "Mark every entry here; again unmarks them"),
        ("u", "clear marks", "Clear every mark"),
        (
            "y / x / p",
            "yank / cut / paste",
            "Yank or cut the marked entries (or the cursor's), paste into this directory (a taken name gets (1), (2), ...)",
        ),
        (
            "a",
            "new",
            "Add a file or directory (a trailing / makes a directory)",
        ),
        (
            "r",
            "rename",
            "Rename the entry; with marks, bulk rename them in a vim buffer (:wq applies)",
        ),
        (
            "dd / D",
            "trash",
            "Move the marked entries (or the entry) to the trash, asking y / n first ([files] trash = false: delete)",
        ),
        (
            "X",
            "delete for good",
            "Delete the marked entries (or the entry) permanently - type yes to confirm",
        ),
        (
            "z",
            "size",
            "Count the size of the entry (or the marked ones) on a worker, shown in the row; Esc stops",
        ),
        ("L", "follow link", "Follow the symlink under the cursor (a @ after the name) to its target"),
        (
            "]",
            "preview",
            "Focus the preview: a read-only vim viewer over a text file (not an image, a directory or a binary)",
        ),
        (
            "E",
            "open in Editor",
            "Open the file in the Editor tab (Enter on a file does the same; nothing on a directory)",
        ),
        (
            "I",
            "inline edit",
            "Edit the file here, in the preview pane, with vim keys (nothing on a directory)",
        ),
        ("e", "$EDITOR", "Open the file in $EDITOR - kludge suspends to it (nothing on a directory)"),
        (
            "o",
            "OS open",
            "Open the entry with the OS default app (macOS open, Linux xdg-open): PDFs, Office files, images",
        ),
        (
            "O",
            "md viewer",
            "A markdown file: open it in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
        ),
        ("Y", "copy path", "Copy the entry's full path to the clipboard"),
        (
            "/",
            "grep",
            "Fuzzy text grep through fzf, rg when installed (<leader> f / F3 is the project-wide file finder)",
        ),
        ("R", "refresh", "Re-read the listing (it also follows the disk by itself, within a second)"),
        ("Esc", "stop / unfilter", "Stop a size count; else drop a kept filter"),
    ],
};

/// The focused preview (`]`): a read-only vim viewer over the file.
const FILES_PREVIEW: HelpTable = HelpTable {
    title: "Files - preview (])",
    here: "Here: preview",
    keys: &[
        (
            "h j k l w b e 0 $",
            "move",
            "vim motions over the file (read-only; W B E ^ too, counts: 3j)",
        ),
        (
            "gg G { } % PgUp PgDn zz",
            "jump",
            "Top / bottom, paragraphs, the matching bracket, a page, centre",
        ),
        (
            "v V y yy Y",
            "copy",
            "Select chars / lines and copy; the line; the whole file (\"a: a register)",
        ),
        (
            "/ ? n N",
            "search",
            "Search the file forward / back; next / previous",
        ),
        (
            "r",
            "raw / rendered",
            "A markdown file: show the raw text / the rendered view",
        ),
        (
            "O",
            "md viewer",
            "A markdown file: open it in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
        ),
        ("[ / Esc / h at col 0", "back", "Back to the listing"),
    ],
};

/// `f`: the filter prompt.
const FILES_FILTER: HelpTable = HelpTable {
    title: "Files - filter (f)",
    here: "Here: filter",
    keys: &[
        ("type", "narrow", "Show only the entries whose name contains the text (any case)"),
        ("Up / Down", "move", "Move the cursor through the matches"),
        ("Enter", "keep", "Keep the filter and give the keys back to the listing"),
        ("Esc", "clear", "Drop the filter (Esc in the listing clears a kept one too)"),
        ("Backspace", "erase", "Erase a character; on an empty filter, leave the prompt"),
    ],
};

/// `'`: the bookmark list.
const FILES_BOOKMARKS: HelpTable = HelpTable {
    title: "Files - bookmarks (')",
    here: "Here: bookmarks",
    keys: &[
        ("a-z", "jump", "Go to the directory bookmarked under that letter"),
        ("Esc", "close", "Close the list"),
    ],
};

/// `a` / `r`: the name prompt.
const FILES_PROMPT: HelpTable = HelpTable {
    title: "Files - name prompt (a / r)",
    here: "Here: name prompt",
    keys: &[
        ("type", "name", "The name (paste works too); Backspace erases"),
        ("Enter", "submit", "Create / rename with the typed name"),
        ("Esc", "cancel", "Back to the listing, nothing changed"),
    ],
};

/// `dd` / `D`: the trash confirm.
const FILES_CONFIRM: HelpTable = HelpTable {
    title: "Files - delete? (dd / D)",
    here: "Here: delete?",
    keys: &[
        (
            "y / Y",
            "trash",
            "Move them to the trash ([files] trash = false: delete them)",
        ),
        ("n / N / Esc", "cancel", "Keep them"),
    ],
};

/// `X`: the permanent delete waits for `yes`.
const FILES_PERMANENT: HelpTable = HelpTable {
    title: "Files - delete for good? (X)",
    here: "Here: delete for good?",
    keys: &[
        ("yes Enter", "delete", "Delete them for good (no trash); anything else keeps them"),
        ("Esc", "cancel", "Keep them"),
    ],
};

/// `r` with marks: the names in a scratch vim buffer.
const FILES_BULK: HelpTable = HelpTable {
    title: "Files - bulk rename (r with marks)",
    here: "Here: bulk rename",
    keys: &[
        ("vim keys", "edit", "Edit the names, one line per marked entry"),
        (
            ":wq / :x / ZZ",
            "rename",
            "Rename every changed line; collisions, empty names, a / and deleted or added lines are refused before anything moves",
        ),
        (":q! / Esc", "cancel", "Close without renaming (Esc closes an unchanged buffer)"),
    ],
};

/// `I`: the inline edit in the preview pane.
const FILES_EDIT: HelpTable = HelpTable {
    title: "Files - inline edit (I)",
    here: "Here: inline edit",
    keys: &[
        (
            "h j k l w b e 0 $ gg G",
            "move",
            "vim motions; counts, operators + motion, text objects, ., U redo - the Editor's vim keys",
        ),
        (
            "i / a / o",
            "insert",
            "Insert mode",
        ),
        (
            "Esc",
            "normal / close",
            "Insert -> normal; in normal mode close when clean (as :q)",
        ),
        (":w", "save", "Write the file"),
        (":wq / :x / ZZ", "save + close", "Write and close the editor"),
        (":q", "close", "Close (refused while the buffer is dirty)"),
        (":q! / ZQ", "discard", "Close without saving"),
        (
            ":open",
            "$EDITOR",
            "Save if dirty and hand the file to $EDITOR",
        ),
        (":e <path>", "Editor tab", "Close this edit and open the path in the Editor tab"),
    ],
};

#[cfg(test)]
mod pass_tests {
    //! The Files pass: bulk ops on marks, trash, filter, sort, bookmarks,
    //! `-` / `gh` / `g.`, sizes, symlinks.
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use kludge_buffer::new_shared_docs;
    use kludge_storage::{KvStore, StorageResult};
    use ratatui::{Terminal, backend::TestBackend};
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// `(table, key) -> value`.
    type Rows = BTreeMap<(String, Vec<u8>), Vec<u8>>;

    /// A KV store in memory, enough for `files/bookmarks`.
    #[derive(Default)]
    struct MemKv(Mutex<Rows>);

    impl KvStore for MemKv {
        fn get(&self, t: &str, k: &[u8]) -> StorageResult<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().get(&(t.to_string(), k.to_vec())).cloned())
        }
        fn put(&self, t: &str, k: &[u8], v: &[u8]) -> StorageResult<()> {
            self.0.lock().unwrap().insert((t.to_string(), k.to_vec()), v.to_vec());
            Ok(())
        }
        fn delete(&self, t: &str, k: &[u8]) -> StorageResult<()> {
            self.0.lock().unwrap().remove(&(t.to_string(), k.to_vec()));
            Ok(())
        }
        fn iter(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|((tt, _), _)| tt == t)
                .map(|((_, k), v)| (k.clone(), v.clone()))
                .skip(skip)
                .take(limit)
                .collect())
        }
        fn iter_keys(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
            Ok(self.iter(t, skip, limit)?.into_iter().map(|(k, _)| k).collect())
        }
        fn len(&self, t: &str) -> StorageResult<usize> {
            Ok(self.iter(t, 0, usize::MAX)?.len())
        }
        fn clear(&self, t: &str) -> StorageResult<()> {
            self.0.lock().unwrap().retain(|(tt, _), _| tt != t);
            Ok(())
        }
        fn tables(&self) -> StorageResult<Vec<String>> {
            let mut v: Vec<String> = self.0.lock().unwrap().keys().map(|(t, _)| t.clone()).collect();
            v.dedup();
            Ok(v)
        }
        fn flush(&self) -> StorageResult<()> {
            Ok(())
        }
    }

    struct Fx {
        tab: ExplorerTab,
        dir: PathBuf,
        _rt: tokio::runtime::Runtime,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kludge-files-pass-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("work")).unwrap();
        dir
    }

    /// A tab browsing `<dir>/work` (holding `files`), trashing into
    /// `<dir>/home` with the XDG layout.
    fn fx_in(dir: PathBuf, files: &[(&str, &str)], kv: Option<Arc<dyn KvStore>>) -> Fx {
        let work = dir.join("work");
        for (f, body) in files {
            if let Some(parent) = work.join(f).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(work.join(f), body).unwrap();
        }
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let lsp = Arc::new(LspManager::new(rt.handle().clone()));
        let ctx = SessionCtx::new(work.clone(), "sh".into());
        let mut tab = ExplorerTab::new(Picker::halfblocks(), lsp, ctx, new_shared_docs());
        if let Some(kv) = kv {
            tab = tab.with_store(kv);
        }
        tab.set_trash(Trash {
            kind: trash::TrashKind::Xdg,
            home: dir.join("home"),
            data_home: None,
            use_command: false,
        });
        tab.home = Some(dir.join("home"));
        fs::create_dir_all(dir.join("home")).unwrap();
        Fx { tab, dir, _rt: rt }
    }

    fn fx(name: &str, files: &[(&str, &str)]) -> Fx {
        fx_in(base(name), files, None)
    }

    fn keys(tab: &mut ExplorerTab, s: &str) {
        for c in s.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                '\x08' => KeyCode::Backspace,
                c => KeyCode::Char(c),
            };
            tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    fn names(tab: &ExplorerTab) -> Vec<String> {
        tab.entries.iter().map(|e| e.name.clone()).collect()
    }

    fn screen(tab: &mut ExplorerTab) -> String {
        let mut term = Terminal::new(TestBackend::new(140, 24)).unwrap();
        term.draw(|f| tab.render(f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    fn status(tab: &ExplorerTab) -> String {
        tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
    }

    fn cursor_to(tab: &mut ExplorerTab, name: &str) {
        tab.cursor = tab.entries.iter().position(|e| e.name == name).expect(name);
        tab.update_preview();
    }

    /// Plan test 1: marked `dd` trashes every marked entry after one
    /// confirm naming the count; `D` trashes the cursor's.
    #[test]
    fn marked_dd_trashes_all_and_lists_the_count() {
        let mut f = fx("trash", &[("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")]);
        keys(&mut f.tab, "mm"); // a, b marked
        keys(&mut f.tab, "dd");
        assert!(matches!(&f.tab.prompt, Some(Prompt::DeleteConfirm(p)) if p.len() == 2));
        let s = screen(&mut f.tab);
        assert!(s.contains(" trash ") && s.contains("2 items ? (y/n)"), "{s}");
        keys(&mut f.tab, "y");
        assert_eq!(status(&f.tab), "trashed: 2 item(s)");
        assert_eq!(names(&f.tab), vec!["c.txt"]);
        let trash = f.dir.join("home/.local/share/Trash");
        assert!(trash.join("files/a.txt").is_file() && trash.join("files/b.txt").is_file());
        assert!(trash.join("info/a.txt.trashinfo").is_file());
        assert!(f.tab.marked.is_empty());
        // `D`: the cursor's entry, one confirm; `n` keeps it.
        keys(&mut f.tab, "Dn");
        assert_eq!(names(&f.tab), vec!["c.txt"]);
        keys(&mut f.tab, "Dy");
        assert!(f.tab.entries.is_empty());
        assert!(trash.join("files/c.txt").is_file());
    }

    /// Plan test 1: `X` deletes for good only once `yes` is typed;
    /// `[files] trash = false` makes `dd` delete for good too.
    #[test]
    fn capital_x_deletes_for_good_after_typing_yes() {
        let mut f = fx("perm", &[("a.txt", "a"), ("b.txt", "b")]);
        keys(&mut f.tab, "X");
        assert!(f.tab.captures_input());
        let s = screen(&mut f.tab);
        assert!(s.contains("delete for good") && s.contains("type yes"), "{s}");
        keys(&mut f.tab, "no\n");
        assert!(f.dir.join("work/a.txt").exists(), "only `yes` deletes");
        keys(&mut f.tab, "Xyes\n");
        assert!(!f.dir.join("work/a.txt").exists());
        assert!(!f.dir.join("home/.local/share/Trash/files/a.txt").exists(), "not trashed");
        assert_eq!(status(&f.tab), "deleted: a.txt");

        let mut cfg = kludge_config::Config::default();
        cfg.files.trash = false;
        f.tab.config_changed(&Arc::new(cfg));
        keys(&mut f.tab, "dd");
        assert!(screen(&mut f.tab).contains(" delete "));
        keys(&mut f.tab, "y");
        assert!(!f.dir.join("work/b.txt").exists());
        assert!(!f.dir.join("home/.local/share/Trash/files/b.txt").exists());
    }

    /// Plan test 1: `r` with marks opens the names in a vim buffer; `:wq`
    /// renames; a collision and a deleted line are refused (the buffer
    /// stays, nothing moves); `:q!` cancels.
    #[test]
    fn bulk_rename_applies_and_refuses_collisions_and_deleted_lines() {
        let mut f = fx("bulk", &[("a.txt", "a"), ("b.txt", "b"), ("other.txt", "o")]);
        keys(&mut f.tab, "mm"); // a.txt, b.txt
        keys(&mut f.tab, "r");
        assert!(f.tab.bulk.is_some() && f.tab.captures_input());
        assert_eq!(f.tab.help_here().title, "Here: bulk rename");
        let s = screen(&mut f.tab);
        assert!(s.contains("a.txt") && s.contains("b.txt"), "{s}");
        // Collision: a.txt -> other.txt.
        keys(&mut f.tab, "xiother\x1b:wq\n");
        let b = f.tab.bulk.as_ref().expect("refused: still open");
        assert!(b.buf.status.as_ref().unwrap().0.contains("`other.txt` exists"), "{:?}", b.buf.status.as_ref().map(|s| &s.0));
        assert!(f.dir.join("work/a.txt").exists());
        // Deleted line (after undoing the insert and the `x`).
        keys(&mut f.tab, "uu");
        keys(&mut f.tab, "dd:wq\n");
        let b = f.tab.bulk.as_ref().expect("refused: still open");
        assert!(b.buf.status.as_ref().unwrap().0.contains("no deletes from rename"), "{:?}", b.buf.status.as_ref().map(|s| &s.0));
        keys(&mut f.tab, "u");
        // a.txt -> z.txt, b.txt unchanged.
        keys(&mut f.tab, "ggxiz\x1b:wq\n");
        assert!(f.tab.bulk.is_none(), "{:?}", f.tab.bulk.as_ref().map(|b| b.buf.text()));
        assert_eq!(status(&f.tab), "renamed 1 item(s)");
        assert!(f.dir.join("work/z.txt").exists() && !f.dir.join("work/a.txt").exists());
        assert!(f.dir.join("work/b.txt").exists());
        // `:q!` cancels.
        keys(&mut f.tab, "Mr");
        assert!(f.tab.bulk.is_some());
        keys(&mut f.tab, "x:q!\n");
        assert!(f.tab.bulk.is_none());
        assert_eq!(status(&f.tab), "rename cancelled");
        assert!(f.dir.join("work/b.txt").exists());
    }

    /// Plan test 2: `f` filters live, `Enter` keeps the filter, `Esc`
    /// drops it; the title says so.
    #[test]
    fn f_filters_the_listing_live() {
        let mut f = fx("filter", &[("alpha.rs", ""), ("beta.rs", ""), ("Gamma.md", "")]);
        keys(&mut f.tab, "f");
        assert!(f.tab.captures_input());
        assert_eq!(f.tab.help_here().title, "Here: filter");
        keys(&mut f.tab, "A");
        assert_eq!(names(&f.tab), vec!["alpha.rs", "beta.rs", "Gamma.md"], "any case");
        keys(&mut f.tab, "m");
        assert_eq!(names(&f.tab), vec!["Gamma.md"]);
        assert!(screen(&mut f.tab).contains("f:Am_ 1/3"));
        keys(&mut f.tab, "\x08\x08rs\n");
        assert_eq!(names(&f.tab), vec!["alpha.rs", "beta.rs"]);
        assert!(!f.tab.captures_input(), "Enter gives the keys back");
        keys(&mut f.tab, "j");
        assert_eq!(f.tab.cursor, 1);
        keys(&mut f.tab, "\x1b");
        assert_eq!(names(&f.tab).len(), 3, "Esc clears a kept filter");
        keys(&mut f.tab, "fzz\x1b");
        assert_eq!(names(&f.tab).len(), 3);
    }

    /// Plan test 2: `s` cycles name -> modified -> size -> extension, `S`
    /// reverses, dirs stay first; `[files] sort` is the start.
    #[test]
    fn sort_cycles_reverses_and_starts_from_the_config() {
        let mut f = fx(
            "sort",
            &[("b.md", "xx"), ("a.txt", "xxxxxxxx"), ("c.rs", "x"), ("d/keep", "")],
        );
        assert_eq!(names(&f.tab), vec!["d", "a.txt", "b.md", "c.rs"]);
        assert!(screen(&mut f.tab).contains("[name]"));
        keys(&mut f.tab, "s"); // modified
        assert_eq!(status(&f.tab), "sort: modified");
        keys(&mut f.tab, "s"); // size, largest first
        assert_eq!(names(&f.tab), vec!["d", "a.txt", "b.md", "c.rs"]);
        keys(&mut f.tab, "S");
        assert_eq!(names(&f.tab), vec!["d", "c.rs", "b.md", "a.txt"], "reversed, dir first");
        assert!(screen(&mut f.tab).contains("[size rev]"));
        keys(&mut f.tab, "Ss"); // extension
        assert_eq!(names(&f.tab), vec!["d", "b.md", "c.rs", "a.txt"]);
        keys(&mut f.tab, "s");
        assert_eq!(status(&f.tab), "sort: name");

        let mut cfg = kludge_config::Config::default();
        cfg.files.sort = "size".into();
        f.tab.config_changed(&Arc::new(cfg.clone()));
        assert_eq!(names(&f.tab), vec!["d", "a.txt", "b.md", "c.rs"]);
        // A reload with the same setting keeps what the user pressed.
        keys(&mut f.tab, "s");
        f.tab.config_changed(&Arc::new(cfg));
        assert_eq!(f.tab.sort, SortKey::Extension);
    }

    /// `.` toggles hidden entries, says so on the status line and marks
    /// the current-directory pane's title with ` +hidden` while on.
    #[test]
    fn dot_toggles_hidden_with_a_status_and_title_marker() {
        let mut f = fx("hidden", &[(".secret", "s"), ("plain.txt", "p")]);
        assert_eq!(names(&f.tab), vec!["plain.txt"]);
        assert!(!screen(&mut f.tab).contains(" +hidden"));
        keys(&mut f.tab, ".");
        assert!(
            names(&f.tab).contains(&".secret".to_string()),
            "{:?}",
            names(&f.tab)
        );
        assert_eq!(status(&f.tab), "hidden files: shown");
        assert!(screen(&mut f.tab).contains(" +hidden"));
        keys(&mut f.tab, ".");
        assert_eq!(names(&f.tab), vec!["plain.txt"]);
        assert_eq!(status(&f.tab), "hidden files: hidden");
        assert!(!screen(&mut f.tab).contains(" +hidden"));
    }

    fn settle_bookmarks(tab: &mut ExplorerTab, want: impl Fn(&bookmarks::Marks) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            tab.poll();
            if want(&tab.bookmarks.marks) && !tab.bookmarks.reading() {
                return;
            }
            assert!(Instant::now() < deadline, "bookmarks never settled");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Plan test 2: `b{a-z}` bookmarks the directory in `files/bookmarks`;
    /// a second session sees it; `'` lists and `'q` jumps.
    #[test]
    fn bookmarks_persist_across_two_sessions() {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        let mut a = fx_in(base("bm-a"), &[("sub/x.txt", "x")], Some(kv.clone()));
        let target = a.dir.join("work/sub");
        cursor_to(&mut a.tab, "sub");
        keys(&mut a.tab, "l");
        assert_eq!(a.tab.cwd, target);
        keys(&mut a.tab, "b");
        assert!(a.tab.captures_input(), "b waits for the letter");
        keys(&mut a.tab, "q");
        assert_eq!(status(&a.tab), format!("bookmark q: {}", target.display()));
        // On the store (written on a worker).
        let deadline = Instant::now() + Duration::from_secs(60);
        while bookmarks::load(&*kv).unwrap().get(&'q') != Some(&target) {
            assert!(Instant::now() < deadline, "never written");
            std::thread::sleep(Duration::from_millis(2));
        }
        // Another session, somewhere else.
        let mut b = fx_in(base("bm-b"), &[("y.txt", "y")], Some(kv.clone()));
        settle_bookmarks(&mut b.tab, |m| m.contains_key(&'q'));
        keys(&mut b.tab, "'");
        assert_eq!(b.tab.help_here().title, "Here: bookmarks");
        let s = screen(&mut b.tab);
        assert!(s.contains("bookmarks") && s.contains(" q  /"), "{s}");
        keys(&mut b.tab, "q");
        assert_eq!(b.tab.cwd, target);
        assert_eq!(names(&b.tab), vec!["x.txt"]);
        keys(&mut b.tab, "'z");
        assert!(status(&b.tab).contains("no bookmark z"));
    }

    /// Plan test 2: `-` goes back, `gh` home, `g.` the repo root, `gg`
    /// the top.
    #[test]
    fn dash_home_and_repo_root() {
        let mut f = fx("jumps", &[("repo/src/deep/x.rs", ""), ("repo/a", "")]);
        fs::create_dir_all(f.dir.join("work/repo/.git")).unwrap();
        let work = f.dir.join("work");
        f.tab.navigate_to(&work.join("repo/src/deep/x.rs"));
        assert_eq!(f.tab.cwd, work.join("repo/src/deep").canonicalize().unwrap());
        keys(&mut f.tab, "g.");
        assert_eq!(f.tab.cwd, work.join("repo").canonicalize().unwrap());
        keys(&mut f.tab, "-");
        assert_eq!(f.tab.cwd, work.join("repo/src/deep").canonicalize().unwrap());
        keys(&mut f.tab, "gh");
        assert_eq!(f.tab.cwd, f.dir.join("home"));
        keys(&mut f.tab, "-");
        keys(&mut f.tab, "h");
        keys(&mut f.tab, "Ggg");
        assert_eq!(f.tab.cursor, 0);
        f.tab.go_dir(f.dir.clone());
        keys(&mut f.tab, "g.");
        assert_eq!(status(&f.tab), "not inside a git repo");
    }

    fn settle_sizes(tab: &mut ExplorerTab) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while tab.sizes.running() {
            assert!(Instant::now() < deadline, "size never finished");
            tab.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        tab.poll();
    }

    /// Plan test 2: `z` counts a directory on a worker and shows it in the
    /// row; `Esc` stops a count in flight and drops its partial total.
    #[test]
    fn z_counts_sizes_on_a_worker_and_esc_cancels() {
        let a = "x".repeat(1000);
        let b = "y".repeat(2072);
        let mut f = fx("sizes", &[("d/a", &a), ("d/e/b", &b), ("f", "")]);
        cursor_to(&mut f.tab, "d");
        keys(&mut f.tab, "z");
        settle_sizes(&mut f.tab);
        let d = f.dir.join("work/d");
        assert_eq!(f.tab.sizes.get(&d), Some((3072, true)));
        assert!(screen(&mut f.tab).contains("d/  3.0K"));
        // Held: still counting when Esc lands.
        f.tab.sizes = Sizes::default();
        f.tab.sizes.hold.store(true, std::sync::atomic::Ordering::Relaxed);
        keys(&mut f.tab, "z");
        assert!(f.tab.sizes.running());
        assert!(f.tab.poll(), "a count in flight redraws");
        keys(&mut f.tab, "\x1b");
        assert_eq!(status(&f.tab), "size count stopped");
        assert!(!f.tab.sizes.running() && f.tab.sizes.get(&d).is_none());
    }

    /// Plan test 2: a symlink shows `@` after its name and `-> target` in
    /// the preview's title; `L` follows it.
    #[cfg(unix)]
    #[test]
    fn symlinks_show_at_and_target_and_l_follows() {
        let mut f = fx("links", &[("real/inner.txt", "hi"), ("file.txt", "body")]);
        let work = f.dir.join("work");
        std::os::unix::fs::symlink(work.join("real"), work.join("dlink")).unwrap();
        std::os::unix::fs::symlink("file.txt", work.join("flink")).unwrap();
        f.tab.refresh();
        cursor_to(&mut f.tab, "flink");
        let s = screen(&mut f.tab);
        assert!(s.contains("flink@"), "{s}");
        assert!(s.contains("-> file.txt"), "{s}");
        assert!(s.contains("dlink/@"), "a link to a dir lists as one: {s}");
        keys(&mut f.tab, "L");
        assert_eq!(f.tab.cwd, work.canonicalize().unwrap());
        assert_eq!(f.tab.entries[f.tab.cursor].name, "file.txt");
        f.tab.go_dir(work.clone());
        cursor_to(&mut f.tab, "dlink");
        keys(&mut f.tab, "L");
        assert_eq!(f.tab.cwd, work.join("real").canonicalize().unwrap());
        cursor_to(&mut f.tab, "inner.txt");
        keys(&mut f.tab, "L");
        assert!(status(&f.tab).contains("not a symlink"));
    }

    /// The `?` modal lists every key this pass added: the browse Here
    /// table, the help sections and every new state's table.
    #[test]
    fn help_lists_every_new_key() {
        let mut f = fx("help", &[("a", "")]);
        let here = f.tab.help_here();
        assert_eq!(here.title, "Here: browse");
        let keys_of = |sec: &kludge_tab_api::HelpSection| -> Vec<String> {
            sec.bindings.iter().map(|(k, _)| k.to_string()).collect()
        };
        let here_keys = keys_of(&here);
        for k in [
            "f", "s / S", "gg / G / Home / End", "g.", "gh", "-", "b{a-z}", "' / '{a-z}", "z", "L", "dd / D", "X",
            "r", "R", "E", "I", "Esc",
        ] {
            assert!(here_keys.iter().any(|h| h == k), "Here lacks {k}: {here_keys:?}");
        }
        let all: Vec<String> = f.tab.help_sections().iter().flat_map(keys_of).collect();
        for k in [":wq / :x / ZZ", "r", "Backspace", "y / Y", "n / N / Esc", ":e <path>"] {
            assert!(all.iter().any(|h| h == k), "help sections lack {k}");
        }
        // Each new state has its own table.
        keys(&mut f.tab, "X");
        assert_eq!(f.tab.help_here().title, "Here: delete for good?");
        keys(&mut f.tab, "\x1bD");
        assert_eq!(f.tab.help_here().title, "Here: delete?");
        keys(&mut f.tab, "n");
        assert!(!f.tab.help_here().bindings.is_empty());
    }

    /// One source: the reference sections are the tables, every Here
    /// section is one of them (same keys, same words), and the "most
    /// used" list is the browse table's head - nothing written twice.
    #[test]
    fn the_help_is_derived_from_the_tables() {
        let f = fx("help-derived", &[("a", "")]);
        let sections = f.tab.help_sections();
        let titles: Vec<&str> = sections.iter().map(|s| s.title).collect();
        let want: Vec<&str> = FILES_TABLES.iter().map(|t| t.title).collect();
        assert_eq!(titles, want);
        for t in FILES_TABLES {
            let sec = sections.iter().find(|s| s.title == t.title).unwrap();
            assert_eq!(sec.bindings, t.here_section().bindings, "{}", t.title);
            assert!(t.here.starts_with("Here: "), "{}", t.here);
        }
        let hints = f.tab.hints();
        assert!(!hints.is_empty() && hints.len() <= kludge_tab_api::MOST_USED);
        assert_eq!(hints, FILES_BROWSE.hints()[..hints.len()].to_vec());
        assert_eq!(f.tab.hint_row(), FILES_BROWSE.hints());
        // A key is written once per table.
        for t in FILES_TABLES {
            let mut keys: Vec<&str> = t.keys.iter().map(|(k, _, _)| *k).collect();
            keys.sort();
            let n = keys.len();
            keys.dedup();
            assert_eq!(keys.len(), n, "{} repeats a key", t.title);
        }
    }

    /// Measurement: one filter keystroke over a 10k-entry directory
    /// (printed as a PROBE line; the bound is a hang-catcher).
    #[test]
    fn probe_filter_10k_entries() {
        let dir = base("probe10k");
        for i in 0..10_000 {
            fs::write(dir.join("work").join(format!("file-{i:05}.txt")), "").unwrap();
        }
        let mut f = fx_in(dir, &[], None);
        assert_eq!(f.tab.entries.len(), 10_000);
        keys(&mut f.tab, "f");
        let mut worst = Duration::ZERO;
        let mut total = Duration::ZERO;
        for c in "file-0999".chars() {
            let t = Instant::now();
            keys(&mut f.tab, &c.to_string());
            let d = t.elapsed();
            worst = worst.max(d);
            total += d;
        }
        assert_eq!(names(&f.tab).len(), 10);
        assert_eq!(names(&f.tab)[0], "file-09990.txt");
        eprintln!(
            "PROBE files filter 10k entries: worst {:.2} ms, mean {:.2} ms per keystroke",
            worst.as_secs_f64() * 1e3,
            total.as_secs_f64() * 1e3 / 9.0
        );
        assert!(worst < Duration::from_secs(10));
    }

    /// Another writer's change, with an mtime no clock tick can hide.
    fn touch_later(path: &Path, secs: u64) {
        let t = SystemTime::now() + Duration::from_secs(secs);
        fs::File::open(path).unwrap().set_modified(t).unwrap();
    }

    /// One disk check now (the 1 s gate reset, as a second passing).
    fn poll_due(tab: &mut ExplorerTab) -> bool {
        tab.disk_check_at = None;
        tab.poll()
    }

    fn preview_text(tab: &ExplorerTab) -> String {
        match &tab.preview {
            Preview::Text(tp) => tp.pane.doc.text.clone(),
            _ => panic!("not a text preview"),
        }
    }

    /// A file another program creates in `cwd` is listed on the next due
    /// poll with the cursor on the same entry; a deleted one goes and the
    /// cursor clamps. Before the check is due nothing is read.
    #[test]
    fn the_listing_follows_files_added_and_removed() {
        let mut f = fx("disk-list", &[("b.txt", "b"), ("d.txt", "d")]);
        let work = f.dir.join("work");
        cursor_to(&mut f.tab, "d.txt");
        f.tab.disk_check_at = Some(Instant::now());
        fs::write(work.join("a.txt"), "a").unwrap();
        touch_later(&work, 10);
        assert!(!f.tab.poll(), "not due yet");
        assert_eq!(names(&f.tab), ["b.txt", "d.txt"]);
        assert!(poll_due(&mut f.tab));
        assert_eq!(names(&f.tab), ["a.txt", "b.txt", "d.txt"]);
        assert_eq!(f.tab.cursor_name().as_deref(), Some("d.txt"));
        assert_eq!(preview_text(&f.tab), "d");

        fs::remove_file(work.join("d.txt")).unwrap();
        touch_later(&work, 20);
        assert!(poll_due(&mut f.tab));
        assert_eq!(names(&f.tab), ["a.txt", "b.txt"]);
        assert_eq!(f.tab.cursor, 1, "clamped to the last entry");
        assert_eq!(preview_text(&f.tab), "b", "the successor is previewed");
    }

    /// The previewed text file rewritten: the preview shows the new text,
    /// the viewer's cursor kept (clamped when the file got shorter).
    #[test]
    fn the_preview_follows_its_file() {
        let long: String = (0..100).map(|i| format!("old {i}\n")).collect();
        let mut f = fx("disk-preview", &[("a.txt", &long)]);
        let file = f.dir.join("work").join("a.txt");
        assert!(preview_text(&f.tab).starts_with("old 0"));
        if let Preview::Text(tp) = &mut f.tab.preview {
            tp.pane.view.cursor = 50;
            tp.pane.view.top = 40;
        }
        let new: String = (0..120).map(|i| format!("new line {i}\n")).collect();
        fs::write(&file, &new).unwrap();
        touch_later(&file, 10);
        assert!(poll_due(&mut f.tab));
        assert!(preview_text(&f.tab).starts_with("new line 0"));
        let Preview::Text(tp) = &f.tab.preview else {
            unreachable!()
        };
        assert_eq!(
            (tp.pane.view.cursor, tp.pane.view.top),
            (50, 40),
            "scroll kept"
        );

        fs::write(&file, "short\nfile\n").unwrap();
        touch_later(&file, 20);
        assert!(poll_due(&mut f.tab));
        assert_eq!(preview_text(&f.tab), "short\nfile");
        let Preview::Text(tp) = &f.tab.preview else {
            unreachable!()
        };
        assert_eq!(tp.pane.view.cursor, 1, "clamped to the new last line");
        assert!(tp.pane.view.top <= 1);
    }

    /// Nothing changed: 50 due checks re-read neither the listing nor the
    /// preview (three stats each) and ask for no redraw.
    #[test]
    fn an_unchanged_directory_costs_no_re_read() {
        let mut f = fx("disk-idle", &[("a.txt", "a"), ("b.txt", "b")]);
        fs::create_dir_all(f.dir.join("work").join("sub")).unwrap();
        keys(&mut f.tab, "R");
        let (lists, previews) = (f.tab.listing_reads, f.tab.preview_reads);
        for _ in 0..50 {
            assert!(!poll_due(&mut f.tab));
        }
        assert_eq!(f.tab.listing_reads, lists, "no listing re-read");
        assert_eq!(f.tab.preview_reads, previews, "no preview re-read");
        // A directory preview follows its directory the same way.
        cursor_to(&mut f.tab, "sub");
        fs::write(f.dir.join("work").join("sub").join("x.txt"), "x").unwrap();
        touch_later(&f.dir.join("work").join("sub"), 10);
        assert!(poll_due(&mut f.tab));
        assert!(matches!(&f.tab.preview, Preview::Dir(v) if v.len() == 1));
        assert_eq!(f.tab.listing_reads, lists, "only the preview was read");
    }

    /// The inline edit (and a prompt) hold the listing; once it closes the
    /// next due check catches up.
    #[test]
    fn the_inline_edit_and_a_prompt_hold_the_listing() {
        let mut f = fx("disk-edit", &[("a.txt", "hello\n")]);
        let work = f.dir.join("work");
        keys(&mut f.tab, "I");
        assert!(f.tab.edit.is_some());
        fs::write(work.join("new.txt"), "n").unwrap();
        touch_later(&work, 10);
        assert!(!poll_due(&mut f.tab));
        assert_eq!(names(&f.tab), ["a.txt"]);
        keys(&mut f.tab, "\x1b");
        assert!(f.tab.edit.is_none(), "a clean Esc closes");
        assert!(poll_due(&mut f.tab));
        assert_eq!(names(&f.tab), ["a.txt", "new.txt"]);

        keys(&mut f.tab, "a");
        assert!(f.tab.prompt.is_some());
        fs::write(work.join("other.txt"), "o").unwrap();
        touch_later(&work, 20);
        assert!(!poll_due(&mut f.tab));
        assert_eq!(names(&f.tab).len(), 2);
        keys(&mut f.tab, "\x1b");
        assert!(poll_due(&mut f.tab));
        assert_eq!(names(&f.tab), ["a.txt", "new.txt", "other.txt"]);
        // The filter is kept across a refresh.
        keys(&mut f.tab, "fnew\n");
        fs::write(work.join("new2.txt"), "n").unwrap();
        touch_later(&work, 30);
        assert!(poll_due(&mut f.tab));
        assert_eq!(names(&f.tab), ["new.txt", "new2.txt"]);
    }

    /// `R` still re-reads by hand, cursor kept by name.
    #[test]
    fn capital_r_rereads_by_hand() {
        let mut f = fx("disk-r", &[("b.txt", "b")]);
        let lists = f.tab.listing_reads;
        fs::write(f.dir.join("work").join("a.txt"), "a").unwrap();
        keys(&mut f.tab, "R");
        assert_eq!(names(&f.tab), ["a.txt", "b.txt"]);
        assert_eq!(f.tab.cursor_name().as_deref(), Some("b.txt"));
        assert_eq!(f.tab.listing_reads, lists + 1);
    }

    /// Measurement: a due `poll` on a 2000-entry directory - the stat-only
    /// path (nothing changed) and the refresh path once (PROBE lines).
    #[test]
    #[ignore]
    fn probe_disk_check_2000_entries() {
        let dir = base("probe-disk");
        for i in 0..2000 {
            fs::write(dir.join("work").join(format!("file-{i:04}.txt")), "x").unwrap();
        }
        let mut f = fx_in(dir, &[], None);
        let work = f.dir.join("work");
        assert_eq!(f.tab.entries.len(), 2000);
        // `fx_in` made `home` beside `work` after the first read: settle.
        poll_due(&mut f.tab);
        const N: u32 = 10_000;
        let t = Instant::now();
        for _ in 0..N {
            f.tab.disk_check_at = None;
            assert!(!f.tab.poll());
        }
        let idle = t.elapsed();
        touch_later(&work, 10);
        let t = Instant::now();
        assert!(poll_due(&mut f.tab));
        let refresh = t.elapsed();
        eprintln!(
            "PROBE files disk check 2000 entries: unchanged {:.0} ns per poll; refresh {:.2} ms",
            idle.as_nanos() as f64 / N as f64,
            refresh.as_secs_f64() * 1e3
        );
    }
}
