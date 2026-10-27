//! The handover document: `.issei/<KEY>.md` at the root of the story's
//! first repo. It lays out what the agent gets: the story, the repos
//! and their branches, the rules, the team's standards, related code
//! from the index, and a plan section to fill in or leave for the agent
//! to propose. Written when the agent is started (`s`) if it is not
//! there yet, or on demand (`w`, which opens it in the editor); the
//! first message hands the agent the file as it is on disk, so what was
//! edited is what it gets.
//!
//! The directory is kept out of git through `.git/info/exclude`, never
//! through the repo's own `.gitignore` (that would be a change to the
//! team's repo).

use std::path::{Path, PathBuf};

use crate::{config::WorkConfig, model::Story};

use super::{
    knowledge::{self, Used},
    prompt,
};

/// The directory under the repo root.
pub const DIR: &str = ".issei";

/// The file for `key`, relative to the repo root: `.issei/KEY.md`.
pub fn rel(key: &str) -> String {
    format!("{DIR}/{key}.md")
}

pub fn path(root: &Path, key: &str) -> PathBuf {
    root.join(DIR).join(format!("{key}.md"))
}

pub fn exists(root: &Path, key: &str) -> bool {
    path(root, key).is_file()
}

/// The document for `story`: the brief from the settings' standards and
/// what kludge's index knows about the story's repos by term overlap
/// (nothing when there is no index). Synchronous and offline; the
/// engine builds [`document_rich`] instead when it can.
pub fn document(cfg: &WorkConfig, story: &Story) -> String {
    let standards = prompt::standards_text(&cfg.standards);
    let kdb = knowledge::kludge_db_path(&cfg.kludge_db);
    let per_repo = per_repo(cfg, story);
    let mut chunks = Vec::new();
    for r in &story.repos {
        match knowledge::search(&kdb, &r.root, &query(story), per_repo) {
            Ok(mut c) => chunks.append(&mut c),
            Err(e) => tracing::warn!("kludge index: {e}"),
        }
    }
    prompt::initial(story, &story.repos, &standards, &chunks)
}

/// [`document`] with kludge's vectors when its embedder answers (see
/// [`knowledge::search_rich`]); says what was used.
pub async fn document_rich(cfg: &WorkConfig, story: &Story) -> (String, Used) {
    let standards = prompt::standards_text(&cfg.standards);
    let kdb = knowledge::kludge_db_path(&cfg.kludge_db);
    let roots: Vec<std::path::PathBuf> = story.repos.iter().map(|r| r.root.clone()).collect();
    let (chunks, used) =
        knowledge::search_rich(&kdb, &roots, &query(story), per_repo(cfg, story)).await;
    (
        prompt::initial(story, &story.repos, &standards, &chunks),
        used,
    )
}

fn per_repo(cfg: &WorkConfig, story: &Story) -> usize {
    (cfg.knowledge_chunks.max(1) / story.repos.len().max(1)).max(1)
}

/// What to look up: the story and the developer's instructions.
fn query(story: &Story) -> String {
    format!("{} {} {}", story.summary, story.description, story.notes)
}

/// Write `text` as the plan file (over anything there) and keep the
/// directory out of git.
pub fn write(root: &Path, key: &str, text: &str) -> anyhow::Result<PathBuf> {
    let p = path(root, key);
    let dir = p.parent().expect("plan path has a parent");
    std::fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))?;
    std::fs::write(&p, text).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
    if let Err(e) = exclude(root) {
        tracing::warn!("{}: .git/info/exclude: {e}", root.display());
    }
    Ok(p)
}

/// The plan file, written from `make()` when it is not there yet.
/// `true` = it was just written; `false` = the one on disk is kept.
pub fn ensure(
    root: &Path,
    key: &str,
    make: impl FnOnce() -> String,
) -> anyhow::Result<(PathBuf, bool)> {
    let p = path(root, key);
    if p.is_file() {
        return Ok((p, false));
    }
    Ok((write(root, key, &make())?, true))
}

/// Add `.issei/` to `<root>/.git/info/exclude` once. A root that is
/// not a plain repo (no `.git` directory: a worktree has a `.git`
/// file, a bare path has nothing) is left alone.
pub fn exclude(root: &Path) -> std::io::Result<()> {
    let git = root.join(".git");
    if !git.is_dir() {
        return Ok(());
    }
    let info = git.join("info");
    std::fs::create_dir_all(&info)?;
    let file = info.join("exclude");
    let line = format!("{DIR}/");
    let current = std::fs::read_to_string(&file).unwrap_or_default();
    if current.lines().any(|l| l.trim() == line || l.trim() == DIR) {
        return Ok(());
    }
    let mut next = current;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(&line);
    next.push('\n');
    std::fs::write(&file, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_once_kept_after_and_kept_out_of_git() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        let (p, fresh) = ensure(root, "PAY-1", || "# PAY-1\n".into()).unwrap();
        assert!(fresh);
        assert_eq!(p, root.join(".issei/PAY-1.md"));
        assert_eq!(rel("PAY-1"), ".issei/PAY-1.md");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "# PAY-1\n");
        let excl = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(excl, ".issei/\n");
        // Edits survive a second start; the exclude line is not repeated.
        std::fs::write(&p, "# PAY-1\n\n## Plan\n\n1. do it\n").unwrap();
        let (_, fresh) = ensure(root, "PAY-1", || panic!("not called")).unwrap();
        assert!(!fresh);
        assert!(exists(root, "PAY-1"));
        write(root, "PAY-1", "fresh\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "fresh\n");
        let excl = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(excl, ".issei/\n");
        // An existing exclude file without a trailing newline is kept.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join(".git/info")).unwrap();
        std::fs::write(other.path().join(".git/info/exclude"), "*.log").unwrap();
        write(other.path(), "X-1", "x").unwrap();
        assert_eq!(
            std::fs::read_to_string(other.path().join(".git/info/exclude")).unwrap(),
            "*.log\n.issei/\n"
        );
    }

    #[test]
    fn a_root_without_git_still_gets_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (p, fresh) = ensure(dir.path(), "X-2", || "doc".into()).unwrap();
        assert!(fresh && p.is_file());
        assert!(!dir.path().join(".git").exists());
    }

    #[test]
    fn the_document_is_the_brief() {
        let mut s = Story::new("PAY-9");
        s.summary = "Refunds".into();
        s.description = "Money back.".into();
        let cfg = WorkConfig {
            standards: "- rustfmt".into(),
            kludge_db: "/nonexistent/kludge.db".into(),
            ..WorkConfig::default()
        };
        let d = document(&cfg, &s);
        assert!(d.starts_with("# PAY-9: Refunds"), "{d}");
        assert!(d.contains("## Coding standards\n\n- rustfmt"), "{d}");
        assert!(d.contains("## Plan"), "{d}");
        assert!(!d.contains("Possibly related"), "{d}");
    }
}
