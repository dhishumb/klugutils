//! The Env tab for a project that takes its env from the store
//! (onboarded with gitops): every key × `local` and each environment,
//! as a launch writes them ([`crate::storeenv::grid`]), edited in place
//! with the Env tab's keys: `Enter` / `i` edit a cell, `a` add a key,
//! `d` delete one, `#` mark it secret, `c` copy a column into another's
//! empty values, `*` reveal (the *mask secrets* setting), `/` filter,
//! `y` / `p` yank and paste, `r` refresh from gitops, `t` take gitops's
//! value where it differs from an edit. Each row says where the value in
//! the cursor's column came from; a secret the app needs with no value
//! shows as `- needs value`, counted per env.
//!
//! A view of its own (a [`View`]): the Env tab hosts it for such a
//! project; another host can embed it as it is.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Cell, Paragraph, Row, Table},
};

use crate::{
    model::{App, Project},
    projenv,
    storeenv::{self, Grid},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{ConfirmId, Msg, PromptId},
        theme::Theme,
        widgets::{Confirm, LineEdit, Prompt, plain},
        workspace::{Shared, Workspace},
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

const MASK: &str = "••••••••";
/// What an empty secret the app needs shows (ASCII).
pub const NEEDS_VALUE: &str = "- needs value";
/// The footer: the keys people could not find, always shown.
pub const FOOTER: &str = "* reveal · Enter edit · a add · d delete · # secret · c copy column · t take gitops · r refresh from gitops · / filter";

/// Whether the selected project takes its env from the store (this view
/// shows for it instead of an app's own four envs).
pub fn applies(ws: &Workspace) -> bool {
    ws.project()
        .is_some_and(|p| storeenv::from_store(&ws.db, p))
}

/// The grid for the selected project and app, or `None` when the
/// project does not take its env from the store.
pub fn load(ws: &Workspace) -> Option<Grid> {
    let p = ws.project()?;
    storeenv::from_store(&ws.db, p).then(|| storeenv::grid(&ws.db, &ws.cfg, p, ws.app()))
}

pub struct StoreEnvView {
    ws: Shared,
    tx: UiSender<Msg>,
    row: usize,
    col: usize,
    editing: Option<LineEdit>,
    reveal: bool,
    yanked: Option<String>,
    filter: Option<LineEdit>,
    /// `/` is being typed (keys go to the filter field).
    filter_typing: bool,
    pending: Option<Box<dyn View<Msg>>>,
    /// The grid, and the (project, app) it was read for; `None` = read
    /// it again.
    cache: Option<(CacheKey, Grid)>,
}

/// The (project id, app id) a cached grid was read for.
type CacheKey = (Option<i64>, Option<i64>);

impl StoreEnvView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            row: 0,
            col: 0,
            editing: None,
            reveal: false,
            yanked: None,
            filter: None,
            filter_typing: false,
            pending: None,
            cache: None,
        }
    }

    /// The grid for what is selected (read again after an edit, a
    /// reload, or another selection).
    fn grid(&mut self) -> Option<Grid> {
        let ws = self.ws.borrow();
        let at = (ws.project().and_then(|p| p.id), ws.app().and_then(|a| a.id));
        if let Some((k, g)) = &self.cache
            && *k == at
        {
            return Some(g.clone());
        }
        let g = load(&ws)?;
        drop(ws);
        self.cache = Some((at, g.clone()));
        Some(g)
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn selected(&self) -> Option<(Project, Option<App>)> {
        let ws = self.ws.borrow();
        Some((ws.project()?.clone(), ws.app().cloned()))
    }

    fn visible_rows(&self, g: &Grid) -> Vec<usize> {
        let needle = self
            .filter
            .as_ref()
            .map(|f| f.text().to_lowercase())
            .unwrap_or_default();
        (0..g.keys.len())
            .filter(|i| needle.is_empty() || g.keys[*i].to_lowercase().contains(&needle))
            .collect()
    }

    /// The key and env under the cursor.
    fn at(&mut self) -> Option<(String, String)> {
        let g = self.grid()?;
        Some((g.keys.get(self.row)?.clone(), g.envs.get(self.col)?.clone()))
    }

    fn mask(&self) -> bool {
        self.ws.borrow().cfg.mask_secrets && !self.reveal
    }

    fn set_cell(&mut self, value: &str) {
        let Some((key, env)) = self.at() else {
            return;
        };
        let Some((p, app)) = self.selected() else {
            return;
        };
        let mut ws = self.ws.borrow_mut();
        let cfg = ws.cfg.clone();
        match storeenv::set(&ws.db, &cfg, &p, app.as_ref(), &env, &key, value, None) {
            Ok(_) => ws.notice(format!("{key} ({env}) saved")),
            Err(e) => ws.error(format!("{e:#}")),
        }
        drop(ws);
        self.after_edit();
    }

    /// After a write: the grid and the master list follow.
    fn after_edit(&mut self) {
        let _ = self.ws.borrow().db.rebuild_master();
        self.invalidate();
    }

    fn take_gitops(&mut self) {
        let Some((key, env)) = self.at() else {
            return;
        };
        let Some((p, _)) = self.selected() else {
            return;
        };
        let mut ws = self.ws.borrow_mut();
        match storeenv::take_gitops(&ws.db, &p, &env, &key) {
            Ok(()) => ws.notice(format!("{key} ({env}): gitops's value taken")),
            Err(e) => ws.error(format!("{e:#}")),
        }
        drop(ws);
        self.after_edit();
    }

    fn toggle_secret(&mut self) {
        let Some((key, _)) = self.at() else {
            return;
        };
        let Some((p, app)) = self.selected() else {
            return;
        };
        let mut ws = self.ws.borrow_mut();
        match storeenv::toggle_secret(&ws.db, &p, app.as_ref(), &key) {
            Ok(true) => ws.notice(format!(
                "{key} is secret now: masked, a placeholder where empty"
            )),
            Ok(false) => ws.notice(format!("{key} is not secret: shown")),
            Err(e) => ws.error(format!("{e:#}")),
        }
        drop(ws);
        self.after_edit();
    }

    fn render_grid(&mut self, f: &mut Frame, area: Rect, g: &Grid, theme: &Theme) {
        let muted = Style::default().fg(theme.muted);
        let block = Block::bordered()
            .title(format!(
                " {}{} — env in the store (launches use it; gitops is imported) ",
                g.slug,
                g.app
                    .as_ref()
                    .map(|a| format!(" / {a}"))
                    .unwrap_or_default()
            ))
            .border_style(muted);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let mut head = vec![
            Line::from(vec![
                Span::styled("gitops ", muted),
                Span::raw(g.gitops.clone()),
            ]),
            Line::from(Span::styled(
                match &g.local {
                    Some(l) => format!("dev = {}   {l}", g.dev),
                    None => format!("dev = {}", g.dev),
                },
                muted,
            )),
        ];
        let short = g.missing.iter().any(|m| m.missing > 0);
        head.push(Line::from(Span::styled(
            g.missing_line(),
            if short {
                Style::default().fg(theme.warn)
            } else {
                muted
            },
        )));
        if let Some(p) = &g.problem {
            head.push(Line::from(Span::styled(
                p.clone(),
                Style::default().fg(theme.warn),
            )));
        }
        let [top, table_area, bottom] = Layout::vertical([
            Constraint::Length(head.len() as u16),
            Constraint::Min(2),
            Constraint::Length(1),
        ])
        .areas(inner);
        f.render_widget(Paragraph::new(head), top);
        let foot = match &self.filter {
            Some(fl) if self.filter_typing || !fl.text().is_empty() => {
                format!("/ {}   (Enter keeps the filter, Esc clears it)", fl.text())
            }
            _ => FOOTER.to_string(),
        };
        f.render_widget(Paragraph::new(Span::styled(foot, muted)), bottom);
        if g.keys.is_empty() {
            empty_hint(f, table_area, "no keys — press a to add one", theme);
            return;
        }

        let mask = self.mask();
        let visible = self.visible_rows(g);
        let key_w = g
            .keys
            .iter()
            .map(|k| k.len() + 2)
            .max()
            .unwrap_or(8)
            .clamp(8, 36) as u16;
        let n = g.envs.len().max(1) as u16;
        let mut widths = vec![Constraint::Length(key_w + 2)];
        widths.extend((0..n).map(|_| Constraint::Ratio(1, n as u32)));
        widths.push(Constraint::Length(16));
        let col_env = g.envs.get(self.col).cloned().unwrap_or_default();
        let header = Row::new(
            std::iter::once(Cell::from("key"))
                .chain(g.envs.iter().enumerate().map(|(i, e)| {
                    let label = if e == projenv::LOCAL {
                        format!("{e} (<- {})", g.dev)
                    } else {
                        e.clone()
                    };
                    let style = if i == self.col {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        muted.add_modifier(Modifier::BOLD)
                    };
                    Cell::from(label).style(style)
                }))
                .chain(std::iter::once(
                    Cell::from(format!("origin ({col_env})")).style(muted),
                )),
        )
        .style(muted.add_modifier(Modifier::BOLD));
        let body_h = table_area.height.saturating_sub(1) as usize;
        let pos = visible.iter().position(|&r| r == self.row).unwrap_or(0);
        let offset = pos.saturating_sub(body_h.saturating_sub(1));
        let rows: Vec<Row> = visible
            .iter()
            .skip(offset)
            .map(|&i| {
                let k = &g.keys[i];
                let secret = g.cells[i].iter().any(|c| c.secret);
                let mut cells = vec![Cell::from(Line::from(vec![
                    Span::styled(k.clone(), Style::default().add_modifier(Modifier::BOLD)),
                    Span::styled(
                        if secret { " s" } else { "" },
                        Style::default().fg(theme.warn),
                    ),
                ]))];
                for (c, cell) in g.cells[i].iter().enumerate() {
                    let sel = i == self.row && c == self.col;
                    let (text, mut style) = match (&cell.value, cell.needs_value) {
                        (None, true) => (NEEDS_VALUE.to_string(), Style::default().fg(theme.warn)),
                        (None, false) if cell.origin.is_some() => ("·".to_string(), muted),
                        (None, false) => (String::new(), muted),
                        (Some(_), _) if cell.secret && mask => (MASK.to_string(), muted),
                        (Some(v), _) => (
                            v.clone(),
                            if cell.gitops_differs {
                                Style::default().fg(theme.warn)
                            } else {
                                Style::default()
                            },
                        ),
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
                let here = g.cells[i].get(self.col);
                let origin = match here {
                    Some(c) if c.gitops_differs => "gitops differs".to_string(),
                    Some(c) if c.value.is_none() && c.needs_value => "needs value".to_string(),
                    Some(c) => c
                        .origin
                        .map(|o| match o {
                            projenv::Origin::Derived => format!("from {}", g.dev),
                            o => o.label().to_string(),
                        })
                        .unwrap_or_default(),
                    None => String::new(),
                };
                cells.push(
                    Cell::from(origin).style(
                        if here.is_some_and(|c| {
                            c.gitops_differs || (c.value.is_none() && c.needs_value)
                        }) {
                            Style::default().fg(theme.warn)
                        } else {
                            muted
                        },
                    ),
                );
                Row::new(cells)
            })
            .collect();
        f.render_widget(Table::new(rows, widths.clone()).header(header), table_area);
        if let Some(edit) = &self.editing {
            let cols = Layout::horizontal(widths).spacing(1).split(Rect::new(
                table_area.x,
                table_area.y,
                table_area.width,
                1,
            ));
            if let Some(col_rect) = cols.get(self.col + 1) {
                let y = table_area.y + 1 + (pos - offset) as u16;
                if y < table_area.y + table_area.height {
                    let rect = Rect::new(col_rect.x, y, col_rect.width, 1);
                    edit.render(f, rect, Style::default().bg(theme.selection).fg(theme.fg));
                }
            }
        }
    }
}

impl View<Msg> for StoreEnvView {
    fn title(&self) -> &str {
        "env"
    }

    fn captures_input(&self) -> bool {
        self.editing.is_some() || self.filter_typing
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.editing.is_some() {
            return vec![("Enter", "save"), ("Esc", "cancel")];
        }
        if self.filter_typing {
            return vec![("Enter", "keep filter"), ("Esc", "clear")];
        }
        vec![
            ("hjkl", "cell"),
            ("Enter", "edit (fills a placeholder)"),
            ("*", "reveal"),
            ("a", "add key"),
            ("d", "delete key"),
            ("#", "mark secret"),
            ("c", "copy column into empty values"),
            // `t`: the one key the classic grid has no use for, kept
            // next to the mark it answers ("gitops differs").
            ("t", "take gitops value (gitops differs)"),
            ("r", "refresh from gitops"),
            ("y/p", "yank/paste"),
            ("/", "filter"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        drop(ws);
        let Some(g) = self.grid() else {
            empty_hint(f, area, "this project's env is not in the store", theme);
            return;
        };
        if let Some((env, key)) = self.ws.borrow_mut().jump.take() {
            if let Some(c) = g.col(env.as_str()) {
                self.col = c;
            }
            if let Some(r) = key.and_then(|k| g.row(&k)) {
                self.row = r;
            }
        }
        self.row = self.row.min(g.keys.len().saturating_sub(1));
        self.col = self.col.min(g.envs.len().saturating_sub(1));
        self.render_grid(f, area, &g, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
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
        let Some(g) = self.grid() else {
            return KeyOutcome::Pass;
        };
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
                    let vis = self.visible_rows(&g);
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
        let vis = self.visible_rows(&g);
        let pos = vis.iter().position(|&r| r == self.row).unwrap_or(0);
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Left if self.col == 0 => return KeyOutcome::Pass,
                Nav::Left => self.col -= 1,
                Nav::Right => self.col = (self.col + 1).min(g.envs.len().saturating_sub(1)),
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
                if let Some(c) = g.cell(self.row, self.col) {
                    // A secret stays masked while editing too; `*`
                    // first to see it.
                    let mut e = LineEdit::new(c.value.clone().unwrap_or_default());
                    e.masked = c.secret && self.mask();
                    self.editing = Some(e);
                }
            }
            KeyCode::Char('*') => self.reveal = !self.reveal,
            KeyCode::Char('#') => self.toggle_secret(),
            KeyCode::Char('t') => {
                let differs = g
                    .cell(self.row, self.col)
                    .is_some_and(|c| c.gitops_value.is_some() && c.gitops_value != c.value);
                if differs {
                    self.take_gitops();
                } else {
                    self.ws.borrow_mut().notice(
                        "t takes gitops's value where an edit differs from it; this one does not",
                    );
                }
            }
            KeyCode::Char('y') => {
                if let Some(v) = g.cell(self.row, self.col).and_then(|c| c.value.clone()) {
                    self.yanked = Some(v);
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
                        Some(Msg::Prompt(PromptId::StoreNewKey, v))
                    })
                    .hint("added blank to every env of the project"),
                ));
            }
            KeyCode::Char('d') => {
                let Some(k) = g.keys.get(self.row).cloned() else {
                    return KeyOutcome::Consumed;
                };
                let tx = self.tx.clone();
                let id = ConfirmId::StoreDeleteKey(k.clone());
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "delete key",
                    format!("Delete `{k}` from every env of `{}`?", g.slug),
                    true,
                    tx,
                    move |yes| Some(Msg::Confirm(id.clone(), yes)),
                )));
            }
            KeyCode::Char('c') => {
                let tx = self.tx.clone();
                let from = g.envs.get(self.col).cloned().unwrap_or_default();
                let hint = format!(
                    "{} — fills the empty values only; a value already there is kept",
                    g.envs.join(" | ")
                );
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new(format!("copy {from} column to"), "", tx, move |v| {
                        Some(Msg::Prompt(
                            PromptId::StoreCopyColumnTo { from: from.clone() },
                            v,
                        ))
                    })
                    .hint(hint),
                ));
            }
            KeyCode::Char('r') => {
                let Some(p) = self.ws.borrow().project().cloned() else {
                    return KeyOutcome::Consumed;
                };
                // A folder is read here; a repo through gh on a thread.
                super::sidebar::refresh_gitops(&self.ws, &self.tx, &p, None);
                self.invalidate();
            }
            KeyCode::Char('I' | 'E' | 'A' | 'S' | 's') => {
                self.ws.borrow_mut().notice(
                    "this project's env is in the store: Enter edits a cell, a adds a key, c copies a column, r reads gitops again",
                );
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Reload => {
                self.invalidate();
                true
            }
            Msg::Prompt(PromptId::StoreNewKey, Some(k)) => {
                let k = k.trim().to_string();
                let Some((p, _)) = self.selected() else {
                    return true;
                };
                let mut ws = self.ws.borrow_mut();
                let cfg = ws.cfg.clone();
                match storeenv::add_key(&ws.db, &cfg, &p, &k) {
                    Ok(n) => ws.notice(format!("added {k} to {n} env(s)")),
                    Err(e) => ws.error(format!("{e:#}")),
                }
                drop(ws);
                self.after_edit();
                if let Some(i) = self.grid().and_then(|g| g.row(&k)) {
                    self.row = i;
                }
                true
            }
            Msg::Confirm(ConfirmId::StoreDeleteKey(k), true) => {
                let Some((p, _)) = self.selected() else {
                    return true;
                };
                let mut ws = self.ws.borrow_mut();
                match storeenv::delete_key(&ws.db, &p, k) {
                    Ok(n) => ws.notice(format!("deleted {k} ({n} value(s))")),
                    Err(e) => ws.error(format!("{e:#}")),
                }
                drop(ws);
                self.after_edit();
                true
            }
            Msg::Prompt(PromptId::StoreCopyColumnTo { from }, Some(to)) => {
                let Some((p, app)) = self.selected() else {
                    return true;
                };
                let mut ws = self.ws.borrow_mut();
                let cfg = ws.cfg.clone();
                match storeenv::copy_column(&ws.db, &cfg, &p, app.as_ref(), from, to) {
                    Ok((filled, kept)) => ws.notice(format!(
                        "copied {from} → {}: {filled} empty value(s) filled, {kept} kept",
                        to.trim()
                    )),
                    Err(e) => ws.error(format!("{e:#}")),
                }
                drop(ws);
                self.after_edit();
                true
            }
            _ => false,
        }
    }
}
