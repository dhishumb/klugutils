//! The curl import form end to end (8.6): the user's two curls (from
//! localhost and from a dev host, every value made up) become flows of
//! `cfaas/executeflow` and `cfaas/previewWorkflow`; `n` runs one with the
//! request's own token; a curl that matches nothing is a new request; a
//! taken name stays in the form; every way into the form.

use std::sync::{Arc, Mutex};

use kludge_storage::{EnvStore, KvStore, Section};

use crate::curl_import_form::Verdict;
use crate::entries;
use crate::popup::Popup;
use crate::test_support::{MemClip, MemKv, Req, fixture, keys, net_rt, respond, serve, settle};
use crate::{Auth, AuthKind, HeadlessReq, HttpTab, Pane};

pub(crate) const EXEC_FLOW: &str = "aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666";
pub(crate) const PREVIEW_FLOW: &str = "1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff";

/// The user's curls as pasted (`--request`, `--url`, a line per header,
/// a multi-line body).
pub(crate) const EXEC_CURL: &str = "curl --request POST \\
  --url http://localhost:8002/api/v1/executeFlow/aaaa1111bbbb2222cccc3333_dddd4444eeee5555ffff6666 \\
  --header 'Authorization: Bearer fake-live-1' \\
  --header 'Content-Type: application/json' \\
  --data '{
  \"__cfaas__\": {\"id\": \"\", \"forceNewCfaasId\": true, \"persistState\": false}
}'";
pub(crate) const PREVIEW_CURL: &str = "curl --request POST \\
  --url https://cfaas-dev.example.test/api/v1/previewWorkflow/1111aaaa2222bbbb3333cccc_4444dddd5555eeee6666ffff \\
  --header 'Authorization: Bearer fake-live-2' \\
  --header 'Content-Type: application/json' \\
  --header 'appid: AP000000' \\
  --header 'workplaceAccountId: {\"employer\":\"000000001\"}' \\
  --data '{
  \"employerId\": \"000000001\",
  \"benefit\": [\"MP\", \"SL\"]
}'";

const TOKEN: &str = "profile-token-1";

/// The cfaas collection (the Postman fixture), `executeflow` with a
/// Bearer `{{TOKEN}}` auth; profile `dev` with `CFAAS_HOST` = `base` and
/// `TOKEN`. The tab on `dev`, its clipboard in memory.
pub(crate) fn setup(
    rt: &tokio::runtime::Runtime,
    base: &str,
) -> (HttpTab, Arc<dyn KvStore>, MemClip) {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let envs = EnvStore::new(kv.clone());
    envs.seed_defaults().unwrap();
    let mut dev = envs.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "CFAAS_HOST", base);
    dev.set(Section::Http, "TOKEN", TOKEN);
    envs.save(&dev).unwrap();
    crate::import::import_into_store(&kv, &fixture("live-cfaas.postman.json"), false).unwrap();
    let mut c = crate::load_collections(&*kv)
        .into_iter()
        .find(|c| c.name == "cfaas")
        .unwrap();
    let exec = c
        .requests
        .iter_mut()
        .find(|r| r.name == "executeflow")
        .unwrap();
    exec.auth = Auth {
        kind: AuthKind::Bearer,
        bearer_token: "{{TOKEN}}".into(),
        ..Auth::default()
    };
    crate::import::save_row(&*kv, &c).unwrap();
    let req = HeadlessReq {
        profile: "dev".into(),
        cwd: std::env::temp_dir(),
        ..HeadlessReq::default()
    };
    let mut t = crate::headless::open_tab(kv.clone(), rt.handle().clone(), &req).unwrap();
    let clip = MemClip::default();
    t.set_clip(Box::new(clip.clone()));
    (t, kv, clip)
}

pub(crate) fn form(t: &HttpTab) -> &crate::curl_import_form::CurlImport {
    match &t.popup {
        Some(Popup::CurlImport(ci)) => ci,
        _ => panic!("no curl import form; status {:?}", t.status),
    }
}

pub(crate) fn status(t: &HttpTab) -> String {
    t.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap()
}

fn cfaas_requests(kv: &Arc<dyn KvStore>) -> Vec<String> {
    crate::load_collections(&**kv)
        .into_iter()
        .find(|c| c.name == "cfaas")
        .unwrap()
        .requests
        .into_iter()
        .map(|r| r.name)
        .collect()
}

/// Import both curls through the tab: the clipboard's from the URL bar's
/// `I`, the second over its text. Each form shows the flow before Enter.
pub(crate) fn import_both(t: &mut HttpTab, clip: &MemClip) {
    *clip.0.lock().unwrap() = EXEC_CURL.to_string();
    t.focused = Pane::Url;
    keys(t, "I");
    let ci = form(t);
    assert_eq!(ci.collection(), "cfaas");
    assert!(matches!(ci.verdict(), Verdict::Flow(e) if e.matched == "cfaas/executeflow"));
    assert_eq!(ci.form().value(1), EXEC_FLOW, "the name is the FLOWID");
    let screen = crate::test_support::screen(t, 140, 40);
    assert!(
        screen.contains("import curl: POST localhost:8002/api/v1/executeFlow/aaa..."),
        "{screen}"
    );
    assert!(
        screen.contains("flow of cfaas/executeflow -") && screen.contains("FLOWID=aaaa1111"),
        "{screen}"
    );
    assert!(!screen.contains("fake-live-1"), "{screen}");
    keys(t, "\n");
    assert!(t.popup.is_none(), "{}", status(t));
    assert_eq!(
        status(t),
        format!(
            "flow {EXEC_FLOW} saved to Flows of cfaas - Enter there opens it (body; left out Authorization: the request's auth sends the token)"
        )
    );
    t.open_curl_import(PREVIEW_CURL, None);
    let ci = form(t);
    assert_eq!(
        ci.verdict().line(),
        format!("flow of cfaas/previewWorkflow - FLOWID={PREVIEW_FLOW}; 2 headers, body")
    );
    keys(t, "\n");
    assert!(t.popup.is_none(), "{}", status(t));
}

/// Plan test 1: each curl is an entry of its request named its FLOWID -
/// `FLOWID=...`, the curl's body, the preview's `appid` /
/// `workplaceAccountId` headers, no `Content-Type` / `Authorization` -
/// and no request is added to cfaas.
#[test]
fn both_live_curls_become_flows_of_their_requests() {
    let rt = net_rt();
    let (mut t, kv, clip) = setup(&rt, "http://127.0.0.1:9");
    import_both(&mut t, &clip);
    assert_eq!(cfaas_requests(&kv), ["executeflow", "previewWorkflow"]);
    let exec = entries::find(&*kv, "cfaas", EXEC_FLOW).expect("exec flow");
    assert_eq!(exec.request.as_deref(), Some("cfaas/executeflow"));
    assert_eq!(
        exec.vars.iter().collect::<Vec<_>>(),
        [(&"FLOWID".to_string(), &EXEC_FLOW.to_string())]
    );
    assert_eq!(
        json(exec.body.as_deref().unwrap()),
        json(r#"{"__cfaas__": {"id": "", "forceNewCfaasId": true, "persistState": false}}"#)
    );
    assert!(exec.headers.is_empty(), "{:?}", exec.headers);
    let prev = entries::find(&*kv, "cfaas", PREVIEW_FLOW).expect("preview flow");
    assert_eq!(prev.request.as_deref(), Some("cfaas/previewWorkflow"));
    assert_eq!(
        prev.vars.get("FLOWID").map(String::as_str),
        Some(PREVIEW_FLOW)
    );
    assert_eq!(
        json(prev.body.as_deref().unwrap()),
        json(r#"{"employerId": "000000001", "benefit": ["MP", "SL"]}"#)
    );
    assert_eq!(
        prev.headers.keys().collect::<Vec<_>>(),
        ["appid", "workplaceAccountId"]
    );
    assert_eq!(
        prev.headers["workplaceAccountId"],
        r#"{"employer":"000000001"}"#
    );
    for e in [&exec, &prev] {
        assert!(
            e.headers
                .keys()
                .all(|k| !k.eq_ignore_ascii_case("content-type")
                    && !k.eq_ignore_ascii_case("authorization"))
        );
    }
    // 8.9: the Flows block selects the new flow (the preview's, last).
    assert_eq!(t.focused, Pane::Sidebar);
    let at = t.flows.cursor.expect("the Flows block has the cursor");
    assert_eq!(t.flows.flows[at - 1].name, PREVIEW_FLOW);
}

/// Plan test 2: `n` on executeflow lists its flow, `Enter` sends once
/// with it - FLOWID in the path, the flow's body, the request's own
/// `Bearer {{TOKEN}}`; `o` then an edited header then `s` carries the
/// edit. (Under the 8.1 rule an entry applies to every request whose URL
/// uses one of its vars, so the preview's flow lists here too - what
/// Pluck's live test asks: "under both requests".)
#[test]
fn n_runs_a_flow_with_the_requests_token_and_o_lets_you_edit() {
    let seen: Arc<Mutex<Vec<Req>>> = Arc::default();
    let s2 = seen.clone();
    let base = serve(move |r, s| {
        s2.lock().unwrap().push(r);
        respond(s, 200, "application/json", "{}");
    });
    let rt = net_rt();
    let (mut t, _kv, clip) = setup(&rt, &base);
    import_both(&mut t, &clip);
    t.load_path("cfaas/executeflow").unwrap();
    t.focused = Pane::Request;
    keys(&mut t, "n");
    let rows = match &t.popup {
        Some(Popup::Entries(p)) => p.rows(),
        _ => panic!("no picker"),
    };
    let at = rows
        .iter()
        .position(|r| r.starts_with(&format!("{EXEC_FLOW}  FLOWID={EXEC_FLOW}")))
        .expect("the exec flow is listed");
    assert_eq!(rows[at], format!("{EXEC_FLOW}  FLOWID={EXEC_FLOW}  (body)"));
    assert!(rows.iter().any(|r| r.starts_with(PREVIEW_FLOW)), "{rows:?}");
    let down = "j".repeat(at);
    keys(&mut t, &format!("{down}\n"));
    assert!(t.popup.is_none());
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    {
        let all = seen.lock().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, format!("/api/v1/executeFlow/{EXEC_FLOW}"));
        assert_eq!(
            json(&all[0].body),
            json(r#"{"__cfaas__": {"id": "", "forceNewCfaasId": true, "persistState": false}}"#)
        );
        assert_eq!(
            all[0].header("authorization"),
            Some(format!("Bearer {TOKEN}").as_str())
        );
    }
    // `o`: the tab filled with the flow; a header edited; `s` sends it.
    keys(&mut t, &format!("n{down}o"));
    assert!(t.popup.is_none());
    assert!(t.dirty);
    t.headers
        .push(crate::import::kv("X-Edited", "at-runtime", true));
    keys(&mut t, "s");
    assert!(settle(&mut t, |t| t.send_rx.is_none()));
    let all = seen.lock().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].path, format!("/api/v1/executeFlow/{EXEC_FLOW}"));
    assert_eq!(all[1].header("x-edited"), Some("at-runtime"));
    assert!(all[1].body.contains("forceNewCfaasId"));
    assert_eq!(
        all[1].header("authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
}

/// Plan test 3: a curl of no saved request is a new request (added and
/// opened); a near miss names the nearest request and why.
#[test]
fn a_curl_that_matches_nothing_is_a_new_request_and_a_near_miss_says_so() {
    let rt = net_rt();
    let (mut t, kv, _clip) = setup(&rt, "http://127.0.0.1:9");
    t.open_curl_import(
        "curl -X POST http://localhost:8002/api/v1/listFlows -d '{}'",
        Some("cfaas".into()),
    );
    let ci = form(&t);
    assert_eq!(ci.verdict().line(), "new request in cfaas");
    assert_eq!(ci.form().value(1), "POST /api/v1/listFlows");
    keys(&mut t, "\n");
    assert!(t.popup.is_none(), "{}", status(&t));
    assert_eq!(status(&t), "new request cfaas/POST /api/v1/listFlows");
    assert_eq!(
        cfaas_requests(&kv),
        ["executeflow", "previewWorkflow", "POST /api/v1/listFlows"]
    );
    let open = match t.current {
        Some(crate::SidebarRef::Request { col, req }) => {
            t.collections[col].requests[req].name.clone()
        }
        _ => panic!("nothing open"),
    };
    assert_eq!(open, "POST /api/v1/listFlows", "opened in its tab");
    // A one-letter typo of executeFlow.
    t.open_curl_import(
        "curl -X POST http://localhost:8002/api/v1/executeFlo/abc -d '{}'",
        Some("cfaas".into()),
    );
    assert_eq!(
        form(&t).verdict().line(),
        "new request in cfaas - nearest cfaas/executeflow: segment 3: executeFlow is not executeFlo"
    );
    let screen = crate::test_support::screen(&mut t, 140, 40);
    assert!(screen.contains("nearest cfaas/executeflow"), "{screen}");
    keys(&mut t, "\x1b");
    assert!(t.popup.is_none());
    assert_eq!(cfaas_requests(&kv).len(), 3, "Esc saves nothing");
}

/// Plan test 4: a taken flow name keeps the form open with the reason;
/// with replace on it overwrites.
#[test]
fn a_taken_flow_name_stays_in_the_form_until_replace() {
    let rt = net_rt();
    let (mut t, kv, _clip) = setup(&rt, "http://127.0.0.1:9");
    t.open_curl_import(EXEC_CURL, None);
    keys(&mut t, "\n");
    assert!(entries::find(&*kv, "cfaas", EXEC_FLOW).is_some());
    let other = EXEC_CURL.replace("\"persistState\": false", "\"persistState\": true");
    t.open_curl_import(&other, None);
    keys(&mut t, "\n");
    let ci = form(&t);
    assert_eq!(
        ci.error(),
        Some(
            format!("entry {EXEC_FLOW} exists in cfaas - another name, or turn on replace")
                .as_str()
        )
    );
    assert_eq!(
        ci.form().status.as_deref(),
        Some("not saved - why is under the verdict")
    );
    let screen = crate::test_support::screen(&mut t, 140, 40);
    assert!(
        screen.contains("another name, or turn on replace"),
        "{screen}"
    );
    // Tab to replace, `y` turns it on, Enter overwrites.
    keys(&mut t, "\ty\n");
    assert!(t.popup.is_none(), "{}", status(&t));
    let e = entries::find(&*kv, "cfaas", EXEC_FLOW).unwrap();
    assert!(e.body.unwrap().contains("\"persistState\": true"));
    assert_eq!(entries::load_for(&*kv, "cfaas").len(), 1);
}

/// Plan test 5: the sidebar's `I` picker (the clipboard's curl first when
/// it holds one, the file row otherwise; no curl: a status line, nothing
/// opened), the request pane's `I`, and the path form given a curl file.
#[test]
fn every_way_into_the_form() {
    let rt = net_rt();
    let (mut t, kv, clip) = setup(&rt, "http://127.0.0.1:9");
    t.apply_tree_start(kludge_config::TreeStart::Open);
    t.focused = Pane::Sidebar;
    // No curl on the clipboard: the file row is preselected.
    *clip.0.lock().unwrap() = "just some text".into();
    keys(&mut t, "I");
    match &t.popup {
        Some(Popup::Pick { items, cursor, .. }) => {
            assert_eq!(
                items,
                &[
                    "curl from the clipboard",
                    "file or folder (Bruno, Postman, OpenAPI, Insomnia, HAR, curl)"
                ]
            );
            assert_eq!(*cursor, 1);
        }
        _ => panic!("no picker"),
    }
    keys(&mut t, "1");
    assert!(t.popup.is_none());
    assert_eq!(
        status(&t),
        "the clipboard holds no curl command - copy one, or pick 2 (a file or folder)"
    );
    // A curl on the clipboard: row 1 preselected, Enter opens the form.
    *clip.0.lock().unwrap() = format!("  {PREVIEW_CURL}\n");
    keys(&mut t, "I");
    assert!(matches!(&t.popup, Some(Popup::Pick { cursor: 0, .. })));
    keys(&mut t, "\n");
    assert!(matches!(form(&t).verdict(), Verdict::Flow(e) if e.matched == "cfaas/previewWorkflow"));
    keys(&mut t, "\x1b");
    // The request pane's `I`.
    t.load_path("cfaas/executeflow").unwrap();
    t.focused = Pane::Request;
    keys(&mut t, "I");
    assert!(matches!(form(&t).verdict(), Verdict::Flow(_)));
    keys(&mut t, "\x1b");
    // A curl on the clipboard that is not one: a status line.
    *clip.0.lock().unwrap() = "hello".into();
    keys(&mut t, "I");
    assert!(t.popup.is_none());
    assert!(status(&t).starts_with("the clipboard holds no curl command"));
    // The path form with a curl file opens the curl form, not an import.
    let dir = crate::import::scratch_dir("curl-form-file");
    let f = dir.join("exec.curl");
    std::fs::write(&f, EXEC_CURL).unwrap();
    t.focused = Pane::Sidebar;
    *clip.0.lock().unwrap() = String::new();
    keys(&mut t, "I2");
    assert!(t.tree.form.is_some(), "the path form");
    keys(&mut t, &format!("{}\n", f.display()));
    assert!(t.tree.form.is_none());
    assert!(matches!(form(&t).verdict(), Verdict::Flow(e) if e.matched == "cfaas/executeflow"));
    keys(&mut t, "\n");
    assert!(entries::find(&*kv, "cfaas", EXEC_FLOW).is_some());
    assert!(
        crate::load_collections(&*kv)
            .iter()
            .all(|c| c.name != "curl"),
        "no request in curl"
    );
    // The Here tables name the form's keys and the request pane's `I`.
    use kludge_tab_api::Tab;
    t.open_curl_import(EXEC_CURL, None);
    let here = t.help_here();
    assert_eq!(here.title, "Here: import curl");
    assert!(here.bindings.iter().any(|(k, _)| *k == "Enter"));
    keys(&mut t, "\x1b");
    t.focused = Pane::Url;
    assert!(
        t.help_here()
            .bindings
            .iter()
            .any(|(k, d)| *k == "I" && d.contains("a flow when it matches"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Changing the collection recomputes the verdict; a typed name stays.
/// 8.9: a flow endpoint's curl is a flow whichever collection is picked:
/// it goes to the one collection with its request (cfaas), never a
/// request in `curl`.
#[test]
fn the_verdict_and_the_name_follow_the_collection() {
    let rt = net_rt();
    let (mut t, _kv, _clip) = setup(&rt, "http://127.0.0.1:9");
    t.open_curl_import(EXEC_CURL, None);
    assert_eq!(form(&t).collection(), "cfaas");
    // To the collection row (the name is focused first), then the next
    // collection (`curl`).
    keys(&mut t, "\t\tt");
    let ci = form(&t);
    assert_eq!(ci.collection(), "curl");
    assert!(
        ci.verdict()
            .line()
            .starts_with("flow of cfaas/executeflow - "),
        "{}",
        ci.verdict().line()
    );
    assert_eq!(ci.form().value(1), EXEC_FLOW);
    // Back to cfaas: a flow, the name its FLOWID.
    keys(&mut t, "t");
    assert_eq!(form(&t).form().value(1), EXEC_FLOW);
    // Type into the name: it stays when the collection changes.
    keys(&mut t, "\tx");
    keys(&mut t, "\t\tt");
    let ci = form(&t);
    assert_eq!(ci.collection(), "curl");
    assert_eq!(ci.form().value(1), format!("{EXEC_FLOW}x"));
}
