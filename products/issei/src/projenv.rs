//! A project's env in the store, from its gitops folder and its `.env`:
//! onboarding (library, GitHub, gitops), refresh, secrets, the `local`
//! environment derived from the dev one, and the env a launch uses.
//!
//! - gitops gives the non-secret values of each environment (`dit`,
//!   `pac`, `prod`, … whatever folders there are; see [`crate::gitops`]).
//! - The keys the project's `.env` has and no environment in gitops has
//!   are stored for the lower envs (`local`, `dit`) from that `.env`,
//!   and never written over by a refresh (the store is where they live
//!   now). Since 5.0.0 such a key is a secret only when its name (or a
//!   URL with a password as its value) says so; any other is a plain
//!   value (`PORT`). The owner flips a key either way (`#`, `issei env
//!   mark`), and that mark wins over the rule and every later import.
//!   A store made before 5.0.0 keeps the flags it had (every such key a
//!   secret); [`old_rule_secrets`] names the keys that are secret only
//!   by that old rule, and nothing but the owner (`issei env relax`,
//!   `R` in the Env tab) makes them plain.
//! - `local` is not stored: it is the dev environment (`dit`, the
//!   *gitops: dev env* setting) with the app's own host keys set to
//!   `localhost` and its port key to the app's local port, worked out
//!   when asked, so a refreshed dev flows through ([`derive_local`]).
//! - A launch of an onboarded project with gitops envs uses these
//!   ([`for_launch`]); every other project launches as before.
//!
//! Nothing here prints or logs a value; reports name keys only.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    config::Config,
    db::Db,
    detect::Draft,
    envfile::EnvDoc,
    gitops::{self, Layout, LayoutOverride, input::RepoRef, remote::Gh},
    model::{App, DebugKind, EnvName, EnvVar, Mode, Project},
};

/// The env name secrets are stored under: every environment.
pub const ALL_ENVS: &str = "*";
/// The environment derived from the dev one.
pub const LOCAL: &str = "local";

/// Where a project's GitHub came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GithubSource {
    /// Read from the repo's git config (a GitHub remote).
    Detected,
    /// Typed at onboarding.
    Entered,
    /// None: asked, and the answer was no (never forced).
    None,
}

impl GithubSource {
    pub fn as_str(self) -> &'static str {
        match self {
            GithubSource::Detected => "detected",
            GithubSource::Entered => "entered",
            GithubSource::None => "none",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "detected" => GithubSource::Detected,
            "entered" => GithubSource::Entered,
            _ => GithubSource::None,
        }
    }
}

/// What onboarding recorded for a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Onboarding {
    pub project_id: i64,
    /// A library: nothing to run, no env.
    pub library: bool,
    pub github: Option<String>,
    pub github_source: GithubSource,
    /// The project's folder in the gitops repo, on disk.
    pub gitops_path: Option<PathBuf>,
    /// The gitops repo it was named by (its folder in `sub`, the branch
    /// the URL named in `ref`). Without `gitops_path` the values are
    /// read through `gh`; with it, this is where that folder came from.
    /// Neither = no gitops.
    pub gitops_repo: Option<RepoRef>,
    /// The project's answers over the gitops settings.
    pub layout: LayoutOverride,
    /// The env file its secrets are read from.
    pub env_file: EnvFile,
    pub onboarded_at: String,
    pub refreshed_at: Option<String>,
}

impl Onboarding {
    /// Where its gitops values are read from; `None` = it has none.
    pub fn gitops(&self) -> Option<GitopsAt> {
        match (&self.gitops_path, &self.gitops_repo) {
            (Some(p), _) => Some(GitopsAt::Folder(p.clone())),
            (None, Some(r)) => Some(GitopsAt::Repo(r.clone())),
            (None, None) => None,
        }
    }

    /// The gitops as text: the folder, or the repo's URL naming its
    /// folder (what the gitops question is filled with again).
    pub fn gitops_text(&self) -> Option<String> {
        self.gitops().map(|g| g.text())
    }
}

/// Where a project's gitops values are read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitopsAt {
    /// A folder on disk.
    Folder(PathBuf),
    /// A folder of a GitHub repo, read through `gh`.
    Repo(RepoRef),
}

impl GitopsAt {
    pub fn text(&self) -> String {
        match self {
            GitopsAt::Folder(p) => p.display().to_string(),
            GitopsAt::Repo(r) => r.typed(),
        }
    }
}

/// Which env file a project's secrets are read from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum EnvFile {
    /// Not chosen (onboarded before schema v13, or no answer): the first of
    /// [`crate::detect::env_files`] and each app's own `.env`.
    #[default]
    Auto,
    /// None: no secrets from a file.
    None,
    /// This file, relative to the project root (or absolute).
    File(PathBuf),
}

impl EnvFile {
    /// As stored: `NULL` = auto, `""` = none, else the path.
    pub fn to_db(&self) -> Option<String> {
        match self {
            EnvFile::Auto => None,
            EnvFile::None => Some(String::new()),
            EnvFile::File(p) => Some(p.display().to_string()),
        }
    }

    pub fn from_db(s: Option<String>) -> Self {
        match s {
            None => EnvFile::Auto,
            Some(s) if s.is_empty() => EnvFile::None,
            Some(s) => EnvFile::File(PathBuf::from(s)),
        }
    }

    /// For a report: the file, `none`, or `auto`.
    pub fn text(&self) -> String {
        match self {
            EnvFile::Auto => "auto".into(),
            EnvFile::None => "none".into(),
            EnvFile::File(p) => p.display().to_string(),
        }
    }
}

/// One environment read from gitops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProjectEnv {
    pub name: String,
    /// The dev one when it was stored (the one `local` comes from).
    pub dev: bool,
    /// Its own values file, relative to the gitops folder (none: the
    /// base values only).
    pub file: Option<String>,
    pub found_at: Option<String>,
    pub keys: usize,
}

/// One stored value of a project's env.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredVar {
    pub env: String,
    pub key: String,
    pub value: String,
    pub secret: bool,
    /// `gitops` (imported, untouched), `dotenv` (from the env file) or
    /// `edited` (typed or changed in issei).
    pub origin: String,
    pub position: i64,
    /// The last value gitops gave for this key and env; `None` = gitops
    /// never had it.
    pub gitops_value: Option<String>,
    /// An edited value whose gitops value a refresh found changed (and
    /// unlike it): `t` in the Env tab takes gitops's.
    pub gitops_differs: bool,
}

/// Where a value shown (and launched) came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Imported from gitops and not changed since.
    Gitops,
    /// From the project's env file.
    Dotenv,
    /// Typed or changed in issei.
    Edited,
    /// `local` worked out from the dev env's value (not stored for
    /// `local` itself).
    Derived,
}

impl Origin {
    pub fn parse(s: &str) -> Self {
        match s {
            "gitops" => Origin::Gitops,
            "dotenv" => Origin::Dotenv,
            _ => Origin::Edited,
        }
    }

    /// As the grid and `env show` say it: `gitops`, `.env`, `edited`,
    /// `derived`.
    pub fn label(self) -> &'static str {
        match self {
            Origin::Gitops => "gitops",
            Origin::Dotenv => ".env",
            Origin::Edited => "edited",
            Origin::Derived => "derived",
        }
    }
}

/// What the store says about one resolved value besides the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub origin: Origin,
    /// The value gitops gave, when it has one for this key and env.
    pub gitops_value: Option<String>,
    pub gitops_differs: bool,
}

/// One row of the master list: a key in one environment across every
/// onboarded project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MasterRow {
    /// A gitops environment, or `*` for the secrets.
    pub env: String,
    pub key: String,
    /// The value when every project has the same one.
    pub value: Option<String>,
    pub common: bool,
    pub secret: bool,
    pub projects: usize,
    /// Their slugs.
    pub used_by: Vec<String>,
}

/// One project's value of a master row (`master_env_projects`): what
/// `issei master --detail` and the env tab's master face list under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MasterValue {
    pub env: String,
    pub key: String,
    /// The project's slug.
    pub project: String,
    pub value: String,
    pub secret: bool,
}

/// A run / debug / test config of one app, as detection made it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunConfig {
    pub app_id: String,
    pub mode: Mode,
    pub argv: Vec<String>,
    pub pre: Vec<String>,
    /// The app's dir, relative to the project root.
    pub cwd: String,
    pub debug_kind: DebugKind,
    pub debug_program: Option<String>,
    pub port_key: Option<String>,
    pub default_port: Option<u16>,
    /// `detected` (part 2 adds the user's own).
    pub origin: String,
}

/// What a refresh changed in one environment (keys only).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EnvDiff {
    pub env: String,
    /// Not there before.
    pub new_env: bool,
    /// There before, not now.
    pub gone: bool,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

/// What an import from gitops (onboarding or a refresh) did to the
/// store's values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RefreshCounts {
    /// Keys new in gitops, added.
    pub added: usize,
    /// Values nobody had changed since the last import, moved to
    /// gitops's new value.
    pub updated: usize,
    /// Values of the user's that gitops now gives differently (kept,
    /// marked `gitops differs`), after this import.
    pub differs: usize,
    /// Untouched values gitops no longer has, removed.
    pub removed: usize,
}

impl RefreshCounts {
    /// `4 added, 2 updated, 1 differs` (`, 1 removed` when any).
    pub fn line(&self) -> String {
        format!(
            "{} added, {} updated, {} differs{}",
            self.added,
            self.updated,
            self.differs,
            if self.removed > 0 {
                format!(", {} removed", self.removed)
            } else {
                String::new()
            }
        )
    }
}

/// The env named `dit`: with `local`, the lower envs the project's env
/// file fills.
pub const DIT: &str = "dit";

/// The envs a project's env file fills (its values are for the lower
/// envs only): `local` when the dev env is stored, `dit` when stored.
/// Empty: neither, and the secrets stay under `*` for every env, as
/// before (issei does not guess which envs are lower).
pub fn lower_envs(envs: &[ProjectEnv], dev_env: &str) -> Vec<String> {
    let mut out = Vec::new();
    if envs.iter().any(|e| e.name == dev_env) {
        out.push(LOCAL.to_string());
    }
    if envs.iter().any(|e| e.name == DIT) {
        out.push(DIT.to_string());
    }
    out
}

impl EnvDiff {
    pub fn is_empty(&self) -> bool {
        !self.new_env
            && !self.gone
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
    }
}

/// `~` and `~/…` → home.
pub fn expand_home(p: &str) -> PathBuf {
    let p = p.trim();
    if let Some(rest) = p.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(format!("{}{rest}", home.to_string_lossy()));
    }
    PathBuf::from(p)
}

/// A typed folder made absolute (`~`, relative to the current dir) and
/// canonical when it exists.
pub fn absolute(p: &str) -> PathBuf {
    let p = expand_home(p);
    let p = if p.is_absolute() {
        p
    } else {
        std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p)
    };
    p.canonicalize().unwrap_or(p)
}

/// The repo's GitHub remote, read from its git config (no `git` run):
/// `origin` when it is on GitHub, else the first remote that is.
pub fn detect_github(root: &Path) -> Option<String> {
    let dirs = crate::work::git::dirs(root)?;
    let text = std::fs::read_to_string(dirs.common_dir.join("config")).ok()?;
    let remotes = remotes(&text);
    let github = |u: &str| u.to_ascii_lowercase().contains("github");
    remotes
        .iter()
        .find(|(n, u)| n == "origin" && github(u))
        .or_else(|| remotes.iter().find(|(_, u)| github(u)))
        .map(|(_, u)| u.clone())
}

/// `(name, url)` of every `[remote "name"]` with a `url`.
pub(crate) fn remotes(config: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in config.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            current = t
                .strip_prefix("[remote \"")
                .and_then(|r| r.strip_suffix("\"]"))
                .map(String::from);
            continue;
        }
        if let (Some(name), Some((k, v))) = (&current, t.split_once('='))
            && k.trim() == "url"
        {
            out.push((name.clone(), v.trim().to_string()));
        }
    }
    out
}

/// The layout a project is read with.
pub fn layout_for(cfg: &Config, o: &Onboarding) -> Layout {
    Layout::new(&cfg.gitops, &o.layout)
}

/// The env files secrets are taken from. Chosen: that file (a missing
/// one is named in a note by [`env_file_keys`]); none: nothing; not
/// chosen: the project's first env file ([`crate::detect::env_files`]:
/// `.env`, `.env.local`, …), then each app's own (its env target),
/// those that exist, once each.
pub fn dotenv_files(root: &Path, apps: &[App], choice: &EnvFile) -> Vec<PathBuf> {
    match choice {
        EnvFile::None => return Vec::new(),
        EnvFile::File(p) => {
            return vec![if p.is_absolute() {
                p.clone()
            } else {
                root.join(p)
            }];
        }
        EnvFile::Auto => {}
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    };
    if let Some(first) = crate::detect::env_files(root, apps).into_iter().next() {
        push(root.join(first));
    }
    for a in apps {
        push(root.join(&a.env_target));
    }
    out
}

/// The env file for a report: the one chosen, `none`, or when not
/// chosen the one read (`.env.local (the first found)`).
pub fn env_file_label(root: &Path, apps: &[App], choice: &EnvFile) -> String {
    match choice {
        EnvFile::Auto => match crate::detect::env_files(root, apps).first() {
            Some(f) => format!("{} (the first found)", f.display()),
            None => "none found".into(),
        },
        c => c.text(),
    }
}

/// What a typed env file path means, relative to the project `root`
/// (cleaned as any typed text: quotes, a trailing newline, escaped
/// spaces); empty, `none` or `-` = none. The error is the line to show.
pub fn env_file_answer(root: &Path, typed: &str) -> Result<EnvFile, String> {
    let t = gitops::input::clean(typed);
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t == "-" {
        return Ok(EnvFile::None);
    }
    let p = gitops::input::absolute(&t, root);
    if p.is_dir() {
        let inside = crate::detect::env_files(&p, &[]);
        return Err(match inside.first() {
            Some(f) => format!(
                "{} is a folder: type the file's path ({} is in it)",
                p.display(),
                p.join(f).display()
            ),
            None => format!("{} is a folder with no env file in it", p.display()),
        });
    }
    if !p.is_file() {
        return Err(format!(
            "{}: no such file (a relative path is taken from the project's folder {})",
            p.display(),
            root.display()
        ));
    }
    let p = p.canonicalize().unwrap_or(p);
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    Ok(EnvFile::File(
        p.strip_prefix(&root).map(Path::to_path_buf).unwrap_or(p),
    ))
}

/// The keys in `files` that no gitops environment has, with a value
/// (blank = unset, nothing to keep), each with whether it is a secret:
/// only when its name, or its value (a URL with a password), says so
/// ([`crate::envfile::is_secret_pair`]); any other is a plain value
/// (`PORT`). The owner's mark of a key wins over this when stored
/// ([`Db::add_env_file_values`]). The first file to have a key wins.
/// Notes name files and counts, never values.
pub fn env_file_keys(
    files: &[PathBuf],
    gitops_keys: &BTreeSet<String>,
) -> (Vec<(String, String, bool)>, Vec<String>) {
    env_file_keys_flagged(files, gitops_keys, &BTreeMap::new())
}

/// [`env_file_keys`], its notes counting each key by the flag the store
/// gives it (`flags`: [`Db::key_flags`], the owner's mark, else the
/// key's stored values'), the name rule only for a key the store does
/// not know: what the store holds after the import, not what the rule
/// alone would say (a store made before 5.0.0 keeps its flags).
pub fn env_file_keys_flagged(
    files: &[PathBuf],
    gitops_keys: &BTreeSet<String>,
    flags: &BTreeMap<String, bool>,
) -> (Vec<(String, String, bool)>, Vec<String>) {
    let mut out: Vec<(String, String, bool)> = Vec::new();
    let mut notes = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(f) else {
            notes.push(format!("{}: not readable; nothing from it", f.display()));
            continue;
        };
        let doc = EnvDoc::parse(&text);
        let (mut secrets, mut plain) = (0, 0);
        for (k, v) in doc.pairs() {
            if gitops_keys.contains(&k) || v.is_empty() || out.iter().any(|(x, _, _)| *x == k) {
                continue;
            }
            let secret = crate::envfile::is_secret_pair(&k, &v);
            if flags.get(&k).copied().unwrap_or(secret) {
                secrets += 1;
            } else {
                plain += 1;
            }
            out.push((k, v, secret));
        }
        if secrets + plain > 0 {
            notes.push(format!(
                "{}: {} key(s) not in gitops ({secrets} secret, {plain} plain)",
                f.display(),
                secrets + plain
            ));
        }
    }
    (out, notes)
}

/// The run / test / debug configs of every stored app, as the launch
/// would make them today: the app's commands; an empty debug command is
/// the one a Python run command gives (debugpy), as at launch.
pub fn run_configs_for(project: &Project) -> Vec<(i64, RunConfig)> {
    let mut out = Vec::new();
    for a in &project.apps {
        let Some(id) = a.id else { continue };
        let mk = |mode: Mode, argv: Vec<String>, pre: Vec<String>, kind: DebugKind| RunConfig {
            app_id: a.app_id.clone(),
            mode,
            argv,
            pre,
            cwd: a.dir.display().to_string(),
            debug_kind: kind,
            debug_program: if mode == Mode::Debug {
                a.debug_program.clone()
            } else {
                None
            },
            port_key: a.port_key.clone(),
            default_port: a.default_port,
            origin: "detected".into(),
        };
        if !a.run.is_empty() {
            out.push((
                id,
                mk(Mode::Run, a.run.clone(), Vec::new(), DebugKind::None),
            ));
        }
        let debug = if a.debug.is_empty() {
            crate::launch::debugcmd::derive_debugpy(&a.run).map(|d| (d, DebugKind::Debugpy))
        } else {
            let kind = if a.debug_kind == DebugKind::None {
                crate::launch::debugcmd::infer_kind(&a.debug)
            } else {
                a.debug_kind
            };
            Some((a.debug.clone(), kind))
        };
        if let Some((argv, kind)) = debug {
            out.push((id, mk(Mode::Debug, argv, a.debug_pre.clone(), kind)));
        }
        if !a.test.is_empty() {
            out.push((
                id,
                mk(Mode::Test, a.test.clone(), Vec::new(), DebugKind::None),
            ));
        }
    }
    out
}

/// The keys that hold an app's own host, given its port key: the usual
/// bind names, and `<P>_HOST` / `<P>_HOSTNAME` for a port key `<P>_PORT`
/// (and one segment shorter: `SVC_HTTP_PORT` → `SVC_HOST` too). A key
/// naming another service's host (`DB_HOST`) is never one of them.
pub fn own_host_keys(port_key: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = [
        "HOST",
        "APP_HOST",
        "SERVER_HOST",
        "HTTP_HOST",
        "BIND_HOST",
        "LISTEN_HOST",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(prefix) = port_key.and_then(|k| k.strip_suffix("_PORT")) {
        let mut prefixes = vec![prefix.to_string()];
        if let Some((short, _)) = prefix.rsplit_once('_') {
            prefixes.push(short.to_string());
        }
        for p in prefixes {
            for k in [format!("{p}_HOST"), format!("{p}_HOSTNAME")] {
                if !out.contains(&k) {
                    out.push(k);
                }
            }
        }
    }
    out
}

/// The keys that hold an app's own port in `vars`: the app's port key
/// when it is there, and the one issei's detection
/// (`detect::ports::port_key_from_keys`, which skips dependencies such
/// as `DB_PORT`) picks from the non-secret keys gitops gives the dev env
/// (`shared`: the deployed config names the port the app listens on);
/// only when gitops names none, from every non-secret key. So a `PORT`
/// only the project's env file has (a plain value since 5.0.0) never
/// hides gitops's own port key (`SVC_PORT`).
pub fn own_port_keys(vars: &[EnvVar], shared: &BTreeSet<String>, app: Option<&App>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(k) = app.and_then(|a| a.port_key.clone())
        && vars.iter().any(|v| v.key == k)
    {
        out.push(k);
    }
    let plain = |only_shared: bool| -> Vec<&str> {
        vars.iter()
            .filter(|v| !v.secret && (!only_shared || shared.contains(&v.key)))
            .map(|v| v.key.as_str())
            .collect()
    };
    let detected = crate::detect::ports::port_key_from_keys(&plain(true))
        .or_else(|| crate::detect::ports::port_key_from_keys(&plain(false)));
    if let Some(k) = detected
        && !out.contains(&k)
    {
        out.push(k);
    }
    out
}

/// `local` from the dev environment's values: the same, except the
/// app's own host keys ([`own_host_keys`] of each port key) are
/// `localhost` and its port keys ([`own_port_keys`]) are the app's port
/// (its *default port*: the one its sample or `.env` gave; without one
/// the dev value stays). Without an app only the generic host keys
/// change. `shared`: the keys gitops gives the dev env (see
/// [`own_port_keys`]). Returns the values and the keys that were changed.
pub fn derive_local(
    dev: &[EnvVar],
    shared: &BTreeSet<String>,
    app: Option<&App>,
) -> (Vec<EnvVar>, Vec<String>) {
    let ports = if app.is_some() {
        own_port_keys(dev, shared, app)
    } else {
        Vec::new()
    };
    let mut hosts = own_host_keys(None);
    for p in &ports {
        for h in own_host_keys(Some(p)) {
            if !hosts.contains(&h) {
                hosts.push(h);
            }
        }
    }
    let port = app.and_then(|a| a.default_port);
    let mut changed = Vec::new();
    let vars = dev
        .iter()
        .cloned()
        .map(|mut v| {
            if hosts.contains(&v.key) {
                v.value = "localhost".into();
                changed.push(v.key.clone());
            } else if ports.contains(&v.key)
                && let Some(p) = port
            {
                v.value = p.to_string();
                changed.push(v.key.clone());
            }
            v
        })
        .collect();
    (vars, changed)
}

/// A project's env for one environment, as a launch writes it and the
/// Env tab shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The environment asked for (`local`, `dit`, …).
    pub env: String,
    /// Where the values came from, in words, for the launch view.
    pub label: String,
    pub vars: Vec<EnvVar>,
    /// Per key of `vars`: where its value came from.
    pub meta: std::collections::BTreeMap<String, Meta>,
    /// The secrets the app needs ([`known_secrets`]) that have no value
    /// here, in order: the Env tab's `- needs value` rows; a launch
    /// names them before it starts.
    pub missing: Vec<String>,
    /// The keys of `missing` that are [`OLD_RULE`] ([`old_rule_secrets`]):
    /// a launch's pre-flight says so after the missing line.
    pub old_rule: Vec<String>,
}

fn to_var(s: StoredVar) -> EnvVar {
    EnvVar {
        key: s.key,
        value: s.value,
        position: s.position,
        comment: None,
        secret: s.secret,
        required: false,
    }
}

fn meta_of(s: &StoredVar) -> Meta {
    Meta {
        origin: Origin::parse(&s.origin),
        gitops_value: s.gitops_value.clone(),
        gitops_differs: s.gitops_differs,
    }
}

/// The secret keys known for `app` of a project, in order: every key a
/// stored value of the project marks secret (any env), then the app's
/// own secret keys (its sample's, its env file's: the per-app values)
/// the project's store has no value of at all. The owner's marks
/// ([`Db::mark_project_key`]) decide over both: a key marked secret is
/// one even with no value anywhere, a key marked plain never is. An env
/// with no value for one shows it as a placeholder.
pub fn known_secrets(db: &Db, project_id: i64, app: Option<&App>) -> anyhow::Result<Vec<String>> {
    let all = db.project_env_all(project_id)?;
    let marks = db.key_marks(project_id)?;
    let plain = |k: &str| marks.get(k) == Some(&false);
    let mut out: Vec<String> = Vec::new();
    for s in all.iter().filter(|s| s.secret) {
        if !out.contains(&s.key) && !plain(&s.key) {
            out.push(s.key.clone());
        }
    }
    for (k, _) in marks.iter().filter(|(_, s)| **s) {
        if !out.contains(k) {
            out.push(k.clone());
        }
    }
    if let Some(id) = app.and_then(|a| a.id) {
        for env in EnvName::ALL {
            for v in db.env_list(id, env)? {
                if v.secret
                    && !out.contains(&v.key)
                    && !plain(&v.key)
                    && !all.iter().any(|s| s.key == v.key)
                {
                    out.push(v.key);
                }
            }
        }
    }
    Ok(out)
}

/// What a key secret only by the pre-5.0 rule is called, in every
/// sentence that names such keys.
pub const OLD_RULE: &str = "secret only by the pre-5.0 rule";

/// The keys of a project that are a secret only because a store made
/// before 5.0.0 flagged every key of the project's env file that gitops
/// lacks (5.0.0 keeps stored flags): a key is one when
/// - a stored value of it is flagged secret,
/// - the owner has no mark for it ([`Db::key_marks`]: either way, the
///   owner's word stands),
/// - no gitops environment of the project has it (none of its stored
///   values carries a gitops value or came from gitops: what the last
///   import recorded of the keys gitops gave, the set the env file's
///   keys are taken against), and
/// - [`crate::envfile::is_secret_pair`] says plain for its name and for
///   every stored value of it (one value that is a URL with a password
///   keeps it a secret).
///
/// In the store's order (by env, then position), each key once. Only
/// names; nothing is changed here: [`crate::storeenv::relax`] makes them
/// plain, and only when the owner asks.
pub fn old_rule_secrets(db: &Db, project_id: i64) -> anyhow::Result<Vec<String>> {
    let all = db.project_env_all(project_id)?;
    let marks = db.key_marks(project_id)?;
    let mut keys: Vec<&str> = Vec::new();
    for s in &all {
        if !keys.contains(&s.key.as_str()) {
            keys.push(&s.key);
        }
    }
    Ok(keys
        .into_iter()
        .filter(|k| {
            let rows = || all.iter().filter(|s| s.key == *k);
            !marks.contains_key(*k)
                && rows().any(|s| s.secret)
                && rows().all(|s| s.gitops_value.is_none() && s.origin != "gitops")
                && !crate::envfile::is_secret_key(k)
                && rows().all(|s| !crate::envfile::is_secret_pair(k, &s.value))
        })
        .map(String::from)
        .collect())
}

/// The one sentence that names keys [`OLD_RULE`] and the way to make
/// them plain (`how`: `issei env relax acme`, `R`): `3 of these are …`
/// after a list of missing secrets (`of_these`), else `3 keys are …`.
/// At most `max` names, then `+N more`. Names only, never a value.
pub fn old_rule_line(keys: &[String], of_these: bool, how: &str, max: usize) -> String {
    let n = keys.len();
    let lead = match (of_these, n) {
        (true, 1) => "1 of these is".to_string(),
        (true, n) => format!("{n} of these are"),
        (false, 1) => "1 key is".to_string(),
        (false, n) => format!("{n} keys are"),
    };
    let names = if n > max {
        format!("{}, +{} more", keys[..max].join(", "), n - max)
    } else {
        keys.join(", ")
    };
    format!(
        "{lead} {OLD_RULE} ({names}): {how} makes {} plain",
        if n == 1 { "it" } else { "them" }
    )
}

/// The command that relaxes a project's [`old_rule_secrets`].
pub fn relax_command(slug: &str) -> String {
    format!("issei env relax {slug}")
}

/// The environments a project has in the store, in the order they are
/// listed ([`order_envs`] by the *gitops: env order* setting): `local`
/// when its dev environment is there, and the gitops ones.
pub fn env_names(db: &Db, cfg: &Config, project_id: i64) -> anyhow::Result<Vec<String>> {
    Ok(order_envs(
        &cfg.gitops.env_order,
        stored_env_names(db, cfg, project_id)?,
    ))
}

/// [`env_names`] in the store's own order (`local` first, then the
/// gitops folders as found); every list shows [`env_names`]' order.
pub fn stored_env_names(db: &Db, cfg: &Config, project_id: i64) -> anyhow::Result<Vec<String>> {
    let Some(o) = db.onboarding(project_id)? else {
        return Ok(Vec::new());
    };
    let layout = layout_for(cfg, &o);
    let envs = db.project_envs(project_id)?;
    let mut out = Vec::new();
    if envs.iter().any(|e| e.name == layout.dev_env) {
        out.push(LOCAL.to_string());
    }
    out.extend(envs.into_iter().map(|e| e.name));
    Ok(out)
}

/// The one order a gitops project's environments are listed in, by
/// `order` (the *gitops: env order* setting, `local, dit, xq1, prod` by
/// default): the names it lists first, in its order; a name it does not
/// list goes right before `prod` (at the end when `prod` is not in
/// it), in name order. Each name once.
pub fn order_envs(order: &[String], names: impl IntoIterator<Item = String>) -> Vec<String> {
    let names: Vec<String> = names.into_iter().collect();
    let prod = order.iter().position(|o| o == "prod");
    // (place, name): a listed name at its index, one not listed just
    // before prod's (or after every listed one).
    let unlisted = prod.unwrap_or(order.len());
    let mut keyed: Vec<(usize, bool, String)> = names
        .into_iter()
        .map(|n| match order.iter().position(|o| *o == n) {
            Some(i) if Some(i) >= prod && prod.is_some() => (i, true, n),
            Some(i) => (i, false, n),
            None => (unlisted, false, n),
        })
        .collect();
    // Listed names before prod keep their places; the unlisted share
    // prod's place but sort before it (`false` < `true`), by name.
    keyed.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    let mut out: Vec<String> = Vec::new();
    for (_, _, n) in keyed {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// [`order_envs`] for anything that carries an env name: `items` sorted
/// (stably) by where its name goes.
pub fn sort_by_env_order<T>(order: &[String], items: &mut [T], name: impl Fn(&T) -> &str) {
    let ranked = order_envs(order, items.iter().map(|t| name(t).to_string()));
    items.sort_by_key(|t| {
        ranked
            .iter()
            .position(|n| n == name(t))
            .unwrap_or(usize::MAX)
    });
}

/// The env of `project` (for `app`, which decides `local`'s port and
/// host) in environment `env`: its gitops values, the secrets for the
/// keys gitops does not have, and for `local` the dev one's with the
/// app's host and port made local.
pub fn resolve(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&App>,
    env: &str,
) -> anyhow::Result<Resolved> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let o = db.onboarding(pid)?.ok_or_else(|| {
        anyhow::anyhow!(
            "`{}` is not onboarded: issei onboard {}",
            project.slug,
            project.root.display()
        )
    })?;
    let layout = layout_for(cfg, &o);
    let envs = db.project_envs(pid)?;
    let names = || {
        let mut n: Vec<String> = Vec::new();
        if envs.iter().any(|e| e.name == layout.dev_env) {
            n.push(LOCAL.into());
        }
        n.extend(envs.iter().map(|e| e.name.clone()));
        let n = order_envs(&cfg.gitops.env_order, n);
        if n.is_empty() {
            "none: onboard it with a gitops folder".to_string()
        } else {
            n.join(", ")
        }
    };
    let local = env == LOCAL;
    let source = if local { layout.dev_env.as_str() } else { env };
    if !envs.iter().any(|e| e.name == source) {
        if local {
            anyhow::bail!(
                "`{}` has no `{}` environment to derive local from (its environments: {}); name the dev one: issei settings set gitops-dev-env <name>, or for this project: issei onboard {} --dev-env <name>",
                project.slug,
                layout.dev_env,
                names(),
                project.root.display()
            );
        }
        anyhow::bail!(
            "`{}` has no `{env}` environment in the store (it has: {})",
            project.slug,
            names()
        );
    }
    let mut vars: Vec<EnvVar> = Vec::new();
    let mut meta = std::collections::BTreeMap::new();
    // The keys gitops gives the source env: where `local`'s port key is
    // detected ([`own_port_keys`]).
    let mut shared: BTreeSet<String> = BTreeSet::new();
    for s in db.project_env_vars(pid, source)? {
        if s.gitops_value.is_some() {
            shared.insert(s.key.clone());
        }
        meta.insert(s.key.clone(), meta_of(&s));
        vars.push(to_var(s));
    }
    let mut next = vars.iter().map(|v| v.position).max().unwrap_or(-1) + 1;
    // Secrets kept for every env (a project with neither `local` nor
    // `dit`, or a secret gitops also has): for the keys this env lacks.
    for s in db.project_env_vars(pid, ALL_ENVS)? {
        if vars.iter().any(|v| v.key == s.key) {
            continue;
        }
        meta.insert(s.key.clone(), meta_of(&s));
        vars.push(EnvVar {
            position: next,
            ..to_var(s)
        });
        next += 1;
    }
    let mut changed = Vec::new();
    if local {
        let (derived, ch) = derive_local(&vars, &shared, app);
        vars = derived;
        changed = ch;
        for m in meta.values_mut() {
            *m = Meta {
                origin: Origin::Derived,
                gitops_value: None,
                gitops_differs: false,
            };
        }
        // `local`'s own values (the env file's, the user's) over it.
        for s in db.project_env_vars(pid, LOCAL)? {
            meta.insert(s.key.clone(), meta_of(&s));
            match vars.iter_mut().find(|v| v.key == s.key) {
                Some(v) => {
                    v.value = s.value;
                    v.secret = s.secret;
                }
                None => {
                    vars.push(EnvVar {
                        position: next,
                        ..to_var(s)
                    });
                    next += 1;
                }
            }
        }
    }
    let secrets = vars
        .iter()
        .filter(|v| v.secret && !v.value.trim().is_empty())
        .count();
    let with_secrets = match secrets {
        0 => String::new(),
        1 => " + 1 secret".into(),
        n => format!(" + {n} secrets"),
    };
    let missing: Vec<String> = known_secrets(db, pid, app)?
        .into_iter()
        .filter(|k| {
            !vars
                .iter()
                .any(|v| &v.key == k && !v.value.trim().is_empty())
        })
        .collect();
    let old_rule: Vec<String> = if missing.is_empty() {
        Vec::new()
    } else {
        let old = old_rule_secrets(db, pid)?;
        missing
            .iter()
            .filter(|k| old.contains(k))
            .cloned()
            .collect()
    };
    let label = match (local, changed.is_empty()) {
        (true, true) => format!("local = {source}{with_secrets}"),
        (true, false) => format!(
            "local = {source} with {} local{with_secrets}",
            changed.join(", ")
        ),
        (false, _) => format!("{env} from the store{with_secrets}"),
    };
    Ok(Resolved {
        env: if local { LOCAL.into() } else { env.to_string() },
        label,
        vars,
        meta,
        missing,
        old_rule,
    })
}

/// A project's real env names, in the one env order: a store project's
/// environments ([`env_names`]), any other project's the four envs. What
/// every picker cycles, what `issei list --json` gives as `envs` and what
/// `issei launch --env` takes (6.0.0).
pub fn project_env_names(db: &Db, cfg: &Config, p: &Project) -> Vec<String> {
    if crate::storeenv::from_store(db, p)
        && let Some(id) = p.id
        && let Ok(names) = env_names(db, cfg, id)
        && !names.is_empty()
    {
        return names;
    }
    order_envs(
        &cfg.gitops.env_order,
        EnvName::ALL.iter().map(|e| e.to_string()),
    )
}

/// The env names a launch of `projects` together can use: every store
/// project's environments, else the four envs', in the one env order.
pub fn launch_env_names(db: &Db, cfg: &Config, projects: &[&Project]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for p in projects {
        if crate::storeenv::from_store(db, p) {
            for n in project_env_names(db, cfg, p) {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
    }
    if names.is_empty() {
        names = EnvName::ALL.iter().map(|e| e.to_string()).collect();
    }
    order_envs(&cfg.gitops.env_order, names)
}

/// What a launch in the env named `env` passes to the plan for
/// `projects`: the four-env name and, when the name is a store
/// environment none of the four maps to, that environment (`--db-env`).
/// With a store project among them (the first decides): a name one of
/// the four maps to is that one (`local`, `dit` = its dev env, its qa /
/// prod settings' envs); else a name of one of its environments is that
/// environment (`xq1`); else one of the four envs' own names keeps its
/// meaning from before 6.0.0 (`dev` → the dev env). Other projects'
/// names are the four envs.
pub fn env_choice(
    db: &Db,
    cfg: &Config,
    projects: &[&Project],
    env: &str,
) -> (EnvName, Option<String>) {
    let env = env.trim();
    let store = projects.iter().find(|p| crate::storeenv::from_store(db, p));
    if let Some(p) = store
        && let Some(id) = p.id
        && let Ok(Some(o)) = db.onboarding(id)
    {
        let layout = layout_for(cfg, &o);
        for e in EnvName::ALL {
            if launch_env_name(&layout, e, &p.slug).is_ok_and(|n| n == env) {
                return (e, None);
            }
        }
        let theirs = env_names(db, cfg, id).unwrap_or_default();
        if theirs.iter().any(|n| n == env) {
            return (EnvName::Dev, Some(env.to_string()));
        }
        if let Ok(e) = env.parse::<EnvName>() {
            return (e, None);
        }
        return (EnvName::Dev, Some(env.to_string()));
    }
    match env.parse::<EnvName>() {
        Ok(e) => (e, None),
        Err(_) => (EnvName::Local, None),
    }
}

/// The env name a stored `(env, db_env)` (a profile's) shows as for
/// `projects`: `db_env` when set, else what the first store project
/// calls `env`, else `env`'s own name.
pub fn env_label(
    db: &Db,
    cfg: &Config,
    projects: &[&Project],
    env: EnvName,
    db_env: Option<&str>,
) -> String {
    if let Some(d) = db_env {
        return d.to_string();
    }
    for p in projects {
        if crate::storeenv::from_store(db, p)
            && let Some(id) = p.id
            && let Ok(Some(o)) = db.onboarding(id)
            && let Ok(n) = launch_env_name(&layout_for(cfg, &o), env, &p.slug)
        {
            return n;
        }
    }
    env.to_string()
}

/// The store environment a launch in `env` uses: local → `local`, dev
/// → the dev environment, qa / prod → the *gitops: qa env* / *prod env*
/// settings.
pub fn launch_env_name(layout: &Layout, env: EnvName, slug: &str) -> anyhow::Result<String> {
    Ok(match env {
        EnvName::Local => LOCAL.into(),
        EnvName::Dev => layout.dev_env.clone(),
        EnvName::Qa => layout.qa_env.clone().ok_or_else(|| {
            anyhow::anyhow!(
                "`{slug}` takes its env from the store and no environment is qa: set one with issei settings set gitops-qa-env <name>, or launch with --db-env <name>"
            )
        })?,
        EnvName::Prod => layout.prod_env.clone().ok_or_else(|| {
            anyhow::anyhow!(
                "`{slug}` takes its env from the store and no environment is prod: issei settings set gitops-prod-env <name>, or --db-env <name>"
            )
        })?,
    })
}

/// The env a launch of `app` uses when its project takes its env from
/// the store (onboarded, not a library, gitops environments stored):
/// `db_env` when given, else the one `env` maps to. `None` = the
/// project launches as before (its apps' own env values).
pub fn for_launch(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: &App,
    env: EnvName,
    db_env: Option<&str>,
) -> anyhow::Result<Option<Resolved>> {
    let Some(pid) = project.id else {
        return Ok(None);
    };
    let Some(o) = db.onboarding(pid)? else {
        return Ok(None);
    };
    if o.library || o.gitops().is_none() || db.project_envs(pid)?.is_empty() {
        return Ok(None);
    }
    let name = match db_env {
        Some(n) => n.trim().to_string(),
        None => launch_env_name(&layout_for(cfg, &o), env, &project.slug)?,
    };
    resolve(db, cfg, project, Some(app), &name).map(Some)
}

/// How the GitHub question was answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GithubAnswer {
    /// Use the remote found in the repo (none found = none).
    Detect,
    /// This URL.
    Url(String),
    /// It has none.
    No,
}

/// The onboarding questions' answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answers {
    pub library: bool,
    pub github: GithubAnswer,
    /// The project's folder in the gitops repo, on disk; `None` = none
    /// (or read through `gh`: `gitops_read`).
    pub gitops: Option<PathBuf>,
    /// The repo the gitops was named by (see [`Onboarding::gitops_repo`]).
    pub gitops_repo: Option<RepoRef>,
    /// The values already read through `gh` (`gitops_repo` without a
    /// folder): [`gitops::locate::resolve`] reads them, off the UI
    /// thread, before anything is stored.
    pub gitops_read: Option<gitops::Read>,
    /// The env file chosen; `None` = the one chosen before, else auto.
    pub env_file: Option<EnvFile>,
    /// Layout answers for this project (over the settings).
    pub layout: LayoutOverride,
}

impl Default for Answers {
    fn default() -> Self {
        Self {
            library: false,
            github: GithubAnswer::Detect,
            gitops: None,
            gitops_repo: None,
            gitops_read: None,
            env_file: None,
            layout: LayoutOverride::default(),
        }
    }
}

impl Answers {
    /// These answers with the gitops where `resolve` located it (a pick
    /// list or nothing: none).
    pub fn with_located(mut self, at: gitops::locate::Located) -> Self {
        use gitops::locate::Located;
        self.gitops = None;
        self.gitops_repo = None;
        self.gitops_read = None;
        match at {
            Located::Empty | Located::Choose { .. } => {}
            Located::Local { dir, repo, .. } => {
                self.gitops = Some(dir);
                self.gitops_repo = repo;
            }
            Located::Remote { repo, read, .. } => {
                self.gitops_repo = Some(repo);
                self.gitops_read = Some(read);
            }
        }
        self
    }
}

/// The layout a project is (to be) read with: its earlier answers, then
/// `answers` over them, over the settings.
pub fn layout_with(
    db: &Db,
    cfg: &Config,
    project_id: Option<i64>,
    answers: &LayoutOverride,
) -> anyhow::Result<Layout> {
    let before = match project_id {
        Some(id) => db.onboarding(id)?,
        None => None,
    };
    let merged = before
        .map(|b| b.layout.merged(answers))
        .unwrap_or_else(|| answers.clone());
    Ok(Layout::new(&cfg.gitops, &merged))
}

/// What [`gitops::locate::resolve`] needs for a project at `root`:
/// relative paths from the current folder then the project's parent,
/// `org/repo` on the host of its GitHub, its names, and the folders a
/// clone of the gitops repo may sit in (its parent, the stored
/// projects' parents, the browse and clone folders).
pub fn locate_ctx(
    db: &Db,
    cfg: &Config,
    root: &Path,
    names: &[String],
    github: Option<&str>,
    layout: Layout,
) -> gitops::locate::Ctx {
    let parent = root.parent().map(Path::to_path_buf);
    let mut bases = Vec::new();
    if let Ok(d) = std::env::current_dir() {
        bases.push(d);
    }
    bases.extend(parent.clone());
    let mut search: Vec<PathBuf> = parent.into_iter().collect();
    for p in db.list_projects().unwrap_or_default() {
        if let Some(pp) = p.root.parent() {
            search.push(pp.to_path_buf());
        }
    }
    for d in [&cfg.browse_dir, &cfg.work.clone_dir] {
        if !d.trim().is_empty() {
            search.push(expand_home(d));
        }
    }
    let mut names: Vec<String> = names.to_vec();
    if let Some(n) = root.file_name().and_then(|n| n.to_str()) {
        names.push(n.to_string());
    }
    if let Some(g) = github.filter(|g| !g.trim().is_empty()) {
        names.push(crate::work::git::repo_name_from_url(g));
    }
    gitops::locate::Ctx {
        bases,
        default_host: github
            .and_then(gitops::input::host_of_url)
            .unwrap_or_else(|| "github.com".into()),
        names,
        search_dirs: search,
        layout,
    }
}

/// What is onboarded: a fresh scan, or a project already stored.
pub enum Target {
    New(Draft),
    Stored(Project),
}

/// What onboarding or a refresh did. Keys and counts, never values.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub slug: String,
    pub refreshed: bool,
    pub library: bool,
    pub github: Option<String>,
    pub github_source: Option<GithubSource>,
    /// The gitops folder read: a path, or the repo's URL naming it.
    pub gitops: Option<PathBuf>,
    /// The env file secrets are read from (`auto`, `none`, a path).
    pub env_file: String,
    pub layout: Vec<String>,
    pub apps: usize,
    pub envs: Vec<ProjectEnv>,
    pub dev_env: String,
    pub diffs: Vec<EnvDiff>,
    /// What the gitops import did to the store's values (added in 4.0).
    pub imported: RefreshCounts,
    /// Secret keys added this time.
    pub secrets_added: Vec<String>,
    /// The env file's secret keys in the store.
    pub secrets_total: usize,
    /// Keys from the env file added this time as plain values: their
    /// names do not say secret (added in 5.0.0).
    pub plain_added: Vec<String>,
    /// Keys from the env file that gitops now has too (the store's
    /// value is kept).
    pub shadowed: Vec<String>,
    /// Keys [`OLD_RULE`] ([`old_rule_secrets`]) after this import: a
    /// store made before 5.0.0 keeps them secret until the owner relaxes
    /// them (added in 5.0.0).
    pub old_rule: Vec<String>,
    pub configs: usize,
    pub master_keys: usize,
    pub notes: Vec<String>,
    /// The project's VS Code launch configs found at onboarding (a new
    /// project only): which became apps, and why the others cannot.
    pub vscode: Vec<crate::detect::vscode::Summary>,
}

impl Report {
    /// Its environments (and what changed in each) in the order they are
    /// listed ([`order_envs`]).
    pub fn order_envs(&mut self, order: &[String]) {
        sort_by_env_order(order, &mut self.envs, |e| &e.name);
        sort_by_env_order(order, &mut self.diffs, |d| &d.env);
    }

    /// The report as lines for a terminal or a notice.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.library {
            out.push(format!(
                "`{}`: a library — nothing to run, no env{}",
                self.slug,
                self.github
                    .as_ref()
                    .map(|g| format!(" (GitHub {g})"))
                    .unwrap_or_default()
            ));
            return out;
        }
        out.push(format!(
            "`{}` {}",
            self.slug,
            if self.refreshed {
                "refreshed from gitops"
            } else {
                "onboarded"
            }
        ));
        if !self.refreshed {
            out.push(format!(
                "  GitHub: {}",
                match (&self.github, self.github_source) {
                    (Some(g), Some(s)) => format!("{g} ({})", s.as_str()),
                    (Some(g), None) => g.clone(),
                    _ => "none".into(),
                }
            ));
            out.push(format!("  env file: {}", self.env_file));
        }
        match &self.gitops {
            Some(g) => out.push(format!("  gitops: {}", g.display())),
            None => out.push(
                "  gitops: none — launches use issei's own env values for it, as before".into(),
            ),
        }
        if !self.layout.is_empty() {
            out.push(format!("  layout: {}", self.layout.join("; ")));
        }
        if !self.envs.is_empty() {
            out.push(format!(
                "  environments: {}",
                self.envs
                    .iter()
                    .map(|e| format!(
                        "{}{} {} key(s)",
                        e.name,
                        if e.name == self.dev_env { " (dev)" } else { "" },
                        e.keys
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            if self.envs.iter().any(|e| e.name == self.dev_env) {
                out.push(format!(
                    "  local: derived from {} (the app's host and port local)",
                    self.dev_env
                ));
            }
        }
        for d in self
            .diffs
            .iter()
            .filter(|d| self.refreshed && !d.is_empty())
        {
            let mut parts = Vec::new();
            if d.new_env {
                parts.push("new".to_string());
            }
            if d.gone {
                parts.push("gone from gitops".to_string());
            }
            if !d.added.is_empty() {
                parts.push(format!("+{}", d.added.join(" +")));
            }
            if !d.removed.is_empty() && !d.gone {
                parts.push(format!("-{}", d.removed.join(" -")));
            }
            if !d.changed.is_empty() {
                parts.push(format!("~{}", d.changed.join(" ~")));
            }
            out.push(format!("  {}: {}", d.env, parts.join(" ")));
        }
        if self.gitops.is_some() {
            out.push(format!("  gitops: {}", self.imported.line()));
            out.push(format!(
                "  secrets: {} stored{}",
                self.secrets_total,
                if self.secrets_added.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", {} new from the env file: {}",
                        self.secrets_added.len(),
                        self.secrets_added.join(", ")
                    )
                }
            ));
            if !self.plain_added.is_empty() {
                out.push(format!(
                    "  plain values from the env file: {} (not secret by name; # in the Env tab or issei env mark --secret makes one a secret)",
                    self.plain_added.join(", ")
                ));
            }
            if !self.old_rule.is_empty() {
                out.push(format!(
                    "  {}",
                    old_rule_line(
                        &self.old_rule,
                        false,
                        &relax_command(&self.slug),
                        usize::MAX
                    )
                ));
            }
        }
        if !self.shadowed.is_empty() {
            out.push(format!(
                "  gitops now has {} too: the store's values are kept",
                self.shadowed.join(", ")
            ));
        }
        out.push(format!("  run/debug configs: {} copied", self.configs));
        out.extend(vscode_lines(&self.vscode));
        out.push(format!("  master env: {} key(s)", self.master_keys));
        for n in &self.notes {
            out.push(format!("  note: {n}"));
        }
        out
    }
}

/// The VS Code launch configs found, one line each: chosen `[x]`, left
/// `[ ]`, or `-` and why it cannot run. Nothing when none were found.
pub fn vscode_lines(v: &[crate::detect::vscode::Summary]) -> Vec<String> {
    if v.is_empty() {
        return Vec::new();
    }
    let mut files: Vec<&str> = v.iter().map(|s| s.file.as_str()).collect();
    files.dedup();
    let mut out = vec![format!(
        "  VS Code launch configs: {} found in {}, {} onboarded as apps",
        v.len(),
        files.join(", "),
        v.iter().filter(|s| s.onboarded).count()
    )];
    for s in v {
        out.push(match &s.reason {
            Some(r) => format!("     -  {} ({}): {r}", s.name, s.type_),
            None => format!(
                "    [{}] {} ({}) in {}: {}{}",
                if s.onboarded || s.debug_of.is_some() {
                    "x"
                } else {
                    " "
                },
                s.name,
                s.type_,
                s.dir,
                s.command,
                match (&s.app_id, s.onboarded, &s.debug_of) {
                    (_, _, Some(app)) => {
                        format!("  → {app}'s debug setup (the same program: one app)")
                    }
                    (Some(id), true, None) => format!("  → app {id}"),
                    _ => String::new(),
                }
            ),
        });
    }
    out
}

/// Onboard a project: store it (a new scan) or take the stored one, ask
/// nothing more of a library, record its GitHub, read its gitops folder
/// (first: a folder that cannot be read stores nothing), its secrets
/// from `.env`, copy its run / debug configs, and rebuild the master
/// list. A project onboarded before is onboarded again with the new
/// answers (its secrets kept).
pub fn onboard(
    db: &Db,
    cfg: &Config,
    target: Target,
    answers: Answers,
) -> anyhow::Result<(Project, Report)> {
    let root = match &target {
        Target::New(d) => d.root.clone(),
        Target::Stored(p) => p.root.clone(),
    };
    let stored = match &target {
        Target::Stored(p) => Some(p.clone()),
        Target::New(d) => db.project_by_root(&d.root)?,
    };
    let before = match stored.as_ref().and_then(|p| p.id) {
        Some(id) => db.onboarding(id)?,
        None => None,
    };
    let layout_answers = before
        .as_ref()
        .map(|b| b.layout.merged(&answers.layout))
        .unwrap_or_else(|| answers.layout.clone());
    let layout = Layout::new(&cfg.gitops, &layout_answers);
    let (gitops_dir, gitops_repo) = if answers.library {
        (None, None)
    } else {
        (answers.gitops.clone(), answers.gitops_repo.clone())
    };
    // Read first: an unreadable gitops folder stores nothing. A repo
    // read through gh was read before (off the UI thread).
    let read = match (&gitops_dir, &gitops_repo) {
        (Some(d), _) => Some(gitops::read(d, &layout)?),
        (None, Some(r)) => match &answers.gitops_read {
            Some(read) => Some(read.clone()),
            None => anyhow::bail!("{} was not read yet: name the gitops again", r.typed()),
        },
        (None, None) => None,
    };
    let env_file = answers
        .env_file
        .clone()
        .or_else(|| before.as_ref().map(|b| b.env_file.clone()))
        .unwrap_or_default();
    let mut notes = Vec::new();
    let vscode: Vec<crate::detect::vscode::Summary> = match (&stored, &target) {
        (None, Target::New(d)) => d
            .vscode
            .iter()
            .map(|c| c.summary(answers.library))
            .collect(),
        _ => Vec::new(),
    };
    let project = match (stored, target) {
        (Some(p), _) => p,
        (None, Target::New(draft)) => {
            if answers.library {
                let slug = db.free_slug(&draft.root)?;
                let mut p = Project {
                    id: None,
                    slug,
                    name: draft.name,
                    root: draft.root,
                    apps: Vec::new(),
                    added_at: String::new(),
                };
                db.insert_project(&mut p)?;
                p
            } else {
                let (p, r) = crate::onboard::onboard(db, draft)?;
                notes.extend(r.notes);
                p
            }
        }
        (None, Target::Stored(p)) => p,
    };
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let detected = detect_github(&root);
    let (github, source) = match &answers.github {
        GithubAnswer::Detect => match detected {
            Some(u) => (Some(u), GithubSource::Detected),
            None => (None, GithubSource::None),
        },
        GithubAnswer::Url(u) if !u.trim().is_empty() => {
            let u = u.trim().to_string();
            let s = if detected.as_deref() == Some(u.as_str()) {
                GithubSource::Detected
            } else {
                GithubSource::Entered
            };
            (Some(u), s)
        }
        _ => (None, GithubSource::None),
    };
    let o = Onboarding {
        project_id: pid,
        library: answers.library,
        github: github.clone(),
        github_source: source,
        gitops_path: gitops_dir,
        gitops_repo,
        layout: layout_answers.clone(),
        env_file: env_file.clone(),
        onboarded_at: before
            .as_ref()
            .map(|b| b.onboarded_at.clone())
            .unwrap_or_default(),
        refreshed_at: None,
    };
    db.save_onboarding(&o)?;
    let mut report = Report {
        slug: project.slug.clone(),
        library: answers.library,
        github,
        github_source: Some(source),
        gitops: read.as_ref().map(|r| r.dir.clone()),
        env_file: env_file_label(&project.root, &project.apps, &env_file),
        layout: layout_answers.lines(),
        apps: project.apps.len(),
        dev_env: layout.dev_env.clone(),
        notes,
        vscode,
        ..Default::default()
    };
    if !answers.library {
        let configs = run_configs_for(&project);
        db.replace_detected_configs(pid, &configs)?;
        report.configs = configs.len();
    }
    match read {
        Some(read) => {
            store_read(db, &project, &read, &layout, &env_file, &mut report)?;
            report.order_envs(&cfg.gitops.env_order);
        }
        // No gitops (or a library): nothing from an earlier answer is
        // used at launch any more; the secrets stay in the store.
        None => db.clear_gitops(pid)?,
    }
    report.master_keys = db.rebuild_master()?;
    Ok((project, report))
}

/// What a read gives the store: the environments, the secrets the
/// project's `.env` adds, and what changed.
fn store_read(
    db: &Db,
    project: &Project,
    read: &gitops::Read,
    layout: &Layout,
    env_file: &EnvFile,
    report: &mut Report,
) -> anyhow::Result<()> {
    let pid = project.id.expect("stored");
    let (diffs, counts) = db.store_gitops(pid, read, &layout.dev_env)?;
    report.diffs = diffs;
    report.imported = counts;
    report.notes.extend(read.notes.iter().cloned());
    let keys = read.all_keys();
    let files = dotenv_files(&project.root, &project.apps, env_file);
    // Counted as stored: a key the store knows keeps its flag (the
    // owner's mark, else its values'), so the note says what the store
    // holds, not what the name rule alone would make of a new key.
    let (from_file, notes) = env_file_keys_flagged(&files, &keys, &db.key_flags(pid)?);
    report.notes.extend(notes);
    // The env file's values are the lower envs' (`local`, `dit`); every
    // other env shows its secrets as placeholders to fill by hand, and
    // has no value of its plain keys (nothing missing).
    let lower = lower_envs(&db.project_envs(pid)?, &layout.dev_env);
    if lower.is_empty() && !from_file.is_empty() {
        report.notes.push(format!(
            "no `{LOCAL}` or `{DIT}` environment: the env file's values are kept for every environment, as before (name the dev env with --dev-env)"
        ));
    }
    let (secrets, plain) = db.add_env_file_values(pid, &from_file, &lower)?;
    report.secrets_added = secrets;
    report.plain_added = plain;
    let stored = db.project_env_all(pid)?;
    let mut total: Vec<&str> = Vec::new();
    let mut shadowed: Vec<String> = Vec::new();
    for s in stored.iter().filter(|s| s.origin == "dotenv") {
        if s.secret && !total.contains(&s.key.as_str()) {
            total.push(&s.key);
        }
        let gitops_has = if s.env == ALL_ENVS {
            keys.contains(&s.key)
        } else {
            s.gitops_value.is_some()
        };
        if gitops_has && !shadowed.contains(&s.key) {
            shadowed.push(s.key.clone());
        }
    }
    report.secrets_total = total.len();
    report.shadowed = shadowed;
    report.old_rule = old_rule_secrets(db, pid)?;
    report.envs = db.project_envs(pid)?;
    Ok(())
}

/// What a refresh of `project` reads: its gitops (a folder, or a repo
/// read through `gh`) and the layout to read it with. The error says why
/// there is nothing to refresh.
pub fn refresh_source(
    db: &Db,
    cfg: &Config,
    project: &Project,
) -> anyhow::Result<(GitopsAt, Layout)> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let Some(o) = db.onboarding(pid)? else {
        anyhow::bail!(
            "`{}` is not onboarded: issei onboard {} --gitops <folder>",
            project.slug,
            project.root.display()
        );
    };
    if o.library {
        anyhow::bail!("`{}` is a library: it has no env to refresh", project.slug);
    }
    let Some(at) = o.gitops() else {
        anyhow::bail!(
            "`{}` has no gitops folder: issei onboard {} --gitops <folder or repo URL>",
            project.slug,
            project.root.display()
        );
    };
    Ok((at, layout_for(cfg, &o)))
}

/// Read a project's gitops: a folder from disk, a repo through `gh`
/// (seconds: not on the UI thread).
pub fn read_gitops(at: &GitopsAt, layout: &Layout, gh: &dyn Gh) -> anyhow::Result<gitops::Read> {
    match at {
        GitopsAt::Folder(d) => gitops::read(d, layout),
        GitopsAt::Repo(r) => gitops::remote::read(gh, r, layout)
            .map(|(read, _)| read)
            .map_err(|e| anyhow::anyhow!(e)),
    }
}

/// Read an onboarded project's gitops again (a folder, or the repo
/// through `gh`): its environments and values are replaced, secrets
/// kept (new keys in its env file that gitops does not have are added),
/// the detected configs copied again, the master list rebuilt. A folder
/// or repo that cannot be read changes nothing.
pub fn refresh(db: &Db, cfg: &Config, project: &Project, gh: &dyn Gh) -> anyhow::Result<Report> {
    let (at, layout) = refresh_source(db, cfg, project)?;
    let read = read_gitops(&at, &layout, gh)?;
    refresh_read(db, cfg, project, read)
}

/// [`refresh`] with the gitops already read (the TUI reads a repo
/// through `gh` on a thread, then stores it here).
pub fn refresh_read(
    db: &Db,
    cfg: &Config,
    project: &Project,
    read: gitops::Read,
) -> anyhow::Result<Report> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let Some(mut o) = db.onboarding(pid)? else {
        anyhow::bail!("`{}` is not onboarded", project.slug);
    };
    let layout = layout_for(cfg, &o);
    let mut report = Report {
        slug: project.slug.clone(),
        refreshed: true,
        gitops: Some(read.dir.clone()),
        env_file: env_file_label(&project.root, &project.apps, &o.env_file),
        apps: project.apps.len(),
        dev_env: layout.dev_env.clone(),
        layout: o.layout.lines(),
        ..Default::default()
    };
    store_read(db, project, &read, &layout, &o.env_file, &mut report)?;
    report.order_envs(&cfg.gitops.env_order);
    let configs = run_configs_for(project);
    db.replace_detected_configs(pid, &configs)?;
    report.configs = configs.len();
    o.refreshed_at = Some(crate::db::now());
    db.save_onboarding(&o)?;
    report.master_keys = db.rebuild_master()?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn envs_are_listed_local_dit_xq1_then_the_rest_by_name_then_prod() {
        let order = names(&crate::config::DEFAULT_ENV_ORDER);
        assert_eq!(
            order_envs(&order, names(&["prod", "xq1", "dit", "local", "pac"])),
            names(&["local", "dit", "xq1", "pac", "prod"])
        );
        assert_eq!(
            order_envs(&order, names(&["zz", "prod", "aa", "dit"])),
            names(&["dit", "aa", "zz", "prod"])
        );
        // Each name once; an empty list keeps nothing back.
        assert_eq!(order_envs(&order, names(&["dit", "dit"])), names(&["dit"]));
        assert!(order_envs(&order, Vec::new()).is_empty());
        // Another order: its names first; one it lists after prod stays
        // after it; without prod the rest go last.
        assert_eq!(
            order_envs(
                &names(&["pac", "local", "prod", "dit"]),
                names(&["dit", "local", "xq1", "prod", "pac"])
            ),
            names(&["pac", "local", "xq1", "prod", "dit"])
        );
        assert_eq!(
            order_envs(&names(&["xq1"]), names(&["prod", "local", "xq1"])),
            names(&["xq1", "local", "prod"])
        );
    }

    fn var(k: &str, v: &str) -> EnvVar {
        EnvVar::new(k, v)
    }

    #[test]
    fn remotes_prefer_origin_on_github() {
        let cfg = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = git@github.com:up/x.git\n[remote \"origin\"]\n\turl = https://github.com/me/x.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        let r = remotes(cfg);
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[1],
            ("origin".into(), "https://github.com/me/x.git".into())
        );
    }

    #[test]
    fn host_keys_follow_the_port_key_and_skip_other_services() {
        let k = own_host_keys(Some("SVC_HTTP_PORT"));
        assert!(k.contains(&"SVC_HTTP_HOST".to_string()));
        assert!(k.contains(&"SVC_HOST".to_string()));
        assert!(k.contains(&"HOST".to_string()));
        assert!(!k.contains(&"DB_HOST".to_string()));
        assert!(!own_host_keys(None).contains(&"SVC_HOST".to_string()));
    }

    #[test]
    fn local_leaves_an_infra_url_spelling_port_inside_a_word_alone() {
        // Before the fix `REPORT_SERVICE_URL` (the first key holding the
        // letters PORT) was taken for the app's port key and `local`
        // got the app's port in place of the infra URL.
        let dev = vec![
            var("REPORT_SERVICE_URL", "https://report.dit.example.test"),
            var("SVC_PORT", "3017"),
            var("KAFKA_BOOTSTRAP", "kafka.dit.example.test:9093"),
        ];
        let mut app = App::new("svc", ".", crate::model::AppKind::Python);
        app.default_port = Some(8000);
        let shared: BTreeSet<String> = dev.iter().map(|v| v.key.clone()).collect();
        let (local, changed) = derive_local(&dev, &shared, Some(&app));
        let get = |k: &str| local.iter().find(|v| v.key == k).unwrap().value.clone();
        assert_eq!(get("REPORT_SERVICE_URL"), "https://report.dit.example.test");
        assert_eq!(get("KAFKA_BOOTSTRAP"), "kafka.dit.example.test:9093");
        assert_eq!(get("SVC_PORT"), "8000");
        assert_eq!(changed, vec!["SVC_PORT"]);
    }

    #[test]
    fn local_is_dev_with_the_app_s_host_and_port_local() {
        let dev = vec![
            var("SVC_PORT", "3017"),
            var("SVC_HOST", "svc.dit.example.test"),
            var("DB_HOST", "db.dit.example.test"),
            var("SVC_BASE_URL", "https://svc.dit.example.test"),
        ];
        let mut app = App::new("svc", ".", crate::model::AppKind::Node);
        app.port_key = Some("PORT".into()); // not in dev: detection picks SVC_PORT
        app.default_port = Some(4100);
        // Every dev key here is gitops's.
        let shared: BTreeSet<String> = dev.iter().map(|v| v.key.clone()).collect();
        let (local, changed) = derive_local(&dev, &shared, Some(&app));
        let get = |k: &str| local.iter().find(|v| v.key == k).unwrap().value.clone();
        assert_eq!(get("SVC_PORT"), "4100");
        assert_eq!(get("SVC_HOST"), "localhost");
        assert_eq!(
            get("DB_HOST"),
            "db.dit.example.test",
            "another service's host stays"
        );
        assert_eq!(get("SVC_BASE_URL"), "https://svc.dit.example.test");
        assert_eq!(changed, vec!["SVC_PORT", "SVC_HOST"]);
        // No app: only the generic host keys.
        let mut with_host = dev.clone();
        with_host.push(var("HOST", "0.0.0.0"));
        let (local, changed) = derive_local(&with_host, &shared, None);
        assert_eq!(local[0].value, "3017");
        assert_eq!(local[1].value, "svc.dit.example.test");
        assert_eq!(changed, vec!["HOST"]);
        // A PORT only the .env had (a plain value since 5.0.0, not in
        // gitops) does not hide the gitops port key: detection looks at
        // gitops's keys first, and the app's own port key is the app's
        // too, so both are.
        let mut with_env_file_port = dev.clone();
        let p = var("PORT", "9999");
        assert!(!p.secret, "PORT is plain");
        with_env_file_port.push(p);
        let (local, changed) = derive_local(&with_env_file_port, &shared, Some(&app));
        assert_eq!(local[0].value, "4100", "SVC_PORT, gitops's port key");
        assert_eq!(local[4].value, "4100", "PORT, the app's own port key");
        assert_eq!(changed, vec!["SVC_PORT", "SVC_HOST", "PORT"]);
        // The app naming no port key: gitops's SVC_PORT is still the
        // one picked, never the env file's PORT (which detection would
        // prefer by name).
        app.port_key = None;
        let (local, changed) = derive_local(&with_env_file_port, &shared, Some(&app));
        assert_eq!(local[0].value, "4100");
        assert_eq!(local[4].value, "9999", "the env file's PORT stays");
        assert_eq!(changed, vec!["SVC_PORT", "SVC_HOST"]);
        // Gitops naming no port key at all: every plain key is looked at.
        let only_hosts: Vec<EnvVar> = vec![var("SVC_HOST", "h"), var("PORT", "9999")];
        let hosts: BTreeSet<String> = ["SVC_HOST".to_string()].into();
        let (local, changed) = derive_local(&only_hosts, &hosts, Some(&app));
        assert_eq!(local[1].value, "4100");
        assert_eq!(changed, vec!["PORT"]);
    }

    #[test]
    fn env_file_keys_are_those_gitops_lacks_secret_only_by_name_or_url() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a.env");
        let b = t.path().join("b.env");
        std::fs::write(
            &a,
            "SVC_PORT=1\nSVC_TOKEN=tok-a\nBLANK=\nPORT=8000\nDATABASE_URL=postgres://u:fake-pw@db/app\nCACHE_URL=redis://cache:6379\n",
        )
        .unwrap();
        std::fs::write(&b, "SVC_TOKEN=tok-b\nOTHER_KEY=k\n").unwrap();
        let gitops: BTreeSet<String> = ["SVC_PORT".to_string()].into();
        let (s, notes) = env_file_keys(&[a, b], &gitops);
        let keys: Vec<(&str, bool)> = s.iter().map(|(k, _, f)| (k.as_str(), *f)).collect();
        assert_eq!(
            keys,
            vec![
                ("SVC_TOKEN", true),
                ("PORT", false),
                ("DATABASE_URL", true),
                ("CACHE_URL", false),
                ("OTHER_KEY", true),
            ]
        );
        assert!(s[0].1 == "tok-a", "the first file wins");
        assert!(
            notes[0].contains("4 key(s) not in gitops (2 secret, 2 plain)"),
            "{notes:?}"
        );
        assert!(
            notes.iter().all(|n| !n.contains("tok-")),
            "no value in notes"
        );
    }

    #[test]
    fn the_old_rule_line_names_keys_counts_and_the_way_out() {
        let keys: Vec<String> = ["A", "B", "C", "D", "E", "F", "G"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            old_rule_line(&keys[..1], true, "issei env relax acme", usize::MAX),
            "1 of these is secret only by the pre-5.0 rule (A): issei env relax acme makes it plain"
        );
        assert_eq!(
            old_rule_line(&keys, false, "R", 5),
            "7 keys are secret only by the pre-5.0 rule (A, B, C, D, E, +2 more): R makes them plain"
        );
        assert_eq!(
            old_rule_line(&keys[..5], false, "R", 5),
            "5 keys are secret only by the pre-5.0 rule (A, B, C, D, E): R makes them plain"
        );
    }
}
