//! Picking a story up: the lines the developer types in the chat before
//! the agent starts are repos or instructions. [`classify`] says which:
//! a stored project's slug or name, a directory, a git URL, or a note
//! for the agent. Then issei asks the planning [`QUESTIONS`], whose
//! answers are kept in the story's notes as `key: answer` lines and
//! become the outline of the plan file's Plan section. Pure; the view
//! acts on the answers.

use std::path::{Path, PathBuf};

use crate::model::Project;

/// What one typed line means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref {
    /// A stored project, by slug or name (case-insensitive).
    Project(i64),
    /// A directory on disk (tilde expanded), stored or not.
    Path(PathBuf),
    /// Something to `git clone`.
    Url(String),
    /// An instruction for the agent.
    Note(String),
}

/// Classify `line`. Order: a project the store knows, a git URL, a
/// path (something that looks like one, whether or not it exists: the
/// caller says "not a directory"), else a note.
pub fn classify(line: &str, projects: &[Project]) -> Ref {
    let t = line.trim();
    if let Some(p) = projects
        .iter()
        .find(|p| p.slug.eq_ignore_ascii_case(t) || p.name.eq_ignore_ascii_case(t))
        && let Some(id) = p.id
    {
        return Ref::Project(id);
    }
    if is_git_url(t) {
        return Ref::Url(t.to_string());
    }
    if looks_like_path(t) {
        return Ref::Path(PathBuf::from(expand_home(t)));
    }
    Ref::Note(t.to_string())
}

/// `git@…:…`, `ssh://`, `git://`, `http(s)://…` or anything ending in
/// `.git`.
pub fn is_git_url(s: &str) -> bool {
    if s.contains(char::is_whitespace) {
        return false;
    }
    s.starts_with("git@")
        || s.starts_with("ssh://")
        || s.starts_with("git://")
        || s.starts_with("http://")
        || s.starts_with("https://")
        || s.ends_with(".git")
}

/// One word starting like a path (`/`, `~`, `./`, `../`), or one word
/// that is a directory from here.
fn looks_like_path(s: &str) -> bool {
    if s.is_empty() || s.contains(char::is_whitespace) {
        return false;
    }
    if s.starts_with('/') || s.starts_with('~') || s.starts_with("./") || s.starts_with("../") {
        return true;
    }
    Path::new(s).is_dir()
}

fn expand_home(s: &str) -> String {
    if let Some(rest) = s.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(home) = std::env::var_os("HOME")
    {
        return format!("{}{rest}", home.to_string_lossy());
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: i64, slug: &str, name: &str) -> Project {
        Project {
            id: Some(id),
            slug: slug.into(),
            name: name.into(),
            root: PathBuf::from(format!("/r/{slug}")),
            apps: Vec::new(),
            added_at: String::new(),
        }
    }

    #[test]
    fn lines_are_projects_urls_paths_or_notes() {
        let ps = vec![project(1, "payments-api", "pay"), project(2, "web", "web")];
        assert_eq!(classify("Pay", &ps), Ref::Project(1));
        assert_eq!(classify(" payments-api ", &ps), Ref::Project(1));
        assert_eq!(
            classify("git@github.com:org/thing.git", &ps),
            Ref::Url("git@github.com:org/thing.git".into())
        );
        assert_eq!(
            classify("https://github.com/org/thing", &ps),
            Ref::Url("https://github.com/org/thing".into())
        );
        assert_eq!(classify("/tmp", &ps), Ref::Path(PathBuf::from("/tmp")));
        assert_eq!(classify("./x", &ps), Ref::Path(PathBuf::from("./x")));
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            classify("~/src/x", &ps),
            Ref::Path(PathBuf::from(format!("{home}/src/x")))
        );
        assert_eq!(
            classify("use the retry helper in src/net", &ps),
            Ref::Note("use the retry helper in src/net".into())
        );
        assert_eq!(
            classify("don't touch the schema.git", &ps),
            Ref::Note("don't touch the schema.git".into())
        );
        assert_eq!(classify("", &ps), Ref::Note(String::new()));
    }

    #[test]
    fn answers_and_instructions_share_the_notes() {
        let notes = "use the retry helper\ndone when: refunds show in the ledger\nWhere: src/pay\nverify with:   \nkeep the schema\n";
        assert_eq!(
            answers(notes),
            vec![
                ("Done when", "refunds show in the ledger".to_string()),
                ("Where", "src/pay".to_string()),
            ]
        );
        assert_eq!(
            instructions(notes),
            vec!["use the retry helper", "verify with:", "keep the schema"]
        );
        assert_eq!(
            answer_line(&QUESTIONS[3], " cargo test "),
            "verify with: cargo test"
        );
        assert!(answers("").is_empty() && instructions("").is_empty());
        assert_eq!(first_missing(notes), Some(2));
        assert_eq!(first_missing(""), Some(0));
        let all = "done when: a\nwhere: b\ndo not touch: c\nverify with: d\n";
        assert_eq!(first_missing(all), None);
    }
}

/// One planning question issei asks after the repos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Question {
    /// The prefix of its line in the story's notes (`done when: …`).
    pub key: &'static str,
    /// What the chat asks.
    pub ask: &'static str,
    /// Its heading in the plan file.
    pub heading: &'static str,
    /// What the chat adds when the answer was empty (every question
    /// needs one).
    pub hint: &'static str,
}

/// The planning questions, in order. Every one needs an answer before
/// the plan is written.
pub const QUESTIONS: [Question; 4] = [
    Question {
        key: "done when",
        ask: "What should be true when this is done? One or two lines; what you would check before calling it finished.",
        heading: "Done when",
        hint: "e.g. the endpoint answers with the result and its tests pass",
    },
    Question {
        key: "where",
        ask: "Where does the change go? Files, modules or areas you already know, or `the agent finds them`.",
        heading: "Where",
        hint: "e.g. app/services/text.py, or `the agent finds them`",
    },
    Question {
        key: "do not touch",
        ask: "What must stay as it is? Schema, public APIs, other teams' code, anything off limits, or `nothing`.",
        heading: "Do not touch",
        hint: "e.g. the schema and the public API, or `nothing`",
    },
    Question {
        key: "verify with",
        ask: "How is it verified? Commands to run, tests to add, something to check by hand.",
        heading: "Verify with",
        hint: "e.g. pytest tests/test_text.py, or a request to try by hand",
    },
];

/// The notes line for an answer.
pub fn answer_line(q: &Question, text: &str) -> String {
    format!("{}: {}", q.key, text.trim())
}

/// The first question `notes` has no answer to.
pub fn first_missing(notes: &str) -> Option<usize> {
    QUESTIONS
        .iter()
        .position(|q| !notes.lines().any(|l| answer_of(l, q).is_some()))
}

/// The answered questions in `notes`, in question order: (heading, answer).
pub fn answers(notes: &str) -> Vec<(&'static str, String)> {
    QUESTIONS
        .iter()
        .filter_map(|q| {
            notes
                .lines()
                .find_map(|l| answer_of(l, q))
                .map(|a| (q.heading, a))
        })
        .collect()
}

/// The lines of `notes` that are not answers: free instructions.
pub fn instructions(notes: &str) -> Vec<String> {
    notes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !QUESTIONS.iter().any(|q| answer_of(l, q).is_some()))
        .map(str::to_string)
        .collect()
}

fn answer_of(line: &str, q: &Question) -> Option<String> {
    let l = line.trim();
    let rest = l
        .get(..q.key.len())?
        .eq_ignore_ascii_case(q.key)
        .then(|| &l[q.key.len()..])?;
    let rest = rest.strip_prefix(':')?.trim();
    (!rest.is_empty()).then(|| rest.to_string())
}
