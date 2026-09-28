//! Process / CPU / memory sampler driving the `~` overlay.
//!
//! Samples **on demand**: a tokio task (on the existing runtime) refreshes
//! every `REFRESH_MS` only while at least one `~` popup is open in some
//! session (ref-counted [`Watch`] guards), plus once right away when the
//! first one opens and once per [`SysMonitor::refresh_now`]. With nobody
//! watching the task is parked on a `Notify` — no timer, no syscalls.
//! It keeps a `HISTORY`-sample ring of total CPU% and used-memory% for
//! the overlay's sparklines. The TUI thread reads the latest snapshot via
//! [`SysMonitor::snapshot`] — a cheap clone — and never blocks on the
//! sampler.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use sysinfo::{Pid, ProcessesToUpdate, Signal, System};
use tokio::sync::Notify;

pub const HISTORY: usize = 60;
const REFRESH_MS: u64 = 1000;

/// What the sampler task shares with [`SysMonitor`] and its [`Watch`]es.
struct Shared {
    state: Mutex<Snapshot>,
    watchers: AtomicUsize,
    /// A one-off refresh was asked for ([`SysMonitor::refresh_now`]).
    one_shot: AtomicBool,
    wake: Notify,
    /// Samples taken so far. Test hook, and how `@p` knows a fresh one
    /// landed.
    refreshes: AtomicU64,
}

pub struct SysMonitor {
    shared: Arc<Shared>,
}

/// One open `~` popup. While any exists the sampler runs; dropping the
/// last one parks it.
pub struct Watch {
    shared: Arc<Shared>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.watchers.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub cpu_total: f32,
    pub mem_total: u64,
    pub mem_used: u64,
    pub mem_pct: f32,
    pub load_1: f64,
    pub load_5: f64,
    pub load_15: f64,
    pub processes: Vec<ProcessInfo>,
    pub cpu_history: Vec<u64>,
    pub mem_history: Vec<u64>,
    /// When this sample was taken; `None` before the first one.
    pub sampled_at: Option<Instant>,
}

#[derive(Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub cmd: String,
    pub cpu: f32,
    pub mem_bytes: u64,
}

impl SysMonitor {
    /// Start the (parked) sampler on `rt` at the popup's 1 s cadence.
    pub fn spawn(rt: &tokio::runtime::Handle) -> Arc<Self> {
        Self::spawn_every(rt, Duration::from_millis(REFRESH_MS))
    }

    /// [`SysMonitor::spawn`] with a custom cadence — tests use a short one.
    pub fn spawn_every(rt: &tokio::runtime::Handle, every: Duration) -> Arc<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(Snapshot::default()),
            watchers: AtomicUsize::new(0),
            one_shot: AtomicBool::new(false),
            wake: Notify::new(),
            refreshes: AtomicU64::new(0),
        });
        let monitor = Arc::new(Self {
            shared: shared.clone(),
        });

        rt.spawn(async move {
            // `System` is built on the first sample, not at startup: a
            // server nobody opens `~` on never pays for a process table.
            let mut sys: Option<System> = None;
            let mut cpu_hist: VecDeque<u64> = VecDeque::with_capacity(HISTORY);
            let mut mem_hist: VecDeque<u64> = VecDeque::with_capacity(HISTORY);

            loop {
                let watching = shared.watchers.load(Ordering::SeqCst) > 0;
                if !watching && !shared.one_shot.swap(false, Ordering::SeqCst) {
                    // Parked. `notify_one` stores a permit, so a watch or
                    // `refresh_now` between the check and here isn't lost.
                    shared.wake.notified().await;
                    continue;
                }

                // The refresh runs on the *blocking* pool, not on a worker
                // thread. `sysinfo::refresh_processes(All, true)` is a
                // synchronous syscall storm — on a typical Mac with a few
                // hundred processes it parks the calling thread for
                // 200–800 ms, which would starve the runtime's workers
                // (git subprocess waits, reqwest streams, ...).
                let taken = sys.take();
                sys = match tokio::task::spawn_blocking(move || {
                    let mut sys = taken.unwrap_or_default();
                    sys.refresh_cpu_all();
                    sys.refresh_memory();
                    sys.refresh_processes(ProcessesToUpdate::All, true);
                    sys
                })
                .await
                {
                    Ok(s) => Some(s),
                    Err(_) => break, // pool gone; exit the loop
                };
                let snap = sample(
                    sys.as_ref().expect("just refreshed"),
                    &mut cpu_hist,
                    &mut mem_hist,
                );
                if let Ok(mut g) = shared.state.lock() {
                    *g = snap;
                }
                shared.refreshes.fetch_add(1, Ordering::SeqCst);

                if shared.watchers.load(Ordering::SeqCst) > 0 {
                    tokio::time::sleep(every).await;
                }
            }
        });

        monitor
    }

    /// Register an open popup: the sampler refreshes now and then every
    /// tick until the returned guard (and every other one) is dropped.
    #[must_use]
    pub fn watch(&self) -> Watch {
        if self.shared.watchers.fetch_add(1, Ordering::SeqCst) == 0 {
            self.shared.wake.notify_one();
        }
        Watch {
            shared: self.shared.clone(),
        }
    }

    /// Open popups across every session. Test hook.
    #[cfg(test)]
    pub fn watchers(&self) -> usize {
        self.shared.watchers.load(Ordering::SeqCst)
    }

    /// Ask for one sample now, without blocking. Readers that want a
    /// fresh snapshot outside the popup (the chat's `@p`) call this and
    /// pick the result up once [`SysMonitor::refreshes`] moves.
    pub fn refresh_now(&self) {
        self.shared.one_shot.store(true, Ordering::SeqCst);
        self.shared.wake.notify_one();
    }

    /// Samples taken so far.
    pub fn refreshes(&self) -> u64 {
        self.shared.refreshes.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared
            .state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Send SIGTERM to `pid` via the OS. Returns true if the signal was
    /// delivered — false if the process is gone or the OS refused.
    pub fn kill(&self, pid: u32) -> bool {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        sys.process(Pid::from_u32(pid))
            .and_then(|p| p.kill_with(Signal::Term))
            .unwrap_or(false)
    }
}

/// Turn a refreshed `System` into a snapshot, pushing onto the history
/// rings.
fn sample(sys: &System, cpu_hist: &mut VecDeque<u64>, mem_hist: &mut VecDeque<u64>) -> Snapshot {
    let cpu_total = sys.global_cpu_usage();
    let mem_total = sys.total_memory();
    let mem_used = sys.used_memory();
    let mem_pct = if mem_total > 0 {
        (mem_used as f32 / mem_total as f32) * 100.0
    } else {
        0.0
    };

    if cpu_hist.len() == HISTORY {
        cpu_hist.pop_front();
    }
    cpu_hist.push_back(cpu_total.round() as u64);
    if mem_hist.len() == HISTORY {
        mem_hist.pop_front();
    }
    mem_hist.push_back(mem_pct.round() as u64);

    let mut procs: Vec<ProcessInfo> = sys
        .processes()
        .iter()
        .map(|(pid, p)| ProcessInfo {
            pid: pid.as_u32(),
            name: p.name().to_string_lossy().into_owned(),
            cmd: p
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            cpu: p.cpu_usage(),
            mem_bytes: p.memory(),
        })
        .collect();
    procs.sort_by(|a, b| {
        b.cpu
            .partial_cmp(&a.cpu)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let load = System::load_average();
    Snapshot {
        cpu_total,
        mem_total,
        mem_used,
        mem_pct,
        load_1: load.one,
        load_5: load.five,
        load_15: load.fifteen,
        processes: procs,
        cpu_history: cpu_hist.iter().copied().collect(),
        mem_history: mem_hist.iter().copied().collect(),
        sampled_at: Some(Instant::now()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(mut f: impl FnMut() -> bool, secs: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        f()
    }

    /// Test 5: nothing samples with zero watchers; a watch starts it at
    /// once and keeps it going; the last guard dropped parks it; guards
    /// ref-count; `refresh_now` is exactly one sample.
    #[test]
    fn samples_only_while_watched() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let m = SysMonitor::spawn_every(rt.handle(), Duration::from_millis(50));

        // Zero watchers: twenty ticks' worth of time, no samples.
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(m.refreshes(), 0, "no watcher, no sampling");
        assert!(m.snapshot().sampled_at.is_none());

        // Opening a popup samples right away, then keeps sampling.
        let a = m.watch();
        assert!(wait_for(|| m.refreshes() >= 1, 10), "first sample on open");
        assert!(m.snapshot().sampled_at.is_some());
        let n = m.refreshes();
        assert!(
            wait_for(|| m.refreshes() >= n + 2, 20),
            "keeps sampling while open"
        );

        // Two popups (two sessions) ref-count: closing one keeps it up.
        let b = m.watch();
        assert_eq!(m.watchers(), 2);
        drop(a);
        assert_eq!(m.watchers(), 1);
        let n = m.refreshes();
        assert!(
            wait_for(|| m.refreshes() >= n + 2, 20),
            "one popup still open"
        );

        // Closing the last parks it (at most the in-flight sample lands).
        drop(b);
        assert_eq!(m.watchers(), 0);
        std::thread::sleep(Duration::from_millis(1500));
        let parked = m.refreshes();
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(m.refreshes(), parked, "no watcher, no sampling");

        // `refresh_now` is one sample, then parked again.
        m.refresh_now();
        assert!(wait_for(|| m.refreshes() == parked + 1, 10));
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(m.refreshes(), parked + 1);
    }
}
