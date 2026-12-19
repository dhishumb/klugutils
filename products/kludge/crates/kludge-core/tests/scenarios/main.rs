//! End-to-end scenarios: the debug-built `kludge` in a pty with a scratch
//! home, asserted on what it draws and on the tty's state. Each is named
//! for the behaviour it protects; the ones for a bug the user hit say
//! which. See `docs/TESTING.md` (how to run, how to add one, the rule).
//!
//! `cargo test -p kludge-core --test scenarios` runs them alone.

mod common;

mod basics;
mod debug_layout;
mod explorer;
mod native;
mod native_real;
mod resize;
mod telemetry;
mod tty;
mod undo;
