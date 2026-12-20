//! Chrome that comes and goes: the keyhint sheet and the tab bar's `tabs.show` /
//! `tabs.position`. Both change how much room the web view gets, so both relayout when
//! they appear or disappear (`content_rect` reads `ChromeState`). Also the window's title
//! bar (`window.hide_decoration`, `window-top-toggle`), whose room comes through the
//! window's inner size.

use super::*;
use ermine_core::help::{Escape, HelpNav, KeyHelp};
use ermine_core::keyhint::{self, HelpKey, Level};

/// How long a new message keeps the statusbar up under `pane-fullscreen`.
const FS_MESSAGE: Duration = Duration::from_secs(3);

/// `:keys` as the drill-down (`HelpNav`): the help it opened with, the topic shown and
/// the filter typed. Lives while the command line holds `keys ...`.
pub(super) struct KeysView {
    pub(super) help: KeyHelp,
    pub(super) nav: HelpNav,
}

/// Whether `ev` is the key `info` (as the key parser would read it).
fn is_key(ev: &CoreKeyEvent, info: ermine_core::keys::KeyInfo) -> bool {
    KeySequence::new()
        .append_event(ev, Platform::Other)
        .is_ok_and(|s| s.keys() == [info])
}

impl Shell {
    // --- keyhint ----------------------------------------------------------------------------

    /// `ModeEvent::KeyHint`: open or update the hint for `prefix` (the current mode's
    /// pending sequence), or close it. The mode manager's clock already waited
    /// `keyhint.delay`; here the level is built (on its first page) and the web view
    /// makes room for the one row.
    pub(super) fn keyhint_show(&mut self, prefix: Option<KeySequence>) {
        self.keyhint_level = prefix.and_then(|p| self.keyhint_level_for(&p));
        self.keyhint_page = 0;
        self.keyhint_draw();
    }

    /// The hint's row for the level and page now, into the chrome.
    fn keyhint_draw(&mut self) {
        let view = self
            .keyhint_level
            .as_ref()
            .and_then(|l| self.keyhint_view(l));
        let before = self.state.keyhint.as_ref().map_or(0.0, |v| v.height);
        if let (Some(v), Some(l)) = (&view, &self.keyhint_level) {
            tracing::debug!(prefix = %l.keys, entries = l.entries.len(), pages = v.pages, page = self.keyhint_page, "keyhint shown");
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

    fn keyhint_level_for(&self, prefix: &KeySequence) -> Option<Level> {
        let mode = self.core.modeman.mode;
        let parser = self.core.modeman.parser(mode);
        let count = parser.count().to_string();
        let blacklist = self.core.config.get_str_list("keyhint.blacklist");
        let registry = &self.core.registry;
        let bindings: Vec<(KeySequence, String)> = self
            .core
            .modeman
            .config()
            .bindings_for(parser.config_mode())
            .map(|(k, c)| (k.clone(), c.to_string()))
            .collect();
        keyhint::level(
            parser.config_mode(),
            prefix,
            &count,
            &bindings,
            &blacklist,
            |cmd| {
                let name = cmd.split_whitespace().next().unwrap_or("");
                registry.get(name).is_some_and(|s| s.takes_count)
            },
            registry,
            cfg!(target_os = "macos"),
        )
    }

    fn keyhint_view(&self, level: &Level) -> Option<ui::KeyHintView> {
        let window = self.window.as_ref()?;
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        let cells = ui::text_cells(size.width);
        let row = keyhint::row(level, cells, self.keyhint_page);
        Some(ui::KeyHintView {
            segs: row.segs,
            pages: row.pages,
            height: ui::COMPLETION_ROW_H + 4.0,
        })
    }

    /// A key while the hint is shown: its paging key turns the page, and a free help key
    /// (`?` where nothing is bound after the prefix) opens `:keys` on the prefix's topic.
    /// Both keep the key from the parser. Runs before the mode manager on both key paths.
    pub(super) fn keyhint_key(&mut self, ev: &CoreKeyEvent) -> bool {
        let Some(level) = &self.keyhint_level else {
            return false;
        };
        if self.state.keyhint.is_none() {
            return false;
        }
        if let Some((more, _)) = &level.more
            && is_key(ev, *more)
        {
            let pages = self.state.keyhint.as_ref().map_or(1, |v| v.pages);
            if pages > 1 {
                self.keyhint_page = (self.keyhint_page + 1) % pages;
                self.keyhint_draw();
            }
            return true;
        }
        if let HelpKey::Free(k, _) = &level.help
            && is_key(ev, *k)
        {
            let mode = self
                .core
                .modeman
                .parser(self.core.modeman.mode)
                .config_mode()
                .to_string();
            let prefix = self
                .core
                .modeman
                .parser(self.core.modeman.mode)
                .sequence()
                .clone();
            let commands: Vec<String> = self
                .core
                .modeman
                .config()
                .bindings_for(&mode)
                .filter(|(s, _)| {
                    prefix.matches(s) == ermine_core::keys::SequenceMatch::PartialMatch
                })
                .map(|(_, c)| c.to_string())
                .collect();
            let topic =
                ermine_core::keytopics::dominant_topic(&mode, commands.iter().map(String::as_str));
            self.core.modeman.clear_keychain();
            self.process_mode_events();
            self.keys_open(topic);
            return true;
        }
        false
    }

    // --- :keys, the drill-down --------------------------------------------------------------

    /// `:keys` without a key: the list opens on the topic of the mode it was asked from
    /// (`Here: caret`), on `topic` when given (the prefix the hint was open for), else on
    /// the first topic (Type).
    pub(super) fn keys_open(&mut self, topic: Option<&str>) {
        let mode = self
            .core
            .modeman
            .parser(self.core.modeman.mode)
            .config_mode()
            .to_string();
        let help = KeyHelp::build(
            &self.all_bindings(),
            &self.core.registry,
            cfg!(target_os = "macos"),
        );
        let mut nav = HelpNav::new(help.here(&mode));
        if let Some(t) = topic {
            nav.select_topic(&help.help, t);
        }
        tracing::debug!(mode, here = ?nav.here, ?topic, "keys opened");
        self.keys_view = Some(KeysView { help, nav });
        self.run_command_line("cmd-set-text -s :keys", None);
        self.completion_requested = true;
        self.update_completion();
    }

    /// The command line changed (typed, or set by the shell): the view follows it. A line
    /// that is no longer `keys ...` ends it; the words after `keys` are its filter.
    pub(super) fn keys_sync(&mut self, text: &str) -> bool {
        let Some(view) = &mut self.keys_view else {
            return false;
        };
        let query = match text.strip_prefix("keys") {
            Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
                rest.trim_start()
            }
            _ => {
                self.keys_view = None;
                return false;
            }
        };
        if view.nav.filter != query {
            view.nav.filter = query.to_string();
            view.nav.row = 0;
        }
        true
    }

    /// The view's categories (the topic's keys, or the filter's hits) into the menu.
    pub(super) fn keys_categories(&self) -> Option<Vec<ermine_core::completion::Category>> {
        self.keys_view
            .as_ref()
            .map(|v| v.help.nav_categories(&v.nav))
    }

    /// The strip above the menu: topics with counts, the selected one marked.
    pub(super) fn keys_strip(&self) -> Vec<(String, ermine_core::help::StripStyle)> {
        let Some(v) = &self.keys_view else {
            return Vec::new();
        };
        let width = self.window.as_ref().map_or(800.0, |w| {
            w.inner_size().to_logical::<f32>(w.scale_factor()).width
        });
        let vis = v.nav.visible(&v.help.help);
        ermine_core::help::topic_strip(&vis.topics, vis.topic, ui::text_cells(width))
    }

    /// Keys of the `:keys` view, ahead of the command-mode bindings: Tab / Right the next
    /// topic, Shift+Tab / Left the previous one (both wrap, and clear the filter), Esc
    /// clears the filter before it leaves. Up/Down and Return stay the menu's.
    pub(super) fn keys_key(&mut self, ev: &CoreKeyEvent) -> bool {
        if self.keys_view.is_none() || self.core.modeman.mode != KeyMode::Command {
            return false;
        }
        let mods = Modifiers(ev.modifiers.0 & !Modifiers::KEYPAD.0);
        let next =
            (ev.key == Key::TAB && mods.is_empty()) || (ev.key == Key::RIGHT && mods.is_empty());
        let prev = ((ev.key == Key::TAB || ev.key == Key::BACKTAB) && mods == Modifiers::SHIFT)
            || (ev.key == Key::LEFT && mods.is_empty());
        let escape = ev.key == Key::ESCAPE && mods.is_empty();
        let Some(view) = &mut self.keys_view else {
            return false;
        };
        if next || prev {
            if next {
                view.nav.next_topic(&view.help.help);
            } else {
                view.nav.prev_topic(&view.help.help);
            }
        } else if escape {
            if view.nav.clear_or_close() == Escape::Closed {
                return false; // mode-leave runs
            }
        } else {
            return false;
        }
        // The filter is gone either way: the line is `keys ` again.
        self.state.cmdline = ":keys ".to_string();
        self.state.focus_cmdline = true;
        self.update_completion();
        true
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
    /// stays until cleared, which would keep the bar up for good), downloads running with
    /// the downloads bar hidden (their count). Runs before every frame.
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
            || self.state.prompt.is_some()
            || self.state.downloads_indicator.is_some();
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

    /// Whether windows have a title bar: `window.hide_decoration` (applied to open
    /// windows since 3.13, `sync_decorations`) and `window-top-toggle`.
    pub(super) fn decorated(&self) -> bool {
        !self.core.config.get_bool("window.hide_decoration") && self.top_hidden.is_none()
    }

    /// The active window's title bar as `decorated` says. The window stays a normal,
    /// resizable one, so a tiling window manager keeps tiling it; it does not go
    /// fullscreen. macOS: `platform::set_titlebar`, which compares with the window's own
    /// state (and runs on every `Resized` too, so a bar AppKit put back on leaving
    /// fullscreen goes again). X11: winit's decorations (the Motif hint).
    pub(super) fn sync_decorations(&mut self) {
        let want = self.decorated();
        let Some(w) = &self.window else {
            return;
        };
        #[cfg(target_os = "macos")]
        platform::set_titlebar(w, want);
        #[cfg(not(target_os = "macos"))]
        if w.is_decorated() != want {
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

    /// Run `f` once per window, each swapped in as the active one (`with_window`), the
    /// active window last. Windows are named by id, so `f` may not keep indexes across.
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

/// What a macOS window's title bar is made of, read from the window
/// (`platform::set_titlebar`): Ermine hides it by putting the content under it, making it
/// transparent with no title, and hiding its buttons and its view. Kept outside the macOS
/// module so the decision is tested on every platform.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleBar {
    /// In native fullscreen (`NSWindowStyleMask::FullScreen`): AppKit owns the bar.
    pub fullscreen: bool,
    pub full_size: bool,
    pub transparent: bool,
    pub title_hidden: bool,
    pub buttons_hidden: bool,
    /// `None`: the bar's view was not found, and only the rest counts.
    pub bar_hidden: Option<bool>,
}

#[cfg(any(target_os = "macos", test))]
impl TitleBar {
    /// Whether the window has to change for its title bar to be `shown`: any part that
    /// disagrees, since something else (AppKit leaving fullscreen, a style mask written
    /// by winit) may have put one part back. Never in native fullscreen.
    pub fn needs(&self, shown: bool) -> bool {
        let hidden = !shown;
        !self.fullscreen
            && (self.full_size != hidden
                || self.transparent != hidden
                || self.title_hidden != hidden
                || self.buttons_hidden != hidden
                || self.bar_hidden.is_some_and(|b| b != hidden))
    }
}

#[cfg(test)]
mod tests {
    use super::TitleBar;

    const SHOWN: TitleBar = TitleBar {
        fullscreen: false,
        full_size: false,
        transparent: false,
        title_hidden: false,
        buttons_hidden: false,
        bar_hidden: Some(false),
    };
    const HIDDEN: TitleBar = TitleBar {
        fullscreen: false,
        full_size: true,
        transparent: true,
        title_hidden: true,
        buttons_hidden: true,
        bar_hidden: Some(true),
    };

    #[test]
    fn a_titlebar_as_wanted_is_left_alone() {
        assert!(!SHOWN.needs(true));
        assert!(!HIDDEN.needs(false));
    }

    #[test]
    fn the_other_way_is_a_change() {
        assert!(SHOWN.needs(false));
        assert!(HIDDEN.needs(true));
    }

    /// 3.13-3.14 decided from winit's record of the decorations, which said "hidden"
    /// while the bar was still there (winit put the change off while it took the window
    /// for fullscreen, and restored the old style on leaving it): `xx` then only hid the
    /// tab bar. Any part found shown is put right.
    #[test]
    fn a_part_shown_by_someone_else_is_hidden_again() {
        for part in [
            TitleBar {
                full_size: false,
                ..HIDDEN
            },
            TitleBar {
                transparent: false,
                ..HIDDEN
            },
            TitleBar {
                title_hidden: false,
                ..HIDDEN
            },
            TitleBar {
                buttons_hidden: false,
                ..HIDDEN
            },
            TitleBar {
                bar_hidden: Some(false),
                ..HIDDEN
            },
        ] {
            assert!(part.needs(false), "{part:?}");
        }
        assert!(
            TitleBar {
                full_size: true,
                ..SHOWN
            }
            .needs(true)
        );
    }

    #[test]
    fn native_fullscreen_waits() {
        assert!(
            !TitleBar {
                fullscreen: true,
                ..SHOWN
            }
            .needs(false)
        );
        assert!(
            !TitleBar {
                fullscreen: true,
                ..HIDDEN
            }
            .needs(true)
        );
    }

    #[test]
    fn a_bar_view_not_found_does_not_count() {
        assert!(
            !TitleBar {
                bar_hidden: None,
                ..HIDDEN
            }
            .needs(false)
        );
        assert!(
            !TitleBar {
                bar_hidden: None,
                ..SHOWN
            }
            .needs(true)
        );
    }
}
