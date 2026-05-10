use std::{
    io::stdout,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Tabs, Wrap},
};

use ratatui_image::picker::Picker;

use crate::{
    agents::index::Index,
    chat::ChatPane,
    config::Config,
    lsp::LspManager,
    process_view::{ProcessOutcome, ProcessView},
    store::Store,
    sysmon::SysMonitor,
    tabs::{
        HelpSection, Tab, TabAction, db::DbTab, editor::EditorTab, files::FilesTab, git::GitTab,
        http::HttpTab,
    },
    term::TerminalPane,
};
use std::sync::Arc;

const GOAL: &str =
    "kludge — a terminal workbench of slightly-hacked-together tools. Tabs hold independent utilities; the chat pane below \
     can drive any tab. Tab 1: yazi-style file explorer. Tab 2: Bruno-style HTTP client \
     backed by sled. Press Tab/Shift-Tab or 1..9 to switch tabs, i to focus chat, \
     Esc to return, q to quit.";

pub struct App {
    tabs: Vec<Box<dyn Tab>>,
    active: usize,
    /// Index of the Editor tab in `tabs`, used to honor
    /// `TabAction::OpenInEditorTab` without scanning by name on every action.
    editor_idx: usize,
    chat: ChatPane,
    chat_focused: bool,
    chat_state: ChatState,
    terminal: Option<TerminalPane>,
    terminal_state: TerminalState,
    term_focused: bool,
    quit: bool,
    help_open: bool,
    pending_shell: bool,
    sysmon: Arc<SysMonitor>,
    process_view: ProcessView,
    process_open: bool,
}

/// Chat-pane visibility. `\` cycles Collapsed → Normal → Maximized.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChatState {
    Collapsed,
    Normal,
    Maximized,
}

/// Inline-terminal visibility. `` ` `` cycles Hidden → Normal → Maximized.
/// The underlying [`TerminalPane`] stays alive across Hidden so the inner
/// shell keeps its scrollback / cwd / state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalState {
    Hidden,
    Normal,
    Maximized,
}

impl App {
    pub fn new(
        picker: Picker,
        lsp: Arc<LspManager>,
        store: Arc<Store>,
        rt: tokio::runtime::Handle,
        config: Arc<Config>,
        config_warning: Option<String>,
    ) -> Self {
        // The coder index is shared between the chat pane (which writes
        // it via !index and reads it for !search / !agent) and the new
        // DB tab (read-only browser + vector search UI). One Arc, two
        // consumers — keeps the HNSW cache in one place.
        let embed_client = Arc::new(crate::agents::embeddings::EmbeddingClient::new(
            config.router.embeddings.clone(),
        ));
        let index = Arc::new(
            Index::open(&store, embed_client, rt.clone(), config.coder.index.clone())
                .expect("open coder index trees"),
        );
        let tabs: Vec<Box<dyn Tab>> = vec![
            Box::new(FilesTab::new(picker, lsp.clone())),
            Box::new(HttpTab::new(store.clone(), rt.clone())),
            Box::new(EditorTab::new(lsp, config.clone(), store.clone())),
            Box::new(GitTab::new(rt.clone(), config.clone())),
            Box::new(DbTab::new(store.clone(), index.clone(), rt.clone())),
        ];
        let editor_idx = 2;
        let sysmon = SysMonitor::spawn(&rt);
        Self {
            tabs,
            active: 0,
            editor_idx,
            chat: ChatPane::new(GOAL, config, config_warning, rt, store, sysmon.clone(), index),
            chat_focused: false,
            chat_state: ChatState::Normal,
            terminal: None,
            terminal_state: TerminalState::Hidden,
            term_focused: false,
            quit: false,
            help_open: false,
            pending_shell: false,
            sysmon,
            process_view: ProcessView::new(),
            process_open: false,
        }
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> std::io::Result<()> {
        while !self.quit {
            if let Some(term) = self.terminal.as_mut()
                && term.pump()
            {
                self.terminal = None;
                self.term_focused = false;
            }
            terminal.draw(|frame| self.render(frame))?;
            if event::poll(Duration::from_millis(100))? {
                let evt = event::read()?;
                self.handle_event(&evt);
                if std::mem::take(&mut self.pending_shell) {
                    let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".into());
                    let cwd = std::env::current_dir()
                        .unwrap_or_else(|_| std::path::PathBuf::from("."));
                    suspend_and_run(terminal, &shell, &[], &cwd)?;
                }
                if let Some(action) = self.tabs[self.active].take_pending_action() {
                    match action {
                        TabAction::SuspendAndRun {
                            program,
                            args,
                            cwd,
                        } => {
                            suspend_and_run(terminal, &program, &args, &cwd)?;
                            self.tabs[self.active].after_resume();
                        }
                        TabAction::FzfSelect {
                            producer,
                            fzf_args,
                            cwd,
                        } => {
                            let sel = run_fzf(terminal, &producer, &fzf_args, &cwd)?;
                            self.tabs[self.active].fzf_selected(sel);
                        }
                        TabAction::OpenInEditorTab(path) => {
                            self.tabs[self.editor_idx].open_path(&path);
                            self.active = self.editor_idx;
                        }
                        TabAction::OpenHelp => {
                            self.help_open = true;
                        }
                        TabAction::SwitchTab(idx) => {
                            if idx < self.tabs.len() {
                                self.active = idx;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn render(&mut self, frame: &mut Frame) {
        let term_visible = self.terminal.is_some() && self.terminal_state != TerminalState::Hidden;
        let term_max = term_visible && self.terminal_state == TerminalState::Maximized;
        let chat_max = !term_max && self.chat_state == ChatState::Maximized;

        if term_max || chat_max {
            let chunks = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)])
                .split(frame.area());
            self.render_tab_bar(frame, chunks[0]);
            if term_max {
                if let Some(t) = self.terminal.as_mut() {
                    t.render(frame, chunks[1], self.term_focused);
                }
            } else {
                self.chat.render(frame, chunks[1], self.chat_focused);
            }
            if self.help_open {
                render_help_overlay(
                    frame,
                    &self.global_help(),
                    &self.tabs[self.active].help_sections(),
                );
            }
            if self.process_open {
                self.process_view.render(frame, frame.area(), &self.sysmon);
            }
            return;
        }

        let bottom_h: u16 = if term_visible {
            16
        } else {
            match self.chat_state {
                ChatState::Collapsed => 1,
                ChatState::Normal => self.chat.height(),
                ChatState::Maximized => unreachable!(),
            }
        };
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(bottom_h),
        ])
        .split(frame.area());

        self.render_tab_bar(frame, chunks[0]);
        self.tabs[self.active].render(frame, chunks[1]);
        self.render_hint_bar(frame, chunks[2]);
        if term_visible {
            if let Some(t) = self.terminal.as_mut() {
                t.render(frame, chunks[3], self.term_focused);
            }
        } else if self.chat_state == ChatState::Collapsed {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        " chat collapsed ",
                        Style::default().fg(Color::DarkGray).italic(),
                    ),
                    Span::styled(
                        "— \\ cycles · ` for terminal · i to focus chat",
                        Style::default().fg(Color::DarkGray),
                    ),
                ])),
                chunks[3],
            );
        } else {
            self.chat.render(frame, chunks[3], self.chat_focused);
        }

        if self.help_open {
            render_help_overlay(frame, &self.global_help(), &self.tabs[self.active].help_sections());
        }
        if self.process_open {
            self.process_view.render(frame, frame.area(), &self.sysmon);
        }
    }

    fn render_hint_bar(&self, frame: &mut Frame, area: Rect) {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let push = |key: &str, desc: &str, sep: bool, spans: &mut Vec<Span<'static>>| {
            if sep && !spans.is_empty() {
                spans.push(Span::styled(" · ", Style::default().fg(Color::DarkGray)));
            }
            spans.push(Span::styled(
                key.to_string(),
                Style::default().fg(Color::LightMagenta),
            ));
            spans.push(Span::styled(
                format!(": {desc}"),
                Style::default().fg(Color::DarkGray),
            ));
        };

        if self.term_focused {
            push("Esc", "leave terminal", true, &mut spans);
            push("`", "close terminal", true, &mut spans);
        } else if self.chat_focused {
            push("Esc", "leave chat", true, &mut spans);
            push("Enter", "send", true, &mut spans);
        } else if self.tabs[self.active].captures_input() {
            for (k, d) in self.tabs[self.active].hints() {
                push(k, d, true, &mut spans);
            }
        } else {
            push("?", "help", true, &mut spans);
            push("q", "quit", true, &mut spans);
            push("i", "chat", true, &mut spans);
            push("\\", "chat size", true, &mut spans);
            push("`", "term size", true, &mut spans);
            push("~", "system", true, &mut spans);
            push("!", "shell", true, &mut spans);
            push("Tab", "cycle", true, &mut spans);
            spans.push(Span::styled("  │  ", Style::default().fg(Color::DarkGray)));
            for (k, d) in self.tabs[self.active].hints() {
                push(k, d, true, &mut spans);
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn global_help(&self) -> Vec<HelpSection> {
        vec![
            HelpSection {
                title: "Global",
                bindings: vec![
                    ("?", "Toggle this help"),
                    ("~", "Toggle system / process popup"),
                    ("q", "Quit"),
                    ("i", "Focus chat input"),
                    ("Esc", "Defocus chat or terminal → return to tab"),
                    ("\\", "Cycle chat: collapsed → normal → maximized"),
                    ("`", "Cycle terminal: hidden → normal → maximized (state preserved)"),
                    ("!", "Suspend to $SHELL (exit shell to return)"),
                    ("Tab / S-Tab", "Cycle tabs"),
                    ("1..9", "Jump to tab N"),
                ],
            },
            HelpSection {
                title: "System popup (~)",
                bindings: vec![
                    ("j / k", "Select process"),
                    ("/", "Filter (Esc/Enter exits filter input)"),
                    ("K", "Kill selected (with y/N confirm)"),
                    ("g", "Toggle CPU/Mem sparkline focus"),
                    ("~ / Esc", "Close popup"),
                ],
            },
            HelpSection {
                title: "Chat (when focused)",
                bindings: vec![
                    ("Enter", "Send"),
                    ("Esc", "Leave chat input"),
                ],
            },
            HelpSection {
                title: "Terminal (when focused)",
                bindings: vec![
                    ("Esc", "Leave terminal (stays open)"),
                    ("`", "Close terminal"),
                    ("(any)", "Forwarded to the inner shell"),
                ],
            },
        ]
    }

    fn render_tab_bar(&self, frame: &mut Frame, area: Rect) {
        let titles: Vec<Line> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| Line::from(format!(" {} {} ", i + 1, t.name())))
            .collect();
        let tabs = Tabs::new(titles)
            .select(self.active)
            .block(Block::new())
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .fg(Color::Black)
                    .bg(Color::LightMagenta),
            );
        frame.render_widget(tabs, area);
    }

    fn handle_event(&mut self, evt: &Event) {
        let Event::Key(key) = evt else { return };
        if !key.is_press() {
            return;
        }

        if self.process_open {
            match self.process_view.handle_event(evt, &self.sysmon) {
                ProcessOutcome::Continue => {}
                ProcessOutcome::Close => self.process_open = false,
            }
            return;
        }

        if self.help_open {
            self.help_open = false;
            return;
        }

        if self.term_focused {
            if matches!(key.code, KeyCode::Esc) {
                self.term_focused = false;
                return;
            }
            if let Some(term) = self.terminal.as_mut() {
                term.handle_event(evt);
            }
            return;
        }

        if self.chat_focused {
            if matches!(key.code, KeyCode::Esc) {
                self.chat_focused = false;
                return;
            }
            let active = self.active;
            let tabs = &self.tabs;
            self.chat
                .handle_event(evt, || tabs[active].chat_context());
            return;
        }

        if self.tabs[self.active].captures_input() {
            self.tabs[self.active].handle_event(evt);
            return;
        }

        match key.code {
            KeyCode::Char('?') => self.help_open = true,
            KeyCode::Char('~') => self.process_open = true,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('i') => self.focus_chat(),
            KeyCode::Char('\\') => self.cycle_chat_state(),
            KeyCode::Char('`') => self.cycle_terminal_state(),
            KeyCode::Char('!') => self.pending_shell = true,
            KeyCode::Tab => self.active = (self.active + 1) % self.tabs.len(),
            KeyCode::BackTab => {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len()
            }
            KeyCode::Char(c @ '1'..='9') => {
                let idx = (c as usize) - ('1' as usize);
                if idx < self.tabs.len() {
                    self.active = idx;
                }
            }
            _ => self.tabs[self.active].handle_event(evt),
        }
    }

    /// `i` — focus the chat input. If the chat is collapsed, expand it
    /// to Normal first so the input has somewhere to draw.
    fn focus_chat(&mut self) {
        if self.chat_state == ChatState::Collapsed {
            self.chat_state = ChatState::Normal;
        }
        // Hide the inline terminal so chat actually shows up.
        if self.terminal.is_some() && self.terminal_state != TerminalState::Hidden {
            self.terminal_state = TerminalState::Hidden;
            self.term_focused = false;
        }
        self.chat_focused = true;
    }

    /// `\` — cycle chat: Collapsed → Normal → Maximized → Collapsed.
    fn cycle_chat_state(&mut self) {
        self.chat_state = match self.chat_state {
            ChatState::Collapsed => ChatState::Normal,
            ChatState::Normal => ChatState::Maximized,
            ChatState::Maximized => ChatState::Collapsed,
        };
        if self.chat_state == ChatState::Collapsed {
            self.chat_focused = false;
        }
        // Bringing chat forward: hide the terminal layer so chat is visible.
        if self.terminal.is_some() && self.terminal_state != TerminalState::Hidden {
            self.terminal_state = TerminalState::Hidden;
            self.term_focused = false;
        }
    }

    /// `` ` `` — cycle inline terminal: Hidden → Normal → Maximized → Hidden.
    /// Spawns the pty lazily on the first transition out of Hidden; never
    /// drops the [`TerminalPane`] while the pty is alive, so going back to
    /// Hidden preserves the inner shell's state (history, cwd, scrollback).
    fn cycle_terminal_state(&mut self) {
        if self.terminal.is_none() {
            match TerminalPane::spawn(14, 80) {
                Ok(t) => self.terminal = Some(t),
                Err(_) => return,
            }
            self.terminal_state = TerminalState::Normal;
            self.term_focused = true;
            self.chat_focused = false;
            return;
        }
        self.terminal_state = match self.terminal_state {
            TerminalState::Hidden => {
                self.term_focused = true;
                self.chat_focused = false;
                TerminalState::Normal
            }
            TerminalState::Normal => {
                self.term_focused = true;
                self.chat_focused = false;
                TerminalState::Maximized
            }
            TerminalState::Maximized => {
                self.term_focused = false;
                TerminalState::Hidden
            }
        };
    }
}

fn render_help_overlay(frame: &mut Frame, global: &[HelpSection], tab: &[HelpSection]) {
    let area = centered_rect(frame.area(), 70, 80);
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            " keybindings — press any key to close ",
            Style::default().fg(Color::LightMagenta).bold(),
        ))
        .border_style(Style::default().fg(Color::LightMagenta));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line<'static>> = Vec::new();
    let emit = |sections: &[HelpSection], lines: &mut Vec<Line<'static>>| {
        for section in sections {
            lines.push(Line::from(Span::styled(
                section.title.to_string(),
                Style::default().fg(Color::LightCyan).bold(),
            )));
            for (key, desc) in &section.bindings {
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(
                        format!("{:<14}", key),
                        Style::default().fg(Color::LightMagenta),
                    ),
                    Span::raw("  "),
                    Span::styled(desc.to_string(), Style::default().fg(Color::Gray)),
                ]));
            }
            lines.push(Line::raw(""));
        }
    };
    emit(global, &mut lines);
    emit(tab, &mut lines);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn centered_rect(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(v)[0]
}

fn suspend_and_run(
    terminal: &mut DefaultTerminal,
    program: &str,
    args: &[String],
    cwd: &Path,
) -> std::io::Result<()> {
    disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen)?;

    let _ = Command::new(program).args(args).current_dir(cwd).status();

    // Re-enter alt screen + raw mode. If either fails, the controlling tty
    // is gone (e.g. the user closed the terminal pane while the child shell
    // was still running). Bail out instead of letting the main loop spin in
    // a half-broken state, which would keep the sled lock held and prevent
    // the next `cargo run` from starting.
    if let Err(e) = enable_raw_mode() {
        eprintln!(
            "kludge: tty raw-mode unavailable after `!` ({e}); shell must \
             have detached. Exiting cleanly so the sled lock is released."
        );
        return Err(std::io::Error::other(format!(
            "tty lost after suspend: {e}"
        )));
    }
    if let Err(e) = execute!(stdout(), EnterAlternateScreen) {
        let _ = disable_raw_mode();
        eprintln!(
            "kludge: alt-screen unavailable after `!` ({e}); shell must \
             have detached. Exiting cleanly so the sled lock is released."
        );
        return Err(std::io::Error::other(format!(
            "tty lost after suspend: {e}"
        )));
    }
    terminal.clear()?;
    Ok(())
}

fn run_fzf(
    terminal: &mut DefaultTerminal,
    producer: &[String],
    fzf_args: &[String],
    cwd: &Path,
) -> std::io::Result<Option<String>> {
    if producer.is_empty() {
        return Ok(None);
    }
    disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen)?;

    let result = run_fzf_inner(producer, fzf_args, cwd);

    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    result
}

fn run_fzf_inner(
    producer: &[String],
    fzf_args: &[String],
    cwd: &Path,
) -> std::io::Result<Option<String>> {
    let mut producer_child = Command::new(&producer[0])
        .args(&producer[1..])
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let producer_stdout = producer_child.stdout.take().expect("piped");

    let fzf_child = Command::new("fzf")
        .args(fzf_args)
        .current_dir(cwd)
        .stdin(Stdio::from(producer_stdout))
        .stdout(Stdio::piped())
        .spawn()?;
    let output = fzf_child.wait_with_output()?;
    let _ = producer_child.wait();

    if !output.status.success() {
        return Ok(None);
    }
    let sel = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!sel.is_empty()).then_some(sel))
}
