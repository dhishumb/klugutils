//! Linux (X11): a GUI app started from the panel must not open underneath a fullscreen
//! window. Under dwm a new window is tiled and given the keyboard while a fullscreen
//! window stays above it: the app is invisible and takes every key, and the desktop looks
//! frozen (megabox, 2026-12-01: Ermine started from Pluck under a fullscreen Ply). So
//! right before Pluck starts a program that opens a window (an app's desktop entry, the
//! Terminal, the Browser, a URL in a browser it starts), the window the person was in is
//! asked to leave fullscreen if it is in it (EWMH `_NET_WM_STATE` remove, source 2: a
//! direct user action), and the window manager tiles both. `x11::leave_fullscreen_for_launch`
//! does the X side, every call bounded; this is the decision, pure.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// What to do about the window the person was in before a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// In `_NET_WM_STATE_FULLSCREEN`: ask the window manager to take it out.
    Leave,
    /// Not fullscreen: nothing to do.
    NotFullscreen,
    /// Pluck's own panel: never touched.
    Ours,
    /// Not managed by the window manager (a screen locker, a menu): never touched.
    OverrideRedirect,
    /// No window had the focus.
    NoWindow,
}

impl Verdict {
    pub fn words(self) -> &'static str {
        match self {
            Verdict::Leave => "fullscreen: asked the window manager to take it out",
            Verdict::NotFullscreen => "not fullscreen",
            Verdict::Ours => "the panel",
            Verdict::OverrideRedirect => "override-redirect, left alone",
            Verdict::NoWindow => "no window",
        }
    }
}

/// The verdict for `window` from what X says about it: `states` is its `_NET_WM_STATE`
/// atom list, `fullscreen` the atom `_NET_WM_STATE_FULLSCREEN`.
pub fn verdict(
    window: Option<u32>,
    override_redirect: bool,
    ours: bool,
    states: &[u32],
    fullscreen: u32,
) -> Verdict {
    if window.is_none() {
        Verdict::NoWindow
    } else if ours {
        Verdict::Ours
    } else if override_redirect {
        Verdict::OverrideRedirect
    } else if fullscreen != 0 && states.contains(&fullscreen) {
        Verdict::Leave
    } else {
        Verdict::NotFullscreen
    }
}

/// The EWMH request: `_NET_WM_STATE` data for "remove `fullscreen`", source indication 2
/// (a pager or launcher acting on a direct user action).
pub fn remove_request(fullscreen: u32) -> [u32; 5] {
    [0, fullscreen, 0, 2, 0]
}

/// Before starting `what` (a program that opens a window): the window the person was in
/// leaves fullscreen if it is in it. Never fails the launch; one log line.
#[cfg(target_os = "linux")]
pub fn before_launch(what: &str) {
    let said = crate::x11::leave_fullscreen_for_launch(crate::focus::prev_window());
    say!("launch {what}: the window before the panel: {said}");
}

#[cfg(not(target_os = "linux"))]
pub fn before_launch(_what: &str) {}

/// How long the X side may take before the launch goes ahead without it.
pub const BOUND: std::time::Duration = std::time::Duration::from_millis(500);

#[cfg(test)]
mod tests {
    use super::*;

    const FS: u32 = 400;
    const ABOVE: u32 = 401;

    #[test]
    fn only_a_fullscreen_managed_window_of_someone_else_is_asked() {
        assert_eq!(verdict(Some(7), false, false, &[FS], FS), Verdict::Leave);
        assert_eq!(
            verdict(Some(7), false, false, &[ABOVE, FS], FS),
            Verdict::Leave
        );
        assert_eq!(
            verdict(Some(7), false, false, &[ABOVE], FS),
            Verdict::NotFullscreen
        );
        assert_eq!(
            verdict(Some(7), false, false, &[], FS),
            Verdict::NotFullscreen
        );
        // The panel, a screen locker or menu, nothing focused: never.
        assert_eq!(verdict(Some(7), false, true, &[FS], FS), Verdict::Ours);
        assert_eq!(
            verdict(Some(7), true, false, &[FS], FS),
            Verdict::OverrideRedirect
        );
        assert_eq!(verdict(None, false, false, &[FS], FS), Verdict::NoWindow);
        // An atom that could not be interned (0) matches nothing.
        assert_eq!(
            verdict(Some(7), false, false, &[0], 0),
            Verdict::NotFullscreen
        );
    }

    #[test]
    fn the_request_is_remove_fullscreen_from_a_user_action() {
        assert_eq!(remove_request(FS), [0, FS, 0, 2, 0]);
    }
}
