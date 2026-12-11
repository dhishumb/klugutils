use super::*;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Ply's table, schema 1.
const PLY_ROWS: &str = r#"{"schema":1,"product":"ply","keys":[
 {"keys":"Ctrl+b %","what":"split the pane side by side","topic":"Panes","section":"product"},
 {"keys":"Ctrl+b x","what":"close the pane","topic":"Panes","section":"product"},
 {"keys":"Ctrl+b c","what":"a new tab","topic":"Tabs","section":"product"}
]}"#;

/// A stand-in product: `--version` prints `version` (a shell word list,
/// as `echo` takes it), `keys` appends a line to `<dir>/<bin>.keys-ran`
/// (the marker a test reads to know `keys` ran) and then runs `keys`
/// (shell), anything else exits 2.
fn product(dir: &Path, bin: &str, version: &str, keys: &str) -> PathBuf {
    let mark = dir.join(format!("{bin}.keys-ran"));
    install(
        dir,
        bin,
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) {version} ;;\nkeys) echo x >> '{}'; {keys} ;;\n*) exit 2 ;;\nesac\n",
            mark.display()
        ),
    )
}

/// How many times `keys` ran on stand-in `bin`.
fn keys_ran(dir: &Path, bin: &str) -> usize {
    std::fs::read_to_string(dir.join(format!("{bin}.keys-ran")))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

/// `cat` of a JSON answer, as the `keys` arm of a stand-in.
fn prints(json: &str) -> String {
    // The terminator alone on its line, `;;` after it.
    format!("cat <<'EOF'\n{json}\nEOF\n")
}

fn install(dir: &Path, bin: &str, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(bin);
    // A new inode: a running copy is never rewritten under itself.
    let tmp = dir.join(format!(".{bin}.new"));
    std::fs::write(&tmp, script).unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&tmp, &p).unwrap();
    p
}

/// Finds binaries in `dir` only (never the Mac's own products).
fn only_in(dir: &Path) -> Locate {
    let dir = dir.to_path_buf();
    Arc::new(move |bin: &str| {
        let p = dir.join(bin);
        crate::command::is_executable(&p).then_some(p)
    })
}

fn own() -> Own {
    Arc::new(|| {
        vec![
            KeyRow {
                keys: "Ctrl+/".into(),
                what: "this help".into(),
                topic: "This help".into(),
                section: "shared".into(),
            },
            KeyRow {
                keys: "Ctrl+-".into(),
                what: "fold all".into(),
                topic: "JSON and code".into(),
                section: "product".into(),
            },
        ]
    })
}

fn counting() -> (Waker, Arc<AtomicUsize>) {
    let n = Arc::new(AtomicUsize::new(0));
    let m = n.clone();
    let wake: Waker = Arc::new(move || {
        m.fetch_add(1, Ordering::SeqCst);
    });
    (wake, n)
}

fn listing<'a>(s: &'a KeysSource, name: &str) -> &'a Listing {
    &s.products()
        .iter()
        .find(|p| p.name == name)
        .unwrap()
        .listing
}

/// Take answers in until no product is being asked (at most `limit`);
/// when each one stopped being asked, from now.
fn settle(s: &mut KeysSource, limit: Duration) -> HashMap<String, Duration> {
    let start = Instant::now();
    let mut done = HashMap::new();
    loop {
        s.receive();
        for p in s.products() {
            if p.listing != Listing::Asking {
                done.entry(p.name.clone()).or_insert(start.elapsed());
            }
        }
        if s.products().iter().all(|p| p.listing != Listing::Asking) {
            return done;
        }
        assert!(start.elapsed() < limit, "still asking: {:?}", s.products());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node { text, hint, .. } if hint.is_empty() => text.clone(),
            Row::Node { text, hint, .. } => format!("{text} | {hint}"),
            _ => String::new(),
        })
        .collect()
}

/// The usual stand-ins:
/// - ply 3.25.0, schema 1 (new enough: asked);
/// - kludge 8.15.0 (too old: `keys` must never run);
/// - issei 7.2.0 whose `keys` exits 2 (new enough, fails);
/// - tatami `dev build` (no version: `keys` must never run);
/// - ermine 3.15.0 through `ermine` (the app's binary), schema 1;
/// - yoink: not installed (nor `ermine-cli`, never asked).
fn stand_ins(name: &str) -> PathBuf {
    let d = crate::paths::test_dir(name);
    product(&d, "ply", "echo 'ply 3.25.0'", &prints(PLY_ROWS));
    product(
        &d,
        "kludge",
        "echo ':(){:k|:l|:u|:d|:g|:e&};: 8.15.0'",
        "echo '[]'",
    );
    product(
        &d,
        "issei",
        "echo 'issei 7.2.0'",
        "echo 'error: unrecognized subcommand' >&2; exit 2",
    );
    product(&d, "tatami", "echo 'tatami dev build'", &prints(PLY_ROWS));
    product(
        &d,
        "ermine",
        "echo 'ermine 3.15.0'",
        &prints(
            r#"{"schema":1,"product":"ermine","keys":[{"keys":"Ctrl+l","what":"the address bar","topic":"Page","section":"product"}]}"#,
        ),
    );
    d
}

#[test]
fn versions_read_from_every_products_version_line() {
    let v = |s: &str| version_in(s);
    assert_eq!(v("ply 3.25.0\n"), Some(Version(3, 25, 0)));
    assert_eq!(v("tatami 3.1.0 (protocol 4)"), Some(Version(3, 1, 0)));
    // Kludge's own line.
    assert_eq!(
        v(":(){:k|:l|:u|:d|:g|:e&};: 8.16.0"),
        Some(Version(8, 16, 0))
    );
    assert_eq!(v("yoink 2.4.0-rc1"), Some(Version(2, 4, 0)));
    assert_eq!(v("ermine v3.15.2"), Some(Version(3, 15, 2)));
    assert_eq!(v("issei 7.2.0\nsomething 9.9.9"), Some(Version(7, 2, 0)));
    assert_eq!(v("tatami dev build"), None);
    assert_eq!(v("ply 3.25"), None);
    assert_eq!(v("ply 3.25.0.1"), None);
    assert_eq!(v(""), None);
    assert!(Version(3, 15, 0) > Version(3, 13, 9));
    assert!(Version(8, 16, 0) > Version(8, 9, 0));
    assert_eq!(Version(3, 15, 0).to_string(), "3.15.0");
    // The first versions with the shared export, and Ermine's binary.
    let needs: Vec<(&str, &str, String)> = PRODUCTS
        .iter()
        .map(|s| (s.name, s.bin, s.needs.to_string()))
        .collect();
    assert_eq!(
        needs,
        [
            ("ply", "ply", "3.25.0".to_string()),
            ("kludge", "kludge", "8.16.0".to_string()),
            ("issei", "issei", "7.2.0".to_string()),
            ("tatami", "tatami", "3.1.0".to_string()),
            ("ermine", "ermine", "3.15.0".to_string()),
            ("yoink", "yoink", "2.4.0".to_string()),
        ]
    );
}

#[test]
fn both_shapes_parse_and_anything_else_is_refused() {
    let one = parse(
        r#"{"schema":1,"product":"x","keys":[{"keys":"a, b","what":"w","topic":"T","section":"product"}]}"#,
    )
    .unwrap();
    assert_eq!(
        one,
        Parsed::Schema(vec![KeyRow {
            keys: "a, b".into(),
            what: "w".into(),
            topic: "T".into(),
            section: "product".into(),
        }])
    );
    let old = parse(
        r#"[{"key":"Ctrl+k","what":"kill","tab":"Http","section":"tab","source":"x","score":1.0},{"key":"q","what":"quit","section":"global"},{"no":"key"}]"#,
    )
    .unwrap();
    assert!(matches!(old, Parsed::Old(_)));
    let rows = old.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].topic, "Http");
    assert_eq!(rows[1].topic, "other");
    assert!(parse(r#"{"schema":2,"keys":[]}"#).is_err());
    assert!(parse(r#"{"keys":[]}"#).is_err());
    assert!(parse(r#"{"schema":1}"#).is_err());
    assert!(parse("Usage: ply [COMMAND]").is_err());
    assert!(parse("42").is_err());
    let help = crate::keys::help(&crate::config::Config::default());
    let mine = help.to_json("pluck");
    assert_eq!(parse(&mine).unwrap().rows().len(), help.rows().len());
}

/// Each product is first asked `--version`; only one new enough is given
/// `keys`. Too old or no version: `keys` never runs, and it is listed
/// with the version it needs. New enough but failing: `update it`.
#[test]
fn only_a_product_new_enough_is_asked_for_its_keys() {
    let d = stand_ins("keys-gate");
    let mut s = KeysSource::with(only_in(&d), own());
    s.on_open();
    let (wake, woke) = counting();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert!(
        woke.load(Ordering::SeqCst) >= 5,
        "every answer wakes the panel"
    );
    assert!(matches!(listing(&s, "ply"), Listing::Rows(r) if r.len() == 3));
    assert!(matches!(listing(&s, "ermine"), Listing::Rows(r) if r.len() == 1));
    assert_eq!(keys_ran(&d, "ply"), 1);
    assert_eq!(keys_ran(&d, "ermine"), 1, "asked through `ermine`");
    // Too old, no version: `keys` never ran.
    assert_eq!(
        keys_ran(&d, "kludge"),
        0,
        "an old Kludge is never given keys"
    );
    assert_eq!(
        keys_ran(&d, "tatami"),
        0,
        "nor a Tatami whose version reads as none"
    );
    assert!(
        matches!(listing(&s, "kludge"), Listing::Old { needs, why } if *needs == Version(8, 16, 0) && why == "version 8.15.0"),
        "{:?}",
        listing(&s, "kludge")
    );
    assert!(matches!(listing(&s, "tatami"), Listing::Old { why, .. } if why.contains("no X.Y.Z")));
    // New enough, `keys` failed.
    assert_eq!(keys_ran(&d, "issei"), 1);
    assert!(matches!(
        listing(&s, "issei"),
        Listing::Missing { found: true, .. }
    ));
    assert!(matches!(
        listing(&s, "yoink"),
        Listing::Missing { found: false, .. }
    ));
    assert_eq!(
        s.missing_lines(),
        [
            "kludge: no key list (update it — needs 8.16.0)",
            "issei: no key list (update it)",
            "tatami: no key list (update it — needs 3.1.0)",
            "yoink: no key list (not installed)",
        ]
    );
    let top = texts(&s.rows_at(&[], 0, ""));
    assert_eq!(
        top,
        [
            "pluck | 2 topics",
            "ply | 2 topics",
            "ermine | 1 topics",
            "kludge: no key list (update it — needs 8.16.0)",
            "issei: no key list (update it)",
            "tatami: no key list (update it — needs 3.1.0)",
            "yoink: no key list (not installed)",
        ]
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// Nothing typed: product → topic → keys, with crumbs; Enter on a key
/// copies it, on a group opens it; a note does nothing.
#[test]
fn nothing_typed_drills_product_topic_keys() {
    let d = stand_ins("keys-drill");
    let mut s = KeysSource::with(only_in(&d), own());
    s.on_open();
    let (wake, _) = counting();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    let top = s.rows_at(&[], 0, "");
    assert_eq!(s.activate(&top[1]), Action::Descend(1));
    assert_eq!(s.activate(&top[3]), Action::Nothing, "a note");
    let topics = s.rows_at(&[1], 0, "");
    assert_eq!(texts(&topics), ["Panes", "Tabs"]);
    match &topics[0] {
        Row::Node { tag, .. } => assert_eq!(tag, "2 keys"),
        _ => unreachable!(),
    }
    assert_eq!(s.activate(&topics[1]), Action::Descend(1));
    assert_eq!(s.crumbs(&[1, 0]), ["Keys", "ply", "Panes"]);
    let keys = s.rows_at(&[1, 0], 0, "");
    assert_eq!(
        texts(&keys),
        [
            "Ctrl+b % | split the pane side by side",
            "Ctrl+b x | close the pane"
        ]
    );
    assert_eq!(s.activate(&keys[1]), Action::CopyKeys("Ctrl+b x".into()));
    let hits = s.rows_at(&[1], 0, "close");
    assert_eq!(texts(&hits), ["Panes · Ctrl+b x | close the pane"]);
    let _ = std::fs::remove_dir_all(&d);
}

/// A word: every product's rows that hold it, named by product and topic.
#[test]
fn a_word_finds_keys_in_every_product() {
    let d = stand_ins("keys-word");
    let mut s = KeysSource::with(only_in(&d), own());
    s.on_open();
    let (wake, _) = counting();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    s.visit(&[], "the", &wake);
    let hits = s.rows_at(&[], 0, "the");
    assert_eq!(
        texts(&hits),
        [
            "ply · Panes · Ctrl+b % | split the pane side by side",
            "ply · Panes · Ctrl+b x | close the pane",
            "ermine · Page · Ctrl+l | the address bar",
            "no key list: kludge, issei, tatami, yoink (update or install them)",
        ]
    );
    assert_eq!(s.activate(&hits[2]), Action::CopyKeys("Ctrl+l".into()));
    // Product names and topics match too; every word must.
    let ply = texts(&s.rows_at(&[], 0, "ply tab"));
    assert_eq!(ply[0], "ply · Tabs · Ctrl+b c | a new tab");
    let _ = std::fs::remove_dir_all(&d);
}

/// A launcher script is stamped with the program it `exec`s: a new build
/// of the app behind `~/.local/bin/ermine` is noticed.
#[test]
fn a_launcher_is_stamped_with_what_it_runs() {
    let d = crate::paths::test_dir("keys-launcher");
    let app = d.join("Ermine.app");
    std::fs::create_dir_all(&app).unwrap();
    let real = product(
        &app,
        "ermine",
        "echo 'ermine 3.15.0'",
        &prints(r#"{"schema":1,"keys":[{"keys":"a","what":"b","topic":"T","section":"product"}]}"#),
    );
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    install(
        &bin,
        "ermine",
        &format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", real.display()),
    );
    let st = Stamp::of(&bin.join("ermine")).unwrap();
    assert_eq!(st.runs.as_ref().map(|r| r.path.clone()), Some(real.clone()));
    assert_eq!(launched_by(&real), None, "the app itself runs nothing");
    let mut s = KeysSource::with(only_in(&bin), own());
    let (wake, _) = counting();
    s.on_open();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert!(matches!(listing(&s, "ermine"), Listing::Rows(r) if r.len() == 1));
    assert_eq!(keys_ran(&app, "ermine"), 1);
    // The launcher unchanged, the app rebuilt: asked again.
    product(
        &app,
        "ermine",
        "echo 'ermine 3.15.1'",
        &prints(
            r#"{"schema":1,"keys":[{"keys":"a","what":"b","topic":"T","section":"product"},{"keys":"c","what":"d","topic":"T","section":"product"}]}"#,
        ),
    );
    s.on_open();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert_eq!(keys_ran(&app, "ermine"), 2);
    assert!(matches!(listing(&s, "ermine"), Listing::Rows(r) if r.len() == 2));
    let _ = std::fs::remove_dir_all(&d);
}

/// An answer (the version and the keys) is kept while the binary is the
/// same: opening Keys again asks nothing. A new build is asked again;
/// a removed one is "not installed"; Ctrl+r asks every one again.
#[test]
fn answers_are_kept_until_the_binary_changes_or_ctrl_r() {
    let d = crate::paths::test_dir("keys-cache");
    let ply = product(&d, "ply", "echo 'ply 3.25.0'", &prints(PLY_ROWS));
    let versions = d.join("versions");
    let yoink = |rows: &str| {
        format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo v >> '{}'; echo 'yoink 2.4.0' ;;\nkeys) echo x >> '{}'; echo '{{\"schema\":1,\"keys\":[{rows}]}}' ;;\nesac\n",
            versions.display(),
            d.join("yoink.keys-ran").display()
        )
    };
    let one = r#"{"keys":"Ctrl+c","what":"copy","topic":"Vault","section":"product"}"#;
    install(&d, "yoink", &yoink(one));
    let asked_version = || {
        std::fs::read_to_string(&versions)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };
    let mut s = KeysSource::with(only_in(&d), own());
    let (wake, _) = counting();
    s.on_open();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert_eq!((asked_version(), keys_ran(&d, "yoink")), (1, 1));
    // Opened again, nothing changed: neither `--version` nor `keys`.
    s.on_open();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert_eq!((asked_version(), keys_ran(&d, "yoink")), (1, 1));
    // A new build: asked again, its new table shown.
    install(
        &d,
        "yoink",
        &yoink(&format!(
            r#"{one},{{"keys":"Ctrl+u","what":"copy the user","topic":"Vault","section":"product"}}"#
        )),
    );
    s.on_open();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert_eq!((asked_version(), keys_ran(&d, "yoink")), (2, 2));
    assert!(matches!(listing(&s, "yoink"), Listing::Rows(r) if r.len() == 2));
    std::fs::remove_file(&ply).unwrap();
    s.on_open();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert!(matches!(
        listing(&s, "ply"),
        Listing::Missing { found: false, .. }
    ));
    // Ctrl+r: asked again though nothing changed.
    s.reload(&[]);
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    assert_eq!((asked_version(), keys_ran(&d, "yoink")), (3, 3));
    let _ = std::fs::remove_dir_all(&d);
}

/// A product whose `--version` hangs is given up after 2 s and never
/// given `keys`; one whose `keys` hangs likewise; both are killed and the
/// others are listed long before.
#[test]
fn a_product_that_hangs_is_given_up_and_holds_nothing_back() {
    let d = crate::paths::test_dir("keys-hang");
    product(&d, "ply", "echo 'ply 3.25.0'", &prints(PLY_ROWS));
    product(&d, "tatami", "exec sleep 31.4159", "echo '{}'");
    product(&d, "yoink", "echo 'yoink 2.4.0'", "exec sleep 31.4158");
    let mut s = KeysSource::with(only_in(&d), own());
    let (wake, _) = counting();
    s.on_open();
    let start = Instant::now();
    s.visit(&[], "", &wake);
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "visit never waits: {:?}",
        start.elapsed()
    );
    let shown = texts(&s.rows_at(&[], 0, ""));
    assert!(shown.contains(&"tatami: asking…".to_string()), "{shown:?}");
    let done = settle(&mut s, Duration::from_secs(10));
    assert!(done["ply"] < done["tatami"], "{done:?}");
    assert!(done["tatami"] >= Duration::from_millis(1900), "{done:?}");
    assert!(done["yoink"] >= Duration::from_millis(1900), "{done:?}");
    assert!(
        matches!(listing(&s, "tatami"), Listing::Old { why, .. } if why.contains("--version did not answer"))
    );
    assert_eq!(keys_ran(&d, "tatami"), 0);
    assert!(
        matches!(listing(&s, "yoink"), Listing::Missing { found: true, why } if why.contains("2 s"))
    );
    assert!(matches!(listing(&s, "ply"), Listing::Rows(_)));
    for gone in ["sleep 31.4159", "sleep 31.4158"] {
        let left = std::process::Command::new("/usr/bin/pgrep")
            .args(["-f", gone])
            .output()
            .unwrap();
        assert!(
            left.stdout.is_empty(),
            "left behind: {}",
            String::from_utf8_lossy(&left.stdout)
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The real Pluck rows: every topic of the help, as the export says.
#[test]
fn pluck_lists_its_own_table_in_process() {
    let d = crate::paths::test_dir("keys-own");
    let mut s = KeysSource::with(only_in(&d), Arc::new(pluck_rows));
    s.on_open();
    let (wake, _) = counting();
    s.visit(&[], "", &wake);
    settle(&mut s, Duration::from_secs(10));
    let topics = texts(&s.rows_at(&[0], 0, ""));
    for t in [
        crate::keys::topic::MAIN,
        crate::keys::topic::NOTE_EDITOR,
        crate::keys::topic::KEYS,
        crate::keys::topic::HELP,
    ] {
        assert!(topics.iter().any(|x| x == t), "{t} in {topics:?}");
    }
    let hits = texts(&s.rows_at(&[], 0, "tuck"));
    assert!(
        hits[0].starts_with("pluck · Shared · Ctrl+Shift+h"),
        "{hits:?}"
    );
    assert_eq!(s.missing_lines().len(), PRODUCTS.len());
    let _ = std::fs::remove_dir_all(&d);
}

/// The real-data proof, run by hand: `PLUCK_KEYS_REAL="ply=/path,…"`
/// names each product's binary. With `PLUCK_KEYS_REAL_ANY=1` every
/// product needs 0.0.0 (a build from before its version bump still runs
/// `--version`, read, then is let through); without it the real gate
/// applies. Prints each product's version line, its listing and its row
/// count.
#[test]
#[ignore = "real binaries: PLUCK_KEYS_REAL=ply=/…,… cargo test real_exports -- --ignored --nocapture"]
fn real_exports() {
    let spec = std::env::var("PLUCK_KEYS_REAL").expect("PLUCK_KEYS_REAL");
    let bins: HashMap<String, PathBuf> = spec
        .split(',')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), PathBuf::from(v.trim())))
        .collect();
    let by_bin: HashMap<String, PathBuf> = PRODUCTS
        .iter()
        .filter_map(|s| bins.get(s.name).map(|p| (s.bin.to_string(), p.clone())))
        .collect();
    let mut s = KeysSource::with(
        Arc::new(move |bin: &str| by_bin.get(bin).cloned()),
        Arc::new(pluck_rows),
    );
    if std::env::var_os("PLUCK_KEYS_REAL_ANY").is_some() {
        s = s.needing(Version(0, 0, 0));
    }
    let (wake, _) = counting();
    s.on_open();
    s.visit(&[], "", &wake);
    let done = settle(&mut s, Duration::from_secs(30));
    eprintln!("REAL pluck (in-process): {} rows", s.pluck.len());
    for p in s.products() {
        let (_, out) = crate::command::run_with(
            &p.stamp.as_ref().map(|s| s.path.clone()).unwrap_or_default(),
            &["--version"],
            TIMEOUT,
            None,
            CAP,
        );
        let said = out.map(|o| o.text).unwrap_or_default();
        let what = match &p.listing {
            Listing::Rows(r) => format!("{} rows", r.len()),
            other => format!("{other:?}"),
        };
        eprintln!(
            "REAL {:<7} {:<28} {what}  ({:?})",
            p.name,
            said.lines().next().unwrap_or_default(),
            done.get(&p.name)
        );
    }
}
