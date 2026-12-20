//! Windows. The shell's own fields (`window`, `gfx`, `tabs`, `current`, `state`, ...) always
//! describe the *active* window; every other window lives in a `WindowSlot` in `others`.
//! Events for another window are handled by swapping its slot in, running the handler, and
//! swapping back (`with_window`), so the rest of the shell keeps its single-window shape.
//! Focus and key events activate a window for good. Privacy belongs to tabs (`panes.rs`,
//! `Private`), not to windows. With `window.single` there is one window: what would open
//! another opens as tabs of it (`take_pending_windows`).

use super::*;

pub struct WindowSlot {
    pub win_id: u32,
    pub window: Option<Arc<Window>>,
    pub gfx: Option<ui::Gfx>,
    pub tabs: Vec<Tab>,
    pub current: usize,
    pub last_tab: Option<u64>,
    pub focus_stack: ermine_core::focusstack::FocusStack<u64>,
    pub closed_tabs: ermine_core::aging::AgedList<SessionTab>,
    pub closing_panes: Vec<Pane>,
    pub state: ui::ChromeState,
    /// All tabs were asked to close; the slot goes away once their browsers are gone.
    pub closing: bool,
    /// The window's find in page (`search.rs`): each window has its own, as each has its
    /// own find bar in Chrome, so `n` goes on with the search of the window it is pressed
    /// in and `:search` clears that window's highlights only.
    pub(super) search: Option<search::Search>,
}

/// A window the event loop still has to create (`open -w`, session restore).
pub struct PendingWindow {
    pub tabs: Vec<SessionTab>,
    pub current: usize,
    /// The tabs open private, each in a context of its own.
    pub private: bool,
    /// The tabs open private in this context: tabs that were private already (a clone, a
    /// tab given to another window) keep their logins.
    pub share: Option<Rc<Private>>,
    /// Where a restored window was.
    pub geometry: Option<session::Geometry>,
}

impl PendingWindow {
    pub(super) fn is_private(&self) -> bool {
        self.private || self.share.is_some()
    }
}

thread_local! {
    /// The window whose page `focus_page` focused last, and when.
    static PAGE_FOCUSED: std::cell::Cell<Option<(u32, Instant)>> =
        const { std::cell::Cell::new(None) };
}

pub(super) fn page_focused(win: u32) {
    PAGE_FOCUSED.set(Some((win, Instant::now())));
}

/// A window manager focus for `win` right after another window's page took the
/// keyboard: handing it to `win`'s page too would start a bounce. On X11, with two
/// windows restored at once and the pointer over both, each `focus_page` made the window
/// manager focus the other window, forever (the event loop starved: RPC went unanswered).
pub(super) fn focus_bounce(win: u32) -> bool {
    PAGE_FOCUSED
        .get()
        .is_some_and(|(w, t)| w != win && t.elapsed() < Duration::from_millis(300))
}

/// A window's place for a session: outer position and inner size in logical pixels.
/// `None` where the platform does not tell (Wayland has no global positions).
pub(super) fn geometry_of(w: &Window) -> Option<session::Geometry> {
    let scale = w.scale_factor();
    let pos = w.outer_position().ok()?.to_logical::<f64>(scale);
    let size = w.inner_size().to_logical::<f64>(scale);
    Some(session::Geometry {
        x: pos.x.round() as i32,
        y: pos.y.round() as i32,
        width: size.width.round().max(1.0) as u32,
        height: size.height.round().max(1.0) as u32,
    })
}

/// Whether a window at `g` shows on one of `monitors`: its top-left corner, with room for
/// the title bar, lies on one. A display that was unplugged since would put it out of
/// reach. No monitors listed (some platforms) counts as yes.
pub(super) fn on_screen(
    monitors: impl Iterator<Item = winit::monitor::MonitorHandle>,
    g: session::Geometry,
) -> bool {
    let mut any = false;
    for m in monitors {
        any = true;
        let scale = m.scale_factor();
        let (x, y) = (g.x as f64 * scale, g.y as f64 * scale);
        let (mx, my) = (m.position().x as f64, m.position().y as f64);
        let (mw, mh) = (m.size().width as f64, m.size().height as f64);
        if x >= mx - 40.0 * scale
            && x < mx + mw - 100.0 * scale
            && y >= my - 40.0 * scale
            && y < my + mh - 100.0 * scale
        {
            return true;
        }
    }
    !any
}

/// Move and resize an open window to `g` (the size alone when the place is off-screen).
pub(super) fn place_window(w: &Window, g: session::Geometry) {
    let _ = w.request_inner_size(winit::dpi::LogicalSize::new(g.width, g.height));
    if on_screen(w.available_monitors(), g) {
        w.set_outer_position(winit::dpi::LogicalPosition::new(g.x, g.y));
    }
}

/// Chrome state that belongs to the shell, not to a window: it follows the active window.
fn carry_chrome(from: &mut ui::ChromeState, to: &mut ui::ChromeState) {
    to.prompt = from.prompt.take();
    to.completion = from.completion.take();
    to.keyhint = from.keyhint.take();
    to.cmdline = std::mem::take(&mut from.cmdline);
    to.focus_cmdline = std::mem::take(&mut from.focus_cmdline);
    to.message = from.message.take();
    to.message_level = from.message_level;
    to.keystring = std::mem::take(&mut from.keystring);
    to.downloads = std::mem::take(&mut from.downloads);
    to.downloads_height = std::mem::take(&mut from.downloads_height);
    to.downloads_top = from.downloads_top;
    to.download_colors = from.download_colors.clone();
    to.downloads_indicator = from.downloads_indicator.take();
    to.mode = from.mode;
    to.caret_selection = std::mem::take(&mut from.caret_selection);
}

impl Shell {
    /// Exchange the active window with `others[i]`.
    fn swap_slot(&mut self, i: usize) {
        let o = &mut self.others[i];
        std::mem::swap(&mut self.win_id, &mut o.win_id);
        std::mem::swap(&mut self.window, &mut o.window);
        std::mem::swap(&mut self.gfx, &mut o.gfx);
        std::mem::swap(&mut self.tabs, &mut o.tabs);
        std::mem::swap(&mut self.current, &mut o.current);
        std::mem::swap(&mut self.last_tab, &mut o.last_tab);
        std::mem::swap(&mut self.focus_stack, &mut o.focus_stack);
        std::mem::swap(&mut self.closed_tabs, &mut o.closed_tabs);
        std::mem::swap(&mut self.closing_panes, &mut o.closing_panes);
        std::mem::swap(&mut self.state, &mut o.state);
        std::mem::swap(&mut self.window_closing, &mut o.closing);
        std::mem::swap(&mut self.search, &mut o.search);
    }

    /// The windows that are not active, in the order they were opened (by window id).
    /// `others` itself is reshuffled by every activation (`swap_slot`), focus events
    /// included, so lists and sessions use this order: a restore opens the windows in it
    /// (`Session::restore_order`) and they come back as they were.
    pub(super) fn others_in_order(&self) -> Vec<&WindowSlot> {
        let mut v: Vec<&WindowSlot> = self.others.iter().collect();
        v.sort_by_key(|o| o.win_id);
        v
    }

    /// `Some(None)` = the active window, `Some(Some(i))` = `others[i]`, `None` = unknown.
    fn window_pos(&self, id: WindowId) -> Option<Option<usize>> {
        if self.window.as_ref().is_some_and(|w| w.id() == id) {
            return Some(None);
        }
        self.others
            .iter()
            .position(|o| o.window.as_ref().is_some_and(|w| w.id() == id))
            .map(Some)
    }

    /// The window owning browser `browser`, closing panes included (their
    /// `on_before_close` must reach the window that waits for it).
    fn browser_pos(&self, browser: i32) -> Option<Option<usize>> {
        let owns = |tabs: &[Tab], closing: &[Pane]| {
            tabs.iter()
                .any(|t| t.panes().iter().any(|p| p.id == browser))
                || closing.iter().any(|p| p.id == browser)
        };
        if owns(&self.tabs, &self.closing_panes) {
            return Some(None);
        }
        self.others
            .iter()
            .position(|o| owns(&o.tabs, &o.closing_panes))
            .map(Some)
    }

    /// Run `f` with window `id` swapped in (temporarily, unless it is active already).
    pub(super) fn with_window<R>(
        &mut self,
        id: WindowId,
        f: impl FnOnce(&mut Shell) -> R,
    ) -> Option<R> {
        match self.window_pos(id)? {
            None => Some(f(self)),
            Some(i) => {
                self.swap_slot(i);
                let r = f(self);
                self.swap_slot(i);
                Some(r)
            }
        }
    }

    /// Run `f` with the window owning `browser` swapped in; the active window for events
    /// that carry no browser.
    pub(super) fn with_browser_window<R>(
        &mut self,
        browser: Option<i32>,
        f: impl FnOnce(&mut Shell) -> R,
    ) -> R {
        match browser.and_then(|b| self.browser_pos(b)).flatten() {
            None => f(self),
            Some(i) => {
                self.swap_slot(i);
                let r = f(self);
                self.swap_slot(i);
                r
            }
        }
    }

    /// Make window `id` the active one. Returns false if it is unknown.
    pub(super) fn activate_window(&mut self, id: WindowId) -> bool {
        match self.window_pos(id) {
            None => false,
            Some(None) => true,
            Some(Some(i)) => {
                self.activate_slot(i);
                true
            }
        }
    }

    pub(super) fn activate_browser_window(&mut self, browser: i32) {
        if let Some(Some(i)) = self.browser_pos(browser) {
            self.activate_slot(i);
        }
    }

    fn activate_slot(&mut self, i: usize) {
        let mut chrome = std::mem::take(&mut self.state);
        self.swap_slot(i);
        carry_chrome(&mut chrome, &mut self.state);
        self.others[i].state = chrome;
        // A hint session belongs to a tab of the window it started in.
        if self.core.modeman.mode == KeyMode::Hint
            && self
                .hinting
                .as_ref()
                .is_some_and(|h| self.locate(h.tab).is_none())
        {
            let _ = self
                .core
                .modeman
                .leave(KeyMode::Hint, "window changed", true);
            self.process_mode_events();
        }
        tracing::debug!(win = self.win_id, "window activated");
        self.sync_chrome();
        self.relayout();
        self.request_redraw();
    }

    // --- creation ----------------------------------------------------------------------------

    /// Ask the event loop for a new window showing `urls`, one tab each (`open -w`).
    pub(super) fn open_window(&mut self, urls: Vec<String>, current: usize, private: bool) {
        let tabs = urls.iter().map(|u| SessionTab::single(u)).collect();
        self.open_window_tabs(tabs, current, private);
    }

    /// A new window for `url` opened from the current tab (`open -w`, `help -w`): private
    /// with it when that tab is private, sharing its logins, as `open -t` is.
    pub(super) fn open_window_here(&mut self, url: String) {
        let private = self.cur_private();
        self.open_window_in(vec![SessionTab::single(&url)], 0, private);
    }

    /// Ask the event loop for a new window with these tabs, panes included (`tab-give`,
    /// `undo -w`, session restore).
    pub(super) fn open_window_tabs(
        &mut self,
        tabs: Vec<SessionTab>,
        current: usize,
        private: bool,
    ) {
        if tabs.is_empty() {
            return;
        }
        self.pending_windows.push(PendingWindow {
            tabs,
            current,
            private,
            share: None,
            geometry: None,
        });
    }

    /// `open_window_tabs` with the tabs in `private`'s context (None: normal tabs): what
    /// a private tab's page opens in a new window, or a private tab moving to one.
    pub(super) fn open_window_in(
        &mut self,
        tabs: Vec<SessionTab>,
        current: usize,
        private: Option<Rc<Private>>,
    ) {
        if tabs.is_empty() {
            return;
        }
        self.pending_windows.push(PendingWindow {
            tabs,
            current,
            private: false,
            share: private,
            geometry: None,
        });
    }

    /// Ask the event loop for a session's window, where it was. Like every new window it
    /// becomes the active one.
    pub(super) fn open_session_window(&mut self, w: &session::SessionWindow) {
        if w.tabs.is_empty() {
            return;
        }
        self.pending_windows.push(PendingWindow {
            tabs: w.tabs.clone(),
            current: w.current,
            private: false,
            share: None,
            geometry: w.geometry,
        });
    }

    /// The windows the event loop is to create now. With `window.single` there are none:
    /// what asked for a window (`open -w`, `tab-clone -w`, `undo -w`, `tab-give`, a second
    /// `ermine URL` with `new_instance_open_target = window`) gets tabs in the one window.
    pub(super) fn take_pending_windows(&mut self) -> Vec<PendingWindow> {
        let pending = std::mem::take(&mut self.pending_windows);
        if pending.is_empty()
            || self.window.is_none()
            || !self.cef_ready
            || !self.core.config.get_bool("window.single")
        {
            return pending;
        }
        for p in pending {
            self.adopt_window(p);
        }
        Vec::new()
    }

    /// The privacy of tab `n` of a window to open: the shared context, or one of its own.
    fn pending_private(&mut self, p: &PendingWindow) -> Option<Rc<Private>> {
        match &p.share {
            Some(share) => Some(share.clone()),
            None if p.private => self.new_private(),
            None => None,
        }
    }

    /// `window.single`: open a would-be window's tabs here, where `open -t` would put
    /// them, its current tab in front.
    fn adopt_window(&mut self, p: PendingWindow) {
        tracing::debug!(tabs = p.tabs.len(), "window.single: a window opens as tabs");
        let first = self.new_tab_index(false).min(self.tabs.len());
        let mut opened = 0;
        for (n, tab) in p.tabs.iter().enumerate() {
            let private = self.pending_private(&p);
            if p.is_private() && private.is_none() {
                continue; // no context: never open a private tab as a normal one
            }
            let background = n != p.current.min(p.tabs.len() - 1);
            if self.open_session_tab_in(tab, background, first + opened, private) {
                opened += 1;
            }
        }
        self.relayout();
        self.sync_chrome();
        self.request_redraw();
    }

    /// The event loop created the window: park the active one and open the tabs in it.
    pub(super) fn add_window(&mut self, window: Arc<Window>, gfx: ui::Gfx, p: PendingWindow) {
        self.next_win_id += 1;
        let mut chrome = std::mem::take(&mut self.state);
        let slot = WindowSlot {
            win_id: self.next_win_id,
            window: Some(window),
            gfx: Some(gfx),
            tabs: Vec::new(),
            current: 0,
            last_tab: None,
            focus_stack: ermine_core::focusstack::FocusStack::new(10),
            closed_tabs: ermine_core::aging::AgedList::new(super::UNDO_HARD_CAP),
            closing_panes: Vec::new(),
            state: ui::ChromeState::default(),
            closing: false,
            search: None,
        };
        self.others.push(slot);
        let i = self.others.len() - 1;
        self.swap_slot(i);
        carry_chrome(&mut chrome, &mut self.state);
        self.others[i].state = chrome;
        tracing::info!(win = self.win_id, private = p.is_private(), "window opened");
        self.restoring = true;
        for (n, tab) in p.tabs.iter().enumerate() {
            let private = self.pending_private(&p);
            if p.is_private() && private.is_none() {
                continue; // no context: never open a private tab as a normal one
            }
            let background = n != p.current;
            let pos = self.tabs.len();
            self.open_session_tab_in(tab, background, pos, private);
        }
        self.restoring = false;
        self.relayout();
        self.sync_chrome();
        self.request_redraw();
    }

    // --- closing -----------------------------------------------------------------------------

    /// Browsers alive in every window: the panes of the tabs that are not discarded and
    /// those still closing.
    pub(super) fn total_browsers(&self) -> usize {
        let count = |tabs: &[Tab], closing: &[Pane]| {
            tabs.iter()
                .flat_map(|t| t.panes())
                .filter(|p| p.browser.is_some())
                .count()
                + closing.len()
        };
        count(&self.tabs, &self.closing_panes)
            + self.serp_browsers()
            + self
                .others
                .iter()
                .map(|o| count(&o.tabs, &o.closing_panes))
                .sum::<usize>()
    }

    /// `:close` and the title bar's close button: close window `id`, or quit when no other
    /// window is left open (qutebrowser's `close`). Another window becomes active once the
    /// closed one's browsers are gone (`drop_closed_windows`).
    pub(super) fn close_window_or_quit(&mut self, id: WindowId) {
        let open = usize::from(self.window.is_some() && !self.window_closing)
            + self.others.iter().filter(|o| !o.closing).count();
        if open > 1 && !self.quitting {
            tracing::debug!(win = self.win_id, "closing the window");
            self.close_window(id);
        } else {
            self.quit_confirmed(None);
        }
    }

    /// Close every tab of the window; the slot is dropped once CEF reports them gone.
    pub(super) fn close_window(&mut self, id: WindowId) {
        // A hidden results page may be this window's child view (`serp.rs`).
        self.serp_close_all(ermine_core::serp::Status::Cancelled);
        self.with_window(id, |s| {
            s.window_closing = true;
            let tabs = std::mem::take(&mut s.tabs);
            s.current = 0;
            for tab in tabs {
                let id = tab.id();
                for pane in tab.into_panes() {
                    s.retire_pane(pane, id);
                }
                s.emit_tab_closed(id);
            }
        });
        self.drop_closed_windows();
    }

    /// Remove slots whose tabs are gone; if the active window is among them, move to another.
    pub(super) fn drop_closed_windows(&mut self) {
        if self.quitting {
            return;
        }
        if self.window_closing && self.tabs.is_empty() && self.closing_panes.is_empty() {
            if let Some(i) = self.others.iter().position(|o| !o.closing) {
                self.activate_slot(i);
                self.focus_page();
            } else {
                self.quit();
                return;
            }
        }
        let before = self.others.len();
        let gone = |o: &WindowSlot| o.closing && o.tabs.is_empty() && o.closing_panes.is_empty();
        // A `command.run` waiting for a search in a window that goes is answered now.
        let waiters: Vec<_> = self
            .others
            .iter_mut()
            .filter(|o| gone(o))
            .filter_map(|o| o.search.take())
            .collect();
        for s in waiters {
            self.search_dropped(s);
        }
        self.others.retain(|o| !gone(o));
        if self.others.len() != before {
            tracing::info!("window closed");
        }
    }

    /// `window-only`: close every other window.
    pub(super) fn cmd_window_only(&mut self) {
        let ids: Vec<WindowId> = self
            .others
            .iter()
            .filter_map(|o| o.window.as_ref().map(|w| w.id()))
            .collect();
        for id in ids {
            self.close_window(id);
        }
    }

    /// `tab-give [win_id] [--private]`: move the current tab to another window (a new one
    /// without `win_id`). The page is reopened there; CEF views cannot change parent. A
    /// private tab stays private, in its context (its logins survive the move);
    /// `--private` makes a normal tab private, in a new one.
    pub(super) fn cmd_tab_give(&mut self, win_id: Option<&str>, private: bool) {
        let Some(tab) = self.tabs.get(self.current) else {
            return self.error("No tab to give".into());
        };
        // Views cannot change their parent window: the tab is reopened there, panes and all.
        let saved = session_tab(tab);
        let share = tab.focused_pane().private.clone();
        match win_id {
            None => {
                // `window.single`: there is no other window to give it to. Reopening the
                // tab in place would only reload it, unless it is to become private.
                if self.core.config.get_bool("window.single") && (share.is_some() || !private) {
                    return self.info("window.single: the tab stays in this window".into());
                }
                match share {
                    Some(share) => self.open_window_in(vec![saved], 0, Some(share)),
                    None => self.open_window_tabs(vec![saved], 0, private),
                }
                self.close_tab(self.current, true);
            }
            Some(w) => {
                let Ok(w) = w.parse::<u32>() else {
                    return self.error(format!("tab-give: invalid window id {w}"));
                };
                if w == self.win_id {
                    return self.error("Can't give a tab to the same window".into());
                }
                let Some(i) = self.others.iter().position(|o| o.win_id == w) else {
                    return self.error(format!("There's no window with id {w}!"));
                };
                self.close_tab(self.current, true);
                self.swap_slot(i);
                let pos = self.tabs.len();
                self.open_session_tab_in(&saved, true, pos, share);
                self.swap_slot(i);
            }
        }
    }

    /// `tab-take <win_id>/<index>`: move a tab from another window into this one.
    pub(super) fn cmd_tab_take(&mut self, spec: &str) {
        let Some((w, idx)) = spec.split_once('/') else {
            return self.error("tab-take: expected win_id/index".into());
        };
        let (Ok(w), Ok(idx)) = (w.parse::<u32>(), idx.parse::<usize>()) else {
            return self.error(format!("tab-take: invalid value {spec}"));
        };
        let Some(i) = self.others.iter().position(|o| o.win_id == w) else {
            return self.error(format!("There's no window with id {w}!"));
        };
        let saved = {
            self.swap_slot(i);
            let saved = self
                .tabs
                .get(idx.wrapping_sub(1))
                .map(|t| (session_tab(t), t.focused_pane().private.clone()));
            if saved.is_some() {
                self.close_tab(idx - 1, true);
            }
            self.swap_slot(i);
            saved
        };
        match saved {
            Some((saved, private)) => {
                let pos = self.new_tab_index(false);
                self.open_session_tab_in(&saved, false, pos, private);
            }
            None => self.error(format!("There's no tab with index {idx} in window {w}!")),
        }
    }
}
