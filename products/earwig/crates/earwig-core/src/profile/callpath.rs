//! One call told as a story: the call path (who called whom, how long
//! each took), the steps in time order, the outbound work the process did
//! meanwhile, its memory and garbage collection, and one sentence that
//! sums it up. Built from what [`crate::profile::timeline::slice_call`]
//! already cut out of the sampling windows, for the open row only (the
//! Profile pane), never stored per call.
//!
//! Everything here comes from samples taken every few milliseconds, not
//! from a trace: a function shorter than one sample can be missed, and
//! times are samples × the interval between them.
//!
//! - [`CallPath`]: per process, the call tree by thread with each
//!   function's total, own ("self") and waiting samples ([`PathNode`]);
//!   [`fold_framework`] folds the runtime's and libraries' frames into
//!   one line so the app's own functions are what one reads.
//! - Steps: the app's functions directly under the handler (the
//!   outermost app frames every busy sample passes through: the
//!   "spine"), in the order they ran ([`Segment`], [`Step`]), with
//!   waiting and "not sampled" stretches named.
//! - [`outbound_during`]: the outbound flows a process made while the
//!   call ran. Matched by time and process only: earwig cannot tell
//!   which inbound call caused an outbound one, so concurrent calls can
//!   mix in, and the words say so.
//! - [`ProcessDuring`]: the process's memory and CPU read around the
//!   call (once a second, the whole process).
//! - [`summary`]: the sentence at the top.

use std::collections::HashMap;

use crate::model::{CodeOrigin, Direction, ExactCall, ExactState, Flow, Millis, TimedFrame};
use crate::overview::ResourceSample;
use crate::table::{FlowColumn, Tabular, human_bytes, human_us};

/// The most tree nodes one process's call path keeps (past it, deeper
/// frames count toward the deepest node kept, and the path says so).
pub const MAX_PATH_NODES: usize = 5000;
/// The deepest frame kept (as the window's call tree: 400).
pub const MAX_DEPTH: usize = 400;
/// The most samples one call's flow reads per process (past it the flow
/// stops, and says so).
pub const MAX_RECORDS: usize = 500_000;
/// The most step labels one call keeps (records' references to them).
const MAX_LABELS_KEPT: usize = 100_000;
/// The flow is cut into at most this many stretches.
pub const MAX_SEGMENTS: usize = 40;
/// The most outbound flows listed for one call.
pub const MAX_OUTBOUND: usize = 200;
/// The most garbage collections drawn for one call.
pub const MAX_GC_SHOWN: usize = 200;
/// A child holding this share (per mille) of its parent's busy samples
/// is part of the spine (the handler's chain of single callees).
const SPINE_PER_MILLE: u64 = 900;
/// Below the handler the spine goes deeper only on this many busy
/// samples.
const MIN_SPINE_SAMPLES: u64 = 8;

/// A frame of the call path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PathFrame {
    pub function: String,
    pub module: String,
    pub namespace: Option<String>,
    pub source: Option<String>,
    pub origin: Option<CodeOrigin>,
    pub waiting: bool,
    /// For a step: the locals the user named, as read when this call of
    /// it began (`node_id=agentExecutor_react0001`;
    /// `profile_step_labels`).
    pub label: Option<String>,
}

impl PathFrame {
    pub fn of(f: &TimedFrame) -> PathFrame {
        PathFrame {
            function: f.function.clone(),
            module: f.module.clone(),
            namespace: f.namespace.clone(),
            source: f.source.clone(),
            origin: f.origin,
            waiting: f.waiting,
            label: None,
        }
    }

    /// The app's own code.
    pub fn is_app(&self) -> bool {
        self.origin == Some(CodeOrigin::App)
    }

    /// The runtime's or a library's own frame, folded by default: not the
    /// app's, not a wait (where a thread waits is worth seeing), and not
    /// one of V8's named states (`(program)`, `(garbage collector)`).
    pub fn is_framework(&self) -> bool {
        self.origin.is_some() && !self.is_app() && !self.waiting && !self.function.starts_with('(')
    }

    /// The package a framework frame belongs to (`starlette`, `stdlib`,
    /// `node`), for the folded line.
    pub fn package(&self) -> String {
        match self.namespace.as_deref() {
            Some(n) if !n.is_empty() && n != "your code" => n.to_string(),
            _ => self.module.clone(),
        }
    }

    /// What ran, outside the app's code: `(garbage collector)`, or `in
    /// socketserver`.
    pub fn outside_label(&self) -> String {
        if self.function.starts_with('(') {
            self.function.clone()
        } else {
            format!("in {}", self.module)
        }
    }
}

/// A line of the call path: a function, or framework frames folded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathKind {
    Frame(PathFrame),
    /// `frames` framework frames folded into one line; the packages they
    /// are in (at most four).
    Folded {
        frames: u32,
        packages: Vec<String>,
    },
}

/// A node of a call path. Counts are samples of one thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathNode {
    pub kind: PathKind,
    /// Samples with this frame on the stack here (its time with what it
    /// called).
    pub samples: u64,
    /// Samples with this frame on top (its own code).
    pub self_samples: u64,
    /// Samples under it in which the thread was waiting.
    pub waiting: u64,
    /// Busiest first.
    pub children: Vec<PathNode>,
}

impl PathNode {
    pub fn busy(&self) -> u64 {
        self.samples.saturating_sub(self.waiting)
    }

    /// The function's name, or the folded line's words.
    pub fn name(&self) -> String {
        match &self.kind {
            PathKind::Frame(f) => f.function.clone(),
            PathKind::Folded { frames, packages } => format!(
                "… {frames} framework frame{}{}",
                if *frames == 1 { "" } else { "s" },
                if packages.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", packages.join(", "))
                }
            ),
        }
    }

    pub fn frame(&self) -> Option<&PathFrame> {
        match &self.kind {
            PathKind::Frame(f) => Some(f),
            PathKind::Folded { .. } => None,
        }
    }

    pub fn node_count(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(PathNode::node_count)
            .sum::<usize>()
    }

    fn same_line(&self, o: &PathNode) -> bool {
        match (&self.kind, &o.kind) {
            (PathKind::Frame(a), PathKind::Frame(b)) => {
                a.function == b.function && a.module == b.module
            }
            (PathKind::Folded { .. }, PathKind::Folded { .. }) => true,
            _ => false,
        }
    }
}

/// One thread's call path during the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadPath {
    pub thread: String,
    pub samples: u64,
    pub waiting: u64,
    /// The outermost frames, busiest first.
    pub top: Vec<PathNode>,
}

impl ThreadPath {
    pub fn busy(&self) -> u64 {
        self.samples.saturating_sub(self.waiting)
    }
}

/// What a stretch of the call was spent on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum StepWhat {
    /// One of the app's steps (a function under the handler), and which
    /// call of it this is when the call ran it more than once (`run #2`;
    /// 0: once, or the profiler cannot tell calls apart).
    Step(PathFrame, u32),
    /// The handler's own code, between its steps.
    Own(PathFrame),
    /// Running, but outside the app's code (the runtime, a library, the
    /// framework before or after the handler).
    Outside(String),
    /// Waiting outside the app's code (the event loop idle, the server
    /// waiting for the next request).
    Waiting(String),
    /// No sample: between two sampling windows.
    NotSampled,
}

impl StepWhat {
    pub fn label(&self) -> String {
        match self {
            StepWhat::Step(f, n) => {
                let mut s = f.function.clone();
                if *n > 0 {
                    s.push_str(&format!(" #{n}"));
                }
                if let Some(l) = &f.label {
                    s.push_str(&format!(" [{l}]"));
                }
                s
            }
            StepWhat::Own(f) => format!("{} (own code)", f.function),
            StepWhat::Outside(l) => l.clone(),
            StepWhat::Waiting(l) => format!("waiting ({l})"),
            StepWhat::NotSampled => "not sampled".into(),
        }
    }

    /// The app's code (a step or the handler's own).
    pub fn is_app(&self) -> bool {
        matches!(self, StepWhat::Step(..) | StepWhat::Own(_))
    }

    pub fn frame(&self) -> Option<&PathFrame> {
        match self {
            StepWhat::Step(f, _) | StepWhat::Own(f) => Some(f),
            _ => None,
        }
    }
}

/// A stretch of the call, in time order. Times are microseconds from the
/// call's first byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub from_us: u64,
    pub to_us: u64,
    pub what: StepWhat,
    pub samples: u32,
    /// Of `samples`, those of a waiting thread.
    pub waiting: u32,
}

impl Segment {
    pub fn us(&self) -> u64 {
        self.to_us.saturating_sub(self.from_us)
    }
}

/// A step and everything the flow says about it (all its stretches).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub what: StepWhat,
    /// When it first ran (from the call's first byte).
    pub first_us: u64,
    pub last_us: u64,
    /// Its stretches' time together.
    pub us: u64,
    pub samples: u32,
    pub waiting: u32,
    /// The function the samples most often ended in, when it is not the
    /// step itself (`fib` under `work`).
    pub mostly: Option<String>,
}

impl Step {
    pub fn busy_samples(&self) -> u32 {
        self.samples.saturating_sub(self.waiting)
    }
}

/// Garbage collections during the call: the agent's (Python's
/// `gc.callbacks`), or V8's `(garbage collector)` samples.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcSummary {
    /// Collections that started during the call (Python).
    pub collections: u32,
    /// Their pauses together.
    pub pause_us: u64,
    /// Objects they freed together (Python).
    pub collected: u64,
    /// Samples taken in V8's garbage collector (Node).
    pub samples: u64,
    /// Each collection's stretch, from the call's first byte (at most
    /// [`MAX_GC_SHOWN`]).
    pub spans: Vec<(u64, u64)>,
}

/// What one process did during the call, beyond its totals.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallPath {
    /// Busiest thread first.
    pub threads: Vec<ThreadPath>,
    /// What ran, in time order (the busiest relevant thread at each
    /// moment).
    pub flow: Vec<Segment>,
    /// The steps, in the order they first ran.
    pub steps: Vec<Step>,
    /// The handler's chain down to where the steps hang (`do_GET` →
    /// `run_workflow`): the outermost app frames every busy sample passed
    /// through.
    pub spine: Vec<PathFrame>,
    pub gc: GcSummary,
    /// Calls the user's step labels name (`profile_step_labels`), at any
    /// depth, in the order they began: a workflow's nodes, inside the
    /// step that ran them.
    pub labelled: Vec<LabelledCall>,
    /// The call's own thread, when the samples show it (where its handler
    /// started, else the first under it): the flow, steps and named calls
    /// are that thread's. Other threads under the same handler are other
    /// calls in flight.
    pub home: Option<String>,
    /// A bound stopped the path or the flow part way.
    pub truncated: bool,
    /// The call's steps timed exactly (earwig's Python agent on 3.12+,
    /// [`crate::model::SampleTimeline::calls`]), in order, nested ones
    /// under their parent, with the time outside them as their own rows.
    /// Empty when no step call was timed exactly during the call.
    pub exact: Vec<ExactStep>,
    /// Whether step calls were timed exactly while the call ran, and if
    /// not why (`None`: no step labels or functions were set).
    pub exact_state: Option<ExactState>,
    /// The OS's id of the call's own thread ([`CallPath::home`]), when the
    /// agent named it: an outbound call written by this thread was made by
    /// this call ([`Flow::thread`]).
    pub home_native: Option<u64>,
}

/// The most exact step rows one call lists (past it the rest are not
/// shown, and the path says `truncated`).
pub const MAX_EXACT_SHOWN: usize = 500;
/// The most exact calls one call reads (those overlapping it).
pub const MAX_EXACT_READ: usize = 20_000;
/// Time outside the steps shorter than this gets no row of its own.
const GAP_MIN_US: u64 = 500;

/// A row of the Steps when steps were timed exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExactStep {
    pub what: ExactWhat,
    /// From the call's first byte (a call that began before it: 0, and
    /// `early`).
    pub from_us: u64,
    pub to_us: u64,
    pub early: bool,
    /// How deep it runs inside other steps (0: directly in the call).
    pub depth: u8,
    /// Samples of its thread inside it, and those waiting.
    pub samples: u32,
    pub waiting: u32,
    /// Garbage collections that began inside it, and their pauses.
    pub gc_collections: u32,
    pub gc_pause_us: u64,
}

impl ExactStep {
    pub fn us(&self) -> u64 {
        self.to_us.saturating_sub(self.from_us)
    }

    /// A step (exact or seen by samples), not the time between steps.
    pub fn is_step(&self) -> bool {
        !matches!(self.what, ExactWhat::Gap(..))
    }

    /// The step's name (`agentExecutor_react0001`), or the gap's words.
    pub fn name(&self) -> String {
        match &self.what {
            ExactWhat::Call(c) => c.name().to_string(),
            ExactWhat::Sampled(l) => l
                .label
                .split_once('=')
                .filter(|_| !l.label.contains(", "))
                .map_or_else(|| l.label.clone(), |(_, v)| v.to_string()),
            ExactWhat::Gap(p, _) => p.words().to_string(),
        }
    }

    /// The function it ran (`call_node.<locals>.run`).
    pub fn function(&self) -> Option<&str> {
        match &self.what {
            ExactWhat::Call(c) => Some(&c.function),
            ExactWhat::Sampled(l) => Some(&l.frame.function),
            ExactWhat::Gap(..) => None,
        }
    }
}

/// What an [`ExactStep`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExactWhat {
    /// A call timed at its start and end.
    Call(ExactCall),
    /// A labelled call seen only by samples: the first call of a function
    /// before earwig timed it (only `profile_step_labels` set), so its
    /// times are a sample's.
    Sampled(LabelledCall),
    /// Time outside any step, and what the samples say ran then, most
    /// first (`fetch_definition`, 17 ms).
    Gap(GapPlace, Vec<(String, u64)>),
}

/// Where time outside the steps lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapPlace {
    Before,
    Between,
    After,
}

impl GapPlace {
    pub fn words(self) -> &'static str {
        match self {
            GapPlace::Before => "before the first step",
            GapPlace::Between => "between steps",
            GapPlace::After => "after the last step",
        }
    }
}

/// One call of a function, named by the locals the user asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LabelledCall {
    pub frame: PathFrame,
    /// `node_id=agentExecutor_react0001`.
    pub label: String,
    /// Its first and last sample (µs from the call's start).
    pub first_us: u64,
    pub last_us: u64,
    pub samples: u32,
    pub waiting: u32,
}

/// The most labelled calls one call lists.
pub const MAX_LABELLED: usize = 200;

impl CallPath {
    pub fn node_count(&self) -> usize {
        self.threads
            .iter()
            .map(|t| t.top.iter().map(PathNode::node_count).sum::<usize>() + 1)
            .sum()
    }

    /// The steps by time, largest first (the app's own work only).
    pub fn largest_steps(&self, n: usize) -> Vec<&Step> {
        let mut v: Vec<&Step> = self.steps.iter().filter(|s| s.what.is_app()).collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.us));
        v.truncate(n);
        v
    }
}

// ---------------------------------------------------------------- building

/// One sample of the call, kept until the call's samples are read.
#[derive(Clone, Copy, Debug)]
struct Record {
    at_us: u64,
    thread: u32,
    /// An interned chain of the stack's app frames (outermost first).
    chain: u32,
    /// The deepest frame, for a sample outside the app's code.
    leaf: u32,
    busy: bool,
    /// The timeline (and so the round) it came from.
    round: u64,
    /// Where in `chain` the frames new since this thread's sample before
    /// begin (a new call); `u16::MAX`: unknown.
    fresh_app: u16,
    /// Its step labels: `labels[label_at..label_at + label_n]`.
    label_at: u32,
    label_n: u8,
}

#[derive(Default)]
struct ANode {
    frame: u32,
    children: Vec<u32>,
    samples: u64,
    self_samples: u64,
    waiting: u64,
}

/// Gathers one process's samples during a call ([`slice_call`] feeds it).
///
/// [`slice_call`]: crate::profile::timeline::slice_call
#[derive(Default)]
pub struct PathAcc {
    frames: Vec<PathFrame>,
    frame_ix: HashMap<(String, String), u32>,
    threads: Vec<String>,
    thread_ix: HashMap<String, u32>,
    /// Per thread, its root node in `nodes`.
    roots: Vec<u32>,
    nodes: Vec<ANode>,
    child_ix: HashMap<(u32, u32), u32>,
    chains: Vec<Vec<u32>>,
    chain_ix: HashMap<Vec<u32>, u32>,
    records: Vec<Record>,
    truncated: bool,
    gc: Vec<(u64, u64, u64)>,
    gc_samples: u64,
    rounds: u64,
    /// Packages the user counts as their own code
    /// (`profile_own_packages`).
    own: Vec<String>,
    /// Step labels of records: (the frame's place in the record's app
    /// chain, the text's index in `label_texts`).
    labels: Vec<(u16, u32)>,
    label_texts: Vec<String>,
    label_ix: HashMap<String, u32>,
    /// Step calls timed exactly that overlap the call (each once).
    exact: Vec<ExactCall>,
    exact_seen: std::collections::HashSet<u64>,
    exact_state: Option<ExactState>,
    /// Threads' OS ids by name.
    natives: HashMap<String, u64>,
}

const NO_FRAME: u32 = u32::MAX;

/// `pattern` (`*` for any run of characters) matches all of `name`.
fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// Whether frame `f` is in one of the packages the user counts as theirs:
/// its package (`cfaas_engine`, `@acme/steps`) or its module's first
/// part (`cfaas_engine.dispatch` → `cfaas_engine`) matches a pattern.
pub fn own_package(patterns: &[String], f: &PathFrame) -> bool {
    if patterns.is_empty() || f.is_app() || f.waiting || f.function.starts_with('(') {
        return false;
    }
    let package = f.package();
    let top = f.module.split(['.', '/', ':']).next().unwrap_or("");
    patterns
        .iter()
        .any(|p| glob(p, &package) || (!top.is_empty() && glob(p, top)))
}

impl PathAcc {
    /// An accumulator that counts frames of `own` packages as the app's
    /// (`profile_own_packages`).
    pub fn owning(own: &[String]) -> PathAcc {
        PathAcc {
            own: own.to_vec(),
            ..PathAcc::default()
        }
    }

    /// A new timeline begins (its rounds are told apart from the last's).
    pub fn next_timeline(&mut self) {
        self.rounds += 1;
    }

    /// The global index of a timeline's frame (`local` maps them).
    pub fn frame(&mut self, f: &TimedFrame) -> u32 {
        let key = (f.module.clone(), f.function.clone());
        if let Some(i) = self.frame_ix.get(&key) {
            return *i;
        }
        let i = self.frames.len() as u32;
        let mut pf = PathFrame::of(f);
        if own_package(&self.own, &pf) {
            pf.origin = Some(CodeOrigin::App);
        }
        self.frames.push(pf);
        self.frame_ix.insert(key, i);
        i
    }

    /// One sample at `at_us` (absolute), thread `thread`, frames (global
    /// indices, outermost first). `fresh`: the depth of the outermost
    /// frame that is a new call since the thread's sample before
    /// ([`crate::model::SampleTimeline::fresh`]), when the profiler knows.
    pub fn sample(&mut self, at_us: u64, thread: &str, frames: &[u32], fresh: Option<u16>) {
        let t = match self.thread_ix.get(thread) {
            Some(t) => *t,
            None => {
                let t = self.threads.len() as u32;
                self.threads.push(thread.to_string());
                self.thread_ix.insert(thread.to_string(), t);
                self.nodes.push(ANode {
                    frame: NO_FRAME,
                    ..ANode::default()
                });
                self.roots.push((self.nodes.len() - 1) as u32);
                t
            }
        };
        let waiting = frames
            .last()
            .is_some_and(|f| self.frames[*f as usize].waiting);
        let mut at = self.roots[t as usize];
        self.bump(at, waiting);
        let frames = &frames[..frames.len().min(MAX_DEPTH)];
        for &f in frames {
            let next = match self.child_ix.get(&(at, f)) {
                Some(n) => *n,
                None if self.nodes.len() < MAX_PATH_NODES => {
                    self.nodes.push(ANode {
                        frame: f,
                        ..ANode::default()
                    });
                    let n = (self.nodes.len() - 1) as u32;
                    self.nodes[at as usize].children.push(n);
                    self.child_ix.insert((at, f), n);
                    n
                }
                None => {
                    self.truncated = true;
                    break;
                }
            };
            at = next;
            self.bump(at, waiting);
        }
        self.nodes[at as usize].self_samples += 1;
        if frames
            .last()
            .is_some_and(|f| self.frames[*f as usize].function == "(garbage collector)")
        {
            self.gc_samples += 1;
        }
        if self.records.len() >= MAX_RECORDS {
            self.truncated = true;
            return;
        }
        let chain: Vec<u32> = frames
            .iter()
            .copied()
            .filter(|f| self.frames[*f as usize].is_app())
            .collect();
        let chain = match self.chain_ix.get(&chain) {
            Some(c) => *c,
            None => {
                let c = self.chains.len() as u32;
                self.chain_ix.insert(chain.clone(), c);
                self.chains.push(chain);
                c
            }
        };
        self.records.push(Record {
            at_us,
            thread: t,
            chain,
            leaf: frames.last().copied().unwrap_or(NO_FRAME),
            busy: !waiting,
            round: self.rounds,
            label_at: u32::MAX,
            label_n: 0,
            fresh_app: match fresh {
                Some(d) if d != u16::MAX => frames
                    .iter()
                    .take(usize::from(d))
                    .filter(|f| self.frames[**f as usize].is_app())
                    .count() as u16,
                _ => u16::MAX,
            },
        });
    }

    /// A step label of the sample just added ([`PathAcc::sample`], the
    /// same `frames`): `text` read from the frame at `depth`. Kept when
    /// that frame is the app's; at most
    /// [`crate::profile::timeline::MAX_STEP_LABELS`] different texts.
    pub fn label(&mut self, frames: &[u32], depth: u16, text: &str) {
        let d = usize::from(depth);
        let Some(f) = frames.get(d) else {
            return;
        };
        if !self.frames[*f as usize].is_app() || self.labels.len() >= MAX_LABELS_KEPT {
            return;
        }
        let Some(r) = self.records.last_mut() else {
            return;
        };
        if r.label_n == u8::MAX {
            return;
        }
        let app = frames[..d]
            .iter()
            .filter(|f| self.frames[**f as usize].is_app())
            .count() as u16;
        let text_ix = match self.label_ix.get(text) {
            Some(i) => *i,
            None if self.label_texts.len() < crate::profile::timeline::MAX_STEP_LABELS => {
                let i = self.label_texts.len() as u32;
                self.label_texts.push(text.to_string());
                self.label_ix.insert(text.to_string(), i);
                i
            }
            None => return,
        };
        if r.label_at == u32::MAX || r.label_at as usize + r.label_n as usize != self.labels.len() {
            r.label_at = self.labels.len() as u32;
            r.label_n = 0;
        }
        self.labels.push((app, text_ix));
        r.label_n += 1;
    }

    /// A step call timed exactly that overlaps the call (once per process
    /// and `seq`; at most [`MAX_EXACT_READ`]).
    pub fn exact(&mut self, c: &ExactCall) {
        if self.exact.len() >= MAX_EXACT_READ {
            self.truncated = true;
            return;
        }
        if self.exact_seen.insert(c.seq) {
            self.exact.push(c.clone());
        }
    }

    /// Whether a window overlapping the call timed step calls exactly
    /// (the last one read wins, except that "on" beats "off").
    pub fn exact_state(&mut self, s: &ExactState) {
        let keep = self.exact_state.as_ref().is_some_and(|k| k.on && !s.on);
        if !keep {
            let lost = self.exact_state.as_ref().map_or(0, |k| k.lost);
            let mut s = s.clone();
            s.lost += lost;
            self.exact_state = Some(s);
        }
    }

    /// A thread's OS id ([`crate::model::SampleTimeline::threads`]).
    pub fn thread_native(&mut self, name: &str, id: u64) {
        if self.natives.len() < crate::profile::timeline::MAX_THREADS * 4 {
            self.natives.insert(name.to_string(), id);
        }
    }

    fn bump(&mut self, n: u32, waiting: bool) {
        let n = &mut self.nodes[n as usize];
        n.samples += 1;
        if waiting {
            n.waiting += 1;
        }
    }

    /// A garbage collection the agent saw: its start and end (absolute
    /// µs) and the objects it freed.
    pub fn gc(&mut self, start_us: u64, end_us: u64, collected: u64) {
        if self.gc.len() < 100_000 {
            self.gc.push((start_us, end_us, collected));
        }
    }

    fn node(&self, n: u32) -> PathNode {
        let a = &self.nodes[n as usize];
        let mut children: Vec<PathNode> = a.children.iter().map(|c| self.node(*c)).collect();
        children.sort_by_key(|c| std::cmp::Reverse(c.samples));
        PathNode {
            kind: PathKind::Frame(self.frames[a.frame as usize].clone()),
            samples: a.samples,
            self_samples: a.self_samples,
            waiting: a.waiting,
            children,
        }
    }

    /// The call path of the samples gathered: `start_us`..`end_us` is the
    /// call, `interval_us` the time between samples of a thread.
    pub fn finish(mut self, start_us: u64, end_us: u64, interval_us: u64) -> CallPath {
        let span = end_us.saturating_sub(start_us).max(1);
        let mut threads: Vec<ThreadPath> = self
            .roots
            .iter()
            .enumerate()
            .map(|(t, r)| {
                let a = &self.nodes[*r as usize];
                let mut top: Vec<PathNode> = a.children.iter().map(|c| self.node(*c)).collect();
                top.sort_by_key(|c| std::cmp::Reverse(c.samples));
                ThreadPath {
                    thread: self.threads[t].clone(),
                    samples: a.samples,
                    waiting: a.waiting,
                    top,
                }
            })
            .collect();
        threads.sort_by_key(|t| (std::cmp::Reverse(t.busy()), std::cmp::Reverse(t.samples)));

        // The spine: from the busy samples' app chains, the outermost
        // frames (nearly) all of them pass through.
        let spine = spine(&self.records, &self.chains, &self.frames);
        let spine_frames: Vec<PathFrame> = spine
            .iter()
            .map(|f| self.frames[*f as usize].clone())
            .collect();
        // Each sample's place: a step (the app frame just below the
        // spine), the handler's own code, or outside the app.
        let mut thread_score = vec![0u64; self.threads.len()];
        for r in &self.records {
            if r.busy && starts_with(&self.chains[r.chain as usize], &spine) && !spine.is_empty() {
                thread_score[r.thread as usize] += 1;
            }
        }
        // Which call of its step function each sample is in: a new one
        // when the step's frame is new since the thread's sample before
        // (the agent tells; Node's profiler cannot, so calls that follow
        // each other directly read as one).
        self.records.sort_by_key(|r| (r.round, r.at_us));
        let mut calls: Vec<u32> = vec![0; self.records.len()];
        // Per (thread, step frame, call): the label read when it began.
        let mut call_label: HashMap<(u32, u32, u32), u32> = HashMap::new();
        {
            let mut count: HashMap<u32, u32> = HashMap::new();
            let mut current: HashMap<(u32, u32), u32> = HashMap::new();
            let d = spine.len();
            for (i, r) in self.records.iter().enumerate() {
                let chain = &self.chains[r.chain as usize];
                if spine.is_empty() || !starts_with(chain, &spine) {
                    continue;
                }
                let Some(f) = chain.get(d) else {
                    continue;
                };
                let new = r.fresh_app != u16::MAX && usize::from(r.fresh_app) <= d;
                let n = match current.get(&(r.thread, *f)) {
                    Some(n) if !new => *n,
                    _ => {
                        let c = count.entry(*f).or_insert(0);
                        *c += 1;
                        current.insert((r.thread, *f), *c);
                        *c
                    }
                };
                calls[i] = n;
                if r.label_at != u32::MAX {
                    let at = r.label_at as usize;
                    for (app, text) in &self.labels[at..at + usize::from(r.label_n)] {
                        if usize::from(*app) == d {
                            call_label.entry((r.thread, *f, n)).or_insert(*text);
                        }
                    }
                }
            }
        }
        let place = |i: usize, r: &Record| -> (u8, StepWhat) {
            let chain = &self.chains[r.chain as usize];
            if !spine.is_empty() && starts_with(chain, &spine) {
                let what = match chain.get(spine.len()) {
                    Some(f) => {
                        let mut frame = self.frames[*f as usize].clone();
                        frame.label = call_label
                            .get(&(r.thread, *f, calls[i]))
                            .map(|t| self.label_texts[*t as usize].clone());
                        StepWhat::Step(frame, calls[i])
                    }
                    None => {
                        StepWhat::Own(self.frames[*spine.last().unwrap_or(&0) as usize].clone())
                    }
                };
                return (if r.busy { 3 } else { 2 }, what);
            }
            let leaf = self.frames.get(r.leaf as usize);
            if r.busy {
                let label = leaf.map_or_else(|| "running".to_string(), PathFrame::outside_label);
                (1, StepWhat::Outside(label))
            } else {
                let label = match leaf {
                    Some(f) if f.function == "(idle)" => "idle".to_string(),
                    Some(f) => f.function.clone(),
                    None => "waiting".to_string(),
                };
                (0, StepWhat::Waiting(label))
            }
        };
        // The call's own thread: the one whose sample was first under the
        // handler. While it is there, its sample tells the round: another
        // thread under the same handler is another call in flight (a
        // call this one made to its own process, say).
        // Where the handler is seen starting (its frame new since the
        // thread's sample before), that thread; else the first under it.
        // A call another of the app's calls made to this process starts
        // its handler on its own thread while the caller's thread already
        // waits under the same handler.
        let home = (!spine.is_empty())
            .then(|| {
                let under = || {
                    self.records
                        .iter()
                        .filter(|r| starts_with(&self.chains[r.chain as usize], &spine))
                };
                under()
                    .find(|r| r.fresh_app == 0)
                    .or_else(|| under().next())
                    .map(|r| r.thread)
            })
            .flatten();
        // One sample per round: the most telling, the busiest thread on
        // a tie (and the same thread as the round before after that).
        let mut whats: Vec<StepWhat> = Vec::new();
        let mut what_ix: HashMap<StepWhat, u32> = HashMap::new();
        let mut deepest: HashMap<(u32, u32), u32> = HashMap::new();
        let mut rounds: Vec<(u64, u32, bool)> = Vec::new();
        let mut last_thread = u32::MAX;
        let mut i = 0;
        while i < self.records.len() {
            let mut j = i;
            let mut best: Option<(u8, u64, bool, usize, StepWhat)> = None;
            while j < self.records.len()
                && self.records[j].round == self.records[i].round
                && self.records[j].at_us == self.records[i].at_us
            {
                let r = &self.records[j];
                let (rank, what) = place(j, r);
                j += 1;
                if rank >= 2 && home.is_some_and(|h| h != r.thread) {
                    // Another call in flight under the same handler.
                    continue;
                }
                let at_home = home == Some(r.thread) && rank >= 2;
                let key = (
                    rank + if at_home { 10 } else { 0 },
                    thread_score[r.thread as usize],
                    r.thread == last_thread,
                );
                if best
                    .as_ref()
                    .is_none_or(|b| (b.0, b.1, b.2) < (key.0, key.1, key.2))
                {
                    best = Some((key.0, key.1, key.2, j - 1, what));
                }
            }
            if let Some((_, _, _, k, what)) = best {
                let r = self.records[k];
                last_thread = r.thread;
                let w = match what_ix.get(&what) {
                    Some(w) => *w,
                    None => {
                        let w = whats.len() as u32;
                        what_ix.insert(what.clone(), w);
                        whats.push(what);
                        w
                    }
                };
                if let Some(d) = self.chains[r.chain as usize].last() {
                    *deepest.entry((w, *d)).or_insert(0) += 1;
                }
                rounds.push((r.at_us.saturating_sub(start_us), w, r.busy));
            }
            i = j;
        }
        rounds.sort_by_key(|r| r.0);
        let mut flow = segment(&rounds, &whats, interval_us, span);
        let mut steps = steps_of(&flow);
        for s in &mut steps {
            let Some(w) = what_ix.get(&s.what) else {
                continue;
            };
            let top = deepest
                .iter()
                .filter(|((x, _), _)| x == w)
                .max_by_key(|(k, n)| (**n, std::cmp::Reverse(k.1)));
            if let Some(((_, f), _)) = top {
                let f = &self.frames[*f as usize];
                // `spin.<locals>.<genexpr>` reads as `spin`; a step that
                // was mostly its own expressions has no "mostly in".
                let name = holding_function(&f.function);
                if s.what.frame().is_some_and(|x| x.function != name) {
                    s.mostly = Some(name.to_string());
                }
            }
        }
        number_calls(&mut flow, &mut steps);
        let mut gc = GcSummary {
            samples: self.gc_samples,
            ..GcSummary::default()
        };
        self.gc.sort();
        for (a, b, c) in &self.gc {
            if *a < start_us || *a >= end_us {
                continue;
            }
            gc.collections += 1;
            gc.pause_us += b.saturating_sub(*a);
            gc.collected += c;
            if gc.spans.len() < MAX_GC_SHOWN {
                gc.spans
                    .push((a - start_us, b.min(&end_us).saturating_sub(start_us)));
            }
        }
        let labelled = self.labelled_calls(start_us, home, &spine);
        let home_name = home.and_then(|h| self.threads.get(h as usize).cloned());
        let (exact, exact_thread) = self.exact_steps(
            start_us,
            end_us,
            interval_us,
            home_name.as_deref(),
            &flow,
            &labelled,
        );
        let home_native = home_name
            .as_ref()
            .or(exact_thread.as_ref())
            .and_then(|h| self.natives.get(h).copied());
        CallPath {
            threads,
            flow,
            steps,
            spine: spine_frames,
            gc,
            labelled,
            home: home_name,
            truncated: self.truncated || exact.len() >= MAX_EXACT_SHOWN,
            exact,
            exact_state: self.exact_state.take(),
            home_native,
        }
    }

    /// The call's steps timed exactly, with the time outside them, on the
    /// call's own thread (`home`; without it, the thread whose step began
    /// first inside the call). Labelled calls the samples saw but that
    /// were not timed (a function's first call before earwig timed it)
    /// are rows too, marked as such. Returns the rows and the thread.
    fn exact_steps(
        &self,
        start_us: u64,
        end_us: u64,
        interval_us: u64,
        home: Option<&str>,
        flow: &[Segment],
        labelled: &[LabelledCall],
    ) -> (Vec<ExactStep>, Option<String>) {
        if self.exact.is_empty() || !self.exact_state.as_ref().is_some_and(|s| s.on) {
            return (Vec::new(), None);
        }
        let native_of = |name: &str| self.natives.get(name).copied();
        let on = |c: &ExactCall, t: &str| {
            c.thread == t || (c.native != 0 && native_of(t) == Some(c.native))
        };
        let thread: Option<String> = match home {
            Some(h) if self.exact.iter().any(|c| on(c, h)) => Some(h.to_string()),
            _ => {
                // No step on the handler's thread (or no handler seen):
                // the thread whose step began first inside the call, when
                // every other thread's steps inside it ran within one of
                // that thread's (the inner call a step made to the app);
                // another call in flight on its own makes it unsure.
                let inside: Vec<&ExactCall> = self
                    .exact
                    .iter()
                    .filter(|c| c.start_us >= start_us && c.end_us <= end_us)
                    .collect();
                let first = inside.iter().min_by_key(|c| (c.start_us, c.seq));
                match first {
                    Some(f)
                        if inside.iter().all(|c| {
                            c.thread == f.thread
                                || inside.iter().any(|o| {
                                    o.thread == f.thread
                                        && o.start_us <= c.start_us
                                        && c.end_us <= o.end_us
                                })
                        }) =>
                    {
                        Some(f.thread.clone())
                    }
                    _ => None,
                }
            }
        };
        let Some(thread) = thread else {
            return (Vec::new(), None);
        };
        let mut calls: Vec<&ExactCall> = self.exact.iter().filter(|c| on(c, &thread)).collect();
        calls.sort_by_key(|c| (c.start_us, c.seq));
        // This thread's samples, in time order, for busy and waiting.
        let t_ix = self.thread_ix.get(&thread).copied();
        let mut at: Vec<(u64, bool)> = self
            .records
            .iter()
            .filter(|r| Some(r.thread) == t_ix)
            .map(|r| (r.at_us, r.busy))
            .collect();
        at.sort_unstable();
        let count = |from: u64, to: u64| -> (u32, u32) {
            let a = at.partition_point(|x| x.0 < from);
            let b = at.partition_point(|x| x.0 < to);
            let n = (b - a) as u32;
            let busy = at[a..b].iter().filter(|x| x.1).count() as u32;
            (n, n - busy)
        };
        let gc_in = |from: u64, to: u64| -> (u32, u64) {
            self.gc
                .iter()
                .filter(|g| g.0 >= from && g.0 < to)
                .fold((0, 0), |(n, p), g| (n + 1, p + g.1.saturating_sub(g.0)))
        };
        let rel = |x: u64| x.clamp(start_us, end_us) - start_us;
        // Depth from the parent chain (a parent not kept: top level).
        let mut depth_of: HashMap<u64, u8> = HashMap::new();
        let mut rows: Vec<ExactStep> = Vec::new();
        for c in &calls {
            let depth = depth_of
                .get(&c.parent)
                .map_or(0, |d| d.saturating_add(1).min(8));
            depth_of.insert(c.seq, depth);
            let (samples, waiting) = count(c.start_us, c.end_us);
            let (gc_collections, gc_pause_us) = gc_in(c.start_us, c.end_us);
            rows.push(ExactStep {
                what: ExactWhat::Call((*c).clone()),
                from_us: rel(c.start_us),
                to_us: rel(c.end_us),
                early: c.start_us < start_us,
                depth,
                samples,
                waiting,
                gc_collections,
                gc_pause_us,
            });
        }
        // Labelled calls the samples saw that no exact call covers: a
        // function's calls before earwig found it, when it finds functions
        // from samples (step labels only). With step functions named,
        // their every call is timed, and what else the samples saw
        // carrying a label is not a step.
        let first_seen = self.exact_state.as_ref().is_some_and(|s| s.first_seen);
        for l in labelled.iter().filter(|_| first_seen) {
            // Overlapping at all: a round's time is taken before its
            // frames are read, so a sample can read a call a moment before
            // the call's exact start.
            let (from, to) = (start_us + l.first_us, start_us + l.last_us.max(l.first_us));
            let covered = calls
                .iter()
                .any(|c| c.label == l.label && c.start_us <= to && from <= c.end_us);
            if covered {
                continue;
            }
            // Seen in n samples: it ran about n intervals (from its first
            // sample to one interval after its last), never 0.
            let span = end_us.saturating_sub(start_us);
            rows.push(ExactStep {
                what: ExactWhat::Sampled(l.clone()),
                from_us: l.first_us,
                to_us: (l.last_us.max(l.first_us) + interval_us.max(1))
                    .min(span)
                    .max(l.first_us + 1),
                early: false,
                depth: 0,
                samples: l.samples,
                waiting: l.waiting,
                gc_collections: 0,
                gc_pause_us: 0,
            });
        }
        // In time order, a nested step right after its parent (steps on
        // one thread nest, so their starts already give that order).
        rows.sort_by_key(|r| (r.from_us, r.depth));
        // A run from samples ends where the next top-level step begins.
        for i in 0..rows.len() {
            if !matches!(rows[i].what, ExactWhat::Sampled(_)) {
                continue;
            }
            let next = rows[i + 1..]
                .iter()
                .find(|r| r.depth == 0)
                .map(|r| r.from_us);
            if let Some(n) = next
                && n > rows[i].from_us
            {
                rows[i].to_us = rows[i].to_us.min(n);
            }
        }
        // The time outside the top-level steps, with what ran then.
        let span = end_us - start_us;
        let mut out: Vec<ExactStep> = Vec::new();
        let mut cursor = 0u64;
        let mut first = true;
        let gap = |from: u64, to: u64, place: GapPlace| -> ExactStep {
            let (samples, waiting) = count(start_us + from, start_us + to);
            let (gc_collections, gc_pause_us) = gc_in(start_us + from, start_us + to);
            ExactStep {
                what: ExactWhat::Gap(place, ran_in(flow, from, to)),
                from_us: from,
                to_us: to,
                early: false,
                depth: 0,
                samples,
                waiting,
                gc_collections,
                gc_pause_us,
            }
        };
        for r in rows {
            if r.depth == 0 {
                if r.from_us >= cursor + GAP_MIN_US {
                    let place = if first {
                        GapPlace::Before
                    } else {
                        GapPlace::Between
                    };
                    out.push(gap(cursor, r.from_us, place));
                }
                cursor = cursor.max(r.to_us);
                first = false;
            }
            if out.len() >= MAX_EXACT_SHOWN {
                break;
            }
            out.push(r);
        }
        if span >= cursor + GAP_MIN_US && out.len() < MAX_EXACT_SHOWN {
            out.push(gap(cursor, span, GapPlace::After));
        }
        (out, Some(thread))
    }

    /// The calls step labels name: a call begins at the sample whose label
    /// names its frame and lasts while the thread's later samples still
    /// have that frame (the same call: not new since the sample before).
    fn labelled_calls(&self, start_us: u64, home: Option<u32>, spine: &[u32]) -> Vec<LabelledCall> {
        let mut out: Vec<LabelledCall> = Vec::new();
        // Per thread: the calls still open (index in `out`, app depth,
        // frame).
        let mut open: HashMap<u32, Vec<(usize, usize, u32)>> = HashMap::new();
        for r in &self.records {
            let chain = &self.chains[r.chain as usize];
            if home.is_some_and(|h| h != r.thread) && starts_with(chain, spine) {
                // Another call in flight under the same handler.
                continue;
            }
            let mine = open.entry(r.thread).or_default();
            mine.retain(|(i, d, f)| {
                let same = chain.get(*d) == Some(f)
                    && (r.fresh_app == u16::MAX || usize::from(r.fresh_app) > *d);
                if same {
                    let c = &mut out[*i];
                    c.last_us = r.at_us.saturating_sub(start_us);
                    c.samples += 1;
                    if !r.busy {
                        c.waiting += 1;
                    }
                }
                same
            });
            if r.label_at == u32::MAX {
                continue;
            }
            let at = r.label_at as usize;
            for (d, text) in &self.labels[at..at + usize::from(r.label_n)] {
                let d = usize::from(*d);
                let Some(f) = chain.get(d) else {
                    continue;
                };
                // Once per call, and once per label: a node's id passed
                // down (`run` → `execute_node` → the node's code) names
                // the outermost call only.
                let label = &self.label_texts[*text as usize];
                if mine
                    .iter()
                    .any(|(i, od, of)| (*od == d && of == f) || out[*i].label == *label)
                    || out.len() >= MAX_LABELLED
                {
                    continue;
                }
                let at_us = r.at_us.saturating_sub(start_us);
                out.push(LabelledCall {
                    frame: self.frames[*f as usize].clone(),
                    label: label.clone(),
                    first_us: at_us,
                    last_us: at_us,
                    samples: 1,
                    waiting: u32::from(!r.busy),
                });
                mine.push((out.len() - 1, d, *f));
            }
        }
        out
    }
}

/// `us` as a share of `span_us`, rounded: "17%"; "<1%" for something that
/// ran but rounds to nothing (never "0%" for a step that took time).
pub fn share_text(us: u64, span_us: u64) -> String {
    let p = us as f64 * 100.0 / span_us.max(1) as f64;
    if us > 0 && p < 0.5 {
        "<1%".into()
    } else {
        format!("{p:.0}%")
    }
}

/// What the flow says ran between `from` and `to` (µs from the call's
/// start): each kind of stretch's time inside it, most first, at most
/// three (`fetch_definition`, 17 ms).
fn ran_in(flow: &[Segment], from: u64, to: u64) -> Vec<(String, u64)> {
    let mut by: Vec<(String, u64)> = Vec::new();
    for s in flow {
        let a = s.from_us.max(from);
        let b = s.to_us.min(to);
        if b <= a {
            continue;
        }
        let name = match &s.what {
            StepWhat::Step(f, _) | StepWhat::Own(f) => f.function.clone(),
            w => w.label(),
        };
        match by.iter_mut().find(|x| x.0 == name) {
            Some(x) => x.1 += b - a,
            None => by.push((name, b - a)),
        }
    }
    by.sort_by_key(|x| std::cmp::Reverse(x.1));
    by.truncate(3);
    by
}

/// Number each step function's calls 1, 2, … in the order they first ran
/// (0 when the call ran it once), in the flow and the steps alike.
fn number_calls(flow: &mut [Segment], steps: &mut [Step]) {
    let mut seen: Vec<(String, String, u32)> = Vec::new();
    for s in flow.iter() {
        if let StepWhat::Step(f, n) = &s.what
            && !seen
                .iter()
                .any(|x| x.0 == f.function && x.1 == f.module && x.2 == *n)
        {
            seen.push((f.function.clone(), f.module.clone(), *n));
        }
    }
    let renumber = |w: &mut StepWhat| {
        if let StepWhat::Step(f, n) = w {
            let same: Vec<u32> = seen
                .iter()
                .filter(|x| x.0 == f.function && x.1 == f.module)
                .map(|x| x.2)
                .collect();
            *n = if same.len() <= 1 {
                0
            } else {
                same.iter().position(|x| x == n).map_or(0, |p| p as u32 + 1)
            };
        }
    };
    for s in flow.iter_mut() {
        renumber(&mut s.what);
    }
    for s in steps.iter_mut() {
        renumber(&mut s.what);
    }
}

fn starts_with(chain: &[u32], prefix: &[u32]) -> bool {
    chain.len() >= prefix.len() && chain[..prefix.len()] == *prefix
}

/// The outermost app frames (nearly) every busy app sample passes
/// through: descend while one callee holds [`SPINE_PER_MILLE`] of its
/// parent's samples, and not into recursion.
/// The outermost app frame nine in ten of the samples (busy or waiting)
/// are under; never the program's start (`<module>`).
fn handler_of(records: &[Record], chains: &[Vec<u32>], frames: &[PathFrame]) -> Option<u32> {
    let startup = |f: u32| frames[f as usize].function == "<module>";
    let tops: Vec<u32> = records
        .iter()
        .filter_map(|r| chains[r.chain as usize].first().copied())
        .collect();
    let others: Vec<u32> = tops.iter().copied().filter(|f| !startup(*f)).collect();
    let mut counts: HashMap<u32, u64> = HashMap::new();
    for f in &others {
        *counts.entry(*f).or_insert(0) += 1;
    }
    let (f, n) = counts
        .into_iter()
        .max_by_key(|(f, n)| (*n, std::cmp::Reverse(*f)))?;
    (n * 1000 >= others.len() as u64 * SPINE_PER_MILLE).then_some(f)
}

fn spine(records: &[Record], chains: &[Vec<u32>], frames: &[PathFrame]) -> Vec<u32> {
    let mut busy: Vec<&Vec<u32>> = records
        .iter()
        .filter(|r| r.busy)
        .map(|r| &chains[r.chain as usize])
        .filter(|c| !c.is_empty())
        .collect();
    // The program's start (a script's `<module>` running the server's
    // loop, the event loop's own work) is not a handler: when some busy
    // samples are under something else, those are the call's.
    let startup = |c: &&Vec<u32>| frames[c[0] as usize].function == "<module>";
    if busy.iter().any(|c| !startup(c)) {
        busy.retain(|c| !startup(c));
    }
    if (busy.len() as u64) < MIN_SPINE_SAMPLES {
        // Too few busy samples to go below the handler: name the handler
        // from every sample (a call that mostly waits, on its answer from
        // another call, still waits under its handler).
        return handler_of(records, chains, frames).into_iter().collect();
    }
    let mut out: Vec<u32> = Vec::new();
    let mut total = busy.len() as u64;
    loop {
        let d = out.len();
        let mut counts: HashMap<u32, u64> = HashMap::new();
        for c in &busy {
            if starts_with(c, &out)
                && let Some(f) = c.get(d)
            {
                *counts.entry(*f).or_insert(0) += 1;
            }
        }
        let Some((f, n)) = counts
            .into_iter()
            .max_by_key(|(f, n)| (*n, std::cmp::Reverse(*f)))
        else {
            break;
        };
        if total == 0 || n * 1000 < total * SPINE_PER_MILLE || out.last() == Some(&f) {
            break;
        }
        // Below the handler, only on enough samples: a short or thinly
        // sampled call would otherwise read as its one sampled callee.
        let below_start = usize::from(
            out.first()
                .is_some_and(|f| frames[*f as usize].function == "<module>"),
        );
        if d > below_start && n < MIN_SPINE_SAMPLES {
            break;
        }
        // A function called again and again (each workflow node through
        // the same `run`) is where the steps are, not part of the spine.
        // On one thread: two threads each starting the handler are two
        // calls in flight (one made by the other, say), not a repeat.
        let mut calls: HashMap<u32, u32> = HashMap::new();
        for r in records
            .iter()
            .filter(|r| r.fresh_app != u16::MAX && usize::from(r.fresh_app) <= d)
            .filter(|r| {
                let c = &chains[r.chain as usize];
                starts_with(c, &out) && c.get(d) == Some(&f)
            })
        {
            *calls.entry(r.thread).or_insert(0) += 1;
        }
        if calls.values().any(|n| *n >= 2) {
            break;
        }
        // Stop where most samples end: a leaf has no steps below it.
        let deeper = busy
            .iter()
            .filter(|c| starts_with(c, &out) && c.get(d) == Some(&f) && c.len() > d + 1)
            .count() as u64;
        if deeper * 1000 < n * SPINE_PER_MILLE {
            // Most samples end in it: it is the step.
            break;
        }
        out.push(f);
        total = n;
    }
    out
}

/// Cut the call into stretches: `rounds` are (offset from the call's
/// first byte, what, busy), in time order. A gap longer than four
/// intervals (and 10 ms) between samples is "not sampled"; stretches of
/// fewer than two samples, or shorter than 2% of the call, go to a
/// neighbour; at most [`MAX_SEGMENTS`].
pub fn segment(
    rounds: &[(u64, u32, bool)],
    whats: &[StepWhat],
    interval_us: u64,
    span_us: u64,
) -> Vec<Segment> {
    let interval = interval_us.max(1);
    let gap = (4 * interval).max(10_000);
    let half = interval / 2;
    let mut out: Vec<Segment> = Vec::new();
    if rounds.is_empty() {
        return vec![Segment {
            from_us: 0,
            to_us: span_us,
            what: StepWhat::NotSampled,
            samples: 0,
            waiting: 0,
        }];
    }
    let not_sampled = |from: u64, to: u64| Segment {
        from_us: from,
        to_us: to,
        what: StepWhat::NotSampled,
        samples: 0,
        waiting: 0,
    };
    let first = rounds[0].0;
    if first > gap {
        out.push(not_sampled(0, first.saturating_sub(half)));
    }
    let mut prev: Option<u64> = None;
    for &(at, w, busy) in rounds {
        let what = whats
            .get(w as usize)
            .cloned()
            .unwrap_or(StepWhat::NotSampled);
        match (prev, out.last_mut()) {
            (Some(p), Some(last)) if at.saturating_sub(p) > gap => {
                last.to_us = p + half;
                out.push(not_sampled(p + half, at.saturating_sub(half)));
                out.push(Segment {
                    from_us: at.saturating_sub(half),
                    to_us: at,
                    what,
                    samples: 0,
                    waiting: 0,
                });
            }
            (Some(p), Some(last)) if last.what != what => {
                let mid = p + (at - p) / 2;
                last.to_us = mid;
                out.push(Segment {
                    from_us: mid,
                    to_us: at,
                    what,
                    samples: 0,
                    waiting: 0,
                });
            }
            (None, _) | (_, None) => out.push(Segment {
                from_us: if first > gap {
                    at.saturating_sub(half)
                } else {
                    0
                },
                to_us: at,
                what,
                samples: 0,
                waiting: 0,
            }),
            _ => {}
        }
        if let Some(last) = out.last_mut() {
            last.samples += 1;
            if !busy {
                last.waiting += 1;
            }
            last.to_us = at;
        }
        prev = Some(at);
    }
    let end = prev.unwrap_or(0);
    if span_us.saturating_sub(end) > gap {
        if let Some(last) = out.last_mut() {
            last.to_us = end + half;
        }
        out.push(not_sampled(end + half, span_us));
    } else if let Some(last) = out.last_mut() {
        last.to_us = span_us.max(last.from_us);
    }
    merge_small(&mut out, span_us);
    out
}

/// Fold stretches too short to read into a neighbour, then coalesce
/// neighbours that say the same.
fn merge_small(out: &mut Vec<Segment>, span_us: u64) {
    let min_us = span_us / 50;
    let tiny = |s: &Segment| s.what != StepWhat::NotSampled && (s.samples < 2 || s.us() < min_us);
    loop {
        coalesce(out);
        let over = out.len() > MAX_SEGMENTS;
        // The smallest stretch that can go somewhere.
        let pick = out
            .iter()
            .enumerate()
            .filter(|(_, s)| s.what != StepWhat::NotSampled && (over || tiny(s)))
            .filter(|(i, _)| {
                let l = i.checked_sub(1).and_then(|j| out.get(j));
                let r = out.get(i + 1);
                l.is_some_and(|s| s.what != StepWhat::NotSampled)
                    || r.is_some_and(|s| s.what != StepWhat::NotSampled)
            })
            .min_by_key(|(_, s)| (s.samples, s.us()))
            .map(|(i, _)| i);
        let Some(i) = pick else {
            break;
        };
        let l = i
            .checked_sub(1)
            .filter(|j| out[*j].what != StepWhat::NotSampled);
        let r = Some(i + 1).filter(|j| *j < out.len() && out[*j].what != StepWhat::NotSampled);
        let into = match (l, r) {
            (Some(l), Some(r)) => {
                if out[l].us() >= out[r].us() {
                    l
                } else {
                    r
                }
            }
            (Some(l), None) => l,
            (None, Some(r)) => r,
            (None, None) => break,
        };
        let s = out.remove(i);
        let into = if into > i { into - 1 } else { into };
        let t = &mut out[into];
        t.from_us = t.from_us.min(s.from_us);
        t.to_us = t.to_us.max(s.to_us);
        t.samples += s.samples;
        t.waiting += s.waiting;
    }
}

fn coalesce(out: &mut Vec<Segment>) {
    let mut i = 1;
    while i < out.len() {
        if out[i].what == out[i - 1].what {
            let s = out.remove(i);
            let t = &mut out[i - 1];
            t.to_us = s.to_us;
            t.samples += s.samples;
            t.waiting += s.waiting;
        } else {
            i += 1;
        }
    }
}

/// The flow's stretches grouped by what they were, in the order each
/// first ran ("not sampled" left out).
pub fn steps_of(flow: &[Segment]) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    for s in flow {
        if s.what == StepWhat::NotSampled {
            continue;
        }
        match out.iter_mut().find(|x| x.what == s.what) {
            Some(x) => {
                x.us += s.us();
                x.samples += s.samples;
                x.waiting += s.waiting;
                x.last_us = s.to_us;
            }
            None => out.push(Step {
                what: s.what.clone(),
                first_us: s.from_us,
                last_us: s.to_us,
                us: s.us(),
                samples: s.samples,
                waiting: s.waiting,
                mostly: None,
            }),
        }
    }
    out
}

// ---------------------------------------------------------------- folding

/// The call path with framework frames folded: each run of them becomes
/// one line ([`PathKind::Folded`]) holding the app's frames found below
/// it, merged by function.
pub fn fold_framework(nodes: &[PathNode]) -> Vec<PathNode> {
    let mut out: Vec<PathNode> = Vec::new();
    let mut folded: Option<PathNode> = None;
    let mut packages: Vec<String> = Vec::new();
    let mut frames = 0u32;
    let mut exits: Vec<PathNode> = Vec::new();
    for n in nodes {
        match &n.kind {
            PathKind::Frame(f) if f.is_framework() => {
                let acc = folded.get_or_insert_with(|| PathNode {
                    kind: PathKind::Folded {
                        frames: 0,
                        packages: Vec::new(),
                    },
                    samples: 0,
                    self_samples: 0,
                    waiting: 0,
                    children: Vec::new(),
                });
                acc.samples += n.samples;
                acc.waiting += n.waiting;
                absorb(n, acc, &mut frames, &mut packages, &mut exits);
            }
            _ => {
                let mut m = PathNode {
                    kind: n.kind.clone(),
                    samples: n.samples,
                    self_samples: n.self_samples,
                    waiting: n.waiting,
                    children: Vec::new(),
                };
                m.children = fold_framework(&n.children);
                merge_into(&mut out, m);
            }
        }
    }
    if let Some(mut acc) = folded {
        let mut merged: Vec<PathNode> = Vec::new();
        for e in exits {
            merge_into(&mut merged, e);
        }
        acc.children = fold_framework(&merged);
        packages.truncate(4);
        acc.kind = PathKind::Folded { frames, packages };
        out.push(acc);
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.samples));
    out
}

fn absorb(
    n: &PathNode,
    acc: &mut PathNode,
    frames: &mut u32,
    packages: &mut Vec<String>,
    exits: &mut Vec<PathNode>,
) {
    *frames += 1;
    acc.self_samples += n.self_samples;
    if let Some(f) = n.frame() {
        let p = f.package();
        if !packages.contains(&p) {
            packages.push(p);
        }
    }
    for c in &n.children {
        match &c.kind {
            PathKind::Frame(f) if f.is_framework() => absorb(c, acc, frames, packages, exits),
            _ => exits.push(c.clone()),
        }
    }
}

fn merge_into(list: &mut Vec<PathNode>, n: PathNode) {
    match list.iter_mut().find(|x| x.same_line(&n)) {
        Some(x) => {
            x.samples += n.samples;
            x.self_samples += n.self_samples;
            x.waiting += n.waiting;
            if let (
                PathKind::Folded {
                    frames: a,
                    packages: pa,
                },
                PathKind::Folded {
                    frames: b,
                    packages: pb,
                },
            ) = (&mut x.kind, n.kind)
            {
                *a += b;
                for p in pb {
                    if !pa.contains(&p) && pa.len() < 4 {
                        pa.push(p);
                    }
                }
            }
            for c in n.children {
                merge_into(&mut x.children, c);
            }
            x.children.sort_by_key(|c| std::cmp::Reverse(c.samples));
        }
        None => list.push(n),
    }
}

/// A line of the call path as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRow<'a> {
    pub depth: usize,
    /// Stable across rebuilds: a hash of the line's chain of functions.
    pub key: u64,
    pub node: &'a PathNode,
    pub open: bool,
    pub has_children: bool,
}

/// Lines under this share of the thread's samples (per mille) start
/// folded.
pub const OPEN_PER_MILLE: u64 = 100;

/// Is a line open by default: it holds a tenth of the thread's samples
/// and is not deeper than 40.
pub fn open_by_default(node: &PathNode, depth: usize, whole: u64) -> bool {
    depth < 40 && node.samples * 1000 >= whole.max(1) * OPEN_PER_MILLE
}

/// The lines shown of `top`: depth first, a line's children only when it
/// is open. `flip(key)` says the user turned a line the other way from
/// its default; `all` opens every line.
pub fn rows<'a>(
    top: &'a [PathNode],
    whole: u64,
    all: bool,
    flip: &dyn Fn(u64) -> bool,
) -> Vec<PathRow<'a>> {
    rows_opening(top, whole, all, flip, &std::collections::HashSet::new())
}

/// A line's key: a hash of its parent's key and its own name, stable
/// across rebuilds.
fn row_key(parent: u64, n: &PathNode) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parent.hash(&mut h);
    n.name().hash(&mut h);
    if let Some(f) = n.frame() {
        f.module.hash(&mut h);
    }
    h.finish()
}

/// [`rows`], with the lines in `open_also` open as well (the way to a
/// line the reader jumped to: [`keys_toward`]).
pub fn rows_opening<'a>(
    top: &'a [PathNode],
    whole: u64,
    all: bool,
    flip: &dyn Fn(u64) -> bool,
    open_also: &std::collections::HashSet<u64>,
) -> Vec<PathRow<'a>> {
    struct Walk<'f> {
        whole: u64,
        all: bool,
        flip: &'f dyn Fn(u64) -> bool,
        open_also: &'f std::collections::HashSet<u64>,
    }
    fn walk<'a>(
        w: &Walk<'_>,
        nodes: &'a [PathNode],
        depth: usize,
        parent: u64,
        out: &mut Vec<PathRow<'a>>,
    ) {
        for n in nodes {
            if out.len() >= MAX_PATH_NODES {
                return;
            }
            let key = row_key(parent, n);
            let has_children = !n.children.is_empty();
            let open = has_children
                && (w.all
                    || w.open_also.contains(&key)
                    || (open_by_default(n, depth, w.whole) != (w.flip)(key)));
            out.push(PathRow {
                depth,
                key,
                node: n,
                open,
                has_children,
            });
            if open {
                walk(w, &n.children, depth + 1, key, out);
            }
        }
    }
    let w = Walk {
        whole,
        all,
        flip,
        open_also,
    };
    let mut out = Vec::new();
    walk(&w, top, 0, 0, &mut out);
    out
}

/// The keys of the lines on the way to every line `hit` picks (not the
/// line itself): open them, and it shows. Bounded as [`rows`] is.
pub fn keys_toward(
    top: &[PathNode],
    hit: &dyn Fn(&PathNode) -> bool,
) -> std::collections::HashSet<u64> {
    fn walk(
        nodes: &[PathNode],
        parent: u64,
        hit: &dyn Fn(&PathNode) -> bool,
        seen: &mut usize,
        out: &mut std::collections::HashSet<u64>,
    ) -> bool {
        let mut any = false;
        for n in nodes {
            *seen += 1;
            if *seen >= MAX_PATH_NODES {
                return any;
            }
            let key = row_key(parent, n);
            if walk(&n.children, key, hit, seen, out) {
                out.insert(key);
                any = true;
            }
            any |= hit(n);
        }
        any
    }
    let mut out = std::collections::HashSet::new();
    let mut seen = 0;
    walk(top, 0, hit, &mut seen, &mut out);
    out
}

// ------------------------------------------------------ slowest own code

/// One of the app's own functions in a call, by the time it holds itself:
/// its own code and the libraries it called, not counting the app's other
/// functions it called (they have rows of their own). The Profile pane's
/// "Slowest in your code" ranks these ([`own_costs`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnCost {
    pub frame: PathFrame,
    /// Samples in it or in a library under it (the app's functions it
    /// called excluded).
    pub samples: u64,
    /// Of those, waiting (a socket read, a lock).
    pub waiting: u64,
    /// Samples with it anywhere on the stack (what it called included).
    pub total: u64,
    /// Where most of its library time went, when it called into one.
    pub mostly: Option<Mostly>,
    /// The app's functions that called it, first seen first (at most
    /// three).
    pub from: Vec<String>,
}

/// The library (or wait) an own function's time mostly went to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mostly {
    /// The package of the frame it called into (`boto3`, `httpx`,
    /// `stdlib`).
    pub package: String,
    /// The innermost function that took most of that time
    /// (`SSLContext.load_default_certs`).
    pub function: String,
    pub module: String,
    pub source: Option<String>,
    /// That function is a wait (a socket read, a lock).
    pub waiting: bool,
    /// Samples in that package under the own function.
    pub samples: u64,
}

type CostKey = (String, String);

#[derive(Default)]
struct CostAcc {
    frame: PathFrame,
    samples: u64,
    waiting: u64,
    total: u64,
    /// Per package entered from it: its samples.
    packages: HashMap<String, u64>,
    /// Per (package entered, module, function) on top: samples, source,
    /// waiting.
    leaves: HashMap<LeafKey, Leaf>,
    from: Vec<String>,
}

/// A library frame an own function's time ended in: (the package
/// entered from it, module, function).
type LeafKey = (String, String, String);
/// Its samples, source and whether it waits.
type Leaf = (u64, Option<String>, bool);

/// `spin.<locals>.<genexpr>`, `<listcomp>`, `<lambda>`: an expression
/// inside a function, not a function of its own.
fn inner_expression(function: &str) -> bool {
    [
        "<genexpr>",
        "<listcomp>",
        "<dictcomp>",
        "<setcomp>",
        "<lambda>",
    ]
    .iter()
    .any(|e| function.ends_with(e))
}

/// The function an expression is in (`spin.<locals>.<genexpr>` →
/// `spin`); any other name as it is.
pub fn holding_function(function: &str) -> &str {
    if !inner_expression(function) {
        return function;
    }
    function
        .rsplit_once(".<locals>.")
        .map_or(function, |(holder, _)| holder)
}

struct CostWalk {
    acc: HashMap<CostKey, CostAcc>,
    order: Vec<CostKey>,
    seen: usize,
    on_path: Vec<CostKey>,
}

impl CostWalk {
    fn self_waiting(n: &PathNode) -> u64 {
        let below: u64 = n.children.iter().map(|c| c.waiting).sum();
        n.waiting.saturating_sub(below)
    }

    fn walk(&mut self, nodes: &[PathNode], owner: Option<&CostKey>, entry: Option<&str>) {
        for node in nodes {
            self.seen += 1;
            if self.seen >= MAX_PATH_NODES {
                return;
            }
            // A generator expression, comprehension or lambda is a line
            // of the function that holds it: its time is that function's.
            let inner = node
                .frame()
                .is_some_and(|f| f.is_app() && inner_expression(&f.function));
            if inner && let Some(owner) = owner {
                if let Some(a) = self.acc.get_mut(owner) {
                    a.samples += node.self_samples;
                    a.waiting += Self::self_waiting(node);
                }
                self.walk(&node.children, Some(owner), entry);
                continue;
            }
            match node.frame() {
                Some(f) if f.is_app() => {
                    let key = (f.module.clone(), f.function.clone());
                    if !self.acc.contains_key(&key) {
                        self.order.push(key.clone());
                    }
                    let recursive = self.on_path.contains(&key);
                    let a = self.acc.entry(key.clone()).or_insert_with(|| CostAcc {
                        frame: PathFrame {
                            label: None,
                            ..f.clone()
                        },
                        ..CostAcc::default()
                    });
                    // A function that calls itself counts once in total.
                    if !recursive {
                        a.total += node.samples;
                    }
                    if let Some((_, caller)) = owner
                        && *caller != key.1
                        && a.from.len() < 3
                        && !a.from.contains(caller)
                    {
                        a.from.push(caller.clone());
                    }
                    a.samples += node.self_samples;
                    a.waiting += Self::self_waiting(node);
                    self.on_path.push(key.clone());
                    self.walk(&node.children, Some(&key), None);
                    self.on_path.pop();
                }
                f => {
                    let Some(owner) = owner else {
                        // Outside the app (the server, the framework
                        // before the handler): nothing to charge.
                        self.walk(&node.children, None, None);
                        continue;
                    };
                    let package = f.map_or_else(|| "framework".to_string(), PathFrame::package);
                    let entry = entry.unwrap_or(&package).to_string();
                    if let Some(a) = self.acc.get_mut(owner) {
                        a.samples += node.self_samples;
                        a.waiting += Self::self_waiting(node);
                        if node.self_samples > 0 {
                            *a.packages.entry(entry.clone()).or_default() += node.self_samples;
                            if let Some(f) = f {
                                a.leaves
                                    .entry((entry.clone(), f.module.clone(), f.function.clone()))
                                    .or_insert((0, f.source.clone(), f.waiting))
                                    .0 += node.self_samples;
                            }
                        }
                    }
                    self.walk(&node.children, Some(owner), Some(&entry));
                }
            }
        }
    }
}

/// The app's own functions on `top` (one thread's call path, framework
/// frames not folded), ranked by the time each holds itself
/// ([`OwnCost`]): the first `n`.
pub fn own_costs(top: &[PathNode], n: usize) -> Vec<OwnCost> {
    let mut w = CostWalk {
        acc: HashMap::new(),
        order: Vec::new(),
        seen: 0,
        on_path: Vec::new(),
    };
    w.walk(top, None, None);
    let CostWalk { mut acc, order, .. } = w;
    let mut out: Vec<OwnCost> = order
        .into_iter()
        .filter_map(|k| acc.remove(&k))
        .filter(|a| a.samples > 0)
        .map(|a| {
            let mostly = a
                .packages
                .iter()
                .max_by(|x, y| x.1.cmp(y.1).then_with(|| y.0.cmp(x.0)))
                .and_then(|(pkg, &samples)| {
                    let ((_, module, function), (_, source, waiting)) = a
                        .leaves
                        .iter()
                        .filter(|((p, _, _), _)| p == pkg)
                        .max_by(|x, y| x.1.0.cmp(&y.1.0).then_with(|| y.0.cmp(x.0)))?;
                    Some(Mostly {
                        package: pkg.clone(),
                        function: function.clone(),
                        module: module.clone(),
                        source: source.clone(),
                        waiting: *waiting,
                        samples,
                    })
                });
            OwnCost {
                frame: a.frame,
                samples: a.samples,
                waiting: a.waiting,
                total: a.total,
                mostly,
                from: a.from,
            }
        })
        .collect();
    out.sort_by_key(|o| std::cmp::Reverse(o.samples));
    out.truncate(n);
    out
}

// ---------------------------------------------------------------- outbound

/// An outbound flow made while the call ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outbound {
    pub id: u64,
    pub pid: u32,
    /// From the call's first byte (negative offsets are clamped to 0:
    /// a connection opened just before and used during).
    pub from_us: u64,
    /// `None` while still open.
    pub us: Option<u64>,
    /// `GET /v1/run`, `TLS`, `TCP`: the Traffic table's Request.
    pub request: String,
    /// `api.foo:443`: the Traffic table's Host.
    pub target: String,
    /// What it was: the AWS call read from its request (`S3 GetObject`,
    /// also against a local emulator), else the Traffic table's Service
    /// (`Redis`), when named.
    pub service: String,
    /// The Traffic table's Status (`200`, `!`, `…`).
    pub status: String,
    pub bytes: u64,
    /// A call to one of the app's own watched processes (this one
    /// included): its row is that process's incoming call, with its own
    /// Profile pane.
    pub to_app: bool,
    /// For a call into the app: the process that served it.
    pub to_pid: Option<u32>,
    /// The OS's id of the thread that wrote the request, when the
    /// interposer reported it ([`Flow::thread`], or the caller's
    /// [`Flow::peer_thread`] for a call into the app).
    pub thread: Option<u64>,
    /// How it is tied to the call ([`link_outbound`]).
    pub link: Link,
}

/// How an outbound call is tied to the call whose pane lists it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    /// Started while the call ran, in the same process: nothing more is
    /// known (no thread id), so another call in flight may have made it.
    #[default]
    Time,
    /// Written by the call's own thread: made by this call.
    Made,
    /// Written by the thread of an inner call this call made to the app
    /// (the row with this id): that inner call made it.
    Inner(u64),
    /// Written by another thread of the process (another call in flight,
    /// or a pool thread): matched by time only.
    OtherThread,
}

/// Tie each of `out` to the call: written by its own thread `home`
/// (made by this call), by the thread of one of the `inner` calls it made
/// into the app (`(row id, that call's thread)`: folded under it), by
/// another thread, or unknown (by time). A call into the app counts by
/// the caller's thread.
pub fn link_outbound(out: &mut [Outbound], home: Option<u64>, inner: &[(u64, u64)]) {
    // The inner calls' spans, to fold only what lies inside them.
    let spans: Vec<(u64, u64, u64, u64)> = inner
        .iter()
        .filter_map(|(id, t)| {
            let o = out.iter().find(|o| o.id == *id)?;
            Some((*id, *t, o.from_us, o.from_us + o.us.unwrap_or(u64::MAX / 4)))
        })
        .collect();
    for o in out.iter_mut() {
        o.link = match o.thread {
            None => Link::Time,
            Some(t) if Some(t) == home => Link::Made,
            Some(t) => spans
                .iter()
                .find(|(id, it, a, b)| {
                    *id != o.id && *it == t && o.from_us >= *a && o.from_us <= *b
                })
                .map_or(Link::OtherThread, |s| Link::Inner(s.0)),
        };
    }
}

/// The outbound flows of `pid` that started while the call
/// (`start_ms`..`end_ms`) was in flight, oldest first, at most
/// [`MAX_OUTBOUND`]. By time and process only: a call made by another
/// request handled at the same time is included too.
pub fn outbound_during(
    flows: &[Flow],
    pids: &[u32],
    start_ms: Millis,
    end_ms: Millis,
    except: u64,
    now_ms: Millis,
) -> Vec<Outbound> {
    let end = end_ms.max(start_ms + 1);
    let mut v: Vec<&Flow> = flows
        .iter()
        .filter(|f| f.id != except && made_by(f, pids).is_some())
        .filter(|f| f.ts_ms >= start_ms && f.ts_ms < end)
        .collect();
    v.sort_by_key(|f| (f.ts_ms, f.id));
    v.truncate(MAX_OUTBOUND);
    v.into_iter()
        .map(|f| Outbound {
            id: f.id,
            pid: made_by(f, pids).unwrap_or(0),
            to_app: f.direction == Direction::Inbound,
            from_us: f.ts_ms.saturating_sub(start_ms) * 1000,
            us: f.end_ms.map(|e| e.saturating_sub(f.ts_ms) * 1000),
            request: f.cell(FlowColumn::Request, now_ms),
            target: f.cell(FlowColumn::Host, now_ms),
            service: f
                .aws
                .as_ref()
                .map(|a| a.title())
                .unwrap_or_else(|| f.cell(FlowColumn::Service, now_ms)),
            status: f.cell(FlowColumn::Status, now_ms),
            bytes: f.bytes_in + f.bytes_out,
            to_pid: (f.direction == Direction::Inbound)
                .then_some(f.pid)
                .flatten(),
            thread: match f.direction {
                Direction::Outbound => f.thread,
                Direction::Inbound => f.peer_thread,
            },
            link: Link::Time,
        })
        .collect()
}

/// Which of `pids` made `f`: an outbound flow of one, or a call into a
/// watched process whose caller is one (earwig shows a call between two
/// watched processes once, from the server's side).
fn made_by(f: &Flow, pids: &[u32]) -> Option<u32> {
    match f.direction {
        Direction::Outbound => f.pid.filter(|p| pids.contains(p)),
        Direction::Inbound => f.peer_pid.filter(|p| pids.contains(p)),
    }
}

/// The incoming call `f` was made from: when one of the app's processes
/// called another (or itself), the incoming call of the caller's process
/// that was running when `f` began (the latest to start, if several).
/// By time and process: the caller's other calls in flight then could
/// have made it instead.
pub fn called_from<'a>(f: &Flow, flows: &'a [Flow]) -> Option<&'a Flow> {
    let caller = f.peer_pid?;
    if f.direction != Direction::Inbound {
        return None;
    }
    flows
        .iter()
        .filter(|g| {
            g.id != f.id
                && g.direction == Direction::Inbound
                && g.pid == Some(caller)
                && g.ts_ms <= f.ts_ms
                && g.end_ms.is_none_or(|e| e >= f.end_ms.unwrap_or(f.ts_ms))
        })
        .max_by_key(|g| (g.ts_ms, g.id))
}

/// The outbound flows that started inside `step`'s stretches.
pub fn outbound_in<'a>(
    flow: &[Segment],
    what: &StepWhat,
    out: &'a [Outbound],
) -> Vec<&'a Outbound> {
    out.iter()
        .filter(|o| {
            flow.iter().any(|s| {
                &s.what == what && o.from_us >= s.from_us && o.from_us < s.to_us.max(s.from_us + 1)
            })
        })
        .collect()
}

// ---------------------------------------------------------------- the process

/// The process's memory and CPU as earwig read them around a call (once
/// a second, the whole process: every thread and every call in flight).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessDuring {
    pub pid: u32,
    /// The last reading at or before the call's first byte (its time,
    /// resident bytes).
    pub before: Option<(Millis, u64)>,
    /// The first reading at or after its last byte.
    pub after: Option<(Millis, u64)>,
    /// Readings inside the call.
    pub during: Vec<(Millis, u64)>,
    /// CPU over the readings covering the call, in tenths of a percent of
    /// one core.
    pub cpu_tenths: Option<u32>,
    /// How often earwig read it (ms).
    pub every_ms: u64,
}

/// How far from the call a reading may be and still count as "just
/// before" or "just after".
const NEAR_MS: Millis = 3_000;

impl ProcessDuring {
    /// From `readings` (any order), those of `pid` around the call.
    /// `None` when no reading is near it.
    pub fn of(
        readings: &[ResourceSample],
        pid: u32,
        start_ms: Millis,
        end_ms: Millis,
    ) -> Option<ProcessDuring> {
        let mut r: Vec<&ResourceSample> = readings
            .iter()
            .filter(|r| r.pid == pid && r.resident_bytes.is_some())
            .collect();
        r.sort_by_key(|r| r.ts_ms);
        let res = |r: &ResourceSample| (r.ts_ms, r.resident_bytes.unwrap_or(0));
        let before = r
            .iter()
            .rev()
            .find(|x| x.ts_ms <= start_ms && start_ms - x.ts_ms <= NEAR_MS)
            .map(|x| res(x));
        let after = r
            .iter()
            .find(|x| x.ts_ms >= end_ms && x.ts_ms - end_ms <= NEAR_MS)
            .map(|x| res(x));
        let during: Vec<(Millis, u64)> = r
            .iter()
            .filter(|x| x.ts_ms > start_ms && x.ts_ms < end_ms)
            .map(|x| res(x))
            .collect();
        if before.is_none() && after.is_none() && during.is_empty() {
            return None;
        }
        // Each reading's CPU is over the time since the one before: the
        // readings from just after the first byte to the first at or
        // after the last cover the call.
        let cover: Vec<u32> = r
            .iter()
            .filter(|x| x.ts_ms > start_ms && x.ts_ms <= after.map_or(end_ms, |a| a.0))
            .filter_map(|x| x.cpu_tenths)
            .collect();
        let cpu_tenths = (!cover.is_empty()).then(|| {
            (cover.iter().map(|c| u64::from(*c)).sum::<u64>() / cover.len() as u64) as u32
        });
        let gaps: Vec<u64> = r.windows(2).map(|w| w[1].ts_ms - w[0].ts_ms).collect();
        let every_ms = if gaps.is_empty() {
            1000
        } else {
            let mut g = gaps.clone();
            g.sort_unstable();
            g[g.len() / 2]
        };
        Some(ProcessDuring {
            pid,
            before,
            after,
            during,
            cpu_tenths,
            every_ms,
        })
    }

    /// The highest reading inside the call.
    pub fn peak(&self) -> Option<(Millis, u64)> {
        self.during.iter().copied().max_by_key(|x| x.1)
    }

    /// Resident memory change across the call (after minus before).
    pub fn change(&self) -> Option<i64> {
        Some(self.after?.1 as i64 - self.before?.1 as i64)
    }

    /// The memory line, in plain words.
    pub fn line(&self, start_ms: Millis, end_ms: Millis) -> String {
        let mut s = format!(
            "Process memory during this call (the whole process, pid {}, read every {}): ",
            self.pid,
            human_us(self.every_ms * 1000)
        );
        match (self.before, self.after) {
            (Some(b), Some(a)) => s.push_str(&format!(
                "{} (read {} before it), then {} (read {} after it): {}",
                human_bytes(b.1),
                human_us(start_ms.saturating_sub(b.0) * 1000),
                human_bytes(a.1),
                human_us(a.0.saturating_sub(end_ms) * 1000),
                signed_bytes(a.1 as i64 - b.1 as i64)
            )),
            (Some(b), None) => s.push_str(&format!(
                "{} (read {} before it); no reading after yet",
                human_bytes(b.1),
                human_us(start_ms.saturating_sub(b.0) * 1000)
            )),
            (None, Some(a)) => s.push_str(&format!(
                "{} (read {} after it); no reading before",
                human_bytes(a.1),
                human_us(a.0.saturating_sub(end_ms) * 1000)
            )),
            (None, None) => s.push_str("no reading just before or after"),
        }
        match self.peak() {
            Some(p) => s.push_str(&format!(
                "; highest read during it {} ({} reading{})",
                human_bytes(p.1),
                self.during.len(),
                if self.during.len() == 1 { "" } else { "s" }
            )),
            None => s.push_str("; no reading fell inside the call"),
        }
        if let Some(c) = self.cpu_tenths {
            s.push_str(&format!(
                ". CPU of the whole process over the second{} around it: {:.0}% of one core",
                if self.during.len() > 1 { "s" } else { "" },
                f64::from(c) / 10.0
            ));
        }
        s.push_str(". Other calls in flight at the same time share these figures.");
        s
    }
}

/// `+3.0 MB`, `-512 KB`, `±0 B`.
pub fn signed_bytes(d: i64) -> String {
    match d {
        0 => "±0 B".into(),
        d if d > 0 => format!("+{}", human_bytes(d as u64)),
        d => format!("-{}", human_bytes(d.unsigned_abs())),
    }
}

// ---------------------------------------------------------------- summary

/// What the summary sentence is made from: the process that served the
/// call (its path and interval), its outbound flows, its memory.
pub struct SummaryOf<'a> {
    pub span_us: u64,
    pub path: Option<&'a CallPath>,
    pub interval_us: u64,
    pub outbound: &'a [Outbound],
    pub memory: Option<&'a ProcessDuring>,
}

/// One sentence of what the call did, from the data: `300ms: 234ms in
/// fib (your code, busy), 2 outbound calls took 41ms, process memory
/// +3.0 MB, 1 garbage collection paused 2.0ms.`
pub fn summary(s: &SummaryOf) -> String {
    let mut parts: Vec<String> = Vec::new();
    let exact: Vec<&ExactStep> = s
        .path
        .map(|p| {
            p.exact
                .iter()
                .filter(|x| x.is_step() && x.depth == 0)
                .collect()
        })
        .unwrap_or_default();
    if !exact.is_empty() {
        // The steps (a workflow's nodes): how many, and the largest.
        let n = exact.len();
        let mut big = exact.clone();
        big.sort_by_key(|x| std::cmp::Reverse(x.us()));
        let mut words = format!("{n} step{}", if n == 1 { "" } else { "s" });
        for (i, x) in big.iter().take(2).enumerate() {
            words.push_str(&format!(
                "{} {} {} ({})",
                if i == 0 { ": most in" } else { ", then" },
                x.name(),
                human_us(x.us()),
                share_text(x.us(), s.span_us)
            ));
        }
        let between: u64 = s
            .path
            .map(|p| {
                p.exact
                    .iter()
                    .filter(|x| !x.is_step())
                    .map(ExactStep::us)
                    .sum()
            })
            .unwrap_or(0);
        if between > 0 {
            words.push_str(&format!(", {} outside the steps", human_us(between)));
        }
        parts.push(words);
    }
    if let Some(p) = s.path.filter(|_| exact.is_empty()) {
        let mut steps: Vec<&Step> = p.largest_steps(2);
        steps.retain(|x| x.us > 0);
        for st in steps {
            let busy = st.busy_samples();
            let how = if st.waiting == 0 {
                "busy"
            } else if busy == 0 {
                "waiting"
            } else if busy >= st.waiting {
                "mostly busy"
            } else {
                "mostly waiting"
            };
            let mostly = st
                .mostly
                .as_ref()
                .map(|m| format!("; mostly in {m}"))
                .unwrap_or_default();
            parts.push(format!(
                "{} in {} (your code, {how}{mostly})",
                human_us(st.us),
                st.what.label()
            ));
        }
        if parts.is_empty() && !p.flow.is_empty() {
            let waiting: u64 = p
                .flow
                .iter()
                .filter(|x| matches!(x.what, StepWhat::Waiting(_)))
                .map(Segment::us)
                .sum();
            if waiting > 0 {
                parts.push(format!("{} waiting outside your code", human_us(waiting)));
            }
        }
    }
    // Calls an inner call made are that call's (its own pane counts them).
    let own: Vec<&Outbound> = s
        .outbound
        .iter()
        .filter(|o| !matches!(o.link, Link::Inner(_)))
        .collect();
    if !own.is_empty() {
        let n = own.len();
        let took: u64 = own.iter().filter_map(|o| o.us).sum();
        parts.push(format!(
            "{n} outbound call{} took {}",
            if n == 1 { "" } else { "s" },
            human_us(took)
        ));
    }
    if let Some(d) = s.memory.and_then(ProcessDuring::change) {
        parts.push(format!("process memory {}", signed_bytes(d)));
    }
    if let Some(p) = s.path {
        let g = &p.gc;
        if g.collections > 0 {
            parts.push(format!(
                "{} garbage collection{} paused {}",
                g.collections,
                if g.collections == 1 { "" } else { "s" },
                human_us(g.pause_us)
            ));
        } else if g.samples > 0 {
            parts.push(format!(
                "about {} in the garbage collector",
                human_us(g.samples * s.interval_us)
            ));
        }
    }
    if parts.is_empty() {
        return format!(
            "{}: earwig has no samples of this call.",
            human_us(s.span_us)
        );
    }
    format!("{}: {}.", human_us(s.span_us), parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call path node by hand: `(function, package, app, waiting)`.
    fn pn(
        function: &str,
        package: &str,
        app: bool,
        waiting: bool,
        samples: u64,
        self_samples: u64,
        children: Vec<PathNode>,
    ) -> PathNode {
        PathNode {
            kind: PathKind::Frame(PathFrame {
                function: function.into(),
                module: package.into(),
                namespace: Some(if app { "your code" } else { package }.into()),
                source: Some(format!("{package}/{function}.py:1")),
                origin: Some(if app {
                    CodeOrigin::App
                } else {
                    CodeOrigin::Library
                }),
                waiting,
                label: None,
            }),
            samples,
            self_samples,
            waiting: if waiting { samples } else { 0 },
            children,
        }
    }

    /// The handler (own) calls `fetch` (own), which calls boto3, whose
    /// time is mostly in ssl; and `record` (own) waits on a socket. The
    /// handler's own share is small: the ranking is by what each own
    /// function holds itself, with the library beneath it named.
    #[test]
    fn the_slowest_own_functions_name_the_library_beneath() {
        let ssl = pn("load_default_certs", "ssl", false, false, 12, 12, vec![]);
        let boto = pn("client", "boto3", false, false, 14, 2, vec![ssl]);
        let fetch = pn("fetch", "app", true, false, 15, 1, vec![boto]);
        let sock = pn("readinto", "socket", false, true, 6, 6, vec![]);
        let record = pn("record", "app", true, false, 6, 0, vec![sock]);
        let handler = pn("handler", "app", true, false, 23, 2, vec![fetch, record]);
        let top = vec![pn("run", "uvicorn", false, false, 25, 2, vec![handler])];
        let c = own_costs(&top, 5);
        let names: Vec<&str> = c.iter().map(|o| o.frame.function.as_str()).collect();
        assert_eq!(names, ["fetch", "record", "handler"]);
        assert_eq!((c[0].samples, c[0].total), (15, 15));
        let m = c[0].mostly.as_ref().unwrap();
        assert_eq!(
            (m.package.as_str(), m.function.as_str(), m.samples),
            ("boto3", "load_default_certs", 14)
        );
        let m = c[1].mostly.as_ref().unwrap();
        assert!(m.waiting && m.package == "socket", "{m:?}");
        assert_eq!(c[1].waiting, 6);
        // The handler holds only its own code: the rest is its callees'.
        assert_eq!((c[2].samples, c[2].total), (2, 23));
        assert!(c[2].mostly.is_none());
        assert_eq!(own_costs(&top, 1).len(), 1);

        // Seen live (2026-12-21): a generator expression led the list as
        // `spin.<locals>.<genexpr>`. It is a line of `spin`.
        let gen_expr = pn("spin.<locals>.<genexpr>", "app", true, false, 8, 8, vec![]);
        let spin = pn("spin", "app", true, false, 9, 1, vec![gen_expr]);
        let load = pn("load_customer", "app", true, false, 9, 0, vec![spin]);
        let c = own_costs(&[load], 5);
        let names: Vec<&str> = c.iter().map(|o| o.frame.function.as_str()).collect();
        // load_customer holds nothing itself; spin says it called it.
        assert_eq!(names, ["spin"]);
        assert_eq!((c[0].samples, c[0].total), (9, 9));
        assert_eq!(c[0].from, ["load_customer"]);
        assert_eq!(holding_function("spin.<locals>.<genexpr>"), "spin");
        assert_eq!(holding_function("Shop.do_GET"), "Shop.do_GET");
        assert_eq!(holding_function("<lambda>"), "<lambda>");

        // The way to `record`: its ancestors open, nothing else.
        let toward = keys_toward(&top, &|n| n.frame().is_some_and(|f| f.function == "record"));
        let rows = rows_opening(&top, 1_000_000, false, &|_| false, &toward);
        let shown: Vec<String> = rows.iter().map(|r| r.node.name()).collect();
        assert!(shown.contains(&"record".to_string()), "{shown:?}");
        assert!(!shown.contains(&"readinto".to_string()), "{shown:?}");
    }

    fn f(function: &str, origin: CodeOrigin) -> TimedFrame {
        TimedFrame {
            function: function.into(),
            module: if origin == CodeOrigin::App {
                "app".into()
            } else {
                "uvicorn".into()
            },
            namespace: Some(
                if origin == CodeOrigin::App {
                    "your code"
                } else {
                    "uvicorn"
                }
                .into(),
            ),
            source: Some(format!("{function}.py:1")),
            origin: Some(origin),
            waiting: false,
        }
    }

    fn wait(function: &str) -> TimedFrame {
        TimedFrame {
            function: function.into(),
            module: "selectors".into(),
            namespace: Some("stdlib".into()),
            source: None,
            origin: Some(CodeOrigin::Stdlib),
            waiting: true,
        }
    }

    /// A 300 ms call sampled every 5 ms on one thread: 10 ms in the
    /// framework, 100 ms in `a`, 150 ms in `b` (mostly in its callee
    /// `inner`), 40 ms waiting in the event loop.
    fn handler_call() -> CallPath {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let loop_ = acc.frame(&f("run", CodeOrigin::Library));
        let app = acc.frame(&f("app_call", CodeOrigin::Library));
        let h = acc.frame(&f("handler", CodeOrigin::App));
        let a = acc.frame(&f("a", CodeOrigin::App));
        let b = acc.frame(&f("b", CodeOrigin::App));
        let inner = acc.frame(&f("inner", CodeOrigin::App));
        let sel = acc.frame(&wait("select"));
        let start = 1_000_000u64;
        for i in 0..60u64 {
            let at = start + i * 5000 + 2500;
            let ms = i * 5;
            let stack: Vec<u32> = if ms < 10 {
                vec![loop_, app]
            } else if ms < 110 {
                vec![loop_, app, h, a]
            } else if ms < 260 {
                if i % 3 == 0 {
                    vec![loop_, app, h, b]
                } else {
                    vec![loop_, app, h, b, inner]
                }
            } else {
                vec![loop_, sel]
            };
            acc.sample(at, "MainThread", &stack, None);
        }
        acc.finish(start, start + 300_000, 5000)
    }

    #[test]
    fn the_tree_has_both_steps_under_the_handler_and_counts_waiting() {
        let p = handler_call();
        assert_eq!(p.threads.len(), 1);
        let t = &p.threads[0];
        assert_eq!(t.samples, 60);
        assert_eq!(t.waiting, 8);
        // run → app_call → handler → [b, a]: busiest first.
        let run = &t.top[0];
        assert_eq!(run.name(), "run");
        assert_eq!(run.samples, 60);
        assert_eq!(run.waiting, 8);
        let handler = &run.children[0].children[0];
        assert_eq!(handler.name(), "handler");
        let kids: Vec<String> = handler.children.iter().map(PathNode::name).collect();
        assert_eq!(kids, ["b", "a"]);
        assert_eq!(handler.children[0].samples, 30);
        assert_eq!(handler.children[0].self_samples, 10);
        assert_eq!(handler.children[1].samples, 20);
        assert_eq!(handler.self_samples, 0);
        // Folded: the framework frames above the handler are one line,
        // the wait in select stays visible.
        let folded = fold_framework(&t.top);
        assert_eq!(folded.len(), 1);
        assert!(
            matches!(folded[0].kind, PathKind::Folded { frames: 2, .. }),
            "{:?}",
            folded[0].kind
        );
        assert_eq!(folded[0].name(), "… 2 framework frames (uvicorn)");
        assert_eq!(folded[0].samples, 60);
        assert_eq!(folded[0].self_samples, 2);
        let under: Vec<String> = folded[0].children.iter().map(PathNode::name).collect();
        assert_eq!(under, ["handler", "select"]);
        assert_eq!(folded[0].children[1].waiting, 8);
    }

    #[test]
    fn the_flow_reads_as_steps_in_order() {
        let p = handler_call();
        // The spine is the handler; its steps a and b.
        assert_eq!(
            p.spine
                .iter()
                .map(|f| f.function.as_str())
                .collect::<Vec<_>>(),
            ["handler"]
        );
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(
            labels,
            ["in uvicorn", "a", "b", "waiting (select)"],
            "{:?}",
            p.flow
        );
        let a = &p.flow[1];
        let b = &p.flow[2];
        assert_eq!(a.from_us, 10_000, "{a:?}");
        assert!((95_000..=105_000).contains(&a.us()), "{a:?}");
        assert!((145_000..=155_000).contains(&b.us()), "{b:?}");
        assert_eq!(p.flow.last().unwrap().to_us, 300_000);
        assert_eq!(p.flow[0].from_us, 0);
        // Each stretch begins where the one before ends.
        for w in p.flow.windows(2) {
            assert_eq!(w[0].to_us, w[1].from_us);
        }
        // Steps: b mostly in inner; the largest first.
        let b = p.steps.iter().find(|s| s.what.label() == "b").unwrap();
        assert_eq!(b.mostly.as_deref(), Some("inner"));
        let largest: Vec<String> = p.largest_steps(3).iter().map(|s| s.what.label()).collect();
        assert_eq!(largest, ["b", "a"]);
    }

    #[test]
    fn gaps_between_windows_are_not_sampled_and_tiny_stretches_merge() {
        let whats = vec![
            StepWhat::Step(
                PathFrame {
                    function: "a".into(),
                    ..PathFrame::default()
                },
                0,
            ),
            StepWhat::Step(
                PathFrame {
                    function: "b".into(),
                    ..PathFrame::default()
                },
                0,
            ),
        ];
        // a for 0..100 ms with one stray b sample at 50 ms; nothing from
        // 100 to 200 ms (between windows); b from 200 to 300 ms.
        let mut rounds = Vec::new();
        for i in 0..20u64 {
            rounds.push((i * 5000 + 2500, if i == 10 { 1 } else { 0 }, true));
        }
        for i in 40..60u64 {
            rounds.push((i * 5000 + 2500, 1, true));
        }
        let s = segment(&rounds, &whats, 5000, 300_000);
        let labels: Vec<String> = s.iter().map(|x| x.what.label()).collect();
        assert_eq!(labels, ["a", "not sampled", "b"], "{s:?}");
        assert_eq!(s[0].samples, 20, "the stray b went into a");
        assert_eq!(s[0].from_us, 0);
        assert_eq!(s[1].from_us, 100_000);
        assert_eq!(s[1].to_us, 200_000);
        assert_eq!(s[2].to_us, 300_000);
        // Before the first sample and after the last: not sampled.
        let late: Vec<(u64, u32, bool)> = (20..30u64).map(|i| (i * 5000, 0, false)).collect();
        let s = segment(&late, &whats, 5000, 300_000);
        let labels: Vec<String> = s.iter().map(|x| x.what.label()).collect();
        assert_eq!(labels, ["not sampled", "a", "not sampled"]);
        assert_eq!(s[1].waiting, 10);
        // No samples at all.
        let s = segment(&[], &whats, 5000, 300_000);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].what, StepWhat::NotSampled);
        // Many alternations stop at MAX_SEGMENTS.
        let many: Vec<(u64, u32, bool)> = (0..2000u64)
            .map(|i| (i * 1000, ((i / 3) % 2) as u32, true))
            .collect();
        let s = segment(&many, &whats, 1000, 2_000_000);
        assert!(s.len() <= MAX_SEGMENTS, "{}", s.len());
    }

    #[test]
    fn rows_open_by_share_and_flip_by_key() {
        let p = handler_call();
        let top = fold_framework(&p.threads[0].top);
        let none = |_: u64| false;
        let r = rows(&top, 60, false, &none);
        let names: Vec<String> = r.iter().map(|x| x.node.name()).collect();
        assert_eq!(
            names,
            [
                "… 2 framework frames (uvicorn)",
                "handler",
                "b",
                "inner",
                "a",
                "select"
            ]
        );
        // Flip the handler: its children go.
        let hk = r[1].key;
        let r2 = rows(&top, 60, false, &|k| k == hk);
        assert_eq!(r2.len(), 3);
        // All open shows everything.
        assert_eq!(rows(&top, 60, true, &|k| k == hk).len(), 6);
        // A thin line starts folded: a in a call of 1000 samples.
        let r3 = rows(&top, 1000, false, &none);
        assert!(!r3[0].open, "6% of the thread: folded");
    }

    /// A workflow: `do_POST` → `invoke` → the same `run` once per node,
    /// three nodes of 100 ms each, one after the other. With the agent's
    /// frame identity each node is its own step (`run #1`..`#3`); without
    /// it (Node's profiler) they read as one.
    #[test]
    fn repeated_calls_of_one_step_function_are_numbered() {
        let build = |known: bool| {
            let mut acc = PathAcc::default();
            acc.next_timeline();
            let h = acc.frame(&f("do_POST", CodeOrigin::App));
            let inv = acc.frame(&f("invoke", CodeOrigin::Library));
            let run = acc.frame(&f("call_node.<locals>.run", CodeOrigin::App));
            let ex = acc.frame(&f("execute_node", CodeOrigin::App));
            for i in 0..60u64 {
                // The first sample of each node: `run` (depth 2) is new.
                let fresh = if i == 0 {
                    Some(u16::MAX)
                } else if i % 20 == 0 {
                    Some(2)
                } else {
                    Some(4)
                };
                acc.sample(
                    i * 5000,
                    "Thread-3",
                    &[h, inv, run, ex],
                    fresh.filter(|_| known),
                );
            }
            acc.finish(0, 300_000, 5000)
        };
        let p = build(true);
        assert_eq!(
            p.spine
                .iter()
                .map(|f| f.function.as_str())
                .collect::<Vec<_>>(),
            ["do_POST"],
            "the spine stops above the repeated function"
        );
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(
            labels,
            [
                "call_node.<locals>.run #1",
                "call_node.<locals>.run #2",
                "call_node.<locals>.run #3"
            ]
        );
        assert_eq!(p.steps.len(), 3);
        assert!(
            p.steps.iter().all(|s| (95_000..=105_000).contains(&s.us)),
            "{:?}",
            p.steps
        );
        assert_eq!(p.steps[0].mostly.as_deref(), Some("execute_node"));
        // Unknown identity: one step of 300 ms.
        let p = build(false);
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(
            labels,
            ["execute_node"],
            "spine runs through run: {:?}",
            p.spine
        );
    }

    /// The owner's layout: the route and `call_node(..).run` are the
    /// app's; the engine and the nodes are installed packages. Marked as
    /// theirs, the nodes show under each step instead of folding away.
    #[test]
    fn own_packages_count_as_the_apps_code() {
        let lib = |function: &str, package: &str| TimedFrame {
            function: function.into(),
            module: format!("{package}.handler"),
            namespace: Some(package.into()),
            source: Some(format!("{package}/handler.py:7")),
            origin: Some(CodeOrigin::Library),
            waiting: false,
        };
        assert!(glob("node_*", "node_fetch") && glob("*", "x") && glob("a*b*c", "aXbYc"));
        assert!(!glob("node_*", "nod") && !glob("a*b", "ab_") && !glob("cfaas", "cfaas_engine"));
        let build = |own: &[String]| {
            let mut acc = PathAcc::owning(own);
            acc.next_timeline();
            let h = acc.frame(&f("do_POST", CodeOrigin::App));
            let inv = acc.frame(&lib("invoke", "langgraph"));
            let run = acc.frame(&f("call_node.<locals>.run", CodeOrigin::App));
            let ex = acc.frame(&lib("execute_node", "cfaas_engine"));
            let fetch = acc.frame(&lib("fetch", "node_fetch"));
            let summ = acc.frame(&lib("summarize", "node_summarize"));
            for i in 0..40u64 {
                let fresh = if i == 0 {
                    Some(u16::MAX)
                } else if i == 20 {
                    Some(2)
                } else {
                    Some(6)
                };
                let node = if i < 20 { fetch } else { summ };
                acc.sample(i * 5000, "Thread-3", &[h, inv, run, ex, node], fresh);
            }
            acc.finish(0, 200_000, 5000)
        };
        let theirs = build(&[]);
        let labels: Vec<String> = theirs.steps.iter().map(|s| s.what.label()).collect();
        assert_eq!(
            labels,
            ["call_node.<locals>.run #1", "call_node.<locals>.run #2"]
        );
        assert_eq!(theirs.steps[0].mostly, None, "library frames are not named");
        let folded = fold_framework(&theirs.threads[0].top);
        let names: Vec<String> = rows(&folded, 40, true, &|_| false)
            .iter()
            .map(|r| r.node.name())
            .collect();
        assert!(!names.iter().any(|n| n == "fetch"), "{names:?}");

        // Marked as theirs, the engine is part of the chain down to the
        // nodes, and the nodes are the steps.
        let mine = build(&["cfaas_engine".into(), "node_*".into()]);
        let labels: Vec<String> = mine.steps.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["fetch", "summarize"]);
        let spine: Vec<&str> = mine.spine.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(spine, ["do_POST", "call_node.<locals>.run", "execute_node"]);
        assert!(
            mine.steps
                .iter()
                .all(|s| (95_000..=105_000).contains(&s.us)),
            "{:?}",
            mine.steps
        );
        let folded = fold_framework(&mine.threads[0].top);
        let names: Vec<String> = rows(&folded, 40, true, &|_| false)
            .iter()
            .map(|r| r.node.name())
            .collect();
        assert!(names.iter().any(|n| n == "fetch"), "{names:?}");
        assert!(names.iter().any(|n| n == "summarize"), "{names:?}");
        assert!(
            names
                .iter()
                .any(|n| n.contains("framework frame") && n.contains("langgraph")),
            "{names:?}"
        );
    }

    /// `node_id`, read by the agent when each node's `run` began, names
    /// the steps; a label of a library frame or of another depth does not.
    #[test]
    fn step_labels_name_each_call() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("do_POST", CodeOrigin::App));
        let inv = acc.frame(&f("invoke", CodeOrigin::Library));
        let run = acc.frame(&f("call_node.<locals>.run", CodeOrigin::App));
        let ex = acc.frame(&f("execute_node", CodeOrigin::Library));
        let stack = [h, inv, run, ex];
        for i in 0..40u64 {
            let fresh = if i == 0 {
                Some(u16::MAX)
            } else if i == 20 {
                Some(2)
            } else {
                Some(4)
            };
            acc.sample(i * 5000, "Thread-3", &stack, fresh);
            if i == 0 {
                acc.label(&stack, 2, "node_id=agentExecutor_react0001");
                // The library frame's own `node_id` argument is not a step's.
                acc.label(&stack, 3, "node_id=ignored");
            }
            if i == 20 {
                acc.label(&stack, 2, "node_id=flowResponse_react0001");
            }
        }
        let p = acc.finish(0, 200_000, 5000);
        let labels: Vec<String> = p.steps.iter().map(|s| s.what.label()).collect();
        assert_eq!(
            labels,
            [
                "call_node.<locals>.run #1 [node_id=agentExecutor_react0001]",
                "call_node.<locals>.run #2 [node_id=flowResponse_react0001]"
            ]
        );
        // Listed as labelled calls too, each with its own stretch.
        let calls: Vec<(&str, u64, u64)> = p
            .labelled
            .iter()
            .map(|c| (c.label.as_str(), c.first_us / 1000, c.last_us / 1000))
            .collect();
        assert_eq!(
            calls,
            [
                ("node_id=agentExecutor_react0001", 0, 95),
                ("node_id=flowResponse_react0001", 100, 195)
            ]
        );
    }

    /// A node's id passed down (`run` → `execute_node` → `call_flow`, all
    /// the app's) names the outermost call once, not each frame.
    #[test]
    fn a_label_passed_down_names_one_call() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("run_flow", CodeOrigin::App));
        let run = acc.frame(&f("run", CodeOrigin::App));
        let ex = acc.frame(&f("execute_node", CodeOrigin::App));
        let cf = acc.frame(&f("call_flow", CodeOrigin::App));
        let stack = [h, run, ex, cf];
        for i in 0..10u64 {
            acc.sample(
                i * 5000,
                "worker",
                &stack,
                Some(if i == 0 { u16::MAX } else { 4 }),
            );
            if i == 0 {
                for d in 1..4 {
                    acc.label(&stack, d, "node_id=callFlow_outer0001");
                }
            }
        }
        let p = acc.finish(0, 50_000, 5000);
        let calls: Vec<(&str, &str)> = p
            .labelled
            .iter()
            .map(|c| (c.frame.function.as_str(), c.label.as_str()))
            .collect();
        assert_eq!(calls, [("run", "node_id=callFlow_outer0001")]);
    }

    /// `/flow/outer` calls `/flow/react-agent` on its own process: while
    /// the outer call's thread waits for the answer, another worker runs
    /// the inner call under the same handler. The outer's flow stays on
    /// its own thread (waiting in `call_flow`), not the inner's work.
    #[test]
    fn the_calls_own_thread_tells_its_flow() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("run_flow", CodeOrigin::App));
        let fetch = acc.frame(&f("fetch_definition", CodeOrigin::App));
        let graph = acc.frame(&f("run_graph", CodeOrigin::App));
        let sel = acc.frame(&wait("select"));
        for i in 0..40u64 {
            let at = i * 5000;
            if i < 10 {
                acc.sample(at, "worker-1", &[h, fetch], None);
            } else {
                // Outer: waiting for its call into the app.
                acc.sample(at, "worker-1", &[h, graph, sel], None);
                if i >= 14 {
                    // Inner: busy on another worker.
                    acc.sample(at, "worker-2", &[h, fetch], None);
                }
            }
        }
        let p = acc.finish(0, 200_000, 5000);
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["fetch_definition", "run_graph"], "{:?}", p.flow);
    }

    /// A short call that mostly waits (on its call into the app), with
    /// three busy samples, one of them the event loop's: still read under
    /// its handler.
    #[test]
    fn a_thinly_sampled_call_still_has_its_handler() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("run_flow", CodeOrigin::App));
        let graph = acc.frame(&f("run_graph", CodeOrigin::App));
        let other = acc.frame(&f("serve", CodeOrigin::App));
        let sel = acc.frame(&wait("readinto"));
        for i in 0..12u64 {
            let at = i * 4000;
            if i % 5 == 0 {
                acc.sample(at, "worker-1", &[h, graph], None);
            } else {
                acc.sample(at, "worker-1", &[h, graph, sel], None);
            }
        }
        acc.sample(8000, "loop", &[other], None);
        let p = acc.finish(0, 48_000, 4000);
        let spine: Vec<&str> = p.spine.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(spine, ["run_flow"]);
        let labels: Vec<String> = p.steps.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["run_graph"], "{:?}", p.flow);
    }

    /// uvicorn started from the app's script: the event loop's busy
    /// samples are under the script's `<module>`, the route's on a worker
    /// thread. The route is the handler, not the script.
    #[test]
    fn the_scripts_module_is_not_the_handler() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let module = acc.frame(&f("<module>", CodeOrigin::App));
        let lp = acc.frame(&f("run_forever", CodeOrigin::Library));
        let route = acc.frame(&f("steps_sync", CodeOrigin::App));
        let a = acc.frame(&f("step_a", CodeOrigin::App));
        let b = acc.frame(&f("step_b", CodeOrigin::App));
        for i in 0..40u64 {
            let at = i * 5000;
            // The loop is busy as well.
            acc.sample(at, "MainThread", &[module, lp], None);
            acc.sample(at, "worker", &[route, if i < 15 { a } else { b }], None);
        }
        let p = acc.finish(0, 200_000, 5000);
        let spine: Vec<&str> = p.spine.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(spine, ["steps_sync"]);
        let labels: Vec<String> = p.steps.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["step_a", "step_b"]);
    }

    /// The inner call's own pane: the outer call's thread already waits
    /// under the same handler when the inner one starts its handler on
    /// another thread. The inner's story is that thread's, and the outer's
    /// named call is not listed.
    #[test]
    fn the_inner_call_is_told_from_the_thread_it_started_on() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("run_flow", CodeOrigin::App));
        let fetch = acc.frame(&f("fetch_definition", CodeOrigin::App));
        let graph = acc.frame(&f("run_graph", CodeOrigin::App));
        let sel = acc.frame(&wait("readinto"));
        for i in 0..20u64 {
            let at = i * 5000;
            // Outer: waiting all along, nothing new since its last sample.
            acc.sample(at, "worker-1", &[h, graph, sel], Some(3));
            if i == 0 {
                acc.label(&[h, graph, sel], 1, "node_id=callFlow_outer0001");
            }
            let fresh = if i == 0 { Some(0) } else { Some(2) };
            acc.sample(
                at,
                "worker-2",
                &[h, if i < 8 { fetch } else { graph }],
                fresh,
            );
        }
        let p = acc.finish(0, 100_000, 5000);
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["fetch_definition", "run_graph"], "{:?}", p.flow);
        assert!(p.labelled.is_empty(), "{:?}", p.labelled);
        assert_eq!(p.home.as_deref(), Some("worker-2"));
    }

    /// `/flow/outer` calls `/flow/inner` on the same route: both threads
    /// start the handler in the call. That is two calls in flight, not a
    /// function called again: the handler is still the spine, and the
    /// outer's flow is its own thread's.
    #[test]
    fn two_threads_starting_the_handler_are_two_calls() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("run_flow", CodeOrigin::App));
        let a = acc.frame(&f("step_a", CodeOrigin::App));
        let call = acc.frame(&f("call_inner", CodeOrigin::App));
        let b = acc.frame(&f("step_b", CodeOrigin::App));
        let sel = acc.frame(&wait("readinto"));
        for i in 0..30u64 {
            let at = i * 5000;
            let (stack, fresh): (Vec<u32>, u16) = match i {
                0..10 => (vec![h, a], if i == 0 { 0 } else { 2 }),
                10..20 => (vec![h, call, sel], if i == 10 { 1 } else { 3 }),
                _ => (vec![h, b], if i == 20 { 1 } else { 2 }),
            };
            acc.sample(at, "worker", &stack, Some(fresh));
            if (10..20).contains(&i) {
                let fresh = if i == 10 { 0 } else { 2 };
                acc.sample(
                    at,
                    "worker #2",
                    &[h, if i < 15 { a } else { b }],
                    Some(fresh),
                );
            }
        }
        let p = acc.finish(0, 150_000, 5000);
        let spine: Vec<&str> = p.spine.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(spine, ["run_flow"]);
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["step_a", "call_inner", "step_b"], "{:?}", p.flow);
        assert_eq!(p.home.as_deref(), Some("worker"));
    }

    #[test]
    fn several_threads_follow_the_busy_one() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let main = acc.frame(&f("main", CodeOrigin::App));
        let sel = acc.frame(&wait("select"));
        let h = acc.frame(&f("do_GET", CodeOrigin::App));
        let a = acc.frame(&f("a", CodeOrigin::App));
        let b = acc.frame(&f("b", CodeOrigin::App));
        let start = 0u64;
        for i in 0..60u64 {
            let at = i * 5000;
            acc.sample(at, "MainThread", &[main, sel], None);
            if i >= 1 {
                acc.sample(at, "Thread-1", &[h, if i < 22 { a } else { b }], None);
            }
        }
        let p = acc.finish(start, 300_000, 5000);
        assert_eq!(p.threads[0].thread, "Thread-1", "busiest first");
        let labels: Vec<String> = p.flow.iter().map(|s| s.what.label()).collect();
        assert_eq!(labels, ["a", "b"], "{:?}", p.flow);
        assert!(
            p.flow[0].us() >= 95_000 && p.flow[0].us() <= 115_000,
            "{:?}",
            p.flow
        );
    }

    #[test]
    fn the_path_is_bounded() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        // 30 different stacks of 300 frames: 9000 nodes wanted.
        for s in 0..30u64 {
            let frames: Vec<u32> = (0..300)
                .map(|i| acc.frame(&f(&format!("s{s}f{i}"), CodeOrigin::App)))
                .collect();
            acc.sample(s, "t", &frames, None);
        }
        // A stack deeper than MAX_DEPTH is cut there.
        let deep: Vec<u32> = (0..MAX_DEPTH + 100)
            .map(|i| acc.frame(&f(&format!("d{i}"), CodeOrigin::App)))
            .collect();
        acc.sample(40, "u", &deep, None);
        let p = acc.finish(0, 1000, 1000);
        assert!(p.truncated);
        assert!(p.node_count() <= MAX_PATH_NODES + 2, "{}", p.node_count());
        assert_eq!(p.threads.iter().map(|t| t.samples).sum::<u64>(), 31);
    }

    #[test]
    fn gc_events_in_the_call_count() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let a = acc.frame(&f("a", CodeOrigin::App));
        acc.sample(10_000, "t", &[a], None);
        acc.gc(50_000, 52_000, 120);
        acc.gc(400_000, 401_000, 3); // after the call
        let p = acc.finish(0, 300_000, 5000);
        assert_eq!(p.gc.collections, 1);
        assert_eq!(p.gc.pause_us, 2000);
        assert_eq!(p.gc.collected, 120);
        assert_eq!(p.gc.spans, [(50_000, 52_000)]);
    }

    fn reading(pid: u32, ts_ms: Millis, mb: u64, cpu: u32) -> ResourceSample {
        ResourceSample {
            pid,
            ts_ms,
            resident_bytes: Some(mb << 20),
            cpu_tenths: Some(cpu),
            ..ResourceSample::default()
        }
    }

    #[test]
    fn memory_around_the_call_and_said_as_the_whole_process() {
        let rs = vec![
            reading(7, 1000, 40, 10),
            reading(7, 2000, 44, 900),
            reading(7, 3000, 43, 950),
            reading(7, 4000, 43, 20),
            reading(8, 2500, 999, 0),
        ];
        // A call from 1.2 s to 3.4 s.
        let d = ProcessDuring::of(&rs, 7, 1200, 3400).unwrap();
        assert_eq!(d.before, Some((1000, 40 << 20)));
        assert_eq!(d.after, Some((4000, 43 << 20)));
        assert_eq!(d.during.len(), 2);
        assert_eq!(d.peak(), Some((2000, 44 << 20)));
        assert_eq!(d.change(), Some(3 << 20));
        assert_eq!(d.every_ms, 1000);
        assert_eq!(d.cpu_tenths, Some((900 + 950 + 20) / 3));
        let line = d.line(1200, 3400);
        assert!(line.contains("the whole process, pid 7"), "{line}");
        assert!(
            line.contains(
                "40.0 MB (read 200ms before it), then 43.0 MB (read 600ms after it): +3.0 MB"
            ),
            "{line}"
        );
        assert!(line.contains("highest read during it 44.0 MB"), "{line}");
        assert!(line.contains("Other calls in flight"), "{line}");
        // A short call between two readings: none inside.
        let d = ProcessDuring::of(&rs, 7, 2100, 2400).unwrap();
        assert!(d.during.is_empty());
        assert!(
            d.line(2100, 2400)
                .contains("no reading fell inside the call")
        );
        // Nothing near: none.
        assert!(ProcessDuring::of(&rs, 7, 60_000, 61_000).is_none());
        assert!(ProcessDuring::of(&rs, 9, 1200, 3400).is_none());
    }

    #[test]
    fn outbound_flows_by_time_and_process() {
        let mk = |id: u64, pid: u32, ts: Millis, dir: Direction| Flow {
            id,
            pid: Some(pid),
            ts_ms: ts,
            end_ms: Some(ts + 40),
            direction: dir,
            ..Flow::default()
        };
        let flows = vec![
            mk(1, 7, 1000, Direction::Inbound), // the call itself
            mk(2, 7, 1100, Direction::Outbound),
            mk(3, 7, 900, Direction::Outbound),  // before
            mk(4, 8, 1100, Direction::Outbound), // another process
            mk(5, 7, 1050, Direction::Outbound),
            mk(6, 7, 1300, Direction::Outbound), // after
        ];
        let o = outbound_during(&flows, &[7], 1000, 1300, 1, 2000);
        assert_eq!(o.iter().map(|x| x.id).collect::<Vec<_>>(), [5, 2]);
        assert!(o.iter().all(|x| !x.to_app));
        // A call this process made to itself (shown once, as the server's
        // incoming row with the caller as its peer): listed, and that
        // row knows the call it came from.
        let mut inner = mk(9, 7, 1120, Direction::Inbound);
        inner.peer_pid = Some(7);
        let mut flows2 = flows.clone();
        flows2[0].end_ms = Some(1300);
        flows2.push(inner.clone());
        let o2 = outbound_during(&flows2, &[7], 1000, 1300, 1, 2000);
        assert_eq!(
            o2.iter().map(|x| (x.id, x.to_app)).collect::<Vec<_>>(),
            [(5, false), (2, false), (9, true)]
        );
        assert_eq!(called_from(&inner, &flows2).map(|f| f.id), Some(1));
        assert_eq!(called_from(&flows2[0], &flows2), None, "no caller known");
        assert_eq!(o[0].from_us, 50_000);
        assert_eq!(o[0].us, Some(40_000));
        // Inside a step, by its stretches.
        let flow = vec![
            Segment {
                from_us: 0,
                to_us: 80_000,
                what: StepWhat::Outside("x".into()),
                samples: 4,
                waiting: 0,
            },
            Segment {
                from_us: 80_000,
                to_us: 300_000,
                what: StepWhat::Step(
                    PathFrame {
                        function: "b".into(),
                        ..PathFrame::default()
                    },
                    0,
                ),
                samples: 40,
                waiting: 20,
            },
        ];
        let inb = outbound_in(&flow, &flow[1].what, &o);
        assert_eq!(inb.iter().map(|x| x.id).collect::<Vec<_>>(), [2]);
    }

    fn exact_call(
        seq: u64,
        parent: u64,
        from_ms: u64,
        to_ms: u64,
        thread: &str,
        label: &str,
    ) -> ExactCall {
        ExactCall {
            seq,
            parent,
            start_us: 1_000_000 + from_ms * 1000,
            end_us: 1_000_000 + to_ms * 1000,
            thread: thread.into(),
            native: if thread == "worker" { 77 } else { 88 },
            label: label.into(),
            function: "call_node.<locals>.run".into(),
            module: "app.flow".into(),
            source: "flow.py:41".into(),
            origin: Some(CodeOrigin::App),
            raised: None,
        }
    }

    /// A 300 ms call on thread "worker" (sampled every 5 ms: framework,
    /// then `a`, then `b`), its steps timed exactly.
    fn exact_acc(calls: &[ExactCall], on: bool) -> CallPath {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let loop_ = acc.frame(&f("run", CodeOrigin::Library));
        let h = acc.frame(&f("handler", CodeOrigin::App));
        let a = acc.frame(&f("fetch_definition", CodeOrigin::App));
        let b = acc.frame(&f("run_graph", CodeOrigin::App));
        let sel = acc.frame(&wait("select"));
        for i in 0..60u64 {
            let ms = i * 5;
            let at = 1_000_000 + ms * 1000 + 2500;
            let stack = if ms < 20 {
                vec![loop_, h, a]
            } else if ms < 280 {
                vec![loop_, h, b]
            } else {
                vec![loop_, h, b, sel]
            };
            acc.sample(at, "worker", &stack, None);
            acc.sample(at, "MainThread", &[loop_, sel], None);
        }
        acc.thread_native("worker", 77);
        acc.exact_state(&ExactState {
            on,
            first_seen: true,
            ..ExactState::default()
        });
        for c in calls {
            acc.exact(c);
            acc.exact(c); // twice (two lists): once
        }
        acc.finish(1_000_000, 1_300_000, 5000)
    }

    #[test]
    fn exact_steps_are_the_steps_with_the_time_between() {
        let calls = [
            exact_call(1, 0, 20, 200, "worker", "node_id=agentExecutor_react0001"),
            // Nested inside the first.
            exact_call(2, 1, 50, 80, "worker", "node_id=tool_call"),
            exact_call(3, 0, 210, 260, "worker", "node_id=flowResponse_react0001"),
            // Another call's step on another thread: not this call's.
            exact_call(4, 0, 30, 90, "other", "node_id=elsewhere"),
        ];
        let p = exact_acc(&calls, true);
        assert_eq!(p.home.as_deref(), Some("worker"));
        assert_eq!(p.home_native, Some(77));
        let rows: Vec<(String, u64, u64, u8)> = p
            .exact
            .iter()
            .map(|r| (r.name(), r.from_us / 1000, r.to_us / 1000, r.depth))
            .collect();
        assert_eq!(
            rows,
            [
                ("before the first step".to_string(), 0, 20, 0),
                ("agentExecutor_react0001".to_string(), 20, 200, 0),
                ("tool_call".to_string(), 50, 80, 1),
                ("between steps".to_string(), 200, 210, 0),
                ("flowResponse_react0001".to_string(), 210, 260, 0),
                ("after the last step".to_string(), 260, 300, 0),
            ]
        );
        // What ran before the first step: the samples' fetch_definition.
        match &p.exact[0].what {
            ExactWhat::Gap(GapPlace::Before, ran) => {
                assert_eq!(ran[0].0, "fetch_definition", "{ran:?}");
                assert!(ran[0].1 >= 15_000, "{ran:?}");
            }
            w => panic!("{w:?}"),
        }
        // Busy and waiting from the thread's samples inside each step.
        let first = &p.exact[1];
        assert_eq!(first.samples, 36);
        assert_eq!(first.waiting, 0);
        let after = &p.exact[5];
        assert!(after.waiting > 0, "{after:?}");
        // The sentence talks about the steps.
        let s = summary(&SummaryOf {
            span_us: 300_000,
            path: Some(&p),
            interval_us: 5000,
            outbound: &[],
            memory: None,
        });
        assert!(
            s.starts_with(
                "300ms: 2 steps: most in agentExecutor_react0001 180ms (60%), then \
                 flowResponse_react0001 50.0ms (17%), 70.0ms outside the steps"
            ),
            "{s}"
        );
        // Seen live (2026-12-21): a step that ran reads "<1%", not "0%"
        // (and the sentence rounds as the Took most line does).
        let long = summary(&SummaryOf {
            span_us: 60_000_000,
            path: Some(&p),
            interval_us: 5000,
            outbound: &[],
            memory: None,
        });
        assert!(
            long.contains("most in agentExecutor_react0001 180ms (<1%)"),
            "{long}"
        );
        assert_eq!(share_text(451, 63_000), "1%");
        assert_eq!(share_text(482, 195_000), "<1%");
        assert_eq!(share_text(0, 195_000), "0%");
        assert_eq!(share_text(34_500, 63_000), "55%");
        // Off (Python 3.11, say): no exact steps, the sampled ones stay.
        let off = exact_acc(&calls, false);
        assert!(off.exact.is_empty());
        assert!(!off.steps.is_empty());
    }

    /// No handler seen in the samples (the outer call's first window, a
    /// thread pool's frames): the steps are the thread's whose step began
    /// first, when every other thread's steps inside the call ran within
    /// one of its steps (the inner call it made to the app); not when
    /// another thread's ran on their own (another call in flight).
    #[test]
    fn without_a_handler_the_first_steps_thread_is_the_calls_when_the_rest_nest() {
        let story = |calls: &[ExactCall]| -> Vec<String> {
            let mut acc = PathAcc::default();
            acc.next_timeline();
            let sel = acc.frame(&wait("select"));
            for i in 0..60u64 {
                acc.sample(1_000_000 + i * 5000 + 2500, "MainThread", &[sel], None);
            }
            acc.exact_state(&ExactState {
                on: true,
                ..ExactState::default()
            });
            for c in calls {
                acc.exact(c);
            }
            let p = acc.finish(1_000_000, 1_300_000, 5000);
            p.exact
                .iter()
                .filter(|r| r.is_step())
                .map(|r| r.name())
                .collect()
        };
        let outer = exact_call(1, 0, 20, 200, "worker", "node_id=callFlow_outer0001");
        let nested = [
            outer.clone(),
            exact_call(2, 0, 50, 100, "other", "node_id=agentExecutor_react0001"),
            exact_call(3, 0, 100, 150, "other", "node_id=flowResponse_react0001"),
        ];
        assert_eq!(story(&nested), ["callFlow_outer0001"]);
        let apart = [
            outer,
            exact_call(4, 0, 210, 250, "other", "node_id=elsewhere"),
        ];
        assert!(story(&apart).is_empty(), "{:?}", story(&apart));
    }

    #[test]
    fn a_labelled_call_seen_before_it_was_timed_is_a_sampled_row() {
        // `run` first seen by samples (labels only): its first call has a
        // sampled label, the second is timed exactly.
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("handler", CodeOrigin::App));
        let run = acc.frame(&f("run", CodeOrigin::App));
        for i in 0..20u64 {
            let at = 1_000_000 + i * 5000 + 2500;
            acc.sample(
                at,
                "worker",
                &[h, run],
                Some(if i == 0 { 1 } else { u16::MAX }),
            );
            if i == 0 {
                acc.label(&[h, run], 1, "node_id=first");
            }
        }
        acc.thread_native("worker", 77);
        acc.exact_state(&ExactState {
            on: true,
            first_seen: true,
            ..ExactState::default()
        });
        acc.exact(&exact_call(9, 0, 60, 100, "worker", "node_id=second"));
        let p = acc.finish(1_000_000, 1_100_000, 5000);
        let steps: Vec<(String, bool)> = p
            .exact
            .iter()
            .filter(|r| r.is_step())
            .map(|r| (r.name(), matches!(r.what, ExactWhat::Sampled(_))))
            .collect();
        assert_eq!(
            steps,
            [("first".to_string(), true), ("second".to_string(), false)]
        );

        // Seen live (2026-12-21): a call timed exactly whose first sample
        // reads a moment before its exact start (the round's time is
        // taken before its frames are read) is one step, not two.
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("handler", CodeOrigin::App));
        let run = acc.frame(&f("run", CodeOrigin::App));
        for i in 0..20u64 {
            let at = 1_000_000 + i * 5000 + 2500;
            acc.sample(
                at,
                "worker",
                &[h, run],
                Some(if i == 0 { 1 } else { u16::MAX }),
            );
            if i == 0 {
                acc.label(&[h, run], 1, "step=ship");
            }
        }
        acc.thread_native("worker", 77);
        acc.exact_state(&ExactState {
            on: true,
            first_seen: true,
            ..ExactState::default()
        });
        acc.exact(&exact_call(9, 0, 3, 100, "worker", "step=ship"));
        let p = acc.finish(1_000_000, 1_100_000, 5000);
        let steps: Vec<(String, bool)> = p
            .exact
            .iter()
            .filter(|r| r.is_step())
            .map(|r| (r.name(), matches!(r.what, ExactWhat::Sampled(_))))
            .collect();
        assert_eq!(steps, [("ship".to_string(), false)]);

        // With step functions named, every call of them is timed from its
        // first: a labelled call the samples saw and no timed call covers
        // (the factory that makes the node's `run`, which carries the
        // label too) is not a step.
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("handler", CodeOrigin::App));
        let factory = acc.frame(&f("call_node", CodeOrigin::App));
        for i in 0..20u64 {
            let at = 1_000_000 + i * 5000 + 2500;
            acc.sample(
                at,
                "worker",
                &[h, factory],
                Some(if i == 0 { 1 } else { u16::MAX }),
            );
            if i == 0 {
                acc.label(&[h, factory], 1, "node_id=first");
            }
        }
        acc.thread_native("worker", 77);
        acc.exact_state(&ExactState {
            on: true,
            first_seen: false,
            ..ExactState::default()
        });
        acc.exact(&exact_call(9, 0, 60, 100, "worker", "node_id=second"));
        let p = acc.finish(1_000_000, 1_100_000, 5000);
        let steps: Vec<String> = p
            .exact
            .iter()
            .filter(|r| r.is_step())
            .map(|r| r.name())
            .collect();
        assert_eq!(steps, ["second"]);
    }

    /// Seen live (2026-12-21): on the call a step function was found in,
    /// its runs before that are rows from samples, and one seen in a
    /// single sample read "pack 0µs (0%)" and stood in "Took most". A run
    /// seen in n samples lasted about n intervals: never 0.
    #[test]
    fn a_step_seen_in_one_sample_is_one_interval_not_nothing() {
        let mut acc = PathAcc::default();
        acc.next_timeline();
        let h = acc.frame(&f("handler", CodeOrigin::App));
        let run = acc.frame(&f("run_step", CodeOrigin::App));
        // check: two samples; pack: one; then the handler alone.
        for i in 0..8u64 {
            let at = 1_000_000 + i * 5000 + 2500;
            let (frames, fresh): (&[u32], u16) = match i {
                0 | 2 => (&[h, run], 1),
                1 => (&[h, run], u16::MAX),
                _ => (&[h], u16::MAX),
            };
            acc.sample(at, "worker", frames, Some(fresh));
            match i {
                0 => acc.label(&[h, run], 1, "step=check"),
                2 => acc.label(&[h, run], 1, "step=pack"),
                _ => {}
            }
        }
        acc.thread_native("worker", 77);
        acc.exact_state(&ExactState {
            on: true,
            first_seen: true,
            ..ExactState::default()
        });
        acc.exact(&exact_call(9, 0, 60, 80, "worker", "step=ship"));
        let p = acc.finish(1_000_000, 1_100_000, 5000);
        let steps: Vec<(String, u64)> = p
            .exact
            .iter()
            .filter(|r| r.is_step())
            .map(|r| (r.name(), r.to_us - r.from_us))
            .collect();
        assert_eq!(
            steps,
            [
                ("check".to_string(), 10_000),
                ("pack".to_string(), 5_000),
                ("ship".to_string(), 20_000)
            ]
        );
    }

    #[test]
    fn outbound_calls_are_tied_by_their_thread() {
        let o = |id: u64, from_ms: u64, us_ms: Option<u64>, thread: Option<u64>, to_app: bool| {
            Outbound {
                id,
                pid: 7,
                from_us: from_ms * 1000,
                us: us_ms.map(|u| u * 1000),
                request: String::new(),
                target: String::new(),
                service: String::new(),
                status: String::new(),
                bytes: 0,
                to_app,
                to_pid: None,
                thread,
                link: Link::Time,
            }
        };
        let mut out = vec![
            // The call's own S3 read.
            o(1, 5, Some(3), Some(77), false),
            // Its call into the app, written by its thread (the caller's
            // thread on the server's row).
            o(2, 10, Some(100), Some(77), true),
            // Made by the inner call's thread, inside it: folded under it.
            o(3, 20, Some(5), Some(99), false),
            // The same thread outside the inner call: another thread.
            o(4, 200, Some(5), Some(99), false),
            // No thread known: by time.
            o(5, 30, Some(5), None, false),
        ];
        link_outbound(&mut out, Some(77), &[(2, 99)]);
        assert_eq!(
            out.iter().map(|o| o.link).collect::<Vec<_>>(),
            [
                Link::Made,
                Link::Made,
                Link::Inner(2),
                Link::OtherThread,
                Link::Time
            ]
        );
        // The sentence counts the call's own, not the inner call's.
        let s = summary(&SummaryOf {
            span_us: 300_000,
            path: None,
            interval_us: 5000,
            outbound: &out,
            memory: None,
        });
        assert!(s.contains("4 outbound calls"), "{s}");
    }

    #[test]
    fn the_summary_sentence() {
        let p = handler_call();
        let o = vec![Outbound {
            id: 2,
            pid: 7,
            from_us: 120_000,
            us: Some(41_000),
            request: "POST /v1/run".into(),
            target: "api.foo:443".into(),
            service: String::new(),
            status: "200".into(),
            bytes: 900,
            to_app: false,
            to_pid: None,
            thread: None,
            link: Link::Time,
        }];
        let mem = ProcessDuring {
            pid: 7,
            before: Some((0, 40 << 20)),
            after: Some((1, 43 << 20)),
            ..ProcessDuring::default()
        };
        let mut p2 = p.clone();
        p2.gc = GcSummary {
            collections: 1,
            pause_us: 2000,
            ..GcSummary::default()
        };
        let s = summary(&SummaryOf {
            span_us: 300_000,
            path: Some(&p2),
            interval_us: 5000,
            outbound: &o,
            memory: Some(&mem),
        });
        assert_eq!(
            s,
            "300ms: 150ms in b (your code, busy; mostly in inner), 100ms in a (your code, busy), \
             1 outbound call took 41.0ms, process memory +3.0 MB, 1 garbage collection paused \
             2.0ms."
        );
        let s = summary(&SummaryOf {
            span_us: 300_000,
            path: None,
            interval_us: 5000,
            outbound: &[],
            memory: None,
        });
        assert_eq!(s, "300ms: earwig has no samples of this call.");
    }
}
