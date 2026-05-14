use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use serde::Deserialize;
use tokio::process::Command;

/// One file in `git status --porcelain=v2 -z` output. `kind` is the
/// "more interesting" of the X/Y pair (used for the overall row label);
/// `xy` keeps both raw glyphs so the UI can render staged vs unstaged
/// distinctly (left glyph = index, right glyph = working tree).
#[derive(Clone, Debug)]
pub struct FileStatus {
    pub path: String,
    pub kind: StatusKind,
    /// (staged, unstaged) — each char is one of ` MADRUC?!` mirroring
    /// `git status --porcelain` conventions.
    pub xy: (char, char),
}

impl FileStatus {
    pub fn is_staged(&self) -> bool {
        !matches!(self.xy.0, ' ' | '.' | '?' | '!')
    }

    pub fn is_unstaged(&self) -> bool {
        !matches!(self.xy.1, ' ' | '.')
    }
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
    StageAll,
    UnstageAll,
    Discard(String),
    Checkout(String),
    Push,
    Pull,
    PrList,
    PrView(u64),
    /// Fetch a PR's cumulative diff via `gh pr diff <n>` and route it
    /// through `GitOutcome::Diff` so the Diff pane renders it (folding
    /// + scrolling for free). Used by `D` in the PR detail view.
    LoadPrDiff(u64),
    /// `git stash list` — refresh the stash popup's list.
    StashList,
    /// `git stash show -p stash@{idx}` — diff for the detail view.
    StashShow(usize),
    /// `git stash push -m <msg>` (msg may be empty for the default
    /// "WIP on <branch>" label). Triggered from the popup's `n` flow.
    StashPush(String),
    /// `git stash pop` — apply the most recent stash and drop it.
    /// Bound to `p` in the popup.
    StashPop,
    /// `git stash apply stash@{idx}` — apply without dropping.
    StashApply(usize),
    /// `git stash drop stash@{idx}` — delete without applying.
    StashDrop(usize),
    /// Pipe `patch` to `git apply --cached` (and `--reverse` when
    /// `reverse` is true). Used by hunk-level staging from the
    /// Diff pane: `s` stages forward, `u` unstages.
    ApplyPatch { patch: String, reverse: bool },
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
    PrList(Vec<Pr>),
    PrDetail(PrDetail),
    StashList(Vec<Stash>),
}

/// One row in `git stash list`. The format we parse is:
///
/// ```text
/// stash@{0}: WIP on main: abc1234 some commit subject
/// stash@{1}: On feature/x: my custom message
/// ```
#[derive(Clone, Debug)]
pub struct Stash {
    /// Zero-based index — matches `stash@{idx}` and the position in
    /// `git stash list`'s output.
    pub idx: usize,
    /// Branch name from the entry's "WIP on <branch>" / "On <branch>"
    /// prefix. Empty if parsing failed (shows as `?` in the UI).
    pub branch: String,
    /// Free-form label after the second `:`. Either the commit
    /// subject (for WIP stashes) or the user's `-m <msg>`.
    pub message: String,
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
        let (kind, path, xy) = match lead {
            '?' => (StatusKind::Untracked, s[2..].to_string(), ('?', '?')),
            '!' => (StatusKind::Ignored, s[2..].to_string(), ('!', '!')),
            'u' => {
                let path = s.split_whitespace().last().unwrap_or("").to_string();
                let xy = parse_xy(&s[2..4]);
                (StatusKind::Conflict, path, xy)
            }
            '1' => {
                // 1 XY <sub> <mH> <mI> <mW> <hH> <hI> <path>
                let path = s.splitn(9, ' ').nth(8).unwrap_or("").to_string();
                let xy_str = &s[2..4];
                (status_from_xy(xy_str), path, parse_xy(xy_str))
            }
            '2' => {
                // 2 XY <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\t<orig>
                let xy_str = &s[2..4];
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
                (StatusKind::Renamed, path, parse_xy(xy_str))
            }
            _ => (StatusKind::Other, s.into_owned(), (' ', ' ')),
        };
        out.push(FileStatus { path, kind, xy });
    }
    out
}

fn parse_xy(s: &str) -> (char, char) {
    let bytes = s.as_bytes();
    let x = bytes.first().copied().unwrap_or(b' ') as char;
    let y = bytes.get(1).copied().unwrap_or(b' ') as char;
    // Porcelain v2 uses '.' for "unmodified"; UI treats it like a blank.
    let norm = |c: char| if c == '.' { ' ' } else { c };
    (norm(x), norm(y))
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

pub async fn stage_all(repo: PathBuf) -> Result<String, String> {
    run_git(&repo, &["add", "-A"]).await?;
    Ok("staged all".to_string())
}

pub async fn unstage_all(repo: PathBuf) -> Result<String, String> {
    if run_git(&repo, &["restore", "--staged", "."]).await.is_err() {
        run_git(&repo, &["reset", "HEAD"]).await?;
    }
    Ok("unstaged all".to_string())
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

// ---- PR support (via the `gh` CLI) ----------------------------------

/// One row in `gh pr list`. The `gh` JSON output uses these exact field
/// names, so the deserialize derive maps them straight in.
#[derive(Clone, Debug, Deserialize)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    #[serde(rename = "headRefName", default)]
    pub head_ref: String,
    #[serde(default)]
    pub author: PrAuthor,
    #[serde(default)]
    pub state: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PrAuthor {
    #[serde(default)]
    pub login: String,
}

/// Detail for a single PR (title, body, recent comments). Used by the
/// detail view in the PR popup.
#[derive(Clone, Debug, Deserialize)]
pub struct PrDetail {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub state: String,
    #[serde(rename = "headRefName", default)]
    pub head_ref: String,
    #[serde(default)]
    pub author: PrAuthor,
    #[serde(default)]
    pub comments: Vec<PrComment>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PrComment {
    #[serde(default)]
    pub author: PrAuthor,
    #[serde(default)]
    pub body: String,
}

/// `gh pr list` for the current repo. Open PRs only — closed/merged
/// PRs aren't actionable from the UI today.
pub async fn pr_list(repo: PathBuf) -> Result<Vec<Pr>, String> {
    let out = Command::new("gh")
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--json",
            "number,title,headRefName,author,state",
            "--limit",
            "50",
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh: {e} (is gh installed and on $PATH?)"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice::<Vec<Pr>>(&out.stdout).map_err(|e| format!("parse gh json: {e}"))
}

/// `gh pr view <n>` for one PR.
pub async fn pr_view(repo: PathBuf, number: u64) -> Result<PrDetail, String> {
    let out = Command::new("gh")
        .args([
            "pr",
            "view",
            &number.to_string(),
            "--json",
            "number,title,body,state,headRefName,author,comments",
        ])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr view failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice::<PrDetail>(&out.stdout).map_err(|e| format!("parse gh json: {e}"))
}

/// Async wrapper around `gh pr diff <n>`. Returns the cumulative diff
/// text for the PR (same as GitHub's "Files changed" tab). Used by the
/// `D` keybind in the PR popup to route the PR's diff through the
/// existing Diff pane (which gives us folding + colored rendering for
/// free).
pub async fn pr_diff(repo: PathBuf, number: u64) -> Result<String, String> {
    let out = Command::new("gh")
        .args(["pr", "diff", &number.to_string()])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn gh pr diff: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Synchronous `gh pr review <n> --approve --body-file <file>`. Called
/// from `after_resume` once the user has written the body via $EDITOR.
pub fn pr_review_approve_with_file(
    repo: &PathBuf,
    number: u64,
    body_file: &PathBuf,
) -> Result<String, String> {
    let out = std::process::Command::new("gh")
        .args(["pr", "review", &number.to_string(), "--approve", "--body-file"])
        .arg(body_file)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn gh review: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr review failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!("PR #{number}: approved"))
}

/// Synchronous `gh pr create --title <t> --body-file <file>`. Returns
/// the URL of the created PR (gh prints it on stdout).
///
/// `head_branch` → `--head` so gh doesn't re-prompt; defaults to the
/// current branch when omitted. `base_branch` → `--base` so the PR
/// targets the right branch; when omitted, gh picks the repo's default
/// branch (usually `main`).
pub fn pr_create_with_file(
    repo: &PathBuf,
    title: &str,
    body_file: &PathBuf,
    head_branch: Option<&str>,
    base_branch: Option<&str>,
) -> Result<String, String> {
    let mut cmd = std::process::Command::new("gh");
    cmd.args(["pr", "create", "--title", title, "--body-file"]);
    cmd.arg(body_file);
    if let Some(head) = head_branch {
        cmd.args(["--head", head]);
    }
    if let Some(base) = base_branch {
        cmd.args(["--base", base]);
    }
    let out = cmd
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn gh create: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr create failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let url = stdout
        .lines()
        .rev()
        .find(|l| l.starts_with("http"))
        .unwrap_or_else(|| stdout.trim())
        .trim();
    Ok(format!("PR created: {url}"))
}

/// Best-effort lookup of the repo's default base branch — usually the
/// thing PRs target. Reads `git symbolic-ref --short refs/remotes/origin/HEAD`
/// (cheap, no network) and strips the `origin/` prefix. Returns `None`
/// if the remote isn't set up or the symbolic ref is missing — caller
/// should fall back to a sensible default like `main`.
pub fn detect_default_base(repo: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    s.strip_prefix("origin/").map(|x| x.to_string())
}

/// Synchronous `gh pr comment <n> --body-file <file>`.
pub fn pr_comment_with_file(
    repo: &PathBuf,
    number: u64,
    body_file: &PathBuf,
) -> Result<String, String> {
    let out = std::process::Command::new("gh")
        .args(["pr", "comment", &number.to_string(), "--body-file"])
        .arg(body_file)
        .current_dir(repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn gh comment: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr comment failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!("PR #{number}: commented"))
}

// ---- stash --------------------------------------------------------

/// Parse one line of `git stash list`. Format:
///
/// ```text
/// stash@{N}: WIP on <branch>: <subject>
/// stash@{N}: On <branch>: <user-message>
/// ```
///
/// Returns None on any deviation rather than guessing — the result
/// just won't show up in the popup.
pub fn parse_stash_line(line: &str) -> Option<Stash> {
    // `stash@{N}: …`
    let (head, rest) = line.split_once(": ")?;
    let idx_part = head.strip_prefix("stash@{")?.strip_suffix('}')?;
    let idx: usize = idx_part.parse().ok()?;
    // `WIP on <branch>: <subject>` or `On <branch>: <msg>`
    let (branch_part, message_part) = rest.split_once(": ")?;
    let branch = branch_part
        .strip_prefix("WIP on ")
        .or_else(|| branch_part.strip_prefix("On "))
        .unwrap_or(branch_part)
        .to_string();
    Some(Stash {
        idx,
        branch,
        message: message_part.to_string(),
    })
}

pub async fn stash_list(repo: PathBuf) -> Result<Vec<Stash>, String> {
    let out = Command::new("git")
        .args(["stash", "list"])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash list: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().filter_map(parse_stash_line).collect())
}

pub async fn stash_show(repo: PathBuf, idx: usize) -> Result<String, String> {
    let r = format!("stash@{{{idx}}}");
    let out = Command::new("git")
        .args(["stash", "show", "-p", "--no-color", &r])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash show: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash show {r} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn stash_push(repo: PathBuf, msg: String) -> Result<String, String> {
    // `git stash push` (no -m) uses the auto "WIP on <branch>" label.
    // With -m it uses the supplied message. Mirror that behaviour.
    let mut cmd = Command::new("git");
    cmd.arg("stash").arg("push");
    if !msg.trim().is_empty() {
        cmd.arg("-m").arg(&msg);
    }
    let out = cmd
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash push: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let out_s = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "git stash push failed: {}",
            if err.trim().is_empty() {
                out_s.trim().to_string()
            } else {
                err.trim().to_string()
            }
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(stdout
        .lines()
        .next()
        .map(|l| format!("stash: {}", l.trim()))
        .unwrap_or_else(|| "stash: pushed".to_string()))
}

pub async fn stash_pop(repo: PathBuf) -> Result<String, String> {
    let out = Command::new("git")
        .args(["stash", "pop"])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash pop: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash pop failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok("stash: popped".to_string())
}

pub async fn stash_apply(repo: PathBuf, idx: usize) -> Result<String, String> {
    let r = format!("stash@{{{idx}}}");
    let out = Command::new("git")
        .args(["stash", "apply", &r])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash apply: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash apply {r} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!("stash: applied {r}"))
}

/// Pipe `patch` to `git apply --cached` to stage just the hunks the
/// patch contains. With `reverse=true`, undoes a staged hunk
/// (`git apply --cached --reverse`). Used by hunk-level staging
/// from the Diff pane. The patch must include the `diff --git` +
/// `---` / `+++` header so git knows which file it targets.
pub async fn apply_patch_cached(
    repo: PathBuf,
    patch: String,
    reverse: bool,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut args: Vec<&str> = vec!["apply", "--cached", "--whitespace=nowarn"];
    if reverse {
        args.push("--reverse");
    }
    // `git apply` reads the patch from stdin when no file is given.
    let mut child = Command::new("git")
        .args(&args)
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn git apply: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch.as_bytes())
            .await
            .map_err(|e| format!("write patch: {e}"))?;
        // Drop stdin to signal EOF; git apply waits for it.
        drop(stdin);
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("git apply wait: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let so = String::from_utf8_lossy(&out.stdout);
        let detail = if err.trim().is_empty() {
            so.trim().to_string()
        } else {
            err.trim().to_string()
        };
        return Err(format!(
            "git apply{} failed: {}",
            if reverse { " --reverse" } else { "" },
            detail
        ));
    }
    Ok(if reverse {
        "hunk unstaged".into()
    } else {
        "hunk staged".into()
    })
}

pub async fn stash_drop(repo: PathBuf, idx: usize) -> Result<String, String> {
    let r = format!("stash@{{{idx}}}");
    let out = Command::new("git")
        .args(["stash", "drop", &r])
        .current_dir(&repo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("spawn git stash drop: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git stash drop {r} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!("stash: dropped {r}"))
}

#[cfg(test)]
mod stash_tests {
    use super::*;

    #[test]
    fn parse_wip_line() {
        let s = parse_stash_line(
            "stash@{0}: WIP on main: abc1234 some commit subject",
        )
        .unwrap();
        assert_eq!(s.idx, 0);
        assert_eq!(s.branch, "main");
        assert_eq!(s.message, "abc1234 some commit subject");
    }

    #[test]
    fn parse_user_msg_line() {
        let s = parse_stash_line(
            "stash@{3}: On feature/x: my custom note",
        )
        .unwrap();
        assert_eq!(s.idx, 3);
        assert_eq!(s.branch, "feature/x");
        assert_eq!(s.message, "my custom note");
    }

    #[test]
    fn parse_garbage_returns_none() {
        assert!(parse_stash_line("not a stash line").is_none());
        assert!(parse_stash_line("stash@{X}: ...").is_none());
    }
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
