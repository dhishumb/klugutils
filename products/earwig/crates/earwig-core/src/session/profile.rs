//! Profiling threads of a session: sampling windows, heap polling, leak
//! checks and allocation sites. Every tool runs under a [`ToolGuard`] the
//! session cancels when it stops, so no `sample` or `heap` outlives it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::hub::Hub;
use crate::event::{Event, NoticeLevel};
use crate::inproc::agent::AgentServer;
use crate::model::{HeapSnapshot, LogRecord, ProfileSample, ProfileSource, now_ms};
use crate::platform::{self, ToolGuard};
use crate::profile::python::{
    AgentProfile, MIN_INTERVAL_MS, alloc_sites_from_heap, heap_from_agent, profile_from_agents,
};
use crate::profile::{self, ProfileRequest, Runtime, node};

/// The session's connected Python agents, if any.
fn python_agents(hub: &Hub) -> Option<Arc<AgentServer>> {
    hub.agent_server().filter(|a| !a.agents().is_empty())
}

/// Is a Python agent expected (a launched program, not yet connected)?
fn python_pending(hub: &Hub) -> bool {
    hub.lock()
        .in_process
        .as_ref()
        .is_some_and(|s| s.python.state == crate::event::ProbeState::Waiting)
}

/// One profiling window from the Python agents.
fn python_window(
    agents: &AgentServer,
    req: &ProfileRequest,
    labels: &[String],
    functions: &[String],
) -> Result<ProfileSample, String> {
    let interval_ms = (req.interval.as_millis() as u64).max(MIN_INTERVAL_MS);
    let seconds = req.duration.as_secs_f64().max(0.1);
    let ts = now_ms();
    let replies = agents.request_all(
        |id| {
            let mut v = json!({"t": "profile", "id": id, "interval_ms": interval_ms, "seconds": seconds, "times": true});
            // The calls these name are timed exactly (Python 3.12+).
            // None named: earwig's own id-like names, and a function is a
            // step only when the app calls it with two different values.
            if labels.is_empty() {
                v["labels"] = json!(crate::profile::python::AUTO_STEP_LABELS);
                v["auto_labels"] = json!(true);
            } else {
                v["labels"] = json!(labels);
            }
            if !functions.is_empty() {
                v["step_functions"] = json!(functions);
            }
            v
        },
        req.duration + Duration::from_secs(15),
    );
    let mut ok = Vec::new();
    let mut errors = Vec::new();
    for (hello, r) in replies {
        match r {
            Ok(v) => ok.push(AgentProfile {
                pid: hello.pid,
                process: super::inproc::agent_label(&hello),
                reply: v,
            }),
            Err(e) => errors.push(format!("pid {}: {e}", hello.pid)),
        }
    }
    if ok.is_empty() {
        return Err(if errors.is_empty() {
            "no Python process answered".into()
        } else {
            errors.join("; ")
        });
    }
    let mut p = profile_from_agents(&ok, ts)?;
    for e in errors {
        p.warnings
            .push(format!("a Python process did not answer: {e}"));
    }
    Ok(p)
}

/// One heap snapshot from the Python agents: tracemalloc's view, plus the
/// native heap of the busiest Python process. `one_off`: tracing is
/// started for this snapshot only (no heap polling).
fn python_heap(hub: &Hub, agents: &AgentServer, guard: &ToolGuard, one_off: bool) -> bool {
    let replies = agents.request_all(
        |id| {
            // When tracing starts with this snapshot, let the program
            // run a moment first, or there is nothing to see.
            let mut v = json!({
                "t": "heap", "id": id, "top": 40, "frames": 10,
                "wait_ms": if one_off { 2000 } else { 1000 },
            });
            if one_off {
                v["stop_after"] = json!(true);
            }
            v
        },
        Duration::from_secs(60),
    );
    let mut best = None;
    let mut errors = Vec::new();
    for (hello, r) in replies {
        match r.map(|v| heap_from_agent(&v)) {
            Ok(Some(h)) => {
                if best
                    .as_ref()
                    .is_none_or(|b: &crate::model::PyHeap| h.traced_bytes > b.traced_bytes)
                {
                    best = Some(h);
                }
            }
            Ok(None) => errors.push(format!("pid {}: not a heap reply", hello.pid)),
            Err(e) => errors.push(format!("pid {}: {e}", hello.pid)),
        }
    }
    let Some(py) = best else {
        if !guard.is_cancelled() && !gone(hub) {
            hub.notice(
                NoticeLevel::Warn,
                format!("Python heap snapshot failed: {}", errors.join("; ")),
            );
        }
        return false;
    };
    let pid = if py.pid == 0 { hub.pid } else { py.pid };
    // Not the native heap tool: it pauses the program for seconds on
    // each poll, and its view of a Python process is the interpreter's.
    let _ = guard;
    let mut snap = HeapSnapshot {
        pid,
        ts_ms: now_ms(),
        physical_footprint: platform::resources(pid).and_then(|r| r.footprint_bytes),
        malloc_bytes: None,
        malloc_count: None,
        by_type: Vec::new(),
        id: 0,
        source: ProfileSource::PythonAgent,
        footprint_peak: None,
        size_classes: Vec::new(),
        zones: Vec::new(),
        regions: Vec::new(),
        js_heap: None,
        python: None,
        notes: Vec::new(),
    };
    if py.started_now {
        snap.notes.push(if one_off {
            "Python heap: tracemalloc ran for 2 s for this snapshot (only what was allocated then and is still alive is counted)".into()
        } else {
            "Python heap: tracemalloc started 1 s before this snapshot (only what was allocated since and is still alive is counted); later snapshots show what the app allocates and keeps".into()
        });
    }
    let mut sites = alloc_sites_from_heap(&py, snap.ts_ms);
    snap.python = Some(py);
    snap.id = hub.next_id();
    hub.emit(Event::HeapSnapshot(Box::new(snap)));
    sites.id = hub.next_id();
    hub.emit(Event::AllocSites(Box::new(sites)));
    true
}

/// Inspector ports node printed to the session's logs.
fn hint_ports(hub: &Hub) -> Vec<u16> {
    inspector_ports(hub)
}

/// The Node inspector ports printed to the session's logs (not the app's
/// own ports: the overview skips them when it looks for the app).
pub(super) fn inspector_ports(hub: &Hub) -> Vec<u16> {
    let g = hub.lock();
    let lines: Vec<String> = g
        .logs
        .rows()
        .iter()
        .filter(|l: &&LogRecord| l.raw.contains("Debugger listening on ws://"))
        .map(|l| l.raw.clone())
        .collect();
    node::ports_from_log(&lines)
}

/// Sleep up to `d`; false when the work should end (cancelled, session
/// stopping, process gone).
fn wait(hub: &Hub, guard: &ToolGuard, d: Duration) -> bool {
    let end = Instant::now() + d;
    loop {
        if guard.is_cancelled()
            || hub.stopping()
            || hub.has_pending_exit()
            || !platform::is_alive(hub.pid)
        {
            return false;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

fn gone(hub: &Hub) -> bool {
    hub.stopping() || hub.exited() || !platform::is_alive(hub.pid)
}

/// Start sampling windows (one, or repeated). Replaces running sampling.
pub(crate) fn start_sampling(hub: &Arc<Hub>, req: ProfileRequest) -> Result<(), String> {
    if gone(hub) {
        return Err("the process is not running".into());
    }
    let guard = hub.new_guard();
    if let Some(old) = hub.profile_ctl().sampler.replace(Arc::clone(&guard)) {
        old.cancel();
    }
    let h = Arc::clone(hub);
    hub.spawn_worker("earwig-sample", move || {
        // earwig opened node's inspector: give node a moment to print its
        // port, or the first window would be native frames only. Not in a
        // program with its Python agent in and no node in it (the Run box
        // opens the inspector for every program: the 5 s would cost a
        // Python program its first call after p).
        let inspect = h.profile_ctl().node_inspect;
        if inspect && req.runtime != profile::Runtime::Native {
            let until = Instant::now() + Duration::from_secs(5);
            let mut looked: Option<(Instant, bool)> = None;
            while hint_ports(&h).is_empty()
                && Instant::now() < until
                && wait(&h, &guard, Duration::from_millis(100))
            {
                if python_agents(&h).is_some() {
                    let node = match looked {
                        Some((t, n)) if t.elapsed() < Duration::from_millis(500) => n,
                        _ => node::has_node(h.pid),
                    };
                    looked = Some((Instant::now(), node));
                    if !node {
                        break;
                    }
                }
            }
        }
        // Likewise a Python program earwig started: its agent connects
        // once the interpreter is up (after `uv run` resolves, say). Not
        // when a node's inspector is open already: in a Node program the
        // agent never comes, and the wait would last its whole grace
        // (8 s) with no window.
        if req.runtime != profile::Runtime::Native {
            let mut looked: Option<Instant> = None;
            while python_pending(&h)
                && python_agents(&h).is_none()
                && wait(&h, &guard, Duration::from_millis(100))
            {
                if looked.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
                    looked = Some(Instant::now());
                    if !node::find_inspectors(h.pid, &hint_ports(&h), &[]).is_empty() {
                        break;
                    }
                }
            }
        }
        let mut known: Vec<node::Inspector> = Vec::new();
        let mut failed: Vec<u32> = Vec::new();
        loop {
            if guard.is_cancelled() || h.stopping() {
                break;
            }
            let ports = hint_ports(&h);
            // Every process with a timed profiler, side by side in one
            // window: the Python agents, and each node whose inspector
            // is open. Otherwise one window of `sample` (or the Node
            // error when asked for Node only).
            let agents = python_agents(&h).filter(|_| req.runtime == Runtime::Auto);
            if req.runtime != Runtime::Native {
                known = node::find_inspectors(h.pid, &ports, &known);
            }
            let results: Vec<(u32, Result<ProfileSample, String>)> =
                if agents.is_none() && known.is_empty() {
                    vec![(h.pid, profile::capture(h.pid, &req, &ports, &guard))]
                } else {
                    timed_windows(&h, agents.as_deref(), &known, &req, &guard)
                };
            let mut any = false;
            for (pid, r) in results {
                match r {
                    Ok(mut p) => {
                        any = true;
                        failed.retain(|f| *f != pid);
                        p.id = h.next_id();
                        h.emit(Event::ProfileSample(Box::new(p)));
                    }
                    Err(e) => {
                        // Said once per process, not every window.
                        if !guard.is_cancelled()
                            && !h.stopping()
                            && platform::is_alive(h.pid)
                            && !failed.contains(&pid)
                        {
                            h.notice(NoticeLevel::Warn, format!("profiling failed: {e}"));
                        }
                        if !failed.contains(&pid) {
                            failed.push(pid);
                        }
                    }
                }
            }
            if !any || !req.repeat || !wait(&h, &guard, Duration::ZERO) {
                break;
            }
        }
        let mut ctl = h.profile_ctl();
        if ctl.sampler.as_ref().is_some_and(|g| Arc::ptr_eq(g, &guard)) {
            ctl.sampler = None;
        }
    });
    Ok(())
}

/// One window of every timed profiler at once: each node's inspector on
/// its own thread, the Python agents on this one, so a mixed app's
/// processes are sampled over the same stretch of time. Each result
/// names the process it is for (the agents' under the session's pid).
fn timed_windows(
    h: &Hub,
    agents: Option<&AgentServer>,
    inspectors: &[node::Inspector],
    req: &ProfileRequest,
    guard: &ToolGuard,
) -> Vec<(u32, Result<ProfileSample, String>)> {
    let interval_us = (req.interval.as_micros() as u64).max(100);
    std::thread::scope(|s| {
        let nodes: Vec<_> = inspectors
            .iter()
            .map(|insp| {
                let handle = std::thread::Builder::new()
                    .name("earwig-sample-node".into())
                    .spawn_scoped(s, move || {
                        let mut p = node::cpu_profile(insp, req.duration, interval_us, guard)?;
                        if !platform::is_alive(insp.pid) {
                            p.partial = true;
                            p.warnings.push(
                                "the process exited during this window; it covers only the \
                                 time before"
                                    .into(),
                            );
                        }
                        Ok(p)
                    });
                (insp.pid, handle)
            })
            .collect();
        let mut out = Vec::new();
        if let Some(a) = agents {
            let (labels, functions) = {
                let g = h.lock();
                (g.step_labels.clone(), g.step_functions.clone())
            };
            out.push((h.pid, python_window(a, req, &labels, &functions)));
        }
        for (pid, handle) in nodes {
            let r = match handle {
                Ok(j) => j
                    .join()
                    .unwrap_or_else(|_| Err("the Node profiler stopped unexpectedly".into())),
                Err(e) => Err(format!("cannot start a thread: {e}")),
            };
            out.push((pid, r));
        }
        out
    })
}

pub(crate) fn stop_sampling(hub: &Hub) {
    if let Some(g) = hub.profile_ctl().sampler.take() {
        g.cancel();
    }
    // Step calls are timed exactly only while profiling: off now (the
    // agent answers once its window in flight ends; it also lets go by
    // itself when no window comes for a moment).
    if let Some(a) = python_agents(hub) {
        std::thread::spawn(move || {
            let _ = a.request_all(
                |id| json!({"t": "exact_off", "id": id}),
                Duration::from_secs(30),
            );
        });
    }
}

/// Take one heap snapshot (and allocation sites when the process has
/// MallocStackLogging) and emit them.
fn heap_once(hub: &Hub, guard: &ToolGuard, inspector: &mut Option<node::Inspector>, one_off: bool) {
    if let Some(a) = python_agents(hub) {
        python_heap(hub, &a, guard, one_off);
        return;
    }
    let info = platform::process_info(hub.pid);
    // Node prints its inspector port after start: look until found.
    if inspector.is_none() && info.as_ref().is_some_and(node::is_node) {
        *inspector = node::find_inspector(hub.pid, &hint_ports(hub));
    }
    match profile::heap_snapshot(hub.pid, true, inspector.as_ref(), guard) {
        Ok(mut s) => {
            s.id = hub.next_id();
            hub.emit(Event::HeapSnapshot(Box::new(s)));
        }
        Err(e) => {
            if !guard.is_cancelled() && !gone(hub) {
                hub.notice(NoticeLevel::Warn, format!("heap snapshot failed: {e}"));
            }
            return;
        }
    }
    let malloc_stacks = hub.profile_ctl().malloc_stacks;
    if malloc_stacks && let Ok(mut a) = profile::alloc_sites(hub.pid, guard) {
        a.id = hub.next_id();
        hub.emit(Event::AllocSites(Box::new(a)));
    }
}

/// Poll the heap every `every` until stopped.
pub(crate) fn start_heap(hub: &Arc<Hub>, every: Duration) -> Result<(), String> {
    if gone(hub) {
        return Err("the process is not running".into());
    }
    let every = every.max(profile::MIN_HEAP_EVERY);
    let guard = hub.new_guard();
    if let Some(old) = hub.profile_ctl().heap.replace(Arc::clone(&guard)) {
        old.cancel();
    }
    let h = Arc::clone(hub);
    hub.spawn_worker("earwig-heap", move || {
        let mut inspector = None;
        // A Python program earwig started: its agent's view, once it
        // connects.
        while python_pending(&h)
            && python_agents(&h).is_none()
            && wait(&h, &guard, Duration::from_millis(100))
        {}
        while !guard.is_cancelled() && !gone(&h) {
            let started = Instant::now();
            heap_once(&h, &guard, &mut inspector, false);
            if !wait(&h, &guard, every.saturating_sub(started.elapsed())) {
                break;
            }
        }
        let mut ctl = h.profile_ctl();
        if ctl.heap.as_ref().is_some_and(|g| Arc::ptr_eq(g, &guard)) {
            ctl.heap = None;
        }
    });
    Ok(())
}

pub(crate) fn stop_heap(hub: &Hub) {
    if let Some(g) = hub.profile_ctl().heap.take() {
        g.cancel();
    }
    // tracemalloc slows every allocation: off when not polling.
    if let Some(a) = python_agents(hub) {
        std::thread::spawn(move || {
            let _ = a.request_all(
                |id| json!({"t": "heap_stop", "id": id}),
                Duration::from_secs(5),
            );
        });
    }
}

/// One heap snapshot now, on a thread.
pub(crate) fn snapshot_heap(hub: &Arc<Hub>) -> Result<(), String> {
    if gone(hub) {
        return Err("the process is not running".into());
    }
    let guard = hub.new_guard();
    let h = Arc::clone(hub);
    hub.spawn_worker("earwig-heap1", move || {
        let mut inspector = None;
        let polling = h.profile_ctl().heap.is_some();
        heap_once(&h, &guard, &mut inspector, !polling);
    });
    Ok(())
}

/// Run `leaks` once, on a thread.
pub(crate) fn check_leaks(hub: &Arc<Hub>) -> Result<(), String> {
    if gone(hub) {
        return Err("the process is not running".into());
    }
    {
        let mut ctl = hub.profile_ctl();
        if ctl.leaks_running {
            return Ok(());
        }
        ctl.leaks_running = true;
    }
    let guard = hub.new_guard();
    let h = Arc::clone(hub);
    hub.spawn_worker("earwig-leaks", move || {
        match profile::leaks(h.pid, &guard) {
            Ok(mut r) => {
                r.id = h.next_id();
                h.emit(Event::Leaks(Box::new(r)));
            }
            Err(e) if !guard.is_cancelled() => {
                h.notice(NoticeLevel::Warn, format!("leak check failed: {e}"))
            }
            Err(_) => {}
        }
        h.profile_ctl().leaks_running = false;
    });
    Ok(())
}

/// Collect allocation sites once, on a thread.
pub(crate) fn collect_alloc_sites(hub: &Arc<Hub>) -> Result<(), String> {
    if gone(hub) {
        return Err("the process is not running".into());
    }
    {
        let mut ctl = hub.profile_ctl();
        if ctl.alloc_running {
            return Ok(());
        }
        ctl.alloc_running = true;
    }
    let guard = hub.new_guard();
    let h = Arc::clone(hub);
    hub.spawn_worker("earwig-alloc", move || {
        // Python: tracemalloc's sites (no MallocStackLogging needed).
        if let Some(a) = python_agents(&h) {
            let polling = h.profile_ctl().heap.is_some();
            python_heap(&h, &a, &guard, !polling);
            h.profile_ctl().alloc_running = false;
            return;
        }
        match profile::alloc_sites(h.pid, &guard) {
            Ok(mut a) => {
                a.id = h.next_id();
                h.emit(Event::AllocSites(Box::new(a)));
            }
            Err(e) if !guard.is_cancelled() => h.notice(NoticeLevel::Warn, e),
            Err(_) => {}
        }
        h.profile_ctl().alloc_running = false;
    });
    Ok(())
}
