use std::sync::Arc;

use kludge_storage::KvStore;
use kludge_tab_api::{SessionCtx, Tab};

use super::*;
use crate::test_support::{MemKv, copy_dir, fixture, keys, screen, settle};
use crate::{Pane, import::blank_request};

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

fn req_in(folder: &str, name: &str) -> SavedRequest {
    let mut r = blank_request(name, "GET");
    r.folder = folder.into();
    r
}

/// `alpha` (folder `f1` with `r1`, root `r2`, a var) and an empty `beta`.
fn seeded(rt: &tokio::runtime::Runtime) -> (HttpTab, Arc<dyn KvStore>) {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let mut alpha = Collection {
        name: "alpha".into(),
        folders: vec!["f1".into()],
        requests: vec![req_in("f1", "r1"), req_in("", "r2")],
        ..Collection::default()
    };
    alpha
        .vars
        .push(crate::import::kv("HOST", "alpha.example", true));
    import::save_row(&*kv, &alpha).unwrap();
    import::save_row(
        &*kv,
        &Collection {
            name: "beta".into(),
            ..Collection::default()
        },
    )
    .unwrap();
    let mut t = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    // These tests walk the tree: start it open (`[http] tree_start`).
    t.apply_tree_start(kludge_config::TreeStart::Open);
    (t, kv)
}

fn names(c: &Collection) -> Vec<(String, String)> {
    c.requests
        .iter()
        .map(|r| (r.folder.clone(), r.name.clone()))
        .collect()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

fn stored(kv: &Arc<dyn KvStore>, name: &str) -> Collection {
    load_collections(&**kv)
        .into_iter()
        .find(|c| c.name == name)
        .unwrap()
}

fn cursor_on(t: &mut HttpTab, row: SidebarRow) {
    t.sidebar_cursor = t.tree_rows().iter().position(|r| *r == row).unwrap();
}

/// Plan test 3: clone / rename / move / reorder / delete produce the
/// expected tree and persist; `y` / `p` copies a request between
/// collections; the open request's ref follows every change.
#[test]
fn tree_ops_produce_the_tree_and_persist() {
    let rt = rt();
    let (mut t, kv) = seeded(&rt);
    assert_eq!(t.focused, Pane::Sidebar);
    // alpha, f1/, r1, r2, beta
    assert_eq!(t.tree_rows().len(), 5);
    let s = screen(&mut t, 120, 30);
    assert!(s.contains("- f1/") && s.contains("    > GET    r1"), "{s}");

    // Open r2: the ref must follow it through the changes below.
    cursor_on(&mut t, SidebarRow::Request { col: 0, req: 1 });
    keys(&mut t, "\n");
    let open = |t: &HttpTab| match t.current {
        Some(SidebarRef::Request { col, req }) => {
            Some(t.collections[col].requests[req].name.clone())
        }
        _ => None,
    };
    assert_eq!(open(&t).as_deref(), Some("r2"));

    // c: clone r1 (the form suggests `r1 copy`).
    cursor_on(&mut t, SidebarRow::Request { col: 0, req: 0 });
    keys(&mut t, "c");
    assert!(t.captures_input(), "the name form owns the keys");
    assert!(screen(&mut t, 120, 30).contains("clone r1"));
    keys(&mut t, "\n");
    assert_eq!(
        names(&stored(&kv, "alpha")),
        pairs(&[("f1", "r1"), ("f1", "r1 copy"), ("", "r2")])
    );
    assert_eq!(open(&t).as_deref(), Some("r2"), "{:?}", t.current);

    // r: rename the clone (the cursor is on it).
    keys(&mut t, "r\x08\x08\x08\x08\x08\x08\x08r3\n");
    assert_eq!(
        names(&stored(&kv, "alpha")),
        pairs(&[("f1", "r1"), ("f1", "r3"), ("", "r2")])
    );
    // A clash is refused in the form, which stays open.
    keys(&mut t, "r\x08\x08r1\n");
    assert!(
        t.tree.form.is_some() && status(&t).contains("exists"),
        "{}",
        status(&t)
    );
    keys(&mut t, "\x1b");

    // K: r3 above r1 (siblings in f1 only).
    keys(&mut t, "K");
    assert_eq!(
        names(&stored(&kv, "alpha")),
        pairs(&[("f1", "r3"), ("f1", "r1"), ("", "r2")])
    );
    keys(&mut t, "J");
    assert_eq!(
        names(&stored(&kv, "alpha")),
        pairs(&[("f1", "r1"), ("f1", "r3"), ("", "r2")])
    );

    // m: r3 to beta's root (targets: alpha/, beta/).
    keys(&mut t, "m");
    let p = t.tree.picker.as_ref().unwrap();
    assert_eq!(p.targets, vec![(0, String::new()), (1, String::new())]);
    assert!(screen(&mut t, 120, 30).contains("move r3 to"));
    keys(&mut t, "j\n");
    assert_eq!(
        names(&stored(&kv, "alpha")),
        pairs(&[("f1", "r1"), ("", "r2")])
    );
    assert_eq!(names(&stored(&kv, "beta")), pairs(&[("", "r3")]));
    assert_eq!(open(&t).as_deref(), Some("r2"));

    // N / n: a folder under alpha, a request in it.
    cursor_on(&mut t, SidebarRow::Collection { col: 0 });
    keys(&mut t, "Nf2\n");
    assert_eq!(
        stored(&kv, "alpha").folders,
        vec!["f1".to_string(), "f2".to_string()]
    );
    assert_eq!(
        t.cursor_row(),
        Some(SidebarRow::Folder { col: 0, folder: 1 })
    );
    keys(&mut t, "nr9\n");
    assert!(names(&stored(&kv, "alpha")).contains(&("f2".to_string(), "r9".to_string())));
    assert_eq!(
        open(&t).as_deref(),
        Some("r9"),
        "a clean working copy loads it"
    );
    let r2 = t.collections[0]
        .requests
        .iter()
        .position(|r| r.name == "r2")
        .unwrap();
    t.select_req(0, r2);
    keys(&mut t, "\n");
    assert_eq!(open(&t).as_deref(), Some("r2"));

    // y / p: r1 from alpha into beta; again -> `r1 copy`.
    cursor_on(&mut t, SidebarRow::Request { col: 0, req: 0 });
    keys(&mut t, "y");
    cursor_on(&mut t, SidebarRow::Collection { col: 1 });
    keys(&mut t, "pp");
    assert_eq!(
        names(&stored(&kv, "beta")),
        pairs(&[("", "r3"), ("", "r1"), ("", "r1 copy")])
    );

    // A folder rename carries its requests.
    let f2 = t.collections[0]
        .folders
        .iter()
        .position(|f| f == "f2")
        .unwrap();
    cursor_on(&mut t, SidebarRow::Folder { col: 0, folder: f2 });
    keys(&mut t, "r\x08\x08g2\n");
    assert!(names(&stored(&kv, "alpha")).contains(&("g2".to_string(), "r9".to_string())));

    // d: the f1 folder (and r1), after a y/n question.
    cursor_on(&mut t, SidebarRow::Folder { col: 0, folder: 0 });
    keys(&mut t, "d");
    assert!(screen(&mut t, 120, 30).contains("folder f1/ and its 1 request(s)"));
    keys(&mut t, "y");
    let a = stored(&kv, "alpha");
    assert_eq!(a.folders, vec!["g2".to_string()]);
    assert_eq!(names(&a), pairs(&[("", "r2"), ("g2", "r9")]));
    assert_eq!(open(&t).as_deref(), Some("r2"));
    // d on a request; n answers no.
    let r9 = t.collections[0]
        .requests
        .iter()
        .position(|r| r.name == "r9")
        .unwrap();
    t.select_req(0, r9);
    keys(&mut t, "dn");
    assert_eq!(names(&stored(&kv, "alpha")).len(), 2);
    keys(&mut t, "dy");
    assert_eq!(names(&stored(&kv, "alpha")), pairs(&[("", "r2")]));
    assert_eq!(open(&t).as_deref(), Some("r2"));
    // What the tab holds is what is stored.
    for c in &t.collections {
        assert_eq!(*c, stored(&kv, &c.name));
    }
    // Renaming a collection re-sorts; the ref still follows.
    cursor_on(&mut t, SidebarRow::Collection { col: 0 });
    keys(&mut t, "r\x08\x08\x08\x08\x08zeta\n");
    assert_eq!(
        t.collections
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["beta", "zeta"]
    );
    assert_eq!(open(&t).as_deref(), Some("r2"));
    assert!(load_collections(&*kv).iter().all(|c| c.name != "alpha"));
}

/// `I` imports through the form off the key path; another session's tab
/// picks the new collection up from the generation, without a key.
#[test]
fn i_imports_in_the_background_and_other_sessions_see_it() {
    let rt = rt();
    let (mut a, kv) = seeded(&rt);
    let mut b = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    let dir = import::scratch_dir("tab-import").join("users-api");
    copy_dir(&fixture("bruno-users-api"), &dir);
    // `I` is a picker (8.6): the clipboard's curl or a file or folder.
    keys(&mut a, "I");
    assert!(screen(&mut a, 120, 30).contains("curl from the clipboard"));
    keys(&mut a, "2");
    let s = screen(&mut a, 120, 30);
    assert!(
        s.contains("import: Bruno folder, Postman, OpenAPI, Insomnia, HAR or curl"),
        "{s}"
    );
    keys(&mut a, &format!("{}\t\x08y\n", dir.display()));
    assert!(!a.captures_input());
    assert!(settle(&mut a, |t| !t.tree_busy() && t.collections.len() == 3));
    assert!(
        status(&a).starts_with("imported users-api (Bruno): 3 request(s), 2 folder(s), linked"),
        "{}",
        status(&a)
    );
    let c = a
        .collections
        .iter()
        .find(|c| c.name == "users-api")
        .unwrap();
    assert!(!c.linked_path.is_empty());
    assert_eq!(
        a.cursor_row(),
        Some(SidebarRow::Collection { col: 2 }),
        "on the new one"
    );
    assert!(screen(&mut a, 120, 30).contains("users-api  (3)  [linked]"));
    assert!(
        settle(&mut b, |t| t.collections.len() == 3),
        "session B follows"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// A load that began before an import's write (another writer moved the
/// generation meanwhile) lands after the import's answer, without the new
/// collection: the selection waits for the reload the import asked for
/// instead of being used up by the early load - the race behind a rare
/// `i_imports_in_the_background_and_other_sessions_see_it` failure
/// (`on the new one`: the cursor left on `col 0`). With no reload to
/// come, a name the load lacks is dropped.
#[test]
fn an_early_load_does_not_lose_the_imports_selection() {
    let rt = rt();
    let (mut a, kv) = seeded(&rt);
    assert!(settle(&mut a, |t| !t.tree_busy()));
    let early = load_collections(&*kv);
    import::save_row(
        &*kv,
        &Collection {
            name: "gamma".into(),
            ..Collection::default()
        },
    )
    .unwrap();
    // What `TreeIo::Imported` leaves: the name, and a reload wanted.
    a.tree.select_after = Some("gamma".into());
    a.tree.reload_wanted = true;
    a.adopt_collections(early.clone());
    assert_eq!(a.tree.select_after.as_deref(), Some("gamma"));
    assert!(settle(&mut a, |t| !t.tree_busy() && t.collections.len() == 3));
    assert_eq!(a.cursor_row(), Some(SidebarRow::Collection { col: 2 }));
    assert!(a.tree.select_after.is_none());
    // No reload to come: dropped, the cursor stays.
    a.tree.select_after = Some("nope".into());
    a.adopt_collections(load_collections(&*kv));
    assert!(a.tree.select_after.is_none());
    assert_eq!(a.cursor_row(), Some(SidebarRow::Collection { col: 2 }));
}

/// Plan test 8: `R` after a file change updates the tree; with
/// `[http] watch_linked` the change is merged via `poll`, no key.
#[test]
fn linked_refresh_on_r_and_from_the_watcher() {
    let rt = rt();
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let dir = import::scratch_dir("tab-linked").join("users-api");
    copy_dir(&fixture("bruno-users-api"), &dir);
    import::import_into_store(&kv, &dir, true).unwrap();
    let mut t = HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default());
    let url = |t: &HttpTab, name: &str| {
        t.collections
            .iter()
            .find(|c| c.name == "users-api")
            .unwrap()
            .requests
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.url.clone())
            .unwrap_or_default()
    };
    let edit = |file: &str, from: &str, to: &str| {
        let f = dir.join(file);
        let text = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, text.replace(from, to)).unwrap();
    };

    edit("admin/stats.bru", "/admin/stats", "/admin/stats/v2");
    keys(&mut t, "R");
    assert!(settle(&mut t, |t| !t.tree_busy()));
    assert_eq!(url(&t, "stats"), "{{baseUrl}}/admin/stats/v2");
    assert_eq!(status(&t), "refreshed users-api: +0 ~1 -0");
    assert!(t.tree.last_refresh.is_some());
    // Not linked: R says so.
    let mut plain = Collection {
        name: "plain".into(),
        ..Collection::default()
    };
    plain.requests.push(blank_request("x", "GET"));
    import::save_row(&*kv, &plain).unwrap();
    assert!(settle(&mut t, |t| t.collections.len() == 2 && !t.tree_busy()));
    let plain = t
        .collections
        .iter()
        .position(|c| c.name == "plain")
        .unwrap();
    cursor_on(&mut t, SidebarRow::Collection { col: plain });
    keys(&mut t, "R");
    assert!(status(&t).contains("plain is not linked"), "{}", status(&t));

    // The watcher: on, a change lands with polls only.
    let mut cfg = kludge_config::Config::default();
    cfg.http.watch_linked = true;
    t.config_changed(&Arc::new(cfg));
    t.poll();
    assert!(t.tree.watcher.is_some());
    // FSEvents takes a moment to start delivering.
    std::thread::sleep(std::time::Duration::from_millis(500));
    edit(
        "users/create-user.bru",
        "{{baseUrl}}/users",
        "{{baseUrl}}/people",
    );
    assert!(
        settle(&mut t, |t| url(t, "create user") == "{{baseUrl}}/people"),
        "watched change merged: {}",
        status(&t)
    );
    assert!(
        status(&t).starts_with("refreshed users-api: +0 ~1 -0"),
        "{}",
        status(&t)
    );
    // Off again: the watcher goes.
    t.config_changed(&Arc::new(kludge_config::Config::default()));
    t.poll();
    assert!(t.tree.watcher.is_none());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// The collection's vars live in the sidebar: on the collection row the
/// grid shows under the tree, `v` focuses it, `a` adds through the form,
/// `w` saves (a disabled var keeps its flag); the request pane's Vars
/// sub-tab is the request's own vars, not these.
#[test]
fn collection_vars_live_in_the_sidebar_grid() {
    let rt = rt();
    let (mut t, kv) = seeded(&rt);
    // The Vars sub-tab is the request's own vars, not the collection's.
    assert!(t.vars_pre.is_empty() && t.vars_post.is_empty());
    let mut a = stored(&kv, "alpha");
    a.vars.push(crate::import::kv("OFF", "1", false));
    import::save_row(&*kv, &a).unwrap();
    assert!(settle(&mut t, |t| t.collections[0].vars.len() == 2));
    cursor_on(&mut t, SidebarRow::Collection { col: 0 });
    t.sync_coll_vars();
    let s = screen(&mut t, 160, 40);
    assert!(
        s.contains("collection: alpha") && s.contains("[vars]") && s.contains("HOST"),
        "{s}"
    );
    // On a request row, without `v`: no grid.
    cursor_on(&mut t, SidebarRow::Request { col: 0, req: 0 });
    t.sync_coll_vars();
    assert!(t.coll_vars.is_none());
    keys(&mut t, "v");
    assert!(t.coll_vars_focused());
    keys(&mut t, "a");
    assert!(t.captures_input());
    assert!(screen(&mut t, 160, 40).contains("add var under [vars]"));
    keys(&mut t, "PORT\t8080\n");
    assert!(t.coll_vars.as_ref().unwrap().grid.dirty());
    keys(&mut t, "w");
    let a = stored(&kv, "alpha");
    let got: Vec<(&str, &str, bool)> = a
        .vars
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str(), v.enabled))
        .collect();
    assert_eq!(
        got,
        vec![
            ("HOST", "alpha.example", true),
            ("OFF", "1", false),
            ("PORT", "8080", true)
        ]
    );
    assert_eq!(t.resolve_vars("{{PORT}}"), "8080");
    // h back to the tree; j moves the tree again.
    keys(&mut t, "h");
    assert!(!t.coll_vars_focused());
    keys(&mut t, "j");
    assert_eq!(t.cursor_row(), Some(SidebarRow::Request { col: 0, req: 1 }));
}

/// A 16-row sample of the sidebar with folders, a linked collection and
/// the vars grid (`HTTP_DUMP=1` prints it); ASCII / box drawing only.
#[test]
fn the_collections_sidebar_sample() {
    let rt = rt();
    let (mut t, _) = seeded(&rt);
    cursor_on(&mut t, SidebarRow::Collection { col: 0 });
    t.sync_coll_vars();
    let s = screen(&mut t, 144, 16);
    let side: Vec<String> = s.lines().map(|l| l.chars().take(36).collect()).collect();
    let side = side.join("\n");
    if std::env::var_os("HTTP_DUMP").is_some() {
        println!("{side}");
    }
    assert!(
        side.chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)),
        "{side}"
    );
}

/// `alpha` (folder `f1` with `r1`, root `r2`) and `beta`, as a fresh tab
/// sees them: no `tree_start` applied yet.
fn fresh(rt: &tokio::runtime::Runtime, kv: &Arc<dyn KvStore>) -> HttpTab {
    HttpTab::new(kv.clone(), rt.handle().clone(), &SessionCtx::default())
}

fn seeded_kv() -> Arc<dyn KvStore> {
    let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
    let alpha = Collection {
        name: "alpha".into(),
        folders: vec!["f1".into()],
        requests: vec![req_in("f1", "r1"), req_in("", "r2")],
        ..Collection::default()
    };
    import::save_row(&*kv, &alpha).unwrap();
    import::save_row(
        &*kv,
        &Collection {
            name: "beta".into(),
            requests: vec![req_in("", "b1")],
            ..Collection::default()
        },
    )
    .unwrap();
    kv
}

/// Plan test 5: the tree starts collapsed (every collection and folder
/// closed); `zR` opens all, `zM` closes all, `za` folds the row; `open`
/// starts it open.
#[test]
fn the_tree_starts_collapsed_and_zr_zm_open_and_close_all() {
    let rt = rt();
    let kv = seeded_kv();
    let mut t = fresh(&rt, &kv);
    assert_eq!(
        t.tree_rows(),
        vec![
            SidebarRow::Collection { col: 0 },
            SidebarRow::Collection { col: 1 }
        ],
        "collapsed on open"
    );
    t.apply_tree_start(kludge_config::TreeStart::Collapsed);
    assert_eq!(t.tree_rows().len(), 2, "collapsed is the default");
    keys(&mut t, "zR");
    // alpha, f1, r1, r2, beta, b1.
    assert_eq!(t.tree_rows().len(), 6, "zR opens every folder");
    assert!(!t.tree.z_pending);
    // The cursor on r1 (inside f1): zM closes all, the cursor on alpha.
    cursor_on(&mut t, SidebarRow::Request { col: 0, req: 0 });
    keys(&mut t, "z");
    let sheet = t.which_key().expect("z is pending");
    assert_eq!(sheet.level, "http/z");
    assert!(sheet.entries.iter().any(|e| e.key == "R"));
    keys(&mut t, "M");
    assert_eq!(t.tree_rows().len(), 2, "zM closes every folder");
    assert_eq!(t.cursor_row(), Some(SidebarRow::Collection { col: 0 }));
    // za on alpha: open it - its folder stays closed.
    keys(&mut t, "za");
    assert_eq!(t.tree_rows().len(), 4, "alpha, f1 (closed), r2, beta");
    // z then Esc cancels; z then another key is that key.
    keys(&mut t, "z\x1b");
    assert!(!t.tree.z_pending && t.which_key().is_none());
    // `open` opens it at the start.
    let mut u = fresh(&rt, &kv);
    u.apply_tree_start(kludge_config::TreeStart::Open);
    assert_eq!(u.tree_rows().len(), 6);
    // Applied once: a later config reload doesn't refold.
    u.apply_tree_start(kludge_config::TreeStart::Collapsed);
    assert_eq!(u.tree_rows().len(), 6);
}

/// Plan test 5: `remember` writes a collection's folds to `http/ui` when a
/// key changes them, and a new tab in `remember` mode finds them again.
#[test]
fn remember_round_trips_the_folds_through_http_ui() {
    let rt = rt();
    let kv = seeded_kv();
    let mut t = fresh(&rt, &kv);
    t.apply_tree_start(kludge_config::TreeStart::Remember);
    assert_eq!(t.tree_rows().len(), 2, "no rows yet: collapsed");
    // Open alpha (Enter on a collection folds it open) and its folder.
    cursor_on(&mut t, SidebarRow::Collection { col: 0 });
    keys(&mut t, "l");
    cursor_on(&mut t, SidebarRow::Folder { col: 0, folder: 0 });
    keys(&mut t, "l");
    assert_eq!(t.tree_rows().len(), 5, "alpha, f1, r1, r2, beta");
    let row = kv.get(crate::tree::TREE_UI, b"alpha").unwrap().expect("written");
    let row: crate::tree::FoldRow = serde_json::from_slice(&row).unwrap();
    assert!(row.open && row.closed.is_empty(), "{row:?}");
    assert!(
        kv.get(crate::tree::TREE_UI, b"beta").unwrap().is_none(),
        "only the changed collection is written"
    );
    let mut u = fresh(&rt, &kv);
    u.apply_tree_start(kludge_config::TreeStart::Remember);
    assert_eq!(u.tree_rows(), t.tree_rows(), "the folds come back");
    // Not in `collapsed` mode, which never reads them.
    let mut w = fresh(&rt, &kv);
    w.apply_tree_start(kludge_config::TreeStart::Collapsed);
    assert_eq!(w.tree_rows().len(), 2);
}
