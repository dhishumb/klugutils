//! The project-first layout's running screen: every app of the run, of
//! whatever project (app, project, env, mode, port, state, uptime), the
//! selected one's output under it, and a failed app's reason with its
//! own last lines. The keys and the run state are the classic
//! dashboard's ([`DashboardView`], embedded: it alone folds run events
//! into the workspace in this layout, as in the classic Run tab): `x`
//! stops, `r` relaunches, `l` scrolls the log, `y` / `w` copy / save it.

use crossterm::event::KeyEvent;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Cell, Row, Table, TableState},
};

use crate::{
    launch::{AppStatus, Phase},
    tui::{
        app::{KeyOutcome, View},
        event::{LogLine, UiSender},
        msg::Msg,
        theme::Theme,
        workspace::{Shared, Workspace},
    },
};

use super::{dashboard::DashboardView, empty_hint, with_notice};

pub struct RunningView {
    ws: Shared,
    dash: DashboardView,
    /// `running (N)`: N = apps starting or up.
    title: String,
}

impl RunningView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        let mut v = Self {
            dash: DashboardView::new(ws.clone(), tx),
            ws,
            title: String::new(),
        };
        v.retitle();
        v
    }

    fn retitle(&mut self) {
        let n = live(&self.ws.borrow());
        self.title = format!("running ({n})");
    }
}

/// Apps of the active run that are starting or up.
pub(crate) fn live(ws: &Workspace) -> usize {
    ws.run.as_ref().map_or(0, |r| {
        r.apps
            .iter()
            .filter(|a| {
                matches!(
                    a.status,
                    AppStatus::Ready | AppStatus::Starting | AppStatus::Building
                )
            })
            .count()
    })
}

impl View<Msg> for RunningView {
    fn title(&self) -> &str {
        &self.title
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        self.dash.hints()
    }

    fn captures_input(&self) -> bool {
        self.dash.captures_input()
    }

    fn quit_guard(&self) -> Option<String> {
        self.dash.quit_guard()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.retitle();
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(run) = &ws.run else {
            empty_hint(
                f,
                area,
                "nothing running — Enter on an app in projects (1), or on a profile (2)",
                theme,
            );
            return;
        };
        let muted = Style::default().fg(theme.muted);
        let rows_h = (run.apps.len() as u16 + 3).min(area.height / 2).max(4);
        let [top, bottom] =
            Layout::vertical([Constraint::Length(rows_h), Constraint::Min(3)]).areas(area);
        let plan = ws.last_plan.as_ref();
        let rows: Vec<Row> = run
            .apps
            .iter()
            .map(|a| {
                let launch = plan.and_then(|p| p.apps.iter().find(|x| x.app_id == a.app_id));
                let project = launch
                    .map(|l| l.project_slug.clone())
                    .unwrap_or_else(|| run.project_slug.clone());
                let name = a
                    .app_id
                    .strip_prefix(&format!("{project}/"))
                    .unwrap_or(&a.app_id)
                    .to_string();
                let mode = launch.map(|l| l.mode).unwrap_or(run.mode);
                let (glyph, state, color) = match &a.status {
                    AppStatus::Pending => ("·", "waiting".to_string(), theme.muted),
                    AppStatus::Building => ("⚙", "building".into(), theme.warn),
                    AppStatus::Starting => ("…", "starting".into(), theme.warn),
                    AppStatus::Ready => ("●", "up".into(), theme.ok),
                    AppStatus::Done => ("✓", "done".into(), theme.ok),
                    AppStatus::Exited(r) => ("○", format!("exited: {r}"), theme.muted),
                    AppStatus::Failed(_) => ("✗", "failed".into(), theme.error),
                };
                let port = match (a.port, a.debug_port) {
                    (Some(p), Some(d)) => format!(":{p} dbg:{d}"),
                    (Some(p), None) => format!(":{p}"),
                    (None, Some(d)) => format!("dbg:{d}"),
                    (None, None) => String::new(),
                };
                let up = a
                    .ready_at
                    .map(|t| crate::tui::text::human_duration(t.elapsed()))
                    .unwrap_or_default();
                Row::new(vec![
                    Cell::from(Span::styled(
                        name,
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    Cell::from(project),
                    Cell::from(run.env_label.clone()),
                    Cell::from(mode.to_string()),
                    Cell::from(port),
                    Cell::from(Span::styled(
                        format!("{glyph} {state}"),
                        Style::default().fg(color),
                    )),
                    Cell::from(up),
                ])
            })
            .collect();
        let phase = match &run.phase {
            Phase::Starting => ("starting", theme.warn),
            Phase::Ready => ("all up", theme.ok),
            Phase::Failed(_) => ("failed", theme.error),
            Phase::Stopping => ("stopping", theme.warn),
            Phase::Stopped => ("stopped", theme.muted),
        };
        let elapsed = crate::tui::text::human_duration(run.started.elapsed());
        let table = Table::new(
            rows,
            [
                Constraint::Length(18),
                Constraint::Length(16),
                Constraint::Length(10),
                Constraint::Length(6),
                Constraint::Length(14),
                Constraint::Min(10),
                Constraint::Length(8),
            ],
        )
        .header(Row::new(["app", "project", "env", "mode", "port", "state", "uptime"]).style(muted))
        .row_highlight_style(Style::default().bg(theme.selection))
        .block(
            Block::bordered()
                .title(Line::from(vec![
                    Span::raw(" running · "),
                    Span::styled(
                        phase.0,
                        Style::default().fg(phase.1).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!(" · {elapsed} ")),
                ]))
                .border_style(muted),
        );
        let mut st = TableState::default().with_selected(Some(
            self.dash.selected().min(run.apps.len().saturating_sub(1)),
        ));
        drop(ws);
        f.render_stateful_widget(table, top, &mut st);
        self.dash.render_log(f, bottom, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        self.dash.on_key(key)
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.dash.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.dash.on_log(line)
    }

    fn on_tick(&mut self) {
        self.dash.on_tick();
        self.retitle();
    }

    fn poll(&mut self) -> bool {
        self.dash.poll()
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let draw = self.dash.on_msg(msg);
        self.retitle();
        draw
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.dash.take_overlay()
    }

    fn take_suspend(&mut self) -> Option<crate::tui::app::SuspendJob<Msg>> {
        self.dash.take_suspend()
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.dash.take_goto()
    }
}
