//! The project-first layout's first screen (`issei --projects`): the
//! projects on the left (most recently used first, `/` filters as you
//! type, a running one marked), the selected project's page on the
//! right with four sections: **Apps** (Enter runs one, `b` debugs it, in
//! the env chosen at the top of the page), **Env** (one line; Enter
//! opens the classic env view right here), **Gitops** (where its envs
//! are read from; `r` reads them again) and **Configs** (its VS Code
//! launch configs: the imported ones with their app, the others with
//! the key that imports them).
//!
//! Nothing here is new behind the screen: the plan is built and checked
//! as the Run tab builds it, started through the same
//! [`super::launch::start_run`]; the project letters (`a o e d r`) are
//! the projects tree's own, handled by an embedded primary
//! [`ProjectTab`]; the env is the classic [`EnvGridView`]. Selection
//! lives in the workspace (`sel_project`, `sel_app`), as in the classic
//! tabs.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::mpsc,
};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    detect::vscode::Candidate,
    launch::{AppRun, AppStatus, LaunchPlan, plan, ports, preflight},
    model::{EnvName, Mode, Project},
    projenv, runnables, storeenv,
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
    Nav, dim_cursor, draft_review::DraftReview, env_grid::EnvGridView, nav, sidebar::ProjectTab,
    step, with_notice,
};

/// Width of the projects list.
const LIST_WIDTH: u16 = 30;

/// The key that debugs the app under the cursor: `b` for *break* (the
/// app starts under its debugger, as Pluck's Shift+Enter starts it).
pub const DEBUG_KEY: char = 'b';

/// The same, but the app waits for a debugger to attach before its
/// first line (`--debug-wait`): for an editor you attach from (VS Code),
/// so an early breakpoint is not run past before you attach.
pub const DEBUG_WAIT_KEY: char = 'B';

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
    /// The env the page runs in (Space / Enter cycles it).
    Env,
    /// An Apps row: an index into [`runnables::rows`].
    App(usize),
    /// The Env section's line.
    Keys,
    /// The Gitops section's line.
    Gitops,
    /// A launch config: an index into the configs read.
    Config(usize),
}

/// The last pre-flight the page ran: Enter again on the same app, env
/// and mode starts it when it had only warnings.
struct Checked {
    slug: String,
    app_id: String,
    env: String,
    mode: Mode,
    wait: bool,
    plan: LaunchPlan,
    findings: Vec<preflight::Finding>,
}

/// A project's launch configs, read on a thread: `(slug, configs)`.
type ConfigsRead = (String, Vec<Candidate>);

pub struct ProjectsView {
    ws: Shared,
    tx: UiSender<Msg>,
    /// The projects tree's bookkeeping (scans, aliases, removal,
    /// gitops reads, the store's outside writes): the primary one.
    tab: ProjectTab,
    /// The classic env view, opened on the page (`env_open`).
    env_view: EnvGridView,
    env_open: bool,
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
    /// Slug → the env its page runs in.
    envs: HashMap<String, String>,
    /// Slug → its launch configs (read once a page is shown).
    configs: HashMap<String, Vec<Candidate>>,
    reading: HashSet<String>,
    read_tx: mpsc::Sender<ConfigsRead>,
    read_rx: mpsc::Receiver<ConfigsRead>,
    checked: Option<Checked>,
    /// The last debug key was `B`: the debugged app waits for its
    /// debugger (`--debug-wait`).
    wait: bool,
    /// `(slug, env)` → the Env section's line.
    summaries: HashMap<(String, String), String>,
}

impl ProjectsView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        let (read_tx, read_rx) = mpsc::channel();
        Self {
            tab: ProjectTab::new(ws.clone(), tx.clone(), Box::new(Blank), true),
            env_view: EnvGridView::new(ws.clone(), tx.clone()),
            ws,
            tx,
            env_open: false,
            page: false,
            filter: String::new(),
            filtering: false,
            touched: Vec::new(),
            launched: HashMap::new(),
            launched_loaded: false,
            row: 0,
            envs: HashMap::new(),
            configs: HashMap::new(),
            reading: HashSet::new(),
            read_tx,
            read_rx,
            checked: None,
            wait: false,
            summaries: HashMap::new(),
        }
    }

    /// The plan the last pre-flight on the page built (Enter starts it
    /// when it had no errors).
    pub fn checked_plan(&self) -> Option<&LaunchPlan> {
        self.checked.as_ref().map(|c| &c.plan)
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

    /// The env names a project's page offers, in the one env order.
    fn env_names(ws: &Workspace, p: &Project) -> Vec<String> {
        if storeenv::from_store(&ws.db, p)
            && let Some(id) = p.id
            && let Ok(names) = projenv::env_names(&ws.db, &ws.cfg, id)
            && !names.is_empty()
        {
            return names;
        }
        projenv::order_envs(
            &ws.cfg.gitops.env_order,
            EnvName::ALL.iter().map(|e| e.to_string()),
        )
    }

    /// The env the page of `p` runs in.
    fn env_of(&self, ws: &Workspace, p: &Project) -> String {
        let names = Self::env_names(ws, p);
        match self.envs.get(&p.slug) {
            Some(e) if names.contains(e) => e.clone(),
            _ => names.first().cloned().unwrap_or_else(|| "local".into()),
        }
    }

    /// The selected project's launch configs and which app each stored
    /// app came from (`None` while they are being read).
    fn origins(&self, p: &Project) -> Option<Vec<Option<String>>> {
        self.configs.get(&p.slug).map(|c| runnables::origins(p, c))
    }

    /// Read the selected project's launch configs on a thread, once.
    fn read_configs(&mut self) {
        let Some(p) = self.ws.borrow().project().cloned() else {
            return;
        };
        if self.configs.contains_key(&p.slug) || self.reading.contains(&p.slug) {
            return;
        }
        self.reading.insert(p.slug.clone());
        let tx = self.read_tx.clone();
        std::thread::spawn(move || {
            let root = std::fs::canonicalize(&p.root).unwrap_or(p.root.clone());
            let (cands, _notes) = crate::detect::vscode::read(&root, &p.apps);
            let _ = tx.send((p.slug, cands));
        });
    }

    /// The selected project's page rows.
    fn rows(&self, ws: &Workspace) -> Vec<Row> {
        let Some(p) = ws.project() else {
            return Vec::new();
        };
        let origins = self.origins(p);
        let n = runnables::rows(p, origins.as_deref()).len();
        let mut rows = vec![Row::Env];
        rows.extend((0..n).map(Row::App));
        rows.push(Row::Keys);
        rows.push(Row::Gitops);
        if let Some(c) = self.configs.get(&p.slug) {
            rows.extend((0..c.len()).map(Row::Config));
        }
        rows
    }

    fn current_row(&self) -> Option<Row> {
        let ws = self.ws.borrow();
        let rows = self.rows(&ws);
        rows.get(self.row.min(rows.len().saturating_sub(1)))
            .copied()
    }

    /// Open the env view on the page for the app under the cursor (or
    /// the project's first).
    fn open_env(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let rows = self.rows(&ws);
        if let Some(Row::App(i)) = rows.get(self.row) {
            let origins = self.origins(&p);
            if let Some(r) = runnables::rows(&p, origins.as_deref()).get(*i) {
                ws.select_app(r.run);
            }
        }
        ws.side.focus = false;
        drop(ws);
        self.env_open = true;
        self.page = true;
    }

    /// `v` on an Apps row: flip its role, service ↔ task (both apps of a
    /// folder + launch.json row: they run the same program). A run
    /// profile waits for a task to finish before the next app; a
    /// service is up once its port listens.
    fn flip_role(&mut self, i: usize) {
        use crate::model::AppRole;
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let origins = self.origins(&p);
        let Some(r) = runnables::rows(&p, origins.as_deref()).get(i).cloned() else {
            return;
        };
        let role = match p.apps[r.run].role {
            AppRole::Service => AppRole::Task,
            AppRole::Task => AppRole::Service,
        };
        let mut err = None;
        for idx in [r.run, r.debug] {
            let mut a = p.apps[idx].clone();
            if a.role == role {
                continue;
            }
            a.role = role;
            if let Err(e) = ws.db.update_app(&a) {
                err = Some(e.to_string());
            }
        }
        match err {
            Some(e) => ws.error(e),
            None => ws.notice(format!("{}: {role}", p.apps[r.run].app_id)),
        }
        let _ = ws.reload();
    }

    /// A project letter (`a o e d r`): the projects tree's own action
    /// on the selected project.
    fn project_letter(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        {
            let mut ws = self.ws.borrow_mut();
            ws.side.focus = true;
            ws.side.on_app = false;
        }
        let out = self.tab.on_key(key);
        let mut ws = self.ws.borrow_mut();
        ws.side.focus = false;
        drop(ws);
        // A rescan or a removal may change the apps and the configs.
        self.summaries.clear();
        if key.code == KeyCode::Char('r')
            && let Some(slug) = self.ws.borrow().project().map(|p| p.slug.clone())
        {
            self.configs.remove(&slug);
        }
        out
    }

    /// Enter / `b` on an Apps row: check the plan for that app in the
    /// page's env; start it when the check is clean, or when this is
    /// the second press on a check with warnings only.
    fn launch(&mut self, i: usize, mode: Mode) -> KeyOutcome<Msg> {
        let ws = self.ws.borrow();
        let Some(p) = ws.project().cloned() else {
            return KeyOutcome::Consumed;
        };
        let origins = self.origins(&p);
        let Some(r) = runnables::rows(&p, origins.as_deref()).get(i).cloned() else {
            return KeyOutcome::Consumed;
        };
        let idx = if mode == Mode::Debug { r.debug } else { r.run };
        let app_id = p.apps[idx].app_id.clone();
        let env = self.env_of(&ws, &p);
        let wait = self.wait && mode == Mode::Debug;
        drop(ws);
        let again = self.checked.as_ref().is_some_and(|c| {
            c.slug == p.slug
                && c.app_id == app_id
                && c.env == env
                && c.mode == mode
                && c.wait == wait
        });
        if again
            && let Some(c) = &self.checked
            && !preflight::has_errors(&c.findings)
        {
            let plan = c.plan.clone();
            return self.start(&p.slug, plan, &env, mode);
        }
        let (env_name, db_env) = env_choice(&self.ws.borrow(), &p, &env);
        let checked = check(
            &self.ws.borrow(),
            &[(p.slug.clone(), vec![app_id.clone()])],
            env_name,
            mode,
            plan::Opts {
                db_env,
                debug_wait: wait,
                ..plan::Opts::default()
            },
        );
        match checked {
            Err(e) => {
                self.checked = None;
                self.ws.borrow_mut().error(format!("{app_id}: {e:#}"));
                KeyOutcome::Consumed
            }
            Ok((plan, findings)) => {
                let errors = findings
                    .iter()
                    .filter(|f| f.level == preflight::Level::Error)
                    .count();
                let warnings = findings
                    .iter()
                    .filter(|f| f.level == preflight::Level::Warn)
                    .count();
                self.checked = Some(Checked {
                    slug: p.slug.clone(),
                    app_id: app_id.clone(),
                    env: env.clone(),
                    mode,
                    wait,
                    plan: plan.clone(),
                    findings,
                });
                let mut ws = self.ws.borrow_mut();
                if errors > 0 {
                    ws.error(format!(
                        "pre-flight: {errors} error(s) — {app_id} is not started (below)"
                    ));
                    KeyOutcome::Consumed
                } else if warnings > 0 {
                    let key = match (mode, wait) {
                        (Mode::Debug, true) => "B",
                        (Mode::Debug, false) => "b",
                        _ => "Enter",
                    };
                    ws.notice(format!(
                        "pre-flight: {warnings} warning(s) — {key} again to start anyway"
                    ));
                    KeyOutcome::Consumed
                } else {
                    drop(ws);
                    self.start(&p.slug, plan, &env, mode)
                }
            }
        }
    }

    fn start(&mut self, slug: &str, plan: LaunchPlan, env: &str, mode: Mode) -> KeyOutcome<Msg> {
        let mut ws = self.ws.borrow_mut();
        match super::launch::start_run(&mut ws, plan) {
            Ok(n) => {
                ws.notice(format!("launching {n} app(s) ({env}, {mode})"));
                drop(ws);
                self.checked = None;
                self.touch(slug);
                KeyOutcome::Goto(super::RUNNING)
            }
            Err(super::launch::NotStarted::Active) => {
                ws.error("a run is active — stop it on the running screen first (3, x)");
                KeyOutcome::Consumed
            }
            Err(super::launch::NotStarted::NoEngine) => {
                ws.error("the launch engine is not running");
                KeyOutcome::Consumed
            }
        }
    }

    fn cycle_env(&mut self) {
        let ws = self.ws.borrow();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let names = Self::env_names(&ws, &p);
        let cur = self.env_of(&ws, &p);
        drop(ws);
        let i = names.iter().position(|n| *n == cur).unwrap_or(0);
        if let Some(next) = names.get((i + 1) % names.len().max(1)) {
            self.envs.insert(p.slug.clone(), next.clone());
        }
        self.checked = None;
    }

    fn list_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Right => self.page = true,
                Nav::Left => return KeyOutcome::Pass,
                nv => {
                    let mut ws = self.ws.borrow_mut();
                    let order = self.order(&ws);
                    let cur = order.iter().position(|i| *i == ws.sel_project).unwrap_or(0);
                    if let Some(next) = step(cur, order.len(), nv)
                        && let Some(pi) = order.get(next)
                    {
                        if *pi != ws.sel_project {
                            self.row = 0;
                            self.checked = None;
                        }
                        ws.select_project(*pi);
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Enter => self.page = true,
            KeyCode::Char('/') => {
                self.filtering = true;
            }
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
                    if self.current_row() == Some(Row::Keys) {
                        self.open_env();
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
            (KeyCode::Enter | KeyCode::Char(' '), Some(Row::Env)) => self.cycle_env(),
            (KeyCode::Enter, Some(Row::App(i))) => return self.launch(i, Mode::Run),
            (KeyCode::Char(DEBUG_KEY), Some(Row::App(i))) => {
                self.wait = false;
                return self.launch(i, Mode::Debug);
            }
            (KeyCode::Char(DEBUG_WAIT_KEY), Some(Row::App(i))) => {
                self.wait = true;
                return self.launch(i, Mode::Debug);
            }
            (KeyCode::Enter | KeyCode::Char('e'), Some(Row::Keys)) => self.open_env(),
            (KeyCode::Char('e'), Some(Row::App(_))) => self.open_env(),
            (KeyCode::Char('v'), Some(Row::App(i))) => self.flip_role(i),
            (KeyCode::Enter, Some(Row::Gitops)) => {
                return self.project_letter(KeyEvent::from(KeyCode::Char('r')));
            }
            (KeyCode::Enter, Some(Row::Config(_))) | (KeyCode::Char('o'), _) => {
                let Some(p) = self.ws.borrow().project().cloned() else {
                    return KeyOutcome::Consumed;
                };
                self.configs.remove(&p.slug);
                return KeyOutcome::Overlay(Box::new(DraftReview::stored(
                    p,
                    self.ws.clone(),
                    self.tx.clone(),
                )));
            }
            (KeyCode::Char('r'), _) => return self.project_letter(key),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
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
        if ws.projects.is_empty() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        "no projects yet",
                        Style::default().fg(theme.muted),
                    )),
                    Line::from(Span::styled(
                        "a adds one (a repo folder)",
                        Style::default().fg(theme.muted),
                    )),
                ]),
                inner,
            );
            return;
        }
        if order.is_empty() {
            f.render_widget(
                Paragraph::new(Span::styled(
                    "nothing matches the filter",
                    Style::default().fg(theme.muted),
                )),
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
        let Some(p) = self.ws.borrow().project().cloned() else {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "  Add a project: a on the list (a repo folder; its apps are found in it).",
                        Style::default().fg(theme.muted),
                    )),
                ]),
                area,
            );
            return;
        };
        let env = self.env_of(&self.ws.borrow(), &p);
        let summary = self.summary(&p, &env);
        let ws = self.ws.borrow();
        let rows = self.rows(&ws);
        let cur = self.row.min(rows.len().saturating_sub(1));
        let origins = self.origins(&p);
        let runnables = runnables::rows(&p, origins.as_deref());
        let muted = Style::default().fg(theme.muted);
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

        // Title and env.
        let running = running_projects(&ws).contains(&p.slug);
        lines.push(Line::from(vec![
            Span::styled(
                p.slug.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  {}{}",
                    crate::tui::text::truncate_middle(&p.root.display().to_string(), 60),
                    if running { "  ▶ running" } else { "" }
                ),
                muted,
            ),
        ]));
        let names = Self::env_names(&ws, &p);
        let mut spans = vec![Span::raw("env  ")];
        for n in &names {
            if *n == env {
                spans.push(Span::styled(
                    format!("[{n}]"),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                spans.push(Span::styled(format!(" {n} "), muted));
            }
            spans.push(Span::raw(" "));
        }
        at.push(lines.len());
        lines.push(Line::from(spans).style(sel(ri)));
        ri += 1;
        lines.push(Line::from(Span::styled(
            "     Space / Enter: the next env — what Enter and b run in",
            muted,
        )));
        lines.push(Line::from(""));

        // Apps.
        lines.push(Line::from(Span::styled("Apps", head)));
        if p.apps.is_empty() {
            lines.push(Line::from(Span::styled(
                "  nothing to run here yet: r rescans the folder for apps, o onboards it (and imports its launch configs)",
                muted,
            )));
        }
        for r in &runnables {
            let a = &p.apps[r.run];
            let state = app_run(&ws, &p.slug, &a.app_id)
                .or_else(|| app_run(&ws, &p.slug, &p.apps[r.debug].app_id))
                .map(state_text)
                .unwrap_or_else(|| ("·", "stopped".into(), theme.muted));
            // The port Enter's app uses; on a folder + launch.json row
            // whose config is set to another port, that one too, marked
            // `b` (never a port the key would not use; a config with no
            // port of its own is the same program on its own default).
            let run_port = a.default_port;
            let debug_port = p.apps[r.debug].default_port;
            let port = match (run_port, debug_port) {
                (rp, Some(dp)) if r.debug != r.run && rp != Some(dp) => format!(
                    "{} b:{dp}",
                    rp.map(|p| format!(":{p}")).unwrap_or_else(|| "-".into()),
                ),
                (rp, _) => rp.map(|p| format!(":{p}")).unwrap_or_default(),
            };
            let label = r.label();
            at.push(lines.len());
            lines.push(
                Line::from(vec![
                    Span::raw(format!(
                        "  {:<18} ",
                        crate::tui::text::truncate(&a.app_id, 18)
                    )),
                    Span::styled(format!("{:<7} ", a.kind.to_string()), muted),
                    Span::raw(format!("{port:<7} ")),
                    Span::styled(
                        format!("{} {:<10} ", state.0, state.1),
                        Style::default().fg(state.2),
                    ),
                    Span::styled(label, muted),
                    // A service is the usual thing to run; a task (run
                    // to its end, waited for in a profile) says so.
                    Span::styled(
                        if a.role == crate::model::AppRole::Task {
                            "  [task]"
                        } else {
                            ""
                        },
                        muted,
                    ),
                ])
                .style(sel(ri)),
            );
            ri += 1;
        }
        if !p.apps.is_empty() {
            lines.push(Line::from(Span::styled(
                format!(
                    "  Enter runs, {DEBUG_KEY} debugs (in {env}), {DEBUG_WAIT_KEY} debugs waiting for an attach; e: its env; v: service / task"
                ),
                muted,
            )));
        }
        // Each folder + launch.json row: what each key runs, on which
        // port (the running screen shows the one it got).
        for r in runnables.iter().filter(|r| r.debug != r.run) {
            let Some(with) = &r.debugs_with else {
                continue;
            };
            let on = |i: usize| {
                p.apps[i]
                    .default_port
                    .map(|p| format!(" :{p}"))
                    .unwrap_or_default()
            };
            lines.push(Line::from(Span::styled(
                format!(
                    "  {}: Enter runs{} (folder); {DEBUG_KEY} debugs{} via \"{with}\"",
                    p.apps[r.run].app_id,
                    on(r.run),
                    on(r.debug),
                ),
                muted,
            )));
        }
        if let Some(c) = self.checked.as_ref().filter(|c| c.slug == p.slug) {
            lines.push(Line::from(Span::styled(
                format!("  pre-flight for {} ({}, {}):", c.app_id, c.env, c.mode),
                muted,
            )));
            if c.findings.is_empty() {
                lines.push(Line::from(Span::styled(
                    "    clean",
                    Style::default().fg(theme.ok),
                )));
            }
            for x in &c.findings {
                let (tag, color) = match x.level {
                    preflight::Level::Error => ("error", theme.error),
                    preflight::Level::Warn => ("warn ", theme.warn),
                    preflight::Level::Info => ("info ", theme.muted),
                };
                let width = area.width.saturating_sub(12) as usize;
                for (j, l) in super::wrap_words(&x.text, width).into_iter().enumerate() {
                    lines.push(Line::from(vec![
                        Span::styled(
                            if j == 0 {
                                format!("    {tag} ")
                            } else {
                                "          ".into()
                            },
                            Style::default().fg(color),
                        ),
                        Span::raw(l),
                    ]));
                }
            }
        }
        lines.push(Line::from(""));

        // Env.
        lines.push(Line::from(Span::styled("Env", head)));
        at.push(lines.len());
        lines.push(Line::from(format!("  {summary}")).style(sel(ri)));
        ri += 1;
        lines.push(Line::from(Span::styled(
            "  Enter opens the env (edit values, E/A in your editor, I imports a file)",
            muted,
        )));
        lines.push(Line::from(""));

        // Gitops.
        lines.push(Line::from(Span::styled("Gitops", head)));
        let (gitops, gitops_hint) = gitops_lines(&ws, &p);
        let width = area.width.saturating_sub(4) as usize;
        let mut gitops = gitops.split('\n');
        at.push(lines.len());
        lines.push(
            Line::from(format!(
                "  {}",
                crate::tui::text::truncate_middle(gitops.next().unwrap_or_default(), width)
            ))
            .style(sel(ri)),
        );
        for more in gitops {
            lines.push(Line::from(format!(
                "  {}",
                crate::tui::text::truncate(more, width)
            )));
        }
        ri += 1;
        lines.push(Line::from(Span::styled(format!("  {gitops_hint}"), muted)));
        lines.push(Line::from(""));

        // Configs.
        lines.push(Line::from(Span::styled("Configs", head)));
        match self.configs.get(&p.slug) {
            None => lines.push(Line::from(Span::styled(
                "  reading .vscode/launch.json …",
                muted,
            ))),
            Some(cands) if cands.is_empty() => lines.push(Line::from(Span::styled(
                "  no VS Code launch configs in this project",
                muted,
            ))),
            Some(cands) => {
                let origins = origins.clone().unwrap_or_default();
                for c in cands {
                    let imported = p
                        .apps
                        .iter()
                        .zip(origins.iter())
                        .find(|(_, o)| o.as_deref() == Some(c.name.as_str()))
                        .map(|(a, _)| a.app_id.clone());
                    let what = match (&imported, &c.reason) {
                        (Some(app), _) => format!("imported as {app}"),
                        (None, Some(why)) => format!("cannot run: {why}"),
                        (None, None) => "not imported — o imports it".into(),
                    };
                    at.push(lines.len());
                    lines.push(
                        Line::from(vec![
                            Span::raw(format!(
                                "  {:<24} ",
                                crate::tui::text::truncate(&c.name, 24)
                            )),
                            Span::styled(format!("{:<8} ", c.type_), muted),
                            Span::raw(what),
                        ])
                        .style(sel(ri)),
                    );
                    ri += 1;
                }
                lines.push(Line::from(Span::styled(
                    "  o onboards the project again and lists its launch configs to import",
                    muted,
                )));
            }
        }
        drop(ws);

        let cur_line = at.get(cur).copied().unwrap_or(0) as u16;
        let scroll = cur_line.saturating_sub(area.height.saturating_sub(3));
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), area);
    }
}

/// `slug` of every project with an app in the active run.
fn running_projects(ws: &Workspace) -> HashSet<String> {
    let mut out = HashSet::new();
    let (Some(run), Some(plan)) = (&ws.run, &ws.last_plan) else {
        return out;
    };
    if !run.is_active() {
        return out;
    }
    for a in &plan.apps {
        out.insert(a.project_slug.clone());
    }
    out
}

/// The run's state of `slug`'s app `app_id`, if it is in the last run.
pub(crate) fn app_run<'a>(ws: &'a Workspace, slug: &str, app_id: &str) -> Option<&'a AppRun> {
    let (run, plan) = (ws.run.as_ref()?, ws.last_plan.as_ref()?);
    let id = plan
        .apps
        .iter()
        .find(|a| {
            a.project_slug == slug && (a.app_id == app_id || a.app_id == format!("{slug}/{app_id}"))
        })?
        .app_id
        .clone();
    run.apps.iter().find(|a| a.app_id == id)
}

/// A run state as `(glyph, words, colour)`.
fn state_text(a: &AppRun) -> (&'static str, String, ratatui::style::Color) {
    let t = Theme::default();
    match &a.status {
        AppStatus::Pending => ("·", "waiting".into(), t.muted),
        AppStatus::Building => ("⚙", "building".into(), t.warn),
        AppStatus::Starting => ("…", "starting".into(), t.warn),
        AppStatus::Ready => ("●", "up".into(), t.ok),
        AppStatus::Done => ("✓", "done".into(), t.ok),
        AppStatus::Exited(_) => ("○", "exited".into(), t.muted),
        AppStatus::Failed(_) => ("✗", "failed".into(), t.error),
    }
}

/// The env the page's `env` name launches in: a store project's names
/// map to local / its dev / qa / prod env, any other stored name is that
/// store env (`--db-env`); other projects' names are the four envs.
pub(crate) fn env_choice(ws: &Workspace, p: &Project, env: &str) -> (EnvName, Option<String>) {
    if storeenv::from_store(&ws.db, p)
        && let Some(id) = p.id
        && let Ok(Some(o)) = ws.db.onboarding(id)
    {
        let layout = projenv::layout_for(&ws.cfg, &o);
        for e in EnvName::ALL {
            if projenv::launch_env_name(&layout, e, &p.slug).is_ok_and(|n| n == env) {
                return (e, None);
            }
        }
        return (EnvName::Dev, Some(env.to_string()));
    }
    (env.parse().unwrap_or(EnvName::Local), None)
}

/// Build and pre-flight the plan for `sel` (`(slug, app ids)`), exactly
/// as the Run tab does: the same [`plan::build_many_opts`], the same
/// [`preflight::check`].
pub(crate) fn check(
    ws: &Workspace,
    sel: &[(String, Vec<String>)],
    env: EnvName,
    mode: Mode,
    opts: plan::Opts,
) -> anyhow::Result<(LaunchPlan, Vec<preflight::Finding>)> {
    let mut picked: Vec<(&Project, &[String])> = Vec::new();
    for (slug, ids) in sel {
        let p = ws
            .projects
            .iter()
            .find(|p| p.slug == *slug)
            .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
        picked.push((p, ids.as_slice()));
    }
    let plan = plan::build_many_opts(&ws.db, &ws.cfg, &picked, env, mode, &opts, &ports::is_free)?;
    let findings = preflight::check(&plan, &ports::is_free);
    Ok((plan, findings))
}

/// `42 keys · 6 secrets · 3 missing for xq1`.
fn env_summary(ws: &Workspace, p: &Project, env: &str) -> String {
    if storeenv::from_store(&ws.db, p) {
        let g = storeenv::grid(&ws.db, &ws.cfg, p, None);
        let Some(col) = g.col(env) else {
            return format!("{} keys · {env} has none", g.keys.len());
        };
        let secrets = g.cells.iter().filter(|r| r[col].secret).count();
        let needs = g.cells.iter().filter(|r| r[col].needs_value).count();
        let missing = g
            .missing
            .iter()
            .find(|m| m.env == env)
            .map(|m| m.missing)
            .unwrap_or(0)
            .max(needs);
        return format!(
            "{} keys · {secrets} secret{} · {missing} missing for {env}",
            g.keys.len(),
            if secrets == 1 { "" } else { "s" }
        );
    }
    let Ok(e) = env.parse::<EnvName>() else {
        return String::new();
    };
    let mut keys: Vec<String> = Vec::new();
    let mut secrets = 0;
    let mut missing = 0;
    for a in &p.apps {
        let Some(id) = a.id else { continue };
        let vars = ws.db.env_list(id, e).unwrap_or_default();
        for v in &vars {
            if !keys.contains(&v.key) {
                keys.push(v.key.clone());
                if v.secret || crate::envfile::is_secret_key(&v.key) {
                    secrets += 1;
                }
            }
        }
        missing += a
            .required_keys
            .iter()
            .filter(|k| !vars.iter().any(|v| v.key == **k && !v.value.is_empty()))
            .count();
    }
    format!(
        "{} keys · {secrets} secret{} · {missing} missing for {env}",
        keys.len(),
        if secrets == 1 { "" } else { "s" }
    )
}

/// The Gitops section: where the envs come from, and what to press.
fn gitops_lines(ws: &Workspace, p: &Project) -> (String, String) {
    let o = p.id.and_then(|id| ws.db.onboarding(id).ok().flatten());
    match o {
        Some(o) if !o.library && o.gitops().is_some() => {
            let envs =
                p.id.and_then(|id| projenv::env_names(&ws.db, &ws.cfg, id).ok())
                    .unwrap_or_default();
            let read = o
                .refreshed_at
                .clone()
                .unwrap_or_else(|| o.onboarded_at.clone());
            (
                format!(
                    "{}\nenvs {} · last read {read}",
                    o.gitops_text().unwrap_or_default(),
                    if envs.is_empty() {
                        "no envs".into()
                    } else {
                        envs.join(", ")
                    }
                ),
                "Enter / r reads the gitops folder again (your edits are kept)".into(),
            )
        }
        Some(o) if o.library => (
            "a library: no envs of its own".into(),
            "o onboards it again".into(),
        ),
        _ => (
            "no gitops folder".into(),
            "o onboards it: library, GitHub, the gitops folder its envs come from".into(),
        ),
    }
}

impl View<Msg> for ProjectsView {
    fn title(&self) -> &str {
        "projects"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.filtering {
            return vec![("type", "filter"), ("Enter", "keep"), ("Esc", "clear")];
        }
        if self.env_open {
            let mut h = self.env_view.hints();
            h.push(("h / Esc", "back to the page"));
            return h;
        }
        if !self.page {
            return vec![
                ("j/k", "project"),
                ("l / Enter", "its page"),
                ("/", "filter"),
                ("a", "add"),
                ("o", "onboard"),
                ("e", "alias"),
                ("d", "remove"),
                ("r", "rescan (and gitops)"),
            ];
        }
        let mut h = vec![("j/k", "row")];
        match self.current_row() {
            Some(Row::Env) => h.push(("Space / Enter", "next env")),
            Some(Row::App(_)) => {
                h.push(("Enter", "run"));
                h.push(("b", "debug (b = break: starts under its debugger)"));
                h.push((
                    "B",
                    "debug, waiting for your editor to attach first (VS Code: early breakpoints)",
                ));
                h.push(("e", "its env"));
                h.push((
                    "v",
                    "service / task (a run profile waits for a task to finish)",
                ));
            }
            Some(Row::Keys) => h.push(("Enter / e", "open the env")),
            Some(Row::Gitops) => h.push(("Enter / r", "read gitops again")),
            Some(Row::Config(_)) => h.push(("o / Enter", "import launch configs")),
            None => {}
        }
        h.push(("r", "rescan"));
        h.push(("o", "onboard"));
        h.push(("h / Esc", "back to the list"));
        h
    }

    fn captures_input(&self) -> bool {
        self.filtering || (self.env_open && self.env_view.captures_input())
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.load_launched();
        // The env view hosted on the page draws the notice in its own
        // pane (its bottom row); drawn here too, it took a second row
        // off that pane and its border ended above the list's. So: the
        // page draws it across both panes, except while the env view is
        // open, when the list ends above the env view's notice row.
        let area = if self.env_open {
            area
        } else {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        let [list, page] = Layout::horizontal([
            Constraint::Length(LIST_WIDTH.min(area.width / 3)),
            Constraint::Min(10),
        ])
        .areas(area);
        let list = if self.env_open {
            super::above_notice(list, &self.ws.borrow())
        } else {
            list
        };
        self.render_list(f, list, theme);
        if self.env_open {
            let [top, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(page);
            let slug = self
                .ws
                .borrow()
                .project()
                .map(|p| p.slug.clone())
                .unwrap_or_default();
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(" env of {slug} — h / Esc back to its page"),
                    Style::default().fg(theme.muted),
                ))),
                top,
            );
            self.env_view.render(f, rest, theme);
        } else {
            let inner = Rect {
                x: page.x + 1,
                width: page.width.saturating_sub(1),
                ..page
            };
            self.render_page(f, inner, theme);
            if !self.page {
                dim_cursor(f, inner, theme);
            }
        }
        if self.page {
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
        if self.env_open {
            let out = self.env_view.on_key(key);
            if matches!(out, KeyOutcome::Pass)
                && (nav(&key) == Some(Nav::Left) || key.code == KeyCode::Esc)
            {
                self.env_open = false;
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
        self.env_open && self.env_view.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.env_view.on_log(line)
    }

    fn on_tick(&mut self) {
        self.tab.on_tick();
        self.env_view.on_tick();
    }

    fn poll(&mut self) -> bool {
        let mut draw = self.env_view.poll();
        while let Ok((slug, cands)) = self.read_rx.try_recv() {
            self.reading.remove(&slug);
            self.configs.insert(slug, cands);
            draw = true;
        }
        self.read_configs();
        // Lint's Enter: the env cell it names, opened on the page.
        if self.ws.borrow().jump.is_some() && !self.env_open {
            self.env_open = true;
            self.page = true;
            draw = true;
        }
        draw
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let mut draw = self.tab.on_msg(msg);
        draw |= self.env_view.on_msg(msg);
        match msg {
            Msg::Reload => {
                self.summaries.clear();
                self.configs.clear();
                self.launched_loaded = false;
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
            .or_else(|| self.env_view.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<crate::tui::app::SuspendJob<Msg>> {
        self.env_view.take_suspend()
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.tab.take_goto().or_else(|| self.env_view.take_goto())
    }
}
