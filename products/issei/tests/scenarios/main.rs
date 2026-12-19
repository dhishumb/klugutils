//! End-to-end scenarios: the debug-built `issei` in a pty or as a CLI
//! with a scratch home and a work-shaped fixture project, asserted on
//! what it draws, what it leaves on disk and which processes are left.
//! Each is named for the behaviour it protects; the ones for a bug the
//! user reported say which release fixed it. See `docs/TESTING.md`.
//!
//! `cargo test --test scenarios` runs them alone.

mod common;

mod env;
mod failures;
mod launch;
mod native;
mod output;
mod secrets;
mod tui;
