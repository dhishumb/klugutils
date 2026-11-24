//! `kludge http flows` (8.9, `docs/plans/kludge-flows-section.md`) over the
//! http verbs' fixture plus the cfaas collection (the Postman fixture:
//! executeflow, previewWorkflow): the list across two collections, the
//! targets, a flow curl that is never a request, an ambiguous collection,
//! adopt (dry run, the real run with its backup, again, a conflict), and
//! `http entries` still answering.

use std::cell::RefCell;
use std::path::PathBuf;

use super::tests::Fixture;
use super::*;

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn verb(env: &CliEnv, line: &[&str]) -> Out {
    run_verb(env, &args(line))
}

const EXEC: &str = "curl -X POST http://localhost:8002/api/v1/executeFlow/abc123 \
    -H 'Authorization: Bearer x' -H 'appid: AP1' -d '{\"a\": 1}'";

/// The fixture with the cfaas collection imported.
fn cfaas() -> Fixture {
    let fx = Fixture::new();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../kludge-tab-http/tests/fixtures/live-cfaas.postman.json");
    kludge_tab_http::import::import_into_store(&fx.kv, &path, false).unwrap();
    fx
}

/// Collection `other` with its own `executeFlow/{{FLOWID}}` request.
fn add_other(fx: &Fixture) {
    let c = kludge_tab_http::Collection {
        name: "other".into(),
        requests: vec![kludge_tab_http::SavedRequest {
            name: "run".into(),
            method: "POST".into(),
            url: "{{BASE}}/v2/executeFlow/{{FLOWID}}".into(),
            ..kludge_tab_http::SavedRequest::default()
        }],
        ..kludge_tab_http::Collection::default()
    };
    kludge_tab_http::import::put_collection(&*fx.kv, &c).unwrap();
}

/// A request of cfaas saved with a flow id typed in.
fn add_literal(fx: &Fixture, name: &str, url: &str, body: &str) {
    let json = kludge_tab_http::import::collection_json(&*fx.kv, "cfaas")
        .unwrap()
        .unwrap();
    let mut c = kludge_tab_http::import::parse_collection_json(&json).unwrap();
    let mut r = c.requests[0].clone();
    r.name = name.into();
    r.url = url.into();
    r.body = body.into();
    r.body_kind = kludge_tab_http::BodyKind::Json;
    c.requests.push(r);
    kludge_tab_http::import::put_collection(&*fx.kv, &c).unwrap();
}

fn ls(env: &CliEnv) -> String {
    verb(env, &["ls", "cfaas"]).stdout
}

/// `http flows --json` lists every collection's flows with the requests
/// each fills; the filter; the text rows.
#[test]
fn flows_lists_two_collections_with_their_targets() {
    let fx = cfaas();
    add_other(&fx);
    let env = fx.env();
    for c in ["cfaas", "other"] {
        let out = verb(
            &env,
            &["import", "--curl", EXEC, "--collection", c, "--json"],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.value["kind"], "entry");
    }
    let out = verb(&env, &["flows", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v = out.value.as_array().unwrap();
    assert_eq!(v.len(), 2);
    let keys: Vec<&String> = v[0].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["collection", "flowid", "name", "saved_at", "targets"]
    );
    assert_eq!(v[0]["name"], "abc123");
    assert_eq!(v[0]["collection"], "cfaas");
    assert_eq!(v[0]["flowid"], "abc123");
    assert_eq!(
        v[0]["targets"],
        serde_json::json!(["cfaas/executeflow", "cfaas/previewWorkflow"])
    );
    assert_eq!(v[1]["collection"], "other");
    assert_eq!(v[1]["targets"], serde_json::json!(["other/run"]));
    let out = verb(&env, &["flows", "other", "--json"]);
    assert_eq!(out.value.as_array().unwrap().len(), 1);
    let text = verb(&env, &["flows"]).stdout;
    assert!(
        text.contains("abc123  cfaas  abc123  cfaas/executeflow, cfaas/previewWorkflow"),
        "{text}"
    );
}

/// `flows targets` of the cfaas fixture: executeflow and previewWorkflow,
/// `{path, name, method, url}`; `flows show` the entry whole plus flowid
/// and targets; `flows delete`; usage errors.
#[test]
fn flows_targets_show_and_delete() {
    let fx = cfaas();
    let env = fx.env();
    verb(&env, &["import", "--curl", EXEC]);
    let out = verb(&env, &["flows", "targets", "cfaas", "abc123", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        serde_json::json!([
            {"path": "cfaas/executeflow", "name": "executeflow", "method": "POST",
             "url": "{{CFAAS_HOST}}/api/v1/executeFlow/{{FLOWID}}"},
            {"path": "cfaas/previewWorkflow", "name": "previewWorkflow", "method": "POST",
             "url": "{{CFAAS_HOST}}/api/v1/previewWorkflow/{{FLOWID}}"},
        ])
    );
    let out = verb(&env, &["flows", "show", "cfaas", "abc123", "--json"]);
    assert_eq!(out.value["vars"]["FLOWID"], "abc123");
    assert_eq!(out.value["headers"]["appid"], "AP1");
    assert_eq!(out.value["request"], "cfaas/executeflow");
    assert_eq!(out.value["flowid"], "abc123");
    assert_eq!(out.value["targets"][0], "cfaas/executeflow");
    let out = verb(&env, &["flows", "show", "cfaas", "nope"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http flows: no flow `nope` in cfaas (there are: abc123)"]
    );
    for bad in [
        &["flows", "show", "cfaas"][..],
        &["flows", "targets"],
        &["flows", "a", "b"],
        &["flows", "--dry-run"],
        &["flows", "adopt", "--reveal"],
    ] {
        assert_eq!(verb(&env, bad).code(), 2, "{bad:?}");
    }
    let out = verb(&env, &["flows", "delete", "cfaas", "ABC123", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        serde_json::json!({"collection": "cfaas", "flow": "abc123", "deleted": true})
    );
    assert_eq!(
        verb(&env, &["flows", "--json"]).value,
        serde_json::json!([])
    );
}

/// A curl of `executeFlow/<id>` with no collection given (the default
/// `curl` has no such request) is a flow of cfaas, never a request.
#[test]
fn a_flow_curl_is_a_flow_not_a_request() {
    let fx = cfaas();
    let env = fx.env();
    let before = ls(&env);
    let out = verb(&env, &["import", "--curl", EXEC, "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["kind"], "entry");
    assert_eq!(out.value["collection"], "cfaas");
    assert_eq!(out.value["matched"], "cfaas/executeflow");
    assert_eq!(out.value["entry"], "abc123");
    assert_eq!(ls(&env), before);
    assert!(
        verb(&env, &["ls", "curl"]).code() != 0 || verb(&env, &["ls", "curl"]).stdout.is_empty()
    );
}

/// Two collections with the flow's request and none asked: exit 1 naming
/// both, nothing saved (the dry run too).
#[test]
fn an_ambiguous_collection_fails_with_its_candidates() {
    let fx = cfaas();
    add_other(&fx);
    let env = fx.env();
    for extra in [&[][..], &["--dry-run"]] {
        let mut a = vec!["import", "--curl", EXEC];
        a.extend_from_slice(extra);
        let out = verb(&env, &a);
        assert_eq!(out.code(), 1, "{extra:?}");
        assert_eq!(
            out.notes,
            [
                "kludge: http import: the curl is a flow (executeFlow/abc123) and 2 collections have a executeFlow request: cfaas, other - pick one with --collection"
            ]
        );
    }
    assert_eq!(
        verb(&env, &["flows", "--json"]).value,
        serde_json::json!([])
    );
    assert!(kludge_tab_http::entries::load_all(&*fx.kv).is_empty());
}

/// The sha256 of the fixture store's files (the database and its WAL).
fn store_bytes(fx: &Fixture) -> Vec<(String, Vec<u8>)> {
    use sha2::Digest;
    ["kludge.db", "kludge.db-wal"]
        .iter()
        .filter_map(|n| {
            let b = std::fs::read(fx.dir.join(n)).ok()?;
            Some((n.to_string(), sha2::Sha256::digest(&b).to_vec()))
        })
        .collect()
}

/// `flows adopt --dry-run` lists what would move and changes nothing:
/// the store's files are byte-identical.
#[test]
fn adopt_dry_run_lists_and_changes_nothing() {
    let fx = cfaas();
    add_literal(
        &fx,
        "old run",
        "http://localhost:8002/api/v1/executeFlow/lit-1",
        "{\"x\": 1}",
    );
    let env = fx.env();
    let before = store_bytes(&fx);
    assert!(!before.is_empty());
    let out = verb(&env, &["flows", "adopt", "--dry-run", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        serde_json::json!({
            "dry_run": true, "backup": null,
            "moved": [{"request": "cfaas/old run", "collection": "cfaas", "flow": "lit-1",
                       "flowid": "lit-1", "target": "cfaas/executeflow"}],
            "skipped": [],
        })
    );
    assert!(
        out.notes
            .iter()
            .any(|n| n == "http flows adopt: dry run, nothing changed")
    );
    assert_eq!(store_bytes(&fx), before, "the dry run wrote the store");
}

thread_local! {
    /// The store a test's adopt backs up (`backup_here`).
    static DB: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// The real store backup (`kludge db backup`'s) of this thread's test
/// store.
fn backup_here(tag: &str) -> Result<String, String> {
    let db = DB
        .with(|d| d.borrow().clone())
        .ok_or_else(|| "no store set".to_string())?;
    kludge_storage::upgrade::backup(&db, &*kludge_storage::key::provider(), tag, usize::MAX)
        .map(|b| b.path.display().to_string())
}

/// The real run: a store backup first (a file beside the store), each
/// flow saved and read back, then its request deleted; the template
/// requests stay. A second run does nothing (no backup).
#[test]
fn adopt_backs_up_moves_then_deletes_and_runs_once() {
    let fx = cfaas();
    add_literal(
        &fx,
        "old run",
        "http://localhost:8002/api/v1/executeFlow/lit-1",
        "{\"x\": 1}",
    );
    add_literal(
        &fx,
        "old preview",
        "{{CFAAS_HOST}}/api/v1/previewWorkflow/lit-2",
        "{\"y\": 2}",
    );
    DB.with(|d| *d.borrow_mut() = Some(fx.dir.join("kludge.db")));
    let env = CliEnv {
        backup: backup_here,
        ..fx.env()
    };
    let out = verb(&env, &["flows", "adopt", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let backup = out.value["backup"].as_str().expect("a backup").to_string();
    assert!(backup.contains("kludge.db.pre-flows-"), "{backup}");
    assert!(std::path::Path::new(&backup).is_file(), "{backup}");
    let moved: Vec<(&str, &str)> = out.value["moved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["request"].as_str().unwrap(), m["flow"].as_str().unwrap()))
        .collect();
    assert_eq!(
        moved,
        [("cfaas/old run", "lit-1"), ("cfaas/old preview", "lit-2")]
    );
    assert_eq!(
        ls(&env),
        "POST  cfaas/executeflow      {{CFAAS_HOST}}/api/v1/executeFlow/{{FLOWID}}\n\
         POST  cfaas/previewWorkflow  {{CFAAS_HOST}}/api/v1/previewWorkflow/{{FLOWID}}\n"
    );
    let flows = verb(&env, &["flows", "--json"]).value;
    let names: Vec<&str> = flows
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["lit-1", "lit-2"]);
    let shown = verb(&env, &["flows", "show", "cfaas", "lit-2", "--json"]).value;
    assert_eq!(shown["request"], "cfaas/previewWorkflow");
    assert_eq!(shown["body"], "{\"y\": 2}");

    // Again: nothing to move, no backup.
    let again = verb(&env, &["flows", "adopt", "--json"]);
    assert_eq!(again.code(), 0);
    assert_eq!(
        again.value,
        serde_json::json!({"dry_run": false, "backup": null, "moved": [], "skipped": []})
    );
    let _ = std::fs::remove_file(&backup);
}

/// A request whose id is a flow already holding another body is skipped
/// and reported; it stays a request; the flow is untouched.
#[test]
fn adopt_skips_a_conflicting_name() {
    let fx = cfaas();
    let env = fx.env();
    verb(&env, &["import", "--curl", EXEC]);
    add_literal(
        &fx,
        "clash",
        "{{CFAAS_HOST}}/api/v1/executeFlow/abc123",
        "{\"other\": 2}",
    );
    let out = verb(&env, &["flows", "adopt", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["moved"], serde_json::json!([]));
    assert_eq!(out.value["backup"], serde_json::Value::Null);
    let skipped = &out.value["skipped"][0];
    assert_eq!(skipped["request"], "cfaas/clash");
    assert!(
        skipped["why"]
            .as_str()
            .unwrap()
            .contains("flow `abc123` exists in cfaas"),
        "{skipped}"
    );
    assert!(ls(&env).contains("cfaas/clash"));
    let shown = verb(&env, &["flows", "show", "cfaas", "abc123", "--json"]).value;
    assert_eq!(shown["body"], "{\"a\": 1}");
}

/// `http entries` (Pluck 3.36.0 and older) still answers, the same rows.
#[test]
fn entries_is_still_there() {
    let fx = cfaas();
    let env = fx.env();
    verb(&env, &["import", "--curl", EXEC]);
    let out = verb(&env, &["entries", "cfaas", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value[0]["name"], "abc123");
    let out = verb(&env, &["entries", "cfaas/previewWorkflow", "--json"]);
    assert_eq!(out.value.as_array().unwrap().len(), 1);
    let out = verb(&env, &["entries", "delete", "cfaas", "abc123", "--json"]);
    assert_eq!(out.value["entry"], "abc123");
}
