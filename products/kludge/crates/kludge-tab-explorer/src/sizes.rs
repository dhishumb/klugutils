//! `z`: the size of the entry under the cursor (or of every marked one),
//! a directory walked on a worker thread with a running total the row
//! shows while it counts. `Esc` cancels every walk in flight.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// One walk: its running total and whether it finished.
struct Job {
    bytes: Arc<AtomicU64>,
    done: Arc<AtomicBool>,
}

/// Every size asked for in this session, by path.
#[derive(Default)]
pub struct Sizes {
    jobs: HashMap<PathBuf, Job>,
    cancel: Arc<AtomicBool>,
    /// Test hook: walks wait while this is set (until cancelled), so a
    /// test can cancel one it knows is still running.
    pub(crate) hold: Arc<AtomicBool>,
}

impl Sizes {
    /// Start counting `path` (again, when asked twice).
    pub fn start(&mut self, path: PathBuf) {
        if self.cancel.load(Ordering::Relaxed) {
            // The last walks were cancelled; new ones get a fresh flag.
            self.cancel = Arc::new(AtomicBool::new(false));
        }
        let bytes = Arc::new(AtomicU64::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (b, d, c, p) = (
            bytes.clone(),
            done.clone(),
            self.cancel.clone(),
            path.clone(),
        );
        let hold = self.hold.clone();
        let spawned = std::thread::Builder::new()
            .name("kludge-files-size".into())
            .spawn(move || {
                while hold.load(Ordering::Relaxed) && !c.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                walk(&p, &b, &c);
                d.store(true, Ordering::Relaxed);
            });
        if spawned.is_err() {
            done.store(true, Ordering::Relaxed);
        }
        self.jobs.insert(path, Job { bytes, done });
    }

    /// Stop every walk in flight; their rows drop the partial totals.
    /// Returns whether anything was running.
    pub fn cancel(&mut self) -> bool {
        // Decide what was running before raising the flag: a walk that
        // stops on it reports `done` with a partial total.
        let finished: Vec<PathBuf> = self
            .jobs
            .iter()
            .filter(|(_, j)| j.done.load(Ordering::Relaxed))
            .map(|(p, _)| p.clone())
            .collect();
        let running = finished.len() < self.jobs.len();
        if running {
            self.cancel.store(true, Ordering::Relaxed);
            self.jobs.retain(|p, _| finished.contains(p));
        }
        running
    }

    /// Nothing was asked for.
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// A walk is still counting.
    pub fn running(&self) -> bool {
        self.jobs.values().any(|j| !j.done.load(Ordering::Relaxed))
    }

    /// `(bytes so far, finished)` for `path`, when asked for.
    pub fn get(&self, path: &Path) -> Option<(u64, bool)> {
        self.jobs.get(path).map(|j| {
            (
                j.bytes.load(Ordering::Relaxed),
                j.done.load(Ordering::Relaxed),
            )
        })
    }

    /// Forget every size (a refresh: the disk may have changed).
    pub fn clear_done(&mut self) {
        self.jobs.retain(|_, j| !j.done.load(Ordering::Relaxed));
    }
}

/// Add up `path` (not following symlinks) into `total` until `cancel`.
fn walk(path: &Path, total: &AtomicU64, cancel: &AtomicBool) {
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                stack.extend(rd.filter_map(|e| e.ok()).map(|e| e.path()));
            }
        } else {
            total.fetch_add(meta.len(), Ordering::Relaxed);
        }
    }
}

/// `1.2K` / `34.0M` / `512B`: short enough for a row.
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["K", "M", "G", "T", "P"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut v = bytes as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    format!("{v:.1}{}", UNITS[u])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0B");
        assert_eq!(human(1023), "1023B");
        assert_eq!(human(1536), "1.5K");
        assert_eq!(human(5 * 1024 * 1024), "5.0M");
    }
}
