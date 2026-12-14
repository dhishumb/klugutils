//! `kludge debug --project` against a live in-process server (8.19.1):
//! real session threads over socket pairs (the `ws_list_tests` harness)
//! and a fake `issei` (a `/bin/sh` script under the test's dir that
//! writes a scripted events file and answers SIGTERM with `stopping` +
//! `down`, counting each in `terms`). A client going away stops its
//! session's launch; `--stop` (`ClientMsg::DebugProjectStop`) reaches a
//! launch with no debugger and keeps a profile apart from a project of
//! the same name. Events files go under the test's dir
//! (`DebugSetBoard::set_events_base`). Waits are on state; 60 s is a hang
//! catcher only.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kludge_ipc::{ClientMsg, ServerMsg, SessionId};
use kludge_tab_editor::debug_launch::{ClientEnv, DebugProjectOpen, LaunchHandle};
use kludge_tab_editor::debug_set::LaunchTarget;

use super::ws_list_tests::{Live, wait};
use super::{Registry, debug_project_stop, handle_control};
use crate::app::Services;
use crate::app::test_support::test_services;

const FAKE_ISSEI: &str = r#"#!/bin/sh
D="$(dirname "$0")"
ev=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--events" ]; then ev="$2"; fi
  shift
done
echo "UV_PROJECT_ENVIRONMENT=${UV_PROJECT_ENVIRONMENT-<unset>}" > "$D/env.tmp"
mv "$D/env.tmp" "$D/env"
sl=""
stop() {
  echo term >> "$D/terms"
  [ -n "$sl" ] && kill "$sl" 2>/dev/null
  echo '{"type":"stopping","signal":"SIGTERM"}' >> "$ev"
  echo '{"type":"down","restored":[],"errors":[]}' >> "$ev"
  exit 0
}
trap stop TERM
cat "$D/events.jsonl" >> "$ev"
i=0
while [ $i -lt 1200 ]; do
  sleep 0.05 &
  sl=$!
  wait $sl
  sl=""
  i=$((i + 1))
done
"#;

/// A fake issei in `dir` whose launch plans one app run without a
/// debugger (so no debug set ever opens) and prints a line.
fn fake(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let script = dir.join("issei");
    std::fs::write(&script, FAKE_ISSEI).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let events = [
        serde_json::json!({"type": "planned", "apps": [{"app": "web", "kind": "python",
            "role": "service", "port": null, "debug_port": null, "argv": [], "venv": null,
            "mode": "run", "adapter": "none"}]}),
        serde_json::json!({"type": "output", "app": "web", "stream": "stdout", "line": "serving"}),
    ];
    let text: String = events.iter().map(|e| format!("{e}\n")).collect();
    std::fs::write(dir.join("events.jsonl"), text).unwrap();
    script
}

fn terms(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("terms"))
        .map(|t| t.lines().count())
        .unwrap_or(0)
}

fn open_target(open: &DebugProjectOpen) -> ClientMsg {
    ClientMsg::OpenTab {
        name: "editor".into(),
        targets: vec![format!(
            "{}{}",
            kludge_tab_api::TARGET_DEBUG_PROJECT,
            serde_json::to_string(open).unwrap()
        )],
    }
}

/// Session A debugs project `acme`, B profile `acme`. A's client goes
/// away as a closed pane's does: A's launch gets one SIGTERM and writes
/// `down` while A lives on detached; B's runs on. `--stop` of the project
/// then finds nothing; `--stop` of the profile stops B's (no debugger ever
/// attached) and B's screen says the apps stopped. The client's
/// `UV_PROJECT_ENVIRONMENT` reached A's Issei.
#[test]
fn a_client_gone_stops_its_launch_and_stop_keeps_a_profile_apart() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("dproj-stop")).unwrap();
    let board = services.debug_sets.clone();
    board.set_events_base(dir.join("run"));
    let (da, db) = (dir.join("a"), dir.join("b"));
    let (fa, fb) = (fake(&da), fake(&db));
    let project = LaunchTarget {
        profile: false,
        name: "acme".into(),
        env: None,
    };
    let profile = LaunchTarget {
        profile: true,
        ..project.clone()
    };

    let mut a = Live::start(&services, &registry, &dir);
    a.send(open_target(&DebugProjectOpen {
        project: Some("acme".into()),
        issei: Some(fa.display().to_string()),
        client_env: ClientEnv(vec![(
            "UV_PROJECT_ENVIRONMENT".into(),
            Some("/venvs/from-the-pane".into()),
        )]),
        ..Default::default()
    }));
    wait(
        "A's launch",
        || board.live_launches(&project).len() == 1 && da.join("env").exists(),
        || a.text(),
    );
    let ha = board.live_launches(&project).remove(0);
    let env = std::fs::read_to_string(da.join("env")).unwrap();
    assert_eq!(env, "UV_PROJECT_ENVIRONMENT=/venvs/from-the-pane\n");
    wait(
        "A shows the line",
        || a.text().contains("serving"),
        || a.text(),
    );

    let mut b = Live::start(&services, &registry, &dir);
    b.send(open_target(&DebugProjectOpen {
        profile: Some("acme".into()),
        issei: Some(fb.display().to_string()),
        ..Default::default()
    }));
    wait(
        "B's launch",
        || board.live_launches(&profile).len() == 1,
        || b.text(),
    );
    let hb = board.live_launches(&profile).remove(0);
    wait(
        "B shows the line",
        || b.text().contains("serving"),
        || b.text(),
    );

    // A's pane closes.
    let a_id = a.id;
    a.leave();
    wait("A's apps down", || ha.is_down(), String::new);
    assert_eq!(ha.terms(), 1);
    assert_eq!(terms(&da), 1);
    assert!(registry.get(a_id).is_some(), "A lives on, detached");
    assert!(hb.is_live(), "B's profile of the same name runs on");
    assert_eq!(hb.terms(), 0);

    match debug_project_stop(&board, &project, Duration::ZERO, Duration::from_secs(60)) {
        ServerMsg::Refused { reason } => assert_eq!(reason, "nothing is running for project acme"),
        other => panic!("{other:?}"),
    }
    match handle_control(
        ClientMsg::DebugProjectStop {
            profile: true,
            name: "acme".into(),
            env: None,
        },
        &services,
        &registry,
    ) {
        ServerMsg::DebugProjectStopped { launches } => assert_eq!(launches, 1),
        other => panic!("{other:?}"),
    }
    assert!(hb.is_down());
    assert_eq!(terms(&db), 1);
    wait(
        "B says the apps stopped",
        || b.text().contains("apps stopped"),
        || b.text(),
    );

    handle_control(ClientMsg::EndSession { id: a_id }, &services, &registry);
    handle_control(ClientMsg::EndSession { id: b.id }, &services, &registry);
    wait(
        "both fakes reaped",
        || ha.exited().is_some() && hb.exited().is_some(),
        String::new,
    );
    assert_eq!((terms(&da), terms(&db)), (1, 1), "nothing more on the end");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session with an Editor and no client: the one a switch lands on.
fn detached_session(services: &Arc<Services>, registry: &Arc<Registry>, dir: &Path) -> SessionId {
    let b = Live::start(services, registry, dir);
    let id = b.id;
    b.leave();
    wait(
        "the session detached",
        || registry.get(id).is_some_and(|h| !h.attached()),
        String::new,
    );
    id
}

fn attached(registry: &Registry, id: SessionId) -> bool {
    registry.get(id).is_some_and(|h| h.attached())
}

/// Session A debugs project `acme` and starts the fake launch.
fn debugging_session(
    services: &Arc<Services>,
    registry: &Arc<Registry>,
    dir: &Path,
    issei: &Path,
) -> (Live, LaunchHandle) {
    let board = services.debug_sets.clone();
    let project = LaunchTarget {
        profile: false,
        name: "acme".into(),
        env: None,
    };
    let mut a = Live::start(services, registry, dir);
    a.send(open_target(&DebugProjectOpen {
        project: Some("acme".into()),
        issei: Some(issei.display().to_string()),
        ..Default::default()
    }));
    wait(
        "A's launch",
        || board.live_launches(&project).len() == 1,
        || a.text(),
    );
    let h = board.live_launches(&project).remove(0);
    wait(
        "A shows the line",
        || a.text().contains("serving"),
        || a.text(),
    );
    (a, h)
}

/// The session switcher is no way out of a debug (8.19.1): the client
/// moves from A (debugging) to B - A is detached, its apps run on, no
/// SIGTERM; it moves back - A redraws the project, the launch intact; it
/// moves to B again and its connection then ends (the pane closed) with
/// nobody on A - A's launch gets exactly one SIGTERM and writes `down`,
/// A lives on detached. B's screen in between proves A's loop ran while
/// detached.
#[test]
fn a_switch_away_keeps_the_apps_and_the_switched_clients_end_stops_them() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("dproj-switch")).unwrap();
    services.debug_sets.set_events_base(dir.join("run"));
    let da = dir.join("a");
    let fa = fake(&da);
    let b_id = detached_session(&services, &registry, &dir);
    let (mut client, h) = debugging_session(&services, &registry, &dir, &fa);
    let a_id = client.id;

    // Away to B: B draws its Editor (no project there) over A's screen.
    client.send(ClientMsg::Switch(b_id));
    wait(
        "on B, A detached",
        || attached(&registry, b_id) && !attached(&registry, a_id),
        String::new,
    );
    wait(
        "B's screen",
        || {
            let t = client.text();
            t.contains("no buffer open") && !t.contains("serving")
        },
        || client.text(),
    );
    assert!(h.is_live(), "a switch away stops nothing");
    assert_eq!(h.terms(), 0);
    assert_eq!(terms(&da), 0);

    // Back to A: the project's screen again, the launch untouched.
    client.send(ClientMsg::Switch(a_id));
    wait(
        "back on A",
        || attached(&registry, a_id) && !attached(&registry, b_id),
        String::new,
    );
    wait(
        "A redraws the project",
        || client.text().contains("serving"),
        || client.text(),
    );
    assert!(h.is_live() && !h.is_down());
    assert_eq!(
        (h.terms(), terms(&da)),
        (0, 0),
        "intact after the round trip"
    );
    assert!(!client.text().contains("stopping"), "{}", client.text());

    // Away again, then the client's connection ends on B.
    client.send(ClientMsg::Switch(b_id));
    wait(
        "on B again",
        || attached(&registry, b_id) && !attached(&registry, a_id),
        String::new,
    );
    client.leave();
    wait("A's apps down", || h.is_down(), String::new);
    assert_eq!(h.terms(), 1, "one SIGTERM");
    assert_eq!(terms(&da), 1, "the fake got exactly one");
    assert!(registry.get(a_id).is_some(), "A lives on, detached");
    assert!(registry.get(b_id).is_some(), "B lives on, detached");

    for id in [a_id, b_id] {
        handle_control(ClientMsg::EndSession { id }, &services, &registry);
    }
    wait("the fake reaped", || h.exited().is_some(), String::new);
    assert_eq!(terms(&da), 1, "nothing more on the end");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The switched-away client's end stops nothing while another client is
/// on A (`--attach`): that one's own end does, once.
#[test]
fn a_switched_clients_end_leaves_a_session_another_client_is_on() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("dproj-switch-other")).unwrap();
    services.debug_sets.set_events_base(dir.join("run"));
    let da = dir.join("a");
    let fa = fake(&da);
    let b_id = detached_session(&services, &registry, &dir);
    let (mut first, h) = debugging_session(&services, &registry, &dir, &fa);
    let a_id = first.id;

    first.send(ClientMsg::Switch(b_id));
    wait(
        "the first client on B",
        || attached(&registry, b_id) && !attached(&registry, a_id),
        String::new,
    );
    let second = Live::resume(&services, &registry, &dir, a_id);
    wait(
        "the second client shows A",
        || second.text().contains("serving"),
        || second.text(),
    );
    first.leave();
    wait("B detached", || !attached(&registry, b_id), String::new);
    // The second client's screen keeps drawing A: a frame after the
    // first one's end, and the launch still runs.
    wait(
        "A still drawn",
        || second.text().contains("serving"),
        || second.text(),
    );
    assert!(h.is_live());
    assert_eq!((h.terms(), terms(&da)), (0, 0));

    second.leave();
    wait("A's apps down", || h.is_down(), String::new);
    assert_eq!((h.terms(), terms(&da)), (1, 1));

    for id in [a_id, b_id] {
        handle_control(ClientMsg::EndSession { id }, &services, &registry);
    }
    wait("the fake reaped", || h.exited().is_some(), String::new);
    let _ = std::fs::remove_dir_all(&dir);
}
