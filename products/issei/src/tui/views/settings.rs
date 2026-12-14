//! View 7: the settings table. `e` / Enter edits (booleans toggle);
//! every change is saved at once.

use crate::tui::keys::{Key, Table, k};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    config::Config,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{Msg, PromptId},
        theme::Theme,
        widgets::{Prompt, plain},
        workspace::Shared,
    },
};

use super::{nav, step, with_notice};

#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Bool,
    Number,
    List,
    /// `KEY=value` pairs: a secret-named key's value is shown masked
    /// (the pairs themselves stay readable, they are what is edited).
    Pairs,
    /// Shown masked; edited in a masked prompt.
    Secret,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Bool => "bool",
            Kind::Number => "number",
            Kind::List => "list",
            Kind::Pairs => "pairs",
            Kind::Secret => "secret",
        }
    }
}

pub struct Field {
    pub label: &'static str,
    pub kind: Kind,
    pub help: &'static str,
    pub get: fn(&Config) -> String,
    pub set: fn(&mut Config, &str) -> Result<(), String>,
}

fn num<T: std::str::FromStr>(v: &str) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    v.trim().parse().map_err(|e| format!("{e}"))
}

pub(crate) fn bool_of(v: &str) -> bool {
    matches!(v.trim(), "true" | "yes" | "1" | "on")
}

/// A setting's name as the CLI takes and prints it: the label with its
/// `work:` prefix dropped, lowercase, every run of punctuation or
/// space one `-` (`work: jira url` → `jira-url`, `token: client id` →
/// `token-client-id`, `ready timeout (s)` → `ready-timeout-s`).
pub fn key_of(label: &str) -> String {
    let l = label.trim().strip_prefix("work:").unwrap_or(label.trim());
    l.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// The *editor is a terminal app* setting's key (Pluck reads it; its
/// JSON carries `auto`, `cli_out::setting_json`).
pub const TERMINAL_KEY: &str = "editor-is-a-terminal-app";

/// The field a CLI key names: its [`key_of`] form or its label as the
/// Settings tab shows it, case and separators aside.
pub fn field(key: &str) -> Option<&'static Field> {
    let want = key_of(key);
    FIELDS.iter().find(|f| key_of(f.label) == want)
}

/// Whether a field holds a secret or pairs that may: its value is
/// masked when shown and taken from stdin only.
pub fn is_secret(f: &Field) -> bool {
    matches!(f.kind, Kind::Secret)
}

/// A field's value as it may be shown: a secret masked whole, pairs
/// with their secret values masked, the rest as is.
pub fn shown(f: &Field, cfg: &Config) -> String {
    let v = (f.get)(cfg);
    match f.kind {
        Kind::Secret if !v.is_empty() => crate::db::browse::MASK.to_string(),
        Kind::Pairs => crate::db::browse::mask_pairs(&v),
        _ => v,
    }
}

/// The groups of [`FIELDS`], each by the label of its first field;
/// rendered as a heading over its rows (the cursor skips headings).
pub(crate) const GROUPS: &[(&str, &str)] = &[
    ("editor command", "editor"),
    ("node debug port base", "debug ports"),
    ("ready timeout (s)", "timeouts"),
    ("sample file names", "env store"),
    ("launch PATH", "launch  (apps issei starts)"),
    (
        "gitops: values key",
        "gitops  (onboarding: where a project's env values sit in its gitops folder)",
    ),
    ("work: jira url", "jira"),
    (
        "work: story api url",
        "story API  (a work service that answers with the Jira issue; {key} = the story key)",
    ),
    (
        "token: url",
        "token endpoint  (the story API's bearer token: client credentials)",
    ),
    ("work: agent", "agent"),
    ("work: clone dir", "branches and handover"),
    ("work: kludge db", "kludge"),
    ("layout", "layout  (which screens the TUI opens with)"),
];

/// The heading that starts at field `i`, if any.
pub(crate) fn group_at(i: usize) -> Option<&'static str> {
    GROUPS
        .iter()
        .find(|(first, _)| *first == FIELDS[i].label)
        .map(|(_, title)| *title)
}

pub const FIELDS: &[Field] = &[
    Field {
        label: "editor command",
        kind: Kind::Text,
        help: "e.g. code, nvim, kludge, cursor",
        get: |c| c.editor.command.clone(),
        set: |c, v| {
            c.editor.command = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "editor args",
        kind: Kind::Text,
        help: "{files} = the env file(s), {root} = project root; GUI editors need --wait",
        get: |c| crate::model::shell_join(&c.editor.args),
        set: |c, v| {
            c.editor.args = crate::model::shell_split(v);
            Ok(())
        },
    },
    Field {
        label: "open editor on debug",
        kind: Kind::Bool,
        help: "after a debug launch, open the editor on the project root",
        get: |c| c.editor.open_on_debug.to_string(),
        set: |c, v| {
            c.editor.open_on_debug = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "editor is a terminal app",
        kind: Kind::Bool,
        help: "true: it draws in a terminal (issei suspends for it; Pluck opens it in a pane); false: a GUI editor, spawned detached. Unset (auto): known GUI editors (code, cursor, zed, subl, ...) false, anything else true; set auto to unset",
        // The effective value (6.0.0): the set one, else decided from the
        // command (`config::terminal_by_name`); Pluck reads this.
        get: |c| c.editor_is_terminal().to_string(),
        set: |c, v| {
            c.editor.terminal = match v.trim() {
                "" | "auto" | "unset" | "default" => None,
                v => Some(bool_of(v)),
            };
            Ok(())
        },
    },
    Field {
        label: "node debug port base",
        kind: Kind::Number,
        help: "first --inspect port tried",
        get: |c| c.ports.node_debug_base.to_string(),
        set: |c, v| {
            c.ports.node_debug_base = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "python debug port base",
        kind: Kind::Number,
        help: "first debugpy port tried",
        get: |c| c.ports.python_debug_base.to_string(),
        set: |c, v| {
            c.ports.python_debug_base = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "debug port span",
        kind: Kind::Number,
        help: "how many ports above each base are tried",
        get: |c| c.ports.debug_span.to_string(),
        set: |c, v| {
            c.ports.debug_span = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "ready timeout (s)",
        kind: Kind::Number,
        help: "a service must open its port within this",
        get: |c| c.timeouts.ready_secs.to_string(),
        set: |c, v| {
            c.timeouts.ready_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "task timeout (s)",
        kind: Kind::Number,
        help: "a task must exit within this; 0 = no limit",
        get: |c| c.timeouts.task_secs.to_string(),
        set: |c, v| {
            c.timeouts.task_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "build timeout (s)",
        kind: Kind::Number,
        help: "a debug pre-step (cargo build) must finish within this",
        get: |c| c.timeouts.build_secs.to_string(),
        set: |c, v| {
            c.timeouts.build_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "stop grace (s)",
        kind: Kind::Number,
        help: "SIGTERM → SIGKILL",
        get: |c| c.timeouts.term_grace_secs.to_string(),
        set: |c, v| {
            c.timeouts.term_grace_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "probe interval (ms)",
        kind: Kind::Number,
        help: "how often a service port is tried",
        get: |c| c.timeouts.probe_interval_ms.to_string(),
        set: |c, v| {
            c.timeouts.probe_interval_ms = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "sample file names",
        kind: Kind::List,
        help: "tried in order in each app dir, then up to the root",
        get: |c| c.sample_names.join(" "),
        set: |c, v| {
            c.sample_names = v.split_whitespace().map(String::from).collect();
            Ok(())
        },
    },
    Field {
        label: "log lines per app",
        kind: Kind::Number,
        help: "output kept per running app",
        get: |c| c.log_lines_per_app.to_string(),
        set: |c, v| {
            c.log_lines_per_app = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "mask secrets",
        kind: Kind::Bool,
        help: "hide values of secret-looking keys in the grid (* reveals)",
        get: |c| c.mask_secrets.to_string(),
        set: |c, v| {
            c.mask_secrets = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "rust launch fallback",
        kind: Kind::Bool,
        help: "also write an lldb `launch` config (it carries env values) for when attach is refused",
        get: |c| c.rust_launch_fallback.to_string(),
        set: |c, v| {
            c.rust_launch_fallback = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "browser start dir",
        kind: Kind::Text,
        help: "where `a` (add project) opens; empty = where issei was started. Remembered on close",
        get: |c| c.browse_dir.clone(),
        set: |c, v| {
            c.browse_dir = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "launch PATH",
        kind: Kind::Text,
        help: "the PATH apps start with (pre-flight looks programs up on it); ~ expands; empty = issei's own. For an issei a daemon runs outside a login shell",
        get: |c| c.launch_path.clone(),
        set: |c, v| {
            c.launch_path = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "shell env",
        kind: Kind::Bool,
        help: "start apps with your login shell's environment ($SHELL -l -i: what .zprofile and .zshrc export, a CA bundle, the proxy) under their own values; read once, again when a startup file changes, 5 s at most, else issei's own. Off = issei's own environment, whatever started issei",
        get: |c| c.shell_env.to_string(),
        set: |c, v| {
            c.shell_env = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "env policy",
        kind: Kind::Text,
        help: "what a launch does with an app's own env file unless the app says: replace (issei's values only, the original backed up) | issei-wins (the file kept, issei's keys written over it) | project-wins (its non-blank keys kept, issei fills the rest)",
        get: |c| c.env_policy.clone(),
        set: |c, v| {
            let v = v.trim();
            let p = if v.is_empty() {
                crate::model::EnvPolicy::Replace
            } else {
                v.parse::<crate::model::EnvPolicy>()?
            };
            c.env_policy = p.to_string();
            Ok(())
        },
    },
    Field {
        label: "task settle (s)",
        kind: Kind::Number,
        help: "in a run profile, a task still running after this starts the next app (treated as a service); 0 = wait for its exit",
        get: |c| c.timeouts.task_settle_secs.to_string(),
        set: |c, v| {
            c.timeouts.task_settle_secs = num(v)?;
            Ok(())
        },
    },
    // ---- gitops (onboarding) ----
    Field {
        label: "gitops: values key",
        kind: Kind::Text,
        help: "the mapping holding the env values, found at any depth, any case (environmentVars)",
        get: |c| c.gitops.values_key.clone(),
        set: |c, v| {
            let v = v.trim();
            c.gitops.values_key = if v.is_empty() {
                crate::config::GitopsConfig::default().values_key
            } else {
                v.to_string()
            };
            Ok(())
        },
    },
    Field {
        label: "gitops: values path",
        kind: Kind::Text,
        help: "a dotted path to it (svc.config.environmentVars) when the name finds none or several; empty = by name",
        get: |c| c.gitops.values_path.clone(),
        set: |c, v| {
            c.gitops.values_path = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "gitops: envs folder",
        kind: Kind::Text,
        help: "the folder with one folder per environment (envs)",
        get: |c| c.gitops.envs_dir.clone(),
        set: |c, v| {
            let v = v.trim();
            c.gitops.envs_dir = if v.is_empty() {
                crate::config::GitopsConfig::default().envs_dir
            } else {
                v.to_string()
            };
            Ok(())
        },
    },
    Field {
        label: "gitops: values files",
        kind: Kind::List,
        help: "values file names tried in each folder, comma-separated (values.yaml, values.yml)",
        get: |c| c.gitops.values_files.join(", "),
        set: |c, v| {
            let files: Vec<String> = v
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            c.gitops.values_files = if files.is_empty() {
                crate::config::GitopsConfig::default().values_files
            } else {
                files
            };
            Ok(())
        },
    },
    Field {
        label: "gitops: dev env",
        kind: Kind::Text,
        help: "the dev environment; local is derived from it with the app's host and port local (dit)",
        get: |c| c.gitops.dev_env.clone(),
        set: |c, v| {
            let v = v.trim();
            c.gitops.dev_env = if v.is_empty() {
                crate::config::GitopsConfig::default().dev_env
            } else {
                v.to_string()
            };
            Ok(())
        },
    },
    Field {
        label: "gitops: qa env",
        kind: Kind::Text,
        help: "the environment a launch in qa uses; empty = none",
        get: |c| c.gitops.qa_env.clone(),
        set: |c, v| {
            c.gitops.qa_env = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "gitops: prod env",
        kind: Kind::Text,
        help: "the environment a launch in prod uses (prod)",
        get: |c| c.gitops.prod_env.clone(),
        set: |c, v| {
            c.gitops.prod_env = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "gitops: env order",
        kind: Kind::List,
        help: "the order a gitops project's envs are listed in, comma-separated; one not listed goes before prod, by name (local, dit, xq1, prod)",
        get: |c| c.gitops.env_order.join(", "),
        set: |c, v| {
            let mut names: Vec<String> = Vec::new();
            for n in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if !names.iter().any(|x| x == n) {
                    names.push(n.to_string());
                }
            }
            c.gitops.env_order = if names.is_empty() {
                crate::config::GitopsConfig::default().env_order
            } else {
                names
            };
            Ok(())
        },
    },
    // ---- work half ----
    Field {
        label: "work: jira url",
        kind: Kind::Text,
        help: "https://acme.atlassian.net or your Jira server; empty = paste stories by hand",
        get: |c| c.work.jira_url.clone(),
        set: |c, v| {
            let v = v.trim().trim_end_matches('/');
            if !v.is_empty() && !v.starts_with("http://") && !v.starts_with("https://") {
                return Err("must start with http:// or https://".into());
            }
            c.work.jira_url = v.to_string();
            Ok(())
        },
    },
    Field {
        label: "work: jira user",
        kind: Kind::Text,
        help: "Cloud: your account email (with an API token); unused with a PAT",
        get: |c| c.work.jira_user.clone(),
        set: |c, v| {
            c.work.jira_user = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: jira token",
        kind: Kind::Secret,
        help: "Cloud API token (id.atlassian.com) or Data Center personal access token",
        get: |c| c.work.jira_token.clone(),
        set: |c, v| {
            c.work.jira_token = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: jira auth",
        kind: Kind::Text,
        help: "basic (Cloud: email + token) or bearer (Data Center PAT)",
        get: |c| c.work.jira_auth.clone(),
        set: |c, v| match v.trim() {
            "basic" | "bearer" => {
                c.work.jira_auth = v.trim().to_string();
                Ok(())
            }
            _ => Err("basic or bearer".into()),
        },
    },
    Field {
        label: "work: story api url",
        kind: Kind::Text,
        help: "a work API that answers with the Jira issue for a key; set, it is used instead of jira url + token",
        get: |c| c.work.story_api_url.clone(),
        set: |c, v| {
            let v = v.trim();
            if !v.is_empty() && !v.starts_with("http://") && !v.starts_with("https://") {
                return Err("must start with http:// or https://".into());
            }
            c.work.story_api_url = v.to_string();
            Ok(())
        },
    },
    Field {
        label: "work: story api method",
        kind: Kind::Text,
        help: "POST (the usual), GET, PUT",
        get: |c| c.work.story_api_method.clone(),
        set: |c, v| {
            let m = v.trim().to_ascii_uppercase();
            if m.parse::<reqwest::Method>().is_err() || m.is_empty() {
                return Err("an HTTP method: POST, GET, PUT".into());
            }
            c.work.story_api_method = m;
            Ok(())
        },
    },
    Field {
        label: "work: story api body",
        kind: Kind::Text,
        help: "the request body; {key} is the story key, e.g. {\"key\": \"{key}\"}",
        get: |c| c.work.story_api_body.clone(),
        set: |c, v| {
            c.work.story_api_body = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "token: url",
        kind: Kind::Text,
        help: "the OAuth token endpoint the story API's bearer token comes from; empty = no token",
        get: |c| c.work.token_url.clone(),
        set: |c, v| {
            let v = v.trim();
            if !v.is_empty() && !v.starts_with("http://") && !v.starts_with("https://") {
                return Err("must start with http:// or https://".into());
            }
            c.work.token_url = v.to_string();
            Ok(())
        },
    },
    Field {
        label: "token: client id",
        kind: Kind::Text,
        help: "the OAuth client id",
        get: |c| c.work.token_client_id.clone(),
        set: |c, v| {
            c.work.token_client_id = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "token: client secret",
        kind: Kind::Secret,
        help: "the OAuth client secret (client credentials grant)",
        get: |c| c.work.token_client_secret.clone(),
        set: |c, v| {
            c.work.token_client_secret = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "token: scope",
        kind: Kind::Text,
        help: "sent as scope when set",
        get: |c| c.work.token_scope.clone(),
        set: |c, v| {
            c.work.token_scope = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "token: audience",
        kind: Kind::Text,
        help: "sent as audience when set",
        get: |c| c.work.token_audience.clone(),
        set: |c, v| {
            c.work.token_audience = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "token: payload",
        kind: Kind::Text,
        help: "form (x-www-form-urlencoded, the usual) or json",
        get: |c| c.work.token_payload.clone(),
        set: |c, v| match v.trim() {
            "form" | "json" => {
                c.work.token_payload = v.trim().to_string();
                Ok(())
            }
            _ => Err("form or json".into()),
        },
    },
    Field {
        label: "token: extra",
        kind: Kind::Pairs,
        help: "k=v,k2=v2 added to the token request body (\\, for a comma)",
        get: |c| c.work.token_extra.clone(),
        set: |c, v| {
            crate::work::oauth::parse_extra(v)?;
            c.work.token_extra = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: agent",
        kind: Kind::Text,
        help: "auto = the local servers in order, else the ACP command; or local / acp",
        get: |c| c.work.agent.clone(),
        set: |c, v| match v.trim() {
            "auto" | "local" | "acp" => {
                c.work.agent = v.trim().to_string();
                Ok(())
            }
            _ => Err("auto, local or acp".into()),
        },
    },
    Field {
        label: "work: local servers",
        kind: Kind::List,
        help: "name=url, comma-separated, tried in order: aalpaca=http://127.0.0.1:11435, ollama=http://127.0.0.1:11434",
        get: |c| c.work.local_servers.join(", "),
        set: |c, v| {
            let mut out = Vec::new();
            for e in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                match crate::work::local::parse_server(e) {
                    Some((n, u)) => out.push(format!("{n}={u}")),
                    None => return Err(format!("`{e}` is not name=http://host:port")),
                }
            }
            c.work.local_servers = out;
            Ok(())
        },
    },
    Field {
        label: "work: local model",
        kind: Kind::Text,
        help: "model tag on the local server; empty = the best it lists (qwen3-coder, qwen3-30b-a3b, qwen3-32b, gemma4, llama3.1)",
        get: |c| c.work.local_model.clone(),
        set: |c, v| {
            c.work.local_model = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: agent command",
        kind: Kind::Text,
        help: "the ACP agent for machines without a local model: copilot --acp, gemini --acp, codex-acp",
        get: |c| crate::model::shell_join(&c.work.agent_command),
        set: |c, v| {
            let argv = crate::model::shell_split(v);
            if argv.is_empty() {
                return Err("a command is needed".into());
            }
            if argv[0]
                .rsplit('/')
                .next()
                .unwrap_or("")
                .starts_with("claude")
            {
                return Err(
                    "claude is not an option here; use copilot --acp or a local model".into(),
                );
            }
            c.work.agent_command = argv;
            Ok(())
        },
    },
    Field {
        label: "work: agent env",
        kind: Kind::Pairs,
        help: "KEY=value pairs for the agent process, comma-separated",
        get: |c| c.work.agent_env.join(", "),
        set: |c, v| {
            let pairs: Vec<String> = v
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(bad) = pairs.iter().find(|p| !p.contains('=')) {
                return Err(format!("`{bad}` is not KEY=value"));
            }
            c.work.agent_env = pairs;
            Ok(())
        },
    },
    Field {
        label: "work: clone dir",
        kind: Kind::Text,
        help: "where repos a story needs are cloned; empty = the browser start dir",
        get: |c| c.work.clone_dir.clone(),
        set: |c, v| {
            c.work.clone_dir = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: coding standards",
        kind: Kind::Text,
        help: "a markdown file (path) or the text itself; handed to the agent with every story",
        get: |c| c.work.standards.clone(),
        set: |c, v| {
            c.work.standards = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: auto approve",
        kind: Kind::Bool,
        help: "answer every agent permission request with allow (no prompts)",
        get: |c| c.work.auto_approve.to_string(),
        set: |c, v| {
            c.work.auto_approve = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "work: kludge db",
        kind: Kind::Text,
        help: "kludge's store, for its repo index; empty = $KLUDGE_DB_PATH or kludge's data folder",
        get: |c| c.work.kludge_db.clone(),
        set: |c, v| {
            c.work.kludge_db = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "work: kludge command",
        kind: Kind::Text,
        help: "kludge's CLI, which reads its (encrypted) store for issei: kg roots, kg search, config export",
        get: |c| crate::model::shell_join(&c.work.kludge_command),
        set: |c, v| {
            let argv = crate::model::shell_split(v);
            if argv.is_empty() {
                return Err("a command is needed (kludge)".into());
            }
            c.work.kludge_command = argv;
            Ok(())
        },
    },
    Field {
        label: "work: index chunks",
        kind: Kind::Number,
        help: "how many kludge index chunks go into the first prompt (0 = none)",
        get: |c| c.work.knowledge_chunks.to_string(),
        set: |c, v| {
            c.work.knowledge_chunks = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "layout",
        kind: Kind::Text,
        help: "ignored: the TUI has one layout; kept so an old value still reads",
        get: |c| c.layout_value().as_str().to_string(),
        set: |c, v| match crate::config::Layout::parse(v) {
            Some(l) => {
                c.layout = l.as_str().into();
                Ok(())
            }
            None => Err(format!("`{}`: classic or projects", v.trim())),
        },
    },
];

/// The fields the Settings tab lists: every one but the last, *layout*,
/// which the CLI still reads and writes (`settings get|set layout`) and
/// nothing uses (the TUI has one layout).
const SHOWN: usize = FIELDS.len() - 1;

pub struct SettingsView {
    ws: Shared,
    tx: UiSender<Msg>,
    cursor: usize,
}

impl SettingsView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self { ws, tx, cursor: 0 }
    }

    fn apply(&mut self, i: usize, v: &str) {
        let mut ws = self.ws.borrow_mut();
        let mut cfg = ws.cfg.clone();
        if let Err(e) = (FIELDS[i].set)(&mut cfg, v) {
            ws.error(format!("{}: {e}", FIELDS[i].label));
            return;
        }
        match cfg.save(&ws.db) {
            Ok(()) => {
                ws.cfg = cfg;
                ws.notice(format!("saved {}", FIELDS[i].label));
            }
            Err(e) => ws.error(e.to_string()),
        }
    }
}

const ROWS: &[Key] = &[k(
    "e, Enter",
    "edit",
    "edit the setting (a yes / no one flips)",
)];

/// The settings tab's keys.
pub static KEYS: Table = Table {
    here: "settings › list",
    parts: &[ROWS],
};

impl View<Msg> for SettingsView {
    fn title(&self) -> &str {
        "settings"
    }

    fn keys(&self) -> &'static Table {
        &KEYS
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let block = Block::bordered()
            .title(format!(
                " settings — {} ",
                ws.db.root().join("issei.db").display()
            ))
            .border_style(Style::default().fg(theme.muted));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let mut lines: Vec<Line> = Vec::with_capacity(FIELDS.len() + 2 * GROUPS.len());
        let mut cursor_line = 0;
        for (i, fld) in FIELDS.iter().enumerate().take(SHOWN) {
            if let Some(title) = group_at(i) {
                if i > 0 {
                    lines.push(Line::from(""));
                }
                lines.push(Line::from(Span::styled(
                    format!("  {title}"),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
            }
            if i == self.cursor {
                cursor_line = lines.len();
            }
            let style = if i == self.cursor {
                Style::default().bg(theme.selection)
            } else {
                Style::default()
            };
            let value = match fld.kind {
                Kind::Secret if !(fld.get)(&ws.cfg).is_empty() => "••••••••".to_string(),
                Kind::Pairs => crate::db::browse::mask_pairs(&(fld.get)(&ws.cfg)),
                _ => (fld.get)(&ws.cfg),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{:>26}  ", fld.label), style.fg(theme.muted)),
                Span::styled(
                    format!("{:<24}", crate::tui::text::truncate(&value, 24)),
                    style.add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {}", fld.help), style.fg(theme.muted)),
            ]));
        }
        // Keep the cursor's row in view (its heading, one line up, comes
        // along whenever two lines fit).
        let scroll = (cursor_line + 1).saturating_sub(inner.height.max(1) as usize) as u16;
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if let Some(nv) = nav(&key) {
            return match step(self.cursor, SHOWN, nv) {
                Some(c) => {
                    self.cursor = c;
                    KeyOutcome::Consumed
                }
                None => KeyOutcome::Pass,
            };
        }
        match key.code {
            KeyCode::Char('e') | KeyCode::Enter => {
                let fld = &FIELDS[self.cursor];
                let current = (fld.get)(&self.ws.borrow().cfg);
                if matches!(fld.kind, Kind::Bool) {
                    let next = (!bool_of(&current)).to_string();
                    self.apply(self.cursor, &next);
                    return KeyOutcome::Consumed;
                }
                let i = self.cursor;
                let tx = self.tx.clone();
                KeyOutcome::Overlay(Box::new(
                    Prompt::new(fld.label, current, tx, move |v| {
                        Some(Msg::Prompt(PromptId::Setting(i), v))
                    })
                    .hint(fld.help)
                    .masked(matches!(fld.kind, Kind::Secret)),
                ))
            }
            _ => KeyOutcome::Pass,
        }
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Prompt(PromptId::Setting(i), Some(v)) => {
                self.apply(*i, v);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_keys_name_the_fields_the_tab_shows() {
        assert_eq!(key_of("work: jira url"), "jira-url");
        assert_eq!(key_of("token: client id"), "token-client-id");
        assert_eq!(key_of("ready timeout (s)"), "ready-timeout-s");
        for f in FIELDS {
            assert_eq!(field(f.label).unwrap().label, f.label, "by its label");
            assert_eq!(
                field(&key_of(f.label)).unwrap().label,
                f.label,
                "by its key"
            );
        }
        assert_eq!(field("Jira URL").unwrap().label, "work: jira url");
        assert_eq!(
            field("token_client_secret").unwrap().label,
            "token: client secret"
        );
        assert!(field("nope").is_none());
        let keys: std::collections::HashSet<String> =
            FIELDS.iter().map(|f| key_of(f.label)).collect();
        assert_eq!(keys.len(), FIELDS.len(), "every key names one field");
        let mut cfg = Config::default();
        cfg.work.jira_token = "secret-value".into();
        cfg.work.agent_env = vec!["API_KEY=hidden".into(), "MODE=dev".into()];
        let tok = field("jira-token").unwrap();
        assert!(is_secret(tok));
        assert_eq!(shown(tok, &cfg), crate::db::browse::MASK);
        let env = field("agent-env").unwrap();
        assert!(!is_secret(env));
        let s = shown(env, &cfg);
        assert!(s.contains("MODE=dev") && !s.contains("hidden"), "{s}");
    }

    /// F-1: what Pluck reads is the effective value; `auto` unsets.
    #[test]
    fn the_terminal_field_shows_the_effective_value_and_auto_unsets() {
        let f = field("editor-is-a-terminal-app").unwrap();
        let mut cfg = Config::default();
        cfg.editor.command = "nvim".into();
        assert_eq!(shown(f, &cfg), "true", "nvim, never set");
        cfg.editor.command = "code".into();
        assert_eq!(shown(f, &cfg), "false", "code, never set");
        (f.set)(&mut cfg, "true").unwrap();
        assert_eq!(cfg.editor.terminal, Some(true));
        assert_eq!(shown(f, &cfg), "true", "set wins over code");
        (f.set)(&mut cfg, "auto").unwrap();
        assert_eq!(cfg.editor.terminal, None);
        assert_eq!(shown(f, &cfg), "false");
    }
}
