//! Inline PR comments from the review view: the editor templates for a
//! new comment / suggestion and a review body, and how their text is
//! read back. The `gh` side lives in `ops::pr`.

use crate::ops::pr::{Anchor, ReviewEvent};

/// The line that posts a comment on its own instead of adding it to the
/// draft review.
pub const SEND_NOW: &str = "send: now";

/// The editor template for a new inline comment on `anchor` of PR
/// `number`. `suggestion` (the selected new-side lines) prefills a
/// suggestion fence. Lines starting with `<!--` are dropped on save.
pub fn comment_template(number: u64, anchor: &Anchor, suggestion: Option<&[String]>) -> String {
    let mut t = format!(
        "<!-- PR #{number} | {} ({}) -->\n\
         <!-- send: draft   (change draft to now: post this one comment right away) -->\n\
         <!-- Lines starting with `<!--` are dropped. An empty comment aborts. -->\n",
        anchor.label(),
        anchor.side.api()
    );
    if let Some(lines) = suggestion {
        t.push_str("```suggestion\n");
        for l in lines {
            t.push_str(l);
            t.push('\n');
        }
        t.push_str("```\n");
    } else {
        t.push('\n');
    }
    t
}

/// A saved comment: its body (the `<!--` lines dropped, trimmed) and
/// whether to post it now. `None` when nothing is left.
pub fn parse_comment(raw: &str) -> Option<(String, bool)> {
    let now = raw
        .lines()
        .any(|l| l.trim_start().starts_with(&format!("<!-- {SEND_NOW}")));
    let body = strip_html_comments(raw);
    (!body.is_empty()).then_some((body, now))
}

/// `raw` without its `<!--` lines, trimmed.
pub fn strip_html_comments(raw: &str) -> String {
    raw.lines()
        .filter(|l| !l.trim_start().starts_with("<!--"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// The editor template for a review's body (`A` / `R` / `C`).
pub fn review_template(number: u64, event: ReviewEvent, drafts: usize) -> String {
    let with = if drafts == 0 {
        String::new()
    } else {
        format!(" - {drafts} draft comment(s) go with it")
    };
    format!(
        "<!-- PR #{number} | {}{with} -->\n\
         <!-- The review's summary below. Lines starting with `<!--` are dropped. -->\n\n",
        event.label()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::pr::Side;

    fn anchor() -> Anchor {
        Anchor {
            path: "a.rs".into(),
            side: Side::Right,
            line: 4,
            start: Some((Side::Right, 2)),
        }
    }

    #[test]
    fn a_suggestion_prefills_the_fence_with_the_lines() {
        let t = comment_template(
            3,
            &anchor(),
            Some(&["let a = 1;".into(), "let b = 2;".into()]),
        );
        assert!(t.contains("PR #3 | a.rs:2-4 (RIGHT)"), "{t}");
        assert!(
            t.ends_with("```suggestion\nlet a = 1;\nlet b = 2;\n```\n"),
            "{t}"
        );
        let (body, now) = parse_comment(&t).unwrap();
        assert!(!now);
        assert_eq!(body, "```suggestion\nlet a = 1;\nlet b = 2;\n```");
    }

    #[test]
    fn send_now_and_empty_bodies() {
        let t = comment_template(3, &anchor(), None);
        assert_eq!(parse_comment(&t), None, "untouched template is empty");
        let edited = t.replace("send: draft", SEND_NOW) + "looks off\n";
        assert_eq!(parse_comment(&edited), Some(("looks off".into(), true)));
        // A `#` line is code, not a comment, in a review comment.
        assert_eq!(
            parse_comment("# not stripped\n"),
            Some(("# not stripped".into(), false))
        );
    }
}
