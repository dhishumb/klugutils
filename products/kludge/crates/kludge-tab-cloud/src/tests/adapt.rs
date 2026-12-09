//! The Adapt view over the Adapt mocks (plan `cloud-adapt-view.md`
//! revision 2, tests 3 - 6): `A` on a provider hash opens it (any other
//! key: the status line), the requests, every section, the version
//! diff, the user masking, a failing user store, the export, discovery
//! across two deployments, the ways out, ASCII; and the probe
//! (`#[ignore]`).

use super::*;
use crate::adapt::{Role, now_ms};
use crate::mock::{self, adapt_env, adapt_key, adapt_mocks, adapt_table, adapt_user};

/// The Valkey keys (sorted): `adaptv2:dev:not-a-provider`, then
/// `adaptv2:dev:provider-000` .. ; `A` on provider `i`, settled.
fn open_provider(t: &mut CloudTab, i: usize) {
    settle(t);
    let key = adapt_key(i);
    let row = t
        .valkey
        .listed()
        .iter()
        .position(|k| *k == key)
        .unwrap_or_else(|| panic!("{key} not listed: {:?}", t.valkey.listed()));
    t.valkey.base.focus = Focus::Middle;
    t.valkey.base.mid.home(false);
    t.valkey.base.mid.move_by(row as isize);
    press(t, KeyCode::Char('A'));
    settle(t);
    assert_eq!(t.active_view(), ViewId::Adapt, "{}", t.status_text());
}

/// Put the left cursor on `s` and settle.
fn section(t: &mut CloudTab, s: crate::views::adapt::Section) {
    let i = crate::views::adapt::Section::ALL
        .iter()
        .position(|x| *x == s)
        .unwrap();
    t.adapt.base.focus = Focus::Left;
    t.adapt.base.left.home(false);
    press(t, KeyCode::Char('g'));
    for _ in 0..i {
        press(t, KeyCode::Char('j'));
    }
    settle(t);
}

fn line_with<'a>(s: &'a str, what: &str) -> &'a str {
    s.lines()
        .find(|l| l.contains(what))
        .unwrap_or_else(|| panic!("{what:?} not on screen:\n{s}"))
}

fn ddb_calls(m: &Mocks) -> Vec<String> {
    calls(&m.ddb.calls)
}

/// Plan test 3: `A` on a hash with `metadata.provider_id` opens the view
/// on that provider; any other key leaves Valkey with the status line;
/// every request is a Query / GetItem with the right keys - no Scan.
#[test]
fn a_opens_the_provider_from_its_hash() {
    let mocks = adapt_mocks(6, 0);
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    settle(&mut t);
    all_keys(&mut t);
    // The first key: a hash without metadata.provider_id.
    assert_eq!(t.valkey.listed()[0], mock::ADAPT_NOT_A_PROVIDER);
    t.valkey.base.focus = Focus::Middle;
    press(&mut t, KeyCode::Char('A'));
    settle(&mut t);
    assert_eq!(t.active_view(), ViewId::Valkey);
    assert!(
        t.status_text()
            .contains("A: not an Adapt provider hash (no metadata.provider_id)"),
        "{}",
        t.status_text()
    );
    assert!(ddb_calls(&mocks).is_empty(), "nothing read from DynamoDB");
    // A string key: no hash at all.
    press(&mut t, KeyCode::Char('G'));
    settle(&mut t);
    press(&mut t, KeyCode::Char('A'));
    settle(&mut t);
    assert_eq!(t.active_view(), ViewId::Valkey);
    assert!(
        t.status_text().contains("not an Adapt provider hash"),
        "{}",
        t.status_text()
    );

    open_provider(&mut t, 1);
    let s = screen(&mut t);
    assert!(s.contains("Adapt: provider-001 (dev)"), "{s}");
    let strip = s.lines().next().unwrap();
    assert!(
        strip.contains(" Adapt ") && !strip.contains("4 Adapt"),
        "{strip}"
    );
    assert!(s.contains("\u{2502}Provider 4 "), "LATEST + 3: {s}");
    let (pid, _) = mock::adapt_provider(1);
    let c = ddb_calls(&mocks);
    assert!(
        c.iter()
            .all(|x| x.starts_with("Query ") || x.starts_with("GetItem ") || x == "ListTables"),
        "{c:#?}"
    );
    assert!(!c.iter().any(|x| x.starts_with("Scan")), "{c:#?}");
    assert_eq!(c.iter().filter(|x| *x == "ListTables").count(), 1);
    let has = |p: &str| c.iter().any(|x| x.starts_with(p));
    assert!(has(&format!(
        "Query {} #k0 = :k0",
        adapt_table(Role::Provider)
    )));
    assert!(has(&format!(
        "GetItem {} {{\"entityId\":{{\"S\":\"{pid}\"}}}}",
        adapt_table(Role::Rbac)
    )));
    assert!(has(&format!("Query {}", adapt_table(Role::Install))));
    assert!(has(&format!("Query {}", adapt_table(Role::Runtime))));
    assert!(has(&format!(
        "GetItem {} {{\"install_id\":{{\"S\":\"inst-001-1\"}}}}",
        adapt_table(Role::Install)
    )));
    for n in [1, 2, 3, 4] {
        assert!(
            has(&format!(
                "GetItem {} {{\"userId\":{{\"S\":\"{}\"}}}}",
                adapt_table(Role::User),
                adapt_user(n)
            )),
            "user {n}: {c:#?}"
        );
    }
    // The bodies: versions by PK newest first, installs on the index.
    let bodies = mocks.ddb.bodies();
    let v = bodies
        .iter()
        .find(|b| b["TableName"] == adapt_table(Role::Provider))
        .unwrap();
    assert_eq!(v["ExpressionAttributeValues"][":k0"], json!({"S": pid}));
    assert_eq!(v["ScanIndexForward"], false);
    let i = bodies
        .iter()
        .find(|b| b["TableName"] == adapt_table(Role::Install))
        .unwrap();
    assert_eq!(i["IndexName"], "provider-id-index");
    assert_eq!(i["Limit"], 50);
    // A second `A` on another provider: the table list is not read again.
    press(&mut t, KeyCode::Esc);
    assert_eq!(t.active_view(), ViewId::Valkey);
    open_provider(&mut t, 0);
    assert_eq!(
        ddb_calls(&mocks)
            .iter()
            .filter(|x| *x == "ListTables")
            .count(),
        1,
        "once per session"
    );
    assert!(screen(&mut t).contains("Adapt: provider-000 (dev)"));
}

/// Plan test 3: the registry's `install_id` resolves by `GetItem` even
/// when the install index has no page for the provider.
#[test]
fn the_registry_install_resolves_without_the_index_page() {
    use crate::views::adapt::Section;
    let mocks = adapt_mocks(6, 0);
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    open_provider(&mut t, 4);
    section(&mut t, Section::Installs);
    let s = screen(&mut t);
    assert!(s.contains("no install on the provider-id index"), "{s}");
    section(&mut t, Section::Runtime);
    let s = screen_at(&mut t, 160, 60);
    assert!(
        s.contains("LIVE     v3    install inst-004-1  2h ago"),
        "{s}"
    );
    assert!(s.contains("STAGING  (none)"), "{s}");
    assert!(
        s.contains("== install inst-004-1 ==") && s.contains("status        COMPLETED"),
        "{s}"
    );
    assert!(ddb_calls(&mocks).iter().any(|c| c.starts_with(&format!(
        "GetItem {} {{\"install_id\":{{\"S\":\"inst-004-1\"}}}}",
        adapt_table(Role::Install)
    ))));
    section(&mut t, Section::Health);
    let s = screen_at(&mut t, 160, 40);
    assert!(
        s.contains("[ok]   the LIVE install inst-004-1 is COMPLETED"),
        "{s}"
    );
}

/// Plan test 4: the sections from the fixture - versions with `LATEST`
/// first and the `d` diff; roles with resolved people; the installs'
/// line; the runtime with its install; People masked; Cache with the
/// README rendered; Health.
#[test]
fn the_sections_render_from_the_fixture() {
    use crate::views::adapt::Section;
    let mocks = adapt_mocks(6, 0);
    let (mut t, clip) = tab(&mocks, adapt_env("dev"));
    open_provider(&mut t, 1);
    // Provider: LATEST first, then v3 v2 v1; the record with mappings
    // folded.
    section(&mut t, Section::Provider);
    press(&mut t, KeyCode::Char(']'));
    let s = screen(&mut t);
    let latest = s.find("LATEST ").unwrap();
    let v3 = s.find("v3      ").unwrap();
    assert!(latest < v3, "{s}");
    assert!(
        screen_at(&mut t, 200, 40).contains("by Given2 Family2 (a000002)"),
        "{s}"
    );
    assert!(s.contains("\"mappings\": {"), "{s}");
    assert!(!s.contains("\"README\""), "mappings folded: {s}");
    // `d` on LATEST says to pick a numbered one; on v3 the diff.
    press(&mut t, KeyCode::Char('d'));
    assert!(t.status_text().contains("pick a numbered version"));
    press(&mut t, KeyCode::Char('j'));
    press(&mut t, KeyCode::Char('d'));
    assert_eq!(t.focus(), Focus::Detail);
    typ(&mut t, "jjj");
    let s = screen(&mut t);
    assert!(s.contains("diff v3 -> LATEST"), "{s}");
    assert!(s.contains("-version 3") && s.contains("+version 4"), "{s}");
    press(&mut t, KeyCode::Esc);
    let s = screen(&mut t);
    assert!(s.contains("v3: provider-001"), "back to the version: {s}");
    // The viewer: `V j y` copies two lines, `i` inert.
    typ(&mut t, "ggVjy");
    assert_eq!(clip.lock().unwrap().lines().count(), 2);
    press(&mut t, KeyCode::Char('i'));
    assert!(screen(&mut t).contains("read-only"));

    // Access: roles with counts; ADMIN's users resolved.
    section(&mut t, Section::Access);
    let s = screen_at(&mut t, 200, 40);
    assert!(
        s.contains("ADMIN    1 user") && s.contains("RELEASE  0 users") && s.contains("BU / acl"),
        "{s}"
    );
    assert!(
        s.contains("a000001  Given1 Family1  dept-1  given1.family@example.com"),
        "{s}"
    );

    // Installs: newest first, by whom; the FAILED one's message first.
    section(&mut t, Section::Installs);
    let s = screen_at(&mut t, 160, 40);
    let failed = line_with(&s, "FAILED ");
    assert!(
        failed.contains("v3")
            && failed.contains("2h ago")
            && failed.contains("by Given1 Family1 (a000001)"),
        "{failed}"
    );
    assert!(
        s.contains("errorMessage  template render failed: res.j2 line 3"),
        "{s}"
    );
    let first = s.find("errorMessage").unwrap();
    assert!(first < s.find("status        FAILED").unwrap());

    // Runtime: LIVE and its install record beneath.
    section(&mut t, Section::Runtime);
    let s = screen_at(&mut t, 160, 60);
    assert!(
        s.contains("LIVE     v2    install inst-001-1  2h ago"),
        "{s}"
    );
    assert!(s.contains("== install inst-001-1 =="), "{s}");

    // People: tags, the user missing from the store, masked records.
    section(&mut t, Section::People);
    let s = screen_at(&mut t, 160, 40);
    assert!(
        line_with(&s, "\u{2502}a000001 ").contains("created installed x2 ADMIN"),
        "{s}"
    );
    assert!(
        line_with(&s, "\u{2502}a000004 ").contains("(not in the user store)"),
        "{s}"
    );
    assert!(s.contains("name        Given1 Family1"), "{s}");
    assert!(s.contains("api key     ******** (hidden)"), "{s}");
    assert!(s.contains("\"jwt_claims\""), "{s}");
    // Down to a000004: "not in the user store" in the detail too.
    press(&mut t, KeyCode::Char(']'));
    typ(&mut t, "jjj");
    let s = screen_at(&mut t, 160, 40);
    assert!(
        s.contains("user a000004") && s.contains("not in the user store"),
        "{s}"
    );

    // Cache: the hash's fields; README rendered as markdown.
    section(&mut t, Section::Cache);
    press(&mut t, KeyCode::Char(']'));
    press(&mut t, KeyCode::Char('G'));
    let s = screen_at(&mut t, 160, 40);
    assert!(s.contains("cache field README"), "{s}");
    assert!(s.contains("- maps the request"), "{s}");
    assert!(s.contains("============"), "the heading rendered: {s}");
    // metadata pretty-printed.
    typ(&mut t, "gj");
    let s = screen_at(&mut t, 160, 40);
    assert!(s.contains("\"provider_id\": "), "{s}");

    // Health: LATEST newer than LIVE.
    section(&mut t, Section::Health);
    let s = screen_at(&mut t, 160, 40);
    assert!(s.contains("[warn] LATEST v3 is newer than LIVE v2"), "{s}");
    assert!(s.contains("Health   1!"), "{s}");
}

/// Plan test 4: each Health flag on its fixture case.
#[test]
fn each_health_flag_from_the_fixture() {
    use crate::views::adapt::Section;
    let mocks = adapt_mocks(6, 0);
    for (i, want) in [
        (0, vec!["[ok]   LIVE v2 is the latest (v2)"]),
        (1, vec!["[warn] LATEST v3 is newer than LIVE v2"]),
        (
            2,
            vec![
                "[warn] no RBAC record",
                "[warn] the provider is disabled but has a LIVE runtime",
            ],
        ),
        (
            3,
            vec![
                "[warn] LIVE v2 != the cache's metadata.version v1 (stale)",
                "[warn] the RBAC record has no ADMIN user",
                "is IN_PROGRESS, not COMPLETED",
            ],
        ),
        (
            5,
            vec![
                "[warn] no install record for LIVE inst-005-9",
                "[warn] expired for an installer / admin: a000005 (api key)",
            ],
        ),
    ] {
        let (mut t, _) = tab(&mocks, adapt_env("dev"));
        open_provider(&mut t, i);
        section(&mut t, Section::Health);
        let s = screen_at(&mut t, 200, 40);
        for w in want {
            assert!(s.contains(w), "provider {i}: {w}:\n{s}");
        }
    }
}

/// Plan test 5: a failing user store leaves People with the error and
/// every other section intact; the export masks what the screen masks.
#[test]
fn a_failing_user_store_and_the_masked_export() {
    use crate::views::adapt::Section;
    let dir = std::env::temp_dir().join(format!("kludge-cloud-adapt2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mocks = adapt_mocks(6, 0);
    let mut env = adapt_env("dev").env_part().to_vec();
    env.push(("ADAPT_USER_TABLE".into(), "missing-users".into()));
    let (mut t, _) = tab_in(&mocks, CloudEnv::new("dev", env, vec![]), dir.clone());
    open_provider(&mut t, 0);
    let s = screen(&mut t);
    assert!(s.contains("People   4 !"), "{s}");
    assert!(s.contains("Provider 3") && s.contains("Access   3"), "{s}");
    section(&mut t, Section::People);
    let s = screen_at(&mut t, 220, 40);
    assert!(s.contains("(user store failed)"), "{s}");
    assert!(
        s.contains("user store failed") && s.contains("ResourceNotFoundException"),
        "{s}"
    );
    section(&mut t, Section::Installs);
    assert!(screen(&mut t).contains("COMPLETED"));

    // The export, from a store that answers: the users masked.
    let (mut t, _) = tab_in(&mocks, adapt_env("dev"), dir.clone());
    open_provider(&mut t, 0);
    press(&mut t, KeyCode::Char('s'));
    let s = screen(&mut t);
    assert!(
        s.contains("export provider provider-000") && s.contains("provider-000.json"),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let text = std::fs::read_to_string(dir.join("provider-000.json")).unwrap();
    assert!(
        !text.contains("mock-secret-do-not-show"),
        "a secret in the export"
    );
    let jwt = mock::adapt_jwt(1, 0);
    let header = jwt.split('.').next().unwrap();
    assert!(!text.contains(header), "a raw jwt in the export");
    let v: Value = serde_json::from_str(&text).unwrap();
    for k in [
        "provider_id",
        "tables",
        "versions",
        "rbac",
        "runtime",
        "installs",
        "users",
        "cache",
        "health",
    ] {
        assert!(v.get(k).is_some(), "{k} in {text}");
    }
    assert_eq!(v["users"]["a000001"]["apiKey"], crate::adapt::MASKED);
    assert_eq!(
        v["users"]["a000001"]["session"]["jwt_claims"]["name"],
        "Given1 Family1"
    );
    assert_eq!(v["users"]["a000004"]["missing"], "not in the user store");
    assert!(v["cache"]["field_sizes"]["README"].is_number());
    assert_eq!(
        v["tables"]["provider store"],
        adapt_table(Role::Provider).as_str()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 2 in the tab: a table list with two deployments picks the
/// consistent set and the status line names it; a missing suffix is its
/// section's message while the rest load.
#[test]
fn two_deployments_and_a_missing_store() {
    use crate::views::adapt::Section;
    let mut mocks = adapt_mocks(3, 0);
    {
        let ddb = Arc::get_mut(&mut mocks.ddb).unwrap();
        ddb.add_table("beta-adapt-provider-store", 0);
        ddb.add_table("beta-adapt-rbac-store", 0);
    }
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    open_provider(&mut t, 0);
    assert!(
        t.status_text()
            .contains("2 deployments match; using alpha-adapt-*"),
        "{}",
        t.status_text()
    );
    assert!(screen(&mut t).contains("Provider 3"));

    // No user store in the list: People says so, the rest load.
    let mut mocks = adapt_mocks(3, 0);
    Arc::get_mut(&mut mocks.ddb)
        .unwrap()
        .tables
        .remove(&adapt_table(Role::User));
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    open_provider(&mut t, 0);
    section(&mut t, Section::People);
    let s = screen_at(&mut t, 160, 40);
    assert!(s.contains("no table ending -adapt-user-store"), "{s}");
    assert!(s.contains("Provider 3"), "{s}");
}

/// Adapt is left by `Esc` / `[` from the sections (back to Valkey); it
/// has no digit (`4` is the Vault view's, `5` the Lambda view's, `6` is not
/// claimed); the strip
/// shows Adapt only while open; `R` reads again.
#[test]
fn adapt_is_left_by_esc_or_bracket() {
    let mocks = adapt_mocks(3, 0);
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    settle(&mut t);
    assert!(t.claims_digit_key('5') && !t.claims_digit_key('6'));
    let s = screen(&mut t);
    assert!(!s.lines().next().unwrap().contains("Adapt"), "{s}");
    open_provider(&mut t, 0);
    assert!(!t.claims_digit_key('6'));
    assert_eq!(t.focus(), Focus::Left);
    typ(&mut t, "/peo\n");
    press(&mut t, KeyCode::Esc);
    assert_eq!(
        t.active_view(),
        ViewId::Adapt,
        "Esc cleared the filter first"
    );
    press(&mut t, KeyCode::Esc);
    assert_eq!(t.active_view(), ViewId::Valkey);
    open_provider(&mut t, 0);
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.active_view(), ViewId::Valkey);
    open_provider(&mut t, 0);
    let n = calls(&mocks.kv.calls)
        .iter()
        .filter(|c| c.starts_with("HGETALL"))
        .count();
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    let m = calls(&mocks.kv.calls)
        .iter()
        .filter(|c| c.starts_with("HGETALL"))
        .count();
    assert_eq!(m, n + 1, "R reads the hash again");
    assert_eq!(t.active_view(), ViewId::Adapt);
    switch(&mut t, '2');
    assert_eq!(t.active_view(), ViewId::S3);
}

/// The header's line (the row naming the provider).
fn adapt_header(t: &mut CloudTab) -> String {
    line_with(&screen(t), "Adapt: ").trim_end().to_string()
}

/// K3 (8.14): the header names the Valkey connection the hash came
/// from; an open whose answer lands after another connect is dropped
/// (as the Valkey view's results are) and says so; a picked connection
/// removed elsewhere is named on the status line, with what is used now.
#[test]
fn the_header_names_the_connection_and_a_stale_open_is_dropped() {
    use crate::connections::{ConnAuth, ConnStore, ValkeyConn};
    let mocks = adapt_mocks(6, 0);
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    let kv = Arc::new(crate::mock::MemStore::default());
    let store = ConnStore::new(kv.clone());
    store
        .save(&ValkeyConn::from_url("other", "redis://127.0.0.1:6390", ConnAuth::Manual).unwrap())
        .unwrap();
    t.set_conn_store(ConnStore::new(kv));
    settle(&mut t);
    all_keys(&mut t);

    // Over the profile's own connection.
    open_provider(&mut t, 1);
    let h = adapt_header(&mut t);
    assert!(h.contains("Adapt: provider-001 (dev)"), "{h}");
    assert!(
        h.contains("Adapt: provider-001 (dev)  valkey profile  provider_id"),
        "{h}"
    );

    // Over a stored one.
    press(&mut t, KeyCode::Esc);
    t.connect("other".into());
    settle(&mut t);
    all_keys(&mut t);
    open_provider(&mut t, 0);
    let h = adapt_header(&mut t);
    assert!(h.contains("Adapt: provider-000 (dev)"), "{h}");
    assert!(h.contains("(dev)  valkey other  provider_id"), "{h}");

    // `A` on provider 2, then another connect before the answer is
    // merged (answers merge in `poll` only): dropped, said, nothing left
    // loading, the open provider unchanged.
    press(&mut t, KeyCode::Esc);
    let key = adapt_key(2);
    let row = t.valkey.listed().iter().position(|k| *k == key).unwrap();
    t.valkey.base.focus = Focus::Middle;
    t.valkey.base.mid.home(false);
    t.valkey.base.mid.move_by(row as isize);
    press(&mut t, KeyCode::Char('A'));
    t.connect(crate::connections::PROFILE_CONN.into());
    settle(&mut t);
    assert_eq!(t.active_view(), ViewId::Valkey, "{}", t.status_text());
    assert!(
        t.status_text().contains(STALE_ADAPT_OPEN),
        "{}",
        t.status_text()
    );
    assert_eq!(t.adapt.base.loading, 0);
    assert_eq!(
        t.adapt.open.as_ref().map(|o| o.conn.as_str()),
        Some("other")
    );
    // `A` again reads it over the connection in use now.
    all_keys(&mut t);
    open_provider(&mut t, 2);
    let h = adapt_header(&mut t);
    assert!(
        h.contains("Adapt: provider-002 (dev)  valkey profile  provider_id"),
        "{h}"
    );

    // The picked connection removed elsewhere (another session, the
    // CLI), then the list re-read: said, never a silent swap.
    press(&mut t, KeyCode::Esc);
    t.connect("other".into());
    settle(&mut t);
    assert!(store.remove("other").unwrap());
    t.conns_wanted = true;
    settle(&mut t);
    assert!(
        t.status_text()
            .contains("valkey: connection other is gone (removed elsewhere); using profile now"),
        "{}",
        t.status_text()
    );
    assert!(
        t.status_text().contains("valkey:profile"),
        "{}",
        t.status_text()
    );
}

/// Every Adapt state draws ASCII and no secret (the screen helper
/// asserts both).
#[test]
fn every_adapt_state_is_ascii() {
    use crate::views::adapt::Section;
    let mocks = adapt_mocks(6, 0);
    let (mut t, _) = tab(&mocks, adapt_env("dev"));
    open_provider(&mut t, 3);
    for s in Section::ALL {
        section(&mut t, s);
        screen(&mut t);
        press(&mut t, KeyCode::Char(']'));
        for _ in 0..6 {
            press(&mut t, KeyCode::Char('j'));
            screen_at(&mut t, 200, 50);
        }
    }
    press(&mut t, KeyCode::Char(']'));
    press(&mut t, KeyCode::Char('f'));
    screen(&mut t);
}

fn median(v: &mut [f64]) -> (f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (v[v.len() / 2], v[v.len() - 1])
}

fn drawn(term: &mut Terminal<TestBackend>, t: &mut CloudTab) -> String {
    term.draw(|f| t.render(f, f.area())).unwrap();
    let b = term.backend().buffer().clone();
    let (w, h) = (b.area.width, b.area.height);
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| b[(x, y)].symbol().to_string())
        .collect()
}

/// The plan's numbers: `A` to the Provider section drawn (with mocks: the
/// hash, the table list, the provider store; a 2 MB README in `LATEST`),
/// and the 2 MB README opened in Cache.
#[test]
#[ignore]
fn measure_adapt_view() {
    use crate::views::adapt::Section;
    let mocks = adapt_mocks(6, 2 * 1024 * 1024);
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    let (mut open, mut readme) = (Vec::new(), Vec::new());
    for _ in 0..15 {
        let (mut t, _) = tab(&mocks, adapt_env("dev"));
        settle(&mut t);
        t.valkey.base.focus = Focus::Middle;
        t.valkey.base.mid.home(false);
        t.valkey.base.mid.move_by(1);
        let t0 = Instant::now();
        press(&mut t, KeyCode::Char('A'));
        loop {
            t.poll();
            let ready = t
                .adapt
                .open
                .as_ref()
                .is_some_and(|o| o.versions.ready().is_some());
            if ready {
                break;
            }
            std::thread::yield_now();
        }
        let s = drawn(&mut term, &mut t);
        open.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(s.contains("LATEST"), "{s}");
        settle(&mut t);
        section(&mut t, Section::Cache);
        press(&mut t, KeyCode::Char(']'));
        press(&mut t, KeyCode::Char('G'));
        // The README row: the last field. Time the move onto it + a draw.
        press(&mut t, KeyCode::Char('k'));
        let t0 = Instant::now();
        press(&mut t, KeyCode::Char('j'));
        let s = drawn(&mut term, &mut t);
        readme.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(s.contains("cache field README"), "{s}");
    }
    let (o, om) = median(&mut open);
    let (r, rm) = median(&mut readme);
    eprintln!(
        "ADAPT: A -> Provider section drawn median {o:.2} ms max {om:.2}; \
         2 MB README in Cache opened + drawn median {r:.2} ms max {rm:.2}"
    );
    let _ = now_ms();
}
