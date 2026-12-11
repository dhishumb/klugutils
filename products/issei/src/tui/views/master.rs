//! The env tab's **master** face (`m`): every key of every onboarded
//! project, one row per key, one column per env (`local`, `dit`, `xq1`,
//! `prod`, in the env order), each marked *common* (every project that
//! has it has the same value: shown), *differs* (how many projects) or
//! *secret* (masked until `*`), with the projects that use it.
//!
//! Enter on a key lists each project's value of it, per env; Enter on
//! one of those opens the project face on that cell (the project
//! selected, the env and key handed over in `Workspace::jump`). `S` sets
//! the key under the cursor, in the column's env, across apps: the store
//! env view's own `S` (its last step, the apps picker, and the write).
//!
//! It reads the master tables (`master_env`, `master_env_projects`),
//! which every store edit rebuilds; `r` rebuilds them now. Read only
//! otherwise; values are never logged.

use crate::tui::keys::{Key, TYPE, Table as Keys, k, quiet};
use std::collections::{BTreeMap, BTreeSet};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::Span,
    widgets::{Block, Cell, Paragraph, Row, Table, TableState},
};

use crate::{
    db::browse::MASK,
    projenv::{MasterRow, MasterValue},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{Msg, PromptId},
        theme::Theme,
        widgets::{Prompt, plain},
        workspace::Shared,
    },
};

use super::{ENV, Nav, empty_hint, nav, step, with_notice};

/// One key across every env.
#[derive(Clone, Debug)]
pub struct KeyRow {
    pub key: String,
    /// Env → its master row.
    pub cells: BTreeMap<String, MasterRow>,
    pub secret: bool,
    /// Every env's value is common.
    pub common: bool,
    pub used_by: BTreeSet<String>,
}

impl KeyRow {
    /// The status column: `common` / `differs`, then `secret`.
    pub fn status(&self) -> String {
        let s = if self.common { "common" } else { "differs" };
        if self.secret {
            format!("{s} secret")
        } else {
            s.to_string()
        }
    }
}

pub struct MasterView {
    ws: Shared,
    tx: UiSender<Msg>,
    loaded: bool,
    /// The env columns, in the env order.
    pub envs: Vec<String>,
    pub keys: Vec<KeyRow>,
    values: Vec<MasterValue>,
    row: usize,
    col: usize,
    /// Secrets shown (`*`).
    reveal: bool,
    filter: String,
    filtering: bool,
    /// The key whose per-project values are listed (Enter).
    detail: Option<String>,
    detail_row: usize,
    pending: Option<Box<dyn View<Msg>>>,
}

impl MasterView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            loaded: false,
            envs: Vec::new(),
            keys: Vec::new(),
            values: Vec::new(),
            row: 0,
            col: 0,
            reveal: false,
            filter: String::new(),
            filtering: false,
            detail: None,
            detail_row: 0,
            pending: None,
        }
    }

    /// Read the master tables again (on the next render).
    pub fn invalidate(&mut self) {
        self.loaded = false;
    }

    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let mut ws = self.ws.borrow_mut();
        let rows = match ws.db.master_env(None) {
            Ok(r) => r,
            Err(e) => {
                ws.error(format!("master list: {e:#}"));
                Vec::new()
            }
        };
        self.values = ws.db.master_env_values(None).unwrap_or_default();
        let order = ws.cfg.gitops.env_order.clone();
        drop(ws);
        let names: BTreeSet<String> = rows.iter().map(|r| r.env.clone()).collect();
        self.envs = crate::projenv::order_envs(&order, names);
        let mut by: BTreeMap<String, KeyRow> = BTreeMap::new();
        for r in rows {
            let k = by.entry(r.key.clone()).or_insert_with(|| KeyRow {
                key: r.key.clone(),
                cells: BTreeMap::new(),
                secret: false,
                common: true,
                used_by: BTreeSet::new(),
            });
            k.secret |= r.secret;
            k.common &= r.common;
            k.used_by.extend(r.used_by.iter().cloned());
            k.cells.insert(r.env.clone(), r);
        }
        self.keys = by.into_values().collect();
        self.row = self.row.min(self.keys.len().saturating_sub(1));
        self.col = self.col.min(self.envs.len().saturating_sub(1));
    }

    /// The listed keys (indices into `keys`), filtered.
    fn visible(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        (0..self.keys.len())
            .filter(|i| f.is_empty() || self.keys[*i].key.to_lowercase().contains(&f))
            .collect()
    }

    fn current(&self) -> Option<&KeyRow> {
        let vis = self.visible();
        vis.get(self.row.min(vis.len().saturating_sub(1)))
            .and_then(|i| self.keys.get(*i))
    }

    /// The per-project values of `key`, env by env.
    fn detail_rows(&self, key: &str) -> Vec<&MasterValue> {
        let mut v: Vec<&MasterValue> = self.values.iter().filter(|v| v.key == key).collect();
        v.sort_by_key(|m| {
            (
                self.envs
                    .iter()
                    .position(|e| *e == m.env)
                    .unwrap_or(usize::MAX),
                m.project.clone(),
            )
        });
        v
    }

    fn shown(&self, value: &str, secret: bool) -> String {
        if secret && !self.reveal {
            MASK.to_string()
        } else {
            value.to_string()
        }
    }

    /// Whether secrets are shown.
    pub fn revealed(&self) -> bool {
        self.reveal
    }

    /// Whether a key's values are listed.
    pub fn in_detail(&self) -> bool {
        self.detail.is_some()
    }

    /// One cell of the matrix as text.
    fn cell_text(&self, k: &KeyRow, env: &str) -> String {
        match k.cells.get(env) {
            None => String::new(),
            Some(r) if r.common => self.shown(r.value.as_deref().unwrap_or(""), r.secret),
            Some(r) => format!("≠ {} values", r.projects),
        }
    }

    /// Enter on a listed value: the project face, on that cell.
    fn open_cell(&mut self, v: &MasterValue) -> KeyOutcome<Msg> {
        let mut ws = self.ws.borrow_mut();
        let Some(pi) = ws.projects.iter().position(|p| p.slug == v.project) else {
            ws.error(format!("{} is no longer stored", v.project));
            return KeyOutcome::Consumed;
        };
        ws.select_project(pi);
        ws.side.on_app = false;
        ws.side.focus = false;
        ws.jump = Some((v.env.clone(), Some(v.key.clone())));
        KeyOutcome::Goto(ENV)
    }

    /// `S`: the value (masked for a secret), then the store env view's
    /// own last step (which apps) and write.
    fn set_across(&mut self) -> KeyOutcome<Msg> {
        let Some(k) = self.current().cloned() else {
            return KeyOutcome::Consumed;
        };
        let Some(env) = self.envs.get(self.col).cloned() else {
            return KeyOutcome::Consumed;
        };
        let initial = k
            .cells
            .get(&env)
            .filter(|r| r.common && !r.secret)
            .and_then(|r| r.value.clone())
            .unwrap_or_default();
        let key = k.key.clone();
        let env2 = env.clone();
        KeyOutcome::Overlay(Box::new(
            Prompt::new(
                format!("set {key} in {env}: value"),
                initial,
                self.tx.clone(),
                move |v| {
                    v.map(|value| {
                        Msg::Prompt(PromptId::StoreSetAcrossEnv { key, value }, Some(env2))
                    })
                },
            )
            .masked(k.secret || crate::envfile::is_secret_key(&k.key))
            .hint("then which apps (the env is the column's)"),
        ))
    }

    fn render_matrix(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let vis = self.visible();
        let muted = Style::default().fg(theme.muted);
        let n_projects: BTreeSet<&String> =
            self.keys.iter().flat_map(|k| k.used_by.iter()).collect();
        let title = format!(
            " master env — {} key(s) across {} project(s){}{} ",
            vis.len(),
            n_projects.len(),
            if self.filtering || !self.filter.is_empty() {
                format!("  /{}", self.filter)
            } else {
                String::new()
            },
            if self.reveal { "  secrets shown" } else { "" },
        );
        let block = Block::bordered().title(title).border_style(muted);
        if self.keys.is_empty() {
            let inner = block.inner(area);
            f.render_widget(block, area);
            empty_hint(
                f,
                inner,
                "no onboarded project has env values yet (o on a project, projects tab)",
                theme,
            );
            return;
        }
        let key_w = self
            .keys
            .iter()
            .map(|k| crate::tui::text::width(&k.key))
            .max()
            .unwrap_or(4)
            .clamp(4, 26) as u16;
        let mut env_w: Vec<u16> = self
            .envs
            .iter()
            .map(|e| {
                self.keys
                    .iter()
                    .map(|k| crate::tui::text::width(&self.cell_text(k, e)))
                    .chain([crate::tui::text::width(e)])
                    .max()
                    .unwrap_or(4)
                    .clamp(4, 18) as u16
            })
            .collect();
        // A narrow terminal: the env columns give way first (to 4 each),
        // then the key column (to 8), so every column keeps its place
        // and a cut value ends in `…`.
        let avail = area.width.saturating_sub(2);
        let gaps = env_w.len() as u16 + 2;
        let budget = avail.saturating_sub(key_w + 14 + gaps + 8);
        if env_w.iter().sum::<u16>() > budget && !env_w.is_empty() {
            let each = (budget / env_w.len() as u16).max(4);
            for w in &mut env_w {
                *w = (*w).min(each);
            }
        }
        let key_w = key_w.min(
            avail
                .saturating_sub(14 + gaps + 8 + env_w.iter().sum::<u16>())
                .max(8),
        );
        let mut widths = vec![Constraint::Length(key_w), Constraint::Length(14)];
        widths.extend(env_w.iter().map(|w| Constraint::Length(*w)));
        widths.push(Constraint::Min(8));
        // What `used by` gets: the inner width less the other columns
        // and the one-column gaps between them.
        let fixed: u16 = key_w + 14 + env_w.iter().sum::<u16>() + env_w.len() as u16 + 2;
        let used_w = (area.width.saturating_sub(2).saturating_sub(fixed) as usize).max(8);
        let cut = crate::tui::text::truncate;
        let mut header: Vec<Cell> = vec![Cell::from("key"), Cell::from("status")];
        for (i, e) in self.envs.iter().enumerate() {
            let style = if i == self.col {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            header.push(Cell::from(e.clone()).style(style));
        }
        header.push(Cell::from("used by"));
        let rows: Vec<Row> = vis
            .iter()
            .map(|i| {
                let k = &self.keys[*i];
                let status_color = if k.secret {
                    theme.warn
                } else if k.common {
                    theme.ok
                } else {
                    theme.accent
                };
                let mut cells = vec![
                    Cell::from(cut(&k.key, key_w as usize))
                        .style(Style::default().add_modifier(Modifier::BOLD)),
                    Cell::from(k.status()).style(Style::default().fg(status_color)),
                ];
                for (c, e) in self.envs.iter().enumerate() {
                    let t = self.cell_text(k, e);
                    let mut s = if k.cells.get(e).is_some_and(|r| !r.common) {
                        Style::default().fg(theme.accent)
                    } else {
                        Style::default()
                    };
                    if c == self.col {
                        s = s.add_modifier(Modifier::UNDERLINED);
                    }
                    cells.push(Cell::from(cut(&t, env_w[c] as usize)).style(s));
                }
                cells.push(
                    Cell::from(cut(
                        &k.used_by.iter().cloned().collect::<Vec<_>>().join(", "),
                        used_w,
                    ))
                    .style(muted),
                );
                Row::new(cells)
            })
            .collect();
        let table = Table::new(rows, widths)
            .header(
                Row::new(header).style(
                    Style::default()
                        .fg(theme.muted)
                        .add_modifier(Modifier::BOLD),
                ),
            )
            .row_highlight_style(Style::default().bg(theme.selection))
            .block(block);
        let mut st =
            TableState::default().with_selected(Some(self.row.min(vis.len().saturating_sub(1))));
        f.render_stateful_widget(table, area, &mut st);
    }

    fn render_detail(&mut self, f: &mut Frame, area: Rect, key: &str, theme: &Theme) {
        let muted = Style::default().fg(theme.muted);
        let rows = self.detail_rows(key);
        let block = Block::bordered()
            .title(format!(
                " {key} — each project's value ({}){} ",
                rows.len(),
                if self.reveal { "  secrets shown" } else { "" }
            ))
            .border_style(muted);
        if rows.is_empty() {
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(Paragraph::new(Span::styled("no values", muted)), inner);
            return;
        }
        let proj_w = rows
            .iter()
            .map(|v| crate::tui::text::width(&v.project))
            .max()
            .unwrap_or(7)
            .clamp(7, 28) as u16;
        // The value column: the inner width less env, project, the mark
        // and the three gaps.
        let value_w = (area.width.saturating_sub(2 + 8 + proj_w + 6 + 3) as usize).max(10);
        let cut = crate::tui::text::truncate;
        let table_rows: Vec<Row> = rows
            .iter()
            .map(|v| {
                Row::new(vec![
                    Cell::from(cut(&v.env, 8)),
                    Cell::from(cut(&v.project, proj_w as usize)),
                    Cell::from(cut(&self.shown(&v.value, v.secret), value_w)),
                    Cell::from(if v.secret { "secret" } else { "" })
                        .style(Style::default().fg(theme.warn)),
                ])
            })
            .collect();
        let table = Table::new(
            table_rows,
            [
                Constraint::Length(8),
                Constraint::Length(proj_w),
                Constraint::Min(10),
                Constraint::Length(6),
            ],
        )
        .header(
            Row::new(["env", "project", "value", ""]).style(
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::BOLD),
            ),
        )
        .row_highlight_style(Style::default().bg(theme.selection))
        .block(block);
        let mut st = TableState::default()
            .with_selected(Some(self.detail_row.min(rows.len().saturating_sub(1))));
        f.render_stateful_widget(table, area, &mut st);
    }
}

const MATRIX_ROWS: &[Key] = &[
    k("Enter", "values", "each project's value of the key"),
    k("/", "filter", "filter the keys as you type"),
    k(
        "S",
        "across",
        "set the key in the column's env, across apps",
    ),
    k("*", "reveal", "show or mask secret values"),
    k("r", "rebuild", "rebuild the master list"),
    k("m, Esc", "project", "back to the project face"),
    k("!", "lint", "lint: the findings list"),
    quiet("h/l, Left/Right", "the env column"),
];

const VALUES_ROWS: &[Key] = &[
    k(
        "Enter, l, Right",
        "open",
        "open the cell in the project face",
    ),
    k("*", "reveal", "show or mask secret values"),
    k("h, Left, Esc", "back", "back to the keys"),
    k("m", "project", "the project face"),
    k("!", "lint", "lint: the findings list"),
];

const FILTER_ROWS: &[Key] = &[
    k(TYPE, "filter", "filter the keys: every word must match"),
    quiet("Backspace", "delete the filter's last character"),
    k("Enter", "keep", "keep the filter"),
    k("Esc", "clear", "clear the filter"),
];

/// The env tab's master list.
pub static MATRIX: Keys = Keys {
    here: "env › master",
    parts: &[MATRIX_ROWS],
};

/// One key's value in each project.
pub static VALUES: Keys = Keys {
    here: "env › master values",
    parts: &[VALUES_ROWS],
};

/// The master list's filter, being typed.
pub static FILTER: Keys = Keys {
    here: "env › master filter",
    parts: &[FILTER_ROWS],
};

impl View<Msg> for MasterView {
    fn title(&self) -> &str {
        "master"
    }

    fn keys(&self) -> &'static Keys {
        if self.filtering {
            &FILTER
        } else if self.detail.is_some() {
            &VALUES
        } else {
            &MATRIX
        }
    }

    fn captures_input(&self) -> bool {
        self.filtering
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.load();
        let area = {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        match self.detail.clone() {
            Some(k) => self.render_detail(f, area, &k, theme),
            None => self.render_matrix(f, area, theme),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        // A key before the first draw after a change acts on the rows
        // the draw would show.
        self.load();
        if self.filtering {
            match key.code {
                KeyCode::Char(c) if plain(&key) => self.filter.push(c),
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.clear();
                }
                _ => {}
            }
            self.row = 0;
            return KeyOutcome::Consumed;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if key.code == KeyCode::Char('*') {
            self.reveal = !self.reveal;
            return KeyOutcome::Consumed;
        }
        if let Some(k) = self.detail.clone() {
            let rows: Vec<MasterValue> = self.detail_rows(&k).into_iter().cloned().collect();
            if let Some(nv) = nav(&key) {
                match nv {
                    Nav::Left => self.detail = None,
                    Nav::Right => {
                        if let Some(v) = rows.get(self.detail_row) {
                            return self.open_cell(v);
                        }
                    }
                    nv => {
                        if let Some(r) = step(self.detail_row, rows.len(), nv) {
                            self.detail_row = r;
                        }
                    }
                }
                return KeyOutcome::Consumed;
            }
            return match key.code {
                KeyCode::Esc => {
                    self.detail = None;
                    KeyOutcome::Consumed
                }
                KeyCode::Enter => match rows.get(self.detail_row) {
                    Some(v) => self.open_cell(v),
                    None => KeyOutcome::Consumed,
                },
                _ => KeyOutcome::Pass,
            };
        }
        let n = self.visible().len();
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Left => {
                    if self.col == 0 {
                        return KeyOutcome::Pass;
                    }
                    self.col -= 1;
                }
                Nav::Right => {
                    if self.col + 1 < self.envs.len() {
                        self.col += 1;
                    }
                }
                nv => {
                    if let Some(r) = step(self.row, n, nv) {
                        self.row = r;
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Enter => {
                if let Some(k) = self.current() {
                    self.detail = Some(k.key.clone());
                    self.detail_row = 0;
                }
            }
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('S') => return self.set_across(),
            KeyCode::Char('r') => {
                let mut ws = self.ws.borrow_mut();
                match ws.db.rebuild_master() {
                    Ok(n) => ws.notice(format!("master list rebuilt: {n} row(s)")),
                    Err(e) => ws.error(format!("master list: {e:#}")),
                }
                drop(ws);
                self.loaded = false;
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_paste(&mut self, s: &str) -> bool {
        if self.filtering {
            self.filter.push_str(s.trim());
            return true;
        }
        false
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        if matches!(msg, Msg::Reload | Msg::Picked(..)) {
            self.loaded = false;
            return true;
        }
        false
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take()
    }
}
