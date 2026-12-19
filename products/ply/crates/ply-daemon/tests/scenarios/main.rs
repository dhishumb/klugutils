//! End-to-end scenarios: the debug-built `plyd` and `ply` in a scratch
//! folder, driven the way a launcher (Pluck) and a window drive them -
//! `ply run`, `ply ls --json`, `ply close-pane`, `ply daemon stop` from the
//! command line, a stand-in window over the socket. Each is named for
//! the behaviour it protects; the ones for a bug the user hit say which.
//! See `docs/TESTING.md` (how to run, how to add one, the rule).
//!
//! `cargo test -p ply-daemon --test scenarios` runs them alone.

mod common;
mod window;

mod daemon;
mod notices;
mod panes;
mod peek;
mod run;
mod size;
