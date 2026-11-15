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
            placeholder: false,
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

    // `f` takes the cached token while it is good (`o` then `f` forces).
    keys(&mut t, "f");
    assert!(settle(&mut t, |t| t.preset_rx.is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(
        status(&t).contains("preset JWT: token cached (exp in "),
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

// ---- reuse until expiry: `f`, a restart / second session, the runners ----

/// A fake token endpoint (`/token`: counts its calls, answers
/// `tok-<n>-zz` for an hour) and a fake API recording the `Authorization`
/// each call carried.
fn token_and_api() -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (c2, s2) = (calls.clone(), seen.clone());
    let base = serve(move |req, s| {
        if req.path.starts_with("/token") {
            let n = c2.fetch_add(1, Ordering::SeqCst) + 1;
            let body = format!(r#"{{"access_token":"tok-{n}-zz","expires_in":3600}}"#);
            respond(s, 200, "application/json", &body);
        } else {
            s2.lock()
                .unwrap()
                .push(req.header("authorization").unwrap_or("").to_string());
            respond(s, 200, "application/json", r#"{"ok":true}"#);
        }
    });
    (base, calls, seen)
}

/// The `JWT` preset against `token_url`, as profile vars.
fn jwt_vars(token_url: &str) -> Vec<(&str, &str)> {
    let mut vars = JWT_OK.to_vec();
    vars.push(("JWT_OAUTH_URL", token_url));
    vars
}

/// Seed the `dev` profile of `kv` with `vars`.
fn seed_profile(kv: &Arc<dyn KvStore>, vars: &[(&str, &str)]) {
    let store = EnvStore::new(kv.clone());
    store.seed_defaults().unwrap();
    let mut dev = store.load("dev").unwrap().unwrap();
    for (k, v) in vars {
        dev.set(Section::Http, k, v);
    }
    store.save(&dev).unwrap();
}

/// A new tab over `kv` (a restart, or another session) on profile `dev`.
fn tab_over(rt: &tokio::runtime::Runtime, kv: &Arc<dyn KvStore>) -> HttpTab {
    let mut t = HttpTab::new(
        kv.clone(),
        rt.handle().clone(),
        &kludge_tab_api::SessionCtx::default(),
    );
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    t
}

/// A store with the `JWT` preset and collection `api`, folder `flow`:
/// `s1`..`s3`, each on the preset against `base/api/<i>`.
fn flow_store(base: &str) -> Arc<dyn KvStore> {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let token_url = format!("{base}/token");
    seed_profile(&kv, &jwt_vars(&token_url));
    let mut c = crate::Collection {
        name: "api".into(),
        folders: vec!["flow".into()],
        ..crate::Collection::default()
    };
    for i in 1..=3 {
        let mut r = crate::import::blank_request(&format!("s{i}"), "GET");
        r.folder = "flow".into();
        r.url = format!("{base}/api/{i}");
        r.auth.preset = "JWT".into();
        c.requests.push(r);
    }
    crate::import::save_row(&*kv, &c).unwrap();
    kv
}

/// The screen row holding `needle`.
fn row_of(sc: &str, needle: &str) -> String {
    row_and_next(sc, needle).0
}

/// `f` takes the cached token while it is good - as a send does - and
/// says so; `o` then `f` fetches a new one. On the Auth row and the
/// Headers preset row alike; the token never shows.
#[test]
fn f_reuses_the_cached_token_and_o_then_f_fetches_a_new_one() {
    let rt = net_rt();
    let (base, calls, _) = token_and_api();
    let token_url = format!("{base}/token");
    let (mut t, kv) = preset_tab(&rt, &jwt_vars(&token_url));
    t.auth.preset = "JWT".into();
    sub_tab(&mut t, "Auth");
    t.auth.kind = AuthKind::OAuth2;
    t.auth_cursor = 1;
    let f = |t: &mut HttpTab| {
        keys(t, "f");
        assert!(settle(t, |t| t.preset_rx.is_none()), "the fetch finished");
    };

    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        status(&t).starts_with("preset JWT: token fetched (exp in "),
        "{}",
        status(&t)
    );
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the second f reuses");
    assert!(
        status(&t).starts_with("preset JWT: token cached (exp in "),
        "{}",
        status(&t)
    );
    let sc = screen(&mut t, 160, 40);
    let row = row_of(&sc, "Preset token");
    assert!(row.contains("[JWT]  token exp in "), "{row}");

    // `o` then `f`: a new token.
    keys(&mut t, "o");
    assert!(
        status(&t).contains("cleared tokens (1 cached)"),
        "{}",
        status(&t)
    );
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "o then f fetches");
    assert!(status(&t).contains("token fetched"), "{}", status(&t));
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // The Headers preset row: the same.
    sub_tab(&mut t, "Headers");
    t.preset_row_focus = true;
    f(&mut t);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "f on the Headers row reuses"
    );
    assert!(status(&t).contains("token cached"), "{}", status(&t));
    keys(&mut t, "o");
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(status(&t).contains("token fetched"), "{}", status(&t));

    // Only the expiry anywhere: never the token.
    let sc = screen(&mut t, 160, 40);
    assert!(!sc.contains("tok-"), "{sc}");
    assert!(!status(&t).contains("tok-"));
    assert!(!format!("{:?}", t.preset_memo).contains("tok-"));
    for table in [crate::TREE_HISTORY, crate::TREE_COLLECTIONS, "http/tabs"] {
        for (_, v) in kv.iter(table, 0, usize::MAX).unwrap() {
            assert!(!String::from_utf8_lossy(&v).contains("tok-"), "{table}");
        }
    }
}

/// A restart (or a second session): a new tab over the same store shows
/// the stored token's expiry before any send, and its first send takes
/// that token - no request to the token endpoint. A stored token that
/// expired reads `expired` and the next send fetches.
#[test]
fn a_second_session_reuses_the_stored_token_and_shows_its_expiry() {
    let rt = net_rt();
    let (base, calls, seen) = token_and_api();
    let token_url = format!("{base}/token");
    let (mut t, kv) = preset_tab(&rt, &jwt_vars(&token_url));
    t.url = format!("{base}/api");
    t.auth.kind = AuthKind::OAuth2;
    t.auth.preset = "JWT".into();
    t.dirty = true;
    t.save_current();
    t.send_request();
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The new tab restores the strip (r1 open) and the poll that merges
    // its profile fills the memo from the store - no send has run in it.
    let mut t2 = tab_over(&rt, &kv);
    t2.open_request_tab(0, 0);
    assert_eq!(t2.auth.preset, "JWT");
    sub_tab(&mut t2, "Auth");
    t2.auth_cursor = 1;
    let sc = screen(&mut t2, 160, 40);
    let row = row_of(&sc, "Preset token");
    assert!(row.contains("[JWT]  token exp in "), "{row}");
    // Choosing the preset fills it too, with no poll in between.
    t2.preset_memo.clear();
    t2.auth.preset.clear();
    keys(&mut t2, "e");
    assert_eq!(t2.auth.preset, "JWT");
    let sc = screen(&mut t2, 160, 40);
    let row = row_of(&sc, "Preset token");
    assert!(row.contains("[JWT]  token exp in "), "{row}");
    sub_tab(&mut t2, "Headers");
    let sc = screen(&mut t2, 160, 40);
    let row = row_of(&sc, "Authorization");
    assert!(row.contains("(JWT preset)  token exp in "), "{row}");
    assert!(!sc.contains("tok-"), "{sc}");

    t2.send_request();
    assert!(settle(&mut t2, |t| t.send_rx.is_none()));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the second session took the stored token"
    );
    assert_eq!(seen.lock().unwrap().last().unwrap(), "Bearer tok-1-zz");
    assert!(
        status(&t2).ends_with("| JWT preset token"),
        "{}",
        status(&t2)
    );

    // The stored token expires (written elsewhere: the generation moves):
    // the row re-reads it, says so, and the next send fetches.
    let cfg = PresetConfig::from_profile("JWT", &t2.active_env_vars_map()).unwrap();
    let key = cfg.cache_key();
    let mut c = cached_token(&*kv, &key).unwrap();
    c.expires_at = now_secs() - 5;
    store_token(&*kv, &key, &c);
    assert!(settle(&mut t2, |t| t.preset_memo.get(&key) == Some(&c.expires_at)));
    let sc = screen(&mut t2, 160, 40);
    let row = row_of(&sc, "Authorization");
    assert!(row.contains("(JWT preset)  token expired"), "{row}");
    t2.send_request();
    assert!(settle(&mut t2, |t| t.send_rx.is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(seen.lock().unwrap().last().unwrap(), "Bearer tok-2-zz");
}

/// A `KvStore` over [`MemKv`] that counts reads (and full scans) of the
/// token table.
#[derive(Default)]
struct CountingKv {
    inner: MemKv,
    token_gets: AtomicUsize,
    token_scans: AtomicUsize,
}

impl KvStore for CountingKv {
    fn get(&self, t: &str, k: &[u8]) -> kludge_storage::StorageResult<Option<Vec<u8>>> {
        if t == crate::oauth::TOKENS_TABLE {
            self.token_gets.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.get(t, k)
    }
    fn put(&self, t: &str, k: &[u8], v: &[u8]) -> kludge_storage::StorageResult<()> {
        self.inner.put(t, k, v)
    }
    fn delete(&self, t: &str, k: &[u8]) -> kludge_storage::StorageResult<()> {
        self.inner.delete(t, k)
    }
    fn iter(
        &self,
        t: &str,
        skip: usize,
        limit: usize,
    ) -> kludge_storage::StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        if t == crate::oauth::TOKENS_TABLE {
            self.token_scans.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.iter(t, skip, limit)
    }
    fn iter_keys(
        &self,
        t: &str,
        skip: usize,
        limit: usize,
    ) -> kludge_storage::StorageResult<Vec<Vec<u8>>> {
        self.inner.iter_keys(t, skip, limit)
    }
    fn len(&self, t: &str) -> kludge_storage::StorageResult<usize> {
        self.inner.len(t)
    }
    fn clear(&self, t: &str) -> kludge_storage::StorageResult<()> {
        self.inner.clear(t)
    }
    fn tables(&self) -> kludge_storage::StorageResult<Vec<String>> {
        self.inner.tables()
    }
    fn flush(&self) -> kludge_storage::StorageResult<()> {
        self.inner.flush()
    }
}

/// The memo is filled from the store on a state change, not per poll or
/// per render: a miss is remembered (one read), and only a token write
/// (the generation moving) reads again - then the row shows the expiry.
#[test]
fn the_memo_reads_the_store_once_per_generation_not_per_poll() {
    let rt = net_rt();
    let counting = Arc::new(CountingKv::default());
    let kv: Arc<dyn KvStore> = counting.clone();
    seed_profile(&kv, JWT_OK);
    let mut t = tab_with_requests(&rt, kv.clone(), 1);
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    t.open_request_tab(0, 0);
    sub_tab(&mut t, "Headers");
    let gen0 = crate::oauth::tokens_generation();
    let before = counting.token_gets.load(Ordering::SeqCst);
    t.auth.preset = "JWT".into();
    for _ in 0..100 {
        t.poll();
    }
    for _ in 0..5 {
        screen(&mut t, 160, 40);
    }
    let reads = counting.token_gets.load(Ordering::SeqCst) - before;
    // Another test's token write moves the process-wide generation, and
    // each move may cost one read: bound by it, never by a fixed count.
    let moves = (crate::oauth::tokens_generation() - gen0) as usize;
    assert!(
        (1..=1 + moves).contains(&reads),
        "{reads} reads for 100 polls and 5 renders ({moves} generation moves)"
    );
    let row = row_of(&screen(&mut t, 160, 40), "Authorization");
    assert!(!row.contains("token "), "no token yet: {row}");

    // A token lands in the store (another session of this server): the
    // next poll reads it once and the row shows it.
    let cfg = PresetConfig::from_profile("JWT", &t.active_env_vars_map()).unwrap();
    let key = cfg.cache_key();
    let exp = now_secs() + 3000;
    store_token(
        &*kv,
        &key,
        &crate::oauth::CachedToken {
            access_token: "tok-x-zz".into(),
            refresh_token: String::new(),
            expires_at: exp,
            fetched_at: now_secs(),
        },
    );
    assert!(settle(&mut t, |t| t.preset_memo.get(&key) == Some(&exp)));
    let row = row_of(&screen(&mut t, 160, 40), "Authorization");
    assert!(row.contains("(JWT preset)  token exp in "), "{row}");
    assert!(!row.contains("tok-"), "{row}");
}

/// The tab's runner over a 3-step folder sharing the preset: one token
/// request for the run, none for a second run.
#[test]
fn a_runner_run_shares_one_preset_token_across_its_steps_and_runs() {
    let rt = net_rt();
    let (base, calls, seen) = token_and_api();
    let kv = flow_store(&base);
    let mut t = tab_over(&rt, &kv);
    for run in 1..=2 {
        t.start_run(crate::tree::TreeTarget::Folder(0, "flow".into()));
        assert!(settle(&mut t, |t| !t.runner.running()), "{}", status(&t));
        let r = t.runner.runs.last().unwrap();
        assert_eq!(r.tally(), (3, 0), "run {run}: {}", status(&t));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "run {run}: one token request in all"
        );
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 6);
    assert!(seen.iter().all(|a| a == "Bearer tok-1-zz"), "{seen:?}");
}

/// `kludge http run`'s engine over the same store: the token it fetches
/// is stored (a second headless run and a tab built afterwards take it),
/// and a good stored token means no token request at all.
#[test]
fn the_headless_runner_stores_and_reuses_the_preset_token() {
    let rt = net_rt();
    let (base, calls, seen) = token_and_api();
    let kv = flow_store(&base);
    let opts = crate::HeadlessRun {
        target: "api/flow".into(),
        profile: "dev".into(),
        iterations: 1,
        cwd: std::env::temp_dir(),
        ..crate::HeadlessRun::default()
    };
    let out = crate::run_headless(kv.clone(), rt.handle().clone(), &opts).unwrap();
    assert_eq!(out.tally(), (3, 0), "{}", out.text());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one fetch for three steps");
    assert!(!out.text().contains("tok-"), "{}", out.text());

    // Stored: the next headless run takes it.
    let out = crate::run_headless(kv.clone(), rt.handle().clone(), &opts).unwrap();
    assert_eq!(out.tally(), (3, 0), "{}", out.text());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the second run reused it");

    // And a tab built afterwards (the TUI after `kludge http run`) too.
    let mut t = tab_over(&rt, &kv);
    t.open_request_tab(0, 0);
    t.send_request();
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert!(status(&t).ends_with("| JWT preset token"), "{}", status(&t));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 7);
    assert!(seen.iter().all(|a| a == "Bearer tok-1-zz"), "{seen:?}");
}

/// Probe: what the memo check adds to every `poll` once the memo holds
/// the key (resolve the preset, hash its cache key, one map lookup) - and
/// a whole `poll` with and without a preset set.
/// `cargo test -p kludge-tab-http --release probe_preset_memo -- --ignored --nocapture`
#[test]
#[ignore]
fn probe_preset_memo_cost_per_poll() {
    let rt = net_rt();
    let (mut t, _) = preset_tab(&rt, JWT_OK);
    let n = 20_000u32;
    let per = |t: &mut HttpTab, f: &dyn Fn(&mut HttpTab)| {
        for _ in 0..1000 {
            f(t);
        }
        let s = std::time::Instant::now();
        for _ in 0..n {
            f(t);
        }
        s.elapsed().as_nanos() / u128::from(n)
    };
    let off = per(&mut t, &|t| {
        t.poll();
    });
    t.auth.preset = "JWT".into();
    t.fill_preset_memo();
    let fill = per(&mut t, &|t| {
        t.fill_preset_memo();
    });
    let on = per(&mut t, &|t| {
        t.poll();
    });
    let resolve = per(&mut t, &|t| {
        let _ = t.preset_config_for("JWT");
    });
    let vars = per(&mut t, &|t| {
        let _ = t.active_env_vars_map();
    });
    let fill2 = per(&mut t, &|t| {
        t.fill_preset_memo();
    });
    println!(
        "fill_preset_memo (memo hit): {fill} ns, again {fill2} ns (resolve {resolve} ns, vars map {vars} ns); poll: {off} ns without a preset, {on} ns with one"
    );
    // A request inheriting its folder's preset: `live_preset` walks the
    // collection's levels (`auth_for`) on every call.
    let kv = inherit_store(
        "http://127.0.0.1:9",
        crate::Auth::default(),
        auth_of(AuthKind::None, "JWT"),
        auth_of(AuthKind::Inherit, ""),
    );
    let mut ti = tab_over(&rt, &kv);
    ti.open_request_tab(0, 0);
    ti.fill_preset_memo();
    let live = per(&mut ti, &|t| {
        let _ = t.live_preset();
    });
    let fill_i = per(&mut ti, &|t| {
        t.fill_preset_memo();
    });
    let poll_i = per(&mut ti, &|t| {
        t.poll();
    });
    println!(
        "inherited: live_preset {live} ns, fill_preset_memo (memo hit) {fill_i} ns, poll {poll_i} ns"
    );
}

// ---- expired tokens leave the store ----

/// A token endpoint that fails (500) while `fail` is set; else the
/// refresh grant answers `rt-<n>` (no new refresh token) and the client
/// credentials grant `cc-<n>`. Records each request's grant (and the
/// refresh token it carried) and the API's `Authorization`.
fn switchable_token_api(
    fail: Arc<std::sync::atomic::AtomicBool>,
) -> (String, Arc<Mutex<Vec<String>>>, Arc<Mutex<Vec<String>>>) {
    let grants: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (g2, s2) = (grants.clone(), seen.clone());
    let n = Arc::new(AtomicUsize::new(0));
    let base = serve(move |req, s| {
        if req.path.starts_with("/token") {
            let refresh = req.body.contains("grant_type=refresh_token");
            g2.lock().unwrap().push(if refresh {
                let rt = req
                    .body
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("refresh_token="))
                    .unwrap_or("")
                    .to_string();
                format!("refresh:{rt}")
            } else {
                "grant".to_string()
            });
            if fail.load(Ordering::SeqCst) {
                respond(s, 500, "application/json", r#"{"error":"server_error"}"#);
                return;
            }
            let i = n.fetch_add(1, Ordering::SeqCst) + 1;
            let tok = if refresh {
                format!("rt-{i}")
            } else {
                format!("cc-{i}")
            };
            let body = format!(r#"{{"access_token":"{tok}","expires_in":3600}}"#);
            respond(s, 200, "application/json", &body);
        } else {
            s2.lock()
                .unwrap()
                .push(req.header("authorization").unwrap_or("").to_string());
            respond(s, 200, "application/json", r#"{"ok":true}"#);
        }
    });
    (base, grants, seen)
}

/// A token row that expired 100 s ago.
fn stale(access: &str, refresh: &str) -> crate::oauth::CachedToken {
    crate::oauth::CachedToken {
        access_token: access.into(),
        refresh_token: refresh.into(),
        expires_at: now_secs() - 100,
        fetched_at: now_secs() - 3700,
    }
}

/// On use: a send that finds its preset's cached row stale settles it
/// before fetching - deleted without a refresh token, cleared (the
/// refresh token kept) with one - so a failed fetch leaves no expired
/// token behind; once the endpoint answers, the kept refresh token's
/// grant runs and the new token is stored. `o` still clears the row.
#[test]
fn a_stale_preset_row_is_settled_before_the_fetch() {
    let rt = net_rt();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (base, grants, seen) = switchable_token_api(fail.clone());
    let token_url = format!("{base}/token");
    let (mut t, kv) = preset_tab(&rt, &jwt_vars(&token_url));
    t.url = format!("{base}/api");
    t.auth.preset = "JWT".into();
    let key = PresetConfig::from_profile("JWT", &t.active_env_vars_map())
        .unwrap()
        .cache_key();
    let send = |t: &mut HttpTab| {
        t.send_request();
        assert!(settle(t, |t| t.send_rx.is_none()), "the send finished");
    };

    // No refresh token: the failed fetch leaves no row.
    store_token(&*kv, &key, &stale("old-1", ""));
    send(&mut t);
    assert!(status(&t).contains("500"), "{}", status(&t));
    assert_eq!(cached_token(&*kv, &key), None, "the expired row is gone");
    assert_eq!(*grants.lock().unwrap(), ["grant"]);

    // A refresh token: the row keeps only that through a failed fetch.
    let seeded = stale("old-2", "r-old");
    store_token(&*kv, &key, &seeded);
    send(&mut t);
    assert_eq!(
        cached_token(&*kv, &key),
        Some(crate::oauth::CachedToken {
            access_token: String::new(),
            refresh_token: "r-old".into(),
            expires_at: 0,
            fetched_at: seeded.fetched_at,
        })
    );
    assert_eq!(grants.lock().unwrap()[1..], ["refresh:r-old", "grant"]);

    // The endpoint answers: the cleared row's refresh token is used, the
    // new token stored (the refresh token kept), sent as Bearer.
    fail.store(false, Ordering::SeqCst);
    send(&mut t);
    assert_eq!(
        grants.lock().unwrap().last().map(String::as_str),
        Some("refresh:r-old")
    );
    let c = cached_token(&*kv, &key).unwrap();
    assert!(c.access_token.starts_with("rt-"), "{c:?}");
    assert_eq!(c.refresh_token, "r-old");
    assert!(c.expires_at > now_secs() + 3000);
    assert!(
        seen.lock()
            .unwrap()
            .last()
            .unwrap()
            .starts_with("Bearer rt-")
    );

    // `o` is unchanged: the row goes.
    sub_tab(&mut t, "Headers");
    t.preset_row_focus = true;
    keys(&mut t, "o");
    assert_eq!(cached_token(&*kv, &key), None);
}

/// A manual authorization-code config with no refresh token of its own
/// takes the stale cached row's: the row is cleared at once, kept
/// through a failed refresh, and replaced by the refreshed token.
#[test]
fn a_stale_manual_row_lends_its_refresh_token_and_is_cleared() {
    let rt = net_rt();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (base, grants, _seen) = switchable_token_api(fail.clone());
    let (mut t, kv) = preset_tab(&rt, &[]);
    t.url = format!("{base}/api");
    t.auth.kind = AuthKind::OAuth2;
    t.auth.oauth.grant = crate::OAuthGrant::AuthorizationCode;
    t.auth.oauth.token_url = format!("{base}/token");
    t.auth.oauth.client_id = "manual-prune-client".into();
    let key = crate::oauth::manual_cache_key(&t.auth.oauth, &t.merged_vars_map());
    store_token(&*kv, &key, &stale("m-old", "r-m"));

    t.send_request();
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert_eq!(*grants.lock().unwrap(), ["refresh:r-m"]);
    let c = cached_token(&*kv, &key).unwrap();
    assert_eq!(
        (
            c.access_token.as_str(),
            c.refresh_token.as_str(),
            c.expires_at
        ),
        ("", "r-m", 0)
    );

    fail.store(false, Ordering::SeqCst);
    t.send_request();
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    assert_eq!(grants.lock().unwrap().last().unwrap(), "refresh:r-m");
    let c = cached_token(&*kv, &key).unwrap();
    assert!(c.access_token.starts_with("rt-"), "{c:?}");
    assert_eq!(c.refresh_token, "r-m");
    assert!(t.auth.oauth.access_token.starts_with("rt-"));
}

/// The periodic prune: the first poll starts it on its thread (one scan
/// of the token table, the stale row gone, the good one kept); more
/// polls, and a second session's, inside the window start none.
#[test]
fn the_periodic_prune_runs_once_per_window_across_sessions() {
    let rt = net_rt();
    let counting = Arc::new(CountingKv::default());
    let kv: Arc<dyn KvStore> = counting.clone();
    seed_profile(&kv, JWT_OK);
    let good = crate::oauth::CachedToken {
        access_token: "keep".into(),
        refresh_token: String::new(),
        expires_at: now_secs() + 3600,
        fetched_at: now_secs(),
    };
    store_token(&*kv, "preset:GOOD:1", &good);
    store_token(&*kv, "preset:OLD:1", &stale("old", ""));
    let stamp = crate::oauth::PruneStamp::default();
    let mut t = tab_over(&rt, &kv);
    let mut t2 = tab_over(&rt, &kv);
    assert!(t.prune_job.is_none(), "off until given a stamp (tests)");
    t.prune_stamp = Some(stamp.clone());
    t2.prune_stamp = Some(stamp.clone());

    t.poll();
    let job = t.prune_job.take().expect("the first poll starts the prune");
    assert_eq!(
        job.join().unwrap(),
        crate::Pruned {
            deleted: 1,
            cleared: 0
        }
    );
    assert_eq!(counting.token_scans.load(Ordering::SeqCst), 1);
    assert_eq!(cached_token(&*kv, "preset:OLD:1"), None);
    assert_eq!(cached_token(&*kv, "preset:GOOD:1"), Some(good));

    for _ in 0..20 {
        t.poll();
        t2.poll();
    }
    assert!(t.prune_job.is_none() && t2.prune_job.is_none());
    assert_eq!(counting.token_scans.load(Ordering::SeqCst), 1, "once");
}

// ---- a preset on a folder / the collection: inherited ----

/// A store with the `JWT` preset and collection `api` (auth
/// `coll_auth`), folder `flow` (auth `folder_auth`) and request `r` in
/// it (auth `req_auth`), against `base/api/r`.
fn inherit_store(
    base: &str,
    coll_auth: crate::Auth,
    folder_auth: crate::Auth,
    req_auth: crate::Auth,
) -> Arc<dyn KvStore> {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    seed_profile(&kv, &jwt_vars(&format!("{base}/token")));
    let mut c = crate::Collection {
        name: "api".into(),
        folders: vec!["flow".into()],
        auth: coll_auth,
        ..crate::Collection::default()
    };
    c.folder_settings.insert(
        "flow".into(),
        crate::inherit::FolderSettings {
            auth: folder_auth,
            ..Default::default()
        },
    );
    let mut r = crate::import::blank_request("r", "GET");
    r.folder = "flow".into();
    r.url = format!("{base}/api/r");
    r.auth = req_auth;
    c.requests.push(r);
    crate::import::save_row(&*kv, &c).unwrap();
    kv
}

fn auth_of(kind: AuthKind, preset: &str) -> crate::Auth {
    crate::Auth {
        kind,
        preset: preset.into(),
        ..crate::Auth::default()
    }
}

/// The name of the preset `t`'s live send job resolves (`None`: no
/// preset); panics when it does not resolve.
fn job_preset(t: &HttpTab) -> Option<String> {
    t.live_job()
        .preset
        .map(|p| p.expect("the preset resolves").name().to_string())
}

/// Open `t`'s only request, send it, and return the `Authorization` the
/// API saw.
fn send_and_seen(t: &mut HttpTab, seen: &Arc<Mutex<Vec<String>>>) -> String {
    t.send_request();
    assert!(settle(t, |t| t.send_rx.is_none()), "{}", status(t));
    seen.lock()
        .unwrap()
        .last()
        .cloned()
        .expect("the API was called")
}

/// A preset on the folder reaches a request inheriting its auth: it
/// survives the store (a preset alone is an auth), the send job carries
/// it and the request goes out with the preset's token - whatever kind
/// the folder's auth has under it (`None`, `OAuth2`, a `Bearer` it
/// replaces).
#[test]
fn a_folder_preset_reaches_an_inheriting_send() {
    let rt = net_rt();
    let (base, calls, seen) = token_and_api();
    let mut bearer = auth_of(AuthKind::Bearer, "JWT");
    bearer.bearer_token = "static-folder-token".into();
    for (n, folder_auth) in [
        auth_of(AuthKind::None, "JWT"),
        auth_of(AuthKind::OAuth2, "JWT"),
        bearer,
    ]
    .into_iter()
    .enumerate()
    {
        let kind = folder_auth.kind;
        let kv = inherit_store(
            &base,
            crate::Auth::default(),
            folder_auth,
            auth_of(AuthKind::Inherit, ""),
        );
        let mut t = tab_over(&rt, &kv);
        let stored = &t.collections[0].folder_settings["flow"].auth;
        assert_eq!((stored.kind, stored.preset.as_str()), (kind, "JWT"));
        t.open_request_tab(0, 0);
        assert_eq!(job_preset(&t).as_deref(), Some("JWT"), "{kind:?}");
        assert_eq!(
            send_and_seen(&mut t, &seen),
            format!("Bearer tok-{}-zz", n + 1),
            "{kind:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), n + 1);
        assert!(
            status(&t).ends_with("| JWT preset token fetched"),
            "{}",
            status(&t)
        );
        assert!(!status(&t).contains("tok-"));
    }
}

/// The same on the collection: no folder auth, the collection's preset.
#[test]
fn a_collection_preset_reaches_an_inheriting_send() {
    let rt = net_rt();
    let (base, _, seen) = token_and_api();
    let kv = inherit_store(
        &base,
        auth_of(AuthKind::None, "JWT"),
        crate::Auth::default(),
        auth_of(AuthKind::Inherit, ""),
    );
    let mut t = tab_over(&rt, &kv);
    assert_eq!(t.collections[0].auth.preset, "JWT", "stored");
    t.open_request_tab(0, 0);
    assert_eq!(job_preset(&t).as_deref(), Some("JWT"));
    assert_eq!(
        t.live_preset(),
        Some(("JWT".to_string(), Some("collection api".to_string())))
    );
    assert_eq!(send_and_seen(&mut t, &seen), "Bearer tok-1-zz");
}

/// A request's own preset wins over its folder's (whether it inherits
/// the rest of the auth or not); a request with auth `None` under a
/// folder with a preset gets no token at all; and a folder's own auth
/// without a preset shadows the collection's preset.
#[test]
fn the_requests_own_preset_wins_and_none_gets_nothing() {
    let rt = net_rt();
    let (base, calls, seen) = token_and_api();
    let token_url = format!("{base}/token");
    let mut vars = jwt_vars(&token_url);
    let other_url = format!("{base}/token-other");
    vars.extend([
        ("OTHER_OAUTH_URL", other_url.as_str()),
        ("OTHER_OAUTH_CLIENT_ID", "client-2"),
        ("OTHER_OAUTH_CLIENT_SECRET", "cs-hidden-2"),
    ]);
    for own in [
        auth_of(AuthKind::Inherit, "OTHER"),
        auth_of(AuthKind::Bearer, "OTHER"),
    ] {
        let kv = inherit_store(
            &base,
            crate::Auth::default(),
            auth_of(AuthKind::None, "JWT"),
            own.clone(),
        );
        seed_profile(&kv, &vars);
        let mut t = tab_over(&rt, &kv);
        t.open_request_tab(0, 0);
        assert_eq!(job_preset(&t).as_deref(), Some("Other"), "{:?}", own.kind);
        assert_eq!(t.live_preset(), Some(("OTHER".to_string(), None)));
        assert!(send_and_seen(&mut t, &seen).starts_with("Bearer tok-"));
        assert!(
            status(&t).ends_with("| Other preset token fetched"),
            "{}",
            status(&t)
        );
    }

    // `None` under the folder's preset: no preset, no Authorization.
    let before = calls.load(Ordering::SeqCst);
    let kv = inherit_store(
        &base,
        auth_of(AuthKind::None, "JWT"),
        auth_of(AuthKind::None, "JWT"),
        crate::Auth::default(),
    );
    let mut t = tab_over(&rt, &kv);
    t.open_request_tab(0, 0);
    assert_eq!(job_preset(&t), None);
    assert_eq!(t.live_preset(), None);
    assert_eq!(send_and_seen(&mut t, &seen), "");
    assert_eq!(calls.load(Ordering::SeqCst), before, "no token request");

    // A folder Bearer without a preset is the innermost auth: the
    // collection's preset does not reach through it.
    let mut folder = auth_of(AuthKind::Bearer, "");
    folder.bearer_token = "folder-static".into();
    let kv = inherit_store(
        &base,
        auth_of(AuthKind::None, "JWT"),
        folder,
        auth_of(AuthKind::Inherit, ""),
    );
    let mut t = tab_over(&rt, &kv);
    t.open_request_tab(0, 0);
    assert_eq!(job_preset(&t), None);
    assert_eq!(send_and_seen(&mut t, &seen), "Bearer folder-static");
}

/// The runners: the tab's folder run and `kludge http run`'s engine both
/// send the folder's preset token for an inheriting request.
#[test]
fn the_runners_send_an_inherited_preset_token() {
    let rt = net_rt();
    let (base, calls, seen) = token_and_api();
    let kv = inherit_store(
        &base,
        crate::Auth::default(),
        auth_of(AuthKind::None, "JWT"),
        auth_of(AuthKind::Inherit, ""),
    );
    let opts = crate::HeadlessRun {
        target: "api/flow".into(),
        profile: "dev".into(),
        iterations: 1,
        cwd: std::env::temp_dir(),
        ..crate::HeadlessRun::default()
    };
    let out = crate::run_headless(kv.clone(), rt.handle().clone(), &opts).unwrap();
    assert_eq!(out.tally(), (1, 0), "{}", out.text());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        seen.lock().unwrap().last().map(String::as_str),
        Some("Bearer tok-1-zz")
    );
    assert!(!out.text().contains("tok-"), "{}", out.text());

    let mut t = tab_over(&rt, &kv);
    t.start_run(crate::tree::TreeTarget::Folder(0, "flow".into()));
    assert!(settle(&mut t, |t| !t.runner.running()), "{}", status(&t));
    assert_eq!(t.runner.runs.last().unwrap().tally(), (1, 0));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the stored token reused");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|a| a == "Bearer tok-1-zz"), "{seen:?}");
}

/// The Auth tab of a request inheriting a folder's preset names it and
/// where it comes from; `f` there gets its token (the status says whose),
/// a second `f` reuses it, `o` clears; the Headers row names it too.
/// Never the token.
#[test]
fn f_on_an_inheriting_request_fetches_the_inherited_preset() {
    let rt = net_rt();
    let (base, calls, _) = token_and_api();
    let kv = inherit_store(
        &base,
        crate::Auth::default(),
        auth_of(AuthKind::None, "JWT"),
        auth_of(AuthKind::Inherit, ""),
    );
    let mut t = tab_over(&rt, &kv);
    t.open_request_tab(0, 0);
    sub_tab(&mut t, "Auth");
    assert_eq!(
        t.live_preset(),
        Some(("JWT".to_string(), Some("folder flow".to_string())))
    );
    let sc = screen(&mut t, 160, 40);
    let row = row_of(&sc, "inherits token preset");
    assert!(
        row.contains("inherits token preset JWT from folder flow"),
        "{row}"
    );
    assert!(!row.contains("token exp"), "no token yet: {row}");

    let f = |t: &mut HttpTab| {
        keys(t, "f");
        assert!(settle(t, |t| t.preset_rx.is_none()), "the fetch finished");
    };
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        status(&t).starts_with("preset JWT from folder flow: token fetched (exp in "),
        "{}",
        status(&t)
    );
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the second f reuses");
    assert!(
        status(&t).starts_with("preset JWT from folder flow: token cached (exp in "),
        "{}",
        status(&t)
    );
    let sc = screen(&mut t, 160, 40);
    let row = row_of(&sc, "inherits token preset");
    assert!(row.contains("from folder flow  token exp in "), "{row}");
    assert!(!sc.contains("tok-"), "{sc}");

    keys(&mut t, "o");
    assert!(
        status(&t).contains("cleared tokens (1 cached)"),
        "{}",
        status(&t)
    );
    f(&mut t);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "o then f fetches");
    assert!(!t.dirty, "nothing of the request changed");

    // The Headers tab's virtual row: on, and whose.
    sub_tab(&mut t, "Headers");
    let sc = screen(&mut t, 160, 40);
    let row = row_of(&sc, "Authorization");
    assert!(row.contains("[x]"), "{row}");
    assert!(row.contains("(JWT preset from folder flow)"), "{row}");
    assert!(!sc.contains("tok-"), "{sc}");
}

/// The tree's `e` text carries a folder's preset: written as a
/// `kludge:oauth_preset` line in `auth`, read back on `:w`.
#[test]
fn the_settings_text_carries_a_folder_preset() {
    let rt = net_rt();
    let (base, _, _) = token_and_api();
    let kv = inherit_store(
        &base,
        crate::Auth::default(),
        crate::Auth::default(),
        auth_of(AuthKind::Inherit, ""),
    );
    let mut t = tab_over(&rt, &kv);
    let target = crate::inherit::SettingsFor {
        col: "api".into(),
        folder: "flow".into(),
    };
    let text = "auth {\n  mode: none\n  kludge:oauth_preset: JWT\n}\n";
    t.apply_settings_text(&target, text).unwrap();
    assert_eq!(t.collections[0].folder_settings["flow"].auth.preset, "JWT");
    let back = crate::import::bruno::settings_text(&t.collections[0].folder_settings["flow"]);
    assert!(back.contains("  kludge:oauth_preset: JWT\n"), "{back}");
    // A new tab over the store sees it, and its request sends with it.
    let t2 = {
        let mut t2 = tab_over(&rt, &kv);
        t2.open_request_tab(0, 0);
        t2
    };
    assert_eq!(job_preset(&t2).as_deref(), Some("JWT"));
}
