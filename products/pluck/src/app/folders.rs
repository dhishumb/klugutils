//! Folders in the panel (Unreleased, `sources::folders`): its operations
//! (`Action::Folders`), its chords, and the field while a commit message,
//! a branch name, a stash message or a pull request's title is typed
//! (`Mode::GitText`).

use super::*;
use crate::sources::folders::git::StashVerb;
use crate::sources::folders::{self, Op, Outcome, TextNext};

impl PluckApp {
    /// `Action::Folders`: hand it to the source, then do what it says.
    pub(super) fn folders_op(&mut self, ctx: &egui::Context, op: Op) {
        // Going to a tab or opening Kludge hands the focus to Ply: the
        // panel hides once it is there (`take_handoff`).
        if matches!(op, Op::GoTo(_) | Op::Kludge(_)) {
            self.handoff = true;
        }
        let wake = self.waker(ctx);
        let Some(f) = self.registry.folders.as_mut() else {
            return;
        };
        let out = f.act(op, &wake);
        self.folders_outcome(ctx, out);
    }

    fn folders_outcome(&mut self, ctx: &egui::Context, out: Outcome) {
        match out {
            Outcome::Say(m) => self.status = Some((m, Instant::now())),
            Outcome::ShowRun(id) => self.open_detail(ctx, SourceId::Folders, id),
            Outcome::Typing(start) => {
                let typed = std::mem::replace(&mut self.query, start);
                if let Some(f) = self.registry.folders.as_mut() {
                    f.keep_query(typed);
                }
                self.mode = Mode::GitText;
                self.selected = 0;
                self.search_from = None;
                self.focus_search = true;
                self.status = None;
            }
            Outcome::Browser(op) => self.browser_op(ctx, op),
            Outcome::Nothing => {}
        }
    }

    /// Folders' chords on `selected`. True: the frame's keys are done.
    pub(super) fn folders_chords(
        &mut self,
        ctx: &egui::Context,
        selected: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
        shift_chord: &impl Fn(Key) -> bool,
    ) -> bool {
        if self.open_source() != Some(SourceId::Folders) {
            return false;
        }
        let path = self
            .view
            .trail()
            .map(|t| t.path.clone())
            .unwrap_or_default();
        let Some(src) = self.registry.folders.as_ref() else {
            return false;
        };
        let f = src.folder_of(&path, selected);
        let in_stashes = path.get(1) == Some(&folders::STASHES);
        let in_branches = path.get(1) == Some(&folders::BRANCHES);
        let op = if let Some(f) = f
            && shift_chord(Key::E)
        {
            Some(Op::Kludge(f))
        } else if let Some(f) = f
            && chord(Key::G)
        {
            Some(Op::GoTo(f))
        } else if chord(Key::C) {
            src.copy_op(&path, selected)
        } else if path.is_empty() {
            None
        } else if in_stashes && chord(Key::Enter) {
            src.stash_op(selected, StashVerb::Pop)
        } else if in_stashes && (chord(Key::Backspace) || chord(Key::Delete)) {
            src.stash_op(selected, StashVerb::Drop)
        } else if in_branches && chord(Key::N) {
            Some(Op::NewBranch(path[0]))
        } else if chord(Key::Enter) {
            Some(Op::Commit {
                f: path[0],
                stage_all: false,
            })
        } else if chord(Key::A) {
            Some(Op::StageAll(path[0]))
        } else if chord(Key::U) {
            Some(Op::UnstageAll(path[0]))
        } else if chord(Key::O) {
            Some(Op::ShowRun(path[0]))
        } else {
            None
        };
        match op {
            Some(op) => {
                self.folders_op(ctx, op);
                true
            }
            None => false,
        }
    }

    /// A Folders run view's keys: Ctrl+k stops it, Ctrl+Enter opens the
    /// pull request it made. True: taken.
    pub(super) fn folders_detail_keys(
        &mut self,
        ctx: &egui::Context,
        id: u64,
        chord: &impl Fn(Key) -> bool,
    ) -> bool {
        let Some(f) = self.registry.folders.as_mut() else {
            return false;
        };
        if chord(Key::K) {
            if let Some(m) = f.stop(id) {
                self.status = Some((m, Instant::now()));
            }
            return true;
        }
        if chord(Key::Enter) {
            match f.run_url(id) {
                Some(op) => self.folders_op(ctx, op),
                None => {
                    self.status = Some(("no pull request was made here".into(), Instant::now()))
                }
            }
            return true;
        }
        false
    }

    /// The field while a text is typed (`Mode::GitText`): Enter takes it
    /// (the next step, or the run), Esc cancels; every other key types.
    pub(super) fn handle_git_text_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if consume(Modifiers::NONE, Key::Escape) {
            self.end_git_text();
            return;
        }
        if !consume(Modifiers::NONE, Key::Enter) {
            return;
        }
        let wake = self.waker(ctx);
        let typed = self.query.clone();
        let Some(f) = self.registry.folders.as_mut() else {
            self.mode = Mode::Search;
            return;
        };
        match f.text_enter(&typed, &wake) {
            TextNext::Next(start) => {
                self.query = start;
                self.focus_search = true;
            }
            TextNext::Run(id) => {
                self.end_git_text();
                self.open_detail(ctx, SourceId::Folders, id);
            }
            TextNext::Refused(m) => self.status = Some((m, Instant::now())),
            TextNext::Gone => self.end_git_text(),
        }
    }

    /// Back to the level: the field holds what it held before.
    pub(super) fn end_git_text(&mut self) {
        let back = self.registry.folders.as_mut().map(|f| {
            f.text_cancel();
            f.take_query_back()
        });
        self.mode = Mode::Search;
        self.query = back.flatten().unwrap_or_default();
        self.selected = 0;
        self.focus_search = true;
    }
}
