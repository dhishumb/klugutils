//! Background process / CPU / memory sampler driving the `~` overlay.
//!
//! Owns a tokio task (on the existing runtime) that refreshes every
//! `REFRESH_MS` and keeps a `HISTORY`-sample ring of total CPU% and
//! used-memory% for the overlay's sparklines. The TUI thread reads the
//! latest snapshot via [`SysMonitor::snapshot`] — a cheap clone — and
//! never blocks on the sampler.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use sysinfo::{Pid, ProcessesToUpdate, Signal, System};

pub const HISTORY: usize = 60;
const REFRESH_MS: u64 = 1000;

pub struct SysMonitor {
    state: Arc<Mutex<Snapshot>>,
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
    pub fn spawn(rt: &tokio::runtime::Handle) -> Arc<Self> {
        let state = Arc::new(Mutex::new(Snapshot::default()));
        let monitor = Arc::new(Self { state: state.clone() });

        let task_state = state.clone();
        rt.spawn(async move {
            // Prime + per-tick refresh runs on the *blocking* pool, not
            // on a worker thread. `sysinfo::refresh_processes(All, true)`
            // is a synchronous syscall storm — on a typical Mac with a
            // few hundred processes it parks the calling thread for
            // 200–800 ms. Doing that inside a regular tokio task ties
            // up a worker for the duration; with only a couple of
            // workers, the rest of the runtime (git subprocess waits,
            // reqwest streams, etc.) starves until sysmon yields. Move
            // it to `spawn_blocking` and the workers stay free.
            let mut sys = tokio::task::spawn_blocking(|| {
                let mut sys = System::new();
                sys.refresh_cpu_all();
                sys.refresh_memory();
                sys.refresh_processes(ProcessesToUpdate::All, true);
                sys
            })
            .await
            .expect("prime sysinfo");

            let mut cpu_hist: VecDeque<u64> = VecDeque::with_capacity(HISTORY);
            let mut mem_hist: VecDeque<u64> = VecDeque::with_capacity(HISTORY);
            let mut tick = tokio::time::interval(Duration::from_millis(REFRESH_MS));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tick.tick().await;

                // Hand the System to the blocking pool, do the heavy
                // refresh there, then take it back. Workers stay
                // available for git diff / chat tokens / etc. while
                // refresh runs.
                sys = match tokio::task::spawn_blocking(move || {
                    sys.refresh_cpu_all();
                    sys.refresh_memory();
                    sys.refresh_processes(ProcessesToUpdate::All, true);
                    sys
                })
                .await
                {
                    Ok(s) => s,
                    Err(_) => break, // pool gone; exit the loop
                };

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

                let snap = Snapshot {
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
                };
                if let Ok(mut g) = task_state.lock() {
                    *g = snap;
                }
            }
        });

        monitor
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state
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
