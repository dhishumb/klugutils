//! Tab 3, **env**: env and secrets, in two faces (`m` switches):
//!
//! - **project**: the projects tree and the selected project's env grid
//!   (the classic Env tab: [`ProjectTab`] around [`EnvGridView`], which
//!   is the store env view for a gitops project), hosted as they are.
//! - **master** ([`MasterView`]): every key × env across the onboarded
//!   projects; Enter lists a key's values per project, Enter on one opens
//!   that cell here in the project face.
//!
//! Lint is the third thing here: its count on the legend, its list on `!`
//! ([`LintView`]), Enter on a finding opens its cell in the project face.
//! Secrets stay masked until `*` (in each face).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{Frame, layout::Rect};

use crate::tui::{
    app::{KeyOutcome, SuspendJob, View},
    event::{LogLine, UiSender},
    msg::Msg,
    theme::Theme,
    widgets::plain,
    workspace::Shared,
};

use super::{
    ENV, env_grid::EnvGridView, legend, lint::LintView, master::MasterView, sidebar::ProjectTab,
};

/// What the env tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Project,
    Master,
    Lint,
}

pub struct EnvArea {
    ws: Shared,
    project: ProjectTab,
    master: MasterView,
    lint: LintView,
    face: Face,
    /// The lint findings (errors, all), counted again after a reload.
    lint_count: Option<(usize, usize)>,
}

impl EnvArea {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            project: ProjectTab::new(
                ws.clone(),
                tx.clone(),
                Box::new(EnvGridView::new(ws.clone(), tx.clone())),
                false,
            ),
            master: MasterView::new(ws.clone(), tx.clone()),
            lint: LintView::new(ws.clone(), tx.clone()),
            ws,
            face: Face::Project,
            lint_count: None,
        }
    }

    pub fn face(&self) -> Face {
        self.face
    }

    fn lint_count(&mut self) -> (usize, usize) {
        if let Some(c) = self.lint_count {
            return c;
        }
        let ws = self.ws.borrow();
        let c = crate::lint::lint(&ws.db, &ws.projects)
            .map(|f| {
                let errors = f
                    .iter()
                    .filter(|x| x.severity == crate::lint::Severity::Error)
                    .count();
                (errors, f.len())
            })
            .unwrap_or((0, 0));
        drop(ws);
        self.lint_count = Some(c);
        c
    }

    fn active(&self) -> &dyn View<Msg> {
        match self.face {
            Face::Project => &self.project,
            Face::Master => &self.master,
            Face::Lint => &self.lint,
        }
    }

    fn active_mut(&mut self) -> &mut dyn View<Msg> {
        match self.face {
            Face::Project => &mut self.project,
            Face::Master => &mut self.master,
            Face::Lint => &mut self.lint,
        }
    }

    fn legend_keys(&self) -> Vec<(&'static str, &'static str)> {
        // The face switches first: they are what this tab adds.
        let mut k: Vec<(&'static str, &'static str)> = vec![
            match self.face {
                Face::Master => ("m", "project"),
                _ => ("m", "master"),
            },
            match self.face {
                Face::Lint => ("!", "close lint"),
                _ => ("!", "lint"),
            },
        ];
        k.extend(match self.face {
            Face::Project => {
                if self.ws.borrow().side.focus {
                    vec![("Enter", "its env"), ("Tab", "grid")]
                } else {
                    vec![
                        ("Enter", "edit"),
                        ("*", "show secrets"),
                        ("#", "secret/plain"),
                        ("S", "set across"),
                        ("Tab", "projects"),
                    ]
                }
            }
            Face::Master => self.master.legend_keys(),
            Face::Lint => vec![("Enter", "go to cell"), ("f", "kind"), ("r", "re-run")],
        });
        k
    }
}

impl View<Msg> for EnvArea {
    fn title(&self) -> &str {
        "env"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut h = self.active().hints();
        if !self.captures_input() {
            h.push(("m", "project face ↔ master (every key across projects)"));
            h.push(("!", "lint: the findings list; Enter opens a finding's cell"));
        }
        h
    }

    fn captures_input(&self) -> bool {
        self.active().captures_input()
    }

    fn quit_guard(&self) -> Option<String> {
        self.project.quit_guard()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let (errors, all) = self.lint_count();
        let lint = if all == 0 {
            "lint ok".to_string()
        } else {
            format!("lint {all} ({errors} err)")
        };
        let place = [
            ("env", true),
            ("project", self.face == Face::Project),
            ("master", self.face == Face::Master),
            (lint.as_str(), self.face == Face::Lint),
        ];
        let keys = self.legend_keys();
        let area = legend(f, area, &place, &keys, theme);
        self.active_mut().render(f, area, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !self.captures_input() && plain(&key) {
            match key.code {
                KeyCode::Char('m') => {
                    self.face = if self.face == Face::Master {
                        Face::Project
                    } else {
                        self.master.invalidate();
                        Face::Master
                    };
                    return KeyOutcome::Consumed;
                }
                KeyCode::Char('!') => {
                    self.face = if self.face == Face::Lint {
                        Face::Project
                    } else {
                        Face::Lint
                    };
                    return KeyOutcome::Consumed;
                }
                // Esc from the master or lint face with nothing open:
                // back to the project face.
                KeyCode::Esc if self.face != Face::Project && !self.master.in_detail() => {
                    self.face = Face::Project;
                    return KeyOutcome::Consumed;
                }
                _ => {}
            }
        }
        let out = self.active_mut().on_key(key);
        // A jump to a cell (master, lint): shown here, in the project face.
        if matches!(out, KeyOutcome::Goto(i) if i == ENV) {
            self.face = Face::Project;
            return KeyOutcome::Consumed;
        }
        out
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.active_mut().on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.project.on_log(line)
    }

    fn on_tick(&mut self) {
        self.project.on_tick();
    }

    fn poll(&mut self) -> bool {
        let mut draw = self.project.poll() | self.master.poll() | self.lint.poll();
        // Another tab handed over a cell (the projects tab's env line).
        if self.ws.borrow().jump.is_some() && self.face != Face::Project {
            self.face = Face::Project;
            draw = true;
        }
        draw
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let mut draw = self.project.on_msg(msg);
        draw |= self.master.on_msg(msg);
        draw |= self.lint.on_msg(msg);
        if matches!(msg, Msg::Reload) {
            self.lint_count = None;
            draw = true;
        }
        draw
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.project
            .take_overlay()
            .or_else(|| self.master.take_overlay())
            .or_else(|| self.lint.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<SuspendJob<Msg>> {
        self.project.take_suspend()
    }

    fn take_goto(&mut self) -> Option<usize> {
        match self.project.take_goto() {
            Some(i) if i == ENV => {
                self.face = Face::Project;
                None
            }
            other => other,
        }
    }
}
