use std::{
    fs,
    path::{Path, PathBuf},
};

use crossterm::event::{Event, KeyCode};
use edtui::{
    EditorEventHandler, EditorMode, EditorState, EditorTheme, EditorView, Highlight, Index2,
    Lines, SyntaxHighlighter,
};
use lsp_types::{Diagnostic, DiagnosticSeverity};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::{lsp::LspDoc, tabs::TabAction};

/// One open file in the kludge editor — an edtui buffer plus the bookkeeping
/// needed to drive vim ex-commands, dirty tracking, and LSP diagnostics.
pub struct Buffer {
    pub editor: EditorState,
    pub handler: EditorEventHandler,
    pub path: PathBuf,
    pub original_text: String,
    pub last_sent_text: String,
    pub dirty: bool,
    pub command: Option<String>,
    pub z_pending: bool,
    pub status: Option<(String, StatusKind)>,
    pub syntax_ext: Option<String>,
    pub lsp: Option<LspDoc>,
    /// Read-only buffer (e.g. Git diff/show output). Mutating keys and `:w`
    /// are dropped; `path` is treated as a label, not a write target.
    pub readonly: bool,
}

#[derive(Clone, Copy)]
pub enum StatusKind {
    Info,
    Error,
}

pub enum EditOutcome {
    Continue,
    /// User asked to close the buffer / inline editor. `force = true` means
    /// `:q!` (discard dirty content); `force = false` means the buffer
    /// already passed its own dirty check (or wasn't dirty).
    Quit { force: bool },
    QuitAndRun(TabAction),
    /// Buffer didn't recognize this ex command — host tab routes it
    /// (used for multi-buffer / split / set commands the EditorTab handles).
    Command(String),
}

impl Buffer {
    /// Open `path` in a fresh buffer, kicking off an LSP `didOpen` if a
    /// language server is registered for the extension. If the file does
    /// not exist yet the buffer starts empty and `:w` will create it (vim
    /// convention).
    pub fn open(
        lsp: &crate::lsp::LspManager,
        path: PathBuf,
    ) -> std::io::Result<Self> {
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let syntax_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());
        let lsp_doc = lsp.open_doc(&path, &content);
        Ok(Self {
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
            lsp: lsp_doc,
            readonly: false,
        })
    }

    /// Build an empty unnamed scratch buffer. `:w` on a scratch refuses
    /// (the label-style path isn't a sensible filename); use `:w <path>`
    /// to give it a name and save.
    pub fn scratch(label: String) -> Self {
        Self {
            editor: EditorState::new(Lines::from("")),
            handler: EditorEventHandler::vim_mode(),
            path: PathBuf::from(label),
            last_sent_text: String::new(),
            original_text: String::new(),
            dirty: false,
            command: None,
            z_pending: false,
            status: None,
            syntax_ext: None,
            lsp: None,
            readonly: false,
        }
    }

    fn is_scratch(&self) -> bool {
        let s = self.path.to_string_lossy();
        s.starts_with('[') && s.ends_with(']')
    }

    /// Build a read-only buffer from in-memory text. `label` is shown in
    /// the title; `syntax_ext` (e.g. "diff") drives syntect highlighting.
    /// No LSP, no on-disk write target.
    pub fn view_text(label: impl Into<PathBuf>, text: String, syntax_ext: Option<String>) -> Self {
        Self {
            editor: EditorState::new(Lines::from(text.as_str())),
            handler: EditorEventHandler::vim_mode(),
            path: label.into(),
            last_sent_text: text.clone(),
            original_text: text,
            dirty: false,
            command: None,
            z_pending: false,
            status: None,
            syntax_ext,
            lsp: None,
            readonly: true,
        }
    }

    /// Replace the buffer's contents in-place (used by the Git tab when
    /// the user navigates to a different file or commit). Keeps the same
    /// readonly flag. Resets cursor to the top.
    pub fn replace(&mut self, label: impl Into<PathBuf>, text: String, syntax_ext: Option<String>) {
        self.path = label.into();
        self.editor = EditorState::new(Lines::from(text.as_str()));
        self.last_sent_text = text.clone();
        self.original_text = text;
        self.dirty = false;
        self.command = None;
        self.z_pending = false;
        self.status = None;
        self.syntax_ext = syntax_ext;
        self.lsp = None;
    }

    pub fn handle_event(&mut self, event: &Event) -> EditOutcome {
        let Event::Key(key) = event else {
            return EditOutcome::Continue;
        };
        if !key.is_press() {
            return EditOutcome::Continue;
        }
        self.status = None;

        // In read-only mode only motion / ex-commands run; insert and visual
        // mutations are silently dropped. `:w` returns a status, never writes.
        if self.readonly && matches!(self.editor.mode, EditorMode::Insert | EditorMode::Visual) {
            self.editor.mode = EditorMode::Normal;
        }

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
                // Block keys that switch out of Normal mode in a read-only
                // buffer — i/I/a/A/o/O/c/s and friends. Motions go through.
                KeyCode::Char('i' | 'I' | 'a' | 'A' | 'o' | 'O' | 'c' | 's' | 'C' | 'S' | 'r' | 'R' | 'x' | 'D' | 'p' | 'P')
                    if self.readonly =>
                {
                    self.z_pending = false;
                    return EditOutcome::Continue;
                }
                _ => self.z_pending = false,
            }
        } else {
            self.z_pending = false;
        }

        self.handler.on_event(event.clone(), &mut self.editor);
        let new_text = String::from(self.editor.lines.clone());
        if !self.readonly {
            self.dirty = new_text != self.original_text;
            if new_text != self.last_sent_text {
                if let Some(doc) = self.lsp.as_mut() {
                    doc.did_change(new_text.clone());
                }
                self.last_sent_text = new_text;
            }
        }
        EditOutcome::Continue
    }

    pub fn refresh_lsp(&mut self) {
        if let Some(doc) = self.lsp.as_mut()
            && doc.poll_diagnostics()
        {
            apply_diagnostic_highlights(&mut self.editor, doc.diagnostics());
        }
    }

    fn execute_command(&mut self, cmd: &str) -> EditOutcome {
        // `:w` and `:w <path>` (save-as).
        if cmd == ":w" || cmd == ":write" {
            self.save();
            return EditOutcome::Continue;
        }
        if let Some(rest) = cmd
            .strip_prefix(":w ")
            .or_else(|| cmd.strip_prefix(":write "))
            .or_else(|| cmd.strip_prefix(":saveas "))
        {
            let target = rest.trim();
            if target.is_empty() {
                self.status = Some((":w needs a path".into(), StatusKind::Error));
                return EditOutcome::Continue;
            }
            self.path = PathBuf::from(target);
            // Recompute syntax extension for the new name so highlighting
            // updates after `:w foo.rs` on a scratch.
            self.syntax_ext = self
                .path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_lowercase());
            self.save();
            return EditOutcome::Continue;
        }
        match cmd {
            ":q" => {
                if self.dirty {
                    self.status = Some((
                        "no write since last change (use :q! to override)".into(),
                        StatusKind::Error,
                    ));
                    EditOutcome::Continue
                } else {
                    EditOutcome::Quit { force: false }
                }
            }
            ":q!" => EditOutcome::Quit { force: true },
            ":wq" | ":x" => {
                if self.save() {
                    EditOutcome::Quit { force: false }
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
            other => EditOutcome::Command(other.to_string()),
        }
    }

    fn save(&mut self) -> bool {
        if self.readonly {
            self.status = Some(("read-only buffer".into(), StatusKind::Error));
            return false;
        }
        if self.is_scratch() {
            self.status = Some((
                "scratch buffer — use `:w <path>` to save it under a name".into(),
                StatusKind::Error,
            ));
            return false;
        }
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

    /// Render the buffer into `area`. The chrome (border, mode/status line)
    /// uses the terminal palette — no fixed background — so the editor
    /// inherits the host terminal's look.
    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        let dirty_marker = if self.dirty { " [+]" } else { "" };
        let title_line = format!(" {}{} ", self.path.display(), dirty_marker);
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

        let highlighter = self
            .syntax_ext
            .as_deref()
            .and_then(|e| SyntaxHighlighter::new("dracula", e).ok());
        // edtui's default theme paints a hard black background; override
        // with a transparent base style so the terminal palette shows
        // through. Cursor + selection stay on their default high-contrast
        // styles for readability.
        let theme = EditorTheme::default()
            .base(Style::default())
            .line_numbers_style(Style::default().fg(Color::DarkGray));
        let view = EditorView::new(&mut self.editor)
            .theme(theme)
            .syntax_highlighter(highlighter);
        frame.render_widget(view, layout[0]);

        let mode_label = match self.editor.mode {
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

        if let Some(doc) = self.lsp.as_ref() {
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

        if let Some(cmd) = &self.command {
            spans.push(Span::styled(
                cmd.clone(),
                Style::default().fg(Color::White),
            ));
        } else if let Some((msg, kind)) = &self.status {
            let color = match kind {
                StatusKind::Info => Color::LightGreen,
                StatusKind::Error => Color::LightRed,
            };
            spans.push(Span::styled(msg.clone(), Style::default().fg(color)));
        } else if let Some(diag_msg) = self
            .lsp
            .as_ref()
            .and_then(|d| diag_at_cursor(d.diagnostics(), self.editor.cursor))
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

/// Resolve the user's external editor: `$VISUAL` → `$EDITOR` → `vi`. Returns
/// the program plus any args parsed off the command string (e.g. `code -w`).
/// Used by the Files-tab `e` key and the editor's `:open` ex-command.
pub fn editor_command() -> (String, Vec<String>) {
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
