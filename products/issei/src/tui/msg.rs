//! Everything posted on the bus as an `App(Msg)`. Every view sees every
//! message and handles the ones it owns.

use std::path::PathBuf;

use crate::{
    detect::{Draft, browse::Entry},
    model::EnvName,
};

#[derive(Debug)]
pub enum Msg {
    /// A background scan finished (from `a` in Projects or a rescan).
    Scanned(Result<Draft, String>),
    /// The browser's repo walk under `root` finished.
    Repos(PathBuf, Vec<Entry>),
    /// The browser asks the Projects view to open its typed-path
    /// prompt, seeded with this text.
    AskPath(String),
    /// The file browser picked a file for `FilePickId`.
    FilePicked(FilePickId, PathBuf),
    /// The file browser asks the owner of `FilePickId` to open a typed
    /// path prompt, seeded with this text.
    AskFile(FilePickId, String),
    /// Store contents changed; views drop their caches.
    Reload,
    /// A [`crate::tui::widgets::Prompt`] closed: `None` = cancelled.
    Prompt(PromptId, Option<String>),
    /// A [`crate::tui::widgets::Confirm`] answered.
    Confirm(ConfirmId, bool),
    /// A [`crate::tui::widgets::Picker`] closed with the chosen indices.
    Picked(PickId, Option<Vec<usize>>),
    /// The external editor returned; the files hold what it wrote.
    EditorDone {
        files: Vec<EditedFile>,
        error: Option<String>,
    },
    /// Something happened in a running launch set (see `launch`).
    Run(crate::launch::RunEvent),
    /// Something happened in the work half (Jira, git, the agent).
    Work(crate::work::WorkEvent),
    /// A story's text is to be edited in the Story tab (a story just
    /// added by hand, or with nothing to fetch it from).
    EditStory(i64),
    /// A story's plan file (`.issei/<KEY>.md` in its first repo) was
    /// written or asked for: the Agent tab shows it.
    PlanReady(i64),
    /// kludge's Git tab (the Story tab's `b`) returned; `Some` = how it
    /// failed.
    KludgeDone { error: Option<String> },
    /// A story is being picked up: the Agent tab opens with the chat
    /// ready to type (repos and instructions, then the agent).
    PickUp(i64),
    /// The Run tab's `y` (copy) or `w` (save) of a log finished off the
    /// UI thread: the notice to show, or the error.
    LogExported(Result<String, String>),
    /// A refresh read an onboarded project's gitops repo through `gh`
    /// off the UI thread (`views::sidebar::refresh_gitops`): the primary
    /// projects sidebar stores it. `prefix` = the rescan's line.
    GitopsRead {
        project_id: i64,
        prefix: Option<String>,
        result: Box<Result<crate::gitops::Read, String>>,
    },
}

/// What a picked file is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilePickId {
    /// Import the file's values into this env of the selected app.
    ImportEnv(EnvName),
    /// Import the file's values into the store env the gitops project's
    /// Env tab asked for (the view keeps which one).
    StoreImport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptId {
    AddProjectPath,
    /// A new slug for this project (the projects sidebar's `e`).
    ProjectAlias(String),
    /// Typed path of a file to import into this env (Env grid).
    ImportEnvPath(EnvName),
    /// Edit field `i` of the selected app (Project view).
    AppField(usize),
    NewKey,
    CopyColumnTo,
    /// A key added to every env of a project whose env is in the store.
    StoreNewKey,
    /// Copy that column of the store env into this one's empty values.
    StoreCopyColumnTo {
        from: String,
    },
    /// Typed path of a file to import into this store env.
    StoreImportPath {
        env: String,
    },
    /// Set across apps, from a gitops project's Env tab: the key, then
    /// its value, then the env (a store env's name or local / dev / qa /
    /// prod), then the apps.
    StoreSetAcrossKey,
    StoreSetAcrossValue {
        key: String,
    },
    StoreSetAcrossEnv {
        key: String,
        value: String,
    },
    SetAcrossKey,
    SetAcrossValue {
        key: String,
    },
    SetAcrossEnv {
        key: String,
        value: String,
    },
    /// Edit setting `i` (Settings view).
    Setting(usize),
    /// A Jira key or issue URL to add (Stories sidebar).
    StoryRef,
    /// The key of a story typed by hand (then its text is edited).
    NewStoryKey,
    /// A git URL to clone for story `story_id`.
    CloneUrl {
        story_id: i64,
    },
    /// The name to save the Run tab's checked set under.
    ProfileName,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmId {
    DeleteProject(String),
    DeleteKey(String),
    /// Delete a key from every env of a project whose env is in the store.
    StoreDeleteKey(String),
    /// Make these keys of the selected store project plain: the ones a
    /// store made before 5.0.0 made secret by its old rule (`R`).
    StoreRelax(Vec<String>),
    StopRun,
    RestoreBackups,
    DeleteStory(String),
    StopAgent,
    /// Rewrite this story's plan file from the story (its edits lost).
    OverwritePlan(i64),
    /// Replace the text of the story with this key by what a fetch
    /// returned (its edits lost).
    ReplaceStoryText(String),
    /// Delete the run profile of this name.
    DeleteProfile(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickId {
    /// Which apps (indices into the picker's list of app row ids) get
    /// `key = value` in `env`.
    SetAcrossTargets {
        key: String,
        value: String,
        env: EnvName,
        app_row_ids: Vec<i64>,
    },
    /// Which apps (indices into `targets`: (project id, app row id))
    /// get `key = value` in the env typed as `env`
    /// (`storeenv::set_across`).
    StoreSetAcross {
        key: String,
        value: String,
        env: String,
        targets: Vec<(i64, i64)>,
    },
    /// Which projects (indices into `project_ids`, plus one trailing
    /// "clone a repo" item) story `story_id` is worked on in.
    StoryRepos {
        story_id: i64,
        project_ids: Vec<i64>,
    },
    /// Which of story `story_id`'s repos (an index into its repos)
    /// kludge's Git tab opens on.
    KludgeRepo { story_id: i64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditedFile {
    pub app_row_id: i64,
    pub envs: EditedEnvs,
    pub path: PathBuf,
}

/// What an [`EditedFile`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditedEnvs {
    /// One env's `.env` text (the Env tab's `E`).
    One(EnvName),
    /// All four under `[local]` … `[prod]` headers (the Env tab's `A`;
    /// `envops::split_sections`).
    All,
    /// One store env of a gitops project (the Env tab's `E` there); the
    /// store view keeps which env and the text it handed out.
    Store,
}
