//! vim's `gq`: reflow lines to a text width.
//!
//! Paragraphs (runs of non-blank lines) are joined and re-wrapped
//! greedily so no line is longer than `width` (a word longer than that
//! stands alone). Each paragraph keeps its first line's leader - the
//! indent plus a comment marker (`//`, `///`, `//!`, `#`, `--`, `;`, `*`,
//! `>`) and the space after it - on every line; a list item (`- `, `* `,
//! `+ `, `1. `) hangs its continuation lines under its text. Blank lines
//! stay. Pure: the buffer's `gq` operator calls it on the rows it covers.

/// The leader of `line`: indent + comment marker + following space.
fn leader(line: &str) -> String {
    let indent: String = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let rest = &line[indent.len()..];
    const MARKERS: &[&str] = &["///", "//!", "//", "#", "--", ";", "*", ">"];
    for m in MARKERS {
        if let Some(after) = rest.strip_prefix(m) {
            // `**bold**` or `#tag` is text, not a marker.
            if after.starts_with(*m) && (*m == "*" || *m == "#") {
                break;
            }
            let space: String = after.chars().take_while(|c| *c == ' ').collect();
            if after.is_empty() || !space.is_empty() {
                return format!("{indent}{m}{space}");
            }
        }
    }
    indent
}

/// A list item's marker after the leader (`- `, `1. `), if any.
fn list_marker(body: &str) -> Option<String> {
    for m in ["- ", "* ", "+ "] {
        if body.starts_with(m) {
            return Some(m.to_string());
        }
    }
    let digits: String = body.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() {
        let rest = &body[digits.len()..];
        if rest.starts_with(". ") || rest.starts_with(") ") {
            return Some(format!("{digits}{}", &rest[..2]));
        }
    }
    None
}

/// Reflow `lines` to `width` columns (chars).
#[must_use]
pub fn reflow(lines: &[String], width: usize) -> Vec<String> {
    let width = width.max(10);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim().is_empty() {
            out.push(String::new());
            i += 1;
            continue;
        }
        let first = &lines[i];
        let lead = leader(first);
        let mut words: Vec<String> = Vec::new();
        let body0 = &first[lead.len().min(first.len())..];
        let marker = list_marker(body0);
        let mut j = i;
        while j < lines.len() && !lines[j].trim().is_empty() {
            let l = &lines[j];
            let body = if j == i {
                body0
            } else {
                let ll = leader(l);
                // A new list item starts a new paragraph.
                if list_marker(&l[ll.len().min(l.len())..]).is_some() {
                    break;
                }
                &l[ll.len().min(l.len())..]
            };
            words.extend(body.split_whitespace().map(String::from));
            j += 1;
        }
        let hang = match &marker {
            Some(m) => format!("{lead}{}", " ".repeat(m.chars().count())),
            None => lead.clone(),
        };
        let mut line = lead.clone();
        let mut empty = true;
        for w in words {
            let cur = line.chars().count();
            if !empty && cur + 1 + w.chars().count() > width {
                out.push(line);
                line = hang.clone();
                empty = true;
            }
            if !empty {
                line.push(' ');
            }
            line.push_str(&w);
            empty = false;
        }
        out.push(line);
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split('\n').map(String::from).collect()
    }

    #[test]
    fn wraps_and_joins_paragraphs() {
        let got = reflow(
            &v("one two three four five six seven\neight\n\nnine ten"),
            16,
        );
        assert_eq!(
            got,
            v("one two three\nfour five six\nseven eight\n\nnine ten")
        );
    }

    #[test]
    fn keeps_indent_and_comment_leaders() {
        let got = reflow(&v("    /// alpha beta gamma delta epsilon zeta"), 26);
        assert_eq!(
            got,
            v("    /// alpha beta gamma\n    /// delta epsilon zeta")
        );
        let got = reflow(&v("# a b c\n# d e f g h"), 12);
        assert_eq!(got, v("# a b c d e\n# f g h"));
        let got = reflow(&v("**bold** text that wraps here"), 14);
        assert_eq!(got[0], "**bold** text");
    }

    #[test]
    fn list_items_hang() {
        let got = reflow(&v("- first item that is long\n- second"), 14);
        assert_eq!(got, v("- first item\n  that is long\n- second"));
    }

    #[test]
    fn a_long_word_stands_alone() {
        let got = reflow(&v("a supercalifragilistic b"), 10);
        assert_eq!(got, v("a\nsupercalifragilistic\nb"));
    }
}
