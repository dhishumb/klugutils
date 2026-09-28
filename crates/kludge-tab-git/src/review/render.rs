//! Unified renderer for the review view. Draws only the rows the
//! window shows, straight from the section model: no `Vec<Line>` for
//! the whole review is ever built. Everything drawn is ASCII (plus the
//! box-drawing borders).

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::model::{DocRow, Load, RowKind, Run, Section, Tag, is_paired, word_changes};
use super::{Focus, Phase, ReviewUi};

const DEL_BG: Color = Color::Rgb(60, 22, 22);
const DEL_EMPH: Color = Color::Rgb(140, 45, 45);
const ADD_BG: Color = Color::Rgb(20, 52, 26);
const ADD_EMPH: Color = Color::Rgb(35, 115, 50);
const LIST_W: u16 = 32;

/// Draw the review view over the whole tab body.
pub fn render(ui: &mut ReviewUi, frame: &mut Frame, area: Rect) {
    kludge_tab_api::overlay::clear(frame, area);
    let v = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .split(area);
    frame.render_widget(Paragraph::new(title_line(ui)), v[0]);
    let h = Layout::horizontal([
        Constraint::Length(LIST_W.min(area.width / 2)),
        Constraint::Fill(1),
    ])
    .split(v[1]);
    render_list(ui, frame, h[0]);
    render_diff(ui, frame, h[1]);
    frame.render_widget(Paragraph::new(status_line(ui)), v[2]);
}

fn title_line(ui: &ReviewUi) -> Line<'static> {
    let n = ui.doc.sections.len();
    let (mut a, mut d) = (0u32, 0u32);
    for s in &ui.doc.sections {
        a += s.entry.added.unwrap_or(0);
        d += s.entry.deleted.unwrap_or(0);
    }
    let viewed = ui
        .doc
        .sections
        .iter()
        .filter(|s| ui.viewed.contains(&s.entry.path))
        .count();
    Line::from(vec![
        Span::styled(
            format!(" review: {} ", ui.target.label()),
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightMagenta)
                .bold(),
        ),
        Span::styled(
            format!("  {n} file{}  ", if n == 1 { "" } else { "s" }),
            Style::default().fg(Color::Gray),
        ),
        Span::styled(format!("+{a}"), Style::default().fg(Color::LightGreen)),
        Span::raw(" "),
        Span::styled(format!("-{d}"), Style::default().fg(Color::LightRed)),
        Span::styled(
            format!("  viewed {viewed}/{n}"),
            Style::default().fg(Color::DarkGray),
        ),
    ])
}

fn status_line(ui: &ReviewUi) -> Line<'static> {
    let dim = Style::default().fg(Color::DarkGray);
    if let Some(q) = &ui.search {
        return Line::from(vec![
            Span::styled(format!(" /{q}"), Style::default().fg(Color::White).bold()),
            Span::styled("_", Style::default().fg(Color::LightCyan)),
        ]);
    }
    if let Some(m) = &ui.message {
        return Line::from(Span::styled(
            format!(" {m}"),
            Style::default().fg(Color::LightYellow),
        ));
    }
    if ui.visual_range().is_some() {
        return Line::from(Span::styled(
            " -- VISUAL --  s / u stage / unstage the lines  V / Esc cancel",
            dim,
        ));
    }
    let text = match ui.pending() {
        Some('z') => " z: c collapse  o expand  a toggle  M all collapsed  R all expanded",
        Some(']') => " ]: f next file",
        Some('[') => " [: f previous file",
        _ if ui.focus == Focus::List => " j/k file  Enter/l open  v viewed  c collapse  q close",
        _ => {
            " j/k  J/K hunk  ]f/[f file  zc/zo fold  x more context  v viewed  o open  s/u stage  / search  h list  q close"
        }
    };
    Line::from(Span::styled(text, dim))
}

fn pane(title: String, focused: bool) -> Block<'static> {
    let c = if focused {
        Color::LightMagenta
    } else {
        Color::DarkGray
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(c))
        .title(Span::styled(title, Style::default().fg(c).bold()))
}

/// Keep the tail of `s`, prefixed with `...`, within `w` chars.
pub fn tail_shorten(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    if w <= 3 {
        return ".".repeat(w);
    }
    let tail: String = s.chars().skip(n - (w - 3)).collect();
    format!("...{tail}")
}

fn counts(s: &Section) -> String {
    if s.entry.binary || s.shape.as_ref().is_some_and(|sh| sh.binary) {
        return "bin".into();
    }
    match (s.entry.added, s.entry.deleted) {
        (Some(a), Some(d)) => format!("+{a} -{d}"),
        _ => "new".into(),
    }
}

fn render_list(ui: &mut ReviewUi, frame: &mut Frame, area: Rect) {
    let focused = ui.focus == Focus::List;
    let block = pane(format!(" Files {} ", ui.doc.sections.len()), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let h = inner.height as usize;
    ui.list_view = inner.height;
    if h == 0 {
        return;
    }
    if ui.list_cursor < ui.list_scroll {
        ui.list_scroll = ui.list_cursor;
    } else if ui.list_cursor >= ui.list_scroll + h {
        ui.list_scroll = ui.list_cursor + 1 - h;
    }
    let w = inner.width as usize;
    let cur = ui.current_section();
    let mut lines = Vec::with_capacity(h);
    for (i, s) in ui
        .doc
        .sections
        .iter()
        .enumerate()
        .skip(ui.list_scroll)
        .take(h)
    {
        let viewed = ui.viewed.contains(&s.entry.path);
        let c = counts(s);
        let fixed = 6 + c.len() + 1;
        let path = tail_shorten(&s.entry.path, w.saturating_sub(fixed));
        let pad = w.saturating_sub(fixed + path.chars().count());
        let mut row = Style::default();
        if i == ui.list_cursor && focused {
            row = row.bg(Color::LightMagenta).fg(Color::Black);
        } else if i == cur {
            row = row.bg(Color::Rgb(40, 40, 60));
        }
        let status_color = match s.entry.status {
            'A' | '?' => Color::LightGreen,
            'D' => Color::LightRed,
            'R' | 'C' => Color::LightCyan,
            _ => Color::LightYellow,
        };
        let fg = |c: Color| {
            if i == ui.list_cursor && focused {
                row
            } else {
                row.fg(c)
            }
        };
        lines.push(Line::from(vec![
            Span::styled(
                if viewed { "[x] " } else { "[ ] " },
                fg(if viewed {
                    Color::LightGreen
                } else {
                    Color::DarkGray
                }),
            ),
            Span::styled(format!("{} ", s.entry.status), fg(status_color)),
            Span::styled(path, fg(if viewed { Color::DarkGray } else { Color::Gray })),
            Span::styled(" ".repeat(pad + 1), row),
            Span::styled(c, fg(Color::DarkGray)),
        ]));
    }
    if ui.doc.sections.is_empty() && ui.phase == Phase::Ready {
        lines.push(Line::from(Span::styled(
            "(no changes)",
            Style::default().fg(Color::DarkGray),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_diff(ui: &mut ReviewUi, frame: &mut Frame, area: Rect) {
    let focused = ui.focus == Focus::Diff;
    let block = pane(format!(" {} ", ui.target.label()), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let dim = Style::default().fg(Color::DarkGray);
    match &ui.phase {
        Phase::Loading => {
            let msg = if matches!(ui.target, super::ReviewTarget::Range { pr: Some(_), .. }) {
                "resolving the PR's commits and listing changed files..."
            } else {
                "listing changed files..."
            };
            frame.render_widget(Paragraph::new(Span::styled(msg, dim)), inner);
            return;
        }
        Phase::Failed(e) => {
            let p = Paragraph::new(Span::styled(
                format!("error: {e}"),
                Style::default().fg(Color::LightRed),
            ));
            frame.render_widget(p, inner);
            return;
        }
        Phase::Ready if ui.doc.sections.is_empty() => {
            frame.render_widget(
                Paragraph::new(Span::styled("nothing to review - no changes", dim)),
                inner,
            );
            return;
        }
        Phase::Ready => {}
    }
    ui.viewport = inner.height;
    ui.ensure_visible();
    let top = ui.scroll_g();
    let cursor = ui.cursor_g();
    let visual = ui.visual_range();
    let width = inner.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(inner.height as usize);
    let sticky = ui.sticky_section();
    for (i, r) in ui.doc.rows(top, inner.height as usize).enumerate() {
        // The top row is the current file's header, whatever scrolled there.
        let r = match sticky {
            Some(sec) if i == 0 && r.kind != RowKind::Header => DocRow {
                sec,
                local: 0,
                kind: RowKind::Header,
            },
            _ => r,
        };
        let g = ui.doc.start_of(r.sec) + r.local;
        let is_cursor = focused && g == cursor && !(i == 0 && g != top);
        let in_visual = visual.is_some_and(|(a, b)| g >= a && g <= b);
        lines.push(row_line(ui, r, width, is_cursor, in_visual));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn digits(n: u32) -> usize {
    (n.max(1) as f64).log10() as usize + 1
}

fn row_line(
    ui: &ReviewUi,
    r: DocRow,
    width: usize,
    is_cursor: bool,
    in_visual: bool,
) -> Line<'static> {
    let s = &ui.doc.sections[r.sec];
    let gutter = if is_cursor {
        Span::styled(">", Style::default().fg(Color::LightMagenta).bold())
    } else if in_visual {
        Span::styled("|", Style::default().fg(Color::LightCyan).bold())
    } else {
        Span::raw(" ")
    };
    let nw = s
        .shape
        .as_ref()
        .map_or(3, |sh| digits(sh.old_lines.max(sh.new_lines)).max(3));
    let blank_nums = " ".repeat(nw * 2 + 3);
    let dim = Style::default().fg(Color::DarkGray);
    let budget = width.saturating_sub(1);
    match r.kind {
        RowKind::Header => {
            let mark = if s.collapsed { "[+]" } else { "[-]" };
            let name = match &s.entry.old_path {
                Some(o) => format!("{o} -> {}", s.entry.path),
                None => s.entry.path.clone(),
            };
            let viewed = if ui.viewed.contains(&s.entry.path) {
                "  viewed"
            } else {
                ""
            };
            let text = format!("{mark} {name}  {}{viewed}", counts(s));
            let mut st = Style::default()
                .fg(Color::LightMagenta)
                .bold()
                .bg(Color::Rgb(30, 30, 42));
            if is_cursor {
                st = st.add_modifier(Modifier::REVERSED);
            }
            let text = clip(&text, budget);
            let pad = budget.saturating_sub(text.chars().count());
            Line::from(vec![
                gutter,
                Span::styled(text, st),
                Span::styled(" ".repeat(pad), st),
            ])
        }
        RowKind::Note => {
            let text = match (&s.shape, &s.load) {
                (_, Load::Failed(m)) => m.clone(),
                (Some(sh), _) if sh.binary => "binary file - not shown".into(),
                (Some(_), _) => "no content changes (mode or rename only)".into(),
                (None, Load::Requested(_)) if s.slow_shown => "... diffing".into(),
                (None, _) => String::new(),
            };
            Line::from(vec![
                gutter,
                Span::styled(clip(&format!("    {text}"), budget), dim),
            ])
        }
        RowKind::Fold { hidden, .. } => {
            let text = format!(
                "{blank_nums}... {hidden} unchanged line{}",
                if hidden == 1 { "" } else { "s" }
            );
            let st = if is_cursor {
                dim.add_modifier(Modifier::REVERSED)
            } else {
                dim
            };
            Line::from(vec![gutter, Span::styled(clip(&text, budget), st)])
        }
        RowKind::Line {
            tag,
            run,
            k,
            old,
            new,
        } => {
            let num = |n: Option<u32>| n.map_or(" ".repeat(nw), |n| format!("{:>nw$}", n + 1));
            let (marker, mcolor, bg, emph) = match tag {
                Tag::Ctx => (" ", Color::DarkGray, None, None),
                Tag::Del => ("-", Color::LightRed, Some(DEL_BG), Some(DEL_EMPH)),
                Tag::Add => ("+", Color::LightGreen, Some(ADD_BG), Some(ADD_EMPH)),
            };
            let mut nst = dim;
            if is_cursor {
                nst = Style::default().fg(Color::Black).bg(Color::LightMagenta);
            }
            let mut spans = vec![
                gutter,
                Span::styled(format!("{} {} ", num(old), num(new)), nst),
                Span::styled(format!("{marker} "), Style::default().fg(mcolor).bold()),
            ];
            let used = nw * 2 + 2 + 2;
            let room = budget.saturating_sub(used);
            if let Some(d) = &s.diff {
                let (text, hl) = match tag {
                    Tag::Add => (
                        d.new.line(new.unwrap_or(0)),
                        d.new_hl.as_ref().map(|h| h.line(new.unwrap_or(0))),
                    ),
                    _ => (
                        d.old.line(old.unwrap_or(0)),
                        d.old_hl.as_ref().map(|h| h.line(old.unwrap_or(0))),
                    ),
                };
                let em = pair_emphasis(d, run, tag, k);
                spans.extend(styled_text(text, hl.unwrap_or(&[]), &em, bg, emph, room));
            }
            let shown: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            if let Some(bg) = bg
                && shown < width
            {
                spans.push(Span::styled(
                    " ".repeat(width - shown),
                    Style::default().bg(bg),
                ));
            }
            Line::from(spans)
        }
    }
}

/// Changed byte ranges of this row, when it pairs with a row on the
/// other side of the same change run.
fn pair_emphasis(d: &super::model::FileDiff, run: usize, tag: Tag, k: u32) -> Vec<(usize, usize)> {
    let Some(Run::Change {
        old,
        old_len,
        new,
        new_len,
    }) = d.runs.get(run).copied()
    else {
        return Vec::new();
    };
    if tag == Tag::Ctx || !is_paired(old_len, new_len, k) {
        return Vec::new();
    }
    let (o, n) = word_changes(d.old.line(old + k), d.new.line(new + k));
    if tag == Tag::Del { o } else { n }
}

fn clip(s: &str, w: usize) -> String {
    s.chars().take(w).collect()
}

fn sanitize(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
}

/// Split `text` at syntax-span and emphasis boundaries and style each
/// piece: syntax foreground, the diff background (bright where the
/// word diff marked a change), clipped to `room` columns.
pub fn styled_text(
    text: &str,
    syn: &[(u32, u32, Style)],
    emph: &[(usize, usize)],
    bg: Option<Color>,
    emph_bg: Option<Color>,
    room: usize,
) -> Vec<Span<'static>> {
    let len = text.len();
    let mut cuts: Vec<usize> = vec![0, len];
    for &(a, b, _) in syn {
        cuts.push((a as usize).min(len));
        cuts.push((b as usize).min(len));
    }
    for &(a, b) in emph {
        cuts.push(a.min(len));
        cuts.push(b.min(len));
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts.retain(|&c| text.is_char_boundary(c));
    let mut out = Vec::new();
    let mut left = room;
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b || left == 0 {
            continue;
        }
        let mut st = syn
            .iter()
            .find(|(s, e, _)| (*s as usize) <= a && a < *e as usize)
            .map_or(Style::default(), |x| x.2);
        let emphasized = emph.iter().any(|&(s, e)| s <= a && a < e);
        if let Some(c) = if emphasized { emph_bg } else { bg } {
            st = st.bg(c);
        }
        let mut piece = String::new();
        sanitize(&text[a..b], &mut piece);
        let piece: String = piece.chars().take(left).collect();
        left -= piece.chars().count();
        out.push(Span::styled(piece, st));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_shorten_keeps_the_end() {
        assert_eq!(tail_shorten("src/review/model.rs", 12), ".../model.rs");
        assert_eq!(tail_shorten("a.rs", 12), "a.rs");
    }

    #[test]
    fn styled_text_splits_on_emphasis_and_expands_tabs() {
        let spans = styled_text(
            "\tlet x = 1;",
            &[],
            &[(9, 10)],
            Some(DEL_BG),
            Some(DEL_EMPH),
            80,
        );
        let text: String = spans.iter().map(|s| s.content.to_string()).collect();
        assert_eq!(text, "    let x = 1;");
        let emph: Vec<_> = spans
            .iter()
            .filter(|s| s.style.bg == Some(DEL_EMPH))
            .collect();
        assert_eq!(emph.len(), 1);
        assert_eq!(emph[0].content, "1");
    }
}
