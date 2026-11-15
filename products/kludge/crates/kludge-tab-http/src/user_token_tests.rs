//! OAuth tokens are per user: one client id and token URL, a different
//! `USERNAME` per profile (local / dev / qa at work). The request's own
//! tokens (`OAuth2State::token_key`) and the token presets' cache are
//! checked against the profile of each send, in the tab and headless.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kludge_storage::{EnvStore, KvStore, Section};
use kludge_tab_api::Tab;

use crate::headless::{HeadlessReq, send_headless, token_headless};
use crate::oauth::{CachedToken, cached_token, manual_cache_key, store_token};
use crate::test_support::{MemKv, net_rt, respond, serve, settle};
use crate::{AuthKind, HttpTab, OAuthField, OAuthGrant, now_secs};

/// What the fake servers saw.
#[derive(Default)]
struct Seen {
    /// One per token request: `user=<u>` for a password grant,
    /// `refresh=<r>` for a refresh, else the grant type.
    grants: Mutex<Vec<String>>,
    /// The `Authorization` of each API call.
    auths: Mutex<Vec<String>>,
}

impl Seen {
    fn grants(&self) -> Vec<String> {
        self.grants.lock().unwrap().clone()
    }
    fn last_auth(&self) -> String {
        self.auths
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }
    fn auths(&self) -> Vec<String> {
        self.auths.lock().unwrap().clone()
    }
}

fn form_value<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    body.split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

/// A token endpoint (`/token`, `tok-<user>-<n>` for an hour, no refresh
/// token unless `refresh` is on) and an API recording the `Authorization`
/// each call carried.
fn token_server(refresh: bool) -> (String, Arc<AtomicUsize>, Arc<Seen>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Seen::default());
    let (c2, s2) = (calls.clone(), seen.clone());
    let base = serve(move |req, s| {
        if req.path.starts_with("/token") {
            let n = c2.fetch_add(1, Ordering::SeqCst) + 1;
            let grant = form_value(&req.body, "grant_type")
                .unwrap_or("")
                .to_string();
            let who = match grant.as_str() {
                "password" => {
                    let u = form_value(&req.body, "username").unwrap_or("?").to_string();
                    s2.grants.lock().unwrap().push(format!("user={u}"));
                    u
                }
                "refresh_token" => {
                    let r = form_value(&req.body, "refresh_token").unwrap_or("?");
                    s2.grants.lock().unwrap().push(format!("refresh={r}"));
                    format!("r{r}")
                }
                g => {
                    s2.grants.lock().unwrap().push(g.to_string());
                    "cc".to_string()
                }
            };
            let rt = if refresh {
                format!(r#","refresh_token":"rt-{who}""#)
            } else {
                String::new()
            };
            let body = format!(r#"{{"access_token":"tok-{who}-{n}","expires_in":3600{rt}}}"#);
            respond(s, 200, "application/json", &body);
        } else {
            s2.auths
                .lock()
                .unwrap()
                .push(req.header("authorization").unwrap_or("").to_string());
            respond(s, 200, "application/json", r#"{"ok":true}"#);
        }
    });
    (base, calls, seen)
}

/// A store whose profiles carry `[http]` vars (`(profile, vars)`) and
/// whose collection `api` holds `r1` = `auth` against `base/api`.
fn store(
    base: &str,
    profiles: &[(&str, Vec<(&str, String)>)],
    auth: crate::Auth,
) -> Arc<dyn KvStore> {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let envs = EnvStore::new(kv.clone());
    envs.seed_defaults().unwrap();
    for (name, vars) in profiles {
        let mut p = envs.load(name).unwrap().unwrap();
        for (k, v) in vars {
            p.set(Section::Http, k, v);
        }
        envs.save(&p).unwrap();
    }
    let mut c = crate::Collection {
        name: "api".into(),
        ..crate::Collection::default()
    };
    let mut r = crate::import::blank_request("r1", "GET");
    r.url = format!("{base}/api");
    r.auth = auth;
    c.requests.push(r);
    crate::import::save_row(&*kv, &c).unwrap();
    kv
}

/// The manual password grant over `{{VARS}}`: one token URL and client,
/// the user and password from the profile.
fn password_auth() -> crate::Auth {
    let mut a = crate::Auth {
        kind: AuthKind::OAuth2,
        ..crate::Auth::default()
    };
    a.oauth.grant = OAuthGrant::Password;
    a.oauth.token_url = "{{TOKEN_URL}}".into();
    a.oauth.client_id = "{{CLIENT}}".into();
    a.oauth.username = "{{USERNAME}}".into();
    a.oauth.password = "{{PASSWORD}}".into();
    a
}

/// `profile` with user `user` (password `pw-<user>`) on `base`'s token
/// endpoint and `client`.
fn user_vars(base: &str, client: &str, user: &str) -> Vec<(&'static str, String)> {
    vec![
        ("TOKEN_URL", format!("{base}/token")),
        ("CLIENT", client.to_string()),
        ("USERNAME", user.to_string()),
        ("PASSWORD", format!("pw-{user}")),
    ]
}

/// A tab over `kv` on `profile` with `r1` open.
fn tab(rt: &tokio::runtime::Runtime, kv: &Arc<dyn KvStore>, profile: &str) -> HttpTab {
    let mut t = HttpTab::new(
        kv.clone(),
        rt.handle().clone(),
        &kludge_tab_api::SessionCtx::default(),
    );
    t.profile_changed(profile);
    assert!(settle(&mut t, |t| !t.env_loading()));
    t.open_request_tab(0, 0);
    t
}

fn switch(t: &mut HttpTab, profile: &str) {
    t.profile_changed(profile);
    assert!(settle(t, |t| !t.env_loading()));
}

fn send(t: &mut HttpTab) {
    t.send_request();
    assert!(settle(t, |t| t.send_rx.is_none()));
}

/// What `yc` copies for the request in front.
fn yc(t: &HttpTab) -> String {
    let j = t.live_job();
    crate::curl::to_curl(&j.state, &j.env_vars, &j.cookies, &j.conn)
}

/// The stored `r1`'s auth (what every window has).
fn stored_oauth(kv: &Arc<dyn KvStore>) -> crate::OAuth2State {
    let raw = kv
        .get(crate::TREE_COLLECTIONS, b"api")
        .unwrap()
        .expect("the collection row");
    let c: crate::Collection = serde_json::from_slice(&raw).unwrap();
    c.requests[0].auth.oauth.clone()
}

/// The bug: send under dev (user a), switch to qa (user b) and send -
/// b's token is fetched and sent, never a's; back on dev a's cached token
/// goes again with no fetch.
#[test]
fn a_profile_switch_sends_that_users_token_never_the_others() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let client = "client-switch";
    let kv = store(
        &base,
        &[
            ("dev", user_vars(&base, client, "a")),
            ("qa", user_vars(&base, client, "b")),
        ],
        password_auth(),
    );
    let mut t = tab(&rt, &kv, "dev");
    send(&mut t);
    assert_eq!(seen.grants(), ["user=a"]);
    assert_eq!(seen.last_auth(), "Bearer tok-a-1");
    let dev_key = manual_cache_key(&t.auth.oauth, &t.merged_vars_map());
    assert_eq!(t.auth.oauth.token_key, dev_key);
    assert_eq!(stored_oauth(&kv).token_key, dev_key, "saved with its key");

    switch(&mut t, "qa");
    assert_eq!(t.merged_vars_map()["USERNAME"], "b");
    send(&mut t);
    assert_eq!(seen.grants(), ["user=a", "user=b"], "b's token is fetched");
    assert_eq!(seen.last_auth(), "Bearer tok-b-2");
    assert!(
        !seen.auths()[1..].iter().any(|a| a.contains("tok-a")),
        "a's token never went under qa: {:?}",
        seen.auths()
    );
    let qa_key = manual_cache_key(&t.auth.oauth, &t.merged_vars_map());
    assert_ne!(qa_key, dev_key);
    assert_eq!(t.auth.oauth.token_key, qa_key);

    // A second qa send keeps b's (the request's own, now qa's).
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(seen.last_auth(), "Bearer tok-b-2");

    switch(&mut t, "dev");
    send(&mut t);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "a's cached token, no fetch"
    );
    assert_eq!(seen.last_auth(), "Bearer tok-a-1");
    assert_eq!(t.auth.oauth.token_key, dev_key);
}

/// The same through `kludge http send` (headless): a stored request
/// carrying a's token is sent under dev as it is, b's is fetched under qa
/// (and cached: a second qa send fetches none), dev again sends a's.
#[test]
fn headless_sends_follow_the_profiles_user() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let client = "client-headless";
    let mut auth = password_auth();
    let kv0 = store(
        &base,
        &[
            ("dev", user_vars(&base, client, "a")),
            ("qa", user_vars(&base, client, "b")),
        ],
        auth.clone(),
    );
    // What a tab leaves on the request after a dev send: a's token under
    // dev's key.
    let dev_vars: std::collections::BTreeMap<String, String> = user_vars(&base, client, "a")
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    auth.oauth.access_token = "tok-a-stored".into();
    auth.oauth.expires_at = now_secs() + 3600;
    auth.oauth.token_key = manual_cache_key(&auth.oauth, &dev_vars);
    let mut c: crate::Collection =
        serde_json::from_slice(&kv0.get(crate::TREE_COLLECTIONS, b"api").unwrap().unwrap())
            .unwrap();
    c.requests[0].auth = auth;
    crate::import::save_row(&*kv0, &c).unwrap();
    let req = |p: &str| HeadlessReq {
        profile: p.into(),
        cwd: std::env::temp_dir(),
        ..HeadlessReq::default()
    };
    let send =
        |p: &str| send_headless(kv0.clone(), rt.handle().clone(), &req(p), "api/r1", None).unwrap();

    assert_eq!(send("dev").status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(seen.last_auth(), "Bearer tok-a-stored");

    send("qa");
    assert_eq!(seen.grants(), ["user=b"]);
    assert_eq!(seen.last_auth(), "Bearer tok-b-1");
    send("qa");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "b's token from the cache");
    assert_eq!(seen.last_auth(), "Bearer tok-b-1");
    let t = token_headless(kv0.clone(), rt.handle().clone(), &req("qa"), "api/r1").unwrap();
    assert_eq!(t.token, "tok-b-1", "kludge http token says b's too");

    send("dev");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(seen.last_auth(), "Bearer tok-a-stored");
    assert!(
        !seen.auths()[1..3].iter().any(|a| a.contains("tok-a")),
        "{:?}",
        seen.auths()
    );
}

/// A request an older build saved: a live access token and a token URL,
/// no `token_key`. The token is not sent: the shared cache's (when it
/// has one) or a fetch.
#[test]
fn an_older_builds_saved_token_is_not_sent() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let mut auth = password_auth();
    auth.oauth.access_token = "old-live-token".into();
    auth.oauth.expires_at = now_secs() + 3600;
    let kv = store(&base, &[("dev", user_vars(&base, "client-old", "a"))], auth);
    let mut t = tab(&rt, &kv, "dev");
    assert!(t.auth.oauth.token_key.is_empty());
    send(&mut t);
    assert_eq!(seen.grants(), ["user=a"], "fetched, not trusted");
    assert_eq!(seen.last_auth(), "Bearer tok-a-1");

    // With a good cached row for the config: that one, no fetch.
    let mut auth = password_auth();
    auth.oauth.access_token = "old-live-token".into();
    auth.oauth.expires_at = now_secs() + 3600;
    let kv = store(
        &base,
        &[("dev", user_vars(&base, "client-old-2", "a"))],
        auth,
    );
    let mut t = tab(&rt, &kv, "dev");
    let key = manual_cache_key(&t.auth.oauth, &t.merged_vars_map());
    store_token(
        &*kv,
        &key,
        &CachedToken {
            access_token: "cached-for-a".into(),
            refresh_token: String::new(),
            expires_at: now_secs() + 3600,
            fetched_at: now_secs(),
        },
    );
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "no second fetch");
    assert_eq!(seen.last_auth(), "Bearer cached-for-a");
    assert_eq!(t.auth.oauth.token_key, key);
    assert!(!seen.auths().iter().any(|a| a.contains("old-live")));
}

/// a's refresh token on the request (its access token expired) is never
/// sent in a refresh for b: qa runs b's password grant, and the request
/// is left without a's refresh token. Under dev it is a's again.
#[test]
fn a_refresh_token_of_one_user_never_refreshes_another() {
    let rt = net_rt();
    let (base, _calls, seen) = token_server(false);
    let client = "client-refresh";
    let mut auth = password_auth();
    let dev_vars: std::collections::BTreeMap<String, String> = user_vars(&base, client, "a")
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    auth.oauth.access_token = "tok-a-expired".into();
    auth.oauth.refresh_token = "ra".into();
    auth.oauth.expires_at = now_secs() - 100;
    auth.oauth.token_key = manual_cache_key(&auth.oauth, &dev_vars);
    let kv = store(
        &base,
        &[
            ("dev", user_vars(&base, client, "a")),
            ("qa", user_vars(&base, client, "b")),
        ],
        auth,
    );
    let mut t = tab(&rt, &kv, "qa");
    send(&mut t);
    assert_eq!(
        seen.grants(),
        ["user=b"],
        "b's grant, not a's refresh token"
    );
    assert_eq!(seen.last_auth(), "Bearer tok-b-1");
    assert!(
        t.auth.oauth.refresh_token.is_empty(),
        "a's refresh token is not kept with b's token"
    );
    assert!(stored_oauth(&kv).refresh_token.is_empty());

    // The refresh-token path itself: a's under dev refreshes a.
    let mut auth = password_auth();
    auth.oauth.access_token = "tok-a-expired".into();
    auth.oauth.refresh_token = "ra".into();
    auth.oauth.expires_at = now_secs() - 100;
    auth.oauth.token_key = manual_cache_key(&auth.oauth, &dev_vars);
    let kv = store(
        &base,
        &[
            ("dev", user_vars(&base, client, "a")),
            ("qa", user_vars(&base, client, "b")),
        ],
        auth,
    );
    let mut t = tab(&rt, &kv, "dev");
    send(&mut t);
    assert_eq!(seen.grants(), ["user=b", "refresh=ra"]);
    assert_eq!(seen.last_auth(), "Bearer tok-rra-2");
}

/// The same user in two profiles: one fetch, one shared token.
#[test]
fn the_same_user_in_two_profiles_shares_one_token() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let client = "client-same";
    let kv = store(
        &base,
        &[
            ("dev", user_vars(&base, client, "a")),
            ("qa", user_vars(&base, client, "a")),
        ],
        password_auth(),
    );
    let mut t = tab(&rt, &kv, "dev");
    send(&mut t);
    switch(&mut t, "qa");
    send(&mut t);
    // Another tab on qa, over the same store, too.
    let mut t2 = tab(&rt, &kv, "qa");
    t2.auth.oauth.access_token.clear();
    send(&mut t2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(seen.auths(), ["Bearer tok-a-1"; 3]);
}

/// A pasted access token with no token URL goes as before, whatever the
/// profile; nothing is fetched.
#[test]
fn a_pasted_token_without_a_token_url_is_still_sent() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let mut auth = crate::Auth {
        kind: AuthKind::OAuth2,
        ..crate::Auth::default()
    };
    auth.oauth.access_token = "pasted-token-1".into();
    let kv = store(
        &base,
        &[
            ("dev", user_vars(&base, "client-paste", "a")),
            ("qa", user_vars(&base, "client-paste", "b")),
        ],
        auth,
    );
    let mut t = tab(&rt, &kv, "dev");
    send(&mut t);
    switch(&mut t, "qa");
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(seen.auths(), ["Bearer pasted-token-1"; 2]);
    // `yc` keeps it too.
    assert!(yc(&t).contains("Bearer pasted-token-1"));
}

/// A hand-typed access token (the Access token field's edit path) is the
/// profile's it was typed under: sent there with no fetch; under another
/// user's profile it is not.
#[test]
fn a_hand_typed_token_is_sent_under_its_profile() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let client = "client-typed";
    let kv = store(
        &base,
        &[
            ("dev", user_vars(&base, client, "a")),
            ("qa", user_vars(&base, client, "b")),
        ],
        password_auth(),
    );
    let mut t = tab(&rt, &kv, "dev");
    t.start_edit(crate::EditTarget::OAuth(OAuthField::AccessToken));
    crate::test_support::keys(&mut t, "typed-a\n");
    assert_eq!(t.auth.oauth.access_token, "typed-a");
    assert_eq!(
        t.auth.oauth.token_key,
        manual_cache_key(&t.auth.oauth, &t.merged_vars_map())
    );
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(seen.last_auth(), "Bearer typed-a");

    // Under qa: the Auth pane does not show it as b's, `yc` leaves it
    // out, and the send fetches b's.
    switch(&mut t, "qa");
    t.focused = crate::Pane::Request;
    t.request_tab = crate::REQUEST_TABS
        .iter()
        .position(|x| *x == "Auth")
        .unwrap();
    let sc = crate::test_support::screen(&mut t, 160, 40);
    assert!(sc.contains("(no token for this profile yet)"), "{sc}");
    let curl = yc(&t);
    assert!(!curl.contains("typed-a"), "{curl}");
    send(&mut t);
    assert_eq!(seen.grants(), ["user=b"]);
    assert_eq!(seen.last_auth(), "Bearer tok-b-1");
}

/// The preset version: one `JWT_OAUTH_CLIENT_ID` and URL, a
/// `JWT_OAUTH_USERNAME` per profile. dev gets a's token, qa b's (a fetch
/// for b), dev again a's from the cache with no fetch.
#[test]
fn preset_tokens_follow_the_profiles_user() {
    let rt = net_rt();
    let (base, calls, seen) = token_server(false);
    let preset = |user: &str| -> Vec<(&'static str, String)> {
        vec![
            ("JWT_OAUTH_URL", format!("{base}/token")),
            ("JWT_OAUTH_CLIENT_ID", "preset-client-users".to_string()),
            ("JWT_OAUTH_USERNAME", user.to_string()),
            ("JWT_OAUTH_PASSWORD", format!("pw-{user}")),
        ]
    };
    let auth = crate::Auth {
        preset: "JWT".into(),
        ..crate::Auth::default()
    };
    let kv = store(&base, &[("dev", preset("a")), ("qa", preset("b"))], auth);
    let mut t = tab(&rt, &kv, "dev");
    send(&mut t);
    assert_eq!(seen.grants(), ["user=a"]);
    assert_eq!(seen.last_auth(), "Bearer tok-a-1");
    let dev_key = t.preset_config_for("JWT").unwrap().unwrap().cache_key();

    switch(&mut t, "qa");
    send(&mut t);
    assert_eq!(seen.grants(), ["user=a", "user=b"]);
    assert_eq!(seen.last_auth(), "Bearer tok-b-2");
    let qa_key = t.preset_config_for("JWT").unwrap().unwrap().cache_key();
    assert_ne!(dev_key, qa_key, "the user is in the cache key");

    switch(&mut t, "dev");
    send(&mut t);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "a's cached token, no fetch"
    );
    assert_eq!(seen.last_auth(), "Bearer tok-a-1");
    assert_eq!(
        cached_token(&*kv, &dev_key).unwrap().access_token,
        "tok-a-1"
    );
    assert_eq!(cached_token(&*kv, &qa_key).unwrap().access_token, "tok-b-2");
}

/// The in-flight memo is the cache's key: two configs that differ only
/// in the password never take each other's token from it.
#[test]
fn the_in_flight_memo_is_keyed_like_the_cache() {
    let rt = net_rt();
    let (base, calls, _seen) = token_server(false);
    let mut o = crate::OAuth2State {
        grant: OAuthGrant::Password,
        token_url: format!("{base}/token"),
        client_id: "client-memo".into(),
        username: "a".into(),
        password: "pw-1".into(),
        ..crate::OAuth2State::default()
    };
    let vars = std::collections::BTreeMap::new();
    let one = rt
        .block_on(crate::oauth::ensure_fresh(&o, &vars))
        .unwrap()
        .unwrap();
    assert_eq!(one.token_key, manual_cache_key(&o, &vars));
    o.password = "pw-2".into();
    let two = rt
        .block_on(crate::oauth::ensure_fresh(&o, &vars))
        .unwrap()
        .unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "not the other password's memo"
    );
    assert_ne!(one.access_token, two.access_token);
}
