//! Shared state of one session: the stored rows, the subscribers, and the
//! stop flag every worker thread watches.

use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};

use crate::event::{Envelope, Event, ExitInfo, Notice, NoticeLevel, SCHEMA_VERSION, SessionInfo};
use crate::model::{Connection, Flow, LogRecord, now_ms};
use crate::table::TableData;

const MAX_NOTICES: usize = 200;

pub(crate) struct Inner {
    pub(crate) info: SessionInfo,
    pub(crate) connections: TableData<Connection>,
    pub(crate) flows: TableData<Flow>,
    pub(crate) logs: TableData<LogRecord>,
    pub(crate) notices: Vec<Notice>,
    pub(crate) exited: Option<ExitInfo>,
    /// Each subscriber with the seq of the next line it will receive.
    subscribers: Vec<(Sender<Envelope>, u64)>,
}

pub(crate) struct Hub {
    pub(crate) session: String,
    pub(crate) pid: u32,
    inner: Mutex<Inner>,
    stop: AtomicBool,
    next_id: AtomicU64,
    /// Helper processes (`log stream`) to kill when the session stops.
    helpers: Mutex<Vec<Child>>,
    /// Set by the thread that saw the launched process end; the poll thread
    /// closes the connections and then emits `exited`, so `exited` is
    /// always the last event about the process.
    pending_exit: Mutex<Option<ExitInfo>>,
}

impl Hub {
    pub(crate) fn new(
        info: SessionInfo,
        max_connections: usize,
        max_flows: usize,
        max_logs: usize,
    ) -> Hub {
        Hub {
            session: info.session.clone(),
            pid: info.process.pid,
            inner: Mutex::new(Inner {
                info,
                connections: TableData::new(max_connections),
                flows: TableData::new(max_flows),
                logs: TableData::new(max_logs),
                notices: Vec::new(),
                exited: None,
                subscribers: Vec::new(),
            }),
            stop: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            helpers: Mutex::new(Vec::new()),
            pending_exit: Mutex::new(None),
        }
    }

    /// The launched process ended; the poll thread finishes up.
    pub(crate) fn set_pending_exit(&self, info: ExitInfo) {
        *self.pending_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
    }

    pub(crate) fn take_pending_exit(&self) -> Option<ExitInfo> {
        self.pending_exit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn has_pending_exit(&self) -> bool {
        self.pending_exit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking worker must not take the session down with it.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let mut helpers = self.helpers.lock().unwrap_or_else(|e| e.into_inner());
        for mut c in helpers.drain(..) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub(crate) fn add_helper(&self, child: Child) {
        let mut helpers = self.helpers.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopping() {
            let mut c = child;
            let _ = c.kill();
            let _ = c.wait();
        } else {
            helpers.push(child);
        }
    }

    pub(crate) fn exited(&self) -> bool {
        self.lock().exited.is_some()
    }

    fn envelope(&self, seq: u64, event: Event) -> Envelope {
        Envelope {
            schema: SCHEMA_VERSION,
            session: self.session.clone(),
            seq,
            pid: self.pid,
            ts_ms: now_ms(),
            event,
        }
    }

    /// Store an event and send it to every subscriber. Nothing is sent
    /// after `exited`: it is always the last event.
    pub(crate) fn emit(&self, event: Event) {
        let mut g = self.lock();
        if g.exited.is_some() {
            return;
        }
        match &event {
            Event::Connection(c) => {
                g.connections.upsert(c.clone());
            }
            Event::Log(l) => {
                g.logs.upsert(l.clone());
            }
            Event::Flow(f) => {
                g.flows.upsert((**f).clone());
            }
            Event::Notice(n) => {
                if g.notices.len() >= MAX_NOTICES {
                    g.notices.remove(0);
                }
                g.notices.push(n.clone());
            }
            Event::Exited(e) => {
                g.exited = Some(e.clone());
            }
            _ => {}
        }
        let mut subs = std::mem::take(&mut g.subscribers);
        subs.retain_mut(|(tx, seq)| {
            let ok = tx.send(self.envelope(*seq, event.clone())).is_ok();
            *seq += 1;
            ok
        });
        g.subscribers = subs;
    }

    pub(crate) fn notice(&self, level: NoticeLevel, message: impl Into<String>) {
        self.emit(Event::Notice(Notice {
            level,
            message: message.into(),
        }));
    }

    /// A receiver that first gets the current state (`started`, notices,
    /// every stored connection, flow and log line, `exited` if the process has
    /// ended), then live events. Holding the lock while replaying means no
    /// event is missed or duplicated.
    pub(crate) fn subscribe(&self) -> Receiver<Envelope> {
        let (tx, rx) = mpsc::channel();
        let mut g = self.lock();
        let mut replay: Vec<Event> = vec![Event::Started(g.info.clone())];
        replay.extend(g.notices.iter().cloned().map(Event::Notice));
        replay.extend(g.connections.rows().iter().cloned().map(Event::Connection));
        replay.extend(
            g.flows
                .rows()
                .iter()
                .cloned()
                .map(|f| Event::Flow(Box::new(f))),
        );
        replay.extend(g.logs.rows().iter().cloned().map(Event::Log));
        if let Some(e) = &g.exited {
            replay.push(Event::Exited(e.clone()));
        }
        let mut seq = 0;
        for ev in replay {
            let _ = tx.send(self.envelope(seq, ev));
            seq += 1;
        }
        g.subscribers.push((tx, seq));
        rx
    }
}
