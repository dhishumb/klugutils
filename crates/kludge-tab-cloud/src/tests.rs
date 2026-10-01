//! Tab-level tests over the mocks (plan tests 5 and 6, the windowing
//! check) and the measurement probes. No network: every backend is a
//! mock, and a mock-free tab never has credentials to call out with.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_tab_api::{SessionCtx, Tab};
use ratatui::{Terminal, backend::TestBackend};

use super::*;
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

fn press(t: &mut CloudTab, code: KeyCode) {
    t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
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
    assert!(
        s.contains("profile:dev") && s.contains("region:us-east-1") && s.contains("read-only"),
        "{s}"
    );
    // Valkey via VALKEY_URL needs no credentials: none were fetched.
    assert!(s.contains("creds:static"), "{s}");
    // Sorted: leaderboard first. A zset's members with scores.
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("leaderboard (zset, ttl 90s)") && s.contains("42  ada"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('h'));
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("profile:1 (hash, no ttl)") && s.contains("role = admin"),
        "{s}"
    );

    // S3: buckets -> logs -> 2024/ -> back up -> an object.
    press(&mut t, KeyCode::Char('2'));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("buckets  2") && s.contains("assets") && s.contains("logs"),
        "{s}"
    );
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
    assert!(s.contains("type: application/json"), "{s}");
    assert!(
        t.status_text().contains("creds:static"),
        "{}",
        t.status_text()
    );

    // DynamoDB: tables -> users -> an item.
    press(&mut t, KeyCode::Char(']'));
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
    // Back twice: the detail, then the table list.
    press(&mut t, KeyCode::Char('h'));
    press(&mut t, KeyCode::Char('h'));
    settle(&mut t);
    assert!(screen(&mut t).contains("tables  2"));
    // `[` wraps round.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.active_view(), ViewId::Dynamo);
    let ctx = t.chat_context().unwrap();
    assert!(
        ctx.summary.contains("DynamoDB: 2 tables"),
        "{}",
        ctx.summary
    );
}

/// Plan test 5: without credentials every view says what to set, and no
/// backend is called.
#[test]
fn not_configured_names_the_keys() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, CloudEnv::new("bare", vec![], vec![]));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("Valkey: not configured") && s.contains("VALKEY_URL=redis://"),
        "{s}"
    );
    assert!(s.contains("creds:not configured"), "{s}");
    press(&mut t, KeyCode::Char('2'));
    settle(&mut t);
    let s = screen(&mut t);
    for k in [
        "S3: not configured",
        "AWS_REGION",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "CLOUD_LOGIN_CMD",
        "CLOUD_USER",
        "CLOUD_PASSWORD",
        "CLOUD_ROLE",
        "CLOUD_ACCOUNT",
        "S3_ENDPOINT",
    ] {
        assert!(s.contains(k), "{k}:\n{s}");
    }
    assert!(
        s.contains("missing: AWS_REGION, AWS_ACCESS_KEY_ID or CLOUD_LOGIN_CMD"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('3'));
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
    press(&mut t, KeyCode::Char('2'));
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
    press(&mut t, KeyCode::Char('3'));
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
    press(&mut t, KeyCode::Char('3'));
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
    // `/` on Valkey is the server-side MATCH.
    press(&mut t, KeyCode::Char('/'));
    assert!(t.captures_input());
    assert!(screen(&mut t).contains("SCAN MATCH pattern"));
    typ(&mut t, "user\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("keys  match *user*  2") && !s.contains("leaderboard"),
        "{s}"
    );
    assert!(calls(&mocks.kv.calls).contains(&"SCAN 0 *user*".to_string()));
    // `y` on the list copies the key; in the detail the value.
    press(&mut t, KeyCode::Char('y'));
    assert_eq!(*clip.lock().unwrap(), "user:1");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    press(&mut t, KeyCode::Char('y'));
    assert!(clip.lock().unwrap().contains("\"name\": \"Ada\""));
    press(&mut t, KeyCode::Esc);
    // Esc on the list clears the pattern.
    press(&mut t, KeyCode::Esc);
    settle(&mut t);
    assert!(screen(&mut t).contains("keys  match *  6"));

    press(&mut t, KeyCode::Char('2'));
    settle(&mut t);
    typ(&mut t, "j\n");
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("s3://logs/  2+ (m more)"), "{s}");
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
    assert!(t.claims_digit_key('1') && t.claims_digit_key('3'));
    assert!(!t.claims_digit_key('4'));
    press(&mut t, KeyCode::Char('/'));
    assert!(!t.claims_digit_key('2'), "a popup captures input instead");
    typ(&mut t, "2");
    assert_eq!(t.active_view(), ViewId::Valkey, "typed into the filter");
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
    press(&mut t, KeyCode::Char('2'));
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
