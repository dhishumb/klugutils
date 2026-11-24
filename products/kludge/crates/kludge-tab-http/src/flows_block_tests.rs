//! The Flows block and the flow picker on open (8.9,
//! `docs/plans/kludge-flows-section.md`), over the curl import's fixture:
//! the cfaas collection (executeflow, previewWorkflow) and the user's two
//! curls imported as flows through the tab.

use crate::curl_import_tests::{
    EXEC_CURL, EXEC_FLOW, PREVIEW_FLOW, form, import_both, setup, status,
};
use crate::popup::{PickKind, Popup};
use crate::test_support::{keys, net_rt, screen};
use crate::{Pane, SidebarRef};
use kludge_tab_api::Tab;

fn here(t: &crate::HttpTab) -> &'static str {
    t.help_here().title
}

/// The flow `name` in the open tab: FLOWID in the request vars, its
/// body, the tab marked modified.
fn holds_flow(t: &crate::HttpTab, name: &str, body: &str) {
    let r = request_of!(t);
    assert_eq!(
        r.vars_pre
            .iter()
            .find(|v| v.key == "FLOWID")
            .map(|v| v.value.as_str()),
        Some(name),
        "{:?}",
        r.vars_pre
    );
    assert!(r.body.contains(body), "{}", r.body);
    assert!(t.dirty);
}

/// Opening executeflow from the tree opens the flow picker at once: As
/// saved, then both flows; Enter on one puts it into the tab; Esc on
/// another request keeps it as saved.
#[test]
fn opening_executeflow_from_the_tree_opens_the_flow_picker() {
    let rt = net_rt();
    let (mut t, _kv, clip) = setup(&rt, "http://127.0.0.1:9");
    import_both(&mut t, &clip);
    t.flows.cursor = None;
    t.focused = Pane::Sidebar;
    t.select_req(0, 0);
    keys(&mut t, "\n");
    assert_eq!(t.current, Some(SidebarRef::Request { col: 0, req: 0 }));
    let rows = match &t.popup {
        Some(Popup::Entries(p)) => {
            assert!(p.on_open);
            p.rows()
        }
        _ => panic!("no flow picker; status {}", status(&t)),
    };
    assert_eq!(rows[0], "As saved");
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(here(&t), "Here: which flow");
    let shown = screen(&mut t, 140, 40);
    assert!(
        shown.contains("flows of cfaas/executeflow - which one?"),
        "{shown}"
    );
    assert!(shown.contains("Enter applies it"), "{shown}");
    let at = rows.iter().position(|r| r.starts_with(EXEC_FLOW)).unwrap();
    keys(&mut t, &format!("{}\n", "j".repeat(at)));
    assert!(t.popup.is_none());
    holds_flow(&t, EXEC_FLOW, "forceNewCfaasId");
    assert!(status(&t).starts_with(&format!("flow {EXEC_FLOW} applied to cfaas/executeflow")));

    // previewWorkflow: Esc keeps it as saved.
    t.focused = Pane::Sidebar;
    t.select_req(0, 1);
    keys(&mut t, "\n");
    assert!(matches!(&t.popup, Some(Popup::Entries(p)) if p.on_open));
    keys(&mut t, "\x1b");
    assert!(t.popup.is_none());
    assert_eq!(t.current, Some(SidebarRef::Request { col: 0, req: 1 }));
    assert!(!t.dirty);
    assert_eq!(status(&t), "as saved: no flow applied");
    assert!(request_of!(t).vars_pre.iter().all(|v| v.key != "FLOWID"));
}

/// A request without flows opens as before: no picker.
#[test]
fn a_request_without_flows_opens_without_the_picker() {
    let rt = net_rt();
    let (mut t, _kv, _clip) = setup(&rt, "http://127.0.0.1:9");
    t.focused = Pane::Sidebar;
    t.select_req(0, 0);
    keys(&mut t, "\n");
    assert_eq!(t.current, Some(SidebarRef::Request { col: 0, req: 0 }));
    assert!(t.popup.is_none(), "{}", status(&t));
}

/// Enter on a flow in the Flows block: it fills both requests, so a
/// picker asks which; the one chosen opens with FLOWID, the body and the
/// headers applied.
#[test]
fn enter_on_a_flow_with_two_targets_asks_which() {
    let rt = net_rt();
    let (mut t, _kv, clip) = setup(&rt, "http://127.0.0.1:9");
    import_both(&mut t, &clip);
    // The import left the cursor on the preview's flow.
    let at = t.flows.cursor.unwrap();
    assert_eq!(t.flows.flows[at - 1].name, PREVIEW_FLOW);
    assert_eq!(here(&t), "Here: flows");
    keys(&mut t, "\n");
    match &t.popup {
        Some(Popup::Pick {
            items,
            kind: PickKind::FlowTarget { .. },
            ..
        }) => assert_eq!(
            items,
            &["POST cfaas/executeflow", "POST cfaas/previewWorkflow"]
        ),
        _ => panic!("no target picker; status {}", status(&t)),
    }
    assert_eq!(here(&t), "Here: flow's request");
    keys(&mut t, "j\n");
    assert!(t.popup.is_none());
    assert_eq!(t.current, Some(SidebarRef::Request { col: 0, req: 1 }));
    holds_flow(&t, PREVIEW_FLOW, "employerId");
    let r = request_of!(t);
    let header = |k: &str| {
        r.headers
            .iter()
            .find(|h| h.key == k && h.enabled)
            .map(|h| h.value.clone())
    };
    assert_eq!(header("appid").as_deref(), Some("AP000000"));
    assert_eq!(
        header("workplaceAccountId").as_deref(),
        Some(r#"{"employer":"000000001"}"#)
    );
}

/// After a TUI curl import of a flow, the Flows block selects the new
/// flow (not the tree's request); the screen draws it.
#[test]
fn after_an_import_the_new_flow_is_selected() {
    let rt = net_rt();
    let (mut t, _kv, _clip) = setup(&rt, "http://127.0.0.1:9");
    t.focused = Pane::Url;
    t.open_curl_import(EXEC_CURL, None);
    let _ = form(&t);
    keys(&mut t, "\n");
    assert!(t.popup.is_none(), "{}", status(&t));
    assert_eq!(t.focused, Pane::Sidebar);
    assert_eq!(t.flows.cursor, Some(1));
    assert_eq!(t.flows.flows[0].name, EXEC_FLOW);
    assert_eq!(here(&t), "Here: flows");
    let shown = screen(&mut t, 140, 40);
    assert!(shown.contains("- flows  (1)"), "{shown}");
    assert!(shown.contains("aaaa1111bbbb2222cccc3333"), "{shown}");
}

/// The block's cursor: k on the tree's first row comes up into it, k on
/// its head goes to the providers block, j from there comes back; d then
/// y deletes a flow; the dim line counts a request saved with an id typed
/// in, and a / y without the binary's backup moves nothing.
#[test]
fn the_block_moves_deletes_and_offers_the_move() {
    let rt = net_rt();
    let (mut t, kv, clip) = setup(&rt, "http://127.0.0.1:9");
    import_both(&mut t, &clip);
    t.flows.cursor = None;
    t.focused = Pane::Sidebar;
    t.sidebar_cursor = 0;
    keys(&mut t, "k");
    assert_eq!(t.flows.cursor, Some(2), "the last flow row");
    keys(&mut t, "kk");
    assert_eq!(t.flows.cursor, Some(0));
    keys(&mut t, "k");
    assert_eq!(t.flows.cursor, None);
    assert!(t.providers.cursor.is_some());
    keys(&mut t, "j");
    assert_eq!(t.flows.cursor, Some(0));
    keys(&mut t, "jjj");
    assert_eq!(t.flows.cursor, None, "past the last row: the tree");
    // d + y deletes.
    keys(&mut t, "kd");
    assert!(matches!(t.prompt, Some(crate::Prompt::FlowDelete(..))));
    assert_eq!(here(&t), "Here: confirm");
    keys(&mut t, "y");
    assert_eq!(crate::entries::load_all(&*kv).len(), 1, "{}", status(&t));
    assert_eq!(t.flows.flows.len(), 1);

    // A request saved with a flow id typed in: the dim line, a asks.
    let mut c = crate::load_collections(&*kv).remove(0);
    let mut r = c.requests[0].clone();
    r.name = "old run".into();
    r.url = "{{CFAAS_HOST}}/api/v1/executeFlow/lit-1".into();
    c.requests.push(r);
    crate::import::save_row(&*kv, &c).unwrap();
    t.poll_flows();
    assert_eq!(t.flows.adoptable, 1);
    let shown = screen(&mut t, 140, 40);
    assert!(shown.contains("1 flow saved as request:"), "{shown}");
    assert!(shown.contains("a moves it into Flows"), "{shown}");
    keys(&mut t, "a");
    assert!(matches!(t.prompt, Some(crate::Prompt::FlowsAdopt(1))));
    keys(&mut t, "y");
    assert_eq!(
        status(&t),
        "flows: no store backup here - run kludge http flows adopt"
    );
    assert_eq!(crate::load_collections(&*kv)[0].requests.len(), 3);
}

/// With another collection first in the tree, the curl form still starts
/// on the flow's own collection (cfaas), the verdict a flow of it.
#[test]
fn the_curl_form_starts_on_the_flows_collection() {
    let rt = net_rt();
    let (mut t, kv, _clip) = setup(&rt, "http://127.0.0.1:9");
    let mut r = crate::import::blank_request("post", "POST");
    r.url = "{{BASE}}/things".into();
    let c = crate::Collection {
        name: "aaa".into(),
        requests: vec![r],
        ..crate::Collection::default()
    };
    crate::import::save_row(&*kv, &c).unwrap();
    t.refresh_collections();
    assert_eq!(t.collections[0].name, "aaa");
    t.open_curl_import(EXEC_CURL, None);
    let ci = form(&t);
    assert_eq!(ci.collection(), "cfaas");
    assert!(
        matches!(ci.verdict(), crate::curl_import_form::Verdict::Flow(e) if e.collection == "cfaas")
    );
}
