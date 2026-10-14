//! Append-only trace log for DAP traffic + adapter stderr.
//!
//! Defaults to `~/.kludge/dap.log`; configurable via `trace_path`
//! in `debug.toml`. The actor + IO functions clone a [`DapTrace`]
//! and call [`DapTrace::log`] / [`DapTrace::log_outbound`] /
//! [`DapTrace::log_inbound`] / [`DapTrace::log_stderr`] at every
//! protocol boundary so we never have to guess what the adapter
//! did or didn't see.
//!
//! Each line is `[ISO-8601] <prefix> <body>` where prefix is:
//!
//! ```text
//! >>          outbound (kludge → adapter)
//! <<          inbound  (adapter → kludge)
//! !! stderr   adapter's stderr (chunked by line)
//! !! note     internal note (session start, kill, etc.)
//! !! error    an error kludge shows the user (an evaluation, an exception)
//! ```

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::protocol::Message;

/// Last N lines of the trace kept in-memory for the editor's
/// debugger-output panel. Older lines roll off the front.
const IN_MEMORY_RING_CAPACITY: usize = 500;

#[derive(Clone)]
pub struct DapTrace {
    inner: Arc<Mutex<Option<std::fs::File>>>,
    /// In-memory tail. Same lines we write to the file, capped at
    /// `IN_MEMORY_RING_CAPACITY` entries. The editor reads what is new
    /// through [`DapTrace::lines_since`].
    memory: Arc<Mutex<Ring>>,
}

#[derive(Default)]
struct Ring {
    lines: VecDeque<String>,
    /// Lines ever pushed (the ring holds the last `lines.len()` of them).
    pushed: u64,
}

/// What [`DapTrace::lines_since`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TraceTail {
    /// Lines ever logged: pass it back as the next call's `seen`.
    pub total: u64,
    /// The lines logged after `seen`, oldest first - or, when `dropped`,
    /// the whole ring.
    pub lines: Vec<String>,
    /// Some lines after `seen` rolled off the ring before this read, so
    /// `lines` is the whole ring: a reader rebuilds from it.
    pub dropped: bool,
}

impl DapTrace {
    /// Open `path` in append mode. `None` (or open failure) gives a
    /// no-op trace that's safe to call from anywhere.
    pub fn open(path: Option<PathBuf>) -> Self {
        let file = match path {
            Some(p) => {
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&p)
                    .ok()
            }
            None => None,
        };
        Self {
            inner: Arc::new(Mutex::new(file)),
            memory: Arc::new(Mutex::new(Ring {
                lines: VecDeque::with_capacity(IN_MEMORY_RING_CAPACITY),
                pushed: 0,
            })),
        }
    }

    pub fn disabled() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
            memory: Arc::new(Mutex::new(Ring::default())),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// Snapshot of the in-memory ring — most recent lines last.
    /// Returns up to `cap` lines. Cheap (clones strings); the
    /// editor calls this every render tick.
    pub fn recent_lines(&self, cap: usize) -> Vec<String> {
        let g = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        let len = g.lines.len();
        let start = len.saturating_sub(cap);
        g.lines.range(start..).cloned().collect()
    }

    /// The lines logged since a reader had seen `seen` of them (a
    /// `total` from an earlier call; 0 at first). Clones only the new
    /// lines, unless some were lost to the ring (`dropped`).
    pub fn lines_since(&self, seen: u64) -> TraceTail {
        let g = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        let total = g.pushed;
        let held = g.lines.len() as u64;
        let first_held = total - held;
        if seen > total || seen < first_held {
            return TraceTail {
                total,
                lines: g.lines.iter().cloned().collect(),
                dropped: true,
            };
        }
        let skip = (seen - first_held) as usize;
        TraceTail {
            total,
            lines: g.lines.range(skip..).cloned().collect(),
            dropped: false,
        }
    }

    fn log_raw(&self, prefix: &str, body: &str) {
        let stamp = iso_now();
        // Iterate per-line so multi-line bodies (formatted JSON,
        // multi-line stderr) stay readable and grep-able.
        let mut staged: Vec<String> = Vec::new();
        for line in body.lines() {
            staged.push(format!("[{stamp}] {prefix} {line}"));
        }
        if body.is_empty() {
            staged.push(format!("[{stamp}] {prefix}"));
        }
        // File side (best-effort, no error path).
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(f) = guard.as_mut() {
                for line in &staged {
                    let _ = writeln!(f, "{line}");
                }
                let _ = f.flush();
            }
        }
        // In-memory ring — always tracked, even when the file path
        // is None. Lets the editor surface trace lines without
        // needing the on-disk file.
        let mut g = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        for line in staged {
            if g.lines.len() >= IN_MEMORY_RING_CAPACITY {
                g.lines.pop_front();
            }
            g.lines.push_back(line);
            g.pushed += 1;
        }
    }

    pub fn log_note(&self, msg: &str) {
        self.log_raw("!! note   ", msg);
    }

    /// An error for the user's eyes in the Output pane (a failed
    /// evaluation, an exception's text); coloured like stderr there.
    pub fn log_error(&self, msg: &str) {
        self.log_raw("!! error  ", msg);
    }

    pub fn log_stderr(&self, msg: &str) {
        self.log_raw("!! stderr ", msg);
    }

    pub fn log_outbound(&self, msg: &Message) {
        let body = serde_json::to_string(msg).unwrap_or_else(|e| format!("<encode error: {e}>"));
        self.log_raw(">>        ", &body);
    }

    pub fn log_inbound(&self, msg: &Message) {
        let body = serde_json::to_string(msg).unwrap_or_else(|e| format!("<encode error: {e}>"));
        self.log_raw("<<        ", &body);
    }
}

/// Cheap ISO-8601-ish timestamp. We don't depend on `chrono`; epoch
/// nanoseconds get formatted as `YYYY-MM-DDTHH:MM:SS.sssZ` via the
/// time crate is overkill — we just record epoch ms which is enough
/// to order events.
fn iso_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let ms = now.subsec_millis();
    let (h, m, s) = (
        ((secs / 3600) % 24),
        ((secs / 60) % 60),
        (secs % 60),
    );
    // Caller filters by date externally if needed; keeping the format
    // short avoids cluttering every line. Time-of-day + epoch ms is
    // plenty for protocol-trace forensics.
    format!("{h:02}:{m:02}:{s:02}.{ms:03}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `lines_since` hands back only what is new, and says when the ring
    /// lost lines the reader never saw.
    #[test]
    fn lines_since_reads_the_new_lines_and_flags_a_drop() {
        let t = DapTrace::disabled();
        let first = t.lines_since(0);
        assert_eq!(
            (first.total, first.lines.len(), first.dropped),
            (0, 0, false)
        );
        t.log_note("a");
        t.log_note("b");
        let tail = t.lines_since(0);
        assert_eq!(tail.total, 2);
        assert!(!tail.dropped);
        assert!(tail.lines[0].ends_with(" a") && tail.lines[1].ends_with(" b"));
        t.log_note("c");
        let tail = t.lines_since(2);
        assert_eq!((tail.total, tail.lines.len(), tail.dropped), (3, 1, false));
        assert!(tail.lines[0].ends_with(" c"));
        assert!(t.lines_since(3).lines.is_empty());

        // More than the ring holds since the reader looked: a drop, and
        // the whole ring comes back.
        for i in 0..=IN_MEMORY_RING_CAPACITY {
            t.log_note(&format!("x{i}"));
        }
        let tail = t.lines_since(3);
        assert!(tail.dropped);
        assert_eq!(tail.lines.len(), IN_MEMORY_RING_CAPACITY);
        assert_eq!(tail.total, 4 + IN_MEMORY_RING_CAPACITY as u64);
        // A reader exactly at the ring's first line has lost nothing.
        let at = tail.total - IN_MEMORY_RING_CAPACITY as u64;
        assert!(!t.lines_since(at).dropped);
    }
}
