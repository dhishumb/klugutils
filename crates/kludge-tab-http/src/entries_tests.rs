//! Entries and the safe export end to end (8.1, the contract's "Tests
//! that must pass"): the export holds no secret value and imports back
//! with its entries, the apply order, the picker's keys.

use std::sync::{Arc, Mutex};

use kludge_storage::{EnvStore, KvStore, Section};

use crate::entries::{self, Entry};
use crate::export::{CollectionFormat, export_collection_headless};
use crate::test_support::{MemKv, Req, keys, net_rt, respond, serve, settle};
use crate::{Auth, AuthKind, BodyKind, Collection, HeadlessReq, HttpTab};

/// Every secret value the fixture holds - none may leave in an export.
const SECRETS: [&str; 5] = [
    "lit-bearer-secret",
    "hdr-secret-value",
    "prof-secret-value",
    "coll-secret-pw",
    "entry-secret-tok",
];

/// Collection `flows`: folder `runs` with a token preset `JWT` (its
/// `executeFlow` inherits it), `previewFlow` at the root with a literal
/// bearer and a secret header, `health`; a secret collection var; profile
/// `dev` with `BASE` and a secret `API_TOKEN` the requests read; entry
/// `nightly` (FLOW_ID, a header, a body, a secret var).
fn fixture(base: &str) -> Arc<dyn KvStore> {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let envs = EnvStore::new(kv.clone());
    envs.seed_defaults().unwrap();
    let mut dev = envs.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "BASE", base);
    dev.set(Section::Http, "API_TOKEN", "prof-secret-value");
    dev.set(Section::Http, "UNUSED_PLAIN", "nobody-reads-me");
    dev.set(Section::Http, "FLOW_ID", "1");
    envs.save(&dev).unwrap();
    let mut c = Collection {
        name: "flows".into(),
        folders: vec!["runs".into()],
        vars: vec![crate::import::kv(
            "SESSION_PASSWORD",
            "coll-secret-pw",
            true,
        )],
        ..Collection::default()
    };
    c.folder_settings.insert(
        "runs".into(),
        crate::inherit::FolderSettings {
            auth: Auth {
                preset: "JWT".into(),
                ..Auth::default()
            },
            ..Default::default()
        },
    );
    let mut exec = crate::import::blank_request("executeFlow", "POST");
    exec.folder = "runs".into();
    exec.url = "{{BASE}}/executeFlow/{{FLOW_ID}}".into();
    exec.auth.kind = AuthKind::Inherit;
    exec.body_kind = BodyKind::Json;
    exec.body = "{\"flow\": \"{{FLOW_ID}}\", \"pw\": \"{{SESSION_PASSWORD}}\"}".into();
    exec.headers = vec![crate::import::kv("X-Token", "{{API_TOKEN}}", true)];
    let mut preview = crate::import::blank_request("previewFlow", "POST");
    preview.url = "{{BASE}}/previewFlow{{FLOW_ID}}".into();
    preview.auth = Auth {
        kind: AuthKind::Bearer,
        bearer_token: "lit-bearer-secret".into(),
        ..Auth::default()
    };
    preview.headers = vec![crate::import::kv("X-Api-Key", "hdr-secret-value", true)];
    let mut health = crate::import::blank_request("health", "GET");
    health.url = "{{BASE}}/health".into();
    c.requests = vec![exec, preview, health];
    crate::import::save_row(&*kv, &c).unwrap();
    let mut e = Entry::new("flows", "nightly");
    e.vars.insert("FLOW_ID".into(), "1234".into());
    e.vars.insert("RUN_TOKEN".into(), "entry-secret-tok".into());
    e.headers.insert("X-Tenant".into(), "acme".into());
    e.body = Some("{\"flow\": \"1234\", \"mode\": \"nightly\"}".into());
    e.body_kind = Some("json".into());
    entries::save(&*kv, e, false).unwrap();
    kv
}

fn req() -> HeadlessReq {
    HeadlessReq {
        profile: "dev".into(),
        cwd: std::env::temp_dir(),
        ..HeadlessReq::default()
    }
}

fn scratch(tag: &str) -> std::path::PathBuf {
    crate::import::scratch_dir(tag)
}

/// The Postman file and the curl script hold none of the fixture's
/// secret values; `secrets_omitted` names them; the Postman file imports
/// back into a fresh store with its entry; the script passes `sh -n`.
#[test]
fn the_export_holds_no_secret_and_imports_back_with_its_entries() {
    let rt = net_rt();
    let kv = fixture("https://h.test/api");
    let pm = export_collection_headless(
        kv.clone(),
        rt.handle().clone(),
        &req(),
        "FLOWS",
        CollectionFormat::Postman,
    )
    .unwrap();
    let sh = export_collection_headless(
        kv.clone(),
        rt.handle().clone(),
        &req(),
        "flows",
        CollectionFormat::Curl,
    )
    .unwrap();
    for text in [&pm.text, &sh.text] {
        for s in SECRETS {
            assert!(!text.contains(s), "{s} leaked:\n{text}");
        }
        assert!(
            !text.contains("nobody-reads-me"),
            "an unused profile var:\n{text}"
        );
    }
    for name in [
        "API_TOKEN",
        "JWT_TOKEN",
        "KLUDGE_TOKEN",
        "RUN_TOKEN",
        "SESSION_PASSWORD",
        "X_API_KEY",
    ] {
        assert!(
            pm.secrets_omitted.iter().any(|s| s == name),
            "{name}: {:?}",
            pm.secrets_omitted
        );
        assert!(
            sh.secrets_omitted.iter().any(|s| s == name),
            "{name}: {:?}",
            sh.secrets_omitted
        );
    }
    assert_eq!(
        (pm.collection.as_str(), pm.requests, pm.folders, pm.entries),
        ("flows", 3, 1, 1)
    );
    for v in ["BASE", "FLOW_ID", "API_TOKEN", "JWT_TOKEN"] {
        assert!(pm.vars.iter().any(|x| x == v), "{v}: {:?}", pm.vars);
        assert!(sh.vars.iter().any(|x| x == v), "{v}: {:?}", sh.vars);
    }
    assert!(!pm.vars.iter().any(|x| x == "UNUSED_PLAIN"));
    // Postman: the preset as Bearer {{JWT_TOKEN}} on the folder, the entry
    // as an example on both FLOW_ID requests, marked `_kludge`.
    let v: serde_json::Value = serde_json::from_str(&pm.text).unwrap();
    assert_eq!(v["item"][0]["auth"]["bearer"][0]["value"], "{{JWT_TOKEN}}");
    let exec = &v["item"][0]["item"][0];
    assert_eq!(exec["response"][0]["_kludge"]["entry"], "nightly");
    assert_eq!(exec["response"][0]["_kludge"]["vars"]["FLOW_ID"], "1234");
    assert_eq!(exec["response"][0]["_kludge"]["vars"]["RUN_TOKEN"], "");
    assert!(
        exec["response"][0]["originalRequest"]["url"]["raw"]
            .as_str()
            .unwrap()
            .ends_with("/executeFlow/1234")
    );
    assert_eq!(v["item"][1]["response"][0]["name"], "nightly");
    // The curl script: the header and the entry's block, sh -n clean.
    assert!(
        sh.text
            .starts_with("#!/bin/sh\n# kludge http export: flows (curl), ")
    );
    assert!(sh.text.contains("\n# flows/runs/executeFlow\ncurl -sS -X POST \"${BASE}/executeFlow/${FLOW_ID}\" \\\n  -H 'Authorization: Bearer '\"${JWT_TOKEN}\""), "{}", sh.text);
    assert!(sh.text.contains("# flows/runs/executeFlow - entry nightly\ncurl -sS -X POST \"${BASE}/executeFlow/1234\""), "{}", sh.text);
    assert!(
        sh.text
            .contains("[ -n \"${BASE+x}\" ] || BASE='https://h.test/api'"),
        "{}",
        sh.text
    );
    let dir = scratch("export-sh");
    let file = dir.join("flows.sh");
    std::fs::write(&file, &sh.text).unwrap();
    let st = std::process::Command::new("sh")
        .arg("-n")
        .arg(&file)
        .status()
        .unwrap();
    assert!(st.success(), "sh -n failed:\n{}", sh.text);
    // Import back into a fresh store: the entry comes back as an entry.
    let pm_file = dir.join("flows.postman_collection.json");
    std::fs::write(&pm_file, &pm.text).unwrap();
    let fresh: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let rep = crate::import::import_into_store(&fresh, &pm_file, false).unwrap();
    assert_eq!(rep.collection, "flows");
    let back = entries::load_for(&*fresh, "flows");
    assert_eq!(back.len(), 1, "{back:?}");
    let e = &back[0];
    assert_eq!(e.name, "nightly");
    assert_eq!(e.vars.get("FLOW_ID").map(String::as_str), Some("1234"));
    assert!(
        !e.vars.contains_key("RUN_TOKEN"),
        "the left-out secret stays out"
    );
    assert_eq!(e.headers.get("X-Tenant").map(String::as_str), Some("acme"));
    assert!(e.body.as_deref().unwrap().contains("nightly"));
    assert_eq!(e.request.as_deref(), Some("flows/runs/executeFlow"));
    let c = &crate::load_collections(&*fresh)[0];
    assert!(
        c.requests.iter().all(|r| r.examples.is_empty()),
        "an entry is not an example"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The apply order: the entry over the profile, `--var` over the entry,
/// `--edit` last; an entry that does not apply names what it sets.
#[test]
fn entry_vars_sit_over_the_profile_under_var_and_edit() {
    let rt = net_rt();
    let kv = fixture("https://h.test/api");
    let url_of = |r: HeadlessReq, edit: Option<&str>| -> Result<(String, String), String> {
        let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &r)?;
        let (col, _) = t.load_path("flows/runs/executeFlow")?;
        if let Some(e) = edit {
            t.apply_edit(col, &crate::RequestEdit::parse(e).unwrap())?;
        }
        let job = t.live_job();
        Ok((
            crate::apply_vars(&job.state.url, &job.env_vars),
            crate::apply_vars(&job.state.body, &job.env_vars),
        ))
    };
    assert_eq!(
        url_of(req(), None).unwrap().0,
        "https://h.test/api/executeFlow/1"
    );
    let mut r = req();
    r.entry = Some("NIGHTLY".into());
    let (url, body) = url_of(r.clone(), None).unwrap();
    assert_eq!(url, "https://h.test/api/executeFlow/1234");
    assert!(body.contains("nightly"), "the entry's body: {body}");
    r.vars.push(("FLOW_ID".into(), "9".into()));
    assert_eq!(
        url_of(r.clone(), None).unwrap().0,
        "https://h.test/api/executeFlow/9"
    );
    let (url, body) = url_of(
        r.clone(),
        Some(r#"{"url": "{{BASE}}/x/{{FLOW_ID}}", "body": "edited"}"#),
    )
    .unwrap();
    assert_eq!(
        (url.as_str(), body.as_str()),
        ("https://h.test/api/x/9", "edited")
    );
    // The entry's header is on the request.
    let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &r).unwrap();
    t.load_path("flows/previewFlow").unwrap();
    assert!(
        t.headers
            .iter()
            .any(|h| h.key == "X-Tenant" && h.value == "acme")
    );
    // Not one that does not apply; not another collection's.
    let mut r = req();
    r.entry = Some("nightly".into());
    let e = url_of(r.clone(), None);
    assert!(e.is_ok());
    let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &r).unwrap();
    assert_eq!(
        t.load_path("flows/health").unwrap_err(),
        "entry `nightly` does not apply to flows/health (it sets FLOW_ID, RUN_TOKEN)"
    );
    r.entry = Some("nope".into());
    let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &r).unwrap();
    assert_eq!(
        t.load_path("flows/health").unwrap_err(),
        "no entry `nope` in flows (there are: nightly)"
    );
}

/// The picker: `n` lists As saved and the entries that apply (secrets
/// masked); `Enter` on an entry sends once with it and leaves the tab as
/// it was; `o` fills the tab and marks it modified; `s` saves the tab as
/// an entry; `d` then `y` deletes; `/` filters; every glyph ASCII.
#[test]
fn the_picker_sends_once_fills_saves_and_deletes() {
    let seen: Arc<Mutex<Vec<Req>>> = Arc::default();
    let s2 = seen.clone();
    let base = serve(move |r, s| {
        s2.lock().unwrap().push(r);
        respond(s, 200, "application/json", "{}");
    });
    let kv = fixture(&base);
    let rt = net_rt();
    let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &req()).unwrap();
    t.load_path("flows/previewFlow").unwrap();
    t.focused = crate::Pane::Request;
    let before = request_of!(t);
    keys(&mut t, "n");
    let rows = match &t.popup {
        Some(crate::popup::Popup::Entries(p)) => p.rows(),
        _ => panic!("no picker"),
    };
    assert_eq!(
        rows,
        [
            "As saved".to_string(),
            "nightly  FLOW_ID=1234 RUN_TOKEN=********  (1 header, body)".to_string()
        ]
    );
    let screen = crate::test_support::screen(&mut t, 120, 30);
    assert!(screen.contains("entries of flows/previewFlow"), "{screen}");
    assert!(!screen.contains("entry-secret-tok"));
    assert!(
        screen
            .chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c)),
        "{screen}"
    );
    // Enter on the entry: one send with it.
    keys(&mut t, "j\n");
    assert!(t.popup.is_none());
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    {
        let all = seen.lock().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, "/previewFlow1234");
        assert_eq!(all[0].header("x-tenant"), Some("acme"));
        assert!(all[0].body.contains("nightly"));
    }
    assert_eq!(request_of!(t), before, "the tab is as it was");
    assert!(!t.dirty && t.entry_vars.is_empty());
    // `/` filters the rows away and back.
    keys(&mut t, "n/zz\n");
    match &t.popup {
        Some(crate::popup::Popup::Entries(p)) => assert_eq!(p.rows().len(), 1),
        _ => panic!("no picker"),
    }
    keys(&mut t, "\x1b");
    match &t.popup {
        Some(crate::popup::Popup::Entries(p)) => assert_eq!(p.rows().len(), 2),
        _ => panic!("no picker"),
    }
    // `o`: the tab filled and modified, nothing saved.
    keys(&mut t, "jo");
    assert!(t.popup.is_none());
    assert!(t.dirty);
    assert!(
        t.vars_pre
            .iter()
            .any(|v| v.key == "FLOW_ID" && v.value == "1234")
    );
    assert!(t.headers.iter().any(|h| h.key == "X-Tenant"));
    assert_eq!(seen.lock().unwrap().len(), 1, "o sends nothing");
    // `s`: the tab as entry `weekly` (Authorization left out).
    t.headers
        .push(crate::import::kv("Authorization", "Bearer x", true));
    keys(&mut t, "ns");
    keys(&mut t, "weekly\n");
    let w = entries::find(&*kv, "flows", "weekly").expect("saved");
    assert_eq!(w.vars.get("FLOW_ID").map(String::as_str), Some("1234"));
    assert_eq!(w.headers.get("X-Tenant").map(String::as_str), Some("acme"));
    assert!(!w.headers.contains_key("Authorization"));
    assert_eq!(w.request.as_deref(), Some("flows/previewFlow"));
    assert!(
        t.status
            .as_ref()
            .unwrap()
            .0
            .contains("left out Authorization"),
        "{:?}",
        t.status
    );
    // `d` then `n` keeps it; `d` then `y` deletes it.
    keys(&mut t, "Gd");
    keys(&mut t, "x");
    assert!(entries::find(&*kv, "flows", "weekly").is_some());
    keys(&mut t, "dy");
    assert!(entries::find(&*kv, "flows", "weekly").is_none());
    keys(&mut t, "q");
    assert!(t.popup.is_none());
}

/// A tab with no saved request has no entries to show; the help names `n`.
#[test]
fn the_picker_needs_a_saved_request_and_the_help_names_it() {
    let rt = net_rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = HttpTab::new(
        kv,
        rt.handle().clone(),
        &kludge_tab_api::SessionCtx::default(),
    );
    t.focused = crate::Pane::Url;
    keys(&mut t, "n");
    assert!(t.popup.is_none());
    use kludge_tab_api::Tab;
    assert!(t.hints().iter().any(|(k, _)| *k == "n"));
    assert!(
        t.help_sections()
            .iter()
            .any(|s| s.title == "HTTP - entries")
    );
}
