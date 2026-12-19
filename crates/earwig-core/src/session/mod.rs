//! A session watches one process: its connections, traffic (with packet
//! capture) and logs, as an event stream plus queryable state.
//!
//! Each session owns its threads and state; any number can run at once.
//! Dropping a session stops its threads and kills any process it launched.

#[cfg(feature = "pcap")]
mod capture;
mod conns;
mod hub;
mod logs;

use std::ffi::OsStr;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub use logs::is_log_like;

use crate::aws_ranges::AwsRanges;
use crate::caps::{Capabilities, Mode, capabilities};
use crate::error::{Error, Result};
use crate::event::{Envelope, ExitInfo, Notice, SessionInfo};
use crate::model::{Connection, Flow, LogRecord, LogSource, ProcessInfo, now_ms};
use crate::platform;
use crate::table::{ConnColumn, FlowColumn, LogColumn, Query};
use conns::Tracker;
use hub::Hub;

/// Work to finish (flush packet capture) before `exited` is emitted.
pub(crate) type Finisher = Box<dyn FnOnce() + Send>;

/// When to follow the macOS unified log (`log stream --process`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnifiedLog {
    /// Only for attached processes that have no log files open.
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, Debug)]
pub struct SessionOptions {
    /// Poll sockets for connections.
    pub connections: bool,
    /// Capture packets when this build and machine allow it (full mode;
    /// see [`crate::capabilities`]). Needs `connections`, which tells
    /// capture which sockets are the process's.
    pub capture: bool,
    /// Tail log files (and the unified log, per `unified_log`).
    pub logs: bool,
    pub unified_log: UnifiedLog,
    /// Also watch the process's children (e.g. `npm start` → `node`).
    pub include_children: bool,
    /// How often sockets are polled.
    pub poll_interval: Duration,
    /// When a log file is first found, start this many bytes before its
    /// end so recent lines show up.
    pub log_backfill_bytes: u64,
    pub max_connections: usize,
    /// Traffic rows (flows) kept; the oldest are dropped first.
    pub max_flows: usize,
    pub max_logs: usize,
    /// For `launch`: give the child this process's stdin (for an
    /// interactive `earwig run`). Otherwise stdin is `/dev/null`.
    pub inherit_stdin: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        SessionOptions {
            connections: true,
            capture: true,
            logs: true,
            unified_log: UnifiedLog::Auto,
            include_children: true,
            poll_interval: Duration::from_millis(500),
            log_backfill_bytes: 16 * 1024,
            max_connections: 10_000,
            max_flows: 20_000,
            max_logs: 50_000,
            inherit_stdin: false,
        }
    }
}

/// A watched process. See the crate docs for an example.
pub struct Session {
    hub: Arc<Hub>,
}

fn session_info(process: ProcessInfo, launched: bool) -> SessionInfo {
    SessionInfo {
        session: format!("{}-{}", process.pid, now_ms()),
        process,
        launched,
        capabilities: capabilities(),
        earwig_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn spawn_named(name: &str, f: impl FnOnce() + Send + 'static) {
    // Thread creation only fails when the OS is out of resources; the
    // session then simply lacks that source.
    let _ = thread::Builder::new().name(name.into()).spawn(f);
}

impl Session {
    /// Watch a running process.
    pub fn attach(pid: u32) -> Result<Session> {
        Session::attach_with(pid, SessionOptions::default())
    }

    pub fn attach_with(pid: u32, opts: SessionOptions) -> Result<Session> {
        if !platform::is_alive(pid) {
            return Err(Error::NoSuchProcess(pid));
        }
        let process = platform::process_info(pid).ok_or(Error::NoSuchProcess(pid))?;
        let s = Session::start(session_info(process, false), &opts);
        s.start_network(opts, false);
        Ok(s)
    }

    /// Start a program under earwig: its stdout and stderr become log
    /// lines, and it is killed when the session is dropped.
    pub fn launch<S: AsRef<OsStr>>(command: &[S]) -> Result<Session> {
        Session::launch_with(command, SessionOptions::default())
    }

    pub fn launch_with<S: AsRef<OsStr>>(command: &[S], opts: SessionOptions) -> Result<Session> {
        let (program, args) = command.split_first().ok_or(Error::EmptyCommand)?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(if opts.inherit_stdin {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| Error::Spawn {
                program: program.as_ref().to_string_lossy().into_owned(),
                source,
            })?;
        let pid = child.id();
        let joined = command
            .iter()
            .map(|s| s.as_ref().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        let process = platform::process_info(pid)
            .map(|mut p| {
                if p.command.is_empty() {
                    p.command = joined.clone();
                }
                p
            })
            .unwrap_or_else(|| ProcessInfo {
                pid,
                name: program.as_ref().to_string_lossy().into_owned(),
                command: joined,
                path: None,
            });
        let s = Session::start(session_info(process, true), &opts);

        let (done_tx, done_rx) = mpsc::channel::<()>();
        for (source, pipe) in [
            (
                LogSource::Stdout,
                child
                    .stdout
                    .take()
                    .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            ),
            (
                LogSource::Stderr,
                child
                    .stderr
                    .take()
                    .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            ),
        ] {
            let Some(pipe) = pipe else { continue };
            let hub = Arc::clone(&s.hub);
            let done = done_tx.clone();
            spawn_named("earwig-pipe", move || {
                logs::run_pipe(hub, pid, source, pipe);
                let _ = done.send(());
            });
        }
        drop(done_tx);

        let hub = Arc::clone(&s.hub);
        spawn_named("earwig-wait", move || {
            let status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) if hub.stopping() => {
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(50)),
                    Err(_) => break None,
                }
            };
            // Let the pipe readers drain what the process wrote last; a
            // grandchild holding the pipes open must not block forever.
            for _ in 0..2 {
                if done_rx.recv_timeout(Duration::from_secs(2)).is_err() {
                    break;
                }
            }
            use std::os::unix::process::ExitStatusExt;
            hub.set_pending_exit(ExitInfo {
                code: status.and_then(|s| s.code()),
                signal: status.and_then(|s| s.signal()),
            });
        });

        s.start_network(opts, true);
        Ok(s)
    }

    /// Socket polling, plus packet capture in full mode.
    fn start_network(&self, opts: SessionOptions, launched: bool) {
        let ranges = Arc::new(AwsRanges::embedded());
        let tracker = Arc::new(Mutex::new(Tracker::new(Some(Arc::clone(&ranges)))));
        let full = self.hub.lock().info.capabilities.mode == Mode::Full;
        let finish: Option<Finisher> = if opts.capture && opts.connections && full {
            #[cfg(feature = "pcap")]
            {
                capture::start(Arc::clone(&self.hub), Arc::clone(&tracker), ranges)
            }
            #[cfg(not(feature = "pcap"))]
            {
                drop(ranges);
                None
            }
        } else {
            None
        };
        let hub = Arc::clone(&self.hub);
        spawn_named("earwig-poll", move || {
            conns::run(hub, opts, launched, tracker, finish)
        });
    }

    fn start(info: SessionInfo, opts: &SessionOptions) -> Session {
        let launched = info.launched;
        let hub = Arc::new(Hub::new(
            info,
            opts.max_connections,
            opts.max_flows,
            opts.max_logs,
        ));
        if opts.logs {
            let h = Arc::clone(&hub);
            let o = opts.clone();
            spawn_named("earwig-files", move || logs::run_files(h, o, launched));
        }
        Session { hub }
    }

    /// Unique id of this session (also in every envelope).
    pub fn id(&self) -> &str {
        &self.hub.session
    }

    pub fn pid(&self) -> u32 {
        self.hub.pid
    }

    pub fn info(&self) -> SessionInfo {
        self.hub.lock().info.clone()
    }

    pub fn capabilities(&self) -> Capabilities {
        self.hub.lock().info.capabilities.clone()
    }

    /// Events from now on, preceded by the current state: `started`,
    /// notices so far, every stored connection, flow and log line, and `exited`
    /// if the process has already ended. `seq` in the envelopes counts this
    /// receiver's lines from 0 with no gaps.
    ///
    /// The receiver disconnects when the session is dropped.
    pub fn subscribe(&self) -> Receiver<Envelope> {
        self.hub.subscribe()
    }

    /// Connections matching `query`, sorted as it asks.
    pub fn connections(&self, query: &Query<ConnColumn>) -> Vec<Connection> {
        self.hub.lock().connections.query(query, now_ms())
    }

    /// Traffic (flows) matching `query`, sorted as it asks. Empty in
    /// reduced mode.
    pub fn flows(&self, query: &Query<FlowColumn>) -> Vec<Flow> {
        self.hub.lock().flows.query(query, now_ms())
    }

    pub fn flow_count(&self) -> usize {
        self.hub.lock().flows.len()
    }

    pub fn clear_flows(&self) {
        self.hub.lock().flows.clear();
    }

    /// Log lines matching `query`, sorted as it asks.
    pub fn logs(&self, query: &Query<LogColumn>) -> Vec<LogRecord> {
        self.hub.lock().logs.query(query, now_ms())
    }

    pub fn notices(&self) -> Vec<Notice> {
        self.hub.lock().notices.clone()
    }

    pub fn connection_count(&self) -> usize {
        self.hub.lock().connections.len()
    }

    pub fn log_count(&self) -> usize {
        self.hub.lock().logs.len()
    }

    /// Forget stored connections. Open ones reappear on their next change.
    pub fn clear_connections(&self) {
        self.hub.lock().connections.clear();
    }

    pub fn clear_logs(&self) {
        self.hub.lock().logs.clear();
    }

    /// How the process ended, once it has.
    pub fn exit_info(&self) -> Option<ExitInfo> {
        self.hub.lock().exited.clone()
    }

    /// True until the process exits or the session is stopped.
    pub fn is_running(&self) -> bool {
        !self.hub.stopping() && !self.hub.exited()
    }

    /// Stop watching. Kills a launched process. Idempotent; also done on
    /// drop.
    pub fn stop(&self) {
        self.hub.stop();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.hub.stop();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::event::Event;
    use crate::model::Level;
    use std::time::Instant;

    fn collect_until(
        rx: &Receiver<Envelope>,
        timeout: Duration,
        mut done: impl FnMut(&[Envelope]) -> bool,
    ) -> Vec<Envelope> {
        let deadline = Instant::now() + timeout;
        let mut got = Vec::new();
        while Instant::now() < deadline && !done(&got) {
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) {
                got.push(e);
            }
        }
        got
    }

    #[test]
    fn launch_captures_output_as_parsed_logs() {
        let opts = SessionOptions {
            connections: false,
            ..Default::default()
        };
        let s = Session::launch_with(
            &[
                "/bin/sh",
                "-c",
                r#"echo 'INFO starting up'; echo '{"level":"error","msg":"bad thing"}' >&2; echo plain; exit 3"#,
            ],
            opts,
        )
        .unwrap();
        let rx = s.subscribe();
        let got = collect_until(&rx, Duration::from_secs(10), |g| {
            g.iter().any(|e| matches!(e.event, Event::Exited(_)))
        });
        assert!(matches!(got[0].event, Event::Started(_)));
        for (i, e) in got.iter().enumerate() {
            assert_eq!(e.seq, i as u64);
            assert_eq!(e.schema, crate::SCHEMA_VERSION);
        }
        let logs: Vec<&LogRecord> = got
            .iter()
            .filter_map(|e| match &e.event {
                Event::Log(l) => Some(l),
                _ => None,
            })
            .collect();
        assert_eq!(logs.len(), 3, "{logs:#?}");
        let info = logs.iter().find(|l| l.message == "starting up").unwrap();
        assert_eq!(
            (info.level, &info.source),
            (Level::Info, &LogSource::Stdout)
        );
        let err = logs.iter().find(|l| l.message == "bad thing").unwrap();
        assert_eq!((err.level, &err.source), (Level::Error, &LogSource::Stderr));
        assert!(
            logs.iter()
                .any(|l| l.message == "plain" && l.level == Level::Unknown)
        );
        let exit = got
            .iter()
            .find_map(|e| match &e.event {
                Event::Exited(x) => Some(x.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(exit.code, Some(3));
        assert!(!s.is_running());
        // Query API sees the same rows, sorted.
        let q = Query::default().sorted(LogColumn::Level, crate::table::SortDir::Desc);
        assert_eq!(s.logs(&q)[0].message, "bad thing");
    }

    #[test]
    fn attach_sees_connections_and_log_file() {
        use std::io::Write;
        use std::net::{TcpListener, TcpStream};

        // This test process is the watched process.
        let dir = std::env::temp_dir().join(format!("earwig-sess-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("app.log");
        let mut log = std::fs::File::create(&log_path).unwrap();
        writeln!(log, "INFO before attach").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let opts = SessionOptions {
            poll_interval: Duration::from_millis(200),
            unified_log: UnifiedLog::Never,
            ..Default::default()
        };
        let s = Session::attach_with(std::process::id(), opts).unwrap();
        let rx = s.subscribe();
        let _client = TcpStream::connect(addr).unwrap();
        let (_server, _) = listener.accept().unwrap();
        writeln!(log, "{{\"level\":\"warn\",\"msg\":\"after attach\"}}").unwrap();
        log.flush().unwrap();

        let got = collect_until(&rx, Duration::from_secs(15), |g| {
            let conns = g
                .iter()
                .filter(|e| matches!(&e.event, Event::Connection(c) if c.remote == addr || c.local == addr))
                .count();
            let after = g
                .iter()
                .any(|e| matches!(&e.event, Event::Log(l) if l.message == "after attach"));
            conns >= 2 && after
        });
        let conns: Vec<&Connection> = got
            .iter()
            .filter_map(|e| match &e.event {
                Event::Connection(c) => Some(c),
                _ => None,
            })
            .collect();
        let out = conns
            .iter()
            .find(|c| c.remote == addr)
            .expect("outbound side");
        assert_eq!(out.direction, crate::model::Direction::Outbound);
        assert_eq!(out.host.as_deref(), Some("localhost"));
        let inb = conns
            .iter()
            .find(|c| c.local == addr)
            .expect("inbound side");
        assert_eq!(inb.direction, crate::model::Direction::Inbound);
        let warn = got
            .iter()
            .find_map(|e| match &e.event {
                Event::Log(l) if l.message == "after attach" => Some(l.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(warn.level, Level::Warn);
        assert!(matches!(warn.source, LogSource::File { .. }));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_to_missing_pid_fails() {
        assert!(matches!(
            Session::attach(999_999),
            Err(Error::NoSuchProcess(999_999))
        ));
    }
}
