//! Plan test 5: the Insomnia and HAR fixtures import; the Postman and
//! OpenAPI exports have their formats' JSON shape and import back.

use serde_json::Value;

use crate::import::{self, Format as ImportFormat, blank_request, kv};
use crate::inherit::FolderSettings;
use crate::test_support::fixture;
use crate::{ApiKeyLocation, Auth, AuthKind, BodyKind, Collection, Example, MultipartRow};

#[test]
fn the_insomnia_fixture_imports() {
    let (format, imp) = import::read(&fixture("insomnia-v4.json")).unwrap();
    assert_eq!(format, ImportFormat::Insomnia);
    let c = &imp.collection;
    assert_eq!(c.name, "Shop API");
    assert_eq!(c.folders, vec!["orders", "orders/admin"]);
    let vars: Vec<(&str, &str)> = c
        .vars
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert!(vars.contains(&("baseUrl", "https://shop.example.com")));
    assert!(vars.contains(&("api.version", "v2")), "{vars:?}");
    assert_eq!(imp.envs.len(), 1);
    assert_eq!(imp.envs[0].name, "staging");
    assert!(
        imp.envs[0]
            .vars
            .contains(&("token".into(), "stage-token".into()))
    );
    let req = |n: &str| c.requests.iter().find(|r| r.name == n).unwrap();
    let list = req("list orders");
    assert_eq!(
        (list.folder.as_str(), list.method.as_str()),
        ("orders", "GET")
    );
    assert_eq!(list.url, "{{baseUrl}}/{{api.version}}/orders");
    assert_eq!(list.params[0], kv("page", "1", true));
    assert_eq!(list.params[1], kv("debug", "true", false));
    assert_eq!(
        (list.auth.kind, list.auth.bearer_token.as_str()),
        (AuthKind::Bearer, "{{token}}")
    );
    assert_eq!(list.notes, "Lists the orders.");
    let create = req("create order");
    assert_eq!(create.body_kind, BodyKind::Json);
    assert!(create.body.contains("\"sku\": \"A1\""), "{}", create.body);
    assert_eq!(
        (create.auth.kind, create.auth.basic_password.as_str()),
        (AuthKind::Basic, "{{pw}}")
    );
    assert!(create.pre_script.contains("insomnia.environment.set"));
    let refund = req("refund");
    assert_eq!(refund.folder, "orders/admin");
    assert_eq!(refund.body_kind, BodyKind::Form);
    assert_eq!(refund.body_form[1], kv("reason", "damaged", true));
    assert_eq!(
        (refund.auth.kind, refund.auth.api_key_in),
        (AuthKind::ApiKey, ApiKeyLocation::Header)
    );
    let up = req("upload invoice");
    assert_eq!(
        (up.method.as_str(), up.body_kind),
        ("PUT", BodyKind::Multipart)
    );
    assert!(up.body_multipart[1].is_file && up.body_multipart[1].value == "/tmp/invoice.pdf");
    assert_eq!(
        (up.auth.kind, up.auth.aws_region.as_str()),
        (AuthKind::AwsV4, "eu-west-1")
    );
    let gql = req("products");
    assert_eq!(gql.body_kind, BodyKind::GraphQL);
    assert_eq!(gql.body, "{ products { id } }");
    assert!(gql.body_variables.contains("\"first\": 10"));
    assert_eq!(gql.auth.kind, AuthKind::Digest);
    assert!(
        imp.notes.iter().any(|n| n.contains("template tag")),
        "{:?}",
        imp.notes
    );
}

#[test]
fn the_har_fixture_imports() {
    let (format, imp) = import::read(&fixture("har-1.2.har")).unwrap();
    assert_eq!(format, ImportFormat::Har);
    let c = &imp.collection;
    assert_eq!(c.name, "Example store");
    let names: Vec<&str> = c.requests.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "GET /api/items",
            "POST /api/items",
            "POST /login",
            "GET /api/items (2)"
        ]
    );
    let first = &c.requests[0];
    assert_eq!(first.url, "https://store.example.com/api/items");
    assert_eq!(
        first.params,
        vec![kv("limit", "2", true), kv("sort", "name", true)]
    );
    let hdrs: Vec<&str> = first.headers.iter().map(|h| h.key.as_str()).collect();
    assert_eq!(
        hdrs,
        vec!["Accept", "X-Client"],
        "pseudo / host / encoding dropped"
    );
    assert_eq!(first.examples.len(), 1);
    assert_eq!(
        (first.examples[0].status, first.examples[0].body.as_str()),
        (200, "[{\"id\":1},{\"id\":2}]")
    );
    let post = &c.requests[1];
    assert_eq!(post.body_kind, BodyKind::Json);
    assert!(
        post.headers.is_empty(),
        "content-type / length go with the body kind"
    );
    assert!(post.examples.is_empty(), "a base64 body is left out");
    let login = &c.requests[2];
    assert_eq!(login.body_kind, BodyKind::Form);
    assert_eq!(
        login.body_form,
        vec![kv("user", "ada", true), kv("remember", "1", true)]
    );
}

/// A collection exercising every body kind, auth kind, folder settings,
/// path params, docs, scripts and an example.
fn sample() -> Collection {
    let mut c = Collection {
        name: "Round trip".into(),
        vars: vec![kv("baseUrl", "https://api.example.com", true)],
        folders: vec!["users".into(), "users/admin".into()],
        auth: Auth {
            kind: AuthKind::Bearer,
            bearer_token: "{{token}}".into(),
            ..Auth::default()
        },
        pre_script: "bru.setVar('c', 1);".into(),
        ..Collection::default()
    };
    c.folder_settings.insert(
        "users".into(),
        FolderSettings {
            pre_script: "bru.setVar('f', 1);".into(),
            ..FolderSettings::default()
        },
    );
    let mut get = blank_request("get user", "GET");
    get.folder = "users".into();
    get.url = "{{baseUrl}}/users/:id".into();
    get.params = vec![kv(":id", "42", true), kv("expand", "roles", true)];
    get.headers = vec![kv("Accept", "application/json", true)];
    get.auth.kind = AuthKind::Inherit;
    get.notes = "Returns one user.".into();
    get.post_script = "test('ok', () => expect(res.getStatus()).to.equal(200));".into();
    get.examples = vec![Example {
        name: "found".into(),
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: r#"{"id":42}"#.into(),
        saved_at: 0,
    }];
    let mut create = blank_request("create user", "POST");
    create.folder = "users".into();
    create.url = "{{baseUrl}}/users".into();
    create.body_kind = BodyKind::Json;
    create.body = r#"{"name":"Ada"}"#.into();
    create.auth = Auth {
        kind: AuthKind::Basic,
        basic_username: "ada".into(),
        basic_password: "pw".into(),
        ..Auth::default()
    };
    let mut form = blank_request("login", "POST");
    form.folder = "users/admin".into();
    form.url = "https://auth.example.com/login".into();
    form.body_kind = BodyKind::Form;
    form.body_form = vec![kv("user", "ada", true), kv("debug", "1", false)];
    form.auth = Auth {
        kind: AuthKind::ApiKey,
        api_key_name: "key".into(),
        api_key_value: "{{k}}".into(),
        api_key_in: ApiKeyLocation::Query,
        ..Auth::default()
    };
    let mut up = blank_request("upload", "PUT");
    up.url = "{{baseUrl}}/files".into();
    up.body_kind = BodyKind::Multipart;
    up.body_multipart = vec![
        MultipartRow {
            enabled: true,
            name: "note".into(),
            value: "hi".into(),
            is_file: false,
            content_type: String::new(),
        },
        MultipartRow {
            enabled: true,
            name: "file".into(),
            value: "/tmp/a.bin".into(),
            is_file: true,
            content_type: String::new(),
        },
    ];
    up.auth = Auth {
        kind: AuthKind::AwsV4,
        aws_access_key_id: "AK".into(),
        aws_secret_access_key: "SK".into(),
        aws_region: "us-east-1".into(),
        aws_service: "s3".into(),
        ..Auth::default()
    };
    let mut gql = blank_request("query", "POST");
    gql.url = "{{baseUrl}}/graphql".into();
    gql.body_kind = BodyKind::GraphQL;
    gql.body = "{ me { id } }".into();
    gql.body_variables = "{\"a\": 1}".into();
    gql.auth = Auth {
        kind: AuthKind::Digest,
        basic_username: "u".into(),
        basic_password: "p".into(),
        ..Auth::default()
    };
    let mut ws = blank_request("socket", "WS");
    ws.url = "wss://x/ws".into();
    c.requests = vec![get, create, form, up, gql, ws];
    c
}

fn postman_items(v: &Value, out: &mut Vec<Value>) {
    for it in v.as_array().unwrap() {
        if let Some(children) = it.get("item") {
            assert!(it["name"].is_string());
            postman_items(children, out);
        } else {
            out.push(it.clone());
        }
    }
}

/// The Postman v2.1 shape: `info` with the schema URL, an `item` tree of
/// folders and requests (`request.method` / `url.raw`), auth objects
/// `{type, <type>: [{key, value}]}`; and it reads back.
#[test]
fn the_postman_export_has_the_v21_shape_and_reimports() {
    let c = sample();
    let text = super::postman::export(&c);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        v["info"]["schema"],
        "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
    );
    assert_eq!(v["info"]["name"], "Round trip");
    assert!(v["info"]["_postman_id"].as_str().unwrap().len() == 36);
    let mut reqs = Vec::new();
    postman_items(&v["item"], &mut reqs);
    assert_eq!(reqs.len(), 5, "the WebSocket one is left out");
    for r in &reqs {
        assert!(r["request"]["method"].is_string(), "{r}");
        assert!(r["request"]["url"]["raw"].is_string(), "{r}");
        if let Some(a) = r["request"].get("auth") {
            let ty = a["type"].as_str().unwrap();
            if ty != "noauth" {
                assert!(
                    a[ty]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|x| x["key"].is_string()),
                    "{a}"
                );
            }
        }
    }
    assert_eq!(v["auth"]["type"], "bearer");
    assert_eq!(v["variable"][0]["key"], "baseUrl");

    // Back through the importer.
    let imp = import::postman::parse(&text).unwrap();
    let back = &imp.collection;
    assert_eq!(back.name, c.name);
    assert_eq!(back.folders, c.folders);
    assert_eq!(back.vars, c.vars);
    assert_eq!(back.pre_script, c.pre_script);
    assert_eq!(
        back.folder_settings["users"].pre_script,
        "bru.setVar('f', 1);"
    );
    let find = |n: &str| back.requests.iter().find(|r| r.name == n).unwrap();
    for orig in c.requests.iter().filter(|r| r.method != "WS") {
        let r = find(&orig.name);
        assert_eq!(
            (r.method.as_str(), r.folder.as_str(), r.url.as_str()),
            (
                orig.method.as_str(),
                orig.folder.as_str(),
                orig.url.as_str()
            ),
            "{}",
            orig.name
        );
        assert_eq!(r.body_kind, orig.body_kind, "{}", orig.name);
    }
    let g = find("get user");
    assert!(g.params.contains(&kv(":id", "42", true)), "{:?}", g.params);
    assert!(g.params.contains(&kv("expand", "roles", true)));
    assert_eq!(
        g.auth.kind,
        AuthKind::Bearer,
        "Inherit reads back as the collection's"
    );
    assert_eq!(g.notes, "Returns one user.");
    assert_eq!(g.examples[0].body, r#"{"id":42}"#);
    assert!(g.post_script.contains("test('ok'"));
    assert_eq!(find("create user").auth.basic_password, "pw");
    let l = find("login");
    assert_eq!(l.body_form, c.requests[2].body_form);
    assert_eq!(
        (l.auth.api_key_in, l.auth.api_key_value.as_str()),
        (ApiKeyLocation::Query, "{{k}}")
    );
    let u = find("upload");
    assert_eq!(u.body_multipart, c.requests[3].body_multipart);
    assert_eq!(
        (u.auth.kind, u.auth.aws_service.as_str()),
        (AuthKind::AwsV4, "s3")
    );
    let q = find("query");
    assert_eq!(
        (q.body.as_str(), q.auth.kind),
        ("{ me { id } }", AuthKind::Digest)
    );
}

/// The OpenAPI 3 shape: `openapi` 3.x, `info.title` / `version`, paths
/// starting `/` with `{param}`s declared as path parameters, every
/// operation with `responses`, security schemes declared; and it reads
/// back through the OpenAPI importer.
#[test]
fn the_openapi_export_has_the_3x_shape_and_reimports() {
    let c = sample();
    let text = super::openapi::export(&c);
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["openapi"].as_str().unwrap().starts_with("3."));
    assert_eq!(v["info"]["title"], "Round trip");
    assert!(v["info"]["version"].is_string());
    assert_eq!(v["servers"][0]["url"], "{baseUrl}");
    assert_eq!(
        v["servers"][0]["variables"]["baseUrl"]["default"],
        "https://api.example.com"
    );
    let paths = v["paths"].as_object().unwrap();
    let mut ops = 0;
    for (p, item) in paths {
        assert!(p.starts_with('/'), "{p}");
        for (m, op) in item.as_object().unwrap() {
            if m == "servers" {
                continue;
            }
            ops += 1;
            assert!(
                op["responses"].as_object().is_some_and(|r| !r.is_empty()),
                "{p} {m}"
            );
            assert!(op["operationId"].is_string());
            // Every {param} in the path is a declared path parameter.
            for seg in p.split('/').filter(|s| s.starts_with('{')) {
                let name = seg.trim_matches(['{', '}']);
                assert!(
                    op["parameters"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x["name"] == name && x["in"] == "path"),
                    "{p} {m}: {name}"
                );
            }
            if let Some(sec) = op.get("security") {
                let name = sec[0].as_object().unwrap().keys().next().unwrap();
                assert!(
                    v["components"]["securitySchemes"].get(name).is_some(),
                    "{name}"
                );
            }
        }
    }
    assert_eq!(ops, 5);
    let get = &paths["/users/{id}"]["get"];
    assert_eq!(get["tags"][0], "users");
    assert_eq!(get["security"][0]["bearerAuth"], serde_json::json!([]));
    assert_eq!(
        get["responses"]["200"]["content"]["application/json"]["example"]["id"],
        42
    );
    assert_eq!(
        paths["/users"]["post"]["requestBody"]["content"]["application/json"]["example"]["name"],
        "Ada"
    );
    // The other base keeps its own server.
    assert_eq!(
        paths["/login"]["servers"][0]["url"],
        "https://auth.example.com"
    );
    assert_eq!(paths["/files"]["put"]["x-kludge-auth"], "aws-sigv4");

    let imp = import::openapi::parse(&text).unwrap();
    let back = &imp.collection;
    assert_eq!(back.requests.len(), 5);
    let find = |n: &str| back.requests.iter().find(|r| r.name == n).unwrap();
    let g = find("get user");
    assert_eq!(
        (g.method.as_str(), g.url.as_str()),
        ("GET", "{{baseUrl}}/users/{{id}}")
    );
    assert_eq!(g.folder, "users");
    assert_eq!(find("create user").body_kind, BodyKind::Json);
    assert_eq!(find("upload").method, "PUT");
}

/// `X` in the tree: the format picker, then the path; the files land.
#[test]
fn x_exports_postman_and_openapi_files() {
    use crate::test_support::{keys, settle};
    let rt = crate::test_support::net_rt();
    let kv_store: std::sync::Arc<dyn kludge_storage::KvStore> =
        std::sync::Arc::new(crate::test_support::MemKv::default());
    import::save_row(&*kv_store, &sample()).unwrap();
    let dir = import::scratch_dir("export-x");
    let ctx = kludge_tab_api::SessionCtx::new(dir.clone(), String::new());
    let mut t = crate::HttpTab::new(kv_store, rt.handle().clone(), &ctx);
    t.apply_tree_start(kludge_config::TreeStart::Open);
    keys(&mut t, "X");
    assert!(matches!(t.popup, Some(crate::popup::Popup::Pick { .. })));
    let sc = crate::test_support::screen(&mut t, 140, 40);
    assert!(
        sc.contains("Postman v2.1") && sc.contains("OpenAPI 3"),
        "{sc}"
    );
    keys(&mut t, "2\n");
    assert!(settle(&mut t, |t| t.tree.jobs == 0 && t.status.is_some()));
    let pm = dir.join("Round-trip.postman_collection.json");
    assert!(pm.is_file(), "{:?}", t.status.as_ref().map(|s| s.0.clone()));
    assert!(import::read(&pm).is_ok_and(|(f, _)| f == ImportFormat::Postman));
    keys(&mut t, "X3\n");
    assert!(settle(&mut t, |t| t.tree.jobs == 0
        && dir.join("Round-trip.openapi.json").is_file()));
    // Never over a file: the form stays with the reason.
    keys(&mut t, "X2\n");
    assert!(matches!(t.popup, Some(crate::popup::Popup::Form { .. })));
    assert!(t.status.as_ref().is_some_and(|s| s.0.contains("exists")));
    keys(&mut t, "\x1b");
    // 1 is the Bruno folder form.
    keys(&mut t, "X1");
    assert!(t.tree.form.is_some());
}

/// `X` -> hurl: the picker's fourth row, the path form (`<name>.hurl`),
/// the file written off the key path equal to `hurl_plan`'s text for the
/// collection, no profile value or literal credential in it, the script's
/// warning in the status, and an existing path refused.
#[test]
fn x_exports_the_collection_as_hurl_without_a_profile_value() {
    use crate::test_support::{keys, settle};
    use kludge_storage::{EnvStore, Section};
    use kludge_tab_api::Tab;
    const TOKEN: &str = "s3cr3t-tok-4711";
    const PASSWORD: &str = "hunter2-pw-4711";
    const BASE: &str = "https://h.example.test/api-4711";
    let rt = crate::test_support::net_rt();
    let kv_store: std::sync::Arc<dyn kludge_storage::KvStore> =
        std::sync::Arc::new(crate::test_support::MemKv::default());
    let envs = EnvStore::new(kv_store.clone());
    envs.seed_defaults().unwrap();
    let mut dev = envs.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "base", BASE);
    dev.set(Section::Http, "tok", TOKEN);
    envs.save(&dev).unwrap();
    let mut c = Collection {
        name: "Hurl me".into(),
        ..Collection::default()
    };
    let mut users = blank_request("users", "GET");
    users.url = "{{base}}/users".into();
    users.auth = Auth {
        kind: AuthKind::Bearer,
        bearer_token: "{{tok}}".into(),
        ..Auth::default()
    };
    let mut login = blank_request("login", "POST");
    login.url = "{{base}}/login".into();
    login.auth = Auth {
        kind: AuthKind::Basic,
        basic_username: "ada".into(),
        basic_password: PASSWORD.into(),
        ..Auth::default()
    };
    login.pre_script = "bru.setVar('n', 1);".into();
    c.requests = vec![users, login];
    c.normalize();
    import::save_row(&*kv_store, &c).unwrap();
    let dir = import::scratch_dir("export-hurl");
    let ctx = kludge_tab_api::SessionCtx::new(dir.clone(), String::new());
    let mut t = crate::HttpTab::new(kv_store, rt.handle().clone(), &ctx);
    t.apply_tree_start(kludge_config::TreeStart::Open);
    t.profile_changed("dev");
    assert!(settle(&mut t, |t| !t.env_loading()));
    // The profile is live: the tab resolves the values the file must not hold.
    assert_eq!(t.resolve_vars("{{tok}}"), TOKEN);

    keys(&mut t, "X");
    let sc = crate::test_support::screen(&mut t, 140, 40);
    assert!(sc.contains("hurl file (.hurl"), "{sc}");
    keys(&mut t, "4");
    let Some(crate::popup::Popup::Form { form, .. }) = &t.popup else {
        panic!("no path form");
    };
    assert_eq!(form.value(0), "Hurl-me.hurl");
    keys(&mut t, "\n");
    let file = dir.join("Hurl-me.hurl");
    assert!(settle(&mut t, |t| t.tree.jobs == 0 && t.status.is_some()));
    let text = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("{e}: {:?}", t.status.as_ref().map(|s| s.0.clone())));
    let (want, _) = t.hurl_plan("Hurl me").unwrap();
    assert_eq!(text, want.text);
    assert!(text.contains("GET {{base}}/users"), "{text}");
    assert!(text.contains("POST {{base}}/login"), "{text}");
    for secret in [TOKEN, PASSWORD, BASE] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    let st = t.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    assert!(
        st.starts_with(&format!("exported 2 request(s) to {}", file.display())),
        "{st}"
    );
    assert!(
        st.contains(", 1 warning: Hurl me/login: 1 script(s)"),
        "{st}"
    );

    // Never over a file: the form stays with the reason.
    keys(&mut t, "X4\n");
    assert!(matches!(t.popup, Some(crate::popup::Popup::Form { .. })));
    assert!(t.status.as_ref().is_some_and(|s| s.0.contains("exists")));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), want.text);
    let _ = std::fs::remove_dir_all(&dir);
}
