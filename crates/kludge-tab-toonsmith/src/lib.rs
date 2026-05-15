//! Kludge **Toonsmith tab** — viewer over the toonsmith agent store
//! plus remote-control runner via the toonsmith desktop API.
//!
//! Layout (two panes):
//!   ┌─ Agents ──────────────┬─ Detail ────────────────────────────┐
//!   │ ▸ ip-info             │ ip-info                             │
//!   │   morning-digest 🕘   │ 2 nodes · 1 edge · no schedule      │
//!   │   pr-prep         🚫  │ ─────────────────────────────────── │
//!   │   …                   │ nodes:                              │
//!   │                       │   - ip_lookup (http.fetch)          │
//!   │                       │   - summarise (llm.call)            │
//!   │                       │ ─────────────────────────────────── │
//!   │                       │ Last run output:                    │
//!   │                       │   { "ip": "203.0.113.42", … }       │
//!   └───────────────────────┴─────────────────────────────────────┘
//!   ↑↓ select  r run  R run+pin  c copy curl  o open desktop  ? help
//!
//! Read-only against `~/.toonsmith/store.redb` — kludge never writes the
//! toonsmith store. Run requests go through the toonsmith desktop's
//! HTTP API (port 7878 by default). When the API is unreachable the
//! "run" key copies an equivalent curl command to the clipboard so the
//! user can paste it into kludge's HTTP tab or any terminal.

use std::sync::Arc;

use crossterm::event::{Event, KeyCode, KeyEventKind};
use kludge_config::ToonsmithConfig;
use kludge_tab_api::{Attachment, ChatContext, HelpSection, Tab};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use toonsmith_api_client::{ApiError, Client, RunResult};
use toonsmith_contracts::AgentRepository;
use toonsmith_schema::Graph;
use toonsmith_storage_redb::RedbAgentRepo;

/// One row in the left pane.
#[derive(Clone)]
struct AgentRow {
    name: String,
    nodes: usize,
    edges: usize,
    schedule: Option<String>,
    disabled: bool,
}

impl AgentRow {
    fn from_graph(g: &Graph) -> Self {
        Self {
            name: g.agent.clone(),
            nodes: g.nodes.len(),
            edges: g.edges.len(),
            schedule: g.config.schedule.as_ref().map(|s| s.cron.clone()),
            disabled: g.disabled,
        }
    }
}

/// Status banner shown above the detail pane.
#[derive(Clone, Default)]
struct ApiStatus {
    reachable: bool,
    last_check: Option<String>,
    last_error: Option<String>,
}

pub struct ToonsmithTab {
    config: ToonsmithConfig,
    rt: Handle,
    client: Client,

    // Loaded lazily from the redb store. None until first refresh.
    agents: Option<Vec<AgentRow>>,
    /// Open-error from redb if the store is missing or wrong-shape.
    /// We keep it on the tab so the right pane can render a helpful
    /// message instead of an empty list.
    load_error: Option<String>,

    selected: ListState,

    // Last run we kicked off, for the detail-pane status line. The
    // mutex is so the spawned tokio task can write into it; UI reads
    // a snapshot each render.
    last_run: Arc<Mutex<Option<RunStatus>>>,

    api_status: Arc<Mutex<ApiStatus>>,
    last_message: Option<String>,
}

#[derive(Clone)]
struct RunStatus {
    agent: String,
    state: RunState,
}

#[derive(Clone)]
enum RunState {
    Spawning,
    Done(RunResult),
    Failed(String),
}

impl ToonsmithTab {
    pub fn new(config: ToonsmithConfig, rt: Handle) -> Self {
        let client = Client::new(config.api_url.clone());
        let mut tab = Self {
            config,
            rt: rt.clone(),
            client: client.clone(),
            agents: None,
            load_error: None,
            selected: ListState::default(),
            last_run: Arc::new(Mutex::new(None)),
            api_status: Arc::new(Mutex::new(ApiStatus::default())),
            last_message: None,
        };
        tab.refresh_agents();
        tab.kick_health_check();
        tab
    }

    /// Read the agents list from redb. Cheap (one transaction); we call
    /// it on construction and on `R` (refresh).
    fn refresh_agents(&mut self) {
        let path = self.config.resolved_store_path();
        match RedbAgentRepo::open_at(path) {
            Ok(repo) => match repo.list() {
                Ok(graphs) => {
                    let mut rows: Vec<AgentRow> =
                        graphs.iter().map(AgentRow::from_graph).collect();
                    rows.sort_by(|a, b| {
                        // disabled agents sink to the bottom, mirroring
                        // the toonsmith desktop's sidebar split.
                        a.disabled.cmp(&b.disabled).then(a.name.cmp(&b.name))
                    });
                    if self.selected.selected().is_none() && !rows.is_empty() {
                        self.selected.select(Some(0));
                    }
                    self.agents = Some(rows);
                    self.load_error = None;
                }
                Err(e) => {
                    self.load_error = Some(format!("read redb: {e}"));
                    self.agents = Some(Vec::new());
                }
            },
            Err(e) => {
                self.load_error = Some(format!("open redb: {e}"));
                self.agents = Some(Vec::new());
            }
        }
    }

    fn kick_health_check(&self) {
        let client = self.client.clone();
        let status = self.api_status.clone();
        self.rt.spawn(async move {
            let now = chrono_now();
            let res = client.health().await;
            let mut s = status.lock().await;
            match res {
                Ok(true) => {
                    *s = ApiStatus {
                        reachable: true,
                        last_check: Some(now),
                        last_error: None,
                    };
                }
                Ok(false) => {
                    *s = ApiStatus {
                        reachable: false,
                        last_check: Some(now),
                        last_error: Some("API returned non-2xx on /health".into()),
                    };
                }
                Err(e) => {
                    *s = ApiStatus {
                        reachable: false,
                        last_check: Some(now),
                        last_error: Some(api_err_summary(&e)),
                    };
                }
            }
        });
    }

    fn current_row(&self) -> Option<&AgentRow> {
        let i = self.selected.selected()?;
        self.agents.as_ref()?.get(i)
    }

    fn move_selection(&mut self, delta: i32) {
        let len = self.agents.as_ref().map(|v| v.len()).unwrap_or(0);
        if len == 0 {
            return;
        }
        let cur = self.selected.selected().unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(len as i32) as usize;
        self.selected.select(Some(next));
    }

    fn run_selected(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            self.last_message = Some("no agent selected".into());
            return;
        };
        let client = self.client.clone();
        let last_run = self.last_run.clone();
        let agent = row.name.clone();
        // Optimistic banner: shows immediately as "spawning…".
        self.rt.spawn({
            let last_run = last_run.clone();
            let agent = agent.clone();
            async move {
                *last_run.lock().await = Some(RunStatus {
                    agent: agent.clone(),
                    state: RunState::Spawning,
                });
            }
        });
        self.rt.spawn(async move {
            let res = client.run(&agent, Value::Null).await;
            let next = match res {
                Ok(r) => RunStatus {
                    agent: agent.clone(),
                    state: RunState::Done(r),
                },
                Err(e) => RunStatus {
                    agent: agent.clone(),
                    state: RunState::Failed(api_err_summary(&e)),
                },
            };
            *last_run.lock().await = Some(next);
        });
        self.last_message = Some(format!("→ POST /agents/{}/run", row.name));
    }

    fn copy_curl(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            self.last_message = Some("no agent selected".into());
            return;
        };
        let curl = self.client.run_curl(&row.name, None);
        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(curl.clone())) {
            Ok(()) => self.last_message = Some(format!("copied: {curl}")),
            Err(e) => self.last_message = Some(format!("clipboard: {e}")),
        }
    }
}

impl Tab for ToonsmithTab {
    fn name(&self) -> &str {
        "Toonsmith"
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(36), Constraint::Min(40)])
            .split(area);

        // ── Left pane: agents ─────────────────────────────────────────
        let items: Vec<ListItem> = match &self.agents {
            Some(rows) if !rows.is_empty() => rows
                .iter()
                .map(|r| {
                    let mut spans: Vec<Span> = vec![Span::raw(r.name.clone())];
                    if r.schedule.is_some() {
                        spans.push(Span::raw(" "));
                        spans.push(Span::styled("🕘", Style::default().fg(Color::Yellow)));
                    }
                    if r.disabled {
                        spans.push(Span::raw(" "));
                        spans.push(Span::styled(
                            "🚫",
                            Style::default()
                                .fg(Color::DarkGray)
                                .add_modifier(Modifier::DIM),
                        ));
                    }
                    let style = if r.disabled {
                        Style::default()
                            .fg(Color::DarkGray)
                            .add_modifier(Modifier::ITALIC)
                    } else {
                        Style::default()
                    };
                    ListItem::new(Line::from(spans)).style(style)
                })
                .collect(),
            _ => vec![ListItem::new(Line::from(Span::styled(
                "(no agents — is toonsmith installed?)",
                Style::default().fg(Color::DarkGray),
            )))],
        };
        let left = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(" agents "))
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            );
        frame.render_stateful_widget(left, chunks[0], &mut self.selected);

        // ── Right pane: detail + status ──────────────────────────────
        let detail_lines = self.detail_lines();
        let detail = Paragraph::new(detail_lines)
            .block(Block::default().borders(Borders::ALL).title(" detail "))
            .wrap(Wrap { trim: false });
        frame.render_widget(detail, chunks[1]);
    }

    fn handle_event(&mut self, event: &Event) {
        let Event::Key(k) = event else { return };
        if k.kind != KeyEventKind::Press {
            return;
        }
        // We don't capture input — the shell's `1`..`9` and tab cycle
        // still work. We only react to a small set of unmodified keys.
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Char('r') => self.run_selected(),
            KeyCode::Char('R') => {
                self.refresh_agents();
                self.kick_health_check();
                self.last_message = Some("refreshed from store".into());
            }
            KeyCode::Char('c') => self.copy_curl(),
            KeyCode::Char('o') => {
                // No deep-link scheme yet on the toonsmith desktop side;
                // open the API root, which proves the API is up.
                let url = self.client.base_url().to_string();
                let _ =
                    arboard::Clipboard::new().and_then(|mut cb| cb.set_text(url.clone()));
                self.last_message = Some(format!("API base copied: {url}"));
            }
            _ => {}
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓", "select"),
            ("r", "run"),
            ("R", "refresh"),
            ("c", "copy curl"),
            ("o", "copy API url"),
        ]
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![HelpSection {
            title: "Toonsmith",
            bindings: vec![
                ("↑/k", "select previous agent"),
                ("↓/j", "select next agent"),
                ("r", "POST /agents/<name>/run via the toonsmith API"),
                ("R", "reload agents from ~/.toonsmith/store.redb + recheck API"),
                ("c", "copy the equivalent curl command for the selected agent"),
                ("o", "copy the toonsmith API base URL"),
            ],
        }]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        let row = self.current_row()?;
        let summary = format!(
            "Toonsmith agent '{}' — {} nodes, {} edges{}{}",
            row.name,
            row.nodes,
            row.edges,
            row.schedule
                .as_ref()
                .map(|c| format!(", cron `{c}`"))
                .unwrap_or_default(),
            if row.disabled { " (disabled)" } else { "" },
        );
        Some(ChatContext {
            kind: "toonsmith.agent",
            summary,
            attachments: vec![Attachment::Text {
                label: format!("toonsmith:{}", row.name),
                body: format!(
                    "Run with: {}",
                    self.client.run_curl(&row.name, None)
                ),
            }],
        })
    }
}

impl ToonsmithTab {
    fn detail_lines(&self) -> Vec<Line<'static>> {
        let mut out: Vec<Line<'static>> = Vec::new();

        // API status line
        if let Ok(status) = self.api_status.try_lock() {
            let badge = if status.reachable {
                Span::styled("● API reachable", Style::default().fg(Color::Green))
            } else {
                Span::styled("○ API unreachable", Style::default().fg(Color::Red))
            };
            let mut spans = vec![badge, Span::raw("  "), Span::raw(self.client.base_url().to_string())];
            if let Some(when) = status.last_check.clone() {
                spans.push(Span::styled(
                    format!(" ({})", when),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            out.push(Line::from(spans));
            if let Some(err) = status.last_error.clone() {
                out.push(Line::from(Span::styled(
                    format!("  {err}"),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
        out.push(Line::from(""));

        // Storage status / load error
        if let Some(err) = &self.load_error {
            out.push(Line::from(Span::styled(
                format!("⚠ {err}", err = err.clone()),
                Style::default().fg(Color::Yellow),
            )));
            out.push(Line::from(Span::raw(format!(
                "    store_path = {}",
                self.config.resolved_store_path().display()
            ))));
            out.push(Line::from(""));
        }

        // Selected-agent body
        match self.current_row() {
            Some(row) => {
                let mut header = vec![Span::styled(
                    row.name.clone(),
                    Style::default().add_modifier(Modifier::BOLD),
                )];
                if row.disabled {
                    header.push(Span::raw("  "));
                    header.push(Span::styled("disabled", Style::default().fg(Color::DarkGray)));
                }
                out.push(Line::from(header));
                let mut sub = format!(
                    "{} nodes · {} edges",
                    row.nodes, row.edges
                );
                if let Some(c) = &row.schedule {
                    sub.push_str(&format!(" · cron `{c}`"));
                }
                out.push(Line::from(Span::styled(
                    sub,
                    Style::default().fg(Color::DarkGray),
                )));
                out.push(Line::from(""));

                // Re-load full graph for nodes section. Cheap — we just
                // queried `list` already, but we don't keep the graph
                // bodies on the row to keep memory tight.
                if let Some(g) = self.lookup_graph(&row.name) {
                    out.push(Line::from(Span::styled(
                        "nodes:",
                        Style::default().add_modifier(Modifier::BOLD),
                    )));
                    for n in &g.nodes {
                        out.push(Line::from(format!(
                            "  · {}  ({})",
                            n.id,
                            n.kind.as_str()
                        )));
                    }
                }
            }
            None => out.push(Line::from(Span::styled(
                "(no agent selected — install toonsmith and run it once to seed the store)",
                Style::default().fg(Color::DarkGray),
            ))),
        }

        // Last-run banner
        if let Ok(last) = self.last_run.try_lock() {
            if let Some(rs) = &*last {
                out.push(Line::from(""));
                out.push(Line::from(Span::styled(
                    "last run",
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                let style = match &rs.state {
                    RunState::Spawning => Style::default().fg(Color::Yellow),
                    RunState::Done(_) => Style::default().fg(Color::Green),
                    RunState::Failed(_) => Style::default().fg(Color::Red),
                };
                let text = match &rs.state {
                    RunState::Spawning => format!("  {} — running…", rs.agent),
                    RunState::Done(r) => format!(
                        "  {} — {} ({})",
                        rs.agent, r.status, r.run_id
                    ),
                    RunState::Failed(e) => format!("  {} — failed: {e}", rs.agent),
                };
                out.push(Line::from(Span::styled(text, style)));
                if let RunState::Done(r) = &rs.state {
                    if let Some(out_val) = &r.output {
                        let pretty = serde_json::to_string_pretty(out_val)
                            .unwrap_or_else(|_| out_val.to_string());
                        for ln in pretty.lines().take(20) {
                            out.push(Line::from(format!("    {ln}")));
                        }
                    } else if let Some(err) = &r.error {
                        for ln in err.lines().take(10) {
                            out.push(Line::from(format!("    {ln}")));
                        }
                    }
                }
            }
        }

        if let Some(msg) = &self.last_message {
            out.push(Line::from(""));
            out.push(Line::from(Span::styled(
                msg.clone(),
                Style::default().fg(Color::DarkGray),
            )));
        }

        out
    }

    /// Re-open the redb store for a single read of one agent. The list
    /// already gave us the row metadata; this is for the node breakdown
    /// in the detail pane. Cheap on warm cache, never blocks the UI for
    /// long since the caller is `render` — we accept a small per-frame
    /// cost in exchange for not duplicating graph bodies in memory.
    fn lookup_graph(&self, name: &str) -> Option<Graph> {
        let path = self.config.resolved_store_path();
        let repo = RedbAgentRepo::open_at(path).ok()?;
        repo.list().ok()?.into_iter().find(|g| g.agent == name)
    }
}

fn api_err_summary(e: &ApiError) -> String {
    match e {
        ApiError::Unreachable { details, .. } => {
            // First sentence is enough for the badge.
            details.split('.').next().unwrap_or(details).to_string()
        }
        ApiError::Http { status, body } => format!("HTTP {status}: {}", body.trim()),
        ApiError::Decode(s) => format!("decode: {s}"),
    }
}

fn chrono_now() -> String {
    // Avoid pulling chrono just for a timestamp in the status line.
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02} UTC")
}
