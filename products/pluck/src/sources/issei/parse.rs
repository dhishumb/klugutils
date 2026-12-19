//! Issei's CLI output (1.4.0's program contract, measured with 1.5.0 on
//! 2026-11-04; 1.6.x's `restore --dry-run --json`, `env set | unset
//! --json` and `stopping` reasons measured with 1.6.1 on 2026-11-04,
//! 1.6.2's `restore` errors the same day, 1.6.3's file states and
//! `resolved` / `lost` counts the same night, 1.7.0's per-file `outcome`,
//! `error` and `last_error` after it)
//! turned into rows, details and run lines. Every parser is
//! pure; the fixtures under `../testdata/issei-*` are real output from a
//! scratch store (`ISSEI_HOME`, `HOME` in a scratch dir) holding two fake
//! projects with fake values, the scratch path replaced by
//! `/Users/me/src`.
//!
//! Data is on stdout, messages on stderr; `--json` prints one pretty
//! value (`launch --json` one event per line); exit 1 is the thing
//! failed, 2 a usage error (clap's `unrecognized …`, an older Issei).
//!
//! Issei 2.1.0 (3.18.0) runs every app in a venv and says which: a
//! pre-flight `info` line per app, `planned`'s `venv`, the no-venv
//! warning's new text (`NO_VENV`), an import error's explanation at the
//! end of a `fail` reason (`IMPORT_HINT`), and each app's *venv* setting
//! in `list --json`. The `../testdata/issei-2.1-*` fixtures are written
//! from Issei 2.1.0's own code (`cli_out.rs`, `launch/venv.rs`,
//! `orchestrator.rs`), not measured. All of it is read from the output
//! itself (a field, a level, a prefix), never from the version line, so
//! an older Issei reads exactly as before.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::sources::env::EnvEntry;

/// The first Issei with the verbs the source needs (`--json`, `env`,
/// `launch --json` that stops on SIGTERM).
pub const NEWEST_NEEDED: (u32, u32, u32) = (1, 4, 0);
/// What an older Issei's usage error (or `--version`) turns into.
pub const NEEDS_NEWER: &str = "needs a newer Issei (1.4.0 or later)";
/// The first Issei whose `restore` knows a run's owner (skips a run whose
/// issei is alive), has `--dry-run --json`, and answers `env set | unset
/// --json`.
pub const OWNER_AWARE: (u32, u32, u32) = (1, 6, 0);
/// The first with `restore --run <ID>`.
pub const RESTORE_BY_RUN: (u32, u32, u32) = (1, 6, 1);
/// The first whose restore gives each file its `outcome` and whose dry
/// run keeps each file's `last_error` (so Pluck notes none itself).
pub const OUTCOMES: (u32, u32, u32) = (1, 7, 0);
/// The first with env policies (`launch --env-policy`, `app set`, each
/// app's `env_policy` in `list --json`; 3.16.0).
pub const POLICY: (u32, u32, u32) = (1, 8, 0);
/// What an older Issei is told when asked for an env policy.
pub const POLICY_NEWER: &str = "env policies need Issei 1.8.0 or later";
/// The env policies, in the order the panel offers them; `inherit` (the
/// *env policy* setting) is the fourth choice of an app's own.
pub const POLICIES: [&str; 3] = ["replace", "issei-wins", "project-wins"];
/// What an Issei without `restore --dry-run` turns into on the Restore row.
pub const RESTORE_NEWER: &str =
    "needs a newer Issei (1.6.0 or later) to list what it would restore";
/// What a secret value is until revealed (Issei's own mask).
pub const ISSEI_MASK: &str = "********";
/// The envs, in Issei's order.
pub const ENVS: [&str; 4] = ["local", "dev", "qa", "prod"];
/// How Issei 2.1.0's pre-flight warning for a Python app with no venv
/// begins (the rest names where it looked and the fix). 2.0.7's began
/// `python app: no .venv (or venv) found` and is just a warning here.
pub const NO_VENV: &str = "python app: no venv found";
/// Issei 2.1.0: what a `fail` reason goes on with when the app exited on
/// an import error (the venv, the `python` it got, the fix).
pub const IMPORT_HINT: &str = "; python could not import a package (";
/// How a `fail` line with that explanation continues each `; ` part, so
/// it reads as a short list under the app's line in the run view.
pub const FAIL_MORE: &str = "\n      ";

/// `issei --version`: `issei 1.5.0`.
pub fn version(text: &str) -> Option<(u32, u32, u32)> {
    let v = text.split_whitespace().nth(1)?;
    let mut parts = v.split(['.', '-', '+']).map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// The first Issei whose store is sealed to the recovery key and whose
/// `doctor --json` says so (`store.recovery`), with `issei store …`.
pub const STORE: (u32, u32, u32) = (2, 0, 0);
/// What `pluck recovery status` says of an Issei below `STORE`.
pub const STORE_NEWER: &str = "needs Issei 2.0.0";
/// How Issei 2.0.0 begins the line of a store this Mac cannot open (no
/// Keychain key, or one that does not open it). The line names `issei
/// store recover` and `issei store import` itself; Pluck runs neither.
///
/// Issei 2.0.2 adds the Keychain's refusals of a `--json` call, which
/// reads with dialogs off (every rebuild is a new binary to the
/// Keychain): a build not allowed yet (`issei store unlock`, the human's
/// step), a locked login keychain, any other OSStatus. Shown as they are;
/// Pluck never runs an unlock, recover, import or `--apply` itself.
///
/// Issei 3.4.0 on Linux (Pluck 3.38.0) says the same of the Secret
/// Service: none running, no key for the store, a key that does not open
/// it, a locked collection, no answer in time.
pub const STORE_CLOSED: [&str; 10] = [
    "issei: the store is encrypted but this Mac's Keychain has no key for it",
    "issei: this Mac's Keychain key does not open the store",
    "issei: this build of issei is not yet allowed to read the store key from the Keychain",
    "issei: the login keychain is locked",
    "issei: the store's key could not be read from the Keychain",
    "issei: no Secret Service (start gnome-keyring); the store stays closed",
    "issei: the store is encrypted but this machine's Secret Service has no key for it",
    "issei: this machine's Secret Service key does not open the store",
    "issei: the Secret Service is locked",
    "issei: the Secret Service did not answer within",
];
/// Issei 2.0.3: another issei (the TUI, a launch) holds the store while
/// it upgrades; it passes. A "retry later" hint (`IN_USE_LATER`).
pub const STORE_IN_USE: &str = "issei: the store is in use by";
/// What follows the in-use line.
pub const IN_USE_LATER: &str = "try again in a moment";

/// The line of a failed call's stderr saying this Mac cannot open the
/// store (`STORE_CLOSED`), ANSI codes gone, any line of it: what a row,
/// a detail or the footer shows verbatim in place of the failure. A store
/// in use (`STORE_IN_USE`) is its line with `IN_USE_LATER` after it.
pub fn store_closed(stderr: &str) -> Option<String> {
    let text = super::super::cli::strip_ansi(stderr);
    let mut lines = text.lines().map(str::trim);
    lines.find_map(|l| {
        if STORE_CLOSED.iter().any(|p| l.starts_with(p)) {
            Some(l.to_string())
        } else if l.starts_with(STORE_IN_USE) {
            Some(format!("{l} ({IN_USE_LATER})"))
        } else {
            None
        }
    })
}

/// `pluck recovery status`'s words for Issei, from `version` (`issei
/// --version`) and, with 2.0.0 or later only, `doctor_json` (`issei
/// doctor --json`'s stdout; None: the call failed): its
/// `store.recovery`.
pub fn seal_word(version: &str, doctor_json: impl FnOnce() -> Option<String>) -> String {
    if self::version(version).is_none_or(|v| v < STORE) {
        return STORE_NEWER.into();
    }
    let Some(json) = doctor_json() else {
        return "unknown (issei doctor --json failed)".into();
    };
    // `store` has the shared shape (`recovery`, `sealed_to`, `blob`).
    match serde_json::from_str::<Value>(&json)
        .ok()
        .as_ref()
        .and_then(|v| v.get("store"))
    {
        Some(store) => crate::storecli::shared_words(store, "issei store seal"),
        None => "unknown".into(),
    }
}

/// One project of `list --json`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Project {
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub apps: Vec<App>,
    /// Issei 6.0.0: the project's own env names in its order (`local`,
    /// `dit`, `xq1`, `prod` for a gitops project); empty from an older
    /// Issei, which takes only `ENVS`.
    #[serde(default)]
    pub envs: Vec<String>,
    /// Issei 7.1.0: the project's root Makefile and its targets, read
    /// statically (`make` never run); None: none at the root (or an older
    /// Issei). A Makefile with no target Pluck can run still counts: its
    /// project has no Sync dependencies rows.
    #[serde(default)]
    pub make: Option<Make>,
}

/// `list --json`'s `make` of a project (Issei 7.1.0): `make <target>` runs
/// in `cwd` (the project's root), `file` the Makefile found there.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Make {
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub targets: Vec<MakeTarget>,
}

/// One target of a Makefile: its name, the `## text` on its line, and
/// whether `.PHONY` lists it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct MakeTarget {
    pub name: String,
    #[serde(default)]
    pub desc: Option<String>,
    #[serde(default)]
    pub phony: bool,
}

impl Make {
    /// The file's own name (`Makefile`, `GNUmakefile`), for words.
    pub fn file_name(&self) -> String {
        std::path::Path::new(&self.file)
            .file_name()
            .map_or_else(|| "Makefile".into(), |f| f.to_string_lossy().into_owned())
    }

    /// The targets Pluck runs: each name checked again here (Issei
    /// refuses the rest at parse time), so one goes into argv as one
    /// argument after `make` and nothing else: no leading `-` (an
    /// option), only `[A-Za-z0-9._/+-]`.
    pub fn runnable(&self) -> impl Iterator<Item = &MakeTarget> {
        self.targets.iter().filter(|t| safe_target(&t.name))
    }
}

/// A make target name that is safe as one argv element after `make`.
pub fn safe_target(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '+' | '-'))
}

impl Project {
    /// The envs a Run row of this project cycles through and launches
    /// with: its own (Issei 6.0.0), else `ENVS`.
    pub fn env_names(&self) -> Vec<String> {
        let mut own: Vec<String> = Vec::new();
        for e in self.envs.iter().map(|e| e.trim()) {
            if !e.is_empty() && !own.iter().any(|o| o == e) {
                own.push(e.to_string());
            }
        }
        if own.is_empty() {
            ENVS.iter().map(|e| e.to_string()).collect()
        } else {
            own
        }
    }
}

/// One app of a project.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct App {
    pub id: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub role: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub env_target: Option<String>,
    #[serde(default)]
    pub sample: Option<String>,
    #[serde(default)]
    pub port_key: Option<String>,
    /// By env: a number, a string the store holds that is not one, or null.
    #[serde(default)]
    pub ports: BTreeMap<String, Value>,
    #[serde(default)]
    pub run: Vec<String>,
    #[serde(default)]
    pub test: Vec<String>,
    #[serde(default)]
    pub debug: Vec<String>,
    #[serde(default)]
    pub debug_pre: Vec<String>,
    #[serde(default)]
    pub debug_kind: Option<String>,
    #[serde(default)]
    pub debug_program: Option<String>,
    #[serde(default)]
    pub required_keys: Vec<String>,
    /// Its own env policy (1.8.0); None: it inherits the setting.
    #[serde(default)]
    pub env_policy: Option<String>,
    /// The policy a launch uses for it (1.8.0); None before.
    #[serde(default)]
    pub env_policy_effective: Option<String>,
    /// Its *venv* setting (2.1.0): `auto`, `off`, or a path (relative to
    /// the app's dir, or absolute); None before.
    #[serde(default)]
    pub venv: Option<String>,
    /// Whether its venv always runs through `bin/activate` (2.1.0).
    #[serde(default)]
    pub venv_activate: Option<bool>,
    /// Issei 6.1.0: the command that syncs its dependencies (`uv sync`,
    /// `npm install`, …), from the files in its folder; None: Issei
    /// knows none (or is older). Pluck runs it in a Ply tab.
    #[serde(default)]
    pub sync: Option<Sync>,
    /// Issei 7.4.0: its *native debug* setting, `auto`, `on` or `off`;
    /// None before.
    #[serde(default)]
    pub native_debug: Option<String>,
    /// Issei 7.4.0: the Rust (pyo3 / maturin) extension its Python loads,
    /// debugged with it (lldb-dap on the same process); None for a plain
    /// app, an older Issei, or a value of another shape (read loosely, so
    /// it never loses the listing).
    #[serde(default, deserialize_with = "loose_native")]
    pub native: Option<Native>,
}

/// `list --json`'s `native` of an app (Issei 7.4.0): the crates and
/// modules found, whether their symbols are there (`yes` / `no` /
/// `unknown`), and what decided it (`venv` / `app` / `setting`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Native {
    #[serde(default)]
    pub crates: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub symbols: String,
    #[serde(default)]
    pub by: String,
}

impl Native {
    /// `pyo3 crate shop_core (symbols yes, by venv)`, for the detail.
    pub fn words(&self) -> String {
        let what = match (self.crates.as_slice(), self.modules.as_slice()) {
            ([], []) => "a Rust extension".to_string(),
            ([], m) => format!("module {}", m.join(", ")),
            (c, _) => format!(
                "crate{} {}",
                if c.len() == 1 { "" } else { "s" },
                c.join(", ")
            ),
        };
        let mut why = Vec::new();
        if !self.symbols.is_empty() {
            why.push(format!("symbols {}", self.symbols));
        }
        if !self.by.is_empty() {
            why.push(format!("by {}", self.by));
        }
        if why.is_empty() {
            what
        } else {
            format!("{what} ({})", why.join(", "))
        }
    }
}

/// `native` as an object, else None (null, absent, another shape).
pub fn loose_native<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Native>, D::Error> {
    let v = Option::<Value>::deserialize(d)?;
    Ok(v.filter(Value::is_object)
        .and_then(|v| serde_json::from_value(v).ok()))
}

/// `list --json`'s `sync` of an app (Issei 6.1.0): `argv` run in `cwd`;
/// `by` the file that decided it (from the project's root).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Sync {
    #[serde(default)]
    pub tool: String,
    pub argv: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub by: String,
}

impl Sync {
    /// The command as typed in a terminal (`uv sync`).
    pub fn line(&self) -> String {
        crate::terminal::shell_line(&self.argv)
    }
}

fn yes() -> bool {
    true
}

pub fn projects(json: &str) -> Result<Vec<Project>, String> {
    serde_json::from_str(json).map_err(|e| format!("list: {e}"))
}

impl App {
    /// The port in `env`, as words (`4517`, `-`).
    pub fn port(&self, env: &str) -> String {
        match self.ports.get(env) {
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => "-".into(),
        }
    }

    /// `replace (inherited)`, `project-wins (set)`; None before 1.8.0.
    pub fn policy_words(&self) -> Option<String> {
        let eff = self.env_policy_effective.as_deref()?;
        Some(match &self.env_policy {
            Some(_) => format!("{eff} (set)"),
            None => format!("{eff} (inherited)"),
        })
    }

    /// The row's hint: `node · service · 4517` (the local port).
    pub fn hint(&self) -> String {
        let mut v = vec![self.kind.clone(), self.role.clone()];
        let port = self.port("local");
        if port != "-" {
            v.push(port);
        }
        if !self.enabled {
            v.push("off".into());
        }
        v.retain(|s| !s.is_empty());
        v.join(" · ")
    }

    /// Its detail view, from the listing (no call).
    pub fn text(&self, project: &Project, home: Option<&std::path::Path>) -> String {
        let argv = |a: &[String]| {
            if a.is_empty() {
                "-".to_string()
            } else {
                crate::terminal::shell_line(a)
            }
        };
        let opt = |o: &Option<String>| o.clone().filter(|s| !s.is_empty()).unwrap_or("-".into());
        let mut t = format!(
            "{} · {}\n\n\
             kind        {}\n\
             role        {}\n\
             enabled     {}\n\
             dir         {}\n\
             .env        {}\n\
             sample      {}\n\
             port key    {}\n\
             ports       {}\n\n\
             run         {}\n\
             test        {}\n\
             debug       {}\n",
            project.slug,
            self.id,
            self.kind,
            self.role,
            if self.enabled { "yes" } else { "no" },
            if self.dir.is_empty() || self.dir == "." {
                tilde(&project.root, home)
            } else {
                format!("{}/{}", tilde(&project.root, home), self.dir)
            },
            opt(&self.env_target),
            opt(&self.sample),
            opt(&self.port_key),
            ENVS.iter()
                .map(|e| format!("{e} {}", self.port(e)))
                .collect::<Vec<_>>()
                .join(" · "),
            argv(&self.run),
            argv(&self.test),
            argv(&self.debug),
        );
        if !self.debug_pre.is_empty() {
            t.push_str(&format!("debug pre   {}\n", argv(&self.debug_pre)));
        }
        if let Some(k) = self.debug_kind.as_ref().filter(|k| !k.is_empty()) {
            t.push_str(&format!("debug kind  {k}\n"));
        }
        if let Some(p) = self.debug_program.as_ref().filter(|p| !p.is_empty()) {
            t.push_str(&format!("debug prog  {p}\n"));
        }
        t.push_str(&format!(
            "\nrequired    {}\n",
            if self.required_keys.is_empty() {
                "-".to_string()
            } else {
                self.required_keys.join(", ")
            }
        ));
        if let Some(p) = self.policy_words() {
            t.push_str(&format!("env policy  {p}\n"));
        }
        // 2.1.0: read-only here; Issei's Apps tab or `app set` changes it.
        if let Some(v) = self.venv.as_deref() {
            let venv = match v {
                "auto" => "auto (looked for from the command's dir up to the project root)".into(),
                "off" => "off (none, and no warning for it)".into(),
                path => format!("{} (set)", tilde(path, home)),
            };
            let activate = if self.venv_activate == Some(true) {
                "yes (always through its bin/activate)"
            } else {
                "no (bin/activate only for a venv without pyvenv.cfg)"
            };
            t.push_str(&format!(
                "venv        {venv}\n\
                 activate    {activate}\n            \
                 change it: issei app set {} {} --venv <path> (or auto, off; \
                 --venv-activate on|off)\n",
                project.slug, self.id
            ));
        }
        // Issei 7.4.0: a Python app with a Rust extension.
        if let Some(n) = &self.native {
            t.push_str(&format!("rust        {}\n", n.words()));
        }
        t
    }

    /// Issei 7.4.0: its Python loads a Rust extension that a debug
    /// attaches to as well (`native` non-null).
    pub fn is_native(&self) -> bool {
        self.native.is_some()
    }
}

impl Project {
    /// The env policy its launch uses: its enabled apps' (`mixed` when
    /// they differ); None before Issei 1.8.0.
    pub fn policy(&self) -> Option<String> {
        let seen: Vec<&str> = self
            .apps
            .iter()
            .filter(|a| a.enabled)
            .filter_map(|a| a.env_policy_effective.as_deref())
            .collect();
        let first = *seen.first()?;
        Some(if seen.iter().all(|p| *p == first) {
            first.to_string()
        } else {
            "mixed".into()
        })
    }
}

/// `app set <slug> <app> [--env-policy p] --json` (1.8.0).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AppPolicy {
    pub project: String,
    pub app: String,
    pub env_policy: Option<String>,
    pub env_policy_effective: String,
}

pub fn app_policy(json: &str) -> Result<AppPolicy, String> {
    serde_json::from_str(json).map_err(|e| format!("app set: {e}"))
}

/// `path` with the home directory as `~`.
pub fn tilde(path: &str, home: Option<&std::path::Path>) -> String {
    match home.map(|h| h.to_string_lossy().into_owned()) {
        Some(h) if !h.is_empty() && (path == h || path.starts_with(&format!("{h}/"))) => {
            format!("~{}", &path[h.len()..])
        }
        _ => path.to_string(),
    }
}

/// One row of `env show --json`: `{app, env, key, value, secret, masked}`.
#[derive(Deserialize)]
struct EnvRow {
    app: String,
    env: String,
    key: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    secret: bool,
    #[serde(default)]
    masked: bool,
}

/// Where a key of `app` in `env` sits in its project's values.
pub fn part(env: &str, app: &str) -> String {
    format!("{env}/{app}")
}

/// `env show <slug> [--app a] [--env e] [--reveal] --json`, as entries
/// of the project's scope (`part` = `<env>/<app>`), in Issei's order.
pub fn env_entries(json: &str) -> Result<Vec<EnvEntry>, String> {
    let rows: Vec<EnvRow> = serde_json::from_str(json).map_err(|e| format!("env show: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|r| EnvEntry {
            part: part(&r.env, &r.app),
            key: r.key,
            hide: r.masked || r.secret,
            value: r.value,
            secret: r.secret,
            masked: r.masked,
            placeholder: false,
        })
        .collect())
}

/// `env set` and `env unset` print one line on stdout
/// (`demo-shop/demo-api qa K: created`, `…: removed K`): the footer's.
pub fn said(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .map(str::to_string)
}

/// `env set --json` (1.6.0): `{project, app, env, key, action, secret}`,
/// as the line the text answer prints (`demo-shop/demo-api qa K:
/// created`, `…: set (secret)`). None when it is not that shape.
pub fn set_said(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string);
    Some(format!(
        "{}/{} {} {}: {}{}",
        s("project")?,
        s("app")?,
        s("env")?,
        s("key")?,
        s("action")?,
        if v["secret"].as_bool() == Some(true) {
            " (secret)"
        } else {
            ""
        }
    ))
}

/// `env unset --json` (1.6.0): `{project, app, env, removed: [K, …]}`, as
/// the text answer's line (`demo-shop/demo-api qa: removed K1 K2`).
pub fn unset_said(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string);
    let removed: Vec<&str> = v["removed"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    Some(format!(
        "{}/{} {}: removed {}",
        s("project")?,
        s("app")?,
        s("env")?,
        removed.join(" ")
    ))
}

/// `restore [--dry-run] [--run ID …] --json` (1.6.0): what it did or
/// would do, run by run. 1.6.2 exits 1 when `errors` is not empty, with
/// this still on stdout; `restored` counts the files put back. 1.6.3
/// gives each file its `state` and counts `resolved` and `lost` beside
/// it (a file found back already is no longer in `restored`). 1.7.0 gives
/// each file of a real restore its `outcome` (and `error`), and each file
/// of a dry run the `last_error` a restore stored for it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct RestorePlan {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub restored: u64,
    /// Files found back already (by hand, edited since, or gone with no
    /// original): nothing done. None before 1.6.3.
    #[serde(default)]
    pub resolved: Option<u64>,
    /// A dry run: files whose backup is gone (`FileState::Lost`; `errors`
    /// stays empty, exit 0). A restore: 1.6.3's files not put back, one
    /// error each, a dir it cannot write included (measured); 1.7.0's only
    /// those whose state is `lost`. None before 1.6.3.
    #[serde(default)]
    pub lost: Option<u64>,
    #[serde(default)]
    pub stopped: u64,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub runs: Vec<OpenRun>,
}

/// A run that never ended (`runs` without `ended_at`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct OpenRun {
    pub run: u64,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub started_at: String,
    /// The issei that ran it; None for a row written before 1.6.0.
    #[serde(default)]
    pub owner: Option<Owner>,
    /// `restore` or `skip` (its issei is alive).
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub files: Vec<RunFile>,
    #[serde(default)]
    pub apps: Vec<RunApp>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Owner {
    pub pid: u64,
    pub alive: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RunFile {
    pub target: String,
    #[serde(default)]
    pub backup: Option<String>,
    /// What a restore finds it in (1.6.3, the dry run too; a restore's
    /// answer keeps the state it found before acting). None before.
    #[serde(default)]
    pub state: Option<FileState>,
    /// What a real restore did with it (1.7.0); None in a dry run, for a
    /// skipped run, and before 1.7.0.
    #[serde(default)]
    pub outcome: Option<Outcome>,
    /// Why, for `Outcome::Lost` and `Outcome::Error` (the message without
    /// the target, which `errors` puts first).
    #[serde(default)]
    pub error: Option<String>,
    /// Why the last real restore could not put it back (1.7.0, kept in
    /// the store until it goes back; also on a file found back since,
    /// measured). A restore's answer gives the one from before it acted.
    #[serde(default)]
    pub last_error: Option<String>,
}

/// What Issei 1.7.0's restore did with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The backup went back over it.
    PutBack,
    /// There was no original: issei's file was deleted.
    Deleted,
    /// Back already: nothing done.
    Resolved,
    /// The backup is gone: left as it is, the run stays open.
    Lost,
    /// It could not be written (a dir it cannot write): the run stays
    /// open.
    Error,
    /// An outcome this Pluck does not know.
    #[serde(other)]
    Other,
}

/// A run's file as Issei 1.6.3 finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    /// The backup is there: it goes back over the file.
    Backup,
    /// There was no original: issei's file is deleted.
    Delete,
    /// Nothing to do: back already (put back by hand, or edited since),
    /// or there was no original and the file is gone already.
    Resolved,
    /// The backup is gone and the file still holds what issei wrote: a
    /// restore reports an error for it and leaves the run open.
    Lost,
    /// A state this Pluck does not know.
    #[serde(other)]
    Other,
}

impl RunFile {
    fn is(&self, s: FileState) -> bool {
        self.state == Some(s)
    }

    /// Why the last restore could not put it back (1.7.0), while the dry
    /// run still has to: not for a LOST file (its state says so) nor one
    /// found back since (its `last_error` stays, measured).
    fn last_failed(&self) -> Option<&str> {
        self.last_error
            .as_deref()
            .filter(|_| !self.is(FileState::Lost) && !self.is(FileState::Resolved))
    }

    /// Its lines in a run's detail: the file, then what a restore does
    /// with it (1.6.3); before, the file and its backup on one line.
    fn text(&self, lead: &str, home: Option<&std::path::Path>) -> String {
        let target = tilde(&self.target, home);
        let backup = self.backup.as_deref().map(|b| tilde(b, home));
        let Some(state) = self.state else {
            return format!(
                "{lead}{target}  ← {}\n",
                backup.unwrap_or_else(|| "(no backup: removed)".into())
            );
        };
        let (word, what) = match state {
            FileState::Backup => (
                "backup",
                format!(
                    "{} goes back over it",
                    backup.as_deref().unwrap_or("its backup")
                ),
            ),
            FileState::Delete => (
                "delete",
                "there was no original: issei's file is deleted".into(),
            ),
            FileState::Resolved if backup.is_some() => (
                "resolved",
                "nothing to do: the backup is gone and the file no longer holds what issei \
                 wrote (put back by hand, or edited since)"
                    .into(),
            ),
            FileState::Resolved => (
                "resolved",
                "nothing to do: there was no original and the file is gone already".into(),
            ),
            FileState::Lost => (
                "LOST",
                format!(
                    "the backup {} is gone and the file still holds what issei wrote: the \
                     original is lost; fix the file by hand, then restore again",
                    backup.as_deref().unwrap_or("")
                ),
            ),
            FileState::Other => ("?", "a state this Pluck does not know".into()),
        };
        let mut t = format!("{lead}{target}  {word}\n              {what}\n");
        if let Some(e) = self.last_failed() {
            t.push_str(&format!(
                "              last restore failed: {}; fix it, then restore again\n",
                tilde_all(&flat(e), home)
            ));
        }
        t
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RunApp {
    pub app: String,
    #[serde(default)]
    pub pid: u64,
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub running: bool,
}

pub fn restore_plan(json: &str) -> Result<RestorePlan, String> {
    serde_json::from_str(json).map_err(|e| format!("restore: {e}"))
}

/// `n thing(s)` in words: `1 file`, `2 files`.
pub fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// Whether a restore's error is about `target`: 1.6.2's `<target>:
/// backup <path> is gone and …`, `<target>: Permission denied (os error
/// 13)`.
fn names(error: &str, target: &str) -> bool {
    error
        .strip_prefix(target)
        .is_some_and(|r| r.starts_with(": "))
}

/// What a restore could not put back: `(run, error)` for each error that
/// names one of that run's files (`RestorePlan::not_put_back`).
pub type NotPutBack = [(u64, String)];

impl OpenRun {
    /// It would be restored (its issei is gone, or none was recorded).
    pub fn restorable(&self) -> bool {
        self.action == "restore"
    }

    /// Restorable, and its issei is known to be gone: what a restore at
    /// daemon start may act on. A run with no owner (written before
    /// 1.6.0) could be a launch running now, so never.
    pub fn crashed(&self) -> bool {
        self.restorable() && self.owner.as_ref().is_some_and(|o| !o.alive)
    }

    /// `owner dead (pid 4569)`, `owner alive (pid 5357)`, `owner unknown`.
    pub fn owner_words(&self) -> String {
        match &self.owner {
            Some(o) if o.alive => format!("owner alive (pid {})", o.pid),
            Some(o) => format!("owner dead (pid {})", o.pid),
            None => "owner unknown".into(),
        }
    }

    /// The row: `run 2 · demo-web`.
    pub fn title(&self) -> String {
        format!(
            "run {} · {}",
            self.run,
            self.project.as_deref().unwrap_or("(project removed)")
        )
    }

    /// Its files the dry run says are LOST (1.6.3).
    pub fn lost(&self) -> usize {
        self.files.iter().filter(|f| f.is(FileState::Lost)).count()
    }

    /// Its files found back already (1.6.3).
    fn resolved(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.is(FileState::Resolved))
            .count()
    }

    /// Its files a real restore gave outcome `o` (1.7.0).
    fn got(&self, o: Outcome) -> usize {
        self.files.iter().filter(|f| f.outcome == Some(o)).count()
    }

    /// A real restore said what it did with its files (1.7.0).
    fn outcomes(&self) -> bool {
        self.files.iter().any(|f| f.outcome.is_some())
    }

    /// The row's hint: `started 2026-11-05 02:27 · owner dead (pid 4569) ·
    /// 1 file · 1 app (0 running)` (`2 files (1 back already)`); first `1
    /// file LOST (backup gone): fix it by hand, then restore again` when
    /// the dry run says so (1.6.3), and `1 file could not be put back: …`
    /// when the last restore failed on a file the dry run still lists as
    /// one to put back (`failed`: an unwritable dir, or any error before
    /// 1.6.3, whose dry run says nothing). 1.7.0's dry run says why itself
    /// (`last_error`): `last restore failed: Permission denied: fix it,
    /// then restore again`, and `failed` is empty.
    pub fn hint(&self, failed: &NotPutBack, home: Option<&std::path::Path>) -> String {
        let running = self.apps.iter().filter(|a| a.running).count();
        let back = match self.resolved() {
            0 => String::new(),
            n => format!(" ({n} back already)"),
        };
        let base = format!(
            "started {} · {} · {}{back} · {} ({running} running)",
            started(&self.started_at),
            self.owner_words(),
            count(self.files.len(), "file"),
            count(self.apps.len(), "app"),
        );
        let fix = |n: usize| {
            if !self.restorable() {
                String::new()
            } else if n == 1 {
                ": fix it by hand, then restore again".into()
            } else {
                ": fix them by hand, then restore again".into()
            }
        };
        let mut v = Vec::new();
        if let n @ 1.. = self.lost() {
            v.push(format!("{} LOST (backup gone){}", count(n, "file"), fix(n)));
        }
        let last: Vec<&str> = self.files.iter().filter_map(RunFile::last_failed).collect();
        match last[..] {
            [] => {}
            [e] => v.push(format!(
                "last restore failed: {}{}",
                short_error(e, home),
                if self.restorable() {
                    ": fix it, then restore again"
                } else {
                    ""
                }
            )),
            _ => v.push(format!(
                "last restore failed for {}{}",
                count(last.len(), "file"),
                if self.restorable() {
                    ": fix them, then restore again"
                } else {
                    ""
                }
            )),
        }
        if let n @ 1.. = self.failed(failed).len() {
            v.push(format!(
                "{} could not be put back{}",
                count(n, "file"),
                fix(n)
            ));
        }
        v.push(base);
        v.join(" · ")
    }

    /// The last restore's errors about this run's files.
    fn errors_about<'a>(&self, failed: &'a NotPutBack) -> Vec<&'a str> {
        failed
            .iter()
            .filter(|(r, _)| *r == self.run)
            .map(|(_, e)| e.as_str())
            .collect()
    }

    /// The last restore's errors about files of this run the dry run
    /// still has to put back: not one it calls LOST (it says so itself,
    /// 1.6.3), nor one found back since.
    fn failed<'a>(&self, failed: &'a NotPutBack) -> Vec<&'a str> {
        self.errors_about(failed)
            .into_iter()
            .filter(|e| {
                self.files.iter().any(|f| {
                    names(e, &f.target) && !f.is(FileState::Lost) && !f.is(FileState::Resolved)
                })
            })
            .collect()
    }

    /// `1 file`, `no file to put back`, then `, 1 back already` and `, 1
    /// LOST (backup gone)` (1.6.3): what a restore would do with its files.
    fn would(&self) -> String {
        let (back, lost) = (self.resolved(), self.lost());
        let mut t = match self.files.len() - back - lost {
            0 => "no file to put back".to_string(),
            n => count(n, "file"),
        };
        if back > 0 {
            t.push_str(&format!(", {back} back already"));
        }
        if lost > 0 {
            t.push_str(&format!(", {lost} LOST (backup gone)"));
        }
        t
    }

    /// What a real restore did with its files, from 1.7.0's outcomes:
    /// `restored: 1 file put back, 1 app`, `closed: 1 file back already, 1
    /// app`, `still open: 1 file LOST (backup gone), 1 app`, `still open: 1
    /// error, 1 app`.
    fn done(&self) -> String {
        let (lost, err) = (self.got(Outcome::Lost), self.got(Outcome::Error));
        let (put, del) = (self.got(Outcome::PutBack), self.got(Outcome::Deleted));
        let mut parts = Vec::new();
        if put > 0 {
            parts.push(format!("{} put back", count(put, "file")));
        }
        if del > 0 {
            parts.push(format!("{} deleted (no original)", count(del, "file")));
        }
        if let n @ 1.. = self.got(Outcome::Resolved) {
            parts.push(format!("{} back already", count(n, "file")));
        }
        if lost > 0 {
            parts.push(format!("{} LOST (backup gone)", count(lost, "file")));
        }
        if err > 0 {
            parts.push(count(err, "error"));
        }
        if parts.is_empty() {
            parts.push("no file".into());
        }
        let what = match (lost + err, put + del) {
            (1.., _) => "still open",
            (0, 0) => "closed",
            (0, _) => "restored",
        };
        format!(
            "{what}: {}, {}",
            parts.join(", "),
            count(self.apps.len(), "app")
        )
    }

    /// Its detail: what `restore` would do with it, the files and apps,
    /// and what the last restore could not put back (`failed`).
    pub fn text(&self, home: Option<&std::path::Path>, failed: &NotPutBack) -> String {
        let what = match (self.restorable(), &self.owner) {
            (false, _) => "skip: its issei is still running it (a launch in Issei's TUI, a \
                           terminal, or Pluck)"
                .to_string(),
            (true, Some(_)) => "restore: its issei is gone".into(),
            (true, None) => "restore: no owner was recorded (a run from before Issei 1.6.0). \
                             If it is a launch running now, a restore stops it too"
                .into(),
        };
        let mut t = format!(
            "{}\n\n\
             started     {}\n\
             owner       {}\n\
             action      {what}\n",
            self.title(),
            self.started_at,
            self.owner_words(),
        );
        if self.files.is_empty() {
            t.push_str("files       none\n");
        }
        for (i, f) in self.files.iter().enumerate() {
            t.push_str(&f.text(
                if i == 0 {
                    "files       "
                } else {
                    "            "
                },
                home,
            ));
        }
        if self.apps.is_empty() {
            t.push_str("apps        none\n");
        }
        for (i, a) in self.apps.iter().enumerate() {
            t.push_str(&format!(
                "{}{}  {} pid {}  {}\n",
                if i == 0 {
                    "apps        "
                } else {
                    "            "
                },
                a.app,
                a.program,
                a.pid,
                if a.running { "running" } else { "not running" }
            ));
        }
        let errors = self.failed(failed);
        for (i, e) in errors.iter().enumerate() {
            t.push_str(&format!(
                "{}{}\n",
                if i == 0 {
                    "\nerror       "
                } else {
                    "            "
                },
                tilde_all(&flat(e), home)
            ));
        }
        if !errors.is_empty() {
            t.push_str(
                "            the last restore could not put it back: fix the file by hand, then \
                 restore again (it closes the run then)\n",
            );
        }
        t
    }
}

/// An error on one line, whole (it names two paths, then what is wrong).
fn flat(e: &str) -> String {
    e.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` with every `<home>/` in it as `~/` (an error names two paths).
pub fn tilde_all(text: &str, home: Option<&std::path::Path>) -> String {
    match home.map(|h| h.to_string_lossy().into_owned()) {
        Some(h) if !h.is_empty() => text.replace(&format!("{h}/"), "~/"),
        _ => text.to_string(),
    }
}

/// An error for a row's hint: on one line, paths with `~`, without the
/// trailing ` (os error 13)`.
fn short_error(e: &str, home: Option<&std::path::Path>) -> String {
    let t = tilde_all(&flat(e), home);
    match t.rsplit_once(" (os error ") {
        Some((head, tail)) if tail.ends_with(')') => head.to_string(),
        _ => t,
    }
}

/// `2026-11-05T02:27:42Z` as `2026-11-05 02:27` (UTC, as Issei stores it).
fn started(stamp: &str) -> String {
    match stamp.split_once('T') {
        Some((d, t)) if t.len() >= 5 => format!("{d} {}", &t[..5]),
        _ => stamp.to_string(),
    }
}

impl RestorePlan {
    /// The runs a restore at daemon start may act on (`OpenRun::crashed`).
    pub fn crashed(&self) -> Vec<u64> {
        self.runs
            .iter()
            .filter(|r| r.crashed())
            .map(|r| r.run)
            .collect()
    }

    /// Restorable runs with no owner recorded (left to the Restore row).
    pub fn ownerless(&self) -> usize {
        self.runs
            .iter()
            .filter(|r| r.restorable() && r.owner.is_none())
            .count()
    }

    /// The runs a restore would act on.
    pub fn restorable(&self) -> Vec<u64> {
        self.runs
            .iter()
            .filter(|r| r.restorable())
            .map(|r| r.run)
            .collect()
    }

    /// What the last restore could not put back: each error that names a
    /// file of a run it acted on, with that run (1.6.2 keeps the run open
    /// with just that file; its next dry run does not say why). Only for an
    /// Issei before 1.7.0, whose dry run has no `last_error`.
    pub fn not_put_back(&self) -> Vec<(u64, String)> {
        self.runs
            .iter()
            .flat_map(|r| {
                self.errors
                    .iter()
                    .filter(|e| r.files.iter().any(|f| names(e, &f.target)))
                    .map(|e| (r.run, e.clone()))
            })
            .collect()
    }

    /// Issei's own counts: `restored 1 file(s), stopped 0 app(s)`, `,
    /// skipped 1 run(s) still running` when some were, `nothing to
    /// restore` when no run was open. `restored: 0` reads `no file put
    /// back` (a dry run `no file to put back`), so it never reads as a
    /// restore. 1.6.3: `, 1 back already` (`resolved`) after the files,
    /// and `lost`: a dry run's `, 1 LOST (backup gone)`, a restore's `, 1
    /// not put back` (it also counts a dir it could not write). No
    /// errors: `summary` counts them. A 1.7.0 restore counts its files'
    /// outcomes instead: `put back 1 file(s), deleted 1 (no original), 1
    /// back already, 1 LOST (backup gone), 1 error, stopped 0 app(s)`.
    pub fn counts(&self) -> String {
        if self.runs.is_empty() && self.errors.is_empty() {
            return "nothing to restore".into();
        }
        if !self.dry_run && self.outcomes() {
            return self.outcome_counts();
        }
        let mut t = match (self.dry_run, self.restored) {
            (true, 0) => "no file to put back".to_string(),
            (true, n) => format!("would restore {n} file(s)"),
            (false, 0) => "no file put back".to_string(),
            (false, n) => format!("restored {n} file(s)"),
        };
        if let Some(n @ 1..) = self.resolved {
            t.push_str(&format!(", {n} back already"));
        }
        match self.lost {
            Some(n @ 1..) if self.dry_run => t.push_str(&format!(", {n} LOST (backup gone)")),
            Some(n @ 1..) => t.push_str(&format!(", {n} not put back")),
            _ => {}
        }
        t.push_str(&if self.dry_run {
            format!(", stop {} app(s)", self.stopped)
        } else {
            format!(", stopped {} app(s)", self.stopped)
        });
        self.skipped_tail(&mut t);
        t
    }

    fn skipped_tail(&self, t: &mut String) {
        if self.skipped > 0 {
            t.push_str(&format!(", skipped {} run(s) still running", self.skipped));
        }
    }

    /// A real restore said what it did with each file (1.7.0).
    pub fn outcomes(&self) -> bool {
        self.runs.iter().any(OpenRun::outcomes)
    }

    /// Its files with outcome `o` (1.7.0).
    fn got(&self, o: Outcome) -> usize {
        self.runs.iter().map(|r| r.got(o)).sum()
    }

    /// 1.7.0's `counts`: each outcome on its own, so a lost backup reads
    /// LOST and a file it could not write an error.
    fn outcome_counts(&self) -> String {
        let (put, del) = (self.got(Outcome::PutBack), self.got(Outcome::Deleted));
        let mut t = match (put, del) {
            (0, 0) => "no file put back".to_string(),
            (n, 0) => format!("put back {n} file(s)"),
            (0, d) => format!("deleted {d} file(s) (no original)"),
            (n, d) => format!("put back {n} file(s), deleted {d} (no original)"),
        };
        if let n @ 1.. = self.got(Outcome::Resolved) {
            t.push_str(&format!(", {n} back already"));
        }
        if let n @ 1.. = self.got(Outcome::Lost) {
            t.push_str(&format!(", {n} LOST (backup gone)"));
        }
        if let n @ 1.. = self.got(Outcome::Error) {
            t.push_str(&format!(", {}", count(n, "error")));
        }
        t.push_str(&format!(", stopped {} app(s)", self.stopped));
        self.skipped_tail(&mut t);
        t
    }

    /// The errors `counts` says already: 1.6.3's `lost` (one per file not
    /// put back), 1.7.0's files LOST or in error.
    fn counted_errors(&self) -> usize {
        if !self.dry_run && self.outcomes() {
            self.got(Outcome::Lost) + self.got(Outcome::Error)
        } else if self.lost.is_some_and(|n| n as usize == self.errors.len()) {
            self.errors.len()
        } else {
            0
        }
    }

    /// `counts`, then `, 1 error` for errors `counts` does not say already
    /// (`, 1 other error` on 1.7.0, one about no file). The errors are
    /// their own lines (`lines`), and never go in the log (they name
    /// paths).
    pub fn summary(&self) -> String {
        let mut t = self.counts();
        let counted = self.counted_errors();
        match self.errors.len().saturating_sub(counted) {
            0 => {}
            n if !self.dry_run && self.outcomes() => {
                t.push_str(&format!(", {}", count(n, "other error")));
            }
            n => t.push_str(&format!(", {}", count(n, "error"))),
        }
        t
    }

    /// The files a dry run calls LOST (1.6.3), in the runs it would
    /// restore.
    pub fn lost_files(&self) -> usize {
        self.runs
            .iter()
            .filter(|r| r.restorable())
            .map(OpenRun::lost)
            .sum()
    }

    /// A run view: each run's line (`run 2 · demo-web  restored`, `run 3
    /// · demo-shop  skipped: its issei (pid 5357) is still running`, `run
    /// 1 · demo-web  1 file could not be put back: still open`; 1.7.0's
    /// from each file's outcome: `still open: 1 error, 1 app`), the
    /// summary, then each error on its own line.
    pub fn lines(&self) -> Vec<(String, bool)> {
        let failed = self.not_put_back();
        let mut v: Vec<(String, bool)> = self
            .runs
            .iter()
            .map(|r| {
                let what = match (&r.owner, r.restorable(), self.dry_run) {
                    (Some(o), false, _) => {
                        format!("skipped: its issei (pid {}) is still running", o.pid)
                    }
                    (None, false, _) => "skipped: still running".into(),
                    (_, true, true) => {
                        format!(
                            "would restore: {}, {}",
                            r.would(),
                            count(r.apps.len(), "app")
                        )
                    }
                    (_, true, false) if r.outcomes() => r.done(),
                    (_, true, false) => match r.errors_about(&failed).len() {
                        // 1.6.3: a file found back already is not put back,
                        // and a run with none put back is only closed.
                        0 => match (r.files.len() - r.resolved(), r.resolved()) {
                            (0, 0) => format!("closed: no file, {}", count(r.apps.len(), "app")),
                            (0, b) => format!(
                                "closed: {} back already, {}",
                                count(b, "file"),
                                count(r.apps.len(), "app")
                            ),
                            (n, 0) => format!(
                                "restored: {}, {}",
                                count(n, "file"),
                                count(r.apps.len(), "app")
                            ),
                            (n, b) => format!(
                                "restored: {}, {b} back already, {}",
                                count(n, "file"),
                                count(r.apps.len(), "app")
                            ),
                        },
                        n if n >= r.files.len() => {
                            format!("{} could not be put back: still open", count(n, "file"))
                        }
                        n => format!(
                            "{n} of {} could not be put back: still open",
                            count(r.files.len(), "file")
                        ),
                    },
                };
                (format!("{}  {what}", r.title()), !r.restorable())
            })
            .collect();
        v.push((self.summary(), false));
        for e in &self.errors {
            v.push((format!("error  {}", flat(e)), false));
        }
        v
    }
}

/// One saved run profile of `profile list --json`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub apps: Vec<Value>,
    /// Issei 3.0.0's profile made for each app (`"default": true`): the
    /// app's own project row already launches it, so Run leaves it out.
    #[serde(default)]
    pub default: bool,
}

pub fn profiles(json: &str) -> Result<Vec<Profile>, String> {
    serde_json::from_str(json).map_err(|e| format!("profile list: {e}"))
}

impl Profile {
    /// Made by Issei for one app (3.0.0): not listed in Run.
    pub fn generated(&self) -> bool {
        self.default
    }
}

/// A story of `story list --json` (and `story show --json`, which adds
/// the text, the notes and the transcript's size).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Story {
    pub key: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub issue_type: Option<String>,
    #[serde(default)]
    pub repos: Vec<Repo>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub transcript_lines: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Repo {
    pub project: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub branch: Option<String>,
}

pub fn stories(json: &str) -> Result<Vec<Story>, String> {
    serde_json::from_str(json).map_err(|e| format!("story list: {e}"))
}

pub fn story(json: &str) -> Result<Story, String> {
    serde_json::from_str(json).map_err(|e| format!("story show: {e}"))
}

// ───────── 3.26.0: Issei 3.1.0's `story find` ─────────

/// The first Issei with `story find <query> [--all] --json` (and whose
/// `story add` takes a lower-case key).
pub const STORY_FIND: (u32, u32, u32) = (3, 1, 0);
/// What `story find` exit 3 (no Jira URL, no token, a 401 or 403) says:
/// where Pluck sets them (Run › Projects › Token).
pub const JIRA_UNSET: &str = "set the Jira address and token in Run › Projects › Token \
     (Settings › Jira URL, then Set Jira token)";

/// An issue of `story find --json` (Issei 3.1.0): `stored` when it is one
/// of your stories already.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Issue {
    pub key: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// The display name.
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub updated: Option<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub stored: bool,
}

impl Issue {
    /// `KEY  status  summary  assignee`, what is missing left out.
    pub fn line(&self) -> String {
        [
            Some(self.key.as_str()),
            self.status.as_deref(),
            Some(self.summary.as_str()),
            self.assignee.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ")
    }

    /// 3.33.0, a row of yours at Stories that is not stored: `KEY
    /// summary`.
    pub fn mine_line(&self) -> String {
        match self.summary.trim() {
            "" => self.key.clone(),
            sum => format!("{}  {sum}", self.key),
        }
    }

    /// Its hint: `Jira · <status> · not added` (`Jira · not added`
    /// without a status).
    pub fn mine_hint(&self) -> String {
        match self
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(st) => format!("Jira · {st} · not added"),
            None => "Jira · not added".into(),
        }
    }
}

pub fn issues(json: &str) -> Result<Vec<Issue>, String> {
    serde_json::from_str(json).map_err(|e| format!("story find: {e}"))
}

impl Story {
    /// The row's hint: `state · status` (the state alone without one).
    pub fn hint(&self) -> String {
        match self.status.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => format!("{} · {s}", self.state),
            None => self.state.clone(),
        }
    }

    /// `story show`, readable.
    pub fn text(&self, home: Option<&std::path::Path>) -> String {
        let opt = |o: &Option<String>| o.clone().filter(|s| !s.is_empty()).unwrap_or("-".into());
        let mut t = format!(
            "{}  {}\n\n\
             state       {}\n\
             status      {}\n\
             type        {}\n\
             source      {}\n\
             url         {}\n",
            self.key,
            self.summary,
            self.state,
            opt(&self.status),
            opt(&self.issue_type),
            self.source,
            opt(&self.url),
        );
        if self.repos.is_empty() {
            t.push_str("repos       none yet\n");
        }
        for (i, r) in self.repos.iter().enumerate() {
            t.push_str(&format!(
                "{}{}  {}  {}\n",
                if i == 0 {
                    "repos       "
                } else {
                    "            "
                },
                r.project,
                tilde(&r.root, home),
                r.branch.as_deref().unwrap_or("(no branch)")
            ));
        }
        if let Some(n) = self.transcript_lines {
            t.push_str(&format!("transcript  {n} line(s)\n"));
        }
        if let Some(d) = self.description.as_deref().filter(|d| !d.trim().is_empty()) {
            t.push_str(&format!("\n{}\n", d.trim_end()));
        }
        if let Some(n) = self.notes.as_deref().filter(|n| !n.trim().is_empty()) {
            t.push_str(&format!("\nnotes\n{}\n", n.trim_end()));
        }
        t
    }
}

/// `lint --json`: `{findings: [...], errors: n}` (exit 1 when errors).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Lint {
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub errors: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Finding {
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub detail: String,
}

pub fn lint(json: &str) -> Result<Lint, String> {
    serde_json::from_str(json).map_err(|e| format!("lint: {e}"))
}

impl Lint {
    /// Errors first, then warnings, each in Issei's order.
    pub fn sorted(&self) -> Vec<&Finding> {
        let mut v: Vec<&Finding> = self.findings.iter().collect();
        v.sort_by_key(|f| f.severity != "error");
        v
    }

    /// `2 errors · 3 warnings`, `clean`.
    pub fn tally(&self) -> String {
        let warns = self.findings.len() - self.errors.min(self.findings.len());
        let n = |c: usize, w: &str| format!("{c} {w}{}", if c == 1 { "" } else { "s" });
        match (self.errors, warns) {
            (0, 0) => "clean".into(),
            (e, 0) => n(e, "error"),
            (0, w) => n(w, "warning"),
            (e, w) => format!("{} · {}", n(e, "error"), n(w, "warning")),
        }
    }
}

impl Finding {
    /// `error  demo-shop/demo-api/qa API_TOKEN: blank (detail)`.
    pub fn line(&self) -> String {
        let mut place = self.project.clone();
        for p in [&self.app, &self.env].into_iter().flatten() {
            place.push('/');
            place.push_str(p);
        }
        if let Some(k) = &self.key {
            place.push(' ');
            place.push_str(k);
        }
        let label = if self.label.is_empty() {
            &self.kind
        } else {
            &self.label
        };
        let detail = if self.detail.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.detail)
        };
        format!("{:<5}  {place}: {label}{detail}", self.severity)
    }

    /// Its detail view.
    pub fn text(&self) -> String {
        let opt = |o: &Option<String>| o.clone().unwrap_or("-".into());
        let mut t = format!(
            "{}\n\n\
             severity    {}\n\
             kind        {}\n\
             project     {}\n\
             app         {}\n\
             env         {}\n\
             key         {}\n",
            self.line(),
            self.severity,
            self.kind,
            self.project,
            opt(&self.app),
            opt(&self.env),
            opt(&self.key),
        );
        if !self.detail.is_empty() {
            t.push_str(&format!("detail      {}\n", self.detail));
        }
        if let (Some(app), Some(env)) = (&self.app, &self.env) {
            t.push_str(&format!(
                "\nEnv › {} › {env} › {app} has the key (Enter edits it there).\n",
                self.project
            ));
        }
        t
    }
}

/// `doctor --json`, readable: the local model servers, the ACP command,
/// Kludge's store, the agent, the verdict.
pub fn doctor_text(json: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("doctor: {e}"))?;
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut t = String::from("local model servers\n");
    let servers = v["servers"].as_array().cloned().unwrap_or_default();
    if servers.is_empty() {
        t.push_str("  none set\n");
    }
    for srv in &servers {
        let what = if srv["ok"].as_bool() == Some(true) {
            let n = srv["models"].as_array().map_or(0, Vec::len);
            format!("{n} model(s)")
        } else {
            format!("down: {}", super::super::cli::one_line(&s(&srv["error"])))
        };
        t.push_str(&format!(
            "  {:<10} {:<28} {what}\n",
            s(&srv["name"]),
            s(&srv["url"])
        ));
    }
    let acp = &v["acp"];
    let command = acp["command"]
        .as_array()
        .map(|a| a.iter().map(s).collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let path = match acp["path"].as_str() {
        Some(p) => p.to_string(),
        None => "not found".into(),
    };
    t.push_str(&format!("acp command   {command}   {path}\n"));
    t.push_str(&match &v["kludge"] {
        Value::Null => "kludge store  none (fine: nothing needs it)\n".to_string(),
        // Issei 2.0.6 reads Kludge 7.x through its CLI: `via` says how,
        // and `error` is Kludge's own line when it did not answer.
        k => match (k["via"].as_str(), k["error"].as_str(), k["repos"].as_u64()) {
            (_, Some(e), _) => format!("kludge        did not answer: {e}\n"),
            (Some("encrypted"), ..) => format!(
                "kludge store  {}   encrypted (kludge 7.x); read through kludge, which is not on PATH\n",
                s(&k["path"])
            ),
            (Some("cli"), _, Some(n)) => format!(
                "kludge        {}   {n} repo(s) indexed (through kludge)\n",
                s(&k["command"])
            ),
            (_, _, n) => format!(
                "kludge store  {}   {} repo(s) indexed\n",
                s(&k["path"]),
                n.map_or("?".to_string(), |n| n.to_string())
            ),
        },
    });
    t.push_str(&format!("work: agent   {}\n", s(&v["agent"])));
    let verdict = &v["verdict"];
    let action = s(&verdict["action"]);
    let to = match verdict["to"].as_str() {
        Some(to) if action == "set" => format!(" {to}"),
        _ => String::new(),
    };
    let applied = if verdict["applied"].as_bool() == Some(true) {
        " (applied)"
    } else {
        ""
    };
    t.push_str(&format!(
        "\n→ {action}{to}{applied}: {}\n",
        s(&verdict["why"])
    ));
    Ok(t)
}

/// The venv an app runs in, from 2.1.0's `planned`: `{"path", "source":
/// "found"|"set", "found_in": <dir>|null, "via": "env"|"activate"}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Venv {
    pub path: String,
    /// The app's *venv* setting named it (not found by looking).
    pub set: bool,
    /// Where the look found it.
    pub found_in: Option<String>,
    /// It runs through its own `bin/activate`.
    pub activate: bool,
}

impl Venv {
    fn of(v: &Value) -> Option<Self> {
        Some(Self {
            path: v["path"].as_str()?.to_string(),
            set: v["source"].as_str() == Some("set"),
            found_in: v["found_in"].as_str().map(str::to_string),
            activate: v["via"].as_str() == Some("activate"),
        })
    }

    /// `venv ~/src/x/.venv (found in ~/src/x)`, `venv ~/v (set) · via
    /// activate`.
    pub fn words(&self, home: Option<&std::path::Path>) -> String {
        let from = match (&self.found_in, self.set) {
            (_, true) => "set".to_string(),
            (Some(d), false) => format!("found in {}", tilde(d, home)),
            (None, false) => "found".to_string(),
        };
        format!(
            "venv {} ({from}){}",
            tilde(&self.path, home),
            if self.activate {
                " · via activate"
            } else {
                ""
            }
        )
    }
}

/// The plan's venv lines (2.1.0), one per app that `planned` gave a
/// `venv`: where it is, or `venv none` for a Python app without one (an
/// app the `NO_VENV` warning named, `python`); nothing for any other app
/// without one, nor before 2.1.0 (`venvs` empty). `w`: the app column.
pub fn venv_lines(
    venvs: &[(String, Option<Venv>)],
    python: &std::collections::BTreeSet<String>,
    w: usize,
    home: Option<&std::path::Path>,
) -> Vec<String> {
    venvs
        .iter()
        .filter_map(|(app, v)| match v {
            Some(v) => Some(format!("{app:<w$}  {}", v.words(home))),
            None if python.contains(app) => Some(format!("{app:<w$}  venv none")),
            None => None,
        })
        .collect()
}

/// One line of `launch --json`.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `level`: `error`, `warn`, 2.1.0's `info`; any other (a newer
    /// Issei's) reads as info: shown dim, never counted, never `--force`.
    Preflight {
        level: String,
        app: Option<String>,
        text: String,
    },
    Planned {
        apps: Vec<(String, Option<u64>)>,
        /// 2.1.0: each app's venv (None: it has none); empty before.
        venvs: Vec<(String, Option<Venv>)>,
    },
    Env {
        app: String,
        backed_up: bool,
        /// 1.8.0: the policy used, and how many of the project file's own
        /// keys it kept.
        policy: Option<String>,
        kept: Option<u64>,
        /// 2.0.7: the run whose leftover backup was put back before this
        /// `.env` was written (None before 2.0.7, and when there was none).
        restored_run: Option<String>,
    },
    Pre {
        app: String,
        phase: String,
        ok: Option<bool>,
    },
    Spawned {
        app: String,
        pid: u64,
    },
    Output {
        app: String,
        stderr: bool,
        line: String,
    },
    Up {
        app: String,
    },
    Done {
        app: String,
    },
    Exited {
        app: String,
        code: Option<i64>,
        signal: Option<i64>,
    },
    Fail {
        app: String,
        reason: String,
    },
    AllUp,
    Teardown {
        reason: String,
        culprits: Vec<String>,
    },
    Stopping {
        signal: String,
    },
    LaunchJson {
        path: String,
    },
    Down {
        restored: u64,
        errors: Vec<String>,
    },
    /// A `type` this Pluck does not know (a newer Issei's).
    Other(String),
}

/// A line of `launch --json`; None when it is not an event (not JSON,
/// no `type`).
pub fn event(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let o = |k: &str| v[k].as_str().map(str::to_string);
    let strings = |k: &str| {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(match v["type"].as_str()? {
        "preflight" => Event::Preflight {
            level: s("level"),
            app: o("app"),
            text: s("text"),
        },
        "planned" => Event::Planned {
            apps: v["apps"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| {
                            (
                                x["app"].as_str().unwrap_or("").to_string(),
                                x["port"].as_u64(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            // Only the apps with the key: none before 2.1.0.
            venvs: v["apps"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            let venv = x.get("venv")?;
                            Some((x["app"].as_str().unwrap_or("").to_string(), Venv::of(venv)))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        "env" => Event::Env {
            app: s("app"),
            backed_up: v["backed_up"].as_bool().unwrap_or(false),
            policy: o("policy"),
            kept: v["kept"].as_u64(),
            // A run id: a number, or a string as some ids are.
            restored_run: match &v["restored_run"] {
                Value::Number(n) => Some(n.to_string()),
                Value::String(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            },
        },
        "pre" => Event::Pre {
            app: s("app"),
            phase: s("phase"),
            ok: v["ok"].as_bool(),
        },
        "spawned" => Event::Spawned {
            app: s("app"),
            pid: v["pid"].as_u64().unwrap_or(0),
        },
        "output" => Event::Output {
            app: s("app"),
            stderr: v["stream"].as_str() == Some("stderr"),
            line: s("line"),
        },
        "up" => Event::Up { app: s("app") },
        "done" => Event::Done { app: s("app") },
        "exited" => Event::Exited {
            app: s("app"),
            code: v["code"].as_i64(),
            signal: v["signal"].as_i64(),
        },
        "fail" => Event::Fail {
            app: s("app"),
            reason: s("reason"),
        },
        "all_up" => Event::AllUp,
        "teardown" => Event::Teardown {
            reason: s("reason"),
            culprits: strings("culprits"),
        },
        "stopping" => Event::Stopping {
            signal: s("signal"),
        },
        "launch_json" => Event::LaunchJson { path: s("path") },
        "down" => Event::Down {
            restored: v["restored"].as_u64().unwrap_or(0),
            errors: strings("errors"),
        },
        other => Event::Other(other.to_string()),
    })
}

/// `1 file restored`, `2 files restored`, `no file restored`.
pub fn restored_words(n: u64) -> String {
    match n {
        0 => "no file restored".into(),
        1 => "1 file restored".into(),
        n => format!("{n} files restored"),
    }
}

/// `stopping.signal` (1.6.0: SIGINT, SIGTERM, SIGHUP, `parent exited`,
/// `stdout closed`) as a run line.
pub fn stopping_words(signal: &str) -> String {
    match signal {
        "SIGINT" => "stopping (SIGINT, Ctrl+C)".into(),
        "SIGHUP" => "stopping (SIGHUP: its terminal went away)".into(),
        "parent exited" => "stopping: the process that started it exited".into(),
        "stdout closed" => "stopping: nothing reads its output any more".into(),
        s => format!("stopping ({s})"),
    }
}

/// 1.8.0's `policy` and `kept` of an `env` event: `, project-wins, 1 key
/// kept`; `, replace` (it keeps none); nothing before 1.8.0.
fn policy_said(policy: Option<&str>, kept: Option<u64>) -> String {
    match (policy, kept) {
        (None, _) => String::new(),
        (Some(p), Some(n)) if p != "replace" => {
            format!(", {p}, {n} key{} kept", if n == 1 { "" } else { "s" })
        }
        (Some(p), _) => format!(", {p}"),
    }
}

/// Whether a pre-flight line of `level` is a warning or an error (what
/// refuses a launch); 2.1.0's `info`, and a level this Pluck does not
/// know, are neither.
pub fn preflight_counts(level: &str) -> bool {
    matches!(level, "warn" | "error")
}

/// What a run line of `event` reads as: its text and whether it is dim
/// (`w`: the app column's width).
pub fn event_line(ev: &Event, w: usize) -> (String, bool) {
    let col = |app: &str| format!("{app:<w$}");
    match ev {
        Event::Preflight { level, app, text } => (
            format!("{level:<5}  {}  {text}", col(app.as_deref().unwrap_or(""))),
            // 2.1.0's `info` (the venv an app runs in): something to know,
            // nothing to fix.
            !preflight_counts(level),
        ),
        Event::Planned { apps, .. } => (
            format!(
                "starting  {}",
                apps.iter()
                    .map(|(a, p)| match p {
                        Some(p) => format!("{a}:{p}"),
                        None => a.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("  ")
            ),
            false,
        ),
        Event::Env {
            app,
            backed_up,
            policy,
            kept,
            restored_run,
        } => (
            format!(
                "{}  .env written{}{}{}",
                col(app),
                if *backed_up {
                    " (the original kept aside)"
                } else {
                    ""
                },
                policy_said(policy.as_deref(), *kept),
                restored_run
                    .as_ref()
                    .map(|r| format!(", the backup run {r} left was put back first"))
                    .unwrap_or_default()
            ),
            true,
        ),
        Event::Pre { app, phase, ok } => match (phase.as_str(), ok) {
            ("done", Some(false)) => (format!("{}  pre-step failed", col(app)), false),
            ("done", _) => (format!("{}  pre-step done", col(app)), true),
            _ => (format!("{}  pre-step running", col(app)), true),
        },
        Event::Spawned { app, pid } => (format!("{}  started (pid {pid})", col(app)), true),
        Event::Output { app, stderr, line } => {
            let bar = if *stderr { "!" } else { "|" };
            (format!("{} {bar} {line}", col(app)), *stderr)
        }
        Event::Up { app } => (format!("{}  up", col(app)), false),
        Event::Done { app } => (format!("{}  done", col(app)), false),
        Event::Exited { app, code, signal } => (
            format!(
                "{}  exited ({})",
                col(app),
                match (code, signal) {
                    (Some(c), _) => format!("code {c}"),
                    (None, Some(s)) => format!("signal {s}"),
                    (None, None) => "no status".into(),
                }
            ),
            true,
        ),
        // 2.1.0's import-error explanation: each `; ` part on a line of
        // its own under the first, every word kept.
        Event::Fail { app, reason } if reason.contains(IMPORT_HINT) => (
            format!(
                "fail {app}: {}",
                reason.split("; ").collect::<Vec<_>>().join(FAIL_MORE)
            ),
            false,
        ),
        Event::Fail { app, reason } => (format!("fail {app}: {reason}"), false),
        Event::AllUp => ("all up".into(), false),
        Event::Teardown { reason, culprits } => (
            format!(
                "tearing down: {reason}{}",
                if culprits.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", culprits.join(", "))
                }
            ),
            reason == "stopped",
        ),
        Event::Stopping { signal } => (stopping_words(signal), true),
        Event::LaunchJson { path } => (format!("wrote {path}"), true),
        Event::Down { restored, errors } => (
            format!(
                "torn down · {}{}",
                restored_words(*restored),
                if errors.is_empty() {
                    String::new()
                } else {
                    format!(" · errors: {}", errors.join("; "))
                }
            ),
            false,
        ),
        Event::Other(t) => (format!("({t})"), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = include_str!("../testdata/issei-list.json");
    const ENV_SHOW: &str = include_str!("../testdata/issei-env-show.json");
    const PROFILES: &str = include_str!("../testdata/issei-profile-list.json");
    const STORIES: &str = include_str!("../testdata/issei-story-list.json");
    const STORY: &str = include_str!("../testdata/issei-story-show.json");
    const LINT: &str = include_str!("../testdata/issei-lint.json");
    const DOCTOR: &str = include_str!("../testdata/issei-doctor.json");
    const LAUNCH: &str = include_str!("../testdata/issei-launch.jsonl");
    const RESTORE_DRY: &str = include_str!("../testdata/issei-restore-dry.json");
    const RESTORE_OWNERLESS: &str = include_str!("../testdata/issei-restore-dry-ownerless.json");
    const RESTORE_NONE: &str = include_str!("../testdata/issei-restore-none.json");
    const RESTORE_LOST_STOPPED: &str = include_str!("../testdata/issei-restore-lost-stopped.json");
    const RESTORE_DRY_LIVE: &str = include_str!("../testdata/issei-restore-dry-live.json");
    const STATES_DRY: &str = include_str!("../testdata/issei-restore-states-dry.json");
    const STATES: &str = include_str!("../testdata/issei-restore-states.json");
    const STATES_GONE_DRY: &str = include_str!("../testdata/issei-restore-states-gone-dry.json");
    const STATES_RESOLVED: &str = include_str!("../testdata/issei-restore-states-resolved.json");
    const STATES_UNWRITABLE: &str =
        include_str!("../testdata/issei-restore-states-unwritable.json");
    const STATES_UNWRITABLE_AFTER: &str =
        include_str!("../testdata/issei-restore-states-unwritable-after.json");
    const OUTCOME_DRY: &str = include_str!("../testdata/issei-restore-outcomes-dry.json");
    const OUTCOME_RESTORE: &str = include_str!("../testdata/issei-restore-outcomes.json");
    const OUTCOME_AFTER: &str = include_str!("../testdata/issei-restore-outcomes-after.json");
    const OUTCOME_FIXED_DRY: &str =
        include_str!("../testdata/issei-restore-outcomes-fixed-dry.json");
    const OUTCOME_AGAIN: &str = include_str!("../testdata/issei-restore-outcomes-again.json");
    const OUTCOME_SKIP: &str = include_str!("../testdata/issei-restore-outcomes-skip.json");
    const ENV_SET: &str = include_str!("../testdata/issei-env-set.json");
    const ENV_UNSET: &str = include_str!("../testdata/issei-env-unset.json");
    /// 2.0.0's `doctor --json` with its `store` (written from the
    /// contract in docs/plans/pluck-move-mac.md, not measured: 2.0.0 is
    /// not out; fake recipient and paths).
    const DOCTOR_20: &str = include_str!("../testdata/issei-2.0-doctor.json");
    /// 2.0.0's two lines for a store this Mac cannot open (the contract's).
    const NO_KEY: &str = include_str!("../testdata/issei-store-no-key.txt");
    const WRONG_KEY: &str = include_str!("../testdata/issei-store-wrong-key.txt");

    #[test]
    fn the_version_is_read_from_its_line() {
        assert_eq!(version("issei 1.5.0\n"), Some((1, 5, 0)));
        assert_eq!(version("issei 1.4.0-rc.1"), Some((1, 4, 0)));
        assert_eq!(version("issei"), None);
        assert!(version("issei 1.3.2").unwrap() < NEWEST_NEEDED);
    }

    #[test]
    fn projects_and_their_apps_read_as_rows_and_a_detail() {
        let p = projects(LIST).unwrap();
        assert_eq!(
            p.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(),
            ["demo-shop", "demo-web"]
        );
        let api = &p[0].apps[0];
        assert_eq!(api.id, "demo-api");
        assert_eq!(api.hint(), "node · service · 4517");
        let home = std::path::Path::new("/Users/me");
        let t = api.text(&p[0], Some(home));
        assert!(t.contains("dir         ~/src/demo-shop/api"), "{t}");
        assert!(t.contains("ports       local 4517 · dev 4517 · qa 4517 · prod 4517"));
        assert!(t.contains("run         npm run start"));
        assert!(t.contains("debug       node '--inspect=127.0.0.1:{debug_port}' server.js"));
        assert!(t.contains("required    PORT"));
        assert_eq!(tilde("/Users/me/src/x", Some(home)), "~/src/x");
        assert_eq!(tilde("/Users/meme/x", Some(home)), "/Users/meme/x");
    }

    #[test]
    fn env_rows_become_entries_of_the_project_masked_as_issei_says() {
        let e = env_entries(ENV_SHOW).unwrap();
        let token = e
            .iter()
            .find(|x| x.part == "local/demo-api" && x.key == "API_TOKEN")
            .unwrap();
        assert!(token.secret && token.masked && token.hide);
        assert_eq!(token.value, ISSEI_MASK);
        let port = e.iter().find(|x| x.key == "PORT").unwrap();
        assert_eq!((port.value.as_str(), port.hide), ("4517", false));
        assert_eq!(
            said("demo-shop/demo-api qa K: created\n").as_deref(),
            Some("demo-shop/demo-api qa K: created")
        );
    }

    #[test]
    fn profiles_stories_lint_and_doctor_read() {
        let p = profiles(PROFILES).unwrap();
        assert_eq!(p[1].name, "shop-local");
        assert_eq!((p[1].env.as_str(), p[1].mode.as_str()), ("local", "run"));
        assert!(!p[1].generated(), "no `default` field: listed as before");
        let s = stories(STORIES).unwrap();
        assert_eq!((s[0].key.as_str(), s[0].hint().as_str()), ("DEMO-1", "new"));
        let full = story(STORY).unwrap();
        let t = full.text(Some(std::path::Path::new("/Users/me")));
        assert!(t.starts_with("DEMO-1  Add a fake refund endpoint\n"), "{t}");
        assert!(t.contains("repos       demo-shop  ~/src/demo-shop  (no branch)"));
        assert!(t.contains("transcript  0 line(s)"));
        assert!(t.contains("The demo API needs a fake refund route"));
        let l = lint(LINT).unwrap();
        assert_eq!(l.errors, 6);
        assert_eq!(l.tally(), "6 errors · 9 warnings");
        let sorted = l.sorted();
        assert!(sorted[..6].iter().all(|f| f.severity == "error"));
        assert!(
            sorted[0]
                .line()
                .starts_with("error  demo-shop/demo-api/local PORT: duplicate port (")
        );
        let blank = sorted
            .iter()
            .find(|f| f.kind == "blank" && f.env.as_deref() == Some("prod"))
            .unwrap();
        assert_eq!(
            blank.line(),
            "warn   demo-shop/demo-api/prod API_TOKEN: blank"
        );
        assert_eq!(
            lint(r#"{"findings":[],"errors":0}"#).unwrap().tally(),
            "clean"
        );
        let d = doctor_text(DOCTOR).unwrap();
        assert!(
            d.contains("aalpaca    http://127.0.0.1:11435       8 model(s)"),
            "{d}"
        );
        assert!(d.contains("acp command   copilot --acp   /opt/homebrew/bin/copilot"));
        assert!(d.contains("kludge store  none"));
        assert!(d.contains("→ keep: a local server answers"));
    }

    #[test]
    fn issei_2_0s_doctor_with_its_store_reads_as_before() {
        let d = doctor_text(DOCTOR_20).unwrap();
        assert!(
            d.contains("aalpaca    http://127.0.0.1:11435       8 model(s)"),
            "{d}"
        );
        assert!(d.contains("ollama     http://127.0.0.1:11434       down: connection refused"));
        assert!(d.contains("acp command   copilot --acp   /opt/homebrew/bin/copilot"));
        assert!(d.contains("kludge store  none"));
        assert!(d.contains("work: agent   auto"));
        assert!(d.contains("→ keep: a local server answers"));
        // Only `store` is new.
        let mut v: Value = serde_json::from_str(DOCTOR_20).unwrap();
        let store = v.as_object_mut().unwrap().remove("store").unwrap();
        assert_eq!(store["key"]["service"], "dev.dhishumb.issei");
        assert_eq!(doctor_text(&v.to_string()).unwrap(), d);
    }

    #[test]
    fn issei_2_0_6s_kludge_line_says_how_it_was_read() {
        let with = |k: Value| {
            let mut v: Value = serde_json::from_str(DOCTOR_20).unwrap();
            v["kludge"] = k;
            doctor_text(&v.to_string()).unwrap()
        };
        let cli = with(
            serde_json::json!({"path": "/Users/me/.kludge/kludge.db", "repos": 1,
            "via": "cli", "command": "/Users/me/.local/bin/kludge", "error": null}),
        );
        assert!(
            cli.contains(
                "kludge        /Users/me/.local/bin/kludge   1 repo(s) indexed (through kludge)"
            ),
            "{cli}"
        );
        let refused = "kludge: this build cannot read the store key without a prompt (account db-key); \
                       run in a terminal: kludge db unlock";
        let down = with(
            serde_json::json!({"path": "/Users/me/.kludge/kludge.db", "repos": null,
            "via": "cli", "command": "/Users/me/.local/bin/kludge", "error": refused}),
        );
        assert!(
            down.contains(&format!("kludge        did not answer: {refused}")),
            "{down}"
        );
        assert!(!down.contains("0 repo(s)"), "{down}");
        let enc = with(
            serde_json::json!({"path": "/Users/me/.kludge/kludge.db", "repos": null,
            "via": "encrypted", "command": null, "error": null}),
        );
        assert!(
            enc.contains("encrypted (kludge 7.x); read through kludge, which is not on PATH"),
            "{enc}"
        );
        // Before 2.0.6: no `via`, as it always was.
        let old = with(serde_json::json!({"path": "/Users/me/.kludge/kludge.db", "repos": 3}));
        assert!(
            old.contains("kludge store  /Users/me/.kludge/kludge.db   3 repo(s) indexed"),
            "{old}"
        );
    }

    /// `seal_word` with a doctor answer, and whether it was asked.
    fn seal(version: &str, doctor: Option<&str>) -> (String, bool) {
        let asked = std::cell::Cell::new(false);
        let w = seal_word(version, || {
            asked.set(true);
            doctor.map(str::to_string)
        });
        (w, asked.get())
    }

    /// The 2.0.0 doctor fixture with `store.recovery` set to `r`.
    fn doctor_with(r: Value) -> String {
        let mut v: Value = serde_json::from_str(DOCTOR_20).unwrap();
        v["store"]["recovery"] = r;
        v.to_string()
    }

    #[test]
    fn the_seal_word_reads_store_recovery_from_issei_2_0s_doctor() {
        let v = "issei 2.0.0\n";
        assert_eq!(
            seal(v, Some(DOCTOR_20)),
            ("sealed to the current key".into(), true)
        );
        // The fixture names `sealed_to`: an older key, and the fix.
        assert_eq!(
            seal("issei 2.1.3", Some(&doctor_with("stale".into()))).0,
            "sealed to an older key; run `issei store seal`"
        );
        assert_eq!(
            seal(v, Some(&doctor_with("none".into()))).0,
            "unknown (no recovery key)"
        );
        assert_eq!(
            seal(v, None),
            ("unknown (issei doctor --json failed)".into(), true)
        );
        // Unreadable, no `store`, no `recovery`, not a string, a new word.
        let mut no_store: Value = serde_json::from_str(DOCTOR_20).unwrap();
        no_store.as_object_mut().unwrap().remove("store");
        let mut no_recovery: Value = serde_json::from_str(DOCTOR_20).unwrap();
        no_recovery["store"]
            .as_object_mut()
            .unwrap()
            .remove("recovery");
        for bad in [
            "not json".to_string(),
            String::new(),
            "[]".into(),
            no_store.to_string(),
            no_recovery.to_string(),
            doctor_with(Value::Null),
            doctor_with(3.into()),
            doctor_with("resealing".into()),
        ] {
            assert_eq!(seal(v, Some(&bad)), ("unknown".into(), true), "{bad}");
        }
    }

    #[test]
    fn below_issei_2_0_the_seal_word_needs_it_and_doctor_is_not_asked() {
        for v in ["issei 1.8.0\n", "issei 1.99.99", "issei", "", "not issei"] {
            assert_eq!(
                seal(v, Some(DOCTOR_20)),
                ("needs Issei 2.0.0".into(), false),
                "{v:?}"
            );
        }
        // A 2.0.0 pre-release is 2.0.0 (as `version` reads it).
        assert!(seal("issei 2.0.0-rc.1", Some(DOCTOR_20)).1);
    }

    #[test]
    fn issei_2_0_2_keychain_refusals_are_their_lines_and_in_use_is_retry_later() {
        for said in [
            include_str!("../testdata/issei-2.0.2-not-allowed-stderr.txt"),
            include_str!("../testdata/issei-2.0.2-keychain-locked-stderr.txt"),
            include_str!("../testdata/issei-2.0.2-key-unreadable-stderr.txt"),
        ] {
            assert_eq!(store_closed(said).as_deref(), Some(said.trim()), "{said}");
            // Coloured, after another line.
            let noisy = format!("note\n\u{1b}[31m{}\u{1b}[0m\n", said.trim());
            assert_eq!(store_closed(&noisy).as_deref(), Some(said.trim()));
        }
        let busy = include_str!("../testdata/issei-2.0.3-in-use-stderr.txt");
        assert_eq!(
            store_closed(busy),
            Some(format!("{} (try again in a moment)", busy.trim()))
        );
        assert!(!busy.contains("--apply"));
    }

    #[test]
    fn a_closed_store_is_its_line_verbatim_and_anything_else_none() {
        let no_key = NO_KEY.trim_end();
        let wrong = WRONG_KEY.trim_end();
        assert_eq!(
            store_closed(NO_KEY).as_deref(),
            Some(
                "issei: the store is encrypted but this Mac's Keychain has no key for it \
                 (account db-key); restore it with: issei store recover, or issei store \
                 import <export>"
            )
        );
        assert_eq!(store_closed(WRONG_KEY).as_deref(), Some(wrong));
        // Any line of it, coloured or indented.
        let noisy = format!("recovery: key sealed to age1x\n\u{1b}[31m  {no_key}\u{1b}[0m\nmore\n");
        assert_eq!(store_closed(&noisy).as_deref(), Some(no_key));
        for other in [
            "",
            "issei: no project `nope`\n",
            "error: unrecognized subcommand 'store'\n",
            "issei: store import: that passphrase does not open x.issei\n",
            "the store is encrypted but this Mac's Keychain has no key for it\n",
        ] {
            assert_eq!(store_closed(other), None, "{other:?}");
        }
    }

    #[test]
    fn launch_events_read_as_run_lines() {
        let evs: Vec<Event> = LAUNCH.lines().filter_map(event).collect();
        assert_eq!(evs.len(), LAUNCH.lines().count(), "every line is an event");
        let lines: Vec<String> = evs.iter().map(|e| event_line(e, 8).0).collect();
        assert_eq!(lines[0], "starting  demo-api:4517");
        assert!(lines.contains(&"demo-api | demo api listening on 127.0.0.1:4517".to_string()));
        assert!(lines.contains(&"demo-api ! a line on stderr".to_string()));
        assert!(lines.contains(&"demo-api  up".to_string()));
        assert!(lines.contains(&"all up".to_string()));
        assert!(lines.contains(&"stopping (SIGTERM)".to_string()));
        assert_eq!(lines.last().unwrap(), "torn down · 1 file restored");
        assert_eq!(event("not json"), None);
        assert_eq!(
            event(r#"{"type":"bloom"}"#),
            Some(Event::Other("bloom".into()))
        );
        assert_eq!(restored_words(2), "2 files restored");
    }

    #[test]
    fn a_dry_run_tells_crashed_runs_from_live_and_ownerless_ones() {
        let p = restore_plan(RESTORE_DRY).unwrap();
        assert!(p.dry_run);
        assert_eq!(
            (p.crashed(), p.restorable(), p.ownerless()),
            (vec![1], vec![1], 0)
        );
        assert_eq!(p.runs[0].owner_words(), "owner dead (pid 4569)");
        assert_eq!(p.runs[1].owner_words(), "owner alive (pid 4646)");
        assert_eq!(p.runs[0].title(), "run 1 · demo-web");
        assert_eq!(
            p.summary(),
            "would restore 1 file(s), stop 0 app(s), skipped 1 run(s) still running"
        );
        let o = restore_plan(RESTORE_OWNERLESS).unwrap();
        assert_eq!(
            (o.crashed(), o.restorable(), o.ownerless()),
            (vec![], vec![4], 1)
        );
        assert_eq!(o.runs[1].owner_words(), "owner unknown");
        let none = restore_plan(RESTORE_NONE).unwrap();
        assert_eq!(none.summary(), "nothing to restore");
    }

    #[test]
    fn a_restores_errors_are_their_own_lines_and_never_in_the_summary() {
        // 1.6.2, measured: the orphaned npm app stopped, the backup gone
        // (exit 1): no file put back, and it never reads as restored.
        let p = restore_plan(RESTORE_LOST_STOPPED).unwrap();
        let s = p.summary();
        assert_eq!(s, "no file put back, stopped 1 app(s), 1 error");
        assert_eq!(p.counts(), "no file put back, stopped 1 app(s)");
        assert!(!s.contains("/Users"), "the summary is what the log gets");
        let lines: Vec<String> = p.lines().into_iter().map(|l| l.0).collect();
        assert_eq!(
            lines,
            [
                "run 2 · demo-pay  1 file could not be put back: still open",
                s.as_str(),
                "error  /Users/me/src/demo-pay/api/.env: backup \
                 /Users/me/src/demo-pay/api/.env.issei.bak is gone and the file still holds \
                 what issei wrote; the original is lost",
            ]
        );
        let failed = p.not_put_back();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, 2);
        let home = std::path::Path::new("/Users/me");
        let t = p.runs[0].text(Some(home), &failed);
        assert!(
            t.contains(
                "error       ~/src/demo-pay/api/.env: backup ~/src/demo-pay/api/.env.issei.bak \
                 is gone"
            ),
            "{t}"
        );
        assert!(p.runs[0].hint(&failed, None).starts_with(
            "1 file could not be put back: fix it by hand, then restore again · started "
        ));
        assert!(
            !p.runs[0]
                .hint(&[(9, failed[0].1.clone())], None)
                .contains("could not"),
            "another run's error"
        );
        // An error about no file of a run (shape made up) is a line of the
        // view only; a run with one of two files kept says so.
        let mut q = p.clone();
        q.restored = 1;
        q.runs[0].files.push(RunFile {
            target: "/Users/me/src/demo-pay/web/.env".into(),
            backup: None,
            state: None,
            outcome: None,
            error: None,
            last_error: None,
        });
        q.errors.push("stop pid 9: gone".into());
        assert_eq!(q.not_put_back().len(), 1);
        assert_eq!(
            q.lines()[0].0,
            "run 2 · demo-pay  1 of 2 files could not be put back: still open"
        );
        assert_eq!(
            q.summary(),
            "restored 1 file(s), stopped 1 app(s), 2 errors"
        );
        let t = q.runs[0].text(None, &[]);
        assert!(
            t.contains("            /Users/me/src/demo-pay/web/.env  ← (no backup: removed)"),
            "{t}"
        );
        assert!(t.contains("action      restore: its issei is gone"));
    }

    #[test]
    fn a_live_runs_apps_are_running_in_1_6_2() {
        let p = restore_plan(RESTORE_DRY_LIVE).unwrap();
        assert_eq!(
            p.summary(),
            "would restore 1 file(s), stop 1 app(s), skipped 1 run(s) still running"
        );
        assert!(p.runs.iter().all(|r| r.apps.iter().all(|a| a.running)));
        assert!(
            p.runs[1]
                .hint(&[], None)
                .ends_with("1 file · 1 app (1 running)")
        );
        let t = p.runs[1].text(None, &[]);
        assert!(
            t.contains("apps        demo-shop-api  npm pid 90438  running"),
            "{t}"
        );
        assert!(t.contains("action      skip: its issei is still running it"));
    }

    #[test]
    fn issei_1_6_3_s_dry_run_gives_each_file_its_state() {
        // Measured: a run per state (backup, lost, resolved by hand,
        // delete: no original), every issei gone.
        let p = restore_plan(STATES_DRY).unwrap();
        let states: Vec<_> = p.runs.iter().map(|r| r.files[0].state).collect();
        assert_eq!(
            states,
            [
                Some(FileState::Backup),
                Some(FileState::Lost),
                Some(FileState::Resolved),
                Some(FileState::Delete)
            ]
        );
        assert_eq!((p.restored, p.resolved, p.lost), (2, Some(1), Some(1)));
        assert!(p.errors.is_empty(), "a dry run warns by `lost` only");
        assert_eq!(
            p.summary(),
            "would restore 2 file(s), 1 back already, 1 LOST (backup gone), stop 0 app(s)"
        );
        assert_eq!(p.lost_files(), 1);
        assert_eq!(
            p.runs[1].hint(&[], None),
            "1 file LOST (backup gone): fix it by hand, then restore again · started \
             2026-11-05 04:02 · owner dead (pid 26029) · 1 file · 1 app (0 running)"
        );
        assert_eq!(
            p.runs[2].hint(&[], None),
            "started 2026-11-05 04:02 · owner dead (pid 26094) · 1 file (1 back already) · 1 \
             app (0 running)"
        );
        let lines: Vec<String> = p.lines().into_iter().map(|l| l.0).collect();
        assert_eq!(
            lines[..4],
            [
                "run 1 · demo-shop  would restore: 1 file, 1 app",
                "run 2 · demo-web  would restore: no file to put back, 1 LOST (backup gone), 1 \
                 app",
                "run 3 · demo-pay  would restore: no file to put back, 1 back already, 1 app",
                "run 4 · demo-new  would restore: 1 file, 1 app",
            ]
        );
        let home = Some(std::path::Path::new("/Users/me"));
        let t: Vec<String> = p.runs.iter().map(|r| r.text(home, &[])).collect();
        assert!(
            t[0].contains(
                "files       ~/src/demo-shop/api/.env  backup\n              \
                 ~/src/demo-shop/api/.env.issei.bak goes back over it\n"
            ),
            "{}",
            t[0]
        );
        assert!(
            t[1].contains(
                "files       ~/src/demo-web/api/.env  LOST\n              the backup \
                 ~/src/demo-web/api/.env.issei.bak is gone and the file still holds what issei \
                 wrote: the original is lost; fix the file by hand, then restore again\n"
            ),
            "{}",
            t[1]
        );
        assert!(t[2].contains(
            "~/src/demo-pay/api/.env  resolved\n              nothing to do: the backup is gone \
             and the file no longer holds what issei wrote"
        ));
        assert!(t[3].contains(
            "~/src/demo-new/api/.env  delete\n              there was no original: issei's file \
             is deleted"
        ));
        // No original and the file gone already: resolved too.
        let g = restore_plan(STATES_GONE_DRY).unwrap();
        assert_eq!(g.runs[3].files[0].state, Some(FileState::Resolved));
        assert!(
            g.runs[3]
                .text(home, &[])
                .contains("nothing to do: there was no original and the file is gone already")
        );
        assert_eq!(
            g.summary(),
            "would restore 1 file(s), 2 back already, 1 LOST (backup gone), stop 0 app(s)"
        );
        // Before 1.6.3 none of it is there.
        let old = restore_plan(RESTORE_DRY).unwrap();
        assert_eq!((old.resolved, old.lost), (None, None));
        assert_eq!(old.runs[0].files[0].state, None);
    }

    #[test]
    fn issei_1_6_3_s_restore_counts_files_back_already_and_never_claims_none() {
        // Measured: the four runs restored, exit 1 for the lost one.
        let p = restore_plan(STATES).unwrap();
        assert_eq!((p.restored, p.resolved, p.lost), (2, Some(1), Some(1)));
        assert_eq!(
            p.summary(),
            "restored 2 file(s), 1 back already, 1 not put back, stopped 0 app(s)"
        );
        let lines: Vec<String> = p.lines().into_iter().map(|l| l.0).collect();
        assert_eq!(
            lines[..4],
            [
                "run 1 · demo-shop  restored: 1 file, 1 app",
                "run 2 · demo-web  1 file could not be put back: still open",
                "run 3 · demo-pay  closed: 1 file back already, 1 app",
                "run 4 · demo-new  restored: 1 file, 1 app",
            ]
        );
        assert!(lines[5].starts_with("error  /Users/me/src/demo-web/api/.env: backup"));
        // Only a file back already: exit 0, nothing put back.
        let r = restore_plan(STATES_RESOLVED).unwrap();
        assert_eq!(
            r.summary(),
            "no file put back, 1 back already, stopped 0 app(s)"
        );
        assert_eq!(
            r.lines()[0].0,
            "run 3 · demo-pay  closed: 1 file back already, 1 app"
        );
        // A dir it cannot write counts in `lost` too (measured), and the
        // next dry run still calls that file `backup`: only the last
        // restore's error says why it is listed again.
        let u = restore_plan(STATES_UNWRITABLE).unwrap();
        assert_eq!((u.lost, u.errors.len()), (Some(2), 2));
        assert_eq!(
            u.summary(),
            "no file put back, 2 back already, 2 not put back, stopped 0 app(s)"
        );
        let failed = u.not_put_back();
        let after = restore_plan(STATES_UNWRITABLE_AFTER).unwrap();
        assert_eq!(after.runs[0].files[0].state, Some(FileState::Backup));
        assert!(
            after.runs[0].hint(&failed, None).starts_with(
                "1 file could not be put back: fix it by hand, then restore again · started "
            ),
            "{}",
            after.runs[0].hint(&failed, None)
        );
        // The LOST one says so once, from the dry run.
        let h = after.runs[1].hint(&failed, None);
        assert!(
            h.starts_with("1 file LOST (backup gone): fix it by hand"),
            "{h}"
        );
        assert!(!h.contains("could not be put back"), "{h}");
        let t = after.runs[1].text(None, &failed);
        assert!(!t.contains("\nerror "), "{t}");
        assert!(
            after.runs[0]
                .text(None, &failed)
                .contains("Permission denied")
        );
    }

    #[test]
    fn issei_1_7_0_s_restore_says_each_files_outcome_and_its_dry_run_the_last_error() {
        // Measured: one run per outcome, from a scratch store.
        let dry = restore_plan(OUTCOME_DRY).unwrap();
        assert!(
            dry.runs
                .iter()
                .flat_map(|r| &r.files)
                .all(|f| f.outcome.is_none() && f.error.is_none() && f.last_error.is_none())
        );
        assert_eq!(
            dry.summary(),
            "would restore 3 file(s), 1 back already, 1 LOST (backup gone), stop 0 app(s)"
        );
        let p = restore_plan(OUTCOME_RESTORE).unwrap();
        assert_eq!(
            p.runs
                .iter()
                .flat_map(|r| r.files.iter().map(|f| f.outcome))
                .collect::<Vec<_>>(),
            [
                Some(Outcome::Resolved),
                Some(Outcome::Error),
                Some(Outcome::PutBack),
                Some(Outcome::Lost),
                Some(Outcome::Deleted)
            ]
        );
        assert_eq!(
            p.runs[1].files[0].error.as_deref(),
            Some("Permission denied (os error 13)")
        );
        // `lost` is exact now: the unwritable dir is an error, not LOST.
        assert_eq!((p.restored, p.resolved, p.lost), (2, Some(1), Some(1)));
        assert_eq!(
            p.summary(),
            "put back 1 file(s), deleted 1 (no original), 1 back already, 1 LOST (backup gone), \
             1 error, stopped 0 app(s)"
        );
        assert!(p.not_put_back().len() == 2, "the 1.6.x note still reads it");
        let lines: Vec<String> = p.lines().into_iter().map(|l| l.0).collect();
        assert_eq!(
            lines[..6],
            [
                "run 1 · demo-pay  closed: 1 file back already, 1 app",
                "run 2 · demo-ro  still open: 1 error, 1 app",
                "run 3 · demo-shop  restored: 1 file put back, 1 app",
                "run 4 · demo-web  still open: 1 file LOST (backup gone), 1 app",
                "run 5 · demo-new  restored: 1 file deleted (no original), 1 app",
                "put back 1 file(s), deleted 1 (no original), 1 back already, 1 LOST (backup \
                 gone), 1 error, stopped 0 app(s)",
            ]
        );
        assert_eq!(lines.len(), 8, "and each error");
        // The next dry run says why each file is still there, with no
        // restore seen here: the unwritable one from `last_error`, the
        // LOST one from its state alone.
        let home = std::path::Path::new("/Users/me");
        let after = restore_plan(OUTCOME_AFTER).unwrap();
        assert_eq!(
            after.runs[0].hint(&[], Some(home)),
            "last restore failed: Permission denied: fix it, then restore again · started \
             2026-11-05 04:36 · owner dead (pid 49702) · 1 file · 0 apps (0 running)"
        );
        let h = after.runs[1].hint(&[], Some(home));
        assert!(
            h.starts_with(
                "1 file LOST (backup gone): fix it by hand, then restore again · started"
            ),
            "{h}"
        );
        let t = after.runs[0].text(Some(home), &[]);
        assert!(
            t.contains(
                "files       ~/src/demo-ro/api/.env  backup\n              \
                 ~/src/demo-ro/api/.env.issei.bak goes back over it\n              last restore \
                 failed: Permission denied (os error 13); fix it, then restore again\n"
            ),
            "{t}"
        );
        assert!(!after.runs[1].text(Some(home), &[]).contains("last restore"));
        // Fixed by hand, the file is `resolved` and keeps its `last_error`
        // (measured): it is not said any more.
        let fixed = restore_plan(OUTCOME_FIXED_DRY).unwrap();
        assert!(fixed.runs[1].files[0].last_error.is_some());
        let h = fixed.runs[1].hint(&[], Some(home));
        assert!(
            h.starts_with("started ") && h.contains("1 file (1 back already)"),
            "{h}"
        );
        // A restore's answer gives the `last_error` from before it acted;
        // its outcome is what counts.
        let again = restore_plan(OUTCOME_AGAIN).unwrap();
        assert_eq!(
            again.summary(),
            "no file put back, 1 back already, 1 error, stopped 0 app(s)"
        );
        // A skipped run has no outcome.
        let skip = restore_plan(OUTCOME_SKIP).unwrap();
        assert_eq!(skip.runs[1].files[0].outcome, None);
        assert_eq!(
            skip.summary(),
            "put back 1 file(s), stopped 0 app(s), skipped 1 run(s) still running"
        );
        assert_eq!(
            skip.lines()[1].0,
            "run 6 · demo-shop  skipped: its issei (pid 52109) is still running"
        );
        // An error about no file is counted on its own.
        let mut q = p.clone();
        q.errors.push("stop pid 9: gone".into());
        assert!(q.summary().ends_with(", stopped 0 app(s), 1 other error"));
    }

    #[test]
    fn env_set_and_unset_json_read_as_their_text_lines() {
        assert_eq!(
            set_said(ENV_SET).as_deref(),
            Some("demo-shop/demo-api qa BRAND_NEW_KEY: set (secret)")
        );
        assert_eq!(
            unset_said(ENV_UNSET).as_deref(),
            Some("demo-shop/demo-api dev: removed K1 K2")
        );
        assert_eq!(set_said("demo-shop/demo-api qa K: set"), None);
    }

    #[test]
    fn why_a_launch_stops_reads_in_words() {
        let line = |sig: &str| {
            event_line(
                &event(&format!(r#"{{"type":"stopping","signal":"{sig}"}}"#)).unwrap(),
                3,
            )
            .0
        };
        assert_eq!(line("SIGTERM"), "stopping (SIGTERM)");
        assert_eq!(line("SIGINT"), "stopping (SIGINT, Ctrl+C)");
        assert_eq!(line("SIGHUP"), "stopping (SIGHUP: its terminal went away)");
        assert_eq!(
            line("parent exited"),
            "stopping: the process that started it exited"
        );
        assert_eq!(
            line("stdout closed"),
            "stopping: nothing reads its output any more"
        );
    }

    /// Issei 1.8.0's `env` event (measured on a scratch store): the policy
    /// and the project's own keys kept; and `app set --json`.
    #[test]
    fn issei_1_8_env_policies_are_read() {
        let evs: Vec<Event> = include_str!("../testdata/issei-launch-policy.jsonl")
            .lines()
            .filter_map(event)
            .collect();
        let env = evs.iter().find(|e| matches!(e, Event::Env { .. })).unwrap();
        assert_eq!(
            event_line(env, 8).0,
            "demo-api  .env written (the original kept aside), project-wins, 3 keys kept"
        );
        let replace = event(
            r#"{"app":"demo-api","backed_up":true,"kept":0,"policy":"replace","type":"env"}"#,
        )
        .unwrap();
        assert_eq!(
            event_line(&replace, 8).0,
            "demo-api  .env written (the original kept aside), replace"
        );
        let one =
            event(r#"{"app":"svc","backed_up":false,"kept":1,"policy":"issei-wins","type":"env"}"#)
                .unwrap();
        assert_eq!(
            event_line(&one, 3).0,
            "svc  .env written, issei-wins, 1 key kept"
        );
        // 2.0.7: the backup a run left was put back first; older Issei
        // (no `restored_run`, or null) reads as before.
        let evs: Vec<Event> = include_str!("../testdata/issei-2.0.7-launch-restored.jsonl")
            .lines()
            .filter_map(event)
            .collect();
        let env = evs.iter().find(|e| matches!(e, Event::Env { .. })).unwrap();
        assert_eq!(
            event_line(env, 8).0,
            "demo-api  .env written (the original kept aside), replace, the backup run 41 left \
             was put back first"
        );
        let null = event(
            r#"{"app":"svc","backed_up":false,"kept":1,"policy":"issei-wins","restored_run":null,"type":"env"}"#,
        )
        .unwrap();
        assert_eq!(
            event_line(&null, 3).0,
            "svc  .env written, issei-wins, 1 key kept"
        );
        let old = event(r#"{"app":"svc","backed_up":true,"type":"env"}"#).unwrap();
        assert_eq!(
            event_line(&old, 3).0,
            "svc  .env written (the original kept aside)"
        );
        let named =
            event(r#"{"app":"svc","backed_up":true,"restored_run":"r-7","type":"env"}"#).unwrap();
        assert!(
            event_line(&named, 3)
                .0
                .ends_with(", the backup run r-7 left was put back first")
        );
        let p = app_policy(include_str!("../testdata/issei-app-set.json")).unwrap();
        assert_eq!(
            (p.env_policy.as_deref(), p.env_policy_effective.as_str()),
            (Some("project-wins"), "project-wins")
        );
        let p = app_policy(include_str!("../testdata/issei-app-set-inherit.json")).unwrap();
        assert_eq!(
            (p.env_policy, p.env_policy_effective.as_str()),
            (None, "replace")
        );
        let list = projects(include_str!("../testdata/issei-list-1.8.json")).unwrap();
        let a = &list[0].apps[0];
        assert_eq!(a.policy_words().as_deref(), Some("replace (inherited)"));
        assert_eq!(list[0].policy().as_deref(), Some("replace"));
        // Before 1.8.0: none.
        let old = projects(include_str!("../testdata/issei-list.json")).unwrap();
        assert_eq!(old[0].apps[0].policy_words(), None);
        assert_eq!(old[0].policy(), None);
    }

    /// Issei 2.1.0's `planned` venvs (written from its `venv_json`) and
    /// pre-flight levels; `planned` without the key (before 2.1.0) has
    /// none.
    #[test]
    fn issei_2_1_venvs_and_levels_are_read() {
        let home = Some(std::path::Path::new("/Users/me"));
        let planned = include_str!("../testdata/issei-2.1-launch-import-fail.jsonl")
            .lines()
            .filter_map(event)
            .find(|e| matches!(e, Event::Planned { .. }))
            .unwrap();
        let Event::Planned { venvs, .. } = &planned else {
            unreachable!()
        };
        assert_eq!(
            venvs
                .iter()
                .map(|(a, v)| (a.as_str(), v.as_ref().map(|v| v.words(home))))
                .collect::<Vec<_>>(),
            [
                (
                    "api",
                    Some("venv ~/src/demo-py/.venv (found in ~/src/demo-py)".into())
                ),
                (
                    "worker",
                    Some("venv ~/src/demo-py/venvs/worker (set) · via activate".into())
                ),
                ("web", None),
            ]
        );
        // Without a home: the paths as they are; found with no dir named.
        let v = Venv {
            path: "/opt/v".into(),
            set: false,
            found_in: None,
            activate: false,
        };
        assert_eq!(v.words(None), "venv /opt/v (found)");
        // Python apps get `venv none`, any other app nothing.
        let python = ["api".to_string()].into_iter().collect();
        let none = [("api".to_string(), None), ("web".to_string(), None)];
        assert_eq!(venv_lines(&none, &python, 3, home), ["api  venv none"]);
        let old = event(LAUNCH.lines().next().unwrap()).unwrap();
        assert!(matches!(&old, Event::Planned { venvs, .. } if venvs.is_empty()));
        for (level, counts) in [
            ("error", true),
            ("warn", true),
            ("info", false),
            ("debug", false),
            ("", false),
        ] {
            assert_eq!(preflight_counts(level), counts, "{level}");
            let ev = event(&format!(
                r#"{{"type":"preflight","level":"{level}","app":"a","text":"t"}}"#
            ))
            .unwrap();
            assert_eq!(event_line(&ev, 3).1, !counts, "{level} dim");
        }
    }
}

#[cfg(test)]
mod linux_closed {
    use super::store_closed;

    /// Issei 3.4.0's Linux refusals are shown as they are (3.38.0).
    #[test]
    fn issei_linux_store_lines_read_as_closed() {
        for line in [
            "issei: no Secret Service (start gnome-keyring); the store stays closed",
            "issei: the store is encrypted but this machine's Secret Service has no key for it (account db-key)",
            "issei: this machine's Secret Service key does not open the store (account db-key)",
            "issei: the Secret Service is locked (account db-key); unlock it and run issei again",
            "issei: the Secret Service did not answer within 5 s (account db-key)",
        ] {
            let stderr = format!("\x1b[31m{line}\x1b[0m\n");
            assert_eq!(store_closed(&stderr).as_deref(), Some(line), "{line}");
        }
    }
}
