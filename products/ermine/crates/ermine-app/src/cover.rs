//! X11: a window that opens underneath another. dwm (megabox, 2026-12-01) manages a new
//! window as a tiled client and gives it the keyboard, but a fullscreen window (Ply in
//! fullscreen) stays stacked above it: the new window is invisible and every key goes to
//! it, while the window the person sees stops blinking its cursor and takes no typing.
//! It looked like a frozen desktop.
//!
//! What Ermine does (`Shell::handle_covered`), when its top-level has the focus (or was
//! asked to show by `ermine URL`) and one managed window covers all of it:
//! - The cover is in `_NET_WM_STATE_FULLSCREEN` and Ermine's window *appeared* moments
//!   ago ([`FRESH`] after it was mapped, or after an `ermine URL` raised it): ask the window
//!   manager to take the cover out of fullscreen (EWMH `_NET_WM_STATE` remove), once per
//!   cover per appearance, then look again after [`ASK_WAIT`]. Stock dwm turns the
//!   fullscreen client back into the tiled one it was and re-arranges: both are tiled side
//!   by side and Ermine keeps the focus dwm gave it.
//! - Otherwise (not fullscreen, not fresh, already asked, or still covered after the
//!   wait): leave the keyboard to the cover (ICCCM `WM_HINTS` input = False, so dwm does
//!   not hand the focus back; X's focus to the cover) until nothing covers Ermine.
//!
//! This module holds the pure parts: which window covers ours, what to do about it, and
//! the `WM_HINTS` words.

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

/// How long after Ermine's window appeared (mapped, or raised by `ermine URL`) a fullscreen
/// window that covers it is asked to leave fullscreen. Later, a cover is the person's
/// choice (they made that window fullscreen over Ermine) and is left alone.
pub const FRESH: std::time::Duration = std::time::Duration::from_secs(5);

/// How long the window manager gets to take the cover out of fullscreen before Ermine
/// falls back to leaving the keyboard with it.
pub const ASK_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// The window that covers ours, as X reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    /// The child of the root above ours (a frame under a reparenting window manager).
    pub id: u32,
    /// The client window inside it that carries `_NET_WM_STATE` (`id` without a frame):
    /// the window an EWMH request names.
    pub client: u32,
    /// Its `WM_CLASS` class, for the log.
    pub class: String,
    /// `_NET_WM_STATE` holds `_NET_WM_STATE_FULLSCREEN`.
    pub fullscreen: bool,
}

/// What to do about a cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Ask the window manager to take the cover out of fullscreen, then look again after
    /// [`ASK_WAIT`].
    AskUnfullscreen,
    /// A request is out; its check comes. Nothing more meanwhile.
    Wait,
    /// Leave the keyboard with the cover.
    Yield,
}

/// After [`ASK_WAIT`]: what the request achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterAsk {
    /// Nothing covers Ermine any more: it keeps the keyboard as usual.
    Shown,
    /// Still covered (a window manager that ignores the request) and Ermine has the
    /// keyboard: leave it with the cover.
    Yield,
    /// Still covered, but the keyboard is elsewhere already: nothing to do.
    Leave,
}

pub fn after_ask(still_covered: bool, holds_focus: bool) -> AfterAsk {
    match (still_covered, holds_focus) {
        (false, _) => AfterAsk::Shown,
        (true, true) => AfterAsk::Yield,
        (true, false) => AfterAsk::Leave,
    }
}

/// Appearances kept at most (one per top-level window that appeared).
const MAX_APPEARANCES: usize = 64;

#[derive(Debug)]
struct Appearance {
    top: u32,
    at: std::time::Instant,
    /// Covers already asked during this appearance.
    asked: Vec<u32>,
    pending: bool,
}

/// When each of Ermine's top-levels appeared, and what was asked since.
#[derive(Debug, Default)]
pub struct Appearances {
    list: Vec<Appearance>,
}

impl Appearances {
    /// `top` appeared now: mapped, or raised by an explicit request (`ermine URL`). What
    /// was asked for an earlier appearance does not count against this one.
    pub fn appeared(&mut self, top: u32, now: std::time::Instant) {
        self.list.retain(|a| a.top != top);
        // One per top-level: past the bound (windows closed long ago) the oldest go.
        if self.list.len() >= MAX_APPEARANCES {
            self.list.remove(0);
        }
        self.list.push(Appearance {
            top,
            at: now,
            asked: Vec::new(),
            pending: false,
        });
    }

    /// What to do about `cover` over `top` at `now`; an [`Decision::AskUnfullscreen`] is
    /// recorded (once per cover per appearance, one at a time).
    pub fn decide(&mut self, top: u32, cover: &Cover, now: std::time::Instant) -> Decision {
        let Some(a) = self.list.iter_mut().find(|a| a.top == top) else {
            return Decision::Yield;
        };
        if a.pending {
            return Decision::Wait;
        }
        let fresh = now.saturating_duration_since(a.at) <= FRESH;
        if cover.fullscreen && fresh && !a.asked.contains(&cover.client) {
            a.asked.push(cover.client);
            a.pending = true;
            return Decision::AskUnfullscreen;
        }
        Decision::Yield
    }

    /// The one-day rule (`ermine_core::aging`): an appearance a day old is released. Past
    /// [`FRESH`] it decides nothing a missing one would not (both yield), so only a
    /// closed window's entry, or a stuck `pending`, could stay otherwise. How many went.
    pub fn sweep(&mut self, now: std::time::Instant) -> usize {
        let before = self.list.len();
        self.list
            .retain(|a| !ermine_core::aging::expired(a.at, now));
        before - self.list.len()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The check after a request ran ([`after_ask`]).
    pub fn settle(&mut self, top: u32) {
        if let Some(a) = self.list.iter_mut().find(|a| a.top == top) {
            a.pending = false;
        }
    }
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

    fn cover(client: u32, fullscreen: bool) -> Cover {
        Cover {
            id: client,
            client,
            class: "ply".into(),
            fullscreen,
        }
    }

    #[test]
    fn a_fresh_window_under_a_fullscreen_one_asks_once() {
        let t0 = std::time::Instant::now();
        let mut a = Appearances::default();
        a.appeared(1, t0);
        let fs = cover(7, true);
        assert_eq!(a.decide(1, &fs, t0), Decision::AskUnfullscreen);
        // The request is out: no second one, no yield, until its check.
        assert_eq!(a.decide(1, &fs, t0), Decision::Wait);
        a.settle(1);
        // Asked once for this cover in this appearance: never again (no fight).
        assert_eq!(a.decide(1, &fs, t0), Decision::Yield);
        // Another fullscreen cover in the same appearance may be asked once.
        assert_eq!(a.decide(1, &cover(8, true), t0), Decision::AskUnfullscreen);
    }

    #[test]
    fn what_never_asks() {
        let t0 = std::time::Instant::now();
        let mut a = Appearances::default();
        a.appeared(1, t0);
        // A cover that is not fullscreen: the keyboard goes back to it.
        assert_eq!(a.decide(1, &cover(7, false), t0), Decision::Yield);
        // Too long after the window appeared: the person made that window cover Ermine.
        assert_eq!(
            a.decide(
                1,
                &cover(7, true),
                t0 + FRESH + std::time::Duration::from_millis(1)
            ),
            Decision::Yield
        );
        // A window Ermine never saw appear.
        assert_eq!(a.decide(9, &cover(7, true), t0), Decision::Yield);
        // An override-redirect window (a screen locker) is never a cover at all.
        let mut locker = above(7, FULL);
        locker.override_redirect = true;
        assert_eq!(covering(TILED, &[locker]), None);
    }

    #[test]
    fn an_explicit_raise_is_a_new_appearance() {
        let t0 = std::time::Instant::now();
        let mut a = Appearances::default();
        a.appeared(1, t0);
        let fs = cover(7, true);
        assert_eq!(a.decide(1, &fs, t0), Decision::AskUnfullscreen);
        a.settle(1);
        // Later the person makes the terminal fullscreen again and runs `ermine URL`.
        let later = t0 + std::time::Duration::from_secs(60);
        assert_eq!(a.decide(1, &fs, later), Decision::Yield);
        a.appeared(1, later);
        assert_eq!(a.decide(1, &fs, later), Decision::AskUnfullscreen);
    }

    #[test]
    fn after_the_wait() {
        assert_eq!(after_ask(false, true), AfterAsk::Shown);
        assert_eq!(after_ask(false, false), AfterAsk::Shown);
        // A window manager that ignored the request: the keyboard goes back.
        assert_eq!(after_ask(true, true), AfterAsk::Yield);
        assert_eq!(after_ask(true, false), AfterAsk::Leave);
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

    /// Appearances of windows long closed are released after a day, and the list stays
    /// bounded however many windows came and went.
    #[test]
    fn appearances_age_out_and_are_bounded() {
        let t0 = std::time::Instant::now();
        let mut a = Appearances::default();
        a.appeared(1, t0);
        a.appeared(2, t0 + ermine_core::aging::MAX_AGE / 2);
        assert_eq!(a.sweep(t0 + ermine_core::aging::MAX_AGE), 1);
        assert_eq!(a.len(), 1);
        for top in 0..10_000 {
            a.appeared(top, t0);
        }
        assert_eq!(a.len(), MAX_APPEARANCES);
    }
}
