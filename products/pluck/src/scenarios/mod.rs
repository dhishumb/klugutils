//! End-to-end scenarios for the panel (docs/TESTING.md): the real
//! `PluckApp` with its real sources, headless, driven through its own
//! key handling frame by frame and read back as the text it painted,
//! against the real debug-built `ply`/`plyd` and `issei` of this
//! repository, real `git` and `make` on temp folders, and recording
//! stand-ins for what would leave the machine or open a window (`gh`,
//! `kludge`, `open`). Each scenario runs in a child process of the test
//! binary with its own scratch folder as its whole environment
//! (`common.rs`). Each is named for the behaviour it protects; the ones
//! for something the user hit say which release fixed it.
//!
//! `cargo test scenarios::` runs them alone; `cargo test scenarios::make`
//! one file.

pub mod common;

mod basics;
mod folders;
mod keep;
mod make;
mod native;
mod tabs;
mod window;
