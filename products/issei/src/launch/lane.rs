//! A bounded event queue for a run: app output may be dropped, nothing
//! else ever is.
//!
//! Between the apps' pipes and whoever shows them (the supervisor, the
//! TUI, a `launch --json` reader) the lines wait in a [`lane`]. When the
//! reader falls behind and [`LINES`] lines (or [`BYTES`] of them) are
//! waiting, a new line is not kept: it is counted per app and stream,
//! and the count arrives as one line of that app's in the place the
//! dropped lines had (`issei: N lines dropped …`), before whatever comes
//! next. An event that is not a line (started, up, exited, a failure,
//! `debug_ready`, down) is never dropped and never passes another:
//! everything comes out in the order it went in.
//!
//! A sender never waits (the readers and the supervisor go on at their
//! own pace); the receiver waits for the next item.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use tokio::sync::Notify;

use super::orchestrator::Stream;

/// Lines waiting in one lane, at most (and one drop notice per app
/// stream before each event that is not a line, which is never held
/// back).
pub const LINES: usize = 4096;
/// Bytes of the lines waiting in one lane, at most.
pub const BYTES: usize = 8 << 20;

/// What a lane carries: an item says whether it is a log line (and
/// whose), and how to say that lines were dropped.
pub trait Lossy: Sized {
    /// `(app, stream, bytes)` for a line that may be dropped; `None` for
    /// an event that must arrive.
    fn line(&self) -> Option<(&str, Stream, usize)>;
    /// How many lines a line stands for when it is dropped (a notice of
    /// an earlier lane: its count; see [`lines_in`]).
    fn weight(&self) -> u64 {
        1
    }
    /// The line that says `n` lines of `app`'s `stream` were dropped.
    fn dropped(app: &str, stream: Stream, n: u64) -> Self;
}

/// The line that stands for `n` dropped lines.
pub fn dropped_text(n: u64) -> String {
    format!(
        "issei: {n} line{} dropped here (the output came faster than it was read)",
        if n == 1 { "" } else { "s" }
    )
}

/// How many lines a line stands for: `n` for a [`dropped_text`] (one
/// lane's notice dropped by the next is not lost from the count), else
/// 1.
pub fn lines_in(text: &str) -> u64 {
    text.strip_prefix("issei: ")
        .and_then(|r| r.split_once(' '))
        .filter(|(_, rest)| {
            rest.ends_with(" dropped here (the output came faster than it was read)")
        })
        .and_then(|(n, _)| n.parse().ok())
        .unwrap_or(1)
}

struct Inner<T> {
    q: VecDeque<T>,
    lines: usize,
    bytes: usize,
    /// Lines dropped since the last notice, per (app, stream), in the
    /// order the first of each was dropped.
    drops: Vec<(String, Stream, u64)>,
    senders: usize,
    receiver: bool,
}

struct Shared<T> {
    inner: Mutex<Inner<T>>,
    notify: Notify,
    max_lines: usize,
    max_bytes: usize,
}

impl<T: Lossy> Shared<T> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<T: Lossy> Inner<T> {
    /// The pending drop counts become lines in the queue, now.
    fn flush_drops(&mut self) {
        for (app, stream, n) in std::mem::take(&mut self.drops) {
            let notice = T::dropped(&app, stream, n);
            self.count_in(&notice);
            self.q.push_back(notice);
        }
    }

    fn count_in(&mut self, item: &T) {
        if let Some((_, _, b)) = item.line() {
            self.lines += 1;
            self.bytes += b;
        }
    }

    fn pop(&mut self) -> Option<T> {
        if self.q.is_empty() && !self.drops.is_empty() {
            self.flush_drops();
        }
        let item = self.q.pop_front()?;
        if let Some((_, _, b)) = item.line() {
            self.lines -= 1;
            self.bytes -= b;
        }
        Some(item)
    }
}

/// The sending side; clone it for every producer.
pub struct LaneTx<T: Lossy> {
    s: Arc<Shared<T>>,
}

/// The receiving side (one).
pub struct LaneRx<T: Lossy> {
    s: Arc<Shared<T>>,
}

/// A lane with the default bounds ([`LINES`], [`BYTES`]).
pub fn lane<T: Lossy>() -> (LaneTx<T>, LaneRx<T>) {
    lane_with(LINES, BYTES)
}

/// A lane holding at most `max_lines` lines and `max_bytes` of them.
pub fn lane_with<T: Lossy>(max_lines: usize, max_bytes: usize) -> (LaneTx<T>, LaneRx<T>) {
    let s = Arc::new(Shared {
        inner: Mutex::new(Inner {
            q: VecDeque::new(),
            lines: 0,
            bytes: 0,
            drops: Vec::new(),
            senders: 1,
            receiver: true,
        }),
        notify: Notify::new(),
        max_lines: max_lines.max(1),
        max_bytes: max_bytes.max(1),
    });
    (LaneTx { s: s.clone() }, LaneRx { s })
}

impl<T: Lossy> LaneTx<T> {
    /// Queue `item`, or count it as dropped (a line, when the lane is
    /// full). `false` once the receiver is gone.
    pub fn send(&self, item: T) -> bool {
        let mut g = self.s.lock();
        if !g.receiver {
            return false;
        }
        if let Some((app, stream, b)) = item.line()
            && (g.lines >= self.s.max_lines || g.bytes + b > self.s.max_bytes)
            && !g.q.is_empty()
        {
            let w = item.weight();
            match g
                .drops
                .iter_mut()
                .find(|(a, s, _)| a == app && *s == stream)
            {
                Some(d) => d.2 += w,
                None => g.drops.push((app.to_string(), stream, w)),
            }
            return true;
        }
        g.flush_drops();
        g.count_in(&item);
        g.q.push_back(item);
        drop(g);
        self.s.notify.notify_one();
        true
    }

    /// Lines waiting now (for tests and the bound's proof).
    pub fn waiting_lines(&self) -> usize {
        self.s.lock().lines
    }
}

impl<T: Lossy> Clone for LaneTx<T> {
    fn clone(&self) -> Self {
        self.s.lock().senders += 1;
        Self { s: self.s.clone() }
    }
}

impl<T: Lossy> Drop for LaneTx<T> {
    fn drop(&mut self) {
        let last = {
            let mut g = self.s.lock();
            g.senders -= 1;
            g.senders == 0
        };
        if last {
            self.s.notify.notify_one();
        }
    }
}

impl<T: Lossy> LaneRx<T> {
    /// The next item; `None` once every sender is gone and everything
    /// (the last drop counts included) was taken.
    pub async fn recv(&mut self) -> Option<T> {
        loop {
            {
                let mut g = self.s.lock();
                if let Some(item) = g.pop() {
                    return Some(item);
                }
                if g.senders == 0 {
                    return None;
                }
            }
            // A send between the check and here leaves a permit: no
            // wake-up is lost.
            self.s.notify.notified().await;
        }
    }

    /// The next item if one is there.
    pub fn try_recv(&mut self) -> Option<T> {
        self.s.lock().pop()
    }

    /// Lines waiting now.
    pub fn waiting_lines(&self) -> usize {
        self.s.lock().lines
    }

    /// Bytes of the lines waiting now.
    pub fn waiting_bytes(&self) -> usize {
        self.s.lock().bytes
    }
}

impl<T: Lossy> Drop for LaneRx<T> {
    fn drop(&mut self) {
        let mut g = self.s.lock();
        g.receiver = false;
        g.q.clear();
        g.drops.clear();
        g.lines = 0;
        g.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Ev {
        Line(String, String),
        State(u32),
        Dropped(String, u64),
    }

    impl Lossy for Ev {
        fn line(&self) -> Option<(&str, Stream, usize)> {
            match self {
                Ev::Line(app, l) => Some((app, Stream::Stdout, l.len())),
                Ev::Dropped(app, _) => Some((app, Stream::Stdout, 0)),
                Ev::State(_) => None,
            }
        }
        fn dropped(app: &str, _: Stream, n: u64) -> Self {
            Ev::Dropped(app.to_string(), n)
        }
    }

    fn drain(rx: &mut LaneRx<Ev>) -> Vec<Ev> {
        std::iter::from_fn(|| rx.try_recv()).collect()
    }

    #[test]
    fn a_flood_against_a_stalled_reader_stays_bounded_and_is_counted() {
        let (tx, mut rx) = lane_with::<Ev>(100, 1 << 20);
        let mut sent_lines = 0u64;
        let mut states = Vec::new();
        for i in 0..100_000u32 {
            tx.send(Ev::Line("api".into(), format!("line {i}")));
            sent_lines += 1;
            if i % 9_999 == 0 {
                tx.send(Ev::State(i));
                states.push(i);
            }
            // The bound, and one drop notice per event that is not a
            // line (it goes in before that event, full or not).
            assert!(
                rx.waiting_lines() <= 100 + states.len(),
                "bounded while stalled: {}",
                rx.waiting_lines()
            );
        }
        let got = drain(&mut rx);
        // Every state event, in order.
        let seen: Vec<u32> = got
            .iter()
            .filter_map(|e| match e {
                Ev::State(n) => Some(*n),
                _ => None,
            })
            .collect();
        assert_eq!(seen, states);
        // Every line either arrived or is counted.
        let delivered = got.iter().filter(|e| matches!(e, Ev::Line(..))).count() as u64;
        let dropped: u64 = got
            .iter()
            .map(|e| match e {
                Ev::Dropped(_, n) => *n,
                _ => 0,
            })
            .sum();
        assert!(dropped > 0);
        assert_eq!(delivered + dropped, sent_lines);
        // A notice sits where the lines were dropped: before the state
        // event that followed them.
        let first_notice = got
            .iter()
            .position(|e| matches!(e, Ev::Dropped(..)))
            .unwrap();
        assert!(matches!(got[first_notice + 1], Ev::State(_)), "{got:?}");
        assert_eq!(rx.waiting_lines(), 0);
        assert_eq!(rx.waiting_bytes(), 0);
    }

    #[test]
    fn lines_flow_whole_when_the_reader_keeps_up_and_drops_are_said_once_caught_up() {
        let (tx, mut rx) = lane_with::<Ev>(3, 1 << 20);
        for i in 0..3 {
            tx.send(Ev::Line("a".into(), i.to_string()));
        }
        tx.send(Ev::Line("a".into(), "x".into()));
        tx.send(Ev::Line("b".into(), "y".into()));
        tx.send(Ev::Line("a".into(), "z".into()));
        assert_eq!(
            drain(&mut rx),
            vec![
                Ev::Line("a".into(), "0".into()),
                Ev::Line("a".into(), "1".into()),
                Ev::Line("a".into(), "2".into()),
                Ev::Dropped("a".into(), 2),
                Ev::Dropped("b".into(), 1),
            ]
        );
        // Room again: a line goes through as it is.
        tx.send(Ev::Line("a".into(), "w".into()));
        assert_eq!(drain(&mut rx), vec![Ev::Line("a".into(), "w".into())]);
    }

    #[test]
    fn a_notice_reads_back_as_its_count() {
        assert_eq!(lines_in(&dropped_text(1)), 1);
        assert_eq!(lines_in(&dropped_text(4321)), 4321);
        assert_eq!(lines_in("issei: 12 apples"), 1);
        assert_eq!(lines_in("plain"), 1);
    }

    #[test]
    fn a_byte_bound_holds_too() {
        let (tx, rx) = lane_with::<Ev>(1000, 100);
        for _ in 0..50 {
            tx.send(Ev::Line("a".into(), "0123456789".into()));
        }
        assert!(rx.waiting_bytes() <= 100, "{}", rx.waiting_bytes());
    }

    #[tokio::test]
    async fn recv_waits_for_the_next_item_and_ends_with_the_last_sender() {
        let (tx, mut rx) = lane::<Ev>();
        let tx2 = tx.clone();
        let h = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            tx2.send(Ev::State(1));
        });
        assert_eq!(rx.recv().await, Some(Ev::State(1)));
        h.await.unwrap();
        drop(tx);
        assert_eq!(rx.recv().await, None);
    }

    #[test]
    fn a_send_after_the_receiver_is_gone_says_so() {
        let (tx, rx) = lane::<Ev>();
        drop(rx);
        assert!(!tx.send(Ev::State(1)));
    }
}
