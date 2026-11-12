//! issei (一斉, "all at once"): one place for every project's
//! local/dev/qa/prod env, and a launcher that brings a set of apps up
//! together or not at all.
//!
//! Layout:
//! - `envfile`: the `.env` text format (import/export only).
//! - `db`: the SQLite store (settings, projects, apps, env values, runs).
//! - `detect`: onboarding heuristics that turn a repo path into apps.
//! - `launch`: plan, pre-flight, orchestrator (all-or-nothing).
//! - `debug`: `.vscode/launch.json` attach configs and the editor hook.
//! - `tui`: the ratatui shell (vendored from sono-tui) and the views.
//! - `work`: stories → their repos and a plan → a coding agent (local model or ACP).

pub mod cli;
pub mod cli_out;
pub mod config;
pub mod db;
pub mod debug;
pub mod detect;
pub mod envfile;
pub mod envops;
pub mod fake;
pub mod launch;
pub mod lint;
pub mod logs;
pub mod model;
pub mod onboard;
pub mod tui;
pub mod work;
