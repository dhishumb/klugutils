//! The Environments branch: one `EnvStore` profile at a time as a grid of
//! `KEY  value  [secret]` rows, a raw `.env` buffer, `.env` import /
//! export, history, and `s` to make it this session's active profile.
//!
//! Edits in the grid (add, edit, delete, paste, secret flags, import)
//! change the working copy; `w` saves it. Raw mode's `:w` saves at once.
//! `c` / `C` / `n` / `D` write other rows and go to the store directly.
//!
//! Secrets: drawn as `********` everywhere this tab draws (grid, raw
//! buffer, history diff, prompts for secret keys) until `v` reveals
//! them in this view; status lines name keys, never values. `y` copies
//! the real value.

use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_buffer::{Buffer, ESC_DIRTY_MSG, EditOutcome, StatusKind};
use kludge_storage::{
    EnvProfile, EnvVar, HistoryEntry, MASK, MergeCounts, is_secret_key, is_valid_key,
    is_valid_profile_name, parse_dotenv, to_dotenv,
};
use kludge_tab_api::TabAction;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::{
    ConfirmKind, Focus, HistRow, Mode, PromptKind, SettingsTab, clip_to, diff_counts, diff_preview,
    io, popup,
};

/// The open profile.
pub(crate) struct EnvDoc {
    pub(crate) name: String,
    /// As stored.
    pub(crate) saved: EnvProfile,
    /// The working copy the grid edits; `w` saves it.
    pub(crate) work: EnvProfile,
    /// Secrets shown in clear in this view (`v`).
    pub(crate) revealed: HashSet<String>,
    pub(crate) cursor: usize,
    pub(crate) scroll: usize,
    /// `V`: the other end of the selected range.
    pub(crate) anchor: Option<usize>,
    /// `s` was pressed here; the next `env_changed` reports it.
    pub(crate) set_active_asked: bool,
}

impl EnvDoc {
    fn new(p: EnvProfile) -> Self {
        Self {
            name: p.name.clone(),
            saved: p.clone(),
            work: p,
            revealed: HashSet::new(),
            cursor: 0,
            scroll: 0,
            anchor: None,
            set_active_asked: false,
        }
    }

    /// The working copy's vars differ from the stored ones.
    pub(crate) fn dirty(&self) -> bool {
        self.work.vars != self.saved.vars
    }

    fn clamp(&mut self) {
        self.cursor = self.cursor.min(self.work.vars.len().saturating_sub(1));
        if let Some(a) = self.anchor {
            self.anchor = Some(a.min(self.work.vars.len().saturating_sub(1)));
        }
    }

    /// The selected rows: the `V` range, else the cursor's row.
    fn range(&self) -> std::ops::RangeInclusive<usize> {
        match self.anchor {
            Some(a) => a.min(self.cursor)..=a.max(self.cursor),
            None => self.cursor..=self.cursor,
        }
    }

    fn selected(&self) -> Vec<EnvVar> {
        if self.work.vars.is_empty() {
            return Vec::new();
        }
        self.range()
            .filter_map(|i| self.work.vars.get(i).cloned())
            .collect()
    }

    fn current(&self) -> Option<&EnvVar> {
        self.work.vars.get(self.cursor)
    }

    fn hidden(&self, v: &EnvVar) -> bool {
        v.secret && !self.revealed.contains(&v.key)
    }
}

/// Prompts of the Environments branch.
pub(crate) enum EnvPrompt {
    AddKey,
    AddValue { key: String },
    Import,
    Export,
    Clone,
    New,
}

/// Confirmations of the Environments branch.
pub(crate) enum EnvConfirm {
    Delete(Vec<String>),
    DeleteProfile(String),
    Import {
        path: PathBuf,
        pairs: Vec<(String, String)>,
    },
}

/// The popup title for a prompt.
pub(crate) fn prompt_label(p: &EnvPrompt) -> String {
    match p {
        EnvPrompt::AddKey => " new var: KEY ".into(),
        EnvPrompt::AddValue { key } if is_secret_key(key) => {
            format!(" value for {key} (secret: typed hidden) ")
        }
        EnvPrompt::AddValue { key } => format!(" value for {key} "),
        EnvPrompt::Import => " import a .env file: path ".into(),
        EnvPrompt::Export => " export to a .env file: path ".into(),
        EnvPrompt::Clone => " clone the profile as: name ".into(),
        EnvPrompt::New => " new profile: name ".into(),
    }
}

/// The prompt's input is a secret value: draw it as `*`s.
pub(crate) fn prompt_hides_input(p: &EnvPrompt) -> bool {
    matches!(p, EnvPrompt::AddValue { key } if is_secret_key(key))
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

fn key_list(keys: &[String]) -> String {
    let mut s = keys.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
    if keys.len() > 4 {
        s.push_str(&format!(" and {} more", keys.len() - 4));
    }
    s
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
            || !matches!(self.mode, Mode::Grid)
        {
            return;
        }
        self.want_env = Some(d.name.clone());
    }

    fn env_doc(&mut self) -> Option<&mut EnvDoc> {
        self.env.as_mut()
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
                        self.set_error(format!("no environment profile `{name}`"));
                        return;
                    }
                    Err(e) => {
                        self.set_error(format!("env {name}: {e}"));
                        return;
                    }
                };
                if let Some(d) = self.env.as_mut().filter(|d| d.name == name) {
                    if profile.vars == d.saved.vars {
                        // Nothing new (our own save coming back).
                        d.saved.cookies = profile.cookies.clone();
                        d.work.cookies = profile.cookies;
                        return;
                    }
                    if d.dirty() {
                        self.set_status(format!(
                            "env `{name}` changed elsewhere; w here would overwrite it"
                        ));
                        return;
                    }
                    d.saved = profile.clone();
                    d.work = profile;
                    d.clamp();
                    return;
                }
                self.loaded = None;
                self.env = Some(EnvDoc::new(profile));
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
                Ok(()) => {
                    if let Some(d) = self.env.as_mut().filter(|d| d.name == profile.name) {
                        d.saved = profile.clone();
                    }
                    let msg = if note.is_empty() {
                        format!("saved env {}", profile.name)
                    } else {
                        format!("saved env {}: {note}", profile.name)
                    };
                    self.set_status(msg);
                }
                Err(e) => self.set_error(format!("env {} not saved: {e}", profile.name)),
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
                        self.set_status(format!("env `{name}` has no history yet"));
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
                        d.saved = p.clone();
                        d.work = p;
                        d.clamp();
                    }
                    self.mode = Mode::Grid;
                    self.set_status(format!("restored env {name}"));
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
                        self.set_status(format!("created env {name} | s uses it here"));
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
                        self.set_status(format!("deleted env {name}{note}"));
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
                Ok(d) if d.pairs.is_empty() => {
                    self.set_status(format!("{}: no KEY=value lines", path.display()))
                }
                Ok(d) => {
                    let Some(doc) = &self.env else { return };
                    let mut probe = doc.work.clone();
                    let c = probe.merge_pairs(&d.pairs);
                    let msg = format!(
                        "import {} into {}: added {}, replaced {}, unchanged {} (from {})?",
                        plural(d.pairs.len(), "var"),
                        doc.name,
                        c.added,
                        c.replaced,
                        c.unchanged,
                        path.display()
                    );
                    self.mode = Mode::Confirm {
                        kind: ConfirmKind::Env(EnvConfirm::Import {
                            path,
                            pairs: d.pairs,
                        }),
                        msg,
                    };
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

    // -- keys ---------------------------------------------------------------

    /// A key in the grid with a profile open. `tree`: the tree has focus,
    /// so only the profile-level keys apply.
    pub(crate) fn env_key(&mut self, key: KeyEvent, tree: bool) {
        let n = self.env.as_ref().map_or(0, |d| d.work.vars.len());
        if !tree {
            let handled = match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.env_move(1, n);
                    true
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.env_move(-1, n);
                    true
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.env_move(-(n as isize), n);
                    true
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.env_move(n as isize, n);
                    true
                }
                KeyCode::PageDown => {
                    self.env_move(10, n);
                    true
                }
                KeyCode::PageUp => {
                    self.env_move(-10, n);
                    true
                }
                KeyCode::Char('h') | KeyCode::Left => {
                    if let Some(d) = self.env_doc() {
                        d.anchor = None;
                    }
                    self.focus = Focus::Tree;
                    true
                }
                KeyCode::Esc => {
                    if let Some(d) = self.env_doc() {
                        d.anchor = None;
                    }
                    true
                }
                KeyCode::Char('V') => {
                    if let Some(d) = self.env_doc()
                        && !d.work.vars.is_empty()
                    {
                        d.anchor = match d.anchor {
                            Some(_) => None,
                            None => Some(d.cursor),
                        };
                    }
                    true
                }
                KeyCode::Enter => {
                    self.env_start_edit();
                    true
                }
                KeyCode::Char('a') => {
                    self.env_prompt(EnvPrompt::AddKey, String::new());
                    true
                }
                KeyCode::Char('d') => {
                    self.env_start_delete();
                    true
                }
                KeyCode::Char('y') => {
                    self.env_yank();
                    true
                }
                KeyCode::Char('p') => {
                    self.env_paste();
                    true
                }
                KeyCode::Char('S') => {
                    self.env_toggle_secret();
                    true
                }
                KeyCode::Char('v') => {
                    self.env_toggle_reveal();
                    true
                }
                KeyCode::Char('c') => {
                    self.env_start_copy();
                    true
                }
                _ => false,
            };
            if handled {
                return;
            }
        }
        let name = match &self.env {
            Some(d) => d.name.clone(),
            None => return,
        };
        match key.code {
            KeyCode::Char('w') => self.env_save(),
            KeyCode::Char('R') => self.env_open_raw(),
            KeyCode::Char('u') => self.run(io::Job::EnvHistory { name }),
            KeyCode::Char('s') => {
                if let Some(d) = self.env_doc() {
                    d.set_active_asked = true;
                }
                self.pending = Some(TabAction::SetEnv(name.clone()));
                self.set_status(format!("env:{name} is active in this session"));
            }
            KeyCode::Char('I') => self.env_prompt(EnvPrompt::Import, String::new()),
            KeyCode::Char('E') => self.env_prompt(EnvPrompt::Export, format!("{name}.env")),
            KeyCode::Char('C') => self.env_prompt(EnvPrompt::Clone, format!("{name}-copy")),
            KeyCode::Char('n') => self.env_prompt(EnvPrompt::New, String::new()),
            KeyCode::Char('D') => {
                self.mode = Mode::Confirm {
                    msg: format!("delete environment profile `{name}` (history keeps it)?"),
                    kind: ConfirmKind::Env(EnvConfirm::DeleteProfile(name)),
                }
            }
            _ => {}
        }
    }

    fn env_move(&mut self, delta: isize, n: usize) {
        if let Some(d) = self.env_doc()
            && n > 0
        {
            d.cursor = (d.cursor as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }

    fn env_prompt(&mut self, p: EnvPrompt, input: String) {
        self.mode = Mode::Prompt {
            kind: PromptKind::Env(p),
            input,
        };
    }

    fn env_start_edit(&mut self) {
        let Some(d) = &self.env else { return };
        let Some(v) = d.current().cloned() else {
            self.set_status("no vars yet | a adds one, p pastes .env lines");
            return;
        };
        let hidden = d.hidden(&v);
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{}]", v.key),
            if hidden {
                String::new()
            } else {
                v.value.clone()
            },
        ));
        buffer.jump_to(0, usize::MAX);
        if hidden {
            // Start typing at once: there is nothing to see or keep.
            buffer.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::Char('i'),
                KeyModifiers::NONE,
            )));
        }
        self.mode = Mode::EnvEdit {
            key: v.key,
            hidden,
            buffer,
        };
    }

    pub(crate) fn env_edit_key(
        &mut self,
        key: String,
        hidden: bool,
        mut buffer: Box<Buffer>,
        ev: KeyEvent,
    ) {
        let apply = |this: &mut Self, text: String| {
            let value = text.lines().next().unwrap_or("").to_string();
            if hidden && value.is_empty() {
                this.set_status(format!("{key} kept"));
                return;
            }
            if let Some(d) = this.env_doc() {
                d.work.set(&key, &value);
            }
            this.set_status(format!("{key} set | w to save"));
        };
        if ev.code == KeyCode::Enter && buffer.command.is_none() {
            apply(self, buffer.text());
            return;
        }
        match buffer.handle_event_closing_on_esc(&Event::Key(ev)) {
            EditOutcome::Quit { force: true } => self.set_status("edit cancelled"),
            EditOutcome::Quit { force: false } => {
                if buffer.text() != buffer.original_text {
                    apply(self, buffer.text());
                } else if hidden {
                    self.set_status(format!("{key} kept"));
                }
            }
            _ => {
                self.mode = Mode::EnvEdit {
                    key,
                    hidden,
                    buffer,
                }
            }
        }
    }

    fn env_start_delete(&mut self) {
        let Some(d) = &self.env else { return };
        let keys: Vec<String> = d.selected().into_iter().map(|v| v.key).collect();
        if keys.is_empty() {
            return;
        }
        let msg = if keys.len() == 1 {
            format!("delete `{}`?", keys[0])
        } else {
            format!(
                "delete {} ({})?",
                plural(keys.len(), "var"),
                key_list(&keys)
            )
        };
        self.mode = Mode::Confirm {
            kind: ConfirmKind::Env(EnvConfirm::Delete(keys)),
            msg,
        };
    }

    fn env_yank(&mut self) {
        let Some(d) = &self.env else { return };
        let vars = d.selected();
        let ranged = d.anchor.is_some();
        if vars.is_empty() {
            return;
        }
        let (text, what) = if ranged {
            (
                to_dotenv(&vars),
                format!("{} as .env lines", plural(vars.len(), "var")),
            )
        } else {
            (
                vars[0].value.clone(),
                format!("the value of {}", vars[0].key),
            )
        };
        match self.clip.set(&text) {
            Ok(()) => {
                if let Some(d) = self.env_doc() {
                    d.anchor = None;
                }
                self.set_status(format!("yanked {what}"));
            }
            Err(e) => self.set_error(format!("clipboard: {e}")),
        }
    }

    fn env_paste(&mut self) {
        let text = match self.clip.get() {
            Ok(t) => t,
            Err(e) => {
                self.set_error(format!("clipboard: {e}"));
                return;
            }
        };
        let body = text.trim_end_matches(['\n', '\r']);
        if body.lines().count() <= 1 {
            let Some(key) = self
                .env
                .as_ref()
                .and_then(|d| d.current())
                .map(|v| v.key.clone())
            else {
                self.set_error("p: no var to paste into | a adds one");
                return;
            };
            if let Some(d) = self.env_doc() {
                d.work.set(&key, body);
            }
            self.set_status(format!("pasted into {key} | w to save"));
            return;
        }
        let parsed = parse_dotenv(body);
        if !parsed.errors.is_empty() {
            self.set_error(format!("not pasted: {}", parsed.error_summary()));
            return;
        }
        let Some(d) = self.env_doc() else { return };
        let c = d.work.merge_pairs(&parsed.pairs);
        self.set_status(format!(
            "added {}, replaced {} | w to save",
            c.added, c.replaced
        ));
    }

    fn env_toggle_secret(&mut self) {
        let Some(d) = self.env_doc() else { return };
        let range = d.range();
        if d.work.vars.is_empty() {
            return;
        }
        let any_plain = range
            .clone()
            .filter_map(|i| d.work.vars.get(i))
            .any(|v| !v.secret);
        let mut n = 0;
        for i in range {
            if let Some(v) = d.work.vars.get_mut(i) {
                v.secret = any_plain;
                n += 1;
            }
        }
        d.anchor = None;
        let what = if any_plain { "secret" } else { "not secret" };
        self.set_status(format!("{} marked {what} | w to save", plural(n, "var")));
    }

    fn env_toggle_reveal(&mut self) {
        let Some(d) = self.env_doc() else { return };
        let secrets: Vec<String> = d
            .selected()
            .into_iter()
            .filter(|v| v.secret)
            .map(|v| v.key)
            .collect();
        d.anchor = None;
        if secrets.is_empty() {
            self.set_status("v: nothing secret here");
            return;
        }
        let reveal = secrets.iter().any(|k| !d.revealed.contains(k));
        for k in &secrets {
            if reveal {
                d.revealed.insert(k.clone());
            } else {
                d.revealed.remove(k);
            }
        }
        self.set_status(format!(
            "{} {}",
            if reveal { "revealed" } else { "hid" },
            key_list(&secrets)
        ));
    }

    fn env_start_copy(&mut self) {
        let Some(d) = &self.env else { return };
        let keys: Vec<String> = d.selected().into_iter().map(|v| v.key).collect();
        if keys.is_empty() {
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
            keys,
            names,
            cursor: 0,
        };
    }

    pub(crate) fn env_pick_key(
        &mut self,
        keys: Vec<String>,
        names: Vec<String>,
        mut cursor: usize,
        key: KeyEvent,
    ) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.set_status("copy cancelled"),
            KeyCode::Char('j') | KeyCode::Down => {
                cursor = (cursor + 1).min(names.len().saturating_sub(1));
                self.mode = Mode::EnvPick {
                    keys,
                    names,
                    cursor,
                };
            }
            KeyCode::Char('k') | KeyCode::Up => {
                cursor = cursor.saturating_sub(1);
                self.mode = Mode::EnvPick {
                    keys,
                    names,
                    cursor,
                };
            }
            KeyCode::Enter => {
                let Some(target) = names.get(cursor).cloned() else {
                    return;
                };
                let vars: Vec<EnvVar> = match self.env_doc() {
                    Some(d) => {
                        d.anchor = None;
                        d.work
                            .vars
                            .iter()
                            .filter(|v| keys.contains(&v.key))
                            .cloned()
                            .collect()
                    }
                    None => return,
                };
                self.set_status(format!("copying to {target}..."));
                self.run(io::Job::EnvCopy { target, vars });
            }
            _ => {
                self.mode = Mode::EnvPick {
                    keys,
                    names,
                    cursor,
                }
            }
        }
    }

    pub(crate) fn env_finish_prompt(&mut self, p: EnvPrompt, input: String) {
        match p {
            EnvPrompt::AddKey => {
                let key = input.trim().to_string();
                if key.is_empty() {
                    return;
                }
                if !is_valid_key(&key) {
                    self.set_error(format!(
                        "bad key `{key}` (a letter or _, then letters, digits, _ . -)"
                    ));
                    return;
                }
                if self
                    .env
                    .as_ref()
                    .is_some_and(|d| d.work.get(&key).is_some())
                {
                    if let Some(d) = self.env_doc()
                        && let Some(i) = d.work.vars.iter().position(|v| v.key == key)
                    {
                        d.cursor = i;
                    }
                    self.set_error(format!("{key} exists | Enter edits it"));
                    return;
                }
                self.env_prompt(EnvPrompt::AddValue { key }, String::new());
            }
            EnvPrompt::AddValue { key } => {
                let Some(d) = self.env_doc() else { return };
                d.work.set(&key, &input);
                d.cursor = d.work.vars.len() - 1;
                d.anchor = None;
                let secret = d.work.get(&key).is_some_and(|v| v.secret);
                self.set_status(format!(
                    "added {key}{} | w to save",
                    if secret { " (secret)" } else { "" }
                ));
            }
            EnvPrompt::Import => match self.resolve_path(&input) {
                Ok(path) => self.run(io::Job::EnvReadFile { path }),
                Err(e) => self.set_error(format!("import: {e}")),
            },
            EnvPrompt::Export => {
                let Some(d) = &self.env else { return };
                let (text, count) = (to_dotenv(&d.work.vars), d.work.vars.len());
                match self.resolve_path(&input) {
                    Ok(path) => self.run(io::Job::EnvWriteFile { path, text, count }),
                    Err(e) => self.set_error(format!("export: {e}")),
                }
            }
            EnvPrompt::Clone | EnvPrompt::New => {
                let name = input.trim().to_string();
                if !is_valid_profile_name(&name) {
                    self.set_error(format!(
                        "bad profile name `{name}` (letters, digits, - _ . only)"
                    ));
                    return;
                }
                let profile = match (&p, &self.env) {
                    (EnvPrompt::Clone, Some(d)) => EnvProfile {
                        name: name.clone(),
                        vars: d.work.vars.clone(),
                        cookies: Vec::new(),
                    },
                    _ => EnvProfile::new(&name),
                };
                self.run(io::Job::EnvCreate { profile });
            }
        }
    }

    pub(crate) fn env_confirm(&mut self, c: EnvConfirm) {
        match c {
            EnvConfirm::Delete(keys) => {
                let Some(d) = self.env_doc() else { return };
                for k in &keys {
                    d.work.remove(k);
                }
                d.anchor = None;
                d.clamp();
                self.set_status(format!("deleted {} | w to save", key_list(&keys)));
            }
            EnvConfirm::DeleteProfile(name) => self.run(io::Job::EnvRemove { name }),
            EnvConfirm::Import { path, pairs } => {
                let Some(d) = self.env_doc() else { return };
                let c: MergeCounts = d.work.merge_pairs(&pairs);
                self.set_status(format!(
                    "imported {}: added {}, replaced {} | w to save",
                    path.display(),
                    c.added,
                    c.replaced
                ));
            }
        }
    }

    fn env_save(&mut self) {
        let Some(d) = &self.env else { return };
        if !d.dirty() {
            self.set_status(format!("env {}: no changes to save", d.name));
            return;
        }
        let profile = d.work.clone();
        self.set_status(format!("saving env {}...", profile.name));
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
        self.set_status(format!("restoring env {name}..."));
        self.run(io::Job::EnvRestore { name, id });
    }

    // -- raw .env mode --------------------------------------------------------

    fn env_open_raw(&mut self) {
        let Some(d) = &self.env else { return };
        let (text, masked) = d.work.masked_dotenv(&d.revealed);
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
        masked: HashSet<String>,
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
    /// stored value.
    fn env_raw_save(&mut self, mut buffer: Box<Buffer>, masked: HashSet<String>, close: bool) {
        let text = buffer.text();
        let parsed = parse_dotenv(&text);
        if !parsed.errors.is_empty() {
            let msg = format!("not saved: {}", parsed.error_summary());
            self.set_error(msg.clone());
            buffer.dirty = true;
            buffer.status = Some((msg, StatusKind::Error));
            self.mode = Mode::EnvRaw { buffer, masked };
            return;
        }
        let Some(d) = self.env_doc() else { return };
        let mut next = d.work.clone();
        let c = next.replace_from_pairs(&parsed.pairs, &masked);
        let note = format!(
            "added {}, changed {}, unchanged {}, removed {}",
            c.added, c.changed, c.unchanged, c.removed
        );
        d.work = next.clone();
        d.clamp();
        if next.vars == d.saved.vars {
            self.set_status(format!("env {}: no changes ({note})", next.name));
        } else {
            self.set_status(format!("saving env {}: {note}...", next.name));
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
        let focused = self.focus == Focus::Grid;
        let active = self.env_active.clone();
        let Some(d) = self.env.as_mut() else { return };
        let mut title = format!(" env: {}", d.name);
        if d.dirty() {
            title.push_str(" [+]");
        }
        if d.name == active {
            title.push_str(" | active in this session");
        }
        if let Some(a) = d.anchor {
            let (lo, hi) = (a.min(d.cursor), a.max(d.cursor));
            title.push_str(&format!(" | V {} selected", hi - lo + 1));
        }
        title.push(' ');
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(if focused {
                Color::Cyan
            } else {
                Color::DarkGray
            }));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if d.work.vars.is_empty() {
            let p = Paragraph::new(vec![
                Line::from("(no vars) | a add, p paste .env lines, I import a .env file, R raw"),
                Line::from(""),
                Line::styled(
                    "{{KEY}} in the HTTP tab resolves from the session's active profile.",
                    Style::default().fg(Color::DarkGray),
                ),
            ])
            .wrap(Wrap { trim: false });
            frame.render_widget(p, inner);
            return;
        }
        let h = inner.height as usize;
        if d.cursor < d.scroll {
            d.scroll = d.cursor;
        } else if h > 0 && d.cursor >= d.scroll + h {
            d.scroll = d.cursor + 1 - h;
        }
        let w = inner.width as usize;
        let key_w = d
            .work
            .vars
            .iter()
            .map(|v| v.key.chars().count() + 2)
            .max()
            .unwrap_or(0)
            .min(w * 40 / 100)
            .max(6);
        let tag_w = 16;
        let range = d.anchor.map(|_| d.range());
        let lines: Vec<Line> = d
            .work
            .vars
            .iter()
            .enumerate()
            .skip(d.scroll)
            .take(h)
            .map(|(i, v)| {
                let hidden = d.hidden(v);
                let key = clip_to(&format!("  {}", v.key), key_w);
                let key_pad = key_w.saturating_sub(key.chars().count());
                let val_w = w.saturating_sub(key_w + 2 + tag_w);
                let shown = if hidden {
                    MASK.to_string()
                } else {
                    v.value.replace('\n', "\\n")
                };
                let val = clip_to(&shown, val_w);
                let val_pad = val_w.saturating_sub(val.chars().count());
                let tag = match (v.secret, hidden) {
                    (true, true) => "[secret]",
                    (true, false) => "[secret, shown]",
                    _ => "",
                };
                let mut line = Line::from(vec![
                    Span::raw(format!("{key}{}", " ".repeat(key_pad))),
                    Span::raw("  "),
                    Span::styled(
                        format!("{val}{}", " ".repeat(val_pad)),
                        Style::default().fg(if hidden {
                            Color::DarkGray
                        } else {
                            Color::Green
                        }),
                    ),
                    Span::styled(
                        format!("{tag:>w$}", w = tag_w),
                        Style::default().fg(Color::Yellow),
                    ),
                ]);
                if range.as_ref().is_some_and(|r| r.contains(&i)) {
                    line = line.style(Style::default().bg(Color::DarkGray));
                }
                if i == d.cursor && focused {
                    line = line.style(Style::default().add_modifier(Modifier::REVERSED));
                }
                line
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }

    pub(crate) fn render_env_pick(
        &self,
        frame: &mut Frame,
        area: Rect,
        keys: &[String],
        names: &[String],
        cursor: usize,
    ) {
        let r = popup(area, 60, names.len() as u16 + 3);
        kludge_tab_api::overlay::clear(frame, r);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " copy {} to | Enter copy, Esc cancel ",
                plural(keys.len(), "var")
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
