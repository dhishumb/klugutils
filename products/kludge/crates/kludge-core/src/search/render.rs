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

use kludge_kg::SectionKind;

use super::SearchModal;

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
        (SearchMode::Vector, "Vector"),
        (SearchMode::Rag, "RAG"),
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
    // RAG's rows have the keys: the query is dimmed, not being typed.
    let q_style = if m.mode == SearchMode::Rag && m.rag_rows {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default().bold()
    };
    let mut spans = vec![
        Span::styled(prompt, Style::default().fg(ACCENT).bold()),
        Span::styled(m.query.clone(), q_style),
    ];
    // Text mode's replace line rides after the query: `=> replacement`.
    if let Some(r) = &m.replace {
        spans.push(Span::styled(
            "  => ",
            Style::default().fg(Color::LightYellow).bold(),
        ));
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
        SearchMode::Rag => {
            // The pack's own line: `summary | ~T of B tokens, L left out`.
            let count = match m.rag_packed() {
                Some(p) => super::rag::footer(p, m.rag_budget),
                None => format!("0 sections | budget {}", m.rag_budget),
            };
            let degraded = match &m.rag.shown {
                Some(super::rag::RagOutcome::Found(n)) => n.vectors_unavailable.as_deref(),
                _ => None,
            };
            let timing = if m.rag.rx.is_some() && m.deps.embed.is_loading() {
                format!("{} {}", spin(), kludge_agents::embeddings::LOADING_STATUS)
            } else if m.rag.rx.is_some() {
                format!("{} embedding", spin())
            } else if let Some(e) = degraded {
                // The embed failed: these are full-text matches only.
                kludge_kg::vectors_unavailable_line(e)
            } else {
                m.rag.elapsed.map(ms).unwrap_or_default()
            };
            (count, timing)
        }
        SearchMode::Vector => {
            let rows = m.vector_rows();
            let notes = rows
                .iter()
                .filter(|r| matches!(r.kind, super::vector::VecKind::Note { .. }))
                .count();
            let count = format!(
                "{} rows ({} code, {notes} notes)",
                rows.len(),
                rows.len() - notes
            );
            let timing = if m.vector.rx.is_some() && m.deps.embed.is_loading() {
                format!("{} {}", spin(), kludge_agents::embeddings::LOADING_STATUS)
            } else if m.vector.rx.is_some() {
                format!("{} embedding", spin())
            } else {
                m.vector.elapsed.map(ms).unwrap_or_default()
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
    // A one-key note, then indexing (`i`) and its outcome, outrank the
    // mode's own timing.
    let timing = match (&m.hint, &m.indexing, &m.notice) {
        (Some(h), _, _) => h.clone(),
        (None, Some(job), _) => format!("{} {}", spin(), job.status()),
        (None, None, Some(n)) => n.clone(),
        (None, None, None) => timing,
    };
    let left = if m.mode == SearchMode::Rag {
        if timing.is_empty() {
            format!(" {count}")
        } else {
            format!(" {count} | {timing}")
        }
    } else {
        format!(" {count} | {} | {timing}", m.backend())
    };
    let keys: String = if let Some(r) = &m.replace {
        if r.reviewing {
            "t exclude | Up/Down select | Enter apply | Esc edit ".into()
        } else {
            "type replacement ($1 groups) | Enter review | Esc cancel ".into()
        }
    } else if m.mode == SearchMode::Rag {
        super::rag::footer_keys(m.rag_rows)
    } else {
        mode_footer_keys(m.mode, m.can_send_to_chat())
    };
    // Most useful first, cut from the right; the first three (`F1 help`
    // is always third) stay, the stats cut for them when tight.
    let width = width as usize;
    let (left, keys) = fit_hints_right(&left, &keys, width);
    Line::from(footer_pair(left, keys, width))
}

/// A mode's footer key hints, from its `HereKey` table (`files::
/// FILES_HERE`, `grep::TEXT_HERE`, `vector::VECTOR_HERE`, `rag::
/// RAG_HERE` - its query form; the rows' is `rag::footer_keys(true)` -
/// and `ask::ASK_HERE`; `can_send`: a finished answer, so Ask's `F2 to
/// chat` shows). `F1 help` is the third hint of every one.
pub fn mode_footer_keys(mode: SearchMode, can_send: bool) -> String {
    match mode {
        SearchMode::Files => super::files::footer_keys(),
        SearchMode::Text => super::grep::footer_keys(),
        SearchMode::Vector => super::vector::footer_keys(),
        SearchMode::Rag => super::rag::footer_keys(false),
        SearchMode::Ask => super::ask::footer_keys(can_send),
    }
}

/// Hints [`fit_hints_right`] never drops for the stats: a mode's first
/// two and `F1 help`.
const KEPT_HINTS: usize = 3;

/// Fit `left` (count / backend / time) and the hints `keys` on one line
/// of `width`: hints are dropped from the right while more than
/// [`KEPT_HINTS`] are left; if those still don't fit, `left` is cut for
/// them. Returns the left text and the hints (with their trailing space,
/// or empty when no hint fits).
pub fn fit_hints_right(left: &str, keys: &str, width: usize) -> (String, String) {
    let parts: Vec<&str> = keys
        .trim_end()
        .split(" | ")
        .filter(|p| !p.is_empty())
        .collect();
    let used = left.chars().count();
    let mut n = parts.len();
    while n > 0 {
        let k = format!("{} ", parts[..n].join(" | "));
        if used + k.chars().count() < width {
            return (left.to_string(), k);
        }
        if n <= KEPT_HINTS {
            break;
        }
        n -= 1;
    }
    let k = format!("{} ", parts[..n].join(" | "));
    let room = width.saturating_sub(k.chars().count() + 1);
    if n == 0 || room < 4 {
        // Too narrow for any hint: the stats alone.
        return (fit(left, width), String::new());
    }
    (fit(left, room), k)
}

/// The stats left and `keys` right-aligned in `width`.
fn footer_pair(left: String, keys: String, width: usize) -> Vec<Span<'static>> {
    let used = left.chars().count() + keys.chars().count();
    let mut spans = vec![Span::styled(left, Style::default().fg(Color::Gray))];
    if !keys.is_empty() {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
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
                Span::styled(
                    mark,
                    base.fg(if out {
                        Color::DarkGray
                    } else {
                        Color::LightGreen
                    }),
                ),
                Span::styled(loc, base.fg(ACCENT)),
                Span::styled("  ", base),
                Span::styled(fit(&old, half), base.fg(dim)),
                Span::styled(" -> ", base.fg(Color::DarkGray)),
                Span::styled(
                    fit(&new, half),
                    base.fg(if out {
                        Color::DarkGray
                    } else {
                        Color::LightYellow
                    }),
                ),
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

/// The line Files and Text draw at the top of the results while the
/// query is empty (nothing typed, not even a filter token); `None`
/// otherwise and in the other modes.
pub fn empty_query_hint(m: &SearchModal) -> Option<&'static [&'static str]> {
    let typed = !m.query.trim().is_empty();
    match m.mode {
        SearchMode::Files | SearchMode::Text if !typed && m.replace.is_none() => {
            Some(super::EMPTY_QUERY_HINT)
        }
        _ => None,
    }
}

/// The empty-query block's lines as drawn in a pane `width` wide: each
/// one space in and cut to the width; at most `height` of them.
pub fn empty_query_lines(hint: &[&str], width: u16, height: u16) -> Vec<String> {
    let room = (width as usize).saturating_sub(1);
    hint.iter()
        .take(height as usize)
        .map(|l| format!(" {}", fit(l, room)))
        .collect()
}

fn render_results(m: &SearchModal, frame: &mut Frame, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    // Over an empty query: a short dim block of what to type, the filter
    // tokens and which keys pick the folder / filter; the list (the
    // walk, in Files) below it.
    let hint = empty_query_hint(m);
    let area = match hint {
        Some(h) => {
            let lines: Vec<Line<'static>> = empty_query_lines(h, area.width, area.height)
                .into_iter()
                .map(|l| {
                    Line::from(Span::styled(
                        l,
                        Style::default().fg(Color::DarkGray).italic(),
                    ))
                })
                .collect();
            let n = lines.len() as u16;
            frame.render_widget(Paragraph::new(lines), Rect { height: n, ..area });
            Rect {
                y: area.y + n,
                height: area.height - n,
                ..area
            }
        }
        None => area,
    };
    if area.height == 0 {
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
                } else if hint.is_some() {
                    // The empty-query line above says what to type.
                    return;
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
        SearchMode::Rag => {
            if let Some(msg) = m.rag_message() {
                return message(frame, area, &msg);
            }
            return match m.rag_packed() {
                Some(p) => render_rag_rows(m, p, frame, area),
                None => message(frame, area, "embedding..."),
            };
        }
        SearchMode::Vector => {
            if let Some(msg) = m.vector_message() {
                return message(frame, area, &msg);
            }
            m.vector_rows().iter().map(|r| vector_row(r, w)).collect()
        }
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
                .map(|(i, s)| {
                    let n = format!("[{}] ", i + 1);
                    let t = format!("[{}] ", super::rag::tag(s.kind));
                    let room = w.saturating_sub(n.chars().count() + t.chars().count());
                    Line::from(vec![
                        Span::styled(n, Style::default().fg(Color::Yellow)),
                        Span::styled(t, Style::default().fg(tag_color(s.kind))),
                        Span::styled(
                            fit(&super::rag::row_title(s), room),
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

/// A Vector row: the score, `code` / `note`, then the location and
/// symbol or the note's title.
fn vector_row(r: &super::vector::VecRow, w: usize) -> Line<'static> {
    let text = super::vector::row_text(r);
    let (score, rest) = text.split_once("  ").unwrap_or(("", text.as_str()));
    let (tag, what) = rest.split_once("  ").unwrap_or((rest, ""));
    let tag_fg = match r.kind {
        super::vector::VecKind::Code { .. } => Color::LightBlue,
        super::vector::VecKind::Note { .. } => Color::Yellow,
    };
    let room = w.saturating_sub(score.chars().count() + tag.chars().count() + 4);
    Line::from(vec![
        Span::styled(score.to_string(), Style::default().fg(Color::Gray)),
        Span::raw("  "),
        Span::styled(tag.to_string(), Style::default().fg(tag_fg).bold()),
        Span::raw("  "),
        Span::styled(fit(what, room), Style::default().fg(ACCENT)),
    ])
}

/// A section tag's colour: notes warm, code cool.
fn tag_color(kind: SectionKind) -> Color {
    match kind {
        SectionKind::Decision => Color::LightYellow,
        SectionKind::Note => Color::Yellow,
        SectionKind::Signature => Color::LightMagenta,
        SectionKind::HubLayout => Color::LightGreen,
        SectionKind::Chunk => Color::LightBlue,
    }
}

/// RAG's rows: each packed section's `[tag] title` header (the selected
/// one reversed) and its first body lines, two spaces in, never more
/// than the pane holds; scrolled so the selected header stays in view.
fn render_rag_rows(m: &SearchModal, p: &kludge_kg::Packed, frame: &mut Frame, area: Rect) {
    let w = area.width as usize;
    let h = area.height as usize;
    let body = super::rag::BODY_LINES.min(h.saturating_sub(1));
    let rows = super::rag::rows(p, body);
    let at = rows
        .iter()
        .position(|r| r.header && r.section == m.selected)
        .unwrap_or(0);
    let top = scroll_top(at, rows.len(), h);
    let lines: Vec<Line<'static>> = rows
        .iter()
        .skip(top)
        .take(h)
        .map(|r| {
            let sel = r.section == m.selected;
            if !r.header {
                let fg = if sel { Color::Gray } else { Color::DarkGray };
                return Line::from(Span::styled(fit(&r.text, w), Style::default().fg(fg)));
            }
            let kind = p.sections[r.section].kind;
            let (tag, title) = r.text.split_once(' ').unwrap_or((r.text.as_str(), ""));
            let line = Line::from(vec![
                Span::styled(tag.to_string(), Style::default().fg(tag_color(kind)).bold()),
                Span::raw(" "),
                Span::styled(
                    fit(title, w.saturating_sub(tag.chars().count() + 1)),
                    Style::default().fg(ACCENT),
                ),
            ]);
            if sel {
                line.patch_style(Style::default().add_modifier(Modifier::REVERSED))
            } else {
                line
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
    let Some(target) = m.selection() else {
        // A RAG note (or a hub with no file): the section itself.
        if let Some(s) = m.selected_section() {
            render_section_text(s, m.preview_scroll, frame, area);
        }
        // A Vector note: its title and body.
        if let Some(super::vector::VecRow {
            kind: super::vector::VecKind::Note { title, body, .. },
            ..
        }) = m.selected_vector_row()
        {
            render_note_text(title, body, m.preview_scroll, frame, area);
        }
        return;
    };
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

/// A packed section as text: its title, then its body, wrapped.
fn render_section_text(s: &kludge_kg::Section, scroll: u16, frame: &mut Frame, area: Rect) {
    let mut lines = vec![Line::from(Span::styled(
        super::rag::title(s),
        Style::default().fg(tag_color(s.kind)).bold(),
    ))];
    lines.extend(s.body.lines().map(|l| {
        Line::from(Span::styled(
            l.to_string(),
            Style::default().fg(Color::Gray),
        ))
    }));
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        area,
    );
}

/// A note as text: its title, then its markdown body, wrapped.
fn render_note_text(title: &str, body: &str, scroll: u16, frame: &mut Frame, area: Rect) {
    let mut lines = vec![Line::from(Span::styled(
        title.to_string(),
        Style::default().fg(Color::Yellow).bold(),
    ))];
    lines.extend(body.lines().map(|l| {
        Line::from(Span::styled(
            l.to_string(),
            Style::default().fg(Color::Gray),
        ))
    }));
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        area,
    );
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
    if let Some(s) = m.ask.sources.get(m.selected) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("── [{}] {}", m.selected + 1, super::rag::title(s)),
            Style::default().fg(ACCENT).bold(),
        )));
        for l in s.body.lines() {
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

    /// Files, Text and Ask hint their keys like RAG and Vector do: each
    /// from its mode's `HereKey` table, the `?` section built from the
    /// same table.
    #[test]
    fn files_text_and_ask_footers_come_from_their_tables() {
        assert_eq!(
            mode_footer_keys(SearchMode::Files, false),
            "F6 folder | F7 filter | F1 help | Tab mode | Enter open | Esc close "
        );
        assert_eq!(
            mode_footer_keys(SearchMode::Text, false),
            "F6 folder | F7 filter | F1 help | F2 replace | Tab mode | Enter open | Esc close "
        );
        assert_eq!(
            mode_footer_keys(SearchMode::Ask, true),
            "Enter ask | F2 to chat | F1 help | F6 folder | Tab mode | Esc close "
        );
        // F2 only says "to chat" once there is an answer to send.
        assert_eq!(
            mode_footer_keys(SearchMode::Ask, false),
            "Enter ask | F6 folder | F1 help | Tab mode | Esc close "
        );
        assert_eq!(
            mode_footer_keys(SearchMode::Vector, false),
            "Tab mode | Up / Down select | F1 help | S-Up / S-Down scroll | Enter open | Esc close "
        );
        assert_eq!(
            mode_footer_keys(SearchMode::Rag, false),
            "Down / Up rows | F2 to chat | F1 help | Tab mode | Enter open | Esc back / close "
        );
        // `F1 help` is the third hint of every footer (RAG's rows too),
        // so the right-trim never drops it.
        let mut footers: Vec<String> = [
            SearchMode::Files,
            SearchMode::Text,
            SearchMode::Vector,
            SearchMode::Rag,
            SearchMode::Ask,
        ]
        .into_iter()
        .flat_map(|m| [mode_footer_keys(m, true), mode_footer_keys(m, false)])
        .collect();
        footers.push(super::super::rag::footer_keys(true));
        for f in &footers {
            assert_eq!(f.split(" | ").nth(2), Some("F1 help"), "{f}");
        }
        for mode in [
            SearchMode::Files,
            SearchMode::Text,
            SearchMode::Vector,
            SearchMode::Rag,
            SearchMode::Ask,
        ] {
            let table = super::super::help_table(mode).keys;
            let keys: Vec<&str> = table.iter().map(|(k, _, _)| *k).collect();
            let mut dedup = keys.clone();
            dedup.sort();
            dedup.dedup();
            assert_eq!(dedup.len(), keys.len(), "{mode:?}: a key twice");
            assert!(keys.contains(&"F1"), "{mode:?}: F1 help missing");
            assert!(keys.contains(&"Tab") && keys.contains(&"Esc"), "{mode:?}");
            for k in &keys {
                for word in k.split([' ', '/']) {
                    let single = word.chars().count() == 1;
                    assert!(
                        !single || !word.chars().all(|c| c.is_ascii_uppercase()),
                        "{mode:?}: capital binding {word}"
                    );
                    assert!(word.is_ascii(), "{mode:?}: {word}");
                }
            }
            let section = super::super::help_table(mode).section();
            assert_eq!(section.title, super::super::help_title(mode));
            assert_eq!(section.bindings.len(), table.len());
            // Every footer hint is a row of the table.
            for hint in mode_footer_keys(mode, true)
                .trim_end()
                .split(" | ")
                .filter(|h| !h.is_empty())
            {
                assert!(
                    table.iter().any(|(k, s, _)| format!("{k} {s}") == hint),
                    "{mode:?}: {hint}"
                );
            }
        }
    }

    /// A tight footer drops hints from the right, never the stats, until
    /// two are left; then the stats are cut for those two.
    #[test]
    fn tight_footers_cut_hints_from_the_right() {
        let keys = mode_footer_keys(SearchMode::Files, false);
        let left = " 12 / 3400 paths | nucleo | walk 41 ms | rank 0.3 ms";
        // Room for everything.
        let (l, k) = fit_hints_right(left, &keys, 130);
        assert_eq!((l.as_str(), k.as_str()), (left, keys.as_str()));
        // 106 is the modal's inner width in a 120-column terminal.
        let (l, k) = fit_hints_right(left, &keys, 106);
        assert_eq!(l, left);
        assert_eq!(k, "F6 folder | F7 filter | F1 help | Tab mode ");
        assert!(l.chars().count() + k.chars().count() < 106);
        // Narrower: the first three (F1 help among them) stay, the
        // stats are cut for them.
        for w in [80, 50] {
            let (l, k) = fit_hints_right(left, &keys, w);
            assert_eq!(k, "F6 folder | F7 filter | F1 help ", "{w}");
            assert!(l.ends_with("...") && l.chars().count() + k.chars().count() < w);
        }
        // Too narrow for any hint: the stats alone, cut.
        let (l, k) = fit_hints_right(left, &keys, 20);
        assert_eq!((l.chars().count(), k.as_str()), (20, ""));
        let text =
            |sp: Vec<Span<'static>>| sp.iter().map(|s| s.content.to_string()).collect::<String>();
        let (l, k) = fit_hints_right(left, &keys, 106);
        let line = text(footer_pair(l, k, 106));
        assert_eq!(line.chars().count(), 106);
        assert!(line.ends_with("Tab mode "), "{line:?}");
    }

    /// The empty-query block: three lines, each one space in and cut to
    /// the pane on its own (the short ones whole in the 46-column pane
    /// of a 120-column terminal), never more lines than the pane holds.
    #[test]
    fn the_empty_query_block_is_three_short_lines() {
        let hint = super::super::EMPTY_QUERY_HINT;
        let lines = empty_query_lines(hint, 46, 30);
        assert_eq!(
            lines,
            [
                " type to search  (F1 help)",
                " narrow: in:src/  t:py  g:*.rs  !g:*_test.py",
                " F6 another folder  F7 filter form",
            ]
        );
        let narrow = empty_query_lines(hint, 20, 30);
        assert_eq!(narrow[1], " narrow: in:src/ ...");
        assert!(narrow.iter().all(|l| l.chars().count() <= 20));
        assert_eq!(empty_query_lines(hint, 46, 2).len(), 2);
        assert!(empty_query_lines(hint, 46, 0).is_empty());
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
