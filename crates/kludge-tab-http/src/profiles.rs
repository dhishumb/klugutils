//! The sidebar's Profiles view: `Collections | Profiles` across the
//! sidebar's top (`H` / `L` switch, `E` from anywhere jumps here), the
//! store's profiles as a list (`*` = this session's), and below it the
//! selected profile in the shared `kludge_tab_api::profile_grid` - the
//! same grid (keys, forms, masking) as the Settings tab's Profiles
//! branch.
//!
//! ```text
//! +- Collections | [Profiles] -------+
//! |   local          0h 0e           |
//! | *@ dev           2h 1e           |
//! |   qa             0h 0e           |
//! |+ profile: dev | active here ----+|
//! ||- [http]  2 vars                ||
//! ||  BASE_URL  http://dev          ||
//! ||  API_TOKEN ********         [s]||
//! ||- [env]  1 var                  ||
//! ||  RUST_LOG  debug               ||
//! |+--------------------------------+|
//! |Enter app profile  s http only  =|
//! |follow app  n new  l edit  [ ] le|
//! +----------------------------------+
//! ```
//!
//! `@` marks the app profile, `*` an HTTP-only pin. List keys: `j/k g/G`
//! move (refused while the grid has unsaved edits), `Enter` makes the
//! profile this session's app profile (`TabAction::SetProfile`; HTTP
//! follows unless pinned), `s` pins it as the HTTP profile only, `=`
//! follows the app profile again, `l` / `Right` moves into the grid, `n`
//! new, `Esc` back to Collections; `]` / `[` leave the sidebar like any
//! area. A permanent footer (`PROFILES_FOOTER`) lists them. Grid keys
//! are the shared grid's (`a`, `Enter`, `d`, `y`/`p`, `V`, `S`, `v`,
//! `I`/`E`, `zc`/`zo`, `C`/`n`/`D`); `h` / `Left` / `Esc` go back to the
//! list. Either focus: `w` saves the grid's edits (history kept by the
//! store), `r` reverts them, `R` opens the raw `.env` text over the
//! request / response panes.
//!
//! Store writes (save, new, clone, delete) go through the store on the
//! key path like the tab's other KV writes; `.env` file reads and writes
//! (`I` / `E`) run on a `kludge-http-profile-io` thread, merged in `poll`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::{Buffer, ESC_DIRTY_MSG, EditOutcome, StatusKind as BufStatus};
use kludge_storage::{EnvProfile, Section, SectionedDotenv, parse_sections};
use kludge_tab_api::{Clip, GridOutcome, GridView, ProfileGrid, TabAction};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{Env, HttpTab, Pane, StatusKind};

/// The Profiles view's permanent key footer.
pub(crate) const PROFILES_FOOTER: &str =
    "Enter app profile  s http only  = follow app  n new  l edit  [ ] leave";

/// `text` in rows of at most `width` columns, broken at its two-space
/// gaps (a lone item wider than `width` is cut).
pub(crate) fn footer_lines(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows: Vec<String> = Vec::new();
    let mut cur = String::new();
    for item in text.split("  ") {
        let need = if cur.is_empty() {
            item.len()
        } else {
            cur.len() + 2 + item.len()
        };
        if need <= width || cur.is_empty() {
            if !cur.is_empty() {
                cur.push_str("  ");
            }
            cur.push_str(item);
        } else {
            rows.push(std::mem::take(&mut cur));
            cur.push_str(item);
        }
    }
    if !cur.is_empty() {
        rows.push(cur);
    }
    for r in rows.iter_mut() {
        if r.len() > width {
            r.truncate(width);
        }
    }
    rows
}

/// The sidebar's three views (`H` / `L` walk them).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SideView {
    Collections,
    Profiles,
    /// The HTTP profile's cookie jar (`cookies.rs`).
    Cookies,
}

/// Which half of the Profiles view has the keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProfFocus {
    List,
    Grid,
}

/// `R` in the Profiles view: the vim buffer and the keys it shows as
/// `********` (what `ProfileGrid::apply_raw` needs back).
pub(crate) type RawEdit = (Box<Buffer>, HashSet<(Section, String)>);

/// A finished `.env` file job.
pub(crate) enum ProfIo {
    Read {
        name: String,
        path: PathBuf,
        result: Result<SectionedDotenv, String>,
    },
    Written {
        path: PathBuf,
        count: usize,
        /// `Ok(true)`: an existing file was replaced.
        result: Result<bool, String>,
    },
}

/// The system clipboard via `arboard` (in the server process, like the
/// tab's other clipboard use). Not in this crate's tests: they get a
/// clipboard in memory.
#[cfg(not(test))]
pub(crate) struct SystemClip;

#[cfg(not(test))]
impl Clip for SystemClip {
    fn get(&mut self) -> Result<String, String> {
        arboard::Clipboard::new()
            .and_then(|mut c| c.get_text())
            .map_err(|e| e.to_string())
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        arboard::Clipboard::new()
            .and_then(|mut c| c.set_text(text.to_string()))
            .map_err(|e| e.to_string())
    }
}

impl HttpTab {
    /// Swap the clipboard (tests, the shell's included: never the real
    /// one).
    pub fn set_clip(&mut self, clip: Box<dyn Clip>) {
        self.clip = clip;
    }

    /// The sidebar border's title: ` Collections | Profiles (http: X) |
    /// Cookies `, the open one highlighted; `X` is `follows app` or the
    /// HTTP profile's name. Shortened to fit `width` columns: in the
    /// Collections and Profiles views `Coll`, then no Collections, and the
    /// Cookies label (`| Ck`) only when it still fits; in the Cookies view
    /// `Cookies` always shows, the others shortened before it.
    pub(crate) fn side_tabs_title(&self, width: u16) -> Line<'static> {
        let on = Style::default().fg(Color::LightMagenta).bold();
        let off = Style::default().fg(Color::DarkGray);
        let room = width.saturating_sub(2) as usize;
        if self.side_view == SideView::Cookies {
            let tries: [&[&str]; 4] = [
                &["Collections", "Profiles", "Cookies"],
                &["Coll", "Profiles", "Cookies"],
                &["Coll", "Prof", "Cookies"],
                &["Cookies"],
            ];
            let pick = tries
                .iter()
                .find(|t| t.iter().map(|s| s.len()).sum::<usize>() + 3 * (t.len() - 1) + 2 <= room)
                .unwrap_or(&tries[3]);
            let mut spans = vec![Span::raw(" ")];
            for (i, label) in pick.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::styled(" | ", off));
                }
                let style = if *label == "Cookies" { on } else { off };
                spans.push(Span::styled(*label, style));
            }
            spans.push(Span::raw(" "));
            return Line::from(spans);
        }
        let (c, p) = match self.side_view {
            SideView::Collections => (on, off),
            _ => (off, on),
        };
        let http = match &self.http_override {
            Some(n) if *n != self.app_profile => n.clone(),
            Some(n) => format!("{n}, pinned"),
            None => "follows app".to_string(),
        };
        let prof = format!("Profiles (http: {http})");
        // Longest first; the Collections view keeps its own name before
        // the http note, the Profiles view the note before "Collections".
        // (collection label, profiles label, padded with a space each side)
        let mut tries: Vec<(Option<&str>, String, bool)> = vec![
            (Some("Collections"), prof.clone(), true),
            (Some("Coll"), prof.clone(), true),
        ];
        if self.side_view == SideView::Profiles {
            tries.push((None, prof.clone(), true));
            tries.push((None, prof.clone(), false));
        }
        tries.push((Some("Collections"), "Profiles".into(), true));
        tries.push((Some("Coll"), "Profiles".into(), true));
        let len = |(coll, p, pad): &(Option<&str>, String, bool)| {
            coll.map_or(0, |c| c.len() + 3) + p.len() + if *pad { 2 } else { 0 }
        };
        let chosen = tries.iter().find(|t| len(t) <= room).cloned().unwrap_or((
            Some("Coll"),
            "Profiles".into(),
            true,
        ));
        let with_ck = len(&chosen) + " | Ck".len() <= room;
        let (coll, p_text, pad) = chosen;
        let edge = if pad { " " } else { "" };
        let mut spans = vec![Span::raw(edge)];
        if let Some(coll) = coll {
            spans.push(Span::styled(coll, c));
            spans.push(Span::styled(" | ", off));
        }
        spans.push(Span::styled(p_text, p));
        if with_ck {
            spans.push(Span::styled(" | ", off));
            spans.push(Span::styled("Ck", off));
        }
        spans.push(Span::raw(edge));
        Line::from(spans)
    }

    /// Set (or, with `None`, un-pin) this session's HTTP profile and
    /// re-resolve the `{{KEY}}` profile.
    pub(crate) fn set_http_profile(&mut self, name: Option<String>) {
        self.env_active = name.clone().unwrap_or_else(|| self.app_profile.clone());
        self.http_override = name;
        self.resolve_active_env();
    }

    /// `Esc` in the Profiles list: back to Collections.
    pub(crate) fn toggle_side_view(&mut self) {
        match self.side_view {
            SideView::Collections => self.focus_profiles(),
            SideView::Profiles | SideView::Cookies => {
                if let Some(g) = self.prof_grid.as_mut() {
                    g.clear_anchor();
                }
                self.cookie_view.reveal = false;
                self.side_view = SideView::Collections;
            }
        }
    }

    /// `L` / `H` in the sidebar: Collections -> Profiles -> Cookies,
    /// wrapping.
    pub(crate) fn cycle_side_view(&mut self, forward: bool) {
        use SideView::*;
        let next = match (self.side_view, forward) {
            (Collections, true) | (Cookies, false) => Profiles,
            (Profiles, true) | (Collections, false) => Cookies,
            (Cookies, true) | (Profiles, false) => Collections,
        };
        if let Some(g) = self.prof_grid.as_mut() {
            g.clear_anchor();
        }
        self.cookie_view.reveal = false;
        match next {
            Profiles => self.focus_profiles(),
            Cookies => self.focus_cookies(),
            Collections => self.side_view = Collections,
        }
    }

    /// `E` from anywhere: the sidebar's Profiles view, list focused, on
    /// this session's profile.
    pub(crate) fn focus_profiles(&mut self) {
        self.focused = Pane::Sidebar;
        self.edit_target = None;
        let was = self.side_view;
        self.side_view = SideView::Profiles;
        self.prof_focus = ProfFocus::List;
        let dirty = self.prof_grid.as_ref().is_some_and(ProfileGrid::dirty);
        if was != SideView::Profiles
            && !dirty
            && let Some(i) = self.active_env
        {
            self.prof_cursor = i;
        }
        if self.envs.is_empty() && !self.env_ready {
            self.set_status("profiles are loading...".into(), StatusKind::Info);
        }
        self.sync_prof_grid();
    }

    /// Point the grid at the profile under the list cursor; refresh a
    /// clean grid from `envs` (after a load, a script update, a save).
    pub(crate) fn sync_prof_grid(&mut self) {
        let Some(e) = self.envs.get(self.prof_cursor) else {
            if self.prof_grid.as_ref().is_none_or(|g| !g.dirty()) {
                self.prof_grid = None;
            }
            return;
        };
        let p = e.to_profile();
        match self.prof_grid.as_mut() {
            Some(g) if g.name == p.name => {
                let busy = g.dirty() || g.has_popup() || self.prof_raw.is_some();
                if !busy && !g.saved.same_vars(&p) {
                    g.replace(p);
                }
            }
            Some(g) if g.dirty() => {}
            _ => self.prof_grid = Some(ProfileGrid::new(p)),
        }
    }

    /// The Profiles view must see every key right now (a form, a
    /// confirm, a `V` range or a pending `z`).
    pub(crate) fn profiles_capture(&self) -> bool {
        self.focused == Pane::Sidebar
            && self.side_view == SideView::Profiles
            && self
                .prof_grid
                .as_ref()
                .is_some_and(ProfileGrid::captures_input)
    }

    /// A terminal paste for the Profiles view: into the grid's open form,
    /// or (grid focused, nothing open) merged like `p`. `true` when it
    /// was ours.
    pub(crate) fn profiles_paste(&mut self, text: &str) -> bool {
        let popup = self.prof_grid.as_ref().is_some_and(ProfileGrid::has_popup);
        let on_grid = self.focused == Pane::Sidebar
            && self.side_view == SideView::Profiles
            && self.prof_focus == ProfFocus::Grid;
        if !(popup || on_grid) {
            return false;
        }
        let Some(g) = self.prof_grid.as_mut() else {
            return false;
        };
        g.handle_paste(text);
        self.take_grid_note();
        true
    }

    fn take_grid_note(&mut self) {
        if let Some((msg, err)) = self.prof_grid.as_mut().and_then(ProfileGrid::take_note) {
            let kind = if err {
                StatusKind::Error
            } else {
                StatusKind::Info
            };
            self.set_status(msg, kind);
        }
    }

    /// A key while the sidebar shows Profiles. `true` when it was ours.
    pub(crate) fn profiles_key(&mut self, key: KeyEvent) -> bool {
        let popup = self.prof_grid.as_ref().is_some_and(ProfileGrid::has_popup);
        let to_grid = popup
            || self.prof_focus == ProfFocus::Grid
            || matches!(key.code, KeyCode::Char('I' | 'E' | 'C' | 'D' | 'n'));
        if to_grid && let Some(g) = self.prof_grid.as_mut() {
            let out = g.handle_key(key, self.clip.as_mut());
            self.take_grid_note();
            if out != GridOutcome::Ignored {
                self.grid_outcome(out);
                return true;
            }
        }
        match key.code {
            KeyCode::Char('H') => self.cycle_side_view(false),
            KeyCode::Char('L') => self.cycle_side_view(true),
            KeyCode::Char('w') => self.prof_save(),
            KeyCode::Char('r') => self.prof_revert(),
            KeyCode::Char('R') => self.prof_open_raw(),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Esc
                if self.prof_focus == ProfFocus::Grid =>
            {
                if let Some(g) = self.prof_grid.as_mut() {
                    g.clear_anchor();
                }
                self.prof_focus = ProfFocus::List;
            }
            _ if self.prof_focus == ProfFocus::Grid => return false,
            KeyCode::Char('j') | KeyCode::Down => self.prof_move(1),
            KeyCode::Char('k') | KeyCode::Up => self.prof_move(-1),
            KeyCode::Char('g') | KeyCode::Home => self.prof_move(-(self.envs.len() as isize)),
            KeyCode::Char('G') | KeyCode::End => self.prof_move(self.envs.len() as isize),
            KeyCode::Char('l') | KeyCode::Right => {
                if self.prof_grid.is_some() {
                    self.prof_focus = ProfFocus::Grid;
                }
            }
            // `Enter`: the app profile (tab bar, spawned env) - the
            // shell's; HTTP follows it unless pinned.
            KeyCode::Enter => {
                let Some(name) = self.envs.get(self.prof_cursor).map(|e| e.name.clone()) else {
                    return true;
                };
                self.pending = Some(TabAction::SetProfile(name.clone()));
                let tail = match &self.http_override {
                    None => " (http follows)".to_string(),
                    Some(p) => format!(" (http stays pinned to {p}: = follows)"),
                };
                self.set_status(
                    format!("profile:{name} (this session){tail}"),
                    StatusKind::Info,
                );
            }
            // `s`: the HTTP profile only (`{{KEY}}`, cookies); it stops
            // following the app profile until `=`.
            KeyCode::Char('s') => {
                let Some(name) = self.envs.get(self.prof_cursor).map(|e| e.name.clone()) else {
                    return true;
                };
                self.set_http_profile(Some(name.clone()));
                let msg = if name == self.app_profile {
                    format!("http:{name} (pinned; = follows the app profile again)")
                } else {
                    format!(
                        "http:{name} for {{{{KEY}}}} here | app stays profile:{}",
                        self.app_profile
                    )
                };
                self.set_status(msg, StatusKind::Info);
            }
            KeyCode::Char('=') => {
                self.set_http_profile(None);
                let msg = format!(
                    "http follows the app profile (profile:{})",
                    self.app_profile
                );
                self.set_status(msg, StatusKind::Info);
            }
            // `Esc` in the list: back to the Collections view.
            KeyCode::Esc => self.toggle_side_view(),
            KeyCode::Char('n') => self.start_new_env(),
            _ => return false,
        }
        true
    }

    fn prof_move(&mut self, delta: isize) {
        let n = self.envs.len();
        if n == 0 {
            return;
        }
        let next = (self.prof_cursor as isize + delta).clamp(0, n as isize - 1) as usize;
        if next == self.prof_cursor {
            return;
        }
        if let Some(g) = self.prof_grid.as_ref().filter(|g| g.dirty()) {
            let msg = format!("`{}` has unsaved edits: w saves them, r reverts", g.name);
            self.set_status(msg, StatusKind::Error);
            return;
        }
        self.prof_cursor = next;
        self.sync_prof_grid();
    }

    fn env_index(&self, name: &str) -> Option<usize> {
        self.envs.iter().position(|e| e.name == name)
    }

    /// `w`: the grid's working copy into the store (the cookie jar as
    /// this tab last knew it stays).
    fn prof_save(&mut self) {
        let Some(g) = self.prof_grid.as_ref() else {
            return;
        };
        let name = g.name.clone();
        if !g.dirty() {
            self.set_status(
                format!("profile {name}: no changes to save"),
                StatusKind::Info,
            );
            return;
        }
        let Some(i) = self.env_index(&name) else {
            self.set_status(format!("profile `{name}` is gone"), StatusKind::Error);
            return;
        };
        let (http, env) = (g.work.http.clone(), g.work.env.clone());
        let before = (self.envs[i].http.clone(), self.envs[i].env.clone());
        self.envs[i].http = http;
        self.envs[i].env = env;
        match self.save_env_edit(i) {
            Ok(copied) => {
                if let Some(g) = self.prof_grid.as_mut() {
                    g.saved = g.work.clone();
                }
                self.set_status(
                    format!(
                        "saved profile {name}{}",
                        kludge_storage::copied_note(&copied)
                    ),
                    StatusKind::Info,
                );
            }
            Err(e) => {
                (self.envs[i].http, self.envs[i].env) = before;
                self.set_status(format!("profile {name} not saved: {e}"), StatusKind::Error);
            }
        }
    }

    fn prof_revert(&mut self) {
        let Some(g) = self.prof_grid.as_mut() else {
            return;
        };
        if !g.dirty() {
            return;
        }
        let saved = g.saved.clone();
        g.replace(saved);
        let name = g.name.clone();
        self.set_status(format!("reverted {name}"), StatusKind::Info);
    }

    pub(crate) fn resolve_path(&self, input: &str) -> Result<PathBuf, String> {
        let t = input.trim();
        if t.is_empty() {
            return Err("no path given".into());
        }
        if let Some(rest) = t.strip_prefix("~/") {
            let home = std::env::var_os("HOME").ok_or("no $HOME for ~/")?;
            return Ok(PathBuf::from(home).join(rest));
        }
        let p = PathBuf::from(t);
        Ok(if p.is_absolute() {
            p
        } else {
            self.ctx.cwd().join(p)
        })
    }

    fn spawn_prof_io(&mut self, job: impl FnOnce() -> ProfIo + Send + 'static) {
        if self.prof_io.is_some() {
            self.set_status("a .env file job is still running".into(), StatusKind::Error);
            return;
        }
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-http-profile-io".into())
            .spawn(move || {
                let _ = tx.send(job());
            });
        match started {
            Ok(_) => self.prof_io = Some(rx),
            Err(e) => self.set_status(format!(".env job: {e}"), StatusKind::Error),
        }
    }

    /// Merge a finished `.env` file job (from `poll`).
    pub(crate) fn drain_prof_io(&mut self) -> bool {
        let Some(rx) = &self.prof_io else {
            return false;
        };
        let done = match rx.try_recv() {
            Ok(d) => d,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.prof_io = None;
                return false;
            }
        };
        self.prof_io = None;
        match done {
            ProfIo::Read { name, path, result } => match result {
                Ok(d) if !d.errors.is_empty() => self.set_status(
                    format!(
                        "not imported: {} has bad lines: {}",
                        path.display(),
                        d.error_summary()
                    ),
                    StatusKind::Error,
                ),
                Ok(d) => match self.prof_grid.as_mut().filter(|g| g.name == name) {
                    Some(g) => {
                        g.offer_import(path.display().to_string(), d);
                        self.take_grid_note();
                    }
                    None => self.set_status(
                        format!("import: `{name}` is no longer open"),
                        StatusKind::Error,
                    ),
                },
                Err(e) => self.set_status(format!("import: {e}"), StatusKind::Error),
            },
            ProfIo::Written {
                path,
                count,
                result,
            } => match result {
                Ok(replaced) => self.set_status(
                    format!(
                        "exported {count} var{} to {}{}",
                        if count == 1 { "" } else { "s" },
                        path.display(),
                        if replaced { " (replaced the file)" } else { "" }
                    ),
                    StatusKind::Info,
                ),
                Err(e) => self.set_status(format!("export: {e}"), StatusKind::Error),
            },
        }
        true
    }

    /// Run what the grid handed back.
    fn grid_outcome(&mut self, out: GridOutcome) {
        match out {
            GridOutcome::Ignored | GridOutcome::Handled => {}
            GridOutcome::Import { path, section } => {
                let Some(name) = self.prof_grid.as_ref().map(|g| g.name.clone()) else {
                    return;
                };
                match self.resolve_path(&path) {
                    Ok(path) => self.spawn_prof_io(move || {
                        let result = std::fs::read_to_string(&path)
                            .map(|t| parse_sections(&t, section))
                            .map_err(|e| format!("{}: {e}", path.display()));
                        ProfIo::Read { name, path, result }
                    }),
                    Err(e) => self.set_status(format!("import: {e}"), StatusKind::Error),
                }
            }
            GridOutcome::Export { path, text, count } => match self.resolve_path(&path) {
                Ok(path) => self.spawn_prof_io(move || {
                    let existed = path.exists();
                    let result = std::fs::write(&path, text)
                        .map(|()| existed)
                        .map_err(|e| format!("{}: {e}", path.display()));
                    ProfIo::Written {
                        path,
                        count,
                        result,
                    }
                }),
                Err(e) => self.set_status(format!("export: {e}"), StatusKind::Error),
            },
            GridOutcome::NewProfile(name) => self.prof_create(EnvProfile::new_seeded(&name)),
            GridOutcome::CloneProfile(name) => {
                let Some(g) = self.prof_grid.as_ref() else {
                    return;
                };
                let mut p = EnvProfile {
                    name: kludge_storage::normalize_profile_name(&name),
                    http: g.work.http.clone(),
                    env: g.work.env.clone(),
                    cookies: Vec::new(),
                };
                p.ensure_cloud_keys();
                self.prof_create(p);
            }
            GridOutcome::DeleteProfile => self.prof_delete(),
        }
    }

    fn prof_create(&mut self, p: EnvProfile) {
        if self.env_index(&p.name).is_some() {
            self.set_status(format!("profile `{}` exists", p.name), StatusKind::Error);
            return;
        }
        let name = p.name.clone();
        self.envs.push(Env::from_profile(p));
        let idx = self.envs.len() - 1;
        if let Err(e) = self.save_env(idx) {
            self.envs.pop();
            self.set_status(format!("create {name}: {e}"), StatusKind::Error);
            return;
        }
        self.prof_grid = None;
        self.prof_cursor = idx;
        self.sync_prof_grid();
        self.set_status(
            format!("created profile {name} | Enter uses it here, s for http only"),
            StatusKind::Info,
        );
    }

    fn prof_delete(&mut self) {
        let Some(name) = self.prof_grid.as_ref().map(|g| g.name.clone()) else {
            return;
        };
        self.env_writes += 1;
        if let Err(e) = self.env_store.remove(&name) {
            self.set_status(format!("delete {name}: {e}"), StatusKind::Error);
            return;
        }
        self.envs.retain(|e| e.name != name);
        self.prof_grid = None;
        self.resolve_active_env();
        self.sync_prof_grid();
        let note = if name == self.env_active {
            " (still the HTTP profile here until s pins another)"
        } else {
            ""
        };
        self.set_status(format!("deleted profile {name}{note}"), StatusKind::Info);
    }

    // -- raw .env mode --------------------------------------------------------

    fn prof_open_raw(&mut self) {
        let Some(g) = self.prof_grid.as_ref() else {
            return;
        };
        let (text, masked) = g.raw_text();
        let line = g.cursor;
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{}.env]", g.name),
            text,
        ));
        buffer.syntax_ext = Some("sh".into());
        buffer.jump_to(line, 0);
        self.prof_raw = Some((buffer, masked));
    }

    /// A key while the raw buffer is open: `:w` / `:wq` / `:x` parse and
    /// save, `q` / `Esc` / `:q` leave a clean buffer, `:q!` discards.
    pub(crate) fn prof_raw_key(&mut self, event: &Event) {
        let Some((mut buffer, masked)) = self.prof_raw.take() else {
            return;
        };
        if let Event::Key(key) = event {
            if key.code == KeyCode::Enter {
                let close = match buffer.command.as_deref().map(str::trim) {
                    Some(":w") | Some(":write") => Some(false),
                    Some(":wq") | Some(":x") => Some(true),
                    _ => None,
                };
                if let Some(close) = close {
                    buffer.command = None;
                    self.prof_raw_save(buffer, masked, close);
                    return;
                }
            }
            if key.code == KeyCode::Char('q')
                && key.modifiers == KeyModifiers::NONE
                && buffer.is_normal_mode()
                && !buffer.has_pending_input()
            {
                if buffer.has_unsaved_changes() {
                    buffer.status = Some((ESC_DIRTY_MSG.into(), BufStatus::Error));
                    self.prof_raw = Some((buffer, masked));
                }
                return;
            }
        }
        match buffer.handle_event_closing_on_esc(event) {
            EditOutcome::Quit { force: true } => {
                self.set_status("raw edits discarded".into(), StatusKind::Info)
            }
            EditOutcome::Quit { force: false } => {
                if buffer.text() != buffer.original_text {
                    self.prof_raw_save(buffer, masked, true);
                }
            }
            _ => self.prof_raw = Some((buffer, masked)),
        }
    }

    fn prof_raw_save(
        &mut self,
        mut buffer: Box<Buffer>,
        masked: HashSet<(Section, String)>,
        close: bool,
    ) {
        let text = buffer.text();
        let Some(g) = self.prof_grid.as_mut() else {
            return;
        };
        match g.apply_raw(&text, &masked) {
            Ok(note) => {
                let changed = g.dirty();
                if changed {
                    self.prof_save();
                    let name = self.prof_grid.as_ref().map(|g| g.name.clone());
                    if let Some(name) = name {
                        self.set_status(format!("saved profile {name}: {note}"), StatusKind::Info);
                    }
                } else {
                    self.set_status(format!("no changes ({note})"), StatusKind::Info);
                }
                if !close {
                    buffer.original_text = text;
                    buffer.dirty = false;
                    buffer.set_status_info("saved");
                    self.prof_raw = Some((buffer, masked));
                }
            }
            Err(msg) => {
                self.set_status(msg.clone(), StatusKind::Error);
                buffer.dirty = true;
                buffer.status = Some((msg, BufStatus::Error));
                self.prof_raw = Some((buffer, masked));
            }
        }
    }

    // -- drawing --------------------------------------------------------------

    /// The Profiles view inside the sidebar's border: the list, then the
    /// selected profile's grid.
    pub(crate) fn render_profiles(&mut self, frame: &mut Frame, area: Rect) {
        // The permanent key footer: one line when the sidebar is wide
        // enough, wrapped at its gaps otherwise.
        let foot = footer_lines(PROFILES_FOOTER, area.width as usize);
        let foot_h = (foot.len() as u16).min(area.height.saturating_sub(1));
        let [area, foot_area] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(foot_h)]).areas(area);
        let dim = Style::default().fg(Color::DarkGray);
        frame.render_widget(
            Paragraph::new(
                foot.into_iter()
                    .map(|l| Line::styled(l, dim))
                    .collect::<Vec<_>>(),
            ),
            foot_area,
        );
        if self.envs.is_empty() {
            let msg = if self.env_ready {
                "(no profiles) | n creates one"
            } else {
                "(loading profiles...)"
            };
            frame.render_widget(
                Paragraph::new(Line::styled(msg, Style::default().fg(Color::DarkGray))),
                area,
            );
            return;
        }
        let list_h = (self.envs.len() as u16).min((area.height / 3).max(1));
        let [list, grid] =
            Layout::vertical([Constraint::Length(list_h), Constraint::Fill(1)]).areas(area);
        let focused = self.focused == Pane::Sidebar;
        let list_focus = focused && self.prof_focus == ProfFocus::List;
        let start = (self.prof_cursor + 1).saturating_sub(list_h as usize);
        let lines: Vec<Line> = self
            .envs
            .iter()
            .enumerate()
            .skip(start)
            .take(list_h as usize)
            .map(|(i, e)| {
                // `*`: pinned as the HTTP profile; `@`: the app profile.
                let pinned = self.http_override.as_deref() == Some(e.name.as_str());
                let http = if pinned { "*" } else { " " };
                let app = if e.name == self.app_profile { "@" } else { " " };
                let w = area.width as usize;
                let counts = format!("{}h {}e", e.http.len(), e.env.len());
                let name_w = w.saturating_sub(counts.len() + 5).max(1);
                let name = kludge_tab_api::profile_grid::clip_to(&e.name, name_w);
                let text = format!("{http}{app} {name:<name_w$} {counts} ");
                let style = if i == self.prof_cursor && list_focus {
                    Style::default()
                        .bg(Color::LightMagenta)
                        .fg(Color::Black)
                        .bold()
                } else if i == self.prof_cursor {
                    Style::default().bg(Color::DarkGray).fg(Color::Gray)
                } else if e.name == self.env_active {
                    Style::default().fg(Color::LightYellow)
                } else {
                    Style::default()
                };
                Line::styled(text, style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), list);
        let view = GridView {
            focused: focused && self.prof_focus == ProfFocus::Grid,
            active: false,
        };
        let active = self.env_active.clone();
        if let Some(g) = self.prof_grid.as_mut() {
            let view = GridView {
                active: g.name == active,
                ..view
            };
            g.render(frame, grid, view);
        }
    }
}
