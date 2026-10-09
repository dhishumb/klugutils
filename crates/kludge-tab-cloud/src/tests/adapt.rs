//! The Adapt view over the Adapt mocks: `A` from Valkey (its only way
//! in; `Esc` / `[` back),
//! the list's lazy columns, `/`, sections, the version diff, an install's
//! error, a failing store, the export, the viewer vocabulary, "not
//! configured" (plan tests 3 and 4), and the probes (`#[ignore]`).

use super::*;
use crate::mock::{self, adapt_env, adapt_mocks};

fn adapt_tab(mocks: &Mocks, env: CloudEnv) -> (CloudTab, Arc<Mutex<String>>) {
    tab(mocks, env)
}

/// `A` on the first Valkey key (`live:orphan-provider`), `[` back to the
/// provider list, the list in, a frame drawn (so the visible rows are
/// known) and their lazy columns in.
fn open_adapt(t: &mut CloudTab) -> String {
    settle(t);
    press(t, KeyCode::Char('A'));
    assert_eq!(t.active_view(), ViewId::Adapt, "{}", t.status_text());
    settle(t);
    press(t, KeyCode::Char('['));
    assert_eq!(t.focus(), Focus::Left);
    settle(t);
    screen(t);
    settle(t);
    screen(t)
}

fn row_of<'a>(s: &'a str, name: &str) -> &'a str {
    s.lines()
        .find(|l| l.contains(&format!("{name} ")))
        .unwrap_or_else(|| panic!("{name} not on screen:\n{s}"))
}

/// Plan test 3 (list half): Adapt lists every `$LATEST` record joined with
/// the live keys; runtime / last install / cache fill in per visible row;
/// the one-sided rows are flagged; `/` filters by change group; `s`
/// sorts.
#[test]
fn adapt_lists_the_providers_with_their_columns() {
    let mocks = adapt_mocks(5, 0);
    let (mut t, _) = adapt_tab(&mocks, adapt_env("dev"));
    let s = open_adapt(&mut t);
    assert_eq!(t.active_view(), ViewId::Adapt);
    // The strip: Adapt (no digit) only while it is open.
    let strip = s.lines().next().unwrap();
    assert!(
        strip.contains(" 1 Valkey ") && strip.contains(" 3 DynamoDB ") && strip.contains(" Adapt "),
        "{strip}"
    );
    assert!(!strip.contains("4 Adapt"), "{strip}");
    assert!(s.contains("providers 6 (1 valkey only)  sort name"), "{s}");
    assert!(
        s.contains("name ") && s.contains("last install") && s.contains("cache"),
        "{s}"
    );
    let r0 = row_of(&s, "provider-000");
    assert!(
        r0.contains("v2") && r0.contains("cg-0") && r0.contains("active"),
        "{r0}"
    );
    assert!(
        r0.contains("LIVE v2") && r0.contains("COMPLETED 2h") && r0.contains(" ok"),
        "{r0}"
    );
    let r1 = row_of(&s, "provider-001");
    assert!(
        r1.contains("v3") && r1.contains("LIVE v2") && r1.contains("FAILED 2h"),
        "{r1}"
    );
    let r2 = row_of(&s, "provider-002");
    assert!(r2.contains("disabled") && r2.contains("missing"), "{r2}");
    let r3 = row_of(&s, "provider-003");
    assert!(r3.contains("stale"), "{r3}");
    let orphan = row_of(&s, "orphan-provider");
    assert!(orphan.contains("no row"), "{orphan}");
    // Never a scan; the registry read once (one query per segment).
    let ddb = calls(&mocks.ddb.calls);
    assert!(ddb.iter().all(|c| c.starts_with("Query ")), "{ddb:?}");
    let reg = ddb
        .iter()
        .filter(|c| c.starts_with("Query provider-runtime"))
        .count();
    assert_eq!(reg, 2, "{ddb:?}");
    // The newest install per visible row: Limit 1 on the install index.
    let installs: Vec<Value> = mocks
        .ddb
        .bodies()
        .into_iter()
        .filter(|b| b["TableName"] == mock::ADAPT_INSTALLS)
        .collect();
    assert_eq!(installs.len(), 5, "one per provider on screen");
    assert!(
        installs
            .iter()
            .all(|b| b["Limit"] == 1 && b["IndexName"] == "provider-id-index")
    );
    assert!(calls(&mocks.kv.calls).iter().any(|c| c == "SCAN 0 live:*"));
    assert!(
        calls(&mocks.kv.calls)
            .iter()
            .any(|c| c.starts_with("HGET live:provider-000 metadata"))
    );

    // `/` by change group (cg-1: provider-001 only).
    typ(&mut t, "/cg-1\n");
    let s = screen(&mut t);
    assert!(
        s.contains("provider-001") && !s.contains("provider-000"),
        "{s}"
    );
    press(&mut t, KeyCode::Esc);
    // `s` sorts: updated (provider-000 updated last: first).
    press(&mut t, KeyCode::Char('s'));
    let s = screen(&mut t);
    assert!(s.contains("sort updated"), "{s}");
    assert!(
        s.find("provider-000").unwrap() < s.find("provider-004").unwrap(),
        "{s}"
    );
    assert!(t.status_text().contains("sorted by updated"));
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Char('s'));
    assert!(screen(&mut t).contains("sort name"));
}

/// Plan test 3 (sections): `Enter` opens a provider on Overview at once,
/// the other sections arrive; `j` / `k` walk them; `Enter` on a version
/// diffs its mappings against `$LATEST`; `Enter` on a FAILED install
/// shows the message; Esc back; the viewer vocabulary (`V j y`, `i`
/// inert); `s` exports the combined JSON.
#[test]
fn sections_versions_installs_and_the_export() {
    let dir = std::env::temp_dir().join(format!("kludge-cloud-adapt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mocks = adapt_mocks(5, 0);
    let (mut t, clip) = tab_in(&mocks, adapt_env("dev"), dir.clone());
    open_adapt(&mut t);
    // orphan-provider, provider-000, provider-001: open 001 (`g`: the
    // cursor follows its provider as the stores land).
    typ(&mut t, "gjj\n");
    assert_eq!(t.focus(), Focus::Middle);
    // Overview straight from the list's record, before any store answers.
    let s = screen(&mut t);
    assert!(s.contains("Overview: provider-001"), "{s}");
    assert!(
        s.contains("change group cg-1") && s.contains("$LATEST: the editable"),
        "{s}"
    );
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("Access 2") && s.contains("Versions 3") && s.contains("Installs 2"),
        "{s}"
    );
    assert!(
        s.contains("Runtime v2") && s.contains("Cache ok") && s.contains("Mappings 6"),
        "{s}"
    );
    assert!(s.contains("Health 1!"), "one warning: {s}");
    // Access.
    press(&mut t, KeyCode::Char('j'));
    let s = screen(&mut t);
    assert!(
        s.contains("ADMIN") && s.contains("users   user-a") && s.contains("grp-admins"),
        "{s}"
    );
    // Versions: Enter on the newest numbered one (v3) diffs it against
    // $LATEST (whose mappings say version 4).
    press(&mut t, KeyCode::Char('j'));
    let s = screen(&mut t);
    assert!(
        s.contains("3 numbered version(s)") && s.contains("v3 "),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    assert_eq!(t.focus(), Focus::Detail);
    typ(&mut t, "jjj\n");
    let s = screen(&mut t);
    assert!(s.contains("diff v3 -> $LATEST"), "{s}");
    assert!(s.contains("--- v3") && s.contains("+++ $LATEST"), "{s}");
    assert!(s.contains("-version 3") && s.contains("+version 4"), "{s}");
    // Esc: back to the section, still in the detail.
    press(&mut t, KeyCode::Esc);
    let s = screen(&mut t);
    assert!(
        s.contains("numbered version(s)") && t.focus() == Focus::Detail,
        "{s}"
    );
    // The viewer vocabulary over the section: `V j y` copies two lines,
    // `i` changes nothing.
    typ(&mut t, "ggVjy");
    let copied = clip.lock().unwrap().clone();
    assert_eq!(copied.lines().count(), 2, "{copied:?}");
    assert!(copied.starts_with("$LATEST"), "{copied:?}");
    press(&mut t, KeyCode::Char('i'));
    assert!(screen(&mut t).contains("read-only"));
    // Installs: the newest FAILED one, Enter -> its errorMessage.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('j'));
    let s = screen(&mut t);
    assert!(
        s.contains("FAILED") && s.contains("! template render failed"),
        "{s}"
    );
    press(&mut t, KeyCode::Char(']'));
    typ(&mut t, "gg");
    typ(&mut t, "jj\n");
    let s = screen(&mut t);
    assert!(
        s.contains("errorMessage  template render failed: res.j2 line 3"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('h'));
    // Health: the warning in words.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "jjjj");
    let s = screen(&mut t);
    assert!(
        s.contains("[warn] LATEST v3 is newer than LIVE v2")
            && s.contains("[ok]   LIVE v2 = the last COMPLETED install"),
        "{s}"
    );
    // Artifact.
    press(&mut t, KeyCode::Char('j'));
    let (id, _) = mock::adapt_provider(1);
    assert!(screen(&mut t).contains(&format!("LIVE      {id}/2.zip")));

    // `s`: the combined provider JSON.
    press(&mut t, KeyCode::Char('s'));
    let s = screen(&mut t);
    assert!(
        s.contains("export provider provider-001") && s.contains("provider-001.json"),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let text = std::fs::read_to_string(dir.join("provider-001.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    for k in [
        "provider", "rbac", "versions", "installs", "runtime", "cache", "health",
    ] {
        assert!(v.get(k).is_some(), "{k} in {text}");
    }
    assert_eq!(v["provider"]["id"], id);
    assert_eq!(v["versions"].as_array().unwrap().len(), 4, "$LATEST + 3");
    assert!(v["cache"]["field_sizes"]["readme"].is_number());
    assert!(v["cache"].get("readme").is_none(), "sizes, not values");
    assert_eq!(v["health"][0]["level"], "warn");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 3: `A` on a Valkey key under the prefix opens Adapt on
/// that provider; on any other key, on the provider list. DynamoDB items
/// have no `A` (Adapt opens from Valkey only).
#[test]
fn a_opens_adapt_from_valkey_only() {
    let mocks = adapt_mocks(5, 0);
    let (mut t, _) = adapt_tab(&mocks, adapt_env("dev"));
    settle(&mut t);
    // Valkey keys: live:orphan-provider, live:provider-000, ...
    typ(&mut t, "jj");
    press(&mut t, KeyCode::Char('A'));
    assert_eq!(t.active_view(), ViewId::Adapt);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("Overview: provider-001"), "{s}");
    assert_eq!(t.focus(), Focus::Middle);
    let sel = t.adapt_view().sel.as_ref().unwrap();
    assert_eq!(sel.cache_key, "live:provider-001");

    // A key outside the prefix: Adapt on the list, and a note says why.
    let (mut t, _) = adapt_tab(&Mocks::sample(), adapt_env("dev"));
    settle(&mut t);
    press(&mut t, KeyCode::Char('A'));
    assert_eq!(t.active_view(), ViewId::Adapt);
    assert_eq!(t.focus(), Focus::Left);
    assert!(t.adapt_view().sel.is_none());
    assert!(
        t.status_text().contains("is not under ADAPT_LIVE_PREFIX"),
        "{}",
        t.status_text()
    );

    // DynamoDB: `A` on a provider-store item does nothing.
    let (mut t, _) = adapt_tab(&mocks, adapt_env("dev"));
    switch(&mut t, '3');
    settle(&mut t);
    assert!(screen(&mut t).contains("providers"));
    // provider-installs, provider-rbac, provider-runtime, providers
    typ(&mut t, "jjj\n");
    settle(&mut t);
    press(&mut t, KeyCode::Char('A'));
    assert_eq!(t.active_view(), ViewId::Dynamo);
}

/// Plan test 3: a store that fails shows its error in its own section
/// (and the list's footer) while the others render.
#[test]
fn a_failing_store_shows_its_error_in_place() {
    // The RBAC table does not exist; Valkey is down.
    let base = adapt_mocks(3, 0);
    let mocks = Mocks {
        kv: base.kv.clone(),
        s3: base.s3.clone(),
        ddb: base.ddb.clone(),
    };
    let mut env = adapt_env("dev").env_part().to_vec();
    env.push(("ADAPT_RBAC_TABLE".into(), "missing-rbac".into()));
    let b = Backends {
        kv: Arc::new(mock::Down::new("valkey: connection refused")),
        ..mocks.backends()
    };
    let mut t = tab_over(b, CloudEnv::new("dev", env, vec![]));
    // Valkey is down (no keys): `A` still opens Adapt, on the list.
    settle(&mut t);
    if t.focus() != Focus::Middle {
        press(&mut t, KeyCode::Char(']'));
    }
    press(&mut t, KeyCode::Char('A'));
    assert_eq!(t.active_view(), ViewId::Adapt, "{}", t.status_text());
    settle(&mut t);
    screen(&mut t);
    settle(&mut t);
    let s = screen(&mut t);
    // The list from the provider store alone; the footer names Valkey.
    assert!(s.contains("providers 3  sort name"), "{s}");
    assert!(s.contains("valkey: valkey: connection refused"), "{s}");
    assert!(row_of(&s, "provider-000").contains(" ! "), "{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("Access !") && s.contains("Cache !") && s.contains("Versions 2"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('j'));
    let s = screen(&mut t);
    assert!(
        s.contains("RBAC store failed:") && s.contains("ResourceNotFoundException"),
        "{s}"
    );
    typ(&mut t, "jjjj");
    let s = screen(&mut t);
    assert!(
        s.contains("valkey failed:") && s.contains("connection refused"),
        "{s}"
    );
    // Health says which store it could not compare.
    typ(&mut t, "jj");
    let s = screen(&mut t);
    assert!(s.contains("[?]") && s.contains("rbac failed"), "{s}");
}

/// Plan test 4: the "not configured" screen names each missing key.
#[test]
fn not_configured_names_each_adapt_key() {
    let mocks = adapt_mocks(1, 0);
    let (mut t, _) = adapt_tab(&mocks, configured_env("dev"));
    settle(&mut t);
    press(&mut t, KeyCode::Char('A'));
    assert_eq!(t.active_view(), ViewId::Adapt);
    settle(&mut t);
    let s = screen_at(&mut t, 140, 40);
    assert!(s.contains("Adapt: not configured"), "{s}");
    for (k, _) in crate::adapt::REQUIRED_KEYS {
        assert!(
            s.contains(&format!("{k} ")) && s.contains("(missing)"),
            "{k}: {s}"
        );
    }
    assert!(
        s.contains("ADAPT_VALKEY") && s.contains("ADAPT_EXTRA_TABLES"),
        "{s}"
    );
    assert!(s.contains("e  edit profile `dev`"), "{s}");
    assert!(calls(&mocks.ddb.calls).is_empty(), "nothing ran");
    // `Esc` (nothing to close) goes back to Valkey.
    press(&mut t, KeyCode::Esc);
    assert_eq!(t.active_view(), ViewId::Valkey);
    // One key set: the others still named, that one not.
    let mut env = configured_env("dev").env_part().to_vec();
    env.push(("ADAPT_PROVIDER_TABLE".into(), "providers".into()));
    let (mut t, _) = adapt_tab(&mocks, CloudEnv::new("dev", env, vec![]));
    settle(&mut t);
    press(&mut t, KeyCode::Char('A'));
    settle(&mut t);
    let s = screen_at(&mut t, 140, 40);
    assert!(
        !s.contains("ADAPT_PROVIDER_TABLE") && s.contains("ADAPT_RBAC_TABLE"),
        "{s}"
    );
}

/// Extra tables (`ADAPT_EXTRA_TABLES`) are sections of their own, and
/// `4` is not claimed (Adapt has no digit; it jumps tabs).
#[test]
fn extra_tables_are_sections_and_four_is_not_claimed() {
    let mocks = adapt_mocks(2, 0);
    let mut env = adapt_env("dev").env_part().to_vec();
    // The install store again, by provider id on its index: a stand-in
    // for any further table.
    env.push((
        "ADAPT_EXTRA_TABLES".into(),
        format!(
            "history:{}:provider_id:provider-id-index",
            mock::ADAPT_INSTALLS
        ),
    ));
    let (mut t, _) = adapt_tab(&mocks, CloudEnv::new("dev", env, vec![]));
    assert!(!t.claims_digit_key('4'));
    open_adapt(&mut t);
    assert!(!t.claims_digit_key('4'), "not inside Adapt either");
    typ(&mut t, "gj\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("history 2"), "{s}");
    typ(&mut t, "G");
    let s = screen(&mut t);
    assert!(
        s.contains("history: provider-installs by provider_id on provider-id-index")
            && s.contains("2 row(s)"),
        "{s}"
    );
}

/// Every Adapt state draws ASCII (the screen helper asserts it).
#[test]
fn every_adapt_state_is_ascii() {
    let mocks = adapt_mocks(5, 0);
    let (mut t, _) = adapt_tab(&mocks, adapt_env("dev"));
    open_adapt(&mut t);
    typ(&mut t, "gjj\n");
    settle(&mut t);
    for _ in 0..10 {
        screen(&mut t);
        press(&mut t, KeyCode::Char('j'));
    }
    press(&mut t, KeyCode::Char('f'));
    screen(&mut t);
}

fn median(v: &mut [f64]) -> (f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (v[v.len() / 2], v[v.len() - 1])
}

/// The plan's numbers: the first frame of a 500-provider list, Overview
/// on select, a 2 MB README opened in the viewer.
#[test]
#[ignore]
fn measure_adapt_view() {
    let mocks = adapt_mocks(500, 2 * 1024 * 1024);
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    let (mut list, mut first, mut overview, mut readme) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for _ in 0..15 {
        let (mut t, _) = adapt_tab(&mocks, adapt_env("dev"));
        settle(&mut t);
        // `A` (on live:orphan-provider) to the first frame with every
        // row listed.
        let t0 = Instant::now();
        press(&mut t, KeyCode::Char('A'));
        while t.adapt_view().rows.len() < 501 || t.in_flight() > 0 {
            t.poll();
            std::thread::yield_now();
        }
        press(&mut t, KeyCode::Char('['));
        let t1 = Instant::now();
        term.draw(|f| t.render(f, f.area())).unwrap();
        list.push(t0.elapsed().as_secs_f64() * 1000.0);
        first.push(t1.elapsed().as_secs_f64() * 1000.0);
        settle(&mut t);
        // provider-000 (after orphan-provider): Overview at once.
        typ(&mut t, "gj");
        let t0 = Instant::now();
        press(&mut t, KeyCode::Enter);
        term.draw(|f| t.render(f, f.area())).unwrap();
        overview.push(t0.elapsed().as_secs_f64() * 1000.0);
        let s = term.backend().buffer().clone();
        let all: String = (0..50)
            .flat_map(|y| (0..160).map(move |x| (x, y)))
            .map(|(x, y)| s[(x, y)].symbol().to_string())
            .collect();
        assert!(all.contains("Overview: provider-000"));
        settle(&mut t);
        // Mappings, into the detail, README (the 5th key).
        typ(&mut t, "jjjjjj\n");
        typ(&mut t, "gg");
        typ(&mut t, "jjjjjj");
        let t0 = Instant::now();
        press(&mut t, KeyCode::Enter);
        term.draw(|f| t.render(f, f.area())).unwrap();
        readme.push(t0.elapsed().as_secs_f64() * 1000.0);
        let (built, lines) = t.detail_rows().unwrap();
        assert!(built < 60 && lines > 30_000, "{built} of {lines}");
    }
    let (l, lm) = median(&mut list);
    let (f, fm) = median(&mut first);
    let (o, om) = median(&mut overview);
    let (r, rm) = median(&mut readme);
    eprintln!(
        "ADAPT 500 providers: A -> listed median {l:.2} ms max {lm:.2}; first frame median {f:.2} ms max {fm:.2}; \
         select -> Overview drawn median {o:.2} ms max {om:.2}; 2 MB README opened + drawn median {r:.2} ms max {rm:.2}"
    );
}

/// Adapt is reached through `A` in Valkey only: `4` doesn't open it;
/// `Esc` on the list with nothing to close and `[` from the list go back
/// to the view it was opened from (a filter is cleared first); the strip
/// shows Adapt only while it is open.
#[test]
fn adapt_is_reached_by_a_and_left_by_esc_or_bracket() {
    let mocks = adapt_mocks(5, 0);
    let (mut t, _) = adapt_tab(&mocks, adapt_env("dev"));
    settle(&mut t);
    let s = screen(&mut t);
    let strip = s.lines().next().unwrap();
    assert!(
        strip.contains(" 1 Valkey ") && !strip.contains("Adapt"),
        "{strip}"
    );
    press(&mut t, KeyCode::Char('4'));
    assert_eq!(t.active_view(), ViewId::Valkey, "4 does nothing in the tab");

    // From Valkey: `Esc` on the list goes back there.
    open_adapt(&mut t);
    assert_eq!(t.focus(), Focus::Left);
    typ(&mut t, "/cg-0\n");
    press(&mut t, KeyCode::Esc);
    assert_eq!(
        t.active_view(),
        ViewId::Adapt,
        "Esc cleared the filter first"
    );
    press(&mut t, KeyCode::Esc);
    assert_eq!(t.active_view(), ViewId::Valkey);
    let s = screen(&mut t);
    assert!(!s.lines().next().unwrap().contains("Adapt"), "{s}");

    // `[` from the list goes back too; the digits still switch views
    // from inside Adapt.
    open_adapt(&mut t);
    assert_eq!(t.active_view(), ViewId::Adapt);
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.active_view(), ViewId::Valkey);
    open_adapt(&mut t);
    switch(&mut t, '2');
    assert_eq!(t.active_view(), ViewId::S3);
}
