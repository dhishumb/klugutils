//! `xx` (the setting `hide_bars`) on macOS: the window's title bar goes
//! and comes back, the way Ermine's `window-top-toggle` does it (proven
//! there since 3.14.1). The window stays a titled, standard window (what
//! a tiling window manager tiles): the content goes under the bar
//! (`FullSizeContentView`, the frame put back so the window keeps its
//! size), the bar is made transparent and its view hidden (so it takes
//! no clicks), and the traffic lights are hidden but still answer
//! Accessibility. winit's `set_decorations(false)` is not used: it made
//! Ermine's window borderless, lost the bar's height, and fought native
//! fullscreen. Nothing changes in native fullscreen, where AppKit owns
//! the bar.
//!
//! The window's state is read back each time (at most every
//! [`RESYNC`]), so whatever put a part back (leaving fullscreen) is
//! corrected. Without a window (the headless tests) it does nothing.

use std::time::{Duration, Instant};

/// How often the window is checked against the setting.
const RESYNC: Duration = Duration::from_secs(1);

/// What the bar looks like, read from the window. Kept outside the macOS
/// code so the decision is tested everywhere. Elsewhere (Linux) the title
/// bar is the window manager's and `xx` hides the tab strips only.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TitleBar {
    /// In native fullscreen: AppKit owns the bar.
    pub fullscreen: bool,
    pub full_size: bool,
    pub transparent: bool,
    pub title_hidden: bool,
    pub buttons_hidden: bool,
    /// `None`: the bar's view was not found; the rest counts.
    pub bar_hidden: Option<bool>,
}

#[cfg(any(target_os = "macos", test))]
impl TitleBar {
    /// Whether the window must change for its bar to be `shown`: any part
    /// that disagrees; never in native fullscreen.
    pub(crate) fn needs(&self, shown: bool) -> bool {
        let hidden = !shown;
        !self.fullscreen
            && (self.full_size != hidden
                || self.transparent != hidden
                || self.title_hidden != hidden
                || self.buttons_hidden != hidden
                || self.bar_hidden.is_some_and(|b| b != hidden))
    }
}

/// Keeps the window's bar as the setting says.
#[derive(Debug, Default)]
pub(crate) struct Sync {
    /// What was asked last and when it was checked.
    last: Option<(bool, Instant)>,
}

impl Sync {
    /// Show or hide the bar of `frame`'s window when the setting changed,
    /// or when [`RESYNC`] passed. Quiet when there is no window.
    pub(crate) fn sync(&mut self, frame: &eframe::Frame, shown: bool) {
        if self
            .last
            .is_some_and(|(s, at)| s == shown && at.elapsed() < RESYNC)
        {
            return;
        }
        self.last = Some((shown, Instant::now()));
        // The first frame with the bar shown has nothing to undo.
        #[cfg(target_os = "macos")]
        macos::set_titlebar(frame, shown);
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
    }
}

/// The window's drawing against its content area, as AppKit has them
/// (`earwig drive`'s `geometry` step).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Geometry {
    /// The drawing view's size, in points.
    pub view_w: f64,
    pub view_h: f64,
    /// How much of the view's top a title bar covers (0 when the bar is
    /// above the view, or hidden).
    pub covered_top: f64,
}

/// What AppKit would send a real click at `p` (egui points, from the
/// drawing's top left) to: whether it is the drawing view (or inside
/// it), and its class. `None` without an AppKit window (headless, Linux).
pub(crate) fn hit(frame: &eframe::Frame, p: egui::Pos2) -> Option<(bool, String)> {
    #[cfg(target_os = "macos")]
    {
        macos::hit(frame, p)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (frame, p);
        None
    }
}

/// The drawing view's size and how much of it a title bar covers.
pub(crate) fn geometry(frame: &eframe::Frame) -> Option<Geometry> {
    #[cfg(target_os = "macos")]
    {
        macos::geometry(frame)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = frame;
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, NSObjectProtocol};
    use objc2_app_kit::{
        NSButton, NSView, NSWindow, NSWindowButton, NSWindowStyleMask, NSWindowTitleVisibility,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{Geometry, TitleBar};

    /// eframe's drawing view.
    fn ns_view(frame: &eframe::Frame) -> Option<Retained<NSView>> {
        let handle = frame.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else {
            return None;
        };
        let view: *mut NSView = h.ns_view.as_ptr().cast();
        // SAFETY: the handle is eframe's live content view, used on the
        // main thread during the frame.
        unsafe { Retained::retain(view) }
    }

    fn ns_window(frame: &eframe::Frame) -> Option<Retained<NSWindow>> {
        ns_view(frame)?.window()
    }

    pub(super) fn geometry(frame: &eframe::Frame) -> Option<Geometry> {
        let view = ns_view(frame)?;
        let w = view.window()?;
        let b = view.bounds();
        // The view's frame in the window, against the part of the window
        // no title bar covers.
        let in_window = view.convertRect_toView(b, None);
        let layout = w.contentLayoutRect();
        let view_top = in_window.origin.y + in_window.size.height;
        let layout_top = layout.origin.y + layout.size.height;
        Some(Geometry {
            view_w: b.size.width,
            view_h: b.size.height,
            covered_top: (view_top - layout_top).max(0.0),
        })
    }

    pub(super) fn hit(frame: &eframe::Frame, p: egui::Pos2) -> Option<(bool, String)> {
        let view = ns_view(frame)?;
        let w = view.window()?;
        let b = view.bounds();
        let y = if view.isFlipped() {
            f64::from(p.y)
        } else {
            b.size.height - f64::from(p.y)
        };
        let in_window =
            view.convertPoint_toView(objc2_foundation::NSPoint::new(f64::from(p.x), y), None);
        // The window's top view (the frame view, title bar included):
        // its superview is none, so the point is in window coordinates.
        let content = w.contentView()?;
        // SAFETY: retained views, read on the main thread.
        let top = unsafe { content.superview() }.unwrap_or(content);
        let Some(got) = top.hitTest(in_window) else {
            return Some((false, "nothing".into()));
        };
        let name = got.class().name().to_string_lossy().into_owned();
        let ours = got.isDescendantOf(&view);
        Some((ours, name))
    }

    /// The traffic lights and the view that holds them and the title
    /// (`NSTitlebarContainerView`, found up from the close button by
    /// kind; `None` when a macOS release names it otherwise).
    fn titlebar_parts(w: &NSWindow) -> (Vec<Retained<NSButton>>, Option<Retained<NSView>>) {
        let buttons: Vec<_> = [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ]
        .into_iter()
        .filter_map(|b| w.standardWindowButton(b))
        .collect();
        let Some(kind) = AnyClass::get(c"NSTitlebarContainerView") else {
            return (buttons, None);
        };
        // SAFETY: retained views, read on the main thread.
        let mut bar = buttons.first().and_then(|b| unsafe { b.superview() });
        while let Some(v) = bar.clone() {
            if v.isKindOfClass(kind) {
                break;
            }
            bar = unsafe { v.superview() };
        }
        (buttons, bar)
    }

    fn titlebar_state(w: &NSWindow) -> TitleBar {
        let mask = w.styleMask();
        let (buttons, bar) = titlebar_parts(w);
        TitleBar {
            fullscreen: mask.contains(NSWindowStyleMask::FullScreen),
            full_size: mask.contains(NSWindowStyleMask::FullSizeContentView),
            transparent: w.titlebarAppearsTransparent(),
            title_hidden: w.titleVisibility() == NSWindowTitleVisibility::Hidden,
            buttons_hidden: !buttons.is_empty() && buttons.iter().all(|b| b.isHidden()),
            bar_hidden: bar.map(|v| v.isHidden()),
        }
    }

    pub(super) fn set_titlebar(frame: &eframe::Frame, shown: bool) {
        let Some(w) = ns_window(frame) else {
            return;
        };
        if !titlebar_state(&w).needs(shown) {
            return;
        }
        let hide = !shown;
        // AppKit keeps the content rect when the style changes: put the
        // frame back so the window keeps its size and place.
        let frame_rect = w.frame();
        w.setTitleVisibility(if hide {
            NSWindowTitleVisibility::Hidden
        } else {
            NSWindowTitleVisibility::Visible
        });
        w.setTitlebarAppearsTransparent(hide);
        let mut mask = w.styleMask();
        mask.set(NSWindowStyleMask::FullSizeContentView, hide);
        w.setStyleMask(mask);
        if w.frame() != frame_rect {
            w.setFrame_display(frame_rect, true);
        }
        let (buttons, bar) = titlebar_parts(&w);
        for b in &buttons {
            b.setHidden(hide);
        }
        if let Some(bar) = &bar {
            bar.setHidden(hide);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TitleBar;

    const SHOWN: TitleBar = TitleBar {
        fullscreen: false,
        full_size: false,
        transparent: false,
        title_hidden: false,
        buttons_hidden: false,
        bar_hidden: Some(false),
    };
    const HIDDEN: TitleBar = TitleBar {
        fullscreen: false,
        full_size: true,
        transparent: true,
        title_hidden: true,
        buttons_hidden: true,
        bar_hidden: Some(true),
    };

    #[test]
    fn the_bar_changes_only_when_a_part_disagrees() {
        assert!(!SHOWN.needs(true));
        assert!(SHOWN.needs(false));
        assert!(!HIDDEN.needs(false));
        assert!(HIDDEN.needs(true));
        // Leaving fullscreen put the style back but not the buttons.
        let half = TitleBar {
            full_size: false,
            ..HIDDEN
        };
        assert!(half.needs(false));
        // Native fullscreen: never.
        let fs = TitleBar {
            fullscreen: true,
            ..SHOWN
        };
        assert!(!fs.needs(false));
        // The bar's view not found: the rest decides.
        let no_view = TitleBar {
            bar_hidden: None,
            ..HIDDEN
        };
        assert!(!no_view.needs(false));
    }
}
