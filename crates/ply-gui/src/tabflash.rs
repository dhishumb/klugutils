//! The hidden tab bar's popup clock. With `[window] tab_bar = "hidden"`
//! nothing on screen names the session or its tabs, so the popup shows
//! them for a moment whenever you move — another tab, a new or closed
//! one, another session — and while a ⌘t / ⌘s which-key sheet is up.
//!
//! Only moves you made count: a layout that changes with no key pressed
//! just before (attaching at startup, a hot-swap reconnect, `ply run`
//! from another terminal) leaves the screen alone. Like `WhichKey`, this
//! is only *whether* it shows; the content comes from the layout each
//! frame.

use std::time::{Duration, Instant};

/// How long the popup stays after a move. A new move restarts it.
pub const FLASH_TTL: Duration = Duration::from_millis(1500);

/// How recent a key press must be for a layout change to be its doing.
/// Generous: a new tab's layout can take a moment to come back.
pub const CAUSE_WINDOW: Duration = Duration::from_secs(2);

/// Where you are: the session, the active tab and how many tabs it has
/// (so opening or closing one shows even when the index stays put).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Whereabouts {
    pub session: Option<String>,
    pub active: usize,
    pub tabs: usize,
}

#[derive(Debug)]
pub struct TabFlash {
    ttl: Duration,
    last: Option<Whereabouts>,
    until: Option<Instant>,
}

impl TabFlash {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            last: None,
            until: None,
        }
    }

    /// A layout arrived. Shows the popup (or restarts its clock) when
    /// where you are changed and `by_user` says a key caused it; the
    /// first layout only records where you start. Returns whether it
    /// showed.
    pub fn observe(&mut self, now: Instant, at: Whereabouts, by_user: bool) -> bool {
        let moved = self.last.as_ref().is_some_and(|l| *l != at);
        self.last = Some(at);
        if moved && by_user {
            self.until = Some(now + self.ttl);
        }
        moved && by_user
    }

    /// Advance the clock. Returns true when the popup just went away,
    /// so the caller redraws without it.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.until {
            Some(t) if now >= t => {
                self.until = None;
                true
            }
            _ => false,
        }
    }

    /// The next moment `tick` has something to do.
    pub fn due(&self) -> Option<Instant> {
        self.until
    }

    pub fn visible(&self, now: Instant) -> bool {
        self.until.is_some_and(|t| now < t)
    }
}

/// Key modes whose which-key sheet brings the tab list with it: the ply
/// preset's ⌘t / ⌘s groups and the zellij preset's tab / session modes.
pub fn is_tab_group(mode: &str) -> bool {
    matches!(mode, "tabs" | "sessions" | "tab" | "session")
}

/// Whether the popup lists the tabs this frame: a move is still fresh,
/// or the which-key sheet is up for a tab / session group. `sheet_mode`
/// is the key mode the sheet is showing, `None` when it is down or at
/// another level.
pub fn shows_tabs(flash_visible: bool, sheet_mode: Option<&str>) -> bool {
    flash_visible || sheet_mode.is_some_and(is_tab_group)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn at(session: &str, active: usize, tabs: usize) -> Whereabouts {
        Whereabouts {
            session: Some(session.to_string()),
            active,
            tabs,
        }
    }

    #[test]
    fn a_tab_change_shows_it_until_the_timeout() {
        let t0 = Instant::now();
        let mut f = TabFlash::new(FLASH_TTL);
        assert!(!f.observe(t0, at("main", 0, 3), true), "first layout");
        assert!(!f.visible(t0));
        // ⌘] → tab 2.
        assert!(f.observe(t0 + ms(10), at("main", 1, 3), true));
        assert!(f.visible(t0 + ms(10)));
        assert_eq!(f.due(), Some(t0 + ms(10) + FLASH_TTL));
        assert!(!f.tick(t0 + ms(1500)));
        assert!(f.visible(t0 + ms(1500)));
        // A frame drawn past the deadline doesn't show it, even if the
        // clock hasn't ticked yet.
        assert!(!f.visible(t0 + ms(1510)));
        assert!(f.tick(t0 + ms(1510)), "goes at its deadline");
        assert!(!f.visible(t0 + ms(1510)));
        assert_eq!(f.due(), None, "no wake-up left once it is gone");
    }

    #[test]
    fn a_new_move_restarts_the_clock() {
        let t0 = Instant::now();
        let mut f = TabFlash::new(FLASH_TTL);
        f.observe(t0, at("main", 0, 3), true);
        f.observe(t0 + ms(100), at("main", 1, 3), true);
        f.observe(t0 + ms(1000), at("main", 2, 3), true);
        assert!(!f.tick(t0 + ms(1700)), "the first deadline no longer holds");
        assert!(f.visible(t0 + ms(1700)));
        assert!(f.tick(t0 + ms(2500)));
    }

    #[test]
    fn new_tab_close_tab_and_session_switch_all_count() {
        let t0 = Instant::now();
        let mut f = TabFlash::new(FLASH_TTL);
        f.observe(t0, at("main", 2, 3), true);
        assert!(f.observe(t0, at("main", 2, 4), true), "a tab opened beside");
        assert!(f.observe(t0, at("main", 2, 3), true), "and closed again");
        assert!(f.observe(t0, at("work", 2, 3), true), "another session");
        assert!(!f.observe(t0, at("work", 2, 3), true), "same place");
    }

    #[test]
    fn a_change_nobody_typed_for_stays_quiet() {
        let t0 = Instant::now();
        let mut f = TabFlash::new(FLASH_TTL);
        f.observe(t0, at("main", 0, 3), false);
        assert!(!f.observe(t0 + ms(5), at("main", 1, 3), false));
        assert!(!f.visible(t0 + ms(5)));
        assert_eq!(f.due(), None);
    }

    #[test]
    fn the_tab_groups_bring_it_along_with_their_sheet() {
        assert!(shows_tabs(false, Some("tabs")));
        assert!(shows_tabs(false, Some("sessions")));
        assert!(shows_tabs(false, Some("tab")), "zellij preset");
        assert!(!shows_tabs(false, Some("panes")));
        assert!(!shows_tabs(false, Some("resize")));
        assert!(!shows_tabs(false, None));
        assert!(shows_tabs(true, None));
    }
}
