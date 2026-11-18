//! Smooth frames (3.31.3): "plucks interface is feeling a little choppy.
//! i dont think we have overloaded it. but can you take a gander please"
//! (the user).
//!
//! `ps` (about 30 ms) and Tatami's listing (0 to 70 ms) ran on the
//! drawing thread every 2 s while a root search was typed or Processes or
//! Windows was open: a stutter of 2 to 6 frames. They now run on a worker
//! thread (`OneRun`): the frame never waits, the old list stays on screen
//! until the new one lands, and then a frame is asked for.
//!
//! `SlowFrames` logs any frame of `SLOW` or more, with the phases that
//! took 1 ms or more, at most once per `SLOW_EVERY`, so the next "choppy"
//! can be read from `pluck.log` rather than guessed at.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// A frame this long or longer is logged.
pub(super) const SLOW: Duration = Duration::from_millis(50);
/// At most one slow-frame line this often.
pub(super) const SLOW_EVERY: Duration = Duration::from_secs(1);
/// A phase shorter than this is left out of the line.
const PHASE_MIN: Duration = Duration::from_millis(1);

/// A blocking job run on a worker thread, one at a time; its result is
/// taken by the frame that finds it there.
pub(super) struct OneRun<T> {
    rx: Option<Receiver<T>>,
}

impl<T: Send + 'static> OneRun<T> {
    pub(super) fn new() -> OneRun<T> {
        OneRun { rx: None }
    }

    /// A job is running (its result not yet taken).
    pub(super) fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Run `job` on a thread, then call `wake` (ask for a frame). False,
    /// and nothing started, while one is still running.
    pub(super) fn start(
        &mut self,
        name: &str,
        job: impl FnOnce() -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        if self.busy() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if tx.send(job()).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => {
                self.rx = Some(rx);
                true
            }
            Err(e) => {
                say!("{name}: no thread: {e}");
                false
            }
        }
    }

    /// The finished job's result, once; None while it runs or when none
    /// was started. A job that died without a result frees the slot.
    pub(super) fn take(&mut self) -> Option<T> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(v) => {
                self.rx = None;
                Some(v)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
        }
    }
}

/// One frame's timings: `mark` after each phase, `done` at the end.
pub(super) struct FrameClock {
    start: Instant,
    last: Instant,
    phases: Vec<(&'static str, Duration)>,
}

impl FrameClock {
    pub(super) fn start() -> FrameClock {
        let now = Instant::now();
        FrameClock {
            start: now,
            last: now,
            phases: Vec::new(),
        }
    }

    /// The phase `name` ended now (it ran since the last mark).
    pub(super) fn mark(&mut self, name: &'static str) {
        let now = Instant::now();
        self.phases.push((name, now - self.last));
        self.last = now;
    }

    /// The whole frame's time and its phases.
    pub(super) fn done(self) -> (Duration, Vec<(&'static str, Duration)>) {
        (self.start.elapsed(), self.phases)
    }
}

/// Decides which slow frames are logged (one per `SLOW_EVERY`).
#[derive(Default)]
pub(super) struct SlowFrames {
    last: Option<Instant>,
}

impl SlowFrames {
    /// The log line for a frame that took `total` and ended at `now`, or
    /// None: under `SLOW`, or a line was logged less than `SLOW_EVERY` ago.
    pub(super) fn line(
        &mut self,
        now: Instant,
        total: Duration,
        phases: &[(&'static str, Duration)],
        rows: usize,
    ) -> Option<String> {
        if total < SLOW {
            return None;
        }
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < SLOW_EVERY)
        {
            return None;
        }
        self.last = Some(now);
        let mut line = format!("slow frame {} ms:", total.as_millis());
        let mut first = true;
        for (name, d) in phases.iter().filter(|(_, d)| *d >= PHASE_MIN) {
            line.push_str(if first { " " } else { ", " });
            first = false;
            line.push_str(&format!("{name} {} ms", d.as_millis()));
        }
        line.push_str(&format!("; {rows} rows"));
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_slow_frame_logs_one_line_with_its_phases() {
        let mut s = SlowFrames::default();
        let t = Instant::now();
        let phases = [
            ("rows", ms(41)),
            ("keys", Duration::from_micros(300)),
            ("draw", ms(12)),
        ];
        assert_eq!(
            s.line(t, ms(63), &phases, 120).as_deref(),
            Some("slow frame 63 ms: rows 41 ms, draw 12 ms; 120 rows"),
            "phases under 1 ms are left out"
        );
    }

    #[test]
    fn two_slow_frames_within_a_second_log_one_line() {
        let mut s = SlowFrames::default();
        let t = Instant::now();
        assert!(s.line(t, ms(80), &[], 3).is_some());
        assert!(s.line(t + ms(400), ms(90), &[], 3).is_none(), "0.4 s later");
        assert!(
            s.line(t + ms(999), ms(90), &[], 3).is_none(),
            "1 s not yet up"
        );
        assert!(
            s.line(t + ms(1000), ms(50), &[], 3).is_some(),
            "1 s on, 50 ms"
        );
    }

    #[test]
    fn a_frame_under_50_ms_logs_nothing() {
        let mut s = SlowFrames::default();
        let t = Instant::now();
        assert!(s.line(t, ms(49), &[("rows", ms(40))], 3).is_none());
        // Nor does it hold back the next slow one.
        assert!(s.line(t + ms(10), ms(55), &[], 3).is_some());
    }

    #[test]
    fn one_run_at_a_time_and_its_result_once() {
        let (go, wait) = mpsc::channel::<()>();
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        let mut r = OneRun::new();
        assert!(!r.busy());
        assert!(r.start(
            "test-run",
            move || {
                wait.recv().unwrap();
                7
            },
            move || {
                w.fetch_add(1, Ordering::SeqCst);
            },
        ));
        assert!(r.busy());
        assert!(!r.start("test-run", || 8, || {}), "one already runs");
        assert_eq!(r.take(), None, "still blocked");
        go.send(()).unwrap();
        let t = Instant::now();
        let got = loop {
            if let Some(v) = r.take() {
                break v;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "never landed");
            std::thread::sleep(ms(2));
        };
        assert_eq!(got, 7);
        assert_eq!(r.take(), None, "taken once");
        assert!(!r.busy());
        // The wake comes after the send; give it a moment.
        let t = Instant::now();
        while woken.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(ms(2));
        }
        assert_eq!(woken.load(Ordering::SeqCst), 1, "a frame was asked for");
    }

    #[test]
    fn a_job_that_dies_frees_the_slot() {
        let mut r: OneRun<u8> = OneRun::new();
        assert!(r.start("test-run", || panic!("the job died"), || {}));
        let t = Instant::now();
        while r.busy() && t.elapsed() < Duration::from_secs(5) {
            assert_eq!(r.take(), None);
            std::thread::sleep(ms(2));
        }
        assert!(!r.busy());
    }
}
