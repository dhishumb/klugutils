//! Notes as a source (decision 5 of the notes/Tatami plan): flat, newest
//! change first. Enter opens the editor on a note; the panel adds
//! `Ctrl+Enter` (paste the body), `Ctrl+n` (new) and `Ctrl+Backspace`
//! (delete).
//!
//! 3.21.0: `Ctrl+o` shows a note read-only, JSON pretty and coloured as
//! HTTP's bodies are (`TextView`): never through the editor, so the note
//! is not rewritten.

use std::time::{SystemTime, UNIX_EPOCH};

use super::{Action, Detail, Source, SourceId, TextView, Waker};
use crate::app::Row;
use crate::notes::{self, Note};

/// How much of the body's first line a row shows after the label.
const HINT_CHARS: usize = 48;

#[derive(Default)]
pub struct NotesSource {
    /// Sorted by `updated`, newest first.
    notes: Vec<Note>,
    /// The note a read-only view shows (3.21.0).
    view: Option<TextView>,
    /// "Now" for the ages; `None` reads the clock (tests pin it).
    now: Option<u64>,
}

impl NotesSource {
    pub fn new(mut notes: Vec<Note>, now: Option<u64>) -> NotesSource {
        notes.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
        NotesSource {
            notes,
            now,
            view: None,
        }
    }

    pub fn get(&self, id: u64) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    fn now(&self) -> u64 {
        self.now.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
        })
    }
}

/// `now`, `5 m`, `2 h`, `3 d`, `4 w`.
pub fn age(secs: u64) -> String {
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{} m", secs / 60),
        3_600..86_400 => format!("{} h", secs / 3_600),
        86_400..604_800 => format!("{} d", secs / 86_400),
        _ => format!("{} w", secs / 604_800),
    }
}

/// `s` cut to `n` characters, with an ellipsis when it was longer.
fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push('…');
        t
    }
}

impl Source for NotesSource {
    fn id(&self) -> SourceId {
        SourceId::Notes
    }

    fn name(&self) -> &str {
        "Notes"
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    /// Label or body, case-insensitive substring.
    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let now = self.now();
        self.notes
            .iter()
            .filter(|n| super::matches(&n.label, &q) || super::matches(&n.text, &q))
            .map(|n| {
                let title = n.title();
                let shown_label = !n.label.trim().is_empty();
                let mut hint = String::new();
                if shown_label {
                    let first = notes::first_line(&n.text);
                    if !first.is_empty() {
                        hint.push_str(&truncate(first, HINT_CHARS));
                        hint.push_str("   ");
                    }
                }
                hint.push_str(&age(now.saturating_sub(n.updated)));
                Row::Line {
                    source: SourceId::Notes,
                    text: if title.is_empty() {
                        "(empty note)".into()
                    } else {
                        title.to_string()
                    },
                    hint,
                    id: n.id,
                }
            })
            .collect()
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        self.view
            .as_ref()
            .filter(|v| v.id == id)
            .map(TextView::detail)
    }

    fn open_detail(&mut self, id: u64, _wake: &Waker) {
        if self.view.as_ref().is_some_and(|v| v.id == id) {
            return;
        }
        self.view = self.get(id).map(|n| {
            let title = n.title();
            let title = if title.is_empty() {
                "(empty note)"
            } else {
                title
            };
            TextView::new(id, title.to_string(), &n.text)
        });
    }

    fn close_detail(&mut self, id: u64) {
        if self.view.as_ref().is_some_and(|v| v.id == id) {
            self.view = None;
        }
    }

    /// The note as it is written (`Ctrl+c`).
    fn copy_detail(&mut self, id: u64, _wake: &Waker) -> Option<String> {
        self.view
            .as_ref()
            .filter(|v| v.id == id)
            .map(|v| v.copy(false))
    }

    fn copy_pretty(&mut self, id: u64) -> Option<String> {
        self.view
            .as_ref()
            .filter(|v| v.id == id && v.json.is_some())
            .map(|v| v.copy(true))
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Line {
                source: SourceId::Notes,
                id,
                ..
            } => Action::OpenNote(*id),
            _ => Action::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: u64, label: &str, text: &str, updated: u64) -> Note {
        Note {
            id,
            label: label.into(),
            text: text.into(),
            created: 0,
            updated,
            mono: false,
        }
    }

    fn lines(rows: &[Row]) -> Vec<(u64, String, String)> {
        rows.iter()
            .map(|r| match r {
                Row::Line { id, text, hint, .. } => (*id, text.clone(), hint.clone()),
                _ => panic!("note rows are lines"),
            })
            .collect()
    }

    const NOW: u64 = 10_000_000;

    fn source() -> NotesSource {
        NotesSource::new(
            vec![
                note(1, "ssh tricks", "ProxyJump bastion", NOW - 3 * 604_800),
                note(2, "standup", "ask about the cache bust\nping ops", NOW - 30),
                note(3, "", "milk, eggs\nbread", NOW - 2 * 86_400),
            ],
            Some(NOW),
        )
    }

    #[test]
    fn rows_sort_by_updated_and_show_a_blank_labels_first_line() {
        assert_eq!(
            lines(&source().rows(0, "")),
            [
                (
                    2,
                    "standup".to_string(),
                    "ask about the cache bust   now".to_string()
                ),
                (3, "milk, eggs".to_string(), "2 d".to_string()),
                (
                    1,
                    "ssh tricks".to_string(),
                    "ProxyJump bastion   3 w".to_string()
                ),
            ]
        );
    }

    #[test]
    fn query_hits_label_and_body() {
        let ids = |q: &str| {
            lines(&source().rows(0, q))
                .into_iter()
                .map(|l| l.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("STAND"), [2], "label");
        assert_eq!(ids("ping ops"), [2], "body, past its first line");
        assert_eq!(ids("bread"), [3]);
        assert!(ids("nothing like it").is_empty());
    }

    #[test]
    fn ages() {
        assert_eq!(age(0), "now");
        assert_eq!(age(59), "now");
        assert_eq!(age(5 * 60), "5 m");
        assert_eq!(age(2 * 3_600 + 5), "2 h");
        assert_eq!(age(3 * 86_400), "3 d");
        assert_eq!(age(4 * 604_800), "4 w");
    }

    #[test]
    fn activate_opens_the_note_and_long_hints_are_cut() {
        let src = NotesSource::new(vec![note(7, "x", &"y".repeat(100), NOW)], Some(NOW));
        let rows = src.rows(0, "");
        assert_eq!(src.activate(&rows[0]), Action::OpenNote(7));
        let (_, _, hint) = &lines(&rows)[0];
        assert!(
            hint.starts_with(&format!("{}…", "y".repeat(HINT_CHARS))),
            "{hint}"
        );
    }
}
