//! Modal text editor used by the Files tab (and, in later phases, the
//! dedicated Editor tab and the Git tab's diff viewer). Wraps `edtui` with
//! vim-flavored ex-commands (`:w`, `:q`, `:open`), dirty tracking, syntect
//! highlighting, and an LSP bridge for diagnostics.

mod buffer;
pub mod decorations;
pub mod folds;
pub mod json;
pub mod json_view;
pub mod shared;
pub mod syntax;
mod syntax_overlay;
pub mod vim;

pub use buffer::{
    Buffer, ESC_DIRTY_MSG, EditOutcome, EscOutcome, PendingJump, StatusKind, editor_command,
    esc_closes,
};
pub use decorations::{
    BracketCache, IndentWidth, RenderOpts, ScreenMap, WhitespaceMode, detect_indent_width,
};
pub use shared::{DocEntry, DocStore, SharedDocs, new_shared_docs};

