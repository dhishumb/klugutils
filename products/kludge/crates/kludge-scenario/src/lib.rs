//! End-to-end scenarios for Kludge: the real binary in a pty, what it
//! draws read through a terminal emulator, the tty's state read back.
//! See `docs/TESTING.md`.
//!
//! - [`term`] / [`keys`] - a program in a pty, keys as a terminal sends
//!   them: klugutils' `shared/klug-scenario`, re-exported (Issei and Ply
//!   drive their binaries with the same).
//! - [`scratch`] - one scenario's home: the shared scratch folder plus
//!   every Kludge / Issei path and socket in it, the test store key
//!   (never the Keychain), a config with no network, its own server
//!   stopped on drop (a panic too), and a check that no process is left.
//! - [`fakes`] - a scripted Issei and a debug adapter that answers every
//!   request.
//!
//! The scenarios themselves are kludge-core's `tests/scenarios/` (an
//! integration test, so Cargo builds the `kludge` binary first and hands
//! its path over as `CARGO_BIN_EXE_kludge`).

pub mod fakes;
pub mod scratch;

pub use klug_scenario::{keys, ms, secs, term};
pub use scratch::Scratch;
pub use term::{Shot, Term, TermOptions, TtyModes};
