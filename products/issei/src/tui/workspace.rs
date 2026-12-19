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
    /// A cell the Env view should move to on its next render: the env
    /// by its real name (`local`, `dit`, `xq1`; an unknown one keeps the
    /// column) and the key. Set by lint's Enter, the master list's, and
    /// the projects tab's env line (the env tab shows the project then).
    pub jump: Option<(String, Option<String>)>,
    /// The launch engine; `None` in tests that never launch.
    pub engine: Option<crate::tui::engine::Engine>,
    /// The roots kludge has indexed, once the engine has asked
    /// (`WorkEvent::KludgeRoots`); `None` until then or without one.
    pub kludge_roots: Option<Vec<std::path::PathBuf>>,
    /// The current (or last) run, as the run tab shows it.
    pub run: Option<crate::launch::RunState>,
    /// The last plan started, for `R` (relaunch).
    pub last_plan: Option<crate::launch::LaunchPlan>,
    /// The projects sidebar, shared by every project tab.
    pub side: SideState,
    /// The work half: stories and the running agent session.
    pub stories: Vec<Story>,
    pub sel_story: usize,
    /// The stories sidebar's focus / cursor. `sel_story` runs over the
    /// stored stories and then [`Workspace::mine_rows`]: past the stored
    /// ones the cursor is on a Jira row and [`Workspace::story`] is `None`.
    pub wside: SideState,
    /// Your open Jira issues (`story find @me`) for the stories sidebar.
    pub mine: Mine,
    /// The agent session (one at a time), for whichever story started it.
    pub agent: Option<AgentState>,
    /// When the age rule's sweep is next due ([`Workspace::sweep`]).
    pub sweep_pace: crate::sweep::Pace,
    /// How a gitops repo is read (`gh`); tests put a fake here. Handed
    /// to the threads that read one, never the workspace itself.
    pub gh: std::sync::Arc<dyn crate::gitops::remote::Gh>,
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

/// Your open Jira issues as the stories sidebar lists them: asked once
/// when a stories tab first shows (`Unasked` → `Loading`), again on `f`.
#[derive(Clone, Debug, Default)]
pub struct Mine {
    pub state: MineState,
    /// The last answer, newest updated first; kept while a refresh is
    /// out, dropped on a failure.
    pub rows: Vec<crate::work::find::Found>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MineState {
    /// Not asked yet: the first render of a stories tab asks.
    #[default]
    Unasked,
    /// Jira is not set (no *jira url* or no *jira token*): no group,
    /// no call.
    Off,
    Loading,
    Ready,
    /// Why the last ask failed, one line (shown dim in the group).
    Failed(String),
}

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
            mine: Mine::default(),
            agent: None,
            sweep_pace: crate::sweep::Pace::new(std::time::Instant::now()),
            gh: std::sync::Arc::new(crate::gitops::remote::GhCli::find()),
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
        let jira_row = self.mine_selected().map(|f| f.key.clone());
        self.stories = self.db.list_stories()?;
        if let Some(key) = jira_row {
            // Still a Jira row, or stored now (added): the cursor follows it.
            self.select_key(&key);
        } else if let Some((id, key)) = story
            && let Some(i) = self
                .stories
                .iter()
                .position(|s| s.id == id && id.is_some())
                .or_else(|| self.stories.iter().position(|s| s.key == key))
        {
            self.sel_story = i;
        }
        self.sel_story = self.sel_story.min(self.story_rows().saturating_sub(1));
        Ok(())
    }

    pub fn story(&self) -> Option<&Story> {
        self.stories.get(self.sel_story)
    }

    /// The rows of the stories sidebar's cursor: the stored stories,
    /// then the Jira rows.
    pub fn story_rows(&self) -> usize {
        self.stories.len() + self.mine_rows().len()
    }

    /// Your open Jira issues not stored yet, in Jira's order.
    pub fn mine_rows(&self) -> Vec<&crate::work::find::Found> {
        self.mine
            .rows
            .iter()
            .filter(|f| {
                !self
                    .stories
                    .iter()
                    .any(|s| s.key.eq_ignore_ascii_case(&f.key))
            })
            .collect()
    }

    /// The Jira row under the cursor, if it is on one.
    pub fn mine_selected(&self) -> Option<&crate::work::find::Found> {
        let i = self.sel_story.checked_sub(self.stories.len())?;
        self.mine_rows().get(i).copied()
    }

    pub fn select_story(&mut self, i: usize) {
        if i < self.story_rows() {
            self.sel_story = i;
        }
    }

    /// Put the cursor on `key`, stored or a Jira row; `false` when
    /// neither lists it.
    pub fn select_key(&mut self, key: &str) -> bool {
        let at = self
            .stories
            .iter()
            .position(|s| s.key.eq_ignore_ascii_case(key))
            .or_else(|| {
                self.mine_rows()
                    .iter()
                    .position(|f| f.key.eq_ignore_ascii_case(key))
                    .map(|i| i + self.stories.len())
            });
        if let Some(i) = at {
            self.sel_story = i;
        }
        at.is_some()
    }

    /// Ask Jira for your open issues on the engine (no engine: tests,
    /// headless, nothing is asked). Jira not set: `Off`, no call.
    pub fn ask_mine(&mut self) {
        if !crate::work::find::jira_ready(&self.cfg.work) {
            self.mine = Mine {
                state: MineState::Off,
                rows: Vec::new(),
            };
            return;
        }
        self.mine.state = MineState::Loading;
        if let Some(e) = &self.engine {
            e.find_mine(self.cfg.work.clone());
        }
    }

    /// Jira's answer: the rows (the cursor stays on the row it was on)
    /// or why not.
    pub fn got_mine(&mut self, result: &Result<Vec<crate::work::find::Found>, String>) {
        let on = self.mine_selected().map(|f| f.key.clone());
        match result {
            Ok(rows) => {
                self.mine.rows = rows.clone();
                self.mine.state = MineState::Ready;
            }
            Err(why) => {
                tracing::info!("your Jira stories: {why}");
                self.mine.rows.clear();
                self.mine.state = MineState::Failed(why.clone());
            }
        }
        if let Some(k) = on
            && !self.select_key(&k)
        {
            self.sel_story = self.stories.len().saturating_sub(1);
        }
        self.sel_story = self.sel_story.min(self.story_rows().saturating_sub(1));
    }

    /// The age rule ([`crate::sweep`]) for what the workspace and the
    /// process keep: the agent session (and the agent task behind it),
    /// the login shell's environment. Asked every tick; does its work
    /// once per [`crate::sweep::EVERY`].
    pub fn sweep(&mut self, now: std::time::Instant) {
        if !self.sweep_pace.due(now) {
            return;
        }
        if let Some(a) = self.agent.as_mut() {
            a.sweep(now);
        }
        crate::sweep::process(now);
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
