//! A collection's vars in the Collections sidebar: when the cursor is on
//! a collection row (or after `v` from any row inside one), the lower
//! part of the sidebar shows that collection's vars in the shared
//! `kludge_tab_api::ProfileGrid`, one section (`[vars]`) - the same
//! list-above / grid-below shape as the Profiles view. `v` focuses the
//! grid; its keys are the grid's (`a`, `Enter`, `d`, `y`, `p`, `V`, `S`,
//! `v`, `zc` / `zo`); `w` saves (from either focus), `r` reverts (grid
//! focus: in the tree `r` renames), `h` / `Left` / `Esc` go back to the
//! tree. The vars are the lowest layer of `{{KEY}}` (profile `http`,
//! `env`, `shared`, then these).
//!
//! The grid has no enable toggle: a var that was disabled keeps its flag
//! through a save, a new one is enabled.

use crossterm::event::{KeyCode, KeyEvent};
use kludge_storage::{EnvProfile, EnvVar, Section};
use kludge_tab_api::{GridOutcome, GridView, ProfileGrid};
use ratatui::{Frame, layout::Rect};

use crate::{Collection, HttpTab, KvPair, Pane, SidebarRow, StatusKind};

/// The collection-vars grid under the tree.
pub(crate) struct CollVars {
    /// The collection it shows (by name: rows re-sort).
    pub col: String,
    pub grid: ProfileGrid,
    /// `v` asked for it: it stays while the cursor is anywhere in the
    /// collection, not only on its row.
    pub pinned: bool,
    /// The grid has the keys.
    pub focus: bool,
}

fn as_profile(c: &Collection) -> EnvProfile {
    EnvProfile {
        name: c.name.clone(),
        http: c
            .vars
            .iter()
            .filter(|v| !v.key.is_empty())
            .map(|v| EnvVar {
                key: v.key.clone(),
                value: v.value.clone(),
                secret: v.secret,
                placeholder: false,
            })
            .collect(),
        ..EnvProfile::default()
    }
}

fn grid_for(c: &Collection) -> ProfileGrid {
    ProfileGrid::single(as_profile(c), Section::Http, "collection", "vars")
}

impl HttpTab {
    fn coll_index(&self, name: &str) -> Option<usize> {
        self.collections.iter().position(|c| c.name == name)
    }

    /// Show / follow / drop the grid for the cursor's collection. A grid
    /// with unsaved edits stays until `w` or `r`.
    pub(crate) fn sync_coll_vars(&mut self) {
        let row = self.cursor_row();
        let cursor_col = self.cursor_collection();
        let want = match (&self.coll_vars, row) {
            (_, Some(SidebarRow::Collection { col })) => Some(col),
            (Some(cv), _) if cv.pinned || cv.focus => {
                cursor_col.filter(|&c| self.collections.get(c).is_some_and(|c| c.name == cv.col))
            }
            _ => None,
        };
        if let Some(cv) = &self.coll_vars
            && cv.grid.dirty()
        {
            return;
        }
        match want {
            None => self.coll_vars = None,
            Some(col) => {
                let c = &self.collections[col];
                match self.coll_vars.as_mut() {
                    Some(cv) if cv.col == c.name => {
                        let p = as_profile(c);
                        if !cv.grid.has_popup() && !cv.grid.saved.same_vars(&p) {
                            cv.grid.replace(p);
                        }
                    }
                    _ => {
                        self.coll_vars = Some(CollVars {
                            col: c.name.clone(),
                            grid: grid_for(c),
                            pinned: false,
                            focus: false,
                        })
                    }
                }
            }
        }
    }

    /// The grid must see every key (a form, a confirm, a range, a `z`).
    pub(crate) fn coll_vars_capture(&self) -> bool {
        self.focused == Pane::Sidebar
            && self
                .coll_vars
                .as_ref()
                .is_some_and(|cv| cv.focus && cv.grid.captures_input())
    }

    /// The grid is focused (tests, hints).
    pub(crate) fn coll_vars_focused(&self) -> bool {
        self.coll_vars.as_ref().is_some_and(|cv| cv.focus)
    }

    /// A key in the Collections view that the vars grid owns. `true` when
    /// it was one.
    pub(crate) fn coll_vars_key(&mut self, key: KeyEvent) -> bool {
        if self.coll_vars_focused() {
            let clip = self.clip.as_mut();
            let out = self
                .coll_vars
                .as_mut()
                .map_or(GridOutcome::Ignored, |cv| cv.grid.handle_key(key, clip));
            if let Some((msg, err)) = self.coll_vars.as_mut().and_then(|cv| cv.grid.take_note()) {
                let kind = if err {
                    StatusKind::Error
                } else {
                    StatusKind::Info
                };
                self.set_status(msg, kind);
            }
            if out != GridOutcome::Ignored {
                return true;
            }
            match key.code {
                KeyCode::Char('w') => self.coll_vars_save(),
                KeyCode::Char('r') => self.coll_vars_revert(),
                KeyCode::Char('h') | KeyCode::Left | KeyCode::Esc => {
                    if let Some(cv) = self.coll_vars.as_mut() {
                        cv.grid.clear_anchor();
                        cv.focus = false;
                    }
                    self.sync_coll_vars();
                }
                // Inside the sidebar: never the tree's open, never a
                // pane move (only `]` / `[` leave).
                KeyCode::Char('l') | KeyCode::Right => {}
                _ => return false,
            }
            return true;
        }
        match key.code {
            KeyCode::Char('v') => {
                let Some(col) = self.cursor_collection() else {
                    return true;
                };
                let name = self.collections[col].name.clone();
                if self
                    .coll_vars
                    .as_ref()
                    .is_some_and(|cv| cv.col != name && cv.grid.dirty())
                {
                    let other = self
                        .coll_vars
                        .as_ref()
                        .map(|cv| cv.col.clone())
                        .unwrap_or_default();
                    self.set_status(
                        format!("{other}'s vars have unsaved edits: w saves them, r reverts"),
                        StatusKind::Error,
                    );
                    return true;
                }
                if self.coll_vars.as_ref().is_none_or(|cv| cv.col != name) {
                    self.coll_vars = Some(CollVars {
                        col: name,
                        grid: grid_for(&self.collections[col]),
                        pinned: true,
                        focus: true,
                    });
                } else if let Some(cv) = self.coll_vars.as_mut() {
                    cv.pinned = true;
                    cv.focus = true;
                }
                true
            }
            KeyCode::Char('w') if self.coll_vars.as_ref().is_some_and(|cv| cv.grid.dirty()) => {
                self.coll_vars_save();
                true
            }
            _ => false,
        }
    }

    /// `w`: the grid's vars into the collection row. A var's `enabled`
    /// flag carries over by key; new ones are enabled.
    fn coll_vars_save(&mut self) {
        let Some(cv) = self.coll_vars.as_ref() else {
            return;
        };
        let name = cv.col.clone();
        if !cv.grid.dirty() {
            self.set_status(format!("{name} vars: no changes to save"), StatusKind::Info);
            return;
        }
        let Some(col) = self.coll_index(&name) else {
            self.set_status(format!("collection `{name}` is gone"), StatusKind::Error);
            return;
        };
        let work = cv.grid.work.http.clone();
        let old = self.collections[col].vars.clone();
        self.collections[col].vars = work
            .iter()
            .map(|v| KvPair {
                key: v.key.clone(),
                value: v.value.clone(),
                enabled: old
                    .iter()
                    .find(|o| o.key == v.key)
                    .is_none_or(|o| o.enabled),
                secret: v.secret,
            })
            .collect();
        match self.save_collection(col) {
            Ok(()) => {
                let p = as_profile(&self.collections[col]);
                if let Some(cv) = self.coll_vars.as_mut() {
                    cv.grid.replace(p);
                }
                self.set_status(format!("saved {name} vars"), StatusKind::Info);
            }
            Err(e) => {
                self.collections[col].vars = old;
                self.set_status(format!("save failed: {e}"), StatusKind::Error);
            }
        }
    }

    fn coll_vars_revert(&mut self) {
        let Some(cv) = self.coll_vars.as_mut() else {
            return;
        };
        let saved = cv.grid.saved.clone();
        cv.grid.replace(saved);
        let name = cv.col.clone();
        self.set_status(format!("reverted {name} vars"), StatusKind::Info);
    }

    /// A paste while the vars grid is focused: into its open form, or
    /// merged like `p` (`KEY=value` lines) on the grid itself.
    pub(crate) fn coll_vars_paste(&mut self, text: &str) -> bool {
        if self.focused != Pane::Sidebar || !self.coll_vars_focused() {
            return false;
        }
        if let Some(cv) = self.coll_vars.as_mut() {
            cv.grid.handle_paste(text);
        }
        if let Some((msg, err)) = self.coll_vars.as_mut().and_then(|cv| cv.grid.take_note()) {
            let kind = if err {
                StatusKind::Error
            } else {
                StatusKind::Info
            };
            self.set_status(msg, kind);
        }
        true
    }

    /// Rows the grid wants under the tree in an `h`-row sidebar.
    pub(crate) fn coll_vars_height(&self, h: u16) -> u16 {
        let Some(cv) = &self.coll_vars else { return 0 };
        let rows = cv.grid.work.http.len() as u16 + 3;
        rows.clamp(5, (h / 2).max(5)).min(h.saturating_sub(3))
    }

    pub(crate) fn render_coll_vars(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.focused == Pane::Sidebar;
        if let Some(cv) = self.coll_vars.as_mut() {
            let view = GridView {
                focused: focused && cv.focus,
                active: false,
            };
            cv.grid.render(frame, area, view);
        }
    }

    pub(crate) fn render_coll_vars_popup(&self, frame: &mut Frame, area: Rect) {
        if let Some(cv) = &self.coll_vars {
            cv.grid.render_popup(frame, area);
        }
    }
}
