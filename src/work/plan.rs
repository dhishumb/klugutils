//! The handover document: `.issei/<KEY>.md` at the root of the story's
//! first repo. It lays out what the agent gets: the story, the repos
//! and where they are, the rules, the team's standards, related code
//! from the index, and a plan section (the developer's answers to the
//! planning questions, then steps to fill in or leave for the agent to
//! propose). Written by the pick-up once the questions are answered, or
//! on demand (`w`); shown and edited in the Agent tab. The first
//! message hands the agent the file as it is on disk, so what was
//! edited is what it gets.
//!
//! The directory is kept out of git through the repo's `info/exclude`
//! (wherever the repo's git dir is: the root may sit below the repo's
//! top, or be a linked worktree), never through the repo's own
//! `.gitignore` (that would be a change to the team's repo). A root in
//! no git repo needs nothing.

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
    let index = knowledge::Index::from(cfg);
    let per_repo = per_repo(cfg, story);
    let mut chunks = Vec::new();
    for r in &story.repos {
        match index.search(&r.root, &query(story), per_repo) {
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
    let index = knowledge::Index::from(cfg);
    let roots: Vec<std::path::PathBuf> = story.repos.iter().map(|r| r.root.clone()).collect();
    let (chunks, used) = index
        .search_rich(&roots, &query(story), per_repo(cfg, story))
        .await;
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
        tracing::warn!("{}: info/exclude: {e}", root.display());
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

/// Add `.issei/` to the `info/exclude` of the repo `root` is in, once.
/// A root in no git repo is left alone (said in the debug log only).
pub fn exclude(root: &Path) -> std::io::Result<()> {
    let Some(git) = super::git::dirs(root) else {
        tracing::debug!("{}: not in a git repo; nothing to exclude", root.display());
        return Ok(());
    };
    let info = git.common_dir.join("info");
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
        assert!(!dir.path().join("info").exists());
    }

    #[test]
    fn the_exclude_goes_to_the_repo_above_the_root_or_a_worktree_s_common_dir() {
        // The app dir sits below the repo's top (a monorepo, or
        // ~/source/python holding two apps): the top's info/exclude.
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("python");
        std::fs::create_dir_all(top.join(".git")).unwrap();
        let app = top.join("apiserver");
        std::fs::create_dir_all(&app).unwrap();
        write(&app, "DEMO-1", "x").unwrap();
        assert!(app.join(".issei/DEMO-1.md").is_file());
        assert_eq!(
            std::fs::read_to_string(top.join(".git/info/exclude")).unwrap(),
            ".issei/\n"
        );
        assert!(!app.join(".git").exists());
        // A linked worktree (`.git` is a file): the main repo's info/.
        let main = dir.path().join("main");
        let wt_git = main.join(".git/worktrees/feat");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let wt = dir.path().join("feat");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        write(&wt, "DEMO-2", "x").unwrap();
        assert_eq!(
            std::fs::read_to_string(main.join(".git/info/exclude")).unwrap(),
            ".issei/\n"
        );
        assert!(!wt_git.join("info").exists());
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
