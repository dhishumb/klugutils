//! Picking a story up: the lines the developer types in the chat before
//! the agent starts are repos or instructions. [`classify`] says which:
//! a stored project's slug or name, a directory, a git URL, or a note
//! for the agent. Pure; the view acts on the answer.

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
}
