//! Centered overlay rendered on top of any tab when the user toggles `~`.
//! State (selection, search query, kill confirm) lives here; the sampled
//! data comes from [`crate::sysmon::SysMonitor`].

use std::sync::Arc;

use crossterm::event::{Event, KeyCode};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Paragraph, Row, Sparkline, Table, TableState, Wrap},
};

use crate::sysmon::{ProcessInfo, Snapshot, SysMonitor};

pub struct ProcessView {
    selected: usize,
    search: String,
    search_active: bool,
    spark_focus: SparkFocus,
    confirm_kill: Option<(u32, String)>,
    status: Option<String>,
}

#[derive(Clone, Copy)]
enum SparkFocus {
    Cpu,
    Mem,
}

pub enum ProcessOutcome {
    Continue,
    Close,
}

impl ProcessView {
    pub fn new() -> Self {
        Self {
            selected: 0,
            search: String::new(),
            search_active: false,
            spark_focus: SparkFocus::Cpu,
            confirm_kill: None,
            status: None,
        }
    }

    /// A terminal paste: its first line extends the process search while
    /// the `/` prompt is up.
    pub fn paste(&mut self, text: &str) {
        if self.search_active {
            self.search.push_str(&kludge_tab_api::paste_line(text));
            self.selected = 0;
        }
    }

    pub fn handle_event(
        &mut self,
        event: &Event,
        monitor: &Arc<SysMonitor>,
    ) -> ProcessOutcome {
        let Event::Key(key) = event else {
            return ProcessOutcome::Continue;
        };
        if !key.is_press() {
            return ProcessOutcome::Continue;
        }

        if let Some((pid, name)) = self.confirm_kill.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    let ok = monitor.kill(pid);
                    self.confirm_kill = None;
                    self.status = Some(if ok {
                        format!("sent SIGTERM to {pid} ({name})")
                    } else {
                        format!("kill {pid} failed (gone or denied)")
                    });
                }
                _ => {
                    self.confirm_kill = None;
                    self.status = Some("kill cancelled".into());
                }
            }
            return ProcessOutcome::Continue;
        }

        if self.search_active {
            match key.code {
                KeyCode::Char(c) => self.search.push(c),
                KeyCode::Backspace => {
                    self.search.pop();
                }
                KeyCode::Esc | KeyCode::Enter => self.search_active = false,
                _ => {}
            }
            self.selected = 0;
            return ProcessOutcome::Continue;
        }

        match key.code {
            KeyCode::Char('~') | KeyCode::Esc => return ProcessOutcome::Close,
            KeyCode::Char('j') | KeyCode::Down => {
                self.selected = self.selected.saturating_add(1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                self.spark_focus = match self.spark_focus {
                    SparkFocus::Cpu => SparkFocus::Mem,
                    SparkFocus::Mem => SparkFocus::Cpu,
                };
            }
            KeyCode::Char('/') => {
                self.search_active = true;
                self.status = None;
            }
            KeyCode::Char('K') => {
                let snap = monitor.snapshot();
                let filtered = filter(&snap.processes, &self.search);
                if let Some(p) = filtered.get(self.selected) {
                    self.confirm_kill = Some((p.pid, p.name.clone()));
                }
            }
            _ => {}
        }
        ProcessOutcome::Continue
    }

    pub fn render(&mut self, frame: &mut Frame, full: Rect, monitor: &Arc<SysMonitor>) {
        let area = centered(full, 75, 80);
        kludge_tab_api::overlay::clear(frame, area);

        let snap = monitor.snapshot();

        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                " system  (~ to close) ",
                Style::default().fg(Color::LightMagenta).bold(),
            ))
            .border_style(Style::default().fg(Color::LightMagenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let layout = Layout::vertical([
            Constraint::Length(2), // CPU
            Constraint::Length(2), // Mem
            Constraint::Length(1), // blank
            Constraint::Fill(1),   // table
            Constraint::Length(1), // search
            Constraint::Length(1), // hint / confirm / status
        ])
        .split(inner);

        render_meter(
            frame,
            layout[0],
            "CPU",
            snap.cpu_total,
            &snap.cpu_history,
            matches!(self.spark_focus, SparkFocus::Cpu),
            Some(format!(
                "load {:.2} / {:.2} / {:.2}",
                snap.load_1, snap.load_5, snap.load_15
            )),
        );
        render_meter(
            frame,
            layout[1],
            "Mem",
            snap.mem_pct,
            &snap.mem_history,
            matches!(self.spark_focus, SparkFocus::Mem),
            Some(format!(
                "{} / {}",
                fmt_bytes(snap.mem_used),
                fmt_bytes(snap.mem_total)
            )),
        );

        let filtered = filter(&snap.processes, &self.search);
        if self.selected >= filtered.len() && !filtered.is_empty() {
            self.selected = filtered.len() - 1;
        }
        if filtered.is_empty() {
            self.selected = 0;
        }
        self.render_table(frame, layout[3], &filtered);

        // Search line
        let search_line = if self.search_active {
            Line::from(vec![
                Span::styled(" / ", Style::default().fg(Color::LightCyan).bold()),
                Span::styled(
                    self.search.clone(),
                    Style::default().fg(Color::White),
                ),
            ])
        } else if self.search.is_empty() {
            Line::from(Span::styled(
                " (press / to filter)",
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Line::from(vec![
                Span::styled(" filter: ", Style::default().fg(Color::DarkGray)),
                Span::styled(self.search.clone(), Style::default().fg(Color::Gray)),
            ])
        };
        let line_w = search_line.width() as u16;
        frame.render_widget(Paragraph::new(search_line), layout[4]);
        if self.search_active {
            let r = layout[4];
            kludge_tab_api::place_cursor(frame, r, r.x.saturating_add(line_w), r.y);
        }

        // Footer: confirm > status > default hint
        let footer = if let Some((pid, name)) = &self.confirm_kill {
            Line::from(vec![
                Span::styled(
                    format!(" kill {pid} ({name}) ? "),
                    Style::default().fg(Color::Black).bg(Color::LightRed).bold(),
                ),
                Span::raw(" "),
                Span::styled("y/N", Style::default().fg(Color::LightRed).bold()),
            ])
        } else if let Some(msg) = &self.status {
            Line::from(Span::styled(
                format!(" {msg}"),
                Style::default().fg(Color::LightGreen),
            ))
        } else {
            footer_hint()
        };
        frame.render_widget(
            Paragraph::new(footer).wrap(Wrap { trim: false }),
            layout[5],
        );
    }

    fn render_table(&self, frame: &mut Frame, area: Rect, procs: &[&ProcessInfo]) {
        let header = Row::new(vec![
            Cell::from("PID"),
            Cell::from("NAME"),
            Cell::from("CPU%"),
            Cell::from("MEM"),
        ])
        .style(
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
        let rows: Vec<Row> = procs
            .iter()
            .map(|p| {
                Row::new(vec![
                    Cell::from(p.pid.to_string()),
                    Cell::from(truncate(&p.name, 32)),
                    Cell::from(format!("{:>5.1}", p.cpu)),
                    Cell::from(fmt_bytes(p.mem_bytes)),
                ])
            })
            .collect();
        let widths = [
            Constraint::Length(8),
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(10),
        ];
        let table = Table::new(rows, widths)
            .header(header)
            .row_highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightMagenta)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▌ ");
        let mut state = TableState::default();
        if !procs.is_empty() {
            state.select(Some(self.selected.min(procs.len().saturating_sub(1))));
        }
        frame.render_stateful_widget(table, area, &mut state);
    }
}

fn render_meter(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    value: f32,
    history: &[u64],
    focused: bool,
    suffix: Option<String>,
) {
    let cols = Layout::horizontal([
        Constraint::Length(6),  // "CPU "
        Constraint::Fill(1),    // sparkline
        Constraint::Length(8),  // " 46.2%"
        Constraint::Length(28), // suffix (load avg / GB total)
    ])
    .split(area);

    let label_style = if focused {
        Style::default()
            .fg(Color::LightCyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(format!(" {label}"), label_style))),
        cols[0],
    );

    let spark_style = if focused {
        Style::default().fg(Color::LightMagenta)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let spark = Sparkline::default().data(history).style(spark_style).max(100);
    frame.render_widget(spark, cols[1]);

    let pct_color = match value as u32 {
        0..=49 => Color::LightGreen,
        50..=79 => Color::LightYellow,
        _ => Color::LightRed,
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(" {value:>5.1}%"),
            Style::default().fg(pct_color).bold(),
        ))),
        cols[2],
    );

    if let Some(s) = suffix {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {s}"),
                Style::default().fg(Color::Gray),
            ))),
            cols[3],
        );
    }
}

fn footer_hint() -> Line<'static> {
    let pieces: &[(&str, &str)] = &[
        ("j/k", "select"),
        ("/", "search"),
        ("K", "kill"),
        ("g", "spark"),
        ("~", "close"),
    ];
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (i, (k, d)) in pieces.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" | ", Style::default().fg(Color::DarkGray)));
        }
        spans.push(Span::styled(
            format!(" {k}"),
            Style::default().fg(Color::LightMagenta),
        ));
        spans.push(Span::styled(
            format!(" {d}"),
            Style::default().fg(Color::DarkGray),
        ));
    }
    Line::from(spans)
}

fn filter<'a>(procs: &'a [ProcessInfo], q: &str) -> Vec<&'a ProcessInfo> {
    if q.is_empty() {
        return procs.iter().collect();
    }
    let needle = q.to_lowercase();
    procs
        .iter()
        .filter(|p| {
            p.name.to_lowercase().contains(&needle)
                || p.pid.to_string().contains(&needle)
                || p.cmd.to_lowercase().contains(&needle)
        })
        .collect()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
        out.push_str(&"..."[..max.min(3)]);
        out
    }
}

fn fmt_bytes(b: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let f = b as f64;
    if f >= GB {
        format!("{:.1} GB", f / GB)
    } else if f >= MB {
        format!("{:.0} MB", f / MB)
    } else if f >= KB {
        format!("{:.0} KB", f / KB)
    } else {
        format!("{b} B")
    }
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(v)[0]
}

// Suppress an unused warning from the helper used by ProcessView; keeps the
// associated pieces grouped here.
#[allow(dead_code)]
fn _touch(snap: &Snapshot) -> usize {
    snap.processes.len()
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn long_names_are_cut_with_an_ascii_marker_on_char_boundaries() {
        assert_eq!(truncate("short", 32), "short");
        let cut = truncate("com.apple.accessibility.mediaaccessibilityd", 32);
        assert_eq!(cut, "com.apple.accessibility.media...");
        assert_eq!(cut.chars().count(), 32);
        // Multi-byte names are cut on chars, not bytes.
        assert_eq!(truncate("ééééé", 4), "é...");
        assert_eq!(truncate("abcdef", 2), "..");
    }
}
