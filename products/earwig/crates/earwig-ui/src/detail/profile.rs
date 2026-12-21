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
//! Built for the open row only ([`CallBuilt`]) and let go with the row,
//! like the other panes. Frames are code locations (function, module,
//! `file:line`) and never hold an argument or a value.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use earwig_core::model::{CodeOrigin, HeapSnapshot, Millis, ProfileSample, ProfileSource};
use earwig_core::profile::timeline::{CallSlice, ProcessSlice, slice_call};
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

/// How many blocks the pane shows at most.
pub const MAX_BLOCKS: usize = 12;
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallAsk {
    /// Profile the next calls (true) or stop (false).
    ProfileCalls(bool),
    /// Open the restart dialog (`:restart`), with Node's inspector
    /// ticked when `inspect` (`:restart inspect`).
    Restart { inspect: bool },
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
        let slice = slice_call(cx.profiles, start, end);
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
        CallBuilt {
            id: f.id,
            key: fingerprint(f, cx),
            built_ms: cx.now_ms,
            call,
            start_ms: start,
            span_us: slice.span_us(),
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
                        })
                })
                .sum::<usize>()
    }

    /// The pane as text (tests, and what the owner reads).
    pub fn text(&self) -> String {
        let mut out = format!("{}\n{}\n{}\n", self.call, self.state, WHAT);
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
        if let Some(h) = heap_line(cx.heap, s.pid, start, end) {
            lines.push(h);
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
        out.push(Block {
            pid: p.pid,
            title: format!("{} (pid {}) · {}", p.name, p.pid, runtime_label(p.runtime)),
            can,
            lines,
            served: served(p.pid),
            slice: None,
            flame: FlameGraph::default(),
            show_flame: false,
        });
    }
    out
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
pub fn show(ui: &mut Ui, b: &mut CallBuilt, cx: &CallContext) -> Option<CallAsk> {
    let mut ask = None;
    ui.label(RichText::new(&b.call).strong().monospace());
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
    for (i, blk) in b.blocks.iter_mut().enumerate() {
        ui.push_id((id, "call-block", i), |ui| block(ui, blk, span_us));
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

fn block(ui: &mut Ui, b: &mut Block, span_us: u64) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&b.title).strong());
            if b.served {
                ui.label(RichText::new("served this call").color(Tone::Info.of(ui)));
            }
        });
        ui.add(egui::Label::new(RichText::new(&b.can).weak()).wrap());
        if let Some(s) = &b.slice {
            lane(ui, s, span_us);
        }
        for l in &b.lines {
            let warn = l.starts_with("Only ")
                || l.starts_with("A window stopped")
                || l.contains("are not placed on calls");
            let t = RichText::new(l);
            ui.add(egui::Label::new(if warn { t.color(Tone::Warn.of(ui)) } else { t }).wrap());
        }
        let Some(s) = &b.slice else {
            return;
        };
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
}

impl std::fmt::Debug for CallBuilt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallBuilt")
            .field("id", &self.id)
            .field("blocks", &self.blocks.len())
            .finish()
    }
}
