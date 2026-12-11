//! View 3: the selected app's keys × the four envs. Edit a cell in
//! place, add / delete keys, copy a column, yank / paste, open the file
//! in your editor, set one key across many apps, re-sync the sample.

use crate::tui::keys::{Key, TYPE, Table as Keys, k, quiet};
use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Cell, Row, Table},
};

use crate::{
    envops,
    model::{App, EnvName, EnvVar},
    tui::{
        app::{KeyOutcome, SuspendJob, View},
        event::UiSender,
        msg::{ConfirmId, EditedEnvs, EditedFile, FilePickId, Msg, PickId, PromptId},
        theme::Theme,
        widgets::{Confirm, LineEdit, Picker, Prompt, plain},
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

const MASK: &str = "••••••••";

pub struct EnvGridView {
    ws: Shared,
    tx: UiSender<Msg>,
    /// Which app the cache is for.
    loaded_for: Option<i64>,
    keys: Vec<String>,
    cells: [BTreeMap<String, EnvVar>; 4],
    row: usize,
    col: usize,
    editing: Option<LineEdit>,
    reveal: bool,
    yanked: Option<String>,
    filter: Option<LineEdit>,
    /// `/` is being typed (keys go to the filter field).
    filter_typing: bool,
    pending: Option<Box<dyn View<Msg>>>,
    /// The editor of a project whose env is in the store (onboarded
    /// with gitops): shown instead of this one's four envs.
    store: super::store_env::StoreEnvView,
}

impl EnvGridView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            store: super::store_env::StoreEnvView::new(ws.clone(), tx.clone()),
            ws,
            tx,
            loaded_for: None,
            keys: Vec::new(),
            cells: Default::default(),
            row: 0,
            col: 0,
            editing: None,
            reveal: false,
            yanked: None,
            filter: None,
            filter_typing: false,
            pending: None,
        }
    }

    fn app_row_id(&self) -> Option<i64> {
        self.ws.borrow().app().and_then(|a| a.id)
    }

    /// Whether the selected project's env is in the store: the store
    /// editor shows instead.
    fn on_store(&self) -> bool {
        super::store_env::applies(&self.ws.borrow())
    }

    /// (Re)load the cache for the selected app if it changed or was
    /// invalidated.
    fn ensure_loaded(&mut self) {
        let id = self.app_row_id();
        if id.is_some() && self.loaded_for == id {
            return;
        }
        self.load();
    }

    fn load(&mut self) {
        self.loaded_for = None;
        self.keys.clear();
        self.cells = Default::default();
        let Some(id) = self.app_row_id() else {
            return;
        };
        let ws = self.ws.borrow();
        let mut order: Vec<(i64, String)> = Vec::new();
        for (i, env) in EnvName::ALL.iter().enumerate() {
            if let Ok(vars) = ws.db.env_list(id, *env) {
                for v in vars {
                    if !order.iter().any(|(_, k)| *k == v.key) {
                        order.push((v.position, v.key.clone()));
                    }
                    self.cells[i].insert(v.key.clone(), v);
                }
            }
        }
        order.sort();
        self.keys = order.into_iter().map(|(_, k)| k).collect();
        self.loaded_for = Some(id);
        self.row = self.row.min(self.keys.len().saturating_sub(1));
    }

    fn visible_rows(&self) -> Vec<usize> {
        let needle = self
            .filter
            .as_ref()
            .map(|f| f.text().to_lowercase())
            .unwrap_or_default();
        (0..self.keys.len())
            .filter(|i| needle.is_empty() || self.keys[*i].to_lowercase().contains(&needle))
            .collect()
    }

    fn current_key(&self) -> Option<&str> {
        self.keys.get(self.row).map(String::as_str)
    }

    fn current_env(&self) -> EnvName {
        EnvName::ALL[self.col]
    }

    fn cell(&self, row: usize, col: usize) -> Option<&EnvVar> {
        self.keys.get(row).and_then(|k| self.cells[col].get(k))
    }

    /// Flip the secret flag of the current key in every env: for keys
    /// the name rule misses (or catches wrongly).
    fn toggle_secret(&mut self) {
        let Some(key) = self.current_key().map(String::from) else {
            return;
        };
        let Some(id) = self.app_row_id() else {
            return;
        };
        let now = self
            .cells
            .iter()
            .filter_map(|m| m.get(&key))
            .any(|v| v.secret);
        let secret = !now;
        let mut ws = self.ws.borrow_mut();
        match ws.db.env_set_secret(id, &key, secret) {
            Ok(_) => {
                for m in &mut self.cells {
                    if let Some(v) = m.get_mut(&key) {
                        v.secret = secret;
                    }
                }
                ws.notice(if secret {
                    format!("{key} is secret now: masked")
                } else {
                    format!("{key} is not secret: shown")
                });
            }
            Err(e) => ws.error(e.to_string()),
        }
    }

    /// Merge a `.env`-style file into `env` of the selected app.
    fn import_file(&mut self, env: EnvName, path: &std::path::Path) {
        let mut ws = self.ws.borrow_mut();
        let Some(id) = ws.app().and_then(|a| a.id) else {
            return;
        };
        match envops::import_file(&ws.db, id, env, path) {
            Ok(c) => ws.notice(format!(
                "imported into {env}: {} new key(s), {} value(s) changed{}",
                c.added,
                c.changed,
                if c.errors > 0 {
                    format!(", {} line(s) skipped", c.errors)
                } else {
                    String::new()
                }
            )),
            Err(e) => ws.error(e.to_string()),
        }
        drop(ws);
        self.load();
    }

    fn set_cell(&mut self, value: &str) {
        let Some(key) = self.current_key().map(String::from) else {
            return;
        };
        let env = self.current_env();
        let Some(id) = self.app_row_id() else {
            return;
        };
        let mut ws = self.ws.borrow_mut();
        let r = match ws.db.env_set_value(id, env, &key, value) {
            Ok(true) => Ok(()),
            Ok(false) => {
                // The key exists in another env only: create it here with
                // that env's metadata.
                let template = self
                    .cells
                    .iter()
                    .find_map(|c| c.get(&key))
                    .cloned()
                    .unwrap_or_else(|| EnvVar::new(key.clone(), ""));
                let v = EnvVar {
                    value: value.to_string(),
                    ..template
                };
                ws.db.env_upsert(id, env, &v)
            }
            Err(e) => Err(e),
        };
        match r {
            Ok(()) => ws.notice(format!("{key} ({env}) saved")),
            Err(e) => ws.error(e.to_string()),
        }
        drop(ws);
        self.load();
    }

    fn app(&self) -> Option<App> {
        self.ws.borrow().app().cloned()
    }

    /// Export `envs` of the current app to the scratch dir and build the
    /// job that opens them in the editor.
    /// Hand one env (`E`) or all four as one sectioned file (`A`) to
    /// the editor; [`Self::import_edited`] reads it back.
    fn edit_externally(&mut self, envs: EditedEnvs) -> KeyOutcome<Msg> {
        let Some(app) = self.app() else {
            return KeyOutcome::Consumed;
        };
        let Some(id) = app.id else {
            return KeyOutcome::Consumed;
        };
        let mut ws = self.ws.borrow_mut();
        // No editor at all: the store view's one line, nothing written
        // or run (an empty command used to fail after the export).
        let mut cfg = ws.cfg.clone();
        let Some(command) = super::store_env::editor_command(&cfg) else {
            ws.error(super::store_env::NO_EDITOR);
            return KeyOutcome::Consumed;
        };
        cfg.editor.command = command;
        let slug = ws.project().map(|p| p.slug.clone()).unwrap_or_default();
        let root = ws.project().map(|p| p.root.clone()).unwrap_or_default();
        let tmp = match ws.tmp_dir() {
            Ok(t) => t,
            Err(e) => {
                ws.error(e.to_string());
                return KeyOutcome::Consumed;
            }
        };
        let (path, text) = match envs {
            EditedEnvs::One(env) => (
                tmp.join(format!("{slug}.{}.{env}.env", app.app_id)),
                envops::export_text(&ws.db, id, env),
            ),
            EditedEnvs::All => (
                tmp.join(format!("{slug}.{}.all.env", app.app_id)),
                envops::export_all_text(&ws.db, id, &slug, &app.app_id),
            ),
            // The store view hands out its own (`store_env`).
            EditedEnvs::Store => return KeyOutcome::Consumed,
        };
        if let Err(e) = text.and_then(|t| write_private(&path, &t).map_err(Into::into)) {
            ws.error(e.to_string());
            return KeyOutcome::Consumed;
        }
        let argv = cfg.editor_argv(&root, std::slice::from_ref(&path));
        let files = vec![EditedFile {
            app_row_id: id,
            envs,
            path,
        }];
        drop(ws);
        KeyOutcome::Suspend(editor_job(argv, files))
    }

    fn import_edited(&mut self, files: &[EditedFile], error: &Option<String>) {
        let mut ws = self.ws.borrow_mut();
        if let Some(e) = error {
            ws.error(format!("editor: {e} (changes not imported)"));
            for f in files {
                let _ = std::fs::remove_file(&f.path);
            }
            return;
        }
        let mut summary = Vec::new();
        for f in files {
            let text = match std::fs::read_to_string(&f.path) {
                Ok(t) => t,
                Err(e) => {
                    ws.error(format!("{}: {e}", f.path.display()));
                    continue;
                }
            };
            let _ = std::fs::remove_file(&f.path);
            let done = match f.envs {
                EditedEnvs::One(env) => {
                    envops::import_text(&ws.db, f.app_row_id, env, &text).map(|c| vec![(env, c)])
                }
                EditedEnvs::All => envops::import_all_text(&ws.db, f.app_row_id, &text)
                    .map_err(|e| anyhow::anyhow!("nothing imported: {e}")),
                // The store view's file: it reads its own (never here).
                EditedEnvs::Store => continue,
            };
            match done {
                Ok(counts) if counts.is_empty() => {
                    ws.notice("no [env] section in the file: every env left as it was")
                }
                Ok(counts) => {
                    for (env, c) in counts {
                        summary.push(format!(
                            "{env}: +{} ~{} -{}{}",
                            c.added,
                            c.changed,
                            c.removed,
                            if c.errors > 0 {
                                format!(" ({} bad line(s), nothing removed)", c.errors)
                            } else {
                                String::new()
                            }
                        ));
                    }
                }
                Err(e) => ws.error(e.to_string()),
            }
        }
        if !summary.is_empty() {
            ws.notice(format!("imported {}", summary.join(", ")));
        }
        drop(ws);
        self.load();
    }

    fn open_set_across_picker(&mut self, key: String, value: String, env: EnvName) {
        let ws = self.ws.borrow();
        let mut labels = Vec::new();
        let mut ids = Vec::new();
        let mut checked = Vec::new();
        let current = ws.app().and_then(|a| a.id);
        for p in &ws.projects {
            for a in &p.apps {
                if let Some(id) = a.id {
                    labels.push(format!("{} / {}", p.slug, a.app_id));
                    ids.push(id);
                    checked.push(Some(id) == current);
                }
            }
        }
        drop(ws);
        let pick = PickId::SetAcrossTargets {
            key: key.clone(),
            value,
            env,
            app_row_ids: ids,
        };
        let tx = self.tx.clone();
        self.pending = Some(Box::new(Picker::new(
            format!("set {key} ({env}) in which apps?"),
            labels,
            checked,
            tx,
            move |sel| Some(Msg::Picked(pick.clone(), sel)),
        )));
    }
}

/// The job that runs the editor (`argv`: the *editor command* setting
/// with the files' paths, never a value) while the TUI is suspended and
/// answers `Msg::EditorDone` for `files`, with how the editor failed.
/// The env grid's `E` / `A` and the store env's `E` share it.
pub(super) fn editor_job(argv: Vec<String>, files: Vec<EditedFile>) -> SuspendJob<Msg> {
    Box::new(move || {
        let error = match argv.split_first() {
            Some((cmd, args)) => match std::process::Command::new(cmd).args(args).status() {
                Ok(s) if s.success() => None,
                Ok(s) => Some(format!("{cmd} exited with {s}")),
                Err(e) => Some(format!("{cmd}: {e}")),
            },
            None => Some("no editor configured (Settings → editor)".into()),
        };
        Msg::EditorDone { files, error }
    })
}

pub(super) fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())
}

/// The keys every env grid has (the classic one and the store's).
pub const GRID_ROWS: &[Key] = &[
    k("i, Enter", "edit", "edit the value under the cursor"),
    k("/", "filter", "filter the keys as you type"),
    k("a", "new key", "a new key, blank in every env"),
    k("d", "delete", "delete the key (asks first)"),
    k("*", "reveal", "show or mask secret values"),
    k("#", "secret", "mark the key secret or plain (every env)"),
    k(
        "E",
        "editor",
        "this env in your editor (the editor command setting)",
    ),
    k("I", "import", "merge a file into this env"),
    k("S", "across", "one key in one env across apps"),
    k("c", "copy col", "copy an env column into another"),
    k("y", "yank", "keep the value to paste"),
    k("p", "paste", "paste the kept value here"),
    k(
        "Esc",
        "back",
        "clear the filter; with none, back to the projects list",
    ),
    quiet(
        "h, Left",
        "left; at the first column, back to the projects list",
    ),
    k("Tab, S-Tab", "list", "the projects list"),
];

const CLASSIC_ROWS: &[Key] = &[
    k("A", "all envs", "all four envs in your editor"),
    k("r", "re-sync", "re-sync the keys from the apps' samples"),
];

const EDIT_ROWS: &[Key] = &[
    k(
        TYPE,
        "value",
        "type the value (Left / Right / Home / End move)",
    ),
    quiet("Backspace", "delete the character before the cursor"),
    k("Enter", "save", "save the value"),
    k("Esc", "cancel", "cancel the edit"),
];

const FILTER_ROWS: &[Key] = &[
    k(
        TYPE,
        "filter",
        "filter the keys: the ones holding it are shown",
    ),
    quiet("Backspace", "delete the filter's last character"),
    k("Enter", "keep", "keep the filter"),
    k("Esc", "clear", "clear the filter"),
];

/// A classic project's env grid.
pub static GRID: Keys = Keys {
    here: "env › grid",
    parts: &[GRID_ROWS, CLASSIC_ROWS, super::area_env::FACE],
};

/// A grid's cell being edited.
pub static EDIT: Keys = Keys {
    here: "env › editing",
    parts: &[EDIT_ROWS],
};

/// A grid's filter being typed.
pub static FILTER: Keys = Keys {
    here: "env › filter",
    parts: &[FILTER_ROWS],
};

impl View<Msg> for EnvGridView {
    fn title(&self) -> &str {
        "env"
    }

    fn keys(&self) -> &'static Keys {
        if self.editing.is_some() {
            &EDIT
        } else if self.filter_typing {
            &FILTER
        } else if self.on_store() {
            self.store.keys()
        } else {
            &GRID
        }
    }

    fn captures_input(&self) -> bool {
        self.editing.is_some() || self.filter_typing || self.store.captures_input()
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take().or_else(|| self.store.take_overlay())
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if self.on_store() {
            self.store.render(f, area, theme);
            return;
        }
        self.ensure_loaded();
        if let Some((env, key)) = self.ws.borrow_mut().jump.take() {
            if let Some(c) = EnvName::ALL.iter().position(|e| e.as_str() == env) {
                self.col = c;
            }
            if let Some(k) = key
                && let Some(i) = self.keys.iter().position(|x| *x == k)
            {
                self.row = i;
            }
        }
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(app) = ws.app() else {
            empty_hint(f, area, "no app selected — pick one in Project", theme);
            return;
        };
        let title = format!(
            " {} / {}  ({}) ",
            ws.project().map(|p| p.slug.as_str()).unwrap_or(""),
            app.app_id,
            app.sample
                .as_ref()
                .map(|s| s.display().to_string())
                .unwrap_or_else(|| "no sample".into())
        );
        let mask = ws.cfg.mask_secrets && !self.reveal;
        drop(ws);
        if self.keys.is_empty() {
            empty_hint(
                f,
                area,
                "no keys — press n to add one, or s to sync from the sample",
                theme,
            );
            return;
        }
        let visible = self.visible_rows();
        let key_w = self
            .keys
            .iter()
            .map(|k| k.len())
            .max()
            .unwrap_or(8)
            .clamp(8, 40) as u16;
        let mut rows: Vec<Row> = Vec::with_capacity(visible.len());
        for &r in &visible {
            let key = &self.keys[r];
            let required = self
                .cells
                .iter()
                .any(|c| c.get(key).is_some_and(|v| v.required));
            let mut cells = vec![Cell::from(Line::from(vec![
                Span::styled(key.clone(), Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(
                    if required { " *" } else { "" },
                    Style::default().fg(theme.warn),
                ),
            ]))];
            for c in 0..4 {
                let sel = r == self.row && c == self.col;
                let (text, mut style) = match self.cell(r, c) {
                    Some(v) if v.value.is_empty() => (
                        "·".to_string(),
                        Style::default().fg(if required { theme.warn } else { theme.muted }),
                    ),
                    Some(v) if v.secret && mask => {
                        (MASK.to_string(), Style::default().fg(theme.muted))
                    }
                    Some(v) => (v.value.clone(), Style::default()),
                    None => ("—".to_string(), Style::default().fg(theme.error)),
                };
                if sel {
                    style = style.bg(theme.selection);
                }
                let shown = if sel && self.editing.is_some() {
                    String::new()
                } else {
                    text
                };
                cells.push(Cell::from(shown).style(style));
            }
            rows.push(Row::new(cells));
        }
        let header = Row::new(std::iter::once(Cell::from("key")).chain(
            EnvName::ALL.iter().enumerate().map(|(i, e)| {
                let style = if i == self.col {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(theme.muted)
                        .add_modifier(Modifier::BOLD)
                };
                Cell::from(e.as_str()).style(style)
            }),
        ))
        .style(Style::default().fg(theme.muted));
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(theme.muted));
        let inner = block.inner(area);
        let widths = [
            Constraint::Length(key_w + 2),
            Constraint::Percentage(25),
            Constraint::Percentage(25),
            Constraint::Percentage(25),
            Constraint::Percentage(25),
        ];
        // Scroll so the cursor row is visible.
        let body_h = inner.height.saturating_sub(1) as usize;
        let pos = visible.iter().position(|&r| r == self.row).unwrap_or(0);
        let offset = pos.saturating_sub(body_h.saturating_sub(1));
        let rows: Vec<Row> = rows.into_iter().skip(offset).collect();
        f.render_widget(Table::new(rows, widths).header(header).block(block), area);

        if let Some(edit) = &self.editing {
            // The editing cell: same column geometry as the table.
            let layout = ratatui::layout::Layout::horizontal(widths)
                .spacing(1)
                .split(Rect::new(inner.x, inner.y, inner.width, 1));
            let col_rect = layout[self.col + 1];
            let y = inner.y + 1 + (pos - offset) as u16;
            if y < inner.y + inner.height {
                let rect = Rect::new(col_rect.x, y, col_rect.width, 1);
                edit.render(f, rect, Style::default().bg(theme.selection).fg(theme.fg));
            }
        }
        if let Some(fl) = &self.filter {
            let rect = Rect::new(
                area.x + 2,
                area.y + area.height.saturating_sub(1),
                area.width.saturating_sub(4),
                1,
            );
            f.render_widget(
                ratatui::widgets::Paragraph::new(Line::from(vec![
                    Span::styled(" / ", Style::default().fg(theme.accent)),
                    Span::raw(fl.text().to_string()),
                    Span::raw(" "),
                ])),
                rect,
            );
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.editing.is_none() && !self.filter_typing && self.on_store() {
            return self.store.on_key(key);
        }
        self.ensure_loaded();
        if let Some(edit) = &mut self.editing {
            match key.code {
                KeyCode::Enter => {
                    let v = self.editing.take().unwrap().into_text();
                    self.set_cell(&v);
                }
                KeyCode::Esc => self.editing = None,
                _ => {
                    edit.on_key(key);
                }
            }
            return KeyOutcome::Consumed;
        }
        if self.filter_typing
            && let Some(fl) = &mut self.filter
        {
            match key.code {
                KeyCode::Enter => {
                    if fl.text().is_empty() {
                        self.filter = None;
                    }
                    self.filter_typing = false;
                }
                KeyCode::Esc => {
                    self.filter = None;
                    self.filter_typing = false;
                }
                _ => {
                    fl.on_key(key);
                    let vis = self.visible_rows();
                    if let Some(&first) = vis.first()
                        && !vis.contains(&self.row)
                    {
                        self.row = first;
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        let vis = self.visible_rows();
        let pos = vis.iter().position(|&r| r == self.row).unwrap_or(0);
        if let Some(nv) = nav(&key) {
            match nv {
                // Left past the first column leaves for the sidebar.
                Nav::Left if self.col == 0 => return KeyOutcome::Pass,
                Nav::Left => self.col -= 1,
                Nav::Right => self.col = (self.col + 1).min(3),
                nv => {
                    if let Some(&r) = step(pos, vis.len(), nv).and_then(|p| vis.get(p)) {
                        self.row = r;
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Char('i') | KeyCode::Enter => {
                if let Some(v) = self
                    .cell(self.row, self.col)
                    .cloned()
                    .or_else(|| self.current_key().map(|k| EnvVar::new(k.to_string(), "")))
                {
                    // A secret stays masked while editing too; `*`
                    // first to see it.
                    let mut e = LineEdit::new(v.value);
                    e.masked = v.secret && self.ws.borrow().cfg.mask_secrets && !self.reveal;
                    self.editing = Some(e);
                }
            }
            KeyCode::Char('*') => self.reveal = !self.reveal,
            KeyCode::Char('#') => self.toggle_secret(),
            KeyCode::Char('y') => {
                if let Some(v) = self.cell(self.row, self.col) {
                    self.yanked = Some(v.value.clone());
                    self.ws.borrow_mut().notice("yanked");
                }
            }
            KeyCode::Char('p') => {
                if let Some(v) = self.yanked.clone() {
                    self.set_cell(&v);
                }
            }
            KeyCode::Char('/') => {
                self.filter = Some(LineEdit::new(""));
                self.filter_typing = true;
            }
            KeyCode::Esc if self.filter.is_some() => self.filter = None,
            KeyCode::Char('a') => {
                let tx = self.tx.clone();
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new("new key", "", tx, |v| {
                        Some(Msg::Prompt(PromptId::NewKey, v))
                    })
                    .hint("added blank to all four envs"),
                ));
            }
            KeyCode::Char('d') => {
                let Some(k) = self.current_key().map(String::from) else {
                    return KeyOutcome::Consumed;
                };
                let tx = self.tx.clone();
                let id = ConfirmId::DeleteKey(k.clone());
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "delete key",
                    format!("Delete `{k}` from all four envs?"),
                    true,
                    tx,
                    move |yes| Some(Msg::Confirm(id.clone(), yes)),
                )));
            }
            KeyCode::Char('c') => {
                let tx = self.tx.clone();
                let from = self.current_env();
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new(format!("copy {from} column to"), "", tx, |v| {
                        Some(Msg::Prompt(PromptId::CopyColumnTo, v))
                    })
                    .hint("local | dev | qa | prod — every value of the current column is copied over"),
                ));
            }
            KeyCode::Char('I') => {
                let ws = self.ws.borrow();
                let Some(dir) = ws
                    .project()
                    .map(|p| p.root.clone())
                    .zip(ws.app().map(|a| a.dir.clone()))
                    .map(|(root, dir)| root.join(dir))
                else {
                    return KeyOutcome::Consumed;
                };
                drop(ws);
                return KeyOutcome::Overlay(Box::new(super::browse::BrowseView::pick_file(
                    self.ws.clone(),
                    self.tx.clone(),
                    &dir,
                    FilePickId::ImportEnv(self.current_env()),
                )));
            }
            KeyCode::Char('E') => return self.edit_externally(EditedEnvs::One(self.current_env())),
            KeyCode::Char('A') => return self.edit_externally(EditedEnvs::All),
            KeyCode::Char('S') => {
                let tx = self.tx.clone();
                let initial = self.current_key().unwrap_or("").to_string();
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new("set across apps: key", initial, tx, |v| {
                        Some(Msg::Prompt(PromptId::SetAcrossKey, v))
                    })
                    .hint("then the value, the env, and which apps"),
                ));
            }
            KeyCode::Char('r') => {
                let mut ws = self.ws.borrow_mut();
                let Some((root, app)) = ws.project().map(|p| p.root.clone()).zip(ws.app().cloned())
                else {
                    return KeyOutcome::Consumed;
                };
                match app
                    .sample
                    .as_ref()
                    .ok_or_else(|| "no sample for this app".to_string())
                    .and_then(|s| std::fs::read_to_string(root.join(s)).map_err(|e| e.to_string()))
                    .and_then(|t| envops::resync(&ws.db, &app, &t).map_err(|e| e.to_string()))
                {
                    Ok(c) => ws.notice(format!(
                        "re-synced: {} added, {} refreshed",
                        c.added, c.refreshed
                    )),
                    Err(e) => ws.error(e),
                }
                drop(ws);
                self.load();
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        if self.store.on_msg(msg) && !matches!(msg, Msg::Reload) {
            return true;
        }
        match msg {
            Msg::Reload => {
                self.load();
                true
            }
            Msg::FilePicked(FilePickId::ImportEnv(env), path) => {
                self.import_file(*env, path);
                true
            }
            Msg::AskFile(FilePickId::ImportEnv(env), seed) => {
                let tx = self.tx.clone();
                let env = *env;
                self.pending = Some(Box::new(
                    Prompt::new(
                        format!("import into {env}: file"),
                        seed.clone(),
                        tx,
                        move |v| Some(Msg::Prompt(PromptId::ImportEnvPath(env), v)),
                    )
                    .hint("a .env-style file; its values are merged into this env"),
                ));
                true
            }
            Msg::Prompt(PromptId::ImportEnvPath(env), Some(p)) => {
                let p = super::sidebar::shellexpand_home(p.trim());
                self.import_file(*env, std::path::Path::new(&p));
                true
            }
            Msg::Prompt(PromptId::NewKey, Some(k)) => {
                let k = k.trim().to_string();
                let mut ws = self.ws.borrow_mut();
                if !crate::envfile::is_valid_key(&k) {
                    ws.error(format!("`{k}` is not a valid key"));
                    return true;
                }
                if let Some(id) = ws.app().and_then(|a| a.id) {
                    let mut v = EnvVar::new(k.clone(), "");
                    v.position = self.keys.len() as i64;
                    for env in EnvName::ALL {
                        if let Err(e) = ws.db.env_insert_missing(id, env, &v) {
                            ws.error(e.to_string());
                        }
                    }
                    ws.notice(format!("added {k}"));
                }
                drop(ws);
                self.load();
                if let Some(i) = self.keys.iter().position(|x| *x == k) {
                    self.row = i;
                }
                true
            }
            Msg::Confirm(ConfirmId::DeleteKey(k), true) => {
                let mut ws = self.ws.borrow_mut();
                if let Some(id) = ws.app().and_then(|a| a.id) {
                    match ws.db.env_remove_key(id, k) {
                        Ok(n) => ws.notice(format!("deleted {k} ({n} value(s))")),
                        Err(e) => ws.error(e.to_string()),
                    }
                }
                drop(ws);
                self.load();
                true
            }
            Msg::Prompt(PromptId::CopyColumnTo, Some(to)) => {
                let mut ws = self.ws.borrow_mut();
                match to.trim().parse::<EnvName>() {
                    Ok(to_env) => {
                        let from = self.current_env();
                        if let Some(id) = ws.app().and_then(|a| a.id) {
                            match ws.db.env_copy(id, from, to_env) {
                                Ok(n) => {
                                    ws.notice(format!("copied {n} value(s) {from} → {to_env}"))
                                }
                                Err(e) => ws.error(e.to_string()),
                            }
                        }
                    }
                    Err(e) => ws.error(e),
                }
                drop(ws);
                self.load();
                true
            }
            Msg::Prompt(PromptId::SetAcrossKey, Some(k)) => {
                let key = k.trim().to_string();
                if !crate::envfile::is_valid_key(&key) {
                    self.ws
                        .borrow_mut()
                        .error(format!("`{key}` is not a valid key"));
                    return true;
                }
                let tx = self.tx.clone();
                let initial = self
                    .cell(self.row, self.col)
                    .map(|v| v.value.clone())
                    .unwrap_or_default();
                let k2 = key.clone();
                self.pending = Some(Box::new(
                    Prompt::new(format!("set {key}: value"), initial, tx, move |v| {
                        Some(Msg::Prompt(PromptId::SetAcrossValue { key: k2 }, v))
                    })
                    .masked(crate::envfile::is_secret_key(&key)),
                ));
                true
            }
            Msg::Prompt(PromptId::SetAcrossValue { key }, Some(value)) => {
                let tx = self.tx.clone();
                let (k2, v2) = (key.clone(), value.clone());
                self.pending = Some(Box::new(
                    Prompt::new(
                        format!("set {key}: env"),
                        self.current_env().as_str(),
                        tx,
                        move |v| {
                            Some(Msg::Prompt(
                                PromptId::SetAcrossEnv { key: k2, value: v2 },
                                v,
                            ))
                        },
                    )
                    .hint("local | dev | qa | prod"),
                ));
                true
            }
            Msg::Prompt(PromptId::SetAcrossEnv { key, value }, Some(env)) => {
                match env.trim().parse::<EnvName>() {
                    Ok(e) => self.open_set_across_picker(key.clone(), value.clone(), e),
                    Err(e) => self.ws.borrow_mut().error(e),
                }
                true
            }
            Msg::Picked(
                PickId::SetAcrossTargets {
                    key,
                    value,
                    env,
                    app_row_ids,
                },
                Some(sel),
            ) => {
                let ids: Vec<i64> = sel
                    .iter()
                    .filter_map(|i| app_row_ids.get(*i).copied())
                    .collect();
                let mut ws = self.ws.borrow_mut();
                match ws.db.env_set_across(&ids, *env, key, value) {
                    Ok(n) => ws.notice(format!("set {key} in {n} app(s) ({env})")),
                    Err(e) => ws.error(e.to_string()),
                }
                drop(ws);
                self.load();
                true
            }
            Msg::EditorDone { files, error } => {
                if files
                    .iter()
                    .any(|f| Some(f.app_row_id) == self.app_row_id())
                    || error.is_some()
                {
                    self.import_edited(files, error);
                }
                true
            }
            _ => false,
        }
    }
}
