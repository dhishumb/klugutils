//! Toasts: a notice (`ServerMsg::Notice`) drawn by the window itself,
//! top right over the panes, instead of asking macOS for a banner. The
//! banner proved unreliable on the user's Mac (permission allowed, and
//! still nothing showed); a toast is Ply's own and always shows.
//!
//! A toast stays until the user is done with it: Esc (one press, the
//! newest toast), a click on it (which goes to its pane), a click on the
//! hint line (all of them), or arriving on its pane's tab, by any means,
//! in the window that has the keyboard. Nothing else takes it down — not
//! a newer notice from another pane, not going to other tabs, not the
//! window losing and regaining the keyboard, not the program printing
//! again (a "went quiet" toast says the pane needed you then; work
//! resuming doesn't mean anyone looked). The one exception is the
//! daemon's mark going: another focused window showed the pane, or the
//! pane is gone. 3.27 let a fourth toast push out the oldest and one Esc
//! clear the lot, and with Claude Code in several tabs, where Esc is
//! pressed often, notices went unread. Now every one is kept (one per
//! pane, up to `MAX_KEPT`); the newest `MAX_SHOWN` are drawn and the hint
//! line counts the rest. `[notify] toast = <seconds>` also takes one
//! down after that long. A newer notice from a pane replaces its toast.
//!
//! A notice that arrives while Plyterm is in the background waits, and
//! shows (its seconds counted) once the window has the keyboard again —
//! unless the window is back on its tab, where it is dropped: the user is
//! looking at it (`back_in_front`). With the window in front, a notice
//! about the tab it shows is not toasted at all (`notify::deliver`).
//!
//! Nothing here ticks. A timed toast gives the event loop one deadline
//! (`due`) and `Stay` gives none, so a window with toasts up, or none,
//! costs no wake-ups; the window redraws when one comes or goes.
//!
//! The notices this window was given are also kept, newest first, for
//! `last notice` (⌘g n): it goes to the newest one's pane, and pressed
//! again soon after, to the one before (`go_back`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ply_config::ToastMode;
use ply_protocol::{Notice, NoticeKind, PaneId};

use crate::notify::Text;

/// Toasts drawn at once, newest first; the hint line under them counts
/// the rest, which show as newer ones go.
pub const MAX_SHOWN: usize = 3;
/// Toasts kept, waiting ones included: one per pane, so only a window
/// told about this many panes, none of them visited, loses its oldest.
pub const MAX_KEPT: usize = 16;
/// Notices `last notice` can walk back through.
pub const MAX_RECENT: usize = 10;
/// `last notice` pressed again within this long goes one further back;
/// after a pause it starts again at the newest.
pub const WALK_WINDOW: Duration = Duration::from_secs(10);

/// What a toast's title is tinted as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Finished, or went quiet.
    Done,
    /// Failed: the error colour.
    Failed,
    /// Wants attention: the warning colour.
    Attention,
}

impl Tone {
    pub fn of(kind: &NoticeKind) -> Self {
        match kind {
            NoticeKind::Done { exit: Some(c), .. } if *c != 0 => Tone::Failed,
            NoticeKind::Done { .. } | NoticeKind::Quiet { .. } => Tone::Done,
            NoticeKind::Attention { .. } => Tone::Attention,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub pane: PaneId,
    pub text: Text,
    pub tone: Tone,
    state: State,
    /// When the notice came: one a day old goes (`sweep`).
    at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Came while the window was in the background: shows when it is
    /// back in front.
    Waiting,
    /// On screen; a timed one goes at `until`.
    Showing { until: Option<Instant> },
}

impl Toast {
    fn showing(&self) -> bool {
        matches!(self.state, State::Showing { .. })
    }
}

/// One window's toasts, oldest first, and the notices it was given.
#[derive(Debug, Default)]
pub struct Toasts {
    toasts: Vec<Toast>,
    /// Panes of the notices this window was given, newest first, each
    /// once, with when.
    recent: VecDeque<(PaneId, Instant)>,
    /// The last `go_back`: where in `recent` it went, and when.
    walk: Option<(usize, Instant)>,
}

fn until(mode: ToastMode, now: Instant) -> Option<Instant> {
    match mode {
        ToastMode::Seconds(s) => Some(now + Duration::from_secs(s)),
        ToastMode::Stay | ToastMode::Off => None,
    }
}

impl Toasts {
    pub fn new() -> Self {
        Self::default()
    }

    /// `n` came to this window: remember it for `last notice`.
    pub fn remember(&mut self, pane: PaneId) {
        self.recent.retain(|(p, _)| *p != pane);
        self.recent.push_front((pane, Instant::now()));
        self.recent.truncate(MAX_RECENT);
        self.walk = None;
    }

    /// Put `n` up as a toast (`focused`), or keep it for when the window
    /// is back in front. Returns whether the screen changed.
    pub fn push(&mut self, n: &Notice, mode: ToastMode, focused: bool, now: Instant) -> bool {
        if mode == ToastMode::Off {
            return false;
        }
        self.toasts.retain(|t| t.pane != n.pane);
        while self.toasts.len() >= MAX_KEPT {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            pane: n.pane,
            text: crate::notify::toast_text(n),
            tone: Tone::of(&n.kind),
            state: if focused {
                State::Showing {
                    until: until(mode, now),
                }
            } else {
                State::Waiting
            },
            at: now,
        });
        focused
    }

    /// The window has the keyboard again, showing the tab whose panes
    /// `on_tab` names: that tab's toasts go, waiting or not (the user is
    /// looking at it); what waited for other tabs shows, its seconds
    /// counted from now. Returns whether the screen changed.
    pub fn back_in_front(
        &mut self,
        mode: ToastMode,
        on_tab: impl Fn(PaneId) -> bool,
        now: Instant,
    ) -> bool {
        let gone = self.seen(on_tab);
        self.focus_in(mode, now) | gone
    }

    /// What waited shows, its seconds counted from now.
    fn focus_in(&mut self, mode: ToastMode, now: Instant) -> bool {
        let mut changed = false;
        for t in &mut self.toasts {
            if t.state == State::Waiting {
                t.state = State::Showing {
                    until: until(mode, now),
                };
                changed = true;
            }
        }
        changed
    }

    /// Take down the timed toasts whose time is up. Returns whether any
    /// went.
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| match t.state {
            State::Showing { until: Some(u) } => now < u,
            _ => true,
        });
        self.toasts.len() != before
    }

    /// When the next timed toast goes; `None` when none is timed (no
    /// toasts, only waiting ones, or `Stay`): no wake-up needed.
    pub fn due(&self) -> Option<Instant> {
        self.toasts
            .iter()
            .filter_map(|t| match t.state {
                State::Showing { until } => until,
                State::Waiting => None,
            })
            .min()
    }

    /// The user is looking at these panes now (their tab is the one the
    /// window with the keyboard shows, or another window showed them):
    /// their toasts have done their job, waiting ones too. Returns
    /// whether any went.
    pub fn seen(&mut self, looking_at: impl Fn(PaneId) -> bool) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| !looking_at(t.pane));
        self.toasts.len() != before
    }

    /// Take down `pane`'s toast (a click on it). Returns whether there was
    /// one.
    pub fn dismiss(&mut self, pane: PaneId) -> bool {
        self.seen(|p| p == pane)
    }

    /// Esc: the newest toast on screen goes, and the one before it is on
    /// top. One press, one toast: Esc is pressed often in Claude Code and
    /// vim, and a press meant for the pane must not clear every notice
    /// unread. Returns whether one did.
    pub fn dismiss_newest(&mut self) -> bool {
        match self.toasts.iter().rposition(Toast::showing) {
            Some(i) => {
                self.toasts.remove(i);
                true
            }
            None => false,
        }
    }

    /// A click on the hint line: every toast on screen goes. Returns
    /// whether any did.
    pub fn dismiss_all(&mut self) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| !t.showing());
        self.toasts.len() != before
    }

    /// Everything goes, waiting ones too (`toast = "off"`, notices off).
    pub fn clear(&mut self) -> bool {
        let had = !self.toasts.is_empty();
        self.toasts.clear();
        had
    }

    /// Is a toast on screen (Esc is the toasts' then)?
    pub fn showing(&self) -> bool {
        self.toasts.iter().any(Toast::showing)
    }

    /// The toasts on screen, newest first: the order they stack in, top
    /// down.
    pub fn shown(&self) -> impl Iterator<Item = &Toast> {
        self.toasts.iter().rev().filter(|t| t.showing())
    }

    /// `last notice`: the newest notice's pane, or, pressed again within
    /// `WALK_WINDOW`, the one before that (round to the newest after the
    /// oldest). `None` when this window was given none.
    pub fn go_back(&mut self, now: Instant) -> Option<PaneId> {
        if self.recent.is_empty() {
            return None;
        }
        let at = match self.walk {
            Some((i, t)) if now.duration_since(t) < WALK_WINDOW => (i + 1) % self.recent.len(),
            _ => 0,
        };
        self.walk = Some((at, now));
        self.recent.get(at).map(|(p, _)| *p)
    }

    /// Toasts and notices a day old go: news that stale is noise, and
    /// a window open for weeks must not keep it (`age`).
    pub fn sweep(&mut self, now: Instant) {
        self.toasts.retain(|t| !crate::age::stale(t.at, now));
        self.recent.retain(|(_, at)| !crate::age::stale(*at, now));
        if self.walk.is_some_and(|(_, t)| crate::age::stale(t, now)) {
            self.walk = None;
        }
    }
}

/// Is a plain Esc the toasts' to take: only when the window shows one
/// and nothing of Ply's own would take the key first (a mode or overlay,
/// a pending key group, a binding for Esc). Then it dismisses the newest
/// and never reaches the pane: that pane may be Claude Code, where Esc
/// stops the work.
#[derive(Debug, Clone, Copy, Default)]
pub struct EscContext {
    /// The key is Esc with no modifiers.
    pub plain_esc: bool,
    /// The window is at the terminal: no copy mode, search, palette,
    /// finder, help, rename or confirm.
    pub at_terminal: bool,
    /// A key group (⌘p, ⌘g …) or a sticky mode is waiting for a key.
    pub key_group: bool,
    /// The key hint is held up (Esc closes it).
    pub hint_held: bool,
    /// The keymap binds a plain Esc at the top level.
    pub bound: bool,
    pub toasts_showing: bool,
}

pub fn esc_dismisses(c: EscContext) -> bool {
    c.plain_esc && c.toasts_showing && c.at_terminal && !c.key_group && !c.hint_held && !c.bound
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(pane: u64, kind: NoticeKind) -> Notice {
        Notice {
            session: "work".into(),
            tab: 1,
            tab_name: "signals".into(),
            pane: PaneId(pane),
            pane_index: 1,
            pane_name: String::new(),
            kind,
        }
    }

    fn done(pane: u64, exit: i32) -> Notice {
        notice(
            pane,
            NoticeKind::Done {
                exit: Some(exit),
                secs: 252,
                cmd: "cargo test".into(),
            },
        )
    }

    fn panes(t: &Toasts) -> Vec<u64> {
        t.shown().map(|t| t.pane.0).collect()
    }

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn a_toast_says_what_the_banner_said_tinted_by_kind() {
        let mut t = Toasts::new();
        let now = Instant::now();
        assert!(t.push(&done(1, 2), ToastMode::Stay, true, now));
        let shown: Vec<_> = t.shown().collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].text.title, "signals failed (exit 2)");
        assert_eq!(shown[0].text.place, "work · signals · pane 1");
        assert_eq!(shown[0].text.body, "cargo test · ran 4m 12s");
        assert_eq!(shown[0].tone, Tone::Failed);
        assert_eq!(Tone::of(&done(1, 0).kind), Tone::Done);
        assert_eq!(
            Tone::of(&NoticeKind::Quiet {
                process: "claude".into(),
                secs: 3
            }),
            Tone::Done
        );
        assert_eq!(
            Tone::of(&NoticeKind::Attention {
                title: String::new(),
                body: String::new()
            }),
            Tone::Attention
        );
    }

    /// `Stay`: no deadline at all, so the event loop never wakes for it.
    #[test]
    fn a_staying_toast_has_no_deadline() {
        let mut t = Toasts::new();
        let now = Instant::now();
        assert_eq!(t.due(), None, "empty: nothing to wake for");
        t.push(&done(1, 0), ToastMode::Stay, true, now);
        assert_eq!(t.due(), None);
        assert!(!t.tick(now + Duration::from_secs(3600)));
        assert_eq!(panes(&t), [1]);
    }

    #[test]
    fn a_toast_and_a_notice_a_day_old_go_and_newer_ones_stay() {
        let mut t = Toasts::new();
        let t0 = Instant::now();
        let hour = 3600 * S;
        let early = t0
            .checked_sub(2 * hour)
            .expect("the clock has run two hours");
        t.push(&done(1, 0), ToastMode::Stay, true, early);
        t.push(&done(2, 0), ToastMode::Stay, false, t0 + 20 * hour);
        t.remember(PaneId(3));
        let day = crate::age::UNUSED_FOR;
        t.sweep(t0 + day - hour);
        assert_eq!(
            panes(&t),
            Vec::<u64>::new(),
            "1, a day and an hour old, went"
        );
        assert_eq!(t.toasts.len(), 1, "2 waits, 3 h old");
        assert_eq!(t.go_back(t0), Some(PaneId(3)), "remembered 23 h ago");
        t.sweep(t0 + 2 * day);
        assert!(t.toasts.is_empty());
        assert_eq!(t.go_back(t0 + 2 * day), None);
    }

    #[test]
    fn a_timed_toast_goes_at_its_deadline() {
        let mut t = Toasts::new();
        let t0 = Instant::now();
        let mode = ToastMode::Seconds(8);
        t.push(&done(1, 0), mode, true, t0);
        t.push(&done(2, 0), mode, true, t0 + 2 * S);
        assert_eq!(t.due(), Some(t0 + 8 * S), "the earliest");
        assert!(!t.tick(t0 + 8 * S - Duration::from_millis(1)));
        assert!(t.tick(t0 + 8 * S));
        assert_eq!(panes(&t), [2]);
        assert_eq!(t.due(), Some(t0 + 10 * S));
        assert!(t.tick(t0 + 10 * S));
        assert!(!t.showing());
        assert_eq!(t.due(), None, "empty again: no wake-up");
    }

    /// One per pane, the newer replacing the older; a fourth pane pushes
    /// nothing out (3.27 dropped the oldest, unread): every one is kept
    /// up to `MAX_KEPT`, and only past that does the oldest go.
    #[test]
    fn a_newer_notice_from_a_pane_replaces_its_toast_and_none_is_pushed_out() {
        let mut t = Toasts::new();
        let now = Instant::now();
        for p in [1, 2, 3] {
            t.push(&done(p, 0), ToastMode::Stay, true, now);
        }
        assert_eq!(panes(&t), [3, 2, 1], "newest on top");
        // Pane 1 again: its toast is replaced, and is now the newest.
        t.push(&done(1, 1), ToastMode::Stay, true, now);
        assert_eq!(panes(&t), [1, 3, 2]);
        assert_eq!(t.shown().next().unwrap().tone, Tone::Failed);
        // A fourth pane, a fifth: all kept.
        t.push(&done(4, 0), ToastMode::Stay, true, now);
        t.push(&done(5, 0), ToastMode::Stay, true, now);
        assert_eq!(panes(&t), [5, 4, 1, 3, 2]);
        // Only a window told of more panes than `MAX_KEPT` loses one.
        for p in 100..100 + MAX_KEPT as u64 {
            t.push(&done(p, 0), ToastMode::Stay, true, now);
        }
        assert_eq!(t.shown().count(), MAX_KEPT);
        assert_eq!(panes(&t).last(), Some(&100));
    }

    #[test]
    fn a_toast_goes_when_its_pane_is_seen_clicked_or_on_esc() {
        let mut t = Toasts::new();
        let now = Instant::now();
        for p in [1, 2, 3] {
            t.push(&done(p, 0), ToastMode::Stay, true, now);
        }
        assert!(!t.seen(|p| p == PaneId(9)));
        assert!(t.seen(|p| p == PaneId(2)));
        assert_eq!(panes(&t), [3, 1]);
        assert!(t.dismiss(PaneId(3)));
        assert!(!t.dismiss(PaneId(3)));
        assert_eq!(panes(&t), [1]);
        t.push(&done(5, 0), ToastMode::Stay, true, now);
        assert!(t.dismiss_newest(), "Esc takes the newest");
        assert_eq!(panes(&t), [1]);
        t.push(&done(6, 0), ToastMode::Stay, true, now);
        assert!(t.dismiss_all(), "the hint line clicked takes every one");
        assert!(!t.showing());
        assert!(!t.dismiss_all());
        assert!(!t.dismiss_newest());
    }

    /// One Esc, one toast: the newest, so the one under it is on top
    /// for the next press. A waiting toast is no Esc's (no keys reach a
    /// window in the background, and the next one shown is not it).
    #[test]
    fn one_esc_takes_one_toast_the_newest() {
        let mut t = Toasts::new();
        let now = Instant::now();
        t.push(&done(9, 0), ToastMode::Stay, false, now);
        for p in [1, 2, 3, 4] {
            t.push(&done(p, 0), ToastMode::Stay, true, now);
        }
        assert_eq!(panes(&t), [4, 3, 2, 1]);
        assert!(t.dismiss_newest());
        assert_eq!(panes(&t), [3, 2, 1]);
        assert!(t.dismiss_newest());
        assert_eq!(panes(&t), [2, 1]);
        assert!(t.dismiss_newest() && t.dismiss_newest());
        assert!(!t.showing());
        assert!(!t.dismiss_newest(), "only the waiting one is left");
        assert!(t.back_in_front(ToastMode::Stay, |_| false, now));
        assert_eq!(panes(&t), [9]);
    }

    /// The user's report: toasts went without being dismissed. A toast
    /// stays through everything but Esc, a click, or arriving on its tab:
    /// going to other tabs, the window losing and regaining the
    /// keyboard, notices from other panes, and the source pane busy and
    /// quiet again (a newer notice from it replaces its toast; output in
    /// between never reaches `Toasts`, and plyd only drops a mark when a
    /// focused window shows the pane or the pane is gone). The window
    /// calls `seen` with the tab it shows after every layout, and
    /// `back_in_front` on every focus-in; here they are called the same
    /// way.
    #[test]
    fn a_toast_stays_until_dismissed_or_its_tab_is_visited() {
        let mut t = Toasts::new();
        let now = Instant::now();
        let stay = ToastMode::Stay;
        let tab = |panes: &'static [u64]| move |p: PaneId| panes.contains(&p.0);
        // On tab A (pane 1); Claude Code in tabs B (5) and C (7, 8).
        t.push(&done(5, 0), stay, true, now);
        t.push(&done(7, 0), stay, true, now);
        assert_eq!(panes(&t), [7, 5]);
        // To tab D and back to A: neither is theirs.
        assert!(!t.seen(tab(&[9])));
        assert!(!t.seen(tab(&[1])));
        // Plyterm in the background and in front again, still on A.
        assert!(!t.back_in_front(stay, tab(&[1]), now + 60 * S));
        assert_eq!(panes(&t), [7, 5]);
        // Another pane's notice stacks; nothing is pushed out.
        for p in [11, 12, 13] {
            t.push(&done(p, 0), stay, true, now);
        }
        assert_eq!(panes(&t), [13, 12, 11, 7, 5]);
        // Pane 5 busy again and quiet again: its toast is replaced.
        let quiet = notice(
            5,
            NoticeKind::Quiet {
                process: "claude".into(),
                secs: 90,
            },
        );
        t.push(&quiet, stay, true, now);
        assert_eq!(panes(&t), [5, 13, 12, 11, 7]);
        assert_eq!(t.shown().next().unwrap().text.title, "signals went quiet");
        // Hours on: nothing timed it out.
        assert!(!t.tick(now + 10 * 3600 * S));
        // Arriving on tab C takes its toasts, pane 8's had there been
        // one too: the tab, not only the pane in front.
        assert!(t.seen(tab(&[7, 8])));
        assert_eq!(panes(&t), [5, 13, 12, 11]);
    }

    /// In the background a notice waits. Back in front on its tab, the
    /// user is looking at it: it goes, never shown. Back on another
    /// tab, it shows; and arriving on its tab later takes it.
    #[test]
    fn a_notice_that_waited_for_the_tab_now_shown_is_dropped() {
        let mut t = Toasts::new();
        let now = Instant::now();
        let stay = ToastMode::Stay;
        t.push(&done(1, 0), stay, false, now);
        t.push(&done(5, 0), stay, false, now);
        assert!(!t.showing());
        assert!(t.back_in_front(stay, |p| p == PaneId(1) || p == PaneId(2), now));
        assert_eq!(panes(&t), [5], "pane 1's tab is on screen: dropped");
        // A toast that was up for the tab is taken too.
        t.push(&done(2, 0), stay, true, now);
        assert!(t.back_in_front(stay, |p| p == PaneId(2), now));
        assert_eq!(panes(&t), [5]);
        assert!(!t.back_in_front(stay, |_| false, now), "nothing changed");
    }

    /// In the background a notice waits; it shows when the window is in
    /// front again, its seconds counted from then. Esc in between (it
    /// can't happen: no keys come to a window in the background) would
    /// leave it waiting.
    #[test]
    fn a_toast_that_came_in_the_background_shows_on_focus_in() {
        let mut t = Toasts::new();
        let t0 = Instant::now();
        let mode = ToastMode::Seconds(8);
        let elsewhere = |_: PaneId| false;
        assert!(!t.push(&done(1, 0), mode, false, t0), "nothing to draw");
        assert!(!t.showing());
        assert_eq!(t.due(), None, "no clock while it waits");
        assert!(!t.tick(t0 + 3600 * S));
        assert!(!t.dismiss_all());
        assert!(!t.dismiss_newest());
        // Back an hour later: up for 8 s from then.
        let back = t0 + 3600 * S;
        assert!(t.back_in_front(mode, elsewhere, back));
        assert_eq!(panes(&t), [1]);
        assert_eq!(t.due(), Some(back + 8 * S));
        assert!(
            !t.back_in_front(mode, elsewhere, back),
            "nothing more waited"
        );
        assert!(t.tick(back + 8 * S));
        // The queue keeps every pane's, like the stack.
        for p in 1..=5 {
            t.push(&done(p, 0), ToastMode::Stay, false, t0);
        }
        t.back_in_front(ToastMode::Stay, elsewhere, back);
        assert_eq!(panes(&t), [5, 4, 3, 2, 1]);
        assert_eq!(t.due(), None);
        // `toast = "off"` takes waiting ones too.
        t.push(&done(6, 0), ToastMode::Stay, false, t0);
        assert!(t.clear());
        assert!(!t.back_in_front(ToastMode::Stay, elsewhere, back));
    }

    #[test]
    fn toasts_off_puts_nothing_up() {
        let mut t = Toasts::new();
        assert!(!t.push(&done(1, 0), ToastMode::Off, true, Instant::now()));
        assert!(!t.showing());
    }

    /// `last notice` goes to the newest notice's pane, then walks back
    /// one per press, round again after the oldest; a pause starts it
    /// at the newest again, and so does a new notice.
    #[test]
    fn last_notice_walks_back_through_the_kept_notices() {
        let mut t = Toasts::new();
        let t0 = Instant::now();
        assert_eq!(t.go_back(t0), None, "none yet: nothing happens");
        for p in [1, 2, 3, 2] {
            t.remember(PaneId(p));
        }
        let mut at = t0;
        let mut walk = Vec::new();
        for _ in 0..4 {
            walk.push(t.go_back(at).unwrap().0);
            at += S;
        }
        assert_eq!(walk, [2, 3, 1, 2], "each pane once, newest first");
        assert_eq!(t.go_back(at + WALK_WINDOW).unwrap().0, 2, "a pause");
        assert_eq!(t.go_back(at + WALK_WINDOW + S).unwrap().0, 3);
        t.remember(PaneId(7));
        assert_eq!(t.go_back(at + WALK_WINDOW + 2 * S).unwrap().0, 7);
        // Only the last ten are kept.
        for p in 100..120 {
            t.remember(PaneId(p));
        }
        let mut seen = Vec::new();
        for i in 0..=MAX_RECENT {
            seen.push(t.go_back(at + 100 * S + i as u32 * S).unwrap().0);
        }
        assert_eq!(seen[0], 119);
        assert_eq!(seen[MAX_RECENT - 1], 110);
        assert_eq!(seen[MAX_RECENT], 119, "round again");
    }

    fn esc() -> EscContext {
        EscContext {
            plain_esc: true,
            at_terminal: true,
            toasts_showing: true,
            ..Default::default()
        }
    }

    #[test]
    fn esc_is_the_toasts_only_when_nothing_else_takes_it() {
        assert!(esc_dismisses(esc()));
        let no = [
            EscContext {
                toasts_showing: false,
                ..esc()
            },
            EscContext {
                plain_esc: false,
                ..esc()
            },
            // Copy mode, help, the palette, a confirm: their Esc.
            EscContext {
                at_terminal: false,
                ..esc()
            },
            // A pending ⌘p / ⌘g group: Esc backs out of it.
            EscContext {
                key_group: true,
                ..esc()
            },
            EscContext {
                hint_held: true,
                ..esc()
            },
            EscContext {
                bound: true,
                ..esc()
            },
        ];
        for c in no {
            assert!(!esc_dismisses(c), "{c:?}");
        }
    }

    /// The pane is sent no Esc for a press that took a toast down, one
    /// press per toast, and is sent the next one once none is up: the
    /// window's key path, with the gate and the encoder it uses, against
    /// a recording pane.
    #[test]
    fn the_pane_gets_no_esc_for_a_dismissal_and_gets_the_next() {
        use winit::keyboard::{Key, ModifiersState, NamedKey};
        let mut t = Toasts::new();
        let now = Instant::now();
        t.push(&done(1, 0), ToastMode::Stay, true, now);
        t.push(&done(2, 0), ToastMode::Stay, true, now);
        let mut pane: Vec<u8> = Vec::new();
        let press = |t: &mut Toasts, pane: &mut Vec<u8>| {
            let c = EscContext {
                toasts_showing: t.showing(),
                ..esc()
            };
            if esc_dismisses(c) {
                t.dismiss_newest();
                return;
            }
            let bytes = crate::input_map::translate_logical(
                &Key::Named(NamedKey::Escape),
                ModifiersState::empty(),
                Default::default(),
            )
            .expect("Esc encodes");
            pane.extend(bytes);
        };
        press(&mut t, &mut pane);
        assert!(pane.is_empty(), "the dismissing Esc never reached the pane");
        assert_eq!(panes(&t), [1], "one press, the newest toast");
        press(&mut t, &mut pane);
        assert!(pane.is_empty());
        assert!(!t.showing());
        press(&mut t, &mut pane);
        assert_eq!(pane, b"\x1b", "the next Esc is the pane's");
    }
}
