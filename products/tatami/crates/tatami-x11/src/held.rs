//! Another client's keyboard. A screen locker (xscreensaver, i3lock,
//! slock) is two things: override-redirect windows over the monitors,
//! which a window manager never sees map, and an active grab of the
//! keyboard and the pointer. A menu or a prompt (dmenu) is the grab alone.
//!
//! The rule: while another client holds the keyboard, Tatami
//! - moves no focus: the window the core chose is remembered and given
//!   the keyboard once the grab is let go (a focus moved under a locker
//!   is a focus moved behind the user's back);
//! - stacks nothing above that client's windows over the screens: a
//!   window it would raise (a new window, a focus, fullscreen, its own
//!   key sheet and pill) goes right under the lowest of them, and is
//!   raised for real once the grab is let go.
//!
//! Without it a window mapped while the screen was locked was stacked
//! over the lock screen, its contents there for whoever walked by.
//!
//! "Over the screens" is what a walk down from the top of the stack
//! finds before the first managed or ordinary window: past what is not
//! on screen and our own windows, the override-redirect windows; those
//! that cover a whole monitor are the covers. A wallpaper window at the
//! bottom of the stack is below the managed windows and never counts,
//! and with no grab held nothing here applies at all.
//!
//! Whether the keyboard is held is asked by grabbing it on our check
//! window, which is never mapped: the server answers `AlreadyGrabbed`
//! for another client's grab before it looks at the window, and
//! `NotViewable` otherwise, so nothing is ever grabbed and no client
//! sees a focus event. One round trip, only when focus or stacking is
//! about to change, and every `LOOK_EVERY` while something waits.

use std::time::{Duration, Instant};

use tatami_protocol::Rect;
use x11rb::CURRENT_TIME;
use x11rb::protocol::xproto::{
    ConfigureWindowAux, ConnectionExt as _, GrabMode, GrabStatus, MapState, StackMode, Window,
};

use crate::wm::Shared;

/// How often a focus or a raise kept back is tried again.
pub(crate) const LOOK_EVERY: Duration = Duration::from_millis(250);

/// What was kept back while another client held the keyboard.
#[derive(Default)]
pub(crate) struct Held {
    /// The X focus is not yet where the core's focus is.
    pub focus: bool,
    /// Windows raised only as high as the covers allowed, oldest first.
    pub raised: Vec<Window>,
    /// When to ask again whether the keyboard is free.
    pub next_look: Option<Instant>,
}

impl Held {
    fn waiting(&self) -> bool {
        self.focus || !self.raised.is_empty()
    }

    fn note_raised(&mut self, w: Window) {
        self.raised.retain(|&r| r != w);
        self.raised.push(w);
    }
}

/// The probe's answer: another client holds the keyboard.
fn taken(status: GrabStatus) -> bool {
    status == GrabStatus::ALREADY_GRABBED
}

/// A top-level window as the cover walk sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Layer {
    pub win: Window,
    pub viewable: bool,
    pub override_redirect: bool,
    /// One of ours (the key sheet, the pill, the focus outline).
    pub ours: bool,
    /// Border included.
    pub frame: Rect,
}

fn covers(frame: &Rect, m: &Rect) -> bool {
    frame.x <= m.x
        && frame.y <= m.y
        && frame.x + frame.w >= m.x + m.w
        && frame.y + frame.h >= m.y + m.h
}

/// The lowest cover over the screens in `stack` (bottom to top), if any:
/// walking down from the top, past what is not viewable, past our own
/// windows and past `placing` (the window about to be stacked: one
/// created while the locker was up was created on top of it), through
/// override-redirect windows only; one that covers a whole monitor is a
/// cover. The first managed or ordinary window ends the walk.
pub(crate) fn cover_floor(stack: &[Layer], mons: &[Rect], placing: Window) -> Option<Window> {
    let mut floor = None;
    for l in stack.iter().rev() {
        if !l.viewable || l.ours || l.win == placing {
            continue;
        }
        if !l.override_redirect {
            break;
        }
        if mons.iter().any(|m| covers(&l.frame, m)) {
            floor = Some(l.win);
        }
    }
    floor
}

impl Shared {
    /// Whether another client holds the keyboard (see the module notes).
    pub(crate) fn keyboard_taken(&self) -> bool {
        let status = self
            .conn
            .grab_keyboard(
                false,
                self.check,
                CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.status);
        match status {
            // Not on a window that is never mapped; let go at once if a
            // server ever says otherwise.
            Some(GrabStatus::SUCCESS) => {
                let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
                false
            }
            Some(s) => taken(s),
            None => false,
        }
    }

    /// The lowest window another client put over the screens, read from
    /// the server, for stacking `placing`.
    fn covers_now(&self, placing: Window) -> Option<Window> {
        let tree = self.conn.query_tree(self.root).ok()?.reply().ok()?;
        let attrs: Vec<_> = tree
            .children
            .iter()
            .map(|&w| (w, self.conn.get_window_attributes(w).ok()))
            .collect();
        let mut layers = Vec::with_capacity(attrs.len());
        let mut geos = Vec::new();
        for (w, cookie) in attrs {
            let Some(a) = cookie.and_then(|c| c.reply().ok()) else {
                continue;
            };
            let ours = self.ours(w);
            let viewable = a.map_state == MapState::VIEWABLE;
            if viewable && a.override_redirect && !ours {
                geos.push((layers.len(), self.conn.get_geometry(w).ok()));
            }
            layers.push(Layer {
                win: w,
                viewable,
                override_redirect: a.override_redirect,
                ours,
                frame: Rect::new(0.0, 0.0, 0.0, 0.0),
            });
        }
        for (i, cookie) in geos {
            if let Some(g) = cookie.and_then(|c| c.reply().ok()) {
                let b = f64::from(g.border_width);
                layers[i].frame = Rect::new(
                    f64::from(g.x),
                    f64::from(g.y),
                    f64::from(g.width) + 2.0 * b,
                    f64::from(g.height) + 2.0 * b,
                );
            }
        }
        let mons = match self.st.try_borrow() {
            Ok(st) if !st.mons.is_empty() => st.mons.clone(),
            _ => crate::monitors::query(&self.conn, self.root)
                .map(|m| m.iter().map(|m| m.frame).collect())
                .unwrap_or_default(),
        };
        cover_floor(&layers, &mons, placing)
    }

    /// `aux` with the stacking for a window we put at the top: above
    /// everything, or, while another client holds the keyboard and has
    /// covers over the screens, right under the lowest of them (and `w`
    /// is raised for real once the keyboard is free).
    pub(crate) fn on_top(&self, w: Window, aux: ConfigureWindowAux) -> ConfigureWindowAux {
        if self.keyboard_taken()
            && let Some(floor) = self.covers_now(w)
        {
            let mut held = self.held.borrow_mut();
            held.note_raised(w);
            held.next_look.get_or_insert(Instant::now() + LOOK_EVERY);
            tracing::debug!("0x{w:x} kept under 0x{floor:x}: another client holds the keyboard");
            return aux.sibling(floor).stack_mode(StackMode::BELOW);
        }
        aux.stack_mode(StackMode::ABOVE)
    }

    /// The focus can't be given now: give it once the keyboard is free.
    pub(crate) fn hold_focus(&self) {
        let mut held = self.held.borrow_mut();
        held.focus = true;
        held.next_look.get_or_insert(Instant::now() + LOOK_EVERY);
    }

    /// A window of another client went: the grab may have gone with it.
    pub(crate) fn look_soon(&self) {
        let mut held = self.held.borrow_mut();
        if held.waiting() {
            held.next_look = Some(Instant::now());
        }
    }

    /// When the main loop should run `look_again`.
    pub(crate) fn next_look(&self) -> Option<Instant> {
        self.held.borrow().next_look
    }

    /// If it is time, ask whether the keyboard is free again, and if it
    /// is, do what was kept back: the raises in their order, then the
    /// focus the core holds now.
    pub(crate) fn look_again(&self, now: Instant) {
        if self.held.borrow().next_look.is_none_or(|t| t > now) {
            return;
        }
        if self.keyboard_taken() {
            self.held.borrow_mut().next_look = Some(now + LOOK_EVERY);
            return;
        }
        let (raised, focus) = {
            let mut held = self.held.borrow_mut();
            held.next_look = None;
            (
                std::mem::take(&mut held.raised),
                std::mem::take(&mut held.focus),
            )
        };
        if !raised.is_empty() || focus {
            tracing::info!("the keyboard is free again: raising and focusing as asked meanwhile");
        }
        for w in raised {
            let _ = self
                .conn
                .configure_window(w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        }
        if focus && let Err(e) = self.give_focus() {
            tracing::debug!("focus: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 2560.0,
        h: 1440.0,
    };
    const MON2: Rect = Rect {
        x: 2560.0,
        y: 0.0,
        w: 2560.0,
        h: 1440.0,
    };

    fn layer(win: Window, override_redirect: bool, frame: Rect) -> Layer {
        Layer {
            win,
            viewable: true,
            override_redirect,
            ours: false,
            frame,
        }
    }

    fn tile(win: Window) -> Layer {
        layer(win, false, Rect::new(8.0, 8.0, 1268.0, 1424.0))
    }

    #[test]
    fn a_locker_over_both_monitors_is_the_floor() {
        // Bottom to top: two tiles, then xscreensaver's window per monitor.
        let stack = [
            tile(1),
            tile(2),
            layer(10, true, MON),
            layer(11, true, MON2),
        ];
        assert_eq!(
            cover_floor(&stack, &[MON, MON2], 99),
            Some(10),
            "under the lower one"
        );
        // One window over the whole root covers both.
        let whole = Rect::new(0.0, 0.0, 5120.0, 1440.0);
        let stack = [tile(1), layer(12, true, whole)];
        assert_eq!(cover_floor(&stack, &[MON, MON2], 99), Some(12));
    }

    #[test]
    fn a_window_made_while_locked_does_not_end_the_walk() {
        // Created after the locker's windows, it sits above them until it
        // is stacked: the walk passes it, and it goes under the covers.
        let stack = [
            tile(1),
            layer(10, true, MON),
            layer(11, true, MON2),
            tile(50),
        ];
        assert_eq!(cover_floor(&stack, &[MON, MON2], 50), Some(10));
        // Any other ordinary window up there still ends the walk.
        assert_eq!(cover_floor(&stack, &[MON, MON2], 51), None);
    }

    #[test]
    fn the_password_dialog_over_the_locker_does_not_hide_it() {
        let dialog = layer(20, true, Rect::new(1000.0, 600.0, 500.0, 300.0));
        let mut sheet = layer(30, true, Rect::new(300.0, 900.0, 1900.0, 500.0));
        sheet.ours = true;
        let mut gone = layer(31, true, MON);
        gone.viewable = false;
        let stack = [tile(1), layer(10, true, MON), dialog, sheet, gone];
        assert_eq!(cover_floor(&stack, &[MON], 99), Some(10));
    }

    #[test]
    fn only_what_is_over_the_managed_windows_counts() {
        // A wallpaper window at the bottom is below the tiles.
        let stack = [layer(5, true, MON), tile(1), tile(2)];
        assert_eq!(cover_floor(&stack, &[MON], 99), None);
        // A menu or dmenu's bar covers no monitor: nothing to stay under.
        let bar = layer(6, true, Rect::new(0.0, 0.0, 2560.0, 24.0));
        assert_eq!(cover_floor(&[tile(1), bar], &[MON], 99), None);
        // An ordinary window above a cover ends the walk before it.
        let stack = [layer(10, true, MON), tile(1)];
        assert_eq!(cover_floor(&stack, &[MON], 99), None);
        // Half a monitor is not a cover.
        let half = layer(7, true, Rect::new(0.0, 0.0, 1280.0, 1440.0));
        assert_eq!(cover_floor(&[tile(1), half], &[MON], 99), None);
    }

    #[test]
    fn only_another_clients_grab_holds_us_back() {
        assert!(taken(GrabStatus::ALREADY_GRABBED));
        // Ours (a mode, a chord being pressed) or nobody's: the probe's
        // window is never mapped.
        assert!(!taken(GrabStatus::NOT_VIEWABLE));
        assert!(!taken(GrabStatus::FROZEN));
        assert!(!taken(GrabStatus::INVALID_TIME));
    }

    #[test]
    fn a_window_raised_twice_is_raised_once_last() {
        let mut h = Held::default();
        assert!(!h.waiting());
        h.note_raised(1);
        h.note_raised(2);
        h.note_raised(1);
        assert_eq!(h.raised, [2, 1]);
        assert!(h.waiting());
    }
}
