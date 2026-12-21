//! Profile for one call: the samples a window took while a call was in
//! flight, per process.
//!
//! A profiler that stamps each sample with its time (earwig's Python
//! agent; Node's inspector, its clock matched to earwig's by
//! [`crate::profile::node::match_clock`]) gives a
//! [`crate::model::SampleTimeline`] per process with every window.
//! [`slice_call`] keeps the samples between a call's first byte and its
//! last, from every window that overlapped it, and rolls them up the way
//! a whole window is rolled up: functions, a call tree (so the flame
//! graph draws it), busy and waiting samples, and a lane of the call's
//! time for drawing processes side by side on one axis.
//!
//! This is what each process was doing during the call, not a trace of
//! the request: another request handled at the same time shows too.
//! `sample` reports have no time per sample, so native windows have no
//! timeline and cannot be sliced. A Node sample's time is V8's clock
//! placed on earwig's, to within [`crate::model::SampleTimeline::clock_error_us`];
//! a sample that close to the call's first or last byte may belong just
//! outside it.
//!
//! Bounds: one timeline keeps at most [`MAX_TIMELINE_SAMPLES`] samples,
//! and a list of profiles (the session's, the window's) holds at most
//! [`TIMELINE_BYTES`] of timelines: past that the oldest windows lose
//! theirs first ([`keep_budget`]) and say so
//! ([`ProfileSample::timelines_shed`]); timelines unused for a day go too
//! ([`expire`]).

use std::collections::{BTreeMap, HashMap};

use crate::model::{
    CallNode, ExactCall, FunctionTime, Millis, ProfileSample, ProfileSource, TimedFrame,
};
use crate::profile::callpath::{CallPath, PathAcc};
use crate::profile::tree::{prune, rollup};

/// The most bytes of timelines one list of profiles holds (about 2
/// million samples).
pub const TIMELINE_BYTES: usize = 16 << 20;
/// The most samples one process's timeline keeps for one window.
pub const MAX_TIMELINE_SAMPLES: usize = 400_000;
/// A call's lane is cut into at most this many stretches, each at least
/// two sampling intervals long (shorter ones would show the sampler's
/// rhythm as gaps).
pub const LANE_BUCKETS: usize = 120;
/// Fewer busy samples than this in a call say too little to read.
pub const FEW_SAMPLES: u64 = 10;
/// The most garbage collections one process's timeline keeps for one
/// window.
pub const MAX_GC_EVENTS: usize = 10_000;
/// The most step labels one timeline keeps.
pub const MAX_STEP_LABELS: usize = 10_000;
/// The most exactly timed step calls one timeline keeps (the agent sends
/// at most as many per window; past it they are counted as lost).
pub const MAX_EXACT_CALLS: usize = 10_000;
/// The most threads one timeline names with their OS id.
pub const MAX_THREADS: usize = 1_000;

/// Keep `profiles` (oldest first) under [`TIMELINE_BYTES`] of timelines:
/// the oldest windows let theirs go first. Returns true when one was
/// let go.
pub fn keep_budget(profiles: &mut [ProfileSample]) -> bool {
    keep_budget_of(profiles, TIMELINE_BYTES)
}

/// [`keep_budget`] with another budget (tests).
pub fn keep_budget_of(profiles: &mut [ProfileSample], budget: usize) -> bool {
    let mut total: usize = profiles.iter().map(ProfileSample::timeline_bytes).sum();
    let mut shed = false;
    for p in profiles.iter_mut() {
        if total <= budget {
            break;
        }
        let w = p.timeline_bytes();
        if p.shed_timelines() {
            total = total.saturating_sub(w);
            shed = true;
        }
    }
    shed
}

/// Let go of the timelines of windows not used since `before_ms`:
/// `used` says when a window's timelines were last read (its own time
/// when never). Returns how many windows let theirs go.
pub fn expire(
    profiles: &mut [ProfileSample],
    before_ms: Millis,
    used: impl Fn(&ProfileSample) -> Millis,
) -> usize {
    let mut n = 0;
    for p in profiles.iter_mut() {
        if !p.timelines.is_empty() && used(p).max(p.ts_ms) < before_ms && p.shed_timelines() {
            n += 1;
        }
    }
    n
}

/// Busy and waiting samples in one stretch of a call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bucket {
    pub busy: u32,
    pub waiting: u32,
}

/// One process's samples during a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessSlice {
    pub pid: u32,
    /// `python3.13 (pid 4242)`.
    pub process: String,
    pub source: ProfileSource,
    /// The time one sample of a thread stands for in this call: the
    /// windows' average time between samples, or less when the call's
    /// samples are denser than that (the covered time over the busiest
    /// thread's samples).
    pub interval_us: u64,
    /// How much of the call sampling covered (windows have small gaps
    /// between them, and may start after the call did).
    pub covered_us: u64,
    /// Samples in the call (all threads), and those of a waiting thread.
    pub samples: u64,
    pub waiting: u64,
    pub threads: u32,
    /// Most self time first.
    pub functions: Vec<FunctionTime>,
    /// Threads, then frames, as a window's call tree.
    pub call_tree: CallNode,
    /// Stretches of the call, first to last: up to [`LANE_BUCKETS`], each
    /// about two sampling intervals.
    pub lane: Vec<Bucket>,
    /// A window's times stopped part way (its bound): some of the call's
    /// samples may be missing.
    pub cut: bool,
    /// Windows that overlapped the call.
    pub windows: usize,
    /// How far the samples' times may be off earwig's clock, either way
    /// (the most of its windows; 0 for earwig's agent).
    pub clock_error_us: u64,
    /// The call told in order: its call path by thread, its steps, its
    /// garbage collections ([`crate::profile::callpath`]).
    pub path: CallPath,
}

impl ProcessSlice {
    pub fn busy(&self) -> u64 {
        self.samples.saturating_sub(self.waiting)
    }

    /// Too few busy samples to say where the time went.
    pub fn few(&self) -> bool {
        self.busy() < FEW_SAMPLES
    }
}

/// What the timelines say about one call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallSlice {
    /// The call, microseconds since the epoch.
    pub start_us: u64,
    pub end_us: u64,
    /// Processes with samples in the call, busiest first.
    pub processes: Vec<ProcessSlice>,
    /// Windows that overlapped the call but had let their timelines go.
    pub shed_windows: usize,
    /// Windows without timelines that overlapped it (`sample`, or a Node
    /// window whose clock could not be matched).
    pub untimed: Vec<UntimedWindow>,
}

/// A window that overlapped the call but has no times per sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntimedWindow {
    pub pid: u32,
    pub source: ProfileSource,
    pub process: Option<String>,
    pub ts_ms: Millis,
    pub duration_ms: u64,
    /// Why its profiler's times are missing ([`ProfileSample::untimed_reason`]);
    /// `None` for a profiler that has none (`sample`).
    pub reason: Option<String>,
}

impl CallSlice {
    pub fn span_us(&self) -> u64 {
        self.end_us.saturating_sub(self.start_us).max(1)
    }
}

/// A call tree under construction, children found by (module, function).
#[derive(Default)]
struct Builder {
    node: Option<CallNode>,
    kids: Vec<Builder>,
    index: HashMap<(String, String), usize>,
    self_samples: u64,
}

impl Builder {
    fn at(&mut self, key: (String, String), make: impl FnOnce() -> CallNode) -> &mut Builder {
        let i = match self.index.get(&key) {
            Some(i) => *i,
            None => {
                self.kids.push(Builder {
                    node: Some(make()),
                    ..Builder::default()
                });
                self.index.insert(key, self.kids.len() - 1);
                self.kids.len() - 1
            }
        };
        &mut self.kids[i]
    }

    fn finish(self, root_name: &str) -> CallNode {
        let mut n = self
            .node
            .unwrap_or_else(|| CallNode::leaf("", root_name, 0));
        n.children = self.kids.into_iter().map(|k| k.finish("")).collect();
        n.children.sort_by_key(|c| std::cmp::Reverse(c.samples));
        n.self_samples = self.self_samples;
        n.samples = self.self_samples + n.children.iter().map(|c| c.samples).sum::<u64>();
        n
    }
}

fn frame_node(f: &TimedFrame) -> CallNode {
    let mut n = CallNode::leaf(&f.module, &f.function, 0);
    n.self_samples = 0;
    n.namespace = f.namespace.clone();
    n.source = f.source.clone();
    n.origin = f.origin;
    n.waiting = f.waiting;
    n
}

#[derive(Default)]
struct Acc {
    process: String,
    source: ProfileSource,
    root: Builder,
    interval_sum: u64,
    covered_us: u64,
    samples: u64,
    lane: Vec<Bucket>,
    cut: bool,
    windows: usize,
    clock_error_us: u64,
    path: PathAcc,
}

/// The samples of `profiles` taken between `start_ms` and `end_ms` (a
/// call's first and last byte), per process.
pub fn slice_call(profiles: &[ProfileSample], start_ms: Millis, end_ms: Millis) -> CallSlice {
    slice_call_owning(profiles, start_ms, end_ms, &[])
}

/// [`slice_call`], with the frames of the `own` packages counted as the
/// app's in the call path (`profile_own_packages`;
/// [`super::callpath::own_package`]).
pub fn slice_call_owning(
    profiles: &[ProfileSample],
    start_ms: Millis,
    end_ms: Millis,
    own: &[String],
) -> CallSlice {
    let start_us = start_ms.saturating_mul(1000);
    // A call within one millisecond still has that millisecond.
    let end_us = end_ms.max(start_ms + 1).saturating_mul(1000);
    let span = end_us - start_us;
    let mut out = CallSlice {
        start_us,
        end_us,
        ..CallSlice::default()
    };
    let mut by_pid: BTreeMap<u32, Acc> = BTreeMap::new();
    type Exact<'a> = (
        Vec<&'a ExactCall>,
        Vec<&'a (String, u64)>,
        Vec<&'a crate::model::ExactState>,
    );
    let mut exact_by_pid: HashMap<u32, Exact> = HashMap::new();
    for p in profiles {
        let p_start = p.ts_ms.saturating_mul(1000);
        let p_end = p_start + p.duration_ms.max(1) * 1000;
        let overlaps_window = p_start < end_us && p_end > start_us;
        if p.timelines.is_empty() {
            if overlaps_window {
                if p.timelines_shed {
                    out.shed_windows += 1;
                } else {
                    out.untimed.push(UntimedWindow {
                        pid: p.pid,
                        source: p.source,
                        process: p.process.clone(),
                        ts_ms: p.ts_ms,
                        duration_ms: p.duration_ms,
                        reason: p.untimed_reason.clone(),
                    });
                }
            }
            continue;
        }
        for t in &p.timelines {
            // Step calls timed exactly that overlap the call: a window
            // reports those that ended since the window before, so one
            // after the call can hold them.
            if !t.calls.is_empty() || !t.threads.is_empty() {
                let e = exact_by_pid.entry(t.pid).or_default();
                let before = e.0.len();
                for c in &t.calls {
                    if c.start_us < end_us && c.end_us > start_us {
                        e.0.push(c);
                    }
                }
                e.1.extend(t.threads.iter());
                if e.0.len() > before
                    && let Some(s) = &t.exact
                {
                    e.2.push(s);
                }
            }
            let t_end = t.start_us.saturating_add(t.span_us.max(1));
            let from = t.start_us.max(start_us);
            let to = t_end.min(end_us);
            if from >= to {
                continue;
            }
            let acc = by_pid.entry(t.pid).or_insert_with(|| {
                let n = (span / (2 * t.interval_us.max(1))).clamp(1, LANE_BUCKETS as u64);
                Acc {
                    lane: vec![Bucket::default(); n as usize],
                    path: PathAcc::owning(own),
                    ..Acc::default()
                }
            });
            acc.process = t.process.clone();
            acc.source = t.source;
            acc.interval_sum += t.interval_us.max(1);
            acc.covered_us += to - from;
            acc.windows += 1;
            acc.cut |= t.cut;
            acc.clock_error_us = acc.clock_error_us.max(t.clock_error_us);
            acc.path.next_timeline();
            if let Some(s) = &t.exact {
                acc.path.exact_state(s);
            }
            let local: Vec<u32> = t.frames.iter().map(|f| acc.path.frame(f)).collect();
            for g in &t.gc {
                acc.path.gc(
                    t.start_us + u64::from(g.at_us),
                    t.start_us + u64::from(g.end_us.max(g.at_us)),
                    u64::from(g.collected),
                );
            }
            let mut path_frames: Vec<u32> = Vec::new();
            let mut label_at = 0;
            for i in 0..t.len() {
                let at = t.start_us + u64::from(t.at_us[i]);
                if at < start_us || at >= end_us {
                    continue;
                }
                let Some(st) = t.stacks.get(t.stack[i] as usize) else {
                    continue;
                };
                let mut node = acc.root.at((String::new(), st.thread.clone()), || {
                    let mut n = CallNode::leaf("", &st.thread, 0);
                    n.self_samples = 0;
                    n.thread = true;
                    n
                });
                let mut waiting = false;
                path_frames.clear();
                for &fi in st.frames.iter().take(400) {
                    let Some(f) = t.frames.get(fi as usize) else {
                        continue;
                    };
                    waiting = f.waiting;
                    path_frames.push(local[fi as usize]);
                    node = node.at((f.module.clone(), f.function.clone()), || frame_node(f));
                }
                acc.path
                    .sample(at, &st.thread, &path_frames, t.fresh.get(i).copied());
                // Its step labels (sorted by sample, as the agent sends).
                while t
                    .labels
                    .get(label_at)
                    .is_some_and(|l| (l.sample as usize) < i)
                {
                    label_at += 1;
                }
                while let Some(l) = t.labels.get(label_at).filter(|l| l.sample as usize == i) {
                    acc.path.label(&path_frames, l.depth, &l.text);
                    label_at += 1;
                }
                node.self_samples += 1;
                acc.samples += 1;
                let n = acc.lane.len();
                let b = (((at - start_us) as u128 * n as u128) / span as u128) as usize;
                let b = &mut acc.lane[b.min(n - 1)];
                if waiting {
                    b.waiting += 1;
                } else {
                    b.busy += 1;
                }
            }
        }
    }
    for (pid, mut acc) in by_pid {
        if let Some((calls, threads, states)) = exact_by_pid.get(&pid) {
            for (name, id) in threads {
                acc.path.thread_native(name, *id);
            }
            for s in states {
                acc.path.exact_state(s);
            }
            for c in calls {
                acc.path.exact(c);
            }
        }
        let average_us = (acc.interval_sum / acc.windows.max(1) as u64).max(1);
        let path = acc.path.finish(start_us, end_us, average_us);
        // What one sample stands for in this call: the windows' average
        // time between samples, or less where the call's samples are
        // denser (V8 samples a busy thread more often than an idle one,
        // so its average overstates a busy call).
        let covered = acc.covered_us.min(span);
        let interval_us = match path.threads.iter().map(|t| t.samples).max() {
            Some(n) if n > 0 => average_us.min((covered / n).max(1)),
            _ => average_us,
        };
        let mut tree = acc.root.finish("all threads");
        let r = rollup(&tree, interval_us);
        prune(&mut tree, r.sample_count / 2000, 4000);
        out.processes.push(ProcessSlice {
            pid,
            process: acc.process,
            source: acc.source,
            interval_us,
            covered_us: acc.covered_us.min(span),
            samples: acc.samples,
            waiting: r.waiting_samples,
            threads: r.threads,
            functions: r.functions,
            call_tree: tree,
            lane: acc.lane,
            cut: acc.cut,
            windows: acc.windows,
            clock_error_us: acc.clock_error_us,
            path,
        });
    }
    out.processes
        .sort_by_key(|p| (std::cmp::Reverse(p.busy()), p.pid));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CodeOrigin, SampleTimeline, TimedStack};

    fn frame(function: &str, module: &str, waiting: bool) -> TimedFrame {
        TimedFrame {
            function: function.into(),
            module: module.into(),
            namespace: Some("your code".into()),
            source: Some(format!("{module}.py:1")),
            origin: Some(CodeOrigin::App),
            waiting,
        }
    }

    /// pid 7: 1 s from t=1000 ms, a sample every 5 ms: the handler from
    /// 1200 to 1400 ms, the main thread waiting in select throughout.
    fn timeline(pid: u32) -> SampleTimeline {
        let mut t = SampleTimeline {
            pid,
            process: format!("python3 (pid {pid})"),
            source: ProfileSource::PythonAgent,
            start_us: 1_000_000,
            span_us: 1_000_000,
            interval_us: 5000,
            frames: vec![
                frame("serve_forever", "socketserver", false),
                frame("select", "selectors", true),
                frame("handle", "app", false),
                frame("crunch", "app", false),
            ],
            stacks: vec![
                TimedStack {
                    thread: "MainThread".into(),
                    frames: vec![0, 1],
                },
                TimedStack {
                    thread: "Thread-1".into(),
                    frames: vec![2, 3],
                },
            ],
            ..SampleTimeline::default()
        };
        for i in 0..200u32 {
            let at = i * 5000;
            t.at_us.push(at);
            t.stack.push(0);
            if (200_000..400_000).contains(&at) {
                t.at_us.push(at);
                t.stack.push(1);
            }
        }
        t
    }

    fn window(ts_ms: Millis, timelines: Vec<SampleTimeline>) -> ProfileSample {
        let mut p = ProfileSample::empty(7, ts_ms, ProfileSource::PythonAgent);
        p.duration_ms = 1000;
        p.timelines = timelines;
        p
    }

    #[test]
    fn only_the_calls_samples_count() {
        let p = window(1000, vec![timeline(7)]);
        let s = slice_call(std::slice::from_ref(&p), 1200, 1400);
        assert_eq!(s.processes.len(), 1);
        let ps = &s.processes[0];
        // 40 rounds: 40 waiting (main), 40 busy (handler).
        assert_eq!(ps.samples, 80);
        assert_eq!(ps.waiting, 40);
        assert_eq!(ps.busy(), 40);
        assert!(!ps.few());
        assert_eq!(ps.covered_us, 200_000);
        let crunch = ps
            .functions
            .iter()
            .find(|f| f.function == "crunch")
            .unwrap();
        assert_eq!(crunch.self_samples, 40);
        assert_eq!(crunch.self_us, 40 * 5000);
        assert_eq!(ps.call_tree.samples, 80);
        assert_eq!(ps.threads, 2);
        // The lane: 200 ms at 5 ms a sample is 20 stretches of two
        // rounds, each with the handler busy and the main thread waiting
        // (no gaps from the sampler's rhythm).
        assert_eq!(ps.lane.len(), 20);
        assert!(ps.lane.iter().all(|b| b.busy == 2 && b.waiting == 2));
        // A long call stops at LANE_BUCKETS stretches.
        let s = slice_call(std::slice::from_ref(&p), 1000, 2000);
        assert_eq!(s.processes[0].lane.len(), 100);
        let s = slice_call(std::slice::from_ref(&p), 0, 10_000);
        assert_eq!(s.processes[0].lane.len(), LANE_BUCKETS);
        // A call before the handler ran: waiting only, and too few.
        let s = slice_call(std::slice::from_ref(&p), 1100, 1150);
        let ps = &s.processes[0];
        assert_eq!(ps.busy(), 0);
        assert_eq!(ps.waiting, 10);
        assert!(ps.few());
        assert!(!ps.functions.iter().any(|f| f.function == "crunch"));
    }

    #[test]
    fn a_call_across_two_windows_and_one_outside_any() {
        let mut second = timeline(7);
        second.start_us = 2_050_000;
        let a = window(1000, vec![timeline(7)]);
        let b = window(2050, vec![second]);
        // 1900..2150: 100 ms of the first window, then a 50 ms gap, then
        // 100 ms of the second.
        let s = slice_call(&[a.clone(), b.clone()], 1900, 2150);
        let ps = &s.processes[0];
        assert_eq!(ps.windows, 2);
        assert_eq!(ps.covered_us, 200_000);
        assert_eq!(ps.samples, 20 + 20);
        // Nothing overlaps: no process.
        let s = slice_call(&[a, b], 5000, 6000);
        assert!(s.processes.is_empty());
    }

    #[test]
    fn processes_are_kept_apart_busiest_first() {
        let mut quiet = timeline(9);
        quiet.process = "python3 (pid 9)".into();
        quiet.stack.iter_mut().for_each(|s| *s = 0);
        let p = window(1000, vec![quiet, timeline(7)]);
        let s = slice_call(&[p], 1200, 1400);
        assert_eq!(
            s.processes.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [7, 9]
        );
        assert_eq!(s.processes[1].busy(), 0);
    }

    #[test]
    fn untimed_and_shed_windows_are_named() {
        let mut native = window(1000, Vec::new());
        native.source = ProfileSource::Sample;
        let mut shed = window(1000, vec![timeline(7)]);
        assert!(shed.shed_timelines());
        let s = slice_call(&[native, shed], 1200, 1400);
        assert!(s.processes.is_empty());
        assert_eq!(s.untimed.len(), 1);
        assert_eq!(s.untimed[0].source, ProfileSource::Sample);
        assert_eq!(s.shed_windows, 1);
    }

    #[test]
    fn garbage_indices_are_skipped_not_panics() {
        let mut t = timeline(7);
        t.stack.push(99);
        t.at_us.push(300_000);
        t.stacks.push(TimedStack {
            thread: "x".into(),
            frames: vec![42, 0],
        });
        t.stack.push(2);
        t.at_us.push(300_000);
        t.at_us.push(1); // longer than `stack`: ignored
        let s = slice_call(&[window(1000, vec![t])], 1200, 1400);
        assert_eq!(s.processes[0].samples, 81);
        // A call with no length still has its millisecond.
        let s = slice_call(&[window(1000, vec![timeline(7)])], 1300, 1300);
        assert_eq!(s.span_us(), 1000);
        assert_eq!(s.processes[0].samples, 2);
    }

    #[test]
    fn the_budget_sheds_the_oldest_windows_first_and_says_so() {
        let mut ps: Vec<ProfileSample> = (0..5)
            .map(|i| window(1000 + i * 1000, vec![timeline(7)]))
            .collect();
        let one = ps[0].timeline_bytes();
        assert!(one > 1000, "{one}");
        assert!(keep_budget_of(&mut ps, one * 3));
        let kept: Vec<bool> = ps.iter().map(|p| !p.timelines.is_empty()).collect();
        assert_eq!(kept, [false, false, true, true, true]);
        assert!(ps[0].timelines_shed && ps[1].timelines_shed);
        assert!(!ps[4].timelines_shed);
        let total: usize = ps.iter().map(ProfileSample::timeline_bytes).sum();
        assert!(total <= one * 3);
        assert!(!keep_budget_of(&mut ps, one * 3), "nothing more to shed");
    }

    fn with_exact(mut t: SampleTimeline, n: u64) -> SampleTimeline {
        t.threads = vec![("Thread-1".into(), 77)];
        t.exact = Some(crate::model::ExactState {
            on: true,
            ..Default::default()
        });
        t.calls = (0..n)
            .map(|i| ExactCall {
                seq: i + 1,
                start_us: 1_250_000 + i * 10,
                end_us: 1_250_000 + i * 10 + 5,
                thread: "Thread-1".into(),
                native: 77,
                label: format!("node_id=n{i}"),
                function: "run".into(),
                ..ExactCall::default()
            })
            .collect();
        t
    }

    #[test]
    fn exact_calls_reported_by_a_later_window_belong_to_the_call() {
        // The call ran in the first window; its step ended there but the
        // agent reported it with the next window.
        let mut later = with_exact(timeline(7), 1);
        later.start_us = 2_050_000;
        let ps = [window(1000, vec![timeline(7)]), window(2050, vec![later])];
        let s = slice_call(&ps, 1200, 1400);
        let path = &s.processes[0].path;
        assert_eq!(path.home_native, Some(77));
        assert!(
            path.exact.iter().any(|r| r.is_step() && r.name() == "n0"),
            "{:?}",
            path.exact
        );
        // A call the step does not overlap does not get it.
        let s = slice_call(&ps, 1300, 1400);
        assert!(s.processes[0].path.exact.iter().all(|r| !r.is_step()));
    }

    #[test]
    fn exact_calls_count_toward_the_budget_and_go_after_a_day() {
        let plain = window(1000, vec![timeline(7)]).timeline_bytes();
        let mut ps = vec![
            window(1000, vec![with_exact(timeline(7), 2000)]),
            window(2000, vec![with_exact(timeline(7), 2000)]),
        ];
        let heavy = ps[0].timeline_bytes();
        assert!(
            heavy > plain + 2000 * std::mem::size_of::<ExactCall>(),
            "{heavy} {plain}"
        );
        // The bound: the oldest window's timeline (and its calls) goes.
        assert!(keep_budget_of(&mut ps, heavy + heavy / 2));
        assert!(ps[0].timelines.is_empty() && !ps[1].timelines.is_empty());
        // The day rule: unused for a day, the calls go with the timeline.
        let day = crate::aging::UNUSED_MS;
        assert_eq!(expire(&mut ps, 2000 + day + 1, |_| 0), 1);
        assert!(ps.iter().all(|p| p.timelines.is_empty()));
        assert!(
            slice_call(&ps, 1200, 1400)
                .processes
                .iter()
                .all(|p| p.path.exact.is_empty())
        );
    }

    #[test]
    fn timelines_unused_for_a_day_go() {
        let day = crate::aging::UNUSED_MS;
        let mut ps = vec![
            window(1000, vec![timeline(7)]),
            window(2000, vec![timeline(7)]),
        ];
        // Window 0 was read an hour ago; window 1 never since it came.
        let now = 2000 + day + 10;
        let used = |p: &ProfileSample| if p.ts_ms == 1000 { now - 3_600_000 } else { 0 };
        assert_eq!(expire(&mut ps, now - day, used), 1);
        assert!(!ps[0].timelines.is_empty());
        assert!(ps[1].timelines.is_empty() && ps[1].timelines_shed);
        // A day later still, nothing read it: it goes too.
        assert_eq!(expire(&mut ps, now + day, used), 1);
        assert!(ps.iter().all(|p| p.timelines.is_empty()));
    }
}
