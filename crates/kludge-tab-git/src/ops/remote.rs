//! Push / pull / fetch with the popup's variants.

use std::path::Path;

use super::{argv, failure_or, last_line, run, run_status, says_conflict};

/// The push popup's choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushMode {
    /// `git push`.
    Plain,
    /// `git push --force-with-lease` (asks for the branch name typed).
    ForceWithLease,
    /// `git push -u <remote> <branch>` (preselected without an upstream).
    SetUpstream,
}

impl PushMode {
    /// Every mode, in popup order.
    pub const ALL: [PushMode; 3] = [
        PushMode::Plain,
        PushMode::ForceWithLease,
        PushMode::SetUpstream,
    ];

    /// The popup's label for this mode.
    pub fn label(self, remote: &str, branch: &str) -> String {
        match self {
            PushMode::Plain => "push".into(),
            PushMode::ForceWithLease => "--force-with-lease".into(),
            PushMode::SetUpstream => format!("-u {remote} {branch}"),
        }
    }
}

/// argv for a push in `mode` of `branch` (the `-u` variant names it).
pub fn push_argv(mode: PushMode, remote: &str, branch: &str) -> Vec<String> {
    match mode {
        PushMode::Plain => argv(&["push"]),
        PushMode::ForceWithLease => argv(&["push", "--force-with-lease"]),
        PushMode::SetUpstream => argv(&["push", "-u", remote, branch]),
    }
}

/// The pull popup's choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    /// `git pull --ff-only` (the old `p`).
    FfOnly,
    /// `git pull --rebase`.
    Rebase,
    /// `git pull --no-rebase` (a merge commit when needed).
    Merge,
}

impl PullMode {
    /// Every mode, in popup order.
    pub const ALL: [PullMode; 3] = [PullMode::FfOnly, PullMode::Rebase, PullMode::Merge];

    /// The popup's label for this mode.
    pub fn label(self) -> &'static str {
        match self {
            PullMode::FfOnly => "ff-only",
            PullMode::Rebase => "rebase",
            PullMode::Merge => "merge",
        }
    }

    /// The mode a popup label names.
    pub fn from_label(s: &str) -> PullMode {
        PullMode::ALL
            .into_iter()
            .find(|m| m.label() == s)
            .unwrap_or(PullMode::FfOnly)
    }
}

/// argv for a pull in `mode`.
pub fn pull_argv(mode: PullMode) -> Vec<String> {
    match mode {
        PullMode::FfOnly => argv(&["pull", "--ff-only"]),
        PullMode::Rebase => argv(&["pull", "--rebase"]),
        PullMode::Merge => argv(&["pull", "--no-rebase", "--no-edit"]),
    }
}

/// argv for `f` in Branches.
pub fn fetch_argv() -> Vec<String> {
    argv(&["fetch", "--all", "--prune"])
}

/// Run a push.
pub async fn push(
    repo: &Path,
    mode: PushMode,
    remote: &str,
    branch: &str,
) -> Result<String, String> {
    let args = push_argv(mode, remote, branch);
    let (status, out, err) = run_status(repo, &args, &[]).await?;
    if !status.success() {
        let one = format!("push: {}", last_line("", &err, "failed"));
        return Err(failure_or("git push", &status, &out, &err, one));
    }
    Ok(format!("push: {}", last_line(&out, &err, "pushed")))
}

/// Run a pull; a conflict says so (the conflict popup takes over).
pub async fn pull(repo: &Path, mode: PullMode) -> Result<String, String> {
    let args = pull_argv(mode);
    let (status, out, err) = run_status(repo, &args, &[]).await?;
    if !status.success() {
        let both = format!("{out}\n{err}");
        if says_conflict(&both) {
            return Err(format!(
                "pull ({}): conflicts - resolve with M, Y continue, N abort",
                mode.label()
            ));
        }
        let one = format!("pull: {}", last_line("", &err, "failed"));
        return Err(failure_or("git pull", &status, &out, &err, one));
    }
    Ok(format!("pull: {}", last_line(&out, &err, "pulled")))
}

/// Run `git fetch --all --prune`.
pub async fn fetch(repo: &Path) -> Result<String, String> {
    run(repo, &fetch_argv(), &[]).await?;
    Ok("fetched (--all --prune)".into())
}

/// The remote a `-u` push targets: `origin` when it exists, else the
/// first remote, else `origin`.
pub async fn default_remote(repo: &Path) -> String {
    let remotes = run(repo, &argv(&["remote"]), &[]).await.unwrap_or_default();
    let names: Vec<&str> = remotes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if names.contains(&"origin") || names.is_empty() {
        "origin".into()
    } else {
        names[0].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn push_popup_variants_build_the_right_argv() {
        assert_eq!(push_argv(PushMode::Plain, "origin", "x"), ["push"]);
        assert_eq!(
            push_argv(PushMode::ForceWithLease, "origin", "x"),
            ["push", "--force-with-lease"]
        );
        assert_eq!(
            push_argv(PushMode::SetUpstream, "origin", "x"),
            ["push", "-u", "origin", "x"]
        );
        assert_eq!(PushMode::SetUpstream.label("origin", "x"), "-u origin x");
    }

    #[test]
    fn pull_variants_build_the_right_argv() {
        assert_eq!(pull_argv(PullMode::FfOnly), ["pull", "--ff-only"]);
        assert_eq!(pull_argv(PullMode::Rebase), ["pull", "--rebase"]);
        assert_eq!(
            pull_argv(PullMode::Merge),
            ["pull", "--no-rebase", "--no-edit"]
        );
        for m in PullMode::ALL {
            assert_eq!(PullMode::from_label(m.label()), m);
        }
        assert_eq!(fetch_argv(), ["fetch", "--all", "--prune"]);
    }

    /// Two local repos as origin + clone: `-u origin x` sets the
    /// upstream, force-with-lease rewrites it, each pull mode runs.
    #[test]
    fn push_and_pull_variants_run_against_a_local_origin() {
        let Some(origin) = repo("push-origin", 1) else {
            return;
        };
        let clone = dir("push-clone");
        git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
        git(&clone, &["config", "user.name", "t"]).unwrap();
        git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
        git(&clone, &["checkout", "-q", "-b", "x"]).unwrap();
        commit_line(&clone, "g.txt", "x1", "x1").unwrap();
        let rt = rt();
        let msg = rt
            .block_on(push(&clone, PushMode::SetUpstream, "origin", "x"))
            .unwrap();
        assert!(msg.starts_with("push: "), "{msg}");
        assert_eq!(
            git(&clone, &["rev-parse", "--abbrev-ref", "x@{upstream}"])
                .unwrap()
                .trim(),
            "origin/x"
        );
        // Rewrite x and force it with the lease.
        git(&clone, &["commit", "-q", "--amend", "-m", "x1 again"]).unwrap();
        assert!(
            rt.block_on(push(&clone, PushMode::Plain, "origin", "x"))
                .is_err()
        );
        rt.block_on(push(&clone, PushMode::ForceWithLease, "origin", "x"))
            .unwrap();
        assert_eq!(message(&origin, "x"), "x1 again");
        // Pull: a new origin commit on main arrives with each mode.
        git(&clone, &["checkout", "-q", "main"]).unwrap();
        for (i, mode) in PullMode::ALL.into_iter().enumerate() {
            commit_line(&origin, "f.txt", &format!("o{i}"), &format!("o{i}")).unwrap();
            rt.block_on(pull(&clone, mode)).unwrap();
            assert_eq!(message(&clone, "HEAD"), format!("o{i}"), "{mode:?}");
        }
        let _ = std::fs::remove_dir_all(origin);
        let _ = std::fs::remove_dir_all(clone);
    }
}
