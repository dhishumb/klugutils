//! Worktrees (`w` in Branches) and submodules (`M` in Branches): the
//! listings and their writes. `Enter` on either makes it the tab's repo
//! (the tab does that: `follow_repo_of`).

use std::path::Path;

use super::{argv, run};

/// One `git worktree list --porcelain` entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: String,
    /// The checked-out commit (empty for a bare entry).
    pub head: String,
    /// The branch's short name, when one is checked out.
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
    /// The main worktree (the first entry): never removed.
    pub main: bool,
}

/// argv listing the worktrees.
pub fn list_argv() -> Vec<String> {
    argv(&["worktree", "list", "--porcelain"])
}

/// Parse [`list_argv`] output: blank-line separated blocks of
/// `worktree <path>` / `HEAD <sha>` / `branch refs/heads/<b>` /
/// `detached` / `bare` / `locked [reason]`.
pub fn parse_worktrees(text: &str) -> Vec<Worktree> {
    let mut out: Vec<Worktree> = Vec::new();
    let mut cur: Option<Worktree> = None;
    for l in text.lines() {
        if l.trim().is_empty() {
            if let Some(w) = cur.take() {
                out.push(w);
            }
            continue;
        }
        let (k, v) = l.split_once(' ').unwrap_or((l, ""));
        match k {
            "worktree" => {
                if let Some(w) = cur.take() {
                    out.push(w);
                }
                cur = Some(Worktree {
                    path: v.to_string(),
                    ..Worktree::default()
                });
            }
            _ => {
                let Some(w) = cur.as_mut() else { continue };
                match k {
                    "HEAD" => w.head = v.to_string(),
                    "branch" => {
                        w.branch = Some(v.strip_prefix("refs/heads/").unwrap_or(v).to_string())
                    }
                    "detached" => w.detached = true,
                    "bare" => w.bare = true,
                    "locked" => w.locked = true,
                    _ => {}
                }
            }
        }
    }
    if let Some(w) = cur {
        out.push(w);
    }
    if let Some(first) = out.first_mut() {
        first.main = true;
    }
    out
}

/// `a` in the worktree list: check `branch` out at `path`, creating the
/// branch (`-b`) when it doesn't exist yet.
pub fn add_argv(path: &str, branch: &str, new_branch: bool) -> Vec<String> {
    if new_branch {
        argv(&["worktree", "add", "-b", branch, path])
    } else {
        argv(&["worktree", "add", path, branch])
    }
}

/// `d` in the worktree list.
pub fn remove_argv(path: &str) -> Vec<String> {
    argv(&["worktree", "remove", path])
}

/// List the worktrees.
pub async fn list(repo: &Path) -> Result<Vec<Worktree>, String> {
    Ok(parse_worktrees(&run(repo, &list_argv(), &[]).await?))
}

/// One `git submodule status` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Submodule {
    pub path: String,
    pub sha: String,
    /// `' '` checked out at the recorded commit, `'-'` not initialized,
    /// `'+'` at another commit, `'U'` merge conflicts.
    pub state: char,
    /// `git describe` of the checked-out commit, when given.
    pub describe: String,
}

impl Submodule {
    /// `ok` / `not initialized` / `modified` / `conflict`.
    pub fn state_label(&self) -> &'static str {
        match self.state {
            '-' => "not initialized",
            '+' => "other commit",
            'U' => "conflict",
            _ => "ok",
        }
    }
}

/// argv listing the submodules.
pub fn submodules_argv() -> Vec<String> {
    argv(&["submodule", "status"])
}

/// Parse [`submodules_argv`] output: `<state><sha> <path>[ (<describe>)]`.
pub fn parse_submodules(text: &str) -> Vec<Submodule> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let mut chars = l.chars();
            let state = chars.next()?;
            let rest = chars.as_str();
            let (sha, rest) = rest.split_once(' ')?;
            let (path, describe) = match rest.rsplit_once(" (") {
                Some((p, d)) if d.ends_with(')') => (p, d.trim_end_matches(')')),
                _ => (rest, ""),
            };
            Some(Submodule {
                path: path.to_string(),
                sha: sha.to_string(),
                state,
                describe: describe.to_string(),
            })
        })
        .collect()
}

/// `u` in the submodule list: `submodule update --init -- <path>`.
pub fn submodule_update_argv(path: &str) -> Vec<String> {
    argv(&["submodule", "update", "--init", "--", path])
}

/// List the submodules (none without a `.gitmodules`).
pub async fn submodules(repo: &Path) -> Result<Vec<Submodule>, String> {
    Ok(parse_submodules(&run(repo, &submodules_argv(), &[]).await?))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn porcelain_and_status_parse() {
        let text = "worktree /r/main\nHEAD aaaa\nbranch refs/heads/main\n\n\
                    worktree /r/wt\nHEAD bbbb\ndetached\nlocked why\n\n";
        let w = parse_worktrees(text);
        assert_eq!(w.len(), 2);
        assert!(w[0].main && !w[1].main);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert!(w[1].detached && w[1].locked && w[1].branch.is_none());
        let s = parse_submodules(" 1111 lib/a (v1.0)\n-2222 lib/b\n+3333 lib c (heads/main)\n");
        assert_eq!(s.len(), 3);
        assert_eq!(
            (s[0].state, s[0].path.as_str(), s[0].describe.as_str()),
            (' ', "lib/a", "v1.0")
        );
        assert_eq!(s[1].state_label(), "not initialized");
        assert_eq!(s[2].path, "lib c");
        assert_eq!(
            add_argv("../x", "feat", true),
            ["worktree", "add", "-b", "feat", "../x"]
        );
        assert_eq!(
            add_argv("../x", "feat", false),
            ["worktree", "add", "../x", "feat"]
        );
        assert_eq!(remove_argv("../x"), ["worktree", "remove", "../x"]);
        assert_eq!(
            submodule_update_argv("lib/a"),
            ["submodule", "update", "--init", "--", "lib/a"]
        );
    }

    /// add (new branch and existing branch) / list / remove on a fixture.
    #[test]
    fn worktree_add_list_remove() {
        let Some(d) = repo("wt", 1) else { return };
        let rt = rt();
        let wt = d.with_file_name(format!("{}-wt", d.file_name().unwrap().to_string_lossy()));
        let p = wt.display().to_string();
        rt.block_on(run(&d, &add_argv(&p, "feat", true), &[]))
            .unwrap();
        let wts = rt.block_on(list(&d)).unwrap();
        assert_eq!(wts.len(), 2, "{wts:?}");
        assert_eq!(wts[1].branch.as_deref(), Some("feat"));
        assert!(wt.join("f.txt").exists());
        rt.block_on(run(&d, &remove_argv(&p), &[])).unwrap();
        assert_eq!(rt.block_on(list(&d)).unwrap().len(), 1);
        assert!(!wt.exists());
        let _ = std::fs::remove_dir_all(d);
    }
}
