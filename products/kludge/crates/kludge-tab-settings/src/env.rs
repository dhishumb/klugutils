//! The Profiles branch: one `EnvStore` profile at a time in the shared
//! [`ProfileGrid`] (`kludge_tab_api::profile_grid` - the HTTP tab's
//! sidebar uses the same one), plus what only this tab does around it:
//! the raw `.env` buffer (`R`), history (`u`), `s` to make the profile
//! this session's active one, `c` to copy vars into another profile, and
//! the store / file work the grid hands back (`w`, `I`, `E`, `n`, `C`,
//! `D`) - all on `io` worker threads.
//!
//! Secrets: the grid masks them (`********` until `v`); raw mode and
//! history mask them too; status lines name keys, never values.

use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::{Buffer, ESC_DIRTY_MSG, EditOutcome, StatusKind};
use kludge_storage::{
    EnvProfile, EnvVar, HistoryEntry, Section, parse_sections, to_sectioned_dotenv,
};
use kludge_tab_api::{GridOutcome, GridView, ProfileGrid, TabAction};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use crate::{ConfirmKind, Focus, HistRow, Mode, SettingsTab, diff_counts, diff_preview, io, popup};

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

impl SettingsTab {
    /// Open profile `name` (read on the next `poll`).
    pub(crate) fn open_env(&mut self, name: &str) {
        self.loaded = None;
        self.want_env = Some(name.to_string());
        if let Some(i) = self
            .tree
            .iter()
            .position(|n| *n == crate::Node::Env(name.to_string()))
        {
            self.tree_cursor = i;
        }
    }

    /// Re-read the open profile when another writer moved the store and
    /// nothing here would be lost (called from `poll`).
    pub(crate) fn env_follow_store(&mut self) {
        let Some(d) = &self.env else { return };
        if kludge_storage::env_generation() == self.env_gen
            || self.want_env.is_some()
            || self.in_flight > 0
            || d.dirty()
            || d.has_popup()
            || !matches!(self.mode, Mode::Grid)
        {
            return;
        }
        self.want_env = Some(d.name.clone());
    }

    /// Merge an env-store result (from `merge`).
    pub(crate) fn merge_env(&mut self, done: io::Done) {
        match done {
            io::Done::EnvOpened {
                name,
                profile,
                names,
            } => {
                self.rebuild_tree(None, Some(names));
                let profile = match profile {
                    Ok(Some(p)) => p,
                    Ok(None) => {
                        if self.env.as_ref().is_some_and(|d| d.name == name) {
                            self.env = None;
                        }
                        self.set_error(format!("no profile `{name}`"));
                        return;
                    }
                    Err(e) => {
                        self.set_error(format!("profile {name}: {e}"));
                        return;
                    }
                };
                if let Some(d) = self.env.as_mut().filter(|d| d.name == name) {
                    if profile.same_vars(&d.saved) {
                        // Nothing new (our own save coming back).
                        d.saved.cookies = profile.cookies.clone();
                        d.work.cookies = profile.cookies;
                        return;
                    }
                    if d.dirty() {
                        self.set_status(format!(
                            "profile `{name}` changed elsewhere; w here would overwrite it"
                        ));
                        return;
                    }
                    d.replace(profile);
                    return;
                }
                self.loaded = None;
                self.env = Some(ProfileGrid::new(profile));
                if let Some(i) = self
                    .tree
                    .iter()
                    .position(|n| *n == crate::Node::Env(name.clone()))
                {
                    self.tree_cursor = i;
                }
            }
            io::Done::EnvSaved {
                profile,
                note,
                result,
            } => match result {
                Ok(copied) => {
                    if let Some(d) = self.env.as_mut().filter(|d| d.name == profile.name) {
                        d.saved = profile.clone();
                    }
                    let mut msg = if note.is_empty() {
                        format!("saved profile {}", profile.name)
                    } else {
                        format!("saved profile {}: {note}", profile.name)
                    };
                    msg.push_str(&kludge_storage::copied_note(&copied));
                    self.set_status(msg);
                }
                Err(e) => self.set_error(format!("profile {} not saved: {e}", profile.name)),
            },
            io::Done::EnvHistory { name, result } => match result {
                Ok(entries) => {
                    let Some(d) = self.env.as_ref().filter(|d| d.name == name) else {
                        return;
                    };
                    let none = HashSet::new();
                    let current = d.work.masked_dotenv(&none).0;
                    let rows: Vec<HistRow> = entries
                        .into_iter()
                        .map(|e| {
                            let text = e.profile.masked_dotenv(&none).0;
                            let (add, del) = diff_counts(&current, &text);
                            HistRow {
                                entry: HistoryEntry {
                                    id: e.id,
                                    saved_ms: e.saved_ms,
                                    text,
                                },
                                add,
                                del,
                            }
                        })
                        .collect();
                    let preview = rows
                        .first()
                        .map(|r| diff_preview(&current, &r.entry.text))
                        .unwrap_or_default();
                    if rows.is_empty() {
                        self.set_status(format!("profile `{name}` has no history yet"));
                    }
                    self.mode = Mode::History {
                        rows,
                        cursor: 0,
                        preview,
                    };
                }
                Err(e) => self.set_error(format!("history: {e}")),
            },
            io::Done::EnvRestored { name, result } => match result {
                Ok(p) => {
                    if let Some(d) = self.env.as_mut().filter(|d| d.name == name) {
                        d.replace(p);
                    }
                    self.mode = Mode::Grid;
                    self.set_status(format!("restored profile {name}"));
                }
                Err(e) => self.set_error(format!("restore failed: {e}")),
            },
            io::Done::EnvCopied {
                target,
                count,
                result,
            } => match result {
                Ok(c) => self.set_status(format!(
                    "copied {} to {target}: added {}, replaced {}",
                    plural(count, "var"),
                    c.added,
                    c.replaced
                )),
                Err(e) => self.set_error(format!("copy to {target}: {e}")),
            },
            io::Done::EnvCreated {
                name,
                result,
                names,
            } => {
                self.rebuild_tree(None, Some(names));
                match result {
                    Ok(()) => {
                        self.open_env(&name);
                        self.set_status(format!("created profile {name} | s uses it here"));
                    }
                    Err(e) => self.set_error(e),
                }
            }
            io::Done::EnvRemoved {
                name,
                result,
                names,
            } => {
                self.rebuild_tree(None, Some(names.clone()));
                match result {
                    Ok(()) => {
                        if self.env.as_ref().is_some_and(|d| d.name == name) {
                            self.env = None;
                        }
                        let note = if name == self.env_active {
                            " (still active here until s picks another)"
                        } else {
                            ""
                        };
                        self.set_status(format!("deleted profile {name}{note}"));
                        if let Some(next) = names.first() {
                            let next = next.clone();
                            self.open_env(&next);
                        }
                    }
                    Err(e) => self.set_error(format!("delete {name}: {e}")),
                }
            }
            io::Done::EnvFileRead { path, result } => match result {
                Ok(d) if !d.errors.is_empty() => self.set_error(format!(
                    "not imported: {} has bad lines: {}",
                    path.display(),
                    d.error_summary()
                )),
                Ok(d) => {
                    if let Some(g) = self.env.as_mut() {
                        g.offer_import(path.display().to_string(), d);
                        self.take_grid_note();
                    }
                }
                Err(e) => self.set_error(format!("import: {e}")),
            },
            io::Done::EnvFileWritten {
                path,
                count,
                result,
            } => match result {
                Ok(replaced) => self.set_status(format!(
                    "exported {} to {}{}",
                    plural(count, "var"),
                    path.display(),
                    if replaced { " (replaced the file)" } else { "" }
                )),
                Err(e) => self.set_error(format!("export: {e}")),
            },
            _ => {}
        }
    }

    fn resolve_path(&self, input: &str) -> Result<PathBuf, String> {
        let t = input.trim();
        if t.is_empty() {
            return Err("no path given".into());
        }
        if let Some(rest) = t.strip_prefix("~/") {
            let home = std::env::var_os("HOME").ok_or("no $HOME for ~/")?;
            return Ok(PathBuf::from(home).join(rest));
        }
        let p = PathBuf::from(t);
        if p.is_absolute() {
            return Ok(p);
        }
        match &self.cwd {
            Some(c) => Ok(c.join(p)),
            None => Err("give an absolute path".into()),
        }
    }

    pub(crate) fn take_grid_note(&mut self) {
        if let Some((msg, err)) = self.env.as_mut().and_then(ProfileGrid::take_note) {
            self.status = Some((msg, err));
        }
    }

    // -- keys ---------------------------------------------------------------

    /// A key with a profile open. `tree`: the tree has focus, so only the
    /// profile-level keys apply.
    pub(crate) fn env_key(&mut self, key: KeyEvent, tree: bool) {
        let Some(name) = self.env.as_ref().map(|d| d.name.clone()) else {
            return;
        };
        let to_grid = !tree || matches!(key.code, KeyCode::Char('I' | 'E' | 'C' | 'n' | 'D'));
        if to_grid {
            let Some(g) = self.env.as_mut() else { return };
            let out = g.handle_key(key, self.clip.as_mut());
            self.take_grid_note();
            if out != GridOutcome::Ignored {
                self.grid_outcome(out);
                return;
            }
        }
        match key.code {
            KeyCode::Char('h') | KeyCode::Left if !tree => {
                if let Some(d) = self.env.as_mut() {
                    d.clear_anchor();
                }
                self.focus = Focus::Tree;
            }
            KeyCode::Char('c') if !tree => self.env_start_copy(),
            KeyCode::Char('Y') => self.env_yank_all(),
            KeyCode::Char('P') => self.env_start_replace(),
            KeyCode::Char('w') => self.env_save(),
            KeyCode::Char('R') => self.env_open_raw(),
            KeyCode::Char('u') => self.run(io::Job::EnvHistory { name }),
            KeyCode::Char('s') => {
                self.set_active_asked = true;
                self.pending = Some(TabAction::SetProfile(name.clone()));
                self.set_status(format!("profile:{name} is active in this session"));
            }
            _ => {}
        }
    }

    /// Run what the grid handed back.
    fn grid_outcome(&mut self, out: GridOutcome) {
        match out {
            GridOutcome::Ignored | GridOutcome::Handled => {}
            GridOutcome::Import { path, section } => match self.resolve_path(&path) {
                Ok(path) => self.run(io::Job::EnvReadFile { path, section }),
                Err(e) => self.set_error(format!("import: {e}")),
            },
            GridOutcome::Export { path, text, count } => match self.resolve_path(&path) {
                Ok(path) => self.run(io::Job::EnvWriteFile { path, text, count }),
                Err(e) => self.set_error(format!("export: {e}")),
            },
            GridOutcome::NewProfile(name) => self.run(io::Job::EnvCreate {
                profile: EnvProfile::new_seeded(&name),
            }),
            GridOutcome::CloneProfile(name) => {
                let Some(d) = &self.env else { return };
                let mut profile = EnvProfile {
                    name: kludge_storage::normalize_profile_name(&name),
                    http: d.work.http.clone(),
                    env: d.work.env.clone(),
                    cookies: Vec::new(),
                };
                profile.ensure_cloud_keys();
                self.run(io::Job::EnvCreate { profile });
            }
            GridOutcome::DeleteProfile => {
                if let Some(name) = self.env.as_ref().map(|d| d.name.clone()) {
                    self.run(io::Job::EnvRemove { name });
                }
            }
        }
    }

    /// `Y`: the whole profile (the working copy) as `.env` text under
    /// `# [http]` / `# [env]` markers, secrets with their real values -
    /// the status line says so, never shows one.
    fn env_yank_all(&mut self) {
        let Some(d) = &self.env else { return };
        let text = to_sectioned_dotenv(&d.work.http, &d.work.env);
        let secrets = d
            .work
            .http
            .iter()
            .chain(d.work.env.iter())
            .filter(|v| v.secret)
            .count();
        let msg = format!(
            "yanked profile {} (http {}, env {}{})",
            d.name,
            d.work.http.len(),
            d.work.env.len(),
            if secrets > 0 {
                format!(", {secrets} secret(s) with real values")
            } else {
                String::new()
            }
        );
        match self.clip.set(&text) {
            Ok(()) => self.set_status(msg),
            Err(e) => self.set_error(format!("clipboard: {e}")),
        }
    }

    /// `P`: the clipboard's `.env` text (markers split it; lines before
    /// any go to `env`) replaces both parts. Every line must parse; the
    /// confirm shows the counts.
    fn env_start_replace(&mut self) {
        let Some(d) = &self.env else { return };
        let text = match self.clip.get() {
            Ok(t) => t,
            Err(e) => {
                self.set_error(format!("clipboard: {e}"));
                return;
            }
        };
        let parsed = parse_sections(&text, Section::Env);
        if !parsed.errors.is_empty() {
            self.set_error(format!("P: not replaced: {}", parsed.error_summary()));
            return;
        }
        let mut next = d.work.clone();
        let c = next.replace_from_sections(&parsed, &HashSet::new());
        if next.same_vars(&d.work) {
            self.set_status(format!("P: the clipboard is profile {} already", d.name));
            return;
        }
        let msg = format!(
            "replace profile {} from the clipboard: http {}, env {} (added {}, changed {}, unchanged {}, removed {})?{} y/n",
            d.name,
            next.http.len(),
            next.env.len(),
            c.added,
            c.changed,
            c.unchanged,
            c.removed,
            if d.dirty() {
                " Unsaved edits are dropped."
            } else {
                ""
            }
        );
        self.mode = Mode::Confirm {
            kind: ConfirmKind::ReplaceEnv(text),
            msg,
        };
    }

    /// The confirmed `P`: apply and save at once (history kept).
    pub(crate) fn env_replace(&mut self, text: String) {
        let Some(d) = self.env.as_mut() else { return };
        match d.apply_raw(&text, &HashSet::new()) {
            Ok(note) => {
                let profile = d.work.clone();
                self.set_status(format!("saving profile {}: {note}...", profile.name));
                self.run(io::Job::EnvSave { profile, note });
            }
            Err(e) => self.set_error(e),
        }
    }

    fn env_start_copy(&mut self) {
        let Some(d) = &self.env else { return };
        let vars = d.selected_vars();
        if vars.is_empty() {
            self.set_status("c: no vars to copy");
            return;
        }
        let names: Vec<String> = self
            .env_names
            .iter()
            .filter(|n| **n != d.name)
            .cloned()
            .collect();
        if names.is_empty() {
            self.set_error("c: no other profile | n creates one");
            return;
        }
        self.mode = Mode::EnvPick {
            vars,
            names,
            cursor: 0,
        };
    }

    pub(crate) fn env_pick_key(
        &mut self,
        vars: Vec<(Section, EnvVar)>,
        names: Vec<String>,
        mut cursor: usize,
        key: KeyEvent,
    ) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.set_status("copy cancelled"),
            KeyCode::Char('j') | KeyCode::Down => {
                cursor = (cursor + 1).min(names.len().saturating_sub(1));
                self.mode = Mode::EnvPick {
                    vars,
                    names,
                    cursor,
                };
            }
            KeyCode::Char('k') | KeyCode::Up => {
                cursor = cursor.saturating_sub(1);
                self.mode = Mode::EnvPick {
                    vars,
                    names,
                    cursor,
                };
            }
            KeyCode::Enter => {
                let Some(target) = names.get(cursor).cloned() else {
                    return;
                };
                if let Some(d) = self.env.as_mut() {
                    d.clear_anchor();
                }
                self.set_status(format!("copying to {target}..."));
                self.run(io::Job::EnvCopy { target, vars });
            }
            _ => {
                self.mode = Mode::EnvPick {
                    vars,
                    names,
                    cursor,
                }
            }
        }
    }

    fn env_save(&mut self) {
        let Some(d) = &self.env else { return };
        if !d.dirty() {
            self.set_status(format!("profile {}: no changes to save", d.name));
            return;
        }
        let profile = d.work.clone();
        self.set_status(format!("saving profile {}...", profile.name));
        self.run(io::Job::EnvSave {
            profile,
            note: String::new(),
        });
    }

    pub(crate) fn env_restore(&mut self, id: String) {
        let Some(d) = &self.env else { return };
        if d.dirty() {
            self.set_error("unsaved edits - w to save them first");
            return;
        }
        let name = d.name.clone();
        self.set_status(format!("restoring profile {name}..."));
        self.run(io::Job::EnvRestore { name, id });
    }

    // -- raw .env mode --------------------------------------------------------

    fn env_open_raw(&mut self) {
        let Some(d) = &self.env else { return };
        let (text, masked) = d.raw_text();
        // The cursor's row: header rows count as the marker lines.
        let line = d.cursor;
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{}.env]", d.name),
            text,
        ));
        buffer.syntax_ext = Some("sh".into());
        buffer.jump_to(line, 0);
        self.mode = Mode::EnvRaw { buffer, masked };
    }

    pub(crate) fn env_raw_key(
        &mut self,
        mut buffer: Box<Buffer>,
        masked: HashSet<(Section, String)>,
        event: &Event,
    ) {
        if let Event::Key(key) = event {
            if key.code == KeyCode::Enter {
                let close = match buffer.command.as_deref().map(str::trim) {
                    Some(":w") | Some(":write") => Some(false),
                    Some(":wq") | Some(":x") => Some(true),
                    _ => None,
                };
                if let Some(close) = close {
                    buffer.command = None;
                    self.env_raw_save(buffer, masked, close);
                    return;
                }
            }
            if key.code == KeyCode::Char('q')
                && key.modifiers == KeyModifiers::NONE
                && buffer.is_normal_mode()
                && !buffer.has_pending_input()
            {
                if buffer.has_unsaved_changes() {
                    buffer.status = Some((ESC_DIRTY_MSG.into(), StatusKind::Error));
                    self.mode = Mode::EnvRaw { buffer, masked };
                }
                return;
            }
        }
        match buffer.handle_event_closing_on_esc(event) {
            EditOutcome::Quit { force: true } => self.set_status("raw edits discarded"),
            EditOutcome::Quit { force: false } => {
                if buffer.text() != buffer.original_text {
                    self.env_raw_save(buffer, masked, true);
                }
            }
            _ => self.mode = Mode::EnvRaw { buffer, masked },
        }
    }

    /// `:w` in raw mode: every line must parse (a bad one is reported by
    /// number and nothing is saved); a still-masked secret keeps its
    /// stored value; lines before any `# [http]` / `# [env]` marker go
    /// to `env`.
    fn env_raw_save(
        &mut self,
        mut buffer: Box<Buffer>,
        masked: HashSet<(Section, String)>,
        close: bool,
    ) {
        let text = buffer.text();
        let Some(d) = self.env.as_mut() else { return };
        let note = match d.apply_raw(&text, &masked) {
            Ok(n) => n,
            Err(msg) => {
                self.set_error(msg.clone());
                buffer.dirty = true;
                buffer.status = Some((msg, StatusKind::Error));
                self.mode = Mode::EnvRaw { buffer, masked };
                return;
            }
        };
        let next = d.work.clone();
        if next.same_vars(&d.saved) {
            self.set_status(format!("profile {}: no changes ({note})", next.name));
        } else {
            self.set_status(format!("saving profile {}: {note}...", next.name));
            self.run(io::Job::EnvSave {
                profile: next,
                note,
            });
        }
        if !close {
            buffer.original_text = text;
            buffer.dirty = false;
            buffer.set_status_info("saved");
            self.mode = Mode::EnvRaw { buffer, masked };
        }
    }

    // -- rendering ------------------------------------------------------------

    pub(crate) fn render_env_grid(&mut self, frame: &mut Frame, area: Rect) {
        let view = GridView {
            focused: self.focus == Focus::Grid,
            active: self.env.as_ref().is_some_and(|d| d.name == self.env_active),
        };
        if let Some(g) = self.env.as_mut() {
            g.render(frame, area, view);
        }
    }

    pub(crate) fn render_env_pick(
        &self,
        frame: &mut Frame,
        area: Rect,
        vars: &[(Section, EnvVar)],
        names: &[String],
        cursor: usize,
    ) {
        let r = popup(area, 60, names.len() as u16 + 3);
        kludge_tab_api::overlay::clear(frame, r);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " copy {} (same part) to | Enter copy, Esc cancel ",
                plural(vars.len(), "var")
            ))
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(r);
        frame.render_widget(block, r);
        let lines: Vec<Line> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let style = if i == cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::styled(format!("  {n}"), style)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
