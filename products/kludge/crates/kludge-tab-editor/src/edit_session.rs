//! The edit session: `kludge <file>[:line[:col]] ...`, kludge as
//! `$EDITOR` / `$GIT_EDITOR`. The shell marks the tab
//! (`set_edit_session`) before it opens the files, then names them
//! (`set_edit_set`). From then on nothing is indexed, no auto-workspace
//! is saved, loaded or reset, and when the last of those files closes
//! the tab posts `TabAction::EndSession { code: 0 }`; `:cq` closes
//! everything unsaved and posts code 1, so the program waiting on the
//! editor (a commit) aborts. Other buffers opened meanwhile (`:e other`)
//! do not keep the session alive.

use std::path::{Path, PathBuf};

use kludge_buffer::StatusKind;

use crate::{EditorTab, ProjectRootReason, project_root_for_detail};

impl EditorTab {
    /// Mark this tab as an edit session's (before the files open): no
    /// `IndexProject`, no auto-workspace saved, loaded or reset.
    pub fn set_edit_session(&mut self, on: bool) {
        self.edit_session = on;
    }

    /// Whether this tab belongs to an edit session.
    pub fn is_edit_session(&self) -> bool {
        self.edit_session
    }

    /// The files the edit session was asked for (the paths they were
    /// opened under). When the last one closes the tab posts
    /// `TabAction::EndSession { code: 0 }`. Only the ones that opened
    /// count: with none (a directory, an unreadable file) the session
    /// stays up on the open error - `:cq` ends it with 1.
    pub fn set_edit_set(&mut self, paths: Vec<PathBuf>) {
        self.edit_set = paths
            .into_iter()
            .filter(|p| self.buffers.iter().any(|b| &b.path == p))
            .collect();
    }

    /// Whether this tab indexes anything: `[coder] auto_index`, outside
    /// an edit session.
    fn auto_indexes(&self) -> bool {
        !self.edit_session && self.auto_index
    }

    /// The choke point for indexing: when the project root differs from
    /// the one last looked at, whatever set it (`open_path`, the first
    /// `:e`, `:wload` and the workspace picker, `restore_project`, a debug
    /// set's app), queue it once through `queue_index_for`. Called from
    /// `take_pending_action`, which the shell drains every loop; a root
    /// that has not moved costs one comparison. While indexing is off
    /// nothing is recorded, so turning `auto_index` on queues the root
    /// the editor is in.
    pub(crate) fn note_root_change(&mut self) {
        if !self.auto_indexes() || self.current_project_root == self.index_seen_root {
            return;
        }
        self.index_seen_root = self.current_project_root.clone();
        if let Some(root) = self.index_seen_root.clone() {
            self.queue_index_for(&root);
        }
    }

    /// Queue the project at `root` for `IndexProject`, unless it is
    /// queued already. A restored root carries no detection reason, so
    /// the marker walk runs again on the root itself: only a project (a
    /// `.git` / `.kludge` / `.hg` / `.svn` root, or a folder inside one -
    /// then that root) is queued, never a fallback root (`~` for
    /// `~/.zshrc`, `/etc` for `/etc/hosts`) or a folder that is gone.
    pub(crate) fn queue_index_for(&mut self, root: &Path) {
        if !self.auto_indexes() || !root.is_dir() {
            return;
        }
        let detail = project_root_for_detail(root);
        if matches!(detail.reason, ProjectRootReason::Marker(_))
            && !self.pending_index_roots.contains(&detail.root)
        {
            self.pending_index_roots.push(detail.root);
        }
    }

    /// The `EndSession` code to post now, once: `:cq`'s, or 0 when no
    /// buffer of the edit set is left (or no pane shows anything).
    pub(crate) fn edit_session_end(&mut self) -> Option<i32> {
        if let Some(code) = self.end_session.take() {
            return Some(code);
        }
        if self.edit_set.is_empty() {
            return None;
        }
        let open = self.buffers.iter().any(|b| self.edit_set.contains(&b.path));
        if open && self.layout.is_some() {
            return None;
        }
        self.edit_set.clear();
        Some(0)
    }

    /// `:cq`: in an edit session, close every buffer without saving and
    /// end the session with code 1. Anywhere else it ends nothing.
    pub(crate) fn quit_with_error(&mut self) {
        if !self.edit_session {
            self.set_status(
                ":cq ends an edit session (kludge <file>); here :q! closes the buffer".into(),
                StatusKind::Error,
            );
            return;
        }
        for i in 0..self.buffers.len() {
            self.forget_discarded_edit(i);
        }
        self.buffers.clear();
        self.layout = None;
        self.active_leaf = 0;
        self.edit_set.clear();
        self.end_session = Some(1);
    }

    /// `:close` on the last pane of an edit session while one of its
    /// files has unsaved changes: refused (the session would end with
    /// the edit hidden). Returns whether it was.
    pub(crate) fn edit_close_refused(&mut self) -> bool {
        let last_pane = matches!(self.layout, Some(crate::SplitTree::Leaf(_)));
        if !last_pane || self.edit_set.is_empty() {
            return false;
        }
        let Some(name) = self
            .buffers
            .iter()
            .find(|b| b.dirty && self.edit_set.contains(&b.path))
            .map(|b| b.path.display().to_string())
        else {
            return false;
        };
        self.set_status(
            format!("{name} has unsaved changes - :wq saves and ends, :cq aborts"),
            StatusKind::Error,
        );
        true
    }

    /// Buffer `idx` is being discarded: when it is a dirty file of the
    /// edit set, drop its shared entry too, so the unsaved text does not
    /// come back the next time the path opens (the next commit message).
    pub(crate) fn forget_discarded_edit(&mut self, idx: usize) {
        if !self.edit_session {
            return;
        }
        let Some(b) = self.buffers.get_mut(idx) else {
            return;
        };
        if b.dirty && self.edit_set.contains(&b.path) {
            b.forget_shared();
        }
    }
}
