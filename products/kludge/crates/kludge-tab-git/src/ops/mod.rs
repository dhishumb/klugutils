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

use crate::git::cmd::{failure_text, full_failure, spawn_cmd};

/// Owned argv from string literals / formatted pieces.
pub fn argv<S: AsRef<str>>(parts: &[S]) -> Vec<String> {
    parts.iter().map(|s| s.as_ref().to_string()).collect()
}

/// Run `git <args>` in `repo` with `envs` added; stdout on success,
/// otherwise `git <verb> failed: <the line>` - or, when the output runs
/// to several lines (a hook's report), `git <verb> failed (exit N)`
/// then stdout then stderr (`cmd::failure_text`).
pub async fn run(
    repo: &Path,
    args: &[String],
    envs: &[(String, String)],
) -> Result<String, String> {
    let (status, stdout, stderr) = run_status(repo, args, envs).await?;
    if !status.success() {
        return Err(failure_text(&git_what(args), &status, &stdout, &stderr));
    }
    Ok(stdout)
}

/// `git <verb>` of `args`, for a failure's first line.
pub fn git_what(args: &[String]) -> String {
    format!("git {}", args.first().map(String::as_str).unwrap_or(""))
}

/// `git <args>` with both streams kept: `(success, stdout, stderr)`.
pub async fn run_raw(
    repo: &Path,
    args: &[String],
    envs: &[(String, String)],
) -> Result<(bool, String, String), String> {
    let (status, out, err) = run_status(repo, args, envs).await?;
    Ok((status.success(), out, err))
}

/// `git <args>` with the exit status and both streams kept.
pub async fn run_status(
    repo: &Path,
    args: &[String],
    envs: &[(String, String)],
) -> Result<(std::process::ExitStatus, String, String), String> {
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
        out.status,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// A failure's message: the whole report (`cmd::full_failure`) when the
/// output has several lines, else the caller's `one_line`.
pub fn failure_or(
    what: &str,
    status: &std::process::ExitStatus,
    stdout: &str,
    stderr: &str,
    one_line: String,
) -> String {
    full_failure(what, status, stdout, stderr).unwrap_or(one_line)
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

    /// A `pre-commit` hook in `d` that prints `out` to stdout, then
    /// `err` to stderr, and fails (exit 1) - a formatter hook's report.
    /// `core.hooksPath` points at it, so a global setting can't hide it.
    pub fn failing_pre_commit(d: &Path, out: &[&str], err: &[&str]) {
        use std::os::unix::fs::PermissionsExt;
        let hooks = d.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let mut s = String::from("#!/bin/sh\n");
        for l in out {
            s.push_str(&format!("echo '{l}'\n"));
        }
        for l in err {
            s.push_str(&format!("echo '{l}' >&2\n"));
        }
        s.push_str("exit 1\n");
        let p = hooks.join("pre-commit");
        std::fs::write(&p, s).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(d, &["config", "core.hooksPath", hooks.to_str().unwrap()]).expect("hooksPath");
    }

    /// `git log -1 --format=%B <rev>`, trimmed.
    pub fn message(d: &Path, rev: &str) -> String {
        git(d, &["log", "-1", "--format=%B", rev])
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    /// A `git` in `bin` that appends its arguments, one line per run, to
    /// `log` and then execs the real one (the first `git` on the
    /// process `PATH` outside `bin`). Put `bin` first on a session's
    /// child-env `PATH` to count the processes an operation spawns.
    /// `None` without a real git.
    pub fn counting_git(bin: &Path, log: &Path) -> Option<()> {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::var_os("PATH")?;
        let real = std::env::split_paths(&path)
            .filter(|d| d != bin)
            .map(|d| d.join("git"))
            .find(|g| g.is_file())?;
        std::fs::create_dir_all(bin).ok()?;
        let script = bin.join("git");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$*\" >> {}\nexec {} \"$@\"\n",
                super::sh_quote(&log.display().to_string()),
                super::sh_quote(&real.display().to_string()),
            ),
        )
        .ok()?;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).ok()?;
        Some(())
    }

    /// The runs a [`counting_git`] logged, one argument line each.
    pub fn git_calls(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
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

#[cfg(test)]
mod failure_tests {
    use super::testutil::{failing_pre_commit, git, repo, rt};
    use super::*;

    /// A failing `git` keeps stdout then stderr under `git <verb> failed
    /// (exit N)`; one line of output keeps the one-line shape.
    #[test]
    fn run_keeps_both_streams_in_order() {
        let Some(d) = repo("ops-fail", 1) else {
            return;
        };
        git(
            &d,
            &[
                "config",
                "alias.boom",
                "!f() { echo o1; echo o2; echo e1 >&2; exit 3; }; f",
            ],
        )
        .expect("alias");
        let rt = rt();
        let e = rt.block_on(run(&d, &argv(&["boom"]), &[])).unwrap_err();
        assert_eq!(e, "git boom failed (exit 3)\no1\no2\ne1");
        let e = rt
            .block_on(run(&d, &argv(&["checkout", "nope"]), &[]))
            .unwrap_err();
        assert!(e.starts_with("git checkout failed: error: pathspec"), "{e}");
        assert_eq!(e.lines().count(), 1, "{e}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The amend path (`ops::run`) with a pre-commit hook that prints two
    /// stdout lines and one stderr line: all three, in order, under the
    /// first line - git hands a hook's stdout to its own stderr.
    #[test]
    fn a_failing_hook_reaches_the_amend_error_whole() {
        let Some(d) = repo("ops-hook", 1) else {
            return;
        };
        failing_pre_commit(
            &d,
            &["black....Failed", "- hook id: black"],
            &["reformatted a.py"],
        );
        std::fs::write(d.join("a.py"), "x\n").unwrap();
        git(&d, &["add", "a.py"]).unwrap();
        let e = rt().block_on(commit::amend(&d, None)).unwrap_err();
        assert_eq!(
            e,
            "git commit failed (exit 1)\nblack....Failed\n- hook id: black\nreformatted a.py"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// Push with no remote: git's report runs to several lines, so the
    /// whole of it comes back (the one-line `push: ...` form is for one).
    #[test]
    fn a_push_with_no_remote_keeps_the_whole_report() {
        let Some(d) = repo("ops-push", 1) else {
            return;
        };
        let push = remote::push(&d, remote::PushMode::SetUpstream, "origin", "main");
        let e = rt().block_on(push).unwrap_err();
        assert!(e.starts_with("git push failed (exit 128)\n"), "{e}");
        assert!(e.contains("does not appear to be a git repository"), "{e}");
        assert!(e.lines().count() > 2, "{e}");
        let _ = std::fs::remove_dir_all(d);
    }
}
