//! Git for the work half: `git clone` through the `git` binary (every
//! teammate has it; no libgit2 build) for a URL typed in the pick-up,
//! and [`dirs`], which finds the repo a directory is in by reading the
//! filesystem (no git child). issei never makes branches, commits or
//! pushes: a story's repos are worked in as they are, and a branch is
//! the user's to make (the Story tab's `b` opens kludge's Git tab).
//! Nothing here ever prompts: `GIT_TERMINAL_PROMPT=0`, so a missing
//! credential fails fast instead of hanging the engine.

use std::path::{Path, PathBuf};

use anyhow::Context;

/// `git@github.com:acme/payments.git` / `https://…/payments` → `payments`.
pub fn repo_name_from_url(url: &str) -> String {
    let tail = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or(url);
    let name = tail.strip_suffix(".git").unwrap_or(tail);
    if name.is_empty() {
        "repo".into()
    } else {
        name.into()
    }
}

/// Run git in `repo`; stdout on success, stderr in the error.
pub async fn git(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = tokio::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .with_context(|| format!("run git {} in {}", args.join(" "), repo.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = if err.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err
        };
        anyhow::bail!("git {}: {err}", args.join(" "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Where git keeps a work tree's data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitDirs {
    /// The work tree's top (the directory holding `.git`).
    pub top: PathBuf,
    /// Its git dir: `<top>/.git`, or for a linked worktree the
    /// directory its `.git` file names.
    pub git_dir: PathBuf,
    /// The dir shared by every worktree of the repo (`info/exclude`
    /// lives here): the git dir itself, or what its `commondir` names.
    pub common_dir: PathBuf,
}

/// The repo `dir` is in, found by walking up for `.git` (a directory,
/// or a worktree's / submodule's `gitdir:` file). `None` = not in a git
/// repo.
pub fn dirs(dir: &Path) -> Option<GitDirs> {
    let start = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    for top in start.ancestors() {
        let dot = top.join(".git");
        let git_dir = if dot.is_dir() {
            dot
        } else if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let named = text
                .lines()
                .find_map(|l| l.strip_prefix("gitdir:"))?
                .trim()
                .to_string();
            let p = PathBuf::from(&named);
            if p.is_absolute() { p } else { top.join(p) }
        } else {
            continue;
        };
        let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|c| {
                let p = PathBuf::from(c.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            })
            .unwrap_or_else(|| git_dir.clone());
        return Some(GitDirs {
            top: top.to_path_buf(),
            git_dir,
            common_dir,
        });
    }
    None
}

/// `git clone url dir/<name>`; the new path.
pub async fn clone(url: &str, into: &Path) -> anyhow::Result<PathBuf> {
    let dest = into.join(repo_name_from_url(url));
    if dest.exists() {
        anyhow::bail!("{} exists already", dest.display());
    }
    std::fs::create_dir_all(into).with_context(|| format!("create {}", into.display()))?;
    git(into, &["clone", url, &dest.display().to_string()]).await?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_names() {
        assert_eq!(
            repo_name_from_url("git@github.com:acme/payments.git"),
            "payments"
        );
        assert_eq!(repo_name_from_url("https://github.com/acme/web/"), "web");
        assert_eq!(repo_name_from_url("https://x/y/z.git"), "z");
    }

    #[test]
    fn dirs_walk_up_and_follow_a_worktree_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // Not in a repo (a temp dir is not under one).
        let plain = root.join("plain/app");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(dirs(&plain), None);
        // An app dir below the repo's top.
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("apps/api")).unwrap();
        let d = dirs(&repo.join("apps/api")).unwrap();
        assert_eq!(d.top, repo);
        assert_eq!(d.git_dir, repo.join(".git"));
        assert_eq!(d.common_dir, repo.join(".git"));
        // A linked worktree: `.git` is a file; info/ is the main repo's.
        let wt_git = repo.join(".git/worktrees/wt");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let wt = root.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        let d = dirs(&wt).unwrap();
        assert_eq!(d.top, wt);
        assert_eq!(d.git_dir, wt_git);
        assert_eq!(d.common_dir.canonicalize().unwrap(), repo.join(".git"));
    }

    #[tokio::test]
    async fn clone_into_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.git");
        std::fs::create_dir(&src).unwrap();
        git(&src, &["init", "-q", "-b", "main"]).await.unwrap();
        git(&src, &["config", "user.email", "t@t"]).await.unwrap();
        git(&src, &["config", "user.name", "t"]).await.unwrap();
        std::fs::write(src.join("a"), "1").unwrap();
        git(&src, &["add", "."]).await.unwrap();
        git(&src, &["commit", "-q", "-m", "one"]).await.unwrap();
        let into = dir.path().join("clones");
        let dest = clone(&src.display().to_string(), &into).await.unwrap();
        assert_eq!(dest, into.join("src"));
        assert!(dest.join("a").is_file());
        assert!(clone(&src.display().to_string(), &into).await.is_err());
    }
}
