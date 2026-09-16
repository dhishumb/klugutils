//! Modal text editor used by the Files tab (and, in later phases, the
//! dedicated Editor tab and the Git tab's diff viewer). Wraps `edtui` with
//! vim-flavored ex-commands (`:w`, `:q`, `:open`), dirty tracking, syntect
//! highlighting, and an LSP bridge for diagnostics.

mod buffer;
pub mod shared;

pub use buffer::{Buffer, EditOutcome, PendingJump, StatusKind, editor_command};
pub use shared::{DocEntry, DocStore, SharedDocs, new_shared_docs};

