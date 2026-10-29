//! The Kludge source against a fake `kludge` (no process is started).

use std::sync::Mutex;

use super::*;

const HTTP_LS: &str = include_str!("../testdata/kludge-http-ls.json");
const NOTES_LS: &str = include_str!("../testdata/kludge-notes-ls.json");
const KG_SEARCH: &str = include_str!("../testdata/kludge-kg-search.json");
const PROFILES: &str = include_str!("../testdata/kludge-profile-list.txt");
const NO_CREDS: &str = include_str!("../testdata/kludge-no-credentials.txt");

/// Answers by the call's first words; records every call. A `slow` query
/// waits until it is cancelled (or 2 s).
pub struct Fake {
    pub calls: Mutex<Vec<Vec<String>>>,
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
        match a.as_slice() {
            ["profile", "list", ..] => ok(PROFILES),
            ["http", "ls", ..] => ok(HTTP_LS),
            ["notes", "ls", ..] => ok(NOTES_LS),
            ["kg", "search", "slow", ..] => {
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(2) {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return (None, Err(Failure::Cancelled));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                ok("[]")
            }
            ["kg", "search", ..] => ok(KG_SEARCH),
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
    let f = Arc::new(Fake {
        calls: Mutex::new(Vec::new()),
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
fn enter_on_a_request_shows_http_show_and_ctrl_enter_sends_held() {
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
    let Some(Op::Terminal { argv, hold, .. }) = k.ctrl_enter(id) else {
        panic!("Ctrl+Enter sends in a terminal")
    };
    assert!(hold);
    assert_eq!(
        argv,
        [
            "/x/kludge",
            "http",
            "send",
            "cfaas-local (no AWS)/agentcore-addition/ping",
            "-i"
        ]
    );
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
    // Enter on a hit shows `kg show`; Ctrl+Enter opens Kludge at the line.
    let rows = k.rows_at(&search, 0, "main");
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    assert_eq!(
        k.ctrl_enter(id),
        Some(Op::Terminal {
            title: "kludge".into(),
            argv: vec![
                "/x/kludge".into(),
                "/Users/vgupta/source/python/main.py:20".into()
            ],
            hold: false,
            reload_cloud: false
        })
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
