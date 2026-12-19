//! The one-day rule in the shell (`ermine_core::aging`): one slow sweep, at most hourly and
//! only while something aging is held, releases what was not used for a day. It touches
//! no CEF object that is alive: a closing pane CEF never reported closed is only taken
//! off the list (its view was hidden and asked to close long before).

use super::*;

/// A pane whose close CEF has not reported after this long is dropped from
/// `closing_panes` (normally `on_before_close` comes within a second).
pub(super) const CLOSING_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Whether a pane asked to close at `since` has waited too long for CEF at `now`.
fn closing_stuck(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) >= CLOSING_LIMIT
}

impl Shell {
    /// Whether anything the sweep looks after is held, in any window.
    fn holds_aging(&self) -> bool {
        let windows_hold = std::iter::once((&self.closed_tabs, &self.closing_panes))
            .chain(
                self.others
                    .iter()
                    .map(|o| (&o.closed_tabs, &o.closing_panes)),
            )
            .any(|(closed, closing)| !closed.is_empty() || !closing.is_empty());
        windows_hold
            || self.downloads.iter().any(|d| d.finished())
            || !self.pending_dests.is_empty()
            || self.spawn_output.is_some()
            || !self.appearances.is_empty()
            || crate::safety::exempt_count() > 0
            || crate::safety::lookalike_counts().1 > 0
            || self.history.len() > crate::history::KEEP_RECENT
    }

    /// Start or stop the sweep's clock (after every event: cheap, no allocation).
    pub(super) fn arm_sweep(&mut self) {
        let holding = self.holds_aging();
        self.sweep.deadline(holding, Instant::now());
    }

    pub(super) fn sweep_deadline(&self) -> Option<Instant> {
        self.sweep.next()
    }

    pub(super) fn sweep_tick(&mut self, now: Instant) {
        if self.sweep.due(now) {
            self.sweep_aged(now);
        }
    }

    /// Release what was not used for a day (`now` is the clock, for tests).
    pub(super) fn sweep_aged(&mut self, now: Instant) {
        let mut released = 0;
        released += self.closed_tabs.sweep(now);
        for o in &mut self.others {
            released += o.closed_tabs.sweep(now);
        }
        released += self.cmd_history.sweep(now);
        if self
            .history_pos
            .as_ref()
            .is_some_and(|(i, _)| *i >= self.cmd_history.len())
        {
            self.history_pos = None;
        }
        if super::downloads::prune_downloads(&mut self.downloads, now) {
            released += 1;
            self.refresh_downloads();
        }
        released += self.pending_dests.sweep(now);
        if self
            .spawn_output
            .as_ref()
            .is_some_and(|(used, ..)| ermine_core::aging::expired(used.get(), now))
        {
            self.spawn_output = None;
            released += 1;
        }
        released += self.marks.sweep(now);
        released += self.macros.sweep(now);
        released += self.appearances.sweep(now);
        released += crate::safety::sweep(now);
        released += crate::safety::sweep_visits(now);
        // Unix seconds for the history, shifted as far as `now` is ahead of the clock.
        let unix =
            crate::history::now() + now.saturating_duration_since(Instant::now()).as_secs() as i64;
        released += self.history.sweep(unix);
        // Closing panes CEF never reported closed: off the list, so the window can go.
        let stuck = |p: &Pane| closing_stuck(p.last_used, now);
        let mut dropped = 0;
        for list in std::iter::once(&mut self.closing_panes)
            .chain(self.others.iter_mut().map(|o| &mut o.closing_panes))
        {
            let before = list.len();
            list.retain(|p| !stuck(p));
            dropped += before - list.len();
        }
        if dropped > 0 {
            tracing::warn!(dropped, "closing panes CEF never reported closed");
            released += dropped;
            self.drop_closed_windows();
        }
        if released > 0 {
            tracing::debug!(released, "one-day sweep");
        }
    }

    /// `:open` completion for URLs the in-memory history let go of (`history.rs`): the
    /// database is asked on the history worker, once per word, and the rows are added to
    /// the menu when they come (the focused row stays).
    pub(super) fn complete_older_history(&mut self, completion: &mut Completion) {
        if !self.history.has_older() {
            return;
        }
        let Some(word) = completion.history_partial.clone() else {
            return;
        };
        // A limit the in-memory copy covers lists nothing older (as before the bound).
        let max_items = self.core.config.get_int("completion.web_history.max_items");
        if max_items == 0 || usize::try_from(max_items).is_ok_and(|n| n <= self.history.len()) {
            return;
        }
        let Some(cache) = self.completion_cache.as_mut() else {
            return;
        };
        match &cache.older {
            Some((w, Some(rows))) if *w == word => return completion.add_history(rows),
            Some((w, None)) if *w == word => return,
            _ => {}
        }
        cache.older = Some((word.clone(), None));
        let asked = word.clone();
        self.history.search_older(&asked, move |rows| {
            call_on_main(move |s| {
                let Some(cache) = s.completion_cache.as_mut() else {
                    return;
                };
                if !cache
                    .older
                    .as_ref()
                    .is_some_and(|(w, r)| *w == word && r.is_none())
                {
                    return; // another word since
                }
                if let Some(c) = s.completion.as_mut()
                    && c.history_partial.as_deref() == Some(word.as_str())
                    && !rows.is_empty()
                {
                    c.add_history(&rows);
                }
                let any = !rows.is_empty();
                if let Some(cache) = s.completion_cache.as_mut() {
                    cache.older = Some((word, Some(rows)));
                }
                if any {
                    s.set_completion_view();
                    s.request_redraw();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closing pane waits for CEF up to `CLOSING_LIMIT`, then leaves the list; the sweep
    /// is hourly, so one goes between ten minutes and an hour and ten after its close.
    #[test]
    fn closing_panes_give_up_waiting() {
        let t0 = Instant::now();
        assert!(!closing_stuck(t0, t0 + Duration::from_secs(1)));
        assert!(!closing_stuck(
            t0,
            t0 + CLOSING_LIMIT - Duration::from_secs(1)
        ));
        assert!(closing_stuck(t0, t0 + CLOSING_LIMIT));
        assert!(CLOSING_LIMIT < ermine_core::aging::SWEEP_EVERY);
    }
}
