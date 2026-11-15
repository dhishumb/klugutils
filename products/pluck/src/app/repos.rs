//! Repos in the panel (3.29.0, `sources::repos`): opening it at a typed
//! link or a pull request's head, its keys (Space marks, Ctrl+s saves,
//! Ctrl+c copies a file, Ctrl+p its link, Ctrl+Backspace forgets a recent
//! row), a link's levels opened once its tree is in, and the save form,
//! whose one field is the search field (`Mode::RepoSave`).

use super::*;

impl PluckApp {
    /// The open level's path (empty at a source's top or outside one).
    fn trail_path(&self) -> Vec<usize> {
        self.view
            .trail()
            .map(|t| t.path.clone())
            .unwrap_or_default()
    }

    /// `Action::Repos`: Repos at what the field holds (a GitHub link
    /// Browser or the main menu offered).
    pub(super) fn repos_op(&mut self, op: sources::repos::Op) {
        match op {
            sources::repos::Op::OpenTyped => {
                let q = self.query.clone();
                if let Some(t) = self.registry.repos.as_mut().and_then(|r| r.open_typed(&q)) {
                    self.open_repos_at(t);
                }
            }
        }
    }

    /// Repos, one level down at target `t`: Left goes back to its top,
    /// and Esc there to where the panel was (the main menu when it came
    /// from it).
    pub(super) fn open_repos_at(&mut self, t: usize) {
        let from_root =
            matches!(self.view, View::Root | View::Group { .. }) || self.opened_from_root();
        self.enter_view(View::open(SourceId::Repos, 0, from_root));
        self.descend(t);
    }

    /// Repos' chords on `selected` (and Ctrl+g on a pull request row of
    /// Browser or the main menu). True: the frame's keys are done.
    pub(super) fn repos_chords(
        &mut self,
        ctx: &egui::Context,
        selected: Option<&Row>,
        chord: &impl Fn(Key) -> bool,
    ) -> bool {
        // Ctrl+g on a pull request: its code, at its head.
        if matches!(self.open_source(), None | Some(SourceId::Browser))
            && let Some((repo, n)) = selected.and_then(|r| self.registry.browser.as_ref()?.pr_of(r))
            && chord(Key::G)
        {
            if let Some(t) = self
                .registry
                .repos
                .as_mut()
                .and_then(|r| r.open_pr(&repo, n))
            {
                self.open_repos_at(t);
            }
            return true;
        }
        if self.open_source() != Some(SourceId::Repos) {
            return false;
        }
        let path = self.trail_path();
        let wake = self.waker(ctx);
        let id = match selected {
            Some(Row::Node { id, .. }) => Some(*id),
            _ => None,
        };
        let Some(r) = self.registry.repos.as_mut() else {
            return false;
        };
        let said = if !path.is_empty() && chord(Key::S) {
            Some(match r.begin_save(&path, selected, &wake) {
                Ok(m) | Err(m) => m,
            })
        } else if let Some(id) = id
            && !path.is_empty()
            && chord(Key::C)
        {
            r.copy_contents(id, &wake)
        } else if let Some(id) = id
            && !path.is_empty()
            && chord(Key::P)
        {
            r.copy_link(id)
        } else if let Some(id) = id
            && path.is_empty()
            && (chord(Key::Backspace) || chord(Key::Delete))
        {
            r.forget(id)
        } else {
            return false;
        };
        if let Some(m) = said {
            self.status = Some((m, Instant::now()));
        }
        true
    }

    /// Each frame in Repos: a link's levels opened once its tree is in
    /// (the folder, the file highlighted), and the save form's field once
    /// its default destination is known.
    pub(super) fn drive_repos(&mut self) {
        if self.open_source() != Some(SourceId::Repos) || self.detail.is_some() {
            return;
        }
        let path = self.trail_path();
        let Some(r) = self.registry.repos.as_mut() else {
            return;
        };
        if let Some((levels, picks, row)) = r.take_jump(&path)
            && let View::In { trail, .. } = &mut self.view
        {
            let first = trail.above.first().cloned().unwrap_or_default();
            let mut above = vec![first];
            above.extend(picks.into_iter().map(|p| (p, String::new())));
            *trail = Trail {
                path: levels,
                above,
            };
            self.query.clear();
            self.search_from = None;
            self.selected = row;
            self.scroll_to_selected = true;
        }
        if self.mode == Mode::Search
            && let Some(dest) = self.registry.repos.as_mut().and_then(|r| r.take_form())
        {
            self.repo_typed = Some(std::mem::replace(&mut self.query, dest));
            self.mode = Mode::RepoSave;
            self.selected = 0;
            self.search_from = None;
            self.focus_search = true;
            self.status = None;
        }
    }

    /// The save form's keys: Left and Right the choices, Enter saves (or,
    /// once done, opens the folder), Ctrl+Enter overwrites, Esc stops a
    /// save or closes the form.
    pub(super) fn handle_repo_save_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        let wake = self.waker(ctx);
        let Some(r) = self.registry.repos.as_mut() else {
            self.mode = Mode::Search;
            return;
        };
        if consume(Modifiers::NONE, Key::Escape) {
            if !r.cancel_save() {
                self.close_repo_save();
            }
            return;
        }
        for (key, back) in [(Key::ArrowLeft, true), (Key::ArrowRight, false)] {
            if consume(Modifiers::NONE, key) {
                if let Some(c) = r.cycle(&self.query, back) {
                    self.query = c;
                    self.place_caret_at_end(ctx);
                }
                return;
            }
        }
        if chord(Key::Enter) {
            let q = self.query.clone();
            let m = match r.save(&q, true, &wake) {
                Ok(m) | Err(m) => m,
            };
            self.status = Some((m, Instant::now()));
            return;
        }
        if consume(Modifiers::NONE, Key::Enter) {
            if r.save_done() {
                let m = r.open_saved();
                self.close_repo_save();
                if let Some(m) = m {
                    self.status = Some((m, Instant::now()));
                }
                return;
            }
            let q = self.query.clone();
            let m = match r.save(&q, false, &wake) {
                Ok(m) | Err(m) => m,
            };
            self.status = Some((m, Instant::now()));
        }
    }

    /// The form goes: the field holds what was typed before it.
    fn close_repo_save(&mut self) {
        if let Some(r) = self.registry.repos.as_mut()
            && !r.save_running()
        {
            r.cancel_save();
        }
        self.mode = Mode::Search;
        self.query = self.repo_typed.take().unwrap_or_default();
        self.selected = 0;
        self.focus_search = true;
    }

    /// The search field's caret after its last character (a choice put
    /// in by Left or Right).
    fn place_caret_at_end(&self, ctx: &egui::Context) {
        let Some(id) = ctx.memory(|m| m.focused()) else {
            return;
        };
        let len = self.query.chars().count();
        let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(len),
            )));
        state.store(ctx, id);
    }
}
