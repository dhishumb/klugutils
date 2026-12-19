//! Pure window-manager logic: ids, the layout tree, the workspace model,
//! off-screen parking, and the reactor that turns events into effects.
//! No macOS dependency; everything here is unit-tested against
//! `fake::FakePlatform`.

#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod help;
pub mod idle;
pub mod ids;
pub mod info;
pub mod layout;
pub mod parking;
pub mod platform;
pub mod reactor;
pub mod sheet;
pub mod tree;
pub mod window;
pub mod workspace;

pub use ids::{MonitorId, NodeId, WindowId, WorkspaceId};
pub use platform::{
    AppInfo, EventSink, KeyDisposition, KeyScope, KeySink, LiveWindow, MenuItem, Mods, MonitorInfo,
    OverlayContent, OverlayRow, Platform, PlatformError, PlatformEvent, RawKeyEvent, SessionEvent,
    SetOrder, Shape, WindowInfo, distinct_screens,
};
pub use reactor::{Outcome, Reactor};
