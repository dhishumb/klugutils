//! Log sources: log files the process has open, the unified log, and the
//! stdout/stderr of launched processes.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::conns::nap;
use super::hub::Hub;
use super::{SessionOptions, UnifiedLog};
use crate::event::{Event, NoticeLevel};
use crate::logparse::{ParsedLine, parse_line, parse_oslog};
use crate::model::{Level, LineFormat, LogRecord, LogSource, now_ms};
use crate::platform;

/// Whether an open file looks like a log the process writes.
pub fn is_log_like(path: &str, writable: bool) -> bool {
    if !writable {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    const SKIP_PREFIX: [&str; 5] = [
        "/dev/",
        "/system/",
        "/usr/lib/",
        "/private/var/db/",
        "/library/caches/",
    ];
    if SKIP_PREFIX.iter().any(|p| lower.starts_with(p)) {
        return false;
    }
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    const SKIP_EXT: [&str; 12] = [
        ".db", ".sqlite", ".sqlite3", "-wal", "-shm", "-journal", ".lock", ".pid", ".dylib", ".so",
        ".jar", ".tmp",
    ];
    if SKIP_EXT.iter().any(|e| name.ends_with(e)) {
        return false;
    }
    let ext_log = [".log", ".out", ".err", ".jsonl", ".ndjson"]
        .iter()
        .any(|e| name.ends_with(e));
    let in_log_dir = lower.contains("/log/") || lower.contains("/logs/");
    ext_log || name.contains(".log.") || in_log_dir
}

/// Builds records for one source, carrying level and target over to
/// indented continuation lines (stack traces).
pub(crate) struct LineSink {
    source: LogSource,
    last: Option<(Level, Option<String>)>,
}

impl LineSink {
    pub(crate) fn new(source: LogSource) -> LineSink {
        LineSink { source, last: None }
    }

    fn record(&mut self, hub: &Hub, pid: u32, mut p: ParsedLine) -> LogRecord {
        let continuation = p.format == LineFormat::Raw
            && (p.raw.starts_with(' ') || p.raw.starts_with('\t'))
            && !p.raw.trim().is_empty();
        if continuation {
            if let Some((level, target)) = &self.last {
                p.level = *level;
                p.target = target.clone();
            }
        } else {
            self.last = Some((p.level, p.target.clone()));
        }
        LogRecord {
            id: hub.next_id(),
            pid,
            ts_ms: p.ts_ms.unwrap_or_else(now_ms),
            level: p.level,
            source: self.source.clone(),
            target: p.target,
            message: p.message,
            fields: p.fields,
            format: p.format,
            raw: p.raw,
        }
    }

    pub(crate) fn parsed(&mut self, hub: &Hub, pid: u32, p: ParsedLine) {
        let rec = self.record(hub, pid, p);
        hub.emit(Event::Log(rec));
    }

    pub(crate) fn line(&mut self, hub: &Hub, pid: u32, line: &str) {
        self.parsed(hub, pid, parse_line(line));
    }
}

/// Follows one file from where it was opened.
struct Tail {
    pid: u32,
    path: String,
    file: File,
    ino: u64,
    pos: u64,
    partial: Vec<u8>,
    /// Opened mid-file: the first line read is partial and is dropped.
    skip_first: bool,
    sink: LineSink,
}

impl Tail {
    fn open(path: &str, pid: u32, backfill: u64) -> std::io::Result<Tail> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let start = meta.len().saturating_sub(backfill);
        file.seek(SeekFrom::Start(start))?;
        Ok(Tail {
            pid,
            path: path.to_string(),
            file,
            ino: meta.ino(),
            pos: start,
            partial: Vec::new(),
            skip_first: start > 0,
            sink: LineSink::new(LogSource::File {
                path: path.to_string(),
            }),
        })
    }

    /// Emit lines appended since the last read.
    fn read_new(&mut self, hub: &Hub) {
        let Ok(meta) = self.file.metadata() else {
            return;
        };
        let len = meta.len();
        if len < self.pos {
            // truncated: start over
            self.pos = 0;
            self.partial.clear();
            self.skip_first = false;
            if self.file.seek(SeekFrom::Start(0)).is_err() {
                return;
            }
        }
        if len == self.pos {
            return;
        }
        let mut buf = Vec::new();
        if (&mut self.file)
            .take(len - self.pos)
            .read_to_end(&mut buf)
            .is_err()
        {
            return;
        }
        self.pos += buf.len() as u64;
        self.partial.extend_from_slice(&buf);
        let mut start = 0;
        while let Some(nl) = self.partial[start..].iter().position(|b| *b == b'\n') {
            let end = start + nl;
            if self.skip_first {
                self.skip_first = false;
            } else {
                let line = String::from_utf8_lossy(&self.partial[start..end]).into_owned();
                self.sink.line(hub, self.pid, &line);
            }
            start = end + 1;
        }
        self.partial.drain(..start);
    }

    /// The path now names a different file (rotated): follow the new one
    /// from its start.
    fn rotated(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| m.ino() != self.ino)
    }
}

fn open_log_files(pids: &[u32], use_lsof: &mut bool) -> Vec<(u32, String)> {
    let files = if *use_lsof {
        platform::lsof_open_files(pids)
    } else {
        match platform::open_files(pids) {
            Ok(f) => Ok(f),
            Err(_) => {
                *use_lsof = true;
                platform::lsof_open_files(pids)
            }
        }
    };
    let mut out: Vec<(u32, String)> = files
        .unwrap_or_default()
        .into_iter()
        .filter(|f| is_log_like(&f.path, f.writable))
        .map(|f| (f.pid, f.path))
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

const RESCAN: Duration = Duration::from_secs(3);
const READ_EVERY: Duration = Duration::from_millis(250);

/// The file thread: rescans open files, tails log-like ones, and starts the
/// unified log when the policy says so.
pub(crate) fn run_files(hub: Arc<Hub>, opts: SessionOptions, launched: bool) {
    let mut tails: HashMap<String, Tail> = HashMap::new();
    let mut use_lsof = false;
    let mut last_scan: Option<Instant> = None;
    let mut oslog_decided = false;
    loop {
        let stopping = hub.stopping();
        if !stopping && last_scan.is_none_or(|t| t.elapsed() >= RESCAN) {
            last_scan = Some(Instant::now());
            let mut pids = vec![hub.pid];
            if opts.include_children {
                pids.extend(platform::descendants(hub.pid));
            }
            for (pid, path) in open_log_files(&pids, &mut use_lsof) {
                if let Some(t) = tails.get(&path)
                    && !t.rotated()
                {
                    continue;
                }
                // New, or rotated: (re)open. A rotated file is read from its
                // start; a newly found one from a little before its end.
                let backfill = if tails.contains_key(&path) {
                    u64::MAX
                } else {
                    opts.log_backfill_bytes
                };
                match Tail::open(&path, pid, backfill) {
                    Ok(t) => {
                        if !tails.contains_key(&path) {
                            hub.notice(NoticeLevel::Info, format!("tailing {path}"));
                        }
                        tails.insert(path, t);
                    }
                    Err(e) => hub.notice(NoticeLevel::Warn, format!("cannot read {path}: {e}")),
                }
            }
            if !oslog_decided {
                oslog_decided = true;
                let start = match opts.unified_log {
                    UnifiedLog::Always => true,
                    UnifiedLog::Never => false,
                    UnifiedLog::Auto => tails.is_empty() && !launched,
                };
                if start {
                    let h = Arc::clone(&hub);
                    let _ = std::thread::Builder::new()
                        .name("earwig-oslog".into())
                        .spawn(move || run_oslog(h));
                } else if tails.is_empty() && !launched {
                    hub.notice(NoticeLevel::Info, "no log files open; unified log disabled");
                }
            }
        }
        for t in tails.values_mut() {
            t.read_new(&hub);
        }
        if stopping {
            return;
        }
        nap(&hub, READ_EVERY);
    }
}

/// Follow `log stream --process <pid>`.
fn run_oslog(hub: Arc<Hub>) {
    let mut child = match Command::new(platform::LOG)
        .args([
            "stream",
            "--process",
            &hub.pid.to_string(),
            "--style",
            "ndjson",
            "--level",
            "info",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            hub.notice(NoticeLevel::Warn, format!("unified log unavailable: {e}"));
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return;
    };
    hub.add_helper(child);
    hub.notice(
        NoticeLevel::Info,
        format!(
            "no log files open; following the unified log (log stream --process {})",
            hub.pid
        ),
    );
    let mut sink = LineSink::new(LogSource::UnifiedLog);
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if hub.stopping() {
            break;
        }
        if let Some(p) = parse_oslog(&line) {
            sink.parsed(&hub, hub.pid, p);
        }
    }
}

/// Read a launched process's stdout or stderr until EOF.
pub(crate) fn run_pipe(hub: Arc<Hub>, pid: u32, source: LogSource, pipe: impl Read) {
    let mut sink = LineSink::new(source);
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                sink.line(&hub, pid, &line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_like_paths() {
        let yes = [
            "/var/log/app/app.log",
            "/Users/me/proj/server.out",
            "/Users/me/proj/logs/current",
            "/tmp/app.log.2024-05-01",
            "/Users/me/proj/events.jsonl",
        ];
        for p in yes {
            assert!(is_log_like(p, true), "{p}");
            assert!(!is_log_like(p, false), "read-only {p}");
        }
        let no = [
            "/Users/me/proj/data.sqlite",
            "/Users/me/proj/logs/index.db",
            "/usr/lib/libfoo.dylib",
            "/dev/ttys001",
            "/Users/me/proj/config.toml",
            "/Users/me/proj/app.pid",
        ];
        for p in no {
            assert!(!is_log_like(p, true), "{p}");
        }
    }
}
