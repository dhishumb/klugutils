//! Pass 3 of the HTTP-maturity plan, end to end through the tab: cURL
//! both ways, inheritance on the wire, the runner, `x` extract, the
//! filter / examples / diff, streaming, `_timeout_ms`, the Assert
//! sub-tab and the tree's settings editor. Sends go to a local server
//! (`test_support::serve`, 127.0.0.1:0) - no network.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crossterm::event::Event;
use kludge_storage::{EnvStore, KvStore, Section};
use kludge_tab_api::{SessionCtx, Tab};

use crate::import::{blank_request, kv, save_row};
use crate::inherit::FolderSettings;
use crate::runner::RowState;
use crate::test_support::{MemClip, MemKv, Req, keys, net_rt, respond, screen, serve, settle};
use crate::{
    Auth, AuthKind, BodyKind, Collection, EditTarget, HttpTab, Pane, REQUEST_TABS, ResponseState,
    SavedRequest,
};

struct Setup {
    t: HttpTab,
    clip: MemClip,
    store: EnvStore,
    kv: Arc<dyn KvStore>,
}

/// A tab on profile `dev` (http `base` = the server, plus `extra`) over a
/// collection `api` that `build` fills.
fn setup(
    rt: &tokio::runtime::Runtime,
    base: &str,
    extra: &[(&str, &str)],
    build: impl FnOnce(&mut Collection),
) -> Setup {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let store = EnvStore::new(kv.clone());
    store.seed_defaults().unwrap();
    let mut dev = store.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "base", base);
    for (k, v) in extra {
        dev.set(Section::Http, k, v);
    }
    store.save(&dev).unwrap();
    let mut c = Collection {
        name: "api".into(),
        ..Collection::default()
    };
    build(&mut c);
    c.normalize();
    save_row(&*kv, &c).unwrap();
    let mut t = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    t.apply_tree_start(kludge_config::TreeStart::Open);
    let clip = MemClip::default();
    t.set_clip(Box::new(clip.clone()));
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    Setup { t, clip, store, kv }
}

fn get(name: &str, folder: &str, url: &str) -> SavedRequest {
    let mut r = blank_request(name, "GET");
    r.folder = folder.into();
    r.url = url.into();
    r
}

fn req_index(t: &HttpTab, name: &str) -> usize {
    t.collections[0]
        .requests
        .iter()
        .position(|r| r.name == name)
        .unwrap()
}

fn open(t: &mut HttpTab, name: &str) {
    let i = req_index(t, name);
    t.open_request_tab(0, i);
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

fn echo(r: Req, s: &mut std::net::TcpStream) {
    let body = serde_json::json!({
        "path": r.path,
        "auth": r.header("authorization"),
        "team": r.header("x-team"),
        "folder": r.header("x-folder"),
        "body": r.body,
    });
    respond(s, 200, "application/json", &body.to_string());
}

/// Plan: "cURL round-trip" - `yc` copies what a send would put on the
/// wire (vars and secrets resolved, inherited auth); a `curl` pasted into
/// the URL field fills the request; `kludge http import --curl`'s file
/// becomes a request in the `curl` collection.
#[test]
fn curl_both_ways() {
    let rt = net_rt();
    let mut s = setup(
        &rt,
        "https://api.example.invalid",
        &[("API_TOKEN", "s3cret")],
        |c| {
            c.auth = Auth {
                kind: AuthKind::Bearer,
                bearer_token: "{{API_TOKEN}}".into(),
                ..Auth::default()
            };
            let mut r = get("list", "", "{{base}}/users");
            r.auth.kind = AuthKind::Inherit;
            r.params = vec![kv("page", "2", true)];
            r.headers = vec![kv("Accept", "application/json", true)];
            c.requests.push(r);
        },
    );
    let t = &mut s.t;
    open(t, "list");
    // Not in the Collections tree, where `y` yanks the request.
    t.focused = Pane::Request;
    keys(t, "yc");
    let cmd = s.clip.0.lock().unwrap().clone();
    assert!(
        cmd.starts_with("curl 'https://api.example.invalid/users?page=2'"),
        "{cmd}"
    );
    assert!(cmd.contains("-H 'Authorization: Bearer s3cret'"), "{cmd}");
    assert!(cmd.contains("-H 'Accept: application/json'"), "{cmd}");
    assert!(status(t).contains("as curl"), "{}", status(t));
    let back = crate::parse_curl(&cmd).unwrap();
    assert_eq!(back.url, "https://api.example.invalid/users");
    assert_eq!(back.params[0].value, "2");

    // Paste a curl command into the URL field.
    t.focused = Pane::Url;
    t.start_edit(EditTarget::Url);
    t.handle_event(&Event::Paste(
        "curl -X PUT 'https://x.invalid/items/7?force=1' \\\n  -H 'X-A: b' --json '{\"n\":1}'"
            .into(),
    ));
    assert!(t.edit_target.is_none(), "the paste ends the edit");
    assert_eq!(crate::METHODS[t.method_idx], "PUT");
    assert_eq!(t.url, "https://x.invalid/items/7");
    assert_eq!(
        (t.params[0].key.as_str(), t.params[0].value.as_str()),
        ("force", "1")
    );
    assert!(t.headers.iter().any(|h| h.key == "X-A" && h.value == "b"));
    assert_eq!(
        (t.body_kind, t.body.as_str()),
        (BodyKind::Json, "{\"n\":1}")
    );
    assert!(t.dirty);
    // A plain URL paste is still a URL.
    t.start_edit(EditTarget::Url);
    t.handle_event(&Event::Paste("/more".into()));
    assert_eq!(t.url, "https://x.invalid/items/7/more");
    // A single-line field keeps only a paste's first line.
    t.handle_event(&Event::Paste("?q=1\nsecond line".into()));
    assert_eq!(t.url, "https://x.invalid/items/7/more?q=1");

    // `kludge http import --curl` writes the command to a file and imports it.
    let dir = crate::import::scratch_dir("curl-import");
    let f = dir.join("req.curl");
    std::fs::write(&f, "curl -X POST https://x.invalid/v1/login -d 'u=a'").unwrap();
    let rep = crate::import::import_into_store(&s.kv, &f, false).unwrap();
    assert_eq!((rep.collection.as_str(), rep.requests), ("curl", 1));
    crate::import::import_into_store(&s.kv, &f, false).unwrap();
    let cols = crate::load_collections(&*s.kv);
    let c = cols.iter().find(|c| c.name == "curl").unwrap();
    let names: Vec<&str> = c.requests.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["POST /v1/login", "POST /v1/login (2)"]);
    assert_eq!(c.requests[0].body, "u=a");
}

/// Plan: "inherited auth reaches the sent request" - and the folder's
/// headers, and the request pane shows both dimmed `(from <folder>)`.
#[test]
fn inherited_auth_and_headers_reach_the_wire() {
    let rt = net_rt();
    let base = serve(echo);
    let mut s = setup(&rt, &base, &[], |c| {
        c.auth = Auth {
            kind: AuthKind::Bearer,
            bearer_token: "{{tok}}".into(),
            ..Auth::default()
        };
        c.vars = vec![kv("tok", "abc", true)];
        c.headers = vec![kv("X-Team", "core", true)];
        c.folder_settings.insert(
            "users".into(),
            FolderSettings {
                headers: vec![kv("X-Folder", "{{where}}", true)],
                vars: vec![kv("where", "users-folder", true)],
                ..FolderSettings::default()
            },
        );
        let mut r = get("echo", "users", "{{base}}/echo");
        r.auth.kind = AuthKind::Inherit;
        c.requests.push(r);
        let mut own = get("own", "users", "{{base}}/own");
        own.auth.kind = AuthKind::None;
        own.headers = vec![kv("X-Team", "mine", true)];
        c.requests.push(own);
    });
    let t = &mut s.t;
    open(t, "echo");
    keys(t, "s");
    assert!(settle(t, |t| done(t).is_some()), "{}", status(t));
    let body: serde_json::Value = serde_json::from_str(&done(t).unwrap().body).unwrap();
    assert_eq!(body["auth"], "Bearer abc");
    assert_eq!(body["team"], "core");
    assert_eq!(body["folder"], "users-folder");

    // Drawn dimmed with where it comes from.
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Headers").unwrap();
    let sc = screen(t, 160, 40);
    assert!(sc.contains("X-Team") && sc.contains("(from api)"), "{sc}");
    assert!(sc.contains("(from users)"), "{sc}");
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Auth").unwrap();
    let sc = screen(t, 160, 40);
    assert!(sc.contains("Bearer (from api)"), "{sc}");

    // A request's own header and auth win.
    open(t, "own");
    keys(t, "s");
    assert!(settle(t, |t| done(t).is_some_and(|d| d.url.ends_with("/own"))));
    let body: serde_json::Value = serde_json::from_str(&done(t).unwrap().body).unwrap();
    assert_eq!(body["auth"], serde_json::Value::Null);
    assert_eq!(body["team"], "mine");
    assert_eq!(body["folder"], "users-folder");
}

/// Plan: "a 3-request folder run yields a pass/fail table" - in tree
/// order, off the render path, with the total time; `H` / `L` walk runs.
#[test]
fn a_three_request_folder_run_yields_a_pass_fail_table() {
    let rt = net_rt();
    let base = serve(|r, s| match r.path.as_str() {
        "/a" => respond(s, 200, "application/json", r#"{"id":1}"#),
        "/b" => respond(s, 500, "application/json", r#"{"error":"boom"}"#),
        _ => respond(s, 200, "application/json", r#"{"id":3}"#),
    });
    let mut s = setup(&rt, &base, &[], |c| {
        c.folders = vec!["flow".into()];
        for (n, p) in [("step a", "/a"), ("step b", "/b"), ("step c", "/c")] {
            let mut r = get(n, "flow", &format!("{{{{base}}}}{p}"));
            r.asserts = "status == 200\nbody.id exists".into();
            c.requests.push(r);
        }
        c.requests.push(get("outside", "", "{{base}}/x"));
    });
    let t = &mut s.t;
    // The folder row, Enter, then y.
    keys(t, "j");
    assert!(matches!(
        t.cursor_row(),
        Some(crate::SidebarRow::Folder { .. })
    ));
    keys(t, "\n");
    assert!(matches!(t.prompt, Some(crate::Prompt::Run(_))));
    assert!(screen(t, 160, 40).contains("3 request(s) in api/flow"));
    keys(t, "y");
    assert!(t.runner.view.is_some() && t.captures_input());
    assert!(settle(t, |t| !t.runner.running()), "{}", status(t));
    let report = t.runner.runs.last().unwrap();
    let got: Vec<(&str, RowState, Option<u16>)> = report
        .rows
        .iter()
        .map(|r| (r.name.as_str(), r.state, r.status))
        .collect();
    assert_eq!(
        got,
        vec![
            ("step a", RowState::Pass, Some(200)),
            ("step b", RowState::Fail, Some(500)),
            ("step c", RowState::Pass, Some(200)),
        ]
    );
    assert!(report.total_ms.is_some());
    assert_eq!(report.tally(), (2, 1));
    let sc = screen(t, 160, 40);
    assert!(
        sc.contains("run api/flow | 3 request(s) | 2 passed 1 failed | total"),
        "{sc}"
    );
    assert!(sc.contains("PASS") && sc.contains("FAIL"), "{sc}");
    assert!(sc.contains("x status == 200  got 500"), "{sc}");
    assert!(status(t).contains("2 passed, 1 failed"), "{}", status(t));

    // A second run is kept beside the first.
    keys(t, "q");
    assert!(t.runner.view.is_none());
    keys(t, "\ny");
    assert!(settle(t, |t| !t.runner.running()));
    assert_eq!(t.runner.runs.len(), 2);
    keys(t, "H");
    assert_eq!(t.runner.view.as_ref().unwrap().run, 0);
    // Enter opens the step's request.
    keys(t, "j\n");
    assert!(t.runner.view.is_none());
    assert_eq!(t.url, "{{base}}/b");
    // gr reopens the latest.
    keys(t, "gr");
    assert_eq!(t.runner.view.as_ref().unwrap().run, 1);
}

/// `Esc` cancels a run in flight: the rest are skipped.
#[test]
fn esc_cancels_a_run() {
    let rt = net_rt();
    let base = serve(|_, s| {
        std::thread::sleep(Duration::from_millis(400));
        respond(s, 200, "text/plain", "ok");
    });
    let mut s = setup(&rt, &base, &[], |c| {
        for n in ["one", "two", "three"] {
            c.requests.push(get(n, "", "{{base}}/slow"));
        }
    });
    let t = &mut s.t;
    keys(t, "\ny");
    assert!(settle(t, |t| t
        .runner
        .runs
        .last()
        .is_some_and(|r| r.rows[0].state == RowState::Running)));
    keys(t, "\x1b");
    assert!(!t.runner.running());
    let r = t.runner.runs.last().unwrap();
    assert!(r.cancelled && r.rows.iter().all(|r| r.state == RowState::Skipped));
    assert!(screen(t, 160, 40).contains("cancelled at"));
}

/// Plan: "`x` extracts into a var" - the JSON value on the cursor line
/// goes into the profile's http part (asked: key, value, part).
#[test]
fn x_extracts_a_json_value_into_a_profile_var() {
    let rt = net_rt();
    let mut s = setup(&rt, "https://x.invalid", &[], |c| {
        c.requests.push(get("login", "", "{{base}}/login"));
    });
    let t = &mut s.t;
    open(t, "login");
    t.focused = Pane::Response;
    t.show_response(
        200,
        vec![("content-type".into(), "application/json".into())],
        r#"{"session":"abc123","user":{"id":7}}"#,
    );
    keys(t, "jx");
    let f = t.resp_form.as_ref().expect("the extract form");
    assert_eq!(
        (f.value(0), f.value(1), f.value(2)),
        ("session", "abc123", "http")
    );
    assert!(screen(t, 140, 40).contains("extract into profile dev"));
    keys(t, "\n");
    assert!(t.resp_form.is_none(), "{}", status(t));
    let dev = s.store.load("dev").unwrap().unwrap();
    assert_eq!(dev.get(Section::Http, "session").unwrap().value, "abc123");
    assert_eq!(t.resolve_vars("{{session}}"), "abc123");
    // A whole object, into the env part under another key.
    keys(t, "jx");
    let f = t.resp_form.as_mut().unwrap();
    assert_eq!((f.value(0), f.value(1)), ("user", r#"{"id":7}"#));
    keys(t, "\t\t\x08\x08\x08\x08env\n");
    assert!(t.resp_form.is_none(), "{}", status(t));
    let dev = s.store.load("dev").unwrap().unwrap();
    assert_eq!(dev.get(Section::Env, "user").unwrap().value, r#"{"id":7}"#);
    // Not a JSON body: `x` is the close-tab key again.
    t.show_response(
        200,
        vec![("content-type".into(), "text/plain".into())],
        "hi",
    );
    keys(t, "x");
    assert!(t.resp_form.is_none());
}

/// The `.` filter narrows the pretty view (order kept); `e` saves the
/// response as an example on the request; `D` diffs a later response
/// against it (windowed, off the key path).
#[test]
fn filter_examples_and_diff() {
    let rt = net_rt();
    let mut s = setup(&rt, "https://x.invalid", &[], |c| {
        c.requests.push(get("list", "", "{{base}}/list"));
    });
    let t = &mut s.t;
    open(t, "list");
    t.focused = Pane::Response;
    let json = vec![("content-type".to_string(), "application/json".to_string())];
    t.show_response(
        200,
        json.clone(),
        r#"{"z":0,"items":[{"id":1,"b":2,"a":3},{"id":2}]}"#,
    );
    keys(t, ".");
    assert_eq!(t.resp_view.filter_input.as_deref(), Some("."));
    keys(t, "items[0]\n");
    assert!(settle(t, |t| t
        .resp_view
        .filter
        .as_ref()
        .is_some_and(|f| f.doc.is_some())));
    let doc = t.resp_doc().unwrap();
    assert_eq!(
        doc.text, "{\n  \"id\": 1,\n  \"b\": 2,\n  \"a\": 3\n}",
        "the source order"
    );
    assert!(screen(t, 140, 40).contains("filter .items[0]"));
    keys(t, "\x1b");
    assert!(t.resp_view.filter.is_none());
    assert!(t.resp_doc().unwrap().text.contains("\"z\": 0"));
    keys(t, ".nope\n");
    assert!(settle(t, |t| t.resp_view.filter.is_none()
        && status(t).contains("no such value")));

    // `+`: an example on the saved request (`e` is a motion now).
    keys(t, "+");
    assert_eq!(t.resp_form.as_ref().unwrap().value(0), "200 example 1");
    keys(t, "\n");
    let stored = crate::load_collections(&*s.kv);
    assert_eq!(stored[0].requests[0].examples.len(), 1);
    assert_eq!(stored[0].requests[0].examples[0].status, 200);

    // A later response, diffed.
    t.show_response(
        200,
        json,
        r#"{"z":0,"items":[{"id":1,"b":5,"a":3},{"id":2},{"id":3}]}"#,
    );
    // `D`: the picker (the example; no history here), Enter diffs.
    keys(t, "D");
    assert!(t.captures_input());
    assert!(screen(t, 140, 40).contains("example  200 example 1  200"));
    keys(t, "\n");
    assert!(settle(t, |t| t
        .resp_view
        .diff
        .as_ref()
        .is_some_and(|d| d.doc.is_some())));
    let d = t.resp_view.diff.as_ref().unwrap().doc.clone().unwrap();
    assert!(
        d.added >= 2 && d.removed >= 1,
        "+{} -{}",
        d.added,
        d.removed
    );
    assert!(d.rows.iter().any(|r| r.1.contains("\"b\": 5")));
    let sc = screen(t, 140, 40);
    assert!(sc.contains("diff: example 200 example 1 200 (1/1)"), "{sc}");
    assert!(sc.contains("+      \"b\": 5,"), "{sc}");
    let built = t.resp_view.diff.as_ref().unwrap().built.get();
    assert!(built <= t.resp_view.diff.as_ref().unwrap().height);
    keys(t, "q");
    assert!(t.resp_view.diff.is_none());
}

/// The process-wide generations a poll of the HTTP tab reloads on (the
/// profiles, the collections, the OAuth tokens): every test in this
/// binary that writes one bumps it.
fn foreign_generations() -> (u64, u64, u64) {
    (
        kludge_storage::env_generation(),
        crate::import::collections_generation(),
        crate::oauth::tokens_generation(),
    )
}

/// No reload is due or in flight on `t` from those generations: a poll
/// now can only redraw for the tab's own work.
fn foreign_quiet(t: &HttpTab) -> bool {
    let (env, collections, tokens) = foreign_generations();
    t.env_rx.is_none()
        && !t.env_reload_wanted
        && t.env_gen == env
        && !t.tree.loading
        && !t.tree.reload_wanted
        && t.tree.generation == collections
        && t.preset_gen == tokens
}

/// Plan: "SSE fixture renders incrementally" - each event is on screen
/// before the next is sent; the counter runs; `Esc` stops it.
#[test]
fn sse_renders_incrementally_and_esc_stops() {
    let rt = net_rt();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go = Arc::new(Mutex::new(go_rx));
    let base = serve(move |_, s| {
        use std::io::Write;
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n"
        );
        let _ = s.write_all(b"data: one\n\n");
        let _ = s.flush();
        let rx = go.lock().unwrap();
        let _ = rx.recv_timeout(Duration::from_secs(10));
        let _ = s.write_all(b"data: two\n\n");
        let _ = s.flush();
        // Never ends by itself: Esc stops it.
        let _ = rx.recv_timeout(Duration::from_secs(10));
    });
    let mut s = setup(&rt, &base, &[("_timeout_ms", "500")], |c| {
        c.requests.push(get("events", "", "{{base}}/events"));
    });
    let t = &mut s.t;
    open(t, "events");
    t.live_conn().client().unwrap();
    keys(t, "s");
    let text = |t: &HttpTab| t.resp_doc().map(|d| d.text.clone()).unwrap_or_default();
    assert!(
        settle(t, |t| text(t).contains("data: one")),
        "{}",
        status(t)
    );
    assert!(matches!(t.response, ResponseState::Streaming(_)));
    let sc = screen(t, 140, 40);
    assert!(
        sc.contains("streaming 200") && sc.contains("Esc stops"),
        "{sc}"
    );
    assert!(
        sc.contains("data: one") && !sc.contains("data: two"),
        "{sc}"
    );
    // Past the 500 ms timeout: an event stream has no body deadline.
    std::thread::sleep(Duration::from_millis(700));
    go_tx.send(()).unwrap();
    assert!(settle(t, |t| text(t).contains("data: two")));
    let ResponseState::Streaming(st) = &t.response else {
        panic!("still streaming");
    };
    assert_eq!(st.events, 2);
    assert!(screen(t, 140, 40).contains("2 event(s)"));
    // The counter asks for redraws while it streams, and nothing else
    // here does. Other tests in this binary bump the process-wide
    // profile / collection / token generations whenever they like, and
    // this tab answers each with a reload and a redraw - so a poll only
    // counts when none of that was due or in flight across it
    // (`foreign_quiet`, the generations unmoved). Such a poll redraws
    // only on a counter tick; the counter's own ticks (seen as `ticked`
    // moving) are a full `TICK` apart. No count here depends on what
    // other tests write or on how loaded the machine is.
    let ticked = |t: &HttpTab| match &t.response {
        ResponseState::Streaming(s) => s.ticked,
        _ => panic!("still streaming"),
    };
    let t0 = Instant::now();
    let mut counter = 0;
    while t0.elapsed() < Duration::from_millis(600) {
        let quiet = foreign_quiet(t);
        let gens = foreign_generations();
        let before = ticked(t);
        let redraw = t.poll();
        let fired = ticked(t) != before;
        assert!(!fired || redraw, "a counter tick redraws");
        // Never every poll: a tick is a full period after the last one.
        assert!(
            !fired || ticked(t).duration_since(before) >= crate::stream::TICK,
            "the counter ticked {:?} after the last tick",
            ticked(t).duration_since(before)
        );
        counter += usize::from(fired);
        if quiet && foreign_generations() == gens {
            assert!(
                !redraw || fired,
                "a redraw with no counter tick and nothing foreign due"
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // 600 ms of polling spans more than one 250 ms period.
    assert!(counter >= 1, "the counter never ticked");
    // Esc from the request pane stops it; what arrived stays.
    t.focused = Pane::Request;
    keys(t, "\x1b");
    let d = done(t).expect("stopped into a response");
    assert!(d.stopped && d.body.contains("data: two"));
    assert!(t.send_rx.is_none());
    assert!(screen(t, 140, 40).contains("stopped"));
    let _ = go_tx.send(());
}

/// A chunked body that is still arriving after `STREAM_AFTER` streams
/// too; when it ends, a JSON body comes back pretty-printed.
///
/// Deterministic under load. The worker flips to streaming only when a
/// chunk lands `STREAM_AFTER` after *it* read the head - a moment the
/// server can't see, so a server that just waited for the test's signal
/// would deadlock, and one that slept could still be read in one go by a
/// starved worker. So the server trickles JSON whitespace (one byte per
/// 50 ms) until the test has *observed* `Streaming` and says so on `go`,
/// and only then sends the rest: the test can't miss the streaming state
/// however late it polls, and the worker can't miss its threshold however
/// late it reads.
#[test]
fn a_slow_chunked_body_streams_then_lays_out() {
    let rt = net_rt();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go = Arc::new(Mutex::new(go_rx));
    let base = serve(move |_, s| {
        use std::io::Write;
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n"
        );
        let chunk = |s: &mut std::net::TcpStream, part: &str| {
            let _ = write!(s, "{:x}\r\n{part}\r\n", part.len());
            let _ = s.flush();
        };
        chunk(s, "{\"a\":");
        let rx = go.lock().unwrap();
        // Bounded only so a broken test can't leave the thread spinning.
        let give_up = Instant::now() + Duration::from_secs(60);
        while rx.recv_timeout(Duration::from_millis(50)).is_err() && Instant::now() < give_up {
            chunk(s, " ");
        }
        chunk(s, "[1,2,");
        chunk(s, "3]}");
        let _ = s.write_all(b"0\r\n\r\n");
    });
    let mut s = setup(&rt, &base, &[], |c| {
        c.requests.push(get("slow", "", "{{base}}/slow"));
    });
    let t = &mut s.t;
    open(t, "slow");
    keys(t, "s");
    let text = |t: &HttpTab| t.resp_doc().map(|d| d.text.clone()).unwrap_or_default();
    // Streamed while it arrived: the first part is shown, the rest can't
    // be - the server holds it until `go`.
    assert!(
        settle(t, |t| matches!(t.response, ResponseState::Streaming(_))
            && text(t).contains("{\"a\":")),
        "streamed while it arrived: {}",
        status(t)
    );
    assert!(!text(t).contains("[1,2"), "{}", text(t));
    go_tx.send(()).unwrap();
    assert!(settle(t, |t| done(t).is_some()), "{}", status(t));
    let d = done(t).expect("finished");
    // Every part, in order, with only the trickled whitespace between.
    let (head, rest) = d.body.split_at(5);
    assert_eq!(
        (head, rest.trim_start_matches(' ')),
        ("{\"a\":", "[1,2,3]}"),
        "{}",
        d.body
    );
    assert!(d.doc.json, "laid out as JSON once whole");
    let whole = crate::response::RespDoc::build("{\"a\":[1,2,3]}", &d.headers);
    assert_eq!(d.doc.text, whole.text, "laid out like the bare body");
}

/// Plan: "`_timeout_ms` is honoured" - the profile's reserved key beats
/// the request's 30 s, and the Settings sub-tab says so.
#[test]
fn profile_timeout_ms_is_honoured() {
    let rt = net_rt();
    // The server answers only once the test is over (its sender dropped),
    // so the only way to an error is the timeout - however slow the
    // machine, with no wall-clock race against a sleeping server.
    let (_hold_tx, hold_rx) = mpsc::channel::<()>();
    let hold = Arc::new(Mutex::new(hold_rx));
    let base = serve(move |_, s| {
        let _ = hold.lock().unwrap().recv_timeout(Duration::from_secs(60));
        respond(s, 200, "text/plain", "late");
    });
    let mut s = setup(&rt, &base, &[("_timeout_ms", "200")], |c| {
        c.requests.push(get("slow", "", "{{base}}/slow"));
    });
    let t = &mut s.t;
    open(t, "slow");
    assert_eq!(t.timeout_ms, 30_000);
    // The client for these settings, built once (TLS roots) before timing.
    t.live_conn().client().unwrap();
    keys(t, "s");
    assert!(settle(t, |t| matches!(t.response, ResponseState::Error(_))));
    let ResponseState::Error(e) = &t.response else {
        unreachable!()
    };
    // The message carries the effective timeout: 200 ms is the profile's,
    // the request's would read 30000 ms. (A `took < 2.5 s` bound used to
    // say the same thing by wall clock, and failed under load.)
    assert!(e.contains("timed out after 200 ms"), "{e}");
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Settings").unwrap();
    let sc = screen(t, 160, 40);
    assert!(sc.contains("profile dev sets: timeout 200 ms"), "{sc}");
}

/// The Assert sub-tab: checks run on the worker with the response; each
/// line shows its result; the status line counts them.
#[test]
fn asserts_run_with_the_send_and_show_per_line() {
    let rt = net_rt();
    let base = serve(|_, s| respond(s, 201, "application/json", r#"{"id":42,"tags":["a"]}"#));
    let mut s = setup(&rt, &base, &[], |c| {
        let mut r = get("create", "", "{{base}}/c");
        // `time < 60s`: a passing time check whose margin a loaded machine
        // can't eat (`asserts::tests` cover the comparison itself).
        r.asserts =
            "# created\nstatus == 201\nbody.id == 42\nbody.tags contains \"b\"\ntime < 60s".into();
        c.requests.push(r);
    });
    let t = &mut s.t;
    open(t, "create");
    keys(t, "s");
    assert!(settle(t, |t| done(t).is_some()));
    let d = done(t).unwrap();
    let res: Vec<bool> = d.checks.iter().map(|c| c.pass).collect();
    assert_eq!(res, vec![true, true, false, true]);
    assert!(status(t).contains("checks 3/4"), "{}", status(t));
    t.focused = Pane::Request;
    t.request_tab = REQUEST_TABS.iter().position(|x| *x == "Assert").unwrap();
    let sc = screen(t, 160, 40);
    assert!(sc.contains("last response: 3/4 passed"), "{sc}");
    assert!(sc.contains("ok   status == 201"), "{sc}");
    assert!(
        sc.contains("FAIL body.tags contains \"b\"   got [\"a\"]"),
        "{sc}"
    );
    assert!(sc.contains("checks 3/4"), "{sc}");
    // `e` edits them in the vim buffer; `:wq` applies.
    keys(t, "e");
    assert_eq!(t.body_edit.as_ref().unwrap().target, EditTarget::Asserts);
    keys(t, "Gostatus != 500\x1b:wq\n");
    assert!(t.body_edit.is_none());
    assert!(t.asserts.ends_with("status != 500"), "{}", t.asserts);
    assert!(t.dirty);
}

/// The tree's `e` on a folder: its settings as `.bru` text, `:w` saves
/// them (and the next send inherits them).
#[test]
fn e_edits_a_folders_inherited_settings() {
    let rt = net_rt();
    let mut s = setup(&rt, "https://x.invalid", &[], |c| {
        c.folders = vec!["users".into()];
        let mut r = get("list", "users", "{{base}}/users");
        r.auth.kind = AuthKind::Inherit;
        c.requests.push(r);
    });
    let t = &mut s.t;
    keys(t, "je");
    let ed = t.body_edit.as_ref().expect("the settings editor");
    assert_eq!(ed.target, EditTarget::Inherited);
    assert!(
        ed.buffer.text().contains("auth {\n  mode: none\n}"),
        "{}",
        ed.buffer.text()
    );
    assert!(screen(t, 140, 40).contains("api/users settings.bru"));
    keys(t, "ggdGi");
    t.handle_event(&Event::Paste(
        "auth {\n  mode: bearer\n}\n\nauth:bearer {\n  token: {{t}}\n}\n\nheaders {\n  X-F: 1\n}\n"
            .into(),
    ));
    keys(t, "\x1b:w\n");
    assert!(
        status(t).contains("saved api/users's inherited settings"),
        "{}",
        status(t)
    );
    let stored = crate::load_collections(&*s.kv);
    let f = &stored[0].folder_settings["users"];
    assert_eq!(
        (f.auth.kind, f.auth.bearer_token.as_str()),
        (AuthKind::Bearer, "{{t}}")
    );
    assert_eq!(f.headers[0].key, "X-F");
    // A block it doesn't know is refused, nothing saved.
    keys(t, "Gobogus {\n  x: 1\n}\x1b:w\n");
    assert!(status(t).contains("not saved"), "{}", status(t));
    keys(t, ":q!\n");
    assert!(t.body_edit.is_none());
    // The request inherits it.
    open(t, "list");
    assert_eq!(t.live_inherited_auth().unwrap().1, "users");
    let job = t.live_job();
    assert_eq!(job.state.auth.kind, AuthKind::Bearer);
    // Renaming the folder carries its settings.
    t.focused = Pane::Sidebar;
    t.sidebar_cursor = 1;
    keys(t, "r\x08\x08\x08\x08\x08people\n");
    assert!(t.collections[0].folder_settings.contains_key("people"));
    assert!(!t.collections[0].folder_settings.contains_key("users"));
}
