//! Tab discarding, Chrome's Memory Saver: which background panes give their renderer back.
//!
//! Most of a browser's memory is the renderer processes of background tabs nobody looks at.
//! A discarded pane keeps its place, title, URL and name, but its web view is closed; showing
//! it again loads the URL in a new one. This module decides which panes go, from facts the
//! shell gathers ([`PaneFacts`]): a background pane unused for `tabs.discard.after` minutes,
//! or, under memory pressure, the least recently used one, never a pane that is on screen,
//! pinned, in a private window, capturing, downloading, has DevTools open, or that the page
//! probe found playing media or holding unsaved form edits.
//!
//! The memory-pressure reading on Linux ([`low_memory`]) is pure too: the shell passes the
//! text of `/proc/meminfo`.

use std::time::Duration;

/// What the shell knows about one pane when deciding. `id` is the stable pane id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneFacts {
    pub id: u64,
    /// Time since the pane was last in a window's current tab.
    pub idle: Duration,
    /// `tabs.discard.after` for the pane's URL; zero means never (also under pressure).
    pub after: Duration,
    /// In a window's current tab (on screen, or hidden behind monocle in that tab).
    pub current: bool,
    pub discarded: bool,
    /// Its tab is pinned (Chrome does not exempt pinned tabs; qutebrowser users pin what
    /// matters to them).
    pub pinned: bool,
    /// In a private window: its page cannot come back from anywhere.
    pub private: bool,
    /// The page has camera, microphone or screen access.
    pub capturing: bool,
    pub devtools: bool,
    /// A download it started is still running (CEF cancels it with the browser).
    pub downloading: bool,
    /// The page probe found it playing media or holding form edits not long ago.
    pub busy: bool,
}

/// Why panes are being chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The periodic check: every pane idle for its `after`.
    Timer,
    /// The system is short of memory: the least recently used pane, one at a time.
    Pressure,
    /// `:tab-discard --all`: every pane the rules allow, however recently used.
    All,
}

/// Why a pane must stay, or None when the rules let it go (its timeout aside).
pub fn protected(f: &PaneFacts) -> Option<&'static str> {
    Some(if f.discarded {
        "already discarded"
    } else if f.current {
        "in the current tab"
    } else if f.after.is_zero() {
        "tabs.discard.after is 0"
    } else if f.pinned {
        "pinned"
    } else if f.private {
        "in a private window"
    } else if f.capturing {
        "using the camera, microphone or screen"
    } else if f.devtools {
        "DevTools are open"
    } else if f.downloading {
        "downloading"
    } else if f.busy {
        "playing media or holding form input"
    } else {
        return None;
    })
}

/// The panes to discard for `trigger`, least recently used first.
pub fn pick(facts: &[PaneFacts], trigger: Trigger) -> Vec<u64> {
    let mut out: Vec<&PaneFacts> = facts
        .iter()
        .filter(|f| protected(f).is_none())
        .filter(|f| trigger != Trigger::Timer || f.idle >= f.after)
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.idle));
    if trigger == Trigger::Pressure {
        out.truncate(1);
    }
    out.into_iter().map(|f| f.id).collect()
}

/// `/proc/meminfo` says memory is short: `MemAvailable` under 10% of `MemTotal` (the
/// kernel's estimate of what can be had without swapping). None when the file lacks
/// either line (kernels before 3.14).
pub fn low_memory(meminfo: &str) -> Option<bool> {
    let field = |name: &str| {
        meminfo.lines().find_map(|l| {
            let rest = l.strip_prefix(name)?.strip_prefix(':')?;
            rest.split_whitespace().next()?.parse::<u64>().ok()
        })
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable")?;
    Some(total > 0 && available * 10 < total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn bg(id: u64, idle_min: u64) -> PaneFacts {
        PaneFacts {
            id,
            idle: MIN * idle_min as u32,
            after: MIN * 30,
            ..Default::default()
        }
    }

    #[test]
    fn timer_takes_idle_background_panes_oldest_first() {
        let facts = [bg(1, 31), bg(2, 5), bg(3, 90), bg(4, 30)];
        assert_eq!(pick(&facts, Trigger::Timer), vec![3, 1, 4]);
    }

    #[test]
    fn pressure_takes_one_and_ignores_the_timeout() {
        let facts = [bg(1, 2), bg(2, 7), bg(3, 1)];
        assert_eq!(pick(&facts, Trigger::Pressure), vec![2]);
        assert_eq!(pick(&[], Trigger::Pressure), Vec::<u64>::new());
    }

    #[test]
    fn all_takes_every_allowed_pane() {
        let mut pinned = bg(2, 0);
        pinned.pinned = true;
        let facts = [bg(1, 0), pinned, bg(3, 4)];
        assert_eq!(pick(&facts, Trigger::All), vec![3, 1]);
    }

    #[test]
    fn exemptions() {
        type Set = fn(&mut PaneFacts);
        let cases: [(Set, &str); 9] = [
            (|f| f.current = true, "in the current tab"),
            (|f| f.discarded = true, "already discarded"),
            (|f| f.pinned = true, "pinned"),
            (|f| f.private = true, "in a private window"),
            (
                |f| f.capturing = true,
                "using the camera, microphone or screen",
            ),
            (|f| f.devtools = true, "DevTools are open"),
            (|f| f.downloading = true, "downloading"),
            (|f| f.busy = true, "playing media or holding form input"),
            (|f| f.after = Duration::ZERO, "tabs.discard.after is 0"),
        ];
        for (set, why) in cases {
            let mut f = bg(7, 600);
            set(&mut f);
            assert_eq!(protected(&f), Some(why));
            for trigger in [Trigger::Timer, Trigger::Pressure, Trigger::All] {
                assert!(pick(std::slice::from_ref(&f), trigger).is_empty(), "{why}");
            }
        }
        assert_eq!(protected(&bg(7, 0)), None);
    }

    #[test]
    fn per_site_timeout() {
        // `tabs.discard.after` comes per pane, so a pattern can shorten or lengthen it.
        let mut quick = bg(1, 2);
        quick.after = MIN;
        let mut slow = bg(2, 45);
        slow.after = MIN * 60;
        assert_eq!(pick(&[quick, slow], Trigger::Timer), vec![1]);
    }

    #[test]
    fn meminfo() {
        let text = "MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    1500000 kB\n";
        assert_eq!(low_memory(text), Some(true));
        let text = "MemTotal:       16000000 kB\nMemAvailable:    1700000 kB\n";
        assert_eq!(low_memory(text), Some(false));
        assert_eq!(low_memory("MemTotal: 100 kB\n"), None);
        assert_eq!(low_memory(""), None);
    }
}
