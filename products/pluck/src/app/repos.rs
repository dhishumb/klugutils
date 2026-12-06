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
            // Unreleased: Enter on `Fetch this repository to search it`.
            sources::repos::Op::Fetch(t) => {
                let wake = self.waker.clone().unwrap_or_else(|| Arc::new(|| {}));
                if let Some(m) = self.registry.repos.as_mut().map(|r| r.fetch_op(t, &wake)) {
                    self.status = Some((m, Instant::now()));
                }
            }
        }
    }

    /// Unreleased: Repos' list with `/word` typed (it searches inside the
    /// highlighted repository; the list stays as it is).
    pub(super) fn repos_list_search(&self) -> bool {
        self.mode == Mode::Search
            && self.open_source() == Some(SourceId::Repos)
            && self.depth() == 0
            && sources::repos::code_query(&self.query).is_some()
    }

    /// Unreleased: a repository's `/word` search the list started (Esc
    /// there goes back to the list).
    pub(super) fn repos_search_from_list(&self) -> bool {
        self.open_source() == Some(SourceId::Repos)
            && sources::repos::code_query(&self.query).is_some()
            && self
                .registry
                .repos
                .as_ref()
                .is_some_and(|r| r.came_from_list(&self.trail_path()))
    }

    /// Unreleased: Esc in a search the list started: the list, the
    /// repository highlighted (its row, wherever opening it moved it in
    /// the recent ones).
    pub(super) fn repos_back_to_list(&mut self) {
        let t = self.trail_path().first().copied();
        self.ascend();
        if let Some(at) = self.rows().iter().position(
            |r| matches!(r, Row::Node { source: SourceId::Repos, child: Some(c), .. } if Some(*c) == t),
        ) {
            self.selected = at;
            self.scroll_to_selected = true;
        }
    }

    /// Unreleased: on the list, once the pause after `/words` is over,
    /// into the highlighted repository with the search (the list's text
    /// left empty, so Esc comes back to the list as it was); with no
    /// repository highlighted, the footer says to highlight one.
    fn repos_list_descend(&mut self) {
        if !self.repos_list_search() {
            return;
        }
        let q = self.query.clone();
        if !self
            .registry
            .repos
            .as_mut()
            .is_some_and(|r| r.list_search_due(&q))
        {
            return;
        }
        let row = self.rows().get(self.selected).cloned();
        self.repos_list_go(row.as_ref());
    }

    /// Unreleased: from the list into the repository `row` is with the
    /// search the field holds (it starts at once); with no repository
    /// highlighted, the footer says to highlight one.
    fn repos_list_go(&mut self, row: Option<&Row>) {
        let child = match row {
            Some(Row::Node {
                source: SourceId::Repos,
                child: Some(c),
                ..
            }) => *c,
            _ => {
                self.status = Some((sources::repos::LIST_NONE.into(), Instant::now()));
                return;
            }
        };
        let q = self.query.clone();
        if let Some(r) = self.registry.repos.as_mut() {
            r.enter_from_list(child, &q);
        }
        self.query.clear();
        self.search_from = None;
        self.descend(child);
        self.query = q;
    }

    /// Unreleased: "code search searching timeout should show the list of
    /// files it found but it jumps to the first location. if i escape from
    /// it then i get the right view" (the user, 3.42.0). `/timeout` and
    /// Enter: the search had run by itself after the pause (a clone answers
    /// at once), so that Enter, meant to end the typing, opened the first
    /// file. Now, with `/words` typed, Enter on the list goes into the
    /// highlighted repository with the search at once, and in a repository
    /// the first Enter on the files (or on the row saying it searches)
    /// starts the search now if it has not run and leaves the list as it
    /// is; the next Enter, or any after Down or Up, opens the highlighted
    /// file (`repos_enter_opens`). Whether this Enter is that one.
    pub(super) fn repos_search_enter(&self, selected: Option<&Row>) -> bool {
        if self.mode != Mode::Search
            || self.open_source() != Some(SourceId::Repos)
            || sources::repos::code_query(&self.query).is_none()
        {
            return false;
        }
        let path = self.trail_path();
        if path.is_empty() {
            return true;
        }
        if self
            .repos_enter_opens
            .as_ref()
            .is_some_and(|(p, q)| *p == path && *q == self.query)
        {
            return false;
        }
        // A file found, or a dim row (searching…, too short); any other
        // row (the fetch) does what it says.
        match selected {
            Some(Row::Node {
                source: SourceId::Repos,
                id,
                child: None,
                ..
            }) => {
                *id == sources::repos::INFO_ID
                    || self
                        .registry
                        .hits_of(SourceId::Repos)
                        .is_some_and(|h| h.is_hit(*id))
            }
            None => true,
            _ => false,
        }
    }

    /// The Enter that ends the typing (`repos_search_enter`): on the list,
    /// into the highlighted repository with the search; in a repository,
    /// the search now and the files left as a list. Either way the next
    /// Enter opens the highlighted file.
    pub(super) fn repos_end_typing(&mut self, selected: Option<&Row>) {
        if self.depth() == 0 {
            self.repos_list_go(selected);
        } else {
            let q = self.query.clone();
            let t = self.trail_path()[0];
            if let Some(r) = self.registry.repos.as_mut() {
                r.search_now(t, &q);
            }
            if selected.is_some_and(
                |r| matches!(r, Row::Node { id, .. } if *id != sources::repos::INFO_ID),
            ) {
                self.status = Some((sources::repos::ENTER_AGAIN.into(), Instant::now()));
            }
        }
        self.repos_arm_enter();
    }

    /// From now on Enter opens the files the search the field holds found
    /// (in a repository).
    pub(super) fn repos_arm_enter(&mut self) {
        if self.open_source() == Some(SourceId::Repos)
            && self.depth() > 0
            && sources::repos::code_query(&self.query).is_some()
        {
            self.repos_enter_opens = Some((self.trail_path(), self.query.clone()));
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
        // Another text or level: its first Enter ends the typing again.
        if self
            .repos_enter_opens
            .as_ref()
            .is_some_and(|(p, q)| *p != self.trail_path() || *q != self.query)
        {
            self.repos_enter_opens = None;
        }
        self.repos_list_descend();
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
