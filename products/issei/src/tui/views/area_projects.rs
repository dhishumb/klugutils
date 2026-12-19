//! Tab 1, **projects**: a project and its configs. The projects on the
//! left (most recently used first, `/` filters as you type, a running
//! one marked `▶`; `a` adds, `o` onboards, `e` aliases, `d` removes, `r`
//! rescans), the selected project's page on the right:
//!
//! - **Apps**: one row per stored app (kind, role, port, on / off, the
//!   launch config it debugs through). Enter opens its fields, the
//!   classic Apps tab's editor ([`ProjectView`]), hosted here; Space
//!   turns it on / off; `v` flips service / task.
//! - **Debug setups**: the project's VS Code launch configs (read on a
//!   thread, read only) and what each is folded into: an app's debug
//!   setup, an app of its own, or why it cannot run. Enter / `o` onboards
//!   the project again, which lists them to import.
//! - **Gitops**: where its envs are read from; Enter / `r` reads again.
//! - **Env**: one line (keys, secrets, missing); Enter opens the env tab
//!   (3) on this project.
//!
//! Nothing runs from here: runs start in the run tab (2) and from Pluck.
//! The project letters are the projects tree's own, handled by an
//! embedded primary [`ProjectTab`] (which also owns the project
//! bookkeeping messages: scans, aliases, removal, gitops reads, the
//! store's outside writes). Selection lives in the workspace.

use crate::tui::keys::{Key, TYPE, Table, k, quiet};
use std::{cmp::Reverse, collections::HashMap};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    model::{AppRole, Project},
    projenv,
    tui::{
        app::{KeyOutcome, View},
        event::{LogLine, UiSender},
        msg::Msg,
        theme::Theme,
        widgets::plain,
        workspace::{Shared, Workspace},
    },
};

use super::{
    ENV, Nav, dim_cursor,
    draft_review::DraftReview,
    legend, nav,
    project_detail::{ProjectView, onboarding_lines},
    projects::{Configs, env_summary, gitops_lines, running_projects},
    sidebar::ProjectTab,
    step, with_notice, without_notice,
};

/// Width of the projects list.
const LIST_WIDTH: u16 = 30;

/// The embedded project tab's content: never shown (the tab is there
/// for its project bookkeeping and its letters).
struct Blank;

impl View<Msg> for Blank {
    fn title(&self) -> &str {
        "projects"
    }
    fn render(&mut self, _f: &mut Frame, _area: Rect, _theme: &Theme) {}
}

/// One row of a project page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// A stored app (an index into the project's apps).
    App(usize),
    /// A launch config (an index into the configs read).
    Setup(usize),
    Gitops,
    Env,
}

pub struct ProjectsArea {
    ws: Shared,
    tx: UiSender<Msg>,
    /// The projects tree's bookkeeping and letters: the primary one.
    tab: ProjectTab,
    /// The selected app's fields (the classic Apps tab's view).
    editor: ProjectView,
    editor_open: bool,
    /// `true`: the keyboard is on the page, else on the list.
    page: bool,
    filter: String,
    filtering: bool,
    /// Slugs used this session, most recent first.
    touched: Vec<String>,
    /// Project id → when it was last launched (the `runs` table).
    launched: HashMap<i64, String>,
    launched_loaded: bool,
    row: usize,
    configs: Configs,
    /// `(slug, env)` → the Env section's line.
    summaries: HashMap<(String, String), String>,
}

impl ProjectsArea {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            tab: ProjectTab::new(ws.clone(), tx.clone(), Box::new(Blank), true),
            editor: ProjectView::new(ws.clone(), tx.clone()),
            ws,
            tx,
            editor_open: false,
            page: false,
            filter: String::new(),
            filtering: false,
            touched: Vec::new(),
            launched: HashMap::new(),
            launched_loaded: false,
            row: 0,
            configs: Configs::default(),
            summaries: HashMap::new(),
        }
    }

    /// The list's projects (indices into `ws.projects`), filtered, most
    /// recently used first: used this session, then by their last
    /// launch, then in the store's order.
    fn order(&self, ws: &Workspace) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        let mut idx: Vec<usize> = (0..ws.projects.len())
            .filter(|i| {
                let p = &ws.projects[*i];
                f.is_empty()
                    || p.slug.to_lowercase().contains(&f)
                    || p.name.to_lowercase().contains(&f)
            })
            .collect();
        idx.sort_by_key(|i| {
            let p = &ws.projects[*i];
            let t = self.touched.iter().position(|s| *s == p.slug);
            let at = p.id.and_then(|id| self.launched.get(&id)).cloned();
            (t.is_none(), t.unwrap_or(0), Reverse(at), *i)
        });
        idx
    }

    fn load_launched(&mut self) {
        if !self.launched_loaded {
            self.launched_loaded = true;
            self.launched = self.ws.borrow().db.last_launched().unwrap_or_default();
        }
    }

    /// Select the first listed project when the selected one is not
    /// listed (a filter).
    fn keep_selection_listed(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let order = self.order(&ws);
        if !order.contains(&ws.sel_project)
            && let Some(first) = order.first()
        {
            ws.select_project(*first);
            self.row = 0;
        }
    }

    fn touch(&mut self, slug: &str) {
        self.touched.retain(|s| s != slug);
        self.touched.insert(0, slug.to_string());
    }

    /// The selected project's page rows.
    fn rows(&self, ws: &Workspace) -> Vec<Row> {
        let Some(p) = ws.project() else {
            return Vec::new();
        };
        let mut rows: Vec<Row> = (0..p.apps.len()).map(Row::App).collect();
        if let Some(c) = self.configs.of(p) {
            rows.extend((0..c.len()).map(Row::Setup));
        }
        rows.push(Row::Gitops);
        rows.push(Row::Env);
        rows
    }

    fn current_row(&self) -> Option<Row> {
        let ws = self.ws.borrow();
        let rows = self.rows(&ws);
        rows.get(self.row.min(rows.len().saturating_sub(1)))
            .copied()
    }

    /// The env the Env line counts for: the project's first (`local`).
    fn first_env(ws: &Workspace, p: &Project) -> String {
        projenv::project_env_names(&ws.db, &ws.cfg, p)
            .into_iter()
            .next()
            .unwrap_or_else(|| "local".into())
    }

    /// A project letter (`a o e d r`): the projects tree's own action
    /// on the selected project (its row, whatever the tree showed).
    fn project_letter(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        let was = {
            let mut ws = self.ws.borrow_mut();
            let was = ws.side;
            ws.side.focus = true;
            ws.side.on_app = false;
            was
        };
        let out = self.tab.on_key(key);
        self.ws.borrow_mut().side = was;
        // A rescan or a removal may change the apps and the configs.
        self.summaries.clear();
        let slug = self.ws.borrow().project().map(|p| p.slug.clone());
        if let Some(slug) = slug {
            if key.code == KeyCode::Char('r') {
                self.configs.forget(&slug);
            }
            self.touch(&slug);
        }
        out
    }

    /// `v` on an app row: service ↔ task, for the app and, when a
    /// launch config made into an app of its own runs the same program
    /// (one row in the run tab), that app too: one program, one role.
    fn flip_role(&mut self, i: usize) {
        let Some(p) = self.ws.borrow().project().cloned() else {
            return;
        };
        let Some(first) = p.apps.get(i).cloned() else {
            return;
        };
        let role = match first.role {
            AppRole::Service => AppRole::Task,
            AppRole::Task => AppRole::Service,
        };
        let mut which = vec![i];
        if let Some(r) = self
            .configs
            .runnables(&p)
            .into_iter()
            .find(|r| r.run == i || r.debug == i)
        {
            which = vec![r.run, r.debug];
            which.dedup();
        }
        let mut ws = self.ws.borrow_mut();
        for j in which {
            let mut a = p.apps[j].clone();
            a.role = role;
            if let Err(e) = ws.db.update_app(&a) {
                ws.error(e.to_string());
                return;
            }
        }
        ws.notice(format!("{}: {role}", first.app_id));
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
    }

    /// Space on an app row: on ↔ off.
    fn flip_enabled(&mut self, i: usize) {
        let mut ws = self.ws.borrow_mut();
        let Some(mut a) = ws.project().and_then(|p| p.apps.get(i)).cloned() else {
            return;
        };
        a.enabled = !a.enabled;
        match ws.db.update_app(&a) {
            Ok(()) => ws.notice(format!(
                "{} {}",
                a.app_id,
                if a.enabled { "on" } else { "off" }
            )),
            Err(e) => ws.error(e.to_string()),
        }
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
    }

    fn onboard_again(&mut self) -> KeyOutcome<Msg> {
        let Some(p) = self.ws.borrow().project().cloned() else {
            return KeyOutcome::Consumed;
        };
        self.configs.forget(&p.slug);
        KeyOutcome::Overlay(Box::new(DraftReview::stored(
            p,
            self.ws.clone(),
            self.tx.clone(),
        )))
    }

    fn list_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Right => self.page = self.ws.borrow().project().is_some(),
                Nav::Left => {}
                nv => {
                    let mut ws = self.ws.borrow_mut();
                    let order = self.order(&ws);
                    let cur = order.iter().position(|i| *i == ws.sel_project).unwrap_or(0);
                    if let Some(next) = step(cur, order.len(), nv)
                        && let Some(pi) = order.get(next)
                    {
                        if *pi != ws.sel_project {
                            self.row = 0;
                        }
                        ws.select_project(*pi);
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Enter => self.page = self.ws.borrow().project().is_some(),
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('a' | 'o' | 'e' | 'd' | 'r') => return self.project_letter(key),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn page_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        let n = {
            let ws = self.ws.borrow();
            self.rows(&ws).len()
        };
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Left => self.page = false,
                Nav::Right => {
                    if let Some(Row::App(i)) = self.current_row() {
                        self.open_editor(i);
                    }
                }
                nv => {
                    if let Some(next) = step(self.row, n, nv) {
                        self.row = next;
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        let row = self.current_row();
        match (key.code, row) {
            (KeyCode::Esc, _) => self.page = false,
            (KeyCode::Enter | KeyCode::Char('e'), Some(Row::App(i))) => self.open_editor(i),
            (KeyCode::Char(' '), Some(Row::App(i))) => self.flip_enabled(i),
            (KeyCode::Char('v'), Some(Row::App(i))) => self.flip_role(i),
            (KeyCode::Enter, Some(Row::Setup(_))) | (KeyCode::Char('o'), _) => {
                return self.onboard_again();
            }
            (KeyCode::Enter, Some(Row::Gitops)) => {
                return self.project_letter(KeyEvent::from(KeyCode::Char('r')));
            }
            (KeyCode::Enter, Some(Row::Env)) => return self.open_env(),
            (KeyCode::Char('r'), _) => return self.project_letter(key),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn open_editor(&mut self, i: usize) {
        let mut ws = self.ws.borrow_mut();
        ws.select_app(i);
        drop(ws);
        self.editor_open = true;
    }

    /// The Env line's Enter: the env tab, on this project's grid.
    fn open_env(&mut self) -> KeyOutcome<Msg> {
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return KeyOutcome::Consumed;
        };
        let env = Self::first_env(&ws, &p);
        ws.jump = Some((env, None));
        ws.side.focus = false;
        ws.side.on_app = false;
        drop(ws);
        self.touch(&p.slug);
        KeyOutcome::Goto(ENV)
    }

    fn render_list(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let order = self.order(&ws);
        let running = running_projects(&ws);
        let title = if self.filtering || !self.filter.is_empty() {
            format!(" projects /{} ", self.filter)
        } else {
            format!(" projects ({}) ", ws.projects.len())
        };
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(if self.page { theme.muted } else { theme.accent }));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let muted = Style::default().fg(theme.muted);
        if ws.projects.is_empty() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled("no projects yet", muted)),
                    Line::from(Span::styled("a adds one (a repo folder)", muted)),
                ]),
                inner,
            );
            return;
        }
        if order.is_empty() {
            f.render_widget(
                Paragraph::new(Span::styled("nothing matches the filter", muted)),
                inner,
            );
            return;
        }
        let h = inner.height as usize;
        let cur = order.iter().position(|i| *i == ws.sel_project).unwrap_or(0);
        let skip = cur.saturating_sub(h.saturating_sub(1));
        let width = inner.width as usize;
        let lines: Vec<Line> = order
            .iter()
            .enumerate()
            .skip(skip)
            .take(h)
            .map(|(pos, pi)| {
                let p = &ws.projects[*pi];
                let mark = if running.contains(&p.slug) {
                    "▶ "
                } else {
                    "  "
                };
                let count = format!(" {}", p.apps.len());
                let name = crate::tui::text::truncate(
                    &p.slug,
                    width.saturating_sub(2 + count.len()).max(1),
                );
                let pad = width.saturating_sub(2 + crate::tui::text::width(&name) + count.len());
                let mut style = Style::default();
                if pos == cur {
                    style = style.bg(theme.selection).add_modifier(Modifier::BOLD);
                }
                Line::from(vec![
                    Span::styled(mark, style.fg(theme.ok)),
                    Span::styled(format!("{name}{}", " ".repeat(pad)), style),
                    Span::styled(count, style.fg(theme.muted)),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }

    /// The Env section's line for `p` in `env`.
    fn summary(&mut self, p: &Project, env: &str) -> String {
        let k = (p.slug.clone(), env.to_string());
        if let Some(s) = self.summaries.get(&k) {
            return s.clone();
        }
        let s = env_summary(&self.ws.borrow(), p, env);
        self.summaries.insert(k, s.clone());
        s
    }

    fn render_page(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let muted = Style::default().fg(theme.muted);
        let Some(p) = self.ws.borrow().project().cloned() else {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Add a project: a on the list (a repo folder; its apps are found in it).",
                        muted,
                    )),
                ]),
                area,
            );
            return;
        };
        let env = Self::first_env(&self.ws.borrow(), &p);
        let summary = self.summary(&p, &env);
        let ws = self.ws.borrow();
        let rows = self.rows(&ws);
        let cur = self.row.min(rows.len().saturating_sub(1));
        let width = area.width as usize;
        let cut = |s: String| crate::tui::text::truncate(&s, width);
        let head = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        let sel = |r: usize| -> Style {
            if self.page && r == cur {
                Style::default().bg(theme.selection)
            } else {
                Style::default()
            }
        };
        let mut lines: Vec<Line> = Vec::new();
        let mut at: Vec<usize> = Vec::new(); // row → line
        let mut ri = 0usize;

        // Title, then what onboarding recorded.
        let running = running_projects(&ws).contains(&p.slug);
        let root = crate::tui::text::truncate_middle(
            &p.root.display().to_string(),
            width.saturating_sub(p.slug.len() + 14).max(8),
        );
        lines.push(Line::from(vec![
            Span::styled(
                p.slug.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {root}{}", if running { "  ▶ running" } else { "" }),
                muted,
            ),
        ]));
        for l in onboarding_lines(&ws, &p, theme) {
            let text: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
            if text.trim().is_empty() {
                continue;
            }
            lines.push(Line::from(Span::styled(cut(text), muted)));
        }
        // 7.1.0: the root Makefile's targets, read with the launch
        // configs (`Configs`); nothing while reading or with none. Run
        // from Pluck, not from here.
        if let Some(Some(m)) = self.configs.make(&p) {
            lines.push(Line::from(Span::styled(cut(make_line(m)), muted)));
        }
        lines.push(Line::from(""));

        // Apps.
        lines.push(Line::from(Span::styled("Apps", head)));
        if p.apps.is_empty() {
            lines.push(Line::from(Span::styled(
                cut("  no apps: r rescans the folder, o onboards it (and imports its launch configs)".into()),
                muted,
            )));
        }
        let id_w = p
            .apps
            .iter()
            .map(|a| crate::tui::text::width(&a.app_id))
            .max()
            .unwrap_or(0)
            .clamp(6, 18);
        for a in &p.apps {
            let port = a.default_port.map(|p| format!(":{p}")).unwrap_or_default();
            let debug = match &a.debug_from {
                Some(c) => format!("debugs via \"{c}\""),
                None if a.debug_kind != crate::model::DebugKind::None => {
                    format!("debug: {}", a.debug_kind)
                }
                None => String::new(),
            };
            let mut text = format!(
                "  {:<id_w$} {:<7} {:<8} {:<6} {:<4}{debug}",
                crate::tui::text::truncate(&a.app_id, id_w),
                a.kind.to_string(),
                a.role.to_string(),
                port,
                if a.enabled { "on" } else { "off" },
            );
            text = cut(text);
            at.push(lines.len());
            let style = if a.enabled {
                sel(ri)
            } else {
                sel(ri).fg(theme.muted)
            };
            lines.push(Line::from(text).style(style));
            ri += 1;
        }

        // Debug setups.
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("Debug setups", head),
            Span::styled("  VS Code launch configs, read only", muted),
        ]));
        let origins = self.configs.origins(&p).unwrap_or_default();
        match self.configs.of(&p) {
            None => lines.push(Line::from(Span::styled(
                "  reading .vscode/launch.json …",
                muted,
            ))),
            Some(cands) if cands.is_empty() => {
                lines.push(Line::from(Span::styled("  none in this project", muted)))
            }
            Some(cands) => {
                let name_w = cands
                    .iter()
                    .map(|c| crate::tui::text::width(&c.name))
                    .max()
                    .unwrap_or(0)
                    .clamp(8, 24);
                for c in cands {
                    let setup_of = p
                        .apps
                        .iter()
                        .find(|a| a.debug_from.as_deref() == Some(c.name.as_str()));
                    let imported = p
                        .apps
                        .iter()
                        .zip(origins.iter())
                        .find(|(_, o)| o.as_deref() == Some(c.name.as_str()))
                        .map(|(a, _)| a.app_id.clone());
                    let what = match (setup_of, &imported, &c.debugs, &c.reason) {
                        (Some(a), _, _, _) => format!("debug setup of {}", a.app_id),
                        (None, Some(app), _, _) => format!("imported as {app}"),
                        (None, None, Some(app), _) => {
                            format!("runs {app}'s program — o folds it in")
                        }
                        (None, None, None, Some(why)) => format!("cannot run: {why}"),
                        (None, None, None, None) => "not imported — o imports it".into(),
                    };
                    at.push(lines.len());
                    lines.push(
                        Line::from(cut(format!(
                            "  {:<name_w$} {:<7} {what}",
                            crate::tui::text::truncate(&c.name, name_w),
                            crate::tui::text::truncate(&c.type_, 7),
                        )))
                        .style(sel(ri)),
                    );
                    ri += 1;
                }
            }
        }

        // Gitops.
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Gitops", head)));
        let (gitops, gitops_hint) = gitops_lines(&ws, &p);
        let mut gitops = gitops.split('\n');
        at.push(lines.len());
        lines.push(
            Line::from(format!(
                "  {}",
                crate::tui::text::truncate_middle(
                    gitops.next().unwrap_or_default(),
                    width.saturating_sub(2)
                )
            ))
            .style(sel(ri)),
        );
        ri += 1;
        for more in gitops {
            lines.push(Line::from(cut(format!("  {more}"))));
        }
        lines.push(Line::from(Span::styled(
            cut(format!("  {gitops_hint}")),
            muted,
        )));

        // Env.
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Env", head)));
        at.push(lines.len());
        lines.push(Line::from(cut(format!("  {summary}"))).style(sel(ri)));
        lines.push(Line::from(Span::styled(
            cut("  Enter opens it in the env tab (3): values, secrets, the master list".into()),
            muted,
        )));
        drop(ws);

        let cur_line = at.get(cur).copied().unwrap_or(0) as u16;
        let scroll = cur_line.saturating_sub(area.height.saturating_sub(3));
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), area);
    }
}

const LIST_ROWS: &[Key] = &[
    k(
        "l, Right, Enter",
        "open",
        "the project's page: apps, debug setups, gitops, env",
    ),
    k("/", "filter", "filter the projects as you type"),
    k("a", "add", "add a project: browse to its repo"),
    k("o", "onboard", "onboard: library, env file, GitHub, gitops"),
    k("e", "alias", "the project's alias"),
    k("d", "remove", "remove the project (asks first)"),
    k(
        "r",
        "rescan",
        "rescan the project (and read its gitops again)",
    ),
];

const FILTER_ROWS: &[Key] = &[
    k(TYPE, "filter", "filter the projects: every word must match"),
    quiet("Backspace", "delete the filter's last character"),
    k("Enter", "keep", "keep the filter, back to the list"),
    k("Esc", "clear", "clear the filter"),
];

const PAGE_ROWS: &[Key] = &[
    k(
        "o",
        "onboard",
        "onboard again: library, GitHub, gitops, debug setups",
    ),
    k(
        "r",
        "rescan",
        "rescan the project (and read its gitops again)",
    ),
    k("h, Left, Esc", "back", "back to the projects list"),
];

const APP_ROWS: &[Key] = &[
    k(
        "Enter, e, l, Right",
        "fields",
        "the app's fields: kind, run, debug, venv, env policy",
    ),
    k("Space", "on/off", "turn the app on or off"),
    k(
        "v",
        "role",
        "service or task (a run profile waits for a task to finish)",
    ),
];

const SETUP_ROWS: &[Key] = &[k(
    "Enter",
    "import",
    "onboard again: import or fold the launch configs",
)];

const GITOPS_ROWS: &[Key] = &[k(
    "Enter",
    "reread",
    "read gitops again (your edits are kept)",
)];

const ENV_ROWS: &[Key] = &[k("Enter", "env tab", "open this project in the env tab")];

/// The projects list.
pub static LIST: Table = Table {
    here: "projects › list",
    parts: &[LIST_ROWS],
};

/// The projects list's filter, being typed.
pub static FILTER: Table = Table {
    here: "projects › filter",
    parts: &[FILTER_ROWS],
};

/// A project's page, on an app.
pub static APP: Table = Table {
    here: "projects › app",
    parts: &[APP_ROWS, PAGE_ROWS],
};

/// A project's page, on a debug setup.
pub static SETUP: Table = Table {
    here: "projects › debug setup",
    parts: &[SETUP_ROWS, PAGE_ROWS],
};

/// A project's page, on its gitops line.
pub static GITOPS: Table = Table {
    here: "projects › gitops",
    parts: &[GITOPS_ROWS, PAGE_ROWS],
};

/// A project's page, on its env line.
pub static ENV_LINE: Table = Table {
    here: "projects › env",
    parts: &[ENV_ROWS, PAGE_ROWS],
};

impl View<Msg> for ProjectsArea {
    fn keys(&self) -> &'static Table {
        if self.filtering {
            return &FILTER;
        }
        if self.editor_open {
            return self.editor.keys();
        }
        if !self.page {
            return &LIST;
        }
        match self.current_row() {
            Some(Row::App(_)) => &APP,
            Some(Row::Setup(_)) => &SETUP,
            Some(Row::Gitops) => &GITOPS,
            Some(Row::Env) => &ENV_LINE,
            None => &LIST,
        }
    }

    fn title(&self) -> &str {
        "projects"
    }

    fn captures_input(&self) -> bool {
        self.filtering || (self.editor_open && self.editor.captures_input())
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.load_launched();
        let slug = self
            .ws
            .borrow()
            .project()
            .map(|p| p.slug.clone())
            .unwrap_or_default();
        let place = [
            ("projects", true),
            ("list", !self.page && !self.editor_open),
            (slug.as_str(), self.page && !self.editor_open),
            ("fields", self.editor_open),
        ];
        let area = legend(f, area, &place, theme);
        let area = {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        let [list, page] = Layout::horizontal([
            Constraint::Length(LIST_WIDTH.min(area.width / 3)),
            Constraint::Min(10),
        ])
        .areas(area);
        self.render_list(f, list, theme);
        let inner = Rect {
            x: page.x + 1,
            width: page.width.saturating_sub(1),
            ..page
        };
        if self.editor_open {
            let ws = self.ws.clone();
            without_notice(&ws, || self.editor.render(f, inner, theme));
        } else {
            self.render_page(f, inner, theme);
            if !self.page {
                dim_cursor(f, inner, theme);
            }
        }
        if self.page || self.editor_open {
            dim_cursor(f, list, theme);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.filtering {
            match key.code {
                KeyCode::Char(c) if plain(&key) => self.filter.push(c),
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.clear();
                }
                _ => {}
            }
            self.keep_selection_listed();
            return KeyOutcome::Consumed;
        }
        if self.editor_open {
            let out = self.editor.on_key(key);
            if matches!(out, KeyOutcome::Pass)
                && (nav(&key) == Some(Nav::Left) || key.code == KeyCode::Esc)
            {
                self.editor_open = false;
                self.summaries.clear();
                return KeyOutcome::Consumed;
            }
            return out;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if self.page {
            self.page_key(key)
        } else {
            self.list_key(key)
        }
    }

    fn on_paste(&mut self, s: &str) -> bool {
        if self.filtering {
            self.filter.push_str(s.trim());
            self.keep_selection_listed();
            return true;
        }
        self.editor_open && self.editor.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.editor.on_log(line)
    }

    fn on_tick(&mut self) {
        self.tab.on_tick();
        self.editor.on_tick();
        self.configs.sweep(std::time::Instant::now());
    }

    fn poll(&mut self) -> bool {
        let mut draw = self.configs.poll();
        if let Some(p) = self.ws.borrow().project().cloned() {
            self.configs.want(&p);
        }
        draw |= self.editor.poll();
        draw
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let mut draw = self.tab.on_msg(msg);
        draw |= self.editor.on_msg(msg);
        match msg {
            Msg::Reload => {
                self.summaries.clear();
                self.configs.clear();
                self.launched_loaded = false;
                if self.ws.borrow().app().is_none() {
                    self.editor_open = false;
                }
                draw = true;
            }
            Msg::Run(_) => draw = true,
            _ => {}
        }
        draw
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.tab
            .take_overlay()
            .or_else(|| self.editor.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<crate::tui::app::SuspendJob<Msg>> {
        self.tab.take_suspend()
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.tab.take_goto()
    }
}

/// The project page's make line (7.1.0): `make: 3 targets (Makefile)`.
pub(crate) fn make_line(m: &crate::detect::make::Makefile) -> String {
    let n = m.targets.len();
    format!(
        "make: {n} target{} ({})",
        if n == 1 { "" } else { "s" },
        m.name()
    )
}
