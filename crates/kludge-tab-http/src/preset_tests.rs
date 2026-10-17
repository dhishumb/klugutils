//! Token presets in the tab (plan `docs/plans/port-oauth-presets.md`,
//! tests 2 and 3): the Auth row, the Headers virtual row, a send through a
//! fake token endpoint + fake API, the cache, `o`, the secrecy of the
//! token, and the Bruno round trip.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kludge_oauth::PresetConfig;
use kludge_storage::{EnvStore, EnvVar, KvStore, Section};
use kludge_tab_api::Tab;

use crate::oauth::{cached_token, store_token};
use crossterm::event::KeyCode;

use crate::test_support::{
    MemKv, keys, net_rt, press, respond, screen, serve, settle, tab_with_requests,
};
use crate::{AuthKind, HttpTab, Pane, REQUEST_TABS, ResponseState, now_secs};

/// A tab over a fresh store whose `dev` profile's `http` part holds
/// `vars`, with request `r1` open.
fn preset_tab(rt: &tokio::runtime::Runtime, vars: &[(&str, &str)]) -> (HttpTab, Arc<dyn KvStore>) {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let store = EnvStore::new(kv.clone());
    store.seed_defaults().unwrap();
    let mut dev = store.load("dev").unwrap().unwrap();
    for (k, v) in vars {
        dev.set(Section::Http, k, v);
    }
    store.save(&dev).unwrap();
    let mut t = tab_with_requests(rt, kv.clone(), 1);
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    t.open_request_tab(0, 0);
    (t, kv)
}

/// Set `key` in the session's loaded active profile (what a profile
/// save + reload would leave there).
fn set_var(t: &mut HttpTab, key: &str, value: &str) {
    let i = t.active_env.expect("an active profile");
    let http = &mut t.envs[i].http;
    match http.iter_mut().find(|v| v.key == key) {
        Some(v) => v.value = value.into(),
        None => http.push(EnvVar {
            key: key.into(),
            value: value.into(),
            secret: false,
        }),
    }
}

fn sub_tab(t: &mut HttpTab, name: &str) {
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == name).unwrap();
}

fn status(t: &HttpTab) -> String {
    t.status
        .as_ref()
        .map(|(s, _)| s.clone())
        .unwrap_or_default()
}

const JWT_OK: &[(&str, &str)] = &[
    ("JWT_OAUTH_HOST", "auth.example.test"),
    ("JWT_OAUTH_CLIENT_ID", "client-1"),
    ("JWT_OAUTH_CLIENT_SECRET", "cs-hidden-1"),
];

/// The screen row holding `needle`, and the one under it.
fn row_and_next(sc: &str, needle: &str) -> (String, String) {
    let lines: Vec<&str> = sc.lines().collect();
    let i = lines
        .iter()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no {needle}: {sc}"));
    (
        lines[i].trim_end_matches([' ', '\u{2502}']).to_string(),
        lines.get(i + 1).copied().unwrap_or("").to_string(),
    )
}

/// The Auth tab's Preset token row is one line - `off` and every
/// discovered preset, the choice in brackets - with no list under it;
/// `e` / `Enter` / `Right` move on, `Left` back; an unconfigured preset
/// can be chosen and the status line says what it needs.
#[test]
fn the_auth_row_is_one_line_and_cycles_every_discovered_preset() {
    let rt = net_rt();
    let mut vars = JWT_OK.to_vec();
    // PWD is discovered (its URL) but has no client.
    vars.push(("PWD_OAUTH_URL", "https://auth.example.test/t"));
    let (mut t, _) = preset_tab(&rt, &vars);
    sub_tab(&mut t, "Auth");
    t.auth.kind = AuthKind::OAuth2;
    t.auth_cursor = 1;
    let sc = screen(&mut t, 160, 40);
    let (row, next) = row_and_next(&sc, "Preset token");
    assert!(row.ends_with("> Preset token  [off] JWT PWD"), "{row}");
    assert!(
        next.contains("Token URL"),
        "the next screen row is the next field, no sub-list: {next}"
    );
    assert!(!sc.contains("ready"), "{sc}");
    keys(&mut t, " ");
    assert_eq!(t.auth.preset, "", "Space is the leader, not a cycle");
    keys(&mut t, "e");
    assert_eq!(t.auth.preset, "JWT");
    assert!(t.dirty);
    assert!(status(&t).contains("token preset: JWT"), "{}", status(&t));
    let sc = screen(&mut t, 160, 40);
    let (row, _) = row_and_next(&sc, "Preset token");
    assert!(row.ends_with("Preset token  off [JWT] PWD"), "{row}");
    // The unconfigured one is selectable; the status line says why it
    // can't send, the row stays one line.
    keys(&mut t, "\n");
    assert_eq!(t.auth.preset, "PWD");
    assert_eq!(
        status(&t),
        "preset PWD: set PWD_OAUTH_CLIENT_ID in the HTTP profile"
    );
    let sc = screen(&mut t, 160, 40);
    let (row, next) = row_and_next(&sc, "Preset token");
    assert!(row.ends_with("Preset token  off JWT [PWD]"), "{row}");
    assert!(next.contains("Token URL"), "{next}");
    assert!(!sc.contains("cs-hidden"), "{sc}");
    // Wraps to off; Left goes back, Right on.
    press(&mut t, KeyCode::Right);
    assert_eq!(t.auth.preset, "");
    assert_eq!(status(&t), "token preset: off");
    press(&mut t, KeyCode::Left);
    assert_eq!(t.auth.preset, "PWD");
    press(&mut t, KeyCode::Left);
    assert_eq!(t.auth.preset, "JWT");
    assert_eq!(REQUEST_TABS[t.request_tab], "Auth", "the sub-tab stays");
    // Off the row, Left / Right still step the sub-tab.
    t.auth_cursor = 0;
    press(&mut t, KeyCode::Right);
    assert_ne!(REQUEST_TABS[t.request_tab], "Auth");
    assert_eq!(t.auth.preset, "JWT");

    // `_OAUTH_NAME` / `_OAUTH_ORDER` set the label and the order.
    set_var(&mut t, "PWD_OAUTH_NAME", "Password");
    set_var(&mut t, "PWD_OAUTH_ORDER", "1");
    sub_tab(&mut t, "Auth");
    t.auth_cursor = 1;
    let sc = screen(&mut t, 160, 40);
    let (row, _) = row_and_next(&sc, "Preset token");
    assert!(row.ends_with("Preset token  off Password [JWT]"), "{row}");
}

/// Nothing discovered: the row says what to add, and cycling says it too.
#[test]
fn the_auth_row_says_how_to_add_a_preset_when_there_is_none() {
    let rt = net_rt();
    let (mut t, _) = preset_tab(&rt, &[]);
    sub_tab(&mut t, "Auth");
    t.auth.kind = AuthKind::OAuth2;
    t.auth_cursor = 1;
    let sc = screen(&mut t, 160, 40);
    let (row, next) = row_and_next(&sc, "Preset token");
    assert!(
        row.ends_with("Preset token  none - add <PREFIX>_OAUTH_CLIENT_ID to the HTTP profile"),
        "{row}"
    );
    assert!(next.contains("Token URL"), "{next}");
    keys(&mut t, "e");
    assert_eq!(t.auth.preset, "");
    assert!(
        status(&t).contains("add <PREFIX>_OAUTH_CLIENT_ID to the HTTP profile"),
        "{}",
        status(&t)
    );
    // A request whose preset the profile doesn't define still shows it
    // (red, chosen) and can be turned off.
    t.auth.preset = "GONE".into();
    let sc = screen(&mut t, 160, 40);
    let (row, _) = row_and_next(&sc, "Preset token");
    assert!(row.ends_with("Preset token  off [Gone]"), "{row}");
    keys(&mut t, "e");
    assert_eq!(t.auth.preset, "");
}

/// Many presets: the row stays one line and scrolls to keep the choice
/// in view.
#[test]
fn the_auth_row_scrolls_to_keep_the_choice_visible() {
    let rt = net_rt();
    let names: Vec<String> = (1..=14).map(|i| format!("SVC{i:02}")).collect();
    let vars: Vec<(String, String)> = names
        .iter()
        .enumerate()
        .flat_map(|(i, n)| {
            [
                (format!("{n}_OAUTH_CLIENT_ID"), "c".to_string()),
                (format!("{n}_OAUTH_ORDER"), i.to_string()),
            ]
        })
        .collect();
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let (mut t, _) = preset_tab(&rt, &refs);
    sub_tab(&mut t, "Auth");
    t.auth.kind = AuthKind::OAuth2;
    t.auth_cursor = 1;
    let sc = screen(&mut t, 160, 40);
    let (row, next) = row_and_next(&sc, "Preset token");
    assert!(row.contains("[off] SVC01"), "{row}");
    assert!(row.ends_with(" >"), "more to the right: {row}");
    assert!(!row.contains("SVC14"), "{row}");
    assert!(next.contains("Token URL"), "{next}");
    for _ in 0..14 {
        keys(&mut t, "e");
    }
    assert_eq!(t.auth.preset, "SVC14");
    let sc = screen(&mut t, 160, 40);
    let (row, next) = row_and_next(&sc, "Preset token");
    assert!(row.contains("Preset token  < "), "scrolled: {row}");
    assert!(row.contains("[SVC14]"), "{row}");
    assert!(!row.contains(" off "), "{row}");
    assert!(next.contains("Token URL"), "{next}");
    // A narrow pane: still one row, the choice still shown.
    let sc = screen(&mut t, 70, 40);
    let (row, next) = row_and_next(&sc, "Preset token");
    assert!(row.contains("[SVC14]"), "{row}");
    assert!(next.contains("Token URL"), "{next}");
}

/// The window arithmetic on its own.
#[test]
fn the_preset_window_clamps_around_the_choice() {
    use crate::oauth::preset_window;
    let items: Vec<String> = ["off", "Aaaa", "Bbbb", "Cccc", "Dddd"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(preset_window(&items, 0, 100, 9), (0, 5), "all fit");
    assert_eq!(preset_window(&items, 0, 100, 3), (0, 3), "the cap");
    assert_eq!(preset_window(&items, 4, 100, 3), (2, 5));
    // 13 columns: `off Aaaa` (8) + ` >` fits, `Bbbb` does not.
    assert_eq!(preset_window(&items, 1, 13, 9), (0, 2));
    let (s, e) = preset_window(&items, 4, 13, 9);
    assert!(s <= 4 && 4 < e, "{s} {e}");
    // Too narrow for anything but the choice: the choice alone.
    assert_eq!(preset_window(&items, 3, 1, 9), (3, 4));
}

/// Plan test 2: the Headers tab's virtual `Authorization` row appears when
/// a preset could be used, `t` / `Enter` enables / cycles / disables it, and
/// `k` / `j` move onto and off it.
#[test]
fn the_headers_virtual_row_appears_cycles_and_disables() {
    let rt = net_rt();
    let (mut t, _) = preset_tab(&rt, &[]);
    sub_tab(&mut t, "Headers");
    let sc = screen(&mut t, 160, 40);
    assert!(!sc.contains("Authorization"), "no preset, no row: {sc}");
    // A non-triggering key alone makes no preset.
    set_var(&mut t, "JWT_OAUTH_SCOPE", "read");
    let sc = screen(&mut t, 160, 40);
    assert!(!sc.contains("Authorization"), "SCOPE alone: {sc}");
    keys(&mut t, "k");
    assert_eq!(t.focused, Pane::Url, "k at the top still goes up");

    for (k, v) in JWT_OK {
        set_var(&mut t, k, v);
    }
    sub_tab(&mut t, "Headers");
    let sc = screen(&mut t, 160, 40);
    assert!(sc.contains("(token preset off - Enter: JWT)"), "{sc}");
    // A second discovered preset is listed too, in display order.
    set_var(&mut t, "AUTH_OAUTH_CLIENT_ID", "c-2");
    set_var(&mut t, "AUTH_OAUTH_NAME", "Auth server");
    let sc = screen(&mut t, 160, 40);
    assert!(
        sc.contains("(token preset off - Enter: Auth server / JWT)"),
        "{sc}"
    );
    set_var(&mut t, "AUTH_OAUTH_CLIENT_ID", "");
    set_var(&mut t, "AUTH_OAUTH_NAME", "");
    keys(&mut t, "k");
    assert!(t.preset_row_focus);
    assert_eq!(t.focused, Pane::Request);
    keys(&mut t, " ");
    assert_eq!(t.auth.preset, "", "Space is the leader, not a cycle");
    keys(&mut t, "t");
    assert_eq!(t.auth.preset, "JWT");
    let sc = screen(&mut t, 160, 40);
    let row = sc.lines().find(|l| l.contains("Authorization")).unwrap();
    assert!(
        row.contains(">  [x]  Authorization") && row.contains("Bearer ********  (JWT preset)"),
        "{row}"
    );
    keys(&mut t, "t");
    assert_eq!(t.auth.preset, "", "only JWT is configured: back to off");
    keys(&mut t, "j");
    assert!(!t.preset_row_focus);
    keys(&mut t, "k");
    assert!(t.preset_row_focus);
    keys(&mut t, "k");
    assert_eq!(t.focused, Pane::Url, "k from the row goes to the URL bar");
}

/// Plan test 2: a send fetches the preset's token from a fake endpoint
/// and sends it as `Bearer` to a fake API; the second send reuses it; an
/// expiring one is fetched again; `o` clears it; the token never shows.
#[test]
fn a_send_injects_reuses_refreshes_and_o_clears_the_preset_token() {
    let rt = net_rt();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (c2, s2) = (calls.clone(), seen.clone());
    let base = serve(move |req, s| {
        if req.path.starts_with("/token") {
            assert!(
                req.body.contains("grant_type=client_credentials"),
                "{}",
                req.body
            );
            assert!(req.body.contains("client_secret=cs-hidden-1"));
            let n = c2.fetch_add(1, Ordering::SeqCst) + 1;
            let body = format!(r#"{{"access_token":"tok-{n}-zz","expires_in":3600}}"#);
            respond(s, 200, "application/json", &body);
        } else if req.path.starts_with("/bad") {
            respond(
                s,
                401,
                "application/json",
                r#"{"error":"invalid_client","error_description":"client cs-hidden-1 rejected"}"#,
            );
        } else {
            s2.lock()
                .unwrap()
                .push(req.header("authorization").unwrap_or("").to_string());
            respond(s, 200, "application/json", r#"{"ok":true}"#);
        }
    });
    let token_url = format!("{base}/token");
    let mut vars = JWT_OK.to_vec();
    vars.push(("JWT_OAUTH_URL", &token_url));
    let (mut t, kv) = preset_tab(&rt, &vars);
    t.url = format!("{base}/api");
    t.auth.preset = "JWT".into();

    let send = |t: &mut HttpTab| {
        t.send_request();
        assert!(settle(t, |t| t.send_rx.is_none()), "the send finished");
    };
    let leaks = |t: &mut HttpTab, kv: &Arc<dyn KvStore>| {
        let sc = screen(t, 160, 40);
        for bad in ["tok-", "cs-hidden"] {
            assert!(!sc.contains(bad), "{bad} on screen: {sc}");
            assert!(!status(t).contains(bad), "{bad} in the status");
            for table in [crate::TREE_HISTORY, crate::TREE_COLLECTIONS, "http/tabs"] {
                for (_, v) in kv.iter(table, 0, usize::MAX).unwrap() {
                    assert!(
                        !String::from_utf8_lossy(&v).contains(bad),
                        "{bad} stored in {table}"
                    );
                }
            }
        }
    };

    send(&mut t);
    assert!(
        matches!(t.response, ResponseState::Done(_)),
        "{}",
        status(&t)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(seen.lock().unwrap().last().unwrap(), "Bearer tok-1-zz");
    assert!(
        status(&t).contains("JWT preset token fetched"),
        "{}",
        status(&t)
    );
    leaks(&mut t, &kv);
    // The row shows the expiry this session saw, still masked.
    sub_tab(&mut t, "Headers");
    let sc = screen(&mut t, 160, 40);
    assert!(sc.contains("(JWT preset)  token exp in "), "{sc}");

    // The cached token is reused.
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one fetch for two sends");
    assert_eq!(seen.lock().unwrap().last().unwrap(), "Bearer tok-1-zz");
    assert!(status(&t).ends_with("| JWT preset token"), "{}", status(&t));

    // Expiring (inside the 30 s margin): fetched again.
    let cfg = PresetConfig::from_profile("JWT", &t.active_env_vars_map()).unwrap();
    let key = cfg.cache_key();
    let mut c = cached_token(&*kv, &key).unwrap();
    assert!(
        !format!("{c:?}").contains("tok-"),
        "Debug masks the cached token"
    );
    c.expires_at = now_secs() + 10;
    store_token(&*kv, &key, &c);
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(seen.lock().unwrap().last().unwrap(), "Bearer tok-2-zz");
    leaks(&mut t, &kv);

    // `o` on the virtual row clears the cache entry; the next send fetches.
    sub_tab(&mut t, "Headers");
    t.preset_row_focus = true;
    keys(&mut t, "o");
    assert!(cached_token(&*kv, &key).is_none());
    assert!(
        status(&t).contains("cleared tokens (1 cached)"),
        "{}",
        status(&t)
    );
    send(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(seen.lock().unwrap().last().unwrap(), "Bearer tok-3-zz");

    // `f` fetches past the cache.
    keys(&mut t, "f");
    assert!(settle(&mut t, |t| t.preset_rx.is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert!(
        status(&t).contains("preset JWT: token fetched (exp in "),
        "{}",
        status(&t)
    );

    // A rejected client: the error names the server's reason, masks the
    // secret it echoed, and the API is not called.
    let api_calls = seen.lock().unwrap().len();
    set_var(&mut t, "JWT_OAUTH_URL", &format!("{base}/bad"));
    send(&mut t);
    let st = status(&t);
    assert!(
        st.contains("preset JWT: token endpoint answered 401"),
        "{st}"
    );
    assert!(
        st.contains("invalid_client") && st.contains("client ******** rejected"),
        "{st}"
    );
    assert_eq!(seen.lock().unwrap().len(), api_calls);
    leaks(&mut t, &kv);

    // A missing key fails the send with the exact message.
    set_var(&mut t, "JWT_OAUTH_CLIENT_ID", "");
    send(&mut t);
    assert!(
        status(&t).contains("preset JWT: set JWT_OAUTH_CLIENT_ID in the HTTP profile"),
        "{}",
        status(&t)
    );
    assert_eq!(seen.lock().unwrap().len(), api_calls);
}

/// Service accounts: `B2B` holds the endpoint and client only, two
/// presets extend it with their own user. The picker offers exactly the
/// two accounts, both configured; the template base is not offered.
#[test]
fn service_accounts_extending_one_endpoint_are_the_picker_options() {
    let rt = net_rt();
    let (mut t, _) = preset_tab(
        &rt,
        &[
            ("B2B_OAUTH_URL", "https://login.example.test/oauth2/token"),
            ("B2B_OAUTH_CLIENT_ID", "app"),
            ("B2B_OAUTH_SCOPE", "api"),
            ("B2B_ADMIN_OAUTH_EXTENDS", "B2B"),
            ("B2B_ADMIN_OAUTH_USERNAME", "svc-admin"),
            ("B2B_ADMIN_OAUTH_PASSWORD", "pw-admin-hidden"),
            ("B2B_READER_OAUTH_EXTENDS", "B2B"),
            ("B2B_READER_OAUTH_USERNAME", "svc-reader"),
            ("B2B_READER_OAUTH_PASSWORD", "pw-reader-hidden"),
        ],
    );
    let names: Vec<String> = t.discovered_presets().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["B2B Admin", "B2B Reader"]);
    for p in t.discovered_presets() {
        assert!(
            matches!(t.preset_config_for(&p.prefix), Some(Ok(_))),
            "{} is configured",
            p.name
        );
    }
    sub_tab(&mut t, "Auth");
    t.auth.kind = AuthKind::OAuth2;
    t.auth_cursor = 1;
    let sc = screen(&mut t, 160, 40);
    let (row, _) = row_and_next(&sc, "Preset token");
    assert!(
        row.ends_with("Preset token  [off] B2B Admin B2B Reader"),
        "{row}"
    );
    keys(&mut t, "e");
    assert_eq!(t.auth.preset, "B2B_ADMIN");
    let cfg = t.preset_config_for("B2B_ADMIN").unwrap().unwrap();
    assert_eq!(cfg.name(), "B2B Admin");
    assert_eq!(cfg.url(), "https://login.example.test/oauth2/token");
    let body = cfg.request().body;
    assert!(
        body.starts_with("grant_type=password&username=svc-admin&"),
        "{body}"
    );
    assert!(body.contains("client_id=app&scope=api"), "{body}");
    let sc = screen(&mut t, 160, 40);
    assert!(!sc.contains("pw-admin-hidden"), "{sc}");
}

/// The preset name is request state: it is saved with the request and the
/// token is not.
#[test]
fn the_preset_is_saved_with_the_request_not_its_token() {
    let rt = net_rt();
    let (mut t, kv) = preset_tab(&rt, JWT_OK);
    t.auth.preset = "JWT".into();
    t.dirty = true;
    t.save_current();
    let col = crate::load_collections(&*kv);
    assert_eq!(col[0].requests[0].auth.preset, "JWT");
    let json = serde_json::to_string(&col[0].requests[0].auth).unwrap();
    assert!(json.contains(r#""oauth_preset":"JWT""#), "{json}");
    let none = serde_json::to_string(&crate::Auth::default()).unwrap();
    assert!(!none.contains("oauth_preset"), "skipped when empty: {none}");
}

/// Plan test 3: a `.bru` export writes the preset as a `kludge:` meta
/// line and the import reads it back (one request, and a whole folder).
#[test]
fn bruno_round_trips_the_preset_name() {
    use crate::import::bruno::{export_folder, parse_bru, to_bru};
    let mut r = crate::import::blank_request("get token-protected", "GET");
    r.url = "https://api.example.test/x".into();
    r.auth.preset = "JWT".into();
    let text = to_bru(&r, 1);
    assert!(text.contains("  kludge:oauth_preset: JWT\n"), "{text}");
    let back = parse_bru(&text, "x").request;
    assert_eq!(back.auth.preset, "JWT");
    assert!(
        !back.notes.contains("kludge"),
        "not an unknown block: {}",
        back.notes
    );
    let plain = crate::import::blank_request("plain", "GET");
    assert!(!to_bru(&plain, 1).contains("kludge:"));
    assert_eq!(
        parse_bru(&to_bru(&plain, 1), "plain").request.auth.preset,
        ""
    );

    let dir = std::env::temp_dir().join(format!("kludge-preset-bru-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let c = crate::Collection {
        name: "presets".into(),
        requests: vec![r, plain],
        ..crate::Collection::default()
    };
    export_folder(&c, &dir).unwrap();
    let (_, imp) = crate::import::read(&dir).unwrap();
    let got: Vec<(&str, &str)> = imp
        .collection
        .requests
        .iter()
        .map(|r| (r.name.as_str(), r.auth.preset.as_str()))
        .collect();
    assert!(got.contains(&("get token-protected", "JWT")), "{got:?}");
    assert!(got.contains(&("plain", "")), "{got:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Preset inputs come from the profile map, never the process
/// environment: no `env::var` in the preset code (the only ones in
/// lib.rs are the tests' `HTTP_DUMP` switch).
#[test]
fn preset_code_never_reads_the_process_environment() {
    let needle = ["env", "::var"].concat();
    let oauth = include_str!("oauth.rs");
    assert!(!oauth.contains(&needle), "oauth.rs reads the environment");
    for (i, l) in include_str!("lib.rs").lines().enumerate() {
        if l.contains(&needle) {
            assert!(l.contains("var_os(\"HTTP_DUMP\")"), "lib.rs:{}: {l}", i + 1);
        }
    }
}

/// A manual OAuth 2.0 config's refreshed token lands in the shared cache
/// under its config hash; another tab with the same config takes it
/// without a fetch; `o` clears the row.
#[test]
fn manual_oauth_tokens_share_the_cache_by_config_hash() {
    let rt = net_rt();
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let base = serve(move |req, s| {
        if req.path.starts_with("/token") {
            let n = c2.fetch_add(1, Ordering::SeqCst) + 1;
            let body = format!(r#"{{"access_token":"m-{n}","expires_in":3600}}"#);
            respond(s, 200, "application/json", &body);
        } else {
            respond(s, 200, "application/json", r#"{"ok":true}"#);
        }
    });
    let (mut t, kv) = preset_tab(&rt, &[]);
    let setup = |t: &mut HttpTab| {
        t.url = format!("{base}/api");
        t.auth.kind = AuthKind::OAuth2;
        t.auth.oauth.token_url = format!("{base}/token");
        t.auth.oauth.client_id = "manual-client-unique".into();
    };
    setup(&mut t);
    t.send_request();
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let key = crate::oauth::manual_cache_key(&t.auth.oauth, &t.merged_vars_map());
    assert!(key.starts_with("manual:"));
    assert!(
        cached_token(&*kv, &key).is_some(),
        "stored under the config hash"
    );

    let mut t2 = HttpTab::new(
        kv.clone(),
        rt.handle().clone(),
        &kludge_tab_api::SessionCtx::default(),
    );
    t2.profile_changed("dev");
    assert!(settle(&mut t2, |t| !t.env_loading()));
    t2.open_request_tab(0, 0);
    setup(&mut t2);
    t2.send_request();
    assert!(settle(&mut t2, |t| t.send_rx.is_none()));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the second tab took the cached token"
    );
    assert_eq!(t2.auth.oauth.access_token, "m-1");

    sub_tab(&mut t2, "Auth");
    keys(&mut t2, "o");
    assert!(cached_token(&*kv, &key).is_none());
    assert!(t2.auth.oauth.access_token.is_empty());
    // Nothing cached or in flight is left to take: the next send fetches.
    t2.send_request();
    assert!(settle(&mut t2, |t| t.send_rx.is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(t2.auth.oauth.access_token, "m-2");
}
