//! Finished-task notices: what the daemon does when a command finishes,
//! or a program rings the bell or sends a notification, in a pane nobody
//! is looking at.
//!
//! Every pane's own term reports these (`ply_term::Notice`, and its bell
//! count); the pane's reader publishes them on its session's bus and the
//! session's supervisor decides here what they become. It has to be the
//! daemon: it is the one place that sees every session, attached or not,
//! and every window — one GUI process per window, any number of them.
//!
//! - A **mark** on the pane (`Mark`), kept here, across every session,
//!   until a focused window shows the pane. Windows get the whole set
//!   (`ServerMsg::Marks`) whenever it changes and draw them on tabs and
//!   sessions.
//! - A **desktop notice** (`ServerMsg::Notice`), sent to one window only
//!   — the focused one, else the first to attach — so several windows
//!   don't each put up the same banner. That window shows it as its own
//!   toast, a macOS / notify-send banner, or both (`ply-gui`'s
//!   `notify::deliver`); it is sent while either is on
//!   (`Notify::notices`). For a finished command only when
//!   it ran `[notify] min_seconds`; for the bell and notifications always,
//!   but at most once per `ATTENTION_EVERY` per pane: a program ringing
//!   the bell in a loop must not flood the desktop.
//!
//! "Looking at" is a window with the keyboard focus showing the pane: in
//! its current tab, not hidden behind a zoom or a closed floating layer.
//! Another tab, another session, or Ply's window in the background all
//! count as not looking.
//!
//! A program that says nothing when it is done (Claude Code between
//! turns, a REPL, a TUI) is caught going **quiet** (`Activity`), the way
//! tmux's monitor-silence does: it printed for at least `min_seconds`
//! with no pause longer than `[notify] quiet_seconds`, and has now
//! printed nothing for `quiet_seconds`. What the pane prints within
//! `ECHO` of a keystroke sent to it is the program answering the user,
//! not working, and doesn't count. The session's existing half-second
//! tick asks each pane; the reader only stamps times. A shell at its
//! prompt is skipped (its commands report `Done`), and so is a quiet
//! that a `Done` just explained.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ply_protocol::{Mark, NoticeKind, PaneId, PaneMark};
use tokio::sync::broadcast;

/// The bell or a notification from one pane reaches the desktop at most
/// this often; marks are not limited.
const ATTENTION_EVERY: Duration = Duration::from_secs(10);
/// A pane that goes quiet reaches the desktop at most this often: a
/// program that alternates bursts and pauses must not flood it. Marks
/// are not limited.
const QUIET_EVERY: Duration = Duration::from_secs(30);
/// Output this soon after a keystroke sent to the pane is the program
/// answering it (echo, a redraw), not work: it neither starts nor
/// extends a busy stretch.
pub const ECHO: Duration = Duration::from_secs(1);
/// `[notify]` is re-read at most this often (it is read per notice, and
/// a bell can come per keystroke).
const CONFIG_TTL: Duration = Duration::from_secs(2);

/// What a pane's term reported, as the supervisor hands it over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    Done {
        exit: Option<i32>,
        ms: u64,
        cmd: Option<String>,
    },
    Bell,
    Message {
        title: String,
        body: String,
    },
    /// A program other than the shell at its prompt was busy for `ms`
    /// and has gone quiet (`Activity`).
    Quiet {
        process: Option<String>,
        ms: u64,
    },
}

impl From<ply_term::Notice> for Happened {
    fn from(n: ply_term::Notice) -> Self {
        match n {
            ply_term::Notice::Done { exit, ms, cmd } => Happened::Done { exit, ms, cmd },
            ply_term::Notice::Message { title, body } => Happened::Message { title, body },
        }
    }
}

impl Happened {
    pub fn kind(&self) -> NoticeKind {
        match self {
            Happened::Done { exit, ms, cmd } => NoticeKind::Done {
                exit: *exit,
                secs: ms / 1000,
                cmd: cmd.clone().unwrap_or_default(),
            },
            Happened::Bell => NoticeKind::Attention {
                title: String::new(),
                body: String::new(),
            },
            Happened::Message { title, body } => NoticeKind::Attention {
                title: title.clone(),
                body: body.clone(),
            },
            Happened::Quiet { process, ms } => NoticeKind::Quiet {
                process: process.clone().unwrap_or_default(),
                secs: ms / 1000,
            },
        }
    }
}

/// One pane's output and input times, for telling when a busy program
/// has gone quiet. The PTY reader stamps `output` per chunk it reads
/// and `Pane::write_input` stamps `input`: one clock read and a few
/// comparisons, never per byte. The session's tick calls `check`.
#[derive(Debug, Clone)]
pub struct Activity {
    last_in: Option<Instant>,
    /// The last output that counted (not within `ECHO` of input).
    last_out: Option<Instant>,
    /// Where the current busy stretch began: counted output with no gap
    /// longer than `gap` since. `None` between stretches.
    run_start: Option<Instant>,
    last_done: Option<Instant>,
    /// `quiet_seconds` as `check` last saw it: what separates two
    /// stretches.
    gap: Duration,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            last_in: None,
            last_out: None,
            run_start: None,
            last_done: None,
            gap: Duration::from_secs(ply_config::Notify::default().quiet_seconds),
        }
    }
}

impl Activity {
    /// Something was written to the pane (a key, a paste, a focus
    /// report).
    pub fn input(&mut self, now: Instant) {
        self.last_in = Some(now);
    }

    /// The pane printed something.
    pub fn output(&mut self, now: Instant) {
        if self
            .last_in
            .is_some_and(|t| now.saturating_duration_since(t) < ECHO)
        {
            return;
        }
        let after_gap = self
            .last_out
            .is_none_or(|t| now.saturating_duration_since(t) > self.gap);
        if after_gap || self.run_start.is_none() {
            self.run_start = Some(now);
        }
        self.last_out = Some(now);
    }

    /// The shell reported a finished command (`Happened::Done`).
    pub fn done(&mut self, now: Instant) {
        self.last_done = Some(now);
    }

    /// A busy stretch is open, so `check` has something to decide.
    pub fn pending(&self) -> bool {
        self.run_start.is_some()
    }

    /// Whether the stretch that was open has ended in quiet, and if it
    /// should be told: how long it ran. A stretch ends (told or not)
    /// once nothing has counted for `quiet`, so it is told at most once
    /// and the pane has to be busy again for another.
    pub fn check(&mut self, now: Instant, cfg: &ply_config::Notify) -> Option<Duration> {
        let quiet = Duration::from_secs(cfg.quiet_seconds);
        if !quiet.is_zero() {
            self.gap = quiet;
        }
        let (start, last) = (self.run_start?, self.last_out?);
        if !cfg.enabled || quiet.is_zero() {
            self.run_start = None;
            return None;
        }
        if now.saturating_duration_since(last) < quiet {
            return None;
        }
        self.run_start = None;
        let ran = last.saturating_duration_since(start);
        if ran < Duration::from_secs(cfg.min_seconds) {
            return None;
        }
        // The shell said a command finished as this went quiet: that
        // notice is the one.
        if self.last_done.is_some_and(|d| d + quiet >= last) {
            return None;
        }
        Some(ran)
    }
}

/// What one `Happened` becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub mark: Option<Mark>,
    /// Send the window a `ServerMsg::Notice` (a banner, a toast or both).
    pub desktop: bool,
}

/// The rule, apart from the state it needs: `seen` is whether a focused
/// window shows the pane, `attention_due` whether this pane's last
/// notice of the same sort is far enough back (`Notices::due`).
pub fn decide(
    cfg: &ply_config::Notify,
    what: &Happened,
    seen: bool,
    attention_due: bool,
) -> Verdict {
    if !cfg.enabled || seen {
        return Verdict {
            mark: None,
            desktop: false,
        };
    }
    match what {
        Happened::Done { exit, ms, .. } => Verdict {
            // A shell that gives no status gets the benefit of the doubt.
            mark: Some(if matches!(exit, Some(c) if *c != 0) {
                Mark::Failed
            } else {
                Mark::Done
            }),
            desktop: cfg.notices() && *ms >= cfg.min_seconds.saturating_mul(1000),
        },
        Happened::Bell | Happened::Message { .. } => Verdict {
            mark: Some(Mark::Attention),
            desktop: cfg.notices() && attention_due,
        },
        // `Activity` only reports a stretch past `min_seconds`.
        Happened::Quiet { .. } => Verdict {
            mark: Some(Mark::Done),
            desktop: cfg.notices() && attention_due,
        },
    }
}

/// What `Notices` tells the connections.
#[derive(Debug, Clone)]
pub enum Push {
    /// The marks changed; every window wants the new set.
    Marks,
    /// For window `to` only: put this on the desktop.
    Desktop {
        to: u64,
        notice: ply_protocol::Notice,
    },
}

/// One attached window, as `Notices` keeps it.
#[derive(Clone, Copy, Debug, Default)]
struct Win {
    focused: bool,
    /// Unix ms it last gained the keyboard focus; 0 for never.
    focused_at: u64,
    /// The pane its peek shows (`ClientMsg::Peek`): looked at as the
    /// panes of its tab are, while the window has the focus. Gone with
    /// the window, never saved.
    peek: Option<PaneId>,
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The daemon-wide half: marks, which windows have focus, and the bus to
/// the connections. Plain mutexes, never held across an await, and never
/// taken around a session lock, so they sit outside the mux / session
/// lock order.
pub struct Notices {
    marks: Mutex<HashMap<PaneId, Mark>>,
    /// Attached windows by connection, in the order they came, whether
    /// each has the keyboard focus, and when it last gained it.
    windows: Mutex<BTreeMap<u64, Win>>,
    last_attention: Mutex<HashMap<PaneId, Instant>>,
    last_quiet: Mutex<HashMap<PaneId, Instant>>,
    config: Mutex<Option<(Instant, ply_config::Notify)>>,
    /// Used instead of the config file (tests).
    pinned: Option<ply_config::Notify>,
    tx: broadcast::Sender<Push>,
}

impl Default for Notices {
    fn default() -> Self {
        Self::new()
    }
}

impl Notices {
    pub fn new() -> Self {
        Self {
            marks: Mutex::new(HashMap::new()),
            windows: Mutex::new(BTreeMap::new()),
            last_attention: Mutex::new(HashMap::new()),
            last_quiet: Mutex::new(HashMap::new()),
            config: Mutex::new(None),
            pinned: None,
            tx: broadcast::channel(64).0,
        }
    }

    /// Never reads the config file: always `cfg`. For tests, which must
    /// not depend on the user's own `[notify]`.
    #[cfg(test)]
    pub fn pinned(cfg: ply_config::Notify) -> Self {
        Self {
            pinned: Some(cfg),
            ..Self::new()
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Push> {
        self.tx.subscribe()
    }

    /// `[notify]`, from the config file at most `CONFIG_TTL` old, so an
    /// edit (or the palette's `notify off`) applies within seconds
    /// without a restart.
    pub fn config(&self) -> ply_config::Notify {
        if let Some(cfg) = &self.pinned {
            return cfg.clone();
        }
        let mut slot = lock(&self.config);
        if let Some((at, cfg)) = slot.as_ref()
            && at.elapsed() < CONFIG_TTL
        {
            return cfg.clone();
        }
        let cfg = ply_config::load(&ply_config::default_path()).notify;
        *slot = Some((Instant::now(), cfg.clone()));
        cfg
    }

    /// A window attached (or re-attached); it starts unfocused until it
    /// says otherwise (`ClientMsg::WindowFocus`).
    pub fn window_attached(&self, conn: u64) {
        lock(&self.windows).entry(conn).or_default();
    }

    pub fn window_gone(&self, conn: u64) {
        lock(&self.windows).remove(&conn);
    }

    pub fn set_focus(&self, conn: u64, focused: bool) {
        self.set_focus_at(conn, focused, unix_ms());
    }

    /// `set_focus` at `now` (unix ms). Gaining the focus stamps the
    /// window past every other window's stamp, so the order holds when
    /// two changes land in one millisecond or the clock steps back.
    fn set_focus_at(&self, conn: u64, focused: bool, now: u64) {
        let mut w = lock(&self.windows);
        let latest = w.values().map(|x| x.focused_at).max().unwrap_or(0);
        if let Some(f) = w.get_mut(&conn) {
            f.focused = focused;
            if focused {
                f.focused_at = now.max(latest + 1);
            }
        }
    }

    pub fn is_focused(&self, conn: u64) -> bool {
        lock(&self.windows).get(&conn).is_some_and(|w| w.focused)
    }

    /// Window `conn`'s peek now shows `pane` (`None`: it closed).
    pub fn set_peek(&self, conn: u64, pane: Option<PaneId>) {
        if let Some(w) = lock(&self.windows).get_mut(&conn) {
            w.peek = pane;
        }
    }

    /// The pane window `conn` is looking at besides its tab, if it has
    /// the keyboard focus: its peek's. `None` while it is in the
    /// background, as its tab's panes are then not looked at either.
    pub fn peeked(&self, conn: u64) -> Option<PaneId> {
        lock(&self.windows)
            .get(&conn)
            .filter(|w| w.focused)
            .and_then(|w| w.peek)
    }

    /// When window `conn` last gained the keyboard focus (unix ms); 0
    /// for none since it attached, or no such window.
    /// `SessionInfo::focused_at` is the latest of a session's windows.
    pub fn focused_at(&self, conn: u64) -> u64 {
        lock(&self.windows).get(&conn).map_or(0, |w| w.focused_at)
    }

    /// The one window a desktop notice goes to: the focused one, else
    /// the first still attached. `None` with no window open.
    pub fn lead(&self) -> Option<u64> {
        let w = lock(&self.windows);
        w.iter()
            .find(|(_, f)| f.focused)
            .or_else(|| w.iter().next())
            .map(|(c, _)| *c)
    }

    /// Whether `pane` may send an attention notice to the desktop now;
    /// if so, the clock starts again.
    pub fn attention_due(&self, pane: PaneId, now: Instant) -> bool {
        due_in(&self.last_attention, ATTENTION_EVERY, pane, now)
    }

    /// `attention_due` for going quiet, on a clock of its own.
    pub fn quiet_due(&self, pane: PaneId, now: Instant) -> bool {
        due_in(&self.last_quiet, QUIET_EVERY, pane, now)
    }

    /// Whether `what` from `pane` may go to the desktop now, by its
    /// sort's rate limit; a finished command has none.
    pub fn due(&self, what: &Happened, pane: PaneId, now: Instant) -> bool {
        match what {
            Happened::Done { .. } => true,
            Happened::Bell | Happened::Message { .. } => self.attention_due(pane, now),
            Happened::Quiet { .. } => self.quiet_due(pane, now),
        }
    }

    pub fn set_mark(&self, pane: PaneId, mark: Mark) {
        let changed = lock(&self.marks).insert(pane, mark) != Some(mark);
        if changed {
            let _ = self.tx.send(Push::Marks);
        }
    }

    /// Clear the marks of `panes` (shown in a focused window, or gone).
    pub fn clear(&self, panes: &[PaneId]) {
        let changed = {
            let mut m = lock(&self.marks);
            let before = m.len();
            for p in panes {
                m.remove(p);
            }
            m.len() != before
        };
        if changed {
            let _ = self.tx.send(Push::Marks);
        }
        for map in [&self.last_attention, &self.last_quiet] {
            let mut last = lock(map);
            for p in panes {
                last.remove(p);
            }
        }
    }

    pub fn mark_of(&self, pane: PaneId) -> Option<Mark> {
        lock(&self.marks).get(&pane).copied()
    }

    /// Every mark, in pane order (a stable message).
    pub fn marks(&self) -> Vec<PaneMark> {
        let mut v: Vec<PaneMark> = lock(&self.marks)
            .iter()
            .map(|(pane, mark)| PaneMark {
                pane: *pane,
                mark: *mark,
            })
            .collect();
        v.sort_by_key(|m| m.pane);
        v
    }

    pub fn desktop(&self, to: u64, notice: ply_protocol::Notice) {
        let _ = self.tx.send(Push::Desktop { to, notice });
    }

    /// The slow sweep (`mux::sweep`): a pane's rate-limit stamp older than
    /// its limit says no more than no stamp at all (`due_in`), so it goes.
    /// A pane that is gone is cleared when it goes (`clear`); this catches
    /// any that went another way, and keeps both maps to the panes that
    /// spoke up recently. Marks are not touched: one stays until it is
    /// seen.
    pub fn sweep(&self, now: Instant) {
        for (map, every) in [
            (&self.last_attention, ATTENTION_EVERY),
            (&self.last_quiet, QUIET_EVERY),
        ] {
            let mut m = lock(map);
            m.retain(|_, t| now.saturating_duration_since(*t) < every);
            if m.is_empty() {
                m.shrink_to_fit();
            }
        }
    }

    /// Forget the marks of panes that are no longer anywhere (`live` is
    /// every pane of every session): the slow sweep's backstop for a pane
    /// that left without its exit being seen.
    pub fn keep_marks_of(&self, live: &std::collections::HashSet<PaneId>) {
        let gone: Vec<PaneId> = lock(&self.marks)
            .keys()
            .filter(|p| !live.contains(p))
            .copied()
            .collect();
        if !gone.is_empty() {
            self.clear(&gone);
        }
    }
}

/// Whether `pane`'s last entry in `last` is at least `every` ago; if
/// so, the clock starts again.
fn due_in(
    last: &Mutex<HashMap<PaneId, Instant>>,
    every: Duration,
    pane: PaneId,
    now: Instant,
) -> bool {
    let mut last = lock(last);
    match last.get(&pane) {
        Some(t) if now.saturating_duration_since(*t) < every => false,
        _ => {
            last.insert(pane, now);
            true
        }
    }
}

/// A poisoned lock means a panic elsewhere while it was held; the map is
/// still a map, and a notice is not worth taking the daemon down for.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A mark as the hot-swap manifest carries it (`HandoffPane::mark`).
pub fn mark_to_byte(m: Option<Mark>) -> u8 {
    match m {
        None => 0,
        Some(Mark::Done) => 1,
        Some(Mark::Failed) => 2,
        Some(Mark::Attention) => 3,
    }
}

pub fn mark_from_byte(b: u8) -> Option<Mark> {
    match b {
        1 => Some(Mark::Done),
        2 => Some(Mark::Failed),
        3 => Some(Mark::Attention),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ply_config::Notify {
        ply_config::Notify::default()
    }

    fn done(exit: i32, secs: u64) -> Happened {
        Happened::Done {
            exit: Some(exit),
            ms: secs * 1000,
            cmd: Some("cargo test".into()),
        }
    }

    #[test]
    fn a_command_nobody_watched_marks_and_a_long_one_goes_to_the_desktop() {
        let v = decide(&cfg(), &done(0, 9), false, true);
        assert_eq!(v.mark, Some(Mark::Done));
        assert!(!v.desktop, "9 s is under min_seconds = 10");
        let v = decide(&cfg(), &done(2, 10), false, true);
        assert_eq!(v.mark, Some(Mark::Failed));
        assert!(v.desktop, "10 s is min_seconds");
        // No status reported: done.
        let v = decide(
            &cfg(),
            &Happened::Done {
                exit: None,
                ms: 0,
                cmd: None,
            },
            false,
            true,
        );
        assert_eq!(v.mark, Some(Mark::Done));
    }

    #[test]
    fn the_pane_you_are_looking_at_gets_nothing() {
        for what in [done(1, 600), Happened::Bell] {
            let v = decide(&cfg(), &what, true, true);
            assert_eq!(
                v,
                Verdict {
                    mark: None,
                    desktop: false
                }
            );
        }
    }

    #[test]
    fn notify_off_and_desktop_off() {
        let off = ply_config::Notify {
            enabled: false,
            ..cfg()
        };
        assert_eq!(decide(&off, &done(1, 600), false, true).mark, None);
        assert!(!decide(&off, &Happened::Bell, false, true).desktop);
        // The desktop off still sends the window its notice, for the
        // toast; toasts off too, and nothing goes.
        let no_banner = ply_config::Notify {
            desktop: false,
            ..cfg()
        };
        let v = decide(&no_banner, &done(1, 600), false, true);
        assert_eq!((v.mark, v.desktop), (Some(Mark::Failed), true));
        let quiet = ply_config::Notify {
            desktop: false,
            toast: ply_config::ToastMode::Off,
            ..cfg()
        };
        let v = decide(&quiet, &done(1, 600), false, true);
        assert_eq!((v.mark, v.desktop), (Some(Mark::Failed), false));
        let toasts_off = ply_config::Notify {
            toast: ply_config::ToastMode::Off,
            ..cfg()
        };
        assert!(decide(&toasts_off, &done(1, 600), false, true).desktop);
        let zero = ply_config::Notify {
            min_seconds: 0,
            ..cfg()
        };
        assert!(decide(&zero, &done(0, 0), false, true).desktop);
    }

    #[test]
    fn attention_has_no_threshold_but_is_rate_limited_per_pane() {
        let msg = Happened::Message {
            title: "Claude Code".into(),
            body: "waiting for your input".into(),
        };
        let v = decide(&cfg(), &msg, false, true);
        assert_eq!((v.mark, v.desktop), (Some(Mark::Attention), true));
        assert!(!decide(&cfg(), &msg, false, false).desktop);
        let n = Notices::new();
        let t0 = Instant::now();
        assert!(n.attention_due(PaneId(1), t0));
        assert!(!n.attention_due(PaneId(1), t0 + Duration::from_secs(3)));
        assert!(n.attention_due(PaneId(2), t0), "per pane");
        assert!(n.attention_due(PaneId(1), t0 + ATTENTION_EVERY));
        // Looking at the pane starts it over.
        n.clear(&[PaneId(2)]);
        assert!(n.attention_due(PaneId(2), t0 + Duration::from_secs(1)));
    }

    #[test]
    fn marks_are_set_cleared_and_announced_only_on_change() {
        let n = Notices::new();
        let mut rx = n.subscribe();
        n.set_mark(PaneId(4), Mark::Failed);
        n.set_mark(PaneId(4), Mark::Failed);
        n.set_mark(PaneId(2), Mark::Attention);
        assert_eq!(
            n.marks(),
            vec![
                PaneMark {
                    pane: PaneId(2),
                    mark: Mark::Attention
                },
                PaneMark {
                    pane: PaneId(4),
                    mark: Mark::Failed
                }
            ]
        );
        n.clear(&[PaneId(9)]);
        n.clear(&[PaneId(4)]);
        assert_eq!(n.mark_of(PaneId(4)), None);
        let mut pushes = 0;
        while rx.try_recv().is_ok() {
            pushes += 1;
        }
        assert_eq!(pushes, 3, "set, set another, clear; repeats say nothing");
    }

    #[test]
    fn the_desktop_notice_goes_to_the_focused_window_else_the_first() {
        let n = Notices::new();
        assert_eq!(n.lead(), None);
        n.window_attached(7);
        n.window_attached(3);
        assert_eq!(n.lead(), Some(3));
        n.set_focus(7, true);
        assert_eq!(n.lead(), Some(7));
        assert!(n.is_focused(7) && !n.is_focused(3));
        n.window_gone(7);
        assert_eq!(n.lead(), Some(3));
        // Focus for a window that never attached is ignored.
        n.set_focus(99, true);
        assert_eq!(n.lead(), Some(3));
    }

    /// `SessionInfo::focused_at`'s source: a window that never had the
    /// focus says 0; the one that gained it last says the most, also
    /// when the clock gives both the same millisecond or steps back, and
    /// losing the focus (Pluck's panel coming up) keeps its stamp.
    #[test]
    fn the_window_focused_last_has_the_latest_stamp() {
        let n = Notices::new();
        n.window_attached(1);
        n.window_attached(2);
        assert_eq!((n.focused_at(1), n.focused_at(2)), (0, 0));
        n.set_focus_at(1, true, 5_000);
        n.set_focus_at(1, false, 5_000);
        n.set_focus_at(2, true, 5_000);
        let (one, two) = (n.focused_at(1), n.focused_at(2));
        assert_eq!(one, 5_000);
        assert!(two > one, "same millisecond: {one} {two}");
        n.set_focus_at(2, false, 6_000);
        assert_eq!(n.focused_at(2), two, "losing it keeps the stamp");
        n.set_focus_at(1, true, 1_000);
        assert!(n.focused_at(1) > two, "the clock stepped back");
        n.window_gone(1);
        assert_eq!(n.focused_at(1), 0);
        assert_eq!(n.focused_at(99), 0);
    }

    /// What a pane does at a moment, for `run`.
    #[derive(Clone, Copy)]
    enum Act {
        /// The program printed.
        Out,
        /// A key went in and the program echoed it 50 ms later.
        Key,
        Done,
    }

    /// Feed `acts` (milliseconds from the start) to an `Activity`, with
    /// the session's half-second tick checking it, up to `until_ms`.
    /// Returns when each stretch was told, and for how long it ran. The
    /// clock is made up: nothing sleeps.
    fn run(cfg: &ply_config::Notify, acts: &[(u64, Act)], until_ms: u64) -> Vec<(u64, u64)> {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut a = Activity::default();
        let mut told = Vec::new();
        let mut acts = acts.to_vec();
        acts.sort_by_key(|(ms, _)| *ms);
        let mut next = acts.into_iter().peekable();
        let mut tick = 0;
        while tick <= until_ms {
            while let Some((ms, act)) = next.next_if(|(ms, _)| *ms <= tick) {
                match act {
                    Act::Out => a.output(at(ms)),
                    Act::Key => {
                        a.input(at(ms));
                        a.output(at(ms + 50));
                    }
                    Act::Done => {
                        a.output(at(ms));
                        a.done(at(ms));
                    }
                }
            }
            // The tick asks only while a stretch is open, as the
            // session's does.
            if a.pending()
                && let Some(ran) = a.check(at(tick), cfg)
            {
                told.push((tick, ran.as_millis() as u64));
            }
            tick += 500;
        }
        told
    }

    /// Output every `every` ms from `from` to `to` inclusive.
    fn printing(from: u64, to: u64, every: u64) -> Vec<(u64, Act)> {
        (from..=to)
            .step_by(every as usize)
            .map(|ms| (ms, Act::Out))
            .collect()
    }

    #[test]
    fn a_program_busy_for_12s_then_quiet_for_5s_is_told_once() {
        let told = run(&cfg(), &printing(0, 12_000, 200), 60_000);
        assert_eq!(told, vec![(17_000, 12_000)], "5 s after the last output");
    }

    #[test]
    fn three_seconds_of_output_is_not_busy() {
        assert!(run(&cfg(), &printing(0, 3_000, 200), 60_000).is_empty());
        // Nor are bursts that keep stopping for longer than the window:
        // each is its own short stretch.
        let bursts: Vec<_> = [0, 8_000, 16_000, 24_000]
            .iter()
            .flat_map(|s| printing(*s, s + 2_000, 200))
            .collect();
        assert!(run(&cfg(), &bursts, 60_000).is_empty());
    }

    #[test]
    fn typing_and_its_echo_is_not_work() {
        // Typing for 30 s, a key every 300 ms, each echoed.
        let keys: Vec<_> = (0..=30_000).step_by(300).map(|ms| (ms, Act::Key)).collect();
        assert!(run(&cfg(), &keys, 60_000).is_empty());
        // Typing doesn't stretch a short burst into a busy one either:
        // 4 s of work, then 10 s of typing.
        let mut acts = printing(0, 4_000, 200);
        acts.extend((4_300..=14_000).step_by(300).map(|ms| (ms, Act::Key)));
        assert!(run(&cfg(), &acts, 60_000).is_empty());
        // But work that goes on past a keystroke's second still counts.
        let mut acts = vec![(0, Act::Key)];
        acts.extend(printing(1_000, 15_000, 200));
        assert_eq!(run(&cfg(), &acts, 60_000), vec![(20_000, 14_000)]);
    }

    #[test]
    fn each_busy_stretch_is_told_once_and_the_desktop_is_rate_limited() {
        let mut acts = printing(0, 12_000, 200);
        acts.extend(printing(20_000, 32_000, 200));
        let told = run(&cfg(), &acts, 60_000);
        assert_eq!(told, vec![(17_000, 12_000), (37_000, 12_000)]);
        // Both mark the tab; only the first goes to the desktop: the
        // second is 20 s after it, inside `QUIET_EVERY`.
        let n = Notices::pinned(cfg());
        let t0 = Instant::now();
        let mut verdicts = Vec::new();
        for (tick, ms) in &told {
            let what = Happened::Quiet {
                process: Some("claude".into()),
                ms: *ms,
            };
            let due = n.due(&what, PaneId(1), t0 + Duration::from_millis(*tick));
            verdicts.push(decide(&cfg(), &what, false, due));
        }
        assert_eq!(
            verdicts,
            vec![
                Verdict {
                    mark: Some(Mark::Done),
                    desktop: true
                },
                Verdict {
                    mark: Some(Mark::Done),
                    desktop: false
                },
            ]
        );
        assert!(n.quiet_due(PaneId(1), t0 + Duration::from_millis(17_000) + QUIET_EVERY));
        // Its own clock: a bell isn't held back by a quiet.
        assert!(n.attention_due(PaneId(1), t0 + Duration::from_secs(40)));
    }

    #[test]
    fn a_finished_command_explains_the_quiet() {
        // A command with shell integration: `Done` with its last output.
        let mut acts = printing(0, 12_000, 200);
        acts.push((12_100, Act::Done));
        assert!(run(&cfg(), &acts, 60_000).is_empty());
        // A `Done` well before the end (a command, then a program that
        // kept printing) explains nothing.
        let mut acts = vec![(0, Act::Done)];
        acts.extend(printing(200, 15_000, 200));
        assert_eq!(run(&cfg(), &acts, 60_000), vec![(20_000, 15_000)]);
    }

    #[test]
    fn quiet_seconds_zero_or_notify_off_tells_nothing() {
        let busy = printing(0, 12_000, 200);
        let zero = ply_config::Notify {
            quiet_seconds: 0,
            ..cfg()
        };
        assert!(run(&zero, &busy, 60_000).is_empty());
        let off = ply_config::Notify {
            enabled: false,
            ..cfg()
        };
        assert!(run(&off, &busy, 60_000).is_empty());
        // A longer window waits longer, and lets longer pauses through.
        let ten = ply_config::Notify {
            quiet_seconds: 10,
            ..cfg()
        };
        let mut acts = printing(0, 6_000, 200);
        acts.extend(printing(14_000, 20_000, 200));
        assert_eq!(run(&ten, &acts, 60_000), vec![(30_000, 20_000)]);
    }

    #[test]
    fn going_quiet_in_the_pane_you_are_looking_at_gets_nothing() {
        let what = Happened::Quiet {
            process: Some("claude".into()),
            ms: 12_000,
        };
        assert_eq!(
            decide(&cfg(), &what, true, true),
            Verdict {
                mark: None,
                desktop: false
            }
        );
        let quiet = ply_config::Notify {
            desktop: false,
            toast: ply_config::ToastMode::Off,
            ..cfg()
        };
        assert_eq!(
            decide(&quiet, &what, false, true),
            Verdict {
                mark: Some(Mark::Done),
                desktop: false
            }
        );
        assert_eq!(
            what.kind(),
            NoticeKind::Quiet {
                process: "claude".into(),
                secs: 12
            }
        );
    }

    #[test]
    fn marks_survive_the_manifest_byte() {
        for m in [
            None,
            Some(Mark::Done),
            Some(Mark::Failed),
            Some(Mark::Attention),
        ] {
            assert_eq!(mark_from_byte(mark_to_byte(m)), m);
        }
        assert_eq!(mark_from_byte(200), None);
    }
}
