//! Panes inside tabs, plyterm's model: a window has tabs, a tab has one or more panes, and
//! each pane is one CEF browser. `ermine_core::panes::Tab` keeps the pane order (dwm's:
//! masters first, then the stack), the focus, the layout (`tile` or `monocle`), the master
//! share and the master count; this module is the shell's adapter. It lays the current
//! tab's panes out and hides every other pane (`relayout`), makes the pane a click or key
//! landed in the focused one (`pane_focus_browser`), and runs the `pane-*`, `tab-merge`
//! and `tab-rename` commands. Commands that act on "the page" act on the focused pane of
//! the current tab.

use super::*;
use ermine_core::panes::{self as model, Dir};

/// The shell's tab: the core's tab of `Pane`s.
pub type Tab = model::Tab<Pane>;

/// Pixels between panes under `panes.borders`; the chrome paints the borders there.
const GAP: i32 = 3;

/// How long CEF's report that a browser got the focus may trail the `focus_page` that gave
/// it (32 ms seen on X11 under llvmpipe).
const FOCUS_ECHO: Duration = Duration::from_millis(500);

thread_local! {
    /// The browsers `focus_page` gave the keyboard to in the last `FOCUS_ECHO`, oldest first.
    static FOCUS_REQUESTS: std::cell::RefCell<Vec<(i32, Instant)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `focus_page` gives browser `id` the keyboard.
pub(super) fn focus_requested(id: i32) {
    let now = Instant::now();
    FOCUS_REQUESTS.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|(_, t)| now.duration_since(*t) < FOCUS_ECHO);
        r.push((id, now));
    });
}

/// A "got focus" for browser `id` is the late echo of an earlier `focus_page` when the
/// shell gave `id` the keyboard within `FOCUS_ECHO` and has given it to another browser
/// since: two focus commands in quick succession (`tab-select 1.1`, then `1.3`), whose
/// first report arrives after the second.
fn stale_focus(requests: &[(i32, Instant)], id: i32, now: Instant) -> bool {
    let mut recent = requests
        .iter()
        .filter(|(_, t)| now.duration_since(*t) < FOCUS_ECHO)
        .map(|(b, _)| *b)
        .peekable();
    let mut asked = false;
    while let Some(b) = recent.next() {
        asked |= b == id;
        if recent.peek().is_none() {
            return asked && b != id;
        }
    }
    false
}

fn to_core(r: &Rect) -> model::Rect {
    model::Rect::new(r.x, r.y, r.width, r.height)
}

fn from_core(r: model::Rect) -> Rect {
    Rect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

/// Whether `tab` is a private tab. Its panes are all private or none is: a pane added to
/// a tab takes the tab's context, and panes do not move between private and other tabs.
pub(super) fn tab_private(tab: &Tab) -> bool {
    tab.focused_pane().private.is_some()
}

/// A private pane keeps its cookies apart from every other tab's, so it stays in a tab
/// that is private with it.
const MIXED: &str = "Panes can't move between a private tab and another tab";

/// Whether two tabs may exchange panes: both normal, or private in the same context.
fn same_privacy(a: &Tab, b: &Tab) -> bool {
    match (&a.focused_pane().private, &b.focused_pane().private) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

impl Shell {
    // --- private tabs ------------------------------------------------------------------------

    /// What a new private tab is private with: an in-memory request context of its own
    /// (cookies, storage and cache that no other tab sees and that go with its last
    /// pane) and a fingerprinting key of its own.
    pub(super) fn new_private(&mut self) -> Option<Rc<Private>> {
        let settings = RequestContextSettings {
            size: std::mem::size_of::<RequestContextSettings>(),
            persist_session_cookies: 0,
            accept_language_list: CefString::from(
                crate::site_settings::accept_languages(
                    &self
                        .core
                        .config
                        .get_string("content.headers.accept_language"),
                )
                .as_str(),
            ),
            ..Default::default()
        };
        let Some(context) = request_context_create_context(Some(&settings), None) else {
            self.error("failed to create a private browsing context".into());
            return None;
        };
        crate::scheme::register_on(&context);
        Some(Rc::new(Private {
            context,
            fp_key: ermine_core::fingerprint::key_from_hex(&super::urlmarks::new_token()),
        }))
    }

    /// The current tab's privacy, for what is opened from its page.
    pub(super) fn cur_private(&self) -> Option<Rc<Private>> {
        self.cur_pane().and_then(|p| p.private.clone())
    }

    /// Whether browser `id` (in the active window) belongs to a private tab.
    pub(super) fn pane_private(&self, id: i32) -> bool {
        self.pane_by_id(id).is_some_and(|p| p.private.is_some())
    }

    /// The privacy of browser `id`'s pane, in whichever window it is; the current tab's
    /// without an id.
    pub(super) fn private_of(&mut self, id: Option<i32>) -> Option<Rc<Private>> {
        match id {
            Some(id) => self.with_browser_window(Some(id), |s| {
                s.pane_by_id(id).and_then(|p| p.private.clone())
            }),
            None => self.cur_private(),
        }
    }

    /// The privacy of a popup CEF created: its opener's, or that of whichever pane of the
    /// active window shares its request context (a popup reported without its opener).
    pub(super) fn private_of_browser(&self, browser: &Browser, opener: i32) -> Option<Rc<Private>> {
        if let Some(p) = self.pane_by_id(opener) {
            return p.private.clone();
        }
        let ctx = browser.host()?.request_context()?;
        if ctx.is_global() != 0 {
            return None;
        }
        self.tabs
            .iter()
            .flat_map(|t| t.panes())
            .filter_map(|p| p.private.as_ref())
            .find(|p| ctx.is_same(Some(&mut p.context.clone())) != 0)
            .cloned()
    }

    // --- lookup ------------------------------------------------------------------------------

    /// `(tab, pane)` of browser `id` in the active window. CEF events carry the browser id;
    /// `with_browser_window` has already swapped the owning window in.
    pub(super) fn locate(&self, id: i32) -> Option<(usize, usize)> {
        self.tabs
            .iter()
            .enumerate()
            .find_map(|(t, tab)| tab.panes().iter().position(|p| p.id == id).map(|p| (t, p)))
    }

    /// `(tab, pane)` of the pane with pane id `pane_id` (`Pane::pane_id`, which RPC uses
    /// and which outlives a discard) in the active window.
    pub(super) fn locate_pane(&self, pane_id: u64) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find_map(|(t, tab)| {
            tab.panes()
                .iter()
                .position(|p| p.pane_id == pane_id)
                .map(|p| (t, p))
        })
    }

    pub(super) fn pane_by_id(&self, id: i32) -> Option<&Pane> {
        self.locate(id).map(|(t, p)| &self.tabs[t].panes()[p])
    }

    pub(super) fn pane_mut(&mut self, id: i32) -> Option<&mut Pane> {
        let (t, p) = self.locate(id)?;
        self.tabs[t].get_mut(p)
    }

    /// The focused pane of the current tab.
    pub(super) fn cur_pane(&self) -> Option<&Pane> {
        self.tabs.get(self.current).map(|t| t.focused_pane())
    }

    /// A tab around `pane` with the `panes.*` settings (only brand-new tabs take them; a
    /// pane broken out keeps its tab's layout).
    pub(super) fn new_tab(&self, pane: Pane) -> Tab {
        let (layout, ratio, masters) = self.new_tab_layout();
        Tab::new(pane, layout, ratio, masters)
    }

    /// The `panes.*` settings: what a new tab starts with and `pane-reset` goes back to.
    fn new_tab_layout(&self) -> (Layout, f32, usize) {
        let cfg = &self.core.config;
        let layout = Layout::parse(&cfg.get_string("panes.layout")).unwrap_or_default();
        let ratio = match cfg.get("panes.ratio") {
            Value::Float(f) => f as f32,
            Value::Int(i) => i as f32,
            _ => model::DEFAULT_RATIO,
        };
        let masters = cfg.get_int("panes.masters").max(1) as usize;
        (layout, ratio, masters)
    }

    /// The key that runs `command` in normal mode as the user would press it, or the
    /// command itself: layout messages name the way back.
    fn way_back(&self, command: &str) -> String {
        // The `<Space>` leader first (the same on every platform), then the shortest.
        self.core
            .modeman
            .config()
            .bindings_for("normal")
            .filter(|(_, c)| c.trim() == command)
            .map(|(k, _)| k.to_string())
            .min_by_key(|k| (!k.starts_with("<Space>"), k.chars().count(), k.clone()))
            .unwrap_or_else(|| format!(":{command}"))
    }

    /// After `pane-masters`: how many masters, what that looks like when no pane is left
    /// for the stack, and the keys that undo it.
    fn masters_message(&mut self) {
        let Some(tab) = self.tabs.get(self.current) else {
            return;
        };
        let (m, n) = (tab.effective_masters(), tab.len());
        let mut msg = format!("{m} master pane{}", if m == 1 { "" } else { "s" });
        if n > 1 && m >= n {
            msg.push_str(" (every pane, stacked in one column)");
        }
        if m > 1 {
            msg.push_str(&format!(". {} for fewer", self.way_back("pane-masters -")));
        }
        msg.push_str(&format!(
            ". {} resets the layout",
            self.way_back("pane-reset")
        ));
        self.info(msg);
    }

    /// After `pane-zoom` / `pane-layout` in a tab with several panes: which layout it is
    /// now and the key back.
    fn layout_message(&mut self) {
        let Some(tab) = self.tabs.get(self.current).filter(|t| t.len() > 1) else {
            return;
        };
        let msg = match tab.layout() {
            Layout::Monocle => format!(
                "Pane {} of {} alone (monocle). {} shows all panes",
                tab.focused() + 1,
                tab.len(),
                self.way_back("pane-zoom")
            ),
            Layout::Tile => "All panes (tile)".to_string(),
        };
        self.info(msg);
    }

    // --- layout ------------------------------------------------------------------------------

    /// Lay out the current tab's visible panes and hide every other pane of the window.
    pub(super) fn relayout(&mut self) {
        if self.window.is_none() {
            return;
        }
        let area = to_core(&self.content_rect());
        // `panes.borders = false`: edge to edge.
        let gap = if self.core.config.get_bool("panes.borders") {
            GAP
        } else {
            0
        };
        // A discarded pane coming into view gets its browser back first.
        if let Some(tab) = self.tabs.get(self.current).filter(|_| !self.restoring) {
            let shown: Vec<usize> = tab.rects(area, gap).into_iter().map(|(i, _)| i).collect();
            let cur = self.current;
            for pi in shown {
                self.wake_pane(cur, pi);
            }
        }
        // The panes shown first, then the others hidden: on X11 the shown ones are raised
        // over the rest, which is how Chromium learns that those are hidden.
        let mut hidden = Vec::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            let rects = if ti == self.current {
                tab.rects(area, gap)
            } else {
                Vec::new()
            };
            for (pi, pane) in tab.panes().iter().enumerate() {
                let Some(h) = pane.browser.as_ref().and_then(|b| b.host()) else {
                    continue;
                };
                match rects.iter().find(|(i, _)| *i == pi) {
                    Some((_, r)) => {
                        platform::set_child_bounds(h.window_handle(), &from_core(*r));
                        platform::set_child_visible(h.window_handle(), true);
                    }
                    None => hidden.push(h.window_handle()),
                }
            }
        }
        for handle in hidden {
            platform::set_child_visible(handle, false);
        }
    }

    /// Pane frames for the chrome (`ChromeState::panes`), logical pixels: the current tab's
    /// panes when more than one is shown and `panes.borders` is on.
    pub(super) fn pane_frames(&self) -> Vec<ui::PaneFrame> {
        let Some(tab) = self.tabs.get(self.current) else {
            return Vec::new();
        };
        if self.window.is_none()
            || tab.len() < 2
            || tab.layout() == Layout::Monocle
            || !self.core.config.get_bool("panes.borders")
        {
            return Vec::new();
        }
        tab.rects(to_core(&self.content_rect()), GAP)
            .into_iter()
            .map(|(i, r)| ui::PaneFrame {
                x: r.x as f32,
                y: r.y as f32,
                w: r.width as f32,
                h: r.height as f32,
                focused: i == tab.focused(),
            })
            .collect()
    }

    // --- focus -------------------------------------------------------------------------------

    /// CEF reports that browser `id` got the focus (`FocusHandler::on_got_focus`): a click
    /// into another pane or window makes that one the focused pane. The late echo of a
    /// focus the shell has moved on from (`stale_focus`) changes nothing; the keyboard,
    /// which the echo took back to that pane's view, returns to the focused pane, or the
    /// next key would land there and move the focus after all.
    pub(super) fn got_focus(&mut self, id: i32) {
        if FOCUS_REQUESTS.with(|r| stale_focus(&r.borrow(), id, Instant::now())) {
            tracing::debug!(
                id,
                "late focus report for a pane the focus has left; ignored"
            );
            if self.core.modeman.mode != KeyMode::Command {
                self.focus_page();
            }
            return;
        }
        // In monocle only the focused pane is in sight: a focus report for one of the
        // hidden ones (X without a window manager sends them as views are mapped and
        // unmapped under the pointer) must not make a pane nobody sees the focused one.
        if let Some((t, p)) = self.locate(id)
            && t == self.current
            && self.tabs[t].layout() == Layout::Monocle
            && self.tabs[t].focused() != p
        {
            tracing::debug!(id, "focus report for a pane hidden in monocle; ignored");
            if self.core.modeman.mode != KeyMode::Command {
                self.focus_page();
            }
            return;
        }
        self.activate_browser_window(id);
        self.pane_focus_browser(id, "got focus");
    }

    /// A key or click landed in browser `id`: make it the focused pane of the current tab.
    /// The page's own focus signals decide about insert mode, so the mode is left alone.
    pub(super) fn pane_focus_browser(&mut self, id: i32, why: &str) {
        let Some((t, p)) = self.locate(id) else {
            return;
        };
        if t != self.current || !self.tabs[t].focus(p) {
            return;
        }
        tracing::debug!(id, pane = p + 1, why, "pane focused");
        self.emit_pane_focused(t);
        self.sync_chrome();
        self.request_redraw();
    }

    /// Focus pane `idx` of the current tab from a command (keyboard focus follows).
    fn focus_pane(&mut self, idx: usize) {
        let from = self.current_id();
        let Some(tab) = self.tabs.get_mut(self.current) else {
            return;
        };
        if tab.focus(idx) {
            let cur = self.current;
            self.emit_pane_focused(cur);
            self.relayout();
            self.focus_moved(from);
        }
    }

    /// Make pane `p` of tab `t` the focused pane and `t` the current tab (`tab-select
    /// TAB.PANE`, the tab completion, `ermine://tabs`, RPC `pane.focus`).
    pub(super) fn select_pane(&mut self, t: usize, p: usize) {
        if t == self.current {
            return self.focus_pane(p);
        }
        let Some(tab) = self.tabs.get_mut(t) else {
            return;
        };
        if tab.focus(p) {
            self.emit_pane_focused(t);
        }
        self.switch_to(t);
    }

    /// The current tab's layout changed shape (zoom, promote, ratio, masters).
    pub(super) fn panes_changed(&mut self) {
        self.relayout();
        self.sync_chrome();
        self.request_redraw();
    }

    // --- opening and closing -----------------------------------------------------------------

    /// `pane-new`, `open --pane`: a pane for `url` in the current tab, placed by
    /// `panes.new_position`, and focused. Without a tab it opens one.
    pub(super) fn add_pane(&mut self, url: &str) -> bool {
        if self.tabs.is_empty() {
            let pos = self.tabs.len();
            return self.open_tab(url, false, pos);
        }
        let at = NewPosition::parse(&self.core.config.get_string("panes.new_position"))
            .unwrap_or_default();
        let cur = self.current;
        self.add_pane_to(cur, url, at).is_some()
    }

    /// A pane for `url` in tab `t` at `at`, focused in that tab. In the current tab the
    /// keyboard focus follows; another tab only remembers it as its focused pane. Returns
    /// the new pane's browser id.
    pub(super) fn add_pane_to(&mut self, t: usize, url: &str, at: NewPosition) -> Option<i32> {
        if t >= self.tabs.len() {
            return None;
        }
        // A pane of a private tab is private with it.
        let private = self.tabs[t].focused_pane().private.clone();
        let pane = self.create_pane(url, false, private)?;
        let id = pane.id;
        let from = self.current_id();
        self.tabs[t].add(pane, at);
        self.install_page_scripts(id);
        self.emit_pane_opened(id);
        self.retention_sync();
        self.emit_pane_focused(t);
        self.relayout();
        if t == self.current {
            self.focus_moved(from);
        } else {
            self.sync_chrome();
            self.request_redraw();
        }
        Some(id)
    }

    /// `pane-close`: close the focused pane; the last pane closes the tab.
    fn close_pane(&mut self, force: bool) {
        let cur = self.current;
        if let Some(p) = self.tabs.get(cur).map(|t| t.focused()) {
            self.close_pane_at(cur, p, force);
        }
    }

    /// Close pane `p` of tab `t`; the last pane closes the tab (refused for a pinned tab
    /// without `force`, as `tab-close` is). Returns whether something closed.
    pub(super) fn close_pane_at(&mut self, t: usize, p: usize, force: bool) -> bool {
        let Some(tab) = self.tabs.get(t) else {
            return false;
        };
        if p >= tab.len() {
            return false;
        }
        if tab.len() == 1 {
            return self.close_tab(t, force);
        }
        let had_focus = tab.focused() == p;
        let tab_id = tab.id();
        let (pane, _) = self.tabs[t].remove(p);
        if !self.quitting {
            let mut saved = SessionTab::single(&pane.url);
            saved.title = pane.title.clone();
            self.remember_closed(saved);
        }
        self.retire_pane(pane, tab_id);
        if had_focus {
            self.emit_pane_focused(t);
        }
        self.relayout();
        if t == self.current && had_focus {
            self.focus_moved(None);
        } else {
            self.sync_chrome();
            self.request_redraw();
        }
        true
    }

    // --- moving panes between tabs -------------------------------------------------------------

    /// `pane-break`: the focused pane becomes a new tab right after the current one, and
    /// that tab becomes current. The pane keeps the keyboard focus and its mode. Returns
    /// the new tab's index.
    pub(super) fn break_pane(&mut self) -> Result<usize, String> {
        let cur = self.current;
        let new = model::break_out(&mut self.tabs, cur, cur + 1).map_err(|e| e.to_string())?;
        self.emit_tab_opened(new);
        self.show_moved_pane(new);
        Ok(new)
    }

    /// `pane-move INDEX` (0-based here): the focused pane joins the bottom of tab `to`'s
    /// stack, focused, and that tab becomes current. A source left empty closes. Returns
    /// the receiving tab's index.
    pub(super) fn move_pane(&mut self, to: usize) -> Result<usize, String> {
        let cur = self.current;
        if let (Some(a), Some(b)) = (self.tabs.get(cur), self.tabs.get(to))
            && !same_privacy(a, b)
        {
            return Err(MIXED.into());
        }
        let src_id = self.tabs.get(cur).map(|t| t.id());
        let out = model::move_pane(&mut self.tabs, cur, to).map_err(|e| e.to_string())?;
        if let (Some(_), Some(id)) = (out.removed, src_id) {
            self.emit_tab_closed(id);
        }
        self.show_moved_pane(out.to_tab);
        Ok(out.to_tab)
    }

    /// `tab-merge INDEX` (0-based here): every pane of tab `from` joins the current tab.
    fn merge_tab(&mut self, from: usize) {
        let cur = self.current;
        if let (Some(a), Some(b)) = (self.tabs.get(cur), self.tabs.get(from))
            && !same_privacy(a, b)
        {
            return self.error(MIXED.into());
        }
        let from_id = self.tabs.get(from).map(|t| t.id());
        match model::merge(&mut self.tabs, cur, from) {
            Ok(out) => {
                if let Some(id) = from_id {
                    self.emit_tab_closed(id);
                }
                self.current = out.to_tab;
                self.relayout();
                self.focus_page();
                self.sync_chrome();
                self.request_redraw();
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// After a pane moved into tab `idx`: show that tab with the moved pane focused. The
    /// browser behind the keyboard focus did not change, so the input mode stays.
    fn show_moved_pane(&mut self, idx: usize) {
        if let Some(t) = self.tabs.get(self.current)
            && self.current != idx
        {
            self.last_tab = Some(t.focused_pane().pane_id);
            self.push_focus_stack();
        }
        self.current = idx;
        self.relayout();
        self.focus_page();
        self.sync_chrome();
        self.request_redraw();
        self.emit_pane_focused(idx);
        let tab = self.rpc_tab(idx);
        self.rpc_emit("tab.focused", tab);
    }

    /// `pane-move` / `tab-merge` without an index: ask which tab. The answer is applied to
    /// the pane and tabs that were current when asking, found again by browser id.
    fn ask_tab(&mut self, merge: bool) {
        let Some(moving) = self.current_id() else {
            return;
        };
        // Every tab in order, so an item's number is its tab index (and typing it picks
        // it at once); the current tab is listed for that but cannot be chosen.
        let mut items = Vec::new();
        let mut targets: Vec<Option<i32>> = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            let p = t.focused_pane();
            let title = t
                .name()
                .unwrap_or(if p.title.is_empty() { &p.url } else { &p.title });
            let count = if t.len() > 1 {
                format!(" ·{}", t.len())
            } else {
                String::new()
            };
            let here = if i == self.current { " (this tab)" } else { "" };
            items.push(format!("{title}{count}{here}"));
            targets.push(Some(p.id));
        }
        if !merge {
            items.push("new tab".into());
            targets.push(None);
        } else if self.tabs.len() < 2 {
            return self.error("tab-merge: there is no other tab".into());
        }
        let selected = if self.current == 0 { 1 } else { 0 };
        let title = if merge {
            "Merge which tab into this one?"
        } else {
            "Move the pane to which tab?"
        };
        self.ask(Prompt {
            title: title.into(),
            kind: PromptKind::Choice {
                items,
                selected: selected.min(targets.len() - 1),
                on_answer: Box::new(move |s: &mut Shell, answer: Option<usize>| {
                    let Some(target) = answer.and_then(|i| targets.get(i).copied()) else {
                        return;
                    };
                    // The tab and pane that were current when the prompt opened.
                    let Some((src, pane)) = s.locate(moving) else {
                        return;
                    };
                    if src != s.current {
                        s.switch_to(src);
                    }
                    s.tabs[src].focus(pane);
                    let moved = match target.map(|id| s.locate(id).map(|(t, _)| t)) {
                        None if !merge => s.break_pane().map(drop),
                        Some(Some(t)) if merge => {
                            s.merge_tab(t);
                            Ok(())
                        }
                        Some(Some(t)) => s.move_pane(t).map(drop),
                        _ => Err("That tab was closed".into()),
                    };
                    if let Err(e) = moved {
                        s.error(e);
                    }
                }),
            },
        });
    }

    /// A 1-based tab index from the count or the argument.
    pub(super) fn tab_index_arg(
        &mut self,
        what: &str,
        arg: Option<&str>,
        count: Option<usize>,
    ) -> Option<usize> {
        let raw = match (count, arg) {
            (Some(c), _) => c as i64,
            (None, Some(a)) => match a.parse::<i64>() {
                Ok(v) => v,
                Err(_) => {
                    self.error(format!("{what}: invalid tab index {a}"));
                    return None;
                }
            },
            (None, None) => return None,
        };
        let len = self.tabs.len() as i64;
        let i = if raw < 0 { len + raw + 1 } else { raw };
        if (1..=len).contains(&i) {
            Some((i - 1) as usize)
        } else {
            self.error(format!("There's no tab with index {raw}!"));
            None
        }
    }

    // --- names -------------------------------------------------------------------------------

    /// `pane-rename` / `tab-rename`: set or clear (empty) a name, or ask for one.
    fn rename(&mut self, tab: bool, name: Option<&str>) {
        let Some(id) = self.current_id() else {
            return;
        };
        let apply = move |s: &mut Shell, name: String| {
            let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
            let Some((t, p)) = s.locate(id) else {
                return;
            };
            if tab {
                s.tabs[t].set_name(name);
            } else if let Some(pane) = s.tabs[t].get_mut(p) {
                pane.name = name;
            }
            s.sync_chrome();
            s.request_redraw();
        };
        if let Some(name) = name {
            return apply(self, name.to_string());
        }
        let current = self.tabs.get(self.current).and_then(|t| {
            if tab {
                t.name().map(str::to_string)
            } else {
                t.focused_pane().name.clone()
            }
        });
        self.ask(Prompt {
            title: if tab { "Tab name:" } else { "Pane name:" }.into(),
            kind: PromptKind::Text {
                default: current.unwrap_or_default(),
                suggest: None,
                on_answer: Box::new(move |s: &mut Shell, answer: Option<String>| {
                    if let Some(name) = answer {
                        apply(s, name);
                    }
                }),
            },
        });
    }

    // --- commands ----------------------------------------------------------------------------

    pub(super) fn cmd_pane(&mut self, inv: &Invocation) {
        let args = &inv.args;
        let count = inv.count;
        let step = count.unwrap_or(1).max(1);
        if self.tabs.is_empty() && inv.name != "pane-new" {
            return self.error(format!("{}: no tab", inv.name));
        }
        let cur = self.current;
        match inv.name.as_str() {
            "pane-new" => {
                let url = match args.pos(0) {
                    Some(u) => self.fuzzy_url(u),
                    None => self.default_page(),
                };
                self.add_pane(&url);
            }
            "pane-close" => self.close_pane(args.flag("force")),
            "pane-focus" => {
                let dir = Dir::parse(args.pos(0).unwrap_or("next")).unwrap_or(Dir::Next);
                // Walk `count` steps on the model, then focus the result for real.
                let tab = &mut self.tabs[cur];
                let start = tab.focused();
                for _ in 0..step {
                    tab.focus_dir(dir);
                }
                let probe = tab.focused();
                tab.focus(start);
                self.focus_pane(probe);
            }
            "pane-zoom" => {
                self.tabs[cur].toggle_zoom();
                self.panes_changed();
                self.layout_message();
            }
            "pane-fullscreen" => self.pane_fullscreen_toggle(),
            "pane-reset" => {
                let fresh = self.new_tab_layout();
                self.tabs[cur].reset(fresh.0, fresh.1, fresh.2);
                self.panes_changed();
                let (layout, ratio, masters) = fresh;
                self.info(format!(
                    "Layout reset: {}, {masters} master pane{}, master share {ratio:.2}",
                    layout.name(),
                    if masters == 1 { "" } else { "s" },
                ));
            }
            "pane-layout" => {
                let tab = &mut self.tabs[cur];
                match args.pos(0).unwrap_or("toggle") {
                    "toggle" => tab.toggle_zoom(),
                    name => match Layout::parse(name) {
                        Some(l) => tab.set_layout(l),
                        None => return self.error(format!("pane-layout: invalid layout {name}")),
                    },
                }
                self.panes_changed();
                self.layout_message();
            }
            "pane-promote" => {
                if self.tabs[cur].promote() {
                    self.panes_changed();
                }
            }
            "pane-ratio" => {
                let tab = &mut self.tabs[cur];
                match args.pos(0) {
                    Some("+") => tab.ratio_step(0.05 * step as f32),
                    Some("-") => tab.ratio_step(-0.05 * step as f32),
                    Some(s) => match s.parse::<f32>() {
                        Ok(v) => tab.set_ratio(v),
                        Err(_) => return self.error(format!("pane-ratio: invalid value {s}")),
                    },
                    None => {}
                }
                let ratio = self.tabs[cur].ratio();
                self.panes_changed();
                self.info(format!("Master share {ratio:.2}"));
            }
            "pane-masters" => {
                let tab = &mut self.tabs[cur];
                match args.pos(0) {
                    Some("+") => {
                        if !tab.masters_step(step as i32) {
                            // Every pane a master would stack them all in one column.
                            let (m, n) = (tab.effective_masters(), tab.len());
                            return self.info(format!(
                                "Still {m} master pane{}: one more needs {} panes, this tab has {n}",
                                if m == 1 { "" } else { "s" },
                                m + 2,
                            ));
                        }
                    }
                    Some("-") => {
                        tab.masters_step(-(step as i32));
                    }
                    Some(s) => match s.parse::<usize>() {
                        Ok(v) => tab.set_masters(v),
                        Err(_) => return self.error(format!("pane-masters: invalid value {s}")),
                    },
                    None => {
                        if let Some(c) = count {
                            tab.set_masters(c);
                        }
                    }
                }
                self.panes_changed();
                self.masters_message();
            }
            "pane-break" => {
                if let Err(e) = self.break_pane() {
                    self.error(e);
                }
            }
            "pane-move" => match (count, args.pos(0)) {
                (None, Some("new")) => {
                    if let Err(e) = self.break_pane() {
                        self.error(e);
                    }
                }
                (None, None) => self.ask_tab(false),
                (c, a) => {
                    let a = a.map(str::to_string);
                    if let Some(to) = self.tab_index_arg("pane-move", a.as_deref(), c)
                        && let Err(e) = self.move_pane(to)
                    {
                        self.error(e);
                    }
                }
            },
            "tab-merge" => match (count, args.pos(0)) {
                (None, None) => self.ask_tab(true),
                (c, a) => {
                    let a = a.map(str::to_string);
                    if let Some(from) = self.tab_index_arg("tab-merge", a.as_deref(), c) {
                        self.merge_tab(from);
                    }
                }
            },
            "pane-rename" | "tab-rename" => {
                let name = args.pos(0).map(str::to_string);
                self.rename(inv.name == "tab-rename", name.as_deref());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tab-select 1.1` focuses browser 1, `tab-select 1.3` browser 3 right after: CEF's
    /// late report that 1 got the focus is an echo, not a click. Once the echo window has
    /// passed, or for a browser the shell did not focus, it is a click again.
    #[test]
    fn late_focus_echoes() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let reqs = [(1, t0), (3, ms(20))];
        assert!(stale_focus(&reqs, 1, ms(32)));
        assert!(
            !stale_focus(&reqs, 3, ms(32)),
            "the pane the shell focused last"
        );
        assert!(!stale_focus(&reqs, 2, ms(32)), "a click into a third pane");
        assert!(!stale_focus(&reqs, 1, ms(600)), "a click long after");
        assert!(!stale_focus(
            &[(1, t0), (3, ms(20)), (1, ms(30))],
            1,
            ms(40)
        ));
        assert!(!stale_focus(&[], 1, t0));
    }
}
