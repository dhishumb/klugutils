//! Shared document text, so every client sees the same edits.
//!
//! Under the daemon a file can be open in more than one session at
//! once — most obviously when two terminals sit on the same workspace,
//! but also when one switches to a workspace another is already
//! editing. Without this, each session would hold its own copy read
//! from disk and silently diverge: terminal 1 would never see the
//! unsaved work in terminal 2, and whoever saved last would clobber the
//! other.
//!
//! # Why the text and not the whole buffer
//!
//! The obvious design — one shared `Buffer` behind a mutex — doesn't
//! work: `edtui::EditorState` holds an `Rc<RefCell<dyn ClipboardTrait>>`
//! and so is `!Send`, which means it can't cross the session threads.
//!
//! Sharing only the *text* turns out to be the better answer anyway.
//! Each session keeps its own `EditorState`, so each gets its **own
//! cursor, mode and selection** — which is what you want from an
//! Emacs-style frame. Only the document content is common.
//!
//! # How it syncs
//!
//! Each entry carries a monotonic `version`. A view publishes when it
//! edits, and on every tick compares its last-seen version against the
//! store's — an integer compare, so an idle buffer costs nothing and
//! the text is only materialized when something actually changed.
//!
//! # Known limits
//!
//! - Sync is whole-text, so two sessions editing the *same* file at the
//!   same time is last-writer-wins rather than a merge. Sequential
//!   handoff (the common case: look at what the other terminal did) is
//!   exact.
//! - Adopting a remote change rebuilds the local rope, so undo history
//!   for those particular edits doesn't survive in the view that
//!   didn't make them.
//! - The store is memory-only. It is the live state of the server, not
//!   a crash-recovery journal; unsaved work still dies with the server.
//!
//! # What it keeps, and for how long
//!
//! A *clean* entry is only a cache of the file (disk wins on every
//! open), so it is released when nothing needs it: when the last view
//! of it closes ([`DocStore::close`]), when unused for
//! [`kludge_idle::MAX_IDLE`] ([`DocStore::sweep`], hourly), and the least
//! recently used first when the clean text held passes
//! [`CLEAN_BYTES_CAP`]. A view still open on a released entry keeps its
//! own text and re-creates the entry on its next edit; versions come
//! from one counter for the store, so a re-created entry never repeats
//! a version a view has seen. A *dirty* entry is the user's unsaved
//! work: never released by any of these (only `:bd!`'s
//! [`DocStore::forget`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kludge_idle::Clock;

/// The most clean (cache-only) text the store holds, in bytes; past it
/// the least recently used clean entries go. Dirty text is never
/// counted against it or dropped.
pub const CLEAN_BYTES_CAP: usize = 256 * 1024 * 1024;

/// One document's shared state.
#[derive(Clone, Debug)]
pub struct DocEntry {
    pub text: String,
    /// Bumped on every publish. Views compare against their last-seen
    /// value to decide whether to pull.
    pub version: u64,
    /// Whether the shared text differs from what's on disk.
    pub dirty: bool,
    /// The file's text a dirty `text` was last merged with
    /// (`Buffer::check_disk`): the baseline a view adopting the entry
    /// takes, so it doesn't merge the same change again. `None` until a
    /// merge, and again after a clean publish.
    pub base: Option<String>,
}

/// One held document: the entry, when it was last used, and how many
/// views have it open.
struct Held {
    entry: DocEntry,
    /// A `Cell` so the per-tick `version` lookup (a `&self` call under
    /// the store's mutex) counts as a use.
    used: Cell<Instant>,
    views: usize,
}

/// Every document currently open in any session, keyed by path.
#[derive(Default)]
pub struct DocStore {
    docs: HashMap<PathBuf, Held>,
    /// The last version handed out, for every entry: a re-created entry
    /// continues from here instead of starting at 1 again.
    seq: u64,
    clock: Clock,
    /// The clean text cap ([`CLEAN_BYTES_CAP`]; tests lower it).
    clean_cap: Option<usize>,
}

/// Handle shared by the server and every session.
pub type SharedDocs = Arc<Mutex<DocStore>>;

/// Build an empty store.
pub fn new_shared_docs() -> SharedDocs {
    Arc::new(Mutex::new(DocStore::default()))
}

impl DocStore {
    /// An empty store on `clock` (tests move it).
    pub fn with_clock(clock: Clock) -> Self {
        Self {
            clock,
            ..Self::default()
        }
    }

    /// Tests: hold at most `bytes` of clean text.
    #[doc(hidden)]
    pub fn with_clean_cap(mut self, bytes: usize) -> Self {
        self.clean_cap = Some(bytes);
        self
    }

    fn next_version(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// A new held entry at the next version, no view counted.
    fn hold(&mut self, path: &Path, text: String, dirty: bool, base: Option<String>) -> u64 {
        let version = self.next_version();
        let entry = DocEntry {
            text,
            version,
            dirty,
            base,
        };
        let used = Cell::new(self.clock.now());
        self.docs.insert(
            path.to_path_buf(),
            Held {
                entry,
                used,
                views: 0,
            },
        );
        version
    }

    /// Join a document, or seed it from disk if nobody has it open.
    ///
    /// Returns the text the caller should actually display. When
    /// another session already has unsaved work in this file, that text
    /// wins over what's on disk — joining a live document must not
    /// silently discard the edits already in it. Counts one more view
    /// of the document; the view's [`DocStore::close`] counts it out.
    pub fn open(&mut self, path: &Path, from_disk: String) -> DocEntry {
        let now = self.clock.now();
        if !self.docs.contains_key(path) {
            self.hold(path, from_disk, false, None);
            let held = self.docs.get_mut(path).expect("just held");
            held.views = 1;
            let entry = held.entry.clone();
            self.enforce_clean_cap(path);
            return entry;
        }
        let version = self.seq + 1;
        let held = self.docs.get_mut(path).expect("checked");
        held.used.set(now);
        held.views += 1;
        let e = &mut held.entry;
        // Someone has unsaved work here: that is the live document
        // and it beats the disk copy.
        if e.dirty {
            return e.clone();
        }
        // A clean entry is just a cache of what disk *used* to say.
        // Disk is authoritative for a clean document — a `git
        // checkout` or a formatter may have rewritten the file since
        // — so refresh from it and bump the version so any view
        // still holding the old text pulls the new one.
        let bumped = e.text != from_disk;
        if bumped {
            e.text = from_disk;
            e.version = version;
        }
        let entry = e.clone();
        if bumped {
            self.seq = version;
        }
        entry
    }

    /// One view of `path` closed (a plain close). The last view closing
    /// a *clean* entry releases it - it is only a cache of the file, and
    /// the next open reads the file anyway. A dirty entry stays: re-
    /// opening the path picks the unsaved work back up.
    pub fn close(&mut self, path: &Path) {
        let Some(held) = self.docs.get_mut(path) else {
            return;
        };
        held.views = held.views.saturating_sub(1);
        if held.views == 0 && !held.entry.dirty {
            self.docs.remove(path);
        }
    }

    /// Record an edit and return the new version.
    ///
    /// A publish that doesn't change the text is a no-op and keeps the
    /// current version, so a view re-publishing identical content can't
    /// cause every other view to churn through a pull.
    pub fn publish(&mut self, path: &Path, text: &str, dirty: bool) -> u64 {
        let now = self.clock.now();
        let version = self.seq + 1;
        match self.docs.get_mut(path) {
            Some(held) => {
                held.used.set(now);
                let entry = &mut held.entry;
                if entry.text == text && entry.dirty == dirty {
                    return entry.version;
                }
                entry.text.clear();
                entry.text.push_str(text);
                entry.dirty = dirty;
                if !dirty {
                    entry.base = None;
                }
                entry.version = version;
                self.seq = version;
                version
            }
            None => self.hold(path, text.to_string(), dirty, None),
        }
    }

    /// [`DocStore::publish`] after a merge with the file: `base` is the
    /// file's text the merged `text` now differs from (kept only while
    /// dirty). Returns the new version.
    pub fn publish_merged(&mut self, path: &Path, text: &str, dirty: bool, base: &str) -> u64 {
        let base = dirty.then(|| base.to_string());
        let now = self.clock.now();
        let version = self.seq + 1;
        match self.docs.get_mut(path) {
            Some(held) => {
                held.used.set(now);
                let entry = &mut held.entry;
                if entry.text == text && entry.dirty == dirty && entry.base == base {
                    return entry.version;
                }
                entry.text.clear();
                entry.text.push_str(text);
                entry.dirty = dirty;
                entry.base = base;
                entry.version = version;
                self.seq = version;
                version
            }
            None => self.hold(path, text.to_string(), dirty, base),
        }
    }

    /// The current version, without materializing the text. This is the
    /// hot path — called per buffer per tick — and counts as a use.
    pub fn version(&self, path: &Path) -> Option<u64> {
        self.docs.get(path).map(|h| {
            h.used.set(self.clock.now());
            h.entry.version
        })
    }

    /// Full snapshot, for when a view has decided it needs to pull.
    pub fn snapshot(&self, path: &Path) -> Option<DocEntry> {
        self.docs.get(path).map(|h| {
            h.used.set(self.clock.now());
            h.entry.clone()
        })
    }

    /// Drop a document. Called when the last view closes it with
    /// prejudice (`:bd!`); a plain close goes through
    /// [`DocStore::close`], which keeps a dirty entry so re-opening the
    /// path picks the unsaved work back up.
    pub fn forget(&mut self, path: &Path) {
        self.docs.remove(path);
    }

    /// Release every clean entry unused for [`kludge_idle::MAX_IDLE`]
    /// (open views or not: a clean entry is a copy of the file, and a
    /// view still open re-creates it on its next edit). Dirty entries are
    /// never released. Returns how many went.
    pub fn sweep(&mut self) -> usize {
        let now = self.clock.now();
        let before = self.docs.len();
        self.docs.retain(|_, h| {
            h.entry.dirty || now.saturating_duration_since(h.used.get()) < kludge_idle::MAX_IDLE
        });
        before - self.docs.len()
    }

    /// Past the clean text cap, release the least recently used clean
    /// entries (those no view has open first), never `keep` and never a
    /// dirty one.
    fn enforce_clean_cap(&mut self, keep: &Path) {
        let cap = self.clean_cap.unwrap_or(CLEAN_BYTES_CAP);
        let mut clean: usize = self
            .docs
            .values()
            .filter(|h| !h.entry.dirty)
            .map(|h| h.entry.text.len())
            .sum();
        if clean <= cap {
            return;
        }
        let mut order: Vec<(bool, Instant, PathBuf, usize)> = self
            .docs
            .iter()
            .filter(|(p, h)| !h.entry.dirty && p.as_path() != keep)
            .map(|(p, h)| (h.views > 0, h.used.get(), p.clone(), h.entry.text.len()))
            .collect();
        order.sort();
        for (_, _, p, len) in order {
            if clean <= cap {
                break;
            }
            self.docs.remove(&p);
            clean -= len;
        }
    }

    /// Bytes of text held: `(clean, dirty)`.
    pub fn bytes(&self) -> (usize, usize) {
        self.docs.values().fold((0, 0), |(c, d), h| {
            if h.entry.dirty {
                (c, d + h.entry.text.len())
            } else {
                (c + h.entry.text.len(), d)
            }
        })
    }

    /// Paths with unsaved changes, for "you have unsaved work" prompts.
    pub fn dirty_paths(&self) -> Vec<PathBuf> {
        self.docs
            .iter()
            .filter(|(_, h)| h.entry.dirty)
            .map(|(p, _)| p.clone())
            .collect()
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> DocStore {
        DocStore::default()
    }

    #[test]
    fn first_open_seeds_from_disk() {
        let mut s = store();
        let e = s.open(Path::new("/tmp/a.rs"), "on disk".into());
        assert_eq!(e.text, "on disk");
        assert!(!e.dirty);
    }

    /// The point of the whole module: a second session opening a file
    /// someone else is editing gets the live text, not the stale disk
    /// copy.
    #[test]
    fn joining_a_dirty_document_wins_over_disk() {
        let mut s = store();
        let p = Path::new("/tmp/a.rs");
        s.open(p, "on disk".into());
        s.publish(p, "edited but not saved", true);

        let joined = s.open(p, "on disk".into());
        assert_eq!(joined.text, "edited but not saved");
        assert!(joined.dirty);
    }

    /// The review's clobber case: close a clean buffer, rewrite the file
    /// on disk (checkout, formatter), re-open. The old cached text must
    /// not win over the new disk contents.
    #[test]
    fn reopening_a_clean_document_refreshes_from_disk() {
        let mut s = store();
        let p = Path::new("/tmp/a.rs");
        s.open(p, "v1".into());
        let v_before = s.version(p).unwrap();
        let reopened = s.open(p, "v2 (rewritten externally)".into());
        assert_eq!(reopened.text, "v2 (rewritten externally)");
        assert!(!reopened.dirty);
        assert!(reopened.version > v_before, "views holding v1 must be told to pull");
    }

    #[test]
    fn publish_bumps_version_only_on_a_real_change() {
        let mut s = store();
        let p = Path::new("/tmp/a.rs");
        s.open(p, "x".into());
        let v1 = s.publish(p, "y", true);
        let v2 = s.publish(p, "y", true);
        assert_eq!(v1, v2, "re-publishing identical text should not churn");
        let v3 = s.publish(p, "z", true);
        assert!(v3 > v2);
    }

    #[test]
    fn saving_clears_dirty_and_bumps_version() {
        let mut s = store();
        let p = Path::new("/tmp/a.rs");
        s.open(p, "x".into());
        let dirty_v = s.publish(p, "y", true);
        let saved_v = s.publish(p, "y", false);
        assert!(saved_v > dirty_v, "dirty flag change must be observable");
        assert!(!s.snapshot(p).unwrap().dirty);
    }

    /// A merge's base rides with the dirty text and goes with a save.
    #[test]
    fn a_merge_base_is_kept_while_dirty() {
        let mut s = store();
        let p = Path::new("/tmp/a.rs");
        s.open(p, "x".into());
        let v1 = s.publish_merged(p, "merged", true, "disk2");
        assert_eq!(s.snapshot(p).unwrap().base.as_deref(), Some("disk2"));
        assert_eq!(s.publish_merged(p, "merged", true, "disk2"), v1, "no churn");
        s.publish(p, "merged!", true);
        assert_eq!(s.snapshot(p).unwrap().base.as_deref(), Some("disk2"));
        let joined = s.open(p, "disk2".into());
        assert_eq!(joined.base.as_deref(), Some("disk2"));
        s.publish(p, "merged!", false);
        assert_eq!(s.snapshot(p).unwrap().base, None);
    }

    #[test]
    fn version_is_none_for_unknown_paths() {
        let s = store();
        assert!(s.version(Path::new("/nope")).is_none());
    }

    #[test]
    fn forget_drops_the_entry() {
        let mut s = store();
        let p = Path::new("/tmp/a.rs");
        s.open(p, "x".into());
        s.publish(p, "y", true);
        s.forget(p);
        assert!(s.snapshot(p).is_none());
        // Re-opening now falls back to disk.
        assert_eq!(s.open(p, "on disk".into()).text, "on disk");
    }

    #[test]
    fn dirty_paths_lists_only_unsaved() {
        let mut s = store();
        s.open(Path::new("/tmp/a"), "a".into());
        s.open(Path::new("/tmp/b"), "b".into());
        s.publish(Path::new("/tmp/b"), "b!", true);
        assert_eq!(s.dirty_paths(), vec![PathBuf::from("/tmp/b")]);
    }

    const HOUR: std::time::Duration = std::time::Duration::from_secs(3600);

    /// The age rule: a clean entry unused for over a day is gone after
    /// the sweep, a used one stays, a dirty one stays however old.
    #[test]
    fn the_sweep_releases_clean_entries_unused_for_a_day_never_dirty_ones() {
        let clock = Clock::manual();
        let mut s = DocStore::with_clock(clock.clone());
        let (old, used, dirty) = (Path::new("/o"), Path::new("/u"), Path::new("/d"));
        s.open(old, "o".into());
        s.open(used, "u".into());
        s.open(dirty, "d".into());
        s.publish(dirty, "unsaved work", true);
        clock.advance(23 * HOUR);
        assert!(s.version(used).is_some(), "a view's tick is a use");
        assert_eq!(s.sweep(), 0);
        clock.advance(2 * HOUR);
        assert_eq!(s.sweep(), 1);
        assert!(s.snapshot(old).is_none());
        assert!(s.snapshot(used).is_some());
        clock.advance(100 * HOUR);
        s.sweep();
        assert_eq!(s.snapshot(dirty).unwrap().text, "unsaved work");
        // Re-opening a released path reads the disk again.
        assert_eq!(s.open(old, "o on disk".into()).text, "o on disk");
    }

    /// A plain close: the last view of a clean entry releases it; a dirty
    /// one stays for the next open (the reason `forget` is `:bd!` only).
    #[test]
    fn the_last_view_closing_releases_a_clean_entry_and_keeps_a_dirty_one() {
        let mut s = store();
        let (a, b) = (Path::new("/a"), Path::new("/b"));
        s.open(a, "a".into());
        s.open(a, "a".into());
        s.close(a);
        assert!(s.snapshot(a).is_some(), "another view still has it");
        s.close(a);
        assert!(s.snapshot(a).is_none());
        s.open(b, "b".into());
        s.publish(b, "b edited", true);
        s.close(b);
        let back = s.open(b, "b".into());
        assert_eq!((back.text.as_str(), back.dirty), ("b edited", true));
    }

    /// The size bound: past the clean cap the least recently used clean
    /// entries go (the unopened first), never the one being opened and
    /// never dirty text.
    #[test]
    fn the_clean_cap_holds_after_many_opens_and_spares_dirty_text() {
        let clock = Clock::manual();
        let mut s = DocStore::with_clock(clock.clone()).with_clean_cap(1000);
        let dirty = Path::new("/dirty");
        s.open(dirty, "x".repeat(5000));
        s.publish(dirty, &"y".repeat(5000), true);
        for i in 0..200 {
            let p = PathBuf::from(format!("/f{i}"));
            s.open(&p, "z".repeat(100));
            clock.advance(std::time::Duration::from_secs(1));
        }
        let (clean, dirty_bytes) = s.bytes();
        assert!(clean <= 1000, "clean {clean}");
        assert_eq!(dirty_bytes, 5000);
        assert!(s.snapshot(Path::new("/f199")).is_some(), "the newest stays");
        assert!(s.snapshot(Path::new("/f0")).is_none());
    }

    /// A released entry re-created later never repeats a version a view
    /// already holds, so that view still pulls the new text.
    #[test]
    fn a_recreated_entry_never_repeats_a_version() {
        let mut s = store();
        let p = Path::new("/a");
        let first = s.open(p, "one".into()).version;
        s.close(p);
        let again = s.open(p, "two".into()).version;
        assert!(again > first, "{again} > {first}");
    }
}
