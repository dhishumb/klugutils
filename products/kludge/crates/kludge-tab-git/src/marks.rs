//! Marks in the Status pane: `m` toggles the cursor file's mark and
//! steps down, `*` marks every file (pressed again with all marked, it
//! clears them), `Esc` clears them. While any file is marked, `d` /
//! `s` / `u` discard / stage / unstage the marked files - one confirm
//! for the discard, as few `git` calls as possible, on the worker.
//! Marks are per session, keyed by path: a refresh keeps them and drops
//! the paths no longer listed; another repo clears them.

use super::*;

impl GitTab {
    /// The Status pane's mark keys; `false` lets the key go on (`d` /
    /// `s` / `u` / `Esc` only take over while something is marked).
    pub(crate) fn marks_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('m') => self.toggle_mark(),
            KeyCode::Char('*') => self.mark_all(),
            KeyCode::Esc if !self.marks.is_empty() => {
                self.marks.clear();
                self.last_status_msg = Some("marks cleared".into());
            }
            KeyCode::Char('d') if !self.marks.is_empty() => self.discard_marked(),
            KeyCode::Char('s') if !self.marks.is_empty() => self.stage_marked(false),
            KeyCode::Char('u') if !self.marks.is_empty() => self.stage_marked(true),
            _ => return false,
        }
        true
    }

    /// `m`: toggle the cursor file's mark, then the next row.
    fn toggle_mark(&mut self) {
        let Some(path) = self.status.get(self.status_cursor).map(|f| f.path.clone()) else {
            return;
        };
        if !self.marks.remove(&path) {
            self.marks.insert(path);
        }
        if self.status_cursor + 1 < self.status.len() {
            self.status_cursor += 1;
            self.preview_follow(Pane::Status);
        }
        self.last_status_msg = Some(self.marked_note());
    }

    /// `*`: mark every file; with every file marked already, clear.
    fn mark_all(&mut self) {
        if self.status.is_empty() {
            return;
        }
        if self.status.iter().all(|f| self.marks.contains(&f.path)) {
            self.marks.clear();
            self.last_status_msg = Some("marks cleared".into());
        } else {
            self.marks = self.status.iter().map(|f| f.path.clone()).collect();
            self.last_status_msg = Some(self.marked_note());
        }
    }

    fn marked_note(&self) -> String {
        match self.marks.len() {
            0 => "no marks".into(),
            n => format!("{n} marked - d discard  s stage  u unstage  Esc clear"),
        }
    }

    /// The marked rows, in Status order.
    fn marked_files(&self) -> Vec<&FileStatus> {
        self.status
            .iter()
            .filter(|f| self.marks.contains(&f.path))
            .collect()
    }

    /// `d` with marks: one `y/N` naming the count, then the tracked files
    /// restored from the index in one call (staged changes stay, as the
    /// single-file `d`) and the untracked ones deleted. A conflicted file
    /// is left alone (`git restore` refuses it) and a staged-only one has
    /// nothing in the work tree to discard; the prompt says so.
    fn discard_marked(&mut self) {
        let (mut tracked, mut untracked) = (Vec::new(), Vec::new());
        let (mut conflicted, mut staged_only) = (0usize, 0usize);
        for f in self.marked_files() {
            match f.kind {
                StatusKind::Untracked => untracked.push(f.path.clone()),
                StatusKind::Conflict => conflicted += 1,
                _ if f.is_unstaged() => tracked.push(f.path.clone()),
                _ => staged_only += 1,
            }
        }
        let n = tracked.len() + untracked.len();
        if n == 0 {
            self.last_status_msg = Some(format!(
                "nothing to discard in the {} marked - staged changes stay staged",
                gitcmd::files_word(self.marks.len())
            ));
            return;
        }
        let mut notes = Vec::new();
        if !untracked.is_empty() {
            notes.push(format!("{} untracked deleted", untracked.len()));
        }
        if conflicted > 0 {
            notes.push(format!("{conflicted} conflicted skipped"));
        }
        if staged_only > 0 {
            notes.push(format!("{staged_only} staged-only kept"));
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join(", "))
        };
        self.confirm(
            format!("discard {}{notes} ? ", gitcmd::files_word(n)),
            GitOp::DiscardMany { tracked, untracked },
        );
    }

    /// `s` / `u` with marks: stage every marked file in one `git add`, or
    /// unstage the marked files that have something staged.
    fn stage_marked(&mut self, unstage: bool) {
        let files = self.marked_files();
        let paths: Vec<String> = files
            .iter()
            .filter(|f| !unstage || f.is_staged())
            .map(|f| f.path.clone())
            .collect();
        if paths.is_empty() {
            self.last_status_msg = Some(format!(
                "nothing staged in the {} marked",
                gitcmd::files_word(files.len())
            ));
            return;
        }
        let what = gitcmd::files_word(paths.len());
        self.last_status_msg = Some(if unstage {
            format!("unstaging {what}...")
        } else {
            format!("staging {what}...")
        });
        self.dispatch(if unstage {
            GitOp::UnstageMany(paths)
        } else {
            GitOp::StageMany(paths)
        });
    }

    /// After a refresh: drop the marks whose path is no longer listed.
    pub(crate) fn prune_marks(&mut self) {
        if self.marks.is_empty() {
            return;
        }
        let live: HashSet<&str> = self.status.iter().map(|f| f.path.as_str()).collect();
        self.marks.retain(|p| live.contains(p.as_str()));
    }

    /// A marks op landed: success clears the marks; a failure keeps them
    /// and reports git's text (`note_error`). Either way the panes and
    /// the Preview reload (a partial discard changed the tree too).
    pub(crate) fn merge_marks_done(&mut self, r: Result<String, String>) {
        match r {
            Ok(msg) => {
                self.marks.clear();
                self.last_status_msg = Some(msg);
            }
            Err(e) => self.note_error(e),
        }
        self.dispatch(GitOp::Refresh);
        self.load_preview();
    }

    /// The Status row's gutter: `*` on a marked file.
    pub(crate) fn mark_glyph(&self, f: &FileStatus) -> &'static str {
        if self.marks.contains(&f.path) {
            "*"
        } else {
            " "
        }
    }

    /// What the Status title adds for the marks: ` | N marked` (`compact`:
    /// ` *N`), nothing without marks.
    pub(crate) fn marks_title(&self, compact: bool) -> String {
        match (self.marks.len(), compact) {
            (0, _) => String::new(),
            (n, false) => format!(" | {n} marked"),
            (n, true) => format!(" *{n}"),
        }
    }
}
