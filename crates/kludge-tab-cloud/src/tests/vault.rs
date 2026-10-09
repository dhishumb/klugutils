//! The Vault view against the fake Vault on loopback (plan
//! `cloud-vault-view.md` test 3, the hub half of test 2, the
//! measurement): `a` lists an application, the top level under the
//! divider or the hint, the lazy tree, a secret masked, `v` / `V` and
//! the un-reveal on leaving, version stepping, `m`, the yank of the real
//! value, `Y` refused while masked, no write or export key, ASCII, two
//! tabs over one hub logging in once; and the probe (`#[ignore]`).

use super::*;
use crate::hub::CloudHub;
use crate::mock::{FakeVault, VAULT_SECRET, VaultState, vault_env, vault_fake};

/// A tab on the Vault view over `f`, listed.
fn vault_tab(f: &FakeVault) -> (CloudTab, Arc<Mutex<String>>) {
    let mocks = Mocks::sample();
    let (mut t, clip) = tab(&mocks, vault_env("dev", &f.address));
    switch(&mut t, '4');
    settle(&mut t);
    (t, clip)
}

fn lists(f: &FakeVault) -> Vec<String> {
    f.lines()
        .into_iter()
        .filter(|l| l.contains("?list=true"))
        .collect()
}

fn line_with<'a>(s: &'a str, what: &str) -> &'a str {
    s.lines()
        .find(|l| l.contains(what))
        .unwrap_or_else(|| panic!("{what:?} not on screen:\n{s}"))
}

/// `a ap000001`, then down the tree to `tenant01/userName`, opened.
fn open_user_name(t: &mut CloudTab) {
    press(t, KeyCode::Char('a'));
    typ(t, "ap000001\n");
    settle(t);
    // plat/ -> tenant01/ -> db, userName.
    press(t, KeyCode::Enter);
    settle(t);
    typ(t, "j");
    press(t, KeyCode::Enter);
    settle(t);
    typ(t, "jj");
    press(t, KeyCode::Enter);
    settle(t);
    assert_eq!(t.focus(), Focus::Detail, "{}", t.status_text());
}

/// `a` lists an application (kept for the session), the permitted top
/// level shows under the divider, the tree is lazy - one LIST per opened
/// folder -, `h` collapses, `/` finds loaded nodes; the login and the
/// first LIST are the only two requests on entry.
#[test]
fn a_lists_an_application_and_the_tree_is_lazy() {
    let f = vault_fake(VaultState::sample());
    let (mut t, _) = vault_tab(&f);
    assert_eq!(t.active_view(), ViewId::Vault);
    // Entry: the login, then LIST the top level - two requests.
    assert_eq!(
        f.lines(),
        vec!["POST /v1/auth/aws/login", "GET /v1/kv2/metadata/?list=true"]
    );
    let s = screen(&mut t);
    let strip = s.lines().next().unwrap();
    assert!(
        strip.contains(" 4 Vault ") && !strip.contains("Adapt"),
        "{strip}"
    );
    assert!(
        s.contains(&format!(
            "Vault: {}  role 111111111111_reader  lease 59m",
            f.address
        )),
        "{s}"
    );
    assert!(s.contains("--- all ---"), "{s}");
    assert!(line_with(&s, "--- all ---").contains("--- all ---"));
    assert!(
        s.contains("  ap000001/") && s.contains("  ap000002/"),
        "{s}"
    );

    press(&mut t, KeyCode::Char('a'));
    assert!(t.captures_input(), "the prompt types");
    let s = screen(&mut t);
    assert!(s.contains("Enter lists it  Esc cancel"), "{s}");
    typ(&mut t, "ap000001\n");
    settle(&mut t);
    assert_eq!(t.vault.apps(), ["ap000001"]);
    assert_eq!(t.vault.root(), Some("ap000001/"));
    assert_eq!(t.focus(), Focus::Middle);
    let s = screen(&mut t);
    assert!(s.contains("* ap000001"), "the open one is marked: {s}");
    assert!(s.contains("+ plat/"), "{s}");
    assert_eq!(lists(&f).len(), 2, "{:?}", f.lines());
    // Expand plat/ (one LIST), then tenant01/ (one more).
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("- plat/") && s.contains("  + tenant01/"), "{s}");
    assert!(s.contains("  + tenant02/"), "{s}");
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("  - tenant01/") && s.contains("      userName"),
        "{s}"
    );
    assert_eq!(
        lists(&f),
        vec![
            "GET /v1/kv2/metadata/?list=true",
            "GET /v1/kv2/metadata/ap000001/?list=true",
            "GET /v1/kv2/metadata/ap000001/plat/?list=true",
            "GET /v1/kv2/metadata/ap000001/plat/tenant01/?list=true",
        ]
    );
    // `h` collapses it; Enter again expands without a LIST (loaded).
    press(&mut t, KeyCode::Char('h'));
    let s = screen(&mut t);
    assert!(
        s.contains("  + tenant01/") && !s.contains("userName"),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(lists(&f).len(), 4);
    // `/` finds a loaded node under a collapsed folder.
    press(&mut t, KeyCode::Char('h'));
    typ(&mut t, "/usern");
    let s = screen(&mut t);
    assert!(s.contains("userName"), "{s}");
    press(&mut t, KeyCode::Esc);
    // `y` on a node copies its path, never a value.
    // A second application, typed; the first stays in the list.
    press(&mut t, KeyCode::Char('a'));
    typ(&mut t, "ap000002\n");
    settle(&mut t);
    assert_eq!(t.vault.apps(), ["ap000001", "ap000002"]);
    let s = screen(&mut t);
    assert!(s.contains("  ap000001") && s.contains("* ap000002"), "{s}");
    // `d` on a typed one forgets it.
    press(&mut t, KeyCode::Char('h'));
    assert_eq!(t.focus(), Focus::Left);
    press(&mut t, KeyCode::Char('g'));
    press(&mut t, KeyCode::Char('d'));
    assert_eq!(t.vault.apps(), ["ap000002"]);
    assert!(t.status_text().contains("forgot ap000001"));
    // Exactly one login for everything.
    assert_eq!(f.logins(), 1);
}

/// A policy that may not list the top level: the hint, and typing an ap
/// number still lists the application.
#[test]
fn a_forbidden_top_level_shows_the_hint() {
    let mut st = VaultState::sample();
    st.top_forbidden = true;
    let f = vault_fake(st);
    let (mut t, _) = vault_tab(&f);
    let s = screen(&mut t);
    assert!(
        s.contains("(top-level list not permitted;") && s.contains(" type an ap number)"),
        "{s}"
    );
    assert!(!s.contains("ap000001/"), "{s}");
    assert!(
        t.status_text().find("| ").is_none(),
        "no error: {}",
        t.status_text()
    );
    press(&mut t, KeyCode::Char('a'));
    typ(&mut t, "ap000001\n");
    settle(&mut t);
    assert!(screen(&mut t).contains("+ plat/"));
}

/// The secret is masked; `v` reveals exactly its row, `V` every row; a
/// yank copies the real value of a revealed row (and says so) and is
/// refused on a masked one; `Y` is refused while anything is masked;
/// leaving the detail masks it again.
#[test]
fn a_secret_is_masked_until_revealed_and_again_when_left() {
    let f = vault_fake(VaultState::sample());
    let (mut t, clip) = vault_tab(&f);
    open_user_name(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("(masked) ap000001/plat/te..."),
        "the state first: {s}"
    );
    let wide = screen_at(&mut t, 200, 40);
    assert!(
        wide.contains("(masked) ap000001/plat/tenant01/userName  L3/5"),
        "{wide}"
    );
    assert!(
        s.contains("version 3 of 3  created 2026-01-03 10:00:00"),
        "{s}"
    );
    assert!(
        line_with(&s, "password ").contains("password | ********"),
        "{s}"
    );
    assert!(
        line_with(&s, "port ").contains("port     | ********"),
        "{s}"
    );
    assert!(!s.contains(VAULT_SECRET) && !s.contains("svc-user"), "{s}");
    // A masked yank: refused, nothing copied.
    typ(&mut t, "yy");
    assert!(
        t.status_text().contains("`password` is masked"),
        "{}",
        t.status_text()
    );
    assert_eq!(*clip.lock().unwrap(), "");
    // `Y`: refused.
    press(&mut t, KeyCode::Char('Y'));
    assert!(
        t.status_text().contains("Y: values are masked"),
        "{}",
        t.status_text()
    );
    assert_eq!(*clip.lock().unwrap(), "");
    // `v`: the row under the cursor only.
    press(&mut t, KeyCode::Char('v'));
    let s = screen(&mut t);
    let rows: Vec<&str> = s.lines().filter(|l| l.contains(VAULT_SECRET)).collect();
    assert_eq!(rows.len(), 1, "{s}");
    assert!(rows[0].contains("password | "), "{s}");
    assert!(
        line_with(&s, "userName |").contains("userName | ********"),
        "{s}"
    );
    assert!(s.contains("(1 of 3 revealed) ap0"), "{s}");
    typ(&mut t, "yy");
    assert_eq!(*clip.lock().unwrap(), VAULT_SECRET);
    assert!(
        t.status_text()
            .contains("copied the real value of `password` (24 bytes)"),
        "{}",
        t.status_text()
    );
    // The next row is still masked: its yank is refused.
    clip.lock().unwrap().clear();
    typ(&mut t, "jyy");
    assert_eq!(*clip.lock().unwrap(), "");
    // `V`: all; `Y` copies every key with its real value.
    press(&mut t, KeyCode::Char('V'));
    let s = screen(&mut t);
    assert!(s.contains("svc-user") && s.contains("5432") && s.contains(VAULT_SECRET));
    assert!(s.contains("(revealed) ap000001/"), "{s}");
    press(&mut t, KeyCode::Char('Y'));
    let all: Value = serde_json::from_str(&clip.lock().unwrap()).unwrap();
    assert_eq!(all["password"], VAULT_SECRET);
    assert_eq!(all["userName"], "svc-user");
    // Leave the detail (h at column 0): masked again.
    press(&mut t, KeyCode::Char('h'));
    assert_eq!(t.focus(), Focus::Middle);
    let s = screen(&mut t);
    assert!(!s.contains(VAULT_SECRET) && !s.contains("svc-user"), "{s}");
    // Back into it: still masked; `V` then another view: masked too.
    press(&mut t, KeyCode::Char(']'));
    assert!(!screen(&mut t).contains(VAULT_SECRET));
    press(&mut t, KeyCode::Char('V'));
    assert!(screen(&mut t).contains(VAULT_SECRET));
    press(&mut t, KeyCode::Esc);
    switch(&mut t, '1');
    switch(&mut t, '4');
    assert!(!screen(&mut t).contains(VAULT_SECRET));
    // Nothing from Vault in the chat context.
    let ctx = t.chat_context().unwrap().summary;
    assert!(
        !ctx.contains(VAULT_SECRET) && ctx.contains("userName"),
        "{ctx}"
    );
}

/// `[` / `]` step versions (a deleted one says so), `m` shows the
/// metadata JSON and back; each version is one GET of its own.
#[test]
fn versions_step_and_m_shows_the_metadata() {
    let f = vault_fake(VaultState::sample());
    let (mut t, _) = vault_tab(&f);
    open_user_name(&mut t);
    press(&mut t, KeyCode::Char('['));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("version 2 of 3"), "{s}");
    assert!(s.contains("version 2 is deleted (2026-01-03"), "{s}");
    press(&mut t, KeyCode::Char('['));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("version 1 of 3") && s.contains("userName | ********"),
        "{s}"
    );
    assert!(!s.contains("svc-old"), "masked: {s}");
    press(&mut t, KeyCode::Char('['));
    assert!(t.status_text().contains("version 1 is the oldest"));
    press(&mut t, KeyCode::Char(']'));
    settle(&mut t);
    press(&mut t, KeyCode::Char(']'));
    settle(&mut t);
    assert!(screen(&mut t).contains("version 3 of 3"));
    press(&mut t, KeyCode::Char(']'));
    assert!(t.status_text().contains("version 3 is the newest"));
    let gets: Vec<String> = f
        .lines()
        .into_iter()
        .filter(|l| l.starts_with("GET /v1/kv2/data/"))
        .collect();
    assert_eq!(
        gets,
        vec![
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName?version=2",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName?version=1",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName?version=2",
            "GET /v1/kv2/data/ap000001/plat/tenant01/userName?version=3",
        ]
    );
    // A reveal does not survive a version step.
    press(&mut t, KeyCode::Char('V'));
    assert!(screen(&mut t).contains(VAULT_SECRET));
    press(&mut t, KeyCode::Char('['));
    settle(&mut t);
    press(&mut t, KeyCode::Char(']'));
    settle(&mut t);
    assert!(!screen(&mut t).contains(VAULT_SECRET));
    // `m`: the metadata (no values), and back to the masked table.
    press(&mut t, KeyCode::Char('m'));
    let s = screen(&mut t);
    assert!(
        s.contains("metadata ap000001/") && s.contains("\"current_version\": 3"),
        "{s}"
    );
    assert!(s.contains("\"owner\": \"team-a\""), "{s}");
    assert!(!s.contains(VAULT_SECRET));
    press(&mut t, KeyCode::Char('m'));
    assert!(screen(&mut t).contains("password | ********"));
}

/// No write or export anywhere: `s`, `D`, `P` only say so, no form or
/// confirm opens, and Vault saw reads only.
#[test]
fn no_write_or_export_key_exists() {
    let f = vault_fake(VaultState::sample());
    let (mut t, _) = vault_tab(&f);
    open_user_name(&mut t);
    for focus in [Focus::Detail, Focus::Middle, Focus::Left] {
        t.vault.base.focus = focus;
        for k in ['s', 'D', 'P'] {
            press(&mut t, KeyCode::Char(k));
            assert!(!t.captures_input(), "{k} opened something in {focus:?}");
            assert!(
                t.status_text().contains("read-only"),
                "{k}: {}",
                t.status_text()
            );
        }
    }
    t.set_allow_writes(true);
    t.vault.base.focus = Focus::Middle;
    for k in ['D', 'P'] {
        press(&mut t, KeyCode::Char(k));
        assert!(!t.captures_input());
    }
    for l in f.lines() {
        assert!(
            l.starts_with("GET ") || l == "POST /v1/auth/aws/login",
            "a request other than a read: {l}"
        );
    }
}

/// Every Vault state draws ASCII only, and no value while masked.
#[test]
fn every_vault_state_is_ascii() {
    // Not configured: the one key, named.
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    switch(&mut t, '4');
    let s = screen(&mut t);
    assert!(
        s.contains("Vault: not configured") && s.contains("VAULT_ADDRESS"),
        "{s}"
    );
    let f = vault_fake(VaultState::sample());
    let (mut t, _) = vault_tab(&f);
    let _ = screen_at(&mut t, 80, 24);
    open_user_name(&mut t);
    for (w, h) in [(120, 30), (80, 24), (200, 50)] {
        let s = screen_at(&mut t, w, h);
        assert!(!s.contains(VAULT_SECRET), "{s}");
    }
    press(&mut t, KeyCode::Char('f'));
    assert!(!screen(&mut t).contains(VAULT_SECRET));
    press(&mut t, KeyCode::Char('f'));
    // A login failure is said once, value-free.
    let mut st = VaultState::sample();
    st.role = "someone-else".into();
    let f2 = vault_fake(st);
    let (mut t2, _) = vault_tab(&f2);
    let s = screen(&mut t2);
    assert!(s.contains("(the login failed: R retries)"), "{s}");
    let status = t2.status_text();
    assert!(
        status.contains("vault login 400 (auth/aws, role 111111111111_reader): entry for role 111111111111_reader not found"),
        "{status}"
    );
    assert!(!status.contains("hvs.") && !status.contains("mock-secret"));
    // R: a fresh login (it fails again: one more login).
    let n = f2.logins();
    press(&mut t2, KeyCode::Char('R'));
    settle(&mut t2);
    assert_eq!(f2.logins(), n + 1);
}

/// Plan test 2's hub half: two sessions over one hub log in once, and
/// keep their own applications and secrets.
#[test]
fn two_tabs_over_one_hub_log_in_once() {
    let f = vault_fake(VaultState::sample());
    let mocks = Mocks::sample();
    let hub = CloudHub::with_parts(Arc::new(CredCache::new()), mocks.backends());
    let session = |env: CloudEnv| {
        let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
        let mut t = CloudTab::over_hub(
            rt(),
            &ctx,
            &hub,
            Box::new(MemClip(Arc::new(Mutex::new(String::new())))),
        );
        t.install_for_tests(hub.backends(), env);
        t
    };
    let env = vault_env("dev", &f.address);
    let mut a = session(env.clone());
    let mut b = session(env);
    switch(&mut a, '4');
    switch(&mut b, '4');
    a.poll();
    b.poll();
    settle(&mut a);
    settle(&mut b);
    open_user_name(&mut a);
    press(&mut b, KeyCode::Char('a'));
    typ(&mut b, "ap000002\n");
    settle(&mut b);
    assert_eq!(f.logins(), 1, "{:?}", f.lines());
    assert_eq!(hub.vault().logins(), 1);
    assert_eq!(a.vault.apps(), ["ap000001"]);
    assert_eq!(b.vault.apps(), ["ap000002"]);
    assert!(b.vault.secret().is_none());
    press(&mut a, KeyCode::Char('V'));
    assert!(screen(&mut a).contains(VAULT_SECRET));
    assert!(!screen(&mut b).contains(VAULT_SECRET));
}

/// A 500-folder application: one LIST per opened folder, the frame
/// stays windowed.
#[test]
fn a_wide_application_lists_one_folder_per_open() {
    let f = vault_fake(VaultState::wide(500, 2));
    let (mut t, _) = vault_tab(&f);
    press(&mut t, KeyCode::Char('a'));
    typ(&mut t, "ap000009\n");
    settle(&mut t);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(t.vault.nodes().len(), 501);
    for _ in 0..3 {
        typ(&mut t, "j\n");
        settle(&mut t);
        typ(&mut t, "jj");
    }
    // Entry (top) + ap000009/ + plat/ + three folders.
    assert_eq!(lists(&f).len(), 6, "{:?}", lists(&f));
    let _ = screen(&mut t);
    let (built, rows) = t.list_rows();
    assert!(built <= 30 && rows == 501 + 6, "{built} of {rows}");
}

/// Probe: frames over a 500-folder tree with three folders open
/// (release: `cargo test --release -p kludge-tab-cloud measure_vault_tree
/// -- --ignored --nocapture`).
#[test]
#[ignore]
fn measure_vault_tree() {
    let f = vault_fake(VaultState::wide(500, 2));
    let (mut t, _) = vault_tab(&f);
    let t0 = Instant::now();
    press(&mut t, KeyCode::Char('a'));
    typ(&mut t, "ap000009\n");
    settle(&mut t);
    eprintln!("entry + LIST ap000009/: {:?} after the login", t0.elapsed());
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    for _ in 0..3 {
        typ(&mut t, "j\n");
        settle(&mut t);
        typ(&mut t, "jj");
    }
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut times = Vec::new();
    for i in 0..200 {
        if i % 2 == 0 {
            press(&mut t, KeyCode::Char('j'));
        }
        let s = Instant::now();
        term.draw(|fr| t.render(fr, fr.area())).unwrap();
        times.push(s.elapsed());
    }
    times.sort();
    eprintln!(
        "vault tree frame (501 + 6 rows, 3 open): median {:?}, p95 {:?}, max {:?}; LISTs {}",
        times[times.len() / 2],
        times[times.len() * 95 / 100],
        times[times.len() - 1],
        lists(&f).len()
    );
}
