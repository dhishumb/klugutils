use std::{path::PathBuf, process::Stdio};

use tokio::process::Command;

/// One file in `git status --porcelain=v2 -z` output. We collapse the
/// staged / unstaged byte pair into a `StatusKind` for v0; richer state
/// (rename, copy, conflict) can land later when we wire staging.
#[derive(Clone, Debug)]
pub struct FileStatus {
    pub path: String,
    pub kind: StatusKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflict,
    Other,
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub current: bool,
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub sha_short: String,
    pub subject: String,
    pub author: String,
    pub date: String,
}

/// One async git task the Git tab dispatches to the runtime. The result
/// comes back via [`GitOutcome`] on the tab's channel.
#[derive(Clone, Debug)]
pub enum GitOp {
    Refresh,
    LoadDiff { path: String, staged: bool },
    LoadShow { sha: String },
    Stage(String),
    Unstage(String),
    Discard(String),
    Checkout(String),
    Push,
    Pull,
}

#[derive(Debug)]
pub enum GitOutcome {
    Refreshed {
        branches: Vec<Branch>,
        status: Vec<FileStatus>,
        commits: Vec<Commit>,
    },
    Diff {
        label: String,
        body: String,
    },
    /// Generic success message from a write op (stage/commit/push/etc).
    /// The Git tab follows up with a Refresh.
    Done(String),
    Error(String),
}

/// Run `git status --porcelain=v2 -z` and return one `FileStatus` per
/// changed entry. Returns Err on spawn / non-zero / decode failure.
pub async fn status(repo: PathBuf) -> Result<Vec<FileStatus>, String> {
    let out = Command::new("git")
        .args(["status", "--porcelain=v2", "-z", "--untracked-files=all"])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git status failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_status_z(&out.stdout))
}

fn parse_status_z(bytes: &[u8]) -> Vec<FileStatus> {
    let mut out = Vec::new();
    // porcelain=v2 -z: records separated by NUL. Records starting with '1'
    // are tracked changes; '2' renames/copies; 'u' unmerged; '?' untracked;
    // '!' ignored. Path is the last whitespace-separated field on the record.
    let mut i = 0;
    while i < bytes.len() {
        let end = bytes[i..]
            .iter()
            .position(|b| *b == 0)
            .map(|p| i + p)
            .unwrap_or(bytes.len());
        let record = &bytes[i..end];
        i = end + 1;
        if record.is_empty() {
            continue;
        }
        let s = String::from_utf8_lossy(record);
        let lead = record[0] as char;
        let (kind, path) = match lead {
            '?' => (StatusKind::Untracked, s[2..].to_string()),
            '!' => (StatusKind::Ignored, s[2..].to_string()),
            'u' => {
                let path = s.split_whitespace().last().unwrap_or("").to_string();
                (StatusKind::Conflict, path)
            }
            '1' => {
                // 1 XY <sub> <mH> <mI> <mW> <hH> <hI> <path>
                let path = s.splitn(9, ' ').nth(8).unwrap_or("").to_string();
                let xy = &s[2..4];
                (status_from_xy(xy), path)
            }
            '2' => {
                // 2 XY <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\t<orig>
                let payload = s.splitn(10, ' ').nth(9).unwrap_or("");
                let path = payload.split('\t').next().unwrap_or("").to_string();
                // The renamed-from path is the next NUL-terminated record;
                // skip it so it doesn't show up as its own row.
                let next_end = bytes[i..]
                    .iter()
                    .position(|b| *b == 0)
                    .map(|p| i + p)
                    .unwrap_or(bytes.len());
                i = next_end + 1;
                (StatusKind::Renamed, path)
            }
            _ => (StatusKind::Other, s.into_owned()),
        };
        out.push(FileStatus { path, kind });
    }
    out
}

fn status_from_xy(xy: &str) -> StatusKind {
    let bytes = xy.as_bytes();
    let x = bytes.first().copied().unwrap_or(b' ') as char;
    let y = bytes.get(1).copied().unwrap_or(b' ') as char;
    // Prefer the "more interesting" status: any non-space wins.
    let pick = if x != '.' && x != ' ' { x } else { y };
    match pick {
        'M' => StatusKind::Modified,
        'A' => StatusKind::Added,
        'D' => StatusKind::Deleted,
        'R' => StatusKind::Renamed,
        'U' => StatusKind::Conflict,
        _ => StatusKind::Other,
    }
}

pub async fn branches(repo: PathBuf) -> Result<Vec<Branch>, String> {
    let out = Command::new("git")
        .args([
            "for-each-ref",
            "--format=%(HEAD) %(refname:short)",
            "refs/heads",
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git branches failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(2, ' ');
            let head = parts.next()?;
            let name = parts.next()?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            Some(Branch {
                name,
                current: head.trim() == "*",
            })
        })
        .collect())
}

pub async fn log(repo: PathBuf, n: usize) -> Result<Vec<Commit>, String> {
    let out = Command::new("git")
        .args([
            "log",
            "--no-merges",
            "--date=short",
            &format!("-n{n}"),
            "--pretty=format:%h\x1f%s\x1f%an\x1f%ad",
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git log failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\x1f');
            Some(Commit {
                sha_short: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
            })
        })
        .collect())
}

pub async fn diff_file(repo: PathBuf, path: String, staged: bool) -> Result<String, String> {
    let mut args: Vec<&str> = vec!["diff", "--no-color"];
    if staged {
        args.push("--staged");
    }
    let pathstr = path.clone();
    args.push("--");
    args.push(&pathstr);
    let out = Command::new("git")
        .args(&args)
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn show(repo: PathBuf, sha: String) -> Result<String, String> {
    let out = Command::new("git")
        .args(["show", "--no-color", &sha])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git show failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Generic helper: run `git <args...>` in `repo` and return stdout on
/// success, formatted error on failure. Used by the v1 write ops.
async fn run_git(repo: &PathBuf, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn stage(repo: PathBuf, path: String) -> Result<String, String> {
    run_git(&repo, &["add", "--", &path]).await?;
    Ok(format!("staged {path}"))
}

pub async fn unstage(repo: PathBuf, path: String) -> Result<String, String> {
    // `git restore --staged` works on >=2.23; fall back to `reset HEAD` for
    // older installs.
    if run_git(&repo, &["restore", "--staged", "--", &path]).await.is_err() {
        run_git(&repo, &["reset", "HEAD", "--", &path]).await?;
    }
    Ok(format!("unstaged {path}"))
}

pub async fn discard(repo: PathBuf, path: String) -> Result<String, String> {
    // For tracked files: restore from index/HEAD.
    // For untracked files: rm them.
    let abs = repo.join(&path);
    if abs.exists() {
        // Try restore first (works for tracked changes). If git says the
        // path isn't tracked, fall back to plain remove.
        if run_git(&repo, &["restore", "--", &path]).await.is_err() {
            // Untracked — remove the file outright.
            std::fs::remove_file(&abs).map_err(|e| format!("rm {}: {e}", path))?;
        }
    }
    Ok(format!("discarded {path}"))
}

pub async fn checkout(repo: PathBuf, branch: String) -> Result<String, String> {
    run_git(&repo, &["checkout", &branch]).await?;
    Ok(format!("checked out {branch}"))
}

pub async fn push(repo: PathBuf) -> Result<String, String> {
    let out = run_git(&repo, &["push"]).await?;
    let line = out.lines().last().unwrap_or("pushed");
    Ok(format!("push: {line}"))
}

pub async fn pull(repo: PathBuf) -> Result<String, String> {
    let out = run_git(&repo, &["pull", "--ff-only"]).await?;
    let line = out.lines().last().unwrap_or("pulled");
    Ok(format!("pull: {line}"))
}

/// Synchronous commit (used from `after_resume` once the user has saved
/// the COMMIT_EDITMSG file via $EDITOR). Returns the formatted result.
pub fn commit_with_message(repo: &PathBuf, msg_path: &PathBuf) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .args(["commit", "-F"])
        .arg(msg_path)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn git commit: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git commit failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .find(|l| l.contains("master") || l.contains("main") || l.contains("] "))
        .unwrap_or_else(|| stdout.lines().next().unwrap_or("committed"));
    Ok(format!("commit: {}", line.trim()))
}
