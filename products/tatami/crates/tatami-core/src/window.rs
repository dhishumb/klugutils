//! What the core remembers about a window and a monitor.

use tatami_protocol::{Rect, Size, WindowHandle};

use crate::platform::{AppInfo, MonitorInfo, WindowInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Tiled,
    Floating,
    /// Our fullscreen: fills the monitor but keeps its slot in the tree so
    /// leaving fullscreen restores the layout.
    Fullscreen,
    /// macOS native fullscreen (its own Space); we leave it alone.
    NativeFullscreen,
    /// Dialogs, panels and anything else we never move.
    Unmanaged,
}

impl WindowKind {
    /// Kinds that own a leaf in the workspace tree.
    pub fn in_tree(self) -> bool {
        matches!(self, WindowKind::Tiled | WindowKind::Fullscreen)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub handle: WindowHandle,
    pub pid: i32,
    pub bundle_id: Option<String>,
    pub app_name: String,
    pub title: String,
    pub subrole: String,
    /// Last frame the platform reported.
    pub frame: Rect,
    pub kind: WindowKind,
    /// Frame we last asked for; a move/resize event matching it is our own echo.
    pub expected: Option<Rect>,
    /// The minimum its app showed by refusing a smaller size (per
    /// dimension, 0: none); the layout gives it at least this. Kept in
    /// step with the reactor's record of what it learned.
    pub stubborn: Option<Size>,
    /// The minimum the platform declared for it (`Platform::min_size`);
    /// unlike `stubborn` it never expires.
    pub declared_min: Option<Size>,
    /// What refusing a larger size showed (`Ceiling`).
    pub ceiling: Ceiling,
    pub minimized: bool,
    /// On no screen while its app runs: the app is hidden (Cmd-H), or it
    /// put the window away without closing it (Teams' close button).
    pub hidden: bool,
}

impl Window {
    pub fn new(info: &WindowInfo, app: &AppInfo, kind: WindowKind) -> Self {
        Self {
            handle: info.handle,
            pid: info.pid,
            bundle_id: app.bundle_id.clone(),
            app_name: app.name.clone(),
            title: info.title.clone(),
            subrole: info.subrole.clone(),
            frame: info.frame,
            kind,
            expected: None,
            stubborn: None,
            declared_min: None,
            ceiling: Ceiling::default(),
            minimized: info.minimized,
            hidden: false,
        }
    }

    /// The size it insists on per dimension (0: none): the declared
    /// minimum and the refused size, whichever is larger.
    pub fn insists(&self) -> Option<Size> {
        larger(self.declared_min, self.stubborn)
    }

    /// The largest size it takes per dimension (0: no limit known).
    pub fn max(&self) -> Option<Size> {
        let m = self.ceiling.max;
        (m.w > 0.0 || m.h > 0.0).then_some(m)
    }

    /// `r` with its size held to what the window takes: no larger than
    /// its maximum, no smaller than its minimum (the minimum wins where
    /// both are known and disagree). The top-left corner stays: a window
    /// smaller than its slot sits in the slot's corner, and asked for the
    /// size it takes it lands, so the write is never repeated.
    pub fn fit(&self, r: Rect) -> Rect {
        let mut r = r;
        if let Some(m) = self.max() {
            if m.w > 0.0 {
                r.w = r.w.min(m.w);
            }
            if m.h > 0.0 {
                r.h = r.h.min(m.h);
            }
        }
        if let Some(m) = self.insists() {
            r.w = r.w.max(m.w);
            r.h = r.h.max(m.h);
        }
        r
    }

    /// Out of the user's sight, so out of the layout: a tile kept for it
    /// is a hole nobody can see into.
    pub fn away(&self) -> bool {
        self.minimized || self.hidden
    }

    /// How a log line names the window's app: its bundle id. Never the
    /// title, which can be a document name, a URL or a mail subject.
    pub fn app_label(&self) -> &str {
        self.bundle_id.as_deref().unwrap_or(&self.app_name)
    }
}

/// What a window's refusals to grow taught, per dimension (0: nothing).
///
/// A window that stops short of the size asked may have a maximum, or
/// may only round to its own grid (a terminal's cells: 500 becomes 496).
/// A window that resized on the write and stopped further short than a
/// grid rounds has a maximum. Otherwise one refusal cannot tell the two
/// apart, and a cell taken for a maximum would keep the window small in
/// every larger slot; nor can a window that did not move at all (an app
/// still launching drops writes). Such a stop is only remembered with the
/// size asked (`short`, `short_of`): that same size is not asked for
/// again. The same stop for a different size asked is a maximum too.
/// A maximum (`max`) is kept for the window's life: the layout gives the
/// space it cannot use to its neighbours and never asks it to grow past.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ceiling {
    pub max: Size,
    pub short: Size,
    pub short_of: Size,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub info: MonitorInfo,
}

/// Per dimension, the larger of two minimums (0 = none in that one).
pub fn larger(a: Option<Size>, b: Option<Size>) -> Option<Size> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Size {
            w: a.w.max(b.w),
            h: a.h.max(b.h),
        }),
        (a, b) => a.or(b),
    }
}
