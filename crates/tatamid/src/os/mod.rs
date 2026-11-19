//! The one place the daemon knows which OS it runs on. Each backend
//! exports the same names with the same shapes: `Backend` (the
//! `Platform`), `MainLoop`, and the few things around them that differ.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
