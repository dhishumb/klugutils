//! Tests for the providers block (`providers.rs`), over the in-memory
//! `MockValkeyReader`.

use std::sync::Arc;

use crossterm::event::KeyCode;
use kludge_config::{Config, ProvidersConfig};
use kludge_storage::KvStore;
use kludge_tab_api::{MockValkeyReader, Tab};

use super::*;
use crate::test_support::{MemKv, keys, net_rt, press, screen, serve};
use crate::{HttpTab, SidebarRef};

const PREFIX: &str = "adaptv2:dev:";

/// The third example of the brief: seven string fields.
const MOVERS: &str = r#"{"input": {"symbols": ".ttpg_re", "quotedisplay": "equityTrade", "productid": "oltx", "additionalquotefields": "y", "quotetype": "D", "pro": "N", "international": "y"}, "providername": "getMarketMovers"}"#;

/// The no-target error for `name`.
fn no_target(name: &str) -> String {
    format!(
        "provider {name}: no runprovider request open or in a collection - make one first (POST {{{{BASE}}}}/runprovider)"
    )
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn cfg() -> ProvidersConfig {
    ProvidersConfig {
        valkey: "dev-cache".into(),
        prefix: PREFIX.into(),
        security_context: "{\"user\":\"ctx-1\"}".into(),
        ..ProvidersConfig::default()
    }
}

fn config_with(p: ProvidersConfig) -> Arc<Config> {
    let mut c = Config::default();
    c.http.providers = p;
    Arc::new(c)
}

/// The keys of the three providers, in the three shapes: a hash with the
/// schema field, a `:schema` string key, a `/schema` string key (plus a
/// stray key under the name and one outside the prefix).
fn mock() -> Arc<MockValkeyReader> {
    let m = Arc::new(MockValkeyReader::new());
    m.set_hash(&format!("{PREFIX}getMarketMovers"), "schema", MOVERS);
    m.set_string(
        &format!("{PREFIX}AddressValidation:schema"),
        r#"{"input": {"address": "100 new millennium way durham nc"}, "providername": "AddressValidation"}"#,
    );
    m.set_string(
        &format!("{PREFIX}RepAvailability/schema"),
        r#"{"businessUnit": "PI", "topicCodes": "TEC", "limit": 5}"#,
    );
    m.set_string(&format!("{PREFIX}RepAvailability/other"), "x");
    m.set_string("adaptv2:qa:Elsewhere", "x");
    m
}

fn tab(
    rt: &tokio::runtime::Runtime,
    kv: Arc<dyn KvStore>,
    reader: Option<Arc<MockValkeyReader>>,
    p: ProvidersConfig,
) -> HttpTab {
    let t = HttpTab::new(
        kv,
        rt.handle().clone(),
        &kludge_tab_api::SessionCtx::default(),
    );
    let mut t = match reader {
        Some(r) => t.with_valkey(r),
        None => t,
    };
    t.config_changed(&config_with(p));
    t
}

/// Poll until the list and the schema reads are merged.
fn drain(t: &mut HttpTab) {
    for _ in 0..20 {
        t.poll();
        if t.providers.listing.is_none() && t.providers.reading.is_none() {
            return;
        }
    }
    panic!("the providers work did not finish");
}

fn status(t: &HttpTab) -> String {
    t.status
        .as_ref()
        .map(|(m, _)| m.clone())
        .unwrap_or_default()
}

/// From the tree's first row up to the providers block: `k` into the
/// Flows block's head (8.9; no flows here), `k` again into the providers.
fn up_to_providers(t: &mut HttpTab) {
    press(t, KeyCode::Char('k'));
    assert_eq!(t.flows.cursor, Some(0), "the Flows block's head first");
    press(t, KeyCode::Char('k'));
}

/// The cursor on the providers row, the list on.
fn listed(t: &mut HttpTab) {
    up_to_providers(t);
    assert_eq!(t.providers.cursor, Some(0));
    keys(t, "m");
    drain(t);
}

fn row_of<'a>(sc: &'a str, needle: &str) -> &'a str {
    sc.lines().find(|l| l.contains(needle)).unwrap_or("")
}

/// A collection named `name` holding `reqs` as `(name, url)`, saved.
fn put_collection(kv: &dyn KvStore, name: &str, reqs: &[(&str, &str)]) {
    let mut c = crate::Collection {
        name: name.into(),
        ..crate::Collection::default()
    };
    for (n, u) in reqs {
        let mut r = crate::import::blank_request(n, "POST");
        r.url = (*u).into();
        c.requests.push(r);
    }
    crate::import::save_row(kv, &c).unwrap();
}

/// `api`: a health check and the runprovider request.
fn put_api(kv: &dyn KvStore) {
    put_collection(
        kv,
        "api",
        &[
            ("health", "{{BASE}}/health"),
            ("run", "{{BASE}}/runprovider"),
        ],
    );
}

/// `(collection, request)` of request `req` in collection `col` (names).
fn find(t: &HttpTab, col: &str, req: &str) -> (usize, usize) {
    let c = t.collections.iter().position(|c| c.name == col).unwrap();
    let r = t.collections[c]
        .requests
        .iter()
        .position(|r| r.name == req)
        .unwrap();
    (c, r)
}

/// Every collection's request count, by name.
fn counts(t: &HttpTab) -> Vec<(String, usize)> {
    t.collections
        .iter()
        .map(|c| (c.name.clone(), c.requests.len()))
        .collect()
}

fn body_json(t: &HttpTab) -> serde_json::Value {
    serde_json::from_str(&t.body).unwrap_or_else(|e| panic!("{e}: {}", t.body))
}

/// Shown row of `name` (1-based, the block's cursor position).
fn row(t: &HttpTab, name: &str) -> usize {
    1 + t
        .providers
        .shown
        .iter()
        .position(|&i| t.providers.names[i] == name)
        .unwrap()
}

#[test]
fn names_come_from_the_three_key_shapes() {
    let keys: Vec<String> = [
        "adaptv2:dev:RepAvailability",
        "adaptv2:dev:RepAvailability:schema",
        "adaptv2:dev:RepAvailability/x",
        "adaptv2:dev:AddressValidation:schema",
        "adaptv2:dev:",
        "adaptv2:qa:Nope",
        "adaptv2:dev:getMarketMovers",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        provider_names(&keys, PREFIX),
        vec!["AddressValidation", "getMarketMovers", "RepAvailability"]
    );
}

#[test]
fn a_sample_still_blanks_and_a_json_schema_gives_a_sample() {
    let (b, n) = blank_strings(
        r#"{"b": "x", "a": {"k\"q": "v", "n": 1, "t": true, "z": null, "l": ["s", 2]}}"#,
    );
    assert_eq!(
        b,
        r#"{"b": "", "a": {"k\"q": "", "n": 1, "t": true, "z": null, "l": ["", 2]}}"#
    );
    assert_eq!(n, 3);

    // A sample body: its strings blanked, its `input` the input.
    let (body, n, filled) = body_from_schema("getMarketMovers", Some(MOVERS));
    assert_eq!((n, filled), (7, Filled::Sample), "seven string fields");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["providername"], "getMarketMovers");
    let input = v["input"].as_object().unwrap();
    assert_eq!(input.len(), 7);
    assert!(input.values().all(|s| s == ""), "{body}");
    // The sample's order survives (no re-sorting).
    let at = |k: &str| body.find(k).unwrap();
    assert!(at("symbols") < at("quotedisplay") && at("quotedisplay") < at("international"));
    assert!(at("\"input\"") < at("\"providername\""));

    // No `input` key: the whole object is the input.
    let (body, n, _) = body_from_schema("R", Some(r#"{"a": "x", "limit": 5}"#));
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (v["input"]["a"].as_str(), v["input"]["limit"].as_i64(), n),
        (Some(""), Some(5), 2)
    );

    // A JSON Schema: a sample generated from it, in its order.
    let schema = r#"{"type": "object", "properties": {"zeta": {"type": "string"}, "alpha": {"type": "integer", "default": 7}, "list": {"type": "array", "items": {"type": "boolean"}}}}"#;
    let (body, n, filled) = body_from_schema("Q", Some(schema));
    assert_eq!((n, filled), (3, Filled::Schema));
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["input"],
        serde_json::json!({"zeta": "", "alpha": 7, "list": [false]})
    );
    assert!(body.find("zeta").unwrap() < body.find("alpha").unwrap());
    // A schema that describes the whole body: its `input` unwraps.
    let whole = r#"{"type": "object", "properties": {"input": {"type": "object", "properties": {"id": {"type": "string"}}}, "providername": {"type": "string"}}}"#;
    let (body, n, _) = body_from_schema("Q", Some(whole));
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"input": {"id": ""}, "providername": "Q"})
    );
    assert_eq!(n, 1);

    // Not JSON: the raw text. No schema: an empty input.
    let (body, _, filled) = body_from_schema("R", Some("not json {"));
    assert_eq!((body.as_str(), filled), ("not json {", Filled::Text));
    let (body, n, filled) = body_from_schema("R", None);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!((v["input"].as_object().unwrap().len(), n), (0, 0));
    assert_eq!(filled, Filled::Empty);
    assert_eq!(cut("abcdef", 3), "abc...");
    assert_eq!(cut("abc", 3), "abc");
}

#[test]
fn the_runprovider_url_is_its_last_segment() {
    for yes in [
        "https://x/api/runprovider",
        "https://x/API/RunProvider/",
        "{{BASE}}/runprovider?debug=1",
        "{{BASE}}/runprovider#top",
        "runprovider",
    ] {
        assert!(is_runprovider(yes), "{yes}");
    }
    for no in [
        "https://x/runproviders",
        "https://x/runprovider/extra",
        "https://x/health",
        "",
        "  ",
    ] {
        assert!(!is_runprovider(no), "{no}");
    }
}

#[test]
fn unconfigured_or_without_the_cloud_addon_the_row_is_inert() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), ProvidersConfig::default());
    let sc = screen(&mut t, 260, 30);
    assert!(
        sc.contains("+ providers  (set [http.providers] valkey, prefix)"),
        "{sc}"
    );
    up_to_providers(&mut t);
    keys(&mut t, "m\n/");
    t.poll();
    assert!(!t.providers.on && t.providers.query.is_none());
    assert!(
        status(&t).contains("set [http.providers]") || status(&t).contains("off"),
        "{}",
        status(&t)
    );
    assert!(m.calls().is_empty(), "no Valkey call");

    // The slim build (no Cloud addon): no reader.
    let mut t = tab(&rt, kv, None, cfg());
    let sc = screen(&mut t, 260, 30);
    assert!(sc.contains("+ providers  (needs the Cloud addon)"), "{sc}");
    up_to_providers(&mut t);
    keys(&mut t, "m");
    assert!(!t.providers.on && status(&t).contains("Cloud addon"));
}

/// Plan test 1: `Enter` on an unsaved provider with the runprovider
/// request in front fills that request in place.
#[test]
fn enter_fills_the_runprovider_request_in_front_in_place() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg());
    let (col, req) = find(&t, "api", "run");
    t.open_request_tab(col, req);
    let before = counts(&t);
    listed(&mut t);
    assert_eq!(m.calls(), vec![format!("SCAN dev-cache {PREFIX}*")]);
    m.clear_calls();
    // getMarketMovers: a hash -> TYPE + HGET.
    keys(&mut t, "jj\n");
    drain(&mut t);
    let k = format!("{PREFIX}getMarketMovers");
    assert_eq!(
        m.calls(),
        vec![
            format!("TYPE dev-cache {k}"),
            format!("HGET dev-cache {k} schema")
        ]
    );
    assert_eq!(
        status(&t),
        "provider getMarketMovers: body from the schema (7 fields; s saves it as the entry)"
    );
    // The request in front, filled; nothing added, nothing saved.
    assert_eq!(t.current, Some(SidebarRef::Request { col, req }));
    assert_eq!(t.slots.len(), 1, "no new tab");
    assert_eq!(counts(&t), before, "no request added anywhere");
    let v = body_json(&t);
    assert_eq!(v["providername"], "getMarketMovers");
    assert_eq!(v["input"].as_object().unwrap().len(), 7);
    assert_eq!(t.body_kind, crate::BodyKind::Json);
    assert!(t.dirty, "marked modified like a hand edit");
    assert_eq!(t.url, "{{BASE}}/runprovider", "the URL untouched");
    let stored = crate::load_collections(&*kv);
    let c = stored.iter().find(|c| c.name == "api").unwrap();
    assert_eq!(c.requests.len(), 2);
    assert!(
        c.requests[1].body.is_empty(),
        "the request itself not saved"
    );
    // The shared header and its variable on the request's collection.
    let c = &t.collections[col];
    assert!(
        c.headers
            .iter()
            .any(|h| h.key == "security_context" && h.value == "{{security_context}}")
    );
    assert!(
        c.vars
            .iter()
            .any(|v| v.key == "security_context" && v.value == "{\"user\":\"ctx-1\"}")
    );
    assert!(
        !screen(&mut t, 120, 30).contains("getMarketMovers  saved"),
        "no entry until s"
    );

    // AddressValidation: a string key -> TYPE + GET `:schema`.
    m.clear_calls();
    t.providers.cursor = Some(row(&t, "AddressValidation"));
    keys(&mut t, "\n");
    drain(&mut t);
    let k = format!("{PREFIX}AddressValidation");
    assert_eq!(
        m.calls(),
        vec![
            format!("TYPE dev-cache {k}"),
            format!("GET dev-cache {k}:schema")
        ]
    );
    assert_eq!(body_json(&t)["providername"], "AddressValidation");

    // RepAvailability: `:schema` missing -> `/schema`.
    m.clear_calls();
    t.providers.cursor = Some(row(&t, "RepAvailability"));
    keys(&mut t, "\n");
    drain(&mut t);
    let k = format!("{PREFIX}RepAvailability");
    assert_eq!(
        m.calls(),
        vec![
            format!("TYPE dev-cache {k}"),
            format!("GET dev-cache {k}:schema"),
            format!("GET dev-cache {k}/schema"),
        ]
    );
    assert_eq!(t.current, Some(SidebarRef::Request { col, req }));
    assert_eq!(counts(&t), before);
    // The context never reaches a status line.
    assert!(!status(&t).contains("ctx-1"));
}

/// Plan test 2: where the runprovider request is found.
#[test]
fn the_target_is_opened_found_anywhere_or_named() {
    let rt = rt();
    // In a collection, no tab open: opened and filled.
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv, Some(m.clone()), cfg());
    assert!(t.current.is_none());
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    let (col, req) = find(&t, "api", "run");
    assert_eq!(t.current, Some(SidebarRef::Request { col, req }));
    assert_eq!(body_json(&t)["providername"], "getMarketMovers");

    // `[http.providers] collection` first, then any collection.
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    put_collection(&*kv, "providers", &[("mine", "https://gw/x/runprovider/")]);
    let mut t = tab(&rt, kv, Some(mock()), cfg());
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    let (col, req) = find(&t, "providers", "mine");
    assert_eq!(t.current, Some(SidebarRef::Request { col, req }));

    // The front tab is another request; an open tab has the runprovider
    // one: that tab comes forward.
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv, Some(mock()), cfg());
    let (col, run) = find(&t, "api", "run");
    let (_, health) = find(&t, "api", "health");
    t.open_request_tab(col, run);
    t.open_request_tab(col, health);
    assert_eq!(t.slots.len(), 2);
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    assert_eq!(t.current, Some(SidebarRef::Request { col, req: run }));
    assert_eq!(t.slots.len(), 2, "no third tab");
    assert_eq!(body_json(&t)["providername"], "getMarketMovers");

    // None anywhere: the error, no Valkey read, nothing created.
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_collection(&*kv, "api", &[("health", "{{BASE}}/health")]);
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg());
    listed(&mut t);
    m.clear_calls();
    keys(&mut t, "jj\n");
    drain(&mut t);
    assert_eq!(status(&t), no_target("getMarketMovers"));
    assert!(m.calls().is_empty(), "no read for a request it can't fill");
    assert!(t.current.is_none());
    assert_eq!(counts(&t), vec![("api".to_string(), 1)]);
    assert!(t.providers_col().is_none(), "no collection created");
}

/// Plan test 3: `s` saves the entry, `Enter` then fills from it with no
/// Valkey read; `d` + `y` removes it, `d` + any other key keeps it.
#[test]
fn s_saves_the_entry_enter_fills_from_it_and_d_deletes_it() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg());
    listed(&mut t);
    let at = row(&t, "getMarketMovers");
    t.providers.cursor = Some(at);
    keys(&mut t, "\n");
    drain(&mut t);
    // Filled in by hand, with a header of its own.
    let mine = r#"{"input": {"symbols": "AAPL"}, "providername": "getMarketMovers"}"#;
    t.body = mine.into();
    t.headers.push(KvPair {
        key: "security_context".into(),
        value: "{\"user\":\"me\"}".into(),
        enabled: true,
        secret: false,
    });
    keys(&mut t, "s");
    assert_eq!(
        status(&t),
        format!(
            "provider getMarketMovers: entry saved ({} bytes)",
            mine.len()
        )
    );
    let row_bytes = kv
        .get(TREE_PROVIDERS, b"getMarketMovers")
        .unwrap()
        .expect("the entry row");
    let e: ProviderEntry = serde_json::from_slice(&row_bytes).unwrap();
    assert_eq!(
        (e.v, e.name.as_str(), e.body.as_str(), e.header.as_deref()),
        (1, "getMarketMovers", mine, Some("{\"user\":\"me\"}"))
    );
    assert!(e.saved_at > 0);
    let sc = screen(&mut t, 120, 30);
    assert!(
        row_of(&sc, "getMarketMovers").contains("getMarketMovers  saved"),
        "{sc}"
    );
    // Another provider (no entry: its schema) fills the request.
    t.providers.cursor = Some(row(&t, "AddressValidation"));
    keys(&mut t, "\n");
    drain(&mut t);
    assert_eq!(body_json(&t)["providername"], "AddressValidation");

    // Enter on the saved one: the entry, no Valkey read, its header back.
    m.clear_calls();
    t.providers.cursor = Some(at);
    keys(&mut t, "\n");
    drain(&mut t);
    assert!(m.calls().is_empty(), "{:?}", m.calls());
    assert_eq!(t.body, mine);
    assert_eq!(
        status(&t),
        "provider getMarketMovers: body from the saved entry"
    );
    let own: Vec<_> = t
        .headers
        .iter()
        .filter(|h| h.key == "security_context")
        .map(|h| h.value.as_str())
        .collect();
    assert_eq!(own, vec!["{\"user\":\"me\"}"]);
    // A new tab of the same store sees the entry.
    let other = tab(&rt, kv.clone(), None, cfg());
    assert!(other.providers.entries.contains_key("getMarketMovers"));

    // `d` + Esc (or any other key) keeps it; `d` + `y` deletes it.
    for cancel in ["\x1b", "x", "n"] {
        keys(&mut t, "d");
        assert!(matches!(t.prompt, Some(crate::Prompt::ProviderDelete(_))));
        assert!(screen(&mut t, 160, 30).contains("delete  provider entry getMarketMovers"));
        keys(&mut t, cancel);
        assert!(t.prompt.is_none());
        assert!(
            kv.get(TREE_PROVIDERS, b"getMarketMovers")
                .unwrap()
                .is_some()
        );
    }
    keys(&mut t, "dy");
    assert!(
        kv.get(TREE_PROVIDERS, b"getMarketMovers")
            .unwrap()
            .is_none()
    );
    assert_eq!(status(&t), "provider getMarketMovers: entry deleted");
    let sc = screen(&mut t, 120, 30);
    assert!(
        !row_of(&sc, "getMarketMovers").contains("getMarketMovers  saved"),
        "{sc}"
    );
    // `d` without an entry says so.
    keys(&mut t, "d");
    assert!(t.prompt.is_none());
    assert_eq!(status(&t), "provider getMarketMovers: no saved entry");
    // `s` with no runprovider request anywhere says so too.
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(&rt, kv.clone(), Some(mock()), cfg());
    listed(&mut t);
    keys(&mut t, "js");
    assert_eq!(status(&t), no_target("AddressValidation"));
    assert!(load_entries(&*kv).is_empty());
}

/// Plan test 4: the `/` filter.
#[test]
fn slash_filters_the_provider_rows() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv, Some(m.clone()), cfg());
    listed(&mut t);
    keys(&mut t, "j/");
    assert!(t.captures_input(), "the filter owns the keys");
    assert_eq!(t.help_here().title, "Here: providers filter");
    // Typing narrows, any case: `VA` = AddressValidation, RepAvailability.
    keys(&mut t, "VA");
    assert_eq!(t.providers.shown.len(), 2);
    let sc = screen(&mut t, 120, 30);
    assert!(sc.contains("- providers  (2 of 3)  /VA"), "{sc}");
    assert!(!sc.contains("getMarketMovers"), "{sc}");
    // `q`, digits, `j` are text while typing.
    keys(&mut t, "q\x08");
    assert_eq!(t.providers.query.as_deref(), Some("VA"));
    // Enter keeps it; `j` / `k` move over the shown rows only.
    keys(&mut t, "\n");
    assert!(!t.captures_input());
    assert_eq!(t.providers.filter, "VA");
    keys(&mut t, "gj");
    assert_eq!(t.providers.cursor, Some(1));
    keys(&mut t, "j");
    assert_eq!(t.providers.cursor, Some(2));
    assert_eq!(t.providers.shown_name(1), Some("RepAvailability"));
    keys(&mut t, "k");
    assert_eq!(t.providers.shown_name(0), Some("AddressValidation"));
    // `r` keeps the filter.
    keys(&mut t, "r");
    drain(&mut t);
    assert_eq!(
        (t.providers.filter.as_str(), t.providers.shown.len()),
        ("VA", 2)
    );
    let sc = screen(&mut t, 120, 30);
    assert!(sc.contains("- providers  (2 of 3)  /VA"), "{sc}");
    // Enter on a shown row fills that provider.
    keys(&mut t, "\n");
    drain(&mut t);
    assert_eq!(body_json(&t)["providername"], "AddressValidation");
    // `/` again starts from the kept filter; Esc clears it.
    keys(&mut t, "/x");
    assert_eq!(t.providers.shown.len(), 0);
    assert!(screen(&mut t, 120, 30).contains("- providers  (0 of 3)  /VAx"));
    keys(&mut t, "\x1b");
    assert!(t.providers.query.is_none() && t.providers.filter.is_empty());
    assert_eq!(t.providers.shown.len(), 3);
    assert!(screen(&mut t, 120, 30).contains("- providers  (3)"));
    // Esc on the block clears a kept filter (the block keeps the cursor).
    keys(&mut t, "G/rep\n");
    assert_eq!(t.providers.shown.len(), 1);
    assert_eq!(t.providers.cursor, Some(1), "clamped to a shown row");
    keys(&mut t, "\x1b");
    assert!(t.providers.filter.is_empty());
    assert_eq!(t.providers.shown.len(), 3);
}

#[test]
fn m_lists_once_with_entry_marks_and_r_lists_again() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let e = ProviderEntry {
        v: 1,
        name: "AddressValidation".into(),
        body: "{\"input\": {\"address\": \"x\"}}".into(),
        header: None,
        saved_at: 1,
    };
    kv.put(
        TREE_PROVIDERS,
        b"AddressValidation",
        &serde_json::to_vec(&e).unwrap(),
    )
    .unwrap();
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg());
    listed(&mut t);
    assert!(t.providers.on);
    assert_eq!(m.calls(), vec![format!("SCAN dev-cache {PREFIX}*")]);
    assert_eq!(
        t.providers.names,
        vec!["AddressValidation", "getMarketMovers", "RepAvailability"]
    );
    assert_eq!(status(&t), format!("providers: 3 under {PREFIX}"));
    let sc = screen(&mut t, 120, 30);
    assert!(
        row_of(&sc, "providers  (3)").contains("- providers"),
        "{sc}"
    );
    assert!(
        row_of(&sc, "AddressValidation").contains("AddressValidation  saved"),
        "{sc}"
    );
    assert!(
        !row_of(&sc, "getMarketMovers").contains("getMarketMovers  saved"),
        "{sc}"
    );
    // The tree's own rows are still below.
    assert!(
        sc.contains("+ api  (2)") || sc.contains("- api  (2)"),
        "{sc}"
    );

    // An entry written by another session shows after `r`.
    let e2 = ProviderEntry {
        name: "RepAvailability".into(),
        ..e.clone()
    };
    kv.put(
        TREE_PROVIDERS,
        b"RepAvailability",
        &serde_json::to_vec(&e2).unwrap(),
    )
    .unwrap();
    m.clear_calls();
    keys(&mut t, "r");
    drain(&mut t);
    assert_eq!(m.calls(), vec![format!("SCAN dev-cache {PREFIX}*")]);
    assert!(screen(&mut t, 120, 30).contains("RepAvailability  saved"));
    // An old row with defaults only loads.
    kv.put(TREE_PROVIDERS, b"Old", br#"{"body": "{}"}"#)
        .unwrap();
    let all = load_entries(&*kv);
    assert_eq!((all["Old"].v, all["Old"].header.as_deref()), (1, None));

    // Off collapses; `j` past the block goes back to the tree.
    keys(&mut t, "gm");
    assert!(!t.providers.on);
    let sc = screen(&mut t, 120, 30);
    assert!(
        !sc.contains("getMarketMovers") && sc.contains("+ providers"),
        "{sc}"
    );
    keys(&mut t, "j");
    assert_eq!((t.providers.cursor, t.sidebar_cursor), (None, 0));
}

#[test]
fn a_missing_schema_gives_an_empty_input_and_errors_are_one_line() {
    let rt = rt();
    let m = Arc::new(MockValkeyReader::new());
    m.set_string(&format!("{PREFIX}Bare"), "x");
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv, Some(m.clone()), cfg());
    listed(&mut t);
    keys(&mut t, "j\n");
    drain(&mut t);
    assert_eq!(
        status(&t),
        format!("provider Bare: no schema under {PREFIX}Bare - empty input")
    );
    assert_eq!(body_json(&t)["input"], serde_json::json!({}));

    m.fail_with(Some("valkey dev-cache: connection refused"));
    keys(&mut t, "r");
    drain(&mut t);
    assert_eq!(
        status(&t),
        "providers: valkey dev-cache: connection refused"
    );
}

/// Plan test 5 through the tab: a JSON Schema `schema` field gives a
/// sample; a plain sample still blanks.
#[test]
fn a_json_schema_field_gives_a_sample_in_the_request() {
    let rt = rt();
    let m = mock();
    m.set_string(
        &format!("{PREFIX}Quote:schema"),
        r##"{"$schema": "http://json-schema.org/draft-07/schema#", "type": "object", "properties": {"symbol": {"type": "string"}, "depth": {"type": "integer", "default": 5}, "venue": {"$ref": "#/definitions/Venue"}}, "definitions": {"Venue": {"enum": ["NYSE", "NASDAQ"]}}}"##,
    );
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv, Some(m), cfg());
    listed(&mut t);
    t.providers.cursor = Some(row(&t, "Quote"));
    keys(&mut t, "\n");
    drain(&mut t);
    assert_eq!(
        body_json(&t),
        serde_json::json!({"input": {"symbol": "", "depth": 5, "venue": "NYSE"}, "providername": "Quote"})
    );
    assert!(t.body.find("symbol").unwrap() < t.body.find("depth").unwrap());
    assert_eq!(
        status(&t),
        "provider Quote: body from the schema (3 fields; s saves it as the entry)"
    );
    t.providers.cursor = Some(row(&t, "getMarketMovers"));
    keys(&mut t, "\n");
    drain(&mut t);
    let v = body_json(&t);
    assert!(
        v["input"].as_object().unwrap().values().all(|s| s == ""),
        "{v}"
    );
}

#[test]
fn the_config_keeps_the_shared_variable_and_a_request_header_wins() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv.clone(), Some(m), cfg());
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    let (col, req) = find(&t, "api", "run");
    let mut r = t.collections[col].requests[req].clone();
    let sent = |t: &HttpTab, r: &crate::SavedRequest| {
        let job = t.job_for(Some(col), r);
        let h: Vec<_> = job
            .state
            .headers
            .iter()
            .filter(|h| h.key.eq_ignore_ascii_case("security_context"))
            .map(|h| crate::apply_vars(&h.value, &job.env_vars))
            .collect();
        h
    };
    assert_eq!(sent(&t, &r), vec!["{\"user\":\"ctx-1\"}"]);

    // A config change reaches the collection's copy (and the store).
    let long = format!("{{\"user\":\"{}\"}}", "x".repeat(200_000));
    t.config_changed(&config_with(ProvidersConfig {
        security_context: long.clone(),
        ..cfg()
    }));
    assert_eq!(sent(&t, &r), vec![long.clone()]);
    let stored = crate::load_collections(&*kv);
    let c = stored.iter().find(|c| c.name == "api").unwrap();
    assert!(
        c.vars
            .iter()
            .any(|v| v.key == "security_context" && v.value == long)
    );

    // The request's own header wins over the collection's.
    r.headers.push(KvPair {
        key: "security_context".into(),
        value: "{\"user\":\"override\"}".into(),
        enabled: true,
        secret: false,
    });
    assert_eq!(sent(&t, &r), vec!["{\"user\":\"override\"}"]);
}

/// `kludge http run api` runs the collection like any; the shared
/// variable comes from the config when the collection's copy is empty.
#[test]
fn the_headless_runner_sends_the_shared_header() {
    let rt = net_rt();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let base = serve(move |req, stream| {
        s2.lock().unwrap().push(req.clone());
        crate::test_support::respond(stream, 200, "application/json", "{}");
    });
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    kludge_storage::EnvStore::new(kv.clone())
        .seed_defaults()
        .unwrap();
    let url = format!("{base}/runprovider");
    put_collection(&*kv, "api", &[("run", url.as_str())]);
    let empty = ProvidersConfig {
        security_context: String::new(),
        ..cfg()
    };
    let mut t = tab(&rt, kv.clone(), Some(mock()), empty);
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    // The owner saves the filled request himself.
    t.save_current();
    drop(t);

    let opts = crate::HeadlessRun {
        target: "api".into(),
        iterations: 1,
        cwd: std::env::temp_dir(),
        providers: Some(cfg()),
        ..crate::HeadlessRun::default()
    };
    let out = crate::run_headless(kv, rt.handle().clone(), &opts).unwrap();
    assert_eq!(out.tally(), (1, 0), "{}", out.text());
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/runprovider");
    assert_eq!(
        seen[0].header("security_context"),
        Some("{\"user\":\"ctx-1\"}")
    );
    assert!(
        seen[0]
            .body
            .contains("\"providername\": \"getMarketMovers\""),
        "{}",
        seen[0].body
    );
}

#[test]
fn the_here_table_and_help_name_the_keys_and_the_override() {
    let rt = rt();
    let mut t = tab(&rt, Arc::new(MemKv::default()), Some(mock()), cfg());
    up_to_providers(&mut t);
    let here = t.help_here();
    assert_eq!(here.title, "Here: providers");
    assert!(here.bindings.iter().any(|(k, d)| *k == "s"
        && d.contains("its own security_context header")
        && d.contains("security_context comes from [http.providers]")));
    for k in ["s", "d", "/"] {
        assert!(here.bindings.iter().any(|(key, _)| *key == k), "{k}");
    }
    let help = t
        .help_sections()
        .into_iter()
        .find(|s| s.title == "HTTP - providers")
        .expect("the help section");
    for k in ["s", "d", "/"] {
        assert!(help.bindings.iter().any(|(key, _)| *key == k), "{k}");
    }
}

/// A 200 KB security context on the collection: the collection vars grid
/// (cursor on the collection row) and the request's Headers sub-tab draw
/// it cut, never whole; no status line names it.
#[test]
fn a_long_context_is_never_drawn_whole() {
    let rt = rt();
    let long = format!("{{\"user\":\"{}END\"}}", "x".repeat(200_000));
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let p = ProvidersConfig {
        security_context: long,
        ..cfg()
    };
    let mut t = tab(&rt, kv, Some(mock()), p);
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    for sc in [screen(&mut t, 200, 50), {
        keys(&mut t, "gg");
        t.providers.cursor = None;
        t.sidebar_cursor = 0;
        screen(&mut t, 200, 50)
    }] {
        assert!(!sc.contains("END"), "{sc}");
    }
    assert!(!status(&t).contains("xxxx"));
}

/// Probe: a render and a poll of the tab with a 200 KB security context
/// on the runprovider request's collection, the request filled.
/// `cargo test --release -p kludge-tab-http probe_long_context -- --ignored --nocapture`
#[test]
#[ignore]
fn probe_long_context_render_and_poll() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let p = ProvidersConfig {
        security_context: format!("{{\"user\":\"{}\"}}", "x".repeat(200_000)),
        ..cfg()
    };
    let mut t = tab(&rt, kv, Some(mock()), p);
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    let (mut render, mut poll) = (Vec::new(), Vec::new());
    for _ in 0..50 {
        let t0 = std::time::Instant::now();
        term.draw(|f| t.render(f, f.area())).unwrap();
        render.push(t0.elapsed());
        let t1 = std::time::Instant::now();
        t.poll();
        poll.push(t1.elapsed());
    }
    render.sort();
    poll.sort();
    println!(
        "200 KB context: render median {:?} max {:?}, poll median {:?} max {:?}",
        render[25], render[49], poll[25], poll[49]
    );
}

#[test]
fn only_valkey_and_prefix_are_required() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let p = ProvidersConfig {
        valkey: "dev-cache".into(),
        ..ProvidersConfig::default()
    };
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), p);
    let sc = screen(&mut t, 260, 30);
    assert!(
        sc.contains("+ providers  (set [http.providers] prefix)"),
        "{sc}"
    );
    let mut t = tab(&rt, kv, Some(m.clone()), cfg());
    let sc = screen(&mut t, 260, 30);
    assert!(!sc.contains("(set [http.providers]"), "{sc}");
    listed(&mut t);
    assert!(t.providers.on);
    assert_eq!(m.calls(), vec![format!("SCAN dev-cache {PREFIX}*")]);
}

/// 8.4: `store_provider_entry` (`kludge http providers save`) writes the
/// row `s` writes - the body as given, `{{KEY}}` kept, no header for a new
/// entry -, a replace keeps the old entry's header and says so, and an
/// open tab shows `saved` on its next poll, no `r`.
#[test]
fn a_stored_entry_keeps_the_header_and_an_open_tab_marks_it_on_poll() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_api(&*kv);
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg());
    listed(&mut t);
    let sc = screen(&mut t, 120, 30);
    assert!(
        !row_of(&sc, "getMarketMovers").contains("getMarketMovers  saved"),
        "{sc}"
    );
    let body = r#"{"input": {"token": "{{API_TOKEN}}"}}"#;
    let done = store_provider_entry(&*kv, "getMarketMovers", body).unwrap();
    assert_eq!(
        done,
        ProviderSaved {
            name: "getMarketMovers".into(),
            replaced: false,
            bytes: body.len(),
        }
    );
    let read = |kv: &dyn KvStore| -> ProviderEntry {
        serde_json::from_slice(&kv.get(TREE_PROVIDERS, b"getMarketMovers").unwrap().unwrap())
            .unwrap()
    };
    let e = read(&*kv);
    assert_eq!(
        (e.v, e.name.as_str(), e.body.as_str(), e.header.as_deref()),
        (1, "getMarketMovers", body, None)
    );
    assert!(e.saved_at > 0);
    assert!(t.poll_providers(), "the poll re-reads and asks for a draw");
    let sc = screen(&mut t, 120, 30);
    assert!(
        row_of(&sc, "getMarketMovers").contains("getMarketMovers  saved"),
        "{sc}"
    );
    // No "nothing new" check: the generation is one counter per process,
    // and a parallel test's save bumps it (the CLAUDE.md rule).

    // A replace keeps the header the entry had.
    let mut with_header = read(&*kv);
    with_header.header = Some("{\"user\":\"me\"}".into());
    kv.put(
        TREE_PROVIDERS,
        b"getMarketMovers",
        &serde_json::to_vec(&with_header).unwrap(),
    )
    .unwrap();
    let done = store_provider_entry(&*kv, "getMarketMovers", "{}").unwrap();
    assert!(done.replaced);
    assert_eq!(done.bytes, 2);
    let e = read(&*kv);
    assert_eq!(
        (e.body.as_str(), e.header.as_deref()),
        ("{}", Some("{\"user\":\"me\"}"))
    );
}

/// The block's head row on screen (260 wide: the sidebar holds a long
/// note whole).
fn head_of(t: &mut HttpTab) -> String {
    let sc = screen(t, 260, 30);
    row_of(&sc, " providers").to_string()
}

/// 8.14: every state of the block, drawn as the Flows block is: off
/// `+ providers`, listing, listed `- providers  (3)` with `saved` beside
/// a provider with an entry, filtered `(2 of 3)  /q`, empty, a failed
/// listing, unconfigured - and the key behaviour unchanged (`m` toggles
/// on the head).
#[test]
fn every_state_draws_like_the_flows_block() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let m = mock();
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg());
    // Off: the folded head alone.
    let head = head_of(&mut t);
    assert!(
        head.contains("+ providers ") && !head.contains("("),
        "{head}"
    );
    // Listing (the reply not merged yet).
    up_to_providers(&mut t);
    keys(&mut t, "m");
    assert!(head_of(&mut t).contains("- providers  listing..."));
    drain(&mut t);
    // Listed: the count; `saved` only beside an entry.
    assert!(head_of(&mut t).contains("- providers  (3)"));
    store_provider_entry(&*kv, "RepAvailability", "{}").unwrap();
    t.poll_providers();
    let sc = screen(&mut t, 260, 30);
    assert!(
        row_of(&sc, "RepAvailability").contains("  RepAvailability  saved"),
        "{sc}"
    );
    assert!(
        row_of(&sc, "AddressValidation").contains("  AddressValidation "),
        "{sc}"
    );
    assert!(
        !row_of(&sc, "AddressValidation").contains("AddressValidation  saved"),
        "{sc}"
    );
    assert!(
        !sc.contains("[x]") && !sc.contains("[ ]"),
        "no checkbox left: {sc}"
    );
    // Filtered: typed, then kept.
    keys(&mut t, "/va");
    assert!(head_of(&mut t).contains("- providers  (2 of 3)  /va"));
    keys(&mut t, "\n");
    assert!(head_of(&mut t).contains("- providers  (2 of 3)  /va"));
    keys(&mut t, "\x1b");
    assert!(head_of(&mut t).contains("- providers  (3)"));
    // `m` on the head folds it again.
    keys(&mut t, "gm");
    assert!(!t.providers.on);
    assert!(!head_of(&mut t).contains("(3)"));

    // Empty: nothing under the prefix.
    let empty = Arc::new(MockValkeyReader::new());
    let mut t = tab(&rt, kv.clone(), Some(empty), cfg());
    up_to_providers(&mut t);
    keys(&mut t, "m");
    drain(&mut t);
    let head = head_of(&mut t);
    assert!(
        head.contains(&format!("- providers  (none under {PREFIX})")),
        "{head}"
    );

    // A failed listing: the status line says why, the head says so.
    let failing = mock();
    failing.fail_with(Some("connection refused"));
    let mut t = tab(&rt, kv.clone(), Some(failing.clone()), cfg());
    up_to_providers(&mut t);
    keys(&mut t, "m");
    drain(&mut t);
    assert!(status(&t).contains("connection refused"), "{}", status(&t));
    let head = head_of(&mut t);
    assert!(
        head.contains("- providers  (the listing failed: r lists again)"),
        "{head}"
    );
    failing.fail_with(None);
    keys(&mut t, "r");
    drain(&mut t);
    assert!(head_of(&mut t).contains("- providers  (3)"));

    // Unconfigured: folded, the reason beside it.
    let mut t = tab(&rt, kv, Some(m), ProvidersConfig::default());
    let head = head_of(&mut t);
    assert!(
        head.contains("+ providers  (set [http.providers] valkey, prefix)"),
        "{head}"
    );
}
