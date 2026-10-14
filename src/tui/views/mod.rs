//! The screens. Each holds a clone of the shared [`Workspace`] handle
//! and a `UiSender<Msg>` for dialogs; none blocks.

pub mod browse;
pub mod dashboard;
pub mod draft_review;
pub mod env_grid;
pub mod launch;
pub mod lint;
pub mod project_detail;
pub mod projects;
pub mod settings;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::tui::{theme::Theme, workspace::Workspace};

/// Tab indices, in the order the host pushes the views.
pub const PROJECTS: usize = 0;
pub const PROJECT: usize = 1;
pub const ENV: usize = 2;
pub const LAUNCH: usize = 3;
pub const RUN: usize = 4;
pub const LINT: usize = 5;
pub const SETTINGS: usize = 6;
pub const LOGS: usize = 7;

/// Draw the workspace notice on the last row of `area` (if any) and
/// return the rest.
pub fn with_notice(f: &mut Frame, area: Rect, ws: &Workspace, theme: &Theme) -> Rect {
    let Some(n) = &ws.notice else {
        return area;
    };
    if area.height < 2 {
        return area;
    }
    let [body, bottom] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    let style = if n.starts_with("error:") {
        Style::default().fg(theme.error)
    } else {
        Style::default().fg(theme.muted)
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            crate::tui::text::truncate(n, bottom.width as usize),
            style,
        ))),
        bottom,
    );
    body
}

/// A centred one-line hint for an empty view.
pub fn empty_hint(f: &mut Frame, area: Rect, text: &str, theme: &Theme) {
    let rect = crate::tui::overlay::centered(area, area.width, 1);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text,
            Style::default().fg(theme.muted),
        )))
        .centered(),
        rect,
    );
}
