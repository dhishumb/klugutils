//! The ex commands over every buffer the tab holds, shown in a pane or
//! not: `:wa` / `:wall` write each dirty file buffer through the buffer's
//! own `:w` path (`Buffer::write_file`); `:wqa` / `:xa` write them and,
//! when every write landed, close every buffer the way `:q` closes one;
//! `:qa` closes every buffer when none is dirty and `:qa!` discards. In an
//! edit session (`kludge <file>`) closing every buffer ends it with 0,
//! like `:wq` / `:q!` on the last file.

use kludge_buffer::StatusKind;

use crate::EditorTab;

/// What one `:wa` did.
struct WriteAll {
    written: usize,
    scratch: usize,
    failed: Vec<(String, String)>,
}

impl WriteAll {
    fn status(&self) -> (String, StatusKind) {
        let scratch = if self.scratch > 0 {
            format!(", skipped {} scratch", self.scratch)
        } else {
            String::new()
        };
        if !self.failed.is_empty() {
            let why = self
                .failed
                .iter()
                .map(|(name, e)| format!("{name}: {e}"))
                .collect::<Vec<_>>()
                .join("; ");
            return (
                format!(
                    "wrote {}, failed {}: {why}{scratch}",
                    self.written,
                    self.failed.len()
                ),
                StatusKind::Error,
            );
        }
        let msg = match self.written {
            0 => format!("nothing to write{scratch}"),
            1 => format!("wrote 1 file{scratch}"),
            n => format!("wrote {n} files{scratch}"),
        };
        (msg, StatusKind::Info)
    }
}

impl EditorTab {
    /// Run `cmd` when it is one of the every-buffer commands; whether it was.
    pub(crate) fn all_buffers_command(&mut self, cmd: &str) -> bool {
        match cmd {
            ":wa" | ":wall" => {
                let r = self.write_all();
                let (msg, kind) = r.status();
                self.set_status(msg, kind);
            }
            ":wqa" | ":wqall" | ":xa" | ":xall" => {
                let r = self.write_all();
                let (msg, kind) = r.status();
                if !r.failed.is_empty() {
                    self.set_status(msg, kind);
                } else if r.scratch > 0 {
                    self.set_status(
                        format!("{msg}: nothing closed (:w <path> saves a scratch, :qa! discards)"),
                        StatusKind::Error,
                    );
                } else {
                    self.close_all_buffers();
                    self.set_status(msg, kind);
                }
            }
            ":qa" | ":qall" | ":quita" | ":quitall" => self.quit_all(),
            ":qa!" | ":qall!" | ":quita!" | ":quitall!" => self.close_all_buffers(),
            _ => return false,
        }
        true
    }

    /// `:qa`: close every buffer when none is dirty, else refuse with a
    /// status line naming how many are. The shell's `<leader> <leader> q`
    /// runs it in an edit session (`kludge <file>`), where closing every
    /// buffer ends the session with 0.
    pub fn quit_all(&mut self) {
        let dirty = self.buffers.iter().filter(|b| b.dirty).count();
        if dirty > 0 {
            let have = if dirty == 1 {
                "1 buffer has".to_string()
            } else {
                format!("{dirty} buffers have")
            };
            self.set_status(
                format!("{have} unsaved edits: :wqa writes, :qa! discards"),
                StatusKind::Error,
            );
        } else {
            self.close_all_buffers();
        }
    }

    /// The names of the dirty buffers, in buffer order: a file's name, a
    /// scratch's `[label]` (`Tab::unsaved_buffers`, the quit confirm).
    pub(crate) fn unsaved_buffer_names(&self) -> Vec<String> {
        self.buffers
            .iter()
            .filter(|b| b.dirty)
            .map(|b| {
                if b.is_scratch() {
                    return b.path.display().to_string();
                }
                b.path.file_name().map_or_else(
                    || b.path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

    /// `:wa`: every dirty, file-backed buffer through `Buffer::write_file`
    /// (the `:w` path); a failure doesn't stop the rest, a scratch is
    /// counted and left alone.
    fn write_all(&mut self) -> WriteAll {
        let mut r = WriteAll {
            written: 0,
            scratch: 0,
            failed: Vec::new(),
        };
        for b in self.buffers.iter_mut().filter(|b| b.dirty) {
            if b.is_scratch() {
                r.scratch += 1;
                continue;
            }
            match b.write_file() {
                Ok(()) => r.written += 1,
                Err(e) => {
                    let name = b.path.file_name().map_or_else(
                        || b.path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    r.failed.push((name, e));
                }
            }
        }
        r
    }

    /// Close every buffer the way `:q` / `:q!` closes the last one: a
    /// discarded edit-set file leaves the shared store, the layout goes,
    /// the explorer takes the keys when it is open.
    fn close_all_buffers(&mut self) {
        for i in 0..self.buffers.len() {
            self.forget_discarded_edit(i);
        }
        self.buffers.clear();
        self.workspace_dirty = true;
        self.layout = None;
        self.active_leaf = 0;
        self.explorer_takes_empty();
    }
}
