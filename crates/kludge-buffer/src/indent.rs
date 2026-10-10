//! Auto-indent for insert-mode `Enter` and normal-mode `o` / `O`.
//!
//! Pure functions over a row's characters, so the rules are testable
//! without a `Buffer`. The buffer calls them only when the key arrives
//! (never per render): `Enter` replaces the current row with the rows
//! [`plan_enter`] returns, `o` / `O` insert [`open_line_indent`] on the
//! new row edtui just opened.

use edtui::Lines;

/// The indent unit for a buffer: a tab when the first indented line
/// starts with one, else `width` spaces.
#[must_use]
pub fn indent_unit(lines: &Lines, width: usize) -> String {
    let tabs = lines
        .iter_row()
        .take(400)
        .find(|r| r.first().is_some_and(|c| *c == ' ' || *c == '\t'))
        .is_some_and(|r| r[0] == '\t');
    if tabs {
        "\t".to_string()
    } else {
        " ".repeat(width.max(1))
    }
}

/// The leading whitespace of `row`.
#[must_use]
pub fn leading_ws(row: &[char]) -> &[char] {
    let n = row.iter().take_while(|c| **c == ' ' || **c == '\t').count();
    &row[..n]
}

/// The closer a block opener pairs with.
#[must_use]
pub fn closer_for(open: char) -> Option<char> {
    match open {
        '{' => Some('}'),
        '(' => Some(')'),
        '[' => Some(']'),
        _ => None,
    }
}

fn is_closer(c: char) -> bool {
    matches!(c, '}' | ')' | ']')
}

/// Whether `ext`'s blocks open with a trailing `:` (Python, YAML).
fn colon_opens(ext: Option<&str>) -> bool {
    matches!(ext, Some("py" | "pyi" | "yaml" | "yml"))
}

/// The last non-blank character of `chars`.
fn last_non_blank(chars: &[char]) -> Option<char> {
    chars.iter().rev().copied().find(|c| !c.is_whitespace())
}

/// The first non-blank character of `chars`.
fn first_non_blank(chars: &[char]) -> Option<char> {
    chars.iter().copied().find(|c| !c.is_whitespace())
}

/// Whether text ending in `before` opens a block in `ext`.
fn opens_block(before: &[char], ext: Option<&str>) -> bool {
    match last_non_blank(before) {
        Some(c) if closer_for(c).is_some() => true,
        Some(':') => colon_opens(ext),
        _ => false,
    }
}

/// vim's `=` over rows `a..=b` of `rows`: each non-blank row gets the
/// previous non-blank row's indent, one `unit` more after a line ending
/// in `{ ( [` (`:` in Python / YAML), one less when it starts with a
/// closer; blank rows become empty. Returns the new rows `a..=b`.
#[must_use]
pub fn reindent(rows: &[String], a: usize, b: usize, unit: &str, ext: Option<&str>) -> Vec<String> {
    let b = b.min(rows.len().saturating_sub(1));
    let mut out: Vec<String> = Vec::with_capacity(b + 1 - a.min(b + 1));
    // The reference line above the range, as it stands.
    let mut prev: Option<String> = rows[..a.min(rows.len())]
        .iter()
        .rev()
        .find(|r| !r.trim().is_empty())
        .cloned();
    for row in rows.iter().take(b + 1).skip(a) {
        let body = row.trim_start_matches([' ', '\t']);
        if body.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let mut indent: String = match &prev {
            Some(p) => {
                let chars: Vec<char> = p.chars().collect();
                let mut ind: String = leading_ws(&chars).iter().collect();
                if opens_block(&chars, ext) {
                    ind.push_str(unit);
                }
                ind
            }
            None => String::new(),
        };
        if body.starts_with(['}', ')', ']']) {
            if let Some(s) = indent.strip_suffix(unit) {
                indent = s.to_string();
            } else {
                indent.pop();
            }
        }
        let line = format!("{indent}{body}");
        prev = Some(line.clone());
        out.push(line);
    }
    out
}

/// What `Enter` at `col` of `row` turns the row into, and where the
/// cursor goes (`(row offset, col)` within the returned rows).
///
/// The new line copies the row's indent; after a line ending in `{ ( [`
/// (or `:` in Python / YAML) it gets one `unit` more, unless the next
/// character is a closer. Between a pair (`{|}`) it makes three lines,
/// the closer on its own at the original indent. A row that was only
/// indentation up to the cursor is left empty rather than holding
/// trailing blanks.
#[must_use]
pub fn plan_enter(
    row: &[char],
    col: usize,
    unit: &str,
    ext: Option<&str>,
) -> (Vec<Vec<char>>, (usize, usize)) {
    let col = col.min(row.len());
    let (before, after) = row.split_at(col);
    let base: Vec<char> = leading_ws(row).iter().take(col).copied().collect();
    let after_trim: Vec<char> = after
        .iter()
        .copied()
        .skip_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let mut head: Vec<char> = before.to_vec();
    if head.iter().all(|c| c.is_whitespace()) {
        head.clear();
    } else {
        while head.last().is_some_and(|c| *c == ' ' || *c == '\t') {
            head.pop();
        }
    }
    let unit: Vec<char> = unit.chars().collect();
    let opener = last_non_blank(before);
    let next = first_non_blank(after);
    // `{|}`: three lines, closer on its own.
    if let (Some(o), Some(n)) = (opener, next)
        && closer_for(o) == Some(n)
    {
        let mut mid = base.clone();
        mid.extend(&unit);
        let mut close = base.clone();
        close.extend(&after_trim);
        let c = mid.len();
        return (vec![head, mid, close], (1, c));
    }
    let mut new = base.clone();
    if opens_block(before, ext) && !next.is_some_and(is_closer) {
        new.extend(&unit);
    }
    let c = new.len();
    new.extend(after_trim);
    (vec![head, new], (1, c))
}

/// The indent for a line opened by `o` (below `row`, `below = true`) or
/// `O` (above it). `o` copies `row`'s indent and adds a `unit` after a
/// block opener; `O` copies it and adds a `unit` when `row` starts with
/// a closer (the new line sits inside the block).
#[must_use]
pub fn open_line_indent(row: &[char], below: bool, unit: &str, ext: Option<&str>) -> String {
    let mut out: String = leading_ws(row).iter().collect();
    let deeper = if below {
        opens_block(row, ext)
    } else {
        first_non_blank(row).is_some_and(is_closer)
    };
    if deeper {
        out.push_str(unit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn rows(r: &[Vec<char>]) -> Vec<String> {
        r.iter().map(|x| x.iter().collect()).collect()
    }

    #[test]
    fn enter_after_an_opener_indents_once() {
        let row = ch("fn f() {");
        let (r, cur) = plan_enter(&row, row.len(), "    ", Some("rs"));
        assert_eq!(rows(&r), vec!["fn f() {", "    "]);
        assert_eq!(cur, (1, 4));
    }

    #[test]
    fn enter_between_a_pair_makes_three_lines() {
        let row = ch("    if x {}");
        let (r, cur) = plan_enter(&row, 10, "    ", Some("rs"));
        assert_eq!(rows(&r), vec!["    if x {", "        ", "    }"]);
        assert_eq!(cur, (1, 8));
    }

    #[test]
    fn python_colon_and_plain_copy() {
        let row = ch("  def f():");
        let (r, _) = plan_enter(&row, row.len(), "  ", Some("py"));
        assert_eq!(rows(&r)[1], "    ");
        let (r, _) = plan_enter(&row, row.len(), "  ", Some("rs"));
        assert_eq!(rows(&r)[1], "  ", "a `:` opens nothing in Rust");
        let row = ch("  x = 1");
        let (r, _) = plan_enter(&row, row.len(), "  ", None);
        assert_eq!(rows(&r), vec!["  x = 1", "  "]);
    }

    #[test]
    fn tabs_are_kept_and_blank_rows_lose_their_indent() {
        let row = ch("\tif (a) {");
        let (r, _) = plan_enter(&row, row.len(), "\t", Some("c"));
        assert_eq!(rows(&r)[1], "\t\t");
        let row = ch("    ");
        let (r, cur) = plan_enter(&row, 4, "    ", None);
        assert_eq!(rows(&r), vec!["", "    "]);
        assert_eq!(cur, (1, 4));
    }

    #[test]
    fn a_closer_after_the_cursor_takes_no_extra_indent() {
        let row = ch("foo(a, )");
        let (r, _) = plan_enter(&row, 7, "  ", None);
        assert_eq!(rows(&r), vec!["foo(a,", ")"]);
    }

    #[test]
    fn open_lines_follow_the_row() {
        assert_eq!(
            open_line_indent(&ch("  fn f() {"), true, "  ", None),
            "    "
        );
        assert_eq!(open_line_indent(&ch("  x"), true, "  ", None), "  ");
        assert_eq!(open_line_indent(&ch("  }"), false, "  ", None), "    ");
        assert_eq!(open_line_indent(&ch("  x"), false, "  ", None), "  ");
    }

    #[test]
    fn unit_follows_the_file() {
        assert_eq!(indent_unit(&Lines::from("a\n\tb"), 4), "\t");
        assert_eq!(indent_unit(&Lines::from("a\n  b"), 2), "  ");
    }
}
