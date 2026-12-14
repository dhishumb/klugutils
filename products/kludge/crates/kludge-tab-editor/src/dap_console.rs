//! The debug panel's Output pane (plan 5.0.1 A): two views over the one
//! trace. The **console** (the default) is what VS Code's Debug Console
//! shows - the program's output as plain lines, kludge's notes, the REPL
//! exchange, errors; the **protocol** view is the raw trace with stamps
//! and `>>` / `<<` prefixes. `t` in the focused pane switches. Both are
//! read-only viewers (`ViewerPane`, wrapped), fed in `poll` from the same
//! `DapTrace::lines_since` tail - only the new lines, never in `render`.
//!
//! The program's colours (5.0.2): a trace line keeps its SGR sequences;
//! the console's doc gets the plain text (search, copy and `cut` see
//! plain text) and [`ConsoleRow::segs`] the styled ranges, painted over
//! the row's kind colour; the protocol view's lines lose them. No cell
//! ever holds an escape: the cells go to every attached client as they
//! are.

use super::*;

/// The console view keeps at most this many lines ...
pub(crate) const DAP_CONSOLE_MAX_LINES: usize = 5000;
/// ... trimming the oldest down to this many.
pub(crate) const DAP_CONSOLE_KEEP_LINES: usize = 4000;
/// Output still waiting for its newline this long is shown anyway (a
/// prompt, a progress line).
const DAP_PARTIAL_WAIT: std::time::Duration = std::time::Duration::from_millis(150);
/// Under this width the focused title drops the mode and the key list
/// (the Here table has them).
const DAP_TITLE_FULL_WIDTH: u16 = 70;

/// Which view the Output pane shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DapView {
    #[default]
    Console,
    Protocol,
}

impl DapView {
    fn name(self) -> &'static str {
        match self {
            DapView::Console => "console",
            DapView::Protocol => "protocol",
        }
    }

    fn other(self) -> Self {
        match self {
            DapView::Console => DapView::Protocol,
            DapView::Protocol => DapView::Console,
        }
    }
}

/// What a console line is, for its colour (and its lead).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsoleKind {
    /// The program's stdout (and any category kludge does not know).
    Stdout,
    /// The program's stderr, the adapter process's stderr.
    Stderr,
    /// The adapter's own messages (`console`, `important`).
    Adapter,
    /// kludge's note (`-- `).
    Note,
    /// A REPL line typed (`> expr`).
    Input,
    /// An evaluation's answer (`= expr -> value`, a REPL value).
    Value,
    /// An error kludge shows (`!! `).
    Error,
}

impl ConsoleKind {
    /// What goes before the body on the console row.
    pub(crate) fn lead(self) -> &'static str {
        match self {
            ConsoleKind::Note => "-- ",
            ConsoleKind::Error => "!! ",
            _ => "",
        }
    }

    /// The row's colour.
    pub(crate) fn style(self) -> Style {
        match self {
            ConsoleKind::Stdout | ConsoleKind::Value => Style::default(),
            ConsoleKind::Stderr | ConsoleKind::Error => Style::default().fg(Color::LightRed),
            ConsoleKind::Adapter => Style::default().fg(Color::LightMagenta),
            ConsoleKind::Note => Style::default().fg(Color::DarkGray),
            ConsoleKind::Input => Style::default().fg(Color::LightCyan),
        }
    }
}

/// A console row: its kind (the base colour) and the program's own
/// colours over the row's text - byte ranges, empty for a row with no
/// SGR (most rows).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ConsoleRow {
    pub(crate) kind: ConsoleKind,
    pub(crate) segs: Vec<(usize, usize, Style)>,
}

impl ConsoleRow {
    /// The row's colours over `text` (its doc line): the kind's style,
    /// patched by each of the program's ranges; ranges covering the line.
    pub(crate) fn paint(&self, text: &str) -> Vec<(usize, usize, Style)> {
        let base = self.kind.style();
        if self.segs.is_empty() {
            return vec![(0, text.len(), base)];
        }
        let mut out = Vec::with_capacity(self.segs.len() * 2 + 1);
        let mut at = 0;
        for &(s, e, style) in &self.segs {
            let (s, e) = (s.min(text.len()), e.min(text.len()));
            if s < at || !text.is_char_boundary(s) || !text.is_char_boundary(e) {
                continue;
            }
            if s > at {
                out.push((at, s, base));
            }
            if e > s {
                out.push((s, e, base.patch(style)));
            }
            at = e;
        }
        if at < text.len() {
            out.push((at, text.len(), base));
        }
        out
    }
}

/// An SGR colour as ratatui's: the 16 named ones by their ANSI number
/// (7 is ratatui's `Gray`, 8 `DarkGray`, 15 `White`), the palette and
/// true colour as they are.
fn ansi_color(c: kludge_dap::AnsiColor) -> Color {
    use kludge_dap::AnsiColor;
    match c {
        AnsiColor::Named(n) => match n {
            0 => Color::Black,
            1 => Color::Red,
            2 => Color::Green,
            3 => Color::Yellow,
            4 => Color::Blue,
            5 => Color::Magenta,
            6 => Color::Cyan,
            7 => Color::Gray,
            8 => Color::DarkGray,
            9 => Color::LightRed,
            10 => Color::LightGreen,
            11 => Color::LightYellow,
            12 => Color::LightBlue,
            13 => Color::LightMagenta,
            14 => Color::LightCyan,
            _ => Color::White,
        },
        AnsiColor::Index(n) => Color::Indexed(n),
        AnsiColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// An SGR style as a ratatui patch (only what the program set).
pub(crate) fn ansi_style(a: &kludge_dap::AnsiStyle) -> Style {
    let mut style = Style::default();
    if let Some(fg) = a.fg {
        style = style.fg(ansi_color(fg));
    }
    if let Some(bg) = a.bg {
        style = style.bg(ansi_color(bg));
    }
    for (on, m) in [
        (a.bold, Modifier::BOLD),
        (a.dim, Modifier::DIM),
        (a.italic, Modifier::ITALIC),
        (a.underline, Modifier::UNDERLINED),
        (a.reverse, Modifier::REVERSED),
    ] {
        if on {
            style = style.add_modifier(m);
        }
    }
    style
}

/// A console line for `body` of `kind`: the text the doc gets (the lead
/// and the plain body) and its row. A body with no `ESC` is copied as it
/// is.
pub(crate) fn console_row(kind: ConsoleKind, body: &str) -> (String, ConsoleRow) {
    let lead = kind.lead();
    if !body.bytes().any(|b| b == 0x1b) {
        return (
            format!("{lead}{body}"),
            ConsoleRow {
                kind,
                segs: Vec::new(),
            },
        );
    }
    let (plain, segs) = kludge_dap::sgr_segments(body);
    let n = lead.len();
    let segs = segs
        .iter()
        .map(|(s, e, a)| (s + n, e + n, ansi_style(a)))
        .collect();
    (format!("{lead}{plain}"), ConsoleRow { kind, segs })
}

/// A trace line for the protocol view: its SGR (and any other escape)
/// removed, so no cell carries one; borrowed when it has none.
fn protocol_line(raw: &str) -> std::borrow::Cow<'_, str> {
    let plain = if raw.bytes().any(|b| b == 0x1b) {
        std::borrow::Cow::Owned(kludge_dap::sgr_segments(raw).0)
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    // 7.1: the trace's stamp carries the date (`[2026-11-05T15:00:00.123456Z]`,
    // for the log's retention); the pane shows the time of day only, as
    // before (`[15:00:00.123]`).
    match plain.as_bytes() {
        b if b.len() >= 29 && b[..29].is_ascii() && b[0] == b'[' && b[11] == b'T' && b[28] == b']' => {
            std::borrow::Cow::Owned(format!("[{}]{}", &plain[12..24], &plain[29..]))
        }
        _ => plain,
    }
}

/// One trace line (`[<UTC stamp>] <prefix, 10 columns> <body>`) as the
/// console shows it: its kind, the body and whether it replaces the
/// console's previous row of that kind (a `\r` progress state: the
/// prefix's tenth column is `<`; `+` marks an open line, shown as any
/// other) - or `None` for what the console leaves out (`>>` / `<<`
/// protocol lines, `!! debug` housekeeping, telemetry).
pub(crate) fn console_line(raw: &str) -> Option<(ConsoleKind, &str, bool)> {
    let after = raw.strip_prefix('[')?;
    let after = &after[after.find("] ")? + 2..];
    let cols = kludge_dap::TRACE_PREFIX_COLS;
    let prefix = after.get(..cols).unwrap_or(after);
    let body = after.get(cols + 1..).unwrap_or("");
    if let Some(rest) = prefix.strip_prefix(".. ") {
        let (category, mark) = match rest.strip_suffix(['+', '<']) {
            Some(c) if rest.len() == cols - 3 => (c, rest.as_bytes()[rest.len() - 1]),
            _ => (rest, b' '),
        };
        let c = category.trim_end();
        let kind = if c == "stderr" {
            ConsoleKind::Stderr
        } else if c.starts_with("consol") || c.starts_with("import") {
            ConsoleKind::Adapter
        } else if c.starts_with("telem") {
            return None;
        } else {
            ConsoleKind::Stdout
        };
        return Some((kind, body, mark == b'<'));
    }
    let kind = match prefix.trim_end() {
        "!! note" if body.starts_with("> ") => ConsoleKind::Input,
        "!! note" if body.starts_with("= ") => ConsoleKind::Value,
        "!! note" => ConsoleKind::Note,
        "!! value" => ConsoleKind::Value,
        "!! error" => ConsoleKind::Error,
        "!! stderr" => ConsoleKind::Stderr,
        _ => return None,
    };
    Some((kind, body, false))
}

/// A trace line of the program's own output (`.. stdout` / `.. stderr`,
/// the adapter's `output` events) - not the adapter process's stderr
/// (`!! stderr`) or a note.
pub(crate) fn is_program_output(raw: &str) -> bool {
    let Some(after) = raw.strip_prefix('[') else {
        return false;
    };
    let Some(i) = after.find("] ") else {
        return false;
    };
    let prefix = &after[i + 2..];
    prefix.starts_with(".. stdout") || prefix.starts_with(".. stderr")
}

/// The console's share of a batch of trace lines: its rows, a row that
/// replaces the one before it of its kind taking its place (inside the
/// batch; for the batch's first row, against `prev` - the console's
/// last row's kind), and whether the console's last row goes.
pub(crate) fn console_batch(
    raws: &[String],
    prev: Option<ConsoleKind>,
) -> (Vec<String>, Vec<ConsoleRow>, bool) {
    let mut lines = Vec::new();
    let mut rows: Vec<ConsoleRow> = Vec::new();
    let mut drop_last = false;
    for raw in raws {
        let Some((kind, body, replaces)) = console_line(raw) else {
            continue;
        };
        if replaces {
            match rows.last() {
                Some(r) if r.kind == kind => {
                    rows.pop();
                    lines.pop();
                }
                Some(_) => {}
                None if !drop_last && prev == Some(kind) => drop_last = true,
                None => {}
            }
        }
        let (line, row) = console_row(kind, body);
        lines.push(line);
        rows.push(row);
    }
    (lines, rows, drop_last)
}

/// A pane for one of the views: the viewer, wrapped.
pub(crate) fn dap_log_pane(doc: JsonDoc) -> ViewerPane {
    let mut pane = ViewerPane::new(doc);
    pane.view.wrap = true;
    pane
}

/// Append `lines` to a view (only the new ones: O(new lines)); `rebuild`
/// replaces it (the ring dropped lines it never saw). `drop_last`: the
/// view's last line goes first (a progress state replaced; the cursor
/// and the top clamp). Past `max` the oldest go, down to `keep`, while
/// nothing is selected or half typed; `rows` (the console's per-row
/// kinds and colours) is trimmed with the doc. The cursor follows the
/// tail while `follow`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_log(
    pane: &mut ViewerPane,
    follow: &mut bool,
    lines: &[String],
    rebuild: bool,
    max: usize,
    keep: usize,
    mut rows: Option<(&mut Vec<ConsoleRow>, Vec<ConsoleRow>)>,
    drop_last: bool,
) {
    if rebuild {
        *pane = dap_log_pane(JsonDoc::plain(lines.join("\n"), "log"));
        *follow = true;
        if let Some((k, new)) = rows.as_mut() {
            **k = std::mem::take(new);
        }
    } else {
        if lines.is_empty() && !drop_last {
            return;
        }
        let doc = std::sync::Arc::make_mut(&mut pane.doc);
        if drop_last {
            doc.truncate_lines(doc.lines().saturating_sub(1));
            if let Some((k, _)) = rows.as_mut() {
                k.pop();
            }
            let last = doc.lines().saturating_sub(1);
            pane.view.cursor = pane.view.cursor.min(last);
            pane.view.top = pane.view.top.min(last);
        }
        let doc = std::sync::Arc::make_mut(&mut pane.doc);
        let mut add = String::new();
        for line in lines {
            if !(doc.text.is_empty() && add.is_empty()) {
                add.push('\n');
            }
            add.push_str(line);
        }
        doc.append(&add);
        if let Some((k, new)) = rows.as_mut() {
            k.append(new);
        }
    }
    let quiet = !pane.busy() && !pane.view.selecting();
    if pane.doc.lines() > max && quiet {
        let drop = pane.doc.lines() - keep;
        let start = pane.doc.starts[drop] as usize;
        let kept = JsonDoc::plain(pane.doc.text[start..].to_string(), "log");
        let (cursor, top, col) = (pane.view.cursor, pane.view.top, pane.view.keys.col);
        *pane = dap_log_pane(kept);
        pane.view.cursor = cursor.saturating_sub(drop);
        pane.view.top = top.saturating_sub(drop);
        pane.view.keys.col = col;
        if let Some((k, _)) = rows.as_mut() {
            k.drain(..drop.min(k.len()));
        }
    }
    if *follow && quiet {
        let doc = pane.doc.clone();
        pane.view.to_end(&doc);
    }
}

impl EditorTab {
    /// The pane of the view in front.
    pub(crate) fn dap_view_pane(&self) -> &ViewerPane {
        match self.dap_view {
            DapView::Console => &self.dap_console,
            DapView::Protocol => &self.dap_output,
        }
    }

    /// Bring the trace's new lines into both views (from `poll`, never
    /// `render`): the protocol view takes every line, the console the
    /// ones [`console_line`] keeps, with their kinds and colours
    /// ([`console_row`]); neither doc gets an escape. Output waiting for
    /// its newline longer than `DAP_PARTIAL_WAIT` is logged first.
    pub(crate) fn sync_dap_output(&mut self) -> bool {
        let Some(dap) = self.dap.as_ref() else {
            return false;
        };
        let trace = dap.trace();
        trace.flush_partial_output(DAP_PARTIAL_WAIT);
        let tail = trace.lines_since(self.dap_trace_seen);
        if tail.total == self.dap_trace_seen && !tail.dropped {
            return false;
        }
        self.dap_trace_seen = tail.total;
        // A `\r` progress state replaces the row before it; the trace
        // (and the protocol view) keeps every line.
        let prev = (!tail.dropped)
            .then(|| self.dap_console_rows.last().map(|r| r.kind))
            .flatten();
        // Kludge launched the apps (`kludge debug --project`): their output
        // is the Output tab's, from Issei; the console keeps the debugger's
        // messages (js-debug sends `console.log` on its own).
        let launched = self.debug_set.as_ref().is_some_and(|s| s.launched);
        let (console, rows, drop_last) = if launched {
            let kept: Vec<String> = tail
                .lines
                .iter()
                .filter(|l| !is_program_output(l))
                .cloned()
                .collect();
            console_batch(&kept, prev)
        } else {
            console_batch(&tail.lines, prev)
        };
        let protocol: Vec<String> = tail
            .lines
            .iter()
            .map(|l| protocol_line(l).into_owned())
            .collect();
        append_log(
            &mut self.dap_output,
            &mut self.dap_output_follow,
            &protocol,
            tail.dropped,
            DAP_OUTPUT_MAX_LINES,
            DAP_OUTPUT_KEEP_LINES,
            None,
            false,
        );
        append_log(
            &mut self.dap_console,
            &mut self.dap_console_follow,
            &console,
            tail.dropped,
            DAP_CONSOLE_MAX_LINES,
            DAP_CONSOLE_KEEP_LINES,
            Some((&mut self.dap_console_rows, rows)),
            drop_last,
        );
        true
    }

    /// Both views follow the tail again (a REPL line, an answer).
    pub(crate) fn dap_follow_tail(&mut self) {
        self.dap_output_follow = true;
        self.dap_console_follow = true;
    }

    /// A key in the focused Output pane: `t` switches the view; else the
    /// viewer vocabulary over the view in front (yanks into the
    /// registers); what it passes on, the pane's own keys (`Esc` / `q`
    /// leave, `Tab` the next pane); the edit keys are inert.
    pub(crate) fn dap_output_key(&mut self, key: KeyEvent) -> bool {
        let regs = self.registers.clone();
        let view = self.dap_view;
        let pane = match view {
            DapView::Console => &mut self.dap_console,
            DapView::Protocol => &mut self.dap_output,
        };
        if key.code == KeyCode::Char('t') && key.modifiers == KeyModifiers::NONE && !pane.busy() {
            self.dap_view = view.other();
            self.set_status(
                format!("debug output: {} (t {})", self.dap_view.name(), view.name()),
                StatusKind::Info,
            );
            return true;
        }
        match pane.key(&key, &regs) {
            PaneKey::Pass => match key.code {
                KeyCode::Esc => {
                    let pane = match view {
                        DapView::Console => &mut self.dap_console,
                        DapView::Protocol => &mut self.dap_output,
                    };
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
        if self.dap_pane_focus == DapPaneFocus::Output {
            let (pane, follow) = match view {
                DapView::Console => (&self.dap_console, &mut self.dap_console_follow),
                DapView::Protocol => (&self.dap_output, &mut self.dap_output_follow),
            };
            let last = pane.doc.lines().saturating_sub(1);
            *follow = pane.view.cursor >= last;
        }
        true
    }

    /// Leave the Output pane: both views drop a selection / search being
    /// typed and follow the tail again.
    pub(crate) fn dap_output_reset(&mut self) {
        for pane in [&mut self.dap_console, &mut self.dap_output] {
            pane.view.clear_selection();
            pane.view.keys.clear_pending();
            pane.view.input = None;
            let doc = pane.doc.clone();
            pane.view.to_end(&doc);
        }
        self.dap_follow_tail();
    }

    pub(crate) fn render_dap_trace(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let title = self.dap_panel_title_at(focused, area.width);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(self.dap_pane_border_style(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.render_dap_console_in(frame, inner, focused);
    }

    /// The view in front (console or protocol) and the `:` line, inside
    /// `inner` (the host drew the frame: the debug panel's Output pane, a
    /// project's DEBUG CONSOLE tab).
    pub(crate) fn render_dap_console_in(&mut self, frame: &mut Frame, inner: Rect, focused: bool) {
        let mut inner = inner;
        // The `:` line takes the pane's bottom row (and the keys, so the
        // viewer draws as unfocused; the line, drawn last, places the
        // terminal cursor).
        let repl = (focused && self.dap_repl.is_some() && inner.height > 1).then(|| {
            inner.height -= 1;
            Rect {
                y: inner.y + inner.height,
                height: 1,
                ..inner
            }
        });
        // The lines were appended in `poll`; this only lays them out.
        let keys = focused && repl.is_none();
        match self.dap_view {
            DapView::Console => {
                let rows = &self.dap_console_rows;
                self.dap_console.render(
                    frame,
                    inner,
                    keys,
                    false,
                    Some(&|row, text| match rows.get(row) {
                        Some(r) => r.paint(text),
                        None => vec![(0, text.len(), Style::default())],
                    }),
                );
            }
            DapView::Protocol => {
                self.dap_output.render(
                    frame,
                    inner,
                    keys,
                    false,
                    Some(&|_, text| dap_trace_segs(text)),
                );
            }
        }
        if let Some(row) = repl {
            self.render_dap_repl(frame, row);
        }
    }

    /// The Output pane's title at full width.
    #[cfg(test)]
    pub(crate) fn dap_panel_title(&self, focused: bool) -> String {
        self.dap_panel_title_at(focused, u16::MAX)
    }

    /// The Output pane's title for a pane `width` columns wide: the state,
    /// the view and the way to the other one; focused, `f zoom`, the mode
    /// and the keys too (under `DAP_TITLE_FULL_WIDTH` only `f zoom`).
    pub(crate) fn dap_panel_title_at(&self, focused: bool, width: u16) -> String {
        let base = match &self.dap_state {
            // A run (picker `r`): `run: <name>`, then how it ended.
            DapState::Idle if self.dap_run_title.is_some() => {
                format!("debug | {}", self.dap_run_title.as_deref().unwrap_or_default())
            }
            // A debug set's front app, not attached: where it is (8.15) -
            // also while a retry connects, so the title does not flicker.
            DapState::Idle | DapState::Initializing if self.debug_set_front_note().is_some() => {
                format!("debug | {}", self.debug_set_front_note().unwrap_or_default())
            }
            DapState::Idle => "debug | idle".to_string(),
            DapState::Initializing if self.dap_attaching() => "debug | attaching...".to_string(),
            DapState::Initializing => "debug | initializing".to_string(),
            DapState::Running => "debug | running".to_string(),
            DapState::Stopped {
                exception: Some(x),
                line,
                ..
            } => format!(
                "debug | stopped (exception: {}{})",
                dap_actions::title_text(x, 40),
                line.map(|l| format!(" :{l}")).unwrap_or_default()
            ),
            DapState::Stopped { reason, line, .. } => format!(
                "debug | stopped ({:?}{})",
                reason,
                line.map(|l| format!(" :{l}")).unwrap_or_default()
            ),
        };
        // In a debug set the console is the front app's: say whose.
        let view = match self.debug_set.as_ref() {
            Some(set) => format!("{} {}", set.apps[set.front].cfg.app, self.dap_view.name()),
            None => self.dap_view.name().to_string(),
        };
        let other = self.dap_view.other().name();
        // `z` is the viewer's `zz` / `za` here, so the zoom is `f`; it comes
        // early, where a cut title still shows it.
        if focused && self.dap_repl.is_some() {
            format!("{base} | repl | Enter eval | Up Down history | Esc")
        } else if focused && width >= DAP_TITLE_FULL_WIDTH {
            format!(
                "{base} | {view} | f zoom | t {other} | {} | / v y = - Tab q",
                self.dap_view_pane().view.mode_label()
            )
        } else if focused {
            // Narrow (the two-column layout under ~115 columns): the
            // state short, so the view and its keys still read.
            format!(
                "debug | {} | {view} | f zoom | t {other}",
                self.dap_state_short()
            )
        } else {
            // Unfocused panels still need an obvious way in and out.
            // Most users panic the first time the panel pops up,
            // mistake it for a terminal, and can't find the keys. The
            // title is on screen - put them there.
            format!("{base} | {view} | <leader> d t focus | <leader> o hide")
        }
    }

    /// The state in a few columns: `stopped :42`, `exception :42`.
    fn dap_state_short(&self) -> String {
        let at = |line: &Option<u32>| line.map(|l| format!(" :{l}")).unwrap_or_default();
        match &self.dap_state {
            DapState::Idle if self.dap_run_title.is_some() => {
                self.dap_run_title.clone().unwrap_or_default()
            }
            DapState::Idle | DapState::Initializing if self.debug_set_front_note().is_some() => {
                self.debug_set
                    .as_ref()
                    .map(|set| set.apps[set.front].word(&DapState::Idle))
                    .unwrap_or("idle")
                    .into()
            }
            DapState::Idle => "idle".into(),
            DapState::Initializing if self.dap_attaching() => "attaching...".into(),
            DapState::Initializing => "initializing".into(),
            DapState::Running => "running".into(),
            DapState::Stopped {
                exception: Some(_),
                line,
                ..
            } => format!("exception{}", at(line)),
            DapState::Stopped { line, .. } => format!("stopped{}", at(line)),
        }
    }

    /// A launch started: the console says what runs.
    pub(crate) fn dap_note_launch(&self, launch: &LaunchConfig) {
        let Some(t) = self.dap_trace() else { return };
        let what = if !launch.program.is_empty() {
            format!(" ({})", launch.program)
        } else if let Some(m) = launch.extra.get("module").and_then(|v| v.as_str()) {
            format!(" (module {m})")
        } else {
            String::new()
        };
        let verb = if self.dap_attaching() {
            "attaching to"
        } else {
            "launched"
        };
        t.log_note(&format!("{verb} {}{what}", launch.name));
    }

    /// A stop's console line, `stopped: <reason> at <file>:<line>` (the
    /// location when known; the stack answer brings it otherwise).
    pub(crate) fn dap_note_stop(&self, reason: &str, at: Option<(&Path, u32)>) {
        let Some(t) = self.dap_trace() else { return };
        match at {
            Some((file, line)) => {
                let cwd = self.ctx.cwd_buf();
                let shown = file.strip_prefix(&cwd).unwrap_or(file);
                t.log_note(&format!("stopped: {reason} at {}:{line}", shown.display()));
            }
            None => t.log_note(&format!("stopped: {reason}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: &str = "[12:00:00.000] ";

    fn raw(prefix: &str, body: &str) -> String {
        format!("{STAMP}{prefix} {body}")
    }

    /// The console mapping, line by line: the program's output as it
    /// was, kludge's notes led by `--`, errors by `!!`, the REPL plain /
    /// cyan; protocol lines and telemetry left out.
    #[test]
    fn the_protocol_view_shows_the_time_of_day() {
        assert_eq!(
            protocol_line("[2026-11-05T15:00:00.123456Z] !! debug   init"),
            "[15:00:00.123] !! debug   init"
        );
        assert_eq!(
            protocol_line("[2026-11-05T15:00:00.123456Z] .. stdout  \x1b[31mred\x1b[0m"),
            "[15:00:00.123] .. stdout  red"
        );
        assert_eq!(protocol_line("[15:00:00.123] >> x"), "[15:00:00.123] >> x");
        assert_eq!(protocol_line("short"), "short");
    }

    #[test]
    fn console_line_maps_each_kind() {
        use ConsoleKind::*;
        let cases: &[(String, Option<(ConsoleKind, &str, bool)>)] = &[
            (
                raw(".. stdout ", "INFO:     Uvicorn running"),
                Some((Stdout, "INFO:     Uvicorn running", false)),
            ),
            (
                raw(".. stdout ", "    indented"),
                Some((Stdout, "    indented", false)),
            ),
            (raw(".. stdout ", ""), Some((Stdout, "", false))),
            (
                raw(".. stderr ", "Traceback (most recent call last):"),
                Some((Stderr, "Traceback (most recent call last):", false)),
            ),
            (
                raw(".. console", "Debugger warning"),
                Some((Adapter, "Debugger warning", false)),
            ),
            (raw(".. importa", "big"), Some((Adapter, "big", false))),
            (raw(".. telemet", "{}"), None),
            (raw(".. custom ", "x"), Some((Stdout, "x", false))),
            (
                raw("!! note   ", "launched api"),
                Some((Note, "launched api", false)),
            ),
            (raw("!! note   ", "> x.y"), Some((Input, "> x.y", false))),
            (
                raw("!! note   ", "= a -> 1"),
                Some((Value, "= a -> 1", false)),
            ),
            (
                raw("!! value  ", "<x.y|repl|7>"),
                Some((Value, "<x.y|repl|7>", false)),
            ),
            (
                raw("!! error  ", "exception: boom"),
                Some((Error, "exception: boom", false)),
            ),
            (
                raw("!! stderr ", "adapter noise"),
                Some((Stderr, "adapter noise", false)),
            ),
            (raw("!! debug  ", "initialize sent"), None),
            (raw("!! debug  ", "> not a repl line"), None),
            (raw(">>        ", "{\"seq\":1}"), None),
            (raw("<<        ", "{\"seq\":2}"), None),
            ("not a trace line".to_string(), None),
        ];
        for (line, want) in cases {
            assert_eq!(console_line(line), *want, "{line:?}");
        }
        // An empty note body (`log_raw` writes no trailing space).
        assert_eq!(
            console_line(&format!("{STAMP}!! note   ")),
            Some((Note, "", false))
        );
        // The tenth column: `+` an open line, `<` a replacing one.
        assert_eq!(
            console_line(&raw(".. stdout+", " 10%")),
            Some((Stdout, " 10%", false))
        );
        assert_eq!(
            console_line(&raw(".. stdout<", " 50%")),
            Some((Stdout, " 50%", true))
        );
        assert_eq!(
            console_line(&raw(".. consol<", "x")),
            Some((Adapter, "x", true))
        );
        assert_eq!(
            console_line(&raw(".. stderr+", "e")),
            Some((Stderr, "e", false))
        );
        assert_eq!(console_line(&raw(".. telem+", "{}")), None);
        assert_eq!(Note.lead(), "-- ");
        assert_eq!(Error.lead(), "!! ");
        assert_eq!(Stdout.lead(), "");
    }

    /// One poll of the trace into a console and a protocol view, as
    /// `sync_dap_output` does it.
    fn poll(
        t: &kludge_dap::DapTrace,
        seen: &mut u64,
        console: &mut ViewerPane,
        rows: &mut Vec<ConsoleRow>,
        protocol: &mut ViewerPane,
    ) {
        let tail = t.lines_since(*seen);
        *seen = tail.total;
        let prev = rows.last().map(|r| r.kind);
        let (lines, new, drop_last) = console_batch(&tail.lines, prev);
        let mut follow = true;
        append_log(
            console,
            &mut follow,
            &lines,
            false,
            DAP_CONSOLE_MAX_LINES,
            DAP_CONSOLE_KEEP_LINES,
            Some((rows, new)),
            drop_last,
        );
        append_log(
            protocol,
            &mut follow,
            &tail.lines,
            false,
            DAP_CONSOLE_MAX_LINES,
            DAP_CONSOLE_KEEP_LINES,
            None,
            false,
        );
    }

    /// K2 section 6: a `\r` progress bar flushed in pieces is one console
    /// line in its last state - read in one poll or one poll per piece;
    /// the protocol view keeps all three; another category's `\r` line
    /// does not replace it.
    #[test]
    fn a_progress_line_replaces_its_console_row() {
        for per_piece in [false, true] {
            let t = kludge_dap::DapTrace::disabled();
            let mut console = dap_log_pane(JsonDoc::empty("log"));
            let mut protocol = dap_log_pane(JsonDoc::empty("log"));
            let mut rows = Vec::new();
            let mut seen = 0;
            t.log_note("launched app");
            poll(&t, &mut seen, &mut console, &mut rows, &mut protocol);
            for piece in [" 10%", "\r 50%", "\r100%\n"] {
                t.log_output("stdout", piece);
                t.flush_partial_output(std::time::Duration::ZERO);
                if per_piece {
                    poll(&t, &mut seen, &mut console, &mut rows, &mut protocol);
                }
            }
            poll(&t, &mut seen, &mut console, &mut rows, &mut protocol);
            assert_eq!(
                console.doc.text, "-- launched app\n100%",
                "per piece: {per_piece}"
            );
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[1].kind, ConsoleKind::Stdout);
            assert_eq!(protocol.doc.lines(), 4, "{}", protocol.doc.text);
            assert!(console.view.cursor < console.doc.lines());

            // stderr's `\r` after an open stdout line: its own row.
            t.log_output("stdout", "loading");
            t.flush_partial_output(std::time::Duration::ZERO);
            poll(&t, &mut seen, &mut console, &mut rows, &mut protocol);
            t.log_output("stderr", "\rwarn\n");
            poll(&t, &mut seen, &mut console, &mut rows, &mut protocol);
            assert_eq!(
                console.doc.text, "-- launched app\n100%\nloading\nwarn",
                "per piece: {per_piece}"
            );
        }
    }

    /// The real trace's lines go through the mapping (its prefixes are
    /// the ones the mapping reads).
    #[test]
    fn the_trace_and_the_mapping_agree() {
        let t = kludge_dap::DapTrace::disabled();
        t.log_output("stdout", "hello\n");
        t.log_note("> 1+1");
        t.log_value("2");
        t.log_error("bad");
        t.log_note("launched app");
        let got: Vec<_> = t
            .lines_since(0)
            .lines
            .iter()
            .map(|l| console_line(l).map(|(k, b, _)| format!("{}{b}", k.lead())))
            .collect();
        assert_eq!(
            got,
            [
                Some("hello".to_string()),
                Some("> 1+1".to_string()),
                Some("2".to_string()),
                Some("!! bad".to_string()),
                Some("-- launched app".to_string()),
            ]
        );
    }
}
