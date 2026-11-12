//! State every view reads: the open store, settings, the loaded
//! projects and the current selection. Owned by the UI thread behind an
//! `Rc<RefCell<_>>`; background work never sees it (it gets clones of
//! what it needs and posts results on the bus).

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use crate::{
    config::Config,
    db::Db,
    model::{App, Project, Story},
    work::session::AgentState,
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
    /// The roots kludge has indexed, once the engine has asked
    /// (`WorkEvent::KludgeRoots`); `None` until then or without one.
    pub kludge_roots: Option<Vec<std::path::PathBuf>>,
    /// The current (or last) run, as the Run view shows it.
    pub run: Option<crate::launch::RunState>,
    /// The last plan started, for `R` (relaunch).
    pub last_plan: Option<crate::launch::LaunchPlan>,
    /// The projects sidebar, shared by every project tab.
    pub side: SideState,
    /// The work half: stories and the running agent session.
    pub stories: Vec<Story>,
    pub sel_story: usize,
    /// The stories sidebar's focus / cursor.
    pub wside: SideState,
    /// The agent session (one at a time), for whichever story started it.
    pub agent: Option<AgentState>,
    /// Repos still being prepared for a story: (story id, slug).
    pub preparing: Vec<(i64, String)>,
    /// Start the agent on this story as soon as its repos are on their
    /// branches (the pick-up flow's `s` while branches are being cut).
    pub autostart: Option<i64>,
    /// What [`Workspace::poll_store`] last saw of the store.
    watch: StoreWatch,
}

/// How often [`Workspace::poll_store`] asks the store at most.
pub const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// The store as last seen: its `data_version`, when that was asked,
/// and the fingerprint of what the views show.
#[derive(Clone, Copy, Debug, Default)]
struct StoreWatch {
    version: Option<i64>,
    at: Option<std::time::Instant>,
    seen: crate::db::Fingerprint,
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
            kludge_roots: None,
            run: None,
            last_plan: None,
            side: SideState::default(),
            stories: Vec::new(),
            sel_story: 0,
            wside: SideState::default(),
            agent: None,
            preparing: Vec::new(),
            autostart: None,
            watch: StoreWatch::default(),
        };
        ws.reload()?;
        ws.watch.version = ws.db.data_version().ok();
        ws.watch.seen = ws.db.fingerprint().unwrap_or_default();
        Ok(ws)
    }

    /// Whether another connection (`issei story add`, Pluck, the launch
    /// engine) changed what the views show since the last look; asks
    /// `data_version` at most once per [`WATCH_EVERY`] and fingerprints
    /// the shown tables only when it moved. On `true` the workspace has
    /// reloaded (the settings too, when they changed) and the caller
    /// posts `Msg::Reload` so the views drop their caches.
    pub fn poll_store(&mut self, now: std::time::Instant) -> bool {
        if self
            .watch
            .at
            .is_some_and(|at| now.saturating_duration_since(at) < WATCH_EVERY)
        {
            return false;
        }
        self.watch.at = Some(now);
        let Ok(v) = self.db.data_version() else {
            return false;
        };
        if self.watch.version == Some(v) {
            return false;
        }
        self.watch.version = Some(v);
        let Ok(f) = self.db.fingerprint() else {
            return false;
        };
        let seen = std::mem::replace(&mut self.watch.seen, f);
        if f == seen {
            return false;
        }
        if f.settings != seen.settings {
            match Config::load(&self.db) {
                Ok(cfg) => self.cfg = cfg,
                Err(e) => tracing::warn!("settings changed outside; not reloaded: {e:#}"),
            }
        }
        if let Err(e) = self.reload() {
            tracing::warn!("store changed outside; reload failed: {e:#}");
        }
        tracing::info!("store changed outside this issei; reloaded");
        true
    }

    pub fn shared(self) -> Shared {
        Rc::new(RefCell::new(self))
    }

    /// Re-read projects and stories from the store, keeping the
    /// selection on the same rows (by row id, so a project renamed
    /// elsewhere stays selected) where they still exist.
    pub fn reload(&mut self) -> anyhow::Result<()> {
        let project = self.project().map(|p| (p.id, p.slug.clone()));
        let app = self.app().map(|a| (a.id, a.app_id.clone()));
        self.projects = self.db.list_projects()?;
        if let Some((id, slug)) = project
            && let Some(i) = self
                .projects
                .iter()
                .position(|p| p.id == id && id.is_some())
                .or_else(|| self.projects.iter().position(|p| p.slug == slug))
        {
            self.sel_project = i;
        }
        self.sel_project = self.sel_project.min(self.projects.len().saturating_sub(1));
        if let Some((id, app_id)) = app
            && let Some(p) = self.projects.get(self.sel_project)
            && let Some(i) = p
                .apps
                .iter()
                .position(|x| x.id == id && id.is_some())
                .or_else(|| p.apps.iter().position(|x| x.app_id == app_id))
        {
            self.sel_app = i;
        }
        let n_apps = self.project().map(|p| p.apps.len()).unwrap_or(0);
        self.sel_app = self.sel_app.min(n_apps.saturating_sub(1));
        let story = self.story().map(|s| (s.id, s.key.clone()));
        self.stories = self.db.list_stories()?;
        if let Some((id, key)) = story
            && let Some(i) = self
                .stories
                .iter()
                .position(|s| s.id == id && id.is_some())
                .or_else(|| self.stories.iter().position(|s| s.key == key))
        {
            self.sel_story = i;
        }
        self.sel_story = self.sel_story.min(self.stories.len().saturating_sub(1));
        Ok(())
    }

    pub fn story(&self) -> Option<&Story> {
        self.stories.get(self.sel_story)
    }

    pub fn select_story(&mut self, i: usize) {
        if i < self.stories.len() {
            self.sel_story = i;
        }
    }

    /// The agent session, if it belongs to the selected story.
    pub fn agent_for_selected(&self) -> Option<&AgentState> {
        let id = self.story().and_then(|s| s.id)?;
        self.agent.as_ref().filter(|a| a.story_id == id)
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
        crate::db::private_dir(&d)?;
        Ok(d)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = self.db.unlock();
    }
}
