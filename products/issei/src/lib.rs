//! issei (一斉, "all at once"): one place for every project's
//! local/dev/qa/prod env, and a launcher that brings a set of apps up
//! together or not at all.
//!
//! Layout:
//! - `envfile`: the `.env` text format (import/export only).
//! - `db`: the SQLite store (settings, projects, apps, env values, runs).
//! - `detect`: onboarding heuristics that turn a repo path into apps.
//! - `gitops`: a project's gitops folder → env values per environment.
//! - `projenv`: onboarding (library, GitHub, gitops), secrets, `local`
//!   derived from dev, the master list, the env a launch takes from the
//!   store.
//! - `storeenv`: that env as the Env tab and `issei env` see and edit it
//!   (origins, placeholders, the edits).
//! - `launch`: plan, pre-flight, orchestrator (all-or-nothing).
//! - `runnables`: what the run tab lists as a project's
//!   apps (a folder app and the launch config that runs the same
//!   program as one row).
//! - `debug`: `.vscode/launch.json` attach configs and the editor hook.
//! - `tui`: the ratatui shell (vendored from sono-tui) and the views.
//! - `work`: stories → their repos and a plan → a coding agent (local model or ACP).
//! - `sweep`: the age rule: a copy kept for convenience and unused for a
//!   day is released (it comes back from where it came from).

pub mod cli;
pub mod cli_out;
pub mod config;
pub mod db;
pub mod debug;
pub mod detect;
pub mod envfile;
pub mod envops;
pub mod fake;
pub mod fold;
pub mod gitops;
pub mod launch;
pub mod lint;
pub mod logs;
pub mod model;
pub mod onboard;
pub mod projenv;
pub mod runnables;
pub mod storeenv;
pub mod sweep;
pub mod tui;
pub mod work;
