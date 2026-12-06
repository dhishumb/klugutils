//! A hidden start (`ermine --hidden`): the browser without its window, for Pluck's text
//! search with Ermine closed ("cant it be done in a headless way? it takes away from the
//! wow factor", the user, after Pluck 3.42.0 brought Ermine's window up for a search).
//!
//! A hidden instance starts Chromium and its RPC socket and serves RPC (`search.results`,
//! `search.summary`), but its window is never shown and it is not a regular app: on macOS
//! an accessory app (no Dock icon, never activated), on X11 an unmapped top-level. It
//! opens no tab: no session restore, no start page, no startup scripts, no session or
//! history writes. Asked for real UI ([`promotes`]: a second `ermine`, `ermine-cli open`,
//! a URL, a `:command`, `window.raise`, the macOS reopen and open events) it is
//! *promoted*: the window shows and the start it skipped runs then, once
//! ([`Hidden::promote`]), and from there on it is a normally started Ermine. Never
//! promoted, it quits by itself after [`IDLE`] without an RPC request
//! ([`Hidden::deadline`]); a promoted or normal instance never does.
//!
//! The browser (`crates/ermine-app`) asks these questions; the answers are here so they
//! can be tested without a display.

use std::time::{Duration, Instant};

/// The command-line flag.
pub const FLAG: &str = "--hidden";
/// `version`'s `features` name for it.
pub const FEATURE: &str = "hidden-start";
/// How long a hidden instance waits for an RPC request before it quits
/// (`ERMINE_HIDDEN_IDLE_SECS`, a test knob, shortens it: [`idle_from`]).
pub const IDLE: Duration = Duration::from_secs(300);

/// Whether the browser process was started hidden: [`FLAG`] among its arguments (not
/// those of a CEF sub-process, whose first argument is `--type=...`).
pub fn requested<S: AsRef<str>>(args: &[S]) -> bool {
    if args
        .first()
        .is_some_and(|a| a.as_ref().starts_with("--type="))
    {
        return false;
    }
    args.iter().any(|a| a.as_ref() == FLAG)
}

/// [`IDLE`], or the seconds the knob names; 0 and junk keep the default.
pub fn idle_from(knob: Option<&str>) -> Duration {
    knob.and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .map_or(IDLE, Duration::from_secs)
}

/// What the first window is at start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstWindow {
    /// Shown (macOS: ordered in; X11: mapped).
    pub visible: bool,
    /// Made the key window of an activated app.
    pub active: bool,
    /// macOS: an accessory app (no Dock icon, never activated by Chromium's start).
    pub accessory: bool,
    /// The start page or the session opens in it at once.
    pub opens_tabs: bool,
}

/// The first window of a start: hidden, or a test instance (`ERMINE_TEST_BACKGROUND`,
/// shown but never activated), or a normal one.
pub fn first_window(hidden: bool, test_background: bool) -> FirstWindow {
    FirstWindow {
        visible: !hidden,
        active: !hidden && !test_background,
        accessory: hidden || test_background,
        opens_tabs: !hidden,
    }
}

/// What asked a hidden instance for its window (the log says it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A second `ermine [URL] [:command]` (RPC `instance.open`).
    Launch,
    /// A page or pane to open (RPC `tab.open`, `pane.open`; `ermine-cli open`).
    Open,
    /// The window or a tab to show (RPC `window.raise`, `tab.focus`, `pane.focus`).
    Raise,
    /// A command line (RPC `command.run`, `ermine-cli :command`), unless it quits.
    Command,
    /// A question for the user (RPC `prompt.ask`).
    Prompt,
    /// macOS: Ermine opened again (Dock, Finder, `open -a`), the reopen event.
    Reopen,
    /// macOS: a link or a file from another app (the open events).
    External,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Launch => "a second ermine",
            Why::Open => "a page to open",
            Why::Raise => "the window asked for",
            Why::Command => "a command",
            Why::Prompt => "a question",
            Why::Reopen => "Ermine opened again",
            Why::External => "a link from another app",
        }
    }
}

/// Whether RPC `method` asks for the browser's UI, and so promotes a hidden instance.
/// `command.run` does unless its command quits (the caller asks [`quits`]); everything
/// else (`version`, `search.*`, `config.*`, the lists, `message.show`, `quit`) is served
/// hidden.
pub fn promotes(method: &str) -> Option<Why> {
    match method {
        "instance.open" => Some(Why::Launch),
        "tab.open" | "pane.open" => Some(Why::Open),
        "window.raise" | "tab.focus" | "pane.focus" => Some(Why::Raise),
        "command.run" => Some(Why::Command),
        "prompt.ask" => Some(Why::Prompt),
        _ => None,
    }
}

/// Whether a command line whose first command resolves (aliases applied) to `name`
/// quits Ermine: such a `command.run` ends a hidden instance instead of showing it.
pub fn quits(name: &str) -> bool {
    name == "quit"
}

/// Whether RPC `method`, asked before Chromium is ready, waits for it instead of being
/// refused with "the browser is still starting": the methods that need a web view or a
/// tab. A client that started Ermine (Pluck) asks as soon as the socket answers.
pub fn waits_for_ready(method: &str) -> bool {
    matches!(
        method,
        "search.results"
            | "instance.open"
            | "tab.open"
            | "pane.open"
            | "command.run"
            | "window.raise"
    )
}

/// A start's hidden state: hidden until promoted, and the idle clock.
#[derive(Debug, Clone)]
pub struct Hidden {
    hidden: bool,
    started_hidden: bool,
    idle: Duration,
    last: Instant,
}

impl Hidden {
    /// A start, hidden or not, quitting after `idle` without a request while hidden.
    pub fn new(hidden: bool, idle: Duration, now: Instant) -> Self {
        Self {
            hidden,
            started_hidden: hidden,
            idle,
            last: now,
        }
    }

    /// Hidden now (started hidden and not promoted).
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Started hidden (promoted or not).
    pub fn started_hidden(&self) -> bool {
        self.started_hidden
    }

    /// An RPC request came, or a hidden page finished: the idle clock starts again.
    pub fn activity(&mut self, now: Instant) {
        self.last = now;
    }

    /// Leave hidden mode. True only the first time for an instance started hidden: the
    /// caller then shows the window and runs the start it skipped. False afterwards and
    /// for a normal start, so that start never runs twice.
    pub fn promote(&mut self) -> bool {
        std::mem::replace(&mut self.hidden, false)
    }

    /// When a hidden instance quits for idleness: [`IDLE`] after the last activity,
    /// None while `busy` (a hidden page or a waiting request) and for a promoted or
    /// normal instance.
    pub fn deadline(&self, busy: bool) -> Option<Instant> {
        (self.hidden && !busy).then(|| self.last + self.idle)
    }

    /// Whether it is time to quit.
    pub fn idle_due(&self, now: Instant, busy: bool) -> bool {
        self.deadline(busy).is_some_and(|t| t <= now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag() {
        assert!(requested(&["--hidden"]));
        assert!(requested(&["-f", "--hidden"]));
        assert!(!requested::<&str>(&[]));
        assert!(!requested(&["https://example.com", ":open x"]));
        assert!(!requested(&["--hidden-ish", "hidden", "-hidden"]));
        // A CEF sub-process never is the hidden browser, whatever it was passed.
        assert!(!requested(&["--type=renderer", "--hidden"]));
        assert_eq!(FLAG, "--hidden");
        assert_eq!(FEATURE, "hidden-start");
    }

    #[test]
    fn the_idle_knob() {
        assert_eq!(idle_from(None), IDLE);
        assert_eq!(IDLE, Duration::from_secs(300));
        assert_eq!(idle_from(Some("7")), Duration::from_secs(7));
        assert_eq!(idle_from(Some(" 12 ")), Duration::from_secs(12));
        assert_eq!(idle_from(Some("0")), IDLE);
        assert_eq!(idle_from(Some("soon")), IDLE);
    }

    #[test]
    fn a_hidden_start_creates_no_visible_window_and_opens_no_tab() {
        let w = first_window(true, false);
        assert!(!w.visible && !w.active && w.accessory && !w.opens_tabs);
        // A normal start: shown, activated, a regular app, its tabs at once.
        let w = first_window(false, false);
        assert!(w.visible && w.active && !w.accessory && w.opens_tabs);
        // A test instance: shown but never activated.
        let w = first_window(false, true);
        assert!(w.visible && !w.active && w.accessory && w.opens_tabs);
        assert!(!first_window(true, true).visible);
    }

    #[test]
    fn what_promotes() {
        for (m, why) in [
            ("instance.open", Why::Launch),
            ("tab.open", Why::Open),
            ("pane.open", Why::Open),
            ("window.raise", Why::Raise),
            ("tab.focus", Why::Raise),
            ("pane.focus", Why::Raise),
            ("command.run", Why::Command),
            ("prompt.ask", Why::Prompt),
        ] {
            assert_eq!(promotes(m), Some(why), "{m}");
        }
        for m in [
            "version",
            "search.results",
            "search.summary",
            "config.get",
            "tab.list",
            "window.list",
            "bookmark.list",
            "message.show",
            "events.subscribe",
            "quit",
        ] {
            assert_eq!(promotes(m), None, "{m}");
        }
        assert!(quits("quit"));
        assert!(!quits("close") && !quits("open"));
    }

    #[test]
    fn early_requests_that_need_a_page_wait_for_chromium() {
        assert!(waits_for_ready("search.results"));
        assert!(waits_for_ready("tab.open"));
        assert!(waits_for_ready("instance.open"));
        assert!(!waits_for_ready("version"));
        assert!(!waits_for_ready("quit"));
        assert!(!waits_for_ready("search.summary"));
    }

    #[test]
    fn each_trigger_runs_the_skipped_start_exactly_once() {
        let triggers = [
            Why::Launch,
            Why::Open,
            Why::Raise,
            Why::Command,
            Why::Prompt,
            Why::Reopen,
            Why::External,
        ];
        for first in triggers {
            let now = Instant::now();
            let mut h = Hidden::new(true, IDLE, now);
            let mut starts = 0;
            // The first trigger, then every trigger again.
            for why in std::iter::once(first).chain(triggers) {
                if h.promote() {
                    starts += 1;
                    assert_eq!(why, first);
                }
            }
            assert_eq!(starts, 1, "first trigger {first:?}");
            assert!(!h.is_hidden() && h.started_hidden());
        }
        // A normal start never runs it again.
        let mut h = Hidden::new(false, IDLE, Instant::now());
        assert!(!h.promote());
        assert!(!h.started_hidden());
    }

    #[test]
    fn the_idle_clock() {
        let t0 = Instant::now();
        let idle = Duration::from_secs(300);
        let mut h = Hidden::new(true, idle, t0);
        // Armed only while hidden and not busy.
        assert_eq!(h.deadline(false), Some(t0 + idle));
        assert_eq!(h.deadline(true), None);
        assert!(!h.idle_due(t0 + idle - Duration::from_secs(1), false));
        assert!(h.idle_due(t0 + idle, false));
        assert!(!h.idle_due(t0 + idle * 2, true), "busy: a search running");
        // An RPC request starts it again.
        let t1 = t0 + Duration::from_secs(200);
        h.activity(t1);
        assert!(!h.idle_due(t0 + idle, false));
        assert_eq!(h.deadline(false), Some(t1 + idle));
        assert!(h.idle_due(t1 + idle, false));
        // Promotion cancels it for good.
        assert!(h.promote());
        assert_eq!(h.deadline(false), None);
        assert!(!h.idle_due(t1 + idle * 10, false));
        // A normal start never has one.
        let n = Hidden::new(false, idle, t0);
        assert_eq!(n.deadline(false), None);
        assert!(!n.idle_due(t0 + idle * 10, false));
    }
}
