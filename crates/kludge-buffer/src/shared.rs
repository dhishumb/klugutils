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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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

/// Every document currently open in any session, keyed by path.
#[derive(Default)]
pub struct DocStore {
    docs: HashMap<PathBuf, DocEntry>,
}

/// Handle shared by the server and every session.
pub type SharedDocs = Arc<Mutex<DocStore>>;

/// Build an empty store.
pub fn new_shared_docs() -> SharedDocs {
    Arc::new(Mutex::new(DocStore::default()))
}

impl DocStore {
    /// Join a document, or seed it from disk if nobody has it open.
    ///
    /// Returns the text the caller should actually display. When
    /// another session already has unsaved work in this file, that text
    /// wins over what's on disk — joining a live document must not
    /// silently discard the edits already in it.
    pub fn open(&mut self, path: &Path, from_disk: String) -> DocEntry {
        match self.docs.get_mut(path) {
            // Someone has unsaved work here: that is the live document
            // and it beats the disk copy.
            Some(existing) if existing.dirty => existing.clone(),
            // A clean entry is just a cache of what disk *used* to say.
            // Disk is authoritative for a clean document — a `git
            // checkout` or a formatter may have rewritten the file since
            // — so refresh from it and bump the version so any view
            // still holding the old text pulls the new one.
            Some(existing) => {
                if existing.text != from_disk {
                    existing.text = from_disk;
                    existing.version += 1;
                }
                existing.clone()
            }
            None => {
                let entry = DocEntry {
                    text: from_disk,
                    version: 1,
                    dirty: false,
                    base: None,
                };
                self.docs.insert(path.to_path_buf(), entry.clone());
                entry
            }
        }
    }

    /// Record an edit and return the new version.
    ///
    /// A publish that doesn't change the text is a no-op and keeps the
    /// current version, so a view re-publishing identical content can't
    /// cause every other view to churn through a pull.
    pub fn publish(&mut self, path: &Path, text: &str, dirty: bool) -> u64 {
        match self.docs.get_mut(path) {
            Some(entry) => {
                if entry.text == text && entry.dirty == dirty {
                    return entry.version;
                }
                entry.text.clear();
                entry.text.push_str(text);
                entry.dirty = dirty;
                if !dirty {
                    entry.base = None;
                }
                entry.version += 1;
                entry.version
            }
            None => {
                let entry = DocEntry {
                    text: text.to_string(),
                    version: 1,
                    dirty,
                    base: None,
                };
                self.docs.insert(path.to_path_buf(), entry);
                1
            }
        }
    }

    /// [`DocStore::publish`] after a merge with the file: `base` is the
    /// file's text the merged `text` now differs from (kept only while
    /// dirty). Returns the new version.
    pub fn publish_merged(&mut self, path: &Path, text: &str, dirty: bool, base: &str) -> u64 {
        let base = dirty.then(|| base.to_string());
        match self.docs.get_mut(path) {
            Some(entry) => {
                if entry.text == text && entry.dirty == dirty && entry.base == base {
                    return entry.version;
                }
                entry.text.clear();
                entry.text.push_str(text);
                entry.dirty = dirty;
                entry.base = base;
                entry.version += 1;
                entry.version
            }
            None => {
                let entry = DocEntry {
                    text: text.to_string(),
                    version: 1,
                    dirty,
                    base,
                };
                self.docs.insert(path.to_path_buf(), entry);
                1
            }
        }
    }

    /// The current version, without materializing the text. This is the
    /// hot path — called per buffer per tick.
    pub fn version(&self, path: &Path) -> Option<u64> {
        self.docs.get(path).map(|e| e.version)
    }

    /// Full snapshot, for when a view has decided it needs to pull.
    pub fn snapshot(&self, path: &Path) -> Option<DocEntry> {
        self.docs.get(path).cloned()
    }

    /// Drop a document. Called when the last view closes it with
    /// prejudice (`:bd!`); an entry that is merely unused is kept so
    /// re-opening the path picks the unsaved work back up.
    pub fn forget(&mut self, path: &Path) {
        self.docs.remove(path);
    }

    /// Paths with unsaved changes, for "you have unsaved work" prompts.
    pub fn dirty_paths(&self) -> Vec<PathBuf> {
        self.docs
            .iter()
            .filter(|(_, e)| e.dirty)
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
}
