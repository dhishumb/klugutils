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
    /// `IN_MEMORY_RING_CAPACITY` entries. Read by the editor on
    /// every render tick via [`DapTrace::recent_lines`].
    memory: Arc<Mutex<VecDeque<String>>>,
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
            memory: Arc::new(Mutex::new(VecDeque::with_capacity(IN_MEMORY_RING_CAPACITY))),
        }
    }

    pub fn disabled() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
            memory: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// Snapshot of the in-memory ring — most recent lines last.
    /// Returns up to `cap` lines. Cheap (clones strings); the
    /// editor calls this every render tick.
    pub fn recent_lines(&self, cap: usize) -> Vec<String> {
        let Ok(g) = self.memory.lock() else { return Vec::new() };
        let len = g.len();
        let start = len.saturating_sub(cap);
        g.range(start..).cloned().collect()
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
        if let Ok(mut g) = self.memory.lock() {
            for line in staged {
                if g.len() >= IN_MEMORY_RING_CAPACITY {
                    g.pop_front();
                }
                g.push_back(line);
            }
        }
    }

    pub fn log_note(&self, msg: &str) {
        self.log_raw("!! note   ", msg);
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
