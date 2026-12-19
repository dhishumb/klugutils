//! Profiling threads of a session: sampling windows, heap polling, leak
//! checks and allocation sites. Every tool runs under a [`ToolGuard`] the
//! session cancels when it stops, so no `sample` or `heap` outlives it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::hub::Hub;
use crate::event::{Event, NoticeLevel};
use crate::model::LogRecord;
use crate::platform::{self, ToolGuard};
use crate::profile::{self, ProfileRequest, node};

/// Inspector ports node printed to the session's logs.
fn hint_ports(hub: &Hub) -> Vec<u16> {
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
        // port, or the first window would be native frames only.
        let inspect = h.profile_ctl().node_inspect;
        if inspect && req.runtime != profile::Runtime::Native {
            let until = Instant::now() + Duration::from_secs(5);
            while hint_ports(&h).is_empty()
                && Instant::now() < until
                && wait(&h, &guard, Duration::from_millis(100))
            {}
        }
        loop {
            if guard.is_cancelled() || h.stopping() {
                break;
            }
            let ports = hint_ports(&h);
            match profile::capture(h.pid, &req, &ports, &guard) {
                Ok(mut p) => {
                    p.id = h.next_id();
                    h.emit(Event::ProfileSample(Box::new(p)));
                }
                Err(e) => {
                    if !guard.is_cancelled() && !h.stopping() && platform::is_alive(h.pid) {
                        h.notice(NoticeLevel::Warn, format!("profiling failed: {e}"));
                    }
                    break;
                }
            }
            if !req.repeat || !wait(&h, &guard, Duration::ZERO) {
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

pub(crate) fn stop_sampling(hub: &Hub) {
    if let Some(g) = hub.profile_ctl().sampler.take() {
        g.cancel();
    }
}

/// Take one heap snapshot (and allocation sites when the process has
/// MallocStackLogging) and emit them.
fn heap_once(hub: &Hub, guard: &ToolGuard, inspector: &mut Option<node::Inspector>) {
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
        while !guard.is_cancelled() && !gone(&h) {
            let started = Instant::now();
            heap_once(&h, &guard, &mut inspector);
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
        heap_once(&h, &guard, &mut inspector);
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
