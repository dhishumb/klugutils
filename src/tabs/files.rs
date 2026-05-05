use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use crate::{
    lsp::{LspDoc, LspManager},
    tabs::{Attachment, ChatContext, HelpSection},
};

use crossterm::event::{Event, KeyCode};
use edtui::{
    EditorEventHandler, EditorMode, EditorState, EditorView, Highlight, Index2, Lines,
    SyntaxHighlighter,
};
use lsp_types::{Diagnostic, DiagnosticSeverity};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use ratatui_image::{
    StatefulImage,
    picker::{Picker, ProtocolType},
    protocol::StatefulProtocol,
};
use syntect::{
    easy::HighlightLines,
    highlighting::{FontStyle, ThemeSet},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};

use super::{Tab, TabAction};

const PREVIEW_BYTE_LIMIT: u64 = 256 * 1024;
const PREVIEW_LINE_LIMIT: usize = 500;
const IMAGE_BYTE_LIMIT: u64 = 16 * 1024 * 1024;

pub struct FilesTab {
    cwd: PathBuf,
    entries: Vec<Entry>,
    parent_entries: Vec<Entry>,
    parent_selected: Option<usize>,
    cursor: usize,
    show_hidden: bool,
    preview: Preview,
    picker: Picker,
    edit: Option<EditState>,
    pending_action: Option<TabAction>,
    lsp: Arc<LspManager>,
    pending_fzf: Option<FzfKind>,
    clipboard: Option<Clipboard>,
    marked: HashSet<PathBuf>,
    prompt: Option<Prompt>,
    dd_pending: bool,
    status: Option<(String, StatusKind)>,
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

struct EditState {
    editor: EditorState,
    handler: EditorEventHandler,
    path: PathBuf,
    original_text: String,
    last_sent_text: String,
    dirty: bool,
    command: Option<String>,
    z_pending: bool,
    status: Option<(String, StatusKind)>,
    syntax_ext: Option<String>,
    lsp: Option<LspDoc>,
}

#[derive(Clone, Copy)]
enum StatusKind {
    Info,
    Error,
}

enum EditOutcome {
    Continue,
    Quit,
    QuitAndRun(TabAction),
}

struct Entry {
    name: String,
    is_dir: bool,
}

enum Preview {
    Text(Vec<Line<'static>>),
    Dir(Vec<Entry>),
    Binary(u64),
    Image(Box<StatefulProtocol>),
    ImageUnsupported,
    External { kind: &'static str, size: u64 },
    Empty,
    Error(String),
}

impl FilesTab {
    pub fn new(picker: Picker, lsp: Arc<LspManager>) -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let mut tab = Self {
            cwd,
            entries: Vec::new(),
            parent_entries: Vec::new(),
            parent_selected: None,
            cursor: 0,
            show_hidden: false,
            preview: Preview::Empty,
            picker,
            edit: None,
            pending_action: None,
            lsp,
            pending_fzf: None,
            clipboard: None,
            marked: HashSet::new(),
            prompt: None,
            dd_pending: false,
            status: None,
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
                    Ok(bytes) => {
                        let text = String::from_utf8_lossy(&bytes);
                        let truncated: String = text
                            .lines()
                            .take(PREVIEW_LINE_LIMIT)
                            .collect::<Vec<_>>()
                            .join("\n");
                        self.preview = Preview::Text(highlight(&truncated, ext.as_deref()));
                    }
                    Err(e) => self.preview = Preview::Error(e.to_string()),
                }
            }
            Err(e) => self.preview = Preview::Error(e.to_string()),
        }
    }

    fn load_svg(&self, path: &Path) -> Preview {
        if matches!(self.picker.protocol_type(), ProtocolType::Halfblocks) {
            return Preview::ImageUnsupported;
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
        if matches!(self.picker.protocol_type(), ProtocolType::Halfblocks) {
            return Preview::ImageUnsupported;
        }
        match fs::metadata(path) {
            Ok(m) if m.len() > IMAGE_BYTE_LIMIT => return Preview::Binary(m.len()),
            Err(e) => return Preview::Error(e.to_string()),
            _ => {}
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

    fn enter(&mut self) {
        let Some(entry) = self.entries.get(self.cursor) else {
            return;
        };
        let path = self.cwd.join(&entry.name);
        if !entry.is_dir {
            if matches!(self.preview, Preview::Text(_)) {
                self.open_editor(path);
            }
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
                        self.set_status(format!("renamed → {name}"), StatusKind::Info);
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
        let line = if let Some(prompt) = &self.prompt {
            match prompt {
                Prompt::Create(input) => Line::from(vec![
                    Span::styled(
                        " new ",
                        Style::default().fg(Color::Black).bg(Color::LightCyan).bold(),
                    ),
                    Span::raw(" "),
                    Span::raw(input.clone()),
                    Span::styled("▏", Style::default().fg(Color::LightMagenta)),
                    Span::styled(
                        "   (trailing / for directory, Esc cancel)",
                        Style::default().fg(Color::DarkGray),
                    ),
                ]),
                Prompt::Rename { input, target } => {
                    let name = target
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    Line::from(vec![
                        Span::styled(
                            " rename ",
                            Style::default().fg(Color::Black).bg(Color::LightYellow).bold(),
                        ),
                        Span::raw(" "),
                        Span::styled(name, Style::default().fg(Color::DarkGray)),
                        Span::styled(" → ", Style::default().fg(Color::DarkGray)),
                        Span::raw(input.clone()),
                        Span::styled("▏", Style::default().fg(Color::LightMagenta)),
                    ])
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
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return,
        };
        let syntax_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());
        let lsp = self.lsp.open_doc(&path, &content);
        self.edit = Some(EditState {
            editor: EditorState::new(Lines::from(content.as_str())),
            handler: EditorEventHandler::vim_mode(),
            path,
            last_sent_text: content.clone(),
            original_text: content,
            dirty: false,
            command: None,
            z_pending: false,
            status: None,
            syntax_ext,
            lsp,
        });
    }
}

impl Tab for FilesTab {
    fn name(&self) -> &str {
        "Files"
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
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
            render_editor(frame, cols[2], edit);
        } else {
            render_preview(frame, cols[2], &mut self.preview);
        }

        if let Some(footer_area) = footer {
            self.render_footer(frame, footer_area);
        }
    }

    fn captures_input(&self) -> bool {
        self.edit.is_some() || self.prompt.is_some()
    }

    fn take_pending_action(&mut self) -> Option<TabAction> {
        self.pending_action.take()
    }

    fn after_resume(&mut self) {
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
                (":q", "quit editor"),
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
                ("l/⏎", "open"),
                ("o", "OS open"),
                ("Y", "copy path"),
                ("Space", "mark"),
                ("y/x/p", "yank/cut/paste"),
                ("a", "new"),
                ("dd", "del"),
                ("r", "rename"),
                ("f", "find"),
                ("/", "grep"),
            ]
        }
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
                    label: format!("dirty buffer · {}", edit.path.display()),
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
            summary = format!("browsing {} · cursor on {} ({kind})", self.cwd.display(), path.display());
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
                title: "Files — browse",
                bindings: vec![
                    ("j / ↓", "Cursor down"),
                    ("k / ↑", "Cursor up"),
                    ("h / ←", "Up to parent directory"),
                    ("l / → / ⏎", "Enter directory or open file in editor"),
                    ("g / Home", "Top of listing"),
                    ("G / End", "Bottom of listing"),
                    (".", "Toggle hidden files"),
                    ("R", "Refresh listing"),
                    ("e", "Open highlighted file in $EDITOR"),
                    ("o", "Open in OS default app (PDF, MS docs, anything)"),
                    ("Y", "Copy path of highlighted entry to system clipboard"),
                    ("f", "Fuzzy file find via fzf"),
                    ("/", "Fuzzy text grep via fzf"),
                ],
            },
            HelpSection {
                title: "Files — file ops",
                bindings: vec![
                    ("Space", "Toggle mark on entry (advances cursor)"),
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
                title: "Files — editor (vim-modal)",
                bindings: vec![
                    ("h j k l w b 0 $ gg G", "vim motions via edtui"),
                    ("i / a / o", "Enter insert mode"),
                    ("Esc", "Insert/visual → normal"),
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
            match edit.handle_event(event) {
                EditOutcome::Continue => {}
                EditOutcome::Quit => {
                    self.edit = None;
                    self.update_preview();
                }
                EditOutcome::QuitAndRun(action) => {
                    self.edit = None;
                    self.update_preview();
                    self.pending_action = Some(action);
                }
            }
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

        match key.code {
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
            KeyCode::Char(' ') => self.toggle_mark(),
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
            KeyCode::Char('o') => self.open_in_default(),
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

impl EditState {
    fn handle_event(&mut self, event: &Event) -> EditOutcome {
        let Event::Key(key) = event else {
            return EditOutcome::Continue;
        };
        if !key.is_press() {
            return EditOutcome::Continue;
        }
        self.status = None;

        if let Some(buf) = self.command.as_mut() {
            match key.code {
                KeyCode::Char(c) => buf.push(c),
                KeyCode::Backspace => {
                    buf.pop();
                    if buf.is_empty() {
                        self.command = None;
                    }
                }
                KeyCode::Esc => self.command = None,
                KeyCode::Enter => {
                    let cmd = self.command.take().unwrap();
                    return self.execute_command(&cmd);
                }
                _ => {}
            }
            return EditOutcome::Continue;
        }

        if matches!(self.editor.mode, EditorMode::Normal) {
            match key.code {
                KeyCode::Char(':') => {
                    self.command = Some(":".into());
                    self.z_pending = false;
                    return EditOutcome::Continue;
                }
                KeyCode::Char('Z') => {
                    if self.z_pending {
                        self.z_pending = false;
                        return self.execute_command(":wq");
                    }
                    self.z_pending = true;
                    return EditOutcome::Continue;
                }
                KeyCode::Char('Q') if self.z_pending => {
                    self.z_pending = false;
                    return self.execute_command(":q!");
                }
                _ => self.z_pending = false,
            }
        } else {
            self.z_pending = false;
        }

        self.handler.on_event(event.clone(), &mut self.editor);
        let new_text = String::from(self.editor.lines.clone());
        self.dirty = new_text != self.original_text;
        if new_text != self.last_sent_text {
            if let Some(doc) = self.lsp.as_mut() {
                doc.did_change(new_text.clone());
            }
            self.last_sent_text = new_text;
        }
        EditOutcome::Continue
    }

    fn refresh_lsp(&mut self) {
        if let Some(doc) = self.lsp.as_mut()
            && doc.poll_diagnostics()
        {
            apply_diagnostic_highlights(&mut self.editor, doc.diagnostics());
        }
    }

    fn execute_command(&mut self, cmd: &str) -> EditOutcome {
        match cmd {
            ":w" => {
                self.save();
                EditOutcome::Continue
            }
            ":q" => {
                if self.dirty {
                    self.status = Some((
                        "no write since last change (use :q! to override)".into(),
                        StatusKind::Error,
                    ));
                    EditOutcome::Continue
                } else {
                    EditOutcome::Quit
                }
            }
            ":q!" => EditOutcome::Quit,
            ":wq" | ":x" => {
                if self.save() {
                    EditOutcome::Quit
                } else {
                    EditOutcome::Continue
                }
            }
            ":open" | ":e!" => {
                if self.dirty && !self.save() {
                    return EditOutcome::Continue;
                }
                let (program, mut args) = editor_command();
                args.push(self.path.display().to_string());
                let cwd = self
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                EditOutcome::QuitAndRun(TabAction::SuspendAndRun {
                    program,
                    args,
                    cwd,
                })
            }
            other => {
                self.status = Some((
                    format!("not an editor command: {other}"),
                    StatusKind::Error,
                ));
                EditOutcome::Continue
            }
        }
    }

    fn save(&mut self) -> bool {
        let text = String::from(self.editor.lines.clone());
        match fs::write(&self.path, &text) {
            Ok(()) => {
                self.original_text = text;
                self.dirty = false;
                self.status = Some((
                    format!("\"{}\" written", self.path.display()),
                    StatusKind::Info,
                ));
                true
            }
            Err(e) => {
                self.status = Some((format!("write failed: {e}"), StatusKind::Error));
                false
            }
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

fn editor_command() -> (String, Vec<String>) {
    let raw = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "vi".to_string());
    let mut parts = raw.split_whitespace();
    let program = parts.next().unwrap_or("vi").to_string();
    let args: Vec<String> = parts.map(String::from).collect();
    (program, args)
}

fn render_editor(frame: &mut Frame, area: Rect, edit: &mut EditState) {
    let dirty_marker = if edit.dirty { " [+]" } else { "" };
    let title_line = format!(" {}{} ", edit.path.display(), dirty_marker);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title_line,
            Style::default().fg(Color::LightMagenta).bold(),
        ))
        .border_style(Style::default().fg(Color::LightMagenta));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let layout = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);

    let highlighter = edit
        .syntax_ext
        .as_deref()
        .and_then(|e| SyntaxHighlighter::new("dracula", e).ok());
    let view = EditorView::new(&mut edit.editor).syntax_highlighter(highlighter);
    frame.render_widget(view, layout[0]);

    let mode_label = match edit.editor.mode {
        EditorMode::Normal => ("NORMAL", Color::LightCyan),
        EditorMode::Insert => ("INSERT", Color::LightGreen),
        EditorMode::Visual => ("VISUAL", Color::LightYellow),
        EditorMode::Search => ("SEARCH", Color::LightMagenta),
    };
    let mut spans: Vec<Span<'static>> = vec![
        Span::styled(
            format!(" {} ", mode_label.0),
            Style::default().fg(Color::Black).bg(mode_label.1).bold(),
        ),
        Span::raw(" "),
    ];

    if let Some(doc) = edit.lsp.as_ref() {
        let (errs, warns) = count_diagnostics(doc.diagnostics());
        if errs > 0 {
            spans.push(Span::styled(
                format!("E:{errs} "),
                Style::default().fg(Color::LightRed).bold(),
            ));
        }
        if warns > 0 {
            spans.push(Span::styled(
                format!("W:{warns} "),
                Style::default().fg(Color::LightYellow).bold(),
            ));
        }
        if errs == 0 && warns == 0 {
            spans.push(Span::styled(
                "LSP ✓ ",
                Style::default().fg(Color::LightGreen),
            ));
        }
    }

    if let Some(cmd) = &edit.command {
        spans.push(Span::styled(
            cmd.clone(),
            Style::default().fg(Color::White),
        ));
    } else if let Some((msg, kind)) = &edit.status {
        let color = match kind {
            StatusKind::Info => Color::LightGreen,
            StatusKind::Error => Color::LightRed,
        };
        spans.push(Span::styled(msg.clone(), Style::default().fg(color)));
    } else if let Some(diag_msg) = edit
        .lsp
        .as_ref()
        .and_then(|d| diag_at_cursor(d.diagnostics(), edit.editor.cursor))
    {
        spans.push(Span::styled(
            diag_msg,
            Style::default().fg(Color::LightRed).italic(),
        ));
    } else {
        spans.push(Span::styled(
            ":w · :q · :wq · :open $EDITOR · ZZ",
            Style::default().fg(Color::DarkGray),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), layout[1]);
}

fn count_diagnostics(diags: &[Diagnostic]) -> (usize, usize) {
    let mut errs = 0;
    let mut warns = 0;
    for d in diags {
        match d.severity {
            Some(DiagnosticSeverity::ERROR) => errs += 1,
            Some(DiagnosticSeverity::WARNING) => warns += 1,
            _ => {}
        }
    }
    (errs, warns)
}

fn diag_at_cursor(diags: &[Diagnostic], cursor: Index2) -> Option<String> {
    let row = cursor.row as u32;
    let col = cursor.col as u32;
    diags
        .iter()
        .find(|d| {
            let s = &d.range.start;
            let e = &d.range.end;
            if row < s.line || row > e.line {
                return false;
            }
            if row == s.line && col < s.character {
                return false;
            }
            if row == e.line && col > e.character {
                return false;
            }
            true
        })
        .map(|d| d.message.lines().next().unwrap_or("").to_string())
}

fn apply_diagnostic_highlights(editor: &mut EditorState, diags: &[Diagnostic]) {
    editor.highlights.clear();
    for d in diags {
        let style = match d.severity {
            Some(DiagnosticSeverity::ERROR) => Style::default()
                .fg(Color::LightRed)
                .add_modifier(Modifier::UNDERLINED),
            Some(DiagnosticSeverity::WARNING) => Style::default()
                .fg(Color::LightYellow)
                .add_modifier(Modifier::UNDERLINED),
            _ => Style::default()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::UNDERLINED),
        };
        let start = Index2::new(d.range.start.line as usize, d.range.start.character as usize);
        let end_col = (d.range.end.character as usize).saturating_sub(1);
        let end = Index2::new(d.range.end.line as usize, end_col);
        editor.highlights.push(Highlight::new(start, end, style));
    }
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
            let s = p.display().to_string();
            if s.len() > 40 {
                format!("…{}", &s[s.len() - 39..])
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
        Span::styled("● ", Style::default().fg(Color::LightYellow).bold())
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

fn render_preview(frame: &mut Frame, area: Rect, preview: &mut Preview) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            " preview ",
            Style::default().fg(Color::LightCyan),
        ))
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    match preview {
        Preview::Text(lines) => {
            frame.render_widget(
                Paragraph::new(lines.clone()).wrap(Wrap { trim: false }),
                inner,
            );
        }
        Preview::Dir(entries) => {
            let lines: Vec<Line> = entries.iter().map(format_entry).collect();
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Preview::Binary(size) => {
            frame.render_widget(
                Paragraph::new(format!("[binary · {size} bytes]"))
                    .style(Style::default().fg(Color::DarkGray)),
                inner,
            );
        }
        Preview::Image(proto) => {
            frame.render_stateful_widget(StatefulImage::default(), inner, proto.as_mut());
        }
        Preview::ImageUnsupported => {
            let lines = vec![
                Line::from(Span::styled(
                    "image preview not supported",
                    Style::default().fg(Color::LightYellow).bold(),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "this terminal lacks an inline-graphics protocol.",
                    Style::default().fg(Color::Gray),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "recommended terminals:",
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(vec![
                    Span::styled("  • ", Style::default().fg(Color::DarkGray)),
                    Span::styled("Kitty", Style::default().fg(Color::LightMagenta).bold()),
                    Span::styled(" — kitty graphics protocol", Style::default().fg(Color::Gray)),
                ]),
                Line::from(vec![
                    Span::styled("  • ", Style::default().fg(Color::DarkGray)),
                    Span::styled("Ghostty", Style::default().fg(Color::LightMagenta).bold()),
                    Span::styled(" — kitty graphics protocol", Style::default().fg(Color::Gray)),
                ]),
                Line::from(vec![
                    Span::styled("  • ", Style::default().fg(Color::DarkGray)),
                    Span::styled("WezTerm", Style::default().fg(Color::LightMagenta).bold()),
                    Span::styled(" — kitty + iTerm2 + sixel", Style::default().fg(Color::Gray)),
                ]),
                Line::from(vec![
                    Span::styled("  • ", Style::default().fg(Color::DarkGray)),
                    Span::styled("iTerm2", Style::default().fg(Color::LightMagenta).bold()),
                    Span::styled(" — iTerm2 inline images", Style::default().fg(Color::Gray)),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "note: zellij and tmux often block these protocols.",
                    Style::default().fg(Color::DarkGray).italic(),
                )),
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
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

fn highlight(text: &str, ext: Option<&str>) -> Vec<Line<'static>> {
    let ss = syntax_set();
    let theme = &theme_set().themes["base16-ocean.dark"];
    let syntax = ext
        .and_then(|e| ss.find_syntax_by_extension(e))
        .or_else(|| ss.find_syntax_by_first_line(text))
        .unwrap_or_else(|| ss.find_syntax_plain_text());
    let mut h = HighlightLines::new(syntax, theme);
    let mut out: Vec<Line<'static>> = Vec::new();
    for line in LinesWithEndings::from(text) {
        let ranges = h.highlight_line(line, ss).unwrap_or_default();
        let spans: Vec<Span<'static>> = ranges
            .iter()
            .map(|(style, t)| {
                let mut s = Style::default().fg(Color::Rgb(
                    style.foreground.r,
                    style.foreground.g,
                    style.foreground.b,
                ));
                if style.font_style.contains(FontStyle::BOLD) {
                    s = s.add_modifier(Modifier::BOLD);
                }
                if style.font_style.contains(FontStyle::ITALIC) {
                    s = s.add_modifier(Modifier::ITALIC);
                }
                if style.font_style.contains(FontStyle::UNDERLINE) {
                    s = s.add_modifier(Modifier::UNDERLINED);
                }
                Span::styled(t.trim_end_matches('\n').to_string(), s)
            })
            .collect();
        out.push(Line::from(spans));
    }
    out
}

fn syntax_set() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme_set() -> &'static ThemeSet {
    static T: OnceLock<ThemeSet> = OnceLock::new();
    T.get_or_init(ThemeSet::load_defaults)
}
