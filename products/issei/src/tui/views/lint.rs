//! View 6: lint findings across every project. Enter jumps to the env
//! cell; `r` re-runs; `f` cycles a kind filter.

use crate::tui::keys::{Key, Table as Keys, k};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    widgets::{Block, Cell, Row, Table, TableState},
};

use crate::{
    lint::{Finding, LintKind, Severity},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        theme::Theme,
        widgets::plain,
        workspace::Shared,
    },
};

use super::{empty_hint, nav, step, with_notice};

const KINDS: [Option<LintKind>; 8] = [
    None,
    Some(LintKind::Blank),
    Some(LintKind::DuplicatePort),
    Some(LintKind::MissingInEnv),
    Some(LintKind::MissingVsSample),
    Some(LintKind::ExtraVsSample),
    Some(LintKind::SampleParseError),
    Some(LintKind::NoSample),
];

pub struct LintView {
    ws: Shared,
    #[allow(dead_code)]
    tx: UiSender<Msg>,
    findings: Vec<Finding>,
    cursor: usize,
    filter: usize,
    ran: bool,
    /// The tab Enter goes to (the env cell is shown there).
    env_tab: usize,
}

impl LintView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            findings: Vec::new(),
            cursor: 0,
            filter: 0,
            ran: false,
            env_tab: super::ENV,
        }
    }

    fn run(&mut self) {
        let mut ws = self.ws.borrow_mut();
        match crate::lint::lint(&ws.db, &ws.projects) {
            Ok(f) => {
                let errors = f.iter().filter(|x| x.severity == Severity::Error).count();
                ws.notice(format!("lint: {} finding(s), {errors} error(s)", f.len()));
                self.findings = f;
            }
            Err(e) => ws.error(e.to_string()),
        }
        self.ran = true;
        self.cursor = 0;
    }

    fn visible(&self) -> Vec<usize> {
        let kind = KINDS[self.filter];
        (0..self.findings.len())
            .filter(|i| kind.is_none_or(|k| self.findings[*i].kind == k))
            .collect()
    }
}

const ROWS: &[Key] = &[
    k(
        "Enter",
        "go to",
        "open the finding's cell in the project face",
    ),
    k("f", "kind", "cycle the kind of finding shown"),
    k("r", "re-run", "run the checks again"),
    k("!, Esc", "back", "back to the project face"),
    k("m", "master", "the master list"),
];

/// The env tab's lint list.
pub static LIST: Keys = Keys {
    here: "env › lint",
    parts: &[ROWS],
};

impl View<Msg> for LintView {
    fn keys(&self) -> &'static Keys {
        &LIST
    }

    fn title(&self) -> &str {
        "lint"
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if !self.ran {
            self.run();
        }
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let vis = self.visible();
        let title = format!(
            " lint — {} shown{} ",
            vis.len(),
            KINDS[self.filter]
                .map(|k| format!(" ({})", k.label()))
                .unwrap_or_default()
        );
        if vis.is_empty() {
            empty_hint(f, area, "nothing to report", theme);
            return;
        }
        let rows: Vec<Row> = vis
            .iter()
            .map(|&i| {
                let x = &self.findings[i];
                let sev = match x.severity {
                    Severity::Error => Cell::from("error").style(Style::default().fg(theme.error)),
                    Severity::Warn => Cell::from("warn").style(Style::default().fg(theme.warn)),
                };
                Row::new(vec![
                    sev,
                    Cell::from(x.kind.label()),
                    Cell::from(x.project.clone()),
                    Cell::from(x.app_id.clone()),
                    Cell::from(x.env.map(|e| e.as_str()).unwrap_or("")),
                    Cell::from(x.key.clone().unwrap_or_default())
                        .style(Style::default().add_modifier(Modifier::BOLD)),
                    Cell::from(x.detail.clone()).style(Style::default().fg(theme.muted)),
                ])
            })
            .collect();
        let header = Row::new(["sev", "kind", "project", "app", "env", "key", "detail"]).style(
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD),
        );
        let table = Table::new(
            rows,
            [
                Constraint::Length(5),
                Constraint::Length(18),
                Constraint::Length(16),
                Constraint::Length(16),
                Constraint::Length(5),
                Constraint::Length(24),
                Constraint::Min(10),
            ],
        )
        .header(header)
        .row_highlight_style(Style::default().bg(theme.selection))
        .block(
            Block::bordered()
                .title(title)
                .border_style(Style::default().fg(theme.muted)),
        );
        let pos = vis.iter().position(|&i| i == self.cursor).unwrap_or(0);
        let mut st = TableState::default().with_selected(Some(pos));
        f.render_stateful_widget(table, area, &mut st);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        let vis = self.visible();
        let pos = vis.iter().position(|&i| i == self.cursor).unwrap_or(0);
        if let Some(nv) = nav(&key) {
            return match step(pos, vis.len(), nv) {
                Some(p) => {
                    if let Some(&i) = vis.get(p) {
                        self.cursor = i;
                    }
                    KeyOutcome::Consumed
                }
                None => KeyOutcome::Pass,
            };
        }
        match key.code {
            KeyCode::Char('r') => self.run(),
            KeyCode::Char('f') => {
                self.filter = (self.filter + 1) % KINDS.len();
                if let Some(&first) = self.visible().first() {
                    self.cursor = first;
                }
            }
            KeyCode::Enter => {
                let Some(x) = self.findings.get(self.cursor) else {
                    return KeyOutcome::Consumed;
                };
                let mut ws = self.ws.borrow_mut();
                let Some(pi) = ws.projects.iter().position(|p| p.slug == x.project) else {
                    return KeyOutcome::Consumed;
                };
                ws.select_project(pi);
                if let Some(ai) = ws.projects[pi]
                    .apps
                    .iter()
                    .position(|a| a.app_id == x.app_id)
                {
                    ws.select_app(ai);
                    ws.side.on_app = true;
                }
                ws.jump = Some((
                    x.env
                        .unwrap_or(crate::model::EnvName::Local)
                        .as_str()
                        .to_string(),
                    x.key.clone(),
                ));
                ws.side.focus = false;
                return KeyOutcome::Goto(self.env_tab);
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        if matches!(msg, Msg::Reload) {
            self.ran = false;
            return true;
        }
        false
    }
}
