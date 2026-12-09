//! What the sidebar's two blocks above the tree - providers
//! (`providers.rs`) and Flows (`flows_block.rs`) - draw and filter the
//! same way (8.14): the head `- name  (N)` / `+ name`, `(2 of 5)  /q`
//! while a `/` filter narrows the rows, a row per item `  name  second`,
//! the cursor highlight; and the `/` filter itself (text narrows, `Enter`
//! keeps, `Esc` clears; any case, a substring of the row's search text).

use crossterm::event::KeyCode;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::providers::cut;

/// The highlight of a block row: the cursor's when `on` (bright while the
/// sidebar has the keys, grey otherwise), else none.
pub(crate) fn sel(focused: bool, on: bool) -> Style {
    if on && focused {
        Style::default()
            .bg(Color::LightMagenta)
            .fg(Color::Black)
            .bold()
    } else if on {
        Style::default().bg(Color::DarkGray).fg(Color::Gray)
    } else {
        Style::default()
    }
}

/// The dim text beside a head or a row.
pub(crate) fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// A block's head label: `- name` open, `+ name` folded / off.
pub(crate) fn head_label(name: &str, open: bool, style: Style) -> Span<'static> {
    let mark = if open { '-' } else { '+' };
    Span::styled(format!("{mark} {name}"), style)
}

/// The count after an open head: `  (N)`, or while the `/` filter
/// narrows (typed or kept) `  (shown of total)  /needle` and, while it
/// is typed, the cursor mark.
pub(crate) fn count_spans(
    shown: usize,
    total: usize,
    query: Option<&str>,
    filter: &str,
) -> Vec<Span<'static>> {
    let needle = query.unwrap_or(filter);
    if query.is_none() && needle.is_empty() {
        return vec![Span::styled(format!("  ({total})"), dim())];
    }
    let mut v = vec![
        Span::styled(format!("  ({shown} of {total})  "), dim()),
        Span::styled(
            format!("/{}", cut(needle, 40)),
            Style::default().fg(Color::LightCyan),
        ),
    ];
    if query.is_some() {
        v.push(kludge_tab_api::cursor_mark());
    }
    v
}

/// One item row: `  name` (light green on the row's highlight), then the
/// dim second column when there is one.
pub(crate) fn row(name: &str, second: Option<&str>, style: Style) -> Line<'static> {
    let mut v = vec![
        Span::raw("  "),
        Span::styled(name.to_string(), style.fg(Color::LightGreen)),
    ];
    if let Some(s) = second.filter(|s| !s.is_empty()) {
        v.push(Span::styled(format!("  {s}"), dim()));
    }
    Line::from(v)
}

/// What narrows the rows: the query being typed, else the kept filter.
pub(crate) fn needle<'a>(query: Option<&'a str>, filter: &'a str) -> &'a str {
    query.unwrap_or(filter)
}

/// The indexes of the rows whose search text holds `needle` (any case;
/// an empty needle keeps every row).
pub(crate) fn narrow<I, S>(hays: I, needle: &str) -> Vec<usize>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let needle = needle.to_lowercase();
    hays.into_iter()
        .enumerate()
        .filter(|(_, h)| needle.is_empty() || h.as_ref().to_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// A key while a `/` filter is typed: text narrows, `Backspace` erases,
/// `Enter` keeps it as the filter, `Esc` clears both. `true` when the
/// rows must be narrowed again.
pub(crate) fn query_key(query: &mut Option<String>, filter: &mut String, code: KeyCode) -> bool {
    let Some(q) = query.as_mut() else {
        return false;
    };
    match code {
        KeyCode::Char(c) => q.push(c),
        KeyCode::Backspace => {
            q.pop();
        }
        KeyCode::Enter => *filter = query.take().unwrap_or_default(),
        KeyCode::Esc => {
            *query = None;
            filter.clear();
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_narrows_keeps_and_clears() {
        let rows = ["AddressValidation", "getMarketMovers", "RepAvailability"];
        assert_eq!(narrow(rows, "va"), vec![0, 2]);
        assert_eq!(narrow(rows, ""), vec![0, 1, 2]);
        let (mut q, mut f) = (Some(String::new()), String::new());
        assert!(query_key(&mut q, &mut f, KeyCode::Char('v')));
        assert!(!query_key(&mut q, &mut f, KeyCode::Tab));
        assert!(query_key(&mut q, &mut f, KeyCode::Enter));
        assert_eq!((q.as_deref(), f.as_str()), (None, "v"));
        q = Some(f.clone());
        assert!(query_key(&mut q, &mut f, KeyCode::Esc));
        assert_eq!((q, f.as_str()), (None, ""));
    }

    #[test]
    fn the_head_counts() {
        let text = |v: Vec<Span>| v.iter().map(|s| s.content.to_string()).collect::<String>();
        assert_eq!(text(count_spans(3, 3, None, "")), "  (3)");
        assert_eq!(text(count_spans(2, 5, None, "ad")), "  (2 of 5)  /ad");
        assert_eq!(text(count_spans(5, 5, Some(""), "")), "  (5 of 5)  /");
    }
}
