//! Python: functions and memory from earwig's agent, for Python programs
//! earwig started (see [`crate::inproc`]).
//!
//! The agent samples every thread's Python stack with
//! `sys._current_frames()` at an interval (5 ms by default) and sends the
//! stacks it saw with their counts; [`profile_from_agents`] turns them
//! into the same [`ProfileSample`] native profiles use (functions,
//! modules, call tree, flame graph), with each function's
//! [`CodeOrigin`]: the app's own code, a library from `site-packages`,
//! the standard library or the runtime. Heap requests start `tracemalloc`
//! (the first snapshot only covers what was allocated since) and report
//! the lines holding the most memory with their growth since the previous
//! snapshot ([`heap_from_agent`]).
//!
//! What sampling Python stacks cannot see: time a thread spends inside a
//! C call (a `sleep`, a socket read, a C extension) counts toward the
//! Python function that made the call. Known waits (`selectors` select,
//! `threading` waits, queue gets, an asyncio loop run by a C loop such as
//! uvloop) are marked waiting so "busy only" hides them.
//!
//! A Python process earwig did not start has no agent; it is sampled
//! natively (interpreter C frames), and [`native_only_warning`] says how
//! to get Python functions. `py-spy` would read another process's stacks
//! but needs root on macOS, which earwig never uses.

use std::collections::HashMap;

use serde_json::Value;

use crate::model::{
    AllocSite, AllocSites, CallNode, CodeOrigin, ExactCall, ExactState, Frame, GcEvent, Millis,
    ProcessInfo, ProfileSample, ProfileSource, PyAllocSite, PyHeap, SampleTimeline, StepLabel,
    TimedFrame, TimedStack,
};
use crate::profile::timeline::MAX_TIMELINE_SAMPLES;
use crate::profile::tree::{prune, rollup};

/// What earwig knows about profiling Python here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PySpy {
    /// `py-spy` on `PATH`.
    pub path: Option<String>,
    /// earwig runs as root (py-spy's requirement on macOS).
    pub root: bool,
}

/// The names of arguments (or locals) that name a step when
/// `profile_step_labels` is empty: an own function the app calls more than
/// once in one call with different values of one of these is a step,
/// labelled by that value (`run_step(step="pack")`). Read only in the
/// app's own code, strings and integers only. Not `name`: it names a
/// thing (a route, a flow, a user), and a handler called with two of them
/// (`run_flow(name="outer")`, then the inner `name="react-agent"`) would be
/// a "step" holding the real ones.
pub const AUTO_STEP_LABELS: &[&str] = &["node_id", "step", "task", "tool", "stage", "node"];

/// Whether a process is a Python interpreter.
pub fn is_python(p: &ProcessInfo) -> bool {
    let exe = p
        .path
        .as_deref()
        .and_then(|x| x.rsplit('/').next())
        .unwrap_or(&p.name)
        .to_ascii_lowercase();
    let name = p.name.to_ascii_lowercase();
    [exe.as_str(), name.as_str()]
        .iter()
        .any(|n| n.starts_with("python") || n == &"pypy" || n.starts_with("pypy3"))
}

/// Look for `py-spy` on `PATH`.
pub fn detect() -> PySpy {
    let path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join("py-spy"))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    });
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    PySpy { path, root }
}

/// The warning attached to a native profile of a Python process earwig
/// did not start: what it shows and exactly how to get Python functions.
pub fn native_only_warning(_spy: &PySpy) -> String {
    "Python process not started by earwig: these are interpreter (C) frames from `sample`, not Python functions. \
     To see Python functions and memory, restart it under earwig (\"Restart under earwig\" on the Overview, or \
     `earwig restart <pid>`); new programs: `earwig run -- python app.py`."
        .into()
}

/// The shortest interval Python stacks are sampled at: the sampling
/// thread needs the GIL, which a busy thread hands over every 5 ms.
pub const MIN_INTERVAL_MS: u64 = 5;

/// Does a stack ending in this function mean the thread is waiting
/// rather than running Python code?
pub fn waiting_leaf(module: &str, function: &str) -> bool {
    let f = function;
    match module {
        "selectors" => f.ends_with("select"),
        "threading" => matches!(
            f,
            "Condition.wait"
                | "Condition.wait_for"
                | "Event.wait"
                | "Thread.join"
                | "Thread._wait_for_tstate_lock"
                | "Semaphore.acquire"
                | "Barrier.wait"
                | "_shutdown"
        ),
        "queue" => f.ends_with(".get") || f.ends_with(".put"),
        "socket" => matches!(f, "socket.accept" | "SocketIO.readinto"),
        "asyncio.runners" => matches!(f, "run" | "Runner.run"),
        "asyncio.base_events" => matches!(
            f,
            "BaseEventLoop.run_forever" | "BaseEventLoop.run_until_complete"
        ),
        "concurrent.futures.thread" => f == "_worker",
        "subprocess" => {
            f.starts_with("Popen.wait")
                || f.starts_with("Popen._wait")
                || f.starts_with("Popen.communicate")
        }
        "multiprocessing.connection" => matches!(
            f,
            "wait" | "Connection._recv" | "Connection._recv_bytes" | "Connection.poll"
        ),
        "watchfiles.main" => f == "watch",
        _ => false,
    }
}

/// Group label for a frame: `your code`, the package for libraries
/// (`starlette`), `stdlib`, `runtime`.
fn package(origin: CodeOrigin, file: &str) -> String {
    match origin {
        CodeOrigin::App => "your code".into(),
        CodeOrigin::Stdlib => "stdlib".into(),
        CodeOrigin::Runtime => "runtime".into(),
        CodeOrigin::Library | CodeOrigin::Unknown => {
            let first = file.split('/').next().unwrap_or(file);
            first.trim_end_matches(".py").to_string()
        }
    }
}

/// The module name to show: `__main__` becomes the script's name.
fn module_name(module: &str, file: &str) -> String {
    if module == "__main__" || module.is_empty() || module == "?" {
        let f = file.trim_end_matches(".py");
        if f.is_empty() || f.starts_with('<') {
            return module.to_string();
        }
        return f.trim_start_matches('/').replace('/', ".");
    }
    module.to_string()
}

#[derive(Clone)]
struct PyFrame {
    function: String,
    module: String,
    namespace: String,
    source: Option<String>,
    origin: CodeOrigin,
    waiting: bool,
}

fn frames_of(v: &Value) -> Vec<PyFrame> {
    v.get("frames")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|f| {
                    let s = |i: usize| f.get(i).and_then(Value::as_str).unwrap_or("").to_string();
                    let function = match s(0) {
                        x if x.is_empty() => "?".to_string(),
                        x => x,
                    };
                    let file = s(2);
                    let origin = CodeOrigin::parse(&s(4));
                    let line = f
                        .get(5)
                        .and_then(Value::as_u64)
                        .filter(|l| *l > 0)
                        .or_else(|| f.get(3).and_then(Value::as_u64));
                    let module = module_name(&s(1), &file);
                    PyFrame {
                        waiting: waiting_leaf(&module, &function),
                        namespace: package(origin, &file),
                        source: line
                            .map(|l| format!("{file}:{l}"))
                            .or_else(|| (!file.is_empty()).then(|| file.clone())),
                        function,
                        module,
                        origin,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A call tree under construction: children found by (module, function).
#[derive(Default)]
struct Builder {
    node: Option<CallNode>,
    kids: Vec<Builder>,
    index: HashMap<(String, String), usize>,
    self_samples: u64,
}

impl Builder {
    fn child(&mut self, f: &PyFrame) -> &mut Builder {
        let key = (f.module.clone(), f.function.clone());
        let i = match self.index.get(&key) {
            Some(i) => *i,
            None => {
                let mut n = CallNode::leaf(&f.module, &f.function, 0);
                n.self_samples = 0;
                n.namespace = Some(f.namespace.clone());
                n.source = f.source.clone();
                n.origin = Some(f.origin);
                n.waiting = f.waiting;
                self.kids.push(Builder {
                    node: Some(n),
                    ..Builder::default()
                });
                self.index.insert(key, self.kids.len() - 1);
                self.kids.len() - 1
            }
        };
        &mut self.kids[i]
    }

    fn thread(&mut self, name: &str) -> &mut Builder {
        let key = (String::new(), name.to_string());
        let i = match self.index.get(&key) {
            Some(i) => *i,
            None => {
                let mut n = CallNode::leaf("", name, 0);
                n.self_samples = 0;
                n.thread = true;
                self.kids.push(Builder {
                    node: Some(n),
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

/// One agent's profile reply, with who sent it.
#[derive(Clone, Debug)]
pub struct AgentProfile {
    pub pid: u32,
    /// `python3.13`.
    pub process: String,
    pub reply: Value,
}

/// Merge the agents' profile replies (one per Python process) into one
/// window. Threads are named after the thread, plus the pid when several
/// processes answered.
pub fn profile_from_agents(
    replies: &[AgentProfile],
    ts_ms: Millis,
) -> Result<ProfileSample, String> {
    if replies.is_empty() {
        return Err("no Python process answered".into());
    }
    let several = replies.len() > 1;
    let mut root = Builder::default();
    let mut elapsed_ms: u64 = 0;
    let mut interval_sum: u64 = 0;
    let mut warnings = Vec::new();
    for r in replies {
        let v = &r.reply;
        let frames = frames_of(v);
        elapsed_ms = elapsed_ms.max(v.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0));
        interval_sum += v.get("interval_us").and_then(Value::as_u64).unwrap_or(0);
        for st in v
            .get("stacks")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let thread = st.get(0).and_then(Value::as_str).unwrap_or("thread");
            let count = st.get(2).and_then(Value::as_u64).unwrap_or(0);
            if count == 0 {
                continue;
            }
            let name = if several {
                format!("{thread} (pid {})", r.pid)
            } else {
                thread.to_string()
            };
            let mut at = root.thread(&name);
            let path = st.get(1).and_then(Value::as_array);
            let mut depth = 0;
            for i in path.map(Vec::as_slice).unwrap_or_default() {
                let Some(f) = i.as_u64().and_then(|i| frames.get(i as usize)) else {
                    continue;
                };
                depth += 1;
                if depth > 400 {
                    break;
                }
                at = at.child(f);
            }
            at.self_samples += count;
        }
    }
    let mut tree = root.finish("all threads");
    let interval_us = (interval_sum / replies.len() as u64).max(1);
    let r = rollup(&tree, interval_us);
    prune(&mut tree, r.sample_count / 2000, 4000);
    if r.sample_count == 0 {
        warnings.push("no Python stacks were sampled".to_string());
    }
    warnings.push(format!(
        "sampled every {} ms by earwig's agent; time in a C call (a socket read, a C extension) \
         counts toward the Python function that made it",
        (interval_us / 1000).max(1)
    ));
    let mut timelines = Vec::new();
    for r in replies {
        if let Some(t) = timeline_of(r) {
            if t.cut {
                warnings.push(format!(
                    "pid {}: the agent stopped timing samples part way through this window (its \
                     bound); calls after that have no per-call profile",
                    r.pid
                ));
            }
            timelines.push(t);
        }
    }
    let first = &replies[0];
    Ok(ProfileSample {
        pid: first.pid,
        ts_ms,
        duration_ms: elapsed_ms,
        interval_us,
        sample_count: r.sample_count,
        functions: r.functions,
        call_tree: Some(tree),
        id: 0,
        source: ProfileSource::PythonAgent,
        process: Some(if several {
            format!("{} Python processes", replies.len())
        } else {
            format!("{} (pid {})", first.process, first.pid)
        }),
        threads: r.threads,
        waiting_samples: r.waiting_samples,
        missing_symbol_samples: 0,
        modules: r.modules,
        images: r.images,
        warnings,
        partial: false,
        timelines,
        timelines_shed: false,
        untimed_reason: None,
    })
}

/// One agent's samples with their times (`"times"` in its reply), as a
/// [`SampleTimeline`]; `None` when the reply has none. At most
/// [`MAX_TIMELINE_SAMPLES`] samples are kept (`cut` past that); indices
/// out of range are dropped.
fn timeline_of(r: &AgentProfile) -> Option<SampleTimeline> {
    let v = &r.reply;
    let times = v.get("times")?;
    let frames: Vec<TimedFrame> = frames_of(v)
        .into_iter()
        .map(|f| TimedFrame {
            function: f.function,
            module: f.module,
            namespace: Some(f.namespace),
            source: f.source,
            origin: Some(f.origin),
            waiting: f.waiting,
        })
        .collect();
    let stacks: Vec<TimedStack> = v
        .get("stacks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|st| TimedStack {
            thread: st
                .get(0)
                .and_then(Value::as_str)
                .unwrap_or("thread")
                .to_string(),
            frames: st
                .get(1)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_u64)
                .filter(|i| (*i as usize) < frames.len())
                .take(400)
                .map(|i| i as u32)
                .collect(),
        })
        .collect();
    let mut t = SampleTimeline {
        pid: r.pid,
        process: format!("{} (pid {})", r.process, r.pid),
        source: ProfileSource::PythonAgent,
        start_us: times.get("start_us").and_then(Value::as_u64).unwrap_or(0),
        span_us: times.get("span_us").and_then(Value::as_u64).unwrap_or(0),
        interval_us: v
            .get("interval_us")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .max(1),
        cut: times.get("cut").and_then(Value::as_bool).unwrap_or(false),
        frames,
        stacks,
        ..SampleTimeline::default()
    };
    let empty = Vec::new();
    let at = times.get("at").and_then(Value::as_array).unwrap_or(&empty);
    let ids = times.get("ids").and_then(Value::as_array).unwrap_or(&empty);
    // Agents since 0.9.2: per sample, the outermost frame new since the
    // thread's round before (a new call of a function told from the same
    // call still running).
    let fresh = times.get("fresh").and_then(Value::as_array);
    // Agents since 0.9.2, when asked: named locals of newly called frames,
    // `[round, index in the round, depth, "name=value"]`.
    let mut labels: std::collections::HashMap<(usize, usize), Vec<(u16, String)>> =
        std::collections::HashMap::new();
    for l in times
        .get("labels")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(crate::profile::timeline::MAX_STEP_LABELS)
    {
        let n = |i: usize| l.get(i).and_then(Value::as_u64);
        let (Some(r), Some(k), Some(d), Some(text)) =
            (n(0), n(1), n(2), l.get(3).and_then(Value::as_str))
        else {
            continue;
        };
        if let Some(text) = label_text(text) {
            labels
                .entry((r as usize, k as usize))
                .or_default()
                .push((d.min(u64::from(u16::MAX)) as u16, text));
        }
    }
    'rounds: for (r, (a, round)) in at.iter().zip(ids).enumerate() {
        let Some(a) = a.as_u64().and_then(|a| u32::try_from(a).ok()) else {
            continue;
        };
        let fresh_round = fresh
            .and_then(|f| f.get(r))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for (k, id) in round
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let Some(id) = id.as_u64().filter(|i| (*i as usize) < t.stacks.len()) else {
                continue;
            };
            if t.at_us.len() >= MAX_TIMELINE_SAMPLES {
                t.cut = true;
                break 'rounds;
            }
            t.at_us.push(a);
            t.stack.push(id as u32);
            if let Some(ls) = labels.remove(&(r, k)) {
                let sample = (t.at_us.len() - 1) as u32;
                for (depth, text) in ls {
                    t.labels.push(StepLabel {
                        sample,
                        depth,
                        text,
                    });
                }
            }
            if fresh.is_some() {
                t.fresh.push(
                    fresh_round
                        .get(k)
                        .and_then(Value::as_u64)
                        .map_or(u16::MAX, |d| d.min(u64::from(u16::MAX)) as u16),
                );
            }
        }
    }
    t.gc = times
        .get("gc")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|g| {
            let n = |i: usize| g.get(i).and_then(Value::as_u64);
            let at_us = u32::try_from(n(0)?).ok()?;
            let end_us = n(1)
                .and_then(|e| u32::try_from(e).ok())
                .unwrap_or(at_us)
                .max(at_us);
            Some(GcEvent {
                at_us,
                end_us,
                generation: n(2).unwrap_or(0).min(255) as u8,
                collected: n(3).unwrap_or(0).min(u64::from(u32::MAX)) as u32,
            })
        })
        .take(crate::profile::timeline::MAX_GC_EVENTS)
        .collect();
    t.threads = times
        .get("threads")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| {
            let name = p.get(0)?.as_str()?;
            let id = p.get(1)?.as_u64()?;
            (id != 0).then(|| (name.chars().take(200).collect(), id))
        })
        .take(crate::profile::timeline::MAX_THREADS)
        .collect();
    t.exact = times.get("exact").map(|e| ExactState {
        on: e.get("on").and_then(Value::as_bool).unwrap_or(false),
        functions: e
            .get("functions")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32,
        lost: e.get("lost").and_then(Value::as_u64).unwrap_or(0),
        first_seen: e.get("first_seen").and_then(Value::as_bool).unwrap_or(true),
        why: e
            .get("why")
            .and_then(Value::as_str)
            .map(|w| w.chars().take(200).collect()),
    });
    let mut lost = 0;
    t.calls = exact_calls(
        times.get("calls").and_then(Value::as_array),
        t.start_us,
        &mut lost,
    );
    if lost > 0
        && let Some(e) = t.exact.as_mut()
    {
        e.lost += lost;
    }
    Some(t)
}

/// The exact calls of an agent's reply: `[seq, parent, start, end,
/// thread, native id, label, function, module, file:line, origin,
/// raised]`, times in microseconds from the window's start (negative:
/// before it). Garbage is dropped; `["lost", n]` adds to `lost`; at most
/// [`crate::profile::timeline::MAX_EXACT_CALLS`].
fn exact_calls(v: Option<&Vec<Value>>, start_us: u64, lost: &mut u64) -> Vec<ExactCall> {
    let mut out = Vec::new();
    let at = |off: i64| -> u64 { (start_us as i64).saturating_add(off).max(0) as u64 };
    let text = |c: &Value, i: usize, max: usize| -> String {
        c.get(i)
            .and_then(Value::as_str)
            .map(|s| {
                s.chars()
                    .take(max)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect()
            })
            .unwrap_or_default()
    };
    for c in v.map(Vec::as_slice).unwrap_or_default() {
        if c.get(0).and_then(Value::as_str) == Some("lost") {
            *lost += c.get(1).and_then(Value::as_u64).unwrap_or(0);
            continue;
        }
        let (Some(seq), Some(start), Some(end)) = (
            c.get(0).and_then(Value::as_u64),
            c.get(2).and_then(Value::as_i64),
            c.get(3).and_then(Value::as_i64),
        ) else {
            continue;
        };
        if out.len() >= crate::profile::timeline::MAX_EXACT_CALLS {
            *lost += 1;
            continue;
        }
        let raw_label = text(c, 6, 400);
        let label = if raw_label.is_empty() {
            String::new()
        } else {
            match label_text(&raw_label) {
                Some(l) => l,
                // A name that may not be read: the call is not kept.
                None => continue,
            }
        };
        let start_us = at(start);
        out.push(ExactCall {
            seq,
            parent: c.get(1).and_then(Value::as_u64).unwrap_or(0),
            start_us,
            end_us: at(end).max(start_us),
            thread: text(c, 4, 200),
            native: c.get(5).and_then(Value::as_u64).unwrap_or(0),
            label,
            function: text(c, 7, 300),
            module: text(c, 8, 300),
            source: text(c, 9, 400),
            origin: Some(match c.get(10).and_then(Value::as_str) {
                Some("library") => CodeOrigin::Library,
                Some("stdlib") => CodeOrigin::Stdlib,
                Some("runtime") => CodeOrigin::Runtime,
                _ => CodeOrigin::App,
            }),
            raised: c
                .get(11)
                .and_then(Value::as_str)
                .filter(|r| !r.is_empty())
                .map(|r| r.chars().take(100).collect()),
        });
    }
    out
}

/// A local's name the agent may be asked to read: an identifier that
/// does not look like a secret (the redaction rules' words).
pub fn label_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && !crate::redact::is_sensitive_key(name)
}

/// A label as kept: `name=value` with a name that may be read, the value
/// at most 80 characters and printable.
fn label_text(text: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in text.split(", ") {
        let (name, value) = part.split_once('=')?;
        if !label_name_ok(name) {
            return None;
        }
        let value: String = value
            .chars()
            .take(80)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        parts.push(format!("{name}={value}"));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn frame_from(v: &Value) -> Frame {
    let s = |i: usize| v.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    let file = s(2);
    let module = module_name(&s(1), &file);
    let line = v.get(3).and_then(Value::as_u64);
    Frame {
        function: s(0),
        namespace: Some(package(CodeOrigin::parse(&s(4)), &file)),
        source: line.map(|l| format!("{file}:{l}")),
        module,
        missing_symbols: false,
    }
}

/// One agent's heap reply as a [`PyHeap`]. `None` when it is not one.
pub fn heap_from_agent(v: &Value) -> Option<PyHeap> {
    if v.get("t").and_then(Value::as_str) != Some("heap") {
        return None;
    }
    let u = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let sites = v
        .get("sites")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|s| {
                    let st = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    let file = st("file");
                    PyAllocSite {
                        function: st("function"),
                        module: module_name(&st("module"), &file),
                        line: s.get("line").and_then(Value::as_u64).unwrap_or(0) as u32,
                        origin: Some(CodeOrigin::parse(&st("origin"))),
                        bytes: s.get("size").and_then(Value::as_u64).unwrap_or(0),
                        count: s.get("count").and_then(Value::as_u64).unwrap_or(0),
                        bytes_diff: s.get("size_diff").and_then(Value::as_i64),
                        count_diff: s.get("count_diff").and_then(Value::as_i64),
                        stack: s
                            .get("stack")
                            .and_then(Value::as_array)
                            .map(|fs| fs.iter().map(frame_from).collect())
                            .unwrap_or_default(),
                        file,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Some(PyHeap {
        pid: u("pid") as u32,
        since_ms: v.get("since_ms").and_then(Value::as_u64),
        started_now: v
            .get("started_now")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        traced_bytes: u("traced_bytes"),
        peak_bytes: u("peak_bytes"),
        traced_count: u("traced_count"),
        overhead_bytes: u("overhead_bytes"),
        sites,
    })
}

/// The Python heap's sites as allocation sites, so the Allocation sites
/// view lists them too.
pub fn alloc_sites_from_heap(h: &PyHeap, ts_ms: Millis) -> AllocSites {
    let mut notes = vec![
        "Python allocations from tracemalloc (earwig's agent), by allocating line; \
         only memory allocated since tracing started is counted"
            .to_string(),
    ];
    if h.started_now {
        notes.push(
            "tracing started with this snapshot: poll again to see what the app allocates".into(),
        );
    }
    AllocSites {
        id: 0,
        pid: h.pid,
        ts_ms,
        source: ProfileSource::PythonAgent,
        total_count: h.traced_count,
        total_bytes: h.traced_bytes,
        sites: h
            .sites
            .iter()
            .map(|s| AllocSite {
                function: s.function.clone(),
                module: s.module.clone(),
                namespace: Some(package(s.origin.unwrap_or(CodeOrigin::Unknown), &s.file)),
                source: Some(s.source()),
                count: s.count,
                bytes: s.bytes,
                stack: s.stack.clone(),
            })
            .collect(),
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_python() {
        let p = |name: &str, path: Option<&str>| ProcessInfo {
            pid: 1,
            name: name.into(),
            command: String::new(),
            path: path.map(str::to_string),
        };
        assert!(is_python(&p("python3.13", None)));
        assert!(is_python(&p("Python", Some("/usr/bin/python3"))));
        assert!(!is_python(&p("node", Some("/usr/local/bin/node"))));
        let w = native_only_warning(&PySpy {
            path: Some("/x/py-spy".into()),
            root: false,
        });
        assert!(w.contains("restart it under earwig") && w.contains("earwig restart"));
    }

    fn reply() -> Value {
        json!({
            "t": "profile", "id": 1, "pid": 4242, "elapsed_ms": 1000, "interval_us": 5000,
            "frames": [
                ["run", "asyncio.runners", "asyncio/runners.py", 160, "stdlib", 195],
                ["health", "app.routes.health", "app/routes/health.py", 10, "app", 14],
                ["fib", "app.services.math", "app/services/math.py", 3, "app", 6],
                ["Router.__call__", "starlette.routing", "starlette/routing.py", 700, "library", 715],
                ["<module>", "__main__", "server.py", 1, "app", 50],
                ["Condition.wait", "threading", "threading.py", 300, "stdlib", 320]
            ],
            "stacks": [
                ["MainThread", [4, 0], 150],
                ["MainThread", [4, 0, 3, 1, 2], 40],
                ["MainThread", [4, 0, 3, 1, 2, 2], 10],
                ["worker", [5], 200]
            ]
        })
    }

    #[test]
    fn agent_stacks_become_a_profile() {
        let p = profile_from_agents(
            &[AgentProfile {
                pid: 4242,
                process: "python3.13".into(),
                reply: reply(),
            }],
            7,
        )
        .unwrap();
        assert_eq!(p.source, ProfileSource::PythonAgent);
        assert_eq!(p.sample_count, 400);
        assert_eq!(p.interval_us, 5000);
        assert_eq!(p.threads, 2);
        // Waiting: the uvloop-style run leaf and the condition wait.
        assert_eq!(p.waiting_samples, 350);
        let fib = p.functions.iter().find(|f| f.function == "fib").unwrap();
        assert_eq!(fib.module, "app.services.math");
        assert_eq!(fib.origin, Some(CodeOrigin::App));
        assert_eq!(fib.self_samples, 50);
        // Recursion counted once toward total.
        assert_eq!(fib.total_samples, 50);
        assert_eq!(fib.source.as_deref(), Some("app/services/math.py:6"));
        let health = p.functions.iter().find(|f| f.function == "health").unwrap();
        assert_eq!(health.total_samples, 50);
        assert_eq!(health.self_samples, 0);
        let main = p
            .functions
            .iter()
            .find(|f| f.function == "<module>")
            .unwrap();
        assert_eq!(main.module, "server", "__main__ is named after the script");
        // Modules by package: your code vs libraries vs stdlib.
        let yours = p.modules.iter().find(|m| m.name == "your code").unwrap();
        assert_eq!(yours.self_samples, 50);
        assert!(p.modules.iter().any(|m| m.name == "starlette"));
        assert!(p.modules.iter().any(|m| m.name == "stdlib"));
        let tree = p.call_tree.unwrap();
        assert_eq!(tree.samples, 400);
        assert!(tree.children.iter().all(|t| t.thread));
    }

    #[test]
    fn agent_times_become_a_timeline_and_garbage_is_dropped() {
        let mut v = reply();
        v["times"] = json!({
            "start_us": 1_700_000_000_000_000u64, "span_us": 1_000_000, "cut": false,
            // Round 0 saw stacks 0 and 3; round 1 an index out of range
            // and a non-number; a time that is not a number is skipped.
            "at": [0, 5000, "x"],
            "ids": [[0, 3], [99, "y", 1], [2]]
        });
        let p = profile_from_agents(
            &[AgentProfile {
                pid: 4242,
                process: "python3.13".into(),
                reply: v,
            }],
            7,
        )
        .unwrap();
        assert_eq!(p.timelines.len(), 1);
        let t = &p.timelines[0];
        assert_eq!((t.pid, t.source), (4242, ProfileSource::PythonAgent));
        assert_eq!(t.process, "python3.13 (pid 4242)");
        assert_eq!(t.at_us, [0, 0, 5000]);
        assert_eq!(t.stack, [0, 3, 1]);
        assert_eq!(t.stacks[3].thread, "worker");
        let leaf = *t.stacks[3].frames.last().unwrap() as usize;
        assert!(t.frames[leaf].waiting, "Condition.wait");
        assert_eq!(t.stacks[1].frames.len(), 5);
        assert_eq!(t.frames[2].function, "fib");
        assert_eq!(t.frames[2].origin, Some(CodeOrigin::App));
        // An older agent: no frame identity, no collections.
        assert!(t.fresh.is_empty() && t.gc.is_empty());
        // A newer one: per sample where the new frames start, and the
        // collections (garbage skipped).
        let mut v = reply();
        v["times"] = json!({
            "start_us": 1_700_000_000_000_000u64, "span_us": 1_000_000, "cut": false,
            "at": [0, 5000],
            "ids": [[0, 3], [99, 1]],
            "fresh": [[65535, 2], [7, 0]],
            "labels": [[0, 1, 2, "node_id=n2"], [1, 0, 1, "api_token=x"], ["x"]],
            "gc": [[100, 2100, 0, 42], [3000, 2000, 2, 7], ["x"], [4000]]
        });
        let p = profile_from_agents(
            &[AgentProfile {
                pid: 4242,
                process: "python3.13".into(),
                reply: v,
            }],
            7,
        )
        .unwrap();
        let t = &p.timelines[0];
        assert_eq!(t.stack, [0, 3, 1]);
        assert_eq!(
            t.fresh,
            [65535, 2, 0],
            "the dropped id's entry goes with it"
        );
        assert_eq!(
            t.labels
                .iter()
                .map(|l| (l.sample, l.depth, l.text.as_str()))
                .collect::<Vec<_>>(),
            [(1, 2, "node_id=n2")],
            "a secret-looking name and a bad entry are dropped"
        );
        assert_eq!(t.gc.len(), 3);
        assert_eq!(
            (t.gc[0].at_us, t.gc[0].end_us, t.gc[0].collected),
            (100, 2100, 42)
        );
        assert_eq!(t.gc[1].end_us, 3000, "an end before its start is its start");
        assert_eq!(t.gc[1].generation, 2);
        assert_eq!((t.gc[2].at_us, t.gc[2].end_us), (4000, 4000));
        // A reply without times has no timeline (older agents, `sample`).
        let p = profile_from_agents(
            &[AgentProfile {
                pid: 1,
                process: "python3".into(),
                reply: reply(),
            }],
            7,
        )
        .unwrap();
        assert!(p.timelines.is_empty());
    }

    fn with_calls(calls: Value, exact: Value) -> SampleTimeline {
        let mut v = reply();
        v["times"] = json!({
            "start_us": 1_700_000_000_000_000u64, "span_us": 1_000_000, "cut": false,
            "at": [0], "ids": [[0]],
            "threads": [["worker", 77], ["MainThread", 0], ["x"]],
            "exact": exact,
            "calls": calls,
        });
        let p = profile_from_agents(
            &[AgentProfile {
                pid: 4242,
                process: "python3.13".into(),
                reply: v,
            }],
            7,
        )
        .unwrap();
        p.timelines.into_iter().next().unwrap()
    }

    #[test]
    fn exact_calls_become_absolute_times_and_garbage_is_dropped() {
        let t = with_calls(
            json!([
                // Began 2 ms before the window, ended inside it.
                [
                    1,
                    0,
                    -2000,
                    3000,
                    "worker",
                    77,
                    "node_id=agentExecutor_react0001",
                    "call_node.<locals>.run",
                    "app.services.flow_graph",
                    "flow_graph.py:41",
                    "app",
                    null
                ],
                [
                    2,
                    1,
                    3500,
                    9000,
                    "worker",
                    77,
                    "node_id=boom",
                    "run",
                    "m",
                    "m.py:1",
                    "library",
                    "ValueError"
                ],
                // A secret-looking name: not kept.
                [
                    3,
                    0,
                    0,
                    10,
                    "worker",
                    77,
                    "api_token=sekrit",
                    "run",
                    "m",
                    "m.py:1",
                    "app",
                    null
                ],
                // A step function named up front, no label.
                [
                    4, 0, 10, 20, "worker", 77, "", "run", "m", "m.py:1", "app", null
                ],
                // Garbage.
                ["x"],
                [5, 0, "a", 1],
                7,
                ["lost", 12]
            ]),
            json!({"on": true, "functions": 2, "lost": 3, "first_seen": false}),
        );
        let start = 1_700_000_000_000_000u64;
        assert_eq!(t.threads, [("worker".to_string(), 77)]);
        let e = t.exact.as_ref().unwrap();
        assert!(e.on && !e.first_seen);
        assert_eq!(e.lost, 15, "the agent's count and the reply's entry");
        assert_eq!(t.calls.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2, 4]);
        let c = &t.calls[0];
        assert_eq!((c.start_us, c.end_us), (start - 2000, start + 3000));
        assert_eq!(c.name(), "agentExecutor_react0001");
        assert_eq!(c.us(), 5000);
        assert_eq!(c.origin, Some(CodeOrigin::App));
        assert_eq!(t.calls[1].raised.as_deref(), Some("ValueError"));
        assert_eq!(t.calls[1].parent, 1);
        assert_eq!(t.calls[2].name(), "run");
        assert!(t.heap_bytes() > 3 * std::mem::size_of::<ExactCall>());
        // Off, and why.
        let t = with_calls(
            json!([]),
            json!({"on": false, "why": "Python 3.11 has no sys.monitoring"}),
        );
        assert_eq!(
            t.exact.unwrap().why.as_deref(),
            Some("Python 3.11 has no sys.monitoring")
        );
    }

    #[test]
    fn exact_calls_are_bounded() {
        let many: Vec<Value> = (0..crate::profile::timeline::MAX_EXACT_CALLS as u64 + 50)
            .map(|i| {
                json!([
                    i + 1,
                    0,
                    i,
                    i + 1,
                    "w",
                    1,
                    "node_id=n",
                    "run",
                    "m",
                    "m.py:1",
                    "app",
                    null
                ])
            })
            .collect();
        let t = with_calls(Value::Array(many), json!({"on": true}));
        assert_eq!(t.calls.len(), crate::profile::timeline::MAX_EXACT_CALLS);
        assert_eq!(t.exact.unwrap().lost, 50);
    }

    #[test]
    fn several_processes_and_garbage() {
        let a = AgentProfile {
            pid: 1,
            process: "python3".into(),
            reply: reply(),
        };
        let b = AgentProfile {
            pid: 2,
            process: "python3".into(),
            reply: json!({"frames": [[1, 2]], "stacks": [["x", ["a", 99], 3], "junk", ["y"]]}),
        };
        let p = profile_from_agents(&[a, b], 0).unwrap();
        assert!(p.process.unwrap().contains("2 Python processes"));
        let tree = p.call_tree.unwrap();
        assert!(
            tree.children
                .iter()
                .any(|t| t.function == "MainThread (pid 1)")
        );
        assert_eq!(tree.samples, 403);
        assert!(profile_from_agents(&[], 0).is_err());
    }

    #[test]
    fn heap_reply_becomes_py_heap_and_alloc_sites() {
        let v = json!({
            "t": "heap", "pid": 9, "since_ms": 100, "started_now": false,
            "traced_bytes": 5000, "peak_bytes": 9000, "traced_count": 40, "overhead_bytes": 100,
            "sites": [{
                "function": "ItemStore.put", "module": "app.services.item_store",
                "file": "app/services/item_store.py", "line": 21, "origin": "app",
                "size": 4096, "count": 10, "size_diff": 2048, "count_diff": 5,
                "stack": [["<module>", "__main__", "server.py", 50, "app"],
                          ["ItemStore.put", "app.services.item_store", "app/services/item_store.py", 21, "app"]]
            }]
        });
        let h = heap_from_agent(&v).unwrap();
        assert_eq!(h.traced_bytes, 5000);
        let s = &h.sites[0];
        assert_eq!(s.source(), "app/services/item_store.py:21");
        assert_eq!((s.bytes_diff, s.count_diff), (Some(2048), Some(5)));
        assert_eq!(s.origin, Some(CodeOrigin::App));
        assert_eq!(s.stack[0].module, "server");
        let a = alloc_sites_from_heap(&h, 1);
        assert_eq!(a.source, ProfileSource::PythonAgent);
        assert_eq!(a.sites[0].namespace.as_deref(), Some("your code"));
        assert!(heap_from_agent(&json!({"t": "profile"})).is_none());
    }
}
