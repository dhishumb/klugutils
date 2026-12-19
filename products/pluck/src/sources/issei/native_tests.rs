//! 3.56.0: python + rust (`native.rs`): the row, the chooser, the
//! prerequisite line, the version gate and the start's footer, over a
//! fake Issei whose `list --json` gives demo-shop's `api` a `native`, and
//! a fake Kludge that answers `--version` and `debug --native-check
//! --json` (stdout whatever the exit code, as the real one).

use super::*;

/// Kludge 8.21.0's check when lldb-dap is not there yet (exit 1).
const WILL_INSTALL: &str = r#"{"ready":false,"state":"will-install","adapter":null,"from":null,"line":"rust debugging: lldb-dap will be installed on first debug (brew install lldb)","install":"brew install lldb","blocked":null}"#;
const READY: &str = r#"{"ready":true,"state":"ready","adapter":"/opt/homebrew/opt/llvm/bin/lldb-dap","from":"PATH","line":"rust debugging: ready (/opt/homebrew/opt/llvm/bin/lldb-dap from PATH)","install":null,"blocked":null}"#;
const BLOCKED: &str = r#"{"ready":false,"state":"blocked","adapter":null,"from":null,"line":"rust debugging is off: run `sudo DevToolsSecurity -enable` once (macOS asks before a debugger may attach)","install":null,"blocked":"developer-mode"}"#;
const WILL_INSTALL_LINE: &str =
    "rust debugging: lldb-dap will be installed on first debug (brew install lldb)";

/// `kludge --version` and `kludge debug --native-check --json`.
struct KludgeNative {
    version: &'static str,
    check: (i32, &'static str),
    calls: Mutex<Vec<Vec<String>>>,
}

impl KludgeNative {
    fn checks(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.iter().any(|a| a == "--native-check"))
            .count()
    }
}

impl Runner for KludgeNative {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["--version"] => out(0, self.version),
            ["debug", "--native-check", "--json"] => out(self.check.0, self.check.1),
            _ => out(0, ""),
        }
    }
}

/// LIST_DEBUG with demo-shop's `api` (debugpy) native, as Issei 7.4.0
/// lists it.
fn native_list() -> &'static str {
    let mut v: serde_json::Value = serde_json::from_str(LIST_DEBUG).unwrap();
    for p in v.as_array_mut().unwrap() {
        for a in p["apps"].as_array_mut().unwrap() {
            a["native_debug"] = "auto".into();
            a["native"] = serde_json::Value::Null;
        }
    }
    v[0]["apps"][0]["native"] = serde_json::json!({
        "crates": ["shop_core"], "modules": ["shop_core._native"],
        "symbols": "yes", "by": "venv"
    });
    Box::leak(v.to_string().into_boxed_str())
}

/// Issei and Kludge at these versions, the native list, Run loaded, and
/// Kludge's check answered (when it is asked at all).
fn native_source(
    issei: &'static str,
    kludge: Option<&'static str>,
    check: (i32, &'static str),
) -> (IsseiSource, Arc<KludgeNative>) {
    native_source_with(issei, kludge, check, None, None)
}

/// The same with Issei's settings (`editor-command`) and the home the
/// editors' extension folders are looked for in.
fn native_source_with(
    issei: &'static str,
    kludge: Option<&'static str>,
    check: (i32, &'static str),
    settings: Option<Vec<(String, String)>>,
    home: Option<PathBuf>,
) -> (IsseiSource, Arc<KludgeNative>) {
    let (mut k, f, _p) = with_ply(issei, "ply 3.29.0\n", PLY_LS);
    *f.list.lock().unwrap() = Some(native_list());
    *f.settings.lock().unwrap() = settings;
    k.native_home = home;
    let kl = Arc::new(KludgeNative {
        version: kludge.unwrap_or(""),
        check,
        calls: Mutex::new(Vec::new()),
    });
    k.kludge = kludge.map(|_| (PathBuf::from("/x/kludge"), kl.clone() as Arc<dyn Runner>));
    *k.kludge_version.lock().unwrap() = None;
    k.events_dir = Some(scratch_events("native"));
    settle(&mut k, &[2], |k| {
        !loading(k, &[2])
            && k.debug_gate() != Err(debug::CHECKING.to_string())
            // Issei's editor read first (the way), unless the versions
            // keep the route shut (an older Issei is not asked).
            && (k.native_way() != native::Way::Unknown
                || k.native_versions().is_some_and(|v| v.is_err()))
            && (k.native_answer().is_some() || k.kludge.is_none() || !k.native_route())
    });
    (k, kl)
}

/// The Run level's rows from demo-shop's on: its row, then what follows.
fn shop_and_next(k: &mut IsseiSource) -> (Row, Option<Row>) {
    let rows = level(k, &[2]);
    let at = rows
        .iter()
        .position(|r| matches!(r, Row::Node { text, .. } if text == "demo-shop"))
        .expect("demo-shop's row");
    (rows[at].clone(), rows.get(at + 1).cloned())
}

fn dim_hint(r: &Option<Row>) -> Option<String> {
    match r {
        Some(Row::Node {
            dim: true, hint, ..
        }) => Some(hint.clone()),
        _ => None,
    }
}

#[test]
fn list_and_debug_ready_read_native_loosely() {
    let projects = parse::projects(native_list()).unwrap();
    let api = &projects[0].apps[0];
    assert!(api.is_native());
    assert_eq!(api.native_debug.as_deref(), Some("auto"));
    assert_eq!(
        api.native.as_ref().unwrap().words(),
        "crate shop_core (symbols yes, by venv)"
    );
    assert!(!projects[0].apps[1].is_native(), "null is a plain app");
    // Absent (an older Issei) or of another shape: no native, and the
    // listing is still read.
    let mut v: serde_json::Value = serde_json::from_str(LIST_DEBUG).unwrap();
    v[0]["apps"][0]["native"] = "yes".into();
    v[0]["apps"][1]["native"] = serde_json::json!([1, 2]);
    let p = parse::projects(&v.to_string()).unwrap();
    assert!(!p[0].apps[0].is_native() && !p[0].apps[1].is_native());
    assert!(!parse::projects(LIST_DEBUG).unwrap()[0].apps[0].is_native());
    // The app's detail says it.
    assert!(
        api.text(&projects[0], None)
            .contains("rust        crate shop_core (symbols yes, by venv)")
    );
    // debug_ready: the object, null, absent, another shape.
    let ready = |native: &str| {
        let line = format!(
            r#"{{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"cwd":"/w/api"{native}}}"#
        );
        match debug::event(&line) {
            Some(debug::Event::Ready(r)) => r,
            e => panic!("{e:?}"),
        }
    };
    let r = ready(
        r#","native":{"python_pid":4242,"crates":["shop_core"],"modules":[],"symbols":"yes","by":"venv"}"#,
    );
    assert_eq!(r.native.as_ref().and_then(|n| n.python_pid), Some(4242));
    assert_eq!(r.native.unwrap().crates, ["shop_core"]);
    let r =
        ready(r#","native":{"python_pid":null,"crates":[],"symbols":"unknown","by":"setting"}"#);
    assert_eq!(r.native.map(|n| n.python_pid), Some(None));
    assert_eq!(ready(r#","native":null"#).native, None);
    assert_eq!(ready("").native, None);
    assert_eq!(ready(r#","native":"lldb""#).native, None);
    assert_eq!(ready(r#","native":{"python_pid":"x"}"#).native, None);
}

#[test]
fn the_row_says_python_and_rust_and_the_line_under_it_what_is_missing() {
    let (mut k, kl) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (1, WILL_INSTALL));
    let (shop, next) = shop_and_next(&mut k);
    assert!(
        hint_of(&shop).ends_with(" · debug python + rust"),
        "{}",
        hint_of(&shop)
    );
    assert_eq!(dim_hint(&next).as_deref(), Some(WILL_INSTALL_LINE));
    // The rows of another project: as before.
    let web = run_row(&mut k, "demo-web");
    assert!(
        !hint_of(&web).contains("python + rust"),
        "{}",
        hint_of(&web)
    );
    // The chooser: api is `debug python + rust`, web stays `debug`, the
    // line last.
    assert_eq!(k.debug(node_of_row(&shop), &waker()), DebugGo::Choose);
    let rows = level(&mut k, &[2, CHOOSE]);
    assert_eq!(
        rows.iter().take(4).map(tag_of).collect::<Vec<_>>(),
        [
            "debug python + rust",
            "debug",
            "run (no debugger)",
            "run (no debugger)"
        ]
    );
    assert_eq!(
        dim_hint(&rows.last().cloned()).as_deref(),
        Some(WILL_INSTALL_LINE)
    );
    // api left to run: no row of the chooser nor the Run row says it.
    assert_eq!(k.toggle_debug(id_of(&rows[0])).as_deref(), Some("api: run"));
    assert_eq!(tag_of(&level(&mut k, &[2, CHOOSE])[0]), "run");
    let (shop, next) = shop_and_next(&mut k);
    assert!(
        !hint_of(&shop).contains("python + rust"),
        "{}",
        hint_of(&shop)
    );
    assert_eq!(dim_hint(&next), None);
    // Asked once for the whole run, however many visits.
    for _ in 0..5 {
        k.visit(&[2], "", &waker());
    }
    assert_eq!(kl.checks(), 1);
}

#[test]
fn ready_says_nothing_more_and_blocked_says_why() {
    let (mut k, _) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (0, READY));
    let (shop, next) = shop_and_next(&mut k);
    assert!(hint_of(&shop).ends_with(" · debug python + rust"));
    assert_eq!(dim_hint(&next), None, "ready: no line");
    let (mut k, _) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (1, BLOCKED));
    let (_, next) = shop_and_next(&mut k);
    assert_eq!(
        dim_hint(&next).as_deref(),
        Some(
            "rust debugging is off: run `sudo DevToolsSecurity -enable` once (macOS asks before a debugger may attach)"
        )
    );
}

#[test]
fn a_failed_check_or_no_kludge_leaves_no_line_and_breaks_nothing() {
    // Exit 2 (a Kludge without the flag), or not its JSON: no line; the
    // row still says python + rust (Kludge's version has the route).
    for check in [
        (2, "kludge: debug: unknown flag --native-check"),
        (1, "oops"),
    ] {
        let (mut k, kl) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), check);
        assert_eq!(k.native_answer(), Some(None), "{check:?}");
        let (shop, next) = shop_and_next(&mut k);
        assert!(hint_of(&shop).ends_with(" · debug python + rust"));
        assert_eq!(dim_hint(&next), None, "{check:?}");
        assert_eq!(kl.checks(), 1);
    }
    // No Kludge at all: the row as before, nothing asked.
    let (mut k, kl) = native_source("issei 7.4.0\n", None, (0, READY));
    let (shop, next) = shop_and_next(&mut k);
    assert!(
        !hint_of(&shop).contains("python + rust"),
        "{}",
        hint_of(&shop)
    );
    assert_eq!(dim_hint(&next), None);
    assert_eq!(kl.checks(), 0);
}

#[test]
fn an_older_kludge_or_issei_keeps_the_row_and_the_footer_names_the_version() {
    for (issei, kludge, why) in [
        (
            "issei 7.4.0\n",
            "kludge 8.20.1",
            "Kludge 8.21.0 debugs the Rust side too (this is 8.20.1)",
        ),
        (
            "issei 7.3.0\n",
            "kludge 8.21.0",
            "the Rust side needs Issei 7.4.0 (this is 7.3.0)",
        ),
    ] {
        let (mut k, kl) = native_source(issei, Some(kludge), (1, WILL_INSTALL));
        let (shop, next) = shop_and_next(&mut k);
        assert!(
            !hint_of(&shop).contains("python + rust"),
            "{}",
            hint_of(&shop)
        );
        assert_eq!(dim_hint(&next), None);
        assert_eq!(kl.checks(), 0, "no check below Kludge 8.21.0 / Issei 7.4.0");
        assert_eq!(k.debug(node_of_row(&shop), &waker()), DebugGo::Choose);
        assert_eq!(tag_of(&level(&mut k, &[2, CHOOSE])[0]), "debug");
        assert_eq!(
            k.debug_start(node_of_row(&shop), &waker()),
            DebugGo::Started
        );
        let said = k.take_status().unwrap_or_default();
        assert!(
            said.starts_with("debug - demo-shop: starting in Ply…")
                && said.ends_with(&format!(" · {why}")),
            "{said}"
        );
    }
}

#[test]
fn the_start_footer_carries_the_line_and_debug_editor_editor_turns_it_off() {
    let (mut k, _) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (1, WILL_INSTALL));
    let shop = shop_and_next(&mut k).0;
    k.debug(node_of_row(&shop), &waker());
    k.debug_start(node_of_row(&shop), &waker());
    let said = k.take_status().unwrap_or_default();
    assert!(said.ends_with(&format!(" · {WILL_INSTALL_LINE}")), "{said}");
    // Config `debug_editor = editor`: VS Code's route; the row and the
    // chooser as before (Issei's launch.json has the compound).
    let (mut k, _) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (1, WILL_INSTALL));
    k.set_debug_editor("editor");
    let (shop, next) = shop_and_next(&mut k);
    assert!(!hint_of(&shop).contains("python + rust"));
    assert_eq!(dim_hint(&next), None);
}

#[test]
fn the_editor_route_names_issei_compound_for_a_native_app() {
    let mut r = debug::Ready {
        app: "shop/api".into(),
        cwd: "/w/api".into(),
        port: 5678,
        adapter: "debugpy".into(),
        entry: None,
        native: None,
    };
    assert_eq!(editor::native_line(&r, "dev", "VS Code"), "");
    r.native = Some(debug::ReadyNative::default());
    assert_eq!(
        editor::native_line(&r, "dev", "VS Code"),
        "  Python and Rust together: run \"issei: api python + rust (dev)\" in VS Code\n"
    );
    assert!(editor::native_line(&r, "", "code").contains("(local)"));
}

/// A scratch home, with CodeLLDB in VS Code's extensions when `codelldb`.
fn scratch_home(tag: &str, codelldb: bool) -> PathBuf {
    let h = std::env::temp_dir().join(format!("pluck-native-home-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&h);
    std::fs::create_dir_all(h.join(".vscode/extensions/ms-python.debugpy-2025.1.0")).unwrap();
    if codelldb {
        std::fs::create_dir_all(h.join(".vscode/extensions/vadimcn.vscode-lldb-1.11.4")).unwrap();
    }
    h
}

fn editor_is(command: &str) -> Option<Vec<(String, String)>> {
    Some(vec![("editor-command".to_string(), command.to_string())])
}

/// 3.56.0 (b): Issei's editor is VS Code (config `debug_editor` auto):
/// the Rust side goes through CodeLLDB and Issei's compound, not
/// Kludge's lldb-dap - the row still says python + rust, the line names
/// CodeLLDB while its extension folder is missing and nothing once it is
/// there, and Kludge's check is never asked. Another editor (Zed): no
/// python + rust, no line.
#[test]
fn vs_code_as_isseis_editor_names_codelldb_not_lldb_dap() {
    let home = scratch_home("vscode", false);
    let (mut k, kl) = native_source_with(
        "issei 7.4.0\n",
        Some("kludge 8.21.0"),
        (1, WILL_INSTALL),
        editor_is("code"),
        Some(home.clone()),
    );
    assert_eq!(k.native_way(), native::Way::Vscode("VS Code".into()));
    let (shop, next) = shop_and_next(&mut k);
    assert!(hint_of(&shop).ends_with(" · debug python + rust"));
    let line = dim_hint(&next).expect("the CodeLLDB line");
    assert_eq!(
        line,
        "rust debugging in VS Code: install the CodeLLDB extension (vadimcn.vscode-lldb), then start `issei: <app> python + rust` in Run and Debug"
    );
    assert!(
        !line.contains("lldb-dap") && !line.contains("brew"),
        "{line}"
    );
    assert_eq!(kl.checks(), 0, "Kludge's check is not VS Code's business");
    // The start's footer says the same.
    k.debug(node_of_row(&shop), &waker());
    k.debug_start(node_of_row(&shop), &waker());
    let said = k.take_status().unwrap_or_default();
    assert!(said.ends_with(&format!(" · {line}")), "{said}");
    let _ = std::fs::remove_dir_all(&home);

    // CodeLLDB installed: no line.
    let home = scratch_home("vscode-ok", true);
    let (mut k, kl) = native_source_with(
        "issei 7.4.0\n",
        Some("kludge 8.21.0"),
        (1, WILL_INSTALL),
        editor_is("/usr/local/bin/code"),
        Some(home.clone()),
    );
    let (shop, next) = shop_and_next(&mut k);
    assert!(hint_of(&shop).ends_with(" · debug python + rust"));
    assert_eq!(dim_hint(&next), None);
    assert_eq!(kl.checks(), 0);

    // Zed: Pluck cannot say how its Rust side is debugged.
    let (mut k, kl) = native_source_with(
        "issei 7.4.0\n",
        Some("kludge 8.21.0"),
        (1, WILL_INSTALL),
        editor_is("zed"),
        Some(home.clone()),
    );
    assert_eq!(k.native_way(), native::Way::Other);
    let (shop, next) = shop_and_next(&mut k);
    assert!(
        !hint_of(&shop).contains("python + rust"),
        "{}",
        hint_of(&shop)
    );
    assert_eq!(dim_hint(&next), None);
    assert_eq!(kl.checks(), 0);

    // Kludge as Issei's editor: Kludge's way, its check and its line.
    let (mut k, kl) = native_source_with(
        "issei 7.4.0\n",
        Some("kludge 8.21.0"),
        (1, WILL_INSTALL),
        editor_is("/x/kl"),
        Some(home.clone()),
    );
    assert_eq!(k.native_way(), native::Way::Kludge);
    let (_, next) = shop_and_next(&mut k);
    assert_eq!(dim_hint(&next).as_deref(), Some(WILL_INSTALL_LINE));
    assert_eq!(kl.checks(), 1);
    let _ = std::fs::remove_dir_all(&home);
}

/// `native::way` over every config value and editor answer.
#[test]
fn the_way_follows_debug_editor_and_isseis_editor() {
    use native::Way;
    let ed = |c: Result<&str, &str>| native::EditorAnswer {
        command: c.map(str::to_string).map_err(str::to_string),
        codelldb: false,
    };
    assert_eq!(native::way("kludge", None), Way::Kludge);
    assert_eq!(native::way("auto", None), Way::Unknown);
    assert_eq!(native::way("editor", None), Way::Unknown);
    assert_eq!(native::way("auto", Some(&ed(Ok("")))), Way::Kludge);
    assert_eq!(
        native::way("auto", Some(&ed(Err("no such key")))),
        Way::Kludge
    );
    assert_eq!(native::way("auto", Some(&ed(Ok("kludge")))), Way::Kludge);
    assert_eq!(
        native::way("auto", Some(&ed(Ok("code --wait")))),
        Way::Vscode("VS Code".into())
    );
    assert_eq!(
        native::way("auto", Some(&ed(Ok("cursor")))),
        Way::Vscode("Cursor".into())
    );
    assert_eq!(native::way("auto", Some(&ed(Ok("nvim")))), Way::Other);
    assert_eq!(native::way("editor", Some(&ed(Ok("")))), Way::Other);
    assert_eq!(native::way("editor", Some(&ed(Err("x")))), Way::Other);
    assert_eq!(
        native::way("editor", Some(&ed(Ok("codium")))),
        Way::Vscode("VSCodium".into())
    );
}

/// 3.56.0 (c): an answer that was not ready is asked again when the
/// source opens (an install made since clears the line without
/// restarting Pluck), at most once per `REASK_EVERY`; a ready one is
/// kept.
#[test]
fn a_not_ready_answer_is_asked_again_when_the_source_opens() {
    let (mut k, kl) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (1, WILL_INSTALL));
    let (_, next) = shop_and_next(&mut k);
    assert_eq!(dim_hint(&next).as_deref(), Some(WILL_INSTALL_LINE));
    assert_eq!(kl.checks(), 1);
    // lldb-dap installed meanwhile: Kludge now answers ready.
    let kl2 = Arc::new(KludgeNative {
        version: "kludge 8.21.0",
        check: (0, READY),
        calls: Mutex::new(Vec::new()),
    });
    k.kludge = Some((PathBuf::from("/x/kludge"), kl2.clone() as Arc<dyn Runner>));
    let t0 = Instant::now();
    k.native_reask(t0);
    assert_eq!(k.native_answer(), None, "dropped: asked on the next frame");
    settle(&mut k, &[2], |k| k.native_answer().is_some());
    assert_eq!(kl2.checks(), 1);
    let (_, next) = shop_and_next(&mut k);
    assert_eq!(dim_hint(&next), None, "ready now: the line is gone");
    // A ready answer is kept, however long after.
    k.native_reask(t0 + native::REASK_EVERY * 2);
    assert!(k.native_answer().is_some(), "a ready answer is kept");

    // Not ready: asked again once, then not again within the cap.
    let (mut k, kl) = native_source("issei 7.4.0\n", Some("kludge 8.21.0"), (1, BLOCKED));
    let t0 = Instant::now();
    k.native_reask(t0);
    assert_eq!(k.native_answer(), None);
    settle(&mut k, &[2], |k| k.native_answer().is_some());
    assert_eq!(kl.checks(), 2);
    k.native_reask(t0 + Duration::from_secs(1));
    assert!(
        k.native_answer().is_some(),
        "capped: kept within REASK_EVERY"
    );
    k.native_reask(t0 + native::REASK_EVERY);
    assert_eq!(k.native_answer(), None, "after REASK_EVERY: asked again");
}
