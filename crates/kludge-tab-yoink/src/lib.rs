//! Kludge **Yoink tab** — read-only viewer for a yoink password vault.
//!
//! Layout:
//!   ┌─ Yoink ────────────────────────────────────────────────────────┐
//!   │ search [/ to edit]                                             │
//!   │ ── Login (3) ─────────────────────────────────────────────────│
//!   │ › github                  vikram                              │
//!   │   reddit                  vgupta                              │
//!   │ ── Credit Card (1) ───────────────────────────────────────────│
//!   │   amex personal                                               │
//!   └────────────────────────────────────────────────────────────────┘
//!   /  search  Enter view  y copy password  r reload  l lock         (hint bar)
//!
//! **Read-only by design.** Edits live in the yoink desktop binary —
//! launch that, save, and `r` here picks up the changes. This mirrors
//! the yoink-mobile design (edits on one device, browse + copy on
//! everything else).
//!
//! The tab consumes `yoink-core` directly (the pure library crate from
//! the yoink workspace). All crypto, AEAD, and schema-evolution logic
//! is shared. Only the UI is kludge-specific.
//!
//! Tab is gated by:
//!  - Cargo feature `tab-yoink` on `kludge-core` — compile in / out.
//!  - Config `[yoink] enabled = …` in `~/.kludge/config.toml` — show /
//!    hide at runtime without rebuilding.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEventKind};
use kludge_config::YoinkConfig;
use kludge_tab_api::{Attachment, ChatContext, HelpSection, Tab};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use uuid::Uuid;
use yoink_core::{
    Result as VaultResult,
    model::{Category, Entry, Vault},
    storage::VaultReader,
    vault as vault_io,
};

const NOTICE_TTL: Duration = Duration::from_secs(4);

pub struct YoinkTab {
    config: YoinkConfig,
    state: TabState,
    /// Status line at the bottom of the body. Auto-clears after
    /// `NOTICE_TTL`. Used for "copied <field>" toasts + load errors.
    notice: Option<(String, Instant)>,
}

enum TabState {
    /// Config points at a path that doesn't exist (or we can't decide
    /// whether it does). User can press `r` to retry after they've
    /// resolved it on the yoink side.
    NoVault { path: PathBuf, error: String },
    /// Vault file present; we're prompting for the master password.
    Locked {
        password: String,
        error: Option<String>,
        attempts: u32,
    },
    /// Unlocked, browsing the entry list.
    Browsing {
        /// Held so `r` (reload) can re-decrypt without re-prompting.
        /// Clearing the password requires transitioning to `Locked`
        /// (via `l`) — drops the password + vault from memory.
        password: String,
        vault: Vault,
        query: String,
        mode: BrowseMode,
        selected_entry: usize,
    },
    /// Unlocked, looking at one entry's fields.
    Viewing {
        password: String,
        vault: Vault,
        entry_id: Uuid,
        reveal_password: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BrowseMode {
    Normal,
    Search,
}

impl YoinkTab {
    pub fn new(config: YoinkConfig) -> Self {
        let path = config.resolved_vault_path();
        let state = if path.exists() {
            TabState::Locked {
                password: String::new(),
                error: None,
                attempts: 0,
            }
        } else {
            TabState::NoVault {
                path: path.clone(),
                error: format!(
                    "no vault at {}. Run `yoink init` (or fix [yoink] vault_path).",
                    path.display()
                ),
            }
        };
        Self { config, state, notice: None }
    }

    fn set_notice<S: Into<String>>(&mut self, s: S) {
        self.notice = Some((s.into(), Instant::now()));
    }

    fn poll_notice(&mut self) -> Option<&str> {
        if let Some((_, when)) = &self.notice {
            if when.elapsed() > NOTICE_TTL {
                self.notice = None;
            }
        }
        self.notice.as_ref().map(|(s, _)| s.as_str())
    }

    fn current_path(&self) -> PathBuf {
        self.config.resolved_vault_path()
    }

    fn try_unlock(&mut self, password: &str) {
        let path = self.current_path();
        let reader = PathReader { path: path.clone() };
        match vault_io::load(&reader, password.as_bytes()) {
            Ok(vault) => {
                self.state = TabState::Browsing {
                    password: password.to_string(),
                    vault,
                    query: String::new(),
                    mode: BrowseMode::Normal,
                    selected_entry: 0,
                };
                self.notice = None;
            }
            Err(e) => {
                if let TabState::Locked { error, attempts, .. } = &mut self.state {
                    *error = Some(e.to_string());
                    *attempts += 1;
                }
            }
        }
    }

    fn reload(&mut self) {
        // Snapshot the password from the current state so we can re-decrypt
        // without bouncing the user through the unlock screen.
        let pw = match &self.state {
            TabState::Browsing { password, .. } | TabState::Viewing { password, .. } => {
                password.clone()
            }
            _ => return,
        };
        let path = self.current_path();
        let reader = PathReader { path: path.clone() };
        match vault_io::load(&reader, pw.as_bytes()) {
            Ok(vault) => {
                // Preserve viewing/browsing intent across the reload.
                self.state = match std::mem::replace(
                    &mut self.state,
                    TabState::Locked {
                        password: String::new(),
                        error: None,
                        attempts: 0,
                    },
                ) {
                    TabState::Browsing {
                        query,
                        mode,
                        selected_entry,
                        ..
                    } => TabState::Browsing {
                        password: pw,
                        vault,
                        query,
                        mode,
                        selected_entry,
                    },
                    TabState::Viewing {
                        entry_id,
                        reveal_password,
                        ..
                    } => TabState::Viewing {
                        password: pw,
                        vault,
                        entry_id,
                        reveal_password,
                    },
                    other => other,
                };
                self.set_notice("vault reloaded");
            }
            Err(e) => self.set_notice(format!("reload failed: {e}")),
        }
    }

    fn lock(&mut self) {
        self.state = TabState::Locked {
            password: String::new(),
            error: None,
            attempts: 0,
        };
        self.notice = None;
    }

    fn retry_from_no_vault(&mut self) {
        let path = self.current_path();
        if path.exists() {
            self.state = TabState::Locked {
                password: String::new(),
                error: None,
                attempts: 0,
            };
            self.notice = None;
        } else {
            self.set_notice(format!("still no vault at {}", path.display()));
        }
    }

    fn copy(&mut self, label: &str, value: &str) {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(value.to_string());
            self.set_notice(format!("copied {label}"));
        } else {
            self.set_notice("clipboard unavailable");
        }
    }
}

impl Tab for YoinkTab {
    fn name(&self) -> &str {
        "Yoink"
    }

    fn captures_input(&self) -> bool {
        // Password entry and search both need to consume printable chars
        // (including digits, which would otherwise switch tabs).
        matches!(
            &self.state,
            TabState::Locked { .. } | TabState::Browsing { mode: BrowseMode::Search, .. }
        )
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let notice = self.poll_notice().map(str::to_string);
        let body = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(area);

        match &self.state {
            TabState::NoVault { path, error } => render_no_vault(frame, body[0], path, error),
            TabState::Locked { password, error, attempts } => {
                render_locked(frame, body[0], &self.config, password, error.as_deref(), *attempts)
            }
            TabState::Browsing {
                vault,
                query,
                mode,
                selected_entry,
                ..
            } => render_browsing(frame, body[0], vault, query, *mode, *selected_entry),
            TabState::Viewing {
                vault,
                entry_id,
                reveal_password,
                ..
            } => render_viewing(frame, body[0], vault, *entry_id, *reveal_password),
        }

        let status = notice.unwrap_or_default();
        let status_line = Paragraph::new(Span::styled(
            status,
            Style::default().fg(Color::DarkGray),
        ));
        frame.render_widget(status_line, body[1]);
    }

    fn handle_event(&mut self, event: &Event) {
        let Event::Key(k) = event else { return };
        if k.kind != KeyEventKind::Press {
            return;
        }
        match &mut self.state {
            TabState::NoVault { .. } => {
                if matches!(k.code, KeyCode::Char('r')) {
                    self.retry_from_no_vault();
                }
            }
            TabState::Locked { password, error, .. } => match k.code {
                KeyCode::Enter => {
                    let pw = password.clone();
                    self.try_unlock(&pw);
                }
                KeyCode::Backspace => {
                    password.pop();
                    *error = None;
                }
                KeyCode::Esc => {
                    password.clear();
                    *error = None;
                }
                KeyCode::Char(c) => {
                    password.push(c);
                    *error = None;
                }
                _ => {}
            },
            TabState::Browsing {
                vault,
                query,
                mode,
                selected_entry,
                ..
            } => match (*mode, k.code) {
                (BrowseMode::Search, KeyCode::Esc | KeyCode::Enter) => {
                    *mode = BrowseMode::Normal;
                }
                (BrowseMode::Search, KeyCode::Backspace) => {
                    query.pop();
                    *selected_entry = 0;
                }
                (BrowseMode::Search, KeyCode::Char(c)) => {
                    query.push(c);
                    *selected_entry = 0;
                }
                (BrowseMode::Normal, KeyCode::Char('/')) => *mode = BrowseMode::Search,
                (BrowseMode::Normal, KeyCode::Down | KeyCode::Char('j')) => {
                    let visible = visible_entries(vault, query);
                    if !visible.is_empty() && *selected_entry + 1 < visible.len() {
                        *selected_entry += 1;
                    }
                }
                (BrowseMode::Normal, KeyCode::Up | KeyCode::Char('k')) => {
                    *selected_entry = selected_entry.saturating_sub(1);
                }
                (BrowseMode::Normal, KeyCode::Enter) => {
                    let visible = visible_entries(vault, query);
                    if let Some(e) = visible.get(*selected_entry) {
                        let entry_id = e.id;
                        let password = match &self.state {
                            TabState::Browsing { password, .. } => password.clone(),
                            _ => unreachable!(),
                        };
                        let vault = match std::mem::replace(
                            &mut self.state,
                            TabState::Locked {
                                password: String::new(),
                                error: None,
                                attempts: 0,
                            },
                        ) {
                            TabState::Browsing { vault, .. } => vault,
                            _ => unreachable!(),
                        };
                        self.state = TabState::Viewing {
                            password,
                            vault,
                            entry_id,
                            reveal_password: false,
                        };
                    }
                }
                (BrowseMode::Normal, KeyCode::Char('y') | KeyCode::Char('p')) => {
                    let visible = visible_entries(vault, query);
                    if let Some(e) = visible.get(*selected_entry) {
                        let pw = e.password.clone();
                        let title = e.title.clone();
                        self.copy(&format!("password for {title}"), &pw);
                    }
                }
                (BrowseMode::Normal, KeyCode::Char('r')) => self.reload(),
                (BrowseMode::Normal, KeyCode::Char('l')) => self.lock(),
                _ => {}
            },
            TabState::Viewing {
                vault,
                entry_id,
                reveal_password,
                ..
            } => {
                let entry = vault.entries.iter().find(|e| e.id == *entry_id).cloned();
                let Some(entry) = entry else {
                    self.lock();
                    return;
                };
                match k.code {
                    KeyCode::Esc => {
                        // Back to browsing — keep the password, vault, selection.
                        let password = match &self.state {
                            TabState::Viewing { password, .. } => password.clone(),
                            _ => unreachable!(),
                        };
                        let vault = match std::mem::replace(
                            &mut self.state,
                            TabState::Locked {
                                password: String::new(),
                                error: None,
                                attempts: 0,
                            },
                        ) {
                            TabState::Viewing { vault, .. } => vault,
                            _ => unreachable!(),
                        };
                        self.state = TabState::Browsing {
                            password,
                            vault,
                            query: String::new(),
                            mode: BrowseMode::Normal,
                            selected_entry: 0,
                        };
                    }
                    KeyCode::Char('r') => *reveal_password = !*reveal_password,
                    KeyCode::Char('y') | KeyCode::Char('p') => {
                        let pw = entry.password.clone();
                        let title = entry.title.clone();
                        self.copy(&format!("password for {title}"), &pw);
                    }
                    KeyCode::Char('u') => {
                        if let Some(u) = entry.username.as_ref() {
                            self.copy("username", u);
                        }
                    }
                    KeyCode::Char('w') => {
                        if let Some(u) = entry.url.as_ref() {
                            self.copy("url", u);
                        }
                    }
                    KeyCode::Char('R') => self.reload(),
                    KeyCode::Char('l') => self.lock(),
                    _ => {}
                }
            }
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match &self.state {
            TabState::NoVault { .. } => vec![("r", "retry")],
            TabState::Locked { .. } => vec![
                ("type", "master password"),
                ("Enter", "unlock"),
                ("Esc", "clear"),
            ],
            TabState::Browsing { mode: BrowseMode::Search, .. } => {
                vec![("type", "filter"), ("Esc", "exit search")]
            }
            TabState::Browsing { .. } => vec![
                ("↑↓", "move"),
                ("/", "search"),
                ("Enter", "view"),
                ("y", "copy pw"),
                ("r", "reload"),
                ("l", "lock"),
            ],
            TabState::Viewing { .. } => vec![
                ("y", "copy pw"),
                ("u", "copy user"),
                ("w", "copy url"),
                ("r", "reveal"),
                ("Esc", "back"),
                ("l", "lock"),
            ],
        }
    }

    fn help_sections(&self) -> Vec<HelpSection> {
        vec![HelpSection {
            title: "Yoink",
            bindings: vec![
                ("type / Enter", "master password unlock"),
                ("↑/k", "previous entry"),
                ("↓/j", "next entry"),
                ("/", "search (title / user / url / tag)"),
                ("Enter", "open entry detail"),
                ("y / p", "copy password (clipboard)"),
                ("u", "copy username (detail view)"),
                ("w", "copy url (detail view)"),
                ("r", "browsing: reload from disk · detail: reveal/hide password"),
                ("R", "(detail) reload from disk"),
                ("l", "lock vault (drops password + decrypted state)"),
                ("Esc", "back to list / clear password input / exit search"),
            ],
        }]
    }

    fn chat_context(&self) -> Option<ChatContext> {
        match &self.state {
            TabState::Browsing { vault, .. } => Some(ChatContext {
                kind: "yoink.list",
                summary: format!("yoink vault — {} entries", vault.entries.len()),
                attachments: vec![Attachment::Text {
                    label: "yoink".into(),
                    body: "Read-only viewer over the local yoink vault.".into(),
                }],
            }),
            TabState::Viewing { vault, entry_id, .. } => {
                let e = vault.entries.iter().find(|e| e.id == *entry_id)?;
                let summary = format!(
                    "yoink entry '{}' ({}{})",
                    e.title,
                    e.category.label(),
                    e.username.as_deref().map(|u| format!(" — {u}")).unwrap_or_default()
                );
                Some(ChatContext {
                    kind: "yoink.entry",
                    summary,
                    attachments: vec![Attachment::Text {
                        label: format!("yoink:{}", e.title),
                        // Never include the password in chat context.
                        body: format!(
                            "Entry '{}' in category '{}'. Username: {}. URL: {}.",
                            e.title,
                            e.category.label(),
                            e.username.as_deref().unwrap_or("—"),
                            e.url.as_deref().unwrap_or("—"),
                        ),
                    }],
                })
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------
// Storage shim: pure filesystem path → yoink_core::VaultReader.
// ---------------------------------------------------------------------

struct PathReader {
    path: PathBuf,
}

impl VaultReader for PathReader {
    fn exists(&self) -> bool {
        self.path.exists()
    }
    fn load_bytes(&self) -> VaultResult<Vec<u8>> {
        Ok(std::fs::read(&self.path)?)
    }
}

// ---------------------------------------------------------------------
// Filtering + grouping helpers (mirror the desktop TUI).
// ---------------------------------------------------------------------

fn visible_entries<'a>(vault: &'a Vault, query: &str) -> Vec<&'a Entry> {
    let mut v: Vec<&Entry> = if query.is_empty() {
        vault.entries.iter().collect()
    } else {
        vault.find(query)
    };
    v.sort_by(|a, b| {
        category_order(&a.category)
            .cmp(&category_order(&b.category))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    v
}

fn category_order(c: &Category) -> (u8, String) {
    match c {
        Category::Login => (0, String::new()),
        Category::CreditCard => (1, String::new()),
        Category::SecureNote => (2, String::new()),
        Category::Custom(n) => (3, n.to_lowercase()),
    }
}

// ---------------------------------------------------------------------
// Render functions per state.
// ---------------------------------------------------------------------

fn render_no_vault(frame: &mut Frame, area: Rect, path: &PathBuf, error: &str) {
    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  yoink vault not found",
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::raw(format!("  expected at: {}", path.display()))),
        Line::from(""),
        Line::from(Span::styled(
            format!("  {error}"),
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "  Fix: run `yoink init` to create one, or update [yoink] vault_path in",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "  ~/.kludge/config.toml. Then press `r` to retry.",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    let p = Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" yoink "));
    frame.render_widget(p, area);
}

fn render_locked(
    frame: &mut Frame,
    area: Rect,
    config: &YoinkConfig,
    password: &str,
    error: Option<&str>,
    attempts: u32,
) {
    let mask: String = "•".repeat(password.chars().count());
    let mut lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Unlock yoink vault",
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            format!("  vault: {}", config.resolved_vault_path().display()),
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
        Line::from(Span::raw(format!("  master password: {mask}"))),
    ];
    if let Some(err) = error {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("  {err}"),
            Style::default().fg(Color::Red),
        )));
    }
    if attempts > 0 && error.is_none() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("  attempt #{attempts}"),
            Style::default().fg(Color::DarkGray),
        )));
    }
    let p = Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" yoink "));
    frame.render_widget(p, area);
}

fn render_browsing(
    frame: &mut Frame,
    area: Rect,
    vault: &Vault,
    query: &str,
    mode: BrowseMode,
    selected_entry: usize,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(1)])
        .split(area);

    let (search_title, search_border) = match mode {
        BrowseMode::Search => (" search (Esc to exit) ", Color::Magenta),
        BrowseMode::Normal => (" search [press / to edit] ", Color::DarkGray),
    };
    let search = Paragraph::new(query).block(
        Block::default()
            .borders(Borders::ALL)
            .title(search_title)
            .border_style(Style::default().fg(search_border)),
    );
    frame.render_widget(search, chunks[0]);

    let visible = visible_entries(vault, query);
    let (rows, positions) = build_rows(&visible);
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| match r {
            Row::Header(label, count) => ListItem::new(Line::from(vec![
                Span::styled(
                    format!("── {label} "),
                    Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("({count}) "),
                    Style::default().fg(Color::DarkGray),
                ),
            ])),
            Row::Entry(e) => {
                let user = e.username.as_deref().unwrap_or("");
                ListItem::new(Line::from(vec![
                    Span::raw("  "),
                    Span::raw(format!("{:<30} ", e.title)),
                    Span::styled(user.to_string(), Style::default().fg(Color::DarkGray)),
                ]))
            }
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" entries ({}) ", visible.len())),
        )
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .highlight_symbol("› ");

    let mut ls = ListState::default();
    if let Some(idx) = positions.get(selected_entry) {
        ls.select(Some(*idx));
    }
    frame.render_stateful_widget(list, chunks[1], &mut ls);
}

enum Row<'a> {
    Header(String, usize),
    Entry(&'a Entry),
}

fn build_rows<'a>(entries: &[&'a Entry]) -> (Vec<Row<'a>>, Vec<usize>) {
    let mut rows: Vec<Row<'a>> = Vec::new();
    let mut positions: Vec<usize> = Vec::with_capacity(entries.len());
    let mut current_label: Option<String> = None;
    let mut group_count: usize = 0;
    let mut header_idx: Option<usize> = None;

    for e in entries {
        let label = e.category.label().to_string();
        if Some(&label) != current_label.as_ref() {
            if let (Some(idx), Some(prev)) = (header_idx, current_label.as_ref()) {
                rows[idx] = Row::Header(prev.clone(), group_count);
            }
            header_idx = Some(rows.len());
            rows.push(Row::Header(label.clone(), 0));
            current_label = Some(label);
            group_count = 0;
        }
        group_count += 1;
        positions.push(rows.len());
        rows.push(Row::Entry(*e));
    }
    if let (Some(idx), Some(prev)) = (header_idx, current_label.as_ref()) {
        rows[idx] = Row::Header(prev.clone(), group_count);
    }
    (rows, positions)
}

fn render_viewing(
    frame: &mut Frame,
    area: Rect,
    vault: &Vault,
    entry_id: Uuid,
    reveal_password: bool,
) {
    let Some(entry) = vault.entries.iter().find(|e| e.id == entry_id) else {
        let p = Paragraph::new(Span::styled(
            "  entry not found",
            Style::default().fg(Color::Red),
        ))
        .block(Block::default().borders(Borders::ALL).title(" yoink "));
        frame.render_widget(p, area);
        return;
    };

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            format!(" {} ", entry.category.label()),
            Style::default().bg(Color::Magenta).fg(Color::Black).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            entry.title.clone(),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(""));

    let pw_display = if reveal_password {
        entry.password.clone()
    } else {
        "•".repeat(entry.password.chars().count().min(40))
    };

    lines.push(field_line("password", &pw_display, true));
    if let Some(u) = entry.username.as_ref() {
        lines.push(field_line("username", u, false));
    }
    if let Some(u) = entry.url.as_ref() {
        lines.push(field_line("url", u, false));
    }
    if let Some(card) = entry.card.as_ref() {
        if let Some(h) = card.holder.as_ref() {
            lines.push(field_line("cardholder", h, false));
        }
        if let Some(n) = card.number.as_ref() {
            let mask = if reveal_password { n.clone() } else { mask_card(n) };
            lines.push(field_line("number", &mask, true));
        }
        if let Some(x) = card.expiry.as_ref() {
            lines.push(field_line("expiry", x, false));
        }
        if let Some(c) = card.cvv.as_ref() {
            let mask = if reveal_password { c.clone() } else { "•••".into() };
            lines.push(field_line("cvv", &mask, true));
        }
    }
    if let Some(n) = entry.notes.as_ref() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  notes:",
            Style::default().fg(Color::DarkGray),
        )));
        for chunk in n.split('\n') {
            lines.push(Line::from(format!("    {chunk}")));
        }
    }
    if !entry.tags.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("  tags: ", Style::default().fg(Color::DarkGray)),
            Span::raw(entry.tags.join(", ")),
        ]));
    }

    let p = Paragraph::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" yoink — entry ")
            .title_alignment(Alignment::Left),
    );
    frame.render_widget(p, area);
}

fn field_line(label: &str, value: &str, secret: bool) -> Line<'static> {
    let value_style = if secret {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::White)
    };
    Line::from(vec![
        Span::styled(
            format!("  {label:<11} "),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(value.to_string(), value_style),
    ])
}

fn mask_card(n: &str) -> String {
    let digits = n.chars().filter(|c| c.is_ascii_digit()).count();
    match digits {
        0 => String::new(),
        15 => "••• •••••• •••••".into(),
        16 => "•••• •••• •••• ••••".into(),
        other => "•".repeat(other),
    }
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use yoink_core::model::Vault;
    use yoink_core::storage::MemoryStorage;

    fn make_config() -> YoinkConfig {
        YoinkConfig {
            enabled: true,
            vault_path: "/tmp/does-not-exist-yoink-test".into(),
            clipboard_clear_secs: 15,
        }
    }

    #[test]
    fn starts_in_no_vault_when_path_missing() {
        let tab = YoinkTab::new(make_config());
        assert!(matches!(tab.state, TabState::NoVault { .. }));
    }

    #[test]
    fn unlock_succeeds_with_correct_password() {
        // Build a vault in memory + encrypt + write to a tempfile.
        let v = Vault::new();
        let store = MemoryStorage::new();
        vault_io::save(&store, &v, b"hunter2").unwrap();
        let blob = store.take().unwrap();

        let dir = std::env::temp_dir().join(format!(
            "yoink-tab-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.yoink");
        std::fs::write(&path, &blob).unwrap();

        let cfg = YoinkConfig {
            enabled: true,
            vault_path: path.display().to_string(),
            clipboard_clear_secs: 15,
        };
        let mut tab = YoinkTab::new(cfg);
        assert!(matches!(tab.state, TabState::Locked { .. }));

        tab.try_unlock("hunter2");
        assert!(matches!(tab.state, TabState::Browsing { .. }));

        // wrong password keeps us locked + populates error
        tab.lock();
        tab.try_unlock("nope");
        match &tab.state {
            TabState::Locked { error, attempts, .. } => {
                assert!(error.is_some());
                assert_eq!(*attempts, 1);
            }
            other => panic!("expected Locked after bad pw, got {:?}", std::mem::discriminant(other)),
        }

        std::fs::remove_dir_all(&dir).ok();
    }
}
