//! 5.13: "gd does not open definitions; the keybind in help did nothing".
//! The go-to keys at the tab level, against the fake Python server
//! (`FAKE`; skipped without `python3`), a missing server binary, and
//! Groovy / shell buffers with no server at all: every answer lands
//! through `Tab::poll` alone - these tests never render - and every
//! outcome ends in a jump, a picker or a line saying why.
use super::*;

/// A deadline that only catches a hang; never the assertion.
const HANG: Duration = Duration::from_secs(60);

/// Poll (never render) until `done`; false after the hang-catcher.
fn until(tab: &mut EditorTab, done: impl Fn(&EditorTab) -> bool) -> bool {
    let end = Instant::now() + HANG;
    while Instant::now() < end {
        tab.poll();
        if done(tab) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// The Python file the fake server answers about, line by line (see
/// `FAKE`): 1 cross-file, 2 null (this file defines `target`), 3 an
/// error, 4 gated, 5 null with nothing anywhere.
const PY: &str = "def target():\n    return go()\ntarget()\nboom()\nslow()\nmissing()\n";

fn py_fixture(name: &str) -> Option<(Fx, PathBuf, PathBuf)> {
    if !have_python() {
        eprintln!("skipped: no python3");
        return None;
    }
    let f = fixture(name, Some(FAKE));
    let x = f.dir.join("x.py");
    let b = f.dir.join("b.fake");
    fs::write(&x, PY).unwrap();
    fs::write(&b, "foo();\n").unwrap();
    Some((f, x, b))
}

fn at(tab: &mut EditorTab, row: usize, col: usize) {
    tab.active_buffer_mut().unwrap().editor.cursor = edtui::Index2::new(row, col);
}

fn path_of(tab: &EditorTab) -> PathBuf {
    tab.active_buffer()
        .map(|b| b.path.clone())
        .unwrap_or_default()
}

/// The report's root cause: an answer that arrives after the key -
/// pyright cold, rust-analyzer indexing - is delivered by `poll` alone.
/// The server holds the answer until the test creates `gate`; nothing
/// renders.
#[test]
fn a_late_definition_lands_by_poll_alone() {
    let Some((mut f, x, b)) = py_fixture("late") else {
        return;
    };
    f.tab.open_path(&x);
    at(&mut f.tab, 4, 0);
    keys(&mut f.tab, "gd");
    assert_eq!(buf_status(&f.tab), "definition...");
    // The server cannot answer before the gate: polls change nothing.
    for _ in 0..20 {
        f.tab.poll();
    }
    assert_eq!(path_of(&f.tab), x, "no answer yet");
    fs::write(f.dir.join("gate"), "").unwrap();
    assert!(
        until(&mut f.tab, |t| path_of(t) == b),
        "the late answer never landed: {}",
        buf_status(&f.tab)
    );
    assert_eq!(f.tab.cursor(), Some((0, 3)));
    assert_eq!(
        f.tab.jump_entries(),
        vec![(x.clone(), 4, 0)],
        "the jump is recorded"
    );
    let _ = fs::remove_dir_all(&f.dir);
}

/// `K` too: the hover popup arrives through `poll`.
#[test]
fn hover_lands_by_poll_alone() {
    let Some((mut f, x, _b)) = py_fixture("hover") else {
        return;
    };
    f.tab.open_path(&x);
    at(&mut f.tab, 0, 4);
    key(&mut f.tab, KeyCode::Char('K'));
    assert_eq!(buf_status(&f.tab), "hover...");
    assert!(until(&mut f.tab, |t| t
        .active_buffer()
        .is_some_and(|b| b.hover.is_some())));
    let text = f
        .tab
        .active_buffer()
        .unwrap()
        .hover
        .as_ref()
        .unwrap()
        .text
        .clone();
    assert!(text.contains("the hover text"), "{text}");
    let _ = fs::remove_dir_all(&f.dir);
}

/// `gd` / `<leader> r d` cross-file, `gD` (a link answer), `gy` /
/// `<leader> r t`, and `<leader> r i` with two answers: the picker.
#[test]
fn definition_declaration_type_and_implementations() {
    let Some((mut f, x, b)) = py_fixture("family") else {
        return;
    };
    f.tab.open_path(&x);
    for (how, want) in [
        ("gd", (0, 0)),
        (" rd", (0, 0)),
        ("gD", (0, 2)),
        ("gy", (0, 1)),
        (" rt", (0, 1)),
    ] {
        f.tab.open_path(&x);
        at(&mut f.tab, 1, 11);
        keys(&mut f.tab, how);
        assert!(
            until(&mut f.tab, |t| path_of(t) == b),
            "{how}: {}",
            buf_status(&f.tab)
        );
        assert_eq!(f.tab.cursor(), Some(want), "{how}");
    }
    f.tab.open_path(&x);
    at(&mut f.tab, 1, 11);
    keys(&mut f.tab, " ri");
    assert!(
        until(&mut f.tab, |t| t.picker.is_some()),
        "{}",
        buf_status(&f.tab)
    );
    let p = f.tab.picker.as_ref().unwrap();
    assert_eq!(p.title, "implementation (2)");
    assert_eq!(p.items.len(), 2);
    key(&mut f.tab, KeyCode::Down);
    key(&mut f.tab, KeyCode::Enter);
    assert_eq!(path_of(&f.tab), b);
    let _ = fs::remove_dir_all(&f.dir);
}

/// A `null` answer: this file's declaration (the status names the
/// source and why); nothing anywhere: one line saying so; an error
/// answer: its message, after the same fallback.
#[test]
fn null_and_error_answers_fall_back_then_say_why() {
    let Some((mut f, x, _b)) = py_fixture("null") else {
        return;
    };
    f.tab.open_path(&x);
    at(&mut f.tab, 2, 0);
    keys(&mut f.tab, "gd");
    assert!(
        until(&mut f.tab, |t| t.cursor() == Some((0, 4))),
        "{}",
        buf_status(&f.tab)
    );
    assert_eq!(path_of(&f.tab), x);
    assert_eq!(
        buf_status(&f.tab),
        "definition (this file; the server had none)"
    );

    at(&mut f.tab, 5, 0);
    keys(&mut f.tab, "gd");
    let want =
        "no definition for `missing`: the server had none; not in this file or the code index";
    assert!(
        until(&mut f.tab, |t| buf_status(t) == want),
        "{}",
        buf_status(&f.tab)
    );
    assert_eq!(f.tab.cursor(), Some((5, 0)), "no jump");

    at(&mut f.tab, 3, 0);
    keys(&mut f.tab, "gd");
    assert!(
        until(&mut f.tab, |t| buf_status(t)
            .starts_with("no definition for `boom`")),
        "{}",
        buf_status(&f.tab)
    );
    let s = buf_status(&f.tab);
    assert!(s.contains("definition: ") && s.contains("boom"), "{s}");
    assert!(s.ends_with("not in this file or the code index"), "{s}");
    let _ = fs::remove_dir_all(&f.dir);
}

/// The language server's binary is not installed (pyright on a work
/// machine without it): `gd` names the binary, after the fallback.
#[test]
fn a_missing_server_binary_is_named() {
    let dir = scratch_dir("missing-bin");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut lsp = LspManager::new(rt.handle().clone());
    lsp.set_spec_override(Some(ServerSpec {
        language_id: "python",
        program: "kludge-no-such-pyright",
        args: &[],
        root_markers: &[],
    }));
    let mut tab = EditorTab::new(
        Arc::new(lsp),
        Arc::new(Config::default()),
        Arc::new(MemKv::default()),
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    let x = dir.join("x.py");
    fs::write(&x, PY).unwrap();
    tab.open_path(&x);
    at(&mut tab, 5, 0);
    keys(&mut tab, "gd");
    let want = "no definition for `missing`: no language server: kludge-no-such-pyright not on PATH; not in this file or the code index";
    assert!(
        until(&mut tab, |t| buf_status(t) == want),
        "{}",
        buf_status(&tab)
    );
    // And the buffer's own declarations still work without a server.
    at(&mut tab, 2, 0);
    keys(&mut tab, "gd");
    assert!(
        until(&mut tab, |t| t.cursor() == Some((0, 4))),
        "{}",
        buf_status(&tab)
    );
    assert_eq!(
        buf_status(&tab),
        "definition (this file; no language server: kludge-no-such-pyright not on PATH)"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Groovy (a Jenkinsfile) and shell have no server: `gd` jumps through
/// the buffer's own declarations, then through the code index (built
/// here into the tab's store); a name declared twice opens the picker.
#[test]
fn no_server_files_jump_by_scan_then_by_the_code_index() {
    use kludge_kg::{HashEmbedder, Index};
    let dir = scratch_dir("noserver");
    fs::write(
        dir.join("Jenkinsfile"),
        "def deploy(env) {\n  sh 'make'\n}\n\nnode {\n  deploy('prod')\n}\n",
    )
    .unwrap();
    fs::write(dir.join("release.sh"), "release() {\n  echo go\n}\n").unwrap();
    fs::write(dir.join("common.sh"), "helper() {\n  :\n}\n").unwrap();
    fs::write(dir.join("other.sh"), "helper() {\n  true\n}\n").unwrap();
    fs::write(dir.join("main.sh"), "#!/bin/sh\nrelease\nhelper\nnowhere\n").unwrap();
    let store = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let ix = Index::new(
        store.clone(),
        store.clone(),
        Arc::new(HashEmbedder),
        kludge_config::CoderIndexConfig::default(),
    );
    ix.index_repo(&dir).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        store,
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );

    // Groovy: the scan of the buffer itself.
    let jf = dir.join("Jenkinsfile");
    tab.open_path(&jf);
    tab.current_project_root = Some(dir.clone());
    at(&mut tab, 5, 2);
    assert_eq!(
        tab.active_buffer().unwrap().word_under_cursor(),
        "deploy",
        "the fixture's cursor"
    );
    keys(&mut tab, "gd");
    assert!(
        until(&mut tab, |t| t.cursor() == Some((0, 4))),
        "{}",
        buf_status(&tab)
    );
    assert_eq!(
        buf_status(&tab),
        "definition (this file; no language server for this file)"
    );

    // Shell: another file, through the code index.
    let main = dir.join("main.sh");
    tab.open_path(&main);
    at(&mut tab, 1, 0);
    keys(&mut tab, "gd");
    assert!(
        until(&mut tab, |t| path_of(t) == dir.join("release.sh")),
        "{}",
        buf_status(&tab)
    );
    assert_eq!(tab.cursor(), Some((0, 0)));
    assert_eq!(
        buf_status(&tab),
        "definition (code index; no language server for this file)"
    );
    keys(&mut tab, " [");
    assert_eq!(path_of(&tab), main, "the jump went on the jump list");

    // Two declarations: the picker, titled with the source.
    at(&mut tab, 2, 0);
    keys(&mut tab, "gd");
    assert!(
        until(&mut tab, |t| t.picker.is_some()),
        "{}",
        buf_status(&tab)
    );
    let p = tab.picker.as_ref().unwrap();
    assert_eq!(
        p.title,
        "definition (code index; no language server for this file, 2)"
    );
    let mut details: Vec<String> = p.items.iter().map(|i| i.detail.clone()).collect();
    details.sort();
    assert_eq!(details, vec!["common.sh:1", "other.sh:1"]);
    key(&mut tab, KeyCode::Esc);

    // Nowhere: one line, and why.
    at(&mut tab, 3, 0);
    keys(&mut tab, "gd");
    let want = "no definition for `nowhere`: no language server for this file; not in this file or the code index";
    assert!(
        until(&mut tab, |t| buf_status(t) == want),
        "{}",
        buf_status(&tab)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `gf`: a relative name beside the file, `path:line:col`, the project
/// root, a missing name and a directory.
#[test]
fn gf_opens_the_file_under_the_cursor() {
    let mut f = fixture("gf", None);
    let sub = f.dir.join("src");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("util.py"), "a\nb\n    c = 1\n").unwrap();
    fs::write(f.dir.join("README.md"), "# r\n").unwrap();
    let main = sub.join("main.txt");
    fs::write(
        &main,
        "see util.py\nat util.py:3:5\nread README.md\nno such.txt\ndir src/\n",
    )
    .unwrap();
    f.tab.open_path(&main);
    f.tab.current_project_root = Some(f.dir.clone());
    at(&mut f.tab, 0, 5);
    keys(&mut f.tab, "gf");
    assert_eq!(path_of(&f.tab), sub.join("util.py"), "beside the file");
    keys(&mut f.tab, " [");
    assert_eq!(path_of(&f.tab), main, "on the jump list");
    at(&mut f.tab, 1, 4);
    keys(&mut f.tab, "gf");
    assert_eq!(path_of(&f.tab), sub.join("util.py"));
    assert_eq!(f.tab.cursor(), Some((2, 4)), "line 3, column 5");
    f.tab.open_path(&main);
    at(&mut f.tab, 2, 6);
    keys(&mut f.tab, "gf");
    assert_eq!(path_of(&f.tab), f.dir.join("README.md"), "the project root");
    f.tab.open_path(&main);
    at(&mut f.tab, 3, 3);
    keys(&mut f.tab, "w");
    keys(&mut f.tab, "gf");
    assert_eq!(path_of(&f.tab), main);
    assert!(
        buf_status(&f.tab).starts_with("gf: no file `such.txt`"),
        "{}",
        buf_status(&f.tab)
    );
    at(&mut f.tab, 4, 4);
    keys(&mut f.tab, "gf");
    assert_eq!(buf_status(&f.tab), "gf: src/ is a directory");
    let _ = fs::remove_dir_all(&f.dir);
}

/// `gx`: the URL goes to the OS opener - a fake one on the session's
/// sandboxed `PATH` (never the real `open`) - detached, with the child
/// env; its report lands in `poll`.
#[cfg(unix)]
#[test]
fn gx_hands_the_url_to_the_opener_on_the_session_path() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = fixture("gx", None);
    let bin = f.dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let out = f.dir.join("opened.txt");
    let opener = bin.join(kludge_buffer::markdown::os_opener());
    fs::write(
        &opener,
        format!("#!/bin/sh\necho \"$@\" > {}\n", out.display()),
    )
    .unwrap();
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o755)).unwrap();
    f.tab
        .ctx
        .set_child_env(vec![("PATH".into(), bin.display().to_string())]);
    let a = f.dir.join("a.md");
    fs::write(&a, "docs: https://example.com/a?b=1.\n").unwrap();
    f.tab.open_path(&a);
    at(&mut f.tab, 0, 10);
    keys(&mut f.tab, "gx");
    assert!(until(&mut f.tab, |t| !t.url_launch_pending()));
    let status = f.tab.status.clone().map(|s| s.0).unwrap_or_default();
    assert_eq!(
        status,
        format!(
            "opened https://example.com/a?b=1 in {}",
            kludge_buffer::markdown::os_opener()
        )
    );
    let end = Instant::now() + HANG;
    let argv = loop {
        if let Ok(t) = fs::read_to_string(&out)
            && t.ends_with('\n')
        {
            break t;
        }
        assert!(Instant::now() < end, "the opener never ran");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(argv.trim(), "https://example.com/a?b=1");
    let _ = fs::remove_dir_all(&f.dir);
}

/// Case operators through the tab (`.` and one undo step included).
#[test]
fn case_operators_through_the_tab() {
    let mut f = fixture("case", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "make it loud\nquiet\n").unwrap();
    f.tab.open_path(&a);
    keys(&mut f.tab, "gUiw");
    assert_eq!(active_text(&f.tab), "MAKE it loud\nquiet\n");
    keys(&mut f.tab, "w.");
    assert_eq!(active_text(&f.tab), "MAKE IT loud\nquiet\n");
    keys(&mut f.tab, "jg~~");
    assert_eq!(active_text(&f.tab), "MAKE IT loud\nQUIET\n");
    keys(&mut f.tab, "u");
    assert_eq!(active_text(&f.tab), "MAKE IT loud\nquiet\n");
    keys(&mut f.tab, "kVu");
    assert_eq!(active_text(&f.tab), "make it loud\nquiet\n");
    let _ = fs::remove_dir_all(&f.dir);
}

/// The `g` level of the which-key sheet: shown while `g` waits, listing
/// every `g` key the grammar runs.
#[test]
fn the_g_level_has_a_which_key_sheet() {
    let mut f = fixture("g-sheet", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "x\n").unwrap();
    f.tab.open_path(&a);
    assert!(f.tab.which_key().is_none());
    keys(&mut f.tab, "g");
    let sheet = f.tab.which_key().expect("the g sheet");
    assert_eq!(sheet.level, "g");
    let mut got: Vec<&str> = sheet.entries.iter().map(|e| e.key.as_str()).collect();
    got.sort_unstable();
    let mut want: Vec<&str> = kludge_buffer::vim::G_KEYS.to_vec();
    want.sort_unstable();
    assert_eq!(got, want, "the sheet and the buffer's g chord agree");
    key(&mut f.tab, KeyCode::Esc);
    assert!(f.tab.which_key().is_none());
    let _ = fs::remove_dir_all(&f.dir);
}

/// Measurement (not a gate): the poll that runs the no-server fallback
/// on a 10,000-line Python buffer (2,000 functions, the definition at
/// the top, the call at the bottom: the whole text scanned), and an idle
/// poll with 20 buffers open (each `refresh_lsp` is a few `try_recv`s).
/// `cargo test --release -p kludge-tab-editor probe_goto -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn probe_goto_fallback_and_idle_poll() {
    let dir = scratch_dir("probe-goto");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut lsp = LspManager::new(rt.handle().clone());
    lsp.set_spec_override(Some(ServerSpec {
        language_id: "python",
        program: "kludge-no-such-pyright",
        args: &[],
        root_markers: &[],
    }));
    let mut tab = EditorTab::new(
        Arc::new(lsp),
        Arc::new(Config::default()),
        Arc::new(MemKv::default()),
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    let mut src = String::new();
    for i in 0..2000 {
        src.push_str(&format!(
            "def f{i}(x):\n    y = x + {i}\n    return y\n\n\n"
        ));
    }
    src.push_str("f0(1)\n");
    for i in 0..20 {
        let p = dir.join(format!("m{i}.py"));
        fs::write(&p, &src).unwrap();
        tab.open_path(&p);
    }
    assert!(until(&mut tab, |t| {
        t.active_buffer()
            .and_then(|b| b.lsp.as_ref())
            .is_some_and(|d| d.server_failure().is_some())
    }));
    let mut idle = Vec::new();
    for _ in 0..200 {
        let t = Instant::now();
        tab.poll();
        idle.push(t.elapsed());
    }
    idle.sort();
    let mut fall = Vec::new();
    for _ in 0..10 {
        at(&mut tab, 10_000, 0);
        keys(&mut tab, "gd");
        let t = Instant::now();
        tab.poll();
        fall.push(t.elapsed());
        assert_eq!(tab.cursor(), Some((0, 4)), "{}", buf_status(&tab));
    }
    fall.sort();
    println!(
        "PROBE gd fallback, 10k-line py, 20 buffers: poll median {:?} max {:?} | idle poll median {:?} p99 {:?}",
        fall[5], fall[9], idle[100], idle[197]
    );
    let _ = fs::remove_dir_all(&dir);
}
