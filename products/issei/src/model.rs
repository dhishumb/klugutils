//! Domain types shared by the store, detection, launch and the views.
//!
//! Enums are stored in SQLite as their lowercase names (`Display` /
//! `FromStr`), so renaming a variant is a migration.

use std::{fmt, path::PathBuf, str::FromStr};

use serde::{Deserialize, Serialize};

/// The four environments every app has values for, in display order.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
#[clap(rename_all = "lowercase")]
pub enum EnvName {
    Local,
    Dev,
    Qa,
    Prod,
}

impl EnvName {
    pub const ALL: [EnvName; 4] = [EnvName::Local, EnvName::Dev, EnvName::Qa, EnvName::Prod];

    pub fn as_str(self) -> &'static str {
        match self {
            EnvName::Local => "local",
            EnvName::Dev => "dev",
            EnvName::Qa => "qa",
            EnvName::Prod => "prod",
        }
    }

    /// `local.env`, the name used when exporting to disk.
    pub fn file_name(self) -> String {
        format!("{}.env", self.as_str())
    }
}

/// What a detected app is built with; decides the default commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppKind {
    Node,
    Python,
    Rust,
    Locust,
    Custom,
}

/// A service opens a port and stays up; a task runs to completion and
/// counts as ready when it exits 0 (tests, headless locust).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppRole {
    Service,
    Task,
}

/// How a launch set is started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
#[clap(rename_all = "lowercase")]
pub enum Mode {
    Run,
    Debug,
    Test,
}

/// Which debug adapter attaches to the app in `Mode::Debug`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DebugKind {
    Node,
    Debugpy,
    Lldb,
    None,
}

/// What a launch does with an app's own env file when the store's
/// values are written: see `launch::plan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnvPolicy {
    /// The file is issei's alone: the store's values, nothing else (the
    /// original is backed up and comes back after the run).
    Replace,
    /// The project's file is kept line for line; the store's keys are
    /// written over matching keys and added when missing.
    IsseiWins,
    /// The project's non-blank keys stay as they are; the store fills
    /// the missing and blank ones.
    ProjectWins,
}

impl EnvPolicy {
    pub const ALL: [EnvPolicy; 3] = [
        EnvPolicy::Replace,
        EnvPolicy::IsseiWins,
        EnvPolicy::ProjectWins,
    ];
}

macro_rules! text_enum {
    ($t:ty, [$($v:ident => $s:literal),* $(,)?]) => {
        impl fmt::Display for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $(Self::$v => $s,)* })
            }
        }
        impl FromStr for $t {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s { $($s => Ok(Self::$v),)* _ => Err(format!("unknown {}: `{s}`", stringify!($t))) }
            }
        }
    };
}

text_enum!(EnvName, [Local => "local", Dev => "dev", Qa => "qa", Prod => "prod"]);
text_enum!(AppKind, [Node => "node", Python => "python", Rust => "rust", Locust => "locust", Custom => "custom"]);
text_enum!(AppRole, [Service => "service", Task => "task"]);
text_enum!(Mode, [Run => "run", Debug => "debug", Test => "test"]);
text_enum!(DebugKind, [Node => "node", Debugpy => "debugpy", Lldb => "lldb", None => "none"]);
text_enum!(EnvPolicy, [Replace => "replace", IsseiWins => "issei-wins", ProjectWins => "project-wins"]);

/// A repo issei manages. `root` is absolute; apps are relative to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Store row id; `None` before the first insert.
    #[serde(default)]
    pub id: Option<i64>,
    pub slug: String,
    pub name: String,
    pub root: PathBuf,
    pub apps: Vec<App>,
    #[serde(default)]
    pub added_at: String,
}

/// One launchable thing inside a project. A single-app repo has one
/// app with `dir = "."`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct App {
    /// Store row id; `None` before the first insert.
    #[serde(default)]
    pub id: Option<i64>,
    /// Unique within the project; what commands and the CLI refer to.
    pub app_id: String,
    pub name: String,
    /// Relative to the project root (`.` for the root itself).
    pub dir: PathBuf,
    pub kind: AppKind,
    pub role: AppRole,
    pub enabled: bool,
    /// The env sample this app's keys came from, relative to root.
    pub sample: Option<PathBuf>,
    /// Where the chosen env is written at launch, relative to root.
    pub env_target: PathBuf,
    /// The env key that holds the service port.
    pub port_key: Option<String>,
    /// Used when the env leaves the port key blank.
    pub default_port: Option<u16>,
    /// argv with `{placeholders}` (see `launch::plan`).
    pub run: Vec<String>,
    pub test: Vec<String>,
    pub debug: Vec<String>,
    /// Must exit 0 before `debug` is spawned (e.g. `cargo build`).
    pub debug_pre: Vec<String>,
    pub debug_kind: DebugKind,
    /// For lldb: the binary to attach to / launch.
    pub debug_program: Option<String>,
    /// Blank in the chosen env = pre-flight error.
    pub required_keys: Vec<String>,
    /// What a launch does with the app's own env file; `None` = the
    /// *env policy* setting.
    #[serde(default)]
    pub env_policy: Option<EnvPolicy>,
    /// The Python venv the app's commands run in (see `launch::venv`).
    #[serde(default)]
    pub venv: VenvSetting,
    /// Run the commands through the venv's `bin/activate` (`/bin/sh -c
    /// '. "$0/bin/activate" && exec "$@"'`) instead of setting the
    /// environment variables; the default for a venv with no
    /// `pyvenv.cfg`.
    #[serde(default)]
    pub venv_activate: bool,
    /// The VS Code launch configuration (by name) whose debug setup this
    /// app took when it was folded in (6.0.0: one program is one app; a
    /// config that debugs an app's program is that app's debug setup,
    /// not a second app). `None` = its own debug command.
    #[serde(default)]
    pub debug_from: Option<String>,
    /// Whether a debug launch also offers a native debugger (lldb) on
    /// the Python process, for a Rust extension it loads (pyo3 /
    /// maturin): `auto` when one is found (`launch::native`), `on`
    /// always, `off` never (7.4.0).
    #[serde(default)]
    pub native_debug: NativeDebug,
}

/// The app's *native debug* setting (see [`App::native_debug`]). Text
/// form `auto` / `on` / `off`; stored NULL for `auto`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeDebug {
    #[default]
    Auto,
    On,
    Off,
}

impl NativeDebug {
    pub fn as_str(self) -> &'static str {
        match self {
            NativeDebug::Auto => "auto",
            NativeDebug::On => "on",
            NativeDebug::Off => "off",
        }
    }

    /// The next one in `auto → on → off → auto` (the projects page's
    /// Enter).
    pub fn next(self) -> Self {
        match self {
            NativeDebug::Auto => NativeDebug::On,
            NativeDebug::On => NativeDebug::Off,
            NativeDebug::Off => NativeDebug::Auto,
        }
    }
}

impl fmt::Display for NativeDebug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for NativeDebug {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "" | "auto" => Ok(NativeDebug::Auto),
            "on" => Ok(NativeDebug::On),
            "off" => Ok(NativeDebug::Off),
            other => Err(format!("{other}: auto, on or off")),
        }
    }
}

/// How an app's Python venv is chosen: by looking (the default: `.venv`,
/// `venv`, or a dir with `bin/activate` and `pyvenv.cfg`, from the
/// command's dir up to the project root), a path set by hand (relative
/// to the app's dir, or absolute), or none at all. Text form: `auto`,
/// `off`, or the path.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VenvSetting {
    #[default]
    Auto,
    Off,
    Path(String),
}

impl fmt::Display for VenvSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VenvSetting::Auto => f.write_str("auto"),
            VenvSetting::Off => f.write_str("off"),
            VenvSetting::Path(p) => f.write_str(p),
        }
    }
}

impl FromStr for VenvSetting {
    type Err = std::convert::Infallible;
    /// Never fails: `""` / `auto` / `inherit`, `off` / `none` / `false`,
    /// anything else is a path.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim() {
            "" | "auto" | "inherit" => VenvSetting::Auto,
            "off" | "none" | "false" | "no" => VenvSetting::Off,
            p => VenvSetting::Path(p.to_string()),
        })
    }
}

impl App {
    /// A minimal custom app; detection fills the rest.
    pub fn new(app_id: impl Into<String>, dir: impl Into<PathBuf>, kind: AppKind) -> Self {
        let app_id = app_id.into();
        let dir = dir.into();
        let env_target = if dir.as_os_str() == "." {
            PathBuf::from(".env")
        } else {
            dir.join(".env")
        };
        Self {
            id: None,
            name: app_id.clone(),
            app_id,
            dir,
            kind,
            role: AppRole::Service,
            enabled: true,
            sample: None,
            env_target,
            port_key: None,
            default_port: None,
            run: Vec::new(),
            test: Vec::new(),
            debug: Vec::new(),
            debug_pre: Vec::new(),
            debug_kind: DebugKind::None,
            debug_program: None,
            required_keys: Vec::new(),
            env_policy: None,
            venv: VenvSetting::Auto,
            venv_activate: false,
            debug_from: None,
            native_debug: NativeDebug::Auto,
        }
    }
}

/// One env value as stored: the key, its value for one env, where it
/// sits in the file, and the comment block that preceded it in the
/// sample (written back above it on export).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
    pub position: i64,
    pub comment: Option<String>,
    pub secret: bool,
    pub required: bool,
}

impl EnvVar {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        let key = key.into();
        let value = value.into();
        let secret = crate::envfile::is_secret_pair(&key, &value);
        Self {
            key,
            value,
            position: 0,
            comment: None,
            secret,
            required: false,
        }
    }
}

/// A project's root directory name as a slug: lowercase, runs of
/// non-alphanumerics collapsed to `-`, trimmed. Empty input gives
/// `project`.
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "project".into()
    } else {
        out
    }
}

/// Split a command line the way a POSIX shell would for the simple
/// cases: whitespace separates, `'...'` is literal, `"..."` allows `\"`
/// and `\\`, a backslash escapes outside quotes. No expansion.
pub fn shell_split(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_tok = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_tok = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                in_tok = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                if n != '"' && n != '\\' {
                                    cur.push('\\');
                                }
                                cur.push(n);
                            }
                        }
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                in_tok = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if in_tok {
                    out.push(std::mem::take(&mut cur));
                    in_tok = false;
                }
            }
            c => {
                in_tok = true;
                cur.push(c);
            }
        }
    }
    if in_tok {
        out.push(cur);
    }
    out
}

/// The inverse of [`shell_split`] for display and editing: tokens with
/// whitespace or quotes are double-quoted.
pub fn shell_join(argv: &[String]) -> String {
    argv.iter()
        .map(|t| {
            if t.is_empty()
                || t.chars()
                    .any(|c| c.is_whitespace() || c == '"' || c == '\'')
            {
                format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                t.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_split_join_round_trip() {
        let argv = shell_split(
            r#"uv run --with debugpy python -c "from a import b; b()" 'lit $x' esc\ aped"#,
        );
        assert_eq!(
            argv,
            vec![
                "uv",
                "run",
                "--with",
                "debugpy",
                "python",
                "-c",
                "from a import b; b()",
                "lit $x",
                "esc aped"
            ]
        );
        let joined = shell_join(&argv);
        assert_eq!(shell_split(&joined), argv);
        assert_eq!(shell_split(""), Vec::<String>::new());
        assert_eq!(shell_join(&["a".into(), "".into()]), "a \"\"");
    }

    #[test]
    fn enums_round_trip_as_text() {
        for e in EnvName::ALL {
            assert_eq!(e.to_string().parse::<EnvName>().unwrap(), e);
        }
        assert_eq!("locust".parse::<AppKind>().unwrap(), AppKind::Locust);
        assert_eq!("task".parse::<AppRole>().unwrap(), AppRole::Task);
        assert_eq!("debug".parse::<Mode>().unwrap(), Mode::Debug);
        assert_eq!("debugpy".parse::<DebugKind>().unwrap(), DebugKind::Debugpy);
        assert!("nope".parse::<Mode>().is_err());
        assert_eq!(EnvName::Qa.file_name(), "qa.env");
    }

    #[test]
    fn slugify_collapses_and_trims() {
        assert_eq!(slugify("My Repo!!"), "my-repo");
        assert_eq!(slugify("@scope/pkg-name"), "scope-pkg-name");
        assert_eq!(slugify("..."), "project");
        assert_eq!(slugify("a__b"), "a-b");
    }

    #[test]
    fn app_env_target_follows_dir() {
        assert_eq!(
            App::new("x", ".", AppKind::Node).env_target,
            PathBuf::from(".env")
        );
        assert_eq!(
            App::new("x", "services/api", AppKind::Node).env_target,
            PathBuf::from("services/api/.env")
        );
    }
}

/// Where a story's text came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorySource {
    Jira,
    Manual,
}

impl StorySource {
    pub fn as_str(self) -> &'static str {
        match self {
            StorySource::Jira => "jira",
            StorySource::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "jira" => StorySource::Jira,
            _ => StorySource::Manual,
        }
    }
}

/// How far a story has got in issei (not its Jira status).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoryState {
    /// Read; no plan file yet.
    New,
    /// Repos chosen, the planning questions answered and the plan
    /// file written: ready for the agent.
    Prepared,
    /// An agent session has run on it.
    Working,
    /// Marked done by the user.
    Done,
}

impl StoryState {
    pub const ALL: [StoryState; 4] = [
        StoryState::New,
        StoryState::Prepared,
        StoryState::Working,
        StoryState::Done,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StoryState::New => "new",
            StoryState::Prepared => "prepared",
            StoryState::Working => "working",
            StoryState::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|x| x.as_str() == s)
            .unwrap_or(StoryState::New)
    }
}

/// A unit of work: a Jira issue (or pasted text) and the repos it
/// touches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Story {
    #[serde(default)]
    pub id: Option<i64>,
    /// The issue key, e.g. `PAY-123`; also the handle everywhere.
    pub key: String,
    pub url: Option<String>,
    pub summary: String,
    pub description: String,
    /// The tracker's status (`In Progress`), as fetched.
    pub status: Option<String>,
    pub issue_type: Option<String>,
    pub source: StorySource,
    pub state: StoryState,
    pub fetched_at: Option<String>,
    pub created_at: String,
    pub repos: Vec<StoryRepo>,
    /// What the developer told the agent while picking the story up
    /// (repos aside): one line per instruction.
    #[serde(default)]
    pub notes: String,
}

impl Story {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            id: None,
            key: key.into(),
            url: None,
            summary: String::new(),
            description: String::new(),
            status: None,
            issue_type: None,
            source: StorySource::Manual,
            state: StoryState::New,
            fetched_at: None,
            created_at: crate::db::now(),
            repos: Vec::new(),
            notes: String::new(),
        }
    }

    /// `KEY  summary`, for lists.
    pub fn title(&self) -> String {
        if self.summary.is_empty() {
            self.key.clone()
        } else {
            format!("{}  {}", self.key, self.summary)
        }
    }
}

/// One repo a story is worked on in: a stored project and the branch
/// issei created (or will create) in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryRepo {
    pub project_id: i64,
    pub slug: String,
    pub root: PathBuf,
    pub branch: Option<String>,
}

/// Who said a line of the agent transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnRole {
    User,
    Agent,
    /// A tool call summary (`[edit: src/x.rs] completed`).
    Tool,
    /// issei's own notes: branch created, session started, errors.
    System,
}

impl TurnRole {
    pub fn as_str(self) -> &'static str {
        match self {
            TurnRole::User => "user",
            TurnRole::Agent => "agent",
            TurnRole::Tool => "tool",
            TurnRole::System => "system",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "user" => TurnRole::User,
            "agent" => TurnRole::Agent,
            "tool" => TurnRole::Tool,
            _ => TurnRole::System,
        }
    }
}

/// One stored transcript line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: i64,
    pub story_id: i64,
    pub role: TurnRole,
    pub body: String,
    pub created_at: String,
}

/// A run profile: a named set of apps (project slug, app id) with the
/// env and the mode to start them in, so a working set comes up with
/// one pick on the run tab (or `issei launch --profile`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    pub env: EnvName,
    /// The store environment it starts in when that is none of the four
    /// envs' (a gitops project's `xq1`); stored in the `env` column by
    /// its real name (6.0.0). `None` = `env`.
    #[serde(default)]
    pub db_env: Option<String>,
    pub mode: Mode,
    /// `(project slug, app id)`, in launch order.
    pub apps: Vec<(String, String)>,
    #[serde(default)]
    pub created_at: String,
    /// Made by issei for one app when it was stored (named after it),
    /// not saved by the user. A save under its name makes it the
    /// user's (`false`).
    #[serde(default)]
    pub default: bool,
}

impl Profile {
    /// The env as stored and shown: the store environment's real name,
    /// else the four envs' name.
    pub fn env_name(&self) -> String {
        self.db_env
            .clone()
            .unwrap_or_else(|| self.env.as_str().to_string())
    }

    /// Set the env from a real name: one of the four envs is that env;
    /// any other is a store environment (`db_env`), launched as dev with
    /// it, as `issei launch --env <name>` does.
    pub fn set_env_name(&mut self, name: &str) {
        match name.parse::<EnvName>() {
            Ok(e) => {
                self.env = e;
                self.db_env = None;
            }
            Err(_) => {
                self.env = EnvName::Dev;
                self.db_env = Some(name.to_string());
            }
        }
    }
}
