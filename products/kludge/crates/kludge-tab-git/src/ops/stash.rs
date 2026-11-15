//! Stash: push with the popup's flags, pop / apply / drop on any
//! entry, rename.

use std::path::Path;

use super::{argv, last_line, run, run_raw};

/// The stash push popup's fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushOpts {
    /// `-m`; empty means git's `WIP on <branch>`.
    pub message: String,
    /// `--keep-index`: leave the staged changes in place.
    pub keep_index: bool,
    /// `--include-untracked`.
    pub include_untracked: bool,
    /// `--staged`: stash only what is staged.
    pub staged: bool,
}

/// `stash@{idx}`.
pub fn stash_ref(idx: usize) -> String {
    format!("stash@{{{idx}}}")
}

/// argv for a stash push with `o`.
pub fn push_argv(o: &PushOpts) -> Vec<String> {
    let mut a = argv(&["stash", "push"]);
    if o.keep_index {
        a.push("--keep-index".into());
    }
    if o.include_untracked {
        a.push("--include-untracked".into());
    }
    if o.staged {
        a.push("--staged".into());
    }
    if !o.message.trim().is_empty() {
        a.push("-m".into());
        a.push(o.message.trim().to_string());
    }
    a
}

/// argv for `pop` / `apply` / `drop` of `stash@{idx}`.
pub fn entry_argv(verb: &str, idx: usize) -> Vec<String> {
    vec!["stash".into(), verb.into(), stash_ref(idx)]
}

/// Run a stash push.
pub async fn push(repo: &Path, o: &PushOpts) -> Result<String, String> {
    let (ok, out, err) = run_raw(repo, &push_argv(o), &[]).await?;
    if !ok {
        return Err(format!(
            "git stash push failed: {}",
            last_line(&out, &err, "failed")
        ));
    }
    Ok(format!("stash: {}", last_line(&out, "", "pushed")))
}

/// Run `git stash <verb> stash@{idx}`.
pub async fn entry(repo: &Path, verb: &str, idx: usize) -> Result<String, String> {
    run(repo, &entry_argv(verb, idx), &[]).await?;
    let done = match verb {
        "pop" => "popped",
        "apply" => "applied",
        "drop" => "dropped",
        v => v,
    };
    Ok(format!("stash: {done} {}", stash_ref(idx)))
}

/// Rename `stash@{idx}` to `message`. git has no rename: this drops the
/// entry and stores its commit again with the new message (`git stash
/// drop` + `git stash store -m`), so it comes back as `stash@{0}`.
pub async fn rename(repo: &Path, idx: usize, message: &str) -> Result<String, String> {
    let r = stash_ref(idx);
    let sha = run(repo, &argv(&["rev-parse", &r]), &[])
        .await?
        .trim()
        .to_string();
    // Keep git's `On <branch>: ` prefix so the entry still names its branch.
    let subject = run(repo, &argv(&["log", "-g", "-1", "--format=%gs", &r]), &[])
        .await
        .unwrap_or_default();
    let message = renamed_subject(subject.trim(), message);
    run(repo, &entry_argv("drop", idx), &[]).await?;
    let store = argv(&["stash", "store", "-m", &message, &sha]);
    if let Err(e) = run(repo, &store, &[]).await {
        // Put it back unrenamed rather than lose it.
        let _ = run(repo, &argv(&["stash", "store", &sha]), &[]).await;
        return Err(e);
    }
    Ok(format!(
        "stash: renamed {r} (git stash drop + store - it is stash@{{0}} now)"
    ))
}

/// The reflog subject for a renamed entry: `On <branch>: <message>`,
/// the branch taken from the old subject (`WIP on x: ..` / `On x: ..`).
pub fn renamed_subject(old: &str, message: &str) -> String {
    let branch = old
        .strip_prefix("WIP on ")
        .or_else(|| old.strip_prefix("On "))
        .and_then(|rest| rest.split_once(": "))
        .map(|(b, _)| b);
    match branch {
        Some(b) => format!("On {b}: {message}"),
        None => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn push_argv_follows_the_flags() {
        assert_eq!(push_argv(&PushOpts::default()), ["stash", "push"]);
        let o = PushOpts {
            message: " wip ".into(),
            keep_index: true,
            include_untracked: true,
            staged: true,
        };
        assert_eq!(
            push_argv(&o),
            [
                "stash",
                "push",
                "--keep-index",
                "--include-untracked",
                "--staged",
                "-m",
                "wip"
            ]
        );
        assert_eq!(entry_argv("pop", 1), ["stash", "pop", "stash@{1}"]);
    }

    fn stash_list(d: &Path) -> Vec<String> {
        git(d, &["stash", "list", "--format=%gs"])
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn two_stashes(tag: &str) -> Option<std::path::PathBuf> {
        let d = repo(tag, 1)?;
        std::fs::write(d.join("f.txt"), "first\n").expect("fixture");
        git(&d, &["stash", "push", "-q", "-m", "one"]).expect("fixture");
        std::fs::write(d.join("f.txt"), "second\n").expect("fixture");
        git(&d, &["stash", "push", "-q", "-m", "two"]).expect("fixture");
        Some(d)
    }

    /// pop / apply / drop on the second entry (`stash@{1}`, "one").
    #[test]
    fn pop_apply_drop_act_on_the_chosen_entry() {
        let rt = rt();
        let Some(d) = two_stashes("stash-pop") else {
            return;
        };
        rt.block_on(entry(&d, "pop", 1)).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("f.txt")).unwrap(), "first\n");
        assert_eq!(stash_list(&d), ["On main: two"]);
        let _ = std::fs::remove_dir_all(d);

        let Some(d) = two_stashes("stash-apply") else {
            return;
        };
        rt.block_on(entry(&d, "apply", 1)).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("f.txt")).unwrap(), "first\n");
        assert_eq!(stash_list(&d).len(), 2, "apply keeps it");
        let _ = std::fs::remove_dir_all(d);

        let Some(d) = two_stashes("stash-drop") else {
            return;
        };
        rt.block_on(entry(&d, "drop", 1)).unwrap();
        assert_eq!(stash_list(&d), ["On main: two"]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Each push flag does what it says.
    #[test]
    fn push_with_each_flag() {
        let rt = rt();
        let Some(d) = repo("stash-flags", 1) else {
            return;
        };
        let status = |d: &Path| git(d, &["status", "--porcelain"]).unwrap();
        // --include-untracked takes the untracked file.
        std::fs::write(d.join("u.txt"), "u\n").unwrap();
        let o = PushOpts {
            message: "with untracked".into(),
            include_untracked: true,
            ..Default::default()
        };
        rt.block_on(push(&d, &o)).unwrap();
        assert!(!d.join("u.txt").exists());
        assert_eq!(stash_list(&d), ["On main: with untracked"]);
        // --keep-index: the staged change stays in the work tree.
        std::fs::write(d.join("f.txt"), "staged\n").unwrap();
        git(&d, &["add", "f.txt"]).unwrap();
        let o = PushOpts {
            keep_index: true,
            ..Default::default()
        };
        rt.block_on(push(&d, &o)).unwrap();
        assert!(status(&d).contains("M  f.txt"), "{}", status(&d));
        git(&d, &["reset", "-q", "--hard"]).unwrap();
        // --staged: only the staged file goes; the unstaged one stays.
        std::fs::write(d.join("g.txt"), "g\n").unwrap();
        git(&d, &["add", "g.txt"]).unwrap();
        git(&d, &["commit", "-q", "-m", "g"]).unwrap();
        std::fs::write(d.join("f.txt"), "staged only\n").unwrap();
        git(&d, &["add", "f.txt"]).unwrap();
        std::fs::write(d.join("g.txt"), "g changed\n").unwrap();
        let o = PushOpts {
            staged: true,
            message: "staged".into(),
            ..Default::default()
        };
        rt.block_on(push(&d, &o)).unwrap();
        let st = status(&d);
        assert!(st.contains(" M g.txt") && !st.contains("f.txt"), "{st}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn rename_keeps_the_content() {
        let rt = rt();
        let Some(d) = two_stashes("stash-rename") else {
            return;
        };
        let before = git(&d, &["stash", "show", "-p", "stash@{1}"]).unwrap();
        let msg = rt.block_on(rename(&d, 1, "renamed one")).unwrap();
        assert!(msg.contains("drop + store"), "{msg}");
        let list = stash_list(&d);
        assert_eq!(list, ["On main: renamed one", "On main: two"]);
        assert_eq!(renamed_subject("WIP on x: abc wip", "m"), "On x: m");
        assert_eq!(renamed_subject("odd", "m"), "m");
        assert_eq!(
            git(&d, &["stash", "show", "-p", "stash@{0}"]).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(d);
    }
}
