//! Chrome that comes and goes: the keyhint sheet and the tab bar's `tabs.show` /
//! `tabs.position`. Both change how much room the web view gets, so both relayout when
//! they appear or disappear (`content_rect` reads `ChromeState`).

use super::*;
use ermine_core::keyhint;

/// How long a new message keeps the statusbar up under `pane-fullscreen`.
const FS_MESSAGE: Duration = Duration::from_secs(3);

impl Shell {
    // --- keyhint ----------------------------------------------------------------------------

    /// `ModeEvent::KeyHint`: open or update the sheet for `prefix` (the current mode's
    /// pending sequence), or close it. The mode manager's clock already waited
    /// `keyhint.delay`; here the rows are built and the web view makes room.
    pub(super) fn keyhint_show(&mut self, prefix: Option<KeySequence>) {
        let view = prefix.and_then(|p| self.keyhint_view(&p));
        let before = self.state.keyhint.as_ref().map_or(0.0, |v| v.height);
        if let Some(v) = &view {
            tracing::debug!(prefix = %v.title, rows = v.rows.len(), "keyhint shown");
        } else if self.state.keyhint.is_some() {
            tracing::debug!("keyhint hidden");
        }
        self.state.keyhint = view;
        if before != self.state.keyhint.as_ref().map_or(0.0, |v| v.height) {
            self.relayout();
            self.state.panes = self.pane_frames();
        }
        self.request_redraw();
    }

    fn keyhint_view(&self, prefix: &KeySequence) -> Option<ui::KeyHintView> {
        let mode = self.core.modeman.mode;
        let parser = self.core.modeman.parser(mode);
        let count = parser.count().to_string();
        let blacklist = self.core.config.get_str_list("keyhint.blacklist");
        let registry = &self.core.registry;
        let rows = keyhint::hints(
            prefix,
            !count.is_empty(),
            self.core
                .modeman
                .config()
                .bindings_for(parser.config_mode()),
            &blacklist,
            |cmd| {
                let name = cmd.split_whitespace().next().unwrap_or("");
                registry.get(name).is_some_and(|s| s.takes_count)
            },
        );
        if rows.is_empty() {
            return None;
        }
        let window = self.window.as_ref()?;
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        let columns = ((size.width / ui::KEYHINT_COL_W).floor() as usize).clamp(1, rows.len());
        let lines = rows.len().div_ceil(columns);
        // At most 40% of the window; the rows that do not fit are left out.
        let max_lines = ((size.height * 0.4 / ui::COMPLETION_ROW_H).floor() as usize)
            .saturating_sub(1)
            .max(1);
        let height = (lines.min(max_lines) + 1) as f32 * ui::COMPLETION_ROW_H + 4.0;
        Some(ui::KeyHintView {
            title: format!("{count}{prefix}"),
            rows: rows.into_iter().map(|h| (h.key, h.desc)).collect(),
            columns,
            height,
        })
    }

    // --- pane-fullscreen -------------------------------------------------------------------

    /// `pane-fullscreen`: the focused pane alone (monocle), the window fullscreen, no tab
    /// bar and no statusbar; again, everything back as it was. It belongs to the tab it
    /// was turned on in (`pane_fullscreen_check`).
    pub(super) fn pane_fullscreen_toggle(&mut self) {
        if self.state.pane_fs.is_some() {
            return self.pane_fullscreen_leave();
        }
        let Some(tab) = self.tabs.get_mut(self.current) else {
            return;
        };
        let fs = ui::PaneFs {
            tab: tab.id(),
            layout: tab.layout(),
            window_fullscreen: self
                .window
                .as_ref()
                .is_some_and(|w| w.fullscreen().is_some()),
        };
        tab.set_layout(Layout::Monocle);
        if let Some(w) = self.window.as_ref().filter(|_| !fs.window_fullscreen) {
            w.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        tracing::debug!(tab = fs.tab, "pane-fullscreen on");
        self.state.pane_fs = Some(fs);
        // A message from before is old news: only new ones bring the statusbar back.
        self.state.fs_message = self.state.message.clone();
        self.state.fs_message_until = None;
        self.pane_fullscreen_statusbar();
        self.update_tabbar();
        self.panes_changed();
    }

    /// End `pane-fullscreen`: the tab's layout (unless it was changed meanwhile), the
    /// window's fullscreen state and the bars come back.
    pub(super) fn pane_fullscreen_leave(&mut self) {
        let Some(fs) = self.state.pane_fs.take() else {
            return;
        };
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id() == fs.tab)
            && tab.layout() == Layout::Monocle
        {
            tab.set_layout(fs.layout);
        }
        if let Some(w) = self.window.as_ref().filter(|_| !fs.window_fullscreen) {
            w.set_fullscreen(None);
        }
        tracing::debug!(tab = fs.tab, "pane-fullscreen off");
        self.state.statusbar_shown = true;
        self.update_tabbar();
        self.panes_changed();
    }

    /// It ends by itself when its tab is no longer the current one (a tab switch, a new
    /// tab, the tab closed) or no longer monocle (`pane-zoom`, `pane-layout`).
    pub(super) fn pane_fullscreen_check(&mut self) {
        let Some(fs) = self.state.pane_fs else {
            return;
        };
        let holds = self
            .tabs
            .get(self.current)
            .is_some_and(|t| t.id() == fs.tab && t.layout() == Layout::Monocle);
        if !holds {
            self.pane_fullscreen_leave();
        }
    }

    /// Under `pane-fullscreen` the statusbar shows only while it has something to say: the
    /// command line, a prompt, a new message for 3 s (a message otherwise
    /// stays until cleared, which would keep the bar up for good). Runs before every frame.
    pub(super) fn pane_fullscreen_statusbar(&mut self) {
        let now = Instant::now();
        let mut message = false;
        if self.state.pane_fs.is_some() {
            if self.state.message != self.state.fs_message {
                self.state.fs_message = self.state.message.clone();
                self.state.fs_message_until =
                    self.state.message.is_some().then(|| now + FS_MESSAGE);
            }
            if let Some(until) = self.state.fs_message_until.filter(|t| *t > now) {
                message = true;
                // Come back when it runs out (`redraw_tick`).
                let at = self.state.redraw_at.map_or(until, |t| t.min(until));
                self.state.redraw_at = Some(at);
            }
        }
        let shown = self.state.pane_fs.is_none()
            || matches!(
                self.core.modeman.mode,
                KeyMode::Command | KeyMode::Prompt | KeyMode::Yesno
            )
            || message
            || self.state.prompt.is_some();
        if shown != self.state.statusbar_shown {
            self.state.statusbar_shown = shown;
            self.relayout();
        }
    }

    // --- tab bar ----------------------------------------------------------------------------

    /// `tabs.show` for the active window, now.
    fn tabbar_visible(&self) -> bool {
        if self.state.pane_fs.is_some() {
            return false;
        }
        match self.core.config.get_string("tabs.show").as_str() {
            "never" => false,
            "multiple" => self.tabs.len() > 1,
            "switching" => self.state.tabbar_until.is_some_and(|t| t > Instant::now()),
            _ => true,
        }
    }

    /// Mirror `tabs.show` / `tabs.position` into the chrome state. Returns whether the tab
    /// bar appeared, disappeared or moved, i.e. whether the web view needs a relayout.
    pub(super) fn update_tabbar(&mut self) -> bool {
        let shown = self.tabbar_visible();
        // `left`/`right` are refused when set (`config::UNSUPPORTED_VALUES`).
        let bottom = self.core.config.get_string("tabs.position") == "bottom";
        let changed = (shown, bottom) != (self.state.tabbar_shown, self.state.tabbar_bottom);
        self.state.tabbar_shown = shown;
        self.state.tabbar_bottom = bottom;
        changed
    }

    /// A tab switch: under `tabs.show = switching` the bar shows for
    /// `tabs.show_switching_delay` ms.
    pub(super) fn tabbar_switched(&mut self) {
        if self.core.config.get_string("tabs.show") == "switching" {
            let ms = self.core.config.get_int("tabs.show_switching_delay").max(0) as u64;
            self.state.tabbar_until = Some(Instant::now() + Duration::from_millis(ms));
        }
    }

    /// The earliest `tabs.show = switching` deadline of any window.
    pub(super) fn tabbar_deadline(&self) -> Option<Instant> {
        std::iter::once(self.state.tabbar_until)
            .chain(self.others.iter().map(|o| o.state.tabbar_until))
            .flatten()
            .min()
    }

    /// Hide the tab bar of every window whose switching delay ran out.
    pub(super) fn tabbar_tick(&mut self, now: Instant) {
        let due = |st: &ui::ChromeState| st.tabbar_until.is_some_and(|t| t <= now);
        let ids: Vec<WindowId> = std::iter::once((&self.window, &self.state))
            .chain(self.others.iter().map(|o| (&o.window, &o.state)))
            .filter(|(_, st)| due(st))
            .filter_map(|(w, _)| w.as_ref().map(|w| w.id()))
            .collect();
        for id in ids {
            self.with_window(id, |s| {
                s.state.tabbar_until = None;
                s.sync_chrome();
                s.request_redraw();
            });
        }
    }

    /// The earliest put-off redraw of any window (`Gfx::not_before`).
    pub(super) fn redraw_deadline(&self) -> Option<Instant> {
        std::iter::once(self.state.redraw_at)
            .chain(self.others.iter().map(|o| o.state.redraw_at))
            .flatten()
            .min()
    }

    /// Ask again for the redraws that were put off until now.
    pub(super) fn redraw_tick(&mut self, now: Instant) {
        let slots = std::iter::once((&self.window, &mut self.state))
            .chain(self.others.iter_mut().map(|o| (&o.window, &mut o.state)));
        for (window, state) in slots {
            if state.redraw_at.is_some_and(|t| t <= now) {
                state.redraw_at = None;
                if let Some(w) = window {
                    w.request_redraw();
                }
            }
        }
    }

    // --- every window -----------------------------------------------------------------------

    /// Run `f` once per window, each swapped in as the active one (`with_window`), the
    /// active window last. Windows are named by id, so `f` may not keep indexes across.
    /// Whether windows have a title bar and frame: `window.hide_decoration` (applied to
    /// open windows since 3.13, `sync_decorations`) and `window-top-toggle`.
    pub(super) fn decorated(&self) -> bool {
        !self.core.config.get_bool("window.hide_decoration") && self.top_hidden.is_none()
    }

    /// The active window's title bar as `decorated` says. The window stays a normal,
    /// resizable one (winit keeps `Resizable` in the borderless style mask on macOS and
    /// sets only the Motif decoration hint on X11), so a tiling window manager keeps
    /// tiling it; it does not go fullscreen.
    pub(super) fn sync_decorations(&mut self) {
        let want = self.decorated();
        if let Some(w) = &self.window
            && w.is_decorated() != want
        {
            w.set_decorations(want);
        }
    }

    /// `window-top-toggle` (`xx`): the title bar and the tab bar of every window go
    /// together, for this run (`tabs.show` as a `:set -t` override); toggled back, both
    /// come back and `tabs.show` is what it was, temporary override or not.
    pub(super) fn window_top_toggle(&mut self) {
        match self.top_hidden.take() {
            None => {
                let before = self.core.config.temp_value("tabs.show").cloned();
                if let Err(e) =
                    self.core
                        .config
                        .set("tabs.show", Value::Str("never".into()), None, Scope::Temp)
                {
                    return self.error(e.to_string());
                }
                self.top_hidden = Some(before);
            }
            Some(before) => {
                self.core.config.unset("tabs.show", None, Scope::Temp);
                if let Some(v) = before
                    && let Err(e) = self.core.config.set("tabs.show", v, None, Scope::Temp)
                {
                    self.error(e.to_string());
                }
            }
        }
        self.after_config_change(true);
    }

    pub(super) fn for_each_window(&mut self, mut f: impl FnMut(&mut Shell)) {
        let ids: Vec<WindowId> = self
            .others
            .iter()
            .filter_map(|o| o.window.as_ref().map(|w| w.id()))
            .collect();
        for id in ids {
            self.with_window(id, &mut f);
        }
        f(self);
    }
}
