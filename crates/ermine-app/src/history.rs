//! Browsing history in SQLite with qutebrowser's schema (`History`, `CompletionHistory`), so
//! an existing `history.sqlite` can be copied over. All database work runs on one worker
//! thread; the main thread only pushes operations and keeps the in-memory completion list.

use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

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
    tx: mpsc::Sender<Op>,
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
        let (tx, rx) = mpsc::channel::<Op>();
        std::thread::Builder::new()
            .name("history".into())
            .spawn(move || worker(path, rx))
            .expect("history thread");
        Self {
            tx,
            entries: HashMap::new(),
            loaded: false,
        }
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
        let _ = self.tx.send(Op::Visit {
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
        let _ = self.tx.send(Op::Title {
            url: url.to_string(),
            title: title.to_string(),
        });
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        let _ = self.tx.send(Op::Clear);
    }

    /// Forget every visit of `url` (`completion-item-del`).
    pub fn delete(&mut self, url: &str) {
        self.entries.remove(url);
        let _ = self.tx.send(Op::Delete {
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

fn worker(path: PathBuf, rx: mpsc::Receiver<Op>) {
    let conn = match open_db(&path) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("history: cannot open {}: {e}", path.display());
            crate::send(crate::UserEvent::HistoryLoaded(Vec::new()));
            // Keep draining so senders never block or error.
            for _ in rx {}
            return;
        }
    };
    let entries = load(&conn).unwrap_or_else(|e| {
        tracing::error!("history: load failed: {e}");
        Vec::new()
    });
    tracing::info!(
        entries = entries.len(),
        "history loaded from {}",
        path.display()
    );
    crate::send(crate::UserEvent::HistoryLoaded(entries));
    for op in rx {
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
