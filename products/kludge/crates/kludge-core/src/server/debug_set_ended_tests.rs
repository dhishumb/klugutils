//! `kludge debug --set <s> --ended <app>` against a live in-process
//! server (8.15): real session threads over socket pairs (the
//! `ws_list_tests` harness), the hand-off through `handle_control`, the
//! result read off the client's screen. Nothing listens on the set's port,
//! so no debugger runs. Waits are on state; 60 s is a hang catcher only.
use std::sync::Arc;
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
