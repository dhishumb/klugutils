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
//!   don't each put up the same banner. For a finished command only when
//!   it ran `[notify] min_seconds`; for the bell and notifications always,
//!   but at most once per `ATTENTION_EVERY` per pane: a program ringing
//!   the bell in a loop must not flood the desktop.
//!
//! "Looking at" is a window with the keyboard focus showing the pane: in
//! its current tab, not hidden behind a zoom or a closed floating layer.
//! Another tab, another session, or Ply's window in the background all
//! count as not looking.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ply_protocol::{Mark, NoticeKind, PaneId, PaneMark};
use tokio::sync::broadcast;

/// The bell or a notification from one pane reaches the desktop at most
/// this often; marks are not limited.
const ATTENTION_EVERY: Duration = Duration::from_secs(10);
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
        }
    }
}

/// What one `Happened` becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub mark: Option<Mark>,
    pub desktop: bool,
}

/// The rule, apart from the state it needs: `seen` is whether a focused
/// window shows the pane, `attention_due` whether this pane's last
/// attention notice is at least `ATTENTION_EVERY` ago.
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
            desktop: cfg.desktop && *ms >= cfg.min_seconds.saturating_mul(1000),
        },
        Happened::Bell | Happened::Message { .. } => Verdict {
            mark: Some(Mark::Attention),
            desktop: cfg.desktop && attention_due,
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

/// The daemon-wide half: marks, which windows have focus, and the bus to
/// the connections. Plain mutexes, never held across an await, and never
/// taken around a session lock, so they sit outside the mux / session
/// lock order.
pub struct Notices {
    marks: Mutex<HashMap<PaneId, Mark>>,
    /// Attached windows by connection, in the order they came, and
    /// whether each has the keyboard focus.
    windows: Mutex<BTreeMap<u64, bool>>,
    last_attention: Mutex<HashMap<PaneId, Instant>>,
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
        lock(&self.windows).entry(conn).or_insert(false);
    }

    pub fn window_gone(&self, conn: u64) {
        lock(&self.windows).remove(&conn);
    }

    pub fn set_focus(&self, conn: u64, focused: bool) {
        let mut w = lock(&self.windows);
        if let Some(f) = w.get_mut(&conn) {
            *f = focused;
        }
    }

    pub fn is_focused(&self, conn: u64) -> bool {
        lock(&self.windows).get(&conn).copied().unwrap_or(false)
    }

    /// The one window a desktop notice goes to: the focused one, else
    /// the first still attached. `None` with no window open.
    pub fn lead(&self) -> Option<u64> {
        let w = lock(&self.windows);
        w.iter()
            .find(|(_, f)| **f)
            .or_else(|| w.iter().next())
            .map(|(c, _)| *c)
    }

    /// Whether `pane` may send an attention notice to the desktop now;
    /// if so, the clock starts again.
    pub fn attention_due(&self, pane: PaneId, now: Instant) -> bool {
        let mut last = lock(&self.last_attention);
        match last.get(&pane) {
            Some(t) if now.duration_since(*t) < ATTENTION_EVERY => false,
            _ => {
                last.insert(pane, now);
                true
            }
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
        let mut last = lock(&self.last_attention);
        for p in panes {
            last.remove(p);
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
        let quiet = ply_config::Notify {
            desktop: false,
            ..cfg()
        };
        let v = decide(&quiet, &done(1, 600), false, true);
        assert_eq!((v.mark, v.desktop), (Some(Mark::Failed), false));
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
