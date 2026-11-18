//! `issei story find`: look issues up in Jira without storing them. A
//! query is a key (any case), an issue URL, `@<userid>` (the assignee)
//! or `@me`. Every request goes through [`jira::get`].
//!
//! Cloud and Server / Data Center differ in two places, so the site is
//! asked first (`/rest/api/2/serverInfo`, else the host: `*.atlassian.net`
//! is Cloud): the search path (Cloud's `/search/jql`, the old `/search`
//! elsewhere) and who an assignee is (Cloud: an account id, found from an
//! email or a name through `/user/search?query=`; Server: the username,
//! found from an email through `/user/search?username=`).

use crate::config::WorkConfig;

use super::{
    jira::{self, JiraRef},
    story_api,
};

/// The most rows a search returns.
pub const LIMIT: usize = 50;

/// What was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    /// One issue, by key or URL.
    Key(JiraRef),
    /// The issues assigned to this user id (as typed, without the `@`).
    Assignee(String),
    /// The issues assigned to whoever the credentials are.
    Me,
}

/// `@me`, `@<userid>`, else a key or an issue URL; `None` is a usage error.
pub fn parse_query(s: &str) -> Option<Query> {
    let s = s.trim();
    if let Some(who) = s.strip_prefix('@') {
        let who = who.trim();
        if who.is_empty() || who.chars().any(char::is_whitespace) || who.contains('"') {
            return None;
        }
        return Some(if who.eq_ignore_ascii_case("me") {
            Query::Me
        } else {
            Query::Assignee(who.to_string())
        });
    }
    jira::parse_ref(s).map(Query::Key)
}

/// One issue found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub key: String,
    pub summary: String,
    pub status: Option<String>,
    pub issue_type: Option<String>,
    /// The assignee's display name.
    pub assignee: Option<String>,
    /// RFC 3339, UTC (Jira's own text when it does not parse).
    pub updated: Option<String>,
    pub url: String,
}

/// Why a find failed; [`FindError::code`] is the exit code.
#[derive(Debug)]
pub enum FindError {
    /// No Jira site or token, or Jira refused the credentials (exit 3).
    Auth(String),
    /// No such issue or user (exit 1).
    NotFound(String),
    /// Anything else (exit 1).
    Other(anyhow::Error),
}

impl FindError {
    pub fn code(&self) -> i32 {
        match self {
            Self::Auth(_) => 3,
            Self::NotFound(_) | Self::Other(_) => 1,
        }
    }
}

impl std::fmt::Display for FindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth(m) | Self::NotFound(m) => f.write_str(m),
            Self::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl From<anyhow::Error> for FindError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

/// The fields a row needs.
const FIELDS: &str = "summary,status,issuetype,assignee,updated";

/// Run `q`. `all` keeps done issues in a search (a key is found
/// whatever its status). `store` is the store root for the story API's
/// token, when a key goes through the API.
pub async fn find(
    cfg: &WorkConfig,
    q: &Query,
    all: bool,
    store: Option<&std::path::Path>,
) -> Result<Vec<Found>, FindError> {
    match q {
        Query::Key(r) => find_key(cfg, r, store).await.map(|f| vec![f]),
        Query::Me => search(cfg, &jira_site(cfg, None)?, "currentUser()", all).await,
        Query::Assignee(who) => {
            let site = jira_site(cfg, None)?;
            let cloud = is_cloud(cfg, &site).await?;
            let user = resolve_user(cfg, &site, cloud, who).await?;
            search(cfg, &site, &jql_string(&user), all).await
        }
    }
}

/// Whether Jira itself is set (a *jira url* and a *jira token*): what a
/// search needs. The story API alone is not enough.
pub fn jira_ready(cfg: &WorkConfig) -> bool {
    !cfg.jira_url.trim().is_empty() && !cfg.jira_token.trim().is_empty()
}

/// The Jira site and a token, or the exit-3 error naming what is missing.
fn jira_site(cfg: &WorkConfig, r: Option<&JiraRef>) -> Result<String, FindError> {
    let none = JiraRef {
        base: None,
        key: String::new(),
    };
    let Some(site) = jira::site(cfg, r.unwrap_or(&none)) else {
        return Err(FindError::Auth(
            "no Jira URL in Settings (work: jira url); a search needs Jira itself".into(),
        ));
    };
    if cfg.jira_token.trim().is_empty() {
        return Err(FindError::Auth(
            "no Jira token in Settings (work: jira token); set it with `issei token set --jira -`"
                .into(),
        ));
    }
    Ok(site)
}

/// `GET` and the parsed body, with 401 / 403 as [`FindError::Auth`].
async fn get_json(cfg: &WorkConfig, url: &str) -> Result<(u16, serde_json::Value), FindError> {
    let (status, body) = jira::get(cfg, url).await?;
    if status == 401 || status == 403 {
        return Err(FindError::Auth(format!(
            "{} (HTTP {status})",
            jira::status_hint(status)
        )));
    }
    let v = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    Ok((status, v))
}

/// Jira's own words for a failed call (`errorMessages`, `errors`).
fn jira_says(v: &serde_json::Value) -> Option<String> {
    let mut out: Vec<String> = v["errorMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str().map(str::to_string))
        .collect();
    if let Some(o) = v["errors"].as_object() {
        out.extend(o.values().filter_map(|m| m.as_str().map(str::to_string)));
    }
    (!out.is_empty()).then(|| out.join("; "))
}

/// One issue: Jira when it is set up (every field), else the story API
/// (no assignee or updated), else exit 3.
async fn find_key(
    cfg: &WorkConfig,
    r: &JiraRef,
    store: Option<&std::path::Path>,
) -> Result<Found, FindError> {
    let jira_ready = jira::site(cfg, r).is_some() && !cfg.jira_token.trim().is_empty();
    if !jira_ready && story_api::is_set(cfg) {
        let src = story_api::source(cfg, r).map_err(FindError::Auth)?;
        let f = story_api::fetch(cfg, &src, &r.key, store)
            .await
            .map_err(|e| {
                let m = format!("{e:#}");
                if m.contains("HTTP 401") || m.contains("HTTP 403") {
                    FindError::Auth(m)
                } else if m.contains("HTTP 404") {
                    FindError::NotFound(format!("no issue {}", r.key))
                } else {
                    FindError::Other(e)
                }
            })?;
        return Ok(Found {
            key: f.key,
            summary: f.summary,
            status: f.status,
            issue_type: f.issue_type,
            assignee: None,
            updated: None,
            url: f.url,
        });
    }
    let site = jira_site(cfg, Some(r))?;
    let url = format!("{site}/rest/api/2/issue/{}?fields={FIELDS}", r.key);
    let (status, v) = get_json(cfg, &url).await?;
    if status == 404 {
        return Err(FindError::NotFound(format!(
            "no issue {} (or no permission to see it)",
            r.key
        )));
    }
    if !(200..300).contains(&status) {
        return Err(FindError::Other(anyhow::anyhow!(
            "{} (HTTP {status} for {})",
            jira_says(&v).unwrap_or_else(|| jira::status_hint(status).into()),
            r.key
        )));
    }
    Ok(row(&site, &v))
}

/// Whether the site is Jira Cloud: `serverInfo`'s `deploymentType`,
/// else the host.
async fn is_cloud(cfg: &WorkConfig, site: &str) -> Result<bool, FindError> {
    let by_host = super::oauth::host_of(site).ends_with(".atlassian.net");
    match get_json(cfg, &format!("{site}/rest/api/2/serverInfo")).await {
        Ok((s, v)) if (200..300).contains(&s) => Ok(match v["deploymentType"].as_str() {
            Some(t) => t.eq_ignore_ascii_case("cloud"),
            None => by_host,
        }),
        Ok(_) => Ok(by_host),
        Err(e @ FindError::Auth(_)) => Err(e),
        Err(_) => Ok(by_host),
    }
}

/// Whether `s` reads as a Cloud account id (`557058:…`, or 24+ hex).
fn is_account_id(s: &str) -> bool {
    (s.contains(':') && !s.contains('@'))
        || (s.len() >= 24 && s.chars().all(|c| c.is_ascii_hexdigit()))
}

/// What goes after `assignee =` for `who`: Cloud wants an account id,
/// Server a username. A name or an email is looked up; one exact match
/// (account id, username, email or display name, any case) or a single
/// result wins, else not found.
async fn resolve_user(
    cfg: &WorkConfig,
    site: &str,
    cloud: bool,
    who: &str,
) -> Result<String, FindError> {
    if cloud && is_account_id(who) {
        return Ok(who.to_string());
    }
    if !cloud && !who.contains('@') {
        // Server takes the username as is; an unknown one is Jira's 400.
        return Ok(who.to_string());
    }
    let param = if cloud { "query" } else { "username" };
    let url = reqwest::Url::parse_with_params(
        &format!("{site}/rest/api/2/user/search"),
        &[(param, who), ("maxResults", "20")],
    )
    .map_err(|e| FindError::Other(e.into()))?;
    let (status, v) = get_json(cfg, url.as_str()).await?;
    if !(200..300).contains(&status) {
        return Err(FindError::Other(anyhow::anyhow!(
            "{} (HTTP {status} looking up @{who})",
            jira_says(&v).unwrap_or_else(|| jira::status_hint(status).into())
        )));
    }
    let users = v.as_array().cloned().unwrap_or_default();
    let id_of = |u: &serde_json::Value| {
        let k = if cloud { "accountId" } else { "name" };
        u[k].as_str().map(str::to_string)
    };
    let exact: Vec<&serde_json::Value> = users
        .iter()
        .filter(|u| {
            ["accountId", "name", "key", "emailAddress", "displayName"]
                .iter()
                .any(|k| u[*k].as_str().is_some_and(|x| x.eq_ignore_ascii_case(who)))
        })
        .collect();
    let pick = match (exact.as_slice(), users.as_slice()) {
        ([one], _) => id_of(one),
        ([], [one]) => id_of(one),
        _ => None,
    };
    pick.ok_or_else(|| {
        FindError::NotFound(if users.is_empty() {
            format!("no Jira user matches @{who}")
        } else {
            format!(
                "{} Jira users match @{who}; use the email or the {}",
                users.len(),
                if cloud { "account id" } else { "username" }
            )
        })
    })
}

/// A JQL string literal.
fn jql_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The JQL for an assignee (`currentUser()` or a quoted id).
pub fn jql(assignee: &str, all: bool) -> String {
    let open = if all {
        ""
    } else {
        " AND statusCategory != Done"
    };
    format!("assignee = {assignee}{open} ORDER BY updated DESC")
}

/// Search: Cloud's `/search/jql` (the old `/search` is gone there),
/// `/search` on Server / Data Center. A JQL error (an unknown user on
/// Server) is not found.
async fn search(
    cfg: &WorkConfig,
    site: &str,
    assignee: &str,
    all: bool,
) -> Result<Vec<Found>, FindError> {
    let cloud = is_cloud(cfg, site).await?;
    let path = if cloud {
        "/rest/api/2/search/jql"
    } else {
        "/rest/api/2/search"
    };
    let limit = LIMIT.to_string();
    let url = reqwest::Url::parse_with_params(
        &format!("{site}{path}"),
        &[
            ("jql", jql(assignee, all).as_str()),
            ("maxResults", limit.as_str()),
            ("fields", FIELDS),
        ],
    )
    .map_err(|e| FindError::Other(e.into()))?;
    let (status, v) = get_json(cfg, url.as_str()).await?;
    if status == 400 {
        return Err(FindError::NotFound(
            jira_says(&v).unwrap_or_else(|| "Jira did not take the search".into()),
        ));
    }
    if !(200..300).contains(&status) {
        return Err(FindError::Other(anyhow::anyhow!(
            "{} (HTTP {status} for the search)",
            jira_says(&v).unwrap_or_else(|| jira::status_hint(status).into())
        )));
    }
    Ok(v["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .take(LIMIT)
        .map(|i| row(site, i))
        .collect())
}

/// An issue document → a row.
fn row(site: &str, v: &serde_json::Value) -> Found {
    let f = &v["fields"];
    let key = v["key"].as_str().unwrap_or_default().to_string();
    let name = |x: &serde_json::Value| x["name"].as_str().map(str::to_string);
    Found {
        url: format!("{}/browse/{key}", site.trim_end_matches('/')),
        key,
        summary: f["summary"].as_str().unwrap_or("").trim().to_string(),
        status: name(&f["status"]),
        issue_type: name(&f["issuetype"]),
        assignee: f["assignee"]["displayName"]
            .as_str()
            .or_else(|| f["assignee"]["name"].as_str())
            .map(str::to_string),
        updated: f["updated"].as_str().map(rfc3339),
    }
}

/// Jira's `2026-11-10T12:34:56.000+0000` → `2026-11-10T12:34:56Z`.
fn rfc3339(s: &str) -> String {
    chrono::DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z")
        .or_else(|_| chrono::DateTime::parse_from_rfc3339(s))
        .map(|d| {
            d.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_parse() {
        let k = |s: &str| match parse_query(s) {
            Some(Query::Key(r)) => r.key,
            other => panic!("{s}: {other:?}"),
        };
        assert_eq!(k("proj-2134"), "PROJ-2134");
        assert_eq!(k("  Pr_x9-21 "), "PR_X9-21");
        assert_eq!(k("https://acme.atlassian.net/browse/pay-7"), "PAY-7");
        assert_eq!(parse_query("@me"), Some(Query::Me));
        assert_eq!(parse_query("@ME"), Some(Query::Me));
        assert_eq!(
            parse_query("@sam@example.com"),
            Some(Query::Assignee("sam@example.com".into()))
        );
        for bad in [
            "", "@", "@a b", "@a\"b", "2134", "proj-", "-21", "9a-1", "proj 21",
        ] {
            assert_eq!(parse_query(bad), None, "{bad}");
        }
    }

    #[test]
    fn jql_keeps_open_issues_unless_all() {
        assert_eq!(
            jql(&jql_string("sam"), false),
            "assignee = \"sam\" AND statusCategory != Done ORDER BY updated DESC"
        );
        assert_eq!(
            jql("currentUser()", true),
            "assignee = currentUser() ORDER BY updated DESC"
        );
        assert_eq!(jql_string(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn account_ids_and_dates() {
        assert!(is_account_id("557058:f58131cb-b67d-43c7-b30d-6b58d40bd077"));
        assert!(is_account_id("5b10ac8d82e05b22cc7d4ef5"));
        assert!(!is_account_id("sam"));
        assert!(!is_account_id("sam@example.com"));
        assert_eq!(
            rfc3339("2026-11-10T12:34:56.000+0000"),
            "2026-11-10T12:34:56Z"
        );
        assert_eq!(
            rfc3339("2026-11-10T14:34:56.000+0200"),
            "2026-11-10T12:34:56Z"
        );
        assert_eq!(rfc3339("yesterday"), "yesterday");
    }

    #[test]
    fn rows_read_search_issues() {
        let v = serde_json::json!({
            "key": "PAY-1",
            "fields": {
                "summary": " Fix it ",
                "status": {"name": "In Progress"},
                "issuetype": {"name": "Bug"},
                "assignee": {"displayName": "Sam Lee", "name": "sam"},
                "updated": "2026-11-10T12:34:56.000+0000"
            }
        });
        let r = row("https://j.example.com/", &v);
        assert_eq!(r.url, "https://j.example.com/browse/PAY-1");
        assert_eq!(r.summary, "Fix it");
        assert_eq!(r.assignee.as_deref(), Some("Sam Lee"));
        assert_eq!(r.updated.as_deref(), Some("2026-11-10T12:34:56Z"));
        let r = row(
            "https://j",
            &serde_json::json!({"key": "X-1", "fields": {"assignee": null}}),
        );
        assert_eq!(r.assignee, None);
        assert_eq!(r.status, None);
    }
}
