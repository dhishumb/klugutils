//! A repository's pull request through `gh` (Unreleased). Offered only
//! when `gh` was found and the repository's remote is on the GitHub host
//! Pluck uses (Settings › Browser › GitHub host, else Ermine's extras,
//! else github.com: `github::resolve`, as Repos and Pull requests do);
//! otherwise the repo view says why in one line. Every call is `gh` with
//! `GH_HOST` set to that host and each value one `--flag=value` argument
//! (a title or a branch starting with `-` is never an option); the
//! repository is named (`--repo=host/owner/repo`), never guessed from the
//! folder. Pluck never runs `gh auth`.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::command::{self, Failure};
use crate::sources::github;

/// One `gh` call's time limit (a network call).
pub const GH_LIMIT: Duration = Duration::from_secs(20);

/// The repository on GitHub a remote names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhRepo {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl GhRepo {
    /// `host/owner/repo`, what `--repo` takes.
    pub fn spec(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.repo)
    }
}

/// The repository `remote_url` names, when it is on `host`; else why the
/// pull request actions are not offered (one line).
pub fn gh_repo(remote_url: Option<&str>, host: &str, gh_found: bool) -> Result<GhRepo, String> {
    if !gh_found {
        return Err("pull requests need gh (brew install gh, then gh auth login)".into());
    }
    let Some(url) = remote_url else {
        return Err("no remote: pull requests need a GitHub remote".into());
    };
    let Some((h, owner, repo)) = github::parse_remote(url) else {
        return Err("the remote is not a GitHub repository Pluck can read".into());
    };
    if !h.eq_ignore_ascii_case(host) {
        return Err(format!(
            "the remote is on {h}, not {host} (Settings › Browser › GitHub host)"
        ));
    }
    if !github::valid_name(&owner, true) || !github::valid_name(&repo, false) {
        return Err("the remote's owner or name is not one GitHub takes".into());
    }
    Ok(GhRepo {
        host: h,
        owner,
        repo,
    })
}

/// An open pull request of a branch.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OpenPr {
    pub number: u64,
    pub title: String,
    pub url: String,
}

/// `gh pr list` for the open pull request whose head is `branch`.
pub fn list_args(r: &GhRepo, branch: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "list".into(),
        format!("--repo={}", r.spec()),
        format!("--head={branch}"),
        "--state=open".into(),
        "--json=number,title,url".into(),
        "--limit=1".into(),
    ]
}

pub fn parse_list(json: &str) -> Result<Option<OpenPr>, String> {
    serde_json::from_str::<Vec<OpenPr>>(json.trim())
        .map(|v| v.into_iter().next())
        .map_err(|e| format!("gh pr list: {e}"))
}

/// `gh repo view` for the default branch (when the remote's HEAD is not
/// known locally).
pub fn default_branch_args(r: &GhRepo) -> Vec<String> {
    vec![
        "repo".into(),
        "view".into(),
        r.spec(),
        "--json=defaultBranchRef".into(),
        "--jq=.defaultBranchRef.name".into(),
    ]
}

/// `gh pr create`, every value one argument.
pub fn create_args(r: &GhRepo, base: &str, head: &str, title: &str, body: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "create".into(),
        format!("--repo={}", r.spec()),
        format!("--base={base}"),
        format!("--head={head}"),
        format!("--title={}", title.trim()),
        format!("--body={}", body.trim_end()),
    ]
}

/// The pull request's URL `gh pr create` printed (its last `https://`
/// line).
pub fn created_url(out: &str) -> Option<String> {
    out.lines()
        .map(str::trim)
        .rfind(|l| l.starts_with("https://") || l.starts_with("http://"))
        .map(str::to_string)
}

/// A title and body from the branch's commits (newest first, as `git
/// log` gives them): one commit, its subject and body; several, the
/// branch's name as words and a list of their subjects (gh's own rule).
pub fn prefill(branch: &str, commits: &[(String, String)]) -> (String, String) {
    match commits {
        [] => (words_of(branch), String::new()),
        [(subject, body)] => (subject.clone(), body.trim().to_string()),
        many => (
            words_of(branch),
            many.iter()
                .rev()
                .map(|(s, _)| format!("- {s}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

/// `feat/add-the-thing` → `Feat/add the thing` (`-` and `_` as spaces,
/// the first letter up).
fn words_of(branch: &str) -> String {
    let t: String = branch
        .chars()
        .map(|c| if c == '-' || c == '_' { ' ' } else { c })
        .collect();
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// `git log` for the commits a pull request would hold (subject NUL body,
/// records ended by RS).
pub fn log_args(base_ref: &str) -> Vec<String> {
    vec![
        "log".into(),
        "--max-count=30".into(),
        "--format=%s%x00%b%x1e".into(),
        format!("{base_ref}..HEAD"),
        "--".into(),
    ]
}

pub fn parse_log(text: &str) -> Vec<(String, String)> {
    text.split('\x1e')
        .filter_map(|r| {
            let r = r.trim_start_matches('\n');
            let (s, b) = r.split_once('\0')?;
            (!s.trim().is_empty()).then(|| (s.trim().to_string(), b.trim().to_string()))
        })
        .collect()
}

/// One `gh` read (`pr list`, `repo view`), bounded, in `cwd`, `GH_HOST`
/// set: stdout, or what went wrong in one line (no URL). Logged as the
/// verb, the exit code and the time.
pub fn gh_read(
    gh: &Path,
    env: &[(String, String)],
    host: &str,
    cwd: &Path,
    args: &[String],
) -> Result<String, String> {
    let mut env = env.to_vec();
    env.push(("GH_HOST".into(), host.to_string()));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let t = std::time::Instant::now();
    let (code, r) = command::run_group(
        gh,
        &a,
        &env,
        &super::git::UNSET,
        cwd,
        GH_LIMIT,
        super::git::READ_CAP,
    );
    say!(
        "folders: gh {} exit {} in {} ms",
        args.iter().take(2).cloned().collect::<Vec<_>>().join(" "),
        code.map_or("-".to_string(), |c| c.to_string()),
        t.elapsed().as_millis()
    );
    match r {
        Ok(o) => Ok(String::from_utf8_lossy(&o.bytes).into_owned()),
        Err(f @ Failure::Exit(_)) => Err(github::classify(code, &f).row(host)),
        Err(Failure::TimedOut) => Err(format!("gh did not answer in {} s", GH_LIMIT.as_secs())),
        Err(f) => Err(format!("gh: {f}")),
    }
}
