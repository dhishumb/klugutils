//! The This call pane of a request's details: where the app's processes
//! spent the call's time, per process on the call's time axis.
//!
//! Only what earwig really sampled: a process whose profiler stamps each
//! sample with its time (earwig's Python agent, in Python programs earwig
//! started; Node's inspector, when it is open) gets the samples taken
//! while the call was in flight
//! ([`earwig_core::profile::timeline::slice_call`]). Every other process
//! of the app says in one line why it has none (what earwig can and
//! cannot see for its runtime is on hover). No number here is made up: a
//! block without samples has no numbers.
//!
//! On top, always: the call, one sentence of what it did
//! ([`CallBuilt::summary`]), the call that made it, and the profiling
//! state with its button. A call no process was sampled in ends there,
//! with its outbound calls (they need no profile). A sampled call has
//! sub-tabs ([`CallTab`], the one chosen kept for the window, `[` / `]`):
//! Summary (the slowest of the app's own functions with where their time
//! went, [`callpath::own_costs`]; the steps in the order they ran; the
//! outbound calls), Call path (who called whom, framework frames folded),
//! Busiest functions, Flame graph, and Memory & GC. Each builds and draws
//! only when shown. How to read the one shown is behind a small `?`
//! ([`tab_help`], closed at first, remembered).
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
    self, CallPath, ExactWhat, Link, Outbound, PathKind, PathNode, ProcessDuring, StepWhat,
    SummaryOf,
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
/// The state line beside the Stop profiling button (one line, drawn from
/// the session's state when the pane is drawn, so the line and the button
/// always agree).
pub const SAMPLING_ON: &str = "Profiling is on: calls made now get a profile. Press p to stop.";
/// The state line beside the Profile the next calls button.
pub const SAMPLING_OFF: &str =
    "Profiling is off. Press p (or the button), then make the call again.";
/// The start of what the pane (and `p`) says when no process can be
/// profiled call by call; [`cannot_profile`] adds why and what would
/// make it work.
pub const NO_TIMED_PROFILER: &str = "This call cannot be profiled:";
pub const NOT_RUNNING: &str = "The program is not running: this shows what was recorded.";
/// Python, with the agent.
pub const PYTHON_CAN: &str = "Python functions from earwig's agent. Time in a C call (a socket \
     read, a C extension) counts toward the Python function that made it; the interpreter's \
     native frames are a separate view (Whole program, native) and are not mixed in here.";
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
     call; `sample` sees its native frames for a whole window (Whole program tab).";
#[cfg(target_os = "linux")]
pub const OTHER_CAN: &str = "earwig has no profiler for this runtime on Linux (native \
     sampling is macOS's `sample`).";
pub const NOT_SAMPLED_OFF: &str = "Not sampled during this call: profiling was off.";
pub const NOT_SAMPLED_GAP: &str = "No sampling window covered this call (it came before \
     profiling was on, or between two windows).";
pub const SHED: &str = "This call's samples were let go to keep memory bounded (an older window \
     of a busy session, or one unused for a day); the Whole program tab keeps the window's totals.";

/// What the `?` beside the sub-tabs says, per sub-tab (closed at first,
/// remembered; the help topic "read a profile" says the same): `{every}`
/// is the time between samples.
pub fn tab_help(tab: CallTab) -> &'static [&'static str] {
    match tab {
        CallTab::Summary => &[
            "How to read this: earwig looked at each process every {every} while the call ran \
             (each look is a sample); a time is samples × {every}, and anything shorter can be \
             missed. Other work in the process at the same time shows too.",
            "Slowest in your code: your functions by the time each holds itself (its own lines \
             and the libraries it called, not your other functions, which have rows of their \
             own); \"mostly in\" names the library beneath it and the function there that took \
             most. A click shows it in Call path.",
            "Steps: your functions under the handler in the order they ran (from samples), or each \
             labelled call timed exactly (Python 3.12+). Busy = running or in a call that is not a \
             known wait; waiting = a socket, a lock, a queue. Neither is measured CPU.",
            "Outbound: \"made by this call\" when its own thread wrote the request; \"matched by \
             time\" when earwig cannot tell which call made it.",
        ],
        CallTab::Path => &[
            "Who called whom, busiest first: total = the function with what it called, share = of \
             the call's time, self = its own code. Framework frames fold into one dim line (f \
             shows them; mine on one counts that package as yours); e opens every line. Other \
             threads are other work in the process.",
        ],
        CallTab::Functions => &[
            "The functions with the most own time in this process during the call, any thread: \
             where the CPU went, whoever called it.",
        ],
        CallTab::Flame => &[
            "Each box is a function, its width its share of the samples, what it called above it. \
             Click a box to zoom; Hide waiting leaves out samples spent waiting.",
        ],
        CallTab::Memory => &[
            "The whole process's memory and CPU, read about once a second before, during and after \
             the call, and its garbage collections: shared with any other call in flight.",
        ],
    }
}
/// What busy and waiting mean, per runtime.
pub const PYTHON_BUSY: &str = "Busy = running Python, or inside a call Python made that earwig \
     does not know as a wait (time.sleep, a blocking database read count as busy). Waiting = in a \
     known wait: select, a lock, a queue, accept. Neither is measured CPU time.";
pub const NODE_BUSY: &str = "Busy = JavaScript or V8 running on the main thread (a synchronous \
     file or crypto call counts as busy). Waiting = (idle): the event loop had nothing to run.";
/// The Outbound heading's tooltip: how a call is tied to this one.
pub const OUTBOUND_HOW: &str = "What this process sent out while the call ran. \"made by this \
     call\": the call's own thread wrote the request (earwig's interposer says which thread \
     writes each one). \"matched by time\": it started while the call ran, and earwig cannot tell \
     which call made it (no thread known, or another thread's), so another call handled at the \
     same time can mix in. Calls an inner call into the app made are folded under that call: its \
     own row lists them.";
/// The Steps heading's tooltip, sampled steps.
pub const STEPS_HOW: &str = "Your own functions under the handler, in the order they ran. \
     A step's time is the stretch of the call it covered (from the samples: one shorter than the \
     interval can be missed); the call path below counts samples, so its times can read a little \
     lower.";
/// The Steps heading's tooltip, steps timed exactly.
pub const STEPS_EXACT_HOW: &str = "Each call that carries a step label (profile_step_labels; \
     with profile_step_functions, each call of those functions), timed exactly at its start and end by earwig's Python agent (sys.monitoring, Python 3.12+), \
     in order, nested ones under their parent. Busy and waiting are from the samples inside it; \
     outbound calls are those its thread made while it ran; memory is the process's change when \
     two readings (once a second) fall between it and its neighbours, else \"—\"; GC is the \
     collections that began inside it. Rows between steps are the time outside them, named by \
     what the samples saw then.";
/// The Call path heading's tooltip.
pub const PATH_HOW: &str = "Who called whom during the call, busiest first. Total: the \
     function with what it called; share: of the call's time; self: its own code only. Other \
     threads are other work in the process while the call ran.";
/// Above the named calls (steps from samples only).
pub const LABELLED_HOW: &str = "calls named by the locals in profile_step_labels, read when each \
     began; from its first to its last sample";
/// A step row seen only by samples while others were timed exactly.
pub const FIRST_SEEN: &str = "timed from samples (first time this function was seen)";
/// The Steps caption when steps are timed exactly.
pub const TIMED_EXACTLY: &str = "timed exactly";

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
/// Own functions in "Slowest in your code".
const SLOWEST: usize = 5;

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
    /// The sub-tab shown (remembered for the window in `window.json`, not
    /// per row; Summary at first).
    pub tab: CallTab,
    /// The reader chose a sub-tab since the window last asked.
    pub tab_clicked: bool,
    /// The `?` text on reading the sub-tab is open (remembered; closed at
    /// first).
    pub help_open: bool,
    /// The reader opened or closed it since the window last asked.
    pub help_clicked: bool,
    /// A function to show in the call path (module, function): clicked in
    /// Summary's "Slowest in your code"; the way to it opens.
    pub find: Option<(String, String)>,
    /// Scroll the found line into view on the next frame.
    find_scroll: bool,
    /// Other threads' call paths opened for this row (by process).
    others_open: HashSet<u32>,
    row: u64,
}

/// The sub-tabs of a call's pane ("This call"): what the call did first,
/// the views for those who read profiles after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CallTab {
    #[default]
    Summary,
    Path,
    Functions,
    Flame,
    Memory,
}

impl CallTab {
    pub const ALL: [CallTab; 5] = [
        CallTab::Summary,
        CallTab::Path,
        CallTab::Functions,
        CallTab::Flame,
        CallTab::Memory,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CallTab::Summary => "Summary",
            CallTab::Path => "Call path",
            CallTab::Functions => "Busiest functions",
            CallTab::Flame => "Flame graph",
            CallTab::Memory => "Memory & GC",
        }
    }

    /// Its name in `window.json`.
    pub fn as_str(self) -> &'static str {
        match self {
            CallTab::Summary => "summary",
            CallTab::Path => "call_path",
            CallTab::Functions => "functions",
            CallTab::Flame => "flame_graph",
            CallTab::Memory => "memory",
        }
    }

    pub fn parse(s: &str) -> Option<CallTab> {
        CallTab::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// The next sub-tab (`]`), round to the first.
    pub fn next(self) -> CallTab {
        let i = CallTab::ALL.iter().position(|t| *t == self).unwrap_or(0);
        CallTab::ALL[(i + 1) % CallTab::ALL.len()]
    }

    /// The previous sub-tab (`[`).
    pub fn prev(self) -> CallTab {
        let i = CallTab::ALL.iter().position(|t| *t == self).unwrap_or(0);
        CallTab::ALL[(i + CallTab::ALL.len() - 1) % CallTab::ALL.len()]
    }
}

/// The most lines one row's view remembers turned.
const MAX_FLIPPED: usize = 10_000;

impl CallView {
    /// Start over for another row (what was opened belongs to the last).
    pub fn for_row(&mut self, id: u64) {
        if self.row != id {
            self.row = id;
            self.flipped = HashSet::new();
            self.others_open = HashSet::new();
            self.all_open = false;
            self.find = None;
        }
    }

    /// Show a sub-tab, as a click on it does (remembered).
    pub fn set_tab(&mut self, tab: CallTab) {
        if self.tab != tab {
            self.tab = tab;
            self.tab_clicked = true;
        }
    }

    /// Open or close the `?` text (remembered).
    pub fn toggle_help(&mut self) {
        self.help_open = !self.help_open;
        self.help_clicked = true;
    }

    /// Show `function` of `module` in the call path (Summary's click).
    pub fn jump_to(&mut self, module: &str, function: &str) {
        self.find = Some((module.to_string(), function.to_string()));
        self.find_scroll = true;
        self.set_tab(CallTab::Path);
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
    /// The process's memory, heap and garbage collection around the call
    /// (the Memory & GC sub-tab).
    pub memory_lines: Vec<String>,
    /// "Slowest in your code": the app's functions on the call's thread by
    /// the time each holds itself ([`callpath::own_costs`]).
    pub costs: Vec<callpath::OwnCost>,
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
    /// The Steps when steps were timed exactly ([`step_rows`]); empty:
    /// the steps from samples.
    pub step_rows: Vec<StepRow>,
    /// The Steps' caption: `timed exactly`, or `from samples every 5ms`
    /// and why not exactly.
    pub steps_caption: String,
    /// A hint, when a step function ran more than once and no step label
    /// names its calls.
    pub hint: Option<String>,
}

/// One row of the Steps when steps were timed exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRow {
    pub depth: u8,
    /// `agentExecutor_react0001`, or `before the first step`.
    pub name: String,
    /// The function it ran, dim beside the name.
    pub function: Option<String>,
    pub source: Option<String>,
    /// Time outside the steps (no step of its own).
    pub gap: bool,
    /// Seen by samples only ([`FIRST_SEEN`]).
    pub sampled: bool,
    pub from_us: u64,
    pub to_us: u64,
    /// Began before the call's first byte.
    pub early: bool,
    /// `busy 150ms · waiting 10ms`, or `no samples`.
    pub busy: String,
    /// Outbound calls inside it made by this call: their ids, and how
    /// they read (`S3 GetObject 2ms`).
    pub outbound: Vec<(u64, String)>,
    pub outbound_us: u64,
    /// `+1.2 MB`, or a dash when no two readings bracket it.
    pub memory: String,
    /// `2 · 1.3ms`, or empty.
    pub gc: String,
    /// `ok`, `raised ValueError`; empty for a gap.
    pub status: String,
    /// For a gap: what ran then (`fetch_definition 17ms`).
    pub ran: String,
}

impl StepRow {
    pub fn us(&self) -> u64 {
        self.to_us.saturating_sub(self.from_us)
    }
}

/// No figure (memory with no two readings around a step).
pub const NO_FIGURE: &str = "\u{2014}";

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
        "Heap: {} at {} (before the call), then {} at {} (after); {what}",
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
        let state = state_line(cx);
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

    /// The `?` text of the Summary sub-tab, with this call's sampling
    /// interval.
    pub fn guide(&self) -> Vec<String> {
        self.help(CallTab::Summary)
    }

    /// The `?` text of a sub-tab, with this call's sampling interval.
    pub fn help(&self, tab: CallTab) -> Vec<String> {
        tab_help(tab)
            .iter()
            .map(|l| l.replace("{every}", &human_us(self.every_us)))
            .collect()
    }

    /// Some process of the call was sampled while it ran: the sub-tabs
    /// have something to show. Else the pane is one line why and the
    /// outbound calls.
    pub fn profiled(&self) -> bool {
        self.blocks.iter().any(|b| b.slice.is_some())
    }

    /// The pane as text (tests, and what the owner reads), with the call
    /// path as it opens by default, framework frames folded.
    pub fn text(&self) -> String {
        let mut out = format!("{}\n{}\n", self.call, self.summary);
        if let Some((_, c)) = &self.called_from {
            out.push_str(&format!("{c}\n"));
        }
        out.push_str(&format!("{}\n", self.state));
        for b in &self.blocks {
            out.push_str(&format!(
                "\n{}{}\n",
                b.title,
                if b.served { "  [served this call]" } else { "" }
            ));
            if b.slice.is_none() {
                // Why there are no samples: the block's whole story.
                out.push_str(&format!("  {}\n", b.can));
            }
            if let Some(s) = &b.slice {
                out.push_str(&format!("  lane: {}\n", lane_text(&s.lane)));
            }
            for l in &b.lines {
                out.push_str(&format!("  {l}\n"));
            }
            for l in &b.memory_lines {
                out.push_str(&format!("  {l}\n"));
            }
            if let Some(s) = &b.slice
                && !b.costs.is_empty()
            {
                out.push_str("  Slowest in your code:\n");
                for c in &b.costs {
                    out.push_str(&format!(
                        "    {}\n",
                        cost_text(c, s.interval_us, self.span_us)
                    ));
                }
            }
            if let Some(s) = &b.slice {
                steps_text(&mut out, b, s, self.span_us);
            }
            outbound_text(&mut out, &b.outbound);
            if let Some(s) = &b.slice {
                path_text(&mut out, s, &b.folded, self.span_us);
                out.push_str("  Busiest functions (own time; collapsed in the pane):\n");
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
                "{} {} ({})",
                s.what.label(),
                human_us(s.us),
                callpath::share_text(s.us, span_us)
            ))
            .collect::<Vec<_>>()
            .join(" · ")
    ))
}

/// The line beside the profiling button: what the session is doing now
/// (drawn from the same state as the button, so they agree).
pub fn state_line(cx: &CallContext) -> String {
    if !cx.live {
        NOT_RUNNING.to_string()
    } else if cx.sampling {
        SAMPLING_ON.to_string()
    } else if cx.timed {
        SAMPLING_OFF.to_string()
    } else {
        cannot_profile(&cx.processes, cx.launched)
    }
}

/// How long an outbound call took: flows are timed to the millisecond,
/// so one that ended in the millisecond it began took under one.
pub fn took_text(us: Option<u64>) -> String {
    match us {
        None => "open".into(),
        Some(0) => "<1ms".into(),
        Some(u) => human_us(u),
    }
}

/// How an outbound call is tied to the call, in words.
pub fn link_words(o: &Outbound) -> &'static str {
    match o.link {
        Link::Made => "made by this call",
        Link::Inner(_) => "made by the inner call",
        Link::OtherThread => "matched by time (another thread)",
        Link::Time => "matched by time",
    }
}

/// An outbound call counts toward a step: written by the call's thread,
/// or with no thread known (matched by time).
fn counts_in_step(o: &Outbound) -> bool {
    matches!(o.link, Link::Made | Link::Time)
}

/// An outbound call made inside the step `from_us..to_us`. Flows are
/// timed to the millisecond and a step to the microsecond, so a call that
/// began in the step's last millisecond is the step's only when it also
/// ended within it (a step waits for what it calls; the next step's call,
/// begun just after, runs past it).
fn in_step(o: &Outbound, from_us: u64, to_us: u64) -> bool {
    const MS: u64 = 1000;
    // The flow's start is the millisecond it began in.
    if o.from_us < from_us - from_us % MS {
        return false;
    }
    match o.us {
        Some(us) => o.from_us <= to_us && o.from_us + us <= to_us + MS,
        None => o.from_us + MS <= to_us,
    }
}

/// "Took most: agentExecutor_react0001 180ms (60%) · …" over steps timed
/// exactly.
pub fn largest_exact_line(rows: &[StepRow], span_us: u64) -> Option<String> {
    let mut big: Vec<&StepRow> = rows.iter().filter(|r| !r.gap && r.depth == 0).collect();
    big.sort_by_key(|r| std::cmp::Reverse(r.us()));
    big.truncate(3);
    (!big.is_empty()).then(|| {
        format!(
            "Took most: {}",
            big.iter()
                .map(|r| format!(
                    "{} {} ({})",
                    r.name,
                    human_us(r.us()),
                    callpath::share_text(r.us(), span_us)
                ))
                .collect::<Vec<_>>()
                .join(" · ")
        )
    })
}

/// The Steps rows of a call whose steps were timed exactly: per step its
/// times, busy and waiting from the samples inside it, the outbound calls
/// its thread made then, the process's memory change when two readings
/// bracket it (and no other step), its garbage collections and how it
/// ended; the time outside the steps with what ran then.
pub fn step_rows(
    p: &CallPath,
    interval_us: u64,
    outbound: &[Outbound],
    memory: Option<&ProcessDuring>,
    start_ms: Millis,
) -> Vec<StepRow> {
    // Every reading near the call, in time order.
    let mut readings: Vec<(Millis, u64)> = Vec::new();
    if let Some(m) = memory {
        readings.extend(m.before);
        readings.extend(m.during.iter().copied());
        readings.extend(m.after);
    }
    readings.sort_unstable();
    // The top-level steps' bounds (absolute ms), for the readings that
    // fall between a step and its neighbours.
    let steps: Vec<(u64, u64)> = p
        .exact
        .iter()
        .filter(|r| r.is_step() && r.depth == 0)
        .map(|r| (r.from_us, r.to_us))
        .collect();
    let at_ms = |us: u64| start_ms + us / 1000;
    let memory_of = |from_us: u64, to_us: u64| -> String {
        let i = steps.iter().position(|s| *s == (from_us, to_us));
        let Some(i) = i else {
            return NO_FIGURE.into();
        };
        let lo = if i == 0 {
            start_ms.saturating_sub(3_000)
        } else {
            at_ms(steps[i - 1].1)
        };
        let hi = steps.get(i + 1).map_or(
            at_ms(p.exact.last().map_or(to_us, |r| r.to_us)) + 3_000,
            |n| at_ms(n.0),
        );
        let before = readings
            .iter()
            .rev()
            .find(|r| r.0 <= at_ms(from_us) && r.0 >= lo);
        let after = readings.iter().find(|r| r.0 >= at_ms(to_us) && r.0 <= hi);
        match (before, after) {
            (Some(b), Some(a)) => callpath::signed_bytes(a.1 as i64 - b.1 as i64),
            _ => NO_FIGURE.into(),
        }
    };
    // Samples × the interval, scaled down to the step's own time when a
    // step shorter than a few intervals caught more than it lasted.
    let busy = |samples: u32, waiting: u32, us: u64| {
        if samples == 0 {
            return "no samples".to_string();
        }
        let (b, w) = (
            u64::from(samples - waiting) * interval_us,
            u64::from(waiting) * interval_us,
        );
        let (b, w) = if b + w > us {
            (b * us / (b + w), w * us / (b + w))
        } else {
            (b, w)
        };
        format!("busy {} · waiting {}", human_us(b), dash_us(w))
    };
    p.exact
        .iter()
        .map(|r| {
            let gap = !r.is_step();
            let inside: Vec<&Outbound> = if gap {
                Vec::new()
            } else {
                outbound
                    .iter()
                    .filter(|o| counts_in_step(o) && in_step(o, r.from_us, r.to_us))
                    .collect()
            };
            let (status, sampled, source) = match &r.what {
                ExactWhat::Call(c) => (
                    c.raised
                        .as_ref()
                        .map_or_else(|| "ok".to_string(), |e| format!("raised {e}")),
                    false,
                    Some(c.source.clone()).filter(|x| !x.is_empty()),
                ),
                ExactWhat::Sampled(l) => (String::new(), true, l.frame.source.clone()),
                ExactWhat::Gap(..) => (String::new(), false, None),
            };
            let ran = match &r.what {
                // Shorter than the time between samples: what a sample
                // near it saw is not what ran in it.
                ExactWhat::Gap(..) if r.us() < interval_us => String::new(),
                ExactWhat::Gap(_, ran) => ran
                    .iter()
                    .map(|(n, us)| format!("{n} {}", human_us(*us)))
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            StepRow {
                depth: r.depth,
                name: r.name(),
                function: r.function().map(str::to_string),
                source,
                gap,
                sampled,
                from_us: r.from_us,
                to_us: r.to_us,
                early: r.early,
                busy: busy(r.samples, r.waiting, r.us()),
                outbound_us: inside.iter().filter_map(|o| o.us).sum(),
                outbound: inside
                    .iter()
                    .map(|o| {
                        let what = if o.service.is_empty() {
                            o.request.clone()
                        } else {
                            o.service.clone()
                        };
                        (o.id, format!("{what} {}", took_text(o.us)))
                    })
                    .collect(),
                memory: if gap || r.depth > 0 {
                    String::new()
                } else {
                    memory_of(r.from_us, r.to_us)
                },
                gc: if r.gc_collections == 0 {
                    String::new()
                } else {
                    format!("{} · {}", r.gc_collections, human_us(r.gc_pause_us))
                },
                status,
                ran,
            }
        })
        .collect()
}

/// The Steps' caption and, when a step function ran more than once with
/// nothing naming its calls, a hint.
fn steps_caption(p: &CallPath, interval_us: u64, python: bool) -> (String, Option<String>) {
    let every = format!("from samples every {}", human_us(interval_us));
    // A function the call ran again and again that nothing named: what
    // would make each run a step.
    let again = || {
        let f = p.steps.iter().find_map(|s| match &s.what {
            StepWhat::Step(f, n) if *n >= 2 => Some(f.function.clone()),
            _ => None,
        })?;
        let n = p
            .steps
            .iter()
            .filter(|s| matches!(&s.what, StepWhat::Step(g, _) if g.function == f))
            .count();
        python.then(|| {
            format!(
                "{f} ran {n} times in this call: an argument named {} with a different value \
                 each time makes each run a step (profile_step_labels names others)",
                earwig_core::profile::python::AUTO_STEP_LABELS.join(", ")
            )
        })
    };
    match &p.exact_state {
        Some(e) if e.on && !p.exact.is_empty() => {
            let mut c = format!("{TIMED_EXACTLY} · busy and waiting {every}");
            if e.lost > 0 {
                c.push_str(&format!(
                    " · {} step call{} not kept (a bound)",
                    e.lost,
                    if e.lost == 1 { "" } else { "s" }
                ));
            }
            (c, None)
        }
        Some(e) if !e.on => (
            format!(
                "{every}: not timed exactly ({})",
                e.why.as_deref().unwrap_or("earwig's agent could not")
            ),
            None,
        ),
        Some(_) | None => (every, again()),
    }
}

fn steps_text(out: &mut String, b: &Block, s: &ProcessSlice, span_us: u64) {
    let p = &s.path;
    out.push_str(&format!("  Steps ({}):\n", b.steps_caption));
    if !b.step_rows.is_empty() {
        if let Some(l) = largest_exact_line(&b.step_rows, span_us) {
            out.push_str(&format!("    {l}\n"));
        }
        for r in b.step_rows.iter().take(LIST * 4) {
            out.push_str(&step_row_text(r, span_us));
        }
        if b.step_rows.len() > LIST * 4 {
            out.push_str(&format!("    … {} more\n", b.step_rows.len() - LIST * 4));
        }
        return;
    }
    if let Some(h) = &b.hint {
        out.push_str(&format!("    hint: {h}\n"));
    }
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
        let inside = callpath::outbound_in(&p.flow, &st.what, &b.outbound);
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
                        .map(|o| format!("{} {}", o.request, took_text(o.us)))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        ));
    }
}

/// One Steps row as text: `agentExecutor_react0001  call_node.<locals>.run
/// 17-180ms  163ms  54%  busy 150ms · waiting 10ms  outbound 2 · 41ms
/// memory -  ok`.
pub fn step_row_text(r: &StepRow, span_us: u64) -> String {
    let indent = "  ".repeat(usize::from(r.depth));
    if r.gap {
        return format!(
            "    {indent}({})  {}  {}  {:.0}%{}\n",
            r.name,
            range(r.from_us, r.to_us),
            human_us(r.us()),
            pct(r.us(), span_us),
            if r.ran.is_empty() {
                String::new()
            } else {
                format!("  ran: {}", r.ran)
            }
        );
    }
    let mut cells = vec![
        format!(
            "{}{}",
            r.name,
            r.function
                .as_ref()
                .filter(|f| **f != r.name)
                .map(|f| format!("  {f}"))
                .unwrap_or_default()
        ),
        format!(
            "{}{}",
            if r.early { "before " } else { "" },
            range(r.from_us, r.to_us)
        ),
        human_us(r.us()),
        format!("{:.0}%", pct(r.us(), span_us)),
        r.busy.clone(),
    ];
    if r.sampled {
        cells.push(FIRST_SEEN.into());
    }
    if !r.outbound.is_empty() {
        cells.push(format!(
            "outbound {} · {}: {}",
            r.outbound.len(),
            human_us(r.outbound_us),
            r.outbound
                .iter()
                .map(|(_, w)| w.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !r.memory.is_empty() {
        cells.push(format!("memory {}", r.memory));
    }
    if !r.gc.is_empty() {
        cells.push(format!("GC {}", r.gc));
    }
    if !r.status.is_empty() {
        cells.push(r.status.clone());
    }
    format!("    {indent}{}\n", cells.join("  "))
}

/// The Outbound section's caption: how many are this call's and how many
/// are only matched by time.
pub fn outbound_caption(outbound: &[Outbound]) -> String {
    let made = outbound.iter().filter(|o| o.link == Link::Made).count();
    let time = outbound
        .iter()
        .filter(|o| matches!(o.link, Link::Time | Link::OtherThread))
        .count();
    match (made, time) {
        (0, t) => format!("{t} matched by time"),
        (m, 0) => format!("{m} made by this call"),
        (m, t) => format!("{m} made by this call · {t} matched by time"),
    }
}

/// The calls an inner call into the app made (folded under its row).
fn folded_under(outbound: &[Outbound], id: u64) -> Vec<&Outbound> {
    outbound
        .iter()
        .filter(|o| o.link == Link::Inner(id))
        .collect()
}

/// `… and 2 calls the inner call made: S3 GetObject, DynamoDB PutItem`.
fn folded_words(inner: &[&Outbound]) -> String {
    format!(
        "… and {} call{} the inner call made: {}",
        inner.len(),
        if inner.len() == 1 { "" } else { "s" },
        inner
            .iter()
            .map(|o| if o.service.is_empty() {
                o.request.clone()
            } else {
                o.service.clone()
            })
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn outbound_text(out: &mut String, outbound: &[Outbound]) {
    if outbound.is_empty() {
        return;
    }
    out.push_str(&format!(
        "  Outbound while the call ran ({}):\n",
        outbound_caption(outbound)
    ));
    let shown: Vec<&Outbound> = outbound
        .iter()
        .filter(|o| !matches!(o.link, Link::Inner(_)))
        .collect();
    for o in shown.iter().take(LIST) {
        out.push_str(&format!(
            "    +{}  {}  {}  {}{}  {}  {}{}  {}\n",
            human_us(o.from_us),
            took_text(o.us),
            o.request,
            o.target,
            if o.service.is_empty() {
                String::new()
            } else {
                format!(" · {}", o.service)
            },
            if o.status.is_empty() { "-" } else { &o.status },
            human_bytes(o.bytes),
            if o.to_app { "  [into the app]" } else { "" },
            link_words(o)
        ));
        let inner = folded_under(outbound, o.id);
        if !inner.is_empty() {
            out.push_str(&format!("      {}\n", folded_words(&inner)));
        }
    }
    if shown.len() > LIST {
        out.push_str(&format!("    … {} more\n", shown.len() - LIST));
    }
}

/// Beside a thread's name in the call path, when the process ran more
/// than one: which is the call's own.
fn thread_note(p: &callpath::CallPath, thread: &str) -> &'static str {
    match &p.home {
        Some(h) if p.threads.len() > 1 && h == thread => " (this call's thread)",
        Some(_) if p.threads.len() > 1 => " (other work in the process)",
        _ => "",
    }
}

/// The call path's threads to show: the call's own first, then the rest
/// busiest first. Without a known own thread, the busiest is the call's.
fn thread_order(p: &CallPath) -> Vec<usize> {
    let mut v: Vec<usize> = (0..p.threads.len()).collect();
    v.sort_by_key(|i| p.home.as_deref() != Some(p.threads[*i].thread.as_str()));
    v
}

/// A thread of the call path that is other work in the process (folded
/// by default).
fn other_thread(p: &CallPath, i: usize) -> bool {
    match &p.home {
        Some(h) => p.threads.get(i).is_some_and(|t| &t.thread != h),
        None => i != 0,
    }
}

fn path_text(out: &mut String, s: &ProcessSlice, folded: &[Vec<PathNode>], span_us: u64) {
    for i in thread_order(&s.path) {
        let (Some(t), Some(top)) = (s.path.threads.get(i), folded.get(i)) else {
            continue;
        };
        out.push_str(&format!(
            "  call path (collapsed in the pane), {}{} ({} samples: busy {}, waiting {}):\n",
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
        let mut memory_lines = Vec::new();
        let memory = memory_of(cx, s.pid, start, end);
        if let Some(m) = &memory {
            memory_lines.push(m.line(start, end));
        }
        if let Some(h) = heap_line(cx.heap, s.pid, start, end) {
            memory_lines.push(h);
        }
        if let Some(g) = gc_line(&s.path, s.interval_us) {
            memory_lines.push(g);
        }
        // The call's own thread (else the busiest): where its time went.
        let costs = thread_order(&s.path)
            .first()
            .and_then(|i| s.path.threads.get(*i))
            .map(|t| callpath::own_costs(&t.top, SLOWEST))
            .unwrap_or_default();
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
        let outbound = linked_outbound(cx, s, start, end);
        let step_rows = if s.path.exact.is_empty() {
            Vec::new()
        } else {
            step_rows(&s.path, s.interval_us, &outbound, memory.as_ref(), start)
        };
        let (steps_caption, hint) =
            steps_caption(&s.path, s.interval_us, runtime == RuntimeKind::Python);
        out.push(Block {
            pid: s.pid,
            title: format!("{} · {}", s.process, runtime_label(runtime)),
            can: match runtime {
                RuntimeKind::Python => format!("{PYTHON_CAN} {PYTHON_BUSY}"),
                _ => format!("{NODE_CAN} {NODE_BUSY}"),
            },
            lines,
            memory_lines,
            costs,
            served: served(s.pid),
            outbound,
            memory,
            folded: s
                .path
                .threads
                .iter()
                .map(|t| callpath::fold_framework(&t.top))
                .collect(),
            slice: Some(s.clone()),
            flame: FlameGraph::default(),
            step_rows,
            steps_caption,
            hint,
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
                    "A {} window from {} ({}) overlapped this call: the Whole program tab shows its \
                     totals.",
                    w.source.as_str(),
                    clock(w.ts_ms),
                    human_duration(w.duration_ms)
                ),
            });
        }
        let memory = memory_of(cx, p.pid, start, end);
        let memory_lines: Vec<String> = memory.iter().map(|m| m.line(start, end)).collect();
        out.push(Block {
            pid: p.pid,
            title: format!("{} (pid {}) · {}", p.name, p.pid, runtime_label(p.runtime)),
            can,
            lines,
            memory_lines,
            costs: Vec::new(),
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
            step_rows: Vec::new(),
            steps_caption: String::new(),
            hint: None,
        });
    }
    out
}

/// The most inner calls into the app sliced to find their thread.
const MAX_INNER: usize = 8;

/// The outbound calls process `s` made while the call ran, each tied to
/// it by the thread that wrote it ([`callpath::link_outbound`]): the
/// call's own thread, or an inner call's (a call it made into the app,
/// whose own thread is found by slicing that call).
fn linked_outbound(
    cx: &CallContext,
    s: &ProcessSlice,
    start: Millis,
    end: Millis,
) -> Vec<Outbound> {
    let mut out: Vec<Outbound> = cx
        .outbound
        .iter()
        .filter(|o| o.pid == s.pid)
        .cloned()
        .collect();
    let inner: Vec<(u64, u64)> = out
        .iter()
        .filter(|o| o.to_app)
        .take(MAX_INNER)
        .filter_map(|o| {
            let pid = o.to_pid?;
            let from = start + o.from_us / 1000;
            let to = o.us.map_or(end, |u| from + u.div_ceil(1000)).max(from + 1);
            let inner = slice_call_owning(cx.profiles, from, to, cx.own_packages);
            let home = inner
                .processes
                .iter()
                .find(|p| p.pid == pid)?
                .path
                .home_native?;
            Some((o.id, home))
        })
        .collect();
    callpath::link_outbound(&mut out, s.path.home_native, &inner);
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
///
/// Above the sub-tabs, always: the call, its one-line story, the call
/// that made it (when the app made it) and the profiling state with its
/// button. A call no process was sampled in gets no sub-tabs: the line
/// says why, and its outbound calls follow (they need no profile). Each
/// sub-tab builds and draws only when shown.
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
                .on_hover_text("its This call pane")
                .clicked()
            {
                ask = Some(CallAsk::Caller(*id));
            }
        });
    }
    let profiled = b.profiled();
    state_row(ui, cx, &mut ask);
    ui.add_space(4.0);
    let start_ms = b.start_ms;
    let span_us = b.span_us;
    if !profiled {
        // One line why per process (what it can show on hover), then what
        // needs no profile.
        let many = b.blocks.len() > 1;
        for blk in &b.blocks {
            if let Some(w) = why_unsampled(blk) {
                let w = if many {
                    format!("{}: {w}", blk.title)
                } else {
                    w
                };
                ui.add(egui::Label::new(RichText::new(w).weak()).wrap())
                    .on_hover_text(&blk.can);
            }
        }
        let mut first = 0;
        let with_outbound = b.blocks.iter().filter(|x| !x.outbound.is_empty()).count();
        for (i, blk) in b.blocks.iter().enumerate() {
            let at = first;
            first += blk.outbound.len();
            if blk.outbound.is_empty() {
                continue;
            }
            ui.push_id(("call-unprofiled", i), |ui| {
                if with_outbound > 1 {
                    ui.label(RichText::new(&blk.title).strong());
                }
                outbound_view(ui, &blk.outbound, &mut ask, at);
            });
        }
        if with_outbound == 0 {
            ui.label(RichText::new("No outbound calls while it ran.").weak());
        }
        notes(ui, b);
        return ask;
    }
    tab_strip(ui, view);
    if view.help_open {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for g in b.help(view.tab) {
                ui.add(egui::Label::new(RichText::new(g).small()).wrap());
            }
        });
    }
    ui.add_space(4.0);
    let id = ui.id();
    let tab = view.tab;
    let mut first = 0;
    let sampled = b.blocks.iter().filter(|x| x.slice.is_some()).count();
    for (i, blk) in b.blocks.iter_mut().enumerate() {
        let at = first;
        first += blk.outbound.len();
        ui.push_id((id, "call-block", i), |ui| {
            // One process: no title needed (the sentence is its story).
            let titled = titled(sampled, blk);
            let place = Place {
                span_us,
                start_ms,
                first: at,
                titled,
            };
            match tab {
                CallTab::Summary => summary_tab(ui, blk, &place, view, &mut ask),
                CallTab::Path => {
                    if let Some(s) = &blk.slice {
                        title_line(ui, blk, titled);
                        path_view(ui, s, &blk.folded, span_us, view, &mut ask);
                    }
                }
                CallTab::Functions => {
                    if let Some(s) = &blk.slice {
                        title_line(ui, blk, titled);
                        functions_view(ui, s);
                    }
                }
                CallTab::Flame => {
                    if let Some(s) = &blk.slice {
                        title_line(ui, blk, titled);
                        let key = u64::from(s.pid) ^ (s.samples << 20);
                        let flame = &mut blk.flame;
                        // The sub-tab is the flame graph's: it fills what
                        // is left of the pane in view (it scrolls inside).
                        let h = (ui.clip_rect().bottom() - ui.cursor().top() - 8.0).max(260.0);
                        ui.allocate_ui(Vec2::new(ui.available_width(), h), |ui| {
                            flame.show(ui, &s.call_tree, key)
                        });
                    }
                }
                CallTab::Memory => memory_tab(ui, blk, &place),
            }
        });
    }
    notes(ui, b);
    ask
}

/// Why a process has no samples in this call, in one line: the reason
/// its block gives (no window covered the call, its samples were let go,
/// a Node window could not be placed), else the first sentence of what
/// earwig can see of it. None when the state line already says it
/// (profiling was off).
pub fn why_unsampled(b: &Block) -> Option<String> {
    if b.slice.is_some() {
        return None;
    }
    if let Some(l) = b.lines.first() {
        return (l != NOT_SAMPLED_OFF).then(|| l.clone());
    }
    let can = b.can.trim();
    if can.is_empty() {
        return None;
    }
    Some(match can.find(". ") {
        // The rest (how to get samples) is on hover.
        Some(i) => format!("{} \u{2026}", &can[..=i]),
        None => can.to_string(),
    })
}

/// A block's title is shown when more than one process was sampled, or
/// when this one was not (it says so).
fn titled(sampled: usize, blk: &Block) -> bool {
    sampled > 1 || blk.slice.is_none()
}

fn notes(ui: &mut Ui, b: &CallBuilt) {
    for n in &b.notes {
        ui.add(egui::Label::new(RichText::new(n).weak().small()).wrap());
    }
}

/// The profiling state and its button, one row.
fn state_row(ui: &mut Ui, cx: &CallContext, ask: &mut Option<CallAsk>) {
    ui.horizontal_wrapped(|ui| {
        // From the session's state now, as the button beside it.
        ui.add(egui::Label::new(RichText::new(state_line(cx))).wrap());
        if cx.live && cx.timed {
            if cx.sampling {
                if ui
                    .button("Stop profiling")
                    .on_hover_text("p, or :profile off")
                    .clicked()
                {
                    *ask = Some(CallAsk::ProfileCalls(false));
                }
            } else if ui
                .button("Profile the next calls")
                .on_hover_text("p, or :profile on: sample window after window until stopped")
                .clicked()
            {
                *ask = Some(CallAsk::ProfileCalls(true));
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
                *ask = Some(a);
            }
        }
    });
}

/// The sub-tabs, and the `?` that opens what reading the shown one takes.
fn tab_strip(ui: &mut Ui, view: &mut CallView) {
    ui.horizontal(|ui| {
        for t in CallTab::ALL {
            if ui
                .selectable_label(view.tab == t, t.label())
                .on_hover_text("[ and ] move between these")
                .clicked()
            {
                view.set_tab(t);
            }
        }
        ui.add_space(8.0);
        if ui
            .selectable_label(view.help_open, "?")
            .on_hover_text(if view.help_open {
                "close the text on reading this (remembered)"
            } else {
                "how to read this sub-tab (remembered when open)"
            })
            .clicked()
        {
            view.toggle_help();
        }
    });
    ui.separator();
}

/// A process's title line: `python3.13 (pid 4242) · Python · served this
/// call`, what earwig sees of its runtime on hover. Shown when the call
/// had more than one process to tell apart.
fn title_line(ui: &mut Ui, b: &Block, shown: bool) {
    if !shown {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let title = ui.label(RichText::new(&b.title).strong());
        let mut why = b.can.clone();
        if b.slice.is_none() {
            for l in &b.lines {
                why.push('\n');
                why.push_str(l);
            }
        }
        title.on_hover_text(why);
        if b.served {
            ui.label(RichText::new("served this call").color(Tone::Info.of(ui)));
        }
    });
}

/// "partly in boto3 (SSLContext.load_default_certs, ssl.py:534)": where an
/// own function's time went beneath it, in words.
pub fn mostly_words(c: &callpath::OwnCost) -> Option<String> {
    let m = c.mostly.as_ref()?;
    let package = match m.package.as_str() {
        "stdlib" => "the standard library",
        "runtime" => "the runtime",
        p => p,
    };
    let lead = if m.waiting {
        "mostly waiting in"
    } else if m.samples * 2 >= c.samples {
        "mostly in"
    } else {
        "partly in"
    };
    let place = m
        .source
        .as_deref()
        .map(|s| format!(", {}", short_source(s)))
        .unwrap_or_default();
    Some(format!("{lead} {package} ({}{place})", m.function))
}

/// A source location without the folders before the package
/// (`…/site-packages/boto3/session.py:80` → `boto3/session.py:80`).
fn short_source(s: &str) -> String {
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() <= 3 {
        return s.to_string();
    }
    match parts
        .iter()
        .position(|p| *p == "site-packages" || *p == "node_modules")
    {
        Some(i) if i + 1 < parts.len() => parts[i + 1..].join("/"),
        _ => parts[parts.len() - 2..].join("/"),
    }
}

/// One row of "Slowest in your code" as text: `fetch  app/x.py:47  65ms
/// 26%  — mostly in boto3 (…)`.
pub fn cost_text(c: &callpath::OwnCost, interval_us: u64, span_us: u64) -> String {
    let us = c.samples * interval_us;
    let mut out = format!(
        "{}  {}  {}  {:.0}%",
        c.frame.function,
        cost_where(c),
        human_us(us),
        pct(us, span_us)
    );
    if let Some(w) = mostly_words(c) {
        out.push_str(&format!("  \u{2014} {w}"));
    }
    out
}

/// Where an own function is, and who called it: `server.py:13 · from
/// load_customer, run_step`.
pub fn cost_where(c: &callpath::OwnCost) -> String {
    let at = c
        .frame
        .source
        .as_deref()
        .map(short_source)
        .unwrap_or_else(|| c.frame.module.clone());
    if c.from.is_empty() {
        at
    } else {
        format!("{at} \u{b7} from {}", c.from.join(", "))
    }
}

/// Where a block sits in the pane: the call's span and start, the index
/// of its first outbound call in the pane's list, whether its title shows.
struct Place {
    span_us: u64,
    start_ms: Millis,
    first: usize,
    titled: bool,
}

/// The Summary sub-tab for one process: warnings about the samples, the
/// slowest of the app's own functions, the steps (when any), and the
/// outbound calls.
fn summary_tab(
    ui: &mut Ui,
    b: &Block,
    place: &Place,
    view: &mut CallView,
    ask: &mut Option<CallAsk>,
) {
    let (span_us, start_ms, first) = (place.span_us, place.start_ms, place.first);
    title_line(ui, b, place.titled);
    let Some(s) = &b.slice else {
        if let Some(w) = why_unsampled(b) {
            ui.add(egui::Label::new(RichText::new(w).weak()).wrap())
                .on_hover_text(&b.can);
        }
        if !b.outbound.is_empty() {
            outbound_view(ui, &b.outbound, ask, first);
        }
        ui.add_space(6.0);
        return;
    };
    for l in b.lines.iter().skip(1) {
        // The samples' limits in the warning colour; other caveats (the
        // clock a Node profile was placed on) small and dim.
        let warn = l.starts_with("Only ")
            || l.starts_with("A window stopped")
            || l.starts_with("Sampling covered")
            || l.starts_with("The call path or its flow stopped");
        let t = RichText::new(l).small();
        let t = if warn {
            t.color(Tone::Warn.of(ui))
        } else {
            t.weak()
        };
        ui.add(egui::Label::new(t).wrap());
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Slowest in your code").strong());
        let r = ui.label(
            RichText::new(format!(
                "{} · from samples every {}",
                samples_said(s.samples as u32),
                human_us(s.interval_us)
            ))
            .weak()
            .small(),
        );
        if let Some(l) = b.lines.first() {
            r.on_hover_text(l);
        }
    });
    if b.costs.is_empty() {
        ui.label(
            RichText::new(
                "None of your own code was on this call's thread in the samples (the time was in \
                 the framework or libraries: Busiest functions has them).",
            )
            .weak(),
        );
    } else {
        egui::Grid::new("call-slowest")
            .num_columns(5)
            .striped(true)
            .spacing([12.0, 3.0])
            .show(ui, |ui| {
                for h in ["Function", "Time", "Share", "Where", "Mostly in"] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                for c in &b.costs {
                    let us = c.samples * s.interval_us;
                    if ui
                        .link(
                            RichText::new(&c.frame.function)
                                .monospace()
                                .color(Tone::Teal.of(ui)),
                        )
                        .on_hover_text(format!(
                            "{} ({}): {} with the libraries it called, {} with your functions it \
                             called too; click to see it in Call path",
                            c.frame.function,
                            c.frame.module,
                            human_us(us),
                            human_us(c.total * s.interval_us)
                        ))
                        .clicked()
                    {
                        view.jump_to(&c.frame.module, &c.frame.function);
                    }
                    ui.label(human_us(us));
                    ui.label(format!("{:.0}%", pct(us, span_us)));
                    ui.label(RichText::new(cost_where(c)).weak());
                    ui.label(mostly_words(c).unwrap_or_else(|| "its own lines".into()));
                    ui.end_row();
                }
            });
    }
    let has_steps =
        !b.step_rows.is_empty() || s.path.steps.iter().filter(|x| x.what.is_app()).count() > 1;
    if has_steps {
        steps_view(ui, b, span_us, start_ms, ask, first);
    }
    if !b.outbound.is_empty() {
        outbound_view(ui, &b.outbound, ask, first);
    }
    ui.add_space(6.0);
}

/// The Memory & GC sub-tab for one process: its memory around the call
/// (a spark line on the call's axis), the heap when snapshots bracket it,
/// garbage collection.
fn memory_tab(ui: &mut Ui, b: &Block, place: &Place) {
    let (span_us, start_ms) = (place.span_us, place.start_ms);
    title_line(ui, b, place.titled);
    if b.memory_lines.is_empty() && b.memory.is_none() {
        ui.label(RichText::new("No memory reading fell near this call.").weak());
        return;
    }
    if let Some(m) = &b.memory {
        axis(ui, span_us);
        spark(ui, m, start_ms, span_us);
    }
    for l in &b.memory_lines {
        ui.add(egui::Label::new(RichText::new(l)).wrap());
    }
    ui.add_space(6.0);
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

fn functions_view(ui: &mut Ui, s: &ProcessSlice) {
    let top = top_functions(s);
    if top.is_empty() {
        return;
    }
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
                match &f.source {
                    Some(src) => {
                        ui.label(RichText::new(short_source(src)).weak())
                            .on_hover_text(src.as_str());
                    }
                    None => {
                        ui.label(RichText::new(&f.module).weak());
                    }
                }
                ui.end_row();
            }
        });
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
    let exact = !b.step_rows.is_empty();
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Steps").strong())
            .on_hover_text(if exact { STEPS_EXACT_HOW } else { STEPS_HOW });
        ui.label(RichText::new(&b.steps_caption).weak().small());
    });
    if let Some(h) = &b.hint {
        ui.add(egui::Label::new(RichText::new(h).weak().small().italics()).wrap());
    }
    let largest = if exact {
        largest_exact_line(&b.step_rows, span_us)
    } else {
        largest_line(p, span_us)
    };
    if let Some(l) = largest {
        ui.label(RichText::new(l).color(Tone::Teal.of(ui)));
    }
    if !exact && !p.spine.is_empty() {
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
    // The axis: the steps, the samples' lane, outbound calls and garbage
    // collections, the process's memory.
    axis(ui, span_us);
    let app: Vec<&StepWhat> = p
        .steps
        .iter()
        .filter(|x| x.what.is_app())
        .map(|x| &x.what)
        .collect();
    let index = |w: &StepWhat| app.iter().position(|x| *x == w).unwrap_or(0);
    if exact {
        exact_strip(ui, &b.step_rows, span_us);
    } else {
        flow_strip(ui, p, span_us, &index);
    }
    lane(ui, s, span_us);
    marks(ui, p, outbound, span_us, ask, first);
    if let Some(m) = memory {
        spark(ui, m, start_ms, span_us);
    }
    if exact {
        exact_table(ui, &b.step_rows, span_us, outbound, ask, first);
        return;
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

/// The steps timed exactly as a table: name (the function dim beside it),
/// when, time, share, busy and waiting, outbound, memory, GC, status.
fn exact_table(
    ui: &mut Ui,
    rows: &[StepRow],
    span_us: u64,
    outbound: &[Outbound],
    ask: &mut Option<CallAsk>,
    first: usize,
) {
    const SHOWN: usize = LIST * 4;
    egui::Grid::new("call-exact-steps")
        .num_columns(9)
        .striped(true)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            for h in [
                "Step", "When", "Time", "Share", "Samples", "Outbound", "Memory", "GC", "Status",
            ] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            let mut hue = 0usize;
            for r in rows.iter().take(SHOWN) {
                ui.horizontal(|ui| {
                    ui.add_space(f32::from(r.depth) * 14.0);
                    if r.gap {
                        let l = ui.label(RichText::new(&r.name).weak().italics());
                        if !r.ran.is_empty() {
                            l.on_hover_text(format!("the samples saw: {}", r.ran));
                        }
                        if !r.ran.is_empty() {
                            ui.label(RichText::new(&r.ran).weak().small());
                        }
                    } else {
                        let tone =
                            [Tone::Teal, Tone::Info, Tone::Purple, Tone::Pink, Tone::Good][hue % 5];
                        hue += 1;
                        let l = ui.label(RichText::new(&r.name).monospace().color(tone.of(ui)));
                        if let Some(src) = &r.source {
                            l.on_hover_text(src);
                        }
                        if let Some(f) = r.function.as_ref().filter(|f| **f != r.name) {
                            ui.label(RichText::new(f).weak().small().monospace());
                        }
                        if r.sampled {
                            ui.label(RichText::new(FIRST_SEEN).weak().small().italics());
                        }
                    }
                });
                ui.label(format!(
                    "{}{}",
                    if r.early { "before " } else { "" },
                    range(r.from_us, r.to_us)
                ));
                ui.label(human_us(r.us()));
                ui.label(format!("{:.0}%", pct(r.us(), span_us)));
                ui.label(RichText::new(&r.busy).small());
                if r.outbound.is_empty() {
                    ui.label("");
                } else {
                    let l = ui.link(format!(
                        "{} · {}",
                        r.outbound.len(),
                        human_us(r.outbound_us)
                    ));
                    let l = l.on_hover_text(format!(
                        "{} (click: open the first)",
                        r.outbound
                            .iter()
                            .map(|(_, w)| w.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    ));
                    if l.clicked()
                        && let Some((id, _)) = r.outbound.first()
                        && let Some(i) = outbound.iter().position(|o| o.id == *id)
                    {
                        *ask = Some(CallAsk::Open {
                            id: *id,
                            index: first + i,
                        });
                    }
                }
                ui.label(&r.memory);
                ui.label(&r.gc);
                let st = RichText::new(&r.status);
                ui.label(if r.status.starts_with("raised") {
                    st.color(Tone::Warn.of(ui))
                } else {
                    st.weak()
                });
                ui.end_row();
            }
        });
    if rows.len() > SHOWN {
        ui.label(RichText::new(format!("… {} more", rows.len() - SHOWN)).weak());
    }
}

/// The steps timed exactly on the call's axis: a box per top-level step,
/// named when it fits; the time between them left empty.
fn exact_strip(ui: &mut Ui, rows: &[StepRow], span_us: u64) {
    const HUES: [Tone; 5] = [Tone::Teal, Tone::Info, Tone::Purple, Tone::Pink, Tone::Good];
    let w = ui.available_width().max(100.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, STRIP_H), Sense::hover());
    let painter = ui.painter_at(rect);
    let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
    painter.rect_stroke(rect, 1.0, Stroke::new(1.0, line), StrokeKind::Inside);
    let x = |us: u64| rect.left() + rect.width() * (us.min(span_us) as f32 / span_us.max(1) as f32);
    let text = ui.visuals().strong_text_color();
    let mut hue = 0usize;
    let mut boxes: Vec<(Rect, &StepRow)> = Vec::new();
    for r in rows {
        if r.gap {
            continue;
        }
        let tone = HUES[hue % HUES.len()];
        hue += 1;
        if r.depth > 0 {
            continue;
        }
        let b = Rect::from_min_max(
            Pos2::new(x(r.from_us), rect.top() + 1.0),
            Pos2::new(x(r.to_us).max(x(r.from_us) + 1.0), rect.bottom() - 1.0),
        );
        painter.rect_filled(b, 0.0, tone.of(ui).gamma_multiply(0.75));
        let galley =
            ui.painter()
                .layout_no_wrap(r.name.clone(), egui::FontId::proportional(11.0), text);
        if galley.size().x + 6.0 < b.width() {
            ui.painter_at(b).galley(
                Pos2::new(b.left() + 3.0, b.center().y - galley.size().y / 2.0),
                galley,
                text,
            );
        }
        boxes.push((b, r));
    }
    if let Some(pos) = resp.hover_pos()
        && let Some((_, r)) = boxes.iter().find(|(b, _)| b.contains(pos))
    {
        resp.on_hover_text_at_pointer(format!(
            "{}: {} ({}, {TIMED_EXACTLY})",
            range(r.from_us, r.to_us),
            r.name,
            human_us(r.us())
        ));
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
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Outbound while the call ran").strong())
            .on_hover_text(OUTBOUND_HOW);
        ui.label(RichText::new(outbound_caption(outbound)).weak().small());
    });
    let shown: Vec<(usize, &Outbound)> = outbound
        .iter()
        .enumerate()
        .filter(|(_, o)| !matches!(o.link, Link::Inner(_)))
        .collect();
    egui::Grid::new("call-outbound")
        .num_columns(7)
        .striped(true)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            for h in [
                "At", "Took", "Request", "Target", "Status", "Bytes", "Tied by",
            ] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for (i, o) in shown.iter().take(LIST) {
                ui.label(format!("+{}", human_us(o.from_us)));
                ui.label(took_text(o.us));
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
                let tied = RichText::new(link_words(o)).small();
                ui.label(if o.link == Link::Made {
                    tied.color(Tone::Good.of(ui))
                } else {
                    tied.weak()
                });
                ui.end_row();
                let inner = folded_under(outbound, o.id);
                if !inner.is_empty() {
                    ui.label("");
                    ui.label("");
                    ui.label(RichText::new(folded_words(&inner)).weak().small())
                        .on_hover_text(
                            "made by the inner call's own thread while it ran: its row (open the \
                             request) lists them",
                        );
                    ui.end_row();
                }
            }
        });
    if shown.len() > LIST {
        ui.label(RichText::new(format!("… {} more", shown.len() - LIST)).weak());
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
    ui.horizontal_wrapped(|ui| {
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
    let mut clicked: Option<u64> = None;
    // Scroll to the first line found, once.
    let mut scroll = std::mem::take(&mut view.find_scroll);
    let others = (0..s.path.threads.len())
        .filter(|i| other_thread(&s.path, *i))
        .count();
    let mut others_said = false;
    for i in thread_order(&s.path) {
        let Some(t) = s.path.threads.get(i) else {
            continue;
        };
        if other_thread(&s.path, i) {
            if !others_said {
                others_said = true;
                let open = view.others_open.contains(&s.pid);
                let arrow = if open { "\u{23F7}" } else { "\u{23F5}" };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!(
                                "{arrow} {others} other thread{}: other work in the process \
                                 while the call ran",
                                if others == 1 { "" } else { "s" }
                            ))
                            .small(),
                        )
                        .frame(false),
                    )
                    .clicked()
                    && !view.others_open.remove(&s.pid)
                    && view.others_open.len() < MAX_FLIPPED
                {
                    view.others_open.insert(s.pid);
                }
            }
            if !view.others_open.contains(&s.pid) {
                continue;
            }
        }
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
        // A function jumped to from Summary: the way to it opens.
        let find = view.find.clone();
        let is_found = |n: &PathNode| {
            n.frame()
                .is_some_and(|f| find.as_ref() == Some(&(f.module.clone(), f.function.clone())))
        };
        let toward = if find.is_some() {
            callpath::keys_toward(top, &is_found)
        } else {
            HashSet::new()
        };
        let rows = callpath::rows_opening(
            top,
            t.samples,
            view.all_open,
            &|k| flipped.contains(&(pid, k ^ salt)),
            &toward,
        );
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
                        let found = is_found(r.node);
                        let name = if found {
                            name.strong()
                                .background_color(Tone::Warn.of(ui).gamma_multiply(0.3))
                        } else {
                            name
                        };
                        let resp = ui.label(name);
                        if found && std::mem::take(&mut scroll) {
                            resp.scroll_to_me(Some(egui::Align::Center));
                        }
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
                    // A file outside the project reads from its package
                    // folder on; the whole path is on hover.
                    let source = n.frame().and_then(|f| f.source.as_deref()).unwrap_or("");
                    let short = short_source(source);
                    let r = ui.label(RichText::new(&short).weak());
                    if short != source {
                        r.on_hover_text(source);
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use earwig_core::model::{ExactCall, ExactState};
    use earwig_core::profile::callpath::{ExactStep, GapPlace};

    fn out(id: u64, from_ms: u64, took_us: Option<u64>, service: &str, link: Link) -> Outbound {
        Outbound {
            id,
            pid: 7,
            from_us: from_ms * 1000,
            us: took_us,
            request: format!("POST /{id}"),
            target: "127.0.0.1:4566".into(),
            service: service.into(),
            status: "200".into(),
            bytes: 10,
            to_app: false,
            to_pid: None,
            thread: Some(77),
            link,
        }
    }

    fn call(label: &str, raised: Option<&str>) -> ExactCall {
        let mut c = ExactCall::default();
        c.label = format!("node_id={label}");
        c.function = "call_node.<locals>.run".into();
        c.raised = raised.map(str::to_string);
        c
    }

    fn step(what: ExactWhat, from_ms: u64, to_ms: u64, depth: u8) -> ExactStep {
        ExactStep {
            what,
            from_us: from_ms * 1000,
            to_us: to_ms * 1000,
            early: false,
            depth,
            samples: 0,
            waiting: 0,
            gc_collections: 0,
            gc_pause_us: 0,
        }
    }

    /// Two nodes and a nested one: names, function, status, the outbound
    /// calls inside each (not the inner call's), memory only where two
    /// readings bracket a step, "no samples", GC.
    #[test]
    fn exact_step_rows_read_as_the_owner_asked() {
        let mut exact = vec![
            step(
                ExactWhat::Gap(GapPlace::Before, vec![("fetch".into(), 9_000)]),
                0,
                10,
                0,
            ),
            step(
                ExactWhat::Call(call("agentExecutor_react0001", None)),
                10,
                200,
                0,
            ),
            step(ExactWhat::Call(call("tool_react0002", None)), 50, 80, 1),
            step(
                ExactWhat::Call(call("flowResponse_react0001", Some("ValueError"))),
                200,
                230,
                0,
            ),
        ];
        exact[1].samples = 30;
        exact[1].waiting = 10;
        exact[1].gc_collections = 2;
        exact[1].gc_pause_us = 1_300;
        let p = CallPath {
            exact,
            ..CallPath::default()
        };
        let outbound = vec![
            out(1, 5, Some(2_000), "S3 GetObject", Link::Made),
            out(2, 60, Some(0), "Bedrock Runtime Converse", Link::Made),
            out(3, 90, Some(4_000), "S3 GetObject", Link::Inner(9)),
            // Begun in the millisecond the first node ended: the next
            // node's (it runs past the first's end).
            out(4, 200, Some(25_000), "DynamoDB PutItem", Link::Made),
        ];
        // Readings once a second: one before the call, one after the
        // first node; none between the second node and its end.
        let start_ms = 10_000;
        let memory = ProcessDuring {
            pid: 7,
            before: Some((start_ms - 500, 100 << 20)),
            during: vec![(start_ms + 200, 103 << 20)],
            after: None,
            ..ProcessDuring::default()
        };
        let rows = step_rows(&p, 5_000, &outbound, Some(&memory), start_ms);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "before the first step",
                "agentExecutor_react0001",
                "tool_react0002",
                "flowResponse_react0001"
            ]
        );
        let (gap, agent, tool, resp) = (&rows[0], &rows[1], &rows[2], &rows[3]);
        assert!(gap.gap && gap.ran == "fetch 9.0ms", "{gap:?}");
        // A gap shorter than the time between samples is not named.
        let short = step_rows(&p, 20_000, &outbound, None, start_ms);
        assert_eq!(short[0].ran, "", "{:?}", short[0]);
        // Two samples 7.2 ms apart in a 9 ms step (the owner's
        // agentExecutor_react0001 read "busy 14.4ms" in 8.9 ms): never
        // more than the step's own time.
        let mut nine = step(ExactWhat::Call(call("n", None)), 0, 9, 0);
        nine.samples = 2;
        let p9 = CallPath {
            exact: vec![nine],
            ..CallPath::default()
        };
        let r9 = step_rows(&p9, 7_200, &[], None, start_ms);
        assert_eq!(r9[0].busy, "busy 9.0ms · waiting -", "{:?}", r9[0]);
        assert_eq!(agent.function.as_deref(), Some("call_node.<locals>.run"));
        assert_eq!(agent.status, "ok");
        assert_eq!(resp.status, "raised ValueError");
        assert_eq!(agent.busy, "busy 100ms · waiting 50.0ms");
        assert_eq!(resp.busy, "no samples");
        assert_eq!(agent.gc, "2 · 1.3ms");
        // Bedrock, under a millisecond on the wire: "<1ms", not 0µs; the
        // inner call's S3 read is not the node's.
        assert_eq!(
            agent.outbound.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(agent.outbound[0].1, "Bedrock Runtime Converse <1ms");
        assert_eq!(
            resp.outbound.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [4]
        );
        assert_eq!(tool.depth, 1);
        assert_eq!(agent.memory, "+3.0 MB", "{agent:?}");
        assert_eq!(resp.memory, NO_FIGURE);
        assert_eq!(tool.memory, "", "a nested step has no figure of its own");
        let text = step_row_text(agent, 230_000);
        assert!(
            text.contains("agentExecutor_react0001  call_node.<locals>.run"),
            "{text}"
        );
        let nested = step_row_text(tool, 230_000);
        assert!(nested.starts_with("      tool_react0002"), "{nested:?}");
        assert_eq!(
            largest_exact_line(&rows, 230_000).unwrap(),
            "Took most: agentExecutor_react0001 190ms (83%) · flowResponse_react0001 30.0ms (13%)"
        );
    }

    /// The inner call's own outbound calls are not listed with the
    /// outer's: one line under the call into the app names them.
    #[test]
    fn an_inner_calls_outbound_calls_fold_under_it() {
        let mut into = out(9, 20, Some(150_000), "", Link::Made);
        into.to_app = true;
        into.request = "POST /flow/react-agent".into();
        let outbound = vec![
            out(1, 5, Some(2_000), "S3 GetObject", Link::Made),
            into,
            out(3, 30, Some(4_000), "S3 GetObject", Link::Inner(9)),
            out(4, 150, Some(1_000), "DynamoDB PutItem", Link::Inner(9)),
        ];
        let mut text = String::new();
        outbound_text(&mut text, &outbound);
        assert!(
            text.contains("… and 2 calls the inner call made: S3 GetObject, DynamoDB PutItem"),
            "{text}"
        );
        assert_eq!(text.matches("S3 GetObject").count(), 2, "{text}");
        assert!(text.contains("made by this call"), "{text}");
        assert!(!text.contains("made by the inner call"), "{text}");
    }

    #[test]
    fn a_call_under_a_millisecond_does_not_read_as_none() {
        assert_eq!(took_text(Some(0)), "<1ms");
        assert_eq!(took_text(None), "open");
        assert_eq!(took_text(Some(2_000)), "2.0ms");
    }

    /// The line beside the button comes from the session's state, as the
    /// button does: never "Profiling is off" beside "Stop profiling".
    #[test]
    fn the_state_line_agrees_with_the_button() {
        let cx = |sampling: bool| CallContext {
            profiles: &[],
            heap: &[],
            processes: Vec::new(),
            sampling,
            live: true,
            timed: true,
            launched: true,
            now_ms: 0,
            resources: None,
            outbound: Vec::new(),
            own_packages: &[],
            called_from: None,
        };
        assert_eq!(state_line(&cx(true)), SAMPLING_ON);
        assert_eq!(state_line(&cx(false)), SAMPLING_OFF);
    }

    /// The pane opens on Summary with its `?` text closed; the sub-tab
    /// chosen is the window's, kept across rows (the window saves it), and
    /// `[` / `]` go round.
    #[test]
    fn the_pane_starts_on_summary_and_keeps_the_sub_tab_across_rows() {
        let mut v = CallView::default();
        assert_eq!(v.tab, CallTab::Summary);
        assert!(!v.help_open);
        v.set_tab(CallTab::Flame);
        assert!(v.tab_clicked);
        v.for_row(42);
        assert_eq!(v.tab, CallTab::Flame, "kept across rows");
        assert_eq!(CallTab::Memory.next(), CallTab::Summary);
        assert_eq!(CallTab::Summary.prev(), CallTab::Memory);
        for t in CallTab::ALL {
            assert_eq!(CallTab::parse(t.as_str()), Some(t));
        }
        // A jump from Summary shows the call path, and is the row's only.
        v.jump_to("app.routes", "fetch");
        assert_eq!(v.tab, CallTab::Path);
        assert!(v.find.is_some());
        v.for_row(43);
        assert!(v.find.is_none());
    }

    /// Steps from samples say why they are not timed exactly.
    #[test]
    fn steps_from_samples_say_why_not_exactly() {
        let (caption, hint) = steps_caption(&CallPath::default(), 5_000, true);
        assert_eq!(caption, "from samples every 5.0ms");
        assert!(hint.is_none());
        let mut s = ExactState::default();
        s.why = Some("Python 3.11 has no sys.monitoring (3.12 and later have it)".into());
        let p = CallPath {
            exact_state: Some(s),
            ..CallPath::default()
        };
        let (caption, _) = steps_caption(&p, 5_000, true);
        assert!(
            caption.contains("not timed exactly (Python 3.11"),
            "{caption}"
        );
    }
}
