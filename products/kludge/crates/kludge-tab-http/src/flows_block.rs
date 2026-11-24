//! The Flows block (8.9.0, plan `docs/plans/kludge-flows-section.md`):
//! the sidebar's section for flows (`flows.rs`), between the providers
//! block and the collections tree, modelled on `providers.rs`.
//!
//! Rows: the head (`- flows (3)`; `Enter` / `m` fold it), a row per flow
//! of every collection (`name  collection`), and - when requests were
//! saved with a flow id typed in - two dim lines `3 flows saved as
//! requests:` / `a moves them into Flows`. The block has its own cursor
//! (`FlowsState::cursor`: `Some(0)` the head, `Some(i + 1)` flow `i`,
//! `None` elsewhere); `k` on the tree's first row comes up into it, `k`
//! on its head goes on up into the providers block, `j` past its last
//! row goes down to the tree.
//!
//! On a flow: `Enter` / `l` / `o` open the request it fills with the flow
//! applied (its vars as request vars, its body, its headers; the tab
//! marked modified, nothing saved) - with two targets (executeflow and
//! previewWorkflow) a picker asks which; `d` deletes it (y asks). `a`
//! moves the flows saved as requests into Flows (`flows::adopt`: a
//! store backup first) after a `y`, on a worker. `r` reads them again.
//!
//! State is per session (the tab); [`HttpTab::poll_flows`] re-reads when
//! a flow or a collection was written anywhere in this process.

use std::sync::mpsc::{Receiver, TryRecvError};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::entries::{self, Entry};
use crate::flows;
use crate::popup::{PickKind, Popup};
use crate::profiles::SideView;
use crate::{HttpTab, Pane, Prompt, StatusKind};

/// Keys the block passes on to the tab (the area keys and globals), as
/// the providers block does; `a`, `d`, `r`, `m`, `o`, `l` are its own.
const PASS_KEYS: &str = "][}{xsSAHLECY'";

/// The Flows block's per-session state.
#[derive(Default)]
pub(crate) struct FlowsState {
    /// The block folded (`Enter` / `m` on its head).
    pub(crate) folded: bool,
    /// `Some(0)` = the head, `Some(i + 1)` = flow `i`; `None` = the tree or
    /// the providers block has the cursor.
    pub(crate) cursor: Option<usize>,
    /// Every flow, by collection then name.
    pub(crate) flows: Vec<Entry>,
    /// How many requests are flows saved as requests (`flows::adoptable`).
    pub(crate) adoptable: usize,
    /// `(entries, collections)` generations when read; `None` = not yet.
    seen: Option<(u64, u64)>,
    /// `a` + `y`: the adopt running on its worker.
    adopting: Option<Receiver<Result<flows::AdoptReport, String>>>,
    /// The first flow row drawn (scrolling).
    top: usize,
}

impl FlowsState {
    /// Rows the cursor moves over: the head, then (unfolded) each flow.
    pub(crate) fn rows(&self) -> usize {
        1 + if self.folded { 0 } else { self.flows.len() }
    }

    /// The flow on cursor row `at` (`at > 0`).
    fn at(&self, at: usize) -> Option<&Entry> {
        at.checked_sub(1).and_then(|i| self.flows.get(i))
    }
}

impl HttpTab {
    /// Read the flows (and how many requests could move) from the store.
    pub(crate) fn load_flows(&mut self) {
        let f = &mut self.flows;
        f.seen = Some((
            entries::entries_generation(),
            crate::import::collections_generation(),
        ));
        f.flows = entries::load_all(&*self.kv);
        f.adoptable = flows::adoptable(&*self.kv);
        let last = f.rows() - 1;
        if let Some(c) = f.cursor {
            f.cursor = Some(c.min(last));
        }
    }

    /// Read them once, the first time they are needed.
    fn ensure_flows(&mut self) {
        if self.flows.seen.is_none() {
            self.load_flows();
        }
    }

    /// `poll`: the flows again when a flow or a collection was written in
    /// this process; the adopt's result. Whether anything changed.
    pub(crate) fn poll_flows(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.flows.adopting {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.flows.adopting = None;
                    self.set_status("flows: the move stopped".into(), StatusKind::Error);
                    changed = true;
                }
                Ok(r) => {
                    self.flows.adopting = None;
                    changed = true;
                    self.adopt_done(r);
                }
            }
        }
        let now = (
            entries::entries_generation(),
            crate::import::collections_generation(),
        );
        if self.flows.seen.is_some_and(|s| s != now) {
            self.load_flows();
            changed = true;
        }
        changed
    }

    /// The adopt's result: the collections again, one status line.
    fn adopt_done(&mut self, r: Result<flows::AdoptReport, String>) {
        match r {
            Ok(report) => {
                self.tree.writes += 1;
                self.refresh_collections();
                self.tree.generation = crate::import::collections_generation();
                let kind = if report.skipped.is_empty() {
                    StatusKind::Info
                } else {
                    StatusKind::Error
                };
                let mut msg = format!("flows: {}", report.line());
                if let Some(s) = report.skipped.first() {
                    msg.push_str(&format!(
                        " - {}: {}",
                        s.request,
                        s.why.as_deref().unwrap_or("")
                    ));
                }
                self.set_status(msg, kind);
            }
            Err(e) => self.set_status(format!("flows: nothing moved: {e}"), StatusKind::Error),
        }
    }

    /// A key in the Collections view: the block's, when it has the cursor
    /// (every key but the area / global ones), or `k` on the tree's first
    /// row (any `j` / `k` on an empty tree). `true` when it took the key.
    pub(crate) fn flows_key(&mut self, key: KeyEvent) -> bool {
        self.ensure_flows();
        let Some(at) = self.flows.cursor else {
            let tree_rows = self.tree_rows().len();
            let up = matches!(key.code, KeyCode::Char('k') | KeyCode::Up);
            let down = matches!(key.code, KeyCode::Char('j') | KeyCode::Down);
            if (up && self.sidebar_cursor == 0) || (tree_rows == 0 && (up || down)) {
                self.flows.cursor = Some(self.flows.rows() - 1);
                return true;
            }
            return false;
        };
        let last = self.flows.rows() - 1;
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if at < last {
                    self.flows.cursor = Some(at + 1);
                } else if !self.tree_rows().is_empty() {
                    self.flows.cursor = None;
                    self.sidebar_cursor = 0;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if at > 0 {
                    self.flows.cursor = Some(at - 1);
                } else {
                    // On up into the providers block's last row.
                    self.flows.cursor = None;
                    self.providers.cursor = Some(self.providers_last_row());
                }
            }
            KeyCode::Char('g') | KeyCode::Home => self.flows.cursor = Some(0),
            KeyCode::Char('G') | KeyCode::End => self.flows.cursor = Some(last),
            KeyCode::Char('m') | KeyCode::Enter if at == 0 => {
                self.flows.folded = !self.flows.folded;
                self.flows.top = 0;
            }
            KeyCode::Char('r' | 'R') => {
                self.load_flows();
                let n = self.flows.flows.len();
                self.set_status(format!("flows: {n} in the store"), StatusKind::Info);
            }
            KeyCode::Enter | KeyCode::Char('l' | 'o') | KeyCode::Right if at > 0 => {
                if let Some(e) = self.flows.at(at).cloned() {
                    self.open_flow(&e);
                }
            }
            KeyCode::Char('d') if at > 0 => {
                if let Some(e) = self.flows.at(at) {
                    self.prompt = Some(Prompt::FlowDelete(e.collection.clone(), e.name.clone()));
                }
            }
            KeyCode::Char('a') => self.ask_adopt(),
            KeyCode::Char(c) if PASS_KEYS.contains(c) => return false,
            KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab => return false,
            _ => {}
        }
        true
    }

    /// `Enter` on a flow: the request it fills, with it applied - one
    /// target at once, several through a picker.
    fn open_flow(&mut self, e: &Entry) {
        let Some(col) = self.collections.iter().position(|c| c.name == e.collection) else {
            self.set_status(
                format!("flow {}: no collection {}", e.name, e.collection),
                StatusKind::Error,
            );
            return;
        };
        let reqs = flows::targets_of(&self.collections[col], e);
        match reqs.as_slice() {
            [] => self.set_status(
                format!(
                    "flow {}: no request of {} uses {} in its URL",
                    e.name,
                    e.collection,
                    e.sets()
                ),
                StatusKind::Error,
            ),
            [one] => self.apply_flow_on(col, *one, e),
            many => {
                let c = &self.collections[col];
                let items = many
                    .iter()
                    .map(|&r| {
                        let q = &c.requests[r];
                        format!("{} {}", q.method, flows::path_of(c, q))
                    })
                    .collect();
                self.popup = Some(Popup::pick(
                    format!("open flow {} on which request?", e.name),
                    items,
                    PickKind::FlowTarget {
                        col,
                        flow: e.name.clone(),
                        reqs: many.to_vec(),
                    },
                ));
            }
        }
    }

    /// Row `i` of the flow's target picker chosen.
    pub(crate) fn flow_target_chosen(&mut self, col: usize, flow: &str, reqs: &[usize], i: usize) {
        let Some(&req) = reqs.get(i) else {
            return;
        };
        let Some(c) = self.collections.get(col) else {
            return;
        };
        match entries::find(&*self.kv, &c.name, flow) {
            Some(e) => self.apply_flow_on(col, req, &e),
            None => self.set_status(format!("flow {flow} is gone"), StatusKind::Error),
        }
    }

    /// Open request `req` of `col` in its tab and fill it with flow `e`.
    pub(crate) fn apply_flow_on(&mut self, col: usize, req: usize, e: &Entry) {
        self.open_request_tab(col, req);
        if self.current != Some(crate::SidebarRef::Request { col, req }) {
            return;
        }
        self.fill_with_entry(e);
        self.say_flow_applied(e);
    }

    /// The status line after a flow was put into the tab in front.
    pub(crate) fn say_flow_applied(&mut self, e: &Entry) {
        let path = match self.current {
            Some(crate::SidebarRef::Request { col, req }) => self
                .collections
                .get(col)
                .and_then(|c| c.requests.get(req).map(|r| flows::path_of(c, r)))
                .unwrap_or_default(),
            _ => String::new(),
        };
        let what = e
            .row(false)
            .strip_prefix(&e.name)
            .unwrap_or_default()
            .trim()
            .to_string();
        self.set_status(
            format!(
                "flow {} applied to {path} ({what}) - send it; the tab is marked modified, nothing is saved",
                e.name
            ),
            StatusKind::Info,
        );
    }

    /// `y` on the delete question.
    pub(crate) fn delete_flow(&mut self, collection: &str, name: &str) {
        match entries::delete(&*self.kv, collection, name) {
            Ok(e) => {
                self.load_flows();
                self.set_status(
                    format!("flow {} deleted from {}", e.name, e.collection),
                    StatusKind::Info,
                );
            }
            Err(why) => self.set_status(why, StatusKind::Error),
        }
    }

    /// `a`: ask before moving the flows saved as requests.
    fn ask_adopt(&mut self) {
        if self.flows.adopting.is_some() {
            self.set_status("flows: already moving them".into(), StatusKind::Info);
            return;
        }
        self.load_flows();
        match self.flows.adoptable {
            0 => self.set_status(
                "flows: no request is a flow saved as a request".into(),
                StatusKind::Info,
            ),
            n => self.prompt = Some(Prompt::FlowsAdopt(n)),
        }
    }

    /// `y` on the move question: [`flows::adopt`] on a worker, the store
    /// backup first (the binary's; none installed: nothing moves).
    pub(crate) fn adopt_flows(&mut self) {
        let Some(backup) = flows::installed_backup() else {
            self.set_status(
                "flows: no store backup here - run kludge http flows adopt".into(),
                StatusKind::Error,
            );
            return;
        };
        let kv = self.kv.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("kludge-flows-adopt".into())
            .spawn(move || {
                // Background work: the store copy must not slow a frame.
                kludge_tab_api::qos::background_work();
                let tag = flows::backup_tag();
                let _ = tx.send(flows::adopt(&kv, false, &|| backup(&tag)));
            });
        match spawned {
            Ok(_) => {
                self.flows.adopting = Some(rx);
                self.set_status(
                    "flows: backing the store up, then moving them...".into(),
                    StatusKind::Info,
                );
            }
            Err(e) => self.set_status(format!("flows: {e}"), StatusKind::Error),
        }
    }

    /// Put the Flows block's cursor on flow `name` of `collection` (after
    /// a curl import made it), the sidebar focused on Collections.
    pub(crate) fn select_flow(&mut self, collection: &str, name: &str) {
        self.load_flows();
        let Some(i) = self
            .flows
            .flows
            .iter()
            .position(|e| e.collection == collection && e.name.eq_ignore_ascii_case(name))
        else {
            return;
        };
        self.flows.folded = false;
        self.flows.cursor = Some(i + 1);
        self.providers.cursor = None;
        self.side_view = SideView::Collections;
        self.focused = Pane::Sidebar;
    }

    /// Draw the block (between the providers block and the tree); the
    /// area left for the tree.
    pub(crate) fn render_flows(&mut self, frame: &mut Frame, area: Rect) -> Rect {
        if area.height < 4 {
            return area;
        }
        self.ensure_flows();
        let focused = self.focused == Pane::Sidebar;
        let sel = |on: bool| {
            if on && focused {
                Style::default()
                    .bg(Color::LightMagenta)
                    .fg(Color::Black)
                    .bold()
            } else if on {
                Style::default().bg(Color::DarkGray).fg(Color::Gray)
            } else {
                Style::default()
            }
        };
        let cursor = self.flows.cursor;
        // The flows get at most a third of the sidebar; they scroll.
        let room = (area.height / 3).saturating_sub(1).max(1) as usize;
        let children = if self.flows.folded {
            0
        } else {
            self.flows.flows.len().min(room)
        };
        if let Some(c) = cursor.filter(|c| *c > 0) {
            let i = c - 1;
            if i < self.flows.top {
                self.flows.top = i;
            } else if i >= self.flows.top + children.max(1) {
                self.flows.top = i + 1 - children.max(1);
            }
        }
        let f = &self.flows;
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines = Vec::with_capacity(2 + children);
        let mut head = vec![Span::styled(
            if f.folded { "+ flows" } else { "- flows" },
            sel(cursor == Some(0)).fg(Color::LightYellow),
        )];
        if f.flows.is_empty() {
            head.push(Span::styled("  (none: I imports a flow's curl)", dim));
        } else {
            head.push(Span::styled(format!("  ({})", f.flows.len()), dim));
        }
        if f.adopting.is_some() {
            head.push(Span::styled("  moving...", dim));
        }
        lines.push(Line::from(head));
        for (row, e) in f.flows.iter().enumerate().skip(f.top).take(children) {
            let style = sel(cursor == Some(row + 1));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(e.name.clone(), style.fg(Color::LightGreen)),
                Span::styled(format!("  {}", e.collection), dim),
            ]));
        }
        if f.adoptable > 0 {
            // Two short lines: the sidebar is narrow.
            let n = f.adoptable;
            let (s, them) = if n == 1 { ("", "it") } else { ("s", "them") };
            lines.push(Line::from(Span::styled(
                format!("  {n} flow{s} saved as request{s}:"),
                dim.italic(),
            )));
            lines.push(Line::from(Span::styled(
                format!("  a moves {them} into Flows"),
                dim.italic(),
            )));
        }
        let h = (lines.len() as u16).min(area.height);
        let block = Rect { height: h, ..area };
        frame.render_widget(Paragraph::new(lines), block);
        Rect {
            y: area.y + h,
            height: area.height - h,
            ..area
        }
    }

    /// The glyph guard's Flows states (kludge-core), in memory only:
    /// `list` (two flows, one request saved as a flow, the cursor on the
    /// first), `delete` (its delete question), `adopt` (the move
    /// question), `target` (the two-target picker).
    pub fn show_flows_sample(&mut self, which: &str) {
        let flow = |c: &str, n: &str| {
            let mut e = Entry::new(c, n);
            e.vars.insert("FLOWID".into(), n.into());
            e.body = Some("{\"a\": 1}".into());
            e.body_kind = Some("json".into());
            e
        };
        self.flows = FlowsState {
            flows: vec![
                flow("cfaas", "aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666"),
                flow("cfaas", "nightly"),
            ],
            adoptable: 1,
            seen: Some((
                entries::entries_generation(),
                crate::import::collections_generation(),
            )),
            cursor: Some(1),
            ..FlowsState::default()
        };
        self.prompt = None;
        self.popup = None;
        self.focused = Pane::Sidebar;
        self.side_view = SideView::Collections;
        self.providers.cursor = None;
        match which {
            "delete" => {
                self.prompt = Some(Prompt::FlowDelete("cfaas".into(), "nightly".into()));
            }
            "adopt" => self.prompt = Some(Prompt::FlowsAdopt(1)),
            "target" => {
                self.popup = Some(Popup::pick(
                    "open flow nightly on which request?",
                    vec![
                        "POST cfaas/executeflow".into(),
                        "POST cfaas/previewWorkflow".into(),
                    ],
                    PickKind::FlowTarget {
                        col: 0,
                        flow: "nightly".into(),
                        reqs: vec![0, 1],
                    },
                ));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "flows_block_tests.rs"]
mod tests;
