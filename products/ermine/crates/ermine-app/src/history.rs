//! Browsing history with qutebrowser's schema (`History`, `CompletionHistory`), in the
//! encrypted store (`store.rs`; a qutebrowser `history.sqlite` copied into the data
//! directory is moved in on the next start). All database work runs on one worker
//! thread; the main thread only pushes operations and keeps the in-memory completion list.
//! The worker exits after `IDLE_EXIT` without work and the next operation starts a new one,
//! so an idle browser keeps no thread (or open database) for history.
//!
//! The in-memory copy is bounded (the one-day rule, `ermine_core::aging`): at most
//! [`MAX_IN_MEMORY`] URLs, the most recently visited; [`History::sweep`] releases a URL last
//! visited over a day ago unless it is one of the [`KEEP_RECENT`] most recent or visited
//! [`KEEP_VISITS`] times. What the copy no longer holds stays in the database: `:open`
//! completion asks for it there ([`History::search_older`]), and retention reads the sites
//! from there ([`History::sites`]).

use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long the worker waits for an operation before it exits.
const IDLE_EXIT: Duration = Duration::from_secs(20);

/// URLs the in-memory copy holds at most (the most recently visited).
pub const MAX_IN_MEMORY: usize = 20_000;
/// The sweep keeps this many most recent URLs however old.
pub const KEEP_RECENT: usize = 2_000;
/// The sweep keeps a URL visited this many times (the start page's "Most visited").
pub const KEEP_VISITS: u32 = 5;
/// Rows an older-history search returns at most.
pub const OLDER_LIMIT: usize = 200;

/// The running worker's sender, if one runs. The worker takes the lock for its last look
/// at its queue before it exits, and `send` holds it while it sends, so an operation never
/// lands in a channel nobody reads.
type Slot = Arc<Mutex<Option<mpsc::Sender<Op>>>>;

/// How a worker opens the database: the store's [`crate::store::connect`], or a scratch
/// store in tests.
pub type Opener = Arc<dyn Fn() -> Result<Connection, String> + Send + Sync>;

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
    /// Delete every row whose URL `matches` (`content.retention.*`), then tell `done` how
    /// many `History` rows each URL had.
    Forget {
        matches: UrlFilter,
        done: ForgetDone,
    },
    /// `(url, title)` of the URLs last visited before `before` whose URL or title contains
    /// `needle` (lowercased), most recent first, at most `limit`.
    Search {
        needle: String,
        before: i64,
        limit: usize,
        done: SearchDone,
    },
    /// Every URL with its last visit (retention's start, when the copy is not whole).
    Urls {
        done: UrlsDone,
    },
}

/// Who hears what an older-history search found: `(url, title)`, most recent first.
type SearchDone = Box<dyn FnOnce(Vec<(String, String)>) + Send>;

/// Who hears every URL with its last visit.
type UrlsDone = Box<dyn FnOnce(Vec<(String, i64)>) + Send>;

/// Who hears how many visit rows each forgotten URL had.
type ForgetDone = Box<dyn FnOnce(Vec<(String, usize)>) + Send>;

/// Which URLs a `forget` takes.
pub type UrlFilter = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct History {
    open: Opener,
    worker: Slot,
    /// `IDLE_EXIT` (shorter in tests).
    idle: Duration,
    /// Completion entries by URL; the worker sends the initial load as `UserEvent::HistoryLoaded`.
    entries: HashMap<String, Entry>,
    pub loaded: bool,
    /// The newest last visit the copy let go of (0: it holds every URL): the database has
    /// URLs last visited up to then that the copy does not.
    released_before: i64,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl History {
    /// The history in the store, read on a worker thread. The initial completion list
    /// arrives later as a `UserEvent::HistoryLoaded` (empty while the store is closed).
    pub fn open() -> Self {
        Self::open_with_idle(Arc::new(crate::store::connect), IDLE_EXIT)
    }

    fn open_with_idle(open: Opener, idle: Duration) -> Self {
        let history = Self {
            open,
            worker: Arc::new(Mutex::new(None)),
            idle,
            entries: HashMap::new(),
            loaded: false,
            released_before: 0,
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
        let (open, slot, idle) = (self.open.clone(), self.worker.clone(), self.idle);
        std::thread::Builder::new()
            .name("history".into())
            .spawn(move || worker(open, rx, slot, idle, load))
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

    /// The load from the store: the copy keeps the [`MAX_IN_MEMORY`] most recent.
    pub fn set_loaded(&mut self, entries: Vec<Entry>) {
        for e in entries {
            self.entries.insert(e.url.clone(), e);
        }
        self.bound();
        self.loaded = true;
    }

    /// Hold the copy to [`MAX_IN_MEMORY`] (down to 90%, so the next visits do not each
    /// cost a scan): the least recently visited go.
    fn bound(&mut self) {
        if self.entries.len() <= MAX_IN_MEMORY {
            return;
        }
        let mut atimes: Vec<i64> = self.entries.values().map(|e| e.atime).collect();
        let keep = MAX_IN_MEMORY * 9 / 10;
        let cut_at = atimes.len() - keep;
        atimes.select_nth_unstable(cut_at);
        let cut = atimes[cut_at];
        // Those strictly older than the cut go; ties at the cut stay (a few over `keep`).
        self.release(|e| e.atime < cut);
        if self.entries.len() > MAX_IN_MEMORY {
            // Many ties: by URL among them, so the bound holds whatever the clock did.
            let mut tied: Vec<String> = self
                .entries
                .values()
                .filter(|e| e.atime == cut)
                .map(|e| e.url.clone())
                .collect();
            tied.sort();
            let extra = self.entries.len() - keep;
            for url in tied.into_iter().take(extra) {
                self.entries.remove(&url);
            }
            self.released_before = self.released_before.max(cut);
        }
    }

    fn release(&mut self, gone: impl Fn(&Entry) -> bool) -> usize {
        let before = self.entries.len();
        let mut newest = self.released_before;
        self.entries.retain(|_, e| {
            if gone(e) {
                newest = newest.max(e.atime);
                false
            } else {
                true
            }
        });
        self.released_before = newest;
        before - self.entries.len()
    }

    /// The one-day rule: release the URLs last visited a day before `now` (Unix seconds),
    /// except the [`KEEP_RECENT`] most recent and those visited [`KEEP_VISITS`] times.
    /// They stay in the database. How many went.
    pub fn sweep(&mut self, now: i64) -> usize {
        let day = ermine_core::aging::MAX_AGE.as_secs() as i64;
        let old = |e: &Entry| e.atime <= now - day && e.visits < KEEP_VISITS;
        if !self.entries.values().any(old) {
            return 0;
        }
        let mut atimes: Vec<i64> = self.entries.values().map(|e| e.atime).collect();
        let floor = if atimes.len() > KEEP_RECENT {
            let at = atimes.len() - KEEP_RECENT;
            *atimes.select_nth_unstable(at).1
        } else {
            i64::MIN
        };
        self.release(|e| old(e) && e.atime < floor)
    }

    /// URLs in the in-memory copy.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the database has URLs the copy does not hold.
    pub fn has_older(&self) -> bool {
        self.released_before > 0
    }

    /// Ask the database for URLs the copy no longer holds that match `needle` (what
    /// `:open` completes); `done` gets them on the worker thread, most recent first.
    pub fn search_older(
        &self,
        needle: &str,
        done: impl FnOnce(Vec<(String, String)>) + Send + 'static,
    ) {
        self.send(Op::Search {
            needle: needle.to_lowercase(),
            before: self.released_before + 1,
            limit: OLDER_LIMIT,
            done: Box::new(done),
        });
    }

    /// Every URL with its last visit, from the database: `done` gets them on the worker
    /// thread (empty while the store is closed).
    pub fn sites(&self, done: impl FnOnce(Vec<(String, i64)>) + Send + 'static) {
        self.send(Op::Urls {
            done: Box::new(done),
        });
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
        self.bound();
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
        self.released_before = 0;
        crate::safety::history_cleared();
        self.send(Op::Clear);
    }

    /// Forget every visit of `url` (`completion-item-del`).
    pub fn delete(&mut self, url: &str) {
        self.entries.remove(url);
        self.send(Op::Delete {
            url: url.to_string(),
        });
    }

    /// Forget every URL `matches` takes, in the in-memory copy now and in the database on
    /// the worker. `done` gets the number of visit rows deleted per URL (on the worker
    /// thread). The database is searched too: it may hold URLs the copy does not (rows a
    /// qutebrowser import marked as redirects).
    pub fn forget(
        &mut self,
        matches: UrlFilter,
        done: impl FnOnce(Vec<(String, usize)>) + Send + 'static,
    ) {
        self.entries.retain(|url, _| !matches(url));
        self.send(Op::Forget {
            matches,
            done: Box::new(done),
        });
    }

    /// Every entry (no order).
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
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
fn worker(open: Opener, rx: mpsc::Receiver<Op>, slot: Slot, idle: Duration, load_entries: bool) {
    let conn = match open() {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::error!("history: the store is closed: {e}");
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
        tracing::info!(entries = entries.len(), "history loaded from the store");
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
        match (&conn, op) {
            (Some(conn), op) => apply(conn, op),
            // No database: a waiting wipe still hears that nothing was deleted.
            (None, Op::Forget { done, .. }) => done(Vec::new()),
            (None, Op::Search { done, .. }) => done(Vec::new()),
            (None, Op::Urls { done }) => done(Vec::new()),
            (None, _) => {}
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
        Op::Forget { matches, done } => {
            let result = forget(conn, &*matches);
            let counts = result.as_ref().map(|c| c.clone()).unwrap_or_default();
            done(counts);
            result.map(|_| 0)
        }
        Op::Search {
            needle,
            before,
            limit,
            done,
        } => {
            let result = search(conn, &needle, before, limit);
            done(result.as_ref().map(|v| v.clone()).unwrap_or_default());
            result.map(|_| 0)
        }
        Op::Urls { done } => {
            let result = urls(conn);
            done(result.as_ref().map(|v| v.clone()).unwrap_or_default());
            result.map(|_| 0)
        }
    };
    if let Err(e) = result {
        tracing::warn!("history: {e}");
    }
}

/// Delete the rows of every URL `matches` takes, in one transaction; the `History` row
/// count per deleted URL.
fn forget(
    conn: &Connection,
    matches: &dyn Fn(&str) -> bool,
) -> rusqlite::Result<Vec<(String, usize)>> {
    let tx = conn.unchecked_transaction()?;
    let mut counts = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT url, COUNT(*) FROM History GROUP BY url \
             UNION ALL SELECT url, 0 FROM CompletionHistory \
             WHERE url NOT IN (SELECT url FROM History)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (url, n) = row?;
            if matches(&url) {
                counts.push((url, n.max(0) as usize));
            }
        }
    }
    for (url, _) in &counts {
        tx.execute("DELETE FROM History WHERE url = ?1", params![url])?;
        tx.execute("DELETE FROM CompletionHistory WHERE url = ?1", params![url])?;
    }
    tx.commit()?;
    Ok(counts)
}

/// The URLs last visited before `before` that match `needle`, most recent first: the
/// menu's own filter (`item_matches`), so they match as the in-memory ones do.
fn search(
    conn: &Connection,
    needle: &str,
    before: i64,
    limit: usize,
) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT url, title FROM CompletionHistory WHERE last_atime < ?1 \
         ORDER BY last_atime DESC",
    )?;
    let rows = stmt.query_map(params![before], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (url, title) = row?;
        if ermine_core::completion::item_matches(&url, &title, "", needle) {
            found.push((url, title));
            if found.len() >= limit {
                break;
            }
        }
    }
    Ok(found)
}

fn urls(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut stmt = conn.prepare("SELECT url, last_atime FROM CompletionHistory")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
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

    /// A scratch store in `dir` under a key of its own: the opener and a row counter.
    fn scratch(dir: &std::path::Path) -> (Opener, impl Fn() -> i64) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let path = crate::store::store_path(dir);
        let key = crate::store::Key::generate().unwrap();
        let (p, k) = (path.clone(), key.clone());
        let open: Opener = Arc::new(move || crate::store::open_store(&p, &k));
        let rows = move || {
            crate::store::open_store(&path, &key)
                .unwrap()
                .query_row("SELECT COUNT(*) FROM History", [], |r| r.get(0))
                .unwrap()
        };
        (open, rows)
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
        let (open, rows) = scratch(&dir);
        let mut h = History::open_with_idle(open, Duration::from_millis(50));
        h.visit("https://a.example/", "a");
        assert!(
            wait_for(|| h.worker.lock().unwrap().is_none()),
            "worker kept running"
        );
        assert_eq!(rows(), 1);
        h.visit("https://b.example/", "b");
        h.visit("https://c.example/", "c");
        assert!(wait_for(|| h.worker.lock().unwrap().is_none()));
        assert_eq!(rows(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `forget` drops the matching URLs from the copy and the database, and counts visits.
    #[test]
    fn forget_matching_urls() {
        let dir =
            std::env::temp_dir().join(format!("ermine-history-forget-{}", std::process::id()));
        let (open, rows) = scratch(&dir);
        let mut h = History::open_with_idle(open, Duration::from_millis(50));
        h.visit("https://a.example/1", "a");
        h.visit("https://a.example/1", "a");
        h.visit("https://www.a.example/2", "a2");
        h.visit("https://b.example/", "b");
        let (tx, rx) = mpsc::channel();
        h.forget(
            Arc::new(|url: &str| url.contains("a.example")),
            move |counts| tx.send(counts).unwrap(),
        );
        let mut counts = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        counts.sort();
        assert_eq!(
            counts,
            vec![
                ("https://a.example/1".to_string(), 2),
                ("https://www.a.example/2".to_string(), 1)
            ]
        );
        assert_eq!(h.recent(0).len(), 1);
        assert!(wait_for(|| h.worker.lock().unwrap().is_none()));
        assert_eq!(rows(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn entry(url: &str, atime: i64, visits: u32) -> Entry {
        Entry {
            url: url.into(),
            title: String::new(),
            atime,
            visits,
        }
    }

    /// The copy holds at most `MAX_IN_MEMORY` URLs, the most recent, however many load.
    #[test]
    fn copy_is_bounded() {
        let dir = std::env::temp_dir().join(format!("ermine-history-bound-{}", std::process::id()));
        let (open, _) = scratch(&dir);
        let mut h = History::open_with_idle(open, Duration::from_millis(50));
        let n = MAX_IN_MEMORY + 5_000;
        h.set_loaded(
            (0..n)
                .map(|i| entry(&format!("https://e{i}.example/"), 1_000 + i as i64, 1))
                .collect(),
        );
        let (len, _) = h.size();
        assert!(len <= MAX_IN_MEMORY, "{len}");
        assert!(h.has_older());
        assert_eq!(
            h.recent(1)[0].url,
            format!("https://e{}.example/", n - 1),
            "the newest stays"
        );
        assert!(h.entries().all(|e| e.atime > 1_000 + 4_999));
        // All the same second: the bound still holds.
        h.clear();
        h.set_loaded(
            (0..n)
                .map(|i| entry(&format!("https://t{i}.example/"), 7, 1))
                .collect(),
        );
        assert!(h.size().0 <= MAX_IN_MEMORY);
        assert!(wait_for(|| h.worker.lock().unwrap().is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The sweep lets go of URLs last visited a day ago, but keeps the most recent and the
    /// often visited; those it lets go of still come from the database.
    #[test]
    fn sweep_releases_old_urls_which_still_complete() {
        let dir = std::env::temp_dir().join(format!("ermine-history-sweep-{}", std::process::id()));
        let (open, _) = scratch(&dir);
        let mut h = History::open_with_idle(open, Duration::from_millis(50));
        h.visit("https://old.example/rust", "Old rust page");
        h.visit("https://often.example/", "often");
        for _ in 1..KEEP_VISITS {
            h.visit("https://often.example/", "often");
        }
        let later = now() + ermine_core::aging::MAX_AGE.as_secs() as i64;
        // Fewer than KEEP_RECENT URLs: all stay.
        assert_eq!(h.sweep(later), 0);
        for i in 0..KEEP_RECENT {
            h.entries.insert(
                format!("https://n{i}.example/"),
                entry(&format!("https://n{i}.example/"), later, 1),
            );
        }
        assert_eq!(h.sweep(later), 1);
        assert!(h.entries().all(|e| e.url != "https://old.example/rust"));
        assert!(h.entries().any(|e| e.url == "https://often.example/"));
        assert!(h.has_older());
        // Not swept a minute earlier than a day.
        let (tx, rx) = mpsc::channel();
        h.search_older("RUST", move |found| tx.send(found).unwrap());
        let found = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            found,
            vec![(
                "https://old.example/rust".to_string(),
                "Old rust page".to_string()
            )]
        );
        let (tx, rx) = mpsc::channel();
        h.sites(move |urls| tx.send(urls).unwrap());
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().len(), 2);
        assert!(wait_for(|| h.worker.lock().unwrap().is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
