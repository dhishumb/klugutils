//! Tab-level tests over the mocks (plan tests 5 and 6, the windowing
//! check) and the measurement probes. No network: every backend is a
//! mock, and a mock-free tab never has credentials to call out with.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_tab_api::{SessionCtx, Tab};
use ratatui::{Terminal, backend::TestBackend};

use serde_json::json;

use super::*;
use crate::auth::CredStore;
use crate::mock::{MockKv, MockS3, Mocks, configured_env};

fn rt() -> Handle {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    })
    .handle()
    .clone()
}

fn tab_in(mocks: &Mocks, env: CloudEnv, cwd: std::path::PathBuf) -> (CloudTab, Arc<Mutex<String>>) {
    let clip = Arc::new(Mutex::new(String::new()));
    let ctx = SessionCtx::new(cwd, "sh".into());
    let mut t = CloudTab::with_parts(
        None,
        rt(),
        &ctx,
        mocks.backends(),
        Box::new(MemClip(clip.clone())),
    );
    t.install_for_tests(mocks.backends(), env);
    (t, clip)
}

fn tab(mocks: &Mocks, env: CloudEnv) -> (CloudTab, Arc<Mutex<String>>) {
    tab_in(mocks, env, std::env::temp_dir())
}

/// Poll the way the shell does until nothing is in flight.
fn settle(t: &mut CloudTab) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut quiet = 0;
    while quiet < 2 {
        if t.poll() || t.in_flight() > 0 {
            quiet = 0;
        } else {
            quiet += 1;
        }
        assert!(Instant::now() < deadline, "the tab never settled");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn screen_at(t: &mut CloudTab, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| t.render(f, f.area())).unwrap();
    let buf = term.backend().buffer().clone();
    let text: String = (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
        .collect();
    for c in text.chars() {
        assert!(
            c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c),
            "non-ASCII {c:?} on screen:\n{text}"
        );
    }
    assert!(
        !text.contains("mock-secret-do-not-show"),
        "a secret on screen:\n{text}"
    );
    text
}

fn screen(t: &mut CloudTab) -> String {
    screen_at(t, 120, 30)
}

/// The `n` cells just left of the terminal cursor (the typed text an
/// input ends with), `None` when the draw showed no cursor.
fn before_cursor(t: &mut CloudTab, n: u16) -> Option<String> {
    let mut term = Terminal::new(kludge_tab_api::cursor::CursorProbe::new(120, 30)).unwrap();
    term.draw(|f| t.render(f, f.area())).unwrap();
    let (x, y) = term.backend_mut().cursor()?;
    let buf = term.backend().buffer();
    Some(
        (x.saturating_sub(n)..x)
            .map(|i| buf[(i, y)].symbol())
            .collect(),
    )
}

fn press(t: &mut CloudTab, code: KeyCode) {
    t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// `1`..`3`: a view. The detail takes digits as counts (a vim viewer), so
/// leave it first, as a user does.
fn switch(t: &mut CloudTab, c: char) {
    if t.focus() == Focus::Detail {
        press(t, KeyCode::Char('['));
    }
    press(t, KeyCode::Char(c));
}

fn typ(t: &mut CloudTab, s: &str) {
    for c in s.chars() {
        press(
            t,
            if c == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            },
        );
    }
}

fn calls(m: &Mutex<Vec<String>>) -> Vec<String> {
    m.lock().unwrap().clone()
}

/// Plan test 5: all three views with mocks - lists, detail, navigation,
/// the status row.
#[test]
fn three_views_render_with_mocks() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("keys  match *  6") && s.contains("profile:1") && s.contains("user:2"),
        "{s}"
    );
    // The left pane: the [aws] / [manual] sections, the profile's own
    // (legacy VALKEY_URL) connection under [manual] (`@`: in use), then
    // namespaces from the keys seen; the middle: type + TTL.
    assert!(
        s.contains("connections 1  namespa")
            && s.contains("[aws]  0")
            && s.contains("[manual]  1")
            && s.contains("@ profile  VALKEY_U")
            && s.contains("  user:  2")
            && s.contains("zset leaderboard  ttl 90s"),
        "{s}"
    );
    assert!(
        s.contains("valkey:profile"),
        "the status names the connection: {s}"
    );
    assert!(
        s.contains("profile:dev") && s.contains("region:us-east-1") && s.contains("read-only"),
        "{s}"
    );
    // Valkey via VALKEY_URL needs no credentials: none were fetched.
    assert!(s.contains("creds:static"), "{s}");
    // Sorted: leaderboard first. A zset as a score | member table.
    assert_eq!(t.focus(), Focus::Middle);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("leaderboard  L1/") && s.contains("42    | ada"),
        "{s}"
    );
    assert_eq!(t.focus(), Focus::Detail);
    press(&mut t, KeyCode::Char('h'));
    assert_eq!(t.focus(), Focus::Middle, "h at the left edge goes back");
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("hash  no ttl") && s.contains("role  | admin"),
        "{s}"
    );

    // S3: buckets -> logs -> 2024/ -> back up -> an object.
    switch(&mut t, '2');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("buckets  2") && s.contains("assets") && s.contains("logs"),
        "{s}"
    );
    assert_eq!(t.focus(), Focus::Left);
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("s3://logs/  3") && s.contains("2024/") && s.contains("config.json"),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("s3://logs/2024/  2") && s.contains("01/") && s.contains("02/"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('h'));
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("s3://logs/config.json") && s.contains("\"level\": \"info\""),
        "{s}"
    );
    assert!(s.contains("application/json"), "{s}");
    assert!(
        t.status_text().contains("creds:static"),
        "{}",
        t.status_text()
    );

    // DynamoDB: tables -> users -> an item.
    switch(&mut t, '3');
    assert_eq!(t.active_view(), ViewId::Dynamo);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("tables  2") && s.contains("orders") && s.contains("users"),
        "{s}"
    );
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("users  3") && s.contains("pk=user#1  sk=profile"),
        "{s}"
    );
    assert!(s.contains("table users (ACTIVE, 3 items)"), "{s}");
    press(&mut t, KeyCode::Enter);
    let s = screen(&mut t);
    assert!(
        s.contains("\"name\": \"Ada\"") && s.contains("item {\"pk\":\"user#1\""),
        "{s}"
    );
    // Back twice: the detail, then the left pane; the lists stay.
    press(&mut t, KeyCode::Char('h'));
    press(&mut t, KeyCode::Char('h'));
    assert_eq!(t.focus(), Focus::Left);
    let s = screen(&mut t);
    assert!(s.contains("tables  2") && s.contains("users  3"), "{s}");
    // `[` / `]` move between panes, never views.
    press(&mut t, KeyCode::Char('['));
    assert_eq!((t.active_view(), t.focus()), (ViewId::Dynamo, Focus::Left));
    press(&mut t, KeyCode::Char(']'));
    press(&mut t, KeyCode::Char(']'));
    assert_eq!(
        (t.active_view(), t.focus()),
        (ViewId::Dynamo, Focus::Detail)
    );
    let ctx = t.chat_context().unwrap();
    assert!(
        ctx.summary.contains("DynamoDB: users, 3 items loaded"),
        "{}",
        ctx.summary
    );
}

/// Plan test 5: without credentials every view says what to set, and no
/// backend is called.
/// The user's case: account fields filled, no `CLOUD_LOGIN_CMD`. The S3
/// screen says exactly that (and where the keys go), never a value; a
/// key id without its secret says so too.
#[test]
fn not_configured_says_which_case() {
    let mocks = Mocks::sample();
    let kv = |p: &[(&str, &str)]| {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>()
    };
    let env = CloudEnv::new(
        "work",
        kv(&[
            ("CLOUD_USER", "me"),
            ("CLOUD_PASSWORD", "hunter2"),
            ("CLOUD_ROLE", "dev"),
            ("CLOUD_ACCOUNT", "123"),
            ("AWS_REGION", "us-east-1"),
        ]),
        vec![],
    );
    let (mut t, _) = tab(&mocks, env);
    settle(&mut t);
    switch(&mut t, '2');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("CLOUD_USER/CLOUD_PASSWORD/CLOUD_ROLE/CLOUD_ACCOUNT are set but")
            && s.contains("set CLOUD_LOGIN_URL (your Ping SSO URL) or CLOUD_LOGIN_CMD")
            && s.contains("[env] part of the active app profile"),
        "{s}"
    );
    assert!(!s.contains("hunter2"), "{s}");

    let env = CloudEnv::new(
        "home",
        kv(&[("AWS_ACCESS_KEY_ID", "AKIA9"), ("AWS_REGION", "us-east-1")]),
        vec![],
    );
    let (mut t, _) = tab(&mocks, env);
    settle(&mut t);
    switch(&mut t, '2');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("AWS_ACCESS_KEY_ID is set but AWS_SECRET_ACCESS_KEY is empty"),
        "{s}"
    );
    assert!(!s.contains("AKIA9"), "{s}");
    assert!(calls(&mocks.s3.calls).is_empty(), "nothing was called");
}

#[test]
fn not_configured_names_the_keys() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, CloudEnv::new("bare", vec![], vec![]));
    settle(&mut t);
    let s = screen(&mut t);
    // Valkey points at `n` and its two sections, not at profile keys.
    assert!(
        s.contains("Valkey: not configured")
            && s.contains("n  add a connection")
            && s.contains("[aws]")
            && s.contains("[manual]  user and password typed")
            && s.contains("alias, host, port, user, password")
            && !s.contains("redis://")
            && !s.contains("VALKEY_URL="),
        "{s}"
    );
    assert!(s.contains("creds:not configured"), "{s}");
    switch(&mut t, '2');
    settle(&mut t);
    let s = screen(&mut t);
    for k in [
        "S3: not configured",
        "AWS_REGION",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "CLOUD_LOGIN_CMD",
        "CLOUD_LOGIN_URL",
        "CLOUD_USER",
        "CLOUD_PASSWORD",
        "CLOUD_ROLE",
        "CLOUD_ACCOUNT",
        "S3_ENDPOINT",
    ] {
        assert!(s.contains(k), "{k}:\n{s}");
    }
    assert!(
        s.contains("not configured: set CLOUD_LOGIN_URL (your Ping SSO URL)"),
        "{s}"
    );
    switch(&mut t, '3');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("DynamoDB: not configured") && s.contains("DYNAMODB_ENDPOINT"),
        "{s}"
    );
    // `R` asks anyway and is refused without calling anything.
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert!(calls(&mocks.s3.calls).is_empty() && calls(&mocks.ddb.calls).is_empty());
    assert!(calls(&mocks.kv.calls).is_empty());
    // Valkey host mode without AWS credentials: named too.
    let host = CloudEnv::new(
        "h",
        vec![
            ("VALKEY_HOST".into(), "c.example".into()),
            ("VALKEY_USER".into(), "u".into()),
        ],
        vec![],
    );
    let (mut t, _) = tab(&mocks, host);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("Valkey IAM auth needs AWS credentials"), "{s}");
}

/// The login command through the tab: a placeholder with no value is
/// named on the view (nothing runs, nothing reaches the backend, the
/// password never shows).
#[test]
fn login_command_inputs_are_named() {
    let mocks = Mocks::sample();
    let env = CloudEnv::new(
        "work",
        vec![
            (
                "CLOUD_LOGIN_CMD".into(),
                "my-login {user} {password} {role}".into(),
            ),
            ("CLOUD_USER".into(), "me".into()),
            ("CLOUD_PASSWORD".into(), "pw-never-shown".into()),
            ("AWS_REGION".into(), "eu-west-1".into()),
        ],
        vec![],
    );
    let (mut t, _) = tab(&mocks, env);
    switch(&mut t, '2');
    assert!(
        t.status_text().contains("creds:login command"),
        "{}",
        t.status_text()
    );
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("set CLOUD_ROLE in the profile (CLOUD_LOGIN_CMD uses it)"),
        "{s}"
    );
    assert!(
        s.contains("creds:not configured") && !s.contains("pw-never-shown"),
        "{s}"
    );
    assert!(calls(&mocks.s3.calls).is_empty());
}

// ---------------------------------------------------------------- login

fn login_script(tag: &str, delay: &str, code: i32) -> (std::path::PathBuf, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!(
        "kludge-cloud-login-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    crate::mock::login_script(&d, delay, code)
}

fn runs(n: &std::path::Path) -> u32 {
    crate::mock::script_runs(n)
}

fn login_env(profile: &str, script: &std::path::Path, ttl_min: &str) -> CloudEnv {
    CloudEnv::new(
        profile,
        vec![
            ("AWS_REGION".into(), "eu-west-1".into()),
            ("CLOUD_LOGIN_CMD".into(), script.display().to_string()),
            ("CLOUD_TOKEN_TTL_MIN".into(), ttl_min.into()),
        ],
        vec![],
    )
}

/// A session's tab over `kv` (the shared store) with `cache`'s clock.
fn login_tab(mocks: &Mocks, env: CloudEnv, cache: CredCache) -> CloudTab {
    let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
    let mut t = CloudTab::with_parts(
        None,
        rt(),
        &ctx,
        mocks.backends(),
        Box::new(MemClip(Arc::new(Mutex::new(String::new())))),
    );
    t.set_cred_cache(Arc::new(cache));
    t.install_for_tests(mocks.backends(), env);
    t
}

fn wait_status(t: &mut CloudTab, what: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        t.poll();
        let s = t.status_text();
        if s.contains(what) {
            return s;
        }
        assert!(Instant::now() < deadline, "never saw {what}: {s}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Entering the tab (its first `poll`) starts the login on a worker: the
/// status row says `logging in (CLOUD_LOGIN_CMD)...` and the S3 listing
/// waits for it, then lists once with the token. A second session over
/// the same store, and a restart, use the stored set: the command does
/// not run again and the status says `(stored)`.
#[test]
fn entering_the_tab_logs_in_and_a_second_session_reuses_it() {
    let mocks = Mocks::sample();
    let kv = crate::mock::MemStore::handle();
    let (script, n) = login_script("enter", "0.3", 0);
    let env = login_env("work", &script, "55");
    let mut t = login_tab(
        &mocks,
        env.clone(),
        CredCache::new()
            .with_store(CredStore::new(kv.clone()))
            .with_generation(|| 0),
    );
    switch(&mut t, '2');
    assert_eq!(runs(&n), 0, "nothing runs before the tab is polled");
    t.poll();
    assert!(t.logging_in());
    let s = screen(&mut t);
    assert!(s.contains("creds:logging in (CLOUD_LOGIN_CMD)..."), "{s}");
    assert!(calls(&mocks.s3.calls).is_empty(), "the listing waits");
    let st = wait_status(&mut t, "creds:token ");
    assert!(
        st.contains("creds:token 54m left") && !st.contains("stored"),
        "{st}"
    );
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("buckets  2"), "{s}");
    assert!(!s.contains("tab-secret-do-not-show"), "{s}");
    assert_eq!(runs(&n), 1);
    assert_eq!(calls(&mocks.s3.calls), vec!["ListBuckets".to_string()]);
    assert_eq!(kv.len(auth::store::TABLE).unwrap(), 1);

    // Polling on: resident, no second login.
    for _ in 0..5 {
        t.poll();
    }
    assert!(!t.logging_in());

    // A second session: its own memory, the shared store.
    let mut other = login_tab(
        &mocks,
        env.clone(),
        CredCache::new()
            .with_store(CredStore::new(kv.clone()))
            .with_generation(|| 0),
    );
    press(&mut other, KeyCode::Char('2'));
    let st = wait_status(&mut other, "creds:token ");
    assert!(st.contains("(stored)"), "{st}");
    assert_eq!(runs(&n), 1, "the second session did not run the command");

    // A restart: memory gone, the store kept.
    t.forget_resident_creds();
    let st = wait_status(&mut t, "(stored)");
    assert!(st.contains("creds:token 54m left (stored)"), "{st}");
    assert_eq!(runs(&n), 1);
    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

/// `poll` refreshes ahead of expiry: once under the 5-minute margin the
/// command runs again on its own (no list needed), and the row is
/// replaced. Nothing runs while the tab is not polled (not in front).
#[test]
fn poll_refreshes_before_expiry() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let mocks = Mocks::sample();
    let kv = crate::mock::MemStore::handle();
    let (script, n) = login_script("refresh", "0", 0);
    let skew = Arc::new(AtomicU64::new(0));
    let clock_skew = skew.clone();
    let clock: auth::Clock = Arc::new(move || {
        std::time::SystemTime::now() + Duration::from_secs(clock_skew.load(Ordering::SeqCst))
    });
    let cache = CredCache::with_clock(clock)
        .with_store(CredStore::new(kv.clone()))
        .with_generation(|| 0);
    // A 7-minute token: valid past the margin for 2 minutes.
    let mut t = login_tab(&mocks, login_env("work", &script, "7"), cache);
    wait_status(&mut t, "creds:token 6m left");
    settle(&mut t);
    assert_eq!(runs(&n), 1);
    let first = kv.get(auth::store::TABLE, b"work").unwrap().unwrap();
    // 3 minutes on (4 left): the next poll logs in again by itself.
    skew.store(3 * 60, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(runs(&n), 1, "not polled: nothing ran");
    t.poll();
    assert!(t.logging_in(), "{}", t.status_text());
    wait_status(&mut t, "creds:token ");
    settle(&mut t);
    assert_eq!(runs(&n), 2);
    let second = kv.get(auth::store::TABLE, b"work").unwrap().unwrap();
    assert_ne!(first, second, "the row was replaced");
    assert!(String::from_utf8_lossy(&second).contains("ASIA2"));
    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

/// A token shorter-lived than the refresh margin is not re-fetched on
/// every poll: the next automatic login waits for it to expire.
///
/// The cache reads its own logout counter (`with_generation`): the
/// process-wide `cloud_creds_generation` is bumped by every other test
/// in this binary that removes stored credentials, and one landing
/// between the login and the polls below used to void `auto_after` (and
/// the memory entry) and start a second login - the flake under load.
#[test]
fn a_short_token_does_not_loop_the_login() {
    let mocks = Mocks::sample();
    let (script, n) = login_script("short", "0", 0);
    let mut t = login_tab(
        &mocks,
        login_env("work", &script, "3"),
        CredCache::new()
            .with_store(CredStore::new(crate::mock::MemStore::handle()))
            .with_generation(|| 0),
    );
    wait_status(&mut t, "creds:token 2m left");
    assert!(!t.logging_in(), "the status says the login merged");
    // The hold: until the token's own expiry (it is inside the margin
    // already), for these inputs and this generation.
    let expires = t.cred_info.and_then(|i| i.expires_at).expect("a token");
    let (print, generation, at) = t.auto_after.clone().expect("auto_after set");
    assert_eq!((print, generation, at), (t.print.clone(), 0, expires));
    assert!(t.creds.now() < at);
    // Polls start nothing (no sleeps: nothing here depends on time
    // passing, only on the deadline above being ahead).
    for _ in 0..20 {
        t.poll();
        assert!(!t.logging_in(), "no second login");
    }
    assert!(!t.ensure_login());
    assert_eq!(runs(&n), 1);
    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

/// A failing login: the status says so with the command's stderr, it is
/// not retried on every poll, and `R` tries again.
#[test]
fn a_failed_login_is_shown_and_retried_on_r() {
    let mocks = Mocks::sample();
    let (script, n) = login_script("fail", "0", 2);
    let mut t = login_tab(
        &mocks,
        login_env("work", &script, "55"),
        CredCache::new().with_store(CredStore::new(crate::mock::MemStore::handle())),
    );
    switch(&mut t, '2');
    let st = wait_status(&mut t, "login failed");
    assert!(
        st.contains("creds:login failed  | credentials: CLOUD_LOGIN_CMD exited with code 2: denied by the fake"),
        "{st}"
    );
    for _ in 0..10 {
        t.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(runs(&n), 1, "no retry loop");
    assert!(calls(&mocks.s3.calls).is_empty());
    let _ = screen(&mut t);
    press(&mut t, KeyCode::Char('R'));
    wait_status(&mut t, "login failed");
    assert_eq!(runs(&n), 2, "R logged in again");
    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

fn s3_at_config_json(t: &mut CloudTab) {
    press(t, KeyCode::Char('2'));
    settle(t);
    typ(t, "j\n");
    settle(t);
    // 2024/, config.json, readme.txt
    press(t, KeyCode::Char('j'));
}

/// Plan test 6: with `allow_writes = false` a write is refused and no
/// client call happens.
#[test]
fn writes_are_refused_when_read_only() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    s3_at_config_json(&mut t);
    press(&mut t, KeyCode::Char('D'));
    assert!(!t.captures_input(), "no confirm opened");
    assert!(t.status_text().contains(READ_ONLY), "{}", t.status_text());
    press(&mut t, KeyCode::Char('P'));
    assert!(!t.captures_input());
    switch(&mut t, '3');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    press(&mut t, KeyCode::Char('D'));
    assert!(t.status_text().contains(READ_ONLY));
    settle(&mut t);
    assert!(
        !calls(&mocks.s3.calls)
            .iter()
            .any(|c| c.starts_with("Delete") || c.starts_with("Put"))
    );
    assert!(
        !calls(&mocks.ddb.calls)
            .iter()
            .any(|c| c.starts_with("DeleteItem") || c.starts_with("PutItem"))
    );
    // The config switch is what turns it on.
    let mut cfg = kludge_config::Config::default();
    cfg.cloud.allow_writes = true;
    t.config_changed(&Arc::new(cfg));
    press(&mut t, KeyCode::Char('D'));
    assert!(t.captures_input(), "now it confirms");
    assert!(!t.allows_leader(), "a confirm keeps every key");
}

/// Plan test 6: with writes on, every write confirms; `n` cancels, `y`
/// runs it and the list re-reads.
#[test]
fn writes_confirm_when_allowed() {
    let dir = std::env::temp_dir().join(format!("kludge-cloud-put-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("up.txt"), "uploaded").unwrap();
    let mocks = Mocks::sample();
    let (mut t, _) = tab_in(&mocks, configured_env("dev"), dir.clone());
    t.set_allow_writes(true);
    s3_at_config_json(&mut t);
    press(&mut t, KeyCode::Char('D'));
    let s = screen(&mut t);
    assert!(
        s.contains("delete s3://logs/config.json?") && s.contains("y confirms"),
        "{s}"
    );
    assert!(s.contains("writes on"), "{s}");
    press(&mut t, KeyCode::Char('n'));
    settle(&mut t);
    assert!(
        !calls(&mocks.s3.calls)
            .iter()
            .any(|c| c.starts_with("Delete"))
    );
    assert!(t.status_text().contains("cancelled"));
    press(&mut t, KeyCode::Char('D'));
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    assert!(calls(&mocks.s3.calls).contains(&"Delete logs config.json".to_string()));
    let s = screen(&mut t);
    assert!(
        s.contains("deleted s3://logs/config.json") && !s.contains("\u{2502}config.json"),
        "{s}"
    );

    // Put: the form, its confirm, the upload (relative to the session cwd).
    press(&mut t, KeyCode::Char('P'));
    let s = screen(&mut t);
    assert!(s.contains("put a local file into s3://logs/"), "{s}");
    typ(&mut t, "up.txt\n");
    let s = screen(&mut t);
    assert!(s.contains("put up.txt to s3://logs/up.txt?"), "{s}");
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    assert!(calls(&mocks.s3.calls).contains(&"Put logs up.txt 8".to_string()));
    assert!(screen(&mut t).contains("up.txt"));

    // DynamoDB: delete an item, then put one through the JSON form.
    switch(&mut t, '3');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    press(&mut t, KeyCode::Char('D'));
    let s = screen(&mut t);
    assert!(
        s.contains("delete item {\"pk\":\"user#1\",\"sk\":\"profile\"} from users?"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    assert!(
        calls(&mocks.ddb.calls)
            .iter()
            .any(|c| c.starts_with("DeleteItem users"))
    );
    assert!(screen(&mut t).contains("users  2"));
    press(&mut t, KeyCode::Char('P'));
    // Replace the prefilled item.
    for _ in 0..200 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "not json\n");
    assert!(
        t.captures_input() && t.status_text().contains("not JSON"),
        "{}",
        t.status_text()
    );
    for _ in 0..20 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, r#"{"pk":{"S":"user#3"},"sk":{"S":"profile"}}"#);
    press(&mut t, KeyCode::Enter);
    assert!(screen(&mut t).contains("put item {\"pk\":\"user#3\",\"sk\":\"profile\"} into users?"));
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    assert!(
        calls(&mocks.ddb.calls)
            .iter()
            .any(|c| c.starts_with("PutItem users"))
    );
    assert!(screen(&mut t).contains("users  3"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn filter_more_and_copy() {
    let mut mocks = Mocks::sample();
    // S3 pages of two entries, so `m` has something to do.
    let mut s3 = MockS3::sample();
    s3.page = 2;
    mocks.s3 = Arc::new(s3);
    let (mut t, clip) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    // `/` on Valkey filters live, and Enter makes it the server's MATCH.
    press(&mut t, KeyCode::Char('/'));
    assert!(t.captures_input());
    assert!(screen(&mut t).contains("Enter keep"));
    typ(&mut t, "user\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("keys  match *user*  2") && !s.contains("leaderboard"),
        "{s}"
    );
    assert!(calls(&mocks.kv.calls).contains(&"SCAN 0 *user*".to_string()));
    // `y` on the list copies the key; in the detail the line, `Y` all.
    press(&mut t, KeyCode::Char('y'));
    assert_eq!(*clip.lock().unwrap(), "user:1");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    press(&mut t, KeyCode::Char('Y'));
    assert!(clip.lock().unwrap().contains("\"name\": \"Ada\""));
    press(&mut t, KeyCode::Esc);
    assert_eq!(t.focus(), Focus::Middle);
    // Esc on the list clears the filter and the pattern.
    press(&mut t, KeyCode::Esc);
    settle(&mut t);
    assert!(screen(&mut t).contains("keys  match *  6"));

    switch(&mut t, '2');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("s3://logs/  2 of ?"), "{s}");
    press(&mut t, KeyCode::Char('m'));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("s3://logs/  3") && s.contains("readme.txt"),
        "{s}"
    );
    // A local filter on S3.
    typ(&mut t, "/read\n");
    let s = screen(&mut t);
    assert!(s.contains("readme.txt") && !s.contains("2024/"), "{s}");
    press(&mut t, KeyCode::Char('y'));
    assert_eq!(*clip.lock().unwrap(), "s3://logs/readme.txt");
}

#[test]
fn digits_are_claimed_only_outside_popups() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    assert!(t.claims_digit_key('1') && t.claims_digit_key('4'));
    assert!(!t.claims_digit_key('5') && !t.claims_digit_key('6'));
    press(&mut t, KeyCode::Char('/'));
    assert!(
        !t.claims_digit_key('2'),
        "the prompt captures input instead"
    );
    typ(&mut t, "2");
    assert_eq!(t.active_view(), ViewId::Valkey, "typed into the filter");
    press(&mut t, KeyCode::Esc);
    // `?` is the Valkey view's (value search); elsewhere it is help.
    assert!(t.claims_help_key());
    switch(&mut t, '2');
    assert!(!t.claims_help_key());
}

/// The list builds only the rows on screen: 10k keys, a 30-row frame.
#[test]
fn a_ten_thousand_key_list_is_windowed() {
    let mocks = Mocks {
        kv: Arc::new(MockKv::with_n_keys(10_000)),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    // One job is one batch (SCAN_BATCH); `m` until the scan completes.
    for _ in 0..20 {
        press(&mut t, KeyCode::Char('m'));
        settle(&mut t);
    }
    let s = screen(&mut t);
    assert!(s.contains("keys  match *  10000"), "{s}");
    let (built, rows) = t.list_rows();
    assert_eq!(rows, 10_000);
    assert!(built <= 30 && built > 20, "built {built} rows");
    press(&mut t, KeyCode::Char('G'));
    let s = screen(&mut t);
    assert!(s.contains("key:09999"), "{s}");
    assert!(t.list_rows().0 <= 30);
}

/// Measurement: opening the tab with mocks (construct, first poll, the
/// first list in, the frame drawn). Target < 5 ms. Run with
/// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-tab-cloud
/// -- --ignored --nocapture measure_`.
#[test]
#[ignore]
fn measure_open_tab_with_mocks() {
    let mocks = Mocks::sample();
    let mut samples = Vec::new();
    let mut first = Vec::new();
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    for _ in 0..50 {
        let t0 = Instant::now();
        let (mut t, _) = tab(&mocks, configured_env("dev"));
        // The first frame (the job just started) ...
        t.poll();
        term.draw(|f| t.render(f, f.area())).unwrap();
        first.push(t0.elapsed().as_secs_f64() * 1000.0);
        // ... and until the listing is in and drawn: spin on `poll` (the
        // shell's loop), no sleeps in the measured span.
        while t.in_flight() > 0 {
            t.poll();
            std::thread::yield_now();
        }
        term.draw(|f| t.render(f, f.area())).unwrap();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(t.list_rows().1, 6);
    }
    for v in [&mut first, &mut samples] {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    }
    eprintln!(
        "OPEN first frame median {:.3} ms max {:.3} ms; listed median {:.3} ms  p90 {:.3} ms  max {:.3} ms",
        first[25], first[49], samples[25], samples[45], samples[49]
    );
}

/// Measurement: a 10k-key mock SCAN listed, then frames while moving.
/// Target <= 1 ms per frame.
#[test]
#[ignore]
fn measure_ten_thousand_key_frames() {
    let mocks = Mocks {
        kv: Arc::new(MockKv::with_n_keys(10_000)),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    for _ in 0..20 {
        press(&mut t, KeyCode::Char('m'));
        settle(&mut t);
    }
    assert_eq!(t.list_rows().1, 10_000);
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut samples = Vec::new();
    for i in 0..500 {
        press(
            &mut t,
            if i % 50 == 0 {
                KeyCode::PageDown
            } else {
                KeyCode::Char('j')
            },
        );
        let t0 = Instant::now();
        term.draw(|f| t.render(f, f.area())).unwrap();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "FRAME 10k keys: median {:.4} ms  p99 {:.4} ms  max {:.4} ms (built {} rows)",
        samples[250],
        samples[495],
        samples[499],
        t.list_rows().0
    );
}

/// A result that lands after the profile changed belongs to the old
/// profile: it is dropped, not shown under the new one.
#[test]
fn a_result_from_before_a_profile_switch_is_dropped() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    switch(&mut t, '2');
    // Start the bucket listing, then switch before draining it.
    t.poll();
    assert!(t.in_flight() > 0);
    std::thread::sleep(Duration::from_millis(50));
    t.install_for_tests(mocks.backends(), configured_env("qa"));
    assert_eq!(t.in_flight(), 0, "the new profile's views start clean");
    // The qa listing is asked for and lands; dev's is dropped.
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("profile:qa") && s.contains("buckets  2"), "{s}");
    assert_eq!(
        calls(&mocks.s3.calls)
            .iter()
            .filter(|c| *c == "ListBuckets")
            .count(),
        2
    );
}

// ---------------------------------------------------------------- views

fn wait_until(t: &mut CloudTab, what: &str, ok: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        t.poll();
        let s = screen(t);
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "never saw {what}:\n{s}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn s3_with(f: impl FnOnce(&mut MockS3)) -> Mocks {
    let mut s3 = MockS3::sample();
    f(&mut s3);
    Mocks {
        s3: Arc::new(s3),
        ..Mocks::sample()
    }
}

fn put_object(s3: &mut MockS3, bucket: &str, key: &str, body: &[u8]) {
    s3.objects
        .get_mut()
        .unwrap()
        .insert((bucket.into(), key.into()), body.to_vec());
}

/// Plan test 8: three panes per view - `[` / `]` move between them,
/// `Enter` drills, `Backspace` returns, and each pane keeps its cursor
/// and scroll.
#[test]
fn three_pane_navigation_per_view() {
    let mocks = s3_with(|s3| {
        for i in 0..60 {
            put_object(s3, "logs", &format!("deep/p{i:02}/x"), b"x");
        }
    });
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);

    // S3: logs -> deep/ (60 prefixes) -> p40/ and back.
    switch(&mut t, '2');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    // Prefixes first: 2024/, deep/, then the objects.
    assert!(s.contains("s3://logs/  4"), "{s}");
    typ(&mut t, "j\n");
    settle(&mut t);
    assert!(screen(&mut t).contains("s3://logs/deep/  60"));
    for _ in 0..40 {
        press(&mut t, KeyCode::Char('j'));
    }
    let s = screen(&mut t);
    let deep = t.pane_state(Focus::Middle).unwrap();
    assert_eq!(deep.0, 40);
    assert!(deep.1 > 0, "scrolled: {deep:?}\n{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert!(screen(&mut t).contains("s3://logs/deep/p40/  1"));
    press(&mut t, KeyCode::Backspace);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("s3://logs/deep/  60") && s.contains("p40/"),
        "{s}"
    );
    assert_eq!(
        t.pane_state(Focus::Middle),
        Some(deep),
        "cursor and scroll kept"
    );
    press(&mut t, KeyCode::Backspace);
    settle(&mut t);
    assert_eq!(t.pane_state(Focus::Middle).unwrap().0, 1, "back on deep/");
    // At the bucket's root, Backspace is the left pane, cursor on logs.
    press(&mut t, KeyCode::Backspace);
    assert_eq!(t.focus(), Focus::Left);
    assert_eq!(t.pane_state(Focus::Left).unwrap().0, 1);
    // `]` back to the middle, as it was; no detail yet, so it stays.
    press(&mut t, KeyCode::Char(']'));
    press(&mut t, KeyCode::Char(']'));
    assert_eq!(t.focus(), Focus::Middle);
    assert_eq!(t.pane_state(Focus::Middle).unwrap().0, 1);
    // Open an object: the detail; `[` back, `]` forward again.
    typ(&mut t, "j\n");
    settle(&mut t);
    assert_eq!(t.focus(), Focus::Detail);
    assert!(screen(&mut t).contains("s3://logs/config.json"));
    press(&mut t, KeyCode::Char('['));
    assert_eq!(
        (t.focus(), t.pane_state(Focus::Middle).unwrap().0),
        (Focus::Middle, 2)
    );
    press(&mut t, KeyCode::Char(']'));
    assert_eq!(t.focus(), Focus::Detail);

    // DynamoDB: users -> the second item -> back; `[` to the tables.
    switch(&mut t, '3');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    typ(&mut t, "j\n");
    let s = screen(&mut t);
    assert!(
        s.contains("item {\"pk\":\"user#2\",\"sk\":") && s.contains("json read-only"),
        "{s}"
    );
    press(&mut t, KeyCode::Backspace);
    assert_eq!(
        (t.focus(), t.pane_state(Focus::Middle).unwrap().0),
        (Focus::Middle, 1)
    );
    press(&mut t, KeyCode::Char('['));
    assert_eq!(
        (t.focus(), t.pane_state(Focus::Left).unwrap().0),
        (Focus::Left, 1)
    );
    // The views keep their own panes: S3 is where it was (its middle -
    // `[` left the detail before the switch: digits are counts there).
    switch(&mut t, '2');
    assert_eq!(t.focus(), Focus::Middle);
    press(&mut t, KeyCode::Char(']'));
    assert_eq!(t.focus(), Focus::Detail);
    switch(&mut t, '3');

    // Valkey: a namespace on the left narrows the middle.
    switch(&mut t, '1');
    assert_eq!(t.focus(), Focus::Middle);
    press(&mut t, KeyCode::Char('['));
    // the `profile` connection, `*`, profile:, queue:, user:
    typ(&mut t, "jjjj\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("keys  match user:*  2") && !s.contains("leaderboard  zset"),
        "{s}"
    );
    assert_eq!(t.focus(), Focus::Middle);
    typ(&mut t, "j\n");
    settle(&mut t);
    assert!(screen(&mut t).contains("plain text value"));
    press(&mut t, KeyCode::Backspace);
    assert_eq!(t.pane_state(Focus::Middle).unwrap().0, 1);
    press(&mut t, KeyCode::Char('h'));
    // Two section headers ([aws], [manual]) sit above the connection.
    assert_eq!(
        (t.focus(), t.pane_state(Focus::Left).unwrap().0),
        (Focus::Left, 6)
    );
}

/// Plan test 9: `/` filters every level live; Valkey `?` keeps only the
/// keys whose value matches, counts, and cancels with `Esc`.
#[test]
fn slash_filters_every_level_and_value_search() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    // S3 buckets, live (no Enter yet).
    switch(&mut t, '2');
    settle(&mut t);
    typ(&mut t, "/lo");
    let s = screen(&mut t);
    assert!(s.contains("logs") && !s.contains("assets"), "{s}");
    press(&mut t, KeyCode::Enter);
    assert!(!t.captures_input());
    assert!(screen(&mut t).contains("buckets  2  /lo"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    // Prefixes and objects, by name, live.
    typ(&mut t, "/re");
    let s = screen(&mut t);
    assert!(
        s.contains("readme.txt") && !s.contains("config.json") && !s.contains("2024/"),
        "{s}"
    );
    press(&mut t, KeyCode::Backspace);
    press(&mut t, KeyCode::Backspace);
    let s = screen(&mut t);
    assert!(
        s.contains("config.json") && s.contains("2024/"),
        "widened:\n{s}"
    );
    press(&mut t, KeyCode::Esc);
    assert!(!t.captures_input());
    // Back on the buckets, Esc clears their filter.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Esc);
    assert!(screen(&mut t).contains("assets"));

    // DynamoDB: tables by name; items by any attribute's text.
    switch(&mut t, '3');
    settle(&mut t);
    typ(&mut t, "/us\n");
    let s = screen(&mut t);
    assert!(s.contains("users") && !s.contains("orders"), "{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    typ(&mut t, "/12.5\n");
    let s = screen(&mut t);
    assert!(s.contains("sk=order#9") && !s.contains("sk=profile"), "{s}");
    // `x` is only inside `tags` (a string set) of user#2's profile.
    typ(&mut t, "/");
    for _ in 0..4 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "[\"x\"]\n");
    let s = screen(&mut t);
    assert!(
        s.contains("pk=user#2  sk=profile") && !s.contains("user#1"),
        "{s}"
    );

    // Valkey `?`: values. `admin` is only in profile:1's hash.
    switch(&mut t, '1');
    press(&mut t, KeyCode::Char('?'));
    assert!(t.captures_input());
    assert!(screen(&mut t).contains("Enter search values"));
    typ(&mut t, "admin\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("?admin: 1 hit") && s.contains("profile:1") && !s.contains("user:1"),
        "{s}"
    );
    assert!(
        t.status_text()
            .contains("value search \"admin\": 1 hit(s) in 6/6 key(s)"),
        "{}",
        t.status_text()
    );
    // `ada`: the JSON string, the hash and the zset member.
    press(&mut t, KeyCode::Char('?'));
    typ(&mut t, "ada\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("?ada: 3 hits"), "{s}");
    for k in ["leaderboard", "profile:1", "user:1"] {
        assert!(s.contains(k), "{k}:\n{s}");
    }
    assert!(!s.contains("queue:jobs"), "{s}");
    // Esc clears the hits.
    press(&mut t, KeyCode::Esc);
    assert!(screen(&mut t).contains("queue:jobs"));

    // A slow server: cancel half way; the cap shows.
    let slow = Mocks {
        kv: Arc::new(MockKv {
            get_delay: Some(Duration::from_millis(2)),
            ..MockKv::with_n_keys(1000)
        }),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&slow, configured_env("dev"));
    t.set_value_search_max(300);
    settle(&mut t);
    press(&mut t, KeyCode::Char('?'));
    typ(&mut t, "value 9\n");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !t.status_text().contains("/300 key(s) checked") {
        t.poll();
        assert!(Instant::now() < deadline, "{}", t.status_text());
        std::thread::sleep(Duration::from_millis(2));
    }
    press(&mut t, KeyCode::Esc);
    assert!(t.status_text().contains("cancelling the value search"));
    settle(&mut t);
    let st = t.status_text();
    assert!(st.contains("(cancelled; the first 300 listed)"), "{st}");
    let at: usize = st
        .split(" in ")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .and_then(|n| n.parse().ok())
        .unwrap();
    assert!(at < 300, "stopped early: {st}");
}

/// Plan test 10: the detail folds and searches JSON; DynamoDB attribute
/// types are unwrapped and `r` shows them raw; `.` filters by path; `f`
/// takes the whole body; `V` + `y` and `Y` copy.
#[test]
fn detail_folds_searches_and_shows_raw() {
    let mocks = Mocks::sample();
    let (mut t, clip) = tab(&mocks, configured_env("dev"));
    s3_at_config_json(&mut t);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("L1/4 json") && s.contains("\"retain_days\": 30"),
        "{s}"
    );
    // zM: one row and what it hides.
    typ(&mut t, "zM");
    let s = screen(&mut t);
    assert!(
        s.contains("{  ... 3 lines") && !s.contains("retain_days"),
        "{s}"
    );
    assert_eq!(t.detail_rows(), Some((1, 4)));
    // A search opens the fold that hides its hit.
    typ(&mut t, "/retain\n");
    let s = screen(&mut t);
    assert!(
        s.contains("| /retain 1/1") && s.contains("\"retain_days\": 30"),
        "{s}"
    );
    assert!(t.status_text().contains("/retain: 1/1"));
    press(&mut t, KeyCode::Char('n'));
    assert!(t.status_text().contains("/retain: 1/1"));
    // V + y: the two lines from the cursor up.
    typ(&mut t, "Vky");
    assert_eq!(
        *clip.lock().unwrap(),
        "  \"level\": \"info\",\n  \"retain_days\": 30"
    );
    press(&mut t, KeyCode::Char('Y'));
    assert!(clip.lock().unwrap().starts_with("{\n  \"level\""));
    // `f` full size: the lists are gone; `f` again brings them back.
    press(&mut t, KeyCode::Char('f'));
    assert!(t.captures_input(), "full size takes q");
    assert!(
        t.allows_leader(),
        "nothing typed: the global leader chords apply"
    );
    let s = screen(&mut t);
    assert!(
        s.contains("full size: f back") && !s.contains("buckets  2"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('q'));
    assert!(screen(&mut t).contains("buckets  2"));

    // DynamoDB: plain, raw with `r`, a `.` path.
    switch(&mut t, '3');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    press(&mut t, KeyCode::Enter);
    let s = screen(&mut t);
    assert!(
        s.contains("\"age\": 36") && s.contains("\"name\": \"Ada\"") && !s.contains("\"S\""),
        "{s}"
    );
    press(&mut t, KeyCode::Char('r'));
    let s = screen(&mut t);
    assert!(
        s.contains("| raw") && s.contains("\"N\": \"36\"") && s.contains("\"S\": \"Ada\""),
        "{s}"
    );
    press(&mut t, KeyCode::Char('r'));
    typ(&mut t, ".");
    assert!(screen(&mut t).contains("filter "));
    assert_eq!(
        before_cursor(&mut t, 7).as_deref(),
        Some("filter "),
        "the real cursor"
    );
    typ(&mut t, ".name\n");
    let s = wait_until(&mut t, "the filtered value", |s| s.contains("L1/1"));
    assert!(s.contains("\"Ada\"") && !s.contains("\"age\""), "{s}");
    assert!(
        t.status_text().contains("filter .name"),
        "{}",
        t.status_text()
    );
    press(&mut t, KeyCode::Esc);
    assert!(screen(&mut t).contains("\"age\": 36"));
    // `.` on a non-JSON value says so.
    switch(&mut t, '2');
    typ(&mut t, "jjj\n");
    settle(&mut t);
    assert!(screen(&mut t).contains("hello"));
    press(&mut t, KeyCode::Char('.'));
    assert!(t.status_text().contains(". filters JSON"));
}

/// Plan test 11: exports - an object's body, items as JSON lines and
/// CSV, keys as JSON - and an existing file is never overwritten
/// without a confirm.
#[test]
fn exports_and_overwrite_confirm() {
    let dir = std::env::temp_dir().join(format!("kludge-cloud-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mocks = Mocks::sample();
    let (mut t, _) = tab_in(&mocks, configured_env("dev"), dir.clone());
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();

    // The object body, from the detail.
    s3_at_config_json(&mut t);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    press(&mut t, KeyCode::Char('s'));
    let s = screen(&mut t);
    assert!(
        s.contains("export s3://logs/config.json") && s.contains("config.json"),
        "{s}"
    );
    assert_eq!(
        before_cursor(&mut t, 4).as_deref(),
        Some("json"),
        "after the path"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(
        read("config.json"),
        "{\"level\":\"info\",\"retain_days\":30}"
    );
    assert!(
        t.status_text().contains("exported 1 object"),
        "{}",
        t.status_text()
    );
    // Again: it exists - asked, and `n` leaves it alone.
    std::fs::write(dir.join("config.json"), "mine").unwrap();
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("config.json exists: overwrite it?"), "{s}");
    press(&mut t, KeyCode::Char('n'));
    settle(&mut t);
    assert_eq!(read("config.json"), "mine");
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    assert_eq!(
        read("config.json"),
        "{\"level\":\"info\",\"retain_days\":30}"
    );
    // The prefix listing as CSV, from the middle.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('s'));
    assert!(screen(&mut t).contains("logs_.csv"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let csv = read("logs_.csv");
    assert!(
        csv.starts_with("kind,key,size,modified,etag\nprefix,2024/,,,\nobject,config.json,33,"),
        "{csv}"
    );

    // DynamoDB items: every item as JSON lines, then CSV, then the one.
    switch(&mut t, '3');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    press(&mut t, KeyCode::Char('s'));
    let s = screen(&mut t);
    assert!(
        s.contains("users.jsonl") && s.contains("< all >") && s.contains("< jsonl >"),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let jl = read("users.jsonl");
    assert_eq!(jl.lines().count(), 3, "{jl}");
    let first: Value = serde_json::from_str(jl.lines().next().unwrap()).unwrap();
    assert_eq!(first["name"], "Ada");
    assert_eq!(first["age"], 36);
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Right);
    assert!(screen(&mut t).contains("users.csv"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let csv = read("users.csv");
    assert!(
        csv.starts_with("pk,sk,age,name,tags,total\nuser#1,profile,36,Ada,,\n"),
        "{csv}"
    );
    assert_eq!(csv.lines().count(), 4);
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Right);
    press(&mut t, KeyCode::BackTab);
    for _ in 0..11 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "one.jsonl\n");
    settle(&mut t);
    assert_eq!(read("one.jsonl").lines().count(), 1);

    // Valkey: the listed keys as JSON, and one key's value.
    switch(&mut t, '1');
    settle(&mut t);
    press(&mut t, KeyCode::Char('s'));
    assert!(screen(&mut t).contains("export 6 listed keys"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let keys: Value = serde_json::from_str(&read("valkey-keys.json")).unwrap();
    let keys = keys.as_array().unwrap();
    assert_eq!(keys.len(), 6);
    let h = keys.iter().find(|k| k["key"] == "profile:1").unwrap();
    assert_eq!(
        (&h["type"], &h["ttl"], &h["value"]["role"]),
        (&json!("hash"), &json!(-1), &json!("admin"))
    );
    let z = keys.iter().find(|k| k["key"] == "leaderboard").unwrap();
    assert_eq!(z["value"][0], json!({"member": "ada", "score": 42}));
    // user:1 (j x4 from leaderboard): a string, as stored.
    typ(&mut t, "jjjj\n");
    settle(&mut t);
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(read("user_1.txt"), "{\"name\":\"Ada\",\"lang\":\"en\"}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 12: a 2,500-item scan loads a page at a time; `G` keeps
/// loading; the count reads `1000 of ?`, then `2500`. The end of the
/// list loads the next page by itself.
#[test]
fn pagination_loads_pages_on_g() {
    let mut ddb = crate::mock::MockDynamo::sample();
    ddb.add_table("big", 2500);
    let mocks = Mocks {
        ddb: Arc::new(ddb),
        kv: Arc::new(MockKv::with_n_keys(2500)),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    // Valkey: SCAN cursor pages.
    assert!(screen(&mut t).contains("keys  match *  1000 of ?"));
    press(&mut t, KeyCode::Char('G'));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("keys  match *  2500") && s.contains("key:02499"),
        "{s}"
    );

    // DynamoDB: LastEvaluatedKey pages (the mock answers 100 a call).
    switch(&mut t, '3');
    settle(&mut t);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("big  1000 of ?"), "{s}");
    let scans = |m: &Mocks| {
        calls(&m.ddb.calls)
            .iter()
            .filter(|c| *c == "Scan big")
            .count()
    };
    assert_eq!(scans(&mocks), 10);
    press(&mut t, KeyCode::Char('G'));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("big  2500") && s.contains("pk=item#02499"),
        "{s}"
    );
    assert_eq!(scans(&mocks), 25);
    assert_eq!(t.list_rows().1, 2500);
    assert!(t.list_rows().0 <= 30, "still windowed");

    // S3: continuation tokens, the next page at the end of the list.
    let mut s3 = MockS3::sample();
    s3.page = 2;
    let mocks = Mocks {
        s3: Arc::new(s3),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    switch(&mut t, '2');
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    assert!(screen(&mut t).contains("s3://logs/  2 of ?"));
    press(&mut t, KeyCode::Char('j'));
    settle(&mut t);
    assert!(screen(&mut t).contains("s3://logs/  3"));
}

/// Plan test 13 (this crate's half; kludge-core's glyph guard has the
/// `cloud:*` screens): every pane state draws ASCII (and box drawing)
/// only - each `screen` asserts it - including a binary object, the
/// chooser, the overwrite confirm and a value search under way.
#[test]
fn every_pane_state_is_ascii() {
    let mocks = s3_with(|s3| {
        put_object(
            s3,
            "assets",
            "logo.png",
            b"\x89PNG\r\n\x1a\n\x00\xff\xfe binary",
        );
        put_object(
            s3,
            "logs",
            "caf\u{e9}.txt",
            "na\u{ef}ve \u{4e2d}\u{6587}\ttab".as_bytes(),
        );
    });
    let dir = std::env::temp_dir().join(format!("kludge-cloud-ascii-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut t, _) = tab_in(&mocks, configured_env("dev"), dir.clone());
    settle(&mut t);
    let mut seen = Vec::new();
    let mut snap = |t: &mut CloudTab, name: &str| {
        let s = screen(t);
        seen.push(name.to_string());
        s
    };
    snap(&mut t, "valkey-middle");
    press(&mut t, KeyCode::Char('['));
    snap(&mut t, "valkey-left");
    typ(&mut t, "/us");
    snap(&mut t, "valkey-left-filter-prompt");
    press(&mut t, KeyCode::Esc);
    press(&mut t, KeyCode::Char(']'));
    press(&mut t, KeyCode::Char('?'));
    typ(&mut t, "ada");
    snap(&mut t, "valkey-value-prompt");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    snap(&mut t, "valkey-value-hits");
    press(&mut t, KeyCode::Esc);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    snap(&mut t, "valkey-detail");
    press(&mut t, KeyCode::Char('s'));
    snap(&mut t, "valkey-export-form");
    press(&mut t, KeyCode::Esc);
    switch(&mut t, '2');
    settle(&mut t);
    snap(&mut t, "s3-left");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = snap(&mut t, "s3-middle");
    assert!(s.contains("logo.png"), "{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = snap(&mut t, "s3-binary");
    assert!(
        s.contains("binary object") && s.contains("89 50 4e 47"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    // 2024/, caf?.txt, config.json, readme.txt
    let s = snap(&mut t, "s3-non-ascii-name");
    assert!(s.contains("caf?.txt"), "{s}");
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = snap(&mut t, "s3-non-ascii-body");
    assert!(s.contains("na?ve ?? tab"), "{s}");
    press(&mut t, KeyCode::Char('/'));
    snap(&mut t, "s3-detail-search-prompt");
    press(&mut t, KeyCode::Esc);
    press(&mut t, KeyCode::Char('f'));
    snap(&mut t, "s3-detail-full");
    press(&mut t, KeyCode::Char('f'));
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = snap(&mut t, "s3-overwrite-confirm");
    assert!(s.contains("exists: overwrite it?"), "{s}");
    press(&mut t, KeyCode::Char('n'));
    let _ = std::fs::remove_dir_all(&dir);
    switch(&mut t, '3');
    settle(&mut t);
    snap(&mut t, "dynamo-left");
    typ(&mut t, "j\n");
    settle(&mut t);
    snap(&mut t, "dynamo-middle-table-detail");
    press(&mut t, KeyCode::Char('s'));
    snap(&mut t, "dynamo-export-chooser");
    press(&mut t, KeyCode::Esc);
    press(&mut t, KeyCode::Enter);
    snap(&mut t, "dynamo-item");
    press(&mut t, KeyCode::Char('r'));
    snap(&mut t, "dynamo-item-raw");
    typ(&mut t, ".");
    snap(&mut t, "dynamo-path-prompt");
    press(&mut t, KeyCode::Esc);
    // Narrow: everything still fits and stays ASCII.
    screen_at(&mut t, 60, 16);
    assert_eq!(seen.len(), 21, "{seen:?}");
}

/// Probe (plan test 13): the `/` filter, per keystroke, on a 10k-key
/// list - typing narrows, Backspace widens. Target <= 1 ms. Run with
/// `CARGO_TARGET_DIR=target/probe cargo test --release -p
/// kludge-tab-cloud -- --ignored --nocapture measure_`.
#[test]
#[ignore]
fn measure_list_filter_keystrokes() {
    let mocks = Mocks {
        kv: Arc::new(MockKv::with_n_keys(10_000)),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    press(&mut t, KeyCode::Char('G'));
    settle(&mut t);
    assert_eq!(t.list_rows().1, 10_000);
    let mut samples = Vec::new();
    for round in 0..20 {
        press(&mut t, KeyCode::Char('/'));
        let q = format!("key:0{}{}", round % 10, (round * 7) % 10);
        for c in q.chars() {
            let t0 = Instant::now();
            press(&mut t, KeyCode::Char(c));
            samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        for _ in 0..q.len() {
            let t0 = Instant::now();
            press(&mut t, KeyCode::Backspace);
            samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        press(&mut t, KeyCode::Esc);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = samples.len();
    eprintln!(
        "FILTER 10k keys, {n} keystrokes: median {:.4} ms  p99 {:.4} ms  max {:.4} ms",
        samples[n / 2],
        samples[n * 99 / 100],
        samples[n - 1]
    );
}

/// Probe (plan test 13): a 2 MB JSON object opens in the detail - `Enter`
/// to the frame with the first 1 MB range, and the whole object (`m`)
/// laid out as JSON and drawn. Target < 50 ms.
#[test]
#[ignore]
fn measure_two_mb_object_detail() {
    let mut body = String::from("[");
    let mut i = 0;
    while body.len() < 2 * 1024 * 1024 {
        if i > 0 {
            body.push(',');
        }
        body.push_str(&format!(
            "{{\"id\":{i},\"name\":\"user {i}\",\"tags\":[\"a\",\"b\"],\"ok\":true}}"
        ));
        i += 1;
    }
    body.push(']');
    let size = body.len();
    let mut s3 = MockS3::sample();
    s3.buckets.push(crate::s3::Bucket {
        name: "big".into(),
        created: "2024-01-01T00:00:00.000Z".into(),
    });
    put_object(&mut s3, "big", "two.json", body.as_bytes());
    let mocks = Mocks {
        s3: Arc::new(s3),
        ..Mocks::sample()
    };
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    let (mut first, mut whole) = (Vec::new(), Vec::new());
    for _ in 0..15 {
        let (mut t, _) = tab(&mocks, configured_env("dev"));
        switch(&mut t, '2');
        settle(&mut t);
        // assets, logs, big
        typ(&mut t, "jj");
        press(&mut t, KeyCode::Enter);
        settle(&mut t);
        let t0 = Instant::now();
        press(&mut t, KeyCode::Enter);
        while t.in_flight() > 0 {
            t.poll();
            std::thread::yield_now();
        }
        term.draw(|f| t.render(f, f.area())).unwrap();
        first.push(t0.elapsed().as_secs_f64() * 1000.0);
        // `m` until the whole object is read (2 MB + a little: 2 more
        // ranges); the last one lays it out as JSON on the worker.
        let t0 = Instant::now();
        for _ in 0..2 {
            press(&mut t, KeyCode::Char('m'));
            while t.in_flight() > 0 {
                t.poll();
                std::thread::yield_now();
            }
        }
        term.draw(|f| t.render(f, f.area())).unwrap();
        whole.push(t0.elapsed().as_secs_f64() * 1000.0);
        let s = term.backend().buffer().clone();
        let top: String = (0..160).map(|x| s[(x, 1)].symbol()).collect();
        assert!(top.contains(" json") && !top.contains("m more"), "{top}");
        let (built, lines) = t.detail_rows().unwrap();
        assert!(built < 50 && lines > 100_000, "{built} of {lines}");
    }
    for v in [&mut first, &mut whole] {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    }
    eprintln!(
        "OBJECT {size} bytes: first 1 MB opened median {:.2} ms max {:.2} ms; whole object as JSON median {:.2} ms max {:.2} ms",
        first[7], first[14], whole[7], whole[14]
    );
}

/// Valkey connections in the app: the profile's own entry first, the
/// stored ones after (passwords masked); `Enter` connects each over its
/// auth path (a `url` one without AWS credentials, an `aws` one with the
/// IAM target and the profile's credentials); `n` adds one through the
/// form, `e` edits, `d` + `y` removes; the status names the connection.
#[test]
fn valkey_connections_list_connect_add_edit_remove() {
    use crate::connections::{ConnAuth, ConnStore, ValkeyConn};
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    let store = ConnStore::new(Arc::new(crate::mock::MemStore::default()));
    store
        .save(
            &ValkeyConn::from_url(
                "local",
                "redis://u:pw-SECRET@10.1.1.1:7000",
                ConnAuth::Manual,
            )
            .unwrap(),
        )
        .unwrap();
    store
        .save(&ValkeyConn {
            iam: true,
            ..ValkeyConn::from_url(
                "prod",
                "rediss://app@cache-1.x.cache.amazonaws.com:6380",
                ConnAuth::Aws,
            )
            .unwrap()
        })
        .unwrap();
    t.set_conn_store(store.clone());
    settle(&mut t);
    // Rows: [aws] prod | [manual] profile (the legacy VALKEY_URL), local
    // | the namespaces.
    let s = screen(&mut t);
    assert!(
        s.contains("[aws]  1")
            && s.contains("    prod  cache-1.x.cach")
            && s.contains("[manual]  2")
            && s.contains("  @ profile  VALKEY_URL")
            && s.contains("    local  10.1.1.1:7000"),
        "{s}"
    );
    let row = |s: &str, needle: &str| s.lines().position(|l| l.contains(needle)).unwrap();
    assert!(row(&s, "[aws]") < row(&s, "prod  cache-1"));
    assert!(row(&s, "prod  cache-1") < row(&s, "[manual]"));
    assert!(row(&s, "[manual]") < row(&s, "local  10.1"));
    assert!(!s.contains("pw-SECRET"), "{s}");
    assert!(s.contains("valkey:profile"), "{s}");
    let last = |m: &Mocks| {
        m.kv.targets
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(
        last(&mocks),
        "redis://mock.invalid:6379 nocreds",
        "the profile's VALKEY_URL"
    );

    // A [manual] connection: the URL's target, no AWS credentials.
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.focus(), Focus::Left);
    typ(&mut t, "j\n");
    settle(&mut t);
    assert_eq!(last(&mocks), "redis://10.1.1.1:7000 (acl) nocreds");
    let s = screen(&mut t);
    assert!(s.contains("@ local") && s.contains("valkey:local"), "{s}");
    assert_eq!(t.focus(), Focus::Middle, "connecting moves to the keys");

    // An [aws] IAM connection: the IAM target, signed with the profile's
    // keys.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "gj\n");
    settle(&mut t);
    assert_eq!(
        last(&mocks),
        "rediss://cache-1.x.cache.amazonaws.com:6380 (iam) creds"
    );
    assert!(t.status_text().contains("valkey:prod"));

    // `n` on an [aws] row: the field form, section `aws` from the
    // cursor (a password - the auth token -, TLS on for good, IAM off).
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('n'));
    assert!(t.captures_input(), "the form is up");
    let s = screen(&mut t);
    for want in [
        "add a Valkey connection",
        "alias      [",
        "section    [aws] manual",
        "host       [",
        "port       [6379",
        "user       [",
        "password   [ ",
        "timeout ms [5000",
        "TLS        [x] aws: always on",
        "IAM auth   [ ]",
    ] {
        assert!(s.contains(want), "{want}: {s}");
    }
    assert!(!s.contains("IAM token") && !s.contains("n/a"), "{s}");
    // alias, then `t` on the section: manual - password and TLS open.
    typ(&mut t, "Stage");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "t");
    let s = screen(&mut t);
    assert!(
        s.contains("section     aws [manual]") && s.contains("TLS        [x]"),
        "{s}"
    );
    assert!(
        !s.contains("- IAM token -") && !s.contains("always on"),
        "{s}"
    );
    assert!(s.contains("IAM auth   [ ] manual: n/a"), "{s}");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "stage.local");
    press(&mut t, KeyCode::Tab);
    for _ in 0..4 {
        press(&mut t, KeyCode::Backspace);
    }
    // A bad port: the form stays, the message in its status line.
    typ(&mut t, "70000\n");
    assert!(t.captures_input(), "a bad port keeps the form open");
    let s = screen(&mut t);
    assert!(s.contains("port: 1..65535, not `70000`"), "{s}");
    assert!(t.valkey_connections().iter().all(|c| c.name != "stage"));
    for _ in 0..5 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "6390");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "su");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "pw-STAGE");
    assert!(
        !screen(&mut t).contains("pw-STAGE"),
        "the password is masked"
    );
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    // TLS: `n` turns it off, typing does nothing, `y` back on, `t` off.
    typ(&mut t, "nqyt");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let names: Vec<(String, ConnAuth)> = t
        .valkey_connections()
        .iter()
        .map(|c| (c.name.clone(), c.auth))
        .collect();
    assert_eq!(
        names,
        [
            ("local".into(), ConnAuth::Manual),
            ("prod".into(), ConnAuth::Aws),
            ("stage".into(), ConnAuth::Manual)
        ],
        "saved lowercase, in the chosen section"
    );
    let stage = store.get("stage").unwrap().unwrap();
    assert_eq!(
        (
            stage.host.as_str(),
            stage.port,
            stage.user.as_deref(),
            stage.password.as_deref(),
            stage.tls,
            stage.timeout_ms
        ),
        (
            "stage.local",
            6390,
            Some("su"),
            Some("pw-STAGE"),
            false,
            5000
        )
    );
    assert!(
        t.status_text()
            .contains("saved Valkey connection stage [manual]")
    );
    let s = screen(&mut t);
    assert!(s.contains("    stage  stage.local:6"), "{s}");
    // `n` on the [aws] header: aws; a host alone is enough (the user is
    // the profile's); TLS stays on.
    press(&mut t, KeyCode::Char('g'));
    press(&mut t, KeyCode::Char('n'));
    typ(&mut t, "cache2");
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "cache-2.x.cache.amazonaws.com\n");
    settle(&mut t);
    let c2 = store.get("cache2").unwrap().expect("saved");
    assert_eq!(
        (c2.auth, c2.tls, c2.password, c2.port, c2.iam),
        (ConnAuth::Aws, true, None, 6379, false)
    );
    store.remove("cache2").unwrap();
    t.set_conn_store(store.clone());
    settle(&mut t);
    // A taken alias is refused in the form.
    press(&mut t, KeyCode::Char('g'));
    press(&mut t, KeyCode::Char('n'));
    typ(&mut t, "prod");
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "h\n");
    assert!(screen(&mut t).contains("a connection `prod` exists"));
    press(&mut t, KeyCode::Esc);

    // Rows now: [aws] prod | [manual] profile, local, stage.
    // `e` on a stored one: the form, prefilled (the password as
    // `********`); left as is, the password is kept.
    press(&mut t, KeyCode::Char('g'));
    typ(&mut t, "jjjj");
    press(&mut t, KeyCode::Char('e'));
    let s = screen(&mut t);
    assert!(
        s.contains("edit Valkey connection local")
            && s.contains("host       [10.1.1.1")
            && s.contains("port       [7000")
            && s.contains("user       [u ")
            && s.contains("password   [******** ")
            && s.contains("TLS        [ ]")
            && !s.contains("pw-SECRET"),
        "{s}"
    );
    for _ in 0..6 {
        press(&mut t, KeyCode::Tab);
    }
    for _ in 0..4 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "2500\n");
    settle(&mut t);
    let local = store.get("local").unwrap().unwrap();
    assert_eq!(
        (local.password.as_deref(), local.timeout_ms),
        (Some("pw-SECRET"), 2500),
        "the untouched password is kept"
    );
    press(&mut t, KeyCode::Char('g'));
    typ(&mut t, "jjjj");
    press(&mut t, KeyCode::Char('e'));
    press(&mut t, KeyCode::Esc);
    // `e` on the profile's own: the profile in the Settings tab.
    press(&mut t, KeyCode::Char('g'));
    typ(&mut t, "jjj");
    press(&mut t, KeyCode::Char('e'));
    match t.take_pending_action() {
        Some(TabAction::OpenTabAt { name, target }) => {
            assert_eq!(
                (name.as_str(), target.as_str()),
                ("settings", "profile:dev")
            )
        }
        _ => panic!("e on the profile entry opens Settings"),
    }

    // `d` + `y`: removed.
    press(&mut t, KeyCode::Char('g'));
    typ(&mut t, "jjjjj");
    press(&mut t, KeyCode::Char('d'));
    assert!(screen(&mut t).contains("remove Valkey connection stage?"));
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    let names: Vec<String> = t
        .valkey_connections()
        .iter()
        .map(|c| c.name.clone())
        .collect();
    assert_eq!(names, ["local", "prod"]);
    assert_eq!(store.list().unwrap().len(), 2, "the store has it gone");
}

/// The `[aws]` form: `IAM auth` off (the default) takes a password - the
/// cluster's auth token - and connects with it over TLS, no AWS
/// credentials; flipping it on disables the password (`- IAM token -`)
/// and makes the user required on submit; off again re-enables it. The
/// list row says ` iam`.
#[test]
fn the_aws_form_iam_toggle_locks_the_password_and_needs_a_user() {
    use crate::connections::{ConnAuth, ConnStore};
    let mocks = Mocks::sample();
    let (mut t, _) = tab(
        &mocks,
        CloudEnv::new(
            "dev",
            vec![("AWS_REGION".into(), "us-east-1".into())],
            vec![],
        ),
    );
    let store = ConnStore::new(Arc::new(crate::mock::MemStore::default()));
    t.set_conn_store(store.clone());
    settle(&mut t);
    // alias, section -> aws, host, port, user (empty), password.
    press(&mut t, KeyCode::Char('n'));
    typ(&mut t, "tok");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "t");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "cache-3.x.cache.amazonaws.com");
    for _ in 0..3 {
        press(&mut t, KeyCode::Tab);
    }
    typ(&mut t, "AUTH-TOKEN");
    let s = screen(&mut t);
    assert!(
        s.contains("section     aws [manual]") || s.contains("section    [aws] manual"),
        "{s}"
    );
    assert!(
        s.contains("IAM auth   [ ]") && !s.contains("AUTH-TOKEN"),
        "{s}"
    );
    // To IAM (timeout, TLS - disabled, skipped - , IAM): on.
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "t");
    let s = screen(&mut t);
    assert!(
        s.contains("password   [- IAM token -") && s.contains("IAM auth   [x]"),
        "{s}"
    );
    // No user: refused, the form stays.
    press(&mut t, KeyCode::Enter);
    assert!(t.captures_input(), "the form stays");
    assert!(
        screen(&mut t).contains("user: IAM auth signs the token for a user"),
        "{}",
        screen(&mut t)
    );
    assert!(store.list().unwrap().is_empty());
    // Off again: the password is back (the typed one kept); save.
    typ(&mut t, "t");
    let s = screen(&mut t);
    assert!(
        !s.contains("IAM token") && s.contains("IAM auth   [ ]"),
        "{s}"
    );
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let c = store.get("tok").unwrap().expect("saved");
    assert_eq!(
        (
            c.auth,
            c.iam,
            c.tls,
            c.user.as_deref(),
            c.password.as_deref()
        ),
        (ConnAuth::Aws, false, true, None, Some("AUTH-TOKEN"))
    );
    // Connect: TLS + the password, no credentials asked for.
    let s = screen(&mut t);
    assert!(s.contains("tok  cache-3.x"), "{s}");
    let row = s.lines().position(|l| l.contains("tok  cache-3")).unwrap();
    let first = s.lines().position(|l| l.contains("[aws]")).unwrap();
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('g'));
    for _ in 0..(row - first) {
        press(&mut t, KeyCode::Char('j'));
    }
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert_eq!(
        mocks
            .kv
            .targets
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default(),
        "rediss://cache-3.x.cache.amazonaws.com:6379 (password) nocreds",
        "{s}"
    );
    // `e`, IAM on, a user: saved as IAM, the password dropped, ` iam` shown.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('e'));
    for _ in 0..4 {
        press(&mut t, KeyCode::Tab);
    }
    typ(&mut t, "app");
    for _ in 0..3 {
        press(&mut t, KeyCode::Tab);
    }
    typ(&mut t, "t");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let c = store.get("tok").unwrap().unwrap();
    assert!(c.iam && c.password.is_none() && c.user.as_deref() == Some("app"));
    assert_eq!(c.display(), "cache-3.x.cache.amazonaws.com:6379 tls iam");
    // The row is `display()` (cut to the pane's width).
    let rows = crate::connections::entries(
        &CloudEnv::new("dev", vec![], vec![]),
        t.valkey_connections(),
    );
    assert!(
        rows.iter()
            .any(|r| r.name == "tok" && r.shown.ends_with(" tls iam"))
    );
}

/// The legacy `profile` entry is listed only when the profile sets
/// `VALKEY_URL` / `VALKEY_HOST` (an empty one is unset), under the
/// section its keys imply.
#[test]
fn the_legacy_profile_entry_appears_only_when_set() {
    use crate::connections::{ConnAuth, ConnStore, ValkeyConn};
    let mocks = Mocks::sample();
    let store = ConnStore::new(Arc::new(crate::mock::MemStore::default()));
    store
        .save(&ValkeyConn::from_url("prod", "cache-1.x:6379", ConnAuth::Aws).unwrap())
        .unwrap();
    let empty = CloudEnv::new("dev", vec![("VALKEY_URL".into(), String::new())], vec![]);
    let (mut t, _) = tab(&mocks, empty);
    t.set_conn_store(store.clone());
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("[aws]  1") && s.contains("[manual]  0"), "{s}");
    assert!(!s.contains("profile  VALKEY"), "{s}");
    let host = CloudEnv::new(
        "dev",
        vec![
            ("VALKEY_HOST".into(), "legacy.x".into()),
            ("VALKEY_USER".into(), "u".into()),
        ],
        vec![],
    );
    let (mut t, _) = tab(&mocks, host);
    t.set_conn_store(store);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("[aws]  2") && s.contains("@ profile  VALKEY_HOST"),
        "{s}"
    );
    assert!(s.contains("[manual]  0"), "{s}");
}

/// The "not configured" screens: `e` opens the profile in the Settings
/// tab (by name); in Valkey with no connection at all, `n` adds one.
#[test]
fn not_configured_e_opens_settings_and_n_adds_a_connection() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, CloudEnv::new("qa", vec![], vec![]));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("not configured") && s.contains("e  edit profile `qa` in the Settings tab"),
        "{s}"
    );
    assert!(s.contains("n  add a connection"), "{s}");
    press(&mut t, KeyCode::Char('e'));
    assert!(matches!(
        t.take_pending_action(),
        Some(TabAction::OpenTabAt { ref name, ref target }) if name == "settings" && target == "profile:qa"
    ));
    switch(&mut t, '2');
    let s = screen(&mut t);
    assert!(
        s.contains("S3: not configured") && s.contains("e  edit profile `qa`"),
        "{s}"
    );
    switch(&mut t, '1');
    press(&mut t, KeyCode::Char('n'));
    assert!(screen(&mut t).contains("add a Valkey connection"));
}

/// Plan test 6: a `?` value-search hit opens in the detail, which is a
/// vim viewer - counts, `w` `$`, `V j y` copy exactly the shown lines,
/// `Y` the whole value, `/` finds inside it; digits and `?` are the
/// detail's own while it has the keys.
#[test]
fn value_search_hits_open_in_a_vim_viewer() {
    let mocks = Mocks::sample();
    let (mut t, clip) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    press(&mut t, KeyCode::Char('?'));
    typ(&mut t, "lang\n");
    settle(&mut t);
    assert!(screen(&mut t).contains("?lang: 1 hit"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(t.focus(), Focus::Detail);
    assert!(t.claims_digit_key('7') && t.claims_help_key());
    let s = screen(&mut t);
    assert!(
        s.contains("\"lang\": \"en\"") && s.contains("read-only"),
        "{s}"
    );
    // `2j` from the top, then back up; `w` onto the key, `$` the end.
    typ(&mut t, "2jkw$");
    typ(&mut t, "Vjy");
    assert_eq!(
        *clip.lock().unwrap(),
        "  \"name\": \"Ada\",\n  \"lang\": \"en\""
    );
    typ(&mut t, "Y");
    assert_eq!(
        *clip.lock().unwrap(),
        "{\n  \"name\": \"Ada\",\n  \"lang\": \"en\"\n}"
    );
    // `i` does nothing to the value; `/` finds inside it, `v e y` a word.
    typ(&mut t, "i");
    typ(&mut t, "gg/lang\n");
    typ(&mut t, "vey");
    assert_eq!(*clip.lock().unwrap(), "lang");
    typ(&mut t, "0wye");
    assert_eq!(*clip.lock().unwrap(), "\"lang", "y + e: to the word's end");
    // `Esc` drops the search, then leaves the detail.
    press(&mut t, KeyCode::Esc);
    press(&mut t, KeyCode::Esc);
    assert_eq!(t.focus(), Focus::Middle);
}

/// The tab over `b` (any mix of mocks / `Down`) and `env`.
fn tab_over(b: Backends, env: CloudEnv) -> CloudTab {
    let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
    let clip = Arc::new(Mutex::new(String::new()));
    let mut t = CloudTab::with_parts(None, rt(), &ctx, b.clone(), Box::new(MemClip(clip)));
    t.install_for_tests(b, env);
    t
}

/// `S3_BUCKETS` / `DYNAMODB_TABLES`: the left panes list those, say
/// `(configured)`, and `ListBuckets` / `ListTables` never run; opening
/// works through the normal calls.
#[test]
fn configured_buckets_and_tables_list_without_listing() {
    let mocks = Mocks::sample();
    let env = configured_env("dev").with_overrides(
        &[],
        vec![
            ("S3_BUCKETS".into(), "s3://logs/\nassets".into()),
            ("DYNAMODB_TABLES".into(), "users, orders".into()),
        ],
    );
    let (mut t, _) = tab(&mocks, env);
    switch(&mut t, '2');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("buckets 2 (configured)"), "{s}");
    assert!(s.contains("logs") && s.contains("assets"), "{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("config.json"), "the bucket opens: {s}");
    switch(&mut t, '3');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("tables 2 (configured)"), "{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert!(screen(&mut t).contains("users  3"));
    assert!(!calls(&mocks.s3.calls).contains(&"ListBuckets".to_string()));
    assert!(!calls(&mocks.ddb.calls).contains(&"ListTables".to_string()));

    // Without them: the account-wide lists, no `(configured)`.
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    switch(&mut t, '2');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("buckets  2") && !s.contains("(configured)"),
        "{s}"
    );
    assert_eq!(calls(&mocks.s3.calls), vec!["ListBuckets".to_string()]);
}

/// A configured bucket / table that the role then may not read: the
/// error names the AWS code, the request id and the permission.
#[test]
fn a_refused_configured_resource_names_the_permission() {
    let mocks = Mocks::sample();
    let down = Arc::new(crate::mock::Down::new(
        "s3 403 GET /logs/: AccessDenied: Access Denied (request id REQ42)",
    ));
    let ddb_down = Arc::new(crate::mock::Down::new(
        "dynamodb 400 Scan: AccessDeniedException: not authorized (request id RID9)",
    ));
    let b = Backends {
        kv: mocks.kv.clone(),
        s3: down.clone(),
        ddb: ddb_down.clone(),
        lists: Default::default(),
        vault: Default::default(),
    };
    let env = configured_env("dev").with_overrides(
        &[],
        vec![
            ("S3_BUCKETS".into(), "logs".into()),
            ("DYNAMODB_TABLES".into(), "users".into()),
        ],
    );
    let mut t = tab_over(b, env);
    switch(&mut t, '2');
    settle(&mut t);
    assert!(screen(&mut t).contains("buckets 1 (configured)"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let e = t.error.clone().unwrap_or_default();
    assert_eq!(
        e,
        "s3 403 GET /logs/: AccessDenied: Access Denied (request id REQ42) - hint: the role needs s3:ListBucket on logs"
    );
    assert!(!calls(&down.calls).contains(&"ListBuckets".to_string()));
    switch(&mut t, '3');
    settle(&mut t);
    assert!(screen(&mut t).contains("tables 1 (configured)"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let e = t.error.clone().unwrap_or_default();
    assert!(
        e.starts_with("dynamodb 400 Scan: AccessDeniedException: not authorized (request id RID9)")
            && e.ends_with(" - hint: the role needs dynamodb:Scan on users"),
        "{e}"
    );
    // A refused DescribeTable did not stop the scan from being tried.
    assert_eq!(
        calls(&ddb_down.calls),
        vec!["DescribeTable".to_string(), "Scan".to_string()]
    );
    let s = screen(&mut t);
    assert!(!s.contains("mock-secret"), "{s}");
}

/// The connection form's `cache name`: disabled with a note unless the
/// section is aws with IAM auth on; then typed, saved and applied as
/// `VALKEY_CACHE`.
#[test]
fn the_connection_form_takes_a_cache_name_for_aws_iam() {
    use crate::connections::ConnStore;
    let mocks = Mocks::sample();
    let (mut t, _) = tab(
        &mocks,
        CloudEnv::new(
            "dev",
            vec![("AWS_REGION".into(), "us-east-1".into())],
            vec![],
        ),
    );
    let store = ConnStore::new(Arc::new(crate::mock::MemStore::default()));
    t.set_conn_store(store.clone());
    settle(&mut t);
    press(&mut t, KeyCode::Char('n'));
    let s = screen(&mut t);
    assert!(s.contains("cache name [manual: n/a"), "{s}");
    typ(&mut t, "prod");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "t");
    let s = screen(&mut t);
    assert!(s.contains("cache name [IAM auth only"), "aws, IAM off: {s}");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "master.prod-cache-x.use1.cache.amazonaws.com");
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "app");
    // password, timeout, (TLS skipped) IAM: on.
    for _ in 0..3 {
        press(&mut t, KeyCode::Tab);
    }
    typ(&mut t, "t");
    let s = screen(&mut t);
    assert!(
        s.contains("IAM auth   [x]") && !s.contains("IAM auth only"),
        "{s}"
    );
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "prod-cache");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let c = store.get("prod").unwrap().expect("saved");
    assert!(c.iam);
    assert_eq!(c.cache.as_deref(), Some("prod-cache"));
    let e = c.apply(&configured_env("dev")).unwrap();
    assert_eq!(e.get("VALKEY_CACHE"), Some("prod-cache"));
    // The edit form (`e`) shows it again.
    t.conn_form(Some(&c), None);
    let s = screen(&mut t);
    assert!(s.contains("cache name [prod-cache"), "{s}");
}

/// Plan test 4 (the form half): `serverless` is an `aws` + IAM toggle,
/// prefilled from the profile's `VALKEY_SERVERLESS`, stored on the row
/// and applied as `VALKEY_SERVERLESS=true`.
#[test]
fn the_connection_form_takes_serverless_for_aws_iam() {
    use crate::connections::ConnStore;
    let mocks = Mocks::sample();
    let (mut t, _) = tab(
        &mocks,
        CloudEnv::new(
            "dev",
            vec![
                ("AWS_REGION".into(), "us-east-1".into()),
                ("VALKEY_SERVERLESS".into(), "true".into()),
            ],
            vec![],
        ),
    );
    let store = ConnStore::new(Arc::new(crate::mock::MemStore::default()));
    t.set_conn_store(store.clone());
    settle(&mut t);
    press(&mut t, KeyCode::Char('n'));
    let s = screen(&mut t);
    assert!(s.contains("serverless [x] manual: n/a"), "prefilled: {s}");
    typ(&mut t, "sls");
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Right);
    let s = screen(&mut t);
    assert!(
        s.contains("serverless [x] IAM auth only"),
        "aws, IAM off: {s}"
    );
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "my-cache-x1.serverless.use1.cache.amazonaws.com");
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "app");
    // password, timeout, (TLS skipped) IAM: on; cache name; serverless.
    for _ in 0..3 {
        press(&mut t, KeyCode::Tab);
    }
    press(&mut t, KeyCode::Char('y'));
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    let s = screen(&mut t);
    assert!(
        s.contains("serverless [x]") && !s.contains("serverless [x] IAM"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('n'));
    assert!(screen(&mut t).contains("serverless [ ]"));
    press(&mut t, KeyCode::Char('y'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let c = store.get("sls").unwrap().expect("saved");
    assert!(c.iam && c.serverless, "{c:?}");
    assert!(c.display().ends_with(" serverless"));
    let e = c.apply(&configured_env("dev")).unwrap();
    assert_eq!(e.get("VALKEY_SERVERLESS"), Some("true"));
    t.conn_form(Some(&c), None);
    assert!(screen(&mut t).contains("serverless [x]"));
}

/// Plan test 2 (the tab half): `Q` on a table with indexes opens the
/// query form; a GSI query with a sort condition, a filter, a limit and
/// desc reaches the mock as `IndexName` / `ScanIndexForward` / `Limit`;
/// `n` sends `ExclusiveStartKey`; `s` exports the query's items; `Esc`
/// goes back to the scan.
#[test]
fn query_form_runs_pages_exports_and_esc_restores_the_scan() {
    let dir = std::env::temp_dir().join(format!("kludge-cloud-query-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mocks = Mocks::typed();
    let (mut t, _) = tab_in(&mocks, configured_env("dev"), dir.clone());
    switch(&mut t, '3');
    settle(&mut t);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("orders  250") && s.contains("250/250 scanned  scan"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('Q'));
    let s = screen_at(&mut t, 120, 40);
    assert!(
        s.contains("query orders")
            && s.contains("[table]")
            && s.contains("by-status")
            && s.contains("by-customer-total")
            && s.contains("customer =")
            && s.contains("between"),
        "{s}"
    );
    // index: by-status (a GSI: no consistent read).
    press(&mut t, KeyCode::Up);
    press(&mut t, KeyCode::Right);
    press(&mut t, KeyCode::Down);
    typ(&mut t, "open");
    press(&mut t, KeyCode::Down);
    for _ in 0..5 {
        press(&mut t, KeyCode::Right);
    }
    press(&mut t, KeyCode::Down);
    typ(&mut t, "1100");
    // `and` is closed (not between): the next field is the filter.
    press(&mut t, KeyCode::Down);
    typ(&mut t, "total > 10");
    press(&mut t, KeyCode::Down);
    for _ in 0..3 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "50");
    press(&mut t, KeyCode::Down);
    press(&mut t, KeyCode::Right);
    let s = screen_at(&mut t, 120, 40);
    assert!(
        s.contains("status =") && s.contains("global index: eventual only") && s.contains("[desc]"),
        "{s}"
    );
    assert!(t.captures_input(), "the form has the keys");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("orders (query)  50 of ?"), "{s}");
    assert!(
        s.contains("50/50 scanned  n more  query by-sta"),
        "the footer: {s}"
    );
    assert!(
        t.status_text().contains(
            "query by-status: status = \"open\" and created >= 1100 | filter total > 10 | desc"
        ),
        "{}",
        t.status_text()
    );
    assert!(s.contains("customer=c2  created=1248"), "newest first: {s}");
    let body = mocks.ddb.bodies().last().cloned().unwrap();
    assert_eq!(
        body,
        json!({
            "TableName": "orders",
            "IndexName": "by-status",
            "Limit": 50,
            "ScanIndexForward": false,
            "KeyConditionExpression": "#k0 = :k0 AND #k1 >= :k1",
            "FilterExpression": "#n0 > :v0",
            "ExpressionAttributeNames": {"#k0": "status", "#k1": "created", "#n0": "total"},
            "ExpressionAttributeValues": {":k0": {"S": "open"}, ":k1": {"N": "1100"}, ":v0": {"N": "10"}},
        })
    );
    // `n`: the next page from LastEvaluatedKey (table + index keys).
    press(&mut t, KeyCode::Char('n'));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("orders (query)  75"), "{s}");
    assert!(s.contains("75/75 scanned  query"), "{s}");
    let body = mocks.ddb.bodies().last().cloned().unwrap();
    assert_eq!(
        body["ExclusiveStartKey"],
        json!({"customer": {"S": "c2"}, "created": {"N": "1150"}, "status": {"S": "open"}})
    );
    assert_eq!(
        (&body["IndexName"], &body["Limit"]),
        (&json!("by-status"), &json!(50))
    );
    // `s`: the export runs the same query, paginated.
    press(&mut t, KeyCode::Char('s'));
    assert!(screen(&mut t).contains("export items of orders (query)"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let out = std::fs::read_to_string(dir.join("orders.jsonl")).unwrap();
    assert_eq!(out.lines().count(), 75);
    assert!(out.lines().all(|l| l.contains("\"open\"")), "{out}");
    let last = mocks.ddb.bodies().last().cloned().unwrap();
    assert_eq!(last["KeyConditionExpression"], "#k0 = :k0 AND #k1 >= :k1");
    assert!(last.get("ExclusiveStartKey").is_none(), "from the start");
    // `Q` again: the last form, as typed.
    press(&mut t, KeyCode::Char('Q'));
    assert!(screen_at(&mut t, 120, 40).contains("total > 10"));
    press(&mut t, KeyCode::Esc);
    // `Esc`: back to the scan.
    press(&mut t, KeyCode::Esc);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("orders  250") && !s.contains("(query)"), "{s}");
    assert!(t.status_text().contains("query cleared: the scan"));
    assert_eq!(calls(&mocks.ddb.calls).last().unwrap(), "Scan orders");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 3: `/` with a condition expression scans with a
/// `FilterExpression`; plain text filters the loaded items and the
/// status says it is not an expression; `Esc` twice: the text, then the
/// expression.
#[test]
fn slash_expressions_filter_the_scan_and_plain_text_stays_local() {
    let mocks = Mocks::typed();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    switch(&mut t, '3');
    settle(&mut t);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    typ(&mut t, "/status = \"shipped\" AND total >= 200\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("orders (filter)  25"), "{s}");
    assert!(s.contains("25/250 scanned  filter status = "), "{s}");
    assert!(
        t.status_text()
            .contains("filter expression (scan): #n0 = :v0 AND #n1 >= :v1"),
        "{}",
        t.status_text()
    );
    assert!(calls(&mocks.ddb.calls).contains(&"Scan orders #n0 = :v0 AND #n1 >= :v1".to_string()));
    let body = mocks.ddb.bodies().last().cloned().unwrap();
    assert_eq!(
        (
            &body["FilterExpression"],
            &body["ExpressionAttributeNames"],
            &body["ExpressionAttributeValues"]
        ),
        (
            &json!("#n0 = :v0 AND #n1 >= :v1"),
            &json!({"#n0": "status", "#n1": "total"}),
            &json!({":v0": {"S": "shipped"}, ":v1": {"N": "200"}})
        )
    );
    let scans = calls(&mocks.ddb.calls).len();
    // Plain text: the loaded items, no request.
    typ(&mut t, "/1249\n");
    let s = screen(&mut t);
    assert!(
        s.contains("created=1249") && !s.contains("created=1247"),
        "{s}"
    );
    assert!(
        t.status_text()
            .contains("plain-text filter of the loaded items (not an expression: col 5"),
        "{}",
        t.status_text()
    );
    assert_eq!(calls(&mocks.ddb.calls).len(), scans, "no request");
    press(&mut t, KeyCode::Esc);
    assert!(screen(&mut t).contains("orders (filter)  25"));
    press(&mut t, KeyCode::Esc);
    settle(&mut t);
    assert!(screen(&mut t).contains("orders  250"));
    assert!(t.status_text().contains("filter cleared: the scan"));
    assert_eq!(calls(&mocks.ddb.calls).last().unwrap(), "Scan orders");
}

/// Plan test 5: the typed views against the loopback fake Valkey
/// (`RealValkey` end to end): badges and TTL in the key list, a zset /
/// list / set paged by 200 with `m`, a stream newest first, a string,
/// JSON pretty, a hash as `field | value` with `.` filtering the fields
/// and `Enter` opening a value full size; `MEMORY USAGE` refused and
/// skipped.
#[test]
fn typed_values_against_a_fake_valkey() {
    use crate::valkey::{RealValkey, fake};
    let (port, log) = rt().block_on(fake::serve(fake::sample()));
    let mocks = Mocks::sample();
    let b = Backends {
        kv: Arc::new(RealValkey::default()),
        ..mocks.backends()
    };
    let env = CloudEnv::new(
        "dev",
        vec![("VALKEY_URL".into(), format!("redis://127.0.0.1:{port}"))],
        vec![],
    );
    let mut t = tab_over(b, env);
    settle(&mut t);
    let s = screen(&mut t);
    for row in [
        "zset board  ttl 300s",
        "strm events  no ttl",
        "str  plain  ttl 120s",
        "hash profile:1  no ttl",
        "list queue  no ttl",
        "set  tags  no ttl",
        "str  user:1  no ttl",
    ] {
        assert!(s.contains(row), "{row}:\n{s}");
    }
    let sent = |c: &str| log.lock().unwrap().iter().any(|l| l == c);
    // zset: score | member, 200 at a time.
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("zset  ttl 300s  listpack  450 members")
            && s.contains("score | member")
            && s.contains("0     | p000")
            && s.contains("200 of 450 (m more)"),
        "{s}"
    );
    assert!(sent("MEMORY USAGE board"), "asked, refused, skipped");
    press(&mut t, KeyCode::Char('m'));
    settle(&mut t);
    assert!(screen(&mut t).contains("400 of 450 (m more)"));
    press(&mut t, KeyCode::Char('m'));
    settle(&mut t);
    press(&mut t, KeyCode::Char('G'));
    let s = screen(&mut t);
    assert!(
        s.contains("450 of 450") && !s.contains("(m more)") && s.contains("449   | p449"),
        "{s}"
    );
    assert!(sent("ZRANGE board 400 599 WITHSCORES"));
    // stream: newest first.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("stream  no ttl  stream  3 entries")
            && s.contains(r#"1700000000002-0 | {"type":"logout","user":"ada"}"#),
        "{s}"
    );
    assert!(sent("XREVRANGE events + - COUNT 100"));
    // string, as stored.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("string  ttl 120s  embstr  9 bytes") && s.contains("just text"),
        "{s}"
    );
    // hash: field | value; `.` filters the fields; Enter opens a value.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("field | value")
            && s.contains("name  | Ada")
            && s.contains(r#"prefs | {"theme":"dark","size":12}"#)
            && s.contains("note  | nnnn")
            && !s.contains(
                "nnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnn"
            ),
        "{s}"
    );
    typ(&mut t, ".ro\n");
    let s = screen(&mut t);
    assert!(
        s.contains("role  | admin") && !s.contains("name  | Ada") && s.contains(".ro 1/4"),
        "{s}"
    );
    assert_eq!(t.focus(), Focus::Detail);
    press(&mut t, KeyCode::Esc);
    assert!(screen(&mut t).contains("name  | Ada"), "the filter cleared");
    typ(&mut t, "jjjj\n");
    let s = screen(&mut t);
    assert!(
        s.contains("\"theme\": \"dark\"") && s.contains("field prefs (Esc table)"),
        "{s}"
    );
    press(&mut t, KeyCode::Esc);
    let s = screen(&mut t);
    assert!(s.contains("prefs | {") && t.focus() == Focus::Detail, "{s}");
    // list: index | value, paged.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("index | value") && s.contains("0     | job-000") && s.contains("200 of 450"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('m'));
    settle(&mut t);
    assert!(screen(&mut t).contains("400 of 450 (m more)"));
    assert!(sent("LRANGE queue 200 399"));
    // set: SSCAN pages.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("set  no ttl  listpack  450 members") && s.contains("200 of 450 (m more)"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('m'));
    settle(&mut t);
    assert!(screen(&mut t).contains("400 of 450"));
    assert!(sent("SSCAN tags 200 COUNT 200"));
    // a JSON string, pretty.
    press(&mut t, KeyCode::Char('['));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("\"name\": \"Ada\"") && s.contains("\"tags\": ["),
        "{s}"
    );
}

/// A frame of a 10,000-field hash's typed view, and a 10-clause filter
/// parse, timed. Run with `CARGO_TARGET_DIR=target/probe cargo test
/// --release -p kludge-tab-cloud -- --ignored --nocapture measure_`.
#[test]
#[ignore]
fn measure_hash_view_and_filter_parse() {
    use crate::valkey::{Shape, Typed};
    let typed = Typed {
        key: "big".into(),
        kind: "hash".into(),
        ttl: -1,
        encoding: Some("hashtable".into()),
        memory: None,
        len: Some(10_000),
        shape: Shape::Hash(
            (0..10_000)
                .map(|i| {
                    (
                        format!("field:{i:05}"),
                        format!("{{\"n\":{i},\"tag\":\"x\"}}"),
                    )
                })
                .collect(),
        ),
        next: None,
    };
    let t0 = Instant::now();
    let table = crate::detail::KvTable::from_typed(&typed).unwrap();
    let doc = table.doc();
    let layout = t0.elapsed();
    let mut d = crate::detail::Detail::with_doc("big", None, doc).with_table(table);
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let n = 200;
    let t0 = Instant::now();
    for i in 0..n {
        d.view.cursor = (i * 37) % 10_000;
        term.draw(|f| d.render(f, f.area(), true)).unwrap();
    }
    let frame = t0.elapsed() / n as u32;
    let src = "a = 1 AND b <> \"x\" AND c < 3 AND d <= 4 AND e > 5 AND f >= 6 \
               AND g BETWEEN 1 AND 9 AND h IN (\"a\", \"b\") AND begins_with(i, \"p\") \
               AND contains(j.k[0], \"q\")";
    let m = 10_000;
    let t0 = Instant::now();
    for _ in 0..m {
        std::hint::black_box(crate::filter_expr::compile(std::hint::black_box(src)).unwrap());
    }
    let parse = t0.elapsed() / m;
    eprintln!(
        "hash 10k fields: layout {layout:?}, frame {frame:?} (built {} rows); filter 10 clauses: {parse:?} per compile",
        d.view.built.get()
    );
}

/// The Adapt view (plan `cloud-adapt-view.md` tests 3 and 4, the probes).
mod adapt;

/// The Valkey namespace tree (plan `cloud-adapt-view.md` revision 2).
mod tree;

/// Badges per screenful and the debounced detail.
mod pipeline;

/// The server-wide `CloudHub` shared by two sessions.
mod hub;

/// The Vault view against the fake Vault on loopback.
mod vault;
