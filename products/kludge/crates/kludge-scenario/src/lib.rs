//! End-to-end scenarios for Kludge: the real binary in a pty, what it
//! draws read through a terminal emulator, the tty's state read back.
//! See `docs/TESTING.md`.
//!
//! - [`term`] - a program in a pty: keys in, resizes, the screen as a
//!   grid ([`Shot`]), waits on what it shows, the tty's echo / canonical
//!   flags. Nothing Kludge-specific: another terminal product can use it
//!   as it is.
//! - [`scratch`] - one scenario's home: every Kludge / Issei / klug path
//!   and socket in a temp dir, the test store key (never the Keychain),
//!   a config with no network, its own server stopped on drop (a panic
//!   too), and a check that no process is left.
//! - [`fakes`] - a scripted Issei and a debug adapter that answers every
//!   request.
//!
//! The scenarios themselves are kludge-core's `tests/scenarios/` (an
//! integration test, so Cargo builds the `kludge` binary first and hands
//! its path over as `CARGO_BIN_EXE_kludge`).

pub mod fakes;
pub mod keys;
pub mod scratch;
pub mod term;

pub use scratch::Scratch;
pub use term::{Shot, Term, TermOptions, TtyModes};

use std::time::Duration;

/// Seconds, for timeouts: `secs(10)`.
pub fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Milliseconds.
pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
