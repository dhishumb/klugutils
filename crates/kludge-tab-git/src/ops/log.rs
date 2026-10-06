//! The Log pane's listing: `git log --graph --all --decorate`, paged,
//! searchable and path-filtered.

use std::path::Path;

use super::{argv, run_raw};
use crate::git::cmd::Commit;

/// Rows per page: `G` / scrolling past the end loads this many more.
pub const PAGE: usize = 200;

/// What the Log pane lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogQuery {
    /// `/`: `--grep` text; `s/<text>` is `-S`, `a/<text>` the author.
    pub search: Option<String>,
    /// `f`: one path's history (`--follow`, so across renames).
    pub path: Option<String>,
    /// `M`: hide merge commits.
    pub no_merges: bool,
}

impl LogQuery {
    /// The pane title's filter note: ` /fix  f:src/x.rs  no merges`.
    pub fn describe(&self) -> String {
        let mut s = String::new();
        if let Some(q) = &self.search {
            s.push_str(&format!(" /{q}"));
        }
        if let Some(p) = &self.path {
            s.push_str(&format!(" f:{p}"));
        }
        if self.no_merges {
            s.push_str(" no merges");
        }
        s
    }
}

/// The search flag `/` text maps to.
pub fn search_args(q: &str) -> Vec<String> {
    if let Some(s) = q.strip_prefix("s/") {
        vec![format!("-S{s}")]
    } else if let Some(a) = q.strip_prefix("a/") {
        vec![format!("--author={a}"), "--regexp-ignore-case".into()]
    } else {
        vec![format!("--grep={q}"), "--regexp-ignore-case".into()]
    }
}

/// argv for the first `limit` commits of `q`. The graph spans every
/// ref (`--all`) unless a path filter asks for one file's history,
/// which follows renames from HEAD and draws no graph.
pub fn log_argv(q: &LogQuery, limit: usize) -> Vec<String> {
    let mut a = argv(&[
        "-c",
        "core.quotePath=false",
        "log",
        "--no-color",
        "--date=short",
        "--decorate=short",
        "--format=%x1f%h%x1f%H%x1f%an%x1f%ad%x1f%D%x1f%s",
    ]);
    a.push(format!("-n{limit}"));
    if q.path.is_none() {
        a.push("--graph".into());
        a.push("--all".into());
    }
    if q.no_merges {
        a.push("--no-merges".into());
    }
    if let Some(s) = q.search.as_deref().filter(|s| !s.is_empty()) {
        a.extend(search_args(s));
    }
    if let Some(p) = &q.path {
        a.push("--follow".into());
        a.push("--".into());
        a.push(p.clone());
    }
    a
}

/// Parse [`log_argv`] output. A line without the field separator is a
/// graph connector row (`|\`, `|/`): it becomes a row with only
/// `graph` set, which the cursor skips.
pub fn parse_log(text: &str) -> Vec<Commit> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|l| match l.split_once('\x1f') {
            Some((graph, rest)) => {
                let f: Vec<&str> = rest.splitn(6, '\x1f').collect();
                let get = |i: usize| f.get(i).copied().unwrap_or("").to_string();
                Commit {
                    graph: graph.trim_end().to_string(),
                    sha_short: get(0),
                    sha: get(1),
                    author: get(2),
                    date: get(3),
                    refs: get(4),
                    subject: get(5),
                }
            }
            None => Commit {
                graph: l.trim_end().to_string(),
                ..Commit::default()
            },
        })
        .collect()
}

/// Real commits in `rows` (connector rows excluded).
pub fn commit_count(rows: &[Commit]) -> usize {
    rows.iter().filter(|c| !c.sha_short.is_empty()).count()
}

/// Load the first `limit` commits of `q`; an unborn HEAD lists nothing.
pub async fn load(repo: &Path, q: &LogQuery, limit: usize) -> Result<Vec<Commit>, String> {
    let (ok, out, err) = run_raw(repo, &log_argv(q, limit), &[]).await?;
    if ok {
        return Ok(parse_log(&out));
    }
    let (head_ok, _, _) =
        run_raw(repo, &argv(&["rev-parse", "--verify", "-q", "HEAD"]), &[]).await?;
    if !head_ok {
        return Ok(Vec::new());
    }
    Err(format!("git log failed: {}", err.trim()))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    #[test]
    fn argv_follows_the_query() {
        let q = LogQuery::default();
        let a = log_argv(&q, 200);
        assert!(a.contains(&"--graph".to_string()) && a.contains(&"--all".to_string()));
        assert!(a.contains(&"-n200".to_string()));
        assert!(!a.contains(&"--no-merges".to_string()));
        let q = LogQuery {
            search: Some("s/needle".into()),
            path: Some("src/x.rs".into()),
            no_merges: true,
        };
        let a = log_argv(&q, 400);
        assert!(a.contains(&"-Sneedle".to_string()));
        assert!(a.contains(&"--no-merges".to_string()));
        assert!(
            !a.contains(&"--graph".to_string()),
            "file history has no graph"
        );
        assert_eq!(&a[a.len() - 3..], ["--follow", "--", "src/x.rs"]);
        assert_eq!(search_args("a/ann")[0], "--author=ann");
        assert_eq!(search_args("fix")[0], "--grep=fix");
        assert_eq!(q.describe(), " /s/needle f:src/x.rs no merges");
    }

    #[test]
    fn graph_lines_parse_into_rows() {
        let text = "* \x1fabc1234\x1fabc1234full\x1fann\x1f2026-01-01\x1fHEAD -> main\x1fmerge it\n\
                    |\\  \n\
                    | * \x1fdef5678\x1fdef5678full\x1fbob\x1f2026-01-01\x1f\x1fside\n\
                    |/  \n";
        let rows = parse_log(text);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].graph, "*");
        assert_eq!(rows[0].refs, "HEAD -> main");
        assert_eq!(rows[0].subject, "merge it");
        assert!(rows[1].sha_short.is_empty() && rows[1].graph == "|\\");
        assert_eq!(rows[2].graph, "| *");
        assert_eq!(commit_count(&rows), 2);
    }

    fn fixture_with_merge() -> Option<std::path::PathBuf> {
        let d = repo("log-merge", 2)?;
        git(&d, &["checkout", "-q", "-b", "side"]).expect("fixture");
        commit_line(&d, "s.txt", "s", "side work: needle here").expect("fixture");
        git(&d, &["checkout", "-q", "main"]).expect("fixture");
        commit_line(&d, "f.txt", "m", "main work").expect("fixture");
        git(&d, &["merge", "-q", "--no-ff", "--no-edit", "side"]).expect("fixture");
        Some(d)
    }

    /// The graph is ASCII, merges show and toggle off, search modes find
    /// their commits.
    #[test]
    fn graph_search_and_merges_toggle() {
        let Some(d) = fixture_with_merge() else {
            return;
        };
        let rt = rt();
        let rows = rt.block_on(load(&d, &LogQuery::default(), PAGE)).unwrap();
        assert!(rows.iter().all(|r| r.graph.is_ascii()), "{rows:?}");
        assert!(rows.iter().any(|r| r.subject.starts_with("Merge branch")));
        assert!(
            rows.iter().any(|r| r.sha_short.is_empty()),
            "connector rows"
        );
        let q = LogQuery {
            no_merges: true,
            ..Default::default()
        };
        let rows = rt.block_on(load(&d, &q, PAGE)).unwrap();
        assert!(!rows.iter().any(|r| r.subject.starts_with("Merge branch")));
        let find = |search: &str| {
            let q = LogQuery {
                search: Some(search.into()),
                ..Default::default()
            };
            let rows = rt.block_on(load(&d, &q, PAGE)).unwrap();
            rows.into_iter()
                .filter(|r| !r.sha_short.is_empty())
                .map(|r| r.subject)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            find("NEEDLE"),
            ["side work: needle here"],
            "--grep, any case"
        );
        // -S: the commit that added the string.
        assert_eq!(find("s/line 2"), ["c2"]);
        assert_eq!(find("a/T").len(), 5, "--author, any case");
        assert!(find("a/nobody").is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    /// File history follows a rename.
    #[test]
    fn path_filter_follows_a_rename() {
        let Some(d) = repo("log-follow", 2) else {
            return;
        };
        git(&d, &["mv", "f.txt", "g.txt"]).unwrap();
        git(&d, &["commit", "-q", "-m", "rename"]).unwrap();
        commit_line(&d, "g.txt", "after", "after rename").unwrap();
        commit_line(&d, "other.txt", "o", "unrelated").unwrap();
        let rt = rt();
        let q = LogQuery {
            path: Some("g.txt".into()),
            ..Default::default()
        };
        let subjects: Vec<String> = rt
            .block_on(load(&d, &q, PAGE))
            .unwrap()
            .into_iter()
            .map(|r| r.subject)
            .collect();
        assert_eq!(subjects, ["after rename", "rename", "c2", "c1"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn unborn_head_lists_nothing() {
        let d = dir("log-unborn");
        if git(&d, &["init", "-q", "-b", "main"]).is_none() {
            return;
        }
        let rows = rt().block_on(load(&d, &LogQuery::default(), PAGE)).unwrap();
        assert!(rows.is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
}
