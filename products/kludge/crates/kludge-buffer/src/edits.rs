//! Text edits addressed by `(row, char column)`, applied to a whole text:
//! what LSP rename / formatting and the search modal's project replace
//! hand the Editor. LSP ranges are UTF-16; [`from_lsp`] converts them
//! against the text they were computed for.

use lsp_types::TextEdit;

/// Replace `start..end` (rows / char columns, end exclusive) with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharEdit {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub text: String,
}

fn utf16_to_char(line: &str, u: u32) -> usize {
    let mut units = 0u32;
    for (i, c) in line.chars().enumerate() {
        if units >= u {
            return i;
        }
        units += c.len_utf16() as u32;
    }
    line.chars().count()
}

/// Convert LSP edits (UTF-16 positions) computed against `text`.
#[must_use]
pub fn from_lsp(text: &str, edits: &[TextEdit]) -> Vec<CharEdit> {
    let rows: Vec<&str> = text.split('\n').collect();
    let conv = |p: lsp_types::Position| {
        let r = p.line as usize;
        match rows.get(r) {
            Some(l) => (r, utf16_to_char(l, p.character)),
            // Past the end: the end of the text.
            None => {
                let last = rows.len().saturating_sub(1);
                (last, rows.get(last).map_or(0, |l| l.chars().count()))
            }
        }
    };
    edits
        .iter()
        .map(|e| CharEdit {
            start: conv(e.range.start),
            end: conv(e.range.end),
            text: e.new_text.clone(),
        })
        .collect()
}

fn byte_at(rows: &[&str], starts: &[usize], (r, c): (usize, usize)) -> usize {
    let Some(line) = rows.get(r) else {
        return starts.last().copied().unwrap_or(0) + rows.last().map_or(0, |l| l.len());
    };
    let b = line.char_indices().nth(c).map_or(line.len(), |(i, _)| i);
    starts[r] + b
}

/// Apply `edits` to `text` (non-overlapping; any order).
#[must_use]
pub fn apply(text: &str, edits: &[CharEdit]) -> String {
    let rows: Vec<&str> = text.split('\n').collect();
    let mut starts = Vec::with_capacity(rows.len());
    let mut at = 0;
    for r in &rows {
        starts.push(at);
        at += r.len() + 1;
    }
    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let a = byte_at(&rows, &starts, e.start).min(text.len());
            let b = byte_at(&rows, &starts, e.end).min(text.len()).max(a);
            (a, b, e.text.as_str())
        })
        .collect();
    spans.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.cmp(&x.1)));
    let mut out = text.to_string();
    for (a, b, t) in spans {
        out.replace_range(a..b, t);
    }
    out
}

/// Replace every match of `re` on the 0-based `rows` of `text` with
/// `rep` (regex-crate syntax: `$1`, `${name}`, `$$`). Returns the new text
/// and how many matches were replaced. The project replace's apply step.
#[must_use]
pub fn replace_rows(text: &str, rows: &[usize], re: &regex::Regex, rep: &str) -> (String, usize) {
    let mut n = 0;
    let out: Vec<String> = text
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            if !rows.contains(&i) {
                return line.to_string();
            }
            n += re.find_iter(line).count();
            re.replace_all(line, rep).into_owned()
        })
        .collect();
    (out.join("\n"), n)
}

/// The regex a Text-mode search used: `pattern` as a regex, or escaped
/// when it was searched as a literal.
pub fn search_regex(pattern: &str, literal: bool) -> Result<regex::Regex, String> {
    let p = if literal {
        regex::escape(pattern)
    } else {
        pattern.to_string()
    };
    regex::Regex::new(&p).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range};

    #[test]
    fn replace_rows_only_touches_the_chosen_rows() {
        let re = search_regex("foo(", true).unwrap();
        let (t, n) = replace_rows("foo(1)\nfoo(2) foo(3)\nfoo(4)", &[1, 2], &re, "bar(");
        assert_eq!(t, "foo(1)\nbar(2) bar(3)\nbar(4)");
        assert_eq!(n, 3);
        let re = search_regex(r"(\w+)=(\w+)", false).unwrap();
        assert_eq!(replace_rows("a=b", &[0], &re, "$2=$1").0, "b=a");
    }

    #[test]
    fn edits_apply_back_to_front() {
        let t = "fn foo() {}\nfoo();";
        let e = vec![
            CharEdit {
                start: (0, 3),
                end: (0, 6),
                text: "bar".into(),
            },
            CharEdit {
                start: (1, 0),
                end: (1, 3),
                text: "bar".into(),
            },
        ];
        assert_eq!(apply(t, &e), "fn bar() {}\nbar();");
    }

    #[test]
    fn lsp_positions_are_utf16() {
        let t = "a\u{1F980}b = 1";
        let e = from_lsp(
            t,
            &[TextEdit {
                range: Range {
                    start: Position {
                        line: 0,
                        character: 3,
                    },
                    end: Position {
                        line: 0,
                        character: 4,
                    },
                },
                new_text: "c".into(),
            }],
        );
        assert_eq!(e[0].start, (0, 2));
        assert_eq!(apply(t, &e), "a\u{1F980}c = 1");
    }
}
