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
/// File list width (outer). Wide enough for `M  name  (hint)  +a -d  [x]`.
const LIST_W: u16 = 36;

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
    let status = status_line(ui, v[2].width);
    let status_w = status.width();
    frame.render_widget(Paragraph::new(status), v[2]);
    if ui.search.is_some() {
        // The terminal cursor after the `/` query being typed.
        kludge_tab_api::place_cursor_at_col(frame, v[2], status_w);
    }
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
            format!(" review: {} ", ui.title_label()),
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
        Span::styled(
            if ui.drafts.is_empty() {
                String::new()
            } else {
                format!("  drafts {} (A/R/C submits)", ui.drafts.len())
            },
            Style::default().fg(Color::LightYellow),
        ),
    ])
}

fn status_line(ui: &ReviewUi, width: u16) -> Line<'static> {
    let dim = Style::default().fg(Color::DarkGray);
    if let Some(q) = &ui.search {
        return Line::from(vec![Span::styled(
            format!(" /{q}"),
            Style::default().fg(Color::White).bold(),
        )]);
    }
    let label = format!(" {} | ", ui.layout_label());
    let label_span = Span::styled(label.clone(), Style::default().fg(Color::LightMagenta));
    if let Some(m) = &ui.message {
        return Line::from(vec![
            label_span,
            Span::styled(m.clone(), Style::default().fg(Color::LightYellow)),
        ]);
    }
    let entry = match ui.focus {
        Focus::List => ui.doc.sections.get(ui.list_cursor),
        Focus::Diff => ui.doc.sections.get(ui.current_section()),
    }
    .map(|s| &s.entry);
    let (path, hints) = footer_parts(
        usize::from(width),
        label.chars().count(),
        entry,
        &footer_rows(ui),
    );
    let gap = usize::from(width)
        .saturating_sub(label.chars().count() + path.chars().count() + hints.chars().count());
    Line::from(vec![
        label_span,
        Span::styled(path, Style::default().fg(Color::White)),
        Span::raw(" ".repeat(gap)),
        Span::styled(hints, dim),
    ])
}

/// The footer's tail: `F1 keys` - `?` is the diff's backward search.
pub(crate) fn footer_tail() -> kludge_tab_api::Hint {
    kludge_tab_api::help_tail(false)
}

/// The rows of the review's table ([`crate::help::review_table`]) the
/// footer shows, in the table's order (most useful first), each key
/// without its `(PR review)`-style qualifier: the rows that apply to this
/// review; with a chord pending, the table's rows of that chord (`zc /
/// zo / za`, `] f / [ f`, `r o / r t / r b`); with a `v` / `V` selection
/// the rows that act on it. No key is written here.
pub(crate) fn footer_rows(ui: &ReviewUi) -> Vec<kludge_tab_api::HereKey> {
    let table = crate::help::review_table(ui);
    let applies = |row: &kludge_tab_api::HereKey| footer_row_applies(ui, row);
    let pick: Vec<kludge_tab_api::HereKey> = if let Some(p) = ui.pending() {
        table
            .keys
            .iter()
            .filter(|row| {
                row.0
                    .split([',', '/'])
                    .map(str::trim)
                    .any(|t| t.chars().count() > 1 && t.starts_with(p))
            })
            .filter(|row| applies(row))
            .copied()
            .collect()
    } else if ui.visual_range().is_some() {
        table
            .keys
            .iter()
            .filter(|row| row.2.to_lowercase().contains("select"))
            .filter(|row| applies(row))
            .copied()
            .collect()
    } else {
        Vec::new()
    };
    let rows: Vec<kludge_tab_api::HereKey> = if pick.is_empty() {
        table
            .keys
            .iter()
            .filter(|row| applies(row))
            .copied()
            .collect()
    } else {
        pick
    };
    rows.into_iter()
        .map(|(k, short, full)| (unqualified(k), short, full))
        .collect()
}

/// A row's key without a trailing `(PR review)` / `(new PR)` / `(split)`
/// / `(column 0)` qualifier.
fn unqualified(key: &'static str) -> &'static str {
    match key.rfind(" (") {
        Some(i) if key.ends_with(')') => &key[..i],
        _ => key,
    }
}

/// Whether `row` means something in this review: a `(PR review)` row in
/// a PR's review only, `(new PR)` in a PR-to-be's, `(split)` while split,
/// a staging / discard row in a work-tree review only.
fn footer_row_applies(ui: &ReviewUi, row: &kludge_tab_api::HereKey) -> bool {
    let (key, _, full) = row;
    if key.ends_with("(PR review)") {
        return ui.pr().is_some();
    }
    if key.ends_with("(new PR)") {
        return ui.pr_create.is_some();
    }
    if key.ends_with("(split)") {
        return ui.split_active();
    }
    if full.contains("work-tree reviews") || full.contains("the unstaged review") {
        return ui.target.worktree_staged().is_some();
    }
    true
}

/// Columns the keys keep beside a long path: the tail and a page marker.
const FOOTER_KEYS_MIN: usize = 18;

/// The footer's path and right-aligned keys for a row `width` wide whose
/// first `lead` columns are taken: the entry's full path (`old -> new`
/// for a rename) and `rows` laid out by [`kludge_tab_api::table_line`] in
/// what is left (`... 1/n` when they do not all fit, `F1 keys` last).
/// The path stays whole while the keys keep [`FOOTER_KEYS_MIN`]
/// columns; past that it is elided from the left with [`fit_path`], the
/// file name kept whole.
fn footer_parts(
    width: usize,
    lead: usize,
    entry: Option<&super::model::FileEntry>,
    rows: &[kludge_tab_api::HereKey],
) -> (String, String) {
    let room = width.saturating_sub(lead);
    let tail = footer_tail();
    let full = entry.map_or(String::new(), |e| shown_path(e, usize::MAX));
    let all = kludge_tab_api::table_line(rows, usize::MAX / 2, &tail);
    let all_w = all.text.chars().count();
    let keys_min = all_w.min(FOOTER_KEYS_MIN);
    let path = if full.chars().count() + 2 + keys_min <= room {
        full
    } else {
        entry.map_or(String::new(), |e| {
            shown_path(e, room.saturating_sub(keys_min + 2))
        })
    };
    let keys_room = room.saturating_sub(path.chars().count() + 2);
    let keys = kludge_tab_api::table_line(rows, keys_room, &tail).text;
    (path, keys)
}

/// `e`'s path within `room` chars: `old -> new` for a rename when it
/// fits, else `... -> new`; the path goes through [`fit_path`].
fn shown_path(e: &super::model::FileEntry, room: usize) -> String {
    match &e.old_path {
        Some(o) if o.chars().count() + 4 + e.path.chars().count() <= room => {
            format!("{o} -> {}", e.path)
        }
        Some(_) => format!("... -> {}", fit_path(&e.path, room.saturating_sub(7))),
        None => fit_path(&e.path, room),
    }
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

/// `path` within `room` chars: whole if it fits, else the file name
/// kept whole behind `...` and as many trailing directories as fit
/// (cut at a `/`), e.g. `.../src/review/render.rs`. A file name wider
/// than `room` comes back whole; the caller clips.
pub fn fit_path(path: &str, room: usize) -> String {
    if path.chars().count() <= room {
        return path.to_string();
    }
    let Some(slash) = path.rfind('/') else {
        return path.to_string();
    };
    let (dir, file) = path.split_at(slash);
    let file_n = file.chars().count();
    if room < 3 + file_n {
        return file[1..].to_string();
    }
    let keep = room - 3 - file_n;
    let dir_n = dir.chars().count();
    let tail: String = dir.chars().skip(dir_n.saturating_sub(keep)).collect();
    let tail = tail.find('/').map_or("", |i| &tail[i..]);
    format!("...{tail}{file}")
}

/// `c` without the prefix all of `peers` (which include `c`) share, cut
/// back to just past a `-` / `_` / `.`; `c` itself if nothing is left.
fn strip_shared_prefix<'a>(c: &str, peers: impl Iterator<Item = &'a &'a str>) -> String {
    let mut common = c.len();
    for p in peers {
        common = common.min(c.bytes().zip(p.bytes()).take_while(|(a, b)| a == b).count());
    }
    while !c.is_char_boundary(common) {
        common -= 1;
    }
    let cut = c[..common].rfind(['-', '_', '.']).map_or(0, |i| i + 1);
    if cut < c.len() {
        c[cut..].to_string()
    } else {
        c.to_string()
    }
}

/// For each path, the dim hint the file list shows after its file name:
/// `None` unless another path has the same file name, else the nearest
/// parent directory that tells them apart (`crates/kludge-core/src/lib.rs`
/// beside `crates/kludge-tab-git/src/lib.rs`: `kludge-core`). When no
/// single directory does, the trailing directories up to the first that
/// makes the path unique (`a/x`); a file at the top gets `repo root`.
/// A single directory drops the prefix every entry's directory at that
/// level shares, up to a `-` / `_` / `.` (`kludge-core` beside
/// `kludge-tab-git` -> `core`, `tab-git`), so it fits the list.
pub fn name_hints(paths: &[&str]) -> Vec<Option<String>> {
    // File name, then its directories nearest first.
    let split: Vec<(&str, Vec<&str>)> = paths
        .iter()
        .map(|p| {
            let mut parts: Vec<&str> = p.split('/').collect();
            let name = parts.pop().unwrap_or("");
            parts.reverse();
            (name, parts)
        })
        .collect();
    let mut groups: std::collections::HashMap<&str, Vec<usize>> = Default::default();
    for (i, (name, _)) in split.iter().enumerate() {
        groups.entry(name).or_default().push(i);
    }
    let mut out = vec![None; paths.len()];
    for group in groups.values().filter(|g| g.len() > 1) {
        let depth = group.iter().map(|&i| split[i].1.len()).max().unwrap_or(0);
        for &i in group {
            let dirs = &split[i].1;
            let key = |j: usize, k: usize| {
                let d = &split[j].1;
                (&d[..k.min(d.len())], d.len() >= k)
            };
            let Some(k) =
                (1..=depth + 1).find(|&k| group.iter().all(|&j| j == i || key(j, k) != key(i, k)))
            else {
                continue;
            };
            let alone = dirs.get(k - 1).filter(|c| {
                group
                    .iter()
                    .all(|&j| j == i || split[j].1.get(k - 1) != Some(c))
            });
            out[i] = Some(match alone {
                Some(c) => {
                    strip_shared_prefix(c, group.iter().filter_map(|&j| split[j].1.get(k - 1)))
                }
                None if dirs.is_empty() => "repo root".into(),
                None => {
                    let mut suffix: Vec<&str> = dirs[..k.min(dirs.len())].to_vec();
                    suffix.reverse();
                    suffix.join("/")
                }
            });
        }
    }
    out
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
        // `M  name  (hint)   +a -d  [x]`: the name gets the room first,
        // the hint what's left; counts and mark sit on the right.
        let fixed = 3 + 2 + c.len() + 2 + 3;
        let room = w.saturating_sub(fixed);
        let file = s.entry.path.rsplit('/').next().unwrap_or(&s.entry.path);
        let name = tail_shorten(file, room);
        let left = room.saturating_sub(name.chars().count());
        let hint = match ui.list_hints.get(i).and_then(|h| h.as_deref()) {
            Some(h) if left >= 7 => format!("  ({})", tail_shorten(h, left - 4)),
            _ => String::new(),
        };
        let pad = room.saturating_sub(name.chars().count() + hint.chars().count());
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
            Span::styled(format!("{}  ", s.entry.status), fg(status_color)),
            Span::styled(name, fg(if viewed { Color::DarkGray } else { Color::Gray })),
            Span::styled(hint, fg(Color::DarkGray)),
            Span::styled(" ".repeat(pad + 2), row),
            Span::styled(c, fg(Color::DarkGray)),
            Span::styled("  ", row),
            Span::styled(
                if viewed { "[x]" } else { "[ ]" },
                fg(if viewed {
                    Color::LightGreen
                } else {
                    Color::DarkGray
                }),
            ),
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
    let block = pane(format!(" {} ", ui.title_label()), focused);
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
        let line = if ui.has_draft(r.sec, r.kind) {
            with_draft_tag(line, width)
        } else {
            line
        };
        lines.push(line);
    }
    if split && split_room != usize::MAX {
        ui.split_room = split_room as u16;
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// The marker a row ending a draft comment carries at its right edge.
pub const DRAFT_TAG: &str = " [draft]";

/// `line` cut to leave room for [`DRAFT_TAG`] at the right edge of a
/// `width`-wide row, then the tag.
fn with_draft_tag(line: Line<'static>, width: usize) -> Line<'static> {
    let room = width.saturating_sub(DRAFT_TAG.len());
    let mut used = 0usize;
    let mut spans: Vec<Span<'static>> = Vec::with_capacity(line.spans.len() + 2);
    for sp in line.spans {
        if used >= room {
            break;
        }
        let n = sp.content.chars().count();
        if used + n <= room {
            used += n;
            spans.push(sp);
        } else {
            let cut: String = sp.content.chars().take(room - used).collect();
            used = room;
            spans.push(Span::styled(cut, sp.style));
        }
    }
    if used < room {
        spans.push(Span::raw(" ".repeat(room - used)));
    }
    spans.push(Span::styled(
        DRAFT_TAG,
        Style::default()
            .fg(Color::Black)
            .bg(Color::LightYellow)
            .bold(),
    ));
    Line::from(spans)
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
            let viewed = if ui.viewed.contains(&s.entry.path) {
                "  viewed"
            } else {
                ""
            };
            let tail = format!("  {}{viewed}", counts(s));
            // The full path from the repo root; too wide, the directory
            // part is elided from the left and the file name kept whole.
            let room = budget.saturating_sub(mark.len() + 1 + tail.len());
            let name = shown_path(&s.entry, room);
            let text = format!("{mark} {name}{tail}");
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
            let conflict = s.shape.as_ref().and_then(|sh| sh.conflict.as_ref());
            let text = match (&s.shape, &s.load) {
                (_, Load::Failed(m)) => m.clone(),
                (Some(_), _) if conflict.is_some() => {
                    conflict.map(|c| c.note()).unwrap_or_default()
                }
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
                let mut body = styled_text(text, hl.unwrap_or(&[]), &em, bg, emph, room);
                // The viewer's `v` selection and its cursor cell.
                let g = ui.doc.start_of(r.sec) + r.local;
                if let Some((from, to)) = ui.char_selection_on(g) {
                    body = patch_chars(body, from, to, Style::default().bg(Color::Blue));
                }
                if is_cursor {
                    let c = ui.keys.col;
                    body = patch_chars(
                        body,
                        c,
                        c + 1,
                        Style::default().add_modifier(Modifier::REVERSED),
                    );
                }
                spans.extend(body);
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

/// `spans` with `patch` laid over characters `from..to` (spans split at
/// the edges; past the end, nothing).
fn patch_chars(
    spans: Vec<Span<'static>>,
    from: usize,
    to: usize,
    patch: Style,
) -> Vec<Span<'static>> {
    if from >= to {
        return spans;
    }
    let mut out = Vec::with_capacity(spans.len() + 2);
    let mut at = 0usize;
    for sp in spans {
        let n = sp.content.chars().count();
        let (s, e) = (at, at + n);
        at = e;
        if e <= from || s >= to {
            out.push(sp);
            continue;
        }
        let a = from.saturating_sub(s);
        let b = (to - s).min(n);
        let chars: Vec<char> = sp.content.chars().collect();
        let part = |x: usize, y: usize| chars[x..y].iter().collect::<String>();
        if a > 0 {
            out.push(Span::styled(part(0, a), sp.style));
        }
        out.push(Span::styled(part(a, b), sp.style.patch(patch)));
        if b < n {
            out.push(Span::styled(part(b, n), sp.style));
        }
    }
    out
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

    fn draft_at(line: u32) -> crate::ops::pr::DraftComment {
        crate::ops::pr::DraftComment {
            anchor: crate::ops::pr::Anchor {
                path: "f.rs".into(),
                side: crate::ops::pr::Side::Right,
                line,
                start: None,
            },
            body: "note".into(),
        }
    }

    /// A draft comment's row carries `[draft]` at its right edge, in
    /// unified and split, and only that row.
    #[test]
    fn draft_rows_carry_the_marker() {
        let new: String = (1..=30).map(|i| format!("row {i}\n")).collect();
        let mut ui = review("", &new);
        ui.set_drafts(vec![draft_at(3)]);
        for split in [false, true] {
            ui.split = split;
            let buf = draw(&mut ui, 160, 30);
            let y = find(&buf, "row 3 ");
            assert!(row(&buf, y).contains("[draft]"), "{}", row(&buf, y));
            let marked = (0..buf.area.height)
                .filter(|&y| row(&buf, y).contains("[draft]"))
                .count();
            assert_eq!(marked, 1, "split={split}");
        }
    }

    /// PROBE (not a gate): the review frame (160x50, 2000 rows) with 50
    /// draft markers against none, mean of 50 draws each; the budget is
    /// "nothing measurable". The markers themselves:
    /// `draft_rows_carry_the_marker`.
    #[test]
    #[ignore]
    fn probe_fifty_draft_markers() {
        let new: String = (1..=2000).map(|i| format!("row {i}\n")).collect();
        let mut ui = review("", &new);
        let time = |ui: &mut ReviewUi| {
            let _ = draw(ui, 160, 50);
            let t = std::time::Instant::now();
            for _ in 0..50 {
                let _ = draw(ui, 160, 50);
            }
            t.elapsed() / 50
        };
        let none = time(&mut ui);
        ui.set_drafts((1..=50).map(draft_at).collect());
        let fifty = time(&mut ui);
        println!(
            "PROBE review frame 160x50 (mean of 50): {none:?} with no drafts, {fifty:?} with 50 drafts"
        );
    }

    /// A ready commit review listing `paths` (`+3 -1` each), the first
    /// file's diff loaded.
    fn review_of(paths: &[&str]) -> ReviewUi {
        let mut ui = ReviewUi::new(ReviewTarget::Commit("abc".into()), 1, None);
        ui.apply_listing(Listing {
            files: paths
                .iter()
                .map(|p| FileEntry {
                    status: 'M',
                    path: (*p).into(),
                    old_path: None,
                    added: Some(3),
                    deleted: Some(1),
                    binary: false,
                    old: Side::Blob("1".into()),
                    new: Side::Blob("2".into()),
                    old_mode: "100644".into(),
                    new_mode: "100644".into(),
                })
                .collect(),
            viewed: None,
            range: None,
        });
        let _ = ui.take_wanted();
        let d = FileDiff::compute(Arc::from("a\n"), Arc::from("A\nB\nC\n"));
        ui.merge_diffs(vec![(0, 0, Ok(Arc::new(d)))]);
        ui
    }

    #[test]
    fn name_hints_name_the_nearest_directory_that_tells_files_apart() {
        let h = name_hints(&[
            "crates/kludge-core/src/lib.rs",
            "crates/kludge-tab-git/src/lib.rs",
            "crates/kludge-core/src/app.rs",
        ]);
        assert_eq!(h, vec![Some("core".into()), Some("tab-git".into()), None]);
        // A lone lib.rs gets no hint.
        assert_eq!(
            name_hints(&["crates/a/src/lib.rs", "README.md"]),
            vec![None, None]
        );
        // No single directory is unique: the trailing directories are.
        let h = name_hints(&["a/x/m.rs", "b/x/m.rs", "a/y/m.rs"]);
        assert_eq!(
            h,
            vec![Some("a/x".into()), Some("b".into()), Some("y".into())]
        );
        // A top-level file beside a nested one.
        let h = name_hints(&["lib.rs", "src/lib.rs"]);
        assert_eq!(h, vec![Some("repo root".into()), Some("src".into())]);
        // Nothing shared: the directory as is.
        let h = name_hints(&["web/mod.rs", "cli/mod.rs"]);
        assert_eq!(h, vec![Some("web".into()), Some("cli".into())]);
    }

    #[test]
    fn list_rows_show_file_names_and_directories_only_to_disambiguate() {
        let mut ui = review_of(&[
            "crates/kludge-core/src/lib.rs",
            "crates/kludge-tab-git/src/lib.rs",
            "crates/kludge-core/src/app.rs",
        ]);
        let buf = draw(&mut ui, 160, 20);
        let list = |y: u16| -> String { (1..LIST_W - 1).map(|x| buf[(x, y)].symbol()).collect() };
        assert_eq!(list(2), "M  lib.rs  (core)       +3 -1  [ ]");
        assert_eq!(list(3), "M  lib.rs  (tab-git)    +3 -1  [ ]");
        assert_eq!(list(4), "M  app.rs               +3 -1  [ ]");
        // A single lib.rs: no hint, no directory.
        let mut ui = review_of(&["crates/kludge-core/src/lib.rs", "Cargo.toml"]);
        let buf = draw(&mut ui, 160, 20);
        let row2: String = (1..LIST_W - 1).map(|x| buf[(x, 2)].symbol()).collect();
        assert_eq!(row2, "M  lib.rs               +3 -1  [ ]");
    }

    #[test]
    fn a_long_header_path_keeps_the_file_name_and_elides_directories_from_the_left() {
        let path = "crates/kludge-tab-something-long/src/review/deeply/nested-a1/module/path/testing/widget.rs";
        assert_eq!(path.len(), 90);
        // A 60-column diff column: 96 wide less the list.
        let w = 60 + LIST_W;
        let mut ui = review_of(&[path]);
        let buf = draw(&mut ui, w, 12);
        // Row 2: the sticky file header, just under the diff pane's border.
        let header: String = (LIST_W + 1..w - 1).map(|x| buf[(x, 2)].symbol()).collect();
        // Past the cursor gutter (`>`: the cursor starts on the header).
        let header = header[1..].trim_end();
        assert!(header.starts_with("[-] .../"), "{header:?}");
        assert!(header.ends_with("/testing/widget.rs  +3 -1"), "{header:?}");
        assert!(!header.contains("crates/"), "{header:?}");
        assert!(header.chars().count() <= 57, "{header:?}");
        // The pure rule: whole when it fits, else `...` + whole segments.
        assert_eq!(fit_path("src/lib.rs", 20), "src/lib.rs");
        assert_eq!(fit_path("a/b/c/lib.rs", 11), ".../lib.rs");
        assert_eq!(fit_path("a/bb/c/lib.rs", 12), ".../c/lib.rs");
        assert_eq!(
            fit_path("a/b/a-very-long-name.rs", 8),
            "a-very-long-name.rs"
        );
        // Short paths are never cut.
        let mut ui = review_of(&["src/lib.rs"]);
        let buf = draw(&mut ui, w, 12);
        let header: String = (LIST_W + 1..w - 1).map(|x| buf[(x, 2)].symbol()).collect();
        assert!(
            header[1..].starts_with("[-] src/lib.rs  +3 -1"),
            "{header:?}"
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

    /// A ready commit review of `paths` (`(old, new)`; `old` is the
    /// pre-rename path), each a one-line change.
    fn footer_review(paths: &[(Option<&str>, &str)]) -> ReviewUi {
        let mut ui = ReviewUi::new(ReviewTarget::Commit("abc".into()), 1, None);
        let files = paths
            .iter()
            .map(|(old, p)| FileEntry {
                status: if old.is_some() { 'R' } else { 'M' },
                path: (*p).into(),
                old_path: old.map(Into::into),
                added: None,
                deleted: None,
                binary: false,
                old: Side::Blob("1".into()),
                new: Side::Blob("2".into()),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
            })
            .collect();
        ui.apply_listing(Listing {
            files,
            viewed: None,
            range: None,
        });
        let _ = ui.take_wanted();
        let diffs = (0..paths.len())
            .map(|i| {
                let d = FileDiff::compute(Arc::from("a\n"), Arc::from("b\n"));
                (i, 0, Ok(Arc::new(d)))
            })
            .collect();
        ui.merge_diffs(diffs);
        ui
    }

    #[test]
    fn footer_shows_the_highlighted_files_path_in_the_list() {
        let mut ui = footer_review(&[
            (None, "crates/one/src/lib.rs"),
            (Some("docs/old.md"), "docs/new.md"),
        ]);
        press(&mut ui, 'h');
        let buf = draw(&mut ui, 160, 30);
        let foot = row(&buf, 29);
        assert!(
            foot.starts_with(" unified | crates/one/src/lib.rs "),
            "{foot}"
        );
        assert!(
            foot.trim_end().ends_with("F1 keys"),
            "keys on the right: {foot}"
        );
        press(&mut ui, 'j');
        let foot = row(&buf_of(&mut ui), 29);
        assert!(
            foot.starts_with(" unified | docs/old.md -> docs/new.md "),
            "{foot}"
        );
    }

    fn buf_of(ui: &mut ReviewUi) -> Buffer {
        draw(ui, 160, 30)
    }

    #[test]
    fn footer_shows_the_cursor_sections_path_in_the_diff() {
        let mut ui = footer_review(&[(None, "src/a.rs"), (None, "src/deep/b.rs")]);
        let foot = row(&buf_of(&mut ui), 29);
        assert!(foot.starts_with(" unified | src/a.rs "), "{foot}");
        press(&mut ui, ']');
        press(&mut ui, 'f');
        assert_eq!(ui.current_section(), 1);
        let foot = row(&buf_of(&mut ui), 29);
        assert!(foot.starts_with(" unified | src/deep/b.rs "), "{foot}");
    }

    #[test]
    fn a_narrow_footer_pages_the_keys_and_keeps_the_path() {
        let path = "crates/kludge-tab-git/src/review/render.rs";
        let mut ui = footer_review(&[(None, path)]);
        press(&mut ui, 'h');
        // 120 cols: the whole path, then the first keys and the tail.
        let foot = row(&draw(&mut ui, 120, 30), 29);
        assert!(foot.contains(path), "{foot}");
        assert!(foot.contains("j / k / Down / Up move"), "{foot}");
        assert!(foot.contains("... 1/"), "{foot}");
        assert!(foot.trim_end().ends_with("F1 keys"), "{foot}");
        // 80 cols: the path still whole, the keys down to the tail.
        let foot = row(&draw(&mut ui, 80, 30), 29);
        assert!(foot.contains(path), "{foot}");
        assert!(foot.trim_end().ends_with("F1 keys"), "{foot}");
        // 60 / 40 cols: the path loses directories (never the name) so
        // the tail keeps its place.
        let foot = row(&draw(&mut ui, 60, 30), 29);
        assert!(foot.contains("/review/render.rs"), "{foot}");
        assert!(foot.trim_end().ends_with("F1 keys"), "{foot}");
        let foot = row(&draw(&mut ui, 40, 30), 29);
        assert!(foot.contains(" render.rs "), "{foot}");
        assert!(foot.trim_end().ends_with("F1 keys"), "{foot}");
    }

    /// Takes every row of `table` (`key short`), the page marker and the
    /// tail out of `keys`; what is left was not from the table.
    fn not_from_the_table(keys: &str, table: &kludge_tab_api::HelpTable) -> String {
        let mut rest = format!("  {keys}  ");
        let mut rows: Vec<String> = table
            .keys
            .iter()
            .map(|(k, s, _)| format!("  {} {s}  ", unqualified(k)))
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.len()));
        for r in rows {
            while rest.contains(&r) {
                rest = rest.replacen(&r, "    ", 1);
            }
        }
        let words: Vec<&str> = rest
            .split_whitespace()
            .filter(|w| !matches!(*w, "F1" | "keys" | "..."))
            .filter(|w| {
                !w.split('/')
                    .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            })
            .collect();
        words.join(" ")
    }

    /// Every review state's footer at 60 / 80 / 120 / 200 columns is one
    /// row: the state text, keys that are all rows of the state's
    /// `HelpTable` (`help::review_table`), `F1 keys` last.
    #[test]
    fn every_review_footer_is_one_row_of_its_tables_keys() {
        type Setup = fn(&mut ReviewUi);
        let states: &[(&str, Setup)] = &[
            ("list", |ui| press(ui, 'h')),
            ("diff", |_| {}),
            ("pending z", |ui| press(ui, 'z')),
            ("pending ]", |ui| press(ui, ']')),
            ("pending [", |ui| press(ui, '[')),
            ("visual", |ui| press(ui, 'V')),
            ("worktree list", |ui| {
                ui.target = ReviewTarget::Worktree { staged: false };
                press(ui, 'h');
            }),
            ("worktree diff", |ui| {
                ui.target = ReviewTarget::Worktree { staged: false }
            }),
            ("worktree visual", |ui| {
                ui.target = ReviewTarget::Worktree { staged: false };
                press(ui, 'V');
            }),
            ("pr list", |ui| {
                ui.target = pr_target();
                press(ui, 'h');
            }),
            ("pr diff", |ui| ui.target = pr_target()),
            ("pr create", |ui| ui.pr_create = Some(pr_create())),
            ("split", |ui| ui.split = true),
            ("conflicts list", |ui| {
                ui.target = ReviewTarget::Conflicts;
                press(ui, 'h');
            }),
            ("conflicts diff", |ui| ui.target = ReviewTarget::Conflicts),
            ("conflicts r", |ui| {
                ui.target = ReviewTarget::Conflicts;
                press(ui, 'r');
            }),
        ];
        for (name, setup) in states {
            for w in [60u16, 80, 120, 200] {
                let mut ui = footer_review(&[
                    (None, "crates/kludge-tab-git/src/review/render.rs"),
                    (None, "b.rs"),
                ]);
                setup(&mut ui);
                let buf = draw(&mut ui, w, 30);
                let foot = row(&buf, 29);
                let ctx = format!("{name} at {w}: {foot:?}");
                assert_eq!(foot.chars().count(), usize::from(w), "{ctx}");
                assert!(foot.trim_end().ends_with("F1 keys"), "{ctx}");
                // The keys are what follows the path.
                let label = format!(" {} | ", ui.layout_label());
                let after = foot[label.len()..].trim_end();
                let keys = match after.find("  ") {
                    Some(i) => after[i..].trim(),
                    None => after,
                };
                let table = crate::help::review_table(&ui);
                let stray = not_from_the_table(keys, table);
                assert!(
                    stray.is_empty(),
                    "{ctx}: `{stray}` is not a row of {}",
                    table.title
                );
                // No row that does not apply here is shown.
                if !name.starts_with("worktree") {
                    assert!(!keys.contains("stage"), "{ctx}");
                }
                if !name.starts_with("pr") {
                    assert!(!keys.contains("submit review"), "{ctx}");
                }
            }
        }
    }

    fn pr_target() -> ReviewTarget {
        ReviewTarget::Range {
            base: "a".into(),
            head: "b".into(),
            pr: Some(crate::review::PrRef {
                number: 7,
                base_ref: "main".into(),
                head_oid: "b".into(),
            }),
        }
    }

    fn pr_create() -> crate::review::PrCreate {
        crate::review::PrCreate {
            base_branch: "main".into(),
            base_ref: "origin/main".into(),
            head_branch: "feature".into(),
            merge_base: "a".into(),
            head_sha: "b".into(),
            commits: vec!["abc1234 first".into()],
        }
    }

    /// Text snapshots: the commit review's footer in the list and the
    /// diff at 120 columns.
    #[test]
    fn review_footer_snapshots() {
        let mut ui = footer_review(&[(None, "src/a.rs"), (None, "src/deep/b.rs")]);
        let diff = row(&draw(&mut ui, 120, 30), 29);
        press(&mut ui, 'h');
        let list = row(&draw(&mut ui, 120, 30), 29);
        println!("{list}\n{diff}");
        assert_eq!(list.trim_end(), LIST_120);
        assert_eq!(diff.trim_end(), DIFF_120);
    }

    const LIST_120: &str = " unified | src/a.rs                                j / k / Down / Up move  Enter / l / Right open file  ... 1/3  F1 keys";
    const DIFF_120: &str = " unified | src/a.rs             j / k move  J / K next / previous hunk  ] f / [ f next / previous file  ... 1/6  F1 keys";
}
