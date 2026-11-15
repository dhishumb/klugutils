//! PR review writes through `gh`: request changes / comment / approve
//! reviews, new inline comments (single or batched into one review),
//! thread resolve / unresolve, open in the browser, and the ship
//! pipeline's `gh pr create`. Pure argv builders (unit-tested) plus
//! [`run_gh`], which goes through `cmd::spawn_cmd` so the session's
//! child env applies. Endpoints use gh's `{owner}` / `{repo}`
//! placeholders, so no `gh repo view` round trip is needed. Also the
//! PR-to-be's range ([`pr_range`]), which a new PR is reviewed from.

use std::{collections::HashMap, path::Path, process::Stdio};

use super::argv;
use crate::git::cmd::spawn_cmd;

/// Which side of the diff a comment sits on (GitHub's `side`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// `LEFT` / `RIGHT`, as the API spells it.
    pub fn api(self) -> &'static str {
        match self {
            Side::Left => "LEFT",
            Side::Right => "RIGHT",
        }
    }
}

/// Where an inline comment goes: `path`, the last line (1-based, on
/// `side`) and, for a multi-line comment, its first line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub start: Option<(Side, u32)>,
}

impl Anchor {
    /// `path:12` or `path:10-12`, for titles and messages.
    pub fn label(&self) -> String {
        match self.start {
            Some((_, s)) => format!("{}:{s}-{}", self.path, self.line),
            None => format!("{}:{}", self.path, self.line),
        }
    }
}

/// A review's verdict: `A` / `R` / `C` in the review view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewEvent {
    /// The `gh pr review` flag.
    pub fn flag(self) -> &'static str {
        match self {
            ReviewEvent::Approve => "--approve",
            ReviewEvent::RequestChanges => "--request-changes",
            ReviewEvent::Comment => "--comment",
        }
    }

    /// The REST `event`.
    pub fn api(self) -> &'static str {
        match self {
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            ReviewEvent::Comment => "COMMENT",
        }
    }

    /// `approve` / `request changes` / `comment`.
    pub fn label(self) -> &'static str {
        match self {
            ReviewEvent::Approve => "approve",
            ReviewEvent::RequestChanges => "request changes",
            ReviewEvent::Comment => "comment",
        }
    }
}

/// A comment waiting in the draft review (`c` / `s` without `send: now`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftComment {
    pub anchor: Anchor,
    pub body: String,
}

/// `gh pr review <n> --approve|--request-changes|--comment --body-file <f>`.
pub fn review_argv(number: u64, event: ReviewEvent, body_file: &Path) -> Vec<String> {
    vec![
        "pr".into(),
        "review".into(),
        number.to_string(),
        event.flag().into(),
        "--body-file".into(),
        body_file.display().to_string(),
    ]
}

/// One inline comment posted on its own:
/// `gh api -X POST repos/{owner}/{repo}/pulls/<n>/comments -f body= -f
/// path= -F line= -f side= -f commit_id= [-F start_line= -f start_side=]`.
pub fn comment_argv(number: u64, anchor: &Anchor, body: &str, commit_id: &str) -> Vec<String> {
    let mut a = argv(&[
        "api",
        "-X",
        "POST",
        &format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments"),
        "-f",
        &format!("body={body}"),
        "-f",
        &format!("path={}", anchor.path),
        "-F",
        &format!("line={}", anchor.line),
        "-f",
        &format!("side={}", anchor.side.api()),
        "-f",
        &format!("commit_id={commit_id}"),
    ]);
    if let Some((side, line)) = anchor.start {
        a.extend(argv(&[
            "-F",
            &format!("start_line={line}"),
            "-f",
            &format!("start_side={}", side.api()),
        ]));
    }
    a
}

/// The JSON body of a review that carries the draft comments.
pub fn review_payload(
    commit_id: &str,
    event: ReviewEvent,
    body: &str,
    drafts: &[DraftComment],
) -> serde_json::Value {
    let comments: Vec<serde_json::Value> = drafts
        .iter()
        .map(|d| {
            let mut c = serde_json::json!({
                "path": d.anchor.path,
                "line": d.anchor.line,
                "side": d.anchor.side.api(),
                "body": d.body,
            });
            if let Some((side, line)) = d.anchor.start {
                c["start_line"] = line.into();
                c["start_side"] = side.api().into();
            }
            c
        })
        .collect();
    serde_json::json!({
        "commit_id": commit_id,
        "event": event.api(),
        "body": body,
        "comments": comments,
    })
}

/// `gh api -X POST repos/{owner}/{repo}/pulls/<n>/reviews --input <f>`
/// (`f` holds [`review_payload`]).
pub fn submit_argv(number: u64, input: &Path) -> Vec<String> {
    argv(&[
        "api",
        "-X",
        "POST",
        &format!("repos/{{owner}}/{{repo}}/pulls/{number}/reviews"),
        "--input",
        &input.display().to_string(),
    ])
}

const RESOLVE: &str = "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { thread { id isResolved } } }";
const UNRESOLVE: &str = "mutation($id: ID!) { unresolveReviewThread(input: {threadId: $id}) { thread { id isResolved } } }";
const THREADS: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviewThreads(first: 100) { nodes { id isResolved comments(first: 1) { nodes { databaseId } } } } } } }";

/// `gh api graphql` resolving (or, `resolve` false, unresolving) a thread.
pub fn resolve_argv(thread_id: &str, resolve: bool) -> Vec<String> {
    argv(&[
        "api",
        "graphql",
        "-f",
        &format!("query={}", if resolve { RESOLVE } else { UNRESOLVE }),
        "-f",
        &format!("id={thread_id}"),
    ])
}

/// `gh api graphql` listing a PR's review threads (id, resolved, the
/// first comment's REST id).
pub fn threads_argv(number: u64) -> Vec<String> {
    argv(&[
        "api",
        "graphql",
        "-f",
        &format!("query={THREADS}"),
        "-F",
        "owner={owner}",
        "-F",
        "name={repo}",
        "-F",
        &format!("number={number}"),
    ])
}

/// Thread states from [`threads_argv`]'s answer: first comment id ->
/// (thread id, resolved).
pub fn parse_thread_states(json: &str) -> Result<HashMap<u64, (String, bool)>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("parse review threads: {e}"))?;
    let nodes = v
        .pointer("/data/repository/pullRequest/reviewThreads/nodes")
        .and_then(|n| n.as_array())
        .ok_or_else(|| "review threads: unexpected answer".to_string())?;
    let mut out = HashMap::new();
    for n in nodes {
        let (Some(id), Some(root)) = (
            n.get("id").and_then(|x| x.as_str()),
            n.pointer("/comments/nodes/0/databaseId")
                .and_then(|x| x.as_u64()),
        ) else {
            continue;
        };
        let resolved = n
            .get("isResolved")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        out.insert(root, (id.to_string(), resolved));
    }
    Ok(out)
}

/// `gh pr view <n> --web`.
pub fn browse_argv(number: u64) -> Vec<String> {
    argv(&["pr", "view", &number.to_string(), "--web"])
}

/// `gh pr create --title <t> --body-file <f> --head <h> --base <b>`.
pub fn create_argv(title: &str, body_file: &Path, head: &str, base: &str) -> Vec<String> {
    argv(&[
        "pr",
        "create",
        "--title",
        title,
        "--body-file",
        &body_file.display().to_string(),
        "--head",
        head,
        "--base",
        base,
    ])
}

/// The PR URL in `gh pr create`'s output: its last line that is a
/// `https://` URL (gh may warn on the lines before it).
pub fn created_url(out: &str) -> Option<String> {
    out.lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("https://") && !l.contains(char::is_whitespace))
        .map(str::to_string)
}

/// The PR number at the end of a `.../pull/<n>` URL.
pub fn created_number(url: &str) -> Option<u64> {
    let (_, n) = url.trim_end_matches('/').rsplit_once("/pull/")?;
    n.parse().ok()
}

/// The status line after `gh pr create` printed `out`: the URL and how
/// its copy went (`None`: no URL in `out`, nothing copied).
pub fn created_message(out: &str, copied: Option<(&str, &Result<(), String>)>) -> String {
    let Some((url, copy)) = copied else {
        return format!("PR created: {}", out.trim());
    };
    let what = match created_number(url) {
        Some(n) => format!("PR #{n} created"),
        None => "PR created".to_string(),
    };
    match copy {
        Ok(()) => format!("{what}: {url} (copied)"),
        Err(e) => {
            let e = e.strip_prefix("clipboard: ").unwrap_or(e);
            format!("{what}: {url} (copy failed: {e})")
        }
    }
}

/// `c` in the PRs pane: `gh pr checkout <n>`.
pub fn checkout_argv(number: u64) -> Vec<String> {
    vec!["pr".into(), "checkout".into(), number.to_string()]
}

/// How `m` in the PRs pane merges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    /// The popup's order.
    pub const ALL: [MergeMethod; 3] =
        [MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase];

    /// The popup's label.
    pub fn label(self) -> &'static str {
        match self {
            MergeMethod::Merge => "merge (a merge commit)",
            MergeMethod::Squash => "squash (one commit)",
            MergeMethod::Rebase => "rebase (the commits on top)",
        }
    }

    /// The `gh pr merge` flag.
    pub fn flag(self) -> &'static str {
        match self {
            MergeMethod::Merge => "--merge",
            MergeMethod::Squash => "--squash",
            MergeMethod::Rebase => "--rebase",
        }
    }

    /// The method a popup label names (merge for anything else).
    pub fn from_label(label: &str) -> MergeMethod {
        MergeMethod::ALL
            .into_iter()
            .find(|m| m.label() == label)
            .unwrap_or(MergeMethod::Merge)
    }
}

/// `gh pr merge <n> --merge|--squash|--rebase`.
pub fn merge_argv(number: u64, method: MergeMethod) -> Vec<String> {
    vec![
        "pr".into(),
        "merge".into(),
        number.to_string(),
        method.flag().into(),
    ]
}

/// What a new PR would carry: the current branch against its base,
/// resolved on the worker for `n` (the review opens on it, `p` writes it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrRange {
    /// The branch the PR merges into (`main`).
    pub base_branch: String,
    /// What the range is measured from: `origin/<base>` when it exists.
    pub base_ref: String,
    pub merge_base: String,
    pub head_sha: String,
    pub head_branch: String,
    /// `abc1234 subject`, oldest first.
    pub commits: Vec<String>,
    /// The last line of `git diff --stat` (`2 files changed, ...`).
    pub stat: String,
}

/// `git symbolic-ref --short refs/remotes/origin/HEAD` (the default base).
pub fn default_base_argv() -> Vec<String> {
    argv(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
}

/// `git fetch -q origin <base>` (best effort, before measuring).
pub fn fetch_base_argv(base: &str) -> Vec<String> {
    argv(&["fetch", "-q", "origin", base])
}

/// `git rev-parse --verify --quiet <rev>`: whether `rev` exists.
pub fn verify_ref_argv(rev: &str) -> Vec<String> {
    argv(&["rev-parse", "--verify", "--quiet", rev])
}

/// `git merge-base <base_ref> HEAD`.
pub fn merge_base_argv(base_ref: &str) -> Vec<String> {
    argv(&["merge-base", base_ref, "HEAD"])
}

/// `git rev-parse HEAD`.
pub fn head_sha_argv() -> Vec<String> {
    argv(&["rev-parse", "HEAD"])
}

/// `git rev-parse --abbrev-ref HEAD` (`HEAD` when detached).
pub fn head_branch_argv() -> Vec<String> {
    argv(&["rev-parse", "--abbrev-ref", "HEAD"])
}

/// `git log --reverse --no-merges --format=%h %s <merge_base>..<head>`:
/// the PR's commits, oldest first, without merge commits (a merge of the
/// base into the branch is not the PR's work). The review and the PR
/// description's prompt (`pr_draft`) both list these.
pub fn range_log_argv(merge_base: &str, head: &str) -> Vec<String> {
    argv(&[
        "log",
        "--reverse",
        "--no-merges",
        "--format=%h %s",
        &format!("{merge_base}..{head}"),
    ])
}

/// `git diff --stat <merge_base>..HEAD`.
pub fn range_stat_argv(merge_base: &str) -> Vec<String> {
    argv(&["diff", "--stat", &format!("{merge_base}..HEAD")])
}

/// The PR's base branch from [`default_base_argv`]'s answer, else `main`.
pub fn base_branch_of(symbolic_ref: Option<&str>) -> String {
    symbolic_ref
        .map(str::trim)
        .and_then(|s| s.strip_prefix("origin/"))
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string()
}

/// How long the best-effort base fetch may take before the range is
/// measured against what is already local.
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Resolve the PR-to-be of `repo`'s current branch: base, merge base,
/// head, the commits over the base and the diff stat. The base fetch is
/// best effort (offline works, it never prompts); a detached HEAD or a
/// branch with nothing over its base is an error.
pub async fn pr_range(repo: &Path) -> Result<PrRange, String> {
    let head_branch = super::run(repo, &head_branch_argv(), &[])
        .await
        .map_err(|e| format!("PR: {e}"))?
        .trim()
        .to_string();
    if head_branch == "HEAD" {
        return Err("PR: HEAD is detached - check out a branch first".into());
    }
    let symbolic = super::run(repo, &default_base_argv(), &[]).await.ok();
    let base_branch = base_branch_of(symbolic.as_deref());
    let no_prompt = [("GIT_TERMINAL_PROMPT".to_string(), "0".to_string())];
    let _ = tokio::time::timeout(
        FETCH_TIMEOUT,
        super::run_raw(repo, &fetch_base_argv(&base_branch), &no_prompt),
    )
    .await;
    let remote = format!("origin/{base_branch}");
    let base_ref = if super::run(repo, &verify_ref_argv(&remote), &[])
        .await
        .is_ok()
    {
        remote
    } else {
        base_branch.clone()
    };
    let merge_base = super::run(repo, &merge_base_argv(&base_ref), &[])
        .await
        .map_err(|_| format!("PR: no merge base between {base_ref} and {head_branch}"))?
        .trim()
        .to_string();
    let head_sha = super::run(repo, &head_sha_argv(), &[])
        .await
        .map_err(|e| format!("PR: {e}"))?
        .trim()
        .to_string();
    let commits: Vec<String> = super::run(repo, &range_log_argv(&merge_base, &head_sha), &[])
        .await
        .map_err(|e| format!("PR: {e}"))?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    if commits.is_empty() {
        return Err(format!(
            "PR: nothing to create - {head_branch} has no commits over {base_ref}"
        ));
    }
    let stat = super::run(repo, &range_stat_argv(&merge_base), &[])
        .await
        .map(|s| super::last_line(&s, "", ""))
        .unwrap_or_default();
    Ok(PrRange {
        base_branch,
        base_ref,
        merge_base,
        head_sha,
        head_branch,
        commits,
        stat,
    })
}

/// Run `<program> <args>` in `repo` (the session's child env applied):
/// stdout on success, `gh <verb>: <stderr>` verbatim otherwise.
pub async fn run_gh(program: &str, repo: &Path, args: &[String]) -> Result<String, String> {
    let out = spawn_cmd(program)
        .args(args)
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(60), out)
        .await
        .map_err(|_| "gh: timed out after 60s".to_string())?
        .map_err(|e| format!("spawn {program}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let detail = if err.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            err.trim().to_string()
        };
        let verb = args.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
        return Err(format!("gh {verb}: {detail}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn anchor(start: Option<(Side, u32)>) -> Anchor {
        Anchor {
            path: "src/a.rs".into(),
            side: Side::Right,
            line: 12,
            start,
        }
    }

    #[test]
    fn review_argv_per_event() {
        let f = PathBuf::from("/r/.git/B.md");
        assert_eq!(
            review_argv(7, ReviewEvent::RequestChanges, &f),
            [
                "pr",
                "review",
                "7",
                "--request-changes",
                "--body-file",
                "/r/.git/B.md"
            ]
        );
        assert_eq!(review_argv(7, ReviewEvent::Comment, &f)[3], "--comment");
        assert_eq!(review_argv(7, ReviewEvent::Approve, &f)[3], "--approve");
    }

    #[test]
    fn a_line_comment_names_path_line_side_and_commit() {
        let a = comment_argv(7, &anchor(None), "nit", "abc123");
        assert_eq!(
            a,
            [
                "api",
                "-X",
                "POST",
                "repos/{owner}/{repo}/pulls/7/comments",
                "-f",
                "body=nit",
                "-f",
                "path=src/a.rs",
                "-F",
                "line=12",
                "-f",
                "side=RIGHT",
                "-f",
                "commit_id=abc123",
            ]
        );
    }

    #[test]
    fn a_selection_comment_adds_start_line_and_side() {
        let a = comment_argv(7, &anchor(Some((Side::Right, 10))), "x", "abc");
        let tail: Vec<&str> = a.iter().rev().take(4).rev().map(String::as_str).collect();
        assert_eq!(tail, ["-F", "start_line=10", "-f", "start_side=RIGHT"]);
    }

    #[test]
    fn the_review_payload_carries_every_draft_and_the_event() {
        let drafts = vec![
            DraftComment {
                anchor: anchor(None),
                body: "one".into(),
            },
            DraftComment {
                anchor: Anchor {
                    path: "b.rs".into(),
                    side: Side::Left,
                    line: 3,
                    start: Some((Side::Left, 1)),
                },
                body: "two".into(),
            },
        ];
        let v = review_payload("sha1", ReviewEvent::RequestChanges, "fix", &drafts);
        assert_eq!(v["event"], "REQUEST_CHANGES");
        assert_eq!(v["commit_id"], "sha1");
        assert_eq!(v["body"], "fix");
        assert_eq!(v["comments"].as_array().unwrap().len(), 2);
        assert_eq!(v["comments"][0]["line"], 12);
        assert_eq!(v["comments"][0]["side"], "RIGHT");
        assert!(v["comments"][0].get("start_line").is_none());
        assert_eq!(v["comments"][1]["start_line"], 1);
        assert_eq!(v["comments"][1]["side"], "LEFT");
        assert_eq!(
            submit_argv(9, Path::new("/t/r.json")),
            [
                "api",
                "-X",
                "POST",
                "repos/{owner}/{repo}/pulls/9/reviews",
                "--input",
                "/t/r.json"
            ]
        );
    }

    #[test]
    fn resolve_and_threads_go_through_graphql() {
        let r = resolve_argv("PRRT_1", true);
        assert_eq!(&r[..2], ["api", "graphql"]);
        assert!(r[3].contains("resolveReviewThread(") && !r[3].contains("unresolve"));
        assert_eq!(r[5], "id=PRRT_1");
        assert!(resolve_argv("PRRT_1", false)[3].contains("unresolveReviewThread"));
        let t = threads_argv(5);
        assert!(t.contains(&"owner={owner}".to_string()) && t.contains(&"number=5".to_string()));
        let states = parse_thread_states(
            r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
                {"id":"T1","isResolved":true,"comments":{"nodes":[{"databaseId":11}]}},
                {"id":"T2","isResolved":false,"comments":{"nodes":[{"databaseId":12}]}}]}}}}}"#,
        )
        .unwrap();
        assert_eq!(states[&11], ("T1".to_string(), true));
        assert_eq!(states[&12], ("T2".to_string(), false));
    }

    #[test]
    fn browse_and_create() {
        assert_eq!(browse_argv(3), ["pr", "view", "3", "--web"]);
        let c = create_argv("t", Path::new("/b.md"), "feat", "main");
        assert_eq!(
            c,
            [
                "pr",
                "create",
                "--title",
                "t",
                "--body-file",
                "/b.md",
                "--head",
                "feat",
                "--base",
                "main"
            ]
        );
        assert_eq!(
            created_url("Creating...\nhttps://github.com/o/r/pull/4\n").as_deref(),
            Some("https://github.com/o/r/pull/4")
        );
    }

    #[test]
    fn the_url_is_the_last_https_line_of_gh_output() {
        let out = "Warning: 2 uncommitted changes\n\
                   Creating pull request for feat into main in o/r\n\
                   \n  https://github.com/o/r/pull/123  \n";
        let url = created_url(out);
        assert_eq!(url.as_deref(), Some("https://github.com/o/r/pull/123"));
        assert_eq!(created_number("https://github.com/o/r/pull/123"), Some(123));
        assert_eq!(created_number("https://example.invalid/x"), None);
        // A warning naming a URL mid-line is not the PR; nor is plain http.
        assert_eq!(
            created_url("Warning: see https://x.invalid for help\n"),
            None
        );
        assert_eq!(created_url("http://plain.invalid/pull/1\n"), None);
        assert_eq!(created_url(""), None);
        let ok = Ok(());
        assert_eq!(
            created_message(out, Some(("https://github.com/o/r/pull/123", &ok))),
            "PR #123 created: https://github.com/o/r/pull/123 (copied)"
        );
        let failed = Err("clipboard: no display".to_string());
        assert_eq!(
            created_message(out, Some(("https://github.com/o/r/pull/123", &failed))),
            "PR #123 created: https://github.com/o/r/pull/123 (copy failed: no display)"
        );
        assert_eq!(
            created_message(" odd output \n", None),
            "PR created: odd output"
        );
    }

    #[test]
    fn checkout_and_merge_argv() {
        assert_eq!(checkout_argv(7), ["pr", "checkout", "7"]);
        for (m, f) in [
            (MergeMethod::Merge, "--merge"),
            (MergeMethod::Squash, "--squash"),
            (MergeMethod::Rebase, "--rebase"),
        ] {
            assert_eq!(merge_argv(7, m), ["pr", "merge", "7", f]);
            assert_eq!(MergeMethod::from_label(m.label()), m);
        }
    }

    #[test]
    fn pr_range_argv() {
        assert_eq!(
            default_base_argv(),
            ["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]
        );
        assert_eq!(fetch_base_argv("main"), ["fetch", "-q", "origin", "main"]);
        assert_eq!(
            verify_ref_argv("origin/main"),
            ["rev-parse", "--verify", "--quiet", "origin/main"]
        );
        assert_eq!(
            merge_base_argv("origin/main"),
            ["merge-base", "origin/main", "HEAD"]
        );
        assert_eq!(head_sha_argv(), ["rev-parse", "HEAD"]);
        assert_eq!(head_branch_argv(), ["rev-parse", "--abbrev-ref", "HEAD"]);
        assert_eq!(
            range_log_argv("abc", "def"),
            [
                "log",
                "--reverse",
                "--no-merges",
                "--format=%h %s",
                "abc..def"
            ]
        );
        assert_eq!(range_stat_argv("abc"), ["diff", "--stat", "abc..HEAD"]);
    }

    #[test]
    fn the_base_branch_falls_back_to_main() {
        assert_eq!(base_branch_of(Some("origin/develop\n")), "develop");
        assert_eq!(base_branch_of(Some("upstream/x")), "main");
        assert_eq!(base_branch_of(Some("origin/")), "main");
        assert_eq!(base_branch_of(None), "main");
    }
}
