//! Git for the work half, through the `git` binary (every teammate has
//! it; no libgit2 build): clone a missing repo, bring the base branch
//! up to date, create the feature branch. Nothing here ever prompts:
//! `GIT_TERMINAL_PROMPT=0`, so a missing credential fails fast instead
//! of hanging the engine.

use std::path::{Path, PathBuf};

use anyhow::Context;

/// `Add refunds (v2)!` → `add-refunds-v2`, at most `max` chars.
pub fn slug_of(summary: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in summary.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            dash = true;
        }
    }
    while out.len() > max {
        match out.rfind('-') {
            Some(i) if i > 0 => out.truncate(i),
            _ => {
                out.truncate(max);
                break;
            }
        }
    }
    out.trim_matches('-').to_string()
}

/// Expand the branch template. `{key}` lowercase, `{KEY}` as is,
/// `{slug}` from the summary, `{type}` the issue type (lowercase,
/// `story` when unknown), `{user}` the login name.
pub fn branch_name(template: &str, key: &str, summary: &str, issue_type: Option<&str>) -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "me".into());
    let kind = issue_type
        .map(|t| slug_of(t, 20))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "story".into());
    let slug = slug_of(summary, 40);
    let t = if template.trim().is_empty() {
        "feature/{key}-{slug}"
    } else {
        template.trim()
    };
    let name = t
        .replace("{KEY}", key)
        .replace("{key}", &key.to_lowercase())
        .replace("{slug}", &slug)
        .replace("{type}", &kind)
        .replace("{user}", &slug_of(&user, 20));
    // A branch name may not end in `-` or `/` (an empty slug would do it).
    name.trim_end_matches(['-', '/']).replace("--", "-")
}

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

/// The remote's default branch (`origin/HEAD`), else `main` / `master`
/// if one exists locally, else `main`.
pub async fn default_base(repo: &Path) -> String {
    if let Ok(s) = git(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .await
    {
        return s.strip_prefix("origin/").unwrap_or(&s).to_string();
    }
    for b in ["main", "master"] {
        if git(
            repo,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{b}"),
            ],
        )
        .await
        .is_ok()
        {
            return b.into();
        }
    }
    "main".into()
}

async fn has_remote(repo: &Path) -> bool {
    git(repo, &["remote"])
        .await
        .is_ok_and(|s| !s.trim().is_empty())
}

async fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await
    .is_ok()
}

/// Put `repo` on `branch`, freshly cut from an up-to-date `base`:
/// refuse a dirty tree; fetch; check out the existing branch, or check
/// out the base, fast-forward it, and create the branch. `step` gets
/// one line per thing done.
pub async fn prepare(
    repo: &Path,
    base: Option<&str>,
    branch: &str,
    mut step: impl FnMut(String),
) -> anyhow::Result<()> {
    git(repo, &["rev-parse", "--show-toplevel"])
        .await
        .with_context(|| format!("{} is not a git repo", repo.display()))?;
    let dirty = git(repo, &["status", "--porcelain"]).await?;
    if !dirty.trim().is_empty() {
        let n = dirty.lines().count();
        anyhow::bail!(
            "{} has {n} uncommitted change(s); commit or stash them first",
            repo.display()
        );
    }
    let current = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let remote = has_remote(repo).await;
    if remote {
        git(repo, &["fetch", "--prune", "origin"]).await?;
        step("fetched origin".into());
    }
    if current == branch {
        step(format!("already on {branch}"));
        return Ok(());
    }
    if branch_exists(repo, branch).await {
        git(repo, &["checkout", branch]).await?;
        step(format!("checked out existing {branch}"));
        return Ok(());
    }
    let base = match base.filter(|b| !b.trim().is_empty()) {
        Some(b) => b.to_string(),
        None => default_base(repo).await,
    };
    if current != base {
        git(repo, &["checkout", &base]).await?;
        step(format!("checked out {base}"));
    }
    if remote {
        match git(repo, &["pull", "--ff-only", "origin", &base]).await {
            Ok(_) => step(format!("{base} is up to date with origin")),
            Err(e) => anyhow::bail!("{base} cannot be fast-forwarded: {e}"),
        }
    }
    git(repo, &["checkout", "-b", branch]).await?;
    step(format!("created {branch} from {base}"));
    Ok(())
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
    fn slugs_and_branch_names() {
        assert_eq!(slug_of("Add refunds (v2)!", 40), "add-refunds-v2");
        assert_eq!(
            slug_of("a very long summary that keeps going on", 12),
            "a-very-long"
        );
        assert_eq!(slug_of("", 10), "");
        assert_eq!(
            branch_name(
                "feature/{key}-{slug}",
                "PAY-12",
                "Add refunds",
                Some("Story")
            ),
            "feature/pay-12-add-refunds"
        );
        assert_eq!(
            branch_name("{type}/{KEY}", "PAY-12", "x", Some("Bug")),
            "bug/PAY-12"
        );
        assert_eq!(branch_name("", "PAY-12", "", None), "feature/pay-12");
    }

    #[test]
    fn repo_names() {
        assert_eq!(
            repo_name_from_url("git@github.com:acme/payments.git"),
            "payments"
        );
        assert_eq!(repo_name_from_url("https://github.com/acme/web/"), "web");
        assert_eq!(repo_name_from_url("https://x/y/z.git"), "z");
    }

    #[tokio::test]
    async fn prepare_cuts_a_branch_from_the_base_and_refuses_dirt() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("r");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]).await.unwrap();
        git(&repo, &["config", "user.email", "t@t"]).await.unwrap();
        git(&repo, &["config", "user.name", "t"]).await.unwrap();
        std::fs::write(repo.join("a"), "1").unwrap();
        git(&repo, &["add", "."]).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "one"]).await.unwrap();

        let mut steps = Vec::new();
        prepare(&repo, None, "feature/x-1-y", |s| steps.push(s))
            .await
            .unwrap();
        assert_eq!(
            git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await
                .unwrap(),
            "feature/x-1-y"
        );
        assert_eq!(steps, vec!["created feature/x-1-y from main"]);

        // Again: already on it.
        steps.clear();
        prepare(&repo, None, "feature/x-1-y", |s| steps.push(s))
            .await
            .unwrap();
        assert_eq!(steps, vec!["already on feature/x-1-y"]);

        // From main, the existing branch is checked out, not recreated.
        git(&repo, &["checkout", "-q", "main"]).await.unwrap();
        steps.clear();
        prepare(&repo, Some("main"), "feature/x-1-y", |s| steps.push(s))
            .await
            .unwrap();
        assert_eq!(steps, vec!["checked out existing feature/x-1-y"]);

        // Dirt refuses.
        std::fs::write(repo.join("b"), "2").unwrap();
        let err = prepare(&repo, None, "feature/z", |_| {}).await.unwrap_err();
        assert!(err.to_string().contains("uncommitted"), "{err}");
        let not_repo = dir.path().join("plain");
        std::fs::create_dir(&not_repo).unwrap();
        assert!(prepare(&not_repo, None, "b", |_| {}).await.is_err());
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
