//! The run profiles, as the run tab (2) hosts them at its top: the
//! saved profiles on the left (name, env, mode, apps), the selected
//! one's apps (of any project) on the right. Enter on a profile starts
//! all its apps in its order and its mode, `b` debugs them all; Space
//! cycles its env and `m` its mode (run → debug → test), both saved with
//! it, so `issei launch --profile` and Pluck start it the same way; `a` /
//! `e` / `d` create, rename and delete a profile (on the list) or add /
//! remove an app (on its apps, `l`), where Enter / `b` run / debug that
//! app alone. The one-app profiles made for every app are not listed
//! (6.0.0; `issei launch --profile` still takes them).
//!
//! The profiles are `issei launch --profile`'s, stored as before
//! (`db::profiles`): a rename is a save under the new name and a delete
//! of the old one. The plan is built, checked and started as every TUI
//! launch is ([`super::projects::check`], [`super::projects::start_run`]):
//! one key starts it; a pre-flight error refuses (said, and listed
//! under the apps), a warning is said and starts all the same.

use crate::tui::keys::{Key, Table, k};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    launch::{AppStatus, LaunchPlan, plan, preflight},
    model::{EnvName, Mode, Profile, Project},
    projenv, storeenv,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        theme::Theme,
        widgets::{Confirm, Picker, Prompt, plain},
        workspace::{Shared, Workspace},
    },
};

use super::{
    Nav, dim_cursor, nav,
    projects::{DEBUG_KEY, NotStarted, app_run, check, findings_line, start_run},
    step, with_notice,
};

/// What a dialog of this screen answered (read in `poll`: the dialogs
/// post no message, so no other view sees them).
enum Answer {
    /// The name of a new profile: its apps are asked next.
    NewName(String),
    /// A new profile's apps (indices into [`all_apps`]).
    NewApps(String, Vec<usize>),
    Rename {
        from: String,
        to: String,
    },
    Delete(String),
    /// Apps to add to a profile (indices into [`all_apps`]).
    AddApps(String, Vec<usize>),
    RemoveApp(String, usize),
}

/// The last pre-flight, shown under the apps.
struct Checked {
    what: (String, Option<usize>, String, Mode),
    plan: LaunchPlan,
    findings: Vec<preflight::Finding>,
}

pub struct ProfilesView {
    ws: Shared,
    tx: UiSender<Msg>,
    profiles: Vec<Profile>,
    loaded: bool,
    sel: usize,
    /// `true`: the keyboard is on the apps, else on the list.
    pane: bool,
    /// The apps pane's row: 0 = the env, then one per app.
    row: usize,
    /// Profile name → the env its apps start in.
    envs: HashMap<String, String>,
    checked: Option<Checked>,
    answer: Rc<RefCell<Option<Answer>>>,
    pending: Option<Box<dyn View<Msg>>>,
}

/// Every stored app as `(slug, app id)`, for the add pickers.
fn all_apps(ws: &Workspace) -> Vec<(String, String)> {
    ws.projects
        .iter()
        .flat_map(|p| p.apps.iter().map(|a| (p.slug.clone(), a.app_id.clone())))
        .collect()
}

/// A profile's apps grouped by project, in its order.
fn selection(apps: &[(String, String)]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (slug, app) in apps {
        match out.iter_mut().find(|(s, _)| s == slug) {
            Some((_, ids)) => ids.push(app.clone()),
            None => out.push((slug.clone(), vec![app.clone()])),
        }
    }
    out
}

impl ProfilesView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            profiles: Vec::new(),
            loaded: false,
            sel: 0,
            pane: false,
            row: 0,
            envs: HashMap::new(),
            checked: None,
            answer: Rc::new(RefCell::new(None)),
            pending: None,
        }
    }

    fn load(&mut self) {
        if !self.loaded {
            self.loaded = true;
            self.profiles = self
                .ws
                .borrow()
                .db
                .list_profiles()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| !p.default)
                .collect();
            self.sel = self.sel.min(self.profiles.len().saturating_sub(1));
            // The env chosen for a profile that is gone goes with it.
            let names: std::collections::HashSet<&str> =
                self.profiles.iter().map(|p| p.name.as_str()).collect();
            self.envs.retain(|name, _| names.contains(name.as_str()));
        }
    }

    fn reload(&mut self) {
        self.loaded = false;
        self.load();
    }

    fn profile(&self) -> Option<&Profile> {
        self.profiles.get(self.sel)
    }

    fn select_named(&mut self, name: &str) {
        if let Some(i) = self
            .profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name))
        {
            self.sel = i;
        }
    }

    /// The store projects among a profile's (their envs are the ones
    /// offered), and every project of it.
    fn projects_of<'a>(ws: &'a Workspace, p: &Profile) -> Vec<&'a Project> {
        let mut out: Vec<&Project> = Vec::new();
        for (slug, _) in &p.apps {
            if let Some(pr) = ws.projects.iter().find(|x| x.slug == *slug)
                && !out.iter().any(|x| x.slug == pr.slug)
            {
                out.push(pr);
            }
        }
        out
    }

    /// The env names a profile can start in, in the one env order: its
    /// store projects' environments, else the four envs.
    fn env_names(ws: &Workspace, p: &Profile) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for pr in Self::projects_of(ws, p) {
            if storeenv::from_store(&ws.db, pr)
                && let Some(id) = pr.id
            {
                for n in projenv::env_names(&ws.db, &ws.cfg, id).unwrap_or_default() {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
            }
        }
        if names.is_empty() {
            names = EnvName::ALL.iter().map(|e| e.to_string()).collect();
        }
        projenv::order_envs(&ws.cfg.gitops.env_order, names)
    }

    /// The profile's stored env as its store projects name it.
    fn stored_env_name(ws: &Workspace, p: &Profile) -> String {
        // Stored by its real name (6.0.0).
        if let Some(d) = &p.db_env {
            return d.clone();
        }
        for pr in Self::projects_of(ws, p) {
            if storeenv::from_store(&ws.db, pr)
                && let Some(id) = pr.id
                && let Ok(Some(o)) = ws.db.onboarding(id)
                && let Ok(n) =
                    projenv::launch_env_name(&projenv::layout_for(&ws.cfg, &o), p.env, &pr.slug)
            {
                return n;
            }
        }
        p.env.to_string()
    }

    fn env_of(&self, ws: &Workspace, p: &Profile) -> String {
        let names = Self::env_names(ws, p);
        match self.envs.get(&p.name) {
            Some(e) if names.contains(e) => e.clone(),
            _ => {
                let stored = Self::stored_env_name(ws, p);
                if names.contains(&stored) {
                    stored
                } else {
                    names.first().cloned().unwrap_or_else(|| "local".into())
                }
            }
        }
    }

    /// `env` for a launch of `p`: as its first store project maps it
    /// (or the four envs' name).
    fn env_choice(ws: &Workspace, p: &Profile, env: &str) -> (EnvName, Option<String>) {
        let projects = Self::projects_of(ws, p);
        let first = projects
            .iter()
            .find(|pr| storeenv::from_store(&ws.db, pr))
            .or(projects.first());
        match first {
            Some(pr) => super::projects::env_choice(ws, pr, env),
            None => (env.parse().unwrap_or(EnvName::Local), None),
        }
    }

    /// Enter on a profile (all its apps, `one` = None) or on one app.
    fn launch(&mut self, one: Option<usize>, mode: Option<Mode>) -> KeyOutcome<Msg> {
        let Some(p) = self.profile().cloned() else {
            return KeyOutcome::Consumed;
        };
        let ws = self.ws.borrow();
        let env = self.env_of(&ws, &p);
        drop(ws);
        let mode = mode.unwrap_or(p.mode);
        let what = (p.name.clone(), one, env.clone(), mode);
        let apps: Vec<(String, String)> = match one {
            Some(i) => p.apps.get(i).cloned().into_iter().collect(),
            None => p.apps.clone(),
        };
        // Apps of projects no longer stored are skipped, said once.
        let ws = self.ws.borrow();
        let (keep, gone): (Vec<_>, Vec<_>) = apps.into_iter().partition(|(s, a)| {
            ws.projects
                .iter()
                .any(|p| p.slug == *s && p.apps.iter().any(|x| x.app_id == *a))
        });
        if keep.is_empty() {
            drop(ws);
            self.ws
                .borrow_mut()
                .error(format!("`{}`: none of its apps is stored any more", p.name));
            return KeyOutcome::Consumed;
        }
        let (env_name, db_env) = Self::env_choice(&ws, &p, &env);
        let opts = plan::Opts {
            db_env,
            order: one.is_none().then(|| keep.clone()),
            ..plan::Opts::default()
        };
        let result = check(&ws, &selection(&keep), env_name, mode, opts);
        drop(ws);
        let mut ws = self.ws.borrow_mut();
        match result {
            Err(e) => {
                self.checked = None;
                ws.error(format!("{}: {e:#}", p.name));
                KeyOutcome::Consumed
            }
            Ok((plan, findings)) => {
                let said = findings_line(&findings);
                let errors = preflight::has_errors(&findings);
                self.checked = Some(Checked {
                    what,
                    plan: plan.clone(),
                    findings,
                });
                let skipped = if gone.is_empty() {
                    String::new()
                } else {
                    format!(" ({} app(s) no longer stored, skipped)", gone.len())
                };
                if errors {
                    let why = said.map(|(_, t)| t).unwrap_or_default();
                    ws.error(format!("nothing started{skipped}: {why}"));
                    return KeyOutcome::Consumed;
                }
                drop(ws);
                let warn = said.map(|(_, t)| format!(" — warning: {t}"));
                self.start(
                    plan,
                    &env,
                    mode,
                    &format!("{skipped}{}", warn.unwrap_or_default()),
                )
            }
        }
    }

    fn start(&mut self, plan: LaunchPlan, env: &str, mode: Mode, also: &str) -> KeyOutcome<Msg> {
        let mut ws = self.ws.borrow_mut();
        match start_run(&mut ws, plan) {
            Ok(n) => {
                ws.notice(format!("launching {n} app(s) ({env}, {mode}){also}"));
                KeyOutcome::Goto(super::RUN)
            }
            Err(NotStarted::Active) => {
                ws.error("a run is active — stop it first (x in the running set below)");
                KeyOutcome::Consumed
            }
            Err(NotStarted::NoEngine) => {
                ws.error("the launch engine is not running");
                KeyOutcome::Consumed
            }
        }
    }

    /// The profile under the cursor and the env it starts in (the run
    /// tab's `w` writes its attach entries).
    pub fn selected(&self) -> Option<(Profile, String)> {
        let p = self.profile()?.clone();
        let env = self.env_of(&self.ws.borrow(), &p);
        Some((p, env))
    }

    /// Whether the keyboard is on the selected profile's apps.
    pub fn on_apps(&self) -> bool {
        self.pane
    }

    /// The plan the last pre-flight here built.
    pub fn checked_plan(&self) -> Option<&LaunchPlan> {
        self.checked.as_ref().map(|c| &c.plan)
    }

    /// Space: the next env, saved with the profile (by its real name).
    fn cycle_env(&mut self) {
        let Some(p) = self.profile().cloned() else {
            return;
        };
        let ws = self.ws.borrow();
        let names = Self::env_names(&ws, &p);
        let cur = self.env_of(&ws, &p);
        drop(ws);
        let i = names.iter().position(|n| *n == cur).unwrap_or(0);
        if let Some(n) = names.get((i + 1) % names.len().max(1)).cloned() {
            self.envs.insert(p.name.clone(), n.clone());
            let mut saved = p.clone();
            saved.set_env_name(&n);
            self.save(&mut saved, format!("`{}` starts in {n}", p.name));
        }
        self.checked = None;
    }

    /// `m`: the next mode (run → debug → test), saved with the profile.
    fn cycle_mode(&mut self) {
        let Some(mut p) = self.profile().cloned() else {
            return;
        };
        p.mode = match p.mode {
            Mode::Run => Mode::Debug,
            Mode::Debug => Mode::Test,
            Mode::Test => Mode::Run,
        };
        let line = format!("`{}` starts in {} mode", p.name, p.mode);
        self.save(&mut p, line);
    }

    fn ask_name(
        &self,
        title: &str,
        initial: &str,
        make: impl Fn(String) -> Answer + 'static,
    ) -> KeyOutcome<Msg> {
        let cell = self.answer.clone();
        KeyOutcome::Overlay(Box::new(
            Prompt::new(title, initial, self.tx.clone(), move |v| {
                if let Some(v) = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                    *cell.borrow_mut() = Some(make(v));
                }
                None
            })
            .hint("the name `issei launch --profile <name>` starts it by"),
        ))
    }

    fn pick_apps(
        &self,
        title: String,
        exclude: &[(String, String)],
        make: impl FnOnce(Vec<usize>) -> Answer + 'static,
    ) -> Box<dyn View<Msg>> {
        let all = all_apps(&self.ws.borrow());
        let items: Vec<String> = all
            .iter()
            .map(|(s, a)| {
                let had = exclude.iter().any(|x| x.0 == *s && x.1 == *a);
                format!("{s} / {a}{}", if had { "  (in it)" } else { "" })
            })
            .collect();
        let cell = self.answer.clone();
        Box::new(Picker::new(
            title,
            items,
            Vec::new(),
            self.tx.clone(),
            move |v| {
                if let Some(v) = v.filter(|v| !v.is_empty()) {
                    *cell.borrow_mut() = Some(make(v));
                }
                None
            },
        ))
    }

    /// Apply what a dialog answered.
    fn answered(&mut self, a: Answer) {
        let all = all_apps(&self.ws.borrow());
        match a {
            Answer::NewName(name) => {
                if self
                    .ws
                    .borrow()
                    .db
                    .get_profile(&name)
                    .ok()
                    .flatten()
                    .is_some()
                {
                    self.ws.borrow_mut().error(format!(
                        "a profile named `{name}` exists: e renames, d deletes"
                    ));
                    return;
                }
                let n = name.clone();
                self.pending = Some(self.pick_apps(
                    format!("apps of `{name}` (Space checks, Enter saves)"),
                    &[],
                    move |v| Answer::NewApps(n, v),
                ));
            }
            Answer::NewApps(name, picked) => {
                let mut p = Profile {
                    id: None,
                    name: name.clone(),
                    env: EnvName::Local,
                    db_env: None,
                    mode: Mode::Run,
                    apps: picked.iter().filter_map(|i| all.get(*i).cloned()).collect(),
                    created_at: String::new(),
                    default: false,
                };
                self.save(&mut p, format!("saved profile `{name}`"));
            }
            Answer::Rename { from, to } => self.rename(&from, &to),
            Answer::Delete(name) => {
                let mut ws = self.ws.borrow_mut();
                match ws.db.delete_profile(&name) {
                    Ok(true) => ws.notice(format!("deleted profile `{name}`")),
                    Ok(false) => ws.error(format!("no profile `{name}`")),
                    Err(e) => ws.error(e.to_string()),
                }
                drop(ws);
                self.reload();
                self.pane = false;
            }
            Answer::AddApps(name, picked) => {
                let Some(mut p) = self.ws.borrow().db.get_profile(&name).ok().flatten() else {
                    return;
                };
                for i in picked {
                    if let Some(x) = all.get(i)
                        && !p.apps.contains(x)
                    {
                        p.apps.push(x.clone());
                    }
                }
                self.save(&mut p, format!("`{name}`: apps added"));
            }
            Answer::RemoveApp(name, i) => {
                let Some(mut p) = self.ws.borrow().db.get_profile(&name).ok().flatten() else {
                    return;
                };
                if i < p.apps.len() {
                    let (s, a) = p.apps.remove(i);
                    self.save(&mut p, format!("`{name}`: {s} / {a} removed"));
                    self.row = self.row.min(p.apps.len());
                }
            }
        }
    }

    fn save(&mut self, p: &mut Profile, line: String) {
        let mut ws = self.ws.borrow_mut();
        match ws.db.save_profile(p) {
            Ok(()) => ws.notice(line),
            Err(e) => ws.error(e.to_string()),
        }
        drop(ws);
        self.reload();
        self.select_named(&p.name);
        self.checked = None;
    }

    /// A rename: saved under the new name, then the old one deleted
    /// (only the case changing: the old one first).
    fn rename(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let mut ws = self.ws.borrow_mut();
        let Some(mut p) = ws.db.get_profile(from).ok().flatten() else {
            ws.error(format!("no profile `{from}`"));
            return;
        };
        let case_only = from.eq_ignore_ascii_case(to);
        if !case_only && ws.db.get_profile(to).ok().flatten().is_some() {
            ws.error(format!("a profile named `{to}` exists"));
            return;
        }
        p.name = to.to_string();
        p.id = None;
        let res = if case_only {
            ws.db
                .delete_profile(from)
                .and_then(|_| ws.db.save_profile(&mut p))
        } else {
            ws.db
                .save_profile(&mut p)
                .and_then(|()| ws.db.delete_profile(from).map(|_| ()))
        };
        match res {
            Ok(()) => ws.notice(format!("`{from}` is now `{to}`")),
            Err(e) => ws.error(e.to_string()),
        }
        drop(ws);
        let to = to.to_string();
        self.reload();
        self.select_named(&to);
    }

    fn list_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Right => self.pane = self.profile().is_some(),
                Nav::Left => return KeyOutcome::Pass,
                nv => {
                    if let Some(n) = step(self.sel, self.profiles.len(), nv) {
                        if n != self.sel {
                            self.row = 0;
                            self.checked = None;
                        }
                        self.sel = n;
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Enter => self.launch(None, None),
            KeyCode::Char(DEBUG_KEY) => self.launch(None, Some(Mode::Debug)),
            KeyCode::Char(' ') => {
                self.cycle_env();
                KeyOutcome::Consumed
            }
            KeyCode::Char('m') => {
                self.cycle_mode();
                KeyOutcome::Consumed
            }
            KeyCode::Char('a') => self.ask_name("new profile: name", "", Answer::NewName),
            KeyCode::Char('e') => {
                let Some(from) = self.profile().map(|p| p.name.clone()) else {
                    return KeyOutcome::Consumed;
                };
                let f = from.clone();
                self.ask_name(&format!("rename `{from}`"), &from, move |to| {
                    Answer::Rename {
                        from: f.clone(),
                        to,
                    }
                })
            }
            KeyCode::Char('d') => {
                let Some(name) = self.profile().map(|p| p.name.clone()) else {
                    return KeyOutcome::Consumed;
                };
                let cell = self.answer.clone();
                let n = name.clone();
                KeyOutcome::Overlay(Box::new(Confirm::new(
                    "delete profile",
                    format!("Delete the profile `{name}`? Its apps are not touched."),
                    true,
                    self.tx.clone(),
                    move |yes| {
                        if yes {
                            *cell.borrow_mut() = Some(Answer::Delete(n.clone()));
                        }
                        None
                    },
                )))
            }
            _ => KeyOutcome::Pass,
        }
    }

    fn apps_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        let Some(p) = self.profile().cloned() else {
            self.pane = false;
            return KeyOutcome::Pass;
        };
        let n = p.apps.len() + 1;
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Left => self.pane = false,
                Nav::Right => {}
                nv => {
                    if let Some(r) = step(self.row, n, nv) {
                        self.row = r;
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        let app = self.row.checked_sub(1).filter(|i| *i < p.apps.len());
        match (key.code, app) {
            (KeyCode::Esc, _) => self.pane = false,
            (KeyCode::Enter | KeyCode::Char(' '), None) => self.cycle_env(),
            (KeyCode::Enter, Some(i)) => return self.launch(Some(i), Some(Mode::Run)),
            (KeyCode::Char(DEBUG_KEY), Some(i)) => {
                return self.launch(Some(i), Some(Mode::Debug));
            }
            (KeyCode::Char('a'), _) => {
                let name = p.name.clone();
                return KeyOutcome::Overlay(self.pick_apps(
                    format!("add to `{}` (Space checks, Enter adds)", p.name),
                    &p.apps,
                    move |v| Answer::AddApps(name, v),
                ));
            }
            (KeyCode::Char('d'), Some(i)) => {
                if p.apps.len() == 1 {
                    self.ws.borrow_mut().error(
                        "a profile keeps at least one app: d on the profile list deletes it",
                    );
                    return KeyOutcome::Consumed;
                }
                let (s, a) = p.apps[i].clone();
                let cell = self.answer.clone();
                let name = p.name.clone();
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "remove from profile",
                    format!("Remove {s} / {a} from `{}`? The app itself stays.", p.name),
                    true,
                    self.tx.clone(),
                    move |yes| {
                        if yes {
                            *cell.borrow_mut() = Some(Answer::RemoveApp(name.clone(), i));
                        }
                        None
                    },
                )));
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn render_list(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let block = Block::bordered()
            .title(format!(" profiles ({}) ", self.profiles.len()))
            .border_style(Style::default().fg(if self.pane { theme.muted } else { theme.accent }));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if self.profiles.is_empty() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        "no profiles yet",
                        Style::default().fg(theme.muted),
                    )),
                    Line::from(Span::styled(
                        "a makes one: a name, then its apps",
                        Style::default().fg(theme.muted),
                    )),
                ]),
                inner,
            );
            return;
        }
        let h = inner.height as usize;
        let skip = self.sel.saturating_sub(h.saturating_sub(1));
        let width = inner.width as usize;
        let ws = self.ws.borrow();
        let lines: Vec<Line> = self
            .profiles
            .iter()
            .enumerate()
            .skip(skip)
            .take(h)
            .map(|(i, p)| {
                // Its env and mode (when the list is wide enough: the
                // page beside it says both), then how many apps.
                let count = if width >= 34 {
                    format!(
                        " {:<5} {:<5} {}",
                        crate::tui::text::truncate(&self.env_of(&ws, p), 5),
                        p.mode.to_string(),
                        p.apps.len()
                    )
                } else {
                    format!(" {}", p.apps.len())
                };
                let name = crate::tui::text::truncate(
                    &p.name,
                    width.saturating_sub(1 + count.len()).max(1),
                );
                let pad = width.saturating_sub(1 + crate::tui::text::width(&name) + count.len());
                let mut style = Style::default();
                if i == self.sel {
                    style = style.bg(theme.selection).add_modifier(Modifier::BOLD);
                }
                Line::from(vec![
                    Span::styled(format!(" {name}{}", " ".repeat(pad)), style),
                    Span::styled(count, style.fg(theme.muted)),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_apps(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let muted = Style::default().fg(theme.muted);
        let Some(p) = self.profile() else {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "  A profile starts a set of apps, from any projects, with one key.",
                        muted,
                    )),
                    Line::from(Span::styled("  a on the list makes one.", muted)),
                ]),
                area,
            );
            return;
        };
        let ws = self.ws.borrow();
        let env = self.env_of(&ws, p);
        let names = Self::env_names(&ws, p);
        let sel = |r: usize| {
            if self.pane && r == self.row {
                Style::default().bg(theme.selection)
            } else {
                Style::default()
            }
        };
        let mut lines = vec![Line::from(vec![
            Span::styled(
                p.name.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  {} app(s) · {} · saved {}{}",
                    p.apps.len(),
                    p.mode,
                    p.created_at,
                    if p.default {
                        " · made for its app"
                    } else {
                        ""
                    }
                ),
                muted,
            ),
        ])];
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
        lines.push(Line::from(spans).style(sel(0)));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Apps (in start order)",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
        for (i, (slug, app)) in p.apps.iter().enumerate() {
            let stored = ws
                .projects
                .iter()
                .find(|x| x.slug == *slug)
                .and_then(|x| x.apps.iter().find(|a| a.app_id == *app));
            let (kind, port) = stored
                .map(|a| {
                    (
                        a.kind.to_string(),
                        a.default_port.map(|p| format!(":{p}")).unwrap_or_default(),
                    )
                })
                .unwrap_or_else(|| ("gone".into(), String::new()));
            let (glyph, state, color) = match app_run(&ws, slug, app).map(|r| &r.status) {
                Some(AppStatus::Ready) => ("●", "up", theme.ok),
                Some(AppStatus::Starting | AppStatus::Building | AppStatus::Pending) => {
                    ("…", "starting", theme.warn)
                }
                Some(AppStatus::Failed(_)) => ("✗", "failed", theme.error),
                Some(AppStatus::Done) => ("✓", "done", theme.ok),
                Some(AppStatus::Exited(_)) => ("○", "exited", theme.muted),
                None => ("·", "stopped", theme.muted),
            };
            lines.push(
                Line::from(vec![
                    Span::raw(format!(
                        "  {:>2}. {:<16} ",
                        i + 1,
                        crate::tui::text::truncate(slug, 16)
                    )),
                    Span::raw(format!("{:<18} ", crate::tui::text::truncate(app, 18))),
                    Span::styled(format!("{kind:<7} "), muted),
                    Span::raw(format!("{port:<7} ")),
                    Span::styled(format!("{glyph} {state}"), Style::default().fg(color)),
                ])
                .style(sel(i + 1)),
            );
        }
        if let Some(c) = self.checked.as_ref().filter(|c| c.what.0 == p.name) {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("  pre-flight ({}, {}):", c.what.2, c.what.3),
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
                let text = match &x.app_id {
                    Some(a) if !x.text.contains(a.as_str()) => format!("{a}: {}", x.text),
                    _ => x.text.clone(),
                };
                for (j, l) in super::wrap_words(&text, area.width.saturating_sub(12) as usize)
                    .into_iter()
                    .enumerate()
                {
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
        let cur_line = (if self.row == 0 { 1 } else { self.row + 4 }) as u16;
        let scroll = cur_line.saturating_sub(area.height.saturating_sub(2));
        let lines: Vec<Line> = lines
            .into_iter()
            .map(|l| super::fit_line(l, area.width as usize))
            .collect();
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), area);
    }
}

const LIST_ROWS: &[Key] = &[
    k("Enter", "start", "start every app, in the profile's mode"),
    k("b", "debug", "debug every app (b = break)"),
    k("Space", "env", "the next env (saved with it)"),
    k("m", "mode", "run, debug, test (saved with it)"),
    k("l, Right", "apps", "the profile's apps"),
    k("a", "new", "a new profile: a name, then its apps"),
    k("e", "rename", "rename the profile"),
    k("d", "delete", "delete the profile (asks first)"),
    k(
        "w",
        "attach",
        "write its apps' attach entries to .vscode/launch.json",
    ),
];

const ENV_ROWS: &[Key] = &[
    k("Enter, Space", "env", "the next env (saved with it)"),
    k("a", "add apps", "add apps to the profile"),
    k("h, Left, Esc", "back", "back to the profiles"),
];

const APP_ROWS: &[Key] = &[
    k("Enter", "run", "run this app alone"),
    k("b", "debug", "debug this app alone (b = break)"),
    k("a", "add apps", "add apps to the profile"),
    k("d", "remove", "remove this app from the profile"),
    k("h, Left, Esc", "back", "back to the profiles"),
];

/// The run tab's profiles.
pub static LIST: Table = Table {
    here: "run › profiles",
    parts: &[LIST_ROWS, super::area_run::SECTION],
};

/// A profile's apps, on its env row.
pub static ENV_ROW: Table = Table {
    here: "run › profile env",
    parts: &[ENV_ROWS, super::area_run::SECTION],
};

/// A profile's apps, on an app.
pub static APP_ROW: Table = Table {
    here: "run › profile app",
    parts: &[APP_ROWS, super::area_run::SECTION],
};

impl View<Msg> for ProfilesView {
    fn keys(&self) -> &'static Table {
        match (self.pane, self.row) {
            (false, _) => &LIST,
            (true, 0) => &ENV_ROW,
            (true, _) => &APP_ROW,
        }
    }

    fn title(&self) -> &str {
        "profiles"
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.load();
        let area = {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        let [list, right] = Layout::horizontal([
            Constraint::Length(36.min(area.width / 3)),
            Constraint::Min(10),
        ])
        .areas(area);
        self.render_list(f, list, theme);
        let inner = Rect {
            x: right.x + 1,
            width: right.width.saturating_sub(1),
            ..right
        };
        self.render_apps(f, inner, theme);
        if self.pane {
            dim_cursor(f, list, theme);
        } else {
            dim_cursor(f, inner, theme);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        self.load();
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if self.pane {
            self.apps_key(key)
        } else {
            self.list_key(key)
        }
    }

    fn poll(&mut self) -> bool {
        let a = self.answer.borrow_mut().take();
        match a {
            Some(a) => {
                self.answered(a);
                true
            }
            None => false,
        }
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take()
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            // A project renamed or removed changes the profiles (the
            // store follows it); the CLI may have saved one.
            Msg::Reload => {
                self.reload();
                true
            }
            Msg::Run(_) => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Db,
        model::{EnvName, Mode},
        tui::EventBus,
    };

    /// The env chosen for a profile that is gone goes on a reload; one
    /// for a profile still there stays.
    #[test]
    fn a_removed_profile_s_env_choice_goes_on_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut p = Profile {
            id: None,
            name: "kept".into(),
            env: EnvName::Local,
            db_env: None,
            mode: Mode::Run,
            apps: vec![("a".into(), "web".into())],
            created_at: String::new(),
            default: false,
        };
        db.save_profile(&mut p).unwrap();
        let ws = Workspace::with_db(db).unwrap().shared();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = ProfilesView::new(ws, bus.sender());
        v.envs.insert("kept".into(), "dit".into());
        v.envs.insert("gone".into(), "prod".into());
        v.reload();
        assert_eq!(v.envs.len(), 1);
        assert_eq!(v.envs.get("kept").map(String::as_str), Some("dit"));
    }
}
