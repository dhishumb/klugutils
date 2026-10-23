//! Tests for the providers checkbox (`providers.rs`), over the in-memory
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

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn cfg(url: &str) -> ProvidersConfig {
    ProvidersConfig {
        url: url.into(),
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

/// The cursor on the providers row, the list on.
fn listed(t: &mut HttpTab) {
    press(t, KeyCode::Char('k'));
    assert_eq!(t.providers.cursor, Some(0));
    keys(t, "m");
    drain(t);
}

fn row_of<'a>(sc: &'a str, needle: &str) -> &'a str {
    sc.lines().find(|l| l.contains(needle)).unwrap_or("")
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
fn blanking_keeps_keys_order_and_non_strings() {
    let (b, n) = blank_strings(
        r#"{"b": "x", "a": {"k\"q": "v", "n": 1, "t": true, "z": null, "l": ["s", 2]}}"#,
    );
    assert_eq!(
        b,
        r#"{"b": "", "a": {"k\"q": "", "n": 1, "t": true, "z": null, "l": ["", 2]}}"#
    );
    assert_eq!(n, 3);

    let (body, sample, n, json) = body_from_schema("getMarketMovers", Some(MOVERS));
    assert!(json);
    assert_eq!(n, 7, "seven string fields");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["providername"], "getMarketMovers");
    let input = v["input"].as_object().unwrap();
    assert_eq!(input.len(), 7);
    assert!(input.values().all(|s| s == ""), "{body}");
    // The sample's order survives (no re-sorting).
    let at = |k: &str| body.find(k).unwrap();
    assert!(at("symbols") < at("quotedisplay") && at("quotedisplay") < at("international"));
    assert!(
        sample.contains("\"equityTrade\""),
        "the sample keeps its values"
    );

    // No `input` object: the whole object is the sample.
    let (body, _, n, _) = body_from_schema("R", Some(r#"{"a": "x", "limit": 5}"#));
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (v["input"]["a"].as_str(), v["input"]["limit"].as_i64(), n),
        (Some(""), Some(5), 1)
    );
    // Not JSON: the raw text.
    let (body, _, _, json) = body_from_schema("R", Some("not json {"));
    assert_eq!((body.as_str(), json), ("not json {", false));
    // No schema: an empty input.
    let (body, _, n, _) = body_from_schema("R", None);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!((v["input"].as_object().unwrap().len(), n), (0, 0));
    assert_eq!(cut("abcdef", 3), "abc...");
    assert_eq!(cut("abc", 3), "abc");
}

#[test]
fn unconfigured_or_without_the_cloud_addon_the_row_is_inert() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), ProvidersConfig::default());
    let sc = screen(&mut t, 260, 30);
    assert!(
        sc.contains("[ ] providers (set [http.providers] valkey, prefix)"),
        "{sc}"
    );
    assert!(!row_of(&sc, "[ ] providers").contains("url"), "{sc}");
    press(&mut t, KeyCode::Char('k'));
    keys(&mut t, "m\n");
    t.poll();
    assert!(!t.providers.on);
    assert!(
        status(&t).contains("set [http.providers]"),
        "{}",
        status(&t)
    );
    assert!(m.calls().is_empty(), "no Valkey call");

    let p = ProvidersConfig {
        url: "u".into(),
        ..ProvidersConfig::default()
    };
    t.config_changed(&config_with(p));
    assert!(screen(&mut t, 260, 30).contains("(set [http.providers] valkey, prefix)"));

    // The slim build (no Cloud addon): no reader.
    let mut t = tab(&rt, kv, None, cfg("https://x.invalid/runprovider"));
    let sc = screen(&mut t, 260, 30);
    assert!(sc.contains("[ ] providers (needs the Cloud addon)"), "{sc}");
    press(&mut t, KeyCode::Char('k'));
    keys(&mut t, "m");
    assert!(!t.providers.on && status(&t).contains("Cloud addon"));
}

#[test]
fn m_lists_once_with_saved_marks_and_r_lists_again() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    // A saved one already.
    let mut c = crate::Collection {
        name: "providers".into(),
        ..crate::Collection::default()
    };
    c.requests
        .push(crate::import::blank_request("AddressValidation", "POST"));
    crate::import::save_row(&*kv, &c).unwrap();
    let mut t = tab(
        &rt,
        kv,
        Some(m.clone()),
        cfg("https://x.invalid/runprovider"),
    );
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
        row_of(&sc, "providers  (3)").contains("[x] providers"),
        "{sc}"
    );
    assert!(
        row_of(&sc, "AddressValidation").contains("[x] AddressValidation"),
        "{sc}"
    );
    assert!(
        row_of(&sc, "getMarketMovers").contains("[ ] getMarketMovers"),
        "{sc}"
    );
    // The tree's own rows are still below.
    assert!(
        sc.contains("+ providers  (1)") || sc.contains("- providers  (1)"),
        "{sc}"
    );

    // Enter on a saved one opens it, no Valkey call.
    m.clear_calls();
    keys(&mut t, "j\n");
    drain(&mut t);
    assert!(m.calls().is_empty(), "{:?}", m.calls());
    assert!(matches!(t.current, Some(SidebarRef::Request { .. })));
    assert_eq!(status(&t), "provider AddressValidation: opened");

    // `r` lists again; off collapses, the collection stays.
    keys(&mut t, "r");
    drain(&mut t);
    assert_eq!(m.calls(), vec![format!("SCAN dev-cache {PREFIX}*")]);
    keys(&mut t, "gm");
    assert!(!t.providers.on);
    let sc = screen(&mut t, 120, 30);
    assert!(
        !sc.contains("getMarketMovers") && sc.contains("[ ] providers"),
        "{sc}"
    );
    assert!(t.providers_col().is_some());
    // `j` past the block goes back to the tree.
    keys(&mut t, "j");
    assert_eq!((t.providers.cursor, t.sidebar_cursor), (None, 0));
}

#[test]
fn enter_reads_the_schema_saves_the_blanked_request_and_opens_it() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(
        &rt,
        kv.clone(),
        Some(m.clone()),
        cfg("{{BASE}}/runprovider"),
    );
    listed(&mut t);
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
        "provider getMarketMovers: 7 input field(s) to fill"
    );
    let col = t
        .providers_col()
        .expect("the collection is created on the first save");
    let c = &t.collections[col];
    assert_eq!(c.name, "providers");
    let r = c
        .requests
        .iter()
        .find(|r| r.name == "getMarketMovers")
        .unwrap();
    assert_eq!(
        (r.method.as_str(), r.url.as_str()),
        ("POST", "{{BASE}}/runprovider")
    );
    assert_eq!(r.body_kind, crate::BodyKind::Json);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["providername"], "getMarketMovers");
    assert_eq!(v["input"].as_object().unwrap().len(), 7);
    assert!(v["input"].as_object().unwrap().values().all(|s| s == ""));
    assert!(r.notes.contains("equityTrade"), "the sample in the docs");
    // The shared header and its variable, from the config.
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
    // Opened, and the row is marked saved.
    let req = c
        .requests
        .iter()
        .position(|r| r.name == "getMarketMovers")
        .unwrap();
    assert_eq!(t.current, Some(SidebarRef::Request { col, req }));
    assert_eq!(t.body, r.body.clone());
    assert!(screen(&mut t, 120, 30).contains("[x] getMarketMovers"));
    // Saved to the store: another tab sees it.
    let other = tab(&rt, kv, None, cfg("u"));
    assert!(other.provider_request("getMarketMovers").is_some());

    // AddressValidation: a string key -> TYPE + GET `:schema`.
    m.clear_calls();
    t.providers.cursor = Some(1);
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
    assert_eq!(
        status(&t),
        "provider AddressValidation: 1 input field(s) to fill"
    );

    // RepAvailability: `:schema` missing -> `/schema`.
    m.clear_calls();
    t.providers.cursor = Some(3);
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
    // The context never reaches a status line.
    assert!(!status(&t).contains("ctx-1"));
}

#[test]
fn a_missing_schema_saves_an_empty_input_and_errors_are_one_line() {
    let rt = rt();
    let m = Arc::new(MockValkeyReader::new());
    m.set_string(&format!("{PREFIX}Bare"), "x");
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(&rt, kv, Some(m.clone()), cfg("u"));
    listed(&mut t);
    keys(&mut t, "j\n");
    drain(&mut t);
    assert_eq!(
        status(&t),
        format!("provider Bare: no schema under {PREFIX}Bare - saved with an empty input")
    );
    let (col, req) = t.provider_request("Bare").unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&t.collections[col].requests[req].body).unwrap();
    assert_eq!(v["input"], serde_json::json!({}));

    m.fail_with(Some("valkey dev-cache: connection refused"));
    keys(&mut t, "r");
    drain(&mut t);
    assert_eq!(
        status(&t),
        "providers: valkey dev-cache: connection refused"
    );
}

#[test]
fn the_config_keeps_the_shared_variable_and_a_request_header_wins() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(&rt, kv.clone(), Some(m), cfg("u"));
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    let col = t.providers_col().unwrap();
    let mut r = t.collections[col].requests[0].clone();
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
        ..cfg("u")
    }));
    assert_eq!(sent(&t, &r), vec![long.clone()]);
    let stored = crate::load_collections(&*kv);
    let c = stored.iter().find(|c| c.name == "providers").unwrap();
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

/// `kludge http run providers` runs the collection like any; the shared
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
    let m = mock();
    let url = format!("{base}/runprovider");
    let empty = ProvidersConfig {
        security_context: String::new(),
        ..cfg(&url)
    };
    let mut t = tab(&rt, kv.clone(), Some(m), empty);
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    assert!(t.provider_request("getMarketMovers").is_some());
    drop(t);

    let opts = crate::HeadlessRun {
        target: "providers".into(),
        iterations: 1,
        cwd: std::env::temp_dir(),
        providers: Some(cfg(&url)),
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
fn the_here_table_and_help_name_the_override() {
    let rt = rt();
    let mut t = tab(&rt, Arc::new(MemKv::default()), Some(mock()), cfg("u"));
    press(&mut t, KeyCode::Char('k'));
    let here = t.help_here();
    assert_eq!(here.title, "Here: providers");
    assert!(here.bindings.iter().any(|(_, d)| d.contains(
        "security_context comes from [http.providers] security_context; to override for one request, set the header on the request"
    )));
    assert!(
        t.help_sections()
            .iter()
            .any(|s| s.title == "HTTP - providers")
    );
}

/// A 200 KB security context on the collection: the collection vars grid
/// (cursor on the collection row) and the request's Headers sub-tab draw
/// it cut, never whole; no status line names it.
#[test]
fn a_long_context_is_never_drawn_whole() {
    let rt = rt();
    let long = format!("{{\"user\":\"{}END\"}}", "x".repeat(200_000));
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let p = ProvidersConfig {
        security_context: long,
        ..cfg("u")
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
/// on the providers collection and a provider request open.
/// `cargo test --release -p kludge-tab-http probe_long_context -- --ignored --nocapture`
#[test]
#[ignore]
fn probe_long_context_render_and_poll() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let p = ProvidersConfig {
        security_context: format!("{{\"user\":\"{}\"}}", "x".repeat(200_000)),
        ..cfg("u")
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

fn coll(reqs: &[(&str, &str)]) -> crate::Collection {
    let mut c = crate::Collection::default();
    for (n, u) in reqs {
        let mut r = crate::import::blank_request(n, "GET");
        r.url = (*u).into();
        c.requests.push(r);
    }
    c
}

#[test]
fn template_url_picks_the_runprovider_request() {
    // The URL's last segment wins over an earlier request.
    let c = coll(&[
        ("health", "https://x/health"),
        ("run", "https://x/api/runprovider"),
    ]);
    assert_eq!(
        template_url(&c).as_deref(),
        Some("https://x/api/runprovider")
    );
    // Any case, a trailing `/`, a query, a `{{VAR}}` base.
    for u in ["https://x/API/RunProvider/", "{{BASE}}/runprovider?debug=1"] {
        let c = coll(&[("health", "https://x/health"), ("run", u)]);
        assert_eq!(template_url(&c).as_deref(), Some(u));
    }
    // No URL ends in runprovider: a request named like it.
    let c = coll(&[
        ("health", "https://x/health"),
        ("RunProvider", "https://x/gw/exec"),
    ]);
    assert_eq!(template_url(&c).as_deref(), Some("https://x/gw/exec"));
    // Neither: the first request.
    let c = coll(&[("a", "https://x/a"), ("b", "https://x/b")]);
    assert_eq!(template_url(&c).as_deref(), Some("https://x/a"));
    // A segment that only contains the word is not it.
    let c = coll(&[("a", "https://x/a"), ("b", "https://x/runproviders")]);
    assert_eq!(template_url(&c).as_deref(), Some("https://x/a"));
    // Empty, or only blank URLs: none.
    assert_eq!(template_url(&crate::Collection::default()), None);
    assert_eq!(template_url(&coll(&[("runprovider", "  ")])), None);
}

#[test]
fn an_empty_url_takes_the_collections_runprovider_request() {
    let rt = rt();
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_collection(
        &*kv,
        "providers",
        &[
            ("health", "https://gw/health"),
            ("runprovider", "https://gw/runprovider"),
        ],
    );
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg(""));
    listed(&mut t);
    assert!(t.providers.on, "url empty is configured");
    keys(&mut t, "jj\n");
    drain(&mut t);
    assert_eq!(
        status(&t),
        "provider getMarketMovers: 7 input field(s) to fill"
    );
    let (col, req) = t.provider_request("getMarketMovers").unwrap();
    let r = &t.collections[col].requests[req];
    assert_eq!(
        (r.method.as_str(), r.url.as_str()),
        ("POST", "https://gw/runprovider")
    );
    assert_eq!(r.body_kind, crate::BodyKind::Json);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["providername"], "getMarketMovers");
    assert_eq!(v["input"].as_object().unwrap().len(), 7);
    // The collection's / a folder's auth applies to it.
    assert_eq!(r.auth.kind, crate::AuthKind::Inherit);
    assert!(screen(&mut t, 120, 30).contains("[x] getMarketMovers"));
    // In the store, beside the template.
    let stored = crate::load_collections(&*kv);
    let c = stored.iter().find(|c| c.name == "providers").unwrap();
    assert_eq!(c.requests.len(), 3);
}

#[test]
fn an_empty_url_and_no_template_saves_nothing() {
    let rt = rt();
    let want = "provider getMarketMovers: no URL - set [http.providers] url, or put the runprovider request in the providers collection first";
    // No collection at all.
    let m = mock();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab(&rt, kv.clone(), Some(m.clone()), cfg(""));
    listed(&mut t);
    m.clear_calls();
    keys(&mut t, "jj\n");
    drain(&mut t);
    assert_eq!(status(&t), want);
    assert!(m.calls().is_empty(), "no read for a request it can't save");
    assert!(t.providers_col().is_none(), "no collection created");
    assert!(crate::load_collections(&*kv).is_empty());
    let sc = screen(&mut t, 120, 30);
    assert!(
        row_of(&sc, "getMarketMovers").contains("[ ] getMarketMovers"),
        "{sc}"
    );
    // The save path refuses too (the schema read already done).
    t.save_provider("getMarketMovers", Some(MOVERS));
    assert_eq!(status(&t), want);
    assert!(t.providers_col().is_none());
    assert!(crate::load_collections(&*kv).is_empty());

    // An empty providers collection: the same, nothing added to it.
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_collection(&*kv, "providers", &[]);
    let mut t = tab(&rt, kv.clone(), Some(mock()), cfg(""));
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    assert_eq!(status(&t), want);
    t.save_provider("getMarketMovers", Some(MOVERS));
    assert_eq!(status(&t), want);
    assert!(t.provider_request("getMarketMovers").is_none());
    let stored = crate::load_collections(&*kv);
    let c = stored.iter().find(|c| c.name == "providers").unwrap();
    assert!(c.requests.is_empty());
    let sc = screen(&mut t, 120, 30);
    assert!(
        row_of(&sc, "getMarketMovers").contains("[ ] getMarketMovers"),
        "{sc}"
    );
}

#[test]
fn a_configured_url_wins_over_the_template() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    put_collection(
        &*kv,
        "providers",
        &[("runprovider", "https://gw/runprovider")],
    );
    let mut t = tab(&rt, kv, Some(mock()), cfg("{{BASE}}/runprovider"));
    listed(&mut t);
    keys(&mut t, "jj\n");
    drain(&mut t);
    let (col, req) = t.provider_request("getMarketMovers").unwrap();
    assert_eq!(t.collections[col].requests[req].url, "{{BASE}}/runprovider");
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
        sc.contains("[ ] providers (set [http.providers] prefix)"),
        "{sc}"
    );
    // url alone empty: configured, the row toggles.
    let mut t = tab(&rt, kv, Some(m.clone()), cfg(""));
    let sc = screen(&mut t, 260, 30);
    assert!(!sc.contains("(set [http.providers]"), "{sc}");
    listed(&mut t);
    assert!(t.providers.on);
    assert_eq!(m.calls(), vec![format!("SCAN dev-cache {PREFIX}*")]);
}
