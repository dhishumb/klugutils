//! Debugger slice A (`docs/plans/debugger-slice-a.md`): evaluate at the
//! cursor (`<leader> d e` / `d a`), the Output pane's `:` REPL line,
//! pause / restart (`d h` / `d r`), an exception stop's text, run to
//! cursor (`d u`). Answers arrive on channels drained in `Tab::poll`
//! (`poll_dap_evals`), never in `render`.

use super::*;

/// An `evaluate` answer on its way back from the adapter.
pub(crate) type EvalRx = std_mpsc::Receiver<Result<kludge_dap::EvalResult, String>>;

/// The REPL keeps this many lines of history (per session).
const REPL_HISTORY_MAX: usize = 50;

/// The Output pane's `:` line.
#[derive(Default)]
pub(crate) struct ReplPrompt {
    pub(crate) buf: String,
    /// Where `Up` / `Down` are in the history; `None` on a new line.
    pub(crate) cursor: Option<usize>,
    /// The line typed before walking the history, back on the way out.
    pub(crate) draft: String,
}

/// The REPL line open in the Output pane.
pub(crate) const EDITOR_DAP_REPL_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "expression",
        "The expression (the leader, q and digits are text here)",
    ),
    (
        "Enter",
        "evaluate",
        "Evaluate in the stopped frame (repl context); `> expr` and the value append to the output",
    ),
    (
        "Up / Down",
        "history",
        "Older / newer lines (this session, 50)",
    ),
    ("Backspace", "delete", "Delete the last character"),
    ("Esc", "close", "Close the line (the output keeps the keys)"),
    (
        "F5 F10 F11 S-F11",
        "debug",
        "Continue, step over / into / out - with the line open",
    ),
];

/// The expression at `col` of `row`: the identifier there (or the next
/// one, as `word_under_cursor`), extended left and right over `.` and
/// `->` joins (`self.user.name`, `obj->f`); anything else (`[`, `(`, a
/// space) ends it. Empty when the rest of the row has no identifier.
pub(crate) fn dotted_chain_at(row: &[char], col: usize) -> String {
    let is_w = |c: char| c.is_alphanumeric() || c == '_';
    let w = |i: usize| row.get(i).copied().is_some_and(is_w);
    let Some(at) = (col.min(row.len())..row.len()).find(|&i| w(i)) else {
        return String::new();
    };
    let mut s = at;
    loop {
        while s > 0 && w(s - 1) {
            s -= 1;
        }
        if s >= 2 && row[s - 1] == '.' && w(s - 2) {
            s -= 1;
        } else if s >= 3 && row[s - 1] == '>' && row[s - 2] == '-' && w(s - 3) {
            s -= 2;
        } else {
            break;
        }
    }
    let mut e = at;
    loop {
        while w(e) {
            e += 1;
        }
        if row.get(e) == Some(&'.') && w(e + 1) {
            e += 1;
        } else if row.get(e) == Some(&'-') && row.get(e + 1) == Some(&'>') && w(e + 2) {
            e += 2;
        } else {
            break;
        }
    }
    row[s..e].iter().collect()
}

/// Languages whose names chain with `.` / `->` (the debuggers kludge
/// drives: Python, JS / TS, Rust, Go, C / C++).
fn chains_members(ext: Option<&str>) -> bool {
    matches!(
        ext,
        Some(
            "py" | "pyi"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "ts"
                | "tsx"
                | "mts"
                | "cts"
                | "rs"
                | "go"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "cxx"
                | "hpp"
                | "hh"
        )
    )
}

/// `text` on one line (whitespace runs folded), at most `max` chars
/// (`...` marks a cut).
pub(crate) fn title_text(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cut_to(flat, max)
}

/// `text` on one line (line breaks and tabs as spaces), at most `max`
/// chars - a status line.
pub(crate) fn status_text(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    cut_to(flat, max)
}

fn cut_to(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max.saturating_sub(3)).collect();
    format!("{cut}...")
}

impl EditorTab {
    /// The expression `<leader> d e` / `d a` act on: the visual
    /// selection (visual mode ends), else the dotted chain at the cursor
    /// (the word, for other languages).
    fn dap_cursor_expr(&mut self) -> Option<String> {
        let b = self.active_buffer_mut()?;
        if let Some((text, _)) = b.selection_text() {
            b.end_visual();
            let t = text.trim();
            return (!t.is_empty()).then(|| t.to_string());
        }
        let expr = if chains_members(b.syntax_ext.as_deref()) {
            let row = b
                .editor
                .lines
                .get(edtui::RowIndex::new(b.editor.cursor.row))
                .cloned()
                .unwrap_or_default();
            dotted_chain_at(&row, b.editor.cursor.col)
        } else {
            b.word_under_cursor()
        };
        (!expr.is_empty()).then_some(expr)
    }

    /// `<leader> d e`: evaluate the expression at the cursor in the top
    /// frame (`hover` context); the answer lands in `poll_dap_evals`.
    pub(crate) fn dap_eval_at_cursor(&mut self) {
        if !matches!(self.dap_state, DapState::Stopped { .. }) {
            self.set_status(
                "dap: evaluate needs a stopped program".into(),
                StatusKind::Info,
            );
            return;
        }
        let Some(expr) = self.dap_cursor_expr() else {
            self.set_status(
                "dap: nothing to evaluate at the cursor".into(),
                StatusKind::Info,
            );
            return;
        };
        // The same expression already on its way: once is enough.
        if self.dap_hover.as_ref().is_some_and(|(e, _)| *e == expr) {
            return;
        }
        let Some(session) = self.dap_session.as_ref() else {
            return;
        };
        let rx = session.evaluate(
            expr.clone(),
            self.current_frame_id().unwrap_or(0),
            "hover".into(),
        );
        self.set_status(format!("dap: evaluating {expr}..."), StatusKind::Info);
        self.dap_hover = Some((expr, rx));
    }

    /// `<leader> d a`: the expression at the cursor as a new watch (saved
    /// like the Watches pane's `n`; evaluated now when stopped).
    pub(crate) fn dap_watch_at_cursor(&mut self) {
        let Some(expr) = self.dap_cursor_expr() else {
            self.set_status(
                "dap: nothing to watch at the cursor".into(),
                StatusKind::Info,
            );
            return;
        };
        if self.dap_push_watch(expr.clone()) {
            self.set_status(format!("dap: watching {expr}"), StatusKind::Info);
        } else {
            self.set_status(format!("dap: already watching {expr}"), StatusKind::Info);
        }
    }

    /// `expr` as a new watch, saved and (when stopped) evaluated now;
    /// false when it is watched already.
    pub(crate) fn dap_push_watch(&mut self, expr: String) -> bool {
        if self.dap_watches.iter().any(|w| w.expr == expr) {
            return false;
        }
        self.dap_watches.push(WatchExpr {
            expr,
            value: None,
            ty: None,
            error: None,
        });
        self.dap_watch_cursor = self.dap_watches.len() - 1;
        self.persist_watches();
        if matches!(self.dap_state, DapState::Stopped { .. }) {
            self.refire_watches(self.current_frame_id().unwrap_or(0));
        }
        true
    }

    /// The Output pane's lines are the trace's: a note there is a line
    /// in the pane (and in the trace file, when one is kept).
    pub(crate) fn dap_trace(&self) -> Option<kludge_dap::DapTrace> {
        self.dap.as_ref().map(|d| d.trace())
    }

    /// Drain the hover and REPL answers (from `poll`). True when one
    /// landed.
    pub(crate) fn poll_dap_evals(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let mut landed = false;
        if let Some((expr, rx)) = self.dap_hover.take() {
            match rx.try_recv() {
                Ok(r) => {
                    self.dap_show_hover(&expr, r);
                    landed = true;
                }
                Err(TryRecvError::Empty) => self.dap_hover = Some((expr, rx)),
                Err(TryRecvError::Disconnected) => {
                    self.dap_show_hover(&expr, Err("(evaluator dropped)".into()));
                    landed = true;
                }
            }
        }
        // In order: a slow answer holds the later ones back, so each
        // value stays under its `> expr`.
        while let Some((_, rx)) = self.dap_repl_rx.first() {
            let r = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Err("(evaluator dropped)".into()),
            };
            self.dap_repl_rx.remove(0);
            if let Some(t) = self.dap_trace() {
                match r {
                    Ok(v) if v.value.is_empty() => {}
                    Ok(v) => t.log_value(&v.value),
                    Err(e) => t.log_error(&e),
                }
            }
            self.dap_follow_tail();
            landed = true;
        }
        landed
    }

    fn dap_show_hover(&mut self, expr: &str, r: Result<kludge_dap::EvalResult, String>) {
        let width = (self.last_width as usize).max(20);
        match r {
            Ok(v) => {
                let ty =
                    v.ty.as_deref()
                        .filter(|t| !t.is_empty())
                        .map(|t| format!("  ({t})"))
                        .unwrap_or_default();
                let line = status_text(&format!("{expr} = {}{ty}", v.value), width);
                self.set_status(line, StatusKind::Info);
                if let Some(t) = self.dap_trace() {
                    t.log_note(&format!("= {expr} -> {}", v.value));
                }
            }
            Err(e) => {
                self.set_status(
                    status_text(&format!("{expr}: {e}"), width),
                    StatusKind::Error,
                );
                if let Some(t) = self.dap_trace() {
                    t.log_error(&format!("= {expr} -> {e}"));
                }
            }
        }
    }

    /// A key while the REPL line is open (the Output pane focused). The
    /// debug F-keys pass through, so stepping works with it open.
    pub(crate) fn dap_repl_key(&mut self, key: KeyEvent) -> bool {
        let Some(p) = self.dap_repl.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => self.dap_repl = None,
            KeyCode::Enter => self.dap_repl_submit(),
            KeyCode::Backspace => {
                p.buf.pop();
                p.cursor = None;
            }
            KeyCode::Up => {
                let n = self.dap_repl_history.len();
                let at = match p.cursor {
                    None if n == 0 => return true,
                    None => {
                        p.draft = std::mem::take(&mut p.buf);
                        n - 1
                    }
                    Some(i) => i.saturating_sub(1),
                };
                p.cursor = Some(at);
                p.buf = self.dap_repl_history[at].clone();
            }
            KeyCode::Down => match p.cursor {
                None => {}
                Some(i) if i + 1 < self.dap_repl_history.len() => {
                    p.cursor = Some(i + 1);
                    p.buf = self.dap_repl_history[i + 1].clone();
                }
                Some(_) => {
                    p.cursor = None;
                    p.buf = std::mem::take(&mut p.draft);
                }
            },
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                p.buf.push(c);
                p.cursor = None;
            }
            _ => {}
        }
        true
    }

    /// `Enter` on the REPL line: `> expr` into the output, the expression
    /// to the adapter (`repl` context; the top frame when stopped, else
    /// none - the adapter answers as it does while running).
    fn dap_repl_submit(&mut self) {
        let Some(p) = self.dap_repl.as_mut() else {
            return;
        };
        let line = std::mem::take(&mut p.buf);
        p.cursor = None;
        p.draft.clear();
        let expr = line.trim().to_string();
        if expr.is_empty() {
            return;
        }
        if self.dap_repl_history.last() != Some(&expr) {
            self.dap_repl_history.push(expr.clone());
            if self.dap_repl_history.len() > REPL_HISTORY_MAX {
                self.dap_repl_history.remove(0);
            }
        }
        let trace = self.dap_trace();
        if let Some(t) = &trace {
            t.log_note(&format!("> {expr}"));
        }
        self.dap_follow_tail();
        let Some(session) = self.dap_session.as_ref() else {
            if let Some(t) = &trace {
                t.log_error("repl: no debug session - F5 launches one");
            }
            return;
        };
        let frame = if matches!(self.dap_state, DapState::Stopped { .. }) {
            self.current_frame_id().unwrap_or(0)
        } else {
            0
        };
        let rx = session.evaluate(expr.clone(), frame, "repl".into());
        self.dap_repl_rx.push((expr, rx));
    }

    /// The REPL line in the Output pane's bottom row.
    pub(crate) fn render_dap_repl(&self, frame: &mut Frame, row: Rect) {
        let Some(p) = &self.dap_repl else {
            return;
        };
        let line = Line::from(vec![
            Span::styled(
                " > ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightCyan)
                    .bold(),
            ),
            Span::raw(" "),
            Span::styled(p.buf.clone(), Style::default().fg(Color::White).bold()),
        ]);
        let w = line.width() as u16;
        frame.render_widget(Paragraph::new(line), row);
        kludge_tab_api::place_cursor(frame, row, row.x.saturating_add(w), row.y);
    }

    /// `<leader> d h`: pause (halt) a running program; the stop arrives
    /// as any `Stopped` (reason pause).
    pub(crate) fn dap_pause(&mut self) {
        match (&self.dap_state, &self.dap_session) {
            (DapState::Running, Some(s)) => {
                s.pause();
                self.set_status("dap: pausing...".into(), StatusKind::Info);
            }
            _ => self.set_status("dap: nothing to pause".into(), StatusKind::Info),
        }
    }

    /// `<leader> d r`: end the session and launch `dap_last_launch` again
    /// (the last start a run: `dap_restart_run`)
    /// once it has ended (`dap_session_ended`); with no session, at once.
    pub(crate) fn dap_restart(&mut self) {
        // The last start was a run (picker `r`): run it again.
        if self.dap_restart_run() {
            return;
        }
        // A debug set: the front app detached and attached again.
        if self.debug_set.is_some() {
            self.debug_set_restart_front();
            return;
        }
        let Some(launch) = self.dap_last_launch.clone() else {
            self.set_status(
                "dap: nothing to restart - F5 picks a launch".into(),
                StatusKind::Info,
            );
            return;
        };
        if let Some(t) = self.dap_trace() {
            t.log_note("--- restart ---");
        }
        self.set_status(
            format!("dap: restarting {}...", launch.name),
            StatusKind::Info,
        );
        match &self.dap_session {
            Some(s) => {
                s.terminate();
                self.dap_restart_pending = true;
            }
            None => self.dap_launch_announced(launch),
        }
    }

    /// The session's Terminated / Exited arm, after its state is cleared:
    /// the one-shot breakpoint is gone, and a pending restart launches.
    pub(crate) fn dap_session_ended(&mut self) {
        self.dap_oneshot = None;
        self.dap_hover = None;
        self.dap_repl_rx.clear();
        if std::mem::take(&mut self.dap_restart_pending)
            && let Some(launch) = self.dap_last_launch.clone()
        {
            self.dap_launch_announced(launch);
        }
    }

    /// The `Stopped` arm's exception part: the text into the output (the
    /// error colour), returned for the panel title. Other reasons: None.
    pub(crate) fn dap_note_exception(
        &mut self,
        reason: &StoppedReason,
        description: Option<String>,
        text: Option<String>,
    ) -> Option<String> {
        if *reason != StoppedReason::Exception {
            return None;
        }
        let what = match (text, description) {
            (Some(t), Some(d)) if t != d => format!("{t} - {d}"),
            (Some(t), _) => t,
            (None, Some(d)) => d,
            (None, None) => return None,
        };
        if let Some(t) = self.dap_trace() {
            t.log_error(&format!("exception: {what}"));
        }
        Some(what)
    }

    /// `exceptionInfo`'s answer (after an exception stop): the id, the
    /// description and the stack trace's lines into the output; the
    /// title's text when the stop had none.
    pub(crate) fn dap_exception_info(
        &mut self,
        id: String,
        description: Option<String>,
        stack: Option<String>,
    ) {
        let head = match &description {
            Some(d) => format!("{id}: {d}"),
            None => id,
        };
        if let Some(t) = self.dap_trace() {
            t.log_error(&format!("exception info: {head}"));
            if let Some(stack) = &stack {
                t.log_error(stack.trim_end());
            }
        }
        if let DapState::Stopped {
            reason: StoppedReason::Exception,
            exception: e @ None,
            ..
        } = &mut self.dap_state
        {
            *e = Some(head);
        }
    }

    /// `<leader> d u`: a one-shot breakpoint on the cursor line (unless a
    /// breakpoint is there already), then continue; any stop removes it.
    pub(crate) fn dap_run_to_cursor(&mut self) {
        if !matches!(self.dap_state, DapState::Stopped { .. }) {
            self.set_status(
                "dap: run to cursor needs a stopped program".into(),
                StatusKind::Info,
            );
            return;
        }
        let Some((path, line)) = self.cursor_path_and_line() else {
            self.set_status("dap: run to cursor needs a buffer".into(), StatusKind::Info);
            return;
        };
        let Some(session) = self.dap_session.clone() else {
            return;
        };
        let user_bp = self
            .breakpoints
            .get(&path)
            .is_some_and(|m| m.contains_key(&line));
        if !user_bp {
            let old = self.dap_oneshot.replace((path.clone(), line));
            if let Some((old, _)) = old.filter(|(p, _)| *p != path) {
                self.push_breakpoints_for(&old);
            }
            self.push_breakpoints_for(&path);
        }
        session.continue_();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("?")
            .to_string();
        self.set_status(format!("dap: running to {name}:{line}"), StatusKind::Info);
    }
}
