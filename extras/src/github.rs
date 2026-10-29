//! GitHub URLs and git remotes, and the JSON `gh` prints. Pure parsing, no I/O.

use serde::Deserialize;

/// A repository named by a page URL, with the pull request number on a `/pull/N` page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub owner: String,
    pub repo: String,
    pub pr: Option<u64>,
}

/// First path segments that are GitHub pages, not owners.
const NOT_OWNERS: &[&str] = &[
    "about",
    "account",
    "apps",
    "codespaces",
    "collections",
    "dashboard",
    "enterprise",
    "enterprises",
    "explore",
    "features",
    "issues",
    "login",
    "marketplace",
    "new",
    "notifications",
    "orgs",
    "organizations",
    "pulls",
    "search",
    "settings",
    "sponsors",
    "topics",
    "trending",
    "users",
];

/// `scheme://[user@]host[:port]/path` split into the lowercase host and the path (without
/// query or fragment). `None` for anything else.
fn host_and_path(url: &str) -> Option<(String, &str)> {
    let (_, rest) = url.split_once("://")?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host);
    Some((host.to_ascii_lowercase(), path))
}

fn strip_git(repo: &str) -> &str {
    repo.strip_suffix(".git").unwrap_or(repo)
}

/// The repository a page on `host` (`github.com`, or a GitHub Enterprise host) shows:
/// `https://<host>/<owner>/<repo>[/...]`; `/pull/N` also names the pull request.
pub fn parse_url(url: &str, host: &str) -> Option<RepoRef> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let (h, path) = host_and_path(url)?;
    let host = host.to_ascii_lowercase();
    if h != host && h != format!("www.{host}") {
        return None;
    }
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let (owner, repo) = (*segs.first()?, strip_git(segs.get(1)?));
    if NOT_OWNERS.contains(&owner.to_ascii_lowercase().as_str()) || repo.is_empty() {
        return None;
    }
    let pr = match (segs.get(2), segs.get(3)) {
        (Some(&"pull"), Some(n)) => n.parse().ok(),
        _ => None,
    };
    Some(RepoRef {
        owner: owner.to_string(),
        repo: repo.to_string(),
        pr,
    })
}

/// A git remote URL as `(host, owner, repo)`, the host lowercase: `git@host:o/r.git`,
/// `https://host/o/r(.git)`, `ssh://git@host[:port]/o/r.git`, `git://host/o/r`.
pub fn parse_remote(remote: &str) -> Option<(String, String, String)> {
    let remote = remote.trim();
    let (host, path) = if remote.contains("://") {
        host_and_path(remote)?
    } else {
        // scp-like syntax: [user@]host:path
        let (left, path) = remote.split_once(':')?;
        let host = left.rsplit('@').next().unwrap_or(left);
        if host.is_empty() || host.contains('/') {
            return None;
        }
        (host.to_ascii_lowercase(), path)
    };
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() != 2 {
        return None;
    }
    let repo = strip_git(segs[1]);
    (!repo.is_empty()).then(|| (host, segs[0].to_string(), repo.to_string()))
}

/// One row of `gh search prs --json number,title,repository,url,updatedAt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pr {
    /// `owner/repo`.
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// RFC 3339, as GitHub sends it.
    pub updated: String,
}

#[derive(Deserialize)]
struct GhPr {
    number: u64,
    title: String,
    url: String,
    #[serde(rename = "updatedAt", default)]
    updated_at: String,
    repository: GhRepo,
}

#[derive(Deserialize)]
struct GhRepo {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

/// `gh search prs --json ...` output, newest first.
pub fn parse_prs(json: &str) -> Result<Vec<Pr>, String> {
    let rows: Vec<GhPr> =
        serde_json::from_str(json).map_err(|e| format!("unexpected gh output: {e}"))?;
    let mut prs: Vec<Pr> = rows
        .into_iter()
        .map(|r| Pr {
            repo: r.repository.name_with_owner,
            number: r.number,
            title: r.title,
            url: r.url,
            updated: r.updated_at,
        })
        .collect();
    // RFC 3339 in UTC (`...Z`) sorts as text.
    prs.sort_by(|a, b| b.updated.cmp(&a.updated));
    Ok(prs)
}

/// The hosts `gh auth status --json hosts` reports a working login for.
pub fn parse_auth_hosts(json: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let Some(hosts) = v.get("hosts").and_then(|h| h.as_object()) else {
        return Vec::new();
    };
    let mut out: Vec<String> = hosts
        .iter()
        .filter(|(_, accounts)| {
            accounts.as_array().is_some_and(|a| {
                a.iter()
                    .any(|acc| acc.get("state").and_then(|s| s.as_str()) == Some("success"))
            })
        })
        .map(|(h, _)| h.clone())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(owner: &str, repo: &str, pr: Option<u64>) -> Option<RepoRef> {
        Some(RepoRef {
            owner: owner.into(),
            repo: repo.into(),
            pr,
        })
    }

    #[test]
    fn github_urls() {
        let h = "github.com";
        assert_eq!(parse_url("https://github.com/o/r", h), r("o", "r", None));
        assert_eq!(parse_url("https://github.com/o/r/", h), r("o", "r", None));
        assert_eq!(
            parse_url("https://github.com/o/r.git", h),
            r("o", "r", None)
        );
        assert_eq!(
            parse_url("https://www.github.com/o/r", h),
            r("o", "r", None)
        );
        assert_eq!(parse_url("https://GitHub.com/O/R", h), r("O", "R", None));
        assert_eq!(
            parse_url("https://github.com/o/r/tree/main/src", h),
            r("o", "r", None)
        );
        assert_eq!(
            parse_url("https://github.com/o/r/blob/main/README.md#L3", h),
            r("o", "r", None)
        );
        assert_eq!(
            parse_url("https://github.com/o/r/pull/42", h),
            r("o", "r", Some(42))
        );
        assert_eq!(
            parse_url("https://github.com/o/r/pull/42/files?w=1", h),
            r("o", "r", Some(42))
        );
        assert_eq!(
            parse_url("https://github.com/o/r/pulls", h),
            r("o", "r", None)
        );
        assert_eq!(
            parse_url("https://github.com/o/r/issues/7", h),
            r("o", "r", None)
        );
        assert_eq!(
            parse_url("https://github.com/o/r?tab=x", h),
            r("o", "r", None)
        );
    }

    #[test]
    fn enterprise_urls() {
        let h = "git.corp.example";
        assert_eq!(
            parse_url("https://git.corp.example/team/svc/pull/9", h),
            r("team", "svc", Some(9))
        );
        assert_eq!(parse_url("https://github.com/o/r", h), None);
        assert_eq!(
            parse_url("https://git.corp.example/o/r", "github.com"),
            None
        );
    }

    #[test]
    fn not_repositories() {
        let h = "github.com";
        for url in [
            "https://github.com/",
            "https://github.com/o",
            "https://github.com/pulls",
            "https://github.com/notifications",
            "https://github.com/orgs/o/repos",
            "https://github.com/settings/profile",
            "https://github.com/search?q=x",
            "https://gist.github.com/o/abc",
            "https://example.com/o/r",
            "https://github.com.evil.example/o/r",
            "ermine://start",
            "about:blank",
            "",
        ] {
            assert_eq!(parse_url(url, h), None, "{url}");
        }
    }

    #[test]
    fn remotes() {
        let want = Some(("github.com".to_string(), "o".to_string(), "r".to_string()));
        for remote in [
            "git@github.com:o/r.git",
            "git@github.com:o/r",
            "github.com:o/r.git",
            "https://github.com/o/r.git",
            "https://github.com/o/r",
            "https://github.com/o/r/",
            "https://user@github.com/o/r.git",
            "ssh://git@github.com/o/r.git",
            "ssh://git@github.com:22/o/r.git",
            "git://github.com/o/r",
            "  git@GitHub.com:o/r.git\n",
        ] {
            assert_eq!(parse_remote(remote), want, "{remote}");
        }
        assert_eq!(
            parse_remote("git@git.corp.example:team/svc.git"),
            Some(("git.corp.example".into(), "team".into(), "svc".into()))
        );
        assert_eq!(parse_remote("/local/path/repo"), None);
        assert_eq!(parse_remote("https://github.com/o"), None);
        assert_eq!(parse_remote("https://gitlab.com/group/sub/r.git"), None);
    }

    const PRS: &str = r#"[
      {"number": 12, "title": "Older", "url": "https://github.com/o/a/pull/12",
       "updatedAt": "2026-10-01T10:00:00Z",
       "repository": {"name": "a", "nameWithOwner": "o/a"}},
      {"number": 7, "title": "Newest", "url": "https://github.com/o/b/pull/7",
       "updatedAt": "2026-10-27T09:30:00Z",
       "repository": {"name": "b", "nameWithOwner": "o/b"}}
    ]"#;

    #[test]
    fn gh_json() {
        let prs = parse_prs(PRS).unwrap();
        assert_eq!(prs.len(), 2);
        assert_eq!(
            prs[0],
            Pr {
                repo: "o/b".into(),
                number: 7,
                title: "Newest".into(),
                url: "https://github.com/o/b/pull/7".into(),
                updated: "2026-10-27T09:30:00Z".into(),
            }
        );
        assert_eq!(prs[1].number, 12);
        assert!(parse_prs("[]").unwrap().is_empty());
        assert!(parse_prs("not json").is_err());
        assert!(parse_prs(r#"[{"number": 1}]"#).is_err());
    }

    #[test]
    fn gh_auth_hosts() {
        let json = r#"{"hosts": {
          "github.com": [{"state": "success", "active": true, "host": "github.com"}],
          "git.corp.example": [{"state": "error", "active": true}],
          "ghe.example": [{"state": "error"}, {"state": "success"}]
        }}"#;
        assert_eq!(parse_auth_hosts(json), vec!["ghe.example", "github.com"]);
        assert!(parse_auth_hosts("{}").is_empty());
        assert!(parse_auth_hosts("garbage").is_empty());
    }
}
