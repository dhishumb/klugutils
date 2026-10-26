//! Branches: the listing (locals + remotes with ahead / behind) and the
//! Branches pane's writes.

use std::path::Path;

use super::{argv, failure_or, git_what, last_line, run, run_status, says_conflict};
use crate::git::cmd::Branch;

/// `for-each-ref` format for [`parse_branches`]: HEAD marker, full ref,
/// short name, upstream, upstream track (`[ahead 1, behind 2]`).
pub const FORMAT: &str =
    "--format=%(HEAD)%1f%(refname)%1f%(refname:short)%1f%(upstream:short)%1f%(upstream:track)";

/// argv listing local and remote branches.
pub fn list_argv() -> Vec<String> {
    argv(&["for-each-ref", FORMAT, "refs/heads", "refs/remotes"])
}

/// `(ahead, behind, gone)` from `%(upstream:track)`.
pub fn parse_track(s: &str) -> (u32, u32, bool) {
    let s = s.trim().trim_start_matches('[').trim_end_matches(']');
    if s == "gone" {
        return (0, 0, true);
    }
    let mut ahead = 0;
    let mut behind = 0;
    for part in s.split(',') {
        let mut it = part.split_whitespace();
        match (it.next(), it.next().and_then(|n| n.parse().ok())) {
            (Some("ahead"), Some(n)) => ahead = n,
            (Some("behind"), Some(n)) => behind = n,
            _ => {}
        }
    }
    (ahead, behind, false)
}

/// Parse [`list_argv`] output: locals first (git's order), then remotes;
/// a remote's `HEAD` symref is skipped.
pub fn parse_branches(text: &str) -> Vec<Branch> {
    let mut locals = Vec::new();
    let mut remotes = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split('\x1f').collect();
        if f.len() < 5 {
            continue;
        }
        let (head, full, short, upstream, track) = (f[0], f[1], f[2], f[3], f[4]);
        let remote = full.starts_with("refs/remotes/");
        if remote && full.ends_with("/HEAD") {
            continue;
        }
        if short.is_empty() {
            continue;
        }
        let (ahead, behind, gone) = parse_track(track);
        let b = Branch {
            name: short.to_string(),
            current: head.trim() == "*",
            remote,
            upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
            ahead,
            behind,
            gone,
        };
        if remote {
            remotes.push(b);
        } else {
            locals.push(b);
        }
    }
    locals.extend(remotes);
    locals
}

/// List the branches.
pub async fn list(repo: &Path) -> Result<Vec<Branch>, String> {
    let out = run(repo, &list_argv(), &[])
        .await
        .map_err(|e| e.replace("git for-each-ref failed", "git branches failed"))?;
    Ok(parse_branches(&out))
}

/// The ahead / behind marker for a branch row: `^1 v2`, `gone`, or empty.
pub fn track_label(b: &Branch) -> String {
    if b.gone {
        return "gone".into();
    }
    match (b.ahead, b.behind) {
        (0, 0) => String::new(),
        (a, 0) => format!("^{a}"),
        (0, z) => format!("v{z}"),
        (a, z) => format!("^{a} v{z}"),
    }
}

/// `n`: create `name` at `from` and check it out.
pub fn new_argv(name: &str, from: &str) -> Vec<String> {
    argv(&["checkout", "-b", name, from])
}

/// `d` / `D`: delete `name` (`-D` when `force`).
pub fn delete_argv(name: &str, force: bool) -> Vec<String> {
    argv(&["branch", if force { "-D" } else { "-d" }, name])
}

/// `R`: rename `old` to `new`.
pub fn rename_argv(old: &str, new: &str) -> Vec<String> {
    argv(&["branch", "-m", old, new])
}

/// `m`: merge `branch` into HEAD (`--no-ff` when asked).
pub fn merge_argv(branch: &str, no_ff: bool) -> Vec<String> {
    let mut a = argv(&["merge", "--no-edit"]);
    if no_ff {
        a.push("--no-ff".into());
    }
    a.push(branch.into());
    a
}

/// `b`: rebase HEAD onto `onto`.
pub fn rebase_argv(onto: &str) -> Vec<String> {
    argv(&["rebase", onto])
}

/// `u`: set HEAD's upstream to `upstream`.
pub fn set_upstream_argv(upstream: &str) -> Vec<String> {
    argv(&["branch", "--set-upstream-to", upstream])
}

/// The local branch a remote branch checks out as: `origin/a/b` -> `a/b`.
pub fn local_name_of(remote_branch: &str) -> &str {
    remote_branch
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or(remote_branch)
}

/// `Enter` on a remote branch: switch to its local namesake when one
/// exists, else create it tracking the remote.
pub fn checkout_remote_argv(remote_branch: &str, local_exists: bool) -> Vec<String> {
    if local_exists {
        argv(&["checkout", local_name_of(remote_branch)])
    } else {
        argv(&["checkout", "--track", remote_branch])
    }
}

/// One tag (`T` in Log lists them).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The commit it points at (dereferenced for an annotated tag).
    pub sha_short: String,
    /// The annotation's subject, else the commit's.
    pub subject: String,
    pub annotated: bool,
}

/// `for-each-ref` format for [`parse_tags`]: name, object type, object,
/// dereferenced object, subject.
pub const TAG_FORMAT: &str = "--format=%(refname:short)%1f%(objecttype)%1f%(objectname:short)%1f%(*objectname:short)%1f%(contents:subject)";

/// argv listing the tags, newest first.
pub fn tag_list_argv() -> Vec<String> {
    argv(&[
        "for-each-ref",
        "--sort=-creatordate",
        TAG_FORMAT,
        "refs/tags",
    ])
}

/// Parse [`tag_list_argv`] output.
pub fn parse_tags(text: &str) -> Vec<Tag> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(5, '\x1f').collect();
            if f.len() < 5 || f[0].is_empty() {
                return None;
            }
            let annotated = f[1] == "tag";
            let sha = if annotated && !f[3].is_empty() {
                f[3]
            } else {
                f[2]
            };
            Some(Tag {
                name: f[0].to_string(),
                sha_short: sha.to_string(),
                subject: f[4].to_string(),
                annotated,
            })
        })
        .collect()
}

/// `t` in Log: tag `sha` as `name`; a non-empty `message` makes it an
/// annotated tag.
pub fn tag_create_argv(name: &str, sha: &str, message: &str) -> Vec<String> {
    if message.trim().is_empty() {
        argv(&["tag", name, sha])
    } else {
        argv(&["tag", "-a", name, "-m", message, sha])
    }
}

/// `d` in the tag list.
pub fn tag_delete_argv(name: &str) -> Vec<String> {
    argv(&["tag", "-d", name])
}

/// `p` in the tag list: push one tag to `remote`.
pub fn tag_push_argv(remote: &str, name: &str) -> Vec<String> {
    argv(&["push", remote, &format!("refs/tags/{name}")])
}

/// List the tags.
pub async fn tags(repo: &Path) -> Result<Vec<Tag>, String> {
    Ok(parse_tags(&run(repo, &tag_list_argv(), &[]).await?))
}

/// Run a branch write; `ok` is the success message.
pub async fn write(repo: &Path, args: Vec<String>, ok: String) -> Result<String, String> {
    run(repo, &args, &[]).await?;
    Ok(ok)
}

/// Run a merge or rebase: conflicts come back as an error that says to
/// resolve (the tab then opens the conflict popup).
pub async fn integrate(repo: &Path, args: Vec<String>, what: String) -> Result<String, String> {
    let env = vec![("GIT_EDITOR".to_string(), "true".to_string())];
    let (status, out, err) = run_status(repo, &args, &env).await?;
    if status.success() {
        return Ok(format!("{what}: {}", last_line(&out, &err, "done")));
    }
    if says_conflict(&format!("{out}\n{err}")) {
        return Err(format!(
            "{what}: conflicts - resolve with M, Y continue, N abort"
        ));
    }
    let one = format!(
        "{what}: {}",
        last_line("", &err, &last_line(&out, "", "failed"))
    );
    Err(failure_or(&git_what(&args), &status, &out, &err, one))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn track_and_listing_parse() {
        assert_eq!(parse_track("[ahead 2, behind 1]"), (2, 1, false));
        assert_eq!(parse_track("[behind 3]"), (0, 3, false));
        assert_eq!(parse_track("[gone]"), (0, 0, true));
        assert_eq!(parse_track(""), (0, 0, false));
        let text = "*\x1frefs/heads/main\x1fmain\x1forigin/main\x1f[ahead 1, behind 2]\n \
                    \x1frefs/heads/x\x1fx\x1f\x1f\n \
                    \x1frefs/remotes/origin/HEAD\x1forigin\x1f\x1f\n \
                    \x1frefs/remotes/origin/main\x1forigin/main\x1f\x1f\n";
        let b = parse_branches(text);
        let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["main", "x", "origin/main"]);
        assert!(b[0].current && !b[0].remote && b[2].remote);
        assert_eq!((b[0].ahead, b[0].behind), (1, 2));
        assert_eq!(track_label(&b[0]), "^1 v2");
        assert_eq!(b[0].upstream.as_deref(), Some("origin/main"));
    }

    #[test]
    fn argv_builders() {
        assert_eq!(new_argv("x", "main"), ["checkout", "-b", "x", "main"]);
        assert_eq!(delete_argv("x", false), ["branch", "-d", "x"]);
        assert_eq!(delete_argv("x", true), ["branch", "-D", "x"]);
        assert_eq!(rename_argv("x", "y"), ["branch", "-m", "x", "y"]);
        assert_eq!(merge_argv("x", false), ["merge", "--no-edit", "x"]);
        assert_eq!(
            merge_argv("x", true),
            ["merge", "--no-edit", "--no-ff", "x"]
        );
        assert_eq!(rebase_argv("main"), ["rebase", "main"]);
        assert_eq!(
            set_upstream_argv("origin/x"),
            ["branch", "--set-upstream-to", "origin/x"]
        );
        assert_eq!(
            checkout_remote_argv("origin/a/b", false),
            ["checkout", "--track", "origin/a/b"]
        );
        assert_eq!(
            checkout_remote_argv("origin/a/b", true),
            ["checkout", "a/b"]
        );
    }

    fn head(d: &Path) -> String {
        git(d, &["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap()
            .trim()
            .to_string()
    }

    /// new / delete / force delete refused on HEAD / rename / merge (ff
    /// and --no-ff) / rebase onto.
    #[test]
    fn branch_writes_on_a_fixture_repo() {
        let Some(d) = repo("branch-writes", 2) else {
            return;
        };
        let rt = rt();
        let w = |args: Vec<String>| rt.block_on(write(&d, args, "ok".into()));
        // New from a ref, checked out.
        w(new_argv("feat", "HEAD~1")).unwrap();
        assert_eq!(head(&d), "feat");
        assert_eq!(message(&d, "HEAD"), "c1");
        // Deleting the checked-out branch is refused by git, -D too.
        assert!(w(delete_argv("feat", true)).is_err());
        assert!(branches(&d).contains(&"feat".to_string()));
        // Rename.
        w(rename_argv("feat", "feature")).unwrap();
        assert_eq!(head(&d), "feature");
        // A commit on feature, then an unmerged delete needs -D.
        commit_line(&d, "g.txt", "g", "g1").unwrap();
        git(&d, &["checkout", "-q", "main"]).unwrap();
        assert!(w(delete_argv("feature", false)).is_err());
        // Merge --no-ff makes a merge commit; a plain one fast-forwards.
        git(&d, &["branch", "ff", "main"]).unwrap();
        git(&d, &["checkout", "-q", "ff"]).unwrap();
        commit_line(&d, "h.txt", "h", "h1").unwrap();
        git(&d, &["checkout", "-q", "main"]).unwrap();
        rt.block_on(integrate(&d, merge_argv("ff", false), "merge".into()))
            .unwrap();
        assert_eq!(message(&d, "HEAD"), "h1", "fast-forward");
        rt.block_on(integrate(&d, merge_argv("feature", true), "merge".into()))
            .unwrap();
        let parents = git(&d, &["rev-list", "--parents", "-n1", "HEAD"]).unwrap();
        assert_eq!(parents.split_whitespace().count(), 3, "merge commit");
        // Rebase onto: a new branch off c1 replays onto main.
        git(&d, &["checkout", "-q", "-b", "side", "HEAD~3"]).unwrap();
        commit_line(&d, "s.txt", "s", "s1").unwrap();
        rt.block_on(integrate(&d, rebase_argv("main"), "rebase".into()))
            .unwrap();
        assert!(git(&d, &["merge-base", "--is-ancestor", "main", "side"]).is_some());
        assert_eq!(message(&d, "HEAD"), "s1");
        // Delete -d of a merged branch, -D of the rest.
        git(&d, &["checkout", "-q", "main"]).unwrap();
        w(delete_argv("ff", false)).unwrap();
        w(delete_argv("side", true)).unwrap();
        assert!(!branches(&d).contains(&"side".to_string()));
        let _ = std::fs::remove_dir_all(d);
    }

    /// origin + clone: checkout of a remote branch creates a tracking
    /// branch; set upstream; fetch --prune drops a deleted remote branch;
    /// ahead / behind read back.
    #[test]
    fn remote_branches_track_and_prune() {
        let Some(origin) = repo("branch-origin", 1) else {
            return;
        };
        git(&origin, &["branch", "topic"]).unwrap();
        git(&origin, &["branch", "doomed"]).unwrap();
        let clone = dir("branch-clone");
        git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
        git(&clone, &["config", "user.name", "t"]).unwrap();
        git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
        let rt = rt();
        let listed = rt.block_on(list(&clone)).unwrap();
        assert!(listed.iter().any(|b| b.remote && b.name == "origin/topic"));
        assert!(
            !listed.iter().any(|b| b.name == "origin"),
            "HEAD symref skipped"
        );
        rt.block_on(write(
            &clone,
            checkout_remote_argv("origin/topic", false),
            "ok".into(),
        ))
        .unwrap();
        assert_eq!(head(&clone), "topic");
        assert_eq!(
            git(&clone, &["rev-parse", "--abbrev-ref", "topic@{upstream}"])
                .unwrap()
                .trim(),
            "origin/topic"
        );
        // Set upstream of a fresh local branch.
        git(&clone, &["checkout", "-q", "-b", "mine"]).unwrap();
        rt.block_on(write(&clone, set_upstream_argv("origin/main"), "ok".into()))
            .unwrap();
        commit_line(&clone, "m.txt", "m", "m1").unwrap();
        let listed = rt.block_on(list(&clone)).unwrap();
        let mine = listed.iter().find(|b| b.name == "mine").unwrap();
        assert_eq!(mine.upstream.as_deref(), Some("origin/main"));
        assert_eq!((mine.ahead, mine.behind), (1, 0));
        // The remote deletes `doomed`; fetch --prune drops it.
        git(&origin, &["branch", "-D", "doomed"]).unwrap();
        rt.block_on(super::super::remote::fetch(&clone)).unwrap();
        let listed = rt.block_on(list(&clone)).unwrap();
        assert!(!listed.iter().any(|b| b.name == "origin/doomed"));
        let _ = std::fs::remove_dir_all(origin);
        let _ = std::fs::remove_dir_all(clone);
    }

    /// Tag create (lightweight and annotated) / list / delete / push to
    /// a local origin.
    #[test]
    fn tags_create_list_delete_push() {
        assert_eq!(tag_create_argv("v1", "abc", ""), ["tag", "v1", "abc"]);
        assert_eq!(
            tag_create_argv("v1", "abc", "rel"),
            ["tag", "-a", "v1", "-m", "rel", "abc"]
        );
        assert_eq!(tag_delete_argv("v1"), ["tag", "-d", "v1"]);
        assert_eq!(
            tag_push_argv("origin", "v1"),
            ["push", "origin", "refs/tags/v1"]
        );
        let Some(origin) = repo("tags-origin", 1) else {
            return;
        };
        let clone = dir("tags-clone");
        git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
        git(&clone, &["config", "user.name", "t"]).unwrap();
        git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
        commit_line(&clone, "f.txt", "two", "c2").unwrap();
        let rt = rt();
        let w = |args: Vec<String>| rt.block_on(write(&clone, args, "ok".into()));
        let c1 = git(&clone, &["rev-parse", "--short", "HEAD~1"]).unwrap();
        w(tag_create_argv("light", "HEAD~1", "")).unwrap();
        w(tag_create_argv("ann", "HEAD", "release notes")).unwrap();
        let listed = rt.block_on(tags(&clone)).unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        let light = listed.iter().find(|t| t.name == "light").unwrap();
        assert!(!light.annotated && c1.trim().starts_with(&light.sha_short[..7]));
        let ann = listed.iter().find(|t| t.name == "ann").unwrap();
        assert!(ann.annotated && ann.subject == "release notes");
        w(tag_push_argv("origin", "ann")).unwrap();
        assert!(
            git(&origin, &["tag", "--list"]).unwrap().contains("ann"),
            "pushed"
        );
        w(tag_delete_argv("light")).unwrap();
        let listed = rt.block_on(tags(&clone)).unwrap();
        assert_eq!(
            listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["ann"]
        );
        let _ = std::fs::remove_dir_all(origin);
        let _ = std::fs::remove_dir_all(clone);
    }
}
