//! The Lambda view over `MockLambda` (plan `cloud-lambda-view.md`): the
//! three panes, the environment masked / revealed and masked again once
//! left, the logs fetched, searched and re-fetched, `LAMBDA_FUNCTIONS`
//! bypassing the list, a refused `GetPolicy` / logs as a section note,
//! the export masked, `5` selecting the view (Adapt still `A` only), the
//! `?` tables listing every new key, ASCII everywhere; and the probes
//! (`#[ignore]`).

use super::*;
use crate::mock::{LAMBDA_FN, LAMBDA_IMAGE_FN, LAMBDA_SECRET, MockLambda, lambda_env};
use crate::views::lambda::Section;

fn mocks_with(l: MockLambda) -> Mocks {
    Mocks {
        lambda: Arc::new(l),
        ..Mocks::sample()
    }
}

/// A tab on the Lambda view over `mocks`, listed.
fn lambda_tab(mocks: &Mocks, env: CloudEnv) -> (CloudTab, Arc<Mutex<String>>) {
    let (mut t, clip) = tab(mocks, env);
    switch(&mut t, '5');
    settle(&mut t);
    (t, clip)
}

/// Down the sorted list (`nightly-report`, `orders-api`, `thumbnailer`)
/// to `name`, opened.
fn open_fn(t: &mut CloudTab, name: &str) {
    press(t, KeyCode::Char('g'));
    let i = t
        .lambda_view()
        .functions()
        .iter()
        .position(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} not listed"));
    for _ in 0..i {
        press(t, KeyCode::Char('j'));
    }
    press(t, KeyCode::Enter);
    settle(t);
    assert_eq!(t.focus(), Focus::Middle);
}

/// The section `s` in the detail (from the middle), focused.
fn to_section(t: &mut CloudTab, s: Section) {
    if t.focus() == Focus::Detail {
        press(t, KeyCode::Char('['));
    }
    press(t, KeyCode::Char('g'));
    let i = Section::ALL.iter().position(|x| *x == s).unwrap();
    for _ in 0..i {
        press(t, KeyCode::Char('j'));
    }
    assert_eq!(t.lambda_view().shown(), Some(s), "j shows the section");
    press(t, KeyCode::Enter);
    assert_eq!(t.focus(), Focus::Detail);
}

fn count(calls: &[String], prefix: &str) -> usize {
    calls.iter().filter(|c| c.starts_with(prefix)).count()
}

/// Plan test: the three panes with a mock - the list (name, runtime,
/// memory, timeout, last modified), opening runs the five reads at once
/// and every section fills in, Config shows JSON with the environment
/// masked and the code location's presigned query hidden.
#[test]
fn the_three_panes_render_from_the_mock() {
    let mocks = Mocks::sample();
    let (mut t, _) = lambda_tab(&mocks, lambda_env("dev", &[]));
    assert_eq!(t.active_view(), ViewId::Lambda);
    assert_eq!(mocks.lambda.calls(), vec!["ListFunctions -"]);
    let s = screen(&mut t);
    let strip = s.lines().next().unwrap();
    assert!(
        strip.contains(" 5 Lambda ") && strip.contains(" 4 Vault ") && !strip.contains("Adapt"),
        "{strip}"
    );
    assert!(s.contains("functions 3"), "{s}");
    let row = s.lines().find(|l| l.contains("orders-api")).unwrap();
    assert!(
        row.contains("python3.12") && row.contains("256MB") && row.contains("30s"),
        "{row}"
    );
    assert!(row.contains("2026-09-30"), "{row}");
    assert!(s.contains("thumbnailer") && s.contains("image"), "{s}");
    assert!(s.contains("Enter opens one"), "{s}");
    assert_eq!(t.focus(), Focus::Left);

    open_fn(&mut t, LAMBDA_FN);
    let calls = mocks.lambda.calls();
    for op in [
        "GetFunction orders-api",
        "ListVersionsByFunction orders-api -",
        "ListAliases orders-api -",
        "GetPolicy orders-api",
        "FilterLogEvents /aws/lambda/orders-api -",
    ] {
        assert!(calls.iter().any(|c| c == op), "{op}: {calls:?}");
    }
    let s = screen(&mut t);
    for row in [
        "Config",
        "Environment  3",
        "Tags  2",
        "Versions  3",
        "Aliases  1",
        "Policy",
        "Logs  200",
    ] {
        assert!(s.contains(row), "{row}:\n{s}");
    }
    assert!(s.contains("* orders-api"), "the open one marked: {s}");
    assert!(s.contains("config orders-api"), "{s}");
    let text = t.lambda_view().base.detail.as_ref().unwrap().shown_text();
    assert!(text.contains("\"DB_PASSWORD\": \"********\""), "{text}");
    assert!(text.contains("presigned query hidden"), "{text}");
    assert!(
        !text.contains(LAMBDA_SECRET) && !text.contains("presigned-token-do-not-show"),
        "{text}"
    );
    // j walks the sections; each shows at once.
    for (s, want) in [
        (Section::Tags, "\"team\": \"orders\""),
        (Section::Versions, "\"Version\": \"2\""),
        (Section::Aliases, "\"Name\": \"live\""),
        (Section::Policy, "apigateway.amazonaws.com"),
        (Section::Logs, "request 299 handled"),
    ] {
        to_section(&mut t, s);
        let text = t.lambda_view().base.detail.as_ref().unwrap().shown_text();
        assert!(text.contains(want), "{s:?}: {text}");
        assert!(!text.contains(LAMBDA_SECRET), "{s:?} masked: {text}");
    }
    // No write, no invoke.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('D'));
    assert!(t.status_text().contains("read-only"), "{}", t.status_text());
    press(&mut t, KeyCode::Char('P'));
    assert!(t.status_text().contains("read-only"), "{}", t.status_text());
    // The chat context names, never values.
    let ctx = t.chat_context().unwrap().summary;
    assert!(
        ctx.contains("Lambda view") && ctx.contains("orders-api") && !ctx.contains(LAMBDA_SECRET),
        "{ctx}"
    );
}

/// Plan test: the environment masked, `v` reveals exactly its row, `yy`
/// copies only a revealed value, `Y` is refused while anything is
/// masked, `V` reveals all; leaving the detail or the view masks again.
#[test]
fn the_environment_is_masked_until_revealed() {
    let mocks = Mocks::sample();
    let (mut t, clip) = lambda_tab(&mocks, lambda_env("dev", &[]));
    open_fn(&mut t, LAMBDA_FN);
    to_section(&mut t, Section::Environment);
    let s = screen(&mut t);
    assert!(
        s.contains("(masked) env orders-api") && s.contains("DB_PASSWORD | ********"),
        "{s}"
    );
    assert!(!s.contains(LAMBDA_SECRET), "{s}");
    assert_eq!(t.help_here().title, "Here: Lambda environment");
    // The cursor starts on DB_HOST; down to DB_PASSWORD.
    press(&mut t, KeyCode::Char('j'));
    typ(&mut t, "yy");
    assert!(t.status_text().contains("is masked"), "{}", t.status_text());
    assert_eq!(*clip.lock().unwrap(), "", "nothing copied");
    press(&mut t, KeyCode::Char('v'));
    let s = screen(&mut t);
    let rows: Vec<&str> = s.lines().filter(|l| l.contains(LAMBDA_SECRET)).collect();
    assert!(
        rows.len() == 1 && rows[0].contains("DB_PASSWORD | "),
        "exactly the revealed row:\n{s}"
    );
    assert!(s.contains("(1 of 3 revealed) env"), "{s}");
    typ(&mut t, "yy");
    assert_eq!(*clip.lock().unwrap(), LAMBDA_SECRET);
    assert!(
        t.status_text().contains("the real value of `DB_PASSWORD`"),
        "{}",
        t.status_text()
    );
    press(&mut t, KeyCode::Char('Y'));
    assert!(
        t.status_text().contains("V reveals every row"),
        "{}",
        t.status_text()
    );
    press(&mut t, KeyCode::Char('V'));
    assert!(screen(&mut t).contains("(revealed) env"));
    press(&mut t, KeyCode::Char('Y'));
    assert!(clip.lock().unwrap().contains("\"LOG_LEVEL\": \"info\""));
    // Left (h at column 0): masked again.
    press(&mut t, KeyCode::Char('0'));
    press(&mut t, KeyCode::Char('h'));
    assert_eq!(t.focus(), Focus::Middle);
    let s = screen(&mut t);
    assert!(!s.contains(LAMBDA_SECRET), "masked once left:\n{s}");
    // Revealed, then another view: masked on return.
    press(&mut t, KeyCode::Enter);
    press(&mut t, KeyCode::Char('V'));
    assert!(screen(&mut t).contains(LAMBDA_SECRET));
    press(&mut t, KeyCode::Char('['));
    switch(&mut t, '2');
    switch(&mut t, '5');
    settle(&mut t);
    assert!(!screen(&mut t).contains(LAMBDA_SECRET));
}

/// Plan test: the logs fetched (the last `[cloud] lambda_log_lines`),
/// searched with the viewer's `/`, and `R` fetches them again.
#[test]
fn logs_are_fetched_searched_and_re_fetched() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, lambda_env("dev", &[]));
    t.set_lambda_log_lines(120);
    switch(&mut t, '5');
    settle(&mut t);
    open_fn(&mut t, LAMBDA_FN);
    to_section(&mut t, Section::Logs);
    let s = screen(&mut t);
    assert!(s.contains("120 lines, last 5m"), "{s}");
    assert_eq!(
        t.lambda_view().base.detail.as_ref().unwrap().title,
        "logs /aws/lambda/orders-api"
    );
    assert_eq!(t.help_here().title, "Here: Lambda logs");
    let d = t.lambda_view().base.detail.as_ref().unwrap();
    assert_eq!(d.doc().lines(), 120);
    assert!(d.shown_text().starts_with("20"), "a timestamp first");
    assert!(d.shown_text().contains("request 180 handled"));
    typ(&mut t, "/request 250\n");
    let cur = t.lambda_view().base.detail.as_ref().unwrap().view.cursor;
    assert_eq!(cur, 250 - 180, "on the hit");
    let before = count(&mocks.lambda.calls(), "FilterLogEvents");
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert_eq!(count(&mocks.lambda.calls(), "FilterLogEvents"), before + 1);
    assert_eq!(
        count(&mocks.lambda.calls(), "GetFunction"),
        1,
        "R in Logs reads the logs only"
    );
    assert!(screen(&mut t).contains("120 lines"));
    // A quiet function's tail widens; an image without a log group says so.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    open_fn(&mut t, crate::mock::LAMBDA_QUIET_FN);
    to_section(&mut t, Section::Logs);
    assert!(screen(&mut t).contains("50 lines, last 7d"));
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    open_fn(&mut t, LAMBDA_IMAGE_FN);
    let s = screen(&mut t);
    assert!(s.contains("Logs  -") && s.contains("Policy  none"), "{s}");
    to_section(&mut t, Section::Logs);
    assert!(
        screen(&mut t).contains("no log group /aws/lambda/thumbnailer"),
        "{}",
        screen(&mut t)
    );
}

/// Plan test: `LAMBDA_FUNCTIONS` lists without `ListFunctions`; opening
/// one fills its row in.
#[test]
fn lambda_functions_bypass_the_list() {
    let mocks = Mocks::sample();
    let env = lambda_env("scoped", &[("LAMBDA_FUNCTIONS", "orders-api, thumbnailer")]);
    let (mut t, _) = lambda_tab(&mocks, env);
    assert_eq!(count(&mocks.lambda.calls(), "ListFunctions"), 0);
    let s = screen(&mut t);
    assert!(s.contains("functions 2 (configured)"), "{s}");
    assert!(
        s.contains("orders-api") && s.contains("(configured)"),
        "{s}"
    );
    open_fn(&mut t, LAMBDA_FN);
    let s = screen(&mut t);
    let row = s.lines().find(|l| l.contains("* orders-api")).unwrap();
    assert!(row.contains("python3.12") && row.contains("256MB"), "{row}");
    // `R` on the list: still no ListFunctions.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert_eq!(count(&mocks.lambda.calls(), "ListFunctions"), 0);
}

/// Plan test: a refused `GetPolicy` and refused logs are section notes
/// naming the permission - the other sections still fill; a refused
/// `ListFunctions` names `LAMBDA_FUNCTIONS`.
#[test]
fn a_refused_policy_and_logs_show_the_note() {
    let mocks = mocks_with(MockLambda {
        deny: vec!["GetPolicy", "FilterLogEvents"],
        ..MockLambda::sample()
    });
    let (mut t, _) = lambda_tab(&mocks, lambda_env("dev", &[]));
    open_fn(&mut t, LAMBDA_FN);
    let s = screen(&mut t);
    assert!(
        s.contains("Policy  -") && s.contains("Logs  -") && s.contains("Versions  3"),
        "{s}"
    );
    to_section(&mut t, Section::Policy);
    let text = t.lambda_view().base.detail.as_ref().unwrap().shown_text();
    assert!(
        text.starts_with("not permitted: the role needs lambda:GetPolicy on orders-api"),
        "{text}"
    );
    to_section(&mut t, Section::Logs);
    let text = t.lambda_view().base.detail.as_ref().unwrap().shown_text();
    assert!(
        text.starts_with(
            "not permitted: the role needs logs:FilterLogEvents on /aws/lambda/orders-api"
        ),
        "{text}"
    );
    screen(&mut t);

    let denied = mocks_with(MockLambda {
        deny: vec!["ListFunctions"],
        ..MockLambda::sample()
    });
    let (mut t, _) = lambda_tab(&denied, lambda_env("dev", &[]));
    let s = screen(&mut t);
    assert!(
        t.status_text().contains("LAMBDA_FUNCTIONS") && s.contains("list failed: R"),
        "{}\n{s}",
        t.status_text()
    );
}

/// Plan test: `s` exports the section as shown - the environment masked
/// unless revealed (in the detail, row by row), the config masked, the
/// function list from the left.
#[test]
fn the_export_is_masked() {
    let dir = std::env::temp_dir().join(format!("kludge-lambda-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mocks = Mocks::sample();
    let (mut t, _) = tab_in(&mocks, lambda_env("dev", &[]), dir.clone());
    switch(&mut t, '5');
    settle(&mut t);
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
    open_fn(&mut t, LAMBDA_FN);
    // Config from the middle.
    press(&mut t, KeyCode::Char('s'));
    assert!(screen(&mut t).contains("orders-api-config.json"));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let cfg = read("orders-api-config.json");
    assert!(cfg.contains("\"DB_PASSWORD\": \"********\""), "{cfg}");
    assert!(
        !cfg.contains(LAMBDA_SECRET) && !cfg.contains("presigned-token"),
        "{cfg}"
    );
    // The environment, masked.
    to_section(&mut t, Section::Environment);
    press(&mut t, KeyCode::Char('s'));
    let s = screen(&mut t);
    assert!(s.contains("masked values stay masked"), "{s}");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let env = read("orders-api-env.json");
    assert!(env.contains("\"DB_PASSWORD\": \"********\""), "{env}");
    assert!(!env.contains(LAMBDA_SECRET), "{env}");
    // DB_PASSWORD revealed: that row real, the others masked.
    std::fs::remove_file(dir.join("orders-api-env.json")).unwrap();
    press(&mut t, KeyCode::Char('j'));
    press(&mut t, KeyCode::Char('v'));
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let env = read("orders-api-env.json");
    assert!(env.contains(LAMBDA_SECRET), "{env}");
    assert!(env.contains("\"DB_HOST\": \"********\""), "{env}");
    // The list from the left.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let list = read("lambda-functions.json");
    assert!(list.contains("\"runtime\": \"python3.12\""), "{list}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test: `5` selects the view (claimed); `6` is not the tab's;
/// Adapt still has no digit; `?` lists every new key in its tables.
#[test]
fn five_selects_the_view_and_help_lists_every_new_key() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, lambda_env("dev", &[]));
    assert!(t.claims_digit_key('5') && !t.claims_digit_key('6'));
    switch(&mut t, '5');
    assert_eq!(t.active_view(), ViewId::Lambda);
    settle(&mut t);
    assert_eq!(t.help_here().title, "Here: Lambda functions");
    open_fn(&mut t, LAMBDA_FN);
    assert_eq!(t.help_here().title, "Here: Lambda sections");
    to_section(&mut t, Section::Config);
    assert_eq!(t.help_here().title, "Here: Lambda detail");
    press(&mut t, KeyCode::Char('A'));
    assert_eq!(
        t.active_view(),
        ViewId::Lambda,
        "A opens Adapt from Valkey keys only"
    );

    let mut all = String::new();
    for s in t.help_sections() {
        for (k, d) in s.bindings {
            all.push_str(&format!("{k} {d}\n"));
        }
    }
    for rows in [
        CLOUD_LAMBDA_LEFT_HERE,
        CLOUD_LAMBDA_SECTIONS_HERE,
        CLOUD_LAMBDA_ENV_HERE,
        CLOUD_LAMBDA_LOGS_HERE,
        CLOUD_LAMBDA_DETAIL_HERE,
    ] {
        for (k, _, d) in rows {
            all.push_str(&format!("{k} {d}\n"));
        }
    }
    for want in [
        "1 / 2 / 3 / 4 / 5",
        "5 The Lambda view",
        "Enter / l (functions)",
        "/ (functions)",
        "j / k (sections)",
        "v / V (environment)",
        "yy (environment)",
        "/ ? n N (logs)",
        "LAMBDA_FUNCTIONS",
        "1 - 5 Valkey / S3 / DynamoDB / Vault / Lambda",
        "v Reveal / mask the value under the cursor",
        "V Reveal / mask every value of the environment",
        "Y Copy every key and value",
        "R Read the last log lines again",
        "R Read every section of the function again",
        "R List the functions again",
        "s Export the environment as JSON: masked values stay masked",
    ] {
        assert!(all.contains(want), "`{want}` missing from the ? modal");
    }
}

/// Every Lambda state on screen is ASCII and shows no secret while
/// masked (`screen_at` checks both), at two sizes, full size too.
#[test]
fn every_lambda_state_is_ascii() {
    let mocks = mocks_with(MockLambda {
        deny: vec!["GetPolicy"],
        ..MockLambda::sample()
    });
    let (mut t, _) = tab(&mocks, lambda_env("dev", &[]));
    switch(&mut t, '5');
    for (w, h) in [(120, 30), (80, 24), (60, 16)] {
        screen_at(&mut t, w, h);
    }
    settle(&mut t);
    open_fn(&mut t, LAMBDA_FN);
    for s in Section::ALL {
        to_section(&mut t, s);
        for (w, h) in [(120, 30), (80, 24), (60, 16)] {
            let text = screen_at(&mut t, w, h);
            assert!(!text.contains(LAMBDA_SECRET), "{s:?}:\n{text}");
        }
    }
    press(&mut t, KeyCode::Char('f'));
    screen_at(&mut t, 120, 30);
    press(&mut t, KeyCode::Char('f'));
    // Not configured.
    let (mut t, _) = tab(&mocks, CloudEnv::new("bare", vec![], vec![]));
    switch(&mut t, '5');
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        s.contains("Lambda: not configured") && s.contains("LAMBDA_FUNCTIONS"),
        "{s}"
    );
    assert_eq!(t.help_here().title, "Here: Lambda not configured");
}

/// Measurement (plan): a 500-function list renders windowed under 1 ms a
/// frame; opening a function shows Config within 5 ms (the mock answers
/// at once, so this is the tab's own cost: jobs, merge, layout, a
/// frame). `cargo test --release -p kludge-tab-cloud measure_lambda --
/// --ignored --nocapture`.
#[test]
#[ignore]
fn measure_lambda_view() {
    let mocks = mocks_with(MockLambda::many(500));
    let (mut t, _) = lambda_tab(&mocks, lambda_env("dev", &[]));
    assert_eq!(t.lambda_view().functions().len(), 500);
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    term.draw(|f| t.render(f, f.area())).unwrap();
    let n = 200;
    let mut frames = Vec::with_capacity(n);
    for i in 0..n {
        press(&mut t, KeyCode::Char(if i % 50 < 25 { 'j' } else { 'k' }));
        let t0 = Instant::now();
        term.draw(|f| t.render(f, f.area())).unwrap();
        frames.push(t0.elapsed());
    }
    frames.sort();
    let built = t.lambda_view().base.left.built;
    eprintln!(
        "lambda list 500: frame median {:?}, max {:?} (built {built} rows)",
        frames[n / 2],
        frames[n - 1]
    );
    assert!(built < 60, "windowed: {built}");
    let mut opens = Vec::new();
    for i in 0..20 {
        press(&mut t, KeyCode::Char('['));
        press(&mut t, KeyCode::Char('g'));
        for _ in 0..i {
            press(&mut t, KeyCode::Char('j'));
        }
        let t0 = Instant::now();
        press(&mut t, KeyCode::Enter);
        loop {
            t.poll();
            if t.lambda_view()
                .open()
                .is_some_and(|o| matches!(o.info, crate::views::lambda::Part::Ready(_)))
            {
                break;
            }
            assert!(t0.elapsed() < Duration::from_secs(10));
        }
        term.draw(|f| t.render(f, f.area())).unwrap();
        opens.push(t0.elapsed());
        settle(&mut t);
    }
    opens.sort();
    eprintln!(
        "lambda open -> Config drawn: median {:?}, max {:?}",
        opens[opens.len() / 2],
        opens[opens.len() - 1]
    );
}
