//! Append-only trace log for DAP traffic + adapter stderr.
//!
//! Defaults to `~/.kludge/dap.log` (the path `main` installs, none in a
//! test: `set_default_trace_path`); configurable via `trace_path`
//! in the `debug` document. The actor + IO functions clone a [`DapTrace`]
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
//! !! note     a run note the editor's console shows (launched, stopped, ...)
//! !! debug    housekeeping only the protocol view shows (session start,
//!             initialize sent, breakpoints flushed, ...)
//! !! error    an error kludge shows the user (an evaluation, an exception)
//! !! value    a REPL answer (shown plain in the editor's console)
//! .. stdout   the debuggee's output, by its DAP category (`.. stderr `,
//!             `.. console`, `.. importa` - cut to the 10 columns)
//! .. stdout+  a piece logged before its newline came (a prompt, a
//!             progress bar's state): the tenth column is `+`
//! .. stdout<  output that began with `\r` right after a `+` line of the
//!             category: it replaces that line (a progress bar's next
//!             state); the console view drops the previous row
//! ```
//!
//! A `.. <category>` line keeps the program's colours (SGR sequences,
//! `crate::ansi`) in the in-memory ring and stands alone: a style left
//! open by the line (or the category's output) before is put back at its
//! start. The file is plain text (7.1: escapes stripped; colour is for
//! terminals) and its stamp the full UTC date and time
//! (`kludge_log::stamp`), so the server's retention trim keeps the last
//! hour of it (`!! error` lines a day). The trace stays append-only: a
//! `<` line is a new line, the reader replaces.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::ansi::{AnsiStyle, carry_lines, clean_from};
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
    /// ([`DapTrace::flush_partial_output`]). Beside it, the style each
    /// category's output left in force (a colour set in one event and
    /// reset in a later one).
    partial: Arc<Mutex<Pending>>,
}

#[derive(Default)]
struct Pending {
    waiting: Vec<Partial>,
    /// Per category: the SGR state after its last logged line. Reset
    /// when the session ends (`flush_partial_output(ZERO)`).
    styles: Vec<(String, AnsiStyle)>,
    /// The categories whose last logged line had no newline (a `+` or
    /// `<` line): a `\r` that comes next replaces it. Kept across a
    /// session's end - the console's run notes sit between two sessions'
    /// rows, so a replace never reaches across.
    open: Vec<String>,
}

impl Pending {
    fn style(&mut self, category: &str) -> &mut AnsiStyle {
        let at = match self.styles.iter().position(|(c, _)| c == category) {
            Some(at) => at,
            None => {
                self.styles
                    .push((category.to_string(), AnsiStyle::default()));
                self.styles.len() - 1
            }
        };
        &mut self.styles[at].1
    }

    fn is_open(&self, category: &str) -> bool {
        self.open.iter().any(|c| c == category)
    }

    fn set_open(&mut self, category: &str, open: bool) {
        let at = self.open.iter().position(|c| c == category);
        match (at, open) {
            (None, true) => self.open.push(category.to_string()),
            (Some(i), false) => {
                self.open.swap_remove(i);
            }
            _ => {}
        }
    }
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
                let mut o = std::fs::OpenOptions::new();
                o.create(true).append(true);
                // The program's output lands here: owner-only (security
                // baseline), like every file kludge writes under ~/.kludge.
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
                o.open(&p).ok()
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
        // 7.1: the full UTC date and time, so the server's retention trim
        // (`kludge_log`) can date every line.
        let stamp = kludge_log::stamp(SystemTime::now());
        // Iterate per-line so multi-line bodies (formatted JSON,
        // multi-line stderr) stay readable and grep-able.
        let mut staged: Vec<String> = Vec::new();
        for line in body.lines() {
            staged.push(format!("[{stamp}] {prefix} {line}"));
        }
        if body.is_empty() {
            staged.push(format!("[{stamp}] {prefix}"));
        }
        // File side (best-effort, no error path): plain text - the
        // program's colours stay in the ring - in one write under the
        // log writers' lock (the trim takes it too).
        if let Ok(guard) = self.inner.lock()
            && let Some(f) = guard.as_ref()
        {
            let mut text = String::new();
            for line in &staged {
                text.push_str(&kludge_log::strip_ansi(line));
                text.push('\n');
            }
            let _ = kludge_log::write_locked(f, text.as_bytes());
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

    /// A run note for the user (launched, stopped, a REPL line): the
    /// editor's console shows it.
    pub fn log_note(&self, msg: &str) {
        self.log_raw("!! note   ", msg);
    }

    /// Housekeeping (session start, requests sent, breakpoints flushed):
    /// the protocol view shows it, the console does not.
    pub fn log_debug(&self, msg: &str) {
        self.log_raw("!! debug  ", msg);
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
            let p = &mut *p;
            for w in std::mem::take(&mut p.waiting) {
                if w.category == category {
                    whole = w.text;
                } else {
                    self.log_output_text(p, &w.category, &w.text, true);
                }
            }
            whole.push_str(text);
            if let Some(cut) = whole.rfind('\n').map(|i| i + 1)
                && cut < whole.len()
            {
                p.waiting.push(Partial {
                    category: category.to_string(),
                    text: whole[cut..].to_string(),
                    since: Instant::now(),
                });
                whole.truncate(cut);
            } else if !whole.ends_with('\n') {
                p.waiting.push(Partial {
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
            self.log_output_text(p, category, &whole, false);
        }
    }

    /// Log one category's text: escapes but SGR dropped, and each line
    /// under the style the line before left (`p.styles`). `partial`: the
    /// text has no newline yet (its line is `+`). Text that starts the
    /// line over (`\r`, not a CRLF) right after an open line of the
    /// category replaces it: its first line is `<`.
    fn log_output_text(&self, p: &mut Pending, category: &str, text: &str, partial: bool) {
        let replaces = text.starts_with('\r') && !text.starts_with("\r\n") && p.is_open(category);
        let style = p.style(category);
        let clean = clean_from(text, *style);
        let body = carry_lines(&clean, style);
        let mark = if partial { '+' } else { ' ' };
        match body.split_once('\n').filter(|_| replaces) {
            Some((first, rest)) => {
                self.log_raw(&output_prefix(category, '<'), first);
                // `lines()` semantics: the final newline ends a line, it
                // starts none.
                if !rest.is_empty() {
                    self.log_raw(&output_prefix(category, mark), rest);
                }
            }
            None if replaces => self.log_raw(&output_prefix(category, '<'), &body),
            None => self.log_raw(&output_prefix(category, mark), &body),
        }
        p.set_open(category, partial);
    }

    /// Log the output that has waited `older_than` for its newline (a
    /// prompt, a progress line); `Duration::ZERO` logs all of it (the
    /// session ended, and the colours each category left in force are
    /// forgotten). The editor calls it before reading the tail.
    pub fn flush_partial_output(&self, older_than: Duration) {
        let mut p = self.partial.lock().unwrap_or_else(|e| e.into_inner());
        let p = &mut *p;
        if !p.waiting.is_empty() {
            let now = Instant::now();
            let mut i = 0;
            while i < p.waiting.len() {
                if now.duration_since(p.waiting[i].since) >= older_than {
                    let w = p.waiting.remove(i);
                    self.log_output_text(p, &w.category, &w.text, true);
                } else {
                    i += 1;
                }
            }
        }
        if older_than.is_zero() {
            p.styles.clear();
        }
    }

    pub fn log_outbound(&self, msg: &Message) {
        self.log_raw(">>        ", &logged_body(msg));
    }

    pub fn log_inbound(&self, msg: &Message) {
        self.log_raw("<<        ", &logged_body(msg));
    }
}

/// `msg` as the trace writes it: its JSON with every `env` object's
/// values replaced by `********` (keys kept). A `launch` / `attach`
/// request carries the session's child env - the active profile's `env`
/// part, secrets and all - and js-debug's `startDebugging` hands it back;
/// none of it belongs in `dap.log` or the protocol view.
fn logged_body(msg: &Message) -> String {
    match serde_json::to_value(msg) {
        Ok(mut v) => {
            mask_env_values(&mut v);
            v.to_string()
        }
        Err(e) => format!("<encode error: {e}>"),
    }
}

fn mask_env_values(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, child) in map.iter_mut() {
                if k == "env"
                    && let serde_json::Value::Object(env) = child
                {
                    for val in env.values_mut() {
                        if !val.is_null() {
                            *val = serde_json::Value::String("********".into());
                        }
                    }
                } else {
                    mask_env_values(child);
                }
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(mask_env_values),
        _ => {}
    }
}

/// `.. <category>` padded / cut to [`PREFIX_COLS`] characters; a
/// `mark` other than a space (`+` an open line, `<` a line replacing the
/// open one) takes the tenth column.
fn output_prefix(category: &str, mark: char) -> String {
    let mut s: String = format!(".. {category}").chars().take(PREFIX_COLS).collect();
    while s.chars().count() < PREFIX_COLS {
        s.push(' ');
    }
    if mark != ' ' {
        s.pop();
        s.push(mark);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A launch request's env (the profile's `env` part) and a
    /// `startDebugging` configuration's reach neither the file nor the
    /// ring: keys only. The file is created owner-only.
    #[test]
    fn env_values_never_reach_the_trace() {
        let dir = std::env::temp_dir().join(format!("kludge-dap-trace-{}", std::process::id()));
        let path = dir.join("dap.log");
        let _ = std::fs::remove_file(&path);
        let t = DapTrace::open(Some(path.clone()));
        t.log_outbound(&Message::Request {
            seq: 1,
            command: "launch".into(),
            arguments: serde_json::json!({
                "program": "app.py",
                "env": {"API_TOKEN": "tok-fake-0001", "EMPTY": null}
            }),
        });
        t.log_inbound(&Message::Request {
            seq: 2,
            command: "startDebugging".into(),
            arguments: serde_json::json!({
                "configuration": {"env": {"AWS_SECRET_ACCESS_KEY": "aws-fake-0002"}}
            }),
        });
        let file = std::fs::read_to_string(&path).unwrap();
        let ring = t.recent_lines(10).join("\n");
        for text in [&file, &ring] {
            assert!(!text.contains("tok-fake-0001"), "{text}");
            assert!(!text.contains("aws-fake-0002"), "{text}");
            assert!(text.contains("API_TOKEN") && text.contains("app.py"), "{text}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 7.1: every file line carries the full UTC date and time the
    /// retention trim reads, and the file is plain text while the ring
    /// keeps the program's colours.
    #[test]
    fn the_file_is_stamped_and_plain() {
        let dir = std::env::temp_dir().join(format!("kludge-dap-plain-{}", std::process::id()));
        let path = dir.join("dap.log");
        let _ = std::fs::remove_file(&path);
        let t = DapTrace::open(Some(path.clone()));
        t.log_note("launched app.py");
        t.log_output("stdout", "\x1b[31mred\x1b[0m line\n");
        t.log_error("evaluate x: NameError");
        let file = std::fs::read_to_string(&path).unwrap();
        assert_eq!(file.lines().count(), 3, "{file}");
        for l in file.lines() {
            assert!(kludge_log::stamp_of(l.as_bytes()).is_some(), "{l}");
            assert!(!l.contains('\x1b'), "{l:?}");
        }
        assert!(file.contains(".. stdout  red line"), "{file}");
        assert!(t.recent_lines(3)[1].contains("\x1b[31mred"));
        // An `!! error` line is a record the trim keeps a day.
        let now = std::time::SystemTime::now() + Duration::from_secs(5 * 3600);
        let kept = String::from_utf8(kludge_log::trim(file.as_bytes(), now)).unwrap();
        assert_eq!(kept.lines().count(), 1, "{kept}");
        assert!(kept.contains("!! error   evaluate x"), "{kept}");
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    /// A coloured banner: the colours stay, every other escape goes, the
    /// glyphs stay; a progress bar's carriage returns leave its last
    /// state; a sequence cut across two events is still one sequence once
    /// the line is whole.
    #[test]
    fn escapes_and_carriage_returns_are_cleaned() {
        let t = DapTrace::disabled();
        t.log_output(
            "stdout",
            "\x1b[1;32m\u{2588} READY\x1b[0m\x1b]0;title\x07 \x1b(B\x1b[2K!\n",
        );
        t.log_output("stdout", "\x1b[3");
        t.log_output("stdout", "1mred\x1b[0m\n");
        t.log_output("stderr", " 10%\r 50%\r100%\ndone\x07\n");
        assert_eq!(
            bodies(&t),
            [
                ".. stdout  \x1b[1;32m\u{2588} READY\x1b[0m !",
                ".. stdout  \x1b[31mred\x1b[0m",
                ".. stderr  100%",
                ".. stderr  done",
            ]
        );
        // A coloured progress line started over: its colour is kept.
        t.log_output("stderr", "\x1b[33m 42%\r 99%");
        t.flush_partial_output(Duration::ZERO);
        let last = bodies(&t).pop().unwrap();
        assert!(last.starts_with(".. stderr+ "), "{last:?}");
        assert_eq!(crate::sgr_segments(&last[PREFIX_COLS + 1..]).0, " 99%");
        let yellow = crate::sgr_segments(&last[PREFIX_COLS + 1..]).1;
        assert_eq!(yellow.len(), 1, "{last:?}");
        assert_eq!(yellow[0].2.fg, Some(crate::AnsiColor::Named(3)));
    }

    /// A colour set on one line and reset lines later: every line in
    /// between starts with it, so each trace line stands alone.
    #[test]
    fn a_colour_carries_across_lines() {
        let t = DapTrace::disabled();
        t.log_output("stdout", "\x1b[32m##\n##\n\n##\x1b[0m done\nplain\n");
        assert_eq!(
            bodies(&t),
            [
                ".. stdout  \x1b[32m##",
                ".. stdout  \x1b[32m##",
                ".. stdout  ",
                ".. stdout  \x1b[32m##\x1b[0m done",
                ".. stdout  plain",
            ]
        );
    }

    /// The style carries across events of one category (`print(GREEN +
    /// "x")`, then `print("y" + RESET)`), not into another category, and
    /// is forgotten when the session ends.
    #[test]
    fn a_colour_carries_across_events_of_one_category() {
        let t = DapTrace::disabled();
        t.log_output("stdout", "\x1b[32mx\n");
        t.log_output("stderr", "err\n");
        t.log_output("stdout", "y\x1b[0m\n");
        t.log_output("stdout", "z\n");
        t.log_output("stdout", "\x1b[1mopen\n");
        t.flush_partial_output(Duration::ZERO);
        t.log_output("stdout", "after\n");
        assert_eq!(
            bodies(&t),
            [
                ".. stdout  \x1b[32mx",
                ".. stderr  err",
                ".. stdout  \x1b[32my\x1b[0m",
                ".. stdout  z",
                ".. stdout  \x1b[1mopen",
                ".. stdout  after",
            ]
        );
        // A partial line logged early (another category's output came
        // first) under a colour: the rest of the line, arriving later,
        // is still under it.
        t.log_output("stdout", "\x1b[31mhalf");
        t.log_output("stderr", "e\n");
        t.log_output("stdout", "rest\x1b[0m\n");
        let b = bodies(&t);
        assert_eq!(
            b[b.len() - 3..],
            [
                ".. stdout+ \x1b[31mhalf".to_string(),
                ".. stderr  e".to_string(),
                ".. stdout  \x1b[31mrest\x1b[0m".to_string(),
            ]
        );
        // Other categories' waiting text is cleaned too.
        t.log_output("console", "\x1b[2Kc");
        t.log_output("stdout", "s\n");
        let b = bodies(&t);
        assert_eq!(b[b.len() - 2], ".. consol+ c");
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
        assert_eq!(bodies(&t), [".. stdout+ Name: "]);
        t.log_output("stdout", "half");
        t.log_output("stderr", "err\n");
        assert_eq!(
            bodies(&t)[1..],
            [".. stdout+ half".to_string(), ".. stderr  err".to_string()]
        );
    }

    /// K2 section 6: a `\r` progress bar flushed in pieces - each state
    /// after the first replaces the one before (`<`), the last one ends
    /// the line; a CRLF after an open line is no replace; another
    /// category's `\r` does not replace this one's line.
    #[test]
    fn a_carriage_return_after_an_open_line_replaces_it() {
        let t = DapTrace::disabled();
        t.log_output("stdout", " 10%");
        t.flush_partial_output(Duration::ZERO);
        t.log_output("stdout", "\r 50%");
        t.flush_partial_output(Duration::ZERO);
        t.log_output("stdout", "\r100%\nnext\n");
        t.log_output("stdout", "\rnot open: plain\n");
        assert_eq!(
            bodies(&t),
            [
                ".. stdout+  10%",
                ".. stdout<  50%",
                ".. stdout< 100%",
                ".. stdout  next",
                ".. stdout  not open: plain",
            ]
        );
        let t = DapTrace::disabled();
        t.log_output("stdout", "Name: ");
        t.flush_partial_output(Duration::ZERO);
        t.log_output("stdout", "\r\n");
        t.log_output("stderr", "\rerr\n");
        assert_eq!(
            bodies(&t),
            [".. stdout+ Name: ", ".. stdout  ", ".. stderr  err"]
        );
        // The tenth column of a long category.
        assert_eq!(output_prefix("console", '<'), ".. consol<");
        assert_eq!(output_prefix("console", ' '), ".. console");
    }
}
