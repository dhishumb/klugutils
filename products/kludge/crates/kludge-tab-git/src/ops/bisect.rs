//! Bisect (`B` in the Log pane): start with the cursor commit as bad and
//! a prompted good one, then `g` / `b` / `s` mark the commit under test
//! good / bad / skipped and `R` resets. Every step reports what git is
//! testing now and how many steps are left, for the Log pane's title.

use std::path::Path;

use super::{argv, last_line, run_raw};

/// Where a bisect stands (the Log pane's title says it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The short id of the commit checked out for testing.
    pub testing: Option<String>,
    /// git's "roughly N steps" estimate.
    pub steps: Option<u32>,
    /// Set once git names the first bad commit (short id).
    pub first_bad: Option<String>,
}

impl State {
    /// `bisect: testing <sha> (N steps left)`, or the verdict.
    pub fn header(&self) -> String {
        if let Some(bad) = &self.first_bad {
            return format!("bisect: {bad} is the first bad commit - R resets");
        }
        let sha = self.testing.as_deref().unwrap_or("?");
        match self.steps {
            Some(n) => format!(
                "bisect: testing {sha} ({n} step{} left)",
                if n == 1 { "" } else { "s" }
            ),
            None => format!("bisect: testing {sha}"),
        }
    }
}

/// What a bisect command reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// `None` after `reset` (no bisect any more).
    pub state: Option<State>,
    /// A line for the status row.
    pub msg: String,
}

/// `B`: start with `bad` (the cursor commit) and `good`.
pub fn start_argv(bad: &str, good: &str) -> Vec<String> {
    argv(&["bisect", "start", bad, good])
}

/// `g` / `b` / `s` / `R`: `good` / `bad` / `skip` / `reset`.
pub fn mark_argv(verb: &str) -> Vec<String> {
    argv(&["bisect", verb])
}

/// `(steps, first bad)` from git's bisect chatter: `Bisecting: 3
/// revisions left to test after this (roughly 2 steps)` / `<sha> is
/// the first bad commit` (git 2.56 quotes the term: `<sha> is the first
/// 'bad' commit`).
pub fn parse_output(out: &str) -> (Option<u32>, Option<String>) {
    let mut steps = None;
    let mut first_bad = None;
    for l in out.lines() {
        if let Some(i) = l.find("(roughly ") {
            steps = l[i + 9..]
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok());
        }
        if let Some(sha) = l
            .strip_suffix(" is the first bad commit")
            .or_else(|| l.strip_suffix(" is the first 'bad' commit"))
        {
            first_bad = Some(sha.trim().chars().take(8).collect());
        }
    }
    (steps, first_bad)
}

/// Whether a bisect is in progress (`BISECT_START` in the git dir).
/// Stats only: it runs every refresh.
pub fn active(repo: &Path) -> bool {
    crate::git::repo::resolve_gitdir(repo).is_some_and(|g| g.join("BISECT_START").exists())
}

/// The short id of HEAD.
pub async fn head_short(repo: &Path) -> Option<String> {
    let (ok, out, _) = run_raw(repo, &argv(&["rev-parse", "--short", "HEAD"]), &[])
        .await
        .ok()?;
    ok.then(|| out.trim().to_string())
}

/// Run a bisect command and report where it stands now.
pub async fn run(repo: &Path, args: &[String]) -> Result<Report, String> {
    let (ok, out, err) = run_raw(repo, args, &[]).await?;
    let verb = args.get(1).map(String::as_str).unwrap_or("bisect");
    if !ok {
        return Err(format!(
            "bisect {verb}: {}",
            last_line("", &err, &last_line(&out, "", "failed"))
        ));
    }
    if verb == "reset" {
        return Ok(Report {
            state: None,
            msg: format!("bisect reset: {}", last_line(&out, &err, "done")),
        });
    }
    let (steps, first_bad) = parse_output(&format!("{out}\n{err}"));
    let testing = head_short(repo).await;
    let state = State {
        testing,
        steps,
        first_bad,
    };
    Ok(Report {
        msg: state.header(),
        state: Some(state),
    })
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn output_and_header() {
        let (s, b) = parse_output(
            "Bisecting: 3 revisions left to test after this (roughly 2 steps)\n[abc] c5\n",
        );
        assert_eq!((s, b.as_deref()), (Some(2), None));
        let (_, b) = parse_output("0123456789abcdef is the first bad commit\ncommit ...\n");
        assert_eq!(b.as_deref(), Some("01234567"));
        // git 2.56 quotes the term.
        let (_, b) = parse_output("0123456789abcdef is the first 'bad' commit\ncommit ...\n");
        assert_eq!(b.as_deref(), Some("01234567"));
        let st = State {
            testing: Some("abc1234".into()),
            steps: Some(2),
            first_bad: None,
        };
        assert_eq!(st.header(), "bisect: testing abc1234 (2 steps left)");
        assert_eq!(start_argv("b", "g"), ["bisect", "start", "b", "g"]);
        assert_eq!(mark_argv("skip"), ["bisect", "skip"]);
    }

    /// start / good / bad / skip / reset over 8 commits; `c5` is the
    /// first one whose `f.txt` has `line 5`.
    #[test]
    fn bisect_finds_the_first_bad_commit() {
        let Some(d) = repo("bisect", 8) else { return };
        let rt = rt();
        let bad_at = git(&d, &["rev-parse", "--short", "HEAD~3"]).unwrap();
        let r = rt.block_on(run(&d, &start_argv("HEAD", "HEAD~7"))).unwrap();
        assert!(active(&d));
        let mut st = r.state.unwrap();
        assert!(st.steps.is_some() && st.testing.is_some(), "{st:?}");
        let mut guard = 0;
        while st.first_bad.is_none() {
            guard += 1;
            assert!(guard < 10, "{st:?}");
            let text = std::fs::read_to_string(d.join("f.txt")).unwrap();
            let verb = if text.contains("line 5") {
                "bad"
            } else {
                "good"
            };
            st = rt
                .block_on(run(&d, &mark_argv(verb)))
                .unwrap()
                .state
                .unwrap();
        }
        assert!(
            bad_at.trim().starts_with(st.first_bad.as_deref().unwrap())
                || st.first_bad.as_deref().unwrap().starts_with(bad_at.trim()),
            "{st:?} vs {bad_at}"
        );
        let r = rt.block_on(run(&d, &mark_argv("reset"))).unwrap();
        assert!(r.state.is_none() && !active(&d));
        // skip: a step that skips still reports a commit under test.
        rt.block_on(run(&d, &start_argv("HEAD", "HEAD~7"))).unwrap();
        let st = rt
            .block_on(run(&d, &mark_argv("skip")))
            .unwrap()
            .state
            .unwrap();
        assert!(st.testing.is_some(), "{st:?}");
        rt.block_on(run(&d, &mark_argv("reset"))).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }
}
