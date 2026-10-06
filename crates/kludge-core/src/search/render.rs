//! Drawing the workspace search modal. Pure: reads [`SearchModal`] and
//! paints — no channel is drained and no file is read here.

use kludge_tab_api::SearchMode;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use super::{SearchModal, semantic::SemOutcome};

const ACCENT: Color = Color::LightCyan;
const HIT_BG: Color = Color::Indexed(237);
const SPINNER: &[char] = &['|', '/', '-', '\\'];

/// Below this panel width the preview stacks under the results.
pub const STACK_BELOW: u16 = 100;

/// The panel: 90% × 80%, centred.
pub fn panel_rect(area: Rect) -> Rect {
    let v = Layout::vertical([Constraint::Percentage(80)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(90)])
        .flex(Flex::Center)
        .split(v)[0]
}

/// Results and preview rects for a body rect: side by side (45/55), or
/// stacked with the preview at 40% below when the panel is narrow.
pub fn body_split(body: Rect, panel_width: u16) -> (Rect, Rect) {
    if panel_width < STACK_BELOW {
        let v =
            Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).split(body);
        (v[0], v[1])
    } else {
        let h = Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
            .split(body);
        (h[0], h[1])
    }
}

/// Paint the modal over `frame`.
pub fn render(m: &SearchModal, frame: &mut Frame) {
    let area = panel_rect(frame.area());
    if area.width < 10 || area.height < 6 {
        return;
    }
    kludge_tab_api::overlay::clear(frame, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(" search ", Style::default().fg(ACCENT).bold()))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .split(inner);

    frame.render_widget(Paragraph::new(chips_line(m, rows[0].width)), rows[0]);
    let q = query_line(m);
    let q_w = q.width() as u16;
    frame.render_widget(Paragraph::new(q), rows[1]);
    // The terminal cursor after the query (a form below takes it over).
    kludge_tab_api::place_cursor(frame, rows[1], rows[1].x.saturating_add(q_w), rows[1].y);

    // One rule under the query, then results | preview (or stacked).
    let body = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(rows[2]);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(Color::DarkGray)),
        body[0],
    );
    let (results, preview) = body_split(body[1], area.width);
    let stacked = area.width < STACK_BELOW;
    let res_block = if stacked {
        Block::default()
    } else {
        Block::default()
            .borders(Borders::RIGHT)
            .border_style(Style::default().fg(Color::DarkGray))
    };
    let res_inner = res_block.inner(results);
    frame.render_widget(res_block, results);
    render_results(m, frame, res_inner);

    let pv_block = if stacked {
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(Color::DarkGray))
    } else {
        Block::default()
    };
    let pv_inner = pv_block.inner(preview);
    frame.render_widget(pv_block, preview);
    render_preview(m, frame, pv_inner);

    frame.render_widget(Paragraph::new(footer_line(m, rows[3].width)), rows[3]);

    // A form (F6 root / F7 filters) sits over the panel and takes keys.
    match &m.overlay {
        Some(super::Overlay::Root(f)) => f.form.render(frame, area),
        Some(super::Overlay::Filter(f)) => f.render(frame, area),
        None => {}
    }
}

fn chips_line(m: &SearchModal, width: u16) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (mode, label)) in [
        (SearchMode::Files, "Files"),
        (SearchMode::Text, "Text"),
        (SearchMode::Semantic, "Semantic"),
        (SearchMode::Ask, "Ask"),
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            spans.push(Span::styled(" | ", Style::default().fg(Color::DarkGray)));
        }
        let st = if mode == m.mode {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        spans.push(Span::styled(format!(" {label} "), st));
    }
    // The filter in force as chips (F7 edits the form; tokens in the
    // query override it), then the root (F6 changes it).
    spans.push(Span::styled("  F7 ", Style::default().fg(Color::DarkGray)));
    let chips = m.chips();
    if chips.is_empty() {
        spans.push(Span::styled("filter", Style::default().fg(Color::DarkGray)));
    } else {
        // At most half the row; the root keeps the rest.
        let budget = (width as usize / 2).max(8);
        let text = fit(&chips.join(" "), budget);
        spans.push(Span::styled(text, Style::default().fg(Color::Yellow)));
    }
    let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let root = m.root.display().to_string();
    let room = (width as usize).saturating_sub(used + 2 + 3);
    if room > 3 {
        let root = tail_fit(&root, room);
        let gap = (width as usize).saturating_sub(used + 3 + root.chars().count());
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled("F6 ", Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(root, Style::default().fg(Color::Gray)));
    }
    Line::from(spans)
}

fn query_line(m: &SearchModal) -> Line<'static> {
    let prompt = match m.mode {
        SearchMode::Ask => " ? ",
        _ => " > ",
    };
    let mut spans = vec![
        Span::styled(prompt, Style::default().fg(ACCENT).bold()),
        Span::styled(m.query.clone(), Style::default().bold()),
    ];
    // Text mode's replace line rides after the query: `=> replacement`.
    if let Some(r) = &m.replace {
        spans.push(Span::styled("  => ", Style::default().fg(Color::LightYellow).bold()));
        spans.push(Span::styled(r.text.clone(), Style::default().bold()));
    }
    Line::from(spans)
}

fn footer_line(m: &SearchModal, width: u16) -> Line<'static> {
    let spin = || {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        SPINNER[(ms / 80) as usize % SPINNER.len()]
    };
    let ms = |d: std::time::Duration| format!("{} ms", d.as_millis());
    let (count, timing) = match m.mode {
        SearchMode::Files => {
            let n = m.files.paths.len();
            let count = format!(
                "{} / {}{} paths",
                m.files.ranked.len(),
                n,
                if m.files.capped { "+ (capped)" } else { "" }
            );
            let timing = match (m.files.walk_rx.is_some(), m.files.walk_elapsed) {
                (true, _) => format!("{} walking", spin()),
                (false, Some(d)) => format!(
                    "walk {} | rank {:.1} ms",
                    ms(d),
                    m.files.last_rank.as_secs_f64() * 1e3
                ),
                _ => String::new(),
            };
            (count, timing)
        }
        SearchMode::Text => {
            let n = m.text.hits.len();
            let count = if n >= super::grep::MAX_HITS {
                format!("{n}+ hits (capped)")
            } else {
                format!("{n} hits")
            };
            let timing = if m.text.rx.is_some() {
                format!("{} searching", spin())
            } else {
                m.text.elapsed.map(ms).unwrap_or_default()
            };
            (count, timing)
        }
        SearchMode::Semantic => {
            let count = format!("{} hits", m.sem_hits().len());
            let timing = if m.sem.rx.is_some() && m.deps.index.embedder().is_loading() {
                format!("{} {}", spin(), kludge_agents::embeddings::LOADING_STATUS)
            } else if m.sem.rx.is_some() {
                format!("{} embedding", spin())
            } else {
                m.sem.elapsed.map(ms).unwrap_or_default()
            };
            (count, timing)
        }
        SearchMode::Ask => {
            let count = format!("{} sources", m.ask.sources.len());
            let timing = if m.ask.spinning() {
                format!("{} answering", spin())
            } else {
                m.ask.elapsed.map(ms).unwrap_or_default()
            };
            (count, timing)
        }
    };
    // Indexing (`i`) and its outcome outrank the mode's own timing.
    let timing = match (&m.indexing, &m.notice) {
        (Some(job), _) => format!("{} {}", spin(), job.status()),
        (None, Some(n)) => n.clone(),
        (None, None) => timing,
    };
    let left = format!(" {count} | {} | {timing}", m.backend());
    let keys = if let Some(r) = &m.replace {
        if r.reviewing {
            "Space exclude | Up/Down select | Enter apply | Esc edit "
        } else {
            "type replacement ($1 groups) | Enter review | Esc cancel "
        }
    } else if m.mode == SearchMode::Text && !m.text.hits.is_empty() {
        "F2 replace | Tab mode | Up/Down select | S-Up/Down scroll | Enter open | Esc close "
    } else if m.can_send_to_chat() {
        "F2 send to chat | Tab mode | Up/Down select | S-Up/Down scroll | Enter open | Esc close "
    } else {
        "Tab mode | Up/Down select | S-Up/Down scroll | Enter open | Esc close "
    };
    Line::from(footer_spans(left, keys, width as usize))
}

/// The footer's stats on the left and key hints on the right. The
/// spelled-out hints run longer than the old arrow glyphs did, so when
/// they don't fit the scroll hint goes first, then all of them.
fn footer_spans(left: String, keys: &'static str, width: usize) -> Vec<Span<'static>> {
    const SCROLL: &str = "S-Up/Down scroll | ";
    let used = left.chars().count();
    let short = keys.replace(SCROLL, "");
    let keys = [keys.to_string(), short]
        .into_iter()
        .find(|k| used + k.chars().count() < width);
    let mut spans = vec![Span::styled(left, Style::default().fg(Color::Gray))];
    if let Some(keys) = keys {
        let gap = width - used - keys.chars().count();
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(keys, Style::default().fg(Color::DarkGray)));
    }
    spans
}

/// Text mode's replace preview: one row per hit, `+` / `-` for included /
/// excluded, then `old -> new` (the line as it is, and as it would be).
fn render_replace_rows(m: &SearchModal, r: &super::ReplaceState, frame: &mut Frame, area: Rect) {
    let w = area.width as usize;
    let h = area.height as usize;
    let top = scroll_top(m.selected, m.text.hits.len(), h);
    let lines: Vec<Line<'static>> = m
        .text
        .hits
        .iter()
        .enumerate()
        .skip(top)
        .take(h)
        .map(|(i, hit)| {
            let out = r.excluded.contains(&i);
            let mark = if out { "- " } else { "+ " };
            let loc = format!("{}:{}", rel(m, &hit.path), hit.line);
            let old = hit.preview.trim().to_string();
            let new = r
                .preview(&hit.preview)
                .map(|n| n.trim().to_string())
                .unwrap_or_else(|| old.clone());
            let room = w.saturating_sub(loc.chars().count() + 4);
            let half = room.saturating_sub(4) / 2;
            let sel = i == m.selected;
            let base = if sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let dim = if out { Color::DarkGray } else { Color::Gray };
            Line::from(vec![
                Span::styled(mark, base.fg(if out { Color::DarkGray } else { Color::LightGreen })),
                Span::styled(loc, base.fg(ACCENT)),
                Span::styled("  ", base),
                Span::styled(fit(&old, half), base.fg(dim)),
                Span::styled(" -> ", base.fg(Color::DarkGray)),
                Span::styled(fit(&new, half), base.fg(if out { Color::DarkGray } else { Color::LightYellow })),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn message(frame: &mut Frame, area: Rect, text: &str) {

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(" {text}"),
            Style::default().fg(Color::DarkGray).italic(),
        )))
        .wrap(Wrap { trim: false }),
        area,
    );
}

fn rel(m: &SearchModal, p: &std::path::Path) -> String {
    p.strip_prefix(&m.root).unwrap_or(p).display().to_string()
}

fn render_results(m: &SearchModal, frame: &mut Frame, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let w = area.width as usize;
    let rows: Vec<Line<'static>> = match m.mode {
        SearchMode::Files => {
            if m.files.ranked.is_empty() {
                let msg = if m.files.walk_rx.is_some() {
                    "walking..."
                } else if m.files.paths.is_empty() {
                    "no files under this root"
                } else if m.files.visible().is_empty() {
                    "no files match the filter"
                } else {
                    "no matches"
                };
                return message(frame, area, msg);
            }
            let visible = m.files.visible();
            m.files
                .ranked
                .iter()
                .filter_map(|r| visible.get(r.idx).map(|p| (p, r)))
                .map(|(path, r)| {
                    let mut spans = Vec::new();
                    let mut hl = r.indices.iter().peekable();
                    for (i, ch) in path.chars().enumerate().take(w.saturating_sub(2)) {
                        let on = hl.peek().is_some_and(|&&x| x == i);
                        if on {
                            hl.next();
                        }
                        let st = if on {
                            Style::default().fg(Color::LightMagenta).bold()
                        } else {
                            Style::default()
                        };
                        spans.push(Span::styled(ch.to_string(), st));
                    }
                    Line::from(spans)
                })
                .collect()
        }
        SearchMode::Text => {
            if m.text.hits.is_empty() {
                let msg = if let Some(e) = &m.text.error {
                    e.clone()
                } else if m.query_text().trim().is_empty() {
                    "type to grep this workspace (regex, or literal if it isn't one)".into()
                } else if m.text.rx.is_some()
                    || m.text.fired_for.as_deref() != Some(m.query.as_str())
                {
                    "searching...".into()
                } else {
                    "no matches".into()
                };
                return message(frame, area, &msg);
            }
            if let Some(r) = &m.replace {
                // The preview: `+` included / `-` excluded, old -> new.
                return render_replace_rows(m, r, frame, area);
            }
            m.text
                .hits
                .iter()
                .map(|h| {
                    let loc = format!("{}:{}:{}", rel(m, &h.path), h.line, h.col);
                    let room = w.saturating_sub(loc.chars().count() + 2);
                    Line::from(vec![
                        Span::styled(loc, Style::default().fg(ACCENT)),
                        Span::raw("  "),
                        Span::styled(
                            fit(h.preview.trim_start(), room),
                            Style::default().fg(Color::Gray),
                        ),
                    ])
                })
                .collect()
        }
        SearchMode::Semantic => match &m.sem.shown {
            _ if m.sem_message().is_some() => {
                return message(frame, area, &m.sem_message().unwrap_or_default());
            }
            Some(SemOutcome::Hits(hits)) => hits
                .iter()
                .map(|h| {
                    Line::from(vec![
                        Span::styled(
                            format!("{:.2} ", h.score),
                            Style::default().fg(Color::Yellow),
                        ),
                        Span::styled(
                            fit(
                                &format!("{}:{}-{}", h.path, h.start_line, h.end_line),
                                w.saturating_sub(5),
                            ),
                            Style::default().fg(ACCENT),
                        ),
                    ])
                })
                .collect(),
            _ => return message(frame, area, "embedding..."),
        },
        SearchMode::Ask => {
            if let Some(job) = &m.indexing {
                return message(frame, area, &format!("{}...", job.status()));
            }
            if let Some(msg) = &m.ask.message {
                return message(frame, area, msg);
            }
            if m.ask.sources.is_empty() {
                let msg = if m.ask.spinning() {
                    "retrieving sources..."
                } else if m.ask_agent.is_none() {
                    super::ask::NO_AGENT
                } else {
                    "type a question, then Enter"
                };
                return message(frame, area, msg);
            }
            m.ask
                .sources
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    Line::from(vec![
                        Span::styled(format!("[{}] ", i + 1), Style::default().fg(Color::Yellow)),
                        Span::styled(
                            fit(
                                &format!("{}:{}-{}", h.path, h.start_line, h.end_line),
                                w.saturating_sub(5),
                            ),
                            Style::default().fg(ACCENT),
                        ),
                    ])
                })
                .collect()
        }
    };
    let h = area.height as usize;
    let top = scroll_top(m.selected, rows.len(), h);
    let lines: Vec<Line<'static>> = rows
        .into_iter()
        .enumerate()
        .skip(top)
        .take(h)
        .map(|(i, l)| {
            if i == m.selected {
                l.patch_style(Style::default().add_modifier(Modifier::REVERSED))
            } else {
                l
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

/// First visible row so `selected` stays on screen, centred when it can.
pub fn scroll_top(selected: usize, total: usize, height: usize) -> usize {
    if total <= height || height == 0 {
        return 0;
    }
    selected.saturating_sub(height / 2).min(total - height)
}

fn render_preview(m: &SearchModal, frame: &mut Frame, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    if m.mode == SearchMode::Ask {
        return render_ask_preview(m, frame, area);
    }
    let Some(target) = m.selection() else { return };
    let Some((pv, line)) = m.current_preview() else {
        return message(frame, area, "loading preview...");
    };
    let header = Line::from(Span::styled(
        fit(&rel(m, &target.path), area.width as usize),
        Style::default().fg(ACCENT).bold(),
    ));
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(area);
    frame.render_widget(Paragraph::new(header), rows[0]);
    if let Some(n) = &pv.note {
        return message(frame, rows[1], n);
    }
    let body_h = rows[1].height as usize;
    // Put a hit a third of the way down; a file shows its head.
    let hit_idx = line.map(|l| (l as usize).saturating_sub(1).saturating_sub(pv.start));
    let base = hit_idx.map(|i| i.saturating_sub(body_h / 3)).unwrap_or(0);
    let first = (base + m.preview_scroll as usize).min(pv.lines.len().saturating_sub(1));
    let gutter = (pv.start + pv.lines.len()).to_string().len();
    let lines: Vec<Line<'static>> = pv
        .lines
        .iter()
        .enumerate()
        .skip(first)
        .take(body_h)
        .map(|(i, runs)| {
            let is_hit = hit_idx == Some(i);
            let mut spans = vec![Span::styled(
                format!("{:>gutter$} ", pv.start + i + 1),
                Style::default().fg(Color::DarkGray),
            )];
            spans.extend(runs.iter().map(|(t, st)| Span::styled(t.clone(), *st)));
            let l = Line::from(spans);
            if is_hit {
                l.style(Style::default().bg(HIT_BG))
            } else {
                l
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), rows[1]);
}

fn render_ask_preview(m: &SearchModal, frame: &mut Frame, area: Rect) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let super::ask::AskStatus::Failed(e) = &m.ask.status {
        lines.push(Line::from(Span::styled(
            format!("error: {e}"),
            Style::default().fg(Color::Red),
        )));
    }
    if m.ask.answer.is_empty() {
        if m.ask.spinning() {
            lines.push(Line::from(Span::styled(
                "...",
                Style::default().fg(Color::DarkGray),
            )));
        }
    } else {
        for l in m.ask.answer.lines() {
            lines.push(Line::from(l.to_string()));
        }
    }
    if let Some(h) = m.ask.sources.get(m.selected) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!(
                "── [{}] {}:{}-{}",
                m.selected + 1,
                h.path,
                h.start_line,
                h.end_line
            ),
            Style::default().fg(ACCENT).bold(),
        )));
        for l in h.snippet.lines() {
            lines.push(Line::from(Span::styled(
                l.to_string(),
                Style::default().fg(Color::Gray),
            )));
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((m.preview_scroll, 0)),
        area,
    );
}

/// Keep the end of `s` (the interesting part of a path) within `w` cells.
fn tail_fit(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    if w < 3 {
        return s.chars().skip(n - w).collect();
    }
    let keep: String = s.chars().skip(n - (w - 3)).collect();
    format!("...{keep}")
}

/// Truncate `s` to `w` cells with `...`.
fn fit(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    if w < 3 {
        return s.chars().take(w).collect();
    }
    let mut out: String = s.chars().take(w - 3).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_panels_stack_the_preview_below() {
        let body = Rect::new(0, 0, 80, 30);
        let (r, p) = body_split(body, 80);
        assert_eq!(r.width, 80);
        assert_eq!(p.width, 80);
        assert!(p.y > r.y);
        assert_eq!(p.height, 12);
        let body = Rect::new(0, 0, 200, 30);
        let (r, p) = body_split(body, 200);
        assert_eq!(r.width, 90);
        assert_eq!(p.width, 110);
        assert_eq!(r.y, p.y);
    }

    #[test]
    fn the_selection_stays_on_screen() {
        assert_eq!(scroll_top(0, 5, 10), 0);
        assert_eq!(scroll_top(50, 100, 10), 45);
        assert_eq!(scroll_top(99, 100, 10), 90);
    }

    #[test]
    fn footer_hints_drop_the_scroll_entry_before_vanishing() {
        let text =
            |sp: Vec<Span<'static>>| sp.iter().map(|s| s.content.to_string()).collect::<String>();
        let keys = "Tab mode | Up/Down select | S-Up/Down scroll | Enter open | Esc close ";
        let left = " 2 / 2 paths | nucleo | walk 2 ms | rank 0.0 ms".to_string();
        let wide = text(footer_spans(left.clone(), keys, 130));
        assert!(wide.ends_with(keys) && wide.chars().count() == 130);
        // 108 is the modal's inner width in a 120-column terminal.
        let mid = text(footer_spans(left.clone(), keys, 108));
        assert!(
            mid.ends_with("Tab mode | Up/Down select | Enter open | Esc close "),
            "{mid:?}"
        );
        assert_eq!(mid.chars().count(), 108);
        assert_eq!(text(footer_spans(left.clone(), keys, 60)), left);
    }

    #[test]
    fn long_roots_keep_their_tail() {
        assert_eq!(tail_fit("/a/b/c/kludge", 9), "...kludge");
        assert_eq!(tail_fit("/a/b/c/kludge", 2), "ge");
        assert_eq!(fit("abcdef", 5), "ab...");
        assert_eq!(fit("abcdef", 2), "ab");
        assert_eq!(tail_fit("/x", 7), "/x");
    }
}
