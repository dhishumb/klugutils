//! The story API: a work service that answers with the Jira issue for a
//! key, called with a bearer token from [`super::oauth`]. Settings name
//! the URL, the method and the body template (`{key}` is the story
//! key); the reply is read as a Jira issue document when it is one,
//! else kept as text so you can see what came back.
//!
//! [`source`] is the one place that decides how a story is fetched:
//! this API when *work: story api url* is set, else Jira's REST API when
//! a site and a token are, else not at all (the story is pasted).

use std::path::Path;

use anyhow::Context;

use crate::config::WorkConfig;

use super::{
    jira::{self, Fetched, JiraRef},
    oauth::{self, TokenConfig},
};

/// Where a story's text comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The story API; the string is the Jira site for `/browse` links
    /// (the setting, else the API's origin).
    Api(String),
    /// Jira's own REST API at this site.
    Jira(String),
}

impl Source {
    /// The site `/browse/{key}` links are built on.
    pub fn site(&self) -> &str {
        match self {
            Self::Api(s) | Self::Jira(s) => s,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Api(_) => "the story API",
            Self::Jira(_) => "Jira",
        }
    }
}

/// Whether Settings are enough to fetch `r`, and how. The error says
/// what is missing (for the notice that sends the user to the editor).
pub fn source(cfg: &WorkConfig, r: &JiraRef) -> Result<Source, String> {
    if is_set(cfg) {
        let site = jira::site(cfg, r).unwrap_or_else(|| origin(&cfg.story_api_url));
        return Ok(Source::Api(site));
    }
    let Some(site) = jira::site(cfg, r) else {
        return Err(
            "no story API (work: story api url) and no Jira URL (work: jira url) in Settings"
                .into(),
        );
    };
    if cfg.jira_token.trim().is_empty() {
        return Err("no Jira token in Settings (work: jira token)".into());
    }
    Ok(Source::Jira(site))
}

/// Whether the story API is configured.
pub fn is_set(cfg: &WorkConfig) -> bool {
    !cfg.story_api_url.trim().is_empty()
}

/// `scheme://host[:port]` of a URL (the URL itself when it has no path).
fn origin(url: &str) -> String {
    let url = url.trim();
    let Some(i) = url.find("://") else {
        return url.trim_end_matches('/').to_string();
    };
    let rest = &url[i + 3..];
    let end = rest.find('/').map(|j| i + 3 + j).unwrap_or(url.len());
    url[..end].to_string()
}

/// The request body for `key`: the template with `{key}` (and `{KEY}`)
/// replaced, JSON-escaped since the template is JSON in practice.
pub fn body_for(template: &str, key: &str) -> String {
    let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
    template
        .replace("{key}", &escaped)
        .replace("{KEY}", &escaped)
}

/// Fetch `key` the way [`source`] says. `store` is the store root the
/// API's bearer token is kept in (see [`oauth::token`]).
pub async fn fetch(
    cfg: &WorkConfig,
    src: &Source,
    key: &str,
    store: Option<&Path>,
) -> anyhow::Result<Fetched> {
    match src {
        Source::Jira(site) => jira::fetch(cfg, site, key).await,
        Source::Api(site) => fetch_api(cfg, site, key, store).await,
    }
}

/// The HTTP client every work call uses: 30 s, issei's user agent.
pub fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(concat!("issei/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

/// The story API's own request for `key`: the configured method and
/// body (`{key}` filled in), `token` as the bearer when there is one.
/// The method, the status and the body, whatever the status.
pub async fn call(
    cfg: &WorkConfig,
    key: &str,
    token: Option<&str>,
) -> anyhow::Result<(reqwest::Method, u16, String)> {
    let url = cfg.story_api_url.trim();
    let client = client()?;
    let method: reqwest::Method = cfg
        .story_api_method
        .trim()
        .to_ascii_uppercase()
        .parse()
        .with_context(|| format!("story api method `{}`", cfg.story_api_method))?;
    let body = body_for(&cfg.story_api_body, key);
    let mut req = client
        .request(method.clone(), url)
        .header("Accept", "application/json");
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if method != reqwest::Method::GET && !body.trim().is_empty() {
        let ct = if body.trim_start().starts_with(['{', '[']) {
            "application/json"
        } else {
            "text/plain"
        };
        req = req.header("Content-Type", ct).body(body);
    }
    let resp = req
        .send()
        .await
        .with_context(|| format!("{method} {}", origin(url)))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    Ok((method, status, text))
}

/// The hint for a story API status that is not success.
pub fn status_hint(status: u16) -> &'static str {
    match status {
        401 | 403 => "the story API refused the token: check the token: … settings",
        404 => "the story API has no such story (or the url / body is off)",
        _ => "the story API returned an error",
    }
}

/// The token endpoint from Settings when one is set (an error names
/// the setting to fill).
pub fn token_config(cfg: &WorkConfig) -> anyhow::Result<Option<TokenConfig>> {
    if TokenConfig::is_set(cfg) {
        Ok(Some(
            TokenConfig::from_work(cfg).map_err(anyhow::Error::msg)?,
        ))
    } else {
        Ok(None)
    }
}

/// Call the story API for `key` with a bearer token (when a token
/// endpoint is set; the store's, else a fresh one kept there) and read
/// the issue out of the reply.
pub async fn fetch_api(
    cfg: &WorkConfig,
    site: &str,
    key: &str,
    store: Option<&Path>,
) -> anyhow::Result<Fetched> {
    let tc = token_config(cfg)?;
    let token = match &tc {
        Some(tc) => Some(
            oauth::token(&client()?, tc, store)
                .await
                .map_err(anyhow::Error::msg)?
                .0,
        ),
        None => None,
    };
    let (_, status, text) = call(cfg, key, token.as_deref()).await?;
    if !(200..300).contains(&status) {
        if status == 401
            && let Some(tc) = &tc
        {
            oauth::forget(tc, store);
        }
        let shown: String = text.chars().take(300).collect();
        anyhow::bail!(
            "{} (HTTP {status} for {key}){}",
            status_hint(status),
            if shown.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", shown.trim())
            }
        );
    }
    Ok(from_reply(site, key, &text))
}

/// The issue in a reply: a Jira issue document (`fields.summary`) at
/// the top, under `issue` / `data` / `result`, or the first of
/// `issues`; anything else becomes the story's text as it came.
pub fn from_reply(site: &str, key: &str, text: &str) -> Fetched {
    let fallback = |body: String| Fetched {
        key: key.to_string(),
        url: format!("{}/browse/{key}", site.trim_end_matches('/')),
        summary: key.to_string(),
        description: body,
        status: None,
        issue_type: None,
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return fallback(text.trim().to_string());
    };
    let candidates = [
        &v,
        &v["issue"],
        &v["data"],
        &v["result"],
        &v["issues"][0],
        &v["data"]["issues"][0],
    ];
    for c in candidates {
        if c["fields"].is_object() {
            return jira::from_json(site, key, c);
        }
    }
    // A flat shape: summary / description at the top.
    if v["summary"].is_string() || v["description"].is_string() {
        let mut f = jira::from_json(
            site,
            key,
            &serde_json::json!({ "key": v["key"], "fields": v }),
        );
        if f.summary.is_empty() {
            f.summary = key.to_string();
        }
        return f;
    }
    fallback(serde_json::to_string_pretty(&v).unwrap_or_else(|_| text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_cfg() -> WorkConfig {
        WorkConfig {
            story_api_url: "https://tools.example.com/api/story".into(),
            ..WorkConfig::default()
        }
    }

    #[test]
    fn the_api_wins_then_jira_then_nothing() {
        let r = jira::parse_ref("PRRP-1234").unwrap();
        assert_eq!(
            source(&api_cfg(), &r),
            Ok(Source::Api("https://tools.example.com".into()))
        );
        let mut c = api_cfg();
        c.jira_url = "https://jira.example.com/".into();
        assert_eq!(
            source(&c, &r),
            Ok(Source::Api("https://jira.example.com".into()))
        );
        let c = WorkConfig {
            jira_url: "https://jira.example.com".into(),
            jira_token: "t".into(),
            ..WorkConfig::default()
        };
        assert_eq!(
            source(&c, &r),
            Ok(Source::Jira("https://jira.example.com".into()))
        );
        let c = WorkConfig {
            jira_url: "https://jira.example.com".into(),
            ..WorkConfig::default()
        };
        assert!(source(&c, &r).unwrap_err().contains("jira token"));
        assert!(
            source(&WorkConfig::default(), &r)
                .unwrap_err()
                .contains("story api url")
        );
    }

    #[test]
    fn the_body_takes_the_key() {
        assert_eq!(
            body_for(r#"{"key": "{key}", "k": "{KEY}"}"#, "PRRP-1234"),
            r#"{"key": "PRRP-1234", "k": "PRRP-1234"}"#
        );
        assert_eq!(body_for("{\"k\":\"{key}\"}", "a\"b"), "{\"k\":\"a\\\"b\"}");
    }

    #[test]
    fn replies_are_read_in_every_shape() {
        let site = "https://jira.example.com";
        let issue = r#"{"key":"PRRP-1","fields":{"summary":"Do it","description":"h1. Why\nbecause","status":{"name":"Open"},"issuetype":{"name":"Story"}}}"#;
        let f = from_reply(site, "PRRP-1", issue);
        assert_eq!(f.summary, "Do it");
        assert_eq!(f.status.as_deref(), Some("Open"));
        assert_eq!(f.url, "https://jira.example.com/browse/PRRP-1");
        let wrapped = format!(r#"{{"data": {{"issues": [{issue}]}}}}"#);
        assert_eq!(from_reply(site, "PRRP-1", &wrapped).summary, "Do it");
        let flat = r#"{"summary":"Flat one","description":"text"}"#;
        let f = from_reply(site, "PRRP-2", flat);
        assert_eq!(
            (f.summary.as_str(), f.description.as_str()),
            ("Flat one", "text")
        );
        let other = r#"{"hello": 1}"#;
        let f = from_reply(site, "PRRP-3", other);
        assert_eq!(f.summary, "PRRP-3");
        assert!(f.description.contains("\"hello\": 1"));
        let f = from_reply(site, "PRRP-4", "plain text reply");
        assert_eq!(f.description, "plain text reply");
    }

    #[test]
    fn origins() {
        assert_eq!(origin("https://a.b:8443/x/y"), "https://a.b:8443");
        assert_eq!(origin("https://a.b"), "https://a.b");
        assert_eq!(origin("a.b/x/"), "a.b/x");
    }
}
