//! Reading a story from Jira: a key or an issue URL in, summary and
//! description out. REST API v2 (Cloud, Server and Data Center alike;
//! its description is text, not the v3 document tree).

use anyhow::Context;

use crate::config::WorkConfig;

/// A parsed reference: the key, and the site when it came from a URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JiraRef {
    pub base: Option<String>,
    pub key: String,
}

/// `PAY-123`, `https://acme.atlassian.net/browse/PAY-123`, a board URL
/// with `selectedIssue=PAY-123`, or anything containing a `/browse/KEY`.
pub fn parse_ref(input: &str) -> Option<JiraRef> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if !s.contains("://") && !s.contains('/') {
        return is_key(s).then(|| JiraRef {
            base: None,
            key: s.to_uppercase(),
        });
    }
    let (scheme, rest) = s.split_once("://")?;
    let host = rest.split('/').next()?.split('?').next()?;
    let base = format!("{scheme}://{host}");
    let path_and_query = &rest[host.len()..];
    if let Some(after) = path_and_query.split("/browse/").nth(1)
        && let Some(k) = after.split(['/', '?', '#']).next()
        && is_key(k)
    {
        return Some(JiraRef {
            base: Some(base),
            key: k.to_uppercase(),
        });
    }
    if let Some(q) = path_and_query.split('?').nth(1) {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && (k == "selectedIssue" || k == "issueKey")
                && is_key(v)
            {
                return Some(JiraRef {
                    base: Some(base),
                    key: v.to_uppercase(),
                });
            }
        }
    }
    None
}

fn is_key(s: &str) -> bool {
    let Some((p, n)) = s.rsplit_once('-') else {
        return false;
    };
    !p.is_empty()
        && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && p.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
}

/// What a fetch returns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub key: String,
    pub url: String,
    pub summary: String,
    pub description: String,
    pub status: Option<String>,
    pub issue_type: Option<String>,
}

/// The site to call: the URL's own host wins over the setting.
pub fn site(cfg: &WorkConfig, r: &JiraRef) -> Option<String> {
    r.base
        .clone()
        .or_else(|| (!cfg.jira_url.trim().is_empty()).then(|| cfg.jira_url.trim().to_string()))
        .map(|b| b.trim_end_matches('/').to_string())
}

/// GET `url` at the site with the settings' credentials (basic: user +
/// token; bearer: the token): the status and the body, whatever the
/// status. The one place a Jira request is built.
pub async fn get(cfg: &WorkConfig, url: &str) -> anyhow::Result<(u16, String)> {
    if cfg.jira_token.trim().is_empty() {
        anyhow::bail!("no Jira token in Settings (work: jira token); paste the story instead");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(concat!("issei/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let req = client.get(url).header("Accept", "application/json");
    let req = match cfg.jira_auth.trim() {
        "bearer" => req.bearer_auth(cfg.jira_token.trim()),
        _ => req.basic_auth(cfg.jira_user.trim(), Some(cfg.jira_token.trim())),
    };
    let resp = req
        .send()
        .await
        .with_context(|| format!("GET {}", super::oauth::host_of(url)))?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    Ok((status, body))
}

/// The hint for a Jira status that is not success.
pub fn status_hint(status: u16) -> &'static str {
    match status {
        401 | 403 => "Jira refused the credentials: check jira user / token / auth in Settings",
        404 => "no such issue (or no permission to see it)",
        _ => "Jira returned an error",
    }
}

/// `/rest/api/2/issue/{key}` with the fields issei keeps.
pub fn issue_path(key: &str) -> String {
    format!("/rest/api/2/issue/{key}?fields=summary,description,status,issuetype")
}

/// Who the credentials are: the path `token test` calls without a key.
pub const MYSELF_PATH: &str = "/rest/api/2/myself";

/// `GET /rest/api/2/issue/{key}`.
pub async fn fetch(cfg: &WorkConfig, base: &str, key: &str) -> anyhow::Result<Fetched> {
    let url = format!("{}{}", base.trim_end_matches('/'), issue_path(key));
    let (status, body) = get(cfg, &url).await?;
    if !(200..300).contains(&status) {
        anyhow::bail!("{} (HTTP {status} for {key})", status_hint(status));
    }
    let v: serde_json::Value = serde_json::from_str(&body).context("Jira reply is not JSON")?;
    Ok(from_json(base, key, &v))
}

/// Pull the fields issei keeps out of an issue document.
pub fn from_json(base: &str, key: &str, v: &serde_json::Value) -> Fetched {
    let f = &v["fields"];
    let key = v["key"].as_str().unwrap_or(key).to_string();
    let description = match &f["description"] {
        serde_json::Value::String(s) => wiki_to_text(s),
        serde_json::Value::Object(_) => adf_to_text(&f["description"]),
        _ => String::new(),
    };
    Fetched {
        url: format!("{}/browse/{key}", base.trim_end_matches('/')),
        key,
        summary: f["summary"].as_str().unwrap_or("").trim().to_string(),
        description,
        status: f["status"]["name"].as_str().map(str::to_string),
        issue_type: f["issuetype"]["name"].as_str().map(str::to_string),
    }
}

/// Jira wiki markup → readable plain text. Headings, lists, code
/// blocks and links are kept legible; nothing is parsed deeply.
pub fn wiki_to_text(s: &str) -> String {
    let mut out = String::new();
    for raw in s.replace("\r\n", "\n").lines() {
        let mut line = raw.trim_end().to_string();
        // {code:lang} … {code}, {noformat}, {quote}, {panel}
        for tag in ["code", "noformat", "quote", "panel"] {
            while let Some(i) = line.find(&format!("{{{tag}")) {
                let end = line[i..].find('}').map(|e| i + e + 1).unwrap_or(line.len());
                line.replace_range(i..end, "");
            }
        }
        // h1. Title → # Title
        if let Some(rest) = line
            .strip_prefix("h1. ")
            .or_else(|| line.strip_prefix("h2. "))
            .or_else(|| line.strip_prefix("h3. "))
            .or_else(|| line.strip_prefix("h4. "))
        {
            line = format!("# {rest}");
        }
        // [text|http://x] → text (http://x); [http://x] → http://x
        let mut res = String::new();
        let mut rest = line.as_str();
        while let Some(i) = rest.find('[') {
            if let Some(j) = rest[i..].find(']') {
                let inner = &rest[i + 1..i + j];
                res.push_str(&rest[..i]);
                match inner.split_once('|') {
                    Some((t, u)) => res.push_str(&format!("{t} ({u})")),
                    None => res.push_str(inner),
                }
                rest = &rest[i + j + 1..];
            } else {
                break;
            }
        }
        res.push_str(rest);
        out.push_str(res.trim_end());
        out.push('\n');
    }
    out.trim().to_string()
}

/// Atlassian Document Format (API v3) → text: walk the tree, join text
/// nodes, a newline per block.
pub fn adf_to_text(v: &serde_json::Value) -> String {
    fn walk(v: &serde_json::Value, out: &mut String) {
        match v["type"].as_str() {
            Some("text") => out.push_str(v["text"].as_str().unwrap_or("")),
            Some("hardBreak") => out.push('\n'),
            Some("listItem") => {
                out.push_str("- ");
                for c in v["content"].as_array().into_iter().flatten() {
                    walk(c, out);
                }
                return;
            }
            Some("codeBlock") => out.push_str("```\n"),
            _ => {}
        }
        for c in v["content"].as_array().into_iter().flatten() {
            walk(c, out);
        }
        if matches!(
            v["type"].as_str(),
            Some(
                "paragraph" | "heading" | "bulletList" | "orderedList" | "codeBlock" | "blockquote"
            )
        ) {
            if v["type"] == "codeBlock" {
                out.push_str("\n```");
            }
            out.push('\n');
        }
    }
    let mut out = String::new();
    walk(v, &mut out);
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_urls() {
        assert_eq!(
            parse_ref("pay-12").unwrap(),
            JiraRef {
                base: None,
                key: "PAY-12".into()
            }
        );
        assert_eq!(
            parse_ref("https://acme.atlassian.net/browse/PAY-12?focusedCommentId=1").unwrap(),
            JiraRef {
                base: Some("https://acme.atlassian.net".into()),
                key: "PAY-12".into()
            }
        );
        assert_eq!(
            parse_ref(
                "https://jira.corp.example/jira/software/c/projects/X/boards/3?selectedIssue=X-9"
            )
            .unwrap(),
            JiraRef {
                base: Some("https://jira.corp.example".into()),
                key: "X-9".into()
            }
        );
        assert!(parse_ref("hello").is_none());
        assert!(parse_ref("https://example.com/no/key").is_none());
        assert!(parse_ref("").is_none());
    }

    #[test]
    fn site_prefers_the_url_host() {
        let mut cfg = WorkConfig::default();
        let r = parse_ref("PAY-1").unwrap();
        assert_eq!(site(&cfg, &r), None);
        cfg.jira_url = "https://acme.atlassian.net/".into();
        assert_eq!(
            site(&cfg, &r).as_deref(),
            Some("https://acme.atlassian.net")
        );
        let r = parse_ref("https://other.example/browse/PAY-1").unwrap();
        assert_eq!(site(&cfg, &r).as_deref(), Some("https://other.example"));
    }

    #[test]
    fn wiki_markup_becomes_text() {
        let t = wiki_to_text(
            "h2. Goal\r\nSee [the spec|https://x.y/spec] and [https://z].\n{code:java}\nint x;\n{code}\n* one",
        );
        assert_eq!(
            t,
            "# Goal\nSee the spec (https://x.y/spec) and https://z.\n\nint x;\n\n* one"
        );
    }

    #[test]
    fn adf_becomes_text() {
        let v: serde_json::Value = serde_json::json!({
            "type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "Hello "}, {"type": "text", "text": "world"}]},
                {"type": "bulletList", "content": [
                    {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "a"}]}]},
                    {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "b"}]}]}
                ]}
            ]
        });
        assert_eq!(adf_to_text(&v), "Hello world\n- a\n- b");
    }

    #[test]
    fn from_json_reads_v2_fields() {
        let v = serde_json::json!({
            "key": "PAY-12",
            "fields": {
                "summary": " Add refunds ",
                "description": "h1. Why\nMoney back.",
                "status": {"name": "To Do"},
                "issuetype": {"name": "Story"}
            }
        });
        let f = from_json("https://acme.atlassian.net/", "pay-12", &v);
        assert_eq!(f.key, "PAY-12");
        assert_eq!(f.url, "https://acme.atlassian.net/browse/PAY-12");
        assert_eq!(f.summary, "Add refunds");
        assert_eq!(f.description, "# Why\nMoney back.");
        assert_eq!(f.status.as_deref(), Some("To Do"));
        assert_eq!(f.issue_type.as_deref(), Some("Story"));
    }
}
