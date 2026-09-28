//! Unified and side-by-side renderers for the review view. Both draw
//! only the rows the window shows, straight from the section model's
//! windowed iterator: no `Vec<Line>` for the whole review is ever
//! built. Split layout is a property of the model (a change run lays
//! out as paired rows, [`RowKind::Pair`]); this file only decides how
//! a row looks. Everything drawn is ASCII (plus the box-drawing
//! borders).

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
    let mut line = status_body(ui);
    if ui.search.is_none() {
        let label = Span::styled(
            format!(" {} |", ui.layout_label()),
            Style::default().fg(Color::LightMagenta),
        );
        line.spans.insert(0, label);
    }
    line
}

fn status_body(ui: &ReviewUi) -> Line<'static> {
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
            if ui.doc.split() {
                " j/k  J/K hunk  ]f/[f file  zc/zo fold  x context  v viewed  o open  s/u stage  / search  h/l scroll  t unified  q close"
            } else {
                " j/k  J/K hunk  ]f/[f file  zc/zo fold  x more context  v viewed  o open  s/u stage  / search  t split  h list  q close"
            }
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
    ui.diff_width = area.width;
    ui.sync_layout();
    ui.ensure_visible();
    let split = ui.doc.split();
    let mut split_room = usize::MAX;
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
        let line = match r.kind {
            RowKind::Line { .. } | RowKind::Pair { .. } if split => {
                let room = split_widths(width, num_width(&ui.doc.sections[r.sec])).2;
                split_room = split_room.min(room);
                split_row_line(ui, r, width, is_cursor, in_visual)
            }
            _ => row_line(ui, r, width, is_cursor, in_visual),
        };
        lines.push(line);
    }
    if split && split_room != usize::MAX {
        ui.split_room = split_room as u16;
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
    let nw = num_width(s);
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
        // Pairs only exist in split layout, drawn by `split_row_line`.
        RowKind::Pair { .. } => Line::from(gutter),
    }
}

/// Line-number width of section `s` (at least 3).
fn num_width(s: &Section) -> usize {
    s.shape
        .as_ref()
        .map_or(3, |sh| digits(sh.old_lines.max(sh.new_lines)).max(3))
}

/// Widths of the split layout inside a diff column `width` wide:
/// `(left half, right half, text room per half)`. One column is the
/// cursor gutter, one the `|` divider; each half is `num marker text`.
pub fn split_widths(width: usize, nw: usize) -> (usize, usize, usize) {
    let halves = width.saturating_sub(2);
    let left = halves / 2;
    let right = halves - left;
    (left, right, left.min(right).saturating_sub(nw + 3))
}

/// One side of a split row: which line, how to paint it.
struct HalfRow<'a> {
    text: Option<&'a str>,
    num: Option<u32>,
    syn: &'a [(u32, u32, Style)],
    emph: &'a [(usize, usize)],
    tag: Tag,
}

/// A context or change row in split layout: old side left, new side
/// right, each with its own line numbers, clipped at the shared
/// horizontal scroll with `<` / `>` marking cut text.
fn split_row_line(
    ui: &ReviewUi,
    r: DocRow,
    width: usize,
    is_cursor: bool,
    in_visual: bool,
) -> Line<'static> {
    let s = &ui.doc.sections[r.sec];
    let nw = num_width(s);
    let (lw, rw, _) = split_widths(width, nw);
    let gutter = if is_cursor {
        Span::styled(">", Style::default().fg(Color::LightMagenta).bold())
    } else if in_visual {
        Span::styled("|", Style::default().fg(Color::LightCyan).bold())
    } else {
        Span::raw(" ")
    };
    let (ctx, old, new) = match r.kind {
        RowKind::Line { old, new, .. } => (true, old, new),
        RowKind::Pair { old, new, .. } => (false, old, new),
        _ => return Line::from(gutter),
    };
    let d = s.diff.as_deref();
    // Word-level emphasis for a pair: the phase-1 pairing, both sides.
    let (oe, ne) = match (d, old, new) {
        (Some(d), Some(o), Some(n)) if !ctx => word_changes(d.old.line(o), d.new.line(n)),
        _ => (Vec::new(), Vec::new()),
    };
    let tag = |t: Tag| if ctx { Tag::Ctx } else { t };
    let left = HalfRow {
        text: d.zip(old).map(|(d, o)| d.old.line(o)),
        num: old,
        syn: d
            .zip(old)
            .and_then(|(d, o)| d.old_hl.as_ref().map(|h| h.line(o)))
            .unwrap_or(&[]),
        emph: &oe,
        tag: tag(Tag::Del),
    };
    let right = HalfRow {
        text: d.zip(new).map(|(d, n)| d.new.line(n)),
        num: new,
        syn: d
            .zip(new)
            .and_then(|(d, n)| d.new_hl.as_ref().map(|h| h.line(n)))
            .unwrap_or(&[]),
        emph: &ne,
        tag: tag(Tag::Add),
    };
    let skip = ui.hscroll as usize;
    let mut spans = vec![gutter];
    spans.extend(half_spans(&left, lw, nw, skip, is_cursor));
    spans.push(Span::styled("|", Style::default().fg(Color::DarkGray)));
    spans.extend(half_spans(&right, rw, nw, skip, is_cursor));
    Line::from(spans)
}

/// `num marker text` for one split half, padded to `w` columns.
fn half_spans(
    h: &HalfRow,
    w: usize,
    nw: usize,
    skip: usize,
    is_cursor: bool,
) -> Vec<Span<'static>> {
    let dim = Style::default().fg(Color::DarkGray);
    let Some(n) = h.num else {
        // The other side is longer: a blank filler half.
        return vec![Span::raw(" ".repeat(w))];
    };
    let (marker, mcolor, bg, emph_bg) = match h.tag {
        Tag::Ctx => (" ", Color::DarkGray, None, None),
        Tag::Del => ("-", Color::LightRed, Some(DEL_BG), Some(DEL_EMPH)),
        Tag::Add => ("+", Color::LightGreen, Some(ADD_BG), Some(ADD_EMPH)),
    };
    let nst = if is_cursor {
        Style::default().fg(Color::Black).bg(Color::LightMagenta)
    } else {
        dim
    };
    let mut out = vec![
        Span::styled(format!("{:>nw$} ", n + 1), nst),
        Span::styled(format!("{marker} "), Style::default().fg(mcolor).bold()),
    ];
    let room = w.saturating_sub(nw + 3);
    if let Some(text) = h.text {
        out.extend(styled_window(
            text, h.syn, h.emph, bg, emph_bg, skip, room, true,
        ));
    }
    let shown: usize = out.iter().map(|s| s.content.chars().count()).sum();
    if shown < w {
        let pad = Span::styled(
            " ".repeat(w - shown),
            bg.map_or(Style::default(), |c| Style::default().bg(c)),
        );
        out.push(pad);
    }
    out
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
    styled_window(text, syn, emph, bg, emph_bg, 0, room, false)
}

/// Columns `text` takes once tabs are expanded (see `sanitize`).
pub fn display_width(text: &str) -> usize {
    text.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// [`styled_text`] over the display columns `skip..skip + room`. With
/// `marks`, a `<` replaces the first column when text is cut on the
/// left and a `>` the last when text is cut on the right.
#[allow(clippy::too_many_arguments)]
pub fn styled_window(
    text: &str,
    syn: &[(u32, u32, Style)],
    emph: &[(usize, usize)],
    bg: Option<Color>,
    emph_bg: Option<Color>,
    skip: usize,
    room: usize,
    marks: bool,
) -> Vec<Span<'static>> {
    let total = display_width(text);
    let cut_left = marks && skip > 0 && total > 0 && room > 0;
    let cut_right = marks && total > skip + room && room > usize::from(cut_left);
    let from = skip + usize::from(cut_left);
    let to = (skip + room).saturating_sub(usize::from(cut_right));
    let mark_style = {
        let st = Style::default().fg(Color::LightYellow).bold();
        bg.map_or(st, |c| st.bg(c))
    };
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
    if cut_left {
        out.push(Span::styled("<", mark_style));
    }
    let mut col = 0usize;
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b || col >= to {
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
        let n = piece.chars().count();
        let (lo, hi) = (from.max(col), to.min(col + n));
        col += n;
        if lo >= hi {
            continue;
        }
        let piece: String = piece.chars().skip(lo - (col - n)).take(hi - lo).collect();
        out.push(Span::styled(piece, st));
    }
    if cut_right {
        out.push(Span::styled(">", mark_style));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::model::{FileDiff, FileEntry, Side};
    use crate::review::{HSCROLL_STEP, Listing, ReviewTarget};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
    use std::sync::Arc;

    /// A ready commit review of one file `f.rs`, `old` -> `new`.
    fn review(old: &str, new: &str) -> ReviewUi {
        let mut ui = ReviewUi::new(ReviewTarget::Commit("abc".into()), 1, None);
        ui.apply_listing(Listing {
            files: vec![FileEntry {
                status: 'M',
                path: "f.rs".into(),
                old_path: None,
                added: None,
                deleted: None,
                binary: false,
                old: Side::Blob("1".into()),
                new: Side::Blob("2".into()),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
            }],
            viewed: None,
            range: None,
        });
        let _ = ui.take_wanted();
        let d = FileDiff::compute(Arc::from(old), Arc::from(new));
        ui.merge_diffs(vec![(0, 0, Ok(Arc::new(d)))]);
        ui
    }

    fn draw(ui: &mut ReviewUi, w: u16, h: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(ui, f, f.area())).unwrap();
        term.backend().buffer().clone()
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    fn press(ui: &mut ReviewUi, c: char) {
        ui.handle_key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    /// Split geometry at 160 columns: the diff pane's inner x, and the
    /// left / right half as char ranges of a screen row.
    struct Geo {
        left: std::ops::Range<usize>,
        right: std::ops::Range<usize>,
        divider: usize,
    }

    fn geo(w: u16) -> Geo {
        let inner_x = LIST_W as usize + 1;
        let inner_w = w as usize - LIST_W as usize - 2;
        let (lw, rw, _) = split_widths(inner_w, 3);
        let left = inner_x + 1..inner_x + 1 + lw;
        let divider = left.end;
        Geo {
            right: divider + 1..divider + 1 + rw,
            left,
            divider,
        }
    }

    fn halves(line: &str, g: &Geo) -> (String, String) {
        let c: Vec<char> = line.chars().collect();
        (
            c[g.left.clone()].iter().collect(),
            c[g.right.clone()].iter().collect(),
        )
    }

    fn find(buf: &Buffer, needle: &str) -> u16 {
        (0..buf.area.height)
            .find(|&y| row(buf, y).contains(needle))
            .unwrap_or_else(|| panic!("{needle} not on screen"))
    }

    // Phase 3: a 3-removed / 2-added change renders (a,A),(b,B),(c,_).
    #[test]
    fn split_renders_pairs_side_by_side_with_a_blank_filler() {
        let mut ui = review("a\nb\nc\nkeep\n", "A\nB\nkeep\n");
        ui.split = true;
        let buf = draw(&mut ui, 160, 20);
        assert!(ui.doc.split());
        let g = geo(160);
        let y = find(&buf, "- a");
        for (i, (l, r)) in [("a", Some("A")), ("b", Some("B")), ("c", None)]
            .iter()
            .enumerate()
        {
            let (lh, rh) = halves(&row(&buf, y + i as u16), &g);
            assert_eq!(lh.trim_end(), format!("{:>3} - {l}", i + 1));
            match r {
                Some(r) => assert_eq!(rh.trim_end(), format!("{:>3} + {r}", i + 1)),
                None => assert!(rh.trim().is_empty(), "blank right: {rh:?}"),
            }
            assert_eq!(row(&buf, y + i as u16).chars().nth(g.divider), Some('|'));
        }
    }

    #[test]
    fn split_equal_rows_show_the_same_text_and_numbers_both_sides() {
        let mut ui = review("x\nkeep me\n", "y\nkeep me\n");
        ui.split = true;
        let buf = draw(&mut ui, 160, 20);
        let (l, r) = halves(&row(&buf, find(&buf, "keep me")), &geo(160));
        assert_eq!(l.trim_end(), "  2   keep me");
        assert_eq!(l, r);
    }

    #[test]
    fn split_headers_and_folds_span_both_halves() {
        let old: String = (1..=60).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 30\n", "LINE 30\n");
        let mut ui = review(&old, &new);
        ui.split = true;
        let buf = draw(&mut ui, 160, 30);
        let g = geo(160);
        for needle in ["[-] f.rs", "unchanged lines"] {
            let line = row(&buf, find(&buf, needle));
            assert_ne!(line.chars().nth(g.divider), Some('|'), "{needle}: {line}");
        }
        let line = row(&buf, find(&buf, "LINE 30"));
        assert_eq!(line.chars().nth(g.divider), Some('|'));
        // A collapsed section is its header, across the full width.
        press(&mut ui, 'z');
        press(&mut ui, 'c');
        let buf = draw(&mut ui, 160, 30);
        let line = row(&buf, find(&buf, "[+] f.rs"));
        assert_ne!(line.chars().nth(g.divider), Some('|'));
    }

    #[test]
    fn split_falls_back_to_unified_in_a_narrow_pane_and_comes_back() {
        let mut ui = review("a\nb\n", "a\nB\n");
        ui.split = true;
        let buf = draw(&mut ui, 100, 30);
        assert!(!ui.doc.split());
        assert!(row(&buf, 29).contains("split (needs 120 cols)"));
        assert!(!row(&buf, find(&buf, "+ B")).contains('|'), "unified rows");
        let buf = draw(&mut ui, 160, 30);
        assert!(ui.doc.split());
        assert!(row(&buf, 29).starts_with(" split |"), "{}", row(&buf, 29));
        let _ = draw(&mut ui, 100, 30);
        assert!(!ui.doc.split());
        ui.split = false;
        let buf = draw(&mut ui, 160, 30);
        assert!(row(&buf, 29).starts_with(" unified |"));
    }

    #[test]
    fn h_and_l_scroll_both_halves_with_edge_marks() {
        let long = |c: char| {
            (0..120)
                .map(|i| char::from(b'a' + (i % 26) as u8))
                .chain([c])
                .collect::<String>()
        };
        let old = format!("{}\nshared {}\n", long('1'), long('s'));
        let new = format!("{}\nshared {}\n", long('2'), long('s'));
        let mut ui = review(&old, &new);
        ui.split = true;
        let g = geo(160);
        let buf = draw(&mut ui, 160, 20);
        let y = find(&buf, "- abc");
        let (l, r) = halves(&row(&buf, y), &g);
        assert!(
            l.ends_with('>') && r.ends_with('>'),
            "cut on the right: {l:?} {r:?}"
        );
        assert!(!l.contains('<'));
        ui.focus = Focus::Diff;
        press(&mut ui, 'l');
        assert_eq!(ui.hscroll, HSCROLL_STEP);
        let buf = draw(&mut ui, 160, 20);
        let (l, r) = halves(&row(&buf, y), &g);
        // `<` covers column 8 ('i'); text resumes at column 9 ('j').
        assert!(l.starts_with("  1 - <jkl"), "{l:?}");
        assert!(r.starts_with("  1 + <jkl"), "{r:?}");
        let (sl, sr) = halves(&row(&buf, y + 1), &g);
        assert_eq!(sl, sr, "context scrolls in step");
        for _ in 0..40 {
            press(&mut ui, 'l');
        }
        let buf = draw(&mut ui, 160, 20);
        let (l, r) = halves(&row(&buf, y), &g);
        assert!(
            l.trim_end().ends_with('1') && r.trim_end().ends_with('2'),
            "{l:?} {r:?}"
        );
        while ui.hscroll > 0 {
            press(&mut ui, 'h');
        }
        let buf = draw(&mut ui, 160, 20);
        assert!(halves(&row(&buf, y), &g).0.starts_with("  1 - abc"));
    }

    #[test]
    fn split_render_builds_only_its_window_of_a_20k_row_file() {
        let big: String = (0..20_000).map(|i| format!("row {i}\n")).collect();
        let mut ui = review("", &big);
        ui.split = true;
        let _ = draw(&mut ui, 160, 44);
        assert!(ui.doc.split());
        for _ in 0..500 {
            press(&mut ui, 'j');
        }
        let before = ui.doc.built.get();
        let buf = draw(&mut ui, 160, 44);
        let built = ui.doc.built.get() - before;
        assert!(built <= 42, "rendered {built} rows");
        let y = find(&buf, "row 499");
        assert!(
            halves(&row(&buf, y), &geo(160)).0.trim().is_empty(),
            "added file: blank left"
        );
    }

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
