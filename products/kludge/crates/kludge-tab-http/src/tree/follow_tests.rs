//! Open request tabs and the store: a clean tab follows another window's
//! save, a dirty one is kept and marked `+!`, a deleted request leaves a
//! draft, and the unsaved state is shown (`follow_store`).
//!
//! Two `HttpTab`s over one store stand in for two windows; the second
//! sees the first's write through the generation and `drain_tree`
//! (`settle` gates on the state, never the clock).

use std::sync::Arc;

use kludge_storage::KvStore;
use kludge_tab_api::{SessionCtx, Tab};

use crate::test_support::{MemKv, keys, screen, settle, tab_with_requests};
use crate::{ELSEWHERE_TITLE, HttpTab, KvPair, Pane, SidebarRef, UNSAVED_SENT, UNSAVED_TITLE};

const R1: &str = "https://example.invalid/r1";
const MOVED: &str = "https://example.invalid/moved";

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

fn status(t: &HttpTab) -> String {
    t.status
        .as_ref()
        .map(|(m, _)| m.clone())
        .unwrap_or_default()
}

/// Window A (with `api`: `r1`, `r2`) and window B over the same store.
fn two_windows(rt: &tokio::runtime::Runtime) -> (HttpTab, HttpTab, Arc<dyn KvStore>) {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let a = tab_with_requests(rt, kv.clone(), 2);
    let mut b = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    b.apply_tree_start(kludge_config::TreeStart::Open);
    (a, b, kv)
}

/// The stored `api/r1`.
fn stored_r1(kv: &Arc<dyn KvStore>) -> crate::SavedRequest {
    crate::load_collections(&**kv)
        .into_iter()
        .find(|c| c.name == "api")
        .and_then(|c| c.requests.into_iter().find(|r| r.name == "r1"))
        .expect("api/r1 stored")
}

fn header(key: &str, value: &str) -> KvPair {
    KvPair {
        key: key.into(),
        value: value.into(),
        enabled: true,
        secret: false,
    }
}

/// A edits `r1`'s URL and saves it.
fn a_saves_moved(a: &mut HttpTab) {
    a.url = MOVED.into();
    a.dirty = true;
    keys(a, "S");
    assert!(!a.dirty);
}

#[test]
fn a_clean_open_tab_follows_a_save_from_another_session() {
    let rt = rt();
    let (mut a, mut b, kv) = two_windows(&rt);
    keys(&mut a, "j\n");
    keys(&mut b, "j\n");
    assert_eq!((a.url.as_str(), b.url.as_str()), (R1, R1));
    b.show_response(200, vec![], "b's response");
    b.request_tab = 1;

    a_saves_moved(&mut a);
    assert_eq!(stored_r1(&kv).url, MOVED);
    assert!(
        settle(&mut b, |t| !t.tree_busy() && t.url == MOVED),
        "B follows the store: {}",
        b.url
    );
    assert!(!b.dirty && !b.elsewhere);
    assert_eq!(b.live_job().state.url, MOVED, "a send from B uses it");
    assert!(status(&b).contains("api/r1 reloaded"), "{}", status(&b));
    // The response and the sub-tab stay.
    assert_eq!(
        b.resp_doc().map(|d| d.text.clone()).as_deref(),
        Some("b's response")
    );
    assert_eq!(b.request_tab, 1);
}

#[test]
fn a_parked_clean_tab_follows_too() {
    let rt = rt();
    let (mut a, mut b, _kv) = two_windows(&rt);
    // B: r1 in tab 1 (parked), r2 in tab 2 (in front).
    keys(&mut b, "j\nj\n");
    assert_eq!((b.slots.len(), b.active_slot), (2, 1));
    keys(&mut a, "j\n");

    a_saves_moved(&mut a);
    assert!(
        settle(&mut b, |t| !t.tree_busy() && t.slots[0].url == MOVED),
        "the parked tab follows: {}",
        b.slots[0].url
    );
    assert!(!b.slots[0].dirty);
    assert_eq!(
        b.url, "https://example.invalid/r2",
        "the live tab untouched"
    );
    keys(&mut b, "gt");
    assert_eq!(b.active_slot, 0);
    assert_eq!(b.url, MOVED);
    assert_eq!(b.live_job().state.url, MOVED);
}

#[test]
fn a_dirty_tab_is_kept_and_marked() {
    let rt = rt();
    let (mut a, mut b, kv) = two_windows(&rt);
    keys(&mut a, "j\n");
    keys(&mut b, "j\n");
    // B edits the headers and doesn't save.
    b.headers.push(header("X-From-B", "1"));
    b.dirty = true;

    a_saves_moved(&mut a);
    assert!(
        settle(&mut b, |t| !t.tree_busy() && t.elsewhere),
        "B is marked"
    );
    assert!(b.dirty);
    assert_eq!(b.url, R1, "B's copy kept");
    assert!(b.headers.iter().any(|h| h.key == "X-From-B"));
    let s = screen(&mut b, 160, 40);
    assert!(s.contains(" 1 GET r1+! "), "{s}");
    assert!(s.contains(ELSEWHERE_TITLE), "{s}");
    assert!(!s.contains(UNSAVED_TITLE), "{s}");

    // `S` in B overwrites the store; A, clean, follows B.
    keys(&mut b, "S");
    assert!(!b.dirty && !b.elsewhere);
    let r = stored_r1(&kv);
    assert_eq!(r.url, R1);
    assert!(r.headers.iter().any(|h| h.key == "X-From-B"));
    let s = screen(&mut b, 160, 40);
    assert!(s.contains(" 1 GET r1 ") && !s.contains("r1+"), "{s}");
    assert!(
        settle(&mut a, |t| !t.tree_busy() && t.url == R1),
        "A follows: {}",
        a.url
    );
    assert!(a.headers.iter().any(|h| h.key == "X-From-B"));
    assert!(!a.dirty);
}

/// A body editor open on a clean tab: the tab is left alone and counts
/// as dirty.
#[test]
fn an_open_body_editor_keeps_the_tab() {
    let rt = rt();
    let (mut a, mut b, _kv) = two_windows(&rt);
    keys(&mut a, "j\n");
    keys(&mut b, "j\n");
    b.open_body_editor(crate::EditTarget::Body);
    assert!(b.body_edit.is_some() && !b.dirty);

    a_saves_moved(&mut a);
    assert!(settle(&mut b, |t| !t.tree_busy() && t.elsewhere));
    assert!(b.dirty);
    assert_eq!(b.url, R1);
    assert!(b.body_edit.is_some());
}

#[test]
fn a_deleted_request_leaves_a_draft() {
    let rt = rt();
    let (mut a, mut b, kv) = two_windows(&rt);
    keys(&mut b, "j\n");
    assert!(!b.dirty);
    // A deletes r1 (the cursor is on it in A's tree).
    keys(&mut a, "j");
    keys(&mut a, "dy");
    assert!(
        crate::load_collections(&*kv)[0]
            .requests
            .iter()
            .all(|r| r.name != "r1")
    );

    assert!(
        settle(&mut b, |t| !t.tree_busy() && t.current.is_none()),
        "B's tab lost its request"
    );
    assert!(b.dirty && !b.elsewhere, "a draft");
    assert_eq!(b.url, R1, "the fields kept");
    assert!(
        status(&b).contains("kept here as an unsaved draft"),
        "{}",
        status(&b)
    );
    let s = screen(&mut b, 160, 40);
    assert!(s.contains(" 1 GET /r1+ "), "{s}");
    assert!(s.contains(UNSAVED_TITLE), "{s}");
}

#[test]
fn the_unsaved_title_and_status_lines() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut t = tab_with_requests(&rt, kv.clone(), 1);
    keys(&mut t, "j\n");
    let s = screen(&mut t, 120, 40);
    assert!(!s.contains(UNSAVED_TITLE.trim()), "clean: {s}");

    t.url.push_str("?edited=1");
    t.dirty = true;
    let s = screen(&mut t, 120, 40);
    assert!(s.contains(UNSAVED_TITLE), "dirty: {s}");

    // A send from the dirty tab says the edits are this window's only.
    // (The runtime is never driven: nothing leaves the process.)
    t.send_request();
    assert_eq!(status(&t), UNSAVED_SENT);

    // The Here section names what `S` shares.
    t.focused = Pane::Request;
    let here = t.help_here();
    assert_eq!(here.title, "Here: request pane");
    assert_eq!(
        here.bindings[0],
        (
            "S",
            "save the request (other windows follow a saved request; unsaved edits stay in this window)"
        )
    );
    assert_eq!(here.bindings.iter().filter(|(k, _)| *k == "S").count(), 1);

    t.focused = Pane::Sidebar;
    keys(&mut t, "S");
    assert_eq!(status(&t), "saved - every window has it now");
    let s = screen(&mut t, 120, 40);
    assert!(!s.contains(UNSAVED_TITLE.trim()), "saved: {s}");

    // A clean send keeps the old line.
    t.response = crate::ResponseState::None;
    t.send_request();
    assert!(status(&t).starts_with("sending: GET "), "{}", status(&t));
}

#[test]
fn own_save_does_not_reload_its_own_tab() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut a = tab_with_requests(&rt, kv.clone(), 1);
    keys(&mut a, "j\n");
    a_saves_moved(&mut a);
    assert_eq!(status(&a), "saved - every window has it now");
    // A reload of its own write: nothing to follow.
    a.tree.reload_wanted = true;
    assert!(settle(&mut a, |t| !t.tree_busy()));
    assert_eq!(a.url, MOVED);
    assert!(!a.dirty && !a.elsewhere);
    assert_eq!(
        status(&a),
        "saved - every window has it now",
        "no reload note"
    );
    // An edit after the save survives the reload of that save, unmarked.
    a.url.push_str("?more=1");
    a.dirty = true;
    a.tree.reload_wanted = true;
    assert!(settle(&mut a, |t| !t.tree_busy()));
    assert!(a.dirty && !a.elsewhere);
    assert_eq!(a.url, format!("{MOVED}?more=1"));
    assert_eq!(a.current, Some(SidebarRef::Request { col: 0, req: 0 }));
}
