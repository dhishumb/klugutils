//! The Kludge source against a fake `kludge` (no process is started).

use std::sync::Mutex;

use super::*;

const HTTP_LS: &str = include_str!("../testdata/kludge-http-ls.json");
const NOTES_LS: &str = include_str!("../testdata/kludge-notes-ls.json");
const KG_SEARCH: &str = include_str!("../testdata/kludge-kg-search.json");
const PROFILES: &str = include_str!("../testdata/kludge-profile-list.txt");
const NO_CREDS: &str = include_str!("../testdata/kludge-no-credentials.txt");
const KG_ROOTS: &str = include_str!("../testdata/kludge-kg-roots.json");
const PRESETS: &str = include_str!("../testdata/kludge-http-presets.json");
const TOKEN_PRESET: &str = include_str!("../testdata/kludge-http-token-preset.json");
const LOGIN: &str = include_str!("../testdata/kludge-cloud-login.json");
const SEND_I: &str = include_str!("../testdata/kludge-http-send-i.txt");
const OLD_PRESETS: &str = include_str!("../testdata/kludge-old-http-presets.txt");
const OLD_LOGIN: &str = include_str!("../testdata/kludge-old-cloud-login.txt");
const OLD_TOKEN: &str = include_str!("../testdata/kludge-old-token-preset.txt");

/// Answers by the call's first words; records every call. A `slow` query
/// (and `kg index --all`) waits until it is cancelled (or 2 s). `old`:
/// Kludge 5.17.0, which knows no `http presets`, `cloud login` or
/// `--preset`.
pub struct Fake {
    pub calls: Mutex<Vec<Vec<String>>>,
    pub old: bool,
}

/// A fake `ply`: `ls` prints `ls`; every call is recorded.
pub struct FakePly {
    pub ls: String,
    pub calls: Mutex<Vec<Vec<String>>>,
}

impl Runner for FakePly {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        (
            Some(0),
            Ok(Output {
                text: self.ls.clone(),
                truncated: false,
                stderr: String::new(),
            }),
        )
    }
}

impl Runner for Fake {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        let ok = |t: &str| {
            (
                Some(0),
                Ok(Output {
                    text: t.to_string(),
                    truncated: false,
                    stderr: String::new(),
                }),
            )
        };
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let usage = |code: i32, text: &str| (Some(code), Err(Failure::Exit(text.to_string())));
        let wait_for_cancel = || {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(2) {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        match a.as_slice() {
            ["http", "presets", ..] if self.old => usage(1, OLD_PRESETS),
            ["cloud", "login", ..] if self.old => usage(1, OLD_LOGIN),
            ["http", "token", "--preset", ..] if self.old => usage(2, OLD_TOKEN),
            ["http", "presets", ..] => ok(PRESETS),
            ["http", "token", "--preset", ..] => ok(TOKEN_PRESET),
            ["http", "send", ..] => ok(SEND_I),
            ["cloud", "login", ..] => ok(LOGIN),
            ["cloud", "logout", ..] => ok(""),
            ["kg", "roots", ..] => ok(KG_ROOTS),
            ["kg", "index", "--all"] => {
                if wait_for_cancel() {
                    (None, Err(Failure::Cancelled))
                } else {
                    ok("indexed\n")
                }
            }
            ["profile", "list", ..] => ok(PROFILES),
            ["http", "ls", ..] => ok(HTTP_LS),
            ["notes", "ls", ..] => ok(NOTES_LS),
            ["kg", "search", "slow", ..] => {
                if wait_for_cancel() {
                    (None, Err(Failure::Cancelled))
                } else {
                    ok("[]")
                }
            }
            ["kg", "search", ..] => ok(KG_SEARCH),
            ["http", "show", path, "--reveal", ..] => ok(&format!("GET {path} with secrets")),
            ["http", "show", path, ..] => ok(&format!("GET {path}")),
            // Kludge prints its help on stderr.
            [_, "--help"] => (
                Some(0),
                Ok(Output {
                    text: String::new(),
                    truncated: false,
                    stderr: format!("kludge {} - help", a[0]),
                }),
            ),
            ["cloud", ..] => (Some(1), Err(Failure::Exit(NO_CREDS.to_string()))),
            _ => ok(""),
        }
    }
}

pub fn fake() -> (KludgeSource, Arc<Fake>) {
    fake_kludge(false)
}

pub fn fake_kludge(old: bool) -> (KludgeSource, Arc<Fake>) {
    let f = Arc::new(Fake {
        calls: Mutex::new(Vec::new()),
        old,
    });
    let mut k = KludgeSource::with_runner(f.clone(), PathBuf::from("/x/kludge"));
    k.debounce_scale = 0.1;
    (k, f)
}

pub fn waker() -> Waker {
    Arc::new(|| {})
}

/// Visit `path` until `done` holds (2 s at most).
pub fn settle(k: &mut KludgeSource, path: &[usize], q: &str, done: impl Fn(&KludgeSource) -> bool) {
    let w = waker();
    let t = Instant::now();
    loop {
        k.visit(path, q, &w);
        if done(k) || t.elapsed() > Duration::from_secs(2) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node {
                text, hint, dim, ..
            } => {
                if *dim {
                    format!("({hint})")
                } else {
                    text.clone()
                }
            }
            _ => panic!("kludge rows are nodes"),
        })
        .collect()
}

fn loading(k: &KludgeSource, path: &[usize]) -> bool {
    texts(&k.rows_at(path, 0, "")) == ["(loading…)"]
}

#[test]
fn the_top_level_names_the_profile_and_lists_the_groups() {
    let (mut k, _) = fake();
    settle(&mut k, &[], "", |k| k.active.is_some());
    assert_eq!(
        texts(&k.rows_at(&[], 0, "")),
        [
            "Profile: local",
            "HTTP",
            "Notes",
            "Code index (kg)",
            "Cloud",
            "DB",
            "Help",
            "Open Kludge"
        ]
    );
    assert_eq!(k.crumbs(&[]), ["Kludge (local)"]);
    assert_eq!(k.rows_at(&[], 0, "").len(), TOP_ROWS);
}

#[test]
fn http_loads_on_first_visit_then_nests() {
    let (mut k, f) = fake();
    let w = waker();
    k.visit(&[1], "", &w);
    assert!(loading(&k, &[1]), "a dim loading row first");
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    assert_eq!(
        texts(&k.rows_at(&[1], 0, "")),
        [
            "Tokens",
            "cfaas-aws (REAL AWS - costs money - the AWS step only)",
            "cfaas-local (no AWS)",
            "MyTestCollection",
            "Help"
        ]
    );
    // The count on HTTP: its requests (11), not the menu rows.
    let top = k.rows_at(&[], 0, "");
    assert!(matches!(&top[1], Row::Node { tag, child: Some(1), .. } if tag == "11"));
    assert_eq!(
        texts(&k.rows_at(&[1, 2], 0, "")),
        ["agentcore-addition", "bedrock-sim-addition"]
    );
    assert_eq!(texts(&k.rows_at(&[1, 2, 0], 0, ""))[0], "GET ping");
    assert_eq!(
        k.crumbs(&[1, 2, 0]),
        [
            "Kludge (local)",
            "HTTP",
            "cfaas-local (no AWS)",
            "agentcore-addition"
        ]
    );
    // Search at a middle level: that subtree's leaves, with their path.
    let hits = k.rows_at(&[1, 2], 0, "PING");
    let tags: Vec<String> = hits
        .iter()
        .map(|r| match r {
            Row::Node { text, tag, .. } => format!("{text} | {tag}"),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        tags,
        [
            "GET ping | agentcore-addition",
            "GET ping | bedrock-sim-addition"
        ]
    );
    // One `http ls`, however often the level is visited.
    let ls = f
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c[..2] == ["http", "ls"])
        .count();
    assert_eq!(ls, 1);
}

#[test]
fn enter_on_a_request_shows_http_show_and_ctrl_enter_sends_in_a_run() {
    let (mut k, _) = fake();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let row = k.rows_at(&[1, 2, 0], 0, "").remove(0);
    let Action::Detail(id) = k.activate(&row) else {
        panic!("a request opens its detail")
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.visit(&[1, 2, 0], "", &waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        k.detail(id).unwrap(),
        Detail {
            title: "GET ping".into(),
            body: Body::Text {
                text: "GET cfaas-local (no AWS)/agentcore-addition/ping".into(),
                truncated: false
            }
        }
    );
    // Ctrl+Enter sends in the panel's run view, never a terminal.
    assert_eq!(k.ctrl_enter(id), Some(Op::Run(id as usize)));
}

#[test]
fn a_failed_level_shows_its_first_line_and_the_whole_error_on_enter() {
    let (mut k, _) = fake();
    // Cloud › S3
    settle(&mut k, &[4, 2], "", |k| !loading(k, &[4, 2]));
    let rows = k.rows_at(&[4, 2], 0, "");
    assert_eq!(rows.len(), 1);
    let Row::Node { hint, dim, id, .. } = &rows[0] else {
        unreachable!()
    };
    assert!(*dim);
    assert!(hint.starts_with("cloud s3 ls: profile local has no AWS credentials"));
    let Action::Detail(eid) = k.activate(&rows[0]) else {
        panic!("Enter on an error row shows it")
    };
    assert_eq!(eid, *id);
    let d = k.detail(eid).unwrap();
    assert_eq!(d.title, "S3 failed");
    assert!(matches!(d.body, Body::Failed(e) if e.contains("AWS_ACCESS_KEY_ID")));
}

#[test]
fn notes_have_the_search_rows_then_categories_then_notes() {
    let (mut k, _) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    assert_eq!(
        texts(&k.rows_at(&[2], 0, "")),
        [
            "Search text…",
            "Related (vector)…",
            "repos",
            "work",
            "Added: pinned, old",
            "Test",
            "# Rust — codelldb",
            "Help"
        ]
    );
    // Root search sees HTTP requests and note titles once loaded.
    let hits = texts(&k.rows(0, "codelldb"));
    assert_eq!(hits, ["# Rust — codelldb"]);
}

#[test]
fn a_query_level_debounces_and_drops_the_call_it_replaces() {
    let (mut k, f) = fake();
    let search = [3, 0]; // Code index › Search
    let w = waker();
    assert_eq!(
        texts(&k.rows_at(&search, 0, "")),
        ["(type to search the code index)"]
    );
    k.visit(&search, "slow", &w);
    let searches = |f: &Fake| {
        f.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c[..2] == ["kg", "search"])
            .count()
    };
    assert_eq!(searches(&f), 0, "nothing runs inside the debounce");
    std::thread::sleep(KG_DEBOUNCE.mul_f32(0.1) + Duration::from_millis(20));
    k.visit(&search, "slow", &w);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(searches(&f), 1);
    assert_eq!(texts(&k.rows_at(&search, 0, "slow")), ["(searching…)"]);
    // A new query: after its debounce the slow call is cancelled and the
    // new one answers.
    settle(&mut k, &search, "main", |k| {
        texts(&k.rows_at(&search, 0, "main")) == ["main", "main.py"]
    });
    assert_eq!(texts(&k.rows_at(&search, 0, "main")), ["main", "main.py"]);
    let slow = k.queries.get(&k.resolve(&search).unwrap()).unwrap();
    assert_eq!(slow.ran.as_deref(), Some("main"));
    assert_eq!(searches(&f), 2);
    // Enter on a hit shows `kg show`; Ctrl+Enter picks a Ply session to
    // open Kludge at the line in.
    let rows = k.rows_at(&search, 0, "main");
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    assert_eq!(
        k.ctrl_enter(id),
        Some(Op::Pick(vec![
            "/x/kludge".into(),
            "/Users/vgupta/source/python/main.py:20".into()
        ]))
    );
}

#[test]
fn run_verbs_wait_for_enter_and_profiles_reset_what_was_loaded() {
    let (mut k, f) = fake();
    let show = [3, 2];
    let w = waker();
    k.visit(&show, "python:main.py#main", &w);
    let rows = k.rows_at(&show, 0, "python:main.py#main");
    assert_eq!(texts(&rows), ["kludge kg show python:main.py#main"]);
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    assert_eq!(k.node_text(id), "kludge kg show python:main.py#main");
    assert!(
        !f.calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c[..2] == ["kg", "show"]),
        "nothing runs until Enter"
    );
    // Picking a profile passes --profile and reloads HTTP.
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    k.set_profile("dev");
    assert_eq!(k.crumbs(&[]), ["Kludge (dev)"]);
    k.visit(&[1], "", &w);
    assert!(loading(&k, &[1]));
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let last_ls = f
        .calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c[..2] == ["http", "ls"])
        .cloned()
        .unwrap();
    assert_eq!(last_ls, ["http", "ls", "--json", "--profile", "dev"]);
    // Profile rows: Kludge's active first, then each profile.
    settle(&mut k, &[0], "", |k| !loading(k, &[0]));
    let p = k.rows_at(&[0], 0, "");
    assert_eq!(texts(&p)[..3], ["Kludge's active (local)", "local", "dev"]);
    assert_eq!(
        k.activate(&p[2]),
        Action::Kludge(Op::SetProfile("dev".into()))
    );
}

#[test]
fn help_rows_show_what_kludge_prints_on_stderr() {
    let (mut k, _) = fake();
    // Code index › Help (the last row).
    let rows = k.rows_at(&[3], 0, "");
    let Action::Detail(id) = k.activate(rows.last().unwrap()) else {
        panic!("Help opens a detail")
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.visit(&[3], "", &waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        k.detail(id).unwrap().body,
        Body::Text {
            text: "kludge kg - help".into(),
            truncated: false
        }
    );
    // The profile row has no count.
    settle(&mut k, &[], "", |k| k.active.is_some());
    assert!(matches!(&k.rows_at(&[], 0, "")[0], Row::Node { tag, .. } if tag.is_empty()));
}

#[test]
fn binary_lookup_order_and_absence() {
    let home = Path::new("/Users/me");
    let only = |want: &'static str| move |p: &Path| p == Path::new(want);
    assert_eq!(
        find_binary(None, Some(home), only("/Users/me/.local/bin/kludge")),
        Some(PathBuf::from("/Users/me/.local/bin/kludge"))
    );
    assert_eq!(find_binary(None, Some(home), |_| false), None);
}

/// The run view of `id` once its run is over (2 s at most).
fn finished(k: &mut KludgeSource, id: u64) -> Detail {
    let t = Instant::now();
    loop {
        k.receive();
        let d = k.detail(id).expect("a run view");
        let done = matches!(
            &d.body,
            Body::Rich {
                run: Some(RunState::Done(_)),
                ..
            }
        );
        if done || t.elapsed() > Duration::from_secs(2) {
            // Its end message, too.
            std::thread::sleep(Duration::from_millis(20));
            k.receive();
            return k.detail(id).unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn spans(d: &Detail) -> &[Span] {
    match &d.body {
        Body::Rich { spans, .. } => spans,
        other => panic!("a rich body, not {other:?}"),
    }
}

fn shown(d: &Detail) -> String {
    spans(d)
        .iter()
        .map(|s| {
            if s.secret {
                super::super::mask(&s.text)
            } else {
                s.text.clone()
            }
        })
        .collect()
}

fn calls(f: &Fake) -> Vec<Vec<String>> {
    f.calls.lock().unwrap().clone()
}

#[test]
fn tokens_are_the_presets_and_enter_fetches_into_a_masked_token_view() {
    let (mut k, f) = fake();
    settle(&mut k, &[], "", |k| k.active.is_some());
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    settle(&mut k, &[1, 0], "", |k| !loading(k, &[1, 0]));
    let rows = k.rows_at(&[1, 0], 0, "");
    assert_eq!(
        texts(&rows),
        ["Fetch all", "Okta (client credentials)", "Auth0 dev"]
    );
    let hint = |rows: &[Row], i: usize| match &rows[i] {
        Row::Node { hint, .. } => hint.clone(),
        _ => unreachable!(),
    };
    assert!(hint(&rows, 2).starts_with("no token cached · password · dev.auth0.test"));
    assert!(
        !calls(&f).iter().any(|c| c[..2] == ["http", "show"]),
        "no per-request scan"
    );
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[2]) else {
        panic!("Enter fetches")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "token: Auth0 dev");
    let secret: Vec<&Span> = spans(&d).iter().filter(|s| s.secret).collect();
    assert_eq!(secret.len(), 1);
    assert_eq!(secret[0].text, "fake-preset-token-0000-wxyz");
    let text = shown(&d);
    assert!(text.contains("token    ••••••••wxyz"), "{text}");
    assert!(text.contains("source   fetched"), "{text}");
    assert!(!text.contains("fake-preset"), "masked: {text}");
    assert!(calls(&f).contains(&vec![
        "http".into(),
        "token".into(),
        "--preset".into(),
        "AUTH0_DEV".into(),
        "--json".into()
    ]));
    // The row's hint now knows the fetched token's expiry.
    let rows = k.rows_at(&[1, 0], 0, "");
    assert!(hint(&rows, 2).starts_with("expire"), "{}", hint(&rows, 2));
    // Closing the view drops the token.
    k.close_detail(id);
    let d = k.detail(id).unwrap();
    assert!(spans(&d).iter().all(|s| !s.secret));
    assert!(shown(&d).contains("dropped when its view closed"));
}

#[test]
fn an_older_kludge_says_so_and_login_never_falls_back_to_cloud_check() {
    let (mut k, f) = fake_kludge(true);
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    settle(&mut k, &[1, 0], "", |k| !loading(k, &[1, 0]));
    let rows = k.rows_at(&[1, 0], 0, "");
    assert_eq!(texts(&rows), ["(needs a newer Kludge (update Kludge))"]);
    assert_eq!(
        k.activate(&rows[0]),
        Action::Nothing,
        "it does nothing else"
    );
    // Cloud › Login
    let rows = k.rows_at(&[4], 0, "");
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter logs in")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(shown(&d), "needs a newer Kludge (update Kludge)\n");
    assert!(
        matches!(&d.body, Body::Rich { run: Some(RunState::Done(e)), .. } if e.starts_with("exit 1"))
    );
    assert!(!calls(&f).iter().any(|c| c.contains(&"check".to_string())));
    assert_eq!(k.take_status().as_deref(), Some(NEEDS_NEWER));
}

#[test]
fn login_stores_credentials_shows_who_and_reloads_cloud() {
    let (mut k, f) = fake();
    settle(&mut k, &[], "", |k| k.active.is_some());
    // S3 loaded (its credentials error), then a login.
    settle(&mut k, &[4, 2], "", |k| !loading(k, &[4, 2]));
    let rows = k.rows_at(&[4], 0, "");
    assert!(matches!(&rows[0], Row::Node { hint, .. } if hint.contains("no AWS calls")));
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert!(
        shown(&d).starts_with("logged in: dev · stored · "),
        "{}",
        shown(&d)
    );
    assert!(!shown(&d).contains('{'), "the JSON is not shown as is");
    let login: Vec<Vec<String>> = calls(&f)
        .into_iter()
        .filter(|c| c[0] == "cloud" && c[1] != "s3")
        .collect();
    assert_eq!(login, [["cloud", "login", "local", "--json"]]);
    assert!(loading(&k, &[4, 2]), "Cloud reloads after a login");
}

#[test]
fn a_send_streams_masks_auth_headers_and_outlives_its_view() {
    let (mut k, _) = fake();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let row = k.rows_at(&[1, 2, 0], 0, "").remove(0);
    let Row::Node { id: n, .. } = row else {
        unreachable!()
    };
    let Some(Op::Run(n)) = k.ctrl_enter(n) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "kludge http send GET ping");
    let secrets: Vec<&str> = spans(&d)
        .iter()
        .filter(|s| s.secret)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(
        secrets,
        [
            "sid=fake-cookie-value-5678; Path=/",
            "fake-api-key-abcd",
            "fake-not-a-real-token-1234"
        ]
    );
    let text = shown(&d);
    assert!(text.starts_with("HTTP 200 OK"), "{text}");
    assert!(text.contains("content-type: application/json"));
    assert!(!text.contains("fake-api-key"));
    // Ctrl+c copies the real text, and history must skip it.
    let (copied, secret) = d.body.copy_text().unwrap();
    assert!(copied.contains("x-api-key: fake-api-key-abcd") && secret);
    // Leaving keeps the run: its row's tag and Ctrl+o bring it back.
    k.close_detail(id);
    let row = k.rows_at(&[1, 2, 0], 0, "").remove(0);
    assert!(matches!(&row, Row::Node { tag, .. } if tag.starts_with("exit 0 · ")));
    assert_eq!(k.ctrl_o(n as u64), Some(Op::LastRun(n)));
    assert!(k.keys(&row).contains(&"Ctrl+o last send".to_string()));
}

#[test]
fn a_running_index_is_stopped_with_its_key_and_reports_it() {
    let (mut k, _) = fake();
    settle(&mut k, &[3, 9], "", |k| !loading(k, &[3, 9]));
    let rows = k.rows_at(&[3, 9], 0, "");
    assert_eq!(texts(&rows)[0], "Index all roots");
    let Action::Detail(n) = k.activate(&rows[0]) else {
        panic!("Enter explains, with no run yet")
    };
    let Some(Op::Run(n)) = k.ctrl_enter(n) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    assert!(k.running(id));
    assert_eq!(k.detail_keys(id), ["Ctrl+k stop"]);
    // A second Ctrl+Enter while it runs only shows it.
    assert_eq!(k.start_run(n, &waker()), Some(id));
    assert!(k.stop(id));
    let d = finished(&mut k, id);
    assert!(
        matches!(&d.body, Body::Rich { run: Some(RunState::Done(e)), .. } if e.starts_with("stopped · ")),
        "{:?}",
        d.body
    );
    assert!(!k.running(id));
    assert_eq!(k.detail_keys(id), ["Ctrl+Enter run again"]);
    // Enter on the row now shows the last run.
    let rows = k.rows_at(&[3, 9], 0, "");
    assert_eq!(k.activate(&rows[0]), Action::Kludge(Op::LastRun(n)));
}

#[test]
fn open_kludge_lists_ply_sessions_or_says_there_are_none() {
    let (mut k, _) = fake();
    // No ply: one dim row, nothing to open.
    settle(&mut k, &[7], "", |k| !loading(k, &[7]));
    let rows = k.rows_at(&[7], 0, "");
    assert_eq!(texts(&rows), [format!("({NO_SESSION})")]);
    assert_eq!(k.activate(&rows[0]), Action::Nothing);
    // Ply with sessions (Pluck's own left out); each is listed afresh when
    // the level is entered again.
    let ply = Arc::new(FakePly {
        ls: "* scratch\n  pluck-searxng\n  other\n".into(),
        calls: Mutex::new(Vec::new()),
    });
    k.ply = Some(ply.clone());
    k.visit(&[], "", &waker());
    settle(&mut k, &[7], "", |k| {
        texts(&k.rows_at(&[7], 0, "")).len() == 2
    });
    let rows = k.rows_at(&[7], 0, "");
    assert_eq!(texts(&rows), ["scratch", "other"]);
    assert!(matches!(&rows[0], Row::Node { hint, .. }
        if hint.contains("focused pane") && hint.ends_with("window open")));
    assert_eq!(
        k.activate(&rows[0]),
        Action::Kludge(Op::TypeInto {
            session: "scratch".into(),
            attached: true,
            argv: vec!["/x/kludge".into()]
        })
    );
    // A code hit's Ctrl+Enter: the same level, for its file and line.
    k.set_picker(vec!["/x/kludge".into(), "/src/a.py:3".into()]);
    let pick = [3, 0, PICK];
    settle(&mut k, &pick, "", |k| {
        texts(&k.rows_at(&pick, 0, "")).len() == 2
    });
    let rows = k.rows_at(&pick, 0, "");
    assert!(
        matches!(k.activate(&rows[1]), Action::Kludge(Op::TypeInto { session, argv, .. })
        if session == "other" && argv[1] == "/src/a.py:3")
    );
    assert_eq!(
        k.crumbs(&pick).last().map(String::as_str),
        Some("Open in Kludge")
    );
    assert!(
        ply.calls.lock().unwrap().iter().all(|c| c == &["ls"]),
        "only listed"
    );
}

#[test]
fn http_show_reveals_by_running_again_and_forgets_it_on_close() {
    let (mut k, f) = fake();
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let row = k.rows_at(&[1, 2, 0], 0, "").remove(0);
    let Action::Detail(id) = k.activate(&row) else {
        panic!()
    };
    k.open_detail(id, &waker());
    assert!(k.can_reveal(id));
    k.reveal(id, true, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    let d = k.detail(id).unwrap();
    assert_eq!(d.title, "GET ping (revealed)");
    assert!(matches!(&d.body, Body::Text { text, .. } if text.ends_with("with secrets")));
    assert!(
        calls(&f)
            .iter()
            .any(|c| c.contains(&"--reveal".to_string()))
    );
    k.close_detail(id);
    assert!(!k.details.contains_key(&(REVEAL_ID | id)));
    let d = k.detail(id).unwrap();
    assert_eq!(d.title, "GET ping");
}

/// Live, against the installed `kludge` (no AWS: Tokens and Login only
/// ask it whether it knows the verb; the send goes to the localhost ping
/// request, which needs a server on 127.0.0.1:8080).
/// `cargo test kludge_live -- --ignored --nocapture`.
#[test]
#[ignore]
fn kludge_live_tokens_login_and_a_localhost_send() {
    let bin = detect().expect("kludge installed");
    let mut k = KludgeSource::new(bin);
    settle(&mut k, &[], "", |k| k.active.is_some());
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    settle(&mut k, &[1, 0], "", |k| !loading(k, &[1, 0]));
    let tokens = texts(&k.rows_at(&[1, 0], 0, ""));
    eprintln!("Tokens: {tokens:?}");
    let login = k.rows_at(&[4], 0, "").remove(0);
    let Action::Kludge(Op::Run(n)) = k.activate(&login) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    eprintln!("Login: {:?} / {}", d.body_state(), shown(&d).trim());
    // The ping: HTTP › cfaas-local › agentcore-addition › GET ping.
    let http = texts(&k.rows_at(&[1], 0, ""));
    let local = http
        .iter()
        .position(|t| t.starts_with("cfaas-local"))
        .unwrap();
    assert!(http[local].contains("no AWS"));
    let ping = k.rows_at(&[1, local, 0], 0, "").remove(0);
    let Row::Node { id: n, text, .. } = &ping else {
        unreachable!()
    };
    assert_eq!(text, "GET ping");
    let Some(Op::Run(n)) = k.ctrl_enter(*n) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    eprintln!("Send: {:?}\n{}", d.body_state(), shown(&d));
}

impl Detail {
    fn body_state(&self) -> Option<&RunState> {
        match &self.body {
            Body::Rich { run, .. } => run.as_ref(),
            _ => None,
        }
    }
}
