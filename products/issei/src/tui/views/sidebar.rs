//! The projects sidebar every project tab carries, and the tab wrapper
//! that draws it beside a content view.
//!
//! The sidebar is a tree: one row per project, folded. `j` / `k` go
//! project to project; `l` on a project unfolds its apps (the cursor
//! moves onto the first), `h` on an app folds them again. Moving the
//! cursor *is* selecting: the content on the right follows at once.
//! Enter (or `l` on an app) moves the keyboard into the content, `h` /
//! Left (passed up by the content) brings it back, and `Tab` toggles;
//! the focus is shared by every project tab (`Workspace::side`), so
//! switching tabs keeps it. Only the pane with the keyboard shows a
//! selection bar (`dim_cursor`), so there is one cursor on screen.
//!
//! The letters act on the row under the cursor: on a project row `e`
//! aliases, `d` removes, `o` onboards (library, GitHub, gitops), `r`
//! rescans (and reads an onboarded project's gitops folder again) and
//! Space turns every app on or off; on an app row Space turns that app
//! on or off and `e` goes to its fields.
//!
//! One wrapper (the `primary`, the projects tab's) also owns the project
//! bookkeeping messages: a finished scan opens the review, a confirmed
//! delete runs, the crash-recovery answer restores. Every tab sees every
//! message, so only one may act.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};

use crate::model::App;
use crate::tui::{
    app::{KeyOutcome, View},
    event::{LogLine, UiSender},
    msg::{ConfirmId, Msg, PromptId},
    theme::Theme,
    widgets::{Confirm, Prompt, plain},
    workspace::Shared,
};

use super::{Nav, browse::BrowseView, dim_cursor, draft_review::DraftReview, nav, step};

/// Width of the sidebar column.
const SIDEBAR_WIDTH: u16 = 26;

/// One row of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Project(usize),
    App(usize, usize),
}

pub struct ProjectTab {
    ws: Shared,
    tx: UiSender<Msg>,
    inner: Box<dyn View<Msg>>,
    primary: bool,
    pending: Option<Box<dyn View<Msg>>>,
    scanning: bool,
}

impl ProjectTab {
    /// Wrap `inner`. Exactly one tab is `primary` (see the module doc).
    pub fn new(ws: Shared, tx: UiSender<Msg>, inner: Box<dyn View<Msg>>, primary: bool) -> Self {
        Self {
            ws,
            tx,
            inner,
            primary,
            pending: None,
            scanning: false,
        }
    }

    /// The tree, top to bottom.
    fn rows(&self) -> Vec<Row> {
        let ws = self.ws.borrow();
        let mut rows = Vec::new();
        for (pi, p) in ws.projects.iter().enumerate() {
            rows.push(Row::Project(pi));
            if pi == ws.sel_project && ws.side.on_app {
                rows.extend((0..p.apps.len()).map(|ai| Row::App(pi, ai)));
            }
        }
        rows
    }

    fn cursor(&self) -> Option<usize> {
        let ws = self.ws.borrow();
        let want = if ws.side.on_app {
            Row::App(ws.sel_project, ws.sel_app)
        } else {
            Row::Project(ws.sel_project)
        };
        drop(ws);
        self.rows().iter().position(|r| *r == want)
    }

    fn move_cursor(&mut self, delta: isize) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let cur = self.cursor().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, rows.len() as isize - 1) as usize;
        let mut ws = self.ws.borrow_mut();
        match rows[next] {
            Row::Project(pi) => {
                ws.select_project(pi);
                ws.side.on_app = false;
            }
            Row::App(pi, ai) => {
                ws.select_project(pi);
                ws.select_app(ai);
                ws.side.on_app = true;
            }
        }
    }

    /// Space: on an app row flip that app's `enabled`; on a project
    /// row turn every app on when any is off, else all off.
    fn toggle_enabled(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let mut apps: Vec<App> = if ws.side.on_app {
            ws.app().cloned().into_iter().collect()
        } else {
            p.apps.clone()
        };
        if apps.is_empty() {
            return;
        }
        let on = apps.iter().any(|a| !a.enabled);
        let mut err = None;
        for a in &mut apps {
            a.enabled = on;
            if let Err(e) = ws.db.update_app(a) {
                err = Some(e.to_string());
            }
        }
        match err {
            Some(e) => ws.error(e),
            None => {
                let what = if apps.len() == 1 {
                    apps[0].app_id.clone()
                } else {
                    format!("every app of `{}`", p.slug)
                };
                ws.notice(format!("{what} {}", if on { "on" } else { "off" }));
            }
        }
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
    }

    fn start_scan(&mut self, path: String) {
        let path = PathBuf::from(shellexpand_home(&path));
        let cfg = self.ws.borrow().cfg.clone();
        let tx = self.tx.clone();
        self.scanning = true;
        std::thread::spawn(move || {
            let r = crate::detect::scan(&path, &cfg).map_err(|e| e.to_string());
            tx.app(Msg::Scanned(r));
        });
    }

    /// `r`: rescan the repo, and for a project onboarded with a gitops
    /// folder read that again too (secrets kept).
    fn rescan(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let cfg = ws.cfg.clone();
        match crate::onboard::rescan(&ws.db, &cfg, &p) {
            Ok(report) => {
                for n in &report.notes {
                    tracing::info!("{}: {n}", p.slug);
                }
                let line = format!(
                    "rescanned `{}`: {} app(s), {} env value(s) added",
                    p.slug, report.apps, report.env_rows
                );
                let gitops =
                    p.id.and_then(|id| ws.db.onboarding(id).ok().flatten())
                        .is_some_and(|o| !o.library && o.gitops().is_some());
                if gitops {
                    let fresh = ws
                        .db
                        .get_project(&p.slug)
                        .ok()
                        .flatten()
                        .unwrap_or(p.clone());
                    drop(ws);
                    refresh_gitops(&self.ws, &self.tx, &fresh, Some(line));
                    return;
                }
                ws.notice(line);
                let _ = ws.reload();
                drop(ws);
                self.tx.app(Msg::Reload);
            }
            Err(e) => ws.error(e.to_string()),
        }
    }

    fn sidebar_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some(nv) = nav(&key) {
            match nv {
                // Right unfolds a project's apps; on an app it goes in.
                Nav::Right => {
                    let mut ws = self.ws.borrow_mut();
                    if ws.side.on_app {
                        ws.side.focus = false;
                    } else if ws.project().is_some_and(|p| !p.apps.is_empty()) {
                        ws.side.on_app = true;
                    } else if ws.project().is_some() {
                        ws.side.focus = false;
                    }
                }
                // Left folds an app row back onto its project.
                Nav::Left => self.ws.borrow_mut().side.on_app = false,
                nv => {
                    let n = self.rows().len();
                    let cur = self.cursor().unwrap_or(0);
                    if let Some(next) = step(cur, n, nv) {
                        self.move_cursor(next as isize - cur as isize);
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        let on_app = self.ws.borrow().side.on_app;
        match key.code {
            // Enter, and `e` on an app row: the app's fields on the right.
            KeyCode::Enter | KeyCode::Char('e') if on_app || key.code == KeyCode::Enter => {
                let mut ws = self.ws.borrow_mut();
                if ws.project().is_some() {
                    ws.side.focus = false;
                }
            }
            KeyCode::Char(' ') => self.toggle_enabled(),
            KeyCode::Char('d') if on_app => {
                self.ws.borrow_mut().notice(
                    "apps come from the repo: Space turns one off, r rescans, d on the project row removes it",
                );
            }
            KeyCode::Char('e') => {
                let Some(slug) = self.ws.borrow().project().map(|p| p.slug.clone()) else {
                    return KeyOutcome::Consumed;
                };
                let tx = self.tx.clone();
                let id = PromptId::ProjectAlias(slug.clone());
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new(format!("alias for `{slug}`"), slug, tx, move |v| {
                        Some(Msg::Prompt(id.clone(), v))
                    })
                    .hint("the short name issei calls it everywhere: this list, stories, the CLI"),
                ));
            }
            KeyCode::Char('a') => {
                return KeyOutcome::Overlay(Box::new(BrowseView::new(
                    self.ws.clone(),
                    self.tx.clone(),
                )));
            }
            // Onboard the project under the cursor (library, GitHub,
            // gitops): a project added before onboarding existed, or
            // new answers for one that was.
            KeyCode::Char('o') if !on_app => {
                let Some(p) = self.ws.borrow().project().cloned() else {
                    return KeyOutcome::Consumed;
                };
                return KeyOutcome::Overlay(Box::new(DraftReview::stored(
                    p,
                    self.ws.clone(),
                    self.tx.clone(),
                )));
            }
            KeyCode::Char('d') => {
                let Some(slug) = self.ws.borrow().project().map(|p| p.slug.clone()) else {
                    return KeyOutcome::Consumed;
                };
                let tx = self.tx.clone();
                let id = ConfirmId::DeleteProject(slug.clone());
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "remove project",
                    format!(
                        "Remove `{slug}` and its env values from the store? The repo is not touched."
                    ),
                    true,
                    tx,
                    move |yes| Some(Msg::Confirm(id.clone(), yes)),
                )));
            }
            KeyCode::Char('r') => self.rescan(),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn render_sidebar(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let focused = ws.side.focus;
        let border = if focused { theme.accent } else { theme.muted };
        let title = if self.scanning {
            " projects (scanning…) "
        } else {
            " projects "
        };
        let block = Block::bordered()
            .title(Span::styled(
                title,
                Style::default().fg(border).add_modifier(if focused {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ))
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if ws.projects.is_empty() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        "no projects",
                        Style::default().fg(theme.muted),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        "a  add a repo",
                        Style::default().fg(theme.muted),
                    )),
                ]),
                inner,
            );
            return;
        }
        let [list_area, foot] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(3)]).areas(inner);
        let width = list_area.width as usize;
        let items: Vec<ListItem> = self
            .rows()
            .iter()
            .map(|r| match *r {
                Row::Project(pi) => {
                    let p = &ws.projects[pi];
                    let open = pi == ws.sel_project && ws.side.on_app;
                    let count = if open {
                        String::new()
                    } else {
                        format!("{}", p.apps.len())
                    };
                    let name_w = width.saturating_sub(2 + count.len() + 1);
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if open { "▾ " } else { "▸ " },
                            Style::default().fg(theme.muted),
                        ),
                        Span::styled(
                            format!(
                                "{:<w$}",
                                crate::tui::text::truncate(&p.slug, name_w),
                                w = name_w
                            ),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!(" {count}"), Style::default().fg(theme.muted)),
                    ]))
                }
                Row::App(_, ai) => {
                    let a = &ws.projects[ws.sel_project].apps[ai];
                    let style = if a.enabled {
                        Style::default()
                    } else {
                        Style::default().fg(theme.muted)
                    };
                    ListItem::new(Line::from(vec![
                        Span::raw("    "),
                        Span::styled(
                            crate::tui::text::truncate(&a.app_id, width.saturating_sub(4)),
                            style,
                        ),
                    ]))
                }
            })
            .collect();
        let highlight = if focused {
            Style::default().bg(theme.selection)
        } else {
            Style::default().fg(theme.accent)
        };
        let mut st = ListState::default().with_selected(self.cursor());
        f.render_stateful_widget(
            List::new(items).highlight_style(highlight),
            list_area,
            &mut st,
        );
        let muted = Style::default().fg(theme.muted);
        let lines = if !focused {
            vec![Line::from(Span::styled("h: back to this list", muted))]
        } else if ws.side.on_app {
            vec![
                Line::from(Span::styled("Space on/off  e edit", muted)),
                Line::from(Span::styled("h fold  l / Enter in", muted)),
            ]
        } else {
            vec![
                Line::from(Span::styled("l apps  Enter into tab", muted)),
                Line::from(Span::styled("a add  e alias  d del", muted)),
                Line::from(Span::styled("o onboard  r refresh", muted)),
            ]
        };
        f.render_widget(Paragraph::new(lines), foot);
    }
}

/// `~` and `~/` → home.
pub(crate) fn shellexpand_home(p: &str) -> String {
    if let Some(rest) = p.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(home) = std::env::var_os("HOME")
    {
        return format!("{}{rest}", home.to_string_lossy());
    }
    p.to_string()
}

impl View<Msg> for ProjectTab {
    fn title(&self) -> &str {
        self.inner.title()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let ws = self.ws.borrow();
        if ws.side.focus {
            let into = match self.inner.title() {
                "apps" => "fields",
                "env" => "env grid",
                "debug" => "debugger",
                "run" => "run picker",
                _ => "open",
            };
            return if ws.side.on_app {
                vec![
                    ("j/k", "app"),
                    ("l / Enter", into),
                    ("h", "fold"),
                    ("Space", "on / off"),
                    ("e", "edit"),
                    ("r", "rescan"),
                ]
            } else {
                vec![
                    ("j/k", "project"),
                    ("l", "its apps"),
                    ("Enter", into),
                    ("a", "add"),
                    ("o", "onboard: library, GitHub, gitops"),
                    ("e", "alias"),
                    ("d", "remove"),
                    ("r", "rescan (and gitops)"),
                    ("Space", "all on / off"),
                ]
            };
        }
        let mut h = self.inner.hints();
        if h.iter().any(|(k, _)| k.starts_with('h')) {
            h.push(("Tab", "projects list"));
        } else {
            h.push(("h / Tab", "projects list"));
        }
        h
    }

    fn captures_input(&self) -> bool {
        !self.ws.borrow().side.focus && self.inner.captures_input()
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take().or_else(|| self.inner.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<crate::tui::app::SuspendJob<Msg>> {
        self.inner.take_suspend()
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.inner.take_goto()
    }

    fn quit_guard(&self) -> Option<String> {
        self.inner.quit_guard()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let [side, content] = Layout::horizontal([
            Constraint::Length(SIDEBAR_WIDTH.min(area.width / 3)),
            Constraint::Min(10),
        ])
        .areas(area);
        // The inner view draws a notice in its bottom row: the sidebar
        // ends above it too, so both bottom borders share a row.
        let side = super::above_notice(side, &self.ws.borrow());
        self.render_sidebar(f, side, theme);
        self.inner.render(f, content, theme);
        if self.ws.borrow().side.focus {
            dim_cursor(f, content, theme);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        // Tab always swaps focus, unless the content is typing.
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
            && !(self.inner.captures_input() && !self.ws.borrow().side.focus)
        {
            let mut ws = self.ws.borrow_mut();
            ws.side.focus = !ws.side.focus;
            return KeyOutcome::Consumed;
        }
        if self.ws.borrow().side.focus {
            if !plain(&key) {
                return KeyOutcome::Pass;
            }
            return self.sidebar_key(key);
        }
        let out = self.inner.on_key(key);
        // A Left or an Esc the content has no use for brings the
        // keyboard back to the list.
        if matches!(out, KeyOutcome::Pass)
            && (nav(&key) == Some(Nav::Left) || key.code == KeyCode::Esc)
        {
            self.ws.borrow_mut().side.focus = true;
            return KeyOutcome::Consumed;
        }
        out
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.inner.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.inner.on_log(line)
    }

    fn on_tick(&mut self) {
        self.inner.on_tick();
        // Writes from outside (the CLI, Pluck): the primary tab alone
        // asks, every view reloads on the message.
        if self.primary && self.ws.borrow_mut().poll_store(std::time::Instant::now()) {
            self.tx.app(Msg::Reload);
        }
    }

    fn poll(&mut self) -> bool {
        self.inner.poll()
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let inner = self.inner.on_msg(msg);
        if !self.primary {
            return inner;
        }
        let own = match msg {
            Msg::Prompt(PromptId::AddProjectPath, Some(path)) if !path.trim().is_empty() => {
                self.start_scan(path.trim().to_string());
                true
            }
            Msg::Prompt(PromptId::ProjectAlias(slug), Some(alias)) => {
                let mut ws = self.ws.borrow_mut();
                match ws.db.rename_project(slug, alias) {
                    Ok(new) => {
                        ws.notice(format!("`{slug}` is now `{new}`"));
                        let _ = ws.reload();
                        if let Some(i) = ws.projects.iter().position(|p| p.slug == new) {
                            ws.select_project(i);
                        }
                        drop(ws);
                        self.tx.app(Msg::Reload);
                    }
                    Err(e) => ws.error(e.to_string()),
                }
                true
            }
            Msg::GitopsRead {
                project_id,
                prefix,
                result,
            } => {
                gitops_read(&self.ws, &self.tx, *project_id, prefix.as_deref(), result);
                true
            }
            Msg::AskPath(initial) => {
                let tx = self.tx.clone();
                self.pending = Some(Box::new(
                    Prompt::new("add project: repo path", initial.clone(), tx, |v| {
                        Some(Msg::Prompt(PromptId::AddProjectPath, v))
                    })
                    .hint("the repo root; apps and env samples are detected under it"),
                ));
                true
            }
            Msg::Scanned(result) => {
                self.scanning = false;
                match result {
                    // No apps is still onboarded (a library, likely).
                    Ok(draft) => {
                        self.pending = Some(Box::new(DraftReview::new(
                            draft.clone(),
                            self.ws.clone(),
                            self.tx.clone(),
                        )));
                    }
                    Err(e) => self.ws.borrow_mut().error(e.clone()),
                }
                true
            }
            Msg::Confirm(ConfirmId::DeleteProject(slug), true) => {
                let mut ws = self.ws.borrow_mut();
                match ws.db.delete_project(slug) {
                    Ok(_) => ws.notice(format!("removed `{slug}`")),
                    Err(e) => ws.error(e.to_string()),
                }
                let _ = ws.reload();
                ws.side.on_app = false;
                drop(ws);
                self.tx.app(Msg::Reload);
                true
            }
            Msg::Confirm(ConfirmId::RestoreBackups, true) => {
                let mut ws = self.ws.borrow_mut();
                let grace = std::time::Duration::from_secs(ws.cfg.timeouts.term_grace_secs.max(1));
                match crate::launch::envwrite::restore_open_runs(&ws.db, grace) {
                    Ok(r) if r.errors.is_empty() => ws.notice(r.line()),
                    Ok(r) => ws.error(r.line()),
                    Err(e) => ws.error(e.to_string()),
                }
                true
            }
            Msg::Reload => {
                // A removed project or app may leave the cursor past the end.
                let mut ws = self.ws.borrow_mut();
                if ws.app().is_none() {
                    ws.side.on_app = false;
                }
                true
            }
            _ => false,
        };
        own || inner
    }
}

/// The notice after a refresh: `prefix` (the rescan's line) or the
/// project, then what the import did (`4 added, 2 updated, 1 differs`:
/// an edited value is never written over, only marked).
fn refreshed_line(prefix: Option<&str>, slug: &str, r: &crate::projenv::Report) -> String {
    let what = format!(
        "{} ({} environment(s), {} new secret(s))",
        r.imported.line(),
        r.envs.len(),
        r.secrets_added.len()
    );
    match prefix {
        Some(p) => format!("{p}; gitops read again: {what}"),
        None => format!("`{slug}` read from gitops again: {what}"),
    }
}

/// `r` on an onboarded project: read its gitops again. A folder is read
/// here (local disk, as before); a repo is read through `gh` on a
/// thread (seconds), which posts [`Msg::GitopsRead`] for the primary
/// projects sidebar to store. `prefix`: the rescan's line, said first.
pub(crate) fn refresh_gitops(
    ws: &Shared,
    tx: &UiSender<Msg>,
    project: &crate::model::Project,
    prefix: Option<String>,
) {
    let mut w = ws.borrow_mut();
    let cfg = w.cfg.clone();
    let source = crate::projenv::refresh_source(&w.db, &cfg, project);
    let (at, layout) = match source {
        Ok(s) => s,
        Err(e) => {
            match &prefix {
                Some(p) => w.error(format!("{p}; gitops not read: {e:#}")),
                None => w.error(format!("{e:#}")),
            }
            drop(w);
            tx.app(Msg::Reload);
            return;
        }
    };
    if let crate::projenv::GitopsAt::Repo(r) = &at {
        let Some(project_id) = project.id else {
            return;
        };
        w.notice(format!(
            "{}reading {} on {} through gh…",
            prefix
                .as_deref()
                .map(|p| format!("{p}; "))
                .unwrap_or_default(),
            r.slug(),
            r.host
        ));
        let gh = w.gh.clone();
        drop(w);
        let tx = tx.clone();
        std::thread::spawn(move || {
            let result = crate::projenv::read_gitops(&at, &layout, gh.as_ref())
                .map_err(|e| format!("{e:#}"));
            tx.app(Msg::GitopsRead {
                project_id,
                prefix,
                result: Box::new(result),
            });
        });
        return;
    }
    let result =
        crate::projenv::read_gitops(&at, &layout, w.gh.as_ref()).map_err(|e| format!("{e:#}"));
    drop(w);
    gitops_read(
        ws,
        tx,
        project.id.unwrap_or_default(),
        prefix.as_deref(),
        &result,
    );
}

/// Store a gitops read for a refresh (or say why it failed: nothing
/// changes then).
fn gitops_read(
    ws: &Shared,
    tx: &UiSender<Msg>,
    project_id: i64,
    prefix: Option<&str>,
    result: &Result<crate::gitops::Read, String>,
) {
    let mut w = ws.borrow_mut();
    let Some(project) = w
        .projects
        .iter()
        .find(|p| p.id == Some(project_id))
        .cloned()
    else {
        return;
    };
    let cfg = w.cfg.clone();
    let stored = match result {
        Ok(read) => crate::projenv::refresh_read(&w.db, &cfg, &project, read.clone())
            .map_err(|e| format!("{e:#}")),
        Err(e) => Err(e.clone()),
    };
    match stored {
        Ok(r) => {
            for l in r.lines() {
                tracing::info!("{l}");
            }
            w.notice(refreshed_line(prefix, &project.slug, &r));
        }
        Err(e) => match prefix {
            Some(p) => w.error(format!("{p}; gitops not read: {e}")),
            None => w.error(e),
        },
    }
    let _ = w.reload();
    drop(w);
    tx.app(Msg::Reload);
}
