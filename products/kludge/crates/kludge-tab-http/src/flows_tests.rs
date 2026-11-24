//! `flows.rs` and the flow import rule (8.9): the flow endpoints, a curl
//! of one through every import path, the list and targets over two
//! collections, adopt's rules.

use std::sync::Arc;

use kludge_storage::KvStore;

use super::*;
use crate::import::{self, CurlDone, CurlImportOpts, import_curl_matched};
use crate::test_support::{MemKv, fixture};

const EXEC: &str = "curl -X POST http://localhost:8002/api/v1/executeFlow/abc123 \
    -H 'Authorization: Bearer x' -H 'Content-Type: application/json' -H 'appid: AP1' \
    -d '{\"a\": 1}'";

/// A store with the cfaas fixture (executeflow, previewWorkflow).
fn cfaas() -> Arc<dyn KvStore> {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    import::import_into_store(&kv, &fixture("live-cfaas.postman.json"), false).unwrap();
    kv
}

/// A second collection `other` with its own `executeFlow/{{FLOWID}}`.
fn add_other(kv: &Arc<dyn KvStore>) {
    let mut r = import::blank_request("run", "POST");
    r.url = "{{BASE}}/v2/executeFlow/{{FLOWID}}".into();
    let mut c = crate::Collection {
        name: "other".into(),
        requests: vec![r],
        ..crate::Collection::default()
    };
    c.normalize();
    import::save_row(&**kv, &c).unwrap();
}

fn requests(kv: &Arc<dyn KvStore>) -> Vec<String> {
    crate::load_collections(&**kv)
        .iter()
        .flat_map(|c| c.requests.iter().map(|r| path_of(c, r)))
        .collect()
}

/// The two flow words, any case, a query and a trailing `/` ignored; a
/// `{{VAR}}` id is a template, a typed one a literal; anything else none.
#[test]
fn the_flow_endpoints() {
    use crate::import::{flow_literal, flow_target, flow_template_var};
    assert_eq!(
        flow_target("{{CFAAS_HOST}}/api/v1/executeFlow/{{FLOWID}}"),
        Some(("executeFlow", "{{FLOWID}}".into()))
    );
    assert_eq!(
        flow_template_var("{{H}}/previewworkflow/{{ FLOWID }}?x=1"),
        Some(("previewWorkflow", "FLOWID".into()))
    );
    assert_eq!(
        flow_literal("https://h.test/api/executeFlow/abc_1/"),
        Some(("executeFlow", "abc_1".into()))
    );
    assert_eq!(flow_literal("{{H}}/executeFlow/{{FLOWID}}"), None);
    assert_eq!(flow_target("https://h.test/api/runFlow/abc"), None);
    assert_eq!(flow_target("https://h.test/executeFlow"), None);
    assert_eq!(flow_target("{{BASE}}/previewFlow{{FLOW_ID}}"), None);
}

/// `http flows --json`'s rows: every collection's flows with the
/// requests each fills; the filter; the targets of the cfaas fixture are
/// executeflow and previewWorkflow.
#[test]
fn the_list_spans_collections_with_their_targets() {
    let kv = cfaas();
    add_other(&kv);
    import_curl_matched(&kv, EXEC, &CurlImportOpts::default().with("cfaas"), false).unwrap();
    import_curl_matched(&kv, EXEC, &CurlImportOpts::default().with("other"), false).unwrap();
    let all = list(&*kv, "");
    assert_eq!(
        all.iter()
            .map(|f| (f.collection.as_str(), f.name.as_str(), f.flowid.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("cfaas", "abc123", Some("abc123")),
            ("other", "abc123", Some("abc123"))
        ]
    );
    assert_eq!(
        all[0].targets,
        ["cfaas/executeflow", "cfaas/previewWorkflow"]
    );
    assert_eq!(all[1].targets, ["other/run"]);
    assert_eq!(list(&*kv, "OTH").len(), 1);
    let t = targets(&*kv, "CFAAS", "abc123").unwrap();
    assert_eq!(
        t.iter()
            .map(|t| (t.method.as_str(), t.path.as_str(), t.name.as_str()))
            .collect::<Vec<_>>(),
        [
            ("POST", "cfaas/executeflow", "executeflow"),
            ("POST", "cfaas/previewWorkflow", "previewWorkflow")
        ]
    );
    assert_eq!(t[0].url, "{{CFAAS_HOST}}/api/v1/executeFlow/{{FLOWID}}");
    assert_eq!(
        targets(&*kv, "cfaas", "nope").unwrap_err(),
        "no flow `nope` in cfaas (there are: abc123)"
    );
    let shown = show(&*kv, "cfaas", "abc123", false).unwrap();
    assert_eq!(shown["flowid"], "abc123");
    assert_eq!(shown["headers"]["appid"], "AP1");
    assert_eq!(shown["targets"][1], "cfaas/previewWorkflow");
}

/// A flow endpoint's curl is a flow whichever way it comes in: `--curl`
/// with the default collection (`curl`, which has no such request), and
/// a file through `http import <file>` - no request is added. `--name`
/// still asks for a request.
#[test]
fn a_flow_curl_is_a_flow_through_every_import() {
    let kv = cfaas();
    let before = requests(&kv);
    let done = import_curl_matched(&kv, EXEC, &CurlImportOpts::default(), false).unwrap();
    let CurlDone::Entry(e) = done else {
        panic!("not a flow: {done:?}");
    };
    assert_eq!(
        (e.collection.as_str(), e.matched.as_str()),
        ("cfaas", "cfaas/executeflow")
    );
    assert_eq!(e.entry.as_deref(), Some("abc123"));
    assert_eq!(requests(&kv), before);

    let dir = import::scratch_dir("flow-file");
    let file = dir.join("preview.curl");
    std::fs::write(
        &file,
        "curl -X POST https://cfaas-dev.example.test/api/v1/previewWorkflow/def456 -d '{\"b\": 2}'\n",
    )
    .unwrap();
    let rep = import::import_into_store(&kv, &file, false).unwrap();
    assert_eq!(rep.flow.as_deref(), Some("def456"));
    assert_eq!(rep.summary(), "imported flow def456 into cfaas (curl)");
    assert_eq!(requests(&kv), before, "no request added");
    let e = entries::find(&*kv, "cfaas", "def456").unwrap();
    assert_eq!(e.request.as_deref(), Some("cfaas/previewWorkflow"));
    assert_eq!(e.vars["FLOWID"], "def456");
    // Again: the name is taken, the file import says how to replace it.
    let err = import::import_into_store(&kv, &file, false).unwrap_err();
    assert!(err.contains("--replace < "), "{err}");
    let _ = std::fs::remove_dir_all(dir);

    let opts = CurlImportOpts {
        name: Some("by hand".into()),
        collection: Some("cfaas".into()),
        ..CurlImportOpts::default()
    };
    assert!(matches!(
        import_curl_matched(&kv, EXEC, &opts, false),
        Ok(CurlDone::Request(_))
    ));
}

/// Two collections with the flow's request and none asked: a refusal
/// naming both, nothing saved (a dry run too); asked for one, it goes
/// there. No collection with one: a refusal.
#[test]
fn an_ambiguous_flow_curl_names_the_candidates_and_saves_nothing() {
    let kv = cfaas();
    add_other(&kv);
    for dry in [true, false] {
        let err = import_curl_matched(&kv, EXEC, &CurlImportOpts::default(), dry).unwrap_err();
        assert_eq!(
            err.message(),
            "the curl is a flow (executeFlow/abc123) and 2 collections have a executeFlow request: cfaas, other - pick one with --collection"
        );
    }
    assert!(entries::load_all(&*kv).is_empty());
    let done =
        import_curl_matched(&kv, EXEC, &CurlImportOpts::default().with("other"), false).unwrap();
    assert!(matches!(done, CurlDone::Entry(e) if e.matched == "other/run"));

    let empty: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let err = import_curl_matched(&empty, EXEC, &CurlImportOpts::default(), false).unwrap_err();
    assert!(
        err.message()
            .contains("no collection has a executeFlow/{{FLOWID}} request"),
        "{}",
        err.message()
    );
    assert!(crate::load_collections(&*empty).is_empty());
}

/// Adopt: a request saved with the id typed in becomes a flow (FLOWID =
/// the id, its body, its headers less the never-held ones) after the
/// backup, the request deleted; the template stays; a request whose id is
/// a flow already holding another body is skipped; a second run does
/// nothing; a backup that fails changes nothing.
#[test]
fn adopt_moves_skips_a_conflict_and_runs_once() {
    let kv = cfaas();
    let mut c = crate::load_collections(&*kv).remove(0);
    let mut add = |name: &str, url: &str, body: &str| {
        let mut r = c.requests[0].clone();
        r.name = name.into();
        r.url = url.into();
        r.body = body.into();
        r.headers = vec![
            import::kv("appid", "AP7", true),
            import::kv("Cookie", "s=1", true),
        ];
        c.requests.push(r);
    };
    add(
        "run lit",
        "http://localhost:8002/api/v1/executeFlow/lit-1",
        "{\"x\": 1}",
    );
    add(
        "clash",
        "{{CFAAS_HOST}}/api/v1/previewWorkflow/taken",
        "{\"y\": 2}",
    );
    import::save_row(&*kv, &c).unwrap();
    let mut taken = Entry::new("cfaas", "taken");
    taken.vars.insert("FLOWID".into(), "taken".into());
    taken.body = Some("{\"other\": true}".into());
    taken.body_kind = Some("json".into());
    entries::save(&*kv, taken, false).unwrap();

    // A failing backup: nothing changes.
    let err = adopt(&kv, false, &|| Err("disk full".into())).unwrap_err();
    assert_eq!(err, "disk full");
    assert_eq!(requests(&kv).len(), 4);
    assert_eq!(adoptable(&*kv), 1);

    let backups = std::cell::Cell::new(0);
    let r = adopt(&kv, false, &|| {
        backups.set(backups.get() + 1);
        Ok("/scratch/kludge.db.pre-flows-1".into())
    })
    .unwrap();
    assert_eq!(backups.get(), 1);
    assert_eq!(r.backup.as_deref(), Some("/scratch/kludge.db.pre-flows-1"));
    assert_eq!(
        r.moved
            .iter()
            .map(|m| (m.request.as_str(), m.flow.as_str(), m.target.as_str()))
            .collect::<Vec<_>>(),
        [("cfaas/run lit", "lit-1", "cfaas/executeflow")]
    );
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(r.skipped[0].request, "cfaas/clash");
    assert!(
        r.skipped[0]
            .why
            .as_deref()
            .unwrap()
            .contains("flow `taken` exists")
    );
    assert_eq!(
        requests(&kv),
        ["cfaas/executeflow", "cfaas/previewWorkflow", "cfaas/clash"]
    );
    let e = entries::find(&*kv, "cfaas", "lit-1").unwrap();
    assert_eq!(e.vars["FLOWID"], "lit-1");
    assert_eq!(e.body.as_deref(), Some("{\"x\": 1}"));
    assert_eq!(e.headers.keys().collect::<Vec<_>>(), ["appid"]);
    assert_eq!(e.request.as_deref(), Some("cfaas/executeflow"));

    // Again: nothing to move, no backup; the conflict still reported.
    let again = adopt(&kv, false, &|| panic!("no backup when nothing moves")).unwrap();
    assert!(again.moved.is_empty() && again.backup.is_none());
    assert_eq!(again.skipped.len(), 1);
}

impl CurlImportOpts {
    /// These options with `--collection c`.
    fn with(mut self, c: &str) -> Self {
        self.collection = Some(c.into());
        self
    }
}
