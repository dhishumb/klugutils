//! `kludge debug --set <s> --ended <app>` against a live in-process
//! server (8.15): real session threads over socket pairs (the
//! `ws_list_tests` harness), the hand-off through `handle_control`, the
//! result read off the client's screen. Nothing listens on the set's port,
//! so no debugger runs. Waits are on state; 60 s is a hang catcher only.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kludge_ipc::{ClientMsg, ServerMsg};

use super::ws_list_tests::{Live, wait};
use super::{Registry, debug_set_ended, handle_control};
use crate::app::test_support::test_services;

/// A port nothing listens on.
fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Session A opens set `demo`; the launcher's word reaches A only (B has
/// no set), even when it is sent before A's Editor has published the set;
/// A's header and panel say `ended` with the reason; an unknown app or set
/// is refused; A's end unpublishes the set.
#[test]
fn ended_reaches_the_session_with_the_set_and_only_it() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("dset-ended")).unwrap();
    let root = dir.join("api");
    std::fs::create_dir_all(&root).unwrap();
    let board = services.debug_sets.clone();
    let b = Live::start(&services, &registry, &dir);
    let mut a = Live::start(&services, &registry, &dir);
    assert!(!board.holds("demo"));

    // The launcher speaks right after asking for the set: the server
    // waits for the set to appear (here with a hang catcher's wait).
    let open = kludge_tab_editor::debug_set::DebugSetOpen {
        name: "demo".into(),
        apps: vec![kludge_tab_editor::debug_set::DebugAppArg {
            app: "api".into(),
            root: root.display().to_string(),
            port: closed_port(),
            adapter: kludge_tab_editor::debug_set::AppAdapter::Debugpy,
            entry: None,
            native: None,
        }],
    };
    a.send(ClientMsg::OpenTab {
        name: "editor".into(),
        targets: vec![format!(
            "{}{}",
            kludge_tab_api::TARGET_DEBUG_SET,
            serde_json::to_string(&open).unwrap()
        )],
    });
    let early = debug_set_ended(
        &board,
        "demo",
        "API",
        Some("api: exited 1".into()),
        Duration::from_secs(60),
    );
    match early {
        ServerMsg::DebugSetEnded { sessions } => assert_eq!(sessions, vec![a.id]),
        other => panic!("{other:?}"),
    }
    wait(
        "A's header says ended",
        || a.text().contains("1 api [ended: api: exited 1]"),
        || a.text(),
    );
    wait(
        "A's panel says why",
        || a.text().contains("debug | api ended: api: exited 1"),
        || a.text(),
    );
    assert!(!b.text().contains("ended"), "{}", b.text());

    // Through the control path: no reason this time; an unknown app is
    // refused and changes nothing.
    match handle_control(
        ClientMsg::DebugSetEnded {
            set: "demo".into(),
            app: "web".into(),
            reason: None,
        },
        &services,
        &registry,
    ) {
        ServerMsg::Refused { reason } => {
            assert_eq!(reason, "debug set `demo` has no app `web` (its apps: api)")
        }
        other => panic!("{other:?}"),
    }
    match handle_control(
        ClientMsg::DebugSetEnded {
            set: "demo".into(),
            app: "api".into(),
            reason: None,
        },
        &services,
        &registry,
    ) {
        ServerMsg::DebugSetEnded { sessions } => assert_eq!(sessions, vec![a.id]),
        other => panic!("{other:?}"),
    }
    wait(
        "A's header without a reason",
        || a.text().contains("1 api [ended]"),
        || a.text(),
    );
    match debug_set_ended(&board, "nope", "api", None, Duration::ZERO) {
        ServerMsg::Refused { reason } => {
            assert_eq!(reason, "no running session has debug set `nope` open")
        }
        other => panic!("{other:?}"),
    }

    // A ends: its set is gone from the board.
    handle_control(ClientMsg::EndSession { id: a.id }, &services, &registry);
    wait("A's set unpublished", || !board.holds("demo"), String::new);
    handle_control(ClientMsg::EndSession { id: b.id }, &services, &registry);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program a debugger attaches to: a real listening socket on
/// 127.0.0.1 that answers the DAP handshake as debugpy does, keeps the
/// connection whatever it is told (a `disconnect` too), and counts the
/// connections kludge closed (read EOF on) and the ones it took.
struct Program {
    port: u16,
    accepted: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
}

impl Program {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (accepted, closed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (a, c) = (accepted.clone(), closed.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                a.fetch_add(1, Ordering::SeqCst);
                let c = c.clone();
                std::thread::spawn(move || {
                    answer(stream);
                    c.fetch_add(1, Ordering::SeqCst);
                });
            }
        });
        Self {
            port,
            accepted,
            closed,
        }
    }
}

/// Answer DAP requests until the peer closes the connection.
fn answer(stream: std::net::TcpStream) {
    use std::io::{BufRead, Read, Write};
    let mut w = stream.try_clone().unwrap();
    let mut r = std::io::BufReader::new(stream);
    let mut seq = 0;
    let mut send = |w: &mut std::net::TcpStream, v: serde_json::Value| {
        seq += 1;
        let mut v = v;
        v["seq"] = seq.into();
        let body = v.to_string();
        let _ = write!(w, "Content-Length: {}\r\n\r\n{body}", body.len());
    };
    loop {
        let mut len = None;
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("Content-Length:") {
                len = n.trim().parse::<usize>().ok();
            }
        }
        let mut body = vec![0; len.unwrap_or(0)];
        if r.read_exact(&mut body).is_err() {
            return;
        }
        let req: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let cmd = req["command"].as_str().unwrap_or_default().to_string();
        let mut resp = serde_json::json!({"type": "response", "request_seq": req["seq"],
            "success": true, "command": cmd, "body": {}});
        if cmd == "threads" {
            resp["body"] = serde_json::json!({"threads": [{"id": 1, "name": "main"}]});
        }
        send(&mut w, resp);
        if cmd == "attach" {
            send(
                &mut w,
                serde_json::json!({"type": "event", "event": "initialized", "body": {}}),
            );
        }
    }
}

/// K5 and E-1 through a live server: A's client leaves while A is
/// attached to a running program - the program's connection stays open,
/// no second connection is made; `--join` names A as detached; a client
/// back (`--attach`) finds `1 api [attached]` at once on the same
/// connection; the app's end then closes it, whoever is attached.
#[test]
fn a_client_leaving_keeps_the_debugger_and_join_finds_the_session() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("dset-join")).unwrap();
    let root = dir.join("api");
    std::fs::create_dir_all(&root).unwrap();
    let board = services.debug_sets.clone();
    let program = Program::start();
    let holders = |set: &str| match handle_control(
        ClientMsg::DebugSetJoin { set: set.into() },
        &services,
        &registry,
    ) {
        ServerMsg::DebugSetHolders { detached, attached } => (detached, attached),
        other => panic!("{other:?}"),
    };
    assert_eq!(holders("demo"), (vec![], vec![]), "nobody holds it yet");
    let mut a = Live::start(&services, &registry, &dir);
    let id = a.id;
    a.send(ClientMsg::OpenTab {
        name: "editor".into(),
        targets: vec![format!(
            "{}{}",
            kludge_tab_api::TARGET_DEBUG_SET,
            open_target("demo", "api", &root, program.port)
        )],
    });
    wait(
        "attached",
        || a.text().contains("1 api [attached]"),
        || a.text(),
    );
    assert_eq!(holders("demo"), (vec![], vec![id]));

    a.leave();
    wait(
        "the session detached",
        || registry.get(id).is_some_and(|h| !h.attached()),
        String::new,
    );
    assert_eq!(holders("demo"), (vec![id], vec![]));
    // Give the detached session many loops: it must not let go.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(program.closed.load(Ordering::SeqCst), 0, "K5: kept");
    }
    assert!(board.holds("demo"));

    let back = Live::resume(&services, &registry, &dir, id);
    wait(
        "the client back sees it attached",
        || back.text().contains("1 api [attached]"),
        || back.text(),
    );
    assert_eq!(
        program.accepted.load(Ordering::SeqCst),
        1,
        "the same connection"
    );
    assert_eq!(program.closed.load(Ordering::SeqCst), 0);

    // The app ends while no client is attached: the connection closes.
    back.leave();
    wait(
        "detached again",
        || registry.get(id).is_some_and(|h| !h.attached()),
        String::new,
    );
    match debug_set_ended(&board, "demo", "api", None, Duration::from_secs(60)) {
        ServerMsg::DebugSetEnded { sessions } => assert_eq!(sessions, vec![id]),
        other => panic!("{other:?}"),
    }
    wait(
        "the ended run's connection closed while detached",
        || program.closed.load(Ordering::SeqCst) == 1,
        String::new,
    );
    handle_control(ClientMsg::EndSession { id }, &services, &registry);
    wait("unpublished", || !board.holds("demo"), String::new);
    let _ = std::fs::remove_dir_all(&dir);
}

fn open_target(set: &str, app: &str, root: &std::path::Path, port: u16) -> String {
    let open = kludge_tab_editor::debug_set::DebugSetOpen {
        name: set.into(),
        apps: vec![kludge_tab_editor::debug_set::DebugAppArg {
            app: app.into(),
            root: root.display().to_string(),
            port,
            adapter: kludge_tab_editor::debug_set::AppAdapter::Debugpy,
            entry: None,
            native: None,
        }],
    };
    serde_json::to_string(&open).unwrap()
}

/// `--relaunch` then `--close` through the control path, a live session
/// attached to a real socket. Ended, the app's connection is closed; the
/// relaunch onto another port clears `ended` and attaches there; an app
/// the set lacks is refused. `--close` disconnects that debugger (the
/// program reads EOF), ends the session (its client gets `Quit 0`) and
/// unpublishes the set; a second close is refused.
#[test]
fn relaunch_attaches_on_the_new_port_and_close_ends_the_session() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("dset-close")).unwrap();
    let root = dir.join("api");
    std::fs::create_dir_all(&root).unwrap();
    let board = services.debug_sets.clone();
    let first = Program::start();
    let mut a = Live::start(&services, &registry, &dir);
    a.send(ClientMsg::OpenTab {
        name: "editor".into(),
        targets: vec![format!(
            "{}{}",
            kludge_tab_api::TARGET_DEBUG_SET,
            open_target("demo", "api", &root, first.port)
        )],
    });
    wait(
        "attached to the first run",
        || a.text().contains("1 api [attached]"),
        || a.text(),
    );
    match debug_set_ended(&board, "demo", "api", None, Duration::from_secs(60)) {
        ServerMsg::DebugSetEnded { sessions } => assert_eq!(sessions, vec![a.id]),
        other => panic!("{other:?}"),
    }
    wait(
        "the ended run's connection closed",
        || first.closed.load(Ordering::SeqCst) == 1,
        || a.text(),
    );

    let second = Program::start();
    match handle_control(
        ClientMsg::DebugSetRelaunch {
            set: "demo".into(),
            open: open_target("demo", "web", &root, second.port),
        },
        &services,
        &registry,
    ) {
        ServerMsg::Refused { reason } => {
            assert_eq!(reason, "debug set `demo` has no app `web` (its apps: api)")
        }
        other => panic!("{other:?}"),
    }
    match handle_control(
        ClientMsg::DebugSetRelaunch {
            set: "demo".into(),
            open: open_target("demo", "api", &root, second.port),
        },
        &services,
        &registry,
    ) {
        ServerMsg::DebugSetRelaunched { sessions } => assert_eq!(sessions, vec![a.id]),
        other => panic!("{other:?}"),
    }
    wait(
        "attached to the relaunched run",
        || a.text().contains("1 api [attached]") && second.accepted.load(Ordering::SeqCst) == 1,
        || a.text(),
    );
    assert_eq!(first.accepted.load(Ordering::SeqCst), 1);

    match handle_control(
        ClientMsg::DebugSetClose { set: "demo".into() },
        &services,
        &registry,
    ) {
        ServerMsg::DebugSetClosed { sessions } => assert_eq!(sessions, vec![a.id]),
        other => panic!("{other:?}"),
    }
    assert!(registry.get(a.id).is_none(), "the session is gone");
    wait(
        "the relaunched run's connection closed",
        || second.closed.load(Ordering::SeqCst) == 1,
        String::new,
    );
    wait(
        "the client told to quit",
        || a.quit_code() == Some(0),
        String::new,
    );
    assert!(!board.holds("demo"));
    match handle_control(
        ClientMsg::DebugSetClose { set: "demo".into() },
        &services,
        &registry,
    ) {
        ServerMsg::Refused { reason } => {
            assert!(
                reason.starts_with("no running session has debug set `demo` open"),
                "{reason}"
            )
        }
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
