//! Find in page: `search`, `search-next`/`search-prev`, `/` and `?` (the prefix rule is
//! `ermine_core::search`, applied in `run_command_line`), incremental search while the
//! command line is edited, and CEF's `FindHandler` results as statusbar messages.
//!
//! CEF's `BrowserHost::find` always wraps around the page (Chromium's find bar has no
//! "stop at the end"), so `search.wrap = false` cannot stop at the last match;
//! `search.wrap_messages` is honoured by watching the active match ordinal go round.

use super::*;
use ermine_core::search;

/// How long a `command.run` waits for the page's answer to a search.
const SEARCH_ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// The window's current search: its text and direction, the pane it runs in and the
/// engine's last final report. `Shell::search` is the active window's; every other
/// window keeps its own in its `WindowSlot` (`windows.rs` swaps them with the window),
/// so the find results of a pane, handled with its window swapped in, meet its search.
pub(super) struct Search {
    text: String,
    reverse: bool,
    match_case: bool,
    browser: i32,
    /// Matches on the page and the active one (1-based), from the last final update.
    count: i32,
    ordinal: i32,
    /// The direction of the latest `search-next`/`search-prev` step; `None` for a new search.
    step: Option<bool>,
    /// Highlights are on the page: cleared by `search` without text, or taken over by
    /// caret mode as the selection.
    shown: bool,
    /// A `command.run` waiting for the result (`rpc_waiters` key `(0, id)`) and until when.
    waiter: Option<(u64, Instant)>,
    /// Select the first match once the session has counted them (not while typing).
    select: bool,
    /// Typed in caret mode: go back to caret mode at the match once it is selected.
    to_caret: bool,
}

impl Shell {
    fn find_host(&self, browser: i32) -> Option<BrowserHost> {
        let (t, p) = self.locate(browser)?;
        self.tabs[t].get(p)?.browser.as_ref()?.host()
    }

    /// A search moves to another pane: its highlights in the old one go. They stayed
    /// there, active match box and all, and `<Escape>` no longer reached them (it clears
    /// the current search only).
    fn search_leave_pane(&mut self, browser: i32) {
        let Some(old) = self.search.take() else {
            return;
        };
        if old.shown
            && old.browser != browser
            && let Some(h) = self.find_host(old.browser)
        {
            h.stop_finding(1);
        }
        self.search_answer(old.waiter, Vec::new());
    }

    /// Command mode is being left (the command line still holds its text). A `/` or `?`
    /// line left without Return clears what incremental search highlighted, as closing
    /// Chrome's find bar does; one typed in caret mode goes back to caret mode, at the
    /// match when it was accepted.
    pub(super) fn search_left_cmdline(&mut self) {
        let accepted = std::mem::take(&mut self.cmdline_accepted);
        let from_caret = std::mem::take(&mut self.cmdline_from_caret);
        if search::typed(&self.state.cmdline).is_none() {
            return;
        }
        if !accepted {
            // Back to caret mode: keep the selection, `Unselect` would race the caret.
            self.search_clear(from_caret);
            if from_caret {
                self.core
                    .modeman
                    .enter(KeyMode::Caret, "search abandoned", true);
            }
            return;
        }
        if !from_caret {
            return;
        }
        // `command-accept` ran the search already: settled on a match, or waiting for it.
        match self.search.as_mut() {
            Some(s) if s.shown && s.count > 0 && s.ordinal > 0 => {
                self.core
                    .modeman
                    .enter(KeyMode::Caret, "search in caret mode", true);
            }
            Some(s) if s.shown => s.to_caret = true,
            _ => self
                .core
                .modeman
                .enter(KeyMode::Caret, "search in caret mode", true),
        }
    }

    /// A `command.run` is running: make it wait for the page's answer.
    fn search_waiter(&mut self) -> Option<(u64, Instant)> {
        if self.rpc_capture.is_empty() {
            return None;
        }
        self.next_search_waiter += 1;
        let id = self.next_search_waiter;
        self.rpc_inflight.push((0, id));
        Some((id, Instant::now() + SEARCH_ANSWER_TIMEOUT))
    }

    /// Answer a waiting `command.run` (if any) with `messages`.
    fn search_answer(&mut self, waiter: Option<(u64, Instant)>, messages: Vec<(String, String)>) {
        if let Some((id, _)) = waiter {
            self.rpc_remote_answered(0, id, messages);
        }
    }

    /// `search [--reverse] [TEXT]`: a new search in the current pane; no text clears the
    /// highlights (the text stays for `n`/`N`, as in qutebrowser).
    pub(super) fn cmd_search(&mut self, text: &str, reverse: bool) {
        self.search_start(text, reverse, false);
    }

    /// The command line changed: with `search.incremental`, highlight what follows `/` or
    /// `?`. Only highlight: a step per key would move the active match along with every
    /// letter typed. Return (`command-accept`) then selects the first match.
    pub(super) fn search_incremental(&mut self) {
        if self.core.modeman.mode != KeyMode::Command
            || !self.core.config.get_bool("search.incremental")
        {
            return;
        }
        if let Some((text, reverse)) = search::typed(&self.state.cmdline) {
            let text = text.to_string();
            self.search_start(&text, reverse, true);
        }
    }

    /// Take the highlights off the page (the text stays for `n`/`N`). `keep_selection`
    /// leaves the page's selection as it is (Chromium then selects the active match, if
    /// there is one and nothing else is selected); otherwise it is cleared too.
    fn search_clear(&mut self, keep_selection: bool) {
        if let Some(s) = self.search.as_mut()
            && s.shown
        {
            s.shown = false;
            s.ordinal = 0;
            s.to_caret = false;
            let (browser, waiter) = (s.browser, s.waiter.take());
            if let Some(h) = self.find_host(browser) {
                h.stop_finding(!keep_selection as i32);
            }
            self.search_answer(waiter, Vec::new());
        }
    }

    /// CEF's find: `find_next = 0` starts a session that counts and highlights the
    /// matches (its results carry active match 0); `find_next = 1` selects the next match.
    /// A step is dropped while a session is still pending (Chromium delays the find for
    /// short text while you type, and CEF ignores a step meanwhile; a step alone before the
    /// browser's first session is ignored too), so the first match is selected only once
    /// the session has answered (`find_result`).
    fn search_start(&mut self, text: &str, reverse: bool, highlight_only: bool) {
        if text.is_empty() {
            return self.search_clear(false);
        }
        let Some(browser) = self.current_id() else {
            return;
        };
        let Some(host) = self.find_host(browser) else {
            return;
        };
        let match_case =
            search::match_case(&self.core.config.get_string("search.ignore_case"), text);
        let cef_text = CefString::from(text);
        if let Some(s) = &self.search
            && s.shown
            && s.browser == browser
            && s.text == text
            && s.reverse == reverse
            && s.match_case == match_case
        {
            if highlight_only {
                return;
            }
            // Settled on a match (or on none): report it again instead of moving on, as
            // qutebrowser ignores duplicate requests. Synchronous, so a running
            // `command.run` captures the message directly.
            if s.count == 0 || s.ordinal > 0 {
                let (count, ordinal) = (s.count, s.ordinal);
                self.search_report(text, count, ordinal, None);
                return;
            }
            // Highlighted while typing: select the first match, now if the session has
            // answered, else when it does.
            if s.count > 0 {
                host.find(Some(&cef_text), !reverse as i32, match_case as i32, 1);
            }
            let waiter = self.search_waiter();
            let old = self.search.as_mut().and_then(|s| {
                s.select = s.count < 0;
                std::mem::replace(&mut s.waiter, waiter)
            });
            self.search_answer(old, Vec::new());
            return;
        }
        self.search_leave_pane(browser);
        let waiter = self.search_waiter();
        host.find(Some(&cef_text), !reverse as i32, match_case as i32, 0);
        self.search = Some(Search {
            text: text.to_string(),
            reverse,
            match_case,
            browser,
            count: -1,
            ordinal: 0,
            step: None,
            shown: true,
            waiter,
            select: !highlight_only,
            to_caret: false,
        });
    }

    /// `search-next`/`search-prev` (`prev`), `count` times. A search started in another
    /// pane starts over in this one.
    pub(super) fn cmd_search_step(&mut self, prev: bool, count: usize) {
        let Some(s) = &self.search else {
            return;
        };
        let (text, reverse) = (s.text.clone(), s.reverse);
        let Some(browser) = self.current_id() else {
            return;
        };
        if s.browser != browser {
            self.search_leave_pane(browser);
            return self.cmd_search(&text, reverse);
        }
        let Some(host) = self.find_host(browser) else {
            return;
        };
        let forward = reverse == prev;
        let waiter = self.search_waiter();
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let old = std::mem::replace(&mut s.waiter, waiter);
        s.step = Some(forward);
        s.shown = true;
        for _ in 0..count.max(1) {
            host.find(
                Some(&CefString::from(text.as_str())),
                forward as i32,
                s.match_case as i32,
                1,
            );
        }
        self.search_answer(old, Vec::new());
    }

    /// Show the statusbar message for a result and return it as `(level, text)`.
    fn search_report(
        &mut self,
        text: &str,
        count: i32,
        ordinal: i32,
        wrapped: Option<&str>,
    ) -> (String, String) {
        if count <= 0 {
            let msg = search::not_found(text);
            self.error(msg.clone());
            return ("error".into(), msg);
        }
        let matches = search::match_message(ordinal, count);
        let msg = match wrapped {
            Some(w) => format!("{w} ({matches})"),
            None => matches,
        };
        self.info(msg.clone());
        ("info".into(), msg)
    }

    /// CEF's `on_find_result` (final updates only matter).
    pub(super) fn find_result(
        &mut self,
        browser: i32,
        request: i32,
        count: i32,
        ordinal: i32,
        final_update: bool,
    ) {
        tracing::debug!(
            browser,
            request,
            count,
            ordinal,
            final_update,
            "find result"
        );
        if !final_update {
            return;
        }
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if s.browser != browser || !s.shown {
            return;
        }
        // A session's answer: matches counted, none selected yet. Select the first one
        // when asked to (the step's answer is reported), else wait for `n` or Return.
        if count > 0 && ordinal <= 0 {
            s.count = count;
            if std::mem::take(&mut s.select) {
                let (text, forward, case) = (s.text.clone(), !s.reverse, s.match_case);
                if let Some(h) = self.find_host(browser) {
                    h.find(
                        Some(&CefString::from(text.as_str())),
                        forward as i32,
                        case as i32,
                        1,
                    );
                }
            }
            return;
        }
        s.select = false;
        let prev = s.ordinal;
        s.count = count;
        s.ordinal = ordinal;
        let wrapped = s
            .step
            .and_then(|fwd| search::wrap_message(fwd, prev, ordinal));
        let (text, waiter) = (s.text.clone(), s.waiter.take());
        let to_caret = std::mem::take(&mut s.to_caret);
        let wrapped = wrapped.filter(|_| self.core.config.get_bool("search.wrap_messages"));
        let msg = self.search_report(&text, count, ordinal, wrapped);
        self.search_answer(waiter, vec![msg]);
        if to_caret {
            // Searched in caret mode: back to it, at the match (or where the caret was).
            self.core
                .modeman
                .enter(KeyMode::Caret, "search in caret mode", true);
            self.process_mode_events();
        }
    }

    /// The earliest deadline of a `command.run` waiting for a search, in any window.
    pub(super) fn search_deadline(&self) -> Option<Instant> {
        std::iter::once(&self.search)
            .chain(self.others.iter().map(|o| &o.search))
            .filter_map(|s| s.as_ref()?.waiter)
            .map(|(_, at)| at)
            .min()
    }

    /// A `command.run` whose search got no answer in time is answered without one, in
    /// whichever window it searched.
    pub(super) fn search_tick(&mut self, now: Instant) {
        let late: Vec<_> = std::iter::once(&mut self.search)
            .chain(self.others.iter_mut().map(|o| &mut o.search))
            .filter_map(|s| {
                let s = s.as_mut()?;
                s.waiter
                    .is_some_and(|(_, at)| at <= now)
                    .then(|| s.waiter.take())
            })
            .collect();
        for waiter in late {
            self.search_answer(
                waiter,
                vec![("error".into(), "search: no answer from the page".into())],
            );
        }
    }

    /// The search of a window that closed: a `command.run` waiting for it gets no answer.
    pub(super) fn search_dropped(&mut self, s: Search) {
        self.search_answer(s.waiter, Vec::new());
    }

    /// Caret mode starts on the active match: stop finding, keeping it as the page's
    /// selection. Returns whether there was one.
    pub(super) fn search_to_selection(&mut self) -> bool {
        let Some(browser) = self.current_id() else {
            return false;
        };
        let Some(s) = self.search.as_mut() else {
            return false;
        };
        if !s.shown || s.browser != browser || s.count <= 0 {
            return false;
        }
        s.shown = false;
        s.ordinal = 0;
        let waiter = s.waiter.take();
        if let Some(h) = self.find_host(browser) {
            h.stop_finding(0);
        }
        self.search_answer(waiter, Vec::new());
        true
    }
}
