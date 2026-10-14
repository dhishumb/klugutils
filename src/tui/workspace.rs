//! State every view reads: the open store, settings, the loaded
//! projects and the current selection. Owned by the UI thread behind an
//! `Rc<RefCell<_>>`; background work never sees it (it gets clones of
//! what it needs and posts results on the bus).

use std::{cell::RefCell, os::unix::fs::DirBuilderExt, path::PathBuf, rc::Rc};

use crate::{
    config::Config,
    db::Db,
    model::{App, Project},
};

pub struct Workspace {
    pub db: Db,
    pub cfg: Config,
    pub projects: Vec<Project>,
    pub sel_project: usize,
    pub sel_app: usize,
    /// One line the views show at the bottom until the next action.
    pub notice: Option<String>,
    /// A cell the Env view should move to on its next render (set by
    /// Lint's Enter).
    pub jump: Option<(crate::model::EnvName, Option<String>)>,
    /// The launch engine; `None` in tests that never launch.
    pub engine: Option<crate::tui::engine::Engine>,
    /// The current (or last) run, as the Run view shows it.
    pub run: Option<crate::launch::RunState>,
    /// The last plan started, for `R` (relaunch).
    pub last_plan: Option<crate::launch::LaunchPlan>,
    /// The projects sidebar, shared by every project tab.
    pub side: SideState,
}

/// Where the keyboard is on a project tab and what the sidebar cursor
/// sits on. The selection itself is `sel_project` / `sel_app`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SideState {
    /// `true`: keys go to the sidebar; `false`: to the tab's content.
    pub focus: bool,
    /// The cursor is on an app row (of the selected project) rather
    /// than on the project row.
    pub on_app: bool,
}

impl Default for SideState {
    fn default() -> Self {
        Self {
            focus: true,
            on_app: false,
        }
    }
}

pub type Shared = Rc<RefCell<Workspace>>;

impl Workspace {
    /// Open the default store, take the instance lock, load everything.
    pub fn open() -> anyhow::Result<Self> {
        let db = Db::open_default()?;
        db.lock()?;
        Self::with_db(db)
    }

    pub fn with_db(db: Db) -> anyhow::Result<Self> {
        let cfg = Config::load(&db)?;
        let mut ws = Self {
            db,
            cfg,
            projects: Vec::new(),
            sel_project: 0,
            sel_app: 0,
            notice: None,
            jump: None,
            engine: None,
            run: None,
            last_plan: None,
            side: SideState::default(),
        };
        ws.reload()?;
        Ok(ws)
    }

    pub fn shared(self) -> Shared {
        Rc::new(RefCell::new(self))
    }

    /// Re-read projects from the store, keeping the selection by slug.
    pub fn reload(&mut self) -> anyhow::Result<()> {
        let slug = self.project().map(|p| p.slug.clone());
        let app_id = self.app().map(|a| a.app_id.clone());
        self.projects = self.db.list_projects()?;
        if let Some(s) = slug
            && let Some(i) = self.projects.iter().position(|p| p.slug == s)
        {
            self.sel_project = i;
        }
        self.sel_project = self.sel_project.min(self.projects.len().saturating_sub(1));
        if let Some(a) = app_id
            && let Some(p) = self.projects.get(self.sel_project)
            && let Some(i) = p.apps.iter().position(|x| x.app_id == a)
        {
            self.sel_app = i;
        }
        let n_apps = self.project().map(|p| p.apps.len()).unwrap_or(0);
        self.sel_app = self.sel_app.min(n_apps.saturating_sub(1));
        Ok(())
    }

    pub fn project(&self) -> Option<&Project> {
        self.projects.get(self.sel_project)
    }

    pub fn app(&self) -> Option<&App> {
        self.project().and_then(|p| p.apps.get(self.sel_app))
    }

    pub fn select_project(&mut self, i: usize) {
        if i < self.projects.len() && i != self.sel_project {
            self.sel_project = i;
            self.sel_app = 0;
        }
    }

    pub fn select_app(&mut self, i: usize) {
        if self.project().is_some_and(|p| i < p.apps.len()) {
            self.sel_app = i;
        }
    }

    pub fn notice(&mut self, s: impl Into<String>) {
        let s = s.into();
        tracing::info!("{s}");
        self.notice = Some(s);
    }

    pub fn error(&mut self, s: impl Into<String>) {
        let s = s.into();
        tracing::error!("{s}");
        self.notice = Some(format!("error: {s}"));
    }

    /// A private scratch directory under the store for editor round
    /// trips.
    pub fn tmp_dir(&self) -> anyhow::Result<PathBuf> {
        let d = self.db.root().join("tmp");
        if !d.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&d)?;
        }
        Ok(d)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = self.db.unlock();
    }
}
