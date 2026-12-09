//! `<leader> w l` (8.14): the workspace list, through the tab's keys.
//! Two tabs over one store stand for two sessions of one server; the
//! server-level proof with two live sessions is kludge-core's
//! `server::tests::the_workspace_list_marks_another_live_session`.
use super::debug_set_tests::{
    active_path_row, arg, closed_port, feed, fixture, front, open_set, status, tab_over,
    tab_sharing,
};
use super::*;

fn key(tab: &mut EditorTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// The list's rows as drawn: `label  detail`, after the filter.
fn rows(tab: &EditorTab) -> Vec<String> {
    let p = tab.picker.as_ref().expect("the list is open");
    p.visible()
        .iter()
        .map(|it| format!("{}  {}", it.label, it.detail))
        .collect()
}

/// The fixture's dir made one project (`.git`), so every file of it is
/// one auto-workspace, `.proj<dir>`, whose name is returned.
fn one_project(dir: &Path) -> String {
    fs::create_dir_all(dir.join(".git")).unwrap();
    format!(".proj{}", dir.display())
}

fn dimmed(tab: &EditorTab) -> Vec<bool> {
    let p = tab.picker.as_ref().expect("the list is open");
    (0..p.items.len()).map(|i| p.is_dimmed(i)).collect()
}

/// Picker open on `w l`, filter, `Enter` switches, `Esc` closes, the
/// which-key sheet has `l`, the footer says what Enter does.
#[test]
fn the_list_opens_filters_switches_and_closes() {
    let mut fx = fixture("wl-basic");
    let dir = fx.dir.clone();
    one_project(&dir);
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.workspace_save("beta");
    fx.tab.open_path(&dir.join("api/app.py"));
    fx.tab.workspace_save("alpha");
    let sheet = leader_sheet(' ', false, &["w"]);
    assert!(
        sheet
            .entries
            .iter()
            .any(|e| e.key == "l" && e.desc == "list workspaces"),
        "the which-key sheet lists l"
    );
    feed(&mut fx.tab, " wl");
    assert!(fx.tab.ws_list_open);
    assert_eq!(fx.tab.picker.as_ref().unwrap().title, "workspaces");
    assert_eq!(
        rows(&fx.tab),
        vec!["alpha  2 buffers  (current)", "beta  1 buffer"]
    );
    assert_eq!(
        fx.tab
            .picker
            .as_ref()
            .unwrap()
            .current()
            .map(|i| i.label.as_str()),
        Some("alpha"),
        "the current row is selected"
    );
    // Drawn: the title, the rows, the footer; ASCII only.
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let buf = term
        .draw(|f| fx.tab.render(f, f.area()))
        .unwrap()
        .buffer
        .clone();
    let screen: String = (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
                + "\n"
        })
        .collect();
    assert!(screen.contains(" workspaces (2/2) "), "{screen}");
    assert!(screen.contains("> alpha  2 buffers  (current)"), "{screen}");
    assert!(screen.contains("Enter switch  Esc close"), "{screen}");
    // Filter.
    feed(&mut fx.tab, "beta");
    assert_eq!(rows(&fx.tab), vec!["beta  1 buffer"]);
    // Enter switches.
    key(&mut fx.tab, KeyCode::Enter);
    assert!(fx.tab.picker.is_none() && !fx.tab.ws_list_open);
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("beta"));
    assert_eq!(status(&fx.tab), "loaded workspace `beta`");
    // Esc closes, nothing switched.
    feed(&mut fx.tab, " wl");
    assert_eq!(
        rows(&fx.tab),
        vec!["alpha  2 buffers", "beta  1 buffer  (current)"]
    );
    key(&mut fx.tab, KeyCode::Esc);
    assert!(fx.tab.picker.is_none() && !fx.tab.ws_list_open);
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("beta"));
    // The `?` Here section while it is up is the picker's.
    feed(&mut fx.tab, " wl");
    assert_eq!(fx.tab.here().title, "Editor - picker");
}

/// A dirty buffer refuses the switch from the list exactly as `<leader>
/// w N` refuses it: the same line, nothing loaded.
#[test]
fn a_dirty_buffer_refuses_the_pick_as_w_n_does() {
    let mut fx = fixture("wl-dirty");
    let dir = fx.dir.clone();
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.workspace_save("alpha");
    fx.tab.workspace_save("beta");
    feed(&mut fx.tab, "ix");
    key(&mut fx.tab, KeyCode::Esc);
    assert!(fx.tab.buffers.iter().any(|b| b.dirty), "a dirty buffer");
    feed(&mut fx.tab, " w1");
    let by_key = status(&fx.tab);
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("beta"));
    fx.tab.set_status(String::new(), StatusKind::Info);
    feed(&mut fx.tab, " wl");
    feed(&mut fx.tab, "alp");
    key(&mut fx.tab, KeyCode::Enter);
    let by_list = status(&fx.tab);
    assert_eq!(by_list, by_key);
    assert_eq!(
        by_list,
        "buffers are dirty - :w or :bd! before switching workspaces"
    );
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("beta"));
}

/// The rows are read from the store on each open: a row another session
/// saved or deleted a moment ago shows on the next open.
#[test]
fn another_sessions_save_and_delete_show_on_the_next_open() {
    let mut fx = fixture("wl-fresh");
    let dir = fx.dir.clone();
    let mut b = tab_over(&fx.rt, fx.kv.clone(), &dir);
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.workspace_save("alpha");
    fx.tab.workspace_save("beta");
    feed(&mut fx.tab, " wl");
    assert_eq!(
        rows(&fx.tab),
        vec!["alpha  1 buffer", "beta  1 buffer  (current)"]
    );
    key(&mut fx.tab, KeyCode::Esc);
    b.open_path(&dir.join("api/app.py"));
    b.workspace_save("gamma");
    b.workspace_delete("alpha");
    feed(&mut fx.tab, " wl");
    assert_eq!(
        rows(&fx.tab),
        vec!["beta  1 buffer  (current)", "gamma  1 buffer"]
    );
}

/// `(session N)`: a workspace another session has in front is marked
/// with its id, switching to it is allowed and keeps both sessions'
/// text, and the session's end clears the mark.
#[test]
fn a_workspace_in_front_elsewhere_is_marked() {
    let mut fx = fixture("wl-session");
    let dir = fx.dir.clone();
    let auto = one_project(&dir);
    let reg = Arc::new(OpenWorkspaces::default());
    fx.tab.ctx.set_session_id(1);
    fx.tab.set_open_workspaces(reg.clone());
    let mut b = tab_sharing(&fx.rt, fx.kv.clone(), &dir, fx.tab.docs.clone());
    b.ctx.set_session_id(2);
    b.set_open_workspaces(reg.clone());
    // A: its project, then the workspace `alpha` in front.
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.poll();
    assert_eq!(
        reg.of(1).as_deref(),
        Some(auto.as_str()),
        "the auto-workspace in front"
    );
    fx.tab.workspace_save("alpha");
    fx.tab.poll();
    assert_eq!(reg.of(1).as_deref(), Some("alpha"));
    // B: workspace `x` in front, its file typed into and unsaved.
    b.open_path(&dir.join("api/app.py"));
    b.poll();
    b.workspace_save("x");
    feed(&mut b, "iB");
    key(&mut b, KeyCode::Esc);
    b.poll();
    assert_eq!(reg.of(2).as_deref(), Some("x"));
    feed(&mut fx.tab, " wl");
    assert_eq!(
        rows(&fx.tab),
        vec![
            format!("{auto}  2 buffers"),
            "alpha  1 buffer  (current)".into(),
            "x  2 buffers  (session 2)".into(),
        ]
    );
    // Switching to it is allowed (information only).
    key(&mut fx.tab, KeyCode::End);
    key(&mut fx.tab, KeyCode::Enter);
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("x"));
    fx.tab.poll();
    b.poll();
    let app = dir.join("api/app.py");
    let text = |t: &EditorTab| -> String {
        let b = t
            .buffers
            .iter()
            .find(|b| b.path == app)
            .expect("app.py open");
        String::from(b.editor.lines.clone())
    };
    assert!(
        text(&fx.tab).starts_with("Ba = 1"),
        "A sees B's unsaved text: A {:?} B {:?} B active {:?}",
        text(&fx.tab),
        text(&b),
        b.active_buffer().map(|x| x.path.clone())
    );
    assert!(text(&b).starts_with("Ba = 1"), "B keeps its text");
    assert!(
        b.buffers.iter().any(|x| x.path == app && x.dirty),
        "B's buffer is still its unsaved edit"
    );
    // A's next poll flushed its project's auto-workspace, which the
    // editor then counts as its current one (pre-8.14 behaviour): B sees
    // A there.
    assert_eq!(reg.of(1).as_deref(), Some(auto.as_str()));
    feed(&mut b, " wl");
    assert_eq!(
        rows(&b),
        vec![
            format!("{auto}  2 buffers  (session 1)"),
            "alpha  1 buffer".into(),
            "x  2 buffers  (current)".into(),
        ]
    );
    key(&mut b, KeyCode::Esc);
    // B ends (the server removes its row on every end path).
    reg.remove(2);
    feed(&mut fx.tab, " wl");
    assert_eq!(
        rows(&fx.tab),
        vec![
            format!("{auto}  2 buffers  (current)"),
            "alpha  1 buffer".into(),
            "x  2 buffers".into(),
        ]
    );
}

/// Inside a debug set: its apps first, numbered as `<leader> w N`, with
/// their state words; the other workspaces after them, dimmed; `Enter`
/// on an app is the set's switch, on another workspace the set's refusal.
#[test]
fn in_a_set_the_apps_come_first_and_switch_through_the_set() {
    let mut fx = fixture("wl-set");
    let dir = fx.dir.clone();
    let auto = one_project(&dir);
    fx.tab.open_path(&dir.join("other.py"));
    fx.tab.workspace_save("alpha");
    let closed = closed_port();
    open_set(
        &mut fx.tab,
        "demo",
        vec![arg(&dir, "api", closed), arg(&dir, "web", closed)],
    );
    fx.tab.open_path(&dir.join("api/app.py"));
    fx.tab.poll();
    feed(&mut fx.tab, " wl");
    let shown = rows(&fx.tab);
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(
        shown[0].starts_with("1 api [") && shown[0].ends_with("]  1 buffer  (current)"),
        "{shown:?}"
    );
    assert!(
        shown[1].starts_with("2 web [") && shown[1].ends_with("]  new"),
        "{shown:?}"
    );
    assert_eq!(shown[2], format!("{auto}  1 buffer"));
    assert_eq!(shown[3], "alpha  1 buffer");
    assert_eq!(dimmed(&fx.tab), vec![false, false, true, true]);
    // Enter on app 2: the set's own switch.
    feed(&mut fx.tab, "web");
    key(&mut fx.tab, KeyCode::Enter);
    assert_eq!(front(&fx.tab), 1);
    assert_eq!(status(&fx.tab), "debug set demo: web");
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("demo/web"));
    // Enter on a workspace outside the set: refused, the set unchanged.
    feed(&mut fx.tab, " wl");
    key(&mut fx.tab, KeyCode::End);
    key(&mut fx.tab, KeyCode::Enter);
    assert_eq!(
        status(&fx.tab),
        "`alpha` is not an app of debug set demo - <leader> w 1..2 switches its apps; \
         to leave the set end this session (<leader> <leader> q)"
    );
    assert_eq!(front(&fx.tab), 1);
    assert_eq!(fx.tab.current_workspace.as_deref(), Some("demo/web"));
    // `:wload` of an app's row is the set's switch too.
    fx.tab.handle_command(":wload demo/api");
    assert_eq!(front(&fx.tab), 0);
    assert_eq!(
        active_path_row(&fx.tab).map(|p| p.0),
        Some(dir.join("api/app.py"))
    );
    // `<leader> w n / p` in a set cycle its apps.
    feed(&mut fx.tab, " wn");
    assert_eq!(front(&fx.tab), 1);
    feed(&mut fx.tab, " wn");
    assert_eq!(front(&fx.tab), 0);
    feed(&mut fx.tab, " wp");
    assert_eq!(front(&fx.tab), 1);
}

/// Outside a set the list leaves a set's rows out.
#[test]
fn outside_a_set_the_list_leaves_set_rows_out() {
    let fx = fixture("wl-noset");
    let dir = fx.dir.clone();
    let closed = closed_port();
    let mut s = tab_over(&fx.rt, fx.kv.clone(), &dir);
    open_set(&mut s, "demo", vec![arg(&dir, "api", closed)]);
    s.open_path(&dir.join("api/app.py"));
    s.checkpoint();
    s.debug_set_close();
    let mut tab = tab_over(&fx.rt, fx.kv.clone(), &dir);
    tab.open_path(&dir.join("other.py"));
    tab.workspace_save("alpha");
    assert!(tab.workspace_exists("demo/api"));
    feed(&mut tab, " wl");
    assert_eq!(rows(&tab), vec!["alpha  1 buffer  (current)"]);
}
