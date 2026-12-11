//! `new_window = "ask"` (the default): where a program just opened goes.
//!
//! A program's first window is placed at once as `own-workspace` places
//! it (a workspace of its own named after the app, on the monitor in use,
//! shown), and the sheet asks, on that monitor, whether it stays there,
//! goes in beside the windows of another workspace (as a tile) or takes a
//! new workspace on another monitor. The question is about the program's
//! launch: every window of the program in its workspace goes where it is
//! sent, and its later windows join the program wherever it is
//! (`program_workspace`), without asking.
//!
//! The chooser is the overview's sheet with rows of its own, and it never
//! holds the keyboard: only ↑ ↓ Tab Enter Esc are its keys (and the only
//! keys X11 grabs for it, `sync_key_scope`); any other key, or a
//! modifier going down, puts it away (the window stays where it is) and
//! goes on to the app or to Tatami's bindings. It goes by itself
//! `CHOOSER_FOR` after its last key, at once when its program has no
//! window left in its workspace and none comes back (`CHOOSER_GRACE`),
//! and it is replaced by the next program's first window. It is not
//! offered while anything else has the sheet or the keys, nor in a burst
//! of windows nobody opened one by one (`chooser_quiet`).

use std::time::Instant;

use tatami_help::tables::{ChooserAct, chooser_act};
use tatami_keymap::{KeyChord, Level, OverlayChange};

use super::{
    ASK_AFTER_START, CHOOSER_FOR, CHOOSER_GRACE, Chooser, ChooserPick, OverviewItem, Reactor,
    app_key, creator, key_mods,
};
use crate::ids::{MonitorId, WindowId, WorkspaceId};
use crate::platform::{AppInfo, KeyDisposition, OverlayContent, OverlayRow, Platform, RawKeyEvent};

/// `app_key` for a window not adopted yet.
fn info_key(app: &AppInfo) -> String {
    app.bundle_id
        .clone()
        .unwrap_or_else(|| format!("pid:{}", app.pid))
}

impl<P: Platform> Reactor<P> {
    /// New windows get workspaces of their own (`ask` or `own-workspace`).
    pub(super) fn own_mode(&self) -> bool {
        matches!(
            self.cfg.workspaces.new_window,
            tatami_config::NewWindow::Ask | tatami_config::NewWindow::OwnWorkspace
        )
    }

    /// The monitor in use, where a window that just appeared gets its
    /// workspace: the one under the pointer, which `follow_mouse` makes the
    /// focused monitor before every chord, else the focused monitor. Not
    /// where macOS opened the window: that is wherever the app last had
    /// one, or the main display.
    pub(super) fn monitor_in_use(&self) -> crate::ids::MonitorId {
        self.monitor_under_mouse().unwrap_or(self.focused_monitor)
    }

    /// The workspace where `app` is: the one holding its window focused
    /// last, else the one it was given a window on last. `None` when it
    /// has no window (its first, or its last closed).
    pub(super) fn program_workspace(&self, app: &AppInfo) -> Option<WorkspaceId> {
        let key = info_key(app);
        self.wins
            .values()
            .filter(|m| {
                app_key(&m.w) == key
                    && self.workspaces.contains_key(m.ws)
                    && self.model.name_of(m.ws).is_some()
            })
            .max_by_key(|m| (m.focus_seq, m.adopt_seq))
            .map(|m| m.ws)
    }

    /// Why the chooser is not offered now, if it is not.
    fn chooser_quiet(&self) -> Option<&'static str> {
        let busy_sheet = self.prompt.is_some()
            || self.info.is_some()
            || self.help_view.is_some()
            || (self.overview && self.chooser.is_none());
        if !self.enabled || !self.trusted {
            Some("not managing")
        } else if self.now.saturating_duration_since(self.started) < ASK_AFTER_START {
            Some("just started: windows come in a burst")
        } else if self.session_held() {
            Some("the session is settling")
        } else if self.restore.is_some() {
            Some("a restore is under way")
        } else if self.reassert_at.is_some() || self.screens_at.is_some() {
            Some("the monitors changed")
        } else if busy_sheet {
            Some("the sheet is in use")
        } else if self.keys.mode().is_some() || self.keys.pinned() || self.keys.due().is_some() {
            Some("a key chord is under way")
        } else {
            None
        }
    }

    /// Window `id`, a program's first, was just given workspace `ws` of its
    /// own: ask where the program goes. The same program's chooser is
    /// still up (its first window closed and another came): it asks about
    /// this one, its clock running on. Another program's is replaced, and
    /// that program stays where it was put.
    pub(super) fn chooser_offer(&mut self, id: WindowId, ws: WorkspaceId) {
        let Some(m) = self.wins.get(id) else { return };
        let app = app_key(&m.w);
        // Its name as the overview lists it (`Google Chrome`), the id
        // only for an app with no name.
        let label = if m.w.app_name.is_empty() {
            m.w.app_label().to_string()
        } else {
            m.w.app_name.clone()
        };
        let name = self.ws_name(ws).to_string();
        if let Some(c) = self.chooser.as_mut()
            && c.app == app
        {
            c.ws = ws;
            c.name = name;
            c.grace = None;
            self.overview_rebuild(Some(OverviewItem::Keep));
            return;
        }
        if let Some(why) = self.chooser_quiet() {
            tracing::info!(app = %label, why, "ask: no chooser; the window stays where it was put");
            return;
        }
        if let Some(old) = self.chooser.take() {
            tracing::info!(app = %old.label, "ask: another program opened; kept where it was put");
        }
        tracing::info!(app = %label, workspace = %name, "ask: where does it go?");
        self.chooser = Some(Chooser {
            app,
            label,
            ws,
            name,
            until: self.now + CHOOSER_FOR,
            grace: None,
        });
        self.overview = true;
        self.overview_moving = None;
        self.overview_move_asked = None;
        self.overview_query = None;
        self.overview_help = false;
        self.overview_peek_at = None;
        self.overview_items = self.overview_rows().1;
        self.overview_sel = 0;
        self.set_overlay(OverlayChange::Show(Level::Top));
    }

    /// Put the chooser away; the program stays where it is unless a pick
    /// is waiting for `drain`. The sheet goes in `finish`, and so does the
    /// keyboard (`sync_key_scope`).
    pub(super) fn chooser_close(&mut self, why: &str) {
        let Some(c) = self.chooser.take() else {
            return;
        };
        tracing::info!(app = %c.label, "ask: chooser closed: {why}");
        self.overview = false;
        self.overview_moving = None;
        self.overview_move_asked = None;
        self.overview_query = None;
        self.overview_peek_at = None;
        self.set_overlay(OverlayChange::Hide);
    }

    /// A key while the chooser is up. ↑ ↓ (Tab, ⇧Tab) move the highlight,
    /// Enter picks, Esc keeps: those are swallowed. Anything else puts the
    /// chooser away and goes on (`None`): to the app, or to the bindings.
    /// Never touches the platform; the pick is done in `drain`.
    pub(super) fn chooser_key(
        &mut self,
        raw: &RawKeyEvent,
        now: Instant,
    ) -> Option<KeyDisposition> {
        let c = self.chooser.as_ref()?;
        let (app, from) = (c.app.clone(), c.ws);
        match *raw {
            RawKeyEvent::Down { keycode, mods, .. } => {
                let plain = !mods.ctrl && !mods.alt && !mods.cmd;
                let key = self.p.keyname(keycode);
                let step = |r: &mut Self, by: isize| {
                    if let Some(c) = r.chooser.as_mut() {
                        c.until = now + CHOOSER_FOR;
                    }
                    r.overview_step(by);
                };
                // What the key does comes from the table the hint and the
                // key help print (`tatami_help::tables::CHOOSER_TRIGGERS`).
                let act = match key {
                    Some(k) if plain => chooser_act(k, key_mods(mods)),
                    _ => ChooserAct::Other,
                };
                match act {
                    ChooserAct::Keep => self.chooser_close("Esc: stays where it is"),
                    ChooserAct::Put => {
                        let pick = match self.overview_items.get(self.overview_sel) {
                            Some(OverviewItem::Workspace(ws)) => Some(ChooserPick::Into(*ws)),
                            Some(OverviewItem::NewOn(m)) => Some(ChooserPick::NewOn(*m)),
                            _ => None,
                        };
                        self.chooser_pick = pick.map(|p| (app, from, p));
                        self.chooser_close(if pick.is_some() {
                            "picked"
                        } else {
                            "kept where it is"
                        });
                    }
                    ChooserAct::Down => step(self, 1),
                    ChooserAct::Up => step(self, -1),
                    ChooserAct::Other => {
                        // The help chord opens the help on the chooser's
                        // keys, though the chooser is gone.
                        if let Some(k) = key
                            && self.is_help_chord(&KeyChord::new(k, key_mods(mods)))
                        {
                            self.help_here = Some(tatami_help::topic::CHOOSER.to_string());
                        }
                        self.chooser_close("another key: stays where it is");
                        return None;
                    }
                }
                Some(KeyDisposition::Swallow)
            }
            // A modifier going down starts a chord or a shortcut: the
            // chooser goes and the key state sees it as usual. The leader
            // may be on its way to the help chord: the help would open on
            // the chooser's keys (any other key drops that).
            RawKeyEvent::Flags { mods } if mods.ctrl || mods.alt || mods.cmd => {
                if key_mods(mods).contains(self.keys.leader()) {
                    self.help_here = Some(tatami_help::topic::CHOOSER.to_string());
                }
                self.chooser_close("a chord: stays where it is");
                None
            }
            _ => None,
        }
    }

    /// When the chooser goes by itself.
    pub(super) fn chooser_due(&self) -> Option<Instant> {
        let c = self.chooser.as_ref()?;
        Some(c.grace.map_or(c.until, |g| g.min(c.until)))
    }

    /// The clock: the chooser goes when its time is up.
    pub(super) fn chooser_tick(&mut self) {
        let Some(c) = self.chooser.as_ref() else {
            return;
        };
        if self.now >= c.until {
            self.chooser_close("no key: stays where it is");
        } else if c.grace.is_some_and(|g| self.now >= g) {
            self.chooser_close("its program has no window left to place");
        }
    }

    /// Every step's end: the chooser is up only with the sheet it is drawn
    /// on, and a program with no window left in its workspace has
    /// `CHOOSER_GRACE` for one to come back.
    pub(super) fn chooser_check(&mut self) {
        if self.chooser.is_some() && !self.overview {
            if let Some(c) = self.chooser.take() {
                tracing::info!(app = %c.label, "ask: the sheet went; chooser closed");
            }
            return;
        }
        let Some(c) = self.chooser.as_ref() else {
            return;
        };
        let here = self
            .wins
            .values()
            .any(|m| m.ws == c.ws && app_key(&m.w) == c.app);
        let now = self.now;
        if let Some(c) = self.chooser.as_mut() {
            match (here, c.grace) {
                (true, Some(_)) => c.grace = None,
                (false, None) => c.grace = Some(now + CHOOSER_GRACE),
                _ => {}
            }
        }
    }

    /// The chooser's answer, now the sheet is gone: every window of the
    /// program in the workspace it was given goes in beside the windows
    /// of another workspace, the one in use last going last and focused
    /// (the emptied workspace goes, as a workspace left empty does), or
    /// that workspace itself goes to another monitor, the monitor it
    /// leaves showing what it showed before.
    pub(super) fn chooser_run(&mut self) {
        let Some((app, from, pick)) = self.chooser_pick.take() else {
            return;
        };
        if !self.workspaces.contains_key(from) {
            return;
        }
        let mut ids: Vec<WindowId> = self
            .wins
            .iter()
            .filter(|(_, m)| m.ws == from && app_key(&m.w) == app)
            .map(|(id, _)| id)
            .collect();
        if ids.is_empty() {
            return;
        }
        ids.sort_by_key(|&id| (self.wins[id].focus_seq, self.wins[id].adopt_seq));
        match pick {
            ChooserPick::Into(to) => {
                if !self.workspaces.contains_key(to) || to == from {
                    return;
                }
                tracing::info!(
                    windows = ids.len(),
                    workspace = %self.ws_name(to),
                    "ask: in beside the windows there"
                );
                let last = ids.len() - 1;
                for (i, id) in ids.into_iter().enumerate() {
                    if let Err(e) = self.move_node(id, to, i == last) {
                        tracing::info!("ask: move failed: {e}");
                    }
                }
            }
            ChooserPick::NewOn(m) => self.chooser_carry(from, m),
        }
    }

    /// Workspace `from` to monitor `to`, shown and focused there.
    fn chooser_carry(&mut self, from: WorkspaceId, to: MonitorId) {
        let fm = self.ws_monitor(from);
        if !self.monitors.contains_key(to) || fm == to {
            return;
        }
        tracing::info!(
            workspace = %self.ws_name(from),
            monitor = %self.mon_label(to),
            "ask: a new workspace on another monitor"
        );
        let layout = self.cfg.layout.default;
        let sw = self.model.move_workspace_to_monitor(
            from,
            to,
            &mut creator(&mut self.tree, &mut self.workspaces, layout),
        );
        if let Some(prev) = self.model.back_and_forth(fm)
            && prev != from
        {
            let back = self.model.switch(fm, prev);
            self.apply_switch(back, false);
        }
        self.apply_switch(sw, true);
        self.pointer_to(to, None);
    }

    /// The chooser's lines: stay (first, highlighted), then every monitor
    /// left to right with its workspaces and their programs, as the
    /// overview lists a collapsed monitor, and a new workspace on each
    /// monitor other than the program's.
    pub(super) fn chooser_rows(&self, c: &Chooser) -> (Vec<OverlayRow>, Vec<OverviewItem>) {
        let mut rows = Vec::new();
        let mut items = Vec::new();
        let line = |desc: String, prefix: bool, dim: bool| OverlayRow {
            dim,
            key: String::new(),
            desc,
            prefix,
            command: Vec::new(),
        };
        let sel = |items: &Vec<OverviewItem>| {
            if items.len() == self.overview_sel {
                "▶ "
            } else {
                "  "
            }
        };
        let home = if self.workspaces.contains_key(c.ws) {
            self.ws_monitor(c.ws)
        } else {
            self.monitor_in_use()
        };
        rows.push(line(
            format!(
                "  {}keep: new workspace {} on {}",
                sel(&items),
                c.name,
                self.mon_label(home)
            ),
            false,
            false,
        ));
        items.push(OverviewItem::Keep);
        for (i, &m) in self.monitors_left_to_right().iter().enumerate() {
            if !self.monitors.contains_key(m) {
                continue;
            }
            rows.push(line(String::new(), true, false));
            rows.push(line(
                format!("  {}  {}", i + 1, self.mon_label(m)),
                true,
                false,
            ));
            let visible = self.model.visible_on(m);
            for ws in self.model.workspaces_on(m) {
                if ws == c.ws {
                    continue;
                }
                let Some(name) = self.model.name_of(ws) else {
                    continue;
                };
                let n = self.ws_windows(ws).len();
                let mark = if visible == Some(ws) { " *" } else { "" };
                let programs = if n == 0 {
                    "(empty)".to_string()
                } else {
                    self.ws_programs(ws)
                };
                rows.push(line(
                    format!("    {}{name}{mark}  {programs}", sel(&items)),
                    false,
                    n == 0,
                ));
                items.push(OverviewItem::Workspace(ws));
            }
            if m != home {
                rows.push(line(
                    format!("    {}new workspace on {}", sel(&items), self.mon_label(m)),
                    false,
                    false,
                ));
                items.push(OverviewItem::NewOn(m));
            }
        }
        (rows, items)
    }

    pub(super) fn chooser_content(&self, c: &Chooser) -> OverlayContent {
        OverlayContent {
            title: format!("{} opened: where does it go?", c.label),
            // From the table `chooser_key` reads, and the key to the help.
            exit_hint: {
                let mut h = tatami_help::tables::chooser_hint();
                if let Some(k) = tatami_help::help_chord(&self.keymap) {
                    h.push((k.to_string(), "keys".into()));
                }
                tatami_help::tables::hint_text(&h)
            },
            rows: self.chooser_rows(c).0,
            columns: Some(1),
            max_desc: Some(60),
            list: true,
            info: None,
            line: None,
        }
    }
}
