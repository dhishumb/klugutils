//! Settings. Stored in the `settings` table, one row per top-level
//! field (JSON-encoded), so a field added later just takes its default.

use serde::{Deserialize, Serialize};

use crate::db::Db;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub editor: EditorConfig,
    pub ports: PortConfig,
    pub timeouts: TimeoutConfig,
    /// Env sample file names, tried in order in each app dir.
    pub sample_names: Vec<String>,
    /// Per-app output ring kept by the Run view.
    pub log_lines_per_app: usize,
    /// Hide values of secret-looking keys in the grid.
    pub mask_secrets: bool,
    /// Also emit an lldb `launch` config (which carries env values).
    pub rust_launch_fallback: bool,
    /// Where the project browser (`a`) opens; empty = where issei was
    /// started. Updated every time the browser closes.
    pub browse_dir: String,
    /// The PATH apps are started with and pre-flight looks their
    /// programs up on; `~` expands. Empty = issei's own PATH. For an
    /// issei that a launcher's daemon runs outside a login shell, where
    /// PATH is the system's and `npm` is not on it.
    pub launch_path: String,
    /// What a launch does with an app's own env file when the app has
    /// no policy of its own: `replace`, `issei-wins` or `project-wins`
    /// (see `model::EnvPolicy`).
    pub env_policy: String,
    /// Where a project's env values sit in its gitops folder (`gitops`);
    /// a project can override any of it (`gitops::LayoutOverride`).
    pub gitops: GitopsConfig,
    /// The work half: Jira, git rules, the coding agent.
    pub work: WorkConfig,
    /// Which layout the TUI opens in: `classic` (the default: the nine
    /// tabs as they have always been) or `projects` (the project-first
    /// layout). `issei --projects` / `--classic` override it for one run.
    pub layout: String,
}

/// The TUI's layout ([`Config::layout`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Classic,
    Projects,
}

impl Layout {
    /// `classic` / `projects` (any case, surrounding space ignored);
    /// anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(Layout::Classic),
            "projects" => Some(Layout::Projects),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Layout::Classic => "classic",
            Layout::Projects => "projects",
        }
    }
}

impl Config {
    /// The layout setting; anything unreadable is the classic one.
    pub fn layout_value(&self) -> Layout {
        Layout::parse(&self.layout).unwrap_or(Layout::Classic)
    }
}

/// The gitops repo's layout, as onboarding reads it: in a project's
/// folder, `<values file>` (the base) and `<envs dir>/<env>/<values
/// file>` (one per environment), the env values in a mapping named
/// `values_key` found at any depth (or at `values_path`). Nothing about
/// the layout is fixed in code: every name here has a setting, and a
/// project can override each one (stored with it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitopsConfig {
    /// The mapping that holds the env values, matched case-insensitively
    /// wherever it is nested.
    pub values_key: String,
    /// A dotted path to that mapping (`pike.config.environmentVars`),
    /// for a file where the name alone finds none or more than one.
    /// Empty = search by `values_key`.
    pub values_path: String,
    /// The folder holding one folder per environment.
    pub envs_dir: String,
    /// The values file names tried in each folder, in order.
    pub values_files: Vec<String>,
    /// The environment `local` is derived from (the dev one).
    pub dev_env: String,
    /// The environment a launch with `--env qa` uses; empty = none.
    pub qa_env: String,
    /// The environment a launch with `--env prod` uses.
    pub prod_env: String,
    /// The order a gitops project's environments are listed in (the Env
    /// tab's columns, `issei env show`, the Apps tab's line): these
    /// first, as listed; an env not listed goes before `prod`, by name
    /// (`projenv::order_envs`).
    pub env_order: Vec<String>,
}

/// [`GitopsConfig::env_order`]'s default.
pub const DEFAULT_ENV_ORDER: [&str; 4] = ["local", "dit", "xq1", "prod"];

impl Default for GitopsConfig {
    fn default() -> Self {
        Self {
            values_key: "environmentVars".into(),
            values_path: String::new(),
            envs_dir: "envs".into(),
            values_files: vec!["values.yaml".into(), "values.yml".into()],
            dev_env: "dit".into(),
            qa_env: String::new(),
            prod_env: "prod".into(),
            env_order: DEFAULT_ENV_ORDER.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Settings of the work half (stories → branches → agent).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkConfig {
    /// Jira base URL, e.g. `https://acme.atlassian.net`. Empty = no
    /// API; stories are pasted.
    pub jira_url: String,
    /// Cloud: the account email. Server / Data Center with a PAT: unused.
    pub jira_user: String,
    /// Cloud API token or Data Center personal access token. Secret.
    pub jira_token: String,
    /// `basic` (Cloud: email + API token) or `bearer` (Data Center PAT).
    pub jira_auth: String,
    /// A work API that answers with the Jira issue for a key; set, it
    /// is used instead of Jira's REST API. Called with a bearer token
    /// from the `token_*` endpoint when one is set.
    pub story_api_url: String,
    /// The HTTP method of that call.
    pub story_api_method: String,
    /// Its body; `{key}` is the story key.
    pub story_api_body: String,
    /// The OAuth token endpoint for the story API (empty = no token);
    /// client credentials grant (`token_extra` can override
    /// `grant_type` for an endpoint that wants another name).
    pub token_url: String,
    pub token_client_id: String,
    /// Secret.
    pub token_client_secret: String,
    pub token_scope: String,
    pub token_audience: String,
    /// `form` or `json`.
    pub token_payload: String,
    /// `k=v,k2=v2` added to the token request.
    pub token_extra: String,
    /// Which agent: `auto` (the local servers, else the ACP command),
    /// `local`, or `acp`.
    pub agent: String,
    /// Local model servers as `name=url`, tried in order (aalpaca first,
    /// then Ollama).
    pub local_servers: Vec<String>,
    /// The model on the local server; empty = the best one it lists.
    pub local_model: String,
    /// The ACP agent command, e.g. `copilot --acp`.
    pub agent_command: Vec<String>,
    /// Extra `KEY=value` pairs for the agent process.
    pub agent_env: Vec<String>,
    /// Where repos a story needs are cloned when missing.
    pub clone_dir: String,
    /// Coding standards handed to the agent: a path to a markdown file,
    /// or the text itself.
    pub standards: String,
    /// Answer every permission request with "allow" without asking.
    pub auto_approve: bool,
    /// kludge's store, for the repo index and the one-time import.
    /// Empty = `$KLUDGE_DB_PATH`, else kludge.db in kludge's data folder.
    pub kludge_db: String,
    /// kludge's CLI, which reads that store for issei (kludge 7.x
    /// encrypts it under its own key): `kg roots`, `kg search`,
    /// `config export`. `$ISSEI_KLUDGE_COMMAND` overrides it (tests).
    #[serde(default = "default_kludge_command")]
    pub kludge_command: Vec<String>,
    /// How many index chunks are attached to the first prompt.
    pub knowledge_chunks: usize,
    /// The one-time copy of kludge's agents into the settings above
    /// has run (set once it finds kludge's store).
    pub kludge_agents_imported: bool,
}

fn default_kludge_command() -> Vec<String> {
    vec![crate::work::kludge_cli::DEFAULT.to_string()]
}

impl Default for WorkConfig {
    fn default() -> Self {
        Self {
            jira_url: String::new(),
            jira_user: String::new(),
            jira_token: String::new(),
            jira_auth: "basic".into(),
            story_api_url: String::new(),
            story_api_method: "POST".into(),
            story_api_body: r#"{"key": "{key}"}"#.into(),
            token_url: String::new(),
            token_client_id: String::new(),
            token_client_secret: String::new(),
            token_scope: String::new(),
            token_audience: String::new(),
            token_payload: "form".into(),
            token_extra: String::new(),
            agent: "auto".into(),
            local_servers: vec![
                "aalpaca=http://127.0.0.1:11435".into(),
                "ollama=http://127.0.0.1:11434".into(),
            ],
            local_model: String::new(),
            agent_command: vec!["copilot".into(), "--acp".into()],
            agent_env: Vec::new(),
            clone_dir: String::new(),
            standards: String::new(),
            auto_approve: false,
            kludge_db: String::new(),
            kludge_command: default_kludge_command(),
            knowledge_chunks: 12,
            kludge_agents_imported: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    /// The editor executable, e.g. `code`, `nvim`, `kludge`.
    pub command: String,
    /// Arguments; `{root}` / `{file}` / `{files}` are expanded.
    pub args: Vec<String>,
    /// Open the editor on the project after a debug launch.
    pub open_on_debug: bool,
    /// A terminal editor: suspend the TUI while it runs.
    pub terminal: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortConfig {
    pub node_debug_base: u16,
    pub python_debug_base: u16,
    /// How many ports above each base are tried.
    pub debug_span: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeoutConfig {
    /// A service must open its port within this.
    pub ready_secs: u64,
    /// A task must exit within this; 0 = no limit.
    pub task_secs: u64,
    /// In an ordered launch (a run profile), a task still running this
    /// long after its start, with no exit, is taken as started (a
    /// service) and the next app starts; 0 = always wait for its exit.
    pub task_settle_secs: u64,
    /// A `debug_pre` step (e.g. `cargo build`) must finish within this.
    pub build_secs: u64,
    /// SIGTERM → SIGKILL grace.
    pub term_grace_secs: u64,
    pub probe_interval_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            editor: EditorConfig::default(),
            ports: PortConfig::default(),
            timeouts: TimeoutConfig::default(),
            sample_names: [
                ".env.example",
                ".env.sample",
                "env.sample",
                ".env.template",
                ".env.dist",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            log_lines_per_app: 2000,
            mask_secrets: true,
            rust_launch_fallback: false,
            browse_dir: String::new(),
            launch_path: String::new(),
            env_policy: "replace".into(),
            gitops: GitopsConfig::default(),
            work: WorkConfig::default(),
            layout: Layout::Classic.as_str().into(),
        }
    }
}

impl Default for EditorConfig {
    fn default() -> Self {
        let command = std::env::var("VISUAL")
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "code".into());
        let base = command.rsplit('/').next().unwrap_or(&command).to_string();
        // GUI editors return at once unless told to wait for the file.
        let gui = matches!(
            base.as_str(),
            "code" | "cursor" | "windsurf" | "codium" | "zed"
        );
        let args = if gui {
            vec!["--wait".into(), "{files}".into()]
        } else {
            vec!["{files}".into()]
        };
        Self {
            command,
            args,
            open_on_debug: false,
            terminal: !gui,
        }
    }
}

impl Default for PortConfig {
    fn default() -> Self {
        Self {
            node_debug_base: 9229,
            python_debug_base: 5678,
            debug_span: 100,
        }
    }
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        Self {
            ready_secs: 60,
            task_secs: 0,
            task_settle_secs: 15,
            build_secs: 600,
            term_grace_secs: 5,
            probe_interval_ms: 250,
        }
    }
}

impl Config {
    /// Defaults overlaid with whatever the `settings` table holds.
    pub fn load(db: &Db) -> anyhow::Result<Self> {
        let mut value = serde_json::to_value(Config::default())?;
        let obj = value.as_object_mut().expect("config is an object");
        for (k, v) in db.settings_all()? {
            match serde_json::from_str::<serde_json::Value>(&v) {
                Ok(parsed) => {
                    obj.insert(k, parsed);
                }
                Err(e) => tracing::warn!("settings.{k} is not valid JSON ({e}); using default"),
            }
        }
        Ok(serde_json::from_value(value)?)
    }

    /// Write every top-level field.
    pub fn save(&self, db: &Db) -> anyhow::Result<()> {
        let value = serde_json::to_value(self)?;
        let obj = value.as_object().expect("config is an object");
        for (k, v) in obj {
            db.settings_set(k, &serde_json::to_string(v)?)?;
        }
        Ok(())
    }

    /// The *env policy* setting as a policy; anything unreadable is
    /// `replace`, the safe one.
    pub fn env_policy_value(&self) -> crate::model::EnvPolicy {
        self.env_policy
            .trim()
            .parse()
            .unwrap_or(crate::model::EnvPolicy::Replace)
    }

    /// The PATH a launch uses: the *launch PATH* setting with `~`
    /// expanded in each entry, or `None` when it is empty (issei's own
    /// PATH then).
    pub fn launch_path_value(&self) -> Option<String> {
        let raw = self.launch_path.trim();
        if raw.is_empty() {
            return None;
        }
        let home = directories::BaseDirs::new().map(|b| b.home_dir().display().to_string());
        let entries: Vec<String> = raw
            .split(':')
            .filter(|e| !e.trim().is_empty())
            .map(|e| {
                let e = e.trim();
                match (&home, e.strip_prefix('~')) {
                    (Some(h), Some(rest)) if rest.is_empty() || rest.starts_with('/') => {
                        format!("{h}{rest}")
                    }
                    _ => e.to_string(),
                }
            })
            .collect();
        Some(entries.join(":"))
    }

    /// The editor to run: the *editor command* setting, else `$VISUAL`,
    /// else `$EDITOR`; `None` when all three are empty.
    pub fn editor_program(&self) -> Option<String> {
        let set = self.editor.command.trim();
        if !set.is_empty() {
            return Some(set.to_string());
        }
        ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .map(|v| v.trim().to_string())
            .find(|v| !v.is_empty())
    }

    /// The argv that opens the editor on a project folder (`o`, and a
    /// debug run with *open editor on debug*): the *editor args* with
    /// `{root}` the folder and `{files}` / `{file}` the folder too unless
    /// `{root}` is already there, so a plain `{files}` (or `--wait
    /// {files}`) opens the project instead of an empty window. A GUI
    /// editor is not waited on here (it runs detached), so its `--wait`
    /// / `-w` is left out. `None` when there is no editor at all.
    pub fn editor_open_argv(&self, root: &std::path::Path) -> Option<Vec<String>> {
        let program = self.editor_program()?;
        let args = if self.editor.args.is_empty() {
            vec!["{files}".to_string()]
        } else {
            self.editor.args.clone()
        };
        let names_root = args.iter().any(|a| a.contains("{root}"));
        let folder = root.display().to_string();
        let mut argv = vec![program];
        for a in args {
            match a.as_str() {
                "--wait" | "-w" if !self.editor.terminal => {}
                "{files}" | "{file}" => {
                    if !names_root {
                        argv.push(folder.clone());
                    }
                }
                _ => argv.push(a.replace("{root}", &folder)),
            }
        }
        Some(argv)
    }

    /// The editor argv with placeholders expanded. `files` may be empty.
    pub fn editor_argv(&self, root: &std::path::Path, files: &[std::path::PathBuf]) -> Vec<String> {
        let mut argv = vec![self.editor.command.clone()];
        let args = if self.editor.args.is_empty() {
            vec!["{files}".to_string()]
        } else {
            self.editor.args.clone()
        };
        for a in args {
            match a.as_str() {
                "{files}" => argv.extend(files.iter().map(|f| f.display().to_string())),
                "{file}" => {
                    if let Some(f) = files.first() {
                        argv.push(f.display().to_string());
                    }
                }
                _ => argv.push(a.replace("{root}", &root.display().to_string())),
            }
        }
        argv
    }
}

impl WorkConfig {
    /// The ACP command's binary (`copilot` of `copilot --acp`), if set.
    pub fn acp_command_name(&self) -> Option<&str> {
        self.agent_command
            .first()
            .map(String::as_str)
            .filter(|c| !c.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_store_and_fills_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let loaded = Config::load(&db).unwrap();
        assert_eq!(loaded.ports.node_debug_base, 9229);

        let mut cfg = loaded.clone();
        cfg.editor.command = "nvim".into();
        cfg.editor.terminal = true;
        cfg.timeouts.ready_secs = 5;
        cfg.save(&db).unwrap();
        // A stale / partial row still loads (missing fields default).
        db.settings_set("ports", r#"{"node_debug_base": 9300}"#)
            .unwrap();
        let again = Config::load(&db).unwrap();
        assert_eq!(again.editor.command, "nvim");
        assert!(again.editor.terminal);
        assert_eq!(again.timeouts.ready_secs, 5);
        assert_eq!(again.ports.node_debug_base, 9300);
        assert_eq!(again.ports.python_debug_base, 5678);
    }

    #[test]
    fn launch_path_expands_home_and_is_none_when_empty() {
        let mut cfg = Config::default();
        assert_eq!(cfg.launch_path_value(), None);
        cfg.launch_path = "  ".into();
        assert_eq!(cfg.launch_path_value(), None);
        cfg.launch_path = "~/.local/bin:/opt/homebrew/bin::~weird:/usr/bin".into();
        let home = directories::BaseDirs::new()
            .unwrap()
            .home_dir()
            .display()
            .to_string();
        assert_eq!(
            cfg.launch_path_value().unwrap(),
            format!("{home}/.local/bin:/opt/homebrew/bin:~weird:/usr/bin")
        );
    }

    #[test]
    fn editor_argv_expands_placeholders() {
        let mut cfg = Config::default();
        cfg.editor.command = "code".into();
        cfg.editor.args = vec!["--goto".into(), "{files}".into(), "{root}".into()];
        let argv = cfg.editor_argv(
            std::path::Path::new("/r"),
            &[
                std::path::PathBuf::from("/r/a.env"),
                std::path::PathBuf::from("/r/b.env"),
            ],
        );
        assert_eq!(argv, vec!["code", "--goto", "/r/a.env", "/r/b.env", "/r"]);
    }
}
