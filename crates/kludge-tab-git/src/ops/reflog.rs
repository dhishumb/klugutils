//! The reflog (`Z` in the Log pane): `git reflog` listed in the Log
//! pane's place - `HEAD@{n}  action  subject` - so `g` can reset to
//! where HEAD was (lazygit's "undo").

use std::path::Path;

use super::{argv, run_raw};

/// The most entries listed (a 10k reflog renders windowed regardless).
pub const LIMIT: usize = 20_000;

/// One reflog entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// `HEAD@{n}`.
    pub selector: String,
    pub sha_short: String,
    pub sha: String,
    /// What moved HEAD: `commit`, `checkout`, `reset`, `rebase (finish)`...
    pub action: String,
    /// The rest of the reflog message.
    pub subject: String,
}

/// argv listing the first `limit` entries of HEAD's reflog.
pub fn reflog_argv(limit: usize) -> Vec<String> {
    let mut a = argv(&[
        "-c",
        "core.quotePath=false",
        "reflog",
        "show",
        "--no-color",
        "--format=%gd%x1f%h%x1f%H%x1f%gs",
    ]);
    a.push(format!("-n{limit}"));
    a
}

/// Parse [`reflog_argv`] output; `%gs` splits at its first `: ` into
/// action and subject (an entry without one is all action).
pub fn parse_reflog(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(4, '\x1f').collect();
            if f.len() < 4 {
                return None;
            }
            let (action, subject) = match f[3].split_once(": ") {
                Some((a, s)) => (a.to_string(), s.to_string()),
                None => (f[3].to_string(), String::new()),
            };
            Some(Entry {
                selector: f[0].to_string(),
                sha_short: f[1].to_string(),
                sha: f[2].to_string(),
                action,
                subject,
            })
        })
        .collect()
}

/// Load HEAD's reflog; an unborn HEAD lists nothing.
pub async fn load(repo: &Path) -> Result<Vec<Entry>, String> {
    let (ok, out, err) = run_raw(repo, &reflog_argv(LIMIT), &[]).await?;
    if ok {
        return Ok(parse_reflog(&out));
    }
    let (head_ok, _, _) =
        run_raw(repo, &argv(&["rev-parse", "--verify", "-q", "HEAD"]), &[]).await?;
    if !head_ok {
        return Ok(Vec::new());
    }
    Err(format!("git reflog failed: {}", err.trim()))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn parse_splits_action_and_subject() {
        let text = "HEAD@{0}\x1fabc1234\x1fabc1234full\x1freset: moving to HEAD~1\n\
                    HEAD@{1}\x1fdef5678\x1fdef5678full\x1fcommit: c2\n\
                    HEAD@{2}\x1f1111111\x1f1111111full\x1fclone\n";
        let e = parse_reflog(text);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].selector, "HEAD@{0}");
        assert_eq!(e[0].action, "reset");
        assert_eq!(e[0].subject, "moving to HEAD~1");
        assert_eq!(e[1].action, "commit");
        assert_eq!(e[1].subject, "c2");
        assert_eq!(e[2].action, "clone");
        assert_eq!(e[2].subject, "");
        assert!(reflog_argv(5).contains(&"-n5".to_string()));
    }

    #[test]
    fn a_fixture_reflog_lists_newest_first() {
        let Some(d) = repo("reflog", 3) else { return };
        let e = rt().block_on(load(&d)).unwrap();
        assert!(e.len() >= 3, "{e:?}");
        assert_eq!(e[0].selector, "HEAD@{0}");
        assert_eq!(e[0].subject, "c3");
        let head = git(&d, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(e[0].sha, head.trim());
        let empty = dir("reflog-unborn");
        git(&empty, &["init", "-q"]).unwrap();
        assert!(rt().block_on(load(&empty)).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(d);
        let _ = std::fs::remove_dir_all(empty);
    }
}
