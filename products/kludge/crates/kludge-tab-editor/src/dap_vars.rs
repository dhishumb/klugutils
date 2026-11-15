//! Debugger slice B (`docs/plans/debugger-slice-b.md`): the Variables
//! pane as a tree (`l` / `Enter` expand, `h` collapse / parent), `a`
//! adds a row as a watch, `c` sets its value (`setVariable`, when the
//! adapter says `supportsSetVariable`). Answers arrive on channels drained
//! in `Tab::poll` (`poll_dap_vars`), never in `render`.

use super::*;

/// A `variables` answer on its way back from the adapter.
pub(crate) type VarsRx = std_mpsc::Receiver<Result<Vec<Variable>, String>>;

/// A `setVariable` answer on its way back.
pub(crate) type SetRx = std_mpsc::Receiver<Result<Variable, String>>;

/// An expanded variable shows at most this many children; the rest are
/// one `... N more` row.
pub(crate) const VAR_CHILDREN_MAX: usize = 200;

/// One row of the Variables pane: a variable at `depth` (0 = a scope
/// member), or a `... N more` tail (`more`), which is not a variable.
#[derive(Clone, Debug)]
pub(crate) struct VarRow {
    pub(crate) var: Variable,
    pub(crate) depth: u8,
    /// The `variablesReference` the row came from (the scope's, or its
    /// parent's): `setVariable` needs it.
    pub(crate) container: i64,
    pub(crate) expanded: bool,
    pub(crate) more: Option<usize>,
}

impl VarRow {
    fn of(var: Variable, depth: u8, container: i64) -> Self {
        Self {
            var,
            depth,
            container,
            expanded: false,
            more: None,
        }
    }

    fn tail(n: usize, depth: u8, container: i64) -> Self {
        Self {
            var: Variable {
                name: String::new(),
                value: String::new(),
                ty: None,
                variables_reference: 0,
                evaluate_name: None,
            },
            depth,
            container,
            expanded: false,
            more: Some(n),
        }
    }

    /// A variable with children, and not a tail row.
    pub(crate) fn expandable(&self) -> bool {
        self.more.is_none() && self.var.variables_reference > 0
    }

    /// The row as text: `name = value`, or `... N more`.
    fn text(&self) -> String {
        match self.more {
            Some(n) => format!("... {n} more"),
            None => format!("{} = {}", self.var.name, self.var.value),
        }
    }
}

/// What the adapter's `initialize` said it can do
/// (`DapEvent::Capabilities`); reset by every launch.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DapCaps {
    pub(crate) set_variable: bool,
}

/// The Variables pane's `c` prompt: the new value for row `row`.
#[derive(Clone, Debug)]
pub(crate) struct VarEditPrompt {
    pub(crate) buf: String,
    /// The cursor, in chars.
    pub(crate) cursor: usize,
    pub(crate) row: usize,
}

/// The debug panel's Variables pane (focused).
pub(crate) const EDITOR_DAP_VARIABLES_HERE: &[kludge_tab_api::HereKey] = &[
    ("j / k / g / G", "move", "Select a variable"),
    (
        "l / Enter",
        "expand",
        "Show a structured variable's children below it (Enter on an open one collapses it)",
    ),
    (
        "h",
        "collapse / parent",
        "Collapse the open variable, else go to its parent",
    ),
    (
        "c",
        "set value",
        "Set the variable's value: a prompt on the pane's bottom row, Enter sets, Esc cancels (adapters that support it)",
    ),
    (
        "a",
        "watch",
        "Add the variable to Watches (its evaluateName, else its name)",
    ),
    (
        "y / Y",
        "copy",
        "Copy `name = value` of the row / every shown row (indented)",
    ),
    ("s", "scope", "Next scope (Locals, Globals, ...)"),
    (
        "z / f",
        "zoom",
        "The pane fills the editor body (long values)",
    ),
    (
        "= / -",
        "height",
        "Grow / shrink the debug panel by 2 rows (this session)",
    ),
    (
        "Tab",
        "next pane",
        "Focus the next pane: Watches, Output, Stack, Variables",
    ),
    ("Esc / q", "leave", "Back to the buffer"),
    ("<leader> o", "hide", "Hide the debug panel"),
];

/// `rows[at]`'s descendants: the rows after it with a greater depth.
fn descendants(rows: &[VarRow], at: usize) -> usize {
    let depth = rows[at].depth;
    rows[at + 1..]
        .iter()
        .take_while(|r| r.depth > depth)
        .count()
}

/// `vars` as rows at `depth` under `container`; past
/// [`VAR_CHILDREN_MAX`] the rest is one tail row.
fn child_rows(vars: Vec<Variable>, depth: u8, container: i64) -> Vec<VarRow> {
    let extra = vars.len().saturating_sub(VAR_CHILDREN_MAX);
    let mut rows: Vec<VarRow> = vars
        .into_iter()
        .take(VAR_CHILDREN_MAX)
        .map(|v| VarRow::of(v, depth, container))
        .collect();
    if extra > 0 {
        rows.push(VarRow::tail(extra, depth, container));
    }
    rows
}

impl EditorTab {
    /// The scope `container`'s variables as the pane's rows, flat (a new
    /// stop, a frame or scope switch); the cursor clamped.
    pub(crate) fn dap_vars_set_flat(&mut self, container: i64, vars: Vec<Variable>) {
        self.dap_vars_clear();
        self.dap_var_rows = vars
            .into_iter()
            .map(|v| VarRow::of(v, 0, container))
            .collect();
        self.dap_var_cursor = self
            .dap_var_cursor
            .min(self.dap_var_rows.len().saturating_sub(1));
    }

    /// No rows: what was expanding, being set or typed goes with them.
    pub(crate) fn dap_vars_clear(&mut self) {
        self.dap_var_rows.clear();
        self.dap_var_children_rx.clear();
        self.dap_var_set_rx.clear();
        self.dap_var_edit = None;
    }

    /// A key in the focused Variables pane (the prompt is
    /// `dap_var_edit_key`'s).
    pub(crate) fn dap_variables_key(&mut self, key: KeyEvent) -> bool {
        // `s` cycles through scopes (Locals -> Globals -> ...), even with
        // no variables loaded yet.
        if matches!(key.code, KeyCode::Char('s')) && !self.dap_scopes.is_empty() {
            let n = self.dap_scopes.len();
            self.dap_scope_cursor = (self.dap_scope_cursor + 1) % n;
            let scope_info = self
                .dap_scopes
                .get(self.dap_scope_cursor)
                .map(|s| (s.name.clone(), s.variables_reference));
            if let Some((name, var_ref)) = scope_info {
                self.dap_scope_name = Some(name);
                if let Some(sess) = &self.dap_session {
                    self.dap_variables_rx = Some((var_ref, sess.variables(var_ref)));
                }
                self.dap_vars_clear();
                self.dap_var_cursor = 0;
            }
            return true;
        }
        let n = self.dap_var_rows.len();
        if n == 0 {
            return true;
        }
        let at = self.dap_var_cursor.min(n - 1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.dap_var_cursor = (at + 1).min(n - 1),
            KeyCode::Char('k') | KeyCode::Up => self.dap_var_cursor = at.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => self.dap_var_cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.dap_var_cursor = n - 1,
            KeyCode::Char('l') => self.dap_var_expand(at),
            KeyCode::Enter => {
                if self.dap_var_rows[at].expanded {
                    self.dap_var_collapse(at);
                } else {
                    self.dap_var_expand(at);
                }
            }
            KeyCode::Char('h') => {
                let row = &self.dap_var_rows[at];
                if row.expanded {
                    self.dap_var_collapse(at);
                } else if row.depth > 0 {
                    let depth = row.depth;
                    if let Some(p) = self.dap_var_rows[..at]
                        .iter()
                        .rposition(|r| r.depth < depth)
                    {
                        self.dap_var_cursor = p;
                    }
                }
            }
            KeyCode::Char('a') => self.dap_var_watch(at),
            KeyCode::Char('c') => self.dap_var_edit_start(at),
            KeyCode::Char('y') => {
                let row = &self.dap_var_rows[at];
                if row.more.is_none() {
                    let payload = row.text();
                    self.copy_to_clipboard(&payload, "variable copied");
                }
            }
            KeyCode::Char('Y') => {
                let payload = self
                    .dap_var_rows
                    .iter()
                    .map(|r| format!("{}{}", "  ".repeat(r.depth as usize), r.text()))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.copy_to_clipboard(&payload, "all variables copied");
            }
            _ => {}
        }
        true
    }

    /// `l` / `Enter`: ask for the row's children (once while one request
    /// for its reference is out); `poll_dap_vars` inserts them.
    fn dap_var_expand(&mut self, at: usize) {
        let row = &self.dap_var_rows[at];
        if !row.expandable() || row.expanded {
            return;
        }
        let r = row.var.variables_reference;
        if self.dap_var_children_rx.iter().any(|(p, _)| *p == r) {
            return;
        }
        let Some(session) = self.dap_session.as_ref() else {
            return;
        };
        let rx = session.variables(r);
        self.dap_var_children_rx.push((r, rx));
    }

    /// Collapse `rows[at]`: its descendants go (the cursor, when it was on
    /// one, to the row).
    fn dap_var_collapse(&mut self, at: usize) {
        let gone = descendants(&self.dap_var_rows, at);
        self.dap_var_rows.drain(at + 1..at + 1 + gone);
        self.dap_var_rows[at].expanded = false;
        if self.dap_var_cursor > at + gone {
            self.dap_var_cursor -= gone;
        } else if self.dap_var_cursor > at {
            self.dap_var_cursor = at;
        }
        if let Some(p) = self.dap_var_edit.as_ref()
            && p.row > at
        {
            self.dap_var_edit = None;
        }
    }

    /// `a`: the row as a watch - its `evaluateName`, else its name.
    fn dap_var_watch(&mut self, at: usize) {
        let row = &self.dap_var_rows[at];
        if row.more.is_some() {
            return;
        }
        let expr = row
            .var
            .evaluate_name
            .clone()
            .filter(|e| !e.trim().is_empty())
            .unwrap_or_else(|| row.var.name.clone());
        if self.dap_push_watch(expr.clone()) {
            self.set_status(format!("watch added: {expr}"), StatusKind::Info);
        } else {
            self.set_status(format!("dap: already watching {expr}"), StatusKind::Info);
        }
    }

    /// `c`: the value prompt on the pane's bottom row, prefilled.
    fn dap_var_edit_start(&mut self, at: usize) {
        if self.dap_var_rows[at].more.is_some() {
            return;
        }
        if !matches!(self.dap_state, DapState::Stopped { .. }) {
            self.set_status(
                "dap: set a value needs a stopped program".into(),
                StatusKind::Info,
            );
            return;
        }
        if !self.dap_caps.set_variable {
            self.set_status(
                "dap: this adapter cannot set variables".into(),
                StatusKind::Info,
            );
            return;
        }
        let buf = self.dap_var_rows[at].var.value.clone();
        self.dap_var_edit = Some(VarEditPrompt {
            cursor: buf.chars().count(),
            buf,
            row: at,
        });
    }

    /// A key while the `c` prompt is open: text, `Left` / `Right` /
    /// `Home` / `End`, `Backspace` / `Delete`, `Enter` sets, `Esc`
    /// cancels.
    pub(crate) fn dap_var_edit_key(&mut self, key: KeyEvent) -> bool {
        let Some(p) = self.dap_var_edit.as_mut() else {
            return false;
        };
        let len = p.buf.chars().count();
        let byte = |s: &str, c: usize| s.char_indices().nth(c).map_or(s.len(), |(i, _)| i);
        match key.code {
            KeyCode::Esc => self.dap_var_edit = None,
            KeyCode::Enter => self.dap_var_edit_submit(),
            KeyCode::Left => p.cursor = p.cursor.saturating_sub(1),
            KeyCode::Right => p.cursor = (p.cursor + 1).min(len),
            KeyCode::Home => p.cursor = 0,
            KeyCode::End => p.cursor = len,
            KeyCode::Backspace if p.cursor > 0 => {
                p.cursor -= 1;
                let at = byte(&p.buf, p.cursor);
                p.buf.remove(at);
            }
            KeyCode::Delete if p.cursor < len => {
                let at = byte(&p.buf, p.cursor);
                p.buf.remove(at);
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let at = byte(&p.buf, p.cursor);
                p.buf.insert(at, c);
                p.cursor += 1;
            }
            _ => {}
        }
        true
    }

    /// A paste into the `c` prompt: its first line at the cursor.
    pub(crate) fn dap_var_edit_paste(&mut self, text: &str) {
        if let Some(p) = self.dap_var_edit.as_mut() {
            let line = kludge_tab_api::paste_line(text);
            let at = p
                .buf
                .char_indices()
                .nth(p.cursor)
                .map_or(p.buf.len(), |(i, _)| i);
            p.buf.insert_str(at, &line);
            p.cursor += line.chars().count();
        }
    }

    /// `Enter` in the `c` prompt: `setVariable` for the row; the answer
    /// lands in `poll_dap_vars`.
    fn dap_var_edit_submit(&mut self) {
        let Some(p) = self.dap_var_edit.take() else {
            return;
        };
        let Some(row) = self.dap_var_rows.get(p.row) else {
            return;
        };
        let Some(session) = self.dap_session.as_ref() else {
            return;
        };
        let (container, name) = (row.container, row.var.name.clone());
        let rx = session.set_variable(container, name.clone(), p.buf.clone());
        self.set_status(format!("dap: setting {name}..."), StatusKind::Info);
        self.dap_var_set_rx.push((container, name, rx));
    }

    /// The row `name` in `container` (not a tail row).
    fn dap_var_find(&self, container: i64, name: &str) -> Option<usize> {
        self.dap_var_rows
            .iter()
            .position(|r| r.more.is_none() && r.container == container && r.var.name == name)
    }

    /// Drain the expand and set answers (from `poll`). True when one
    /// landed.
    pub(crate) fn poll_dap_vars(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let mut landed = false;
        for (r, rx) in std::mem::take(&mut self.dap_var_children_rx) {
            let answer = match rx.try_recv() {
                Ok(a) => a,
                Err(TryRecvError::Empty) => {
                    self.dap_var_children_rx.push((r, rx));
                    continue;
                }
                Err(TryRecvError::Disconnected) => Err("(variables dropped)".into()),
            };
            landed = true;
            let Some(at) = self.dap_var_rows.iter().position(|row| {
                row.expandable() && !row.expanded && row.var.variables_reference == r
            }) else {
                continue;
            };
            match answer {
                Ok(vars) => {
                    let depth = self.dap_var_rows[at].depth.saturating_add(1);
                    let kids = child_rows(vars, depth, r);
                    let n = kids.len();
                    self.dap_var_rows.splice(at + 1..at + 1, kids);
                    self.dap_var_rows[at].expanded = true;
                    if self.dap_var_cursor > at {
                        self.dap_var_cursor += n;
                    }
                    if let Some(p) = self.dap_var_edit.as_mut()
                        && p.row > at
                    {
                        p.row += n;
                    }
                }
                Err(e) => {
                    let name = self.dap_var_rows[at].var.name.clone();
                    self.set_status(format!("{name}: {e}"), StatusKind::Error);
                }
            }
        }
        for (container, name, rx) in std::mem::take(&mut self.dap_var_set_rx) {
            let answer = match rx.try_recv() {
                Ok(a) => a,
                Err(TryRecvError::Empty) => {
                    self.dap_var_set_rx.push((container, name, rx));
                    continue;
                }
                Err(TryRecvError::Disconnected) => Err("(setVariable dropped)".into()),
            };
            landed = true;
            self.dap_var_set_landed(container, &name, answer);
        }
        landed
    }

    /// A `setVariable` answer: the row takes the new value (an open row
    /// collapses first - its children are stale) and the watches are
    /// evaluated again; an error goes to the status line and the Output.
    fn dap_var_set_landed(&mut self, container: i64, name: &str, answer: Result<Variable, String>) {
        let width = (self.last_width as usize).max(20);
        match answer {
            Ok(v) => {
                if let Some(at) = self.dap_var_find(container, name) {
                    if self.dap_var_rows[at].expanded {
                        self.dap_var_collapse(at);
                    }
                    let row = &mut self.dap_var_rows[at];
                    row.var.value = v.value.clone();
                    if v.ty.is_some() {
                        row.var.ty = v.ty;
                    }
                    row.var.variables_reference = v.variables_reference;
                }
                if matches!(self.dap_state, DapState::Stopped { .. }) {
                    self.refire_watches(self.current_frame_id().unwrap_or(0));
                }
                self.set_status(
                    dap_actions::status_text(&format!("{name} = {}", v.value), width),
                    StatusKind::Info,
                );
            }
            Err(e) => {
                self.set_status(
                    dap_actions::status_text(&format!("{name}: {e}"), width),
                    StatusKind::Error,
                );
                if let Some(t) = self.dap.as_ref().map(|d| d.trace()) {
                    t.log_error(&format!("set {name} -> {e}"));
                }
            }
        }
    }

    pub(crate) fn render_dap_variables(
        &self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        tail: &str,
    ) {
        let scope_label = self.dap_scope_name.as_deref().unwrap_or("Locals");
        let scope_count = self.dap_scopes.len();
        let members = self.dap_var_rows.iter().filter(|r| r.depth == 0).count();
        let title_text = if scope_count > 1 {
            format!(
                " {scope_label} {}/{} ({members}) ",
                self.dap_scope_cursor + 1,
                scope_count,
            )
        } else {
            format!(" {scope_label} ({members}) ")
        };
        let title = if focused && self.dap_var_edit.is_some() {
            format!("{title_text}| type value | Enter set | Esc cancel ")
        } else if focused {
            let scope_hint = if scope_count > 1 {
                " | s next scope"
            } else {
                ""
            };
            let set = if self.dap_caps.set_variable {
                " | c set"
            } else {
                ""
            };
            format!(
                "{title_text} | l expand | h collapse{set} | a watch | y copy | Y all{scope_hint} \
                 | z zoom | = - height | Tab | Esc"
            )
        } else {
            format!("{title_text}{tail}")
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(self.dap_pane_border_style(focused));
        let mut inner = block.inner(area);
        frame.render_widget(block, area);

        // Placeholder for the empty case: the layout keeps the column, so
        // the panel has a stable shape across steps.
        if self.dap_var_rows.is_empty() {
            let hint = match &self.dap_state {
                DapState::Stopped { .. } => "fetching variables...",
                DapState::Running => "running - F5 to continue, F10 to step",
                DapState::Initializing if self.dap_attaching() => "attaching...",
                DapState::Initializing => "initializing adapter...",
                DapState::Idle => "(no session - F5 to launch)",
            };
            frame.render_widget(
                Paragraph::new(Span::styled(hint, Style::default().fg(Color::DarkGray))),
                inner,
            );
            return;
        }

        // The `c` prompt takes the bottom row.
        let prompt = (focused && self.dap_var_edit.is_some() && inner.height > 1).then(|| {
            inner.height -= 1;
            Rect {
                y: inner.y + inner.height,
                height: 1,
                ..inner
            }
        });

        let avail_w = inner.width as usize;
        let dim = Style::default().fg(Color::DarkGray);
        let items: Vec<ListItem> = self
            .dap_var_rows
            .iter()
            .map(|row| {
                let indent = "  ".repeat(row.depth as usize);
                if let Some(n) = row.more {
                    return ListItem::new(Line::from(Span::styled(
                        format!("{indent}  ... {n} more"),
                        dim,
                    )));
                }
                let v = &row.var;
                let marker = if row.expanded {
                    "- "
                } else if row.expandable() {
                    "+ "
                } else {
                    "  "
                };
                let type_span =
                    v.ty.as_deref()
                        .map(|t| Span::styled(format!(" :{t}"), dim))
                        .unwrap_or_else(|| Span::raw(""));
                // The value cut to the width left after the indent, the
                // marker, the name, the type and " = ".
                let prefix_len = indent.len()
                    + 2
                    + v.name.chars().count()
                    + v.ty.as_deref().map(|t| t.chars().count() + 2).unwrap_or(0)
                    + 3;
                let max_val = avail_w.saturating_sub(prefix_len).max(8);
                let over = v.value.chars().count() > max_val;
                let keep = if over { max_val - 3 } else { max_val };
                let value: String = v
                    .value
                    .chars()
                    .take(keep)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                let suffix = if over { "..." } else { "" };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{indent}{marker}"), dim),
                    Span::styled(
                        v.name.clone(),
                        Style::default()
                            .fg(Color::LightCyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    type_span,
                    Span::raw(" "),
                    Span::styled(
                        format!("= {value}{suffix}"),
                        Style::default().fg(Color::Gray),
                    ),
                ]))
            })
            .collect();
        let mut state = ListState::default();
        if focused {
            state.select(Some(self.dap_var_cursor.min(self.dap_var_rows.len() - 1)));
        }
        let mut list = List::new(items);
        if focused {
            list = list.highlight_style(
                Style::default()
                    .bg(Color::Rgb(60, 60, 30))
                    .add_modifier(Modifier::BOLD),
            );
        }
        frame.render_stateful_widget(list, inner, &mut state);
        if let (Some(row), Some(p)) = (prompt, self.dap_var_edit.as_ref()) {
            let name = self
                .dap_var_rows
                .get(p.row)
                .map(|r| r.var.name.as_str())
                .unwrap_or("?");
            let label = format!(" set {name} ");
            let before: String = p.buf.chars().take(p.cursor).collect();
            let line = Line::from(vec![
                Span::styled(
                    label.clone(),
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::LightCyan)
                        .bold(),
                ),
                Span::raw(" "),
                Span::styled(p.buf.clone(), Style::default().fg(Color::White).bold()),
            ]);
            frame.render_widget(Paragraph::new(line), row);
            let x = Line::from(format!("{label} {before}")).width() as u16;
            kludge_tab_api::place_cursor(frame, row, row.x.saturating_add(x), row.y);
        }
    }

    /// The launch being started is an attach (the panel reads
    /// `attaching...` while it initializes).
    pub(crate) fn dap_attaching(&self) -> bool {
        self.dap_last_launch
            .as_ref()
            .is_some_and(|l| l.request == kludge_dap::LaunchRequest::Attach)
    }

    /// Glyph-guard hook: the Variables pane focused over a tree (an
    /// expanded dict, a nested one, a `... N more` tail) with the `c`
    /// prompt open on a row.
    pub fn show_sample_debug_variables(&mut self) {
        let var = |name: &str, value: &str, ty: &str, r: i64| Variable {
            name: name.into(),
            value: value.into(),
            ty: Some(ty.into()),
            variables_reference: r,
            evaluate_name: Some(name.into()),
        };
        self.dap_vars_clear();
        self.dap_var_rows = vec![
            VarRow::of(var("x", "42", "int", 0), 0, 1),
            VarRow {
                expanded: true,
                ..VarRow::of(var("d", "{'k1': 1, 'k2': {...}}", "dict", 101), 0, 1)
            },
            VarRow::of(var("'k1'", "1", "int", 0), 1, 101),
            VarRow::of(var("'k2'", "{'deep': [1, 2, 3]}", "dict", 103), 1, 101),
            VarRow::tail(3, 1, 101),
            VarRow::of(var("big", "[0, 1, 2, ...]", "list", 102), 0, 1),
        ];
        self.dap_caps.set_variable = true;
        self.dap_panel_open = true;
        self.dap_pane_focus = DapPaneFocus::Variables;
        self.dap_var_cursor = 0;
        self.dap_var_edit = Some(VarEditPrompt {
            buf: "7".into(),
            cursor: 1,
            row: 0,
        });
    }
}
