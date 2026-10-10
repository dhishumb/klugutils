//! PR review writes through `gh`: request changes / comment / approve
//! reviews, new inline comments (single or batched into one review),
//! thread resolve / unresolve, open in the browser, and the ship
//! pipeline's `gh pr create`. Pure argv builders (unit-tested) plus
//! [`run_gh`], which goes through `cmd::spawn_cmd` so the session's
//! child env applies. Endpoints use gh's `{owner}` / `{repo}`
//! placeholders, so no `gh repo view` round trip is needed.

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

/// The PR URL in `gh pr create`'s output (its last `http` line).
pub fn created_url(stdout: &str) -> String {
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("http"))
        .unwrap_or_else(|| stdout.trim())
        .to_string()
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
            created_url("Creating...\nhttps://github.com/o/r/pull/4\n"),
            "https://github.com/o/r/pull/4"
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
}
