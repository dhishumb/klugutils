//! The Env tab for a project that takes its env from the store
//! (onboarded with a gitops folder): every key × `local` and each
//! gitops environment, as a launch writes them (`projenv::resolve`),
//! read-only. Secrets are always masked here. `local` is the dev
//! environment with the selected app's host and port local.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Cell, Paragraph, Row, Table},
};

use crate::{
    projenv,
    tui::{theme::Theme, workspace::Workspace},
};

const MASK: &str = "••••••••";

/// What the grid shows, read from the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grid {
    pub slug: String,
    pub app: Option<String>,
    pub gitops: String,
    pub dev: String,
    /// Column names: `local` (when it can be derived) then the gitops
    /// environments.
    pub envs: Vec<String>,
    pub keys: Vec<String>,
    /// `cells[key][env]`: the value and whether it is secret.
    pub cells: Vec<Vec<Option<(String, bool)>>>,
    /// How `local` came to be.
    pub local: Option<String>,
    pub problem: Option<String>,
}

/// The grid for the selected project, or `None` when it does not take
/// its env from the store (the classic grid shows instead).
pub fn load(ws: &Workspace) -> Option<Grid> {
    let p = ws.project()?;
    let pid = p.id?;
    let o = ws.db.onboarding(pid).ok()??;
    if o.library {
        return None;
    }
    let envs = ws.db.project_envs(pid).ok()?;
    if envs.is_empty() {
        return None;
    }
    let layout = projenv::layout_for(&ws.cfg, &o);
    let app = ws.app();
    let mut g = Grid {
        slug: p.slug.clone(),
        app: app.map(|a| a.app_id.clone()),
        gitops: o
            .gitops_path
            .as_ref()
            .map(|g| g.display().to_string())
            .unwrap_or_default(),
        dev: layout.dev_env.clone(),
        ..Default::default()
    };
    let mut cols: Vec<(String, Vec<crate::model::EnvVar>)> = Vec::new();
    match projenv::resolve(&ws.db, &ws.cfg, p, app, projenv::LOCAL) {
        Ok(r) => {
            g.local = Some(r.label.clone());
            cols.push((projenv::LOCAL.into(), r.vars));
        }
        Err(e) => g.problem = Some(format!("local: {e:#}")),
    }
    for e in &envs {
        match projenv::resolve(&ws.db, &ws.cfg, p, app, &e.name) {
            Ok(r) => cols.push((e.name.clone(), r.vars)),
            Err(err) => g.problem = Some(format!("{}: {err:#}", e.name)),
        }
    }
    for (_, vars) in &cols {
        for v in vars {
            if !g.keys.contains(&v.key) {
                g.keys.push(v.key.clone());
            }
        }
    }
    g.envs = cols.iter().map(|(n, _)| n.clone()).collect();
    g.cells = g
        .keys
        .iter()
        .map(|k| {
            cols.iter()
                .map(|(_, vars)| {
                    vars.iter()
                        .find(|v| &v.key == k)
                        .map(|v| (v.value.clone(), v.secret))
                })
                .collect()
        })
        .collect();
    Some(g)
}

/// Draw the grid with `row` highlighted (when `cursor`).
pub fn render(f: &mut Frame, area: Rect, g: &Grid, row: usize, cursor: bool, theme: &Theme) {
    let block = Block::bordered()
        .title(format!(
            " {}{} — env from the store (launches use it) ",
            g.slug,
            g.app
                .as_ref()
                .map(|a| format!(" / {a}"))
                .unwrap_or_default()
        ))
        .border_style(Style::default().fg(theme.muted));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let muted = Style::default().fg(theme.muted);
    let mut head = vec![Line::from(vec![
        Span::styled("gitops ", muted),
        Span::raw(g.gitops.clone()),
    ])];
    head.push(Line::from(Span::styled(
        match &g.local {
            Some(l) => format!("dev = {}   {l}", g.dev),
            None => format!("dev = {}", g.dev),
        },
        muted,
    )));
    if let Some(p) = &g.problem {
        head.push(Line::from(Span::styled(
            p.clone(),
            Style::default().fg(theme.warn),
        )));
    }
    let foot = "secrets come from the project's .env and stay masked · r reads gitops again · o on the project row changes its answers";
    let [top, table_area, bottom] = Layout::vertical([
        Constraint::Length(head.len() as u16),
        Constraint::Min(2),
        Constraint::Length(1),
    ])
    .areas(inner);
    f.render_widget(Paragraph::new(head), top);
    f.render_widget(Paragraph::new(Span::styled(foot, muted)), bottom);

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
    let header = Row::new(
        std::iter::once(Cell::from("key")).chain(g.envs.iter().map(|e| {
            let label = if e == projenv::LOCAL {
                format!("{e} (← {})", g.dev)
            } else {
                e.clone()
            };
            Cell::from(label)
        })),
    )
    .style(muted.add_modifier(Modifier::BOLD));
    let body_h = table_area.height.saturating_sub(1) as usize;
    let offset = row.saturating_sub(body_h.saturating_sub(1));
    let rows: Vec<Row> = g
        .keys
        .iter()
        .enumerate()
        .skip(offset)
        .map(|(i, k)| {
            let secret = g.cells[i].iter().flatten().any(|(_, s)| *s);
            let mut cells = vec![Cell::from(Line::from(vec![
                Span::styled(k.clone(), Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(
                    if secret { " s" } else { "" },
                    Style::default().fg(theme.warn),
                ),
            ]))];
            for c in &g.cells[i] {
                cells.push(match c {
                    Some((_, true)) => Cell::from(MASK).style(muted),
                    Some((v, false)) if v.is_empty() => Cell::from("·").style(muted),
                    Some((v, false)) => Cell::from(v.clone()),
                    None => Cell::from("—").style(muted),
                });
            }
            let r = Row::new(cells);
            if cursor && i == row {
                r.style(Style::default().bg(theme.selection))
            } else {
                r
            }
        })
        .collect();
    f.render_widget(Table::new(rows, widths).header(header), table_area);
}
