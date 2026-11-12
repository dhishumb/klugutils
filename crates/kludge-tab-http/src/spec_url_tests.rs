//! 7.7: `kludge http import <url>` (discovery, the re-import merge, the
//! token never stored), `send --edit`'s `auth`, `show --json`'s
//! `edit.auth` and the tab's `w` picker. Every server is a loopback
//! `serve` fake.

use std::sync::{Arc, Mutex};

use kludge_storage::{EnvStore, KvStore, MASK, Section};

use crate::headless::{
    HeadlessReq, SendError, UrlAuth, fetch_definition_headless, list_headless,
    send_edited_headless, show_headless,
};
use crate::import::url::FetchError;
use crate::import::{SPEC_BASE_VAR, import_spec};
use crate::request_edit::{AuthOverride, RequestEdit, problem};
use crate::test_support::{MemKv, Req, keys, net_rt, respond, serve, settle};
use crate::{Auth, AuthKind, Collection, HttpTab, TREE_COLLECTIONS};

const SPEC: &str = r#"{"openapi":"3.0.2","info":{"title":"Shop API","version":"1"},"paths":{
 "/items":{"get":{"tags":["items"],"summary":"List items"},
           "post":{"tags":["items"],"summary":"Create item","requestBody":{"content":{"application/json":{"example":{"name":"x"}}}}}},
 "/items/{id}":{"get":{"tags":["items"],"summary":"Get item"}},
 "/health":{"get":{"summary":"Health"}}}}"#;

const SPEC_YAML: &str =
    "openapi: 3.0.0\ninfo:\n  title: Yaml API\npaths:\n  /ping:\n    get:\n      summary: Ping\n";

/// FastAPI's `/docs` page, its definition at `url`.
fn swagger_page(url: &str) -> String {
    format!(
        r##"<!DOCTYPE html><html><head><title>Shop API - Swagger UI</title></head><body>
<div id="swagger-ui"></div>
<script>
    const ui = SwaggerUIBundle({{
        url: '{url}',
    "dom_id": "#swagger-ui",
    oauth2RedirectUrl: window.location.origin + '/docs/oauth2-redirect',
    }})
</script></body></html>"##
    )
}

/// A store with the seeded profiles (none defines `BASE`).
fn store() -> (Arc<MemKv>, Arc<dyn KvStore>) {
    let mem = Arc::new(MemKv::default());
    let kv: Arc<dyn KvStore> = mem.clone();
    EnvStore::new(kv.clone()).seed_defaults().unwrap();
    (mem, kv)
}

fn req() -> HeadlessReq {
    HeadlessReq {
        profile: "local".into(),
        cwd: std::env::temp_dir(),
        ..HeadlessReq::default()
    }
}

/// Every request a fake saw: `(path, authorization header)`.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

fn record(seen: &Seen, r: &Req) {
    seen.lock()
        .unwrap()
        .push((r.path.clone(), r.header("authorization").map(String::from)));
}

/// A fake answering `routes` (path -> (status, content type, body)), 404
/// otherwise, recording every request.
fn fake(routes: Vec<(&'static str, u16, &'static str, String)>) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    let base = serve(move |r, s| {
        record(&s2, &r);
        match routes.iter().find(|(p, ..)| *p == r.path) {
            Some((_, status, ct, body)) => respond(s, *status, ct, body),
            None => respond(s, 404, "text/plain", "not found"),
        }
    });
    (base, seen)
}

fn fetch(
    kv: &Arc<dyn KvStore>,
    url: &str,
    auth: &UrlAuth,
) -> Result<crate::import::url::Fetched, FetchError> {
    let rt = net_rt();
    fetch_definition_headless(kv.clone(), rt.handle().clone(), &req(), url, auth)
}

fn collections(kv: &Arc<dyn KvStore>) -> Vec<Collection> {
    crate::load_collections(&**kv)
}

#[test]
fn a_fastapi_docs_page_leads_to_its_definition_and_the_paths_are_ls_paths() {
    let (_, kv) = store();
    let (base, _) = fake(vec![
        ("/docs", 200, "text/html", swagger_page("/openapi.json")),
        ("/openapi.json", 200, "application/json", SPEC.into()),
    ]);
    let docs = format!("{base}/docs");
    let f = fetch(&kv, &docs, &UrlAuth::None).unwrap();
    assert_eq!(f.definition, format!("{base}/openapi.json"));
    assert_eq!(f.tried, [docs.clone(), format!("{base}/openapi.json")]);
    assert!(
        !format!("{f:?}").contains("Shop API"),
        "the Debug hides the text"
    );
    let r = import_spec(&kv, &f.text, &f.definition, &docs).unwrap();
    assert!(r.created);
    assert_eq!(
        (r.collection.as_str(), r.requests, r.added),
        ("Shop API", 4, 4)
    );
    let c = &collections(&kv)[0];
    assert_eq!(c.source_url, f.definition);
    let base_var = c.vars.iter().find(|v| v.key == SPEC_BASE_VAR).unwrap();
    assert_eq!(base_var.value, base, "no servers: the definition's origin");
    let get = c.requests.iter().find(|r| r.name == "Get item").unwrap();
    assert_eq!(get.url, "{{BASE}}/items/{{id}}");
    assert_eq!(get.folder, "items");
    assert_eq!(get.source_path, "GET /items/{id}");
    let rt = net_rt();
    let ls: Vec<String> = list_headless(kv.clone(), rt.handle().clone(), "")
        .unwrap()
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(r.paths, ls);
    assert_eq!(
        r.summary(),
        format!("imported Shop API from {base}/openapi.json: 4 requests (+4 ~0 -0, 0 kept)")
    );
}

#[test]
fn redoc_a_bare_yaml_spec_the_fallbacks_and_nothing() {
    let (_, kv) = store();
    let (base, _) = fake(vec![
        (
            "/redoc",
            200,
            "text/html",
            r#"<html><body><redoc spec-url="spec.yaml"></redoc></body></html>"#.into(),
        ),
        ("/spec.yaml", 200, "application/yaml", SPEC_YAML.into()),
    ]);
    let f = fetch(&kv, &format!("{base}/redoc"), &UrlAuth::None).unwrap();
    assert_eq!(f.definition, format!("{base}/spec.yaml"));
    let f = fetch(&kv, &format!("{base}/spec.yaml"), &UrlAuth::None).unwrap();
    assert_eq!(f.tried.len(), 1);
    // `/` is a 404 and `/openapi.json` too: `/v3/api-docs` wins.
    let (base, seen) = fake(vec![("/v3/api-docs", 200, "application/json", SPEC.into())]);
    let f = fetch(&kv, &format!("{base}/"), &UrlAuth::None).unwrap();
    assert_eq!(f.definition, format!("{base}/v3/api-docs"));
    let paths: Vec<String> = seen.lock().unwrap().iter().map(|s| s.0.clone()).collect();
    assert_eq!(paths, ["/", "/openapi.json", "/v3/api-docs"]);
    // Nothing anywhere: every URL tried is named.
    let (base, _) = fake(vec![("/", 200, "text/html", "<html>hello</html>".into())]);
    let e = fetch(&kv, &format!("{base}/"), &UrlAuth::None).unwrap_err();
    assert_eq!(
        e,
        FetchError::Failed(format!(
            "no OpenAPI 3 definition found (tried {base}/, {base}/openapi.json, {base}/v3/api-docs, {base}/swagger.json)"
        ))
    );
    // A refused connection ends it at once.
    let e = fetch(&kv, "http://127.0.0.1:9/docs", &UrlAuth::None).unwrap_err();
    assert!(
        matches!(&e, FetchError::Failed(m) if m.starts_with("http://127.0.0.1:9/docs: ")),
        "{e:?}"
    );
}

#[test]
fn swagger_2_is_refused_and_a_401_or_403_needs_auth() {
    let (_, kv) = store();
    let (base, _) = fake(vec![
        (
            "/swagger.json",
            200,
            "application/json",
            r#"{"swagger":"2.0","info":{"title":"old"},"paths":{}}"#.into(),
        ),
        (
            "/locked",
            401,
            "application/json",
            r#"{"detail":"no"}"#.into(),
        ),
        (
            "/forbidden",
            403,
            "application/json",
            r#"{"detail":"no"}"#.into(),
        ),
    ]);
    let e = fetch(&kv, &format!("{base}/swagger.json"), &UrlAuth::None).unwrap_err();
    assert_eq!(
        e.line(),
        format!("{base}/swagger.json is Swagger 2.0 (only OpenAPI 3 is imported)")
    );
    // Found only among the fallbacks: still named.
    let e = fetch(&kv, &format!("{base}/"), &UrlAuth::None).unwrap_err();
    assert_eq!(
        e.line(),
        format!("{base}/swagger.json is Swagger 2.0 (only OpenAPI 3 is imported)")
    );
    let e = fetch(&kv, &format!("{base}/locked"), &UrlAuth::None).unwrap_err();
    assert_eq!(
        e,
        FetchError::NeedsAuth {
            url: format!("{base}/locked"),
            status: 401
        }
    );
    assert_eq!(
        e.line(),
        format!("{base}/locked answered 401 - retry with --preset <PREFIX> or --token -")
    );
    let e = fetch(&kv, &format!("{base}/forbidden"), &UrlAuth::None).unwrap_err();
    assert!(matches!(e, FetchError::NeedsAuth { status: 403, .. }));
    assert!(import_spec(&kv, r#"{"swagger":"2.0"}"#, "http://h/s", "http://h/s").is_err());
    assert!(collections(&kv).is_empty());
}

const TOKEN: &str = "tok-secret-77";

#[test]
fn a_token_goes_to_its_origin_only_and_is_never_stored() {
    let (mem, kv) = store();
    // B: the definition, on another origin - it must never see the token.
    let (b, b_seen) = fake(vec![(
        "/openapi.json",
        200,
        "application/json",
        SPEC.into(),
    )]);
    let page = swagger_page(&format!("{b}/openapi.json"));
    let a_seen: Seen = Arc::default();
    let s2 = a_seen.clone();
    let a = serve(move |r, s| {
        record(&s2, &r);
        if r.header("authorization") != Some(&format!("Bearer {TOKEN}")) {
            respond(
                s,
                401,
                "application/json",
                r#"{"detail":"Not authenticated"}"#,
            );
        } else {
            respond(s, 200, "text/html", &page);
        }
    });
    let docs = format!("{a}/docs");
    assert!(matches!(
        fetch(&kv, &docs, &UrlAuth::None),
        Err(FetchError::NeedsAuth { .. })
    ));
    let auth = UrlAuth::Token(TOKEN.into());
    assert!(!format!("{auth:?}").contains(TOKEN));
    let f = fetch(&kv, &docs, &auth).unwrap();
    assert_eq!(f.definition, format!("{b}/openapi.json"));
    assert_eq!(
        a_seen.lock().unwrap().last().unwrap().1.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    assert!(b_seen.lock().unwrap().iter().all(|(_, h)| h.is_none()));
    import_spec(&kv, &f.text, &f.definition, &docs).unwrap();
    assert!(!mem.holds(TOKEN), "the import wrote the token");

    // A send with the token as this send's bearer: on the wire, not in the
    // store (the history row says `Bearer ********`).
    let (api, api_seen) = fake(vec![("/health", 200, "application/json", "{}".into())]);
    let mut r = req();
    r.vars.push((SPEC_BASE_VAR.into(), api.clone()));
    let edit = RequestEdit::parse(&format!(r#"{{"auth":{{"bearer":"{TOKEN}"}}}}"#)).unwrap();
    assert!(!format!("{edit:?}").contains(TOKEN));
    let rt = net_rt();
    let out = send_edited_headless(
        kv.clone(),
        rt.handle().clone(),
        &r,
        "Shop API/Health",
        None,
        Some(&edit),
    )
    .unwrap();
    assert_eq!(out.status, 200);
    assert_eq!(
        api_seen.lock().unwrap()[0].1.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    assert!(!mem.holds(TOKEN), "the send wrote the token");
    let row = kv
        .get(crate::TREE_HISTORY, &out.history_id.unwrap().to_be_bytes())
        .unwrap()
        .unwrap();
    let e: crate::history::HistoryEntry = serde_json::from_slice(&row).unwrap();
    let r = e.request.unwrap();
    assert_eq!(
        (r.auth.kind, r.auth.bearer_token.as_str()),
        (AuthKind::Bearer, MASK)
    );
}

/// A profile `local` with token preset `JWT` whose token endpoint is
/// `base/token` (it answers `tok-p-1`).
fn with_preset(kv: &Arc<dyn KvStore>, base: &str) {
    let envs = EnvStore::new(kv.clone());
    let mut p = envs.load("local").unwrap().unwrap();
    for (k, v) in [
        ("JWT_OAUTH_HOST", "auth.example.test".to_string()),
        ("JWT_OAUTH_CLIENT_ID", "client-1".to_string()),
        ("JWT_OAUTH_CLIENT_SECRET", "cs-hidden-1".to_string()),
        ("JWT_OAUTH_URL", format!("{base}/token")),
    ] {
        p.set(Section::Http, k, &v);
    }
    envs.save(&p).unwrap();
}

/// A fake with a token endpoint (`tok-p-1`) and every other path
/// answered 200 `{}` - or `/openapi.json` with the spec when the preset's
/// token came with it, 401 without.
fn preset_server() -> (String, Seen) {
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    let base = serve(move |r, s| {
        record(&s2, &r);
        if r.path.starts_with("/token") {
            respond(
                s,
                200,
                "application/json",
                r#"{"access_token":"tok-p-1","expires_in":3600}"#,
            );
        } else if r.path == "/openapi.json" {
            if r.header("authorization") == Some("Bearer tok-p-1") {
                respond(s, 200, "application/json", SPEC);
            } else {
                respond(s, 401, "application/json", "{}");
            }
        } else {
            respond(s, 200, "application/json", "{}");
        }
    });
    (base, seen)
}

#[test]
fn a_preset_token_fetches_the_definition() {
    let (_, kv) = store();
    let (base, _) = preset_server();
    with_preset(&kv, &base);
    let url = format!("{base}/openapi.json");
    assert!(matches!(
        fetch(&kv, &url, &UrlAuth::None),
        Err(FetchError::NeedsAuth { .. })
    ));
    let f = fetch(&kv, &url, &UrlAuth::Preset("jwt".into())).unwrap();
    assert_eq!(f.definition, url);
    let e = fetch(&kv, &url, &UrlAuth::Preset("NOPE".into())).unwrap_err();
    assert!(e.line().contains("the presets are JWT"), "{}", e.line());
}

/// SPEC v2: `Get item` renamed (updated), `/health` gone, `/orders` new;
/// the server URL `servers`.
fn spec_v2(server: &str) -> String {
    format!(
        r#"{{"openapi":"3.0.2","info":{{"title":"Shop API"}},"servers":[{{"url":"{server}"}}],"paths":{{
 "/items":{{"get":{{"tags":["items"],"summary":"List items"}},
           "post":{{"tags":["items"],"summary":"Create item","requestBody":{{"content":{{"application/json":{{"example":{{"name":"x"}}}}}}}}}}}},
 "/items/{{id}}":{{"get":{{"tags":["items"],"summary":"Fetch one item"}}}},
 "/orders":{{"get":{{"tags":["orders"],"summary":"List orders"}}}}}}}}"#
    )
}

#[test]
fn a_reimport_of_the_same_definition_updates_one_collection() {
    let (_, kv) = store();
    let def = "http://127.0.0.1:9/openapi.json";
    // Another collection already holds the title: the first import is `(2)`.
    crate::import::save_row(
        &*kv,
        &Collection {
            name: "Shop API".into(),
            ..Collection::default()
        },
    )
    .unwrap();
    let r = import_spec(&kv, SPEC, def, "http://127.0.0.1:9/docs").unwrap();
    assert_eq!(r.collection, "Shop API (2)");
    // The user's own: a request, a var, the collection's auth and header,
    // an edit to `List items`, and BASE left as imported.
    let mut c = collections(&kv)
        .into_iter()
        .find(|c| c.name == "Shop API (2)")
        .unwrap();
    let mut mine = crate::import::blank_request("mine", "GET");
    mine.url = "{{BASE}}/mine".into();
    c.requests.push(mine);
    c.vars.push(crate::import::kv("X", "1", true));
    c.auth = Auth {
        kind: AuthKind::Bearer,
        bearer_token: "{{TOKEN}}".into(),
        ..Auth::default()
    };
    c.headers.push(crate::import::kv("X-Team", "a", true));
    let list = c
        .requests
        .iter_mut()
        .find(|r| r.name == "List items")
        .unwrap();
    list.headers.push(crate::import::kv("X-Mine", "1", true));
    crate::import::save_row(&*kv, &c).unwrap();

    let r = import_spec(&kv, &spec_v2("/v2"), def, def).unwrap();
    assert!(!r.created);
    assert_eq!(r.collection, "Shop API (2)");
    assert_eq!(
        (r.added, r.updated, r.removed, r.kept, r.requests),
        (1, 1, 1, 1, 5)
    );
    let all = collections(&kv);
    assert_eq!(all.len(), 2, "one collection per definition");
    let c = all.iter().find(|c| c.name == "Shop API (2)").unwrap();
    let names: Vec<&str> = c.requests.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "List items",
            "Create item",
            "Fetch one item",
            "mine",
            "List orders"
        ]
    );
    let list = c.requests.iter().find(|r| r.name == "List items").unwrap();
    assert!(
        list.headers.iter().any(|h| h.key == "X-Mine"),
        "an unchanged op keeps its edits"
    );
    assert!(c.vars.iter().any(|v| v.key == "X"));
    assert_eq!(c.auth.bearer_token, "{{TOKEN}}");
    assert_eq!(c.headers[0].key, "X-Team");
    let base = |c: &Collection| {
        c.vars
            .iter()
            .find(|v| v.key == SPEC_BASE_VAR)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(base(c), "http://127.0.0.1:9/v2", "BASE followed the spec");
    assert!(c.folders.contains(&"orders".to_string()));
    // The user sets BASE: the next import leaves it.
    let mut c = c.clone();
    c.vars
        .iter_mut()
        .find(|v| v.key == SPEC_BASE_VAR)
        .unwrap()
        .value = "http://mine.test".into();
    crate::import::save_row(&*kv, &c).unwrap();
    let r = import_spec(&kv, &spec_v2("/v3"), def, def).unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.kept), (0, 0, 0, 1));
    let c = collections(&kv)
        .into_iter()
        .find(|c| c.name == "Shop API (2)")
        .unwrap();
    assert_eq!(base(&c), "http://mine.test");
    assert_eq!(c.source_base, "http://127.0.0.1:9/v3");
    // A file import of the same spec is the old path: `baseUrl`, no keys.
    let imp = crate::import::openapi::parse(SPEC).unwrap();
    assert!(
        imp.collection
            .requests
            .iter()
            .all(|r| r.source_path.is_empty())
    );
    assert!(imp.collection.requests[0].url.starts_with("{{baseUrl}}"));
}

/// Collection `api`: `get` (a saved `Authorization` header and Basic
/// auth) under folder `users` (whose auth is Bearer `{{TOKEN}}`), and
/// `inh` inheriting it.
fn auth_store(base: &str) -> (Arc<MemKv>, Arc<dyn KvStore>) {
    let (mem, kv) = store();
    with_preset(&kv, base);
    let mut c = Collection {
        name: "api".into(),
        ..Collection::default()
    };
    c.folder_settings.insert(
        "users".into(),
        crate::inherit::FolderSettings {
            auth: Auth {
                kind: AuthKind::Bearer,
                bearer_token: "{{TOKEN}}".into(),
                ..Auth::default()
            },
            ..Default::default()
        },
    );
    c.auth.preset = "JWT".into();
    let mut get = crate::import::blank_request("get", "GET");
    get.folder = "users".into();
    get.url = format!("{base}/users/1");
    get.headers
        .push(crate::import::kv("Authorization", "Bearer saved-1", true));
    get.auth = Auth {
        kind: AuthKind::Basic,
        basic_username: "u".into(),
        basic_password: "p".into(),
        ..Auth::default()
    };
    let mut inh = crate::import::blank_request("inh", "GET");
    inh.folder = "users".into();
    inh.url = format!("{base}/users/2");
    inh.auth.kind = AuthKind::Inherit;
    let mut top = crate::import::blank_request("top", "GET");
    top.url = format!("{base}/top");
    top.auth.kind = AuthKind::Inherit;
    let mut lit = crate::import::blank_request("lit", "GET");
    lit.url = format!("{base}/lit");
    lit.auth = Auth {
        kind: AuthKind::Bearer,
        bearer_token: "literal-tok-9".into(),
        ..Auth::default()
    };
    let mut oauth = crate::import::blank_request("oauth", "GET");
    oauth.url = format!("{base}/oauth");
    oauth.auth.kind = AuthKind::OAuth2;
    oauth.auth.oauth.access_token = "oauth-tok-9".into();
    c.requests = vec![get, inh, top, lit, oauth];
    crate::import::save_row(&*kv, &c).unwrap();
    (mem, kv)
}

fn send_edit(
    kv: &Arc<dyn KvStore>,
    path: &str,
    edit: &str,
) -> Result<crate::headless::SendOutcome, SendError> {
    let rt = net_rt();
    let e = RequestEdit::parse(edit).unwrap();
    send_edited_headless(
        kv.clone(),
        rt.handle().clone(),
        &req(),
        path,
        None,
        Some(&e),
    )
}

/// Every `authorization` header the last request carried.
fn last_auth_headers(seen_all: &Arc<Mutex<Vec<Req>>>) -> Vec<String> {
    seen_all
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|r| !r.path.starts_with("/token"))
        .map(|r| {
            r.headers
                .iter()
                .filter(|(k, _)| k == "authorization")
                .map(|(_, v)| v.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn whole_server() -> (String, Arc<Mutex<Vec<Req>>>) {
    let all: Arc<Mutex<Vec<Req>>> = Arc::default();
    let a2 = all.clone();
    let base = serve(move |r, s| {
        let token = r.path.starts_with("/token");
        a2.lock().unwrap().push(r);
        if token {
            respond(
                s,
                200,
                "application/json",
                r#"{"access_token":"tok-p-1","expires_in":3600}"#,
            );
        } else {
            respond(s, 200, "application/json", "{}");
        }
    });
    (base, all)
}

#[test]
fn edit_auth_puts_the_preset_or_the_bearer_on_the_wire_once() {
    let (base, all) = whole_server();
    let (mem, kv) = auth_store(&base);
    let before = kv.get(TREE_COLLECTIONS, b"api").unwrap();
    // As saved: Basic plus the saved header (two `Authorization`s).
    send_edit(&kv, "api/users/get", "{}").unwrap();
    assert_eq!(last_auth_headers(&all).len(), 2);
    let out = send_edit(&kv, "api/users/get", r#"{"auth":{"bearer":"tok-b-1"}}"#).unwrap();
    assert_eq!(last_auth_headers(&all), ["Bearer tok-b-1"]);
    let h = crate::headless::history_entry_headless(&*kv, out.history_id.unwrap(), true).unwrap();
    let j = serde_json::to_value(&h).unwrap().to_string();
    assert!(!j.contains("tok-b-1") && !j.contains("saved-1"), "{j}");
    // The preset (any case), over an Authorization header in the edit too.
    let out = send_edit(
        &kv,
        "api/users/get",
        r#"{"headers":{"Authorization":"Bearer edit-2"},"auth":{"preset":"jwt"}}"#,
    )
    .unwrap();
    assert_eq!(last_auth_headers(&all), ["Bearer tok-p-1"]);
    let row = kv
        .get(crate::TREE_HISTORY, &out.history_id.unwrap().to_be_bytes())
        .unwrap()
        .unwrap();
    let e: crate::history::HistoryEntry = serde_json::from_slice(&row).unwrap();
    let r = e.request.unwrap();
    assert_eq!(r.auth.preset, "JWT");
    assert!(
        r.headers
            .iter()
            .all(|h| !h.key.eq_ignore_ascii_case("authorization"))
    );
    // An inheriting request's folder Bearer is replaced too.
    send_edit(&kv, "api/users/inh", r#"{"auth":{"bearer":"tok-b-3"}}"#).unwrap();
    assert_eq!(last_auth_headers(&all), ["Bearer tok-b-3"]);
    // An unknown preset: exit 2 naming the presets, nothing sent.
    let n = all.lock().unwrap().len();
    let e = send_edit(&kv, "api/users/get", r#"{"auth":{"preset":"NOPE"}}"#).unwrap_err();
    assert_eq!(
        e,
        SendError::Edit(problem::auth_unknown_preset(
            "NOPE",
            "local",
            "the presets are JWT"
        ))
    );
    assert_eq!(all.lock().unwrap().len(), n);
    // Nothing saved; the token never stored.
    assert_eq!(kv.get(TREE_COLLECTIONS, b"api").unwrap(), before);
    assert!(!mem.holds("tok-b-1") && !mem.holds("tok-b-3"));
}

#[test]
fn edit_auth_refusals_are_one_line_each() {
    let err = |t: &str| RequestEdit::parse(t).unwrap_err();
    assert_eq!(
        err(r#"{"auth":{"basic":"x"}}"#),
        problem::auth_unknown_key("basic")
    );
    assert_eq!(
        err(r#"{"auth":{"preset":"A","bearer":"b"}}"#),
        problem::AUTH_BOTH
    );
    assert_eq!(err(r#"{"auth":{}}"#), problem::AUTH_NEITHER);
    assert_eq!(
        err(r#"{"auth":{"preset":" "}}"#),
        problem::auth_empty("preset")
    );
    assert_eq!(
        err(r#"{"auth":{"bearer":""}}"#),
        problem::auth_empty("bearer")
    );
    assert_eq!(
        err(r#"{"auth":{"bearer":"ab********"}}"#),
        problem::AUTH_BEARER_MASKED
    );
    assert_eq!(
        err(r#"{"auth":"JWT"}"#),
        problem::wrong_type(
            "auth",
            "an object ({\"preset\": \"<PREFIX>\"} or {\"bearer\": \"<token>\"}) or null",
            "a string"
        )
    );
    assert_eq!(
        err(r#"{"auth":{"bearer":1}}"#),
        problem::wrong_type("auth.bearer", "a string", "a number")
    );
    assert_eq!(RequestEdit::parse(r#"{"auth":null}"#).unwrap().auth, None);
    let e = RequestEdit::parse(r#"{"auth":{"bearer":"tok-z-1"}}"#).unwrap();
    assert_eq!(e.auth, Some(AuthOverride::Bearer("tok-z-1".into())));
    assert!(!format!("{e:?}").contains("tok-z-1"), "{e:?}");
    assert_eq!(e.summary(), "auth (a bearer token)");
    let e = RequestEdit::parse(r#"{"auth":{"preset":"jwt"}}"#).unwrap();
    assert_eq!(e.summary(), "auth (preset jwt)");
}

#[test]
fn show_json_edit_auth_names_the_kind_its_origin_and_never_the_token() {
    let (base, _) = whole_server();
    let (_, kv) = auth_store(&base);
    let rt = net_rt();
    let auth = |path: &str, reveal: bool| {
        let s = show_headless(kv.clone(), rt.handle().clone(), &req(), path, reveal).unwrap();
        serde_json::to_value(&s.edit.auth).unwrap()
    };
    let j = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
    assert_eq!(
        auth("api/users/get", false),
        j(r#"{"type":"basic","preset":null,"from":"request","token":null}"#)
    );
    assert_eq!(
        auth("api/users/inh", false),
        j(r#"{"type":"bearer","preset":null,"from":"folder users","token":null}"#),
        "a placeholder bearer is no literal token"
    );
    assert_eq!(
        auth("api/top", false),
        j(r#"{"type":"none","preset":"JWT","from":"collection api","token":null}"#)
    );
    for reveal in [false, true] {
        assert_eq!(
            auth("api/lit", reveal),
            j(r#"{"type":"bearer","preset":null,"from":"request","token":"********"}"#)
        );
        assert_eq!(
            auth("api/oauth", reveal),
            j(r#"{"type":"oauth2","preset":null,"from":"request","token":"********"}"#)
        );
    }
    let s = show_headless(kv.clone(), rt.handle().clone(), &req(), "api/lit", true).unwrap();
    assert!(
        !serde_json::to_string(&s.edit.auth)
            .unwrap()
            .contains("literal-tok-9")
    );
}

/// A tab over `kv` with request `path` loaded, the URL bar focused.
fn tab_on(kv: &Arc<dyn KvStore>, rt: &tokio::runtime::Runtime, path: &str) -> HttpTab {
    let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &req()).unwrap();
    let (col, i) = t.request_of_path(path).unwrap();
    t.load_request(col, i);
    t.focused = crate::Pane::Url;
    t
}

fn picker_items(t: &HttpTab) -> Vec<String> {
    match &t.popup {
        Some(crate::popup::Popup::Pick { items, .. }) => items.clone(),
        _ => Vec::new(),
    }
}

#[test]
fn the_w_picker_sends_once_with_the_choice_and_saves_nothing() {
    let (base, all) = whole_server();
    let (mem, kv) = auth_store(&base);
    let rt = net_rt();
    let before = kv.get(TREE_COLLECTIONS, b"api").unwrap();
    let mut t = tab_on(&kv, &rt, "api/users/inh");
    keys(&mut t, "w");
    assert_eq!(
        picker_items(&t),
        [
            "as saved (bearer from folder users)".to_string(),
            format!("preset {}", jwt_label(&t)),
            "paste a token...".to_string(),
        ]
    );
    // The preset row: one send with its token.
    keys(&mut t, "2");
    assert!(settle(&mut t, |t| t.send_rx.is_none()), "the send finished");
    assert_eq!(last_auth_headers(&all), ["Bearer tok-p-1"]);
    assert!(t.send_auth.is_none());
    // The next `s` is as saved again (the folder's `{{TOKEN}}`: unset).
    keys(&mut t, "s");
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert_ne!(last_auth_headers(&all), ["Bearer tok-p-1"]);
    // `paste a token...`: a masked form, then one send with it.
    keys(&mut t, "w");
    keys(&mut t, "G\n");
    assert!(matches!(
        t.popup,
        Some(crate::popup::Popup::Form {
            kind: crate::popup::FormKind::SendToken,
            ..
        })
    ));
    keys(&mut t, "tok-typed-5");
    let screen = crate::test_support::screen(&mut t, 120, 40);
    assert!(!screen.contains("tok-typed-5"), "{screen}");
    keys(&mut t, "\n");
    assert!(t.popup.is_none());
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert_eq!(last_auth_headers(&all), ["Bearer tok-typed-5"]);
    // `Esc` sends nothing.
    let n = all.lock().unwrap().len();
    keys(&mut t, "w\x1b");
    assert!(t.popup.is_none());
    assert_eq!(all.lock().unwrap().len(), n);
    // Nothing saved; the typed token in no row.
    assert_eq!(kv.get(TREE_COLLECTIONS, b"api").unwrap(), before);
    assert!(!mem.holds("tok-typed-5"));
    assert!(!t.dirty);
}

/// The picker's preset row as the tab names it (the display name may
/// equal the prefix).
fn jwt_label(t: &HttpTab) -> String {
    let p = t
        .discovered_presets()
        .into_iter()
        .find(|p| p.prefix == "JWT")
        .unwrap();
    if p.name.eq_ignore_ascii_case(&p.prefix) {
        "JWT".into()
    } else {
        format!("JWT - {}", p.name)
    }
}
