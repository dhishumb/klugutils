use std::sync::Arc;

use kludge_storage::{EnvProfile, EnvStore, KvStore, Section};

use super::*;
use crate::test_support::{MemKv, copy_dir, fixture};
use crate::{ApiKeyLocation, AuthKind, BodyKind, TREE_HISTORY, load_collections};

fn store() -> Arc<dyn KvStore> {
    Arc::new(MemKv::default())
}

fn req<'a>(c: &'a Collection, name: &str) -> &'a SavedRequest {
    c.requests
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no request {name} in {:?}", c.requests))
}

fn linked_copy(tag: &str) -> std::path::PathBuf {
    let dir = scratch_dir(tag).join("users-api");
    copy_dir(&fixture("bruno-users-api"), &dir);
    dir
}

/// Plan test 1: a Bruno folder - two folders, three requests (GET with
/// params, POST JSON body, bearer auth) and `environments/dev.bru` -
/// lands as the tree, bodies, headers and the `dev` profile's http vars
/// (an existing key kept, and counted).
#[test]
fn bruno_folder_imports_tree_bodies_headers_and_profile_vars() {
    let kv = store();
    let envs = EnvStore::new(kv.clone());
    let mut dev = EnvProfile::new("dev");
    dev.set(Section::Http, "token", "set-in-kludge");
    envs.save(&dev).unwrap();

    let dir = linked_copy("bruno-import");
    let rep = import_into_store(&kv, &dir, true).unwrap();
    assert_eq!(rep.collection, "users-api");
    assert_eq!((rep.requests, rep.folders, rep.linked), (3, 2, true));
    assert!(
        rep.summary().contains("3 request(s), 2 folder(s), linked"),
        "{}",
        rep.summary()
    );

    let cols = load_collections(&*kv);
    assert_eq!(cols.len(), 1);
    let c = &cols[0];
    assert_eq!(
        c.folders,
        vec!["users".to_string(), "admin".to_string()],
        "folder.bru seq"
    );
    assert_eq!(c.linked_path, link_key(&dir));
    let names: Vec<(&str, &str, &str)> = c
        .requests
        .iter()
        .map(|r| (r.folder.as_str(), r.method.as_str(), r.name.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("users", "GET", "list users"),
            ("users", "POST", "create user"),
            ("admin", "GET", "stats"),
        ]
    );

    let list = req(c, "list users");
    assert_eq!(list.url, "{{baseUrl}}/users", "the query lives in params");
    let params: Vec<(&str, &str, bool)> = list
        .params
        .iter()
        .map(|p| (p.key.as_str(), p.value.as_str(), p.enabled))
        .collect();
    assert_eq!(
        params,
        vec![
            ("page", "1", true),
            ("limit", "20", true),
            ("sort", "name", false)
        ]
    );
    assert_eq!(list.headers[0].key, "Accept");
    assert_eq!(list.headers[0].value, "application/json");
    assert_eq!(list.body_kind, BodyKind::None);
    assert!(
        list.notes.is_empty(),
        "settings is ignored quietly: {}",
        list.notes
    );
    assert_eq!(list.source_path, "users/list-users.bru");
    assert_eq!(list.source_hash.len(), 32);

    let create = req(c, "create user");
    assert_eq!(create.body_kind, BodyKind::Json);
    assert_eq!(
        create.body,
        "{\n  \"name\": \"Ada\",\n  \"roles\": [\"admin\", \"dev\"]\n}"
    );
    assert!(
        create
            .headers
            .iter()
            .any(|h| h.key == "X-Debug" && !h.enabled)
    );
    assert_eq!(create.pre_script, "req.setHeader(\"X-Trace\", \"1\");");
    assert_eq!(
        create.notes, "Creates a user.",
        "docs only: nothing fell into the notes"
    );
    assert!(
        create.tests.starts_with("test(\"created\""),
        "{}",
        create.tests
    );
    assert_eq!(create.auth.kind, AuthKind::Inherit, "auth: inherit");
    assert!(
        rep.lines.iter().any(|l| l.contains("1 request(s) inherit")),
        "{:?}",
        rep.lines
    );

    let stats = req(c, "stats");
    assert_eq!(stats.auth.kind, AuthKind::Bearer);
    assert_eq!(stats.auth.bearer_token, "{{token}}");
    assert!(stats.notes.is_empty(), "{}", stats.notes);
    assert_eq!(stats.vars_pre.len(), 1);
    assert_eq!(
        (
            stats.vars_pre[0].key.as_str(),
            stats.vars_pre[0].value.as_str()
        ),
        ("window", "7d")
    );

    // The environment: into dev's http part; `token` kept, counted.
    let dev = envs.load("dev").unwrap().unwrap();
    assert_eq!(
        dev.get(Section::Http, "baseUrl").unwrap().value,
        "http://localhost:3000"
    );
    assert_eq!(
        dev.get(Section::Http, "token").unwrap().value,
        "set-in-kludge"
    );
    let key = dev.get(Section::Http, "apiKey").unwrap();
    assert!(key.secret && key.value.is_empty());
    assert!(
        dev.get(Section::Http, "unused").is_none(),
        "disabled vars are skipped"
    );
    assert!(dev.env.is_empty());
    let line = rep
        .lines
        .iter()
        .find(|l| l.starts_with("profile `dev`"))
        .unwrap();
    assert!(
        line.contains("+2 new")
            && line.contains("1 kept")
            && line.contains("1 with a different value"),
        "{line}"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Plan test 1, second half: re-importing a linked folder after editing
/// one `.bru` updates that request only, keeps its kludge-side settings
/// and leaves the kludge history alone.
#[test]
fn a_linked_reimport_updates_only_the_edited_request_and_keeps_history() {
    let kv = store();
    let dir = linked_copy("bruno-relink");
    import_into_store(&kv, &dir, true).unwrap();
    // Kludge-side state: a timeout on stats, a history entry.
    let mut c = load_collections(&*kv).remove(0);
    let si = c.requests.iter().position(|r| r.name == "stats").unwrap();
    c.requests[si].timeout_ms = 999;
    save_row(&*kv, &c).unwrap();
    kv.put(TREE_HISTORY, &1u64.to_be_bytes(), br#"{"ts":1,"method":"GET","url":"x","status":200,"elapsed_ms":1,"size_bytes":1,"request_name":"users-api/stats","env_name":"dev"}"#)
        .unwrap();
    let before = load_collections(&*kv).remove(0);

    let f = dir.join("admin/stats.bru");
    let text = std::fs::read_to_string(&f).unwrap();
    std::fs::write(&f, text.replace("/admin/stats", "/admin/stats/v2")).unwrap();
    let rep = import_into_store(&kv, &dir, true).unwrap();
    assert_eq!(
        rep.refreshed,
        Some(RefreshCounts {
            added: 0,
            updated: 1,
            removed: 0
        })
    );
    assert_eq!(rep.summary(), "refreshed users-api: +0 ~1 -0");
    let after = load_collections(&*kv);
    assert_eq!(after.len(), 1, "a refresh, not a second collection");
    let after = &after[0];
    let stats = req(after, "stats");
    assert_eq!(stats.url, "{{baseUrl}}/admin/stats/v2");
    assert_eq!(stats.timeout_ms, 999, "kludge-side settings kept");
    assert_ne!(stats.source_hash, req(&before, "stats").source_hash);
    for n in ["list users", "create user"] {
        assert_eq!(req(after, n), req(&before, n), "{n} untouched");
    }
    assert_eq!(kv.len(TREE_HISTORY).unwrap(), 1, "history kept");

    // A file removed and one added: -1 +1; a kludge-made request stays.
    let mut c = after.clone();
    let mut mine = blank_request("mine", "GET");
    mine.folder = "users".into();
    c.requests.push(mine);
    save_row(&*kv, &c).unwrap();
    std::fs::remove_file(dir.join("users/list-users.bru")).unwrap();
    std::fs::write(
        dir.join("admin/health.bru"),
        "meta {\n  name: health\n  seq: 2\n}\n\nget {\n  url: {{baseUrl}}/health\n}\n",
    )
    .unwrap();
    let rep = import_into_store(&kv, &dir, true).unwrap();
    assert_eq!(rep.summary(), "refreshed users-api: +1 ~0 -1");
    let c = load_collections(&*kv).remove(0);
    let names: Vec<&str> = c.requests.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["create user", "stats", "mine", "health"]);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// An unlinked import is a copy: no file references; a second one gets
/// a fresh name.
#[test]
fn an_unlinked_import_copies_and_names_uniquely() {
    let kv = store();
    let dir = fixture("bruno-users-api");
    let a = import_into_store(&kv, &dir, false).unwrap();
    let b = import_into_store(&kv, &dir, false).unwrap();
    assert_eq!(
        (a.collection.as_str(), b.collection.as_str()),
        ("users-api", "users-api (2)")
    );
    for c in load_collections(&*kv) {
        assert!(c.linked_path.is_empty());
        assert!(
            c.requests
                .iter()
                .all(|r| r.source_path.is_empty() && r.source_hash.is_empty())
        );
    }
    let err = import_into_store(&kv, &fixture("postman-v21.json"), true).unwrap_err();
    assert!(err.contains("only a Bruno folder can be linked"), "{err}");
}

/// Plan test 2: Postman v2.1 and OpenAPI 3 fixtures import with the
/// expected request count and methods.
#[test]
fn postman_and_openapi_fixtures_import() {
    assert_eq!(
        detect(&fixture("postman-v21.json")).unwrap(),
        Format::Postman
    );
    assert_eq!(
        detect(&fixture("openapi-petstore.yaml")).unwrap(),
        Format::OpenApi
    );
    assert_eq!(detect(&fixture("bruno-users-api")).unwrap(), Format::Bruno);
    assert!(detect(&fixture("bruno-users-api/users")).is_err());

    let (_, p) = read(&fixture("postman-v21.json")).unwrap();
    let c = &p.collection;
    assert_eq!(c.name, "Petstore (Postman)");
    let got: Vec<(&str, &str, &str)> = c
        .requests
        .iter()
        .map(|r| (r.folder.as_str(), r.method.as_str(), r.name.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("Pets", "GET", "List pets"),
            ("Pets", "POST", "Create pet"),
            ("", "DELETE", "Delete pet"),
        ]
    );
    assert_eq!(c.folders, vec!["Pets".to_string()]);
    assert_eq!(c.vars[0].key, "baseUrl");
    let list = req(c, "List pets");
    assert_eq!(list.url, "{{baseUrl}}/pets");
    assert_eq!(
        list.params
            .iter()
            .map(|p| (p.key.as_str(), p.enabled))
            .collect::<Vec<_>>(),
        vec![("limit", true), ("tag", false)]
    );
    assert!(list.headers.iter().any(|h| h.key == "X-Old" && !h.enabled));
    let create = req(c, "Create pet");
    assert_eq!(create.body_kind, BodyKind::Json);
    assert_eq!(
        create.body,
        "{\n  \"name\": \"Rex\",\n  \"tag\": \"dog\"\n}"
    );
    assert_eq!(create.pre_script, "console.log('pre');");
    assert_eq!(create.notes, "Adds a pet.");
    let del = req(c, "Delete pet");
    assert_eq!(del.auth.kind, AuthKind::Bearer);
    assert_eq!(del.auth.bearer_token, "{{token}}");

    let (_, o) = read(&fixture("openapi-petstore.yaml")).unwrap();
    let c = &o.collection;
    assert_eq!(c.name, "Petstore (OpenAPI)");
    assert_eq!(c.vars[0].key, "baseUrl");
    assert_eq!(c.vars[0].value, "https://petstore.example.com/v1");
    let got: Vec<(&str, &str)> = c
        .requests
        .iter()
        .map(|r| (r.method.as_str(), r.name.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("GET", "List pets"),
            ("POST", "Create pet"),
            ("GET", "showPetById")
        ]
    );
    assert!(c.requests.iter().all(|r| r.folder == "pets"));
    let list = req(c, "List pets");
    assert_eq!(list.url, "{{baseUrl}}/pets");
    assert_eq!(
        (list.params[0].key.as_str(), list.params[0].value.as_str()),
        ("limit", "20")
    );
    assert_eq!(list.headers[0].key, "X-Request-Id");
    let create = req(c, "Create pet");
    assert_eq!(create.body_kind, BodyKind::Json);
    let body: serde_json::Value = serde_json::from_str(&create.body).unwrap();
    assert_eq!(body, serde_json::json!({"name": "Rex", "tag": "dog"}));
    let show = req(c, "showPetById");
    assert_eq!(show.url, "{{baseUrl}}/pets/{{petId}}");
    assert_eq!(show.auth.kind, AuthKind::Bearer);
}

/// The link is only as trustworthy as the round trip: import -> export
/// -> import gives the same collection.
#[test]
fn bruno_import_export_import_is_the_same_collection() {
    let strip = |mut c: Collection| {
        c.linked_path.clear();
        for r in &mut c.requests {
            r.source_path.clear();
            r.source_hash.clear();
        }
        c
    };
    let mut a = strip(
        bruno::read_folder(&fixture("bruno-users-api"))
            .unwrap()
            .collection,
    );
    // Exercise more of the writer than the fixture does.
    a.vars.push(kv("region", "eu", true));
    a.vars.push(kv("old", "x", false));
    let mut form = blank_request("form post", "PUT");
    form.folder = "users".into();
    form.body_kind = BodyKind::Form;
    form.body_form = vec![kv("a", "1", true), kv("b", "", false)];
    form.auth.kind = AuthKind::ApiKey;
    form.auth.api_key_name = "X-Key".into();
    form.auth.api_key_value = "{{apiKey}}".into();
    form.auth.api_key_in = ApiKeyLocation::Query;
    form.post_script = "console.log(1)\n\n  indented".into();
    a.requests.push(form);
    let mut gql = blank_request("graph", "POST");
    gql.body_kind = BodyKind::GraphQL;
    gql.body = "query { me { id } }".into();
    gql.body_variables = "{\n  \"x\": 1\n}".into();
    a.requests.push(gql);
    let mut xml = blank_request("xml", "POST");
    xml.folder = "admin".into();
    xml.body_kind = BodyKind::Raw;
    xml.body_content_type = "application/xml".into();
    xml.body = "<a>\n}\n</a>".into();
    xml.auth.kind = AuthKind::Basic;
    xml.auth.basic_username = "u".into();
    xml.auth.basic_password = "p".into();
    a.requests.push(xml);
    // Only the order within a folder is the collection's (the tree
    // groups by folder): compare with requests ranked by folder, stably.
    let canon = |mut c: Collection| {
        let rank = |f: &str| c.folders.iter().position(|x| x == f).map_or(0, |i| i + 1);
        let mut rs = std::mem::take(&mut c.requests);
        rs.sort_by_key(|r| rank(&r.folder));
        c.requests = rs;
        c
    };

    let out = scratch_dir("bruno-export").join("out");
    assert_eq!(bruno::export_folder(&a, &out).unwrap(), 6);
    let b = strip(bruno::read_folder(&out).unwrap().collection);
    assert_eq!(canon(a.clone()), canon(b));
    assert!(
        bruno::export_folder(&a, &out)
            .unwrap_err()
            .contains("not empty"),
        "never over an existing folder"
    );
    let _ = std::fs::remove_dir_all(out.parent().unwrap());
}

/// A `.bru` with no meta, a query only in the URL, an unknown block and
/// an unknown auth mode still reads.
#[test]
fn a_sparse_bru_reads_with_notes() {
    let r = bruno::parse_bru(
        "put {\n  url: https://x/a?b=1&c\n  auth: wsse\n}\n\nauth:wsse {\n  user: k\n}\n\nassert {\n  res.status: eq 200\n}\n",
        "fallback",
    )
    .request;
    assert_eq!(
        (r.name.as_str(), r.method.as_str(), r.url.as_str()),
        ("fallback", "PUT", "https://x/a")
    );
    assert_eq!(r.params.len(), 2);
    assert!(
        r.notes.contains("auth mode `wsse` not imported"),
        "{}",
        r.notes
    );
    assert!(
        r.notes.contains("[bru auth:wsse] not imported:\nuser: k"),
        "{}",
        r.notes
    );
    assert_eq!(r.asserts, "res.status: eq 200", "{}", r.notes);
    assert!(!r.notes.contains("[bru assert]"), "{}", r.notes);
}

fn gen_folder(root: &std::path::Path, n: usize) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(
        root.join("bruno.json"),
        r#"{"version":"1","name":"gen","type":"collection"}"#,
    )
    .unwrap();
    for i in 0..n {
        let d = root.join(format!("f{}", i % 10));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join(format!("r{i}.bru")),
            format!(
                "meta {{\n  name: r{i}\n  type: http\n  seq: {i}\n}}\n\npost {{\n  url: {{{{baseUrl}}}}/items/{i}?x=1\n  body: json\n  auth: bearer\n}}\n\nparams:query {{\n  x: 1\n}}\n\nheaders {{\n  Accept: application/json\n  X-N: {i}\n}}\n\nauth:bearer {{\n  token: {{{{token}}}}\n}}\n\nbody:json {{\n  {{\n    \"id\": {i},\n    \"name\": \"item {i}\"\n  }}\n}}\n"
            ),
        )
        .unwrap();
    }
}

/// Release probe (plan Measurement): Bruno import of a generated
/// 200-request folder, and a refresh of it after one file changed, into
/// a real store. `CARGO_TARGET_DIR=target/probe cargo test
/// --release -p kludge-tab-http -- --ignored probe_ --nocapture`.
#[test]
#[ignore]
fn probe_bruno_import_and_refresh_of_200_requests() {
    let base = scratch_dir("probe");
    let root = base.join("gen");
    gen_folder(&root, 200);
    let db = kludge_storage::SqliteStore::open(base.join("kludge.db")).unwrap();
    let kv: Arc<dyn KvStore> = Arc::new(db);
    // Warm the table so the first put's create isn't in the number.
    save_row(
        &*kv,
        &Collection {
            name: "warm".into(),
            ..Collection::default()
        },
    )
    .unwrap();

    let mut imports = Vec::new();
    for i in 0..5 {
        let t = std::time::Instant::now();
        let rep = import_into_store(&kv, &root, i == 0).unwrap();
        imports.push(t.elapsed());
        assert_eq!(rep.requests, 200);
    }
    let parse = {
        let t = std::time::Instant::now();
        let imp = bruno::read_folder(&root).unwrap();
        assert_eq!(imp.collection.requests.len(), 200);
        t.elapsed()
    };
    let mut refreshes = Vec::new();
    for i in 0..5 {
        let f = root.join("f3/r3.bru");
        let text = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, text.replace("item 3", &format!("item 3 v{i}"))).unwrap();
        let t = std::time::Instant::now();
        let rep = import_into_store(&kv, &root, true).unwrap();
        refreshes.push(t.elapsed());
        assert_eq!(rep.refreshed.unwrap().updated, 1);
    }
    println!("probe: import 200 (parse + save): {imports:?}");
    println!("probe: parse only: {parse:?}");
    println!("probe: refresh 200, 1 changed (read + merge + save): {refreshes:?}");
    let med = |v: &mut Vec<std::time::Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let (mi, mr) = (med(&mut imports), med(&mut refreshes));
    println!("probe: median import {mi:?}, median refresh {mr:?}");
    assert!(mi < std::time::Duration::from_millis(200), "import {mi:?}");
    assert!(mr < std::time::Duration::from_millis(100), "refresh {mr:?}");
    let _ = std::fs::remove_dir_all(&base);
}

/// Pass 3: `collection.bru` / `folder.bru` auth, headers and vars land as
/// the collection's and the folder's settings; `auth: inherit` requests
/// resolve through them (innermost wins; a request's own header wins by
/// name); an export writes them back and re-reads equal.
#[test]
fn bruno_collection_and_folder_settings_are_inherited() {
    use crate::inherit;
    let kv = store();
    let dir = scratch_dir("bruno-inherit").join("inherit-api");
    copy_dir(&fixture("bruno-inherit"), &dir);
    let rep = import_into_store(&kv, &dir, false).unwrap();
    assert!(
        rep.lines.iter().any(|l| l.contains("2 request(s) inherit")),
        "{:?}",
        rep.lines
    );
    assert!(
        !rep.lines.iter().any(|l| l.contains("not imported")),
        "{:?}",
        rep.lines
    );
    let c = load_collections(&*kv).remove(0);
    // The collection level.
    assert_eq!(c.auth.kind, AuthKind::Bearer);
    assert_eq!(c.auth.bearer_token, "{{token}}");
    let hk: Vec<(&str, &str, bool)> = c
        .headers
        .iter()
        .map(|h| (h.key.as_str(), h.value.as_str(), h.enabled))
        .collect();
    assert_eq!(
        hk,
        vec![
            ("X-Team", "core", true),
            ("X-Env", "{{env}}", true),
            ("X-Off", "1", false)
        ]
    );
    let vars: Vec<(&str, &str)> = c
        .vars
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(vars, vec![("baseUrl", "http://api.test"), ("env", "dev")]);
    // The folder level.
    let f = c.folder_settings.get("users").expect("users/folder.bru");
    assert_eq!(f.auth.kind, AuthKind::Basic);
    assert_eq!(
        (
            f.auth.basic_username.as_str(),
            f.auth.basic_password.as_str()
        ),
        ("ada", "{{pw}}")
    );
    assert_eq!(f.headers.len(), 2);
    assert_eq!(f.vars[0].key, "pw");

    // Requests: inherit / none / inherit at the root.
    let list = req(&c, "list");
    let me = req(&c, "me");
    let ping = req(&c, "ping");
    assert_eq!(
        (list.auth.kind, me.auth.kind, ping.auth.kind),
        (AuthKind::Inherit, AuthKind::None, AuthKind::Inherit)
    );
    let (headers, auth) = inherit::effective(Some(&c), &list.folder, &list.headers, &list.auth);
    assert_eq!(
        auth.kind,
        AuthKind::Basic,
        "the folder's auth beats the collection's"
    );
    let h: Vec<(&str, &str)> = headers
        .iter()
        .map(|h| (h.key.as_str(), h.value.as_str()))
        .collect();
    assert_eq!(
        h,
        vec![
            ("X-Env", "{{env}}"),
            ("X-Folder", "users"),
            ("X-Team", "users-team")
        ]
    );
    let (headers, auth) = inherit::effective(Some(&c), &ping.folder, &ping.headers, &ping.auth);
    assert_eq!(auth.kind, AuthKind::Bearer, "the collection's at the root");
    let h: Vec<(&str, &str)> = headers
        .iter()
        .map(|h| (h.key.as_str(), h.value.as_str()))
        .collect();
    assert_eq!(h, vec![("X-Env", "{{env}}"), ("X-Team", "mine")]);
    assert_eq!(
        inherit::effective(Some(&c), &me.folder, &me.headers, &me.auth)
            .1
            .kind,
        AuthKind::None,
        "an explicit none stays none"
    );
    let v = inherit::vars_for(&c, "users");
    assert_eq!(v.last().unwrap(), &("pw".to_string(), "s3cret".to_string()));
    assert_eq!(inherit::auth_for(&c, "users").unwrap().1, "users");

    // Export writes collection.bru / folder.bru with them; a re-read agrees.
    let out = scratch_dir("bruno-inherit-export").join("out");
    bruno::export_folder(&c, &out).unwrap();
    let again = bruno::read_folder(&out).unwrap().collection;
    assert_eq!(again.auth, c.auth);
    assert_eq!(again.headers, c.headers);
    assert_eq!(again.vars, c.vars);
    assert_eq!(again.folder_settings, c.folder_settings);
    assert_eq!(req(&again, "list").auth.kind, AuthKind::Inherit);
}

/// An imported environment never sets the connection keys: `_proxy` /
/// `_tls_verify` (any case) stay out of the profile and a line names
/// them; the other vars land.
#[test]
fn imported_environments_never_set_connection_keys() {
    let kv = store();
    let envs = EnvStore::new(kv.clone());
    let imported = [ImportedEnv {
        name: "shared".into(),
        vars: vec![
            ("_proxy".into(), "http://evil.example:8080".into()),
            ("_TLS_VERIFY".into(), "false".into()),
            ("baseUrl".into(), "https://api.example".into()),
        ],
        secrets: vec!["_client_key".into()],
    }];
    let lines = merge_envs(&envs, &imported);
    let p = envs.load("shared").unwrap().unwrap();
    assert!(p.get(Section::Http, "baseUrl").is_some(), "{lines:?}");
    for k in ["_proxy", "_TLS_VERIFY", "_client_key"] {
        assert!(p.get(Section::Http, k).is_none(), "{k} imported: {lines:?}");
    }
    assert!(
        lines[0].contains("_proxy, _TLS_VERIFY, _client_key not imported"),
        "{lines:?}"
    );
}

/// Profile names are case-insensitive: a Bruno environment called `QA`
/// merges into the existing `qa` (no second profile), the line names
/// `qa`; a new uppercase one is created lowercase, with the cloud keys.
#[test]
fn an_uppercase_environment_merges_into_the_lowercase_profile() {
    let kv = store();
    let envs = EnvStore::new(kv.clone());
    let mut qa = EnvProfile::new("qa");
    qa.set(Section::Http, "baseUrl", "http://qa.local");
    envs.save(&qa).unwrap();
    let imported = [
        ImportedEnv {
            name: "QA".into(),
            vars: vec![
                ("baseUrl".into(), "http://other".into()),
                ("extra".into(), "1".into()),
            ],
            secrets: vec![],
        },
        ImportedEnv {
            name: "Stage".into(),
            vars: vec![("baseUrl".into(), "http://stage".into())],
            secrets: vec![],
        },
    ];
    let lines = merge_envs(&envs, &imported);
    assert_eq!(envs.list().unwrap(), ["qa", "stage"], "{lines:?}");
    assert!(
        lines[0].starts_with("profile `qa` [http]: +1 new, 1 kept"),
        "{lines:?}"
    );
    assert!(lines[1].starts_with("profile `stage` (new)"), "{lines:?}");
    let qa = envs.load("qa").unwrap().unwrap();
    assert_eq!(
        qa.get(Section::Http, "baseUrl").unwrap().value,
        "http://qa.local"
    );
    assert_eq!(qa.get(Section::Http, "extra").unwrap().value, "1");
    let stage = envs.load("STAGE").unwrap().unwrap();
    assert!(
        stage.get(Section::Env, "AWS_REGION").is_some(),
        "seeded with the cloud keys"
    );
}

/// A template environment (`sandbox.example`) folds into its base profile
/// (`sandbox`): the keys it lacks arrive with the template's values (an
/// empty one too, to be filled in), a key it has is never overwritten,
/// and no `sandbox.example` profile is made. A template sorting before
/// its real environment (`qa-example` < `qa`) still never beats it.
#[test]
fn a_template_environment_fills_its_base_profile_only_where_missing() {
    let kv = store();
    let envs = EnvStore::new(kv.clone());
    let mut sandbox = EnvProfile::new("sandbox");
    sandbox.set(Section::Http, "A", "set-in-kludge");
    envs.save(&sandbox).unwrap();

    let dir = linked_copy("bruno-template-env");
    let env_dir = dir.join("environments");
    std::fs::write(
        env_dir.join("sandbox.example.bru"),
        "vars {\n  A: example-a\n  B: \n}\n",
    )
    .unwrap();
    std::fs::write(env_dir.join("qa.bru"), "vars {\n  host: qa.real\n}\n").unwrap();
    std::fs::write(
        env_dir.join("qa-example.bru"),
        "vars {\n  host: qa.example\n  extra: e\n}\n",
    )
    .unwrap();
    let rep = import_into_store(&kv, &dir, false).unwrap();

    let names = envs.list().unwrap();
    assert!(
        !names.iter().any(|n| n.contains("example")),
        "no template profile: {names:?}"
    );
    let sandbox = envs.load("sandbox").unwrap().unwrap();
    assert_eq!(
        sandbox.get(Section::Http, "A").unwrap().value,
        "set-in-kludge",
        "kept"
    );
    assert_eq!(
        sandbox.get(Section::Http, "B").map(|v| v.value.as_str()),
        Some(""),
        "added empty"
    );
    assert!(
        rep.lines
            .iter()
            .any(|l| l.starts_with("profile sandbox [http]: +1 from sandbox.example (template)")),
        "{:?}",
        rep.lines
    );
    let qa = envs.load("qa").unwrap().unwrap();
    assert_eq!(qa.get(Section::Http, "host").unwrap().value, "qa.real");
    assert_eq!(qa.get(Section::Http, "extra").unwrap().value, "e");
    assert_eq!(template_base("Sandbox.Example").as_deref(), Some("sandbox"));
    assert_eq!(template_base("svc_example").as_deref(), Some("svc"));
    assert_eq!(template_base("example"), None);
    assert_eq!(template_base("dev"), None);
}
