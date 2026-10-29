//! Engine-agnostic brain of ermine: everything qutebrowser does above the web engine.
//!
//! Nothing in this crate may touch a window, a web view, a file or a socket. It is driven by
//! plain values (key events, command strings, config) and produces events for the shell.

pub mod check;
pub mod command;
pub mod commands;
pub mod completion;
pub mod config;
pub mod defaults;
pub mod docs;
pub mod editor;
pub mod hints;
pub mod keyhint;
pub mod keyparser;
pub mod keys;
pub mod markdown;
pub mod modeman;
pub mod panes;
pub mod removed;
pub mod runner;
pub mod settings;
pub mod split;
pub mod urlmarks;
pub mod urlmatch;
