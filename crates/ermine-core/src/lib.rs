//! Engine-agnostic brain of ermine: everything qutebrowser does above the web engine.
//!
//! Nothing in this crate may touch a window, a web view, a file or a socket. It is driven by
//! plain values (key events, command strings, config) and produces events for the shell.

pub mod command;
pub mod commands;
pub mod defaults;
pub mod keyparser;
pub mod keys;
pub mod modeman;
pub mod runner;
pub mod split;
