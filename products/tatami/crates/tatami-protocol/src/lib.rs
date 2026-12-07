//! The vocabulary shared by every tatami crate: geometry, the `Action`
//! command set (what a keybinding runs and what the CLI sends), the IPC
//! request/response/event types, the length-prefixed JSON frame codec, and
//! the socket path, and owner-only file modes.
//!
//! Nothing here touches macOS. Actions are parsed once, when a config or a
//! CLI request arrives; the key path only ever clones an already-parsed
//! `Action`.

pub mod action;
pub mod frame;
pub mod geom;
pub mod ipc;
pub mod private;
pub mod sock;

pub use action::{
    Action, ActionError, DeskCmd, Dir, Layout, LayoutArg, MonitorTarget, ProfileCmd, ResizeDelta,
    ResizeDim, SplitArg, Toggle, WORKSPACE_NAME_MAX, WorkspaceTarget, check_workspace_name,
};
pub use frame::{FrameError, MAX_FRAME, read_frame, write_frame};
pub use geom::{Axis, Point, Rect, Size};
pub use ipc::{IpcEvent, Request, Response, WindowHandle};
pub use sock::{socket_dir, socket_dir_in, socket_path, socket_path_in};

/// Bumped whenever `Request`, `Response` or `IpcEvent` change shape.
pub const PROTOCOL_VERSION: u32 = 1;

/// The release plus the commit it was built from: `1.0.0 (db350f2)`, a
/// `+` after the hash when the tree had uncommitted changes, the bare
/// number outside a git checkout (`build.rs`).
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), env!("TATAMI_BUILD_SUFFIX"));

/// In the environment of a program tatamid starts for the person (a
/// key's `exec-and-forget`, a lost session's program started again):
/// that program's own pid. Whatever it starts in turn inherits a pid
/// that is not its own, so "did a key start me?" is "is it my pid (or my
/// parent's, under a wrapper that did not `exec`)?". Ply reads it: a
/// bare `ply` with its output going to a file is otherwise taken for a
/// script's.
pub const LAUNCH_PID_ENV: &str = "TATAMI_LAUNCH_PID";
