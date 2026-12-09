//! The screens. Each holds a clone of the shared [`Workspace`] handle
//! and a `UiSender<Msg>` for dialogs; none blocks.

pub mod agent;
pub mod browse;
pub mod dashboard;
pub mod draft_review;
pub mod env_grid;
pub mod launch;
pub mod lint;
pub mod pickup;
pub mod profiles;
pub mod project_detail;
pub mod projects;
pub mod run;
pub mod running;
pub mod settings;
pub mod sidebar;
pub mod store;
pub mod store_env;
pub mod stories;
pub mod story;

use crossterm::event::{KeyCode, KeyEvent};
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
    widgets::plain,
    workspace::{Shared, Workspace},
};

/// The one navigation vocabulary every list, grid and pane answers:
/// `hjkl` and the arrows, `g`/`G` and Home/End, `J`/`K` and PageDown /
/// PageUp. Left goes back (a pane, then the sidebar), Right goes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Top,
    Bottom,
    PageUp,
    PageDown,
}

/// Rows a page key moves.
pub const PAGE: usize = 10;

/// Which [`Nav`] `key` is, if any (plain keys only).
pub fn nav(key: &KeyEvent) -> Option<Nav> {
    if !plain(key) {
        return None;
    }
    Some(match key.code {
        KeyCode::Char('j') | KeyCode::Down => Nav::Down,
        KeyCode::Char('k') | KeyCode::Up => Nav::Up,
        KeyCode::Char('h') | KeyCode::Left => Nav::Left,
        KeyCode::Char('l') | KeyCode::Right => Nav::Right,
        KeyCode::Char('g') | KeyCode::Home => Nav::Top,
        KeyCode::Char('G') | KeyCode::End => Nav::Bottom,
        KeyCode::Char('K') | KeyCode::PageUp => Nav::PageUp,
        KeyCode::Char('J') | KeyCode::PageDown => Nav::PageDown,
        _ => return None,
    })
}

/// Where a cursor over `n` rows lands after a vertical `nav`; `None`
/// for Left / Right (the caller decides what those mean).
pub fn step(cursor: usize, n: usize, nav: Nav) -> Option<usize> {
    let last = n.saturating_sub(1);
    Some(match nav {
        Nav::Down => (cursor + 1).min(last),
        Nav::Up => cursor.saturating_sub(1),
        Nav::Top => 0,
        Nav::Bottom => last,
        Nav::PageDown => (cursor + PAGE).min(last),
        Nav::PageUp => cursor.saturating_sub(PAGE),
        Nav::Left | Nav::Right => return None,
    })
}

/// Tab indices, in the order the host pushes the views: the three
/// project tabs (they carry the projects sidebar), the two story tabs
/// (the stories sidebar), then the global ones. The tab bar is flat:
/// every tab has its digit, always.
pub const APPS: usize = 0;
pub const ENV: usize = 1;
pub const RUN: usize = 2;
pub const STORY: usize = 3;
pub const AGENT: usize = 4;
pub const LINT: usize = 5;
pub const SETTINGS: usize = 6;
pub const STORE: usize = 7;
pub const LOGS: usize = 8;
/// How many leading tabs are project tabs.
pub const PROJECT_TABS: usize = 3;
/// The project-first layout's own three tabs (`issei --projects`); the
/// story, agent, lint, settings, store and logs tabs keep the indices
/// above in both layouts.
pub const PROJECTS: usize = 0;
pub const PROFILES: usize = 1;
pub const RUNNING: usize = 2;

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
/// The one-cursor rule for a tab with a list on the left: the pane
/// without the keyboard shows no selection bar. Call after rendering
/// the pane that does not have focus; it strips the selection
/// background from every cell in `area` and leaves the text alone.
pub fn dim_cursor(f: &mut Frame, area: Rect, theme: &Theme) {
    let buf = f.buffer_mut();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut((x, y))
                && cell.bg == theme.selection
            {
                cell.set_bg(ratatui::style::Color::Reset);
            }
        }
    }
}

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
