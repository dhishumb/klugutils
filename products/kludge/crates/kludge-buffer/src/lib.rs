//! Modal text editor used by the Files tab (and, in later phases, the
//! dedicated Editor tab and the Git tab's diff viewer). Wraps `edtui` with
//! vim-flavored ex-commands (`:w`, `:q`, `:open`), dirty tracking, syntect
//! highlighting, and an LSP bridge for diagnostics.

pub mod block;
pub mod changelist;
mod buffer;
pub mod comment;
pub mod decorations;
pub mod edits;
pub mod editorconfig;
pub mod exg;
pub mod folds;
pub mod format;
pub mod goto;
pub mod indent;
pub mod jumps;
pub mod json;
pub mod json_view;
pub mod macros;
pub mod markdown;
pub mod marks;
pub mod merge3;
pub mod number;
pub mod pairs;
pub mod registers;
pub mod rowedit;
pub mod shared;
pub mod snippet;
pub mod substitute;
pub mod surround;
pub mod syntax;
mod syntax_overlay;
pub mod textobj;
pub mod viewer;
#[cfg(test)]
mod host_vim_table;
#[cfg(test)]
mod viewer_vocabulary;
pub mod vim;
pub mod wrapmotion;

pub use buffer::{
    Buffer, BufferOpts, DiskChange, ESC_DIRTY_MSG, EditOutcome, EscOutcome, GotoResult,
    HostRequest, InlayRow, LspAnswer, OpenOpts, StatusKind, editor_command, esc_closes,
};
pub use decorations::{
    BracketCache, IndentWidth, RenderOpts, ScreenMap, WhitespaceMode, detect_indent_width,
};
pub use shared::{DocEntry, DocStore, SharedDocs, new_shared_docs};

