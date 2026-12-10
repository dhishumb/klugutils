//! The watch over Chromium's message pump: what keeps the browser from standing still with
//! its window up, and what says so when it does anyway.
//!
//! Chromium runs in Ermine's main thread only when the shell calls CEF's
//! `do_message_loop_work` (the "external message pump"). CEF asks for those calls
//! (`on_schedule_message_pump_work`), and once a request is lost or deduplicated nothing
//! calls it again: pages stop loading while the tab bar, the commands and RPC `tab.list`
//! still answer. A user's Ermine stood like that after two days and twenty hours of idle
//! tabs (3.12.0), with no line in any log. Whether a stranded pump was the cause there is
//! not known; since 3.13.0 a stranded pump cannot stand the browser still, and a stall of
//! any cause is noticed, logged and shown.
//!
//! [`Watch`] runs on a timer of its own ([`TICK`], the shell's, not CEF's) and decides:
//! - a **safety pump** when nothing pumped for [`SAFETY_PUMP`] while the shell has work
//!   waiting on the engine, a probe is out or a rescue runs, and when nothing pumped for
//!   [`SAFETY_PUMP_IDLE`] in any case, whatever CEF asked. Not every second at idle: a pump
//!   there runs Chromium's delayed tasks, which then ask for a pump and start the 1 s
//!   heartbeat (measured 3.13.0: 0.70% against 0.13% idle CPU with 10 tabs, 10 pumps a
//!   second against 2);
//! - an **engine probe** (a task posted to Chromium's IO thread that posts one back to the
//!   UI thread, `shell/watch.rs`) when work the shell sent (a DevTools call, a navigation)
//!   has made no progress for [`PROBE_AFTER`], when a pump the watch forced found work
//!   (the engine answered in it: CEF had work and had not asked), and every
//!   [`PROBE_EVERY`] anyway. Its answer
//!   tells three cases apart: it ran in a pump CEF asked for (the pump works; what waits is
//!   a page's), it ran only in a pump the watch forced after [`STRANDED_MIN`] (the pump
//!   was **stranded**: CEF had ready work and never asked), or it did not run within
//!   [`PROBE_WAIT`] (the **engine is stalled**: Chromium's own threads do not get to it);
//! - a **rescue**: the 30 Hz heartbeat restarted while the pump is stranded or the engine
//!   stalled, so a page goes on loading at the usual speed instead of one pump a second.
//!
//! What it finds comes back as [`Report`]s, which the shell writes to the log at a level
//! that is kept a day and shows in the statusbar. Pure: the shell passes the clock and
//! the facts.

use std::time::{Duration, Instant};

/// How often the watch looks (the shell's timer).
pub const TICK: Duration = Duration::from_secs(1);
/// How often it looks while nothing waits on the engine and no probe is out (work the
/// shell sends brings the next look within [`TICK`]).
pub const TICK_IDLE: Duration = Duration::from_secs(5);
/// A pump at least this often, asked for or not, while work waits on the engine (or a
/// probe is out, or a rescue runs).
pub const SAFETY_PUMP: Duration = Duration::from_secs(1);
/// A pump at least this often in any case (`docs/PERFORMANCE.md`, 3.13.0).
pub const SAFETY_PUMP_IDLE: Duration = Duration::from_secs(30);
/// Work without progress for this long is checked with a probe.
pub const PROBE_AFTER: Duration = Duration::from_secs(2);
/// A probe every this often, work or not (an idle engine that stalled is noticed).
pub const PROBE_EVERY: Duration = Duration::from_secs(60);
/// A probe not answered by then means the engine is stalled.
pub const PROBE_WAIT: Duration = Duration::from_secs(3);
/// A probe that ran only in a forced pump at least this long after it was posted means
/// the pump was stranded (CEF had it ready and never asked for a pump).
pub const STRANDED_MIN: Duration = Duration::from_millis(900);
/// After a stranded pump, the heartbeat is kept up this long while work waits.
pub const RESCUE_FOR: Duration = Duration::from_secs(10);
/// A stall this long is past waiting for: the statusbar says what the user can do.
pub const GIVE_UP_AFTER: Duration = Duration::from_secs(20);
/// The same work is probed again after a healthy answer only this much later.
pub const RECHECK: Duration = Duration::from_secs(15);
/// Strandings after the first are logged at most this often (with their count).
pub const STRANDED_LOG_EVERY: Duration = Duration::from_secs(600);

/// What the shell knows when the watch looks.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    /// The last call into CEF's pump, forced or not.
    pub last_pump: Instant,
    /// Since when the oldest work the shell sent to the engine waits (None: nothing).
    pub oldest: Option<Instant>,
    /// The last time the engine answered anything (a browser event, a DevTools answer).
    pub last_progress: Instant,
}

/// What the shell does about it, in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Call CEF's pump now (a forced pump).
    SafetyPump,
    /// Post the engine probe (after any pump of this tick).
    SendProbe,
    /// Keep the 30 Hz heartbeat going for another active window.
    Rescue,
    /// Write it to the log and show it.
    Report(Report),
}

/// What the watch found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// CEF had ready work and asked for no pump: the probe waited `waited` and ran only in
    /// a forced pump. `count` strandings so far in this run.
    Stranded { waited: Duration, count: u32 },
    /// The probe has not run for `waited` despite forced pumps.
    EngineStalled { waited: Duration },
    /// Still stalled after `waited` ([`GIVE_UP_AFTER`]).
    GaveUp { waited: Duration },
    /// The engine answers again, `after` the stall was noticed.
    Recovered { after: Duration },
}

#[derive(Debug, Clone, Copy)]
struct Probe {
    sent: Instant,
    /// The oldest work when it was sent (a healthy answer covers it).
    oldest: Option<Instant>,
}

/// The watch's state (one per browser process).
#[derive(Debug, Default)]
pub struct Watch {
    probe: Option<Probe>,
    last_probe: Option<Instant>,
    /// The engine stall noticed (when its probe was sent), until it answers.
    stalled_since: Option<Instant>,
    gave_up: bool,
    /// The oldest work a healthy probe answered for, and when.
    checked: Option<(Instant, Instant)>,
    /// Keep rescuing until then (a stranded pump was seen).
    rescue_until: Option<Instant>,
    stranded_count: u32,
    stranded_logged: Option<Instant>,
    /// Probes sent, answered; forced answers.
    pub probes_sent: u64,
    pub probes_answered: u64,
}

impl Watch {
    pub fn new() -> Self {
        Self::default()
    }

    /// A probe is on its way.
    pub fn probing(&self) -> bool {
        self.probe.is_some()
    }

    /// The engine stall noticed and not over.
    pub fn stalled(&self) -> bool {
        self.stalled_since.is_some()
    }

    /// Strandings seen in this run.
    pub fn stranded_count(&self) -> u32 {
        self.stranded_count
    }

    /// The timer fired: what to do.
    pub fn tick(&mut self, now: Instant, f: Facts) -> Vec<Action> {
        let mut out = Vec::new();
        let rescuing = f.oldest.is_some() && self.rescue_until.is_some_and(|t| now < t);
        let unpumped = now.saturating_duration_since(f.last_pump);
        let busy = f.oldest.is_some() || self.probe.is_some() || rescuing;
        if (busy && unpumped >= SAFETY_PUMP) || unpumped >= SAFETY_PUMP_IDLE {
            out.push(Action::SafetyPump);
        }
        if let Some(p) = self.probe {
            let waited = now.saturating_duration_since(p.sent);
            if waited >= PROBE_WAIT && self.stalled_since.is_none() {
                self.stalled_since = Some(p.sent);
                out.push(Action::Report(Report::EngineStalled { waited }));
            }
            if let Some(since) = self.stalled_since {
                let waited = now.saturating_duration_since(since);
                if !self.gave_up && waited >= GIVE_UP_AFTER {
                    self.gave_up = true;
                    out.push(Action::Report(Report::GaveUp { waited }));
                }
            }
            if self.stalled_since.is_some() || rescuing {
                out.push(Action::Rescue);
            }
            return out;
        }
        let stuck = f
            .oldest
            .map(|o| now.saturating_duration_since(o.max(f.last_progress)));
        let checked = match (self.checked, f.oldest) {
            (Some((oldest, at)), Some(o)) => oldest == o && now < at + RECHECK,
            _ => false,
        };
        let for_work = stuck.is_some_and(|s| s >= PROBE_AFTER) && !checked;
        let periodic = self.last_probe.is_none_or(|t| now >= t + PROBE_EVERY);
        if for_work || periodic {
            self.probe = Some(Probe {
                sent: now,
                oldest: f.oldest,
            });
            self.last_probe = Some(now);
            self.probes_sent += 1;
            out.push(Action::SendProbe);
        }
        if rescuing {
            out.push(Action::Rescue);
        }
        out
    }

    /// The probe ran, in a pump the watch `forced` (a safety pump or a rescue's heartbeat)
    /// or in one CEF asked for.
    pub fn probe_answered(&mut self, now: Instant, forced: bool) -> Vec<Action> {
        let Some(p) = self.probe.take() else {
            return Vec::new();
        };
        self.probes_answered += 1;
        let mut out = Vec::new();
        if let Some(since) = self.stalled_since.take() {
            self.gave_up = false;
            out.push(Action::Report(Report::Recovered {
                after: now.saturating_duration_since(since),
            }));
        }
        let waited = now.saturating_duration_since(p.sent);
        if forced && waited >= STRANDED_MIN {
            self.stranded_count += 1;
            self.rescue_until = Some(now + RESCUE_FOR);
            if self
                .stranded_logged
                .is_none_or(|t| now >= t + STRANDED_LOG_EVERY)
            {
                self.stranded_logged = Some(now);
                out.push(Action::Report(Report::Stranded {
                    waited,
                    count: self.stranded_count,
                }));
            }
            out.push(Action::Rescue);
        } else if let Some(o) = p.oldest {
            self.checked = Some((o, now));
        }
        out
    }

    /// A pump the watch forced found work (the engine answered in it), which CEF should
    /// have asked a pump for: probe, at most every [`PROBE_AFTER`]. A request that was on
    /// its way when the safety pump ran looks the same once; the probe tells them apart.
    pub fn forced_pump_worked(&mut self, now: Instant) -> Vec<Action> {
        if self.probe.is_some() || self.last_probe.is_some_and(|t| now < t + PROBE_AFTER) {
            return Vec::new();
        }
        self.probe = Some(Probe {
            sent: now,
            oldest: None,
        });
        self.last_probe = Some(now);
        self.probes_sent += 1;
        vec![Action::SendProbe]
    }

    /// The system woke (sleep, screens, unlock): probe at the next tick.
    pub fn woke(&mut self) {
        self.last_probe = None;
        self.checked = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(now: Instant, pump_ago: u64, oldest_ago: Option<u64>) -> Facts {
        let oldest = oldest_ago.map(|s| now - Duration::from_millis(s));
        Facts {
            last_pump: now - Duration::from_millis(pump_ago),
            oldest,
            last_progress: oldest.unwrap_or(now) - Duration::from_secs(1),
        }
    }

    #[test]
    fn safety_pump_after_a_second_with_work_and_after_thirty_without() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        w.last_probe = Some(t0); // no periodic probe in this test
        assert_eq!(w.tick(t0, facts(t0, 999, Some(500))), vec![]);
        assert_eq!(
            w.tick(t0, facts(t0, 1000, Some(500))),
            vec![Action::SafetyPump]
        );
        // Nothing waits: only after SAFETY_PUMP_IDLE.
        assert_eq!(w.tick(t0, facts(t0, 1000, None)), vec![]);
        assert_eq!(w.tick(t0, facts(t0, 29_999, None)), vec![]);
        assert_eq!(
            w.tick(t0, facts(t0, 30_000, None)),
            vec![Action::SafetyPump]
        );
    }

    #[test]
    fn periodic_probe_even_at_idle() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        assert_eq!(w.tick(t0, facts(t0, 10, None)), vec![Action::SendProbe]);
        assert_eq!(
            w.probe_answered(t0 + Duration::from_millis(5), false),
            vec![]
        );
        let t1 = t0 + Duration::from_secs(30);
        assert_eq!(w.tick(t1, facts(t1, 10, None)), vec![]);
        let t2 = t0 + PROBE_EVERY;
        assert_eq!(w.tick(t2, facts(t2, 10, None)), vec![Action::SendProbe]);
    }

    #[test]
    fn work_without_progress_is_probed_once_while_healthy() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        w.last_probe = Some(t0);
        // Waiting 1.5 s: not yet.
        assert_eq!(w.tick(t0, facts(t0, 10, Some(1500))), vec![]);
        let t1 = t0 + Duration::from_secs(1);
        let f = facts(t1, 10, Some(2500));
        assert_eq!(w.tick(t1, f), vec![Action::SendProbe]);
        // Answered in a pump CEF asked for: the page is slow, the pump is fine.
        assert_eq!(
            w.probe_answered(t1 + Duration::from_millis(3), false),
            vec![]
        );
        // The same work is not probed again until RECHECK.
        let t2 = t1 + Duration::from_secs(5);
        let f2 = Facts { last_pump: t2, ..f };
        assert_eq!(w.tick(t2, f2), vec![]);
        let t3 = t1 + RECHECK + Duration::from_millis(10);
        let f3 = Facts { last_pump: t3, ..f };
        assert_eq!(w.tick(t3, f3), vec![Action::SendProbe]);
    }

    #[test]
    fn a_probe_run_only_by_a_forced_pump_is_a_stranded_pump() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        w.last_probe = Some(t0);
        let t1 = t0 + Duration::from_secs(3);
        assert_eq!(
            w.tick(t1, facts(t1, 10, Some(3000))),
            vec![Action::SendProbe]
        );
        // No pump for a second: the safety pump runs the probe.
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(
            w.tick(t2, facts(t2, 1000, Some(4000))),
            vec![Action::SafetyPump]
        );
        let out = w.probe_answered(t2, true);
        assert_eq!(
            out,
            vec![
                Action::Report(Report::Stranded {
                    waited: Duration::from_secs(1),
                    count: 1
                }),
                Action::Rescue
            ]
        );
        // The heartbeat is kept up while work waits; a second stranding is not logged.
        let t3 = t2 + Duration::from_secs(1);
        let out = w.tick(t3, facts(t3, 10, Some(5000)));
        assert!(out.contains(&Action::Rescue), "{out:?}");
        let t4 = t3 + Duration::from_secs(1);
        assert_eq!(w.tick(t4, facts(t4, 10, Some(6000))), vec![Action::Rescue]);
        assert_eq!(
            w.probe_answered(t4 + STRANDED_MIN, true),
            vec![Action::Rescue]
        );
        assert_eq!(w.stranded_count(), 2);
        // A quick answer in a forced pump says nothing.
        let t5 = t4 + Duration::from_secs(20);
        let _ = w.tick(t5, facts(t5, 10, Some(9000)));
        assert_eq!(
            w.probe_answered(t5 + Duration::from_millis(40), true),
            vec![]
        );
    }

    #[test]
    fn an_unanswered_probe_is_a_stalled_engine_until_it_answers() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        assert_eq!(w.tick(t0, facts(t0, 10, None)), vec![Action::SendProbe]);
        let t1 = t0 + Duration::from_secs(2);
        assert_eq!(w.tick(t1, facts(t1, 1000, None)), vec![Action::SafetyPump]);
        let t2 = t0 + PROBE_WAIT;
        assert_eq!(
            w.tick(t2, facts(t2, 1000, None)),
            vec![
                Action::SafetyPump,
                Action::Report(Report::EngineStalled { waited: PROBE_WAIT }),
                Action::Rescue
            ]
        );
        assert!(w.stalled());
        let t3 = t0 + GIVE_UP_AFTER;
        assert_eq!(
            w.tick(t3, facts(t3, 10, None)),
            vec![
                Action::Report(Report::GaveUp {
                    waited: GIVE_UP_AFTER
                }),
                Action::Rescue
            ]
        );
        let t4 = t3 + Duration::from_secs(1);
        assert_eq!(w.tick(t4, facts(t4, 10, None)), vec![Action::Rescue]);
        let out = w.probe_answered(t4, true);
        assert_eq!(
            out[0],
            Action::Report(Report::Recovered {
                after: GIVE_UP_AFTER + Duration::from_secs(1)
            })
        );
        assert!(!w.stalled());
    }

    #[test]
    fn a_forced_pump_that_found_work_is_probed_at_most_every_probe_after() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        w.last_probe = Some(t0);
        assert_eq!(w.forced_pump_worked(t0 + Duration::from_secs(1)), vec![]);
        let t1 = t0 + PROBE_AFTER;
        assert_eq!(w.forced_pump_worked(t1), vec![Action::SendProbe]);
        // In flight: no second one.
        assert_eq!(w.forced_pump_worked(t1 + Duration::from_secs(5)), vec![]);
        // Answered only by the next safety pump: stranded.
        let out = w.probe_answered(t1 + Duration::from_secs(1), true);
        assert!(
            matches!(out[0], Action::Report(Report::Stranded { .. })),
            "{out:?}"
        );
    }

    #[test]
    fn waking_probes_at_once() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut w = Watch::new();
        w.last_probe = Some(t0);
        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(w.tick(t1, facts(t1, 10, None)), vec![]);
        w.woke();
        assert_eq!(w.tick(t1, facts(t1, 10, None)), vec![Action::SendProbe]);
    }
}
