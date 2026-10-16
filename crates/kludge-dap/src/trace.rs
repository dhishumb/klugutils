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
//! !! value    a REPL answer (shown plain in the editor's console)
//! .. stdout   the debuggee's output, by its DAP category (`.. stderr `,
//!             `.. console`, `.. importa` - cut to the 10 columns)
//! ```

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::protocol::Message;

/// Last N lines of the trace kept in-memory for the editor's
/// debugger-output panel. Older lines roll off the front.
const IN_MEMORY_RING_CAPACITY: usize = 4000;

/// The columns every line's prefix takes (`>>        `, `.. stdout `).
pub const PREFIX_COLS: usize = 10;

#[derive(Clone)]
pub struct DapTrace {
    inner: Arc<Mutex<Option<std::fs::File>>>,
    /// In-memory tail. Same lines we write to the file, capped at
    /// `IN_MEMORY_RING_CAPACITY` entries. The editor reads what is new
    /// through [`DapTrace::lines_since`].
    memory: Arc<Mutex<Ring>>,
    /// Debuggee output not ended by a newline yet, per category: an
    /// adapter forwards the program's pipe in chunks that cut lines
    /// anywhere (and `print` writes the text and its `\n` apart), so a
    /// line is logged once it is whole - or once it has waited
    /// ([`DapTrace::flush_partial_output`]).
    partial: Arc<Mutex<Vec<Partial>>>,
}

struct Partial {
    category: String,
    text: String,
    since: Instant,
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
            partial: Arc::default(),
        }
    }

    pub fn disabled() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
            memory: Arc::new(Mutex::new(Ring::default())),
            partial: Arc::default(),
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

    /// A REPL answer: the console shows it plain, under its `> expr`.
    pub fn log_value(&self, msg: &str) {
        self.log_raw("!! value  ", msg);
    }

    /// The debuggee's output (a DAP `output` event's `category` and
    /// text, or kludge's own message sent as one): one `.. <category>`
    /// line per output line, the prefix padded / cut to
    /// [`PREFIX_COLS`]. A trailing piece with no newline waits for the
    /// rest of its line (the next output of the category, or
    /// [`DapTrace::flush_partial_output`]); output of another category
    /// first logs what was waiting, so the order holds.
    pub fn log_output(&self, category: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut whole = String::new();
        {
            let mut p = self.partial.lock().unwrap_or_else(|e| e.into_inner());
            for w in p.drain(..) {
                if w.category == category {
                    whole = w.text;
                } else {
                    self.log_raw(&output_prefix(&w.category), &w.text);
                }
            }
            whole.push_str(text);
            if let Some(cut) = whole.rfind('\n').map(|i| i + 1)
                && cut < whole.len()
            {
                p.push(Partial {
                    category: category.to_string(),
                    text: whole[cut..].to_string(),
                    since: Instant::now(),
                });
                whole.truncate(cut);
            } else if !whole.ends_with('\n') {
                p.push(Partial {
                    category: category.to_string(),
                    text: std::mem::take(&mut whole),
                    since: Instant::now(),
                });
            }
            if whole.is_empty() {
                return;
            }
            // Logged under the lock: two outputs racing keep their order.
            // `lines()` drops the final newline (and keeps a blank line).
            self.log_raw(&output_prefix(category), &clean_output(&whole));
        }
    }

    /// Log the output that has waited `older_than` for its newline (a
    /// prompt, a progress line); `Duration::ZERO` logs all of it (the
    /// session ended). The editor calls it before reading the tail.
    pub fn flush_partial_output(&self, older_than: Duration) {
        let mut p = self.partial.lock().unwrap_or_else(|e| e.into_inner());
        if p.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut i = 0;
        while i < p.len() {
            if now.duration_since(p[i].since) >= older_than {
                let w = p.remove(i);
                self.log_raw(&output_prefix(&w.category), &clean_output(&w.text));
            } else {
                i += 1;
            }
        }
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

/// The program's output as text cells can show: ANSI escape sequences
/// (colours, cursor moves, `OSC` titles) are dropped, a carriage return
/// not followed by a newline starts its line over (a progress bar's
/// last state is what stays), and other control characters go; `\n`
/// and `\t` stay. A line with none of them is returned as it is. The
/// cells of a pane are sent to every attached client as they are, so an
/// escape left in would reach their terminals.
pub fn clean_output(text: &str) -> std::borrow::Cow<'_, str> {
    if !text
        .bytes()
        .any(|b| b < 0x20 && b != b'\n' && b != b'\t' || b == 0x7f)
    {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                // CSI: parameters and intermediates, then one final byte.
                Some('[') => {
                    for n in it.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                // OSC: up to BEL or ESC \.
                Some(']') => {
                    let mut esc = false;
                    for n in it.by_ref() {
                        if n == '\x07' || (esc && n == '\\') {
                            break;
                        }
                        esc = n == '\x1b';
                    }
                }
                // A two-character sequence (`ESC (B`, `ESC =`): the
                // charset ones take one more.
                Some('(' | ')' | '*' | '+') => {
                    it.next();
                }
                _ => {}
            },
            '\r' => {
                if it.peek() != Some(&'\n') {
                    let start = out.rfind('\n').map_or(0, |i| i + 1);
                    out.truncate(start);
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// `.. <category>` padded / cut to [`PREFIX_COLS`] characters.
fn output_prefix(category: &str) -> String {
    let mut s: String = format!(".. {category}").chars().take(PREFIX_COLS).collect();
    while s.chars().count() < PREFIX_COLS {
        s.push(' ');
    }
    s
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

    /// The body after the stamp: `<prefix 10> <text>`.
    fn bodies(t: &DapTrace) -> Vec<String> {
        t.lines_since(0)
            .lines
            .iter()
            .map(|l| l.split_once("] ").unwrap().1.to_string())
            .collect()
    }

    /// Debuggee output: one `.. <category>` line per output line, the
    /// prefix 10 columns; a line cut across two events is logged whole;
    /// `print`'s separate `\n` is no blank line; a blank line stays.
    #[test]
    fn output_lines_are_whole_and_prefixed() {
        let t = DapTrace::disabled();
        t.log_output("stdout", "INFO: one\nINFO: tw");
        t.log_output("stdout", "o\n");
        t.log_output("stdout", "x");
        t.log_output("stdout", "\n");
        t.log_output("stdout", "\n");
        t.log_output("stderr", "boom\n");
        t.log_output("console", "adapter says\n");
        t.log_output("important", "big\n");
        t.log_output("stdout", "");
        assert_eq!(
            bodies(&t),
            [
                ".. stdout  INFO: one",
                ".. stdout  INFO: two",
                ".. stdout  x",
                ".. stdout  ",
                ".. stderr  boom",
                ".. console adapter says",
                ".. importa big",
            ]
        );
        for l in bodies(&t) {
            assert_eq!(&l[PREFIX_COLS..PREFIX_COLS + 1], " ", "{l:?}");
        }
    }

    /// A coloured banner: the escapes go, the glyphs stay; a progress
    /// bar's carriage returns leave its last state; a sequence cut across
    /// two events is still one sequence once the line is whole.
    #[test]
    fn escapes_and_carriage_returns_are_cleaned() {
        assert!(matches!(
            clean_output("plain\tline\n"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(
            clean_output("\x1b[1;32m\u{2588}\u{2588} READY\x1b[0m\x1b]0;title\x07 \x1b(B\x1b[2K\x1b[?25l!\n"),
            "\u{2588}\u{2588} READY !\n"
        );
        assert_eq!(clean_output("a\r\nb\n"), "a\nb\n");
        assert_eq!(clean_output(" 10%\r 50%\r100%\ndone\x07\x08\n"), "100%\ndone\n");
        let t = DapTrace::disabled();
        t.log_output("stdout", "\x1b[3");
        t.log_output("stdout", "1mred\x1b[0m\n");
        assert_eq!(bodies(&t), [".. stdout  red"]);
        t.log_output("stderr", "\x1b[33m 42%\r\x1b[33m 99%");
        t.flush_partial_output(Duration::ZERO);
        assert_eq!(bodies(&t)[1], ".. stderr   99%");
    }

    /// A piece with no newline waits: another category's output logs it
    /// first, and so does a flush once it is old enough (a prompt).
    #[test]
    fn a_partial_line_waits_then_flushes() {
        let t = DapTrace::disabled();
        t.log_output("stdout", "Name: ");
        assert!(bodies(&t).is_empty());
        t.flush_partial_output(Duration::from_secs(60));
        assert!(bodies(&t).is_empty(), "too young to flush");
        t.flush_partial_output(Duration::ZERO);
        assert_eq!(bodies(&t), [".. stdout  Name: "]);
        t.log_output("stdout", "half");
        t.log_output("stderr", "err\n");
        assert_eq!(
            bodies(&t)[1..],
            [".. stdout  half".to_string(), ".. stderr  err".to_string()]
        );
    }
}
