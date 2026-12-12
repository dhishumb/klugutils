//! Toasts: a notice (`ServerMsg::Notice`) drawn by the window itself,
//! top right over the panes, instead of asking macOS for a banner. The
//! banner proved unreliable on the user's Mac (permission allowed, and
//! still nothing showed); a toast is Ply's own and always shows.
//!
//! A toast stays until Esc, a click on it (which goes to its pane), a
//! visit to its pane, or three newer ones push it out; `[notify] toast =
//! <seconds>` also takes it down after that long. One per pane: a newer
//! notice from a pane replaces its toast. A notice that arrives while
//! Plyterm is in the background waits, and shows (its seconds counted)
//! once the window has the keyboard again (`focus_in`).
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

/// Toasts up at once, waiting ones included; a fourth pushes out the
/// oldest.
pub const MAX_SHOWN: usize = 3;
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
    /// once.
    recent: VecDeque<PaneId>,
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
        self.recent.retain(|p| *p != pane);
        self.recent.push_front(pane);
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
        while self.toasts.len() >= MAX_SHOWN {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            pane: n.pane,
            text: crate::notify::text(n),
            tone: Tone::of(&n.kind),
            state: if focused {
                State::Showing {
                    until: until(mode, now),
                }
            } else {
                State::Waiting
            },
        });
        focused
    }

    /// The window is in front again: what waited shows, its seconds
    /// counted from now. Returns whether the screen changed.
    pub fn focus_in(&mut self, mode: ToastMode, now: Instant) -> bool {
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

    /// The user is looking at these panes now: their toasts have done
    /// their job. Returns whether any went.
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

    /// Esc: every toast on screen goes. Returns whether any did.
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
        self.recent.get(at).copied()
    }
}

/// Is a plain Esc the toasts' to take: only when the window shows one
/// and nothing of Ply's own would take the key first (a mode or overlay,
/// a pending key group, a binding for Esc). Then it dismisses them and
/// never reaches the pane: that pane may be Claude Code, where Esc stops
/// the work.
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

    #[test]
    fn a_newer_notice_from_a_pane_replaces_its_toast_and_three_is_the_most() {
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
        // A fourth pane pushes out the oldest.
        t.push(&done(4, 0), ToastMode::Stay, true, now);
        assert_eq!(panes(&t), [4, 1, 3]);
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
        assert!(t.dismiss_all(), "Esc takes every one");
        assert!(!t.showing());
        assert!(!t.dismiss_all());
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
        assert!(!t.push(&done(1, 0), mode, false, t0), "nothing to draw");
        assert!(!t.showing());
        assert_eq!(t.due(), None, "no clock while it waits");
        assert!(!t.tick(t0 + 3600 * S));
        assert!(!t.dismiss_all());
        // Back an hour later: up for 8 s from then.
        let back = t0 + 3600 * S;
        assert!(t.focus_in(mode, back));
        assert_eq!(panes(&t), [1]);
        assert_eq!(t.due(), Some(back + 8 * S));
        assert!(!t.focus_in(mode, back), "nothing more waited");
        assert!(t.tick(back + 8 * S));
        // The queue is capped like the stack.
        for p in 1..=5 {
            t.push(&done(p, 0), ToastMode::Stay, false, t0);
        }
        t.focus_in(ToastMode::Stay, back);
        assert_eq!(panes(&t), [5, 4, 3]);
        assert_eq!(t.due(), None);
        // `toast = "off"` takes waiting ones too.
        t.push(&done(6, 0), ToastMode::Stay, false, t0);
        assert!(t.clear());
        assert!(!t.focus_in(ToastMode::Stay, back));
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

    /// The pane is sent no Esc for the press that took the toasts down,
    /// and is sent the next one: the window's key path, with the gate
    /// and the encoder it uses, against a recording pane.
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
                t.dismiss_all();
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
        assert!(!t.showing(), "both toasts went in one press");
        press(&mut t, &mut pane);
        assert_eq!(pane, b"\x1b", "the next Esc is the pane's");
    }
}
