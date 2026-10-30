//! Browsing history in SQLite with qutebrowser's schema (`History`, `CompletionHistory`), so
//! an existing `history.sqlite` can be copied over. All database work runs on one worker
//! thread; the main thread only pushes operations and keeps the in-memory completion list.
//! The worker exits after `IDLE_EXIT` without work and the next operation starts a new one,
//! so an idle browser keeps no thread (or open database) for history.

use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long the worker waits for an operation before it exits.
const IDLE_EXIT: Duration = Duration::from_secs(20);

/// The running worker's sender, if one runs. The worker takes the lock for its last look
/// at its queue before it exits, and `send` holds it while it sends, so an operation never
/// lands in a channel nobody reads.
type Slot = Arc<Mutex<Option<mpsc::Sender<Op>>>>;

#[derive(Debug, Clone)]
pub struct Entry {
    pub url: String,
    pub title: String,
    /// Unix seconds of the last visit.
    pub atime: i64,
    /// Number of recorded visits (rows in `History`).
    pub visits: u32,
}

enum Op {
    Visit {
        url: String,
        title: String,
        atime: i64,
    },
    Title {
        url: String,
        title: String,
    },
    Clear,
    Delete {
        url: String,
    },
}

pub struct History {
    path: PathBuf,
    worker: Slot,
    /// `IDLE_EXIT` (shorter in tests).
    idle: Duration,
    /// Completion entries by URL; the worker sends the initial load as `UserEvent::HistoryLoaded`.
    entries: HashMap<String, Entry>,
    pub loaded: bool,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl History {
    /// Open (or create) `path` on a worker thread. The initial completion list arrives later
    /// as a `UserEvent::HistoryLoaded`.
    pub fn open(path: PathBuf) -> Self {
        Self::open_with_idle(path, IDLE_EXIT)
    }

    fn open_with_idle(path: PathBuf, idle: Duration) -> Self {
        let history = Self {
            path,
            worker: Arc::new(Mutex::new(None)),
            idle,
            entries: HashMap::new(),
            loaded: false,
        };
        let tx = history.start_worker(None);
        *history.worker.lock().unwrap() = Some(tx);
        history
    }

    /// Start a worker: the first one (`first` None) loads the completion list, later ones
    /// apply `first` and whatever follows.
    fn start_worker(&self, first: Option<Op>) -> mpsc::Sender<Op> {
        let (tx, rx) = mpsc::channel::<Op>();
        let load = first.is_none();
        if let Some(op) = first {
            let _ = tx.send(op);
        }
        let (path, slot, idle) = (self.path.clone(), self.worker.clone(), self.idle);
        std::thread::Builder::new()
            .name("history".into())
            .spawn(move || worker(path, rx, slot, idle, load))
            .expect("history thread");
        tx
    }

    /// Hand `op` to the worker, starting one if none runs.
    fn send(&self, op: Op) {
        let mut slot = self.worker.lock().unwrap();
        let op = match slot.as_ref() {
            Some(tx) => match tx.send(op) {
                Ok(()) => return,
                Err(mpsc::SendError(op)) => op,
            },
            None => op,
        };
        *slot = Some(self.start_worker(Some(op)));
    }

    pub fn set_loaded(&mut self, entries: Vec<Entry>) {
        for e in entries {
            self.entries.insert(e.url.clone(), e);
        }
        self.loaded = true;
    }

    pub fn visit(&mut self, url: &str, title: &str) {
        if !is_recordable(url) {
            return;
        }
        let atime = now();
        let visits = self.entries.get(url).map_or(0, |e| e.visits) + 1;
        self.entries.insert(
            url.to_string(),
            Entry {
                url: url.to_string(),
                title: title.to_string(),
                atime,
                visits,
            },
        );
        self.send(Op::Visit {
            url: url.to_string(),
            title: title.to_string(),
            atime,
        });
    }

    /// The page's title arrived after the URL: update the latest entry for it.
    pub fn set_title(&mut self, url: &str, title: &str) {
        if title.is_empty() || !is_recordable(url) {
            return;
        }
        if let Some(e) = self.entries.get_mut(url) {
            if e.title == title {
                return;
            }
            e.title = title.to_string();
        }
        self.send(Op::Title {
            url: url.to_string(),
            title: title.to_string(),
        });
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.send(Op::Clear);
    }

    /// Forget every visit of `url` (`completion-item-del`).
    pub fn delete(&mut self, url: &str) {
        self.entries.remove(url);
        self.send(Op::Delete {
            url: url.to_string(),
        });
    }

    /// Entries most recent first, at most `limit` (0 = all).
    pub fn recent(&self, limit: usize) -> Vec<Entry> {
        let mut v: Vec<Entry> = self.entries.values().cloned().collect();
        v.sort_by_key(|e| std::cmp::Reverse(e.atime));
        if limit > 0 {
            v.truncate(limit);
        }
        v
    }

    /// Entries in the in-memory copy and the bytes of their strings (`ermine://version`).
    pub fn size(&self) -> (usize, usize) {
        let bytes = self
            .entries
            .iter()
            .map(|(k, e)| k.len() + e.url.len() + e.title.len())
            .sum();
        (self.entries.len(), bytes)
    }

    /// Most visited entries first (ties by recency), at most `limit`. Entries never visited
    /// more than once are skipped so a fresh profile shows nothing rather than noise.
    pub fn top(&self, limit: usize) -> Vec<Entry> {
        let mut v: Vec<Entry> = self
            .entries
            .values()
            .filter(|e| e.visits > 1)
            .cloned()
            .collect();
        v.sort_by(|a, b| b.visits.cmp(&a.visits).then(b.atime.cmp(&a.atime)));
        v.truncate(limit);
        v
    }
}

/// qutebrowser skips its own pages and non-web schemes.
fn is_recordable(url: &str) -> bool {
    !(url.is_empty()
        || url.starts_with("about:")
        || url.starts_with("ermine:")
        || url.starts_with("chrome:")
        || url.starts_with("data:")
        || url.starts_with("view-source:"))
}

/// The worker: open the database (the first one also loads the completion list), apply
/// operations until none came for `IDLE_EXIT`, then clear `slot` and exit. A database that
/// does not open drops the operations (logged once per worker).
fn worker(path: PathBuf, rx: mpsc::Receiver<Op>, slot: Slot, idle: Duration, load_entries: bool) {
    let conn = match open_db(&path) {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::error!("history: cannot open {}: {e}", path.display());
            None
        }
    };
    if load_entries {
        let entries = match &conn {
            Some(conn) => load(conn).unwrap_or_else(|e| {
                tracing::error!("history: load failed: {e}");
                Vec::new()
            }),
            None => Vec::new(),
        };
        tracing::info!(
            entries = entries.len(),
            "history loaded from {}",
            path.display()
        );
        crate::send(crate::UserEvent::HistoryLoaded(entries));
    }
    loop {
        let op = match rx.recv_timeout(idle) {
            Ok(op) => op,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let mut slot = slot.lock().unwrap();
                match rx.try_recv() {
                    Ok(op) => op,
                    Err(_) => {
                        *slot = None;
                        return;
                    }
                }
            }
        };
        if let Some(conn) = &conn {
            apply(conn, op);
        }
    }
}

fn apply(conn: &Connection, op: Op) {
    let result = match op {
        Op::Visit { url, title, atime } => conn
            .execute(
                "INSERT INTO History (url, title, atime, redirect) VALUES (?1, ?2, ?3, 0)",
                params![url, title, atime],
            )
            .and_then(|_| {
                conn.execute(
                    "INSERT INTO CompletionHistory (url, title, last_atime) VALUES (?1, ?2, ?3)
                     ON CONFLICT(url) DO UPDATE SET title = excluded.title, last_atime = excluded.last_atime",
                    params![url, title, atime],
                )
            }),
        Op::Title { url, title } => conn
            .execute(
                "UPDATE CompletionHistory SET title = ?2 WHERE url = ?1",
                params![url, title],
            )
            .and_then(|_| {
                conn.execute(
                    "UPDATE History SET title = ?2 WHERE url = ?1 AND atime = (SELECT MAX(atime) FROM History WHERE url = ?1)",
                    params![url, title],
                )
            }),
        Op::Clear => conn
            .execute("DELETE FROM History", [])
            .and_then(|_| conn.execute("DELETE FROM CompletionHistory", [])),
        Op::Delete { url } => conn
            .execute("DELETE FROM History WHERE url = ?1", params![url])
            .and_then(|_| {
                conn.execute("DELETE FROM CompletionHistory WHERE url = ?1", params![url])
            }),
    };
    if let Err(e) = result {
        tracing::warn!("history: {e}");
    }
}

fn open_db(path: &PathBuf) -> rusqlite::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS History (url TEXT NOT NULL, title TEXT NOT NULL, atime INTEGER NOT NULL, redirect BOOLEAN NOT NULL);
         CREATE INDEX IF NOT EXISTS HistoryIndex ON History (url ASC);
         CREATE INDEX IF NOT EXISTS HistoryAtimeIndex ON History (atime ASC);
         CREATE TABLE IF NOT EXISTS CompletionHistory (url TEXT PRIMARY KEY, title TEXT NOT NULL, last_atime INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS CompletionHistoryAtimeIndex ON CompletionHistory (last_atime ASC);
         CREATE TABLE IF NOT EXISTS CompletionMetaInfo (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    Ok(conn)
}

fn load(conn: &Connection) -> rusqlite::Result<Vec<Entry>> {
    let mut stmt = conn.prepare(
        "SELECT c.url, c.title, c.last_atime, COUNT(h.url) FROM CompletionHistory c \
         LEFT JOIN History h ON h.url = c.url GROUP BY c.url",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Entry {
            url: r.get(0)?,
            title: r.get(1)?,
            atime: r.get(2)?,
            visits: r.get::<_, i64>(3)?.clamp(0, u32::MAX as i64) as u32,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(path: &PathBuf) -> i64 {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM History", [], |r| r.get(0))
            .unwrap()
    }

    fn wait_for(what: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if what() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// The worker exits when idle and the next operation starts a new one: nothing lost.
    #[test]
    fn worker_exits_when_idle_and_restarts() {
        let dir = std::env::temp_dir().join(format!("ermine-history-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.sqlite");
        let mut h = History::open_with_idle(path.clone(), Duration::from_millis(50));
        h.visit("https://a.example/", "a");
        assert!(
            wait_for(|| h.worker.lock().unwrap().is_none()),
            "worker kept running"
        );
        assert_eq!(rows(&path), 1);
        h.visit("https://b.example/", "b");
        h.visit("https://c.example/", "c");
        assert!(wait_for(|| h.worker.lock().unwrap().is_none()));
        assert_eq!(rows(&path), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
