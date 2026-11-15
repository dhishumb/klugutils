//! Pure widgets: no I/O, no channels, no clocks. Views own the state and
//! feed them data; the overlay views ([`Confirm`], [`Help`]) are the
//! only ones that implement [`crate::tui::View`] themselves.

pub mod confirm;
pub mod help;
pub mod kv_table;
pub mod line_edit;
pub mod list_detail;
pub mod log_tail;
pub mod picker;
pub mod prompt;
pub mod spinner;
pub mod status_bar;
pub mod text_area;

pub use confirm::{Confirm, ConfirmOutcome};
pub use help::Help;
pub use kv_table::KvTable;
pub use line_edit::LineEdit;
pub use list_detail::{ListDetail, ListDetailState};
pub use log_tail::{LogTail, LogTailState, LogView};
pub use picker::Picker;
pub use prompt::Prompt;
pub use spinner::Spinner;
pub use status_bar::StatusBar;
pub use text_area::TextArea;

use crossterm::event::{KeyEvent, KeyModifiers};

/// A key with no modifier other than Shift (which terminals add to `?`,
/// `G` and friends). Widgets bind plain keys only: Alt and Ctrl chords
/// belong to zellij / AeroSpace, and Ctrl-C to the shell.
pub(crate) fn plain(key: &KeyEvent) -> bool {
    key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
}
