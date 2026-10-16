//! The screens. Each holds a clone of the shared [`Workspace`] handle
//! and a `UiSender<Msg>` for dialogs; none blocks.

pub mod agent;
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
pub mod stories;
pub mod story;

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
/// The work half: pushed after the global tabs.
pub const STORY: usize = 7;
pub const AGENT: usize = 8;

/// Word-wrap `text` to `width` columns (paragraph breaks kept; a word
/// longer than the width is cut).
pub fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        let mut w = 0usize;
        for word in para.split(' ') {
            let ww = crate::tui::text::width(word);
            if ww > width {
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                }
                let mut chunk = String::new();
                let mut cw = 0;
                for c in word.chars() {
                    let c_w = crate::tui::text::width(&c.to_string());
                    if cw + c_w > width {
                        out.push(std::mem::take(&mut chunk));
                        cw = 0;
                    }
                    chunk.push(c);
                    cw += c_w;
                }
                line = chunk;
                w = cw;
                continue;
            }
            if w == 0 {
                line.push_str(word);
                w = ww;
            } else if w + 1 + ww <= width {
                line.push(' ');
                line.push_str(word);
                w += 1 + ww;
            } else {
                out.push(std::mem::take(&mut line));
                line.push_str(word);
                w = ww;
            }
        }
        out.push(line);
    }
    out
}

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
