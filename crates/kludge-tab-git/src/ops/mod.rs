//! The lazygit-parity operations: branch / remote / log / commit /
//! stash / reflog / worktree / bisect / custom-command writes beyond the v1 set in `git/cmd.rs`. Every operation is
//! a pure argv builder (unit-tested) plus a thin async runner that goes
//! through [`run`] — so every `git` here gets the session's child env
//! (`cmd::spawn_cmd`).

pub mod bisect;
pub mod branch;
pub mod commit;
pub mod custom;
pub mod log;
pub mod pr;
pub mod reflog;
pub mod remote;
pub mod stash;
pub mod worktree;

use std::{path::Path, process::Stdio};

use crate::git::cmd::spawn_cmd;

/// Owned argv from string literals / formatted pieces.
pub fn argv<S: AsRef<str>>(parts: &[S]) -> Vec<String> {
    parts.iter().map(|s| s.as_ref().to_string()).collect()
}

/// Run `git <args>` in `repo` with `envs` added; stdout on success, a
/// one-line `git <verb> failed: <stderr>` otherwise.
pub async fn run(
    repo: &Path,
    args: &[String],
    envs: &[(String, String)],
) -> Result<String, String> {
    let (ok, stdout, stderr) = run_raw(repo, args, envs).await?;
    if !ok {
        let detail = if stderr.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            stderr.trim().to_string()
        };
        return Err(format!(
            "git {} failed: {}",
            args.first().map(String::as_str).unwrap_or(""),
            detail
        ));
    }
    Ok(stdout)
}

/// `git <args>` with both streams kept: `(success, stdout, stderr)`.
pub async fn run_raw(
    repo: &Path,
    args: &[String],
    envs: &[(String, String)],
) -> Result<(bool, String, String), String> {
    let mut cmd = spawn_cmd("git");
    cmd.args(args)
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().await.map_err(|e| format!("spawn git: {e}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// The last non-empty line of `stdout`, else of `stderr`, else
/// `fallback` — git's push / pull / merge chatter goes to either.
pub fn last_line(stdout: &str, stderr: &str, fallback: &str) -> String {
    stdout
        .lines()
        .chain(stderr.lines())
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// Whether git's output says the operation stopped on conflicts.
pub fn says_conflict(text: &str) -> bool {
    text.contains("CONFLICT")
        || text.contains("could not apply")
        || text.contains("Resolve all conflicts")
}

/// A scratch file under the system temp dir, unique per call.
pub fn scratch_path(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "kludge-git-{tag}-{}-{nanos}-{n}",
        std::process::id()
    ))
}

/// Single-quote `s` for `/bin/sh`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
pub(crate) mod testutil {
    //! Fixture repos for the ops tests: real `git` in temp dirs.
    use std::path::{Path, PathBuf};

    pub fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Run git in `dir` with a fixed identity; stdout, or `None`.
    pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// An empty temp dir.
    pub fn dir(tag: &str) -> PathBuf {
        let d = super::scratch_path(&format!("fixture-{tag}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A repo on `main` with `commits` commits (`c1`..`cN`, each adding
    /// a line to `f.txt`); `None` only when git isn't installed - a
    /// failing setup panics, so no test passes vacuously.
    pub fn repo(tag: &str, commits: usize) -> Option<PathBuf> {
        let d = dir(tag);
        git(&d, &["--version"])?;
        git(&d, &["init", "-q", "-b", "main"]).expect("git init");
        // Identity for commands the ops run themselves (no `-c` there).
        git(&d, &["config", "user.name", "t"]).expect("config");
        git(&d, &["config", "user.email", "t@example.invalid"]).expect("config");
        git(&d, &["config", "commit.gpgsign", "false"]).expect("config");
        for i in 1..=commits {
            commit_line(&d, "f.txt", &format!("line {i}"), &format!("c{i}")).expect("commit");
        }
        Some(d)
    }

    /// Append `line` to `file` and commit it as `msg`.
    pub fn commit_line(d: &Path, file: &str, line: &str, msg: &str) -> Option<()> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(d.join(file))
            .ok()?;
        writeln!(f, "{line}").ok()?;
        git(d, &["add", file])?;
        git(d, &["commit", "-q", "-m", msg])?;
        Some(())
    }

    /// `git log -1 --format=%B <rev>`, trimmed.
    pub fn message(d: &Path, rev: &str) -> String {
        git(d, &["log", "-1", "--format=%B", rev])
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    /// Short names of the local branches.
    pub fn branches(d: &Path) -> Vec<String> {
        git(
            d,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        )
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
    }
}
