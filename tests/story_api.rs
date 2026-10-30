//! The story API path against `issei fake story`: a token from the
//! endpoint, the story from the API, the token kept in the store and
//! reused until it expires, bad credentials named without leaking them.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};

use issei::{
    config::WorkConfig,
    db::{CachedToken, Db},
    work::{jira, oauth::TokenConfig, story_api},
};

struct Server {
    child: Child,
    url: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn server() -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_issei"))
        .args(["fake", "story", "--port", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("fake server");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().rsplit(' ').next().unwrap().to_string();
    Server {
        child,
        url: format!("http://127.0.0.1:{port}"),
    }
}

fn cfg(url: &str) -> WorkConfig {
    WorkConfig {
        story_api_url: format!("{url}/story"),
        story_api_method: "POST".into(),
        story_api_body: r#"{"key": "{key}"}"#.into(),
        token_url: format!("{url}/oauth2/token"),
        token_client_id: "fake-id".into(),
        token_client_secret: "fake-secret-value".into(),
        token_scope: "story.read".into(),
        ..WorkConfig::default()
    }
}

async fn tokens_issued(url: &str) -> u64 {
    let v: serde_json::Value = reqwest::get(format!("{url}/tokens"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    v["tokens"].as_u64().unwrap()
}

#[tokio::test]
async fn the_api_answers_with_the_issue_and_the_token_is_kept_and_reused() {
    let s = server();
    let cfg = cfg(&s.url);
    let dir = tempfile::tempdir().unwrap();
    let store = Some(dir.path());
    let r = jira::parse_ref("PRRP-1234").unwrap();
    let src = story_api::source(&cfg, &r).unwrap();
    assert_eq!(src, story_api::Source::Api(s.url.clone()));
    let f = story_api::fetch(&cfg, &src, "PRRP-1234", store)
        .await
        .unwrap();
    assert_eq!(f.key, "PRRP-1234");
    assert_eq!(f.summary, "Story PRRP-1234 from the fake API");
    assert!(f.description.starts_with("# Goal"), "{}", f.description);
    assert_eq!(f.status.as_deref(), Some("To Do"));
    assert_eq!(f.url, format!("{}/browse/PRRP-1234", s.url));
    // The token is in the store, with its expiry.
    let key = TokenConfig::from_work(&cfg).unwrap().cache_key();
    let kept = Db::open(dir.path())
        .unwrap()
        .token_get(&key)
        .unwrap()
        .expect("the token is kept");
    assert_eq!(kept.access_token, "fake-token");
    assert!(kept.expires_at > issei::db::now_secs(), "{kept:?}");
    // A second story reuses it: the endpoint is not asked again.
    let f2 = story_api::fetch(&cfg, &src, "PRRP-2", store).await.unwrap();
    assert_eq!(f2.summary, "Story PRRP-2 from the fake API");
    assert_eq!(tokens_issued(&s.url).await, 1);
    // An expired token in the store is replaced.
    Db::open(dir.path())
        .unwrap()
        .token_set(
            &key,
            &CachedToken {
                expires_at: 1,
                ..kept
            },
        )
        .unwrap();
    story_api::fetch(&cfg, &src, "PRRP-3", store).await.unwrap();
    assert_eq!(tokens_issued(&s.url).await, 2);
    // Without a store there is nothing to reuse: every call fetches.
    story_api::fetch(&cfg, &src, "PRRP-4", None).await.unwrap();
    assert_eq!(tokens_issued(&s.url).await, 3);
}

#[tokio::test]
async fn bad_credentials_are_named_and_never_shown() {
    let s = server();
    let mut cfg = cfg(&s.url);
    cfg.token_client_id = "wrong-id".into();
    cfg.token_client_secret = "very-secret".into();
    let src = story_api::Source::Api(s.url.clone());
    let e = format!(
        "{:#}",
        story_api::fetch(&cfg, &src, "PRRP-1", None)
            .await
            .unwrap_err()
    );
    assert!(e.contains("token endpoint answered 401"), "{e}");
    assert!(e.contains("invalid_client"), "{e}");
    assert!(!e.contains("very-secret"), "{e}");
    // No token endpoint at all: the API refuses the call, and says so.
    cfg.token_url.clear();
    let e = format!(
        "{:#}",
        story_api::fetch(&cfg, &src, "PRRP-1", None)
            .await
            .unwrap_err()
    );
    assert!(e.contains("refused the token") && e.contains("401"), "{e}");
}

#[tokio::test]
async fn an_unparsable_body_still_reaches_the_api() {
    let s = server();
    let mut cfg = cfg(&s.url);
    cfg.story_api_body = "no key here".into();
    let src = story_api::Source::Api(s.url.clone());
    let e = format!(
        "{:#}",
        story_api::fetch(&cfg, &src, "PRRP-1", None)
            .await
            .unwrap_err()
    );
    assert!(e.contains("HTTP 400"), "{e}");
    assert!(e.contains("no key in the body"), "{e}");
}
