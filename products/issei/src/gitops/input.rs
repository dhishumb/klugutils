//! What a person types (or pastes) when asked for a project's gitops:
//! a folder on disk, or the gitops repo itself by its URL. Pure: no
//! network, no git; the only filesystem look is whether a typed path
//! exists, which decides between `org/repo` and a relative folder.
//!
//! Accepted for a repo: `https://host/org/repo(.git)`, `http://…`,
//! `ssh://[user@]host[:port]/org/repo(.git)`, `git@host:org/repo(.git)`,
//! each with an optional browser suffix (`/tree/<branch>/<sub/folder>`,
//! `/blob/<branch>/<file>`, GitLab's `/-/tree/…`) or `#sub/folder`; and
//! `org/repo` (or `host.tld/org/repo`) when no such folder exists, on
//! the host of the project's own GitHub (default github.com). Text is
//! cleaned first ([`clean`]): the first line only, surrounding quotes,
//! a trailing slash, shell-escaped spaces.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// A GitHub repo (and where in it) named by what was typed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoRef {
    /// Lower case, no port.
    pub host: String,
    pub owner: String,
    pub repo: String,
    /// The branch (or tag) the URL named; `None` = the default branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    /// The folder in the repo (`""` = not named).
    pub sub: String,
}

impl RepoRef {
    /// `org/repo`.
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The repo's identity, for finding a clone of it: host, owner and
    /// name in lower case.
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.repo).to_ascii_lowercase()
    }

    /// `https://host/org/repo`.
    pub fn url(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.owner, self.repo)
    }

    /// The form that names this exact folder, for a message or the CLI:
    /// `https://host/org/repo/tree/<ref>/<sub>` with a ref, else
    /// `https://host/org/repo#<sub>`.
    pub fn typed(&self) -> String {
        match (&self.r#ref, self.sub.is_empty()) {
            (Some(r), true) => format!("{}/tree/{r}", self.url()),
            (Some(r), false) => format!("{}/tree/{r}/{}", self.url(), self.sub),
            (None, true) => self.url(),
            (None, false) => format!("{}#{}", self.url(), self.sub),
        }
    }

    /// The same repo with `sub` as its folder.
    pub fn at(&self, sub: &str) -> RepoRef {
        RepoRef {
            sub: sub.trim_matches('/').to_string(),
            ..self.clone()
        }
    }
}

/// What the text names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Nothing: no gitops (for now).
    Empty,
    /// A path on disk (made absolute; it may not exist).
    Folder(PathBuf),
    /// A repo.
    Repo(RepoRef),
}

/// Pasted or typed text, tidied: the first non-blank line, trimmed,
/// without surrounding quotes (`"…"`, `'…'`, `` `…` ``, `<…>`), and
/// with shell-escaped spaces (`my\ folder`) unescaped.
pub fn clean(raw: &str) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut s = line.to_string();
    loop {
        let t = s.trim();
        let stripped = [('"', '"'), ('\'', '\''), ('`', '`'), ('<', '>')]
            .iter()
            .find_map(|(a, b)| {
                (t.len() >= 2 && t.starts_with(*a) && t.ends_with(*b))
                    .then(|| t[1..t.len() - 1].to_string())
            });
        match stripped {
            Some(x) => s = x,
            None => {
                s = t.to_string();
                break;
            }
        }
    }
    if s.contains("\\ ") {
        s = s.replace("\\ ", " ");
    }
    s
}

/// Whether `s` is a GitHub-style owner or repo name.
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A branch or tag name git would take (one path segment here).
fn valid_ref(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && !s.ends_with('.')
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("@{")
        && !s
            .chars()
            .any(|c| c.is_control() || c == ' ' || "~^:?*[\\".contains(c))
}

/// A folder in a repo: segments, none empty, `.` or `..`.
fn valid_sub(p: &str) -> bool {
    p.is_empty()
        || (p.len() <= 1024
            && p.split('/').all(|s| {
                !s.is_empty() && s != "." && s != ".." && !s.chars().any(char::is_control)
            }))
}

/// Why text that looks like a repo cannot be read as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotRepo {
    /// Not a URL at all.
    NotUrl,
    /// A URL of a host that is not GitHub (GitLab, Bitbucket).
    NotGithub(String),
    /// A URL without `org/repo`, or with a name that cannot be one.
    Bad(String),
}

/// The host part, lower case, no port, no user.
fn host_of(authority: &str) -> String {
    let a = authority.rsplit('@').next().unwrap_or(authority);
    let a = a.split(':').next().unwrap_or(a);
    a.to_ascii_lowercase()
}

/// A git URL of any usual form → host and the path after it (no query,
/// fragment split off). `None` = not a URL.
fn split_url(s: &str) -> Option<(String, String, Option<String>)> {
    let (s, frag) = match s.split_once('#') {
        Some((a, f)) => (a, Some(f.trim_matches('/').to_string())),
        None => (s, None),
    };
    let s = s.split('?').next().unwrap_or(s);
    let lower = s.to_ascii_lowercase();
    for scheme in ["https://", "http://", "ssh://", "git://", "git+ssh://"] {
        if lower.starts_with(scheme) {
            let rest = &s[scheme.len()..];
            let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
            return Some((host_of(auth), path.to_string(), frag));
        }
    }
    // scp-like: `user@host:path` (a `:` before any `/`).
    if let Some((auth, path)) = s.split_once(':')
        && auth.contains('@')
        && !auth.contains('/')
        && !path.starts_with("//")
    {
        return Some((host_of(auth), path.to_string(), frag));
    }
    None
}

fn not_github(host: &str) -> bool {
    host.contains("gitlab") || host.contains("bitbucket") || host.contains("codeberg")
}

/// A repo URL → [`RepoRef`].
pub fn parse_url(s: &str) -> Result<RepoRef, NotRepo> {
    let (host, path, frag) = split_url(s).ok_or(NotRepo::NotUrl)?;
    let segs: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    if not_github(&host) || segs.contains(&"-") {
        return Err(NotRepo::NotGithub(host));
    }
    if host.is_empty() || segs.len() < 2 {
        return Err(NotRepo::Bad(format!(
            "{s}: no org/repo in it (a repo URL is https://{}/<org>/<repo>)",
            if host.is_empty() { "github.com" } else { &host }
        )));
    }
    let owner = segs[0].to_string();
    let repo = segs[1].strip_suffix(".git").unwrap_or(segs[1]).to_string();
    if !valid_name(&owner) || !valid_name(&repo) {
        return Err(NotRepo::Bad(format!(
            "{s}: `{owner}/{repo}` is not a repo name"
        )));
    }
    let mut r#ref = None;
    let mut sub = String::new();
    if segs.len() >= 4 && matches!(segs[2], "tree" | "blob") {
        r#ref = Some(segs[3].to_string());
        let mut rest: Vec<&str> = segs[4..].to_vec();
        // A file's link: its folder.
        if segs[2] == "blob" && rest.last().is_some_and(|l| l.contains('.')) {
            rest.pop();
        }
        sub = rest.join("/");
    }
    if let Some(f) = frag.filter(|f| !f.is_empty()) {
        sub = f;
    }
    if let Some(r) = &r#ref
        && !valid_ref(r)
    {
        return Err(NotRepo::Bad(format!("{s}: `{r}` is not a branch name")));
    }
    if !valid_sub(&sub) {
        return Err(NotRepo::Bad(format!("{s}: `{sub}` is not a folder path")));
    }
    Ok(RepoRef {
        host,
        owner,
        repo,
        r#ref,
        sub,
    })
}

/// The host of a remote URL (`git@github.example.test:o/r.git` →
/// `github.example.test`), for `org/repo` shorthand.
pub fn host_of_url(url: &str) -> Option<String> {
    split_url(url.trim())
        .map(|(h, _, _)| h)
        .filter(|h| !h.is_empty())
}

/// What a typed `org/repo[#sub]` (or `host.tld/org/repo…`) means, when
/// it is not a folder.
fn shorthand(s: &str, default_host: &str) -> Option<RepoRef> {
    let (body, _) = s.split_once('#').unwrap_or((s, ""));
    let segs: Vec<&str> = body.split('/').filter(|x| !x.is_empty()).collect();
    if body.starts_with(['.', '/', '~']) || segs.len() < 2 {
        return None;
    }
    if segs[0].contains('.') && segs.len() >= 3 {
        return parse_url(&format!("https://{s}")).ok();
    }
    if segs.len() == 2 || matches!(segs.get(2), Some(&"tree") | Some(&"blob")) {
        return parse_url(&format!("https://{default_host}/{s}")).ok();
    }
    None
}

/// `p` made absolute: `~` expanded, a relative path taken from `base`.
pub fn absolute(p: &str, base: &Path) -> PathBuf {
    let p = crate::projenv::expand_home(p);
    if p.is_absolute() { p } else { base.join(p) }
}

/// What `raw` names. `bases`: where a relative path is looked for, in
/// order (the current folder, the project's parent); the first is used
/// when it exists in none. `default_host`: `org/repo`'s host.
pub fn parse(raw: &str, bases: &[PathBuf], default_host: &str) -> Result<Input, String> {
    let s = clean(raw);
    if s.is_empty() {
        return Ok(Input::Empty);
    }
    let s = s.trim_end_matches('/').to_string();
    let s = if s.is_empty() { "/".to_string() } else { s };
    match parse_url(&s) {
        Ok(r) => return Ok(Input::Repo(r)),
        Err(NotRepo::NotGithub(host)) => {
            return Err(format!(
                "{host} is not GitHub: only GitHub repos are read remotely (through gh). Clone it yourself and enter its folder instead"
            ));
        }
        Err(NotRepo::Bad(e)) => return Err(e),
        Err(NotRepo::NotUrl) => {}
    }
    if let Some(rest) = s.strip_prefix("file://") {
        return Ok(Input::Folder(PathBuf::from(rest)));
    }
    let candidates: Vec<PathBuf> = bases.iter().map(|b| absolute(&s, b)).collect();
    if let Some(p) = candidates.iter().find(|p| p.exists()) {
        return Ok(Input::Folder(p.clone()));
    }
    if let Some(r) = shorthand(&s, default_host) {
        return Ok(Input::Repo(r));
    }
    Ok(Input::Folder(
        candidates
            .into_iter()
            .next()
            .unwrap_or_else(|| PathBuf::from(&s)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(host: &str, owner: &str, repo: &str, rf: Option<&str>, sub: &str) -> RepoRef {
        RepoRef {
            host: host.into(),
            owner: owner.into(),
            repo: repo.into(),
            r#ref: rf.map(String::from),
            sub: sub.into(),
        }
    }

    #[test]
    fn every_usual_url_form_names_the_repo() {
        let want = r("github.com", "acme", "gitops", None, "");
        for u in [
            "https://github.com/acme/gitops",
            "https://github.com/acme/gitops.git",
            "https://github.com/acme/gitops/",
            "http://github.com/acme/gitops",
            "HTTPS://GitHub.com/acme/gitops",
            "git@github.com:acme/gitops.git",
            "git@github.com:acme/gitops",
            "ssh://git@github.com/acme/gitops.git",
            "ssh://git@github.com:22/acme/gitops.git",
            "https://someone@github.com/acme/gitops.git",
            "https://github.com/acme/gitops?tab=readme",
        ] {
            assert_eq!(parse_url(u), Ok(want.clone()), "{u}");
        }
    }

    #[test]
    fn browser_suffixes_and_fragments_name_the_folder() {
        assert_eq!(
            parse_url("https://github.com/acme/gitops/tree/main/apps/svc-a"),
            Ok(r(
                "github.com",
                "acme",
                "gitops",
                Some("main"),
                "apps/svc-a"
            ))
        );
        assert_eq!(
            parse_url("https://github.com/acme/gitops/tree/main"),
            Ok(r("github.com", "acme", "gitops", Some("main"), ""))
        );
        assert_eq!(
            parse_url("https://github.com/acme/gitops/blob/main/apps/svc-a/values.yaml"),
            Ok(r(
                "github.com",
                "acme",
                "gitops",
                Some("main"),
                "apps/svc-a"
            ))
        );
        assert_eq!(
            parse_url("git@github.example.test:acme/gitops.git#apps/svc-a/"),
            Ok(r(
                "github.example.test",
                "acme",
                "gitops",
                None,
                "apps/svc-a"
            ))
        );
        let g = r("github.com", "acme", "gitops", Some("main"), "svc-a");
        assert_eq!(parse_url(&g.typed()), Ok(g.clone()));
        let g = r("github.com", "acme", "gitops", None, "svc-a");
        assert_eq!(g.typed(), "https://github.com/acme/gitops#svc-a");
        assert_eq!(parse_url(&g.typed()), Ok(g));
    }

    #[test]
    fn gitlab_and_bad_urls_are_said_plainly() {
        assert_eq!(
            parse_url("https://gitlab.example.test/acme/ops/-/tree/main/svc-a"),
            Err(NotRepo::NotGithub("gitlab.example.test".into()))
        );
        assert_eq!(
            parse_url("https://git.example.test/acme/ops/-/tree/main/svc-a"),
            Err(NotRepo::NotGithub("git.example.test".into()))
        );
        assert!(matches!(
            parse_url("https://github.com/acme"),
            Err(NotRepo::Bad(_))
        ));
        assert_eq!(parse_url("/tmp/x"), Err(NotRepo::NotUrl));
        assert_eq!(parse_url("acme/gitops"), Err(NotRepo::NotUrl));
        assert_eq!(parse_url("C:/x"), Err(NotRepo::NotUrl));
    }

    #[test]
    fn pasted_text_is_cleaned() {
        assert_eq!(
            clean("  \"https://github.com/acme/gitops\"\n"),
            "https://github.com/acme/gitops"
        );
        assert_eq!(clean("'~/src/gitops'"), "~/src/gitops");
        assert_eq!(clean("<https://x.test/a/b>"), "https://x.test/a/b");
        assert_eq!(clean("\n\n/a/b\nignored"), "/a/b");
        assert_eq!(clean("/Users/me/my\\ gitops"), "/Users/me/my gitops");
        assert_eq!(clean("   "), "");
    }

    #[test]
    fn org_repo_is_a_repo_only_when_no_such_folder_exists() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().to_path_buf();
        assert_eq!(
            parse(
                "acme/gitops",
                std::slice::from_ref(&base),
                "github.example.test"
            ),
            Ok(Input::Repo(r(
                "github.example.test",
                "acme",
                "gitops",
                None,
                ""
            )))
        );
        assert_eq!(
            parse(
                "acme/gitops#svc-a",
                std::slice::from_ref(&base),
                "github.com"
            ),
            Ok(Input::Repo(r(
                "github.com",
                "acme",
                "gitops",
                None,
                "svc-a"
            )))
        );
        assert_eq!(
            parse(
                "github.example.test/acme/gitops/",
                std::slice::from_ref(&base),
                "github.com"
            ),
            Ok(Input::Repo(r(
                "github.example.test",
                "acme",
                "gitops",
                None,
                ""
            )))
        );
        std::fs::create_dir_all(base.join("acme/gitops")).unwrap();
        assert_eq!(
            parse("acme/gitops/", std::slice::from_ref(&base), "github.com"),
            Ok(Input::Folder(base.join("acme/gitops")))
        );
        // Not there and not a repo name: a folder (the read says it is
        // missing).
        assert_eq!(
            parse("a/b/c", std::slice::from_ref(&base), "github.com"),
            Ok(Input::Folder(base.join("a/b/c")))
        );
        // The second base is tried too.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join("ops")).unwrap();
        assert_eq!(
            parse(
                "ops",
                &[base.clone(), other.path().to_path_buf()],
                "github.com"
            ),
            Ok(Input::Folder(other.path().join("ops")))
        );
        assert_eq!(
            parse(" \n", std::slice::from_ref(&base), "github.com"),
            Ok(Input::Empty)
        );
        assert!(
            parse("https://gitlab.com/acme/ops", &[base], "github.com")
                .unwrap_err()
                .contains("only GitHub repos are read remotely")
        );
    }

    #[test]
    fn the_host_of_a_remote() {
        assert_eq!(
            host_of_url("git@github.example.test:acme/x.git").as_deref(),
            Some("github.example.test")
        );
        assert_eq!(
            host_of_url("https://github.com/acme/x").as_deref(),
            Some("github.com")
        );
        assert_eq!(host_of_url("nope"), None);
    }
}
