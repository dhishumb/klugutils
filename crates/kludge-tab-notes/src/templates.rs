//! Templates and the daily note.
//!
//! `[notes] templates = "<category>"` marks a category whose notes are
//! templates: `n` offers them (`Enter` on `(blank)` is an empty note).
//! `{{date}}` (`YYYY-MM-DD`), `{{time}}` (`HH:MM`) and `{{title}}` expand,
//! in the local time zone. A template whose title holds a placeholder
//! (`Meeting {{date}}`) names the new note; otherwise it starts
//! `Untitled`. `<leader> d` opens today's note, `Daily/YYYY-MM-DD`, from
//! the template titled `daily` when there is one.

use chrono::{DateTime, Local};

/// The category the daily notes live in.
pub(crate) const DAILY_CATEGORY: &str = "Daily";
/// The template the daily note starts from.
pub(crate) const DAILY_TEMPLATE: &str = "daily";

/// `{{date}}`, `{{time}}` and `{{title}}` in `text`, expanded.
pub(crate) fn expand(text: &str, title: &str, now: &DateTime<Local>) -> String {
    text.replace("{{date}}", &now.format("%Y-%m-%d").to_string())
        .replace("{{time}}", &now.format("%H:%M").to_string())
        .replace("{{title}}", title)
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
}
