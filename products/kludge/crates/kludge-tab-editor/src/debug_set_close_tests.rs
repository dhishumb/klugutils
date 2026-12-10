//! Debug sets, 8.15 rehearsal fixes: nothing of a run keeps its
//! connection (D1: after the program's `terminated`, after `--ended`,
//! when the last client detaches, when the session ends, on `--close`),
//! `--relaunch` (a new port), a set name reused with another root (K2),
//! and the stop's line cleared by a continue. A child of `roots_tests`,
//! for its in-process `DapFake`: a real listening socket that counts the
//! connections kludge closed (it read EOF on them). Every wait is on what
//! the editor shows or the fake saw; 60 s is a hang catcher.
use super::*;
use debug_set::{DebugSetBoard, EndedNote};

/// Wait until the fake saw kludge close `n` connections, polling the tab.
fn wait_closed(tab: &mut EditorTab, fake: &DapFake, n: usize) {
    wait(tab, &format!("{n} connection(s) closed by kludge"), |_| {
        fake.closed() >= n
    });
    assert_eq!(fake.closed(), n);
}

/// A set of one app attached to `fake`, on a board, as session 7.
fn attached(name: &str, fake: &DapFake) -> (Fx, Arc<DebugSetBoard>) {
    let mut fx = fixture(name);
    let dir = fx.dir.clone();
    let board = Arc::new(DebugSetBoard::default());
    fx.tab.ctx.set_session_id(7);
    fx.tab.set_debug_board(board.clone());
    open_set(&mut fx.tab, "demo", vec![arg(&dir, "api", fake.port)]);
    attach_all(&mut fx.tab, &[fake]);
    (fx, board)
}

/// The program's process ends: its adapter sends `terminated` and keeps
/// the connection (and its port). kludge says `disconnect` and closes it;
/// the app waits for the next run.
#[test]
fn terminated_disconnects_and_closes_the_socket() {
    let api = DapFake::start();
    let (mut fx, _board) = attached("d1-terminated", &api);
    api.terminated();
    wait_closed(&mut fx.tab, &api, 1);
    assert_eq!(api.count("disconnect"), 1);
    assert!(!api.connected());
    assert!(matches!(link(&fx.tab, 0), Link::Waiting { .. }));
}

/// `--ended`: the session disconnects and closes its socket.
#[test]
fn ended_disconnects_and_closes_the_socket() {
    let api = DapFake::start();
    let (mut fx, board) = attached("d1-ended", &api);
    board
        .deliver(
            "demo",
            &EndedNote {
                app: "api".into(),
                reason: Some("exited 0".into()),
            },
        )
        .unwrap();
    wait_closed(&mut fx.tab, &api, 1);
    assert_eq!(link(&fx.tab, 0), Link::Ended(Some("exited 0".into())));
}

/// K5: the last client leaves while the app runs (its pane closed): the
/// connection stays - no `disconnect`, nothing closed, the link still
/// attached, however long the session sits detached. A client back finds
/// it attached with its breakpoint, and a hit stops there. Then the
/// session ends (the tab dropped): its connection closes.
#[test]
fn a_client_leaving_keeps_the_connection_and_a_client_back_stops_at_the_breakpoint() {
    let api = DapFake::start();
    let mut fx = fixture("k5-detach");
    let dir = fx.dir.clone();
    let server = dir.join("api/server.py");
    fs::write(&server, "a = 1\nb = 2\nc = 3\n").unwrap();
    fx.tab.toggle_breakpoint(&server, 2);
    open_set(&mut fx.tab, "demo", vec![arg(&dir, "api", api.port)]);
    attach_all(&mut fx.tab, &[&api]);
    assert_eq!(api.last_bps(&server), Some(vec![2]));
    let attaches = api.count("attach");

    fx.tab.client_detached();
    fx.tab.debug_set.as_mut().unwrap().clock = Some(Instant::now() + Duration::from_secs(3600));
    for _ in 0..40 {
        fx.tab.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        api.count("disconnect"),
        0,
        "a client leaving disconnects nothing"
    );
    assert_eq!(api.closed(), 0);
    assert!(api.connected(), "the peer's socket is still open");
    assert_eq!(link(&fx.tab, 0), Link::Attached);
    assert!(!fx.tab.debug_set.as_ref().unwrap().parked);

    // A client back: nothing to attach again; the breakpoint holds.
    fx.tab.client_attached();
    fx.tab.poll();
    assert_eq!(api.count("attach"), attaches, "no second attach");
    assert_eq!(api.last_bps(&server), Some(vec![2]));
    api.stop(&server, 2);
    wait(&mut fx.tab, "stopped at the breakpoint", |t| {
        header(t) == "1 api [stopped]" && active_path_row(t) == Some((server.clone(), 1))
    });

    // The session ends: the tab and every handle go.
    let tab = std::mem::replace(&mut fx.tab, tab_over(&fx.rt, fx.kv.clone(), &dir));
    drop(tab);
    let deadline = Instant::now() + Duration::from_secs(60);
    while api.closed() < 1 {
        assert!(Instant::now() < deadline, "the session's end left it open");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!api.connected());
}

/// D1 kept with K5: the app ends while no client is attached. The
/// detached session still hears `terminated`, says `disconnect` and
/// closes the socket, so the peer reads EOF and nothing holds the port.
#[test]
fn the_app_ending_while_no_client_is_attached_closes_the_socket() {
    let api = DapFake::start();
    let (mut fx, _board) = attached("k5-ended-detached", &api);
    fx.tab.client_detached();
    assert!(api.connected());
    api.terminated();
    wait_closed(&mut fx.tab, &api, 1);
    assert_eq!(api.count("disconnect"), 1);
    assert!(!api.connected());
    assert!(matches!(link(&fx.tab, 0), Link::Waiting { .. }));
}

/// `--close`: every debugger lets go (the server then ends the session).
#[test]
fn close_lets_every_debugger_go() {
    let api = DapFake::start();
    let (mut fx, board) = attached("d1-close", &api);
    assert_eq!(board.close("demo"), Ok(vec![7]));
    wait_closed(&mut fx.tab, &api, 1);
    assert!(!board.untaken(&[7]));
    assert_eq!(
        board.close("nope"),
        Err("no running session has debug set `nope` open".into())
    );
}

/// `--relaunch` after `ended`, the program now on another port: the spec
/// replaced, `ended` cleared, attached on the new port; the old program
/// gets nothing more. An app the set does not have is refused at the
/// board. The new port is remembered.
#[test]
fn relaunch_after_ended_attaches_on_the_new_port() {
    let old = DapFake::start();
    let (mut fx, board) = attached("relaunch", &old);
    let dir = fx.dir.clone();
    board
        .deliver(
            "demo",
            &EndedNote {
                app: "api".into(),
                reason: None,
            },
        )
        .unwrap();
    wait_closed(&mut fx.tab, &old, 1);
    let new = DapFake::start();
    assert_eq!(
        board.relaunch("demo", &[arg(&dir, "worker", new.port)]),
        Err("debug set `demo` has no app `worker` (its apps: api)".into())
    );
    assert_eq!(
        board.relaunch("demo", &[arg(&dir, "api", new.port)]),
        Ok(vec![7])
    );
    wait(&mut fx.tab, "attached on the new port", |t| {
        link(t, 0) == Link::Attached
    });
    attach_all(&mut fx.tab, &[&new]);
    assert_eq!(header(&fx.tab), "1 api [attached]");
    assert_eq!(old.count("attach"), 1);
    assert_eq!(
        fx.tab.debug_set.as_ref().unwrap().apps[0].cfg.port,
        new.port
    );
    let row = debug_set::load_set(&*fx.kv, "demo").unwrap();
    assert_eq!(row.apps[0].port, new.port);
}

/// A relaunch while the program's port is still closed waits and is
/// retried (the clock moving), then attaches when it listens.
#[test]
fn relaunch_waits_until_the_port_listens() {
    let api = DapFake::start();
    let (mut fx, board) = attached("relaunch-wait", &api);
    let dir = fx.dir.clone();
    api.restart_down();
    wait(&mut fx.tab, "waiting", |t| header(t) == "1 api [waiting]");
    board
        .relaunch("demo", &[arg(&dir, "api", api.port)])
        .unwrap();
    for _ in 0..20 {
        fx.tab.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(header(&fx.tab), "1 api [waiting]");
    api.restart_up();
    wait_ticking(&mut fx.tab, "attached", |t| link(t, 0) == Link::Attached);
}

/// K2: set `orders` reused with another root. The `--entry` file is
/// shown (not the old root's remembered buffer), F9 on it sets a
/// breakpoint the app owns; without an entry the old root's buffers are
/// gone too (the explorer at the new root).
#[test]
fn a_set_name_reused_with_another_root_shows_the_entry() {
    let mut fx = fixture("k2");
    let dir = fx.dir.clone();
    let port = closed_port();
    let api_py = dir.join("api/app.py");
    let web_py = dir.join("web/app.py");
    let entry = |root: &str, file: &Path| DebugAppArg {
        entry: Some(file.display().to_string()),
        ..at(&dir, "orders", root, port)
    };
    open_set(&mut fx.tab, "orders", vec![entry("api", &api_py)]);
    assert_eq!(active_path_row(&fx.tab).map(|p| p.0), Some(api_py.clone()));
    fx.tab.debug_set_close();

    // The same set name, another root, its entry named.
    open_set(&mut fx.tab, "orders", vec![entry("web", &web_py)]);
    assert_eq!(active_path_row(&fx.tab).map(|p| p.0), Some(web_py.clone()));
    assert!(
        fx.tab.buffers.iter().all(|b| b.path != api_py),
        "the old root's buffer is not this run's"
    );
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(9),
        KeyModifiers::NONE,
    )));
    assert!(
        fx.tab.breakpoints.contains_key(&web_py),
        "{}",
        status(&fx.tab)
    );
    assert!(
        !status(&fx.tab).contains("under no app"),
        "{}",
        status(&fx.tab)
    );
    fx.tab.debug_set_close();

    // Again with a third root and no entry: the explorer at that root.
    open_set(
        &mut fx.tab,
        "orders",
        vec![at(&dir, "orders", "worker", port)],
    );
    assert!(fx.tab.layout.is_none(), "no buffer of another root");
    assert_eq!(
        fx.tab.explorer.as_ref().map(|e| e.root.clone()),
        Some(dir.join("worker"))
    );
}

/// A continue takes the stop's line off the status line and the buffer's
/// status (it said `stopped at line N` after the program ran on).
#[test]
fn a_continue_clears_the_stopped_line() {
    let api = DapFake::start();
    let (mut fx, _board) = attached("continue", &api);
    let api_py = fx.dir.join("api/app.py");
    api.stop(&api_py, 2);
    wait(&mut fx.tab, "stopped", |t| {
        matches!(t.dap_state, DapState::Stopped { .. })
            && status(t).starts_with("DEBUGGER STOPPED at ")
    });
    let buf_status = |t: &EditorTab| {
        t.active_buffer()
            .and_then(|b| b.status.as_ref().map(|s| s.0.clone()))
            .unwrap_or_default()
    };
    assert_eq!(buf_status(&fx.tab), "stopped at line 2");
    fx.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::F(5),
        KeyModifiers::NONE,
    )));
    wait(&mut fx.tab, "running", |t| {
        matches!(t.dap_state, DapState::Running)
    });
    assert_eq!(status(&fx.tab), "dap: running");
    assert_eq!(buf_status(&fx.tab), "");
}
