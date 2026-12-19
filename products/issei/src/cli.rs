//! Command line surface. No subcommand = the TUI. The verbs a program
//! drives (Pluck's launcher does) follow [`crate::cli_out`]: data on
//! stdout, `--json` for one JSON value, exit 1 when the thing failed
//! and 2 for a usage error.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::{
    cli_out::{self, print_json},
    config::Config,
    db::Db,
};

#[derive(Parser, Debug)]
#[command(
    name = "issei",
    version,
    about = "one env store and launcher for all your projects"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Accepted and ignored: the TUI has one layout (a log
    /// line says so).
    #[arg(long, conflicts_with = "classic")]
    pub projects: bool,
    /// Accepted and ignored: the TUI has one layout (a log
    /// line says so).
    #[arg(long)]
    pub classic: bool,
}

impl Cli {
    /// The layout the flags ask for (ignored by the TUI, which has one layout,
    /// which only logs it); `None` = none asked.
    pub fn layout(&self) -> Option<crate::config::Layout> {
        use crate::config::Layout;
        match (self.projects, self.classic) {
            (true, _) => Some(Layout::Projects),
            (_, true) => Some(Layout::Classic),
            _ => None,
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Onboard a project from its path (scan for apps and env samples).
    Add {
        path: PathBuf,
        /// Only print what would be stored.
        #[arg(long)]
        dry_run: bool,
    },
    /// Onboard a project (a repo path, or a stored project's slug): its
    /// GitHub, whether it is a library, its env file, and its folder in
    /// the gitops repo (a folder on disk, or the repo's URL: read through
    /// gh, nothing cloned), whose env values (per environment) go into
    /// the store with the secrets from its env file. At a terminal, what
    /// the flags leave open is asked. Run again to change the answers.
    Onboard(OnboardArgs),
    /// Read an onboarded project's gitops again (a folder, or the repo
    /// through gh): environments and values replaced, secrets kept.
    Refresh {
        slug: String,
        /// The report as one JSON object (keys and counts, no values).
        #[arg(long)]
        json: bool,
    },
    /// The master env list: every key of every onboarded project per
    /// environment (`*` = secrets), the projects that have it, and
    /// whether their values agree. Secret values are never shown.
    Master {
        /// One environment only (`dit`, `pac`, `*`, …).
        #[arg(long)]
        env: Option<String>,
        /// `[{"env","key","value","common","secret","projects","used_by"}]`.
        #[arg(long)]
        json: bool,
        /// Each project's value under its row: with `--json`, each row
        /// also has `"schema":1` and `"values":[{"project","value"}]`
        /// (a secret row's values masked as its `value` is); in text, one
        /// indented line per project.
        #[arg(long)]
        detail: bool,
    },
    /// The env a launch of an onboarded project writes, from the store:
    /// one environment (`local` = dev with the app's host and port
    /// local), secrets masked.
    Dbenv {
        slug: String,
        /// The environment (`local`, `dit`, `pac`, …).
        #[arg(long, default_value = "local")]
        env: String,
        /// The app whose host and port `local` makes local (default: the
        /// first).
        #[arg(long)]
        app: Option<String>,
        /// `{"project","env","label","vars":[{"key","value","secret"}]}`.
        #[arg(long)]
        json: bool,
    },
    /// List stored projects and their apps.
    List {
        /// One JSON array: projects with their apps and ports per env.
        #[arg(long)]
        json: bool,
    },
    /// Env values: show them (secrets masked), set one from stdin,
    /// unset some.
    Env {
        #[command(subcommand)]
        cmd: EnvCmd,
    },
    /// What an editor you attach from needs for a debug run that is up:
    /// read only, nothing is written anywhere.
    Debug {
        #[command(subcommand)]
        cmd: DebugCmd,
    },
    /// Remove a project from the store (the repo is untouched).
    Remove { slug: String },
    /// An app's settings: `app set <slug> <app> --env-policy …`.
    App {
        #[command(subcommand)]
        cmd: AppCmd,
    },
    /// The store itself: move it to another Mac (`export` / `import`
    /// with a passphrase), the recovery key (`seal` / `recover`).
    Store {
        #[command(subcommand)]
        cmd: StoreCmd,
    },
    /// Give a project a short name to go by everywhere (sidebar, CLI,
    /// stories), e.g. `issei alias payments-service-backend pay`.
    Alias { slug: String, alias: String },
    /// Check env hygiene across every project (exit 1 on errors).
    Lint {
        /// `{"findings": [...], "errors": n}`.
        #[arg(long)]
        json: bool,
    },
    /// The TUI's keys, from the same tables as `?` and the status bar:
    /// every topic (`tab › state`, Type, Shared) and its rows. A query
    /// keeps the rows holding every word of it. Reads no store.
    Keys {
        /// Words a row must hold (keys, text or topic), any case.
        query: Vec<String>,
        /// `{"schema":1,"product":"issei","keys":[{"keys","what","topic","section"}]}`.
        #[arg(long, conflicts_with = "tsv")]
        json: bool,
        /// One row per line: keys, what, topic, section, tab-separated.
        #[arg(long)]
        tsv: bool,
    },
    /// Show the agents kludge's store knows and, with `--apply`, copy
    /// them into the settings (local servers, ACP command; never claude).
    Kludge {
        #[arg(long)]
        apply: bool,
    },
    /// What this machine has for the work half: the local model servers
    /// asked, the ACP command looked up, kludge's store. `--apply` pins
    /// *work: agent* when it is `auto` and only one kind is there (`acp`
    /// on a machine without aalpaca or Ollama). The install script runs it.
    Doctor {
        #[arg(long)]
        apply: bool,
        /// The report as one JSON object.
        #[arg(long)]
        json: bool,
    },
    /// Launch the apps of one or more projects headlessly, together;
    /// Ctrl-C or SIGTERM stops them all and puts the `.env` files back.
    /// `--profile` starts a saved run profile.
    Launch {
        /// Project slugs; several start as one set.
        slugs: Vec<String>,
        /// A saved run profile (its apps, env and mode; `--env` /
        /// `--mode` override).
        #[arg(long, short = 'p')]
        profile: Option<String>,
        /// The env, by a project's real env name (`issei list --json`'s
        /// `envs`: `local`, `dit`, `xq1`, `prod` for a gitops project)
        /// or one of the four envs' names (`local`, `dev`, `qa`, `prod`:
        /// dev = a gitops project's dev env, qa / prod = the settings'
        /// envs). Default: the profile's, else local.
        #[arg(long, value_name = "NAME")]
        env: Option<String>,
        #[arg(long)]
        mode: Option<crate::model::Mode>,
        /// Comma-separated app ids (default: every enabled app); one
        /// project only.
        #[arg(long, value_delimiter = ',')]
        apps: Vec<String>,
        /// Accepted and ignored (6.1.0): a pre-flight warning never stops
        /// a launch; only an error does.
        #[arg(long)]
        force: bool,
        /// What to do with each app's own env file for this launch:
        /// `replace` (issei's values only), `issei-wins` (the file
        /// kept, issei's keys written over it) or `project-wins` (its
        /// non-blank keys kept); over the apps' own and the setting.
        #[arg(long, value_name = "POLICY")]
        env_policy: Option<crate::model::EnvPolicy>,
        /// Comma-separated app ids, as `planned` names them (`api`, or
        /// `slug/api` when the launch spans projects): these run in
        /// debug mode, the rest in run mode, in one launch. Not with
        /// `--mode debug` (every app) or `--mode test`.
        #[arg(long, value_delimiter = ',', value_name = "IDS")]
        debug_apps: Vec<String>,
        /// Debugged apps wait for a debugger before their first line
        /// (debugpy `--wait-for-client`, node `--inspect-brk`); their
        /// port may open after the ready timeout without failing it.
        #[arg(long)]
        debug_wait: bool,
        /// For onboarded projects: the store environment their env comes
        /// from (`local`, `dit`, `pac`, …), over the one `--env` maps to
        /// (local → local, dev → the dev env, qa / prod → the settings).
        #[arg(long, value_name = "NAME")]
        db_env: Option<String>,
        /// One JSON event per line instead of text (`type`: preflight,
        /// planned, env, pre, spawned, output, up, done, exited, fail,
        /// debug_ready, debug_fail, all_up, launch_json, teardown, down).
        #[arg(long)]
        json: bool,
        /// The same JSON event lines as `--json`, written to this file
        /// (created or truncated, mode 0600); stdout keeps the text
        /// unless `--json` is given too.
        #[arg(long, value_name = "PATH")]
        events: Option<PathBuf>,
    },
    /// Run profiles: a named set of apps with an env and a mode, started
    /// with one pick in the run tab or `issei launch --profile`.
    Profile {
        #[command(subcommand)]
        cmd: ProfileCmd,
    },
    /// Merge a .env-style file (or stdin with `-`) into one env of an app.
    /// For a project onboarded with gitops the env is the project's, in
    /// the store: its values are stored (origin `edited`), its new keys
    /// added, nothing removed and a blank never clears a value; a file
    /// that does not parse changes nothing and names the line. Prints
    /// counts, never a value.
    Import {
        slug: String,
        app: String,
        file: PathBuf,
        /// local / dev / qa / prod, or for a project onboarded with
        /// gitops one of its environments (`dit`, `xq1`).
        #[arg(long, default_value = "local")]
        env: String,
    },
    /// Undo a run that never ended (issei was killed): stop the apps it
    /// left running and put back their `.env` files. A run whose issei
    /// is still running is left alone.
    Restore {
        /// Say what would be done; change nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
        /// Only this run (an id from `--dry-run`); repeatable. A run
        /// whose issei is alive is still skipped.
        #[arg(long = "run", value_name = "ID")]
        runs: Vec<i64>,
    },
    /// Stories (the work half): add from Jira or a file, find in Jira,
    /// list, show, write the plan file, remove.
    Story {
        #[command(subcommand)]
        cmd: StoryCmd,
    },
    /// The story API's bearer token: get it the way a story fetch
    /// would (the store's while it is good, else fetched and kept) and
    /// say its state, never the token itself; `set`, `clear` and
    /// `test` manage the Jira token and the client secret.
    Token {
        #[command(subcommand)]
        cmd: Option<TokenCmd>,
        /// Fetch a new token even when the store's is still good.
        #[arg(long)]
        refresh: bool,
        /// Write the bare token to stdout, for a pipe only (refused at
        /// a terminal); the status line goes to stderr.
        #[arg(long, conflicts_with = "json")]
        print: bool,
        /// `{"source":"cache"|"fetched","expires_at":<unix>|null,"expires_in":<secs>|null,"endpoint_host":"…"}`.
        #[arg(long)]
        json: bool,
    },
    /// The settings as the Settings tab lists them, by key
    /// (`jira-url`, `token-client-id`, …): `get` shows (secrets masked),
    /// `set` changes; a secret comes on stdin (`-`), never argv.
    Settings {
        #[command(subcommand)]
        cmd: SettingsCmd,
    },
    #[command(hide = true, subcommand)]
    Fake(crate::fake::Fake),
}

/// `issei onboard`'s answers; what is not given is asked at a terminal.
#[derive(clap::Args, Debug)]
pub struct OnboardArgs {
    /// The repo folder, or the slug of a project already stored.
    pub path: String,
    /// A library: nothing to run, no env; nothing else is asked.
    #[arg(long)]
    pub library: bool,
    /// Its GitHub URL (when the repo has no GitHub remote to read).
    #[arg(long, conflicts_with = "no_github")]
    pub github: Option<String>,
    /// It has no GitHub.
    #[arg(long)]
    pub no_github: bool,
    /// Its gitops: a folder (holding values.yaml and envs/), or the
    /// gitops repo's URL (https://host/org/repo, git@host:org/repo.git,
    /// org/repo; /tree/<branch>/<folder> or #<folder> names the folder).
    /// A repo is read from a clone found on disk, else through gh.
    #[arg(long, conflicts_with = "no_gitops", value_name = "FOLDER|URL")]
    pub gitops: Option<String>,
    /// It has no gitops folder (launches keep issei's own env values).
    #[arg(long)]
    pub no_gitops: bool,
    /// The env file its secrets are read from, relative to the project
    /// (`.env.local`, `env/dev.env`, …), or `none`. Default: the one
    /// chosen before, else the first found (`.env`, `.env.local`, …).
    #[arg(long, value_name = "PATH|none")]
    pub env_file: Option<String>,
    /// This project's name for the mapping holding the env values
    /// (default: the gitops-values-key setting, `environmentVars`).
    #[arg(long, value_name = "NAME")]
    pub values_key: Option<String>,
    /// The dotted path to that mapping (`svc.config.environmentVars`).
    #[arg(long, value_name = "PATH")]
    pub values_path: Option<String>,
    /// The folder holding one folder per environment (default `envs`).
    #[arg(long, value_name = "NAME")]
    pub envs_dir: Option<String>,
    /// A values file name (repeatable; default values.yaml, values.yml).
    #[arg(long = "values-file", value_name = "NAME")]
    pub values_files: Vec<String>,
    /// The dev environment, which `local` is derived from (default `dit`).
    #[arg(long, value_name = "NAME")]
    pub dev_env: Option<String>,
    /// The environment `launch --env qa` uses.
    #[arg(long, value_name = "NAME")]
    pub qa_env: Option<String>,
    /// The environment `launch --env prod` uses (default `prod`).
    #[arg(long, value_name = "NAME")]
    pub prod_env: Option<String>,
    /// Which of the project's VS Code launch configs (.vscode/launch.json,
    /// an app folder's, a *.code-workspace) become apps: `all`, `none`,
    /// or their names, comma separated. Default: each one that can run,
    /// unless a detected app sits in its folder. A new project only.
    #[arg(long, value_name = "all|none|NAME,NAME")]
    pub vscode: Option<String>,
    /// The report as one JSON object (keys and counts, no values); asks
    /// nothing.
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum TokenCmd {
    /// Store the Jira token (Cloud API token or Data Center PAT) or the
    /// token endpoint's client secret, read from stdin: `-` is the
    /// only value taken (a terminal prompts without echo).
    #[command(group = clap::ArgGroup::new("which").required(true))]
    Set {
        /// The Jira token (*work: jira token*).
        #[arg(long, group = "which")]
        jira: bool,
        /// The OAuth client secret (*token: client secret*); the cached
        /// bearer token is dropped with it.
        #[arg(long, group = "which")]
        client_secret: bool,
        /// Must be `-`: the value is read from stdin.
        value: String,
        /// `{"setting":"jira token"|"client secret","chars":<n>}`.
        #[arg(long)]
        json: bool,
    },
    /// Forget the Jira token, the client secret and/or every cached
    /// bearer token; no flag = all three.
    Clear {
        #[arg(long)]
        jira: bool,
        #[arg(long)]
        client_secret: bool,
        /// The cached bearer tokens in the store.
        #[arg(long)]
        cached: bool,
        /// `{"jira_token_cleared":bool,"client_secret_cleared":bool,"cached_dropped":<n>}`.
        #[arg(long)]
        json: bool,
    },
    /// Try the settings: the token (when a token endpoint is set), then
    /// one story by KEY the way a fetch would (the story API, else
    /// Jira), or Jira's `/myself` without a KEY. Prints the HTTP status
    /// and what came back, never the story's text. Exit 1 when a step
    /// fails.
    Test {
        /// A story key (or issue URL); the story API needs one.
        key: Option<String>,
        /// One object: `ok`, `source`, `site`, `token`, `call`, `found`, `error`.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum SettingsCmd {
    /// One setting, or every one without a KEY; secrets masked.
    Get {
        key: Option<String>,
        /// `{"key","label","kind","secret","value"}` (an array without a KEY).
        #[arg(long)]
        json: bool,
    },
    /// Change one setting. `-` reads the value from stdin (a terminal
    /// prompts; without echo for a secret); a secret takes nothing else.
    Set {
        key: String,
        value: String,
        /// The same object as `get`, plus `"set":true`.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum EnvCmd {
    /// The env values of a project's apps, secrets masked unless
    /// `--reveal`. A project onboarded with gitops shows its env in the
    /// store: `local` and each environment, every value with its origin.
    Show {
        slug: String,
        /// One app only.
        #[arg(long)]
        app: Option<String>,
        /// One env only: local / dev / qa / prod, or for a project
        /// onboarded with gitops one of its environments (`dit`, `xq1`).
        #[arg(long)]
        env: Option<String>,
        /// Print secret values instead of the mask.
        #[arg(long)]
        reveal: bool,
        /// `[{"app","env","key","value","secret","masked"}]`; a project
        /// onboarded with gitops adds `"origin"` (`gitops`, `.env`,
        /// `edited`, `derived`, null), `"gitops_differs"`, `"needs_value"`.
        #[arg(long)]
        json: bool,
    },
    /// Set (or create) one value; the value is read from stdin, never
    /// from the command line (a terminal stdin is an error). For a
    /// project onboarded with gitops the value is the project's, in the
    /// store env named (`local`, `dit`, ...; dev / qa / prod as a launch
    /// maps them), and its origin becomes `edited`.
    Set {
        slug: String,
        app: String,
        env: String,
        key: String,
        /// Mark the key secret (masked) in every env of the app.
        #[arg(long, conflicts_with = "plain")]
        secret: bool,
        /// Mark the key not secret in every env of the app.
        #[arg(long)]
        plain: bool,
        #[arg(long)]
        json: bool,
    },
    /// Mark a key a secret or plain, in every env of the project (no
    /// value is read or printed; the value stays as it is). A secret is
    /// masked, and an env with no value for it shows `- needs value` (a launch
    /// starts without it: the app says what it needs); a plain key is shown and never
    /// missing. For a project onboarded with gitops the mark is the
    /// owner's: onboarding again and a refresh keep it. Exactly one of
    /// `--secret` / `--plain`.
    Mark {
        slug: String,
        key: String,
        #[arg(long, conflicts_with = "plain", required_unless_present = "plain")]
        secret: bool,
        #[arg(long)]
        plain: bool,
        /// `{"project","key","secret","values"}`: `values` = how many
        /// stored values took the flag.
        #[arg(long)]
        json: bool,
    },
    /// Make plain the keys a store made before 5.0.0 made secret by its
    /// old rule (every key of the project's env file that gitops lacks):
    /// a key flagged secret, not marked by you, in no gitops environment,
    /// whose name and every value the name / value rule calls plain. Each
    /// is marked plain as `issei env mark <slug> KEY --plain` does (your
    /// mark: a refresh keeps it). Names only; no value is read or
    /// printed. Nothing is ever relaxed without this (or `R` in the Env
    /// tab).
    Relax {
        /// The project; or `--all`.
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        slug: Option<String>,
        /// Every project whose env is in the store.
        #[arg(long)]
        all: bool,
        /// List the keys; change nothing.
        #[arg(long)]
        dry_run: bool,
        /// `[{"project","keys","applied"}]`: `applied` = the keys were
        /// made plain by this call (false under `--dry-run`, and when
        /// there were none).
        #[arg(long)]
        json: bool,
    },
    /// How the environment a launch gives each app differs from this
    /// shell's, key by key, and where each value comes from: `shell`
    /// (your login shell's startup files, when issei runs without
    /// them), `imported: gitops` / `.env` / `edited` / `derived` (the
    /// store), `command`, `issei: venv` / `launch PATH setting`. The
    /// launch is planned exactly as `issei launch` plans it; nothing is
    /// started or written. Secret values are masked (a key is a secret
    /// by its name, its value or its mark).
    Diff {
        slug: String,
        /// One app only.
        #[arg(long)]
        app: Option<String>,
        /// The env, as `issei launch --env` takes it (default local).
        #[arg(long, value_name = "NAME")]
        env: Option<String>,
        /// The mode, as `issei launch --mode` (default run).
        #[arg(long)]
        mode: Option<crate::model::Mode>,
        /// Every key, the ones passed on as they are too (`=`).
        #[arg(long)]
        all: bool,
        /// `[{"app","key","change","source","value","was","secret"}]`.
        #[arg(long)]
        json: bool,
    },
    /// Remove keys from one env of an app (of the project, for one
    /// onboarded with gitops), all or nothing.
    Unset {
        slug: String,
        app: String,
        env: String,
        #[arg(required = true)]
        keys: Vec<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum DebugCmd {
    /// The VS Code attach configuration of each debugged app of a
    /// running debug launch of the project (`issei launch <slug> --mode
    /// debug`, or `b` in the TUI): paste it into `.vscode/launch.json`'s
    /// `"configurations"` or your user settings' `"launch"`. Names the
    /// project's own attach config on the same port when it has one.
    /// Exit 1 when no debug run of the project is up.
    AttachConfig {
        slug: String,
        /// One app only.
        app: Option<String>,
        /// `[{"app","adapter","port","pid","cwd","listening","config","vscode"}]`:
        /// `config` is the launch.json entry, `vscode` the name of the
        /// project's own matching attach config (or null).
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProfileCmd {
    /// List the saved profiles.
    List {
        /// One JSON array: name, env, mode, apps.
        #[arg(long)]
        json: bool,
    },
    /// Save (or replace) a profile from project slugs; `--apps` picks
    /// within one project.
    Save {
        name: String,
        #[arg(required = true)]
        slugs: Vec<String>,
        /// One of the projects' env names (`issei list --json`'s
        /// `envs`: `local`, `dit`, `xq1`, … for a gitops project; the
        /// four envs otherwise).
        #[arg(long, default_value = "local", value_name = "NAME")]
        env: String,
        #[arg(long, default_value = "run")]
        mode: crate::model::Mode,
        /// Comma-separated app ids (default: every enabled app); one
        /// project only.
        #[arg(long, value_delimiter = ',')]
        apps: Vec<String>,
    },
    /// Delete a profile (the projects stay).
    Rm { name: String },
}

#[derive(Subcommand, Debug)]
pub enum StoryCmd {
    /// Add a story by Jira key or issue URL (fetched when a Jira token
    /// is set), or from a text file (first line = summary).
    Add {
        reference: String,
        #[arg(long)]
        from_file: Option<PathBuf>,
        /// Comma-separated project slugs the story is worked on in.
        #[arg(long, value_delimiter = ',')]
        repos: Vec<String>,
    },
    /// Look issues up in Jira without storing them: a key in any case
    /// (`proj-2134`), an issue URL, `@<userid>` (the assignee: the
    /// username on Server / Data Center, the email, name or account id
    /// on Cloud) or `@me`. A search lists open issues (`--all` adds
    /// done ones), newest updated first, at most 50; a known user with
    /// none is an empty list. Exit 3 when there is no Jira URL / token
    /// or Jira refuses it, 1 when the issue or user is not found.
    Find {
        query: String,
        /// Include done issues in a search.
        #[arg(long)]
        all: bool,
        /// One JSON array: `[{key, summary, status, type, assignee,
        /// updated, url, stored}]`.
        #[arg(long)]
        json: bool,
    },
    /// List stored stories with their state, repos and branches.
    List {
        /// One JSON array of stories.
        #[arg(long)]
        json: bool,
    },
    /// Print a story: text, state, repos, branches, transcript size.
    Show {
        key: String,
        /// The story as one JSON object (with its text and notes).
        #[arg(long)]
        json: bool,
    },
    /// Write the plan file (`.issei/<KEY>.md` in the story's first repo)
    /// when it is not there yet, and print its path.
    Plan {
        key: String,
        /// Rewrite it from the story even when it exists.
        #[arg(long)]
        force: bool,
    },
    /// Remove a story and its transcript (repos and branches are untouched).
    Remove { key: String },
}

pub fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // A program's call (`--json`) never waits on a Keychain dialog: a
    // read the item does not allow fails at once with the line that
    // names `issei store unlock` (`db::key::Refused`).
    // Linux: a call with no terminal on stdin or stderr is a program's
    // too, `--json` or not (`db::key::interactive_for`).
    {
        use std::io::IsTerminal;
        crate::db::key::set_interactive(crate::db::key::interactive_for(
            std::env::args_os(),
            std::io::stdin().is_terminal(),
            std::io::stderr().is_terminal(),
        ));
    }
    // A store never moved to ~/.klugutils/data/issei: say where it is,
    // once, and carry on with the new folder (nothing is moved here).
    if let Some(line) = crate::db::unmigrated_line() {
        eprintln!("{line}");
    }
    // A CLI call writes no log of its own, but keeps the retention
    // rule for the file the TUI writes (the TUI sweeps as it runs).
    if cli.command.is_some()
        && let Ok(root) = crate::db::store_root()
        && root.join("logs").is_dir()
    {
        crate::logs::sweep(&root.join("logs"));
    }
    let layout = cli.layout();
    if layout.is_some() && cli.command.is_some() {
        cli_out::usage(
            "--projects / --classic choose the TUI's layout: give them without a command",
        );
    }
    match cli.command {
        None => {
            crate::db::set_quiet();
            tui_main(layout)
        }
        Some(Command::Story { cmd }) => story(cmd),
        Some(Command::Token {
            cmd,
            refresh,
            print,
            json,
        }) => token_cmd(cmd, refresh, print, json),
        Some(Command::Settings { cmd }) => settings_cmd(cmd),
        Some(Command::Add { path, dry_run }) => add(&path, dry_run),
        Some(Command::Onboard(args)) => onboard_cmd(args),
        Some(Command::Refresh { slug, json }) => refresh_cmd(&slug, json),
        Some(Command::Master { env, json, detail }) => master_cmd(env.as_deref(), json, detail),
        Some(Command::Dbenv {
            slug,
            env,
            app,
            json,
        }) => dbenv_cmd(&slug, &env, app.as_deref(), json),
        Some(Command::List { json }) => list(json),
        Some(Command::Env { cmd }) => env_cmd(cmd),
        Some(Command::Debug { cmd }) => debug_cmd(cmd),
        Some(Command::Lint { json }) => lint(json),
        Some(Command::Keys { query, json, tsv }) => keys_cmd(&query.join(" "), json, tsv),
        Some(Command::Kludge { apply }) => kludge(apply),
        Some(Command::Doctor { apply, json }) => doctor(apply, json),
        Some(Command::Launch {
            slugs,
            profile,
            env,
            mode,
            apps,
            force,
            env_policy,
            debug_apps,
            debug_wait,
            db_env,
            json,
            events,
        }) => launch(LaunchArgs {
            slugs,
            profile,
            env,
            mode,
            apps,
            force,
            env_policy,
            debug_apps,
            debug_wait,
            db_env,
            json,
            events,
        }),
        Some(Command::App { cmd }) => app_cmd(cmd),
        Some(Command::Store { cmd }) => store_cmd(cmd),
        Some(Command::Profile { cmd }) => profile(cmd),
        Some(Command::Import {
            slug,
            app,
            file,
            env,
        }) => import(&slug, &app, &file, &env),
        Some(Command::Restore {
            dry_run,
            json,
            runs,
        }) => restore(dry_run, json, &runs),
        Some(Command::Fake(f)) => crate::fake::run(f),
        Some(Command::Remove { slug }) => {
            let db = Db::open_default()?;
            if db.delete_project(&slug)? {
                println!("removed {slug}");
            } else {
                anyhow::bail!("no project `{slug}`");
            }
            Ok(())
        }
        Some(Command::Alias { slug, alias }) => {
            let db = Db::open_default()?;
            let new = db.rename_project(&slug, &alias)?;
            println!("{slug} → {new}");
            Ok(())
        }
    }
}

fn add(path: &std::path::Path, dry_run: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let draft = crate::detect::scan(path, &cfg)?;
    println!("{}  ({})", draft.name, draft.root.display());
    for a in &draft.apps {
        println!(
            "  {:<18} {:<7} {:<8} {:<24} port {:<12} run: {}",
            a.app_id,
            a.kind.to_string(),
            a.role.to_string(),
            a.dir.display(),
            match (&a.port_key, a.default_port) {
                (Some(k), Some(p)) => format!("{k}={p}"),
                (Some(k), None) => k.clone(),
                _ => "-".into(),
            },
            a.run.join(" ")
        );
        if let Some(s) = &a.sample {
            println!("  {:<18} sample: {}", "", s.display());
        }
    }
    // `add` asks nothing, so it takes no launch config: they are listed,
    // and `onboard --vscode` (or the TUI) is where one is chosen.
    let mut draft = draft;
    for c in &mut draft.vscode {
        c.checked = false;
    }
    let shown: Vec<_> = draft.vscode.iter().map(|c| c.summary(false)).collect();
    for l in crate::projenv::vscode_lines(&shown) {
        println!("{l}");
    }
    if draft.vscode.iter().any(|c| c.selectable()) {
        println!(
            "  (to take launch configs as apps: issei onboard <path> --vscode all|'Name,Name')"
        );
    }
    for n in &draft.notes {
        println!("  note: {n}");
    }
    if dry_run {
        return Ok(());
    }
    let (_, report) = crate::onboard::onboard(&db, draft)?;
    println!(
        "stored as `{}`: {} app(s), {} env value(s) seeded",
        report.slug, report.apps, report.env_rows
    );
    Ok(())
}

/// One answer typed at a terminal (the question on stderr).
fn ask(question: &str) -> anyhow::Result<String> {
    use std::io::Write;
    eprint!("{question} ");
    std::io::stderr().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s.trim().to_string())
}

fn yes(answer: &str) -> bool {
    matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes")
}

fn onboard_cmd(a: OnboardArgs) -> anyhow::Result<()> {
    use std::io::IsTerminal;

    use crate::projenv::{self, Answers, GithubAnswer, Target};
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let asking = !a.json && std::io::stdin().is_terminal();
    let p = projenv::expand_home(&a.path);
    let target = if p.is_dir() {
        let root = p
            .canonicalize()
            .map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
        match db.project_by_root(&root)? {
            Some(stored) => Target::Stored(stored),
            None => Target::New(crate::detect::scan(&root, &cfg)?),
        }
    } else if let Some(stored) = db.get_project(&a.path)? {
        Target::Stored(stored)
    } else {
        anyhow::bail!("{}: not a folder or a stored project", a.path);
    };
    let mut target = target;
    if let Target::New(d) = &mut target {
        if let Some(choice) = &a.vscode {
            choose_vscode(&mut d.vscode, choice);
        }
        if asking && !d.vscode.is_empty() {
            let shown: Vec<_> = d.vscode.iter().map(|c| c.summary(false)).collect();
            for l in projenv::vscode_lines(&shown) {
                eprintln!("{}", l.trim_start());
            }
            eprintln!("(choose with --vscode all|none|'Name,Name')");
        }
    } else if a.vscode.is_some() && !a.json {
        eprintln!(
            "note: --vscode is for a new project; {} is stored already (its apps are edited on the projects tab)",
            a.path
        );
    }
    let (root, app_list, names) = match &target {
        Target::New(d) => (d.root.clone(), d.apps.clone(), vec![d.name.clone()]),
        Target::Stored(p) => (
            p.root.clone(),
            p.apps.clone(),
            vec![p.slug.clone(), p.name.clone()],
        ),
    };
    // The launch configs checked count as apps to run.
    let apps = app_list.len()
        + match &target {
            Target::New(d) => d.vscode.iter().filter(|c| c.checked).count(),
            Target::Stored(_) => 0,
        };
    let before = match &target {
        Target::Stored(p) => p.id.map(|id| db.onboarding(id)).transpose()?.flatten(),
        Target::New(_) => None,
    };
    if asking {
        eprintln!("onboarding {} ({apps} app(s) detected)", root.display());
    }
    // A library is asked first (then nothing else is); no apps found
    // makes yes the default.
    let library = a.library
        || (asking && !a.no_gitops && a.gitops.is_none() && {
            let ans = ask(&format!(
                "a library (nothing to run, no env)? [{}]",
                if apps == 0 { "Y/n" } else { "y/N" }
            ))?;
            if ans.is_empty() { apps == 0 } else { yes(&ans) }
        });
    let detected = projenv::detect_github(&root);
    let github = if a.no_github {
        GithubAnswer::No
    } else if let Some(u) = &a.github {
        GithubAnswer::Url(u.clone())
    } else if let Some(u) = &detected {
        if asking {
            eprintln!("GitHub: {u} (from the repo's remote)");
        }
        GithubAnswer::Detect
    } else if asking {
        let u = ask("no GitHub remote found. Does it have a GitHub? Its URL, or Enter for no:")?;
        if u.is_empty() {
            GithubAnswer::No
        } else {
            GithubAnswer::Url(u)
        }
    } else {
        // Kept from before when there is nothing to read now.
        match before.as_ref().and_then(|b| b.github.clone()) {
            Some(u) => GithubAnswer::Url(u),
            None => GithubAnswer::Detect,
        }
    };
    // The env file secrets come from.
    let env_file = if library {
        None
    } else if let Some(e) = &a.env_file {
        Some(projenv::env_file_answer(&root, e).map_err(anyhow::Error::msg)?)
    } else if asking {
        Some(ask_env_file(&root, &app_list, before.as_ref())?)
    } else {
        None
    };
    let layout = crate::gitops::LayoutOverride {
        values_key: a.values_key,
        values_path: a.values_path,
        envs_dir: a.envs_dir,
        values_files: (!a.values_files.is_empty()).then_some(a.values_files),
        dev_env: a.dev_env,
        qa_env: a.qa_env,
        prod_env: a.prod_env,
    };
    // The gitops: a folder, or the repo by its URL.
    let had = before.as_ref().and_then(|b| b.gitops_text());
    let typed = if library || a.no_gitops {
        None
    } else if let Some(g) = &a.gitops {
        Some(g.clone())
    } else if asking {
        let q = match &had {
            Some(h) => format!("its gitops: a folder, or the repo's URL [{h}] (- for none):"),
            None => {
                "its gitops: a folder, or the repo's URL (values.yaml, envs/<env>/…), or Enter for none:"
                    .into()
            }
        };
        let g = ask(&q)?;
        match g.as_str() {
            "-" => None,
            "" => had.clone(),
            g => Some(g.to_string()),
        }
    } else {
        had.clone()
    };
    let github_url = match &github {
        GithubAnswer::Url(u) => Some(u.clone()),
        GithubAnswer::Detect => detected.clone(),
        GithubAnswer::No => None,
    };
    let stored_id = match &target {
        Target::Stored(p) => p.id,
        Target::New(_) => None,
    };
    let read_layout = projenv::layout_with(&db, &cfg, stored_id, &layout)?;
    let ctx = projenv::locate_ctx(&db, &cfg, &root, &names, github_url.as_deref(), read_layout);
    let gh = crate::gitops::remote::GhCli::find();
    let mut typed = typed;
    let located = loop {
        let Some(t) = typed.as_deref() else {
            break crate::gitops::locate::Located::Empty;
        };
        if !a.json {
            eprintln!("{}", crate::gitops::locate::working_on(t, &ctx));
        }
        let at = crate::gitops::locate::resolve(t, &ctx, &gh).map_err(anyhow::Error::msg)?;
        let crate::gitops::locate::Located::Choose { where_, options } = &at else {
            break at;
        };
        // Several folders could be it: pick one at a terminal, else
        // name them with the exact flag.
        let list: Vec<String> = options
            .iter()
            .enumerate()
            .map(|(i, o)| format!("  {}. {}    --gitops '{}'", i + 1, o.label, o.input))
            .collect();
        if asking {
            eprintln!(
                "several folders in {where_} hold {}:\n{}",
                ctx.layout.files_text(),
                list.join("\n")
            );
            let n = ask("which one (its number, or - for none)?")?;
            if n == "-" {
                typed = None;
                continue;
            }
            match n
                .parse::<usize>()
                .ok()
                .and_then(|i| options.get(i.wrapping_sub(1)))
            {
                Some(o) => typed = Some(o.input.clone()),
                None => anyhow::bail!("`{n}` is not one of 1-{}", options.len()),
            }
            continue;
        }
        anyhow::bail!(
            "several folders in {where_} hold {}; name the project's own with --gitops:\n{}",
            ctx.layout.files_text(),
            list.join("\n")
        );
    };
    if !a.json
        && let crate::gitops::locate::Located::Local { notes, .. } = &located
    {
        for n in notes {
            eprintln!("note: {n}");
        }
    }
    let answers = Answers {
        library,
        github,
        env_file,
        layout,
        ..Answers::default()
    }
    .with_located(located);
    let (_, report) = projenv::onboard(&db, &cfg, target, answers)?;
    if a.json {
        print_json(&serde_json::to_value(&report)?);
    } else {
        for l in report.lines() {
            println!("{l}");
        }
    }
    Ok(())
}

/// `--vscode`: `all` checks every launch config that can run, `none`
/// none, else exactly the ones named (comma separated; any case). A name
/// not found, or one that cannot run, is a usage error (exit 2).
fn choose_vscode(cands: &mut [crate::detect::vscode::Candidate], choice: &str) {
    let choice = choice.trim();
    match choice {
        "all" => cands.iter_mut().for_each(|c| c.checked = c.selectable()),
        "none" | "" => cands.iter_mut().for_each(|c| c.checked = false),
        list => {
            let names: Vec<&str> = list
                .split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .collect();
            for n in &names {
                let found = cands
                    .iter()
                    .find(|c| c.name == *n)
                    .or_else(|| cands.iter().find(|c| c.name.eq_ignore_ascii_case(n)));
                match found {
                    None => {
                        let have: Vec<&str> = cands.iter().map(|c| c.name.as_str()).collect();
                        cli_out::usage(&format!(
                            "--vscode: no launch config `{n}` (found: {})",
                            if have.is_empty() {
                                "none".to_string()
                            } else {
                                have.join(", ")
                            }
                        ));
                    }
                    Some(c) if !c.selectable() => cli_out::usage(&format!(
                        "--vscode: `{}` cannot run: {}",
                        c.name,
                        c.reason.as_deref().unwrap_or_default()
                    )),
                    Some(_) => {}
                }
            }
            for c in cands.iter_mut() {
                c.checked = names
                    .iter()
                    .any(|n| c.name == *n || c.name.eq_ignore_ascii_case(n));
            }
        }
    }
}

/// The env file question at a terminal: the files found (the first is
/// Enter's answer, or the one chosen before), a path, or `-` for none.
fn ask_env_file(
    root: &std::path::Path,
    apps: &[crate::model::App],
    before: Option<&crate::projenv::Onboarding>,
) -> anyhow::Result<crate::projenv::EnvFile> {
    use crate::projenv::{self, EnvFile};
    let found = crate::detect::env_files(root, apps);
    let kept = before
        .map(|b| b.env_file.clone())
        .filter(|e| *e != EnvFile::Auto);
    if found.is_empty() {
        eprintln!("no env file found in {}", root.display());
    } else {
        eprintln!("env files found:");
        for (i, f) in found.iter().enumerate() {
            eprintln!("  {}. {}", i + 1, f.display());
        }
    }
    loop {
        let default = match (&kept, found.first()) {
            (Some(k), _) => k.text(),
            (None, Some(f)) => f.display().to_string(),
            (None, None) => "none".into(),
        };
        let ans = ask(&format!(
            "its env file (secrets come from it): a number, a path, or - for none [{default}]:"
        ))?;
        if ans.is_empty() {
            return Ok(match (&kept, found.first()) {
                (Some(k), _) => k.clone(),
                (None, Some(f)) => EnvFile::File(f.clone()),
                (None, None) => EnvFile::None,
            });
        }
        if let Some(f) = ans
            .parse::<usize>()
            .ok()
            .and_then(|i| found.get(i.wrapping_sub(1)))
        {
            return Ok(EnvFile::File(f.clone()));
        }
        match projenv::env_file_answer(root, &ans) {
            Ok(e) => return Ok(e),
            Err(e) => eprintln!("{e}"),
        }
    }
}

fn refresh_cmd(slug: &str, json: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let project = db
        .get_project(slug)?
        .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
    let gh = crate::gitops::remote::GhCli::find();
    let report = crate::projenv::refresh(&db, &cfg, &project, &gh)?;
    if json {
        print_json(&serde_json::to_value(&report)?);
    } else {
        for l in report.lines() {
            println!("{l}");
        }
    }
    Ok(())
}

/// The schema of `issei master --json --detail`'s rows (`"schema"` in
/// each): 1 = the plain row's fields plus `values`.
pub const MASTER_DETAIL_SCHEMA: u32 = 1;

fn master_cmd(env: Option<&str>, json: bool, detail: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let rows = db.master_env(env)?;
    let values = if detail {
        db.master_env_values(env)?
    } else {
        Vec::new()
    };
    // A secret's value is never shown; a value the projects disagree on
    // has none.
    let shown = |r: &crate::projenv::MasterRow| match (&r.value, r.secret) {
        (Some(_), true) => Some(crate::db::browse::MASK.to_string()),
        (v, _) => v.clone(),
    };
    // A row's per-project values (`--detail`), masked as the row is.
    let per = |r: &crate::projenv::MasterRow| -> Vec<(String, String)> {
        values
            .iter()
            .filter(|v| v.env == r.env && v.key == r.key)
            .map(|v| {
                let value = if r.secret || v.secret {
                    crate::db::browse::MASK.to_string()
                } else {
                    v.value.clone()
                };
                (v.project.clone(), value)
            })
            .collect()
    };
    if json {
        let v: Vec<_> = rows
            .iter()
            .map(|r| {
                let mut row = serde_json::json!({
                    "env": r.env,
                    "key": r.key,
                    "value": shown(r),
                    "common": r.common,
                    "secret": r.secret,
                    "projects": r.projects,
                    "used_by": r.used_by,
                });
                if detail {
                    row["schema"] = serde_json::json!(MASTER_DETAIL_SCHEMA);
                    row["values"] = serde_json::Value::Array(
                        per(r)
                            .into_iter()
                            .map(|(project, value)| {
                                serde_json::json!({"project": project, "value": value})
                            })
                            .collect(),
                    );
                }
                row
            })
            .collect();
        print_json(&serde_json::Value::Array(v));
        return Ok(());
    }
    if rows.is_empty() {
        println!(
            "the master env list is empty — onboard a project with a gitops folder: issei onboard <path> --gitops <folder>"
        );
        return Ok(());
    }
    let kw = rows.iter().map(|r| r.key.len()).max().unwrap_or(3).max(3);
    let ew = rows.iter().map(|r| r.env.len()).max().unwrap_or(3).max(3);
    println!(
        "{:<ew$}  {:<kw$}  {:<8} {:<9} VALUE",
        "ENV", "KEY", "STATUS", "PROJECTS"
    );
    for r in &rows {
        println!(
            "{:<ew$}  {:<kw$}  {:<8} {:<9} {}",
            r.env,
            r.key,
            if r.common { "common" } else { "differs" },
            format!("{} ", r.projects),
            match shown(r) {
                Some(v) => format!("{v}  ({})", r.used_by.join(", ")),
                None => format!("({})", r.used_by.join(", ")),
            }
        );
        if detail {
            for (project, value) in per(r) {
                println!("{:<ew$}  {:<kw$}    {project}: {value}", "", "");
            }
        }
    }
    Ok(())
}

fn dbenv_cmd(slug: &str, env: &str, app: Option<&str>, json: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let project = db
        .get_project(slug)?
        .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
    let app = match app {
        Some(id) => Some(
            project
                .apps
                .iter()
                .find(|a| a.app_id == id)
                .ok_or_else(|| anyhow::anyhow!("no app `{id}` in `{slug}`"))?,
        ),
        None => project.apps.first(),
    };
    let r = crate::projenv::resolve(&db, &cfg, &project, app, env)?;
    let shown = |v: &crate::model::EnvVar| {
        if v.secret {
            crate::db::browse::MASK.to_string()
        } else {
            v.value.clone()
        }
    };
    if json {
        print_json(&serde_json::json!({
            "project": project.slug,
            "app": app.map(|a| a.app_id.clone()),
            "env": r.env,
            "label": r.label,
            "vars": r.vars.iter().map(|v| serde_json::json!({
                "key": v.key, "value": shown(v), "secret": v.secret,
            })).collect::<Vec<_>>(),
        }));
        return Ok(());
    }
    println!(
        "{}{}  {}",
        project.slug,
        app.map(|a| format!("/{}", a.app_id)).unwrap_or_default(),
        r.label
    );
    for v in &r.vars {
        println!(
            "  {}={}{}",
            v.key,
            shown(v),
            if v.secret { "  (secret)" } else { "" }
        );
    }
    Ok(())
}

fn import(slug: &str, app: &str, file: &std::path::Path, env: &str) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let (project, store) = env_project(&db, slug, Some(env))?;
    let read = || -> anyhow::Result<String> {
        Ok(if file.as_os_str() == "-" {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)?;
            s
        } else {
            std::fs::read_to_string(file)
                .map_err(|e| anyhow::anyhow!("read {}: {e}", file.display()))?
        })
    };
    if store {
        // The same path as the Env tab's `I` (`storeenv::text`).
        let a = project
            .apps
            .iter()
            .find(|a| a.app_id == app)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no app `{app}` in `{slug}`"))?;
        let cfg = Config::load(&db)?;
        let env = store_env_name(&db, &cfg, &project, env);
        let text = read()?;
        let done = crate::storeenv::text::apply(
            &db,
            &cfg,
            &project,
            Some(&a),
            &env,
            &text,
            crate::storeenv::text::Mode::Merge,
        )?;
        println!("{slug}/{app} {}", done.line());
        return Ok(());
    }
    let env = classic_env(env);
    let id = project
        .apps
        .iter()
        .find(|a| a.app_id == app)
        .and_then(|a| a.id)
        .ok_or_else(|| anyhow::anyhow!("no app `{app}` in `{slug}`"))?;
    let text = read()?;
    let c = crate::envops::import_values(&db, id, env, &text)?;
    println!(
        "{slug}/{app} {env}: {} new key(s), {} value(s) changed, {} line(s) skipped",
        c.added, c.changed, c.errors
    );
    Ok(())
}

fn list(json: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let projects = db.list_projects()?;
    if json {
        let v: Vec<_> = projects
            .iter()
            .map(|p| cli_out::project_json(&db, p))
            .collect();
        print_json(&serde_json::Value::Array(v));
        return Ok(());
    }
    if projects.is_empty() {
        println!("no projects yet — `issei add <path>`");
        return Ok(());
    }
    for p in projects {
        println!("{}  ({})", p.slug, p.root.display());
        for a in &p.apps {
            println!(
                "  {:<18} {:<7} {:<8} {}{}",
                a.app_id,
                a.kind.to_string(),
                a.role.to_string(),
                a.dir.display(),
                if a.enabled { "" } else { "  [disabled]" }
            );
        }
    }
    Ok(())
}

/// The app row id of `app` in `slug`.
fn app_row(db: &Db, slug: &str, app: &str) -> anyhow::Result<i64> {
    let project = db
        .get_project(slug)?
        .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
    project
        .apps
        .iter()
        .find(|a| a.app_id == app)
        .and_then(|a| a.id)
        .ok_or_else(|| anyhow::anyhow!("no app `{app}` in `{slug}`"))
}

/// `env set`'s value: all of stdin less one trailing newline. A
/// terminal stdin is a usage error: the value is never typed in the
/// clear or passed on the command line.
fn value_from_stdin() -> anyhow::Result<String> {
    use std::io::{IsTerminal, Read};
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        cli_out::usage(
            "env set reads the value from stdin: pipe it, e.g. printf '%s' 'the value' | issei env set …",
        );
    }
    let mut s = String::new();
    stdin.lock().read_to_string(&mut s)?;
    Ok(strip_one_newline(&s).to_string())
}

/// `s` without one trailing `\n` or `\r\n` (what `echo` and a heredoc
/// add; a value that ends in a newline on purpose sends two).
fn strip_one_newline(s: &str) -> &str {
    s.strip_suffix("\r\n")
        .or_else(|| s.strip_suffix('\n'))
        .unwrap_or(s)
}

/// `typed` as one of the four classic envs; anything else is a usage
/// error (exit 2), as clap made it before the env could be a store
/// environment's name.
fn classic_env(typed: &str) -> crate::model::EnvName {
    typed
        .parse::<crate::model::EnvName>()
        .unwrap_or_else(|e| cli_out::usage(&format!("invalid env `{typed}`: {e}")))
}

/// The project `slug`, and whether its env is in the store (onboarded
/// with gitops). An unknown project is exit 1, after a bad env name
/// (`env`, when it must be a classic one) is exit 2 as before.
fn env_project(
    db: &Db,
    slug: &str,
    env: Option<&str>,
) -> anyhow::Result<(crate::model::Project, bool)> {
    match db.get_project(slug)? {
        Some(p) => {
            let store = crate::storeenv::from_store(db, &p);
            Ok((p, store))
        }
        None => {
            if let Some(e) = env {
                classic_env(e);
            }
            anyhow::bail!("no project `{slug}`")
        }
    }
}

/// `issei env relax`'s line for one project: what was made plain
/// (`applied`), what would be (`--dry-run`), or nothing to do. Names only.
fn relax_line(slug: &str, keys: &[String], applied: bool) -> String {
    let n = keys.len();
    let list = keys.join(", ");
    match (n, applied) {
        (0, _) => format!("{slug}: nothing to relax"),
        (1, true) => format!(
            "{slug}: 1 key was secret only by the old rule and is plain now: {list} (issei env mark {slug} KEY --secret puts it back)"
        ),
        (n, true) => format!(
            "{slug}: {n} keys were secret only by the old rule and are plain now: {list} (issei env mark {slug} KEY --secret puts one back)"
        ),
        (1, false) => format!(
            "{slug}: 1 key is secret only by the old rule: {list} ({} makes it plain)",
            crate::projenv::relax_command(slug)
        ),
        (n, false) => format!(
            "{slug}: {n} keys are secret only by the old rule: {list} ({} makes them plain)",
            crate::projenv::relax_command(slug)
        ),
    }
}

/// The store env `env` names for `project` (a usage error, exit 2, when
/// it names none of its envs).
fn store_env_name(db: &Db, cfg: &Config, project: &crate::model::Project, env: &str) -> String {
    crate::storeenv::env_name(db, cfg, project, env)
        .unwrap_or_else(|e| cli_out::usage(&format!("{e:#}")))
}

fn debug_cmd(cmd: DebugCmd) -> anyhow::Result<()> {
    let DebugCmd::AttachConfig { slug, app, json } = cmd;
    let db = Db::open_default()?;
    let project = db
        .get_project(&slug)?
        .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
    let open = db.runs_open()?;
    let live = open.iter().any(|r| {
        r.owner_alive()
            && r.project_slug
                .as_deref()
                .is_none_or(|s| s.split('+').any(|x| x == slug))
    });
    let copy = db.root().join("launch").join(format!("{slug}.json"));
    let read = std::fs::read_to_string(&copy)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let (true, Some(read)) = (live, read) else {
        anyhow::bail!(
            "no debug run of `{slug}` is up: start one (issei launch {slug} --mode debug, or b in the TUI), then ask again"
        );
    };
    // The pids from the journal of the live run (the copy has none).
    let pid_of = |app: &str| {
        open.iter()
            .filter(|r| r.owner_alive())
            .flat_map(|r| r.pids.iter())
            .find(|p| p.app_id == app)
            .map(|p| p.pid)
    };
    let targets: Vec<_> = crate::debug::attach::targets_from_copy(&read, &project.root)
        .into_iter()
        .map(|mut t| {
            if t.pid == 0 {
                t.pid = pid_of(&t.app_id).unwrap_or(0);
            }
            t
        })
        .filter(|t| {
            app.as_deref().is_none_or(|a| {
                t.app_id == a || t.app_id.rsplit_once('/').is_some_and(|(_, x)| x == a)
            })
        })
        .collect();
    if targets.is_empty() {
        anyhow::bail!(
            "the debug run of `{slug}` has no {}debugger to attach to",
            app.as_deref()
                .map(|a| format!("`{a}` "))
                .unwrap_or_default()
        );
    }
    let listening =
        |t: &crate::debug::attach::Target| t.port.is_none_or(|p| !crate::launch::ports::is_free(p));
    if json {
        print_json(&serde_json::Value::Array(
            targets
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "app": t.app_id,
                        "adapter": t.adapter.to_string(),
                        "port": t.port,
                        "pid": t.pid,
                        "cwd": t.cwd,
                        "listening": listening(t),
                        "config": crate::debug::attach::vscode(t),
                        "vscode": crate::debug::attach::matching_config(&project.root, t),
                    })
                })
                .collect(),
        ));
        return Ok(());
    }
    for t in &targets {
        println!(
            "{}: {}{}",
            t.app_id,
            match t.port {
                Some(p) => format!("{} on 127.0.0.1:{p}", t.adapter),
                None => format!("{} by pid {}", t.adapter, t.pid),
            },
            if listening(t) {
                ""
            } else {
                " (not listening now)"
            }
        );
        if let Some(n) = crate::debug::attach::matching_config(&project.root, t) {
            println!("  VS Code: run \"{n}\" (your launch.json)");
        }
    }
    println!(
        "\n// paste into .vscode/launch.json \"configurations\" (or your user settings' \"launch\"):"
    );
    println!("{}", crate::debug::attach::snippet(&targets));
    Ok(())
}

fn env_cmd(cmd: EnvCmd) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    match cmd {
        EnvCmd::Show {
            slug,
            app,
            env,
            reveal,
            json,
        } => {
            let (project, store) = env_project(&db, &slug, env.as_deref())?;
            if let Some(a) = &app
                && !project.apps.iter().any(|x| &x.app_id == a)
            {
                anyhow::bail!("no app `{a}` in `{slug}`");
            }
            if store {
                let cfg = Config::load(&db)?;
                let env = env.map(|e| store_env_name(&db, &cfg, &project, &e));
                let rows = crate::storeenv::rows(
                    &db,
                    &cfg,
                    &project,
                    app.as_deref(),
                    env.as_deref(),
                    reveal,
                )?;
                if json {
                    print_json(&serde_json::to_value(&rows)?);
                    return Ok(());
                }
                // Each app's envs in the listing order (the JSON rows
                // come in it already).
                let mut rows = rows;
                let apps: Vec<&str> = project.apps.iter().map(|a| a.app_id.as_str()).collect();
                let order = crate::projenv::env_names(&db, &cfg, project.id.unwrap_or_default())?;
                rows.sort_by_key(|r| {
                    (
                        apps.iter().position(|a| *a == r.app),
                        order.iter().position(|e| *e == r.env),
                    )
                });
                for r in &rows {
                    println!(
                        "{:<14} {:<5} {:<28} {}{}",
                        r.app,
                        r.env,
                        r.key,
                        if r.needs_value {
                            "- needs value"
                        } else if r.value.is_empty() {
                            "(blank)"
                        } else {
                            &r.value
                        },
                        match (r.origin, r.gitops_differs) {
                            (_, true) => "  [gitops differs]".to_string(),
                            (Some(o), false) => format!("  [{o}]"),
                            (None, false) => String::new(),
                        }
                    );
                }
                return Ok(());
            }
            let env = env.as_deref().map(classic_env);
            let rows = cli_out::env_rows(&db, &project, app.as_deref(), env, reveal)?;
            if json {
                print_json(&serde_json::to_value(&rows)?);
                return Ok(());
            }
            for r in &rows {
                println!(
                    "{:<14} {:<5} {:<28} {}",
                    r.app,
                    r.env,
                    r.key,
                    if r.value.is_empty() {
                        "(blank)"
                    } else {
                        &r.value
                    }
                );
            }
            Ok(())
        }
        EnvCmd::Set {
            slug,
            app,
            env,
            key,
            secret,
            plain,
            json,
        } => {
            if !crate::envfile::is_valid_key(&key) {
                anyhow::bail!(
                    "`{key}` is not an env key (letters, digits and _, not starting with a digit)"
                );
            }
            let (project, store) = env_project(&db, &slug, Some(&env))?;
            if store {
                let a = project
                    .apps
                    .iter()
                    .find(|a| a.app_id == app)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("no app `{app}` in `{slug}`"))?;
                let cfg = Config::load(&db)?;
                let env = store_env_name(&db, &cfg, &project, &env);
                let value = value_from_stdin()?;
                let flag = (secret || plain).then_some(secret);
                let created =
                    crate::storeenv::set(&db, &cfg, &project, Some(&a), &env, &key, &value, flag)?;
                db.rebuild_master()?;
                let row = db
                    .project_var(project.id.unwrap_or_default(), &env, &key)?
                    .ok_or_else(|| anyhow::anyhow!("{key} was not stored"))?;
                let origin = crate::projenv::Origin::parse(&row.origin).label();
                let action = if created { "created" } else { "set" };
                if json {
                    print_json(&serde_json::json!({
                        "project": slug,
                        "app": app,
                        "env": env,
                        "key": key,
                        "action": action,
                        "secret": row.secret,
                        "origin": origin,
                    }));
                    return Ok(());
                }
                println!(
                    "{slug}/{app} {env} {key}: {action}{} [{origin}]",
                    if row.secret { " (secret)" } else { "" }
                );
                return Ok(());
            }
            let env = classic_env(&env);
            let id = app_row(&db, &slug, &app)?;
            let value = value_from_stdin()?;
            let existed = db.env_get(id, env, &key)?.is_some();
            db.env_set_across(&[id], env, &key, &value)?;
            if secret || plain {
                db.env_set_secret(id, &key, secret)?;
            }
            let flag = db
                .env_get(id, env, &key)?
                .map(|v| v.secret)
                .unwrap_or(false);
            if json {
                print_json(&serde_json::json!({
                    "project": slug,
                    "app": app,
                    "env": env.as_str(),
                    "key": key,
                    "action": if existed { "set" } else { "created" },
                    "secret": flag,
                }));
                return Ok(());
            }
            println!(
                "{slug}/{app} {env} {key}: {}{}",
                if existed { "set" } else { "created" },
                if flag { " (secret)" } else { "" }
            );
            Ok(())
        }
        EnvCmd::Mark {
            slug,
            key,
            secret,
            plain: _,
            json,
        } => {
            let (project, store) = env_project(&db, &slug, None)?;
            let pid = project.id.unwrap_or_default();
            let in_store = store && db.project_env_all(pid)?.iter().any(|v| v.key == key);
            let mut in_apps = false;
            for a in project.apps.iter().filter_map(|a| a.id) {
                for e in crate::model::EnvName::ALL {
                    in_apps |= db.env_get(a, e, &key)?.is_some();
                }
            }
            let known = store && crate::projenv::known_secrets(&db, pid, None)?.contains(&key);
            if !in_store && !in_apps && !known {
                anyhow::bail!("`{slug}` has no key `{key}`: issei env show {slug}");
            }
            let values = if store {
                crate::storeenv::mark(&db, &project, &key, secret)?
            } else {
                let mut n = 0;
                for a in project.apps.iter().filter_map(|a| a.id) {
                    n += db.env_set_secret(a, &key, secret)?;
                }
                n
            };
            if json {
                print_json(&serde_json::json!({
                    "project": slug,
                    "key": key,
                    "secret": secret,
                    "values": values,
                }));
                return Ok(());
            }
            println!(
                "{slug} {key}: {}",
                if secret {
                    "a secret in every env (masked; an env with no value needs one before it launches)"
                } else {
                    "plain in every env (shown; never a missing secret)"
                }
            );
            Ok(())
        }
        EnvCmd::Relax {
            slug,
            all: _,
            dry_run,
            json,
        } => {
            let projects = match &slug {
                Some(s) => vec![env_project(&db, s, None)?.0],
                None => db
                    .list_projects()?
                    .into_iter()
                    .filter(|p| crate::storeenv::from_store(&db, p))
                    .collect(),
            };
            let mut out = Vec::new();
            for p in &projects {
                let keys = if dry_run {
                    crate::storeenv::old_rule(&db, p)?
                } else {
                    crate::storeenv::relax(&db, p, None)?
                };
                let applied = !dry_run && !keys.is_empty();
                if !json {
                    println!("{}", relax_line(&p.slug, &keys, applied));
                }
                out.push(serde_json::json!({
                    "project": p.slug,
                    "keys": keys,
                    "applied": applied,
                }));
            }
            if json {
                print_json(&serde_json::Value::Array(out));
            }
            Ok(())
        }
        EnvCmd::Diff {
            slug,
            app,
            env,
            mode,
            all,
            json,
        } => {
            use crate::launch::{plan, shellenv};
            let cfg = Config::load(&db)?;
            let apps: Vec<String> = app.into_iter().collect();
            let projects = launch_selection(&db, std::slice::from_ref(&slug), None, &apps)?;
            let selection: Vec<(&crate::model::Project, &[String])> = projects
                .iter()
                .map(|(p, ids)| (p, ids.as_slice()))
                .collect();
            let refs: Vec<&crate::model::Project> = projects.iter().map(|(p, _)| p).collect();
            let env_name = match env.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(e) => checked_env_name(&db, &cfg, &refs, e)?,
                None => "local".to_string(),
            };
            let (env, db_env) = crate::projenv::env_choice(&db, &cfg, &refs, &env_name);
            let base = shellenv::base(cfg.shell_env, shellenv::WAIT);
            let opts = plan::Opts {
                db_env,
                base: base.clone(),
                ..plan::Opts::default()
            };
            // Ports are not probed: nothing starts.
            let plan = plan::build_many_opts(
                &db,
                &cfg,
                &selection,
                env,
                mode.unwrap_or(crate::model::Mode::Run),
                &opts,
                &|_| true,
            )?;
            let ours: std::collections::BTreeMap<String, String> = std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect();
            let rows: Vec<cli_out::EnvDiffRow> = plan
                .apps
                .iter()
                .flat_map(|a| cli_out::env_diff(a, &ours, all))
                .collect();
            if json {
                print_json(&serde_json::to_value(&rows)?);
                return Ok(());
            }
            if let Some(n) = &base.note {
                eprintln!("issei: {n}");
            }
            for a in &plan.apps {
                println!(
                    "{}  (env {}{})",
                    a.app_id,
                    a.env_source.clone().unwrap_or_else(|| plan.env.to_string()),
                    a.venv
                        .as_ref()
                        .map(|v| format!("; {}", v.line()))
                        .unwrap_or_default()
                );
                let mine: Vec<&cli_out::EnvDiffRow> =
                    rows.iter().filter(|r| r.app == a.app_id).collect();
                if mine.is_empty() {
                    println!("  no difference from this shell");
                }
                for r in mine {
                    println!("{}", cli_out::env_diff_line(r));
                }
            }
            Ok(())
        }
        EnvCmd::Unset {
            slug,
            app,
            env,
            keys,
            json,
        } => {
            let (project, store) = env_project(&db, &slug, Some(&env))?;
            if store {
                if !project.apps.iter().any(|a| a.app_id == app) {
                    anyhow::bail!("no app `{app}` in `{slug}`");
                }
                let cfg = Config::load(&db)?;
                let env = store_env_name(&db, &cfg, &project, &env);
                return match crate::storeenv::unset(&db, &cfg, &project, &env, &keys)? {
                    Ok(env) => {
                        db.rebuild_master()?;
                        if json {
                            print_json(&serde_json::json!({
                                "project": slug,
                                "app": app,
                                "env": env,
                                "removed": keys,
                            }));
                            return Ok(());
                        }
                        println!("{slug}/{app} {env}: removed {}", keys.join(" "));
                        Ok(())
                    }
                    Err(missing) => anyhow::bail!(
                        "{slug} {env} has no {}; nothing removed",
                        missing.join(", ")
                    ),
                };
            }
            let env = classic_env(&env);
            let id = app_row(&db, &slug, &app)?;
            match db.env_remove_many(id, env, &keys)? {
                Ok(()) => {
                    if json {
                        print_json(&serde_json::json!({
                            "project": slug,
                            "app": app,
                            "env": env.as_str(),
                            "removed": keys,
                        }));
                        return Ok(());
                    }
                    println!("{slug}/{app} {env}: removed {}", keys.join(" "));
                    Ok(())
                }
                Err(missing) => anyhow::bail!(
                    "{slug}/{app} {env} has no {}; nothing removed",
                    missing.join(", ")
                ),
            }
        }
    }
}

/// `issei keys`: the key tables as text, JSON or TSV (exit 1 when a
/// query matches nothing).
fn keys_cmd(query: &str, json: bool, tsv: bool) -> anyhow::Result<()> {
    let help = crate::tui::keys::help().filter(query);
    if json {
        println!("{}", help.to_json("issei"));
    } else if tsv {
        print!("{}", help.to_tsv());
    } else if !help.is_empty() {
        print!("{}", help.render(100));
    }
    if help.is_empty() {
        eprintln!("issei: no key matches `{query}`");
        std::process::exit(1);
    }
    Ok(())
}

fn lint(json: bool) -> anyhow::Result<()> {
    use crate::lint::Severity;
    let db = Db::open_default()?;
    let projects = db.list_projects()?;
    let findings = crate::lint::lint(&db, &projects)?;
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    if json {
        print_json(&serde_json::json!({
            "findings": findings.iter().map(cli_out::finding_json).collect::<Vec<_>>(),
            "errors": errors,
        }));
        if errors > 0 {
            std::process::exit(1);
        }
        return Ok(());
    }
    for f in &findings {
        println!(
            "{:<5} {:<18} {}/{} {:<5} {:<24} {}",
            match f.severity {
                Severity::Error => "error",
                Severity::Warn => "warn",
            },
            f.kind.label(),
            f.project,
            f.app_id,
            f.env.map(|e| e.as_str()).unwrap_or("-"),
            f.key.clone().unwrap_or_default(),
            f.detail
        );
    }
    println!("{} finding(s), {errors} error(s)", findings.len());
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn doctor(apply: bool, json: bool) -> anyhow::Result<()> {
    use std::io::IsTerminal;

    use crate::work::doctor::{self, Verdict};
    let db = Db::open_default()?;
    let mut cfg = Config::load(&db)?;
    let rt = tokio::runtime::Runtime::new()?;
    let report = rt.block_on(doctor::report(&cfg.work));
    let verdict = doctor::verdict(&report);
    let mut applied = false;
    if apply && let Verdict::Set(to, _) = &verdict {
        cfg.work.agent = to.clone();
        cfg.save(&db)?;
        applied = true;
    }
    // This issei opened the store and did its work: the post-check of
    // an upgrade, and the plaintext kept for a rollback can go. Only
    // when asked (`--apply`, what install.sh runs) or by a person at a
    // terminal: a program's `doctor --json` is a status query (Pluck's
    // recovery status, in the background) and deletes nothing, it
    // reports `store.rollback` instead.
    let cleared = if apply || (!json && std::io::stdout().is_terminal()) {
        crate::db::upgrade::clear_rollback(db.root())?
    } else {
        None
    };
    if json {
        let mut v = cli_out::doctor_json(&report, &verdict, applied);
        v["store"] = cli_out::store_json(db.root());
        v["store"]["rollback_deleted"] = serde_json::json!(cleared);
        print_json(&v);
        return Ok(());
    }
    for l in doctor::lines(&report, &verdict, applied) {
        println!("{l}");
    }
    println!("{}", cli_out::store_line(db.root()));
    if let Some(p) = cleared {
        println!(
            "store: the plaintext copy from before the migration ({}) is deleted",
            p.display()
        );
    }
    Ok(())
}

fn kludge(apply: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let mut cfg = Config::load(&db)?;
    let source = crate::work::kludge_cli::Source::from(&cfg.work);
    let Some(agents) = crate::work::kludge::agents_via(&cfg.work)? else {
        println!("no kludge here (no `kludge` on PATH, no store)");
        return Ok(());
    };
    println!("kludge: {}", source.describe());
    if agents.is_empty() {
        println!("no agents configured there");
    }
    for a in &agents {
        let what = if a.kind == "acp" {
            a.command.join(" ")
        } else {
            format!("{} {}", a.endpoint, a.model).trim().to_string()
        };
        println!("  {:<10} {:<7} {what}", a.name, a.kind);
    }
    let lines = crate::work::kludge::apply(&mut cfg.work, &agents);
    if lines.is_empty() {
        println!("the settings match already");
    } else if apply {
        cfg.work.kludge_agents_imported = true;
        cfg.save(&db)?;
        for l in &lines {
            println!("set {l}");
        }
    } else {
        for l in &lines {
            println!("would set {l}");
        }
        println!("(--apply writes them)");
    }
    Ok(())
}

#[derive(Subcommand, Debug)]
pub enum AppCmd {
    /// Change an app's settings (its role, env policy, venv, run and
    /// debug commands); prints the app's role, its env policy (the stored
    /// one and the one a launch would use), its venv setting and its
    /// commands.
    Set {
        slug: String,
        app: String,
        /// `service` (it keeps running; up once its port listens) or
        /// `task` (it runs to its end; a run profile waits for that
        /// before the next app).
        #[arg(long, value_name = "service|task")]
        role: Option<String>,
        /// `replace`, `issei-wins`, `project-wins`, or `inherit` to
        /// use the *env policy* setting again.
        #[arg(long, value_name = "POLICY")]
        env_policy: Option<String>,
        /// The Python venv the app's commands run in: a path (relative
        /// to the app's dir, or absolute), `off`, or `auto` to look for
        /// one again (`.venv`, `venv`, or a dir with bin/activate and
        /// pyvenv.cfg, from the command's dir up to the project root).
        #[arg(long, value_name = "PATH|off|auto")]
        venv: Option<String>,
        /// `on`: run the commands through the venv's bin/activate
        /// (`/bin/sh -c '. "$0/bin/activate" && exec "$@"'`) instead of
        /// setting VIRTUAL_ENV / PATH; `off`: only when the venv has no
        /// pyvenv.cfg (the default).
        #[arg(long, value_name = "on|off")]
        venv_activate: Option<String>,
        /// A debug launch of a Python app that loads a Rust extension
        /// (pyo3 / maturin): `auto` (the default) offers a native
        /// debugger (lldb) on its Python process when one is found in
        /// its venv or folders, `on` always, `off` never.
        #[arg(long, value_name = "auto|on|off")]
        native_debug: Option<String>,
        /// The run command, one shell-style line (`'python server.py
        /// --port {port}'`; quotes group, no shell runs it).
        #[arg(long, value_name = "CMD", allow_hyphen_values = true)]
        run: Option<String>,
        /// The debug command, the same way (`{debug_port}` is the port
        /// issei picks); `''` clears it, so a debug launch derives one
        /// from a Python run command.
        #[arg(long, value_name = "CMD", allow_hyphen_values = true)]
        debug: Option<String>,
        /// `{"project","app","env_policy","env_policy_effective","venv","venv_activate","run","debug","native_debug","native"}`
        /// (the role: `issei list --json`).
        #[arg(long)]
        json: bool,
    },
    /// One program is one app: fold each app made from a VS Code launch
    /// configuration that runs the same program as an app found in the
    /// project's folder into that app (it becomes the app's debug
    /// setup). A store from before 6.0.0 is folded once on its first
    /// open; this does it again, e.g. for a folder that was not there.
    /// The store is copied first (`issei.db.pre-<version>`).
    Fold {
        /// The project; every project with `--all`.
        slug: Option<String>,
        #[arg(long, conflicts_with = "slug")]
        all: bool,
        /// List what would be folded; change nothing.
        #[arg(long)]
        dry_run: bool,
        /// By hand, for a twin the rule does not see: the app that goes
        /// (its debug setup moves to `--into`).
        #[arg(long, requires = "into", requires = "slug")]
        from: Option<String>,
        /// By hand: the app that stays.
        #[arg(long, requires = "from")]
        into: Option<String>,
        /// `[{"project","from","into","config","takes_debug"}]` and
        /// `applied`.
        #[arg(long)]
        json: bool,
    },
}

fn app_cmd(cmd: AppCmd) -> anyhow::Result<()> {
    use crate::model::EnvPolicy;
    let db = Db::open_default()?;
    match cmd {
        AppCmd::Fold {
            slug,
            all,
            dry_run,
            from,
            into,
            json,
        } => {
            if slug.is_none() && !all {
                cli_out::usage("issei app fold <slug> | --all [--dry-run] [--json]");
            }
            let folds = match (&slug, &from, &into) {
                (Some(s), Some(f), Some(i)) => {
                    let p = db
                        .get_project(s)?
                        .ok_or_else(|| anyhow::anyhow!("no project `{s}`"))?;
                    vec![crate::fold::by_hand(&p, f, i)?]
                }
                _ => {
                    if let Some(s) = &slug
                        && db.get_project(s)?.is_none()
                    {
                        anyhow::bail!("no project `{s}`");
                    }
                    crate::fold::run(&db, slug.as_deref(), true)?
                }
            };
            let mut backup = None;
            if !dry_run && !folds.is_empty() {
                backup = db.keep_copy()?;
                for p in db.list_projects()? {
                    let mine: Vec<_> = folds
                        .iter()
                        .filter(|f| f.project == p.slug)
                        .cloned()
                        .collect();
                    crate::fold::apply(&db, &p, &mine)?;
                }
            }
            if json {
                cli_out::print_json(&serde_json::json!({
                    "applied": !dry_run && !folds.is_empty(),
                    "backup": backup,
                    "folds": folds,
                }));
            } else if folds.is_empty() {
                println!(
                    "{}: nothing to fold (no launch configuration stored as an app runs an app's program)",
                    slug.as_deref().unwrap_or("every project")
                );
            } else {
                for f in &folds {
                    println!("{}", f.line(dry_run));
                }
                if let Some(b) = backup {
                    println!("the store as it was is kept at {}", b.display());
                }
            }
            Ok(())
        }
        AppCmd::Set {
            slug,
            app,
            role,
            env_policy,
            venv,
            venv_activate,
            native_debug,
            run,
            debug,
            json,
        } => {
            use crate::model::{DebugKind, shell_join, shell_split};
            let run = run.map(|r| shell_split(&r));
            if run.as_ref().is_some_and(|r| r.is_empty()) {
                cli_out::usage("--run: an empty command (name the program and its arguments)");
            }
            let debug = debug.map(|d| shell_split(&d));
            let venv_activate = match venv_activate.as_deref().map(str::trim) {
                None => None,
                Some("on" | "true" | "yes" | "1") => Some(true),
                Some("off" | "false" | "no" | "0") => Some(false),
                Some(v) => cli_out::usage(&format!("--venv-activate {v}: on or off")),
            };
            let native_debug = match native_debug.as_deref().map(str::trim) {
                None => None,
                Some(v @ ("auto" | "on" | "off")) => Some(
                    v.parse::<crate::model::NativeDebug>()
                        .expect("one of the three"),
                ),
                Some(v) => cli_out::usage(&format!("--native-debug {v}: auto, on or off")),
            };
            let role = match role.as_deref().map(str::trim) {
                None => None,
                Some(r) => match r.parse::<crate::model::AppRole>() {
                    Ok(r) => Some(r),
                    Err(_) => cli_out::usage(&format!("--role {r}: service or task")),
                },
            };
            let policy = match env_policy.as_deref().map(str::trim) {
                None => None,
                Some("inherit") | Some("") => Some(None),
                Some(p) => match p.parse::<EnvPolicy>() {
                    Ok(p) => Some(Some(p)),
                    Err(_) => cli_out::usage(&format!(
                        "--env-policy {p}: one of replace, issei-wins, project-wins, inherit"
                    )),
                },
            };
            let project = db
                .get_project(&slug)?
                .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
            let mut a = project
                .apps
                .into_iter()
                .find(|a| a.app_id == app)
                .ok_or_else(|| anyhow::anyhow!("no app `{app}` in `{slug}`"))?;
            let mut changed = false;
            if let Some(r) = role {
                a.role = r;
                changed = true;
            }
            if let Some(p) = policy {
                a.env_policy = p;
                changed = true;
            }
            if let Some(v) = &venv {
                a.venv = v.parse().unwrap_or_default();
                changed = true;
            }
            if let Some(on) = venv_activate {
                a.venv_activate = on;
                changed = true;
            }
            if let Some(n) = native_debug {
                a.native_debug = n;
                changed = true;
            }
            if let Some(r) = run {
                a.run = r;
                changed = true;
            }
            if let Some(d) = debug {
                // The adapter follows the command when none is set.
                if a.debug_kind == DebugKind::None {
                    a.debug_kind = crate::launch::debugcmd::infer_kind(&d);
                }
                a.debug = d;
                changed = true;
            }
            if changed {
                db.update_app(&a)?;
            }
            let cfg = Config::load(&db)?;
            let effective = a.env_policy.unwrap_or_else(|| cfg.env_policy_value());
            let native = crate::launch::native::of_app(&a, &project.root);
            if json {
                print_json(&serde_json::json!({
                    "project": slug,
                    "app": app,
                    "env_policy": a.env_policy.map(|p| p.to_string()),
                    "env_policy_effective": effective.to_string(),
                    "venv": a.venv.to_string(),
                    "venv_activate": a.venv_activate,
                    "run": a.run,
                    "debug": a.debug,
                    "native_debug": a.native_debug.as_str(),
                    "native": cli_out::native_json(native.as_ref()),
                }));
            } else {
                println!("{slug}/{app}: role {}", a.role);
                match a.env_policy {
                    Some(p) => println!("{slug}/{app}: env policy {p}"),
                    None => println!("{slug}/{app}: env policy {effective} (the setting)"),
                }
                println!(
                    "{slug}/{app}: venv {}{}",
                    a.venv,
                    if a.venv_activate {
                        ", via bin/activate"
                    } else {
                        ""
                    }
                );
                println!("{slug}/{app}: run {}", shell_join(&a.run));
                if a.debug.is_empty() {
                    println!(
                        "{slug}/{app}: debug (none; a debug launch derives one from a Python run command)"
                    );
                } else {
                    println!("{slug}/{app}: debug {}", shell_join(&a.debug));
                }
                for l in crate::launch::native::lines(
                    &format!("{slug}/{app}"),
                    a.native_debug,
                    native.as_ref(),
                ) {
                    println!("{l}");
                }
            }
            Ok(())
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum StoreCmd {
    /// Write a copy of the store encrypted with a passphrase (asked
    /// twice on a terminal; one line on stdin otherwise; 12+ chars).
    /// The file is 0600; this Mac's key is never in it.
    Export {
        file: PathBuf,
        /// `{"file","tables","rows"}`.
        #[arg(long)]
        json: bool,
    },
    /// Take such a copy as this Mac's store, re-encrypted under this
    /// Mac's own key. Refuses a store with data unless `--replace`,
    /// which keeps the current one aside, still encrypted.
    Import {
        file: PathBuf,
        #[arg(long)]
        replace: bool,
        /// Project roots that start with OLD get NEW there (repeatable).
        #[arg(long, value_name = "OLD=NEW")]
        rewrite: Vec<crate::db::transfer::Rewrite>,
        /// `{"file","tables","rows","replaced","missing_roots":[{"project","root"}]}`.
        #[arg(long)]
        json: bool,
    },
    /// Seal the store key to the recovery recipient
    /// (`$DHISHUMB_RECOVERY_PUB`, else ~/.klugutils/recovery.pub);
    /// `--check` only reports.
    Seal {
        #[arg(long)]
        check: bool,
        /// `{"recovery":"sealed"|"stale"|"none","recipient","sealed_to","blob"}`.
        #[arg(long)]
        json: bool,
    },
    /// Put the store key back into this Mac's Keychain (Linux: the Secret
    /// Service) from the sealed
    /// copy, with the recovery secret (asked on a terminal; one line on
    /// stdin otherwise).
    Recover {
        /// `{"account","changed"}`.
        #[arg(long)]
        json: bool,
    },
    /// The dry run of the next open, for the installer: the store as it
    /// is, whether this build reads its key (read or made here, in the
    /// foreground), who has it open, and what the next open would do
    /// (encrypt, migrate the schema, keep a copy first). The plaintext
    /// migration is tried on a scratch copy and thrown away; nothing
    /// else changes. Exit 1 when something stands in the way.
    Check {
        /// `{"path","exists","encrypted","schema","schema_wanted","tables","rows","key_account","key_readable","key_error","holders":[{"pid","what"}],"dry_run","would_encrypt","would_migrate_schema","backup","rollback","ok","reason"}`.
        #[arg(long)]
        json: bool,
    },
    /// Let this build of issei read the store key: opens the store once
    /// with the Keychain allowed to ask. A rebuilt issei is a new binary
    /// to the Keychain and gets one dialog (answer "Always Allow");
    /// install.sh takes it for you, this does the same by hand. On Linux
    /// it reads the Secret Service in the foreground (an unlock prompt
    /// may come).
    Unlock,
    /// For the installer's `--migrate`: where the store is, where it was
    /// before klugutils (`~/.config/issei`) and where it moves
    /// (`~/.klugutils/data/issei`), each with its Keychain account.
    /// Reads no key and opens nothing. One `name: value` per line.
    #[command(hide = true)]
    Where {
        /// `{"root","account","issei_home","legacy","legacy_account","new","new_account","migrated"}`.
        #[arg(long)]
        json: bool,
    },
}

/// A passphrase or a secret, never from argv or env: one line from
/// stdin when stdin is not a terminal (a program driving issei), else
/// from `/dev/tty` with echo off, asked again when `confirm` says so.
fn secret_input(prompt: &str, confirm: Option<&str>) -> anyhow::Result<String> {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        return Ok(strip_one_newline(&line).to_string());
    }
    let ask = |prompt: &str| -> anyhow::Result<String> {
        use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
        let mut tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|e| anyhow::anyhow!("open /dev/tty: {e}"))?;
        let saved = tcgetattr(&tty)?;
        let mut quiet = saved.clone();
        quiet.local_flags.remove(LocalFlags::ECHO);
        tcsetattr(&tty, SetArg::TCSANOW, &quiet)?;
        write!(tty, "{prompt}: ")?;
        tty.flush()?;
        let mut line = String::new();
        let read = std::io::BufReader::new(&tty).read_line(&mut line);
        let _ = tcsetattr(&tty, SetArg::TCSANOW, &saved);
        let _ = writeln!(tty);
        read?;
        Ok(strip_one_newline(&line).to_string())
    };
    let first = ask(prompt)?;
    if let Some(again) = confirm
        && ask(again)? != first
    {
        cli_out::usage("the two passphrases differ");
    }
    Ok(first)
}

fn store_cmd(cmd: StoreCmd) -> anyhow::Result<()> {
    use crate::db::{recovery, transfer};
    let root = crate::db::store_root()?;
    match cmd {
        StoreCmd::Export { file, json } => {
            let pass = secret_input("passphrase for the export", Some("again"))?;
            if let Err(e) = transfer::check_passphrase(&pass) {
                cli_out::usage(&format!("store export: {e}"));
            }
            let db = Db::open(&root)?;
            let e = transfer::export(&db, &file, &pass)?;
            if json {
                print_json(
                    &serde_json::json!({"file": e.file, "tables": e.tables, "rows": e.rows}),
                );
            } else {
                println!(
                    "exported: {} ({} table(s), {} row(s))",
                    e.file.display(),
                    e.tables,
                    e.rows
                );
            }
            Ok(())
        }
        StoreCmd::Import {
            file,
            replace,
            rewrite,
            json,
        } => {
            let pass = secret_input("passphrase of the export", None)?;
            let i = transfer::import(&root, &file, &pass, replace, &rewrite)?;
            if json {
                print_json(&serde_json::json!({
                    "file": i.file, "tables": i.tables, "rows": i.rows,
                    "replaced": i.replaced,
                    "missing_roots": i.missing_roots.iter().map(|(p, r)| serde_json::json!({"project": p, "root": r})).collect::<Vec<_>>(),
                }));
            } else {
                println!(
                    "imported: {} ({} table(s), {} row(s))",
                    i.file.display(),
                    i.tables,
                    i.rows
                );
                if let Some(a) = &i.replaced {
                    println!("replaced: the store that was here is at {}", a.display());
                }
                if !i.missing_roots.is_empty() {
                    println!("projects whose directory is missing on this Mac:");
                    for (slug, r) in &i.missing_roots {
                        println!("  {slug:<16} {}", r.display());
                    }
                    println!("(clone them there, or import again with --rewrite OLD=NEW)");
                }
            }
            Ok(())
        }
        StoreCmd::Seal { check, json } => {
            if !check {
                if recovery::recipient().is_none() {
                    anyhow::bail!(
                        "store seal: no recovery key (put its public half in {})",
                        recovery::recipient_path_shown()
                    );
                }
                let k = crate::db::key::load(&root)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "store seal: {} has no key for the store",
                        crate::db::key::HERE
                    )
                })?;
                recovery::seal(&root, &k)?;
            }
            let st = recovery::status(&root);
            if json {
                print_json(&cli_out::recovery_json(&st));
            } else {
                println!("{}", st.line());
            }
            Ok(())
        }
        StoreCmd::Check { json } => {
            let c = crate::db::upgrade::check(&root)?;
            if json {
                print_json(&serde_json::to_value(&c)?);
            } else {
                for l in c.lines() {
                    println!("{l}");
                }
            }
            if !c.ok {
                std::process::exit(1);
            }
            Ok(())
        }
        StoreCmd::Where { json } => {
            let v = cli_out::store_where(&root);
            if json {
                print_json(&v);
            } else {
                for (k, val) in v.as_object().into_iter().flatten() {
                    let shown = match val {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Bool(b) => if *b { "yes" } else { "no" }.to_string(),
                        _ => String::new(),
                    };
                    println!("{k}: {shown}");
                }
            }
            Ok(())
        }
        StoreCmd::Unlock => {
            // No `--json` here, so the Keychain may ask; a refusal is the
            // `key::Refused` line, exit 1. On Linux the one command that
            // may ask a locked keyring (its unlock dialog), and only for a
            // person at a terminal.
            {
                use std::io::IsTerminal;
                crate::db::key::allow_unlock_prompt(
                    std::io::stdin().is_terminal() || std::io::stderr().is_terminal(),
                );
            }
            let db = Db::open(&root)?;
            println!(
                "unlocked: this build of issei reads the store key (account {})",
                crate::db::key::account_for(db.root())
            );
            Ok(())
        }
        StoreCmd::Recover { json } => {
            let secret = secret_input("recovery secret (AGE-SECRET-KEY-1...)", None)?;
            if !secret.trim().starts_with("AGE-SECRET-KEY-1") {
                cli_out::usage("store recover: not an age secret key (AGE-SECRET-KEY-1...)");
            }
            let r = recovery::recover(&root, &secret)?;
            if json {
                print_json(&serde_json::json!({"account": r.account, "changed": r.changed}));
            } else if r.changed {
                println!(
                    "recovered: the store key is in {} (account {})",
                    crate::db::key::HERE,
                    r.account
                );
            } else {
                println!(
                    "recovered: nothing to do, {} key already opens the store",
                    crate::db::key::HERE
                );
            }
            Ok(())
        }
    }
}

fn restore(dry_run: bool, json: bool, only: &[i64]) -> anyhow::Result<()> {
    use crate::launch::envwrite;
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let only = (!only.is_empty()).then_some(only);
    let r = if dry_run {
        envwrite::restore_dry_run(&db, only)?
    } else {
        envwrite::restore_runs(
            &db,
            std::time::Duration::from_secs(cfg.timeouts.term_grace_secs.max(1)),
            only,
        )?
    };
    if json {
        print_json(&cli_out::restore_json(&r, dry_run));
    } else if r.runs.is_empty() {
        println!("nothing to restore");
    } else {
        for e in &r.errors {
            eprintln!("{e}");
        }
        if dry_run {
            for p in &r.runs {
                println!("{}", cli_out::run_plan_text(p));
            }
            println!("{}", r.dry_line());
        } else {
            println!("{}", r.line());
        }
    }
    // A file that could not be put back is a failure (its run stays
    // open), whatever else went right.
    if !r.errors.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

/// The projects and app ids a launch names: a profile's apps (grouped
/// by project, in its order), then the slugs given (every enabled app,
/// or `--apps` within one project).
fn launch_selection(
    db: &Db,
    slugs: &[String],
    profile: Option<&crate::model::Profile>,
    apps: &[String],
) -> anyhow::Result<Vec<(crate::model::Project, Vec<String>)>> {
    if slugs.len() > 1 && !apps.is_empty() {
        anyhow::bail!("--apps picks within one project; name one slug");
    }
    let mut out: Vec<(crate::model::Project, Vec<String>)> = Vec::new();
    if let Some(p) = profile {
        for (slug, app) in &p.apps {
            let i = match out.iter().position(|(pr, _)| &pr.slug == slug) {
                Some(i) => i,
                None => {
                    let pr = db.get_project(slug)?.ok_or_else(|| {
                        anyhow::anyhow!("profile {}: no project `{slug}`", p.name)
                    })?;
                    out.push((pr, Vec::new()));
                    out.len() - 1
                }
            };
            if !out[i].0.apps.iter().any(|a| &a.app_id == app) {
                anyhow::bail!("profile {}: {slug} has no app `{app}`", p.name);
            }
            out[i].1.push(app.clone());
        }
    }
    for slug in slugs {
        if out.iter().any(|(pr, _)| &pr.slug == slug) {
            continue;
        }
        let pr = db
            .get_project(slug)?
            .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
        out.push((pr, apps.to_vec()));
    }
    if out.is_empty() {
        anyhow::bail!("name project slugs or --profile <name>");
    }
    Ok(out)
}

/// `issei launch`'s flags.
struct LaunchArgs {
    slugs: Vec<String>,
    profile: Option<String>,
    env: Option<String>,
    mode: Option<crate::model::Mode>,
    apps: Vec<String>,
    force: bool,
    env_policy: Option<crate::model::EnvPolicy>,
    debug_apps: Vec<String>,
    debug_wait: bool,
    db_env: Option<String>,
    json: bool,
    events: Option<PathBuf>,
}

/// Where a headless launch's lines go: stdout (text, or JSON with
/// `--json`) and, with `--events`, the JSON lines to a 0600 file too.
struct Sink {
    json: bool,
    tty: bool,
    file: Option<(PathBuf, std::fs::File)>,
    /// Each app's last own output lines (`launch::state::TAIL_LINES`),
    /// for the `tail` of its `fail` event.
    tails: std::collections::HashMap<String, std::collections::VecDeque<String>>,
    /// Each app's secret values, masked in that tail.
    secrets: std::collections::HashMap<String, Vec<String>>,
    /// A `down` is written: the launch's end is in the events.
    ended: bool,
}

impl Sink {
    /// Open the events file: created or truncated, 0600 from its
    /// creation (and set so when it was there, before a line is in it).
    fn open_events(path: &std::path::Path) -> anyhow::Result<std::fs::File> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| anyhow::anyhow!("--events {}: {e}", path.display()))?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| anyhow::anyhow!("--events {}: {e}", path.display()))?;
        Ok(f)
    }

    /// One line: `text` on stdout unless `--json`, `value` on stdout
    /// with `--json` and in the events file. Only stdout's error comes
    /// back (its reader went away); the file's is said once on stderr
    /// and the file is dropped, the run goes on.
    fn line(&mut self, value: &serde_json::Value, text: &str) -> std::io::Result<()> {
        use std::io::Write;
        self.file_line(value);
        let mut out = std::io::stdout().lock();
        if self.json {
            writeln!(out, "{value}")
        } else {
            writeln!(out, "{text}")
        }
    }

    /// `value` in the events file, if there is one.
    fn file_line(&mut self, value: &serde_json::Value) {
        use std::io::Write;
        if value["type"] == "down" {
            self.ended = true;
        }
        if let Some((path, f)) = &mut self.file
            && let Err(e) = writeln!(f, "{value}")
        {
            eprintln!(
                "issei: --events {}: {e}; no more events are written there",
                path.display()
            );
            self.file = None;
        }
    }

    /// A line for the events file only: stdout (text or `--json`) is
    /// as it always was for a launch that ends before it starts, and a
    /// terminal already has the sentence (`issei: …` on stderr).
    fn record(&mut self, ev: &crate::launch::RunEvent) {
        self.file_line(&cli_out::run_event_json(ev));
    }

    /// A launch that ends before (or without) its supervisor's
    /// teardown: the existing `fail` with the terminal's sentence, `app`
    /// the profile or the slugs (`launch_label`), then `down` (nothing
    /// was started, nothing restored) so a reader sees an end. Once
    /// only: after a `down` nothing more is written.
    fn refused(&mut self, app: &str, reason: &str) {
        use crate::launch::RunEvent;
        if self.ended {
            return;
        }
        self.record(&RunEvent::Failed {
            app_id: app.to_string(),
            reason: reason.to_string(),
        });
        self.down();
    }

    /// The `down` of a launch nothing was started for.
    fn down(&mut self) {
        if !self.ended {
            self.record(&crate::launch::RunEvent::Stopped {
                restored: 0,
                errors: Vec::new(),
            });
        }
    }

    /// A usage error once the events may be open: its `fail` and
    /// `down`, then the usage exit (2).
    fn refuse_usage(&mut self, app: &str, msg: &str) -> ! {
        self.refused(app, msg);
        cli_out::usage(msg)
    }

    fn event(&mut self, ev: &crate::launch::RunEvent) -> std::io::Result<()> {
        use crate::launch::{RunEvent, state};
        let text = if self.json {
            String::new()
        } else {
            cli_out::run_event_text(ev, self.tty)
        };
        let mut value = cli_out::run_event_json(ev);
        match ev {
            RunEvent::Output { app_id, line, .. } => {
                let t = self.tails.entry(app_id.clone()).or_default();
                t.push_back(line.clone());
                while t.len() > state::TAIL_LINES {
                    t.pop_front();
                }
            }
            // An app's `fail` carries its own last lines (the traceback,
            // the compiler's error), secrets masked: one added field,
            // `tail`, only when the app printed something (a pre-flight
            // refusal or a silent exit keeps the event exactly as it
            // was); `app` and `reason` as they were.
            RunEvent::Failed { app_id, .. }
                if !app_id.is_empty() && self.tails.get(app_id).is_some_and(|t| !t.is_empty()) =>
            {
                let none = Vec::new();
                let secrets = self.secrets.get(app_id).unwrap_or(&none);
                let tail: Vec<String> = self
                    .tails
                    .get(app_id)
                    .into_iter()
                    .flatten()
                    .map(|l| state::mask_secrets(l, secrets))
                    .collect();
                value["tail"] = serde_json::json!(tail);
            }
            _ => {}
        }
        self.line(&value, &text)
    }

    fn stopping(&mut self, sig: &str) {
        let _ = self.line(
            &serde_json::json!({"type": "stopping", "signal": sig}),
            &format!("issei: {sig}: stopping…"),
        );
    }
}

/// What a launch-level `fail` names as its `app` (Pluck shows `fail
/// <app>: <reason>`): the profile, else the slugs given.
fn launch_label(profile: Option<&str>, slugs: &[String]) -> String {
    match profile {
        Some(p) => p.to_string(),
        None if !slugs.is_empty() => slugs.join(","),
        None => "launch".into(),
    }
}

/// `issei launch`. With `--events` the file is opened first, so every
/// way the launch declines or fails from then on is in it: at least one
/// `fail` with the sentence the terminal shows (one per app when the
/// refusal is an app's), then `down` as the last line. Only a refusal
/// before the file exists (it cannot be created; a usage error, which
/// still writes there when it can) is not in it. Exit codes as before.
fn launch(args: LaunchArgs) -> anyhow::Result<()> {
    use std::io::IsTerminal;

    use crate::model::Mode;
    let label = launch_label(args.profile.as_deref(), &args.slugs);
    let mut sink = Sink {
        json: args.json,
        tty: std::io::stdout().is_terminal(),
        file: None,
        tails: Default::default(),
        secrets: Default::default(),
        ended: false,
    };
    let early_usage = (args.debug_apps.iter().any(|s| !s.trim().is_empty())
        && matches!(args.mode, Some(Mode::Debug | Mode::Test)))
    .then_some(
        "--debug-apps picks the debugged apps of a run; not with --mode debug (every app) or --mode test",
    );
    if let Some(p) = &args.events {
        match Sink::open_events(p) {
            Ok(f) => sink.file = Some((p.clone(), f)),
            // The usage error is the one said (exit 2), file or not.
            Err(_) if early_usage.is_some() => {}
            Err(e) => return Err(e),
        }
    }
    if let Some(msg) = early_usage {
        sink.refuse_usage(&label, msg);
    }
    let out = launch_run(args, &mut sink, &label);
    if let Err(e) = &out {
        sink.refused(&label, &format!("{e:#}"));
    }
    out
}

fn launch_run(args: LaunchArgs, sink: &mut Sink, label: &str) -> anyhow::Result<()> {
    use crate::launch::{RunEvent, plan, ports, preflight};
    use crate::model::Mode;
    let LaunchArgs {
        slugs,
        profile,
        env,
        mode,
        apps,
        force,
        env_policy,
        debug_apps,
        debug_wait,
        db_env,
        json: _,
        events: _,
    } = args;
    let debug_apps: Vec<String> = debug_apps
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let profile = match profile.as_deref() {
        Some(name) => Some(
            db.get_profile(name)?
                .ok_or_else(|| anyhow::anyhow!("no profile `{name}` (issei profile list)"))?,
        ),
        None => None,
    };
    // With `--debug-apps` the rest run; else the flag, the profile's, run.
    let mode = if debug_apps.is_empty() {
        mode.or(profile.as_ref().map(|p| p.mode))
            .unwrap_or(Mode::Run)
    } else {
        Mode::Run
    };
    let projects = launch_selection(&db, &slugs, profile.as_ref(), &apps)?;
    let selection: Vec<(&crate::model::Project, &[String])> = projects
        .iter()
        .map(|(p, ids)| (p, ids.as_slice()))
        .collect();
    // The env by its real name (6.0.0): `--env`, else the profile's,
    // else local; a gitops project's `xq1` is its store env (as
    // `--db-env xq1`), the four envs' names keep their meaning.
    let refs: Vec<&crate::model::Project> = projects.iter().map(|(p, _)| p).collect();
    let env_name = match env.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => match checked_env_name(&db, &cfg, &refs, e) {
            Ok(n) => n,
            Err(why) => sink.refuse_usage(label, &format!("--env: {why:#}")),
        },
        None => profile
            .as_ref()
            .map(|p| p.env_name())
            .unwrap_or_else(|| "local".to_string()),
    };
    let (env, env_db) = crate::projenv::env_choice(&db, &cfg, &refs, &env_name);
    let db_env = db_env.or(env_db);
    let opts = plan::Opts {
        policy: env_policy,
        debug_apps: debug_apps.clone(),
        debug_wait,
        // A run profile starts in its order, each app once the one
        // before it is up.
        order: profile.as_ref().map(|p| p.apps.clone()),
        db_env: db_env.filter(|s| !s.trim().is_empty()),
        // The login shell's environment under the apps' own values;
        // waited for (5 s at most), else issei's own and one line.
        base: crate::launch::shellenv::base(cfg.shell_env, crate::launch::shellenv::WAIT),
    };
    let plan = plan::build_many_opts(&db, &cfg, &selection, env, mode, &opts, &ports::is_free)?;
    let unknown: Vec<&String> = debug_apps
        .iter()
        .filter(|id| !plan.apps.iter().any(|a| &a.app_id == *id))
        .collect();
    if !unknown.is_empty() {
        sink.refuse_usage(
            label,
            &format!(
                "--debug-apps: no app {} in this launch (its apps: {})",
                unknown
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                plan.apps
                    .iter()
                    .map(|a| a.app_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    sink.secrets = plan
        .apps
        .iter()
        .map(|a| (a.app_id.clone(), a.secret_values()))
        .collect();
    let findings = preflight::check(&plan, &ports::is_free);
    for f in &findings {
        let text = format!(
            "{:<5} {:<16} {}",
            f.level.as_str(),
            f.app_id.clone().unwrap_or_default(),
            f.text
        );
        let _ = sink.line(&cli_out::preflight_json(f), &text);
    }
    // A refused launch: each error (6.1.0: only what makes the launch
    // impossible or is Issei's own business; a warning never stops it,
    // and `--force` is kept only so older callers still parse) is the
    // existing `fail` event with the finding's own sentence, of its app
    // (the launch's for one that is no app's), then `down`; exit 1.
    let _ = force;
    if preflight::has_errors(&findings) {
        let errs: Vec<&preflight::Finding> = findings
            .iter()
            .filter(|f| f.level == preflight::Level::Error)
            .collect();
        for f in &errs {
            let _ = sink.event(&RunEvent::Failed {
                app_id: f.app_id.clone().unwrap_or_else(|| label.to_string()),
                reason: f.text.clone(),
            });
        }
        sink.down();
        // The last line a kept pane shows says why (6.0.0).
        let first = errs[0];
        let more = match errs.len() {
            1 => String::new(),
            n => format!(" (and {} more above)", n - 1),
        };
        match &first.app_id {
            Some(app) => anyhow::bail!("pre-flight failed: {app}: {}{more}", first.text),
            None => anyhow::bail!("pre-flight failed: {}{more}", first.text),
        }
    }
    let tty = sink.tty;
    let root = db.root().to_path_buf();
    drop(db);
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        use tokio::signal::unix::{SignalKind, signal};
        // A reader of stdout that falls behind (or stops reading)
        // holds up this loop: the events wait in a lane, where the
        // apps' lines are bounded and counted and no event is dropped.
        let (tx, mut rx) = crate::launch::lane::lane::<RunEvent>();
        let sup = crate::launch::spawn_supervisor(root, tx);
        // The age rule for what the process keeps (the login shell's
        // environment), on the watch's clock.
        let mut pace = crate::sweep::Pace::new(std::time::Instant::now());
        // SIGTERM (a parent that stops us, `kill`) tears down like Ctrl-C:
        // every child group is killed and every .env put back.
        let mut term = signal(SignalKind::terminate())?;
        let mut hup = signal(SignalKind::hangup())?;
        // The program that started us going away is a hang-up too: its
        // death re-parents us (ppid changes), or the pipe it read our
        // events from closes. Either way: tear down and restore.
        let parent = nix::unistd::getppid();
        let mut watch = tokio::time::interval(std::time::Duration::from_millis(500));
        watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        sup.launch(plan, cfg);
        let mut failed = false;
        // The first failure: said again as the very last line, after the
        // teardown's, so a pane kept open on the exit shows why (6.0.0).
        let mut why: Option<(String, String)> = None;
        let mut stopping = false;
        loop {
            tokio::select! {
                _ = watch.tick(), if !stopping => {
                    let now = std::time::Instant::now();
                    if pace.due(now) {
                        crate::sweep::process(now);
                    }
                    if nix::unistd::getppid() != parent {
                        sink.stopping("parent exited");
                        stopping = true;
                        sup.stop();
                    } else if !tty && stdout_closed() {
                        sink.stopping("stdout closed");
                        stopping = true;
                        sup.stop();
                    }
                }
                _ = tokio::signal::ctrl_c(), if !stopping => {
                    sink.stopping("SIGINT");
                    stopping = true;
                    sup.stop();
                }
                _ = term.recv(), if !stopping => {
                    sink.stopping("SIGTERM");
                    stopping = true;
                    sup.stop();
                }
                _ = hup.recv(), if !stopping => {
                    sink.stopping("SIGHUP");
                    stopping = true;
                    sup.stop();
                }
                ev = rx.recv() => {
                    let Some(ev) = ev else { break };
                    // Written, not printed: a reader that went away
                    // (EPIPE) must tear the run down, not panic past
                    // the restore.
                    if sink.event(&ev).is_err() && !stopping {
                        sink.stopping("stdout closed");
                        stopping = true;
                        sup.stop();
                    }
                    match &ev {
                        RunEvent::Failed { app_id, reason } => {
                            failed = true;
                            why.get_or_insert_with(|| (app_id.clone(), reason.clone()));
                        }
                        RunEvent::AllReady => {
                            if mode == Mode::Test {
                                sup.stop();
                                stopping = true;
                            }
                        }
                        RunEvent::Stopped { .. } => break,
                        _ => {}
                    }
                }
            }
        }
        let _ = sup.shutdown().await;
        // Every end of a run is the supervisor's `down`; should its
        // channel close first, the reader still sees an end.
        sink.refused(label, "the launch's supervisor stopped before its teardown");
        if failed {
            if let Some((app, reason)) = &why {
                eprintln!("issei: {app} failed, so the launch stopped: {reason}");
            }
            std::process::exit(1);
        }
        Ok(())
    })
}

/// Whether nobody reads our stdout any more: the pipe's other end is
/// closed, which `poll` reports as a hang-up (macOS) or an error
/// (Linux) when asked whether the pipe is writable; asked for nothing,
/// macOS says nothing. A terminal or a file never says so, and neither
/// does `/dev/null`: macOS's `poll` answers `POLLNVAL` for a character
/// device it cannot poll, so `POLLNVAL` alone counts only when fd 1 is
/// really gone (`fstat` fails).
fn stdout_closed() -> bool {
    use std::os::fd::AsFd;

    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let out = std::io::stdout();
    let mut fds = [PollFd::new(out.as_fd(), PollFlags::POLLOUT)];
    let revents = match poll(&mut fds, PollTimeout::ZERO) {
        Ok(n) if n > 0 => fds[0].revents(),
        _ => None,
    };
    closed_by(revents, || nix::sys::stat::fstat(out.as_fd()).is_ok())
}

/// What [`stdout_closed`] makes of `poll`'s answer: an error or a
/// hang-up is a closed reader; `POLLNVAL` is one only when `fd_ok` says
/// the descriptor is not there (asked only then).
pub(crate) fn closed_by(
    revents: Option<nix::poll::PollFlags>,
    fd_ok: impl FnOnce() -> bool,
) -> bool {
    use nix::poll::PollFlags;
    let Some(r) = revents else {
        return false;
    };
    if r.intersects(PollFlags::POLLERR | PollFlags::POLLHUP) {
        return true;
    }
    r.contains(PollFlags::POLLNVAL) && !fd_ok()
}

fn tui_main(layout: Option<crate::config::Layout>) -> anyhow::Result<()> {
    crate::tui::host::run_tui(layout)
}

/// `name` when it is one of the env names a launch of `projects` can
/// use ([`crate::projenv::launch_env_names`]); else the refusal naming
/// them.
fn checked_env_name(
    db: &Db,
    cfg: &Config,
    projects: &[&crate::model::Project],
    name: &str,
) -> anyhow::Result<String> {
    let name = name.trim();
    let names = crate::projenv::launch_env_names(db, cfg, projects);
    // The four envs' names keep their meaning for every project.
    if names.iter().any(|n| n == name) || name.parse::<crate::model::EnvName>().is_ok() {
        return Ok(name.to_string());
    }
    let whose = match projects {
        [p] => p.slug.clone(),
        _ => "these projects".to_string(),
    };
    anyhow::bail!(
        "no env `{name}` for {whose} (its envs: {})",
        names.join(", ")
    )
}

fn profile(cmd: ProfileCmd) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    match cmd {
        ProfileCmd::List { json } => {
            let all = db.list_profiles()?;
            if json {
                print_json(&serde_json::Value::Array(
                    all.iter().map(cli_out::profile_json).collect(),
                ));
                return Ok(());
            }
            if all.is_empty() {
                println!(
                    "no profiles (issei profile save <name> <slugs…>, or a in the run tab's profiles)"
                );
            }
            for p in all {
                let apps: Vec<String> = p.apps.iter().map(|(s, a)| format!("{s}/{a}")).collect();
                println!(
                    "{:<16} {:<6} {:<6} {}",
                    p.name,
                    p.env_name(),
                    p.mode,
                    apps.join(" ")
                );
            }
            Ok(())
        }
        ProfileCmd::Save {
            name,
            slugs,
            env,
            mode,
            apps,
        } => {
            let projects = launch_selection(&db, &slugs, None, &apps)?;
            let mut pairs = Vec::new();
            for (p, ids) in &projects {
                let ids: Vec<String> = if ids.is_empty() {
                    p.apps
                        .iter()
                        .filter(|a| a.enabled)
                        .map(|a| a.app_id.clone())
                        .collect()
                } else {
                    for id in ids {
                        if !p.apps.iter().any(|a| &a.app_id == id) {
                            anyhow::bail!("{} has no app `{id}`", p.slug);
                        }
                    }
                    ids.clone()
                };
                pairs.extend(ids.into_iter().map(|id| (p.slug.clone(), id)));
            }
            let cfg = Config::load(&db)?;
            let refs: Vec<&crate::model::Project> = projects.iter().map(|(p, _)| p).collect();
            let env = checked_env_name(&db, &cfg, &refs, &env)?;
            let mut profile = crate::model::Profile {
                id: None,
                name,
                env: crate::model::EnvName::Local,
                db_env: None,
                mode,
                apps: pairs,
                created_at: String::new(),
                default: false,
            };
            profile.set_env_name(&env);
            db.save_profile(&mut profile)?;
            println!(
                "{}: {} app(s), {} {}",
                profile.name,
                profile.apps.len(),
                profile.env_name(),
                profile.mode
            );
            Ok(())
        }
        ProfileCmd::Rm { name } => {
            if db.delete_profile(&name)? {
                println!("deleted {name}");
                Ok(())
            } else {
                anyhow::bail!("no profile `{name}`")
            }
        }
    }
}

fn story(cmd: StoryCmd) -> anyhow::Result<()> {
    use crate::{
        model::{Story, StoryRepo, StorySource},
        work::jira,
    };
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    match cmd {
        StoryCmd::Add {
            reference,
            from_file,
            repos,
        } => {
            let r = jira::parse_ref(&reference)
                .ok_or_else(|| anyhow::anyhow!("`{reference}` is not a Jira key or issue URL"))?;
            let mut s = Story::new(r.key.clone());
            let site = jira::site(&cfg.work, &r);
            if let Some(b) = &site {
                s.url = Some(format!("{b}/browse/{}", r.key));
            }
            if let Some(f) = &from_file {
                let text = std::fs::read_to_string(f)?;
                let (summary, description) = crate::tui::views::stories::parse_story_text(&text);
                s.summary = summary;
                s.description = description;
                s.source = StorySource::Manual;
            } else if let Ok(src) = crate::work::story_api::source(&cfg.work, &r) {
                let rt = tokio::runtime::Runtime::new()?;
                let f = rt.block_on(crate::work::story_api::fetch(
                    &cfg.work,
                    &src,
                    &r.key,
                    Some(db.root()),
                ))?;
                s.summary = f.summary;
                s.description = f.description;
                s.status = f.status;
                s.issue_type = f.issue_type;
                s.url = Some(f.url);
                s.source = StorySource::Jira;
                s.fetched_at = Some(crate::db::now());
            } else {
                anyhow::bail!(
                    "no Jira URL / token in settings: pass --from-file <text> (first line = summary)"
                );
            }
            for slug in &repos {
                let p = db
                    .get_project(slug)?
                    .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
                s.repos.push(StoryRepo {
                    project_id: p.id.unwrap_or_default(),
                    slug: p.slug,
                    root: p.root,
                    branch: None,
                });
            }
            db.insert_story(&mut s)?;
            println!(
                "{}: {} ({} repo(s))",
                s.key,
                if s.summary.is_empty() {
                    "(no summary)"
                } else {
                    &s.summary
                },
                s.repos.len()
            );
            Ok(())
        }
        StoryCmd::Find { query, all, json } => {
            use crate::work::find;
            let q = find::parse_query(&query).unwrap_or_else(|| {
                cli_out::usage(&format!(
                    "`{query}` is not a Jira key (PROJ-2134, any case), an issue URL, @<userid> or @me"
                ))
            });
            let rt = tokio::runtime::Runtime::new()?;
            let rows = match rt.block_on(find::find(&cfg.work, &q, all, Some(db.root()))) {
                Ok(rows) => rows,
                Err(e) => {
                    eprintln!("issei: {e}");
                    std::process::exit(e.code());
                }
            };
            let stored = |k: &str| db.get_story(k).ok().flatten().is_some();
            if json {
                print_json(&serde_json::Value::Array(
                    rows.iter()
                        .map(|f| cli_out::find_row_json(f, stored(&f.key)))
                        .collect(),
                ));
                return Ok(());
            }
            if rows.is_empty() {
                eprintln!("issei: no {}", if all { "issues" } else { "open issues" });
            }
            for f in &rows {
                println!(
                    "{:<12} {:<14} {:<50} {}{}",
                    f.key,
                    crate::tui::text::truncate(f.status.as_deref().unwrap_or("-"), 14),
                    crate::tui::text::truncate(&f.summary, 50),
                    f.assignee.as_deref().unwrap_or("-"),
                    if stored(&f.key) { "  (stored)" } else { "" }
                );
            }
            Ok(())
        }
        StoryCmd::List { json } => {
            let all = db.list_stories()?;
            if json {
                print_json(&serde_json::Value::Array(
                    all.iter()
                        .map(|s| cli_out::story_json(s, None, false))
                        .collect(),
                ));
                return Ok(());
            }
            for s in all {
                println!(
                    "{:<12} {:<9} {:<40} {}",
                    s.key,
                    s.state.as_str(),
                    crate::tui::text::truncate(&s.summary, 40),
                    s.repos
                        .iter()
                        .map(|r| match &r.branch {
                            Some(b) => format!("{}@{b}", r.slug),
                            None => r.slug.clone(),
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                );
            }
            Ok(())
        }
        StoryCmd::Plan { key, force } => {
            let s = db
                .get_story(&key)?
                .ok_or_else(|| anyhow::anyhow!("no story `{key}`"))?;
            let Some(first) = s.repos.first() else {
                anyhow::bail!("{key} has no repos (story add --repos, or p in the TUI)");
            };
            let (path, fresh, used) = if force || !crate::work::plan::exists(&first.root, &s.key) {
                let rt = tokio::runtime::Runtime::new()?;
                let (doc, used) = rt.block_on(crate::work::plan::document_rich(&cfg.work, &s));
                (
                    crate::work::plan::write(&first.root, &s.key, &doc)?,
                    true,
                    Some(used),
                )
            } else {
                (crate::work::plan::path(&first.root, &s.key), false, None)
            };
            println!(
                "{} ({}{})",
                path.display(),
                if fresh {
                    "written"
                } else {
                    "kept; --force rewrites it"
                },
                match used {
                    Some(crate::work::knowledge::Used::Vectors(e)) =>
                        format!("; related code by vectors: {e}"),
                    Some(crate::work::knowledge::Used::Terms(why)) =>
                        format!("; related code by terms: {why}"),
                    Some(crate::work::knowledge::Used::Kludge(b)) =>
                        format!("; related code from kludge ({b})"),
                    None => String::new(),
                }
            );
            Ok(())
        }
        StoryCmd::Show { key, json } => {
            let s = db
                .get_story(&key)?
                .ok_or_else(|| anyhow::anyhow!("no story `{key}`"))?;
            if json {
                let turns = db.list_turns(s.id.unwrap_or_default())?;
                print_json(&cli_out::story_json(&s, Some(turns.len()), true));
                return Ok(());
            }
            println!("{}: {}", s.key, s.summary);
            println!(
                "state: {}   source: {}",
                s.state.as_str(),
                s.source.as_str()
            );
            if let Some(u) = &s.url {
                println!("url: {u}");
            }
            if let (Some(st), Some(t)) = (&s.status, &s.issue_type) {
                println!("jira: {st} ({t})");
            }
            for r in &s.repos {
                println!(
                    "repo: {} {} {}",
                    r.slug,
                    r.root.display(),
                    r.branch.as_deref().unwrap_or("(no branch)")
                );
            }
            let turns = db.list_turns(s.id.unwrap_or_default())?;
            println!("transcript: {} line(s)", turns.len());
            if !s.description.is_empty() {
                println!("\n{}", s.description);
            }
            Ok(())
        }
        StoryCmd::Remove { key } => {
            if db.delete_story(&key)? {
                println!("removed {key}");
                Ok(())
            } else {
                anyhow::bail!("no story `{key}`")
            }
        }
    }
}

/// `issei token …`: the bearer token's state, the Jira token and the
/// client secret, a test of the work settings. Nothing here prints a
/// token or a secret except `--print`, which writes the bare token to
/// a pipe.
fn token_cmd(cmd: Option<TokenCmd>, refresh: bool, print: bool, json: bool) -> anyhow::Result<()> {
    use std::io::IsTerminal;

    use crate::{
        db::now_secs,
        work::{jira, oauth, story_api},
    };
    let db = Db::open_default()?;
    let mut cfg = Config::load(&db)?;
    let Some(cmd) = cmd else {
        let Some(tc) = story_api::token_config(&cfg.work)? else {
            anyhow::bail!("no token endpoint set (Settings › token: url)");
        };
        if print && std::io::stdout().is_terminal() {
            cli_out::usage(
                "token --print writes the token to a pipe only (issei token --print | …); at a terminal it is not shown",
            );
        }
        let rt = tokio::runtime::Runtime::new()?;
        let t = rt
            .block_on(oauth::obtain(
                &story_api::client()?,
                &tc,
                Some(db.root()),
                refresh,
            ))
            .map_err(anyhow::Error::msg)?;
        let now = now_secs();
        if json {
            print_json(&cli_out::token_json(&t, &tc.host(), now));
            return Ok(());
        }
        let line = cli_out::token_line(&t, now);
        if print {
            eprintln!("{line}");
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", t.access_token);
            let _ = out.flush();
        } else {
            println!("{line}");
        }
        return Ok(());
    };
    match cmd {
        TokenCmd::Set {
            jira,
            client_secret,
            value,
            json,
        } => {
            let (name, prompt) = if jira {
                ("jira token", "Jira token")
            } else {
                ("client secret", "client secret")
            };
            if value != "-" {
                cli_out::usage(&format!(
                    "the {name} comes on stdin, never argv: printf '%s' \"$VALUE\" | issei token set --{} -",
                    if jira { "jira" } else { "client-secret" }
                ));
            }
            let v = secret_input(prompt, None)?;
            if v.is_empty() {
                cli_out::usage(&format!(
                    "empty {name}; use `issei token clear` to forget one"
                ));
            }
            if jira {
                cfg.work.jira_token = v.clone();
            } else {
                // The old secret's bearer token may still be good, but a
                // rotated secret means it should not be trusted.
                if let Ok(tc) = oauth::TokenConfig::from_work(&cfg.work) {
                    oauth::forget(&tc, Some(db.root()));
                }
                cfg.work.token_client_secret = v.clone();
            }
            cfg.save(&db)?;
            let _ = client_secret;
            if json {
                print_json(&serde_json::json!({"setting": name, "chars": v.chars().count()}));
            } else {
                println!("{name}: set ({} chars)", v.chars().count());
            }
            Ok(())
        }
        TokenCmd::Clear {
            jira,
            client_secret,
            cached,
            json,
        } => {
            let all = !(jira || client_secret || cached);
            let mut jira_cleared = false;
            let mut secret_cleared = false;
            let mut dropped = 0;
            if jira || all {
                jira_cleared = !cfg.work.jira_token.is_empty();
                cfg.work.jira_token.clear();
            }
            if client_secret || all {
                secret_cleared = !cfg.work.token_client_secret.is_empty();
                cfg.work.token_client_secret.clear();
            }
            if jira || client_secret || all {
                cfg.save(&db)?;
            }
            if cached || all {
                dropped = db.token_forget_all()?;
            }
            if json {
                print_json(&serde_json::json!({
                    "jira_token_cleared": jira_cleared,
                    "client_secret_cleared": secret_cleared,
                    "cached_dropped": dropped,
                }));
                return Ok(());
            }
            let was = |cleared: bool| if cleared { "cleared" } else { "was not set" };
            if jira || all {
                println!("jira token: {}", was(jira_cleared));
            }
            if client_secret || all {
                println!("client secret: {}", was(secret_cleared));
            }
            if cached || all {
                println!("cached tokens: {dropped} dropped");
            }
            Ok(())
        }
        TokenCmd::Test { key, json } => {
            let r = match &key {
                Some(k) => jira::parse_ref(k)
                    .ok_or_else(|| anyhow::anyhow!("`{k}` is not a Jira key or issue URL"))?,
                None => jira::JiraRef {
                    base: None,
                    key: String::new(),
                },
            };
            let rt = tokio::runtime::Runtime::new()?;
            let report = rt.block_on(cli_out::token_test(&cfg.work, &r, Some(db.root())));
            if json {
                print_json(&report.json());
                if report.error.is_some() {
                    std::process::exit(1);
                }
                return Ok(());
            }
            for l in report.lines() {
                println!("{l}");
            }
            if let Some(e) = report.error {
                anyhow::bail!("{e}");
            }
            Ok(())
        }
    }
}

/// `issei settings get|set`: the Settings tab's fields by key.
fn settings_cmd(cmd: SettingsCmd) -> anyhow::Result<()> {
    use crate::tui::views::settings::{self as tab, FIELDS};
    let db = Db::open_default()?;
    let mut cfg = Config::load(&db)?;
    match cmd {
        SettingsCmd::Get { key: None, json } => {
            if json {
                print_json(&serde_json::Value::Array(
                    FIELDS
                        .iter()
                        .map(|f| cli_out::setting_json(f, &cfg))
                        .collect(),
                ));
                return Ok(());
            }
            for f in FIELDS {
                println!("{:<24} {}", tab::key_of(f.label), tab::shown(f, &cfg));
            }
            Ok(())
        }
        SettingsCmd::Get { key: Some(k), json } => {
            let f = setting_field(&k);
            if json {
                print_json(&cli_out::setting_json(f, &cfg));
            } else {
                println!("{}: {}", tab::key_of(f.label), tab::shown(f, &cfg));
            }
            Ok(())
        }
        SettingsCmd::Set { key, value, json } => {
            let f = setting_field(&key);
            let k = tab::key_of(f.label);
            let v = if value == "-" {
                secret_input(f.label, None)?
            } else if tab::is_secret(f) {
                cli_out::usage(&format!(
                    "`{k}` is a secret: it comes on stdin, never argv: printf '%s' \"$VALUE\" | issei settings set {k} -"
                ));
            } else {
                value
            };
            if let Err(e) = (f.set)(&mut cfg, &v) {
                anyhow::bail!("{k}: {e}");
            }
            cfg.save(&db)?;
            if json {
                let mut j = cli_out::setting_json(f, &cfg);
                j["set"] = serde_json::Value::Bool(true);
                print_json(&j);
                return Ok(());
            }
            if tab::is_secret(f) {
                let n = (f.get)(&cfg).chars().count();
                if n == 0 {
                    println!("{k}: cleared");
                } else {
                    println!("{k}: set ({n} chars)");
                }
            } else {
                println!("{k}: {}", tab::shown(f, &cfg));
            }
            Ok(())
        }
    }
}

/// The field `key` names, or the usage error that lists them (exit 2).
fn setting_field(key: &str) -> &'static crate::tui::views::settings::Field {
    use crate::tui::views::settings::{FIELDS, field, key_of};
    field(key).unwrap_or_else(|| {
        let keys: Vec<String> = FIELDS.iter().map(|f| key_of(f.label)).collect();
        cli_out::usage(&format!(
            "no setting `{key}`; the keys are: {}",
            keys.join(", ")
        ))
    })
}

#[cfg(test)]
mod tests {
    use nix::poll::PollFlags;

    use super::closed_by;

    #[test]
    fn pollnval_on_a_descriptor_that_is_there_is_not_a_closed_reader() {
        // `/dev/null` on macOS: POLLNVAL, but fstat works.
        assert!(!closed_by(Some(PollFlags::POLLNVAL), || true));
        // fd 1 really gone.
        assert!(closed_by(Some(PollFlags::POLLNVAL), || false));
        // A pipe whose reader went away: hang-up (macOS) or error (Linux),
        // whatever fstat says.
        assert!(closed_by(Some(PollFlags::POLLHUP), || true));
        assert!(closed_by(Some(PollFlags::POLLERR), || true));
        // Writable, or nothing to say.
        assert!(!closed_by(Some(PollFlags::POLLOUT), || false));
        assert!(!closed_by(None, || false));
    }

    #[test]
    fn dev_null_as_stdout_is_not_closed() {
        use std::os::fd::AsFd;

        use nix::poll::{PollFd, PollTimeout, poll};
        let null = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();
        let mut fds = [PollFd::new(null.as_fd(), PollFlags::POLLOUT)];
        let revents = match poll(&mut fds, PollTimeout::ZERO) {
            Ok(n) if n > 0 => fds[0].revents(),
            _ => None,
        };
        assert!(
            !closed_by(revents, || nix::sys::stat::fstat(null.as_fd()).is_ok()),
            "{revents:?}"
        );
    }
}
