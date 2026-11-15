//! Rewriting commits: amend, reword (HEAD or older, through a scripted
//! `rebase -i`), detached checkout, cherry-pick, revert, reset, and the
//! worktree discard patch.

use std::path::Path;

use super::{
    argv, failure_or, last_line, run, run_raw, run_status, says_conflict, scratch_path, sh_quote,
};

/// `a` (edit the message) / `A` (`--no-edit`) in Status. A `--amend`
/// takes what is staged, like `git commit --amend`.
pub fn amend_argv(msg_file: Option<&Path>) -> Vec<String> {
    match msg_file {
        Some(f) => vec![
            "commit".into(),
            "--amend".into(),
            "-F".into(),
            f.display().to_string(),
        ],
        None => argv(&["commit", "--amend", "--no-edit"]),
    }
}

/// Run an amend.
pub async fn amend(repo: &Path, msg_file: Option<&Path>) -> Result<String, String> {
    let out = run(repo, &amend_argv(msg_file), &[]).await?;
    let line = out.lines().next().unwrap_or("amended").trim().to_string();
    Ok(format!("amend: {line}"))
}

/// `rev`'s full message (`%B`).
pub async fn message(repo: &Path, rev: &str) -> Result<String, String> {
    run(repo, &argv(&["log", "-1", "--format=%B", rev]), &[]).await
}

/// Whether HEAD is already on its upstream (or, without one, on any
/// remote branch): amending it rewrites published history.
pub async fn head_is_pushed(repo: &Path) -> bool {
    let has_upstream = run(
        repo,
        &argv(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        &[],
    )
    .await
    .is_ok();
    if has_upstream {
        let up = argv(&["merge-base", "--is-ancestor", "HEAD", "@{upstream}"]);
        return run_raw(repo, &up, &[]).await.is_ok_and(|(ok, _, _)| ok);
    }
    run(repo, &argv(&["branch", "-r", "--contains", "HEAD"]), &[])
        .await
        .is_ok_and(|o| !o.trim().is_empty())
}

/// The full id `rev` resolves to.
async fn full_sha(repo: &Path, rev: &str) -> Result<String, String> {
    Ok(run(
        repo,
        &argv(&["rev-parse", "--verify", &format!("{rev}^{{commit}}")]),
        &[],
    )
    .await?
    .trim()
    .to_string())
}

/// The `GIT_SEQUENCE_EDITOR` script for a reword: the first `pick` of
/// the todo (the commit being reworded - the oldest one the rebase
/// replays) becomes `reword`.
pub fn reword_sequence_script() -> String {
    "#!/bin/sh\nawk 'BEGIN { d = 0 } !d && /^pick / { sub(/^pick /, \"reword \"); d = 1 } { print }' \"$1\" > \"$1.kludge\" && mv \"$1.kludge\" \"$1\"\n".to_string()
}

/// The `GIT_EDITOR` script for a reword: the new message replaces the
/// one git asks to edit.
pub fn reword_editor_script(msg_file: &Path) -> String {
    format!(
        "#!/bin/sh\ncat {} > \"$1\"\n",
        sh_quote(&msg_file.display().to_string())
    )
}

/// argv for rewording an older commit: `rebase -i <sha>^` (`--root`
/// for a root commit), autostashing a dirty tree.
pub fn reword_rebase_argv(sha: &str, root: bool) -> Vec<String> {
    let mut a = argv(&["rebase", "--interactive", "--autostash"]);
    if root {
        a.push("--root".into());
    } else {
        a.push(format!("{sha}^"));
    }
    a
}

/// `r` in Log: give `rev` the message in `msg_file`. HEAD is amended
/// (`--only`, so staged changes stay staged); an older commit goes
/// through `git rebase -i` with the sequence editor marking it
/// `reword` and the editor writing the message - the way lazygit does
/// it. Merge commits are refused.
pub async fn reword(repo: &Path, rev: &str, msg_file: &Path) -> Result<String, String> {
    let sha = full_sha(repo, rev).await?;
    let head = full_sha(repo, "HEAD").await?;
    let short: String = sha.chars().take(8).collect();
    if sha == head {
        let f = msg_file.display().to_string();
        run(repo, &argv(&["commit", "--amend", "--only", "-F", &f]), &[]).await?;
        return Ok(format!("reworded {short} (HEAD)"));
    }
    let parents = run(repo, &argv(&["rev-list", "--parents", "-n1", &sha]), &[]).await?;
    let n_parents = parents.split_whitespace().count().saturating_sub(1);
    if n_parents > 1 {
        return Err(format!("reword: {short} is a merge commit - not supported"));
    }
    if run_raw(
        repo,
        &argv(&["merge-base", "--is-ancestor", &sha, "HEAD"]),
        &[],
    )
    .await
    .map(|(ok, _, _)| !ok)
    .unwrap_or(true)
    {
        return Err(format!("reword: {short} is not on the current branch"));
    }
    let seq = scratch_path("reword-seq");
    let ed = scratch_path("reword-editor");
    let write = |p: &Path, s: String| {
        std::fs::write(p, s).map_err(|e| format!("write {}: {e}", p.display()))
    };
    write(&seq, reword_sequence_script())?;
    write(&ed, reword_editor_script(msg_file))?;
    let env = vec![
        (
            "GIT_SEQUENCE_EDITOR".to_string(),
            format!("sh {}", sh_quote(&seq.display().to_string())),
        ),
        (
            "GIT_EDITOR".to_string(),
            format!("sh {}", sh_quote(&ed.display().to_string())),
        ),
    ];
    let result = run_status(repo, &reword_rebase_argv(&sha, n_parents == 0), &env).await;
    let _ = std::fs::remove_file(&seq);
    let _ = std::fs::remove_file(&ed);
    let (status, out, err) = result?;
    if !status.success() {
        if says_conflict(&format!("{out}\n{err}")) {
            return Err(format!(
                "reword {short}: conflicts - resolve with M, Y continue, N abort"
            ));
        }
        let one = format!("reword {short}: {}", last_line("", &err, "rebase failed"));
        return Err(failure_or("git rebase", &status, &out, &err, one));
    }
    Ok(format!("reworded {short}"))
}

/// `c` in Log: check out `sha` detached.
pub fn checkout_detached_argv(sha: &str) -> Vec<String> {
    argv(&["checkout", "--detach", sha])
}

/// `C` in Log: cherry-pick `shas` onto HEAD, in the order given (the
/// tab passes a `V` range oldest first).
pub fn cherry_pick_argv(shas: &[String]) -> Vec<String> {
    let mut a = argv(&["cherry-pick"]);
    a.extend(shas.iter().cloned());
    a
}

/// `v` in Log: revert `sha` without opening an editor; a merge commit
/// reverts against its first parent (`-m 1`).
pub fn revert_argv(sha: &str, merge: bool) -> Vec<String> {
    let mut a = argv(&["revert", "--no-edit"]);
    if merge {
        a.push("-m".into());
        a.push("1".into());
    }
    a.push(sha.into());
    a
}

/// Run a revert; conflicts come back as an error that says to resolve
/// (the tab opens the conflicts review).
pub async fn revert(repo: &Path, sha: &str) -> Result<String, String> {
    let parents = run(repo, &argv(&["rev-list", "--parents", "-n1", sha]), &[]).await?;
    let merge = parents.split_whitespace().count() > 2;
    let short: String = sha.chars().take(8).collect();
    super::branch::integrate(repo, revert_argv(sha, merge), format!("revert {short}")).await
}

/// `g` in Log / the reflog: how far a reset goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    /// Move HEAD only; the index and the work tree keep the changes.
    Soft,
    /// Move HEAD and the index; the work tree keeps the changes.
    Mixed,
    /// Move HEAD, the index and the work tree: uncommitted work is lost.
    Hard,
}

impl ResetMode {
    /// The popup's order.
    pub const ALL: [ResetMode; 3] = [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard];

    /// The popup's label.
    pub fn label(self) -> &'static str {
        match self {
            ResetMode::Soft => "soft (keep the index and the work tree)",
            ResetMode::Mixed => "mixed (keep the work tree)",
            ResetMode::Hard => "hard (discard uncommitted changes)",
        }
    }

    /// The `git reset` flag.
    pub fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }

    /// The mode a popup label names (mixed for anything else).
    pub fn from_label(label: &str) -> ResetMode {
        ResetMode::ALL
            .into_iter()
            .find(|m| m.label() == label)
            .unwrap_or(ResetMode::Mixed)
    }
}

/// `git reset --soft|--mixed|--hard <target>`.
pub fn reset_argv(mode: ResetMode, target: &str) -> Vec<String> {
    argv(&["reset", mode.flag(), target])
}

/// Pipe `patch` to `git apply --reverse` against the work tree (not the
/// index): discards a hunk or lines from the file, the index untouched.
/// The patch is a reverse-mode one (`hunk_patch(.., reverse = true)` or
/// the Preview's raw hunk): its new side matches the work tree.
pub async fn discard_patch(repo: &Path, patch: &str) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut child = crate::git::cmd::spawn_cmd("git")
        .args(["apply", "--reverse", "--whitespace=nowarn"])
        .current_dir(repo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn git apply: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch.as_bytes())
            .await
            .map_err(|e| format!("write patch: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("git apply: {e}"))?;
    if !out.status.success() {
        let (so, se) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        let one = format!("discard failed: {}", last_line(&so, &se, "git apply -R"));
        let what = "git apply --reverse";
        return Err(failure_or(what, &out.status, &so, &se, one));
    }
    Ok("discarded".into())
}

/// `rebase-merge` / `rebase-apply` / `MERGE_HEAD` / `CHERRY_PICK_HEAD` /
/// `REVERT_HEAD` in the work tree's git dir: what is in progress, for `Y` / `N` and
/// the header. Stats only (no `git` process) - it runs every refresh.
pub fn in_progress(repo: &Path) -> Option<&'static str> {
    let gitdir = crate::git::repo::resolve_gitdir(repo)?;
    [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(p, _)| gitdir.join(p).exists())
    .map(|(_, what)| what)
}

/// `Y`: argv continuing `what` ([`in_progress`]'s word: `rebase` /
/// `merge` / `cherry-pick` / `revert`).
pub fn continue_argv(what: &str) -> Vec<String> {
    argv(&[what, "--continue"])
}

/// `N`: argv aborting `what`.
pub fn abort_argv(what: &str) -> Vec<String> {
    argv(&[what, "--abort"])
}

/// `Y`: continue `what` (what the tab saw in progress); the commit it
/// makes keeps git's message (`GIT_EDITOR=true`).
pub async fn continue_op(repo: &Path, what: &str) -> Result<String, String> {
    let env = vec![("GIT_EDITOR".to_string(), "true".to_string())];
    let (status, out, err) = run_status(repo, &continue_argv(what), &env).await?;
    if !status.success() {
        let one = format!(
            "{what} --continue: {}",
            last_line("", &err, &last_line(&out, "", "failed"))
        );
        let head = format!("git {what} --continue");
        return Err(failure_or(&head, &status, &out, &err, one));
    }
    Ok(format!("{what} continued"))
}

/// `N`: abort `what`.
pub async fn abort_op(repo: &Path, what: &str) -> Result<String, String> {
    let (status, out, err) = run_status(repo, &abort_argv(what), &[]).await?;
    if !status.success() {
        let one = format!(
            "{what} --abort: {}",
            last_line("", &err, &last_line(&out, "", "failed"))
        );
        let head = format!("git {what} --abort");
        return Err(failure_or(&head, &status, &out, &err, one));
    }
    Ok(format!("{what} aborted"))
}

#[cfg(test)]
mod tests {
    use super::super::testutil as tu;
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn continue_and_abort_argv_follow_what_is_in_progress() {
        for what in ["rebase", "merge", "cherry-pick", "revert"] {
            assert_eq!(continue_argv(what), [what, "--continue"]);
            assert_eq!(abort_argv(what), [what, "--abort"]);
        }
    }

    fn write_msg(text: &str) -> std::path::PathBuf {
        let p = scratch_path("msg");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn amend_with_and_without_message_edit() {
        let Some(d) = repo("amend", 2) else { return };
        let rt = rt();
        let before = git(&d, &["rev-parse", "HEAD"]).unwrap();
        // --no-edit takes the staged change, keeps the message.
        std::fs::write(d.join("new.txt"), "n\n").unwrap();
        git(&d, &["add", "new.txt"]).unwrap();
        rt.block_on(amend(&d, None)).unwrap();
        assert_eq!(tu::message(&d, "HEAD"), "c2");
        assert_ne!(git(&d, &["rev-parse", "HEAD"]).unwrap(), before);
        assert!(
            git(&d, &["show", "--stat", "HEAD"])
                .unwrap()
                .contains("new.txt")
        );
        // With a message.
        let m = write_msg("c2 amended\n\nbody\n");
        rt.block_on(amend(&d, Some(&m))).unwrap();
        assert_eq!(tu::message(&d, "HEAD"), "c2 amended\n\nbody");
        assert_eq!(
            git(&d, &["rev-list", "--count", "HEAD"]).unwrap().trim(),
            "2"
        );
        let _ = std::fs::remove_file(m);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn reword_head_keeps_staged_changes_staged() {
        let Some(d) = repo("reword-head", 2) else {
            return;
        };
        std::fs::write(d.join("staged.txt"), "s\n").unwrap();
        git(&d, &["add", "staged.txt"]).unwrap();
        let m = write_msg("c2 reworded\n");
        rt().block_on(reword(&d, "HEAD", &m)).unwrap();
        assert_eq!(tu::message(&d, "HEAD"), "c2 reworded");
        let st = git(&d, &["status", "--porcelain"]).unwrap();
        assert!(st.contains("A  staged.txt"), "{st}");
        let _ = std::fs::remove_file(m);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The sequence-editor path: an older commit (and the root) gets the
    /// new message, the rest of the history keeps theirs and their
    /// content, a dirty tree survives (autostash).
    #[test]
    fn reword_an_older_commit_and_the_root() {
        let Some(d) = repo("reword-old", 4) else {
            return;
        };
        std::fs::write(d.join("dirty.txt"), "wip\n").unwrap();
        git(&d, &["add", "dirty.txt"]).unwrap();
        let rt = rt();
        let m = write_msg("second, reworded\n");
        rt.block_on(reword(&d, "HEAD~2", &m)).unwrap();
        let log = git(&d, &["log", "--format=%s"]).unwrap();
        assert_eq!(log, "c4\nc3\nsecond, reworded\nc1\n");
        assert_eq!(
            std::fs::read_to_string(d.join("f.txt")).unwrap(),
            "line 1\nline 2\nline 3\nline 4\n"
        );
        assert!(d.join("dirty.txt").exists());
        let m2 = write_msg("first!\n");
        rt.block_on(reword(&d, "HEAD~3", &m2)).unwrap();
        let log = git(&d, &["log", "--format=%s"]).unwrap();
        assert_eq!(log, "c4\nc3\nsecond, reworded\nfirst!\n");
        let _ = std::fs::remove_file(m);
        let _ = std::fs::remove_file(m2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn reword_refuses_a_merge_commit() {
        let Some(d) = repo("reword-merge", 1) else {
            return;
        };
        git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
        commit_line(&d, "s.txt", "s", "s1").unwrap();
        git(&d, &["checkout", "-q", "main"]).unwrap();
        commit_line(&d, "f.txt", "m", "m1").unwrap();
        git(&d, &["merge", "-q", "--no-ff", "--no-edit", "side"]).unwrap();
        commit_line(&d, "f.txt", "after", "after").unwrap();
        let m = write_msg("x\n");
        let e = rt().block_on(reword(&d, "HEAD~1", &m)).unwrap_err();
        assert!(e.contains("merge commit"), "{e}");
        let _ = std::fs::remove_file(m);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn pushed_head_is_detected() {
        let Some(origin) = repo("pushed-origin", 1) else {
            return;
        };
        let clone = dir("pushed-clone");
        git(&clone, &["clone", "-q", origin.to_str().unwrap(), "."]).unwrap();
        git(&clone, &["config", "user.name", "t"]).unwrap();
        git(&clone, &["config", "user.email", "t@example.invalid"]).unwrap();
        let rt = rt();
        assert!(rt.block_on(head_is_pushed(&clone)));
        commit_line(&clone, "f.txt", "local", "local").unwrap();
        assert!(!rt.block_on(head_is_pushed(&clone)));
        let Some(solo) = repo("pushed-solo", 1) else {
            return;
        };
        assert!(!rt.block_on(head_is_pushed(&solo)), "no remote at all");
        for p in [origin, clone, solo] {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    #[test]
    fn pass2_argv_builders() {
        assert_eq!(
            cherry_pick_argv(&["a".into(), "b".into()]),
            ["cherry-pick", "a", "b"]
        );
        assert_eq!(revert_argv("x", false), ["revert", "--no-edit", "x"]);
        assert_eq!(
            revert_argv("x", true),
            ["revert", "--no-edit", "-m", "1", "x"]
        );
        for (m, f) in [
            (ResetMode::Soft, "--soft"),
            (ResetMode::Mixed, "--mixed"),
            (ResetMode::Hard, "--hard"),
        ] {
            assert_eq!(reset_argv(m, "HEAD~1"), ["reset", f, "HEAD~1"]);
            assert_eq!(ResetMode::from_label(m.label()), m);
        }
    }

    /// Each reset kind on a fixture: soft keeps the change staged, mixed
    /// unstaged, hard drops it.
    #[test]
    fn each_reset_kind() {
        let Some(d) = repo("reset", 3) else { return };
        let rt = rt();
        let w = |args: Vec<String>| rt.block_on(run(&d, &args, &[]));
        w(reset_argv(ResetMode::Soft, "HEAD~1")).unwrap();
        assert_eq!(tu::message(&d, "HEAD"), "c2");
        assert!(
            git(&d, &["status", "--porcelain"])
                .unwrap()
                .contains("M  f.txt")
        );
        w(reset_argv(ResetMode::Mixed, "HEAD~1")).unwrap();
        assert_eq!(tu::message(&d, "HEAD"), "c1");
        assert!(
            git(&d, &["status", "--porcelain"])
                .unwrap()
                .contains(" M f.txt")
        );
        w(reset_argv(ResetMode::Hard, "HEAD")).unwrap();
        assert_eq!(git(&d, &["status", "--porcelain"]).unwrap(), "");
        assert_eq!(
            std::fs::read_to_string(d.join("f.txt")).unwrap(),
            "line 1\n"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// Cherry-pick (clean, a range, and a conflicting one that reports
    /// conflicts and leaves CHERRY_PICK_HEAD), revert (REVERT_HEAD on a
    /// conflict too).
    #[test]
    fn cherry_pick_and_revert() {
        let Some(d) = repo("pick", 1) else { return };
        git(&d, &["checkout", "-q", "-b", "side"]).unwrap();
        commit_line(&d, "s.txt", "s1", "s1").unwrap();
        commit_line(&d, "s.txt", "s2", "s2").unwrap();
        commit_line(&d, "t.txt", "t", "t").unwrap();
        let sha = |r: &str| git(&d, &["rev-parse", r]).unwrap().trim().to_string();
        let (s1, s2, t) = (sha("side~2"), sha("side~1"), sha("side"));
        git(&d, &["checkout", "-q", "main"]).unwrap();
        let rt = rt();
        let pick = |shas: Vec<String>| {
            rt.block_on(super::super::branch::integrate(
                &d,
                cherry_pick_argv(&shas),
                "cherry-pick".into(),
            ))
        };
        pick(vec![t.clone()]).unwrap();
        assert_eq!(tu::message(&d, "HEAD"), "t");
        pick(vec![s1, s2]).unwrap();
        assert_eq!(
            git(&d, &["log", "--format=%s", "-3"]).unwrap(),
            "s2\ns1\nt\n"
        );
        // Revert the last one.
        let head = sha("HEAD");
        let r = rt.block_on(revert(&d, &head)).unwrap();
        assert!(r.starts_with("revert "), "{r}");
        assert!(tu::message(&d, "HEAD").starts_with("Revert \"s2\""));
        // A conflicting pick: main changes f.txt's line, side too.
        git(&d, &["checkout", "-q", "-b", "other", "main~4"]).unwrap();
        std::fs::write(d.join("f.txt"), "other\n").unwrap();
        git(&d, &["commit", "-qam", "other"]).unwrap();
        let other = sha("HEAD");
        git(&d, &["checkout", "-q", "main"]).unwrap();
        std::fs::write(d.join("f.txt"), "mine\n").unwrap();
        git(&d, &["commit", "-qam", "mine"]).unwrap();
        let e = pick(vec![other]).unwrap_err();
        assert!(e.contains("conflicts"), "{e}");
        assert_eq!(in_progress(&d), Some("cherry-pick"));
        rt.block_on(abort_op(&d, "cherry-pick")).unwrap();
        assert_eq!(in_progress(&d), None);
        // A conflicting revert: revert `mine`'s parent change after a
        // later edit to the same line.
        std::fs::write(d.join("f.txt"), "mine again\n").unwrap();
        git(&d, &["commit", "-qam", "again"]).unwrap();
        let e = rt.block_on(revert(&d, &sha("HEAD~1"))).unwrap_err();
        assert!(e.contains("conflicts"), "{e}");
        assert_eq!(in_progress(&d), Some("revert"));
        rt.block_on(abort_op(&d, "revert")).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }
}
