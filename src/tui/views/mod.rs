//! The screens. Each holds a clone of the shared [`Workspace`] handle
//! and a `UiSender<Msg>` for dialogs; none blocks.

pub mod browse;
pub mod dashboard;
pub mod debug;
pub mod draft_review;
pub mod env_grid;
pub mod launch;
pub mod lint;
pub mod project_detail;
pub mod run;
pub mod settings;
pub mod sidebar;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::tui::{
    app::{KeyOutcome, SuspendJob},
    msg::Msg,
    theme::Theme,
    workspace::{Shared, Workspace},
};

/// Tab indices, in the order the host pushes the views. The first
/// four are project tabs (they carry the projects sidebar); the rest
/// are global.
pub const APPS: usize = 0;
pub const ENV: usize = 1;
pub const DEBUG: usize = 2;
pub const RUN: usize = 3;
pub const LINT: usize = 4;
pub const SETTINGS: usize = 5;
pub const LOGS: usize = 6;
/// How many leading tabs are project tabs.
pub const PROJECT_TABS: usize = 4;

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

/// Open the configured editor on the selected project's root: a
/// terminal editor suspends the TUI, a GUI one is spawned detached.
pub(crate) fn open_editor(ws: &Shared) -> KeyOutcome<Msg> {
    let w = ws.borrow();
    let Some(root) = w.project().map(|p| p.root.clone()) else {
        return KeyOutcome::Consumed;
    };
    let argv = w.cfg.editor_argv(&root, &[]);
    let terminal = w.cfg.editor.terminal;
    drop(w);
    if terminal {
        let job: SuspendJob<Msg> = Box::new(move || Msg::EditorDone {
            files: Vec::new(),
            error: crate::debug::editor::run_foreground(&argv),
        });
        return KeyOutcome::Suspend(job);
    }
    let mut w = ws.borrow_mut();
    match crate::debug::editor::open_detached(&argv) {
        Ok(()) => w.notice(format!("opened {}", argv.join(" "))),
        Err(e) => w.error(format!("editor: {e}")),
    }
    KeyOutcome::Consumed
}
