//! The scripting pass (`docs/plans/http-scripting.md`) end to end
//! through the tab: a Bruno collection with scripts, tests, asserts,
//! request vars, path params and docs at every level; OAuth refresh on
//! send; dynamic vars; the Docs and Vars sub-tabs. Sends go to a local
//! server (`test_support::serve`, 127.0.0.1:0) - no network. The tests
//! that need `node` say so and skip when it is not on PATH.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use crossterm::event::Event;
use kludge_storage::{EnvStore, KvStore, Section};
use kludge_tab_api::{SessionCtx, Tab};

use crate::import::{blank_request, bruno, import_into_store, save_row};
use crate::runner::RowState;
use crate::test_support::{MemKv, Req, fixture, keys, net_rt, respond, screen, serve, settle};
use crate::{
    AuthKind, Collection, HttpTab, OAuthGrant, Pane, REQUEST_TABS, ResponseState, asserts, now_secs,
};

fn has_node() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "kludge-http-scripting-{tag}-{}-{}",
        std::process::id(),
        now_secs()
    ));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A store with profile `dev` (`base` = `base`) and the `bruno-scripted`
/// fixture imported (a copy, not linked); the tab on `dev`.
fn scripted_tab(rt: &tokio::runtime::Runtime, base: &str) -> (HttpTab, Arc<dyn KvStore>, EnvStore) {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let store = EnvStore::new(kv.clone());
    store.seed_defaults().unwrap();
    let mut dev = store.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "base", base);
    store.save(&dev).unwrap();
    import_into_store(&kv, &fixture("bruno-scripted"), false).unwrap();
    let mut t = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    t.apply_tree_start(kludge_config::TreeStart::Open);
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    (t, kv, store)
}

fn done(t: &HttpTab) -> Option<&crate::DoneResponse> {
    match &t.response {
        ResponseState::Done(d) => Some(d),
        _ => None,
    }
}

fn status(t: &HttpTab) -> String {
    t.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

fn profile_var(store: &EnvStore, key: &str) -> Option<String> {
    store
        .load("dev")
        .unwrap()
        .unwrap()
        .get(Section::Http, key)
        .map(|v| v.value.clone())
}

/// A user API: records each request, answers `{"token", "user"}`.
fn user_api(seen: Arc<Mutex<Vec<Req>>>) -> String {
    serve(move |r, s| {
        seen.lock().unwrap().push(r.clone());
        respond(
            s,
            200,
            "application/json",
            r#"{"token":"tok-9","user":{"id":42,"name":"Ada"}}"#,
        );
    })
}

/// Plan test 2: the fixture's `assert`, `vars:*`, `params:path`, `tests`,
/// `docs` and the folder / collection scripts all land in their fields -
/// nothing falls into the notes - and an export reads back the same.
#[test]
fn the_scripted_fixture_imports_with_nothing_in_the_notes() {
    let imp = bruno::read_folder(&fixture("bruno-scripted")).unwrap();
    assert!(imp.notes.is_empty(), "{:?}", imp.notes);
    let c = &imp.collection;
    assert!(c.pre_script.contains("\"c-pre,\""), "{}", c.pre_script);
    assert!(c.post_script.contains("c-post,"));
    assert!(c.tests.contains("collection: not a server error"));
    let users = &c.folder_settings["users"];
    assert!(users.pre_script.contains("f-pre,") && users.post_script.contains("f-post,"));
    let r = &c.requests[0];
    assert_eq!(r.name, "get user");
    assert_eq!(r.notes, "# Get a user\n\nReturns one user by id.");
    assert_eq!(r.url, "{{base}}/users/:id");
    assert_eq!(
        r.params
            .iter()
            .map(|p| (p.key.as_str(), p.value.as_str()))
            .collect::<Vec<_>>(),
        vec![(":id", "42")]
    );
    assert_eq!(
        r.vars_pre
            .iter()
            .map(|p| (p.key.as_str(), p.value.as_str()))
            .collect::<Vec<_>>(),
        vec![("greeting", "hi")]
    );
    assert_eq!(
        r.vars_post
            .iter()
            .map(|p| (p.key.as_str(), p.value.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("token", "res.body.token"),
            ("userName", "res.body.user.name")
        ]
    );
    assert_eq!(
        r.asserts,
        "res.status: eq 200\nres.body.user.name: isString\n# ~res.status: eq 500"
    );
    assert!(r.tests.contains("deliberately failing"), "{}", r.tests);
    assert!(r.pre_script.contains("r-pre,") && r.post_script.contains("r-post,"));

    // Export -> import: every one of those survives.
    let out = scratch("export").join("scripted");
    bruno::export_folder(c, &out).unwrap();
    let back = bruno::read_folder(&out).unwrap();
    assert!(back.notes.is_empty(), "{:?}", back.notes);
    let b = &back.collection.requests[0];
    assert_eq!(b.params, r.params);
    assert_eq!(b.vars_pre, r.vars_pre);
    assert_eq!(b.vars_post, r.vars_post);
    assert_eq!(b.asserts, r.asserts);
    assert_eq!(b.tests, r.tests);
    assert_eq!(b.notes, r.notes);
    assert_eq!(b.url, r.url);
    assert_eq!(back.collection.pre_script, c.pre_script);
    assert_eq!(back.collection.tests, c.tests);
    assert_eq!(back.collection.folder_settings["users"], *users);
    let text = std::fs::read_to_string(out.join("users/get user.bru")).unwrap();
    assert!(text.contains("params:path {\n  id: 42\n}"), "{text}");
    assert!(text.contains("~res.status: eq 500"), "{text}");
    let _ = std::fs::remove_dir_all(out.parent().unwrap());

    // The users-api fixture too: tests, docs and request vars land.
    let ua = bruno::read_folder(&fixture("bruno-users-api")).unwrap();
    for r in &ua.collection.requests {
        assert!(!r.notes.contains("not imported"), "{}: {}", r.name, r.notes);
    }
}

/// Plan test 2 on the wire: `:id` resolves from the path param, the
/// request var is sent, `vars:post-response` puts `res.body.token` into
/// the profile, the Bruno asserts pass and the disabled one doesn't run.
#[test]
fn path_params_request_vars_post_vars_and_asserts_on_a_send() {
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = user_api(seen.clone());
    let (mut t, _kv, store) = scripted_tab(&rt, &base);
    t.open_request_tab(0, 0);
    keys(&mut t, "s");
    assert!(settle(&mut t, |t| done(t).is_some()), "{}", status(&t));
    let req = seen.lock().unwrap()[0].clone();
    assert_eq!(req.path, "/users/42");
    assert_eq!(req.header("x-greeting"), Some("hi"));
    assert_eq!(profile_var(&store, "token").as_deref(), Some("tok-9"));
    assert_eq!(profile_var(&store, "userName").as_deref(), Some("Ada"));
    let d = done(&t).unwrap();
    let declarative: Vec<&asserts::Outcome> = d
        .checks
        .iter()
        .filter(|o| !o.line.starts_with(asserts::TEST_PREFIX))
        .collect();
    assert_eq!(declarative.len(), 2, "{:#?}", d.checks);
    assert!(declarative.iter().all(|o| o.pass), "{:#?}", d.checks);
    // The yc curl resolves the path param too.
    let job = t.live_job();
    assert!(job.state.url.ends_with("/users/42"), "{}", job.state.url);
    assert!(job.state.params.is_empty());
}

/// Plan test 3: collection pre -> folder pre -> request pre -> request ->
/// request post -> folder post -> collection post, recorded by scripts
/// appending to a var; the tests blocks' results show beside the asserts
/// (the Assert sub-tab) and in the runner's report.
#[test]
fn scripts_run_in_brunos_order_and_tests_report() {
    if !has_node() {
        eprintln!("skipped: `node` is not on PATH (Bruno scripts run under node)");
        return;
    }
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = user_api(seen.clone());
    let (mut t, _kv, store) = scripted_tab(&rt, &base);
    t.open_request_tab(0, 0);
    keys(&mut t, "s");
    assert!(settle(&mut t, |t| done(t).is_some()), "{}", status(&t));
    let req = seen.lock().unwrap()[0].clone();
    assert_eq!(
        req.header("x-order"),
        Some("c-pre,f-pre,r-pre,"),
        "the request goes after every pre script: {:?}",
        t.script_logs.pre.stderr
    );
    assert_eq!(
        profile_var(&store, "order").as_deref(),
        Some("c-pre,f-pre,r-pre,r-post,f-post,c-post,"),
        "{}",
        t.script_logs.post.stderr
    );
    let d = done(&t).unwrap();
    let tests: Vec<(&str, bool, &str)> = d
        .checks
        .iter()
        .filter_map(|o| {
            o.line
                .strip_prefix(asserts::TEST_PREFIX)
                .map(|n| (n, o.pass, o.detail.as_str()))
        })
        .collect();
    assert_eq!(
        tests,
        vec![
            ("token is a string", true, ""),
            ("deliberately failing", false, "expected 200 to equal 201"),
            ("collection: not a server error", true, ""),
        ]
    );
    assert!(status(&t).contains("checks 4/5"), "{}", status(&t));
    // The Assert sub-tab lists them under the checks.
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Assert").unwrap();
    let sc = screen(&mut t, 160, 40);
    assert!(sc.contains("script tests"), "{sc}");
    assert!(
        sc.contains("deliberately failing") && sc.contains("expected 200 to equal 201"),
        "{sc}"
    );

    // The runner: the same failures in its report.
    t.start_run(crate::tree::TreeTarget::Collection(0));
    assert!(settle(&mut t, |t| !t.runner.running()), "{}", status(&t));
    let report = t.runner.runs.last().unwrap();
    assert_eq!(report.rows[0].state, RowState::Fail);
    assert!(
        report.rows[0]
            .checks
            .iter()
            .any(|c| c.line == "test: deliberately failing" && !c.pass)
    );
}

/// `bru.setNextRequest` jumps in a run; `null` ends it.
#[test]
fn set_next_request_steers_the_runner() {
    if !has_node() {
        eprintln!("skipped: `node` is not on PATH (Bruno scripts run under node)");
        return;
    }
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = user_api(seen.clone());
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut c = Collection {
        name: "flow".into(),
        ..Collection::default()
    };
    for (n, post) in [
        ("first", "bru.setNextRequest('third');"),
        ("second", ""),
        ("third", "bru.setNextRequest(null);"),
        ("fourth", ""),
    ] {
        let mut r = blank_request(n, "GET");
        r.url = format!("{base}/{n}");
        r.post_script = post.into();
        c.requests.push(r);
    }
    save_row(&*kv, &c).unwrap();
    let mut t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
    t.start_run(crate::tree::TreeTarget::Collection(0));
    assert!(settle(&mut t, |t| !t.runner.running()), "{}", status(&t));
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.path.clone())
        .collect();
    assert_eq!(paths, vec!["/first", "/third"]);
}

/// Plan test 4 through the tab: an expired token with a refresh token ->
/// one refresh call, then the request with the new token; the tokens land
/// on the request; the status says so.
#[test]
fn an_expired_oauth_token_refreshes_before_the_send() {
    let rt = net_rt();
    let calls = Arc::new(AtomicUsize::new(0));
    let auth_seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let (c2, a2) = (calls.clone(), auth_seen.clone());
    let base = serve(move |r, s| {
        if r.path == "/token" {
            let n = c2.fetch_add(1, Ordering::SeqCst) + 1;
            assert!(r.body.contains("grant_type=refresh_token"), "{}", r.body);
            assert!(r.body.contains("refresh_token=r-old"), "{}", r.body);
            let body = format!(
                r#"{{"access_token":"fresh-{n}","refresh_token":"r-new","expires_in":3600}}"#
            );
            respond(s, 200, "application/json", &body);
        } else {
            a2.lock()
                .unwrap()
                .push(r.header("authorization").map(str::to_string));
            respond(s, 200, "application/json", "{}");
        }
    });
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut c = Collection {
        name: "api".into(),
        ..Collection::default()
    };
    let mut r = blank_request("me", "GET");
    r.url = format!("{base}/me");
    r.auth.kind = AuthKind::OAuth2;
    r.auth.oauth.grant = OAuthGrant::AuthorizationCode;
    r.auth.oauth.token_url = format!("{base}/token");
    r.auth.oauth.client_id = "tab-refresh".into();
    r.auth.oauth.access_token = "stale".into();
    r.auth.oauth.refresh_token = "r-old".into();
    r.auth.oauth.expires_at = now_secs() - 1;
    c.requests.push(r);
    save_row(&*kv, &c).unwrap();
    let mut t = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    t.open_request_tab(0, 0);
    keys(&mut t, "s");
    assert!(settle(&mut t, |t| done(t).is_some()), "{}", status(&t));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        auth_seen.lock().unwrap().as_slice(),
        &[Some("Bearer fresh-1".to_string())]
    );
    assert!(status(&t).contains("token refreshed"), "{}", status(&t));
    assert_eq!(t.auth.oauth.access_token, "fresh-1");
    assert_eq!(t.auth.oauth.refresh_token, "r-new");
    assert!(
        !t.dirty,
        "a clean tab stays clean: the saved request has them"
    );
    let stored = crate::load_collections(&*kv);
    assert_eq!(stored[0].requests[0].auth.oauth.access_token, "fresh-1");
    // A second send: the token is fresh, no refresh.
    keys(&mut t, "s");
    assert!(settle(&mut t, |_| auth_seen.lock().unwrap().len() == 2));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// Plan test 4: the `refresh_token` grant is in the auth form, and its
/// refresh token can be typed.
#[test]
fn the_refresh_token_grant_is_in_the_auth_form() {
    let rt = net_rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = crate::test_support::tab_with_requests(&rt, kv, 1);
    t.open_request_tab(0, 0);
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Auth").unwrap();
    t.auth.kind = AuthKind::OAuth2;
    t.auth_cursor = 0;
    for _ in 0..3 {
        keys(&mut t, "\n");
    }
    assert_eq!(t.auth.oauth.grant, OAuthGrant::RefreshToken);
    let sc = screen(&mut t, 160, 40);
    assert!(
        sc.contains("Refresh token") && sc.contains("Token URL"),
        "{sc}"
    );
    // The refresh token is the last field; `e` edits it for this grant.
    keys(&mut t, "G");
    keys(&mut t, "e");
    assert_eq!(
        t.edit_target,
        Some(crate::EditTarget::OAuth(crate::OAuthField::RefreshToken))
    );
    keys(&mut t, "rt-1\n");
    assert_eq!(t.auth.oauth.refresh_token, "rt-1");
}

/// Plan test 5 on the wire: two sends get different `{{$uuid}}`s;
/// `{{$randomInt(1,6)}}` stays in range.
#[test]
fn two_sends_get_different_uuids() {
    let rt = net_rt();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = user_api(seen.clone());
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut c = Collection {
        name: "api".into(),
        ..Collection::default()
    };
    let mut r = blank_request("dyn", "GET");
    r.url = format!("{base}/roll/{{{{$randomInt(1,6)}}}}");
    r.headers = vec![crate::import::kv("X-Id", "{{$uuid}}", true)];
    c.requests.push(r);
    save_row(&*kv, &c).unwrap();
    let mut t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
    t.open_request_tab(0, 0);
    for n in 1..=2 {
        keys(&mut t, "s");
        assert!(settle(&mut t, |_| seen.lock().unwrap().len() == n));
        assert!(settle(&mut t, |t| done(t).is_some()));
    }
    let seen = seen.lock().unwrap();
    let ids: Vec<&str> = seen.iter().map(|r| r.header("x-id").unwrap()).collect();
    assert_eq!(ids[0].len(), 36);
    assert_ne!(ids[0], ids[1]);
    for r in seen.iter() {
        let n: u32 = r.path.trim_start_matches("/roll/").parse().unwrap();
        assert!((1..=6).contains(&n), "{}", r.path);
    }
    assert_eq!(
        t.url,
        format!("{base}/roll/{{{{$randomInt(1,6)}}}}"),
        "the request keeps the var"
    );
}

/// The measurement: a send with no scripts, end to end through `execute`
/// against a loopback server (median of 200), and what this pass added to
/// that path on its own (`dynvars::expand_send`, `resolve_path_params`,
/// the empty script groups, the OAuth check):
/// `cargo test -p kludge-tab-http probe_send_without_scripts -- --ignored --nocapture`.
#[test]
#[ignore]
fn probe_send_without_scripts() {
    let rt = net_rt();
    let base = serve(|_, s| respond(s, 200, "application/json", r#"{"ok":true}"#));
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut c = Collection {
        name: "api".into(),
        ..Collection::default()
    };
    let mut r = blank_request("plain", "GET");
    r.url = format!("{base}/plain");
    r.headers = vec![crate::import::kv("Accept", "application/json", true)];
    r.params = vec![crate::import::kv("page", "1", true)];
    c.requests.push(r.clone());
    save_row(&*kv, &c).unwrap();
    let t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
    let job = t.job_for(Some(0), &r);
    assert!(job.pre.is_empty() && job.post.is_empty());
    let n = 200;
    // Warm the client cache and the connection path.
    for _ in 0..10 {
        rt.block_on(crate::execute(job.clone(), None));
    }
    let mut times: Vec<std::time::Duration> = (0..n)
        .map(|_| {
            let j = job.clone();
            let t0 = std::time::Instant::now();
            let msg = rt.block_on(crate::execute(j, None));
            assert!(matches!(msg, crate::SendMsg::Done { .. }));
            t0.elapsed()
        })
        .collect();
    times.sort();
    let m = 20_000;
    let t0 = std::time::Instant::now();
    for _ in 0..m {
        let mut j = job.clone();
        crate::dynvars::expand_send(&mut j.state, &mut j.env_vars);
        std::hint::black_box(crate::resolve_path_params(&r.url, &r.params));
        std::hint::black_box(crate::scripts::groups(&j.pre));
        std::hint::black_box(crate::oauth::needs_token(&j.state.auth.oauth, 0));
    }
    let with_clone = t0.elapsed() / m;
    let t0 = std::time::Instant::now();
    for _ in 0..m {
        std::hint::black_box(job.clone());
    }
    let clone_only = t0.elapsed() / m;
    println!(
        "probe send without scripts: median {:?}  p90 {:?}  (n={n}, loopback)\n\
         added steps alone: {:?} per send",
        times[n / 2],
        times[n * 9 / 10],
        with_clone.saturating_sub(clone_only)
    );
}

/// Plan test 6: the Docs sub-tab draws the notes, `e` edits them in the
/// vim buffer, and the export writes them back as `docs`; the Vars
/// sub-tab edits the request vars as `.bru` blocks.
#[test]
fn the_docs_and_vars_subtabs_render_and_edit() {
    let rt = net_rt();
    let (mut t, kv, _store) = scripted_tab(&rt, "http://127.0.0.1:9");
    t.open_request_tab(0, 0);
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Docs").unwrap();
    let sc = screen(&mut t, 160, 40);
    assert!(
        sc.contains("# Get a user") && sc.contains("Returns one user by id."),
        "{sc}"
    );
    keys(&mut t, "e");
    assert!(t.body_edit.is_some(), "e opens the buffer");
    keys(&mut t, "Go");
    t.handle_event(&Event::Paste("Needs a token.".into()));
    keys(&mut t, "\x1b:wq\n");
    assert!(t.body_edit.is_none());
    assert!(t.notes.ends_with("Needs a token."), "{}", t.notes);
    assert!(t.dirty);

    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Vars").unwrap();
    let sc = screen(&mut t, 160, 40);
    assert!(
        sc.contains("vars:post-response") && sc.contains("res.body.token"),
        "{sc}"
    );
    keys(&mut t, "e");
    let text = t.body_edit.as_ref().unwrap().buffer.text();
    assert!(
        text.starts_with("vars:pre-request {\n  greeting: hi\n}"),
        "{text}"
    );
    keys(&mut t, "jo");
    t.handle_event(&Event::Paste("extra: 1".into()));
    keys(&mut t, "\x1b:wq\n");
    assert_eq!(t.vars_pre.len(), 2, "{:?}", t.vars_pre);
    assert_eq!(t.vars_pre[1].key, "extra");
    // A block that isn't a vars block is refused, the buffer stays open.
    keys(&mut t, "e");
    keys(&mut t, "Go");
    t.handle_event(&Event::Paste("headers {\n  a: b\n}".into()));
    keys(&mut t, "\x1b:w\n");
    assert!(t.body_edit.is_some());
    assert!(status(&t).contains("vars not applied"), "{}", status(&t));
    keys(&mut t, ":q!\n");

    t.save_current();
    let c = crate::load_collections(&*kv).remove(0);
    assert!(c.requests[0].notes.ends_with("Needs a token."));
    assert_eq!(c.requests[0].vars_pre.len(), 2);
    let out = scratch("docs").join("scripted");
    bruno::export_folder(&c, &out).unwrap();
    let text = std::fs::read_to_string(out.join("users/get user.bru")).unwrap();
    assert!(
        text.contains("docs {\n  # Get a user\n\n  Returns one user by id."),
        "{text}"
    );
    assert!(text.contains("  Needs a token.\n}"), "{text}");
    let back = bruno::read_folder(&out).unwrap();
    assert_eq!(back.collection.requests[0].notes, c.requests[0].notes);
    let _ = std::fs::remove_dir_all(out.parent().unwrap());
}
