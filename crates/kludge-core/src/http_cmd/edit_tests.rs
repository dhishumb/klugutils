//! `kludge http send <path> --edit -` (7.3) and the `edit` object of
//! `kludge http show --json`, over the http verbs' fixture: a temp store, a
//! loopback server recording every request whole (`Seen::wire`), stdin
//! scripted (`Piped`). No clock: the server records a request before it
//! answers, so a finished send's request is there.

use super::tests::{Fixture, Wire};
use super::*;
use crate::stdin_query::tests::Piped;
use kludge_tab_http::request_edit::problem;

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The fixture plus collection `edit`: `post` = `POST
/// {{BASE}}/echo?token=tok-lit-5&q=1` with `X-Keep`, `X-Drop`, `X-Api-Key:
/// {{API_KEY}}`, `Authorization: Bearer lit-token-9` and the JSON body
/// `{"password":"pw-lit-7","name":"n"}`; `form` = a form-body request.
fn fixture() -> Fixture {
    let fx = Fixture::new();
    let h = |k: &str, v: &str| kludge_tab_http::KvPair {
        key: k.into(),
        value: v.into(),
        enabled: true,
        secret: false,
    };
    let post = kludge_tab_http::SavedRequest {
        name: "post".into(),
        method: "POST".into(),
        url: "{{BASE}}/echo?token=tok-lit-5&q=1".into(),
        headers: vec![
            h("X-Keep", "k1"),
            h("X-Drop", "d1"),
            h("X-Api-Key", "{{API_KEY}}"),
            h("Authorization", "Bearer lit-token-9"),
        ],
        body: r#"{"password":"pw-lit-7","name":"n"}"#.into(),
        body_kind: kludge_tab_http::BodyKind::Json,
        timeout_ms: 10_000,
        follow_redirects: true,
        max_redirects: 10,
        ..kludge_tab_http::SavedRequest::default()
    };
    let form = kludge_tab_http::SavedRequest {
        name: "form".into(),
        method: "POST".into(),
        url: "{{BASE}}/form".into(),
        body_kind: kludge_tab_http::BodyKind::Form,
        body_form: vec![h("a", "1")],
        timeout_ms: 10_000,
        follow_redirects: true,
        max_redirects: 10,
        ..kludge_tab_http::SavedRequest::default()
    };
    let mut c = kludge_tab_http::Collection {
        name: "edit".into(),
        requests: vec![post, form],
        ..kludge_tab_http::Collection::default()
    };
    c.normalize();
    fx.kv
        .put(
            "http/collections",
            b"edit",
            &serde_json::to_vec(&c).unwrap(),
        )
        .unwrap();
    fx
}

/// `kludge http send <path> --edit - [extra]` with `edit` on stdin.
fn send(env: &CliEnv, path: &str, edit: &str, extra: &[&str]) -> Out {
    let mut a = vec!["send", path, "--edit", "-"];
    a.extend_from_slice(extra);
    run_verb_in(env, &args(&a), &mut Piped::new(edit))
}

fn wire(fx: &Fixture) -> Vec<Wire> {
    fx.seen.wire.lock().unwrap().clone()
}

fn last(fx: &Fixture) -> Wire {
    wire(fx)
        .last()
        .cloned()
        .expect("a request reached the server")
}

fn row(fx: &Fixture) -> Option<Vec<u8>> {
    fx.kv.get("http/collections", b"edit").unwrap()
}

#[test]
fn an_empty_edit_sends_the_saved_request() {
    let fx = fixture();
    let env = fx.env();
    let out = send(&env, "edit/post", "{}", &[]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = last(&fx);
    assert_eq!(w.method, "POST");
    assert_eq!(w.path, "/echo?token=tok-lit-5&q=1");
    assert_eq!(w.header("x-keep"), Some("k1"));
    assert_eq!(w.header("x-drop"), Some("d1"));
    assert_eq!(w.header("x-api-key"), Some("k-very-secret-1"));
    assert_eq!(w.header("authorization"), Some("Bearer lit-token-9"));
    assert_eq!(w.body, r#"{"password":"pw-lit-7","name":"n"}"#);
    assert_eq!(
        out.notes[0],
        "http send: edited for this send, not saved: nothing"
    );
}

#[test]
fn the_edit_changes_method_url_headers_and_body_and_saves_nothing() {
    let fx = fixture();
    let env = fx.env();
    let before = row(&fx);
    let out = send(
        &env,
        "edit/post",
        r#"{"method":"put","url":"{{BASE}}/other/{{API_KEY}}","headers":{"x-keep":"k2","X-Drop":null,"X-Add":"a-{{API_KEY}}"},"body":"plain {{API_KEY}}","body_kind":"raw"}"#,
        &[],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = last(&fx);
    assert_eq!(w.method, "PUT");
    assert_eq!(w.path, "/other/k-very-secret-1");
    assert_eq!(w.header("x-keep"), Some("k2"));
    assert_eq!(w.header("x-drop"), None);
    assert_eq!(w.header("x-add"), Some("a-k-very-secret-1"));
    // Omitted: kept.
    assert_eq!(w.header("authorization"), Some("Bearer lit-token-9"));
    assert_eq!(w.body, "plain k-very-secret-1");
    assert_eq!(
        out.notes[0],
        "http send: edited for this send, not saved: method, url, headers x-keep, X-Drop, X-Add, body, body_kind"
    );
    assert_eq!(row(&fx), before, "the collection is not saved");

    // `body: null`: no body.
    let out = send(&env, "edit/post", r#"{"body":null}"#, &[]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = last(&fx);
    assert_eq!((w.method.as_str(), w.body.as_str()), ("POST", ""));
    assert_eq!(w.header("content-type"), None);
    // A method alone keeps the rest.
    let out = send(&env, "edit/post", r#"{"method":"PATCH"}"#, &[]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(last(&fx).method, "PATCH");
    assert_eq!(row(&fx), before, "still not saved");
    // And the next plain send is the saved request.
    let out = run_verb(&env, &args(&["send", "edit/post"]));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(last(&fx).header("x-drop"), Some("d1"));
}

#[test]
fn a_masked_value_passes_the_saved_one_through() {
    let fx = fixture();
    let env = fx.env();
    // What Pluck starts from: show --json's `edit`, masked.
    let shown = run_verb(&env, &args(&["show", "edit/post", "--json"]));
    assert_eq!(shown.code(), 0, "{:?}", shown.notes);
    let e = &shown.value["edit"];
    let mut headers = serde_json::Map::new();
    for h in e["headers"].as_array().unwrap() {
        headers.insert(h["name"].as_str().unwrap().into(), h["value"].clone());
    }
    headers.insert("X-Keep".into(), json!("edited"));
    let edit = json!({
        "method": e["method"],
        "url": e["url"],
        "headers": headers,
        "body": e["body"],
        "body_kind": e["body_kind"],
    })
    .to_string();
    assert!(edit.contains("********"), "{edit}");
    let out = send(&env, "edit/post", &edit, &[]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = last(&fx);
    assert_eq!(w.path, "/echo?token=tok-lit-5&q=1", "the masked URL kept");
    assert_eq!(w.header("authorization"), Some("Bearer lit-token-9"));
    assert_eq!(w.header("x-api-key"), Some("k-very-secret-1"));
    assert_eq!(w.header("x-keep"), Some("edited"));
    assert_eq!(w.body, r#"{"password":"pw-lit-7","name":"n"}"#);
    // The mask alone keeps a header too.
    let out = send(
        &env,
        "edit/post",
        r#"{"headers":{"authorization":"********"}}"#,
        &[],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        last(&fx).header("authorization"),
        Some("Bearer lit-token-9")
    );
}

#[test]
fn a_mask_that_is_not_the_saved_value_is_refused_and_nothing_is_sent() {
    let fx = fixture();
    let env = fx.env();
    let cases = [
        (
            r#"{"body":"{\"password\":\"********\",\"name\":\"changed\"}"}"#,
            problem::holds_mask("body"),
        ),
        (
            r#"{"url":"{{BASE}}/echo?token=********&q=2"}"#,
            problem::holds_mask("url"),
        ),
        (
            r#"{"headers":{"Authorization":"Basic ********"}}"#,
            problem::holds_mask("headers `Authorization`"),
        ),
        (
            r#"{"headers":{"X-New":"********"}}"#,
            problem::mask_for_new_header("X-New"),
        ),
        (r#"{"body":"x=1"}"#, problem::body_for_kind("form")),
    ];
    for (i, (edit, line)) in cases.iter().enumerate() {
        let path = if i == 4 { "edit/form" } else { "edit/post" };
        let out = send(&env, path, edit, &[]);
        assert_eq!(out.code(), 2, "{edit}");
        assert_eq!(out.notes, [edit_line(line)], "{edit}");
        assert!(out.stdout.is_empty());
    }
    assert!(wire(&fx).is_empty(), "nothing reached the server");
}

#[test]
fn every_bad_input_is_exit_2_one_line_and_nothing_sent() {
    let fx = fixture();
    let env = fx.env();
    let cases: Vec<(&str, String)> = vec![
        (
            "{\"url\": ",
            problem::not_json("EOF while parsing a value at line 1 column 8"),
        ),
        ("[1, 2]", problem::not_an_object("an array")),
        ("\"x\"", problem::not_an_object("a string")),
        (
            r#"{"url":1}"#,
            problem::wrong_type("url", "a string", "a number"),
        ),
        (r#"{"verb":"GET"}"#, problem::unknown_field("verb")),
        (r#"{"method":"YANK"}"#, problem::bad_method("YANK")),
        (r#"{"url":""}"#, problem::EMPTY_URL.to_string()),
        (r#"{"body_kind":"xml"}"#, problem::bad_body_kind("xml")),
        (
            r#"{"headers":{"A":["x"]}}"#,
            problem::wrong_type("headers `A`", "a string or null", "an array"),
        ),
        ("", kludge_tab_http::request_edit::EDIT_EMPTY.to_string()),
    ];
    for (edit, line) in &cases {
        let out = send(&env, "edit/post", edit, &[]);
        assert_eq!(out.code(), 2, "{edit}");
        assert_eq!(out.notes, [edit_line(line)], "{edit}");
        assert!(out.stdout.is_empty());
    }
    // `--edit` takes only `-`, and never reads stdin then.
    for a in [
        &["send", "edit/post", "--edit", "{\"url\":\"x\"}"][..],
        &["send", "edit/post", "--edit"][..],
        &["send", "edit/post", "--edit=@file"][..],
    ] {
        let mut stdin = Piped::new("{}");
        let out = run_verb_in(&env, &args(a), &mut stdin);
        assert_eq!(out.code(), 2, "{a:?}");
        assert_eq!(out.notes, [edit_line(EDIT_TAKES_DASH)], "{a:?}");
        assert_eq!(stdin.reads, 0);
    }
    // A terminal stdin is refused, never read.
    let mut tty = Piped::new("{}");
    tty.tty = true;
    let out = run_verb_in(&env, &args(&["send", "edit/post", "--edit", "-"]), &mut tty);
    assert_eq!(out.code(), 2);
    assert_eq!(out.notes, [edit_line(EDIT_STDIN_IS_TERMINAL)]);
    assert_eq!(tty.reads, 0);
    assert_eq!(
        edit_line(EDIT_STDIN_IS_TERMINAL),
        "kludge: http send --edit: stdin is a terminal - pipe the edit (printf %s '{\"url\":\"...\"}' | kludge http send <path> --edit -)"
    );
    assert!(wire(&fx).is_empty(), "nothing reached the server");
    // A bad path is still exit 1 (the request, not the edit).
    let out = send(&env, "edit/nope", "{}", &[]);
    assert_eq!(out.code(), 1, "{:?}", out.notes);
}

#[test]
fn the_history_row_is_what_was_sent_and_masked() {
    let fx = fixture();
    let env = fx.env();
    let out = send(
        &env,
        "edit/post",
        r#"{"method":"PUT","headers":{"X-Add":"a1","Authorization":"Bearer new-tok-3"},"body":"{\"password\":\"pw-new-4\"}"}"#,
        &["--json"],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let id = out.value["history_id"].to_string();
    let shown = run_verb(&env, &args(&["history", "show", &id, "--json"]));
    let v = &shown.value;
    assert_eq!(v["method"], "PUT");
    let text = shown.stdout.clone();
    for secret in ["new-tok-3", "pw-new-4", "tok-lit-5", "k-very-secret-1"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert!(text.contains("X-Add"), "{text}");
    let revealed = run_verb(&env, &args(&["history", "show", &id, "--reveal"]));
    assert!(
        revealed.stdout.contains("Authorization: Bearer new-tok-3"),
        "{}",
        revealed.stdout
    );
    assert!(revealed.stdout.contains("pw-new-4"), "{}", revealed.stdout);
}

#[test]
fn the_parsed_command_never_shows_a_value() {
    let mut cmd = parse_verb("send", &args(&["edit/post", "--edit", "-"])).unwrap();
    let Verb::Send { edit, .. } = &cmd.verb else {
        panic!("send")
    };
    assert_eq!(*edit, Edit::Stdin);
    resolve_edit(
        &mut cmd,
        &mut Piped::new(
            r#"{"url":"http://h/?token=argv-secret-1","headers":{"Authorization":"Bearer argv-secret-2"},"body":"argv-secret-3"}"#,
        ),
    )
    .unwrap();
    let d = format!("{cmd:?}");
    assert!(!d.contains("argv-secret"), "{d}");
    assert!(d.contains("Authorization: <given>"), "{d}");
}

/// `show --json` keeps the resolved wire fields and adds `edit`: the
/// unresolved form, masked unless `--reveal`.
#[test]
fn show_json_gives_the_editable_fields_unresolved_and_masked() {
    let fx = fixture();
    let env = fx.env();
    let out = run_verb(&env, &args(&["show", "edit/post", "--json"]));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v = &out.value;
    // The wire form, as before.
    assert!(
        v["url"].as_str().unwrap().starts_with("http://127.0.0.1:"),
        "{v}"
    );
    assert_eq!(v["masked"], true);
    let e = &v["edit"];
    assert_eq!(
        *e,
        json!({
            "method": "POST",
            "url": "{{BASE}}/echo?token=********&q=1",
            "headers": [
                {"name": "X-Keep", "value": "k1", "enabled": true},
                {"name": "X-Drop", "value": "d1", "enabled": true},
                {"name": "X-Api-Key", "value": "{{API_KEY}}", "enabled": true},
                {"name": "Authorization", "value": "Bearer ********", "enabled": true},
            ],
            "body": "{\"password\":\"********\",\"name\":\"n\"}",
            "body_kind": "json",
            "auth": {"type": "none", "preset": null, "from": "request", "token": null},
        })
    );
    for secret in ["tok-lit-5", "lit-token-9", "pw-lit-7", "k-very-secret-1"] {
        assert!(!out.stdout.contains(secret), "{secret}");
    }
    let out = run_verb(&env, &args(&["show", "edit/post", "--json", "--reveal"]));
    let e = &out.value["edit"];
    assert_eq!(e["url"], "{{BASE}}/echo?token=tok-lit-5&q=1");
    assert_eq!(e["headers"][3]["value"], "Bearer lit-token-9");
    assert_eq!(e["body"], "{\"password\":\"pw-lit-7\",\"name\":\"n\"}");
    // No body: null; form rows: left out.
    let out = run_verb(&env, &args(&["show", "api/ping", "--json"]));
    assert_eq!(out.value["edit"]["body"], serde_json::Value::Null);
    assert_eq!(out.value["edit"]["body_kind"], "none");
    let out = run_verb(&env, &args(&["show", "edit/form", "--json"]));
    let keys: Vec<&String> = out.value["edit"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["auth", "body_kind", "headers", "method", "url"]);
    assert_eq!(out.value["edit"]["body_kind"], "form");
}

/// `--provider` fills the body first; the edit applies on top.
#[cfg(feature = "tab-cloud")]
#[test]
fn the_provider_fills_then_the_edit_applies() {
    let fx = fixture();
    let env = fx.env();
    let entry = json!({"v": 1, "name": "provider-002", "body": "{\"input\":{\"saved\":true}}", "header": null, "saved_at": 1});
    fx.kv
        .put(
            "http/providers",
            b"provider-002",
            entry.to_string().as_bytes(),
        )
        .unwrap();
    let before = fx.kv.get("http/collections", b"providers").unwrap();
    let p = &["--provider", "provider-002"][..];
    let out = send(
        &env,
        "providers/runprovider",
        r#"{"headers":{"X-Extra":"e1"}}"#,
        p,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = last(&fx);
    assert_eq!(
        w.body, "{\"input\":{\"saved\":true}}",
        "the provider's body"
    );
    assert_eq!(w.header("x-extra"), Some("e1"));
    let out = send(
        &env,
        "providers/runprovider",
        r#"{"body":"{\"input\":{\"over\":1}}"}"#,
        p,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        last(&fx).body,
        "{\"input\":{\"over\":1}}",
        "the edit's body"
    );
    assert_eq!(
        fx.kv.get("http/collections", b"providers").unwrap(),
        before,
        "nothing saved"
    );
}

/// The providers verbs' JSON shapes, pinned (Pluck reads them).
#[cfg(feature = "tab-cloud")]
#[test]
fn the_providers_json_shapes_are_pinned() {
    let fx = fixture();
    let env = fx.env();
    let entry = json!({"v": 1, "name": "provider-002", "body": "{\"input\":{\"saved\":true}}", "header": null, "saved_at": 1});
    fx.kv
        .put(
            "http/providers",
            b"provider-002",
            entry.to_string().as_bytes(),
        )
        .unwrap();
    let out = run_verb(&env, &args(&["providers", "provider-00", "--json"]));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        json!([
            {"name": "provider-000", "saved": false},
            {"name": "provider-001", "saved": false},
            {"name": "provider-002", "saved": true},
            {"name": "provider-003", "saved": false},
        ])
    );
    let out = run_verb(
        &env,
        &args(&["providers", "show", "provider-002", "--json"]),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        json!({"name": "provider-002", "source": "saved", "body": "{\"input\":{\"saved\":true}}"})
    );
    let out = run_verb(
        &env,
        &args(&["providers", "show", "provider-001", "--json"]),
    );
    let keys: Vec<&String> = out.value.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["body", "name", "source"]);
    assert_eq!(out.value["source"], "schema");
}

/// 7.7: `auth` replaces the saved `Authorization` header with a bearer
/// token or a preset's token for this send; a bad form is exit 2, nothing
/// sent; the stderr note names the form, never the token.
#[test]
fn the_edit_auth_sends_a_bearer_or_a_preset_token_once() {
    let fx = fixture();
    let env = fx.env();
    let before = row(&fx);
    let out = send(
        &env,
        "edit/post",
        r#"{"auth":{"bearer":"tok-cli-edit-1"}}"#,
        &[],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = last(&fx);
    let auths: Vec<&str> = w
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(auths, ["Bearer tok-cli-edit-1"]);
    assert_eq!(
        out.notes[0],
        "http send: edited for this send, not saved: auth (a bearer token)"
    );
    assert!(out.notes.iter().all(|n| !n.contains("tok-cli-edit-1")));
    let out = send(&env, "edit/post", r#"{"auth":{"preset":"jwt"}}"#, &[]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let tok = last(&fx).header("authorization").unwrap().to_string();
    assert!(
        tok.starts_with("Bearer ") && tok != "Bearer lit-token-9",
        "{tok}"
    );
    let n = wire(&fx).len();
    let out = send(&env, "edit/post", r#"{"auth":{"preset":"NOPE"}}"#, &[]);
    assert_eq!(out.code(), 2);
    assert_eq!(
        out.notes,
        [edit_line(
            &kludge_tab_http::request_edit::problem::auth_unknown_preset(
                "NOPE",
                "dev",
                "the presets are JWT"
            )
        )]
    );
    let out = send(&env, "edit/post", r#"{"auth":{"bearer":"********"}}"#, &[]);
    assert_eq!(
        (out.code(), out.notes.clone()),
        (
            2,
            vec![edit_line(
                kludge_tab_http::request_edit::problem::AUTH_BEARER_MASKED
            )]
        )
    );
    assert_eq!(wire(&fx).len(), n, "nothing sent");
    assert_eq!(row(&fx), before, "nothing saved");
}
