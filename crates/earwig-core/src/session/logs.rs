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
use crate::logparse::{LineParser, ParsedLine, parse_access, parse_line, parse_oslog};
use crate::model::{
    AccessLog, Direction, Flow, FlowKind, HttpMessage, LogRecord, LogSource, Protocol, now_ms,
};
use crate::overview::StreamKind;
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
/// continuation lines (stack traces, panic messages; see [`LineParser`]).
pub(crate) struct LineSink {
    source: LogSource,
    parser: LineParser,
}

impl LineSink {
    pub(crate) fn new(source: LogSource) -> LineSink {
        LineSink {
            source,
            parser: LineParser::new(),
        }
    }

    fn record(&mut self, hub: &Hub, pid: u32, p: ParsedLine) -> LogRecord {
        let p = self.parser.follow(p);
        // The unified log is not the app's own output: no access lines.
        let access = if self.source == LogSource::UnifiedLog {
            None
        } else {
            parse_access(&p.message).or_else(|| parse_access(&p.raw))
        };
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
            access,
        }
    }

    pub(crate) fn parsed(&mut self, hub: &Hub, pid: u32, p: ParsedLine) {
        let rec = self.record(hub, pid, p);
        let flow = rec.access.as_ref().and_then(|a| access_flow(hub, &rec, a));
        hub.emit(Event::Log(rec));
        if let Some(f) = flow {
            hub.emit(Event::Flow(Box::new(f)));
        }
    }

    pub(crate) fn line(&mut self, hub: &Hub, pid: u32, line: &str) {
        self.parsed(hub, pid, parse_line(line));
    }
}

/// A Traffic row for an access-log line, when no packet capture runs and
/// the request did not come through earwig's tap (which shows it in
/// full already).
pub(super) fn access_flow(hub: &Hub, rec: &LogRecord, a: &AccessLog) -> Option<Flow> {
    use std::sync::atomic::Ordering;
    if !hub.access_rows.load(Ordering::Relaxed) {
        return None;
    }
    let client: Option<std::net::SocketAddr> = a.client.as_deref().and_then(|c| {
        c.parse().ok().or_else(|| {
            c.parse::<std::net::IpAddr>()
                .ok()
                .map(|ip| std::net::SocketAddr::new(ip, 0))
        })
    });
    if client.is_some_and(|c| hub.is_tap_client(c)) {
        return None;
    }
    // The app's listening address, from the overview (first port).
    let local = {
        let g = hub.lock();
        g.overview
            .as_ref()
            .and_then(|o| o.network.listening.first())
            .and_then(|l| format!("127.0.0.1:{}", l.port).parse().ok())
    }
    .unwrap_or_else(|| std::net::SocketAddr::from(([127, 0, 0, 1], 0)));
    let remote = client.unwrap_or_else(|| std::net::SocketAddr::from(([0, 0, 0, 0], 0)));
    let end = rec.ts_ms;
    let start = end.saturating_sub(a.duration_us.unwrap_or(0) / 1000);
    let request = HttpMessage {
        is_request: true,
        method: Some(a.method.clone()),
        path: Some(a.path.clone()),
        version: a.version.clone().unwrap_or_default(),
        ts_ms: start,
        complete: true,
        ..HttpMessage::default()
    };
    let response = HttpMessage {
        is_request: false,
        status: a.status,
        version: a.version.clone().unwrap_or_default(),
        body_len: a.bytes,
        ts_ms: end,
        complete: true,
        ..HttpMessage::default()
    };
    Some(Flow {
        id: hub.flow_id(),
        ts_ms: start,
        protocol: Protocol::Tcp,
        local,
        remote,
        direction: Direction::Inbound,
        kind: FlowKind::AccessLog,
        pid: Some(rec.pid),
        bytes_out: a.bytes.unwrap_or(0),
        bytes: a.bytes.unwrap_or(0),
        end_ms: Some(end),
        http: Some(request),
        response: Some(response),
        note: Some(format!(
            "from the app's access log ({}): no headers or bodies",
            a.format
        )),
        ..Flow::default()
    })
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
            let mut found = open_log_files(&pids, &mut use_lsof);
            // stdout/stderr redirected to a file (`app > out.txt`) are the
            // app's output whatever the file is called.
            if !launched {
                let streams = {
                    let g = hub.lock();
                    g.overview
                        .as_ref()
                        .map(|o| [o.process.stdout.clone(), o.process.stderr.clone()])
                };
                for s in streams.into_iter().flatten() {
                    if s.kind == StreamKind::File
                        && let Some(p) = s.path
                        && !found.iter().any(|(_, f)| *f == p)
                    {
                        found.push((hub.pid, p));
                    }
                }
            }
            for (pid, path) in found {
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
                // Where the app writes decides whether the unified log is
                // worth following unasked: a program whose output goes to
                // a terminal, a pipe or a file prints its logs there, and
                // the unified log would only be system noise passed off
                // as its output.
                let [_, out, err] = crate::platform::std_streams(hub.pid);
                let prints_somewhere = [&out, &err].iter().any(|s| {
                    matches!(
                        s.kind,
                        StreamKind::Terminal
                            | StreamKind::Pipe
                            | StreamKind::File
                            | StreamKind::Socket
                    )
                });
                let start = match opts.unified_log {
                    UnifiedLog::Always => true,
                    UnifiedLog::Never => false,
                    UnifiedLog::Auto => tails.is_empty() && !launched && !prints_somewhere,
                };
                if start {
                    start_oslog(&hub);
                } else if !launched && tails.is_empty() {
                    if let Some(why) = output_notice(hub.pid, &out, &err) {
                        hub.notice(NoticeLevel::Warn, why);
                    } else {
                        hub.notice(
                            NoticeLevel::Info,
                            "no log files open; the macOS unified log is not followed (turn it on in the Logs tab or with --unified-log always)",
                        );
                    }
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

/// Why the app's output cannot be read, for a notice; `None` when it can
/// (or nothing useful can be said).
fn output_notice(
    pid: u32,
    out: &crate::overview::StdStream,
    err: &crate::overview::StdStream,
) -> Option<String> {
    let s = [out, err].into_iter().find(|s| {
        matches!(
            s.kind,
            StreamKind::Terminal | StreamKind::Pipe | StreamKind::Null
        )
    })?;
    Some(match s.kind {
        StreamKind::Terminal => format!(
            "this app prints to its terminal ({}); macOS does not let another program read that. Restart it under earwig to see its output (`earwig restart {pid}`, or Restart in the window)",
            s.path.as_deref().unwrap_or("a tty")
        ),
        StreamKind::Pipe => format!(
            "this app's output goes through a pipe{}; earwig cannot read it there. Restart it under earwig to see its output (`earwig restart {pid}`)",
            s.peer
                .as_ref()
                .map(|p| format!(" to {}", p.label()))
                .unwrap_or_default()
        ),
        _ => format!(
            "this app discards its output (/dev/null). Restart it under earwig to see it (`earwig restart {pid}`)"
        ),
    })
}

/// Start following the unified log, unless it already runs.
pub(crate) fn start_oslog(hub: &Arc<Hub>) {
    if hub
        .oslog
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
        || hub.stopping()
    {
        return;
    }
    let h = Arc::clone(hub);
    let _ = std::thread::Builder::new()
        .name("earwig-oslog".into())
        .spawn(move || run_oslog(h));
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
    {
        let mut slot = hub.oslog.lock().unwrap_or_else(|e| e.into_inner());
        if hub.stopping() || slot.is_some() {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        *slot = Some(child);
    }
    hub.notice(
        NoticeLevel::Info,
        format!(
            "following the macOS unified log (log stream --process {}): a secondary source, what the app sends to os_log, not its stdout",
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
