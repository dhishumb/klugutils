//! The VS Code layout of a project being debugged (`kludge debug
//! --project`, `debug_project.rs`): a header row (the apps and their
//! states, the step keys), the code with a side column (Variables, Watch,
//! Call Stack, Breakpoints - shown at a stop, hidden while everything
//! runs, `<leader> d k` pins it), and a full-width bottom panel of one
//! third of the height with three tabs: OUTPUT (the apps' output from
//! Issei's events, one app or all of them), DEBUG CONSOLE (the front
//! app's debugger console and REPL) and ISSEI (Issei's own lines).
//!
//! The bottom panel is the debug panel's Output pane
//! (`DapPaneFocus::Output`); the side panes are its Variables / Watches /
//! Stack panes, so every key of the single-session panel works here.

use super::*;
use crate::debug_project::BottomTab;

/// The side column's width: 35% of the middle, within these.
const SIDE_MIN: u16 = 24;
const SIDE_MAX: u16 = 50;
/// The code keeps at least this many columns beside the side column
/// (else the explorer makes room; with no room still, the side column
/// shows only when one of its panes has the keys, and then over the code).
const CODE_MIN: u16 = 50;
/// The bottom panel's least height.
const BOTTOM_MIN: u16 = 4;
/// Under this height the side column stacks Variables and Call Stack only.
const SIDE_FULL_ROWS: u16 = 12;

/// The bottom panel's height for a body of `body` rows: a third, moved by
/// `delta` (`=` / `-`), at least [`BOTTOM_MIN`], leaving three rows.
pub(crate) fn bottom_rows(body: u16, delta: i16) -> u16 {
    let third = body as i32 / 3 + delta as i32;
    let max = (body as i32 - 3).max(BOTTOM_MIN as i32);
    third.clamp(BOTTOM_MIN as i32, max).min(body as i32) as u16
}

/// The side column's width in a middle of `width` columns, or `None`
/// when the code would keep fewer than [`CODE_MIN`].
pub(crate) fn side_width(width: u16) -> Option<u16> {
    let w = ((width as u32 * 35 / 100) as u16).clamp(SIDE_MIN, SIDE_MAX);
    (width.saturating_sub(w) >= CODE_MIN).then_some(w)
}

impl EditorTab {
    /// Whether the side column shows: an app stopped, pinned, or one of
    /// its panes has the keys.
    pub(crate) fn project_side_wanted(&self) -> bool {
        let pinned = self.project.as_ref().is_some_and(|p| p.pinned);
        let side_focused = matches!(
            self.dap_pane_focus,
            DapPaneFocus::Variables | DapPaneFocus::Watches | DapPaneFocus::Stack
        );
        matches!(self.dap_state, DapState::Stopped { .. }) || pinned || side_focused
    }

    /// The whole tab in project mode.
    pub(crate) fn render_project(&mut self, frame: &mut Frame, area: Rect) {
        let v = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(area);
        if let Some(p) = self.project.as_ref() {
            let spans = self.project_header(p);
            frame.render_widget(Paragraph::new(Line::from(spans)), v[0]);
        }
        let body = v[1];
        self.dap_body_rows = body.height;
        let focus = self.dap_pane_focus;
        if self.dap_pane_max && focus != DapPaneFocus::None {
            // Zoomed: the bottom panel, or the side pane, takes the body.
            if focus == DapPaneFocus::Output {
                self.render_project_bottom(frame, body);
            } else {
                self.render_dap_pane(frame, body, focus, focus, false);
            }
        } else {
            let delta = self.project.as_ref().map_or(0, |p| p.rows_delta);
            let bottom_h = bottom_rows(body.height, delta);
            let m =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(bottom_h)]).split(body);
            self.render_project_middle(frame, m[0]);
            self.render_project_bottom(frame, m[1]);
        }
        self.render_status(frame, v[2]);
    }

    /// Explorer | code (buffer bar + panes) | side column.
    fn render_project_middle(&mut self, frame: &mut Frame, area: Rect) {
        let side_wanted = self.project_side_wanted();
        let mut explorer_w = self.explorer.as_ref().map(|ex| ex.width.min(area.width));
        // A stop in a narrow terminal: the explorer (when it does not have
        // the keys) makes room for the side column; it is back once the
        // column hides.
        if side_wanted
            && !self.explorer_focused
            && let Some(w) = explorer_w
            && side_width(area.width - w).is_none()
            && side_width(area.width).is_some()
        {
            explorer_w = None;
        }
        if let (Some(w), Some(ex)) = (explorer_w, self.explorer.as_ref()) {
            ex.render(frame, Rect { width: w, ..area }, self.explorer_focused);
        }
        let rest = match explorer_w {
            Some(w) => Rect {
                x: area.x + w,
                width: area.width - w,
                ..area
            },
            None => area,
        };
        let side_focused = matches!(
            self.dap_pane_focus,
            DapPaneFocus::Variables | DapPaneFocus::Watches | DapPaneFocus::Stack
        );
        let (code, side) = match (side_wanted, side_width(rest.width)) {
            (true, Some(w)) => {
                let c =
                    Layout::horizontal([Constraint::Fill(1), Constraint::Length(w)]).split(rest);
                (Some(c[0]), Some(c[1]))
            }
            // No room beside the code: the side column only while it has
            // the keys, over the code.
            (true, None) if side_focused => (None, Some(rest)),
            _ => (Some(rest), None),
        };
        if let Some(code) = code {
            self.render_project_code(frame, code);
        }
        if let Some(side) = side {
            self.render_project_side(frame, side);
        }
    }

    /// The buffer bar and the panes, or the empty state.
    fn render_project_code(&mut self, frame: &mut Frame, area: Rect) {
        if self.layout.is_none() {
            self.render_empty(frame, area);
            return;
        }
        let c = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
        self.render_buffer_bar(frame, c[0]);
        if self.md_preview.is_some() && c[1].width >= 20 {
            let cols =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Fill(1)]).split(c[1]);
            self.render_layout(frame, cols[0]);
            self.render_preview_pane(frame, cols[1]);
        } else {
            self.render_layout(frame, c[1]);
        }
    }

    /// Variables, Watch, Call Stack, Breakpoints stacked.
    fn render_project_side(&mut self, frame: &mut Frame, area: Rect) {
        let focus = self.dap_pane_focus;
        if area.height < SIDE_FULL_ROWS {
            let r = Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)]).split(area);
            self.render_dap_pane(frame, r[0], DapPaneFocus::Variables, focus, false);
            self.render_dap_pane(frame, r[1], DapPaneFocus::Stack, focus, false);
            return;
        }
        let r = Layout::vertical([
            Constraint::Fill(2),
            Constraint::Fill(1),
            Constraint::Fill(1),
            Constraint::Fill(1),
        ])
        .split(area);
        self.render_dap_pane(frame, r[0], DapPaneFocus::Variables, focus, false);
        self.render_dap_pane(frame, r[1], DapPaneFocus::Watches, focus, false);
        self.render_dap_pane(frame, r[2], DapPaneFocus::Stack, focus, false);
        self.render_project_breakpoints(frame, r[3]);
    }

    /// Every breakpoint, `file:line`, relative to the project root.
    fn render_project_breakpoints(&self, frame: &mut Frame, area: Rect) {
        let n: usize = self.breakpoints.values().map(|m| m.len()).sum();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" Breakpoints ({n}) "))
            .border_style(self.dap_pane_border_style(false));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let root = self.current_project_root.clone();
        let mut lines: Vec<Line> = Vec::new();
        for (path, rows) in &self.breakpoints {
            let shown = root
                .as_ref()
                .and_then(|r| path.strip_prefix(r).ok())
                .unwrap_or(path);
            for (line, meta) in rows {
                let mut text = format!("{}:{line}", shown.display());
                if meta.condition.is_some() {
                    text.push_str("  if");
                }
                if meta.log_message.is_some() {
                    text.push_str("  log");
                }
                lines.push(Line::from(Span::raw(text)));
            }
        }
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                "none - F9 sets one on the cursor line",
                Style::default().fg(Color::DarkGray),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// The bottom panel: tabs, the source selector, the tab's text.
    pub(crate) fn render_project_bottom(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.dap_pane_focus == DapPaneFocus::Output;
        let Some(p) = self.project.as_ref() else {
            return;
        };
        let tab = p.tab;
        let src = self.project_source_word(p);
        let mut title = vec![Span::raw(" ")];
        for (t, name, key) in [
            (BottomTab::Output, "OUTPUT", "o"),
            (BottomTab::Console, "DEBUG CONSOLE", "c"),
            (BottomTab::Issei, "ISSEI", "i"),
        ] {
            let style = if t == tab {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            title.push(Span::styled(format!(" {name} "), style));
            if focused {
                title.push(Span::styled(
                    format!("{key} "),
                    Style::default().fg(Color::DarkGray),
                ));
            } else {
                title.push(Span::raw(" "));
            }
        }
        let right = if focused {
            match tab {
                BottomTab::Output => format!(" {src} v  s source  f zoom  Esc "),
                BottomTab::Console => " : repl  t protocol  f zoom  Esc ".to_string(),
                BottomTab::Issei => " f zoom  Esc ".to_string(),
            }
        } else {
            match tab {
                BottomTab::Output => format!(" {src} v  <leader> d t focus "),
                _ => " <leader> d t focus ".to_string(),
            }
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from(title))
            .title_top(Line::from(right).right_aligned())
            .border_style(self.dap_pane_border_style(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if tab == BottomTab::Console {
            if self.dap_console.doc.text.is_empty() && self.dap_repl.is_none() {
                placeholder(
                    frame,
                    inner,
                    "the front app's debugger messages; : evaluates an expression (focus: <leader> d t)",
                );
            } else {
                self.render_dap_console_in(frame, inner, focused);
            }
            return;
        }
        let Some(p) = self.project.as_mut() else {
            return;
        };
        let empty = match tab {
            BottomTab::Output => p.output.doc.text.is_empty(),
            _ => p.issei.doc.text.is_empty(),
        };
        if empty {
            let note = match tab {
                BottomTab::Output if p.down => "no output - the apps are stopped".to_string(),
                BottomTab::Output => format!("no output from {src} yet (s picks another app)"),
                _ => "issei has said nothing yet".to_string(),
            };
            placeholder(frame, inner, &note);
            return;
        }
        let (pane, rows) = match tab {
            BottomTab::Output => (&mut p.output, &p.output_rows),
            _ => (&mut p.issei, &p.issei_rows),
        };
        pane.render(
            frame,
            inner,
            focused,
            false,
            Some(&|row, text| match rows.get(row) {
                Some(r) => r.paint(text),
                None => vec![(0, text.len(), Style::default())],
            }),
        );
    }

    /// A key while the bottom panel has the keys; `None` hands it to the
    /// single-session Output pane's code (the console tab's `:` and `t`).
    pub(crate) fn project_bottom_key(&mut self, key: KeyEvent) -> Option<bool> {
        let p = self.project.as_mut()?;
        let tab = p.tab;
        let busy = match p.pane_mut() {
            Some((pane, _)) => pane.busy(),
            None => self.dap_view_pane().busy(),
        };
        if !busy && key.modifiers == KeyModifiers::NONE {
            let switch = match key.code {
                KeyCode::Char('o') => Some(BottomTab::Output),
                KeyCode::Char('c') => Some(BottomTab::Console),
                KeyCode::Char('i') => Some(BottomTab::Issei),
                _ => None,
            };
            if let Some(t) = switch {
                if let Some(p) = self.project.as_mut() {
                    p.tab = t;
                }
                return Some(true);
            }
            match key.code {
                KeyCode::Char(c) if c == self.leader_char => {
                    self.leader_pending = true;
                    return Some(true);
                }
                KeyCode::Char('s') => {
                    self.project_cycle_source();
                    return Some(true);
                }
                KeyCode::Char('f') => {
                    self.dap_toggle_zoom();
                    return Some(true);
                }
                KeyCode::Char('=') => {
                    self.dap_resize_panel(2);
                    return Some(true);
                }
                KeyCode::Char('-') => {
                    self.dap_resize_panel(-2);
                    return Some(true);
                }
                _ => {}
            }
        }
        if tab == BottomTab::Console {
            return None;
        }
        let regs = self.registers.clone();
        let p = self.project.as_mut()?;
        let (pane, _) = p.pane_mut()?;
        match pane.key(&key, &regs) {
            PaneKey::Pass => match key.code {
                KeyCode::Esc => {
                    if pane.view.search.take().is_none() {
                        self.dap_leave_panel();
                    }
                }
                KeyCode::Char('q') => self.dap_leave_panel(),
                KeyCode::Tab => self.dap_focus_next(),
                _ => {}
            },
            PaneKey::Done => {}
            PaneKey::Note(n) => self.set_status(n, StatusKind::Info),
            PaneKey::Error(e) => self.set_status(e, StatusKind::Error),
        }
        // Following the tail: on while the cursor is on the last line.
        if let Some(p) = self.project.as_mut()
            && let Some((pane, follow)) = p.pane_mut()
        {
            let last = pane.doc.lines().saturating_sub(1);
            *follow = pane.view.cursor >= last;
        }
        Some(true)
    }

    /// `=` / `-` on the bottom panel: its rows over a third of the body.
    pub(crate) fn project_resize(&mut self, by: i16) {
        let body = self.dap_body_rows;
        let Some(p) = self.project.as_mut() else {
            return;
        };
        let now = bottom_rows(body, p.rows_delta) as i16;
        let want = bottom_rows(body, p.rows_delta + by) as i16;
        if want != now {
            p.rows_delta += want - now;
        }
        let rows = bottom_rows(body, p.rows_delta);
        self.set_status(format!("debug panel: {rows} rows"), StatusKind::Info);
    }
}

/// A dim line in an empty tab.
fn placeholder(frame: &mut Frame, area: Rect, text: &str) {
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text.to_string(),
            Style::default().fg(Color::DarkGray),
        ))),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bottom_panel_is_a_third_and_the_side_column_needs_room() {
        assert_eq!(bottom_rows(39, 0), 13);
        assert_eq!(bottom_rows(39, 4), 17);
        assert_eq!(bottom_rows(39, -40), BOTTOM_MIN);
        assert_eq!(bottom_rows(10, 40), 7);
        assert_eq!(side_width(200), Some(50));
        assert_eq!(side_width(120), Some(42));
        assert_eq!(side_width(80), Some(28));
        assert_eq!(side_width(60), None);
    }
}
