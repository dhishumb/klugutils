//! The screens. Each holds a clone of the shared [`Workspace`] handle
//! and a `UiSender<Msg>` for dialogs; none blocks.

pub mod agent;
pub mod area_env;
pub mod area_projects;
pub mod area_run;
pub mod area_stories;
pub mod browse;
pub mod dashboard;
pub mod draft_review;
pub mod env_grid;
pub mod lint;
pub mod master;
pub mod pickup;
pub mod profiles;
pub mod project_detail;
pub mod projects;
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

/// Tab indices, in the order the host pushes them: the four areas (a
/// project and its configs; runners and debuggers; env and secrets;
/// stories), a divider, then the plumbing. The tab bar is flat: every
/// tab has its digit, always, and no view consumes a digit.
pub const PROJECTS: usize = 0;
pub const RUN: usize = 1;
pub const ENV: usize = 2;
pub const STORIES: usize = 3;
pub const SETTINGS: usize = 4;
pub const STORE: usize = 5;
pub const LOGS: usize = 6;
/// How many tabs there are.
pub const TABS: usize = 7;
/// Not a tab: the stories tab's Agent pane. A story view that hands the
/// keyboard to the agent asks for it (`KeyOutcome::Goto(AGENT)`, or
/// `take_goto`) and the stories tab shows that pane instead; the shell
/// never sees it (an index past the tabs selects nothing).
pub const AGENT: usize = 100;

/// The one-line legend an area draws on its top row: where you are
/// (`place`: the area, then its parts, the one shown in the accent
/// colour), then as many of `keys` as fit, `? all keys` always last.
/// Returns what is left of `area` below it.
pub fn legend(
    f: &mut Frame,
    area: Rect,
    place: &[(&str, bool)],
    keys: &[(&str, &str)],
    theme: &Theme,
) -> Rect {
    if area.height < 2 {
        return area;
    }
    let [top, rest] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    f.render_widget(
        Paragraph::new(legend_line(place, keys, top.width as usize, theme)),
        top,
    );
    rest
}

/// The legend's line at `width` columns (whole key pairs only).
pub fn legend_line(
    place: &[(&str, bool)],
    keys: &[(&str, &str)],
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    use crate::tui::text::width as w;
    let muted = Style::default().fg(theme.muted);
    let key = Style::default().fg(theme.accent);
    let on = Style::default()
        .fg(theme.accent)
        .add_modifier(ratatui::style::Modifier::BOLD);
    let mut spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut used = 1;
    for (i, (name, shown)) in place.iter().enumerate() {
        let sep = match i {
            0 => "",
            1 => " › ",
            _ => " │ ",
        };
        spans.push(Span::styled(sep.to_string(), muted));
        let style = if i == 0 || *shown { on } else { muted };
        spans.push(Span::styled(name.to_string(), style));
        used += w(sep) + w(name);
    }
    let tail = "  ? all keys";
    let mut first = true;
    for (k, what) in keys {
        let gap = if first { "    " } else { "  " };
        let need = w(gap) + w(k) + 1 + w(what);
        if used + need + w(tail) > width {
            break;
        }
        spans.push(Span::raw(gap));
        spans.push(Span::styled(k.to_string(), key));
        spans.push(Span::styled(format!(" {what}"), muted));
        used += need;
        first = false;
    }
    if used + w(tail) <= width {
        spans.push(Span::styled("  ", muted));
        spans.push(Span::styled("?", key));
        spans.push(Span::styled(" all keys", muted));
    }
    Line::from(spans)
}

/// `line` cut to `width` columns, ending in `…` where it was cut (its
/// spans and styles kept): a narrow terminal shows that more is there.
pub fn fit_line<'a>(line: Line<'a>, width: usize) -> Line<'a> {
    let mut left = width;
    let mut spans = Vec::new();
    for s in line.spans {
        if left == 0 {
            break;
        }
        let t = crate::tui::text::truncate(&s.content, left);
        left = left.saturating_sub(crate::tui::text::width(&t));
        let cut = t != s.content;
        spans.push(Span::styled(t, s.style));
        if cut {
            break;
        }
    }
    Line::from(spans).style(line.style)
}

/// Run `draw` with the workspace notice taken away, so a view hosted in
/// one part of an area does not draw it in that part's bottom row: the
/// area draws it once, on its own bottom row.
pub fn without_notice<T>(ws: &Shared, draw: impl FnOnce() -> T) -> T {
    let n = ws.borrow_mut().notice.take();
    let out = draw();
    let mut w = ws.borrow_mut();
    if w.notice.is_none() {
        w.notice = n;
    }
    out
}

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

/// What [`with_notice`] leaves of `area` above the notice row, without
/// drawing: for a pane beside a view that draws the notice in its own
/// bottom row (a sidebar, a list), so both panes end on the same row
/// whether a notice shows or not.
pub fn above_notice(area: Rect, ws: &Workspace) -> Rect {
    if ws.notice.is_none() || area.height < 2 {
        return area;
    }
    Rect {
        height: area.height - 1,
        ..area
    }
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
    // The run's project when a run is up (the one being debugged), else
    // the selected one.
    let root = w
        .last_plan
        .as_ref()
        .filter(|_| w.run.as_ref().is_some_and(|r| r.is_active()))
        .and_then(|p| p.apps.iter().find(|a| a.mode == crate::model::Mode::Debug))
        .map(|a| a.root.clone())
        .or_else(|| w.project().map(|p| p.root.clone()));
    let Some(root) = root else {
        return KeyOutcome::Consumed;
    };
    let Some(argv) = w.cfg.editor_open_argv(&root) else {
        drop(w);
        ws.borrow_mut().notice(store_env::NO_EDITOR);
        return KeyOutcome::Consumed;
    };
    let terminal = w.cfg.editor_is_terminal();
    drop(w);
    if terminal {
        let job: SuspendJob<Msg> = Box::new(move || Msg::EditorDone {
            files: Vec::new(),
            error: crate::debug::editor::run_foreground(&argv),
        });
        return KeyOutcome::Suspend(job);
    }
    let mut w = ws.borrow_mut();
    match crate::debug::editor::open_detached_in(&argv, Some(&root)) {
        Ok(()) => w.notice(format!("opened {}", argv.join(" "))),
        Err(e) => w.error(format!("editor: {e}")),
    }
    KeyOutcome::Consumed
}

/// *Open editor on debug*, after `app_id`'s debugger listens: once
/// every debugged app of its project (`root`) listens, open the editor
/// on that project, once per project per run; a terminal editor is not
/// started under the TUI on its own (the notice says `o`), and with no
/// editor at all the one no-editor line is said.
pub(crate) fn open_on_debug_ready(
    w: &mut crate::tui::workspace::Workspace,
    root: &std::path::Path,
) {
    if !w.cfg.editor.open_on_debug {
        return;
    }
    let Some(run) = w.run.as_ref() else {
        return;
    };
    if run.editor_opened.iter().any(|r| r == root) {
        return;
    }
    // Every debugged app of this project listens (the plan names them;
    // without one, the first that listens is enough).
    let waiting = w.last_plan.as_ref().is_some_and(|p| {
        p.apps
            .iter()
            .filter(|a| a.root == root && a.adapter().is_some())
            .any(|a| {
                !run.apps
                    .iter()
                    .any(|r| r.app_id == a.app_id && r.debug_at.is_some())
            })
    });
    if waiting {
        return;
    }
    if let Some(run) = w.run.as_mut() {
        run.editor_opened.push(root.to_path_buf());
    }
    let Some(argv) = w.cfg.editor_open_argv(root) else {
        w.notice(store_env::NO_EDITOR);
        return;
    };
    if w.cfg.editor_is_terminal() {
        w.notice(format!(
            "{} is ready to debug — press o to open {}",
            root.display(),
            argv[0]
        ));
        return;
    }
    match crate::debug::editor::open_detached_in(&argv, Some(root)) {
        Ok(()) => w.notice(format!(
            "opened {} — attach from it; C copies the attach config",
            argv.join(" ")
        )),
        Err(e) => w.error(format!("editor: {}: {e}", argv[0])),
    }
}
