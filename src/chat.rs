use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{Event, KeyCode};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use tokio::runtime::Handle;

use crate::agents::{AgentEvent, AgentManager};
use crate::config::Config;
use crate::tabs::{Attachment, ChatContext};

pub struct ChatPane {
    goal: String,
    transcript: Vec<Entry>,
    input: String,

    agents: AgentManager,
    config: Arc<Config>,
    config_warning: Option<String>,

    route_override: Option<String>,
    pending_attachments: Vec<Attachment>,
}

enum Entry {
    User(String),
    Assistant {
        agent: String,
        body: String,
        streaming: bool,
    },
    System(String),
    Error(String),
}

impl ChatPane {
    pub fn new(
        goal: &str,
        config: Arc<Config>,
        config_warning: Option<String>,
        rt: Handle,
    ) -> Self {
        let agents = AgentManager::new(config.clone(), rt);
        let mut transcript: Vec<Entry> = Vec::new();
        if let Some(w) = &config_warning {
            transcript.push(Entry::Error(format!("config: {w}")));
        }
        let default = agents
            .config()
            .default_agent()
            .unwrap_or_else(|| "(none configured)".into());
        transcript.push(Entry::System(format!(
            "kludge chat ready · default agent: {default} · type !help for commands"
        )));
        Self {
            goal: goal.to_string(),
            transcript,
            input: String::new(),
            agents,
            config,
            config_warning,
            route_override: None,
            pending_attachments: Vec::new(),
        }
    }

    pub fn height(&self) -> u16 {
        12
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        self.drain_agent_events();

        let border_style = if focused {
            Style::default().fg(Color::LightMagenta)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let route_label = self
            .route_override
            .clone()
            .unwrap_or_else(|| match self.config.default_agent() {
                Some(n) => format!("auto→{n}"),
                None => "(no agents)".into(),
            });
        let title = if focused {
            Span::styled(
                format!(" chat (focused) · route: {route_label} "),
                Style::default().fg(Color::LightMagenta).bold(),
            )
        } else {
            Span::styled(
                format!(" chat (i) · route: {route_label} "),
                Style::default().fg(Color::DarkGray),
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let layout =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);

        let mut lines: Vec<Line<'static>> = Vec::new();
        if self.transcript.is_empty() {
            lines.push(Line::from(Span::styled(
                self.goal.clone(),
                Style::default().italic().fg(Color::Cyan).dim(),
            )));
        }
        for entry in &self.transcript {
            for l in entry_lines(entry) {
                lines.push(l);
            }
        }
        if !self.pending_attachments.is_empty() {
            lines.push(Line::from(Span::styled(
                format!(
                    "[{} attachment(s) queued — !detach to clear]",
                    self.pending_attachments.len()
                ),
                Style::default().fg(Color::LightYellow).italic(),
            )));
        }
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }),
            layout[0],
        );

        let arrow_color = if focused {
            Color::LightMagenta
        } else {
            Color::DarkGray
        };
        let prompt = Line::from(vec![
            Span::styled("› ", Style::default().fg(arrow_color).bold()),
            self.input.clone().into(),
            if focused {
                Span::styled("▏", Style::default().fg(Color::LightMagenta))
            } else {
                Span::raw("")
            },
        ]);
        frame.render_widget(Paragraph::new(prompt), layout[1]);
    }

    /// Handle a key event. The `ctx_provider` closure is invoked at most
    /// once per call when the chat needs the active tab's `ChatContext`
    /// (either to send to an agent or to dump for `!ctx`).
    pub fn handle_event(
        &mut self,
        event: &Event,
        ctx_provider: impl FnOnce() -> Option<ChatContext>,
    ) {
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }
        match key.code {
            KeyCode::Char(c) => self.input.push(c),
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Enter => {
                let line = std::mem::take(&mut self.input);
                let trimmed = line.trim().to_string();
                if trimmed.is_empty() {
                    return;
                }
                if let Some(rest) = trimmed.strip_prefix('!') {
                    let lazy_ctx = LazyCtx::new(ctx_provider);
                    self.run_command(rest, lazy_ctx);
                } else {
                    self.submit_prompt(trimmed, ctx_provider());
                }
            }
            _ => {}
        }
    }

    fn drain_agent_events(&mut self) {
        for (agent, ev) in self.agents.drain_events() {
            match ev {
                AgentEvent::Token(t) => self.append_token(&agent, &t),
                AgentEvent::Done => self.finalize_assistant(&agent),
                AgentEvent::System(s) => self.transcript.push(Entry::System(s)),
                AgentEvent::Error(e) => {
                    self.finalize_assistant(&agent);
                    self.transcript.push(Entry::Error(format!("{agent}: {e}")));
                }
            }
        }
    }

    fn append_token(&mut self, agent: &str, text: &str) {
        if let Some(Entry::Assistant {
            agent: a,
            body,
            streaming: true,
        }) = self.transcript.last_mut()
        {
            if a == agent {
                body.push_str(text);
                return;
            }
        }
        self.transcript.push(Entry::Assistant {
            agent: agent.to_string(),
            body: text.to_string(),
            streaming: true,
        });
    }

    fn finalize_assistant(&mut self, agent: &str) {
        for e in self.transcript.iter_mut().rev() {
            if let Entry::Assistant {
                agent: a,
                streaming,
                ..
            } = e
            {
                if a == agent {
                    *streaming = false;
                }
                break;
            }
        }
    }

    fn submit_prompt(&mut self, text: String, ctx: Option<ChatContext>) {
        self.transcript.push(Entry::User(text.clone()));

        let agent_name = match self.pick_agent() {
            Some(n) => n,
            None => {
                self.transcript.push(Entry::Error(
                    "no agents configured — edit ~/.kludge/config.toml then !reload".into(),
                ));
                return;
            }
        };

        let ctx = if self.config.chat.attach_active_tab {
            ctx
        } else {
            None
        };
        let attachments = std::mem::take(&mut self.pending_attachments);

        match self
            .agents
            .prompt(&agent_name, text, ctx, attachments)
        {
            Ok(_) => {}
            Err(e) => self.transcript.push(Entry::Error(e)),
        }
    }

    fn pick_agent(&self) -> Option<String> {
        if let Some(name) = &self.route_override {
            return Some(name.clone());
        }
        self.config.default_agent()
    }

    fn run_command<F: FnOnce() -> Option<ChatContext>>(
        &mut self,
        raw: &str,
        mut ctx: LazyCtx<F>,
    ) {
        let mut parts = raw.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        match cmd {
            "help" => self.cmd_help(),
            "agents" => self.cmd_agents(),
            "route" => self.cmd_route(&rest),
            "broadcast" => self.transcript.push(Entry::System(
                "broadcast: queued for the next prompt (phase 2 will honor this)".into(),
            )),
            "attach" => self.cmd_attach(&rest),
            "detach" => self.cmd_detach(),
            "ctx" => self.dump_context(ctx.take()),
            "reload" => self.cmd_reload(),
            "reset" => self.cmd_reset(&rest),
            other => self
                .transcript
                .push(Entry::Error(format!("unknown command: !{other}"))),
        }
    }

    fn cmd_help(&mut self) {
        let lines = [
            "!help                show this list",
            "!agents              list configured agents and session state",
            "!route <name|auto>   pin (or unpin) routing",
            "!broadcast           one-shot fan-out (phase 2)",
            "!attach <path>       queue a file attachment for the next turn",
            "!detach              clear queued attachments",
            "!ctx                 dump the active tab's ChatContext",
            "!reload              re-read ~/.kludge/config.toml",
            "!reset [all]         tear down current (or every) session",
        ];
        for l in lines {
            self.transcript.push(Entry::System(l.into()));
        }
    }

    fn cmd_agents(&mut self) {
        let listing = self.agents.list();
        if listing.is_empty() {
            self.transcript.push(Entry::System(
                "no agents configured — edit ~/.kludge/config.toml".into(),
            ));
            return;
        }
        for (name, kind, alive) in listing {
            let state = if alive { "live" } else { "idle" };
            self.transcript.push(Entry::System(format!(
                "  {state:<4}  {kind:<8}  {name}"
            )));
        }
    }

    fn cmd_route(&mut self, rest: &[&str]) {
        let Some(&target) = rest.first() else {
            self.transcript.push(Entry::Error(
                "usage: !route <agent name>  |  !route auto".into(),
            ));
            return;
        };
        if target == "auto" {
            self.route_override = None;
            self.transcript.push(Entry::System("route: auto".into()));
            return;
        }
        if self.config.agent(target).is_none() {
            self.transcript
                .push(Entry::Error(format!("unknown agent: {target}")));
            return;
        }
        self.route_override = Some(target.to_string());
        self.transcript
            .push(Entry::System(format!("route pinned: {target}")));
    }

    fn cmd_attach(&mut self, rest: &[&str]) {
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !attach <path>".into()));
            return;
        }
        let raw = rest.join(" ");
        let path = PathBuf::from(&raw);
        let path = if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        };
        if !path.exists() {
            self.transcript
                .push(Entry::Error(format!("not found: {}", path.display())));
            return;
        }
        let display = path.display().to_string();
        self.pending_attachments
            .push(Attachment::File { path, range: None });
        self.transcript
            .push(Entry::System(format!("attached: {display}")));
    }

    fn cmd_detach(&mut self) {
        if self.pending_attachments.is_empty() {
            self.transcript
                .push(Entry::System("no queued attachments".into()));
            return;
        }
        let n = self.pending_attachments.len();
        self.pending_attachments.clear();
        self.transcript
            .push(Entry::System(format!("cleared {n} attachment(s)")));
    }

    fn dump_context(&mut self, ctx: Option<ChatContext>) {
        match ctx {
            None => self
                .transcript
                .push(Entry::System("active tab provided no chat context".into())),
            Some(c) => {
                self.transcript.push(Entry::System(format!(
                    "context · {} · {}",
                    c.kind, c.summary
                )));
                for a in &c.attachments {
                    self.transcript.push(Entry::System(attachment_line(a)));
                }
            }
        }
    }

    fn cmd_reload(&mut self) {
        let (cfg, warn) = Config::load_or_default();
        let cfg = Arc::new(cfg);
        self.config = cfg.clone();
        self.config_warning = warn.clone();
        self.agents.replace_config(cfg);
        if let Some(w) = warn {
            self.transcript
                .push(Entry::Error(format!("config: {w}")));
        }
        let default = self.config.default_agent().unwrap_or_else(|| "(none)".into());
        self.transcript.push(Entry::System(format!(
            "config reloaded · default agent: {default}"
        )));
    }

    fn cmd_reset(&mut self, rest: &[&str]) {
        if rest.first() == Some(&"all") {
            let n = self.agents.reset_all();
            self.transcript
                .push(Entry::System(format!("dropped {n} session(s)")));
            return;
        }
        let Some(target) = self.pick_agent() else {
            self.transcript
                .push(Entry::Error("no agent picked".into()));
            return;
        };
        if self.agents.reset(&target) {
            self.transcript
                .push(Entry::System(format!("dropped session: {target}")));
        } else {
            self.transcript
                .push(Entry::System(format!("no live session for {target}")));
        }
    }
}

fn entry_lines(entry: &Entry) -> Vec<Line<'static>> {
    match entry {
        Entry::User(text) => wrap_block("user", Color::LightBlue, text, false),
        Entry::Assistant {
            agent,
            body,
            streaming,
        } => wrap_block(agent, Color::LightGreen, body, *streaming),
        Entry::System(text) => vec![Line::from(Span::styled(
            text.clone(),
            Style::default().fg(Color::DarkGray).italic(),
        ))],
        Entry::Error(text) => vec![Line::from(Span::styled(
            text.clone(),
            Style::default().fg(Color::LightRed),
        ))],
    }
}

fn wrap_block(prefix: &str, color: Color, body: &str, streaming: bool) -> Vec<Line<'static>> {
    let prefix_owned = prefix.to_string();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut iter = body.split('\n');
    if let Some(first) = iter.next() {
        let mut spans = vec![
            Span::styled(prefix_owned.clone(), Style::default().fg(color).bold()),
            Span::raw(": "),
            Span::raw(first.to_string()),
        ];
        if streaming && iter.clone().next().is_none() {
            spans.push(Span::styled("▏", Style::default().fg(color)));
        }
        lines.push(Line::from(spans));
    }
    for rest in iter {
        let mut spans = vec![
            Span::styled(
                "  ".to_string() + &" ".repeat(prefix_owned.len()),
                Style::default(),
            ),
            Span::raw(rest.to_string()),
        ];
        if streaming {
            spans.push(Span::styled("▏", Style::default().fg(color)));
        }
        lines.push(Line::from(spans));
    }
    lines
}

struct LazyCtx<F: FnOnce() -> Option<ChatContext>> {
    inner: Option<F>,
}

impl<F: FnOnce() -> Option<ChatContext>> LazyCtx<F> {
    fn new(f: F) -> Self {
        Self { inner: Some(f) }
    }
    fn take(&mut self) -> Option<ChatContext> {
        self.inner.take().and_then(|f| f())
    }
}

fn attachment_line(a: &Attachment) -> String {
    match a {
        Attachment::File { path, range } => match range {
            Some((s, e)) => format!("  attach: file {} (lines {s}..{e})", path.display()),
            None => format!("  attach: file {}", path.display()),
        },
        Attachment::Text { label, body } => {
            format!("  attach: text · {label} · {} bytes", body.len())
        }
        Attachment::Json { label, .. } => format!("  attach: json · {label}"),
    }
}
