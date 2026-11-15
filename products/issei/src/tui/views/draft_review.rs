//! After a scan: the detected apps with enable toggles and the notes.
//! Enter stores the project and seeds its envs; Esc discards.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Padding, Paragraph, Wrap},
};

use crate::{
    detect::Draft,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        overlay,
        theme::Theme,
        workspace::Shared,
    },
};

pub struct DraftReview {
    draft: Draft,
    cursor: usize,
    ws: Shared,
    tx: UiSender<Msg>,
}

impl DraftReview {
    pub fn new(draft: Draft, ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            draft,
            cursor: 0,
            ws,
            tx,
        }
    }

    fn accept(&mut self) -> KeyOutcome<Msg> {
        let draft = std::mem::take(&mut self.draft);
        let mut ws = self.ws.borrow_mut();
        match crate::onboard::onboard(&ws.db, draft) {
            Ok((project, report)) => {
                let mut msg = format!(
                    "stored `{}`: {} app(s), {} env value(s) seeded",
                    report.slug, report.apps, report.env_rows
                );
                if !report.imported.is_empty() {
                    msg.push_str(&format!(
                        "; .env imported as local for {}",
                        report.imported.join(", ")
                    ));
                }
                for n in &report.notes {
                    tracing::info!("{}: {n}", report.slug);
                }
                ws.notice(msg);
                if ws.reload().is_ok()
                    && let Some(i) = ws.projects.iter().position(|p| p.slug == project.slug)
                {
                    ws.select_project(i);
                }
                drop(ws);
                self.tx.app(Msg::Reload);
                KeyOutcome::Goto(super::APPS)
            }
            Err(e) => {
                ws.error(e.to_string());
                KeyOutcome::Close
            }
        }
    }
}

impl View<Msg> for DraftReview {
    fn title(&self) -> &str {
        "review"
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Space", "enable/disable"),
            ("v", "service/task"),
            ("Enter", "store project"),
            ("Esc", "discard"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width * 9 / 10).clamp(40.min(area.width), 120);
        let h = (self.draft.apps.len() as u16 + self.draft.notes.len().min(6) as u16 + 6)
            .min(area.height);
        let rect = overlay::centered(area, w, h);
        overlay::clear(f, rect, theme);
        let block = Block::bordered()
            .title(Span::styled(
                format!(
                    " onboard {} ({}) ",
                    self.draft.name,
                    self.draft.root.display()
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let notes_h = self.draft.notes.len().min(6) as u16;
        let [list_area, notes_area] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(notes_h + u16::from(notes_h > 0)),
        ])
        .areas(inner);
        let items: Vec<ListItem> = self
            .draft
            .apps
            .iter()
            .map(|a| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        if a.enabled { "[x] " } else { "[ ] " },
                        Style::default().fg(if a.enabled { theme.ok } else { theme.muted }),
                    ),
                    Span::styled(
                        format!("{:<18}", a.app_id),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:<8}", a.kind.to_string()),
                        Style::default().fg(theme.muted),
                    ),
                    Span::styled(
                        format!("{:<8}", a.role.to_string()),
                        Style::default().fg(theme.muted),
                    ),
                    Span::raw(format!("{:<20} ", a.dir.display())),
                    Span::styled(
                        match (&a.port_key, a.default_port) {
                            (Some(k), Some(p)) => format!("{k}={p}  "),
                            (Some(k), None) => format!("{k}  "),
                            _ => String::new(),
                        },
                        Style::default().fg(theme.muted),
                    ),
                    Span::raw(a.run.join(" ")),
                ]))
            })
            .collect();
        let mut state = ListState::default().with_selected(Some(self.cursor));
        f.render_stateful_widget(
            List::new(items).highlight_style(Style::default().bg(theme.selection)),
            list_area,
            &mut state,
        );
        if notes_h > 0 {
            let text: Vec<Line> = self
                .draft
                .notes
                .iter()
                .take(6)
                .map(|n| {
                    Line::from(Span::styled(
                        format!("• {n}"),
                        Style::default().fg(theme.warn),
                    ))
                })
                .collect();
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), notes_area);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        let n = self.draft.apps.len();
        match key.code {
            KeyCode::Enter => self.accept(),
            KeyCode::Esc => KeyOutcome::Close,
            KeyCode::Char(' ') if n > 0 => {
                let a = &mut self.draft.apps[self.cursor];
                a.enabled = !a.enabled;
                KeyOutcome::Consumed
            }
            KeyCode::Char('v') if n > 0 => {
                let a = &mut self.draft.apps[self.cursor];
                a.role = match a.role {
                    crate::model::AppRole::Service => crate::model::AppRole::Task,
                    crate::model::AppRole::Task => crate::model::AppRole::Service,
                };
                KeyOutcome::Consumed
            }
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.cursor = (self.cursor + 1).min(n - 1);
                KeyOutcome::Consumed
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.cursor = self.cursor.saturating_sub(1);
                KeyOutcome::Consumed
            }
            _ => KeyOutcome::Consumed,
        }
    }
}
