//! Directory bookmarks (`b{a-z}` sets, `'` lists, `'{a-z}` jumps),
//! persisted in the KV table `files/bookmarks` (key: the letter, value:
//! the absolute path). They are the user's, not a session's: every
//! session shares the table. Reads and writes run on a worker thread;
//! [`generation`] moves on every write, so the other sessions re-read on
//! their next `poll`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};

use kludge_storage::KvStore;

/// The KV table.
pub const TABLE: &str = "files/bookmarks";

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Moves on every bookmark write in this process.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Letter -> directory.
pub type Marks = BTreeMap<char, PathBuf>;

/// Every bookmark in the store.
pub fn load(kv: &dyn KvStore) -> Result<Marks, String> {
    let rows = kv.iter(TABLE, 0, usize::MAX).map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, v)| {
            let key = String::from_utf8(k).ok()?;
            let mut chars = key.chars();
            let c = chars.next().filter(|c| c.is_ascii_lowercase())?;
            chars.next().is_none().then_some(())?;
            Some((c, PathBuf::from(String::from_utf8(v).ok()?)))
        })
        .collect())
}

/// Store `path` under `c`.
pub fn save(kv: &dyn KvStore, c: char, path: &std::path::Path) -> Result<(), String> {
    kv.put(
        TABLE,
        c.to_string().as_bytes(),
        path.to_string_lossy().as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// The tab's view of the bookmarks: the last read, a read in flight.
pub struct Bookmarks {
    kv: Option<Arc<dyn KvStore>>,
    pub marks: Marks,
    read: Option<Receiver<Result<Marks, String>>>,
    seen: u64,
}

impl Bookmarks {
    /// No store: bookmarks live for the session only.
    pub fn none() -> Self {
        Self {
            kv: None,
            marks: Marks::new(),
            read: None,
            seen: u64::MAX,
        }
    }

    /// Over `kv`; the first [`Bookmarks::poll`] starts the read.
    pub fn with_store(kv: Arc<dyn KvStore>) -> Self {
        Self {
            kv: Some(kv),
            ..Self::none()
        }
    }

    /// Set `c` now (in memory) and write it on a worker.
    pub fn set(&mut self, c: char, path: PathBuf) {
        self.marks.insert(c, path.clone());
        if let Some(kv) = self.kv.clone() {
            let _ = std::thread::Builder::new()
                .name("kludge-bookmark-save".into())
                .spawn(move || {
                    if let Err(e) = save(&*kv, c, &path) {
                        eprintln!("kludge: bookmark {c}: {e}");
                    }
                });
        }
    }

    /// Merge a finished read; start one when another session wrote.
    /// Returns whether the marks changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = self.read.as_ref()
            && let Ok(r) = rx.try_recv()
        {
            self.read = None;
            if let Ok(marks) = r
                && marks != self.marks
            {
                self.marks = marks;
                changed = true;
            }
        }
        let g = generation();
        if self.read.is_none()
            && g != self.seen
            && let Some(kv) = self.kv.clone()
        {
            self.seen = g;
            let (tx, rx) = channel();
            self.read = Some(rx);
            let _ = std::thread::Builder::new()
                .name("kludge-bookmark-read".into())
                .spawn(move || {
                    let _ = tx.send(load(&*kv));
                });
        }
        changed
    }

    /// A read is in flight (tests wait on it).
    pub fn reading(&self) -> bool {
        self.read.is_some()
    }
}
