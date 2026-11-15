//! A file-backed buffer follows its file on disk: a clean one reloads
//! when another program rewrites the file (VS Code's behaviour), a dirty
//! one merges the file's changes that keep clear of its own edits
//! (`merge3`, one undo step) and otherwise keeps its edits while its host
//! says so (vim's warning), and `:e!` reloads on purpose, dropping the
//! edits. `Buffer::check_disk` is one `stat` while nothing changed; the
//! host calls it from `Tab::poll`, never from `render`.

use std::borrow::Cow;
use std::path::Path;
use std::time::SystemTime;

use super::{Buffer, StatusKind, clamp_cursor_to};
use crate::merge3::{Merge3, map_row, merge3};

/// What [`Buffer::check_disk`] found (each change reported once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskChange {
    /// Nothing new on disk (or the buffer follows no file).
    None,
    /// The buffer was clean: it now shows the file's new text.
    Reloaded,
    /// The buffer was dirty and the file's changes kept clear of its
    /// edits: this many of them are merged in (one undo step), the edits
    /// stay unsaved.
    Merged(usize),
    /// The file changed where the unsaved edits are: the edits are kept,
    /// nothing merged.
    ChangedWhileDirty,
    /// The file is gone: the text is kept (`:w` recreates it).
    Deleted,
}

/// `path`'s `(mtime, len)`, `None` when it can't be stat'ed.
pub(super) fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// `text` as a buffer holds it: `\r\n` read as `\n` (what `Lines::from`
/// does), so a CRLF file and the LF buffer compare line by line.
fn buffer_form(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(String::from(edtui::Lines::from(text)))
    } else {
        Cow::Borrowed(text)
    }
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
    /// sessions pull it), a dirty one merges it when the changes keep
    /// clear of its edits ([`Buffer::merge_disk`]) and keeps its text
    /// otherwise. The new stamp is recorded either way, so each change is
    /// reported once.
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
            return self.merge_disk(text);
        }
        self.adopt_disk_text(text);
        DiskChange::Reloaded
    }

    /// A dirty buffer and the file's new text `disk`: three-way merge
    /// (base `original_text`, ours the buffer, theirs `disk`, all in the
    /// buffer's line form). Clean: the merged text as one undo step
    /// (cursor on its line, folds opened on the changed rows),
    /// `original_text` = `disk`, still dirty, published with `disk` as
    /// the shared entry's base. A conflict changes nothing.
    fn merge_disk(&mut self, disk: String) -> DiskChange {
        let ours = self.text();
        let theirs = buffer_form(&disk).into_owned();
        let (merged, n) = match merge3(&buffer_form(&self.original_text), &ours, &theirs) {
            Merge3::Clean(merged, n) => (merged, n),
            Merge3::Conflict { .. } => return DiskChange::ChangedWhileDirty,
        };
        if merged != ours {
            let row = map_row(&ours, &merged, self.editor.cursor.row);
            // `u` gives the buffer from before the merge back.
            self.editor.capture_undo();
            self.adopt_text(&merged);
            self.editor.cursor.row = row;
            clamp_cursor_to(&mut self.editor, &merged);
        }
        self.dirty = merged != theirs;
        self.original_text = disk;
        if let Some(store) = self.docs.as_ref() {
            self.doc_version = store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .publish_merged(&self.path, &merged, self.dirty, &self.original_text);
        }
        // Every change of theirs was already ours: nothing to report.
        if n == 0 {
            DiskChange::None
        } else {
            DiskChange::Merged(n)
        }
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
