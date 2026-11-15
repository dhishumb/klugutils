//! Issei 2.2.0's work token (3.19.0): the Token level's answers, read and
//! put in words. `issei token --json` says where the token came from and
//! when it expires (never the token: Pluck never asks for `--print`);
//! `token set --jira | --client-secret -` take the value on stdin;
//! `token clear`, `token test [KEY]` and `settings get | set` answer in
//! JSON. Pure: the source (`super`) makes the calls.

use serde::Deserialize;
use serde_json::Value;

/// The first Issei with `token` and `settings get | set`.
pub const TOKEN: (u32, u32, u32) = (2, 2, 0);
/// What the Token level says below it.
pub const TOKEN_NEWER: &str = "needs Issei 2.2.0";
/// What a secret setting shows instead of its value.
pub const HIDDEN: &str = "********";

/// The work settings the Settings level lists, in this order (the rest
/// of `settings get` stays in Issei's own Settings).
pub const WORK_KEYS: [&str; 14] = [
    "jira-url",
    "jira-user",
    "jira-token",
    "jira-auth",
    "story-api-url",
    "story-api-method",
    "story-api-body",
    "token-url",
    "token-client-id",
    "token-client-secret",
    "token-scope",
    "token-audience",
    "token-payload",
    "token-extra",
];

/// A secret `token set` takes on stdin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Secret {
    Jira,
    ClientSecret,
}

impl Secret {
    pub fn flag(self) -> &'static str {
        match self {
            Secret::Jira => "--jira",
            Secret::ClientSecret => "--client-secret",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Secret::Jira => "the Jira token",
            Secret::ClientSecret => "the client secret",
        }
    }
}

/// What `token clear` drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Clear {
    Jira,
    ClientSecret,
    Cached,
}

impl Clear {
    pub fn flag(self) -> &'static str {
        match self {
            Clear::Jira => "--jira",
            Clear::ClientSecret => "--client-secret",
            Clear::Cached => "--cached",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Clear::Jira => "the Jira token",
            Clear::ClientSecret => "the client secret",
            Clear::Cached => "the cached token",
        }
    }
}

/// `issei token --json` (and `--refresh`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Status {
    /// `cache` or `fetched`.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub expires_at: Value,
    #[serde(default)]
    pub expires_in: Value,
    #[serde(default)]
    pub endpoint_host: Option<String>,
}

pub fn status(json: &str) -> Result<Status, String> {
    serde_json::from_str(json.trim()).map_err(|e| e.to_string())
}

/// Seconds as a footer says them: `45s`, `42m`, `1h 5m`, `2d 3h`.
pub fn span(secs: i64) -> String {
    match secs {
        ..=0 => "now".into(),
        1..60 => format!("{secs}s"),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => match (secs % 3_600) / 60 {
            0 => format!("{}h", secs / 3_600),
            m => format!("{}h {m}m", secs / 3_600),
        },
        _ => match (secs % 86_400) / 3_600 {
            0 => format!("{}d", secs / 86_400),
            h => format!("{}d {h}h", secs / 86_400),
        },
    }
}

/// A number, or a number in a string.
fn int(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f as i64))
        .or_else(|| v.as_str()?.trim().parse().ok())
}

/// A value as one line of text (a string bare, the rest as JSON).
fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

impl Status {
    /// `token: cached, expires in 42m · auth.example.com`.
    pub fn line(&self) -> String {
        let from = match self.source.as_str() {
            "cache" => "cached",
            "" => "here",
            s => s,
        };
        let mut s = format!("token: {from}");
        match int(&self.expires_in) {
            Some(n) if n <= 0 => s.push_str(", expired"),
            Some(n) => s.push_str(&format!(", expires in {}", span(n))),
            None => {}
        }
        if let Some(h) = self.endpoint_host.as_deref().filter(|h| !h.is_empty()) {
            s.push_str(&format!(" · {h}"));
        }
        s
    }

    /// The status row's detail.
    pub fn text(&self) -> String {
        let mut v = vec![self.line(), String::new()];
        v.push(format!("source      {}", self.source));
        let at = text(&self.expires_at);
        if !at.is_empty() {
            v.push(format!("expires at  {at}"));
        }
        if let Some(n) = int(&self.expires_in) {
            v.push(format!("expires in  {} ({n} s)", span(n)));
        }
        if let Some(h) = &self.endpoint_host {
            v.push(format!("endpoint    {h}"));
        }
        v.push(String::new());
        v.push("Refresh fetches a new one (issei token --refresh).".into());
        v.join("\n")
    }
}

/// What a failed call said, as a row or a footer shows it: its first
/// line, without the ` (exit N)` Pluck adds.
pub fn line(e: &str) -> String {
    let first = e.lines().next().unwrap_or("").trim();
    match first.rsplit_once(" (exit ") {
        Some((head, tail)) if tail.ends_with(')') => head.to_string(),
        _ => first.to_string(),
    }
}

/// `token set … --json`: `{"setting","chars"}`.
pub fn set_said(json: &str, what: &str) -> String {
    #[derive(Deserialize)]
    struct Set {
        #[serde(default)]
        setting: String,
        #[serde(default)]
        chars: Option<u64>,
    }
    match serde_json::from_str::<Set>(json.trim()) {
        Ok(s) => {
            let name = if s.setting.is_empty() {
                what.to_string()
            } else {
                s.setting
            };
            match s.chars {
                Some(n) => format!("saved {name} ({n} chars)"),
                None => format!("saved {name}"),
            }
        }
        Err(_) => format!("saved {what}"),
    }
}

/// `token clear … --json`: what it cleared, in words.
pub fn clear_said(json: &str) -> String {
    let v: Value = serde_json::from_str(json.trim()).unwrap_or(Value::Null);
    let on = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let done: Vec<&str> = [
        ("jira_token_cleared", "cleared the Jira token"),
        ("client_secret_cleared", "cleared the client secret"),
        ("cached_dropped", "dropped the cached token"),
    ]
    .iter()
    .filter(|(k, _)| on(k))
    .map(|(_, w)| *w)
    .collect();
    if done.is_empty() {
        "nothing to clear".into()
    } else {
        done.join(", ")
    }
}

/// `token test [KEY] --json`, a line per step and the error.
pub fn test_text(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Tok {
        #[serde(default)]
        source: String,
        #[serde(default)]
        expires_in: Value,
    }
    #[derive(Deserialize)]
    struct Call {
        #[serde(default)]
        method: String,
        #[serde(default)]
        host: String,
        #[serde(default)]
        path: String,
        #[serde(default)]
        status: Value,
    }
    #[derive(Deserialize)]
    struct Test {
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        source: String,
        #[serde(default)]
        site: Option<String>,
        #[serde(default)]
        token: Option<Tok>,
        #[serde(default)]
        call: Option<Call>,
        #[serde(default)]
        found: Option<Value>,
        #[serde(default)]
        error: Option<String>,
    }
    let t: Test = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let mut v = Vec::new();
    let via = match t.source.as_str() {
        "api" => "the story API",
        "jira" => "Jira",
        s => s,
    };
    let site = t
        .site
        .as_deref()
        .filter(|s| !s.is_empty())
        .map_or(String::new(), |s| format!(" ({s})"));
    v.push(format!(
        "{} through {via}{site}",
        if t.ok { "ok" } else { "failed" }
    ));
    match &t.token {
        Some(k) => {
            let from = if k.source == "cache" {
                "cached"
            } else {
                k.source.as_str()
            };
            let exp =
                int(&k.expires_in).map_or(String::new(), |n| format!(", expires in {}", span(n)));
            v.push(format!("token: {from}{exp}"));
        }
        None => v.push("token: none used".into()),
    }
    if let Some(c) = &t.call {
        v.push(format!(
            "call: {} {}{} → {}",
            c.method,
            c.host,
            c.path,
            text(&c.status)
        ));
    }
    match &t.found {
        Some(Value::Object(f)) if f.contains_key("key") => {
            let get = |k: &str| f.get(k).map(text).unwrap_or_default();
            let mut s = format!("found: {}", get("key"));
            for k in ["status", "issue_type"] {
                let x = get(k);
                if !x.is_empty() {
                    s.push_str(&format!(" · {x}"));
                }
            }
            if let Some(n) = f.get("summary_chars").and_then(int) {
                s.push_str(&format!(" · summary {n} chars"));
            }
            v.push(s);
        }
        Some(Value::Object(f)) if f.contains_key("user") => {
            v.push(format!(
                "found: user {}",
                f.get("user").map(text).unwrap_or_default()
            ));
        }
        _ => {}
    }
    if let Some(e) = t.error.as_deref().filter(|e| !e.is_empty()) {
        v.push(format!("error: {e}"));
    }
    Ok(v.join("\n"))
}

/// One of `settings get --json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Setting {
    pub key: String,
    #[serde(default)]
    pub label: String,
    /// `text`, `bool`, `number`, `list`, `pairs` or `secret`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub value: Value,
}

impl Setting {
    /// Its value goes on stdin and is never shown.
    pub fn hidden(&self) -> bool {
        self.secret || self.kind == "secret"
    }

    /// The value as the field edits it (never a secret's).
    pub fn edit_text(&self) -> String {
        if self.hidden() {
            return String::new();
        }
        match &self.value {
            Value::Array(a) => a
                .iter()
                .map(|x| match x {
                    // A pair as `k=v`.
                    Value::Array(p) if p.len() == 2 => format!("{}={}", text(&p[0]), text(&p[1])),
                    x => text(x),
                })
                .collect::<Vec<_>>()
                .join(", "),
            Value::Object(o) => o
                .iter()
                .map(|(k, x)| format!("{k}={}", text(x)))
                .collect::<Vec<_>>()
                .join(", "),
            v => text(v),
        }
    }

    /// Its row's hint: the value, `********` for a secret one, `not set`.
    pub fn hint(&self) -> String {
        let set = !matches!(&self.value, Value::Null)
            && self.value.as_str().is_none_or(|s| !s.is_empty());
        if !set {
            "not set".into()
        } else if self.hidden() {
            HIDDEN.into()
        } else {
            super::super::cli::one_line(&self.edit_text())
        }
    }

    pub fn name(&self) -> &str {
        if self.label.is_empty() {
            &self.key
        } else {
            &self.label
        }
    }
}

/// `settings get --json`: the work keys, in `WORK_KEYS` order.
pub fn work_settings(json: &str) -> Result<Vec<Setting>, String> {
    let all: Vec<Setting> = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    Ok(WORK_KEYS
        .iter()
        .filter_map(|k| all.iter().find(|s| s.key == *k).cloned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = include_str!("../testdata/issei-2.2-token.json");
    const TEST_JIRA: &str = include_str!("../testdata/issei-2.2-token-test.json");
    const TEST_API_FAIL: &str = include_str!("../testdata/issei-2.2-token-test-fail.json");
    const SETTINGS: &str = include_str!("../testdata/issei-2.2-settings-get.json");

    #[test]
    fn the_status_line_says_where_it_came_from_and_when_it_expires() {
        let s = status(STATUS).unwrap();
        assert_eq!(
            s.line(),
            "token: cached, expires in 42m · auth.example.test"
        );
        let fetched = status(
            r#"{"source":"fetched","expires_at":1762700000,"expires_in":"3900","endpoint_host":null}"#,
        )
        .unwrap();
        assert_eq!(fetched.line(), "token: fetched, expires in 1h 5m");
        assert!(s.text().contains("endpoint    auth.example.test"));
        assert_eq!(span(45), "45s");
        assert_eq!(span(2 * 86_400 + 3 * 3_600), "2d 3h");
        assert_eq!(span(7_200), "2h");
        assert_eq!(
            line("issei: no token endpoint set (Settings › token: url) (exit 1)"),
            "issei: no token endpoint set (Settings › token: url)"
        );
    }

    #[test]
    fn set_clear_and_test_answers_in_words() {
        assert_eq!(
            set_said(r#"{"setting":"jira-token","chars":40}"#, "the Jira token"),
            "saved jira-token (40 chars)"
        );
        assert_eq!(
            clear_said(
                r#"{"jira_token_cleared":true,"client_secret_cleared":false,"cached_dropped":true}"#
            ),
            "cleared the Jira token, dropped the cached token"
        );
        assert_eq!(
            clear_said(
                r#"{"jira_token_cleared":false,"client_secret_cleared":false,"cached_dropped":false}"#
            ),
            "nothing to clear"
        );
        assert_eq!(
            test_text(TEST_JIRA).unwrap(),
            "ok through Jira (example.atlassian.net)\n\
             token: none used\n\
             call: GET example.atlassian.net/rest/api/2/issue/DEMO-1 → 200\n\
             found: DEMO-1 · In Progress · Story · summary 31 chars"
        );
        let t = test_text(TEST_API_FAIL).unwrap();
        assert!(t.starts_with("failed through the story API"), "{t}");
        assert!(t.contains("token: fetched, expires in 59m"), "{t}");
        assert!(
            t.contains("call: POST stories.example.test/v1/stories → 401"),
            "{t}"
        );
        assert!(
            t.ends_with("error: the story API said 401 Unauthorized"),
            "{t}"
        );
        let user = test_text(
            r#"{"ok":true,"source":"jira","site":"x","token":null,"call":null,"found":{"user":"Fake User"},"error":null}"#,
        )
        .unwrap();
        assert!(user.contains("found: user Fake User"));
    }

    #[test]
    fn work_settings_in_order_with_secrets_hidden() {
        let s = work_settings(SETTINGS).unwrap();
        let keys: Vec<&str> = s.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "jira-url",
                "jira-user",
                "jira-token",
                "jira-auth",
                "token-url",
                "token-client-secret",
                "token-extra"
            ],
            "work keys only, in order (not-work ones left out)"
        );
        let by = |k: &str| s.iter().find(|x| x.key == k).unwrap();
        assert_eq!(by("jira-url").hint(), "https://example.atlassian.net");
        assert_eq!(by("jira-token").hint(), HIDDEN);
        assert_eq!(by("jira-token").edit_text(), "", "a secret never prefills");
        assert_eq!(by("token-client-secret").hint(), "not set");
        assert_eq!(by("token-extra").edit_text(), "aud=pluck, env=dev");
        assert_eq!(by("jira-auth").name(), "Jira auth");
        for x in &s {
            assert!(!x.hint().contains("fake-secret"), "{x:?}");
        }
    }
}
