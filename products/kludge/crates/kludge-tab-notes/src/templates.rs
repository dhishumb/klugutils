//! Templates and the daily note.
//!
//! `[notes] templates = "<category>"` marks a category whose notes are
//! templates: `n` offers them (`Enter` on `(blank)` is an empty note).
//! `{{date}}` (`YYYY-MM-DD`), `{{time}}` (`HH:MM`) and `{{title}}` expand,
//! in the local time zone. A template whose title holds a placeholder
//! (`Meeting {{date}}`) names the new note; otherwise it starts
//! `Untitled`. `<leader> d` opens today's note, `Daily/YYYY-MM-DD`, from
//! the template titled `daily` when there is one.
//!
//! The `decision` template is built in ([`DECISION_TEMPLATE`], K2): used
//! when the templates category holds no note titled `decision` (a user's
//! own wins). `{{links}}` expands to the code links the note is made for
//! (the editor's `<leader> t d`, `kludge notes add --link`).

use chrono::{DateTime, Local};

/// The category the daily notes live in.
pub(crate) const DAILY_CATEGORY: &str = "Daily";
/// The template the daily note starts from.
pub(crate) const DAILY_TEMPLATE: &str = "daily";

/// The template a decision note starts from, when the user has none.
pub const DECISION_TEMPLATE: &str = "# {{title}}

## Context

## Options considered

## Decision

## Consequences

## Links
{{links}}
";

/// The built-in template's title (and the one a user's own takes).
pub(crate) const DECISION_TITLE: &str = "decision";

/// The template picker's id for the built-in decision template (no note
/// has it: a note id is hex).
pub(crate) const BUILTIN_DECISION_ID: &str = "builtin:decision";

/// The tag every decision note carries.
pub(crate) const DECISION_TAG: &str = "decision";

/// `{{date}}`, `{{time}}` and `{{title}}` in `text`, expanded.
pub(crate) fn expand(text: &str, title: &str, now: &DateTime<Local>) -> String {
    text.replace("{{date}}", &now.format("%Y-%m-%d").to_string())
        .replace("{{time}}", &now.format("%H:%M").to_string())
        .replace("{{title}}", title)
}

/// [`expand`], and `{{links}}` as one `[[link]]` per line (`links` are the
/// insides: `kludge:src/a.rs#run`).
pub(crate) fn expand_with_links(
    text: &str,
    title: &str,
    links: &[String],
    now: &DateTime<Local>,
) -> String {
    let list: Vec<String> = links.iter().map(|l| format!("- [[{l}]]")).collect();
    expand(text, title, now).replace("{{links}}", &list.join("\n"))
}

/// The title a decision note about `subject` (a symbol, a file) gets.
pub(crate) fn decision_title(subject: &str) -> String {
    if subject.trim().is_empty() {
        "Decision: Untitled".to_string()
    } else {
        format!("Decision: {}", subject.trim())
    }
}

/// The tags a decision note made in `repo` (empty: none) carries, after
/// the template's own `extra`.
pub(crate) fn decision_tags(extra: &[String], repo: &str) -> Vec<String> {
    let mut tags: Vec<String> = extra.to_vec();
    let mut add = |t: String| {
        if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
            tags.push(t);
        }
    };
    add(DECISION_TAG.to_string());
    if !repo.is_empty() {
        add(format!("repo:{repo}"));
    }
    tags
}

/// The title a note made from a template with title `template_title`
/// gets.
pub(crate) fn new_title(template_title: &str, now: &DateTime<Local>) -> String {
    if template_title.contains("{{") {
        expand(template_title, "Untitled", now)
    } else {
        "Untitled".to_string()
    }
}

/// Whether a note in `category` is a template (`templates` is the
/// configured category, case-insensitive; its sub-categories count).
pub(crate) fn is_template(category: Option<&str>, templates: &str) -> bool {
    let t = templates.trim().trim_matches('/').to_lowercase();
    if t.is_empty() {
        return false;
    }
    let Some(c) = category else { return false };
    let c = c.trim().trim_matches('/').to_lowercase();
    c == t || c.starts_with(&format!("{t}/"))
}

/// Today's daily note title, `YYYY-MM-DD`.
pub(crate) fn daily_title(now: &DateTime<Local>) -> String {
    now.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Plan test 5: templates expand.
    #[test]
    fn templates_expand() {
        let now = Local.with_ymd_and_hms(2026, 10, 9, 14, 5, 0).unwrap();
        assert_eq!(
            expand("# {{title}}\n{{date}} at {{time}}", "Standup", &now),
            "# Standup\n2026-10-09 at 14:05"
        );
        assert_eq!(new_title("Meeting {{date}}", &now), "Meeting 2026-10-09");
        assert_eq!(new_title("Meeting notes", &now), "Untitled");
        assert_eq!(daily_title(&now), "2026-10-09");
        assert!(is_template(Some("Templates"), "templates"));
        assert!(is_template(Some("templates/work"), "templates"));
        assert!(!is_template(Some("work"), "templates"));
        assert!(!is_template(None, "templates"));
        assert!(!is_template(Some("templates"), ""));
    }

    /// K2: the built-in decision template expands with its links.
    #[test]
    fn the_decision_template_expands_with_links() {
        let now = Local.with_ymd_and_hms(2026, 10, 9, 14, 5, 0).unwrap();
        let t = expand_with_links(
            DECISION_TEMPLATE,
            &decision_title("run_actor"),
            &["kludge:crates/kludge-dap/src/manager.rs#run_actor".into()],
            &now,
        );
        assert!(
            t.starts_with("# Decision: run_actor\n\n## Context\n"),
            "{t}"
        );
        assert!(t.contains("## Options considered"));
        assert!(t.ends_with("## Links\n- [[kludge:crates/kludge-dap/src/manager.rs#run_actor]]\n"));
        assert!(!t.contains("{{"));
        assert_eq!(
            decision_tags(&["x".into(), "Decision".into()], "kludge"),
            vec!["x", "Decision", "repo:kludge"]
        );
        assert_eq!(decision_tags(&[], ""), vec!["decision"]);
        assert_eq!(decision_title(" "), "Decision: Untitled");
    }
}
