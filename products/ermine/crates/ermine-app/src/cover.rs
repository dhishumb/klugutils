//! X11: a window that opens underneath another. dwm (megabox, 2026-12-01) manages a new
//! window as a tiled client and gives it the keyboard, but a fullscreen window (Ply in
//! fullscreen) stays stacked above it: the new window is invisible and every key goes to
//! it, while the window the person sees stops blinking its cursor and takes no typing.
//! It looked like a frozen desktop. Ermine therefore leaves the keyboard to the window
//! that covers it (`Shell::yield_if_covered`): it marks itself as not taking input
//! (ICCCM `WM_HINTS` input = False, so dwm does not hand the focus back) and gives the X
//! focus to the covering window; once nothing covers it any more it takes input again.
//!
//! This module holds the pure parts: which window covers ours, and the `WM_HINTS` words.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// A window's rectangle on the root, border included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geom {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Geom {
    fn contains(&self, other: &Geom) -> bool {
        let (ax, ay) = (i64::from(self.x), i64::from(self.y));
        let (bx, by) = (i64::from(other.x), i64::from(other.y));
        ax <= bx
            && ay <= by
            && ax + i64::from(self.w) >= bx + i64::from(other.w)
            && ay + i64::from(self.h) >= by + i64::from(other.h)
    }
}

/// A sibling of our top-level that is stacked above it (a child of the root).
#[derive(Debug, Clone, Copy)]
pub struct Above {
    pub id: u32,
    pub geom: Geom,
    /// Mapped, with every ancestor mapped.
    pub viewable: bool,
    /// Not managed by the window manager: menus, tooltips, a screen locker.
    pub override_redirect: bool,
}

/// The topmost managed, viewable window above ours that covers all of it, if any. One
/// window must cover it whole: a window covered by several pieces still counts as seen
/// (Ermine never yields the keyboard on a guess). An override-redirect window (a screen
/// locker, a menu) is never handed the focus.
pub fn covering(ours: Geom, above: &[Above]) -> Option<u32> {
    if ours.w == 0 || ours.h == 0 {
        return None;
    }
    above
        .iter()
        .rev()
        .find(|a| a.viewable && !a.override_redirect && a.geom.contains(&ours))
        .map(|a| a.id)
}

/// ICCCM `WM_HINTS` flag: the `input` field is set.
const INPUT_HINT: u32 = 1;
/// `WM_HINTS` is nine 32-bit words: flags, input, initial_state, icon_pixmap, icon_window,
/// icon_x, icon_y, icon_mask, window_group.
const WM_HINTS_LEN: usize = 9;

/// The `WM_HINTS` property with `input` set as asked and everything else kept (a missing or
/// short property is filled with zeros).
pub fn with_input_hint(existing: &[u32], input: bool) -> Vec<u32> {
    let mut words = existing.to_vec();
    words.resize(WM_HINTS_LEN.max(words.len()), 0);
    words[0] |= INPUT_HINT;
    words[1] = u32::from(input);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Geom = Geom {
        x: 0,
        y: 0,
        w: 2560,
        h: 1440,
    };
    // A tiled client under dwm's bar, as on megabox (2558x1417+0+21 plus a 1 px border).
    const TILED: Geom = Geom {
        x: 0,
        y: 21,
        w: 2560,
        h: 1419,
    };

    fn above(id: u32, geom: Geom) -> Above {
        Above {
            id,
            geom,
            viewable: true,
            override_redirect: false,
        }
    }

    #[test]
    fn a_fullscreen_window_above_covers_a_tiled_one() {
        assert_eq!(covering(TILED, &[above(7, FULL)]), Some(7));
        // The topmost of two that both cover it.
        assert_eq!(covering(TILED, &[above(7, FULL), above(8, FULL)]), Some(8));
        // dwm's bar is above too, but covers only its own strip.
        let bar = Geom {
            x: 0,
            y: 0,
            w: 2560,
            h: 21,
        };
        assert_eq!(covering(TILED, &[above(3, bar), above(7, FULL)]), Some(7));
        assert_eq!(covering(TILED, &[above(3, bar)]), None);
    }

    #[test]
    fn what_does_not_cover() {
        // Nothing above.
        assert_eq!(covering(TILED, &[]), None);
        // Unmapped, or a screen locker / menu (override-redirect): never handed the focus.
        let mut a = above(7, FULL);
        a.viewable = false;
        assert_eq!(covering(TILED, &[a]), None);
        let mut a = above(7, FULL);
        a.override_redirect = true;
        assert_eq!(covering(TILED, &[a]), None);
        // Half the screen, or the other monitor.
        let half = Geom {
            x: 0,
            y: 0,
            w: 1280,
            h: 1440,
        };
        assert_eq!(covering(TILED, &[above(7, half)]), None);
        let other_monitor = Geom { x: 2560, ..FULL };
        assert_eq!(covering(TILED, &[above(7, other_monitor)]), None);
        // Two halves together hide it, but no one window does: no guess.
        let right = Geom { x: 1280, ..half };
        assert_eq!(covering(TILED, &[above(7, half), above(8, right)]), None);
        // A zero-sized window of ours is nobody's business.
        assert_eq!(covering(Geom { w: 0, ..TILED }, &[above(7, FULL)]), None);
    }

    #[test]
    fn input_hint_keeps_the_other_fields() {
        assert_eq!(with_input_hint(&[], false), vec![1, 0, 0, 0, 0, 0, 0, 0, 0]);
        // winit's hints (input + state, say) keep their flags and fields.
        let winit = [0b11, 1, 1, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            with_input_hint(&winit, false),
            vec![0b11, 0, 1, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            with_input_hint(&with_input_hint(&winit, false), true),
            winit
        );
        // A group hint (flag 64) and its window survive.
        let grouped = [64, 0, 0, 0, 0, 0, 0, 0, 0x2a];
        assert_eq!(
            with_input_hint(&grouped, true),
            vec![65, 1, 0, 0, 0, 0, 0, 0, 0x2a]
        );
    }
}
