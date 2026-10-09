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
};

use crossterm::event::{Event, KeyCode};
use kludge_buffer::json_view::{JsonDoc, PaneKey, ViewerPane};
use kludge_buffer::markdown::{self, Launch, MarkdownView};
use kludge_buffer::registers::Registers;
use kludge_buffer::{Buffer, EditOutcome, StatusKind, editor_command};
use kludge_lsp::LspManager;
use kludge_buffer::shared::SharedDocs;
use kludge_tab_api::{Attachment, ChatContext, HelpSection, SessionCtx, Tab, TabAction, TabRole};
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

pub struct ExplorerTab {
    cwd: PathBuf,
    /// Shared document text. The inline edit (`I`) must join the same
    /// document the Editor tab holds — otherwise the same file is live
    /// as two writable copies and whichever saves last wins silently.
    docs: SharedDocs,
    entries: Vec<Entry>,
    parent_entries: Vec<Entry>,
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
    pending_fzf: Option<FzfKind>,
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
}

#[derive(Clone, Copy)]
enum FzfKind {
    FilesByName,
    Grep,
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
    DeleteConfirm(PathBuf),
}

struct Entry {
    name: String,
    is_dir: bool,
}

enum Preview {
    /// A text file: a read-only vim viewer, and each line's syntax
    /// colours as byte ranges.
    Text(Box<TextPreview>),
    Dir(Vec<Entry>),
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
    /// when that is empty), anything else in the OS opener - on a worker,
    /// detached, with the session's child env. The report lands in `poll`.
    fn open_external(&mut self) {
        let Some(path) = self.current_path().filter(|p| p.is_file()) else {
            return;
        };
        let viewer = if markdown::is_markdown_path(&path) {
            self.markdown_viewer.as_str()
        } else {
            ""
        };
        self.launch = Some(markdown::launch_external(
            viewer,
            &path,
            self.ctx.child_env(),
        ));
        self.status = Some((
            format!(
                "opening {} ...",
                path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
            ),
            StatusKind::Info,
        ));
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
            pending_fzf: None,
            clipboard: None,
            marked: HashSet::new(),
            prompt: None,
            dd_pending: false,
            status: None,
            ctx: session,
            markdown_viewer: String::new(),
            launch: None,
        };
        tab.refresh();
        tab
    }

    fn refresh(&mut self) {
        self.entries = list_dir(&self.cwd, self.show_hidden);
        if let Some(parent) = self.cwd.parent() {
            self.parent_entries = list_dir(parent, self.show_hidden);
            self.parent_selected = self.cwd.file_name().and_then(|n| {
                let name = n.to_string_lossy();
                self.parent_entries.iter().position(|e| e.name == name)
            });
        } else {
            self.parent_entries.clear();
            self.parent_selected = None;
        }
        if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len().saturating_sub(1);
        }
        self.marked.retain(|p| p.exists());
        self.update_preview();
    }

    fn update_preview(&mut self) {
        let Some(entry) = self.entries.get(self.cursor) else {
            self.preview = Preview::Empty;
            return;
        };
        let path = self.cwd.join(&entry.name);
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
            self.cwd = path;
            self.cursor = 0;
            self.refresh();
        }
    }

    fn ascend(&mut self) {
        let Some(parent) = self.cwd.parent() else {
            return;
        };
        let prev_name = self.cwd.file_name().map(|n| n.to_string_lossy().into_owned());
        self.cwd = parent.to_path_buf();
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

    fn start_delete(&mut self) {
        if let Some(p) = self.current_path() {
            self.prompt = Some(Prompt::DeleteConfirm(p));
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
            Prompt::DeleteConfirm(path) => {
                let label = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                match remove_path(&path) {
                    Ok(()) => {
                        self.refresh();
                        if self.cursor >= self.entries.len() {
                            self.cursor = self.entries.len().saturating_sub(1);
                        }
                        self.update_preview();
                        self.set_status(format!("deleted: {label}"), StatusKind::Info);
                    }
                    Err(e) => self.set_status(format!("delete failed: {e}"), StatusKind::Error),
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
                Prompt::DeleteConfirm(target) => {
                    let name = target
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    Line::from(vec![
                        Span::styled(
                            " delete ",
                            Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                        ),
                        Span::raw(" "),
                        Span::styled(name, Style::default().fg(Color::LightRed).bold()),
                        Span::styled(" ? (y/n) ", Style::default().fg(Color::DarkGray)),
                    ])
                }
            }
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
        if let Some(Prompt::Create(s) | Prompt::Rename { input: s, .. }) = self.prompt.as_mut() {
            s.push_str(&kludge_tab_api::paste_line(text));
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
        self.cwd = parent;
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
        match open_in_default_app(&p) {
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

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        if std::mem::take(&mut self.preview_shed) {
            self.update_preview();
        }
        let footer_visible = self.prompt.is_some() || self.status.is_some();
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

        let editing = self.edit.is_some();
        render_listing(
            frame,
            cols[0],
            &short_title(self.cwd.parent()),
            &self.parent_entries,
            self.parent_selected,
            false,
            None,
        );
        let cwd_marks: Vec<bool> = self
            .entries
            .iter()
            .map(|e| self.marked.contains(&self.cwd.join(&e.name)))
            .collect();
        render_listing(
            frame,
            cols[1],
            &short_title(Some(&self.cwd)),
            &self.entries,
            (!self.entries.is_empty()).then_some(self.cursor),
            !editing,
            Some(&cwd_marks),
        );
        if let Some(edit) = self.edit.as_mut() {
            edit.refresh_lsp();
            edit.render_with_focus(frame, cols[2], true);
        } else {
            render_preview(frame, cols[2], &mut self.preview, self.preview_focus);
        }

        if let Some(footer_area) = footer {
            self.render_footer(frame, footer_area);
        }
    }

    fn captures_input(&self) -> bool {
        self.edit.is_some()
            || self.prompt.is_some()
            || matches!(&self.preview, Preview::Text(tp) if self.preview_focus && tp.front().typing())
    }

    /// `[ui] markdown_viewer`, for `O`.
    fn config_changed(&mut self, config: &Arc<kludge_config::Config>) {
        self.markdown_viewer = config.ui.markdown_viewer.clone();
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
        let mut changed = false;
        if let Some(r) = self.launch.as_ref().and_then(Launch::poll) {
            self.launch = None;
            self.status = Some(match r {
                Ok(m) => (m, StatusKind::Info),
                Err(e) => (e, StatusKind::Error),
            });
            changed = true;
        }
        changed | self.edit.as_mut().is_some_and(Buffer::sync_shared)
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn after_resume(&mut self, _success: bool) {
        self.refresh();
    }

    fn fzf_selected(&mut self, selection: Option<String>) {
        let kind = self.pending_fzf.take();
        let Some(sel) = selection else { return };
        let path = match kind {
            Some(FzfKind::FilesByName) => PathBuf::from(sel.trim()),
            Some(FzfKind::Grep) => match parse_grep_selection(&sel) {
                Some(p) => p,
                None => return,
            },
            None => return,
        };
        self.navigate_to(&path);
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.edit.is_some() {
            vec![
                (":w", "save"),
                (":q / Esc", "quit editor"),
                (":wq", "save+quit"),
                (":open", "$EDITOR"),
                ("ZZ", "save+quit"),
            ]
        } else if matches!(self.prompt, Some(Prompt::DeleteConfirm(_))) {
            vec![("y/n", "confirm/cancel")]
        } else if self.prompt.is_some() {
            vec![("Enter", "submit"), ("Esc", "cancel")]
        } else {
            vec![
                ("j/k", "nav"),
                ("Enter/l", "open in Editor"),
                ("I", "inline edit"),
                ("e", "$EDITOR"),
                ("o", "OS open"),
                ("O", "md viewer"),
                ("Y", "copy path"),
                ("m", "mark"),
                ("y/x/p", "yank/cut/paste"),
                ("a", "new"),
                ("dd", "del"),
                ("r", "rename"),
                ("f", "find"),
                ("/", "grep"),
            ]
        }
    }

    /// The state's keys (browse, the inline editor, a prompt, the delete
    /// confirm), short.
    fn hint_row(&self) -> Vec<(&'static str, &'static str)> {
        kludge_tab_api::here_hints(self.here().1)
    }

    /// The `?` modal's Here section: the state's keys, in full.
    fn help_here(&self) -> HelpSection {
        let (title, rows) = self.here();
        kludge_tab_api::here_section(title, rows)
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let mut attachments = Vec::new();
        let summary;
        if let Some(edit) = self.edit.as_ref() {
            let dirty = if edit.dirty { " (dirty)" } else { "" };
            summary = format!("editing {}{}", edit.path.display(), dirty);
            if edit.dirty {
                let body = String::from(edit.editor.lines.clone());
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

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Files - browse",
                bindings: vec![
                    ("j / Down", "Cursor down"),
                    ("k / Up", "Cursor up"),
                    ("h / Left", "Up to parent directory"),
                    (
                        "]",
                        "Focus the preview: a read-only vim viewer (motions, v / V, y / yy / Y, / ? n N; [ back)",
                    ),
                    (
                        "l / Right / Enter",
                        "Enter directory, or open file in the kludge Editor tab",
                    ),
                    ("g / Home", "Top of listing"),
                    ("G / End", "Bottom of listing"),
                    (".", "Toggle hidden files"),
                    ("R", "Refresh listing"),
                    ("E", "Same as Enter - open in kludge Editor tab (alias)"),
                    ("I", "Inline preview-edit (yazi-style three-pane edit, in this tab)"),
                    ("e", "Open highlighted file in $EDITOR (your nvim / vim / etc.)"),
                    ("o", "Open in OS default app (PDF, MS docs, anything)"),
                    (
                        "O",
                        "Markdown: open in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
                    ),
                    ("Y", "Copy path of highlighted entry to system clipboard"),
                    ("f", "Fuzzy file find via fzf"),
                    ("/", "Fuzzy text grep via fzf"),
                ],
            },
            HelpSection {
                title: "Files - file ops",
                bindings: vec![
                    ("m", "Toggle mark on entry (advances cursor)"),
                    ("M", "Mark every entry here (again: unmark them)"),
                    ("u", "Clear all marks"),
                    ("y", "Yank (copy) marked entries, or cursor entry"),
                    ("x", "Cut marked entries, or cursor entry"),
                    ("p", "Paste clipboard into cwd"),
                    ("a", "Add new file/dir (trailing / for dir)"),
                    ("r", "Rename highlighted entry"),
                    ("dd", "Delete highlighted entry (with confirm)"),
                ],
            },
            HelpSection {
                title: "Files - editor (vim-modal)",
                bindings: vec![
                    (
                        "h j k l w b e 0 $ gg G",
                        "vim motions; counts, `d`/`c`/`y` + motion, text objects, `.`, `U` redo too - the Editor help lists them",
                    ),
                    ("i / a / o", "Enter insert mode"),
                    (
                        "Esc",
                        "Insert/visual -> normal; in normal mode, close if clean (as :q)",
                    ),
                    (":w", "Write file"),
                    (":q / :q!", "Quit (refuses if dirty / force)"),
                    (":wq / :x", "Write + quit"),
                    (":open", "Save (if dirty), hand off to $EDITOR"),
                    ("ZZ / ZQ", "Save+quit / quit no save"),
                ],
            },
        ]
    }

    fn handle_event(&mut self, event: &Event) {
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
                            format!("`{cmd}` - use the Editor tab (3) for multi-buffer / splits"),
                            StatusKind::Error,
                        ));
                    }
                }
            }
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
            KeyCode::Char('j') | KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_cursor(-1),
            KeyCode::Char('h') | KeyCode::Left => self.ascend(),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => self.enter(),
            KeyCode::Char('g') | KeyCode::Home => {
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
            KeyCode::Char('f') => {
                self.pending_fzf = Some(FzfKind::FilesByName);
                self.pending_action = Some(TabAction::FzfSelect {
                    producer: file_lister_cmd(),
                    fzf_args: vec!["--prompt=files> ".into()],
                    cwd: self.cwd.clone(),
                });
            }
            KeyCode::Char('/') => {
                self.pending_fzf = Some(FzfKind::Grep);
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

fn has_program(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|p| {
                let candidate = p.join(name);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn file_lister_cmd() -> Vec<String> {
    if has_program("fd") {
        vec![
            "fd".into(),
            "--type".into(),
            "f".into(),
            "--color=never".into(),
            "--hidden".into(),
            "--exclude".into(),
            ".git".into(),
        ]
    } else {
        vec![
            "find".into(),
            ".".into(),
            "-type".into(),
            "f".into(),
            "-not".into(),
            "-path".into(),
            "*/.git/*".into(),
        ]
    }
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

fn move_path(src: &Path, dst: &Path) -> std::io::Result<()> {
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

fn open_in_default_app(path: &Path) -> std::io::Result<()> {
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
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

fn list_dir(path: &Path, show_hidden: bool) -> Vec<Entry> {
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = rd
        .filter_map(|r| r.ok())
        .filter_map(|d| {
            let name = d.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                return None;
            }
            let is_dir = d.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some(Entry { name, is_dir })
        })
        .collect();
    out.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
    out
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
    match path {
        Some(p) => {
            // ASCII `...` (see the editor's `short_path`); cut on chars.
            let s = p.display().to_string();
            let n = s.chars().count();
            if n > 40 {
                format!("...{}", s.chars().skip(n - 37).collect::<String>())
            } else {
                s
            }
        }
        None => String::from("(root)"),
    }
}

fn render_listing(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    entries: &[Entry],
    selected: Option<usize>,
    focused: bool,
    marks: Option<&[bool]>,
) {
    let items: Vec<ListItem> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let marked = marks.map(|m| m.get(i).copied().unwrap_or(false)).unwrap_or(false);
            ListItem::new(format_entry_marked(e, marked))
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
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(format!(" {title} "), title_style))
        .border_style(border_style);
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
    let body = if e.is_dir {
        Span::styled(
            format!("{}/", e.name),
            Style::default().fg(Color::Cyan).bold(),
        )
    } else {
        Span::raw(e.name.clone())
    };
    Line::from(vec![prefix, body])
}

fn render_preview(frame: &mut Frame, area: Rect, preview: &mut Preview, focused: bool) {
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
            let lines: Vec<Line> = entries.iter().map(format_entry).collect();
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

    /// `O` with `[ui] markdown_viewer` set runs it with the path (a fake
    /// viewer records its argv); empty, the OS opener (a fake `open` /
    /// `xdg-open` first on the child env's PATH); the default `mdx` not
    /// installed falls back to the opener and says so.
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
        assert_eq!(
            settle_launch(&mut f.tab),
            (format!("opened a.md in {}", viewer.display()), true)
        );
        assert_eq!(
            wait_for(&viewer_out).trim(),
            format!("--watch {}", f.dir.join("a.md").display())
        );
        // From the focused preview too.
        let _ = fs::remove_file(&viewer_out);
        keys(&mut f.tab, "]O");
        settle_launch(&mut f.tab);
        assert!(wait_for(&viewer_out).contains("a.md"));
        keys(&mut f.tab, "[");

        // Empty: the OS opener, found on the session's PATH.
        let opener_out = f.dir.join("opener.txt");
        fake_program(&bin, markdown::os_opener(), &opener_out);
        f.tab
            .ctx
            .set_child_env(vec![("PATH".into(), bin.display().to_string())]);
        let mut cfg = kludge_config::Config::default();
        cfg.ui.markdown_viewer = String::new();
        f.tab.config_changed(&Arc::new(cfg));
        keys(&mut f.tab, "O");
        let (msg, ok) = settle_launch(&mut f.tab);
        assert!(ok && msg.contains(markdown::os_opener()), "{msg}");
        assert_eq!(wait_for(&opener_out).trim(), f.dir.join("a.md").display().to_string());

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
    /// This state's "Here" table and its title.
    fn here(&self) -> (&'static str, &'static [kludge_tab_api::HereKey]) {
        if self.edit.is_some() {
            ("Here: inline edit", FILES_EDIT_HERE)
        } else if matches!(self.prompt, Some(Prompt::DeleteConfirm(_))) {
            ("Here: delete?", FILES_CONFIRM_HERE)
        } else if self.prompt.is_some() {
            ("Here: name prompt", FILES_PROMPT_HERE)
        } else if self.preview_focused() {
            ("Here: preview", FILES_PREVIEW_HERE)
        } else {
            ("Here: browse", FILES_BROWSE_HERE)
        }
    }
}

/// The Files tab's "Here" keys, per state: `(key, short, full)`.
const FILES_BROWSE_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k", "move", "Cursor down / up"),
    (
        "l / Enter",
        "open",
        "Enter the directory, or open the file in the Editor tab",
    ),
    ("h", "parent", "Up to the parent directory"),
    (
        "]",
        "preview",
        "Focus the preview: a read-only vim viewer over the file",
    ),
    (
        "m",
        "mark",
        "Toggle the mark on the entry (and step down)",
    ),
    ("M", "mark all", "Mark every entry here; again unmarks them"),
    (
        "y / x / p",
        "yank / cut / paste",
        "Yank or cut the marked entries (or the cursor's), paste into this directory",
    ),
    (
        "a",
        "new",
        "Add a file or directory (a trailing / makes a directory)",
    ),
    ("r", "rename", "Rename the entry"),
    ("dd", "delete", "Delete the entry (asks y / n)"),
    (
        "I",
        "inline edit",
        "Edit the file here, in the preview pane (vim keys)",
    ),
    ("e", "$EDITOR", "Open the file in $EDITOR"),
    ("o", "OS open", "Open with the OS default app"),
    (
        "O",
        "md viewer",
        "A markdown file: open it in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
    ),
    ("Y", "copy path", "Copy the entry's path to the clipboard"),
    (
        "f / /",
        "find / grep",
        "Fuzzy file find / text grep through fzf",
    ),
    (".", "hidden", "Show / hide hidden files"),
    ("u", "clear marks", "Clear every mark"),
];

/// The focused preview (`]`): a read-only vim viewer over the file.
const FILES_PREVIEW_HERE: &[kludge_tab_api::HereKey] = &[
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
];

const FILES_EDIT_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "i / a / o",
        "insert",
        "Insert mode (vim motions in normal mode)",
    ),
    (
        "Esc",
        "normal / close",
        "Insert -> normal; in normal mode close when clean (as :q)",
    ),
    (":w", "save", "Write the file"),
    (":wq / ZZ", "save + close", "Write and close the editor"),
    (":q!", "discard", "Close without saving"),
    (
        ":open",
        "$EDITOR",
        "Save if dirty and hand the file to $EDITOR",
    ),
];

const FILES_CONFIRM_HERE: &[kludge_tab_api::HereKey] = &[
    ("y", "delete", "Delete the entry"),
    ("n / Esc", "cancel", "Keep it"),
];

const FILES_PROMPT_HERE: &[kludge_tab_api::HereKey] = &[
    ("Enter", "submit", "Create / rename with the typed name"),
    ("Esc", "cancel", "Back to the listing, nothing changed"),
];
