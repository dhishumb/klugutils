//! The Profile pane of a request's details: where the app's processes
//! spent the call's time, one block per process on the call's time axis.
//!
//! Only what earwig really sampled: a process whose profiler stamps each
//! sample with its time (earwig's Python agent, in Python programs earwig
//! started; Node's inspector, when it is open) gets the samples taken
//! while the call was in flight
//! ([`earwig_core::profile::timeline::slice_call`]): a lane on the shared
//! axis, its busiest functions and a flame graph. Every other process of
//! the app gets a block that says, in plain words, what earwig can and
//! cannot see for its runtime and what would make a per-call profile
//! possible. No number here is made up: a block without samples has no
//! numbers.
//!
//! The pane tells the call as a story, top to bottom: one sentence of
//! what it did ([`CallBuilt::summary`]), a short "how to read this"
//! ([`GUIDE`], hidden with a click and remembered), then per process its
//! steps in the order they ran (the app's own functions under the
//! handler, with the largest named first), the outbound calls it made
//! meanwhile, its memory and garbage collection, the call path (who
//! called whom, framework frames folded), and last the busiest functions
//! and the flame graph for those who read them
//! ([`earwig_core::profile::callpath`]).
//!
//! Built for the open row only ([`CallBuilt`]) and let go with the row,
//! like the other panes; what the reader opened or folded
//! ([`CallView`]) is let go when another row opens. Frames are code
//! locations (function, module, `file:line`) and never hold an argument
//! or a value.

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};

use earwig_core::model::{CodeOrigin, HeapSnapshot, Millis, ProfileSample, ProfileSource};
use earwig_core::overview::ResourceSample;
use earwig_core::profile::callpath::{
    self, CallPath, Outbound, PathKind, PathNode, ProcessDuring, StepWhat, SummaryOf,
};
use earwig_core::profile::timeline::{CallSlice, ProcessSlice, slice_call_owning};
use earwig_core::table::{clock, human_bytes, human_duration, human_us};
use earwig_core::{Flow, ProcessOverview, RuntimeKind, pct};
use egui::{Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::profile::FlameGraph;
use crate::theme::Tone;

// ------------------------------------------------------------ the wording

/// What the pane is, over every call.
pub const WHAT: &str = "What each process of the app was doing while this call was in flight, \
     from sampling: not a trace of this request (other work at the same time shows too). Times \
     are samples × the interval between them.";
pub const SAMPLING_ON: &str = "Profiling is on: earwig samples window after window, so calls \
     made now get a profile. p (or Stop profiling) stops it.";
pub const SAMPLING_OFF: &str = "Profiling is off, so calls get no samples. Press p (or Profile \
     the next calls, or :profile on), then make the call again: earwig samples window after \
     window until you press p again.";
/// The start of what the pane (and `p`) says when no process can be
/// profiled call by call; [`cannot_profile`] adds why and what would
/// make it work.
pub const NO_TIMED_PROFILER: &str = "This call cannot be profiled:";
pub const NOT_RUNNING: &str = "The program is not running: this shows what was recorded.";
/// Python, with the agent.
pub const PYTHON_CAN: &str = "Python functions from earwig's agent. Time in a C call (a socket \
     read, a C extension) counts toward the Python function that made it; the interpreter's \
     native frames are a separate view (Profile tab, native) and are not mixed in here.";
/// Python earwig did not start: no agent.
pub const PYTHON_NO_AGENT: &str = "earwig's agent is not in this process (earwig did not start \
     it), so its Python functions cannot be sampled per call; earwig cannot load the agent into \
     a running process. Restart under earwig (:restart) starts it again the same way, with the \
     agent.";
/// Python earwig started, whose agent did not connect.
pub const PYTHON_AGENT_MISSING: &str = "earwig's agent did not connect from this process, so \
     its Python functions cannot be sampled per call (the agent needs Python 3.8 or later, and a \
     Python that lets earwig load its helper).";
/// Node, its inspector open.
pub const NODE_CAN: &str = "JavaScript functions from Node's inspector (V8's sampler; the main \
     thread, not worker threads). (idle) is the event loop waiting, (program) V8's own native \
     code, (garbage collector) the GC. A function V8 optimized into its caller can show as the \
     caller. Each sample's time is V8's clock, placed on earwig's by timing when each window \
     started and stopped.";
/// Node earwig did not start, its inspector closed.
pub const NODE_NO_INSPECTOR: &str = "Node's inspector is not open in this process, so its \
     JavaScript cannot be sampled; earwig does not open it in a running process. :restart \
     inspect starts the program again under earwig with the inspector open (or start node with \
     --inspect yourself).";
/// Node earwig started, its inspector closed.
pub const NODE_STARTED_NO_INSPECTOR: &str = "Node's inspector is not open in this process, so \
     its JavaScript cannot be sampled. Start the program again with \
     `earwig run --node-inspect COMMAND`, or node with --inspect.";
#[cfg(not(target_os = "linux"))]
pub const NATIVE_CAN: &str = "Native code is sampled with macOS `sample`, which reports totals \
     for a whole window and no time for each sample, so earwig cannot cut it to one call. A \
     per-call view would need a sampler that stamps each sample; earwig has none yet.";
#[cfg(target_os = "linux")]
pub const NATIVE_CAN: &str = "Native code is not sampled on Linux: earwig's native sampler is \
     macOS's `sample`. Python (earwig's agent) and Node (its inspector) are profiled.";
#[cfg(not(target_os = "linux"))]
pub const OTHER_CAN: &str = "earwig has no profiler for this runtime that can be cut to one \
     call; `sample` sees its native frames for a whole window (Profile tab).";
#[cfg(target_os = "linux")]
pub const OTHER_CAN: &str = "earwig has no profiler for this runtime on Linux (native \
     sampling is macOS's `sample`).";
pub const NOT_SAMPLED_OFF: &str = "Not sampled during this call: profiling was off.";
pub const NOT_SAMPLED_GAP: &str = "No sampling window covered this call (it came before \
     profiling was on, or between two windows).";
pub const SHED: &str = "This call's samples were let go to keep memory bounded (an older window \
     of a busy session, or one unused for a day); the Profile tab keeps the window's totals.";

/// "How to read this", at the top of the pane: `{every}` is the time
/// between samples.
pub const GUIDE: [&str; 3] = [
    "How to read this: earwig looked at each process every {every} while the call ran (each \
     look is a sample), so times are samples × {every}, and anything shorter can be missed.",
    "Steps: your own functions in the order they ran, the largest named first. Call path: who \
     called whom; total = the function with what it called, self = its own code only; framework \
     frames are folded (f shows them).",
    "Outbound: what the process sent out while the call ran. Memory, CPU and garbage collection \
     are the whole process's, shared with any other call in flight.",
];
/// What busy and waiting mean, per runtime.
pub const PYTHON_BUSY: &str = "Busy = running Python, or inside a call Python made that earwig \
     does not know as a wait (time.sleep, a blocking database read count as busy). Waiting = in a \
     known wait: select, a lock, a queue, accept. Neither is measured CPU time.";
pub const NODE_BUSY: &str = "Busy = JavaScript or V8 running on the main thread (a synchronous \
     file or crypto call counts as busy). Waiting = (idle): the event loop had nothing to run.";
/// Above the outbound list: how it is matched to the call.
pub const OUTBOUND_HOW: &str = "Made by this process while the call ran, matched by time: \
     earwig cannot tell which incoming call caused an outbound one, so another call handled at \
     the same time can mix in.";
/// Above the steps.
pub const STEPS_HOW: &str = "Your own functions under the handler, in the order they ran. \
     A step's time is the stretch of the call it covered (from the samples: one shorter than the \
     interval can be missed); the call path below counts samples, so its times can read a little \
     lower.";
/// Above the named calls.
pub const LABELLED_HOW: &str = "calls named by the locals in profile_step_labels, read when each \
     began; from its first to its last sample";

fn samples_said(n: u32) -> String {
    format!("{n} sample{}", if n == 1 { "" } else { "s" })
}

/// Node's profiler cannot tell calls of one function apart.
pub const NODE_SAME_CALL: &str = "Node's profiler cannot tell two calls of the same function \
     apart when one follows the other directly: they read as one step.";

/// How many blocks the pane shows at most.
pub const MAX_BLOCKS: usize = 12;
/// Steps and outbound calls listed per block (the rest are counted).
const LIST: usize = 30;
/// Functions listed per block.
const TOP: usize = 10;

// ------------------------------------------------------------- the model

/// A process of the app, as the session knows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AppProcess {
    pub pid: u32,
    pub name: String,
    pub runtime: RuntimeKind,
    /// earwig's Python agent is connected in it.
    pub agent: bool,
    /// Started another process of the list (`uv`, `npm`, a shell).
    pub launcher: bool,
    /// Node with its inspector open: `--inspect` on its command line, or
    /// the program started with `earwig run --node-inspect`.
    pub inspector: bool,
}

/// One process as [`app_processes`] gathers it: name, executable,
/// parent, command line.
type Seen = (String, Option<String>, u32, String);

/// The session's processes: the program, its children (from the latest
/// overview), and those earwig's agent reports. `node_inspect`: the
/// program was started with every node's inspector open
/// (`earwig run --node-inspect`).
pub fn app_processes(
    main: (u32, &str),
    overview: Option<&ProcessOverview>,
    agent_pids: &[u32],
    node_inspect: bool,
) -> Vec<AppProcess> {
    let mut by_pid: BTreeMap<u32, Seen> = BTreeMap::new();
    if main.0 != 0 {
        by_pid.insert(main.0, (main.1.to_string(), None, 0, String::new()));
    }
    if let Some(o) = overview {
        let p = &o.process;
        by_pid.insert(
            p.pid,
            (
                p.name.clone(),
                p.executable.clone(),
                p.parent.as_ref().map_or(0, |b| b.pid),
                p.argv.join(" "),
            ),
        );
        for c in &p.children {
            by_pid.insert(
                c.pid,
                (
                    c.name.clone(),
                    c.executable.clone(),
                    c.ppid,
                    c.command.clone(),
                ),
            );
        }
    }
    for pid in agent_pids {
        by_pid
            .entry(*pid)
            .or_insert_with(|| ("python".to_string(), None, 0, String::new()));
    }
    let parents: Vec<u32> = by_pid.values().map(|v| v.2).collect();
    by_pid
        .into_iter()
        .map(|(pid, (name, exe, _, command))| {
            let agent = agent_pids.contains(&pid);
            let runtime = if agent {
                RuntimeKind::Python
            } else {
                earwig_core::overview::runtime_from_exe(exe.as_deref().unwrap_or(&name))
            };
            AppProcess {
                launcher: parents.contains(&pid) && !agent,
                inspector: runtime == RuntimeKind::Node
                    && (node_inspect || earwig_core::profile::node::has_inspect_flag(&command)),
                pid,
                name,
                runtime,
                agent,
            }
        })
        .collect()
}

/// What the pane needs besides the row.
pub struct CallContext<'a> {
    pub profiles: &'a [ProfileSample],
    pub heap: &'a [HeapSnapshot],
    pub processes: Vec<AppProcess>,
    /// Sampling is running now.
    pub sampling: bool,
    /// The program runs (else: a recording, or it ended).
    pub live: bool,
    /// A process has a profiler that times its samples (the agent, or
    /// a node with its inspector open).
    pub timed: bool,
    /// earwig started the program (else it attached to it).
    pub launched: bool,
    pub now_ms: Millis,
    /// The process's resource readings between two times (the session's
    /// log: about one a second, an hour kept).
    pub resources: Option<&'a dyn Readings>,
    /// The outbound flows the app's processes made while the open call
    /// ran ([`callpath::outbound_during`]).
    pub outbound: Vec<Outbound>,
    /// Installed packages counted as the app's code
    /// (`profile_own_packages`).
    pub own_packages: &'a [String],
    /// When one of the app's processes made this call (to itself or
    /// another watched process): the incoming call it was running then
    /// ([`callpath::called_from`]): its row id, how it reads, and how far
    /// into it this one began (ms).
    pub called_from: Option<(u64, String, u64)>,
}

/// Where the pane reads a process's resource readings (the session; a
/// list in tests).
pub trait Readings {
    /// The readings taken between two times, every process read.
    fn between(&self, from_ms: Millis, to_ms: Millis) -> Vec<ResourceSample>;
}

impl Readings for [ResourceSample] {
    fn between(&self, from_ms: Millis, to_ms: Millis) -> Vec<ResourceSample> {
        self.iter()
            .filter(|r| r.ts_ms >= from_ms && r.ts_ms <= to_ms)
            .cloned()
            .collect()
    }
}

/// What the reader opened, folded or hid in the pane: kept while the row
/// is open (the pane itself is rebuilt as data comes), let go when
/// another row opens ([`CallView::for_row`]).
#[derive(Clone, Debug, Default)]
pub struct CallView {
    /// Every line of the call path open (`e`).
    pub all_open: bool,
    /// Framework frames shown rather than folded (`f`).
    pub frameworks: bool,
    /// Lines turned the other way from their default, by process and key.
    flipped: HashSet<(u32, u64)>,
    /// "How to read this" hidden (remembered in `window.json`).
    pub guide_hidden: bool,
    /// The reader hid or showed it since the window last asked.
    pub guide_clicked: bool,
    row: u64,
}

/// The most lines one row's view remembers turned.
const MAX_FLIPPED: usize = 10_000;

impl CallView {
    /// Start over for another row (what was opened belongs to the last).
    pub fn for_row(&mut self, id: u64) {
        if self.row != id {
            self.row = id;
            self.flipped = HashSet::new();
            self.all_open = false;
        }
    }

    fn flip(&mut self, pid: u32, key: u64) {
        if !self.flipped.remove(&(pid, key)) && self.flipped.len() < MAX_FLIPPED {
            self.flipped.insert((pid, key));
        }
    }

    /// Lines remembered turned (tests of the bound).
    pub fn flipped_len(&self) -> usize {
        self.flipped.len()
    }
}

/// Why no call of this program can be profiled, and what would make it
/// work, for the runtimes it has (the pane's line, and what `p` says).
pub fn cannot_profile(processes: &[AppProcess], launched: bool) -> String {
    let python = processes.iter().any(|p| p.runtime == RuntimeKind::Python);
    let node = processes
        .iter()
        .any(|p| p.runtime == RuntimeKind::Node && !p.inspector);
    let mut out = NO_TIMED_PROFILER.to_string();
    if !launched {
        out.push_str(
            " earwig did not start this program (it attached to it), and earwig cannot add a \
             profiler to a running process.",
        );
        if python {
            out.push_str(
                " Its Python needs earwig's agent, which loads when earwig starts the program: \
                 Restart under earwig (or :restart) stops it and starts it again the same way, \
                 with the agent.",
            );
        }
        if node {
            out.push_str(
                " Its Node needs the inspector open: :restart inspect starts it again under \
                 earwig with it (or start node with --inspect yourself).",
            );
        }
    } else {
        out.push_str(" no process of this program has a profiler that times its samples.");
        if python {
            out.push(' ');
            out.push_str(PYTHON_AGENT_MISSING);
        }
        if node {
            out.push_str(
                " Its Node runs without the inspector: start the program again with \
                 `earwig run --node-inspect COMMAND`, or node with --inspect.",
            );
        }
    }
    if python || node {
        out.push_str(" Then press p and make the call again.");
    } else {
        out.push_str(
            " Call by call, earwig profiles Python (its agent, in programs earwig starts) and \
             Node (its inspector); this program is neither.",
        );
    }
    out
}

/// What a click in the pane asks the session to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallAsk {
    /// Profile the next calls (true) or stop (false).
    ProfileCalls(bool),
    /// Open the restart dialog (`:restart`), with Node's inspector
    /// ticked when `inspect` (`:restart inspect`).
    Restart { inspect: bool },
    /// Open an outbound flow's own details (its row), from the call's
    /// list: `index` in [`CallBuilt::outbound_ids`].
    Open { id: u64, index: usize },
    /// Back to the call an outbound call was opened from (`gb`).
    Back,
    /// Count this installed package as the app's code (adds it to
    /// `profile_own_packages`).
    Mine(String),
    /// Open the app's incoming call that made this one (its Profile pane).
    Caller(u64),
}

/// One process's block.
pub struct Block {
    pub pid: u32,
    /// `python3.13 (pid 4242) · Python`.
    pub title: String,
    /// What earwig can and cannot see for this runtime.
    pub can: String,
    /// Facts (samples, coverage) and warnings.
    pub lines: Vec<String>,
    /// This process served the call (its socket).
    pub served: bool,
    pub slice: Option<ProcessSlice>,
    /// Outbound flows this process made while the call ran.
    pub outbound: Vec<Outbound>,
    /// Its memory and CPU around the call, when earwig read them.
    pub memory: Option<ProcessDuring>,
    /// Per thread of the call path, framework frames folded.
    folded: Vec<Vec<PathNode>>,
    flame: FlameGraph,
    show_flame: bool,
}

/// The pane for one row.
pub struct CallBuilt {
    pub id: u64,
    key: u64,
    built_ms: Millis,
    /// The call: `GET /work · 12:00:01.234 · 203ms`.
    pub call: String,
    pub start_ms: Millis,
    pub span_us: u64,
    /// One sentence of what the call did ([`callpath::summary`]).
    pub summary: String,
    /// The app's incoming call that made this one, when it was made by
    /// the app ([`CallContext::called_from`]), in words; and its row.
    pub called_from: Option<(u64, String)>,
    /// The time between samples of the process that served the call (or
    /// the first with samples), for the guide's words.
    pub every_us: u64,
    pub state: String,
    pub notes: Vec<String>,
    pub blocks: Vec<Block>,
    /// Profiles whose timelines this read (to mark them used).
    pub read: Vec<u64>,
}

fn fingerprint(f: &Flow, cx: &CallContext) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    super::build::stamp(f).hash(&mut h);
    cx.sampling.hash(&mut h);
    cx.live.hash(&mut h);
    cx.timed.hash(&mut h);
    cx.processes.hash(&mut h);
    for p in cx.profiles {
        (p.id, p.ts_ms, p.timelines.len(), p.timelines_shed).hash(&mut h);
    }
    cx.heap.len().hash(&mut h);
    for o in &cx.outbound {
        (o.id, o.us).hash(&mut h);
    }
    cx.own_packages.hash(&mut h);
    h.finish()
}

/// The call's interval: its first byte to its last (now while open).
fn interval(f: &Flow, now_ms: Millis) -> (Millis, Millis, bool) {
    match f.end_ms {
        Some(e) => (f.ts_ms, e.max(f.ts_ms), true),
        None => (f.ts_ms, now_ms.max(f.ts_ms), false),
    }
}

fn runtime_label(r: RuntimeKind) -> &'static str {
    match r {
        RuntimeKind::Unknown => "native",
        r => r.label(),
    }
}

/// The heap figure before and after the call, when snapshots bracket it.
fn heap_line(heap: &[HeapSnapshot], pid: u32, start: Millis, end: Millis) -> Option<String> {
    const NEAR: Millis = 5 * 60 * 1000;
    let figure = |h: &HeapSnapshot| -> Option<(u64, &'static str)> {
        match &h.python {
            Some(py) => Some((py.traced_bytes, "Python objects traced by tracemalloc")),
            None => h.physical_footprint.map(|b| (b, "the process's footprint")),
        }
    };
    let before = heap
        .iter()
        .rev()
        .find(|h| h.pid == pid && h.ts_ms <= start && start - h.ts_ms <= NEAR)?;
    let after = heap
        .iter()
        .find(|h| h.pid == pid && h.ts_ms >= end && h.ts_ms - end <= NEAR)?;
    let (a, what) = figure(before)?;
    let (b, _) = figure(after)?;
    Some(format!(
        "Heap: {} at {} (before the call) → {} at {} (after); {what}",
        human_bytes(a),
        clock(before.ts_ms),
        human_bytes(b),
        clock(after.ts_ms)
    ))
}

impl CallBuilt {
    pub fn new(f: &Flow, cx: &CallContext) -> CallBuilt {
        let (start, end, done) = interval(f, cx.now_ms);
        let slice = slice_call_owning(cx.profiles, start, end, cx.own_packages);
        let req = f.http.as_ref().filter(|m| m.is_request);
        let what = match req {
            Some(m) => format!(
                "{} {}",
                m.method.as_deref().unwrap_or("?"),
                m.path.as_deref().unwrap_or("")
            ),
            None => format!("{} {}", f.kind.as_str(), f.remote),
        };
        let call = format!(
            "{what} · {} · {}",
            clock(start),
            if done {
                human_duration(end - start)
            } else {
                format!("{} so far", human_duration(end - start))
            }
        );
        let state = if !cx.live {
            NOT_RUNNING.to_string()
        } else if cx.sampling {
            SAMPLING_ON.to_string()
        } else if cx.timed {
            SAMPLING_OFF.to_string()
        } else {
            cannot_profile(&cx.processes, cx.launched)
        };
        let read: Vec<u64> = cx
            .profiles
            .iter()
            .filter(|p| !p.timelines.is_empty())
            .filter(|p| {
                let s = p.ts_ms;
                let e = s + p.duration_ms.max(1);
                s < end.max(start + 1) && e > start
            })
            .map(|p| p.id)
            .collect();
        let blocks = blocks(f, cx, &slice, start, end);
        let mut notes = Vec::new();
        let shown: Vec<u32> = blocks.iter().map(|b| b.pid).collect();
        let launchers: Vec<String> = cx
            .processes
            .iter()
            .filter(|p| p.launcher && !shown.contains(&p.pid))
            .map(|p| format!("{} (pid {})", p.name, p.pid))
            .collect();
        if !launchers.is_empty() {
            notes.push(format!(
                "Not shown: {}, which started the processes above.",
                launchers.join(", ")
            ));
        }
        let more = cx
            .processes
            .len()
            .saturating_sub(MAX_BLOCKS + launchers.len());
        if more > 0 && blocks.len() == MAX_BLOCKS {
            notes.push(format!("{more} more processes are not shown."));
        }
        // The sentence: from the process that served the call, else the
        // first with samples.
        let lead = blocks
            .iter()
            .find(|b| b.served && b.slice.is_some())
            .or_else(|| blocks.iter().find(|b| b.slice.is_some()))
            .or_else(|| blocks.iter().find(|b| b.served));
        let every_us = lead
            .and_then(|b| b.slice.as_ref())
            .map_or(5000, |s| s.interval_us);
        let summary = callpath::summary(&SummaryOf {
            span_us: slice.span_us(),
            path: lead.and_then(|b| b.slice.as_ref()).map(|s| &s.path),
            interval_us: every_us,
            outbound: lead.map_or(&[][..], |b| &b.outbound),
            memory: lead.and_then(|b| b.memory.as_ref()),
        });
        CallBuilt {
            id: f.id,
            key: fingerprint(f, cx),
            built_ms: cx.now_ms,
            call,
            start_ms: start,
            span_us: slice.span_us(),
            summary,
            called_from: cx.called_from.as_ref().map(|(id, label, at)| {
                (
                    *id,
                    format!(
                        "Made by this app while {label} ran ({at}ms into it; matched by time \
                         and process, so another call in flight then could have made it)."
                    ),
                )
            }),
            every_us,
            state,
            notes,
            blocks,
            read,
        }
    }

    /// Is this the pane for `f` as it is now?
    pub fn fresh(&self, f: &Flow, cx: &CallContext) -> bool {
        // While the program runs, look again now and then (a process
        // came, a window ended).
        self.id == f.id
            && self.key == fingerprint(f, cx)
            && (!cx.live || cx.now_ms.saturating_sub(self.built_ms) < 5_000)
    }

    /// Roughly the bytes held.
    pub fn weight(&self) -> usize {
        std::mem::size_of::<CallBuilt>()
            + self.call.len()
            + self.state.len()
            + self.notes.iter().map(String::len).sum::<usize>()
            + self
                .blocks
                .iter()
                .map(|b| {
                    std::mem::size_of::<Block>()
                        + b.title.len()
                        + b.can.len()
                        + b.lines.iter().map(String::len).sum::<usize>()
                        + b.slice.as_ref().map_or(0, |s| {
                            s.functions.len()
                                * (std::mem::size_of::<earwig_core::FunctionTime>() + 96)
                                + s.call_tree.node_count()
                                    * (std::mem::size_of::<earwig_core::CallNode>() + 64)
                                + s.lane.len() * 8
                                + path_weight(&s.path)
                        })
                        + b.folded
                            .iter()
                            .flatten()
                            .map(|n| n.node_count() * (std::mem::size_of::<PathNode>() + 96))
                            .sum::<usize>()
                        + b.outbound.len() * (std::mem::size_of::<Outbound>() + 96)
                        + b.memory.as_ref().map_or(0, |m| m.during.len() * 16 + 64)
                })
                .sum::<usize>()
    }

    /// The ids of every outbound flow listed, in the order shown (the
    /// served process's first), for `go`.
    pub fn outbound_ids(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for b in &self.blocks {
            out.extend(b.outbound.iter().map(|o| o.id));
        }
        out
    }

    /// The guide's three lines, with this call's sampling interval.
    pub fn guide(&self) -> Vec<String> {
        GUIDE
            .iter()
            .map(|l| l.replace("{every}", &human_us(self.every_us)))
            .collect()
    }

    /// The pane as text (tests, and what the owner reads), with the call
    /// path as it opens by default, framework frames folded.
    pub fn text(&self) -> String {
        let mut out = format!("{}\n{}\n", self.call, self.summary);
        if let Some((_, c)) = &self.called_from {
            out.push_str(&format!("{c}\n"));
        }
        out.push_str(&format!("{}\n", self.state));
        for g in self.guide() {
            out.push_str(&format!("{g}\n"));
        }
        out.push_str(&format!("{WHAT}\n"));
        for b in &self.blocks {
            out.push_str(&format!(
                "\n{}{}\n",
                b.title,
                if b.served { "  [served this call]" } else { "" }
            ));
            out.push_str(&format!("  {}\n", b.can));
            if let Some(s) = &b.slice {
                out.push_str(&format!("  lane: {}\n", lane_text(&s.lane)));
            }
            for l in &b.lines {
                out.push_str(&format!("  {l}\n"));
            }
            if let Some(s) = &b.slice {
                steps_text(&mut out, s, &b.outbound, self.span_us);
            }
            outbound_text(&mut out, &b.outbound);
            if let Some(s) = &b.slice {
                path_text(&mut out, s, &b.folded, self.span_us);
                out.push_str("  busiest functions (own time):\n");
                for f in top_functions(s) {
                    out.push_str(&format!(
                        "    {}  ({})  self {}  total {}{}\n",
                        f.function,
                        f.module,
                        human_us(f.self_us),
                        human_us(f.total_us),
                        f.source
                            .as_deref()
                            .map(|x| format!("  {x}"))
                            .unwrap_or_default()
                    ));
                }
            }
        }
        for n in &self.notes {
            out.push_str(&format!("\n{n}\n"));
        }
        out
    }
}

fn path_weight(p: &CallPath) -> usize {
    p.node_count() * (std::mem::size_of::<PathNode>() + 96)
        + (p.flow.len() + p.steps.len()) * 160
        + p.gc.spans.len() * 16
}

/// A time, or `-` for none.
fn dash_us(us: u64) -> String {
    if us == 0 { "-".into() } else { human_us(us) }
}

/// `0–12ms`, `1.20s–2.05s`.
pub fn range(from_us: u64, to_us: u64) -> String {
    let (div, unit, dec) = if to_us >= 1_000_000 {
        (1e6, "s", 2)
    } else if to_us >= 100_000 {
        (1e3, "ms", 0)
    } else {
        (1e3, "ms", 1)
    };
    format!(
        "{:.*}–{:.*}{unit}",
        dec,
        from_us as f64 / div,
        dec,
        to_us as f64 / div
    )
}

/// The flow as one line: `0–12ms parse · 12–246ms fib · …`.
pub fn flow_line(p: &CallPath) -> String {
    let mut parts: Vec<String> = p
        .flow
        .iter()
        .take(LIST)
        .map(|s| format!("{} {}", range(s.from_us, s.to_us), s.what.label()))
        .collect();
    if p.flow.len() > LIST {
        parts.push(format!("… {} more", p.flow.len() - LIST));
    }
    parts.join(" · ")
}

/// "Largest: b 150ms (50%) · a 100ms (33%)".
pub fn largest_line(p: &CallPath, span_us: u64) -> Option<String> {
    let big = p.largest_steps(3);
    if big.is_empty() {
        return None;
    }
    Some(format!(
        "Took most: {}",
        big.iter()
            .map(|s| format!(
                "{} {} ({:.0}%)",
                s.what.label(),
                human_us(s.us),
                pct(s.us, span_us)
            ))
            .collect::<Vec<_>>()
            .join(" · ")
    ))
}

fn steps_text(out: &mut String, s: &ProcessSlice, outbound: &[Outbound], span_us: u64) {
    let p = &s.path;
    out.push_str(&format!(
        "  steps (samples every {}): {STEPS_HOW}\n",
        human_us(s.interval_us)
    ));
    if let Some(l) = largest_line(p, span_us) {
        out.push_str(&format!("    {l}\n"));
    }
    if !p.spine.is_empty() {
        out.push_str(&format!(
            "    under: {}\n",
            p.spine
                .iter()
                .map(|f| f.function.as_str())
                .collect::<Vec<_>>()
                .join(" > ")
        ));
    }
    out.push_str(&format!("    flow: {}\n", flow_line(p)));
    if !p.labelled.is_empty() {
        out.push_str(&format!("    named calls ({LABELLED_HOW}):\n"));
        for c in p.labelled.iter().take(LIST) {
            out.push_str(&format!(
                "      {} [{}]  {}  {}\n",
                c.frame.function,
                c.label,
                range(c.first_us, c.last_us + s.interval_us),
                samples_said(c.samples)
            ));
        }
    }
    for st in p.steps.iter().take(LIST) {
        let inside = callpath::outbound_in(&p.flow, &st.what, outbound);
        out.push_str(&format!(
            "    {}  {}  {:.0}%  busy {}  waiting {}{}{}\n",
            st.what.label(),
            human_us(st.us),
            pct(st.us, span_us),
            human_us(u64::from(st.busy_samples()) * s.interval_us),
            dash_us(u64::from(st.waiting) * s.interval_us),
            st.mostly
                .as_ref()
                .map(|m| format!("  mostly in {m}"))
                .unwrap_or_default(),
            if inside.is_empty() {
                String::new()
            } else {
                format!(
                    "  outbound: {}",
                    inside
                        .iter()
                        .map(|o| format!("{} {}", o.request, o.us.map_or("open".into(), human_us)))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        ));
    }
}

fn outbound_text(out: &mut String, outbound: &[Outbound]) {
    if outbound.is_empty() {
        return;
    }
    out.push_str(&format!(
        "  outbound while the call ran ({OUTBOUND_HOW}):\n"
    ));
    for o in outbound.iter().take(LIST) {
        out.push_str(&format!(
            "    +{}  {}  {}  {}{}  {}  {}{}\n",
            human_us(o.from_us),
            o.us.map_or("open".into(), human_us),
            o.request,
            o.target,
            if o.service.is_empty() {
                String::new()
            } else {
                format!(" · {}", o.service)
            },
            if o.status.is_empty() { "-" } else { &o.status },
            human_bytes(o.bytes),
            if o.to_app {
                "  [into the app: its own row]"
            } else {
                ""
            }
        ));
    }
    if outbound.len() > LIST {
        out.push_str(&format!("    … {} more\n", outbound.len() - LIST));
    }
}

/// Beside a thread's name in the call path, when the process ran more
/// than one: which is the call's own.
fn thread_note(p: &callpath::CallPath, thread: &str) -> &'static str {
    match &p.home {
        Some(h) if p.threads.len() > 1 && h == thread => " (this call's thread)",
        _ => "",
    }
}

fn path_text(out: &mut String, s: &ProcessSlice, folded: &[Vec<PathNode>], span_us: u64) {
    for (t, top) in s.path.threads.iter().zip(folded) {
        out.push_str(&format!(
            "  call path, {}{} ({} samples: busy {}, waiting {}):\n",
            t.thread,
            thread_note(&s.path, &t.thread),
            t.samples,
            human_us(t.busy() * s.interval_us),
            human_us(t.waiting * s.interval_us)
        ));
        for r in callpath::rows(top, t.samples, false, &|_| false) {
            out.push_str(&format!(
                "    {}{} {}\n",
                "  ".repeat(r.depth),
                match (r.has_children, r.open) {
                    (false, _) => "·",
                    (true, true) => "\u{23F7}",
                    (true, false) => "\u{23F5}",
                },
                row_cells(r.node, s.interval_us, span_us).join("  ")
            ));
        }
    }
}

/// A call path line's cells: name, total, share, self, waiting, where.
fn row_cells(n: &PathNode, interval_us: u64, span_us: u64) -> Vec<String> {
    vec![
        n.name(),
        human_us(n.samples * interval_us),
        format!("{:.0}%", pct(n.samples * interval_us, span_us)),
        format!("self {}", human_us(n.self_samples * interval_us)),
        if n.waiting > 0 {
            format!("waiting {}", human_us(n.waiting * interval_us))
        } else {
            String::new()
        },
        n.frame().and_then(|f| f.source.clone()).unwrap_or_default(),
    ]
    .into_iter()
    .filter(|c| !c.is_empty())
    .collect()
}

/// The lane as one character per stretch: `#` busy, `.` waiting only,
/// space not sampled.
pub fn lane_text(lane: &[earwig_core::profile::timeline::Bucket]) -> String {
    lane.iter()
        .map(|b| match (b.busy, b.waiting) {
            (0, 0) => ' ',
            (0, _) => '.',
            _ => '#',
        })
        .collect()
}

fn top_functions(s: &ProcessSlice) -> Vec<&earwig_core::FunctionTime> {
    s.functions
        .iter()
        .filter(|f| !f.waiting && f.self_samples > 0)
        .take(TOP)
        .collect()
}

fn blocks(f: &Flow, cx: &CallContext, slice: &CallSlice, start: Millis, end: Millis) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let served = |pid: u32| f.pid == Some(pid);
    let process = |pid: u32| cx.processes.iter().find(|p| p.pid == pid);
    // Processes with samples in the call: the one that served it, then
    // the busiest.
    let mut sliced: Vec<&ProcessSlice> = slice.processes.iter().collect();
    sliced.sort_by_key(|s| !served(s.pid));
    for s in sliced {
        let runtime = match s.source {
            ProfileSource::NodeInspector => RuntimeKind::Node,
            _ => RuntimeKind::Python,
        };
        let language = match runtime {
            RuntimeKind::Node => "JavaScript",
            _ => "Python",
        };
        let threads = format!(
            "{} thread{}",
            s.threads,
            if s.threads == 1 { "" } else { "s" }
        );
        let mut lines = vec![if s.busy() == 0 {
            format!(
                "{} samples in the call over {threads}, every one waiting (a socket, a lock, a \
                 sleep): this process did no {language} work during the call (one sample every \
                 {})",
                s.samples,
                human_us(s.interval_us)
            )
        } else {
            format!(
                "{} samples in the call over {threads}: busy ≈ {}, waiting ≈ {} (thread time, \
                 one sample every {})",
                s.samples,
                human_us(s.busy() * s.interval_us),
                human_us(s.waiting * s.interval_us),
                human_us(s.interval_us)
            )
        }];
        let span = slice.span_us();
        if s.covered_us < span {
            lines.push(format!(
                "Sampling covered {:.0}% of the call ({} of {}): the rest fell between windows.",
                pct(s.covered_us, span),
                human_us(s.covered_us),
                human_us(span)
            ));
        }
        if s.few() && s.busy() > 0 {
            lines.push(format!(
                "Only {} busy sample{}: too few to say where the time went.",
                s.busy(),
                if s.busy() == 1 { "" } else { "s" }
            ));
        }
        if s.cut {
            lines.push(
                "A window stopped timing its samples part way (its bound): some of this call's \
                 samples may be missing."
                    .into(),
            );
        }
        if s.clock_error_us > 0 {
            lines.push(format!(
                "Times placed on earwig's clock to within ±{} (Node's clock, matched when each \
                 window started and stopped).",
                human_us(s.clock_error_us)
            ));
        }
        lines.push(
            match runtime {
                RuntimeKind::Node => NODE_BUSY,
                _ => PYTHON_BUSY,
            }
            .into(),
        );
        if let Some(h) = heap_line(cx.heap, s.pid, start, end) {
            lines.push(h);
        }
        let memory = memory_of(cx, s.pid, start, end);
        if let Some(m) = &memory {
            lines.push(m.line(start, end));
        }
        if let Some(g) = gc_line(&s.path, s.interval_us) {
            lines.push(g);
        }
        if runtime == RuntimeKind::Node && s.path.steps.iter().any(|x| x.what.is_app()) {
            lines.push(NODE_SAME_CALL.into());
        }
        if s.path.truncated {
            lines.push(
                "The call path or its flow stopped at its bound (a very deep or very long call): \
                 the rest is in the flame graph's totals."
                    .into(),
            );
        }
        out.push(Block {
            pid: s.pid,
            title: format!("{} · {}", s.process, runtime_label(runtime)),
            can: match runtime {
                RuntimeKind::Python => PYTHON_CAN.into(),
                _ => NODE_CAN.into(),
            },
            lines,
            served: served(s.pid),
            outbound: cx
                .outbound
                .iter()
                .filter(|o| o.pid == s.pid)
                .cloned()
                .collect(),
            memory,
            folded: s
                .path
                .threads
                .iter()
                .map(|t| callpath::fold_framework(&t.top))
                .collect(),
            slice: Some(s.clone()),
            flame: FlameGraph::default(),
            show_flame: false,
        });
    }
    // Then the process that served the call, then the app's other
    // runtimes, then native code; launchers are named in a note.
    let mut rest: Vec<AppProcess> = cx
        .processes
        .iter()
        .filter(|p| !out.iter().any(|b| b.pid == p.pid))
        .filter(|p| !p.launcher || served(p.pid))
        .cloned()
        .collect();
    if let Some(pid) = f.pid
        && process(pid).is_none()
        && !out.iter().any(|b| b.pid == pid)
    {
        // The call's process is not in the list (an attached program's
        // worker): still say what can be seen of it.
        rest.push(AppProcess {
            pid,
            name: f.process.clone().unwrap_or_else(|| "process".into()),
            runtime: RuntimeKind::Unknown,
            agent: false,
            launcher: false,
            inspector: false,
        });
    }
    rest.sort_by_key(|p| {
        (
            !served(p.pid),
            !matches!(p.runtime, RuntimeKind::Python | RuntimeKind::Node),
            p.pid,
        )
    });
    for p in rest {
        if out.len() >= MAX_BLOCKS {
            break;
        }
        let windows: Vec<&earwig_core::profile::timeline::UntimedWindow> =
            slice.untimed.iter().filter(|w| w.pid == p.pid).collect();
        let mut lines = Vec::new();
        // Why a process with a timed profiler has no samples here.
        let not_sampled = || {
            if slice.shed_windows > 0 {
                SHED.to_string()
            } else if cx.sampling || cx.profiles.iter().any(|x| !x.timelines.is_empty()) {
                NOT_SAMPLED_GAP.to_string()
            } else {
                NOT_SAMPLED_OFF.to_string()
            }
        };
        // A Node window that overlapped the call but could not be placed
        // says why itself (below).
        let unplaced = windows.iter().any(|w| w.reason.is_some());
        let node_profiled = cx
            .profiles
            .iter()
            .any(|x| x.pid == p.pid && x.source == ProfileSource::NodeInspector);
        let can = match p.runtime {
            RuntimeKind::Python if p.agent => {
                lines.push(not_sampled());
                PYTHON_CAN.to_string()
            }
            RuntimeKind::Python if cx.launched => PYTHON_AGENT_MISSING.to_string(),
            RuntimeKind::Python => PYTHON_NO_AGENT.to_string(),
            RuntimeKind::Node if p.inspector || node_profiled => {
                if !unplaced {
                    lines.push(not_sampled());
                }
                NODE_CAN.to_string()
            }
            RuntimeKind::Node if cx.launched => NODE_STARTED_NO_INSPECTOR.to_string(),
            RuntimeKind::Node => NODE_NO_INSPECTOR.to_string(),
            RuntimeKind::Rust | RuntimeKind::Go | RuntimeKind::Native | RuntimeKind::Unknown => {
                NATIVE_CAN.to_string()
            }
            _ => OTHER_CAN.to_string(),
        };
        for w in windows {
            lines.push(match &w.reason {
                Some(why) => format!(
                    "The {} window from {} ({}) overlapped this call, but {why}.",
                    w.source.as_str(),
                    clock(w.ts_ms),
                    human_duration(w.duration_ms)
                ),
                None => format!(
                    "A {} window from {} ({}) overlapped this call: the Profile tab shows its \
                     totals.",
                    w.source.as_str(),
                    clock(w.ts_ms),
                    human_duration(w.duration_ms)
                ),
            });
        }
        let memory = memory_of(cx, p.pid, start, end);
        if let Some(m) = &memory {
            lines.push(m.line(start, end));
        }
        out.push(Block {
            pid: p.pid,
            title: format!("{} (pid {}) · {}", p.name, p.pid, runtime_label(p.runtime)),
            can,
            lines,
            served: served(p.pid),
            outbound: cx
                .outbound
                .iter()
                .filter(|o| o.pid == p.pid)
                .cloned()
                .collect(),
            memory,
            folded: Vec::new(),
            slice: None,
            flame: FlameGraph::default(),
            show_flame: false,
        });
    }
    out
}

/// The process's memory and CPU around the call, from the session's
/// readings.
fn memory_of(cx: &CallContext, pid: u32, start: Millis, end: Millis) -> Option<ProcessDuring> {
    let read = cx.resources?;
    ProcessDuring::of(
        &read.between(start.saturating_sub(5_000), end + 5_000),
        pid,
        start,
        end,
    )
}

/// Garbage collection during the call, in words: Python's from the
/// agent, V8's from its `(garbage collector)` samples.
fn gc_line(p: &CallPath, interval_us: u64) -> Option<String> {
    let g = &p.gc;
    if g.collections > 0 {
        Some(format!(
            "Garbage collection during this call: {} collection{}, paused {} together, {} \
             objects freed (Python's collector; any thread's allocations can start one, so it \
             is the process's, not only this call's).",
            g.collections,
            if g.collections == 1 { "" } else { "s" },
            human_us(g.pause_us),
            g.collected
        ))
    } else if g.samples > 0 {
        Some(format!(
            "About {} in V8's garbage collector during this call ({} sample{}; the process's \
             JavaScript heap, shared with any other call in flight).",
            human_us(g.samples * interval_us),
            g.samples,
            if g.samples == 1 { "" } else { "s" }
        ))
    } else {
        None
    }
}

// ------------------------------------------------------------- the drawing

/// The restart the pane offers when no call can be profiled: only for a
/// running program earwig attached to with Python or Node in it (a
/// program earwig started is not restarted from here: `:restart` refuses
/// it). With Node's inspector when a node runs without it.
pub fn restart_ask(cx: &CallContext) -> Option<CallAsk> {
    if !cx.live || cx.timed || cx.launched {
        return None;
    }
    let python = cx
        .processes
        .iter()
        .any(|p| p.runtime == RuntimeKind::Python);
    let node = cx
        .processes
        .iter()
        .any(|p| p.runtime == RuntimeKind::Node && !p.inspector);
    (python || node).then_some(CallAsk::Restart { inspect: node })
}

/// Draw the pane. Returns what a click asked for.
pub fn show(
    ui: &mut Ui,
    b: &mut CallBuilt,
    cx: &CallContext,
    view: &mut CallView,
) -> Option<CallAsk> {
    let mut ask = None;
    view.for_row(b.id);
    ui.label(RichText::new(&b.call).strong().monospace());
    ui.add(egui::Label::new(RichText::new(&b.summary).strong().color(Tone::Teal.of(ui))).wrap());
    if let Some((id, said)) = &b.called_from {
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Label::new(RichText::new(said).weak()).wrap());
            if ui
                .link("open that call")
                .on_hover_text("its Profile pane")
                .clicked()
            {
                ask = Some(CallAsk::Caller(*id));
            }
        });
    }
    if view.guide_hidden {
        if ui
            .small_button("how to read this")
            .on_hover_text("show the three lines on reading this pane (? has more)")
            .clicked()
        {
            view.guide_hidden = false;
            view.guide_clicked = true;
        }
    } else {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for g in b.guide() {
                ui.add(egui::Label::new(RichText::new(g).small()).wrap());
            }
            if ui
                .small_button("hide")
                .on_hover_text("hide these lines (remembered); \"how to read this\" shows them")
                .clicked()
            {
                view.guide_hidden = true;
                view.guide_clicked = true;
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Label::new(RichText::new(&b.state)).wrap());
        if cx.live && cx.timed {
            if cx.sampling {
                if ui
                    .button("Stop profiling")
                    .on_hover_text("p, or :profile off")
                    .clicked()
                {
                    ask = Some(CallAsk::ProfileCalls(false));
                }
            } else if ui
                .button("Profile the next calls")
                .on_hover_text("p, or :profile on: sample window after window until stopped")
                .clicked()
            {
                ask = Some(CallAsk::ProfileCalls(true));
            }
        } else if let Some(a) = restart_ask(cx) {
            let (label, hover) = match a {
                CallAsk::Restart { inspect: true } => (
                    "Restart under earwig with Node's inspector",
                    ":restart inspect: shows the plan and asks first",
                ),
                _ => (
                    "Restart under earwig",
                    ":restart: shows the plan and asks first",
                ),
            };
            if ui.button(label).on_hover_text(hover).clicked() {
                ask = Some(a);
            }
        }
    });
    ui.add(egui::Label::new(RichText::new(WHAT).weak()).wrap());
    ui.add_space(4.0);
    axis(ui, b.span_us);
    let id = ui.id();
    let span_us = b.span_us;
    let start_ms = b.start_ms;
    let mut first = 0;
    for (i, blk) in b.blocks.iter_mut().enumerate() {
        let at = first;
        first += blk.outbound.len();
        ui.push_id((id, "call-block", i), |ui| {
            if let Some(a) = block(ui, blk, span_us, view, at, start_ms) {
                ask = Some(a);
            }
        });
    }
    for n in &b.notes {
        ui.add(egui::Label::new(RichText::new(n).weak()).wrap());
    }
    ask
}

const LANE_H: f32 = 14.0;

/// The call's time axis: marks at each quarter.
fn axis(ui: &mut Ui, span_us: u64) {
    let w = ui.available_width().max(100.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 16.0), Sense::hover());
    let p = ui.painter_at(rect);
    let col = ui.visuals().weak_text_color();
    p.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, col),
    );
    for q in 0..=4u64 {
        let x = rect.left() + rect.width() * q as f32 / 4.0;
        p.line_segment(
            [
                Pos2::new(x, rect.bottom() - 4.0),
                Pos2::new(x, rect.bottom()),
            ],
            Stroke::new(1.0, col),
        );
        let label = if q == 0 {
            "0".to_string()
        } else {
            format!("+{}", human_us(span_us * q / 4))
        };
        let align = match q {
            0 => egui::Align2::LEFT_TOP,
            4 => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        p.text(
            Pos2::new(x, rect.top()),
            align,
            label,
            egui::FontId::proportional(10.0),
            col,
        );
    }
}

fn lane(ui: &mut Ui, s: &ProcessSlice, span_us: u64) {
    let w = ui.available_width().max(100.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, LANE_H), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_stroke(
        rect,
        1.0,
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        StrokeKind::Inside,
    );
    let n = s.lane.len().max(1);
    let bw = rect.width() / n as f32;
    let max_busy = s.lane.iter().map(|b| b.busy).max().unwrap_or(0).max(1);
    let busy = Tone::Teal.of(ui);
    let waiting = Tone::Muted.of(ui);
    for (i, b) in s.lane.iter().enumerate() {
        let x = rect.left() + i as f32 * bw;
        let r = Rect::from_min_size(
            Pos2::new(x, rect.top() + 1.0),
            Vec2::new(bw.max(1.0), LANE_H - 2.0),
        );
        if b.busy > 0 {
            let a = 0.35 + 0.65 * b.busy as f32 / max_busy as f32;
            p.rect_filled(r, 0.0, busy.gamma_multiply(a));
        } else if b.waiting > 0 {
            let h = Rect::from_min_size(
                Pos2::new(x, rect.bottom() - 4.0),
                Vec2::new(bw.max(1.0), 3.0),
            );
            p.rect_filled(h, 0.0, waiting);
        }
    }
    if let Some(pos) = resp.hover_pos() {
        let i = (((pos.x - rect.left()) / bw) as usize).min(n - 1);
        let b = s.lane.get(i).copied().unwrap_or_default();
        let at = |k: usize| human_us(span_us * k as u64 / n as u64);
        resp.on_hover_text_at_pointer(format!(
            "+{} to +{}: {} busy, {} waiting samples",
            at(i),
            at(i + 1),
            b.busy,
            b.waiting
        ));
    }
}

fn block(
    ui: &mut Ui,
    b: &mut Block,
    span_us: u64,
    view: &mut CallView,
    first: usize,
    start_ms: Millis,
) -> Option<CallAsk> {
    let mut ask = None;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&b.title).strong());
            if b.served {
                ui.label(RichText::new("served this call").color(Tone::Info.of(ui)));
            }
        });
        ui.add(egui::Label::new(RichText::new(&b.can).weak()).wrap());
        for l in &b.lines {
            let warn = l.starts_with("Only ")
                || l.starts_with("A window stopped")
                || l.contains("are not placed on calls");
            let weak = l.starts_with("Busy = ");
            let t = RichText::new(l);
            let t = if warn {
                t.color(Tone::Warn.of(ui))
            } else if weak {
                t.weak()
            } else {
                t
            };
            ui.add(egui::Label::new(t).wrap());
        }
        steps_view(ui, b, span_us, start_ms, &mut ask, first);
        if !b.outbound.is_empty() {
            outbound_view(ui, &b.outbound, &mut ask, first);
        }
        let Some(s) = &b.slice else {
            return;
        };
        path_view(ui, s, &b.folded, span_us, view, &mut ask);
        ui.add_space(4.0);
        ui.label(RichText::new("Busiest functions (own time)").strong());
        let top = top_functions(s);
        if !top.is_empty() {
            egui::Grid::new("call-functions")
                .num_columns(4)
                .striped(true)
                .spacing([14.0, 2.0])
                .show(ui, |ui| {
                    for h in ["Function", "Self", "Total", "Where"] {
                        ui.label(RichText::new(h).weak());
                    }
                    ui.end_row();
                    for f in top {
                        let mut name = RichText::new(&f.function).monospace();
                        if f.origin == Some(CodeOrigin::App) {
                            name = name.color(Tone::Teal.of(ui));
                        }
                        ui.label(name)
                            .on_hover_text(format!("{} ({})", f.function, f.module));
                        ui.label(format!(
                            "{} ({:.0}%)",
                            human_us(f.self_us),
                            pct(f.self_samples, s.samples)
                        ));
                        ui.label(human_us(f.total_us));
                        ui.label(RichText::new(f.source.as_deref().unwrap_or(&f.module)).weak());
                        ui.end_row();
                    }
                });
        }
        if ui
            .selectable_label(b.show_flame, "Flame graph")
            .on_hover_text("this process's samples during the call; click a box to zoom")
            .clicked()
        {
            b.show_flame = !b.show_flame;
        }
        if b.show_flame {
            let key = u64::from(s.pid) ^ (s.samples << 20);
            let flame = &mut b.flame;
            ui.allocate_ui(Vec2::new(ui.available_width(), 220.0), |ui| {
                flame.show(ui, &s.call_tree, key)
            });
        }
    });
    ui.add_space(4.0);
    ask
}

/// Folded packages a reader may count as theirs: installed packages,
/// not the language's own library or runtime.
fn could_be_mine(p: &str) -> bool {
    !matches!(p, "stdlib" | "runtime" | "node" | "your code" | "")
        && !p.starts_with('(')
        && !p.starts_with('<')
}

/// The colour of a step: the app's steps take turns of a few hues, work
/// outside the app is muted.
fn step_color(ui: &Ui, what: &StepWhat, index: usize) -> egui::Color32 {
    const HUES: [Tone; 5] = [Tone::Teal, Tone::Info, Tone::Purple, Tone::Pink, Tone::Good];
    match what {
        StepWhat::Step(..) | StepWhat::Own(_) => HUES[index % HUES.len()].of(ui),
        StepWhat::Outside(_) => Tone::Muted.of(ui).gamma_multiply(0.8),
        StepWhat::Waiting(_) => Tone::Muted.of(ui).gamma_multiply(0.45),
        StepWhat::NotSampled => egui::Color32::TRANSPARENT,
    }
}

const STRIP_H: f32 = 20.0;
const MARKS_H: f32 = 10.0;
const SPARK_H: f32 = 18.0;

fn steps_view(
    ui: &mut Ui,
    b: &Block,
    span_us: u64,
    start_ms: Millis,
    ask: &mut Option<CallAsk>,
    first: usize,
) {
    let Some(s) = &b.slice else {
        return;
    };
    let outbound = &b.outbound[..];
    let memory = b.memory.as_ref();
    let p = &s.path;
    ui.add_space(4.0);
    ui.label(RichText::new("Steps").strong());
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "{STEPS_HOW} One sample every {}.",
                human_us(s.interval_us)
            ))
            .weak(),
        )
        .wrap(),
    );
    if let Some(l) = largest_line(p, span_us) {
        ui.label(RichText::new(l).color(Tone::Teal.of(ui)));
    }
    if !p.spine.is_empty() {
        ui.label(
            RichText::new(format!(
                "under {}",
                p.spine
                    .iter()
                    .map(|f| f.function.as_str())
                    .collect::<Vec<_>>()
                    .join(" > ")
            ))
            .weak()
            .monospace(),
        );
    }
    axis(ui, span_us);
    // The app's steps by colour, in the order they first ran.
    let app: Vec<&StepWhat> = p
        .steps
        .iter()
        .filter(|x| x.what.is_app())
        .map(|x| &x.what)
        .collect();
    let index = |w: &StepWhat| app.iter().position(|x| *x == w).unwrap_or(0);
    flow_strip(ui, p, span_us, &index);
    lane(ui, s, span_us);
    marks(ui, p, outbound, span_us, ask, first);
    if let Some(m) = memory {
        spark(ui, m, start_ms, span_us);
    }
    ui.add(
        egui::Label::new(RichText::new(flow_line(p)).monospace().small())
            .wrap()
            .selectable(true),
    );
    if !p.labelled.is_empty() {
        ui.label(RichText::new(format!("Named calls ({LABELLED_HOW})")).weak());
        egui::Grid::new("call-labelled")
            .num_columns(4)
            .striped(true)
            .spacing([12.0, 2.0])
            .show(ui, |ui| {
                for c in p.labelled.iter().take(LIST) {
                    ui.label(RichText::new(&c.frame.function).monospace());
                    ui.label(RichText::new(&c.label).monospace().color(Tone::Teal.of(ui)));
                    ui.label(range(c.first_us, c.last_us + s.interval_us));
                    ui.label(RichText::new(samples_said(c.samples)).weak());
                    ui.end_row();
                }
            });
    }
    if p.steps.is_empty() {
        return;
    }
    egui::Grid::new("call-steps")
        .num_columns(8)
        .striped(true)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            for h in [
                "Step",
                "When",
                "Time",
                "Share",
                "Busy",
                "Waiting",
                "Outbound",
                "Mostly in",
            ] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for st in p.steps.iter().take(LIST) {
                let mut name = RichText::new(st.what.label()).monospace();
                if st.what.is_app() {
                    name = name.color(step_color(ui, &st.what, index(&st.what)));
                } else {
                    name = name.weak();
                }
                let r = ui.label(name);
                if let Some(src) = st.what.frame().and_then(|f| f.source.as_deref()) {
                    r.on_hover_text(src);
                }
                ui.label(range(st.first_us, st.last_us));
                ui.label(human_us(st.us));
                ui.label(format!("{:.0}%", pct(st.us, span_us)));
                ui.label(human_us(u64::from(st.busy_samples()) * s.interval_us));
                ui.label(dash_us(u64::from(st.waiting) * s.interval_us));
                let inside = callpath::outbound_in(&p.flow, &st.what, outbound);
                if inside.is_empty() {
                    ui.label("");
                } else {
                    let took: u64 = inside.iter().filter_map(|o| o.us).sum();
                    ui.label(format!("{} · {}", inside.len(), human_us(took)))
                        .on_hover_text(
                            inside
                                .iter()
                                .map(|o| format!("{} {}", o.request, o.target))
                                .collect::<Vec<_>>()
                                .join("\n"),
                        );
                }
                ui.label(RichText::new(st.mostly.as_deref().unwrap_or("")).weak());
                ui.end_row();
            }
        });
    if p.steps.len() > LIST {
        ui.label(RichText::new(format!("… {} more", p.steps.len() - LIST)).weak());
    }
}

/// The flow on the call's axis: a box per stretch, named when it fits.
fn flow_strip(ui: &mut Ui, p: &CallPath, span_us: u64, index: &dyn Fn(&StepWhat) -> usize) {
    let w = ui.available_width().max(100.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, STRIP_H), Sense::hover());
    let painter = ui.painter_at(rect);
    let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
    painter.rect_stroke(rect, 1.0, Stroke::new(1.0, line), StrokeKind::Inside);
    let x = |us: u64| rect.left() + rect.width() * (us.min(span_us) as f32 / span_us.max(1) as f32);
    let text = ui.visuals().strong_text_color();
    for seg in &p.flow {
        let r = Rect::from_min_max(
            Pos2::new(x(seg.from_us), rect.top() + 1.0),
            Pos2::new(x(seg.to_us).max(x(seg.from_us) + 1.0), rect.bottom() - 1.0),
        );
        match seg.what {
            StepWhat::NotSampled => {
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, line), StrokeKind::Inside);
            }
            StepWhat::Waiting(_) => {
                let h = Rect::from_min_max(Pos2::new(r.left(), r.bottom() - 5.0), r.max);
                painter.rect_filled(h, 0.0, step_color(ui, &seg.what, 0));
            }
            _ => {
                let fill = step_color(ui, &seg.what, index(&seg.what));
                painter.rect_filled(r, 0.0, fill.gamma_multiply(0.75));
            }
        }
        let label = seg.what.label();
        let font = egui::FontId::proportional(11.0);
        let galley = ui.painter().layout_no_wrap(label, font, text);
        if galley.size().x + 6.0 < r.width() {
            ui.painter_at(r).galley(
                Pos2::new(r.left() + 3.0, r.center().y - galley.size().y / 2.0),
                galley,
                text,
            );
        }
    }
    if let Some(pos) = resp.hover_pos() {
        let at = ((pos.x - rect.left()) / rect.width() * span_us as f32).max(0.0) as u64;
        if let Some(seg) = p
            .flow
            .iter()
            .find(|s| at >= s.from_us && at < s.to_us.max(s.from_us + 1))
        {
            resp.on_hover_text_at_pointer(format!(
                "{}: {} ({} samples{})",
                range(seg.from_us, seg.to_us),
                seg.what.label(),
                seg.samples,
                if seg.waiting > 0 {
                    format!(", {} waiting", seg.waiting)
                } else {
                    String::new()
                }
            ));
        }
    }
}

/// Outbound calls as bars and garbage collections as ticks, on the axis.
fn marks(
    ui: &mut Ui,
    p: &CallPath,
    outbound: &[Outbound],
    span_us: u64,
    ask: &mut Option<CallAsk>,
    first: usize,
) {
    if outbound.is_empty() && p.gc.spans.is_empty() {
        return;
    }
    let w = ui.available_width().max(100.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, MARKS_H), Sense::click());
    let painter = ui.painter_at(rect);
    let x = |us: u64| rect.left() + rect.width() * (us.min(span_us) as f32 / span_us.max(1) as f32);
    let mut bars: Vec<(Rect, usize)> = Vec::new();
    for (i, o) in outbound.iter().enumerate() {
        let to = o.us.map_or(span_us, |d| o.from_us + d);
        let r = Rect::from_min_max(
            Pos2::new(x(o.from_us), rect.top() + 1.0),
            Pos2::new(x(to).max(x(o.from_us) + 2.0), rect.top() + 6.0),
        );
        painter.rect_filled(r, 1.0, Tone::Purple.of(ui));
        bars.push((r.expand(2.0), i));
    }
    for (a, b) in &p.gc.spans {
        let r = Rect::from_min_max(
            Pos2::new(x(*a), rect.top() + 5.0),
            Pos2::new(x(*b).max(x(*a) + 2.0), rect.bottom()),
        );
        painter.rect_filled(r, 0.0, Tone::Warn.of(ui));
    }
    if let Some(pos) = resp.hover_pos() {
        if let Some((_, i)) = bars.iter().find(|(r, _)| r.contains(pos)) {
            let o = &outbound[*i];
            if resp.clicked() {
                *ask = Some(CallAsk::Open {
                    id: o.id,
                    index: first + i,
                });
            }
            resp.on_hover_text_at_pointer(format!(
                "+{} {} {} {} ({}): click to open it",
                human_us(o.from_us),
                o.request,
                o.target,
                o.us.map_or("open".into(), human_us),
                if o.status.is_empty() { "-" } else { &o.status }
            ));
        } else {
            resp.on_hover_text_at_pointer(
                "purple: outbound calls (click one to open it); orange: garbage collections",
            );
        }
    }
}

/// The process's memory readings on the call's axis: before at the left
/// edge, after at the right, those during at their time.
fn spark(ui: &mut Ui, m: &ProcessDuring, start_ms: Millis, span_us: u64) {
    let mut pts: Vec<(f32, u64)> = Vec::new();
    if let Some(b) = m.before {
        pts.push((0.0, b.1));
    }
    for (t, v) in &m.during {
        let us = t.saturating_sub(start_ms) * 1000;
        pts.push(((us as f32 / span_us.max(1) as f32).clamp(0.0, 1.0), *v));
    }
    if let Some(a) = m.after {
        pts.push((1.0, a.1));
    }
    if pts.len() < 2 {
        return;
    }
    let lo = pts.iter().map(|p| p.1).min().unwrap_or(0);
    let hi = pts.iter().map(|p| p.1).max().unwrap_or(0);
    let w = ui.available_width().max(100.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, SPARK_H), Sense::hover());
    let painter = ui.painter_at(rect);
    let y = |v: u64| {
        if hi == lo {
            rect.center().y
        } else {
            rect.bottom() - 2.0 - (rect.height() - 4.0) * ((v - lo) as f32 / (hi - lo) as f32)
        }
    };
    let line: Vec<Pos2> = pts
        .iter()
        .map(|(f, v)| Pos2::new(rect.left() + rect.width() * f, y(*v)))
        .collect();
    painter.add(egui::Shape::line(
        line.clone(),
        Stroke::new(1.5, Tone::Good.of(ui)),
    ));
    for p in line {
        painter.circle_filled(p, 2.0, Tone::Good.of(ui));
    }
    painter.text(
        Pos2::new(rect.right() - 2.0, rect.top()),
        egui::Align2::RIGHT_TOP,
        format!("memory {}", human_bytes(hi)),
        egui::FontId::proportional(10.0),
        ui.visuals().weak_text_color(),
    );
    resp.on_hover_text(format!(
        "the whole process's resident memory, read every {} (before the call at the left, \
         after it at the right); {} to {}",
        human_us(m.every_ms * 1000),
        human_bytes(lo),
        human_bytes(hi)
    ));
}

fn outbound_view(ui: &mut Ui, outbound: &[Outbound], ask: &mut Option<CallAsk>, first: usize) {
    ui.add_space(4.0);
    ui.label(RichText::new("Outbound while the call ran").strong());
    ui.add(egui::Label::new(RichText::new(OUTBOUND_HOW).weak()).wrap());
    egui::Grid::new("call-outbound")
        .num_columns(6)
        .striped(true)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            for h in ["At", "Took", "Request", "Target", "Status", "Bytes"] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for (i, o) in outbound.iter().enumerate().take(LIST) {
                ui.label(format!("+{}", human_us(o.from_us)));
                ui.label(o.us.map_or("open".into(), human_us));
                if ui
                    .link(RichText::new(&o.request).monospace())
                    .on_hover_text("open this call's own details (gb comes back)")
                    .clicked()
                {
                    *ask = Some(CallAsk::Open {
                        id: o.id,
                        index: first + i,
                    });
                }
                let mut target = o.target.clone();
                if !o.service.is_empty() {
                    target = format!("{target} · {}", o.service);
                }
                if o.to_app {
                    target = format!("{target} · into the app");
                }
                ui.label(RichText::new(target).monospace());
                ui.label(&o.status);
                ui.label(human_bytes(o.bytes));
                ui.end_row();
            }
        });
    if outbound.len() > LIST {
        ui.label(RichText::new(format!("… {} more", outbound.len() - LIST)).weak());
    }
}

fn path_view(
    ui: &mut Ui,
    s: &ProcessSlice,
    folded: &[Vec<PathNode>],
    span_us: u64,
    view: &mut CallView,
    ask: &mut Option<CallAsk>,
) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Call path").strong());
        if ui
            .selectable_label(view.all_open, "Expand all (e)")
            .on_hover_text(
                "open every line / back to the default (lines under a tenth of the thread folded)",
            )
            .clicked()
        {
            view.all_open = !view.all_open;
        }
        if ui
            .selectable_label(view.frameworks, "Framework frames (f)")
            .on_hover_text(
                "show the runtime's and libraries' own frames instead of one folded line",
            )
            .clicked()
        {
            view.frameworks = !view.frameworks;
        }
    });
    ui.add(
        egui::Label::new(
            RichText::new(
                "Who called whom during the call, busiest first. Total: the function with what \
                 it called; share: of the call's time; self: its own code only.",
            )
            .weak(),
        )
        .wrap(),
    );
    let mut clicked: Option<u64> = None;
    for (i, t) in s.path.threads.iter().enumerate() {
        let top: &[PathNode] = if view.frameworks {
            &t.top
        } else {
            folded.get(i).map_or(&t.top[..], Vec::as_slice)
        };
        let salt = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            t.thread.hash(&mut h);
            view.frameworks.hash(&mut h);
            h.finish()
        };
        ui.label(
            RichText::new(format!(
                "{}{} · busy {}, waiting {}",
                t.thread,
                thread_note(&s.path, &t.thread),
                human_us(t.busy() * s.interval_us),
                human_us(t.waiting * s.interval_us)
            ))
            .small()
            .strong(),
        );
        let pid = s.pid;
        let flipped = &view.flipped;
        let rows = callpath::rows(top, t.samples, view.all_open, &|k| {
            flipped.contains(&(pid, k ^ salt))
        });
        egui::Grid::new(("call-path", i))
            .num_columns(6)
            .striped(true)
            .spacing([12.0, 1.0])
            .show(ui, |ui| {
                for h in ["Function", "Total", "Share", "Self", "Waiting", "Where"] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                for r in &rows {
                    ui.horizontal(|ui| {
                        ui.add_space(r.depth as f32 * 12.0);
                        if r.has_children {
                            let arrow = if r.open { "\u{23F7}" } else { "\u{23F5}" };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(arrow).monospace())
                                        .frame(false),
                                )
                                .on_hover_text(if r.open { "fold" } else { "open" })
                                .clicked()
                            {
                                clicked = Some(r.key ^ salt);
                            }
                        } else {
                            ui.add_space(16.0);
                        }
                        let name = RichText::new(r.node.name()).monospace();
                        let name = match &r.node.kind {
                            PathKind::Folded { .. } => name.weak(),
                            PathKind::Frame(f) if f.is_app() => name.color(Tone::Teal.of(ui)),
                            PathKind::Frame(f) if f.waiting => name.color(Tone::Muted.of(ui)),
                            PathKind::Frame(_) => name,
                        };
                        let resp = ui.label(name);
                        if let Some(f) = r.node.frame() {
                            resp.on_hover_text(format!("{} ({})", f.function, f.module));
                        }
                        if let PathKind::Folded { packages, .. } = &r.node.kind {
                            for p in packages.iter().filter(|p| could_be_mine(p)) {
                                if ui
                                    .small_button(format!("mine: {p}"))
                                    .on_hover_text(format!(
                                        "count {p} as your code: its functions become steps and \
                                         lines instead of folding (adds it to \
                                         profile_own_packages in config.toml)"
                                    ))
                                    .clicked()
                                {
                                    *ask = Some(CallAsk::Mine(p.clone()));
                                }
                            }
                        }
                    });
                    let n = r.node;
                    ui.label(human_us(n.samples * s.interval_us));
                    ui.label(format!("{:.0}%", pct(n.samples * s.interval_us, span_us)));
                    ui.label(human_us(n.self_samples * s.interval_us));
                    ui.label(if n.waiting > 0 {
                        human_us(n.waiting * s.interval_us)
                    } else {
                        String::new()
                    });
                    ui.label(
                        RichText::new(n.frame().and_then(|f| f.source.as_deref()).unwrap_or(""))
                            .weak(),
                    );
                    ui.end_row();
                }
            });
    }
    if let Some(k) = clicked {
        view.flip(s.pid, k);
    }
}

impl std::fmt::Debug for CallBuilt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallBuilt")
            .field("id", &self.id)
            .field("blocks", &self.blocks.len())
            .finish()
    }
}
