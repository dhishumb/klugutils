//! The ratatui shell. `app`, `event`, `overlay`, `text`, `theme` and
//! `widgets` are vendored from sono-tui (`~/source/rust/audio`, MIT) so
//! issei has no dependency on that workspace; keep local edits small
//! and marked.

pub mod app;
pub mod clipboard;
pub mod engine;
pub mod event;
pub mod host;
pub mod keys;
pub mod msg;
pub mod overlay;
pub mod text;
pub mod theme;
pub mod views;
pub mod widgets;
pub mod workspace;

pub use app::{App, KeyOutcome, RunOpts, SuspendJob, Ticker, View, run, run_headless};
pub use event::{EventBus, LogLine, TuiLogLayer, UiEvent, UiSender};
pub use theme::Theme;
