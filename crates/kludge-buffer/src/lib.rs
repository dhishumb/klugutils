//! Modal text editor used by the Files tab (and, in later phases, the
//! dedicated Editor tab and the Git tab's diff viewer). Wraps `edtui` with
//! vim-flavored ex-commands (`:w`, `:q`, `:open`), dirty tracking, syntect
//! highlighting, and an LSP bridge for diagnostics.

mod buffer;
pub mod decorations;
pub mod shared;
pub mod syntax;
mod syntax_overlay;

pub use buffer::{Buffer, EditOutcome, PendingJump, StatusKind, editor_command};
pub use decorations::{
    BracketCache, IndentWidth, RenderOpts, ScreenMap, WhitespaceMode, detect_indent_width,
};
pub use shared::{DocEntry, DocStore, SharedDocs, new_shared_docs};

