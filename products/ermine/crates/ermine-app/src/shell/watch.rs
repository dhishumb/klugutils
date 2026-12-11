//! The pump watch (`ermine_core::pumpwatch` decides, this file acts): a timer of the
//! shell's own that pumps CEF when nothing else did for a second while work waits (30 s
//! at idle: `pumpwatch::SAFETY_PUMP_IDLE`), probes Chromium's
//! threads when work the shell sent waits without progress, logs and shows what it finds
//! (`tracing::error!`, which the log keeps a day: `ermine_core::logtrim`), restarts the
//! heartbeat when CEF stopped asking for pumps, and fails DevTools calls nobody answered
//! ([`JS_TIMEOUT`]). The same timer saves the crash-recovery session (`_crash`, every
//! [`CRASH_SAVE_EVERY`] when the tabs changed), which a start after an unclean exit opens,
//! and asks Chromium to write its cookie changes at the same pace (`cookies::flush`).
//!
//! Why: a user's Ermine stopped loading and drawing pages after 2 days 20 h of idle tabs
//! while its chrome and RPC `tab.list` still answered, every process at 0% CPU and the
//! logs empty; the pump scheduling could strand (a lost or deduplicated CEF request, a
//! delay CEF asked for and the shell shortened and then dropped) and nothing noticed.

use super::*;
use ermine_core::pumpwatch::{self, Action, Facts, Report};
use std::cell::Cell;

/// A DevTools call nobody answered fails after this long (`pending_js` stays bounded).
pub(super) const JS_TIMEOUT: Duration = Duration::from_secs(30);
/// At most this many DevTools calls wait; the oldest fails when one more is sent.
pub(super) const JS_MAX_PENDING: usize = 500;
/// How the error of a DevTools call that timed out starts.
pub(super) const UNANSWERED: &str = "no answer from the page";
/// A navigation the engine never reported on is forgotten after this long.
const NAV_FORGET: Duration = Duration::from_secs(120);
/// How often the crash-recovery session is compared with the tabs (and saved when they
/// changed).
const CRASH_SAVE_EVERY: Duration = Duration::from_secs(5);
/// The crash-recovery session's name (internal: `_` names need `--force`).
pub(super) const CRASH_SESSION: &str = "_crash";

thread_local! {
    /// The pump running now was forced by the watch (a safety pump or a rescue's
    /// heartbeat), not asked for by CEF; read by the probe task that runs inside it.
    static PUMP_FORCED: Cell<bool> = const { Cell::new(false) };
    /// The probe that ran: (its number, when, in a forced pump).
    static PROBE_RAN: Cell<Option<(u64, Instant, bool)>> = const { Cell::new(None) };
}

/// Mark the pump about to run as forced or not (`pump`).
pub(super) fn set_pump_forced(forced: bool) {
    PUMP_FORCED.with(|f| f.set(forced));
}

// The probe's first half, on Chromium's IO thread: hand the second to the UI thread.
wrap_task! {
    struct ProbeIo {
        seq: u64,
    }

    impl Task {
        fn execute(&self) {
            let mut ui = ProbeUi::new(self.seq);
            post_task(ThreadId::UI, Some(&mut ui));
        }
    }
}

// The probe's second half, run by a pump on the main thread.
wrap_task! {
    struct ProbeUi {
        seq: u64,
    }

    impl Task {
        fn execute(&self) {
            let forced = PUMP_FORCED.with(Cell::get);
            PROBE_RAN.with(|p| p.set(Some((self.seq, Instant::now(), forced))));
        }
    }
}

/// The watch's state on the shell.
pub(super) struct PumpWatch {
    core: pumpwatch::Watch,
    /// The next tick.
    at: Instant,
    /// The tick wants a safety pump, which `after` runs (no shell borrow may be held).
    pub(super) pump_now: bool,
    /// Post the probe once this loop turn's pump (if any) has run.
    probe_now: bool,
    probe_seq: u64,
    pub(super) last_pump: Instant,
    /// The last pump was the watch's own.
    last_pump_forced: bool,
    pumps: u64,
    forced_pumps: u64,
    /// CEF's pump requests (`on_schedule_message_pump_work`) and the last one.
    requests: u64,
    last_request: Option<Instant>,
    /// Requests dropped by `ERMINE_TEST_DROP_CEF_WORK` (debug builds).
    pub(super) dropped: u64,
    /// The engine last answered anything (a browser event, a DevTools answer).
    last_progress: Instant,
    /// Navigations the shell started, by browser id, until the engine reports on them.
    navs: HashMap<i32, Instant>,
    /// The latest CEF asked to be pumped by (a delay it gave), kept until a pump at or
    /// after it: the heartbeat may end before it.
    pub(super) cef_deadline: Option<Instant>,
    /// The heartbeat running now was started by a rescue, not by a CEF request.
    pub(super) heartbeat_forced: bool,
    /// `ERMINE_TEST_DROP_CEF_WORK=MS`: CEF's requests are dropped from then on.
    pub(super) drop_from: Option<Instant>,
    /// `ERMINE_TEST_NO_RESCUE=1` (debug builds): no safety pumps and no rescues, only
    /// probes and reports: the test's control, where a dropped request strands the pump.
    no_rescue: bool,
    /// The `_crash` session last written (its tabs' URLs, names and places), and when
    /// it was last compared.
    crash_key: Option<String>,
    crash_checked: Instant,
    started: Instant,
}

impl Default for PumpWatch {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            core: pumpwatch::Watch::new(),
            at: now + pumpwatch::TICK,
            pump_now: false,
            probe_now: false,
            probe_seq: 0,
            last_pump: now,
            last_pump_forced: false,
            pumps: 0,
            forced_pumps: 0,
            requests: 0,
            last_request: None,
            dropped: 0,
            last_progress: now,
            navs: HashMap::new(),
            cef_deadline: None,
            heartbeat_forced: false,
            drop_from: None,
            no_rescue: cfg!(debug_assertions)
                && std::env::var_os("ERMINE_TEST_NO_RESCUE").is_some_and(|v| v == "1"),
            crash_key: None,
            crash_checked: now,
            started: now,
        }
    }
}

/// `ERMINE_TEST_DROP_CEF_WORK=MS` (debug builds): from MS milliseconds after Chromium is
/// ready on, every pump request CEF makes is dropped, as if it had been lost; only the
/// watch's own pumps run Chromium. The fault-injection test (`tests/stall.py`) uses it.
pub(super) fn drop_cef_work_after() -> Option<Duration> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("ERMINE_TEST_DROP_CEF_WORK")
        .ok()?
        .trim()
        .parse()
        .ok()
        .map(Duration::from_millis)
}

/// `12.3 s`, `250 ms`, `2 d 20 h`.
fn human(d: Duration) -> String {
    let s = d.as_secs();
    if d < Duration::from_secs(1) {
        format!("{} ms", d.as_millis())
    } else if s < 120 {
        format!("{:.1} s", d.as_secs_f64())
    } else if s < 7200 {
        format!("{} min", s / 60)
    } else if s < 2 * 86400 {
        format!("{} h {} min", s / 3600, s % 3600 / 60)
    } else {
        format!("{} d {} h", s / 86400, s % 86400 / 3600)
    }
}

impl Shell {
    /// A CEF pump request came; false when the test knob drops it.
    pub(super) fn watch_request(&mut self, delay_ms: i64) -> bool {
        let now = Instant::now();
        if self.watch.drop_from.is_some_and(|t| now >= t) {
            self.watch.dropped += 1;
            return false;
        }
        self.watch.requests += 1;
        self.watch.last_request = Some(now);
        self.watch.heartbeat_forced = false;
        if delay_ms > 0 {
            // Kept as asked (capped at an hour), not only as the heartbeat's shorter
            // delay: a pump is due then even after the heartbeat stopped.
            let at = now + Duration::from_millis(delay_ms.min(3_600_000) as u64);
            self.watch.cef_deadline = Some(self.watch.cef_deadline.map_or(at, |t| t.min(at)));
        }
        true
    }

    /// After a pump (`after_pump`).
    pub(super) fn watch_pumped(&mut self, forced: bool) {
        let now = Instant::now();
        self.watch.last_pump_forced = forced;
        self.watch.last_pump = now;
        self.watch.pumps += 1;
        if forced {
            self.watch.forced_pumps += 1;
        }
        if self.watch.cef_deadline.is_some_and(|t| t <= now) {
            self.watch.cef_deadline = None;
        }
        if let Some((seq, at, forced)) = PROBE_RAN.with(Cell::take)
            && seq == self.watch.probe_seq
        {
            let actions = self.watch.core.probe_answered(at, forced);
            self.watch_act(actions);
        }
    }

    /// The engine answered something (any browser event; a DevTools answer).
    pub(super) fn watch_progress(&mut self, id: Option<i32>, ends_navigation: bool) {
        self.watch.last_progress = Instant::now();
        // The engine's events reach the shell through the event queue right after the
        // pump that produced them: after a forced one, CEF had work it never asked a pump
        // for (or its request was on the way; the probe tells which).
        if self.watch.last_pump_forced {
            let actions = self.watch.core.forced_pump_worked(Instant::now());
            self.watch_act(actions);
        }
        if ends_navigation && let Some(id) = id {
            self.watch.navs.remove(&id);
        }
    }

    /// The shell started a navigation in browser `id`: it waits until the engine reports
    /// on it (a loading state, an address, a title, a load error, the browser closing).
    pub(super) fn watch_navigation(&mut self, id: i32) {
        self.watch.navs.insert(id, Instant::now());
        self.watch_soon();
    }

    /// Work was sent to the engine: the next look within a second.
    pub(super) fn watch_soon(&mut self) {
        let soon = Instant::now() + pumpwatch::TICK;
        if self.watch.at > soon {
            self.watch.at = soon;
        }
    }

    /// Since when the oldest work waiting on the engine waits.
    fn oldest_outstanding(&self) -> Option<Instant> {
        let js = self.pending_js.values().map(|p| p.since).min();
        let nav = self.watch.navs.values().copied().min();
        js.into_iter().chain(nav).min()
    }

    /// When the watch wants the loop back.
    pub(super) fn watch_deadline(&self) -> Option<Instant> {
        Some(match self.watch.cef_deadline {
            Some(t) => t.min(self.watch.at),
            None => self.watch.at,
        })
    }

    /// A pump is due for CEF's own deadline.
    pub(super) fn cef_deadline_due(&self, now: Instant) -> bool {
        self.watch.cef_deadline.is_some_and(|t| t <= now)
    }

    /// The oldest work waiting on the engine, and what it is.
    fn watch_outstanding(&self) -> Option<(Instant, String)> {
        let js = self.pending_js.values().map(|p| p.since).min();
        let nav = self.watch.navs.values().copied().min();
        let oldest = js.into_iter().chain(nav).min()?;
        let now = Instant::now();
        let mut what = Vec::new();
        if let Some(t) = js {
            what.push(format!(
                "{} DevTools call(s), oldest {}",
                self.pending_js.len(),
                human(now - t)
            ));
        }
        if let Some(t) = nav {
            what.push(format!(
                "{} navigation(s), oldest {}",
                self.watch.navs.len(),
                human(now - t)
            ));
        }
        Some((oldest, what.join(", ")))
    }

    /// The facts a report gives: what waits, the pump's counters and times.
    fn watch_details(&self) -> String {
        let now = Instant::now();
        let w = &self.watch;
        let waiting = self
            .watch_outstanding()
            .map(|(_, what)| what)
            .unwrap_or_else(|| "nothing of Ermine's".into());
        let last_request = w
            .last_request
            .map_or("never".to_string(), |t| format!("{} ago", human(now - t)));
        let mut s = format!(
            "waiting: {waiting}; last pump {} ago; {} pumps ({} forced by the watch); \
             Chromium asked {} times, last {last_request}; probes {} sent, {} answered; \
             up {}",
            human(now - w.last_pump),
            w.pumps,
            w.forced_pumps,
            w.requests,
            w.core.probes_sent,
            w.core.probes_answered,
            human(now - w.started),
        );
        if w.dropped > 0 {
            s.push_str(&format!(
                "; {} requests dropped (ERMINE_TEST_DROP_CEF_WORK)",
                w.dropped
            ));
        }
        s
    }

    /// The timer: due when `now` passed the tick.
    pub(super) fn watch_tick(&mut self, now: Instant) {
        if now < self.watch.at {
            return;
        }
        self.watch
            .navs
            .retain(|_, t| now.duration_since(*t) < NAV_FORGET);
        self.sweep_pending_js(now);
        let oldest = self.oldest_outstanding();
        let facts = Facts {
            last_pump: self.watch.last_pump,
            oldest,
            last_progress: self.watch.last_progress,
        };
        let actions = self.watch.core.tick(now, facts);
        self.watch_act(actions);
        // Every second while something waits on the engine, else every 5 s (the idle
        // safety pump and probe are 30 and 60 s apart): fewer wake-ups at idle.
        let busy = oldest.is_some() || self.watch.core.probing() || self.watch.probe_now;
        self.watch.at = now
            + if busy {
                pumpwatch::TICK
            } else {
                pumpwatch::TICK_IDLE
            };
        if now.duration_since(self.watch.crash_checked) >= CRASH_SAVE_EVERY {
            self.watch.crash_checked = now;
            self.crash_save();
            // Cookies on disk too: Chromium commits a change only 30 s after it, and a
            // kill before that lost a sign-in (`cookies.rs`). Nothing pending is no work.
            if !self.quitting {
                crate::cookies::flush();
            }
        }
    }

    fn watch_act(&mut self, actions: Vec<Action>) {
        for a in actions {
            match a {
                // `ERMINE_TEST_NO_RESCUE`: the watch only looks and tells.
                Action::SafetyPump | Action::Rescue if self.watch.no_rescue => {}
                Action::SafetyPump => self.watch.pump_now = true,
                Action::SendProbe => self.watch.probe_now = true,
                Action::Rescue => self.watch_rescue(),
                Action::Report(r) => self.watch_report(r),
            }
        }
    }

    /// Keep the 30 Hz heartbeat going for another active window, though CEF asked for
    /// nothing.
    fn watch_rescue(&mut self) {
        let now = Instant::now();
        if self.cef_active_until <= now {
            self.watch.heartbeat_forced = true;
        }
        self.cef_active_until = now + CEF_ACTIVE_WINDOW;
        self.schedule_cef_work(CEF_HEARTBEAT);
    }

    /// After this loop turn's pump: post the probe the tick asked for.
    pub(super) fn watch_after_loop(&mut self) {
        if !std::mem::take(&mut self.watch.probe_now) || self.quitting {
            return;
        }
        self.watch.probe_seq += 1;
        let mut task = ProbeIo::new(self.watch.probe_seq);
        if post_task(ThreadId::IO, Some(&mut task)) == 0 {
            tracing::error!("pump watch: Chromium refused the probe task");
        }
    }

    fn watch_report(&mut self, r: Report) {
        let details = self.watch_details();
        match r {
            Report::Stranded { waited, count } => {
                tracing::error!(
                    "pump watch: Chromium had work waiting {} and asked for no pump; the \
                     watch pumped it (stranded pump {count} this run; {details})",
                    human(waited)
                );
                self.show_message(
                    ui::MessageLevel::Warning,
                    "The page engine stopped being pumped; Ermine woke it (see the log)".into(),
                );
            }
            Report::EngineStalled { waited } => {
                tracing::error!(
                    "pump watch: the page engine has not answered for {} ({details})",
                    human(waited)
                );
                self.show_message(
                    ui::MessageLevel::Warning,
                    format!(
                        "The page engine has not answered for {}; trying to wake it",
                        human(waited)
                    ),
                );
            }
            Report::GaveUp { waited } => {
                tracing::error!(
                    "pump watch: the page engine is still not answering after {} ({details})",
                    human(waited)
                );
                self.show_message(
                    ui::MessageLevel::Error,
                    "The page engine is not responding. :restart reopens Ermine with your tabs"
                        .into(),
                );
            }
            Report::Recovered { after } => {
                tracing::error!(
                    "pump watch: the page engine answers again after {} ({details})",
                    human(after)
                );
                self.show_message(
                    ui::MessageLevel::Info,
                    format!("The page engine answers again (after {})", human(after)),
                );
            }
        }
    }

    /// The system woke (sleep, screens, unlock): pump now and probe at the next tick.
    pub(super) fn system_woke(&mut self, why: &str) {
        tracing::info!(target: crate::NOTICE, "pump watch: {why}; pumping");
        self.watch.core.woke();
        self.watch.pump_now = true;
        self.watch.at = Instant::now();
    }

    /// Why an RPC call to a page gets no answer, for its error.
    pub(super) fn watch_why_unanswered(&self) -> &'static str {
        if self.watch.core.stalled() {
            "the page engine is not responding; :restart reopens Ermine with its tabs"
        } else {
            "the page may be busy"
        }
    }

    /// Fail the DevTools calls that waited longer than they may.
    fn sweep_pending_js(&mut self, now: Instant) {
        let mut late: Vec<i32> = self
            .pending_js
            .iter()
            .filter(|(_, p)| now.duration_since(p.since) >= JS_TIMEOUT)
            .map(|(&m, _)| m)
            .collect();
        if late.is_empty() {
            return;
        }
        late.sort_unstable();
        tracing::warn!(
            calls = late.len(),
            "DevTools calls unanswered after {} s; failed",
            JS_TIMEOUT.as_secs()
        );
        let why = self.watch_why_unanswered();
        for m in late {
            if let Some(p) = self.pending_js.remove(&m) {
                let e = format!("{UNANSWERED} in {} s ({why})", JS_TIMEOUT.as_secs());
                // With the browser's window swapped in, as an answer would come.
                self.with_browser_window(Some(p.browser), |s| (p.callback)(s, Err(e)));
            }
        }
    }

    /// The oldest waiting DevTools call fails when there are too many.
    pub(super) fn bound_pending_js(&mut self) {
        while self.pending_js.len() >= JS_MAX_PENDING {
            let Some(oldest) = self
                .pending_js
                .iter()
                .min_by_key(|(m, p)| (p.since, **m))
                .map(|(&m, _)| m)
            else {
                return;
            };
            if let Some(p) = self.pending_js.remove(&oldest) {
                let e = format!("{UNANSWERED}: too many DevTools calls waiting");
                self.with_browser_window(Some(p.browser), |s| (p.callback)(s, Err(e)));
            }
        }
    }

    /// The tabs as the crash-recovery session would keep them, without titles: a page
    /// that changes its title every second writes nothing.
    fn crash_key(s: &Session) -> String {
        let mut key = String::new();
        let windows = std::iter::once((&s.tabs, s.current))
            .chain(s.windows.iter().map(|w| (&w.tabs, w.current)));
        for (tabs, current) in windows {
            key.push_str(&format!("window {current}\n"));
            for t in tabs.iter() {
                key.push_str(&format!(
                    "{} {:?} {} {:?}\n",
                    t.url, t.name, t.pinned, t.focused
                ));
                for p in &t.panes {
                    key.push_str(&format!("  {} {:?}\n", p.url, p.name));
                }
            }
        }
        key
    }

    /// Write `_crash` when the tabs changed since it was last written. Needs nothing of
    /// CEF: the tab list is the shell's.
    pub(super) fn crash_save(&mut self) {
        if !self.initial_tabs_opened || self.quitting || self.hidden.is_hidden() {
            return;
        }
        let snapshot = self.snapshot_session();
        let key = Self::crash_key(&snapshot);
        if self.watch.crash_key.as_deref() == Some(key.as_str()) {
            return;
        }
        match session::save(CRASH_SESSION, &snapshot) {
            Ok(()) => {
                tracing::debug!(tabs = snapshot.tabs.len(), "crash session saved");
                self.watch.crash_key = Some(key);
            }
            Err(e) => tracing::debug!("crash session: {e}"),
        }
    }

    /// A clean quit: no crash-recovery session is left for the next start. Only a run
    /// that opened its tabs has one of its own (a hidden start that was never shown
    /// leaves the previous run's in place).
    pub(super) fn crash_clear(&mut self) {
        if !self.initial_tabs_opened {
            return;
        }
        match session::delete(CRASH_SESSION) {
            Ok(()) => tracing::debug!("crash session cleared"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("crash session: {e}"),
        }
        self.watch.crash_key = None;
    }

    /// The previous run did not quit cleanly: its crash-recovery session, if it has tabs.
    pub(super) fn crash_waiting(&self) -> Option<Session> {
        if !session::exists(CRASH_SESSION) {
            return None;
        }
        match session::load(CRASH_SESSION) {
            Ok(s) if !s.tabs.is_empty() => Some(s),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("crash session: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_people_say_them() {
        assert_eq!(human(Duration::from_millis(250)), "250 ms");
        assert_eq!(human(Duration::from_millis(12_340)), "12.3 s");
        assert_eq!(human(Duration::from_secs(600)), "10 min");
        assert_eq!(human(Duration::from_secs(3 * 3600 + 5 * 60)), "3 h 5 min");
        assert_eq!(
            human(Duration::from_secs(2 * 86400 + 20 * 3600)),
            "2 d 20 h"
        );
    }

    #[test]
    fn crash_key_leaves_titles_out() {
        let tab = |url: &str, title: &str| SessionTab {
            url: url.into(),
            title: title.into(),
            ..SessionTab::single(url)
        };
        let a = Session {
            tabs: vec![tab("https://a/", "A (1)"), tab("https://b/", "B")],
            ..Default::default()
        };
        let mut b = a.clone();
        b.tabs[0].title = "A (2)".into();
        assert_eq!(Shell::crash_key(&a), Shell::crash_key(&b));
        b.tabs[1].url = "https://c/".into();
        assert_ne!(Shell::crash_key(&a), Shell::crash_key(&b));
        let mut c = a.clone();
        c.tabs[0].name = Some("work".into());
        assert_ne!(Shell::crash_key(&a), Shell::crash_key(&c));
    }
}
