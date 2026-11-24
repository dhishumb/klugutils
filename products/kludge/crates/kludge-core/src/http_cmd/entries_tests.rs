//! `kludge http export`, `entries`, `--entry` and the curl import's match
//! (8.1, `docs/plans/http-export-and-entries.md`) over the http verbs'
//! fixture: a temp store, the loopback server recording every request,
//! no server process (`CliEnv::server` false), stdin never read.

use super::tests::{Fixture, Wire};
use super::*;

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn verb(env: &CliEnv, line: &[&str]) -> Out {
    run_verb(env, &args(line))
}

/// Every secret value the `flows` collection reaches.
const SECRETS: [&str; 4] = [
    "k-very-secret-1",
    "cs-hidden-1",
    "lit-bearer-2",
    "lit-api-key-3",
];

/// The fixture plus collection `flows`: folder `runs` holding
/// `executeFlow` (`{{BASE}}/executeFlow/{{FLOW_ID}}`, JSON body, a literal
/// `X-Api-Key`) and `previewFlow` (`{{BASE}}/previewFlow{{FLOW_ID}}`, a
/// literal bearer, `X-Key: {{API_KEY}}` - the profile's secret), and
/// `secured` at the root behind the `JWT` token preset; `health` too.
fn fixture() -> Fixture {
    let fx = Fixture::new();
    let h = |k: &str, v: &str| kludge_tab_http::KvPair {
        key: k.into(),
        value: v.into(),
        enabled: true,
        secret: false,
    };
    let req = |folder: &str, name: &str, method: &str, url: &str| kludge_tab_http::SavedRequest {
        name: name.into(),
        method: method.into(),
        url: url.into(),
        folder: folder.into(),
        timeout_ms: 10_000,
        follow_redirects: true,
        max_redirects: 10,
        ..kludge_tab_http::SavedRequest::default()
    };
    let mut exec = req(
        "runs",
        "executeFlow",
        "POST",
        "{{BASE}}/executeFlow/{{FLOW_ID}}",
    );
    exec.body_kind = kludge_tab_http::BodyKind::Json;
    exec.body = r#"{"flow": "{{FLOW_ID}}"}"#.into();
    exec.headers = vec![h("X-Api-Key", "lit-api-key-3"), h("X-Tenant", "acme")];
    let mut preview = req(
        "runs",
        "previewFlow",
        "POST",
        "{{BASE}}/previewFlow{{FLOW_ID}}",
    );
    preview.auth.kind = kludge_tab_http::AuthKind::Bearer;
    preview.auth.bearer_token = "lit-bearer-2".into();
    preview.headers = vec![h("X-Key", "{{API_KEY}}")];
    let mut secured = req("", "secured", "GET", "{{BASE}}/secured");
    secured.auth.preset = "JWT".into();
    let health = req("", "health", "GET", "{{BASE}}/health");
    let mut c = kludge_tab_http::Collection {
        name: "flows".into(),
        folders: vec!["runs".into()],
        requests: vec![exec, preview, secured, health],
        ..kludge_tab_http::Collection::default()
    };
    c.normalize();
    fx.kv
        .put(
            "http/collections",
            b"flows",
            &serde_json::to_vec(&c).unwrap(),
        )
        .unwrap();
    fx
}

fn wire(fx: &Fixture) -> Vec<Wire> {
    fx.seen.wire.lock().unwrap().clone()
}

/// `kludge http import --curl <cmd> --collection flows --profile local
/// [extra]`: `local` has no `BASE`; resolved or not, `{{BASE}}` absorbs the
/// curl's origin (8.5).
fn import(env: &CliEnv, cmd: &str, extra: &[&str]) -> Out {
    let mut a = vec![
        "import",
        "--curl",
        cmd,
        "--collection",
        "flows",
        "--profile",
        "local",
    ];
    a.extend_from_slice(extra);
    verb(env, &a)
}

const NIGHTLY: &str = "curl -X POST https://api.example.com/v2/executeFlow/1234 \
    -H 'Authorization: Bearer tok-x' -H 'X-Tenant: acme' -H 'X-Run: nightly' \
    -d '{\"flow\": \"1234\", \"mode\": \"nightly\"}'";

/// The curl import's match from the shell: an entry (the stdout line, the
/// JSON shape, the dropped names), the second request's curl, `--replace`,
/// `--dry-run` (nothing saved; no captures and a taken name both exit 0),
/// no captures for real (exit 2), `--entry` with no match and a tie (exit
/// 1), another method (a request).
#[test]
fn the_curl_import_matches_into_entries() {
    let fx = fixture();
    let env = fx.env();
    let out = import(&env, NIGHTLY, &["--entry", "nightly", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        json!({
            "kind": "entry",
            "collection": "flows",
            "matched": "flows/runs/executeFlow",
            "entry": "nightly",
            "vars": {"FLOW_ID": "1234"},
            "headers": ["X-Run"],
            "dropped": ["Authorization", "X-Tenant"],
            "created": true,
            "updated": false,
            "near": null,
        })
    );
    let out = import(&env, NIGHTLY, &["--entry", "nightly"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http import: entry `nightly` exists in flows (--replace overwrites)"]
    );
    let out = import(&env, NIGHTLY, &["--entry", "nightly", "--replace"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.stdout,
        "replaced entry nightly to flows (matches flows/runs/executeFlow; FLOW_ID=1234; 1 header, body)\n"
    );
    // The other request, named by its capture.
    let out = import(&env, "curl -X POST https://h.test/previewFlow77", &[]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.stdout,
        "added entry 77 to flows (matches flows/runs/previewFlow; FLOW_ID=77; no headers)\n"
    );
    // Dry runs: nothing saved, exit 0 even with no captures or a taken name.
    let before = kludge_tab_http::entries::load_all(&*fx.kv);
    let out = import(&env, "curl https://h.test/health", &["--dry-run", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["entry"], serde_json::Value::Null);
    assert_eq!(out.value["matched"], "flows/health");
    assert_eq!(
        (out.value["created"].clone(), out.value["updated"].clone()),
        (json!(false), json!(false))
    );
    let out = import(&env, NIGHTLY, &["--dry-run", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["entry"], "1234");
    let out = import(&env, NIGHTLY, &["--entry", "nightly", "--dry-run"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert!(
        out.stdout.starts_with("would add entry nightly to flows"),
        "{}",
        out.stdout
    );
    assert_eq!(
        kludge_tab_http::entries::load_all(&*fx.kv),
        before,
        "a dry run saves nothing"
    );
    // For real: no captures and no --entry is exit 2, one line.
    let out = import(&env, "curl https://h.test/health", &[]);
    assert_eq!(out.code(), 2);
    assert_eq!(
        out.notes,
        [
            "kludge: http import: the curl matches flows/health but captures nothing - name it with --entry"
        ]
    );
    // --entry with no match: exit 1.
    let out = import(&env, "curl https://h.test/nowhere/1", &["--entry", "x"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http import: the curl matches no request of flows"]
    );
    // 8.5: no match, but one came close - `near` in the dry run's JSON,
    // the same line on stderr, the reason in --entry's refusal; another
    // host under `dev`'s resolved `{{BASE}}` still matches.
    let typo = "curl -X POST https://h.test/executeFlo/1234";
    let out = import(&env, typo, &["--dry-run", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["kind"], "request");
    assert_eq!(
        out.value["near"],
        json!({"path": "flows/runs/executeFlow", "why": "segment 1: executeFlow is not executeFlo"})
    );
    let out = import(&env, typo, &["--dry-run"]);
    assert!(
        out.notes.iter().any(|n| n
            == "http import: not an entry - nearest flows/runs/executeFlow: segment 1: executeFlow is not executeFlo"),
        "{:?}",
        out.notes
    );
    let out = import(&env, typo, &["--entry", "x"]);
    assert_eq!(
        out.notes,
        ["kludge: http import: the curl matches no request of flows (nearest flows/runs/executeFlow: segment 1: executeFlow is not executeFlo)"]
    );
    let out = import(&env, "curl -X PUT https://h.test/executeFlow/1", &["--dry-run", "--json"]);
    assert_eq!(out.value["near"], serde_json::Value::Null);
    let out = verb(
        &env,
        &["import", "--curl", NIGHTLY, "--collection", "flows", "--profile", "dev", "--dry-run", "--json"],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["matched"], "flows/runs/executeFlow", "{}", out.value);
    // --entry with --name: exit 2.
    assert_eq!(
        import(&env, NIGHTLY, &["--entry", "x", "--name", "y"]).code(),
        2
    );
    // Another method: a request, as before - but a flow endpoint's curl
    // (8.9) is a flow of its template whatever the method.
    let out = import(&env, "curl -X PUT https://h.test/health", &["--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["kind"], "request");
    assert_eq!(out.value["path"], "flows/PUT /health");
    let out = import(
        &env,
        "curl -X PUT https://h.test/executeFlow/1",
        &["--dry-run", "--json"],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["kind"], "entry");
    assert_eq!(out.value["matched"], "flows/runs/executeFlow");
    // A tie: exit 1, nothing changed.
    let out = import(&env, "curl -X GET https://h.test/v1/health", &["--json"]);
    assert_eq!(out.code(), 2, "health captures nothing: {:?}", out.notes);
    let mut c: kludge_tab_http::Collection =
        serde_json::from_slice(&fx.kv.get("http/collections", b"flows").unwrap().unwrap()).unwrap();
    let mut twin = c.requests[0].clone();
    twin.name = "twin".into();
    twin.url = "{{BASE}}/executeFlow/{{OTHER}}".into();
    c.requests.push(twin);
    fx.kv
        .put(
            "http/collections",
            b"flows",
            &serde_json::to_vec(&c).unwrap(),
        )
        .unwrap();
    let before = kludge_tab_http::entries::load_all(&*fx.kv);
    let out = import(&env, NIGHTLY, &[]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        [
            "kludge: http import: the curl matches flows/runs/executeFlow and flows/runs/twin - pass --name to import it as a request"
        ]
    );
    assert_eq!(kludge_tab_http::entries::load_all(&*fx.kv), before);
}

/// `entries`: a collection's (rows by name), a request path's (the ones
/// that apply), `--json` the contract's objects, secrets masked unless
/// `--reveal`; unknown targets exit 1; `delete` and its exits; usage 2.
#[test]
fn entries_list_and_delete() {
    let fx = fixture();
    let env = fx.env();
    assert_eq!(import(&env, NIGHTLY, &["--entry", "nightly"]).code(), 0);
    let mut e = kludge_tab_http::entries::Entry::new("flows", "keyed");
    e.vars.insert("API_TOKEN".into(), "tok-entry-9".into());
    e.request = Some("flows/secured".into());
    kludge_tab_http::entries::save(&*fx.kv, e, false).unwrap();
    let out = verb(&env, &["entries", "flows"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.stdout,
        "keyed  API_TOKEN=********  (no headers)\nnightly  FLOW_ID=1234  (1 header, body)\n"
    );
    assert_eq!(
        out.notes,
        ["http entries: secret values masked (--reveal shows them)"]
    );
    let out = verb(&env, &["entries", "flows", "--reveal", "--json"]);
    assert_eq!(out.value[0]["vars"]["API_TOKEN"], "tok-entry-9");
    assert_eq!(out.value[0]["masked"], false);
    // A request path: the entries that apply to it.
    let out = verb(&env, &["entries", "flows/runs/previewFlow", "--json"]);
    let v = &out.value;
    assert_eq!(v.as_array().unwrap().len(), 1);
    for k in [
        "name",
        "collection",
        "request",
        "vars",
        "body",
        "body_kind",
        "headers",
        "saved_at",
        "masked",
    ] {
        assert!(v[0].get(k).is_some(), "{k} in {v}");
    }
    assert_eq!(v[0]["request"], "flows/runs/executeFlow");
    let out = verb(&env, &["entries", "flows/health", "--json"]);
    assert_eq!((out.code(), out.stdout.as_str()), (0, "[]\n"));
    let out = verb(&env, &["entries", "nope"]);
    assert_eq!(out.code(), 1);
    assert!(
        out.notes[0].starts_with("kludge: http entries: no collection `nope`"),
        "{:?}",
        out.notes
    );
    let out = verb(&env, &["entries", "flows/nope"]);
    assert_eq!(out.code(), 1, "{:?}", out.notes);
    assert_eq!(verb(&env, &["entries"]).code(), 2);
    assert_eq!(verb(&env, &["entries", "delete", "flows"]).code(), 2);
    let out = verb(&env, &["entries", "delete", "flows", "nope"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http entries: no entry `nope` in flows (there are: keyed, nightly)"]
    );
    let out = verb(&env, &["entries", "delete", "flows", "NIGHTLY", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value,
        json!({"collection": "flows", "entry": "nightly", "deleted": true})
    );
    assert!(kludge_tab_http::entries::find(&*fx.kv, "flows", "nightly").is_none());
}

/// `show` / `send --entry`: applied (the URL, the body, the header);
/// `show --json` names it; one that does not apply or is not the
/// collection's is exit 1; with `--provider` exit 2.
#[test]
fn show_and_send_take_an_entry() {
    let fx = fixture();
    let env = fx.env();
    assert_eq!(import(&env, NIGHTLY, &["--entry", "nightly"]).code(), 0);
    let out = verb(
        &env,
        &[
            "show",
            "flows/runs/executeFlow",
            "--entry",
            "nightly",
            "--json",
        ],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.value["entry"], "nightly");
    assert!(
        out.value["url"]
            .as_str()
            .unwrap()
            .ends_with("/executeFlow/1234")
    );
    assert!(out.value["body"].as_str().unwrap().contains("nightly"));
    let out = verb(&env, &["show", "flows/runs/executeFlow", "--json"]);
    assert!(out.value.get("entry").is_none(), "no entry, no key");
    let out = verb(&env, &["show", "flows/health", "--entry", "nightly"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["http show: entry `nightly` does not apply to flows/health (it sets FLOW_ID)"]
    );
    let out = verb(&env, &["show", "api/ping", "--entry", "nightly"]);
    assert_eq!(out.code(), 1);
    assert!(
        out.notes[0].contains("no entry `nightly` in api"),
        "{:?}",
        out.notes
    );
    assert_eq!(
        verb(
            &env,
            &[
                "send",
                "flows/runs/executeFlow",
                "--entry",
                "nightly",
                "--provider",
                "p"
            ]
        )
        .code(),
        2
    );
    let out = verb(
        &env,
        &["send", "flows/runs/executeFlow", "--entry", "nightly"],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let w = wire(&fx);
    let last = w.last().unwrap();
    assert_eq!(last.path, "/executeFlow/1234");
    assert_eq!(last.header("x-run"), Some("nightly"));
    assert!(last.body.contains("nightly"));
}

/// `export`: Postman on stdout by default; `--json` without `--out` is
/// exit 2; an unknown collection exit 1 with the names; `--out` writes
/// 0644 with the stderr line and the JSON shape; an existing file is exit
/// 1 and left as it was unless `--force`; curl passes `sh -n`; neither
/// holds a secret value; the Postman file imports back with its entries.
#[test]
fn export_writes_no_secret_and_never_clobbers() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture();
    let env = fx.env();
    assert_eq!(import(&env, NIGHTLY, &["--entry", "nightly"]).code(), 0);
    let out = verb(&env, &["export", "flows"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert!(out.notes.is_empty());
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["info"]["name"], "flows");
    assert_eq!(verb(&env, &["export", "flows", "--json"]).code(), 2);
    assert_eq!(
        verb(&env, &["export", "flows", "--out", "-", "--json"]).code(),
        2
    );
    assert_eq!(
        verb(&env, &["export", "flows", "--format", "bruno"]).code(),
        2
    );
    let out = verb(&env, &["export", "nope"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http export: no collection `nope` (there are: api, flows, providers)"]
    );
    // A file.
    let out = verb(&env, &["export", "flows", "--out", "flows.json", "--json"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let file = fx.dir.join("flows.json");
    assert_eq!(
        out.value,
        json!({
            "collection": "flows",
            "format": "postman",
            "path": file.to_string_lossy(),
            "requests": 4,
            "folders": 1,
            "entries": 1,
            "vars": out.value["vars"].clone(),
            "secrets_omitted": ["API_KEY", "JWT_TOKEN", "KLUDGE_TOKEN", "X_API_KEY"],
        })
    );
    assert_eq!(
        out.notes,
        ["exported flows: 4 requests, 1 folders, 1 entries -> flows.json"]
    );
    let vars: Vec<&str> = out.value["vars"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for want in ["API_KEY", "BASE", "FLOW_ID", "JWT_TOKEN"] {
        assert!(vars.contains(&want), "{want} in {vars:?}");
    }
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
    let pm = std::fs::read_to_string(&file).unwrap();
    // Exists: exit 1, untouched; --force replaces.
    std::fs::write(&file, "keep me").unwrap();
    let out = verb(&env, &["export", "flows", "--out", "flows.json"]);
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http export: flows.json exists (--force overwrites)"]
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep me");
    let out = verb(&env, &["export", "flows", "--out", "flows.json", "--force"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), pm);
    // No temp file left beside it.
    let left: Vec<String> = std::fs::read_dir(&fx.dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("kludge-export"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    // curl.
    let out = verb(
        &env,
        &["export", "flows", "--format", "curl", "--out", "flows.sh"],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let sh = std::fs::read_to_string(fx.dir.join("flows.sh")).unwrap();
    let st = std::process::Command::new("sh")
        .arg("-n")
        .arg(fx.dir.join("flows.sh"))
        .status()
        .unwrap();
    assert!(st.success(), "sh -n:\n{sh}");
    assert!(
        sh.contains("# flows/runs/executeFlow - entry nightly"),
        "{sh}"
    );
    for text in [&pm, &sh] {
        for s in SECRETS {
            assert!(!text.contains(s), "{s} leaked:\n{text}");
        }
    }
    // The Postman file into a fresh store: its entry comes back.
    let fresh_dir = fx.dir.join("fresh");
    std::fs::create_dir_all(&fresh_dir).unwrap();
    let fresh: Arc<dyn KvStore> =
        Arc::new(kludge_storage::SqliteStore::open(fresh_dir.join("kludge.db")).unwrap());
    kludge_tab_http::import::import_into_store(&fresh, &file, false).unwrap();
    let back = kludge_tab_http::entries::load_for(&*fresh, "flows");
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].name, "nightly");
    assert_eq!(
        back[0].vars.get("FLOW_ID").map(String::as_str),
        Some("1234")
    );
    assert_eq!(
        back[0].headers.get("X-Run").map(String::as_str),
        Some("nightly")
    );
}

/// `export --format hurl`: on stdout like the others; `--out` writes 0644
/// with the stderr line and the JSON shape (`format: "hurl"`); an existing
/// file is exit 1 and left as it was, `--force` replaces it; no secret
/// value and no `kludge_*` variable in the file; the entry's block carries
/// `[Options] variable:`; `--format HURL` parses, `--format bruno` is exit 2.
#[test]
fn export_hurl_writes_no_secret_and_never_clobbers() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture();
    let env = fx.env();
    assert_eq!(import(&env, NIGHTLY, &["--entry", "nightly"]).code(), 0);
    let out = verb(&env, &["export", "flows", "--format", "HURL"]);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert!(out.notes.is_empty());
    assert!(
        out.stdout
            .starts_with("# kludge http export: flows (hurl), "),
        "{}",
        out.stdout
    );
    let out = verb(
        &env,
        &[
            "export",
            "flows",
            "--format",
            "hurl",
            "--out",
            "flows.hurl",
            "--json",
        ],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let file = fx.dir.join("flows.hurl");
    assert_eq!(
        out.value,
        json!({
            "collection": "flows",
            "format": "hurl",
            "path": file.to_string_lossy(),
            "requests": 4,
            "folders": 1,
            "entries": 1,
            "vars": out.value["vars"].clone(),
            "secrets_omitted": ["API_KEY", "JWT_TOKEN", "KLUDGE_TOKEN", "X_API_KEY"],
        })
    );
    assert_eq!(
        out.notes,
        ["exported flows: 4 requests, 1 folders, 1 entries -> flows.hurl"]
    );
    let vars: Vec<&str> = out.value["vars"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for want in ["API_KEY", "BASE", "FLOW_ID", "FLOW_ID_nightly", "JWT_TOKEN"] {
        assert!(vars.contains(&want), "{want} in {vars:?}");
    }
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
    let hurl = std::fs::read_to_string(&file).unwrap();
    for s in SECRETS {
        assert!(!hurl.contains(s), "{s} leaked:\n{hurl}");
    }
    for v in [
        "kludge_token",
        "kludge_password",
        "kludge_api_key",
        "kludge_secret",
    ] {
        assert!(!hurl.contains(v), "{v} in:\n{hurl}");
    }
    assert!(hurl.contains("--secret JWT_TOKEN=..."), "{hurl}");
    let entry = hurl
        .split("# flows/runs/executeFlow - entry nightly\n")
        .nth(1)
        .expect("the entry block");
    assert!(
        entry.starts_with("POST {{BASE}}/executeFlow/{{FLOW_ID_nightly}}\n"),
        "{hurl}"
    );
    assert!(entry.contains("variable: FLOW_ID_nightly=1234\n"), "{hurl}");
    // Exists: exit 1, untouched; --force replaces.
    std::fs::write(&file, "keep me").unwrap();
    let out = verb(
        &env,
        &["export", "flows", "--format", "hurl", "--out", "flows.hurl"],
    );
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: http export: flows.hurl exists (--force overwrites)"]
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep me");
    let out = verb(
        &env,
        &[
            "export",
            "flows",
            "--format",
            "hurl",
            "--out",
            "flows.hurl",
            "--force",
        ],
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let again = std::fs::read_to_string(&file).unwrap();
    // The same file but its date line.
    let body = |t: &str| t.lines().skip(1).collect::<Vec<_>>().join("\n");
    assert_eq!(body(&again), body(&hurl));
    let out = verb(&env, &["export", "flows", "--format", "bruno"]);
    assert_eq!(out.code(), 2);
}
