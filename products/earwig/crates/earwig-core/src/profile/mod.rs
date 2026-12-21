//! Profiling: where a process spends its time, and what its heap holds.
//!
//! Everything here is **sampled**, not traced. Function time comes from
//! stack snapshots (macOS `sample` every millisecond, or V8's sampler for
//! Node), so very short functions can be missed and times are estimates
//! (samples × interval). Exact per-call tracing needs dtrace, which SIP
//! restricts; earwig does not do it.
//!
//! - [`capture`]: one profiling window as a [`ProfileSample`]: time per
//!   function, per module and per image, and a call tree.
//! - [`heap_snapshot`]: live heap totals, by type and size class
//!   (`heap`, `vmmap --summary`); poll it to chart growth with
//!   [`heap_growth`].
//! - [`leaks`]: unreachable blocks (`leaks`), on demand.
//! - [`alloc_sites`]: which code holds live memory (`malloc_history`),
//!   for processes started with MallocStackLogging
//!   (`earwig run --malloc-stacks`).
//! - [`flame_layout`]: flame graph geometry for any UI.
//!
//! The parsers ([`sample`], [`heap`], [`node`]) are public and never
//! panic on unexpected input; [`crate::Session`] runs all of this on its
//! own threads (see [`crate::Session::start_profile`]).
//!
//! These tools work on processes this user owns, without root, but not
//! on hardened or system binaries. `sample`, `heap`, `vmmap` and `leaks`
//! pause the target briefly while they read it.

pub mod callpath;
pub mod flame;
pub mod header;
pub mod heap;
pub mod node;
pub mod python;
pub mod sample;
pub mod symbols;
pub mod timeline;
pub mod tree;
mod ws;

use std::time::{Duration, Instant};

pub use flame::{FlameRect, busy_only, flame_layout, rows as flame_rows, subtree};
pub use heap::{HeapGrowth, HeapPoint, heap_growth};

use crate::model::{AllocSites, HeapSnapshot, LeakReport, ProfileSample, now_ms};
use crate::platform::{self, ToolGuard};

/// Which profiler to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Runtime {
    /// Node's inspector when the target is Node with its inspector open,
    /// `sample` otherwise.
    #[default]
    Auto,
    /// Always `sample` (native frames; for Node and Python these are the
    /// runtime's C/C++ frames).
    Native,
    /// Node's inspector, or an error.
    Node,
}

/// One profiling window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileRequest {
    /// Length of each window (whole seconds for `sample`).
    pub duration: Duration,
    /// Time between samples (at least 1 ms for `sample`).
    pub interval: Duration,
    /// Capture window after window until stopped.
    pub repeat: bool,
    pub runtime: Runtime,
}

impl Default for ProfileRequest {
    fn default() -> Self {
        ProfileRequest {
            duration: Duration::from_secs(3),
            interval: Duration::from_millis(1),
            repeat: false,
            runtime: Runtime::Auto,
        }
    }
}

/// Default time between heap snapshots: each one pauses the target for a
/// moment, so this is deliberately slow.
pub const DEFAULT_HEAP_EVERY: Duration = Duration::from_secs(10);
/// Heap polling is never faster than this.
pub const MIN_HEAP_EVERY: Duration = Duration::from_secs(1);

fn mark_partial(p: &mut ProfileSample, pid: u32) {
    if !platform::is_alive(pid) {
        p.partial = true;
        p.warnings
            .push("the process exited during this window; it covers only the time before".into());
    }
}

/// Sample `pid` with macOS `sample`.
pub fn sample_native(
    pid: u32,
    duration: Duration,
    interval: Duration,
    guard: &ToolGuard,
) -> Result<ProfileSample, String> {
    let secs = duration.as_secs_f64().ceil().max(1.0) as u32;
    let interval_ms = (interval.as_millis() as u32).max(1);
    let ts = now_ms();
    let started = Instant::now();
    let text = platform::sample_report(pid, secs, interval_ms, guard)?;
    // `sample` stops early when the process exits.
    let window_ms = if platform::is_alive(pid) {
        u64::from(secs) * 1000
    } else {
        (started.elapsed().as_millis() as u64).min(u64::from(secs) * 1000)
    };
    let mut p =
        sample::profile_from_sample(&text, pid, u64::from(interval_ms) * 1000, ts, window_ms)?;
    mark_partial(&mut p, pid);
    Ok(p)
}

/// Profile `pid` for one window. `hint_ports` are Node inspector ports
/// seen in the process's output (see [`node::ports_from_log`]).
pub fn capture(
    pid: u32,
    req: &ProfileRequest,
    hint_ports: &[u16],
    guard: &ToolGuard,
) -> Result<ProfileSample, String> {
    let info = platform::process_info(pid);
    let node_target = info.as_ref().is_some_and(node::is_node)
        || (req.runtime != Runtime::Native
            && platform::descendants(pid)
                .into_iter()
                .filter_map(platform::process_info)
                .any(|p| node::is_node(&p)));
    let mut warnings = Vec::new();
    if req.runtime != Runtime::Native && node_target {
        match node::find_inspector(pid, hint_ports) {
            Some(insp) => {
                let mut p = node::cpu_profile(
                    &insp,
                    req.duration,
                    (req.interval.as_micros() as u64).max(100),
                    guard,
                )?;
                mark_partial(&mut p, pid);
                if insp.pid != pid {
                    p.warnings.push(format!(
                        "profiled node child process {} (its inspector), not pid {pid}",
                        insp.pid
                    ));
                }
                return Ok(p);
            }
            None if req.runtime == Runtime::Node => {
                return Err("no Node inspector found: start node with --inspect, or under `earwig run --node-inspect`".into());
            }
            None => warnings.push(
                "Node process without a known inspector port: these are V8/C++ frames from `sample`. \
                 Start node with --inspect (or under `earwig run --node-inspect`) for JavaScript functions."
                    .to_string(),
            ),
        }
    } else if req.runtime == Runtime::Node {
        return Err(format!("pid {pid} is not a Node process"));
    }
    if req.runtime != Runtime::Native && info.as_ref().is_some_and(python::is_python) {
        warnings.push(python::native_only_warning(&python::detect()));
    }
    let mut p = sample_native(pid, req.duration, req.interval, guard)?;
    p.warnings.extend(warnings);
    Ok(p)
}

/// One heap snapshot: `heap` (totals, types, size classes), plus `vmmap
/// --summary` (zones, regions) when `with_vmmap`, plus the JS heap when a
/// Node inspector is given.
pub fn heap_snapshot(
    pid: u32,
    with_vmmap: bool,
    inspector: Option<&node::Inspector>,
    guard: &ToolGuard,
) -> Result<HeapSnapshot, String> {
    let ts = now_ms();
    let heap_text = platform::heap_report(pid, guard);
    let vm_text = if with_vmmap {
        Some(platform::vmmap_summary(pid, guard))
    } else {
        None
    };
    let h = heap_text.as_ref().ok().map(|t| heap::parse_heap(t));
    let v = vm_text
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|t| heap::parse_vmmap(t));
    if h.is_none() && v.is_none() {
        return Err(match heap_text {
            Err(e) => e,
            Ok(_) => "heap printed nothing usable".into(),
        });
    }
    let mut s = heap::snapshot_from_reports(pid, ts, h.as_ref(), v.as_ref());
    if let Err(e) = &heap_text {
        s.notes.push(format!("heap failed: {e}"));
    }
    if let Some(insp) = inspector {
        match node::js_heap(insp, guard) {
            Ok(j) => s.js_heap = Some(j),
            Err(e) => s.notes.push(format!("JS heap unavailable: {e}")),
        }
    }
    Ok(s)
}

/// Run `leaks` once.
pub fn leaks(pid: u32, guard: &ToolGuard) -> Result<LeakReport, String> {
    let ts = now_ms();
    let text = platform::leaks_report(pid, guard)?;
    Ok(heap::parse_leaks(&text, pid, ts))
}

/// Allocation sites of live memory. Needs MallocStackLogging in the
/// target; the error says how to get it.
pub fn alloc_sites(pid: u32, guard: &ToolGuard) -> Result<AllocSites, String> {
    let ts = now_ms();
    match platform::malloc_history_tree(pid, guard) {
        Ok(text) => heap::alloc_sites_from_malloc_history(&text, pid, ts),
        Err(e) if e.contains("no stack logs") => heap::alloc_sites_from_malloc_history(&e, pid, ts),
        Err(e) => Err(e),
    }
}
