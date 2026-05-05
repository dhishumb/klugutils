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
    chat::ChatPane,
    config::Config,
    lsp::LspManager,
    store::Store,
    tabs::{HelpSection, Tab, TabAction, files::FilesTab, http::HttpTab},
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
    chat: ChatPane,
    chat_focused: bool,
    chat_collapsed: bool,
    terminal: Option<TerminalPane>,
    term_focused: bool,
    quit: bool,
    help_open: bool,
    pending_shell: bool,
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
        Self {
            tabs: vec![
                Box::new(FilesTab::new(picker, lsp)),
                Box::new(HttpTab::new(store.clone(), rt.clone())),
            ],
            active: 0,
            chat: ChatPane::new(GOAL, config, config_warning, rt, store),
            chat_focused: false,
            chat_collapsed: false,
            terminal: None,
            term_focused: false,
            quit: false,
            help_open: false,
            pending_shell: false,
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
                    }
                }
            }
        }
        Ok(())
    }

    fn render(&mut self, frame: &mut Frame) {
        let bottom_h = if self.terminal.is_some() {
            16
        } else if self.chat_collapsed {
            1
        } else {
            self.chat.height()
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
        if let Some(term) = self.terminal.as_mut() {
            term.render(frame, chunks[3], self.term_focused);
        } else if self.chat_collapsed {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        " chat collapsed ",
                        Style::default().fg(Color::DarkGray).italic(),
                    ),
                    Span::styled(
                        "— \\ to expand · ` for terminal",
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
            push("\\", "chat fold", true, &mut spans);
            push("`", "term", true, &mut spans);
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
                    ("q", "Quit"),
                    ("i", "Focus chat input"),
                    ("Esc", "Defocus chat or terminal → return to tab"),
                    ("\\", "Collapse / expand chat pane"),
                    ("`", "Toggle inline pty terminal in bottom slot"),
                    ("!", "Suspend to $SHELL (exit shell to return)"),
                    ("Tab / S-Tab", "Cycle tabs"),
                    ("1..9", "Jump to tab N"),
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
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('i') => {
                if self.chat_collapsed {
                    self.chat_collapsed = false;
                }
                self.chat_focused = true;
            }
            KeyCode::Char('\\') => self.chat_collapsed = !self.chat_collapsed,
            KeyCode::Char('`') => self.toggle_terminal(),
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

    fn toggle_terminal(&mut self) {
        if self.terminal.is_some() {
            self.terminal = None;
            self.term_focused = false;
        } else {
            match TerminalPane::spawn(14, 80) {
                Ok(t) => {
                    self.terminal = Some(t);
                    self.term_focused = true;
                }
                Err(_) => {}
            }
        }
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

    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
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
