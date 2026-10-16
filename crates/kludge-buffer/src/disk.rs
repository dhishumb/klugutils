//! A file-backed buffer follows its file on disk: a clean one reloads
//! when another program rewrites the file (VS Code's behaviour), a dirty
//! one keeps its edits and its host says so (vim's warning), and `:e!`
//! reloads on purpose, dropping the edits. `Buffer::check_disk` is one
//! `stat` while nothing changed; the host calls it from `Tab::poll`, never
//! from `render`.

use std::path::Path;
use std::time::SystemTime;

use super::{Buffer, StatusKind};

/// What [`Buffer::check_disk`] found (each change reported once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskChange {
    /// Nothing new on disk (or the buffer follows no file).
    None,
    /// The buffer was clean: it now shows the file's new text.
    Reloaded,
    /// The file changed under unsaved edits: the edits are kept.
    ChangedWhileDirty,
    /// The file is gone: the text is kept (`:w` recreates it).
    Deleted,
}

/// `path`'s `(mtime, len)`, `None` when it can't be stat'ed.
pub(super) fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Buffer {
    /// The buffer is a file on disk (not a scratch, a viewer or a
    /// host-persisted text such as a note).
    pub fn follows_disk(&self) -> bool {
        !self.is_scratch() && !self.host_persistence && !self.readonly
    }

    /// Compare the file with what this view last read or wrote. Only a
    /// `stat` while its `(mtime, len)` is unchanged; on a change the
    /// file is read: a clean buffer adopts it (cursor kept and clamped,
    /// folds and LSP as for a shared edit, published clean so other
    /// sessions pull it), a dirty one keeps its text. The new stamp is
    /// recorded either way, so each change is reported once.
    pub fn check_disk(&mut self) -> DiskChange {
        if !self.follows_disk() {
            return DiskChange::None;
        }
        let now = match std::fs::metadata(&self.path) {
            Ok(m) => match m.modified() {
                Ok(t) => Some((t, m.len())),
                Err(_) => return DiskChange::None,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return DiskChange::None,
        };
        if now == self.disk_stamp {
            return DiskChange::None;
        }
        let was = std::mem::replace(&mut self.disk_stamp, now);
        if now.is_none() {
            return if was.is_some() {
                DiskChange::Deleted
            } else {
                DiskChange::None
            };
        }
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return DiskChange::None;
        };
        // A touch, or our own save (written through the save rules).
        if text == self.original_text || text == self.disk_text(&self.original_text) {
            return DiskChange::None;
        }
        if self.dirty {
            return DiskChange::ChangedWhileDirty;
        }
        self.adopt_disk_text(text);
        DiskChange::Reloaded
    }

    /// `:e!`: the file's text again, unsaved edits dropped. False (and a
    /// status line) when there is no file to read.
    pub fn reload_from_disk(&mut self) -> bool {
        if !self.follows_disk() {
            self.status = Some(("no file to reload".into(), StatusKind::Error));
            return false;
        }
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) => {
                self.status = Some((format!("{}: {e}", self.path.display()), StatusKind::Error));
                return false;
            }
        };
        self.disk_stamp = stamp_of(&self.path);
        self.adopt_disk_text(text);
        self.status = Some((
            format!("\"{}\" reloaded from disk", self.path.display()),
            StatusKind::Info,
        ));
        true
    }

    /// The file's `text` as the new clean baseline.
    fn adopt_disk_text(&mut self, text: String) {
        self.adopt_text(&text);
        self.dirty = false;
        self.publish_shared(&text);
        self.original_text = text;
    }
}
